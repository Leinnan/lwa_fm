//! The bar over a tab of what a scan found: duplicates, or two folders
//! compared. Drawn from the core's `ResultsView`; its buttons are the
//! core's events.
use dirfleet_core::app::{CompareView, ConflictChoice, Event, Keep, ResultsView};
use egui::Ui;

use crate::app::commands::ActionToPerform;
use crate::app::dock::TabId;

fn send(ctx: &egui::Context, event: Event) {
    ActionToPerform::CoreEvent(Box::new(event)).schedule(ctx);
}

/// Draws the bar for tab `tab`.
pub fn results_bar(ui: &mut Ui, tab: TabId, results: &ResultsView) {
    let tab = tab.number();
    egui::Frame::new()
        .inner_margin(egui::Margin::symmetric(8, 6))
        .show(ui, |ui| {
            ui.horizontal_wrapped(|ui| {
                ui.strong(&results.title);
                if results.running {
                    ui.spinner();
                    ui.weak(&results.progress);
                    if ui.small_button("Stop").clicked() {
                        send(ui.ctx(), Event::StopResults { tab });
                    }
                } else {
                    ui.weak(&results.summary);
                }
                if let Some(compare) = &results.compare {
                    compare_controls(ui, tab, compare);
                } else if results.tag.is_none() && results.sets > 0 {
                    ui.separator();
                    ui.menu_button("Select duplicates", |ui| {
                        for (keep, label) in [
                            (Keep::Newest, "All but the newest of each set"),
                            (Keep::Oldest, "All but the oldest of each set"),
                            (Keep::First, "All but the first of each set"),
                        ] {
                            if ui.button(label).clicked() {
                                send(ui.ctx(), Event::SelectDuplicates { tab, keep });
                                ui.close();
                            }
                        }
                    });
                    if results.whole_sets > 0 {
                        ui.colored_label(
                            ui.visuals().warn_fg_color,
                            format!(
                                "Every copy of {} set{} is selected",
                                results.whole_sets,
                                if results.whole_sets == 1 { "" } else { "s" }
                            ),
                        );
                    }
                }
            });
        });
}

/// What a comparison adds: which folder is which, how files are told
/// apart, the copies either way, and the question before replacing files.
fn compare_controls(ui: &mut Ui, tab: u32, compare: &CompareView) {
    ui.separator();
    let mut contents = compare.contents;
    if ui
        .checkbox(&mut contents, "Read files of one size")
        .on_hover_text("Compare the bytes of files that are the same size")
        .changed()
    {
        send(ui.ctx(), Event::SetCompareOptions { tab, contents });
    }
    let copy = |ui: &mut Ui, to_left: bool| {
        let (count, into) = if to_left {
            (&compare.to_left, &compare.left)
        } else {
            (&compare.to_right, &compare.right)
        };
        let label = format!("Copy {} to {into}", count.copies);
        let response = ui.add_enabled(count.copies > 0, egui::Button::new(label));
        let response = if count.replaces > 0 {
            response.on_hover_text(format!(
                "Replaces {} file(s), {} of them newer",
                count.replaces, count.newer
            ))
        } else {
            response
        };
        if response.clicked() {
            send(ui.ctx(), Event::SyncSelection { tab, to_left });
        }
    };
    copy(ui, true);
    copy(ui, false);
    if let Some(asking) = &compare.asking {
        ui.end_row();
        ui.label(format!(
            "Copying from {} to {} replaces {} file(s)",
            asking.from, asking.into, asking.count.replaces
        ));
        for (choice, label) in [
            (ConflictChoice::Replace, "Replace"),
            (ConflictChoice::Skip, "Skip those"),
            (ConflictChoice::Cancel, "Cancel"),
        ] {
            if ui.button(label).clicked() {
                send(ui.ctx(), Event::AnswerSync { tab, choice });
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use dirfleet_core::app::{SyncAsk, SyncCount};
    use egui_kittest::{Harness, kittest::Queryable as _};

    fn sent(ctx: &egui::Context) -> Vec<Event> {
        let mut events = Vec::new();
        while let Some(action) = crate::app::commands::pop(ctx) {
            if let ActionToPerform::CoreEvent(event) = action {
                events.push(*event);
            }
        }
        events
    }

    #[test]
    fn the_bar_asks_the_core_to_stop_copy_across_and_answer() {
        let _guard = egui_mev_test::snapshot_lock();
        let tab = TabId::new(std::num::NonZeroU32::new(9).expect("an id"));
        let count = SyncCount {
            copies: 2,
            replaces: 1,
            newer: 0,
        };
        let results = ResultsView {
            title: "Compare left and right".into(),
            running: true,
            progress: "Scanning".into(),
            compare: Some(CompareView {
                left: "left".into(),
                right: "right".into(),
                differences: 2,
                to_left: SyncCount::default(),
                to_right: count,
                asking: Some(SyncAsk {
                    to_left: false,
                    from: "left".into(),
                    into: "right".into(),
                    count,
                }),
                ..CompareView::default()
            }),
            ..ResultsView::default()
        };
        let mut harness = Harness::builder()
            .with_size(egui::vec2(900.0, 200.0))
            .build_ui(move |ui| {
                crate::app::ui::configure_test(ui.ctx(), false);
                results_bar(ui, tab, &results);
            });
        for label in [
            "Stop",
            "Read files of one size",
            "Copy 2 to right",
            "Replace",
        ] {
            harness.get_by_label(label).click();
            // The spinner keeps repainting: a few frames, not until settled.
            harness.run_steps(2);
        }
        assert_eq!(
            sent(&harness.ctx),
            [
                Event::StopResults { tab: 9 },
                Event::SetCompareOptions {
                    tab: 9,
                    contents: true
                },
                Event::SyncSelection {
                    tab: 9,
                    to_left: false
                },
                Event::AnswerSync {
                    tab: 9,
                    choice: ConflictChoice::Replace
                },
            ]
        );
    }
}
