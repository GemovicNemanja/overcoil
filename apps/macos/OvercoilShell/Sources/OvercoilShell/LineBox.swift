// Lines of type as the design sets them. The canvas sets its text in CSS line boxes: a line of
// `multiple` times the size, with the face's own line (its ascent and descent each rounded to a
// pixel) centered in it, or with no multiple the face's own line alone (`leading-normal`). SwiftUI
// lays a line of the same face out at the same height, its ascent and descent each rounded to a
// point, so `lineBox(_:_:)` adds what the design's box adds over it: half above the first line,
// half below the last and all of it between lines. The words are Inter and the quoted data the
// system's monospaced face, the faces the canvas names (`EngineFont`).

import AppKit
import SwiftUI

enum LineBox {
    /// The design draws a box's hairline outside its padding, where a stroked border draws inside
    /// it, so a bordered box's padding takes the hairline too.
    static let border: CGFloat = 1

    /// The face's own line at `size`, as both the canvas and SwiftUI lay it out: its ascent and
    /// descent each rounded to a point.
    static func faceLine(size: CGFloat, monospaced: Bool = false) -> CGFloat {
        let font = monospaced ? EngineFont.nsMono(size) : EngineFont.nsFont(size)
        return font.ascender.rounded() + (-font.descender).rounded()
    }

    /// The space above the first line, below the last and between lines that set the face at
    /// `size` in the design's boxes of `multiple` times the size, or in its own line with none.
    static func insets(size: CGFloat, multiple: CGFloat? = nil, monospaced: Bool = false) -> (top: CGFloat, bottom: CGFloat, between: CGFloat) {
        let line = faceLine(size: size, monospaced: monospaced)
        let extra = max(0, (multiple.map { $0 * size } ?? line) - line)
        return (extra / 2, extra / 2, extra)
    }
}

/// A text's line box.
private struct LineBoxModifier: ViewModifier {
    let size: CGFloat
    let multiple: CGFloat?
    let monospaced: Bool

    func body(content: Content) -> some View {
        let insets = LineBox.insets(size: size, multiple: multiple, monospaced: monospaced)
        return content
            .lineSpacing(insets.between)
            .padding(.top, insets.top)
            .padding(.bottom, insets.bottom)
    }
}

extension View {
    /// This text's lines in the design's boxes, `multiple` times its `size`, or the face's own
    /// line with none, in Inter or the system's monospaced face.
    func lineBox(_ size: CGFloat, _ multiple: CGFloat? = nil, monospaced: Bool = false) -> some View {
        modifier(LineBoxModifier(size: size, multiple: multiple, monospaced: monospaced))
    }
}
