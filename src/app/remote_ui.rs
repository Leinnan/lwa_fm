//! Servers, as the core reaches them: its Connect dialog, the question
//! about a server's key, and the sidebar's Servers, drawn by egui.
use dirfleet_core::Location;
use dirfleet_core::app::{ConnectFields, Event, Secret};
use egui::{Context, Ui};

use super::App;
use super::commands::{ActionToPerform, ModalWindow};
use super::ui::{self, DialogButton};

fn send(event: Event) {
    ActionToPerform::CoreEvent(Box::new(event)).schedule();
}

/// The saved connection a place is on, when it is on a server.
pub fn connection_of(path: &str) -> Option<String> {
    match Location::parse(path) {
        Location::Remote { connection, .. } => Some(connection),
        _ => None,
    }
}

/// The toolbar's server entries: Connect to Server…, and Edit This
/// Server… while the tab is on one.
pub fn server_menu_items(ui: &mut Ui, tab: u32, shown: Option<&str>) {
    if ui.button("Connect to server…").clicked() {
        send(Event::OpenConnect { tab, edit: None });
        ui.close();
    }
    if let Some(id) = shown.and_then(connection_of)
        && ui.button("Edit this server…").clicked()
    {
        send(Event::OpenConnect {
            tab,
            edit: Some(id),
        });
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
        let servers: Vec<dirfleet_core::app::SidebarItem> = self
            .tabs
            .core_view()
            .window(window)
            .into_iter()
            .flat_map(|window| window.sidebar.iter())
            .flat_map(|section| section.items.iter())
            .filter(|item| connection_of(&item.path).is_some())
            .cloned()
            .collect();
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
                send(Event::Navigate {
                    tab: tab.number(),
                    path: server.path.clone(),
                });
            }
            let id = connection_of(&server.path).unwrap_or_default();
            response.context_menu(|ui| {
                if server.eject.is_some() && ui.button("Disconnect").clicked() {
                    send(Event::DisconnectServer { id: id.clone() });
                    ui.close();
                }
                if ui.button("Edit server…").clicked() {
                    send(Event::OpenConnect {
                        tab: tab.number(),
                        edit: Some(id.clone()),
                    });
                    ui.close();
                }
            });
        }
    }

    /// Draws the core's Connect dialog.
    pub(crate) fn connect_ui(&mut self, ctx: &Context) {
        let Some(view) = self.tabs.core_view().connect.clone() else {
            ActionToPerform::CloseActiveModalWindow.schedule();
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
            ActionToPerform::CloseActiveModalWindow.schedule();
        } else {
            ctx.data_mut(|data| data.insert_temp(secret_id, (secret, remember)));
        }
    }

    /// Asks whether a server showing a key nobody accepted is the right one.
    pub(crate) fn host_key_ui(&mut self, ctx: &Context) {
        let Some(view) = self.tabs.core_view().host_key.clone() else {
            ActionToPerform::CloseActiveModalWindow.schedule();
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
            ActionToPerform::CloseActiveModalWindow.schedule();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::app::commands::COMMANDS_QUEUE;
    use crate::app::dock::{TabData, Workspace};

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
        while COMMANDS_QUEUE.pop().is_some() {}
        let here = std::env::temp_dir();
        let mut app = App {
            tabs: Workspace::from_tabs(vec![TabData::from_path(&here)]),
            ..Default::default()
        };
        let ctx = Context::default();
        app.drain_command_queue(&ctx);
        let tab = app.tabs.get_current_index().expect("tab").number();

        // As the toolbar's Connect to server… does.
        send(Event::OpenConnect { tab, edit: None });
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
        let servers: Vec<String> = app
            .tabs
            .core_view()
            .window(window)
            .into_iter()
            .flat_map(|window| window.sidebar.iter())
            .flat_map(|section| section.items.iter())
            .filter(|item| connection_of(&item.path).is_some())
            .map(|item| item.title.clone())
            .collect();
        assert_eq!(servers, ["Nowhere"]);
        app.tabs.send_to_core(Event::CancelConnect);
        assert!(app.tabs.core_view().connect.is_none());
        while COMMANDS_QUEUE.pop().is_some() {}
    }
}
