//! The core's archive dialogs, drawn by egui: making an archive of the
//! selection (Compress…) and the password an archive asks for. Also the
//! core's own refusals ("What is inside an archive can't be changed"),
//! shown as egui's toasts.
use dirfleet_core::app::{Event, Secret};
use egui::Context;

use super::App;
use super::commands::{ActionToPerform, ModalWindow};
use super::ui::{self, DialogButton};

impl App {
    /// Opens the dialog the core has open: a server's key to accept, the
    /// archive password it waits for, the Connect dialog, or the current
    /// tab's Compress dialog.
    pub(crate) fn follow_core_dialogs(&mut self) {
        let view = self.tabs.core_view();
        // A server's key is asked about while its Connect dialog is open,
        // which comes back once the key is answered.
        if view.host_key.is_some() && self.display_modal == Some(ModalWindow::Connect) {
            self.display_modal = Some(ModalWindow::HostKey);
        }
        if self.display_modal.is_some() {
            return;
        }
        if view.host_key.is_some() {
            self.display_modal = Some(ModalWindow::HostKey);
        } else if view.archive_password.is_some() {
            self.display_modal = Some(ModalWindow::ArchivePassword);
        } else if view.connect.is_some() {
            self.display_modal = Some(ModalWindow::Connect);
        } else if view.tag_draft.is_some() {
            self.display_modal = Some(ModalWindow::TagEditor);
        } else if self.compressing().is_some() {
            self.display_modal = Some(ModalWindow::Compress);
        }
    }

    /// The tab whose Compress dialog is open, with the dialog.
    fn compressing(&self) -> Option<(u32, dirfleet_core::app::CompressView)> {
        self.tabs.window().tab_ids().find_map(|id| {
            let shown = self.tabs.shown_in_core(id)?;
            Some((shown.id, shown.compress.clone()?))
        })
    }

    /// Shows the core's errors that egui doesn't already say itself (a
    /// file operation's failure is egui's own toast).
    pub(crate) fn follow_core_toasts(&mut self) {
        let fresh: Vec<String> = self
            .tabs
            .core_view()
            .toasts
            .iter()
            .filter(|toast| toast.id > self.core_toasts_seen)
            .filter(|toast| toast.kind == dirfleet_core::app::ToastKind::Error)
            .map(|toast| toast.text.clone())
            .collect();
        if let Some(last) = self.tabs.core_view().toasts.iter().map(|t| t.id).max() {
            self.core_toasts_seen = self.core_toasts_seen.max(last);
        }
        for text in fresh {
            if !self.file_ops.said_error(&text) {
                crate::toast!(Error, "{text}");
            }
        }
    }

    /// Draws the core's Compress dialog.
    pub(crate) fn compress_ui(&mut self, ctx: &Context) {
        let Some((tab, view)) = self.compressing() else {
            ActionToPerform::CloseActiveModalWindow.schedule();
            return;
        };
        let id = egui::Id::unique(("compress_name", tab));
        let mut name = ctx
            .data(|data| data.get_temp::<String>(id))
            .unwrap_or_else(|| view.name.clone());
        let mut format = view.format;
        let mut events = Vec::new();
        let modal = egui::Modal::new(egui::Id::unique(ModalWindow::Compress))
            .frame(ui::dialog_frame(ctx))
            .show(ctx, |ui| {
                ui.set_width((ctx.content_rect().width() - 64.0).clamp(300.0, 460.0));
                let items = if view.count == 1 { "item" } else { "items" };
                ui.heading(format!("Compress {} {items}", view.count));
                let label = ui.label("Name");
                let field = ui.add(ui::text_field(ui, &mut name)).labelled_by(label.id);
                if ui.memory(|memory| memory.focused().is_none()) {
                    field.request_focus();
                }
                ui.horizontal_wrapped(|ui| {
                    for choice in &view.formats {
                        ui.selectable_value(&mut format, choice.format, &choice.label);
                    }
                });
                if field.changed() || format != view.format {
                    events.push(Event::SetCompress {
                        tab,
                        name: name.clone(),
                        format,
                    });
                }
                if view.error.is_empty() {
                    ui.weak(&view.file_name);
                } else {
                    ui.colored_label(ui.visuals().error_fg_color, &view.error);
                }
                match ui::dialog_buttons(
                    ui,
                    false,
                    &[
                        DialogButton::primary("Compress").enabled(view.error.is_empty()),
                        DialogButton::plain("Cancel"),
                    ],
                ) {
                    Some(0) => events.push(Event::ApplyCompress { tab }),
                    Some(_) => events.push(Event::CancelCompress { tab }),
                    None => {}
                }
            });
        if modal.should_close() || super::file_ops::escape_pressed(ctx) {
            events.push(Event::CancelCompress { tab });
        }
        let ends = events
            .iter()
            .any(|event| !matches!(event, Event::SetCompress { .. }));
        ctx.data_mut(|data| data.insert_temp(id, name));
        for event in events {
            self.tabs.send_to_core(event);
        }
        if ends {
            ctx.data_mut(|data| data.remove::<String>(id));
            ActionToPerform::CloseActiveModalWindow.schedule();
        }
    }

    /// Draws the password prompt of an archive the core waits on.
    pub(crate) fn archive_password_ui(&mut self, ctx: &Context) {
        let Some(view) = self.tabs.core_view().archive_password.clone() else {
            ActionToPerform::CloseActiveModalWindow.schedule();
            return;
        };
        let id = egui::Id::unique("archive_password");
        let mut text = ctx
            .data(|data| data.get_temp::<String>(id))
            .unwrap_or_default();
        let mut answer = None;
        let modal = egui::Modal::new(egui::Id::unique(ModalWindow::ArchivePassword))
            .frame(ui::dialog_frame(ctx))
            .show(ctx, |ui| {
                ui.set_width((ctx.content_rect().width() - 64.0).clamp(300.0, 420.0));
                ui.heading(format!("{} is locked", view.archive));
                if view.wrong {
                    ui.colored_label(
                        ui.visuals().error_fg_color,
                        "That password did not fit. Try again.",
                    );
                }
                let label = ui.label("Password");
                let field = ui
                    .add(ui::text_field(ui, &mut text).password(true))
                    .labelled_by(label.id);
                if ui.memory(|memory| memory.focused().is_none()) {
                    field.request_focus();
                }
                let enter = field.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
                match ui::dialog_buttons(
                    ui,
                    false,
                    &[
                        DialogButton::primary("Open").enabled(!text.is_empty()),
                        DialogButton::plain("Cancel"),
                    ],
                ) {
                    Some(0) => answer = Some(true),
                    Some(_) => answer = Some(false),
                    None if enter && !text.is_empty() => answer = Some(true),
                    None => {}
                }
            });
        if answer.is_none() && (modal.should_close() || super::file_ops::escape_pressed(ctx)) {
            answer = Some(false);
        }
        match answer {
            Some(submit) => {
                // The password lives no longer than it must.
                ctx.data_mut(|data| data.remove::<String>(id));
                self.tabs.send_to_core(if submit {
                    Event::SubmitArchivePassword {
                        password: Secret::new(text),
                    }
                } else {
                    Event::CancelArchivePassword
                });
                ActionToPerform::CloseActiveModalWindow.schedule();
            }
            None => {
                ctx.data_mut(|data| {
                    data.insert_temp(id, text);
                });
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::app::commands::COMMANDS_QUEUE;
    use crate::app::dock::{CurrentPath, TabData, Workspace};

    fn run(app: &mut App, ctx: &Context, what: &str, done: &dyn Fn(&mut App) -> bool) {
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(60);
        while !done(app) {
            assert!(std::time::Instant::now() < deadline, "never {what}");
            std::thread::sleep(std::time::Duration::from_millis(5));
            app.drain_command_queue(ctx);
        }
    }

    fn names(app: &mut App) -> Vec<String> {
        let tab = app.tabs.get_current_tab().expect("tab");
        let mut names: Vec<String> = (0..tab.visible_entries.len())
            .filter_map(|row| tab.entry_at(row).map(|entry| entry.file_name.to_owned()))
            .collect();
        names.sort();
        names
    }

    fn select(app: &mut App, ctx: &Context, wanted: &[&str]) {
        let tab = app.tabs.get_current_tab().expect("tab");
        let rows: Vec<usize> = (0..tab.visible_entries.len())
            .filter(|&row| {
                tab.entry_at(row)
                    .is_some_and(|entry| wanted.contains(&entry.file_name))
            })
            .collect();
        tab.selection.set_rows(rows);
        app.drain_command_queue(ctx);
    }

    #[test]
    fn archives_are_made_browsed_extracted_and_kept_as_they_are() {
        let _guard = egui_mev_test::snapshot_lock();
        while COMMANDS_QUEUE.pop().is_some() {}
        let here = std::env::temp_dir()
            .canonicalize()
            .expect("temp dir")
            .join(format!("dirfleet_archives_{}", std::process::id()));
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
        run(&mut app, &ctx, "listed", &|app| names(app).len() == 2);
        let tab = app.tabs.get_current_index().expect("tab").number();

        // Compress…, as the item menu and the dialog do.
        select(&mut app, &ctx, &["a.txt", "b.txt"]);
        ActionToPerform::CoreEvent(Box::new(Event::StartCompress { tab })).schedule();
        run(&mut app, &ctx, "asked", &|app| {
            app.display_modal == Some(ModalWindow::Compress)
        });
        assert_eq!(app.compressing().expect("open").1.count, 2);
        app.tabs.send_to_core(Event::SetCompress {
            tab,
            name: "pack".into(),
            format: dirfleet_core::app::ArchiveFormat::Zip,
        });
        app.tabs.send_to_core(Event::ApplyCompress { tab });
        run(&mut app, &ctx, "packed", &|app| {
            names(app).contains(&"pack.zip".to_owned())
        });

        // Opened, as a double click does: egui goes inside.
        select(&mut app, &ctx, &["pack.zip"]);
        let activated = {
            let tab = app.tabs.get_current_tab().expect("tab");
            let row = tab.selection.rows().next().expect("selected");
            tab.entry_at(row)
                .map(|entry| entry.to_entry())
                .expect("entry")
        };
        crate::app::dock::MyTabViewer::activate_entry_for_test(&activated, tab);
        run(&mut app, &ctx, "inside", &|app| {
            app.tabs.get_current_tab().is_some_and(|tab| {
                matches!(&tab.current_path, CurrentPath::One(path)
                    if path.to_string_lossy().starts_with("archive:"))
            }) && names(app) == ["a.txt", "b.txt"]
        });

        // Nothing changes in there: the core says so, egui shows it.
        let inside = app
            .tabs
            .get_current_tab()
            .and_then(|tab| tab.current_path.single_path())
            .expect("a place");
        app.submit_file_op(
            &ctx,
            crate::fileops::FileOp::NewFolder { parent: inside },
            crate::app::file_ops::AfterOp::Nothing,
        );
        app.drain_command_queue(&ctx);
        let toasts = crate::app::PENDING_TOASTS
            .lock()
            .map(|toasts| {
                toasts
                    .iter()
                    .map(|(_, text)| text.clone())
                    .collect::<Vec<_>>()
            })
            .unwrap_or_default();
        assert!(
            toasts.iter().any(|text| text.contains("inside an archive")),
            "{toasts:?}"
        );

        // Back out, and Extract here makes a folder of the two.
        app.tabs.send_to_core(Event::Back { tab });
        run(&mut app, &ctx, "back", &|app| names(app).len() == 3);
        select(&mut app, &ctx, &["pack.zip"]);
        ActionToPerform::CoreEvent(Box::new(Event::ExtractHere { tab })).schedule();
        run(&mut app, &ctx, "extracted", &|_| {
            here.join("pack/a.txt").is_file()
        });
        let _ = std::fs::remove_dir_all(&here);
        while COMMANDS_QUEUE.pop().is_some() {}
    }

    /// Selects `name` and opens it as a double click does.
    fn open_named(app: &mut App, ctx: &Context, tab: u32, name: &str) {
        select(app, ctx, &[name]);
        let entry = {
            let tab = app.tabs.get_current_tab().expect("tab");
            let row = tab.selection.rows().next().expect("selected");
            tab.entry_at(row)
                .map(|entry| entry.to_entry())
                .expect("entry")
        };
        crate::app::dock::MyTabViewer::activate_entry_for_test(&entry, tab);
    }

    fn inside(app: &mut App, archive: &str) -> bool {
        app.tabs.get_current_tab().is_some_and(|tab| {
            matches!(&tab.current_path, CurrentPath::One(path)
                if path.to_string_lossy().starts_with("archive:")
                    && path.to_string_lossy().contains(archive))
        })
    }

    /// An archive at `path` holding `readme.txt` ("inside"), locked with
    /// `password` if there is one.
    fn write_zip(path: &std::path::Path, password: Option<&'static str>) {
        use std::io::Write as _;
        let mut writer = zip::ZipWriter::new(std::fs::File::create(path).expect("creates"));
        let options = zip::write::SimpleFileOptions::default();
        let options = password.map_or(options, |password| {
            options.with_aes_encryption(zip::AesMode::Aes256, password)
        });
        writer.start_file("readme.txt", options).expect("starts");
        writer.write_all(b"inside").expect("writes");
        writer.finish().expect("finishes");
    }

    #[test]
    fn a_file_in_an_archive_opens_from_a_copy_after_the_password_it_asks_for() {
        let _guard = egui_mev_test::snapshot_lock();
        while COMMANDS_QUEUE.pop().is_some() {}
        let here = std::env::temp_dir()
            .canonicalize()
            .expect("temp dir")
            .join(format!("dirfleet_archive_open_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&here);
        std::fs::create_dir_all(&here).expect("creates");
        // Written here rather than by a `zip` tool, which not every system
        // has.
        for (name, password) in [("plain.zip", None), ("locked.zip", Some("sesame"))] {
            write_zip(&here.join(name), password);
        }
        let mut app = App {
            tabs: Workspace::from_tabs(vec![TabData::from_path(&here)]),
            ..Default::default()
        };
        let ctx = Context::default();
        run(&mut app, &ctx, "listed", &|app| names(app).len() == 2);
        let tab = app.tabs.get_current_index().expect("tab").number();
        let copy_of = |app: &App| {
            app.tabs
                .opened
                .iter()
                .find(|path| path.ends_with("readme.txt"))
                .cloned()
        };

        // Inside a plain archive, the file opens from a copy brought out.
        open_named(&mut app, &ctx, tab, "plain.zip");
        run(&mut app, &ctx, "inside", &|app| {
            inside(app, "plain.zip") && names(app) == ["readme.txt"]
        });
        open_named(&mut app, &ctx, tab, "readme.txt");
        run(&mut app, &ctx, "opened", &|app| copy_of(app).is_some());
        let copy = copy_of(&app).expect("opened");
        assert_eq!(std::fs::read_to_string(&copy).expect("a copy"), "inside");
        assert!(!copy.starts_with(&*here.to_string_lossy()), "not beside it");
        app.tabs.opened.clear();

        // A locked one asks egui's dialog for the password, again when it
        // is wrong, then opens.
        app.tabs.send_to_core(Event::Back { tab });
        run(&mut app, &ctx, "back", &|app| names(app).len() == 2);
        open_named(&mut app, &ctx, tab, "locked.zip");
        run(&mut app, &ctx, "inside", &|app| {
            inside(app, "locked.zip") && names(app) == ["readme.txt"]
        });
        open_named(&mut app, &ctx, tab, "readme.txt");
        run(&mut app, &ctx, "asked", &|app| {
            app.display_modal == Some(ModalWindow::ArchivePassword)
        });
        app.tabs.send_to_core(Event::SubmitArchivePassword {
            password: Secret::new("wrong"),
        });
        run(&mut app, &ctx, "asked again", &|app| {
            app.tabs
                .core_view()
                .archive_password
                .as_ref()
                .is_some_and(|view| view.wrong)
        });
        assert!(copy_of(&app).is_none());
        app.tabs.send_to_core(Event::SubmitArchivePassword {
            password: Secret::new("sesame"),
        });
        run(&mut app, &ctx, "opened", &|app| copy_of(app).is_some());
        let copy = copy_of(&app).expect("opened");
        assert_eq!(std::fs::read_to_string(&copy).expect("a copy"), "inside");
        assert!(app.tabs.core_view().archive_password.is_none());
        let _ = std::fs::remove_dir_all(&here);
        while COMMANDS_QUEUE.pop().is_some() {}
    }
}
