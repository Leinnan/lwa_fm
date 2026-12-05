//! The core's commands for a window of two panes, and for selecting rows by
//! name: egui sends them and draws what the core says.
use dirfleet_core::app::Event;
use egui::Context;

use super::App;
use super::commands::{ActionToPerform, ModalWindow};
use super::keymap::Command;
use super::ui::{self, DialogButton};

impl App {
    /// Runs the core's command `id`: as egui's own command where egui has
    /// one (some are the shell's to carry out), otherwise by the core.
    pub(crate) fn run_core_id(&mut self, ctx: &Context, id: dirfleet_core::app::CommandId) {
        use dirfleet_core::app::CommandId;
        if let Some(command) = Command::from_core(id) {
            self.run_command(ctx, command);
            return;
        }
        if id == CommandId::EmptyTrash {
            self.confirm_empty_trash();
            return;
        }
        let window = self.tabs.current_window().number();
        if let Some(tab) = self.tabs.get_current_index() {
            self.tabs.send_to_core(Event::RunCommand {
                command: id,
                window,
                tab: tab.number(),
            });
        }
    }

    /// Runs a command the core carries out on the current window or tab.
    pub(crate) fn run_core_command(&mut self, command: Command) {
        let window = self.tabs.current_window().number();
        let Some(tab) = self.tabs.get_current_index() else {
            return;
        };
        if !matches!(
            command,
            Command::CopyToOtherPane
                | Command::MoveToOtherPane
                | Command::SwapPanes
                | Command::MirrorPane
                | Command::SelectSameExtension
                | Command::SelectByPattern
                | Command::FindDuplicates
                | Command::CompareFolders
                | Command::ToggleHidden
                | Command::ViewList
                | Command::ViewGrid
                | Command::CopyAsPath
                | Command::ReopenClosedTab
        ) {
            return;
        }
        // The core knows what each of its commands does.
        let Some(id) = command.core_id() else {
            return;
        };
        let event = Event::RunCommand {
            command: id,
            window,
            tab: tab.number(),
        };
        if matches!(command, Command::CopyToOtherPane | Command::MoveToOtherPane)
            && let Some(reason) = self.other_pane_refusal()
        {
            self.toast(dirfleet_core::app::ToastKind::Info, reason);
            return;
        }
        if command == Command::CompareFolders
            && self
                .tabs
                .core_view()
                .window(window)
                .is_some_and(|window| window.compare.is_none())
        {
            self.toast(
                dirfleet_core::app::ToastKind::Info,
                "Compare needs two panes showing folders, neither inside the other".to_owned(),
            );
            return;
        }
        self.tabs.send_to_core(event);
        if command == Command::SelectByPattern && self.select_pattern_tab().is_some() {
            self.display_modal = Some(ModalWindow::SelectPattern);
        }
    }

    /// Why nothing can go to the other pane, when nothing can.
    fn other_pane_refusal(&self) -> Option<String> {
        let window = self
            .tabs
            .core_view()
            .window(self.tabs.current_window().number())?;
        match &window.other_pane {
            None => Some("Split the window to have another pane".to_owned()),
            Some(other) if !other.writable => Some(other.reason.clone()),
            Some(_) => None,
        }
    }

    /// The tab whose Select by Pattern dialog is open, with the dialog.
    fn select_pattern_tab(&self) -> Option<(u32, dirfleet_core::app::SelectPatternView)> {
        let tab = self.tabs.window().tab_ids().find_map(|id| {
            let shown = self.tabs.shown_in_core(id)?;
            Some((shown.id, shown.select_pattern.clone()?))
        })?;
        Some(tab)
    }

    /// Draws the core's Select by Pattern dialog.
    pub(crate) fn select_pattern_ui(&mut self, ctx: &Context) {
        let Some((tab, view)) = self.select_pattern_tab() else {
            ActionToPerform::CloseActiveModalWindow.schedule(ctx);
            return;
        };
        let id = egui::Id::unique(("select_pattern", tab));
        let mut text = ctx
            .data(|data| data.get_temp::<String>(id))
            .unwrap_or_else(|| view.text.clone());
        let mut events = Vec::new();
        let mut close = false;
        let modal = egui::Modal::new(egui::Id::unique(ModalWindow::SelectPattern))
            .frame(ui::dialog_frame(ctx))
            .show(ctx, |ui| {
                ui.set_width((ctx.content_rect().width() - 64.0).clamp(300.0, 460.0));
                ui.heading("Select by pattern");
                let label = ui.label("Names like");
                let field = ui
                    .add(ui::text_field(ui, &mut text).hint_text("*.jpg, report*"))
                    .labelled_by(label.id);
                if ui.memory(|memory| memory.focused().is_none()) {
                    field.request_focus();
                }
                if field.changed() {
                    events.push(Event::SetSelectPattern {
                        tab,
                        text: text.clone(),
                    });
                }
                if view.error.is_empty() {
                    let items = if view.matches == 1 { "item" } else { "items" };
                    ui.weak(format!("{} {items} match", view.matches));
                } else {
                    ui.colored_label(ui.visuals().error_fg_color, &view.error);
                }
                let ready = view.error.is_empty() && view.matches > 0;
                match ui::dialog_buttons(
                    ui,
                    false,
                    &[
                        DialogButton::primary("Select").enabled(ready),
                        DialogButton::plain("Deselect").enabled(ready),
                        DialogButton::plain("Cancel"),
                    ],
                ) {
                    Some(0) => events.push(Event::ApplySelectPattern { tab, select: true }),
                    Some(1) => events.push(Event::ApplySelectPattern { tab, select: false }),
                    Some(_) => close = true,
                    None => {}
                }
            });
        if close || modal.should_close() || super::file_ops::escape_pressed(ctx) {
            events.push(Event::CloseSelectPattern { tab });
        }
        ctx.data_mut(|data| data.insert_temp(id, text));
        let ends = events
            .iter()
            .any(|event| !matches!(event, Event::SetSelectPattern { .. }));
        for event in events {
            self.tabs.send_to_core(event);
        }
        if ends {
            ctx.data_mut(|data| data.remove::<String>(id));
            ActionToPerform::CloseActiveModalWindow.schedule(ctx);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::app::dock::{TabData, Workspace};
    use std::path::{Path, PathBuf};

    fn folder(name: &str, files: &[&str]) -> PathBuf {
        let folder =
            std::env::temp_dir().join(format!("dirfleet_two_pane_{name}_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&folder);
        std::fs::create_dir_all(&folder).expect("creates");
        for file in files {
            std::fs::write(folder.join(file), file).expect("writes");
        }
        folder
    }

    fn run(app: &mut App, ctx: &Context, what: &str, done: &dyn Fn(&mut App) -> bool) {
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(60);
        while !done(app) {
            assert!(std::time::Instant::now() < deadline, "never {what}");
            std::thread::sleep(std::time::Duration::from_millis(5));
            app.drain_command_queue(ctx);
        }
    }

    fn listed(app: &App, path: &Path, count: usize) -> bool {
        app.tabs.tabs().any(|tab| {
            tab.current_path.single_path().as_deref() == Some(path) && tab.rows.order.len() == count
        })
    }

    #[test]
    fn copying_to_the_other_pane_and_swapping_go_through_the_core() {
        let _guard = egui_mev_test::snapshot_lock();
        let (left, right) = (folder("left", &["a.txt"]), folder("right", &[]));
        let mut tabs = Workspace::from_tabs(vec![TabData::from_path(&left)]);
        let left_tab = tabs.get_current_index().expect("tab");
        tabs.split_right(TabData::from_path(&right));
        let mut app = App {
            tabs,
            ..Default::default()
        };
        let ctx = Context::default();
        run(&mut app, &ctx, "listed", &|app| {
            listed(app, &left, 1) && listed(app, &right, 0)
        });
        app.tabs.send_to_core(Event::ActivateTab {
            tab: left_tab.number(),
        });
        app.tabs.select_rows(left_tab, [0]);
        app.run_core_command(Command::CopyToOtherPane);
        run(&mut app, &ctx, "copied", &|_| right.join("a.txt").is_file());
        assert!(left.join("a.txt").is_file(), "copied, not moved");

        let first_pane = |app: &App| {
            app.tabs
                .core_view()
                .window(app.tabs.current_window().number())
                .and_then(|window| window.panes.first().map(|pane| pane.shown.id))
        };
        assert_eq!(first_pane(&app), Some(left_tab.number()));
        app.run_core_command(Command::SwapPanes);
        assert_ne!(
            first_pane(&app),
            Some(left_tab.number()),
            "the panes swapped"
        );

        // The other pane shows the focused tab's folder too, in egui as well.
        app.run_core_command(Command::MirrorPane);
        run(&mut app, &ctx, "mirrored", &|app| {
            app.tabs
                .tabs()
                .filter(|tab| tab.current_path.single_path().as_deref() == Some(left.as_path()))
                .count()
                == 2
        });
        let _ = std::fs::remove_dir_all(&left);
        let _ = std::fs::remove_dir_all(&right);
    }

    #[test]
    fn rows_are_selected_by_pattern_and_by_extension_in_the_core() {
        let _guard = egui_mev_test::snapshot_lock();
        let here = folder("select", &["a.txt", "b.txt", "c.md"]);
        let mut app = App {
            tabs: Workspace::from_tabs(vec![TabData::from_path(&here)]),
            ..Default::default()
        };
        let ctx = Context::default();
        run(&mut app, &ctx, "listed", &|app| listed(app, &here, 3));
        let id = app.tabs.get_current_index().expect("tab");
        let selected = |app: &mut App| {
            let tab = app.tabs.get_tab_by_id(id).expect("tab");
            let mut names: Vec<String> = tab
                .selection
                .rows()
                .filter_map(|row| tab.entry_at(row).map(|entry| entry.file_name.to_owned()))
                .collect();
            names.sort();
            names
        };

        app.run_core_command(Command::SelectByPattern);
        assert_eq!(app.display_modal, Some(ModalWindow::SelectPattern));
        let tab = id.number();
        app.tabs.send_to_core(Event::SetSelectPattern {
            tab,
            text: "*.txt".into(),
        });
        assert_eq!(app.select_pattern_tab().expect("open").1.matches, 2);
        app.tabs
            .send_to_core(Event::ApplySelectPattern { tab, select: true });
        run(&mut app, &ctx, "selected", &|app| selected(app).len() == 2);
        assert_eq!(selected(&mut app), ["a.txt", "b.txt"]);
        assert!(app.select_pattern_tab().is_none(), "the dialog closed");

        // From one text file, every text file.
        let a_txt = {
            let tab = app.tabs.get_tab_by_id(id).expect("tab");
            (0..3).find(|&row| tab.entry_at(row).is_some_and(|e| e.file_name == "a.txt"))
        };
        app.tabs.select_rows(id, a_txt);
        app.drain_command_queue(&ctx);
        assert_eq!(selected(&mut app), ["a.txt"]);
        app.run_core_command(Command::SelectSameExtension);
        run(&mut app, &ctx, "selected", &|app| selected(app).len() == 2);
        assert_eq!(selected(&mut app), ["a.txt", "b.txt"]);
        let _ = std::fs::remove_dir_all(&here);
    }

    /// The tab showing a scan's results, once it has `rows` of them.
    fn results_tab(app: &App, rows: usize) -> Option<crate::app::dock::TabId> {
        app.tabs
            .tabs()
            .find(|tab| {
                tab.results.as_ref().is_some_and(|results| !results.running)
                    && tab.rows.order.len() == rows
            })
            .map(|tab| tab.id)
    }

    #[test]
    fn duplicates_are_found_in_a_tab_of_their_own_and_selected_but_one() {
        let _guard = egui_mev_test::snapshot_lock();
        let here = folder("dupes", &["a.txt", "lone.txt"]);
        std::fs::create_dir_all(here.join("copy")).expect("creates");
        std::fs::write(here.join("copy/a.txt"), "a.txt").expect("writes");
        let mut app = App {
            tabs: Workspace::from_tabs(vec![TabData::from_path(&here)]),
            ..Default::default()
        };
        let ctx = Context::default();
        run(&mut app, &ctx, "listed", &|app| listed(app, &here, 3));
        app.run_core_command(Command::FindDuplicates);
        run(&mut app, &ctx, "found", &|app| {
            results_tab(app, 2).is_some()
        });
        let id = results_tab(&app, 2).expect("results");
        let tab = app.tabs.get_tab_by_id(id).expect("tab");
        let results = tab.results.clone().expect("results");
        assert_eq!(results.sets, 1);
        assert!(results.compare.is_none());
        let names: Vec<&str> = (0..2)
            .filter_map(|row| tab.entry_at(row).map(|entry| entry.file_name))
            .collect();
        assert_eq!(names, ["a.txt", "a.txt"], "both copies, from their folders");

        app.tabs.send_to_core(Event::SelectDuplicates {
            tab: id.number(),
            keep: dirfleet_core::app::Keep::First,
        });
        run(&mut app, &ctx, "selected", &|app| {
            app.tabs
                .get_tab_by_id(id)
                .is_some_and(|tab| tab.selection.len() == 1)
        });

        // The selected copy goes to the Trash; a set of one is no set.
        app.tabs
            .send_to_core(Event::ActivateTab { tab: id.number() });
        let doomed = {
            let tab = app.tabs.get_tab_by_id(id).expect("tab");
            let row = tab.selection.rows().next().expect("selected");
            tab.entry_at(row)
                .map(|entry| entry.get_path())
                .expect("a copy")
        };
        app.submit_file_op(&ctx, crate::fileops::FileOp::Trash(vec![doomed.clone()]));
        run(&mut app, &ctx, "trashed", &|app| {
            !doomed.exists()
                && app.tabs.get_tab_by_id(id).is_some_and(|tab| {
                    tab.results
                        .as_ref()
                        .is_some_and(|results| results.sets == 0)
                        && tab.rows.order.is_empty()
                })
        });
        let _ = std::fs::remove_dir_all(&here);
    }

    #[test]
    fn two_panes_are_compared_and_copied_across_through_the_core() {
        let _guard = egui_mev_test::snapshot_lock();
        let left = folder("cmp_left", &["both.txt", "only_left.txt"]);
        let right = folder("cmp_right", &["both.txt"]);
        let mut tabs = Workspace::from_tabs(vec![TabData::from_path(&left)]);
        let left_tab = tabs.get_current_index().expect("tab");
        tabs.split_right(TabData::from_path(&right));
        let mut app = App {
            tabs,
            ..Default::default()
        };
        let ctx = Context::default();
        run(&mut app, &ctx, "listed", &|app| {
            listed(app, &left, 2) && listed(app, &right, 1)
        });
        app.tabs.send_to_core(Event::ActivateTab {
            tab: left_tab.number(),
        });
        app.run_core_command(Command::CompareFolders);
        run(&mut app, &ctx, "compared", &|app| {
            results_tab(app, 1).is_some()
        });
        let id = results_tab(&app, 1).expect("results");
        let compare = app
            .tabs
            .get_tab_by_id(id)
            .and_then(|tab| tab.results.clone())
            .and_then(|results| results.compare)
            .expect("a comparison");
        assert_eq!(compare.differences, 1);
        assert_eq!(compare.to_right.copies, 1);

        app.tabs.send_to_core(Event::SyncSelection {
            tab: id.number(),
            to_left: false,
        });
        run(&mut app, &ctx, "copied", &|_| {
            right.join("only_left.txt").is_file()
        });
        let _ = std::fs::remove_dir_all(&left);
        let _ = std::fs::remove_dir_all(&right);
    }
}
