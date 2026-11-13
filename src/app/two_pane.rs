//! The core's commands for a window of two panes, and for selecting rows by
//! name: egui sends them and draws what the core says.
use dirfleet_core::app::Event;
use egui::Context;

use super::App;
use super::commands::{ActionToPerform, ModalWindow};
use super::keymap::Command;
use super::ui::{self, DialogButton};

impl App {
    /// Runs a command the core carries out on the current window or tab.
    pub(crate) fn run_core_command(&mut self, command: Command) {
        // The core acts on the selection: it has egui's first.
        self.tabs.sync_selections();
        let window = self.tabs.current_window().number();
        let Some(tab) = self.tabs.get_current_index() else {
            return;
        };
        let tab_number = tab.number();
        let event = match command {
            Command::CopyToOtherPane => Event::CopyToOtherPane { window },
            Command::MoveToOtherPane => Event::MoveToOtherPane { window },
            Command::SwapPanes => Event::SwapPanes { window },
            Command::MirrorPane => Event::MirrorToOtherPane { window },
            Command::SelectSameExtension => Event::SelectSameExtension { tab: tab_number },
            Command::SelectByPattern => Event::OpenSelectPattern { tab: tab_number },
            _ => return,
        };
        if matches!(command, Command::CopyToOtherPane | Command::MoveToOtherPane)
            && let Some(reason) = self.other_pane_refusal()
        {
            crate::toast!(Info, "{reason}");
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
            ActionToPerform::CloseActiveModalWindow.schedule();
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
            ActionToPerform::CloseActiveModalWindow.schedule();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::app::commands::COMMANDS_QUEUE;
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
            tab.current_path.single_path().as_deref() == Some(path)
                && tab.visible_entries.len() == count
        })
    }

    #[test]
    fn copying_to_the_other_pane_and_swapping_go_through_the_core() {
        let _guard = egui_mev_test::snapshot_lock();
        while COMMANDS_QUEUE.pop().is_some() {}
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
        app.tabs
            .get_tab_by_id(left_tab)
            .expect("tab")
            .selection
            .set_rows([0]);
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
        while COMMANDS_QUEUE.pop().is_some() {}
    }

    #[test]
    fn rows_are_selected_by_pattern_and_by_extension_in_the_core() {
        let _guard = egui_mev_test::snapshot_lock();
        while COMMANDS_QUEUE.pop().is_some() {}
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
        app.tabs
            .get_tab_by_id(id)
            .expect("tab")
            .selection
            .set_rows(a_txt);
        app.drain_command_queue(&ctx);
        assert_eq!(selected(&mut app), ["a.txt"]);
        app.run_core_command(Command::SelectSameExtension);
        run(&mut app, &ctx, "selected", &|app| selected(app).len() == 2);
        assert_eq!(selected(&mut app), ["a.txt", "b.txt"]);
        let _ = std::fs::remove_dir_all(&here);
        while COMMANDS_QUEUE.pop().is_some() {}
    }
}
