// The menu's keyboard shortcut (decision 0043): the core holds the settings file's
// `menu_bar.shortcut` in the snapshot while there is a menu to open, and the shell registers it
// with the hot key API, which needs no permission, unregisters it when it goes, and sends the
// core's action for each press. Which shortcut, and what a press does, are the core's.

import AppKit
import Carbon.HIToolbox
import OvercoilCore
import os

/// The unified log's lines about the menu's shortcut and its panel, in the app's subsystem, so a
/// walk can tell a shortcut that never registered, a press that never arrived and a panel the
/// menu bar never presented apart. They name key codes and outcomes, nothing the person typed.
let menuLog = Logger(subsystem: "dev.overcoil.app", category: "menu")

/// A key and its modifiers as the hot key API takes them: a virtual key code and Carbon's
/// modifier mask.
struct HotKeyChord: Equatable {
    let keyCode: UInt32
    let modifiers: UInt32
}

/// The hot key API's names for the core's shortcut.
enum MenuShortcutKeys {
    /// The letters' key codes in the alphabet's order, as the core counts a letter's position.
    static let letters: [Int] = [
        kVK_ANSI_A, kVK_ANSI_B, kVK_ANSI_C, kVK_ANSI_D, kVK_ANSI_E, kVK_ANSI_F, kVK_ANSI_G,
        kVK_ANSI_H, kVK_ANSI_I, kVK_ANSI_J, kVK_ANSI_K, kVK_ANSI_L, kVK_ANSI_M, kVK_ANSI_N,
        kVK_ANSI_O, kVK_ANSI_P, kVK_ANSI_Q, kVK_ANSI_R, kVK_ANSI_S, kVK_ANSI_T, kVK_ANSI_U,
        kVK_ANSI_V, kVK_ANSI_W, kVK_ANSI_X, kVK_ANSI_Y, kVK_ANSI_Z,
    ]
    /// The digits' key codes, 0 to 9.
    static let digits: [Int] = [
        kVK_ANSI_0, kVK_ANSI_1, kVK_ANSI_2, kVK_ANSI_3, kVK_ANSI_4,
        kVK_ANSI_5, kVK_ANSI_6, kVK_ANSI_7, kVK_ANSI_8, kVK_ANSI_9,
    ]
    /// The function keys' key codes, f1 to f12 as the file writes them.
    static let functions: [Int] = [
        kVK_F1, kVK_F2, kVK_F3, kVK_F4, kVK_F5, kVK_F6,
        kVK_F7, kVK_F8, kVK_F9, kVK_F10, kVK_F11, kVK_F12,
    ]

    /// The chord the shortcut registers as, or nil for a key the table doesn't hold.
    static func chord(for shortcut: MenuShortcut) -> HotKeyChord? {
        let code: Int?
        switch shortcut.key {
        case .letter(let position):
            code = letters.indices.contains(Int(position)) ? letters[Int(position)] : nil
        case .digit(let digit):
            code = digits.indices.contains(Int(digit)) ? digits[Int(digit)] : nil
        case .function(let number):
            code = functions.indices.contains(Int(number) - 1) ? functions[Int(number) - 1] : nil
        case .space:
            code = kVK_Space
        }
        guard let code else { return nil }
        var modifiers = 0
        if shortcut.control { modifiers |= controlKey }
        if shortcut.option { modifiers |= optionKey }
        if shortcut.shift { modifiers |= shiftKey }
        if shortcut.command { modifiers |= cmdKey }
        return HotKeyChord(keyCode: UInt32(code), modifiers: UInt32(modifiers))
    }
}

/// What registers one global shortcut for the app: the hot key API, or a stand-in in the tests, so
/// no test registers a real shortcut.
@MainActor
protocol MenuShortcutRegistering: AnyObject {
    /// Registers `chord`, calling `pressed` on each press; false when the platform refused it,
    /// as for a combination another app registered first.
    func register(_ chord: HotKeyChord, pressed: @escaping @MainActor () -> Void) -> Bool
    /// Unregisters the shortcut registered last, if any.
    func unregister()
}

/// Keeps the registration in step with the snapshot's shortcut: registers it when it appears or
/// changes and unregisters it when it goes. A press sends the core's `pressMenuShortcut`, and a
/// refused registration the core's `menuShortcutTaken`, once for each shortcut followed.
@MainActor
public final class MenuShortcutFollower {
    private let registrar: MenuShortcutRegistering
    /// The shortcut followed last, registered or refused.
    private(set) var followed: MenuShortcut?

    init(registrar: MenuShortcutRegistering) {
        self.registrar = registrar
    }

    func follow(_ shortcut: MenuShortcut?, send: @escaping @MainActor (Action) -> Void) {
        guard shortcut != followed else { return }
        registrar.unregister()
        followed = shortcut
        guard let shortcut, let chord = MenuShortcutKeys.chord(for: shortcut) else { return }
        let registered = registrar.register(chord) { send(.pressMenuShortcut) }
        if !registered {
            send(.menuShortcutTaken(shortcut: shortcut))
        }
    }
}

/// The hot key API: `RegisterEventHotKey` on the application's event target, exclusively, so a
/// combination another process registered first is refused rather than shared. The window server
/// sends the app the press of that combination alone; nothing else typed reaches it.
@MainActor
final class CarbonHotKeys: MenuShortcutRegistering {
    /// The registration's ID, which the press carries back.
    private static let id = EventHotKeyID(signature: OSType(0x4F76_436F), id: 1)
    private var registered: EventHotKeyRef?
    private var handler: EventHandlerRef?
    private var pressed: (@MainActor () -> Void)?

    func register(_ chord: HotKeyChord, pressed: @escaping @MainActor () -> Void) -> Bool {
        unregister()
        guard installHandler() else {
            menuLog.error("menu shortcut not registered: its press handler was not installed")
            return false
        }
        var reference: EventHotKeyRef?
        let status = RegisterEventHotKey(
            chord.keyCode, chord.modifiers, Self.id, GetApplicationEventTarget(),
            OptionBits(kEventHotKeyExclusive), &reference)
        guard status == noErr, let reference else {
            menuLog.error(
                "menu shortcut not registered: key code \(chord.keyCode, privacy: .public), modifiers \(chord.modifiers, privacy: .public), OSStatus \(status, privacy: .public)")
            return false
        }
        menuLog.notice(
            "menu shortcut registered: key code \(chord.keyCode, privacy: .public), modifiers \(chord.modifiers, privacy: .public)")
        registered = reference
        self.pressed = pressed
        return true
    }

    func unregister() {
        if let registered {
            UnregisterEventHotKey(registered)
        }
        registered = nil
        pressed = nil
    }

    /// Installs the handler of the presses once. The application's event target delivers them on
    /// the main thread.
    private func installHandler() -> Bool {
        if handler != nil { return true }
        var kind = EventTypeSpec(eventClass: OSType(kEventClassKeyboard), eventKind: UInt32(kEventHotKeyPressed))
        let me = Unmanaged.passUnretained(self).toOpaque()
        let status = InstallEventHandler(GetApplicationEventTarget(), { _, _, context in
            guard let context else { return OSStatus(eventNotHandledErr) }
            let keys = Unmanaged<CarbonHotKeys>.fromOpaque(context).takeUnretainedValue()
            MainActor.assumeIsolated {
                menuLog.notice("menu shortcut pressed")
                keys.pressed?()
            }
            return noErr
        }, 1, &kind, me, &handler)
        return status == noErr
    }
}
