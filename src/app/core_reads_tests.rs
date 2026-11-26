//! What a tab shows is read by the core, whatever it shows: these drive the
//! app as its frames do and look at where the rows came from.
use std::path::{Path, PathBuf};
use std::sync::Arc;

use egui::Context;

use super::commands::{ActionToPerform, COMMANDS_QUEUE, TabAction, TabTarget};
use super::dock::{TabData, TabId, Workspace};
use super::{App, Locations};
use crate::helper::DataHolder;
use crate::locations::Location;

fn folder(name: &str, files: &[&str]) -> PathBuf {
    let folder =
        std::env::temp_dir().join(format!("dirfleet_core_reads_{name}_{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&folder);
    std::fs::create_dir_all(&folder).expect("creates");
    for file in files {
        std::fs::write(folder.join(file), file).expect("writes");
    }
    folder
}

/// Frames until `done`.
fn run(app: &mut App, ctx: &Context, what: &str, done: &dyn Fn(&mut App) -> bool) {
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(60);
    while !done(app) {
        assert!(std::time::Instant::now() < deadline, "never {what}");
        std::thread::sleep(std::time::Duration::from_millis(5));
        app.drain_command_queue(ctx);
    }
}

/// The names the tab shows, sorted, once it has stopped loading.
fn shown(app: &mut App, id: TabId) -> Option<Vec<String>> {
    let tab = app.tabs.get_tab_by_id(id)?;
    if tab.load.is_loading() {
        return None;
    }
    let mut names: Vec<String> = tab
        .visible_entries
        .iter()
        .map(|&entry| tab.listing.name(entry as usize).to_owned())
        .collect();
    names.sort_unstable();
    Some(names)
}

fn shows(app: &mut App, id: TabId, names: &[&str]) -> bool {
    shown(app, id).is_some_and(|shown| shown == names)
}

/// Whether the rows the tab shows are the core's own listing.
fn from_the_core(app: &mut App, id: TabId) -> bool {
    let Some(core) = app
        .tabs
        .shown_in_core(id)
        .map(|tab| Arc::clone(&tab.shared.listing))
    else {
        return false;
    };
    app.tabs
        .get_tab_by_id(id)
        .is_some_and(|tab| Arc::ptr_eq(&tab.listing, &core))
}

fn act(app: &mut App, ctx: &Context, id: TabId, action: TabAction) {
    app.handle_action(
        ctx,
        ActionToPerform::TabAction(TabTarget::TabWithId(id), action),
    );
}

fn favorite(path: &Path) -> Location {
    Location::from_path(path, path.to_string_lossy())
}

#[test]
fn the_favorites_and_a_search_s_other_folders_are_read_by_the_core() {
    use crate::app::Search;
    use dirfleet_core::search::Chip;
    let _guard = egui_mev_test::snapshot_lock();
    while COMMANDS_QUEUE.pop().is_some() {}
    let here = folder("here", &["here.txt"]);
    let fav = folder("fav", &["fav.txt"]);
    let other = folder("other", &["other.txt"]);
    let mut tabs = Workspace::from_tabs(vec![TabData::from_path(&here)]);
    let id = tabs.get_current_index().expect("tab");
    let mut app = App {
        tabs,
        ..Default::default()
    };
    let ctx = Context::default();
    ctx.data_set_persisted(Locations {
        locations: vec![favorite(&fav), favorite(&other)],
    });
    run(&mut app, &ctx, "listed", &|app| {
        shows(app, id, &["here.txt"])
    });

    // "Search favorites": every favorite's files, read together.
    act(&mut app, &ctx, id, TabAction::SearchInFavorites(true));
    run(&mut app, &ctx, "showed the favorites", &|app| {
        shows(app, id, &["fav.txt", "other.txt"])
    });
    assert!(from_the_core(&mut app, id));
    assert!(
        app.tabs
            .get_tab_by_id(id)
            .expect("tab")
            .current_path
            .multiple_paths()
    );

    // ... and back to the folder the tab was in.
    act(&mut app, &ctx, id, TabAction::SearchInFavorites(false));
    run(&mut app, &ctx, "showed the folder again", &|app| {
        shows(app, id, &["here.txt"])
    });
    assert!(from_the_core(&mut app, id));

    // A search that takes in another folder (`in:`).
    app.tabs.get_tab_by_id(id).expect("tab").search = Some(Search {
        value: "txt".into(),
        chips: vec![Chip::In(other)],
        ..Search::default()
    });
    act(&mut app, &ctx, id, TabAction::FilterChanged);
    run(&mut app, &ctx, "searched the other folder too", &|app| {
        shows(app, id, &["here.txt", "other.txt"])
    });
    assert!(from_the_core(&mut app, id));
    for folder in [here, fav] {
        let _ = std::fs::remove_dir_all(folder);
    }
    while COMMANDS_QUEUE.pop().is_some() {}
}

#[test]
fn the_trash_is_read_by_the_core() {
    use super::dock::CurrentPath;
    let _guard = egui_mev_test::snapshot_lock();
    while COMMANDS_QUEUE.pop().is_some() {}
    let here = folder("before_trash", &["here.txt"]);
    let mut tabs = Workspace::from_tabs(vec![TabData::from_path(&here)]);
    let id = tabs.get_current_index().expect("tab");
    let mut app = App {
        tabs,
        ..Default::default()
    };
    let ctx = Context::default();
    run(&mut app, &ctx, "listed", &|app| {
        shows(app, id, &["here.txt"])
    });

    // Whatever the Trash holds, or even when it may not be read (a Mac
    // without Full Disk Access, which says so in a toast): the tab stops
    // waiting and shows what the core has.
    act(
        &mut app,
        &ctx,
        id,
        TabAction::ChangePaths(CurrentPath::Trash),
    );
    run(&mut app, &ctx, "showed the Trash", &|app| {
        shown(app, id).is_some()
            && app
                .tabs
                .shown_in_core(id)
                .is_some_and(|tab| tab.in_trash && !tab.loading)
    });
    assert!(from_the_core(&mut app, id));
    assert!(
        app.tabs
            .get_tab_by_id(id)
            .expect("tab")
            .current_path
            .is_trash()
    );

    // Back in the folder, which the core reads again.
    act(
        &mut app,
        &ctx,
        id,
        TabAction::ChangePaths(CurrentPath::One(here.clone())),
    );
    run(&mut app, &ctx, "showed the folder again", &|app| {
        shows(app, id, &["here.txt"])
    });
    assert!(from_the_core(&mut app, id));
    let _ = std::fs::remove_dir_all(here);
    // A toast about the Trash is not for the tests that follow.
    super::PENDING_TOASTS
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .clear();
    while COMMANDS_QUEUE.pop().is_some() {}
}

#[test]
fn a_tab_behind_another_is_read_when_it_is_shown() {
    let _guard = egui_mev_test::snapshot_lock();
    while COMMANDS_QUEUE.pop().is_some() {}
    let front = folder("front", &["front.txt"]);
    let behind = folder("behind", &["behind.txt"]);
    let (first, second) = (TabData::from_path(&front), TabData::from_path(&behind));
    let ids = [first.id, second.id];
    let mut tabs = Workspace::from_tabs(vec![first, second]);
    let shown_id = tabs.get_current_index().expect("tab");
    let hidden_id = ids
        .into_iter()
        .find(|id| *id != shown_id)
        .expect("the other tab");
    let mut app = App {
        tabs,
        ..Default::default()
    };
    let ctx = Context::default();

    let shown_name = if shown_id == ids[0] {
        "front.txt"
    } else {
        "behind.txt"
    };
    run(&mut app, &ctx, "listed the tab in front", &|app| {
        shows(app, shown_id, &[shown_name])
    });

    // Nothing shows the other tab: egui has the core's rows only of what
    // its panes show, so a refresh waits for the tab to come to the front.
    assert!(app.tabs.shown_in_core(hidden_id).is_none());
    act(&mut app, &ctx, hidden_id, TabAction::RequestFilesRefresh);
    let tab = app.tabs.get_tab_by_id(hidden_id).expect("tab");
    assert!(tab.refresh_when_shown);
    assert!(tab.visible_entries.is_empty() && !tab.load.is_loading());

    // Shown: the files view asks again when it draws the tab.
    app.tabs
        .send_to_core(dirfleet_core::app::Event::ActivateTab {
            tab: hidden_id.number(),
        });
    assert!(app.tabs.shown_in_core(hidden_id).is_some());
    act(&mut app, &ctx, hidden_id, TabAction::RequestFilesRefresh);
    let name = if hidden_id == ids[0] {
        "front.txt"
    } else {
        "behind.txt"
    };
    run(&mut app, &ctx, "listed the tab", &|app| {
        shows(app, hidden_id, &[name])
    });
    assert!(from_the_core(&mut app, hidden_id));
    for folder in [front, behind] {
        let _ = std::fs::remove_dir_all(folder);
    }
    while COMMANDS_QUEUE.pop().is_some() {}
}
