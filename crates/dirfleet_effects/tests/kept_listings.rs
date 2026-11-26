//! What the kept listings save, through the core and the handlers as a
//! shell runs them. One test, alone in its process: it counts every folder
//! the process reads.
use std::sync::{Arc, Weak};
use std::time::{Duration, Instant};

use crux_core::Core;
use crux_core::effects::{EffectRouter, Routes};
use dirfleet_core::app::{DirFleet, Event, TabViewModel};
use dirfleet_effects::Handlers;
use dirfleet_effects::listing_io::folders_read;

#[derive(Clone)]
struct TestRoutes {
    handlers: Arc<Handlers>,
}

impl Routes<DirFleet> for TestRoutes {
    fn new(router: Weak<EffectRouter<DirFleet, Self>>) -> Self {
        Self {
            handlers: Arc::new(Handlers::new(&router, None)),
        }
    }
}

type Router = EffectRouter<DirFleet, TestRoutes>;

fn wait_for(router: &Router, what: &str, done: impl Fn(&TabViewModel) -> bool) -> TabViewModel {
    let deadline = Instant::now() + Duration::from_secs(20);
    loop {
        let view = router.view().windows.first().map(|w| w.active.clone());
        if let Some(view) = view.as_ref().filter(|view| done(view)) {
            return view.clone();
        }
        assert!(
            Instant::now() < deadline,
            "timed out waiting for {what}: {view:?}"
        );
        std::thread::sleep(Duration::from_millis(10));
    }
}

/// Waits until nothing is being read and no read has come for a while:
/// the read that follows a watcher starting has been made too.
fn settle(router: &Router) {
    let mut reads = folders_read();
    let mut quiet = Instant::now();
    while quiet.elapsed() < Duration::from_millis(700) {
        std::thread::sleep(Duration::from_millis(10));
        let now = folders_read();
        let loading = router
            .view()
            .windows
            .first()
            .is_some_and(|window| window.active.loading);
        if now != reads || loading {
            reads = now;
            quiet = Instant::now();
        }
    }
}

fn names(view: &TabViewModel) -> Vec<&str> {
    view.rows.iter().map(|row| row.name.as_str()).collect()
}

#[test]
fn a_folder_gone_back_to_shows_from_what_was_kept_and_changes_are_patched_in() {
    let dir = tempfile::tempdir().expect("temp dir");
    let (a, b) = (dir.path().join("a"), dir.path().join("b"));
    std::fs::create_dir_all(&a).expect("create");
    std::fs::create_dir_all(&b).expect("create");
    std::fs::write(a.join("one.txt"), b"1").expect("write");
    std::fs::write(b.join("other.txt"), b"1").expect("write");
    let path = |folder: &std::path::Path| folder.to_string_lossy().into_owned();

    let router = EffectRouter::new(Core::new(), |routes: TestRoutes| {
        move |effect| {
            let _ = routes.handlers.handle(effect);
        }
    });
    router.update(Event::NewWindow {
        path: Some(path(&a)),
    });
    let first = wait_for(&router, "the folder", |v| names(v) == ["one.txt"]);
    let tab = first.id;
    // The folder is read, and again once it is watched; the system may
    // also still report the making of the folder itself.
    settle(&router);

    router.update(Event::Navigate {
        tab,
        path: path(&b),
    });
    let _ = wait_for(&router, "the other folder", |v| names(v) == ["other.txt"]);
    settle(&router);

    // Back: the kept listing shows, and only the watcher's start reads.
    let before = folders_read();
    router.update(Event::Back { tab });
    let _ = wait_for(&router, "the folder again", |v| names(v) == ["one.txt"]);
    settle(&router);
    assert_eq!(
        folders_read() - before,
        1,
        "the folder gone back to is read once, not twice"
    );

    // What the watcher sees is patched into the kept listing: the rows
    // follow without the folder being read.
    let before = folders_read();
    std::fs::write(a.join("two.txt"), b"22").expect("write");
    let _ = wait_for(&router, "the new file", |v| {
        names(v) == ["one.txt", "two.txt"]
    });
    std::fs::write(a.join("one.txt"), b"longer").expect("write");
    let size = first.rows[0].cells.clone();
    let _ = wait_for(&router, "the file's new size", |v| {
        v.rows.first().is_some_and(|row| row.cells != size)
    });
    std::fs::remove_file(a.join("two.txt")).expect("remove");
    let _ = wait_for(&router, "the file to go", |v| names(v) == ["one.txt"]);
    settle(&router);
    assert_eq!(folders_read() - before, 0, "changes were patched in");

    // A renamed file is not followed entry by entry on every system: the
    // folder is read then, and shows right either way.
    std::fs::rename(a.join("one.txt"), a.join("renamed.txt")).expect("rename");
    let _ = wait_for(&router, "the new name", |v| names(v) == ["renamed.txt"]);

    // Refresh always reads the disk.
    settle(&router);
    let before = folders_read();
    router.update(Event::Refresh { tab });
    settle(&router);
    assert_eq!(folders_read() - before, 1, "Refresh reads the folder");
}
