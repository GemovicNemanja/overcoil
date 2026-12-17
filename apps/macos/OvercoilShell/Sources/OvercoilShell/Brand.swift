// Overcoil's brand as the canvas draws it (spec/design/visual-system.md, the brand): the coil
// spring, bare in the ink of the appearance with its back segments at 40% of it, at the menu's
// head and in setup's welcome heading; and the wordmark, its first part in Inter's bold face
// directly before the rest in its regular one. The spring on its tile is the app icon's alone,
// drawn from the bundle's icon. The menu bar draws the one-line spring (`EngineGlyph.overcoil`).
// Nothing here is a word a person reads; the wordmark's parts are the core's.

import OvercoilCore
import SwiftUI

/// The spring on the canvas's 24 point grid: three back segments and two front ones, drawn back
/// first so the front ones cross over them, each stroked with round ends and no fill.
enum SpringMark {
    static let back = [
        "M 5 5.5 C 5 3.8 19 3.8 19 5.5",
        "M 5 9.3 C 5 11 19 11 19 12.7",
        "M 5 16.5 C 5 18.2 19 18.2 19 19.9",
    ]
    static let front = [
        "M 19 5.5 C 19 7.2 5 7.6 5 9.3",
        "M 19 12.7 C 19 14.4 5 14.8 5 16.5",
    ]
    /// The spring as one line, back and front joined in the order they run, for the one-color
    /// menu bar glyph.
    static let line = "M 5 5.5 C 5 3.8 19 3.8 19 5.5 C 19 7.2 5 7.6 5 9.3 C 5 11 19 11 19 12.7 "
        + "C 19 14.4 5 14.8 5 16.5 C 5 18.2 19 18.2 19 19.9"
}

/// The two-tone spring at `size` points square, stroked `lineWidth` on its grid, its back segments
/// in `back` and its front ones in `front`.
struct BrandSpring: View {
    let back: Color
    let front: Color
    let size: CGFloat
    let lineWidth: CGFloat

    /// The bare spring in one ink: its front segments in `ink`, its back ones in the same ink at
    /// `bareBackOpacity`.
    init(ink: Color, size: CGFloat, lineWidth: CGFloat) {
        self.init(back: ink.opacity(Self.bareBackOpacity), front: ink, size: size, lineWidth: lineWidth)
    }

    init(back: Color, front: Color, size: CGFloat, lineWidth: CGFloat) {
        self.back = back
        self.front = front
        self.size = size
        self.lineWidth = lineWidth
    }

    /// The bare spring's back segments' share of its ink.
    static let bareBackOpacity = 0.4

    var body: some View {
        Canvas { context, canvasSize in
            let scale = canvasSize.width / 24
            let transform = CGAffineTransform(scaleX: scale, y: scale)
            let stroke = StrokeStyle(lineWidth: lineWidth * scale, lineCap: .round)
            for (paths, color) in [(SpringMark.back, back), (SpringMark.front, front)] {
                for data in paths {
                    context.stroke(GlyphPath.parse(data).applying(transform), with: .color(color), style: stroke)
                }
            }
        }
        .frame(width: size, height: size)
        .accessibilityHidden(true)
    }
}

/// The menu's head's brand: the bare spring `coil` points square in `ink`, stroked `lineWidth` on
/// its grid, with no tile, `gap` before the wordmark at `wordmarkSize` in the same ink.
struct BrandHead: View {
    static let coil: CGFloat = 20
    static let lineWidth: CGFloat = 2.6
    static let gap: CGFloat = 8
    static let wordmarkSize: CGFloat = 15

    let wordmark: WordmarkView
    let ink: Color

    var body: some View {
        HStack(spacing: Self.gap) {
            BrandSpring(ink: ink, size: Self.coil, lineWidth: Self.lineWidth)
            BrandWordmark(wordmark: wordmark, size: Self.wordmarkSize, color: ink)
        }
    }
}

/// The wordmark at `size`: the core's strong part in the bold face directly before its rest in
/// the regular one, tracked `tracking` on a line `leading` times its size, in one ink.
struct BrandWordmark: View {
    let wordmark: WordmarkView
    let size: CGFloat
    var tracking: CGFloat = -0.3
    var leading: CGFloat = EngineLeading.standard
    let color: Color

    var body: some View {
        (Text(wordmark.strong).font(EngineFont.font(size, .bold))
            + Text(wordmark.rest).font(EngineFont.font(size)))
            .tracking(tracking)
            .foregroundStyle(color)
            .lineBox(size, leading)
            .fixedSize()
    }
}
