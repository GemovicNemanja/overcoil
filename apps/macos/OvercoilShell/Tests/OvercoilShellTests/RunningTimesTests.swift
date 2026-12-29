// The running times' count on a stand-in wake and a clock moved by hand: one count at each instant
// the core names, only for a surface on the screen, none once the run ends or the surface leaves it.

import AppKit
import OvercoilCore
@testable import OvercoilShell
import XCTest

/// Holds the wake asked for until the test fires it.
@MainActor
final class StandInWaking: RunningTimesWaking {
    private(set) var after: TimeInterval?
    private var fire: (@MainActor () -> Void)?

    func wake(after seconds: TimeInterval, _ fire: @escaping @MainActor () -> Void) {
        after = seconds
        self.fire = fire
    }

    func cancel() {
        after = nil
        fire = nil
    }

    func go() {
        let fire = fire
        cancel()
        fire?()
    }
}

@MainActor
final class RunningTimesTests: ShellTestCase {
    /// The clock, in milliseconds, and what is on the screen.
    var now: Int64 = 10_300
    var onScreen: Set<RunningSurface> = []
    var counts = 0
    let waking = StandInWaking()

    func at(_ surface: RunningSurface, _ changesAt: Int64) -> RunningTimeView {
        RunningTimeView(surface: surface, changesAt: changesAt)
    }

    /// A counter whose count takes the snapshot `next` makes, as the store's does.
    func counter(_ next: @escaping (RunningTimesCounter) -> Void = { _ in }) -> RunningTimesCounter {
        weak var made: RunningTimesCounter?
        let counter = RunningTimesCounter(
            waking: waking, now: { Date(timeIntervalSince1970: Double(self.now) / 1000) },
            shows: { self.onScreen.contains($0) },
            count: { self.counts += 1; if let made { next(made) } }
        )
        made = counter
        return counter
    }

    /// Lets the count's task run.
    func settle() async {
        for _ in 0..<10 { await Task.yield() }
    }

    func testItCountsOnceAtEachInstantTheCoreNames() async throws {
        onScreen = [.commands]
        let counter = counter { $0.follow([self.at(.commands, self.now / 1000 * 1000 + 1000)]) }
        counter.follow([at(.commands, 11_000)])
        XCTAssertEqual(try XCTUnwrap(waking.after), 0.7, accuracy: 0.001, "to the run's own second")
        // The timer's read in between names the same instant and moves nothing.
        now = 10_500
        counter.follow([at(.commands, 11_000)])
        XCTAssertEqual(try XCTUnwrap(waking.after), 0.7, accuracy: 0.001)
        for second in 1...3 {
            now = 10_000 + Int64(second) * 1000 + 4
            waking.go()
            await settle()
            XCTAssertEqual(counts, second)
            XCTAssertEqual(try XCTUnwrap(waking.after), 0.996, accuracy: 0.001, "a late wake doesn't push the next")
        }
        // The run ends: no wake is left.
        counter.follow([])
        XCTAssertNil(waking.after)
        XCTAssertNil(counter.due)
    }

    func testNothingCountsForASurfaceOffTheScreen() async throws {
        let counter = counter()
        counter.follow([at(.menu, 10_400), at(.commands, 11_000)])
        XCTAssertNil(waking.after, "neither is on the screen")
        onScreen = [.commands]
        counter.arrange()
        XCTAssertEqual(try XCTUnwrap(waking.after), 0.7, accuracy: 0.001, "the closed menu's instant is passed over")
        onScreen = [.commands, .menu]
        counter.arrange()
        XCTAssertEqual(try XCTUnwrap(waking.after), 0.1, accuracy: 0.001, "the earlier once the menu opens")
        onScreen = []
        counter.arrange()
        XCTAssertNil(waking.after, "nothing once both are gone")

        // One that left with no word of it is found at the wake, which counts nothing.
        onScreen = [.commands]
        counter.arrange()
        onScreen = []
        now = 11_000
        waking.go()
        await settle()
        XCTAssertEqual(counts, 0)
        XCTAssertNil(waking.after)

        // A window back on the screen after its instant passed is counted at once, and an instant
        // the count leaves in the past waits a second rather than loop.
        onScreen = [.commands]
        now = 15_000
        counter.arrange()
        XCTAssertEqual(waking.after, 0)
        waking.go()
        await settle()
        XCTAssertEqual(counts, 1)
        XCTAssertEqual(waking.after, 1)
    }

    func testAWindowsNoticeLooksAgainAtTheScreen() async throws {
        let counter = counter()
        counter.watchWindows()
        counter.follow([at(.result, 11_000)])
        for (name, shown) in zip(RunningTimesCounter.changes, [true, false, true]) {
            onScreen = shown ? [.result] : []
            NotificationCenter.default.post(name: name, object: nil)
            await withCheckedContinuation { done in DispatchQueue.main.async { done.resume() } }
            XCTAssertEqual(waking.after != nil, shown, "\(name.rawValue)")
        }
    }

    func testTheStoreCountsWithNoWindowOrMenuOnTheScreen() async throws {
        let support = FileManager.default.temporaryDirectory
            .appendingPathComponent("overcoil-running-times-\(getpid())-\(UUID().uuidString)")
        let effects = RecordingEffects()
        let store = ShellStore(application: try Application.open(support: support.path, uid: getuid()), effects: effects)
        for surface in [RunningSurface.menu, .commands, .result] {
            XCTAssertFalse(store.isOnScreen(surface))
        }
        store.countRunningTimes(waking: waking, shows: { _ in true })
        // With no runtime a count reads nothing, so it finds none missing, and says nothing new.
        await store.perform(.countRunning)
        XCTAssertNil(store.lastError)
        XCTAssertNil(store.state.notice)
        XCTAssertEqual(effects.performed, [])
        XCTAssertNil(waking.after)
    }
}
