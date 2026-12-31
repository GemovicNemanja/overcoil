// Every surface of the engine app drawn offscreen to a PNG, for a person or an agent to look at,
// in light and dark (`appearances(of:)`), beside its artboard on the canvas pages "Engine app
// (Graphite)" and "Engine app (Graphite dark)", in the Inter faces the bundle carries, which the
// target registers from the repository since it runs with no app bundle. The snapshots are the core's own: the app crate's tests
// drive the core over its fake runtime into each screen and record the state
// (`crates/app/tests/it/support`, `record_screen`), and each one is read back here through the
// generated `stateFromJson` into a store with no core behind it and drawn with the shell's clock
// pinned to the instant its core's clock read (`<state>.now.txt`). `make snapshots` runs those
// tests, then this target alone; `make test-shell` leaves it out. The images and their
// `index.json` land in `apps/macos/build/snapshots/`, which is never committed.

import AppKit
import Foundation
import OvercoilCore
@testable import OvercoilShell
import SwiftUI
import XCTest

/// An engine app window in the canvas's frame, its controls drawn as the canvas draws them.
struct EngineFramed<Content: View>: View {
    @ViewBuilder let content: () -> Content
    @Environment(\.colorScheme) private var scheme

    var body: some View {
        EngineWindowFrame(palette: .of(scheme)) { content() }
            .environment(\.engineDrawsWindowControls, true)
    }
}

/// Fix with's menu in the canvas's popover frame: radius 8 inside its hairline.
struct EngineMenuFrame<Content: View>: View {
    var radius = EngineMetrics.radiusLarge
    @ViewBuilder let content: () -> Content
    @Environment(\.colorScheme) private var scheme

    var body: some View {
        let palette = EnginePalette.of(scheme)
        content()
            .clipShape(RoundedRectangle(cornerRadius: radius))
            .overlay(RoundedRectangle(cornerRadius: radius).strokeBorder(palette.rule, lineWidth: 1))
    }
}

final class SnapshotTests: XCTestCase {
    /// The repository, from this file's place in it.
    static let repository = URL(fileURLWithPath: #filePath)
        .deletingLastPathComponent() // OvercoilShellSnapshots
        .deletingLastPathComponent() // Tests
        .deletingLastPathComponent() // OvercoilShell
        .deletingLastPathComponent() // macos
        .deletingLastPathComponent() // apps
        .deletingLastPathComponent()

    static let states = repository.appendingPathComponent("target/tmp/screen-states")
    static let fonts = repository.appendingPathComponent("apps/macos/Overcoil/Fonts")

    override class func setUp() {
        super.setUp()
        EngineFont.register(directory: fonts)
        // Every surface is drawn as where macOS is set to always show scroll bars, so one that
        // showed the system's would show it here.
        let defaults = UserDefaults.standard
        let kept = defaults.volatileDomain(forName: UserDefaults.argumentDomain)
        defaults.setVolatileDomain(kept.merging(["AppleShowScrollBars": "Always"]) { $1 }, forName: UserDefaults.argumentDomain)
    }
    static let output = repository.appendingPathComponent("apps/macos/build/snapshots")

    /// One image: the recorded state it draws, what it draws of it, and its file's name.
    struct Shot {
        enum Part {
            /// The panel to drag Overcoil into the Full Disk Access list, its content alone as
            /// it floats beside System Settings, with the app's icon as the bundle carries it.
            case diskAccessHelper
            /// The engine app's menu, alone at its width inside the canvas's panel frame, in light
            /// and dark.
            case engineMenu
            /// The engine app's menu bar icon on the canvas's 56 by 32 tile at the image's top left,
            /// over the menu it opens, in light and dark.
            case engineIcon
            /// The decision window in the canvas's window frame with its controls drawn, at its
            /// width and as tall as its content, in light and dark.
            case engineDecisions
            /// The decision window as `engineDecisions` draws it, but whole, past its 800 bound,
            /// so a long page's lower panels show.
            case engineDecisionsWhole
            /// The stop question in the canvas's window frame, in light and dark.
            case engineQuestion
            /// One of the engine app's windows, by its `EngineSurface` key, in the canvas's window
            /// frame with its controls drawn, in light and dark.
            case engineWindow(String)
            /// Setup's window in the canvas's window frame with its controls drawn, at its 720
            /// width and as tall as its page, in light and dark.
            case engineSetup
            /// Fix with's split button on the result footer's quiet fill, and its menu alone in
            /// the canvas's panel frame at its 320 width, in light and dark.
            case fixWith
        }

        let screen: String
        let state: String
        let part: Part
        /// The screen's height a long state is drawn in, as the window follower bounds a window
        /// on it (`EngineWindowPlacement.tallest(visible:)`): its body scrolls and its footer
        /// stays. Nil leaves it at its own bound, 800.
        var screenHeight: CGFloat? = nil
        /// Drawn whole, past the 800 bound, for what a long body holds below it.
        var whole = false
        /// The help of the control the pointer rests on, whose tooltip shows.
        var restsOn: String? = nil
    }

    /// The visible height of a 14 inch MacBook's screen at its default scale, which the long
    /// states' windows are drawn in.
    static let laptopScreen: CGFloat = 900

    static let shots: [Shot] = [
        Shot(screen: "disk-access-helper", state: "disk-access-helper", part: .diskAccessHelper),
        // The menu, its icon, the decision window, the stop question and the other windows, each
        // beside its artboard.
        Shot(screen: "engine-menu", state: "engine-menu", part: .engineMenu),
        Shot(screen: "engine-menu-offers", state: "engine-menu-offers", part: .engineMenu),
        // "Menu Named Runs": runs made for one item, and the same with long names; and one's result.
        Shot(screen: "engine-menu-named-runs", state: "engine-menu-named-runs", part: .engineMenu),
        Shot(screen: "engine-menu-named-runs-long", state: "engine-menu-named-runs-long", part: .engineMenu),
        Shot(screen: "engine-result-named-run", state: "engine-result-named-run", part: .engineWindow("result")),
        Shot(screen: "engine-menu-schedules-paused", state: "engine-menu-schedules-paused", part: .engineMenu),
        Shot(screen: "engine-menu-notifications-off", state: "engine-menu-notifications-off", part: .engineMenu),
        Shot(screen: "engine-menu-notifications-asking", state: "engine-menu-notifications-asking", part: .engineMenu),
        Shot(screen: "engine-menu-notifications-refused", state: "engine-menu-notifications-refused", part: .engineMenu),
        Shot(screen: "engine-menu-notifications-blocked", state: "engine-menu-notifications-blocked", part: .engineMenu),
        Shot(screen: "engine-menu-stop", state: "engine-menu-stop", part: .engineMenu),
        Shot(screen: "engine-menu-running-row", state: "engine-menu-running-row", part: .engineMenu),
        // Menu Separate Sections: a running flow over six waiting and five ended, on a roomy screen
        // and on one where the sections give way, Recent alone, Needs you alone, and the question
        // Stop asks over a full Needs you.
        Shot(screen: "engine-menu-sections", state: "engine-menu-sections", part: .engineMenu),
        Shot(screen: "engine-menu-sections-small-screen", state: "engine-menu-sections", part: .engineMenu, screenHeight: 640),
        Shot(screen: "engine-menu-sections-recent", state: "engine-menu-sections-recent", part: .engineMenu),
        Shot(screen: "engine-menu-sections-needs-you", state: "engine-menu-sections-needs-you", part: .engineMenu),
        Shot(screen: "engine-menu-sections-stop-question", state: "engine-menu-sections-stop-question", part: .engineMenu),
        Shot(screen: "engine-menu-stop-question", state: "engine-menu-stop-question", part: .engineMenu),
        Shot(screen: "engine-icon-idle", state: "engine-menu-idle", part: .engineIcon),
        Shot(screen: "engine-icon-running", state: "engine-menu-running", part: .engineIcon),
        Shot(screen: "engine-icon-needs-you", state: "engine-menu", part: .engineIcon),
        Shot(screen: "engine-approve-new", state: "engine-approve-new", part: .engineDecisions),
        Shot(screen: "engine-approve-high-risk", state: "engine-approve-high-risk", part: .engineDecisions),
        Shot(screen: "engine-approve-new-code-shown", state: "engine-approve-new-code-shown", part: .engineDecisions),
        Shot(screen: "engine-approve-changed", state: "engine-approve-changed", part: .engineDecisions),
        Shot(screen: "engine-approve-changed-inputs", state: "engine-approve-changed-inputs", part: .engineDecisions),
        Shot(screen: "engine-approve-changed-hunks", state: "engine-approve-changed-hunks", part: .engineDecisions),
        Shot(screen: "engine-approve-unbuildable", state: "engine-approve-unbuildable", part: .engineDecisions),
        Shot(screen: "engine-approve-refused", state: "engine-approve-refused", part: .engineDecisions),
        Shot(screen: "engine-approve-refused-schedule", state: "engine-approve-refused-schedule", part: .engineDecisions),
        Shot(screen: "engine-approve-flow", state: "engine-approve-flow", part: .engineDecisions),
        // A review naming profiles, with its schedule's next run, which no artboard draws.
        Shot(screen: "review-profiles-and-next-run", state: "review-profiles-and-next-run", part: .engineDecisions),
        // A weekly and an interval schedule beside the long note of a missed run that runs
        // once: the timing stays whole on its line and the note wraps beside it.
        Shot(screen: "review-weekly-catch-up", state: "review-weekly-catch-up", part: .engineDecisions),
        Shot(screen: "review-interval-catch-up", state: "review-interval-catch-up", part: .engineDecisions),
        Shot(screen: "engine-approve-flow-inner", state: "engine-approve-flow-inner", part: .engineDecisions),
        Shot(screen: "engine-approve-flow-inner-blocked", state: "engine-approve-flow-inner-blocked", part: .engineDecisions),
        Shot(screen: "engine-approve-flow-inner-changed", state: "engine-approve-flow-inner-changed", part: .engineDecisions),
        Shot(screen: "engine-approve-flow-shown", state: "engine-approve-flow-shown", part: .engineDecisions),
        Shot(screen: "engine-approve-flow-blocked", state: "engine-approve-flow-blocked", part: .engineDecisions),
        Shot(screen: "engine-approve-flow-step-changed", state: "engine-approve-flow-step-changed", part: .engineDecisions),
        Shot(screen: "engine-approve-flow-and-changed-step", state: "engine-approve-flow-and-changed-step", part: .engineDecisions),
        Shot(screen: "engine-approve-flow-edges", state: "engine-approve-flow-edges", part: .engineDecisions),
        Shot(screen: "engine-approve-flow-edges-whole", state: "engine-approve-flow-edges", part: .engineDecisionsWhole),
        Shot(screen: "engine-run-touch-id", state: "engine-run-touch-id", part: .engineDecisions),
        Shot(screen: "engine-run-refused-missing", state: "engine-run-refused-missing", part: .engineDecisions),
        Shot(screen: "engine-run-refused-expired", state: "engine-run-refused-expired", part: .engineDecisions),
        Shot(screen: "engine-run-refused-used", state: "engine-run-refused-used", part: .engineDecisions),
        Shot(screen: "engine-run-refused-unknown", state: "engine-run-refused-unknown", part: .engineDecisions),
        Shot(screen: "engine-run-refused-changed", state: "engine-run-refused-changed", part: .engineDecisions),
        Shot(screen: "engine-give-secret", state: "engine-give-secret", part: .engineDecisions),
        Shot(screen: "engine-give-secret-chosen", state: "engine-give-secret-chosen", part: .engineDecisions),
        Shot(screen: "engine-scheduled-runs", state: "engine-scheduled-runs", part: .engineDecisions),
        Shot(screen: "engine-every-run-access", state: "engine-every-run-access", part: .engineDecisions),
        Shot(screen: "engine-waiting-step", state: "engine-waiting-step", part: .engineDecisions),
        Shot(screen: "engine-skip-cleanup", state: "engine-skip-cleanup", part: .engineDecisions),
        Shot(screen: "engine-connect", state: "engine-connect", part: .engineDecisions),
        Shot(screen: "engine-connect-agent", state: "engine-connect-agent", part: .engineDecisions),
        Shot(screen: "engine-connect-agent-asking", state: "engine-connect-agent-asking", part: .engineDecisions),
        Shot(screen: "engine-connect-stream-deck", state: "engine-connect-stream-deck", part: .engineDecisions),
        Shot(screen: "engine-folder-request", state: "engine-folder-request", part: .engineDecisions),
        Shot(screen: "engine-retention-request", state: "engine-retention-request", part: .engineDecisions),
        Shot(screen: "engine-settings-change", state: "engine-settings-change", part: .engineDecisions),
        Shot(screen: "engine-update-failed", state: "engine-update-failed", part: .engineDecisions),
        Shot(screen: "engine-menu-update-failed", state: "engine-menu-update-failed", part: .engineMenu),
        Shot(screen: "engine-settings-problem", state: "engine-settings-problem", part: .engineDecisions),
        Shot(screen: "engine-menu-settings-problem", state: "engine-menu-settings-problem", part: .engineMenu),
        Shot(screen: "engine-secret-import", state: "engine-secret-import", part: .engineDecisions),
        Shot(screen: "engine-secret-typed", state: "engine-secret-typed", part: .engineDecisions),
        Shot(screen: "engine-secret-import-partly", state: "engine-secret-import-partly", part: .engineDecisions),
        // The lockdown's recovery and approving unchanged commands again, which the canvas
        // doesn't draw, as pages of the same window.
        Shot(screen: "engine-recovery", state: "engine-recovery", part: .engineDecisions),
        Shot(screen: "engine-reapproval", state: "engine-reapproval", part: .engineDecisions),
        Shot(screen: "engine-stop-question", state: "engine-stop-question", part: .engineQuestion),
        Shot(screen: "engine-move-question", state: "engine-move-question", part: .engineWindow("move-question")),
        // A move that failed, which the canvas doesn't draw, with its reason under the sentence.
        Shot(screen: "engine-move-question-failed", state: "engine-move-question-failed", part: .engineWindow("move-question")),
        Shot(screen: "engine-result-success", state: "engine-result-success", part: .engineWindow("result")),
        // "Result Message": the file's text in full and the link's row; then files with cards.
        Shot(screen: "engine-result-message", state: "engine-result-message", part: .engineWindow("result")),
        // "Result Flow": a flow's kept files, its links and its steps.
        Shot(screen: "engine-result-flow", state: "engine-result-flow", part: .engineWindow("result"), whole: true),
        // "Result Flow Running", one waiting for the person, and the same flow just ended.
        Shot(screen: "engine-result-flow-running", state: "engine-result-flow-running", part: .engineWindow("result")),
        Shot(screen: "engine-result-flow-waiting", state: "engine-result-flow-waiting", part: .engineWindow("result")),
        Shot(screen: "engine-result-flow-ended", state: "engine-result-flow-ended", part: .engineWindow("result")),
        // "Result Long Step": a flow an hour in, the same just started, and a scope over items.
        Shot(screen: "engine-result-long-step", state: "engine-result-long-step", part: .engineWindow("result")),
        Shot(screen: "engine-result-long-step-started", state: "engine-result-long-step-started", part: .engineWindow("result")),
        Shot(screen: "engine-result-scope-items", state: "engine-result-scope-items", part: .engineWindow("result")),
        // A long report folded, shown whole in a body that scrolls, and whole past the bound; and
        // one in a command's own result.
        Shot(screen: "engine-result-flow-folded", state: "engine-result-flow-folded", part: .engineWindow("result")),
        Shot(screen: "engine-result-flow-unfolded", state: "engine-result-flow-unfolded", part: .engineWindow("result")),
        Shot(screen: "engine-result-flow-unfolded-whole", state: "engine-result-flow-unfolded", part: .engineWindow("result"), whole: true),
        Shot(screen: "engine-result-long-text", state: "engine-result-long-text", part: .engineWindow("result")),
        // A step's result opened from its flow's, under the back row.
        Shot(screen: "engine-result-step", state: "engine-result-step", part: .engineWindow("result")),
        // A run that failed without a word keeps its Output panel for its exit code.
        Shot(screen: "engine-result-silent-failure", state: "engine-result-silent-failure", part: .engineWindow("result")),
        Shot(screen: "engine-result-cards", state: "engine-result-cards", part: .engineWindow("result")),
        Shot(screen: "engine-result-failure", state: "engine-result-failure", part: .engineWindow("result")),
        // "Result Copied": the moment after Copy details.
        Shot(screen: "engine-result-copied", state: "engine-result-copied", part: .engineWindow("result")),
        Shot(screen: "engine-result-didnt-start", state: "engine-result-didnt-start", part: .engineWindow("result")),
        Shot(screen: "engine-result-flow-failed", state: "engine-result-flow-failed", part: .engineWindow("result")),
        // A run Run again started, under way, which the canvas doesn't draw.
        Shot(screen: "engine-result-running", state: "engine-result-running", part: .engineWindow("result")),
        Shot(screen: "engine-result-stop-question", state: "engine-result-stop-question", part: .engineWindow("result")),
        Shot(screen: "engine-menu-didnt-start", state: "engine-result-didnt-start", part: .engineMenu),
        Shot(screen: "engine-secrets", state: "engine-secrets", part: .engineWindow("secrets")),
        Shot(screen: "engine-secrets-replace", state: "engine-secrets-replace", part: .engineWindow("secrets")),
        Shot(screen: "engine-secrets-delete", state: "engine-secrets-delete", part: .engineWindow("secrets")),
        Shot(screen: "engine-secrets-empty", state: "engine-secrets-empty", part: .engineWindow("secrets")),
        Shot(screen: "engine-schedules", state: "engine-schedules", part: .engineWindow("schedules")),
        Shot(screen: "engine-schedules-edit", state: "engine-schedules-edit", part: .engineWindow("schedules")),
        Shot(screen: "engine-commands", state: "engine-commands", part: .engineWindow("commands")),
        Shot(screen: "engine-commands-running", state: "engine-commands-running", part: .engineWindow("commands")),
        // "Commands Several Runs": one command on and running twice, one off under the pointer and
        // one waiting for approval.
        Shot(screen: "engine-commands-several", state: "engine-commands-several", part: .engineWindow("commands"),
             restsOn: "Allow several runs at once"),
        // "Offer Already Running".
        Shot(screen: "engine-offer-already-running", state: "engine-offer-already-running", part: .engineDecisions),
        // The same with a title too long for the footer's line.
        Shot(screen: "engine-offer-already-running-long", state: "engine-offer-already-running-long", part: .engineDecisions),
        Shot(screen: "engine-commands-stop-question", state: "engine-commands-stop-question", part: .engineWindow("commands")),
        Shot(screen: "engine-commands-remove-folder", state: "engine-commands-remove-folder", part: .engineWindow("commands")),
        Shot(screen: "engine-connections", state: "engine-connections", part: .engineWindow("connections")),
        // "Icon Button Copied": the moment after Raycast's Copy path, its tooltip shown.
        Shot(screen: "engine-connections-copied", state: "engine-connections-copied", part: .engineWindow("connections")),
        Shot(screen: "engine-connections-agent-connect", state: "engine-connections-agent-connect",
             part: .engineWindow("connections")),
        Shot(screen: "engine-connections-not-connected", state: "engine-connections-not-connected",
             part: .engineWindow("connections")),
        // Setup's pages, each beside its "Setup …" artboard on the same pages.
        Shot(screen: "engine-setup-welcome", state: "engine-setup-welcome", part: .engineSetup),
        Shot(screen: "engine-setup-folder", state: "engine-setup-folder", part: .engineSetup),
        Shot(screen: "engine-setup-connect", state: "engine-setup-connect", part: .engineSetup),
        Shot(screen: "engine-setup-connect-connected", state: "engine-setup-connect-connected", part: .engineSetup),
        Shot(screen: "engine-setup-connect-raycast", state: "engine-setup-connect-raycast", part: .engineSetup),
        Shot(screen: "engine-setup-permissions", state: "engine-setup-permissions", part: .engineSetup),
        Shot(screen: "engine-setup-permissions-refused", state: "engine-setup-permissions-refused", part: .engineSetup),
        Shot(screen: "engine-setup-review", state: "engine-setup-review", part: .engineSetup),
        Shot(screen: "engine-setup-folder-asking", state: "engine-setup-folder-asking", part: .engineSetup),
        Shot(screen: "engine-setup-connect-asking", state: "engine-setup-connect-asking", part: .engineSetup),
        Shot(screen: "engine-setup-permissions-asking", state: "engine-setup-permissions-asking", part: .engineSetup),
        Shot(screen: "engine-setup-review-asking", state: "engine-setup-review-asking", part: .engineSetup),
        Shot(screen: "engine-setup-ready", state: "engine-setup-ready", part: .engineSetup),
        // Fix with's split button beside "Result Failure"'s footer, and its menu beside "Fix
        // With Menu", on the canvas pages "Engine app" and "Engine app (dark)".
        Shot(screen: "fix-with", state: "fix-with", part: .fixWith),
        Shot(screen: "fix-with-ask", state: "fix-with-ask", part: .fixWith),
        Shot(screen: "fix-with-copied", state: "fix-with-copied", part: .fixWith),
        // The same surfaces holding more than the canvas's samples do (`crates/app/tests/it/
        // long_content.rs`): each stays at its canvas width, and a window taller than the
        // screen scrolls under its pinned footer.
        // A decision window stops at its tallest whatever the screen, and its page scrolls once
        // under the footer, a long script shown inline in its Run block with its lines wrapped.
        Shot(screen: "long-approve-command", state: "long-approve-command", part: .engineDecisions),
        Shot(screen: "long-approve-new", state: "long-approve-new", part: .engineDecisions, screenHeight: laptopScreen),
        Shot(screen: "long-approve-new-shown", state: "long-approve-new-shown", part: .engineDecisions, screenHeight: laptopScreen),
        Shot(screen: "long-approve-changed", state: "long-approve-changed", part: .engineDecisions, screenHeight: laptopScreen),
        Shot(screen: "long-run-touch-id", state: "long-run-touch-id", part: .engineDecisions, screenHeight: laptopScreen),
        Shot(screen: "long-give-secret", state: "long-give-secret", part: .engineDecisions, screenHeight: laptopScreen),
        Shot(screen: "long-result-failure", state: "long-result-failure", part: .engineWindow("result"), screenHeight: laptopScreen),
        // Drawn whole too, for its output's lines, which scroll across inside their box.
        Shot(screen: "long-result-failure-whole", state: "long-result-failure", part: .engineWindow("result"), whole: true),
        Shot(screen: "long-menu", state: "long-menu", part: .engineMenu),
        // Twenty waiting: Needs you shows four and scrolls past them.
        Shot(screen: "long-menu-crowded", state: "long-menu-crowded", part: .engineMenu),
        Shot(screen: "long-secrets", state: "long-secrets", part: .engineWindow("secrets"), screenHeight: laptopScreen),
        Shot(screen: "long-secrets-add", state: "long-secrets-add", part: .engineWindow("secrets"), screenHeight: laptopScreen),
        Shot(screen: "long-schedules", state: "long-schedules", part: .engineWindow("schedules"), screenHeight: laptopScreen),
        Shot(screen: "long-commands", state: "long-commands", part: .engineWindow("commands"), screenHeight: laptopScreen),
        Shot(screen: "long-commands-remove-folder", state: "long-commands-remove-folder", part: .engineWindow("commands"), screenHeight: laptopScreen),
        Shot(screen: "long-connections", state: "long-connections", part: .engineWindow("connections"), screenHeight: laptopScreen),
        // The surfaces whose words and Touch ID marks follow the presence settings in force
        // (`crates/app/tests/it/presence_text.rs`): every default key loosened with the password
        // not allowed, and every decision `presence.also_ask_for` may add asked.
        Shot(screen: "presence-secrets-loosened", state: "presence-windows-loosened", part: .engineWindow("secrets")),
        Shot(screen: "presence-commands-loosened", state: "presence-windows-loosened", part: .engineWindow("commands")),
        Shot(screen: "presence-connections-loosened", state: "presence-windows-loosened", part: .engineWindow("connections")),
        Shot(screen: "presence-commands-also-asked", state: "presence-windows-also-asked", part: .engineWindow("commands")),
        Shot(screen: "presence-connections-also-asked", state: "presence-windows-also-asked", part: .engineWindow("connections")),
        Shot(screen: "presence-schedules-also-asked", state: "presence-schedules-also-asked", part: .engineWindow("schedules")),
        Shot(screen: "presence-stop-question-also-asked", state: "presence-stop-question-also-asked", part: .engineQuestion),
        Shot(screen: "presence-approve-changed-loosened", state: "presence-approve-changed-loosened", part: .engineDecisions),
        Shot(screen: "presence-recovery-loosened", state: "presence-recovery-loosened", part: .engineDecisions),
        Shot(screen: "presence-reapproval-loosened", state: "presence-reapproval-loosened", part: .engineDecisions),
        Shot(screen: "presence-setup-review-loosened", state: "presence-setup-review-loosened", part: .engineSetup),
        Shot(screen: "presence-setup-connect-loosened", state: "presence-setup-connect-loosened", part: .engineSetup),
        Shot(screen: "presence-result-failure-loosened", state: "presence-fix-with-loosened", part: .engineWindow("result")),
    ]

    static let appearances: [(name: String, appearance: NSAppearance.Name)] = [
        ("light", .aqua),
        ("dark", .darkAqua),
    ]

    /// The appearances a part is drawn in: every surface follows the settings file's
    /// `appearance`, so each is drawn in both, and the drag-in panel, which keeps the light look
    /// setup's permissions draw it in, in light alone.
    static func appearances(of part: Shot.Part) -> [(name: String, appearance: NSAppearance.Name)] {
        if case .diskAccessHelper = part {
            return appearances.filter { $0.appearance == .aqua }
        }
        return appearances
    }

    /// The app's icon in light, the appearance the panel is drawn in: `AppIcon.svg`, the light
    /// icon on the macOS icon grid, a vector the panel draws at the size it asks for, and 32
    /// points across, the size `NSWorkspace` gives a file's icon.
    static func appIcon() throws -> NSImage {
        let file = repository.appendingPathComponent("apps/macos/Overcoil/AppIcon.svg")
        let icon = try XCTUnwrap(NSImage(contentsOf: file), "AppIcon.svg draws")
        icon.size = NSSize(width: 32, height: 32)
        return icon
    }

    /// A file the app crate's tests recorded into the samples' directory.
    static func recorded(_ name: String) throws -> String {
        let file = states.appendingPathComponent(name)
        guard FileManager.default.fileExists(atPath: file.path) else {
            throw NSError(domain: "snapshots", code: 1, userInfo: [
                NSLocalizedDescriptionKey: "\(file.path) is missing: `make snapshots` records it first",
            ])
        }
        return try String(contentsOf: file, encoding: .utf8)
    }

    static func state(named name: String) throws -> OvercoilCore.State {
        try stateFromJson(json: recorded("\(name).json"))
    }

    /// The instant a sample's core read its clock at, which the app crate's tests write beside
    /// it: the shell's clock is pinned there while it is drawn, so its timers, axis and days
    /// read as the core read them.
    static func recordedNow(_ name: String) throws -> Date {
        let text = try recorded("\(name).now.txt").trimmingCharacters(in: .whitespacesAndNewlines)
        return try XCTUnwrap(Formatting.date(from: text), "\(name).now.txt holds an instant")
    }

    /// The canvas width of the window a surface's key names.
    static func width(of key: String) -> CGFloat {
        switch key {
        case "commands": return CommandsWindowScreen.width
        case "connections": return ConnectionsWindowScreen.width
        case "move-question": return EngineMetrics.questionWidth
        default: return EngineMetrics.windowWidth
        }
    }

    /// The screen a shot's menu bounds itself by, the canvas's laptop unless the shot names one,
    /// never the Mac's own.
    static func screen(_ shot: Shot) -> CGRect {
        CGRect(x: 0, y: 0, width: 1512, height: shot.screenHeight ?? laptopScreen)
    }

    /// A surface hosted as the shell shows it, once it is checked to be exactly its canvas
    /// `width` wide, whatever it holds: as tall as its content, no taller than 800, or the menu's
    /// screen, unless the shot draws it whole, and no taller than the shot's screen allows, as the
    /// window follower places a window (`EngineWindowPlacement`).
    @MainActor
    static func surface<Content: View>(_ content: Content, width: CGFloat, shot: Shot, appearance: NSAppearance.Name) -> NSView {
        let tallest: CGFloat? = shot.whole ? nil : EngineMetrics.windowMaxHeight
        let view = OffscreenRenderer.host(content.environment(\.engineTallest, tallest), size: nil, appearance: appearance)
        XCTAssertEqual(view.fittingSize.width, width, "\(shot.screen) is its canvas width, never wider")
        if !shot.whole {
            var bound = EngineMetrics.windowMaxHeight
            if case .engineMenu = shot.part {
                bound = EngineWindowPlacement.menuTallest(screens: [Self.screen(shot)]) ?? bound
            }
            XCTAssertLessThanOrEqual(view.frame.height, bound + 2, "\(shot.screen) stops at its bound")
        }
        if let height = shot.screenHeight {
            let screen = CGRect(x: 0, y: 0, width: 1512, height: height)
            let frame = EngineWindowPlacement.frame(content: view.frame.size, current: nil, visible: screen)
            if frame.height < view.frame.height {
                view.frame.size.height = frame.height
                OffscreenRenderer.settle(view)
            }
        }
        return view
    }

    /// `content`, `size` large, over the glass stage's backdrop with the margin round it, the
    /// menu's glass drawn with the canvas's recipe and its shadow under `corner`.
    @MainActor
    static func staged<Content: View>(_ content: Content, size: CGSize, appearance: NSAppearance.Name,
                                      corner: CGFloat?) throws -> NSView {
        let palette = EnginePalette.of(appearance == .darkAqua ? .dark : .light)
        let shadow = try XCTUnwrap(NSColor(palette.menuShadow).usingColorSpace(.sRGB)?.cgColor, "the menu's shadow resolves")
        let backdrop = try XCTUnwrap(StageBackdrop.around(size, corner: corner, shadow: shadow), "the stage's backdrop draws")
        return OffscreenRenderer.host(GlassStage(backdrop: backdrop) { content }, size: nil, appearance: appearance)
    }

    struct Entry: Encodable {
        let file: String
        let screen: String
        let state: String
        let appearance: String
        let size: String
        let width: Int
        let height: Int
        let pixelWidth: Int
        let pixelHeight: Int
    }

    struct Index: Encodable {
        let note: String
        let images: [Entry]
    }

    @MainActor
    func testEveryScreenIsDrawnOffscreenWithNoWindow() throws {
        XCTAssertEqual(OffscreenRenderer.windowCount(), 0, "the test process starts with no window")
        XCTAssertEqual(NSApp?.windows.count ?? 0, 0)
        XCTAssertTrue(EngineFont.register(directory: Self.fonts), "the surfaces draw in the bundle's Inter faces")

        defer { ShellClock.pinned = nil }
        // The samples' times are written for Belgrade, where the design's clock reads: an image
        // shows the same day and hour on any Mac.
        let zone = NSTimeZone.default
        NSTimeZone.default = try XCTUnwrap(TimeZone(identifier: "Europe/Belgrade"))
        defer { NSTimeZone.default = zone }
        // And in the design's words: US English on a 24-hour clock with no leading zero, "Sep 12"
        // and "14:10", which US English with the Japanese region's clock writes.
        let locale = Formatting.locale
        Formatting.locale = Locale(identifier: "en_US@rg=jpzzzz")
        defer { Formatting.locale = locale }

        let manager = FileManager.default
        try? manager.removeItem(at: Self.output)
        try manager.createDirectory(at: Self.output, withIntermediateDirectories: true)

        var entries: [Entry] = []
        // `OC_SNAPSHOT_ONLY`, a comma-separated list of screen names, draws only the shots whose
        // screen starts with one of them, for a quicker look at a few screens.
        let only = ProcessInfo.processInfo.environment["OC_SNAPSHOT_ONLY"].map {
            $0.split(separator: ",").map(String.init)
        }
        let shots = Self.shots.filter { shot in
            only.map { names in names.contains { shot.screen.hasPrefix($0) } } ?? true
        }
        for shot in shots {
            let state = try Self.state(named: shot.state)
            ShellClock.pinned = try Self.recordedNow(shot.state)
            for (appearanceName, appearance) in Self.appearances(of: shot.part) {
                let store = ShellStore(snapshot: state)
                let renders: [(String, NSView)]
                switch shot.part {
                case .diskAccessHelper:
                    let helper = try XCTUnwrap(state.diskAccessHelper, "\(shot.state) has the panel up")
                    let content = DiskAccessHelperContent(
                        helper: helper,
                        icon: try Self.appIcon(),
                        item: URL(fileURLWithPath: "/Applications/Overcoil.app"),
                        store: store
                    )
                    renders = [("panel", OffscreenRenderer.host(content, size: nil, appearance: appearance))]
                case .engineMenu:
                    let menu = try XCTUnwrap(state.menu, "\(shot.state) has the menu")
                    let content = EngineMenuScreen(menu: menu, store: store, screens: shot.whole ? [] : [Self.screen(shot)])
                    let view = Self.surface(content, width: EngineMetrics.menuWidth, shot: shot, appearance: appearance)
                    let size = view.frame.size
                    let bounded = content.frame(width: size.width, height: size.height, alignment: .top)
                    renders = [("panel", try Self.staged(bounded, size: size, appearance: appearance, corner: EngineMetrics.menuRadius))]
                case .engineIcon:
                    let icon = try XCTUnwrap(state.menu?.icon, "\(shot.state) has the menu's icon")
                    let menu = try XCTUnwrap(state.menu, "\(shot.state) has the menu")
                    // The tile at the top left, over the menu it opens, which holds the rest.
                    let content = VStack(alignment: .leading, spacing: 0) {
                        EngineIconTile(icon: icon)
                        EngineMenuScreen(menu: menu, store: store, screens: [Self.screen(shot)])
                    }
                    let size = OffscreenRenderer.host(content, size: nil, appearance: appearance).fittingSize
                    renders = [("tile", try Self.staged(content.frame(width: size.width, height: size.height, alignment: .top),
                                                        size: size, appearance: appearance, corner: nil))]
                case .engineDecisions:
                    let window = try XCTUnwrap(state.decisionWindow, "\(shot.state) has the decision window open")
                    let content = EngineFramed { DecisionWindowScreen(window: window, store: store) }
                    renders = [("window", Self.surface(content, width: DecisionWindowScreen.width(window), shot: shot, appearance: appearance))]
                case .engineDecisionsWhole:
                    let window = try XCTUnwrap(state.decisionWindow, "\(shot.state) has the decision window open")
                    let content = EngineFramed { DecisionWindowScreen(window: window, store: store) }
                    var whole = shot
                    whole.whole = true
                    renders = [("window", Self.surface(content, width: DecisionWindowScreen.width(window), shot: whole, appearance: appearance))]
                case .engineQuestion:
                    let question = try XCTUnwrap(state.stopQuestion, "\(shot.state) asks the stop question")
                    let content = EngineFramed { StopQuestionScreen(question: question, store: store) }
                    renders = [("window", Self.surface(content, width: EngineMetrics.questionWidth, shot: shot, appearance: appearance))]
                case let .engineWindow(key):
                    let surface = try XCTUnwrap(EngineSurface.all.first { $0.key == key }, "a surface keyed \(key)")
                    let window = try XCTUnwrap(surface.content(state, store), "\(shot.state) has the \(key) window open")
                    // The window's root draws its tooltip as the app's does, which only a tooltip
                    // the core pins, as Copy path's "Copied", or the shot's own shows with no pointer.
                    let content = EngineFramed {
                        window.engineTooltipHost().environment(\.engineTooltipRestsOn, shot.restsOn)
                    }
                    renders = [("window", Self.surface(content, width: Self.width(of: key), shot: shot, appearance: appearance))]
                case .engineSetup:
                    let window = try XCTUnwrap(state.setup, "\(shot.state) has setup open")
                    let content = EngineFramed { SetupWindowScreen(window: window, store: store) }
                    renders = [("window", Self.surface(content, width: EngineMetrics.setupWidth, shot: shot, appearance: appearance))]
                case .fixWith:
                    let fix = try XCTUnwrap(state.resultWindow?.fixWith, "\(shot.state) offers Fix with")
                    let palette = EnginePalette.of(appearance == .darkAqua ? .dark : .light)
                    let button = FixWithSplitButton(fix: fix, store: store)
                        .padding(.horizontal, 28)
                        .padding(.vertical, 16)
                        .background(palette.quiet)
                    let menu = EngineMenuFrame { FixWithMenu(fix: fix, palette: palette) { _ in } }
                    renders = [
                        ("button", OffscreenRenderer.host(button, size: nil, appearance: appearance)),
                        ("menu", OffscreenRenderer.host(menu, size: nil, appearance: appearance)),
                    ]
                }
                for (label, view) in renders {
                    let (data, bitmap) = try OffscreenRenderer.png(view)
                    let file = "\(shot.screen)-\(appearanceName)-\(label).png"
                    try data.write(to: Self.output.appendingPathComponent(file))
                    XCTAssertGreaterThan(OffscreenRenderer.distinctColors(bitmap), 16, "\(file) shows content, not a blank frame")
                    XCTAssertEqual(OffscreenRenderer.windowCount(), 0, "drawing \(file) opened no window")
                    entries.append(Entry(
                        file: file,
                        screen: shot.screen,
                        state: shot.state,
                        appearance: appearanceName,
                        size: label,
                        width: Int(view.bounds.width),
                        height: Int(view.bounds.height),
                        pixelWidth: bitmap.pixelsWide,
                        pixelHeight: bitmap.pixelsHigh
                    ))
                }
            }
        }

        let encoder = JSONEncoder()
        encoder.outputFormatting = [.prettyPrinted, .sortedKeys]
        try encoder.encode(Index(
            note: "Each window is drawn at its own width and as tall as its content, in the canvas's frame; the menu over the glass stage's backdrop with a 48 point margin.",
            images: entries
        )).write(to: Self.output.appendingPathComponent("index.json"))

        XCTAssertEqual(entries.count, shots.reduce(0) { count, shot in
            let appearances = Self.appearances(of: shot.part).count
            if case .fixWith = shot.part { return count + 2 * appearances }
            return count + appearances
        })
        XCTAssertEqual(OffscreenRenderer.windowCount(), 0, "the run ends with no window")
        XCTAssertEqual(NSApp?.windows.count ?? 0, 0)
    }

    /// A recorded snapshot draws as it was recorded: the store sends nothing to a core, so an
    /// action a view sends while it is drawn changes nothing.
    @MainActor
    func testARecordedSnapshotIgnoresActions() async throws {
        let state = try Self.state(named: "engine-menu")
        let store = ShellStore(snapshot: state)
        await store.perform(.refresh)
        await store.perform(.openDecisions(page: nil))
        XCTAssertEqual(store.state, state)
        XCTAssertNil(store.lastError)
    }
}
