//! Drives in the app, as the core has them: the sidebar section, the status
//! line and ejecting. The core watches the drives, ejects them (asking first
//! when operations still run on one) and moves tabs off a drive that goes.

use std::path::{Path, PathBuf};

use dirfleet_core::app::{Event, SidebarIcon, SidebarItem, SidebarSection};
use egui::{Context, Ui};

use super::{
    App,
    commands::{ActionToPerform, ModalWindow},
    file_ops::escape_pressed,
    ui::{self, Palette},
};
use crate::{drives::DriveKind, locations::Locations};

/// The core's drives in the window's sidebar; servers, which stand among
/// them there, are drawn by `servers_sidebar`.
fn drive_items(view: &dirfleet_core::app::ViewModel, window: u32) -> Vec<SidebarItem> {
    view.window(window)
        .into_iter()
        .flat_map(|window| window.sidebar.iter())
        .filter(|section| section.section == SidebarSection::Drives)
        .flat_map(|section| section.items.iter())
        .filter(|item| {
            matches!(item.icon, SidebarIcon::Drive(_))
                && dirfleet_core::Location::parse(&item.path)
                    .as_local()
                    .is_some()
        })
        .cloned()
        .collect()
}

/// Asks the core to eject the drive at `mount`.
fn eject(ctx: &egui::Context, mount: &str) {
    ActionToPerform::CoreEvent(Box::new(Event::EjectDrive {
        mount: mount.to_owned(),
    }))
    .schedule(ctx);
}

impl App {
    fn drives(&self) -> Vec<SidebarItem> {
        drive_items(self.tabs.core_view(), self.tabs.current_window().number())
    }

    /// Whether the sidebar has drives to show.
    pub(crate) fn has_drives(&self) -> bool {
        !self.drives().is_empty()
    }

    /// Tells the tabs which removable drives to offer as transfer targets.
    pub(crate) fn sync_drive_targets(&mut self) {
        self.tabs.removable_drives = self
            .drives()
            .into_iter()
            .filter(|item| item.icon == SidebarIcon::Drive(DriveKind::Removable))
            .map(|item| PathBuf::from(item.path))
            .collect();
    }

    /// Opens the core's question before ejecting a drive that is busy.
    pub(crate) const fn follow_eject_confirm(&mut self) {
        let asking = self.tabs.core_view().eject_confirm.is_some();
        if asking && self.display_modal.is_none() {
            self.display_modal = Some(ModalWindow::ConfirmEject);
        }
    }

    /// Free space of the drive the active tab's folder is on, and an eject
    /// button when it can be ejected, for the status bar.
    pub(crate) fn drive_status(&mut self, ui: &mut Ui) {
        let Some(status) = self
            .tabs
            .get_current_index()
            .and_then(|id| self.tabs.shown_in_core(id))
            .and_then(|tab| tab.drive_status.clone())
        else {
            return;
        };
        if status.free.is_empty() && status.eject.is_none() {
            return;
        }
        ui.separator();
        if !status.free.is_empty() {
            ui.weak(&status.free).on_hover_text(&status.detail);
        }
        if let Some(label) = &status.eject
            && ui::icon_button(ui, lucide_icons::Icon::Eject, label, false).clicked()
        {
            eject(ui.ctx(), &status.mount);
        }
    }

    /// The Drives sidebar section: one row per drive with its capacity, and
    /// an eject button on drives that can be ejected.
    pub(crate) fn drives_sidebar(&self, ui: &mut Ui, active: Option<&Path>, favorites: &Locations) {
        for drive in self.drives() {
            let mount = Path::new(&drive.path);
            let selected = active == Some(mount);
            let kind = match drive.icon {
                SidebarIcon::Drive(kind) => kind,
                _ => DriveKind::Fixed,
            };
            let response = ui::nav_row(
                ui,
                drive_icon(kind),
                &drive.title,
                selected,
                egui::Sense::click(),
            );
            let row = response.rect;
            let eject_rect = drive.eject.as_ref().map(|_| {
                egui::Rect::from_center_size(
                    egui::pos2(row.right() - 14.0, row.center().y),
                    egui::Vec2::splat(22.0),
                )
            });
            if let Some(used) = drive.used_permille {
                let right = eject_rect.map_or_else(|| row.right() - 8.0, |r| r.left() - 4.0);
                capacity_bar(ui, row, right, f32::from(used) / 1000.0);
            }
            let eject_clicked =
                eject_rect
                    .zip(drive.eject.as_deref())
                    .is_some_and(|(rect, label)| {
                        eject_button(ui, rect, &drive.path, label, response.hovered() || selected)
                    });
            if eject_clicked {
                eject(ui.ctx(), &drive.path);
            }
            let response = response.on_hover_text(&drive.detail);
            let new_tab = response.middle_clicked()
                || (response.clicked() && ui.input(|i| i.modifiers.command));
            if !eject_clicked
                && (response.clicked() || new_tab)
                && let Some(action) = ActionToPerform::path_from_str(&drive.path, new_tab)
            {
                action.schedule(ui.ctx());
            }
            super::file_ops::folder_drop_target(ui, &response, mount);
            response.context_menu(|ui| {
                super::menus::folder_actions(ui, mount, favorites, true);
                if let Some(label) = &drive.eject {
                    ui.separator();
                    if ui.button(label).clicked() {
                        eject(ui.ctx(), &drive.path);
                        ui.close();
                    }
                }
            });
        }
    }

    /// Draws `ModalWindow::ConfirmEject`: the core asks before ejecting a
    /// drive file operations still run on.
    pub(crate) fn confirm_eject_ui(&mut self, ctx: &Context) {
        let Some(confirm) = self.tabs.core_view().eject_confirm.clone() else {
            self.display_modal = None;
            return;
        };
        let mut answer = None;
        let modal = egui::Modal::new(egui::Id::unique(ModalWindow::ConfirmEject))
            .frame(super::ui::dialog_frame(ctx))
            .show(ctx, |ui| {
                ui.set_width((ctx.content_rect().width() - 64.0).clamp(280.0, 440.0));
                ui.heading(&confirm.title);
                ui.label(&confirm.message);
                match super::ui::dialog_buttons(
                    ui,
                    true,
                    &[
                        super::ui::DialogButton::primary(&confirm.button),
                        super::ui::DialogButton::plain("Cancel"),
                    ],
                ) {
                    Some(0) => answer = Some(Event::ConfirmEject),
                    Some(_) => answer = Some(Event::CancelEject),
                    None => {}
                }
            });
        if answer.is_none() && (modal.should_close() || escape_pressed(ctx)) {
            answer = Some(Event::CancelEject);
        }
        if let Some(event) = answer {
            self.tabs.send_to_core(event);
            self.display_modal = None;
        }
    }
}

/// A thin bar along the bottom of a drive row showing how full it is.
fn capacity_bar(ui: &Ui, row: egui::Rect, right: f32, used: f32) {
    let track = egui::Rect::from_min_max(
        egui::pos2(row.left() + 32.0, row.bottom() - 4.0),
        egui::pos2(right, row.bottom() - 2.0),
    );
    let palette = Palette::of(ui);
    ui.painter().rect_filled(track, 1, palette.border);
    let mut fill = track;
    fill.set_width(track.width() * used);
    let color = if used > 0.9 {
        egui::Color32::from_rgb(232, 72, 85)
    } else {
        palette.accent
    };
    ui.painter().rect_filled(fill, 1, color);
}

/// The eject button at the end of a drive row, shown while the row is
/// hovered or selected. Returns whether it was clicked.
fn eject_button(ui: &Ui, rect: egui::Rect, mount: &str, label: &str, show: bool) -> bool {
    let button = ui
        .interact(
            rect,
            ui.scope_id().with(("eject", mount)),
            egui::Sense::click(),
        )
        .on_hover_text(label);
    if show || button.hovered() {
        if button.hovered() {
            ui.painter()
                .rect_filled(rect, ui::control_radius(ui), ui::navigation_fill(ui, false));
        }
        ui.painter().text(
            rect.center(),
            egui::Align2::CENTER_CENTER,
            char::from(lucide_icons::Icon::Eject),
            egui::FontId::new(13.0, egui::FontFamily::Name("lucide".into())),
            Palette::of(ui).text_weak,
        );
    }
    button.clicked()
}

/// The sidebar icon of a drive kind.
const fn drive_icon(kind: DriveKind) -> lucide_icons::Icon {
    match kind {
        DriveKind::Fixed => lucide_icons::Icon::HardDrive,
        DriveKind::Removable => lucide_icons::Icon::Usb,
        DriveKind::Network => lucide_icons::Icon::Server,
        DriveKind::Optical => lucide_icons::Icon::Disc,
        DriveKind::Virtual => lucide_icons::Icon::MemoryStick,
    }
}
