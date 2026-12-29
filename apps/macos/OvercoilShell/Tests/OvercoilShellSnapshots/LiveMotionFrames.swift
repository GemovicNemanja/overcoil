// A window's motion as it runs, for a person to look at: a window's content hosted in a window
// that is never ordered in, so the window server lists none and nothing shows on the screen, but
// SwiftUI runs its own transitions in it on its own clock. Its frame fits its content as the
// follower fits a window (`EngineWindowFollower`), with the follower's own decisions: a window
// opening, or one the hosting view's constraints already took to its new size, as they take a
// shrinking one, is put there at once; a growing one resizes on the system's animated resize.
// AppKit runs that animation only for a window on the screen, and puts one that isn't at its new
// frame at once, so here the harness steps the frame itself, over the system's duration for the
// resize (`animationResizeTime`) on an ease in and out: the steps are the harness's, not
// AppKit's. Such a window takes no press, so each change is the
// core's next state, which changes the same views on the same animation as a press would. The
// motion runs slower while it is drawn (`slowed`), and the frames are laid at 60 a second of its
// own time, on a canvas the window's top edge stays still on, into
// `apps/macos/build/motion/<clip>-<light|dark>/`, beside the drawn ones (`MotionFrameTests`).

import AppKit
import ImageIO
import OvercoilCore
@testable import OvercoilShell
import SwiftUI
import UniformTypeIdentifiers
import XCTest

@MainActor
final class LiveMotionFrameTests: XCTestCase {
    override class func setUp() {
        super.setUp()
        EngineFont.register(directory: SnapshotTests.fonts)
    }

    /// How many times slower the motion runs while drawn: a drawing of a window mid-fade takes
    /// up to a fifth of a second, longer than many frames of the motion, so the motion slows and
    /// each drawing's time is divided back. The app's pace and every curve stay as they are.
    static let slowed: Double = 12

    override func setUp() {
        super.setUp()
        EngineMotion.slowed = Self.slowed
    }

    override func tearDown() {
        EngineMotion.slowed = 1
        ShellClock.pinned = nil
        super.tearDown()
    }

    /// One window of a surface, its frame fitting its content as the app's does.
    @MainActor
    final class LiveWindow {
        let window: NSWindow
        let host: EngineWindowHost
        /// A screen's visible frame larger than any window here, so none is moved by its edge.
        let visible = CGRect(x: 0, y: 0, width: 1800, height: 1400)
        private var shots: [(time: TimeInterval, image: CGImage, frame: CGRect)] = []
        private var start: TimeInterval?
        /// The animated resize under way, stepped by `step()` in place of AppKit's.
        private var resize: (from: CGRect, to: CGRect, start: TimeInterval, duration: TimeInterval)?
        /// How many animated resizes the fits asked for.
        private(set) var animatedResizes = 0

        init(surface key: String, content: AnyView, appearance: NSAppearance.Name) throws {
            let surface = try XCTUnwrap(EngineSurface.all.first { $0.key == key })
            host = EngineWindowHost(rootView: EngineWindowFollower.hosted(content))
            host.safeAreaRegions = []
            let window = EngineWindowFollower.window(for: surface, host: host, title: "", deferred: true)
            window.appearance = NSAppearance(named: appearance)
            self.window = window
            fit(isNew: true)
            host.contentSizeChanged = { [weak self] in
                DispatchQueue.main.async { self?.fit(isNew: false) }
            }
        }

        /// The follower's fit: as tall as the content, its top edge kept, on the follower's own
        /// decisions, for a window that stands for one on the screen.
        func fit(isNew: Bool) {
            let content = window.frameRect(forContentRect: NSRect(origin: .zero, size: host.fittingSize)).size
            let frame = EngineWindowPlacement.frame(content: content, current: isNew ? nil : window.frame, visible: visible)
            guard EngineWindowFollower.resizes(isNew: isNew, current: window.frame.size, fitted: frame.size,
                                               resizingTo: resize?.to.size) else { return }
            if EngineWindowFollower.animatesResize(isNew: isNew, onScreen: true, liveResize: false, reduceMotion: false,
                                                   from: window.frame.size, to: frame.size) {
                animatedResizes += 1
                resize = (window.frame, frame, CACurrentMediaTime(),
                          window.animationResizeTime(frame) * LiveMotionFrameTests.slowed)
            } else {
                resize = nil
                window.setFrame(frame, display: true)
            }
        }

        /// The animated resize's frame at this moment, on an ease in and out, its top edge kept.
        private func step() {
            guard let resize else { return }
            let t = min(1, max(0, (CACurrentMediaTime() - resize.start) / max(resize.duration, 0.001)))
            let eased = t < 0.5 ? 2 * t * t : 1 - pow(-2 * t + 2, 2) / 2
            let height = resize.from.height + (resize.to.height - resize.from.height) * eased
            let width = resize.from.width + (resize.to.width - resize.from.width) * eased
            window.setFrame(CGRect(x: resize.to.minX, y: resize.to.maxY - height, width: width, height: height), display: true)
            if t >= 1 { self.resize = nil }
        }

        /// Shows `content` as a new snapshot would: published to the window's root, then fitted.
        func show(_ content: AnyView) {
            host.show(EngineWindowFollower.hosted(content))
            fit(isNew: false)
        }

        /// Lets the window run for `seconds` of the motion's own time, taking a frame each time
        /// it can, each at its time in the motion's own time.
        func record(_ seconds: TimeInterval) {
            let until = CACurrentMediaTime() + seconds * LiveMotionFrameTests.slowed
            repeat {
                RunLoop.main.run(until: Date(timeIntervalSinceNow: 1 / 240))
                step()
                let now = CACurrentMediaTime()
                if start == nil { start = now }
                let time = (now - (start ?? now)) / LiveMotionFrameTests.slowed
                // Twice the clip's rate is enough to lay each frame from the drawing nearest it.
                if let last = shots.last, time - last.time < 1 / (2 * MotionFrameTests.rate) { continue }
                host.layoutSubtreeIfNeeded()
                guard let bitmap = host.bitmapImageRepForCachingDisplay(in: host.bounds) else { continue }
                host.cacheDisplay(in: host.bounds, to: bitmap)
                guard let image = bitmap.cgImage else { continue }
                shots.append((time, image, window.frame))
            } while CACurrentMediaTime() < until
        }

        /// The frames laid at 60 a second on one canvas, the window drawn at its top edge with its
        /// rounded corners and shadow over a plain backdrop.
        func write(_ name: String, dark: Bool) throws {
            let folder = MotionFrameTests.output.appendingPathComponent(name)
            try? FileManager.default.removeItem(at: folder)
            try FileManager.default.createDirectory(at: folder, withIntermediateDirectories: true)
            let last = try XCTUnwrap(shots.last)
            let pad: CGFloat = 40, scale: CGFloat = 2
            let width = (shots.map(\.frame.width).max() ?? 0) + 2 * pad
            let height = (shots.map(\.frame.height).max() ?? 0) + 2 * pad
            let count = Int((last.time * MotionFrameTests.rate).rounded(.down)) + 1
            var index = 0
            for frame in 0..<count {
                let time = Double(frame) / MotionFrameTests.rate
                while index + 1 < shots.count, shots[index + 1].time <= time { index += 1 }
                let shot = shots[index]
                let space = CGColorSpace(name: CGColorSpace.sRGB)
                guard let space, let context = CGContext(
                    data: nil, width: Int(width * scale), height: Int(height * scale), bitsPerComponent: 8,
                    bytesPerRow: 0, space: space, bitmapInfo: CGImageAlphaInfo.premultipliedLast.rawValue)
                else { throw OffscreenRenderer.Failure.noBitmap(CGSize(width: width, height: height)) }
                context.scaleBy(x: scale, y: scale)
                context.setFillColor(dark ? CGColor(red: 0.16, green: 0.17, blue: 0.2, alpha: 1)
                                          : CGColor(red: 0.78, green: 0.8, blue: 0.84, alpha: 1))
                context.fill(CGRect(x: 0, y: 0, width: width, height: height))
                let rect = CGRect(x: pad, y: height - pad - shot.frame.height, width: shot.frame.width, height: shot.frame.height)
                let shape = CGPath(roundedRect: rect, cornerWidth: 10, cornerHeight: 10, transform: nil)
                context.saveGState()
                context.setShadow(offset: CGSize(width: 0, height: -8), blur: 24, color: CGColor(gray: 0, alpha: 0.3))
                context.addPath(shape)
                context.setFillColor(CGColor(gray: dark ? 0.1 : 1, alpha: 1))
                context.fillPath()
                context.restoreGState()
                context.saveGState()
                context.addPath(shape)
                context.clip()
                context.draw(shot.image, in: rect)
                context.restoreGState()
                guard let image = context.makeImage() else { throw OffscreenRenderer.Failure.noPNG }
                let url = folder.appendingPathComponent(String(format: "frame-%03d.png", frame)) as CFURL
                guard let destination = CGImageDestinationCreateWithURL(url, UTType.png.identifier as CFString, 1, nil)
                else { throw OffscreenRenderer.Failure.noPNG }
                CGImageDestinationAddImage(destination, image, nil)
                XCTAssertTrue(CGImageDestinationFinalize(destination))
            }
        }

        /// The window's heights as the frames saw them.
        var heights: [CGFloat] { shots.map(\.frame.height) }
    }

    static func each(_ body: (String, NSAppearance.Name, Bool) throws -> Void) throws {
        for (name, appearance, dark) in [("light", NSAppearance.Name.aqua, false), ("dark", .darkAqua, true)] {
            try body(name, appearance, dark)
            XCTAssertEqual(OffscreenRenderer.windowCount(), 0, "the window was never on the screen")
        }
    }

    /// The heights from the frame at `mark` on took `from` and then `to`, and none between: the
    /// window snapped.
    static func assertSnapped(_ heights: ArraySlice<CGFloat>, from: CGFloat, to: CGFloat, file: StaticString = #filePath, line: UInt = #line) {
        let others = heights.filter { abs($0 - from) > 0.5 && abs($0 - to) > 0.5 }
        XCTAssertTrue(others.isEmpty, "the window takes no height between \(from) and \(to): \(Set(others))", file: file, line: line)
    }

    /// The heights grew from `from` to `to` through heights between, never back down: the
    /// window grew on one animated resize.
    static func assertGrew(_ heights: ArraySlice<CGFloat>, from: CGFloat, to: CGFloat, file: StaticString = #filePath, line: UInt = #line) {
        XCTAssertEqual(heights.first ?? 0, from, accuracy: 0.5, file: file, line: line)
        XCTAssertEqual(heights.last ?? 0, to, accuracy: 0.5, file: file, line: line)
        XCTAssertTrue(zip(heights, heights.dropFirst()).allSatisfy { $1 >= $0 - 0.5 }, "never back down: \(Array(heights))", file: file, line: line)
        XCTAssertGreaterThan(heights.filter { $0 > from + 0.5 && $0 < to - 0.5 }.count, 3, "through heights between", file: file, line: line)
    }

    // MARK: Clips

    /// A result's folded output opening: the window grows to the box's height on the system's
    /// resize and the box fades in where the panel was on `reveal`. A window that isn't on the screen takes no press, so the open is
    /// the core's: the same output unfolded, which changes the same views on the same animation
    /// as the person's press (`ResultWindowScreen.boxShown(_:open:)`).
    func testOutputExpands() throws {
        let names = ["engine-result-failure", "long-result-failure", "engine-result-success"]
        let found = try names.lazy.compactMap { name -> (String, ResultWindowView)? in
            guard let result = try SnapshotTests.state(named: name).resultWindow, result.output?.folded == true else { return nil }
            return (name, result)
        }.first
        let (name, result) = try XCTUnwrap(found, "a recorded result with its output folded")
        ShellClock.pinned = try SnapshotTests.recordedNow(name)
        let store = ShellStore(snapshot: try SnapshotTests.state(named: name))
        let unfolded = Self.unfolded(result)
        XCTAssertFalse(ResultWindowScreen.boxShown(result.output, open: false))
        XCTAssertTrue(ResultWindowScreen.boxShown(unfolded.output, open: false))
        try Self.each { appearance, look, dark in
            let live = try LiveWindow(surface: "result", content: AnyView(ResultWindowScreen(result: result, store: store)), appearance: look)
            let closed = live.window.frame.height
            live.record(0.4)
            let mark = live.heights.count - 1
            live.show(AnyView(ResultWindowScreen(result: unfolded, store: store)))
            live.record(1.0)
            XCTAssertGreaterThan(live.window.frame.height, closed)
            Self.assertGrew(live.heights[mark...], from: closed, to: live.window.frame.height)
            XCTAssertEqual(live.animatedResizes, 1, "one resize, which its own frames never ask for again")
            try live.write("output-expand-\(appearance)", dark: dark)
        }
    }

    /// Edit timing opening the schedule's panel and closing it again, as the core's snapshots
    /// answer: the window grows on the system's resize while the panel arrives on `reveal` inside
    /// it, and closing, the hosting view's constraints take the window to its height at once.
    func testTheScheduleEditorOpensAndCloses() throws {
        let closed = try XCTUnwrap(try SnapshotTests.state(named: "engine-schedules").schedulesWindow)
        let open = try XCTUnwrap(try SnapshotTests.state(named: "engine-schedules-edit").schedulesWindow)
        ShellClock.pinned = try SnapshotTests.recordedNow("engine-schedules-edit")
        let store = ShellStore(snapshot: try SnapshotTests.state(named: "engine-schedules-edit"))
        let screen = { AnyView(SchedulesWindowScreen(window: $0, store: store)) }
        try Self.each { appearance, look, dark in
            let live = try LiveWindow(surface: "schedules", content: screen(closed), appearance: look)
            let low = live.window.frame.height
            live.record(0.4)
            let mark = live.heights.count - 1
            live.show(screen(open))
            live.record(0.9)
            let high = live.window.frame.height
            Self.assertGrew(live.heights[mark...], from: low, to: high)
            let top = live.heights.count - 1
            live.show(screen(closed))
            live.record(0.9)
            XCTAssertEqual(live.window.frame.height, low, accuracy: 1)
            Self.assertSnapped(live.heights[top...], from: high, to: low)
            XCTAssertEqual(live.animatedResizes, 1, "one resize, which its own frames never ask for again")
            try live.write("schedules-edit-\(appearance)", dark: dark)
        }
    }

    /// Three days chosen in the open panel, each the core's next snapshot: the chosen look grows
    /// from the chip's middle and shrinks back on `state`. A window that isn't on the screen takes
    /// no press, so the press's dim (`press`) isn't in it.
    func testDayChipsTurnOnAndOff() throws {
        let state = try SnapshotTests.state(named: "engine-schedules-edit")
        let window = try XCTUnwrap(state.schedulesWindow)
        ShellClock.pinned = try SnapshotTests.recordedNow("engine-schedules-edit")
        let store = ShellStore(snapshot: state)
        let row = try XCTUnwrap(window.rows.firstIndex { $0.editor != nil })
        let days = try XCTUnwrap(window.rows[row].editor?.days)
        XCTAssertEqual(days.count, 7)
        try Self.each { appearance, look, dark in
            var current = window
            let live = try LiveWindow(surface: "schedules", content: AnyView(SchedulesWindowScreen(window: current, store: store)), appearance: look)
            let height = live.window.frame.height
            live.record(0.4)
            for index in [5, 1, 5] {
                current = Self.toggled(current, row: row, day: index)
                live.show(AnyView(SchedulesWindowScreen(window: current, store: store)))
                live.record(0.6)
            }
            XCTAssertEqual(live.window.frame.height, height, "choosing a day moves nothing else")
            try live.write("day-chips-\(appearance)", dark: dark)
        }
    }

    /// The decision window's Show code and Hide code, as the core's snapshots answer: the code
    /// arrives on `reveal` inside its panel, the window growing on the system's resize and
    /// taking its height at once as the code goes.
    func testShowCodeInItsWindow() throws {
        let hidden = try XCTUnwrap(try SnapshotTests.state(named: "engine-approve-new").decisionWindow)
        let shown = try XCTUnwrap(try SnapshotTests.state(named: "engine-approve-new-code-shown").decisionWindow)
        ShellClock.pinned = try SnapshotTests.recordedNow("engine-approve-new")
        let store = ShellStore(snapshot: try SnapshotTests.state(named: "engine-approve-new"))
        let screen = { AnyView(DecisionWindowScreen(window: $0, store: store)) }
        try Self.each { appearance, look, dark in
            let live = try LiveWindow(surface: "decisions", content: screen(hidden), appearance: look)
            let low = live.window.frame.height
            live.record(0.4)
            let mark = live.heights.count - 1
            live.show(screen(shown))
            live.record(0.9)
            let high = live.window.frame.height
            Self.assertGrew(live.heights[mark...], from: low, to: high)
            let top = live.heights.count - 1
            live.show(screen(hidden))
            live.record(0.9)
            XCTAssertEqual(live.window.frame.height, low, accuracy: 1)
            Self.assertSnapped(live.heights[top...], from: high, to: low)
            XCTAssertEqual(live.animatedResizes, 1, "one resize, which its own frames never ask for again")
            try live.write("show-code-window-\(appearance)", dark: dark)
        }
    }

    // MARK: Snapshots the core would send

    /// `result` with its output unfolded, as the core shows an output it doesn't fold.
    static func unfolded(_ result: ResultWindowView) -> ResultWindowView {
        let output = result.output.map {
            ResultOutputView(label: $0.label, exit: $0.exit, size: $0.size, folded: false, lines: $0.lines,
                             fold: $0.fold, empty: $0.empty, stderrLabel: $0.stderrLabel)
        }
        return ResultWindowView(
            windowTitle: result.windowTitle, runId: result.runId, back: result.back, chip: result.chip, chipTone: result.chipTone,
            running: result.running, line: result.line, title: result.title, summary: result.summary,
            failedStep: result.failedStep,
            outcome: result.outcome, checksTitle: result.checksTitle, checksCaption: result.checksCaption,
            checks: result.checks, output: output, didntStart: result.didntStart, files: result.files,
            links: result.links, stepsTitle: result.stepsTitle, stepsProgress: result.stepsProgress, steps: result.steps, runAgain: result.runAgain, review: result.review, copyDetails: result.copyDetails,
            done: result.done, stop: result.stop, stopQuestion: result.stopQuestion, fixWith: result.fixWith,
            refusal: result.refusal)
    }

    /// `window` with the day at `day` in row `row`'s panel chosen or not, the other way.
    static func toggled(_ window: SchedulesWindowView, row: Int, day: Int) -> SchedulesWindowView {
        var rows = window.rows
        let old = rows[row]
        if let editor = old.editor {
            var days = editor.days
            let chip = days[day]
            days[day] = ScheduleDayView(letter: chip.letter, name: chip.name, selected: !chip.selected, action: chip.action)
            let changed = ScheduleEditView(
                repeatLabel: editor.repeatLabel, kind: editor.kind, kindValue: editor.kindValue, kinds: editor.kinds,
                days: days, atLabel: editor.atLabel, times: editor.times, timeLabel: editor.timeLabel,
                everyLabel: editor.everyLabel, every: editor.every, everyFieldLabel: editor.everyFieldLabel,
                unitValue: editor.unitValue, units: editor.units, date: editor.date, dateLabel: editor.dateLabel,
                hint: editor.hint, refusal: editor.refusal, review: editor.review, cancel: editor.cancel, save: editor.save)
            rows[row] = ScheduleRowView(scheduleId: old.scheduleId, title: old.title, line: old.line, button: old.button,
                                        edit: old.edit, editor: changed, review: old.review)
        }
        return SchedulesWindowView(
            title: window.title, subtitle: window.subtitle, note: window.note, noteGlyph: window.noteGlyph, rows: rows,
            empty: window.empty, pauseAll: window.pauseAll, pauseAllGlyph: window.pauseAllGlyph, stage: window.stage,
            refusal: window.refusal, done: window.done)
    }
}
