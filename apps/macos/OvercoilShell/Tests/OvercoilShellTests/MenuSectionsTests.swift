// The menu's separate sections (spec/design/visual-system.md, long content), measured in the menu
// as it is laid out and drawn: each list's most from its own rows' heights, a hidden section taking
// nothing, the order they give way in on lower screens and one list of them all at the last, the
// arrow keys crossing them with each scrolling its own list, a list keeping its place, and the thin
// indicator and the fades that stand in for the system's scroll bar however macOS shows that.

import AppKit
import OvercoilCore
@testable import OvercoilShell
import SwiftUI
import XCTest

@MainActor
final class MenuSectionsTests: ShellTestCase {
    typealias Section = EngineMenuSection

    func store() throws -> ShellStore {
        let support = FileManager.default.temporaryDirectory
            .appendingPathComponent("overcoil-menu-sections-\(getpid())-\(UUID().uuidString)")
        return ShellStore(application: try Application.open(support: support.path, uid: getuid()), effects: RecordingEffects())
    }

    static func item(_ label: String) -> MenuItemRowView {
        MenuItemRowView(label: label, detail: nil, action: .refresh)
    }

    static let long = "A command whose title is so long that it takes a second line in the menu's row"

    /// A menu with so many rows in each section, the first Needs you title on two lines when
    /// `wraps`, and the question Stop asks under the running row `asking`.
    func menu(running: Int = 0, needs: Int = 0, recent: Int = 0, wraps: Bool = false, asking: Int? = nil) -> MenuView {
        func button(_ label: String) -> WindowButtonView {
            WindowButtonView(label: label, action: .refresh, touchId: false, touchIdLabel: nil, off: false)
        }
        let question = WindowQuestionView(title: "Stop Run?", message: "Overcoil stops it now.", confirm: button("Stop"), cancel: button("Cancel"))
        return MenuView(
            icon: MenuIconView(running: running > 0, needsYou: needs > 0, label: "Overcoil"),
            title: "Overcoil", wordmark: WordmarkView(strong: "Over", rest: "coil"), chip: nil, strayCopy: nil,
            needsYouLabel: needs > 0 ? "Needs you \u{b7} \(needs)" : nil,
            needsYou: (0..<needs).map {
                WaitingPageView(page: .command(commandId: "c\($0)"), icon: .new, title: wraps && $0 == 0 ? Self.long : "Command \($0)",
                                words: "Added to your folder", open: .refresh)
            },
            runningLabel: running > 0 ? "Running" : nil,
            running: (0..<running).map {
                MenuRunView(runId: "r\($0)", title: "Run \($0)", line: "12s", open: .refresh, stop: iconButton(.stop, "Stop"),
                            stopQuestion: $0 == asking ? question : nil)
            },
            recentLabel: recent > 0 ? "Recent" : nil,
            recent: (0..<recent).map {
                MenuRecentView(runId: "e\($0)", title: "Ended \($0)", word: "Finished", tone: .success,
                               line: [.words(text: "9:00", tone: nil)], open: .refresh)
            },
            commands: Self.item("Commands"), secrets: Self.item("Secrets"), connections: Self.item("Connections"),
            schedules: Self.item("Schedules"), appearance: AppearanceSwitchView(label: "Appearance", options: []),
            openSettings: Self.item("Settings"), quit: Self.item("Quit Overcoil")
        )
    }

    /// The windows the menus are held in, made and never ordered in: a scroll view sizes what it
    /// scrolls only in a window.
    var windows: [NSWindow] = []

    override func tearDown() async throws {
        windows.forEach { $0.contentView = nil }
        windows = []
    }

    /// The menu on a screen that leaves it `height`, or bounded by none, solid so its ground is one
    /// color.
    func screen(_ menu: MenuView, _ store: ShellStore, height: CGFloat? = nil) -> AnyView {
        let screens = height.map { [CGRect(x: 0, y: 0, width: 1512, height: $0 + 2 * EngineMetrics.screenMargin)] }
        return AnyView(EngineMenuScreen(menu: menu, store: store, screens: screens ?? [])
            .environment(\._accessibilityReduceTransparency, true))
    }

    func host(_ menu: MenuView, _ store: ShellStore, height: CGFloat? = nil) async -> NSHostingView<AnyView> {
        let host = NSHostingView(rootView: screen(menu, store, height: height))
        host.appearance = NSAppearance(named: .aqua)
        host.frame = NSRect(origin: .zero, size: host.fittingSize)
        let window = NSWindow(contentRect: host.frame, styleMask: [.borderless], backing: .buffered, defer: true)
        window.isReleasedWhenClosed = false
        window.contentView = host
        windows.append(window)
        await settle(host)
        return host
    }

    /// Shows `menu` in `host` at the height it takes, as the panel does.
    func show(_ menu: MenuView, in host: NSHostingView<AnyView>, _ store: ShellStore) async {
        host.rootView = screen(menu, store)
        await settle(host)
        host.window?.setContentSize(host.fittingSize)
        await settle(host)
    }

    func settle(_ host: NSView) async {
        for _ in 0..<3 {
            host.layoutSubtreeIfNeeded()
            await withCheckedContinuation { done in DispatchQueue.main.async { done.resume() } }
        }
    }

    /// Scrolls `list` to `y`, as a wheel does.
    func scroll(_ list: NSScrollView, to y: CGFloat, _ host: NSView) async {
        list.contentView.scroll(to: NSPoint(x: 0, y: y))
        list.reflectScrolledClipView(list.contentView)
        await settle(host)
    }

    func offset(_ list: NSScrollView) -> CGFloat {
        list.contentView.bounds.minY
    }

    /// The menu's lists, top to bottom.
    func lists(_ host: NSView) -> [NSScrollView] {
        LongContentTests.scrollViews(in: host).sorted { top($0, host) < top($1, host) }
    }

    func top(_ view: NSView, _ host: NSView) -> CGFloat {
        let frame = view.convert(view.bounds, to: host)
        return host.isFlipped ? frame.minY : host.bounds.height - frame.maxY
    }

    func scrolls(_ list: NSScrollView) -> Bool {
        (list.documentView?.frame.height ?? 0) > list.contentView.bounds.height + 1
    }

    /// The height of the one list of a menu that holds nothing else.
    func whole(_ menu: MenuView, _ store: ShellStore) async throws -> CGFloat {
        let host = await host(menu, store)
        return try XCTUnwrap(lists(host).first).frame.height
    }

    func testEachListStopsAtItsMostMeasuredFromItsOwnRows() async throws {
        let store = try store()
        for (rows, make) in [
            (3, { self.menu(running: $0) }), (4, { self.menu(needs: $0) }), (5, { self.menu(recent: $0) }),
            // The first row's title on two lines makes the room for four taller.
            (4, { self.menu(needs: $0, wraps: true) }),
        ] as [(Int, (Int) -> MenuView)] {
            let most = await host(make(rows), store), more = await host(make(rows + 3), store)
            let fits = try XCTUnwrap(lists(most).first), over = try XCTUnwrap(lists(more).first)
            XCTAssertFalse(scrolls(fits), "\(rows) rows fit")
            XCTAssertTrue(scrolls(over), "\(rows + 3) scroll")
            XCTAssertEqual(over.frame.height, fits.frame.height, accuracy: 0.5, "at the height of the first \(rows)")
            XCTAssertEqual(most.frame.height, more.frame.height, accuracy: 0.5, "the menu grows no more")
            let fewer = await host(make(rows - 1), store)
            XCTAssertLessThan(fewer.frame.height, most.frame.height)
        }
        let wrapped = try await whole(menu(needs: 6, wraps: true), store), plain = try await whole(menu(needs: 6), store)
        XCTAssertGreaterThan(wrapped, plain + 10)
    }

    /// The question Stop asks shows whole, the list growing by it: 5 rows show 3 and the question.
    func testAStopQuestionGrowsItsList() async throws {
        let store = try store()
        let one = try await whole(menu(running: 1), store), asked = try await whole(menu(running: 1, asking: 0), store)
        let question = asked - one, three = try await whole(menu(running: 5), store)
        XCTAssertGreaterThan(question, 60)
        for asking in [0, 2, 4] {
            let grown = try await whole(menu(running: 5, asking: asking), store)
            XCTAssertEqual(grown, three + question, accuracy: 0.5)
        }
    }

    func testAnEmptySectionTakesNothingAndRulesStandOnlyBetweenWhatShows() async throws {
        let store = try store()
        let empty = await host(menu(), store)
        let bare = empty.frame.height
        XCTAssertTrue(lists(empty).isEmpty)
        // Each alone over the foot rows' rule, then every set of them the sum of its own.
        func alone(_ menu: MenuView) async -> CGFloat { await host(menu, store).frame.height - bare }
        let running = await alone(menu(running: 1)), needs = await alone(menu(needs: 1)), recent = await alone(menu(recent: 1))
        for (menu, sections, height) in [
            (menu(running: 1, needs: 1), 2, running + needs), (menu(running: 1, recent: 1), 2, running + recent),
            (menu(needs: 1, recent: 1), 2, needs + recent), (menu(running: 1, needs: 1, recent: 1), 3, running + needs + recent),
        ] {
            let host = await host(menu, store)
            XCTAssertEqual(lists(host).count, sections)
            // One rule for each: the head's stands for the first section's and the foot rows' is
            // the first's own in `alone`.
            XCTAssertEqual(host.frame.height - bare, height, accuracy: 1)
        }
    }

    // MARK: Giving way

    /// A row at a time, Needs you to 2, Recent to 3, Running to 2, then each to 1 in that order.
    func testTheSectionsGiveWayInOrder() {
        let sections = [(Section.running, 5), (.needsYou, 6), (.recent, 5)].map { section, rows in
            EngineMenuSections.Measured(section: section, around: 10, rows: rows, list: { CGFloat($0) * 50 })
        }
        let order = [[3, 4, 5], [3, 3, 5], [3, 2, 5], [3, 2, 4], [3, 2, 3], [2, 2, 3], [2, 1, 3], [2, 1, 2], [2, 1, 1], [1, 1, 1]]
        for (index, shown) in order.enumerated() {
            let height = CGFloat(30 + shown.reduce(0, +) * 50)
            XCTAssertEqual(EngineMenuSections.shown(sections, room: height), shown)
            XCTAssertEqual(EngineMenuSections.shown(sections, room: height - 0.5), shown, "a pixel's rounding gives nothing way")
            if index + 1 < order.count {
                XCTAssertEqual(EngineMenuSections.shown(sections, room: height - 2), order[index + 1])
            }
        }
        XCTAssertEqual(EngineMenuSections.shown(sections, room: nil), [1, 1, 1])
        XCTAssertEqual(EngineMenuSections.shown(sections, room: .infinity), [3, 4, 5])
        // A section with fewer rows than it may show gives way only from what it has.
        let few = [EngineMenuSections.Measured(section: .needsYou, around: 10, rows: 1, list: { CGFloat($0) * 50 }), sections[2]]
        XCTAssertEqual(EngineMenuSections.shown(few, room: 200), [1, 2])
    }

    func testTheMenuFitsEachScreenWithItsHeadAndFootRowsWhole() async throws {
        let store = try store()
        let crowded = menu(running: 5, needs: 6, recent: 5)
        let bare = await host(menu(), store).frame.height
        let free = await host(crowded, store)
        XCTAssertEqual(lists(free).count, 3)
        // Row heights: a Running or Needs you row with its gap, and a Recent one.
        let needsOne = try await whole(menu(needs: 1), store), needsTwo = try await whole(menu(needs: 2), store)
        let recentOne = try await whole(menu(recent: 1), store), recentTwo = try await whole(menu(recent: 2), store)
        let row = needsTwo - needsOne, small = recentTwo - recentOne
        for (given, needs, recent, running) in [(0, 0, 0, 0), (1, 1, 0, 0), (2, 2, 0, 0), (3, 2, 2, 0), (4, 2, 2, 1), (5, 3, 4, 2)] {
            let height = free.frame.height - CGFloat(needs + running) * row - CGFloat(recent) * small
            let menu = await host(crowded, store, height: height + 0.5)
            XCTAssertEqual(menu.frame.height, height, accuracy: 1, "step \(given)")
            XCTAssertLessThanOrEqual(menu.frame.height, height + 1)
            XCTAssertEqual(lists(menu).count, 3)
            let shown = lists(menu).map(\.frame.height), all = lists(free).map(\.frame.height)
            XCTAssertEqual(all[0] - shown[0], CGFloat(running) * row, accuracy: 1, "Running at step \(given)")
            XCTAssertEqual(all[1] - shown[1], CGFloat(needs) * row, accuracy: 1, "Needs you at step \(given)")
            XCTAssertEqual(all[2] - shown[2], CGFloat(recent) * small, accuracy: 1, "Recent at step \(given)")
        }
        // Too low for a row of each: one list of all three, the head and the foot rows whole.
        let least = free.frame.height - 5 * row - 4 * small
        let low = await host(crowded, store, height: least - 20)
        XCTAssertEqual(lists(low).count, 1)
        XCTAssertEqual(low.frame.height, least - 20, accuracy: 1)
        XCTAssertEqual(try XCTUnwrap(lists(low).first).frame.height + bare + 1, low.frame.height, accuracy: 1)
        XCTAssertTrue(scrolls(try XCTUnwrap(lists(low).first)))
    }

    // MARK: The indicator and the fades

    func testAListScrollsWithNoSystemBarAndKeepsTheRowsWidth() async throws {
        // As when macOS is set to always show scroll bars, which gives a bar room of its own.
        let defaults = UserDefaults.standard
        let kept = defaults.volatileDomain(forName: UserDefaults.argumentDomain)
        defaults.setVolatileDomain(kept.merging(["AppleShowScrollBars": "Always"]) { $1 }, forName: UserDefaults.argumentDomain)
        defer { defaults.setVolatileDomain(kept, forName: UserDefaults.argumentDomain) }
        let host = await host(menu(running: 5, needs: 6, recent: 2), try store())
        let lists = lists(host)
        XCTAssertEqual(lists.count, 3)
        for list in lists {
            list.scrollerStyle = .legacy
            list.tile()
            XCTAssertFalse(list.hasVerticalScroller && list.verticalScroller?.isHidden == false)
            XCTAssertEqual(list.contentView.frame.width, EngineMetrics.menuWidth)
            XCTAssertEqual(list.documentView?.frame.width, EngineMetrics.menuWidth)
        }
        XCTAssertEqual(lists.map(scrolls), [true, true, false])
    }

    func testTheIndicatorSaysWhereTheListIs() throws {
        // Four rows of 52 of six: 3 clear of both ends, as long as what shows is of the whole.
        let top = try XCTUnwrap(EngineListIndicator.bar(0...208, height: 312))
        XCTAssertEqual(top.top, 3)
        XCTAssertEqual(top.length, 202 * 208 / 312, accuracy: 0.01)
        let bottom = try XCTUnwrap(EngineListIndicator.bar(104...312, height: 312))
        XCTAssertEqual(bottom.top + bottom.length, 309, accuracy: 0.01)
        XCTAssertNil(EngineListIndicator.bar(0...208, height: 208))
        XCTAssertNil(EngineListIndicator.bar(0...208, height: 208.5), "a pixel's rounding scrolls nothing")
        XCTAssertEqual(try XCTUnwrap(EngineListIndicator.bar(0...52, height: 5200)).length, EngineListIndicator.least)
        XCTAssertEqual(EngineListIndicator.width, 4)
        XCTAssertEqual(EngineListIndicator.inset, 3)
        // A list held past its end draws as one at it.
        XCTAssertEqual(EngineShownPart<EmptyView>.shown(CGRect(x: 0, y: -30, width: 1, height: 100), height: 300), 0...100)
        XCTAssertEqual(EngineShownPart<EmptyView>.shown(CGRect(x: 0, y: 230, width: 1, height: 100), height: 300), 200...300)
        XCTAssertEqual(EngineListFade.edge(past: 0), 1)
        XCTAssertEqual(EngineListFade.edge(past: 6), 0.5)
        XCTAssertEqual(EngineListFade.edge(past: 40), 0)
        XCTAssertEqual(EngineListFade.length, 12)
    }

    /// `host` drawn at 2 pixels to the point.
    func drawn(_ host: NSView) throws -> NSBitmapImageRep {
        host.layoutSubtreeIfNeeded()
        let bitmap = try XCTUnwrap(NSBitmapImageRep(
            bitmapDataPlanes: nil, pixelsWide: Int(host.bounds.width * 2), pixelsHigh: Int(host.bounds.height * 2), bitsPerSample: 8,
            samplesPerPixel: 4, hasAlpha: true, isPlanar: false, colorSpaceName: .deviceRGB, bytesPerRow: 0, bitsPerPixel: 0
        ))
        bitmap.size = host.bounds.size
        host.cacheDisplay(in: host.bounds, to: bitmap)
        return bitmap
    }

    /// The rows, in points, where the column at `x` isn't the ground its first point has.
    func inked(_ bitmap: NSBitmapImageRep, x: CGFloat, _ rows: ClosedRange<CGFloat>) throws -> ClosedRange<CGFloat>? {
        func value(_ y: Int) throws -> CGFloat { try XCTUnwrap(bitmap.colorAt(x: Int(x * 2), y: y)).brightnessComponent }
        let ground = try value(Int(rows.lowerBound * 2))
        let inked = try (Int(rows.lowerBound * 2)..<Int(rows.upperBound * 2)).filter { abs(try value($0) - ground) > 0.05 }
        return inked.first.flatMap { first in inked.last.map { CGFloat(first) / 2...CGFloat($0 + 1) / 2 } }
    }

    func testTheIndicatorIsDrawnAtTheMenusEdgeWhileAListScrolls() async throws {
        let store = try store()
        let host = await host(menu(needs: 6), store)
        let list = try XCTUnwrap(lists(host).first)
        let room = top(list, host)...(top(list, host) + list.frame.height)
        let atTop = try XCTUnwrap(inked(drawn(host), x: 363, room), "the indicator")
        XCTAssertEqual(atTop.lowerBound, room.lowerBound + 3, accuracy: 1)
        XCTAssertNil(try inked(drawn(host), x: 360, room), "no wider than 4, 3 from the edge")
        XCTAssertNil(try inked(drawn(host), x: 366, room))

        // Scrolled to its end, it stands at the end.
        await scroll(list, to: try XCTUnwrap(list.documentView).frame.height - list.contentView.bounds.height, host)
        let atEnd = try XCTUnwrap(inked(drawn(host), x: 363, room))
        XCTAssertEqual(atEnd.upperBound, room.upperBound - 3, accuracy: 1)

        // A list that fits has none.
        let fits = await self.host(menu(needs: 4), store)
        XCTAssertNil(try inked(drawn(fits), x: 363, room))
    }

    // MARK: The keyboard and what arrives

    func testTheArrowKeysPassThroughEveryRowInTheShownOrder() throws {
        let screen = EngineMenuScreen(menu: menu(running: 2, needs: 5, recent: 2), store: try store())
        let needs = screen.menu.needsYou.map(EngineMenuScreen.needsKey)
        let keys = ["running-r0", "running-r1"] + needs + ["recent-e0", "recent-e1"]
            + ["commands", "secrets", "connections", "schedules", "settings", "quit"]
        XCTAssertEqual(screen.rows.map(\.key), keys)
        // Down from no row reaches each once and stays at the last, and up the same back.
        var at: String?
        for key in keys + ["quit"] {
            at = EngineMenuScreen.next(from: at, by: 1, in: keys)
            XCTAssertEqual(at, key)
        }
        for key in keys.dropLast().reversed() + ["running-r0"] {
            at = EngineMenuScreen.next(from: at, by: -1, in: keys)
            XCTAssertEqual(at, key)
        }
        XCTAssertEqual(EngineMenuScreen.next(from: nil, by: -1, in: keys), "quit")
        XCTAssertNil(EngineMenuScreen.next(from: nil, by: 1, in: []))
    }

    /// What the menu brings into view, as a row the arrow keys reach, scrolls in its own list: here
    /// the question Stop asks under the last of five runs.
    func testWhatIsBroughtIntoViewScrollsItsOwnListAlone() async throws {
        let store = try store()
        let host = await host(menu(running: 5, needs: 6, recent: 5), store)
        XCTAssertEqual(lists(host).map(offset), [0, 0, 0])
        await show(menu(running: 5, needs: 6, recent: 5, asking: 4), in: host, store)
        let lists = lists(host), running = try XCTUnwrap(lists.first)
        XCTAssertEqual(offset(running) + running.contentView.bounds.height, try XCTUnwrap(running.documentView).frame.height, accuracy: 1,
                       "the question shows whole at the list's end")
        XCTAssertEqual(lists.dropFirst().map(offset), [0, 0])
    }

    func testAScrolledListKeepsItsPlaceAsRowsArriveAndStartsAtItsTopWhenTheMenuReopens() async throws {
        let store = try store()
        let host = await host(menu(needs: 6, recent: 2), store)
        await scroll(lists(host)[0], to: 60, host)
        XCTAssertEqual(offset(lists(host)[0]), 60)
        // A run starts, whose section comes in above, a seventh joins, and one leaves again.
        for (menu, index) in [(menu(running: 1, needs: 6, recent: 2), 1), (menu(running: 1, needs: 7, recent: 2), 1), (menu(needs: 6, recent: 3), 0)] {
            await show(menu, in: host, store)
            XCTAssertEqual(offset(lists(host)[index]), 60, accuracy: 0.5)
        }
        func watcher(_ view: NSView) -> EngineMenuOpeningsView? {
            (view as? EngineMenuOpeningsView) ?? view.subviews.lazy.compactMap(watcher).first
        }
        let openings = try XCTUnwrap(watcher(host))
        openings.showing(true)
        await settle(host)
        XCTAssertEqual(offset(lists(host)[0]), 60, accuracy: 0.5)
        openings.showing(false)
        await settle(host)
        XCTAssertEqual(lists(host).map(offset), [0, 0])
    }

    /// A section that arrives once the menu was laid out takes its room at once.
    func testASectionThatArrivesLaterGetsItsWholeRoom() async throws {
        let store = try store()
        let host = await host(menu(), store)
        for full in [menu(needs: 6), menu(running: 1, needs: 6), menu(running: 4, needs: 6, recent: 5)] {
            host.rootView = screen(full, store)
            let wanted = host.fittingSize.height
            let fresh = await self.host(full, store)
            XCTAssertEqual(wanted, fresh.frame.height, accuracy: 0.5, "asked for on the first pass")
            await show(full, in: host, store)
            XCTAssertEqual(lists(host).map(\.frame.height), lists(fresh).map(\.frame.height))
        }
    }
}
