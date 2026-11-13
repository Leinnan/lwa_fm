//! Tags, as the core keeps them: their colours, the item menu's Tags
//! submenu, the dots on list rows and the sidebar's Tags block.
use dirfleet_core::app::{Event, TagColor, TagView};
use egui::{Color32, Ui};

use super::App;
use super::commands::ActionToPerform;

fn send(event: Event) {
    ActionToPerform::CoreEvent(Box::new(event)).schedule();
}

/// The colour a tag is drawn in.
pub const fn tag_color(color: TagColor) -> Color32 {
    match color {
        TagColor::Red => Color32::from_rgb(0xE5, 0x48, 0x4D),
        TagColor::Orange => Color32::from_rgb(0xF7, 0x8C, 0x2E),
        TagColor::Yellow => Color32::from_rgb(0xF2, 0xC9, 0x1B),
        TagColor::Green => Color32::from_rgb(0x46, 0xA7, 0x58),
        TagColor::Blue => Color32::from_rgb(0x3A, 0x84, 0xF5),
        TagColor::Purple => Color32::from_rgb(0xA4, 0x5D, 0xD8),
        TagColor::Gray => Color32::from_rgb(0x8E, 0x8E, 0x93),
    }
}

/// Up to three dots at the right of `rect`, one per tag colour.
pub fn paint_tag_dots(ui: &Ui, rect: egui::Rect, colors: &[TagColor]) {
    const RADIUS: f32 = 4.0;
    let painter = ui.painter_at(rect);
    for (index, &color) in colors.iter().take(3).enumerate() {
        // Each dot one width and a gap left of the one before.
        const STEP: f32 = RADIUS * 2.0 + 2.0;
        let x = (index as f32).mul_add(-STEP, rect.right() - RADIUS - 2.0);
        painter.circle_filled(egui::pos2(x, rect.center().y), RADIUS, tag_color(color));
        painter.circle_stroke(
            egui::pos2(x, rect.center().y),
            RADIUS,
            egui::Stroke::new(1.0, ui.visuals().panel_fill),
        );
    }
}

/// The Tags submenu of the item menu: each tag, ticked when every selected
/// item has it, and a way to take them all away.
pub fn tags_menu(ui: &mut Ui, tab: u32, tags: &[TagView], selected: &[u32]) {
    if tags.is_empty() {
        return;
    }
    ui.menu_button("Tags", |ui| {
        for tag in tags {
            let mut on = selected.contains(&tag.id);
            let text = egui::RichText::new(&tag.name);
            if ui
                .checkbox(&mut on, text.color(tag_color(tag.color)))
                .clicked()
            {
                send(Event::SetTag {
                    tab,
                    tag: tag.id,
                    on,
                });
                ui.close();
            }
        }
        if !selected.is_empty() {
            ui.separator();
            if ui.button("Remove all tags").clicked() {
                send(Event::ClearTags { tab });
                ui.close();
            }
        }
    });
}

impl App {
    /// The sidebar's Tags: each tag some item has, which opens a tab of
    /// its items wherever they are.
    pub(crate) fn tags_sidebar(&mut self, ui: &mut Ui) {
        let view = self.tabs.core_view();
        if !view.settings.show_tags {
            return;
        }
        let tags: Vec<TagView> = view
            .tags
            .iter()
            .filter(|tag| tag.count > 0)
            .cloned()
            .collect();
        if tags.is_empty() {
            return;
        }
        let shown = self
            .tabs
            .get_current_tab()
            .and_then(|tab| tab.results.as_ref()?.tag.as_ref().map(|place| place.id));
        let Some(tab) = self.tabs.get_current_index() else {
            return;
        };
        super::ui::section(ui, "Tags");
        for tag in tags {
            let response = super::ui::nav_row(
                ui,
                lucide_icons::Icon::Tag,
                &format!("{} ({})", tag.name, tag.count),
                shown == Some(tag.id),
                egui::Sense::click(),
            );
            let dot = egui::Rect::from_center_size(
                egui::pos2(response.rect.right() - 12.0, response.rect.center().y),
                egui::vec2(10.0, 10.0),
            );
            ui.painter()
                .circle_filled(dot.center(), 4.0, tag_color(tag.color));
            if response.clicked() {
                send(Event::OpenTag {
                    tab: tab.number(),
                    tag: tag.id,
                });
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::app::commands::COMMANDS_QUEUE;
    use crate::app::dock::{TabData, Workspace};
    use egui::Context;

    fn run(app: &mut App, ctx: &Context, what: &str, done: &dyn Fn(&mut App) -> bool) {
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(60);
        while !done(app) {
            assert!(std::time::Instant::now() < deadline, "never {what}");
            std::thread::sleep(std::time::Duration::from_millis(5));
            app.drain_command_queue(ctx);
        }
    }

    #[allow(
        clippy::too_many_lines,
        reason = "one item's tag, from given to renamed"
    )]
    #[test]
    fn items_are_tagged_shown_with_their_colour_opened_by_tag_and_found_by_it() {
        let _guard = egui_mev_test::snapshot_lock();
        while COMMANDS_QUEUE.pop().is_some() {}
        // Resolved: tags of an item reached through a symlinked folder (as
        // macOS's /var is) are not found again (dirfleet_effects' tags).
        let here = std::env::temp_dir()
            .canonicalize()
            .expect("temp dir")
            .join(format!("dirfleet_tags_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&here);
        std::fs::create_dir_all(&here).expect("creates");
        for name in ["a.txt", "b.txt"] {
            std::fs::write(here.join(name), name).expect("writes");
        }
        let mut app = App {
            tabs: Workspace::from_tabs(vec![TabData::from_path(&here)]),
            ..Default::default()
        };
        let ctx = Context::default();
        run(&mut app, &ctx, "listed", &|app| {
            app.tabs
                .get_current_tab()
                .is_some_and(|tab| tab.visible_entries.len() == 2)
        });
        let id = app.tabs.get_current_index().expect("tab");
        let row_of = |app: &mut App, name: &str| {
            let tab = app.tabs.get_tab_by_id(id).expect("tab");
            (0..2).find(|&row| tab.entry_at(row).is_some_and(|e| e.file_name == name))
        };
        let a = row_of(&mut app, "a.txt");
        let tab = app.tabs.get_tab_by_id(id).expect("tab");
        tab.selection.set_rows(a);
        tab.view.row_pitch = 20.0;
        tab.view.viewport_height = 200.0;
        app.drain_command_queue(&ctx);
        let red = app.tabs.core_view().tags[0].clone();

        // As the item menu's Tags submenu does.
        ActionToPerform::CoreEvent(Box::new(Event::SetTag {
            tab: id.number(),
            tag: red.id,
            on: true,
        }))
        .schedule();
        run(&mut app, &ctx, "tagged", &|app| {
            app.tabs.core_view().tags[0].count == 1
                && app
                    .tabs
                    .core_cells
                    .get(&id)
                    .is_some_and(|cells| cells.selection_tags == [red.id])
        });
        let entry = {
            let tab = app.tabs.get_tab_by_id(id).expect("tab");
            tab.visible_entries[a.expect("a.txt")]
        };
        run(&mut app, &ctx, "dotted", &|app| {
            app.tabs.core_cells[&id]
                .rows
                .get(&entry)
                .is_some_and(|row| row.tags == [red.color])
        });

        // Found by a tag chip.
        assert!(app.tabs.set_core_search(
            id,
            Some(crate::app::Search {
                chips: vec![dirfleet_core::search::Chip::Tag(red.name.to_uppercase())],
                ..crate::app::Search::default()
            })
        ));
        run(&mut app, &ctx, "found", &|app| {
            app.tabs.get_tab_by_id(id).is_some_and(|tab| {
                tab.visible_entries.len() == 1
                    && tab.entry_at(0).is_some_and(|e| e.file_name == "a.txt")
            })
        });

        // As the sidebar's Tags do: a tab of the tag's items.
        app.tabs.send_to_core(Event::OpenTag {
            tab: id.number(),
            tag: red.id,
        });
        run(&mut app, &ctx, "opened", &|app| {
            app.tabs.tabs().any(|tab| {
                tab.results
                    .as_ref()
                    .and_then(|results| results.tag.as_ref())
                    .is_some_and(|place| place.id == red.id)
                    && tab.visible_entries.len() == 1
            })
        });

        // Renamed in the app, the item keeps its tag.
        app.submit_file_op(
            &ctx,
            crate::fileops::FileOp::Rename {
                from: here.join("a.txt"),
                to: here.join("renamed.txt"),
            },
            crate::app::file_ops::AfterOp::Nothing,
        );
        run(&mut app, &ctx, "renamed", &|_| {
            here.join("renamed.txt").is_file()
        });
        app.tabs.send_to_core(Event::OpenTag {
            tab: id.number(),
            tag: red.id,
        });
        run(&mut app, &ctx, "followed", &|app| {
            app.tabs.tabs().any(|tab| {
                tab.results
                    .as_ref()
                    .and_then(|results| results.tag.as_ref())
                    .is_some_and(|place| place.id == red.id && place.missing == 0)
                    && tab.visible_entries.len() == 1
                    && tab
                        .entry_at(0)
                        .is_some_and(|e| e.file_name == "renamed.txt")
            })
        });
        let _ = std::fs::remove_dir_all(&here);
        while COMMANDS_QUEUE.pop().is_some() {}
    }

    #[test]
    fn the_tags_menu_gives_takes_and_clears() {
        use egui_kittest::{Harness, kittest::Queryable as _};
        let _guard = egui_mev_test::snapshot_lock();
        while COMMANDS_QUEUE.pop().is_some() {}
        let tag = |id, name: &str| TagView {
            id,
            name: name.into(),
            color: TagColor::Red,
            count: 1,
        };
        let tags = vec![tag(1, "Work"), tag(2, "Home")];
        let mut harness = Harness::builder()
            .with_size(egui::vec2(400.0, 300.0))
            .build_ui(move |ui| {
                crate::app::ui::configure_test(ui.ctx(), false);
                ui.menu_button("Open", |ui| tags_menu(ui, 5, &tags, &[2]));
            });
        let pick = |harness: &mut Harness<'_>, label: &str| {
            harness.get_by_label("Open").click();
            harness.run();
            harness.get_by_label("Tags").hover();
            harness.run();
            harness.get_by_label_contains(label).click();
            harness.run();
        };
        pick(&mut harness, "Work");
        pick(&mut harness, "Home");
        pick(&mut harness, "Remove all tags");
        let mut sent = Vec::new();
        while let Some(action) = COMMANDS_QUEUE.pop() {
            if let ActionToPerform::CoreEvent(event) = action {
                sent.push(*event);
            }
        }
        assert_eq!(
            sent,
            [
                Event::SetTag {
                    tab: 5,
                    tag: 1,
                    on: true
                },
                Event::SetTag {
                    tab: 5,
                    tag: 2,
                    on: false
                },
                Event::ClearTags { tab: 5 },
            ]
        );
    }
}
