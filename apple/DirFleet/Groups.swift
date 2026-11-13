import App
import Foundation

/// A tab's groups as lines of a view: each group's heading on a line of
/// its own before its entries. Rows stay the core's positions; this tells
/// lines and rows apart. Groups that don't cover the rows one after another
/// are drawn as no groups.
struct GroupLines: Equatable {
    struct Span: Equatable {
        let first: UInt32
        let count: UInt32
    }

    let spans: [Span]
    let headed: Bool
    let total: UInt32

    init(groups: [GroupView], total: UInt32) {
        self.total = total
        var covered: UInt32 = 0
        let whole = !groups.isEmpty && groups.allSatisfy { group in
            defer { covered = covered &+ group.count }
            return group.firstRow == covered && group.count > 0
        } && covered == total
        headed = whole
        spans = whole ? groups.map { Span(first: $0.firstRow, count: $0.count) } : [Span(first: 0, count: total)]
    }

    /// How many lines: the rows and a heading for each group.
    var lineCount: Int { Int(total) + (headed ? spans.count : 0) }

    /// The span holding row `row`.
    private func span(holding row: UInt32) -> Int {
        var low = 0, high = spans.count - 1
        while low < high {
            let mid = (low + high + 1) / 2
            if spans[mid].first <= row { low = mid } else { high = mid - 1 }
        }
        return max(0, low)
    }

    /// The line row `row` is drawn on.
    func line(of row: UInt32) -> Int {
        headed ? Int(row) + span(holding: row) + 1 : Int(row)
    }

    /// The line of group `group`'s heading.
    func headingLine(of group: Int) -> Int {
        Int(spans[group].first) + group
    }

    /// The group whose heading is on `line`, if one is.
    func heading(at line: Int) -> Int? {
        guard headed, line >= 0 else { return nil }
        var low = 0, high = spans.count - 1
        while low < high {
            let mid = (low + high + 1) / 2
            if headingLine(of: mid) <= line { low = mid } else { high = mid - 1 }
        }
        return headingLine(of: low) == line ? low : nil
    }

    /// The row drawn on `line`; nil for a heading or past the end.
    func row(at line: Int) -> UInt32? {
        guard line >= 0, line < lineCount else { return nil }
        guard headed else { return UInt32(line) }
        var low = 0, high = spans.count - 1
        while low < high {
            let mid = (low + high + 1) / 2
            if headingLine(of: mid) <= line { low = mid } else { high = mid - 1 }
        }
        let offset = line - headingLine(of: low) - 1
        return offset >= 0 && offset < Int(spans[low].count) ? spans[low].first + UInt32(offset) : nil
    }

    /// The lines of the rows in `rows`.
    func lines(of rows: IndexSet) -> IndexSet {
        guard headed else { return rows }
        var lines = IndexSet()
        for (index, span) in spans.enumerated() {
            let range = Int(span.first) ..< Int(span.first + span.count)
            for part in rows.rangeView(of: range) {
                lines.insert(integersIn: (part.lowerBound + index + 1) ..< (part.upperBound + index + 1))
            }
        }
        return lines
    }

    /// The rows on `lines`, headings left out.
    func rows(of lines: IndexSet) -> IndexSet {
        guard headed else { return lines }
        var rows = IndexSet()
        for (index, span) in spans.enumerated() {
            let start = headingLine(of: index) + 1
            for part in lines.rangeView(of: start ..< start + Int(span.count)) {
                rows.insert(integersIn: (part.lowerBound - index - 1) ..< (part.upperBound - index - 1))
            }
        }
        return rows
    }
}
