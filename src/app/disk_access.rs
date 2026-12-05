//! The Full Disk Access suggestion: a banner under the toolbar while the
//! built app can't read every folder. With the grant, macOS stops asking
//! for Desktop, Documents, Downloads, iCloud Drive and external drives one
//! by one.
//!
//! The core decides when it shows ([`AccessView::prompt`]), watches for the
//! grant and restarts the app; egui draws it and sends what was clicked.
//!
//! [`AccessView::prompt`]: dirfleet_core::app::AccessView

use super::App;
use dirfleet_core::app::{DiskAccessPrompt, Event};

impl App {
    pub(crate) fn disk_access_banner(&mut self, root: &mut egui::Ui) {
        let prompt = self.tabs.core_view().access.prompt;
        if prompt == DiskAccessPrompt::Hidden {
            return;
        }
        let ctx = root.ctx().clone();
        let palette = egui_mev_theme::Theme::of(&ctx).palette(ctx.global_style().visuals.dark_mode);
        let mut clicked = None;
        egui::Panel::top("disk_access")
            .resizable(false)
            .frame(
                egui::Frame::new()
                    .fill(palette.toolbar_bg)
                    .inner_margin(egui::Margin::symmetric(12, 6)),
            )
            .show(root, |ui| {
                ui.horizontal_wrapped(|ui| {
                    ui.label(match prompt {
                        DiskAccessPrompt::Restart => {
                            "Full Disk Access is on. Restart DirFleet to use it."
                        }
                        DiskAccessPrompt::Waiting => {
                            "Turn on DirFleet under Full Disk Access in System Settings."
                        }
                        _ => {
                            "Give DirFleet Full Disk Access to browse every folder \
                             without being asked for permission."
                        }
                    });
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        clicked = disk_access_buttons(ui, prompt);
                    });
                });
            });
        if let Some(event) = clicked {
            self.tabs.send_to_core(event);
        }
    }
}

/// The banner's buttons; the event of the one clicked.
fn disk_access_buttons(ui: &mut egui::Ui, prompt: DiskAccessPrompt) -> Option<Event> {
    let mut clicked = None;
    if prompt == DiskAccessPrompt::Restart {
        if ui.button("Restart DirFleet").clicked() {
            clicked = Some(Event::RestartApp);
        }
        if ui.button("Later").clicked() {
            clicked = Some(Event::DismissDiskAccess { forever: false });
        }
        return clicked;
    }
    if ui.button("Don't ask again").clicked() {
        clicked = Some(Event::DismissDiskAccess { forever: true });
    }
    if ui.button("Not now").clicked() {
        clicked = Some(Event::DismissDiskAccess { forever: false });
    }
    if ui.button("Open System Settings").clicked() {
        clicked = Some(Event::OpenDiskAccessSettings);
    }
    clicked
}
