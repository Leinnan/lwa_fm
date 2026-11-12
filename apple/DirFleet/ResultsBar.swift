import App
import SwiftUI

/// The bar of a results tab: what a scan looked for, how far it is and
/// what it found, with Stop and Run Again; for duplicates, which copy to
/// keep; for two compared folders, the options and the copies either way;
/// for a tag's items, the ones gone missing.
struct ResultsBar: View {
    let core: Core
    let tab: UInt32
    let results: ResultsView
    let selected: Bool

    var body: some View {
        HStack(spacing: 10) {
            if let tag = results.tag {
                Image(systemName: "circle.fill").foregroundStyle(tag.color.color)
            }
            VStack(alignment: .leading, spacing: 2) {
                Text(results.title).font(.headline).lineLimit(1)
                Text(results.running ? results.progress : results.summary)
                    .font(.caption)
                    .foregroundStyle(.secondary)
                    .monospacedDigit()
                    .lineLimit(1)
            }
            if results.running {
                ProgressView().controlSize(.small)
            }
            Spacer()
            if let tag = results.tag {
                if tag.missing > 0 {
                    Button("Forget \(tag.missing) Missing") { core.update(.removeMissingTagged(tab: tab)) }
                        .help("Items with this tag that are no longer where they were")
                }
            } else if let compare = results.compare {
                CompareControls(core: core, tab: tab, compare: compare, selected: selected, running: results.running)
            } else if results.sets > 0 {
                Menu("Select Duplicates") {
                    Button("Keep the Newest of Each") { core.update(.selectDuplicates(tab: tab, keep: .newest)) }
                    Button("Keep the Oldest of Each") { core.update(.selectDuplicates(tab: tab, keep: .oldest)) }
                    Button("Keep the First of Each") { core.update(.selectDuplicates(tab: tab, keep: .first)) }
                }
                .fixedSize()
                .disabled(results.running)
            }
            if results.tag == nil {
                if results.running {
                    Button("Stop") { core.update(.stopResults(tab: tab)) }
                } else {
                    Button("Run Again") { core.update(.refresh(tab: tab)) }
                }
            }
        }
        .padding(.horizontal, 10)
        .padding(.vertical, 6)
        .background(.bar)
    }
}

private struct CompareControls: View {
    let core: Core
    let tab: UInt32
    let compare: CompareView
    let selected: Bool
    let running: Bool

    var body: some View {
        Toggle("Compare Contents", isOn: Binding(
            get: { compare.contents },
            set: { core.update(.setCompareOptions(tab: tab, contents: $0)) }
        ))
        .help("Tell files of the same size apart by reading them, not by when they were changed")
        let which = selected ? "Selected" : "All"
        Button("Copy \(which) to \(compare.left)") { core.update(.syncSelection(tab: tab, toLeft: true)) }
            .help(count(compare.toLeft))
            .disabled(running || compare.toLeft.copies == 0)
        Button("Copy \(which) to \(compare.right)") { core.update(.syncSelection(tab: tab, toLeft: false)) }
            .help(count(compare.toRight))
            .disabled(running || compare.toRight.copies == 0)
    }

    private func count(_ sync: SyncCount) -> String {
        var text = sync.copies == 1 ? "1 file copied" : "\(sync.copies) files copied"
        if sync.replaces > 0 { text += ", \(sync.replaces) replaced" }
        if sync.newer > 0 { text += " (\(sync.newer) newer than their copy)" }
        return text
    }
}

/// Asks before a sync replaces files, as the core's `SyncAsk` says.
struct SyncQuestion: ViewModifier {
    let core: Core
    let tab: UInt32
    let asking: SyncAsk?

    func body(content: Content) -> some View {
        content.confirmationDialog(
            asking.map { "Copy \($0.count.copies) files from \($0.from) to \($0.into)?" } ?? "",
            isPresented: Binding(
                get: { asking != nil },
                set: { if !$0, asking != nil { core.update(.answerSync(tab: tab, choice: .cancel)) } }
            ),
            titleVisibility: .visible
        ) {
            Button("Replace \(asking?.count.replaces ?? 0)", role: .destructive) {
                core.update(.answerSync(tab: tab, choice: .replace))
            }
            Button("Skip Those") { core.update(.answerSync(tab: tab, choice: .skip)) }
            Button("Cancel", role: .cancel) { core.update(.answerSync(tab: tab, choice: .cancel)) }
        } message: {
            if let asking {
                let newer = asking.count.newer
                Text("\(asking.count.replaces) of them would replace files in \(asking.into)"
                    + (newer > 0 ? ", \(newer) of those newer than what replaces them." : "."))
            }
        }
    }
}
