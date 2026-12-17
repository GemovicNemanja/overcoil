// The way back from integrity lockdown without a window on screen, as the decision window's
// recovery and re-approval pages draw it: the recovery page's choices by its footer's presence
// state, the actions selecting and Recover send, what a screen reader hears, every stage drawn
// offscreen, and with no runtime the link and every recovery action refused by the core with no
// recovery open and no presence dialog. The sheet for approving unchanged commands again the same
// way: its checkboxes by stage, every stage drawn offscreen, and with no runtime its actions
// refused by the core with nothing open and no presence dialog.

import AppKit
import Foundation
import OvercoilCore
@testable import OvercoilShell
import SwiftUI
import XCTest

final class LockdownTests: ShellTestCase {
    static let ready = PresenceArea(status: .ready, waitingTitle: "Waiting for Touch ID", waitingDetail: "Use Touch ID or your password in the macOS dialog.")

    func area(_ status: PresenceStatus) -> PresenceArea {
        PresenceArea(status: status, waitingTitle: Self.ready.waitingTitle, waitingDetail: Self.ready.waitingDetail)
    }

    func choice(_ resolution: RecoveryResolution, selected: Bool = false) -> RecoveryChoice {
        RecoveryChoice(
            resolution: resolution,
            label: resolution == "retrust" ? "Keep these records and review everything again" : "Start over",
            detail: resolution == "retrust" ? "Best if unsure. Every approval is withdrawn." : "Every approval is withdrawn.",
            selected: selected
        )
    }

    func recovery(
        stage: RecoveryStage = .choosing,
        status: PresenceStatus = .ready,
        selected: RecoveryResolution? = nil,
        canRecover: Bool? = nil
    ) -> RecoveryView {
        RecoveryView(
            title: "Overcoil\u{2019}s records don\u{2019}t check out",
            intro: "The check failed, so Overcoil stopped.",
            stoppedTitle: "No new runs can start",
            stoppedLine: "A restore, manual file changes, or something editing Overcoil\u{2019}s files can cause this.",
            causeLabel: "What Overcoil found",
            cause: "The records don\u{2019}t match the check in your keychain",
            found: [.words(text: "The records don\u{2019}t match the check in your keychain.", tone: nil)],
            storeLabel: "What it holds now",
            storeSummary: "folders, clients, commands, schedules",
            store: [
                RecoveryGroup(
                    label: "Folders",
                    entries: [RecoveryEntry(name: "work", detail: "/Users/person/work")],
                    empty: "None"
                ),
                RecoveryGroup(label: "Connected agents and apps", entries: [], empty: "None"),
            ],
            choicesLabel: "How do you want to go on?",
            choices: [choice("retrust", selected: selected == "retrust"), choice("reset", selected: selected == "reset")],
            choicesNote: selected == nil ? "Neither option is selected." : nil,
            footnote: "Select an option to recover with Touch ID or your password.",
            recoverLabel: "Recover",
            canRecover: canRecover ?? (selected != nil),
            cancelLabel: "Not now",
            stage: stage,
            presenceArea: area(status)
        )
    }

    @MainActor
    func store() throws -> (ShellStore, RecordingEffects) {
        let support = FileManager.default.temporaryDirectory
            .appendingPathComponent("overcoil-shell-\(getpid())-\(UUID().uuidString)")
        let effects = RecordingEffects()
        let application = try Application.open(support: support.path, uid: getuid())
        return (ShellStore(application: application, effects: effects), effects)
    }

    // MARK: The recovery sheet

    func testTheChoicesFollowThePresenceState() {
        XCTAssertTrue(RecoverySheet.canChoose(recovery()))
        XCTAssertTrue(RecoverySheet.canChoose(recovery(status: .failed(message: "Not confirmed."))))
        XCTAssertTrue(RecoverySheet.canChoose(recovery(status: .refused(message: "Refused."))))
        XCTAssertFalse(RecoverySheet.canChoose(recovery(stage: .authenticating, status: .waiting, selected: "reset", canRecover: false)))
        XCTAssertFalse(RecoverySheet.canChoose(recovery(stage: .sending, status: .sending, selected: "reset", canRecover: false)))
    }

    func testSelectingSendsTheCoresSelectionAndRecoverNamesTheSelectedResolution() {
        XCTAssertEqual(RecoverySheet.select(choice("retrust")), .selectRecovery(resolution: "retrust"))
        XCTAssertEqual(RecoverySheet.select(choice("reset")), .selectRecovery(resolution: "reset"))
        // Nothing selected: Recover sends nothing.
        XCTAssertNil(RecoverySheet.recover(recovery()))
        XCTAssertEqual(RecoverySheet.recover(recovery(selected: "reset")), .chooseRecovery(resolution: "reset"))
        XCTAssertEqual(RecoverySheet.recover(recovery(selected: "retrust")), .chooseRecovery(resolution: "retrust"))
        // While the dialog is up the core says Recover can't be pressed, and the sheet sends
        // nothing whatever is selected.
        XCTAssertNil(RecoverySheet.recover(recovery(stage: .authenticating, status: .waiting, selected: "reset", canRecover: false)))
    }

    func testTheSheetAnnouncesTheCauseEachChoiceAndWhatTheStoreHolds() {
        let view = recovery()
        XCTAssertEqual(
            RecoverySheet.announcement(view),
            "Overcoil\u{2019}s records don\u{2019}t check out. The records don\u{2019}t match the check in your keychain"
        )
        XCTAssertEqual(
            RecoverySheet.announcement(view.choices[0]),
            "Keep these records and review everything again. Best if unsure. Every approval is withdrawn."
        )
        XCTAssertEqual(RecoverySheet.announcement(view.choices[1]), "Start over. Every approval is withdrawn.")
        XCTAssertEqual(RecoverySheet.announcement(view.store[0]), "Folders. work, /Users/person/work")
        XCTAssertEqual(RecoverySheet.announcement(view.store[1]), "Connected agents and apps, None")
    }

    func testTheNoticeIsNotSaidTwiceBesideARefusal() {
        XCTAssertTrue(drawsNotice(beside: area(.ready)))
        XCTAssertTrue(drawsNotice(beside: area(.failed(message: "Not confirmed."))))
        XCTAssertFalse(drawsNotice(beside: area(.refused(message: "Refused."))))
    }

    @MainActor
    func testTheSheetDrawsEveryStageOffscreen() throws {
        let (store, effects) = try store()
        let stages: [(RecoveryStage, PresenceStatus, RecoveryResolution?)] = [
            (.choosing, .ready, nil),
            (.choosing, .ready, "retrust"),
            (.authenticating, .waiting, "reset"),
            (.sending, .sending, "reset"),
            (.failed(cause: .presenceFailed, message: "Not confirmed."), .failed(message: "Not confirmed."), "reset"),
            (.failed(cause: .refused, message: "Refused."), .refused(message: "Refused."), "reset"),
        ]
        for (stage, status, selected) in stages {
            for storeShown in [false, true] {
                let sheet = RecoverySheet(recovery: recovery(stage: stage, status: status, selected: selected), store: store, storeShown: storeShown)
                let renderer = ImageRenderer(content: sheet)
                renderer.scale = 1
                let image = try XCTUnwrap(renderer.cgImage, "\(stage)")
                XCTAssertEqual(CGFloat(image.width), EngineMetrics.windowWidth, "\(stage)")
            }
            let panels = ImageRenderer(content: VStack {
                RecoverySheet(recovery: recovery(stage: stage, status: status, selected: selected), store: store).causePanel
                RecoverySheet(recovery: recovery(stage: stage, status: status, selected: selected), store: store).storeGroups
                RecoverySheet(recovery: recovery(stage: stage, status: status, selected: selected), store: store).choicesPanel
            }.frame(width: 572))
            panels.scale = 1
            XCTAssertNotNil(panels.cgImage, "\(stage)")
        }
        XCTAssertTrue(effects.performed.isEmpty)
    }

    @MainActor
    func testWithoutARuntimeTheLinkAndEveryRecoveryActionAreTheCoresRefusal() async throws {
        let (store, effects) = try store()

        // The link names the recovery; with no runtime there is no lockdown to recover from, so
        // the core refuses and no recovery opens.
        await store.perform(.openItem(url: "overcoil://item/lockdown"))
        XCTAssertNotNil(store.state.notice)
        XCTAssertNil(store.state.decisionWindow?.page)

        // With no recovery open, selecting, recovering and cancelling are refused, and no
        // presence dialog is asked for.
        let actions: [Action] = [
            .selectRecovery(resolution: "retrust"),
            .chooseRecovery(resolution: "reset"),
            .cancelRecovery,
        ]
        for action in actions {
            await store.perform(action)
            XCTAssertEqual(store.state.notice?.code, "action", "\(action)")
        }
        XCTAssertNil(store.state.decisionWindow?.page)
        XCTAssertTrue(effects.performed.isEmpty)
    }

    // MARK: Approving unchanged commands again

    func reapproval(stage: ApprovalStage = .deciding, status: PresenceStatus = .ready) -> ReapprovalView {
        ReapprovalView(
            title: "Approve unchanged commands again",
            subtitle: "Choose what to restore after keeping your records.",
            intro: "Overcoil checked these prior approvals and found the command files unchanged.",
            commands: [
                ReapprovalRow(
                    commandId: "5b0f3c7e-2d4a-4e6b-8f1c-9a7d3e5b1c20",
                    title: "\u{2611} Log report",
                    detail: "personal \u{b7} log-report.md \u{b7} runs on its own with saved inputs",
                    checked: true,
                    announcement: "Log report, Runs on its own"
                ),
            ],
            approvalsLabel: "Review the exact approvals",
            approvals: [AboutRowView(label: "Log report", value: [.words(text: "folder = reports", tone: nil)])],
            note: "Approving doesn't test, sandbox or verify the code.",
            presenceReason: "One Touch ID covers the commands selected.",
            presenceFootnote: "macOS asks for Touch ID or your password. Cancelling makes no decision.",
            cancelLabel: "Cancel",
            approveLabel: "Approve 1 command",
            canApprove: stage == .deciding,
            reviewLabel: "Review one by one instead",
            stage: stage,
            presenceArea: area(status)
        )
    }

    func testTheReapprovalCheckboxesHoldStillWhileTheDecisionWaits() {
        XCTAssertTrue(ReapprovalSheet.canToggle(.deciding))
        XCTAssertTrue(ReapprovalSheet.canToggle(.failed(cause: .presenceFailed, message: "Not confirmed.")))
        XCTAssertFalse(ReapprovalSheet.canToggle(.authenticating))
        XCTAssertFalse(ReapprovalSheet.canToggle(.sending))
    }

    @MainActor
    func testTheReapprovalDrawsEveryStageOffscreen() throws {
        let (store, effects) = try store()
        let stages: [(ApprovalStage, PresenceStatus)] = [
            (.deciding, .ready),
            (.authenticating, .waiting),
            (.sending, .sending),
            (.failed(cause: .refused, message: "Log report changed."), .refused(message: "Log report changed.")),
        ]
        for (stage, status) in stages {
            let sheet = ReapprovalSheet(reapproval: reapproval(stage: stage, status: status), store: store)
            let renderer = ImageRenderer(content: sheet)
            renderer.scale = 1
            let image = try XCTUnwrap(renderer.cgImage, "\(stage)")
            XCTAssertEqual(CGFloat(image.width), EngineMetrics.windowWidth, "\(stage)")
            let panels = ImageRenderer(content: sheet.content.frame(width: EngineMetrics.windowWidth))
            panels.scale = 1
            XCTAssertNotNil(panels.cgImage, "\(stage)")
        }
        XCTAssertTrue(effects.performed.isEmpty)
    }

    @MainActor
    func testWithoutARuntimeEveryReapprovalActionIsTheCoresRefusal() async throws {
        let (store, effects) = try store()
        // No command carries a prior approval, so there is nothing to open, and with no page
        // open every other action is refused, with no presence dialog asked for.
        let actions: [Action] = [
            .openReapproval,
            .toggleReapprovalCommand(commandId: "5b0f3c7e-2d4a-4e6b-8f1c-9a7d3e5b1c20"),
            .confirmReapproval,
            .cancelReapproval,
        ]
        for action in actions {
            await store.perform(action)
            XCTAssertEqual(store.state.notice?.code, "action", "\(action)")
            XCTAssertNil(store.state.decisionWindow?.page, "\(action)")
        }
        XCTAssertTrue(effects.performed.isEmpty)
    }
}
