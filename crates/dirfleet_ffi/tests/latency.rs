//! The spike's go/no-go numbers on a 100k-entry folder open in 10 windows,
//! measured in Rust: `view()` alone, and a viewport change through the byte
//! bridge a native shell uses (encode event, update, view, bytes out).
//!
//! `cargo test --release -p dirfleet_ffi --test latency -- --ignored --nocapture`
use std::path::PathBuf;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Weak};
use std::time::{Duration, Instant};

use crux_core::Core;
use crux_core::bridge::{BincodeFfiFormat, FfiFormat};
use crux_core::effects::{EffectRouter, Routes};
use dirfleet_core::app::{DirFleet, Event, ViewModel};
use dirfleet_effects::Handlers;
use dirfleet_ffi::{CoreFfi, CruxShell};

const ENTRIES: usize = 100_000;
const RUNS: usize = 1000;
const WINDOWS: u32 = 10;

/// The flat folder `perf_tests` also uses, created once in the temp folder.
fn fixture() -> PathBuf {
    let dir = std::env::temp_dir().join(format!("lwa_fm_perf_flat_{ENTRIES}"));
    if !dir.join(".complete").exists() {
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("create fixture");
        for index in 0..ENTRIES {
            std::fs::write(dir.join(format!("file_{index:06}.txt")), b"x").expect("write fixture");
        }
        std::fs::write(dir.join(".complete"), b"").expect("mark fixture");
    }
    dir
}

fn percentiles(mut times: Vec<Duration>) -> (Duration, Duration, Duration) {
    times.sort_unstable();
    let at = |p: f64| times[((times.len() - 1) as f64 * p) as usize];
    (at(0.5), at(0.95), at(0.99))
}

fn encode<T: serde::Serialize>(value: &T) -> Vec<u8> {
    let mut bytes = Vec::new();
    BincodeFfiFormat::serialize(&mut bytes, value).expect("encode");
    bytes
}

fn decode_view(bytes: &[u8]) -> ViewModel {
    BincodeFfiFormat::deserialize(bytes).expect("decode view model")
}

/// Whether every window has listed most of the folder.
fn all_listed(view: &ViewModel) -> bool {
    view.windows.len() == WINDOWS as usize
        && view
            .windows
            .iter()
            .all(|window| window.active.total_rows as usize > ENTRIES / 2)
}

/// The viewport change of run `run`: scattered rows, in each window in turn.
/// Tab ids start at 1, one tab per window.
fn viewport(run: usize) -> Event {
    Event::ViewportChanged {
        tab: u32::try_from(run).expect("run fits") % WINDOWS + 1,
        first_row: u32::try_from(run * 97 % ENTRIES).expect("row fits"),
        rows: 40,
    }
}

fn wait_until(what: &str, done: impl Fn() -> bool) {
    let deadline = Instant::now() + Duration::from_secs(60);
    while !done() {
        assert!(Instant::now() < deadline, "timed out waiting for {what}");
        std::thread::sleep(Duration::from_millis(10));
    }
}

/// A native shell that only counts renders.
struct Renders(AtomicUsize);

impl CruxShell for Renders {
    fn process_effects(&self, _bytes: Vec<u8>) {
        self.0.fetch_add(1, Ordering::SeqCst);
    }
}

#[derive(Clone)]
struct RustRoutes {
    handlers: Arc<Handlers>,
}

impl Routes<DirFleet> for RustRoutes {
    fn new(router: Weak<EffectRouter<DirFleet, Self>>) -> Self {
        Self {
            handlers: Arc::new(Handlers::new(&router, None)),
        }
    }
}

#[test]
#[ignore = "spike measurement; run explicitly in release"]
fn view_and_bridge_latency_on_a_100k_folder() {
    let folder = fixture().to_string_lossy().into_owned();

    // view() as an in-process Rust shell (egui) calls it.
    let router = EffectRouter::new(Core::<DirFleet>::new(), |routes: RustRoutes| {
        move |effect| {
            let _ = routes.handlers.handle(effect);
        }
    });
    for _ in 0..WINDOWS {
        router.update(Event::NewWindow {
            path: Some(folder.clone()),
        });
    }
    wait_until("the listings", || all_listed(&router.view()));
    let mut times = Vec::with_capacity(RUNS);
    for run in 0..RUNS {
        router.update(viewport(run));
        let started = Instant::now();
        let view = std::hint::black_box(router.view());
        times.push(started.elapsed());
        // 40 in sight: those, a screen each way and half a screen's step.
        assert!(view.windows.iter().all(|w| w.active.rows.len() <= 140));
    }
    let (p50, p95, p99) = percentiles(times);
    eprintln!("spike view() typed            p50 {p50:?} p95 {p95:?} p99 {p99:?}");

    // The byte bridge a native shell uses.
    let renders = Arc::new(Renders(AtomicUsize::new(0)));
    let core = CoreFfi::new(renders.clone());
    for _ in 0..WINDOWS {
        let _ = core.update(&encode(&Event::NewWindow {
            path: Some(folder.clone()),
        }));
    }
    wait_until("the bridged listings", || {
        all_listed(&decode_view(&core.view()))
    });
    let mut times = Vec::with_capacity(RUNS);
    let mut bytes = 0;
    for run in 0..RUNS {
        let started = Instant::now();
        let _ = core.update(&encode(&viewport(run)));
        let view = core.view();
        times.push(started.elapsed());
        bytes = view.len();
    }
    let (p50, p95, p99) = percentiles(times);
    eprintln!("spike bridge update+view      p50 {p50:?} p95 {p95:?} p99 {p99:?} ({bytes} bytes)");
    assert!(
        renders.0.load(Ordering::SeqCst) > 0,
        "renders reached the shell"
    );
}

/// One window on the 100k folder with every row selected: what a view and
/// the events of a scroll, a hover and a click cost then, with the inspector
/// closed and open.
#[test]
#[ignore = "measurement; run explicitly in release"]
fn view_and_events_with_everything_selected() {
    let folder = fixture().to_string_lossy().into_owned();
    let router = EffectRouter::new(Core::<DirFleet>::new(), |routes: RustRoutes| {
        move |effect| {
            let _ = routes.handlers.handle(effect);
        }
    });
    router.update(Event::NewWindow { path: Some(folder) });
    wait_until("the listing", || {
        router
            .view()
            .windows
            .first()
            .is_some_and(|window| window.active.total_rows as usize > ENTRIES / 2)
    });
    let tab = router.view().windows[0].active.id;
    let measure = |name: &str, runs: usize, act: &dyn Fn(usize)| {
        let mut times = Vec::with_capacity(runs);
        for run in 0..runs {
            let started = Instant::now();
            act(run);
            times.push(started.elapsed());
        }
        let (p50, p95, p99) = percentiles(times);
        eprintln!("selected {name:<28} p50 {p50:?} p95 {p95:?} p99 {p99:?}");
    };
    for inspector in [false, true] {
        router.update(Event::SetInspector { shown: inspector });
        router.update(Event::SelectAll { tab });
        let selected = router.view().windows[0].active.selected_count;
        assert!(selected as usize > ENTRIES / 2, "everything is selected");
        eprintln!("inspector {}", if inspector { "open" } else { "closed" });
        measure("view()", 200, &|_| {
            std::hint::black_box(router.view());
        });
        measure("viewport + view()", 200, &|run| {
            router.update(Event::ViewportChanged {
                tab,
                first_row: u32::try_from(run * 97 % ENTRIES).expect("row fits"),
                rows: 40,
            });
            std::hint::black_box(router.view());
        });
        measure("hover", 200, &|run| {
            router.update(Event::HoverRow {
                tab,
                row: u32::try_from(run % 40).expect("row fits"),
                inside: true,
            });
        });
        measure("click + view(), select all", 20, &|run| {
            router.update(Event::Click {
                tab,
                row: u32::try_from(run).expect("row fits"),
                command: false,
                shift: false,
            });
            std::hint::black_box(router.view());
            router.update(Event::SelectAll { tab });
        });
    }
}

/// A small folder to leave the large one for, made once beside it.
fn small_folder() -> PathBuf {
    let dir = std::env::temp_dir().join("lwa_fm_perf_small");
    std::fs::create_dir_all(&dir).expect("create the small folder");
    for name in ["a.txt", "b.txt", "c.txt"] {
        std::fs::write(dir.join(name), b"x").expect("write");
    }
    dir
}

/// A tree of `FOLDERS` folders with `PER_FOLDER` files each, made once.
fn tree() -> PathBuf {
    const FOLDERS: usize = 200;
    const PER_FOLDER: usize = 500;
    let dir = std::env::temp_dir().join(format!("lwa_fm_perf_tree_{FOLDERS}x{PER_FOLDER}"));
    if !dir.join(".complete").exists() {
        let _ = std::fs::remove_dir_all(&dir);
        for folder in 0..FOLDERS {
            let sub = dir.join(format!("folder_{folder:03}"));
            std::fs::create_dir_all(&sub).expect("create fixture");
            for file in 0..PER_FOLDER {
                std::fs::write(sub.join(format!("file_{file:04}.txt")), b"x")
                    .expect("write fixture");
            }
        }
        std::fs::write(dir.join(".complete"), b"").expect("mark fixture");
    }
    dir
}

/// What browsing a 100k folder costs in folders read from the disk and in
/// time until its rows show: opening it, leaving and coming back, a file
/// appearing in it, typing a search, and searching a tree below a folder.
/// The numbers the listing pipeline's changes are judged by.
///
/// `cargo test --release -p dirfleet_ffi --test latency browsing -- --ignored --nocapture`
#[test]
#[ignore = "measurement; run explicitly in release"]
#[allow(clippy::too_many_lines, reason = "one scenario, stage after stage")]
fn browsing_a_100k_folder() {
    let folder = fixture();
    let (small, tree) = (small_folder(), tree());
    let router = EffectRouter::new(Core::<DirFleet>::new(), |routes: RustRoutes| {
        move |effect| {
            let _ = routes.handlers.handle(effect);
        }
    });
    let shown = || router.view().windows[0].active.clone();
    // Waits for `done`, looking often: the times here are milliseconds.
    let until = |what: &str, done: &dyn Fn(&dirfleet_core::app::TabViewModel) -> bool| {
        let started = Instant::now();
        loop {
            if done(&shown()) {
                return started.elapsed();
            }
            assert!(
                started.elapsed() < Duration::from_secs(120),
                "timed out waiting for {what}"
            );
            std::thread::sleep(Duration::from_micros(200));
        }
    };
    // Nothing read and nothing loading for a while: the watcher's own
    // second read has come too.
    let settle = || {
        let mut reads = dirfleet_effects::listing_io::folders_read();
        let mut quiet = Instant::now();
        while quiet.elapsed() < Duration::from_millis(600) {
            std::thread::sleep(Duration::from_millis(5));
            let now = dirfleet_effects::listing_io::folders_read();
            if now != reads || shown().loading {
                reads = now;
                quiet = Instant::now();
            }
        }
    };
    let reads = dirfleet_effects::listing_io::folders_read;
    let report = |stage: &str, rows: Duration, read_before: u64| {
        settle();
        eprintln!(
            "browsing {stage:<34} rows after {rows:>12?}  folders read {}",
            reads() - read_before
        );
    };
    let listed = |tab: &dirfleet_core::app::TabViewModel| tab.total_rows as usize > ENTRIES / 2;

    let before = reads();
    let started = Instant::now();
    router.update(Event::NewWindow {
        path: Some(folder.to_string_lossy().into_owned()),
    });
    let _ = until("the listing", &listed);
    report("open", started.elapsed(), before);
    let tab = shown().id;
    let total = shown().total_rows;

    router.update(Event::Navigate {
        tab,
        path: small.to_string_lossy().into_owned(),
    });
    let _ = until("the small folder", &|tab| tab.total_rows == 3);
    settle();
    let before = reads();
    let started = Instant::now();
    router.update(Event::Back { tab });
    let _ = until("the folder again", &|tab| tab.total_rows == total);
    report("leave and come back", started.elapsed(), before);

    // A file appears, and goes again so the fixture stays as it was.
    let extra = folder.join("zz_browsing_extra.txt");
    let before = reads();
    let started = Instant::now();
    std::fs::write(&extra, b"x").expect("write");
    let _ = until("the new file", &|tab| tab.total_rows == total + 1);
    report("a file appears", started.elapsed(), before);
    let before = reads();
    let started = Instant::now();
    std::fs::remove_file(&extra).expect("remove");
    let _ = until("the file to go", &|tab| tab.total_rows == total);
    report("a file goes", started.elapsed(), before);

    // Five keystrokes, each waited for.
    let before = reads();
    let started = Instant::now();
    for typed in ["f", "fi", "fil", "file", "file_0"] {
        router.update(Event::SetSearchText {
            tab,
            text: typed.to_owned(),
        });
        let _ = until("the filtered rows", &|tab| {
            !tab.loading
                && tab
                    .search
                    .as_ref()
                    .is_some_and(|search| search.text == typed)
        });
    }
    report("type five letters", started.elapsed(), before);
    router.update(Event::CloseSearch { tab });
    settle();

    // A search through the 100k files of a tree.
    router.update(Event::Navigate {
        tab,
        path: tree.to_string_lossy().into_owned(),
    });
    let _ = until("the tree's folders", &|tab| tab.total_rows == 200);
    settle();
    let started = Instant::now();
    router.update(Event::SetSearchText {
        tab,
        text: "file_0001".to_owned(),
    });
    router.update(Event::SetSearchDepth { tab, depth: 2 });
    let _ = until("the files found", &|tab| {
        tab.total_rows == 200
            && tab.show_folder
            && tab.search.as_ref().is_some_and(|search| !search.searching)
    });
    eprintln!(
        "browsing {:<34} rows after {:>12?}",
        "search a 100k tree",
        started.elapsed()
    );
}

/// What the core does with a listing that comes back after a read while
/// every one of 100k rows is selected: when it is the listing the tab
/// already shows (a folder read again and found unchanged) and when it is
/// an equal one made anew, whose selection is found again by name. Both
/// run on the thread that delivers the listing, with the core locked.
///
/// `cargo test --release -p dirfleet_ffi --test latency unchanged -- --ignored --nocapture`
#[test]
#[ignore = "measurement; run explicitly in release"]
fn an_unchanged_listing_with_everything_selected() {
    use crux_core::App as _;
    use dirfleet_core::app::{Effect, ListDirOutput, Model};
    use dirfleet_core::listing::{DirEntry, Listing};

    let app = DirFleet;
    let mut model = Model::default();
    let _ = app.update(Event::NewWindow { path: None }, &mut model);
    let tab = app.view(&model).windows[0].active.id;
    let entries: Vec<DirEntry> = (0..ENTRIES)
        .map(|index| DirEntry::test_new(&format!("/x/file_{index:06}.txt")))
        .collect();
    let kept = Arc::new(Listing::from_entries(&entries));
    let order: Vec<u32> = (0..u32::try_from(ENTRIES).expect("fits")).collect();
    // Answers the read `event` asks for with `listing`, and returns how
    // long the core took with the answer.
    let answer = |model: &mut Model, event: Event, listing: Arc<Listing>| {
        let mut cmd = app.update(event, model);
        let mut list = cmd
            .effects()
            .find_map(|effect| match effect {
                Effect::ListDir(request) => Some(request),
                _ => None,
            })
            .expect("the folder is listed");
        let view = list.operation.view.clone();
        list.resolve(ListDirOutput::Listed {
            listing,
            order: order.clone(),
            view,
            opened: Arc::default(),
        })
        .expect("listing resolves");
        let listed = cmd.events().next().expect("the listing comes back");
        let started = Instant::now();
        let _ = app.update(listed, model);
        let took = started.elapsed();
        if matches!(app.view(model).windows[0].active.selected_count, 0) {
            let _ = app.update(Event::SelectAll { tab }, model);
        }
        took
    };
    let _ = answer(
        &mut model,
        Event::Navigate {
            tab,
            path: "/x".into(),
        },
        Arc::clone(&kept),
    );
    assert_eq!(
        app.view(&model).windows[0].active.selected_count as usize,
        ENTRIES
    );
    for (name, same) in [("the same listing", true), ("an equal listing", false)] {
        let mut times = Vec::new();
        for _ in 0..20 {
            // An equal listing becomes the one shown: the next is new again.
            let listing = if same {
                Arc::clone(&kept)
            } else {
                Arc::new(Listing::from_entries(&entries))
            };
            times.push(answer(&mut model, Event::Refresh { tab }, listing));
        }
        let (p50, p95, _) = percentiles(times);
        eprintln!("selected, {name:<24} p50 {p50:?} p95 {p95:?}");
        assert_eq!(
            app.view(&model).windows[0].active.selected_count as usize,
            ENTRIES,
            "the selection stays"
        );
    }
}

/// One window on the 100k folder: how long reversing the order takes, and
/// coming Back into the folder with every row selected.
#[test]
#[ignore = "measurement; run explicitly in release"]
fn reversing_and_coming_back_on_a_100k_folder() {
    let folder = fixture().to_string_lossy().into_owned();
    let router = EffectRouter::new(Core::<DirFleet>::new(), |routes: RustRoutes| {
        move |effect| {
            let _ = routes.handlers.handle(effect);
        }
    });
    router.update(Event::NewWindow { path: Some(folder) });
    let shown = || router.view().windows[0].active.clone();
    wait_until("the listing", || {
        router
            .view()
            .windows
            .first()
            .is_some_and(|window| window.active.total_rows as usize > ENTRIES / 2)
    });
    let tab = shown().id;
    // Whatever the fixture's names are: the first row changes and comes back.
    let first = || shown().rows.first().map(|row| row.name.clone());
    let top = first();
    let started = Instant::now();
    router.update(Event::SetReverse { tab, reverse: true });
    wait_until("the reversed order", || first() != top);
    eprintln!("100k reverse                  {:?}", started.elapsed());
    router.update(Event::SetReverse {
        tab,
        reverse: false,
    });
    wait_until("the order again", || first() == top);

    router.update(Event::SelectAll { tab });
    let total = shown().total_rows;
    router.update(Event::Navigate {
        tab,
        path: std::env::temp_dir().to_string_lossy().into_owned(),
    });
    wait_until("another folder", || shown().total_rows != total);
    let started = Instant::now();
    router.update(Event::Back { tab });
    wait_until("the folder again, selected", || {
        let tab = shown();
        tab.total_rows == total && tab.selected_count == total
    });
    eprintln!("100k back, all selected       {:?}", started.elapsed());
}
