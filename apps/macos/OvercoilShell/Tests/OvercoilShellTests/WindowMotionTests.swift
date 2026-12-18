// A window's content moving inside it (spec/design/visual-system.md, motion): the window fits its
// content as it always has, growing on the system's animated resize when it is on the screen,
// while a snapshot's new content arrives on its own animations inside it. Drawn with no window on
// the screen.

import AppKit
import OvercoilCore
@testable import OvercoilShell
import SwiftUI
import XCTest

extension EngineWindowsTests {
    /// A canvas of a 40 point title bar, a body of `body` points and a 64 point footer.
    struct Canvas: View {
        let body_: CGFloat

        var body: some View {
            VStack(spacing: 0) {
                Color.gray.frame(height: 40)
                EngineScrollingBody { Color.red.frame(height: body_) }
                Color.blue.frame(height: 64)
            }
            .engineCanvas(width: EngineMetrics.windowWidth)
        }
    }

    /// A window's height is its content's below the bound and the bound above it, through the
    /// window's one root as through a new root view each time: the root that lets a snapshot's
    /// views animate changes nothing the window is sized by. A day chosen leaves the height as it
    /// was, so the follower leaves the frame alone.
    func testAWindowIsAsTallAsItsContentBelowTheBoundAsEver() throws {
        let surface = try XCTUnwrap(EngineSurface.all.first { $0.key == "schedules" })
        let host = EngineWindowHost(rootView: AnyView(Canvas(body_: 300)))
        host.safeAreaRegions = []
        let window = EngineWindowFollower.window(for: surface, host: host, title: "", deferred: true)
        XCTAssertEqual(window.frame.height, 404, "it opens as tall as its content")
        let plain = NSHostingView(rootView: AnyView(Canvas(body_: 300)))
        plain.safeAreaRegions = []
        for body: CGFloat in [300, 120, 1200, 300] {
            host.show(AnyView(Canvas(body_: body)))
            plain.rootView = AnyView(Canvas(body_: body))
            let expected = min(40 + body + 64, EngineMetrics.windowMaxHeight)
            XCTAssertEqual(host.fittingSize.height, expected, accuracy: 0.5, "a body of \(body)")
            XCTAssertEqual(host.fittingSize, plain.fittingSize, "as a new root view measures it, a body of \(body)")
        }
        let store = try store()
        let screen = { (chosen: Int) in
            AnyView(SchedulesWindowScreen(window: self.schedulesWindow(editing: .weekly, chosen: chosen), store: store))
        }
        host.show(screen(5))
        let height = host.fittingSize.height
        for chosen in [6, 5, 1] {
            host.show(screen(chosen))
            XCTAssertEqual(host.fittingSize.height, height, "\(chosen) days chosen")
        }
        XCTAssertEqual(OffscreenRendererCount.windows(), 0)
    }

    /// A panel shown by an `if` in a new snapshot fades in on `reveal` rather than popping in. A
    /// new root view runs no insertion transition, so the host publishes each snapshot's content
    /// to a root that stays. Animations advance only in a window, so this one is made and never
    /// ordered in: nothing reaches the screen.
    func testANewSnapshotsPanelFadesInRatherThanPoppingIn() throws {
        struct Panel: View {
            let shown: Bool
            var body: some View {
                VStack(spacing: 0) {
                    Color.white.frame(width: 40, height: 10)
                    if shown {
                        Color.black.frame(width: 40, height: 30).engineTransition(.reveal)
                    }
                }
                .engineAnimates(.reveal, value: shown)
                .frame(width: 40, height: 40, alignment: .top)
                .background(Color.white)
            }
        }
        let host = EngineWindowHost(rootView: AnyView(Panel(shown: false)))
        let root = ObjectIdentifier(host.content)
        host.frame = CGRect(x: 0, y: 0, width: 40, height: 40)
        let window = NSWindow(contentRect: host.frame, styleMask: [.borderless], backing: .buffered, defer: true)
        window.contentView = host
        defer { window.contentView = nil }
        RunLoop.main.run(until: Date(timeIntervalSinceNow: 0.05))
        func ink() throws -> CGFloat {
            let rep = try XCTUnwrap(host.bitmapImageRepForCachingDisplay(in: host.bounds))
            host.cacheDisplay(in: host.bounds, to: rep)
            let color = try XCTUnwrap(rep.colorAt(x: rep.pixelsWide / 2, y: rep.pixelsHigh * 3 / 5)?.usingColorSpace(.sRGB))
            return 1 - color.redComponent
        }
        XCTAssertEqual(try ink(), 0, accuracy: 0.01, "no panel before")
        host.show(AnyView(Panel(shown: true)))
        XCTAssertEqual(ObjectIdentifier(host.content), root, "the root stays")
        var seen: [CGFloat] = []
        let until = Date(timeIntervalSinceNow: 0.8)
        while Date() < until {
            RunLoop.main.run(until: Date(timeIntervalSinceNow: 1.0 / 60))
            seen.append(try ink())
        }
        XCTAssertTrue(seen.contains { $0 > 0.05 && $0 < 0.95 }, "the panel passes through its fade: \(seen)")
        XCTAssertEqual(try XCTUnwrap(seen.last), 1, accuracy: 0.01, "and lands shown")
    }

    /// An open window on the screen takes a new height on the system's animated resize; one
    /// opening, one off the screen, one the person is resizing, one under Reduce Motion and a
    /// change under a point take it at once, as every window did. Whether a fit asks for a frame
    /// at all is the last release's rule, unless the window is on its way to that size already.
    func testOnlyAnOpenWindowOnTheScreenResizesOnTheSystemsAnimation() {
        let from = CGSize(width: 560, height: 404), to = CGSize(width: 560, height: 504)
        XCTAssertTrue(EngineWindowFollower.animatesResize(isNew: false, onScreen: true, liveResize: false, reduceMotion: false, from: from, to: to))
        XCTAssertTrue(EngineWindowFollower.animatesResize(isNew: false, onScreen: true, liveResize: false, reduceMotion: false, from: to, to: from), "shrinking too")
        XCTAssertFalse(EngineWindowFollower.animatesResize(isNew: true, onScreen: true, liveResize: false, reduceMotion: false, from: from, to: to), "opening")
        XCTAssertFalse(EngineWindowFollower.animatesResize(isNew: false, onScreen: false, liveResize: false, reduceMotion: false, from: from, to: to), "off the screen")
        XCTAssertFalse(EngineWindowFollower.animatesResize(isNew: false, onScreen: true, liveResize: true, reduceMotion: false, from: from, to: to), "the person's resize")
        XCTAssertFalse(EngineWindowFollower.animatesResize(isNew: false, onScreen: true, liveResize: false, reduceMotion: true, from: from, to: to), "Reduce Motion")
        XCTAssertFalse(EngineWindowFollower.animatesResize(isNew: false, onScreen: true, liveResize: false, reduceMotion: false,
                                                           from: from, to: CGSize(width: 560, height: 404.5)), "under a point")
        // With no resize under way, a fit asks for a frame exactly when the last release's did.
        for (isNew, current, fitted) in [(true, from, from), (true, from, to), (false, from, from), (false, from, to), (false, to, from)] {
            XCTAssertEqual(EngineWindowFollower.resizes(isNew: isNew, current: current, fitted: fitted, resizingTo: nil),
                           isNew || fitted != current, "\(isNew) \(current) \(fitted)")
        }
    }

    /// The frames an animated resize passes through change nothing the window is fitted to, so
    /// a fit they bring asks for nothing and the resize can't feed itself; a new size takes over.
    /// A window that isn't on the screen takes an animated frame at once, so the steps are put
    /// here by hand.
    func testAResizesOwnFramesAskForNoFit() throws {
        let surface = try XCTUnwrap(EngineSurface.all.first { $0.key == "schedules" })
        let host = EngineWindowHost(rootView: AnyView(Canvas(body_: 300)))
        host.safeAreaRegions = []
        let window = EngineWindowFollower.window(for: surface, host: host, title: "", deferred: true)
        window.setFrame(CGRect(x: 0, y: 0, width: 560, height: 404), display: true, animate: true)
        XCTAssertEqual(window.frame.height, 404)
        host.show(AnyView(Canvas(body_: 400)))
        let target = CGSize(width: 560, height: host.fittingSize.height)
        XCTAssertEqual(target.height, 504)
        var fits = 0
        for height in stride(from: CGFloat(404), through: 504, by: 10) {
            window.setFrame(CGRect(x: 0, y: 0, width: 560, height: height), display: true)
            window.layoutIfNeeded()
            RunLoop.main.run(until: Date(timeIntervalSinceNow: 0.01))
            XCTAssertEqual(host.fittingSize.height, target.height, accuracy: 0.5, "fitted the same at \(height)")
            if EngineWindowFollower.resizes(isNew: false, current: window.frame.size, fitted: target, resizingTo: target) { fits += 1 }
        }
        XCTAssertEqual(fits, 0, "no fit asked for while the window is on its way")
        XCTAssertFalse(EngineWindowFollower.resizes(isNew: false, current: target, fitted: target, resizingTo: nil), "nor once it is there")
        XCTAssertTrue(EngineWindowFollower.resizes(isNew: false, current: CGSize(width: 560, height: 450), fitted: CGSize(width: 560, height: 404),
                                                   resizingTo: target), "a new size takes over")
        XCTAssertEqual(OffscreenRendererCount.windows(), 0)
    }
}

