// The panel to drag Overcoil into System Settings' Full Disk Access list: what its icon drags,
// where it goes and how it keeps beside System Settings' window, the core's words it draws, and that it shows and closes as the core's state
// says, through a presenter that records instead of showing. Nothing here puts a panel on the
// screen or opens System Settings.

import AppKit
import OvercoilCore
@testable import OvercoilShell
import XCTest

/// Records what the store asked the panel to do instead of showing it.
@MainActor
final class RecordingPanel: DiskAccessPanelPresenting {
    var shown: [DiskAccessHelperView] = []
    var closed = 0

    func show(_ helper: DiskAccessHelperView, store: ShellStore) {
        shown.append(helper)
    }

    func close() {
        closed += 1
    }
}

final class DiskAccessHelperTests: ShellTestCase {
    static let helper = DiskAccessHelperView(
        title: "Drag Overcoil into the list",
        line: "or switch it on if it\u{2019}s listed",
        itemLabel: "Overcoil",
        closeLabel: "Close",
        close: .closeDiskAccessHelper
    )

    /// The grant belongs to the outer app bundle (decision 0008), so the icon drags it from
    /// wherever the process runs inside it, and only the bundle, never a file within it.
    func testTheIconDragsTheOuterAppBundle() {
        let app = URL(fileURLWithPath: "/Applications/Overcoil.app")
        XCTAssertEqual(DiskAccessDrag.item(for: app).path, "/Applications/Overcoil.app")
        XCTAssertEqual(
            DiskAccessDrag.item(for: URL(fileURLWithPath: "/Applications/Overcoil.app/Contents/Library/LoginItems/OvercoilRuntime.app")).path,
            "/Applications/Overcoil.app"
        )
        XCTAssertEqual(
            DiskAccessDrag.item(for: URL(fileURLWithPath: "/Users/someone/Apps/Overcoil.app/Contents/MacOS/Overcoil")).path,
            "/Users/someone/Apps/Overcoil.app"
        )
        XCTAssertTrue(DiskAccessDrag.item(for: app).isFileURL)
        // Outside any app bundle, as a test runner is, the bundle read at run time is its own.
        let elsewhere = URL(fileURLWithPath: "/usr/local/bin/tool")
        XCTAssertEqual(DiskAccessDrag.item(for: elsewhere), elsewhere)
        XCTAssertEqual(DiskAccessDrag.appItem, DiskAccessDrag.item(for: Bundle.main.bundleURL))
    }

    /// The drag carries the bundle's file URL, which is what System Settings' list takes from
    /// Finder, and offers a copy or a link outside Overcoil and nothing inside it.
    func testTheDragCarriesTheBundlesFileURL() throws {
        let app = URL(fileURLWithPath: "/Applications/Overcoil.app", isDirectory: true)
        let pasteboard = NSPasteboard.withUniqueName()
        defer { pasteboard.releaseGlobally() }
        let writer = DiskAccessDrag.writer(for: app)
        XCTAssertTrue(writer.writableTypes(for: pasteboard).contains(.fileURL))
        pasteboard.clearContents()
        XCTAssertTrue(pasteboard.writeObjects([writer]))
        let read = try XCTUnwrap(pasteboard.readObjects(forClasses: [NSURL.self]) as? [URL])
        XCTAssertEqual(read.map(\.path), ["/Applications/Overcoil.app"])
        XCTAssertEqual(DiskAccessDrag.operations(outside: true), [.copy, .link, .generic])
        XCTAssertEqual(DiskAccessDrag.operations(outside: false), [])
    }

    /// Beside System Settings' window where the screen has room, so the list stays clear;
    /// otherwise at the bottom-right corner of the visible screen.
    func testThePanelSitsBesideSystemSettingsWhereItFits() {
        let visible = CGRect(x: 0, y: 0, width: 1440, height: 875)
        let panel = CGSize(width: 340, height: 80)
        let gap = DiskAccessPlacement.gap
        let margin = DiskAccessPlacement.margin
        let corner = CGPoint(x: 1440 - margin - 340, y: margin)
        XCTAssertEqual(DiskAccessPlacement.origin(panel: panel, settings: nil, visible: visible), corner)

        // Room on the right: right of the window, its middle at the window's.
        let settings = CGRect(x: 300, y: 200, width: 715, height: 600)
        XCTAssertEqual(
            DiskAccessPlacement.origin(panel: panel, settings: settings, visible: visible),
            CGPoint(x: settings.maxX + gap, y: settings.midY - 40)
        )
        // No room on the right: on the left.
        let rightward = CGRect(x: 600, y: 200, width: 715, height: 600)
        XCTAssertEqual(
            DiskAccessPlacement.origin(panel: panel, settings: rightward, visible: visible),
            CGPoint(x: 600 - gap - 340, y: rightward.midY - 40)
        )
        // Neither side: under the window at its right edge.
        let wide = CGRect(x: 100, y: 300, width: 1240, height: 500)
        XCTAssertEqual(
            DiskAccessPlacement.origin(panel: panel, settings: wide, visible: visible),
            CGPoint(x: wide.maxX - 340, y: 300 - gap - 80)
        )
        // The window fills the screen: the corner.
        XCTAssertEqual(DiskAccessPlacement.origin(panel: panel, settings: visible, visible: visible), corner)
        // A window near the top keeps the panel on the screen.
        let high = CGRect(x: 300, y: 820, width: 715, height: 40)
        XCTAssertEqual(DiskAccessPlacement.origin(panel: panel, settings: high, visible: visible).y, 875 - 80)
    }

    /// System Settings' frontmost ordinary window, from the bounds the window list gives without
    /// any permission, turned from its top-down measure into AppKit's.
    func testSystemSettingsWindowIsReadFromTheWindowList() {
        func window(_ owner: pid_t, layer: Int, _ frame: CGRect) -> [String: Any] {
            [
                kCGWindowOwnerPID as String: owner,
                kCGWindowLayer as String: layer,
                kCGWindowBounds as String: frame.dictionaryRepresentation as NSDictionary,
            ]
        }
        let screens = [CGRect(x: 0, y: 0, width: 1440, height: 900)]
        let list = [
            window(7, layer: 0, CGRect(x: 0, y: 0, width: 500, height: 400)),
            window(42, layer: 25, CGRect(x: 10, y: 10, width: 30, height: 30)),
            window(42, layer: 0, CGRect(x: 200, y: 100, width: 715, height: 600)),
            window(42, layer: 0, CGRect(x: 0, y: 0, width: 715, height: 600)),
        ]
        XCTAssertEqual(
            DiskAccessPlacement.frontWindow(in: list, owners: [42], primaryHeight: 900, screens: screens),
            CGRect(x: 200, y: 900 - 700, width: 715, height: 600)
        )
        XCTAssertNil(DiskAccessPlacement.frontWindow(in: list, owners: [9], primaryHeight: 900, screens: screens))
        XCTAssertNil(DiskAccessPlacement.frontWindow(in: [], owners: [42], primaryHeight: 900, screens: screens))

        // System Settings' own small windows, one past the screens' left edge as macOS 27 keeps
        // one, a clear one, and one on no screen, are passed over for its settings window.
        var clear = window(42, layer: 0, CGRect(x: 300, y: 100, width: 715, height: 600))
        clear[kCGWindowAlpha as String] = 0.0
        let crowded = [
            window(42, layer: 0, CGRect(x: -234, y: 692, width: 103, height: 177)),
            clear,
            window(42, layer: 0, CGRect(x: 3000, y: 100, width: 715, height: 600)),
            window(42, layer: 0, CGRect(x: 200, y: 100, width: 715, height: 600)),
        ]
        XCTAssertEqual(
            DiskAccessPlacement.frontWindow(in: crowded, owners: [42], primaryHeight: 900, screens: screens),
            CGRect(x: 200, y: 900 - 700, width: 715, height: 600)
        )
    }

    /// The screen that holds most of a window: the laptop under a larger display above it, as the
    /// walk's Mac has them; none for a window on no screen, which then takes the panel's fallback
    /// rather than whichever screen comes first.
    func testTheScreenHoldingMostOfAWindowIsTheOnesItLiesOn() {
        let laptop = CGRect(x: 0, y: 0, width: 1512, height: 982)
        let above = CGRect(x: 0, y: 982, width: 5120, height: 1440)
        let screens = [laptop, above]
        XCTAssertEqual(DiskAccessPlacement.holding(CGRect(x: 2190, y: 1300, width: 740, height: 600), screens: screens), 1)
        XCTAssertEqual(DiskAccessPlacement.holding(CGRect(x: 300, y: 200, width: 715, height: 600), screens: screens), 0)
        // Across the two, mostly on the laptop.
        XCTAssertEqual(DiskAccessPlacement.holding(CGRect(x: 300, y: 500, width: 715, height: 600), screens: screens), 0)
        XCTAssertNil(DiskAccessPlacement.holding(CGRect(x: -900, y: 0, width: 715, height: 600), screens: screens))
        XCTAssertNil(DiskAccessPlacement.holding(laptop, screens: []))

        // System Settings' window where the walk found it: the panel sits right of it on the same
        // display, never at that display's far corner.
        let settings = CGRect(x: 2190, y: 1300, width: 740, height: 600)
        let origin = DiskAccessPlacement.origin(panel: CGSize(width: 360, height: 80), settings: settings, visible: above)
        XCTAssertEqual(origin.x, settings.maxX + DiskAccessPlacement.gap)
    }

    /// The panel keeps beside System Settings' window as it opens and moves, stays where it is
    /// while the window can't be read, and once the person moved it, stays where they put it.
    func testThePanelFollowsSystemSettingsUntilThePersonMovesIt() {
        let placed = CGPoint(x: 4740, y: 1002)
        XCTAssertEqual(
            DiskAccessPlacement.step(placed: placed, current: placed, wanted: CGPoint(x: 2942, y: 1560.5)),
            .move(CGPoint(x: 2942, y: 1561))
        )
        XCTAssertEqual(DiskAccessPlacement.step(placed: placed, current: placed, wanted: nil), .stay)
        XCTAssertEqual(DiskAccessPlacement.step(placed: placed, current: placed, wanted: placed), .stay)
        XCTAssertEqual(
            DiskAccessPlacement.step(placed: placed, current: CGPoint(x: placed.x + 0.4, y: placed.y), wanted: placed),
            .stay
        )
        XCTAssertEqual(
            DiskAccessPlacement.step(placed: placed, current: CGPoint(x: 100, y: 100), wanted: CGPoint(x: 2942, y: 1560)),
            .stop
        )
    }

    /// The panel's words are the core's: the instruction, the icon's name and the close button.
    func testThePanelSaysTheCoresWords() {
        let speech = DiskAccessHelperContent.iconSpeech(Self.helper)
        XCTAssertEqual(speech.label, Self.helper.itemLabel)
        XCTAssertEqual(speech.hint, Self.helper.title)
    }

    /// The store shows the panel when the core puts it in the state, once, and closes it when
    /// the core takes it out, which it does once the helper's check reports the grant.
    @MainActor
    func testThePanelFollowsTheState() throws {
        let support = FileManager.default.temporaryDirectory
            .appendingPathComponent("overcoil-shell-disk-access-follow-\(getpid())-\(UUID().uuidString)")
        let store = ShellStore(application: try Application.open(support: support.path, uid: getuid()), effects: RecordingEffects())
        let panel = RecordingPanel()
        var follower = DiskAccessFollower()

        follower.follow(nil, presenter: panel, store: store)
        XCTAssertTrue(panel.shown.isEmpty)
        XCTAssertEqual(panel.closed, 0, "nothing up, nothing to close")

        follower.follow(Self.helper, presenter: panel, store: store)
        follower.follow(Self.helper, presenter: panel, store: store)
        XCTAssertEqual(panel.shown, [Self.helper], "shown once while it stays")

        follower.follow(nil, presenter: panel, store: store)
        XCTAssertEqual(panel.closed, 1, "the grant landed: the core took it out")
        follower.follow(nil, presenter: panel, store: store)
        XCTAssertEqual(panel.closed, 1)
    }

    /// Open System Settings goes through the core, which opens the pane and puts the panel up;
    /// the panel's close button sends the core's action, which takes it out, and the store
    /// closes it. With no runtime behind the core, no check has found the grant on.
    @MainActor
    func testOpeningThePaneShowsThePanelAndItsCloseButtonClosesIt() async throws {
        let support = FileManager.default.temporaryDirectory
            .appendingPathComponent("overcoil-shell-disk-access-close-\(getpid())-\(UUID().uuidString)")
        let effects = RecordingEffects()
        let panel = RecordingPanel()
        let store = ShellStore(
            application: try Application.open(support: support.path, uid: getuid()),
            effects: effects,
            diskAccessPanel: panel
        )

        await store.perform(.openSystemSettings(pane: .fullDiskAccess))
        XCTAssertEqual(effects.performed, [.openSystemSettings(pane: .fullDiskAccess)])
        let helper = try XCTUnwrap(store.state.diskAccessHelper)
        XCTAssertEqual(panel.shown, [helper])
        XCTAssertTrue(store.isRefreshing, "the timer reads the grant while the panel is up, window or not")

        await store.perform(helper.close)
        XCTAssertNil(store.state.diskAccessHelper)
        XCTAssertEqual(panel.closed, 1)
        XCTAssertFalse(store.isRefreshing, "no window, no menu bar extra and no panel: nothing to read")
        XCTAssertEqual(effects.performed.count, 1, "closing opens nothing")

        // Another pane opens alone.
        await store.perform(.openSystemSettings(pane: .notifications))
        XCTAssertNil(store.state.diskAccessHelper)
        XCTAssertEqual(panel.shown.count, 1)
    }
}
