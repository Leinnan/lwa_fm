//! What the egui app kept itself before the core kept it, brought in once.
//!
//! egui reads its old files (`app.ron`, egui's memory, sled) and sends what
//! it found as [`Event::ImportLegacyState`], one part ([`LegacySection`]) at
//! a time as each part moves into the core. A part is taken only while the
//! saved state has no record of an import of it, so a second start brings in
//! nothing. What arrives before the saved state is loaded waits for it.
//!
//! Also here: the sizes of the egui app's side panels ([`PanelLayout`]),
//! which the core keeps for it with the rest of the state.
use std::collections::BTreeSet;

use facet::Facet;
use serde::{Deserialize, Serialize};

use super::{
    Bookmark, Command, DirFleet, Effect, Event, FolderView, ListColumns, Model, PersistedWindow,
    Settings, SidebarSection, render,
};

/// One part of what the egui app kept, imported on its own.
#[derive(Facet, Serialize, Deserialize, Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
#[repr(C)]
pub enum LegacySection {
    Favorites,
    Recent,
    /// The sidebar's section order and the collapsed sections.
    Sidebar,
    /// The view of folders without their own.
    DefaultView,
    Columns,
    /// The settings and whether the inspector is shown.
    Settings,
    Panels,
    Plugins,
    SavedSearches,
    Windows,
}

/// What the egui app kept, part by part; a part left `None` is not
/// imported (and stays importable). Only ever sent from a Rust shell.
#[derive(Facet, Clone, Debug, Default, PartialEq, Eq)]
#[facet(opaque)]
pub struct LegacyState {
    pub favorites: Option<Vec<Bookmark>>,
    pub recent: Option<Vec<String>>,
    /// The section order and the collapsed sections.
    pub sidebar: Option<(Vec<SidebarSection>, Vec<SidebarSection>)>,
    pub default_view: Option<FolderView>,
    pub columns: Option<ListColumns>,
    /// The settings and whether the inspector is shown.
    pub settings: Option<(Settings, bool)>,
    pub panels: Option<PanelLayout>,
    pub plugins: Option<crate::plugins::SettingsMap>,
    pub saved_searches: Option<crate::search::saved::SavedSearches>,
    pub windows: Option<Vec<PersistedWindow>>,
    /// Folders' own views, each taken while the folder has none: egui kept
    /// them under hashes of their paths, so they come one folder at a time
    /// as folders are shown, and there is no section for them.
    pub folder_views: Option<std::collections::BTreeMap<String, FolderView>>,
}

impl LegacyState {
    /// The parts this holds.
    pub fn sections(&self) -> Vec<LegacySection> {
        [
            (self.favorites.is_some(), LegacySection::Favorites),
            (self.recent.is_some(), LegacySection::Recent),
            (self.sidebar.is_some(), LegacySection::Sidebar),
            (self.default_view.is_some(), LegacySection::DefaultView),
            (self.columns.is_some(), LegacySection::Columns),
            (self.settings.is_some(), LegacySection::Settings),
            (self.panels.is_some(), LegacySection::Panels),
            (self.plugins.is_some(), LegacySection::Plugins),
            (self.saved_searches.is_some(), LegacySection::SavedSearches),
            (self.windows.is_some(), LegacySection::Windows),
        ]
        .into_iter()
        .filter_map(|(held, section)| held.then_some(section))
        .collect()
    }

    /// Takes the parts `newer` holds in place of these.
    fn merge(&mut self, newer: Self) {
        macro_rules! take {
            ($($field:ident),*) => {
                $(if newer.$field.is_some() {
                    self.$field = newer.$field;
                })*
            };
        }
        take!(
            favorites,
            recent,
            sidebar,
            default_view,
            columns,
            settings,
            panels,
            plugins,
            saved_searches,
            windows
        );
        if let Some(views) = newer.folder_views {
            self.folder_views.get_or_insert_default().extend(views);
        }
    }
}

/// The egui app's side panels: whether the sidebar shows, and how wide it
/// and the inspector are, in points.
#[derive(Facet, Serialize, Deserialize, Clone, Copy, Debug, PartialEq)]
#[serde(default)]
pub struct PanelLayout {
    pub sidebar_shown: bool,
    pub sidebar_width: f32,
    pub inspector_width: f32,
}

impl Default for PanelLayout {
    fn default() -> Self {
        Self {
            sidebar_shown: true,
            sidebar_width: 200.0,
            inspector_width: 280.0,
        }
    }
}

impl Eq for PanelLayout {}

impl DirFleet {
    /// Quitting, old state brought in, and the panels: what changes the
    /// kept state other than through the rest of the model.
    pub(super) fn kept_state_event(model: &mut Model, event: Event) -> Command<Effect, Event> {
        match event {
            Event::Quitting => {
                model.persistence.quitting = true;
                Command::done()
            }
            Event::ImportLegacyState(state) => {
                if model.persistence.loaded {
                    let state = *state;
                    let folders: Vec<String> = state
                        .folder_views
                        .iter()
                        .flatten()
                        .map(|(path, _)| path.clone())
                        .collect();
                    let windows = Self::import_legacy(model, state);
                    let shown: Vec<_> = folders
                        .iter()
                        .map(|path| Self::follow_folder_view(model, path))
                        .collect();
                    Self::open_saved_windows(model, windows.unwrap_or_default())
                        .and(Command::all(shown))
                        .and(render())
                } else {
                    match &mut model.pending_legacy {
                        Some(pending) => pending.merge(*state),
                        pending @ None => *pending = Some(*state),
                    }
                    Command::done()
                }
            }
            Event::SetPanels(panels) => {
                if model.panels == panels {
                    return Command::done();
                }
                model.panels = panels;
                render()
            }
            _ => Command::done(),
        }
    }

    /// Takes the parts of `state` not imported before. The windows, when
    /// they are taken, are for the caller to open; while windows are open
    /// they are left to be taken later.
    pub(super) fn import_legacy(
        model: &mut Model,
        state: LegacyState,
    ) -> Option<Vec<PersistedWindow>> {
        let fresh = |model: &mut Model, section| model.imported.insert(section);
        let LegacyState {
            favorites,
            recent,
            sidebar,
            default_view,
            columns,
            settings,
            panels,
            plugins,
            saved_searches,
            windows,
            folder_views,
        } = state;
        if let Some(favorites) = favorites
            && fresh(model, LegacySection::Favorites)
        {
            model.sidebar.favorites = favorites;
        }
        if let Some(recent) = recent
            && fresh(model, LegacySection::Recent)
        {
            model.sidebar.recent = recent;
        }
        if let Some((order, collapsed)) = sidebar
            && fresh(model, LegacySection::Sidebar)
        {
            model.sidebar.order = order;
            model.sidebar.collapsed = collapsed;
        }
        if let Some(view) = default_view
            && fresh(model, LegacySection::DefaultView)
        {
            model.default_view = view;
        }
        if let Some(columns) = columns
            && fresh(model, LegacySection::Columns)
        {
            model.columns = columns;
        }
        if let Some((settings, inspector_shown)) = settings
            && fresh(model, LegacySection::Settings)
        {
            model.settings = settings;
            model.inspector_shown = inspector_shown;
        }
        if let Some(panels) = panels
            && fresh(model, LegacySection::Panels)
        {
            model.panels = panels;
        }
        if let Some(plugins) = plugins
            && fresh(model, LegacySection::Plugins)
        {
            model.plugins.settings = plugins;
        }
        if let Some(saved) = saved_searches
            && fresh(model, LegacySection::SavedSearches)
        {
            model.saved = saved.normalized();
        }
        for (path, view) in folder_views.into_iter().flatten() {
            let views = std::sync::Arc::make_mut(&mut model.folder_views);
            views.entry(path).or_insert(view);
        }
        // Windows come only into a start that opened none.
        windows.filter(|_| model.windows.is_empty() && fresh(model, LegacySection::Windows))
    }
}

/// The parts already imported, as kept in the state.
pub type Imported = BTreeSet<LegacySection>;
