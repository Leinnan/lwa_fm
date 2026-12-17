//! The "Choose thumbnail" dialog, as the core keeps it
//! (`ViewModel::thumbnail_picker`): a large preview of the selected frame
//! next to a contact sheet of the video's frames in time order, with a `+`
//! between any two of them to look closer. The core extracts the frames one
//! at a time and makes the chosen one the video's thumbnail; this draws them
//! and sends it what the user does.
use std::path::Path;

use dirfleet_core::app::{Event, PickerFrameView, PickerGapView, ThumbnailPickerView};
use egui::{Color32, Context, Key, Modifiers, Rect, RichText, Sense, Stroke, StrokeKind, Ui, Vec2};

use super::App;
use super::assets::AssetManager;
use super::commands::{ActionToPerform, ModalWindow};
use super::file_ops::escape_pressed;
use super::ui::{DialogButton, Palette, dialog_buttons, dialog_frame};

/// What egui keeps of the open dialog; the rest is the core's.
pub struct ThumbnailPicker {
    /// The selection moved by keyboard: the contact sheet must follow it.
    reveal_selected: bool,
    /// How many frames the contact sheet last fit in a row.
    columns: usize,
}

/// Narrowest a frame on the contact sheet gets.
const MIN_CELL_WIDTH: f32 = 128.0;
/// Room for the `+` between two frames.
const GUTTER: f32 = 22.0;
/// Below this the large preview goes above the contact sheet.
const TWO_PANES_FROM: f32 = 640.0;
const CORNER: f32 = 4.0;

/// `size` scaled to fit in `area`, centered.
fn letterbox(area: Rect, size: Vec2) -> Rect {
    let scale = (area.width() / size.x).min(area.height() / size.y);
    Rect::from_center_size(area.center(), size * scale)
}

/// Draws the frame image `file` into `area`; a spinner while it is decoded
/// or extracted.
fn paint_frame(ui: &Ui, assets: &mut AssetManager, area: Rect, file: &str, spinner: f32) {
    match assets.request_file_texture(file) {
        Some(texture) => {
            egui::Image::new(&texture)
                .corner_radius(CORNER)
                .paint_at(ui, letterbox(area, texture.resolution_vec2()));
        }
        None => paint_spinner(ui, area, spinner),
    }
}

/// A spinner in the middle of `area` that leaves the layout alone.
fn paint_spinner(ui: &Ui, area: Rect, size: f32) {
    ui.ctx().request_repaint();
    egui::Spinner::new()
        .size(size)
        .paint_at(ui, Rect::from_center_size(area.center(), Vec2::splat(size)));
}

/// A small label over a corner of a frame.
fn paint_badge(ui: &Ui, area: Rect, text: &str) {
    // Light on dark, whatever the frame underneath looks like.
    let (fill, color) = (Color32::from_black_alpha(190), Color32::WHITE);
    let font = egui::TextStyle::Small.resolve(ui.style());
    let galley = ui.painter().layout_no_wrap(text.to_owned(), font, color);
    let rect = Rect::from_min_size(
        area.min + Vec2::splat(4.0),
        galley.size() + Vec2::new(8.0, 2.0),
    );
    ui.painter().rect_filled(rect, CORNER, fill);
    ui.painter()
        .galley(rect.min + Vec2::new(4.0, 1.0), galley, color);
}

const fn fill(gap: &PickerGapView) -> Event {
    Event::FillPickerGap {
        from: gap.from,
        to: gap.to,
    }
}

impl ThumbnailPicker {
    /// The keys of the dialog: arrows walk the finished frames, Enter uses
    /// the selected one.
    fn handle_keys(&mut self, ctx: &Context, view: &ThumbnailPickerView, events: &mut Vec<Event>) {
        let pressed = |key| ctx.input_mut(|input| input.consume_key(Modifiers::NONE, key));
        let row = u32::try_from(self.columns).unwrap_or(1);
        for (key, forward, steps) in [
            (Key::ArrowLeft, false, 1),
            (Key::ArrowRight, true, 1),
            (Key::ArrowUp, false, row),
            (Key::ArrowDown, true, row),
        ] {
            if pressed(key) {
                events.push(Event::StepPickerFrame { forward, steps });
                self.reveal_selected = true;
            }
        }
        // Enter on a focused button belongs to that button.
        let button_focused = ctx.memory(|memory| memory.focused().is_some());
        if !button_focused && view.can_apply && pressed(Key::Enter) {
            events.push(Event::UsePickerFrame);
        }
    }

    fn large_preview(
        &mut self,
        ui: &mut Ui,
        assets: &mut AssetManager,
        view: &ThumbnailPickerView,
        width: f32,
        events: &mut Vec<Event>,
    ) {
        let palette = Palette::of(ui);
        let (area, _) =
            ui.allocate_exact_size(Vec2::new(width, width * 9.0 / 16.0), Sense::hover());
        ui.painter().rect_filled(area, CORNER, palette.card_bg);
        ui.painter().rect_stroke(
            area,
            CORNER,
            Stroke::new(1.0, palette.border),
            StrokeKind::Inside,
        );
        if !view.preview_label.is_empty() {
            paint_frame(ui, assets, area, &view.preview_image, 24.0);
        }
        ui.add_space(6.0);
        if view.preview_label.is_empty() {
            return;
        }
        ui.horizontal(|ui| {
            ui.label(RichText::new(&view.preview_label).heading());
            if !view.preview_badge.is_empty() {
                ui.weak(&view.preview_badge);
            }
        });
        ui.horizontal(|ui| {
            for (label, enabled, forward) in [
                ("‹ Previous", view.previous, false),
                ("Next ›", view.next, true),
            ] {
                if ui.add_enabled(enabled, egui::Button::new(label)).clicked() {
                    events.push(Event::StepPickerFrame { forward, steps: 1 });
                    self.reveal_selected = true;
                }
            }
        });
        ui.add_space(4.0);
        ui.horizontal(|ui| {
            ui.weak("More frames:");
            for (label, gap) in [
                ("‹ Before", &view.more_before),
                ("After ›", &view.more_after),
            ] {
                let response = ui.add_enabled(gap.is_some(), egui::Button::new(label));
                let response = match gap {
                    Some(gap) => response.on_hover_text(&gap.tooltip),
                    None => response,
                };
                if response.clicked()
                    && let Some(gap) = gap
                {
                    events.push(fill(gap));
                }
            }
        });
    }

    fn contact_sheet(
        &mut self,
        ui: &mut Ui,
        assets: &mut AssetManager,
        view: &ThumbnailPickerView,
        height: f32,
        events: &mut Vec<Event>,
    ) {
        egui::ScrollArea::vertical()
            .id_salt("thumbnail_picker_sheet")
            .max_height(height)
            .auto_shrink([false, false])
            .show(ui, |ui| {
                let available = ui.available_width() - 8.0;
                let columns = (((available + GUTTER) / (MIN_CELL_WIDTH + GUTTER)) as usize).max(1);
                self.columns = columns;
                let cell_width = available / columns as f32 - GUTTER;
                let image_size = Vec2::new(cell_width, cell_width * 9.0 / 16.0);
                ui.spacing_mut().item_spacing = Vec2::new(0.0, 8.0);
                for cells in view.frames.chunks(columns) {
                    ui.horizontal_top(|ui| {
                        for frame in cells {
                            self.cell(ui, assets, frame, image_size, events);
                            gap_button(ui, frame.gap_after.as_ref(), image_size.y, events);
                        }
                    });
                }
            });
    }

    fn cell(
        &mut self,
        ui: &mut Ui,
        assets: &mut AssetManager,
        frame: &PickerFrameView,
        image_size: Vec2,
        events: &mut Vec<Event>,
    ) {
        let palette = Palette::of(ui);
        let line = ui.text_style_height(&egui::TextStyle::Small) + 2.0;
        let ready = !frame.image.is_empty();
        let sense = if ready {
            Sense::click()
        } else {
            Sense::hover()
        };
        let (rect, response) = ui.allocate_exact_size(image_size + Vec2::new(0.0, line), sense);
        response.widget_info(|| {
            egui::WidgetInfo::labeled(
                egui::Role::Button,
                true,
                format!("Frame at {}", frame.label),
            )
        });
        let image = Rect::from_min_size(rect.min, image_size);
        ui.painter().rect_filled(image, CORNER, palette.card_bg);
        if ready {
            paint_frame(ui, assets, image, &frame.image, 16.0);
        }
        if !frame.badge.is_empty() {
            paint_badge(ui, image, &frame.badge);
        }
        let accent = ui.visuals().selection.bg_fill;
        let outline = if frame.selected {
            Some(Stroke::new(2.0, accent))
        } else if response.hovered() {
            Some(Stroke::new(1.0, palette.text_weak))
        } else {
            None
        };
        if let Some(outline) = outline {
            ui.painter()
                .rect_stroke(image, CORNER, outline, StrokeKind::Outside);
        }
        ui.painter().text(
            egui::pos2(image.center().x, image.bottom() + 2.0),
            egui::Align2::CENTER_TOP,
            &frame.label,
            egui::TextStyle::Small.resolve(ui.style()),
            palette.text_weak,
        );
        if response.clicked() {
            events.push(Event::SelectPickerFrame { at_ms: frame.at_ms });
        }
        if response.double_clicked() {
            events.push(Event::SelectPickerFrame { at_ms: frame.at_ms });
            events.push(Event::UsePickerFrame);
        }
        if frame.selected && self.reveal_selected {
            ui.scroll_to_rect(rect, None);
            self.reveal_selected = false;
        }
    }
}

/// The `+` after a frame, always taking up its room so that the frames stay
/// put. It is also there at the end of a row, where no next frame is in sight.
fn gap_button(ui: &mut Ui, gap: Option<&PickerGapView>, height: f32, events: &mut Vec<Event>) {
    let size = Vec2::new(GUTTER, height);
    let Some(gap) = gap else {
        ui.allocate_exact_size(size, Sense::hover());
        return;
    };
    let (rect, response) = ui.allocate_exact_size(size, Sense::click());
    response
        .widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, true, gap.tooltip.clone()));
    let palette = Palette::of(ui);
    let color: Color32 = if response.hovered() {
        ui.visuals().strong_text_color()
    } else {
        palette.text_weak.gamma_multiply(0.5)
    };
    let center = rect.center();
    if response.hovered() {
        ui.painter()
            .circle_filled(center, 9.0, ui.visuals().widgets.hovered.bg_fill);
    }
    let stroke = Stroke::new(1.5, color);
    let arm = 4.0;
    ui.painter()
        .hline((center.x - arm)..=(center.x + arm), center.y, stroke);
    ui.painter()
        .vline(center.x, (center.y - arm)..=(center.y + arm), stroke);
    if response.on_hover_text(&gap.tooltip).clicked() {
        events.push(fill(gap));
    }
}

/// The line above the buttons: how far along it is and what went wrong.
fn status_line(ui: &mut Ui, view: &ThumbnailPickerView) {
    ui.horizontal(|ui| {
        if !view.status.is_empty() {
            ui.spinner();
            ui.weak(&view.status);
        }
        if !view.failed.is_empty() {
            ui.weak(&view.failed);
        }
        if view.at_limit {
            ui.weak("Frame limit reached: close the dialog to start over");
        }
    });
}

impl App {
    /// The active tab's row showing `path`, as the core numbers it.
    fn core_row_of(&mut self, path: &Path) -> Option<(u32, u32)> {
        let tab = self.tabs.get_current_tab()?;
        let row = (0..tab.rows.order.len()).find(|&row| {
            tab.entry_at(row)
                .is_some_and(|entry| entry.get_path() == path)
        })?;
        Some((tab.id.number(), u32::try_from(row).ok()?))
    }

    /// Opens the dialog for the video at `path` in the active tab.
    pub(super) fn open_thumbnail_picker(&mut self, path: &Path) {
        let Some((tab, row)) = self.core_row_of(path) else {
            return;
        };
        self.tabs.send_to_core(Event::SelectThumbnail { tab, row });
        if self.tabs.core_view().thumbnail_picker.is_some() {
            self.thumbnail_picker = Some(ThumbnailPicker {
                reveal_selected: true,
                columns: 1,
            });
            self.display_modal = Some(ModalWindow::SelectThumbnail);
        }
    }

    /// The video at `path` in the active tab goes back to its default
    /// thumbnail.
    pub(super) fn reset_thumbnail(&mut self, path: &Path) {
        if let Some((tab, row)) = self.core_row_of(path) {
            self.tabs.send_to_core(Event::ResetThumbnail { tab, row });
        }
    }

    /// Another dialog took the picker's place: the core closes it too.
    pub(super) fn drop_thumbnail_picker(&mut self) {
        if self.thumbnail_picker.take().is_some()
            && self.tabs.core_view().thumbnail_picker.is_some()
        {
            self.tabs.send_to_core(Event::ClosePicker);
        }
    }

    fn close_thumbnail_picker(&mut self, ctx: &egui::Context) {
        self.thumbnail_picker = None;
        ActionToPerform::CloseActiveModalWindow.schedule(ctx);
    }

    /// Draws `ModalWindow::SelectThumbnail`.
    pub(super) fn select_thumbnail_ui(&mut self, ctx: &Context) {
        // The core closed it (a frame was used, or reset).
        let Some(view) = self.tabs.core_view().thumbnail_picker.clone() else {
            self.close_thumbnail_picker(ctx);
            return;
        };
        let Some(picker) = self.thumbnail_picker.as_mut() else {
            self.display_modal = None;
            return;
        };
        let assets = &mut self.assets;
        let mut events = Vec::new();
        picker.handle_keys(ctx, &view, &mut events);
        let modal = egui::Modal::new(egui::Id::unique(ModalWindow::SelectThumbnail))
            .frame(dialog_frame(ctx))
            .show(ctx, |ui| {
                let content = ctx.content_rect();
                let width = (content.width() - 64.0).clamp(320.0, 960.0);
                let height = (content.height() - 96.0).clamp(280.0, 640.0);
                ui.set_width(width);
                ui.horizontal(|ui| {
                    ui.heading("Choose thumbnail");
                    ui.add(egui::Label::new(RichText::new(&view.name).weak()).truncate());
                    if !view.duration.is_empty() {
                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                            ui.weak(&view.duration);
                        });
                    }
                });
                ui.add_space(8.0);
                if view.error.is_empty() {
                    // Heading, status line and buttons take what's left.
                    let body = height - 96.0;
                    if width >= TWO_PANES_FROM {
                        let preview_width = width * 0.48;
                        ui.horizontal_top(|ui| {
                            ui.allocate_ui_with_layout(
                                Vec2::new(preview_width, body),
                                egui::Layout::top_down(egui::Align::Min),
                                |ui| {
                                    ui.set_min_height(body);
                                    picker.large_preview(
                                        ui,
                                        assets,
                                        &view,
                                        preview_width,
                                        &mut events,
                                    );
                                },
                            );
                            ui.add_space(12.0);
                            ui.vertical(|ui| {
                                picker.contact_sheet(ui, assets, &view, body, &mut events);
                            });
                        });
                    } else {
                        let preview_width = width.min(body * 0.75);
                        picker.large_preview(ui, assets, &view, preview_width, &mut events);
                        ui.add_space(8.0);
                        let sheet = (body - preview_width * 9.0 / 16.0 - 96.0).max(120.0);
                        picker.contact_sheet(ui, assets, &view, sheet, &mut events);
                    }
                } else {
                    ui.label(&view.error);
                }
                ui.add_space(8.0);
                status_line(ui, &view);
                ui.add_space(4.0);
                match dialog_buttons(
                    ui,
                    false,
                    &[
                        DialogButton::primary("Use frame").enabled(view.can_apply),
                        DialogButton::plain("Reset to default").enabled(view.can_reset),
                        DialogButton::plain("Cancel"),
                    ],
                ) {
                    Some(0) => events.push(Event::UsePickerFrame),
                    Some(1) => events.push(Event::ResetPickerFrame),
                    Some(_) => events.push(Event::ClosePicker),
                    None => {}
                }
            });
        if modal.should_close() || escape_pressed(ctx) {
            events.push(Event::ClosePicker);
        }
        for event in events {
            self.tabs.send_to_core(event);
        }
        if self.tabs.core_view().thumbnail_picker.is_none() {
            self.close_thumbnail_picker(ctx);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn letterbox_keeps_the_aspect_ratio_and_centers() {
        let area = Rect::from_min_size(egui::pos2(0.0, 0.0), Vec2::new(160.0, 90.0));
        let portrait = letterbox(area, Vec2::new(90.0, 160.0));
        assert!((portrait.height() - 90.0).abs() < 0.01);
        assert!((portrait.width() - 50.625).abs() < 0.01);
        assert!((portrait.center().x - 80.0).abs() < 0.01);
    }
}
