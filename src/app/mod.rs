use crate::app::assets::AssetManager;
use crate::app::commands::{TabAction, TabTarget};
use crate::app::directory_path_info::DirectoryPathInfo;
use crate::app::dock::{CurrentPath, WindowId};
use crate::app::settings::ApplicationSettings;
use crate::locations::Locations;
use command_palette::CommandPalette;
use commands::{ActionToPerform, ModalWindow};
use egui_mev_widgets::Toasts;

use std::path::{Path, PathBuf};
use std::sync::LazyLock;
use std::time::Duration;

mod archives_ui;
pub mod assets;
mod breadcrumbs;
mod central_panel;
pub mod command_palette;
pub mod commands;
mod core_link;
pub mod database;
pub mod dir_handling;
pub mod directory_path_info;
pub mod directory_view_settings;
#[cfg(target_os = "macos")]
mod disk_access;
pub mod dock;
mod drives_ui;
pub mod file_ops;
mod inspector;
mod keyboard_ui;
pub mod keymap;
#[cfg(test)]
mod legacy_persistence_tests;
mod remote_ui;
pub mod saved_searches;
pub mod search;
mod tags_ui;
mod two_pane;
pub use search::{MatchMode, SavedSearches, Search, SearchTermType};
#[cfg(test)]
mod core_reads_tests;
pub mod menus;
pub mod open_history;
mod path_editor;
#[cfg(test)]
mod perf_tests;
mod plugins_ui;
mod settings;
mod side_panel;
#[cfg(windows)]
mod system_menu;
pub mod thumbnail_choice;
mod thumbnail_picker;
mod top_bottom;
mod trash_view;
pub mod ui;
#[cfg(test)]
mod ui_tests;

/// Draws the toasts the core says.
fn show_toasts(ctx: &egui::Context) {
    Toasts::show(ctx);
}

pub struct App {
    #[cfg(windows)]
    chrome: egui_mev_app::NativeChrome,
    user_locations: Locations,
    tabs: crate::app::dock::Workspace,
    /// [`open_history::generation`] the views were last sorted for.
    open_history_generation: u64,
    /// Whether the window had focus last frame.
    window_focused: bool,
    pub settings: ApplicationSettings,
    /// What the core kept of the settings when egui last looked, to tell
    /// which side changed them; at first the defaults, which egui starts
    /// with.
    core_settings_seen: settings::KeptSettings,
    display_modal: Option<ModalWindow>,
    /// The id of the latest of the core's toasts looked at.
    core_toasts_seen: u64,
    /// The window showing the open dialog; the others wait behind it.
    modal_window: Option<WindowId>,
    /// The window that last had keyboard focus. Toasts show there, and
    /// background work that names no window acts on it.
    focused_window: WindowId,
    command_palette: CommandPalette,
    assets: AssetManager,
    #[cfg(windows)]
    pending_system_menu: Option<system_menu::PendingSystemMenu>,
    file_ops: file_ops::FileOps,
    rename: Option<file_ops::RenameState>,
    pending_delete: file_ops::PendingDelete,
    pending_drop: Option<file_ops::PendingDrop>,
    choose_folder: Option<file_ops::ChooseFolder>,
    saved_editor: Option<saved_searches::SavedSearchEditor>,
    batch_rename: Option<file_ops::BatchRename>,
    thumbnail_picker: Option<thumbnail_picker::ThumbnailPicker>,
    /// A plugin action waiting for "Continue"; the core runs plugins.
    plugin_confirm: Option<plugins_ui::PendingConfirm>,
    /// Clipboard sequence number when items were cut, to notice replacement.
    cut_sequence: u64,
    /// The clipboard's sequence number when items on a server were copied
    /// or cut, which the core keeps (the system's clipboard can't), until
    /// the clipboard takes something newer.
    core_clip: Option<u64>,
    #[cfg(feature = "profiling")]
    profiler_visible: bool,
    #[cfg(feature = "profiling")]
    frame_tracker: crate::profiler::FrameTracker,
}

impl App {
    fn render_modal(&mut self, ctx: &egui::Context) {
        // Another dialog replaced the thumbnail picker.
        if self.display_modal != Some(ModalWindow::SelectThumbnail) {
            self.drop_thumbnail_picker();
        }
        if let Some(modal) = &self.display_modal {
            match modal {
                ModalWindow::Settings => {
                    let view = self.tabs.core_view();
                    self.settings.keyboard = keyboard_ui::KeyboardCore {
                        commands: view.commands.clone(),
                        keymap: view.keymap.clone(),
                        plugin_shortcuts: view.plugin_shortcuts.clone(),
                    };
                    self.settings.folder_defaults = view.folder_defaults;
                    let plugins = view.plugins.clone();
                    for event in self.settings.display(ctx, &plugins) {
                        self.tabs.send_to_core(event);
                    }
                }
                ModalWindow::Commands => self.palette_ui(ctx),
                ModalWindow::Shortcuts => {
                    if keymap::help_ui(ctx, &self.tabs.core_view().plugin_shortcuts) {
                        ActionToPerform::CloseActiveModalWindow.schedule(ctx);
                    }
                }
                ModalWindow::Rename => self.rename_ui(ctx),
                ModalWindow::ConfirmDelete => self.confirm_delete_ui(ctx),
                ModalWindow::ConfirmDrop => self.confirm_drop_ui(ctx),
                ModalWindow::Conflict => self.conflict_ui(ctx),
                ModalWindow::ChooseFolder => self.choose_folder_ui(ctx),
                ModalWindow::EditSavedSearch => self.saved_search_editor_ui(ctx),
                ModalWindow::BatchRename => self.batch_rename_ui(ctx),
                ModalWindow::SelectPattern => self.select_pattern_ui(ctx),
                ModalWindow::Compress => self.compress_ui(ctx),
                ModalWindow::ArchivePassword => self.archive_password_ui(ctx),
                ModalWindow::Connect => self.connect_ui(ctx),
                ModalWindow::HostKey => self.host_key_ui(ctx),
                ModalWindow::TagEditor => self.tag_editor_ui(ctx),
                ModalWindow::ConfirmEject => self.confirm_eject_ui(ctx),
                ModalWindow::PluginForm => self.plugin_form_ui(ctx),
                ModalWindow::PluginResults => self.plugin_results_ui(ctx),
                ModalWindow::SelectThumbnail => self.select_thumbnail_ui(ctx),
            }
        }
        self.plugin_confirm_ui(ctx);
    }

    /// Re-sorts views ordered by opening when the open history changes, and
    /// re-reads their folders when the window regains focus, as files may
    /// have been opened in other apps meanwhile.
    fn sync_open_history(&mut self, ctx: &egui::Context) {
        let by_opening = |sorting: Sort| matches!(sorting, Sort::Accessed | Sort::MostOpened);
        let generation = open_history::generation(ctx);
        if generation != self.open_history_generation {
            self.open_history_generation = generation;
            for tab_id in self.tabs.get_tab_ids() {
                let Some(tab) = self.tabs.get_tab_by_id(tab_id) else {
                    continue;
                };
                // The core orders them again as it reads them.
                if by_opening(tab.folder_view.sort) || tab.filters_by_opening() {
                    TabAction::RequestFilesRefresh.schedule_tab(ctx, tab_id);
                }
            }
            ctx.request_repaint();
        }
        let focused = ctx.input(|input| input.viewport().focused.unwrap_or(true));
        if focused && !self.window_focused {
            for tab in self.tabs.tabs() {
                if matches!(tab.folder_view.sort, Sort::Accessed | Sort::MostOpened)
                    || tab.filters_by_opening()
                {
                    TabAction::ForceRefresh.schedule_tab(ctx, tab.id);
                }
            }
        }
        self.window_focused = focused;
    }

    /// Runs queued actions, each in the window it came from.
    fn drain_command_queue(&mut self, ctx: &egui::Context) {
        // What the core's handlers did since the last frame comes first.
        self.tabs.begin_frame(ctx);
        self.follow_core(ctx);
        self.tabs.follow_core_selections();
        self.follow_file_ops(ctx);
        self.follow_core_toasts(ctx);
        self.follow_plugin_dialogs();
        self.follow_eject_confirm();
        self.sync_drive_targets();
        self.follow_core_dialogs();
        // The system's folder panel, on this (the UI) thread as macOS wants.
        #[cfg(not(test))]
        self.tabs
            .answer_folder_picks(|title| rfd::FileDialog::new().set_title(title).pick_folder());
        // The core restarts the app (for Full Disk Access) by quitting it.
        if self.tabs.take_quit() {
            ctx.send_viewport_cmd(egui::ViewportCommand::Close);
        }
        keymap::follow_core(ctx, &self.tabs.core_view().commands);
        crate::locations::Locations::mirror(ctx, &self.tabs.core_view().favorites);
        self.tabs.sync_core_rows();
        self.follow_core_settings();
        let current = self.tabs.current_window();
        // Tests' tabs go to their folders as the app's first actions.
        #[cfg(test)]
        for (id, path) in self.tabs.take_test_opens() {
            self.handle_action(
                ctx,
                ActionToPerform::TabAction(TabTarget::TabWithId(id), TabAction::ChangePaths(path)),
            );
        }
        while let Some(queued) = commands::pop_queued(ctx) {
            self.tabs
                .set_current_window(queued.window.unwrap_or(self.focused_window));
            let window = self.tabs.current_window();
            commands::in_window(ctx, window, || self.handle_action(ctx, queued.action));
            self.claim_modal();
        }
        self.tabs.set_current_window(current);
    }

    /// A dialog that just opened belongs to the current window.
    const fn claim_modal(&mut self) {
        match (&self.display_modal, self.modal_window) {
            (Some(_), None) => self.modal_window = Some(self.tabs.current_window()),
            (None, Some(_)) => self.modal_window = None,
            _ => {}
        }
    }

    /// Width of the current window's content, as of its last frame.
    fn window_width(&self, ctx: &egui::Context) -> f32 {
        self.tabs
            .window()
            .content_rect
            .unwrap_or_else(|| ctx.content_rect())
            .width()
    }
}

pub use dirfleet_core::{DataSource, DisplayType, Sort};

impl Default for App {
    fn default() -> Self {
        Self::with_workspace(crate::app::dock::Workspace::new(&get_starting_path()))
    }
}

impl App {
    /// The app showing `tabs`, with nothing else kept yet.
    fn with_workspace(tabs: crate::app::dock::Workspace) -> Self {
        let command_palette = CommandPalette::default();
        Self {
            #[cfg(windows)]
            chrome: egui_mev_app::NativeChrome::new(egui_mev_theme::AccentShades::system()),
            user_locations: Locations::get_user_dirs(),
            tabs,
            open_history_generation: 0,
            window_focused: true,
            settings: ApplicationSettings::default(),
            core_settings_seen: settings::KeptSettings::default(),
            display_modal: None,
            core_toasts_seen: 0,
            modal_window: None,
            focused_window: WindowId::MAIN,
            command_palette,
            assets: AssetManager::default(),
            #[cfg(windows)]
            pending_system_menu: None,
            file_ops: file_ops::FileOps::default(),
            rename: None,
            pending_delete: file_ops::PendingDelete::default(),
            pending_drop: None,
            cut_sequence: 0,
            core_clip: None,
            choose_folder: None,
            saved_editor: None,
            batch_rename: None,
            thumbnail_picker: None,
            plugin_confirm: None,
            #[cfg(feature = "profiling")]
            profiler_visible: true,
            #[cfg(feature = "profiling")]
            frame_tracker: crate::profiler::FrameTracker::new(),
        }
    }
}

impl App {
    fn load_locations(&mut self) {
        self.user_locations = Locations::get_user_dirs();
    }
    /// Called once before the first frame.
    /// The app, its core keeping its state in `state_file` (its keymap,
    /// tags, folder views, windows and the rest of `PersistedState`, with
    /// the effects' files beside it); nothing is kept without one.
    pub fn new(cc: &eframe::CreationContext<'_>, state_file: Option<PathBuf>) -> Self {
        ui::install_theme(&cc.egui_ctx);

        #[cfg(debug_assertions)]
        cc.egui_ctx.global_style_mut(|style| {
            style.debug.show_unaligned = false;
        });

        // What earlier builds kept goes to the core once.
        let storage = cc.storage;
        if let Some(storage) = storage {
            crate::legacy_import::remember(storage.get_string("egui").as_deref());
        }
        // The one core of the app: it opens the windows it kept, or one at
        // the folder the app was started with.
        let core = core_link::CoreLink::starting(
            state_file,
            storage.map(crate::legacy_import::read),
            opened_folder(),
        );
        let mut app = Self::with_workspace(crate::app::dock::Workspace::started(
            core,
            &get_starting_path(),
        ));
        app.load_locations();
        #[cfg(feature = "profiling")]
        {
            app.profiler_visible = true;
        }
        app
    }

    /// Sends the core what the settings dialog, the panels' edges and the
    /// toggles changed, and takes what the core changed (its saved state
    /// loading, an import, a restore). When both changed, egui's wins.
    fn follow_core_settings(&mut self) {
        let view = self.tabs.core_view();
        let core = (view.settings.clone(), view.panels, view.inspector_shown);
        let mut mine = self.settings.kept();
        // An inspector shown over a narrow window shows as the inspector does.
        mine.2 |= self.tabs.window().inspector_overlay;
        let seen = &self.core_settings_seen;
        if *seen != mine && mine != core {
            let (settings, panels, shown) = mine;
            if settings != core.0 {
                self.tabs
                    .send_to_core(dirfleet_core::app::Event::ChangeSettings { settings });
            }
            if panels != core.1 {
                self.tabs
                    .send_to_core(dirfleet_core::app::Event::SetPanels(panels));
            }
            if shown != core.2 {
                self.tabs
                    .send_to_core(dirfleet_core::app::Event::SetInspector { shown });
            }
        } else if *seen != core {
            let (icon_size, inspector) = (
                self.settings.core.icon_size,
                self.settings.inspector_visible,
            );
            self.settings.take_kept(core);
            // While the overlay shows, the core's says nothing of the setting.
            if self.tabs.window().inspector_overlay {
                self.settings.inspector_visible = inspector;
            }
            if self.settings.core.icon_size != icon_size {
                self.assets.set_icon_size(self.settings.core.icon_size);
            }
        }
        let mut seen = self.settings.kept();
        seen.2 |= self.tabs.window().inspector_overlay;
        self.core_settings_seen = seen;
    }

    #[allow(clippy::too_many_lines)]
    fn handle_action(&mut self, ctx: &egui::Context, action: ActionToPerform) {
        #[cfg(feature = "profiling")]
        puffin::profile_function!("lwa_fm::handle_action");

        match action {
            ActionToPerform::ToggleSidebar => {
                if self.window_width(ctx) < 800.0 {
                    let window = self.tabs.window_mut();
                    window.sidebar_overlay = !window.sidebar_overlay;
                } else {
                    self.settings.panels.sidebar_shown = !self.settings.panels.sidebar_shown;
                }
            }
            ActionToPerform::ToggleInspector => {
                if self.window_width(ctx) < 1000.0 {
                    let window = self.tabs.window_mut();
                    window.inspector_overlay = !window.inspector_overlay;
                } else {
                    self.settings.inspector_visible = !self.settings.inspector_visible;
                }
            }
            ActionToPerform::TabAction(target, action) => {
                if target == TabTarget::AllTabs {
                    let tabs_ids = self.tabs.get_tab_ids();
                    for id in tabs_ids {
                        ActionToPerform::TabAction(TabTarget::TabWithId(id), action.clone())
                            .schedule(ctx);
                    }
                    return;
                }
                let tab_id = match target {
                    TabTarget::ActiveTab => self.tabs.get_current_index(),
                    TabTarget::TabWithId(id) => Some(id),
                    TabTarget::AllTabs => None,
                };
                let Some(tab_id) = tab_id else {
                    return;
                };
                match action {
                    commands::TabAction::ChangePaths(path) => {
                        #[cfg(feature = "profiling")]
                        puffin::profile_scope!(
                            "lwa_fm::handle_action::ChangePaths: {}",
                            path.get_name_from_path()
                        );
                        let Some(tab) = self.tabs.get_tab_by_id(tab_id) else {
                            return;
                        };
                        // The core ends the search when the tab opens a
                        // folder, and keeps it in the history.
                        tab.set_path(path);
                        let shown = tab.current_path.clone();
                        self.tabs.navigated(tab_id, &shown);
                        let Some(tab) = self.tabs.get_tab_by_id(tab_id) else {
                            return;
                        };
                        if let Some(edit) = &tab.path_edit {
                            // An address being typed survives only when it
                            // is where the tab went.
                            tab.path_edit = tab
                                .current_path
                                .single_path()
                                .filter(|p| Path::new(&edit.text_input) == p.as_path())
                                .map(|p| DirectoryPathInfo::build(&p));
                        }
                        self.handle_action(
                            ctx,
                            ActionToPerform::TabAction(
                                TabTarget::TabWithId(tab_id),
                                TabAction::RequestFilesRefresh,
                            ),
                        );
                    }
                    commands::TabAction::ForceRefresh => {
                        #[cfg(feature = "profiling")]
                        puffin::profile_scope!("lwa_fm::handle_action::ForceRefresh");
                        // The core's read after a refresh is always from the
                        // disk, never from a kept listing.
                        self.handle_action(
                            ctx,
                            ActionToPerform::TabAction(
                                TabTarget::TabWithId(tab_id),
                                TabAction::RequestFilesRefresh,
                            ),
                        );
                    }
                    commands::TabAction::RequestFilesRefresh => {
                        #[cfg(feature = "profiling")]
                        puffin::profile_scope!("lwa_fm::handle_action::RefreshFiles");
                        let Some(tab) = self.tabs.get_tab_by_id(tab_id) else {
                            return;
                        };
                        let core_lists = core_lists(tab);
                        if core_lists && self.tabs.shown_in_core(tab_id).is_some() {
                            self.refresh_from_core(tab_id);
                            return;
                        }
                        let Some(tab) = self.tabs.get_tab_by_id(tab_id) else {
                            return;
                        };
                        if core_lists {
                            // The core reads what its panes show: a tab
                            // behind another is read when it comes to the
                            // front (`MyTabViewer::ui`).
                            tab.refresh_when_shown = true;
                        } else {
                            // Nowhere: nothing to show.
                            tab.set_rows(dirfleet_core::app::SharedListing::default());
                            tab.load = crate::app::dock::LoadState::Idle;
                        }
                    }
                    commands::TabAction::SyncPathFromCore(path) => {
                        let Some(tab) = self.tabs.get_tab_by_id(tab_id) else {
                            return;
                        };
                        tab.set_path(path);
                        if let Some(edit) = &tab.path_edit {
                            tab.path_edit = tab
                                .current_path
                                .single_path()
                                .filter(|p| Path::new(&edit.text_input) == p.as_path())
                                .map(|p| DirectoryPathInfo::build(&p));
                        }
                    }
                    commands::TabAction::SearchInFavorites(start) => {
                        let Some(tab) = self.tabs.get_tab_by_id(tab_id) else {
                            return;
                        };
                        let favorites = Locations::favorites(ctx);
                        if favorites.locations.is_empty() {
                            return;
                        }
                        // The core searches the favorites instead of the
                        // tab's folder, or goes back to it; egui follows passively.
                        let _ = tab;
                        self.tabs
                            .send_to_core(dirfleet_core::app::Event::SetSearchFavorites {
                                tab: tab_id.number(),
                                on: start,
                            });
                        self.follow_core(ctx);
                    }
                }
            }
            ActionToPerform::NewTab(path) => {
                self.tabs.open_in_new_tab(&path);
            }
            ActionToPerform::NewWindow(path) => {
                self.tabs.open_window_at(&path);
            }
            ActionToPerform::OpenTrash { new_tab } => self.open_trash(ctx, new_tab),
            ActionToPerform::ConfirmEmptyTrash => self.confirm_empty_trash(),
            ActionToPerform::RestoreTrashSelection => self.restore_trash_selection(ctx),
            ActionToPerform::CloseActiveModalWindow => {
                self.display_modal = None;
                self.assets.set_icon_size(self.settings.core.icon_size);
                TabAction::RequestFilesRefresh.schedule_active_tab(ctx);
            }
            ActionToPerform::ViewSettingsChanged(source) => {
                let Some(active_tab) = self.tabs.get_current_tab() else {
                    return;
                };
                let active_path = active_tab.current_path.clone();
                for tab_id in self.tabs.get_tab_ids() {
                    let view = self
                        .tabs
                        .get_tab_by_id(tab_id)
                        .map(|tab| tab.current_path.clone())
                        .map(|path| self.tabs.folder_view(&path))
                        .unwrap_or_default();
                    if let Some(tab) = self.tabs.get_tab_by_id(tab_id)
                        && (source == DataSource::Settings || tab.current_path == active_path)
                    {
                        let hidden_before = tab.show_hidden;
                        tab.update_settings(view);
                        // The core sorts what it shows; hidden items need
                        // the folder read again.
                        if tab.show_hidden != hidden_before {
                            TabAction::RequestFilesRefresh.schedule_tab(ctx, tab_id);
                        }
                    }
                }
            }
            ActionToPerform::ToggleModalWindow(modal_window) => {
                if let Some(modal) = &self.display_modal {
                    if modal.eq(&modal_window) {
                        self.display_modal = None;
                    } else {
                        self.display_modal = Some(modal_window);
                    }
                } else {
                    self.display_modal = Some(modal_window);
                }
            }
            ActionToPerform::ToggleTopEdit => {
                let favorites: Vec<(String, PathBuf)> = Locations::favorites(ctx)
                    .locations
                    .iter()
                    .map(|location| {
                        (
                            location.name.to_string(),
                            PathBuf::from(location.path.as_ref()),
                        )
                    })
                    .collect();
                let recent = if self.settings.core.show_recent {
                    self.tabs.recent()
                } else {
                    Vec::new()
                };
                let Some(tab) = self.tabs.get_current_tab() else {
                    return;
                };
                if tab.path_edit.take().is_none()
                    && let Some(path) = tab.current_path.single_path()
                {
                    tab.path_edit =
                        Some(DirectoryPathInfo::build(&path).with_shortcuts(favorites, &recent));
                    ctx.memory_mut(|memory| {
                        memory.request_focus(egui::Id::unique(("path_editor", tab.id)));
                    });
                }
            }
            ActionToPerform::AddToFavorites(path) => {
                self.tabs
                    .send_to_core(dirfleet_core::app::Event::AddFavorite {
                        path: path.into_owned(),
                    });
            }
            ActionToPerform::RemoveFromFavorites(path) => {
                self.tabs
                    .send_to_core(dirfleet_core::app::Event::RemoveFavorite {
                        path: path.into_owned(),
                    });
            }
            ActionToPerform::RunCommand(command) => self.run_command(ctx, command),
            ActionToPerform::CancelFileOp(id) => self.cancel_file_op(id),
            ActionToPerform::CoreEvent(event) => self.tabs.send_to_core(*event),
            ActionToPerform::Transfer { srcs, dst, moving } => {
                self.transfer(ctx, srcs, dst, moving);
            }
            ActionToPerform::DropTransfer { srcs, dst, moving } => {
                self.drop_transfer(ctx, srcs, dst, moving);
            }
            ActionToPerform::DropToTrash(paths) => self.drop_to_trash(ctx, paths),
            ActionToPerform::BeginRename(path) => self.begin_rename(ctx, &path),
            ActionToPerform::PasteInto(folder) => self.paste_into(ctx, folder),
            ActionToPerform::RunSavedSearch { id, target } => {
                self.run_saved_search(ctx, id, target);
            }
            ActionToPerform::EditSavedSearch(id) => self.open_edit_dialog(ctx, id),
            ActionToPerform::DuplicateSavedSearch(id) => self.duplicate_saved_search(ctx, id),
            ActionToPerform::DeleteSavedSearch(id) => self.delete_saved_search(ctx, id),
            ActionToPerform::MoveSavedSearch { id, to } => self.move_saved_search(ctx, id, to),
            ActionToPerform::ChooseTransferTarget { srcs, moving } => {
                let start = self.current_folder().unwrap_or_default();
                self.choose_folder = Some(file_ops::ChooseFolder::new(srcs, moving, &start));
                self.display_modal = Some(ModalWindow::ChooseFolder);
            }
            ActionToPerform::RunPluginAction(action) => self.run_plugin_action(action),
            ActionToPerform::SelectThumbnail(entry) => {
                self.open_thumbnail_picker(&entry.get_path());
            }
            ActionToPerform::ResetThumbnail(path) => self.reset_thumbnail(&path),
            #[cfg(windows)]
            ActionToPerform::ShowSystemContextMenu(paths) => self.request_system_menu(ctx, paths),
        }
    }
}

impl App {
    /// Shows in egui where the core moved tabs by itself, and the listings
    /// it read for them.
    fn follow_core(&mut self, ctx: &egui::Context) {
        for (id, path) in self.tabs.take_follows() {
            // Core already navigated/started the exact read or walk; update
            // egui's path & breadcrumbs passively without bouncing Refresh back.
            self.handle_action(
                ctx,
                ActionToPerform::TabAction(
                    TabTarget::TabWithId(id),
                    TabAction::SyncPathFromCore(path),
                ),
            );
        }
        for (id, listing) in self.tabs.take_listings() {
            self.follow_core_rows(ctx, id, listing);
        }
        // The subfolders a crumb's menu asked the core for.
        for tab in self
            .tabs
            .core_view()
            .windows
            .iter()
            .flat_map(|window| window.panes.iter().map(|pane| &pane.shown))
        {
            if let Some(children) = &tab.children {
                breadcrumbs::show_children(ctx, &children.path, &children.names);
            }
        }
    }

    /// A refresh of a tab the core lists: egui's sort and hidden-files
    /// settings go to the core, and the core's listing is shown as soon as
    /// it has one for the folder.
    fn refresh_from_core(&mut self, id: crate::app::dock::TabId) {
        let Some(path) = self
            .tabs
            .get_tab_by_id(id)
            .map(|tab| tab.current_path.clone())
        else {
            return;
        };
        let view = self.tabs.folder_view(&path);
        let Some(tab) = self.tabs.get_tab_by_id(id) else {
            return;
        };
        tab.update_settings(view);
        // A scan's results are found again only when asked (Refresh).
        let results = tab.results.is_some();
        // Waiting first, so whatever the core finishes from here on, even at
        // once, is shown with the next frame, as egui's own reads were.
        tab.load = crate::app::dock::LoadState::loading(
            path.is_trash()
                .then(|| format!("Reading the {}…", crate::fileops::trash_bin::LABEL)),
        );
        self.tabs.navigated(id, &path);
        // A refresh reads the folder again, unless the core already is.
        if !results && !self.tabs.shown_in_core(id).is_some_and(|tab| tab.loading) {
            self.tabs
                .send_to_core(dirfleet_core::app::Event::Refresh { tab: id.number() });
        }
        // Queued even when the core finished before egui waited.
        self.tabs.note_core_listings();
    }

    /// Shows the rows the core read.
    fn follow_core_rows(
        &mut self,
        ctx: &egui::Context,
        id: crate::app::dock::TabId,
        listing: crate::app::dock::CoreListing,
    ) {
        let Some(tab) = self.tabs.get_tab_by_id(id) else {
            return;
        };
        if !core_lists(tab) || tab.current_path != listing.path {
            return;
        }
        // The Trash that can't be read says why (on a Mac, that the app
        // needs Full Disk Access), as egui's own read of it did.
        if tab.current_path.is_trash()
            && let Some(error) = &listing.error
        {
            crate::app::commands::show_toast(
                ctx,
                dirfleet_core::app::ToastKind::Error,
                error.clone(),
            );
        }
        let (listing_loading, progress) = (listing.loading, listing.progress);
        tab.set_rows(listing.shared);
        // A search through subfolders shows what it found so far.
        tab.load = if listing_loading {
            crate::app::dock::LoadState::loading((!progress.is_empty()).then_some(progress))
        } else {
            crate::app::dock::LoadState::Idle
        };
    }

    /// Back or Forward: the core steps through the tab's history (folders
    /// and searches), and egui follows where it went.
    fn step_in_core(&mut self, ctx: &egui::Context, forward: bool) {
        let Some(id) = self.tabs.get_current_index() else {
            return;
        };
        if self.tabs.shown_in_core(id).is_none() {
            return;
        }
        let tab = id.number();
        self.tabs.send_to_core(if forward {
            dirfleet_core::app::Event::Forward { tab }
        } else {
            dirfleet_core::app::Event::Back { tab }
        });
        self.follow_core(ctx);
    }

    /// Up, when the core shows the current tab's folder too: the core goes
    /// up and egui follows. False when egui must go up itself (several
    /// folders, the Trash, or a folder the core doesn't show).
    fn up_in_core(&mut self, ctx: &egui::Context) -> bool {
        let Some(id) = self.tabs.get_current_index() else {
            return false;
        };
        let Some(path) = self
            .tabs
            .get_tab_by_id(id)
            .map(|tab| tab.current_path.clone())
        else {
            return false;
        };
        if !matches!(path, CurrentPath::One(_)) || self.tabs.core_path(id) != Some(&path) {
            return false;
        }
        self.tabs
            .send_to_core(dirfleet_core::app::Event::Up { tab: id.number() });
        let moved = self.tabs.core_path(id) != Some(&path);
        self.follow_core(ctx);
        moved
    }

    /// Runs an app-wide command from the keymap (shortcut or mouse button).
    #[allow(clippy::too_many_lines)]
    pub(crate) fn run_command(&mut self, ctx: &egui::Context, command: keymap::Command) {
        use keymap::Command;
        // Recycle Bin rows are not files at their shown paths, so only
        // delete-for-good applies to them.
        if self.in_trash_view() {
            match command {
                Command::Delete | Command::DeletePermanently => {
                    self.purge_trash_selection();
                    return;
                }
                Command::Rename
                | Command::NewFolder
                | Command::Duplicate
                | Command::Cut
                | Command::Copy
                | Command::Paste
                | Command::CopyAsPath => return,
                _ => {}
            }
        }
        match command {
            Command::Up if self.up_in_core(ctx) => {}
            Command::Back | Command::Forward => self.step_in_core(ctx, command == Command::Forward),
            Command::Up => {
                let Some(tab) = self.tabs.get_current_tab() else {
                    return;
                };
                if let Some(parent) = tab.current_path.parent() {
                    TabAction::ChangePaths(crate::app::dock::existing_dir(parent))
                        .schedule_tab(ctx, tab.id);
                }
            }
            // A tab the core lists is read again by the core (`refresh_from_core`).
            Command::Refresh => TabAction::ForceRefresh.schedule_active_tab(ctx),
            Command::FocusSearch => {
                let Some(tab) = self.tabs.get_current_tab() else {
                    return;
                };
                if tab.search.is_none() {
                    let tab = tab.id.number();
                    self.tabs
                        .send_to_core(dirfleet_core::app::Event::OpenSearch { tab });
                } else {
                    // The search panel re-requests focus when the flag is gone.
                    let id = egui::Id::unique(("search_focus", tab.id));
                    ctx.data_mut(|data| data.remove::<bool>(id));
                }
            }
            Command::DeepSearch => {
                let Some(tab) = self.tabs.get_current_tab() else {
                    return;
                };
                let tab_id = tab.id;
                let tab_num = tab_id.number();
                self.tabs
                    .send_to_core(dirfleet_core::app::Event::OpenDeepSearch { tab: tab_num });
                let id = egui::Id::unique(("search_focus", tab_id));
                ctx.data_mut(|data| data.remove::<bool>(id));
            }
            Command::FocusAddress => {
                let Some(tab) = self.tabs.get_current_tab() else {
                    return;
                };
                if tab.path_edit.is_some() {
                    ctx.memory_mut(|memory| {
                        memory.request_focus(egui::Id::unique(("path_editor", tab.id)));
                    });
                } else {
                    ActionToPerform::ToggleTopEdit.schedule(ctx);
                }
            }
            Command::Palette => self.open_palette(),
            Command::Settings => {
                ActionToPerform::ToggleModalWindow(ModalWindow::Settings).schedule(ctx);
            }
            Command::ShortcutHelp => {
                ActionToPerform::ToggleModalWindow(ModalWindow::Shortcuts).schedule(ctx);
            }
            Command::ToggleSidebar => ActionToPerform::ToggleSidebar.schedule(ctx),
            Command::ToggleInspector => ActionToPerform::ToggleInspector.schedule(ctx),
            Command::NewTab => {
                if let Some(path) = self.tabs.get_current_path() {
                    self.tabs.open_in_new_tab(&path);
                }
            }
            Command::NewWindow => {
                if let Some(path) = self.tabs.get_current_path() {
                    self.tabs.open_window_at(&path);
                }
            }
            Command::Delete => self.trash_selection(ctx),
            Command::DeletePermanently => self.confirm_delete_selection(),
            Command::Rename => self.rename_selection(ctx),
            Command::NewFolder => self.new_item(ctx, true),
            Command::Duplicate => self.duplicate_selection(ctx),
            Command::CopyToOtherPane
            | Command::MoveToOtherPane
            | Command::SwapPanes
            | Command::MirrorPane
            | Command::SelectByPattern
            | Command::SelectSameExtension
            | Command::FindDuplicates
            | Command::CompareFolders
            | Command::ToggleHidden
            | Command::ViewList
            | Command::ViewGrid
            | Command::CopyAsPath
            | Command::ReopenClosedTab => self.run_core_command(command),
            Command::Cut => self.copy_selection(crate::clipboard::Mode::Cut),
            Command::Copy => self.copy_selection(crate::clipboard::Mode::Copy),
            Command::Paste => {
                if let Some(folder) = self.current_folder() {
                    self.paste_into(ctx, folder);
                } else {
                    self.toast(
                        dirfleet_core::app::ToastKind::Info,
                        "Open a single folder to paste into it.".to_owned(),
                    );
                }
            }
            Command::SaveSearch => {
                let saved = self
                    .tabs
                    .get_current_tab()
                    .and_then(|tab| tab.search.as_ref())
                    .map(|search| search.saved_from);
                match saved {
                    Some(Some(_)) => self.update_saved_from_tab(ctx),
                    Some(None) => self.open_save_dialog(ctx),
                    None => {}
                }
            }
            Command::MatchCase => {
                let Some(tab) = self.tabs.get_current_tab() else {
                    return;
                };
                if let Some(search) = &tab.search {
                    let event = dirfleet_core::app::Event::SetSearchCase {
                        tab: tab.id.number(),
                        on: !search.case_sensitive,
                    };
                    self.tabs.send_to_core(event);
                }
            }
            Command::InvertFilter => {
                let Some(tab) = self.tabs.get_current_tab() else {
                    return;
                };
                if let Some(search) = &tab.search {
                    let event = dirfleet_core::app::Event::SetSearchInvert {
                        tab: tab.id.number(),
                        on: !search.invert,
                    };
                    self.tabs.send_to_core(event);
                }
            }
            Command::Undo => self.undo(ctx, false),
            Command::Redo => self.undo(ctx, true),
            Command::CloseTab => self.tabs.close_active_tab(),
            Command::NextTab => self.tabs.cycle_active_tab(true),
            Command::SelectTab(n) => self.tabs.select_tab(n),
            Command::PreviousTab => self.tabs.cycle_active_tab(false),
            #[cfg(feature = "profiling")]
            Command::Profiler => self.profiler_visible = !self.profiler_visible,
        }
    }

    pub(crate) fn render_browser(&mut self, root: &mut egui::Ui) {
        let ctx = &root.ctx().clone();
        self.settings.appearance().apply(ctx);
        if self.display_modal.is_some() {
            root.disable();
        }
        // The file view takes keyboard input unless a dialog or overlay is
        // open; text fields are excluded where the keys are handled.
        let window = self.tabs.window();
        let takes_keys =
            self.display_modal.is_none() && !window.sidebar_overlay && !window.inspector_overlay;
        self.tabs.focused = takes_keys;
        self.tabs.follow_core_selections();
        if takes_keys {
            for command in keymap::pressed(ctx) {
                self.run_command(ctx, command);
            }
            self.plugin_shortcuts(ctx);
        }
        self.top_panel(root);
        #[cfg(target_os = "macos")]
        if self.tabs.current_window() == WindowId::MAIN {
            self.disk_access_banner(root);
        }
        self.bottom_panel(root);
        self.plugin_bar(root);
        self.left_side_panel(root);
        self.central_panel(root);
        self.panel_overlays(ctx);
    }

    /// Draws the current window: its panels and tabs, plus the open dialog
    /// and toasts when they belong to it.
    fn render_window(&mut self, ui: &mut egui::Ui) {
        let ctx = ui.ctx().clone();
        // Before anything reads the frame's keys.
        keymap::clipboard_keys_for_text(&ctx);
        let id = self.tabs.current_window();
        let (focused, outer, content) = ctx.input(|i| {
            let viewport = i.viewport();
            (viewport.focused, viewport.outer_rect, i.content_rect())
        });
        if focused == Some(true) {
            self.focused_window = id;
        }
        let window = self.tabs.window_mut();
        window.outer_rect = outer;
        window.content_rect = Some(content);
        // Not while a button is held: the window may be moving still.
        if !ctx.input(|i| i.pointer.any_down()) {
            self.tabs.note_frame(id, outer, content);
        }
        commands::in_window(&ctx, id, || {
            if self.display_modal.is_none() {
                self.handle_external_drop(&ctx);
            }
            self.render_browser(ui);
            self.hand_off_external_drag(&ctx);
            self.claim_modal();
            if self.modal_window == Some(id) {
                self.render_modal(&ctx);
            }
        });
        if self.focused_window == id {
            Self::drag_badge(&ctx);
            show_toasts(&ctx);
        }
    }

    /// Draws every window but the main one, each in its own OS window.
    fn render_other_windows(&mut self, ctx: &egui::Context) {
        for id in self.tabs.window_ids() {
            if id == WindowId::MAIN {
                continue;
            }
            let Some(window) = self.tabs.window_by_id_mut(id) else {
                continue;
            };
            let mut builder = egui::ViewportBuilder::default()
                .with_app_id(crate::consts::APP_ID)
                .with_title(crate::consts::APP_NAME)
                .with_icon(std::sync::Arc::clone(&WINDOW_ICON))
                .with_min_inner_size([640.0, 420.0])
                .with_inner_size([1100.0, 720.0]);
            if let Some(rect) = window.open_at {
                builder = builder
                    .with_position(rect.min)
                    .with_inner_size(rect.size().max(egui::vec2(640.0, 420.0)));
            }
            ctx.show_viewport_immediate(crate::app::dock::viewport(id), builder, |ui, _class| {
                self.tabs.set_current_window(id);
                self.render_window(ui);
                if ui.input(|i| i.viewport().close_requested()) {
                    self.tabs.close_window(id);
                }
            });
        }
        self.tabs.set_current_window(WindowId::MAIN);
    }
}

/// The app icon, for windows opened after the first.
static WINDOW_ICON: LazyLock<std::sync::Arc<egui::IconData>> = LazyLock::new(|| {
    std::sync::Arc::new(
        eframe::icon_data::from_png_bytes(crate::consts::WINDOW_ICON_PNG).unwrap_or_default(),
    )
});

impl eframe::App for App {
    fn on_exit(&mut self) {
        // Windows closing from now on stay kept for the next run.
        self.tabs.send_to_core(dirfleet_core::app::Event::Quitting);
    }

    #[allow(unused_variables)]
    fn ui(&mut self, ui: &mut egui::Ui, frame: &mut eframe::Frame) {
        let ctx = ui.ctx().clone();
        #[cfg(feature = "profiling")]
        {
            puffin::profile_function!("my_update");
            self.frame_tracker.begin_frame();
            if let Some(render_state) = frame.wgpu_render_state() {
                self.frame_tracker.report_gpu_status(&render_state.device);
            }
        }
        // Nothing animates behind a dialog.
        self.assets
            .set_previews_paused(self.display_modal.is_some());
        self.assets.begin_frame();
        self.assets.poll_results(&ctx);
        self.drain_command_queue(&ctx);
        #[cfg(windows)]
        self.show_pending_system_menu(&ctx);
        self.sync_open_history(&ctx);
        self.forget_stale_cut();
        self.tabs.set_current_window(WindowId::MAIN);
        self.render_window(ui);
        // Closing the main window while others are open keeps the app
        // running: the main window takes over another window's tabs.
        if ctx.input(|i| i.viewport().close_requested()) && self.tabs.adopt_into_main() {
            ctx.send_viewport_cmd(egui::ViewportCommand::CancelClose);
        }
        #[cfg(windows)]
        self.chrome.sync(&ctx, frame);

        #[cfg(feature = "profiling")]
        crate::profiler::profiler_window(&ctx, &mut self.profiler_visible);

        self.render_other_windows(&ctx);
        self.drain_command_queue(&ctx);
        for tab in self.tabs.take_retired() {
            tab.release(&ctx);
        }
        // Defensive: keep the UI ticking while any tab is loading
        if self.tabs.has_loading() {
            #[cfg(feature = "profiling")]
            puffin::profile_scope!("lwa_fm::repaint::loading_tab");
            ctx.request_repaint_after(Duration::from_millis(80));
        }
        self.assets.end_frame();
        #[cfg(feature = "profiling")]
        self.frame_tracker.end_frame();
    }
}

/// Whether the core lists what `tab` shows: a folder or several (the
/// favorites), searched as deep and in whatever other folders its search
/// says, the Trash, or what a scan found. Only a tab that is nowhere
/// (`CurrentPath::None` without results) has nothing to list.
const fn core_lists(tab: &crate::app::dock::TabData) -> bool {
    tab.results.is_some() || !matches!(tab.current_path, CurrentPath::None)
}

/// Tabs to open at startup: a folder given on the command line, otherwise
/// the windows and tabs that were open when the app last closed.
/// The folder the app was started with, if any.
fn opened_folder() -> Option<PathBuf> {
    std::env::args_os().nth(1).map(PathBuf::from)
}

fn get_starting_path() -> PathBuf {
    let args: Vec<String> = std::env::args().collect();
    if args.len() > 1 {
        return PathBuf::from(args[1].clone());
    }
    let cwd = std::env::current_dir().expect("Could not get current_dir");
    // Apps started from Finder or the Dock run in `/`; start at home instead.
    if cwd.parent().is_none()
        && let Some(dirs) = directories::UserDirs::new()
    {
        return dirs.home_dir().to_path_buf();
    }
    cwd
}
