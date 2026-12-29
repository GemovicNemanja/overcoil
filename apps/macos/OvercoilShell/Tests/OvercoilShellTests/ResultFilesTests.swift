// The files and links of a run's result (spec/design/core-screens.md, run result): a text file's
// panel wraps its whole text with nothing scrolling, shows it as the characters it holds, and has
// Open in its heading; a card with no folder is as tall as its tile, so its name is centred
// beside it; a link's card is a file's card. Everything is laid out offscreen with no window.

import AppKit
import OvercoilCore
@testable import OvercoilShell
import SwiftUI
import XCTest

@MainActor
final class ResultFilesTests: ShellTestCase {
    static let inner = EngineMetrics.windowWidth - 2 * EngineMetrics.bodyAcross

    func store() throws -> ShellStore {
        let support = FileManager.default.temporaryDirectory
            .appendingPathComponent("overcoil-result-files-\(getpid())-\(UUID().uuidString)")
        let application = try Application.open(support: support.path, uid: getuid())
        return ShellStore(application: application, effects: RecordingEffects())
    }

    func laidOut<V: View>(_ view: V) -> NSHostingView<some View> {
        let host = NSHostingView(rootView: view.engineCanvas(width: Self.inner))
        host.frame = NSRect(origin: .zero, size: host.fittingSize)
        host.layoutSubtreeIfNeeded()
        return host
    }

    func file(_ name: String, folder: String = "", text: String? = nil) -> ResultFileView {
        ResultFileView(name: name, folder: folder, openLabel: "Open", open: .openPath(path: "/tmp/\(name)"), text: text)
    }

    func height(_ file: ResultFileView, _ palette: EnginePalette = .light) throws -> CGFloat {
        laidOut(ResultFile(file: file, palette: palette, store: try store())).fittingSize.height
    }

    /// The heading is Open's 32 with 10 above and below inside the border and
    /// its rule below; the text is 16 below
    /// its rule and 16 above the panel's end, each line 1.6 times its 13.
    func testATextFilesPanelHasTheDesignsMeasures() throws {
        let line = 13 * EngineLeading.relaxed
        let heading: CGFloat = 1 + 10 + 32 + 10 + 1
        for palette in [EnginePalette.light, .dark] {
            // The hosting view's fitting height is whole points, rounded up.
            let one = try height(file("message.md", text: "one"), palette)
            XCTAssertEqual(one, (heading + 16 + line + 16 + 1).rounded(.up))
            // A blank line and a line break keep their rows.
            let four = try height(file("message.md", text: "one\n\nthree\nfour"), palette)
            XCTAssertEqual(four - one, 3 * line, accuracy: 1)
        }
    }

    func testATextFileWrapsAndNeverScrolls() throws {
        let long = String(repeating: "segment_", count: 60) + "\n" + String(repeating: "a word ", count: 200)
        let host = laidOut(ResultFile(file: file("message.md", text: long), palette: .light, store: try store()))
        XCTAssertEqual(host.fittingSize.width, Self.inner)
        XCTAssertTrue(LongContentTests.scrollViews(in: host).isEmpty)
        XCTAssertGreaterThan(host.fittingSize.height, try height(file("message.md", text: "a\nb")) + 100)
    }

    /// Markdown in the file is the characters it holds: were it read as markup, the marks and the
    /// address would go and the text would take one row.
    func testAFilesTextIsNeverReadAsMarkdown() throws {
        let address = "https://example.com/" + String(repeating: "path/", count: 40)
        XCTAssertGreaterThan(try height(file("m.md", text: "[one](\(address))")), try height(file("m.md", text: "one")) + 20)
    }

    func testACardWithNoFolderIsAsTallAsItsTile() throws {
        // The tile's 32 with 14 above and below inside the border.
        XCTAssertEqual(try height(file("chart.png")), 32 + 2 * 15)
        XCTAssertGreaterThan(try height(file("chart.png", folder: "charts")), 32 + 2 * 15)
    }

    /// A step's row is a check's row, 19 high and 12 apart, with its summary on a line of its own,
    /// and a long summary wraps inside the panel.
    func testAFlowsStepsAreRowsInAPanel() throws {
        func step(_ summary: String?, open: Action? = nil) -> ResultStepView {
            self.step(.done, "Finished", summary: summary, open: open)
        }
        func height(_ steps: [ResultStepView]) -> CGFloat {
            let host = laidOut(ResultSteps(title: "Steps", steps: steps, palette: .dark) { _ in })
            XCTAssertEqual(host.fittingSize.width, Self.inner)
            return host.fittingSize.height
        }
        let line = 13 * EngineLeading.standard
        let other = self.step(.done, "Finished", name: "other")
        let one = height([step(nil)])
        XCTAssertEqual(height([step(nil, open: .refresh)]), one, "a step that opens takes no more room")
        XCTAssertEqual(height([step(nil), other]) - one, line + EngineMetrics.factGap, accuracy: 1)
        XCTAssertEqual(height([step("Freed 2 GB.")]) - one, line + 2, accuracy: 1)
        XCTAssertGreaterThan(height([step(LongContentTests.prose(400))]) - one, 4 * line)
    }

    func step(_ mark: StepLineMark, _ state: String, name: String = "caches", summary: String? = nil, open: Action? = nil) -> ResultStepView {
        ResultStepView(step: name, title: "Clear old caches", state: state, phase: state, mark: mark, summary: summary, open: open)
    }

    /// A row takes the same room whatever its step does, so none moves as a step begins and
    /// settles; only a summary makes one grow.
    func testAStepsRowKeepsItsHeightAsTheStepGoesOn() {
        let rows = [
            step(.ahead, "Not started"), step(.running, "Waiting to start"), step(.running, "Running · 6s", open: .refresh),
            step(.running, "Running · 1h 12m", open: .refresh), step(.running, "Stopping"), step(.done, "Finished", open: .refresh),
            step(.failed, "Failed", open: .refresh), step(.stopped, "Skipped, nothing to do"),
        ]
        for palette in [EnginePalette.light, .dark] {
            let heights = rows.map { laidOut(ResultSteps(title: "Steps", progress: "1 of 4 done", steps: [$0], palette: palette) { _ in }).fittingSize.height }
            XCTAssertEqual(Set(heights).count, 1, "\(heights)")
            let ended = laidOut(ResultSteps(title: "Steps", steps: [rows[0]], palette: palette) { _ in }).fittingSize.height
            XCTAssertEqual(ended, heights[0], "the count goes with no jump")
        }
    }

    /// A running step's latest line takes one line however long it is, and its age is never cut:
    /// a long line's row ends in the same ink as a short one's.
    func testALatestLineIsOneLineWithItsAgeWhole() throws {
        func row(_ latest: String?, _ age: String? = nil) -> NSHostingView<some View> {
            let step = ResultStepView(step: "fix", title: "Fix", state: "Running · 6s", phase: "Running", mark: .stopped, summary: nil, latest: latest, latestAge: age, open: nil)
            return laidOut(ResultStepRow(step: step, palette: .light, send: { _ in }))
        }
        let none = row(nil).fittingSize.height
        let short = row("Stage 4", " · 3 min ago"), long = row(LongContentTests.prose(400), " · 3 min ago")
        XCTAssertEqual(short.fittingSize.height, long.fittingSize.height)
        XCTAssertEqual(short.fittingSize.height - none, 12 * EngineLeading.standard + 2, accuracy: 1)
        XCTAssertEqual(long.fittingSize.width, Self.inner)
        /// The columns of ink from the end of the second line back, 40 points of it.
        func tail(_ host: NSView) throws -> [Bool] {
            let bitmap = try XCTUnwrap(host.bitmapImageRepForCachingDisplay(in: host.bounds))
            host.cacheDisplay(in: host.bounds, to: bitmap)
            let scale = CGFloat(bitmap.pixelsWide) / host.bounds.width
            let rows = Int(22 * scale)..<bitmap.pixelsHigh
            let ink = (0..<Int((host.bounds.width - 30) * scale)).map { x in
                rows.contains { (bitmap.colorAt(x: x, y: $0)?.alphaComponent ?? 0) > 0.5 }
            }
            let end = try XCTUnwrap(ink.lastIndex(of: true))
            return Array(ink[(end - Int(40 * scale))...end])
        }
        let ends = (try tail(short), try tail(long))
        let same = zip(ends.0, ends.1).filter { $0 == $1 }.count
        XCTAssertGreaterThan(Double(same) / Double(ends.0.count), 0.85, "both end in the age")
    }

    /// The title's ink says where the step is: strong while it runs, quiet before it.
    func testAStepsTitleInk() {
        for palette in [EnginePalette.light, .dark] {
            XCTAssertEqual(ResultStepRow.titleInk(.running, palette), palette.ink)
            XCTAssertEqual(ResultStepRow.titleInk(.ahead, palette), palette.muted)
            XCTAssertEqual(ResultStepRow.titleInk(.done, palette), palette.body)
        }
    }

    /// A result as the core gives one, with `back` over its chip and `output` as its output.
    func result(back: ResultBackView? = nil, output: ResultOutputView? = nil) -> ResultWindowView {
        let button = WindowButtonView(label: "Done", action: .refresh, touchId: false, touchIdLabel: nil, off: false)
        return ResultWindowView(
            windowTitle: "Result", runId: "r1", back: back, chip: "Failed", chipTone: .failure, running: false,
            line: [.words(text: "9:00", tone: nil)], title: "Prune worktrees", summary: nil,
            outcome: nil, checksTitle: nil, checksCaption: nil, checks: [], output: output, didntStart: nil,
            files: [], links: [], runAgain: nil, review: nil, copyDetails: button, done: button, fixWith: nil, refusal: nil
        )
    }

    /// The back row is a 12 point line, 8 over the chip, only while the core gives one; a long
    /// title wraps inside the window.
    func testTheBackRowSitsOverTheChip() throws {
        func height(_ title: String?) throws -> CGFloat {
            let back = title.map { ResultBackView(label: $0, accessibilityLabel: "Back to \($0)", action: .refresh) }
            let host = NSHostingView(rootView: ResultWindowScreen(result: result(back: back), store: try store()))
            XCTAssertEqual(host.fittingSize.width, EngineMetrics.windowWidth)
            return host.fittingSize.height
        }
        let row = 12 * EngineLeading.standard + 8
        XCTAssertEqual(try height("Daily morning cleanup") - height(nil), row, accuracy: 1)
        XCTAssertGreaterThan(try height(LongContentTests.prose(300)), try height(nil) + 2 * row)
    }

    /// The panel of a failure that printed nothing has one line where output's lines go.
    func testASilentFailuresPanelHasOneLine() throws {
        func height(_ lines: [OutputEntry], empty: String?) -> CGFloat {
            let output = ResultOutputView(label: "Output", exit: "Exit code 1", size: "0 lines", folded: false,
                                          lines: lines, fold: nil, empty: empty, stderrLabel: "[stderr]")
            return laidOut(ResultOutputBox(output: output, palette: .dark) { _ in }).fittingSize.height
        }
        let line = OutputEntry.line(number: 1, stderr: false, line: Line(segments: [.text(text: "one")]), matched: false)
        XCTAssertEqual(height([], empty: "It printed nothing."), height([line], empty: nil), accuracy: 1)
    }

    func testALinksCardIsAFilesCard() throws {
        let link = LinkButtonView(
            label: "Pull request 100", host: "code.example.com", url: "https://code.example.com/100",
            accessibilityLabel: "Pull request 100, opens code.example.com", openLabel: "Open",
            open: .openLink(url: "https://code.example.com/100"), copyLabel: "Copy link", copy: .refresh
        )
        for palette in [EnginePalette.light, .dark] {
            let card = laidOut(ResultLinkCard(link: link, palette: palette, store: try store()))
            XCTAssertEqual(card.fittingSize.width, Self.inner)
            XCTAssertEqual(card.fittingSize.height, try height(file("100", folder: "code.example.com"), palette))
        }
    }
}
