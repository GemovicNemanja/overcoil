// The menu's three sections (spec/design/visual-system.md, long content; the canvas's "Menu
// Separate Sections"): Running, Needs you and Recent, each with its label over a list of its own
// that shows a few rows and scrolls past them. How many rows each shows, and which gives way when
// the menu would be taller than its screen, is worked out here from the rows' own heights as they
// are laid out, in one pass, so the menu asks for its whole height at once and its panel grows to
// it (`EngineMenuStack`).

import SwiftUI

/// Which of the menu's sections a list is.
enum EngineMenuSection: Hashable, CaseIterable {
    case running
    case needsYou
    case recent

    /// The rows it shows before it scrolls.
    var most: Int {
        switch self {
        case .running: 3
        case .needsYou: 4
        case .recent: 5
        }
    }

    /// How the sections give way while the menu is too tall, first to last: each to that many
    /// rows, a row at a time.
    static let givingWay: [(section: EngineMenuSection, rows: Int)] = [
        (.needsYou, 2), (.recent, 3), (.running, 2), (.needsYou, 1), (.recent, 1), (.running, 1),
    ]
}

/// The heights of a list's rows as `EngineMenuRows` last measured them at each width. The list
/// sits in a scroll view, which tells the layout round it nothing of the rows, so the rows' layout
/// leaves them here and `EngineMenuSections`, which measures the list first, reads them after.
final class EngineRowHeights {
    /// A row, or what shows under one beside it, as the question Stop asks.
    struct Item: Equatable {
        let height: CGFloat
        let isRow: Bool
    }

    var spacing: CGFloat = 0
    var items: [CGFloat: [Item]] = [:]

    /// The height of the first `rows` rows at `width`, with everything that isn't a row, wherever
    /// it is in the list, since a question always shows whole; the whole list when it has no more.
    func height(_ rows: Int, width: CGFloat) -> CGFloat {
        let all = items[width] ?? []
        guard all.filter(\.isRow).count > rows else { return total(width: width) }
        let shown = all.filter(\.isRow).prefix(rows).map(\.height) + all.filter { !$0.isRow }.map(\.height)
        return Self.stacked(shown, spacing)
    }

    func total(width: CGFloat) -> CGFloat {
        Self.stacked((items[width] ?? []).map(\.height), spacing)
    }

    func rows(width: CGFloat) -> Int {
        (items[width] ?? []).filter(\.isRow).count
    }

    static func stacked(_ heights: [CGFloat], _ spacing: CGFloat) -> CGFloat {
        heights.reduce(0, +) + spacing * CGFloat(max(0, heights.count - 1))
    }
}

/// A view in a list that isn't one of its rows, which the list shows whole beside them.
struct EngineBesideRows: LayoutValueKey {
    static let defaultValue = false
}

/// A list's rows, top to bottom, `spacing` apart, whose heights it leaves in `heights`.
struct EngineMenuRows: Layout {
    let spacing: CGFloat
    let heights: EngineRowHeights

    func measured(_ width: CGFloat?, _ subviews: Subviews) -> [CGFloat] {
        subviews.map { $0.sizeThatFits(ProposedViewSize(width: width, height: nil)).height }
    }

    func sizeThatFits(proposal: ProposedViewSize, subviews: Subviews, cache: inout ()) -> CGSize {
        let measured = measured(proposal.width, subviews)
        if let width = proposal.width {
            heights.spacing = spacing
            heights.items[width] = zip(measured, subviews).map {
                EngineRowHeights.Item(height: $0, isRow: !$1[EngineBesideRows.self])
            }
        }
        let width = proposal.width ?? subviews.map { $0.sizeThatFits(.unspecified).width }.max() ?? 0
        return CGSize(width: width, height: EngineRowHeights.stacked(measured, spacing))
    }

    func placeSubviews(in bounds: CGRect, proposal: ProposedViewSize, subviews: Subviews, cache: inout ()) {
        var top = bounds.minY
        for (subview, height) in zip(subviews, measured(bounds.width, subviews)) {
            subview.place(at: CGPoint(x: bounds.minX, y: top), anchor: .topLeading,
                          proposal: ProposedViewSize(width: bounds.width, height: height))
            top += height + spacing
        }
    }
}

/// Which section a view of `EngineMenuSections` is, with its list's heights.
struct EngineMenuSectionList: LayoutValueKey {
    struct List {
        let section: EngineMenuSection
        let heights: EngineRowHeights
    }

    static let defaultValue: List? = nil
}

/// The sections, top to bottom, each its label and as many rows as it may show
/// (`EngineMenuSection.most`), giving way in `givingWay`'s order until they fit the height
/// offered. Offered none it answers the least they can take, so `ViewThatFits` turns to one list
/// of them all only when even that doesn't fit.
struct EngineMenuSections: Layout {
    /// One section as the layout measures it: what stands round its list, its rows and the height
    /// of its list at each number of them.
    struct Measured {
        let section: EngineMenuSection
        let around: CGFloat
        let rows: Int
        let list: (Int) -> CGFloat
    }

    /// Room a pixel's rounding may take, which is no reason to give a row way.
    static let slack: CGFloat = 1

    /// How many rows each section shows in `room`, or the fewest when that is nil.
    static func shown(_ sections: [Measured], room: CGFloat?) -> [Int] {
        var shown = sections.map { min($0.rows, $0.section.most) }
        func fits() -> Bool {
            guard let room else { return false }
            return zip(sections, shown).reduce(0) { $0 + $1.0.around + $1.0.list($1.1) } <= room + slack
        }
        for step in EngineMenuSection.givingWay {
            guard let index = sections.firstIndex(where: { $0.section == step.section }) else { continue }
            while shown[index] > step.rows {
                if fits() { return shown }
                shown[index] -= 1
            }
        }
        return shown
    }

    func heights(width: CGFloat, room: CGFloat?, subviews: Subviews) -> [CGFloat] {
        let sections = subviews.map { subview -> Measured? in
            // The whole section first, which measures its rows.
            let whole = subview.sizeThatFits(ProposedViewSize(width: width, height: nil)).height
            guard let list = subview[EngineMenuSectionList.self] else { return nil }
            return Measured(section: list.section, around: whole - list.heights.total(width: width),
                            rows: list.heights.rows(width: width), list: { list.heights.height($0, width: width) })
        }.compactMap { $0 }
        return zip(sections, Self.shown(sections, room: room)).map { $0.around + $0.list($1) }
    }

    func sizeThatFits(proposal: ProposedViewSize, subviews: Subviews, cache: inout ()) -> CGSize {
        let width = proposal.width ?? EngineMetrics.menuWidth
        let height = heights(width: width, room: proposal.height, subviews: subviews).reduce(0, +)
        // In whole points, so the panel, whose height is, takes the menu's without a fraction left.
        return CGSize(width: width, height: height.rounded(proposal.height == nil ? .down : .up))
    }

    func placeSubviews(in bounds: CGRect, proposal: ProposedViewSize, subviews: Subviews, cache: inout ()) {
        var top = bounds.minY
        for (subview, height) in zip(subviews, heights(width: bounds.width, room: bounds.height, subviews: subviews)) {
            subview.place(at: CGPoint(x: bounds.minX, y: top), anchor: .topLeading,
                          proposal: ProposedViewSize(width: bounds.width, height: height))
            top += height
        }
    }
}

/// A list of the menu that scrolls by itself while it holds more than its room, never with the
/// system's scroll bar, which macOS may be set to always show at the cost of the rows' width: a thin
/// indicator of its own says where the list is, and an edge with more past it fades. A list that
/// fits has none of it and doesn't bounce. Both are drawn in the content's own space from what the
/// scroll view shows of it, so they move with it in the same frame.
struct EngineMenuList<Content: View>: View {
    let tint: EngineGlassTint
    @ViewBuilder let content: () -> Content

    var body: some View {
        ScrollView(.vertical) {
            content()
                .mask { EngineShownPart { shown, height in EngineListFade(shown: shown, height: height) } }
                .engineIndicator(tint)
        }
        .scrollIndicators(.never)
        .scrollBounceBehavior(.basedOnSize)
    }
}

/// What shows of a list: all of it, but for `length` at an edge with more past it, where it fades
/// out. The fade comes in with the first `length` points scrolled, so it never pops in.
struct EngineListFade: View {
    let shown: ClosedRange<CGFloat>
    let height: CGFloat

    static let length: CGFloat = 12

    /// How opaque the list is at an edge with `past` of it hidden beyond: whole for less than a
    /// pixel of rounding.
    static func edge(past: CGFloat) -> Double {
        past <= EngineMenuSections.slack ? 1 : max(0, 1 - Double(past / length))
    }

    var body: some View {
        VStack(spacing: 0) {
            Color.black.frame(height: shown.lowerBound)
            LinearGradient(colors: [.black.opacity(Self.edge(past: shown.lowerBound)), .black], startPoint: .top, endPoint: .bottom)
                .frame(height: Self.length)
            Color.black.frame(height: max(0, shown.upperBound - shown.lowerBound - 2 * Self.length))
            LinearGradient(colors: [.black, .black.opacity(Self.edge(past: height - shown.upperBound))], startPoint: .top, endPoint: .bottom)
                .frame(height: Self.length)
            Color.black
        }
    }
}
