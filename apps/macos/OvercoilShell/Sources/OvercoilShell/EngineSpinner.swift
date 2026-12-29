// The spinner (spec/design/visual-system.md, motion): Wonder's loader with its eight spokes
// standing still and their strength stepping round clockwise, one spoke every eighth of a second.
// Eight equal spokes turned smoothly look the same every eighth of a turn, so they shimmered, and
// thin ones blurred between the pixels. `engineSpinning()` gives the loader glyphs under it their
// lead spoke from one clock, so every spinner on the screen is at the same one. The clock wakes at
// each step only while a spinner's window is on the screen, and never while none is.

import AppKit
import SwiftUI

/// The spinner's steps.
enum EngineSpokes {
    /// The loader's spokes, clockwise from the top, as its path draws them.
    static let count = 8
    /// How many times a second the lead moves on: one round a second.
    static let rate: Double = 8
    /// A spoke's strength by how many steps ago it led. The faintest is a quarter, below which a
    /// 1 point spoke is lost on a light window at 12 points.
    static let strengths: [Double] = [1, 0.82, 0.65, 0.5, 0.38, 0.32, 0.28, 0.25]

    /// The leading spoke `time` seconds into the rounds.
    static func lead(at time: TimeInterval) -> Int {
        let step = Int((time * rate).rounded(.down)) % count
        return step < 0 ? step + count : step
    }

    /// How long after `time` the lead moves on.
    static func untilNext(_ time: TimeInterval) -> TimeInterval {
        max(0.001, ((time * rate).rounded(.down) + 1) / rate - time)
    }

    static func strength(of spoke: Int, lead: Int) -> Double {
        strengths[((lead - spoke) % count + count) % count]
    }

    /// `path`'s own subpaths, in the order it draws them.
    static func split(_ path: Path) -> [Path] {
        var spokes: [Path] = []
        path.forEach { element in
            if case .move = element { spokes.append(Path()) }
            guard !spokes.isEmpty else { return }
            switch element {
            case .move(let to): spokes[spokes.count - 1].move(to: to)
            case .line(let to): spokes[spokes.count - 1].addLine(to: to)
            case .quadCurve(let to, let control): spokes[spokes.count - 1].addQuadCurve(to: to, control: control)
            case .curve(let to, let first, let second): spokes[spokes.count - 1].addCurve(to: to, control1: first, control2: second)
            case .closeSubpath: spokes[spokes.count - 1].closeSubpath()
            }
        }
        return spokes
    }
}

/// The spoke that leads in the loader glyphs under a spinner, none where the loader is only drawn.
private struct LeadSpokeKey: EnvironmentKey {
    static let defaultValue: Int? = nil
}

extension EnvironmentValues {
    var engineLeadSpoke: Int? {
        get { self[LeadSpokeKey.self] }
        set { self[LeadSpokeKey.self] = newValue }
    }
}

/// The one phase every spinner shares, read from the shell's clock.
@MainActor
final class EngineSpinClock: ObservableObject {
    static let shared = EngineSpinClock(waking: RunningTimesTimer())

    @Published private(set) var lead = 0
    private let waking: RunningTimesWaking
    private let now: () -> Date
    /// The spinners whose windows are on the screen.
    private var shown: Set<ObjectIdentifier> = []

    init(waking: RunningTimesWaking, now: @escaping () -> Date = { ShellClock.now() }) {
        self.waking = waking
        self.now = now
    }

    /// Takes a spinner's word on whether it is on the screen: the first that is starts the clock,
    /// and the last that leaves stops it.
    func set(_ spinner: ObjectIdentifier, shows: Bool) {
        let ran = !shown.isEmpty
        if shows { shown.insert(spinner) } else { shown.remove(spinner) }
        guard ran == shown.isEmpty else { return }
        if shown.isEmpty { waking.cancel() } else { step() }
    }

    private func step() {
        let time = now().timeIntervalSinceReferenceDate
        let next = EngineSpokes.lead(at: time)
        if next != lead { lead = next }
        waking.wake(after: EngineSpokes.untilNext(time)) { [weak self] in self?.step() }
    }
}

/// Tells the clock whether the window a spinner is in is on the screen, each time that changes.
struct EngineSpinnerWatch: NSViewRepresentable {
    let clock: EngineSpinClock

    func makeNSView(context: Context) -> EngineSpinnerWatchView {
        EngineSpinnerWatchView(clock: clock)
    }

    func updateNSView(_ view: EngineSpinnerWatchView, context: Context) {}

    static func dismantleNSView(_ view: EngineSpinnerWatchView, coordinator: ()) {
        view.watched = nil
    }
}

final class EngineSpinnerWatchView: NSView {
    private let clock: EngineSpinClock
    private let onScreen: (AnyObject) -> Bool
    private var observers: [NSObjectProtocol] = []
    /// The window the spinner is in, or in a test any object that stands for one.
    weak var watched: AnyObject? {
        didSet { if watched !== oldValue { observe() } }
    }

    init(clock: EngineSpinClock, onScreen: @escaping (AnyObject) -> Bool = EngineSpinnerWatchView.isOnScreen) {
        self.clock = clock
        self.onScreen = onScreen
        super.init(frame: .zero)
    }

    @available(*, unavailable)
    required init?(coder: NSCoder) {
        nil
    }

    deinit {
        observers.forEach(NotificationCenter.default.removeObserver)
    }

    /// Whether any of the window is to be seen; the menu's panel is while it is visible, as its
    /// running times take it (`ShellStore.isOnScreen(_:)`).
    static func isOnScreen(_ window: AnyObject) -> Bool {
        guard let window = window as? NSWindow, window.isVisible else { return false }
        return window === EngineMenuPanel.shown || window.occlusionState.contains(.visible)
    }

    override func viewDidMoveToWindow() {
        super.viewDidMoveToWindow()
        watched = window
    }

    override func hitTest(_ point: NSPoint) -> NSView? { nil }

    private func observe() {
        observers.forEach(NotificationCenter.default.removeObserver)
        observers = []
        guard let watched else { return clock.set(ObjectIdentifier(self), shows: false) }
        observers = RunningTimesCounter.changes.map { name in
            NotificationCenter.default.addObserver(forName: name, object: watched, queue: nil) { [weak self] _ in
                DispatchQueue.main.async { self?.look() }
            }
        }
        // On the next turn, outside the update that moved the view.
        DispatchQueue.main.async { [weak self] in self?.look() }
    }

    private func look() {
        clock.set(ObjectIdentifier(self), shows: watched.map(onScreen) ?? false)
    }
}

/// Steps the loader glyphs under it, or under Reduce Motion and a pinned clock holds them still
/// with the top spoke leading.
struct EngineSpinning: ViewModifier {
    @ObservedObject var clock: EngineSpinClock = .shared
    @Environment(\.accessibilityReduceMotion) private var reduceMotion

    func body(content: Content) -> some View {
        let still = EngineMotion.spinIsStill(EngineMotionLook(reduceMotion: reduceMotion))
        content
            .environment(\.engineLeadSpoke, still ? 0 : clock.lead)
            .background {
                if !still { EngineSpinnerWatch(clock: clock).accessibilityHidden(true) }
            }
    }
}

extension View {
    /// Makes the loader glyph in this view a spinner: its spokes stand still and their strength
    /// steps round clockwise once a second, in step with every other's, while its window is on the
    /// screen; still with the top spoke leading under Reduce Motion and while the shell's clock is
    /// pinned.
    func engineSpinning() -> some View {
        modifier(EngineSpinning())
    }
}
