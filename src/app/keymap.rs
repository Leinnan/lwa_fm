//! App-wide keyboard shortcuts.
//!
//! Every shortcut that is not tied to the file view's rows lives here, so the
//! help overlay, menus and tooltips can show the same key combinations that
//! actually run. Bindings follow Windows Explorer where it has one.
//!
//! The shared core owns the shortcut of each command it knows, the user's or
//! its own ([`follow_core`]); the egui app asks it for the shortcuts written
//! for other systems on a Mac too, with Cmd for Ctrl. [`BINDINGS`] adds the
//! second shortcuts of those commands (while the user has not changed the
//! command's), and binds the commands only egui has.

use std::sync::Arc;

use dirfleet_core::app::{CommandId, CommandView};

use egui::{Context, Key, Modifiers, PointerButton};
use egui_mev_commands::{Binding, HelpSection, Keymap};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Command {
    Back,
    Forward,
    Up,
    Refresh,
    FocusSearch,
    DeepSearch,
    FocusAddress,
    Palette,
    Settings,
    ToggleSidebar,
    ToggleInspector,
    ToggleHidden,
    ViewList,
    ViewGrid,
    NewTab,
    NewWindow,
    CloseTab,
    NextTab,
    PreviousTab,
    ShortcutHelp,
    Delete,
    DeletePermanently,
    Rename,
    NewFolder,
    Duplicate,
    Undo,
    Redo,
    Cut,
    Copy,
    Paste,
    CopyAsPath,
    SaveSearch,
    /// Toggles "match case" in the open search.
    MatchCase,
    /// Reverses the open search filter so non-matching items are shown.
    InvertFilter,
    /// Ctrl+1..8 select that tab; Ctrl+9 the last one.
    SelectTab(u8),
    ReopenClosedTab,
    /// Copy the selection into the folder the window's other pane shows.
    CopyToOtherPane,
    MoveToOtherPane,
    /// The focused pane and the other pane change places.
    SwapPanes,
    /// The other pane shows the focused tab's folder too.
    MirrorPane,
    /// Select the rows a name pattern matches.
    SelectByPattern,
    /// Select every row with the extension of the selected ones.
    SelectSameExtension,
    /// Look for files with the same bytes in the folder: a results tab.
    FindDuplicates,
    /// Compare the folders the window's two panes show: a results tab.
    CompareFolders,
    #[cfg(feature = "profiling")]
    Profiler,
}

impl Command {
    /// The core's command with the same meaning, whose shortcut the core keeps.
    pub const fn core_id(self) -> Option<CommandId> {
        Some(match self {
            Self::Back => CommandId::Back,
            Self::Forward => CommandId::Forward,
            Self::Up => CommandId::Up,
            Self::Refresh => CommandId::Refresh,
            Self::FocusSearch => CommandId::Find,
            Self::DeepSearch => CommandId::DeepFind,
            Self::FocusAddress => CommandId::GoToFolder,
            Self::Palette => CommandId::Palette,
            Self::Settings => CommandId::Settings,
            Self::ToggleSidebar => CommandId::ToggleSidebar,
            Self::ToggleInspector => CommandId::ToggleInspector,
            Self::ToggleHidden => CommandId::ToggleHidden,
            Self::ViewList => CommandId::ViewList,
            Self::ViewGrid => CommandId::ViewIcons,
            Self::NewTab => CommandId::NewTab,
            Self::NewWindow => CommandId::NewWindow,
            Self::CloseTab => CommandId::CloseTab,
            Self::ReopenClosedTab => CommandId::ReopenClosedTab,
            Self::ShortcutHelp => CommandId::ShortcutHelp,
            Self::Delete => CommandId::MoveToTrash,
            Self::DeletePermanently => CommandId::DeleteImmediately,
            Self::Rename => CommandId::Rename,
            Self::NewFolder => CommandId::NewFolder,
            Self::Duplicate => CommandId::Duplicate,
            Self::Undo => CommandId::Undo,
            Self::Redo => CommandId::Redo,
            Self::Cut => CommandId::Cut,
            Self::Copy => CommandId::Copy,
            Self::Paste => CommandId::Paste,
            Self::CopyAsPath => CommandId::CopyAsPath,
            Self::SaveSearch => CommandId::SaveSearch,
            Self::CopyToOtherPane => CommandId::CopyToOtherPane,
            Self::MoveToOtherPane => CommandId::MoveToOtherPane,
            Self::SwapPanes => CommandId::SwapPanes,
            Self::MirrorPane => CommandId::MirrorPane,
            Self::SelectByPattern => CommandId::SelectByPattern,
            Self::SelectSameExtension => CommandId::SelectSameExtension,
            Self::FindDuplicates => CommandId::FindDuplicates,
            Self::CompareFolders => CommandId::CompareFolders,
            Self::InvertFilter => CommandId::InvertFilter,
            Self::NextTab | Self::PreviousTab | Self::MatchCase | Self::SelectTab(_) => {
                return None;
            }
            #[cfg(feature = "profiling")]
            Self::Profiler => return None,
        })
    }

    /// egui's command for the core's `id`, when egui has one.
    pub fn from_core(id: CommandId) -> Option<Self> {
        BINDINGS
            .iter()
            .map(|binding| binding.command)
            .chain(UNBOUND.iter().copied())
            .find(|command| command.core_id() == Some(id))
    }

    pub const fn label(self) -> &'static str {
        match self {
            Self::Back => "Back",
            Self::Forward => "Forward",
            Self::Up => "Up to parent folder",
            Self::Refresh => "Refresh",
            Self::FocusSearch => "Search",
            Self::DeepSearch => "Search subfolders",
            Self::FocusAddress => "Edit path",
            Self::Palette => "Commands",
            Self::Settings => "Settings",
            Self::ToggleSidebar => "Toggle sidebar",
            Self::ToggleInspector => "Toggle inspector",
            Self::ToggleHidden => "Show hidden items",
            Self::ViewList => "List view",
            Self::ViewGrid => "Grid view",
            Self::NewTab => "New tab",
            Self::NewWindow => "New window",
            Self::CloseTab => "Close tab",
            Self::NextTab => "Next tab",
            Self::PreviousTab => "Previous tab",
            Self::ShortcutHelp => "Keyboard shortcuts",
            Self::Delete => "Delete",
            Self::DeletePermanently => "Delete permanently",
            Self::Rename => "Rename",
            Self::NewFolder => "New folder",
            Self::Duplicate => "Duplicate",
            Self::Undo => "Undo",
            Self::Redo => "Redo",
            Self::Cut => "Cut",
            Self::Copy => "Copy",
            Self::Paste => "Paste",
            Self::CopyAsPath => "Copy as path",
            Self::SaveSearch => "Save search",
            Self::MatchCase => "Match case",
            Self::InvertFilter => "Invert search filter",
            Self::SelectTab(9) => "Go to the last tab",
            Self::SelectTab(_) => "Go to tab 1–8",
            Self::ReopenClosedTab => "Reopen closed tab",
            Self::CopyToOtherPane => "Copy to other pane",
            Self::MoveToOtherPane => "Move to other pane",
            Self::SwapPanes => "Swap panes",
            Self::MirrorPane => "Show this folder in the other pane",
            Self::SelectByPattern => "Select by pattern…",
            Self::SelectSameExtension => "Select same extension",
            Self::FindDuplicates => "Find duplicates",
            Self::CompareFolders => "Compare the two panes",
            #[cfg(feature = "profiling")]
            Self::Profiler => "Profiler",
        }
    }
}

const fn bind(modifiers: Modifiers, key: Key, command: Command, in_text: bool) -> Binding<Command> {
    let binding = Binding::new(modifiers, key, command);
    if in_text { binding.in_text() } else { binding }
}

const NONE: Modifiers = Modifiers::NONE;
const CMD: Modifiers = Modifiers::COMMAND;
const ALT: Modifiers = Modifiers::ALT;
const CMD_SHIFT: Modifiers = Modifiers::COMMAND.plus(Modifiers::SHIFT);
const CMD_ALT: Modifiers = Modifiers::COMMAND.plus(Modifiers::ALT);

/// The app's own bindings, in the order the shortcut list shows them. The
/// first binding of a command is the one shown in menus. Where the core
/// knows the command, its shortcut takes the first binding's place.
pub const BINDINGS: &[Binding<Command>] = &[
    bind(ALT, Key::ArrowLeft, Command::Back, false),
    bind(NONE, Key::Backspace, Command::Back, false),
    bind(ALT, Key::ArrowRight, Command::Forward, false),
    bind(ALT, Key::ArrowUp, Command::Up, false),
    bind(NONE, Key::F5, Command::Refresh, true),
    bind(CMD, Key::R, Command::Refresh, false),
    bind(CMD, Key::F, Command::FocusSearch, true),
    bind(CMD_SHIFT, Key::F, Command::DeepSearch, true),
    bind(NONE, Key::F3, Command::FocusSearch, true),
    bind(CMD, Key::E, Command::FocusSearch, true),
    bind(CMD, Key::L, Command::FocusAddress, true),
    bind(ALT, Key::D, Command::FocusAddress, true),
    bind(NONE, Key::F4, Command::FocusAddress, true),
    bind(CMD_SHIFT, Key::P, Command::Palette, true),
    bind(CMD, Key::K, Command::Palette, true),
    bind(CMD, Key::Comma, Command::Settings, true),
    bind(CMD_ALT, Key::S, Command::ToggleSidebar, true),
    bind(CMD_ALT, Key::I, Command::ToggleInspector, true),
    bind(CMD, Key::H, Command::ToggleHidden, false),
    bind(CMD_SHIFT, Key::Num1, Command::ViewList, false),
    bind(CMD_SHIFT, Key::Num2, Command::ViewGrid, false),
    bind(CMD_SHIFT, Key::T, Command::ReopenClosedTab, true),
    bind(CMD, Key::T, Command::NewTab, true),
    bind(CMD, Key::N, Command::NewWindow, true),
    bind(CMD, Key::W, Command::CloseTab, true),
    bind(CMD_SHIFT, Key::Tab, Command::PreviousTab, true),
    bind(CMD, Key::Tab, Command::NextTab, true),
    bind(NONE, Key::Delete, Command::Delete, false),
    bind(
        Modifiers::SHIFT,
        Key::Delete,
        Command::DeletePermanently,
        false,
    ),
    bind(NONE, Key::F2, Command::Rename, false),
    bind(CMD_SHIFT, Key::N, Command::NewFolder, false),
    bind(CMD, Key::D, Command::Duplicate, false),
    bind(CMD, Key::Z, Command::Undo, false),
    bind(CMD, Key::Y, Command::Redo, false),
    bind(CMD_SHIFT, Key::Z, Command::Redo, false),
    bind(CMD, Key::X, Command::Cut, false),
    bind(CMD_SHIFT, Key::C, Command::CopyAsPath, false),
    bind(CMD, Key::C, Command::Copy, false),
    bind(CMD, Key::V, Command::Paste, false),
    bind(CMD, Key::S, Command::SaveSearch, true),
    bind(ALT, Key::C, Command::MatchCase, true),
    bind(ALT, Key::I, Command::InvertFilter, true),
    bind(CMD, Key::Num1, Command::SelectTab(1), true),
    bind(CMD, Key::Num2, Command::SelectTab(2), true),
    bind(CMD, Key::Num3, Command::SelectTab(3), true),
    bind(CMD, Key::Num4, Command::SelectTab(4), true),
    bind(CMD, Key::Num5, Command::SelectTab(5), true),
    bind(CMD, Key::Num6, Command::SelectTab(6), true),
    bind(CMD, Key::Num7, Command::SelectTab(7), true),
    bind(CMD, Key::Num8, Command::SelectTab(8), true),
    bind(CMD, Key::Num9, Command::SelectTab(9), true),
    bind(NONE, Key::F1, Command::ShortcutHelp, true),
    bind(CMD, Key::Slash, Command::ShortcutHelp, false),
    bind(Modifiers::SHIFT, Key::F5, Command::CopyToOtherPane, false),
    bind(Modifiers::SHIFT, Key::F6, Command::MoveToOtherPane, false),
    bind(CMD, Key::U, Command::SwapPanes, false),
    bind(CMD_SHIFT, Key::A, Command::SelectByPattern, false),
    #[cfg(feature = "profiling")]
    bind(CMD_ALT, Key::F12, Command::Profiler, true),
];

/// Commands without a shortcut of their own, which the palette still offers.
pub const UNBOUND: &[Command] = &[
    Command::MirrorPane,
    Command::SelectSameExtension,
    Command::FindDuplicates,
    Command::CompareFolders,
];

/// The core's commands egui binds: those whose shortcut can be changed here.
pub fn rebindable() -> Vec<CommandId> {
    let mut ids: Vec<CommandId> = Vec::new();
    for command in BINDINGS
        .iter()
        .map(|binding| binding.command)
        .chain(UNBOUND.iter().copied())
    {
        if let Some(id) = command.core_id()
            && !ids.contains(&id)
        {
            ids.push(id);
        }
    }
    ids
}

/// Keys handled by the file view itself, listed in the shortcut overlay.
pub const VIEW_KEYS: &[(&str, &str)] = &[
    ("↑ ↓ ← →, Home, End, PgUp, PgDn", "Move between items"),
    ("Shift + movement", "Extend the selection"),
    ("Ctrl + movement", "Move without selecting"),
    ("Ctrl+Space", "Toggle the focused item"),
    ("Space", "Quick Look: preview the focused item"),
    ("Ctrl+A", "Select all"),
    ("Ctrl+Shift+I", "Invert selection"),
    ("Esc", "Clear the selection"),
    ("Type a name", "Jump to a matching item"),
    ("Enter", "Open the selected items"),
    ("Ctrl+Enter, middle-click", "Open folders in a new tab"),
    (
        "Click / Ctrl+click / Shift+click",
        "Select / toggle / select range",
    ),
    ("Mouse back / forward buttons", "Back / Forward"),
];

/// The keymap a context uses, and the core's commands it was made from:
/// [`BINDINGS`] until the core has said its shortcuts.
#[derive(Clone)]
struct InUse {
    keymap: Arc<Keymap<Command>>,
    followed: Arc<Vec<CommandView>>,
}

fn in_use_id() -> egui::Id {
    egui::Id::unique("dirfleet_keymap")
}

fn in_use(ctx: &Context) -> InUse {
    ctx.data_mut(|data| {
        data.get_temp_mut_or_insert_with(in_use_id(), || InUse {
            keymap: Arc::new(Keymap::new(BINDINGS.iter().cloned())),
            followed: Arc::default(),
        })
        .clone()
    })
}

fn keymap(ctx: &Context) -> Arc<Keymap<Command>> {
    in_use(ctx).keymap
}

/// Makes the keymap from the core's commands when they changed: a user's
/// shortcut is seen at once, wherever it was set.
pub fn follow_core(ctx: &Context, commands: &[CommandView]) {
    if commands.is_empty() || in_use(ctx).followed.as_slice() == commands {
        return;
    }
    let in_use = InUse {
        keymap: Arc::new(Keymap::new(bindings_with(commands))),
        followed: Arc::new(commands.to_vec()),
    };
    ctx.data_mut(|data| data.insert_temp(in_use_id(), in_use));
}

/// The core's key as an egui shortcut.
pub fn shortcut_of(key: &dirfleet_core::app::KeyView) -> Option<egui::KeyboardShortcut> {
    let mut modifiers = Modifiers::NONE;
    if key.command {
        modifiers = modifiers.plus(Modifiers::COMMAND);
    }
    if key.control {
        modifiers = modifiers.plus(Modifiers::CTRL);
    }
    if key.alt {
        modifiers = modifiers.plus(Modifiers::ALT);
    }
    if key.shift {
        modifiers = modifiers.plus(Modifiers::SHIFT);
    }
    Some(egui::KeyboardShortcut::new(
        modifiers,
        Key::from_name(&key.key)?,
    ))
}

/// [`BINDINGS`], with each of the core's commands bound to the core's
/// shortcut, and others' bindings of that shortcut left out. A command the
/// user has not changed keeps its second shortcuts.
fn bindings_with(commands: &[CommandView]) -> Vec<Binding<Command>> {
    let core = |command: Command| {
        let id = command.core_id()?;
        commands.iter().find(|view| view.id == id)
    };
    let taken: Vec<(egui::KeyboardShortcut, CommandId)> = commands
        .iter()
        .filter_map(|view| Some((shortcut_of(view.key.as_ref()?)?, view.id)))
        .collect();
    let mut done: Vec<Command> = Vec::new();
    let mut bindings = Vec::new();
    for binding in BINDINGS {
        let command = binding.command;
        let held = taken
            .iter()
            .find(|(shortcut, _)| *shortcut == binding.shortcut)
            .map(|(_, id)| *id);
        let Some(view) = core(command) else {
            if held.is_none() {
                bindings.push(binding.clone());
            }
            continue;
        };
        if !done.contains(&command) {
            done.push(command);
            if let Some(shortcut) = view.key.as_ref().and_then(shortcut_of) {
                bindings.push(Binding {
                    shortcut,
                    command,
                    in_text: binding.in_text,
                });
            }
        }
        let primary = view.key.as_ref().and_then(shortcut_of);
        if !view.customized && held.is_none() && primary != Some(binding.shortcut) {
            bindings.push(binding.clone());
        }
    }
    bindings
}

/// Returns the commands whose shortcuts were pressed this frame and consumes
/// their key events. Modifiers must match exactly, so Ctrl+Shift+Tab never
/// also triggers Ctrl+Tab.
pub fn pressed(ctx: &Context) -> Vec<Command> {
    let mut commands = keymap(ctx).pressed(ctx);
    ctx.input(|input| {
        if input.pointer.button_pressed(PointerButton::Extra1) {
            commands.push(Command::Back);
        }
        if input.pointer.button_pressed(PointerButton::Extra2) {
            commands.push(Command::Forward);
        }
    });
    commands
}

/// What a cut, copy or paste key asks of a text field.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum ClipboardKey {
    Cut,
    Copy,
    Paste,
}

/// The clipboard key `key` with `modifiers` is, as the window system has
/// them: Cmd/Ctrl+X/C/V, the keys named Cut, Copy and Paste, and on Windows
/// also Shift+Delete, Ctrl+Insert and Shift+Insert.
fn clipboard_key(key: Key, modifiers: Modifiers) -> Option<ClipboardKey> {
    let windows = cfg!(target_os = "windows");
    let command = modifiers.command_only();
    match key {
        Key::Cut => Some(ClipboardKey::Cut),
        Key::Copy => Some(ClipboardKey::Copy),
        Key::Paste => Some(ClipboardKey::Paste),
        Key::X if command => Some(ClipboardKey::Cut),
        Key::C if command => Some(ClipboardKey::Copy),
        Key::V if command => Some(ClipboardKey::Paste),
        Key::Delete if windows && modifiers.shift => Some(ClipboardKey::Cut),
        Key::Insert if windows && modifiers.ctrl => Some(ClipboardKey::Copy),
        Key::Insert if windows && modifiers.shift => Some(ClipboardKey::Paste),
        _ => None,
    }
}

/// Turns the cut, copy and paste keys into clipboard events while a text
/// field has the keyboard. Call it first in a window's frame.
///
/// The window passes these keys on as key presses (`clipboard_shortcuts` is
/// off in `main`), so that they reach the keymap whatever the clipboard
/// holds. Left to the window, Cmd+V arrived only as a paste of the
/// clipboard's text, and files copied here put no text there: pasting them
/// with the keyboard did nothing. A text field reads clipboard events, though,
/// so its keys are made into those here.
pub fn clipboard_keys_for_text(ctx: &Context) {
    clipboard_keys_with(ctx, || {
        arboard::Clipboard::new()
            .and_then(|mut clipboard| clipboard.get_text())
            .ok()
    });
}

fn clipboard_keys_with(ctx: &Context, text: impl Fn() -> Option<String>) {
    if !ctx.text_edit_focused() {
        return;
    }
    ctx.input_mut(|input| {
        for event in &mut input.events {
            let egui::Event::Key {
                key,
                modifiers,
                pressed: true,
                ..
            } = event
            else {
                continue;
            };
            *event = match clipboard_key(*key, *modifiers) {
                Some(ClipboardKey::Cut) => egui::Event::Cut,
                Some(ClipboardKey::Copy) => egui::Event::Copy,
                Some(ClipboardKey::Paste) => {
                    // Nothing to paste: the key does nothing, as before.
                    let Some(text) = text().filter(|text| !text.is_empty()) else {
                        continue;
                    };
                    egui::Event::Paste(text.replace("\r\n", "\n"))
                }
                None => continue,
            };
        }
    });
}

/// The first shortcut bound to `command`, formatted for this platform.
pub fn shortcut_text(ctx: &Context, command: Command) -> Option<String> {
    keymap(ctx).shortcut_text(ctx, &command)
}

/// A tooltip like "Back  Alt+Left".
pub fn tooltip(ctx: &Context, command: Command) -> String {
    keymap(ctx).tooltip(ctx, command.label(), &command)
}

/// A menu entry that runs `command` and shows its shortcut, so menus and the
/// keyboard always do the same thing.
pub fn menu_button(ui: &mut egui::Ui, command: Command) {
    let mut button = egui::Button::new(command.label());
    if let Some(shortcut) = shortcut_text(ui.ctx(), command) {
        button = button.shortcut_text(shortcut);
    }
    if ui.add(button).clicked() {
        crate::app::commands::ActionToPerform::RunCommand(command).schedule(ui.ctx());
        ui.close();
    }
}

/// Like [`menu_button`] with a custom label (e.g. "Undo rename"), disabled
/// when `enabled` is false.
pub fn menu_button_labeled(ui: &mut egui::Ui, command: Command, label: &str, enabled: bool) {
    let mut button = egui::Button::new(label);
    if let Some(shortcut) = shortcut_text(ui.ctx(), command) {
        button = button.shortcut_text(shortcut);
    }
    if ui.add_enabled(enabled, button).clicked() {
        crate::app::commands::ActionToPerform::RunCommand(command).schedule(ui.ctx());
        ui.close();
    }
}

/// Like [`menu_button`], drawn as a checkbox reflecting `checked`.
pub fn menu_toggle(ui: &mut egui::Ui, command: Command, checked: bool) {
    let mut button = egui::Button::selectable(checked, command.label());
    if let Some(shortcut) = shortcut_text(ui.ctx(), command) {
        button = button.shortcut_text(shortcut);
    }
    if ui.add(button).clicked() {
        crate::app::commands::ActionToPerform::RunCommand(command).schedule(ui.ctx());
        ui.close();
    }
}

/// Every shortcut as a settings row with key caps: the Settings → Keyboard
/// page and the shortcut overlay show the same list.
/// Each command of the keymap with the shortcuts that run it, formatted for
/// this platform, the preferred one first: the rows of the shortcut list.
pub fn command_rows(ctx: &Context) -> Vec<(Command, Vec<String>)> {
    let mut rows: Vec<(Command, Vec<String>)> = Vec::new();
    for binding in keymap(ctx).bindings() {
        let keys = ctx.format_shortcut(&binding.shortcut);
        match rows
            .iter_mut()
            .find(|(command, _)| command.label() == binding.command.label())
        {
            Some((_, all)) => all.push(keys),
            None => rows.push((binding.command, vec![keys])),
        }
    }
    rows
}

/// The rows of keys the file view handles itself, after the commands'.
pub fn view_key_rows(ui: &mut egui::Ui, plugins: &[dirfleet_core::app::PluginShortcutView]) {
    egui_mev_commands::shortcut_rows(ui, &[HelpSection::from_keys("Files", VIEW_KEYS)]);
    super::plugins_ui::shortcut_rows(ui, plugins);
}

pub fn shortcut_rows(ui: &mut egui::Ui, plugins: &[dirfleet_core::app::PluginShortcutView]) {
    let sections = [
        HelpSection::from_keymap(ui.ctx(), "Application", &keymap(ui.ctx()), |command| {
            Some(command.label().into())
        }),
        HelpSection::from_keys("Files", VIEW_KEYS),
    ];
    egui_mev_commands::shortcut_rows(ui, &sections);
    super::plugins_ui::shortcut_rows(ui, plugins);
}

/// Draws the keyboard shortcut overlay. Returns `true` when it should close.
pub fn help_ui(ctx: &Context, plugins: &[dirfleet_core::app::PluginShortcutView]) -> bool {
    let mut close = false;
    let modal = egui::Modal::new(egui::Id::unique("keyboard_shortcuts")).show(ctx, |ui| {
        ui.set_width((ctx.content_rect().width() - 64.0).clamp(300.0, 560.0));
        ui.heading("Keyboard shortcuts");
        egui::ScrollArea::vertical()
            .max_height(ctx.content_rect().height() - 160.0)
            .show(ui, |ui| shortcut_rows(ui, plugins));
        ui.separator();
        if ui.button("Close").clicked() {
            close = true;
        }
    });
    close || modal.should_close()
}

#[cfg(test)]
mod tests {
    use super::{BINDINGS, Command, CommandId, bindings_with, pressed};
    use crate::app::core_link::CoreLink;
    use dirfleet_core::app::Event as CoreEvent;

    /// The core's commands as the egui app has them.
    fn core_commands(link: &mut CoreLink) -> Vec<dirfleet_core::app::CommandView> {
        link.send(CoreEvent::NewWindow { path: None });
        link.view().commands.clone()
    }

    #[test]
    fn the_core_s_shortcuts_are_the_ones_egui_always_had() {
        let mut link = CoreLink::default();
        let bindings = bindings_with(&core_commands(&mut link));
        let shown = |bindings: &[egui_mev_commands::Binding<Command>]| {
            bindings
                .iter()
                .map(|binding| (binding.shortcut, binding.command, binding.in_text))
                .collect::<Vec<_>>()
        };
        assert_eq!(shown(&bindings), shown(BINDINGS));
    }

    #[test]
    fn a_shortcut_the_user_gave_in_the_core_replaces_the_command_s_own() {
        let mut link = CoreLink::default();
        core_commands(&mut link);
        link.send(CoreEvent::SetShortcut {
            command: CommandId::Back,
            text: "Ctrl+B".into(),
        });
        let bindings = bindings_with(&link.view().commands);
        let back: Vec<egui::KeyboardShortcut> = bindings
            .iter()
            .filter(|binding| binding.command == Command::Back)
            .map(|binding| binding.shortcut)
            .collect();
        assert_eq!(
            back,
            [egui::KeyboardShortcut::new(Modifiers::COMMAND, Key::B)],
            "Alt+Left and Backspace went with the change"
        );
        assert!(
            bindings
                .iter()
                .any(|binding| binding.command == Command::Forward),
            "the others stay"
        );
    }
    use egui::{Event, Key, Modifiers, RawInput};

    fn press(ctx: &egui::Context, modifiers: Modifiers, key: Key) -> Vec<Command> {
        let mut commands = Vec::new();
        let input = RawInput {
            events: vec![Event::Key {
                key,
                physical_key: None,
                pressed: true,
                repeat: false,
                modifiers,
            }],
            ..Default::default()
        };
        let mut output = ctx.run_ui(input, |ui| commands = pressed(ui.ctx()));
        output.textures_delta.clear();
        commands
    }

    #[test]
    fn modifiers_must_match_exactly() {
        let ctx = egui::Context::default();
        assert_eq!(
            press(&ctx, Modifiers::COMMAND | Modifiers::SHIFT, Key::Tab),
            vec![Command::PreviousTab]
        );
        assert_eq!(
            press(&ctx, Modifiers::COMMAND, Key::Tab),
            vec![Command::NextTab]
        );
        assert_eq!(
            press(&ctx, Modifiers::ALT, Key::ArrowLeft),
            vec![Command::Back]
        );
        assert_eq!(press(&ctx, Modifiers::NONE, Key::ArrowLeft), Vec::new());
    }

    fn clipboard(ctx: &egui::Context, modifiers: Modifiers, event: Event) -> Vec<Command> {
        let mut commands = Vec::new();
        let input = RawInput {
            events: vec![Event::ModifiersChanged(modifiers), event],
            ..Default::default()
        };
        let mut output = ctx.run_ui(input, |ui| commands = pressed(ui.ctx()));
        output.textures_delta.clear();
        commands
    }

    /// The cut, copy and paste keys as the app's windows pass them on: key
    /// presses, whatever the clipboard holds.
    #[test]
    fn clipboard_keys_run_their_shortcuts() {
        let ctx = egui::Context::default();
        let key = |key: Key| Event::Key {
            key,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers: Modifiers::COMMAND,
        };
        assert_eq!(
            clipboard(&ctx, Modifiers::COMMAND, key(Key::V)),
            vec![Command::Paste]
        );
        assert_eq!(
            clipboard(&ctx, Modifiers::COMMAND, key(Key::C)),
            vec![Command::Copy]
        );
        assert_eq!(
            clipboard(&ctx, Modifiers::COMMAND, key(Key::X)),
            vec![Command::Cut]
        );
    }

    /// While a text field has the keyboard the same keys cut, copy and
    /// paste its text, and run no command on the files.
    #[test]
    fn clipboard_keys_edit_a_focused_text_field() {
        let ctx = egui::Context::default();
        let mut text = String::from("name");
        let id = egui::Id::unique("field");
        let frame = |events: Vec<Event>, text: &mut String| {
            let mut commands = Vec::new();
            let input = RawInput {
                events,
                ..Default::default()
            };
            let mut output = ctx.run_ui(input, |ui| {
                super::clipboard_keys_with(ui.ctx(), || Some(" pasted".to_owned()));
                commands = pressed(ui.ctx());
                let field = ui.add(egui::TextEdit::singleline(text).id(id));
                field.request_focus();
            });
            output.textures_delta.clear();
            commands
        };
        // A frame for the field to take the keyboard.
        assert_eq!(frame(Vec::new(), &mut text), Vec::new());
        let paste = Event::Key {
            key: Key::V,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers: Modifiers::COMMAND,
        };
        let commands = frame(
            vec![Event::ModifiersChanged(Modifiers::COMMAND), paste],
            &mut text,
        );
        assert_eq!(commands, Vec::new(), "the files are left alone");
        assert_eq!(text, "name pasted");
    }

    /// A host that sends clipboard events instead (egui-winit by default)
    /// runs the same shortcuts.
    #[test]
    fn clipboard_events_run_their_shortcuts() {
        let ctx = egui::Context::default();
        assert_eq!(
            clipboard(&ctx, Modifiers::COMMAND, Event::Cut),
            vec![Command::Cut]
        );
        assert_eq!(
            clipboard(&ctx, Modifiers::COMMAND, Event::Copy),
            vec![Command::Copy]
        );
        assert_eq!(
            clipboard(&ctx, Modifiers::COMMAND | Modifiers::SHIFT, Event::Copy),
            vec![Command::CopyAsPath]
        );
        assert_eq!(
            clipboard(&ctx, Modifiers::COMMAND, Event::Paste("x".into())),
            vec![Command::Paste]
        );
        if cfg!(windows) {
            assert_eq!(
                clipboard(&ctx, Modifiers::SHIFT, Event::Cut),
                vec![Command::DeletePermanently]
            );
        }
    }

    #[test]
    fn every_shortcut_is_bound_once() {
        for (index, binding) in BINDINGS.iter().enumerate() {
            assert!(
                BINDINGS[..index]
                    .iter()
                    .all(|other| other.shortcut != binding.shortcut),
                "{:?} is bound twice",
                binding.shortcut
            );
        }
    }
}
