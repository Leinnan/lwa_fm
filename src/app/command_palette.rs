//! The command palette: egui draws the core's [`PaletteView`] (what it offers
//! for the typed text, ranked) and runs the item chosen, as the Mac app does.

use dirfleet_core::app::{Event, PaletteItem, PaletteTarget, PaletteView};
use egui::{
    Atom, Button, Context, Frame, Id, Key, Margin, Modal, Modifiers, RichText, ScrollArea, Vec2,
};
use egui_mev_theme::{Metrics, Palette};
use egui_mev_widgets::search_field;

/// Narrowest and widest the palette gets (px).
const WIDTH: (f32, f32) = (300.0, 460.0);
/// Room for everything around the list (px).
const CHROME_HEIGHT: f32 = 180.0;

/// What the palette widget keeps between frames; the text and the items are
/// the core's.
#[derive(Default, Debug, Clone)]
pub struct CommandPalette {
    /// The row Up and Down move, in the core's items.
    selected: usize,
    /// The text field asked for focus since the palette opened.
    focused: bool,
}

/// What the palette did this frame.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PaletteOutcome {
    Open,
    /// The text changed: the core offers what matches it.
    Typed(String),
    Chosen(PaletteTarget),
    Closed,
}

impl CommandPalette {
    /// Starts over for a palette just opened.
    pub fn reset(&mut self) {
        *self = Self::default();
    }

    /// Draws `view`. Up, Down and Enter belong to it while it is open.
    pub fn ui(&mut self, ctx: &Context, view: &PaletteView) -> PaletteOutcome {
        let consume = |key| ctx.input_mut(|input| input.consume_key(Modifiers::NONE, key));
        let down = consume(Key::ArrowDown);
        let up = consume(Key::ArrowUp);
        let enter = consume(Key::Enter);

        let p = Palette::of_ctx(ctx);
        let m = Metrics::of_ctx(ctx);
        let frame = Frame::window(&ctx.global_style())
            .fill(p.window_bg)
            .inner_margin(Margin::same(m.card_padding + 6));
        let mut outcome = PaletteOutcome::Open;
        let modal = Modal::new(Id::unique("dirfleet_command_palette"))
            .frame(frame)
            .show(ctx, |ui| {
                ui.set_width((ctx.content_rect().width() - 64.0).clamp(WIDTH.0, WIDTH.1));
                ui.label(
                    RichText::new("Commands")
                        .size(m.subtitle)
                        .strong()
                        .color(p.text),
                );
                ui.add_space(m.card_gap);
                let mut text = view.text.clone();
                let edit = search_field(ui, &mut text, "Type a command or folder");
                if edit.changed() {
                    self.selected = 0;
                    outcome = PaletteOutcome::Typed(text);
                }
                if !self.focused {
                    edit.request_focus();
                    self.focused = true;
                }
                ui.separator();
                if view.items.is_empty() {
                    ui.label(RichText::new("No matches").color(p.text_weak));
                } else {
                    let last = view.items.len() - 1;
                    self.selected = self.selected.min(last);
                    if down {
                        self.selected = (self.selected + 1).min(last);
                    }
                    if up {
                        self.selected = self.selected.saturating_sub(1);
                    }
                    ScrollArea::vertical()
                        .max_height((ctx.content_rect().height() - CHROME_HEIGHT).max(m.row_height))
                        .show(ui, |ui| {
                            for (row, item) in view.items.iter().enumerate() {
                                let response = item_row(ui, item, row == self.selected, &p, &m);
                                if response.clicked() {
                                    outcome = PaletteOutcome::Chosen(item.target.clone());
                                }
                                if row == self.selected && (up || down) {
                                    response.scroll_to_me(None);
                                }
                            }
                        });
                    if enter && let Some(item) = view.items.get(self.selected) {
                        outcome = PaletteOutcome::Chosen(item.target.clone());
                    }
                }
                ui.separator();
                ui.label(
                    RichText::new("Up/Down to choose · Enter to run · Esc to close")
                        .size(m.caption)
                        .color(p.text_weak),
                );
            });
        if outcome == PaletteOutcome::Open && modal.should_close() {
            return PaletteOutcome::Closed;
        }
        outcome
    }
}

/// One item: its title, and where it comes from (a shortcut, "Favorite")
/// on the right.
fn item_row(
    ui: &mut egui::Ui,
    item: &PaletteItem,
    selected: bool,
    p: &Palette,
    m: &Metrics,
) -> egui::Response {
    // egui's selected text is the accent on an accent fill.
    let name = RichText::new(item.title.as_str()).color(p.text);
    let button =
        Button::selectable(selected, name).min_size(Vec2::new(ui.available_width(), m.row_height));
    let button = if item.detail.is_empty() {
        // Keeps the name on the left, like the others.
        button.right_text(Atom::grow())
    } else if selected {
        button.right_text(RichText::new(item.detail.as_str()).color(p.text))
    } else {
        button.shortcut_text(item.detail.as_str())
    };
    ui.add(button)
}

impl super::App {
    /// Opens the core's palette.
    pub(crate) fn open_palette(&mut self) {
        self.command_palette.reset();
        self.tabs.send_to_core(Event::SetPaletteText {
            text: String::new(),
        });
        self.display_modal = Some(super::commands::ModalWindow::Commands);
    }

    /// Draws the palette while the core has it open, and runs what is chosen.
    pub(crate) fn palette_ui(&mut self, ctx: &Context) {
        let Some(mut view) = self.tabs.core_view().palette.clone() else {
            self.display_modal = None;
            return;
        };
        // Commands show their shortcuts as egui writes them on this system.
        for item in &mut view.items {
            if let PaletteTarget::Command(id) = item.target {
                item.detail = super::keymap::Command::from_core(id)
                    .and_then(|command| super::keymap::shortcut_text(ctx, command))
                    .unwrap_or_default();
            }
        }
        match self.command_palette.ui(ctx, &view) {
            PaletteOutcome::Open => {}
            PaletteOutcome::Typed(text) => self.tabs.send_to_core(Event::SetPaletteText { text }),
            PaletteOutcome::Closed => {
                self.tabs.send_to_core(Event::ClosePalette);
                self.display_modal = None;
            }
            PaletteOutcome::Chosen(target) => {
                // Closed first: what runs may open a dialog of its own.
                self.tabs.send_to_core(Event::ClosePalette);
                self.display_modal = None;
                self.run_palette_target(ctx, target);
            }
        }
    }

    pub(super) fn run_palette_target(&mut self, ctx: &Context, target: PaletteTarget) {
        let Some(tab) = self.tabs.get_current_index() else {
            return;
        };
        let tab = tab.number();
        match target {
            PaletteTarget::Command(id) => self.run_core_id(ctx, id),
            PaletteTarget::Folder(path) => self.tabs.send_to_core(Event::Navigate { tab, path }),
            PaletteTarget::SavedSearch(id) => {
                self.tabs.send_to_core(Event::RunSavedSearch { tab, id });
            }
            PaletteTarget::PluginAction(action) => {
                self.tabs
                    .send_to_core(Event::RunPluginAction { tab, action });
            }
        }
    }
}
