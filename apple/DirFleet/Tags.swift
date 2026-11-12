import App
import SwiftUI

extension TagColor {
    var nsColor: NSColor {
        switch self {
        case .red: .systemRed
        case .orange: .systemOrange
        case .yellow: .systemYellow
        case .green: .systemGreen
        case .blue: .systemBlue
        case .purple: .systemPurple
        case .gray: .systemGray
        }
    }

    var color: Color { Color(nsColor: nsColor) }

    static let all: [TagColor] = [.red, .orange, .yellow, .green, .blue, .purple, .gray]

    var label: String {
        switch self {
        case .red: "Red"
        case .orange: "Orange"
        case .yellow: "Yellow"
        case .green: "Green"
        case .blue: "Blue"
        case .purple: "Purple"
        case .gray: "Gray"
        }
    }
}

/// An item's tags as dots of their colours, after its name.
func withTagDots(_ name: NSAttributedString, _ tags: [TagColor], font: NSFont) -> NSAttributedString {
    guard !tags.isEmpty else { return name }
    let text = NSMutableAttributedString(attributedString: name)
    text.append(NSAttributedString(string: " "))
    for tag in tags.prefix(3) {
        text.append(NSAttributedString(string: "●", attributes: [.foregroundColor: tag.nsColor, .font: font]))
    }
    return text
}

extension FileMenus {
    /// The Tags submenu of the selected rows: each tag, checked when every
    /// selected item has it, then Remove All Tags and New Tag….
    static func tags(core: Core, tab: TabViewModel) -> MenuEntry {
        let id = tab.id
        var entries: [MenuEntry] = core.view.tags.map { tag in
            .item(tag.name, checked: tab.selectionTags.contains(tag.id)) {
                core.update(.toggleTag(tab: id, tag: tag.id))
            }
        }
        entries += [
            .separator,
            .item("Remove All Tags") { core.update(.clearTags(tab: id)) },
            .item("New Tag…") { core.update(.editTag(tag: nil)) },
        ]
        return .submenu("Tags", enabled: tab.selectedCount > 0, entries)
    }
}

/// A tag's sidebar menu: its items, rename or recolour, move, delete.
struct TagMenu: View {
    let core: Core
    let tab: UInt32
    let id: UInt32

    var body: some View {
        let tags = core.view.tags
        let at = tags.firstIndex { $0.id == id } ?? 0
        Button("Show Items") { core.update(.openTag(tab: tab, tag: id)) }
        Button("Edit Tag…") { core.update(.editTag(tag: id)) }
        Button("Move Up") { core.update(.moveTag(tag: id, to: UInt32(at - 1))) }
            .disabled(at == 0)
        Button("Move Down") { core.update(.moveTag(tag: id, to: UInt32(at + 1))) }
            .disabled(at + 1 >= tags.count)
        Divider()
        Button("Delete Tag") {
            let name = tags.first { $0.id == id }?.name ?? ""
            if core.confirm("Delete the tag \"\(name)\"?", detail: "No item will have it any more.", button: "Delete") {
                core.update(.deleteTag(tag: id))
            }
        }
        Divider()
        Button("New Tag…") { core.update(.editTag(tag: nil)) }
    }
}

/// The tag editor: a tag's name and colour, new or changed.
struct TagEditorSheet: View {
    let core: Core
    let draft: TagDraftView
    @State private var name: String?

    var body: some View {
        VStack(alignment: .leading, spacing: 12) {
            Text(draft.id == nil ? "New Tag" : "Edit Tag").font(.headline)
            TextField("Name", text: Binding(
                get: { name ?? draft.name },
                set: {
                    name = $0
                    core.update(.setTagDraft(name: $0, color: draft.color))
                }
            ))
            .textFieldStyle(.roundedBorder)
            .onSubmit { if draft.problem.isEmpty { core.update(.applyTagDraft) } }
            HStack(spacing: 8) {
                ForEach(TagColor.all, id: \.self) { color in
                    Button {
                        core.update(.setTagDraft(name: name ?? draft.name, color: color))
                    } label: {
                        Image(systemName: draft.color == color ? "largecircle.fill.circle" : "circle.fill")
                            .foregroundStyle(color.color)
                            .font(.title2)
                    }
                    .buttonStyle(.plain)
                    .help(color.label)
                    .accessibilityLabel(color.label)
                }
            }
            if !draft.problem.isEmpty {
                Text(draft.problem).foregroundStyle(.red).font(.callout)
            }
            HStack {
                Spacer()
                Button("Cancel", role: .cancel) { core.update(.cancelTagDraft) }
                    .keyboardShortcut(.cancelAction)
                Button(draft.id == nil ? "Create" : "Save") { core.update(.applyTagDraft) }
                    .keyboardShortcut(.defaultAction)
                    .disabled(!draft.problem.isEmpty)
            }
        }
        .padding()
        .frame(width: 340)
    }
}
