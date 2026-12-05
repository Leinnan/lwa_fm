//! The Recycle Bin / Trash as a tab location (the core lists it): opening
//! it, the sidebar row, and the actions that make sense on its rows
//! (restore, delete permanently, empty).

use super::{
    App,
    commands::{ActionToPerform, ModalWindow, TabAction, TabTarget},
    dock::CurrentPath,
    file_ops::{PendingDelete, Removal},
};
use crate::fileops::{trash_bin, trash_bin::TrashKey};
use egui::{Context, Ui};

impl App {
    /// Shows the Recycle Bin in the active tab, or in a new one.
    pub(crate) fn open_trash(&mut self, ctx: &Context, new_tab: bool) {
        let tab_id = if new_tab {
            let start = self
                .tabs
                .get_current_path()
                .or_else(|| directories::UserDirs::new().map(|d| d.home_dir().to_path_buf()))
                .unwrap_or_default();
            self.tabs.open_in_new_tab(&start)
        } else {
            self.tabs.get_current_index()
        };
        let Some(tab_id) = tab_id else {
            return;
        };
        if new_tab {
            // The new tab opens its start folder first; the Trash follows it.
            TabAction::ChangePaths(CurrentPath::Trash).schedule_tab(ctx, tab_id);
        } else {
            self.handle_action(
                ctx,
                ActionToPerform::TabAction(
                    TabTarget::TabWithId(tab_id),
                    TabAction::ChangePaths(CurrentPath::Trash),
                ),
            );
        }
    }

    /// Whether the active tab shows the Recycle Bin.
    pub(crate) fn in_trash_view(&mut self) -> bool {
        self.tabs
            .get_current_tab()
            .is_some_and(|tab| tab.current_path.is_trash())
    }

    /// The selected Recycle Bin rows of the active tab.
    fn selected_trash_keys(&mut self) -> Vec<TrashKey> {
        let Some(tab) = self.tabs.get_current_tab() else {
            return Vec::new();
        };
        if !tab.current_path.is_trash() {
            return Vec::new();
        }
        tab.selection
            .rows()
            .filter_map(|row| {
                tab.entry_at(row)
                    .map(|entry| crate::fileops::trash_bin::key_of(&entry))
            })
            .collect()
    }

    /// Puts the selected Recycle Bin rows back where they were deleted
    /// from, where the system allows it: the core restores them.
    pub(crate) fn restore_trash_selection(&mut self, _ctx: &Context) {
        if let Some(tab) = self.tabs.get_current_index()
            && self.in_trash_view()
        {
            self.tabs
                .send_to_core(dirfleet_core::app::Event::RestoreSelection { tab: tab.number() });
        }
    }

    /// Asks before deleting the selected Recycle Bin rows for good.
    pub(crate) fn purge_trash_selection(&mut self) {
        let keys = self.selected_trash_keys();
        if keys.is_empty() {
            return;
        }
        self.pending_delete = PendingDelete {
            paths: keys.iter().map(|key| key.path.clone()).collect(),
            removal: Removal::Purge,
        };
        self.display_modal = Some(ModalWindow::ConfirmDelete);
    }

    /// Asks before emptying the Recycle Bin.
    pub(crate) fn confirm_empty_trash(&mut self) {
        self.pending_delete = PendingDelete {
            paths: Vec::new(),
            removal: Removal::EmptyTrash,
        };
        self.display_modal = Some(ModalWindow::ConfirmDelete);
    }

    /// The sidebar row that opens the Recycle Bin; items dropped on it are trashed.
    pub(crate) fn trash_sidebar_row(ui: &mut Ui, active: bool) {
        let response = super::ui::nav_row(
            ui,
            lucide_icons::Icon::Trash2,
            trash_bin::LABEL,
            active,
            egui::Sense::click(),
        );
        let new_tab =
            response.middle_clicked() || (response.clicked() && ui.input(|i| i.modifiers.command));
        if response.clicked() || new_tab {
            ActionToPerform::OpenTrash { new_tab }.schedule(ui.ctx());
        }
        if let Some(payload) = response.dnd_release_payload::<crate::app::file_ops::DraggedPaths>()
        {
            ActionToPerform::DropToTrash(payload.0.clone()).schedule(ui.ctx());
        }
        response.context_menu(|ui| {
            if ui.button("Open in new tab").clicked() {
                ActionToPerform::OpenTrash { new_tab: true }.schedule(ui.ctx());
            }
            if ui.button(format!("Empty {}…", trash_bin::LABEL)).clicked() {
                ActionToPerform::ConfirmEmptyTrash.schedule(ui.ctx());
            }
        });
    }
}
