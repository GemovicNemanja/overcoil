// The engine app's glyphs as the canvas draws them: Wonder's icons (aquila-lab/wonder-icons, MIT;
// their notice is in THIRD_PARTY_NOTICES.md at the repository's root), filled outlines on a
// 16 point grid with 1 point lines and, where a glyph shows above 16, their 20 point drawings;
// the Touch ID fingerprint, Lucide's (ISC, its notice beside Wonder's), stroked 2 on a 24 point
// grid; and the Overcoil glyph, the coil spring
// as one line. `GlyphPath` reads the path data; `EngineGlyphView` scales a glyph's drawing to the
// size a view sets and fills or strokes each part in the color the view gives it. Nothing here is
// a word a person reads.

import SwiftUI

/// Path data in the SVG form the canvas writes, as a SwiftUI path on its own grid.
enum GlyphPath {
    /// The path `data` draws: moves, lines, cubic and quadratic curves, arcs and closes, absolute
    /// and relative.
    static func parse(_ data: String) -> Path {
        var reader = Reader(Array(data.utf8))
        var path = Path()
        var current = CGPoint.zero
        var start = CGPoint.zero
        var lastControl: CGPoint?
        var lastQuadratic: CGPoint?
        var command: UInt8 = 0
        while true {
            reader.skipSeparators()
            guard let next = reader.peek() else { break }
            if Reader.isCommand(next) {
                command = next
                reader.advance()
            } else if command == 0 {
                break
            }
            let relative = command >= 97
            func point() -> CGPoint? {
                guard let x = reader.number(), let y = reader.number() else { return nil }
                return relative ? CGPoint(x: current.x + x, y: current.y + y) : CGPoint(x: x, y: y)
            }
            var smoothCubic: CGPoint?
            var smoothQuadratic: CGPoint?
            switch command | 0x20 {
            case UInt8(ascii: "m"):
                guard let to = point() else { return path }
                path.move(to: to)
                current = to
                start = to
                // Further pairs after a move are lines.
                command = relative ? UInt8(ascii: "l") : UInt8(ascii: "L")
            case UInt8(ascii: "l"):
                guard let to = point() else { return path }
                path.addLine(to: to)
                current = to
            case UInt8(ascii: "h"):
                guard let x = reader.number() else { return path }
                current = CGPoint(x: relative ? current.x + x : x, y: current.y)
                path.addLine(to: current)
            case UInt8(ascii: "v"):
                guard let y = reader.number() else { return path }
                current = CGPoint(x: current.x, y: relative ? current.y + y : y)
                path.addLine(to: current)
            case UInt8(ascii: "c"):
                guard let first = point(), let second = point(), let to = point() else { return path }
                path.addCurve(to: to, control1: first, control2: second)
                smoothCubic = second
                current = to
            case UInt8(ascii: "s"):
                let first = lastControl.map { CGPoint(x: 2 * current.x - $0.x, y: 2 * current.y - $0.y) } ?? current
                guard let second = point(), let to = point() else { return path }
                path.addCurve(to: to, control1: first, control2: second)
                smoothCubic = second
                current = to
            case UInt8(ascii: "q"):
                guard let control = point(), let to = point() else { return path }
                path.addQuadCurve(to: to, control: control)
                smoothQuadratic = control
                current = to
            case UInt8(ascii: "t"):
                let control = lastQuadratic.map { CGPoint(x: 2 * current.x - $0.x, y: 2 * current.y - $0.y) } ?? current
                guard let to = point() else { return path }
                path.addQuadCurve(to: to, control: control)
                smoothQuadratic = control
                current = to
            case UInt8(ascii: "a"):
                guard let rx = reader.number(), let ry = reader.number(), let rotation = reader.number(),
                      let large = reader.flag(), let sweep = reader.flag(), let to = point()
                else { return path }
                addArc(to: &path, from: current, to: to, radii: CGSize(width: rx, height: ry),
                       rotation: rotation, large: large, sweep: sweep)
                current = to
            case UInt8(ascii: "z"):
                path.closeSubpath()
                current = start
            default:
                return path
            }
            lastControl = smoothCubic
            lastQuadratic = smoothQuadratic
        }
        return path
    }

    /// An elliptical arc from `from` to `to`, as SVG's endpoint form describes it, drawn as cubic
    /// curves of at most a quarter turn each.
    static func addArc(to path: inout Path, from: CGPoint, to: CGPoint, radii: CGSize, rotation: CGFloat, large: Bool, sweep: Bool) {
        var rx = abs(radii.width)
        var ry = abs(radii.height)
        guard rx > 0, ry > 0, from != to else {
            path.addLine(to: to)
            return
        }
        let phi = rotation * .pi / 180
        let cosPhi = cos(phi)
        let sinPhi = sin(phi)
        let dx = (from.x - to.x) / 2
        let dy = (from.y - to.y) / 2
        let x1 = cosPhi * dx + sinPhi * dy
        let y1 = -sinPhi * dx + cosPhi * dy
        let lambda = (x1 * x1) / (rx * rx) + (y1 * y1) / (ry * ry)
        if lambda > 1 {
            rx *= lambda.squareRoot()
            ry *= lambda.squareRoot()
        }
        let numerator = rx * rx * ry * ry - rx * rx * y1 * y1 - ry * ry * x1 * x1
        let denominator = rx * rx * y1 * y1 + ry * ry * x1 * x1
        var factor = (max(0, numerator) / denominator).squareRoot()
        if large == sweep { factor = -factor }
        let cx1 = factor * rx * y1 / ry
        let cy1 = -factor * ry * x1 / rx
        let cx = cosPhi * cx1 - sinPhi * cy1 + (from.x + to.x) / 2
        let cy = sinPhi * cx1 + cosPhi * cy1 + (from.y + to.y) / 2
        func angle(_ ux: CGFloat, _ uy: CGFloat, _ vx: CGFloat, _ vy: CGFloat) -> CGFloat {
            let sign: CGFloat = ux * vy - uy * vx < 0 ? -1 : 1
            let dot = ux * vx + uy * vy
            let length = (ux * ux + uy * uy).squareRoot() * (vx * vx + vy * vy).squareRoot()
            return sign * acos(max(-1, min(1, dot / length)))
        }
        let theta = angle(1, 0, (x1 - cx1) / rx, (y1 - cy1) / ry)
        var delta = angle((x1 - cx1) / rx, (y1 - cy1) / ry, (-x1 - cx1) / rx, (-y1 - cy1) / ry)
        if !sweep, delta > 0 { delta -= 2 * .pi }
        if sweep, delta < 0 { delta += 2 * .pi }
        let segments = max(1, Int((abs(delta) / (.pi / 2)).rounded(.up)))
        let step = delta / CGFloat(segments)
        let kappa = 4.0 / 3.0 * tan(step / 4)
        func point(_ t: CGFloat) -> CGPoint {
            let x = rx * cos(t)
            let y = ry * sin(t)
            return CGPoint(x: cx + cosPhi * x - sinPhi * y, y: cy + sinPhi * x + cosPhi * y)
        }
        func derivative(_ t: CGFloat) -> CGPoint {
            let x = -rx * sin(t)
            let y = ry * cos(t)
            return CGPoint(x: cosPhi * x - sinPhi * y, y: sinPhi * x + cosPhi * y)
        }
        var t = theta
        for _ in 0..<segments {
            let end = t + step
            let p0 = point(t)
            let p3 = point(end)
            let d0 = derivative(t)
            let d3 = derivative(end)
            path.addCurve(
                to: p3,
                control1: CGPoint(x: p0.x + kappa * d0.x, y: p0.y + kappa * d0.y),
                control2: CGPoint(x: p3.x - kappa * d3.x, y: p3.y - kappa * d3.y)
            )
            t = end
        }
    }

    struct Reader {
        let bytes: [UInt8]
        var index = 0

        init(_ bytes: [UInt8]) {
            self.bytes = bytes
        }

        static func isCommand(_ byte: UInt8) -> Bool {
            "MmLlHhVvCcSsQqTtAaZz".utf8.contains(byte)
        }

        func peek() -> UInt8? {
            index < bytes.count ? bytes[index] : nil
        }

        mutating func advance() {
            index += 1
        }

        mutating func skipSeparators() {
            while let byte = peek(), byte == 32 || byte == 44 || byte == 9 || byte == 10 || byte == 13 {
                index += 1
            }
        }

        /// One arc flag, which the canvas may write without a separator after it.
        mutating func flag() -> Bool? {
            skipSeparators()
            guard let byte = peek(), byte == UInt8(ascii: "0") || byte == UInt8(ascii: "1") else { return nil }
            index += 1
            return byte == UInt8(ascii: "1")
        }

        mutating func number() -> CGFloat? {
            skipSeparators()
            let begin = index
            if let byte = peek(), byte == UInt8(ascii: "-") || byte == UInt8(ascii: "+") { index += 1 }
            var dot = false
            var exponent = false
            while let byte = peek() {
                if byte >= 48 && byte <= 57 {
                    index += 1
                } else if byte == UInt8(ascii: "."), !dot, !exponent {
                    dot = true
                    index += 1
                } else if byte == UInt8(ascii: "e") || byte == UInt8(ascii: "E"), !exponent {
                    exponent = true
                    index += 1
                    if let sign = peek(), sign == UInt8(ascii: "-") || sign == UInt8(ascii: "+") { index += 1 }
                } else {
                    break
                }
            }
            guard index > begin, let text = String(bytes: bytes[begin..<index], encoding: .ascii),
                  let value = Double(text)
            else {
                index = begin
                return nil
            }
            return CGFloat(value)
        }
    }
}

/// One part of a glyph: a stroked path, or a filled one, which Wonder's outlines are.
struct GlyphPart: Equatable {
    let data: String
    var filled = false
    /// The stroke's width on the drawing's grid; a filled part draws no stroke.
    var lineWidth: CGFloat = 2

    /// A filled outline, as Wonder draws its icons.
    static func fill(_ data: String) -> GlyphPart {
        GlyphPart(data: data, filled: true, lineWidth: 0)
    }
}

/// A glyph's drawing: its parts on a square grid `grid` points across.
struct GlyphDrawing: Equatable {
    let grid: CGFloat
    let parts: [GlyphPart]

    /// Wonder's 16 point drawing: each path a filled outline.
    static func wonder(_ data: String...) -> GlyphDrawing {
        GlyphDrawing(grid: 16, parts: data.map(GlyphPart.fill))
    }

    /// Wonder's 20 point drawing, for a glyph shown above 16.
    static func wonder20(_ data: String...) -> GlyphDrawing {
        GlyphDrawing(grid: 20, parts: data.map(GlyphPart.fill))
    }
}

/// The glyphs the engine app draws, each named for the Wonder icon it is.
enum EngineGlyph: CaseIterable {
    /// The menu bar's Overcoil glyph: the spring as one line, stroked 2.4 on the 24 point grid.
    case overcoil
    /// The Touch ID fingerprint, Lucide's, stroked 2 on the 24 point grid: the one glyph Wonder's
    /// set doesn't replace.
    case touchID
    case key
    case pencil
    /// A page: a new version waiting in Needs you, and a result's file card.
    case file
    case link
    /// The menu's Commands.
    case list
    case folder
    case folderPlus
    /// A clock: the menu's Schedules and the Schedules window's notice.
    case recent
    /// The menu's Settings.
    case settings
    /// The menu's Quit.
    case logOut
    /// The menu's Appearance.
    case contrast
    case chevronRight
    case chevronLeft
    case chevronDown
    case chevronUp
    case check
    case close
    /// A step a stop kept from finishing.
    case square
    /// Running, and a clean-up step that runs.
    case loader
    case play
    case pause
    case archive
    case delete
    /// A Connections row's Disconnect, and Stream Deck's key when Overcoil isn't connected.
    case unlink
    /// A Commands row's Disable.
    case minusCircle
    /// A Commands row's Enable, and a request waiting in Needs you: Wonder's minus-circle ring
    /// with a check stroked 1 in place of its bar, as the canvas draws `wonder/circle-check`.
    case circleCheck
    case eye
    /// A revealed value's Hide: Wonder's eye struck through with unlink's slash, since the set
    /// has no eye-off.
    case eyeOff
    case externalLink
    case copy
    case terminal
    case command
    /// Four squares, setup's next step for Stream Deck.
    case grid
    case arrowRight
    /// A circled i, leading the Connections window's notice.
    case infoCircle
    /// A refused approval's box: the triangle with an exclamation mark.
    case warning
    /// A result's Run again.
    case retry

    /// The drawing a glyph `size` points square draws: Wonder's 20 point one above 16 where the
    /// glyph has one, otherwise its own.
    func drawing(size: CGFloat) -> GlyphDrawing {
        size > 16 ? large ?? drawing : drawing
    }

    /// The parts of the glyph's own drawing.
    var parts: [GlyphPart] { drawing.parts }

    /// The glyph's own drawing: Wonder's 16 point one, or the fingerprint's and the spring's on
    /// the 24 point grid.
    var drawing: GlyphDrawing {
        switch self {
        case .overcoil:
            return GlyphDrawing(grid: 24, parts: [GlyphPart(data: SpringMark.line, lineWidth: 2.4)])
        case .touchID:
            // The Graphite pages' fingerprint, stroked.
            return GlyphDrawing(grid: 24, parts: [
                GlyphPart(data: "M 12 10a2 2 0 0 0-2 2c0 1.02-.1 2.51-.26 4"),
                GlyphPart(data: "M 14 13.12c0 2.38 0 6.38-1 8.88"),
                GlyphPart(data: "M 17.29 21.02c.12-.6.43-2.3.5-3.02"),
                GlyphPart(data: "M 2 12a10 10 0 0 1 18-6"),
                GlyphPart(data: "M 2 16h.01"),
                GlyphPart(data: "M 21.8 16c.2-2 .131-5.354 0-6"),
                GlyphPart(data: "M 5 19.5C 5.5 18 6 15 6 12a6 6 0 0 1 .34-2"),
                GlyphPart(data: "M 8.65 22c.21-.66.45-1.32.57-2"),
                GlyphPart(data: "M 9 6.8a6 6 0 0 1 9 5.2v2"),
            ])
        case .circleCheck:
            return GlyphDrawing(grid: 16, parts: [
                .fill("M 13 8 C 13 5.239 10.761 3 8 3 C 5.239 3 3 5.239 3 8 C 3 10.761 5.239 13 8 13 C 10.761 13 13 10.761 13 8Z"
                    + "M 14 8 C 14 11.314 11.314 14 8 14 C 4.686 14 2 11.314 2 8 C 2 4.686 4.686 2 8 2 C 11.314 2 14 4.686 14 8Z"),
                GlyphPart(data: "M 5.4 8.2 L 7.25 10.05 L 10.6 5.8", lineWidth: 1),
            ])
        case .eyeOff:
            return GlyphDrawing(grid: 16, parts: EngineGlyph.eye.drawing.parts + [
                .fill("M 3.146 3.146 C 3.342 2.951 3.658 2.951 3.854 3.146 L 12.854 12.146 C 13.049 12.342 13.049 12.658 12.854 12.854 "
                    + "C 12.658 13.049 12.342 13.049 12.146 12.854 L 3.146 3.853 C 2.951 3.658 2.951 3.342 3.146 3.146Z"),
            ])
        case .key:
            return .wonder("M 10.2 6.2 C 10.2 5.98 10.021 5.8 9.8 5.8 C 9.579 5.8 9.4 5.979 9.4 6.2 C 9.4 6.421 9.58 6.6 9.8 6.6 C 10.021 6.599 10.2 6.421 10.2 6.2ZM 11.2 6.2 C 11.2 6.973 10.573 7.599 9.8 7.6 C 9.027 7.6 8.4 6.973 8.4 6.2 C 8.4 5.427 9.027 4.8 9.8 4.8 C 10.573 4.8 11.2 5.427 11.2 6.2ZM 12.6 6.2 C 12.6 4.654 11.347 3.4 9.8 3.4 C 8.254 3.4 7 4.653 7 6.2 C 7 6.577 7.074 6.936 7.208 7.263 C 7.285 7.45 7.243 7.664 7.1 7.807 L 3.429 11.478 C 3.411 11.497 3.4 11.522 3.4 11.548 V 12.6 H 4.452 C 4.478 12.6 4.503 12.589 4.522 12.571 L 5.4 11.693 V 10.999 C 5.4 10.558 5.758 10.2 6.2 10.2 H 6.893 L 8.193 8.9 L 8.25 8.851 C 8.389 8.748 8.574 8.723 8.737 8.791 C 9.064 8.925 9.423 9 9.8 9 C 11.347 8.999 12.6 7.746 12.6 6.2ZM 13.6 6.2 C 13.6 8.298 11.899 9.999 9.8 10 C 9.41 10 9.032 9.94 8.676 9.83 L 7.542 10.965 C 7.392 11.115 7.188 11.2 6.976 11.2 H 6.4 V 11.776 C 6.4 11.961 6.335 12.14 6.218 12.283 L 6.166 12.341 L 5.229 13.278 C 5.023 13.484 4.743 13.6 4.452 13.6 H 3.2 C 2.758 13.6 2.4 13.242 2.4 12.8 V 11.548 C 2.4 11.257 2.516 10.977 2.722 10.771 L 6.169 7.323 C 6.06 6.967 6 6.59 6 6.2 C 6 4.101 7.702 2.4 9.8 2.4 C 11.899 2.4 13.6 4.101 13.6 6.2Z")
        case .pencil:
            return .wonder("M 9.396 3.397 C 10.282 2.511 11.718 2.511 12.604 3.397 C 13.489 4.282 13.489 5.718 12.604 6.604 L 6.354 12.854 C 6.26 12.947 6.133 13 6 13 H 3.5 C 3.224 13 3 12.776 3 12.5 V 10 C 3 9.867 3.053 9.74 3.146 9.647 L 9.396 3.397ZM 4 10.207 V 12 H 5.793 L 10.293 7.5 L 8.5 5.707 L 4 10.207ZM 11.896 4.104 C 11.401 3.608 10.599 3.608 10.104 4.104 L 9.207 5 L 11 6.793 L 11.896 5.897 C 12.392 5.401 12.392 4.599 11.896 4.104Z")
        case .file:
            return .wonder("M 12 11 C 12 12.105 11.105 13 10 13 H 6 C 4.895 13 4 12.105 4 11 V 4 C 4 2.895 4.895 2 6 2 H 8 C 8.133 2 8.26 2.053 8.354 2.146 L 11.854 5.646 C 11.947 5.74 12 5.867 12 6 V 11ZM 8.5 4.5 C 8.5 5.052 8.948 5.5 9.5 5.5 H 10.293 L 8.5 3.707 V 4.5ZM 5 11 C 5 11.552 5.448 12 6 12 H 10 C 10.552 12 11 11.552 11 11 V 6.5 H 9.5 C 8.395 6.5 7.5 5.605 7.5 4.5 V 3 H 6 C 5.448 3 5 3.448 5 4 V 11Z")
        case .link:
            return .wonder("M 11.414 4.586 C 10.633 3.805 9.367 3.805 8.586 4.586 L 7.353 5.818 C 7.158 6.013 6.842 6.013 6.646 5.818 C 6.451 5.623 6.451 5.306 6.646 5.111 L 7.879 3.879 C 9.05 2.707 10.95 2.707 12.121 3.879 C 13.293 5.05 13.293 6.95 12.121 8.121 L 10.889 9.354 C 10.694 9.549 10.377 9.549 10.182 9.354 C 9.987 9.159 9.987 8.842 10.182 8.647 L 11.414 7.414 C 12.195 6.633 12.195 5.367 11.414 4.586ZM 3.879 12.121 C 2.707 10.95 2.707 9.05 3.879 7.879 L 5.111 6.647 C 5.306 6.452 5.622 6.452 5.818 6.647 C 6.013 6.842 6.013 7.159 5.818 7.354 L 4.586 8.586 C 3.805 9.367 3.805 10.633 4.586 11.414 C 5.367 12.195 6.633 12.195 7.414 11.414 L 8.647 10.182 C 8.842 9.987 9.159 9.986 9.354 10.182 C 9.549 10.377 9.549 10.694 9.354 10.889 L 8.121 12.121 C 6.95 13.293 5.05 13.293 3.879 12.121ZM 9.146 6.147 C 9.342 5.951 9.658 5.951 9.854 6.147 C 10.049 6.342 10.049 6.658 9.854 6.854 L 6.854 9.854 C 6.658 10.049 6.342 10.049 6.146 9.854 C 5.951 9.658 5.951 9.342 6.146 9.147 L 9.146 6.147Z")
        case .list:
            return .wonder("M 6.5 10.6 C 6.5 10.312 6.5 10.126 6.488 9.984 C 6.477 9.849 6.458 9.798 6.445 9.773 C 6.397 9.679 6.321 9.603 6.227 9.555 C 6.202 9.542 6.151 9.523 6.016 9.512 C 5.874 9.5 5.688 9.5 5.4 9.5 H 5.1 C 4.812 9.5 4.626 9.5 4.484 9.512 C 4.349 9.523 4.298 9.542 4.273 9.555 C 4.179 9.603 4.103 9.679 4.055 9.773 C 4.042 9.798 4.023 9.849 4.012 9.984 C 4 10.126 4 10.312 4 10.6 V 10.9 C 4 11.188 4 11.374 4.012 11.516 C 4.023 11.651 4.042 11.702 4.055 11.727 C 4.103 11.821 4.179 11.897 4.273 11.945 C 4.298 11.958 4.349 11.977 4.484 11.988 C 4.626 12 4.812 12 5.1 12 H 5.4 C 5.688 12 5.874 12 6.016 11.988 C 6.151 11.977 6.202 11.958 6.227 11.945 C 6.321 11.897 6.397 11.821 6.445 11.727 C 6.458 11.702 6.477 11.651 6.488 11.516 C 6.5 11.374 6.5 11.188 6.5 10.9 V 10.6ZM 12.5 10 C 12.776 10 13 10.224 13 10.5 C 13 10.776 12.776 11 12.5 11 H 9 C 8.724 11 8.5 10.776 8.5 10.5 C 8.5 10.224 8.724 10 9 10 H 12.5ZM 6.5 5.1 C 6.5 4.812 6.5 4.626 6.488 4.484 C 6.477 4.349 6.458 4.298 6.445 4.273 C 6.397 4.179 6.321 4.103 6.227 4.055 C 6.202 4.042 6.151 4.023 6.016 4.012 C 5.874 4 5.688 4 5.4 4 H 5.1 C 4.812 4 4.626 4 4.484 4.012 C 4.349 4.023 4.298 4.042 4.273 4.055 C 4.179 4.103 4.103 4.179 4.055 4.273 C 4.042 4.298 4.023 4.349 4.012 4.484 C 4 4.626 4 4.812 4 5.1 V 5.4 C 4 5.688 4 5.874 4.012 6.016 C 4.023 6.151 4.042 6.202 4.055 6.227 C 4.103 6.321 4.179 6.397 4.273 6.445 C 4.298 6.458 4.349 6.477 4.484 6.488 C 4.626 6.5 4.812 6.5 5.1 6.5 H 5.4 C 5.688 6.5 5.874 6.5 6.016 6.488 C 6.151 6.477 6.202 6.458 6.227 6.445 C 6.321 6.397 6.397 6.321 6.445 6.227 C 6.458 6.202 6.477 6.151 6.488 6.016 C 6.5 5.874 6.5 5.688 6.5 5.4 V 5.1ZM 12.5 5 C 12.776 5 13 5.224 13 5.5 C 13 5.776 12.776 6 12.5 6 H 9 C 8.724 6 8.5 5.776 8.5 5.5 C 8.5 5.224 8.724 5 9 5 H 12.5ZM 7.5 10.9 C 7.5 11.172 7.5 11.406 7.484 11.598 C 7.468 11.795 7.433 11.992 7.337 12.181 C 7.193 12.463 6.963 12.693 6.681 12.837 C 6.492 12.933 6.295 12.968 6.098 12.984 C 5.906 13 5.672 13 5.4 13 H 5.1 C 4.828 13 4.594 13 4.402 12.984 C 4.205 12.968 4.008 12.933 3.819 12.837 C 3.537 12.693 3.307 12.463 3.163 12.181 C 3.067 11.992 3.032 11.795 3.016 11.598 C 3 11.406 3 11.172 3 10.9 V 10.6 C 3 10.328 3 10.094 3.016 9.902 C 3.032 9.705 3.067 9.508 3.163 9.319 C 3.307 9.037 3.537 8.807 3.819 8.663 C 4.008 8.567 4.205 8.532 4.402 8.516 C 4.594 8.5 4.828 8.5 5.1 8.5 H 5.4 C 5.672 8.5 5.906 8.5 6.098 8.516 C 6.295 8.532 6.492 8.567 6.681 8.663 C 6.963 8.807 7.193 9.037 7.337 9.319 C 7.433 9.508 7.468 9.705 7.484 9.902 C 7.5 10.094 7.5 10.328 7.5 10.6 V 10.9ZM 7.5 5.4 C 7.5 5.672 7.5 5.906 7.484 6.098 C 7.468 6.295 7.433 6.492 7.337 6.681 C 7.193 6.963 6.963 7.193 6.681 7.337 C 6.492 7.433 6.295 7.468 6.098 7.484 C 5.906 7.5 5.672 7.5 5.4 7.5 H 5.1 C 4.828 7.5 4.594 7.5 4.402 7.484 C 4.205 7.468 4.008 7.433 3.819 7.337 C 3.537 7.193 3.307 6.963 3.163 6.681 C 3.067 6.492 3.032 6.295 3.016 6.098 C 3 5.906 3 5.672 3 5.4 V 5.1 C 3 4.828 3 4.594 3.016 4.402 C 3.032 4.205 3.067 4.008 3.163 3.819 C 3.307 3.537 3.537 3.307 3.819 3.163 C 4.008 3.067 4.205 3.032 4.402 3.016 C 4.594 3 4.828 3 5.1 3 H 5.4 C 5.672 3 5.906 3 6.098 3.016 C 6.295 3.032 6.492 3.067 6.681 3.163 C 6.963 3.307 7.193 3.537 7.337 3.819 C 7.433 4.008 7.468 4.205 7.484 4.402 C 7.5 4.594 7.5 4.828 7.5 5.1 V 5.4Z")
        case .folder:
            return .wonder("M 12 8 H 4 V 9.6 C 4 10.028 4 10.32 4.019 10.545 C 4.036 10.764 4.07 10.876 4.109 10.954 C 4.205 11.142 4.358 11.295 4.546 11.391 C 4.624 11.43 4.736 11.463 4.955 11.481 C 5.18 11.5 5.472 11.5 5.9 11.5 H 10.1 C 10.528 11.5 10.82 11.5 11.045 11.481 C 11.264 11.463 11.376 11.43 11.454 11.391 C 11.642 11.295 11.795 11.142 11.891 10.954 C 11.93 10.876 11.963 10.764 11.981 10.545 C 12 10.32 12 10.028 12 9.6 V 8ZM 13 9.6 C 13 10.011 13 10.351 12.977 10.626 C 12.955 10.907 12.906 11.166 12.782 11.408 C 12.591 11.784 12.284 12.091 11.908 12.282 C 11.666 12.406 11.407 12.455 11.126 12.477 C 10.851 12.5 10.511 12.5 10.1 12.5 H 5.9 C 5.489 12.5 5.149 12.5 4.874 12.477 C 4.593 12.455 4.334 12.406 4.092 12.282 C 3.716 12.091 3.41 11.784 3.218 11.408 C 3.094 11.166 3.045 10.907 3.022 10.626 C 3 10.351 3 10.011 3 9.6 V 6.4 C 3 5.989 3 5.649 3.022 5.374 C 3.045 5.093 3.094 4.834 3.218 4.592 C 3.41 4.216 3.716 3.91 4.092 3.718 C 4.334 3.594 4.593 3.545 4.874 3.522 C 5.149 3.5 5.489 3.5 5.9 3.5 H 6.293 C 6.372 3.5 6.43 3.5 6.487 3.503 C 6.942 3.528 7.375 3.707 7.714 4.011 C 7.757 4.049 7.798 4.091 7.854 4.146 C 7.917 4.209 7.935 4.228 7.953 4.244 C 8.123 4.396 8.34 4.486 8.567 4.498 C 8.591 4.499 8.618 4.5 8.707 4.5 H 10.1 C 10.511 4.5 10.851 4.5 11.126 4.522 C 11.407 4.545 11.666 4.594 11.908 4.718 C 12.284 4.91 12.591 5.216 12.782 5.592 C 12.906 5.834 12.955 6.093 12.977 6.374 C 13 6.649 13 6.989 13 7.4 V 9.6ZM 4 7 H 11.998 C 11.996 6.777 11.993 6.602 11.981 6.455 C 11.963 6.236 11.93 6.124 11.891 6.046 C 11.795 5.858 11.642 5.705 11.454 5.609 C 11.376 5.57 11.264 5.536 11.045 5.519 C 10.82 5.5 10.528 5.5 10.1 5.5 H 8.707 C 8.628 5.5 8.57 5.5 8.513 5.497 C 8.058 5.472 7.625 5.293 7.286 4.989 C 7.243 4.951 7.202 4.909 7.146 4.854 C 7.083 4.791 7.065 4.772 7.047 4.756 C 6.877 4.604 6.66 4.514 6.433 4.502 C 6.409 4.501 6.382 4.5 6.293 4.5 H 5.9 C 5.472 4.5 5.18 4.5 4.955 4.519 C 4.736 4.536 4.624 4.57 4.546 4.609 C 4.358 4.705 4.205 4.858 4.109 5.046 C 4.07 5.124 4.036 5.236 4.019 5.455 C 4 5.68 4 5.972 4 6.4 V 7Z")
        case .folderPlus:
            return .wonder("M 3 9.6 V 6.4 C 3 5.989 3 5.649 3.022 5.374 C 3.045 5.093 3.094 4.834 3.218 4.592 C 3.41 4.216 3.716 3.91 4.092 3.718 C 4.334 3.594 4.593 3.545 4.874 3.522 C 5.149 3.5 5.489 3.5 5.9 3.5 H 6.293 C 6.372 3.5 6.43 3.5 6.487 3.503 C 6.942 3.528 7.375 3.707 7.714 4.011 C 7.757 4.049 7.798 4.091 7.854 4.146 C 7.917 4.209 7.935 4.228 7.953 4.244 C 8.123 4.396 8.34 4.486 8.567 4.498 C 8.591 4.499 8.618 4.5 8.707 4.5 H 10.1 C 10.511 4.5 10.851 4.5 11.126 4.522 C 11.407 4.545 11.666 4.594 11.908 4.718 C 12.284 4.91 12.591 5.216 12.782 5.592 C 12.906 5.834 12.955 6.093 12.977 6.374 C 13 6.649 13 6.989 13 7.4 V 9.6 C 13 10.011 13 10.351 12.977 10.626 C 12.955 10.907 12.906 11.166 12.782 11.408 C 12.591 11.784 12.284 12.091 11.908 12.282 C 11.666 12.406 11.407 12.455 11.126 12.477 C 10.851 12.5 10.511 12.5 10.1 12.5 H 5.9 C 5.489 12.5 5.149 12.5 4.874 12.477 C 4.593 12.455 4.334 12.406 4.092 12.282 C 3.716 12.091 3.41 11.784 3.218 11.408 C 3.094 11.166 3.045 10.907 3.022 10.626 C 3 10.351 3 10.011 3 9.6ZM 4 9.6 C 4 10.028 4 10.32 4.019 10.545 C 4.036 10.764 4.07 10.876 4.109 10.954 C 4.205 11.142 4.358 11.295 4.546 11.391 C 4.624 11.43 4.736 11.463 4.955 11.481 C 5.18 11.5 5.472 11.5 5.9 11.5 H 10.1 C 10.528 11.5 10.82 11.5 11.045 11.481 C 11.264 11.463 11.376 11.43 11.454 11.391 C 11.642 11.295 11.795 11.142 11.891 10.954 C 11.93 10.876 11.963 10.764 11.981 10.545 C 12 10.32 12 10.028 12 9.6 V 7.4 C 12 6.972 12 6.68 11.981 6.455 C 11.963 6.236 11.93 6.124 11.891 6.046 C 11.795 5.858 11.642 5.705 11.454 5.609 C 11.376 5.57 11.264 5.536 11.045 5.519 C 10.82 5.5 10.528 5.5 10.1 5.5 H 8.707 C 8.628 5.5 8.57 5.5 8.513 5.497 C 8.058 5.472 7.625 5.293 7.286 4.989 C 7.243 4.951 7.202 4.909 7.146 4.854 C 7.083 4.791 7.065 4.772 7.047 4.756 C 6.877 4.604 6.66 4.514 6.433 4.502 C 6.409 4.501 6.382 4.5 6.293 4.5 H 5.9 C 5.472 4.5 5.18 4.5 4.955 4.519 C 4.736 4.536 4.624 4.57 4.546 4.609 C 4.358 4.705 4.205 4.858 4.109 5.046 C 4.07 5.124 4.036 5.236 4.019 5.455 C 4 5.68 4 5.972 4 6.4 V 9.6ZM 7.5 10 V 9 H 6.5 C 6.224 9 6 8.776 6 8.5 C 6 8.224 6.224 8 6.5 8 H 7.5 V 7 C 7.5 6.724 7.724 6.5 8 6.5 C 8.276 6.5 8.5 6.724 8.5 7 V 8 H 9.5 C 9.776 8 10 8.224 10 8.5 C 10 8.776 9.776 9 9.5 9 H 8.5 V 10 C 8.5 10.276 8.276 10.5 8 10.5 C 7.724 10.5 7.5 10.276 7.5 10Z")
        case .recent:
            return .wonder("M 13 8 C 13 5.239 10.761 3 8 3 C 5.239 3 3 5.239 3 8 C 3 10.761 5.239 13 8 13 C 10.761 13 13 10.761 13 8ZM 14 8 C 14 11.314 11.314 14 8 14 C 4.686 14 2 11.314 2 8 C 2 4.686 4.686 2 8 2 C 11.314 2 14 4.686 14 8ZM 7.5 5 C 7.5 4.724 7.724 4.5 8 4.5 C 8.276 4.5 8.5 4.724 8.5 5 V 7.793 L 9.854 9.146 C 10.049 9.342 10.049 9.658 9.854 9.854 C 9.658 10.049 9.342 10.049 9.146 9.854 L 7.646 8.354 C 7.553 8.26 7.5 8.133 7.5 8 V 5Z")
        case .settings:
            return .wonder("M 9 8 C 9 7.448 8.552 7 8 7 C 7.448 7 7 7.448 7 8 C 7 8.552 7.448 9 8 9 C 8.552 9 9 8.552 9 8ZM 10 8 C 10 9.105 9.105 10 8 10 C 6.895 10 6 9.105 6 8 C 6 6.895 6.895 6 8 6 C 9.105 6 10 6.895 10 8ZM 12.5 6.35 C 12.5 5.998 12.316 5.673 12.015 5.492 L 8.515 3.392 C 8.198 3.202 7.802 3.202 7.485 3.392 L 3.985 5.492 C 3.684 5.673 3.5 5.998 3.5 6.35 V 9.65 C 3.5 10.002 3.684 10.327 3.985 10.508 L 7.485 12.608 C 7.802 12.798 8.198 12.798 8.515 12.608 L 12.015 10.508 C 12.316 10.327 12.5 10.002 12.5 9.65 V 6.35ZM 13.5 9.65 C 13.5 10.353 13.132 11.004 12.529 11.365 L 9.029 13.466 C 8.396 13.846 7.604 13.846 6.971 13.466 L 3.471 11.365 C 2.869 11.004 2.5 10.353 2.5 9.65 V 6.35 C 2.5 5.647 2.869 4.996 3.471 4.635 L 6.971 2.534 C 7.604 2.154 8.396 2.154 9.029 2.534 L 12.529 4.635 C 13.132 4.996 13.5 5.647 13.5 6.35 V 9.65Z")
        case .logOut:
            return .wonder("M 3 10.1 V 5.9 C 3 5.489 3 5.149 3.022 4.874 C 3.045 4.593 3.094 4.334 3.218 4.092 C 3.41 3.716 3.716 3.41 4.092 3.218 C 4.334 3.094 4.593 3.045 4.874 3.022 C 5.149 3 5.489 3 5.9 3 H 8.5 C 8.776 3 9 3.224 9 3.5 C 9 3.776 8.776 4 8.5 4 H 5.9 C 5.472 4 5.18 4 4.955 4.019 C 4.736 4.036 4.624 4.07 4.546 4.109 C 4.358 4.205 4.205 4.358 4.109 4.546 C 4.07 4.624 4.036 4.736 4.019 4.955 C 4 5.18 4 5.472 4 5.9 V 10.1 C 4 10.528 4 10.82 4.019 11.045 C 4.036 11.264 4.07 11.376 4.109 11.454 C 4.205 11.642 4.358 11.795 4.546 11.891 C 4.624 11.93 4.736 11.963 4.955 11.981 C 5.18 12 5.472 12 5.9 12 H 8.5 C 8.776 12 9 12.224 9 12.5 C 9 12.776 8.776 13 8.5 13 H 5.9 C 5.489 13 5.149 13 4.874 12.977 C 4.593 12.955 4.334 12.906 4.092 12.782 C 3.716 12.591 3.41 12.284 3.218 11.908 C 3.094 11.666 3.045 11.407 3.022 11.126 C 3 10.851 3 10.511 3 10.1ZM 10.146 5.646 C 10.342 5.451 10.658 5.451 10.854 5.646 L 12.854 7.646 C 13.049 7.842 13.049 8.158 12.854 8.354 L 10.854 10.354 C 10.658 10.549 10.342 10.549 10.146 10.354 C 9.951 10.158 9.951 9.842 10.146 9.646 L 11.293 8.5 H 7.5 C 7.224 8.5 7 8.276 7 8 C 7 7.724 7.224 7.5 7.5 7.5 H 11.293 L 10.146 6.354 C 9.951 6.158 9.951 5.842 10.146 5.646Z")
        case .contrast:
            return .wonder("M 13 8 C 13 5.239 10.761 3 8 3 V 13 C 10.761 13 13 10.761 13 8ZM 14 8 C 14 11.314 11.314 14 8 14 C 7.816 14 7.635 13.992 7.455 13.976 C 4.396 13.7 2 11.13 2 8 C 2 4.87 4.396 2.3 7.455 2.024 C 7.635 2.008 7.816 2 8 2 C 11.314 2 14 4.686 14 8Z")
        case .chevronRight:
            return .wonder("M 6.646 4.646 C 6.842 4.451 7.158 4.451 7.353 4.646 L 10.354 7.646 C 10.549 7.842 10.549 8.158 10.354 8.353 L 7.353 11.354 C 7.158 11.549 6.842 11.549 6.646 11.354 C 6.451 11.158 6.451 10.842 6.646 10.646 L 9.293 8 L 6.646 5.353 C 6.451 5.158 6.451 4.842 6.646 4.646Z")
        case .chevronLeft:
            return .wonder("M 9.354 4.646 C 9.158 4.451 8.842 4.451 8.647 4.646 L 5.647 7.646 C 5.451 7.842 5.451 8.158 5.647 8.353 L 8.647 11.354 C 8.842 11.549 9.158 11.549 9.354 11.354 C 9.549 11.158 9.549 10.842 9.354 10.646 L 6.707 8 L 9.354 5.353 C 9.549 5.158 9.549 4.842 9.354 4.646Z")
        case .chevronDown:
            return .wonder("M 10.646 6.646 C 10.842 6.451 11.158 6.451 11.354 6.646 C 11.549 6.842 11.549 7.158 11.354 7.353 L 8.353 10.354 C 8.158 10.549 7.842 10.549 7.646 10.354 L 4.646 7.353 C 4.451 7.158 4.451 6.842 4.646 6.646 C 4.842 6.451 5.158 6.451 5.353 6.646 L 8 9.293 L 10.646 6.646Z")
        case .chevronUp:
            return .wonder("M 10.646 9.354 C 10.842 9.549 11.158 9.549 11.354 9.354 C 11.549 9.158 11.549 8.842 11.354 8.647 L 8.353 5.647 C 8.158 5.451 7.842 5.451 7.646 5.647 L 4.646 8.647 C 4.451 8.842 4.451 9.158 4.646 9.354 C 4.842 9.549 5.158 9.549 5.353 9.354 L 8 6.707 L 10.646 9.354Z")
        case .check:
            return .wonder("M 12.079 3.23 C 12.228 2.998 12.537 2.93 12.77 3.079 C 13.002 3.228 13.07 3.537 12.921 3.77 L 7.221 12.67 C 7.135 12.803 6.991 12.888 6.833 12.898 C 6.675 12.909 6.521 12.844 6.418 12.723 L 3.118 8.823 C 2.94 8.612 2.966 8.297 3.177 8.118 C 3.388 7.94 3.704 7.966 3.882 8.177 L 6.743 11.56 L 12.079 3.23Z")
        case .close:
            return .wonder("M 10.829 4.465 C 11.024 4.269 11.341 4.269 11.536 4.465 C 11.731 4.66 11.731 4.976 11.536 5.172 L 8.707 8 L 11.536 10.829 C 11.731 11.024 11.731 11.341 11.536 11.536 C 11.341 11.731 11.024 11.731 10.829 11.536 L 8 8.707 L 5.172 11.536 C 4.977 11.731 4.66 11.731 4.465 11.536 C 4.27 11.341 4.27 11.024 4.465 10.829 L 7.293 8 L 4.465 5.172 C 4.27 4.976 4.27 4.66 4.465 4.465 C 4.66 4.269 4.977 4.269 5.172 4.465 L 8 7.293 L 10.829 4.465Z")
        case .square:
            return .wonder("M 12 5 C 12 4.448 11.552 4 11 4 H 5 C 4.448 4 4 4.448 4 5 V 11 C 4 11.552 4.448 12 5 12 H 11 C 11.552 12 12 11.552 12 11 V 5ZM 13 11 C 13 12.105 12.105 13 11 13 H 5 C 3.895 13 3 12.105 3 11 V 5 C 3 3.895 3.895 3 5 3 H 11 C 12.105 3 13 3.895 13 5 V 11Z")
        case .loader:
            return .wonder("M 7.5 4.5 V 2.5 C 7.5 2.224 7.724 2 8 2 C 8.276 2 8.5 2.224 8.5 2.5 V 4.5 C 8.5 4.776 8.276 5 8 5 C 7.724 5 7.5 4.776 7.5 4.5ZM 11.535 3.757 C 11.73 3.562 12.047 3.562 12.242 3.757 C 12.437 3.953 12.437 4.269 12.242 4.464 L 10.828 5.878 C 10.633 6.074 10.316 6.074 10.121 5.878 C 9.926 5.683 9.926 5.367 10.121 5.171 L 11.535 3.757ZM 13.5 7.5 C 13.776 7.5 14 7.724 14 8 C 14 8.276 13.776 8.5 13.5 8.5 H 11.5 C 11.224 8.5 11 8.276 11 8 C 11 7.724 11.224 7.5 11.5 7.5 H 13.5ZM 10.121 10.121 C 10.316 9.926 10.633 9.926 10.828 10.121 L 12.242 11.535 C 12.437 11.731 12.437 12.047 12.242 12.242 C 12.047 12.438 11.73 12.438 11.535 12.242 L 10.121 10.828 C 9.926 10.633 9.926 10.317 10.121 10.121ZM 7.5 13.5 V 11.5 C 7.5 11.224 7.724 11 8 11 C 8.276 11 8.5 11.224 8.5 11.5 V 13.5 C 8.5 13.776 8.276 14 8 14 C 7.724 14 7.5 13.776 7.5 13.5ZM 5.172 10.121 C 5.367 9.926 5.684 9.926 5.879 10.121 C 6.074 10.317 6.074 10.633 5.879 10.828 L 4.465 12.242 C 4.27 12.438 3.953 12.438 3.758 12.242 C 3.563 12.047 3.562 11.731 3.758 11.535 L 5.172 10.121ZM 4.5 7.5 C 4.776 7.5 5 7.724 5 8 C 5 8.276 4.776 8.5 4.5 8.5 H 2.5 C 2.224 8.5 2 8.276 2 8 C 2 7.724 2.224 7.5 2.5 7.5 H 4.5ZM 3.758 3.757 C 3.953 3.562 4.27 3.562 4.465 3.757 L 5.879 5.171 C 6.074 5.367 6.074 5.683 5.879 5.878 C 5.684 6.074 5.367 6.074 5.172 5.878 L 3.758 4.464 C 3.563 4.269 3.563 3.953 3.758 3.757Z")
        case .play:
            return .wonder("M 13 9.733 C 14.333 8.963 14.333 7.037 13 6.268 L 7 2.804 C 5.667 2.034 4 2.997 4 4.536 V 11.464 C 4 13.004 5.667 13.966 7 13.196 L 13 9.733ZM 12.5 7.134 C 13.167 7.519 13.167 8.481 12.5 8.866 L 6.5 12.33 C 5.833 12.715 5 12.234 5 11.464 V 4.536 C 5 3.766 5.833 3.285 6.5 3.67 L 12.5 7.134Z")
        case .pause:
            return .wonder("M 6.5 4.75 C 6.5 4.336 6.164 4 5.75 4 C 5.336 4 5 4.336 5 4.75 V 11.25 C 5 11.664 5.336 12 5.75 12 C 6.164 12 6.5 11.664 6.5 11.25 V 4.75ZM 7.5 11.25 C 7.5 12.216 6.716 13 5.75 13 C 4.784 13 4 12.216 4 11.25 V 4.75 C 4 3.784 4.784 3 5.75 3 C 6.716 3 7.5 3.784 7.5 4.75 V 11.25ZM 11 4.75 C 11 4.336 10.664 4 10.25 4 C 9.836 4 9.5 4.336 9.5 4.75 V 11.25 C 9.5 11.664 9.836 12 10.25 12 C 10.664 12 11 11.664 11 11.25 V 4.75ZM 12 11.25 C 12 12.216 11.216 13 10.25 13 C 9.284 13 8.5 12.216 8.5 11.25 V 4.75 C 8.5 3.784 9.284 3 10.25 3 C 11.216 3 12 3.784 12 4.75 V 11.25Z")
        case .archive:
            return .wonder("M 11 7 H 5 V 11.5 C 5 11.776 5.224 12 5.5 12 H 10.5 C 10.776 12 11 11.776 11 11.5 V 7ZM 9 8 C 9.276 8 9.5 8.224 9.5 8.5 C 9.5 8.776 9.276 9 9 9 H 7 C 6.724 9 6.5 8.776 6.5 8.5 C 6.5 8.224 6.724 8 7 8 H 9ZM 4 6 H 12 V 4 H 4 V 6ZM 12 11.5 C 12 12.328 11.328 13 10.5 13 H 5.5 C 4.672 13 4 12.328 4 11.5 V 7 H 3.5 C 3.224 7 3 6.776 3 6.5 V 3.5 C 3 3.224 3.224 3 3.5 3 H 12.5 C 12.776 3 13 3.224 13 3.5 V 6.5 C 13 6.776 12.776 7 12.5 7 H 12 V 11.5Z")
        case .delete:
            return .wonder("M 12 6 C 12 5.448 11.552 5 11 5 H 6.189 C 5.898 5 5.621 5.128 5.431 5.35 L 3.438 7.675 C 3.277 7.862 3.277 8.138 3.438 8.325 L 5.431 10.65 C 5.621 10.872 5.898 11 6.189 11 H 11 C 11.552 11 12 10.552 12 10 V 6ZM 13 10 C 13 11.105 12.105 12 11 12 H 6.189 C 5.606 12 5.052 11.745 4.672 11.302 L 2.678 8.977 C 2.196 8.415 2.196 7.585 2.678 7.023 L 4.672 4.698 C 5.052 4.255 5.606 4 6.189 4 H 11 C 12.105 4 13 4.895 13 6 V 10ZM 8.646 6.646 C 8.842 6.451 9.158 6.451 9.354 6.646 C 9.549 6.842 9.549 7.158 9.354 7.353 L 8.707 8 L 9.354 8.646 C 9.549 8.842 9.549 9.158 9.354 9.353 C 9.158 9.549 8.842 9.549 8.646 9.353 L 8 8.707 L 7.354 9.353 C 7.158 9.549 6.842 9.549 6.646 9.353 C 6.451 9.158 6.451 8.842 6.646 8.646 L 7.293 8 L 6.646 7.353 C 6.451 7.158 6.451 6.842 6.646 6.646 C 6.842 6.451 7.158 6.451 7.354 6.646 L 8 7.293 L 8.646 6.646Z")
        case .unlink:
            return .wonder("M 11.414 4.586 C 10.633 3.805 9.367 3.805 8.586 4.586 L 8.318 4.854 C 8.123 5.049 7.806 5.049 7.611 4.854 C 7.416 4.658 7.416 4.342 7.611 4.146 L 7.879 3.879 C 9.05 2.707 10.95 2.707 12.121 3.879 C 13.293 5.05 13.293 6.95 12.121 8.121 L 11.889 8.354 C 11.693 8.549 11.377 8.549 11.182 8.354 C 10.986 8.159 10.987 7.842 11.182 7.647 L 11.414 7.414 C 12.195 6.633 12.195 5.367 11.414 4.586ZM 3.879 12.121 C 2.707 10.95 2.707 9.05 3.879 7.879 L 4.147 7.611 C 4.342 7.416 4.659 7.416 4.854 7.611 C 5.049 7.806 5.049 8.123 4.854 8.318 L 4.586 8.586 C 3.805 9.367 3.805 10.633 4.586 11.414 C 5.367 12.195 6.633 12.195 7.414 11.414 L 7.682 11.146 C 7.877 10.951 8.194 10.951 8.389 11.146 C 8.584 11.341 8.584 11.658 8.389 11.853 L 8.121 12.121 C 6.95 13.293 5.05 13.293 3.879 12.121ZM 3.146 3.146 C 3.342 2.951 3.658 2.951 3.854 3.146 L 12.854 12.146 C 13.049 12.342 13.049 12.658 12.854 12.854 C 12.658 13.049 12.342 13.049 12.146 12.854 L 3.146 3.853 C 2.951 3.658 2.951 3.342 3.146 3.146Z")
        case .minusCircle:
            return .wonder("M 13 8 C 13 5.239 10.761 3 8 3 C 5.239 3 3 5.239 3 8 C 3 10.761 5.239 13 8 13 C 10.761 13 13 10.761 13 8ZM 14 8 C 14 11.314 11.314 14 8 14 C 4.686 14 2 11.314 2 8 C 2 4.686 4.686 2 8 2 C 11.314 2 14 4.686 14 8ZM 10.5 7.5 C 10.776 7.5 11 7.724 11 8 C 11 8.276 10.776 8.5 10.5 8.5 H 5.5 C 5.224 8.5 5 8.276 5 8 C 5 7.724 5.224 7.5 5.5 7.5 H 10.5Z")
        case .eye:
            return .wonder("M 9 8 C 9 7.448 8.553 7 8 7 C 7.448 7 7 7.448 7 8 C 7 8.552 7.448 9 8 9 C 8.553 9 9 8.552 9 8ZM 10 8 C 10 9.105 9.105 10 8 10 C 6.896 10 6 9.105 6 8 C 6 6.895 6.896 6 8 6 C 9.105 6 10 6.895 10 8ZM 8 4 C 10.768 4 13.411 5.582 13.986 7.879 C 14.005 7.958 14.005 8.042 13.986 8.121 C 13.411 10.418 10.768 12 8 12 C 5.233 12 2.589 10.418 2.015 8.121 C 1.995 8.042 1.995 7.958 2.015 7.879 C 2.589 5.582 5.233 4 8 4ZM 8 5 C 5.577 5 3.513 6.352 3.02 8 C 3.513 9.648 5.577 11 8 11 C 10.424 11 12.486 9.648 12.98 8 C 12.486 6.352 10.424 5 8 5Z")
        case .externalLink:
            return .wonder("M 3 10.1 V 5.9 C 3 5.489 3 5.149 3.022 4.874 C 3.045 4.593 3.094 4.334 3.218 4.092 C 3.41 3.716 3.716 3.41 4.092 3.218 C 4.334 3.094 4.593 3.045 4.874 3.022 C 5.149 3 5.489 3 5.9 3 H 7.5 C 7.776 3 8 3.224 8 3.5 C 8 3.776 7.776 4 7.5 4 H 5.9 C 5.472 4 5.18 4 4.955 4.019 C 4.736 4.036 4.624 4.07 4.546 4.109 C 4.358 4.205 4.205 4.358 4.109 4.546 C 4.07 4.624 4.036 4.736 4.019 4.955 C 4 5.18 4 5.472 4 5.9 V 10.1 C 4 10.528 4 10.82 4.019 11.045 C 4.036 11.264 4.07 11.376 4.109 11.454 C 4.205 11.642 4.358 11.795 4.546 11.891 C 4.624 11.93 4.736 11.963 4.955 11.981 C 5.18 12 5.472 12 5.9 12 H 10.1 C 10.528 12 10.82 12 11.045 11.981 C 11.264 11.963 11.376 11.93 11.454 11.891 C 11.642 11.795 11.795 11.642 11.891 11.454 C 11.93 11.376 11.963 11.264 11.981 11.045 C 12 10.82 12 10.528 12 10.1 V 8.5 C 12 8.224 12.224 8 12.5 8 C 12.776 8 13 8.224 13 8.5 V 10.1 C 13 10.511 13 10.851 12.977 11.126 C 12.955 11.407 12.906 11.666 12.782 11.908 C 12.591 12.284 12.284 12.591 11.908 12.782 C 11.666 12.906 11.407 12.955 11.126 12.977 C 10.851 13 10.511 13 10.1 13 H 5.9 C 5.489 13 5.149 13 4.874 12.977 C 4.593 12.955 4.334 12.906 4.092 12.782 C 3.716 12.591 3.41 12.284 3.218 11.908 C 3.094 11.666 3.045 11.407 3.022 11.126 C 3 10.851 3 10.511 3 10.1ZM 13 6.5 C 13 6.776 12.776 7 12.5 7 C 12.224 7 12 6.776 12 6.5 V 4.707 L 7.854 8.854 C 7.658 9.049 7.342 9.049 7.146 8.854 C 6.951 8.658 6.951 8.342 7.146 8.146 L 11.293 4 H 9.5 C 9.224 4 9 3.776 9 3.5 C 9 3.224 9.224 3 9.5 3 H 12.5 C 12.776 3 13 3.224 13 3.5 V 6.5Z")
        case .copy:
            return .wonder("M 12 8.9 C 12 8.472 12 8.18 11.981 7.955 C 11.963 7.736 11.93 7.624 11.891 7.546 C 11.795 7.358 11.642 7.205 11.454 7.109 C 11.376 7.07 11.264 7.036 11.045 7.019 C 10.82 7 10.528 7 10.1 7 H 8.9 C 8.472 7 8.18 7 7.955 7.019 C 7.736 7.036 7.624 7.07 7.546 7.109 C 7.358 7.205 7.205 7.358 7.109 7.546 C 7.07 7.624 7.036 7.736 7.019 7.955 C 7 8.18 7 8.472 7 8.9 V 10.1 C 7 10.528 7 10.82 7.019 11.045 C 7.036 11.264 7.07 11.376 7.109 11.454 C 7.205 11.642 7.358 11.795 7.546 11.891 C 7.624 11.93 7.736 11.963 7.955 11.981 C 8.18 12 8.472 12 8.9 12 H 10.1 C 10.528 12 10.82 12 11.045 11.981 C 11.264 11.963 11.376 11.93 11.454 11.891 C 11.642 11.795 11.795 11.642 11.891 11.454 C 11.93 11.376 11.963 11.264 11.981 11.045 C 12 10.82 12 10.528 12 10.1 V 8.9ZM 9 5.9 C 9 5.472 9 5.18 8.981 4.955 C 8.964 4.736 8.93 4.624 8.891 4.546 C 8.795 4.358 8.642 4.205 8.454 4.109 C 8.376 4.07 8.264 4.036 8.045 4.019 C 7.82 4 7.528 4 7.1 4 H 5.9 C 5.472 4 5.18 4 4.955 4.019 C 4.736 4.036 4.624 4.07 4.546 4.109 C 4.358 4.205 4.205 4.358 4.109 4.546 C 4.07 4.624 4.036 4.736 4.019 4.955 C 4 5.18 4 5.472 4 5.9 V 7.1 C 4 7.528 4 7.82 4.019 8.045 C 4.036 8.264 4.07 8.376 4.109 8.454 C 4.205 8.642 4.358 8.795 4.546 8.891 C 4.624 8.93 4.736 8.964 4.955 8.981 C 5.18 9 5.472 9 5.9 9 H 6 V 8.9 C 6 8.489 6 8.149 6.022 7.874 C 6.045 7.593 6.094 7.334 6.218 7.092 C 6.41 6.716 6.716 6.41 7.092 6.218 C 7.334 6.094 7.593 6.045 7.874 6.022 C 8.149 6 8.489 6 8.9 6 H 9 V 5.9ZM 10 6 H 10.1 C 10.511 6 10.851 6 11.126 6.022 C 11.407 6.045 11.666 6.094 11.908 6.218 C 12.284 6.41 12.591 6.716 12.782 7.092 C 12.906 7.334 12.955 7.593 12.977 7.874 C 13 8.149 13 8.489 13 8.9 V 10.1 C 13 10.511 13 10.851 12.977 11.126 C 12.955 11.407 12.906 11.666 12.782 11.908 C 12.591 12.284 12.284 12.591 11.908 12.782 C 11.666 12.906 11.407 12.955 11.126 12.977 C 10.851 13 10.511 13 10.1 13 H 8.9 C 8.489 13 8.149 13 7.874 12.977 C 7.593 12.955 7.334 12.906 7.092 12.782 C 6.716 12.591 6.41 12.284 6.218 11.908 C 6.094 11.666 6.045 11.407 6.022 11.126 C 6 10.851 6 10.511 6 10.1 V 10 H 5.9 C 5.489 10 5.149 10 4.874 9.978 C 4.593 9.955 4.334 9.906 4.092 9.782 C 3.716 9.59 3.41 9.284 3.218 8.908 C 3.094 8.666 3.045 8.407 3.022 8.126 C 3 7.851 3 7.511 3 7.1 V 5.9 C 3 5.489 3 5.149 3.022 4.874 C 3.045 4.593 3.094 4.334 3.218 4.092 C 3.41 3.716 3.716 3.41 4.092 3.218 C 4.334 3.094 4.593 3.045 4.874 3.022 C 5.149 3 5.489 3 5.9 3 H 7.1 C 7.511 3 7.851 3 8.126 3.022 C 8.407 3.045 8.666 3.094 8.908 3.218 C 9.284 3.41 9.59 3.716 9.782 4.092 C 9.906 4.334 9.955 4.593 9.978 4.874 C 10 5.149 10 5.489 10 5.9 V 6Z")
        case .terminal:
            return .wonder("M 3.146 3.146 C 3.342 2.951 3.658 2.951 3.853 3.146 L 8.353 7.646 C 8.549 7.842 8.549 8.158 8.353 8.353 L 3.853 12.854 C 3.658 13.049 3.342 13.049 3.146 12.854 C 2.951 12.658 2.951 12.342 3.146 12.146 L 7.293 8 L 3.146 3.853 C 2.951 3.658 2.951 3.342 3.146 3.146ZM 12.5 12 C 12.776 12 13 12.224 13 12.5 C 13 12.776 12.776 13 12.5 13 H 7.5 C 7.224 13 7 12.776 7 12.5 C 7 12.224 7.224 12 7.5 12 H 12.5Z")
        case .command:
            return .wonder("M 6 10 H 5 C 4.448 10 4 10.448 4 11 C 4 11.552 4.448 12 5 12 C 5.552 12 6 11.552 6 11 V 10ZM 12 11 C 12 10.448 11.552 10 11 10 H 10 V 11 C 10 11.552 10.448 12 11 12 C 11.552 12 12 11.552 12 11ZM 7 9 H 9 V 7 H 7 V 9ZM 6 5 C 6 4.448 5.552 4 5 4 C 4.448 4 4 4.448 4 5 C 4 5.552 4.448 6 5 6 H 6 V 5ZM 12 5 C 12 4.448 11.552 4 11 4 C 10.448 4 10 4.448 10 5 V 6 H 11 L 11.102 5.995 C 11.607 5.944 12 5.518 12 5ZM 13 5 C 13 6.105 12.105 7 11 7 H 10 V 9 H 11 C 12.105 9 13 9.895 13 11 C 13 12.105 12.105 13 11 13 C 9.895 13 9 12.105 9 11 V 10 H 7 V 11 C 7 12.105 6.105 13 5 13 C 3.895 13 3 12.105 3 11 C 3 9.895 3.895 9 5 9 H 6 V 7 H 5 C 3.895 7 3 6.105 3 5 C 3 3.895 3.895 3 5 3 C 6.105 3 7 3.895 7 5 V 6 H 9 V 5 C 9 3.895 9.895 3 11 3 C 12.105 3 13 3.895 13 5Z")
        case .grid:
            return .wonder("M 6.5 5.1 C 6.5 4.812 6.5 4.626 6.488 4.484 C 6.477 4.349 6.458 4.298 6.445 4.273 C 6.397 4.179 6.321 4.103 6.227 4.055 C 6.202 4.042 6.151 4.023 6.016 4.012 C 5.874 4 5.688 4 5.4 4 H 5.1 C 4.812 4 4.626 4 4.484 4.012 C 4.349 4.023 4.298 4.042 4.273 4.055 C 4.179 4.103 4.103 4.179 4.055 4.273 C 4.042 4.298 4.023 4.349 4.012 4.484 C 4 4.626 4 4.812 4 5.1 V 5.4 C 4 5.688 4 5.874 4.012 6.016 C 4.023 6.151 4.042 6.202 4.055 6.227 C 4.103 6.321 4.179 6.397 4.273 6.445 C 4.298 6.458 4.349 6.477 4.484 6.488 C 4.626 6.5 4.812 6.5 5.1 6.5 H 5.4 C 5.688 6.5 5.874 6.5 6.016 6.488 C 6.151 6.477 6.202 6.458 6.227 6.445 C 6.321 6.397 6.397 6.321 6.445 6.227 C 6.458 6.202 6.477 6.151 6.488 6.016 C 6.5 5.874 6.5 5.688 6.5 5.4 V 5.1ZM 7.5 5.4 C 7.5 5.672 7.5 5.906 7.484 6.098 C 7.468 6.295 7.433 6.492 7.337 6.681 C 7.193 6.963 6.963 7.193 6.681 7.337 C 6.492 7.433 6.295 7.468 6.098 7.484 C 5.906 7.5 5.672 7.5 5.4 7.5 H 5.1 C 4.828 7.5 4.594 7.5 4.402 7.484 C 4.205 7.468 4.008 7.433 3.819 7.337 C 3.537 7.193 3.307 6.963 3.163 6.681 C 3.067 6.492 3.032 6.295 3.016 6.098 C 3 5.906 3 5.672 3 5.4 V 5.1 C 3 4.828 3 4.594 3.016 4.402 C 3.032 4.205 3.067 4.008 3.163 3.819 C 3.307 3.537 3.537 3.307 3.819 3.163 C 4.008 3.067 4.205 3.032 4.402 3.016 C 4.594 3 4.828 3 5.1 3 H 5.4 C 5.672 3 5.906 3 6.098 3.016 C 6.295 3.032 6.492 3.067 6.681 3.163 C 6.963 3.307 7.193 3.537 7.337 3.819 C 7.433 4.008 7.468 4.205 7.484 4.402 C 7.5 4.594 7.5 4.828 7.5 5.1 V 5.4ZM 6.5 10.6 C 6.5 10.312 6.5 10.126 6.488 9.984 C 6.477 9.849 6.458 9.798 6.445 9.773 C 6.397 9.679 6.321 9.603 6.227 9.555 C 6.202 9.542 6.151 9.523 6.016 9.512 C 5.874 9.5 5.688 9.5 5.4 9.5 H 5.1 C 4.812 9.5 4.626 9.5 4.484 9.512 C 4.349 9.523 4.298 9.542 4.273 9.555 C 4.179 9.603 4.103 9.679 4.055 9.773 C 4.042 9.798 4.023 9.849 4.012 9.984 C 4 10.126 4 10.312 4 10.6 V 10.9 C 4 11.188 4 11.374 4.012 11.516 C 4.023 11.651 4.042 11.702 4.055 11.727 C 4.103 11.821 4.179 11.897 4.273 11.945 C 4.298 11.958 4.349 11.977 4.484 11.988 C 4.626 12 4.812 12 5.1 12 H 5.4 C 5.688 12 5.874 12 6.016 11.988 C 6.151 11.977 6.202 11.958 6.227 11.945 C 6.321 11.897 6.397 11.821 6.445 11.727 C 6.458 11.702 6.477 11.651 6.488 11.516 C 6.5 11.374 6.5 11.188 6.5 10.9 V 10.6ZM 7.5 10.9 C 7.5 11.172 7.5 11.406 7.484 11.598 C 7.468 11.795 7.433 11.992 7.337 12.181 C 7.193 12.463 6.963 12.693 6.681 12.837 C 6.492 12.933 6.295 12.968 6.098 12.984 C 5.906 13 5.672 13 5.4 13 H 5.1 C 4.828 13 4.594 13 4.402 12.984 C 4.205 12.968 4.008 12.933 3.819 12.837 C 3.537 12.693 3.307 12.463 3.163 12.181 C 3.067 11.992 3.032 11.795 3.016 11.598 C 3 11.406 3 11.172 3 10.9 V 10.6 C 3 10.328 3 10.094 3.016 9.902 C 3.032 9.705 3.067 9.508 3.163 9.319 C 3.307 9.037 3.537 8.807 3.819 8.663 C 4.008 8.567 4.205 8.532 4.402 8.516 C 4.594 8.5 4.828 8.5 5.1 8.5 H 5.4 C 5.672 8.5 5.906 8.5 6.098 8.516 C 6.295 8.532 6.492 8.567 6.681 8.663 C 6.963 8.807 7.193 9.037 7.337 9.319 C 7.433 9.508 7.468 9.705 7.484 9.902 C 7.5 10.094 7.5 10.328 7.5 10.6 V 10.9ZM 12 5.1 C 12 4.812 12 4.626 11.988 4.484 C 11.977 4.349 11.958 4.298 11.945 4.273 C 11.897 4.179 11.821 4.103 11.727 4.055 C 11.702 4.042 11.651 4.023 11.516 4.012 C 11.374 4 11.188 4 10.9 4 H 10.6 C 10.312 4 10.126 4 9.984 4.012 C 9.849 4.023 9.798 4.042 9.773 4.055 C 9.679 4.103 9.603 4.179 9.555 4.273 C 9.542 4.298 9.523 4.349 9.512 4.484 C 9.5 4.626 9.5 4.812 9.5 5.1 V 5.4 C 9.5 5.688 9.5 5.874 9.512 6.016 C 9.523 6.151 9.542 6.202 9.555 6.227 C 9.603 6.321 9.679 6.397 9.773 6.445 C 9.798 6.458 9.849 6.477 9.984 6.488 C 10.126 6.5 10.312 6.5 10.6 6.5 H 10.9 C 11.188 6.5 11.374 6.5 11.516 6.488 C 11.651 6.477 11.702 6.458 11.727 6.445 C 11.821 6.397 11.897 6.321 11.945 6.227 C 11.958 6.202 11.977 6.151 11.988 6.016 C 12 5.874 12 5.688 12 5.4 V 5.1ZM 13 5.4 C 13 5.672 13 5.906 12.984 6.098 C 12.968 6.295 12.933 6.492 12.837 6.681 C 12.693 6.963 12.463 7.193 12.181 7.337 C 11.992 7.433 11.795 7.468 11.598 7.484 C 11.406 7.5 11.172 7.5 10.9 7.5 H 10.6 C 10.328 7.5 10.094 7.5 9.902 7.484 C 9.705 7.468 9.508 7.433 9.319 7.337 C 9.037 7.193 8.807 6.963 8.663 6.681 C 8.567 6.492 8.532 6.295 8.516 6.098 C 8.5 5.906 8.5 5.672 8.5 5.4 V 5.1 C 8.5 4.828 8.5 4.594 8.516 4.402 C 8.532 4.205 8.567 4.008 8.663 3.819 C 8.807 3.537 9.037 3.307 9.319 3.163 C 9.508 3.067 9.705 3.032 9.902 3.016 C 10.094 3 10.328 3 10.6 3 H 10.9 C 11.172 3 11.406 3 11.598 3.016 C 11.795 3.032 11.992 3.067 12.181 3.163 C 12.463 3.307 12.693 3.537 12.837 3.819 C 12.933 4.008 12.968 4.205 12.984 4.402 C 13 4.594 13 4.828 13 5.1 V 5.4ZM 12 10.6 C 12 10.312 12 10.126 11.988 9.984 C 11.977 9.849 11.958 9.798 11.945 9.773 C 11.897 9.679 11.821 9.603 11.727 9.555 C 11.702 9.542 11.651 9.523 11.516 9.512 C 11.374 9.5 11.188 9.5 10.9 9.5 H 10.6 C 10.312 9.5 10.126 9.5 9.984 9.512 C 9.849 9.523 9.798 9.542 9.773 9.555 C 9.679 9.603 9.603 9.679 9.555 9.773 C 9.542 9.798 9.523 9.849 9.512 9.984 C 9.5 10.126 9.5 10.312 9.5 10.6 V 10.9 C 9.5 11.188 9.5 11.374 9.512 11.516 C 9.523 11.651 9.542 11.702 9.555 11.727 C 9.603 11.821 9.679 11.897 9.773 11.945 C 9.798 11.958 9.849 11.977 9.984 11.988 C 10.126 12 10.312 12 10.6 12 H 10.9 C 11.188 12 11.374 12 11.516 11.988 C 11.651 11.977 11.702 11.958 11.727 11.945 C 11.821 11.897 11.897 11.821 11.945 11.727 C 11.958 11.702 11.977 11.651 11.988 11.516 C 12 11.374 12 11.188 12 10.9 V 10.6ZM 13 10.9 C 13 11.172 13 11.406 12.984 11.598 C 12.968 11.795 12.933 11.992 12.837 12.181 C 12.693 12.463 12.463 12.693 12.181 12.837 C 11.992 12.933 11.795 12.968 11.598 12.984 C 11.406 13 11.172 13 10.9 13 H 10.6 C 10.328 13 10.094 13 9.902 12.984 C 9.705 12.968 9.508 12.933 9.319 12.837 C 9.037 12.693 8.807 12.463 8.663 12.181 C 8.567 11.992 8.532 11.795 8.516 11.598 C 8.5 11.406 8.5 11.172 8.5 10.9 V 10.6 C 8.5 10.328 8.5 10.094 8.516 9.902 C 8.532 9.705 8.567 9.508 8.663 9.319 C 8.807 9.037 9.037 8.807 9.319 8.663 C 9.508 8.567 9.705 8.532 9.902 8.516 C 10.094 8.5 10.328 8.5 10.6 8.5 H 10.9 C 11.172 8.5 11.406 8.5 11.598 8.516 C 11.795 8.532 11.992 8.567 12.181 8.663 C 12.463 8.807 12.693 9.037 12.837 9.319 C 12.933 9.508 12.968 9.705 12.984 9.902 C 13 10.094 13 10.328 13 10.6 V 10.9Z")
        case .arrowRight:
            return .wonder("M 9.146 4.646 C 9.342 4.451 9.658 4.451 9.854 4.646 L 12.854 7.646 C 13.049 7.842 13.049 8.158 12.854 8.354 L 9.854 11.354 C 9.658 11.549 9.342 11.549 9.146 11.354 C 8.951 11.158 8.951 10.842 9.146 10.646 L 11.293 8.5 H 3.5 C 3.224 8.5 3 8.276 3 8 C 3 7.724 3.224 7.5 3.5 7.5 H 11.293 L 9.146 5.354 C 8.951 5.158 8.951 4.842 9.146 4.646Z")
        case .infoCircle:
            return .wonder("M 13 8 C 13 5.239 10.761 3 8 3 C 5.239 3 3 5.239 3 8 C 3 10.761 5.239 13 8 13 C 10.761 13 13 10.761 13 8ZM 14 8 C 14 11.314 11.314 14 8 14 C 4.686 14 2 11.314 2 8 C 2 4.686 4.686 2 8 2 C 11.314 2 14 4.686 14 8ZM 7.5 10.5 V 8 C 7.5 7.724 7.724 7.5 8 7.5 C 8.276 7.5 8.5 7.724 8.5 8 V 10.5 C 8.5 10.776 8.276 11 8 11 C 7.724 11 7.5 10.776 7.5 10.5ZM 8.75 5.75 C 8.75 6.164 8.414 6.5 8 6.5 C 7.586 6.5 7.25 6.164 7.25 5.75 C 7.25 5.336 7.586 5 8 5 C 8.414 5 8.75 5.336 8.75 5.75Z")
        case .warning:
            return .wonder("M 7.5 8 V 5.5 C 7.5 5.224 7.724 5 8 5 C 8.276 5 8.5 5.224 8.5 5.5 V 8 C 8.5 8.276 8.276 8.5 8 8.5 C 7.724 8.5 7.5 8.276 7.5 8ZM 8.75 10.25 C 8.75 10.664 8.414 11 8 11 C 7.585 11 7.25 10.664 7.25 10.25 C 7.25 9.836 7.585 9.5 8 9.5 C 8.414 9.5 8.75 9.836 8.75 10.25ZM 7.186 2.423 C 7.704 2.192 8.296 2.192 8.813 2.423 C 9.162 2.578 9.423 2.867 9.664 3.208 C 9.906 3.551 10.176 4.018 10.512 4.6 L 12.85 8.65 C 13.185 9.232 13.456 9.698 13.632 10.08 C 13.807 10.459 13.925 10.83 13.886 11.209 C 13.826 11.773 13.531 12.285 13.072 12.618 C 12.764 12.842 12.383 12.924 11.968 12.962 C 11.549 13 11.01 13 10.338 13 H 5.662 C 4.99 13 4.451 13 4.032 12.962 C 3.616 12.924 3.236 12.842 2.928 12.618 C 2.469 12.285 2.173 11.773 2.114 11.209 C 2.074 10.83 2.193 10.459 2.368 10.08 C 2.544 9.698 2.814 9.232 3.15 8.65 L 5.488 4.6 C 5.824 4.018 6.093 3.551 6.336 3.208 C 6.577 2.867 6.838 2.578 7.186 2.423ZM 8.406 3.337 C 8.147 3.222 7.852 3.222 7.594 3.337 C 7.497 3.38 7.365 3.486 7.153 3.785 C 6.943 4.082 6.7 4.501 6.354 5.1 L 4.017 9.15 C 3.671 9.75 3.429 10.169 3.276 10.499 C 3.123 10.832 3.097 10.999 3.108 11.104 C 3.138 11.386 3.286 11.642 3.515 11.809 C 3.6 11.871 3.759 11.932 4.123 11.966 C 4.485 11.999 4.97 12 5.662 12 H 10.338 C 11.03 12 11.515 11.999 11.877 11.966 C 12.241 11.932 12.4 11.871 12.485 11.809 C 12.714 11.642 12.862 11.386 12.892 11.104 C 12.903 10.999 12.877 10.832 12.723 10.499 C 12.571 10.169 12.329 9.75 11.983 9.15 L 9.645 5.1 C 9.3 4.501 9.056 4.082 8.847 3.785 C 8.635 3.486 8.503 3.38 8.406 3.337Z")
        case .retry:
            return .wonder("M 3.5 14.275 V 11.775 C 3.5 11.499 3.724 11.275 4 11.275 H 6.5 C 6.776 11.275 7 11.499 7 11.775 C 7 12.051 6.776 12.275 6.5 12.275 H 5.407 C 6.163 12.735 7.05 13.001 8 13.001 C 10.761 13.001 13 10.762 13 8 C 13 7.527 12.934 7.069 12.812 6.636 C 12.736 6.371 12.892 6.094 13.157 6.019 C 13.423 5.944 13.699 6.098 13.774 6.364 C 13.922 6.884 14 7.434 14 8 C 14 11.314 11.314 14.001 8 14.001 C 6.693 14.001 5.485 13.581 4.5 12.872 V 14.275 C 4.5 14.551 4.276 14.775 4 14.775 C 3.724 14.775 3.5 14.551 3.5 14.275ZM 2 8 C 2 4.687 4.686 2 8 2 C 9.306 2 10.515 2.419 11.5 3.127 V 1.725 C 11.5 1.449 11.724 1.225 12 1.225 C 12.276 1.225 12.5 1.449 12.5 1.725 V 4.225 C 12.5 4.358 12.447 4.485 12.354 4.579 C 12.26 4.672 12.133 4.725 12 4.725 H 9.5 C 9.224 4.725 9 4.501 9 4.225 C 9 3.949 9.224 3.725 9.5 3.725 H 10.592 C 9.836 3.266 8.949 3 8 3 C 5.239 3 3 5.239 3 8 C 3 8.474 3.066 8.931 3.188 9.364 C 3.264 9.629 3.108 9.906 2.843 9.981 C 2.577 10.056 2.301 9.902 2.226 9.636 C 2.078 9.116 2 8.567 2 8Z")
        }
    }

    /// Wonder's 20 point drawing, for the glyphs the canvas draws above 16 with it: the menu's
    /// foot rows and Needs you tiles, a folder's header and setup's folder tile, and Add folder.
    var large: GlyphDrawing? {
        switch self {
        case .key:
            return .wonder20("M 12.875 7.75 C 12.875 7.405 12.595 7.125 12.25 7.125 C 11.905 7.125 11.625 7.405 11.625 7.75 C 11.625 8.095 11.905 8.375 12.25 8.375 C 12.595 8.375 12.875 8.095 12.875 7.75ZM 13.875 7.75 C 13.875 8.647 13.148 9.375 12.25 9.375 C 11.352 9.375 10.625 8.647 10.625 7.75 C 10.625 6.853 11.352 6.125 12.25 6.125 C 13.148 6.125 13.875 6.853 13.875 7.75ZM 15.875 7.75 C 15.875 5.748 14.252 4.125 12.25 4.125 C 10.248 4.125 8.625 5.748 8.625 7.75 C 8.625 8.238 8.721 8.703 8.896 9.127 C 8.972 9.314 8.929 9.528 8.786 9.671 L 4.198 14.259 C 4.151 14.306 4.125 14.369 4.125 14.435 V 15.875 H 5.564 C 5.631 15.875 5.694 15.849 5.741 15.802 L 6.875 14.667 V 13.75 C 6.875 13.267 7.267 12.875 7.75 12.875 H 8.668 L 10.329 11.214 L 10.386 11.165 C 10.525 11.062 10.71 11.037 10.873 11.104 C 11.297 11.279 11.762 11.375 12.25 11.375 C 14.252 11.375 15.875 9.752 15.875 7.75ZM 16.875 7.75 C 16.875 10.304 14.804 12.375 12.25 12.375 C 11.748 12.375 11.265 12.293 10.812 12.145 L 9.338 13.619 C 9.174 13.783 8.952 13.875 8.72 13.875 H 7.875 V 14.72 C 7.875 14.951 7.783 15.174 7.619 15.338 L 6.448 16.509 C 6.214 16.743 5.896 16.875 5.564 16.875 H 4 C 3.517 16.875 3.125 16.483 3.125 16 V 14.435 C 3.125 14.104 3.257 13.786 3.491 13.552 L 7.854 9.188 C 7.705 8.735 7.625 8.252 7.625 7.75 C 7.625 5.196 9.696 3.125 12.25 3.125 C 14.804 3.125 16.875 5.196 16.875 7.75Z")
        case .pencil:
            return .wonder20("M 11.896 4.897 C 12.782 4.011 14.218 4.011 15.104 4.897 C 15.989 5.782 15.989 7.218 15.104 8.104 L 7.354 15.854 C 7.26 15.947 7.133 16 7 16 H 4.5 C 4.224 16 4 15.776 4 15.5 V 13 C 4 12.867 4.053 12.74 4.146 12.646 L 11.896 4.897ZM 5 13.207 V 15 H 6.793 L 12.793 9 L 11 7.207 L 5 13.207ZM 14.396 5.604 C 13.901 5.108 13.099 5.108 12.604 5.604 L 11.707 6.5 L 13.5 8.293 L 14.396 7.397 C 14.892 6.901 14.892 6.099 14.396 5.604Z")
        case .file:
            return .wonder20("M 15 13.5 C 15 14.881 13.881 16 12.5 16 H 7.5 C 6.119 16 5 14.881 5 13.5 V 6.5 C 5 5.119 6.119 4 7.5 4 H 10.5 C 10.633 4 10.76 4.053 10.854 4.146 L 14.854 8.146 C 14.947 8.24 15 8.367 15 8.5 V 13.5ZM 6 13.5 C 6 14.328 6.672 15 7.5 15 H 12.5 C 13.328 15 14 14.328 14 13.5 V 9 H 12.5 C 11.119 9 10 7.881 10 6.5 V 5 H 7.5 C 6.672 5 6 5.672 6 6.5 V 13.5ZM 11 6.5 C 11 7.328 11.672 8 12.5 8 H 13.293 L 11 5.707 V 6.5Z")
        case .link:
            return .wonder20("M 14.122 5.879 C 12.95 4.707 11.05 4.707 9.879 5.879 L 8.854 6.904 C 8.658 7.099 8.342 7.099 8.146 6.904 C 7.951 6.709 7.951 6.392 8.146 6.197 L 9.172 5.171 C 10.734 3.609 13.267 3.609 14.829 5.171 C 16.391 6.734 16.391 9.266 14.829 10.828 L 13.803 11.854 C 13.608 12.049 13.291 12.049 13.096 11.854 C 12.901 11.659 12.901 11.342 13.096 11.147 L 14.122 10.121 C 15.293 8.95 15.293 7.05 14.122 5.879ZM 5.172 14.828 C 3.609 13.266 3.609 10.734 5.172 9.172 L 6.197 8.146 C 6.392 7.951 6.709 7.951 6.904 8.146 C 7.099 8.341 7.099 8.658 6.904 8.853 L 5.879 9.879 C 4.707 11.05 4.707 12.95 5.879 14.121 C 7.05 15.293 8.95 15.293 10.121 14.121 L 11.146 13.097 C 11.341 12.901 11.658 12.901 11.853 13.097 C 12.048 13.292 12.048 13.608 11.853 13.804 L 10.828 14.828 C 9.266 16.39 6.734 16.39 5.172 14.828ZM 11.646 7.646 C 11.842 7.451 12.158 7.451 12.354 7.646 C 12.549 7.842 12.549 8.158 12.354 8.353 L 8.353 12.354 C 8.158 12.549 7.842 12.549 7.646 12.354 C 7.451 12.158 7.451 11.842 7.646 11.646 L 11.646 7.646Z")
        case .list:
            return .wonder20("M 8 13.1 C 8 12.812 8 12.626 7.988 12.484 C 7.977 12.349 7.958 12.298 7.945 12.273 C 7.897 12.179 7.821 12.103 7.727 12.055 C 7.702 12.042 7.651 12.023 7.516 12.012 C 7.374 12 7.188 12 6.9 12 H 6.1 C 5.812 12 5.626 12 5.484 12.012 C 5.349 12.023 5.298 12.042 5.273 12.055 C 5.179 12.103 5.103 12.179 5.055 12.273 C 5.042 12.298 5.023 12.349 5.012 12.484 C 5 12.626 5 12.812 5 13.1 V 13.9 C 5 14.188 5 14.374 5.012 14.516 C 5.023 14.651 5.042 14.702 5.055 14.727 C 5.103 14.821 5.179 14.897 5.273 14.945 C 5.298 14.958 5.349 14.977 5.484 14.988 C 5.626 15 5.812 15 6.1 15 H 6.9 C 7.188 15 7.374 15 7.516 14.988 C 7.651 14.977 7.702 14.958 7.727 14.945 C 7.821 14.897 7.897 14.821 7.945 14.727 C 7.958 14.702 7.977 14.651 7.988 14.516 C 8 14.374 8 14.188 8 13.9 V 13.1ZM 15.5 13 C 15.776 13 16 13.224 16 13.5 C 16 13.776 15.776 14 15.5 14 H 10.5 C 10.224 14 10 13.776 10 13.5 C 10 13.224 10.224 13 10.5 13 H 15.5ZM 8 6.1 C 8 5.812 8 5.626 7.988 5.484 C 7.977 5.349 7.958 5.298 7.945 5.273 C 7.897 5.179 7.821 5.103 7.727 5.055 C 7.702 5.042 7.651 5.023 7.516 5.012 C 7.374 5 7.188 5 6.9 5 H 6.1 C 5.812 5 5.626 5 5.484 5.012 C 5.349 5.023 5.298 5.042 5.273 5.055 C 5.179 5.103 5.103 5.179 5.055 5.273 C 5.042 5.298 5.023 5.349 5.012 5.484 C 5 5.626 5 5.812 5 6.1 V 6.9 C 5 7.188 5 7.374 5.012 7.516 C 5.023 7.651 5.042 7.702 5.055 7.727 C 5.103 7.821 5.179 7.897 5.273 7.945 C 5.298 7.958 5.349 7.977 5.484 7.988 C 5.626 8 5.812 8 6.1 8 H 6.9 C 7.188 8 7.374 8 7.516 7.988 C 7.651 7.977 7.702 7.958 7.727 7.945 C 7.821 7.897 7.897 7.821 7.945 7.727 C 7.958 7.702 7.977 7.651 7.988 7.516 C 8 7.374 8 7.188 8 6.9 V 6.1ZM 15.5 6 C 15.776 6 16 6.224 16 6.5 C 16 6.776 15.776 7 15.5 7 H 10.5 C 10.224 7 10 6.776 10 6.5 C 10 6.224 10.224 6 10.5 6 H 15.5ZM 9 13.9 C 9 14.172 9 14.406 8.984 14.598 C 8.968 14.795 8.933 14.992 8.837 15.181 C 8.693 15.463 8.463 15.693 8.181 15.837 C 7.992 15.933 7.795 15.968 7.598 15.984 C 7.406 16 7.172 16 6.9 16 H 6.1 C 5.828 16 5.594 16 5.402 15.984 C 5.205 15.968 5.008 15.933 4.819 15.837 C 4.537 15.693 4.307 15.463 4.163 15.181 C 4.067 14.992 4.032 14.795 4.016 14.598 C 4 14.406 4 14.172 4 13.9 V 13.1 C 4 12.828 4 12.594 4.016 12.402 C 4.032 12.205 4.067 12.008 4.163 11.819 C 4.307 11.537 4.537 11.307 4.819 11.163 C 5.008 11.067 5.205 11.032 5.402 11.016 C 5.594 11 5.828 11 6.1 11 H 6.9 C 7.172 11 7.406 11 7.598 11.016 C 7.795 11.032 7.992 11.067 8.181 11.163 C 8.463 11.307 8.693 11.537 8.837 11.819 C 8.933 12.008 8.968 12.205 8.984 12.402 C 9 12.594 9 12.828 9 13.1 V 13.9ZM 9 6.9 C 9 7.172 9 7.406 8.984 7.598 C 8.968 7.795 8.933 7.992 8.837 8.181 C 8.693 8.463 8.463 8.693 8.181 8.837 C 7.992 8.933 7.795 8.968 7.598 8.984 C 7.406 9 7.172 9 6.9 9 H 6.1 C 5.828 9 5.594 9 5.402 8.984 C 5.205 8.968 5.008 8.933 4.819 8.837 C 4.537 8.693 4.307 8.463 4.163 8.181 C 4.067 7.992 4.032 7.795 4.016 7.598 C 4 7.406 4 7.172 4 6.9 V 6.1 C 4 5.828 4 5.594 4.016 5.402 C 4.032 5.205 4.067 5.008 4.163 4.819 C 4.307 4.537 4.537 4.307 4.819 4.163 C 5.008 4.067 5.205 4.032 5.402 4.016 C 5.594 4 5.828 4 6.1 4 H 6.9 C 7.172 4 7.406 4 7.598 4.016 C 7.795 4.032 7.992 4.067 8.181 4.163 C 8.463 4.307 8.693 4.537 8.837 4.819 C 8.933 5.008 8.968 5.205 8.984 5.402 C 9 5.594 9 5.828 9 6.1 V 6.9Z")
        case .folder:
            return .wonder20("M 15 9.5 H 5 V 11.7 C 5 12.198 5.001 12.542 5.023 12.809 C 5.044 13.069 5.083 13.213 5.137 13.317 C 5.257 13.553 5.448 13.743 5.683 13.863 C 5.788 13.917 5.931 13.956 6.191 13.978 C 6.458 13.999 6.802 14 7.3 14 H 12.7 C 13.198 14 13.542 13.999 13.809 13.978 C 14.069 13.956 14.213 13.917 14.317 13.863 C 14.553 13.743 14.743 13.553 14.863 13.317 C 14.917 13.213 14.956 13.069 14.978 12.809 C 14.999 12.542 15 12.198 15 11.7 V 9.5ZM 16 11.7 C 16 12.182 16 12.573 15.975 12.89 C 15.948 13.212 15.892 13.502 15.755 13.771 C 15.539 14.195 15.195 14.539 14.771 14.755 C 14.502 14.892 14.212 14.948 13.89 14.975 C 13.573 15.001 13.182 15 12.7 15 H 7.3 C 6.818 15 6.427 15.001 6.11 14.975 C 5.788 14.948 5.498 14.892 5.229 14.755 C 4.805 14.539 4.461 14.195 4.245 13.771 C 4.108 13.502 4.052 13.212 4.025 12.89 C 4 12.573 4 12.182 4 11.7 V 7.975 C 4 7.341 3.994 6.901 4.118 6.531 C 4.343 5.866 4.866 5.343 5.531 5.118 C 5.901 4.994 6.341 5 6.975 5 H 7.293 C 7.878 5 8.44 5.233 8.854 5.647 C 9.08 5.873 9.387 6 9.707 6 H 13 C 13.656 6 14.112 5.993 14.493 6.126 C 15.139 6.352 15.648 6.861 15.874 7.507 C 16.007 7.888 16 8.344 16 9 V 11.7ZM 5 8.5 H 14.997 C 14.992 8.133 14.976 7.968 14.93 7.837 C 14.804 7.478 14.522 7.196 14.163 7.07 C 13.983 7.007 13.74 7 13 7 H 9.707 C 9.122 7 8.56 6.767 8.147 6.354 C 7.92 6.127 7.613 6 7.293 6 H 6.975 C 6.26 6 6.025 6.007 5.851 6.065 C 5.481 6.19 5.19 6.481 5.065 6.851 C 5.007 7.025 5 7.26 5 7.975 V 8.5Z")
        case .folderPlus:
            return .wonder20("M 4 11.7 V 7.975 C 4 7.341 3.994 6.901 4.118 6.531 C 4.343 5.866 4.866 5.343 5.531 5.118 C 5.901 4.994 6.341 5 6.975 5 H 7.293 C 7.878 5 8.44 5.233 8.854 5.647 C 9.08 5.873 9.387 6 9.707 6 H 12.7 C 13.182 6 13.573 6 13.89 6.025 C 14.212 6.052 14.502 6.108 14.771 6.245 C 15.195 6.461 15.539 6.805 15.755 7.229 C 15.892 7.498 15.948 7.788 15.975 8.11 C 16 8.427 16 8.818 16 9.3 V 11.7 C 16 12.182 16 12.573 15.975 12.89 C 15.948 13.212 15.892 13.502 15.755 13.771 C 15.539 14.195 15.195 14.539 14.771 14.755 C 14.502 14.892 14.212 14.948 13.89 14.975 C 13.573 15.001 13.182 15 12.7 15 H 7.3 C 6.818 15 6.427 15.001 6.11 14.975 C 5.788 14.948 5.498 14.892 5.229 14.755 C 4.805 14.539 4.461 14.195 4.245 13.771 C 4.108 13.502 4.052 13.212 4.025 12.89 C 4 12.573 4 12.182 4 11.7ZM 5 11.7 C 5 12.198 5.001 12.542 5.023 12.809 C 5.044 13.069 5.083 13.213 5.137 13.317 C 5.257 13.553 5.448 13.743 5.683 13.863 C 5.788 13.917 5.931 13.956 6.191 13.978 C 6.458 13.999 6.802 14 7.3 14 H 12.7 C 13.198 14 13.542 13.999 13.809 13.978 C 14.069 13.956 14.213 13.917 14.317 13.863 C 14.553 13.743 14.743 13.553 14.863 13.317 C 14.917 13.213 14.956 13.069 14.978 12.809 C 14.999 12.542 15 12.198 15 11.7 V 9.3 C 15 8.802 14.999 8.458 14.978 8.191 C 14.956 7.931 14.917 7.788 14.863 7.683 C 14.743 7.448 14.553 7.257 14.317 7.137 C 14.213 7.083 14.069 7.044 13.809 7.023 C 13.542 7.001 13.198 7 12.7 7 H 9.707 C 9.122 7 8.56 6.767 8.147 6.354 C 7.92 6.127 7.613 6 7.293 6 H 6.975 C 6.26 6 6.025 6.007 5.851 6.065 C 5.481 6.19 5.19 6.481 5.065 6.851 C 5.007 7.025 5 7.26 5 7.975 V 11.7ZM 9.5 12.5 V 11 H 8 C 7.724 11 7.5 10.776 7.5 10.5 C 7.5 10.224 7.724 10 8 10 H 9.5 V 8.5 C 9.5 8.224 9.724 8 10 8 C 10.276 8 10.5 8.224 10.5 8.5 V 10 H 12 C 12.276 10 12.5 10.224 12.5 10.5 C 12.5 10.776 12.276 11 12 11 H 10.5 V 12.5 C 10.5 12.776 10.276 13 10 13 C 9.724 13 9.5 12.776 9.5 12.5Z")
        case .recent:
            return .wonder20("M 16 10 C 16 6.686 13.314 4 10 4 C 6.686 4 4 6.686 4 10 C 4 13.314 6.686 16 10 16 C 13.314 16 16 13.314 16 10ZM 17 10 C 17 13.866 13.866 17 10 17 C 6.134 17 3 13.866 3 10 C 3 6.134 6.134 3 10 3 C 13.866 3 17 6.134 17 10ZM 9.5 6 C 9.5 5.724 9.724 5.5 10 5.5 C 10.276 5.5 10.5 5.724 10.5 6 V 9.793 L 12.354 11.646 C 12.549 11.842 12.549 12.158 12.354 12.354 C 12.158 12.549 11.842 12.549 11.646 12.354 L 9.646 10.354 C 9.553 10.26 9.5 10.133 9.5 10 V 6Z")
        case .settings:
            return .wonder20("M 11.5 10 C 11.5 9.172 10.828 8.5 10 8.5 C 9.171 8.5 8.5 9.172 8.5 10 C 8.5 10.828 9.171 11.5 10 11.5 C 10.828 11.5 11.5 10.828 11.5 10ZM 12.5 10 C 12.5 11.381 11.38 12.5 10 12.5 C 8.619 12.5 7.5 11.381 7.5 10 C 7.5 8.619 8.619 7.5 10 7.5 C 11.38 7.5 12.5 8.619 12.5 10ZM 15.5 8.07 C 15.5 7.569 15.249 7.1 14.832 6.822 L 10.832 4.155 C 10.328 3.82 9.672 3.82 9.168 4.155 L 5.168 6.822 C 4.751 7.1 4.5 7.569 4.5 8.07 V 11.93 C 4.5 12.431 4.751 12.899 5.168 13.178 L 9.168 15.845 C 9.672 16.18 10.328 16.18 10.832 15.845 L 14.832 13.178 C 15.249 12.899 15.5 12.431 15.5 11.93 V 8.07ZM 16.5 11.93 C 16.5 12.765 16.082 13.546 15.387 14.01 L 11.387 16.677 C 10.547 17.236 9.453 17.236 8.613 16.677 L 4.613 14.01 C 3.918 13.546 3.5 12.765 3.5 11.93 V 8.07 C 3.5 7.234 3.918 6.454 4.613 5.99 L 8.613 3.323 C 9.453 2.764 10.547 2.764 11.387 3.323 L 15.387 5.99 C 16.082 6.454 16.5 7.234 16.5 8.07 V 11.93Z")
        case .logOut:
            return .wonder20("M 4 12.3 V 7.7 C 4 7.148 4 6.704 4.029 6.346 C 4.059 5.981 4.122 5.661 4.272 5.365 C 4.512 4.895 4.895 4.512 5.365 4.272 C 5.661 4.122 5.981 4.059 6.346 4.029 C 6.704 4 7.148 4 7.7 4 H 11 C 11.276 4 11.5 4.224 11.5 4.5 C 11.5 4.776 11.276 5 11 5 H 7.7 C 7.132 5 6.735 5 6.427 5.025 C 6.125 5.05 5.951 5.096 5.819 5.163 C 5.537 5.307 5.307 5.537 5.163 5.819 C 5.096 5.951 5.05 6.125 5.025 6.427 C 5 6.735 5 7.132 5 7.7 V 12.3 C 5 12.868 5 13.265 5.025 13.573 C 5.05 13.875 5.096 14.049 5.163 14.181 C 5.307 14.463 5.537 14.693 5.819 14.837 C 5.951 14.904 6.125 14.95 6.427 14.975 C 6.735 15 7.132 15 7.7 15 H 11 C 11.276 15 11.5 15.224 11.5 15.5 C 11.5 15.776 11.276 16 11 16 H 7.7 C 7.148 16 6.704 16 6.346 15.971 C 5.981 15.941 5.661 15.878 5.365 15.727 C 4.895 15.488 4.512 15.105 4.272 14.635 C 4.122 14.339 4.059 14.019 4.029 13.654 C 4 13.296 4 12.852 4 12.3ZM 12.646 7.146 C 12.842 6.951 13.158 6.951 13.354 7.146 L 15.854 9.646 C 16.049 9.842 16.049 10.158 15.854 10.354 L 13.354 12.854 C 13.158 13.049 12.842 13.049 12.646 12.854 C 12.451 12.658 12.451 12.342 12.646 12.146 L 14.293 10.5 H 8.5 C 8.224 10.5 8 10.276 8 10 C 8 9.724 8.224 9.5 8.5 9.5 H 14.293 L 12.646 7.854 C 12.451 7.658 12.451 7.342 12.646 7.146Z")
        case .contrast:
            return .wonder20("M 16 10 C 16 6.686 13.314 4 10 4 V 16 C 13.314 16 16 13.314 16 10ZM 17 10 C 17 13.866 13.866 17 10 17 C 9.819 17 9.64 16.993 9.462 16.98 C 5.847 16.704 3 13.685 3 10 C 3 6.315 5.847 3.296 9.462 3.021 C 9.64 3.007 9.819 3 10 3 C 13.866 3 17 6.134 17 10Z")
        default:
            return nil
        }
    }
}

/// A glyph at `size` points square in `color`: its drawing for that size scaled to it, its filled
/// parts filled and its stroked ones stroked at their width on the grid, scaled with it.
struct EngineGlyphView: View {
    let glyph: EngineGlyph
    var size: CGFloat = 16
    let color: Color
    /// Draws Wonder's 20 point drawing at any size, where the glyph has one, as the canvas draws
    /// a Commands folder header's 16 point folder.
    var large = false
    /// The spoke that leads while this is a spinner's loader (`engineSpinning()`).
    @Environment(\.engineLeadSpoke) private var lead

    var body: some View {
        let lead = glyph == .loader ? lead : nil
        let drawing = large ? glyph.large ?? glyph.drawing : glyph.drawing(size: size)
        Canvas { context, canvasSize in
            let scale = canvasSize.width / drawing.grid
            let transform = CGAffineTransform(scaleX: scale, y: scale)
            for part in drawing.parts {
                let path = GlyphPath.parse(part.data).applying(transform)
                if let lead {
                    // The glyph's own outline, a subpath a spoke, each at its strength.
                    for (spoke, outline) in EngineSpokes.split(path).enumerated() {
                        context.fill(outline, with: .color(color.opacity(EngineSpokes.strength(of: spoke, lead: lead))))
                    }
                } else if part.filled {
                    context.fill(path, with: .color(color))
                }
                if part.lineWidth > 0 {
                    context.stroke(path, with: .color(color), style: StrokeStyle(
                        lineWidth: part.lineWidth * scale, lineCap: .round, lineJoin: .round
                    ))
                }
            }
        }
        .frame(width: size, height: size)
        .accessibilityHidden(true)
    }
}
