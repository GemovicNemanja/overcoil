// The menu's shortcut and its panel (decisions 0043 and 0044): the core's shortcut as the hot key API names
// it, the registration kept in step with the snapshot through a stand-in registrar, so no test
// registers a real shortcut, each press and refusal sent as the core's action, and the panel
// opened, closed and toggled through stand-ins, so no window is made and nothing is put in the
// menu bar.

import AppKit
import Carbon.HIToolbox
import OvercoilCore
@testable import OvercoilShell
import XCTest

final class MenuShortcutTests: ShellTestCase {
    private func shortcut(_ key: MenuShortcutKey, control: Bool = false, option: Bool = false,
                          shift: Bool = false, command: Bool = false) -> MenuShortcut {
        MenuShortcut(key: key, control: control, option: option, shift: shift, command: command)
    }

    func testTheDefaultShortcutIsOptionCommandO() {
        let chord = MenuShortcutKeys.chord(for: shortcut(.letter(position: 14), option: true, command: true))
        XCTAssertEqual(chord, HotKeyChord(keyCode: UInt32(kVK_ANSI_O), modifiers: UInt32(optionKey | cmdKey)))
    }

    func testEveryKeyTheCoreNamesHasItsOwnCode() {
        var codes = Set<UInt32>()
        for position in 0..<26 {
            codes.insert(MenuShortcutKeys.chord(for: shortcut(.letter(position: UInt8(position)), command: true))!.keyCode)
        }
        for digit in 0..<10 {
            codes.insert(MenuShortcutKeys.chord(for: shortcut(.digit(digit: UInt8(digit)), command: true))!.keyCode)
        }
        for number in 1...12 {
            codes.insert(MenuShortcutKeys.chord(for: shortcut(.function(number: UInt8(number)), command: true))!.keyCode)
        }
        codes.insert(MenuShortcutKeys.chord(for: shortcut(.space, command: true))!.keyCode)
        XCTAssertEqual(codes.count, 26 + 10 + 12 + 1)
        XCTAssertEqual(MenuShortcutKeys.chord(for: shortcut(.letter(position: 0), command: true))?.keyCode,
                       UInt32(kVK_ANSI_A))
        XCTAssertEqual(MenuShortcutKeys.chord(for: shortcut(.letter(position: 25), command: true))?.keyCode,
                       UInt32(kVK_ANSI_Z))
        XCTAssertEqual(MenuShortcutKeys.chord(for: shortcut(.digit(digit: 0), command: true))?.keyCode,
                       UInt32(kVK_ANSI_0))
        XCTAssertEqual(MenuShortcutKeys.chord(for: shortcut(.function(number: 12), command: true))?.keyCode,
                       UInt32(kVK_F12))
        XCTAssertNil(MenuShortcutKeys.chord(for: shortcut(.letter(position: 26), command: true)))
        XCTAssertNil(MenuShortcutKeys.chord(for: shortcut(.function(number: 0), command: true)))
        XCTAssertNil(MenuShortcutKeys.chord(for: shortcut(.function(number: 13), command: true)))
        let all = MenuShortcutKeys.chord(for: shortcut(.space, control: true, option: true, shift: true, command: true))
        XCTAssertEqual(all?.modifiers, UInt32(controlKey | optionKey | shiftKey | cmdKey))
    }

    @MainActor
    final class Registrar: MenuShortcutRegistering {
        var registered: [HotKeyChord] = []
        var unregistered = 0
        var refuse = false
        var pressed: (@MainActor () -> Void)?

        func register(_ chord: HotKeyChord, pressed: @escaping @MainActor () -> Void) -> Bool {
            registered.append(chord)
            guard !refuse else { return false }
            self.pressed = pressed
            return true
        }

        func unregister() {
            unregistered += 1
            pressed = nil
        }
    }

    @MainActor
    func testTheRegistrationFollowsTheSnapshotAndEachPressSendsTheCoresAction() {
        let registrar = Registrar()
        let follower = MenuShortcutFollower(registrar: registrar)
        var sent: [Action] = []
        let send: @MainActor (Action) -> Void = { sent.append($0) }
        let menu = shortcut(.letter(position: 14), option: true, command: true)

        follower.follow(menu, send: send)
        XCTAssertEqual(registrar.registered, [MenuShortcutKeys.chord(for: menu)!])
        // The same shortcut again, as every snapshot carries it, registers nothing more.
        follower.follow(menu, send: send)
        follower.follow(menu, send: send)
        XCTAssertEqual(registrar.registered.count, 1)

        registrar.pressed?()
        registrar.pressed?()
        XCTAssertEqual(sent, [.pressMenuShortcut, .pressMenuShortcut])

        // A new shortcut replaces it; none unregisters it and registers nothing.
        let other = shortcut(.function(number: 5), control: true, shift: true)
        follower.follow(other, send: send)
        XCTAssertEqual(registrar.registered.last, MenuShortcutKeys.chord(for: other))
        XCTAssertEqual(registrar.registered.count, 2)
        let unregisteredBefore = registrar.unregistered
        follower.follow(nil, send: send)
        XCTAssertEqual(registrar.unregistered, unregisteredBefore + 1)
        XCTAssertNil(registrar.pressed)
        XCTAssertEqual(registrar.registered.count, 2)
        XCTAssertEqual(sent.count, 2, "following sends nothing")
    }

    @MainActor
    func testARefusedRegistrationIsReportedOnceForItsShortcut() {
        let registrar = Registrar()
        registrar.refuse = true
        let follower = MenuShortcutFollower(registrar: registrar)
        var sent: [Action] = []
        let menu = shortcut(.letter(position: 14), option: true, command: true)
        for _ in 0..<3 {
            follower.follow(menu) { sent.append($0) }
        }
        XCTAssertEqual(sent, [.menuShortcutTaken(shortcut: menu)])
        XCTAssertEqual(registrar.registered.count, 1, "tried again only when the value changes")
    }

    final class Panel: EngineMenuPanelClosing {
        var isVisible: Bool
        var closed = 0
        init(visible: Bool) { isVisible = visible }
        func close() {
            closed += 1
            isVisible = false
        }
    }

    /// A status item as the panel's opener sees it: one whose menu bar offers the session ask, as
    /// from macOS 27, or one that only has its button, as before it.
    final class Opener: EngineMenuOpening {
        let asks: Bool
        var asked = 0
        var clicks = 0
        init(asks: Bool) { self.asks = asks }
        func askForPanel() -> Bool {
            guard asks else { return false }
            asked += 1
            return true
        }
        func pressButton() { clicks += 1 }
    }

    @MainActor
    func testTheShortcutTogglesThePanelAndTheLinkOnlyOpensIt() {
        XCTAssertTrue(EngineMenuPanel.statusItems().isEmpty, "a test puts nothing in the menu bar")
        let opener = Opener(asks: true)

        // Hidden: the shortcut asks the menu bar for the panel, as a click does, and looks again
        // until it shows.
        let hidden = Panel(visible: false)
        XCTAssertTrue(EngineMenuPanel.toggle(hidden, statusItems: [], openers: [opener]))
        XCTAssertEqual(opener.asked, 1)
        XCTAssertEqual(hidden.closed, 0)

        // Showing: the shortcut closes it and asks for nothing.
        let showing = Panel(visible: true)
        XCTAssertFalse(EngineMenuPanel.toggle(showing, statusItems: [], openers: [opener]))
        XCTAssertEqual(showing.closed, 1)
        XCTAssertEqual(opener.asked, 1)

        // The link asks for a hidden panel and leaves a showing one open.
        XCTAssertTrue(EngineMenuPanel.open(Panel(visible: false), statusItems: [], openers: [opener]))
        XCTAssertEqual(opener.asked, 2)
        let open = Panel(visible: true)
        XCTAssertFalse(EngineMenuPanel.open(open, statusItems: [], openers: [opener]))
        XCTAssertEqual(opener.asked, 2)
        XCTAssertEqual(open.closed, 0)

        // With no panel yet, the first press asks for it; with no status item yet, as just after
        // a link started the app, nothing is asked and it looks again.
        XCTAssertTrue(EngineMenuPanel.toggle(nil, statusItems: [], openers: [opener]))
        XCTAssertEqual(opener.asked, 3)
        XCTAssertTrue(EngineMenuPanel.toggle(nil, statusItems: [], openers: []))
        XCTAssertTrue(EngineMenuPanel.open(nil, statusItems: [], openers: []))
        XCTAssertEqual(opener.clicks, 0, "a status item the menu bar asks for is never pressed")
        XCTAssertEqual(OffscreenRendererCount.windows(), 0)
    }

    @MainActor
    func testWithoutTheSessionAskTheButtonIsPressedOnce() {
        // Before macOS 27 a press of the button opens the panel, and a second press would close
        // it, so the step presses once and doesn't look again.
        let opener = Opener(asks: false)
        XCTAssertFalse(EngineMenuPanel.open(Panel(visible: false), statusItems: [], openers: [opener]))
        XCTAssertEqual(opener.clicks, 1)
        XCTAssertFalse(EngineMenuPanel.toggle(nil, statusItems: [], openers: [opener]))
        XCTAssertEqual(opener.clicks, 2)
        XCTAssertFalse(EngineMenuPanel.open(Panel(visible: true), statusItems: [], openers: [opener]))
        XCTAssertEqual(opener.clicks, 2)
        XCTAssertEqual(opener.asked, 0)
    }
}
