import App
import SwiftUI

/// Select by Pattern: the rows a pattern matches, written as a search is
/// (`*.jpg`, `ext:png size:>1MB`), are added to the selection or taken out.
struct SelectPatternSheet: View {
    let core: Core
    let tab: UInt32
    let pattern: SelectPatternView
    @State private var text: String?

    var body: some View {
        VStack(alignment: .leading, spacing: 12) {
            Text("Select by Pattern").font(.headline)
            TextField("Pattern", text: Binding(
                get: { text ?? pattern.text },
                set: {
                    text = $0
                    core.update(.setSelectPattern(tab: tab, text: $0))
                }
            ), prompt: Text("*.jpg or ext:png size:>1MB"))
            .textFieldStyle(.roundedBorder)
            .onSubmit { if canApply { core.update(.applySelectPattern(tab: tab, select: true)) } }
            Group {
                if !pattern.error.isEmpty {
                    Text(pattern.error).foregroundStyle(.red)
                } else {
                    Text(pattern.matches == 1 ? "1 item matches" : "\(pattern.matches) items match")
                        .foregroundStyle(.secondary)
                }
            }
            .font(.callout)
            HStack {
                Spacer()
                Button("Cancel", role: .cancel) { core.update(.closeSelectPattern(tab: tab)) }
                    .keyboardShortcut(.cancelAction)
                Button("Deselect") { core.update(.applySelectPattern(tab: tab, select: false)) }
                    .disabled(!canApply)
                Button("Select") { core.update(.applySelectPattern(tab: tab, select: true)) }
                    .keyboardShortcut(.defaultAction)
                    .disabled(!canApply)
            }
        }
        .padding()
        .frame(width: 420)
    }

    private var canApply: Bool { pattern.error.isEmpty && pattern.matches > 0 }
}
