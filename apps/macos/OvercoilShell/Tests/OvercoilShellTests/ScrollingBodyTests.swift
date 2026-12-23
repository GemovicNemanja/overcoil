// A window's body laid out whole while it fits its window and scrolling only past it
// (spec/design/visual-system.md, `EngineScrollingBody`): no scroll bar in a window that holds all
// of its content, whatever fraction of a point the content's height ends in. Drawn with no window
// on the screen.

import AppKit
import OvercoilCore
@testable import OvercoilShell
import SwiftUI
import XCTest

extension EngineWindowsTests {
    /// Content `height` high that gives up `yields` points when offered less than its height, as
    /// text does when it is offered a fraction of a point less than its lines.
    struct Yielding: Layout {
        let height: CGFloat
        let yields: CGFloat

        func sizeThatFits(proposal: ProposedViewSize, subviews: Subviews, cache: inout ()) -> CGSize {
            let offered = proposal.height ?? height
            return CGSize(width: proposal.width ?? 10, height: offered < height ? offered - yields : height)
        }

        func placeSubviews(in bounds: CGRect, proposal: ProposedViewSize, subviews: Subviews, cache: inout ()) {}
    }

    /// A canvas of a 40 point title bar, a body of yielding content and a 64 point footer.
    struct YieldingCanvas: View {
        let height: CGFloat
        let yields: CGFloat

        var body: some View {
            VStack(spacing: 0) {
                Color.gray.frame(height: 40)
                EngineScrollingBody { Yielding(height: height, yields: yields) { Color.red } }
                Color.blue.frame(height: 64)
            }
            .engineCanvas(width: EngineMetrics.windowWidth)
        }
    }

    /// The scroll views in `view`'s tree, which `EngineScrollingBody` has only in its scrolling
    /// branch.
    static func scrollViews(in view: NSView) -> [NSScrollView] {
        ((view as? NSScrollView).map { [$0] } ?? []) + view.subviews.flatMap { scrollViews(in: $0) }
    }

    /// A window made for `host` and fitted to it as the follower fits a window, never ordered in.
    func fitted(_ host: EngineWindowHost) throws -> NSWindow {
        let surface = try XCTUnwrap(EngineSurface.all.first { $0.key == "schedules" })
        host.safeAreaRegions = []
        let window = EngineWindowFollower.window(for: surface, host: host, title: "", deferred: true)
        window.setFrame(CGRect(x: 0, y: 0, width: EngineMetrics.windowWidth, height: host.fittingSize.height), display: true)
        settle(window)
        return window
    }

    func settle(_ window: NSWindow) {
        window.layoutIfNeeded()
        RunLoop.main.run(until: Date(timeIntervalSinceNow: 0.05))
        window.layoutIfNeeded()
    }

    /// A body a fraction of a point taller than its whole points is laid out whole in a window
    /// fitted to it, even when its content gives up more than that fraction offered less, as text
    /// does; a body a point or more taller than its room scrolls.
    func testABodyAFractionOverItsWholePointsIsLaidOutWhole() throws {
        for (height, yields) in [(300.3, 0.0), (300.3, 0.67), (300.0, 0.5), (300.9, 0.9)] as [(CGFloat, CGFloat)] {
            let host = EngineWindowHost(rootView: AnyView(YieldingCanvas(height: height, yields: yields)))
            let window = try fitted(host)
            XCTAssertEqual(window.frame.height, 40 + height.rounded(.down) + 64, "\(height) giving up \(yields)")
            XCTAssertTrue(Self.scrollViews(in: host).isEmpty, "laid out whole: \(height) giving up \(yields)")
            window.setFrame(CGRect(x: 0, y: 0, width: EngineMetrics.windowWidth, height: window.frame.height - 1), display: true)
            settle(window)
            XCTAssertFalse(Self.scrollViews(in: host).isEmpty, "a point short scrolls: \(height) giving up \(yields)")
        }
        XCTAssertEqual(OffscreenRendererCount.windows(), 0)
    }

    /// The Schedules window holds its rows without a scroll bar when it opens, while its editor
    /// is open once the window has grown to it, and once the editor closes and the window takes
    /// its height again; it scrolls only while it grows, as the system's resize passes through
    /// heights shorter than its content.
    func testTheSchedulesWindowScrollsOnlyWhileItGrows() throws {
        let store = try store()
        let screen = { (kind: ScheduleEditKind?) in
            EngineWindowFollower.hosted(AnyView(SchedulesWindowScreen(window: self.schedulesWindow(editing: kind), store: store)))
        }
        let host = EngineWindowHost(rootView: screen(nil))
        let window = try fitted(host)
        let low = window.frame.height
        XCTAssertTrue(Self.scrollViews(in: host).isEmpty, "opened")
        host.show(screen(.weekly))
        let high = host.fittingSize.height
        XCTAssertGreaterThan(high, low)
        for step in 0...7 {
            let height = low + (high - low) * CGFloat(step) / 7
            window.setFrame(CGRect(x: 0, y: 0, width: EngineMetrics.windowWidth, height: height), display: true)
            settle(window)
            XCTAssertEqual(Self.scrollViews(in: host).isEmpty, step == 7, "at \(height) on the way to \(high)")
        }
        host.show(screen(nil))
        settle(window)
        XCTAssertEqual(window.frame.height, low, "its height again")
        XCTAssertTrue(Self.scrollViews(in: host).isEmpty, "the editor closed")
        XCTAssertEqual(OffscreenRendererCount.windows(), 0)
    }
}
