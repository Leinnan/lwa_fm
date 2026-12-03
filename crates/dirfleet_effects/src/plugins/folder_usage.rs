//! Candidate discovery feeds a bounded queue, independently of measurement
//! and of the Lua thread that publishes results.
use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::LazyLock;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use crossbeam::channel::{Sender, bounded, never, select, tick, unbounded};

use crate::usage::{self, Options, Usage};

const MAX_WORKERS: usize = 8;
const QUEUE_SIZE: usize = 2 * MAX_WORKERS;
const MAX_BATCH_ROWS: usize = 1024;
const POLL_INTERVAL: Duration = Duration::from_millis(25);
const PUBLISH_INTERVAL: Duration = Duration::from_millis(250);
const SKIP: &[&str] = &["target", ".git", "node_modules"];

static POOL: LazyLock<Result<rayon::ThreadPool, rayon::ThreadPoolBuildError>> =
    LazyLock::new(|| {
        rayon::ThreadPoolBuilder::new()
            .num_threads(
                std::thread::available_parallelism()
                    .map_or(MAX_WORKERS, |cpus| cpus.get().min(MAX_WORKERS)),
            )
            .thread_name(|index| format!("plugin usage {index}"))
            .build()
    });

pub(super) fn pool() -> Result<&'static rayon::ThreadPool, &'static rayon::ThreadPoolBuildError> {
    POOL.as_ref()
}

static OPTIONS: LazyLock<Options> = LazyLock::new(|| Options {
    newest_skip: SKIP.iter().map(ToString::to_string).collect(),
    subtotals: vec!["target".to_owned()],
});

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Mode {
    Subfolders,
    Rust,
    /// Re-measure a single row.
    Folder,
}

struct Candidate {
    path: PathBuf,
    name: String,
    cargo: bool,
}

pub(super) struct Row {
    pub path: PathBuf,
    pub name: String,
    pub cargo: bool,
    pub cargo_target: bool,
    pub usage: io::Result<Usage>,
}

#[derive(Default)]
pub(super) struct Batch {
    pub rows: Vec<Row>,
    pub discovered: usize,
    pub measured: usize,
    pub unreadable: u64,
    pub omitted: u64,
    pub discovering: bool,
    pub complete: bool,
}

enum Found {
    Folder(Candidate),
    Unreadable,
    Omitted,
    End(io::Result<()>),
}

fn file_marker(path: &Path) -> bool {
    fs::metadata(path).is_ok_and(|metadata| metadata.is_file())
}

fn scan_root(root: &Path) -> io::Result<PathBuf> {
    let metadata = fs::symlink_metadata(root)?;
    if metadata.is_dir() {
        return Ok(root.to_owned());
    }
    // A user can explicitly open a link to a folder. Use the resolved root
    // for row paths, and leave all directory links discovered below it alone.
    if metadata.file_type().is_symlink() {
        let path = fs::canonicalize(root)?;
        if path.metadata()?.is_dir() {
            return Ok(crate::paths::canonical_form(&path));
        }
    }
    Err(io::Error::new(
        io::ErrorKind::NotADirectory,
        "expected a folder",
    ))
}

fn discovered_folder(root: &Path, path: PathBuf, cargo: bool, found: &Sender<Found>) -> bool {
    let relative = path.strip_prefix(root).unwrap_or(&path);
    let name = if relative.as_os_str().is_empty() {
        path.file_name().unwrap_or(path.as_os_str())
    } else {
        relative.as_os_str()
    };
    let name = name.to_string_lossy().into_owned();
    found
        .send(Found::Folder(Candidate { path, name, cargo }))
        .is_ok()
}

fn discover(root: &Path, mode: Mode, stop: &AtomicBool, found: &Sender<Found>) -> io::Result<()> {
    match mode {
        Mode::Folder => {
            // Keep a missing path as a row result so refresh can remove it.
            discovered_folder(
                root,
                root.to_owned(),
                file_marker(&root.join("Cargo.toml")),
                found,
            );
            Ok(())
        }
        Mode::Subfolders => discover_children(&scan_root(root)?, stop, found),
        Mode::Rust => discover_rust(&scan_root(root)?, stop, found),
    }
}

fn discover_children(root: &Path, stop: &AtomicBool, found: &Sender<Found>) -> io::Result<()> {
    for entry in fs::read_dir(root)? {
        if stop.load(Ordering::Acquire) {
            break;
        }
        let entry = entry.and_then(|entry| entry.file_type().map(|kind| (entry, kind)));
        let message = match entry {
            Ok((entry, kind)) if kind.is_dir() => {
                let child = entry.path();
                if child.to_str().is_none() {
                    Found::Omitted
                } else {
                    let cargo = file_marker(&child.join("Cargo.toml"));
                    if !discovered_folder(root, child, cargo, found) {
                        break;
                    }
                    continue;
                }
            }
            Ok(_) => continue,
            Err(_) => Found::Unreadable,
        };
        if found.send(message).is_err() {
            break;
        }
    }
    Ok(())
}

fn discover_rust(root: &Path, stop: &AtomicBool, found: &Sender<Found>) -> io::Result<()> {
    let mut walk = walkdir::WalkDir::new(root)
        .follow_root_links(false)
        .into_iter();
    while !stop.load(Ordering::Acquire) {
        let Some(entry) = walk.next() else {
            break;
        };
        let entry = match entry {
            Ok(entry) => entry,
            Err(error) if error.depth() == 0 => return Err(error.into()),
            Err(_) => {
                if found.send(Found::Unreadable).is_err() {
                    break;
                }
                continue;
            }
        };
        if !entry.file_type().is_dir() {
            continue;
        }
        let name = entry.file_name();
        if entry.depth() != 0
            && (name.as_encoded_bytes().starts_with(b".") || SKIP.iter().any(|skip| name == *skip))
        {
            walk.skip_current_dir();
        } else if entry.path().to_str().is_none() {
            walk.skip_current_dir();
            if found.send(Found::Omitted).is_err() {
                break;
            }
        } else {
            match fs::metadata(entry.path().join("Cargo.toml")) {
                Ok(metadata) if metadata.is_file() => {
                    walk.skip_current_dir();
                    if !discovered_folder(root, entry.into_path(), true, found) {
                        break;
                    }
                }
                Err(error)
                    if error.kind() != io::ErrorKind::NotFound
                        && found.send(Found::Unreadable).is_err() =>
                {
                    break;
                }
                _ => {}
            }
        }
    }
    Ok(())
}

fn measure(candidate: Candidate, stop: &AtomicBool) -> Option<Row> {
    let Candidate { path, name, cargo } = candidate;
    if stop.load(Ordering::Acquire) {
        return None;
    }
    let usage = (|| {
        if !fs::symlink_metadata(&path)?.is_dir() {
            return Err(io::Error::new(
                io::ErrorKind::NotADirectory,
                "expected a folder",
            ));
        }
        // Report a failure to open the row root as an error rather than showing
        // its entry's own metadata as if the folder had been measured.
        fs::read_dir(&path)?;
        usage::measure(&path, &OPTIONS, stop)
    })()
    .transpose()?;
    let cargo_target = usage.as_ref().is_ok_and(|usage| {
        usage.parts.contains_key("target")
            && (file_marker(&path.join("target/CACHEDIR.TAG"))
                || file_marker(&path.join("target/.rustc_info.json")))
    });
    Some(Row {
        path,
        name,
        cargo,
        cargo_target,
        usage,
    })
}

/// Runs the callback on the caller's thread. On cancellation or callback
/// failure the producer is unblocked and the scan's workers are joined.
pub(super) fn scan<E: From<io::Error>>(
    root: &Path,
    mode: Mode,
    cancel: &AtomicBool,
    mut publish: impl FnMut(&Batch) -> Result<(), E>,
) -> Result<bool, E> {
    if cancel.load(Ordering::Acquire) {
        return Ok(false);
    }
    if root.to_str().is_none() {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "folder path cannot be represented in the results",
        )
        .into());
    }
    let pool = pool().map_err(io::Error::other)?;
    let stop = AtomicBool::new(false);
    let (found_tx, candidate) = bounded(QUEUE_SIZE);
    let (measured_tx, measured) = unbounded();
    std::thread::scope(|discovery| {
        std::thread::Builder::new()
            .name("plugin usage discovery".into())
            .spawn_scoped(discovery, || {
                let result = discover(root, mode, &stop, &found_tx);
                let _ = found_tx.send(Found::End(result));
            })?;
        pool.in_place_scope_fifo(|scope| {
            let result = collect(
                cancel,
                &candidate,
                &measured,
                |folder| {
                    let completed = measured_tx.clone();
                    let stop = &stop;
                    scope.spawn_fifo(move |_| {
                        let _ = completed.send(measure(folder, stop));
                    });
                },
                &mut publish,
            );
            stop.store(true, Ordering::Release);
            drop(candidate);
            result
        })
    })
}

fn collect<E: From<io::Error>>(
    cancel: &AtomicBool,
    candidate: &crossbeam::channel::Receiver<Found>,
    measured: &crossbeam::channel::Receiver<Option<Row>>,
    mut dispatch: impl FnMut(Candidate),
    publish: &mut impl FnMut(&Batch) -> Result<(), E>,
) -> Result<bool, E> {
    let timer = tick(POLL_INTERVAL);
    let no_candidates = never();
    let mut active = 0;
    let mut last_update = None;
    let mut dirty = false;
    let mut batch = Batch {
        discovering: true,
        ..Batch::default()
    };
    loop {
        if cancel.load(Ordering::Acquire) {
            return Ok(false);
        }
        if !batch.discovering && active == 0 {
            batch.complete = true;
            publish(&batch)?;
            return Ok(true);
        }
        if dirty
            && (batch.rows.len() >= MAX_BATCH_ROWS
                || last_update.is_none_or(|last: Instant| last.elapsed() >= PUBLISH_INTERVAL))
        {
            publish(&batch)?;
            batch.rows.clear();
            dirty = false;
            last_update = Some(Instant::now());
        }
        let ready = if batch.discovering && active < QUEUE_SIZE {
            candidate
        } else {
            &no_candidates
        };
        select! {
            recv(ready) -> message => match message {
                Ok(Found::Folder(folder)) => {
                    batch.discovered += 1;
                    active += 1;
                    dispatch(folder);
                }
                Ok(Found::Unreadable) => batch.unreadable += 1,
                Ok(Found::Omitted) => batch.omitted += 1,
                Ok(Found::End(result)) => {
                    result?;
                    batch.discovering = false;
                    dirty = true;
                }
                Err(_) => return Err(io::Error::other("folder discovery stopped unexpectedly").into()),
            },
            recv(measured) -> message => {
                active -= 1;
                if let Ok(Some(row)) = message {
                    batch.measured += 1;
                    batch.unreadable += row.usage.as_ref().map_or(1, |usage| usage.errors);
                    batch.rows.push(row);
                    dirty = true;
                    // If discovery already published progress, send the first
                    // measured row without waiting for the next update window.
                    if batch.measured == 1 {
                        last_update = None;
                    }
                }
            },
            recv(timer) -> _ => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn wide_directories_are_listed_in_full() {
        let root = tempfile::tempdir().expect("root");
        for index in 0..10_003 {
            fs::create_dir(root.path().join(index.to_string())).expect("folder");
        }
        let (send, receive) = unbounded();
        discover_children(root.path(), &AtomicBool::new(false), &send).expect("discovery");
        drop(send);
        assert_eq!(
            receive
                .iter()
                .filter(|message| matches!(message, Found::Folder(_)))
                .count(),
            10_003
        );
    }

    #[cfg(unix)]
    #[test]
    fn discovery_reports_unreadable_and_unrepresentable_paths() {
        use std::os::unix::ffi::OsStrExt as _;
        use std::os::unix::fs::{PermissionsExt as _, symlink};

        let root = tempfile::tempdir().expect("root");
        let project = root.path().join("group/project");
        for path in [
            project.join("member"),
            root.path().join("target"),
            root.path().join(".hidden"),
            root.path().join("node_modules"),
        ] {
            fs::create_dir_all(&path).expect("folder");
            fs::write(path.join("Cargo.toml"), "").expect("manifest");
        }
        fs::write(project.join("Cargo.toml"), "").expect("manifest");
        let invalid = root.path().join(std::ffi::OsStr::from_bytes(b"bad_\xff"));
        // APFS can reject malformed UTF-8 before the scanner ever sees it.
        let has_invalid_name = fs::create_dir(&invalid).is_ok();
        #[cfg(not(target_os = "macos"))]
        assert!(has_invalid_name);
        let denied = root.path().join("locked");
        fs::create_dir(&denied).expect("locked folder");
        fs::set_permissions(&denied, fs::Permissions::from_mode(0o000)).expect("make unreadable");
        let inaccessible = fs::read_dir(&denied).is_err();
        let other = tempfile::tempdir().expect("outside root");
        fs::write(other.path().join("Cargo.toml"), "").expect("manifest");
        symlink(other.path(), root.path().join("outside")).expect("link");

        let mut paths = Vec::new();
        let mut stats = None;
        let result = scan::<io::Error>(root.path(), Mode::Rust, &AtomicBool::new(false), |batch| {
            paths.extend(batch.rows.iter().map(|row| row.path.clone()));
            if batch.complete {
                stats = Some((batch.unreadable, batch.omitted));
            }
            Ok(())
        });
        fs::set_permissions(denied, fs::Permissions::from_mode(0o700)).expect("restore access");
        assert!(result.expect("scan"));
        assert_eq!(paths, [project]);
        let (unreadable, omitted) = stats.expect("last batch");
        assert_eq!(omitted, u64::from(has_invalid_name));
        assert!(!inaccessible || unreadable > 0);
    }

    #[test]
    fn refresh_distinguishes_a_missing_folder_from_a_replacement() {
        let root = tempfile::tempdir().expect("root");
        let child = root.path().join("child");
        let measure_error = || {
            let mut error = None;
            let succeeded =
                scan::<io::Error>(&child, Mode::Folder, &AtomicBool::new(false), |batch| {
                    for row in &batch.rows {
                        error = Some(row.usage.as_ref().expect_err("unmeasurable").kind());
                    }
                    Ok(())
                })
                .expect("scan");
            assert!(succeeded);
            error.expect("row error")
        };
        assert_eq!(measure_error(), io::ErrorKind::NotFound);
        fs::write(&child, "was a folder").expect("replacement");
        assert_eq!(measure_error(), io::ErrorKind::NotADirectory);
    }

    #[test]
    fn first_measurement_can_publish_while_discovery_is_still_open() {
        let (send, found) = bounded(1);
        let (complete, measured) = unbounded();
        let cancel = AtomicBool::new(false);
        send.send(Found::Folder(Candidate {
            path: PathBuf::from("project"),
            name: "project".into(),
            cargo: true,
        }))
        .expect("first candidate");
        let mut updates = 0;
        let result = collect::<io::Error>(
            &cancel,
            &found,
            &measured,
            |folder| {
                complete
                    .send(Some(Row {
                        path: folder.path,
                        name: folder.name,
                        cargo: folder.cargo,
                        cargo_target: false,
                        usage: Ok(Usage::default()),
                    }))
                    .expect("first measurement");
            },
            &mut |batch| {
                assert!(batch.discovering);
                assert!(!batch.complete);
                assert_eq!(batch.rows.len(), 1);
                updates += 1;
                cancel.store(true, Ordering::Release);
                Ok(())
            },
        );
        assert!(!result.expect("cancelled"));
        assert_eq!(updates, 1);
    }

    #[test]
    fn cancellation_unblocks_discovery_and_queued_workers() {
        let root = tempfile::tempdir().expect("root");
        for index in 0..128 {
            fs::create_dir(root.path().join(index.to_string())).expect("folder");
        }
        let cancel = AtomicBool::new(false);
        let mut requested_at = None;
        let mut final_update = false;
        let result = scan::<io::Error>(root.path(), Mode::Subfolders, &cancel, |batch| {
            final_update |= batch.complete;
            if !batch.rows.is_empty() {
                requested_at = Some(Instant::now());
                cancel.store(true, Ordering::Release);
            }
            Ok(())
        });
        assert!(!result.expect("cancelled"));
        assert!(!final_update);
        assert!(requested_at.expect("some rows arrived").elapsed() < Duration::from_secs(2));
    }
}
