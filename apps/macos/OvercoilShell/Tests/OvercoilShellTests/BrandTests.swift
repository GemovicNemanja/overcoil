// The brand: the spring's segments joined as the menu bar's one line, the menu's head's bare coil
// in the ink of each appearance, setup's welcome heading with the bare coil and wordmark on its
// line, the wordmark's two faces, and no source spelling the wordmark itself.

import AppKit
import OvercoilCore
@testable import OvercoilShell
import SwiftUI
import XCTest

@MainActor
final class BrandTests: ShellTestCase {
    /// `color` in sRGB, as 0 to 255 per channel.
    static func rgb(_ color: Color) -> [Int] {
        let value = NSColor(color).usingColorSpace(.sRGB) ?? .clear
        return [value.redComponent, value.greenComponent, value.blueComponent].map { Int(($0 * 255).rounded()) }
    }

    static func hex(_ value: Int) -> [Int] {
        [(value >> 16) & 0xFF, (value >> 8) & 0xFF, value & 0xFF]
    }

    func testTheSpringsSegmentsJoinedAreTheMenuBarsOneLine() {
        let segments = zip(SpringMark.back, SpringMark.front).flatMap { [$0, $1] } + [SpringMark.back[2]]
        let joined = segments.enumerated().map { index, segment in
            index == 0 ? segment : segment.split(separator: " ").dropFirst(3).joined(separator: " ")
        }.joined(separator: " ")
        XCTAssertEqual(joined, SpringMark.line)
        XCTAssertEqual(EngineGlyph.overcoil.parts.map(\.data), [SpringMark.line])
    }

    // MARK: The menu's head

    /// The three colors the bare coil's pixels are checked against, each a plain 8 point fill on
    /// the surface drawn the same way as the coil, so a comparison shares the renderer's color
    /// space: the ink, the ink at 40% and the surface.
    static func swatches(_ palette: EnginePalette) -> some View {
        HStack(spacing: 0) {
            Rectangle().fill(palette.ink).frame(width: 8, height: 8)
            Rectangle().fill(palette.ink.opacity(0.4)).frame(width: 8, height: 8)
            Rectangle().fill(Color.clear).frame(width: 8, height: 8)
        }
        .background(palette.surface)
    }

    /// The ink, the ink at 40% and the surface read from `swatches` drawn into `bitmap`, whose top
    /// left they occupy.
    static func references(_ bitmap: NSBitmapImageRep, scale: CGFloat) throws -> (ink: [Int], back: [Int], ground: [Int]) {
        (try pixel(bitmap, x: 4, y: 4, scale: scale), try pixel(bitmap, x: 12, y: 4, scale: scale),
         try pixel(bitmap, x: 20, y: 4, scale: scale))
    }

    static func assertClose(_ drawn: [Int], _ expected: [Int], _ accuracy: Int, _ message: String,
                            file: StaticString = #filePath, line: UInt = #line) {
        XCTAssertEqual(drawn.count, 3, message, file: file, line: line)
        for (channel, wanted) in zip(drawn, expected) {
            XCTAssertEqual(channel, wanted, accuracy: accuracy, "\(message): \(drawn) against \(expected)", file: file, line: line)
        }
    }

    /// `bitmap`'s pixel at `x`, `y` points from its top left, `scale` pixels to the point.
    static func pixel(_ bitmap: NSBitmapImageRep, x: CGFloat, y: CGFloat, scale: CGFloat) throws -> [Int] {
        let pixel = try XCTUnwrap(bitmap.colorAt(x: Int(x * scale), y: Int(y * scale))?.usingColorSpace(.sRGB))
        return [pixel.redComponent, pixel.greenComponent, pixel.blueComponent].map { Int(($0 * 255).rounded()) }
    }

    func testTheMenusHeadDrawsTheCoilBareAtTwentyPoints() throws {
        XCTAssertEqual(BrandHead.coil, 20)
        XCTAssertEqual(BrandHead.lineWidth, 2.6)
        XCTAssertEqual(BrandHead.gap, 8)
        XCTAssertEqual(BrandHead.wordmarkSize, 15)
        XCTAssertEqual(BrandSpring.bareBackOpacity, 0.4)
        let wordmark = WordmarkView(strong: "Over", rest: "coil")
        // A point on the spring's grid, in points from the coil's top left.
        func grid(_ x: CGFloat, _ y: CGFloat) -> (x: CGFloat, y: CGFloat) {
            (x * BrandHead.coil / 24, y * BrandHead.coil / 24)
        }
        for palette in [EnginePalette.light, EnginePalette.dark] {
            let scale: CGFloat = 4
            let renderer = ImageRenderer(content: BrandHead(wordmark: wordmark, ink: palette.ink).background(palette.surface))
            renderer.scale = scale
            let bitmap = NSBitmapImageRep(cgImage: try XCTUnwrap(renderer.cgImage))
            // The coil is the row's first view, centred on the wordmark's line box.
            let top = (CGFloat(bitmap.pixelsHigh) / scale - BrandHead.coil) / 2
            func at(_ point: (x: CGFloat, y: CGFloat)) throws -> [Int] {
                try Self.pixel(bitmap, x: point.x, y: top + point.y, scale: scale)
            }
            let swatches = ImageRenderer(content: Self.swatches(palette))
            swatches.scale = scale
            let (ink, back, ground) = try Self.references(NSBitmapImageRep(cgImage: try XCTUnwrap(swatches.cgImage)), scale: scale)
            XCTAssertNotEqual(ink, ground)
            XCTAssertNotEqual(back, ground)
            XCTAssertNotEqual(back, ink)
            // Each front segment's middle is the ink at full strength.
            Self.assertClose(try at(grid(12, 7.4)), ink, 3, "the first front segment")
            Self.assertClose(try at(grid(12, 14.6)), ink, 3, "the second front segment")
            // Each back segment's middle is the same ink at 40%.
            Self.assertClose(try at(grid(12, 4.225)), back, 3, "the first back segment")
            Self.assertClose(try at(grid(12, 11)), back, 3, "the second back segment")
            Self.assertClose(try at(grid(12, 18.2)), back, 3, "the third back segment")
            // No tile: where no stroke passes, its corners, edges and middle row ends, the
            // surface shows.
            for (x, y) in [(0.5, 0.5), (23.5, 0.5), (0.5, 23.5), (23.5, 23.5), (1, 12), (23, 12), (12, 0.6)] {
                Self.assertClose(try at(grid(x, y)), ground, 1, "no tile at \(x), \(y)")
            }
        }
    }

    /// The pixels to the point the menu is drawn at, whatever the Mac's screens.
    static let menuScale: CGFloat = 2

    func testTheMenuDrawsItsHeadsCoilWithNoTile() throws {
        let support = FileManager.default.temporaryDirectory
            .appendingPathComponent("overcoil-brand-\(getpid())-\(UUID().uuidString)")
        let store = ShellStore(application: try Application.open(support: support.path, uid: getuid()), effects: RecordingEffects())
        let item = MenuItemRowView(label: "Quit Overcoil", detail: nil, action: .refresh)
        let menu = MenuView(
            icon: MenuIconView(running: false, needsYou: false, label: "Overcoil"),
            title: "Overcoil", wordmark: WordmarkView(strong: "Over", rest: "coil"),
            chip: nil, strayCopy: nil,
            needsYouLabel: nil, needsYou: [], runningLabel: nil, running: [], recentLabel: nil, recent: [],
            commands: item, secrets: item, connections: item, schedules: item,
            appearance: AppearanceSwitchView(label: "Appearance", options: []),
            settingsProblem: nil, openSettings: item, quit: item
        )
        for (name, palette) in [(NSAppearance.Name.aqua, EnginePalette.light), (.darkAqua, .dark)] {
            // `view` hosted as the menu bar's panel hosts it, drawn as it stands at `menuScale`.
            // The bitmap AppKit makes for a view takes the main screen's scale, 1 on a Mac with
            // no Retina screen, where the coil's ends land a point short of their strokes'.
            func drawn<V: View>(_ view: V) throws -> (bitmap: NSBitmapImageRep, scale: CGFloat) {
                let host = NSHostingView(rootView: view)
                host.appearance = NSAppearance(named: name)
                host.frame = NSRect(origin: .zero, size: host.fittingSize)
                host.layoutSubtreeIfNeeded()
                let bitmap = try XCTUnwrap(NSBitmapImageRep(
                    bitmapDataPlanes: nil, pixelsWide: Int(host.bounds.width * Self.menuScale),
                    pixelsHigh: Int(host.bounds.height * Self.menuScale), bitsPerSample: 8, samplesPerPixel: 4,
                    hasAlpha: true, isPlanar: false, colorSpaceName: .deviceRGB, bytesPerRow: 0, bitsPerPixel: 0
                ))
                bitmap.size = host.bounds.size
                host.cacheDisplay(in: host.bounds, to: bitmap)
                return (bitmap, Self.menuScale)
            }
            // With no screen, so the bound is 720 and never the Mac's own, and with Reduce
            // transparency, so the menu's glass is its solid surface and the coil's ground is one
            // color, as the swatches draw it.
            let (bitmap, scale) = try drawn(EngineMenuScreen(menu: menu, store: store, screens: [])
                .environment(\._accessibilityReduceTransparency, true))
            let swatches = try drawn(Self.swatches(palette))
            let (ink, back, ground) = try Self.references(swatches.bitmap, scale: swatches.scale)
            func near(_ drawn: [Int], _ wanted: [Int], _ accuracy: Int) -> Bool {
                zip(drawn, wanted).allSatisfy { abs($0 - $1) <= accuracy }
            }
            // The head's first 50 points down, across the coil's 20 points after the 16 of padding.
            var inks = 0, backs = 0
            var inkedColumns: [CGFloat] = []
            for y in stride(from: CGFloat(0), to: 50, by: 1 / scale) {
                for x in stride(from: CGFloat(16), to: 36, by: 1 / scale) {
                    let drawn = try Self.pixel(bitmap, x: x, y: y, scale: scale)
                    if x < 18.5 {
                        // Its first 2.5 points hold no stroke, where the tile's edge and fill were.
                        XCTAssertTrue(near(drawn, ground, 1), "\(name.rawValue): \(drawn) at \(x), \(y) is not the surface")
                    }
                    if near(drawn, ink, 3) { inks += 1; inkedColumns.append(x) }
                    if near(drawn, back, 3) { backs += 1 }
                }
            }
            XCTAssertGreaterThan(inks, 0, "\(name.rawValue): the front strokes in the ink")
            XCTAssertGreaterThan(backs, 0, "\(name.rawValue): the back strokes in 40% of the ink")
            // The front strokes run from 5 to 19 on the grid of a 20 point coil, their round ends
            // half the 2.6 stroke further.
            XCTAssertEqual(try XCTUnwrap(inkedColumns.min()), 16 + (5 - 1.3) * 20 / 24, accuracy: 1, "\(name.rawValue)")
            XCTAssertEqual(try XCTUnwrap(inkedColumns.max()), 16 + (19 + 1.3) * 20 / 24, accuracy: 1, "\(name.rawValue)")
        }
        XCTAssertEqual(OffscreenRendererCount.windows(), 0)
    }

    /// The head's brand row stands as tall as the chip with no chip in it, so the head keeps its
    /// height when the core gives a chip for a runtime that doesn't answer, and the chip fits it.
    func testTheMenuHeadKeepsItsHeightWithOrWithoutAChip() {
        XCTAssertEqual(EngineMenuBrandRow.minHeight, 24)
        let wordmark = WordmarkView(strong: "Over", rest: "coil")
        func height(_ chip: MenuChipView?) -> CGFloat {
            let host = NSHostingView(rootView: EngineMenuBrandRow(
                title: "Overcoil", wordmark: wordmark, chip: chip, palette: .light
            ).frame(width: 336))
            return host.fittingSize.height
        }
        let bare = height(nil)
        XCTAssertEqual(bare, EngineMenuBrandRow.minHeight, accuracy: 0.5, "the row with no chip")
        for word in ["Stopped", "Not responding"] {
            let chip = MenuChipView(word: word, tone: .failure, help: "What to do.")
            XCTAssertEqual(height(chip), bare, accuracy: 0.5, "the row with \(word)")
            let chipHeight = NSHostingView(rootView: EngineRuntimeChip(word: word, tone: .failure, palette: .light))
                .fittingSize.height
            XCTAssertLessThanOrEqual(chipHeight, EngineMenuBrandRow.minHeight + 0.5, word)
        }
        XCTAssertEqual(OffscreenRendererCount.windows(), 0)
    }

    // MARK: Setup's welcome

    /// The welcome's heading is one line: "Welcome to", 8 points, the bare coil 28 across with no
    /// tile, 6 points, and the wordmark at the heading's size and tracking, in the ink of each
    /// appearance.
    func testTheWelcomeHeadingSetsTheLockupAfterItsWords() throws {
        XCTAssertEqual(SetupWelcomeHeading.size, 26)
        XCTAssertEqual(SetupWelcomeHeading.tracking, -0.6)
        XCTAssertEqual(SetupWelcomeHeading.coil, 28)
        XCTAssertEqual(SetupWelcomeHeading.lockupGap, 8)
        XCTAssertEqual(SetupWelcomeHeading.coilGap, 6)
        let welcome = SetupWelcomeView(
            title: "Welcome to Overcoil", lead: "Welcome to", wordmark: WordmarkView(strong: "Over", rest: "coil"),
            line: "What it is.", steps: [], startLabel: "Get started", start: .setupGetStarted
        )
        func width(_ text: String, _ weight: Font.Weight) -> CGFloat {
            NSAttributedString(string: text, attributes: [
                .font: EngineFont.nsFont(SetupWelcomeHeading.size, weight), .kern: SetupWelcomeHeading.tracking,
            ]).size().width
        }
        let lead = width("Welcome to", .semibold)
        let expected = lead + 8 + 28 + 6 + width("Over", .bold) + width("coil", .regular)
        for palette in [EnginePalette.light, EnginePalette.dark] {
            let scale: CGFloat = 4
            let renderer = ImageRenderer(content: SetupWelcomeHeading(welcome: welcome, ink: palette.ink).background(palette.pane))
            renderer.scale = scale
            let bitmap = NSBitmapImageRep(cgImage: try XCTUnwrap(renderer.cgImage))
            let size = CGSize(width: CGFloat(bitmap.pixelsWide) / scale, height: CGFloat(bitmap.pixelsHigh) / scale)
            XCTAssertEqual(size.width, expected, accuracy: 2, "one line, its parts side by side")
            XCTAssertEqual(size.height, 26 * 1.2, accuracy: 1, "the heading's line, which holds the coil")
            // The coil follows the words and their gap, centred on the line.
            let left = (lead + 8).rounded(.up)
            let top = (size.height - 28) / 2
            func at(_ x: CGFloat, _ y: CGFloat) throws -> [Int] {
                try Self.pixel(bitmap, x: left + x * 28 / 24, y: top + y * 28 / 24, scale: scale)
            }
            let ground = try Self.pixel(bitmap, x: 0.5, y: 0.5, scale: scale)
            let swatches = ImageRenderer(content: Self.swatches(palette))
            swatches.scale = scale
            let (ink, _, _) = try Self.references(NSBitmapImageRep(cgImage: try XCTUnwrap(swatches.cgImage)), scale: scale)
            Self.assertClose(try at(12, 7.4), ink, 3, "the coil's front segment in the ink")
            for (x, y) in [(1.0, 1.0), (23.0, 1.0), (1.0, 23.0), (23.0, 23.0)] {
                Self.assertClose(try at(x, y), ground, 1, "no tile at \(x), \(y)")
            }
        }
    }

    func testTheWordmarkSetsItsStrongPartBoldAndTheRestRegular() throws {
        let wordmark = WordmarkView(strong: "Over", rest: "coil")
        let renderer = ImageRenderer(content: BrandWordmark(wordmark: wordmark, size: 15, color: .black))
        renderer.scale = 1
        let drawn = try XCTUnwrap(renderer.cgImage)
        // Its width is the bold "Over" and the regular "coil" side by side, each letter tracked
        // -0.3, so it is wider than the name all in the regular face.
        func width(_ text: String, _ weight: Font.Weight) -> CGFloat {
            NSAttributedString(string: text, attributes: [.font: EngineFont.nsFont(15, weight), .kern: -0.3]).size().width
        }
        let expected = width("Over", .bold) + width("coil", .regular)
        XCTAssertEqual(CGFloat(drawn.width), expected, accuracy: 2)
        XCTAssertGreaterThan(expected, width("Overcoil", .regular) + 1)
    }

    func testNoSourceSpellsTheWordmark() throws {
        let sources = URL(fileURLWithPath: #filePath)
            .deletingLastPathComponent()
            .deletingLastPathComponent()
            .deletingLastPathComponent()
            .appendingPathComponent("Sources/OvercoilShell")
        let files = try FileManager.default.contentsOfDirectory(at: sources, includingPropertiesForKeys: nil)
            .filter { $0.pathExtension == "swift" }
        XCTAssertFalse(files.isEmpty)
        for file in files {
            let text = try String(contentsOf: file, encoding: .utf8)
            for word in ["\"Over\"", "\"coil\""] {
                XCTAssertFalse(text.contains(word), "\(file.lastPathComponent) spells \(word)")
            }
        }
    }
}
