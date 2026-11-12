import App
import SwiftUI

/// Batch rename: each name is built from a template, then found and
/// replaced in, trimmed and given its case, with a live preview from the
/// core that flags names that can't be used.
struct BatchRenameSheet: View {
    let core: Core
    let tab: UInt32
    let batch: BatchRenameView
    @State private var fields: BatchFields?

    private var current: BatchFields { fields ?? batch.fields }

    private func binding<T>(_ key: WritableKeyPath<BatchFields, T>) -> Binding<T> {
        Binding(
            get: { current[keyPath: key] },
            set: { value in
                var changed = current
                changed[keyPath: key] = value
                fields = changed
                core.update(.setBatchRename(tab: tab, fields: changed))
            }
        )
    }

    private func number(_ key: WritableKeyPath<BatchFields, UInt32>) -> some View {
        TextField("", value: binding(key), format: .number)
            .labelsHidden()
            .frame(width: 56)
            .multilineTextAlignment(.trailing)
    }

    var body: some View {
        VStack(alignment: .leading, spacing: 12) {
            Text("Rename \(batch.total) Items").font(.headline)
            Form {
                Section {
                    TextField("Template", text: binding(\.template), prompt: Text("{name}{ext}"))
                    HStack {
                        Text("Counter from")
                        number(\.start)
                        Text("by")
                        number(\.step)
                        Text("digits")
                        number(\.padding)
                    }
                    Text("{name} {ext} {n} {parent} {modified} {created}; dates as {modified:%Y%m%d}.")
                        .font(.caption)
                        .foregroundStyle(.secondary)
                }
                Section {
                    TextField("Find", text: binding(\.find))
                    TextField("Replace with", text: binding(\.replace))
                    HStack {
                        Toggle("Regular expression", isOn: binding(\.regex))
                        Toggle("Match case", isOn: binding(\.matchCase))
                    }
                    Picker("In", selection: binding(\.scope)) {
                        Text("Whole name").tag(BatchScope.whole)
                        Text("Name").tag(BatchScope.name)
                        Text("Extension").tag(BatchScope.ext)
                    }
                    .pickerStyle(.segmented)
                }
                Section {
                    HStack {
                        Text("Remove first")
                        number(\.removeFirst)
                        Text("and last")
                        number(\.removeLast)
                        Text("characters")
                        Spacer()
                        Toggle("Tidy spaces", isOn: binding(\.trim))
                    }
                    Picker("Case", selection: binding(\.letterCase)) {
                        Text("Keep").tag(BatchCase.keep)
                        Text("lower").tag(BatchCase.lower)
                        Text("UPPER").tag(BatchCase.upper)
                        Text("Title").tag(BatchCase.title)
                        Text("Sentence").tag(BatchCase.sentence)
                    }
                    .pickerStyle(.segmented)
                }
            }
            .formStyle(.grouped)
            List(Array(batch.items.enumerated()), id: \.offset) { _, item in
                HStack {
                    Text(item.old).lineLimit(1)
                    Image(systemName: "arrow.right").foregroundStyle(.secondary)
                    Text(item.new)
                        .lineLimit(1)
                        .fontWeight(item.old == item.new ? .regular : .semibold)
                        .foregroundStyle(item.problem.isEmpty ? Color.primary : Color.red)
                        .help(item.problem)
                }
            }
            .frame(minHeight: 140)
            if !batch.error.isEmpty {
                Text("The expression can't be read: \(batch.error)")
                    .foregroundStyle(.red)
                    .font(.callout)
            } else if batch.problems > 0 {
                Text("\(batch.problems) names can't be used; hover them for details.")
                    .foregroundStyle(.red)
                    .font(.callout)
            } else if batch.total > batch.items.count {
                Text("Showing \(batch.items.count) of \(batch.total).")
                    .foregroundStyle(.secondary)
                    .font(.callout)
            }
            HStack {
                Spacer()
                Button("Cancel", role: .cancel) { core.update(.cancelBatchRename(tab: tab)) }
                    .keyboardShortcut(.cancelAction)
                Button("Rename \(batch.changes) Items") { core.update(.applyBatchRename(tab: tab)) }
                    .keyboardShortcut(.defaultAction)
                    .disabled(batch.problems > 0 || batch.changes == 0 || !batch.error.isEmpty)
            }
        }
        .padding()
        .frame(width: 600, height: 640)
    }
}
