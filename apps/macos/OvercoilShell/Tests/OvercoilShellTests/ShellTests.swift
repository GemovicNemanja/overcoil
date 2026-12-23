// The shell's own pieces: the store's round trip through a real application with no runtime
// behind it, a login launch told apart by its Apple event, the effects' URLs, the system
// formatters, and the rules every source keeps.

import Combine
import CoreServices
import Foundation
import OvercoilCore
@testable import OvercoilShell
import XCTest

/// Records the effects a store asked for instead of performing them.
final class RecordingEffects: EffectPerformer, @unchecked Sendable {
    var performed: [Effect] = []

    @MainActor
    func perform(_ effect: Effect, store: ShellStore) {
        performed.append(effect)
    }
}

extension XCTestCase {
    /// The shell's own sources, read from the package on disk.
    func sources() throws -> [(name: String, text: String)] {
        let directory = URL(fileURLWithPath: #filePath)
            .deletingLastPathComponent()
            .deletingLastPathComponent()
            .deletingLastPathComponent()
            .appendingPathComponent("Sources/OvercoilShell")
        let names = try FileManager.default.contentsOfDirectory(atPath: directory.path)
            .filter { $0.hasSuffix(".swift") }
        XCTAssertFalse(names.isEmpty, directory.path)
        return try names.sorted().map { name in
            (name, try String(contentsOf: directory.appendingPathComponent(name), encoding: .utf8))
        }
    }
}

final class ShellStoreTests: ShellTestCase {
    /// An open application event carrying `property` as its property, as macOS sends it.
    static func openApplication(property: OSType?) -> NSAppleEventDescriptor {
        let event = NSAppleEventDescriptor(
            eventClass: AEEventClass(kCoreEventClass),
            eventID: AEEventID(kAEOpenApplication),
            targetDescriptor: nil,
            returnID: AEReturnID(kAutoGenerateReturnID),
            transactionID: AETransactionID(kAnyTransactionID)
        )
        if let property {
            event.setParam(NSAppleEventDescriptor(enumCode: property), forKeyword: AEKeyword(keyAEPropData))
        }
        return event
    }

    func testOnlyALoginItemsOpenEventIsALoginLaunch() {
        XCTAssertTrue(ShellStore.launchedAtLogin(Self.openApplication(property: OSType(keyAELaunchedAsLogInItem))))
        // The Finder, Spotlight, the Dock and `open` send the event without the marker.
        XCTAssertFalse(ShellStore.launchedAtLogin(Self.openApplication(property: nil)))
        XCTAssertFalse(ShellStore.launchedAtLogin(Self.openApplication(property: OSType(keyAELaunchedAsServiceItem))))
        XCTAssertFalse(ShellStore.launchedAtLogin(nil))
        // Another event carrying the marker is not the launch.
        let reopen = NSAppleEventDescriptor(
            eventClass: AEEventClass(kCoreEventClass),
            eventID: AEEventID(kAEReopenApplication),
            targetDescriptor: nil,
            returnID: AEReturnID(kAutoGenerateReturnID),
            transactionID: AETransactionID(kAnyTransactionID)
        )
        reopen.setParam(NSAppleEventDescriptor(enumCode: OSType(keyAELaunchedAsLogInItem)), forKeyword: AEKeyword(keyAEPropData))
        XCTAssertFalse(ShellStore.launchedAtLogin(reopen))
    }

    @MainActor
    func testARefreshWithoutARuntimeIsANoticeNotACrash() async throws {
        let support = FileManager.default.temporaryDirectory
            .appendingPathComponent("overcoil-shell-\(getpid())-\(UUID().uuidString)")
        let effects = RecordingEffects()
        let application = try Application.open(support: support.path, uid: getuid())
        let store = ShellStore(application: application, effects: effects)
        XCTAssertNil(store.state.notice)
        XCTAssertNil(store.state.menu)

        await store.perform(.refresh)
        XCTAssertEqual(store.state.notice?.code, "runtime_unavailable")
        XCTAssertNotNil(store.lastError)
        XCTAssertNotNil(store.state.menu?.chip?.help, "the menu says why the runtime is away")
        // The effects are reading the app's own login item, which decides whether the menu bar
        // extra shows, and the helper's background item, so the menu can name why.
        XCTAssertEqual(effects.performed, [.checkAppLoginItem, .checkBackground])

        // The next action clears the notice, as the core promises; closing the Full Disk Access
        // panel reads nothing from the runtime.
        await store.perform(.closeDiskAccessHelper)
        XCTAssertNil(store.state.notice)
        XCTAssertNil(store.lastError)
    }

    /// A copy opened from outside the installed locations performs no step on the background item
    /// or the app's own login item, and its menu carries the core's note naming the installed
    /// copy.
    @MainActor
    func testACopyOutsideTheInstalledLocationsTouchesNoItemAndSaysSo() async throws {
        let support = FileManager.default.temporaryDirectory
            .appendingPathComponent("overcoil-shell-stray-\(getpid())-\(UUID().uuidString)")
        let effects = RecordingEffects()
        let application = try Application.open(
            support: support.path, uid: getuid(),
            bundle: support.appendingPathComponent("dist/build/Overcoil.app").path
        )
        let store = ShellStore(application: application, effects: effects)

        await store.perform(.refresh)
        XCTAssertEqual(effects.performed, [])
        let note = try XCTUnwrap(store.state.menu?.strayCopy)
        // The installed copy may be in either Applications folder, so the note names no path.
        XCTAssertTrue(note.contains("the Applications folder"), note)
        XCTAssertFalse(note.contains("/"), note)
    }

    /// A refused call is logged once as it changes, so a press that did nothing leaves a trace,
    /// and a call that goes through logs nothing.
    @MainActor
    func testARefusalIsLoggedAsItChanges() async throws {
        let support = FileManager.default.temporaryDirectory
            .appendingPathComponent("overcoil-shell-logged-\(getpid())-\(UUID().uuidString)")
        let application = try Application.open(support: support.path, uid: getuid())
        var logged: [ShellError] = []
        let store = ShellStore(
            application: application,
            effects: RecordingEffects(),
            errorLog: { logged.append($0) }
        )

        await store.perform(.refresh)
        XCTAssertEqual(logged.count, 1)
        XCTAssertEqual(logged.first, store.lastError)

        await store.perform(.closeDiskAccessHelper)
        XCTAssertNil(store.lastError)
        XCTAssertEqual(logged.count, 1, "a call that goes through logs nothing")

        await store.perform(.refresh)
        XCTAssertEqual(logged.count, 2, "the next refusal is logged again")
    }

    /// A call that leaves the core's snapshot as it was publishes nothing, so no view observing
    /// the store is drawn again; one that changes it publishes it once.
    @MainActor
    func testOnlyAChangedSnapshotIsPublished() async throws {
        let support = FileManager.default.temporaryDirectory
            .appendingPathComponent("overcoil-shell-published-\(getpid())-\(UUID().uuidString)")
        let application = try Application.open(support: support.path, uid: getuid())
        let store = ShellStore(application: application, effects: RecordingEffects())
        var published = 0
        var changes = 0
        let snapshots = store.$state.dropFirst().sink { _ in published += 1 }
        let willChange = store.objectWillChange.sink { _ in changes += 1 }
        defer {
            snapshots.cancel()
            willChange.cancel()
        }

        await store.perform(.refresh)
        XCTAssertEqual(store.state.notice?.code, "runtime_unavailable")
        XCTAssertEqual(published, 1)

        await store.perform(.closeDiskAccessHelper)
        XCTAssertNil(store.state.notice)
        XCTAssertEqual(published, 2, "the notice cleared")
        let drawn = changes

        await store.perform(.closeDiskAccessHelper)
        XCTAssertEqual(published, 2, "the same snapshot is not published again")
        XCTAssertEqual(changes, drawn, "nor is anything else")
    }

    func testTheSettingsPanesOpenByTheirAnchors() {
        XCTAssertEqual(SettingsURL.url(for: .fullDiskAccess)?.absoluteString,
                       "x-apple.systempreferences:com.apple.preference.security?Privacy_AllFiles")
        XCTAssertEqual(SettingsURL.url(for: .notifications)?.absoluteString,
                       "x-apple.systempreferences:com.apple.Notifications-Settings.extension")
    }
}

final class FormattingTests: ShellTestCase {
    func testTheProtocolsInstantsAreReadWithAndWithoutFractions() {
        let withMillis = Formatting.date(from: "2026-09-15T08:01:00.000Z")
        let whole = Formatting.date(from: "2026-09-15T08:01:00Z")
        XCTAssertNotNil(withMillis)
        XCTAssertEqual(withMillis, whole)
        XCTAssertNil(Formatting.date(from: "yesterday"))
        XCTAssertEqual(Formatting.relative("yesterday"), "yesterday", "unreadable text is shown as it is")
    }

    func testRelativeAndDayFormsComeFromTheSystem() {
        let now = Formatting.date(from: "2026-09-15T10:01:00Z")!
        let relative = Formatting.relative("2026-09-15T08:01:00Z", now: now)
        XCTAssertFalse(relative.isEmpty)
        XCTAssertNotEqual(relative, "2026-09-15T08:01:00Z")
        let dated = Formatting.dayAndClock("2026-09-01T08:01:00Z", now: now)
        XCTAssertNotEqual(dated, "2026-09-01T08:01:00Z")
        XCTAssertFalse(Formatting.bytes(4_096).isEmpty)
    }

    /// Every form writes an instant's time of day alike, whatever the region's own day-and-time
    /// style writes: "today at 9:30" beside "9:30", never "today at 09:30".
    func testEveryFormWritesTheTimeOfDayAlike() throws {
        let now = try XCTUnwrap(Formatting.date(from: "2026-09-15T10:01:00Z"))
        for stamp in ["2026-09-15T07:30:00Z", "2026-09-16T07:30:00Z", "2026-09-14T07:30:00Z", "2026-10-02T06:30:00Z"] {
            let date = try XCTUnwrap(Formatting.date(from: stamp))
            let time = Formatting.timeOfDay(ShellClock.onSystemDay(date, relativeTo: now))
            let shown = Formatting.dayAndClock(stamp, now: now)
            XCTAssertTrue(shown.contains(time), "\(shown) writes \(time) its own way")
            XCTAssertTrue(Formatting.clock(stamp, now: now).contains(time))
        }
        let today = "2026-09-15T07:30:00Z"
        XCTAssertTrue(Formatting.dayAndClock(today, now: now).hasSuffix(Formatting.clock(today, now: now)))
    }

    /// A run in the menu's Recent says when it ended in the Recent form: its time today, its
    /// short weekday within six days of today, yesterday included, and otherwise its short date,
    /// with the year when it isn't this year's, as the canvas's "Fri · Claude Code" reads. A result's
    /// head keeps the day and time, "Friday at 9:00".
    func testRecentWritesAnEarlierDayAsItsShortWeekday() throws {
        let locale = Formatting.locale
        Formatting.locale = Locale(identifier: "en_US@rg=jpzzzz")
        defer { Formatting.locale = locale }

        // Changing NSTimeZone.default leaves TimeZone.current, which formats the clock, alone.
        // Build the same local September mornings in the formatter's own zone on every Mac.
        var calendar = Calendar(identifier: .gregorian)
        calendar.timeZone = .current
        let wire = ISO8601DateFormatter()
        func stamp(_ day: Int, year: Int = 2026, hour: Int = 8, minute: Int = 30) throws -> String {
            let local = DateComponents(year: year, month: 9, day: day, hour: hour, minute: minute)
            return wire.string(from: try XCTUnwrap(calendar.date(from: local)))
        }
        let now = try XCTUnwrap(Formatting.date(from: stamp(15, hour: 10, minute: 1)))
        let recent = { (stamp: String) in Formatting.clockOrShortDay(stamp, now: now) }
        XCTAssertEqual(try recent(stamp(15, hour: 9, minute: 0)), "9:00")
        XCTAssertEqual(try recent(stamp(14, hour: 9, minute: 0)), "Mon", "yesterday")
        XCTAssertEqual(try recent(stamp(11)), "Fri")
        XCTAssertEqual(try recent(stamp(9)), "Wed", "six days before today")
        XCTAssertEqual(try recent(stamp(8)), "Sep 8", "a week before today")
        XCTAssertEqual(try recent(stamp(8, year: 2025)), "Sep 8, 2025", "an earlier year")
        XCTAssertEqual(recent("yesterday"), "yesterday", "unreadable text is shown as it is")

        let line: [StatusPart] = [
            .time(at: try stamp(11), style: .clockOrShortDay, tone: nil, onDate: nil),
            .words(text: " \u{b7} Claude Code", tone: nil),
        ]
        XCTAssertEqual(StatusLine.plain(line, now: now), "Fri \u{b7} Claude Code")
        XCTAssertEqual(try Formatting.clock(stamp(11, hour: 9, minute: 0), now: now, startsSentence: true), "Friday at 9:00")
    }

    /// A review's schedule reads its next run on a line of its own, "next" and the instant in the
    /// Day and time form, uncapitalized after the core's word, never the protocol's RFC 3339
    /// string.
    func testAFactsNextLineFormatsItsInstant() throws {
        let now = try XCTUnwrap(Formatting.date(from: "2026-09-15T10:01:00Z"))
        let stamp = "2026-09-16T07:00:00.000Z"
        let line: [StatusPart] = [
            .words(text: "next ", tone: nil),
            .time(at: stamp, style: .dayAndClock, tone: nil, onDate: nil),
        ]
        let shown = StatusLine.plain(line, now: now)
        XCTAssertEqual(shown, "next " + Formatting.dayAndClock(stamp, now: now))
        XCTAssertFalse(shown.contains("2026"), shown)
    }
}

/// Rules every source of the shell keeps.
final class ShellSourceTests: ShellTestCase {
    /// A control in an engine window shows its help in the window's own tooltip card, which stays
    /// inside the window (`EngineTooltip`), never the system's, which opens at the pointer and can
    /// run past the window's edge. Only the drag-in panel beside System Settings, which hosts no
    /// card, keeps the system's.
    func testEngineWindowsShowNoSystemTooltip() throws {
        for (name, text) in try sources() where name != "DiskAccessHelper.swift" {
            XCTAssertFalse(text.contains(".help("), "\(name) shows a system tooltip")
        }
    }

    func testTheShellNeverBuildsTextAPersonReadsFromAnError() throws {
        for (name, text) in try sources() {
            XCTAssertFalse(text.contains("localizedDescription"), name)
            XCTAssertFalse(text.contains("presenceFailed("), "\(name): a failure carries no text")
            // The one place an error becomes text is the store's log of a refusal the core
            // already turned into a notice; no view reads that log.
            let describesAnError = text.contains("describing: error") || text.contains("\\(error")
            XCTAssertEqual(describesAnError, name == "ShellStore.swift", name)
            if name != "ShellStore.swift" {
                XCTAssertFalse(text.contains("lastError"), "\(name) reads the log")
            }
        }
    }

    /// Every face a view sets comes from `EngineFont`: Inter for words and the system's
    /// monospaced face for quoted data, so no text falls back to the system's own face.
    func testEveryFaceComesFromTheEngineFonts() throws {
        for (name, text) in try sources() where name != "EngineTheme.swift" {
            for system in [".system(size", "Font.system(", "systemFont(", "monospacedSystemFont("] {
                XCTAssertFalse(text.contains(system), "\(name) names \(system)")
            }
        }
    }

    func testThePresenceStepSendsWhatTheBindingsReturn() throws {
        let effects = try XCTUnwrap(sources().first { $0.name == "Effects.swift" }).text
        XCTAssertTrue(effects.contains("store.send(answer)"))
        // The window kept above other apps while the dialog is up goes back after the answer's
        // snapshot, whatever the answer was.
        XCTAssertTrue(effects.contains("store.send(answer)\n                    store.inOrder { _ in EngineFront.shared.answered() }"))
        XCTAssertFalse(effects.contains("catch"), "the presence step handles no error of its own")
        // The ask's token goes back as the core gave it; no source reads it.
        // The dialog's password fallback follows the core's word, never the shell's.
        XCTAssertTrue(effects.contains("reason: reason, token: token, seconds: seconds, password: password)"))
        for (name, text) in try sources() {
            XCTAssertFalse(text.contains("token =="), "\(name) compares a token")
        }
    }

    func testTheBackgroundAndAgentStepsSendWhatTheBindingsReturn() throws {
        let effects = try XCTUnwrap(sources().first { $0.name == "Effects.swift" }).text
        for step in ["checkBackground()", "registerBackground()", "restartRuntime()", "configureAgent(host: host)"] {
            XCTAssertTrue(effects.contains("let answer = \(step)"), step)
        }
        // The test runner is not the app's bundle, so the adapter reads nothing it could
        // change and the step reports an unknown status; nothing is registered or started.
        XCTAssertEqual(checkBackground(), .backgroundChecked(status: .unknown))
        XCTAssertNil(ShellStore.launchCommand(arguments: ["xctest"]))
    }
}
