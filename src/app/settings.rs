use std::path::Path;

use egui::{Modal, Response, RichText, Ui, Vec2, vec2};
use lucide_icons::Icon;

use crate::{
    app::{DisplayType, Sort, assets::IconSize, directory_view_settings::DirectoryViewSettings},
    fileops::trash_bin,
};

use super::{
    commands::ActionToPerform,
    ui::{self, Appearance},
};

/// The pages of the settings dialog.
#[derive(Clone, Copy, Default, PartialEq, Eq)]
enum SettingsCategory {
    #[default]
    General,
    Appearance,
    Files,
    Previews,
    Keyboard,
    Plugins,
}

impl SettingsCategory {
    const ALL: [Self; 6] = [
        Self::General,
        Self::Appearance,
        Self::Files,
        Self::Previews,
        Self::Keyboard,
        Self::Plugins,
    ];

    const fn label(self) -> &'static str {
        match self {
            Self::General => "General",
            Self::Appearance => "Appearance",
            Self::Files => "Files & folders",
            Self::Previews => "Previews",
            Self::Keyboard => "Keyboard",
            Self::Plugins => "Plugins",
        }
    }

    const fn icon(self) -> Icon {
        match self {
            Self::General => Icon::Settings,
            Self::Appearance => Icon::Palette,
            Self::Files => Icon::Folder,
            Self::Previews => Icon::Image,
            Self::Keyboard => Icon::Keyboard,
            Self::Plugins => Icon::Puzzle,
        }
    }
}

/// The groups of rows in the sidebar, which can be collapsed and reordered;
/// the core keeps their order and which are collapsed.
pub use dirfleet_core::app::SidebarSection;

/// The sections egui draws in order; it draws the tags after them.
pub const SIDEBAR_SECTIONS: [SidebarSection; 5] = [
    SidebarSection::Favorites,
    SidebarSection::SavedSearches,
    SidebarSection::Recent,
    SidebarSection::Locations,
    SidebarSection::Drives,
];

/// A section's header in egui's sidebar.
pub const fn section_label(section: SidebarSection) -> &'static str {
    match section {
        SidebarSection::Favorites => "Favorites",
        SidebarSection::SavedSearches => "Saved searches",
        SidebarSection::Recent => "Recent",
        SidebarSection::Locations => "Locations",
        SidebarSection::Drives => "Drives",
        SidebarSection::Tags => "Tags",
    }
}

/// Width of the category list on the left of the dialog.
const NAV_WIDTH: f32 = 184.0;
/// Below this dialog width the category list becomes a row of tabs.
const NARROW_WIDTH: f32 = 640.0;
/// How long "Restore defaults" waits for the confirming second click.
const RESTORE_CONFIRM_SECONDS: f64 = 3.0;
/// Width of drop-downs in setting rows, so their edges line up.
const CHOICE_WIDTH: f32 = 160.0;

/// The settings dialog's state. What it changes is the core's to keep: the
/// settings, the side panels, whether the inspector shows, and the plugins.
#[derive(Default)]
pub struct ApplicationSettings {
    /// The core's settings, as the dialog changes them.
    pub core: dirfleet_core::app::Settings,
    /// The side panels, as the core keeps them.
    pub panels: dirfleet_core::app::PanelLayout,
    pub inspector_visible: bool,
    /// What Settings ▸ Plugins asked the core for this frame.
    plugin_events: Vec<dirfleet_core::app::Event>,
    /// The page shown when the dialog opens: the last one used.
    category: SettingsCategory,
    /// The core's commands and keyboard settings, while the dialog is open.
    pub keyboard: crate::app::keyboard_ui::KeyboardCore,
    /// The core's view of folders without their own, while the dialog is open.
    pub folder_defaults: dirfleet_core::app::FolderView,
    /// The command whose shortcut the Keyboard page is changing.
    shortcut_choice: Option<dirfleet_core::app::CommandId>,
    /// "Restore defaults" was clicked once on this page at this time and
    /// waits for the confirming click.
    restore_armed: Option<(SettingsCategory, f64)>,
    /// "Clear open history" was clicked once at this time and waits for the
    /// confirming click.
    clear_history_armed: Option<f64>,
}

/// What the core keeps of the dialog's: the settings, the side panels and
/// whether the inspector shows.
pub type KeptSettings = (
    dirfleet_core::app::Settings,
    dirfleet_core::app::PanelLayout,
    bool,
);

/// The dialog's size: fixed while it is open, so switching pages never
/// moves or resizes it.
fn dialog_size(ctx: &egui::Context) -> Vec2 {
    let screen = ctx.content_rect().size();
    vec2(
        (screen.x - 48.0).clamp(560.0, 760.0).min(screen.x - 16.0),
        (screen.y - 96.0).clamp(360.0, 560.0).min(screen.y - 16.0),
    )
}

/// A drop-down of `all` values shown by `label`. Returns whether it changed.
fn choice<T: Copy + PartialEq>(
    ui: &mut Ui,
    id: &str,
    value: &mut T,
    all: &[T],
    label: fn(T) -> &'static str,
) -> bool {
    let before = *value;
    egui::ComboBox::from_id_salt(id)
        .width(CHOICE_WIDTH)
        .selected_text(label(*value))
        .show_ui(ui, |ui| {
            for &option in all {
                ui.selectable_value(value, option, label(option));
            }
        });
    *value != before
}

/// Has the core keep `view` for folders without their own, and open tabs
/// pick it up.
fn set_folder_defaults(ctx: &egui::Context, view: dirfleet_core::app::FolderView) {
    ActionToPerform::CoreEvent(Box::new(dirfleet_core::app::Event::SetFolderDefaults {
        view,
    }))
    .schedule(ctx);
    ActionToPerform::ViewSettingsChanged(crate::app::DataSource::Settings).schedule(ctx);
}

impl ApplicationSettings {
    #[allow(clippy::unused_self)]
    /// Displays the settings dialog: a header, the pages on the left and
    /// the open page on the right, at a fixed size.
    pub(crate) fn display(
        &mut self,
        ctx: &egui::Context,
        plugins: &dirfleet_core::app::PluginsView,
    ) -> Vec<dirfleet_core::app::Event> {
        let size = dialog_size(ctx);
        let narrow = size.x < NARROW_WIDTH;
        let palette = egui_mev_theme::Theme::of(ctx).palette(ctx.global_style().visuals.dark_mode);
        let frame = egui::Frame::popup(&ctx.global_style())
            .fill(palette.sidebar_bg)
            .inner_margin(0);
        let modal = Modal::new(egui::Id::unique("Settings"))
            .frame(frame)
            .show(ctx, |ui| {
                ui.set_min_size(size);
                ui.set_max_size(size);
                self.header(ui);
                if narrow {
                    self.tabs(ui);
                }
                let body = ui.available_rect_before_wrap();
                let page = if narrow {
                    body
                } else {
                    let nav = egui::Rect::from_min_max(
                        body.min,
                        egui::pos2(body.left() + NAV_WIDTH, body.bottom()),
                    );
                    let mut nav_ui = ui.new_child(
                        egui::UiBuilder::new()
                            .max_rect(nav.shrink2(vec2(8.0, 4.0)))
                            .layout(egui::Layout::top_down(egui::Align::Min)),
                    );
                    self.nav(&mut nav_ui);
                    egui::Rect::from_min_max(egui::pos2(nav.right(), body.top()), body.max)
                };
                let radius = ui::card_radius(ui);
                ui.painter().rect_filled(
                    page,
                    egui::CornerRadius {
                        nw: if narrow { 0 } else { radius },
                        ne: 0,
                        sw: if narrow { radius } else { 0 },
                        se: radius,
                    },
                    palette.panel_bg,
                );
                let mut page_ui = ui.new_child(
                    egui::UiBuilder::new()
                        .max_rect(page)
                        .layout(egui::Layout::top_down(egui::Align::Min)),
                );
                self.page(&mut page_ui, plugins);
                ui.allocate_rect(body, egui::Sense::hover());
            });
        self.appearance().apply(ctx);
        if modal.should_close() {
            ActionToPerform::CloseActiveModalWindow.schedule(ctx);
        }
        std::mem::take(&mut self.plugin_events)
    }

    /// "Settings" and the close button.
    #[allow(clippy::unused_self)]
    fn header(&self, ui: &mut Ui) {
        ui.allocate_ui_with_layout(
            vec2(ui.available_width(), 52.0),
            egui::Layout::left_to_right(egui::Align::Center),
            |ui| {
                ui.add_space(20.0);
                ui.label(RichText::new("Settings").size(20.0).strong());
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    ui.add_space(10.0);
                    if ui::icon_button(ui, Icon::X, "Close (Esc)", false).clicked() {
                        ActionToPerform::CloseActiveModalWindow.schedule(ui.ctx());
                    }
                });
            },
        );
    }

    /// The list of pages. ↑ and ↓ move between them.
    fn nav(&mut self, ui: &mut Ui) {
        let mut rows = Vec::with_capacity(SettingsCategory::ALL.len());
        for category in SettingsCategory::ALL {
            let row = ui::nav_row(
                ui,
                category.icon(),
                category.label(),
                self.category == category,
                egui::Sense::click(),
            );
            if row.clicked() {
                self.category = category;
            }
            rows.push(row);
        }
        let focused = rows.iter().position(Response::has_focus);
        if let Some(index) = focused {
            let step = ui.input_mut(|i| {
                if i.consume_key(egui::Modifiers::NONE, egui::Key::ArrowDown) {
                    Some(index + 1)
                } else if i.consume_key(egui::Modifiers::NONE, egui::Key::ArrowUp) {
                    index.checked_sub(1)
                } else {
                    None
                }
            });
            if let Some(next) = step.filter(|&next| next < rows.len()) {
                self.category = SettingsCategory::ALL[next];
                rows[next].request_focus();
            }
        }
    }

    /// The pages as tabs, for narrow windows.
    fn tabs(&mut self, ui: &mut Ui) {
        ui.horizontal(|ui| {
            ui.add_space(16.0);
            let choices: Vec<(&str, bool, &str)> = SettingsCategory::ALL
                .iter()
                .map(|category| (category.label(), true, ""))
                .collect();
            let selected = SettingsCategory::ALL
                .iter()
                .position(|category| *category == self.category)
                .unwrap_or_default();
            if let Some(index) = ui::segmented_text(ui, &choices, selected) {
                self.category = SettingsCategory::ALL[index];
            }
        });
        ui.add_space(8.0);
    }

    /// The open page: its title and settings, scrolling as one.
    fn page(&mut self, ui: &mut Ui, plugins: &dirfleet_core::app::PluginsView) {
        egui::ScrollArea::vertical()
            .id_salt("settings_page")
            .auto_shrink([false; 2])
            .show(ui, |ui| {
                egui::Frame::new()
                    .inner_margin(egui::Margin {
                        left: 24,
                        right: 24,
                        top: 18,
                        bottom: 20,
                    })
                    .show(ui, |ui| {
                        ui.set_width(ui.available_width());
                        ui.label(RichText::new(self.category.label()).size(18.0).strong());
                        match self.category {
                            SettingsCategory::General => self.general_page(ui),
                            SettingsCategory::Appearance => self.appearance_page(ui),
                            SettingsCategory::Files => self.files_page(ui),
                            SettingsCategory::Previews => self.previews_page(ui),
                            SettingsCategory::Keyboard => {
                                crate::app::keyboard_ui::keyboard_page(
                                    ui,
                                    &self.keyboard,
                                    &mut self.shortcut_choice,
                                );
                            }
                            SettingsCategory::Plugins => {
                                crate::app::plugins_ui::settings_ui(
                                    ui,
                                    plugins,
                                    &mut self.plugin_events,
                                );
                            }
                        }
                        if !matches!(
                            self.category,
                            SettingsCategory::Keyboard | SettingsCategory::Plugins
                        ) {
                            self.restore_button(ui);
                        }
                    });
            });
    }

    fn general_page(&mut self, ui: &mut Ui) {
        let found = cfg!(target_os = "macos") || Path::new(&self.core.terminal).is_file();
        ui::settings_group(ui, "Apps", |group| {
            group.row(
                "Terminal",
                Some(if found {
                    "Opened by \u{201c}Open in terminal\u{201d}"
                } else {
                    "Program not found: check the path"
                }),
                |ui| {
                    #[cfg(any(windows, target_os = "macos"))]
                    if ui.button("Browse…").clicked() {
                        let start = Path::new(&self.core.terminal).parent();
                        if let Some(program) =
                            crate::shell::pick_program(start.filter(|p| p.is_dir()))
                        {
                            self.core.terminal = program.display().to_string();
                        }
                    }
                    ui.add(ui::text_field(ui, &mut self.core.terminal).desired_width(240.0));
                },
            );
        });
        #[cfg(target_os = "macos")]
        ui::settings_group(ui, "Privacy", |group| {
            group.row(
                "Full Disk Access",
                Some(if crate::shell::has_full_disk_access() {
                    "On: every folder opens without asking"
                } else {
                    "Off: macOS asks before DirFleet opens Desktop, Documents, Downloads and drives"
                }),
                |ui| {
                    if ui.button("Open System Settings").clicked() {
                        crate::shell::open_full_disk_access_settings();
                    }
                },
            );
            group.row(
                "Suggest at launch",
                Some("Show a banner while Full Disk Access is off"),
                |ui| {
                    ui::toggle_switch(ui, &mut self.core.ask_full_disk_access, "Suggest at launch");
                },
            );
        });
        ui::settings_group(ui, "About", |group| {
            group.row(
                "DirFleet",
                Some(concat!("Version ", env!("CARGO_PKG_VERSION"))),
                |ui| {
                    ui::icon_button(ui, Icon::Info, crate::consts::GIT_HASH_INFO, false);
                    ui.hyperlink_to("Project website", crate::consts::HOMEPAGE);
                },
            );
        });
    }

    fn appearance_page(&mut self, ui: &mut Ui) {
        ui::settings_group(ui, "Theme", |group| {
            group.row(
                "App theme",
                Some("Light, dark, or the same as the system"),
                |ui| {
                    let mut appearance = self.appearance();
                    if choice(
                        ui,
                        "appearance",
                        &mut appearance,
                        &Appearance::ALL,
                        Appearance::label,
                    ) {
                        self.set_appearance(appearance);
                    }
                },
            );
        });
        ui::settings_group(ui, "Layout", |group| {
            let trash = format!("{} in the sidebar", trash_bin::LABEL);
            for (title, description, value) in [
                (
                    "Sidebar",
                    "Favorites, drives and recent folders",
                    &mut self.panels.sidebar_shown,
                ),
                (
                    "File inspector",
                    "Details and a preview of the selected item",
                    &mut self.inspector_visible,
                ),
                (
                    "Recent folders in the sidebar",
                    "The folders you opened last",
                    &mut self.core.show_recent,
                ),
                (
                    trash.as_str(),
                    "Deleted items, ready to restore",
                    &mut self.core.show_trash,
                ),
                (
                    "Drive capacity",
                    "A bar under each drive showing how full it is",
                    &mut self.core.show_drive_capacity,
                ),
                (
                    "Drive notifications",
                    "Say when a USB drive or card is connected or removed",
                    &mut self.core.notify_drive_changes,
                ),
            ] {
                group.row(title, Some(description), |ui| {
                    ui::toggle_switch(ui, value, title);
                });
            }
            group.note("Side panels collapse automatically in smaller windows.");
        });
    }

    /// "New folders open with": the core's view of folders without their own.
    fn folder_defaults_group(&mut self, ui: &mut Ui) {
        let before = self.folder_defaults;
        let mut view = DirectoryViewSettings::from(before);
        let mut hidden = before.show_hidden;
        ui::settings_group(ui, "New folders open with", |group| {
            group.row(
                "View",
                Some("Until you choose a view for the folder"),
                |ui| {
                    let grid = usize::from(view.display_type == DisplayType::Icons);
                    let choices = [("List", true, ""), ("Grid", true, "")];
                    if let Some(index) = ui::segmented_text(ui, &choices, grid) {
                        view.display_type = if index == 0 {
                            DisplayType::List
                        } else {
                            DisplayType::Icons
                        };
                    }
                },
            );
            group.row("Sort by", None, |ui| {
                choice(
                    ui,
                    "default_sort",
                    &mut view.sorting,
                    &Sort::ALL,
                    Sort::label,
                );
            });
            group.row("Reverse order", None, |ui| {
                ui.add_enabled_ui(view.sorting != Sort::Random, |ui| {
                    ui::toggle_switch(ui, &mut view.invert_sort, "Reverse order");
                });
            });
            group.row(
                "Hidden items",
                Some("Show files and folders marked as hidden"),
                |ui| {
                    ui::toggle_switch(ui, &mut hidden, "Hidden items");
                },
            );
        });
        let after = dirfleet_core::app::FolderView {
            show_hidden: hidden,
            ..view.applied_to(before)
        };
        if after != before {
            self.folder_defaults = after;
            set_folder_defaults(ui.ctx(), after);
        }
    }

    fn files_page(&mut self, ui: &mut Ui) {
        self.folder_defaults_group(ui);
        ui::settings_group(ui, "Confirmations", |group| {
            let title = format!("Ask before moving items to the {}", trash_bin::LABEL);
            group.row(
                &title,
                Some("Shift+Delete always asks, because it can't be undone."),
                |ui| {
                    ui::toggle_switch(ui, &mut self.core.confirm_trash, &title);
                },
            );
            let title = "Ask before moving or copying dragged items";
            group.row(
                title,
                Some("So an item let go over the wrong folder stays where it was."),
                |ui| {
                    ui::toggle_switch(ui, &mut self.core.confirm_drop, title);
                },
            );
        });
        let now = ui.input(|i| i.time);
        let armed = self
            .clear_history_armed
            .is_some_and(|at| now - at < RESTORE_CONFIRM_SECONDS);
        ui::settings_group(ui, "Open history", |group| {
            let title = "Remember opened files";
            group.row(
                title,
                Some("Files opened here sort by \"Date opened\" and \"Times opened\""),
                |ui| {
                    ui::toggle_switch(ui, &mut self.core.track_open_history, title);
                },
            );
            group.row("Forget every opened file", None, |ui| {
                let label = if armed {
                    "Click again to clear"
                } else {
                    "Clear open history"
                };
                if ui.button(label).clicked() {
                    if armed {
                        crate::app::commands::ActionToPerform::CoreEvent(Box::new(
                            dirfleet_core::app::Event::ClearOpenHistory,
                        ))
                        .schedule(ui.ctx());
                        self.clear_history_armed = None;
                        crate::app::commands::show_toast(
                            ui.ctx(),
                            dirfleet_core::app::ToastKind::Info,
                            "Open history cleared".to_owned(),
                        );
                    } else {
                        self.clear_history_armed = Some(now);
                    }
                }
            });
        });
        if armed {
            ui.ctx()
                .request_repaint_after(std::time::Duration::from_millis(250));
        }
        self.file_operations_group(ui);
    }

    /// How the core's queue runs file operations, and whether copies are checked.
    fn file_operations_group(&mut self, ui: &mut Ui) {
        ui::settings_group(ui, "File operations", |group| {
            group.row(
                "Copies and moves",
                Some("Which run together; the others wait their turn"),
                |ui| {
                    choice(
                        ui,
                        "queue_mode",
                        &mut self.core.queue_mode,
                        &dirfleet_core::app::QueueMode::ALL,
                        dirfleet_core::app::QueueMode::label,
                    );
                },
            );
            let title = "Check copied files";
            group.row(
                title,
                Some("Read each copy back and compare it with its original"),
                |ui| {
                    ui::toggle_switch(ui, &mut self.core.verify_copies, title);
                },
            );
        });
        ui::settings_group(ui, "Archives and folders", |group| {
            let title = "Open archives as folders";
            group.row(title, Some("Zip, 7z, rar, tar and the like"), |ui| {
                ui::toggle_switch(ui, &mut self.core.browse_archives, title);
            });
            let title = "Show folder sizes";
            group.row(
                title,
                Some("Adds up the folders in view: every one is read to its last file"),
                |ui| {
                    ui::toggle_switch(ui, &mut self.core.folder_sizes, title);
                },
            );
        });
    }

    fn previews_page(&mut self, ui: &mut Ui) {
        ui::settings_group(ui, "Thumbnails", |group| {
            group.row(
                "Icon size",
                Some("Size of icons and thumbnails in the grid"),
                |ui| {
                    choice(
                        ui,
                        "icon_size",
                        &mut self.core.icon_size,
                        &IconSize::ALL,
                        IconSize::label,
                    );
                },
            );
            group.row(
                "Animate selected videos and GIFs",
                Some("Quick Look and the inspector always animate."),
                |ui| {
                    ui::toggle_switch(
                        ui,
                        &mut self.core.animate_selected_previews,
                        "Animate selected videos and GIFs",
                    );
                },
            );
            group.row(
                "Chosen video thumbnails",
                Some("Frames picked with \"Select thumbnail…\""),
                |ui| {
                    if ui.button("Reset all").clicked() {
                        ActionToPerform::CoreEvent(Box::new(
                            dirfleet_core::app::Event::ResetAllThumbnails,
                        ))
                        .schedule(ui.ctx());
                        crate::app::commands::show_toast(
                            ui.ctx(),
                            dirfleet_core::app::ToastKind::Info,
                            "Video thumbnails reset".to_owned(),
                        );
                    }
                },
            );
        });
    }

    /// "Restore defaults" for the open page. The first click asks for a
    /// second one, since settings have no undo.
    fn restore_button(&mut self, ui: &mut Ui) {
        let now = ui.input(|i| i.time);
        let armed = self.restore_armed.is_some_and(|(category, at)| {
            category == self.category && now - at < RESTORE_CONFIRM_SECONDS
        });
        ui.add_space(16.0);
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Min), |ui| {
            let label = if armed {
                "Click again to restore"
            } else {
                "Restore defaults"
            };
            let button = egui::Button::new((ui::glyph(Icon::RotateCcw).size(13.0), label));
            let response = ui.add(button);
            response.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, true, label));
            if response
                .on_hover_text("Reset the settings on this page")
                .clicked()
            {
                if armed {
                    self.restore_page(ui.ctx());
                    self.restore_armed = None;
                } else {
                    self.restore_armed = Some((self.category, now));
                }
            }
        });
        if armed {
            ui.ctx()
                .request_repaint_after(std::time::Duration::from_millis(250));
        }
    }

    /// Puts the open page's settings back to their defaults.
    fn restore_page(&mut self, ctx: &egui::Context) {
        let defaults = dirfleet_core::app::Settings::default();
        let core = &mut self.core;
        match self.category {
            SettingsCategory::General => {
                core.terminal = defaults.terminal;
                core.ask_full_disk_access = defaults.ask_full_disk_access;
            }
            SettingsCategory::Appearance => {
                core.appearance = defaults.appearance;
                self.panels.sidebar_shown =
                    dirfleet_core::app::PanelLayout::default().sidebar_shown;
                self.inspector_visible = false;
                core.show_recent = defaults.show_recent;
                core.show_trash = defaults.show_trash;
                core.show_drive_capacity = defaults.show_drive_capacity;
                core.notify_drive_changes = defaults.notify_drive_changes;
                ActionToPerform::CoreEvent(Box::new(
                    dirfleet_core::app::Event::ResetSidebarSections,
                ))
                .schedule(ctx);
            }
            SettingsCategory::Files => {
                core.confirm_trash = defaults.confirm_trash;
                core.confirm_drop = defaults.confirm_drop;
                core.track_open_history = defaults.track_open_history;
                core.queue_mode = defaults.queue_mode;
                core.verify_copies = defaults.verify_copies;
                core.browse_archives = defaults.browse_archives;
                core.folder_sizes = defaults.folder_sizes;
                self.folder_defaults = dirfleet_core::app::FolderView::default();
                set_folder_defaults(ctx, self.folder_defaults);
            }
            SettingsCategory::Previews => {
                core.icon_size = defaults.icon_size;
                core.animate_selected_previews = defaults.animate_selected_previews;
            }
            SettingsCategory::Keyboard | SettingsCategory::Plugins => return,
        }
        crate::app::commands::show_toast(
            ctx,
            dirfleet_core::app::ToastKind::Info,
            format!("{} settings restored", self.category.label()),
        );
    }

    /// The app's theme, as the core keeps it.
    pub const fn appearance(&self) -> Appearance {
        match self.core.appearance {
            dirfleet_core::app::Appearance::System => Appearance::System,
            dirfleet_core::app::Appearance::Light => Appearance::Light,
            dirfleet_core::app::Appearance::Dark => Appearance::Dark,
        }
    }

    pub const fn set_appearance(&mut self, appearance: Appearance) {
        self.core.appearance = match appearance {
            Appearance::System => dirfleet_core::app::Appearance::System,
            Appearance::Light => dirfleet_core::app::Appearance::Light,
            Appearance::Dark => dirfleet_core::app::Appearance::Dark,
        };
    }

    /// What the core keeps of these.
    pub fn kept(&self) -> KeptSettings {
        (self.core.clone(), self.panels, self.inspector_visible)
    }

    /// Takes what the core keeps; the dialog's own state stays.
    pub fn take_kept(&mut self, (core, panels, inspector): KeptSettings) {
        self.core = core;
        self.panels = panels;
        self.inspector_visible = inspector;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_theme_is_the_core_s() {
        let mut settings = ApplicationSettings::default();
        assert_eq!(settings.appearance(), Appearance::System);
        settings.set_appearance(Appearance::Light);
        assert_eq!(
            settings.core.appearance,
            dirfleet_core::app::Appearance::Light
        );
        assert_eq!(settings.appearance(), Appearance::Light);
    }
}
