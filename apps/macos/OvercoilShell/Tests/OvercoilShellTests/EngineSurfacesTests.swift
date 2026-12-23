// The engine app's menu, icon, decision window, stop question and setup window: the glyphs' path
// data read as the canvas writes it, setup's window title and close action, the palettes' text contrast in both appearances, the icon's marks in its
// template image, the coil's flow while anything runs and its still frame under Reduce Motion, the label drawing the current icon's image and the flow's frame through every new snapshot, the diff's words for a screen reader, the appearance the settings file names,
// a window taking the keyboard only when the core's effect raises it, the window whose press
// asked for Touch ID taking it back once the dialog answers, no window hiding when the app
// deactivates, the windows following the snapshot a secret's hand-off leaves, the menu closing only after
// the window a row opened came forward, and, without a runtime, the
// menu saying why, the decision window and the stop question closed, a secret handed to the core
// only while a page's field holds one, the menu's focus ended each time its panel opens or closes,
// and no window opened.

import AppKit
import Combine
import OvercoilCore
@testable import OvercoilShell
import SwiftUI
import XCTest

final class EngineSurfacesTests: ShellTestCase {
    // MARK: Glyphs

    func testGlyphPathDataIsReadAsTheCanvasWritesIt() {
        // An absolute arc, relative curves and lines, and a close: every drawing of every glyph,
        // Wonder's 16 and 20 point ones and the 24 point fingerprint and spring, stays on its grid.
        for glyph in EngineGlyph.allCases {
            for drawing in [glyph.drawing, glyph.large].compactMap({ $0 }) {
                for part in drawing.parts {
                    let box = GlyphPath.parse(part.data).boundingRect
                    XCTAssertFalse(box.isNull, "\(glyph) draws something")
                    XCTAssertGreaterThan(box.width + box.height, 0, "\(glyph) draws something")
                    XCTAssertGreaterThanOrEqual(box.minX, -0.5, "\(glyph) stays on its grid")
                    XCTAssertLessThanOrEqual(box.maxX, drawing.grid + 0.5, "\(glyph) stays on its grid")
                    XCTAssertGreaterThanOrEqual(box.minY, -0.5, "\(glyph) stays on its grid")
                    XCTAssertLessThanOrEqual(box.maxY, drawing.grid + 0.5, "\(glyph) stays on its grid")
                }
            }
        }
        // The Overcoil glyph is the spring as one line, stroked 2.4: 14 across between its turns'
        // ends, from the top turn's crest to the last turn's end at 19.9.
        XCTAssertEqual(EngineGlyph.overcoil.parts.count, 1)
        XCTAssertEqual(EngineGlyph.overcoil.parts[0].lineWidth, 2.4)
        XCTAssertFalse(EngineGlyph.overcoil.parts[0].filled)
        let spring = GlyphPath.parse(EngineGlyph.overcoil.parts[0].data).boundingRect
        XCTAssertEqual(spring.minX, 5, accuracy: 0.01)
        XCTAssertEqual(spring.maxX, 19, accuracy: 0.01)
        XCTAssertEqual(spring.maxY, 19.9, accuracy: 0.01)
        XCTAssertEqual(spring.minY, 4.225, accuracy: 0.01)
        // A relative line after a move, written without a command, is a line.
        let line = GlyphPath.parse("M2 2 3 3").boundingRect
        XCTAssertEqual(line, CGRect(x: 2, y: 2, width: 1, height: 1))
    }

    // MARK: Colors

    /// The contrast ratio of two colors, as WCAG counts it.
    static func contrast(_ first: Color, _ second: Color) -> Double {
        func luminance(_ color: Color) -> Double {
            let rgb = NSColor(color).usingColorSpace(.sRGB) ?? .black
            func channel(_ value: CGFloat) -> Double {
                let value = Double(value)
                return value <= 0.03928 ? value / 12.92 : pow((value + 0.055) / 1.055, 2.4)
            }
            return 0.2126 * channel(rgb.redComponent) + 0.7152 * channel(rgb.greenComponent)
                + 0.0722 * channel(rgb.blueComponent)
        }
        let (a, b) = (luminance(first), luminance(second))
        return (max(a, b) + 0.05) / (min(a, b) + 0.05)
    }

    /// `color` laid over `ground`, as a translucent fill draws: the dark badges' fills are the
    /// tones at a sixth or so of their strength.
    static func over(_ color: Color, _ ground: Color) -> Color {
        let top = NSColor(color).usingColorSpace(.sRGB) ?? .black
        let bottom = NSColor(ground).usingColorSpace(.sRGB) ?? .black
        let alpha = top.alphaComponent
        func mix(_ a: CGFloat, _ b: CGFloat) -> Double { Double(a * alpha + b * (1 - alpha)) }
        return Color(
            red: mix(top.redComponent, bottom.redComponent),
            green: mix(top.greenComponent, bottom.greenComponent),
            blue: mix(top.blueComponent, bottom.blueComponent)
        )
    }

    func testEveryTextRoleReadsOnItsSurfaceInBothAppearances() {
        for palette in [EnginePalette.light, .dark] {
            for surface in [palette.canvas, palette.surface, palette.inset] {
                for ink in [palette.ink, palette.body, palette.muted, palette.ok, palette.warn, palette.danger] {
                    XCTAssertGreaterThanOrEqual(Self.contrast(ink, surface), 4.5)
                }
            }
            XCTAssertGreaterThanOrEqual(Self.contrast(palette.ink, palette.raised), 4.5)
            XCTAssertGreaterThanOrEqual(Self.contrast(palette.muted, palette.raised), 4.5)
            XCTAssertGreaterThanOrEqual(Self.contrast(palette.actionText, palette.action), 4.5)
            XCTAssertGreaterThanOrEqual(Self.contrast(palette.onDanger, palette.dangerFill), 4.5)
            for (ink, fill) in [(palette.ok, palette.okBg), (palette.warn, palette.warnBg), (palette.danger, palette.dangerBg)] {
                XCTAssertGreaterThanOrEqual(Self.contrast(ink, Self.over(fill, palette.surface)), 4.5)
            }
        }
        XCTAssertNotEqual(EnginePalette.light, EnginePalette.dark)
        XCTAssertEqual(EnginePalette.of(.dark), .dark)
        XCTAssertEqual(EnginePalette.of(.light), .light)
    }

    /// Every word is set in the Inter faces the bundle carries, by weight: the canvas's 400, 500
    /// and 600, a lighter weight in the regular face and a heavier one in the semibold.
    func testTheWordsAreSetInTheBundlesInterFaces() {
        XCTAssertTrue(EngineFont.register(directory: Self.fonts), "the repository carries every face")
        for face in EngineFont.faces {
            XCTAssertEqual(NSFont(name: face, size: 13)?.familyName, EngineFont.family)
        }
        XCTAssertEqual(EngineFont.face(.regular), "Inter-Regular")
        XCTAssertEqual(EngineFont.face(.light), "Inter-Regular")
        XCTAssertEqual(EngineFont.face(.medium), "Inter-Medium")
        XCTAssertEqual(EngineFont.face(.semibold), "Inter-SemiBold")
        XCTAssertEqual(EngineFont.face(.bold), "Inter-Bold")
        XCTAssertEqual(EngineFont.face(.heavy), "Inter-Bold")
        XCTAssertEqual(EngineFont.nsFont(15, .bold).fontName, "Inter-Bold")
        XCTAssertEqual(EngineFont.nsFont(13, .medium).fontName, "Inter-Medium")
        XCTAssertTrue(EngineFont.nsMono(12).isFixedPitch, "quoted data keeps the system's monospaced face")
    }

    func testTheSettingsFilesAppearanceIsTheOneAppKitDraws() {
        XCTAssertEqual(EngineAppearance.name(.light), .aqua)
        XCTAssertEqual(EngineAppearance.name(.dark), .darkAqua)
        XCTAssertNil(EngineAppearance.name(.system))
        XCTAssertNil(EngineAppearance.name(nil), "before the runtime says, the Mac's own")
    }

    // MARK: The icon

    func testTheIconIsOneTemplateImageOfOneSizeWhoseMarksChangeIt() {
        let idle = MenuIconView(running: false, needsYou: false, label: "Overcoil")
        let running = MenuIconView(running: true, needsYou: false, label: "Overcoil, 2 running")
        let waiting = MenuIconView(running: false, needsYou: true, label: "Overcoil, 1 need you")
        let both = MenuIconView(running: true, needsYou: true, label: "Overcoil, 1 need you, 2 running")
        // The 16 point glyph with the badge's reach, 1 across and 2 down, kept on both sides, in
        // every state and every frame of the flow: no number widens it.
        for icon in [idle, running, waiting, both] {
            XCTAssertTrue(EngineIconImage.image(icon).isTemplate)
            XCTAssertEqual(EngineIconImage.image(icon).size, NSSize(width: 18, height: 20))
        }
        for icon in [running, both] {
            for frame in EngineIconImage.frames(icon) {
                XCTAssertTrue(frame.isTemplate)
                XCTAssertEqual(frame.size, NSSize(width: 18, height: 20))
            }
        }
        XCTAssertEqual(EngineIconImage.frames(running).count, 54, "30 frames a second over a loop of 1.8")
        XCTAssertNotEqual(
            EngineIconImage.image(waiting).tiffRepresentation,
            EngineIconImage.image(idle).tiffRepresentation,
            "the badge is part of the image"
        )
    }

    /// Every image the menu bar is handed carries a bitmap drawn at 1x and one at 2x, so a
    /// Retina menu bar draws its own pixels and never a 1x bitmap scaled up; and the same marks
    /// get the same image object whatever the icon says.
    @MainActor
    func testEveryIconImageIsDrawnAheadAtEachDensityAndMadeOnce() {
        let idle = MenuIconView(running: false, needsYou: false, label: "Overcoil")
        let running = MenuIconView(running: true, needsYou: false, label: "Overcoil, 2 running")
        let waiting = MenuIconView(running: false, needsYou: true, label: "Overcoil, 1 need you")
        let both = MenuIconView(running: true, needsYou: true, label: "Overcoil, 1 need you, 2 running")
        var images = [idle, running, waiting, both].map(EngineIconImage.image)
        images += EngineIconImage.frames(running) + EngineIconImage.frames(both)
        for (index, image) in images.enumerated() {
            XCTAssertTrue(image.isTemplate)
            let bitmaps = image.representations.compactMap { $0 as? NSBitmapImageRep }
            XCTAssertEqual(bitmaps.count, image.representations.count, "image \(index) holds only bitmaps")
            XCTAssertEqual(bitmaps.map { [$0.pixelsWide, $0.pixelsHigh] }, [[18, 20], [36, 40]], "image \(index): 1x and 2x")
            XCTAssertEqual(bitmaps.map(\.size), [EngineIconImage.size, EngineIconImage.size])
        }
        XCTAssertEqual(EngineIconImage.scales, [1, 2])

        XCTAssertTrue(EngineIconImage.image(running) === EngineIconImage.image(MenuIconView(running: true, needsYou: false, label: "Overcoil, 1 running")))
        XCTAssertTrue(EngineIconImage.image(idle) === EngineIconImage.image(idle))
        XCTAssertFalse(EngineIconImage.image(idle) === EngineIconImage.image(waiting))
        let again = EngineIconImage.frames(MenuIconView(running: true, needsYou: false, label: "Overcoil, 3 running"))
        XCTAssertTrue(zip(again, EngineIconImage.frames(running)).allSatisfy { $0 === $1 }, "one loop, drawn once")
        XCTAssertTrue(EngineIconLabel(icon: running) == EngineIconLabel(icon: running))
        XCTAssertFalse(EngineIconLabel(icon: running) == EngineIconLabel(icon: both))
        let follower = EngineIconFollower(holders: { [] }, ticker: ManualTicker(), reducesMotion: { false })
        XCTAssertTrue(EngineIconLabel(icon: running, follower: follower) == EngineIconLabel(icon: running, follower: follower))
        XCTAssertFalse(EngineIconLabel(icon: running, follower: follower) == EngineIconLabel(icon: running))
    }

    /// The coil sits at the image's middle in every state and every frame, with the badge or
    /// without, so macOS, which centres the whole image in the menu bar's highlight, centres the
    /// coil; the badge alone sits off the middle, 1 past the glyph's end and 2 above its top.
    func testTheCoilIsCentredInTheIconInEveryState() throws {
        let idle = MenuIconView(running: false, needsYou: false, label: "Overcoil")
        let running = MenuIconView(running: true, needsYou: false, label: "Overcoil, 2 running")
        let waiting = MenuIconView(running: false, needsYou: true, label: "Overcoil, 1 need you")
        let both = MenuIconView(running: true, needsYou: true, label: "Overcoil, 1 need you, 2 running")
        let size = EngineIconImage.size
        let glyph = NSRect(origin: EngineIconImage.glyphOrigin, size: NSSize(width: 16, height: 16))
        XCTAssertEqual(glyph.midX, size.width / 2, "the glyph's square is the image's middle across")
        XCTAssertEqual(glyph.midY, size.height / 2, "and down")
        let badge = EngineIconImage.badgeRect
        XCTAssertEqual(badge.size, NSSize(width: 8, height: 8))
        XCTAssertEqual(badge.maxX, glyph.maxX + 1, "the badge reaches 1 past the glyph's end")
        XCTAssertEqual(badge.minY, glyph.minY - 2, "and 2 above its top")
        XCTAssertEqual(badge.maxX, size.width, "at the image's right edge")
        XCTAssertEqual(badge.minY, 0, "and its top")

        // Every image without the badge, and its twin with it, which is the same image outside
        // the badge's square: the badge takes nothing from the coil around it.
        var pairs = [(EngineIconImage.image(idle), EngineIconImage.image(waiting))]
        pairs += zip(EngineIconImage.frames(running), EngineIconImage.frames(both)).map { ($0, $1) }
        // At 2x, the pixels of the badge's square.
        let inBadge = { (x: Int, y: Int) in
            badge.contains(NSPoint(x: (CGFloat(x) + 0.5) / 2, y: (CGFloat(y) + 0.5) / 2))
        }
        for (index, (plain, badged)) in pairs.enumerated() {
            let coil = try alphas(plain)
            let marked = try alphas(badged)
            var minX = Int.max, maxX = Int.min, minY = Int.max, maxY = Int.min
            for (y, row) in coil.enumerated() {
                for (x, alpha) in row.enumerated() {
                    if !inBadge(x, y) {
                        XCTAssertEqual(marked[y][x], alpha, "image \(index), pixel \(x), \(y): the badge leaves the coil be")
                    }
                    guard alpha > 0 else { continue }
                    minX = min(minX, x)
                    maxX = max(maxX, x)
                    minY = min(minY, y)
                    maxY = max(maxY, y)
                }
            }
            XCTAssertLessThan(minX, maxX, "image \(index) draws the coil")
            // The coil's drawn bounds, in points, centred within half a point.
            let midX = CGFloat(minX + maxX + 1) / 4
            let midY = CGFloat(minY + maxY + 1) / 4
            XCTAssertEqual(midX, size.width / 2, accuracy: 0.5, "image \(index): the coil is centred across")
            XCTAssertEqual(midY, size.height / 2, accuracy: 0.5, "image \(index): the coil is centred down")
        }
    }

    /// The alpha of each pixel of `image` drawn at 2x, row by row from its top.
    func alphas(_ image: NSImage) throws -> [[UInt8]] {
        let rep = try XCTUnwrap(NSBitmapImageRep(
            bitmapDataPlanes: nil, pixelsWide: Int(image.size.width * 2), pixelsHigh: Int(image.size.height * 2),
            bitsPerSample: 8, samplesPerPixel: 4, hasAlpha: true, isPlanar: false,
            colorSpaceName: .deviceRGB, bytesPerRow: 0, bitsPerPixel: 0
        ))
        rep.size = image.size
        NSGraphicsContext.saveGraphicsState()
        NSGraphicsContext.current = NSGraphicsContext(bitmapImageRep: rep)
        image.draw(in: NSRect(origin: .zero, size: image.size))
        NSGraphicsContext.restoreGraphicsState()
        return (0..<rep.pixelsHigh).map { y in
            (0..<rep.pixelsWide).map { x in UInt8(((rep.colorAt(x: x, y: y)?.alphaComponent ?? 0) * 255).rounded()) }
        }
    }

    /// The flowing coil is the coil at 30% with a solid segment a third of its length on it: each
    /// frame puts the segment further along, none is the solid coil, the still frame is the
    /// artboard's at a third of the way, and the badge stays on every frame while anything waits.
    func testTheFlowingCoilsSegmentMovesAlongTheDimmedCoil() throws {
        let idle = MenuIconView(running: false, needsYou: false, label: "Overcoil")
        let running = MenuIconView(running: true, needsYou: false, label: "Overcoil, 1 running")
        let both = MenuIconView(running: true, needsYou: true, label: "Overcoil, 1 need you, 1 running")
        // The canvas's three frames: dash offsets 0, -33 and -66 on a path of 100.
        let frames = try [0, 0.33, 0.66].map { try alphas(EngineIconImage.image(running, phase: $0)) }
        let solid = try alphas(EngineIconImage.image(idle))
        XCTAssertNotEqual(frames[0], frames[1])
        XCTAssertNotEqual(frames[1], frames[2])
        XCTAssertNotEqual(frames[0], frames[2])
        let ink = { (alphas: [[UInt8]]) in Double(alphas.joined().map(Int.init).reduce(0, +)) }
        for frame in frames {
            XCTAssertNotEqual(frame, solid, "a flowing frame is never the solid coil")
            // The dimmed coil with a third of it solid: about half the solid coil's ink, as
            // 0.3 + 0.7 x 0.34 is, and some of it at full strength.
            let share = ink(frame) / ink(solid)
            XCTAssertGreaterThan(share, 0.4)
            XCTAssertLessThan(share, 0.7)
            XCTAssertEqual(frame.joined().max(), 255, "the segment is solid")
            XCTAssertTrue(frame.joined().contains { (70...82).contains($0) }, "the rest of the coil is at 30%")
        }
        XCTAssertEqual(try alphas(EngineIconImage.image(running)), frames[1], "the still frame is the artboard's")
        XCTAssertEqual(try alphas(EngineIconImage.frames(running)[0]), frames[0])

        // The badge's middle, at 14 across and 4 down: drawn on every frame while anything waits.
        let badge = (x: 28, y: 8)
        for frame in EngineIconImage.frames(both) {
            XCTAssertEqual(try alphas(frame)[badge.y][badge.x], 255)
        }
        XCTAssertEqual(frames[1][badge.y][badge.x], 0)
    }

    /// The segment's pieces on the coil and the frame the flow is at, from the time it has run.
    func testTheFlowsSegmentAndFrameFollowItsPhaseAndClock() {
        XCTAssertEqual(EngineIconImage.pieces(phase: 0), [0...0.34])
        XCTAssertEqual(EngineIconImage.pieces(phase: 0.66), [0.66...1])
        // Past the coil's end the segment goes on from its start, as a dash on a path of 100 does.
        let wrapped = EngineIconImage.pieces(phase: 0.8)
        XCTAssertEqual(wrapped.count, 2)
        XCTAssertEqual(wrapped[0], 0.8...1)
        XCTAssertEqual(wrapped[1].lowerBound, 0)
        XCTAssertEqual(wrapped[1].upperBound, 0.14, accuracy: 0.0001)
        XCTAssertEqual(EngineIconImage.pieces(phase: 1.25), EngineIconImage.pieces(phase: 0.25))

        XCTAssertEqual(EngineIconImage.framesPerSecond, 30)
        XCTAssertEqual(EngineIconImage.frameInterval, 1.0 / 30, accuracy: 0.000001)
        XCTAssertEqual(EngineIconImage.frameIndex(elapsed: -1), 0)
        XCTAssertEqual(EngineIconImage.frameIndex(elapsed: 0), 0)
        let interval = EngineIconImage.frameInterval
        XCTAssertEqual(EngineIconImage.tickLead, 0.125)
        XCTAssertEqual(EngineIconImage.frameIndex(elapsed: 0.86 * interval), 0, "more than an eighth of a frame early")
        XCTAssertEqual(EngineIconImage.frameIndex(elapsed: 0.89 * interval), 1, "an eighth of a frame early counts")
        XCTAssertEqual(EngineIconImage.frameIndex(elapsed: 1.86 * interval), 1, "late, the frame under way")
        XCTAssertEqual(EngineIconImage.frameIndex(elapsed: 0.4), 12)
        XCTAssertEqual(EngineIconImage.frameIndex(elapsed: 1.77), 53)
        XCTAssertEqual(EngineIconImage.frameIndex(elapsed: 1.8), 0, "one loop takes 1.8 seconds")
        XCTAssertEqual(EngineIconImage.frameIndex(elapsed: 2.7), 27)
    }

    /// Ticks of a display's refresh land a little early or late; each one still puts its own
    /// frame, so a steady display shows every frame once, in order, for as long as the next.
    /// Every other tick is early by `early` of a frame and the rest late by `late`.
    func testEveryFrameComesOnceInOrderOnASteadyTick() {
        let interval = EngineIconImage.frameInterval
        let ticks = 3 * EngineIconImage.frameCount
        for (early, late) in [(0.0, 0.0), (0.03, 0.03), (0.1, 0.1), (0.1, 0.8)] {
            let shown = (0..<ticks).map { tick in
                EngineIconImage.frameIndex(elapsed: (Double(tick) + (tick.isMultiple(of: 2) ? late : -early)) * interval)
            }
            XCTAssertEqual(shown.dropFirst(), (1..<ticks).map { $0 % EngineIconImage.frameCount }[...],
                           "ticks up to \(early) of a frame early and \(late) late")
        }
    }

    /// The frames a follower puts on a display link ticking at `refresh` Hz, each tick off its
    /// refresh by up to a millisecond either way, over two loops.
    @MainActor
    private func framesOnADisplay(at refresh: Double) -> [Int] {
        let running = MenuIconView(running: true, needsYou: false, label: "Overcoil, 1 running")
        let holder = IconHolder()
        let ticker = ManualTicker()
        let follower = EngineIconFollower(holders: { [holder] }, ticker: ticker, reducesMotion: { false })
        follower.follow(running)
        let jitter = [0.001, -0.001, -0.001, 0.001, 0.0005, -0.00025, 0, -0.001, 0.00075]
        let ticksPerFrame = Int((refresh / EngineIconImage.framesPerSecond).rounded())
        return (0..<(2 * EngineIconImage.frameCount * ticksPerFrame)).map { tick in
            ticker.fire(at: 2_000 + Double(tick) / refresh + jitter[tick % jitter.count])
            return follower.frame
        }
    }

    /// How many ticks in a row each frame stayed up for, in the order they came.
    private func holds(_ frames: [Int]) -> [Int] {
        var holds: [Int] = []
        var last: Int?
        for frame in frames {
            if frame == last {
                holds[holds.count - 1] += 1
            } else {
                holds.append(1)
                last = frame
            }
        }
        return holds
    }

    /// A display link at a 60 Hz refresh, its ticks off by up to a millisecond, holds every
    /// frame for exactly two ticks, in order: no tick falls on a frame's boundary.
    @MainActor
    func testEveryFrameStaysUpTwoTicksAt60Hz() {
        let frames = framesOnADisplay(at: 60)
        XCTAssertEqual(holds(frames), Array(repeating: 2, count: 2 * EngineIconImage.frameCount))
        XCTAssertEqual(stride(from: 0, to: frames.count, by: 2).map { frames[$0] },
                       (0..<(2 * EngineIconImage.frameCount)).map { $0 % EngineIconImage.frameCount })
    }

    /// At a 120 Hz refresh, each frame stays up for exactly four ticks, in order.
    @MainActor
    func testEveryFrameStaysUpFourTicksAt120Hz() {
        let frames = framesOnADisplay(at: 120)
        XCTAssertEqual(holds(frames), Array(repeating: 4, count: 2 * EngineIconImage.frameCount))
        XCTAssertEqual(stride(from: 0, to: frames.count, by: 4).map { frames[$0] },
                       (0..<(2 * EngineIconImage.frameCount)).map { $0 % EngineIconImage.frameCount })
    }

    /// Stands in for the status item's button, recording the words put on it.
    @MainActor
    final class IconHolder: EngineIconHolding {
        var label: String?

        func accessibilityLabel() -> String? {
            label
        }

        func setAccessibilityLabel(_ accessibilityLabel: String?) {
            label = accessibilityLabel
        }
    }

    /// A display link ticking faster than the frames, as at a 60 Hz refresh, moves the flow on
    /// by at most one frame a tick and never back, and still takes 1.8 seconds a loop.
    func testFasterTicksStepOneFrameAtATime() {
        let refresh = 1.0 / 60
        let shown = (0...216).map { EngineIconImage.frameIndex(elapsed: Double($0) * refresh) }
        for (before, after) in zip(shown, shown.dropFirst()) {
            XCTAssertTrue([0, 1].contains((after - before + EngineIconImage.frameCount) % EngineIconImage.frameCount),
                          "\(before) to \(after)")
        }
        XCTAssertEqual(Set(shown).count, EngineIconImage.frameCount, "every frame is shown")
        XCTAssertEqual(shown[108], 0, "108 refreshes at 60 Hz are one loop")
        XCTAssertEqual(shown[216], 0)
    }

    /// Stands in for the flow's display link: it ticks only when a test fires it, at the time
    /// the test gives.
    @MainActor
    final class ManualTicker: EngineTicking {
        private var tick: (@MainActor (TimeInterval) -> Void)?
        private(set) var rate: Double?
        private(set) var starts = 0

        var isRunning: Bool { tick != nil }

        func start(rate: Double, _ tick: @escaping @MainActor (TimeInterval) -> Void) {
            self.rate = rate
            self.tick = tick
            starts += 1
        }

        func stop() {
            tick = nil
        }

        func fire(at time: TimeInterval) {
            tick?(time)
        }
    }

    /// Counts the follower's publications, each one the menu bar extra putting the label's image
    /// on the status item's button.
    @MainActor
    final class Publications {
        private var watching: AnyCancellable?
        private(set) var count = 0

        init(_ follower: EngineIconFollower) {
            watching = follower.objectWillChange.sink { [weak self] _ in self?.count += 1 }
        }
    }

    /// While anything runs the follower turns the coil's frames on its display link, each tick
    /// taking the frame due when it reaches the screen, counted from the flow's first tick, and
    /// the label drawing it; the link starts once, stops when nothing runs and when the icon
    /// leaves the menu bar, and the icon handed again between ticks keeps the frame the flow is
    /// at, never the still image.
    @MainActor
    func testTheCoilFlowsOnlyWhileAnythingRuns() {
        let idle = MenuIconView(running: false, needsYou: false, label: "Overcoil")
        let running = MenuIconView(running: true, needsYou: false, label: "Overcoil, 1 running")
        let both = MenuIconView(running: true, needsYou: true, label: "Overcoil, 1 need you, 1 running")
        let holder = IconHolder()
        let ticker = ManualTicker()
        let interval = EngineIconImage.frameInterval
        let follower = EngineIconFollower(holders: { [holder] }, ticker: ticker, reducesMotion: { false })
        let published = Publications(follower)

        follower.follow(idle)
        XCTAssertFalse(ticker.isRunning, "an idle icon does no work per frame")
        XCTAssertFalse(follower.isFlowing)

        follower.follow(running)
        XCTAssertTrue(follower.isFlowing)
        XCTAssertEqual(ticker.starts, 1)
        XCTAssertEqual(ticker.rate, 30)
        XCTAssertTrue(follower.image(for: running) === follower.image)
        XCTAssertTrue(follower.image === EngineIconImage.frames(running)[0])
        XCTAssertEqual(follower.image?.tiffRepresentation, EngineIconImage.image(running, phase: 0).tiffRepresentation)
        XCTAssertEqual(holder.label, running.label)

        // The first tick counts the loop from the frame it is at; four frames on, a little late,
        // the segment has moved on by four frames.
        ticker.fire(at: 100)
        XCTAssertEqual(follower.frame, 0)
        ticker.fire(at: 100 + 4 * interval + 0.004)
        XCTAssertEqual(follower.frame, 4)
        XCTAssertEqual(follower.image(for: running).tiffRepresentation, EngineIconImage.image(running, phase: 4.0 / 54).tiffRepresentation)
        let frame = follower.image
        let publications = published.count

        // The store's timer hands the same icon again between ticks: nothing changes, and the
        // label draws the frame, not the still image.
        follower.follow(running)
        XCTAssertTrue(follower.image === frame)
        XCTAssertEqual(published.count, publications, "nothing new for the menu bar extra to put")
        XCTAssertEqual(ticker.starts, 1, "the flow keeps its link")
        XCTAssertTrue(follower.image(for: running) === frame)
        XCTAssertFalse(follower.image(for: running) === EngineIconImage.image(running))

        // Something starts waiting: the badge joins the flow, which carries on where it was.
        ticker.fire(at: 100 + 13 * interval)
        follower.follow(both)
        XCTAssertTrue(ticker.isRunning)
        XCTAssertEqual(ticker.starts, 1)
        XCTAssertEqual(follower.frame, 13)
        XCTAssertEqual(follower.image(for: both).tiffRepresentation, EngineIconImage.image(both, phase: 13.0 / 54).tiffRepresentation)
        XCTAssertEqual(holder.label, both.label)

        // Nothing runs any more: the solid coil, and the link stops.
        follower.follow(idle)
        XCTAssertFalse(ticker.isRunning)
        XCTAssertEqual(follower.image(for: idle).tiffRepresentation, EngineIconImage.image(idle).tiffRepresentation)
        XCTAssertEqual(holder.label, idle.label)

        // Out of the menu bar while a run goes on: the flow, started again from its first frame,
        // stops with it.
        follower.follow(running)
        XCTAssertTrue(ticker.isRunning)
        XCTAssertEqual(ticker.starts, 2)
        XCTAssertEqual(follower.frame, 0)
        follower.follow(nil)
        XCTAssertFalse(ticker.isRunning)
        XCTAssertNil(follower.image)
    }

    /// A steady display link has the label draw a new image per tick, the loop's frames in
    /// order, each published once, and one loop takes 1.8 seconds; a tick that comes late skips
    /// to the frame due, so the loop keeps its period.
    @MainActor
    func testEachTickPutsTheNextFrameOnce() {
        let running = MenuIconView(running: true, needsYou: false, label: "Overcoil, 1 running")
        let ticker = ManualTicker()
        let interval = EngineIconImage.frameInterval
        let follower = EngineIconFollower(holders: { [] }, ticker: ticker, reducesMotion: { false })
        let published = Publications(follower)
        follower.follow(running)
        let frames = EngineIconImage.frames(running)
        let start: TimeInterval = 5_000
        ticker.fire(at: start)
        let publications = published.count
        for tick in 1...(2 * EngineIconImage.frameCount) {
            ticker.fire(at: start + Double(tick) * interval)
            XCTAssertTrue(follower.image(for: running) === frames[tick % EngineIconImage.frameCount], "tick \(tick)")
        }
        XCTAssertEqual(published.count - publications, 2 * EngineIconImage.frameCount, "one image a tick, none twice")
        XCTAssertEqual(Double(EngineIconImage.frameCount) * interval, 1.8, accuracy: 0.000001)

        // The main thread was held up for three frames: the next tick puts the frame due.
        ticker.fire(at: start + 1.8 * 2 + 0.1 + interval)
        XCTAssertEqual(follower.frame, 4)
    }

    /// The core publishes a new snapshot every 2 seconds while anything runs, its runs' elapsed
    /// time moved on, and the store hands each one's icon to the follower between the display
    /// link's ticks, the words and the badge changing as they may. None of them moves the flow's
    /// phase: every tick still takes the next frame, counted from the flow's first tick, and the
    /// label draws that frame and never the still image the flow had before the walk found it
    /// stuttering.
    @MainActor
    func testANewSnapshotDuringARunKeepsTheFlowsPhase() {
        let icons = [
            MenuIconView(running: true, needsYou: false, label: "Overcoil, 1 running"),
            MenuIconView(running: true, needsYou: false, label: "Overcoil, 2 running"),
            MenuIconView(running: true, needsYou: true, label: "Overcoil, 1 need you, 2 running"),
        ]
        let ticker = ManualTicker()
        let interval = EngineIconImage.frameInterval
        let follower = EngineIconFollower(holders: { [] }, ticker: ticker, reducesMotion: { false })
        follower.follow(icons[0])
        let start: TimeInterval = 7_000
        ticker.fire(at: start)
        let started = follower.loopStarted
        var shown: [Int] = []
        for tick in 1...(3 * EngineIconImage.frameCount) {
            let icon = icons[(tick / 20) % icons.count]
            follower.follow(icon)
            XCTAssertEqual(follower.loopStarted, started, "a new snapshot leaves the count where it was")
            ticker.fire(at: start + Double(tick) * interval)
            follower.follow(icon)
            shown.append(follower.frame)
            XCTAssertTrue(follower.image(for: icon) === EngineIconImage.frames(icon)[follower.frame], "tick \(tick)")
            XCTAssertFalse(follower.image(for: icon) === EngineIconImage.image(icon), "tick \(tick): never the still image")
        }
        XCTAssertEqual(ticker.starts, 1, "the flow is never started again")
        XCTAssertEqual(shown, (1...(3 * EngineIconImage.frameCount)).map { $0 % EngineIconImage.frameCount },
                       "each tick one frame on, never back")
    }

    /// The menu bar extra puts the label's image on the status item's button after every change
    /// to the button and every published snapshot, so the label is what the menu bar shows: while
    /// the coil flows it draws the frame the flow is at, before and after a new snapshot's icon is
    /// handed over, and never the still image; without a follower it draws the still image.
    @MainActor
    func testTheMenuBarLabelDrawsTheFlowsFrame() throws {
        let running = MenuIconView(running: true, needsYou: false, label: "Overcoil, 1 running")
        let ticker = ManualTicker()
        let follower = EngineIconFollower(holders: { [] }, ticker: ticker, reducesMotion: { false })
        follower.follow(running)
        ticker.fire(at: 300)
        ticker.fire(at: 300 + 7 * EngineIconImage.frameInterval)
        XCTAssertEqual(follower.frame, 7)

        func pixels<Content: View>(_ view: Content) throws -> [UInt8] {
            let renderer = ImageRenderer(content: view)
            renderer.scale = 2
            return GlyphTests.rgba(try XCTUnwrap(renderer.cgImage))
        }
        let frame = try pixels(Image(nsImage: EngineIconImage.frames(running)[7]))
        let still = try pixels(Image(nsImage: EngineIconImage.image(running)))
        XCTAssertNotEqual(frame, still)
        XCTAssertEqual(try pixels(EngineIconLabel(icon: running, follower: follower)), frame)

        let next = MenuIconView(running: true, needsYou: false, label: "Overcoil, 2 running")
        follower.follow(next)
        XCTAssertEqual(try pixels(EngineIconLabel(icon: next, follower: follower)), frame, "a new snapshot keeps the frame")
        XCTAssertEqual(try pixels(EngineIconLabel(icon: next)), still, "with no follower, the still image")
        XCTAssertEqual(OffscreenRendererCount.windows(), 0)
    }

    /// The follower publishes only a new image: at a 120 Hz refresh a frame stays up for four
    /// ticks and is published once, and a hand-off of the same icon publishes nothing, so the
    /// menu bar extra puts an image on the button only for a new frame.
    @MainActor
    func testTheFollowerPublishesOnlyANewImage() {
        let running = MenuIconView(running: true, needsYou: false, label: "Overcoil, 1 running")
        let ticker = ManualTicker()
        let follower = EngineIconFollower(holders: { [] }, ticker: ticker, reducesMotion: { false })
        let published = Publications(follower)
        follower.follow(running)
        XCTAssertEqual(published.count, 1, "the first frame")
        let start: TimeInterval = 9_000
        let ticks = 4 * EngineIconImage.frameCount
        for tick in 0..<ticks {
            ticker.fire(at: start + Double(tick) / 120)
            follower.follow(running)
        }
        XCTAssertEqual(published.count, 1 + EngineIconImage.frameCount - 1, "each frame after the first once")
    }

    /// A label that changes while the marks stay reaches the button without a new image.
    @MainActor
    func testANewLabelReachesTheButtonWithTheSameImage() {
        let one = MenuIconView(running: false, needsYou: true, label: "Overcoil, 1 need you")
        let two = MenuIconView(running: false, needsYou: true, label: "Overcoil, 2 need you")
        let holder = IconHolder()
        let follower = EngineIconFollower(holders: { [holder] }, ticker: ManualTicker(), reducesMotion: { false })
        let published = Publications(follower)
        follower.follow(one)
        let publications = published.count
        follower.follow(two)
        XCTAssertEqual(published.count, publications, "the same image")
        XCTAssertTrue(follower.image(for: two) === EngineIconImage.image(one))
        XCTAssertEqual(holder.label, two.label)
    }

    /// With the Mac's Reduce Motion on, a run shows the still frame and nothing turns; turned on
    /// while the coil flows, the next tick stops the flow on the still frame.
    @MainActor
    func testReduceMotionShowsTheStillFrame() {
        let running = MenuIconView(running: true, needsYou: true, label: "Overcoil, 1 need you, 1 running")
        let ticker = ManualTicker()
        var reduced = true
        let follower = EngineIconFollower(holders: { [] }, ticker: ticker, reducesMotion: { reduced })
        let still = EngineIconImage.image(running, phase: EngineIconImage.stillPhase).tiffRepresentation

        follower.follow(running)
        XCTAssertFalse(ticker.isRunning)
        XCTAssertEqual(follower.image(for: running).tiffRepresentation, still)
        XCTAssertTrue(follower.image(for: running) === EngineIconImage.image(running))
        follower.follow(running)
        XCTAssertEqual(follower.image(for: running).tiffRepresentation, still, "one frame, whatever the time")

        reduced = false
        follower.follow(running)
        XCTAssertTrue(ticker.isRunning)
        ticker.fire(at: 10)
        reduced = true
        ticker.fire(at: 10.2)
        XCTAssertFalse(ticker.isRunning)
        XCTAssertEqual(follower.image(for: running).tiffRepresentation, still)
    }

    /// The flow's own clock runs between its start and its stop: the display link of a screen,
    /// or with none, the timer that stands in for it.
    @MainActor
    func testTheFlowsClockRunsUntilStopped() {
        for link in [EngineDisplayLink(), EngineDisplayLink(screen: { nil })] {
            XCTAssertFalse(link.isRunning)
            link.start(rate: 30) { _ in }
            XCTAssertTrue(link.isRunning)
            link.start(rate: 30) { _ in }
            XCTAssertTrue(link.isRunning, "a second start replaces the first")
            link.stop()
            XCTAssertFalse(link.isRunning)
        }
    }

    /// The label draws the image made for the icon the follower was last handed: the badge comes
    /// and goes with what waits, a hand-off of the icon already held publishes nothing, and an
    /// icon the follower was never handed, as before the first snapshot reaches it, gets its own
    /// still image and never another icon's.
    @MainActor
    func testTheStatusItemHoldsTheCurrentIconsImage() {
        let idle = MenuIconView(running: false, needsYou: false, label: "Overcoil")
        let waiting = MenuIconView(running: false, needsYou: true, label: "Overcoil, 1 need you")
        let holder = IconHolder()
        let follower = EngineIconFollower(holders: { [holder] })
        let published = Publications(follower)

        XCTAssertTrue(follower.image(for: waiting) === EngineIconImage.image(waiting), "nothing handed yet")
        follower.follow(waiting)
        XCTAssertTrue(follower.image(for: waiting) === follower.image)
        XCTAssertEqual(follower.image?.tiffRepresentation, EngineIconImage.image(waiting).tiffRepresentation)
        XCTAssertEqual(holder.label, waiting.label)

        // The decision resolved: the badge goes.
        follower.follow(idle)
        XCTAssertEqual(follower.image(for: idle).tiffRepresentation, EngineIconImage.image(idle).tiffRepresentation)
        XCTAssertNotEqual(follower.image(for: idle).tiffRepresentation, EngineIconImage.image(waiting).tiffRepresentation)
        XCTAssertEqual(holder.label, idle.label)
        XCTAssertEqual(published.count, 2)

        follower.follow(idle)
        XCTAssertEqual(published.count, 2, "an icon already held publishes nothing")

        // A label drawn for an icon with other marks than the one held draws its own.
        XCTAssertTrue(follower.image(for: waiting) === EngineIconImage.image(waiting))

        // Out of the menu bar: nothing is held, and the next icon is made afresh.
        follower.follow(nil)
        XCTAssertNil(follower.icon)
        XCTAssertNil(follower.image)
        XCTAssertTrue(follower.image(for: idle) === EngineIconImage.image(idle))
        XCTAssertTrue(EngineMenuPanel.statusItems().isEmpty, "a test puts nothing in the menu bar")
    }

    /// The store hands each new snapshot's icon to the follower its label draws, and hands it
    /// again on its timer's turn even when the snapshot didn't change, so the label draws the
    /// snapshot's icon and a label left on the button lasts one turn at most.
    @MainActor
    func testTheStoreKeepsTheStatusItemOnTheSnapshotsIcon() async throws {
        let support = FileManager.default.temporaryDirectory
            .appendingPathComponent("overcoil-menu-icon-\(getpid())-\(UUID().uuidString)")
        let store = ShellStore(application: try Application.open(support: support.path, uid: getuid()), effects: RecordingEffects())
        let holder = IconHolder()
        holder.label = "Overcoil, 1 need you"
        let follower = EngineIconFollower(holders: { [holder] })
        store.statusIcon = follower

        await store.perform(.refresh)
        let icon = try XCTUnwrap(store.state.menu?.icon, "the menu says why the runtime is away")
        XCTAssertFalse(icon.needsYou)
        XCTAssertTrue(EngineIconLabel(icon: icon, store: store) == EngineIconLabel(icon: icon, follower: follower),
                      "the app's label draws the store's follower")
        XCTAssertEqual(follower.image(for: icon).tiffRepresentation, EngineIconImage.image(icon).tiffRepresentation)
        XCTAssertEqual(holder.label, icon.label)

        holder.label = "Overcoil, 1 need you"
        await store.tick()
        XCTAssertEqual(store.state.menu?.icon, icon)
        XCTAssertEqual(follower.image(for: icon).tiffRepresentation, EngineIconImage.image(icon).tiffRepresentation)
        XCTAssertEqual(holder.label, icon.label, "the timer's turn puts the label back")
        XCTAssertEqual(OffscreenRendererCount.windows(), 0)
    }

    // MARK: The decision window

    func testADiffLineIsSaidAsRemovedOrAddedInTheCoresWords() {
        let diff = DecisionDiffLines(
            lines: [], removedLabel: "Removed", addedLabel: "Added", gapLabel: "Unchanged lines left out", palette: .light
        )
        let removed = CodeLine(number: 2, mark: .removed, text: "old", noted: false)
        let added = CodeLine(number: 2, mark: .added, text: "new", noted: false)
        let same = CodeLine(number: 1, mark: .same, text: "kept", noted: false)
        let gap = CodeLine(number: 5, mark: .gap, text: "\u{22ef}", noted: false)
        XCTAssertEqual(diff.announcement(removed), "Removed, old")
        XCTAssertEqual(diff.announcement(added), "Added, new")
        XCTAssertEqual(diff.announcement(same), "kept")
        XCTAssertEqual(diff.announcement(gap), "Unchanged lines left out")
        XCTAssertEqual(DecisionDiffLines.mark(removed), "-")
        XCTAssertEqual(DecisionDiffLines.mark(added), "+")
        XCTAssertEqual(DecisionDiffLines.mark(same), "")
        XCTAssertEqual(DecisionDiffLines.mark(gap), "")
        XCTAssertEqual(diff.fill(gap), .clear)
    }

    /// A changed flow's page draws each command it runs that changed too, with its diff, in the
    /// core's words, after the flow's own diff.
    /// A refused approval's box draws offscreen in both appearances, with and without its next
    /// step, led by Wonder's warning at 16 in the danger ink, and its button sends the core's
    /// action.
    @MainActor
    func testARefusalBoxDrawsAndSendsItsNextStep() throws {
        var sent: [Action] = []
        let next = RefusalActionView(label: "Open file", action: .openDecisionFile)
        for action in [next, nil] {
            let refused = RefusalBoxView(
                title: "It can\u{2019}t be approved yet",
                text: "Its schedule runs it with nobody there, but the step Pick the issues waits for you to answer, so it can only be started by hand. Remove the schedule or the waiting step from the file.",
                action: action
            )
            for palette in [EnginePalette.light, .dark] {
                let box = DecisionRefusalBox(refused: refused, palette: palette) { sent.append($0) }
                XCTAssertEqual(box.mark.glyph, .warning)
                XCTAssertEqual(box.mark.size, 16)
                XCTAssertEqual(box.mark.color, palette.danger)
                let renderer = ImageRenderer(content: box.frame(width: EngineMetrics.windowWidth - 48))
                renderer.scale = 1
                XCTAssertNotNil(renderer.cgImage)
            }
        }
        DecisionRefusalBox(refused: RefusalBoxView(title: "", text: "", action: next), palette: .light) {
            sent.append($0)
        }.send(next.action)
        XCTAssertEqual(sent.count, 1)
        guard case .openDecisionFile = sent.first else {
            return XCTFail("the box sends its next step's action: \(sent)")
        }
        XCTAssertEqual(OffscreenRendererCount.windows(), 0)
    }

    func testAChangedChildIsDrawnWithItsDiff() {
        let line = CodeLine(number: 4, mark: .added, text: "git worktree list", noted: false)
        let child = ChangedChildView(
            commandId: "6a1f0c2e-3b4d-4e5f-8a9b-0c1d2e3f4a12",
            label: "Also approves \u{201c}Prune worktrees\u{201d}", tag: "changed", diff: [line]
        )
        let drawn = DecisionChangedChild(
            child: child, removedLabel: "Removed", addedLabel: "Added", gapLabel: "Unchanged lines left out", palette: .light
        )
        XCTAssertEqual(drawn.child.label, "Also approves \u{201c}Prune worktrees\u{201d}")
        let lines = DecisionDiffLines(
            lines: child.diff, removedLabel: "Removed", addedLabel: "Added", gapLabel: "Unchanged lines left out", palette: .light
        )
        XCTAssertEqual(lines.announcement(line), "Added, git worktree list")
    }

    // MARK: Without a runtime

    @MainActor
    func testWithoutARuntimeTheMenuSaysWhyAndNoWindowOpens() async throws {
        let support = FileManager.default.temporaryDirectory
            .appendingPathComponent("overcoil-engine-surfaces-\(getpid())-\(UUID().uuidString)")
        let effects = RecordingEffects()
        let application = try Application.open(support: support.path, uid: getuid())
        let windows = RecordingWindows()
        let store = ShellStore(application: application, effects: effects, engineWindows: windows)
        await store.perform(.refresh)
        let menu = try XCTUnwrap(store.state.menu, "the menu says the runtime doesn't answer")
        let chip = try XCTUnwrap(menu.chip, "a runtime that doesn't answer has its chip")
        XCTAssertEqual(chip.tone, .failure)
        XCTAssertFalse(chip.help.isEmpty)
        XCTAssertTrue(menu.needsYou.isEmpty)
        XCTAssertNil(store.state.decisionWindow)
        XCTAssertNil(store.state.stopQuestion)
        XCTAssertEqual(windows.followed, 1, "the store hands each new snapshot to the windows")
        XCTAssertEqual(OffscreenRendererCount.windows(), 0)

        // An appearance option goes to the core, which can't write it without a runtime.
        let dark = try XCTUnwrap(menu.appearance.options.last)
        await store.perform(dark.action)
        XCTAssertNotNil(store.lastError)

        // With no Save a secret page showing, the core's request for the value is answered with
        // an empty value, which saves nothing.
        store.sendSecretField()
        await store.settled()
        XCTAssertNil(store.secretField)
    }

    // MARK: The menu's focus

    /// The menu's panel becoming key, as it opens, and resigning it, as it closes, each end the
    /// keyboard's place in the menu, on the turn after; another window's do not. The panel is a
    /// stand-in object, so no window is made.
    @MainActor
    func testTheMenuEndsItsFocusEachTimeItsPanelOpensOrCloses() async {
        var ended = 0
        let watcher = EngineMenuOpeningsView { ended += 1 }
        let panel = NSObject()
        let other = NSObject()
        watcher.watched = panel
        for name in EngineMenuOpeningsView.names {
            NotificationCenter.default.post(name: name, object: other)
        }
        NotificationCenter.default.post(name: NSWindow.didBecomeKeyNotification, object: panel)
        XCTAssertEqual(ended, 0, "the focus ends after AppKit restores the panel's first responder")
        await nextTurn()
        XCTAssertEqual(ended, 1, "opening the panel ends the focus, and another window's notice doesn't")
        NotificationCenter.default.post(name: NSWindow.didResignKeyNotification, object: panel)
        await nextTurn()
        XCTAssertEqual(ended, 2, "closing the panel ends the focus")
        watcher.watched = nil
        NotificationCenter.default.post(name: NSWindow.didResignKeyNotification, object: panel)
        await nextTurn()
        XCTAssertEqual(ended, 2, "a view out of its panel watches nothing")
        XCTAssertEqual(OffscreenRendererCount.windows(), 0)
    }

    // MARK: The menu closing

    /// The core's `closeMenu` closes the panel the menu is drawn in, once; with no status item
    /// presenting it through a session, the panel itself closes. The panel is a stand-in, so no
    /// window is made, and a panel that isn't showing, or none, closes nothing.
    @MainActor
    func testTheCoresCloseMenuClosesThePanelTheMenuIsDrawnIn() throws {
        final class Panel: EngineMenuPanelClosing {
            var isVisible = true
            var closed = 0
            func close() {
                closed += 1
                isVisible = false
            }
        }
        let panel = Panel()
        EngineMenuPanel.shown = panel
        defer { EngineMenuPanel.shown = nil }
        XCTAssertTrue(EngineMenuPanel.statusItems().isEmpty, "a test puts nothing in the menu bar")
        let support = FileManager.default.temporaryDirectory
            .appendingPathComponent("overcoil-menu-closing-\(getpid())-\(UUID().uuidString)")
        let store = ShellStore(application: try Application.open(support: support.path, uid: getuid()))
        SystemEffects().perform(.closeMenu, store: store)
        XCTAssertEqual(panel.closed, 1)
        EngineMenuPanel.close(panel, statusItems: [])
        XCTAssertEqual(panel.closed, 1, "a panel that isn't showing is left alone")
        EngineMenuPanel.close(nil, statusItems: [])
        XCTAssertEqual(panel.closed, 1, "no panel, nothing closes")
        XCTAssertEqual(OffscreenRendererCount.windows(), 0)
    }

    /// The core's `closeMenu` is performed after the windows follow the snapshot, and every other
    /// effect before them in the core's order, the settings file's `openPath` included.
    func testTheMenuClosesAfterTheWindowsAndEveryOtherEffectBeforeThem() {
        let effects: [Effect] = [
            .closeMenu, .raiseWindow(window: .commands), .copyText(text: "details", request: nil), .openPath(path: "/tmp/overcoil.yaml"),
        ]
        let split = ShellStore.aroundWindows(effects)
        XCTAssertEqual(split.before, [.raiseWindow(window: .commands), .copyText(text: "details", request: nil), .openPath(path: "/tmp/overcoil.yaml")])
        XCTAssertEqual(split.after, [.closeMenu])
        let inPlace: [Effect] = [.findFixTargets, .raiseWindow(window: .result)]
        XCTAssertEqual(ShellStore.aroundWindows(inPlace).before, inPlace)
        XCTAssertEqual(ShellStore.aroundWindows(inPlace).after, [], "a row that acts in place leaves the menu open")
        XCTAssertEqual(ShellStore.aroundWindows([]).before, [])
    }

    /// For every window a menu row opens, the window comes forward with the keyboard while the
    /// menu's panel still shows and holds the keyboard, and the panel closes after, once. macOS
    /// activates the app for the window only while the panel holds the keyboard, so a menu that
    /// closed first left the window behind the app the person was in. The panel is a stand-in
    /// closed through `SystemEffects`, the window follower records what it would raise, and no
    /// window is made.
    @MainActor
    func testEachWindowAMenuRowOpensComesForwardBeforeTheMenuCloses() throws {
        let journal = Journal()
        let panel = JournalingPanel(journal: journal)
        EngineMenuPanel.shown = panel
        defer { EngineMenuPanel.shown = nil }
        XCTAssertTrue(EngineMenuPanel.statusItems().isEmpty, "a test puts nothing in the menu bar")
        let support = FileManager.default.temporaryDirectory
            .appendingPathComponent("overcoil-menu-raising-\(getpid())-\(UUID().uuidString)")
        let application = try Application.open(support: support.path, uid: getuid())
        let windows = JournalingWindows(journal: journal, panel: panel)
        let store = ShellStore(application: application, effects: MenuClosingEffects(journal: journal), engineWindows: windows)
        XCTAssertEqual(EngineSurface.all.count, 9)
        for surface in EngineSurface.all {
            journal.entries = []
            panel.isVisible = true
            panel.closed = 0
            // The snapshot a menu row's action leaves, in the core's own JSON and in the core's
            // order: the menu closing, then the window raised.
            var json = try XCTUnwrap(JSONSerialization.jsonObject(with: Data(application.stateJson().utf8)) as? [String: Any])
            json["effects"] = [["kind": "close_menu"], ["kind": "raise_window", "window": Self.name(of: surface.window)]]
            let snapshot = try stateFromJson(json: String(decoding: JSONSerialization.data(withJSONObject: json), as: UTF8.self))
            XCTAssertEqual(snapshot.effects, [.closeMenu, .raiseWindow(window: surface.window)])
            store.follow(snapshot)
            XCTAssertEqual(
                journal.entries,
                ["raised \(surface.key) with the menu showing", "close effect", "panel closed"],
                "\(surface.key) comes forward with the keyboard before the menu closes"
            )
            XCTAssertEqual(panel.closed, 1, "\(surface.key): the menu closes once")
        }
        XCTAssertEqual(OffscreenRendererCount.windows(), 0)
    }

    /// The core's JSON name for a window.
    private static func name(of window: AppWindow) -> String {
        switch window {
        case .decisions: "decisions"
        case .setup: "setup"
        case .result: "result"
        case .secrets: "secrets"
        case .schedules: "schedules"
        case .commands: "commands"
        case .connections: "connections"
        case .stopQuestion: "stop_question"
        case .moveQuestion: "move_question"
        }
    }

    /// Waits for what the main queue holds now to run.
    @MainActor
    private func nextTurn() async {
        await withCheckedContinuation { continuation in
            DispatchQueue.main.async { continuation.resume() }
        }
    }

    @MainActor
    func testASecretGoesFromTheFieldOnceAndLeavesItEmpty() {
        let value = SecretFieldValue()
        value.text = "not-real"
        XCTAssertEqual(value.take(), "not-real")
        XCTAssertEqual(value.text, "")
        XCTAssertEqual(value.take(), "")
    }

    @MainActor
    func testTheFollowerOpensNoWindowForAStateThatHoldsNone() throws {
        let follower = EngineWindowFollower()
        let support = FileManager.default.temporaryDirectory
            .appendingPathComponent("overcoil-engine-follower-\(getpid())-\(UUID().uuidString)")
        let application = try Application.open(support: support.path, uid: getuid())
        let store = ShellStore(application: application, effects: RecordingEffects())
        follower.follow(store.state, store: store)
        XCTAssertFalse(follower.anyOpen)
        XCTAssertEqual(OffscreenRendererCount.windows(), 0)
        XCTAssertEqual(follower.surfaces.map(\.key), ["decisions", "setup", "result", "secrets", "schedules", "commands", "connections", "stop-question", "move-question"])
        XCTAssertEqual(follower.surfaces.map(\.window), [.decisions, .setup, .result, .secrets, .schedules, .commands, .connections, .stopQuestion, .moveQuestion])
    }

    @MainActor
    func testAWindowTakesTheKeyboardOnlyWhenTheCoreRaisesIt() throws {
        let commands = try XCTUnwrap(EngineSurface.all.first { $0.window == .commands })
        let effects: [Effect] = [.findFixTargets, .raiseWindow(window: .commands), .raiseWindow(window: .result)]
        let raised = EngineWindowFollower.raised(effects)
        XCTAssertEqual(raised, [.commands, .result], "only the raise effects, in order")
        // The person opened it, or asked for it again while it was open.
        XCTAssertEqual(EngineWindowFollower.arrival(of: commands, isNew: true, raised: raised), .withKeyboard)
        XCTAssertEqual(EngineWindowFollower.arrival(of: commands, isNew: false, raised: raised), .withKeyboard)
        // The core opened it by itself, or the snapshot only updates it.
        XCTAssertEqual(EngineWindowFollower.arrival(of: commands, isNew: true, raised: [.decisions]), .quietly)
        XCTAssertEqual(EngineWindowFollower.arrival(of: commands, isNew: false, raised: []), .unmoved)
        XCTAssertEqual(EngineWindowFollower.raised([.quitApp]), [])
    }

    // MARK: Only the person closes a window

    /// Each window shows while the snapshot holds its view, and once the view is gone it closes
    /// only when the core's `closeWindow` names it: a snapshot without the view and without the
    /// effect, as a press, a Touch ID answer, a refusal or a read might leave by mistake, leaves
    /// the window showing what it last showed. The stop question alone closes with its view,
    /// since its answer ends it.
    @MainActor
    func testAWindowClosesOnlyWhenTheCoreSaysThePersonClosedIt() {
        XCTAssertEqual(EngineSurface.all.filter(\.closesWithItsView).map(\.key), ["stop-question"])
        for surface in EngineSurface.all {
            let other: AppWindow = surface.window == .commands ? .secrets : .commands
            XCTAssertEqual(EngineWindowFollower.step(of: surface, hasView: true, isOpen: false, closed: []), .show, surface.key)
            XCTAssertEqual(EngineWindowFollower.step(of: surface, hasView: true, isOpen: true, closed: []), .show, surface.key)
            XCTAssertEqual(
                EngineWindowFollower.step(of: surface, hasView: true, isOpen: true, closed: [surface.window]), .show,
                "\(surface.key): a window the same snapshot opens again stays"
            )
            XCTAssertEqual(EngineWindowFollower.step(of: surface, hasView: false, isOpen: false, closed: [surface.window]), .none, surface.key)
            XCTAssertEqual(
                EngineWindowFollower.step(of: surface, hasView: false, isOpen: true, closed: [surface.window]), .close,
                "\(surface.key): its close closes it"
            )
            XCTAssertEqual(
                EngineWindowFollower.step(of: surface, hasView: false, isOpen: true, closed: []),
                surface.closesWithItsView ? .close : .keep,
                "\(surface.key): a missing view alone closes nothing"
            )
            XCTAssertEqual(
                EngineWindowFollower.step(of: surface, hasView: false, isOpen: true, closed: [other]),
                surface.closesWithItsView ? .close : .keep,
                "\(surface.key): another window's close leaves it"
            )
        }
    }

    /// The windows the person closed are read from the snapshot's effects alone, in order.
    @MainActor
    func testTheClosedWindowsAreTheCoresCloseEffects() {
        let effects: [Effect] = [
            .raiseWindow(window: .result), .closeWindow(window: .commands), .closeMenu, .closeWindow(window: .decisions),
        ]
        XCTAssertEqual(EngineWindowFollower.closed(effects), [.commands, .decisions])
        XCTAssertEqual(EngineWindowFollower.closed([.raiseWindow(window: .commands), .closeMenu]), [])
    }

    /// The core's `closeWindow`, in its own JSON, reaches the shell named, and `SystemEffects`
    /// performs nothing for it: the follower closes the window.
    @MainActor
    func testTheCoresCloseWindowReachesTheShellNamed() throws {
        let support = FileManager.default.temporaryDirectory
            .appendingPathComponent("overcoil-close-window-\(getpid())-\(UUID().uuidString)")
        let application = try Application.open(support: support.path, uid: getuid())
        let store = ShellStore(application: application, effects: RecordingEffects())
        for surface in EngineSurface.all {
            var json = try XCTUnwrap(JSONSerialization.jsonObject(with: Data(application.stateJson().utf8)) as? [String: Any])
            json["effects"] = [["kind": "close_window", "window": Self.name(of: surface.window)]]
            let snapshot = try stateFromJson(json: String(decoding: JSONSerialization.data(withJSONObject: json), as: UTF8.self))
            XCTAssertEqual(snapshot.effects, [.closeWindow(window: surface.window)])
            XCTAssertEqual(EngineWindowFollower.closed(snapshot.effects), [surface.window])
            SystemEffects().perform(.closeWindow(window: surface.window), store: store)
        }
        XCTAssertEqual(OffscreenRendererCount.windows(), 0)
    }

    /// A window as the follower brings it forward, noting each step with the app's activation.
    @MainActor
    final class RaisedWindow: EngineRaisableWindow {
        var steps: [String]
        var isVisible = true
        var level: NSWindow.Level = .normal

        init(steps: [String] = []) {
            self.steps = steps
        }

        func makeKeyAndOrderFront(_ sender: Any?) {
            steps.append("key")
        }

        func orderFrontRegardless() {
            steps.append("front")
        }
    }

    /// The Touch ID dialog took the keyboard from the window whose button asked for it; its
    /// answer's snapshot raises that open window, which Overcoil activates for and makes key
    /// again, while the other open windows stay where they are.
    @MainActor
    func testTheWindowThatAskedForTouchIDTakesTheKeyboardBackOnTheAnswer() throws {
        // A secret's save also asks for the field's value; Allow's answer only raises.
        for effects: [Effect] in [[.raiseWindow(window: .connections)], [.sendSecretValue, .raiseWindow(window: .secrets)]] {
            let raised = EngineWindowFollower.raised(effects)
            XCTAssertEqual(raised.count, 1)
            for surface in EngineSurface.all {
                let window = RaisedWindow()
                EngineWindowFollower.bringForward(
                    window,
                    EngineWindowFollower.arrival(of: surface, isNew: false, raised: raised),
                    activate: { window.steps.append("activate") },
                    front: EngineFront()
                )
                if raised.contains(surface.window) {
                    XCTAssertEqual(window.steps, ["activate", "key"], "\(surface.key) comes back with the keyboard")
                } else {
                    XCTAssertEqual(window.steps, [], "\(surface.key) stays where it is")
                }
            }
        }

        // A window the core opens by itself comes forward without activating Overcoil.
        let quiet = RaisedWindow()
        EngineWindowFollower.bringForward(quiet, .quietly, activate: { quiet.steps.append("activate") }, front: EngineFront())
        XCTAssertEqual(quiet.steps, ["front"])
        XCTAssertEqual(OffscreenRendererCount.windows(), 0)
    }

    /// After the Touch ID dialog Overcoil isn't the active app, and macOS finishes activating it
    /// only after the raise, ordering the app's windows as AppKit picks: the window the person
    /// decided in comes to the front with the keyboard again then, once, and no other window
    /// does. A raise while Overcoil is already active holds nothing, and a window closed before
    /// the activation completes stays closed.
    @MainActor
    func testTheDecidingWindowStaysInFrontOnceTheActivationCompletes() {
        let front = EngineFront()
        let deciding = RaisedWindow()
        let other = RaisedWindow()
        EngineWindowFollower.bringForward(
            deciding, .withKeyboard,
            activate: { deciding.steps.append("activate") },
            isActive: { false },
            front: front
        )
        EngineWindowFollower.bringForward(other, .unmoved, activate: {}, isActive: { false }, front: front)
        XCTAssertEqual(deciding.steps, ["activate", "key"])
        front.appBecameActive()
        XCTAssertEqual(deciding.steps, ["activate", "key", "key"], "it comes back over the window AppKit picked")
        XCTAssertEqual(other.steps, [])
        front.appBecameActive()
        XCTAssertEqual(deciding.steps, ["activate", "key", "key"], "a later activation leaves the windows where the person put them")

        let already = RaisedWindow()
        EngineWindowFollower.bringForward(already, .withKeyboard, activate: {}, isActive: { true }, front: front)
        front.appBecameActive()
        XCTAssertEqual(already.steps, ["key"], "an active app's raise holds nothing")

        let closed = RaisedWindow()
        EngineWindowFollower.bringForward(closed, .withKeyboard, activate: {}, isActive: { false }, front: front)
        closed.isVisible = false
        front.appBecameActive()
        XCTAssertEqual(closed.steps, ["key"], "a window closed meanwhile stays closed")
        XCTAssertEqual(OffscreenRendererCount.windows(), 0)
    }

    /// When the Touch ID dialog goes, macOS makes the app that was active before Overcoil active
    /// again, and its windows came over the window whose press showed the dialog until the
    /// answer's raise brought it back: the window blinked. It stays above other apps while the
    /// dialog is up, and goes back to its level only once the answer's raise has made Overcoil
    /// active, when it is in front of that app on its own; no other window moves.
    @MainActor
    func testTheWindowThatAskedForTouchIDStaysInPlaceThroughTheDialog() {
        let front = EngineFront()
        let asking = RaisedWindow()
        let other = RaisedWindow()
        front.lift([asking])
        XCTAssertEqual(asking.level, .floating, "above the app macOS hands the keyboard to")
        XCTAssertEqual(other.level, .normal)
        EngineWindowFollower.bringForward(
            asking, .withKeyboard,
            activate: { asking.steps.append("activate") },
            isActive: { false },
            front: front
        )
        front.answered()
        XCTAssertEqual(asking.level, .floating, "it stays up until the activation completes")
        front.appBecameActive()
        XCTAssertEqual(asking.steps, ["activate", "key", "key"])
        XCTAssertEqual(asking.level, .normal, "back at its level, in front of the app it was over")
        front.appBecameActive()
        XCTAssertEqual(asking.level, .normal)
        XCTAssertEqual(other.level, .normal)
        XCTAssertEqual(other.steps, [])

        // An answer whose snapshot raises nothing, as when the decision no longer waits, or a
        // raise while Overcoil is still active, as a dialog that failed before it showed: back at
        // once.
        let unraised = RaisedWindow()
        front.lift([unraised])
        front.answered()
        XCTAssertEqual(unraised.level, .normal)
        let failed = RaisedWindow()
        front.lift([failed])
        EngineWindowFollower.bringForward(failed, .withKeyboard, activate: {}, isActive: { true }, front: front)
        front.answered()
        XCTAssertEqual(failed.level, .normal)

        // A waiting run's page opens and presses by itself: the activation its opening asked for
        // may complete while the dialog is still up, which leaves the window above the others.
        let page = RaisedWindow()
        EngineWindowFollower.bringForward(page, .withKeyboard, activate: {}, isActive: { false }, front: front)
        front.lift([page])
        front.appBecameActive()
        XCTAssertEqual(page.level, .floating, "the dialog is still up")
        EngineWindowFollower.bringForward(page, .withKeyboard, activate: {}, isActive: { false }, front: front)
        front.answered()
        front.appBecameActive()
        XCTAssertEqual(page.level, .normal)

        // A second dialog asked while the first is up: the window stays up until both answered.
        let twice = RaisedWindow()
        front.lift([twice])
        front.lift([twice])
        front.answered()
        XCTAssertEqual(twice.level, .floating)
        front.answered()
        XCTAssertEqual(twice.level, .normal)
        front.answered()
        XCTAssertEqual(twice.level, .normal, "an answer with no dialog up changes nothing")
        XCTAssertEqual(OffscreenRendererCount.windows(), 0)
    }

    /// The window the dialog's wait keeps above other apps: the one its snapshot brought forward
    /// with the keyboard, as a waiting run's page that presses by itself; otherwise the one the
    /// press was in, while it shows; otherwise the frontmost of Overcoil's windows showing, as
    /// after the stop question that asked closed. Only a snapshot showing the dialog lifts one.
    @MainActor
    func testTheDialogsWaitKeepsTheWindowThePressWasIn() {
        let front = RaisedWindow()
        let pressed = RaisedWindow()
        let page = RaisedWindow()
        let hidden = RaisedWindow()
        hidden.isVisible = false
        let ordered: [EngineRaisableWindow] = [hidden, front, pressed]
        func names(_ windows: [EngineRaisableWindow]) -> [String] {
            windows.map { window in
                [(front, "front"), (pressed, "pressed"), (page, "page"), (hidden, "hidden")]
                    .first { $0.0 === window }?.1 ?? "?"
            }
        }
        XCTAssertEqual(names(EngineWindowFollower.asking(raised: [page], origin: pressed, ordered: ordered)), ["page"])
        XCTAssertEqual(names(EngineWindowFollower.asking(raised: [], origin: pressed, ordered: ordered)), ["pressed"])
        XCTAssertEqual(names(EngineWindowFollower.asking(raised: [], origin: hidden, ordered: ordered)), ["front"])
        XCTAssertEqual(names(EngineWindowFollower.asking(raised: [], origin: page, ordered: ordered)), ["front"], "not one of the open windows")
        XCTAssertEqual(names(EngineWindowFollower.asking(raised: [], origin: nil, ordered: ordered)), ["front"])
        XCTAssertEqual(names(EngineWindowFollower.asking(raised: [], origin: nil, ordered: [hidden])), [])

        let ask = Effect.authenticatePresence(reason: "Overcoil", token: 1, seconds: 60, password: false)
        XCTAssertTrue(EngineWindowFollower.asksPresence([.closeMenu, .raiseWindow(window: .decisions), ask]))
        XCTAssertFalse(EngineWindowFollower.asksPresence([.raiseWindow(window: .connections)]))
        XCTAssertEqual(OffscreenRendererCount.windows(), 0)
    }

    /// A window that may take the keyboard, noting whether it did.
    @MainActor
    final class KeyableWindow: EngineKeyableWindow {
        let isVisible: Bool
        let canBecomeKey: Bool
        var madeKey = false

        init(visible: Bool, canBecomeKey: Bool = true) {
            self.isVisible = visible
            self.canBecomeKey = canBecomeKey
        }

        func makeKeyAndOrderFront(_ sender: Any?) {
            madeKey = true
        }
    }

    /// When a window Overcoil opened over another closes while it holds the keyboard, as the
    /// result Try it opened over setup does on Done, the frontmost window still showing that can
    /// take the keyboard takes it, so setup's window is active again; one hidden or unable to
    /// take it is passed over, and with none nothing is made key.
    @MainActor
    func testTheWindowUnderOneThatClosedTakesTheKeyboard() {
        let hidden = KeyableWindow(visible: false)
        let unable = KeyableWindow(visible: true, canBecomeKey: false)
        let setup = KeyableWindow(visible: true)
        let behind = KeyableWindow(visible: true)
        let next = EngineWindowFollower.nextKey([hidden, unable, setup, behind])
        XCTAssertTrue(next === setup)
        XCTAssertNil(EngineWindowFollower.nextKey([hidden, unable]))
        XCTAssertNil(EngineWindowFollower.nextKey([]))
        XCTAssertEqual(OffscreenRendererCount.windows(), 0)
    }

    /// Every window the follower makes stays on screen while Overcoil isn't the active app, as
    /// the Touch ID dialog leaves it, and outlives its close: no window hides with the app's
    /// deactivation, so only the person closes one. Each window is kept from the window server,
    /// never ordered, and closed.
    @MainActor
    func testNoWindowHidesWhenOvercoilStopsBeingTheActiveApp() {
        for surface in EngineSurface.all {
            let window = EngineWindowFollower.window(for: surface, host: NSView(), title: surface.key, deferred: true)
            XCTAssertFalse(window.hidesOnDeactivate, "\(surface.key) stays when Overcoil is inactive")
            XCTAssertFalse(window is NSPanel, "\(surface.key) is a window, not a panel that hides by default")
            XCTAssertFalse(window.isReleasedWhenClosed, surface.key)
            XCTAssertFalse(window.isVisible, "\(surface.key) is never ordered")
            XCTAssertEqual(window.identifier?.rawValue, surface.key)
            window.close()
        }
        XCTAssertEqual(OffscreenRendererCount.windows(), 0)
    }

    /// A secret's value handed over once Touch ID answered leaves a snapshot that the windows
    /// follow, as an action's does: the window the save was made in draws what it left, its new
    /// row and its emptied fields, at once. Before, the store published it without following,
    /// and the Secrets window showed the saving state until it was opened again.
    @MainActor
    func testTheSnapshotAfterASecretsValueReachesTheWindows() async throws {
        let support = FileManager.default.temporaryDirectory
            .appendingPathComponent("overcoil-secret-follow-\(getpid())-\(UUID().uuidString)")
        let application = try Application.open(support: support.path, uid: getuid())
        let windows = FollowedWindows()
        let store = ShellStore(application: application, effects: RecordingEffects(), engineWindows: windows)
        // No save waits, so the core says so: a snapshot newer than the store's.
        await store.setSecret("")
        XCTAssertNotNil(store.lastError)
        XCTAssertEqual(windows.followed.count, 1, "the windows follow the snapshot the value left")
        XCTAssertEqual(windows.followed.last, store.state)
        XCTAssertEqual(OffscreenRendererCount.windows(), 0)
    }

    // MARK: Setup

    static func folderStep() -> SetupWindowView {
        let forward = SetupButtonView(label: "Add folder", touchId: true, enabled: true, action: .setupForward)
        return SetupWindowView(
            page: .folder,
            stepLabel: "Step 1 of 4",
            stepper: [true, false, false, false],
            body: .folder(folder: SetupFolderView(
                heading: SetupHeadingView(title: "Where should commands live?", line: "One file per command."),
                name: "Overcoil",
                path: "~/Overcoil",
                state: nil,
                change: nil,
                example: nil,
                autoUpdate: nil,
                lowRisk: nil,
                stage: .editing,
                message: nil
            )),
            footer: SetupNavView(backLabel: "Back", back: .setupBack, forward: forward),
            activated: nil
        )
    }

    func testSetupsWindowIsTitledByItsStepOrItsWelcome() {
        XCTAssertEqual(SetupWindowScreen.title(Self.folderStep()), "Step 1 of 4")
        let welcome = SetupWindowView(
            page: .welcome,
            stepLabel: nil,
            stepper: [],
            body: .welcome(welcome: SetupWelcomeView(
                title: "Welcome to Overcoil",
                lead: "Welcome to",
                wordmark: WordmarkView(strong: "Over", rest: "coil"),
                line: "What it is.",
                steps: [SetupWelcomeStepView(number: "1", text: "Do a task once.")],
                startLabel: "Get started",
                start: .setupGetStarted
            )),
            footer: nil,
            activated: nil
        )
        XCTAssertEqual(SetupWindowScreen.title(welcome), "Welcome to Overcoil")
    }

    @MainActor
    func testSetupsWindowIsTheStatesAndClosingItSendsTheCoresClose() throws {
        let surface = try XCTUnwrap(EngineSurface.all.first { $0.key == "setup" })
        let support = FileManager.default.temporaryDirectory
            .appendingPathComponent("overcoil-engine-setup-\(getpid())-\(UUID().uuidString)")
        let application = try Application.open(support: support.path, uid: getuid())
        let store = ShellStore(application: application, effects: RecordingEffects())
        let closed = store.state
        XCTAssertNil(closed.setup)
        XCTAssertNil(surface.content(closed, store), "no setup, no window")
        XCTAssertNil(surface.close(closed))
        // The same snapshot with the folder step open, in the core's own JSON.
        var json = try XCTUnwrap(JSONSerialization.jsonObject(with: Data(application.stateJson().utf8)) as? [String: Any])
        json["setup"] = [
            "page": "folder",
            "step_label": "Step 1 of 4",
            "stepper": [true, false, false, false],
            "body": ["page": "folder", "folder": [
                "heading": ["title": "Where should commands live?", "line": "One file per command."],
                "name": "Overcoil", "path": "~/Overcoil", "stage": "editing",
            ]],
            "footer": [
                "back_label": "Back", "back": ["action": "setup_back"],
                "forward": ["label": "Add folder", "touch_id": true, "enabled": true, "action": ["action": "setup_forward"]],
            ],
        ]
        let open = try stateFromJson(json: String(decoding: JSONSerialization.data(withJSONObject: json), as: UTF8.self))
        XCTAssertEqual(open.setup, Self.folderStep())
        XCTAssertNotNil(surface.content(open, store))
        XCTAssertEqual(surface.title(open), "Step 1 of 4")
        XCTAssertEqual(surface.close(open), .closeSetup, "closing undoes nothing the core did")
        XCTAssertTrue(surface.controls)
        XCTAssertEqual(OffscreenRendererCount.windows(), 0)
    }

    func testEachNextStepHasAGlyphOfItsOwn() {
        XCTAssertNotEqual("\(SetupReadyStep.glyph(.agent))", "\(SetupReadyStep.glyph(.raycast))")
    }
}

/// Counts what the store hands the engine app's windows, opening none.
@MainActor
final class RecordingWindows: EngineWindowsFollowing {
    var followed = 0
    var anyOpen: Bool { false }

    func follow(_ state: OvercoilCore.State, store: ShellStore) {
        followed += 1
    }
}

/// What the stand-ins below did, in order.
@MainActor
final class Journal {
    var entries: [String] = []
}

/// The windows as a stand-in that notes each snapshot it is asked to follow and opens none.
@MainActor
final class FollowedWindows: EngineWindowsFollowing {
    var followed: [OvercoilCore.State] = []
    var anyOpen: Bool { false }

    func follow(_ state: OvercoilCore.State, store: ShellStore) {
        followed.append(state)
    }
}

/// The menu's panel as a stand-in: shows until closed, and notes its closing.
@MainActor
final class JournalingPanel: EngineMenuPanelClosing {
    let journal: Journal
    var isVisible = true
    var closed = 0

    init(journal: Journal) {
        self.journal = journal
    }

    func close() {
        closed += 1
        isVisible = false
        journal.entries.append("panel closed")
    }
}

/// The window follower as a stand-in for bringing windows forward: notes each window the
/// snapshot brings forward with the keyboard, by the follower's own rule, and whether the menu's
/// panel still showed then, opening none.
@MainActor
final class JournalingWindows: EngineWindowsFollowing {
    let journal: Journal
    let panel: JournalingPanel
    var anyOpen: Bool { false }

    init(journal: Journal, panel: JournalingPanel) {
        self.journal = journal
        self.panel = panel
    }

    func follow(_ state: OvercoilCore.State, store: ShellStore) {
        let raised = EngineWindowFollower.raised(state.effects)
        for surface in EngineSurface.all
        where EngineWindowFollower.arrival(of: surface, isNew: true, raised: raised) == .withKeyboard {
            journal.entries.append("raised \(surface.key) with the menu \(panel.isVisible ? "showing" : "closed")")
        }
    }
}

/// Performs the core's `closeMenu` and `raiseWindow` as the shell does, through `SystemEffects`,
/// noting the close; `raiseWindow` does nothing there, since the follower brings the window
/// forward. Every other effect is noted and not performed.
final class MenuClosingEffects: EffectPerformer, @unchecked Sendable {
    let journal: Journal

    init(journal: Journal) {
        self.journal = journal
    }

    @MainActor
    func perform(_ effect: Effect, store: ShellStore) {
        switch effect {
        case .closeMenu:
            journal.entries.append("close effect")
            SystemEffects().perform(effect, store: store)
        case .raiseWindow:
            SystemEffects().perform(effect, store: store)
        default:
            journal.entries.append("effect \(effect)")
        }
    }
}

/// The windows the window server lists for this process.
enum OffscreenRendererCount {
    static func windows() -> Int {
        let pid = getpid()
        let list = CGWindowListCopyWindowInfo([.optionAll], kCGNullWindowID) as? [[String: Any]] ?? []
        return list.filter { ($0[kCGWindowOwnerPID as String] as? Int32) == pid }.count
    }
}
