//! Bounded, cancellable subprocesses shared by posters, probes, and overview samples.
use std::io::{Read, Write};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::sync::{Condvar, Mutex, PoisonError};
use std::thread;
use std::time::{Duration, Instant};

#[cfg(windows)]
use crate::child_process::CREATE_NO_WINDOW;
use crate::child_process::{ProcessTree, READER_GRACE, join_reader};

/// How much of a tool's stderr is kept: the end, where the frame
/// timestamps and errors are, survives a burst of warnings at the start.
const STDERR_LIMIT: usize = 64 * 1024;
static VIDEO_SLOT: Mutex<usize> = Mutex::new(0);
#[cfg(any(test, feature = "test-support"))]
pub static BENCHMARK_PROCESS_LIMIT: AtomicUsize = AtomicUsize::new(1);
#[cfg(any(test, feature = "test-support"))]
fn process_limit() -> usize {
    BENCHMARK_PROCESS_LIMIT.load(Ordering::Acquire)
}
#[cfg(not(any(test, feature = "test-support")))]
fn process_limit() -> usize {
    // Allow two concurrent media processes on multi-core machines; the repo
    // benchmark measured a 2x speedup on 12-seek overviews (2,222ms -> 1,109ms).
    static LIMIT: std::sync::LazyLock<usize> = std::sync::LazyLock::new(|| {
        std::thread::available_parallelism().map_or(1, |cores| (cores.get() / 4).clamp(1, 2))
    });
    *LIMIT
}
static VIDEO_AVAILABLE: Condvar = Condvar::new();
pub static PROCESS_COUNT: AtomicUsize = AtomicUsize::new(0);
pub static PROCESS_MICROS: AtomicU64 = AtomicU64::new(0);
pub static PERMIT_WAIT_MICROS: AtomicU64 = AtomicU64::new(0);
pub static OUTPUT_BYTES: AtomicU64 = AtomicU64::new(0);
struct ProcessTimer(Instant);
impl Drop for ProcessTimer {
    fn drop(&mut self) {
        PROCESS_MICROS.fetch_add(self.0.elapsed().as_micros() as u64, Ordering::Relaxed);
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ErrorKind {
    Cancelled,
    /// Too much else was waiting; nothing is wrong with the file.
    Busy,
    Timeout,
    Unavailable,
    Unsupported,
    InvalidMedia,
    Limit,
}

#[derive(Debug, Clone)]
pub struct MediaError {
    pub kind: ErrorKind,
    pub message: String,
}

impl MediaError {
    pub fn new(kind: ErrorKind, message: impl Into<String>) -> Self {
        Self {
            kind,
            message: message.into(),
        }
    }
}

impl std::fmt::Display for MediaError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        self.message.fmt(f)
    }
}

/// Runs `work` for one file, turning a panic into that file's error: a
/// decoder that panics on a corrupt file must not take its worker, or the
/// app, with it. `what` names the file in the log.
pub fn isolated<T>(
    what: &str,
    work: impl FnOnce() -> Result<T, MediaError>,
) -> Result<T, MediaError> {
    std::panic::catch_unwind(std::panic::AssertUnwindSafe(work)).unwrap_or_else(|panic| {
        let message = panic_message(panic.as_ref());
        log::warn!("making the preview of {what} panicked: {message}");
        Err(MediaError::new(
            ErrorKind::InvalidMedia,
            format!("The decoder failed: {message}"),
        ))
    })
}

/// What a caught panic said.
pub fn panic_message(panic: &(dyn std::any::Any + Send)) -> String {
    panic
        .downcast_ref::<&str>()
        .map(|text| (*text).to_owned())
        .or_else(|| panic.downcast_ref::<String>().cloned())
        .unwrap_or_default()
}

pub fn check(cancel: &AtomicBool, deadline: Instant) -> Result<(), MediaError> {
    if cancel.load(Ordering::Acquire) {
        return Err(MediaError::new(ErrorKind::Cancelled, "Preview cancelled"));
    }
    if Instant::now() >= deadline {
        return Err(MediaError::new(
            ErrorKind::Timeout,
            "Preview deadline exceeded",
        ));
    }
    Ok(())
}

/// The longest an operation waits its turn for a media process before it
/// gives up as [`ErrorKind::Busy`] (to be asked for again later).
pub const QUEUE_CEILING: Duration = Duration::from_secs(60);

thread_local! {
    /// Permits this thread holds; processes it starts meanwhile don't wait.
    static HELD: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

/// Takes a process slot, waiting until `until`. A wait cut short by `until`
/// is reported by `expired`.
fn take_slot(
    cancel: &AtomicBool,
    until: Instant,
    expired: impl Fn() -> MediaError,
) -> Result<(), MediaError> {
    let mut busy = VIDEO_SLOT.lock().unwrap_or_else(PoisonError::into_inner);
    while *busy >= process_limit() {
        if cancel.load(Ordering::Acquire) {
            return Err(MediaError::new(ErrorKind::Cancelled, "Preview cancelled"));
        }
        if Instant::now() >= until {
            return Err(expired());
        }
        // Woken when a permit is released; the timeout only bounds how
        // late a cancel or the end of the wait is noticed.
        let wait = until
            .saturating_duration_since(Instant::now())
            .min(Duration::from_millis(100));
        busy = VIDEO_AVAILABLE
            .wait_timeout(busy, wait)
            .unwrap_or_else(PoisonError::into_inner)
            .0;
    }
    *busy += 1;
    drop(busy);
    Ok(())
}

fn release_slot() {
    *VIDEO_SLOT.lock().unwrap_or_else(PoisonError::into_inner) -= 1;
    VIDEO_AVAILABLE.notify_one();
}

/// A turn at the media processes for a whole operation.
///
/// An operation is a poster's probe and sample, or one overview step. Its
/// time budget should start once this is granted: waiting behind other
/// files is not this file's fault.
pub struct OperationPermit {
    /// How long the turn took to come.
    pub waited: Duration,
}

impl OperationPermit {
    /// Waits for a turn, for at most [`QUEUE_CEILING`]; a cancel ends the
    /// wait at once. Re-entrant: a thread that holds one gets another free.
    pub fn acquire(cancel: &AtomicBool) -> Result<Self, MediaError> {
        let started = Instant::now();
        if HELD.get() == 0 {
            take_slot(cancel, started + QUEUE_CEILING, || {
                MediaError::new(ErrorKind::Busy, "Waited too long for a media process")
            })?;
            PERMIT_WAIT_MICROS.fetch_add(started.elapsed().as_micros() as u64, Ordering::Relaxed);
        }
        HELD.set(HELD.get() + 1);
        Ok(Self {
            waited: started.elapsed(),
        })
    }
}

impl Drop for OperationPermit {
    fn drop(&mut self) {
        HELD.set(HELD.get() - 1);
        if HELD.get() == 0 {
            release_slot();
        }
    }
}

/// One process's slot, unless this thread already holds an
/// [`OperationPermit`].
struct VideoPermit(bool);
impl VideoPermit {
    fn acquire(cancel: &AtomicBool, deadline: Instant) -> Result<Self, MediaError> {
        if HELD.get() > 0 {
            return Ok(Self(false));
        }
        take_slot(cancel, deadline, || {
            MediaError::new(ErrorKind::Timeout, "Preview deadline exceeded")
        })?;
        Ok(Self(true))
    }
}
impl Drop for VideoPermit {
    fn drop(&mut self) {
        if self.0 {
            release_slot();
        }
    }
}

pub fn run(
    command: &mut Command,
    cancel: &AtomicBool,
    deadline: Instant,
    output_limit: usize,
) -> Result<Vec<u8>, MediaError> {
    run_capture(command, cancel, deadline, output_limit).map(|output| output.bytes)
}

pub struct Output {
    pub bytes: Vec<u8>,
    pub stderr: String,
}

pub fn run_capture(
    command: &mut Command,
    cancel: &AtomicBool,
    deadline: Instant,
    output_limit: usize,
) -> Result<Output, MediaError> {
    #[cfg(feature = "profiling")]
    puffin::profile_scope!("lwa_fm::assets::media_process");
    let waiting = Instant::now();
    let _permit = VideoPermit::acquire(cancel, deadline)?;
    PERMIT_WAIT_MICROS.fetch_add(waiting.elapsed().as_micros() as u64, Ordering::Relaxed);
    let _timer = ProcessTimer(Instant::now());
    command
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt as _;
        command.creation_flags(CREATE_NO_WINDOW);
    }
    let mut child = command.spawn().map_err(|err| {
        // Only a missing tool means FFmpeg is unavailable (and may be
        // downloaded). A tool the system won't run (an antivirus block) is
        // given up on; anything else (no memory or process slots left right
        // now) is worth another try soon.
        let kind = match err.kind() {
            std::io::ErrorKind::NotFound => ErrorKind::Unavailable,
            std::io::ErrorKind::PermissionDenied => ErrorKind::Unsupported,
            _ => ErrorKind::Busy,
        };
        MediaError::new(kind, format!("Could not start media tool: {err}"))
    })?;
    let tree = ProcessTree::adopt(&child);
    PROCESS_COUNT.fetch_add(1, Ordering::Relaxed);
    let stdout = child.stdout.take().expect("piped media stdout");
    let stderr = child.stderr.take().expect("piped media stderr");
    let output_reader = thread::spawn(move || {
        let mut bytes = Vec::new();
        stdout
            .take(output_limit as u64 + 1)
            .read_to_end(&mut bytes)
            .map(|_| bytes)
    });
    let error_reader = thread::spawn(move || {
        let mut retained = Vec::new();
        let mut stderr = stderr;
        let mut buffer = [0; 4096];
        while let Ok(count) = stderr.read(&mut buffer) {
            if count == 0 {
                break;
            }
            let _ = retained.write_all(&buffer[..count]);
            // Keep the most recent output.
            if retained.len() > 2 * STDERR_LIMIT {
                retained.drain(..retained.len() - STDERR_LIMIT);
            }
        }
        if retained.len() > STDERR_LIMIT {
            retained.drain(..retained.len() - STDERR_LIMIT);
        }
        String::from_utf8_lossy(&retained).into_owned()
    });
    let mut poll_ms: u64 = 1;
    let status = loop {
        if let Err(error) = check(cancel, deadline) {
            tree.kill(&mut child);
            break Err(error);
        }
        match child.try_wait() {
            Ok(Some(status)) => break Ok(status),
            Ok(None) => {
                thread::sleep(Duration::from_millis(poll_ms));
                poll_ms = (poll_ms * 2).min(8);
            }
            Err(error) => {
                tree.kill(&mut child);
                break Err(MediaError::new(ErrorKind::InvalidMedia, error.to_string()));
            }
        }
    };
    // The child is done; anything it started is not needed any more.
    #[cfg_attr(not(windows), allow(clippy::drop_non_drop))]
    drop(tree);
    let grace_until = Instant::now() + READER_GRACE;
    let bytes = join_reader(output_reader, grace_until)
        .ok_or_else(|| MediaError::new(ErrorKind::Timeout, "Media output did not finish"))?
        .map_err(|err| MediaError::new(ErrorKind::InvalidMedia, err.to_string()))?;
    OUTPUT_BYTES.fetch_add(bytes.len() as u64, Ordering::Relaxed);
    let stderr = join_reader(error_reader, grace_until).unwrap_or_default();
    if bytes.len() > output_limit {
        return Err(MediaError::new(
            ErrorKind::Limit,
            "Media output exceeded its byte limit",
        ));
    }
    let status = status?;
    check(cancel, deadline)?;
    if !status.success() {
        return Err(MediaError::new(
            failure_kind(&stderr),
            if stderr.trim().is_empty() {
                "Media tool could not decode this source".into()
            } else {
                stderr.trim().to_owned()
            },
        ));
    }
    Ok(Output { bytes, stderr })
}

/// What a tool that failed says about why: the file couldn't be read just
/// now (locked, a dropped share, short of memory), which is worth another
/// try, or else it couldn't be decoded, which is given up on.
fn failure_kind(stderr: &str) -> ErrorKind {
    const PASSING: [&str; 8] = [
        "permission denied",
        "being used by another process",
        "resource temporarily unavailable",
        "device or resource busy",
        "input/output error",
        "i/o error",
        "cannot allocate memory",
        "network",
    ];
    let stderr = stderr.to_ascii_lowercase();
    if PASSING.iter().any(|reason| stderr.contains(reason)) {
        ErrorKind::Timeout
    } else {
        ErrorKind::InvalidMedia
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn fixture_command(action: &str) -> Command {
        let mut command = Command::new(std::env::current_exe().expect("asset fixture operation"));
        command
            .args([
                "--exact",
                "media::process::tests::child_fixture",
                "--nocapture",
            ])
            .env("LWA_PROCESS_TEST_ACTION", action);
        command
    }
    #[test]
    fn child_fixture() {
        match std::env::var("LWA_PROCESS_TEST_ACTION").as_deref() {
            Ok("sleep") => thread::sleep(Duration::from_secs(5)),
            Ok("tree") => {
                let mut command = fixture_command("sleep");
                #[cfg(windows)]
                {
                    use std::os::windows::process::CommandExt as _;
                    command.creation_flags(CREATE_NO_WINDOW);
                }
                let mut child = command.spawn().expect("asset fixture operation");
                child.wait().expect("asset fixture operation");
            }
            Ok("output") => {
                let _ = std::io::stdout().write_all(&vec![b'x'; 1024 * 1024]);
            }
            _ => {}
        }
    }
    #[test]
    fn portable_cancellation_deadline_and_descendants_are_bounded() {
        for action in ["sleep", "tree"] {
            let started = Instant::now();
            let result = run(
                &mut fixture_command(action),
                &AtomicBool::new(false),
                started + Duration::from_millis(250),
                64 * 1024,
            );
            assert_eq!(
                result.expect_err("expected media failure").kind,
                ErrorKind::Timeout
            );
            assert!(
                started.elapsed() < Duration::from_secs(2),
                "{action}: {:?}",
                started.elapsed()
            );
        }
        let cancel = std::sync::Arc::new(AtomicBool::new(false));
        let signal = std::sync::Arc::clone(&cancel);
        let trigger = thread::spawn(move || {
            thread::sleep(Duration::from_millis(100));
            signal.store(true, Ordering::Release);
        });
        assert_eq!(
            run(
                &mut fixture_command("sleep"),
                &cancel,
                Instant::now() + Duration::from_secs(2),
                64 * 1024
            )
            .expect_err("expected media failure")
            .kind,
            ErrorKind::Cancelled
        );
        trigger.join().expect("asset fixture operation");
    }
    #[test]
    fn a_panic_fails_one_file_and_not_its_worker() {
        let failed = isolated("broken.png", || -> Result<(), MediaError> {
            panic!("corrupt header")
        })
        .expect_err("the panic is the file's error");
        assert_eq!(failed.kind, ErrorKind::InvalidMedia);
        assert!(failed.message.contains("corrupt header"));
        assert_eq!(isolated("fine.png", || Ok(7)).expect("no panic"), 7);
    }
    #[test]
    fn a_file_that_could_not_be_read_now_is_tried_again() {
        assert_eq!(
            failure_kind("clip.mp4: Permission denied"),
            ErrorKind::Timeout
        );
        assert_eq!(
            failure_kind("Error opening input: Input/output error"),
            ErrorKind::Timeout
        );
        assert_eq!(
            failure_kind("moov atom not found\nInvalid data found when processing input"),
            ErrorKind::InvalidMedia
        );
        assert_eq!(failure_kind(""), ErrorKind::InvalidMedia);
    }
    #[test]
    fn an_operation_waits_its_turn_without_spending_its_budget() {
        let first = OperationPermit::acquire(&AtomicBool::new(false)).expect("a turn");
        // The same thread starts its processes without waiting again.
        let nested = OperationPermit::acquire(&AtomicBool::new(false)).expect("re-entrant");
        assert!(VideoPermit::acquire(&AtomicBool::new(false), Instant::now()).is_ok());
        drop(nested);
        let later = thread::spawn(|| {
            let turn = OperationPermit::acquire(&AtomicBool::new(false)).expect("a later turn");
            turn.waited
        });
        thread::sleep(Duration::from_millis(150));
        drop(first);
        let waited = later.join().expect("the later turn");
        assert!(waited >= Duration::from_millis(100), "{waited:?}");
        let cancelled = AtomicBool::new(true);
        let held = OperationPermit::acquire(&AtomicBool::new(false)).expect("a turn");
        let other = thread::spawn(move || {
            OperationPermit::acquire(&cancelled)
                .map(|_| ())
                .expect_err("cancelled while waiting")
                .kind
        });
        assert_eq!(other.join().expect("other"), ErrorKind::Cancelled);
        drop(held);
    }
    #[test]
    fn portable_output_limit_is_enforced() {
        assert_eq!(
            run(
                &mut fixture_command("output"),
                &AtomicBool::new(false),
                Instant::now() + Duration::from_secs(2),
                1024
            )
            .expect_err("expected media failure")
            .kind,
            ErrorKind::Limit
        );
    }
    #[cfg(unix)]
    #[test]
    fn cancellation_and_deadline_kill_and_reap_child() {
        for cancelled in [true, false] {
            let cancel = AtomicBool::new(cancelled);
            let mut command = Command::new("/bin/sleep");
            command.arg("5");
            let started = Instant::now();
            let result = run(
                &mut command,
                &cancel,
                started + Duration::from_millis(60),
                100,
            );
            assert_eq!(
                result.expect_err("must interrupt").kind,
                if cancelled {
                    ErrorKind::Cancelled
                } else {
                    ErrorKind::Timeout
                }
            );
            assert!(started.elapsed() < Duration::from_secs(1));
        }
    }
    #[cfg(unix)]
    #[test]
    fn output_is_bounded() {
        let mut command = Command::new("/usr/bin/yes");
        let result = run(
            &mut command,
            &AtomicBool::new(false),
            Instant::now() + Duration::from_secs(1),
            256,
        );
        assert_eq!(result.expect_err("output limit").kind, ErrorKind::Limit);
    }

    #[cfg(unix)]
    #[test]
    fn cancellation_interrupts_an_already_running_process() {
        let cancel = std::sync::Arc::new(AtomicBool::new(false));
        let signal = std::sync::Arc::clone(&cancel);
        let trigger = thread::spawn(move || {
            thread::sleep(Duration::from_millis(50));
            signal.store(true, Ordering::Release);
        });
        let started = Instant::now();
        let result = run(
            Command::new("/bin/sleep").arg("5"),
            &cancel,
            started + Duration::from_secs(2),
            100,
        );
        trigger.join().expect("cancel trigger");
        assert_eq!(
            result.expect_err("cancel running child").kind,
            ErrorKind::Cancelled
        );
        assert!(started.elapsed() < Duration::from_secs(1));
    }

    #[cfg(unix)]
    #[test]
    fn process_budget_is_shared_across_concurrent_callers() {
        let started = Instant::now();
        let barrier = std::sync::Arc::new(std::sync::Barrier::new(3));
        let workers: Vec<_> = (0..2)
            .map(|_| {
                let barrier = std::sync::Arc::clone(&barrier);
                thread::spawn(move || {
                    barrier.wait();
                    run(
                        Command::new("/bin/sleep").arg("0.1"),
                        &AtomicBool::new(false),
                        Instant::now() + Duration::from_secs(2),
                        100,
                    )
                    .expect("serialized child");
                })
            })
            .collect();
        barrier.wait();
        for worker in workers {
            worker.join().expect("process worker");
        }
        assert!(started.elapsed() >= Duration::from_millis(190));
        assert!(started.elapsed() < Duration::from_secs(2));
    }
}
