// Text wrapped as the design's pages wrap it. The design breaks a paragraph greedily: each line
// takes every word that fits, and a last line may hold one word alone. SwiftUI's own text carries
// a word down from the line above to keep a last word company (the text system's push-out line
// breaking), which no modifier turns off, so `GreedyText` breaks the lines itself and draws each
// as one line of SwiftUI's text, its lines the design's line height apart. Where the two would
// break alike it draws exactly as `Text` does.

import AppKit
import SwiftUI

/// Text in Inter, broken greedily into lines `multiple` times its size apart, the space a line
/// adds over SwiftUI's own split above and below it.
struct GreedyText: View {
    let text: String
    let size: CGFloat
    let weight: Font.Weight
    let multiple: CGFloat

    init(_ text: String, size: CGFloat, weight: Font.Weight = .regular, multiple: CGFloat = Theme.Leading.normal) {
        self.text = text
        self.size = size
        self.weight = weight
        self.multiple = multiple
    }

    var body: some View {
        let line = Theme.Leading.natural(size, weight: weight)
        let extra = max(0, size * multiple - line)
        let layout = GreedyLines(text: text, size: size, weight: weight, line: line, spacing: extra)
        layout {
            // One view for each word a line can start with: the paragraph's words from it on,
            // on one line, cut where the line ends.
            ForEach(layout.words.indices, id: \.self) { index in
                Text(verbatim: layout.rest(from: index))
                    .fixedSize()
                    .frame(minWidth: 0, maxWidth: .infinity, minHeight: 0, maxHeight: .infinity, alignment: .topLeading)
                    .clipped()
            }
        }
        .font(EngineFont.font(size, weight))
        .padding(.vertical, extra / 2)
        .accessibilityElement(children: .ignore)
        .accessibilityLabel(text)
    }

    /// The AppKit face of the font SwiftUI draws at this size and weight.
    static func font(_ size: CGFloat, _ weight: Font.Weight) -> NSFont {
        EngineFont.nsFont(size, weight)
    }
}

/// `GreedyText`'s layout. Its subviews are one for each word, the paragraph from that word on;
/// it breaks the text at spaces into lines that each take every word that fits the width, as
/// the font measures them, starts a line at each line feed, and shows the subview of each line's
/// first word cut to the line, hiding the rest.
struct GreedyLines: Layout {
    /// The words, in order.
    let words: [String]
    /// The indices of the words that start a paragraph after a line feed.
    let breaks: Set<Int>
    let size: CGFloat
    let weight: Font.Weight
    let line: CGFloat
    let spacing: CGFloat

    init(text: String, size: CGFloat, weight: Font.Weight, line: CGFloat, spacing: CGFloat) {
        var words: [String] = []
        var breaks: Set<Int> = []
        for (index, paragraph) in text.components(separatedBy: "\n").enumerated() {
            if index > 0 {
                breaks.insert(words.count)
            }
            let parts = paragraph.split(separator: " ", omittingEmptySubsequences: true).map(String.init)
            words.append(contentsOf: parts.isEmpty ? [""] : parts)
        }
        self.words = words
        self.breaks = breaks
        self.size = size
        self.weight = weight
        self.line = line
        self.spacing = spacing
    }

    /// The words from `index` to the end of its paragraph, one space apart.
    func rest(from index: Int) -> String {
        let end = breaks.filter { $0 > index }.min() ?? words.count
        return words[index..<end].joined(separator: " ")
    }

    /// The width the font gives `text`.
    func width(_ text: String) -> CGFloat {
        (text as NSString).size(withAttributes: [.font: GreedyText.font(size, weight)]).width
    }

    /// The words of each line at `width`, as ranges of `words`.
    func lines(width: CGFloat?) -> [Range<Int>] {
        var lines: [Range<Int>] = []
        var start = 0
        for index in words.indices where index > start {
            let joined = words[start...index].joined(separator: " ")
            if breaks.contains(index) || (width.map { self.width(joined) > $0 + 0.001 } ?? false) {
                lines.append(start..<index)
                start = index
            }
        }
        if !words.isEmpty {
            lines.append(start..<words.count)
        }
        return lines
    }

    func sizeThatFits(proposal: ProposedViewSize, subviews: Subviews, cache: inout ()) -> CGSize {
        let lines = lines(width: proposal.width)
        let widest = lines.map { width(words[$0].joined(separator: " ")) }.max() ?? 0
        let count = CGFloat(max(lines.count, 1))
        return CGSize(width: widest, height: count * line + (count - 1) * spacing)
    }

    func placeSubviews(in bounds: CGRect, proposal: ProposedViewSize, subviews: Subviews, cache: inout ()) {
        // The lines break as they did when the size was asked: the bounds hold the widest line's
        // width rounded to the pixel, which may cut it a fraction short of that line.
        let lines = lines(width: proposal.width)
        let starts = Dictionary(uniqueKeysWithValues: lines.enumerated().map { ($1.lowerBound, ($0, $1)) })
        // The next word starts a space past the line's end; the cut falls half a space on.
        let half = width(" ") / 2
        for index in subviews.indices {
            guard let (row, range) = starts[index] else {
                subviews[index].place(at: bounds.origin, anchor: .topLeading, proposal: .zero)
                continue
            }
            subviews[index].place(
                at: CGPoint(x: bounds.minX, y: bounds.minY + CGFloat(row) * (line + spacing)),
                anchor: .topLeading,
                proposal: ProposedViewSize(width: width(words[range].joined(separator: " ")) + half, height: line)
            )
        }
    }
}

/// Supporting text, a sentence under a heading, a section's sentence or a note: 12 in the
/// secondary ink at the relaxed leading, broken greedily.
struct SupportingLine: View {
    let text: String

    init(_ text: String) {
        self.text = text
    }

    var body: some View {
        GreedyText(text, size: 12, multiple: Theme.Leading.relaxed)
            .foregroundStyle(Theme.secondary)
    }
}
