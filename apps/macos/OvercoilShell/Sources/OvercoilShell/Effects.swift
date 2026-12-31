// What the shell does natively on the core's behalf: opening a path, a link a routine reported or
// a System Settings pane, putting a run's details or a prompt on the pasteboard and telling the
// core once a copy control's "Copied" has had its moment, asking the person
// for their presence, the steps on the runtime helper's background item and on the app's own login
// item, quitting, moving the app to the Applications folder, reading which agent hosts are on this Mac, running a host's official installer
// and adding Overcoil's server to its configuration, reading the Fix with targets this Mac offers
// and handing a failed run to one, the folder panel, opening the menu for a link or its
// shortcut, and closing the menu once a row opened something. Rendered content reaches none of these except through an effect the core emitted.

import AppKit
import Foundation
import OvercoilCore

public protocol EffectPerformer {
    @MainActor func perform(_ effect: Effect, store: ShellStore)
}

/// The System Settings panes the core's controls open, by the anchors macOS names.
public enum SettingsURL {
    public static func url(for pane: SettingsPane) -> URL? {
        switch pane {
        case .fullDiskAccess:
            return URL(string: "x-apple.systempreferences:com.apple.preference.security?Privacy_AllFiles")
        case .notifications:
            return URL(string: "x-apple.systempreferences:com.apple.Notifications-Settings.extension")
        }
    }
}

/// The effects performed with the operating system.
public struct SystemEffects: EffectPerformer {
    public init() {}

    @MainActor
    static func copy(_ text: String, request: UInt64?, write: (String) -> Bool, answer: (Action) -> Void) {
        let written = write(text)
        if let request { answer(.copyFinished(request: request, written: written)) }
    }

    @MainActor
    public func perform(_ effect: Effect, store: ShellStore) {
        switch effect {
        case .openPath(let path):
            NSWorkspace.shared.open(URL(fileURLWithPath: path))
        case .copyText(let text, let request):
            // A run's details as the result window copies them, with the core's redaction markers
            // and escapes, or a prompt: the shell adds and removes nothing.
            Self.copy(text, request: request, write: {
                NSPasteboard.general.clearContents()
                return NSPasteboard.general.setString($0, forType: .string)
            }, answer: store.send)
        case .endCopiedAfter(let ms):
            // The copy control just pressed says "Copied" until the core's time for it has
            // passed; the core then reads the snapshot again and the control reads as before.
            Task { @MainActor in
                try? await Task.sleep(nanoseconds: ms * 1_000_000)
                store.send(.copiedEnded)
            }
        case .sendRun(let commandId):
            // The snapshot that shows the pressed Run's loader is published; the core asks the
            // runtime next, after every call the person already made.
            store.inOrder { await $0.perform(.window(act: .commandsSendRun(commandId: commandId))) }
        case .endRunShownAfter(let ms):
            Task { @MainActor in
                try? await Task.sleep(nanoseconds: ms * 1_000_000)
                store.send(.runEndShown)
            }
        case .endAskingAfter(let ms):
            Task { @MainActor in
                try? await Task.sleep(nanoseconds: ms * 1_000_000)
                store.send(.askingEnded)
            }
        case .openUrl(let url):
            // The core checked the address's form; the system opens the exact string in the
            // person's default browser, and the shell adds nothing to it.
            if let url = URL(string: url) {
                NSWorkspace.shared.open(url)
            }
        case .openSystemSettings(let pane):
            if let url = SettingsURL.url(for: pane) {
                NSWorkspace.shared.open(url)
            }
        case .authenticatePresence(let reason, let token, let seconds, let password):
            // The dialog blocks its thread until the person answers, so it runs off the main
            // thread. The bindings turn the answer into the core's action, a cancel included,
            // carrying the ask's token back unread, and the core sends the decision and words
            // any failure itself. Whether the password may stand in for Touch ID is the core's.
            // The window the press was in stays above other apps while the dialog is up, and
            // goes back to its level once the answer's snapshot has been followed (`EngineFront`).
            Task.detached {
                let answer = authenticatePresence(
                    reason: reason, token: token, seconds: seconds, password: password)
                await MainActor.run {
                    store.send(answer)
                    store.inOrder { _ in EngineFront.shared.answered() }
                }
            }
        case .checkBackground:
            // The background item's steps wait on ServiceManagement or launchctl, so they run
            // off the main thread; each returns the core's action for the status that holds.
            Task.detached {
                let answer = checkBackground()
                await MainActor.run {
                    store.send(answer)
                }
            }
        case .registerBackground:
            Task.detached {
                let answer = registerBackground()
                await MainActor.run {
                    store.send(answer)
                }
            }
        case .restartRuntime:
            Task.detached {
                let answer = restartRuntime()
                await MainActor.run {
                    store.send(answer)
                }
            }
        case .chooseFolder(let path):
            // The system's folder panel is the person's choice; the core takes the folder they
            // chose and registers nothing until they add it with Touch ID. It is a sheet on the
            // window whose press asked for it, setup's Change or the Commands window's Add
            // folder, so it opens over that window on its screen.
            let panel = NSOpenPanel()
            panel.canChooseDirectories = true
            panel.canChooseFiles = false
            panel.canCreateDirectories = true
            panel.allowsMultipleSelection = false
            panel.directoryURL = FolderPanel.start(for: path)
            let chose = { (response: NSApplication.ModalResponse) in
                guard response == .OK, let chosen = panel.url else { return }
                store.send(.onboardingFolderChosen(path: chosen.path))
            }
            if let window = FolderPanel.host(store.actionWindow) {
                panel.beginSheetModal(for: window, completionHandler: chose)
            } else {
                panel.begin(completionHandler: chose)
            }
        case .raiseWindow:
            // The window may open with this very snapshot, so `EngineWindowFollower` brings it
            // forward once the other effects are done and the snapshot's windows are open, and
            // before the menu closes.
            break
        case .closeWindow:
            // Only the person closes a window: `EngineWindowFollower` closes the one this names
            // once the snapshot no longer holds its view.
            break
        case .closeMenu:
            // A row opened a window or the settings file, so the menu gets out of the way, as a
            // macOS menu does. The store performs this after `EngineWindowFollower` brought the
            // window forward, while the menu still held the keyboard (`ShellStore.aroundWindows`).
            EngineMenuPanel.close()
        case .openMenu:
            // A link asked for the menu: the status item's button is pressed as a click does.
            EngineMenuPanel.open()
        case .toggleMenu:
            // The menu's shortcut opens the menu, or closes it while it shows.
            EngineMenuPanel.toggle()
        case .quitApp:
            // Quitting stops the app and its status item; the runtime is the helper's and keeps
            // running.
            NSApp.terminate(nil)
        case .moveToApplications:
            // Copying the bundle and Gatekeeper's assessment of the copy take seconds, so the
            // move runs off the main thread; the bindings return the core's action for how it
            // ended, after which the core quits the app so the copy in Applications opens.
            Task.detached {
                let answer = moveToApplications()
                await MainActor.run {
                    store.send(answer)
                }
            }
        case .installUpdate(let stagedApp):
            // Verifying the staged bundle reads its whole signature, so it runs off the main
            // thread; the bindings return the core's action saying whether the update started,
            // after which the core asks the app to quit so the update can swap the bundles.
            Task.detached {
                let answer = installUpdate(stagedApp: stagedApp)
                await MainActor.run {
                    store.send(answer)
                }
            }
        case .checkAppLoginItem:
            // The app's own login item's steps wait on ServiceManagement, so they run off the
            // main thread; each returns the core's action for the status that holds.
            Task.detached {
                let answer = checkAppLoginItem()
                await MainActor.run {
                    store.send(answer)
                }
            }
        case .registerAppLoginItem:
            Task.detached {
                let answer = registerAppLoginItem()
                await MainActor.run {
                    store.send(answer)
                }
            }
        case .unregisterAppLoginItem:
            Task.detached {
                let answer = unregisterAppLoginItem()
                await MainActor.run {
                    store.send(answer)
                }
            }
        case .detectAgents:
            // Detection reads files and starts nothing; it runs off the main thread, and the
            // bindings return the core's action naming the hosts found.
            Task.detached {
                let answer = detectAgents()
                await MainActor.run {
                    store.send(answer)
                }
            }
        case .installAgent(let host):
            // The vendor's installer downloads and runs for minutes, off the main thread; the
            // bindings run it and look for the host again, and each phase they hear goes to the
            // core as it comes. The installer's output never reaches the shell.
            let listener = InstallProgressRelay(host: host, store: store)
            Task.detached {
                let answer = installAgent(host: host, listener: listener)
                await MainActor.run {
                    store.send(answer)
                }
            }
        case .configureAgent(let host):
            // Adding the server writes the host's configuration file, so it runs off the main
            // thread; the bindings return the core's action saying what it did.
            Task.detached {
                let answer = configureAgent(host: host)
                await MainActor.run {
                    store.send(answer)
                }
            }
        case .sendSecretValue:
            // The secure field whose Save was pressed answers it with `setSecret`, its value
            // going straight from the field to the core; with no field, an empty value.
            store.sendSecretField()
        case .log(let line):
            ShellStore.logLine(line)
        case .checkStreamDeck:
            // Reads two files and starts nothing, off the main thread; the bindings return the
            // core's action saying whether Stream Deck is installed and its plugin's version.
            Task.detached {
                let answer = checkStreamDeck()
                await MainActor.run {
                    store.send(answer)
                }
            }
        case .openStreamDeckInstaller:
            // The installer is the bundle's own file, found at run time. Stream Deck opens it and
            // asks the person to install the plugin; the shell installs nothing itself.
            if let installer = Bundle.main.url(forResource: "Overcoil", withExtension: "streamDeckPlugin"),
               let streamDeck = NSWorkspace.shared.urlForApplication(withBundleIdentifier: "com.elgato.StreamDeck") {
                NSWorkspace.shared.open(
                    [installer], withApplicationAt: streamDeck, configuration: NSWorkspace.OpenConfiguration())
            }
        case .findFixTargets:
            // Detection waits on the person's login shell for up to its bound and on Launch
            // Services, so it runs off the main thread; the bindings return the core's action
            // naming the targets found and the default terminal. Nothing is opened or started
            // but that shell and, for the Codex app's own program, its version.
            Task.detached {
                let answer = findFixTargets()
                await MainActor.run {
                    store.send(answer)
                }
            }
        case .handOffFix(let handoff):
            // A Fix with press: the bindings find the targets again, plan the launch from the
            // hand-off, which names the package file and nothing of the run, and start it with
            // `open`, all behind the platform interface; they wait on the login shell, so they
            // run off the main thread, and return the core's action saying what started. The
            // shell opens nothing itself.
            Task.detached {
                let answer = handOffFix(handoff: handoff)
                await MainActor.run {
                    store.send(answer)
                }
            }
        case .handOffSettingsFix(let handoff):
            // Fix with on the settings file's problems, performed as a run's press is: the
            // hand-off names the settings file and each problem, never what the file holds.
            Task.detached {
                let answer = handOffSettingsFix(handoff: handoff)
                await MainActor.run {
                    store.send(answer)
                }
            }
        }
    }
}

/// Hands each installer phase the bindings hear to the core, on the main actor, as the host's
/// progress.
final class InstallProgressRelay: InstallListener, @unchecked Sendable {
    let host: AgentHost
    let store: ShellStore

    init(host: AgentHost, store: ShellStore) {
        self.host = host
        self.store = store
    }

    func phase(phase: InstallPhase) {
        let host = host
        let store = store
        Task { @MainActor in
            store.send(.agentInstallProgress(host: host, phase: phase))
        }
    }
}

/// The folder panel: the window it is a sheet on, and the folder it starts in.
enum FolderPanel {
    /// The window the folder panel is a sheet on: the one whose press asked for it while it
    /// shows, is one of Overcoil's windows rather than the menu's panel, and holds no other
    /// sheet; nil opens the panel as a window of its own.
    @MainActor
    static func host(_ window: NSWindow?) -> NSWindow? {
        guard let window,
              holdsSheet(showing: window.isVisible, isPanel: window is NSPanel, hasSheet: window.attachedSheet != nil)
        else { return nil }
        return window
    }

    /// Whether a window holds the panel as a sheet: one showing, no panel, with no sheet already.
    static func holdsSheet(showing: Bool, isPanel: Bool, hasSheet: Bool) -> Bool {
        showing && !isPanel && !hasSheet
    }

    /// Where the panel starts: the nearest folder that exists at or above the path the field
    /// holds, with `~` read as the home folder, or the home folder.
    static func start(for path: String) -> URL {
        let files = FileManager.default
        var candidate = URL(fileURLWithPath: (path as NSString).expandingTildeInPath)
        while candidate.path != "/" {
            var directory: ObjCBool = false
            if files.fileExists(atPath: candidate.path, isDirectory: &directory), directory.boolValue {
                return candidate
            }
            candidate.deleteLastPathComponent()
        }
        return files.homeDirectoryForCurrentUser
    }
}
