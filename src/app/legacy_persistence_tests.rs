//! `tests/fixtures/app_v0.ron` holds the state an earlier build saved: the
//! `app` value and the domain data kept in egui's persisted memory
//! (favorites, saved searches, view settings, columns). It goes to the core
//! once, so later builds must still read it.
//!
//! egui keys those entries by a hash of each type's `TypeId`, which changes
//! with every dependency change, so they are read through
//! [`crate::legacy_import`], never by type. The fixture was written by the
//! build before the Crux migration and must not be regenerated.
use std::collections::HashMap;
use std::path::{Path, PathBuf};

use crate::app::dock::{Column, ListColumns};
use crate::app::dock::{CurrentPath, TabData, Workspace};
use crate::app::settings::SidebarSection;
use crate::app::{DisplayType, Sort};

const FIXTURE: &str = "tests/fixtures/app_v0.ron";
const PROJECTS: &str = "/fixture/Projects";
const PHOTOS: &str = "/fixture/Photos";

/// eframe's storage, in memory.
#[derive(Default)]
struct Memory(HashMap<String, String>);
impl eframe::Storage for Memory {
    fn get_string(&self, key: &str) -> Option<String> {
        self.0.get(key).cloned()
    }
    fn set_string(&mut self, key: &str, value: String) {
        self.0.insert(key.to_owned(), value);
    }
    fn remove_string(&mut self, key: &str) {
        self.0.remove(key);
    }
    fn flush(&mut self) {}
}

fn columns() -> ListColumns {
    ListColumns {
        shown: vec![Column::Size, Column::Kind, Column::Modified],
        widths: vec![(Column::Kind, 140.0)],
    }
}

fn tab(folder: &str) -> TabData {
    let mut tab = TabData::from_path(Path::new(folder));
    tab.current_path = CurrentPath::One(folder.into());
    tab
}

#[test]
fn app_v0_fixture_loads() {
    let _guard = egui_mev_test::snapshot_lock();
    let text = std::fs::read_to_string(FIXTURE).expect("read fixture");
    let storage = Memory(ron::from_str(&text).expect("fixture is eframe storage"));

    let legacy = crate::legacy_import::LegacyApp::read(&storage).expect("app value");
    let old = &legacy.settings;
    assert_eq!(old.icon_size, Some(dirfleet_core::app::IconSize::Large));
    assert_eq!(old.sidebar_visible, Some(false));
    assert_eq!(old.confirm_trash, Some(false));
    assert_eq!(old.terminal_path.as_deref(), Some("Ghostty"));
    assert_eq!(
        old.collapsed_sections.as_deref(),
        Some([SidebarSection::Recent].as_slice())
    );
    assert_eq!(
        old.sidebar_order.as_ref().map(|order| order[0]),
        Some(SidebarSection::Locations)
    );
    assert_eq!(
        legacy.recent_folders,
        [PathBuf::from(PROJECTS), PathBuf::from(PHOTOS)]
    );
    assert_eq!(legacy.windows.len(), 2, "both windows are saved");

    let memory = eframe::Storage::get_string(&storage, "egui").expect("egui memory");
    let memory = crate::legacy_import::LegacyMemory::parse(&memory).expect("egui memory parses");
    let global = memory.global();
    let favorites = global.favorites.expect("favorites");
    assert_eq!(
        favorites.paths(),
        vec![PathBuf::from(PROJECTS), PathBuf::from(PHOTOS)]
    );
    let searches = global.saved_searches.expect("saved searches");
    assert_eq!(
        searches
            .searches
            .iter()
            .map(|s| s.name.as_str())
            .collect::<Vec<_>>(),
        ["Invoices", "Raw photos"]
    );
    let view = global.view_settings.expect("global view settings");
    assert_eq!(view.sorting, Sort::Modified);
    assert!(view.invert_sort);
    assert!(!global.show_hidden.expect("global hidden files").0);
    let columns = global.columns.expect("columns");
    assert_eq!(
        columns.shown,
        vec![Column::Size, Column::Kind, Column::Modified]
    );

    let photos = memory.folder(&CurrentPath::One(PHOTOS.into()));
    let local = photos.view_settings.expect("per-folder view settings");
    assert_eq!(local.display_type, DisplayType::Icons);
    assert!(photos.show_hidden.expect("per-folder hidden files").0);
    let projects = memory.folder(&CurrentPath::One(PROJECTS.into()));
    assert!(
        projects.view_settings.is_none(),
        "a folder without its own settings gets none"
    );
}

/// What `App::new` does with saved memory: values saved under other `TypeId`s
/// end up readable by this build.
#[test]
fn v0_values_are_imported_into_this_build() {
    let _guard = egui_mev_test::snapshot_lock();
    let text = std::fs::read_to_string(FIXTURE).expect("read fixture");
    let storage = Memory(ron::from_str(&text).expect("fixture is eframe storage"));
    // The process-wide memory is set once; the fixture's folders appear in no other test.
    crate::legacy_import::remember(eframe::Storage::get_string(&storage, "egui").as_deref());

    let memory = crate::legacy_import::saved();
    let defaults = crate::legacy_import::legacy_state(memory, None)
        .default_view
        .expect("the default view");
    assert_eq!(defaults.sort, Sort::Modified);
    assert!(defaults.invert);
    let photos = crate::legacy_import::folder_view(memory, Path::new(PHOTOS), defaults)
        .and_then(|old| old.folder_views)
        .expect("the folder's own view is found");
    let photos = photos[PHOTOS];
    assert_eq!(photos.display, DisplayType::Icons);
    assert!(photos.show_hidden);
    assert!(
        crate::legacy_import::folder_view(memory, Path::new(PROJECTS), defaults).is_none(),
        "other folders have the imported defaults"
    );
}

/// The favorites an earlier build kept are sent to the core as they were.
#[test]
fn v0_favorites_recent_folders_sidebar_columns_and_settings_are_sent_to_the_core() {
    use dirfleet_core::app::LegacySection;
    let text = std::fs::read_to_string(FIXTURE).expect("read fixture");
    let storage = Memory(ron::from_str(&text).expect("fixture is eframe storage"));
    let memory = eframe::Storage::get_string(&storage, "egui").expect("egui memory");
    let memory = crate::legacy_import::LegacyMemory::parse(&memory).expect("egui memory parses");
    let app = crate::legacy_import::LegacyApp::read(&storage);
    let legacy = crate::legacy_import::legacy_state(Some(&memory), app.as_ref());
    assert_eq!(
        legacy.sections(),
        [
            LegacySection::Favorites,
            LegacySection::Recent,
            LegacySection::Sidebar,
            LegacySection::DefaultView,
            LegacySection::Columns,
            LegacySection::Settings,
            LegacySection::Panels,
            LegacySection::SavedSearches
        ]
    );
    assert!(
        !legacy
            .saved_searches
            .as_ref()
            .expect("saved searches")
            .searches
            .is_empty(),
        "the saved searches go to the core"
    );
    let (settings, inspector) = legacy.settings.clone().expect("settings");
    assert_eq!(settings.icon_size, dirfleet_core::app::IconSize::Large);
    assert!(!settings.confirm_trash);
    assert_eq!(settings.terminal, "Ghostty");
    assert!(!inspector);
    assert!(!legacy.panels.expect("panels").sidebar_shown);
    assert_eq!(legacy.columns, Some(columns()));
    assert_eq!(
        legacy.recent.as_deref(),
        Some([PROJECTS.to_owned(), PHOTOS.to_owned()].as_slice())
    );
    let paths: Vec<_> = legacy
        .favorites
        .expect("favorites")
        .into_iter()
        .map(|favorite| PathBuf::from(favorite.path))
        .collect();
    assert_eq!(paths, [PathBuf::from(PROJECTS), PathBuf::from(PHOTOS)]);
    assert!(
        crate::legacy_import::legacy_state(None, None)
            .sections()
            .is_empty(),
        "no memory, nothing to bring in"
    );
}

/// The windows an earlier build kept become the core's: each window's
/// tabs, the panes naming them by place, without folders that are gone.
#[test]
fn v0_windows_are_sent_to_the_core_without_missing_folders() {
    let text = std::fs::read_to_string(FIXTURE).expect("read fixture");
    let storage = Memory(ron::from_str(&text).expect("fixture is eframe storage"));
    let app = crate::legacy_import::LegacyApp::read(&storage).expect("app value");
    let windows = crate::legacy_import::legacy_windows(&app, &|_| true).expect("windows");
    let tabs: Vec<_> = windows.iter().map(|window| window.tabs.clone()).collect();
    assert_eq!(
        tabs,
        [
            vec![PROJECTS.to_owned(), PHOTOS.to_owned()],
            vec!["/fixture/Music".to_owned()]
        ]
    );
    let panes = &windows[0].layout.as_ref().expect("a layout").panes;
    assert_eq!(panes.len(), 1);
    assert_eq!(panes[0].tabs, [0, 1]);
    let without_photos =
        crate::legacy_import::legacy_windows(&app, &|folder| folder != Path::new(PHOTOS))
            .expect("windows");
    assert_eq!(without_photos[0].tabs, [PROJECTS]);
    assert!(
        crate::legacy_import::legacy_windows(&app, &|_| false).is_none(),
        "no folder left, no window"
    );
}

/// A folder's own view from an earlier build comes into the core the first
/// time the folder is shown, and opens it.
#[test]
fn a_v0_folder_view_comes_in_when_the_folder_is_shown() {
    let _guard = egui_mev_test::snapshot_lock();
    let text = std::fs::read_to_string(FIXTURE).expect("read fixture");
    let storage = Memory(ron::from_str(&text).expect("fixture is eframe storage"));
    // The process-wide memory is set once; the fixture's folders appear in no other test.
    crate::legacy_import::remember(eframe::Storage::get_string(&storage, "egui").as_deref());
    // A core that keeps state, as the app's does: it takes old state once
    // its own is loaded.
    let folder = std::env::temp_dir().join(format!("dirfleet_v0_views_{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&folder);
    std::fs::create_dir_all(&folder).expect("creates");
    let core = crate::app::core_link::CoreLink::new(Some(folder.join("state.json")));
    let mut workspace = Workspace::with_core(core, vec![tab(PROJECTS)]);
    let id = workspace.get_current_index().expect("tab");
    let photos = CurrentPath::One(PHOTOS.into());
    workspace.navigated(id, &photos);
    let ctx = egui::Context::default();
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(60);
    while !workspace.has_folder_view(Path::new(PHOTOS)) {
        assert!(std::time::Instant::now() < deadline, "never imported");
        std::thread::sleep(std::time::Duration::from_millis(5));
        workspace.begin_frame(&ctx);
    }
    let view = workspace.folder_view(&photos);
    assert_eq!(view.display, DisplayType::Icons);
    assert!(view.show_hidden);
    assert!(workspace.has_folder_view(Path::new(PHOTOS)));
    assert!(
        !workspace.has_folder_view(Path::new(PROJECTS)),
        "a folder without its own view gets none"
    );
    let _ = std::fs::remove_dir_all(&folder);
}

/// Each plugin's settings come from `app.ron` into the core once: a
/// bundled plugin turned off stays off, with its shortcut.
#[cfg(unix)]
#[test]
fn v0_plugin_settings_are_taken_by_the_core() {
    let text = r#"(settings: (plugins: {
        "io.github.leinnan.git": (
            enabled: Some(false),
            approved: None,
            shortcuts: {"commit": "Ctrl+Alt+G"},
            remembered: {},
        ),
    }))"#;
    let app: crate::legacy_import::LegacyApp = ron::from_str(text).expect("app.ron parses");
    let legacy = crate::legacy_import::legacy_state(None, Some(&app));
    assert_eq!(
        legacy.sections(),
        [dirfleet_core::app::LegacySection::Plugins]
    );
    let folder =
        std::env::temp_dir().join(format!("dirfleet_legacy_plugins_{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&folder);
    std::fs::create_dir_all(&folder).expect("creates");
    let mut core = crate::app::core_link::CoreLink::starting(
        Some(folder.join("state.json")),
        Some(legacy),
        None,
    );
    let git = |view: &dirfleet_core::app::ViewModel| {
        view.plugins
            .plugins
            .iter()
            .find(|plugin| plugin.id == "io.github.leinnan.git")
            .cloned()
    };
    assert!(
        core.wait_for(std::time::Duration::from_secs(30), |view| git(view)
            .is_some()),
        "the plugins are found"
    );
    let git = git(core.view()).expect("git");
    assert!(!git.enabled, "stays off");
    assert_eq!(
        git.shortcuts
            .iter()
            .find(|shortcut| shortcut.action.ends_with("commit"))
            .map(|shortcut| shortcut.text.as_str()),
        Some("Ctrl+Alt+G")
    );
    drop(core);
    let _ = std::fs::remove_dir_all(&folder);
}
