// A long text or output folded in its panel (spec/design/visual-system.md, folded text; the
// canvas's "Result Flow"): its first lines, fading out at the end, over a row that shows it whole
// and folds it again. Whether a text is long is its lines as they wrap, so the layout counts them
// as it lays them out and nothing has to be drawn twice; whether it is folded is the core's.

import OvercoilCore
import SwiftUI

/// A text over its fold's row: whole, with no row, up to the core's `wholeLines` drawn lines, and
/// otherwise its first `firstLines` or all of it, over the row.
struct EngineFoldedText<Content: View>: View {
    /// The height of one drawn line.
    let line: CGFloat
    let fold: ResultFoldView?
    /// The room under a text that shows whole.
    let below: CGFloat
    let palette: EnginePalette
    let send: (Action) -> Void
    @ViewBuilder let text: () -> Content

    var limits: EngineFoldLimits {
        guard let fold else { return EngineFoldLimits(line: line, whole: .max, first: .max, open: true, below: below) }
        return EngineFoldLimits(line: line, whole: Int(fold.wholeLines), first: Int(fold.firstLines), open: fold.open, below: below)
    }

    var body: some View {
        EngineFoldLayout(limits: limits) {
            EngineTopClip {
                text().mask {
                    GeometryReader { proxy in EngineFoldFade(limits: limits, natural: proxy.size.height) }
                }
            }
            .clipped()
            if let fold {
                // The layout offers it no height under a text that isn't long.
                ViewThatFits(in: .vertical) {
                    EngineFoldRow(fold: fold, palette: palette, send: send)
                    Color.clear.frame(height: 0)
                }
            }
        }
    }
}

/// When a text folds and to how much.
struct EngineFoldLimits: Equatable {
    let line: CGFloat
    let whole: Int
    let first: Int
    let open: Bool
    let below: CGFloat

    /// The row's 40 and the rule over it.
    static let row: CGFloat = 41
    /// How much of a folded text's end fades.
    static let fade: CGFloat = 48

    /// Whether a text `natural` high is long: more than `whole` of its lines, half a line's
    /// rounding aside.
    func isLong(_ natural: CGFloat) -> Bool {
        whole != .max && natural > (CGFloat(whole) + 0.5) * line
    }

    /// How much of a text `natural` high shows.
    func shown(_ natural: CGFloat) -> CGFloat {
        isLong(natural) && !open ? CGFloat(first) * line : natural
    }

    /// The room between the text and the row or the panel's end: none under a fade.
    func under(_ natural: CGFloat) -> CGFloat {
        isLong(natural) && !open ? 0 : below
    }
}

/// The text's shown part and, under a long one, the row.
struct EngineFoldLayout: Layout {
    let limits: EngineFoldLimits

    func sizeThatFits(proposal: ProposedViewSize, subviews: Subviews, cache: inout ()) -> CGSize {
        guard let text = subviews.first else { return .zero }
        let natural = text.sizeThatFits(ProposedViewSize(width: proposal.width, height: nil))
        let row = subviews.count > 1 && limits.isLong(natural.height) ? EngineFoldLimits.row : 0
        return CGSize(width: proposal.width ?? natural.width,
                      height: limits.shown(natural.height) + limits.under(natural.height) + row)
    }

    func placeSubviews(in bounds: CGRect, proposal: ProposedViewSize, subviews: Subviews, cache: inout ()) {
        guard let text = subviews.first else { return }
        let natural = text.sizeThatFits(ProposedViewSize(width: bounds.width, height: nil)).height
        let shown = limits.shown(natural)
        text.place(at: bounds.origin, anchor: .topLeading, proposal: ProposedViewSize(width: bounds.width, height: shown))
        guard subviews.count > 1 else { return }
        subviews[1].place(at: CGPoint(x: bounds.minX, y: bounds.minY + shown + limits.under(natural)), anchor: .topLeading,
                          proposal: ProposedViewSize(width: bounds.width, height: limits.isLong(natural) ? EngineFoldLimits.row : 0))
    }
}

/// Its content at its own height from the top, in whatever height it is offered.
struct EngineTopClip: Layout {
    func sizeThatFits(proposal: ProposedViewSize, subviews: Subviews, cache: inout ()) -> CGSize {
        let natural = subviews.first?.sizeThatFits(ProposedViewSize(width: proposal.width, height: nil)) ?? .zero
        return CGSize(width: proposal.width ?? natural.width, height: proposal.height ?? natural.height)
    }

    func placeSubviews(in bounds: CGRect, proposal: ProposedViewSize, subviews: Subviews, cache: inout ()) {
        subviews.first?.place(at: bounds.origin, anchor: .topLeading, proposal: ProposedViewSize(width: bounds.width, height: nil))
    }
}

/// A mask over a text `natural` high: all of it, or while it is folded its first lines, the last
/// of them fading out, so what is behind the text shows through on any fill.
struct EngineFoldFade: View {
    let limits: EngineFoldLimits
    let natural: CGFloat

    var body: some View {
        let folded = limits.isLong(natural) && !limits.open
        ZStack(alignment: .top) {
            if limits.isLong(natural) {
                VStack(spacing: 0) {
                    Color.black.frame(height: max(0, CGFloat(limits.first) * limits.line - EngineFoldLimits.fade))
                    LinearGradient(colors: [.black, .clear], startPoint: .top, endPoint: .bottom)
                        .frame(height: EngineFoldLimits.fade)
                }
            }
            Color.black.opacity(folded ? 0 : 1)
        }
        .frame(maxHeight: .infinity, alignment: .top)
    }
}

/// The row under a long text: 40 high under a rule, "Show all 41 lines" or "Show less" 20 across
/// and a chevron at its end, all of it the button, raised under the pointer as the menus' rows are.
struct EngineFoldRow: View {
    let fold: ResultFoldView
    let palette: EnginePalette
    let send: (Action) -> Void
    @SwiftUI.State private var hovered = false

    var body: some View {
        Button { send(fold.action) } label: {
            HStack(spacing: 12) {
                Text(fold.label)
                    .engineType(12, .medium, color: palette.body)
                Spacer(minLength: 0)
                EngineGlyphView(glyph: fold.open ? .chevronUp : .chevronDown, size: 16, color: palette.muted)
            }
            .engineCrossfade(fold.open)
            .padding(.horizontal, EngineMetrics.factAcross + LineBox.border)
            .frame(maxWidth: .infinity)
            .frame(height: 40)
            .background(hovered ? palette.raised : Color.clear)
            .contentShape(Rectangle())
        }
        .buttonStyle(.wholeLabel)
        .onHover { hovered = $0 }
        .accessibilityLabel(fold.label)
        .accessibilityValue(fold.state)
        .ruled(.top, palette.edge)
    }
}
