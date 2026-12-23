// Surfaces holding more than the canvas's samples do (spec/design/visual-system.md, long
// content): the canvas layout reports a view that can't fit its width, so a surface wider than
// its canvas fails here; output lines scroll inside their box and the Run block's code wraps
// inside its panel; a menu row's two parts share their line; the windows stay at their widths
// with long names and 30 rows; every window (the decision window with its recovery and
// re-approval pages, the result, Secrets with Replace and Delete, Commands, Connections, setup
// and the stop question) stops at 800 with its body scrolling once and its footer's buttons in
// view, at that height and on a lower screen; the result's opened output grows it up to 800, and
// a window whose content changed size is fitted once at the run loop's next turn; the menu stops at its bound with its head and foot
// rows whole and its sections scrolling as one, and grows to a Needs you that arrives after it was
// laid out; Fix with's menu and the drag-in panel are small
// by construction; every window's frame stays inside the screen's visible frame
// (`EngineWindowPlacement`), and one the person opens from another of Overcoil's windows opens on
// that window's screen; a schedule's timing stays whole beside its wrapping note; and the decision window's page scrolls once under the footer, the
// Run block's code shown inline with no scroll of its own, one number for each line and a
// wrapped line's rows kept clear of the numbers. Everything is drawn offscreen with no window.

import AppKit
import OvercoilCore
@testable import OvercoilShell
import SwiftUI
import XCTest

@MainActor
final class LongContentTests: ShellTestCase {
    /// A token of `length` characters with no space to break at, as a path or a key is.
    static func token(_ length: Int) -> String {
        String(repeating: "segment_", count: length / 8 + 1).prefix(length).description
    }

    /// Words, `length` characters of them.
    static func prose(_ length: Int) -> String {
        String(repeating: "the routine reads every new message and writes one file ", count: length / 56 + 1)
            .prefix(length).description
    }

    func width<V: View>(_ view: V) -> CGFloat {
        NSHostingView(rootView: view).fittingSize.width
    }

    func button(_ label: String) -> WindowButtonView {
        WindowButtonView(label: label, action: .refresh, touchId: false, touchIdLabel: nil, off: false)
    }

    func store() throws -> ShellStore {
        let support = FileManager.default.temporaryDirectory
            .appendingPathComponent("overcoil-long-content-\(getpid())-\(UUID().uuidString)")
        let application = try Application.open(support: support.path, uid: getuid())
        return ShellStore(application: application, effects: RecordingEffects())
    }

    // MARK: The canvas width

    func testTheCanvasReportsAViewThatCannotFitIt() {
        let long = Self.prose(600)
        // A line kept whole is wider than the canvas, and the canvas says so rather than hiding it.
        XCTAssertGreaterThan(width(Text(long).lineLimit(1).fixedSize().engineCanvas(width: 300)), 300)
        // Prose and an unbreakable token wrap inside it.
        XCTAssertEqual(width(Text(long).engineCanvas(width: 300)), 300)
        XCTAssertEqual(width(Text(Self.token(200)).font(.system(size: 12, design: .monospaced)).engineCanvas(width: 300)), 300)
    }

    // MARK: Code and output

    func testCodeWrapsInsideItsPanelAndOutputScrollsInsideItsBox() {
        let lines = [CodeLine(number: 1, mark: .same, text: Self.token(300), noted: false)]
            + (2...400).map { CodeLine(number: UInt64($0), mark: .same, text: "echo \"step \($0)\"", noted: false) }
        let inner = EngineMetrics.windowWidth - 2 * EngineMetrics.bodyAcross
        for shown in [false, true] {
            for palette in [EnginePalette.light, .dark] {
                XCTAssertEqual(width(DecisionRunBlock(block: Self.block(lines, shown: shown), palette: palette) { _ in }.engineCanvas(width: inner)), inner)
            }
        }
        let output = ResultOutputView(
            label: "Last lines of output", exit: "Exit code 1", size: "3 lines", folded: false,
            lines: [
                .line(number: 1, stderr: false, line: Line(segments: [.text(text: "short")]), matched: false),
                .line(number: 2, stderr: true, line: Line(segments: [.text(text: Self.token(300))]), matched: false),
            ],
            whole: nil, empty: nil, stderrLabel: "Error output"
        )
        XCTAssertEqual(width(ResultOutputBox(output: output, palette: .light) { _ in }.engineCanvas(width: inner)), inner)
        // Lines that fit are drawn whole, no wider than the panel.
        XCTAssertEqual(width(DecisionRunBlock(block: Self.block([lines[1]], shown: true), palette: .light) { _ in }.engineCanvas(width: inner)), inner)
    }

    /// A Run block holding `lines`, its code shown or hidden.
    static func block(_ lines: [CodeLine], shown: Bool) -> RunBlockView {
        RunBlockView(
            head: "Run · bash", lines: lines, shown: shown,
            toggleLabel: shown ? "Hide code" : "Show code · \(lines.count) lines", toggle: .toggleRunCode,
            openLabel: "Open file", open: .refresh
        )
    }

    // MARK: The menu's rows

    func testAMenuRowsTwoPartsShareTheirLine() {
        let row = HStack(spacing: 12) {
            EngineSharedLine(spacing: 12) {
                Text(Self.prose(120)).lineLimit(1)
                Text(Self.prose(1000)).lineLimit(1)
            }
        }
        XCTAssertEqual(width(row.engineCanvas(width: EngineMetrics.menuWidth)), EngineMetrics.menuWidth)
        // A short title keeps its own width beside a long line, and both short ones fit whole.
        let short = EngineSharedLine(spacing: 12) {
            Text("Disk janitor").lineLimit(1)
            Text("9:00 · scheduled").lineLimit(1)
        }
        XCTAssertLessThan(NSHostingView(rootView: short).fittingSize.width, EngineMetrics.menuWidth)
    }

    /// A long title is cut short first and the line keeps its own width, as the canvas's "Weekly
    /// metrics report" beside "Fri · Claude Code"; only a line too long to leave the
    /// title a third of the row, such as one naming a client by a long name, is cut short too.
    func testARecentRowCutsItsTitleBeforeItsLine() {
        let room: CGFloat = 292
        func widths(_ title: CGFloat, _ line: CGFloat) -> [CGFloat] {
            EngineSharedLine.widths(ideals: [title, line], in: room + 12, spacing: 12)
        }
        XCTAssertEqual(widths(100, 120), [100, 120], "both fit whole")
        XCTAssertEqual(widths(180, 150), [142, 150], "the title is cut and the line keeps its width")
        let third = room * EngineSharedLine.firstLeast
        let long = widths(180, 900)
        XCTAssertEqual(long[0], third, accuracy: 0.001, "a long line leaves the title a third")
        XCTAssertEqual(long[1], room - third, accuracy: 0.001, "and takes the rest")
        XCTAssertEqual(widths(40, 900), [40, room - 40], "a short title keeps its own width")
    }

    // MARK: The windows

    /// The add row, holding `name` with `hint` under it.
    func addRow(name: String = "", hint: String = "A hint.", tone: Tone = .neutral) -> SecretAddView {
        SecretAddView(name: name, namePlaceholder: "secret_name", nameLabel: "Secret name",
                      fieldLabel: "Secret value", hint: hint, hintTone: tone, save: button("Save"), nameOff: false)
    }

    func secrets(_ count: Int) -> SecretsWindowView {
        SecretsWindowView(
            title: "Secrets", subtitle: Self.prose(300),
            rows: (0..<count).map { index in
                SecretRowView(
                    name: index % 3 == 0 ? Self.token(90) : "service_\(index)_token",
                    line: [.words(text: "Used by a command", tone: nil)],
                    replace: iconButton(.replace, "Replace value"), delete: iconButton(.delete, "Delete")
                )
            },
            empty: nil, note: "A note.", replacing: nil, deleting: nil, addRow: addRow(),
            stage: .deciding, refusal: nil, done: button("Done")
        )
    }

    func testEachWindowStaysAtItsCanvasWidthWithLongRows() throws {
        let store = try store()
        XCTAssertEqual(width(SecretsWindowScreen(window: secrets(30), store: store)), EngineMetrics.windowWidth)
        let switchOn = ButtonSwitchView(on: true, touchId: false, touchIdLabel: nil, toggle: .refresh, help: nil)
        let commands = CommandsWindowView(
            title: "Commands", subtitle: "Every command.", commandColumn: "Command", raycastColumn: "Raycast",
            deckColumn: "Deck",
            folders: [
                FolderGroupView(
                    name: Self.token(120), path: Self.token(200), fullPath: Self.token(240), count: "\u{b7} 30 commands",
                    showInFinder: button("Show in Finder"), remove: button("Remove"),
                    removing: WindowQuestionView(title: Self.prose(120), message: Self.prose(300),
                                                 confirm: button("Remove"), cancel: button("Cancel")),
                    rows: (0..<30).map { index in
                        CommandRowView(
                            commandId: "c\(index)", title: index % 2 == 0 ? Self.prose(200) : Self.token(120),
                            line: Self.prose(160), attention: false, dimmed: false, raycast: switchOn, deck: switchOn,
                            review: nil, run: iconButton(.run, "Run now"), lifecycle: iconButton(.disable, "Disable"),
                            archive: iconButton(.archive, "Archive")
                        )
                    }
                ),
            ],
            archivedLabel: nil, archived: [], note: "A note.", addFolder: button("Add folder"),
            stage: .deciding, refusal: nil, done: button("Done")
        )
        XCTAssertEqual(width(CommandsWindowScreen(window: commands, store: store)), CommandsWindowScreen.width)
        let connections = ConnectionsWindowView(
            title: "Connections", subtitle: "Tools.",
            rows: [
                ConnectionRowView(key: "client:prn", principalId: "prn", name: Self.token(120), pill: "Connected", pillTone: .success,
                                  line: Self.prose(200), detail: nil,
                                  grants: [GrantLineView(label: Self.prose(120), button: button("Withdraw"))],
                                  button: nil, disconnect: iconButton(.disconnect, "Disconnect")),
                ConnectionRowView(key: "tool:other", principalId: nil, name: Self.token(120), pill: "Not connected", pillTone: .neutral,
                                  line: Self.prose(200), detail: Self.prose(200), grants: [],
                                  agentRuns: AgentRunsSwitchView(title: Self.token(120), detail: Self.prose(300), on: true, enabled: true, toggle: .refresh),
                                  button: button("Connect")),
            ],
            note: "A note.", refusal: Self.prose(300), done: button("Done")
        )
        XCTAssertEqual(width(ConnectionsWindowScreen(window: connections, store: store)), ConnectionsWindowScreen.width)
        XCTAssertEqual(OffscreenRendererCount.windows(), 0)
    }

    /// How many pixels of `bitmap`'s band from `top` to `bottom`, in points from its top, are
    /// `color`.
    static func pixels(of color: Color, in bitmap: NSBitmapImageRep, from top: CGFloat, to bottom: CGFloat, height: CGFloat) -> Int {
        let target = NSColor(color).usingColorSpace(.sRGB) ?? .black
        let scale = CGFloat(bitmap.pixelsHigh) / height
        var count = 0
        for y in Int(top * scale)..<min(bitmap.pixelsHigh, Int(bottom * scale)) {
            for x in 0..<bitmap.pixelsWide {
                guard let pixel = bitmap.colorAt(x: x, y: y)?.usingColorSpace(.sRGB) else { continue }
                if abs(pixel.redComponent - target.redComponent) < 0.03,
                   abs(pixel.greenComponent - target.greenComponent) < 0.03,
                   abs(pixel.blueComponent - target.blueComponent) < 0.03 {
                    count += 1
                }
            }
        }
        return count
    }

    // MARK: The decision window's height

    /// A proposal's page as the canvas's sample reads, with a script of `lines` lines, one in
    /// ten of them 300 characters long, its code shown or hidden.
    func proposal(lines count: Int, shown: Bool = true) -> DecisionWindowView {
        let lines = (1...count).map { number in
            CodeLine(number: UInt64(number), mark: .same,
                     text: number % 10 == 2 ? Self.token(300) : "echo \"step \(number)\"", noted: false)
        }
        func fact(_ label: String, _ value: String, _ icon: FactIcon) -> FactRowView {
            FactRowView(label: label, values: [FactValueView(text: value, note: nil, noteTone: nil, marked: false, chip: false, code: false, tone: nil, action: nil)], icon: icon)
        }
        let review = ReviewPageView(
            description: "Reads new messages in #product-feedback since the last run and saves them as one Markdown file per day in your Feedback folder.",
            factsLabel: "Details",
            facts: [
                fact("Runs", "Automatically, without asking", .runs),
                fact("Folder", "~", .folder),
                fact("Schedule", "None", .schedule),
                fact("File", "~/Overcoil/fetch-slack-feedback.md", .file),
            ],
            runBlock: Self.block(lines, shown: shown),
            stepsLabel: "Steps", steps: [], edgesLabel: "Decided at run time", edges: [], reacknowledgesLabel: "Also approves", reacknowledges: []
        )
        let page = DecisionPageView(
            key: .command(commandId: "c1"), announcement: "A new command",
            asked: [.words(text: "Claude Code proposed a new command · 2 min ago", tone: nil)],
            title: "Fetch Slack feedback", body: .review(review: review),
            footer: "Approves this exact version. Changing the file asks again.",
            dismiss: DecisionButton(label: "Decline", action: .refresh, touchId: false, touchIdLabel: nil, enabled: true),
            decide: DecisionButton(label: "Approve", action: .refresh, touchId: true, touchIdLabel: "Touch ID", enabled: true),
            refusal: nil, refused: nil, stage: .deciding, waiting: nil, note: nil
        )
        return DecisionWindowView(
            title: "Needs you", position: nil, previousLabel: "Previous", previous: nil, nextLabel: "Next",
            next: nil, page: page, close: .refresh
        )
    }

    /// The decision window drawn at `height`, or at its own height, with the accent pixels in its
    /// last 70 points, where the footer's Approve sits.
    func decisionWindow(lines: Int, shown: Bool = true, height: CGFloat? = nil) throws -> (size: CGSize, footerAccent: Int) {
        let store = try store()
        let host = NSHostingView(rootView: DecisionWindowScreen(window: proposal(lines: lines, shown: shown), store: store))
        host.appearance = NSAppearance(named: .aqua)
        let whole = host.fittingSize
        host.frame = NSRect(x: 0, y: 0, width: whole.width, height: height ?? whole.height)
        host.layoutSubtreeIfNeeded()
        let bitmap = try XCTUnwrap(host.bitmapImageRepForCachingDisplay(in: host.bounds))
        host.cacheDisplay(in: host.bounds, to: bitmap)
        let drawn = host.bounds.height
        let accent = Self.pixels(of: EnginePalette.light.accent, in: bitmap, from: drawn - 70, to: drawn, height: drawn)
        return (whole, accent)
    }

    func testTheDecisionWindowStopsAtItsTallestWithItsFooterInView() throws {
        // A long script shown makes the window exactly its tallest, its page scrolling.
        let long = try decisionWindow(lines: 400)
        XCTAssertEqual(long.size.height, EngineMetrics.windowMaxHeight)
        XCTAssertEqual(long.size.width, EngineMetrics.windowWidth)
        XCTAssertGreaterThan(long.footerAccent, 200, "Approve shows in the footer")
        // A screen lower than that caps it lower, and the footer still shows.
        XCTAssertGreaterThan(try decisionWindow(lines: 400, height: 500).footerAccent, 200)
        // Hidden, the same script leaves the window as tall as its content.
        let hidden = try decisionWindow(lines: 400, shown: false)
        XCTAssertLessThan(hidden.size.height, EngineMetrics.windowMaxHeight)
        XCTAssertGreaterThan(hidden.footerAccent, 200)
        // A short script shown keeps the window as tall as its content, taller than hidden.
        let short = try decisionWindow(lines: 1)
        XCTAssertLessThan(short.size.height, EngineMetrics.windowMaxHeight)
        XCTAssertGreaterThan(short.size.height, hidden.size.height)
        XCTAssertGreaterThan(short.footerAccent, 200)
        XCTAssertEqual(OffscreenRendererCount.windows(), 0)
    }

    /// Every scroll view under `view`, outermost first.
    static func scrollViews(in view: NSView) -> [NSScrollView] {
        ((view as? NSScrollView).map { [$0] } ?? []) + view.subviews.flatMap { scrollViews(in: $0) }
    }

    func testTheDecisionPageScrollsOnceWithTheCodeInline() throws {
        let store = try store()
        let host = NSHostingView(rootView: DecisionWindowScreen(window: proposal(lines: 400), store: store))
        host.appearance = NSAppearance(named: .aqua)
        host.frame = NSRect(origin: .zero, size: host.fittingSize)
        host.layoutSubtreeIfNeeded()
        // One scroll view, the page's, which scrolls down and never across.
        let scrolls = Self.scrollViews(in: host)
        XCTAssertEqual(scrolls.count, 1)
        XCTAssertTrue(scrolls[0].hasVerticalScroller)
        XCTAssertFalse(scrolls[0].hasHorizontalScroller)
        // The Run block itself scrolls nowhere.
        let inner = EngineMetrics.windowWidth - 2 * EngineMetrics.bodyAcross
        let block = NSHostingView(rootView: DecisionRunBlock(block: Self.block((1...40).map { CodeLine(number: UInt64($0), mark: .same, text: $0 == 2 ? Self.token(300) : "echo \"step \($0)\"", noted: false) }, shown: true), palette: .light) { _ in }.frame(width: inner))
        block.frame = NSRect(origin: .zero, size: block.fittingSize)
        block.layoutSubtreeIfNeeded()
        XCTAssertTrue(Self.scrollViews(in: block).isEmpty)
        XCTAssertEqual(OffscreenRendererCount.windows(), 0)
    }

    // MARK: The Run block's lines

    func testTheNumbersColumnFitsItsWidestNumber() {
        let lines = { (count: Int) in (1...count).map { CodeLine(number: UInt64($0), mark: .same, text: "x", noted: false) } }
        XCTAssertEqual(DecisionLineNumbers.width(lines(9)), DecisionLineNumbers.least)
        XCTAssertGreaterThan(DecisionLineNumbers.width(lines(120)), DecisionLineNumbers.width(lines(99)))
    }

    func testALinesLeadingSpacesBecomeItsIndent() {
        XCTAssertEqual(DecisionWrappedLine.indent("  echo hi").columns, 2)
        XCTAssertEqual(DecisionWrappedLine.indent("  echo hi").rest, "echo hi")
        XCTAssertEqual(DecisionWrappedLine.indent("\techo").columns, 4)
        XCTAssertEqual(DecisionWrappedLine.indent("echo").columns, 0)
    }

    func testAWrappedLineKeepsClearOfTheNumbersAndTakesOneNumber() throws {
        let inner = EngineMetrics.windowWidth - 2 * EngineMetrics.bodyAcross
        let long = [CodeLine(number: 1, mark: .same, text: String(repeating: "x", count: 300), noted: false)]
        let short = [CodeLine(number: 1, mark: .same, text: "x", noted: false)]
        func host(_ lines: [CodeLine]) -> NSHostingView<some View> {
            let view = NSHostingView(rootView: DecisionCodeLines(lines: lines, palette: .light).frame(width: inner))
            view.appearance = NSAppearance(named: .aqua)
            view.frame = NSRect(origin: .zero, size: view.fittingSize)
            return view
        }
        let wrapped = host(long)
        let one = host(short)
        // The line wraps into rows, the panel keeping its width.
        XCTAssertEqual(wrapped.frame.width, inner)
        XCTAssertGreaterThan(wrapped.frame.height, 3 * one.frame.height - 2 * 24)
        // Below its first row, nothing is drawn in the numbers' column: the rows after the
        // first start where the line's text does.
        let bitmap = try Self.drawn(wrapped)
        let scale = CGFloat(bitmap.pixelsWide) / inner
        let column = EngineMetrics.factAcross
        let inset = NSColor(EnginePalette.light.inset).usingColorSpace(.sRGB) ?? .white
        var marks = 0
        for y in Int((12 + 24 + 2) * scale)..<Int((wrapped.frame.height - 12) * scale) {
            for x in Int(column * scale)..<Int((column + DecisionLineNumbers.least) * scale) {
                guard let pixel = bitmap.colorAt(x: x, y: y)?.usingColorSpace(.sRGB) else { continue }
                if abs(pixel.redComponent - inset.redComponent) > 0.03 || abs(pixel.blueComponent - inset.blueComponent) > 0.03 {
                    marks += 1
                }
            }
        }
        XCTAssertEqual(marks, 0)
        XCTAssertEqual(OffscreenRendererCount.windows(), 0)
    }

    /// `host` drawn as it stands.
    static func drawn(_ host: NSView) throws -> NSBitmapImageRep {
        host.layoutSubtreeIfNeeded()
        let bitmap = try XCTUnwrap(host.bitmapImageRepForCachingDisplay(in: host.bounds))
        host.cacheDisplay(in: host.bounds, to: bitmap)
        return bitmap
    }

    // MARK: Every surface's bound

    /// Asserts that `view`, hosted as a window hosts it, stops at the 800 bound with its body
    /// scrolling once, and that its footer's primary button, on the accent, is drawn in its last
    /// 70 points both at that height and at a lower screen's.
    func assertBounded<V: View>(_ view: V, _ name: String, file: StaticString = #filePath, line: UInt = #line) throws {
        let host = NSHostingView(rootView: view)
        host.appearance = NSAppearance(named: .aqua)
        let whole = host.fittingSize
        XCTAssertEqual(whole.height, EngineMetrics.windowMaxHeight, "\(name) holds more than its bound and stops there", file: file, line: line)
        for height in [whole.height, 480] {
            host.frame = NSRect(x: 0, y: 0, width: whole.width, height: height)
            host.layoutSubtreeIfNeeded()
            let bitmap = try XCTUnwrap(host.bitmapImageRepForCachingDisplay(in: host.bounds))
            host.cacheDisplay(in: host.bounds, to: bitmap)
            let accent = Self.pixels(of: EnginePalette.light.accent, in: bitmap, from: height - 70, to: height, height: height)
            XCTAssertGreaterThan(accent, 200, "\(name)'s footer shows at \(height)", file: file, line: line)
            let scrolls = Self.scrollViews(in: host).filter(\.hasVerticalScroller)
            XCTAssertEqual(scrolls.count, 1, "\(name) scrolls once at \(height)", file: file, line: line)
        }
        XCTAssertEqual(OffscreenRendererCount.windows(), 0, file: file, line: line)
    }

    /// The Secrets window with `count` rows; `longName` types a name far longer than a command file
    /// can name into the add row, with a long hint saying why.
    func secrets(_ count: Int, replacing: Bool, deleting: Bool, longName: Bool = false) -> SecretsWindowView {
        let base = secrets(count)
        return SecretsWindowView(
            title: base.title, subtitle: base.subtitle, rows: base.rows, empty: nil, note: base.note,
            replacing: replacing ? SecretFieldView(name: "service_4_token", fieldLabel: "New value", save: button("Save"), cancel: button("Cancel")) : nil,
            deleting: deleting ? WindowQuestionView(title: "Delete service_4_token?", message: Self.prose(200), confirm: button("Delete"), cancel: button("Cancel")) : nil,
            addRow: longName ? addRow(name: Self.token(90), hint: Self.prose(200), tone: .failure) : addRow(),
            stage: .deciding, refusal: nil, done: button("Done")
        )
    }

    func testTheSecretsWindowStopsAtItsBoundWithItsFooterInView() throws {
        let store = try store()
        try assertBounded(SecretsWindowScreen(window: secrets(40, replacing: false, deleting: false), store: store), "Secrets")
        try assertBounded(SecretsWindowScreen(window: secrets(40, replacing: true, deleting: false), store: store), "Secrets replacing")
        try assertBounded(SecretsWindowScreen(window: secrets(40, replacing: false, deleting: true), store: store), "Secrets deleting")
        try assertBounded(SecretsWindowScreen(window: secrets(40, replacing: false, deleting: false, longName: true), store: store), "Secrets with a long name")
    }

    /// The Schedules window with `count` rows, every third of a long title, in each state.
    func schedules(_ count: Int) -> SchedulesWindowView {
        SchedulesWindowView(
            title: "Schedules", subtitle: Self.prose(300), note: Self.prose(200), noteGlyph: .clock,
            rows: (0..<count).map { index in
                ScheduleRowView(
                    scheduleId: "s\(index)", title: index % 3 == 0 ? Self.prose(200) : "Routine \(index)",
                    line: [.words(text: "Weekdays at 9:00 \u{b7} ", tone: nil),
                           .words(text: "Waiting for your approval", tone: .attention)],
                    button: index % 3 == 2 ? nil : (index % 3 == 0 ? iconButton(.pause, "Pause") : iconButton(.resume, "Resume")),
                    edit: index % 3 == 2 ? nil : iconButton(.edit, "Edit timing"),
                    review: index % 3 == 2 ? button("Review") : nil
                )
            },
            empty: nil, pauseAll: button("Pause all"), pauseAllGlyph: .pause, stage: .deciding, refusal: nil,
            done: button("Done")
        )
    }

    func testTheSchedulesWindowStaysAtItsWidthAndStopsAtItsBound() throws {
        let store = try store()
        XCTAssertEqual(width(SchedulesWindowScreen(window: schedules(30), store: store)), EngineMetrics.windowWidth)
        try assertBounded(SchedulesWindowScreen(window: schedules(40), store: store), "Schedules")
        let base = schedules(40)
        let panel = ScheduleEditView(
            repeatLabel: "Repeat", kind: .daily, kindValue: "Daily", kinds: [],
            days: [], atLabel: "at", times: (0..<6).map { String(format: "%02d:00", $0 * 4) },
            timeLabel: "Time", everyLabel: "every", every: "", everyFieldLabel: "How many", unitValue: "hours",
            units: [], date: "", dateLabel: "YYYY-MM-DD", hint: Self.prose(120), refusal: Self.prose(200),
            review: button("Review"), cancel: button("Cancel"), save: button("Save"))
        var rows = base.rows
        rows[1] = ScheduleRowView(scheduleId: rows[1].scheduleId, title: rows[1].title, line: rows[1].line,
                                  button: nil, edit: nil, editor: panel)
        let editing = SchedulesWindowView(
            title: base.title, subtitle: base.subtitle, note: base.note, noteGlyph: base.noteGlyph, rows: rows, empty: nil,
            pauseAll: base.pauseAll, pauseAllGlyph: base.pauseAllGlyph, stage: base.stage, refusal: nil,
            done: base.done)
        XCTAssertEqual(width(SchedulesWindowScreen(window: editing, store: store)), EngineMetrics.windowWidth)
        try assertBounded(SchedulesWindowScreen(window: editing, store: store), "Schedules editing")
    }

    func testTheAddRowKeepsItsLineWithALongNameAndHint() throws {
        let store = try store()
        let window = secrets(3, replacing: false, deleting: false, longName: true)
        XCTAssertEqual(width(SecretsWindowScreen(window: window, store: store)), EngineMetrics.windowWidth)
    }

    /// The Commands window with `count` commands, `archived` of them archived.
    func commands(_ count: Int, archived: Int) -> CommandsWindowView {
        let switchOn = ButtonSwitchView(on: true, touchId: false, touchIdLabel: nil, toggle: .refresh, help: nil)
        return CommandsWindowView(
            title: "Commands", subtitle: Self.prose(200), commandColumn: "Command", raycastColumn: "Raycast",
            deckColumn: "Deck",
            // Three folders, the commands dealt among them, the second asking whether to remove it.
            folders: (0..<3).map { folder in
                FolderGroupView(
                    name: "Folder \(folder)", path: "~/Code/folder-\(folder)", fullPath: "/Users/example/Code/folder-\(folder)",
                    count: "\u{b7} \(count - archived) commands", showInFinder: button("Show in Finder"),
                    remove: button("Remove"),
                    removing: folder == 1
                        ? WindowQuestionView(title: "Remove the folder Folder 1?", message: Self.prose(160),
                                             confirm: button("Remove"), cancel: button("Cancel"))
                        : nil,
                    rows: (0..<(count - archived)).filter { $0 % 3 == folder }.map { index in
                        CommandRowView(
                            commandId: "c\(index)", title: index % 5 == 0 ? Self.prose(120) : "Command \(index)",
                            line: "Approved \u{b7} Weekdays at 7:00", attention: false, dimmed: false, raycast: switchOn, deck: switchOn,
                            review: nil, run: iconButton(.run, "Run now"), lifecycle: iconButton(.disable, "Disable"),
                            archive: iconButton(.archive, "Archive")
                        )
                    }
                )
            },
            archivedLabel: "Archived \u{b7} \(archived)",
            archived: (0..<archived).map { index in
                ArchivedRowView(commandId: "a\(index)", title: "Old command \(index)",
                                line: [.words(text: "Archived on Sep 12", tone: nil)],
                                fullPath: "/Users/example/Code/folder-\(index % 3)", restore: button("Restore"))
            },
            note: "A note.", addFolder: button("Add folder"), stage: .deciding, refusal: nil, done: button("Done")
        )
    }

    func testTheCommandsWindowStopsAtItsBoundWithAddFolderAndDoneInView() throws {
        let store = try store()
        let window = commands(60, archived: 20)
        try assertBounded(CommandsWindowScreen(window: window, store: store), "Commands")
        // The owner's twenty commands, eight archived, already reach the bound.
        try assertBounded(CommandsWindowScreen(window: commands(20, archived: 8), store: store), "Commands of twenty")
    }

    func testTheConnectionsWindowStopsAtItsBoundWithItsFooterInView() throws {
        let store = try store()
        let connections = ConnectionsWindowView(
            title: "Connections", subtitle: "Tools.",
            rows: (0..<30).map { index in
                ConnectionRowView(key: "client:prn\(index)", principalId: "prn\(index)", name: index % 4 == 0 ? Self.token(120) : "Agent \(index)",
                                  pill: "Connected", pillTone: .success, line: Self.prose(120), detail: nil,
                                  grants: [GrantLineView(label: "Sees scheduled runs", button: button("Withdraw"))],
                                  button: nil, disconnect: iconButton(.disconnect, "Disconnect"))
            },
            note: "A note.", refusal: nil, done: button("Done")
        )
        try assertBounded(ConnectionsWindowScreen(window: connections, store: store), "Connections")
    }

    func testTheResultWindowStopsAtItsBoundWithItsFooterInView() throws {
        let store = try store()
        let output = ResultOutputView(
            label: "Output", exit: "Exit code 0", size: "200 lines", folded: false,
            lines: (1...200).map { number in
                .line(number: UInt64(number), stderr: false, line: Line(segments: [.text(text: number % 20 == 0 ? Self.token(300) : "line \(number)")]), matched: false)
            },
            whole: nil, empty: nil, stderrLabel: "Error output"
        )
        let result = ResultWindowView(
            windowTitle: "Disk janitor", runId: "r1", chip: "Succeeded", chipTone: .success, running: false,
            line: [.words(text: "Today at 9:00", tone: nil)], title: "Disk janitor", summary: Self.prose(1000),
            outcome: nil, checksTitle: "Checks", checksCaption: nil,
            checks: (0..<20).map { ResultCheckView(name: "Check \($0)", ok: true) },
            output: output, didntStart: nil, files: [], links: [], runAgain: nil, review: nil,
            copyDetails: button("Copy details"), done: button("Done"), fixWith: nil, refusal: nil
        )
        try assertBounded(ResultWindowScreen(result: result, store: store), "Result")
    }

    /// A result whose output is folded, with `lines` lines once opened, or "No output" for none.
    func foldedResult(lines: Int) -> ResultWindowView {
        let output = ResultOutputView(
            label: "Output", exit: nil, size: "\(lines) lines", folded: true,
            lines: (0..<lines).map { number in
                .line(number: UInt64(number + 1), stderr: false, line: Line(segments: [.text(text: "line \(number + 1)")]), matched: false)
            },
            whole: nil, empty: lines == 0 ? "No output" : nil, stderrLabel: "Error output"
        )
        return ResultWindowView(
            windowTitle: "Result", runId: "r1", chip: "Finished", chipTone: .success, running: false,
            line: [.words(text: "8:30", tone: nil)], title: "Morning cleanup", summary: nil,
            outcome: nil, checksTitle: nil, checksCaption: nil, checks: [],
            output: output, didntStart: nil, files: [], links: [], runAgain: button("Run again"), review: nil,
            copyDetails: button("Copy details"), done: button("Done"), fixWith: nil, refusal: nil
        )
    }

    func testOpeningTheFoldedOutputGrowsTheResultUpToItsBound() throws {
        let store = try store()
        func height(_ result: ResultWindowView, open: Bool) -> CGFloat {
            NSHostingView(rootView: ResultWindowScreen(result: result, store: store, outputOpen: open)).fittingSize.height
        }
        for lines in [0, 10] {
            let folded = height(foldedResult(lines: lines), open: false)
            let opened = height(foldedResult(lines: lines), open: true)
            XCTAssertGreaterThan(opened, folded, "\(lines) lines: the opened output asks for more room")
            XCTAssertLessThan(opened, EngineMetrics.windowMaxHeight, "\(lines) lines: the window is as tall as its content")
        }
        // Past the bound, the opened output stops the window at 800 and its body scrolls once.
        XCTAssertLessThan(height(foldedResult(lines: 200), open: false), EngineMetrics.windowMaxHeight)
        try assertBounded(ResultWindowScreen(result: foldedResult(lines: 200), store: store, outputOpen: true), "Result with its output opened")
    }

    func testAWindowsHostSaysWhenItsContentsSizeChanges() {
        let host = EngineWindowHost(rootView: AnyView(Text("Output")))
        var changes = 0
        host.contentSizeChanged = { changes += 1 }
        host.invalidateIntrinsicContentSize()
        XCTAssertEqual(changes, 1)
        host.contentSizeChanged = nil
        host.invalidateIntrinsicContentSize()
        XCTAssertEqual(changes, 1, "a window let go of is fitted no more")
    }

    func testAWindowWhoseContentChangedSizeIsFittedOnceAtTheNextTurn() async {
        var fitted: [String] = []
        let refits = EngineWindowRefits { fitted.append($0) }
        refits.request("result")
        refits.request("result")
        refits.request("decisions")
        XCTAssertEqual(fitted, [], "never inside the update that reported the change")
        await nextTurn()
        XCTAssertEqual(fitted.sorted(), ["decisions", "result"])
        refits.request("result")
        await nextTurn()
        XCTAssertEqual(fitted.filter { $0 == "result" }.count, 2, "a later change is fitted again")
    }

    /// Waits until the main queue has run everything queued before this call.
    func nextTurn() async {
        await withCheckedContinuation { (done: CheckedContinuation<Void, Never>) in
            DispatchQueue.main.async { done.resume() }
        }
    }

    func testTheRecoveryAndReapprovalPagesStopAtTheBoundWithTheirFootersInView() throws {
        let store = try store()
        let area = PresenceArea(status: .ready, waitingTitle: "Waiting for Touch ID", waitingDetail: "Use Touch ID.")
        let recovery = RecoveryView(
            title: "Overcoil\u{2019}s records don\u{2019}t check out", intro: Self.prose(1500),
            stoppedTitle: "No new runs can start", stoppedLine: Self.prose(400),
            causeLabel: "What Overcoil found", cause: Self.prose(800),
            found: [.words(text: Self.prose(800), tone: nil)],
            storeLabel: "What it holds now", storeSummary: "folders, clients, commands, schedules",
            store: [RecoveryGroup(label: "Folders", entries: (0..<40).map { RecoveryEntry(name: "folder \($0)", detail: "/Users/person/\($0)") }, empty: "None")],
            choicesLabel: "How do you want to go on?",
            choices: [
                RecoveryChoice(resolution: "retrust", label: "Keep these records", detail: Self.prose(300), selected: true),
                RecoveryChoice(resolution: "reset", label: "Start over", detail: Self.prose(300), selected: false),
            ],
            choicesNote: nil, footnote: "Recover with Touch ID.", recoverLabel: "Recover", canRecover: true,
            cancelLabel: "Not now", stage: .choosing, presenceArea: area
        )
        let reapproval = ReapprovalView(
            title: "Approve unchanged commands again", subtitle: "Choose what to restore.", intro: Self.prose(300),
            commands: (0..<60).map { index in
                ReapprovalRow(commandId: "c\(index)", title: "Command \(index)", detail: "personal \u{b7} command-\(index).md",
                              checked: true, announcement: "Command \(index)")
            },
            approvalsLabel: "Review the exact approvals", approvals: [],
            note: "Approving doesn\u{2019}t test, sandbox or verify the code.", presenceReason: "One Touch ID covers them.",
            presenceFootnote: "macOS asks for Touch ID.", cancelLabel: "Cancel", approveLabel: "Approve 60 commands",
            canApprove: true, reviewLabel: "Review one by one instead", stage: .deciding, presenceArea: area
        )
        for (name, body, key) in [("Recovery", DecisionBody.recovery(recovery: recovery), DecisionPage.recovery),
                                  ("Re-approval", DecisionBody.reapproval(reapproval: reapproval), DecisionPage.reapproval)] {
            let page = DecisionPageView(
                key: key, announcement: name, asked: [], title: name, body: body, footer: "",
                dismiss: DecisionButton(label: "Not now", action: .refresh, touchId: false, touchIdLabel: nil, enabled: true),
                decide: DecisionButton(label: "Go on", action: .refresh, touchId: true, touchIdLabel: "Touch ID", enabled: true),
                refusal: nil, refused: nil, stage: .deciding, waiting: nil, note: nil
            )
            let window = DecisionWindowView(title: "Needs you", position: nil, previousLabel: "Previous", previous: nil,
                                            nextLabel: "Next", next: nil, page: page, close: .refresh)
            try assertBounded(DecisionWindowScreen(window: window, store: store), name)
        }
    }

    func testSetupStopsAtItsBoundWithItsFooterInView() throws {
        let store = try store()
        let forward = SetupButtonView(label: "Continue", touchId: false, enabled: true, action: .setupForward)
        let connect = SetupWindowView(
            page: .connect, stepLabel: "Step 2 of 4", stepper: [true, true, false, false],
            body: .connect(connect: SetupConnectView(
                heading: SetupHeadingView(title: "Connect your tools", line: Self.prose(300)),
                cards: (0..<30).map { index in
                    SetupToolCardView(name: "Tool \(index)", status: "Not connected", tone: .neutral, connected: false,
                                      progress: nil, detail: Self.prose(80),
                                      button: SetupButtonView(label: "Connect", touchId: true, enabled: true, action: .refresh))
                },
                notes: [Self.prose(300)],
                agentRuns: AgentRunsSwitchView(title: "Let agents run low-risk commands", detail: Self.prose(200), on: false, enabled: true, toggle: .refresh),
                agent: nil
            )),
            footer: SetupNavView(backLabel: "Back", back: .setupBack, forward: forward), activated: nil
        )
        try assertBounded(SetupWindowScreen(window: connect, store: store), "Setup's connect step")
        let folder = SetupWindowView(
            page: .folder, stepLabel: "Step 1 of 4", stepper: [true, false, false, false],
            body: .folder(folder: SetupFolderView(
                heading: SetupHeadingView(title: "Where should commands live?", line: Self.prose(2000)),
                name: Self.token(200), path: Self.token(400), state: nil, change: nil, example: nil, autoUpdate: nil,
                lowRisk: SetupCheckView(title: Self.token(120), line: Self.prose(300), note: Self.prose(300), checked: true, toggle: .toggleSetupLowRisk),
                stage: .editing,
                message: Self.prose(1500)
            )),
            footer: SetupNavView(backLabel: "Back", back: .setupBack, forward: forward), activated: nil
        )
        try assertBounded(SetupWindowScreen(window: folder, store: store), "Setup's folder step")
    }

    func testTheStopQuestionStopsAtItsBoundAndAShortOneStaysSmall() throws {
        let store = try store()
        let long = StopQuestionView(title: "Stop the running flows?", message: Self.prose(6000),
                                    finish: button("Let them finish"), stop: button("Stop them"), cancel: button("Cancel"))
        try assertBounded(StopQuestionScreen(question: long, store: store), "The stop question")
        let short = StopQuestionView(title: "Stop the running flows?", message: "Two flows are running.",
                                     finish: button("Let them finish"), stop: button("Stop them"), cancel: button("Cancel"))
        XCTAssertLessThan(NSHostingView(rootView: StopQuestionScreen(question: short, store: store)).fittingSize.height, 240)
    }

    // MARK: The menu's bound

    /// The menu with `waiting` Needs you rows, `running` runs and `recent` ended ones.
    func menu(waiting: Int, running: Int, recent: Int) -> MenuView {
        let item = { (label: String, detail: String?) in MenuItemRowView(label: label, detail: detail, action: .refresh) }
        return MenuView(
            icon: MenuIconView(running: running > 0, needsYou: waiting > 0, label: "Overcoil"),
            title: "Overcoil", wordmark: WordmarkView(strong: "Over", rest: "coil"),
            chip: nil, strayCopy: nil,
            needsYouLabel: waiting > 0 ? "Needs you \u{b7} \(waiting)" : nil,
            needsYou: (0..<waiting).map { index in
                WaitingPageView(page: .command(commandId: "c\(index)"), icon: .new, title: "Command \(index)",
                                words: "Proposed by Claude Code", open: .refresh)
            },
            runningLabel: running > 0 ? "Running" : nil,
            running: (0..<running).map { MenuRunView(runId: "r\($0)", title: "Run \($0)", elapsed: "1m 12s", steps: nil, open: .refresh) },
            recentLabel: recent > 0 ? "Recent" : nil,
            recent: (0..<recent).map { index in
                MenuRecentView(runId: "e\(index)", title: "Ended \(index)", word: "succeeded", tone: .success,
                               line: [.words(text: "9:00 \u{b7} \(Self.prose(200))", tone: nil)], open: .refresh)
            },
            commands: item("Commands", "12"), secrets: item("Secrets", "3"),
            connections: item("Connections", "2"), schedules: item("Schedules", "2 active \u{b7} 1 paused"),
            appearance: AppearanceSwitchView(label: "Appearance", options: [
                AppearanceOptionView(label: "Auto", selected: true, action: .refresh),
                AppearanceOptionView(label: "Light", selected: false, action: .refresh),
                AppearanceOptionView(label: "Dark", selected: false, action: .refresh),
            ]),
            openSettings: MenuItemRowView(label: "Settings", detail: nil, shortcut: "\u{2318},", action: .refresh),
            quit: MenuItemRowView(label: "Quit Overcoil", detail: nil, shortcut: "\u{2318}Q", action: .refresh)
        )
    }

    func testTheMenuStopsAtItsBoundWithItsHeadAndFootRowsInPlace() throws {
        let store = try store()
        // On the laptop's screen, never the Mac's own, whose height would move the bound.
        func drawn(_ menu: MenuView, screens: [CGRect]? = nil) throws -> (host: NSView, bitmap: NSBitmapImageRep) {
            let host = NSHostingView(rootView: EngineMenuScreen(menu: menu, store: store, screens: screens ?? [Self.laptop]))
            host.appearance = NSAppearance(named: .aqua)
            host.frame = NSRect(origin: .zero, size: host.fittingSize)
            return (host, try Self.drawn(host))
        }
        let tallest = EngineWindowPlacement.menuTallest(screens: [Self.laptop])
        XCTAssertLessThanOrEqual(tallest, EngineMetrics.menuMaxHeight)
        let crowded = try drawn(menu(waiting: 30, running: 5, recent: 5))
        let bare = try drawn(menu(waiting: 0, running: 0, recent: 0))
        XCTAssertEqual(crowded.host.frame.height, tallest, "the crowded menu stops at its bound")
        XCTAssertEqual(crowded.host.frame.width, EngineMetrics.menuWidth)
        let scrolls = Self.scrollViews(in: crowded.host).filter(\.hasVerticalScroller)
        XCTAssertEqual(scrolls.count, 1, "its sections scroll as one")
        XCTAssertTrue(Self.scrollViews(in: bare.host).isEmpty)
        // The head and the foot rows keep their whole height, as a menu with no sections draws
        // them, and the sections alone give way: the scroll is what is left, less the foot's rule.
        XCTAssertEqual(try XCTUnwrap(scrolls.first).frame.height + bare.host.frame.height + 1, crowded.host.frame.height, accuracy: 1)
        // A menu with room for its rows draws them whole.
        let few = try drawn(menu(waiting: 2, running: 1, recent: 3))
        XCTAssertLessThan(few.host.frame.height, tallest)
        XCTAssertTrue(Self.scrollViews(in: few.host).isEmpty)
        // A screen as short as a 1024 by 768 one with the Dock shown stops the same menu at the
        // lower bound it leaves, its sections scrolling.
        let short = CGRect(x: 0, y: 70, width: 1024, height: 673)
        let lower = EngineWindowPlacement.menuTallest(screens: [Self.laptop, short])
        XCTAssertLessThan(lower, few.host.frame.height)
        let fewOnShort = try drawn(menu(waiting: 2, running: 1, recent: 3), screens: [Self.laptop, short])
        XCTAssertEqual(fewOnShort.host.frame.height, lower, "the menu stops at the lowest screen's bound")
        XCTAssertEqual(Self.scrollViews(in: fewOnShort.host).filter(\.hasVerticalScroller).count, 1)
        XCTAssertEqual(OffscreenRendererCount.windows(), 0)
    }

    /// The menu bar's panel keeps the size the menu was first laid out at and grows only to the
    /// least its content needs. A Needs you that arrives after that, as it does when the app
    /// starts before the runtime answers, still gets its whole height: the menu needs as much at
    /// any height it is offered, so a stand-in for the panel that would rather keep its height
    /// grows to it, and the waiting row is drawn whole. A crowded menu needs its bound and no
    /// more, and a menu whose rows went shrinks back.
    func testAMenuThatGainsNeedsYouAfterItWasLaidOutGrowsToShowIt() throws {
        let store = try store()
        let bare = menu(waiting: 0, running: 0, recent: 0)
        let waiting = menu(waiting: 1, running: 0, recent: 0)
        let crowded = menu(waiting: 30, running: 5, recent: 5)
        let tallest = EngineWindowPlacement.menuTallest(screens: [Self.laptop])
        let whole = NSHostingView(rootView: EngineMenuScreen(menu: waiting, store: store, screens: [Self.laptop])).fittingSize.height

        let host = NSHostingView(rootView: EngineMenuScreen(menu: bare, store: store, screens: [Self.laptop]))
        host.translatesAutoresizingMaskIntoConstraints = false
        let panel = NSView()
        panel.addSubview(host)
        let kept = panel.heightAnchor.constraint(equalToConstant: host.fittingSize.height)
        kept.priority = .windowSizeStayPut
        NSLayoutConstraint.activate([
            host.topAnchor.constraint(equalTo: panel.topAnchor),
            host.bottomAnchor.constraint(equalTo: panel.bottomAnchor),
            host.leadingAnchor.constraint(equalTo: panel.leadingAnchor),
            host.trailingAnchor.constraint(equalTo: panel.trailingAnchor),
            kept,
        ])
        let before = panel.fittingSize.height
        XCTAssertLessThan(before, whole)

        host.rootView = EngineMenuScreen(menu: waiting, store: store, screens: [Self.laptop])
        panel.frame = NSRect(origin: .zero, size: panel.fittingSize)
        panel.layoutSubtreeIfNeeded()
        XCTAssertEqual(panel.frame.height, whole, accuracy: 0.5, "the panel grows to Needs you")
        XCTAssertTrue(Self.scrollViews(in: host).isEmpty, "the waiting row is drawn whole")

        let controller = NSHostingController(rootView: EngineMenuScreen(menu: waiting, store: store, screens: [Self.laptop]))
        for offered in [0, before, whole + 200] {
            XCTAssertEqual(controller.sizeThatFits(in: CGSize(width: EngineMetrics.menuWidth, height: offered)).height,
                           whole, accuracy: 0.5, "offered \(offered)")
        }
        let crowding = NSHostingController(rootView: EngineMenuScreen(menu: crowded, store: store, screens: [Self.laptop]))
        for offered in [0, before, tallest + 200] {
            XCTAssertEqual(crowding.sizeThatFits(in: CGSize(width: EngineMetrics.menuWidth, height: offered)).height,
                           tallest, accuracy: 0.5, "crowded, offered \(offered)")
        }

        host.rootView = EngineMenuScreen(menu: bare, store: store, screens: [Self.laptop])
        kept.constant = whole
        XCTAssertEqual(panel.fittingSize.height, before, accuracy: 0.5, "a menu whose rows went shrinks back")
        XCTAssertEqual(OffscreenRendererCount.windows(), 0)
    }

    // MARK: Setup's connect step

    /// A tool card on the connect step; `detail` adds the line under its status.
    func toolCard(_ name: String, status: String, detail: String? = nil) -> SetupToolCardView {
        SetupToolCardView(
            name: name, status: status, tone: .neutral, connected: false, progress: nil, detail: detail,
            button: SetupButtonView(label: "Connect", touchId: true, enabled: true, action: .refresh)
        )
    }

    /// The connect step's window with `cards`.
    func connectStep(_ cards: [SetupToolCardView]) -> SetupWindowView {
        SetupWindowView(
            page: .connect,
            stepLabel: "Step 2 of 4",
            stepper: [true, true, false, false],
            body: .connect(connect: SetupConnectView(
                heading: SetupHeadingView(title: "Connect your tools", line: "Each one connects in one press."),
                cards: cards,
                notes: [],
                agentRuns: AgentRunsSwitchView(title: "Let agents run low-risk commands", detail: "What it lets.", on: false, enabled: true, toggle: .refresh),
                agent: nil
            )),
            footer: SetupNavView(
                backLabel: "Back", back: .setupBack,
                forward: SetupButtonView(label: "Continue", touchId: false, enabled: true, action: .setupForward)
            ),
            activated: nil
        )
    }

    /// The connect step is as tall as its content whatever height its window offers it, so a
    /// window a little taller than the content neither spreads the cards' rows apart nor sets the
    /// title bar below the window's controls; and every card takes the tallest card's height,
    /// however long a status or a detail line is.
    @MainActor
    func testSetupsConnectStepIsAsTallAsItsContentAndItsCardsOneHeight() throws {
        let store = try store()
        let plain = (0..<4).map { toolCard("Tool \($0)", status: "Not connected") }
        let controller = NSHostingController(rootView: SetupWindowScreen(window: connectStep(plain), store: store))
        let ideal = controller.sizeThatFits(in: CGSize(width: EngineMetrics.setupWidth, height: CGFloat.infinity)).height
        for offered in [ideal, ideal + 60, ideal + 400] {
            XCTAssertEqual(controller.sizeThatFits(in: CGSize(width: EngineMetrics.setupWidth, height: offered)).height,
                           ideal, accuracy: 0.5, "offered \(offered)")
        }

        // Four plain cards are each 64 high in two rows 12 apart.
        let column = (EngineMetrics.setupWidth - 2 * EngineMetrics.setupAcross - SetupCardGrid.gap) / 2
        // Its own height: a card fills the height its grid gives it, so alone it is asked for its
        // ideal one.
        func height<V: View>(_ view: V, width: CGFloat) -> CGFloat {
            NSHostingController(rootView: view.fixedSize(horizontal: false, vertical: true))
                .sizeThatFits(in: CGSize(width: width, height: CGFloat.infinity)).height
        }
        func grid(_ cards: [SetupToolCardView]) -> CGFloat {
            height(SetupCardGrid(spacing: SetupCardGrid.gap) {
                ForEach(Array(cards.enumerated()), id: \.offset) { _, card in
                    SetupToolCard(card: card, palette: .dark, store: store)
                }
            }, width: 2 * column + SetupCardGrid.gap)
        }
        XCTAssertEqual(grid(plain), 2 * SetupToolCard.minHeight + SetupCardGrid.gap, accuracy: 0.5)

        // A status too long for its card stays on one line, so its card keeps the others' height.
        let long = toolCard("Stream Deck", status: String(repeating: "Connected \u{b7} no plugin ", count: 3))
        XCTAssertEqual(height(SetupToolCard(card: long, palette: .dark, store: store), width: column),
                       SetupToolCard.minHeight, accuracy: 0.5)

        // A card with a detail line is taller, and every card in the grid takes its height.
        let detailed = toolCard("Codex", status: "Not on this Mac", detail: "Your settings file keeps Overcoil from installing agents.")
        let tallest = height(SetupToolCard(card: detailed, palette: .dark, store: store), width: column)
        XCTAssertGreaterThan(tallest, SetupToolCard.minHeight)
        XCTAssertEqual(grid([plain[0], detailed, plain[1], plain[2]]), 2 * tallest + SetupCardGrid.gap, accuracy: 0.5)
        XCTAssertEqual(OffscreenRendererCount.windows(), 0)
    }

    // MARK: Fix with and the drag-in panel

    func testFixWithsMenuAndTheDragInPanelAreSmallByConstruction() throws {
        let store = try store()
        // Fix with lists at most the four targets fix-handoff.md names, then two rows.
        let targets = [(AgentHost.claudeCode, OpenIn.terminal), (.codex, .terminal), (.claudeCode, .app), (.codex, .app)]
        let rows = targets.map { FixWithTargetView(target: FixTarget(host: $0.0, openIn: $0.1), label: Self.prose(80), default: false, action: .refresh) }
        let fix = FixWithView(
            text: "", notePlaceholder: "", note: "", mainLabel: "Fix with", mainOpensMenu: true, mainAction: nil,
            mainHelp: nil, terminalsLabel: "Starts working right away", terminals: Array(rows.prefix(2)),
            appsLabel: "Opens with the fix ready to send", apps: Array(rows.suffix(2)), copyPrompt: "Copy fix prompt",
            copyPromptAction: .refresh, askEachTimeLabel: "Ask me each time", askEachTime: false, askEachTimeAction: .refresh,
            defaultLabel: "Default", menuOpened: .refresh, done: nil, handing: false
        )
        XCTAssertLessThan(NSHostingView(rootView: FixWithMenu(fix: fix, palette: .light) { _ in }).fittingSize.height, EngineMetrics.windowMaxHeight / 2)
        // The drag-in panel holds one title and one line of the core's.
        let helper = DiskAccessHelperView(title: "Drag Overcoil into the list", line: "Then turn it on.", itemLabel: "Overcoil",
                                          closeLabel: "Close", close: .refresh)
        let panel = DiskAccessHelperContent(helper: helper, icon: NSImage(size: NSSize(width: 44, height: 44)),
                                            item: URL(fileURLWithPath: "/Applications/Overcoil.app"), store: store)
        XCTAssertLessThan(NSHostingView(rootView: panel).fittingSize.height, 160)
        XCTAssertEqual(OffscreenRendererCount.windows(), 0)
    }

    // MARK: The window's frame

    static let laptop = CGRect(x: 0, y: 0, width: 1512, height: 949)
    static let external = CGRect(x: 897, y: 982, width: 1920, height: 1050)

    func assertInside(_ frame: CGRect, _ visible: CGRect, file: StaticString = #filePath, line: UInt = #line) {
        XCTAssertTrue(visible.contains(frame), "\(frame) lies inside \(visible)", file: file, line: line)
    }

    func testAWindowStopsAtEightHundredTheMenuAtSevenTwentyAndNeitherAtTheWholeScreen() {
        let roomy = CGRect(x: 0, y: 0, width: 1440, height: 900)
        let low = CGRect(x: 0, y: 0, width: 1280, height: 700)
        XCTAssertEqual(EngineWindowPlacement.tallest(visible: nil), 800)
        XCTAssertEqual(EngineWindowPlacement.tallest(visible: Self.laptop), 800)
        XCTAssertEqual(EngineWindowPlacement.tallest(visible: roomy), 800)
        XCTAssertEqual(EngineWindowPlacement.tallest(visible: low), 660)
        XCTAssertEqual(EngineWindowPlacement.menuTallest(screens: [roomy]), 720)
        XCTAssertEqual(EngineWindowPlacement.menuTallest(screens: [low]), 660)
        XCTAssertEqual(EngineWindowPlacement.menuTallest(screens: [Self.laptop, CGRect(x: 0, y: 0, width: 1024, height: 600)]), 560)
        XCTAssertEqual(EngineWindowPlacement.menuTallest(screens: []), 720)
    }

    /// A new window that would open over one of Overcoil's open windows cascades from it, the
    /// title bar's 40 right and down, so the two title bars, their controls and their edges never
    /// coincide; past another open window's corner it steps again, at the screen's edge it steps
    /// left and up instead, and a window over nothing still opens centred.
    func testANewWindowCascadesFromAnOpenOneItWouldCover() {
        let commands = EngineWindowPlacement.frame(content: CGSize(width: 640, height: 600), current: nil, visible: Self.laptop)
        let alone = EngineWindowPlacement.frame(content: CGSize(width: 560, height: 500), current: nil, visible: Self.laptop)
        XCTAssertEqual(alone.midX, Self.laptop.midX, "with nothing open it opens centred")

        let connections = EngineWindowPlacement.frame(
            content: CGSize(width: 560, height: 500), current: nil, visible: Self.laptop, others: [commands])
        XCTAssertEqual(connections.minX, commands.minX + 40)
        XCTAssertEqual(connections.maxY, commands.maxY - 40)
        assertInside(connections, Self.laptop)

        // A third steps past both corners.
        let third = EngineWindowPlacement.frame(
            content: CGSize(width: 560, height: 400), current: nil, visible: Self.laptop, others: [connections, commands])
        XCTAssertEqual(third.minX, connections.minX + 40)
        XCTAssertEqual(third.maxY, connections.maxY - 40)

        // An open window against the screen's right edge, where a step right has no room: the
        // step goes left and up.
        let corner = CGRect(x: Self.laptop.maxX - 600, y: 0, width: 600, height: 900)
        let beside = EngineWindowPlacement.frame(
            content: CGSize(width: 600, height: 700), current: nil, visible: Self.laptop, others: [corner])
        XCTAssertEqual(beside.minX, corner.minX - 40)
        XCTAssertEqual(beside.maxY, corner.maxY + 40)
        assertInside(beside, Self.laptop)

        // A window open elsewhere on the screen, which the centred frame doesn't cover, moves nothing.
        let aside = CGRect(x: 0, y: 0, width: 300, height: 200)
        XCTAssertEqual(
            EngineWindowPlacement.frame(content: CGSize(width: 560, height: 500), current: nil, visible: Self.laptop, others: [aside]),
            alone)
        // An open window keeps its place whatever else is open.
        XCTAssertEqual(
            EngineWindowPlacement.frame(content: commands.size, current: commands, visible: Self.laptop, others: [connections]),
            commands)
    }

    /// A window the person opens from another of Overcoil's windows opens on that window's
    /// screen, as setup's Connect on the laptop opens Needs you there even while the system ranks
    /// the larger display above it first; a window the core opens by itself, and one no press of
    /// the person's opened, opens on the screen they are working on.
    func testAWindowThePersonOpensFromAnotherOpensOnThatWindowsScreen() throws {
        XCTAssertEqual(EngineWindowPlacement.opening(.withKeyboard, origin: Self.laptop, main: Self.external), Self.laptop)
        XCTAssertEqual(EngineWindowPlacement.opening(.withKeyboard, origin: nil, main: Self.external), Self.external)
        XCTAssertEqual(EngineWindowPlacement.opening(.quietly, origin: Self.laptop, main: Self.external), Self.external)
        let screen = try XCTUnwrap(EngineWindowPlacement.opening(.withKeyboard, origin: Self.laptop, main: Self.external))
        assertInside(EngineWindowPlacement.frame(content: CGSize(width: 560, height: 700), current: nil, visible: screen), Self.laptop)
    }

    /// An action's window is that of the press or key AppKit is handling as the view sends it; an
    /// event the app handled before, as when a notification or a link sends an action later, or
    /// one that is no press, names no window.
    func testAnActionsWindowIsThatOfThePressBeingHandled() {
        let fresh = EngineActionOrigin.fresh
        XCTAssertTrue(EngineActionOrigin.isPress(.leftMouseUp, at: 100, now: 100.05))
        XCTAssertTrue(EngineActionOrigin.isPress(.keyDown, at: 100, now: 100))
        XCTAssertTrue(EngineActionOrigin.isPress(.rightMouseUp, at: 100, now: 100 + fresh))
        XCTAssertFalse(EngineActionOrigin.isPress(.leftMouseUp, at: 100, now: 100 + fresh + 0.1))
        XCTAssertFalse(EngineActionOrigin.isPress(.leftMouseUp, at: 101, now: 100))
        XCTAssertFalse(EngineActionOrigin.isPress(.mouseMoved, at: 100, now: 100))
        XCTAssertFalse(EngineActionOrigin.isPress(.appKitDefined, at: 100, now: 100))
        XCTAssertNil(EngineActionOrigin.window(of: nil))
    }

    /// A value with words beside it, as a schedule's timing with its missed-run policy, stays
    /// whole on its line where the row is too narrow for both, and the words beside it wrap
    /// instead; a value beside a badge, or with nothing beside it, keeps the usual wrapping.
    func testATimingStaysWholeAndItsNoteWrapsBesideIt() {
        let note = "a missed run runs once when Overcoil is back"
        func value(_ text: String, note: String?, noteTone: RowTone? = nil, code: Bool = false) -> FactValueView {
            FactValueView(text: text, note: note, noteTone: noteTone, marked: false, chip: false, code: code, tone: nil, action: nil)
        }
        XCTAssertFalse(EngineFactValue.keepsWhole(value("slack_token", note: "Saved", noteTone: .done, code: true)))
        XCTAssertFalse(EngineFactValue.keepsWhole(value("Mondays at 7:00", note: nil)))

        func fitted<V: View>(_ view: V, width: CGFloat) -> CGSize {
            NSHostingController(rootView: view).sizeThatFits(in: CGSize(width: width, height: .infinity))
        }
        // The walk's two: a weekly timing, and an interval's, each broken mid-phrase before.
        for timing in ["Mondays at 7:00", "Every 5 minutes"] {
            let schedule = value(timing, note: note)
            XCTAssertTrue(EngineFactValue.keepsWhole(schedule))
            let words = width(Text(timing).engineType(13, color: .primary).fixedSize())
            let line = fitted(Text(timing).engineType(13, color: .primary), width: 1000).height
            let noteWidth = width(Text(note).engineType(12, color: .primary).fixedSize())
            let noteLine = fitted(Text(note).engineType(12, color: .primary), width: 1000).height
            // Room for the whole timing and half the note: the row the walk found too narrow.
            let offered = (words + 8 + noteWidth / 2).rounded()
            let drawn = fitted(EngineFactValue(value: schedule, palette: .light, send: { _ in }), width: offered)
            XCTAssertLessThanOrEqual(drawn.width, offered + 0.5, "the value and its note fit the row")
            let wrapped = fitted(
                Text(note).engineType(12, color: .primary).multilineTextAlignment(.trailing),
                width: offered - words - 8
            ).height
            XCTAssertGreaterThan(wrapped, noteLine + 1, "the note takes more than one line")
            XCTAssertEqual(drawn.height, max(line, wrapped), accuracy: 1, "\(timing) keeps one line and the note wraps")
        }
    }

    /// A tooltip sits above its control, centred on it, and moves only as far as it must to stay
    /// inside its window: left at the window's right edge, right at its left, below the control
    /// where there is no room above.
    func testATooltipStaysInsideItsWindow() {
        let window = CGSize(width: 640, height: 500)
        let size = CGSize(width: 290, height: 26)
        // Run near the row's end, at the window's right edge.
        let run = CGRect(x: 588, y: 200, width: 28, height: 28)
        let atRight = EngineTooltipPlacement.origin(anchor: run, size: size, bounds: window)
        XCTAssertEqual(atRight, CGPoint(x: 640 - 8 - 290, y: 200 - 4 - 26))
        let roomy = CGRect(x: 300, y: 200, width: 28, height: 28)
        XCTAssertEqual(EngineTooltipPlacement.origin(anchor: roomy, size: size, bounds: window).x, 314 - 145)
        let atLeft = CGRect(x: 4, y: 200, width: 28, height: 28)
        XCTAssertEqual(EngineTooltipPlacement.origin(anchor: atLeft, size: size, bounds: window).x, 8)
        let atTop = CGRect(x: 300, y: 10, width: 28, height: 28)
        XCTAssertEqual(EngineTooltipPlacement.origin(anchor: atTop, size: size, bounds: window).y, 10 + 28 + 4)
        let atBottom = CGRect(x: 300, y: 4, width: 28, height: 490)
        XCTAssertEqual(EngineTooltipPlacement.origin(anchor: atBottom, size: size, bounds: window).y, 500 - 8 - 26)
        XCTAssertEqual(EngineTooltipPlacement.widest(in: window), 624)
        for anchor in [run, roomy, atLeft, atTop, atBottom] {
            let origin = EngineTooltipPlacement.origin(anchor: anchor, size: size, bounds: window)
            XCTAssertTrue(
                CGRect(origin: .zero, size: window).insetBy(dx: 8, dy: 8).contains(CGRect(origin: origin, size: size)),
                "the tooltip for \(anchor) lies inside the window")
        }
    }

    func testAWindowTallerThanTheScreenStopsInsideIt() {
        let frame = EngineWindowPlacement.frame(content: CGSize(width: 640, height: 1629), current: nil, visible: Self.laptop)
        XCTAssertEqual(frame.size, CGSize(width: 640, height: 800))
        assertInside(frame, Self.laptop)
        // Centred across, a quarter of the room above it.
        XCTAssertEqual(frame.midX, Self.laptop.midX)
        XCTAssertEqual(Self.laptop.maxY - frame.maxY, ((949 - 800) / 4 as CGFloat).rounded(.down), accuracy: 1)
        // An open window as tall as the screen once was shrinks to the bound inside it.
        let open = EngineWindowPlacement.frame(content: CGSize(width: 640, height: 1629), current: CGRect(x: 436, y: -100, width: 640, height: 1050), visible: Self.laptop)
        XCTAssertEqual(open.height, 800)
        assertInside(open, Self.laptop)
    }

    func testAWindowGrowingNearTheBottomMovesUp() {
        let current = CGRect(x: 100, y: 40, width: 560, height: 200)
        // It keeps its top while it has room.
        let small = EngineWindowPlacement.frame(content: CGSize(width: 560, height: 230), current: current, visible: Self.laptop)
        XCTAssertEqual(small, CGRect(x: 100, y: 10, width: 560, height: 230))
        // Grown past the bottom, it moves up as far as it must.
        let grown = EngineWindowPlacement.frame(content: CGSize(width: 560, height: 900), current: current, visible: Self.laptop)
        XCTAssertEqual(grown, CGRect(x: 100, y: 0, width: 560, height: 800))
        assertInside(grown, Self.laptop)
        // Shrinking keeps the top.
        let shrunk = EngineWindowPlacement.frame(content: CGSize(width: 560, height: 120), current: current, visible: Self.laptop)
        XCTAssertEqual(shrunk.maxY, current.maxY)
        // A window dragged past the top or a side comes back inside.
        let dragged = EngineWindowPlacement.frame(content: CGSize(width: 560, height: 300), current: CGRect(x: 1400, y: 900, width: 560, height: 300), visible: Self.laptop)
        assertInside(dragged, Self.laptop)
        XCTAssertEqual(dragged.maxX, Self.laptop.maxX)
    }

    func testASmallScreenKeepsItsMargins() {
        let small = CGRect(x: 0, y: 0, width: 1024, height: 560)
        let frame = EngineWindowPlacement.frame(content: CGSize(width: 720, height: 1000), current: nil, visible: small)
        XCTAssertEqual(frame, CGRect(x: 152, y: 20, width: 720, height: 520))
        assertInside(frame.insetBy(dx: 0, dy: EngineMetrics.screenMargin), small)
    }

    func testAWindowOnASecondScreenStaysOnIt() {
        let new = EngineWindowPlacement.frame(content: CGSize(width: 640, height: 1629), current: nil, visible: Self.external)
        XCTAssertEqual(new.height, 800)
        assertInside(new, Self.external)
        XCTAssertEqual(new.midX, Self.external.midX)
        // An open window near the second screen's bottom keeps its top, or moves up onto it.
        let open = CGRect(x: 1000, y: 1000, width: 640, height: 300)
        let grown = EngineWindowPlacement.frame(content: CGSize(width: 640, height: 600), current: open, visible: Self.external)
        XCTAssertEqual(grown, CGRect(x: 1000, y: 982, width: 640, height: 600))
        assertInside(grown, Self.external)
    }
}
