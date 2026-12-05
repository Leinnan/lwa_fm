//! Changing a command's shortcut, as the core keeps shortcuts: pick a
//! command, record the keys, and answer when another command has them.
//! Drawn under the Keyboard page's list.
use dirfleet_core::app::{CommandId, CommandView, Event, KeymapView};
use egui::{Key, Modifiers, Ui};

use super::commands::ActionToPerform;
use super::ui;

/// A shortcut as egui shows shortcuts everywhere else; `None` for none.
fn shown(ui: &Ui, key: Option<&dirfleet_core::app::KeyView>) -> Option<String> {
    let shortcut = super::keymap::shortcut_of(key?)?;
    Some(ui.ctx().format_shortcut(&shortcut))
}

/// A shortcut the core wrote as text, as egui shows shortcuts.
fn shown_text(ui: &Ui, text: &str) -> Option<String> {
    let key = dirfleet_core::shortcut::parse_shown(text)?;
    shown(ui, Some(&dirfleet_core::app::KeyView::from(key)))
}

fn send(ctx: &egui::Context, event: Event) {
    ActionToPerform::CoreEvent(Box::new(event)).schedule(ctx);
}

/// What the Keyboard page needs of the core: every command with its
/// shortcut, and what the keyboard settings are in the middle of.
#[derive(Debug, Default, Clone)]
pub struct KeyboardCore {
    pub commands: Vec<CommandView>,
    pub keymap: KeymapView,
    pub plugin_shortcuts: Vec<dirfleet_core::app::PluginShortcutView>,
}

/// A key press as the core writes shortcuts: "Ctrl+Shift+K", Ctrl being
/// Cmd on a Mac and Control the Mac's Control key.
pub fn shortcut_text(modifiers: Modifiers, key: Key) -> String {
    let mut parts: Vec<&str> = Vec::new();
    if modifiers.command {
        parts.push("Ctrl");
    }
    if cfg!(target_os = "macos") && modifiers.ctrl {
        parts.push("Control");
    }
    if modifiers.alt {
        parts.push("Alt");
    }
    if modifiers.shift {
        parts.push("Shift");
    }
    parts.push(key.name());
    parts.join("+")
}

/// The keys pressed while a shortcut is recorded, taken so nothing else
/// acts on them.
fn take_pressed(ui: &Ui) -> Option<(Modifiers, Key)> {
    ui.input_mut(|input| {
        let index = input.events.iter().position(|event| {
            matches!(
                event,
                egui::Event::Key {
                    pressed: true,
                    repeat: false,
                    ..
                }
            )
        })?;
        match input.events.remove(index) {
            egui::Event::Key { key, modifiers, .. } => Some((modifiers, key)),
            _ => None,
        }
    })
}

/// The Keyboard page: every shortcut as the overlay lists them, each
/// command's keys clicked to record new ones, then the editor for what the
/// list doesn't show (commands without a shortcut, resetting them all).
pub fn keyboard_page(ui: &mut Ui, core: &KeyboardCore, choice: &mut Option<CommandId>) {
    let rows = super::keymap::command_rows(ui.ctx());
    let recording = core.keymap.recording;
    ui::settings_group(ui, "Application", |group| {
        for (command, keys) in &rows {
            let id = command.core_id();
            group.row(command.label(), None, |ui| {
                if id.is_some() && id == recording {
                    ui.strong("Press the new shortcut…");
                    return;
                }
                // Drawn right to left, so the preferred keys end up first.
                let caps: Vec<&str> = keys.iter().rev().map(String::as_str).collect();
                egui_mev_widgets::key_caps(ui, &caps);
                if let Some(id) = id {
                    let caps = ui.min_rect();
                    let response = ui
                        .interact(
                            caps,
                            ui.scope_id().with(("shortcut", id)),
                            egui::Sense::click(),
                        )
                        .on_hover_text("Click, then press the new shortcut");
                    if response.clicked() {
                        *choice = Some(id);
                        send(ui.ctx(), Event::EditShortcut { command: id });
                    }
                }
            });
        }
    });
    super::keymap::view_key_rows(ui, &core.plugin_shortcuts);
    editor(ui, core, choice);
}

/// The editor: the command chosen (`choice`), its shortcut and what can be
/// done with it.
#[allow(clippy::too_many_lines)]
pub fn editor(ui: &mut Ui, core: &KeyboardCore, choice: &mut Option<CommandId>) {
    // Only what egui binds: another shortcut for the rest would do nothing.
    let rebindable = super::keymap::rebindable();
    let commands: Vec<&CommandView> = core
        .commands
        .iter()
        .filter(|command| rebindable.contains(&command.id))
        .collect();
    let Some(first) = commands.first() else {
        return;
    };
    let keymap = &core.keymap;
    let chosen = keymap.recording.or(*choice).unwrap_or(first.id);
    let Some(command) = commands.iter().find(|command| command.id == chosen) else {
        return;
    };
    let current = shown(ui, command.key.as_ref()).unwrap_or_else(|| "None".to_owned());
    let detail = command.customized.then(|| {
        let usual = shown_text(ui, &command.default_shortcut).unwrap_or_else(|| "none".to_owned());
        format!("Usually {usual}")
    });
    let conflict_keys = keymap.conflict.as_ref().map(|conflict| {
        shown_text(ui, &conflict.shortcut).unwrap_or_else(|| conflict.shortcut.clone())
    });
    ui::settings_group(ui, "Change shortcuts", |group| {
        group.row("Command", None, |ui| {
            egui::ComboBox::from_id_salt("shortcut_command")
                .selected_text(&command.label)
                .width(220.0)
                .show_ui(ui, |ui| {
                    for each in &commands {
                        let text = shown(ui, each.key.as_ref()).map_or_else(
                            || each.label.clone(),
                            |keys| format!("{}  {keys}", each.label),
                        );
                        if ui.selectable_label(each.id == chosen, text).clicked() {
                            *choice = Some(each.id);
                            if keymap.recording.is_some() {
                                send(ui.ctx(), Event::CancelShortcut);
                            }
                        }
                    }
                });
        });
        group.row("Shortcut", detail.as_deref(), |ui| {
            if keymap.recording == Some(chosen) {
                ui.strong("Press the keys, or Escape to keep it");
                if ui.button("Cancel").clicked() {
                    send(ui.ctx(), Event::CancelShortcut);
                }
                match take_pressed(ui) {
                    Some((modifiers, Key::Escape)) if modifiers.is_none() => {
                        send(ui.ctx(), Event::CancelShortcut);
                    }
                    Some((modifiers, key)) => send(
                        ui.ctx(),
                        Event::SetShortcut {
                            command: chosen,
                            text: shortcut_text(modifiers, key),
                        },
                    ),
                    None => {}
                }
            } else {
                ui.monospace(&current);
                if ui.button("Record…").clicked() {
                    send(ui.ctx(), Event::EditShortcut { command: chosen });
                }
                if !command.shortcut.is_empty() && ui.button("Remove").clicked() {
                    send(
                        ui.ctx(),
                        Event::SetShortcut {
                            command: chosen,
                            text: String::new(),
                        },
                    );
                }
                if command.customized && ui.button("Reset").clicked() {
                    send(ui.ctx(), Event::ResetShortcut { command: chosen });
                }
            }
        });
        if !keymap.error.is_empty() {
            group.row("", None, |ui| {
                ui.colored_label(ui.visuals().error_fg_color, &keymap.error);
            });
        }
        if let Some(conflict) = &keymap.conflict {
            let keys = conflict_keys.clone().unwrap_or_default();
            let question = format!("{} has {keys}. Give it to this command?", conflict.holder);
            group.row(&question, None, |ui| {
                if ui.button("Give it").clicked() {
                    send(ui.ctx(), Event::ConfirmShortcut);
                }
                if ui.button("Keep it there").clicked() {
                    send(ui.ctx(), Event::CancelShortcut);
                }
            });
        }
        if keymap.customized > 0 {
            let changed = format!("{} shortcut(s) changed", keymap.customized);
            group.row(&changed, None, |ui| {
                if ui.button("Reset all").clicked() {
                    send(ui.ctx(), Event::ResetAllShortcuts);
                }
            });
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::app::core_link::CoreLink;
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

    fn core() -> KeyboardCore {
        let mut link = CoreLink::default();
        link.send(Event::NewWindow { path: None });
        KeyboardCore {
            commands: link.view().commands.clone(),
            keymap: link.view().keymap.clone(),
            plugin_shortcuts: Vec::new(),
        }
    }

    fn drawn(core: KeyboardCore) -> Harness<'static> {
        let mut choice = Some(CommandId::Back);
        Harness::builder()
            .with_size(egui::vec2(700.0, 400.0))
            .build_ui(move |ui| {
                crate::app::ui::configure_test(ui.ctx(), false);
                editor(ui, &core, &mut choice);
            })
    }

    #[test]
    fn a_shortcut_is_recorded_removed_and_given_away_through_the_core() {
        let _guard = egui_mev_test::snapshot_lock();
        let mut harness = drawn(core());
        harness.get_by_label("Record…").click();
        harness.run();
        harness.get_by_label("Remove").click();
        harness.run();
        assert_eq!(
            sent(&harness.ctx),
            [
                Event::EditShortcut {
                    command: CommandId::Back
                },
                Event::SetShortcut {
                    command: CommandId::Back,
                    text: String::new()
                },
            ]
        );

        // Recording: the next keys pressed are the shortcut.
        let mut recording = core();
        recording.keymap.recording = Some(CommandId::Back);
        let mut harness = drawn(recording);
        harness.key_press_modifiers(Modifiers::COMMAND | Modifiers::SHIFT, Key::B);
        harness.run();
        assert_eq!(
            sent(&harness.ctx),
            [Event::SetShortcut {
                command: CommandId::Back,
                text: "Ctrl+Shift+B".into()
            }]
        );

        // Another command has it: given away, or kept there.
        let mut asking = core();
        asking.keymap.conflict = Some(dirfleet_core::app::ShortcutConflictView {
            command: CommandId::Back,
            shortcut: "Ctrl+T".into(),
            holder: "New tab".into(),
        });
        let mut harness = drawn(asking);
        harness.get_by_label("Give it").click();
        harness.run();
        assert_eq!(sent(&harness.ctx), [Event::ConfirmShortcut]);
    }

    #[test]
    fn a_shortcut_is_recorded_from_its_own_line_in_the_list() {
        let _guard = egui_mev_test::snapshot_lock();
        let mut choice = None;
        let listed = core();
        let mut harness = Harness::builder()
            .with_size(egui::vec2(700.0, 2400.0))
            .build_ui(move |ui| {
                crate::app::ui::configure_test(ui.ctx(), false);
                keyboard_page(ui, &listed, &mut choice);
            });
        // Back's keys, as its line shows them.
        harness.get_by_label("Backspace").click();
        harness.run();
        assert_eq!(
            sent(&harness.ctx),
            [Event::EditShortcut {
                command: CommandId::Back
            }]
        );

        // While it records, its line says so.
        let mut recording = core();
        recording.keymap.recording = Some(CommandId::Back);
        let mut choice = None;
        let harness = Harness::builder()
            .with_size(egui::vec2(700.0, 2400.0))
            .build_ui(move |ui| {
                crate::app::ui::configure_test(ui.ctx(), false);
                keyboard_page(ui, &recording, &mut choice);
            });
        assert!(harness.query_by_label("Press the new shortcut…").is_some());
        assert!(harness.query_by_label("Backspace").is_none());
    }

    #[test]
    fn only_commands_egui_binds_can_be_changed() {
        let ids = crate::app::keymap::rebindable();
        assert!(ids.contains(&CommandId::Back));
        assert!(ids.contains(&CommandId::FindDuplicates), "unbound ones too");
        assert!(
            !ids.contains(&CommandId::QuickLook),
            "egui's view keeps Space"
        );
    }
}
