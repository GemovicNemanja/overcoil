// The app: the menu bar icon and its menu, and the windows the core opens (the decision window and
// the others `EngineWindowFollower` follows), with no main window (spec/design/core-screens.md).
// Everything any of them shows comes from the core through the store; this file holds the scene's,
// the status item's and the URL event's own idiom and nothing else.

import AppKit
import OvercoilShell
import SwiftUI

/// The app's lifecycle: it runs as an accessory in the menu bar, with no window at launch and no
/// Dock icon. The bundle's `LSUIElement` makes it an accessory from the moment macOS starts it,
/// however it was opened, so it never takes a Dock tile, not even for the first moments of a
/// launch from the Finder; nothing here changes its activation policy.
final class OvercoilDelegate: NSObject, NSApplicationDelegate {
    /// The store the app opened, which a link's URL is handed to.
    @MainActor static var store: ShellStore?

    /// The launch's first read, with whether macOS opened the app at login, which the launch's
    /// Apple event says while it is being handled. The first read also asks what macOS reports
    /// for the app's own login item, so a login launch has its status item. The store's timer
    /// then runs only while the menu shows or a window is open.
    func applicationDidFinishLaunching(_ notification: Notification) {
        let atLogin = ShellStore.launchedAtLogin(NSAppleEventManager.shared().currentAppleEvent)
        MainActor.assumeIsolated {
            Self.store?.send(.launched(atLogin: atLogin))
        }
    }

    /// A link such as a notification's opens its item. The URL goes to the core as it arrived;
    /// the core decides what it names and which window shows it.
    func application(_ application: NSApplication, open urls: [URL]) {
        MainActor.assumeIsolated {
            for url in urls {
                Self.store?.send(.openItem(url: url.absoluteString))
            }
        }
    }
}

@main
struct OvercoilApp: App {
    @NSApplicationDelegateAdaptor(OvercoilDelegate.self) private var delegate
    @StateObject private var store: ShellStore

    init() {
        // The uninstall's step runs instead of the app when the core recognizes the arguments;
        // the core decides what they mean and prints the outcome.
        if let code = ShellStore.launchCommand(arguments: CommandLine.arguments) {
            exit(code)
        }
        // Before anything writes to the runtime's socket, so a closed peer is an error and not
        // the end of the process.
        ProcessSignals.ignoreBrokenPipe()
        let opened: ShellStore
        do {
            opened = try ShellStore.open()
        } catch {
            // Without the platform's identity there is no support directory to reach, so the
            // process ends with the reason on stderr rather than showing a window it cannot fill.
            FileHandle.standardError.write(Data("overcoil: \(error)\n".utf8))
            exit(1)
        }
        // The first read waits for the launch's Apple event (`applicationDidFinishLaunching`).
        OvercoilDelegate.store = opened
        _store = StateObject(wrappedValue: opened)
    }

    /// Whether the icon is in the menu bar: while the core holds the menu, which it does while
    /// the settings file's `menu_bar.show` is true. The person changes it in the settings file,
    /// so a removal from the menu bar itself changes nothing here.
    var menuInserted: Binding<Bool> {
        Binding(get: { store.state.menu != nil }, set: { _ in })
    }

    var body: some Scene {
        MenuBarExtra(isInserted: menuInserted) {
            if let menu = store.state.menu {
                EngineMenuScreen(menu: menu, store: store)
            }
        } label: {
            if let icon = store.state.menu?.icon {
                EngineIconLabel(icon: icon, store: store)
            }
        }
        .menuBarExtraStyle(.window)
    }
}
