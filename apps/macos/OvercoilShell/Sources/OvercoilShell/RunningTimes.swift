// The running times' count (spec/design/core-screens.md, a run's time so far). The core says every
// running time and names, for each surface that shows one, the instant it next reads differently;
// the shell alone knows which of them is on the screen. So one wake is set for the earliest instant
// of a surface that is, which sends the core's `countRunning`, and none is set while no surface on
// the screen shows a running time. The store's own timer reads the runs at its own pace.

import AppKit
import OvercoilCore

/// What wakes the count: a timer, or a stand-in in a test.
@MainActor
protocol RunningTimesWaking: AnyObject {
    /// Calls `fire` once after `seconds`, in place of any earlier wake.
    func wake(after seconds: TimeInterval, _ fire: @escaping @MainActor () -> Void)
    func cancel()
}

/// A timer on the main run loop, in every mode so an open menu or a drag doesn't hold it, with no
/// tolerance, since a late wake would show as a second held too long.
@MainActor
final class RunningTimesTimer: RunningTimesWaking {
    private var timer: Timer?

    func wake(after seconds: TimeInterval, _ fire: @escaping @MainActor () -> Void) {
        cancel()
        let timer = Timer(timeInterval: seconds, repeats: false) { _ in
            MainActor.assumeIsolated { fire() }
        }
        timer.tolerance = 0
        RunLoop.main.add(timer, forMode: .common)
        self.timer = timer
    }

    func cancel() {
        timer?.invalidate()
        timer = nil
    }
}

@MainActor
final class RunningTimesCounter {
    private let waking: RunningTimesWaking
    private let now: () -> Date
    private let shows: (RunningSurface) -> Bool
    private let count: () async -> Void
    private var times: [RunningTimeView] = []
    /// The instant the wake is set for, none while nothing counts.
    private(set) var due: Int64?
    /// The instant last counted, and whether its count is still on its way.
    private var counted: Int64?
    private var counting = false
    private var observers: [NSObjectProtocol] = []

    /// `shows` says whether a surface is on the screen, and `count` sends `countRunning` and
    /// returns once its snapshot was followed.
    init(waking: RunningTimesWaking, now: @escaping () -> Date = { ShellClock.now() },
         shows: @escaping (RunningSurface) -> Bool, count: @escaping () async -> Void) {
        self.waking = waking
        self.now = now
        self.shows = shows
        self.count = count
    }

    /// The windows' notifications after which a surface may have come on the screen or left it.
    static let changes: [Notification.Name] = [
        NSWindow.didChangeOcclusionStateNotification, NSWindow.didBecomeKeyNotification,
        NSWindow.didResignKeyNotification,
    ]

    /// Looks again at what is on the screen each time a window comes on it or leaves it.
    func watchWindows() {
        observers = Self.changes.map { name in
            NotificationCenter.default.addObserver(forName: name, object: nil, queue: nil) { [weak self] _ in
                // On the next turn, once the window has settled.
                DispatchQueue.main.async { self?.arrange() }
            }
        }
    }

    deinit {
        observers.forEach(NotificationCenter.default.removeObserver)
    }

    /// Takes a new snapshot's instants.
    func follow(_ times: [RunningTimeView]) {
        self.times = times
        arrange()
    }

    /// The earliest instant of a surface on the screen.
    private var next: Int64? {
        times.filter { shows($0.surface) }.map(\.changesAt).min()
    }

    /// Sets the wake for the earliest instant, or takes it back when there is none. An instant
    /// already past, as when a window comes back on the screen, is counted at once; one a count
    /// left where it was waits a second, so a clock set back never makes a loop.
    func arrange() {
        guard !counting else { return }
        guard let next else {
            due = nil
            waking.cancel()
            return
        }
        guard next != due else { return }
        due = next
        let wait = Double(next) / 1000 - now().timeIntervalSince1970
        waking.wake(after: wait > 0 ? wait : (next == counted ? 1 : 0)) { [weak self] in self?.fire() }
    }

    private func fire() {
        let was = due
        due = nil
        // What left the screen with no word of it counts no more.
        guard let next, next == was else { return arrange() }
        counted = next
        counting = true
        Task {
            await count()
            counting = false
            arrange()
        }
    }
}
