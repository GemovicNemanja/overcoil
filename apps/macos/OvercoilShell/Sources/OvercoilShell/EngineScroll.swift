// What everything that scrolls in the engine app shares (spec/design/visual-system.md, long
// content): the thin indicator that says where the content is, in place of the system's scroll
// bar, which macOS may be set to always show, wide and at the cost of the content's width; and the
// way a panel folded again brings its heading back into view.

import SwiftUI

extension View {
    /// The thin indicator over this content of a scroll view, which hides the system's bar with
    /// `.scrollIndicators(.never)`. It is drawn in the content's own space from what the scroll
    /// view shows of it, so it moves with it in the same frame.
    func engineIndicator(_ tint: EngineGlassTint) -> some View {
        overlay {
            EngineShownPart { shown, height in
                EngineListIndicator(shown: shown, height: height, tint: tint)
            }
            .allowsHitTesting(false)
            .accessibilityHidden(true)
        }
    }
}

/// Draws with the part of a scroll view's content that shows, in the content's own space, held
/// inside the content while it bounces, and the content's height.
struct EngineShownPart<Drawing: View>: View {
    @ViewBuilder let drawing: (ClosedRange<CGFloat>, CGFloat) -> Drawing

    var body: some View {
        GeometryReader { proxy in
            let height = proxy.size.height
            let visible = proxy.bounds(of: .scrollView(axis: .vertical))
            drawing(Self.shown(visible, height: height), height)
        }
    }

    static func shown(_ visible: CGRect?, height: CGFloat) -> ClosedRange<CGFloat> {
        guard let visible, visible.height < height else { return 0...max(0, height) }
        let top = min(max(0, visible.minY), height - visible.height)
        return top...(top + visible.height)
    }
}

/// Where scrolled content is: a 4 point capsule 3 from the menu's or the window's edge, as long as
/// the part of the content that shows is of the whole, 3 clear of its top and bottom.
struct EngineListIndicator: View {
    let shown: ClosedRange<CGFloat>
    let height: CGFloat
    let tint: EngineGlassTint

    static let width: CGFloat = 4
    static let inset: CGFloat = 3
    static let least: CGFloat = 16

    /// The indicator's top and length in the content's space; none for a list that shows whole.
    static func bar(_ shown: ClosedRange<CGFloat>, height: CGFloat) -> (top: CGFloat, length: CGFloat)? {
        let room = shown.upperBound - shown.lowerBound
        let past = height - room
        guard past > EngineMenuSections.slack else { return nil }
        let track = max(0, room - 2 * inset)
        let length = min(track, max(least, track * room / height))
        return (shown.lowerBound + inset + (track - length) * shown.lowerBound / past, length)
    }

    var body: some View {
        if let bar = Self.bar(shown, height: height) {
            Capsule().fill(tint.color)
                .frame(width: Self.width, height: bar.length)
                .padding(.trailing, Self.inset)
                .padding(.top, bar.top)
                .frame(maxWidth: .infinity, maxHeight: .infinity, alignment: .topTrailing)
        }
    }
}

// MARK: A folded panel's heading

private struct EngineScrollKey: EnvironmentKey {
    static let defaultValue: ScrollViewProxy? = nil
}

extension EnvironmentValues {
    /// The scroll view a window's body is in while it scrolls.
    var engineScroll: ScrollViewProxy? {
        get { self[EngineScrollKey.self] }
        set { self[EngineScrollKey.self] = newValue }
    }
}

/// A panel's heading that comes back to the top of the body when the panel folds and the heading
/// had scrolled away over it.
struct EngineHeadingReturns: ViewModifier {
    let open: Bool
    @Environment(\.engineScroll) private var scroll
    @Environment(\.accessibilityReduceMotion) private var reduceMotion
    @SwiftUI.State private var anchor = UUID()
    /// Whether the body shows from below the heading's top.
    @SwiftUI.State private var away = false

    func body(content: Content) -> some View {
        content
            .background {
                GeometryReader { proxy in
                    let top = proxy.bounds(of: .scrollView(axis: .vertical))?.minY ?? 0
                    Color.clear.onChange(of: top > 1, initial: true) { _, now in away = now }
                }
            }
            .id(anchor)
            .onChange(of: open) { was, now in
                guard was, !now, away, let scroll else { return }
                EngineMotion.scroll(scroll, to: anchor, EngineMotionLook(reduceMotion: reduceMotion))
            }
    }
}
