//! Reads favorites, saved searches, view settings and list columns saved in
//! egui's persisted memory, whichever build saved them.
//!
//! What the core keeps now goes to it once, as [`legacy_state`]; the rest
//! is still put back into egui's memory ([`import_globals`]) until it moves.
//!
//! egui keys each entry by its id XOR a hash of the stored type's `TypeId`.
//! A `TypeId` changes whenever the crate or its dependencies change, so an
//! entry saved by another build is never found by type. It is found here by
//! recomputing the key from the type hash the entry itself stores, and its
//! type is told apart by the fields of its value.
use std::sync::OnceLock;

use serde::Deserialize;

use crate::app::directory_view_settings::{DirectoryShowHidden, DirectoryViewSettings};
use crate::app::dock::{CurrentPath, ListColumns};
use crate::app::search::SavedSearches;
use crate::locations::Locations;

/// egui memory as saved: only the persisted data is read.
#[derive(Deserialize)]
struct MemoryRon {
    #[serde(default)]
    data: DataRon,
}

#[derive(Deserialize, Default)]
struct DataRon(Vec<(u64, ElementRon)>);

#[derive(Deserialize)]
struct ElementRon {
    type_id: TypeHashRon,
    ron: String,
    #[serde(default)]
    generation: usize,
}

#[derive(Deserialize)]
struct TypeHashRon(u64);

/// Which persisted type an entry holds, from the fields of its value.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Kind {
    Favorites,
    SavedSearches,
    ViewSettings,
    ShowHidden,
    Columns,
}

impl Kind {
    fn of(ron: &str) -> Option<Self> {
        let inner = ron.trim().strip_prefix('(')?.trim_start();
        if inner.starts_with("true") || inner.starts_with("false") {
            return Some(Self::ShowHidden);
        }
        let field: String = inner
            .chars()
            .take_while(|c| c.is_ascii_alphanumeric() || *c == '_')
            .collect();
        match field.as_str() {
            "locations" => Some(Self::Favorites),
            "searches" => Some(Self::SavedSearches),
            "sorting" | "display_type" | "invert_sort" => Some(Self::ViewSettings),
            "shown" | "widths" => Some(Self::Columns),
            _ => None,
        }
    }
}

struct Entry {
    key: u64,
    type_hash: u64,
    kind: Kind,
    ron: String,
    generation: usize,
}

/// The persisted entries of one saved egui memory.
pub struct LegacyMemory {
    entries: Vec<Entry>,
}

/// Values saved app-wide, not per folder.
#[derive(Default)]
pub struct GlobalValues {
    pub favorites: Option<Locations>,
    pub saved_searches: Option<SavedSearches>,
    pub view_settings: Option<DirectoryViewSettings>,
    pub show_hidden: Option<DirectoryShowHidden>,
    pub columns: Option<ListColumns>,
}

/// Values saved for one folder.
#[derive(Default)]
pub struct FolderValues {
    pub view_settings: Option<DirectoryViewSettings>,
    pub show_hidden: Option<DirectoryShowHidden>,
}

/// The key of an app-wide entry (`Id::unique(TypeId::of::<T>())` in `helper.rs`).
fn global_key(type_hash: u64) -> u64 {
    type_hash ^ egui::Id::unique(type_hash).value()
}

/// The key of a folder's entry (`path_hash` in `helper.rs`).
fn folder_key(path: &CurrentPath, type_hash: u64) -> u64 {
    type_hash ^ egui::Id::unique(path).with(type_hash).value()
}

impl LegacyMemory {
    /// Reads the value eframe stores under its `egui` key.
    pub fn parse(egui_memory: &str) -> Option<Self> {
        let memory: MemoryRon = ron::from_str(egui_memory).ok()?;
        let entries = memory
            .data
            .0
            .into_iter()
            .filter_map(|(key, element)| {
                Some(Entry {
                    key,
                    type_hash: element.type_id.0,
                    kind: Kind::of(&element.ron)?,
                    ron: element.ron,
                    generation: element.generation,
                })
            })
            .collect();
        Some(Self { entries })
    }

    /// The most recently read entry of `kind` whose key matches.
    fn find<T: serde::de::DeserializeOwned>(
        &self,
        kind: Kind,
        key_of: impl Fn(u64) -> u64,
    ) -> Option<T> {
        self.entries
            .iter()
            .filter(|entry| entry.kind == kind && entry.key == key_of(entry.type_hash))
            .min_by_key(|entry| entry.generation)
            .and_then(|entry| ron::from_str(&entry.ron).ok())
    }

    pub fn global(&self) -> GlobalValues {
        GlobalValues {
            favorites: self.find(Kind::Favorites, global_key),
            saved_searches: self.find(Kind::SavedSearches, global_key),
            view_settings: self.find(Kind::ViewSettings, global_key),
            show_hidden: self.find(Kind::ShowHidden, global_key),
            columns: self.find(Kind::Columns, global_key),
        }
    }

    pub fn folder(&self, path: &CurrentPath) -> FolderValues {
        let key = |type_hash| folder_key(path, type_hash);
        FolderValues {
            view_settings: self.find(Kind::ViewSettings, key),
            show_hidden: self.find(Kind::ShowHidden, key),
        }
    }
}

static SAVED: OnceLock<Option<LegacyMemory>> = OnceLock::new();

/// Keeps the memory eframe loaded at launch, for [`saved`].
pub fn remember(egui_memory: Option<&str>) {
    let _ = SAVED.set(egui_memory.and_then(LegacyMemory::parse));
}

/// The memory loaded at launch, if [`remember`] was given one.
pub fn saved() -> Option<&'static LegacyMemory> {
    SAVED.get().and_then(Option::as_ref)
}

/// What earlier builds kept in eframe's `app.ron`, field by field; a field
/// this build no longer has stays readable here. RON wants `Some(…)` for an
/// `Option`, which `app.ron` never wrote, so an empty list stands for none
/// and a setting is read through [`present`].
#[derive(Deserialize, Default)]
#[serde(default)]
pub struct LegacyApp {
    /// Newest first.
    pub recent_folders: Vec<std::path::PathBuf>,
    pub settings: LegacySettings,
    /// Every window's panes and tab folders.
    pub windows: Vec<LegacyWindow>,
    /// The tabs' folders, as builds before `windows` kept them.
    pub open_tabs: Vec<std::path::PathBuf>,
}

/// A window as `app.ron` kept it: its panes with folders for tabs, and
/// where it was on screen (the main window's place is eframe's).
#[derive(Deserialize)]
pub struct LegacyWindow {
    pub layout: egui_dock::DockState<std::path::PathBuf>,
    #[serde(default)]
    pub open_at: Option<egui::Rect>,
}

/// A value `app.ron` holds, as `Some`: a field it lacks stays `None`.
fn present<'de, D, T>(deserializer: D) -> Result<Option<T>, D::Error>
where
    D: serde::Deserializer<'de>,
    T: Deserialize<'de>,
{
    T::deserialize(deserializer).map(Some)
}

/// The settings `app.ron` kept, as [`LegacyApp`] reads them; `None` where
/// the file had no such field (a build that no longer wrote it).
#[derive(Deserialize, Default)]
#[serde(default)]
#[allow(clippy::struct_field_names)]
pub struct LegacySettings {
    #[serde(deserialize_with = "present")]
    pub sidebar_order: Option<Vec<dirfleet_core::app::SidebarSection>>,
    #[serde(deserialize_with = "present")]
    pub collapsed_sections: Option<Vec<dirfleet_core::app::SidebarSection>>,
    #[serde(deserialize_with = "present")]
    pub terminal_path: Option<String>,
    #[serde(deserialize_with = "present")]
    pub icon_size: Option<dirfleet_core::app::IconSize>,
    #[serde(deserialize_with = "present")]
    pub animate_selected_previews: Option<bool>,
    #[serde(deserialize_with = "present")]
    pub appearance: Option<dirfleet_core::app::Appearance>,
    #[serde(deserialize_with = "present")]
    pub sidebar_visible: Option<bool>,
    #[serde(deserialize_with = "present")]
    pub inspector_visible: Option<bool>,
    #[serde(deserialize_with = "present")]
    pub sidebar_width: Option<f32>,
    #[serde(deserialize_with = "present")]
    pub inspector_width: Option<f32>,
    #[serde(deserialize_with = "present")]
    pub confirm_trash: Option<bool>,
    #[serde(deserialize_with = "present")]
    pub confirm_drop: Option<bool>,
    #[serde(deserialize_with = "present")]
    pub track_open_history: Option<bool>,
    #[serde(deserialize_with = "present")]
    pub show_recent_folders: Option<bool>,
    #[serde(deserialize_with = "present")]
    pub show_trash: Option<bool>,
    #[serde(deserialize_with = "present")]
    pub show_drive_capacity: Option<bool>,
    #[serde(deserialize_with = "present")]
    pub notify_drive_changes: Option<bool>,
    #[serde(deserialize_with = "present")]
    pub ask_full_disk_access: Option<bool>,
    #[serde(deserialize_with = "present")]
    pub queue_mode: Option<dirfleet_core::app::QueueMode>,
    #[serde(deserialize_with = "present")]
    pub verify_copies: Option<bool>,
    #[serde(deserialize_with = "present")]
    pub browse_archives: Option<bool>,
    #[serde(deserialize_with = "present")]
    pub folder_sizes: Option<bool>,
    /// Each plugin's enabled state, approval, shortcuts and form values.
    #[serde(deserialize_with = "present")]
    pub plugins: Option<dirfleet_core::plugins::SettingsMap>,
}

impl LegacySettings {
    /// The section order and the collapsed sections, where either was kept.
    fn sidebar(
        &self,
    ) -> Option<(
        Vec<dirfleet_core::app::SidebarSection>,
        Vec<dirfleet_core::app::SidebarSection>,
    )> {
        if self.sidebar_order.is_none() && self.collapsed_sections.is_none() {
            return None;
        }
        Some((
            self.sidebar_order.clone().unwrap_or_default(),
            self.collapsed_sections.clone().unwrap_or_default(),
        ))
    }

    /// The core's defaults with every setting that was kept, and whether
    /// the inspector showed; `None` when none was.
    fn settings(&self) -> Option<(dirfleet_core::app::Settings, bool)> {
        let mut settings = dirfleet_core::app::Settings::default();
        let mut any = false;
        macro_rules! take {
            ($($from:ident => $to:ident),* $(,)?) => {
                $(if let Some(value) = self.$from.clone() {
                    settings.$to = value;
                    any = true;
                })*
            };
        }
        take!(
            terminal_path => terminal,
            icon_size => icon_size,
            animate_selected_previews => animate_selected_previews,
            appearance => appearance,
            confirm_trash => confirm_trash,
            confirm_drop => confirm_drop,
            track_open_history => track_open_history,
            show_recent_folders => show_recent,
            show_trash => show_trash,
            show_drive_capacity => show_drive_capacity,
            notify_drive_changes => notify_drive_changes,
            ask_full_disk_access => ask_full_disk_access,
            queue_mode => queue_mode,
            verify_copies => verify_copies,
            browse_archives => browse_archives,
            folder_sizes => folder_sizes,
        );
        let inspector = self.inspector_visible;
        (any || inspector.is_some()).then(|| (settings, inspector.unwrap_or(false)))
    }

    /// The side panels, where any of them was kept.
    fn panels(&self) -> Option<dirfleet_core::app::PanelLayout> {
        if self.sidebar_visible.is_none()
            && self.sidebar_width.is_none()
            && self.inspector_width.is_none()
        {
            return None;
        }
        let defaults = dirfleet_core::app::PanelLayout::default();
        Some(dirfleet_core::app::PanelLayout {
            sidebar_shown: self.sidebar_visible.unwrap_or(defaults.sidebar_shown),
            sidebar_width: self.sidebar_width.unwrap_or(defaults.sidebar_width),
            inspector_width: self.inspector_width.unwrap_or(defaults.inspector_width),
        })
    }
}

impl LegacyApp {
    pub fn read(storage: &dyn eframe::Storage) -> Option<Self> {
        eframe::get_value(storage, eframe::APP_KEY)
    }
}

/// Everything an earlier build left in `storage`, as [`legacy_state`] sends
/// it, with its windows' folders that are still there.
pub fn read(storage: &dyn eframe::Storage) -> dirfleet_core::app::LegacyState {
    let app = LegacyApp::read(storage);
    dirfleet_core::app::LegacyState {
        windows: app
            .as_ref()
            .and_then(|app| legacy_windows(app, &|folder| folder.is_dir())),
        ..legacy_state(saved(), app.as_ref())
    }
}

/// The windows `app` kept, as the core keeps them, with only the folders
/// `exists` keeps; `None` when it kept none.
pub fn legacy_windows(
    app: &LegacyApp,
    exists: &dyn Fn(&std::path::Path) -> bool,
) -> Option<Vec<dirfleet_core::app::PersistedWindow>> {
    let windows: Vec<_> = if app.windows.is_empty() {
        let folders: Vec<_> = app
            .open_tabs
            .iter()
            .filter(|folder| exists(folder))
            .collect();
        if folders.is_empty() {
            Vec::new()
        } else {
            vec![dirfleet_core::app::PersistedWindow {
                tabs: folders
                    .iter()
                    .map(|folder| folder.to_string_lossy().into_owned())
                    .collect(),
                ..Default::default()
            }]
        }
    } else {
        app.windows
            .iter()
            .filter_map(|window| legacy_window(window, exists))
            .collect()
    };
    (!windows.is_empty()).then_some(windows)
}

/// One window `app.ron` kept, as the core keeps it: its tabs in order,
/// the panes naming them by position.
fn legacy_window(
    window: &LegacyWindow,
    exists: &dyn Fn(&std::path::Path) -> bool,
) -> Option<dirfleet_core::app::PersistedWindow> {
    use crate::app::dock::TabId;
    let mut folders = Vec::new();
    // Stand-in tab ids: a folder's position in `folders`, plus one.
    let mut layout = window.layout.filter_map_tabs(|folder| {
        if !exists(folder) {
            return None;
        }
        folders.push(folder.to_string_lossy().into_owned());
        std::num::NonZeroU32::new(u32::try_from(folders.len()).ok()?).map(TabId::new)
    });
    if folders.is_empty() {
        return None;
    }
    // Filtering keeps each pane's shown tab's index, which can be past its tabs.
    for (_, leaf) in layout.iter_leaves_mut() {
        leaf.active.0 = leaf.active.0.min(leaf.len().saturating_sub(1));
    }
    let mut flat = crate::app::dock::flat_from_dock(&layout)?;
    // The core names tabs by their place in its list, which goes pane by
    // pane: the stand-ins in that order, then each renamed to its place.
    let order: Vec<u32> = flat
        .panes
        .iter()
        .flat_map(|pane| pane.tabs.iter().copied())
        .collect();
    let place = |stand_in: u32| {
        order
            .iter()
            .position(|&tab| tab == stand_in)
            .and_then(|at| u32::try_from(at).ok())
            .unwrap_or(0)
    };
    for pane in &mut flat.panes {
        for tab in &mut pane.tabs {
            *tab = place(*tab);
        }
    }
    let frame = window.open_at.map(|rect| dirfleet_core::app::WindowFrame {
        x: rect.min.x.round() as i32,
        y: rect.min.y.round() as i32,
        width: rect.width().round().max(0.0) as u32,
        height: rect.height().round().max(0.0) as u32,
    });
    Some(dirfleet_core::app::PersistedWindow {
        tabs: order
            .iter()
            .filter_map(|&stand_in| folders.get(stand_in as usize - 1).cloned())
            .collect(),
        active: crate::app::dock::focused_tab(&layout).map_or(0, |tab| place(tab.number())),
        layout: Some(flat),
        group: None,
        frame,
    })
}

/// What the core keeps now, as an earlier build left it, for the core to
/// take once (`Event::ImportLegacyState`).
pub fn legacy_state(
    memory: Option<&LegacyMemory>,
    app: Option<&LegacyApp>,
) -> dirfleet_core::app::LegacyState {
    let global = memory.map(LegacyMemory::global).unwrap_or_default();
    dirfleet_core::app::LegacyState {
        sidebar: app.and_then(|app| app.settings.sidebar()),
        settings: app.and_then(|app| app.settings.settings()),
        panels: app.and_then(|app| app.settings.panels()),
        plugins: app
            .and_then(|app| app.settings.plugins.clone())
            .filter(|plugins| !plugins.is_empty()),
        default_view: view_of(
            global.view_settings,
            global.show_hidden,
            dirfleet_core::app::FolderView::default(),
        ),
        recent: app
            .map(|app| &app.recent_folders)
            .filter(|folders| !folders.is_empty())
            .map(|folders| {
                folders
                    .iter()
                    .map(|folder| folder.to_string_lossy().into_owned())
                    .collect()
            }),
        columns: global.columns,
        saved_searches: global.saved_searches,
        favorites: global.favorites.map(|favorites| {
            favorites
                .locations
                .into_iter()
                .map(|location| dirfleet_core::app::Bookmark {
                    name: location.name.into_owned(),
                    path: location.path.into_owned(),
                })
                .collect()
        }),
        ..Default::default()
    }
}

/// `base` with what an earlier build kept: its view settings and whether
/// hidden items show, each where kept; `None` when neither was.
fn view_of(
    view: Option<DirectoryViewSettings>,
    hidden: Option<DirectoryShowHidden>,
    base: dirfleet_core::app::FolderView,
) -> Option<dirfleet_core::app::FolderView> {
    if view.is_none() && hidden.is_none() {
        return None;
    }
    let base = view.map_or(base, |view| view.applied_to(base));
    Some(dirfleet_core::app::FolderView {
        show_hidden: hidden.map_or(base.show_hidden, |hidden| hidden.0),
        ..base
    })
}

/// The view an earlier build kept for `folder` itself, over `defaults`, for
/// the core to take while the folder has none of its own.
pub fn folder_view(
    memory: Option<&LegacyMemory>,
    folder: &std::path::Path,
    defaults: dirfleet_core::app::FolderView,
) -> Option<dirfleet_core::app::LegacyState> {
    let values = memory?.folder(&CurrentPath::One(folder.to_path_buf()));
    let view = view_of(values.view_settings, values.show_hidden, defaults)?;
    Some(dirfleet_core::app::LegacyState {
        folder_views: Some([(folder.to_string_lossy().into_owned(), view)].into()),
        ..Default::default()
    })
}
