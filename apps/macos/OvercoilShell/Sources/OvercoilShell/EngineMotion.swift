// The shell's motion (spec/design/visual-system.md, motion): five tokens and the spinner's
// period, each with its Reduce Motion fallback, resolved from a look as the glass is. Every
// animation, transition and content transition in the shell names a token here; no other file
// names a spring, a curve or a duration. Springs carry what is interrupted on to its new target
// with the velocity it had, so nothing waits for a motion to end before the person can act. What
// is never animated (keyboard focus between the menu's rows, hover, the elapsed time, streamed
// output lines, the palette when the appearance flips, windows and the menu panel opening) takes
// `engineStill()` where a change around it animates. A surface that isn't on the screen, as the
// menu is while its panel is closed, takes every change at once (`engineShowing`): SwiftUI runs
// no frame of a motion there, and a second change that met the first one unstarted left the rows
// where the first found them, under the ones that came in. The menu is built anew as its panel
// closes, which drops a motion the closing froze (`EngineMenuScreen`). Nothing here is a word a
// person reads or a decision.

import AppKit
import QuartzCore
import SwiftUI

/// What a motion is for.
enum EngineMotionToken: CaseIterable {
    /// An indicator travelling between options: the Appearance switch's thumb.
    case select
    /// A control or mark changing in place: a switch's knob, a check, a chip, a count.
    case state
    /// Something appearing in place: a question, an editor, the opened output, a page.
    case reveal
    /// Rows inserted or removed, and their siblings closing the gap.
    case list
    /// A button's pressed look.
    case press
}

/// What motion reads from its environment, resolved once per surface.
struct EngineMotionLook: Equatable {
    var reduceMotion = false
}

enum EngineMotion {
    // MARK: Tokens

    /// The selection's edge in the direction of travel: the one spring with a little bounce.
    static let selectFront = Spring(duration: 0.26, bounce: 0.12)
    /// The selection's other edge, which catches up.
    static let selectBack = Spring(duration: 0.36, bounce: 0)
    static let state = Spring(duration: 0.24, bounce: 0)
    static let revealIn = Spring(duration: 0.3, bounce: 0)
    static let revealOut = Spring(duration: 0.2, bounce: 0)
    static let list = Spring(duration: 0.35, bounce: 0)

    /// A pressed button's opacity; pressing in is instant, the release eases back over
    /// `pressRelease`.
    static let pressedOpacity = 0.85
    static let pressRelease: TimeInterval = 0.12

    /// Reduce Motion's crossfade, and the switch's fade in place of its travel.
    static let fade: TimeInterval = 0.15
    /// Reduce Motion's exit for what appeared in place.
    static let fadeOut: TimeInterval = 0.1
    /// The tooltip card: it fades and never moves.
    static let tooltipIn: TimeInterval = 0.12
    static let tooltipOut: TimeInterval = 0.08

    /// How far an inserted row comes from: down from the top edge.
    static let rise: CGFloat = 6
    /// How far something revealed in place comes from.
    static let drop: CGFloat = 4

    /// One turn of the running loader, linear; still under Reduce Motion and while the shell's
    /// clock is pinned, as in the snapshots.
    static let spinPeriod: TimeInterval = 1.0

    /// The rate the selection's edges are stepped at, which the display link may lower.
    static let selectRate: Double = 120
    /// The selection has settled once both edges are this close to their targets and slower than
    /// `settledSpeed` points a second.
    static let settledDistance: CGFloat = 0.25
    static let settledSpeed: CGFloat = 4

    // MARK: Resolving

    /// The animation `token` takes with `look`: its spring, or its Reduce Motion fallback. The
    /// selection's own travel runs on `EngineEdgeSprings`; `select` here is its fade.
    static func animation(_ token: EngineMotionToken, _ look: EngineMotionLook) -> Animation {
        paced(base(token, look))
    }

    /// How many times slower than its own pace every animation here runs: 1 in the app. Only a
    /// test that draws each frame raises it, as a drawing takes longer than a frame of the
    /// motion, and divides the time it records by it.
    static var slowed: Double = 1

    /// `animation` run `slowed` times slower.
    private static func paced(_ animation: Animation) -> Animation {
        slowed == 1 ? animation : animation.speed(1 / slowed)
    }

    private static func base(_ token: EngineMotionToken, _ look: EngineMotionLook) -> Animation {
        switch token {
        case .select:
            return look.reduceMotion ? .easeInOut(duration: fade) : .spring(selectBack)
        case .state:
            return look.reduceMotion ? .easeInOut(duration: fade) : .spring(state)
        case .reveal:
            return look.reduceMotion ? .easeOut(duration: fade) : .spring(revealIn)
        case .list:
            return look.reduceMotion ? .easeInOut(duration: fade) : .spring(list)
        case .press:
            return .easeOut(duration: pressRelease)
        }
    }

    /// The animation of what `token` takes away: faster than its entrance for a reveal.
    static func exit(_ token: EngineMotionToken, _ look: EngineMotionLook) -> Animation {
        switch token {
        case .reveal:
            return paced(look.reduceMotion ? .easeIn(duration: fadeOut) : .spring(revealOut))
        default:
            return animation(token, look)
        }
    }

    /// The tooltip card's fade, in and out.
    static func tooltip(shown: Bool) -> Animation {
        shown ? .easeOut(duration: tooltipIn) : .easeIn(duration: tooltipOut)
    }

    /// The tooltip card's way in and out: a fade, quicker out.
    static let tooltipTransition = AnyTransition.asymmetric(
        insertion: .opacity.animation(tooltip(shown: true)),
        removal: .opacity.animation(tooltip(shown: false))
    )

    /// A window's page: the new one fades in, the last one leaves at once, so the window is
    /// never as tall as both.
    static let pageTransition = AnyTransition.asymmetric(insertion: .opacity, removal: .identity)

    /// How far a view `token` brings in travels to its place: a reveal drops, a row rises.
    static func distance(_ token: EngineMotionToken) -> CGFloat {
        switch token {
        case .reveal: drop
        case .list: rise
        case .select, .state, .press: 0
        }
    }

    /// How a view `token` brings in arrives and leaves, coming from `edge`: a revealed view fades
    /// in moved `drop` from it and fades out; an inserted row fades in moved `rise` from it and
    /// fades out; with Reduce Motion each only fades. A change of state crossfades.
    static func transition(_ token: EngineMotionToken, _ look: EngineMotionLook, from edge: VerticalEdge = .top) -> AnyTransition {
        let fades = AnyTransition.opacity
        switch token {
        case .reveal, .list:
            let distance = Self.distance(token)
            let arrives: AnyTransition = look.reduceMotion
                ? fades
                : .modifier(active: EngineArrival(progress: 0, distance: distance, edge: edge),
                            identity: EngineArrival(progress: 1, distance: distance, edge: edge))
            return .asymmetric(insertion: arrives.animation(animation(token, look)),
                               removal: fades.animation(exit(token, look)))
        case .select, .state, .press:
            return fades
        }
    }

    /// Whether a moving edge has settled on its target.
    static func settled(_ value: CGFloat, velocity: CGFloat, target: CGFloat) -> Bool {
        abs(value - target) < settledDistance && abs(velocity) < settledSpeed
    }
}

/// How far an arriving view is along its way in, from nothing at `progress` 0 to in place at 1:
/// its opacity, and its offset from `edge`. Transitions interpolate it; the motion previews draw
/// it at a spring's progress.
struct EngineArrival: ViewModifier {
    let progress: Double
    let distance: CGFloat
    let edge: VerticalEdge

    func body(content: Content) -> some View {
        let away = distance * CGFloat(1 - progress)
        content
            .opacity(progress)
            .offset(y: edge == .top ? -away : away)
    }
}

// MARK: Reading the look

/// Whether the surface is on the screen, where its motion runs: true for every window, and for
/// the menu only while its panel shows (`EngineMenuOpenings`).
private struct ShowingKey: EnvironmentKey {
    static let defaultValue = true
}

extension EnvironmentValues {
    var engineShowing: Bool {
        get { self[ShowingKey.self] }
        set { self[ShowingKey.self] = newValue }
    }
}

/// Reads the motion's environment into a look.
struct EngineMotionLookReader<Content: View>: View {
    @Environment(\.accessibilityReduceMotion) private var reduceMotion
    let content: (EngineMotionLook) -> Content

    init(@ViewBuilder content: @escaping (EngineMotionLook) -> Content) {
        self.content = content
    }

    var body: some View {
        content(EngineMotionLook(reduceMotion: reduceMotion))
    }
}

/// Animates every change under the view that comes with a change of `value`, on `token`.
private struct EngineAnimates<Value: Equatable>: ViewModifier {
    let token: EngineMotionToken
    let value: Value
    @Environment(\.accessibilityReduceMotion) private var reduceMotion
    @Environment(\.engineShowing) private var showing

    func body(content: Content) -> some View {
        content.animation(showing ? EngineMotion.animation(token, EngineMotionLook(reduceMotion: reduceMotion)) : nil, value: value)
    }
}

/// Brings the view in and out as `token` does.
private struct EngineTransition: ViewModifier {
    let token: EngineMotionToken
    let edge: VerticalEdge
    @Environment(\.accessibilityReduceMotion) private var reduceMotion
    @Environment(\.engineShowing) private var showing

    func body(content: Content) -> some View {
        content.transition(showing ? EngineMotion.transition(token, EngineMotionLook(reduceMotion: reduceMotion), from: edge) : .identity)
    }
}

/// Shows the view while `shown`, fading on `token`: only its opacity is animated, so a palette
/// that flips at the same moment changes at once.
private struct EngineShown: ViewModifier {
    let shown: Bool
    let token: EngineMotionToken
    @Environment(\.accessibilityReduceMotion) private var reduceMotion
    @Environment(\.engineShowing) private var showing

    func body(content: Content) -> some View {
        content.animation(showing ? EngineMotion.animation(token, EngineMotionLook(reduceMotion: reduceMotion)) : nil) {
            $0.opacity(shown ? 1 : 0)
        }
    }
}

/// A view whose content changes with `value`: the old one fades out under the new one on `state`.
private struct EngineCrossfade<Value: Hashable>: ViewModifier {
    let value: Value
    @Environment(\.accessibilityReduceMotion) private var reduceMotion
    @Environment(\.engineShowing) private var showing

    func body(content: Content) -> some View {
        ZStack {
            content
                .id(value)
                .transition(.opacity)
        }
        .animation(showing ? EngineMotion.animation(.state, EngineMotionLook(reduceMotion: reduceMotion)) : nil, value: value)
    }
}

/// A page that fades in where the last one was.
private struct EnginePage<Key: Hashable>: ViewModifier {
    let key: Key
    @Environment(\.accessibilityReduceMotion) private var reduceMotion
    @Environment(\.engineShowing) private var showing

    func body(content: Content) -> some View {
        content
            .id(key)
            .transition(EngineMotion.pageTransition)
            .animation(showing ? EngineMotion.animation(.reveal, EngineMotionLook(reduceMotion: reduceMotion)) : nil, value: key)
    }
}

/// A count or a position that changes now and then: its changed digits roll, or with Reduce
/// Motion the text crossfades.
private struct EngineNumber<Value: Equatable>: ViewModifier {
    let value: Value
    @Environment(\.accessibilityReduceMotion) private var reduceMotion
    @Environment(\.engineShowing) private var showing

    func body(content: Content) -> some View {
        let look = EngineMotionLook(reduceMotion: reduceMotion)
        content
            .contentTransition(look.reduceMotion ? .opacity : .numericText())
            .animation(showing ? EngineMotion.animation(.state, look) : nil, value: value)
    }
}

/// The running loader's turn: its angle at each frame the display draws, from the frame's own
/// time, so it keeps its period whatever the frame rate.
private struct EngineSpinning: ViewModifier {
    @Environment(\.accessibilityReduceMotion) private var reduceMotion

    func body(content: Content) -> some View {
        let still = EngineMotion.spinIsStill(EngineMotionLook(reduceMotion: reduceMotion))
        TimelineView(.animation(minimumInterval: nil, paused: still)) { context in
            content.rotationEffect(.degrees(still ? 0 : EngineMotion.spinAngle(at: context.date.timeIntervalSinceReferenceDate)))
        }
    }
}

extension EngineMotion {
    /// Whether the loader holds still: under Reduce Motion, and while the shell's clock is pinned,
    /// so a drawn image never depends on when it was drawn.
    static func spinIsStill(_ look: EngineMotionLook) -> Bool {
        look.reduceMotion || ShellClock.pinned != nil
    }

    /// The loader's angle, in degrees, `time` seconds into its turns.
    static func spinAngle(at time: TimeInterval) -> Double {
        let turn = time.truncatingRemainder(dividingBy: spinPeriod) / spinPeriod
        return 360 * (turn < 0 ? turn + 1 : turn)
    }
}

extension View {
    /// Animates every change under this view that comes with a change of `value` on `token`'s
    /// spring, or its Reduce Motion fallback, while the surface is on the screen
    /// (`engineShowing`), and makes it at once otherwise. A leaf, or a list whose rows come and go.
    func engineAnimates<Value: Equatable>(_ token: EngineMotionToken, value: Value) -> some View {
        modifier(EngineAnimates(token: token, value: value))
    }

    /// Brings this view in and out as `token` does, coming from `edge`, while the surface is on
    /// the screen, and at once otherwise; whatever inserts or removes it animates with
    /// `engineAnimates`.
    func engineTransition(_ token: EngineMotionToken, from edge: VerticalEdge = .top) -> some View {
        modifier(EngineTransition(token: token, edge: edge))
    }

    /// Shows this view while `shown`, its opacity alone fading on `token`.
    func engineShown(_ shown: Bool, _ token: EngineMotionToken = .state) -> some View {
        modifier(EngineShown(shown: shown, token: token))
    }

    /// Crossfades this view's content when `value` changes.
    func engineCrossfade<Value: Hashable>(_ value: Value) -> some View {
        modifier(EngineCrossfade(value: value))
    }

    /// A page of a window that pages, keyed by `key`: a new page fades in on `reveal` where the
    /// last one was, which leaves at once, so the window never holds both.
    func enginePage<Key: Hashable>(_ key: Key) -> some View {
        modifier(EnginePage(key: key))
    }

    /// Rolls this text's changed digits when `value` changes.
    func engineNumber<Value: Equatable>(_ value: Value) -> some View {
        modifier(EngineNumber(value: value))
    }

    /// A button's pressed look: in at once, back out on `press`.
    func enginePressed(_ pressed: Bool) -> some View {
        animation(pressed ? nil : EngineMotion.animation(.press, EngineMotionLook())) {
            $0.opacity(pressed ? EngineMotion.pressedOpacity : 1)
        }
    }

    /// Turns this view once every `EngineMotion.spinPeriod`, linear, while it is shown; still at
    /// its drawn angle under Reduce Motion and while the shell's clock is pinned.
    func engineSpinning() -> some View {
        modifier(EngineSpinning())
    }

    /// Never animated, whatever changes around it: the elapsed time, output lines, focus and
    /// hover.
    func engineStill() -> some View {
        transaction { $0.animation = nil }
    }
}

// MARK: The ticker

/// What steps a motion the shell drives itself: the display's refresh, or a stand-in in a test.
/// The coil's flow and the selection's edges run on it.
@MainActor
protocol EngineTicking: AnyObject {
    var isRunning: Bool { get }
    /// Calls `tick` about `rate` times a second until `stop()`, in place of any earlier `tick`,
    /// with the time, in seconds on the media clock, at which what it puts will be on screen.
    func start(rate: Double, _ tick: @escaping @MainActor (TimeInterval) -> Void)
    func stop()
}

/// The display link of the screen the status item is on, which the menu and its icon share,
/// asked for `rate` ticks a second and allowed up to the display's own rate, so each tick goes up
/// on one of the display's refreshes. With no screen to follow, a timer on the main run loop, in
/// every mode, stands in. It runs only while something moves.
@MainActor
final class EngineDisplayLink: NSObject, EngineTicking {
    private let screen: @MainActor () -> NSScreen?
    private var link: CADisplayLink?
    private var timer: Timer?
    private var tick: (@MainActor (TimeInterval) -> Void)?

    init(screen: @escaping @MainActor () -> NSScreen? = EngineDisplayLink.statusItemScreen) {
        self.screen = screen
    }

    /// The screen the first status item's button is on, or the main screen.
    static func statusItemScreen() -> NSScreen? {
        EngineMenuPanel.statusItems().lazy.compactMap { $0.button?.window?.screen }.first ?? NSScreen.main
    }

    var isRunning: Bool { link != nil || timer != nil }

    func start(rate: Double, _ tick: @escaping @MainActor (TimeInterval) -> Void) {
        stop()
        self.tick = tick
        if let screen = screen() {
            let link = screen.displayLink(target: self, selector: #selector(step(_:)))
            let wanted = Float(rate)
            let most = max(wanted, Float(screen.maximumFramesPerSecond))
            link.preferredFrameRateRange = CAFrameRateRange(minimum: wanted, maximum: most, preferred: wanted)
            link.add(to: .main, forMode: .common)
            self.link = link
        } else {
            let timer = Timer(timeInterval: 1 / rate, repeats: true) { [weak self] _ in
                MainActor.assumeIsolated { self?.tick?(CACurrentMediaTime()) }
            }
            RunLoop.main.add(timer, forMode: .common)
            self.timer = timer
        }
    }

    @objc private func step(_ link: CADisplayLink) {
        tick?(link.targetTimestamp)
    }

    func stop() {
        link?.invalidate()
        link = nil
        timer?.invalidate()
        timer = nil
        tick = nil
    }
}

// MARK: The selection's two edges

/// The Appearance switch's thumb as two edges, each a position and a velocity on a spring of its
/// own: the edge in the direction of travel on `selectFront`, the other on `selectBack`, so the
/// thumb stretches toward where it goes and settles as its back edge catches up. A new target
/// mid-flight carries each edge on from where it is at the speed it has. Placed without motion
/// the first time, when the option frames move for any other reason than a new choice, and under
/// Reduce Motion, where the switch fades instead; it ticks only while an edge moves.
@MainActor
final class EngineEdgeSprings: ObservableObject {
    /// A thumb's leading and trailing x and its frame across.
    struct Edges: Equatable {
        var leading: CGFloat
        var trailing: CGFloat

        var center: CGFloat { (leading + trailing) / 2 }
        var width: CGFloat { trailing - leading }
    }

    /// Where the thumb's edges are now, none before its first placement.
    @Published private(set) var edges: Edges?
    /// Each edge's velocity, in points a second.
    private(set) var velocity = Edges(leading: 0, trailing: 0)
    /// Where the edges are going.
    private(set) var target: Edges?
    /// The option the edges go to.
    private(set) var chosen: Int?
    /// Each edge's spring for the current move.
    private(set) var springs = (leading: EngineMotion.selectBack, trailing: EngineMotion.selectBack)
    /// The ticker's last time, none before a move's first tick.
    private var last: TimeInterval?
    private let ticker: EngineTicking

    init(ticker: EngineTicking? = nil) {
        // The display link is the main actor's, so it is made here rather than as a default argument.
        self.ticker = ticker ?? EngineDisplayLink()
    }

    /// Whether the edges are moving: the ticker steps them.
    var isMoving: Bool { ticker.isRunning }

    /// The springs for a move from `edges` toward `target`: the front spring on the edge that
    /// leads the way, the back spring on the other.
    static func springs(from edges: Edges, to target: Edges) -> (leading: Spring, trailing: Spring) {
        target.center >= edges.center
            ? (EngineMotion.selectBack, EngineMotion.selectFront)
            : (EngineMotion.selectFront, EngineMotion.selectBack)
    }

    /// Follows option `chosen` at `target`: a new choice moves the edges there on their springs,
    /// unless `reduceMotion`; the first placement, the same choice at a frame that moved, and
    /// every choice under Reduce Motion put them there at once.
    func follow(_ target: Edges, chosen: Int, reduceMotion: Bool) {
        let moves = self.chosen != nil && self.chosen != chosen && edges != nil && !reduceMotion
        self.chosen = chosen
        guard moves, let edges else {
            // A move under way to the same place goes on; only a target that moved is jumped to.
            if self.target != target { jump(to: target) }
            return
        }
        guard target != self.target else { return }
        springs = Self.springs(from: edges, to: target)
        self.target = target
        if !ticker.isRunning {
            last = nil
            ticker.start(rate: EngineMotion.selectRate) { [weak self] time in self?.step(at: time) }
        }
    }

    /// Puts both edges on `target` at rest, with no motion.
    func jump(to target: Edges) {
        ticker.stop()
        last = nil
        self.target = target
        velocity = Edges(leading: 0, trailing: 0)
        edges = target
    }

    /// One tick: each edge moved along its spring by the time since the last tick, and held at
    /// its target once both have settled.
    func step(at time: TimeInterval) {
        guard var position = edges, let target else {
            ticker.stop()
            return
        }
        let delta = (last.map { max(time - $0, 0) } ?? 1 / EngineMotion.selectRate) / EngineMotion.slowed
        last = time
        var leadingSpeed = velocity.leading
        var trailingSpeed = velocity.trailing
        springs.leading.update(value: &position.leading, velocity: &leadingSpeed, target: target.leading, deltaTime: delta)
        springs.trailing.update(value: &position.trailing, velocity: &trailingSpeed, target: target.trailing, deltaTime: delta)
        velocity = Edges(leading: leadingSpeed, trailing: trailingSpeed)
        if EngineMotion.settled(position.leading, velocity: leadingSpeed, target: target.leading),
           EngineMotion.settled(position.trailing, velocity: trailingSpeed, target: target.trailing) {
            jump(to: target)
        } else {
            edges = position
        }
    }
}
