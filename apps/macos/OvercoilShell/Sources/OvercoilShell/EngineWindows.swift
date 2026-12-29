// The engine app's windows (spec/design/visual-system.md, the windows): small windows, each as
// tall as its content and never taller than 800 or the screen it shows on, less a margin above and
// below (long content), its body scrolling under a footer that stays in view, with the native
// window controls over the canvas's own 40 point title bar. Every frame is
// `EngineWindowPlacement`'s, inside the screen's visible frame, and follows the content's own
// size whether a snapshot or the window's own state changed it (`EngineWindowHost`). A window the
// person opens from another of Overcoil's windows opens on that window's screen
// (`EngineActionOrigin`).
// A window is the state's: `EngineWindowFollower` opens one while the snapshot holds its view and
// closes it only when the core says it closed (`closeWindow`): the person's close, or for the
// decision window alone, nothing left waiting in it. So the shell keeps no
// window of its own choosing and no press, Touch ID answer, refusal or read closes one. A view
// missing without that leaves the window showing what it last showed. The close button sends the
// core's own close action, which decides nothing, and the window goes with the snapshot that
// says so. A window comes forward with the keyboard only when the core's
// `raiseWindow` effect names it, for the person's own opening; one the core opens by itself
// comes forward without it. A window that closes while it holds the keyboard hands it to the
// frontmost of Overcoil's windows still showing. Every window and the menu draw in the appearance
// the settings file names (`State.appearance`).

import AppKit
import OvercoilCore
import SwiftUI

/// What opens the engine app's windows: the shell's follower, or nothing for a recorded snapshot.
@MainActor
public protocol EngineWindowsFollowing: AnyObject {
    func follow(_ state: OvercoilCore.State, store: ShellStore)
    /// Whether any window is open, which keeps the store's timer running.
    var anyOpen: Bool { get }
    /// Whether the window is open with any of it to be seen: not minimized, wholly covered or on
    /// another space.
    func isOnScreen(_ window: AppWindow) -> Bool
}

public extension EngineWindowsFollowing {
    func isOnScreen(_ window: AppWindow) -> Bool { false }
}

/// One kind of window: its key, the core's name for it, its title and content while the state
/// holds it, and the core's action its close button sends.
@MainActor
struct EngineSurface {
    let key: String
    let window: AppWindow
    let title: (OvercoilCore.State) -> String?
    let content: (OvercoilCore.State, ShellStore) -> AnyView?
    let close: (OvercoilCore.State) -> Action?
    /// Whether the window shows the title bar's controls; the stop question and the move
    /// question have none.
    var controls = true
    /// Whether the window closes as soon as the snapshot drops its view: the stop question, which
    /// its answer ends. Every other window closes only on the core's `closeWindow`.
    var closesWithItsView = false
    /// The core's action sent each time the window becomes key, such as setup's, which finds
    /// the agent hand-off targets again on its connect step; none sends nothing.
    var activated: (OvercoilCore.State) -> Action? = { _ in nil }

    /// The surfaces part of this app draws, in the order they open.
    static let all: [EngineSurface] = [
        EngineSurface(
            key: "decisions",
            window: .decisions,
            title: { $0.decisionWindow?.title },
            content: { state, store in
                state.decisionWindow.map { AnyView(DecisionWindowScreen(window: $0, store: store)) }
            },
            close: { $0.decisionWindow?.close }
        ),
        EngineSurface(
            key: "setup",
            window: .setup,
            title: { $0.setup.map(SetupWindowScreen.title) },
            content: { state, store in
                state.setup.map { AnyView(SetupWindowScreen(window: $0, store: store)) }
            },
            close: { $0.setup == nil ? nil : .closeSetup },
            // On the connect step, the window coming forward finds the agents and the terminal
            // again, so a default the person changed elsewhere shows.
            activated: { $0.setup?.activated }
        ),
        EngineSurface(
            key: "result",
            window: .result,
            title: { $0.resultWindow?.windowTitle },
            content: { state, store in
                // A window that follows another run, Run again's, starts it folded afresh.
                state.resultWindow.map { AnyView(ResultWindowScreen(result: $0, store: store).id($0.runId)) }
            },
            close: { $0.resultWindow?.done.action }
        ),
        EngineSurface(
            key: "secrets",
            window: .secrets,
            title: { $0.secretsWindow?.title },
            content: { state, store in
                state.secretsWindow.map { AnyView(SecretsWindowScreen(window: $0, store: store)) }
            },
            close: { $0.secretsWindow?.done.action }
        ),
        EngineSurface(
            key: "schedules",
            window: .schedules,
            title: { $0.schedulesWindow?.title },
            content: { state, store in
                state.schedulesWindow.map { AnyView(SchedulesWindowScreen(window: $0, store: store)) }
            },
            close: { $0.schedulesWindow?.done.action }
        ),
        EngineSurface(
            key: "commands",
            window: .commands,
            title: { $0.commandsWindow?.title },
            content: { state, store in
                state.commandsWindow.map { AnyView(CommandsWindowScreen(window: $0, store: store)) }
            },
            close: { $0.commandsWindow?.done.action }
        ),
        EngineSurface(
            key: "connections",
            window: .connections,
            title: { $0.connectionsWindow?.title },
            content: { state, store in
                state.connectionsWindow.map { AnyView(ConnectionsWindowScreen(window: $0, store: store)) }
            },
            close: { $0.connectionsWindow?.done.action }
        ),
        EngineSurface(
            key: "stop-question",
            window: .stopQuestion,
            title: { $0.stopQuestion?.title },
            content: { state, store in
                state.stopQuestion.map { AnyView(StopQuestionScreen(question: $0, store: store)) }
            },
            close: { $0.stopQuestion?.cancel.action },
            controls: false,
            closesWithItsView: true
        ),
        EngineSurface(
            key: "move-question",
            window: .moveQuestion,
            title: { $0.moveQuestion?.title },
            content: { state, store in
                state.moveQuestion.map { AnyView(MoveQuestionScreen(question: $0, store: store)) }
            },
            close: { $0.moveQuestion?.quit.action },
            controls: false
        ),
    ]
}

/// What the follower does with a surface's window for one snapshot.
enum EngineWindowStep: Equatable {
    /// Open it, or draw the snapshot's view in it: the snapshot holds its view.
    case show
    /// Close it: the core said the person closed it, or it closes with its view.
    case close
    /// Leave it showing what it last showed: its view is missing, but nothing closed it.
    case keep
    /// Nothing: no view and no window.
    case none
}

/// How a window the snapshot holds comes forward as the follower meets it.
/// What a window does to come forward: an engine app's `NSWindow`, or a stand-in in a test.
@MainActor
protocol EngineRaisableWindow: AnyObject {
    func makeKeyAndOrderFront(_ sender: Any?)
    func orderFrontRegardless()
    /// Whether it is on screen, so a closed window is never brought back.
    var isVisible: Bool { get }
    /// Its level, which the Touch ID dialog's wait lifts above other apps' windows.
    var level: NSWindow.Level { get set }
}

extension NSWindow: EngineRaisableWindow {}

/// What the follower asks of a window that may take the keyboard after another closed: an engine
/// app's `NSWindow`, or a stand-in in a test.
@MainActor
protocol EngineKeyableWindow: AnyObject {
    var isVisible: Bool { get }
    var canBecomeKey: Bool { get }
    func makeKeyAndOrderFront(_ sender: Any?)
}

extension NSWindow: EngineKeyableWindow {}

/// How Overcoil becomes the active app for a window the core's `raiseWindow` names, which only
/// the person's own action or the Touch ID dialog's answer to their press asks for.
@MainActor
enum EngineActivation {
    /// Activates the app ahead of the one in front. The cooperative `NSApp.activate()` is only a
    /// request, and macOS refuses it to an accessory app while another app is active and no
    /// panel of Overcoil's holds the keyboard: after the Touch ID dialog, which hands the
    /// keyboard to the app that was active before Overcoil, the window whose press asked for it
    /// came back behind that app's windows, or without the keyboard. Activating ahead of the
    /// other apps is the one way a menu bar app takes the keyboard back for the person's own
    /// window, and the core asks for it only then, never for a window it opens by itself.
    static func activate() {
        NSApp?.activate(ignoringOtherApps: true)
    }
}

/// The window a raise asked for while Overcoil wasn't the active app, brought to the front again
/// once macOS has made it active. Activation finishes after the raise returns, and as it does
/// AppKit orders the app's windows itself, which after the Touch ID dialog brought another of
/// Overcoil's windows over the one the person decided in. The window the raise named is made key
/// and front again then, so it stays in front of the app's other windows.
///
/// It also keeps the window whose press showed the Touch ID dialog above other apps' windows
/// while the dialog is up (`lift(_:)`). When the dialog goes, macOS makes the app that was active
/// before Overcoil active again, passing over the accessory app the dialog came from, and that
/// app's windows came over the window until the answer's raise brought it back once the core's
/// call to the runtime returned: the window disappeared for a moment and came back. At the
/// floating level it stays where it is, under the dialog, which macOS draws higher still. It
/// goes back to its own level once the answer's snapshot has been followed (`answered()`), and
/// when that snapshot raised it, once the activation the raise asked for completes and the
/// window is in front of that app on its own.
@MainActor
final class EngineFront {
    static let shared = EngineFront(observing: true)

    private weak var held: EngineRaisableWindow?
    private var observer: NSObjectProtocol?
    /// The windows kept above other apps while a dialog is up, each with the level it had.
    private var lifted: [(kept: Weak, level: NSWindow.Level)] = []
    /// How many dialogs are up: each lift is one, and each answer ends one.
    private var dialogs = 0
    /// Whether the lifted windows go back to their levels once the app becomes active: the last
    /// dialog answered, and its raise waits for the activation.
    private var lowerOnActivation = false

    /// A window held without keeping it open.
    struct Weak {
        weak var window: EngineRaisableWindow?
    }

    /// A keeper that hears the app's activation itself, or, with `observing` false, one a test
    /// tells with `appBecameActive()`.
    init(observing: Bool = false) {
        guard observing else { return }
        observer = NotificationCenter.default.addObserver(
            forName: NSApplication.didBecomeActiveNotification,
            object: nil,
            queue: .main
        ) { [weak self] _ in
            MainActor.assumeIsolated { self?.appBecameActive() }
        }
    }

    /// The window a raise brought forward: held until the activation it asked for completes
    /// while the app `wasActive` not, and let go otherwise, since an active app orders nothing
    /// of its own.
    func raised(_ window: EngineRaisableWindow, wasActive: Bool) {
        held = wasActive ? nil : window
    }

    /// Overcoil became the active app: the window the last raise named comes to the front with
    /// the keyboard again, while it is still on screen, and is let go; the windows a dialog that
    /// has answered kept above other apps go back to their levels.
    func appBecameActive() {
        defer {
            if lowerOnActivation {
                lower()
            }
        }
        guard let window = held else { return }
        held = nil
        guard window.isVisible else { return }
        window.makeKeyAndOrderFront(nil)
    }

    /// A Touch ID dialog shows for a press in `windows`: they stay above other apps' windows
    /// until it answers.
    func lift(_ windows: [EngineRaisableWindow]) {
        dialogs += 1
        lowerOnActivation = false
        for window in windows where !lifted.contains(where: { $0.kept.window === window }) {
            lifted.append((Weak(window: window), window.level))
            window.level = .floating
        }
    }

    /// A Touch ID dialog answered and its snapshot has been followed. Once no dialog is up, the
    /// lifted windows go back to their levels: at once, unless the answer's raise waits for the
    /// activation, and then once it completes.
    func answered() {
        dialogs = max(0, dialogs - 1)
        guard dialogs == 0 else { return }
        if held == nil {
            lower()
        } else {
            lowerOnActivation = true
        }
    }

    /// Puts every lifted window back at the level it had.
    private func lower() {
        lowerOnActivation = false
        for (kept, level) in lifted {
            kept.window?.level = level
        }
        lifted = []
    }
}

enum EngineWindowArrival: Equatable {
    /// Overcoil becomes the active app and the window key: the person opened it or asked for it
    /// again.
    case withKeyboard
    /// In front of every app, leaving the keyboard where it is: the core opened it by itself.
    case quietly
    /// Where it is: an open window the snapshot only updates.
    case unmoved
}

/// Where a window goes and how tall it is, from the size its content asks for and the screen's
/// visible frame, with no window: every window's frame is this, so none is ever taller than its
/// bound or reaches past the screen's edges.
enum EngineWindowPlacement {
    /// The tallest a window may be on a screen whose visible frame is `visible`:
    /// `EngineMetrics.windowMaxHeight`, and never more than the visible height less the margin
    /// above and below. Without a screen, the bound alone.
    static func tallest(visible: CGRect?) -> CGFloat {
        let bound = EngineMetrics.windowMaxHeight
        guard let visible else { return bound }
        return max(0, min(bound, visible.height - 2 * EngineMetrics.screenMargin))
    }

    /// The menu's tallest: the visible height of the lowest screen the menu bar may open it on,
    /// since the panel's screen is known only once it shows, less the margin above and below. Nil
    /// without a screen, which bounds nothing.
    static func menuTallest(screens: [CGRect]) -> CGFloat? {
        screens.map { max(0, $0.height - 2 * EngineMetrics.screenMargin) }.min()
    }

    /// How far a new window steps from an open one it would cover, right and down: the canvas's
    /// title bar, so the open window's title bar and controls show above the new one.
    static let cascade: CGFloat = EngineMetrics.barHeight

    /// The window's frame for content of `content` size: as tall as the content and no taller
    /// than `tallest(visible:)`. A new window (`current` nil) sits centred across the visible
    /// frame and somewhat above its middle, as AppKit centres a window, a quarter of the room
    /// above it and at least the margin, unless that covers one of Overcoil's open windows,
    /// `others`, front to back: then it cascades from the frontmost one it covers
    /// (`cascaded(from:size:visible:others:)`). An open one keeps its top edge and its leading
    /// edge where it can. Either way the frame ends wholly inside `visible`, moved up or down,
    /// left or right, as little as that takes.
    static func frame(content: CGSize, current: CGRect?, visible: CGRect, others: [CGRect] = []) -> CGRect {
        let height = min(content.height, tallest(visible: visible))
        let size = CGSize(width: content.width, height: height)
        if let current {
            return inside(CGPoint(x: current.minX, y: current.maxY - height), size: size, visible: visible)
        }
        let above = max(EngineMetrics.screenMargin, (visible.height - height) / 4)
        let centred = inside(
            CGPoint(x: visible.midX - size.width / 2, y: visible.maxY - above - height),
            size: size,
            visible: visible
        )
        guard let covered = others.first(where: { $0.intersects(centred) }) else { return centred }
        return cascaded(from: covered, size: size, visible: visible, others: others)
    }

    /// A new window's frame stepped from `covered`, the open window it would cover: `cascade`
    /// right and down from its top-left corner, again past any other open window whose top-left
    /// corner that lands within a step of, so no two title bars and no two sets of controls
    /// coincide; where the screen ends first, the same steps left and up instead. When neither
    /// way finds room, the first step, kept inside the screen.
    static func cascaded(from covered: CGRect, size: CGSize, visible: CGRect, others: [CGRect]) -> CGRect {
        let crowded = { (frame: CGRect) in
            others.contains { other in
                abs(other.minX - frame.minX) < cascade && abs(other.maxY - frame.maxY) < cascade
            }
        }
        var first: CGRect?
        for direction: CGFloat in [1, -1] {
            var topLeft = CGPoint(x: covered.minX, y: covered.maxY)
            for _ in 0...others.count {
                topLeft = CGPoint(x: topLeft.x + direction * cascade, y: topLeft.y - direction * cascade)
                let wanted = CGRect(origin: CGPoint(x: topLeft.x, y: topLeft.y - size.height), size: size)
                let placed = inside(wanted.origin, size: size, visible: visible)
                if first == nil { first = placed }
                // Moved back by the screen's edge, the step is lost: try the other way.
                guard placed.origin == wanted.origin.rounded else { break }
                if !crowded(placed) { return placed }
            }
        }
        return first ?? inside(covered.origin, size: size, visible: visible)
    }

    /// The screen a new window opens on: for one the person opened (`withKeyboard`), the screen
    /// of the window their press was in, `origin`, when there is one, so a window opened from
    /// setup opens on setup's screen however the system ranks the screens; otherwise the screen
    /// the person is working on, `main`, which holds the key window, the menu's panel when a row
    /// opened it.
    static func opening<Screen>(_ arrival: EngineWindowArrival, origin: Screen?, main: Screen?) -> Screen? {
        guard arrival == .withKeyboard, let origin else { return main }
        return origin
    }

    /// `size` at `origin`, moved as little as it takes to lie wholly inside `visible`.
    static func inside(_ origin: CGPoint, size: CGSize, visible: CGRect) -> CGRect {
        let x = max(visible.minX, min(origin.x.rounded(), visible.maxX - size.width))
        let y = max(visible.minY, min(origin.y.rounded(), visible.maxY - size.height))
        return CGRect(origin: CGPoint(x: x, y: y), size: size)
    }
}

private extension CGPoint {
    var rounded: CGPoint { CGPoint(x: x.rounded(), y: y.rounded()) }
}

/// Which of Overcoil's windows an action came from: the window of the press or key AppKit is
/// handling as the view sends it. A view sends a press's action while AppKit handles the event,
/// so an event older than `fresh` is one the app handled before and the action is no press's,
/// as a notification's, a link's or an answer the system gave later.
enum EngineActionOrigin {
    /// How old, in seconds, the event AppKit handles last may be for the action to be its press's.
    static let fresh: TimeInterval = 1

    /// The window `event` was in, when it is the person's press or key handled now, `now` being
    /// the system's uptime, the clock an event's timestamp counts on.
    @MainActor
    static func window(of event: NSEvent?, now: TimeInterval = ProcessInfo.processInfo.systemUptime) -> NSWindow? {
        guard let event, isPress(event.type, at: event.timestamp, now: now) else { return nil }
        return event.window
    }

    /// Whether an event of `type` at `at` is the person's press or key handled at `now`.
    static func isPress(_ type: NSEvent.EventType, at: TimeInterval, now: TimeInterval) -> Bool {
        let presses: Set<NSEvent.EventType> = [
            .leftMouseDown, .leftMouseUp, .rightMouseDown, .rightMouseUp,
            .otherMouseDown, .otherMouseUp, .keyDown, .keyUp,
        ]
        return presses.contains(type) && at <= now && now - at <= fresh
    }
}

/// A window's hosting view, which says each time its content's own size changes. A snapshot's
/// new content is fitted where it arrives, but a change that is the window's own state, such as
/// the result's opened output or the recovery page's disclosure, brings no snapshot, and the
/// hosting view's constraints alone never grow a window whose body can scroll.
///
/// Its root view never changes: each snapshot's content reaches it through `show(_:)`, which
/// publishes it to the root and lays it out at once, so the window is fitted to it as a new root
/// view was. A new root view is a new update in which SwiftUI runs no insertion or removal
/// transition, so a panel, a note or the output's box shown by an `if` popped in; published, the
/// same content arrives on the views' own animations inside the window.
final class EngineWindowHost: NSHostingView<AnyView> {
    /// Called after the content's size changed, during SwiftUI's update.
    var contentSizeChanged: (() -> Void)?
    /// What the root view shows.
    let content: EngineWindowContent

    required init(rootView: AnyView) {
        let content = EngineWindowContent(view: rootView)
        self.content = content
        super.init(rootView: AnyView(EngineWindowRoot(content: content)))
    }

    @available(*, unavailable)
    required init?(coder: NSCoder) {
        nil
    }

    /// Shows `view` in place of what the window showed, laid out at once, so the window fits it
    /// where it arrives.
    func show(_ view: AnyView) {
        content.view = view
        layoutSubtreeIfNeeded()
    }

    override func invalidateIntrinsicContentSize() {
        super.invalidateIntrinsicContentSize()
        contentSizeChanged?()
    }
}

/// The content a window's root view shows, replaced with each snapshot.
@MainActor
final class EngineWindowContent: ObservableObject {
    @Published var view: AnyView

    init(view: AnyView) {
        self.view = view
    }
}

/// A window's one root view, showing its content as it is published.
struct EngineWindowRoot: View {
    @ObservedObject var content: EngineWindowContent

    var body: some View {
        content.view
    }
}

/// The windows whose content changed size, each fitted once at the run loop's next turn rather
/// than inside the SwiftUI update that reported it, however many times that reported it.
@MainActor
final class EngineWindowRefits {
    private var due: Set<String> = []
    private let fit: (String) -> Void

    init(fit: @escaping (String) -> Void) {
        self.fit = fit
    }

    /// Asks for the window `key` to be fitted at the run loop's next turn.
    func request(_ key: String) {
        guard due.insert(key).inserted else { return }
        DispatchQueue.main.async { [weak self] in
            guard let self, due.remove(key) != nil else { return }
            fit(key)
        }
    }
}

@MainActor
final class EngineWindowFollower: NSObject, EngineWindowsFollowing, NSWindowDelegate {
    private var windows: [String: NSWindow] = [:]
    private var hosts: [String: EngineWindowHost] = [:]
    private lazy var refits = EngineWindowRefits { [weak self] key in
        guard let self, let window = windows[key], let host = hosts[key] else { return }
        fit(window, host: host, isNew: false)
    }
    /// The size each window is on its way to on an animated resize, until it gets there.
    private var resizing: [String: CGSize] = [:]
    private weak var store: ShellStore?
    private var lastState: OvercoilCore.State?
    /// Each open window's close action as its view last gave it, which its close button sends
    /// while the window shows what it last showed.
    private var closeActions: [String: Action] = [:]
    let surfaces: [EngineSurface]

    init(surfaces: [EngineSurface]? = nil) {
        self.surfaces = surfaces ?? EngineSurface.all
    }

    var anyOpen: Bool { !windows.isEmpty }

    func isOnScreen(_ window: AppWindow) -> Bool {
        guard let key = surfaces.first(where: { $0.window == window })?.key else { return false }
        return windows[key]?.occlusionState.contains(.visible) == true
    }

    /// The windows the snapshot's effects ask to come forward with the keyboard.
    static func raised(_ effects: [Effect]) -> [AppWindow] {
        effects.compactMap { effect in
            if case .raiseWindow(let window) = effect { return window }
            return nil
        }
    }

    /// The windows the snapshot's effects say the person closed.
    static func closed(_ effects: [Effect]) -> [AppWindow] {
        effects.compactMap { effect in
            if case .closeWindow(let window) = effect { return window }
            return nil
        }
    }

    /// What becomes of a surface's window: shown while the snapshot holds its view; closed only
    /// when the core said the person closed it, or with its view for the stop question; and
    /// otherwise, while it is open, left showing what it last showed, so a view the core failed
    /// to build for a moment never closes a window.
    static func step(of surface: EngineSurface, hasView: Bool, isOpen: Bool, closed: [AppWindow]) -> EngineWindowStep {
        if hasView { return .show }
        guard isOpen else { return .none }
        if surface.closesWithItsView || closed.contains(surface.window) { return .close }
        return .keep
    }

    /// How a surface's window comes forward: with the keyboard exactly when the core's effect
    /// names it, otherwise quietly when it is new and not at all when it was open.
    static func arrival(of surface: EngineSurface, isNew: Bool, raised: [AppWindow]) -> EngineWindowArrival {
        if raised.contains(surface.window) { return .withKeyboard }
        return isNew ? .quietly : .unmoved
    }

    /// Whether the snapshot's effects show the Touch ID dialog.
    static func asksPresence(_ effects: [Effect]) -> Bool {
        effects.contains { effect in
            if case .authenticatePresence = effect { return true }
            return false
        }
    }

    /// The windows the Touch ID dialog's wait keeps above other apps: the ones the same snapshot
    /// brought forward with the keyboard, as the decision window a waiting run's page opens in
    /// and presses by itself; otherwise the one the person's press was in, `origin`, while it
    /// shows; otherwise the frontmost showing of `ordered`, Overcoil's windows front to back.
    static func asking(
        raised: [EngineRaisableWindow],
        origin: EngineRaisableWindow?,
        ordered: [EngineRaisableWindow]
    ) -> [EngineRaisableWindow] {
        if !raised.isEmpty { return raised }
        if let origin, origin.isVisible, ordered.contains(where: { $0 === origin }) { return [origin] }
        return ordered.first { $0.isVisible }.map { [$0] } ?? []
    }

    func follow(_ state: OvercoilCore.State, store: ShellStore) {
        self.store = store
        lastState = state
        NSApp?.appearance = EngineAppearance.appearance(state.appearance)
        let raised = Self.raised(state.effects)
        let closed = Self.closed(state.effects)
        var keyed: [EngineRaisableWindow] = []
        for surface in surfaces {
            let content = surface.content(state, store)
            let isOpen = windows[surface.key] != nil
            switch Self.step(of: surface, hasView: content != nil, isOpen: isOpen, closed: closed) {
            case .show:
                guard let content else { continue }
                closeActions[surface.key] = surface.close(state)
                let arrival = Self.arrival(of: surface, isNew: !isOpen, raised: raised)
                let screen = EngineWindowPlacement.opening(
                    arrival, origin: store.actionWindow.flatMap { $0.isVisible ? $0.screen : nil }, main: NSScreen.main)
                let window = show(surface, content: content, title: surface.title(state) ?? "", screen: screen)
                Self.bringForward(window, arrival)
                if arrival == .withKeyboard {
                    keyed.append(window)
                }
            case .close:
                guard let window = forget(surface.key) else { continue }
                let wasKey = window.isKeyWindow
                window.close()
                if wasKey {
                    Self.keyNext(among: Array(windows.values))
                }
            case .keep, .none:
                break
            }
        }
        if Self.asksPresence(state.effects) {
            EngineFront.shared.lift(Self.asking(raised: keyed, origin: store.actionWindow, ordered: orderedOpen()))
        }
    }

    /// Overcoil's open windows, front to back as AppKit orders them.
    private func orderedOpen() -> [EngineRaisableWindow] {
        let ours = Set(windows.values.map(ObjectIdentifier.init))
        return (NSApp?.orderedWindows ?? []).filter { ours.contains(ObjectIdentifier($0)) }
    }

    /// Lets go of the surface's window, returning it.
    private func forget(_ key: String) -> NSWindow? {
        hosts[key]?.contentSizeChanged = nil
        hosts[key] = nil
        closeActions[key] = nil
        let window = windows.removeValue(forKey: key)
        resizing[key] = nil
        window?.delegate = nil
        return window
    }

    /// The surface's window with the snapshot's content, opened on `screen` when it wasn't, not
    /// yet ordered.
    private func show(_ surface: EngineSurface, content: AnyView, title: String, screen: NSScreen?) -> NSWindow {
        if let window = windows[surface.key], let host = hosts[surface.key] {
            host.show(Self.hosted(content))
            window.title = title
            fit(window, host: host, isNew: false)
            return window
        }
        let host = EngineWindowHost(rootView: Self.hosted(content))
        // The canvas draws its own 40 point title bar with the native controls over its start,
        // so the content starts at the window's top rather than under the title bar's safe area,
        // which would push it 32 down and make the window 32 taller than its content.
        host.safeAreaRegions = []
        let window = Self.window(for: surface, host: host, title: title)
        window.delegate = self
        windows[surface.key] = window
        hosts[surface.key] = host
        let key = surface.key
        host.contentSizeChanged = { [weak self] in self?.refits.request(key) }
        fit(window, host: host, isNew: true, screen: screen)
        return window
    }

    /// A window's content with the tooltips its controls show drawn inside it (`EngineTooltip`).
    static func hosted(_ content: AnyView) -> AnyView {
        AnyView(content.engineTooltipHost())
    }

    /// A new window for `surface` around `host`, not yet ordered or placed. It stays where it is
    /// while Overcoil isn't the active app, as the Touch ID dialog leaves it, and never hides
    /// with the app's deactivation: only the person closes it. `deferred` keeps it from the
    /// window server until it is first ordered, as a test makes one.
    static func window(for surface: EngineSurface, host: NSView, title: String, deferred: Bool = false) -> NSWindow {
        let window = NSWindow(
            contentRect: NSRect(origin: .zero, size: host.fittingSize),
            styleMask: surface.controls ? [.titled, .closable, .miniaturizable, .fullSizeContentView] : [.titled, .fullSizeContentView],
            backing: .buffered,
            defer: deferred
        )
        window.titlebarAppearsTransparent = true
        window.titleVisibility = .hidden
        window.title = title
        window.isReleasedWhenClosed = false
        window.hidesOnDeactivate = false
        window.isMovableByWindowBackground = true
        window.identifier = NSUserInterfaceItemIdentifier(surface.key)
        window.contentView = host
        if !surface.controls {
            for button in [NSWindow.ButtonType.closeButton, .miniaturizeButton, .zoomButton] {
                window.standardWindowButton(button)?.isHidden = true
            }
        } else {
            window.standardWindowButton(.zoomButton)?.isEnabled = false
        }
        return window
    }

    /// Brings `window` forward as `arrival` says, activating the app through `activate`, by
    /// default `EngineActivation.activate()`, and keeping it in front once the activation
    /// completes through `front`, by default the app's own `EngineFront`.
    static func bringForward(
        _ window: EngineRaisableWindow,
        _ arrival: EngineWindowArrival,
        activate: @MainActor () -> Void = EngineActivation.activate,
        isActive: @MainActor () -> Bool = { NSApp?.isActive ?? false },
        front: EngineFront? = nil
    ) {
        switch arrival {
        case .withKeyboard:
            // Activation completes after this returns, and AppKit then orders the app's windows
            // as it picks, so the window is held and brought front again once it has
            // (`EngineFront`).
            (front ?? .shared).raised(window, wasActive: isActive())
            // The menu's panel, a link and the launch leave the accessory app inactive, so it
            // activates before the window takes the keyboard. The store closes the menu after
            // this (`ShellStore.aroundWindows(_:)`). The Touch ID dialog takes the keyboard from
            // the window that asked for it, and once it goes macOS hands it to the app that was
            // active before Overcoil, so the core raises that window again with the dialog's
            // answer and it comes back the same way (`EngineActivation`).
            activate()
            window.makeKeyAndOrderFront(nil)
        case .quietly:
            window.orderFrontRegardless()
        case .unmoved:
            break
        }
    }

    /// Gives the keyboard to the window under one of Overcoil's that just closed while it held it:
    /// AppKit hands it to no other window of an accessory app, so a window opened over another,
    /// as setup's Try it opens the result, left the one under it inactive once it closed. The
    /// next is the frontmost of `remaining` on the screen, by AppKit's order front to back.
    static func keyNext(among remaining: [NSWindow]) {
        let order = NSApp?.orderedWindows ?? []
        let ranked = remaining.sorted { lhs, rhs in
            (order.firstIndex(of: lhs) ?? Int.max) < (order.firstIndex(of: rhs) ?? Int.max)
        }
        nextKey(ranked.map { $0 as EngineKeyableWindow })?.makeKeyAndOrderFront(nil)
    }

    /// The window to take the keyboard from `ranked`, front to back: the first one showing that
    /// can take it.
    static func nextKey(_ ranked: [EngineKeyableWindow]) -> EngineKeyableWindow? {
        ranked.first { $0.isVisible && $0.canBecomeKey }
    }

    /// Sizes and places the window as `EngineWindowPlacement` says: as tall as its content, no
    /// taller than 800 (the content stops there itself, `engineCanvas(width:)`) or the screen less
    /// its margins, and wholly inside the screen's visible frame; a taller body scrolls inside the
    /// window (`EngineScrollingBody`), so the footer stays. It runs for each snapshot and each
    /// time the content's own size changes (`EngineWindowHost`), so a section opened or closed
    /// in the window grows or shrinks it, its top edge kept. A new window goes on `screen`, as
    /// `EngineWindowPlacement.opening(_:origin:main:)` picks it; an open one stays on its own,
    /// and moves only when its size changes. The bound and the frame come from that one screen:
    /// a window not yet shown reports the screen under its placeholder frame, which needn't be
    /// where it shows.
    private func fit(_ window: NSWindow, host: NSHostingView<AnyView>, isNew: Bool, screen: NSScreen? = nil) {
        let content = window.frameRect(forContentRect: NSRect(origin: .zero, size: host.fittingSize)).size
        guard let visible = (isNew ? screen ?? NSScreen.main : window.screen ?? NSScreen.main)?.visibleFrame else {
            window.setContentSize(host.fittingSize)
            return
        }
        let frame = EngineWindowPlacement.frame(
            content: content,
            current: isNew ? nil : window.frame,
            visible: visible,
            others: isNew ? openFrames(besides: window, on: visible) : []
        )
        let key = window.identifier?.rawValue ?? ""
        if resizing[key] == window.frame.size { resizing[key] = nil }
        guard Self.resizes(isNew: isNew, current: window.frame.size, fitted: frame.size, resizingTo: resizing[key]) else { return }
        let animate = Self.animatesResize(
            isNew: isNew, onScreen: window.isVisible, liveResize: window.inLiveResize,
            reduceMotion: NSWorkspace.shared.accessibilityDisplayShouldReduceMotion,
            from: window.frame.size, to: frame.size
        )
        resizing[key] = animate ? frame.size : nil
        window.setFrame(frame, display: true, animate: animate)
        if window.frame.size == frame.size { resizing[key] = nil }
        // A size the content took while the resize ran is fitted at the next turn.
        if animate { refits.request(key) }
    }

    /// Whether a window of `current` size fitted to `fitted` takes a new frame: a new window
    /// always; an open one the person moved stays where they put it until its size changes, and
    /// one on its way to `fitted` on an animated resize already, as a fit its own frames bring
    /// finds it, asks for nothing.
    static func resizes(isNew: Bool, current: CGSize, fitted: CGSize, resizingTo: CGSize?) -> Bool {
        isNew || (fitted != current && fitted != resizingTo)
    }

    /// Whether a window's frame takes its new size on the system's own animated resize: an open
    /// window on the screen whose height changes by a point or more, and never one opening, one
    /// the person is resizing or under Reduce Motion, which take their size at once.
    static func animatesResize(isNew: Bool, onScreen: Bool, liveResize: Bool, reduceMotion: Bool,
                               from: CGSize, to: CGSize) -> Bool {
        !isNew && onScreen && !liveResize && !reduceMotion && abs(to.height - from.height) >= 1
    }

    /// The frames of Overcoil's other windows showing on the screen whose visible frame is
    /// `visible`, front to back, which a new window opens clear of.
    private func openFrames(besides window: NSWindow, on visible: CGRect) -> [CGRect] {
        let ours = Set(windows.values.map(ObjectIdentifier.init))
        return (NSApp?.orderedWindows ?? [])
            .filter { $0 !== window && $0.isVisible && ours.contains(ObjectIdentifier($0)) }
            .map(\.frame)
            .filter { $0.intersects(visible) }
    }

    func windowDidBecomeKey(_ notification: Notification) {
        guard let window = notification.object as? NSWindow,
              let key = window.identifier?.rawValue,
              let surface = surfaces.first(where: { $0.key == key }),
              let state = lastState,
              let action = surface.activated(state),
              let store
        else { return }
        store.send(action)
    }

    func windowShouldClose(_ sender: NSWindow) -> Bool {
        guard let key = sender.identifier?.rawValue,
              let surface = surfaces.first(where: { $0.key == key }),
              let store
        else { return true }
        // The snapshot's close, or, for a window showing what it last showed, the one its view
        // last gave. With neither, the window closes here and the follower lets it go.
        guard let close = lastState.flatMap(surface.close) ?? closeActions[key] else {
            _ = forget(key)
            return true
        }
        // The core decides nothing and says the window closed (`closeWindow`), which closes it.
        store.send(close)
        return false
    }
}
