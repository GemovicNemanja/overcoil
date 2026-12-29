// The glyphs as the canvas draws them: Wonder's icons filled as outlines on their 16 and 20 point
// grids, the 20 point drawing above 16 where the canvas uses one, the fingerprint and the spring
// stroked on the 24 point grid, each place's glyph at the size the canvas gives it, a glyph drawn
// filled with its counters left open, only the fingerprint and the coil not Wonder's, and the
// notices of Wonder's icons and of Lucide's fingerprint naming the files they are in.

import AppKit
import OvercoilCore
@testable import OvercoilShell
import SwiftUI
import XCTest

@MainActor
final class GlyphTests: ShellTestCase {
    /// The glyphs whose 20 point drawing the canvas uses where they show above 16.
    static let withLarge: Set<EngineGlyph> = [
        .key, .pencil, .file, .link, .list, .folder, .folderPlus, .recent, .settings, .logOut, .contrast,
    ]

    /// Every glyph but the two marks, by the Wonder icon it is; Enable's and Hide's are built from
    /// the Wonder icons named.
    static let wonder: [EngineGlyph: String] = [
        .key: "key", .pencil: "pencil", .file: "file", .link: "link", .list: "list", .folder: "folder",
        .folderPlus: "folder-plus", .recent: "recent", .settings: "settings", .logOut: "log-out",
        .contrast: "contrast", .chevronRight: "chevron-right", .chevronLeft: "chevron-left",
        .chevronDown: "chevron-down", .chevronUp: "chevron-up", .check: "check", .close: "close",
        .square: "square", .loader: "loader", .play: "play", .pause: "pause", .archive: "archive",
        .delete: "delete", .unlink: "unlink", .minusCircle: "minus-circle", .circleCheck: "minus-circle",
        .eye: "eye", .eyeOff: "eye and unlink", .externalLink: "external-link", .copy: "copy",
        .terminal: "terminal", .command: "command", .grid: "grid", .arrowRight: "arrow-right",
        .infoCircle: "info-circle", .warning: "warning", .retry: "retry",
    ]

    func testOnlyTheFingerprintAndTheCoilArentWonders() {
        // Every glyph is Wonder's but the Touch ID fingerprint, which is Lucide's, and Overcoil's
        // own coil; those two are the only drawings left on the 24 point grid or stroked 2 and up,
        // as a Lucide drawing is.
        XCTAssertEqual(Set(EngineGlyph.allCases).subtracting(Self.wonder.keys), [.touchID, .overcoil])
        let strokedOn24 = EngineGlyph.allCases.filter { glyph in
            [glyph.drawing, glyph.large].compactMap { $0 }.contains { drawing in
                drawing.grid == 24 || drawing.parts.contains { !$0.filled && $0.lineWidth >= 2 }
            }
        }
        XCTAssertEqual(Set(strokedOn24), [.touchID, .overcoil])
    }

    func testWondersOutlinesAreFilledAndTheTwoMarksStroked() {
        for glyph in EngineGlyph.allCases {
            for drawing in [glyph.drawing, glyph.large].compactMap({ $0 }) {
                switch glyph {
                case .overcoil:
                    XCTAssertEqual(drawing.grid, 24)
                    XCTAssertEqual(drawing.parts.map(\.lineWidth), [2.4])
                    XCTAssertFalse(drawing.parts.contains(where: \.filled))
                case .touchID:
                    XCTAssertEqual(drawing.grid, 24)
                    XCTAssertEqual(Set(drawing.parts.map(\.lineWidth)), [2])
                    XCTAssertFalse(drawing.parts.contains(where: \.filled))
                case .circleCheck:
                    // Wonder's minus-circle ring, filled, and a check stroked 1 in place of its bar.
                    XCTAssertEqual(drawing.grid, 16)
                    XCTAssertEqual(drawing.parts.count, 2)
                    XCTAssertTrue(drawing.parts[0].filled)
                    XCTAssertEqual(drawing.parts[0].lineWidth, 0)
                    XCTAssertFalse(drawing.parts[1].filled)
                    XCTAssertEqual(drawing.parts[1].lineWidth, 1)
                default:
                    XCTAssertTrue([16, 20].contains(drawing.grid), "\(glyph)")
                    for part in drawing.parts {
                        XCTAssertTrue(part.filled, "\(glyph) is a filled outline")
                        XCTAssertEqual(part.lineWidth, 0, "\(glyph) draws no stroke")
                    }
                }
            }
        }
        // The eye struck through is Wonder's eye with unlink's slash over it.
        XCTAssertEqual(Array(EngineGlyph.eyeOff.parts.prefix(EngineGlyph.eye.parts.count)), EngineGlyph.eye.parts)
        XCTAssertEqual(EngineGlyph.eyeOff.parts.count, EngineGlyph.eye.parts.count + 1)
    }

    func testAGlyphAbove16DrawsWonders20PointDrawing() {
        for glyph in EngineGlyph.allCases {
            XCTAssertEqual(glyph.large != nil, Self.withLarge.contains(glyph), "\(glyph)")
            XCTAssertEqual(glyph.drawing(size: 14), glyph.drawing, "\(glyph)")
            XCTAssertEqual(glyph.drawing(size: 16), glyph.drawing, "\(glyph)")
            if let large = glyph.large {
                XCTAssertEqual(large.grid, 20)
                XCTAssertEqual(glyph.drawing(size: 18), large, "\(glyph)")
                XCTAssertEqual(glyph.drawing(size: 20), large, "\(glyph)")
            } else {
                // A 16 point drawing in a larger slot is scaled, as the canvas scales Pause all's
                // and Run again's to 18.
                XCTAssertEqual(glyph.drawing(size: 18), glyph.drawing, "\(glyph)")
            }
        }
    }

    func testEachPlaceDrawsItsGlyphAtTheCanvasSize() throws {
        // The sizes the canvas's "Sizes in place" table and its screens give each place.
        XCTAssertEqual(EngineIconButton.glyphSize, 16)
        for icon in [WaitingIcon.secret, .changed, .new, .connect, .request, .offer] {
            let (glyph, _, _) = EngineWaitingTile(icon: icon, palette: .light).look
            XCTAssertEqual(EngineWaitingTile.glyphSize(glyph), 18, "\(icon)")
        }
        XCTAssertEqual(EngineWaitingTile.glyphSize(.touchID), 14)
        XCTAssertEqual(EngineMetrics.buttonGlyph, 15)
        XCTAssertEqual(EngineMetrics.secondaryGlyph, 18)
        XCTAssertEqual(EngineMetrics.labelGlyph, 16)

        // Each glyph drawn at a place's size fills that square and draws in it.
        let places: [(EngineGlyph, CGFloat)] = [
            (.list, 18), (.key, 18), (.link, 18), (.recent, 18), (.contrast, 18), (.settings, 18), (.logOut, 18),
            (.pencil, 18), (.file, 18), (.circleCheck, 18), (.folder, 20), (.folderPlus, 18), (.pause, 18),
            (.retry, 18), (.chevronRight, 16), (.chevronLeft, 16), (.loader, 18), (.loader, 16), (.loader, 14), (.loader, 12), (.check, 14), (.close, 14),
            (.play, 16), (.minusCircle, 16), (.circleCheck, 16), (.archive, 16), (.pencil, 16), (.delete, 16),
            (.unlink, 16), (.key, 16), (.infoCircle, 16), (.warning, 16), (.recent, 16), (.eye, 16), (.eyeOff, 16), (.copy, 16),
            (.terminal, 16), (.chevronDown, 16), (.chevronUp, 14), (.externalLink, 14), (.file, 16),
            (.command, 16), (.grid, 16), (.arrowRight, 16), (.square, 12), (.touchID, 15), (.touchID, 14),
        ]
        for (glyph, size) in places {
            let image = try Self.image(glyph, size: size, scale: 1)
            XCTAssertEqual(image.width, Int(size), "\(glyph) at \(size)")
            XCTAssertEqual(image.height, Int(size), "\(glyph) at \(size)")
            XCTAssertGreaterThan(Self.inked(image), 0, "\(glyph) at \(size) draws")
        }
    }

    func testAnOutlineIsFilledWithItsCounterLeftOpen() throws {
        // Wonder's square is two outlines wound against each other: its 1 point frame is filled
        // and its middle stays open, as the canvas's nonzero fill leaves it.
        let scale: CGFloat = 4
        let square = try Self.image(.square, size: 16, scale: scale)
        XCTAssertEqual(Self.alpha(square, x: 8 * scale, y: 8 * scale), 0, "the counter stays open")
        XCTAssertGreaterThan(Self.alpha(square, x: 3.5 * scale, y: 8 * scale), 200, "the frame is filled")
        // A ring's inside stays open too, and the check stroked inside Enable's ring draws.
        let enable = try Self.image(.circleCheck, size: 16, scale: scale)
        XCTAssertEqual(Self.alpha(enable, x: 5 * scale, y: 5 * scale), 0)
        XCTAssertGreaterThan(Self.alpha(enable, x: 2.5 * scale, y: 8 * scale), 200, "the ring is filled")
        XCTAssertGreaterThan(Self.alpha(enable, x: 7.25 * scale, y: 10.05 * scale), 100, "the check is stroked")
        // A refused approval's triangle stays open around its exclamation mark, bar above and dot
        // below.
        let warning = try Self.image(.warning, size: 16, scale: scale)
        XCTAssertEqual(Self.alpha(warning, x: 6 * scale, y: 10 * scale), 0, "the triangle's inside stays open")
        XCTAssertGreaterThan(Self.alpha(warning, x: 8 * scale, y: 12.5 * scale), 200, "the triangle's base is filled")
        XCTAssertGreaterThan(Self.alpha(warning, x: 8 * scale, y: 6.5 * scale), 200, "the bar is filled")
        XCTAssertGreaterThan(Self.alpha(warning, x: 8 * scale, y: 10.25 * scale), 200, "the dot is filled")
        XCTAssertEqual(Self.alpha(warning, x: 8 * scale, y: 9 * scale), 0, "the bar stands apart from the dot")
    }

    func testTheNoticesNameTheFilesTheirIconsAreIn() throws {
        let repository = Self.fonts
            .deletingLastPathComponent() // Overcoil
            .deletingLastPathComponent() // macos
            .deletingLastPathComponent() // apps
            .deletingLastPathComponent()
        let notices = try String(contentsOf: repository.appendingPathComponent("THIRD_PARTY_NOTICES.md"), encoding: .utf8)
        let section = try XCTUnwrap(notices.components(separatedBy: "## Wonder Icons (aquila-lab/wonder-icons)").dropFirst().first)
        XCTAssertTrue(section.contains("apps/macos/OvercoilShell/Sources/OvercoilShell/EngineGlyphs.swift"))
        XCTAssertTrue(section.contains("MIT License"))
        XCTAssertTrue(section.contains("Copyright (c) 2026 Aquila Labs, Inc. (Wonder)"))
        XCTAssertTrue(section.contains("The above copyright notice and this permission notice shall be included"))
        XCTAssertTrue(section.contains("all but the Touch ID fingerprint, which is Lucide's (below)"))
        // The fingerprint, the one Lucide glyph, has Lucide's ISC notice, scoped to it alone.
        let lucide = try XCTUnwrap(notices.components(separatedBy: "## Lucide (lucide-icons/lucide)").dropFirst().first)
        XCTAssertTrue(lucide.contains("`fingerprint` icon alone"))
        XCTAssertTrue(lucide.contains("`EngineGlyph.touchID` in `apps/macos/OvercoilShell/Sources/OvercoilShell/EngineGlyphs.swift`"))
        XCTAssertTrue(lucide.contains("ISC License"))
        XCTAssertFalse(lucide.contains("Feather"), "the Feather part covers icons the app doesn't draw")
    }

    // MARK: Drawing

    /// `glyph` drawn black at `size` points, `scale` pixels to the point.
    static func image(_ glyph: EngineGlyph, size: CGFloat, scale: CGFloat) throws -> CGImage {
        let renderer = ImageRenderer(content: EngineGlyphView(glyph: glyph, size: size, color: .black))
        renderer.scale = scale
        return try XCTUnwrap(renderer.cgImage)
    }

    /// The image's pixels as RGBA, row by row from the top.
    static func rgba(_ image: CGImage) -> [UInt8] {
        var bytes = [UInt8](repeating: 0, count: image.width * image.height * 4)
        let context = CGContext(data: &bytes, width: image.width, height: image.height, bitsPerComponent: 8,
                                bytesPerRow: image.width * 4, space: CGColorSpaceCreateDeviceRGB(),
                                bitmapInfo: CGImageAlphaInfo.premultipliedLast.rawValue)
        context?.draw(image, in: CGRect(x: 0, y: 0, width: image.width, height: image.height))
        return bytes
    }

    /// How many of the image's pixels the glyph covers.
    static func inked(_ image: CGImage) -> Int {
        let bytes = rgba(image)
        return stride(from: 3, to: bytes.count, by: 4).filter { bytes[$0] > 0 }.count
    }

    /// The coverage of the pixel at `x`, `y` from the top left.
    static func alpha(_ image: CGImage, x: CGFloat, y: CGFloat) -> UInt8 {
        let bytes = rgba(image)
        let index = (Int(y) * image.width + Int(x)) * 4 + 3
        return bytes[index]
    }
}
