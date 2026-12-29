// The engine app's result, Secrets, Schedules, Commands and Connections windows, with the
// Schedules window's edit panel for every kind: each window's content drawn
// offscreen from a view model, a Connections row's pill in its tone's colors and its grant lines
// across the row's whole width, a switch off for a press while the core gives no toggle, the
// outcome chip's mark by tone, Fix with's slot holding the core's label, the add row telling the
// core only whether its value is empty, a secret field handed to the store only by its own Save,
// and without a runtime every window closed and its open action
// refused by the core with nothing drawn on screen.

import AppKit
import OvercoilCore
@testable import OvercoilShell
import SwiftUI
import XCTest

@MainActor
final class EngineWindowsTests: ShellTestCase {
    func button(_ label: String, touchID: Bool = false) -> WindowButtonView {
        WindowButtonView(
            label: label,
            action: .refresh,
            touchId: touchID,
            touchIdLabel: touchID ? "Asks for Touch ID" : nil,
            off: false
        )
    }

    func store() throws -> ShellStore {
        let support = FileManager.default.temporaryDirectory
            .appendingPathComponent("overcoil-engine-windows-\(getpid())-\(UUID().uuidString)")
        let application = try Application.open(support: support.path, uid: getuid())
        return ShellStore(application: application, effects: RecordingEffects())
    }

    func drawn<V: View>(_ view: V) -> NSSize {
        let host = NSHostingView(rootView: view)
        host.frame = NSRect(origin: .zero, size: host.fittingSize)
        host.layoutSubtreeIfNeeded()
        return host.fittingSize
    }

    func testEachWindowIsDrawnAtItsCanvasWidthWithNoWindowOpened() throws {
        let store = try store()
        let secrets = SecretsWindowView(
            title: "Secrets", subtitle: "Kept.", rows: [
                SecretRowView(name: "slack_token", line: [.words(text: "Used by a command", tone: nil)],
                              replace: iconButton(.replace, "Replace value"), delete: iconButton(.delete, "Delete")),
            ],
            empty: nil, note: "A note.", replacing: nil, deleting: nil,
            addRow: SecretAddView(name: "slack_token", namePlaceholder: "secret_name", nameLabel: "Secret name",
                                  fieldLabel: "Secret value", hint: "Save replaces its value.", hintTone: .caution,
                                  save: button("Save"), nameOff: false),
            stage: .deciding, refusal: nil, done: button("Done")
        )
        XCTAssertEqual(drawn(SecretsWindowScreen(window: secrets, store: store)).width, EngineMetrics.windowWidth)
        let connections = ConnectionsWindowView(
            title: "Connections", subtitle: "Tools.", rows: [
                ConnectionRowView(key: "client:prn", principalId: "prn", name: "Codex", pill: "Connected", pillTone: .success,
                                  line: "Runs commands", detail: nil,
                                  grants: [GrantLineView(label: "Sees scheduled runs", button: button("Withdraw"))],
                                  button: nil, disconnect: iconButton(.disconnect, "Disconnect")),
                ConnectionRowView(key: "tool:raycast", principalId: nil, name: "Raycast", pill: "Not connected", pillTone: .neutral,
                                  line: "Puts commands with a Raycast button in Raycast", detail: nil,
                                  grants: [], button: button("Connect", touchID: true)),
            ],
            note: "A note.", refusal: nil, done: button("Done")
        )
        XCTAssertEqual(drawn(ConnectionsWindowScreen(window: connections, store: store)).width, ConnectionsWindowScreen.width)
        let switchOn = ButtonSwitchView(on: true, touchId: false, touchIdLabel: nil, toggle: .refresh, help: nil)
        let commands = CommandsWindowView(
            title: "Commands", subtitle: "Every command.", commandColumn: "Command", raycastColumn: "Raycast",
            deckColumn: "Deck", folders: [
                FolderGroupView(
                    name: "Work", path: "~/Code/work-commands", fullPath: "/Users/example/Code/work-commands",
                    count: "\u{b7} 1 command", showInFinder: button("Show in Finder"),
                    remove: button("Remove", touchID: false),
                    removing: WindowQuestionView(title: "Remove the folder Work?", message: "Overcoil stops reading it.",
                                                 confirm: button("Remove", touchID: false), cancel: button("Cancel", touchID: false)),
                    rows: [
                        CommandRowView(commandId: "c", title: "A command", line: "Runs automatically", attention: false,
                                       dimmed: false, raycast: switchOn, deck: switchOn, review: nil,
                                       run: iconButton(.run, "Run now"), lifecycle: iconButton(.disable, "Disable"),
                                       archive: iconButton(.archive, "Archive")),
                        CommandRowView(commandId: "w", title: "A waiting command", line: "Waiting for your approval",
                                       attention: true, dimmed: false, raycast: switchOn, deck: switchOn,
                                       review: button("Review"), run: nil, lifecycle: nil,
                                       archive: iconButton(.archive, "Archive")),
                    ]
                ),
                FolderGroupView(name: "Empty", path: nil, fullPath: nil, count: "\u{b7} No commands", showInFinder: nil,
                                remove: nil, removing: nil, rows: []),
            ],
            archivedLabel: nil, archived: [], note: "A note.", addFolder: button("Add folder", touchID: false),
            stage: .deciding, refusal: nil, done: button("Done")
        )
        XCTAssertEqual(drawn(CommandsWindowScreen(window: commands, store: store)).width, CommandsWindowScreen.width)
        let schedules = SchedulesWindowView(
            title: "Schedules", subtitle: "Every schedule.", note: "A note.", noteGlyph: .clock, rows: [
                ScheduleRowView(scheduleId: "s1", title: "Fetch Slack feedback",
                                line: [.words(text: "Weekdays at 9:00 \u{b7} ", tone: nil),
                                       .words(text: "Paused", tone: .attention)],
                                button: iconButton(.resume, "Resume"), edit: iconButton(.edit, "Edit timing")),
                ScheduleRowView(scheduleId: "s2", title: "Morning cleanup",
                                line: [.words(text: "Waiting for your approval", tone: .attention)], button: nil,
                                review: button("Review")),
            ],
            empty: nil, pauseAll: button("Resume all", touchID: false), pauseAllGlyph: .resume, stage: .deciding,
            refusal: nil, done: button("Done")
        )
        XCTAssertEqual(drawn(SchedulesWindowScreen(window: schedules, store: store)).width, EngineMetrics.windowWidth)
        XCTAssertEqual(OffscreenRendererCount.windows(), 0)
    }

    /// The edit panel's view model for `kind`, as the core gives it, its first `chosen` days chosen.
    func editor(_ kind: ScheduleEditKind, refusal: String? = nil, chosen: Int = 5) -> ScheduleEditView {
        let option = { (label: String, selected: Bool) in
            ScheduleEditOptionView(label: label, selected: selected, action: .refresh)
        }
        let letters = ["M", "T", "W", "T", "F", "S", "S"]
        return ScheduleEditView(
            repeatLabel: "Repeat", kind: kind, kindValue: "Weekly",
            kinds: [option("Weekly", kind == .weekly), option("Daily", kind == .daily),
                    option("Interval", kind == .interval), option("Once", kind == .once)],
            days: kind == .weekly ? letters.enumerated().map { index, letter in
                ScheduleDayView(letter: letter, name: "Day \(index)", selected: index < chosen, action: .refresh)
            } : [],
            atLabel: "at", times: kind == .interval ? [] : (kind == .daily ? ["07:00", "19:30"] : ["09:00"]),
            timeLabel: "Time", everyLabel: "every", every: "6", everyFieldLabel: "How many",
            unitValue: "hours", units: [option("minutes", false), option("hours", true)],
            date: "2026-10-01", dateLabel: "YYYY-MM-DD",
            hint: "Saving writes it into the command file and approves it.",
            refusal: refusal, review: refusal == nil ? nil : button("Review"),
            cancel: button("Cancel"), save: button("Save", touchID: true)
        )
    }

    func schedulesWindow(editing kind: ScheduleEditKind?, refusal: String? = nil, chosen: Int = 5) -> SchedulesWindowView {
        SchedulesWindowView(
            title: "Schedules", subtitle: "Every schedule.", note: "A note.", noteGlyph: .clock, rows: [
                ScheduleRowView(scheduleId: "s1", title: "Fetch Slack feedback",
                                line: [.words(text: "Weekdays at 9:00", tone: nil)],
                                button: kind == nil ? iconButton(.pause, "Pause") : nil,
                                edit: kind == nil ? iconButton(.edit, "Edit timing") : nil,
                                editor: kind.map { editor($0, refusal: refusal, chosen: chosen) }),
                ScheduleRowView(scheduleId: "s2", title: "Clear developer caches",
                                line: [.words(text: "Every 6 hours", tone: nil)],
                                button: iconButton(.pause, "Pause"), edit: iconButton(.edit, "Edit timing")),
            ],
            empty: nil, pauseAll: button("Pause all"), pauseAllGlyph: .pause, stage: .deciding,
            refusal: nil, done: button("Done")
        )
    }

    /// The panel under a row, for every kind and with a refusal and Review, keeps the window at
    /// its canvas width and adds its height under the row, with no window opened.
    func testTheEditPanelKeepsTheWindowAtItsWidthForEveryKind() throws {
        let store = try store()
        let closed = drawn(SchedulesWindowScreen(window: schedulesWindow(editing: nil), store: store))
        XCTAssertEqual(closed.width, EngineMetrics.windowWidth)
        for kind in [ScheduleEditKind.weekly, .daily, .interval, .once] {
            let open = drawn(SchedulesWindowScreen(window: schedulesWindow(editing: kind), store: store))
            XCTAssertEqual(open.width, EngineMetrics.windowWidth, "\(kind)")
            XCTAssertGreaterThan(open.height, closed.height, "\(kind)")
            let refused = drawn(SchedulesWindowScreen(
                window: schedulesWindow(editing: kind, refusal: "This command changed since you approved it."),
                store: store))
            XCTAssertEqual(refused.width, EngineMetrics.windowWidth, "\(kind)")
            XCTAssertGreaterThan(refused.height, open.height, "the refusal's line, \(kind)")
        }
        XCTAssertEqual(OffscreenRendererCount.windows(), 0)
    }

    /// The canvas's measures: 28 point day chips, a 64 wide time field and 32 high fields, and the
    /// panel 20 across and 12 down with its lines 12 apart: the weekly panel's two lines of 32 and
    /// 28 make it 96 high.
    func testTheEditPanelTakesTheCanvasMeasures() {
        XCTAssertEqual(ScheduleEditPanel.chip, 28)
        XCTAssertEqual(ScheduleEditPanel.timeWidth, 64)
        XCTAssertEqual(ScheduleEditPanel.fieldHeight, 32)
        for palette in [EnginePalette.light, .dark] {
            let panel = drawn(ScheduleEditPanel(view: editor(.weekly), palette: palette, send: { _ in })
                .frame(width: 510))
            XCTAssertEqual(panel.height, 12 + 32 + 12 + 28 + 12, accuracy: 1)
        }
    }

    func testTheSchedulesFootersGlyphIsTheCores() {
        XCTAssertEqual(SchedulesWindowScreen.glyph(.pause), .pause)
        XCTAssertEqual(SchedulesWindowScreen.glyph(.resume), .play)
        XCTAssertEqual(SchedulesWindowScreen.glyph(.touchId), .touchID)
    }

    func testTheSchedulesNoticesGlyphIsTheCores() {
        XCTAssertEqual(SchedulesWindowScreen.noteGlyph(.clock), .recent)
        XCTAssertEqual(SchedulesWindowScreen.noteGlyph(.touchId), .touchID)
    }

    func testOnlySettingsAnswersAShortcutInTheMenu() {
        XCTAssertEqual(EngineMenuScreen.keyEquivalent("settings"), ",")
        for key in ["commands", "secrets", "connections", "schedules", "quit"] {
            XCTAssertNil(EngineMenuScreen.keyEquivalent(key), key)
        }
        XCTAssertEqual(EngineMenuFootRow.shortcutColumn, 24)
    }

    /// The settings file's problems wait in Needs you on the warning tile with the settings glyph,
    /// as the updater's failure does, and the foot rows keep no row of their own for them.
    func testTheSettingsProblemsWaitInNeedsYouOnTheWarningTile() throws {
        for palette in [EnginePalette.light, .dark] {
            let look = EngineWaitingTile(icon: .settings, palette: palette).look
            XCTAssertEqual(look.0, .settings)
            XCTAssertEqual(look.1, palette.warnBg)
            XCTAssertEqual(look.2, palette.warn)
        }
        let item = MenuItemRowView(label: "Quit Overcoil", detail: nil, action: .refresh)
        let row = WaitingPageView(
            page: .settingsProblems, icon: .settings, title: "2 settings lines aren\u{2019}t applied",
            words: "Only the app can allow runs without asking",
            open: .openDecisions(page: .settingsProblems)
        )
        let menu = MenuView(
            icon: MenuIconView(running: false, needsYou: true, label: "Overcoil"),
            title: "Overcoil", wordmark: WordmarkView(strong: "Over", rest: "coil"),
            chip: nil, strayCopy: nil,
            needsYouLabel: "Needs you \u{b7} 1", needsYou: [row], runningLabel: nil, running: [], recentLabel: nil,
            recent: [],
            commands: item, secrets: item, connections: item, schedules: item,
            appearance: AppearanceSwitchView(label: "Appearance", options: []),
            openSettings: item, quit: item
        )
        let rows = EngineMenuScreen(menu: menu, store: try store()).rows
        XCTAssertEqual(rows.map(\.key),
                       [EngineMenuScreen.needsKey(row), "commands", "secrets", "connections", "schedules", "settings", "quit"])
        XCTAssertEqual(rows.first?.action, .openDecisions(page: .settingsProblems))
    }

    /// The settings file's problems page draws at the canvas's width with every row, however long
    /// the member's name, and no taller than the window's bound with thirty of them.
    func testTheSettingsProblemsPageKeepsItsWidth() throws {
        let store = try store()
        func window(rows: Int) -> DecisionWindowView {
            let problems = SettingsProblemsPageView(
                line: "Overcoil skips these lines and keeps what\u{2019}s in force until they change.",
                rows: (0..<rows).map { index in
                    SettingsProblemRowView(
                        member: "clients.\(String(repeating: "long-client-name-", count: 6))\(index).capabilities",
                        line: "Line \(700 + index)",
                        reason: "Only the app can let Codex run commands without asking. Allow it in Connections, or take runs.without_approval out of this line."
                    )
                },
                note: "Your agent gets these lines and why each was skipped. It can correct the file; anything that widens what Overcoil allows still waits for your Touch ID.",
                openFile: button("Open file"),
                fixWith: FixWithButtonTests.fix(terminals: [], apps: [])
            )
            let page = DecisionPageView(
                key: .settingsProblems, announcement: "2 settings lines aren\u{2019}t applied",
                asked: [.words(text: "~/Overcoil/overcoil.yaml \u{b7} read today at 17:41", tone: nil)],
                title: "2 settings lines aren\u{2019}t applied", body: .settingsProblems(problems: problems),
                footer: "",
                dismiss: DecisionButton(label: "Done", action: .dismissDecision, touchId: false, touchIdLabel: nil, enabled: true),
                decide: nil, refusal: nil, refused: nil, stage: .deciding, waiting: nil, note: nil
            )
            return DecisionWindowView(
                title: "Needs you", position: nil, previousLabel: "Previous", previous: nil, nextLabel: "Next",
                next: nil, page: page, close: .closeDecisions
            )
        }
        for count in [1, 30] {
            let size = drawn(DecisionWindowScreen(window: window(rows: count), store: store))
            XCTAssertEqual(size.width, EngineMetrics.windowWidth, "\(count) rows")
            XCTAssertLessThanOrEqual(size.height, EngineMetrics.windowMaxHeight, "\(count) rows")
        }
        XCTAssertEqual(OffscreenRendererCount.windows(), 0)
    }

    /// The box sets its rows 8 apart on an agent's Connect page, which holds a switch under it,
    /// and 12 apart on every other page.
    func testOnlyAnAgentsConnectPageSetsItsRowsCloser() {
        let can = (0..<7).map { "What it can do, \($0)" }
        let height = { (gap: CGFloat) -> CGFloat in
            NSHostingView(rootView: EngineCanBox(can: can, cannot: [], gap: gap, palette: .light).frame(width: 512))
                .fittingSize.height
        }
        XCTAssertEqual(EngineCanBox.gap(besideSwitch: true), 8)
        XCTAssertEqual(EngineCanBox.gap(besideSwitch: false), 12)
        XCTAssertEqual(height(12) - height(8), 6 * 4, accuracy: 0.5)
    }

    /// The commands inside a sub-flow stand 8 apart, and a long name or a long list of what one
    /// uses wraps inside the width it is given.
    func testTheCommandsInsideASubFlowStandEightApartAndWrap() {
        let size = { (commands: [FlowInnerCommandView]) -> CGSize in
            NSHostingView(rootView: DecisionInnerCommands(commands: commands, palette: .light).frame(width: 440))
                .fittingSize
        }
        let short = FlowInnerCommandView(title: "Measure free space", uses: nil)
        let one = size([short]).height
        // Over many rows, so the rounding of a whole view's height doesn't count.
        let pitch = (size(Array(repeating: short, count: 21)).height - one) / 20
        XCTAssertEqual(pitch, 12 * EngineLeading.standard + 8, accuracy: 0.1)
        let long = FlowInnerCommandView(
            title: String(repeating: "Post the report ", count: 20),
            uses: "uses " + (0..<20).map { "secret_\($0)" }.joined(separator: ", ")
        )
        let wrapped = size([long])
        XCTAssertEqual(wrapped.width, 440)
        XCTAssertGreaterThan(wrapped.height, 2 * one)
    }

    func testTheAddRowsHintTakesTheInkOfItsTone() {
        for palette in [EnginePalette.light, .dark] {
            let row = { (tone: Tone) in
                SecretAddRow(
                    view: SecretAddView(name: "", namePlaceholder: "secret_name", nameLabel: "Secret name",
                                        fieldLabel: "Secret value", hint: "A hint.", hintTone: tone,
                                        save: self.button("Save", touchID: true), nameOff: false),
                    value: SecretFieldValue(), palette: palette, send: { _ in }, save: {}
                )
            }
            XCTAssertEqual(row(.neutral).hintColor, palette.muted)
            XCTAssertEqual(row(.caution).hintColor, palette.warn)
            XCTAssertEqual(row(.failure).hintColor, palette.danger)
        }
    }

    func testTheAddRowTellsTheCoreOnlyWhetherItsValueIsEmpty() async throws {
        let store = try store()
        let value = SecretFieldValue()
        var sent: [Action] = []
        let row = SecretAddRow(
            view: SecretAddView(name: "slack_token", namePlaceholder: "secret_name", nameLabel: "Secret name",
                                fieldLabel: "Secret value", hint: "A hint.", hintTone: .neutral,
                                save: button("Save", touchID: true), nameOff: false),
            value: value, palette: .light, send: { sent.append($0) }, save: {}
        )
        let host = NSHostingView(rootView: row)
        host.frame = NSRect(origin: .zero, size: NSSize(width: EngineMetrics.windowWidth, height: 120))
        host.layoutSubtreeIfNeeded()
        func settle() {
            host.layoutSubtreeIfNeeded()
            RunLoop.main.run(mode: .default, before: .distantPast)
            host.layoutSubtreeIfNeeded()
        }
        value.text = "not-real"
        settle()
        XCTAssertEqual(sent.last, .window(act: .secretsEditValue(filled: true)))
        value.text = "not-real-longer"
        settle()
        XCTAssertEqual(sent.count, 1, "typing on says nothing new, and never the value")
        // Handed over by its Save, the value leaves the field, which says it is empty again.
        store.secretField = value
        store.sendSecretField()
        await store.settled()
        settle()
        XCTAssertEqual(value.text, "")
        XCTAssertEqual(sent.last, .window(act: .secretsEditValue(filled: false)))
        XCTAssertEqual(OffscreenRendererCount.windows(), 0)
    }

    func testASwitchIsOffForAPressWhileTheCoreGivesNoToggle() {
        let refused = ButtonSwitchView(on: false, touchId: false, touchIdLabel: nil, toggle: nil, help: "Why not")
        var sent: [Action] = []
        let control = EngineButtonSwitch(view: refused, label: "A command, Raycast", palette: .light) { sent.append($0) }
        XCTAssertNil(control.view.toggle)
        XCTAssertTrue(sent.isEmpty)
    }

    func testASmallButtonsFillSaysWhatItDoes() {
        for palette in [EnginePalette.light, .dark] {
            let row = EngineSmallPillStyle(palette: palette).look
            XCTAssertEqual(row.fill, palette.surface)
            XCTAssertEqual(row.edge, palette.controlEdge)
            XCTAssertEqual(EngineSmallPillStyle(palette: palette, destructive: true).look.ink, palette.danger)
            let save = EngineSmallPillStyle(palette: palette, fill: .action).look
            XCTAssertEqual(save.fill, palette.action)
            XCTAssertEqual(save.ink, palette.actionText)
            let delete = EngineSmallPillStyle(palette: palette, fill: .danger).look
            XCTAssertEqual(delete.fill, palette.dangerFill)
            XCTAssertEqual(delete.ink, palette.onDanger)
            // The ghost has neither fill nor edge, only its words.
            let ghost = EngineSmallPillStyle(palette: palette, fill: .ghost).look
            XCTAssertEqual(ghost.fill, .clear)
            XCTAssertEqual(ghost.edge, .clear)
            XCTAssertEqual(ghost.ink, palette.body)
        }
    }

    func testAGrantLineSpansItsRowsContentWidthUnderTheButton() throws {
        final class Widths { var seen: [CGFloat] = [] }
        let store = try store()
        let row = ConnectionRowView(
            key: "client:prn", principalId: "prn", name: "Claude Code", pill: "Connected", pillTone: .success,
            line: "Runs commands and reads its own runs", detail: nil,
            grants: [
                GrantLineView(label: "Sees scheduled runs", button: button("Withdraw")),
                GrantLineView(label: "Runs only commands you approved", button: button("Allow", touchID: true)),
            ],
            button: nil, disconnect: iconButton(.disconnect, "Disconnect")
        )
        let screen = ConnectionsWindowScreen(
            window: ConnectionsWindowView(title: "Connections", subtitle: "Tools.", rows: [row], note: "A note.",
                                          refusal: nil, done: button("Done")),
            store: store
        )
        let width: CGFloat = 550
        let widths = Widths()
        let host = NSHostingView(rootView: screen.row(row)
            .frame(width: width)
            .onPreferenceChange(ConnectionsGrantWidths.self) { widths.seen = $0 })
        host.frame = NSRect(origin: .zero, size: NSSize(width: width, height: host.fittingSize.height))
        host.layoutSubtreeIfNeeded()
        host.displayIfNeeded()
        // Each line runs from the row's left padding to its right one, under Disconnect too.
        XCTAssertEqual(widths.seen.count, 2)
        for seen in widths.seen {
            XCTAssertEqual(seen, width - 2 * 20, accuracy: 0.5)
        }
        XCTAssertEqual(ConnectionsWindowScreen.grantGap, 10)
    }

    /// Raycast's folder box keeps the path on one line, cut at its end, so a long support folder
    /// leaves the box as tall as the canvas's sample path does; the step's two sentences take a
    /// line each.
    func testRaycastsFolderBoxKeepsThePathOnOneLine() {
        func folder(_ path: String, step: String) -> RaycastFolderView {
            RaycastFolderView(
                step: step,
                hint: "In the folder panel, press \u{21E7}\u{2318}G and paste the path.",
                path: path, copyLabel: "Copy path", copy: .copySetupRaycastFolder
            )
        }
        func height(_ view: RaycastFolderView) -> CGFloat {
            let host = NSHostingView(rootView: RaycastFolderBox(folder: view, palette: .light) { _ in }
                .frame(width: 510))
            return host.fittingSize.height
        }
        let step = "One step in Raycast: Settings, Extensions, the + button, Add Script Directory.\nThen choose this folder."
        let sample = height(folder("~/Library/Application Support/Overcoil/exports/raycast", step: step))
        let long = height(folder(String(repeating: "~/Library/Application Support/Overcoil/", count: 8), step: step))
        XCTAssertEqual(long, sample, accuracy: 0.5)
        let oneLine = height(folder("~/Library/Application Support/Overcoil/exports/raycast", step: "One step."))
        XCTAssertGreaterThan(sample, oneLine + 10, "the step's second sentence takes a line of its own")
    }

    func testPasteboardAnswersOnlyTheCopyControlWithTheActualWriteResult() {
        var answers: [Action] = []
        var copied: [String] = []
        for (request, accepted) in [(UInt64?(4), false), (5, true), (nil, true)] {
            SystemEffects.copy("details", request: request, write: { text in
                copied.append(text)
                return accepted
            }, answer: { answers.append($0) })
        }
        XCTAssertEqual(copied, ["details", "details", "details"])
        XCTAssertEqual(answers, [.copyFinished(request: 4, written: false), .copyFinished(request: 5, written: true)])
    }

    func testASecondTooltipCannotHideTheCopyConfirmation() {
        final class Seen { var last: String? }
        let seen = Seen()
        let host = NSHostingView(rootView: HStack {
            Text("First").engineTooltip("Copied", pinned: true)
            Text("Second").anchorPreference(key: EngineTooltipKey.self, value: .bounds) {
                EngineTooltipRequest(text: "Other", anchor: $0)
            }
        }.onPreferenceChange(EngineTooltipKey.self) { seen.last = $0?.text })
        host.frame = NSRect(origin: .zero, size: host.fittingSize)
        host.layoutSubtreeIfNeeded()
        host.displayIfNeeded()
        XCTAssertEqual(seen.last, "Copied")
    }

    /// While the core says Copy path was just pressed, its tooltip, the core's "Copied", is asked
    /// for with no pointer over it; otherwise none is until the pointer rests there.
    func testCopyPathShowsCopiedAsItsTooltipWhileTheCoreSaysSo() {
        final class Seen { var tooltips: [String?] = [] }
        func drawn(_ copied: Bool) -> Seen {
            let seen = Seen()
            let folder = RaycastFolderView(
                step: "One step.", hint: "A hint.", path: "~/raycast",
                copyLabel: copied ? "Copied" : "Copy path", copy: .copySetupRaycastFolder, copied: copied
            )
            let host = NSHostingView(rootView: RaycastFolderBox(folder: folder, palette: .light) { _ in }
                .frame(width: 510)
                .onPreferenceChange(EngineTooltipKey.self) { seen.tooltips.append($0?.text) })
            host.frame = NSRect(origin: .zero, size: NSSize(width: 510, height: host.fittingSize.height))
            host.layoutSubtreeIfNeeded()
            host.displayIfNeeded()
            return seen
        }
        XCTAssertEqual(drawn(true).tooltips.compactMap { $0 }, ["Copied"])
        XCTAssertEqual(drawn(false).tooltips.compactMap { $0 }, [])
    }

    /// The folder panel is a sheet on the window whose press asked for it only while that is one
    /// of Overcoil's windows showing with no other sheet; otherwise it opens on its own.
    func testTheFolderPanelIsASheetOnlyOnAWindowShowing() {
        XCTAssertNil(FolderPanel.host(nil))
        let hidden = NSWindow(contentRect: NSRect(x: 0, y: 0, width: 200, height: 100), styleMask: [.titled], backing: .buffered, defer: true)
        XCTAssertFalse(hidden.isVisible)
        XCTAssertNil(FolderPanel.host(hidden), "a window not showing holds no sheet")
        XCTAssertTrue(FolderPanel.holdsSheet(showing: true, isPanel: false, hasSheet: false))
        XCTAssertFalse(FolderPanel.holdsSheet(showing: false, isPanel: false, hasSheet: false))
        XCTAssertFalse(FolderPanel.holdsSheet(showing: true, isPanel: true, hasSheet: false), "the menu's panel holds no sheet")
        XCTAssertFalse(FolderPanel.holdsSheet(showing: true, isPanel: false, hasSheet: true))
        XCTAssertEqual(OffscreenRendererCount.windows(), 0)
    }

    func testAConnectionsPillTakesItsTonesColors() {
        for palette in [EnginePalette.light, .dark] {
            let connected = ConnectionsWindowScreen.pillColors(.success, palette)
            XCTAssertEqual(connected.ink, palette.ok)
            XCTAssertEqual(connected.fill, palette.okBg)
            // "Not connected" is muted on the inset fill, as the canvas draws it.
            let offered = ConnectionsWindowScreen.pillColors(.neutral, palette)
            XCTAssertEqual(offered.ink, palette.muted)
            XCTAssertEqual(offered.fill, palette.inset)
            XCTAssertEqual(ConnectionsWindowScreen.pillColors(.failure, palette).ink, palette.danger)
        }
    }

    func testAFolderHeaderEndsWithShowInFinderThenRemove() {
        let show = WindowButtonView(label: "Show in Finder", action: .window(act: .commandsShowFolder(rootId: "root_w")),
                                    touchId: false, touchIdLabel: nil, off: false)
        let remove = WindowButtonView(label: "Remove", action: .window(act: .commandsRemoveFolder(rootId: "root_w")),
                                      touchId: false, touchIdLabel: nil, off: false)
        let listed = FolderGroupView(name: "Work", path: "~/Code/work", fullPath: "/Users/example/Code/work",
                                     count: "\u{b7} No commands", showInFinder: show, remove: remove, removing: nil, rows: [])
        let ends = CommandsWindowScreen.headerButtons(listed)
        // Each sends the action the core put on it, unread: Show in Finder names the folder for the
        // core, which opens it by the path it holds.
        XCTAssertEqual(ends, [show, remove])
        // A folder `root.list` didn't list ends with neither.
        let stray = FolderGroupView(name: "Gone", path: nil, fullPath: nil, count: "\u{b7} 1 command",
                                    showInFinder: nil, remove: nil, removing: nil, rows: [])
        XCTAssertTrue(CommandsWindowScreen.headerButtons(stray).isEmpty)
    }

    /// Every row action the core draws as an icon button, in the order the glyph test reads them.
    static let everyIcon: [RowIcon] = [.run, .disable, .enable, .archive, .replace, .delete, .disconnect, .edit, .pause, .resume,
                                     .stop, .starting, .several]

    func testARowsIconButtonsAre28SquareAndKeepTheSwitchesUnderTheirHeads() throws {
        // Each icon button is 28 square in both palettes, whatever its glyph, on or off.
        for palette in [EnginePalette.light, .dark] {
            for icon in Self.everyIcon {
                for reason in [nil, "Turned off"] {
                    let size = drawn(EngineIconButton(view: iconButton(icon, "A name", reason: reason),
                                                         palette: palette, send: { _ in }))
                    XCTAssertEqual(size, NSSize(width: EngineIconButton.side, height: EngineIconButton.side))
                }
            }
        }
        XCTAssertEqual(EngineIconButton.side, 28)
        XCTAssertEqual(EngineIconButton.glyphSize, 16)
        // Wonder's shapes: play, the minus circle, the circled check, the archive box, the pencil,
        // delete, unlink, pause, play, Stop's square, a pressed Run's loader and several's copy.
        XCTAssertEqual(Self.everyIcon.map(EngineIconButton.glyph),
                       [.play, .minusCircle, .circleCheck, .archive, .pencil, .delete, .unlink, .pencil, .pause, .play,
                        .square, .loader, .copy])
        // Enable's glyph is in the ink, Delete's in the danger ink, every other in the body ink.
        for palette in [EnginePalette.light, .dark] {
            for icon in Self.everyIcon {
                let button = EngineIconButton(view: iconButton(icon, "A name"), palette: palette, send: { _ in })
                let ink = icon == .enable ? palette.ink : icon == .delete ? palette.danger : palette.body
                XCTAssertEqual(button.glyphColor(), ink, "\(icon)")
            }
        }
        // Off for the core's reason or while a decision waits, drawn at 40 percent, its tooltip the
        // reason.
        let off = iconButton(.run, "Run now", reason: "Needs inputs: run it from your agent or Raycast")
        XCTAssertFalse(EngineIconButton(view: off, palette: .light, send: { _ in }).isOn)
        XCTAssertEqual(off.help, "Needs inputs: run it from your agent or Raycast")
        let busy = RowIconButtonView(icon: .archive, label: "Archive", help: "Archive", action: .refresh, touchId: false,
                                     hint: nil, off: true)
        XCTAssertFalse(EngineIconButton(view: busy, palette: .light, send: { _ in }).isOn)
        XCTAssertTrue(EngineIconButton(view: iconButton(.archive, "Archive"), palette: .light, send: { _ in }).isOn)
        XCTAssertEqual(EngineIconButton.offOpacity, 0.4)

        // Every set of actions fits the 144 point column the header keeps, so the Raycast and Deck
        // switches stay under their heads whichever a row has; the icon buttons are 6 apart.
        let store = try store()
        let switchOff = ButtonSwitchView(on: false, touchId: false, touchIdLabel: nil, toggle: .refresh, help: nil)
        func row(review: WindowButtonView?, run: RowIconButtonView?, lifecycle: RowIconButtonView?) -> CommandRowView {
            CommandRowView(commandId: "c", title: "A command", line: "A line", attention: false, dimmed: false,
                           raycast: switchOff, deck: switchOff, review: review, run: run, lifecycle: lifecycle,
                           archive: iconButton(.archive, "Archive"),
                           several: run == nil ? nil : iconButton(.several, "Allow several runs at once"))
        }
        let rows = [
            row(review: nil, run: iconButton(.run, "Run now"), lifecycle: iconButton(.disable, "Disable")),
            row(review: nil, run: iconButton(.run, "Run now", reason: "Turned off"),
                lifecycle: iconButton(.enable, "Enable \u{b7} asks for Touch ID")),
            row(review: button("Review"), run: nil, lifecycle: nil),
            row(review: nil, run: iconButton(.run, "Run now"), lifecycle: nil),
        ]
        let window = CommandsWindowView(
            title: "Commands", subtitle: "Every command.", commandColumn: "Command", raycastColumn: "Raycast",
            deckColumn: "Deck", folders: [
                FolderGroupView(name: "Work", path: nil, fullPath: nil, count: "\u{b7} 4 commands", showInFinder: nil,
                                remove: nil, removing: nil, rows: rows),
            ],
            archivedLabel: nil, archived: [], note: "A note.", addFolder: button("Add folder"),
            stage: .deciding, refusal: nil, done: button("Done")
        )
        let screen = CommandsWindowScreen(window: window, store: store)
        XCTAssertEqual(CommandsWindowScreen.actionsColumn, 144)
        let widths = rows.map { drawn(screen.rowActions($0)).width }
        XCTAssertEqual(widths[0], 28 * 4 + 6 * 3, accuracy: 0.5)
        for width in widths {
            XCTAssertLessThanOrEqual(width, CommandsWindowScreen.actionsColumn)
        }
        XCTAssertEqual(CommandsWindowScreen.iconButtons(rows[2]).map(\.icon), [.archive])
        XCTAssertEqual(CommandsWindowScreen.iconButtons(rows[1]).map(\.icon), [.run, .several, .enable, .archive])
        // A schedule's row ends with Edit timing, then Pause or Resume.
        let schedule = ScheduleRowView(scheduleId: "s", title: "A schedule", line: [], button: iconButton(.resume, "Resume"),
                                       edit: iconButton(.edit, "Edit timing"))
        XCTAssertEqual(SchedulesWindowScreen.iconButtons(schedule).map(\.icon), [.edit, .resume])
        XCTAssertEqual(OffscreenRendererCount.windows(), 0)
    }

    /// Every line about runs under way that says several fits a row's text column, so it is never
    /// cut: the widest of each is at the last second before the core leaves the words out.
    func testALineThatSaysSeveralFitsItsColumn() {
        // The 640 window less its padding and edges, the row's padding, the switches, the actions
        // and the gaps between them.
        let column: CGFloat = 640 - 48 - 2 - 40 - 2 * 76 - CommandsWindowScreen.actionsColumn - 3 * 12
        XCTAssertEqual(column, 218)
        for words in ["Running \u{b7} 9m 59s \u{b7} several at once", "Stopping \u{b7} 59s \u{b7} several at once",
                      "Waiting to start \u{b7} several at once", "88 running \u{b7} several at once"] {
            let line = CommandRunLineView(runId: "r", mark: .running, words: words, open: nil)
            XCTAssertLessThanOrEqual(drawn(EngineCommandRunLine(line: line, palette: .light, send: { _ in })).width, column, words)
        }
    }

    /// The footer of an offer whose command is already running is two lines whatever the title's
    /// length, within its 270, the second sentence whole.
    func testAnAlreadyRunningFooterIsTwoLines() {
        func note(_ command: String) -> NSSize {
            let view = AlreadyRunningView(command: command, runs: " is already running.",
                                          both: "Run both to allow several at once.")
            return drawn(EngineAlreadyRunningNote(view: view, palette: .light).frame(maxWidth: 270, alignment: .leading)
                .frame(width: 270))
        }
        let short = note("Resolve one issue")
        XCTAssertEqual(short.height, 36, accuracy: 0.5)
        XCTAssertEqual(note(String(repeating: "A long command title ", count: 6)), short)
        let second = EngineAlreadyRunningNote(
            view: AlreadyRunningView(command: "", runs: "", both: "Run both to allow several at once."), palette: .light)
        XCTAssertLessThanOrEqual(drawn(second).width, 270)
    }

    /// Allow several runs at once fills while it is on, its glyph in the action's own ink, and is
    /// drawn as every other icon button while it is off.
    func testASettingThatIsOnFillsItsIconButton() {
        for palette in [EnginePalette.light, .dark] {
            let off = iconButton(.several, "Allow several runs at once")
            let on = RowIconButtonView(icon: .several, label: "Run one at a time", help: "Run one at a time",
                                       action: .refresh, touchId: false, hint: nil, off: false, filled: true)
            func button(_ view: RowIconButtonView) -> EngineIconButton {
                EngineIconButton(view: view, palette: palette, send: { _ in })
            }
            XCTAssertEqual(button(on).ground, palette.action)
            XCTAssertEqual(button(on).glyphColor(), palette.actionText)
            XCTAssertEqual(button(off).ground, palette.surface)
            XCTAssertEqual(button(off).glyphColor(), palette.body)
            XCTAssertEqual(drawn(button(on)), NSSize(width: 28, height: 28))
        }
    }

    func testANoticeLedByItsGlyphIsSixLessDownOnEachSide() {
        func height(glyph: EngineGlyph?) -> CGFloat {
            drawn(EngineQuietNote(text: "Turning on Raycast or Deck asks for Touch ID.", glyph: glyph,
                                  palette: .light).frame(width: 592)).height
        }
        // 10 down instead of 16, above and below; the same one line of words between, taller than
        // the glyph beside it.
        XCTAssertEqual(height(glyph: nil) - height(glyph: .touchID), 12, accuracy: 0.5)
    }

    func testASwitchIsDrawnAtGraphitesSizeOnAndOff() {
        for palette in [EnginePalette.light, .dark] {
            for on in [true, false] {
                let size = NSHostingView(rootView: EngineSwitchLook(on: on, palette: palette)).fittingSize
                XCTAssertEqual(size, CGSize(width: 32, height: 18))
            }
        }
    }

    /// An off switch's knob is the surface inside the control edge's ring in both appearances, as
    /// the canvas's Toggle Off draws it in its light and dark themes.
    func testAnOffSwitchsKnobIsARingInBothAppearances() {
        for palette in [EnginePalette.light, .dark] {
            XCTAssertEqual(EngineSwitchLook.offKnob(palette).fill, palette.surface)
            XCTAssertEqual(EngineSwitchLook.offKnob(palette).ring, palette.controlEdge)
        }
    }

    /// The menu's Appearance switch sets its chosen option on the surface inside the edge in both
    /// appearances, so the option is as large in dark as in light.
    @MainActor
    func testTheChosenAppearanceIsEdgedInBothAppearances() throws {
        for palette in [EnginePalette.light, .dark] {
            XCTAssertEqual(EngineAppearanceRow.chosen(palette).fill, palette.surface)
            XCTAssertEqual(EngineAppearanceRow.chosen(palette).edge, palette.edge)
        }
        let store = try store()
        func size(_ palette: EnginePalette) -> CGSize {
            let row = EngineAppearanceRow(
                appearance: AppearanceSwitchView(label: "Appearance", options: []),
                palette: palette, store: store
            )
            let option = AppearanceOptionView(label: "Dark", selected: true, action: .refresh)
            return NSHostingView(rootView: row.option(option)).fittingSize
        }
        XCTAssertEqual(size(.dark), size(.light))
    }

    func testTheOutcomeChipMarksItsToneBesideTheWord() {
        XCTAssertEqual(ResultOutcomeChip(word: "Finished", tone: .success, palette: .light).look.2, .check)
        XCTAssertEqual(ResultOutcomeChip(word: "Failed", tone: .failure, palette: .light).look.2, .close)
        XCTAssertNil(ResultOutcomeChip(word: "Cancelled", tone: .neutral, palette: .light).look.2)
        // A run under way leads with the loader, as its row in the menu's Running does.
        XCTAssertEqual(ResultOutcomeChip(word: "Running", tone: .neutral, running: true, palette: .light).look.2, .loader)
    }

    func testAFailedResultsFooterHoldsFixWithsSplitButton() throws {
        let fix = FixWithButtonTests.fix(terminals: [], apps: [])
        XCTAssertEqual(FixWithSplitButton(fix: fix, store: try store()).fix.mainLabel, "Fix with Claude Code")
    }

    func testASecretFieldIsHandedOverOnlyByItsOwnSaveAndOnce() async throws {
        let store = try store()
        let first = SecretFieldValue()
        let second = SecretFieldValue()
        first.text = "not-real-a"
        second.text = "not-real-b"
        // The field whose Save was pressed is the one handed over, emptied, and only once.
        store.secretField = second
        store.sendSecretField()
        await store.settled()
        XCTAssertEqual(second.text, "")
        XCTAssertEqual(first.text, "not-real-a")
        XCTAssertNil(store.secretField)
        store.sendSecretField()
        await store.settled()
        XCTAssertEqual(first.text, "not-real-a")
    }

    func testWithNoFieldTheCoreIsHandedAnEmptyValueSoItWaitsForNone() async throws {
        let store = try store()
        // The field left the screen while the dialog was up: the core still gets its answer,
        // an empty value, which it refuses here because nothing waits for one.
        XCTAssertNil(store.secretField)
        store.sendSecretField()
        await store.settled()
        XCTAssertEqual(store.lastError, .Action(message: "no secret is waiting for its value"))
    }

    func testWithoutARuntimeEveryWindowStaysClosed() async throws {
        let store = try store()
        await store.perform(.refresh)
        for act in [WindowAction.openSecretsWindow, .openSchedulesWindow, .openCommandsWindow, .openConnectionsWindow] {
            await store.perform(.window(act: act))
        }
        XCTAssertNil(store.state.resultWindow)
        XCTAssertEqual(OffscreenRendererCount.windows(), 0)
    }
}
