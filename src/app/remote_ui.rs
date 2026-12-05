//! Servers, as the core reaches them: its Connect dialog, the question
//! about a server's key, and the sidebar's Servers, drawn by egui.
use dirfleet_core::Location;
use dirfleet_core::app::{ConnectFields, Event, Secret, SidebarItem, SidebarSection};
use egui::{Context, Ui};

use super::App;
use super::commands::{ActionToPerform, ModalWindow};
use super::ui::{self, DialogButton};

fn send(ctx: &egui::Context, event: Event) {
    ActionToPerform::CoreEvent(Box::new(event)).schedule(ctx);
}

/// The saved connection a place is on, when it is on a server.
pub fn connection_of(path: &str) -> Option<String> {
    match Location::parse(path) {
        Location::Remote { connection, .. } => Some(connection),
        _ => None,
    }
}

/// The saved connections, as the core lists them among a window's drives.
pub fn servers(view: &dirfleet_core::app::ViewModel, window: u32) -> Vec<SidebarItem> {
    view.window(window)
        .into_iter()
        .flat_map(|window| window.sidebar.iter())
        .filter(|section| section.section == SidebarSection::Drives)
        .flat_map(|section| section.items.iter())
        .filter(|item| connection_of(&item.path).is_some())
        .cloned()
        .collect()
}

/// The toolbar's server entries: Connect to Server…, and Edit This
/// Server… while the tab is on one.
pub fn server_menu_items(ui: &mut Ui, tab: u32, shown: Option<&str>) {
    if ui.button("Connect to server…").clicked() {
        send(ui.ctx(), Event::OpenConnect { tab, edit: None });
        ui.close();
    }
    if let Some(id) = shown.and_then(connection_of)
        && ui.button("Edit this server…").clicked()
    {
        send(
            ui.ctx(),
            Event::OpenConnect {
                tab,
                edit: Some(id),
            },
        );
        ui.close();
    }
}

/// One editable line of the Connect dialog.
fn field(ui: &mut Ui, label: &str, value: &mut String) -> bool {
    let label = ui.label(label);
    let changed = ui
        .add(ui::text_field(ui, value))
        .labelled_by(label.id)
        .changed();
    ui.end_row();
    changed
}

impl App {
    /// The sidebar's Servers: the saved connections, each going to its
    /// server, with Disconnect while connected.
    pub(crate) fn servers_sidebar(&mut self, ui: &mut Ui) {
        let window = self.tabs.current_window().number();
        let Some(tab) = self.tabs.get_current_index() else {
            return;
        };
        let servers = servers(self.tabs.core_view(), window);
        if servers.is_empty() {
            return;
        }
        ui::section(ui, "Servers");
        for server in servers {
            let response = ui::nav_row(
                ui,
                lucide_icons::Icon::Server,
                &server.title,
                server.active,
                egui::Sense::click(),
            )
            .on_hover_text(&server.detail);
            if response.clicked() {
                send(
                    ui.ctx(),
                    Event::Navigate {
                        tab: tab.number(),
                        path: server.path.clone(),
                    },
                );
            }
            let id = connection_of(&server.path).unwrap_or_default();
            response.context_menu(|ui| {
                if server.eject.is_some() && ui.button("Disconnect").clicked() {
                    send(ui.ctx(), Event::DisconnectServer { id: id.clone() });
                    ui.close();
                }
                if ui.button("Edit server…").clicked() {
                    send(
                        ui.ctx(),
                        Event::OpenConnect {
                            tab: tab.number(),
                            edit: Some(id.clone()),
                        },
                    );
                    ui.close();
                }
            });
        }
    }

    /// Draws the core's Connect dialog.
    pub(crate) fn connect_ui(&mut self, ctx: &Context) {
        let Some(view) = self.tabs.core_view().connect.clone() else {
            ActionToPerform::CloseActiveModalWindow.schedule(ctx);
            return;
        };
        let secret_id = egui::Id::unique("connect_secret");
        let (mut secret, mut remember) = ctx
            .data(|data| data.get_temp::<(String, bool)>(secret_id))
            .unwrap_or((String::new(), true));
        let mut fields: ConnectFields = view.fields.clone();
        let mut events = Vec::new();
        let mut ends = false;
        let modal = egui::Modal::new(egui::Id::unique(ModalWindow::Connect))
            .frame(ui::dialog_frame(ctx))
            .show(ctx, |ui| {
                ui.set_width((ctx.content_rect().width() - 64.0).clamp(320.0, 480.0));
                ui.heading(&view.title);
                ui.horizontal_wrapped(|ui| {
                    for choice in &view.schemes {
                        ui.selectable_value(&mut fields.scheme, choice.scheme, &choice.label);
                    }
                });
                let mut changed = false;
                ui.add_enabled_ui(!view.busy, |ui| {
                    egui::Grid::new("connect_fields")
                        .num_columns(2)
                        .show(ui, |ui| {
                            changed |= field(ui, "Name", &mut fields.name);
                            changed |= field(ui, "Server", &mut fields.host);
                            changed |= field(ui, "Port", &mut fields.port);
                            changed |= field(ui, "User", &mut fields.user);
                            changed |= field(ui, "Folder", &mut fields.root);
                            if fields.scheme == dirfleet_core::location::Scheme::S3 {
                                changed |= field(ui, "Bucket", &mut fields.bucket);
                                changed |= field(ui, "Region", &mut fields.region);
                            }
                            if fields.scheme == dirfleet_core::location::Scheme::Sftp {
                                changed |= field(ui, "Key file", &mut fields.key_file);
                            }
                            let label = ui.label("Password");
                            ui.add(ui::text_field(ui, &mut secret).password(true))
                                .labelled_by(label.id)
                                .on_hover_text("Empty: the one kept for this server");
                            ui.end_row();
                        });
                    changed |= ui.checkbox(&mut fields.secure, "Secure (TLS)").changed();
                    ui.checkbox(&mut remember, "Remember the password");
                });
                if changed || fields.scheme != view.fields.scheme {
                    events.push(Event::SetConnect {
                        fields: fields.clone(),
                    });
                }
                if view.busy {
                    ui.horizontal(|ui| {
                        ui.spinner();
                        ui.weak("Connecting…");
                    });
                } else if !view.error.is_empty() {
                    ui.colored_label(ui.visuals().error_fg_color, &view.error);
                }
                let mut buttons = vec![
                    DialogButton::primary("Connect").enabled(!view.busy),
                    DialogButton::plain("Cancel"),
                ];
                if view.editing {
                    buttons.push(DialogButton::plain("Remove"));
                }
                match ui::dialog_buttons(ui, false, &buttons) {
                    Some(0) => events.push(Event::SubmitConnect {
                        secret: Secret::new(std::mem::take(&mut secret)),
                        remember,
                    }),
                    Some(1) => {
                        events.push(Event::CancelConnect);
                        ends = true;
                    }
                    Some(_) => {
                        events.push(Event::RemoveConnection {
                            id: view.id.clone(),
                        });
                        events.push(Event::CancelConnect);
                        ends = true;
                    }
                    None => {}
                }
            });
        if !ends && (modal.should_close() || super::file_ops::escape_pressed(ctx)) {
            events.push(Event::CancelConnect);
            ends = true;
        }
        for event in events {
            self.tabs.send_to_core(event);
        }
        if ends {
            ctx.data_mut(|data| data.remove::<(String, bool)>(secret_id));
            ActionToPerform::CloseActiveModalWindow.schedule(ctx);
        } else {
            ctx.data_mut(|data| data.insert_temp(secret_id, (secret, remember)));
        }
    }

    /// Asks whether a server showing a key nobody accepted is the right one.
    pub(crate) fn host_key_ui(&mut self, ctx: &Context) {
        let Some(view) = self.tabs.core_view().host_key.clone() else {
            ActionToPerform::CloseActiveModalWindow.schedule(ctx);
            return;
        };
        let mut answer = None;
        let modal = egui::Modal::new(egui::Id::unique(ModalWindow::HostKey))
            .frame(ui::dialog_frame(ctx))
            .show(ctx, |ui| {
                ui.set_width((ctx.content_rect().width() - 64.0).clamp(300.0, 460.0));
                ui.heading(format!("Is this {}?", view.host));
                ui.label("The server showed a key this app has not seen before:");
                ui.add(egui::Label::new(egui::RichText::new(&view.fingerprint).monospace()).wrap());
                ui.weak("Connect only if this is the key you expect.");
                match ui::dialog_buttons(
                    ui,
                    false,
                    &[
                        DialogButton::primary("Connect"),
                        DialogButton::plain("Cancel"),
                    ],
                ) {
                    Some(0) => answer = Some(true),
                    Some(_) => answer = Some(false),
                    None => {}
                }
            });
        if answer.is_none() && (modal.should_close() || super::file_ops::escape_pressed(ctx)) {
            answer = Some(false);
        }
        if let Some(accept) = answer {
            self.tabs.send_to_core(Event::AcceptHostKey { accept });
            ActionToPerform::CloseActiveModalWindow.schedule(ctx);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::app::dock::{TabData, Workspace};
    use std::path::PathBuf;

    fn run(app: &mut App, ctx: &Context, what: &str, done: &dyn Fn(&mut App) -> bool) {
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(60);
        while !done(app) {
            assert!(std::time::Instant::now() < deadline, "never {what}");
            std::thread::sleep(std::time::Duration::from_millis(5));
            app.drain_command_queue(ctx);
        }
    }

    #[test]
    fn a_server_is_connected_to_from_the_core_s_dialog_and_kept_in_the_sidebar() {
        let _guard = egui_mev_test::snapshot_lock();
        let here = std::env::temp_dir();
        let mut app = App {
            tabs: Workspace::from_tabs(vec![TabData::from_path(&here)]),
            ..Default::default()
        };
        let ctx = Context::default();
        app.drain_command_queue(&ctx);
        let tab = app.tabs.get_current_index().expect("tab").number();

        // As the toolbar's Connect to server… does.
        send(&ctx, Event::OpenConnect { tab, edit: None });
        run(&mut app, &ctx, "asked", &|app| {
            app.display_modal == Some(ModalWindow::Connect)
        });
        let fields = ConnectFields {
            name: "Nowhere".into(),
            host: "127.0.0.1".into(),
            port: "1".into(),
            user: "me".into(),
            ..app.tabs.core_view().connect.clone().expect("open").fields
        };
        app.tabs.send_to_core(Event::SetConnect { fields });
        app.tabs.send_to_core(Event::SubmitConnect {
            secret: Secret::new("not kept"),
            remember: false,
        });
        run(&mut app, &ctx, "refused", &|app| {
            app.tabs
                .core_view()
                .connect
                .as_ref()
                .is_some_and(|view| !view.busy && !view.error.is_empty())
        });

        // Kept among the servers, as the sidebar shows them.
        let window = app.tabs.current_window().number();
        let servers: Vec<String> = servers(app.tabs.core_view(), window)
            .into_iter()
            .map(|item| item.title)
            .collect();
        assert_eq!(servers, ["Nowhere"]);
        app.tabs.send_to_core(Event::CancelConnect);
        assert!(app.tabs.core_view().connect.is_none());
    }

    /// The names the current tab lists, sorted.
    fn names(app: &mut App) -> Vec<String> {
        let tab = app.tabs.get_current_tab().expect("tab");
        let mut names: Vec<String> = (0..tab.rows.order.len())
            .filter_map(|row| tab.entry_at(row).map(|entry| entry.file_name.to_owned()))
            .collect();
        names.sort();
        names
    }

    fn select(app: &mut App, ctx: &Context, wanted: &[&str]) {
        let tab = app.tabs.get_current_tab().expect("tab");
        let rows: Vec<usize> = (0..tab.rows.order.len())
            .filter(|&row| {
                tab.entry_at(row)
                    .is_some_and(|entry| wanted.contains(&entry.file_name))
            })
            .collect();
        let id = tab.id;
        app.tabs.select_rows(id, rows);
        app.drain_command_queue(ctx);
    }

    fn shown(app: &mut App) -> String {
        app.tabs
            .get_current_tab()
            .and_then(|tab| tab.current_path.single_path())
            .map(|path| path.to_string_lossy().into_owned())
            .unwrap_or_default()
    }

    fn read(path: &std::path::Path) -> String {
        std::fs::read_to_string(path).unwrap_or_default()
    }

    #[test]
    #[allow(clippy::too_many_lines, reason = "one story, told in order")]
    fn a_real_server_is_trusted_browsed_copied_to_and_from_changed_and_forgotten() {
        let _guard = egui_mev_test::snapshot_lock();
        let root = std::env::temp_dir()
            .canonicalize()
            .expect("temp dir")
            .join(format!("dirfleet_server_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let (served, local) = (root.join("served"), root.join("local"));
        std::fs::create_dir_all(served.join("docs")).expect("creates");
        std::fs::create_dir_all(&local).expect("creates");
        std::fs::write(served.join("readme.txt"), "on the server").expect("writes");
        std::fs::write(local.join("upload.txt"), "from here").expect("writes");
        let runtime = tokio::runtime::Runtime::new().expect("a runtime");
        let port = dirfleet_remote::test_server::serve(&runtime, &served, None);

        // No state file in tests: passwords are kept in memory only.
        let mut app = App {
            tabs: Workspace::from_tabs(vec![TabData::from_path(&local)]),
            ..Default::default()
        };
        let ctx = Context::default();
        run(&mut app, &ctx, "listed", &|app| {
            names(app) == ["upload.txt"]
        });
        let tab = app.tabs.get_current_index().expect("tab").number();

        // Connect: the server's key is asked about in egui's dialog first.
        send(&ctx, Event::OpenConnect { tab, edit: None });
        run(&mut app, &ctx, "asked", &|app| {
            app.display_modal == Some(ModalWindow::Connect)
        });
        let fields = ConnectFields {
            name: "Test server".into(),
            scheme: dirfleet_core::location::Scheme::Sftp,
            host: "127.0.0.1".into(),
            port: port.to_string(),
            user: "ann".into(),
            ..app.tabs.core_view().connect.clone().expect("open").fields
        };
        app.tabs.send_to_core(Event::SetConnect { fields });
        app.tabs.send_to_core(Event::SubmitConnect {
            secret: Secret::new("wrong"),
            remember: false,
        });
        run(&mut app, &ctx, "shown the key", &|app| {
            app.display_modal == Some(ModalWindow::HostKey)
        });
        let key = app.tabs.core_view().host_key.clone().expect("a key");
        assert_ne!(key.fingerprint, "");
        app.tabs.send_to_core(Event::AcceptHostKey { accept: true });
        run(&mut app, &ctx, "refused the password", &|app| {
            app.tabs
                .core_view()
                .connect
                .as_ref()
                .is_some_and(|view| !view.busy && !view.error.is_empty())
        });
        app.tabs.send_to_core(Event::SubmitConnect {
            secret: Secret::new("secret"),
            remember: true,
        });
        run(&mut app, &ctx, "at the server's top", &|app| {
            app.tabs.core_view().connect.is_none()
                && shown(app).starts_with("sftp://")
                && names(app) == ["docs", "readme.txt"]
        });
        let top = shown(&mut app);
        let id = connection_of(&top).expect("a server");
        let window = app.tabs.current_window().number();
        let saved = |app: &App| -> Vec<(String, bool)> {
            servers(app.tabs.core_view(), window)
                .into_iter()
                .map(|item| (item.title, item.eject.is_some()))
                .collect()
        };
        assert_eq!(saved(&app), [("Test server".to_owned(), true)]);

        // Browsed: into a folder of it and back.
        select(&mut app, &ctx, &["docs"]);
        let docs = {
            let tab = app.tabs.get_current_tab().expect("tab");
            let row = tab.selection.rows().next().expect("selected");
            tab.entry_at(row)
                .map(|entry| entry.to_entry())
                .expect("entry")
        };
        crate::app::dock::MyTabViewer::activate_entry_for_test(&ctx, &docs, tab);
        run(&mut app, &ctx, "in docs", &|app| {
            shown(app).ends_with("/docs") && names(app).is_empty()
        });
        app.tabs.send_to_core(Event::Back { tab });
        run(&mut app, &ctx, "back", &|app| names(app).len() == 2);

        // From the server: Copy to… a folder here.
        select(&mut app, &ctx, &["readme.txt"]);
        let paths = app.selected_paths();
        app.transfer(&ctx, paths, local.clone(), false);
        run(&mut app, &ctx, "brought here", &|_| {
            read(&local.join("readme.txt")) == "on the server"
        });
        std::fs::remove_file(local.join("readme.txt")).expect("removes");

        // Copied there, pasted here: kept in the app, not the clipboard.
        app.copy_selection(crate::clipboard::Mode::Copy);
        app.drain_command_queue(&ctx);
        app.tabs.send_to_core(Event::Navigate {
            tab,
            path: local.to_string_lossy().into_owned(),
        });
        run(&mut app, &ctx, "here again", &|app| {
            names(app) == ["upload.txt"]
        });
        app.paste_into(&ctx, local.clone());
        run(&mut app, &ctx, "pasted from the server", &|_| {
            read(&local.join("readme.txt")) == "on the server"
        });

        // To the server: Copy to… its folder.
        run(&mut app, &ctx, "the paste listed", &|app| {
            names(app).len() == 2
        });
        select(&mut app, &ctx, &["upload.txt"]);
        let paths = app.selected_paths();
        app.transfer(&ctx, paths, PathBuf::from(&top), false);
        run(&mut app, &ctx, "sent there", &|_| {
            read(&served.join("upload.txt")) == "from here"
        });

        // Disconnected, then back with the kept password.
        send(&ctx, Event::DisconnectServer { id: id.clone() });
        app.drain_command_queue(&ctx);
        assert_eq!(saved(&app), [("Test server".to_owned(), false)]);
        app.tabs.send_to_core(Event::Navigate {
            tab,
            path: top.clone(),
        });
        run(&mut app, &ctx, "back on the server", &|app| {
            shown(app) == top && names(app).len() == 3 && app.tabs.core_view().connect.is_none()
        });

        // Changes there: renamed, duplicated, a new folder, deleted for good.
        select(&mut app, &ctx, &["upload.txt"]);
        let from = app.selected_paths().pop().expect("selected");
        app.submit_file_op(
            &ctx,
            crate::fileops::FileOp::Rename {
                to: from.with_file_name("uploaded.txt"),
                from,
            },
        );
        run(&mut app, &ctx, "renamed there", &|app| {
            served.join("uploaded.txt").is_file() && names(app).contains(&"uploaded.txt".to_owned())
        });
        select(&mut app, &ctx, &["readme.txt"]);
        app.duplicate_selection(&ctx);
        run(&mut app, &ctx, "duplicated there", &|_| {
            std::fs::read_dir(&served).map_or(0, Iterator::count) == 4
        });
        let parent = PathBuf::from(&top);
        app.submit_file_op(&ctx, crate::fileops::FileOp::NewFolder { parent });
        run(&mut app, &ctx, "a new folder there", &|_| {
            std::fs::read_dir(&served).map_or(0, Iterator::count) == 5
        });
        run(&mut app, &ctx, "listed", &|app| {
            names(app).contains(&"uploaded.txt".to_owned()) && names(app).len() == 5
        });
        select(&mut app, &ctx, &["uploaded.txt"]);
        app.trash_selection(&ctx);
        run(&mut app, &ctx, "asked first", &|app| {
            app.display_modal == Some(ModalWindow::ConfirmDelete)
        });
        assert_eq!(
            app.pending_delete.removal,
            crate::app::file_ops::Removal::Delete,
            "a server has no Trash"
        );
        let paths = std::mem::take(&mut app.pending_delete.paths);
        app.display_modal = None;
        app.submit_file_op(&ctx, crate::fileops::FileOp::Delete(paths));
        run(&mut app, &ctx, "deleted there", &|_| {
            !served.join("uploaded.txt").exists()
        });

        // Edited, then removed.
        send(
            &ctx,
            Event::OpenConnect {
                tab,
                edit: Some(id.clone()),
            },
        );
        run(&mut app, &ctx, "editing", &|app| {
            app.tabs
                .core_view()
                .connect
                .as_ref()
                .is_some_and(|view| view.editing)
        });
        assert_eq!(
            app.tabs
                .core_view()
                .connect
                .as_ref()
                .map(|view| view.fields.host.clone()),
            Some("127.0.0.1".to_owned())
        );
        app.tabs.send_to_core(Event::RemoveConnection { id });
        app.tabs.send_to_core(Event::CancelConnect);
        assert_eq!(saved(&app), []);
        let _ = std::fs::remove_dir_all(&root);
    }
}
