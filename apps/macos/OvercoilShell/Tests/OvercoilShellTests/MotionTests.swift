// The shell's motion (spec/design/visual-system.md, motion): the tokens' springs and their Reduce
// Motion fallbacks as plain values, the Appearance switch's two edges stepped on a stand-in ticker
// with time as an argument, the switch's one thumb and still labels drawn with no window, and
// that no other source names a spring, a curve or a duration. What a test can't judge is the feel,
// which the owner checks on the installed build.

import AppKit
import OvercoilCore
@testable import OvercoilShell
import SwiftUI
import XCTest

@MainActor
final class MotionTests: ShellTestCase {
    typealias Edges = EngineEdgeSprings.Edges

    static let full = EngineMotionLook(reduceMotion: false)
    static let reduced = EngineMotionLook(reduceMotion: true)

    // MARK: Tokens

    func testTheTokensAreTheSpecsSprings() {
        let springs: [(Spring, TimeInterval, Double)] = [
            (EngineMotion.selectFront, 0.26, 0.12),
            (EngineMotion.selectBack, 0.36, 0),
            (EngineMotion.state, 0.24, 0),
            (EngineMotion.revealIn, 0.3, 0),
            (EngineMotion.revealOut, 0.2, 0),
            (EngineMotion.list, 0.35, 0),
        ]
        for (spring, duration, bounce) in springs {
            XCTAssertEqual(spring.duration, duration, accuracy: 1e-9)
            XCTAssertEqual(spring.bounce, bounce, accuracy: 1e-9)
        }
        XCTAssertEqual(EngineMotion.pressedOpacity, 0.85)
        XCTAssertEqual(EngineMotion.pressRelease, 0.12)
        XCTAssertEqual(EngineMotion.fade, 0.15)
        XCTAssertEqual(EngineMotion.rise, 6)
        XCTAssertEqual(EngineMotion.drop, 4)
    }

    /// The front edge is the stiffer spring, only it has any bounce, and everything that leaves
    /// is quicker than what arrives.
    func testOnlyTheSelectionsFrontEdgeBouncesAndExitsAreFaster() {
        XCTAssertGreaterThan(EngineMotion.selectFront.stiffness, EngineMotion.selectBack.stiffness)
        let others = [EngineMotion.selectBack, EngineMotion.state, EngineMotion.revealIn, EngineMotion.revealOut, EngineMotion.list]
        XCTAssertGreaterThan(EngineMotion.selectFront.bounce, 0)
        XCTAssertTrue(others.allSatisfy { $0.bounce == 0 }, "every other spring has no bounce")
        XCTAssertLessThan(EngineMotion.revealOut.duration, EngineMotion.revealIn.duration)
        XCTAssertLessThan(EngineMotion.fadeOut, EngineMotion.fade)
        XCTAssertLessThan(EngineMotion.tooltipOut, EngineMotion.tooltipIn)
        // Small things move faster than large ones.
        XCTAssertLessThan(EngineMotion.state.duration, EngineMotion.revealIn.duration)
        XCTAssertLessThan(EngineMotion.revealIn.duration, EngineMotion.list.duration)
    }

    func testEachTokenResolvesToItsSpringOrItsReduceMotionFallback() {
        XCTAssertEqual(EngineMotion.animation(.select, Self.full), .spring(EngineMotion.selectBack))
        XCTAssertEqual(EngineMotion.animation(.state, Self.full), .spring(EngineMotion.state))
        XCTAssertEqual(EngineMotion.animation(.reveal, Self.full), .spring(EngineMotion.revealIn))
        XCTAssertEqual(EngineMotion.exit(.reveal, Self.full), .spring(EngineMotion.revealOut))
        XCTAssertEqual(EngineMotion.animation(.list, Self.full), .spring(EngineMotion.list))
        XCTAssertEqual(EngineMotion.animation(.press, Self.full), .easeOut(duration: 0.12))

        XCTAssertEqual(EngineMotion.animation(.select, Self.reduced), .easeInOut(duration: 0.15))
        XCTAssertEqual(EngineMotion.animation(.state, Self.reduced), .easeInOut(duration: 0.15))
        XCTAssertEqual(EngineMotion.animation(.reveal, Self.reduced), .easeOut(duration: 0.15))
        XCTAssertEqual(EngineMotion.exit(.reveal, Self.reduced), .easeIn(duration: 0.1))
        XCTAssertEqual(EngineMotion.animation(.list, Self.reduced), .easeInOut(duration: 0.15))
        XCTAssertEqual(EngineMotion.animation(.press, Self.reduced), .easeOut(duration: 0.12), "opacity is not motion")
    }

    /// An arriving view is drawn by one modifier from nothing to in place: transparent and moved
    /// its distance from its edge at the start, opaque and in place at the end.
    func testAnArrivalGoesFromItsEdgeToItsPlace() throws {
        func drawn(_ progress: Double, _ edge: VerticalEdge) -> CGRect {
            var frame = CGRect.zero
            // Read from inside, where the arrival's offset moves what it draws.
            let view = Color.red.frame(width: 10, height: 10)
                .onGeometryChange(for: CGRect.self) { $0.frame(in: .global) } action: { frame = $0 }
                .modifier(EngineArrival(progress: progress, distance: 6, edge: edge))
                .frame(width: 10, height: 30)
            let host = NSHostingView(rootView: view)
            host.frame = CGRect(x: 0, y: 0, width: 10, height: 30)
            host.layoutSubtreeIfNeeded()
            RunLoop.main.run(until: Date(timeIntervalSinceNow: 0.02))
            return frame
        }
        let placed = drawn(1, .top)
        XCTAssertEqual(drawn(0, .top).minY, placed.minY - 6, accuracy: 0.01, "a row comes down from the top")
        XCTAssertEqual(drawn(0, .bottom).minY, placed.minY + 6, accuracy: 0.01, "a strip comes up from the footer")
        XCTAssertEqual(drawn(0.5, .top).minY, placed.minY - 3, accuracy: 0.01)
    }

    // MARK: The selection's two edges

    /// Stands in for the display link: it ticks only when a test fires it.
    final class ManualTicker: EngineTicking {
        private var tick: (@MainActor (TimeInterval) -> Void)?
        private(set) var starts = 0
        private(set) var rate: Double?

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

    /// Three options as the glass menu lays out System, Light and Dark: not as wide as each other.
    static let options = [Edges(leading: 0, trailing: 56), Edges(leading: 58, trailing: 100), Edges(leading: 102, trailing: 142)]

    /// Three options as wide as each other, 50 apart: the spec's one option's move.
    static let even = [Edges(leading: 0, trailing: 44), Edges(leading: 50, trailing: 94), Edges(leading: 100, trailing: 144)]

    /// A thumb placed on `from`, then sent to `to`, stepped at 120 Hz from time 0 until `until`:
    /// the edges at each tick, and the time each was put up.
    func run(_ options: [Edges], from: Int, to: Int, until: TimeInterval) -> (springs: EngineEdgeSprings, ticker: ManualTicker, frames: [(TimeInterval, Edges)]) {
        let ticker = ManualTicker()
        let springs = EngineEdgeSprings(ticker: ticker)
        springs.follow(options[from], chosen: from, reduceMotion: false)
        springs.follow(options[to], chosen: to, reduceMotion: false)
        var frames: [(TimeInterval, Edges)] = []
        var time: TimeInterval = 0
        while time <= until, ticker.isRunning {
            time += 1 / 120
            ticker.fire(at: time)
            frames.append((time, springs.edges ?? options[from]))
        }
        return (springs, ticker, frames)
    }

    /// One option's move, 50 between options as wide as each other: the thumb stretches by about
    /// 11, the front edge ahead of the back by that much, and never shrinks below its width.
    func testTheThumbStretchesByAboutAQuarterOfTheWay() {
        for (from, to) in [(0, 1), (1, 0), (1, 2), (2, 1)] {
            let (_, _, frames) = run(Self.even, from: from, to: to, until: 2)
            let width = Self.even[0].width
            let stretch = frames.map { $0.1.width - width }.max() ?? 0
            XCTAssertGreaterThan(stretch, 8, "\(from) to \(to): the thumb stretches")
            XCTAssertLessThan(stretch, 14, "\(from) to \(to): by about a quarter of the way")
            XCTAssertTrue(frames.allSatisfy { $0.1.width > width - 0.5 }, "\(from) to \(to): and never shrinks")
        }
    }

    func testTheThumbKeepsItsShapeAndSettlesWithinTheBound() throws {
        for (from, to) in [(0, 1), (1, 0), (1, 2), (2, 1), (0, 2), (2, 0)] {
            let (springs, ticker, frames) = run(Self.options, from: from, to: to, until: 2)
            let start = Self.options[from], end = Self.options[to]
            XCTAssertTrue(frames.allSatisfy { $0.1.leading < $0.1.trailing }, "its edges never cross")
            // The front edge, the one in the direction of travel, overshoots by less than a point.
            let right = end.center > start.center
            let overshoot = frames.map { right ? $0.1.trailing - end.trailing : end.leading - $0.1.leading }.max() ?? 0
            XCTAssertLessThan(overshoot, 1, "\(from) to \(to): its front barely overshoots")
            let late = frames.filter { $0.0 >= 0.45 }
            XCTAssertTrue(late.allSatisfy { abs($0.1.leading - end.leading) < 0.5 && abs($0.1.trailing - end.trailing) < 0.5 },
                          "\(from) to \(to): both edges are within half a point by 0.45 s")
            XCTAssertFalse(ticker.isRunning, "the ticker stops once it settles")
            XCTAssertEqual(springs.edges, end, "and the edges rest on their target")
            XCTAssertEqual(ticker.starts, 1)
            XCTAssertEqual(ticker.rate, EngineMotion.selectRate)
        }
    }

    func testTheEdgeThatLeadsTheWayTakesTheFrontSpring() {
        let rightward = EngineEdgeSprings.springs(from: Self.options[0], to: Self.options[2])
        XCTAssertEqual(rightward.trailing, EngineMotion.selectFront)
        XCTAssertEqual(rightward.leading, EngineMotion.selectBack)
        let leftward = EngineEdgeSprings.springs(from: Self.options[2], to: Self.options[0])
        XCTAssertEqual(leftward.leading, EngineMotion.selectFront)
        XCTAssertEqual(leftward.trailing, EngineMotion.selectBack)
    }

    /// A new choice mid-flight carries each edge on from where it is at the speed it has, its
    /// springs swapped for the new direction, and the next ticks move on without a jump.
    func testANewChoiceMidFlightCarriesEachEdgeOn() throws {
        let ticker = ManualTicker()
        let springs = EngineEdgeSprings(ticker: ticker)
        springs.follow(Self.options[0], chosen: 0, reduceMotion: false)
        springs.follow(Self.options[2], chosen: 2, reduceMotion: false)
        var time: TimeInterval = 0
        for _ in 0..<12 {
            time += 1 / 120
            ticker.fire(at: time)
        }
        let flying = try XCTUnwrap(springs.edges)
        let speed = springs.velocity
        XCTAssertGreaterThan(speed.trailing, 0, "it is on its way right")
        springs.follow(Self.options[0], chosen: 0, reduceMotion: false)
        XCTAssertEqual(springs.edges, flying, "a new choice moves nothing at once")
        XCTAssertEqual(springs.velocity, speed, "and keeps each edge's speed")
        XCTAssertEqual(springs.springs.leading, EngineMotion.selectFront, "the leading edge now leads the way")
        XCTAssertEqual(ticker.starts, 1, "the ticker it was on goes on")
        time += 1 / 120
        ticker.fire(at: time)
        let next = try XCTUnwrap(springs.edges)
        XCTAssertLessThan(abs(next.trailing - flying.trailing), abs(speed.trailing) / 120 * 1.5,
                          "the next tick moves on from where it was at about the speed it had")
        while ticker.isRunning, time < 3 {
            time += 1 / 120
            ticker.fire(at: time)
        }
        XCTAssertEqual(springs.edges, Self.options[0], "it settles on the new choice")
    }

    func testPlacementWithoutAChoiceAndUnderReduceMotionDoesNotMove() {
        let ticker = ManualTicker()
        let springs = EngineEdgeSprings(ticker: ticker)
        springs.follow(Self.options[1], chosen: 1, reduceMotion: false)
        XCTAssertEqual(springs.edges, Self.options[1], "the first placement is where the choice is")
        XCTAssertFalse(ticker.isRunning, "and starts no ticker")
        let wider = Edges(leading: 58, trailing: 104)
        springs.follow(wider, chosen: 1, reduceMotion: false)
        XCTAssertEqual(springs.edges, wider, "a frame that moved for another reason is followed at once")
        XCTAssertFalse(ticker.isRunning)
        springs.follow(Self.options[2], chosen: 2, reduceMotion: true)
        XCTAssertEqual(springs.edges, Self.options[2], "Reduce Motion puts the thumb there at once, and the switch fades")
        XCTAssertFalse(ticker.isRunning)
        XCTAssertEqual(ticker.starts, 0)
        springs.follow(Self.options[0], chosen: 0, reduceMotion: false)
        XCTAssertTrue(springs.isMoving, "a new choice moves it")
        springs.jump(to: Self.options[0])
        XCTAssertFalse(springs.isMoving, "a jump stops it")
    }

    // MARK: The switch

    func store() throws -> ShellStore {
        let support = FileManager.default.temporaryDirectory
            .appendingPathComponent("overcoil-motion-\(getpid())-\(UUID().uuidString)")
        let application = try Application.open(support: support.path, uid: getuid())
        return ShellStore(application: application, effects: RecordingEffects())
    }

    static func appearance(chosen: Int) -> AppearanceSwitchView {
        AppearanceSwitchView(label: "Appearance", options: ["System", "Light", "Dark"].enumerated().map { index, label in
            AppearanceOptionView(label: label, selected: index == chosen, action: .refresh)
        })
    }

    /// Every option is as wide chosen as not, in glass and solid, so the labels hold still while
    /// the thumb moves under them.
    func testEveryOptionHoldsItsChosenWidth() throws {
        let store = try store()
        for reduce in [false, true] {
            let row = EngineAppearanceRow(appearance: Self.appearance(chosen: 0), palette: .light, store: store)
            func width(_ selected: Bool) -> CGFloat {
                let option = AppearanceOptionView(label: "System", selected: selected, action: .refresh)
                return NSHostingView(rootView: row.option(option).environment(\._accessibilityReduceTransparency, reduce)).fittingSize.width
            }
            XCTAssertEqual(width(true), width(false), "reduce transparency \(reduce)")
        }
    }

    /// The row hosted with no window: the thumb placed on the chosen option's frame without
    /// motion, then, for the snapshot that names another option, on its way to that option's frame
    /// on the ticker, in glass and solid.
    func testTheThumbFollowsTheChosenOptionsFrame() async throws {
        let store = try store()
        for reduceTransparency in [false, true] {
            let ticker = ManualTicker()
            let springs = EngineEdgeSprings(ticker: ticker)
            func row(chosen: Int) -> some View {
                EngineAppearanceRow(appearance: Self.appearance(chosen: chosen), palette: .light, store: store, springs: springs)
                    .environment(\._accessibilityReduceTransparency, reduceTransparency)
                    .environment(\._colorSchemeContrast, .standard)
                    .environment(\._accessibilityReduceMotion, false)
                    .environment(\.layoutDirection, .leftToRight)
                    .frame(width: 368)
            }
            // The geometry callback records the frames. The next layout hands them to the
            // springs. Keep one row through the change so both choices use the same frames.
            let host = NSHostingView(rootView: row(chosen: 0))
            host.frame = CGRect(x: 0, y: 0, width: 368, height: 36)
            host.layoutSubtreeIfNeeded()
            await nextTurn()
            host.layoutSubtreeIfNeeded()
            let placed = try XCTUnwrap(springs.edges, "the thumb is placed")
            XCTAssertEqual(springs.chosen, 0)
            XCTAssertFalse(ticker.isRunning, "the first placement doesn't move")
            XCTAssertGreaterThan(placed.width, 30)
            host.rootView = row(chosen: 2)
            host.layoutSubtreeIfNeeded()
            await nextTurn()
            host.layoutSubtreeIfNeeded()
            XCTAssertEqual(springs.chosen, 2)
            XCTAssertTrue(ticker.isRunning, "a new choice moves the thumb")
            XCTAssertEqual(ticker.starts, 1)
            let target = try XCTUnwrap(springs.target)
            XCTAssertGreaterThan(target.leading, placed.trailing, "to the chosen option, past the first")
            XCTAssertEqual(springs.edges, placed, "from where it was")
            withExtendedLifetime(host) {}
        }
    }

    // MARK: Rows

    /// A Needs you row keeps its key while the rows around it come and go: the key follows the
    /// page it opens, never its place in the list.
    func testANeedsYouRowsKeyFollowsItsPage() {
        func row(_ page: DecisionPage) -> WaitingPageView {
            WaitingPageView(page: page, icon: .new, title: "", words: "", open: .refresh)
        }
        let first = EngineMenuScreen.needsKey(row(.command(commandId: "a")))
        XCTAssertEqual(first, EngineMenuScreen.needsKey(row(.command(commandId: "a"))))
        XCTAssertNotEqual(first, EngineMenuScreen.needsKey(row(.command(commandId: "b"))))
        XCTAssertNotEqual(first, EngineMenuScreen.needsKey(row(.secret(name: "a"))))
        XCTAssertNotEqual(EngineMenuScreen.needsKey(row(.recovery)), EngineMenuScreen.needsKey(row(.reapproval)))
    }

    // MARK: The menu while its panel is closed

    /// A panel for the menu's watcher, on the screen or not as a test says.
    final class StandInPanel: EngineMenuPanelShowing {
        var isVisible: Bool

        init(isVisible: Bool) {
            self.isVisible = isVisible
        }
    }

    /// The menu with Needs you rows for `needs` and Recent rows for `recent`, each by its id, and
    /// the foot rows.
    func menu(needs: [String], recent: [String]) -> MenuView {
        let item = { (label: String, detail: String?) in MenuItemRowView(label: label, detail: detail, action: .refresh) }
        return MenuView(
            icon: MenuIconView(running: false, needsYou: !needs.isEmpty, label: "Overcoil"),
            title: "Overcoil", wordmark: WordmarkView(strong: "Over", rest: "coil"),
            chip: nil, strayCopy: nil,
            needsYouLabel: needs.isEmpty ? nil : "Needs you \u{b7} \(needs.count)",
            needsYou: needs.map {
                WaitingPageView(page: .command(commandId: $0), icon: .new, title: "Command \($0)",
                                words: "Changed in your folder", open: .refresh)
            },
            runningLabel: nil, running: [],
            recentLabel: recent.isEmpty ? nil : "Recent",
            recent: recent.map {
                MenuRecentView(runId: $0, title: "Ended \($0)", word: "succeeded", tone: .success,
                               line: [.words(text: "16:25 \u{b7} Claude Code", tone: nil)], open: .refresh)
            },
            commands: item("Commands", "7"), secrets: item("Secrets", "5"),
            connections: item("Connections", "2"), schedules: item("Schedules", "2 active"),
            appearance: AppearanceSwitchView(label: "Appearance", options: [
                AppearanceOptionView(label: "Auto", selected: true, action: .refresh),
                AppearanceOptionView(label: "Light", selected: false, action: .refresh),
                AppearanceOptionView(label: "Dark", selected: false, action: .refresh),
            ]),
            openSettings: MenuItemRowView(label: "Settings", detail: nil, shortcut: "\u{2318},", action: .refresh),
            quit: MenuItemRowView(label: "Quit Overcoil", detail: nil, shortcut: "\u{2318}Q", action: .refresh)
        )
    }

    /// Five ended runs, then a replacement at the top, then a new Needs you row.
    var ended: MenuView { menu(needs: [], recent: ["a", "b", "c", "d", "e"]) }
    var anotherEnded: MenuView { menu(needs: [], recent: ["f", "a", "b", "c", "d"]) }
    var needsYou: MenuView { menu(needs: ["x"], recent: ["f", "a", "b", "c", "d"]) }

    func menuStore() throws -> ShellStore {
        let support = FileManager.default.temporaryDirectory
            .appendingPathComponent("overcoil-motion-tests-\(getpid())-\(UUID().uuidString)")
        return ShellStore(application: try Application.open(support: support.path, uid: getuid()), effects: RecordingEffects())
    }

    /// The menu hosted with no window, as a panel that isn't on the screen holds it: SwiftUI runs
    /// no frame of a motion in it.
    func hosted(_ menu: MenuView, _ store: ShellStore) -> NSHostingView<EngineMenuScreen> {
        let host = NSHostingView(rootView: EngineMenuScreen(menu: menu, store: store, screens: [LongContentTests.laptop]))
        host.appearance = NSAppearance(named: .aqua)
        host.frame = NSRect(origin: .zero, size: host.fittingSize)
        return host
    }

    /// `host` showing `menu` from now on, at the height it fits, as the panel takes it.
    func show(_ menu: MenuView, in host: NSHostingView<EngineMenuScreen>, _ store: ShellStore) async {
        host.rootView = EngineMenuScreen(menu: menu, store: store, screens: [LongContentTests.laptop])
        host.frame = NSRect(origin: .zero, size: host.fittingSize)
        host.layoutSubtreeIfNeeded()
        // Let SwiftUI process this snapshot before the next one. The host has no window,
        // so no animation frames can run and the test needs no elapsed time.
        await nextTurn()
    }

    /// `host` drawn as it stands.
    func drawn(_ host: NSView) throws -> Data {
        host.layoutSubtreeIfNeeded()
        let bitmap = try XCTUnwrap(host.bitmapImageRepForCachingDisplay(in: host.bounds))
        host.cacheDisplay(in: host.bounds, to: bitmap)
        return try XCTUnwrap(bitmap.tiffRepresentation)
    }

    /// Asserts that `host` draws what a menu laid out fresh from `menu` draws.
    func assertLaidOutAsNew(_ host: NSHostingView<EngineMenuScreen>, _ menu: MenuView, _ store: ShellStore,
                            _ message: String, file: StaticString = #filePath, line: UInt = #line) async throws {
        let fresh = hosted(menu, store)
        fresh.layoutSubtreeIfNeeded()
        await nextTurn()
        XCTAssertEqual(host.frame.size, fresh.frame.size, file: file, line: line)
        XCTAssertTrue(try drawn(host) == drawn(fresh), message, file: file, line: line)
    }

    /// The menu's watcher in `host`.
    func watcher(in host: NSView) throws -> EngineMenuOpeningsView {
        _ = try drawn(host)
        func find(_ view: NSView) -> EngineMenuOpeningsView? {
            (view as? EngineMenuOpeningsView) ?? view.subviews.lazy.compactMap(find).first
        }
        return try XCTUnwrap(find(host), "the menu watches its panel")
    }

    /// Ended runs come and go and a Needs you row arrives while the panel is closed, each a
    /// snapshot of the store's timer: the menu takes each at once, so when the panel opens its
    /// sections are where a menu laid out fresh puts them. Moved on `list`, the second change
    /// met the first one's motion unstarted and Recent stayed where the first found it, drawn
    /// under the Needs you row with a gap above the foot rows.
    func testAMenuChangedWhileItsPanelIsClosedIsLaidOutAsANewOne() async throws {
        let store = try menuStore()
        let host = hosted(ended, store)
        await nextTurn()
        XCTAssertNotEqual(try watcher(in: host).told, true, "no panel is on the screen")
        await show(anotherEnded, in: host, store)
        await show(needsYou, in: host, store)
        try await assertLaidOutAsNew(host, needsYou, store, "Recent sits under Needs you, as in a new menu")
        XCTAssertEqual(OffscreenRendererCount.windows(), 0)
    }

    /// A change moving on `list` while the panel shows, which closes before its motion ran, and
    /// another while it is closed. Made at once, the second met the first one's motion frozen and
    /// left "Ended f" drawn over "Ended a" with a gap above the foot rows; the menu built anew as
    /// its panel closes drops the frozen motion, so both stand as in a new menu. The host has no
    /// window, where SwiftUI runs no frame of a motion however long the run loop turns, as in a
    /// closed panel.
    func testAMenuWhosePanelClosedMidMotionIsLaidOutAsANewOne() async throws {
        let store = try menuStore()
        let host = hosted(ended, store)
        let watcher = try watcher(in: host)
        let panel = StandInPanel(isVisible: true)
        watcher.watched = panel
        await nextTurn()
        XCTAssertEqual(watcher.told, true)
        await show(anotherEnded, in: host, store)
        panel.isVisible = false
        NotificationCenter.default.post(name: NSWindow.didChangeOcclusionStateNotification, object: panel)
        await nextTurn()
        XCTAssertEqual(watcher.told, false)
        await show(needsYou, in: host, store)
        try await assertLaidOutAsNew(host, needsYou, store, "Recent sits under Needs you, as in a new menu")
        XCTAssertEqual(OffscreenRendererCount.windows(), 0)
    }

    /// The core hears of the panel as it comes on the screen and as it leaves, once each, so it
    /// reads what the menu's notifications row shows only then.
    func testTheCoreHearsWhenTheMenuIsOnTheScreen() async throws {
        let store = try menuStore()
        var told: [Bool] = []
        let host = NSHostingView(rootView: EngineMenuScreen(menu: ended, store: store, screens: [LongContentTests.laptop]) { told.append($0) })
        host.frame = NSRect(origin: .zero, size: host.fittingSize)
        let watcher = try watcher(in: host)
        let panel = StandInPanel(isVisible: true)
        watcher.watched = panel
        await nextTurn()
        XCTAssertEqual(told, [true])
        NotificationCenter.default.post(name: NSWindow.didBecomeKeyNotification, object: panel)
        await nextTurn()
        XCTAssertEqual(told, [true])
        panel.isVisible = false
        NotificationCenter.default.post(name: NSWindow.didChangeOcclusionStateNotification, object: panel)
        await nextTurn()
        XCTAssertEqual(told, [true, false])
        XCTAssertEqual(OffscreenRendererCount.windows(), 0)
    }

    /// The watcher says the panel shows as it comes on the screen and that it doesn't as it
    /// leaves, each once and on the turn after the panel's notice; another window's notices and
    /// a view out of its panel say nothing new.
    func testTheMenuMovesOnlyWhileItsPanelIsOnTheScreen() async {
        var told: [Bool] = []
        var ended = 0
        let watcher = EngineMenuOpeningsView(ended: { ended += 1 }, showing: { told.append($0) })
        let panel = StandInPanel(isVisible: false)
        let other = StandInPanel(isVisible: true)
        watcher.watched = panel
        await nextTurn()
        XCTAssertEqual(told, [false], "a panel that isn't on the screen doesn't move")
        panel.isVisible = true
        NotificationCenter.default.post(name: NSWindow.didChangeOcclusionStateNotification, object: other)
        await nextTurn()
        XCTAssertEqual(told, [false], "another window's notice says nothing")
        NotificationCenter.default.post(name: NSWindow.didChangeOcclusionStateNotification, object: panel)
        XCTAssertEqual(told, [false], "on the turn after the notice")
        await nextTurn()
        XCTAssertEqual(told, [false, true], "the panel on the screen moves")
        XCTAssertEqual(ended, 0, "occlusion alone leaves keyboard focus intact")
        NotificationCenter.default.post(name: NSWindow.didBecomeKeyNotification, object: panel)
        await nextTurn()
        XCTAssertEqual(told, [false, true], "said once")
        XCTAssertEqual(ended, 1, "key changes still clear focus when visibility is unchanged")
        panel.isVisible = false
        NotificationCenter.default.post(name: NSWindow.didResignKeyNotification, object: panel)
        await nextTurn()
        XCTAssertEqual(told, [false, true, false], "closing, it stops moving")
        watcher.watched = nil
        await nextTurn()
        XCTAssertEqual(told, [false, true, false], "a view out of its panel is off the screen")
        XCTAssertFalse(EngineMenuOpeningsView.onScreen(nil))
        XCTAssertFalse(EngineMenuOpeningsView.onScreen(NSObject()))
        XCTAssertEqual(OffscreenRendererCount.windows(), 0)
    }

    /// Every surface but the menu is on the screen while it is drawn, so its motion runs.
    func testEverySurfaceButTheClosedMenuMoves() {
        XCTAssertTrue(EnvironmentValues().engineShowing)
    }

    func nextTurn() async {
        await withCheckedContinuation { (done: CheckedContinuation<Void, Never>) in
            DispatchQueue.main.async { done.resume() }
        }
    }

    // MARK: Sources

    /// Every animation, transition and content transition names a token: no source but
    /// `EngineMotion.swift` names a spring, a curve, a preset or an endless repeat, and every
    /// `.animation(`, `.transition(` and `.contentTransition(` elsewhere names `EngineMotion`.
    func testOnlyTheMotionFileNamesASpringOrACurve() throws {
        let forbidden = try NSRegularExpression(pattern: [
            #"withAnimation\s*\("#, #"(?<![A-Za-z])Spring\("#, #"\.spring\("#, #"\.easeIn"#, #"\.easeOut"#,
            #"\.linear\("#, #"\.bouncy"#, #"\.snappy"#, #"\.smooth\b"#, #"repeatForever"#, #"\.interactiveSpring"#,
        ].joined(separator: "|"))
        let named = try NSRegularExpression(pattern: #"\.(animation|transition|contentTransition)\("#)
        let sources = try sources()
        XCTAssertTrue(sources.contains { $0.name == "EngineMotion.swift" })
        for (name, text) in sources where name != "EngineMotion.swift" {
            for (number, line) in text.components(separatedBy: .newlines).enumerated() {
                let range = NSRange(line.startIndex..., in: line)
                XCTAssertNil(forbidden.firstMatch(in: line, range: range), "\(name):\(number + 1) names a token instead: \(line)")
                if named.firstMatch(in: line, range: range) != nil {
                    XCTAssertTrue(line.contains("EngineMotion"), "\(name):\(number + 1) names its token: \(line)")
                }
            }
        }
    }

    /// No snapshot's publication is wrapped in an animation: the store publishes whole states, so
    /// one would animate palettes, sizes and every word at once.
    func testTheStorePublishesNoSnapshotInAnAnimation() throws {
        let store = try XCTUnwrap(try sources().first { $0.name == "ShellStore.swift" })
        XCTAssertFalse(store.text.contains("Animation"), "ShellStore animates nothing")
        XCTAssertFalse(store.text.contains("engineAnimates"))
    }
}
