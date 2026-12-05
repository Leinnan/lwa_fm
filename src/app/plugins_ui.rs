//! The core's plugins, drawn by egui: their actions in menus, the palette
//! and shortcuts, their forms and results dialogs, the bar under the files,
//! inspector sections, running jobs and Settings ▸ Plugins. The core runs
//! them (`dirfleet_effects`' host); egui only sends what was asked for.

use super::App;
use super::commands::{ActionToPerform, ModalWindow};
use super::ui::{self as app_ui, DialogButton, Palette};
use dirfleet_core::app::{
    BarSegmentView, Event, FormFieldKind, FormFieldView, FormPathMode, PluginActionView,
    PluginBarView, PluginFormView, PluginResultsView, PluginSectionView, PluginShortcutView,
    PluginView, PluginsView, ResultsRowView, ViewModel,
};
use egui::{Color32, RichText, Ui};
use lucide_icons::Icon;

/// A plugin action waiting for "Continue" before it runs in `tab`.
pub type PendingConfirm = (u32, PluginActionView);

impl App {
    /// The active tab, as the core numbers it.
    fn core_tab(&mut self) -> Option<u32> {
        self.tabs
            .get_current_index()
            .map(dirfleet_core::TabId::number)
    }

    /// Runs a plugin action in the active tab, after asking when the action
    /// says to.
    pub(crate) fn run_plugin_action(&mut self, action: PluginActionView) {
        let Some(tab) = self.core_tab() else {
            return;
        };
        if action.confirm.is_empty() {
            self.tabs.send_to_core(Event::RunPluginAction {
                tab,
                action: action.id,
            });
        } else {
            self.plugin_confirm = Some((tab, action));
        }
    }

    /// Runs the actions whose shortcuts were pressed. Not while a text field
    /// has focus.
    pub(crate) fn plugin_shortcuts(&mut self, ctx: &egui::Context) {
        let view = self.tabs.core_view();
        if view.plugin_shortcuts.is_empty() || ctx.text_edit_focused() {
            return;
        }
        let pressed: Vec<String> = view
            .plugin_shortcuts
            .iter()
            .filter_map(|binding| {
                let shortcut = keyboard_shortcut(binding)?;
                ctx.input_mut(|input| input.consume_shortcut(&shortcut))
                    .then(|| binding.action.clone())
            })
            .collect();
        for id in pressed {
            let action = self
                .tabs
                .get_current_index()
                .and_then(|id| self.tabs.shown_in_core(id))
                .and_then(|tab| {
                    tab.plugin_actions
                        .iter()
                        .chain(&tab.folder_plugin_actions)
                        .chain(&tab.palette_plugin_actions)
                        .find(|action| action.id == id)
                        .cloned()
                });
            let action = action.unwrap_or_else(|| PluginActionView {
                id,
                title: String::new(),
                plugin: String::new(),
                confirm: String::new(),
                shortcut: String::new(),
            });
            self.run_plugin_action(action);
        }
    }

    /// Opens the plugin dialog the core shows: its form over its results.
    pub(crate) const fn follow_plugin_dialogs(&mut self) {
        let view = self.tabs.core_view();
        let (form, results) = (view.plugin_form.is_some(), view.plugin_results.is_some());
        self.display_modal = match self.display_modal.take() {
            Some(ModalWindow::PluginResults) | None if form => Some(ModalWindow::PluginForm),
            Some(ModalWindow::PluginForm) if !form && results => Some(ModalWindow::PluginResults),
            None if results => Some(ModalWindow::PluginResults),
            other => other,
        };
    }

    /// The core's plugin form, as a dialog.
    pub(crate) fn plugin_form_ui(&mut self, ctx: &egui::Context) {
        let Some(form) = self.tabs.core_view().plugin_form.clone() else {
            ActionToPerform::CloseActiveModalWindow.schedule(ctx);
            return;
        };
        let mut events = Vec::new();
        let popup_open = egui::Popup::is_any_open(ctx);
        let modal = egui::Modal::new(egui::Id::unique("plugin_form"))
            .frame(app_ui::dialog_frame(ctx))
            .show(ctx, |ui| {
                ui.set_width(480.0);
                form_ui(ui, &form, &mut events);
            });
        if events.is_empty() && !popup_open && modal.should_close() {
            events.push(Event::CancelPluginForm);
        }
        for event in events {
            self.tabs.send_to_core(event);
        }
    }

    /// The core's results dialog.
    pub(crate) fn plugin_results_ui(&mut self, ctx: &egui::Context) {
        let Some(results) = self.tabs.core_view().plugin_results.clone() else {
            ActionToPerform::CloseActiveModalWindow.schedule(ctx);
            return;
        };
        let mut events = Vec::new();
        // Esc or a click outside then closes that menu, not the dialog too.
        let popup_open = egui::Popup::is_any_open(ctx);
        let modal = egui::Modal::new(egui::Id::unique("plugin_results"))
            .frame(app_ui::dialog_frame(ctx))
            .show(ctx, |ui| {
                ui.set_width((ctx.content_rect().width() - 64.0).clamp(480.0, 980.0));
                results_ui(ui, &results, &mut events);
            });
        if events.is_empty() && !popup_open && modal.should_close() {
            events.push(Event::HidePluginResults);
        }
        if events
            .iter()
            .any(|event| matches!(event, Event::HidePluginResults))
        {
            ActionToPerform::CloseActiveModalWindow.schedule(ctx);
        }
        for event in events {
            self.tabs.send_to_core(event);
        }
    }

    /// "Continue" for an action that asks before it runs.
    pub(crate) fn plugin_confirm_ui(&mut self, ctx: &egui::Context) {
        let Some((tab, action)) = self.plugin_confirm.clone() else {
            return;
        };
        let mut answer = None;
        let modal = egui::Modal::new(egui::Id::unique("plugin_confirm"))
            .frame(app_ui::dialog_frame(ctx))
            .show(ctx, |ui| {
                ui.set_width(420.0);
                ui.label(RichText::new(&action.title).heading().strong());
                ui.add_space(6.0);
                ui.add(egui::Label::new(&action.confirm).wrap());
                ui.separator();
                answer = app_ui::dialog_buttons(
                    ui,
                    false,
                    &[
                        DialogButton::primary("Continue"),
                        DialogButton::plain("Cancel"),
                    ],
                );
            });
        let go = match answer {
            Some(0) => true,
            Some(_) => false,
            None if modal.should_close() => false,
            None => return,
        };
        self.plugin_confirm = None;
        if go {
            self.tabs.send_to_core(Event::RunPluginAction {
                tab,
                action: action.id,
            });
        }
    }

    /// The plugins' bar under the file view, for the active tab's folder.
    pub(crate) fn plugin_bar(&mut self, root: &mut egui::Ui) {
        let Some(id) = self.tabs.get_current_index() else {
            return;
        };
        let Some(bars) = self
            .tabs
            .shown_in_core(id)
            .map(|shown| shown.plugin_bar.clone())
            .filter(|bars| !bars.is_empty())
        else {
            return;
        };
        let tab = id.number();
        let names = plugin_names(self.tabs.core_view());
        let ctx = root.ctx().clone();
        let mut clicked = None;
        egui::Panel::bottom("pluginBar")
            .resizable(false)
            .frame(
                egui::Frame::new()
                    .fill(
                        egui_mev_theme::Theme::of(&ctx)
                            .palette(ctx.global_style().visuals.dark_mode)
                            .toolbar_bg,
                    )
                    .inner_margin(egui::Margin::symmetric(12, 3)),
            )
            .show(root, |ui| {
                clicked = bar_ui(ui, &bars, &names);
            });
        if let Some(action) = clicked {
            self.tabs
                .send_to_core(Event::RunPluginAction { tab, action });
        }
    }

    /// The plugins' sections in the inspector, for the selection.
    pub(crate) fn plugin_inspector_ui(&mut self, ui: &mut egui::Ui) {
        let Some(sections) = self
            .tabs
            .get_current_index()
            .and_then(|id| self.tabs.shown_in_core(id))
            .map(|shown| shown.plugin_sections.clone())
        else {
            return;
        };
        sections_ui(ui, &sections);
    }

    /// Running jobs in the status bar, the list of ended ones, and the way
    /// back to results dialogs kept in the background.
    pub(crate) fn plugin_jobs_ui(&mut self, ui: &mut Ui) {
        let mut events = Vec::new();
        jobs_ui(ui, self.tabs.core_view(), &mut events);
        if !self.tabs.core_view().plugin_jobs.is_empty() {
            ui.ctx()
                .request_repaint_after(std::time::Duration::from_millis(250));
        }
        for event in events {
            if matches!(event, Event::ShowPluginResults { .. }) {
                self.display_modal = Some(ModalWindow::PluginResults);
            }
            self.tabs.send_to_core(event);
        }
    }
}

/// egui's shortcut for a plugin action's binding; `None` for a key egui
/// doesn't know.
pub fn keyboard_shortcut(binding: &PluginShortcutView) -> Option<egui::KeyboardShortcut> {
    let key = egui::Key::from_name(&binding.key)?;
    let mut modifiers = egui::Modifiers::NONE;
    if binding.command {
        modifiers |= egui::Modifiers::COMMAND;
    }
    modifiers.alt = binding.alt;
    modifiers.shift = binding.shift;
    modifiers.ctrl |= binding.control;
    Some(egui::KeyboardShortcut::new(modifiers, key))
}

/// Plugin names by id.
fn plugin_names(view: &ViewModel) -> Vec<(String, String)> {
    view.plugins
        .plugins
        .iter()
        .map(|plugin| (plugin.id.clone(), plugin.name.clone()))
        .collect()
}

/// The entries of `actions` in a menu; the entry menu has less room, so
/// more than a few go in a submenu.
pub fn menu_items(ui: &mut Ui, actions: &[PluginActionView], entry: bool) {
    if actions.is_empty() {
        return;
    }
    ui.separator();
    let draw = |ui: &mut Ui| {
        for action in actions {
            let mut button = egui::Button::new(&action.title);
            if !action.shortcut.is_empty() {
                button = button.shortcut_text(&action.shortcut);
            }
            if ui.add(button).clicked() {
                ActionToPerform::RunPluginAction(action.clone()).schedule(ui.ctx());
                ui.close();
            }
        }
    };
    let inline_limit = if entry { 2 } else { 5 };
    if actions.len() > inline_limit {
        ui.menu_button("Plugins", |ui| {
            crate::app::menus::fit_to_window(ui, |ui| draw(ui));
        });
    } else {
        draw(ui);
    }
}

/// The plugin shortcuts, for the Keyboard settings page and the overlay.
pub fn shortcut_rows(ui: &mut Ui, bindings: &[PluginShortcutView]) {
    if bindings.is_empty() {
        return;
    }
    app_ui::settings_group(ui, "Plugins", |group| {
        for binding in bindings {
            group.row(&binding.title, Some(&binding.plugin), |ui| {
                app_ui::key_caps(ui, &[binding.text.as_str()]);
            });
        }
    });
}

fn name_of<'a>(names: &'a [(String, String)], id: &'a str) -> &'a str {
    names
        .iter()
        .find(|(each, _)| each == id)
        .map_or(id, |(_, name)| name.as_str())
}

/// A lucide icon by its name (`git-branch`), or none for unknown names.
fn icon(name: &str) -> Option<Icon> {
    (!name.is_empty())
        .then(|| Icon::try_from(name).ok())
        .flatten()
}

fn tone_color(ui: &Ui, tone: &str) -> Option<Color32> {
    let visuals = ui.visuals();
    match tone {
        "muted" => Some(visuals.weak_text_color()),
        "good" => Some(Color32::from_rgb(46, 160, 67)),
        "warn" => Some(visuals.warn_fg_color),
        "bad" => Some(visuals.error_fg_color),
        _ => None,
    }
}

/// A segment of a bar; the action its button asks for.
fn segment_ui(ui: &mut Ui, segment: &BarSegmentView) -> Option<String> {
    let color = tone_color(ui, &segment.tone);
    let icon = icon(&segment.icon);
    let colored = |text: RichText| match color {
        Some(color) => text.color(color),
        None => text,
    };
    let mut clicked = None;
    let response = if !segment.button.is_empty() {
        let text = colored(RichText::new(&segment.button));
        let button = match icon {
            Some(icon) => egui::Button::new((app_ui::glyph(icon).size(13.0), text)),
            None => egui::Button::new(text),
        };
        let response = ui.add(button.small());
        if response.clicked() && !segment.action.is_empty() {
            clicked = Some(segment.action.clone());
        }
        response
    } else if !segment.badge.is_empty() {
        let palette = Palette::of(ui);
        egui::Frame::new()
            .fill(palette.card_bg)
            .corner_radius(8)
            .inner_margin(egui::Margin::symmetric(6, 1))
            .show(ui, |ui| {
                ui.label(colored(RichText::new(&segment.badge).small()));
            })
            .response
    } else {
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 4.0;
            if let Some(icon) = icon {
                ui.label(colored(app_ui::glyph(icon).size(13.0)));
            }
            if segment.spinner {
                ui.add(egui::Spinner::new().size(12.0));
            }
            if !segment.text.is_empty() {
                ui.label(colored(RichText::new(&segment.text)));
            }
        })
        .response
    };
    if !segment.tooltip.is_empty() {
        response.on_hover_text(&segment.tooltip);
    }
    clicked
}

/// The plugins' bar for a folder; a clicked button's action.
pub fn bar_ui(ui: &mut Ui, bars: &[PluginBarView], names: &[(String, String)]) -> Option<String> {
    let mut clicked = None;
    ui.horizontal_wrapped(|ui| {
        for (index, bar) in bars.iter().enumerate() {
            if index > 0 {
                ui.separator();
            }
            ui.label(
                RichText::new(name_of(names, &bar.plugin))
                    .small()
                    .color(Palette::of(ui).text_weak),
            );
            if !bar.error.is_empty() {
                ui.label(
                    app_ui::glyph(Icon::TriangleAlert)
                        .size(13.0)
                        .color(ui.visuals().warn_fg_color),
                )
                .on_hover_text(&bar.error);
            }
            for segment in &bar.segments {
                if let Some(action) = segment_ui(ui, segment) {
                    clicked = Some(action);
                }
            }
            if bar.loading {
                ui.add(egui::Spinner::new().size(12.0));
            }
        }
    });
    clicked
}

/// The plugins' sections in the inspector.
pub fn sections_ui(ui: &mut Ui, sections: &[PluginSectionView]) {
    for section in sections {
        if section.rows.is_empty() && section.error.is_empty() && !section.loading {
            continue;
        }
        app_ui::section(ui, &section.title);
        app_ui::card(ui).show(ui, |ui| {
            ui.set_width(ui.available_width());
            if !section.error.is_empty() {
                ui.colored_label(ui.visuals().error_fg_color, &section.error);
            }
            for row in &section.rows {
                ui.label(
                    RichText::new(&row.label)
                        .small()
                        .color(Palette::of(ui).text_weak),
                );
                ui.add(egui::Label::new(&row.value).wrap());
                ui.add_space(4.0);
            }
            if section.loading && section.rows.is_empty() {
                ui.spinner();
            }
        });
    }
}

/// Running jobs, ended ones and kept results, along the status bar.
fn jobs_ui(ui: &mut Ui, view: &ViewModel, events: &mut Vec<Event>) {
    if !view.plugin_finished_jobs.is_empty() {
        ui.separator();
        let response = app_ui::icon_button(ui, Icon::Puzzle, "Plugin activity", false);
        egui::Popup::menu(&response).show(|ui| {
            ui.set_min_width(320.0);
            ui.strong("Plugin activity");
            for job in &view.plugin_finished_jobs {
                ui.horizontal(|ui| {
                    let (mark, color) = if job.ok {
                        ("✓", Palette::of(ui).accent)
                    } else {
                        ("✗", ui.visuals().error_fg_color)
                    };
                    ui.colored_label(color, mark);
                    let label = ui.label(&job.summary);
                    if !job.failures.is_empty() {
                        label.on_hover_text(job.failures.join("\n"));
                    }
                });
            }
        });
    }
    for kept in &view.plugin_kept_results {
        ui.separator();
        let label = format!("{}: results", kept.title);
        if ui.link(RichText::new(label).small()).clicked() {
            events.push(Event::ShowPluginResults {
                key: kept.key.clone(),
            });
        }
        if app_ui::icon_button(ui, Icon::X, "Discard results", false).clicked() {
            events.push(Event::DiscardPluginResults {
                key: kept.key.clone(),
            });
        }
    }
    for job in &view.plugin_jobs {
        ui.separator();
        if job.waiting {
            ui.weak(format!("{} (waiting)", job.title));
        } else {
            ui.add(
                egui::ProgressBar::new(f32::from(job.progress) / 1000.0)
                    .desired_width(140.0)
                    .show_percentage(),
            )
            .on_hover_text(if job.label.is_empty() {
                job.title.clone()
            } else {
                format!("{}\n{}", job.title, job.label)
            });
            if job.results.is_empty() {
                ui.weak(&job.title);
            } else if ui.link(RichText::new(&job.title).small()).clicked() {
                events.push(Event::ShowPluginResults {
                    key: job.results.clone(),
                });
            }
        }
        if app_ui::icon_button(ui, Icon::X, "Cancel", false).clicked() {
            events.push(Event::CancelPluginJob { id: job.id });
        }
    }
}

/// One field's control, with its label in the grid's first column;
/// `set` makes the event that tells the core its new value.
fn field_ui(
    ui: &mut Ui,
    field: &FormFieldView,
    set: fn(String, String) -> Event,
    events: &mut Vec<Event>,
) {
    let palette = Palette::of(ui);
    let indent = |ui: &mut Ui| {
        if field.depth > 0 {
            ui.add_space(field.depth as f32 * 12.0);
        }
    };
    match field.kind {
        FormFieldKind::Info => {
            if !field.text.is_empty() {
                ui.label("");
                ui.add(
                    egui::Label::new(RichText::new(&field.text).color(palette.text_weak)).wrap(),
                );
                ui.end_row();
            }
        }
        FormFieldKind::Paths => {
            ui.label("");
            paths_ui(ui, field);
            ui.end_row();
        }
        FormFieldKind::Separator => {
            ui.separator();
            ui.separator();
            ui.end_row();
        }
        FormFieldKind::Group => {
            ui.horizontal(|ui| {
                indent(ui);
                ui.label(RichText::new(&field.label).strong().color(palette.text));
            });
            ui.label("");
            ui.end_row();
        }
        _ => {
            let label = ui
                .horizontal(|ui| {
                    indent(ui);
                    ui.label(RichText::new(&field.label).color(palette.text_label))
                })
                .inner;
            if !field.help.is_empty() {
                label.clone().on_hover_text(&field.help);
            }
            ui.add_enabled_ui(field.enabled, |ui| {
                if let Some(text) = input_ui(ui, field, label.id) {
                    events.push(set(field.id.clone(), text));
                }
            });
            ui.end_row();
            if !field.error.is_empty() {
                ui.label("");
                ui.colored_label(palette.critical, &field.error);
                ui.end_row();
            }
        }
    }
}

/// The `paths` field: each path on the left, its size lined up on the right.
fn paths_ui(ui: &mut Ui, field: &FormFieldView) {
    egui_mev_widgets::card_frame(ui).show(ui, |ui| {
        ui.set_width(ui.available_width());
        ui.spacing_mut().item_spacing.y = 4.0;
        let height = ui.spacing().interact_size.y;
        for row in &field.paths {
            // A set height: a right-to-left layout would take all there is.
            ui.allocate_ui_with_layout(
                egui::vec2(ui.available_width(), height),
                egui::Layout::right_to_left(egui::Align::Center),
                |ui| {
                    if !row.size.is_empty() {
                        ui.strong(&row.size);
                    }
                    ui.allocate_ui_with_layout(
                        egui::vec2(ui.available_width(), height),
                        egui::Layout::left_to_right(egui::Align::Center),
                        |ui| {
                            ui.add(egui::Label::new(&row.path).truncate())
                                .on_hover_text(&row.path);
                        },
                    );
                },
            );
        }
    });
}

/// An input field's control; its new value as text, when changed.
#[allow(clippy::too_many_lines)]
fn input_ui(ui: &mut Ui, field: &FormFieldView, label: egui::Id) -> Option<String> {
    let text_edit = |ui: &mut Ui, multiline: bool| {
        let mut text = field.value.clone();
        let mut edit = if multiline {
            egui::TextEdit::multiline(&mut text).desired_rows(4)
        } else {
            app_ui::text_field(ui, &mut text)
        }
        .desired_width(if field.kind == FormFieldKind::Time {
            120.0
        } else {
            260.0
        });
        if !field.placeholder.is_empty() {
            edit = edit.hint_text(field.placeholder.as_str());
        }
        let changed = ui.add(edit).labelled_by(label).changed();
        changed.then_some(text)
    };
    match field.kind {
        FormFieldKind::Text | FormFieldKind::Time => text_edit(ui, false),
        FormFieldKind::Multiline => text_edit(ui, true),
        FormFieldKind::Path => {
            ui.horizontal(|ui| {
                let typed = text_edit(ui, false);
                let pick = match field.path_mode {
                    FormPathMode::Folder => ui
                        .button("Choose…")
                        .clicked()
                        .then(|| rfd::FileDialog::new().pick_folder()),
                    FormPathMode::File => ui
                        .button("Choose…")
                        .clicked()
                        .then(|| rfd::FileDialog::new().pick_file()),
                    FormPathMode::Save => ui
                        .button("Choose…")
                        .clicked()
                        .then(|| rfd::FileDialog::new().save_file()),
                };
                pick.flatten()
                    .map(|path| path.to_string_lossy().into_owned())
                    .or(typed)
            })
            .inner
        }
        FormFieldKind::Int | FormFieldKind::Float => {
            let whole = field.kind == FormFieldKind::Int;
            let milli = |value: Option<i64>| value.map(|value| value as f64 / 1000.0);
            let (min, max) = (milli(field.min_milli), milli(field.max_milli));
            let mut value: f64 = field.value.parse().unwrap_or_else(|_| min.unwrap_or(0.0));
            let before = value;
            let slider = min.zip(max).filter(|(min, max)| field.slider && min < max);
            let response = if let Some((min, max)) = slider {
                let mut slider = egui::Slider::new(&mut value, min..=max);
                if let Some(step) = milli(field.step_milli) {
                    slider = slider.step_by(step);
                } else if whole {
                    slider = slider.integer();
                }
                ui.add(slider)
            } else {
                let mut drag = egui::DragValue::new(&mut value);
                if let (Some(min), Some(max)) = (min, max) {
                    drag = drag.range(min..=max);
                }
                drag = drag.speed(milli(field.step_milli).unwrap_or(if whole { 1.0 } else { 0.1 }));
                if whole {
                    drag = drag.fixed_decimals(0);
                }
                ui.add(drag)
            };
            let response = response.labelled_by(label);
            (response.changed() && (value - before).abs() > f64::EPSILON).then(|| {
                if whole {
                    format!("{value:.0}")
                } else {
                    value.to_string()
                }
            })
        }
        FormFieldKind::Bool => {
            let mut on = field.on;
            ui.checkbox(&mut on, "")
                .labelled_by(label)
                .changed()
                .then(|| on.to_string())
        }
        FormFieldKind::Radio => {
            let mut chosen = None;
            ui.horizontal_wrapped(|ui| {
                for option in &field.options {
                    if ui
                        .radio(option.value == field.value, &option.label)
                        .clicked()
                        && option.value != field.value
                    {
                        chosen = Some(option.value.clone());
                    }
                }
            });
            chosen
        }
        FormFieldKind::Choice => {
            let shown = field
                .options
                .iter()
                .find(|option| option.value == field.value)
                .map_or(field.value.as_str(), |option| option.label.as_str());
            let mut chosen = None;
            egui::ComboBox::from_id_salt(("plugin_choice", &field.id))
                .selected_text(shown)
                .width(200.0)
                .show_ui(ui, |ui| {
                    for option in &field.options {
                        if ui
                            .selectable_label(option.value == field.value, &option.label)
                            .clicked()
                            && option.value != field.value
                        {
                            chosen = Some(option.value.clone());
                        }
                    }
                })
                .response
                .labelled_by(label);
            chosen
        }
        FormFieldKind::Info
        | FormFieldKind::Paths
        | FormFieldKind::Separator
        | FormFieldKind::Group => None,
    }
}

fn fields_grid(
    ui: &mut Ui,
    salt: &str,
    fields: &[FormFieldView],
    set: fn(String, String) -> Event,
    events: &mut Vec<Event>,
) {
    egui::Grid::new(salt)
        .num_columns(2)
        .spacing([12.0, 8.0])
        .show(ui, |ui| {
            for field in fields {
                field_ui(ui, field, set, events);
            }
        });
}

/// A plugin's form: its fields, message and buttons.
pub fn form_ui(ui: &mut Ui, form: &PluginFormView, events: &mut Vec<Event>) {
    // A key pressed while a drop-down is open belongs to the drop-down.
    let popup_open = egui::Popup::is_any_open(ui.ctx());
    let palette = Palette::of(ui);
    ui.label(
        RichText::new(&form.title)
            .heading()
            .strong()
            .color(palette.text),
    );
    ui.add_space(6.0);
    if form.loading {
        ui.spinner();
    }
    if !form.error.is_empty() {
        ui.colored_label(palette.critical, &form.error);
    }
    egui::ScrollArea::vertical()
        .max_height((ui.ctx().content_rect().height() - 200.0).max(160.0))
        .show(ui, |ui| {
            fields_grid(
                ui,
                "plugin_form_fields",
                &form.fields,
                set_form_field,
                events,
            );
        });
    if !form.message.is_empty() {
        ui.colored_label(palette.critical, &form.message);
    }
    ui.add_space(8.0);
    let waiting = form.busy || form.loading;
    let clicked = ui
        .horizontal(|ui| {
            if form.busy {
                ui.spinner();
            }
            if form.blocked || !form.error.is_empty() {
                app_ui::dialog_buttons(ui, false, &[DialogButton::plain("Close")]).map(|_| 1)
            } else {
                let submit = if form.danger {
                    DialogButton::danger(&form.submit)
                } else {
                    DialogButton::primary(&form.submit)
                };
                app_ui::dialog_buttons(
                    ui,
                    false,
                    &[submit.enabled(!waiting), DialogButton::plain("Cancel")],
                )
            }
        })
        .inner;
    // A focused control takes Enter for itself; a text field gives up its
    // focus on Enter, so that one still submits.
    let enter = !form.blocked
        && !popup_open
        && !waiting
        && ui.input(|i| i.key_pressed(egui::Key::Enter) && !i.modifiers.shift)
        && ui.memory(|memory| memory.focused().is_none());
    let escape =
        !popup_open && ui.input_mut(|i| i.consume_key(egui::Modifiers::NONE, egui::Key::Escape));
    match clicked {
        Some(1) => events.push(Event::CancelPluginForm),
        _ if escape => events.push(Event::CancelPluginForm),
        Some(_) => events.push(Event::SubmitPluginForm),
        None if enter => events.push(Event::SubmitPluginForm),
        None => {}
    }
}

const fn set_form_field(id: String, text: String) -> Event {
    Event::SetPluginFormField { id, text }
}

const fn set_results_field(id: String, text: String) -> Event {
    Event::SetPluginResultsField { id, text }
}

/// The results dialog: options, progress, the table and its buttons.
pub fn results_ui(ui: &mut Ui, results: &PluginResultsView, events: &mut Vec<Event>) {
    // The options on the left, and the size filter on the right.
    const SIDE_BY_SIDE: f32 = 660.0;
    let palette = Palette::of(ui);
    ui.heading(&results.title);
    ui.add_space(12.0);
    let toolbar = |ui: &mut Ui, events: &mut Vec<Event>| {
        for field in &results.fields {
            options_field_ui(ui, field, events);
        }
    };
    if ui.available_width() < SIDE_BY_SIDE {
        ui.horizontal(|ui| toolbar(ui, events));
        if results.has_sizes {
            ui.horizontal(|ui| filter_ui(ui, results, events));
        }
    } else {
        ui.horizontal(|ui| {
            toolbar(ui, events);
            if results.has_sizes {
                filter_ui(ui, results, events);
            }
        });
    }
    if !results.message.is_empty() {
        ui.colored_label(palette.critical, &results.message);
    }
    ui.add_space(12.0);
    if results.running {
        ui.horizontal(|ui| {
            ui.add(
                egui::ProgressBar::new(f32::from(results.progress) / 1000.0)
                    .desired_width(160.0)
                    .desired_height(6.0),
            );
            ui.add(
                egui::Label::new(RichText::new(&results.progress_text).color(palette.text_weak))
                    .truncate(),
            );
        });
        ui.add_space(4.0);
    }
    if !results.note.is_empty() {
        ui.label(RichText::new(&results.note).color(palette.text_weak));
        ui.add_space(4.0);
    }
    if results.has_table {
        let weak = palette.text_weak;
        ui.horizontal(|ui| {
            if !results.subtitle.is_empty() {
                ui.label(RichText::new(&results.subtitle).small().color(weak));
            }
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                // While running, the progress line says what is happening.
                if !results.summary.is_empty() {
                    ui.label(RichText::new(&results.summary).small().color(weak));
                }
            });
        });
        ui.add_space(8.0);
    }
    // Keeps its height from before there are results, so the buttons
    // don't move when they arrive.
    let size = egui::vec2(
        ui.available_width(),
        (ui.ctx().content_rect().height() - 330.0).clamp(140.0, 620.0),
    );
    ui.allocate_ui(size, |ui| {
        ui.set_min_size(size);
        if results.has_table {
            table_ui(ui, results, events);
        } else {
            ui.centered_and_justified(|ui| {
                ui.weak(&results.empty_text);
            });
        }
    });
    let clicked = if results.running {
        let buttons = [
            DialogButton::plain("Restart").enabled(!results.busy),
            DialogButton::plain("Stop"),
            DialogButton::plain("Run in background"),
        ];
        app_ui::dialog_buttons(ui, false, &buttons).map(|index| match index {
            0 => Event::RunPluginResults,
            1 => Event::StopPluginResults,
            _ => Event::HidePluginResults,
        })
    } else {
        let buttons = [
            DialogButton::primary("Run").enabled(!results.busy),
            DialogButton::plain("Close"),
        ];
        app_ui::dialog_buttons(ui, false, &buttons).map(|index| match index {
            0 => Event::RunPluginResults,
            _ => Event::HidePluginResults,
        })
    };
    events.extend(clicked);
}

/// An option of a results dialog, in its toolbar.
fn options_field_ui(ui: &mut Ui, field: &FormFieldView, events: &mut Vec<Event>) {
    match field.kind {
        FormFieldKind::Radio => {
            if let Some(index) = segmented_text(ui, field) {
                events.push(set_results_field(
                    field.id.clone(),
                    field.options[index].value.clone(),
                ));
            }
        }
        FormFieldKind::Info
        | FormFieldKind::Paths
        | FormFieldKind::Separator
        | FormFieldKind::Group => {}
        _ => {
            let label = ui.label(&field.label);
            ui.add_enabled_ui(field.enabled, |ui| {
                if let Some(text) = input_ui(ui, field, label.id) {
                    events.push(set_results_field(field.id.clone(), text));
                }
            });
        }
    }
}

/// Hides rows smaller than a size, and says how many it hides.
fn filter_ui(ui: &mut Ui, results: &PluginResultsView, events: &mut Vec<Event>) {
    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
        if !results.filter_text.is_empty() {
            ui.label(
                RichText::new(&results.filter_text)
                    .small()
                    .color(Palette::of(ui).text_weak),
            );
        }
        let mut gigabytes = results.filter_gigabytes;
        egui::ComboBox::from_id_salt("plugin_filter_unit")
            .width(56.0)
            .selected_text(if gigabytes { "GB" } else { "MB" })
            .show_ui(ui, |ui| {
                ui.selectable_value(&mut gigabytes, false, "MB");
                ui.selectable_value(&mut gigabytes, true, "GB");
            })
            .response
            .widget_info(|| egui::WidgetInfo::labeled(egui::Role::ComboBox, true, "Size unit"));
        let mut amount = results.filter_amount.clone();
        let field = ui.add(
            app_ui::text_field(ui, &mut amount)
                .desired_width(56.0)
                .hint_text("0"),
        );
        // Named by the label beside it, which comes after it here.
        field.widget_info(|| {
            let mut info = egui::WidgetInfo::text_edit(true, &amount, &amount, "0");
            info.label = Some(FILTER_LABEL.into());
            info
        });
        let typed = field.changed();
        ui.label(FILTER_LABEL);
        if typed || gigabytes != results.filter_gigabytes {
            events.push(Event::FilterPluginResults { amount, gigabytes });
        }
    });
}

const FILTER_LABEL: &str = "Hide smaller than";

/// A column's width, besides the first, which takes what they leave.
const VALUE_COLUMN_WIDTH: f32 = 96.0;
/// The space a header's sort arrow takes beside its label (px).
const SORT_ARROW_WIDTH: f32 = 8.0;
const SORT_ARROW_GAP: f32 = 4.0;

/// The column rectangles of a row: the first takes what the others leave.
fn column_rects(columns: usize, row: egui::Rect) -> Vec<egui::Rect> {
    let others = columns.saturating_sub(1) as f32;
    let first = others.mul_add(-VALUE_COLUMN_WIDTH, row.width()).max(80.0);
    let mut left = row.left();
    (0..columns)
        .map(|index| {
            let width = if index == 0 {
                first
            } else {
                VALUE_COLUMN_WIDTH
            };
            let rect = egui::Rect::from_min_size(
                egui::pos2(left, row.top()),
                egui::vec2(width, row.height()),
            );
            left += width;
            rect.shrink2(egui::vec2(6.0, 0.0))
        })
        .collect()
}

/// An arrow centred at `center`, pointing down for a descending sort;
/// painted, so a sorted column shows without an icon font.
fn paint_sort_arrow(painter: &egui::Painter, center: egui::Pos2, descending: bool, color: Color32) {
    let stroke = egui::Stroke::new(1.5, color);
    let direction = if descending { 1.0 } else { -1.0 };
    let tip = center + egui::vec2(0.0, direction * 5.0);
    let tail = center - egui::vec2(0.0, direction * 5.0);
    painter.line_segment([tail, tip], stroke);
    painter.add(egui::Shape::line(
        vec![
            tip + egui::vec2(-3.5, direction * -3.5),
            tip,
            tip + egui::vec2(3.5, direction * -3.5),
        ],
        stroke,
    ));
}

/// The headers, which sort by their column.
fn header_ui(ui: &mut Ui, results: &PluginResultsView, events: &mut Vec<Event>) {
    let palette = Palette::of(ui);
    let metrics = egui_mev_theme::Metrics::of(ui);
    let (row, strip) = ui.allocate_exact_size(
        egui::vec2(ui.available_width(), metrics.row_height),
        egui::Sense::hover(),
    );
    let rects = column_rects(results.columns.len(), row);
    for (index, (rect, column)) in rects.iter().zip(&results.columns).enumerate() {
        let response = ui.interact(
            rect.expand2(egui::vec2(6.0, 0.0)),
            strip.id.with(("plugin_header", index)),
            egui::Sense::click(),
        );
        if response.clicked() {
            events.push(Event::SortPluginResults {
                column: index as u32,
            });
        }
        response.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, true, &column.title));
        let color = if response.hovered() {
            palette.text
        } else {
            palette.text_weak
        };
        let galley = ui.painter().layout_no_wrap(
            column.title.clone(),
            egui::FontId::proportional(metrics.caption),
            color,
        );
        let arrow = if column.sorted {
            SORT_ARROW_GAP + SORT_ARROW_WIDTH
        } else {
            0.0
        };
        let left = if index == 0 {
            rect.left()
        } else {
            rect.right() - galley.size().x - arrow
        };
        let text_right = left + galley.size().x;
        let top = rect.center().y - galley.size().y / 2.0;
        ui.painter().galley(egui::pos2(left, top), galley, color);
        if column.sorted {
            let x = text_right + SORT_ARROW_GAP + SORT_ARROW_WIDTH / 2.0;
            paint_sort_arrow(
                ui.painter(),
                egui::pos2(x, rect.center().y),
                column.descending,
                color,
            );
        }
    }
}

/// The table: its headers, and its rows with only those on screen drawn.
fn table_ui(ui: &mut Ui, results: &PluginResultsView, events: &mut Vec<Event>) {
    let palette = Palette::of(ui);
    let metrics = egui_mev_theme::Metrics::of(ui);
    egui::Frame::new()
        .fill(palette.card_bg)
        .stroke(ui.visuals().widgets.noninteractive.bg_stroke)
        .corner_radius(8)
        .inner_margin(egui::Margin::symmetric(6, 4))
        .show(ui, |ui| {
            ui.set_min_size(ui.available_size());
            ui.add_space(4.0);
            header_ui(ui, results, events);
            ui.separator();
            if results.rows.is_empty() {
                ui.label(RichText::new(&results.empty_text).color(palette.text_weak));
                return;
            }
            egui::ScrollArea::vertical()
                .auto_shrink([false, false])
                .show_rows(ui, metrics.row_height, results.rows.len(), |ui, range| {
                    ui.spacing_mut().item_spacing.y = 0.0;
                    for row in &results.rows[range] {
                        row_ui(ui, results, row, events);
                    }
                });
        });
}

/// A row's first cell: its name, then what is happening to it.
fn paint_name(ui: &Ui, rect: egui::Rect, name: &str, status: &str, failed: bool) {
    let palette = Palette::of(ui);
    let font = egui::TextStyle::Body.resolve(ui.style());
    let painter = ui.painter().with_clip_rect(rect.intersect(ui.clip_rect()));
    if status.is_empty() {
        painter.text(
            rect.left_center(),
            egui::Align2::LEFT_CENTER,
            name,
            font,
            palette.text,
        );
        return;
    }
    let small = egui::TextStyle::Small.resolve(ui.style());
    let status_color = if failed {
        palette.critical
    } else {
        palette.text_weak
    };
    let status_galley =
        ui.fonts_mut(|fonts| fonts.layout_no_wrap(status.to_owned(), small, status_color));
    let status_width = status_galley.size().x + 18.0;
    // The name gives way first, keeping the status readable.
    let name_rect = egui::Rect::from_min_max(
        rect.min,
        egui::pos2(
            (rect.right() - status_width - 8.0).max(rect.left()),
            rect.bottom(),
        ),
    );
    let name_galley =
        ui.fonts_mut(|fonts| fonts.layout_no_wrap(name.to_owned(), font, palette.text));
    let name_width = name_galley.size().x.min(name_rect.width());
    ui.painter()
        .with_clip_rect(name_rect.intersect(ui.clip_rect()))
        .galley(
            egui::pos2(rect.left(), rect.center().y - name_galley.size().y / 2.0),
            name_galley,
            palette.text,
        );
    let mark = egui::Rect::from_center_size(
        egui::pos2(rect.left() + name_width + 8.0 + 6.0, rect.center().y),
        egui::vec2(12.0, 12.0),
    );
    if failed {
        painter.text(
            mark.center(),
            egui::Align2::CENTER_CENTER,
            "!",
            egui::FontId::proportional(12.0),
            status_color,
        );
    } else {
        egui::Spinner::new()
            .size(12.0)
            .color(status_color)
            .paint_at(ui, mark);
    }
    painter.galley(
        egui::pos2(
            mark.right() + 6.0,
            rect.center().y - status_galley.size().y / 2.0,
        ),
        status_galley,
        status_color,
    );
}

/// One row: its cells, what is happening to it, and its menu.
#[allow(clippy::too_many_lines)]
fn row_ui(ui: &mut Ui, results: &PluginResultsView, row: &ResultsRowView, events: &mut Vec<Event>) {
    let palette = Palette::of(ui);
    let metrics = egui_mev_theme::Metrics::of(ui);
    let clickable = !row.path.is_empty();
    let (rect, response) = ui.allocate_exact_size(
        egui::vec2(ui.available_width(), metrics.row_height),
        if clickable {
            egui::Sense::click()
        } else {
            egui::Sense::hover()
        },
    );
    // The cells are painted, so screen readers need the row's text.
    response.widget_info(|| {
        let mut text: Vec<&str> = row
            .cells
            .iter()
            .map(String::as_str)
            .filter(|text| !text.is_empty())
            .collect();
        if !row.status.is_empty() {
            text.push(&row.status);
        }
        let role = if clickable {
            egui::Role::Button
        } else {
            egui::Role::Label
        };
        egui::WidgetInfo::labeled(role, true, text.join(", "))
    });
    if response.hovered() {
        ui.painter()
            .rect_filled(rect, metrics.control_radius, palette.subtle_hover);
    }
    for (index, (cell, text)) in column_rects(results.columns.len(), rect)
        .into_iter()
        .zip(&row.cells)
        .enumerate()
    {
        if index == 0 {
            paint_name(ui, cell, text, &row.status, !row.failure.is_empty());
        } else {
            let (shown, color) = if text.is_empty() {
                ("—", palette.text_weak)
            } else {
                (text.as_str(), palette.text)
            };
            ui.painter()
                .with_clip_rect(cell.intersect(ui.clip_rect()))
                .text(
                    cell.right_center(),
                    egui::Align2::RIGHT_CENTER,
                    shown,
                    egui::FontId::proportional(metrics.body),
                    color,
                );
        }
    }
    let response = if !row.failure.is_empty() {
        response.on_hover_text(&row.failure)
    } else if !row.tooltip.is_empty() {
        response.on_hover_text(&row.tooltip)
    } else {
        response
    };
    if !clickable {
        return;
    }
    // With a menu to offer, a click alone asks for nothing.
    if response.double_clicked()
        || (response.has_focus() && ui.input(|input| input.key_pressed(egui::Key::Enter)))
    {
        events.push(Event::OpenPluginResultsRow {
            path: row.path.clone(),
        });
    }
    let waits = if row.busy {
        "Wait for this folder to finish"
    } else {
        "Stop the scan first"
    };
    response.context_menu(|ui| {
        if ui.button(&results.open_label).clicked() {
            events.push(Event::OpenPluginResultsRow {
                path: row.path.clone(),
            });
            ui.close();
        }
        if !results.refresh_label.is_empty()
            && ui
                .add_enabled(
                    row.actions_enabled,
                    egui::Button::new(&results.refresh_label),
                )
                .on_disabled_hover_text(waits)
                .clicked()
        {
            events.push(Event::RefreshPluginResultsRow {
                path: row.path.clone(),
            });
            ui.close();
        }
        if !row.menu.is_empty() {
            ui.separator();
        }
        for item in &row.menu {
            let mut text = RichText::new(&item.label);
            if item.danger && row.actions_enabled {
                text = text.color(palette.critical);
            }
            if ui
                .add_enabled(row.actions_enabled, egui::Button::new(text))
                .on_disabled_hover_text(waits)
                .clicked()
            {
                events.push(Event::PluginResultsRowAction {
                    path: row.path.clone(),
                    action: item.action.clone(),
                });
                ui.close();
            }
        }
        ui.separator();
        if ui.button(&results.copy_label).clicked() {
            events.push(Event::CopyPath {
                path: row.path.clone(),
            });
            ui.close();
        }
    });
}

/// A choice of text labels side by side, one of them on (a radio group).
/// Returns the newly clicked one.
fn segmented_text(ui: &mut Ui, field: &FormFieldView) -> Option<usize> {
    let selected = field
        .options
        .iter()
        .position(|option| option.value == field.value)
        .unwrap_or(0);
    let mut next = None;
    // In a right-aligned row the buttons are laid out right to left, so add
    // them last first to keep them reading left to right.
    let mut order: Vec<usize> = (0..field.options.len()).collect();
    if ui.layout().prefer_right_to_left() {
        order.reverse();
    }
    egui::Frame::new()
        .fill(Palette::of(ui).card_bg)
        .corner_radius(egui_mev_theme::Metrics::of(ui).control_radius)
        .inner_margin(2)
        .show(ui, |ui| {
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 2.0;
                for index in order {
                    let label = &field.options[index].label;
                    let on = index == selected;
                    let mut response =
                        ui.add_enabled(field.enabled, egui::Button::selectable(on, label));
                    if !field.help.is_empty() {
                        response = response
                            .on_hover_text(&field.help)
                            .on_disabled_hover_text(&field.help);
                    }
                    response.widget_info(|| {
                        egui::WidgetInfo::selected(
                            egui::Role::RadioButton,
                            field.enabled,
                            on,
                            label,
                        )
                    });
                    if response.clicked() && !on {
                        next = Some(index);
                    }
                }
            });
        });
    next
}

/// Settings ▸ Plugins.
pub fn settings_ui(ui: &mut Ui, view: &PluginsView, events: &mut Vec<Event>) {
    app_ui::settings_group(ui, "Plugins folder", |group| {
        let folder = view.folder.clone();
        group.row(
            "Your plugins",
            Some(folder.as_deref().unwrap_or("No folder available")),
            |ui| {
                if ui.button("Reload all").clicked() {
                    events.push(Event::ReloadPlugins);
                }
                if let Some(folder) = &folder
                    && ui.button("Open folder").clicked()
                {
                    let _ = std::fs::create_dir_all(folder);
                    events.push(Event::OpenInFileManager {
                        path: folder.clone(),
                    });
                }
            },
        );
        group.note(
            "Each plugin is a folder with plugin.toml and main.lua. Changes load as you save them.",
        );
    });
    for plugin in &view.plugins {
        plugin_ui(ui, plugin, events);
    }
    if !view.broken.is_empty() {
        app_ui::settings_group(ui, "Couldn't load", |group| {
            for broken in &view.broken {
                let name = std::path::Path::new(&broken.folder)
                    .file_name()
                    .map(|name| name.to_string_lossy().into_owned())
                    .unwrap_or_default();
                group.row(&name, Some(&broken.message), |_| {});
            }
        });
    }
}

fn plugin_ui(ui: &mut Ui, plugin: &PluginView, events: &mut Vec<Event>) {
    let source = if plugin.bundled {
        "Included with DirFleet"
    } else {
        "In your plugins folder"
    };
    app_ui::settings_group(ui, &plugin.name, |group| {
        let description = format!(
            "{}{}Version {} by {} · {source}",
            plugin.description,
            if plugin.description.is_empty() {
                ""
            } else {
                "\n"
            },
            plugin.version,
            plugin.author,
        );
        group.row("Enabled", Some(&description), |ui| {
            let mut on = plugin.enabled;
            if app_ui::toggle_switch(ui, &mut on, &plugin.name).changed() {
                events.push(Event::SetPluginEnabled {
                    id: plugin.id.clone(),
                    enabled: on,
                });
            }
            let (text, detail) = plugin
                .status
                .split_once(": ")
                .map_or((plugin.status.as_str(), None), |(text, detail)| {
                    (text, Some(detail))
                });
            let label = ui.label(RichText::new(text).small().color(Palette::of(ui).text_weak));
            if let Some(detail) = detail {
                label.on_hover_text(detail);
            }
        });
        if !plugin.permissions.is_empty() {
            group.row("Permissions", Some(&plugin.permissions.join("\n")), |ui| {
                if plugin.needs_approval {
                    if ui.button("Allow").clicked() {
                        events.push(Event::ApprovePlugin {
                            id: plugin.id.clone(),
                        });
                    }
                } else if plugin.enabled && !plugin.bundled {
                    ui.label(RichText::new("Allowed").small());
                }
            });
        }
        if !plugin.ffmpeg.is_empty() {
            group.row("FFmpeg", Some(&plugin.ffmpeg), |ui| {
                if !plugin.ffmpeg_path.is_empty() {
                    ui.label(app_ui::glyph(Icon::Info).size(13.0))
                        .on_hover_text(&plugin.ffmpeg_path);
                }
            });
        }
        for shortcut in &plugin.shortcuts {
            let note = if shortcut.note.is_empty() {
                "Shortcut"
            } else {
                shortcut.note.as_str()
            };
            group.row(&shortcut.title, Some(note), |ui| {
                let mut text = shortcut.text.clone();
                let response = ui.add(
                    app_ui::text_field(ui, &mut text)
                        .hint_text("None")
                        .desired_width(120.0),
                );
                if response.changed() {
                    events.push(Event::SetPluginShortcut {
                        plugin: plugin.id.clone(),
                        action: shortcut.action.clone(),
                        text,
                    });
                }
            });
        }
        if !plugin.errors.is_empty() {
            let errors: Vec<&str> = plugin
                .errors
                .iter()
                .rev()
                .take(5)
                .map(String::as_str)
                .collect();
            group.row("Recent errors", Some(&errors.join("\n")), |ui| {
                if ui.button("Copy").clicked() {
                    ui.ctx().copy_text(errors.join("\n"));
                }
                if plugin.status.starts_with("Failed") && ui.button("Retry").clicked() {
                    events.push(Event::RetryPlugin {
                        id: plugin.id.clone(),
                    });
                }
            });
        }
    });
}

#[cfg(test)]
mod tests {
    //! What egui draws of the core's plugin views, in snapshots, from views
    //! made by hand: the core's own tests say what goes in them.
    use super::*;
    use dirfleet_core::app::{
        FormOptionView, FormPathView, PluginShortcutSetting, ResultsColumnView, ResultsMenuItemView,
    };

    fn snapshot_harness<'a>(
        size: egui::Vec2,
        mut draw: impl FnMut(&mut egui::Ui) + 'a,
    ) -> egui_kittest::Harness<'a> {
        egui_kittest::Harness::builder()
            .with_options(egui_mev_test::snapshot_options())
            .with_size(size)
            .build_ui(move |ui| {
                let ctx = ui.ctx().clone();
                let id = egui::Id::unique("fonts_set");
                if !ctx.data(|data| data.get_temp::<bool>(id).unwrap_or(false)) {
                    app_ui::configure_test(&ctx, false);
                    ctx.data_mut(|data| data.insert_temp(id, true));
                    return;
                }
                egui::Frame::new()
                    .fill(ui.visuals().panel_fill)
                    .inner_margin(12)
                    .show(ui, |ui| {
                        ui.set_width(ui.available_width());
                        draw(ui);
                    });
            })
    }

    fn field(id: &str, kind: FormFieldKind, label: &str) -> FormFieldView {
        FormFieldView {
            id: id.into(),
            kind,
            label: label.into(),
            text: String::new(),
            help: String::new(),
            placeholder: String::new(),
            enabled: true,
            depth: 0,
            value: String::new(),
            on: false,
            min_milli: None,
            max_milli: None,
            step_milli: None,
            slider: false,
            options: Vec::new(),
            paths: Vec::new(),
            path_mode: FormPathMode::File,
            error: String::new(),
        }
    }

    fn info(text: &str) -> FormFieldView {
        FormFieldView {
            text: text.into(),
            ..field("", FormFieldKind::Info, "")
        }
    }

    fn options(
        id: &str,
        kind: FormFieldKind,
        label: &str,
        value: &str,
        all: &[(&str, &str)],
    ) -> FormFieldView {
        FormFieldView {
            value: value.into(),
            options: all
                .iter()
                .map(|(value, label)| FormOptionView {
                    value: (*value).into(),
                    label: (*label).into(),
                })
                .collect(),
            ..field(id, kind, label)
        }
    }

    fn form(title: &str, fields: Vec<FormFieldView>, submit: &str, danger: bool) -> PluginFormView {
        PluginFormView {
            tab: 1,
            title: title.into(),
            loading: false,
            error: String::new(),
            fields,
            message: String::new(),
            submit: submit.into(),
            danger,
            blocked: false,
            busy: false,
        }
    }

    fn segment(text: &str, badge: &str, button: &str, icon: &str, tone: &str) -> BarSegmentView {
        BarSegmentView {
            text: text.into(),
            badge: badge.into(),
            button: button.into(),
            action: button.to_lowercase(),
            icon: icon.into(),
            tooltip: String::new(),
            tone: tone.into(),
            spinner: false,
        }
    }

    pub fn column(title: &str, numeric: bool) -> ResultsColumnView {
        ResultsColumnView {
            title: title.into(),
            numeric,
            sorted: false,
            descending: false,
        }
    }

    pub fn row(path: &str, cells: &[&str], status: &str, failure: &str) -> ResultsRowView {
        ResultsRowView {
            path: path.into(),
            cells: cells.iter().map(|cell| (*cell).into()).collect(),
            tooltip: String::new(),
            status: status.into(),
            failure: failure.into(),
            busy: !status.is_empty() && failure.is_empty(),
            menu: vec![ResultsMenuItemView {
                action: "io.github.leinnan.rust-clean.clear_target".into(),
                label: "Clear target…".into(),
                danger: true,
            }],
            actions_enabled: status.is_empty(),
        }
    }

    /// Folder Usage's results for /virtual/Documents, `running` or done.
    pub fn usage_results(running: bool) -> PluginResultsView {
        let mut size = column("Size", true);
        size.sorted = true;
        size.descending = true;
        let mut rows = vec![
            row(
                "/d/slavic",
                &[
                    "GAMES/slavic_castles",
                    "340.86 GB",
                    "339.00 GB",
                    "2026-11-03",
                ],
                "",
                "",
            ),
            row(
                "/d/carrspg",
                &["IDEAS/carrspg", "204.89 GB", "54.67 GB", "2026-11-04"],
                "",
                "",
            ),
            row("/d/notes", &["NOTES", "18.12 MB", "", "2025-07-31"], "", ""),
            row("/d/empty", &["UTILS/rpack", "", "", ""], "", ""),
        ];
        if running {
            rows[0].status = "Clearing target…".into();
            rows[0].busy = true;
            rows[1].status = "Waiting…".into();
            rows[1].busy = true;
            rows[2].status = "Failed".into();
            rows[2].failure = "boom".into();
            for row in &mut rows {
                row.actions_enabled = false;
            }
        }
        PluginResultsView {
            key: "io.github.leinnan.folder-usage.scan".into(),
            tab: 1,
            title: "Folder Usage: Documents".into(),
            fields: vec![options(
                "show",
                FormFieldKind::Radio,
                "Show",
                "rust",
                &[
                    ("subfolders", "Subfolders of this folder"),
                    ("rust", "Rust projects anywhere below"),
                ],
            )],
            message: String::new(),
            busy: false,
            running,
            progress: if running { 400 } else { 0 },
            progress_text: if running {
                "Scanning 42 of 136 · IDEAS/slowo".into()
            } else {
                String::new()
            },
            note: String::new(),
            subtitle: "Projects: 3 · 201.0 GB".into(),
            summary: if running {
                String::new()
            } else {
                "Updated just now".into()
            },
            has_table: true,
            columns: vec![
                column("Folder", false),
                size,
                column("target", true),
                column("Last change", true),
            ],
            rows,
            empty_text: "Nothing found".into(),
            has_sizes: true,
            filter_amount: String::new(),
            filter_gigabytes: true,
            filter_text: String::new(),
            open_label: "Open in new tab".into(),
            refresh_label: "Measure again".into(),
            copy_label: "Copy path".into(),
        }
    }

    /// The core reads plugin shortcuts without egui; it must accept the same
    /// ones as the toolkit, as the same keys (except keys no shortcut uses),
    /// and egui must know every key it names, or the binding would do nothing.
    #[test]
    fn the_core_reads_shortcuts_as_the_toolkit_does() {
        use dirfleet_core::plugins::shortcut;
        use egui::Key;
        let toolkit = |text: &str| {
            egui_mev_commands::Shortcut::parse(text)
                .map(|shortcut| shortcut.0)
                .map_err(|error| error.to_string())
        };
        let unused = |name: &str| {
            [
                "Browser", "Media", "Audio", "Launch", "Shift", "Control", "Alt", "Super",
            ]
            .iter()
            .any(|prefix| name.starts_with(prefix))
                || name.ends_with("Lock")
                || ["Fn", "Eject", "Power", "Sleep"].contains(&name)
        };
        for key in Key::ALL {
            let name = key.name();
            for text in [
                format!("Ctrl+{name}"),
                format!("Alt+Shift+{}", name.to_lowercase()),
                name.to_owned(),
            ] {
                let egui = toolkit(&text);
                let core = shortcut::parse(&text);
                if unused(name) {
                    assert!(core.is_err(), "{text}: no shortcut uses it");
                    continue;
                }
                match (&egui, &core) {
                    (Ok(egui), Ok(core)) => {
                        assert_eq!(core.key, egui.logical_key.name(), "{text}");
                        assert_eq!(core.command, egui.modifiers.command, "{text}");
                        assert_eq!(core.alt, egui.modifiers.alt, "{text}");
                        assert_eq!(core.shift, egui.modifiers.shift, "{text}");
                        let binding = PluginShortcutView {
                            action: "p.a".into(),
                            title: String::new(),
                            plugin: "p".into(),
                            text: text.clone(),
                            key: core.key.to_owned(),
                            command: core.command,
                            alt: core.alt,
                            shift: core.shift,
                            control: core.control,
                        };
                        assert_eq!(keyboard_shortcut(&binding), Some(*egui), "{text}");
                    }
                    (Err(egui), Err(core)) => assert_eq!(core, egui, "{text}"),
                    _ => panic!("{text}: egui says {egui:?}, the core {core:?}"),
                }
            }
        }
        for text in [
            "Cmd++",
            "Option+ArrowDown",
            "Ctrl+Digit3",
            "Ctrl+KeyQ",
            "Ctrl+Esc",
            "Ctrl+",
        ] {
            assert_eq!(
                toolkit(text).map(|s| s.logical_key.name()).ok(),
                shortcut::parse(text).map(|s| s.key).ok(),
                "{text}"
            );
        }
    }

    /// The directory bar, a converter-like form and the Plugins settings page.
    #[test]
    #[allow(clippy::too_many_lines)]
    fn plugin_ui_snapshots() {
        let _guard = egui_mev_test::snapshot_lock();
        let mut snapshots = egui_kittest::SnapshotResults::new();

        let bars = [PluginBarView {
            plugin: "io.github.leinnan.git".into(),
            segments: vec![
                segment("main", "", "", "git-branch", ""),
                segment("2", "", "", "arrow-up", ""),
                segment("", "3 changed", "", "", "warn"),
                segment("", "", "Pull", "arrow-down-to-line", ""),
                segment("", "", "Push", "arrow-up-from-line", ""),
                segment("", "", "Commit…", "", ""),
            ],
            error: String::new(),
            loading: false,
        }];
        let names = [("io.github.leinnan.git".to_owned(), "Git".to_owned())];
        let mut harness = snapshot_harness(egui::vec2(720.0, 56.0), |ui| {
            bar_ui(ui, &bars, &names);
        });
        harness.run_steps(4);
        snapshots.add(harness.try_snapshot("plugin_bar"));
        drop(harness);

        let convert = form(
            "Convert video…",
            vec![
                info("holiday.mov · details unknown"),
                options(
                    "format",
                    FormFieldKind::Choice,
                    "Format",
                    "mp4",
                    &[
                        ("mp4", "MP4 (H.264)"),
                        ("webm", "WebM (VP9)"),
                        ("gif", "GIF"),
                    ],
                ),
                options(
                    "range",
                    FormFieldKind::Radio,
                    "Range",
                    "part",
                    &[("all", "Whole video"), ("part", "A part")],
                ),
                FormFieldView {
                    depth: 1,
                    value: "00:00".into(),
                    ..field("start", FormFieldKind::Time, "From")
                },
                FormFieldView {
                    depth: 1,
                    value: "00:10".into(),
                    ..field("end", FormFieldKind::Time, "To")
                },
                FormFieldView {
                    on: true,
                    ..field("audio", FormFieldKind::Bool, "Keep sound")
                },
                FormFieldView {
                    value: "holiday.mp4".into(),
                    ..field("name", FormFieldKind::Text, "Name")
                },
            ],
            "Convert",
            false,
        );
        let mut events = Vec::new();
        let mut harness = snapshot_harness(egui::vec2(520.0, 460.0), move |ui| {
            form_ui(ui, &convert, &mut events);
        });
        harness.run_steps(4);
        snapshots.add(harness.try_snapshot("plugin_convert_form"));
        drop(harness);

        let plugins = PluginsView {
            plugins: vec![PluginView {
                id: "io.github.leinnan.git".into(),
                name: "Git".into(),
                version: "1.0.0".into(),
                author: "Leinnan".into(),
                description: "Branch, changes and the usual commands for the folder you're in."
                    .into(),
                bundled: true,
                enabled: true,
                needs_approval: false,
                status: "Running".into(),
                permissions: vec!["Read files".into(), "Run git".into()],
                errors: Vec::new(),
                actions: vec!["Pull".into(), "Push".into(), "Commit…".into()],
                shortcuts: vec![PluginShortcutSetting {
                    action: "io.github.leinnan.git.commit".into(),
                    title: "Commit…".into(),
                    text: String::new(),
                    note: String::new(),
                }],
                ffmpeg: String::new(),
                ffmpeg_path: String::new(),
            }],
            broken: Vec::new(),
            folder: Some("/virtual/DirFleet/plugins".into()),
        };
        let mut events = Vec::new();
        let mut harness = snapshot_harness(egui::vec2(640.0, 900.0), move |ui| {
            settings_ui(ui, &plugins, &mut events);
        });
        harness.run_steps(4);
        snapshots.add(harness.try_snapshot("plugin_settings"));
        snapshots.unwrap();
    }

    #[test]
    fn plugin_table_snapshot() {
        let _guard = egui_mev_test::snapshot_lock();
        let results = usage_results(false);
        let mut events = Vec::new();
        let mut harness = snapshot_harness(egui::vec2(640.0, 180.0), move |ui| {
            table_ui(ui, &results, &mut events);
        });
        harness.run_steps(4);
        harness.snapshot("plugin_table");
    }

    /// The confirmation before a folder is removed.
    #[test]
    fn plugin_remove_confirmation_snapshot() {
        let _guard = egui_mev_test::snapshot_lock();
        let confirmation = form(
            "Remove slavic_castles?",
            vec![
                info("This whole folder and everything in it:"),
                FormFieldView {
                    paths: vec![FormPathView {
                        path: "/Users/test/Documents/GAMES/slavic_castles".into(),
                        size: "341 GB".into(),
                    }],
                    ..field("", FormFieldKind::Paths, "")
                },
                info(
                    "It has a git repository: unpushed commits and uncommitted changes go with it.",
                ),
                options(
                    "how",
                    FormFieldKind::Radio,
                    "How",
                    "delete",
                    &[("trash", "Move to Trash"), ("delete", "Delete permanently")],
                ),
            ],
            "Delete 341 GB",
            true,
        );
        let mut events = Vec::new();
        let mut harness = snapshot_harness(egui::vec2(520.0, 260.0), move |ui| {
            form_ui(ui, &confirmation, &mut events);
        });
        harness.run_steps(4);
        harness.snapshot("plugin_remove_confirmation");
    }

    /// The results dialog during a scan, with a row being cleared, one
    /// waiting and one failed, at the default width and in a narrow window;
    /// and done.
    #[test]
    fn results_dialog_snapshots() {
        let _guard = egui_mev_test::snapshot_lock();
        let mut snapshots = egui_kittest::SnapshotResults::new();
        for (name, size, running) in [
            ("plugin_results_busy", egui::vec2(1100.0, 720.0), true),
            ("plugin_results_narrow", egui::vec2(620.0, 520.0), true),
            ("plugin_results_dialog", egui::vec2(1000.0, 700.0), false),
        ] {
            let results = usage_results(running);
            let mut events = Vec::new();
            // In its dialog, as the app shows it.
            let mut harness = egui_kittest::Harness::builder()
                .with_options(egui_mev_test::snapshot_options())
                .with_size(size)
                .build_ui(move |ui| {
                    let ctx = ui.ctx().clone();
                    let id = egui::Id::unique("fonts_set");
                    if !ctx.data(|data| data.get_temp::<bool>(id).unwrap_or(false)) {
                        app_ui::configure_test(&ctx, false);
                        ctx.data_mut(|data| data.insert_temp(id, true));
                        return;
                    }
                    egui::Modal::new(egui::Id::unique("plugin_results"))
                        .frame(app_ui::dialog_frame(&ctx))
                        .show(&ctx, |ui| {
                            ui.set_width((ctx.content_rect().width() - 64.0).clamp(480.0, 980.0));
                            results_ui(ui, &results, &mut events);
                        });
                });
            harness.run_steps(12);
            snapshots.add(harness.try_snapshot(name));
        }
        snapshots.unwrap();
    }
}
