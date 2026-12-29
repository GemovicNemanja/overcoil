// The spinner on a clock moved by hand and a stand-in wake: the lead's round, the strengths behind
// it, the glyph's own spokes, one phase for all, eight wakes a second only while a spinner's window
// is on the screen, and the still spinner of Reduce Motion and a pinned clock, drawn.

import AppKit
@testable import OvercoilShell
import SwiftUI
import XCTest

@MainActor
final class SpinnerTests: ShellTestCase {
    /// Where each spoke's middle is on the loader's 16 point grid, clockwise from the top.
    static let spokes: [CGPoint] = (0..<8).map {
        let angle = Double($0) * .pi / 4
        return CGPoint(x: 8 + 4.5 * sin(angle), y: 8 - 4.5 * cos(angle))
    }

    func testTheLeadStepsClockwiseOnceASecond() {
        for step in 0..<24 {
            let start = Double(step) / 8
            XCTAssertEqual(EngineSpokes.lead(at: start), step % 8)
            XCTAssertEqual(EngineSpokes.lead(at: start + 0.12), step % 8, "it stays for the whole eighth")
        }
        XCTAssertEqual(EngineSpokes.lead(at: -0.01), 7)
        XCTAssertEqual(EngineSpokes.untilNext(3.05), 0.075, accuracy: 1e-9)
        XCTAssertEqual(EngineSpokes.untilNext(3), 0.125, accuracy: 1e-9)
    }

    func testTheStrengthFallsAwayBehindTheLead() {
        XCTAssertEqual(EngineSpokes.strengths, [1, 0.82, 0.65, 0.5, 0.38, 0.32, 0.28, 0.25])
        XCTAssertEqual(EngineSpokes.strengths, EngineSpokes.strengths.sorted(by: >))
        for lead in 0..<8 {
            // Against the direction of travel from the lead, and so weakest just ahead of it.
            for back in 0..<8 {
                XCTAssertEqual(EngineSpokes.strength(of: (lead - back + 8) % 8, lead: lead), EngineSpokes.strengths[back])
            }
            XCTAssertEqual(EngineSpokes.strength(of: (lead + 1) % 8, lead: lead), EngineSpokes.strengths.last)
        }
    }

    /// The spokes are Wonder's outline and nothing else: its eight subpaths, clockwise from the
    /// top, which together are the glyph.
    func testTheSpokesAreTheGlyphsOwnSubpaths() throws {
        let path = GlyphPath.parse(try XCTUnwrap(EngineGlyph.loader.drawing.parts.first).data)
        let spokes = EngineSpokes.split(path)
        XCTAssertEqual(spokes.count, 8)
        for (spoke, middle) in zip(spokes, Self.spokes) {
            XCTAssertEqual(spoke.boundingRect.midX, middle.x, accuracy: 0.1)
            XCTAssertEqual(spoke.boundingRect.midY, middle.y, accuracy: 0.1)
        }
        var joined = Path()
        spokes.forEach { joined.addPath($0) }
        XCTAssertEqual(joined.description, path.description)
    }

    /// How dark each spoke's middle is, clockwise from the top, black on white, drawn 10 pixels to
    /// the grid's point.
    func drawn<V: View>(_ view: V) throws -> [Double] {
        let host = NSHostingView(rootView: view.background(Color.white))
        host.appearance = NSAppearance(named: .aqua)
        host.frame = NSRect(x: 0, y: 0, width: 160, height: 160)
        host.layoutSubtreeIfNeeded()
        let bitmap = try XCTUnwrap(NSBitmapImageRep(
            bitmapDataPlanes: nil, pixelsWide: 160, pixelsHigh: 160, bitsPerSample: 8, samplesPerPixel: 4, hasAlpha: true,
            isPlanar: false, colorSpaceName: .deviceRGB, bytesPerRow: 0, bitsPerPixel: 0
        ))
        bitmap.size = host.bounds.size
        host.cacheDisplay(in: host.bounds, to: bitmap)
        return try Self.spokes.map { 1 - Double(try XCTUnwrap(bitmap.colorAt(x: Int($0.x * 10), y: Int($0.y * 10))).redComponent) }
    }

    func testEachSpokeIsDrawnWhereItStandsAtItsStrength() throws {
        let loader = EngineGlyphView(glyph: .loader, size: 160, color: .black)
        for lead in [0, 3, 7] {
            for (spoke, dark) in try drawn(loader.environment(\.engineLeadSpoke, lead)).enumerated() {
                XCTAssertEqual(dark, EngineSpokes.strength(of: spoke, lead: lead), accuracy: 0.03, "spoke \(spoke), lead \(lead)")
            }
        }
        XCTAssertTrue(try drawn(loader).allSatisfy { $0 > 0.97 }, "a loader that isn't a spinner is the glyph whole")
    }

    /// Still, the top spoke leads and the fade shows, whatever the clock's lead is.
    func testItHoldsStillUnderReduceMotionAndAPinnedClock() async throws {
        XCTAssertTrue(EngineMotion.spinIsStill(EngineMotionLook(reduceMotion: true)))
        XCTAssertFalse(EngineMotion.spinIsStill(EngineMotionLook()))
        let waking = StandInWaking()
        let clock = EngineSpinClock(waking: waking, now: { Date(timeIntervalSinceReferenceDate: 5.0 / 8) })
        clock.set(ObjectIdentifier(self), shows: true)
        XCTAssertEqual(clock.lead, 5)
        // Said either way, never the Mac's own setting, which a CI runner may have on.
        func spinner(reduceMotion: Bool) -> some View {
            EngineGlyphView(glyph: .loader, size: 160, color: .black)
                .modifier(EngineSpinning(clock: clock))
                .environment(\._accessibilityReduceMotion, reduceMotion)
        }
        func assertStill(_ dark: [Double], _ why: String) {
            for spoke in 0..<8 {
                XCTAssertEqual(dark[spoke], EngineSpokes.strength(of: spoke, lead: 0), accuracy: 0.03, "\(why), spoke \(spoke)")
            }
        }
        XCTAssertEqual(try drawn(spinner(reduceMotion: false))[5], 1, accuracy: 0.03)
        assertStill(try drawn(spinner(reduceMotion: true)), "Reduce Motion")
        clock.set(ObjectIdentifier(self), shows: false)
        ShellClock.pinned = Date(timeIntervalSinceReferenceDate: 5.0 / 8)
        defer { ShellClock.pinned = nil }
        XCTAssertTrue(EngineMotion.spinIsStill(EngineMotionLook()))
        assertStill(try drawn(spinner(reduceMotion: false)), "a pinned clock")
        await turn()
        XCTAssertNil(waking.after, "nothing wakes for a still one")
    }

    func turn() async {
        await withCheckedContinuation { done in DispatchQueue.main.async { done.resume() } }
    }

    /// One wake at each eighth of a second, however many spinners show and however late one comes,
    /// all on the same lead.
    func testItWakesEightTimesASecondForAllOfThem() throws {
        var time = 10.03
        let waking = StandInWaking()
        let clock = EngineSpinClock(waking: waking, now: { Date(timeIntervalSinceReferenceDate: time) })
        let first = NSObject(), second = NSObject()
        clock.set(ObjectIdentifier(first), shows: true)
        XCTAssertEqual(try XCTUnwrap(waking.after), 0.095, accuracy: 1e-6, "to the clock's own eighth")
        var leads: [Int] = [], wakes = 0
        while let after = waking.after, time + after < 11.03 {
            time += after + 0.001
            waking.go()
            wakes += 1
            leads.append(clock.lead)
            if wakes == 3 { clock.set(ObjectIdentifier(second), shows: true) }
        }
        XCTAssertEqual(wakes, 8)
        XCTAssertEqual(leads, [1, 2, 3, 4, 5, 6, 7, 0])
        clock.set(ObjectIdentifier(first), shows: false)
        XCTAssertNotNil(waking.after, "one still shows")
        clock.set(ObjectIdentifier(second), shows: false)
        XCTAssertNil(waking.after)
    }

    /// The clock stops as a spinner's window is covered or its menu closes, or as the spinner goes,
    /// and takes the lead of the moment when it comes back.
    func testNothingWakesWhileItsWindowIsHidden() async throws {
        var time = 20.0, visible = true
        let waking = StandInWaking(), window = NSObject()
        let clock = EngineSpinClock(waking: waking, now: { Date(timeIntervalSinceReferenceDate: time) })
        let watch = EngineSpinnerWatchView(clock: clock, onScreen: { _ in visible })
        watch.watched = window
        await turn()
        XCTAssertNotNil(waking.after)
        for (name, shows) in zip(RunningTimesCounter.changes, [false, true, false]) {
            visible = shows
            time += 0.375
            NotificationCenter.default.post(name: name, object: window)
            await turn()
            XCTAssertEqual(waking.after != nil, shows, name.rawValue)
            if shows { XCTAssertEqual(clock.lead, 6) }
        }
        visible = true
        NotificationCenter.default.post(name: NSWindow.didBecomeKeyNotification, object: window)
        await turn()
        XCTAssertNotNil(waking.after)
        watch.watched = nil
        XCTAssertNil(waking.after)
        // A window never put on the screen is hidden, so nothing drawn offscreen wakes anything.
        XCTAssertFalse(EngineSpinnerWatchView.isOnScreen(NSWindow(contentRect: .zero, styleMask: [], backing: .buffered, defer: true)))
    }
}
