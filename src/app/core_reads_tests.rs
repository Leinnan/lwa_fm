//! What a tab shows is read by the core, whatever it shows: these drive the
//! app as its frames do and look at where the rows came from.
use std::path::PathBuf;
use std::sync::Arc;

use egui::Context;

use super::App;
use super::commands::{ActionToPerform, TabAction, TabTarget};
use super::dock::{CurrentPath, TabData, TabId, Workspace};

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
        .rows
        .order
        .iter()
        .map(|&entry| tab.rows.listing.name(entry as usize).to_owned())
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
        .is_some_and(|tab| Arc::ptr_eq(&tab.rows.listing, &core))
}

fn act(app: &mut App, ctx: &Context, id: TabId, action: TabAction) {
    app.handle_action(
        ctx,
        ActionToPerform::TabAction(TabTarget::TabWithId(id), action),
    );
}

#[test]
fn the_favorites_and_a_search_s_other_folders_are_read_by_the_core() {
    use crate::app::Search;
    use dirfleet_core::search::Chip;
    let _guard = egui_mev_test::snapshot_lock();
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
    for folder in [&fav, &other] {
        app.tabs
            .send_to_core(dirfleet_core::app::Event::AddFavorite {
                path: folder.to_string_lossy().into_owned(),
            });
    }
    run(&mut app, &ctx, "listed", &|app| {
        shows(app, id, &["here.txt"])
    });

    // "Search favorites" with no query awaits input instead of dumping every
    // favorite directory's contents.
    act(&mut app, &ctx, id, TabAction::SearchInFavorites(true));
    run(&mut app, &ctx, "awaited query in favorites", &|app| {
        app.tabs
            .shown_in_core(id)
            .and_then(|t| t.search.as_ref())
            .is_some_and(|s| s.awaiting_query)
    });
    assert!(
        app.tabs
            .get_tab_by_id(id)
            .expect("tab")
            .current_path
            .multiple_paths()
    );

    // Entering a query searches every favorite's files together.
    app.tabs.edit_search(
        id,
        Some(&Search {
            value: "txt".into(),
            ..Search::default()
        }),
        true,
    );
    run(&mut app, &ctx, "showed the favorites", &|app| {
        shows(app, id, &["fav.txt", "other.txt"])
    });
    assert!(from_the_core(&mut app, id));

    // Clearing the query in Favorites returns to awaiting_query (no dump!).
    app.tabs.edit_search(id, Some(&Search::default()), true);
    run(&mut app, &ctx, "cleared favorites query without dumping", &|app| {
        app.tabs
            .shown_in_core(id)
            .and_then(|t| t.search.as_ref())
            .is_some_and(|s| s.awaiting_query)
            && shows(app, id, &[])
    });

    // ... and back to the folder the tab was in.
    act(&mut app, &ctx, id, TabAction::SearchInFavorites(false));
    run(&mut app, &ctx, "showed the folder again", &|app| {
        shows(app, id, &["here.txt"])
    });
    assert!(from_the_core(&mut app, id));

    // A search that takes in another folder (`in:`).
    app.tabs.edit_search(
        id,
        Some(&Search {
            value: "txt".into(),
            chips: vec![Chip::In(other)],
            ..Search::default()
        }),
        true,
    );
    run(&mut app, &ctx, "searched the other folder too", &|app| {
        shows(app, id, &["here.txt", "other.txt"])
    });
    assert!(from_the_core(&mut app, id));
    for folder in [here, fav] {
        let _ = std::fs::remove_dir_all(folder);
    }
}

#[test]
fn a_search_follows_changes_in_its_subfolders_and_other_folders_through_the_core() {
    use crate::app::Search;
    use dirfleet_core::search::Chip;
    let _guard = egui_mev_test::snapshot_lock();
    let here = folder("live_here", &["here.txt"]);
    let inner = here.join("deep").join("inner");
    std::fs::create_dir_all(&inner).expect("creates");
    let other = folder("live_other", &["other.txt"]);
    let mut tabs = Workspace::from_tabs(vec![TabData::from_path(&here)]);
    let id = tabs.get_current_index().expect("tab");
    let mut app = App {
        tabs,
        ..Default::default()
    };
    let ctx = Context::default();
    run(&mut app, &ctx, "listed", &|app| {
        shows(app, id, &["deep", "here.txt"])
    });

    // A search three folders deep shows what is made deep down.
    app.tabs.edit_search(
        id,
        Some(&Search {
            value: "txt".into(),
            depth: 3,
            ..Search::default()
        }),
        true,
    );
    run(&mut app, &ctx, "searched the subfolders", &|app| {
        shows(app, id, &["here.txt"])
    });
    std::fs::write(inner.join("deep.txt"), "deep").expect("writes");
    run(&mut app, &ctx, "showed the new file deep down", &|app| {
        shows(app, id, &["deep.txt", "here.txt"])
    });

    // A search taking in another folder shows what is made there.
    app.tabs.edit_search(
        id,
        Some(&Search {
            value: "txt".into(),
            chips: vec![Chip::In(other.clone())],
            ..Search::default()
        }),
        true,
    );
    run(&mut app, &ctx, "searched the other folder too", &|app| {
        shows(app, id, &["here.txt", "other.txt"])
    });
    std::fs::write(other.join("later.txt"), "later").expect("writes");
    run(
        &mut app,
        &ctx,
        "showed the new file in the other folder",
        &|app| shows(app, id, &["here.txt", "later.txt", "other.txt"]),
    );
    assert!(from_the_core(&mut app, id));
    for folder in [here, other] {
        let _ = std::fs::remove_dir_all(folder);
    }
}

#[test]
fn the_trash_is_read_by_the_core() {
    use super::dock::CurrentPath;
    let _guard = egui_mev_test::snapshot_lock();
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
}

#[test]
fn a_tab_behind_another_is_read_when_it_is_shown() {
    let _guard = egui_mev_test::snapshot_lock();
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
    assert!(tab.rows.order.is_empty() && !tab.load.is_loading());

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
}

#[test]
fn favorites_are_added_and_removed_through_the_core() {
    use crate::locations::Locations;
    let _guard = egui_mev_test::snapshot_lock();
    let here = folder("favorite_here", &["a.txt"]);
    let tabs = Workspace::from_tabs(vec![TabData::from_path(&here)]);
    let mut app = App {
        tabs,
        ..Default::default()
    };
    let ctx = Context::default();
    let path = here.to_string_lossy().into_owned();
    app.handle_action(&ctx, ActionToPerform::AddToFavorites(path.clone().into()));
    app.handle_action(&ctx, ActionToPerform::AddToFavorites(path.clone().into()));
    run(&mut app, &ctx, "added", &|_| {
        Locations::favorites(&ctx).paths() == [here.clone()]
    });
    assert_eq!(app.tabs.core_view().favorites.len(), 1, "added once");
    app.handle_action(&ctx, ActionToPerform::RemoveFromFavorites(path.into()));
    run(&mut app, &ctx, "removed", &|_| {
        Locations::favorites(&ctx).locations.is_empty()
    });
    let _ = std::fs::remove_dir_all(&here);
}

#[test]
fn recent_folders_are_the_core_s() {
    let _guard = egui_mev_test::snapshot_lock();
    let first = folder("recent_first", &["a.txt"]);
    let second = folder("recent_second", &["b.txt"]);
    let mut tabs = Workspace::from_tabs(vec![TabData::from_path(&first)]);
    let id = tabs.get_current_index().expect("tab");
    let mut app = App {
        tabs,
        ..Default::default()
    };
    let ctx = Context::default();
    act(
        &mut app,
        &ctx,
        id,
        TabAction::ChangePaths(CurrentPath::One(second.clone())),
    );
    run(&mut app, &ctx, "went there", &|app| {
        app.tabs.recent().first() == Some(&second)
    });
    assert!(
        !app.shown_recent(Some(&second)).contains(&second),
        "the open folder is left out of the section"
    );
    let _ = std::fs::remove_dir_all(&first);
    let _ = std::fs::remove_dir_all(&second);
}

/// Waits until the tab shows its folder listed by the core.
fn listed(app: &mut App, ctx: &Context, id: TabId) {
    run(app, ctx, "listed", &|app| {
        app.tabs.shown_in_core(id).is_some_and(|tab| !tab.loading)
            && app.tabs.core_path(id).is_some()
    });
}

#[test]
fn list_and_grid_are_kept_by_the_core_for_the_folder() {
    use crate::app::keymap::Command;
    let _guard = egui_mev_test::snapshot_lock();
    let here = folder("view_toggle", &["a.txt"]);
    let mut tabs = Workspace::from_tabs(vec![TabData::from_path(&here)]);
    let id = tabs.get_current_index().expect("tab");
    let mut app = App {
        tabs,
        ..Default::default()
    };
    let ctx = Context::default();
    app.handle_action(
        &ctx,
        ActionToPerform::TabAction(TabTarget::TabWithId(id), TabAction::RequestFilesRefresh),
    );
    listed(&mut app, &ctx, id);
    app.run_command(&ctx, Command::ViewGrid);
    run(&mut app, &ctx, "a grid", &|app| {
        app.tabs
            .get_tab_by_id(id)
            .is_some_and(|tab| tab.display_type == crate::app::DisplayType::Icons)
    });
    assert!(app.tabs.has_folder_view(&here), "kept for the folder");
    app.run_command(&ctx, Command::ToggleHidden);
    run(&mut app, &ctx, "hidden items", &|app| {
        app.tabs
            .get_tab_by_id(id)
            .is_some_and(|tab| tab.show_hidden)
    });
    assert!(
        app.tabs
            .shown_in_core(id)
            .is_some_and(|tab| tab.view.show_hidden)
    );
    let _ = std::fs::remove_dir_all(&here);
}

#[test]
fn new_folder_defaults_reach_open_tabs() {
    let _guard = egui_mev_test::snapshot_lock();
    let here = folder("folder_defaults", &["a.txt"]);
    let mut tabs = Workspace::from_tabs(vec![TabData::from_path(&here)]);
    let id = tabs.get_current_index().expect("tab");
    let mut app = App {
        tabs,
        ..Default::default()
    };
    let ctx = Context::default();
    app.handle_action(
        &ctx,
        ActionToPerform::TabAction(TabTarget::TabWithId(id), TabAction::RequestFilesRefresh),
    );
    listed(&mut app, &ctx, id);
    let view = dirfleet_core::app::FolderView {
        display: crate::app::DisplayType::Icons,
        ..Default::default()
    };
    app.handle_action(
        &ctx,
        ActionToPerform::CoreEvent(Box::new(dirfleet_core::app::Event::SetFolderDefaults {
            view,
        })),
    );
    run(&mut app, &ctx, "the new defaults", &|app| {
        app.tabs
            .get_tab_by_id(id)
            .is_some_and(|tab| tab.display_type == crate::app::DisplayType::Icons)
    });
    assert_eq!(app.tabs.core_view().folder_defaults, view);
    let _ = std::fs::remove_dir_all(&here);
}

/// What the settings dialog and the panels change goes to the core, which
/// keeps it; what the core changes (its state loading, a restore) shows in
/// the dialog.
#[test]
fn settings_and_panels_are_kept_by_the_core() {
    let _guard = egui_mev_test::snapshot_lock();
    let mut app = App::default();
    let ctx = Context::default();
    app.drain_command_queue(&ctx);
    app.settings.core.confirm_trash = true;
    app.settings.core.icon_size = dirfleet_core::app::IconSize::Large;
    app.settings.panels.sidebar_width = 240.0;
    app.settings.inspector_visible = true;
    app.drain_command_queue(&ctx);
    let view = app.tabs.core_view();
    assert!(view.settings.confirm_trash);
    assert_eq!(view.settings.icon_size, dirfleet_core::app::IconSize::Large);
    assert!((view.panels.sidebar_width - 240.0).abs() < f32::EPSILON);
    assert!(view.inspector_shown);

    app.tabs
        .send_to_core(dirfleet_core::app::Event::RestoreDefaultSettings);
    run(&mut app, &ctx, "the defaults back", &|app| {
        !app.settings.core.confirm_trash
    });
    assert_eq!(
        app.settings.core.icon_size,
        dirfleet_core::app::IconSize::default()
    );
    assert_eq!(
        app.assets.icon_size(),
        dirfleet_core::app::IconSize::default()
    );
    assert!(
        (app.settings.panels.sidebar_width - 240.0).abs() < f32::EPSILON,
        "the panels aren't settings"
    );
}

/// The names the tab shows, in its order, once it has stopped loading.
fn in_order(app: &mut App, id: TabId) -> Option<Vec<String>> {
    let tab = app.tabs.get_tab_by_id(id)?;
    if tab.load.is_loading() {
        return None;
    }
    Some(
        tab.rows
            .order
            .iter()
            .map(|&entry| tab.rows.listing.name(entry as usize).to_owned())
            .collect(),
    )
}

/// Whether egui draws exactly the core's rows: its listing in its order.
fn the_core_s_rows(app: &mut App, id: TabId) -> bool {
    let Some(core) = app.tabs.shown_in_core(id).map(|tab| tab.shared.clone()) else {
        return false;
    };
    app.tabs
        .get_tab_by_id(id)
        .is_some_and(|tab| tab.rows == core)
}

#[test]
fn egui_draws_the_core_s_rows_as_it_sorts_hides_and_searches() {
    let _guard = egui_mev_test::snapshot_lock();
    let root = folder("rows", &["b.txt", "a.txt", ".hidden"]);
    std::fs::create_dir_all(root.join("sub")).expect("creates");
    let tab = TabData::from_path(&root);
    let id = tab.id;
    let mut app = App {
        tabs: Workspace::from_tabs(vec![tab]),
        ..Default::default()
    };
    let ctx = Context::default();
    run(&mut app, &ctx, "listed the folder", &|app| {
        in_order(app, id).is_some_and(|names| names == ["sub", "a.txt", "b.txt"])
    });
    assert!(the_core_s_rows(&mut app, id));

    // Reversed, with hidden items: folders stay first.
    let view = dirfleet_core::app::FolderView {
        show_hidden: true,
        invert: true,
        ..app.tabs.get_tab_by_id(id).expect("tab").folder_view
    };
    assert!(app.tabs.set_folder_view(id, view));
    act(&mut app, &ctx, id, TabAction::RequestFilesRefresh);
    run(&mut app, &ctx, "sorted and showed hidden items", &|app| {
        in_order(app, id).is_some_and(|names| names == ["sub", ".hidden", "b.txt", "a.txt"])
    });
    assert!(the_core_s_rows(&mut app, id));

    // A search leaves out what doesn't match, as the core filters it.
    app.tabs.edit_search(
        id,
        Some(&crate::app::Search {
            value: "a".into(),
            ..Default::default()
        }),
        true,
    );
    run(&mut app, &ctx, "searched", &|app| {
        in_order(app, id).is_some_and(|names| names == ["a.txt"])
    });
    assert!(the_core_s_rows(&mut app, id));
    let _ = std::fs::remove_dir_all(root);
}

/// The names egui draws selected in tab `id`.
fn selected(app: &mut App, id: TabId) -> Vec<String> {
    let Some(tab) = app.tabs.get_tab_by_id(id) else {
        return Vec::new();
    };
    tab.selection
        .rows()
        .filter_map(|row| tab.entry_at(row).map(|entry| entry.file_name.to_owned()))
        .collect()
}

#[test]
fn the_selection_is_the_core_s_and_follows_its_items_across_sorting_and_removal() {
    let _guard = egui_mev_test::snapshot_lock();
    let root = folder("selects", &["a.txt", "b.txt", "c.txt"]);
    let tab = TabData::from_path(&root);
    let id = tab.id;
    let mut app = App {
        tabs: Workspace::from_tabs(vec![tab]),
        ..Default::default()
    };
    let ctx = Context::default();
    run(&mut app, &ctx, "listed the folder", &|app| {
        in_order(app, id).is_some_and(|names| names == ["a.txt", "b.txt", "c.txt"])
    });
    // A click, as the files view sends it.
    app.tabs
        .get_tab_by_id(id)
        .expect("tab")
        .core_events
        .push(dirfleet_core::app::Event::Click {
            tab: id.number(),
            row: 1,
            command: false,
            shift: false,
        });
    app.tabs.send_collected_events();
    assert_eq!(selected(&mut app, id), ["b.txt"]);
    assert_eq!(app.tabs.shown_in_core(id).expect("shown").selected_count, 1);

    // Reversed, "b.txt" stays selected though its row moved.
    let view = dirfleet_core::app::FolderView {
        invert: true,
        ..app.tabs.get_tab_by_id(id).expect("tab").folder_view
    };
    assert!(app.tabs.set_folder_view(id, view));
    run(&mut app, &ctx, "reversed", &|app| {
        in_order(app, id).is_some_and(|names| names == ["c.txt", "b.txt", "a.txt"])
    });
    app.drain_command_queue(&ctx);
    assert_eq!(selected(&mut app, id), ["b.txt"]);

    // Gone from the disk, it is no longer selected.
    std::fs::remove_file(root.join("b.txt")).expect("removes");
    act(&mut app, &ctx, id, TabAction::RequestFilesRefresh);
    run(&mut app, &ctx, "read again", &|app| {
        in_order(app, id).is_some_and(|names| names == ["c.txt", "a.txt"])
    });
    app.drain_command_queue(&ctx);
    assert!(selected(&mut app, id).is_empty(), "nothing selected");
    let _ = std::fs::remove_dir_all(root);
}

#[test]
fn files_open_and_folders_open_elsewhere_through_the_core() {
    use dirfleet_core::app::{CommandId, Event};
    let _guard = egui_mev_test::snapshot_lock();
    let root = std::fs::canonicalize(folder("open_elsewhere", &["a.txt"])).expect("real path");
    let tab = TabData::from_path(&root);
    let id = tab.id;
    let mut app = App {
        tabs: Workspace::from_tabs(vec![tab]),
        ..Default::default()
    };
    let ctx = Context::default();
    run(&mut app, &ctx, "listed the folder", &|app| {
        shows(app, id, &["a.txt"])
    });
    let file = {
        let tab = app.tabs.get_tab_by_id(id).expect("tab");
        tab.entry_at(0)
            .map(|entry| entry.to_entry())
            .expect("entry")
    };
    let path = file.get_path().to_string_lossy().into_owned();

    // A double click hands the file to the core, which opens it.
    crate::app::dock::MyTabViewer::activate_entry_for_test(&ctx, &file, id.number());
    run(&mut app, &ctx, "opened", &|app| {
        app.tabs.opened.contains(&path)
    });

    // The folder menu's terminal and file manager entries.
    let here = root.to_string_lossy().into_owned();
    for event in [
        Event::OpenTerminalAt { path: here.clone() },
        Event::OpenInFileManager { path: here.clone() },
    ] {
        ActionToPerform::CoreEvent(Box::new(event)).schedule(&ctx);
    }
    let terminal = app.tabs.core_view().settings.terminal.clone();
    run(&mut app, &ctx, "opened a terminal", &|app| {
        app.tabs
            .terminals
            .contains(&(here.clone(), terminal.clone()))
    });
    run(&mut app, &ctx, "showed the folder", &|app| {
        app.tabs.shown_folders.contains(&here)
    });

    // Copy as Path copies what the core says for the selection.
    app.tabs.send_to_core(Event::Click {
        tab: id.number(),
        row: 0,
        command: false,
        shift: false,
    });
    app.run_core_id(&ctx, CommandId::CopyAsPath);
    run(&mut app, &ctx, "copied", &|app| {
        app.tabs.copied.contains(&path)
    });
    let _ = std::fs::remove_dir_all(root);
}

#[test]
fn the_palette_offers_the_core_s_places_and_goes_there() {
    use dirfleet_core::app::{Event, PaletteTarget};
    let _guard = egui_mev_test::snapshot_lock();
    let here = folder("palette_here", &["a.txt"]);
    let there = folder("palette_there_unusual", &["b.txt"]);
    let tab = TabData::from_path(&here);
    let id = tab.id;
    let mut app = App {
        tabs: Workspace::from_tabs(vec![tab]),
        ..Default::default()
    };
    let ctx = Context::default();
    run(&mut app, &ctx, "listed the folder", &|app| {
        shows(app, id, &["a.txt"])
    });
    let path = there.to_string_lossy().into_owned();
    app.tabs
        .send_to_core(Event::AddFavorite { path: path.clone() });
    app.open_palette();
    app.tabs.send_to_core(Event::SetPaletteText {
        text: "palette_there_unusual".into(),
    });
    let target = app
        .tabs
        .core_view()
        .palette
        .as_ref()
        .expect("open")
        .items
        .iter()
        .map(|item| item.target.clone())
        .find(|target| *target == PaletteTarget::Folder(path.clone()));
    let target = target.expect("the favorite is offered");
    app.run_palette_target(&ctx, target);
    run(&mut app, &ctx, "went there", &|app| {
        shows(app, id, &["b.txt"])
    });
    let _ = std::fs::remove_dir_all(here);
    let _ = std::fs::remove_dir_all(there);
}

#[test]
fn drives_and_toasts_are_the_core_s() {
    use dirfleet_core::app::{DriveList, Event, ToastKind};
    let _guard = egui_mev_test::snapshot_lock();
    let mount = std::fs::canonicalize(folder("drive_mount", &[])).expect("real path");
    let inside = mount.join("inside");
    std::fs::create_dir_all(&inside).expect("creates");
    std::fs::write(inside.join("c.txt"), "c").expect("writes");
    let tab = TabData::from_path(&inside);
    let id = tab.id;
    let mut app = App {
        tabs: Workspace::from_tabs(vec![tab]),
        ..Default::default()
    };
    let ctx = Context::default();
    run(&mut app, &ctx, "listed the folder", &|app| {
        shows(app, id, &["c.txt"])
    });
    let drive_path = mount.to_string_lossy().into_owned();
    app.tabs.send_to_core(Event::DrivesChanged {
        drives: DriveList(vec![crate::drives::test_drive(
            &drive_path,
            "Stick",
            crate::drives::DriveKind::Removable,
        )]),
    });
    app.drain_command_queue(&ctx);
    assert!(app.has_drives(), "the sidebar shows the core's drive");
    assert_eq!(
        app.tabs.removable_drives,
        std::slice::from_ref(&mount),
        "a transfer target"
    );

    // Unplugged: the core moves the tab off it and says so, and egui shows
    // what it says.
    app.tabs.send_to_core(Event::DrivesChanged {
        drives: DriveList(Vec::new()),
    });
    // (Tests start no core, so it has no home folder to send them to.)
    run(&mut app, &ctx, "left the drive", &|app| {
        app.tabs
            .shown_in_core(id)
            .is_some_and(|tab| !std::path::Path::new(&tab.path).starts_with(&mount))
    });
    app.drain_command_queue(&ctx);
    assert!(!app.has_drives());
    assert!(
        egui_mev_widgets::Toasts::live(&ctx)
            .iter()
            .any(|(_, text)| text.contains("Stick")),
        "shown: {:?}",
        egui_mev_widgets::Toasts::live(&ctx)
    );

    // What egui itself says goes through the core too, and shows once.
    app.toast(ToastKind::Info, "From the shell".to_owned());
    app.drain_command_queue(&ctx);
    app.drain_command_queue(&ctx);
    assert!(
        app.tabs
            .core_view()
            .toasts
            .iter()
            .any(|toast| toast.text == "From the shell")
    );
    let shown = egui_mev_widgets::Toasts::live(&ctx)
        .into_iter()
        .filter(|(_, text)| text == "From the shell")
        .count();
    assert_eq!(shown, 1);
    egui_mev_widgets::Toasts::clear(&ctx);
    let _ = std::fs::remove_dir_all(mount);
}
