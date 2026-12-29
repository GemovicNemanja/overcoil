// A long text folded in its panel (spec/design/visual-system.md, folded text): whether it is long
// is its lines as they wrap, a folded one shows its first lines fading out over its row, and a
// panel folded again brings its heading back; and a window's body that scrolls does so with the
// thin indicator and never the system's bar. Drawn with no window on the screen.

import AppKit
import OvercoilCore
@testable import OvercoilShell
import SwiftUI
import XCTest

@MainActor
final class FoldedTextTests: ShellTestCase {
    static let inner = EngineMetrics.windowWidth - 2 * EngineMetrics.bodyAcross
    static let line = 13 * EngineLeading.relaxed

    func store() throws -> ShellStore {
        let support = FileManager.default.temporaryDirectory
            .appendingPathComponent("overcoil-folded-text-\(getpid())-\(UUID().uuidString)")
        let application = try Application.open(support: support.path, uid: getuid())
        return ShellStore(application: application, effects: RecordingEffects())
    }

    func fold(_ open: Bool, whole: UInt32 = 8, first: UInt32 = 6) -> ResultFoldView {
        ResultFoldView(open: open, label: open ? "Show less" : "Show all 41 lines", state: open ? "Expanded" : "Collapsed",
                       action: .refresh, wholeLines: whole, firstLines: first)
    }

    func panel(_ text: String, _ fold: ResultFoldView?) -> CGFloat {
        let view = ResultFileText(name: "Report", text: text, fold: fold, palette: .light, send: { _ in }) {
            ResultOpenButton(label: "Open", palette: .light) {}
        }
        let host = NSHostingView(rootView: view.engineCanvas(width: Self.inner))
        XCTAssertEqual(host.fittingSize.width, Self.inner)
        return host.fittingSize.height
    }

    static func lines(_ count: Int) -> String {
        (1...count).map { "line \($0)" }.joined(separator: "\n")
    }

    /// The heading and its rule, 16 over the text.
    static let above: CGFloat = 1 + 10 + 32 + 10 + 1 + 16

    func testATextUpToItsBoundShowsWholeWithNoRow() {
        for (whole, first) in [(8, 6), (20, 16)] as [(UInt32, UInt32)] {
            let short = panel(Self.lines(Int(whole)), fold(false, whole: whole, first: first))
            XCTAssertEqual(short, panel(Self.lines(Int(whole)), nil), "\(whole) lines have no row and no fade")
            XCTAssertEqual(short, Self.above + CGFloat(whole) * Self.line + 17, accuracy: 1)
            // One more line folds it to its first ones over the row's 40 and its rule.
            let long = panel(Self.lines(Int(whole) + 1), fold(false, whole: whole, first: first))
            XCTAssertEqual(long, Self.above + CGFloat(first) * Self.line + 41, accuracy: 1)
            let open = panel(Self.lines(Int(whole) + 1), fold(true, whole: whole, first: first))
            XCTAssertEqual(open, Self.above + CGFloat(whole + 1) * Self.line + 17 + 41, accuracy: 2)
        }
    }

    /// One line of the file that wraps over many is as long as it is drawn.
    func testAWrappedLineCountsAsItIsDrawn() {
        let folded = panel(LongContentTests.prose(2000), fold(false))
        XCTAssertEqual(folded, Self.above + 6 * Self.line + 41, accuracy: 1)
        XCTAssertGreaterThan(panel(LongContentTests.prose(2000), fold(true)), folded + 10 * Self.line)
    }

    /// The mask is whole over a text that shows whole, and over a folded one until its last 48
    /// points, where it goes to nothing: it is no strip of a color, so it holds on any fill.
    func testTheFadeIsAMask() throws {
        func opacity(_ limits: EngineFoldLimits, lines: Int, at y: CGFloat) throws -> CGFloat {
            let natural = CGFloat(lines) * Self.line
            let host = NSHostingView(rootView: EngineFoldFade(limits: limits, natural: natural).frame(width: 20, height: natural))
            host.frame = NSRect(x: 0, y: 0, width: 20, height: natural)
            host.layoutSubtreeIfNeeded()
            let bitmap = try XCTUnwrap(host.bitmapImageRepForCachingDisplay(in: host.bounds))
            host.cacheDisplay(in: host.bounds, to: bitmap)
            let scale = CGFloat(bitmap.pixelsHigh) / natural
            return try XCTUnwrap(bitmap.colorAt(x: 10, y: Int(y * scale))).alphaComponent
        }
        let folded = EngineFoldLimits(line: Self.line, whole: 8, first: 6, open: false, below: 17)
        let end = 6 * Self.line
        XCTAssertEqual(try opacity(folded, lines: 41, at: end - 50), 1, accuracy: 0.02)
        XCTAssertEqual(try opacity(folded, lines: 41, at: end - 24), 0.5, accuracy: 0.06)
        XCTAssertLessThan(try opacity(folded, lines: 41, at: end - 1), 0.06)
        XCTAssertEqual(try opacity(folded, lines: 8, at: 8 * Self.line - 2), 1, accuracy: 0.02, "short text has no fade")
        let open = EngineFoldLimits(line: Self.line, whole: 8, first: 6, open: true, below: 17)
        XCTAssertEqual(try opacity(open, lines: 41, at: end - 1), 1, accuracy: 0.02)
    }

    // MARK: The body

    func result(_ text: String, open: Bool, and more: [ResultFileView] = []) -> ResultWindowView {
        let button = WindowButtonView(label: "Done", action: .refresh, touchId: false, touchIdLabel: nil, off: false)
        let file = ResultFileView(name: "Report", folder: "", openLabel: "Open", open: .openPath(path: "/tmp/r"), text: text, fold: fold(open))
        return ResultWindowView(
            windowTitle: "Result", runId: "r1", chip: "Finished", chipTone: .success, running: false,
            line: [.words(text: "9:00", tone: nil)], title: "Morning", summary: LongContentTests.prose(900),
            outcome: nil, checksTitle: nil, checksCaption: nil, checks: [], output: nil, didntStart: nil,
            files: [file] + more, links: [], runAgain: nil, review: nil, copyDetails: button, done: button, fixWith: nil, refusal: nil
        )
    }

    /// A window made and never ordered in, its content `view`, as tall as it asks up to 800.
    func window(_ host: EngineWindowHost) throws -> NSWindow {
        let surface = try XCTUnwrap(EngineSurface.all.first { $0.key == "result" })
        host.safeAreaRegions = []
        let window = EngineWindowFollower.window(for: surface, host: host, title: "", deferred: true)
        fit(window, host)
        return window
    }

    func fit(_ window: NSWindow, _ host: EngineWindowHost) {
        window.setFrame(CGRect(x: 0, y: 0, width: EngineMetrics.windowWidth, height: host.fittingSize.height), display: true)
        settle(window)
    }

    func settle(_ window: NSWindow, _ seconds: TimeInterval = 0.05) {
        window.layoutIfNeeded()
        RunLoop.main.run(until: Date(timeIntervalSinceNow: seconds))
        window.layoutIfNeeded()
    }

    /// Folding a text whose heading had scrolled away shows the heading again, at the top of
    /// the body; the window takes 800 with either, since its summary is long.
    func testFoldingBringsTheHeadingBack() throws {
        let store = try store()
        // A second text keeps the body longer than the window once the first is folded.
        func screen(_ open: Bool) -> AnyView {
            let more = ResultFileView(name: "More", folder: "", openLabel: "Open", open: .openPath(path: "/tmp/m"), text: Self.lines(60), fold: fold(true))
            let view = result(Self.lines(120), open: open, and: [more])
            return EngineWindowFollower.hosted(AnyView(ResultWindowScreen(result: view, store: store)))
        }
        let host = EngineWindowHost(rootView: screen(true))
        let window = try window(host)
        XCTAssertEqual(window.frame.height, EngineMetrics.windowMaxHeight)
        let scroll = try XCTUnwrap(LongContentTests.scrollViews(in: host).first)
        scroll.contentView.scroll(to: NSPoint(x: 0, y: 2000))
        scroll.reflectScrolledClipView(scroll.contentView)
        settle(window, 0.2)
        XCTAssertGreaterThan(scroll.contentView.bounds.minY, 1500)
        host.show(screen(false))
        settle(window, 0.8)
        // The heading is under the head and the summary, which a body scrolled to it leaves above.
        let top = scroll.contentView.bounds.minY
        XCTAssertGreaterThan(top, 100)
        XCTAssertLessThan(top, 600)
        XCTAssertEqual(OffscreenRendererCount.windows(), 0)
    }

    /// With macOS set to always show scroll bars, a window's body that scrolls still shows none
    /// and keeps its width, and draws the thin indicator 3 from its edge.
    func testABodyScrollsWithTheThinIndicatorAlone() throws {
        let defaults = UserDefaults.standard
        let kept = defaults.volatileDomain(forName: UserDefaults.argumentDomain)
        defaults.setVolatileDomain(kept.merging(["AppleShowScrollBars": "Always"]) { $1 }, forName: UserDefaults.argumentDomain)
        defer { defaults.setVolatileDomain(kept, forName: UserDefaults.argumentDomain) }
        let host = EngineWindowHost(rootView: EngineWindowFollower.hosted(AnyView(ResultWindowScreen(result: result(Self.lines(120), open: true), store: try store()))))
        host.appearance = NSAppearance(named: .aqua)
        let window = try window(host)
        let scrolls = LongContentTests.scrollViews(in: host)
        XCTAssertEqual(scrolls.count, 1)
        let scroll = try XCTUnwrap(scrolls.first)
        scroll.scrollerStyle = .legacy
        scroll.tile()
        settle(window)
        XCTAssertFalse(LongContentTests.showsBar(scroll))
        XCTAssertEqual(scroll.contentView.frame.width, EngineMetrics.windowWidth)
        XCTAssertEqual(scroll.documentView?.frame.width, EngineMetrics.windowWidth)
        let bitmap = try XCTUnwrap(host.bitmapImageRepForCachingDisplay(in: host.bounds))
        host.cacheDisplay(in: host.bounds, to: bitmap)
        let scale = CGFloat(bitmap.pixelsWide) / host.bounds.width
        func brightness(_ fromEdge: CGFloat) throws -> CGFloat {
            let color = try XCTUnwrap(bitmap.colorAt(x: Int((EngineMetrics.windowWidth - fromEdge) * scale), y: Int(60 * scale)))
            return try XCTUnwrap(color.usingColorSpace(.sRGB)).brightnessComponent
        }
        XCTAssertLessThan(try brightness(5), try brightness(12) - 0.1, "the indicator, 4 wide, 3 from the edge")
        XCTAssertEqual(try brightness(1.5), try brightness(12), accuracy: 0.03)
        XCTAssertEqual(try brightness(9), try brightness(12), accuracy: 0.03)
        XCTAssertEqual(OffscreenRendererCount.windows(), 0)
    }
}
