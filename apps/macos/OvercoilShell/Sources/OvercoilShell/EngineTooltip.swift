// A control's help inside its own window (spec/design/visual-system.md, tooltips): the canvas's
// tooltip card, drawn by the window's root over everything it shows and placed so it fits wholly
// inside the window, above the control and centred on it where there is room, moved left or right
// as little as that takes, below it where there is no room above, and wrapped only when its words
// are wider than the window. A system tooltip opens where the pointer is and can run past the
// window's edge, which is why the engine windows draw their own. The words are the core's; this
// file only places them.

import SwiftUI

/// Where a tooltip goes inside its window, with no view: every tooltip's place is this.
enum EngineTooltipPlacement {
    /// The room kept between a tooltip and the window's edges.
    static let margin: CGFloat = 8
    /// The room between a tooltip and its control.
    static let gap: CGFloat = 4

    /// The widest a tooltip may be in a window `bounds` wide.
    static func widest(in bounds: CGSize) -> CGFloat {
        max(0, bounds.width - 2 * margin)
    }

    /// The top-left corner of a tooltip of `size` for a control at `anchor`, both in the window's
    /// own coordinates, top-left origin: above the control and centred on it, or below it when the
    /// room above is too little, then moved as little as it takes to keep the margin from every
    /// edge of a window of `bounds` size. A tooltip taller than the window starts at its margin.
    static func origin(anchor: CGRect, size: CGSize, bounds: CGSize) -> CGPoint {
        let above = anchor.minY - gap - size.height
        let below = anchor.maxY + gap
        var y = above >= margin ? above : below
        y = min(y, bounds.height - margin - size.height)
        y = max(y, margin)
        var x = anchor.midX - size.width / 2
        x = min(x, bounds.width - margin - size.width)
        x = max(x, margin)
        return CGPoint(x: x.rounded(), y: y.rounded())
    }
}

/// The tooltip a hovered control asks its window to show: its words, where the control is, and
/// whether the core pinned it, as a copy control's "Copied".
struct EngineTooltipRequest: Equatable {
    let text: String
    let anchor: Anchor<CGRect>
    var pinned = false
}

/// The last requested tooltip wins unless a copy control is still showing its confirmation.
struct EngineTooltipKey: PreferenceKey {
    static let defaultValue: EngineTooltipRequest? = nil

    static func reduce(value: inout EngineTooltipRequest?, nextValue: () -> EngineTooltipRequest?) {
        if let next = nextValue(), next.pinned || value?.pinned != true { value = next }
    }
}

extension EnvironmentValues {
    /// The help of the control to draw as if the pointer rested on it. Only a snapshot, which has
    /// no pointer, sets it.
    @Entry var engineTooltipRestsOn: String?
}

/// A control's help: after the pointer rests on it a moment, its window shows `text` in the
/// tooltip card. Empty or no words show nothing. While `pinned`, as a copy control's "Copied" for
/// the moment the core says so, the card shows at once wherever the pointer is.
struct EngineTooltip: ViewModifier {
    let text: String?
    var pinned = false
    /// How long the pointer rests before the tooltip shows, as a system tooltip waits.
    static let delay: Duration = .milliseconds(700)

    @SwiftUI.State private var shown = false
    @SwiftUI.State private var waiting: Task<Void, Never>?
    @Environment(\.engineTooltipRestsOn) private var restsOn

    func body(content: Content) -> some View {
        content
            .onHover { inside in
                waiting?.cancel()
                waiting = nil
                guard inside, let text, !text.isEmpty else {
                    shown = false
                    return
                }
                waiting = Task { @MainActor in
                    try? await Task.sleep(for: Self.delay)
                    if !Task.isCancelled { shown = true }
                }
            }
            .onDisappear {
                waiting?.cancel()
                shown = false
            }
            .anchorPreference(key: EngineTooltipKey.self, value: .bounds) { anchor in
                guard let text, !text.isEmpty, shown || pinned || restsOn == text else { return nil }
                return EngineTooltipRequest(text: text, anchor: anchor, pinned: pinned)
            }
    }
}

/// Lays out the one tooltip card over a window: at its own width up to the window's less its
/// margins, where `EngineTooltipPlacement` puts it.
struct EngineTooltipLayout: Layout {
    let anchor: CGRect

    func sizeThatFits(proposal: ProposedViewSize, subviews: Subviews, cache: inout ()) -> CGSize {
        proposal.replacingUnspecifiedDimensions()
    }

    func placeSubviews(in bounds: CGRect, proposal: ProposedViewSize, subviews: Subviews, cache: inout ()) {
        guard let card = subviews.first else { return }
        let widest = EngineTooltipPlacement.widest(in: bounds.size)
        let ideal = card.sizeThatFits(.unspecified)
        let size = ideal.width <= widest
            ? ideal
            : card.sizeThatFits(ProposedViewSize(width: widest, height: nil))
        let origin = EngineTooltipPlacement.origin(anchor: anchor, size: size, bounds: bounds.size)
        card.place(
            at: CGPoint(x: bounds.minX + origin.x, y: bounds.minY + origin.y),
            anchor: .topLeading,
            proposal: ProposedViewSize(size)
        )
    }
}

/// The canvas's tooltip card: 12 regular in the ink on the surface, inside a 1 point edge at
/// radius 6, 8 across and 4 down, with a small shadow; a pinned one, "Copied", on the raised fill,
/// as the canvas's "Icon Button Copied" draws it.
struct EngineTooltipCard: View {
    let text: String
    var pinned = false
    let palette: EnginePalette

    var body: some View {
        Text(text)
            .engineType(12, color: palette.ink)
            .fixedSize(horizontal: false, vertical: true)
            .padding(.horizontal, 8)
            .padding(.vertical, 4)
            .background(RoundedRectangle(cornerRadius: EngineMetrics.radiusMedium)
                .fill(pinned ? palette.raised : palette.surface))
            .overlay(RoundedRectangle(cornerRadius: EngineMetrics.radiusMedium)
                .strokeBorder(palette.edge, lineWidth: 1))
            .shadow(color: .black.opacity(0.1), radius: 1.5, x: 0, y: 1)
            .allowsHitTesting(false)
            .accessibilityHidden(true)
    }
}

/// Draws the tooltip a control of the window asks for over the window's content.
struct EngineTooltipHost: ViewModifier {
    @Environment(\.colorScheme) private var scheme

    func body(content: Content) -> some View {
        content.overlayPreferenceValue(EngineTooltipKey.self) { request in
            // The card fades in and out, a little faster out, and never moves: another control's
            // help is a card of its own.
            ZStack {
                if let request {
                    GeometryReader { proxy in
                        EngineTooltipLayout(anchor: proxy[request.anchor]) {
                            EngineTooltipCard(text: request.text, pinned: request.pinned, palette: .of(scheme))
                        }
                    }
                    .allowsHitTesting(false)
                    .id(request.text)
                    .transition(EngineMotion.tooltipTransition)
                }
            }
            .animation(EngineMotion.tooltip(shown: request != nil), value: request?.text)
        }
    }
}

extension View {
    /// The control's help, shown in its window's tooltip card (`EngineTooltip`), at once while
    /// `pinned`; a screen reader hears the control's own label and hint, not this.
    func engineTooltip(_ text: String?, pinned: Bool = false) -> some View {
        modifier(EngineTooltip(text: text, pinned: pinned))
    }

    /// The window root that draws its controls' tooltips inside the window (`EngineTooltipHost`).
    func engineTooltipHost() -> some View {
        modifier(EngineTooltipHost())
    }
}
