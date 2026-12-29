// The one place the shell talks to the core: actions go in, the snapshot comes out, and the
// effects a snapshot carries are performed natively. The shell holds no other state.

import AppKit
import CoreServices
import Foundation
import OvercoilCore
import os

/// What one call into the core left: the snapshot, only when it is newer than the last one the
/// store read, and the refusal, if the call was refused.
struct CoreOutcome {
    let state: State?
    let error: ShellError?
}

/// Serializes calls into the core off the main thread, in the order they were sent, and reads
/// the snapshot after a call only when its revision moved, so a timer's refresh that finds
/// nothing new copies nothing across.
actor CoreDispatcher {
    private let application: Application
    /// The revision of the last snapshot read.
    private var published: UInt64

    /// `published` is the revision of the snapshot the store already holds.
    init(application: Application, published: UInt64) {
        self.application = application
        self.published = published
    }

    func dispatch(_ action: Action) -> CoreOutcome {
        call { try application.dispatch(action: action) }
    }

    /// Saves the open slot sheet's slot with the value from its secure field. The value is not
    /// an action and never enters a snapshot.
    func setSecret(_ value: String) -> CoreOutcome {
        call { try application.setSecret(value: value) }
    }

    private func call(_ body: () throws -> Void) -> CoreOutcome {
        var refusal: ShellError?
        do {
            try body()
        } catch let error as ShellError {
            refusal = error
        } catch {
            refusal = .Action(message: String(describing: error))
        }
        return CoreOutcome(state: newer(), error: refusal)
    }

    /// The snapshot, when the core derived one since the last read that differs from it or
    /// carries effects; nil when the store already holds it.
    private func newer() -> State? {
        let revision = application.revision()
        guard revision != published else { return nil }
        published = revision
        return Self.read(application)
    }

    /// The stack the snapshot is read on. Lifting it copies the whole snapshot several times
    /// over, which outgrows the 512 KB stack of the threads an actor runs on.
    private static let readingStack = 16 << 20

    /// Reads the snapshot on a thread of its own with `readingStack`, waiting for it.
    private static func read(_ application: Application) -> State {
        final class Slot: @unchecked Sendable {
            var state: State?
        }
        let slot = Slot()
        let done = DispatchSemaphore(value: 0)
        let reader = Thread {
            slot.state = application.state()
            done.signal()
        }
        reader.stackSize = readingStack
        reader.start()
        done.wait()
        // The thread sets the slot before it signals, so the wait always leaves it set.
        return slot.state!
    }
}

/// The snapshot the views draw, and the way they send actions.
@MainActor
public final class ShellStore: ObservableObject {
    @Published public private(set) var state: State
    /// The last refusal, for the log; the state carries the readable notice.
    @Published public private(set) var lastError: ShellError?
    /// Where a refusal is logged as it changes: the unified log by default.
    private let errorLog: (ShellError) -> Void

    /// The core behind the store, or nil for a recorded snapshot, which no action changes.
    private let dispatcher: CoreDispatcher?
    private let effects: EffectPerformer
    /// The timer that reads what waits and what runs again, while the menu shows or a window is
    /// open.
    private var refresher: Task<Void, Never>?
    /// The last call the views started, which the next one waits for, so the core takes a
    /// secure field's hand-off and the press after it in the order they were made.
    private var lastCall: Task<Void, Never>?
    /// What shows the panel to drag Overcoil into the Full Disk Access list, or nil to show
    /// none, as in every test and recorded snapshot.
    private let diskAccessPanel: DiskAccessPanelPresenting?
    private var diskAccessFollower = DiskAccessFollower()
    /// What opens the engine app's windows as the state holds them, or nil to open none, as in
    /// every test and recorded snapshot.
    private let engineWindows: EngineWindowsFollowing?
    /// What registers the menu's shortcut as the snapshot holds it, or nil to register none, as in
    /// every test that sets none and every recorded snapshot.
    private let menuShortcut: MenuShortcutFollower?
    /// The secure field whose Save was pressed last, while it shows: the value the core asks for
    /// with `sendSecretValue` once Touch ID answered.
    weak var secretField: SecretFieldValue?
    /// What holds the image the menu bar icon's label draws for the snapshot's icon, the flow's
    /// frames included, or nil for the label to draw the still image and to touch no status
    /// item, as in every test that sets none and every recorded snapshot.
    var statusIcon: EngineIconFollower?
    /// What counts the running times on the screen each second, or nil to count none, as in every
    /// test that sets none and every recorded snapshot.
    var runningTimes: RunningTimesCounter?
    /// The window the person's press or key was in when they sent the last action, or nil when
    /// no press of theirs sent it, as a notification's or a link's opening does: a window that
    /// action opens goes on its screen, and the folder panel it asks for is a sheet on it
    /// (`EngineActionOrigin`).
    private(set) weak var actionWindow: NSWindow?

    public init(
        application: Application,
        effects: EffectPerformer = SystemEffects(),
        diskAccessPanel: DiskAccessPanelPresenting? = nil,
        engineWindows: EngineWindowsFollowing? = nil,
        menuShortcut: MenuShortcutFollower? = nil,
        errorLog: @escaping (ShellError) -> Void = ShellStore.logRefusal
    ) {
        let revision = application.revision()
        self.dispatcher = CoreDispatcher(application: application, published: revision)
        self.effects = effects
        self.diskAccessPanel = diskAccessPanel
        self.engineWindows = engineWindows
        self.menuShortcut = menuShortcut
        self.errorLog = errorLog
        self.state = application.state()
    }

    /// The unified log's home for what the core refused, so a press that changed nothing can be
    /// traced afterwards.
    private nonisolated static let log = Logger(subsystem: "dev.overcoil.app", category: "core")

    /// Logs one refusal. Its text is the core's error, which never holds a secret's value or an
    /// input the person typed, so it is logged as public, readable without a debugger.
    public nonisolated static func logRefusal(_ error: ShellError) {
        log.error("refused: \(String(describing: error), privacy: .public)")
    }

    /// Logs a line the core's `log` effect carries: something it did by itself, such as ending a
    /// wait that outlasted the Touch ID dialog. The core's line never holds a secret's value or
    /// an input the person typed, so it is logged as public.
    public nonisolated static func logLine(_ line: String) {
        log.notice("\(line, privacy: .public)")
    }

    /// A store that draws one recorded snapshot and has no core behind it: every action is
    /// dropped and no effect is performed, so the views can be drawn offscreen as they stand.
    init(snapshot: State) {
        self.dispatcher = nil
        self.effects = SystemEffects()
        self.diskAccessPanel = nil
        self.engineWindows = nil
        self.menuShortcut = nil
        self.errorLog = { _ in }
        self.state = snapshot
    }

    /// Opens the application for this user through the platform, with the bundle this process
    /// runs from, which the core judges against the installed locations.
    public static func open() throws -> ShellStore {
        let identity = try platformIdentity()
        let store = ShellStore(
            application: try Application.open(support: identity.support, uid: identity.uid, bundle: identity.bundle),
            diskAccessPanel: SystemDiskAccessPanel(),
            engineWindows: EngineWindowFollower(),
            menuShortcut: MenuShortcutFollower(registrar: CarbonHotKeys())
        )
        store.statusIcon = EngineIconFollower()
        store.countRunningTimes(waking: RunningTimesTimer(), shows: { [weak store] in store?.isOnScreen($0) == true })
        store.runningTimes?.watchWindows()
        return store
    }

    /// The step the process's arguments ask the core for instead of the window, such as the
    /// uninstall's unregistration: its exit code, or nil to open the window.
    public nonisolated static func launchCommand(arguments: [String]) -> Int32? {
        OvercoilCore.launchCommand(arguments: arguments)
    }

    /// Whether macOS opened the app as a login item, read from the launch's Apple event: the open
    /// application event carries `keyAELaunchedAsLogInItem` as its property (decision 0015). A
    /// launch the person made from the Finder, Spotlight, the Dock or `open` carries none, and
    /// neither does a missing event.
    public nonisolated static func launchedAtLogin(_ event: NSAppleEventDescriptor?) -> Bool {
        guard let event, event.eventClass == AEEventClass(kCoreEventClass),
              event.eventID == AEEventID(kAEOpenApplication)
        else { return false }
        return event.paramDescriptor(forKeyword: AEKeyword(keyAEPropData))?.enumCodeValue
            == OSType(keyAELaunchedAsLogInItem)
    }

    /// Whether the timer runs.
    var isRefreshing: Bool { refresher != nil }

    /// How often what waits, what runs and the menu's runs are read again, while the menu shows
    /// or a window is open.
    public static let pendingInterval: UInt64 = 2_000_000_000

    /// Reads what changes again every `pendingInterval` while the menu is in the menu bar, one of
    /// the engine app's windows is open or the panel to drag Overcoil into the Full Disk Access
    /// list is up, whose grant the timer's status read notices, and stops once none is, so with
    /// the menu off and no window the app reads nothing (decision 0015).
    private func followWhatShows() {
        guard dispatcher != nil else { return }
        guard state.menu != nil || state.diskAccessHelper != nil || engineWindows?.anyOpen == true
        else {
            refresher?.cancel()
            refresher = nil
            return
        }
        guard refresher == nil else { return }
        refresher = Task { [weak self] in
            while !Task.isCancelled {
                try? await Task.sleep(nanoseconds: Self.pendingInterval)
                guard !Task.isCancelled, let self else { return }
                await self.tick()
            }
        }
    }

    /// One turn of the timer: reads what waits and what runs again, then hands the snapshot's
    /// icon to the status item's follower again, even when nothing changed, so a change of
    /// Reduce Motion or a label left on the button reaches it within one turn
    /// (`EngineIconFollower`).
    func tick() async {
        await perform(.refreshPending)
        statusIcon?.follow(state.menu?.icon)
    }

    /// Counts the running times of the surfaces `shows` says are on the screen, one `countRunning`
    /// at each instant the snapshot names (`RunningTimesCounter`).
    func countRunningTimes(waking: RunningTimesWaking, now: @escaping () -> Date = { ShellClock.now() },
                           shows: @escaping (RunningSurface) -> Bool) {
        runningTimes = RunningTimesCounter(waking: waking, now: now, shows: shows) { [weak self] in
            await self?.perform(.countRunning)
        }
    }

    /// Whether the menu's panel or a window is on the screen, where its running time is seen.
    func isOnScreen(_ surface: RunningSurface) -> Bool {
        switch surface {
        case .menu: EngineMenuPanel.shown?.isVisible == true
        case .commands: engineWindows?.isOnScreen(.commands) == true
        case .result: engineWindows?.isOnScreen(.result) == true
        }
    }

    /// Sends one action and publishes the snapshot after it, once every call sent before it is
    /// done.
    public func send(_ action: Action) {
        actionWindow = EngineActionOrigin.window(of: NSApp?.currentEvent)
        inOrder { await $0.perform(action) }
    }

    /// Runs `work` once every call started before it is done.
    func inOrder(_ work: @escaping @MainActor (ShellStore) async -> Void) {
        let previous = lastCall
        lastCall = Task {
            await previous?.value
            await work(self)
        }
    }

    /// Waits until every call started so far is done.
    func settled() async {
        while let call = lastCall {
            await call.value
            if lastCall == call { return }
        }
    }

    /// Sends one action and waits for its snapshot.
    public func perform(_ action: Action) async {
        guard let dispatcher else { return }
        guard publish(await dispatcher.dispatch(action)) else { return }
        follow(state)
    }

    /// The snapshot's effects split around the windows following it: every effect in the core's
    /// order before them, except `closeMenu`, which comes after them. The menu bar's panel holds
    /// the keyboard while it shows without Overcoil being the active app (from macOS 27 the menu
    /// bar lends the panel the key focus and the app the person was in stays frontmost), and
    /// macOS grants the app's activation only while it does: once the menu closes, the keyboard
    /// is back with that app and a window the person opened from a row would stay behind it. So
    /// the window comes forward with the keyboard first, and the menu closes after, on the same
    /// turn, before anything is drawn.
    nonisolated static func aroundWindows(_ effects: [Effect]) -> (before: [Effect], after: [Effect]) {
        var before: [Effect] = []
        var after: [Effect] = []
        for effect in effects {
            if case .closeMenu = effect {
                after.append(effect)
            } else {
                before.append(effect)
            }
        }
        return (before, after)
    }

    /// Performs what a new snapshot asks for: its effects, the windows it holds and the status
    /// item's icon, then the menu closing when it asks for that (`aroundWindows(_:)`), the menu's
    /// shortcut, the timer and the drag-in panel.
    func follow(_ snapshot: OvercoilCore.State) {
        let effects = Self.aroundWindows(snapshot.effects)
        for effect in effects.before {
            perform(effect: effect)
        }
        engineWindows?.follow(snapshot, store: self)
        statusIcon?.follow(snapshot.menu?.icon)
        for effect in effects.after {
            perform(effect: effect)
        }
        menuShortcut?.follow(snapshot.menuShortcut) { [weak self] action in self?.send(action) }
        followWhatShows()
        runningTimes?.follow(snapshot.runningTimes)
        // After the effects, so System Settings is on its way before the panel looks for it.
        if let diskAccessPanel {
            diskAccessFollower.follow(snapshot.diskAccessHelper, presenter: diskAccessPanel, store: self)
        }
    }

    /// Hands the secret whose Save was pressed to the core, which asked for it once Touch ID
    /// answered, and empties the field; the field is handed over once. With none, as when the
    /// field left the screen while the dialog was up, an empty value goes, which the core
    /// answers by saying nothing was saved, so the save never waits for a value that won't come.
    func sendSecretField() {
        let value = secretField?.take() ?? ""
        secretField = nil
        inOrder { await $0.setSecret(value) }
    }

    /// Hands a secure field's `value` to the core for the secret it asked for, and publishes and
    /// follows the snapshot after it, which holds no value, as an action's: the open windows
    /// draw what the save left, such as the Secrets window's new row and its emptied fields, at
    /// once rather than the next time the core moves.
    func setSecret(_ value: String) async {
        guard let dispatcher else { return }
        guard publish(await dispatcher.setSecret(value)) else { return }
        follow(state)
    }

    /// Publishes what a call left: the refusal when it differs from the last, which is logged,
    /// and the snapshot when the core read a newer one. Returns whether there was a newer
    /// snapshot, whose effects are then performed; an unchanged one publishes nothing, so no
    /// view is drawn again.
    @discardableResult
    private func publish(_ outcome: CoreOutcome) -> Bool {
        if lastError != outcome.error {
            lastError = outcome.error
            if let error = outcome.error {
                errorLog(error)
            }
        }
        guard let next = outcome.state else { return false }
        state = next
        return true
    }

    /// Performs one effect natively, for a control whose effect the state carries.
    public func perform(effect: Effect) {
        guard dispatcher != nil else { return }
        effects.perform(effect, store: self)
    }
}
