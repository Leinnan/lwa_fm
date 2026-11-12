import App
import AppKit
import SwiftUI

extension Core {
    /// The shortcut `command` has now, the app's or the user's, for its menu
    /// item; nil for none.
    func shortcut(_ command: CommandId) -> KeyboardShortcut? {
        guard let key = view.commands.first(where: { $0.id == command })?.key,
              let character = menuCharacter(forKey: key.key) else { return nil }
        var modifiers: EventModifiers = []
        if key.command { modifiers.insert(.command) }
        if key.control { modifiers.insert(.control) }
        if key.alt { modifiers.insert(.option) }
        if key.shift { modifiers.insert(.shift) }
        return KeyboardShortcut(KeyEquivalent(character), modifiers: modifiers)
    }
}

/// A key press as the core reads shortcuts: "Cmd+Shift+K", "Alt+F5". nil
/// for a press of modifiers alone or of a key the core has no name for.
func shortcutText(_ event: NSEvent) -> String? {
    let named: [UInt16: String] = [
        123: "Left", 124: "Right", 125: "Down", 126: "Up", 36: "Enter", 76: "Enter", 48: "Tab",
        49: "Space", 51: "Backspace", 117: "Delete", 115: "Home", 119: "End", 116: "PageUp",
        121: "PageDown", 114: "Insert",
        122: "F1", 120: "F2", 99: "F3", 118: "F4", 96: "F5", 97: "F6", 98: "F7", 100: "F8",
        101: "F9", 109: "F10", 103: "F11", 111: "F12", 105: "F13", 107: "F14", 113: "F15",
    ]
    let punctuation: [Character: String] = [
        ",": "Comma", ".": "Period", "-": "Minus", "=": "Equals", ";": "Semicolon", "/": "Slash",
        "\\": "Backslash", "[": "OpenBracket", "]": "CloseBracket", "`": "Backtick", "'": "Quote",
    ]
    let key: String
    if let name = named[event.keyCode] {
        key = name
    } else if let character = event.charactersIgnoringModifiers?.lowercased().first {
        if let name = punctuation[character] {
            key = name
        } else if character.isLetter || character.isNumber {
            key = String(character).uppercased()
        } else {
            return nil
        }
    } else {
        return nil
    }
    let flags = event.modifierFlags
    var parts: [String] = []
    if flags.contains(.command) { parts.append("Cmd") }
    if flags.contains(.control) { parts.append("Control") }
    if flags.contains(.option) { parts.append("Alt") }
    if flags.contains(.shift) { parts.append("Shift") }
    return (parts + [key]).joined(separator: "+")
}

/// Settings ▸ Keyboard: every command, under its heading, with the
/// shortcut it has. A click records the next key pressed; one that
/// another command has is asked about first.
struct KeyboardSettings: View {
    let core: Core
    @State private var monitor: Any?

    private var categories: [String] {
        var seen: [String] = []
        for command in core.view.commands where !seen.contains(command.category) {
            seen.append(command.category)
        }
        return seen
    }

    var body: some View {
        let keymap = core.view.keymap
        VStack(alignment: .leading) {
            List {
                ForEach(categories, id: \.self) { category in
                    Section(category) {
                        ForEach(core.view.commands.filter { $0.category == category }, id: \.label) { command in
                            ShortcutEditRow(core: core, command: command, recording: keymap.recording == command.id)
                        }
                    }
                }
                if !core.view.pluginShortcuts.isEmpty {
                    Section("Plugins") {
                        ForEach(core.view.pluginShortcuts, id: \.action) { binding in
                            HStack {
                                Text(binding.title)
                                Spacer()
                                Text(binding.text).monospaced().foregroundStyle(.secondary)
                            }
                        }
                    }
                }
            }
            .frame(height: 360)
            if !keymap.error.isEmpty {
                Text(keymap.error).foregroundStyle(.red).font(.callout)
            } else if keymap.recording != nil {
                Text("Press the new shortcut; Escape stops, Delete takes it away.")
                    .foregroundStyle(.secondary)
                    .font(.callout)
            }
            HStack {
                Spacer()
                Button("Reset All") { core.update(.resetAllShortcuts) }
                    .disabled(keymap.customized == 0)
            }
        }
        .onChange(of: keymap.recording) { _, recording in
            recording == nil ? stopRecording() : startRecording()
        }
        .onDisappear {
            if core.view.keymap.recording != nil { core.update(.cancelShortcut) }
            stopRecording()
        }
        .alert(
            keymap.conflict.map { "\($0.shortcut) is \($0.holder)'s" } ?? "",
            isPresented: Binding(
                get: { keymap.conflict != nil },
                set: { if !$0, core.view.keymap.conflict != nil { core.update(.cancelShortcut) } }
            )
        ) {
            Button("Use It Here") { core.update(.confirmShortcut) }
            Button("Cancel", role: .cancel) { core.update(.cancelShortcut) }
        } message: {
            Text("Giving it to this command takes it from \(keymap.conflict?.holder ?? "the other").")
        }
    }

    /// Takes the next key pressed while a command records, before menus
    /// and fields see it.
    private func startRecording() {
        guard monitor == nil else { return }
        monitor = NSEvent.addLocalMonitorForEvents(matching: .keyDown) { event in
            guard let command = core.view.keymap.recording else { return event }
            switch event.keyCode {
            case 53: core.update(.cancelShortcut)
            case 51 where event.modifierFlags.intersection(.deviceIndependentFlagsMask).isEmpty:
                core.update(.setShortcut(command: command, text: ""))
            default:
                guard let text = shortcutText(event) else { return nil }
                core.update(.setShortcut(command: command, text: text))
            }
            return nil
        }
    }

    private func stopRecording() {
        if let monitor { NSEvent.removeMonitor(monitor) }
        monitor = nil
    }
}

private struct ShortcutEditRow: View {
    let core: Core
    let command: CommandView
    let recording: Bool

    var body: some View {
        HStack {
            Text(command.label)
            Spacer()
            if command.customized {
                Button {
                    core.update(.resetShortcut(command: command.id))
                } label: {
                    Image(systemName: "arrow.uturn.backward")
                }
                .buttonStyle(.borderless)
                .help(command.defaultShortcut.isEmpty ? "Take it away again" : "Back to \(command.defaultShortcut)")
            }
            Button {
                core.update(recording ? .cancelShortcut : .editShortcut(command: command.id))
            } label: {
                Text(recording ? "Press keys…" : command.shortcut.isEmpty ? "None" : command.shortcut)
                    .monospaced()
                    .frame(minWidth: 90)
            }
            .foregroundStyle(command.shortcut.isEmpty && !recording ? .secondary : .primary)
            .help("Change the shortcut")
        }
    }
}
