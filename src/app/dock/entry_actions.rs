//! Per-entry actions shared by the list and grid views: context menu, activation, hover preview.
use super::{MyTabViewer, PopupOpened, TabData, popup_memory_id};
use crate::app::DisplayType;
use crate::app::assets::AssetManager;
use crate::app::assets::Preview;
use crate::app::commands::ActionToPerform;
use crate::app::commands::TabAction;
use crate::app::dock::TabId;
use crate::app::keymap::{self, Command};
use crate::app::top_bottom::sort_submenu;
use crate::data::files::EntryRef;
use crate::locations::Locations;
use dirfleet_core::app::{BashRuntime, BashScript, Event};
use egui::Id;
use egui::Ui;
use egui::Vec2;
use itertools::Itertools as _;
use std::path::{Path, PathBuf};

/// Whether what the tab shows can be changed: not the inside of an
/// archive, where the core would refuse.
fn writable(tab: &TabData) -> bool {
    tab.current_path.single_path().is_none_or(|path| {
        dirfleet_core::Location::parse(&path.to_string_lossy())
            .default_caps()
            .writable
    })
}

/// What the entry menu's sections act on.
#[allow(clippy::struct_excessive_bools)]
struct EntryMenu<'a, 'e> {
    tab: &'a TabData,
    /// The right-clicked item.
    entry: &'a EntryRef<'e>,
    /// The whole selection, which always includes `entry`.
    paths: &'a [PathBuf],
    single: bool,
    is_dir: bool,
    /// The window has a second pane, for the two-pane commands.
    other_pane: bool,
    /// Every tag, and those every selected item has: `None` where the
    /// core doesn't list what the tab shows.
    tags: &'a [dirfleet_core::app::TagView],
    selection_tags: Option<&'a [u32]>,
    /// `(can extract, can compress)` where the core lists the folder.
    archive: Option<(bool, bool)>,
    /// Opening with another app goes into the open history.
    track_opens: bool,
}

impl EntryMenu<'_, '_> {
    /// Ways to open the selection, or to find it elsewhere.
    fn open_section(&self, ui: &mut Ui) {
        if ui.button("Open").clicked() {
            MyTabViewer::activate_selection(ui.ctx(), self.tab, false);
            ui.close();
        }
        let path = self.entry.get_path();
        if self.single && self.entry.is_package() && ui.button("Show Package Contents").clicked() {
            TabAction::ChangePaths(crate::app::dock::existing_dir(path.clone()))
                .schedule_tab(ui.ctx(), self.tab.id);
            ui.close();
        }
        if self.single && self.is_dir {
            ui.menu_button("Open in", |ui| {
                crate::app::menus::open_folder_items(
                    ui,
                    &path,
                    ["New tab", "New window", "Terminal"],
                );
            });
        }
        #[cfg(any(windows, target_os = "macos"))]
        if self.single && !self.is_dir && ui.button("Open with…").clicked() {
            crate::shell::open_with(&path);
            crate::app::open_history::opened(ui.ctx(), &path, self.track_opens);
            ui.close();
        }
        if cfg!(windows)
            && self.single
            && !self.is_dir
            && !self.entry.is_package()
            && dirfleet_core::Location::parse(&self.entry.full_path_string())
                .as_local()
                .is_some()
            && let Some(script) =
                BashScript::from_path(&path, self.tab.current_path.single_path().as_deref())
        {
            ui.menu_button("Run with Bash", |ui| {
                for runtime in BashRuntime::ALL {
                    if ui.button(runtime.label()).clicked() {
                        ActionToPerform::CoreEvent(Box::new(Event::RunBash {
                            script: script.clone(),
                            runtime,
                        }))
                        .schedule(ui.ctx());
                        ui.close();
                    }
                }
            });
        }
        #[cfg(any(windows, target_os = "macos"))]
        if self.single && ui.button(crate::app::menus::reveal_label()).clicked() {
            crate::shell::display_in_explorer(&path).unwrap_or_else(|error| {
                crate::app::commands::show_toast(
                    ui.ctx(),
                    dirfleet_core::app::ToastKind::Error,
                    error.to_string(),
                );
            });
            ui.close();
        }
    }

    /// The everyday edits, which also have shortcuts.
    fn clipboard_section(&self, ui: &mut Ui) {
        let writable = writable(self.tab);
        ui.add_enabled_ui(writable, |ui| keymap::menu_button(ui, Command::Cut));
        keymap::menu_button(ui, Command::Copy);
        ui.add_enabled_ui(writable, |ui| {
            if self.single && self.is_dir && ui.button("Paste into folder").clicked() {
                ActionToPerform::PasteInto(self.entry.get_path()).schedule(ui.ctx());
                ui.close();
            }
            keymap::menu_button(ui, Command::Rename);
            keymap::menu_button(ui, Command::Delete);
        });
    }

    /// The rarer actions, kept in submenus.
    fn organize_section(&self, ui: &mut Ui, targets: &[PathBuf], favorites: &Locations) {
        if self.single
            && !self.is_dir
            && crate::app::assets::kinds::media_kind(Path::new(self.entry.file_name))
                == Some(crate::app::assets::kinds::MediaKind::Video)
        {
            let select = |ui: &mut Ui| {
                if ui.button("Select thumbnail…").clicked() {
                    ActionToPerform::SelectThumbnail(Box::new(self.entry.to_entry()))
                        .schedule(ui.ctx());
                    ui.close();
                }
            };
            // A submenu only pays off once there is something to reset.
            let path = self.entry.get_path();
            if crate::app::thumbnail_choice::has(&path) {
                ui.menu_button("Thumbnail", |ui| {
                    select(ui);
                    if ui.button("Reset thumbnail").clicked() {
                        ActionToPerform::ResetThumbnail(path).schedule(ui.ctx());
                        ui.close();
                    }
                });
            } else {
                select(ui);
            }
        }
        ui.menu_button("More", |ui| {
            ui.add_enabled_ui(writable(self.tab), |ui| {
                ui.menu_button("Move to", |ui| transfer_menu(ui, targets, self.paths, true));
            });
            ui.menu_button("Copy to", |ui| {
                transfer_menu(ui, targets, self.paths, false);
            });
            if self.other_pane {
                keymap::menu_button(ui, Command::CopyToOtherPane);
                keymap::menu_button(ui, Command::MoveToOtherPane);
            }
            let writable = writable(self.tab);
            ui.add_enabled_ui(writable, |ui| keymap::menu_button(ui, Command::Duplicate));
            keymap::menu_button(ui, Command::CopyAsPath);
            ui.add_enabled_ui(writable, |ui| {
                keymap::menu_button(ui, Command::DeletePermanently);
            });
            keymap::menu_button(ui, Command::SelectSameExtension);
            if let Some(cells) = self.archive {
                let tab = self.tab.id.number();
                if cells.0 && ui.button("Extract here").clicked() {
                    ActionToPerform::CoreEvent(Box::new(dirfleet_core::app::Event::ExtractHere {
                        tab,
                    }))
                    .schedule(ui.ctx());
                    ui.close();
                }
                if cells.1 && ui.button("Compress…").clicked() {
                    ActionToPerform::CoreEvent(Box::new(
                        dirfleet_core::app::Event::StartCompress { tab },
                    ))
                    .schedule(ui.ctx());
                    ui.close();
                }
            }
            if self.is_dir && ui.button("Find duplicates in selected folders").clicked() {
                ActionToPerform::CoreEvent(Box::new(dirfleet_core::app::Event::FindDuplicates {
                    tab: self.tab.id.number(),
                    selected: true,
                }))
                .schedule(ui.ctx());
                ui.close();
            }
            if self
                .paths
                .iter()
                .any(|path| crate::app::open_history::get(path).is_some())
                && ui.button("Remove from open history").clicked()
            {
                crate::app::open_history::forget(ui.ctx(), self.paths.iter().map(PathBuf::as_path));
                ui.close();
            }
        });
        // Tags are the core's, for what it shows of this folder.
        if let Some(selected) = self.selection_tags {
            crate::app::tags_ui::tags_menu(ui, self.tab.id.number(), self.tags, selected);
        }
        if self.single && self.is_dir {
            let path = PathBuf::from(self.entry.full_path_string());
            crate::app::menus::favorite_toggle(ui, &path, favorites);
        }
    }

    /// What the operating system offers for the selection. Draws its own
    /// separator, and nothing at all when there is nothing to offer.
    fn system_section(&self, ui: &mut Ui) {
        #[cfg(any(windows, target_os = "macos"))]
        if self.single {
            ui.separator();
            if ui.button(crate::app::menus::properties_label()).clicked() {
                crate::shell::open_properties(self.entry.get_path());
                ui.close();
            }
        }
        #[cfg(windows)]
        if shares_parent(self.paths) {
            if !self.single {
                ui.separator();
            }
            if ui.button("Windows context menu").clicked() {
                ActionToPerform::ShowSystemContextMenu(self.paths.to_vec()).schedule(ui.ctx());
                ui.close();
            }
        }
        #[cfg(not(any(windows, target_os = "macos")))]
        let _ = ui;
    }
}

/// Whether all the paths are in one folder, which the Windows shell needs to
/// build a menu for them together (search results can span folders).
#[cfg_attr(not(windows), allow(dead_code))]
fn shares_parent(paths: &[PathBuf]) -> bool {
    paths.iter().map(|path| path.parent()).all_equal()
}

impl MyTabViewer<'_> {
    /// Context menu for an item. It acts on the whole selection, which
    /// always includes the right-clicked item (right-click selects it first).
    pub(super) fn show_entry_context_menu(
        &self,
        row_response: &egui::Response,
        tab: &TabData,
        val: &EntryRef<'_>,
        row_index: usize,
        tab_popup_id: Id,
        favorites: &Locations,
    ) {
        let popup_id = tab_popup_id.with(row_index);
        egui::Popup::context_menu(row_response)
            .id(popup_id)
            .show(|ui| {
                ui.data_mut(|data| {
                    data.insert_temp(popup_memory_id(tab.id), PopupOpened(popup_id, row_index));
                });
                let mut paths: Vec<PathBuf> = tab
                    .selection
                    .rows()
                    .filter_map(|row| tab.entry_at(row).map(|entry| entry.get_path()))
                    .collect();
                if paths.is_empty() {
                    paths.push(val.get_path());
                }
                if tab.current_path.is_trash() {
                    Self::trash_entry_menu(ui);
                    return;
                }
                let menu = EntryMenu {
                    tab,
                    entry: val,
                    single: paths.len() == 1,
                    is_dir: !val.is_file(),
                    paths: &paths,
                    other_pane: self.other_pane,
                    tags: self.tags,
                    track_opens: self.track_opens,
                    selection_tags: self
                        .core_cells
                        .get(&tab.id)
                        .filter(|cells| std::sync::Arc::ptr_eq(&cells.listing, &tab.rows.listing))
                        .map(|cells| cells.selection_tags.as_slice()),
                    archive: self
                        .core_cells
                        .get(&tab.id)
                        .filter(|cells| std::sync::Arc::ptr_eq(&cells.listing, &tab.rows.listing))
                        .map(|cells| (cells.can_extract, cells.writable)),
                };
                let current = tab.current_path.single_path();
                let targets = self.transfer_targets(favorites, current.as_deref());
                let plugin_actions = self
                    .core_cells
                    .get(&tab.id)
                    .map(|cells| cells.plugin_actions.as_slice())
                    .unwrap_or_default();

                crate::app::menus::fit_to_window(ui, |ui| {
                    menu.open_section(ui);
                    ui.separator();
                    menu.clipboard_section(ui);
                    ui.separator();
                    menu.organize_section(ui, &targets, favorites);
                    crate::app::plugins_ui::menu_items(ui, plugin_actions, true);
                    menu.system_section(ui);
                });
            });
    }

    /// Folders offered by "Move to" / "Copy to": the other open tabs and the
    /// favorites, without the folder being shown.
    fn transfer_targets(&self, favorites: &Locations, current: Option<&Path>) -> Vec<PathBuf> {
        let mut targets: Vec<PathBuf> = Vec::new();
        for path in self.tab_paths.iter().cloned().chain(favorites.paths()) {
            if Some(path.as_path()) != current && !targets.contains(&path) {
                targets.push(path);
            }
        }
        targets
    }

    /// Context menu for the empty area of the view: actions on the folder
    /// being shown rather than on its items.
    pub(super) fn show_background_menu(
        response: &egui::Response,
        tab: &TabData,
        favorites: &Locations,
        folder_actions: &[dirfleet_core::app::PluginActionView],
    ) {
        response.context_menu(|ui| {
            ui.menu_button("View", |ui| {
                keymap::menu_toggle(ui, Command::ViewList, tab.display_type == DisplayType::List);
                keymap::menu_toggle(
                    ui,
                    Command::ViewGrid,
                    tab.display_type == DisplayType::Icons,
                );
            });
            sort_submenu(ui, tab);
            crate::app::top_bottom::group_submenu(ui, tab);
            keymap::menu_toggle(ui, Command::ToggleHidden, tab.show_hidden);
            keymap::menu_button(ui, Command::Refresh);
            ui.separator();
            if tab.current_path.is_trash() {
                if ui
                    .button(format!("Empty {}…", crate::fileops::trash_bin::LABEL))
                    .clicked()
                {
                    ActionToPerform::ConfirmEmptyTrash.schedule(ui.ctx());
                    ui.close();
                }
                return;
            }
            let writable = writable(tab);
            ui.add_enabled_ui(writable, |ui| keymap::menu_button(ui, Command::Paste));
            ui.add_enabled_ui(tab.current_path.single_path().is_some() && writable, |ui| {
                ui.menu_button("New", |ui| {
                    keymap::menu_button(ui, Command::NewFolder);
                    if ui.button("Text document").clicked() {
                        ActionToPerform::CoreEvent(Box::new(
                            dirfleet_core::app::Event::NewTextFile {
                                tab: tab.id.number(),
                            },
                        ))
                        .schedule(ui.ctx());
                        ui.close();
                    }
                });
            });
            keymap::menu_button(ui, Command::Undo);
            let Some(path) = tab.current_path.single_path() else {
                return;
            };
            crate::app::plugins_ui::menu_items(ui, folder_actions, false);
            ui.separator();
            crate::app::menus::folder_actions(ui, &path, favorites, false);
        });
    }

    /// The row menu in the Recycle Bin view.
    fn trash_entry_menu(ui: &mut Ui) {
        if crate::fileops::trash_bin::supports_restore() && ui.button("Restore").clicked() {
            ActionToPerform::RestoreTrashSelection.schedule(ui.ctx());
            ui.close();
        }
        keymap::menu_button(ui, Command::DeletePermanently);
        ui.separator();
        if ui
            .button(format!("Empty {}…", crate::fileops::trash_bin::LABEL))
            .clicked()
        {
            ActionToPerform::ConfirmEmptyTrash.schedule(ui.ctx());
            ui.close();
        }
    }

    /// [`Self::activate_entry`], for tests elsewhere in the app.
    #[cfg(test)]
    pub(crate) fn activate_entry_for_test(
        ctx: &egui::Context,
        entry: &crate::data::files::DirEntry,
        tab: u32,
    ) {
        let id = TabId::new(std::num::NonZeroU32::new(tab).expect("a tab id"));
        Self::activate_entry(ctx, &entry.entry_ref(), 0, id, false);
    }

    /// Opens `entry`, the tab's row `row`: a folder is gone into, a file
    /// opened by the core in its app.
    pub(super) fn activate_entry(
        ctx: &egui::Context,
        entry: &EntryRef<'_>,
        row: usize,
        tab_id: TabId,
        open_in_new_tab: bool,
    ) {
        // Inside an archive or on a server, and an archive itself, the core
        // opens: it
        // browses into archives (when the setting says so) and copies out
        // what opens in its app. It acts on the selection, which egui has
        // given it by then.
        let path = entry.full_path_string();
        if dirfleet_core::Location::parse(&path).as_local().is_none()
            || (entry.is_file() && dirfleet_core::app::is_archive_name(entry.file_name))
        {
            ActionToPerform::CoreEvent(Box::new(dirfleet_core::app::Event::OpenSelection {
                tab: tab_id.number(),
            }))
            .schedule(ctx);
            return;
        }
        if entry.is_file() {
            ActionToPerform::CoreEvent(Box::new(dirfleet_core::app::Event::OpenRow {
                tab: tab_id.number(),
                row: u32::try_from(row).unwrap_or(u32::MAX),
            }))
            .schedule(ctx);
        } else if entry.get_path().is_dir() {
            let path = crate::helper::normalize_path(&entry.get_path());
            if open_in_new_tab {
                ActionToPerform::NewTab(path).schedule(ctx);
            } else {
                TabAction::ChangePaths(crate::app::dock::existing_dir(path))
                    .schedule_tab(ctx, tab_id);
            }
        }
    }

    /// Tooltip of a list row: the preview, then the exact dates the columns
    /// show as "3 days ago".
    pub(super) fn show_row_tooltip(
        assets: &mut AssetManager,
        ui: &mut Ui,
        entry: &EntryRef<'_>,
        in_trash: bool,
    ) {
        Self::show_entry_hover_preview(assets, ui, entry);
        let modified = if in_trash { "Deleted" } else { "Modified" };
        for (label, timestamp) in [
            (modified, entry.meta.modified_at),
            ("Created", entry.meta.created_at),
            (
                "Opened",
                crate::app::open_history::last_opened(
                    crate::app::open_history::of_entry(entry),
                    entry.meta.accessed_at,
                ),
            ),
        ] {
            if *timestamp != 0 {
                ui.small(format!(
                    "{label}: {}",
                    crate::app::inspector::format_date(timestamp)
                ));
            }
        }
    }

    pub(super) fn show_entry_hover_preview(
        assets: &mut AssetManager,
        ui: &mut Ui,
        entry: &EntryRef<'_>,
    ) {
        match assets.request_preview(ui.ctx(), entry) {
            Preview::Ready(texture) => {
                ui.add(
                    egui::Image::new(&texture)
                        .maintain_aspect_ratio(true)
                        .max_size(Vec2::new(300.0, 300.0)),
                );
            }
            Preview::Sprite(frame) => {
                let scale = (300.0 / frame.cell_size.x)
                    .min(300.0 / frame.cell_size.y)
                    .min(1.0);
                ui.add(
                    egui::Image::new(&frame.texture)
                        .uv(frame.uv)
                        .fit_to_exact_size(frame.cell_size * scale),
                );
            }
            Preview::Pending => {
                if let Some(texture) = assets.request_entry_texture(entry) {
                    ui.add(
                        egui::Image::new(&texture)
                            .maintain_aspect_ratio(true)
                            .max_size(Vec2::new(300.0, 300.0)),
                    );
                }
                ui.label("Loading preview...");
                ui.label(entry.full_path_string());
            }
            Preview::Unavailable { reason } => {
                if let Some(texture) = assets.request_entry_texture(entry) {
                    ui.add(
                        egui::Image::new(&texture)
                            .maintain_aspect_ratio(true)
                            .max_size(Vec2::new(300.0, 300.0)),
                    );
                }
                ui.label("Preview unavailable");
                ui.small(reason);
                ui.label(entry.full_path_string());
            }
            Preview::Fallback => {
                ui.label(entry.full_path_string());
            }
        }
    }
}

fn transfer_menu(ui: &mut Ui, targets: &[PathBuf], paths: &[PathBuf], moving: bool) {
    crate::app::menus::fit_to_window(ui, |ui| {
        if ui.button("Choose folder…").clicked() {
            ActionToPerform::ChooseTransferTarget {
                srcs: paths.to_vec(),
                moving,
            }
            .schedule(ui.ctx());
            ui.close();
        }
        if !targets.is_empty() {
            ui.separator();
        }
        for target in targets {
            let name = target.file_name().map_or_else(
                || target.display().to_string(),
                |n| n.to_string_lossy().into_owned(),
            );
            if ui
                .button(name)
                .on_hover_text(target.display().to_string())
                .clicked()
            {
                ActionToPerform::Transfer {
                    srcs: paths.to_vec(),
                    dst: target.clone(),
                    moving,
                }
                .schedule(ui.ctx());
                ui.close();
            }
        }
    });
}

#[cfg(test)]
mod tests {
    use super::writable;
    use crate::app::dock::{CurrentPath, TabData};
    use std::path::{Path, PathBuf};

    #[test]
    fn nothing_inside_an_archive_is_offered_for_changing() {
        let mut tab = TabData::from_path(Path::new("/x"));
        assert!(writable(&tab), "a folder of this machine");
        tab.current_path = CurrentPath::One(PathBuf::from("archive:/x/pack.zip!/inner"));
        assert!(!writable(&tab), "inside an archive");
        tab.current_path = CurrentPath::Trash;
        assert!(writable(&tab), "the Trash has menus of its own");
    }
}
