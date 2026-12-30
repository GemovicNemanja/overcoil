// A run shown where it was started: a Commands row's line about its run, whose mark, ink and room
// in the row are measured, the loader in a pressed Run's place, and the menu's Running row, whose
// spinner, words and Stop are measured against a Needs you row's from what is drawn.

import AppKit
import OvercoilCore
@testable import OvercoilShell
import SwiftUI
import XCTest

@MainActor
final class RunningRowTests: ShellTestCase {
    func store() throws -> ShellStore {
        let support = FileManager.default.temporaryDirectory
            .appendingPathComponent("overcoil-running-row-\(getpid())-\(UUID().uuidString)")
        return ShellStore(application: try Application.open(support: support.path, uid: getuid()), effects: RecordingEffects())
    }

    func size<V: View>(_ view: V) -> NSSize {
        NSHostingView(rootView: view).fittingSize
    }

    /// `view` drawn in light at 2 pixels to the point, whatever the Mac's screens.
    func drawn<V: View>(_ view: V) throws -> NSBitmapImageRep {
        let host = NSHostingView(rootView: view)
        host.appearance = NSAppearance(named: .aqua)
        host.frame = NSRect(origin: .zero, size: host.fittingSize)
        host.layoutSubtreeIfNeeded()
        let bitmap = try XCTUnwrap(NSBitmapImageRep(
            bitmapDataPlanes: nil, pixelsWide: Int(host.bounds.width * 2), pixelsHigh: Int(host.bounds.height * 2),
            bitsPerSample: 8, samplesPerPixel: 4, hasAlpha: true, isPlanar: false, colorSpaceName: .deviceRGB,
            bytesPerRow: 0, bitsPerPixel: 0
        ))
        bitmap.size = host.bounds.size
        host.cacheDisplay(in: host.bounds, to: bitmap)
        return bitmap
    }

    /// The box, in points, of the pixels in `columns` and `rows` that aren't the ground, the color
    /// of the region's first pixel.
    func box(_ bitmap: NSBitmapImageRep, columns: Range<CGFloat>, rows: Range<CGFloat>) throws -> CGRect {
        func pixel(_ x: Int, _ y: Int) throws -> [CGFloat] {
            let color = try XCTUnwrap(bitmap.colorAt(x: x, y: y))
            return [color.redComponent, color.greenComponent, color.blueComponent]
        }
        let ground = try pixel(Int(columns.lowerBound * 2), Int(rows.lowerBound * 2))
        var box = CGRect.null
        for y in Int(rows.lowerBound * 2)..<Int(rows.upperBound * 2) {
            for x in Int(columns.lowerBound * 2)..<Int(columns.upperBound * 2)
            where zip(try pixel(x, y), ground).contains(where: { abs($0 - $1) > 0.012 }) {
                box = box.union(CGRect(x: CGFloat(x) / 2, y: CGFloat(y) / 2, width: 0.5, height: 0.5))
            }
        }
        return box
    }

    // MARK: The Commands window

    func line(_ mark: CommandRunMark, _ words: String, open: Action? = nil) -> CommandRunLineView {
        CommandRunLineView(runId: "r", mark: mark, words: words, open: open)
    }

    func testARunsLineLeadsWithItsMarkAndKeepsItsWidthAsItCounts() {
        for palette in [EnginePalette.light, .dark] {
            for mark in [CommandRunMark.waiting, .running, .stopping] {
                let look = EngineCommandRunLine.look(mark, palette)
                XCTAssertEqual(look.glyph, .loader)
                XCTAssertEqual(look.ink, palette.body)
                XCTAssertTrue(look.spins)
            }
            let ends: [(CommandRunMark, EngineGlyph, Color)] = [
                (.finished, .check, palette.ok), (.failed, .close, palette.danger), (.stopped, .close, palette.muted),
            ]
            for (mark, glyph, ink) in ends {
                let look = EngineCommandRunLine.look(mark, palette)
                XCTAssertEqual(look.glyph, glyph)
                XCTAssertEqual(look.ink, ink)
                XCTAssertFalse(look.spins)
            }
        }
        // Inter's 1 is narrower than its 8 unless the digits are of one width.
        func width(_ words: String) -> CGFloat {
            size(EngineCommandRunLine(line: line(.running, words), palette: .light, send: { _ in })).width
        }
        XCTAssertEqual(width("Running \u{b7} 11s"), width("Running \u{b7} 48s"), accuracy: 0.01)
        // It crossfades on another run or mark, never on the time.
        XCTAssertEqual(EngineCommandRunLine.key(line(.running, "Running \u{b7} 11s")),
                       EngineCommandRunLine.key(line(.running, "Running \u{b7} 12s")))
        XCTAssertNotEqual(EngineCommandRunLine.key(line(.running, "Running")),
                          EngineCommandRunLine.key(line(.finished, "Finished")))
    }

    func testANewSecondMovesNothingBesideIt() throws {
        // Two seconds drawn: what comes before the last digit is the same to the pixel.
        func draw(_ words: String) throws -> NSBitmapImageRep {
            try drawn(EngineCommandRunLine(line: line(.finished, words), palette: .light, send: { _ in }).background(Color.white))
        }
        let first = try draw("Running \u{b7} 11s"), second = try draw("Running \u{b7} 14s")
        XCTAssertEqual(first.size, second.size)
        // The words end in a digit and the "s"; both together take less than 16 points at 12.
        for x in 0..<Int((first.size.width - 16) * 2) {
            for y in 0..<first.pixelsHigh {
                XCTAssertEqual(first.colorAt(x: x, y: y), second.colorAt(x: x, y: y), "\(x), \(y)")
            }
        }
    }

    func testARowKeepsItsHeightWhateverItsRunSays() throws {
        let off = ButtonSwitchView(on: false, touchId: false, touchIdLabel: nil, toggle: .refresh, help: nil)
        func row(_ own: String, run: CommandRunLineView?, button: RowIcon) -> CommandRowView {
            CommandRowView(commandId: "c", title: "A command", line: own, runLine: run, attention: false, dimmed: false,
                           raycast: off, deck: off, review: nil, run: iconButton(button, "A name"),
                           lifecycle: iconButton(.disable, "Disable"), archive: iconButton(.archive, "Archive"))
        }
        let screen = CommandsWindowScreen(window: CommandsWindowView(
            title: "Commands", subtitle: "Every command.", commandColumn: "Command", raycastColumn: "Raycast",
            deckColumn: "Deck", folders: [], archivedLabel: nil, archived: [], note: nil,
            addFolder: WindowButtonView(label: "Add folder", action: .refresh, touchId: false, touchIdLabel: nil, off: false),
            stage: .deciding, refusal: nil,
            done: WindowButtonView(label: "Done", action: .refresh, touchId: false, touchIdLabel: nil, off: false)
        ), store: try store())
        // A line short enough for one line, and one that wraps.
        for own in ["Runs automatically", "Runs automatically \u{b7} weekdays at 9:00, 11:00, 13:00, 15:00 and 17:00"] {
            let before = size(screen.commandRow(row(own, run: nil, button: .run)).frame(width: 590))
            let states: [(CommandRunLineView?, RowIcon)] = [
                (nil, .starting), (line(.waiting, "Waiting to start"), .stop),
                (line(.running, "Running \u{b7} step 12 of 14 \u{b7} 1h 48m"), .stop),
                (line(.finished, "Finished \u{b7} took 7s", open: .refresh), .run), (line(.failed, "Failed", open: .refresh), .run),
            ]
            for (run, button) in states {
                XCTAssertEqual(size(screen.commandRow(row(own, run: run, button: button)).frame(width: 590)), before, "\(own), \(button)")
            }
        }
    }

    func testAPressedRunsLoaderTakesNoPressAtFullStrength() {
        let starting = RowIconButtonView(icon: .starting, label: "Run now", help: "Run now", action: nil, touchId: false, hint: nil, off: false)
        let button = EngineIconButton(view: starting, palette: .light, send: { _ in })
        XCTAssertFalse(button.isOn)
        XCTAssertTrue(button.isStrong)
        XCTAssertFalse(EngineIconButton(view: iconButton(.run, "Run now", reason: "Turned off"), palette: .light, send: { _ in }).isStrong)
    }

    // MARK: The menu

    /// The menu with one row over its foot rows: a Needs you row's or a Running row's.
    func menu(waiting: Bool, stop: Bool = true, title: String = "Deploy staging", command: String? = nil,
              notifications: MenuNotificationsView? = nil, alone: Bool = false) -> MenuView {
        let item = MenuItemRowView(label: "Quit Overcoil", detail: nil, action: .refresh)
        return MenuView(
            icon: MenuIconView(running: !waiting, needsYou: waiting, label: "Overcoil"),
            title: "Overcoil", wordmark: WordmarkView(strong: "Over", rest: "coil"), chip: nil, strayCopy: nil,
            needsYouLabel: waiting ? "Running" : nil,
            notifications: notifications,
            needsYou: waiting && !alone ? [WaitingPageView(page: .command(commandId: "c"), icon: .new, title: "Deploy staging", words: "Step 1 of 4", open: .refresh)] : [],
            runningLabel: waiting ? nil : "Running",
            running: waiting ? [] : [MenuRunView(runId: "r", title: title, command: command,
                                                 line: command == nil ? "Step 1 of 4" : " · Step 1 of 4 · 48s", open: .refresh,
                                                 stop: stop ? iconButton(.stop, "Stop") : nil)],
            recentLabel: nil, recent: [], commands: item, secrets: item, connections: item, schedules: item,
            appearance: AppearanceSwitchView(label: "Appearance", options: []), openSettings: item, quit: item
        )
    }

    func testARunningRowLinesUpWithANeedsYouRow() throws {
        let store = try store()
        func draw(_ menu: MenuView) throws -> NSBitmapImageRep {
            // Solid, so the ground is one color; with no screen, so the bound is never the Mac's.
            try drawn(EngineMenuScreen(menu: menu, store: store, screens: []).environment(\._accessibilityReduceTransparency, true))
        }
        let waiting = try draw(menu(waiting: true))
        let running = try draw(menu(waiting: false))
        XCTAssertEqual(waiting.size, running.size, "a row as tall, under a label in the same place")
        // The head is 14, 24 and 12 high over its rule; the label's section begins under it.
        let head: CGFloat = 51
        let label = (try box(waiting, columns: 10..<200, rows: head..<78), try box(running, columns: 10..<200, rows: head..<78))
        XCTAssertFalse(label.0.isNull)
        XCTAssertEqual(label.0, label.1, "the label")
        let rows: Range<CGFloat> = 85..<138
        // Before the words: the tile, 28 square and 16 from the menu's edge.
        let tiles = (try box(waiting, columns: 9..<50, rows: rows), try box(running, columns: 9..<50, rows: rows))
        XCTAssertEqual(tiles.0.minX, 16, accuracy: 0.5)
        XCTAssertEqual(tiles.0.width, 28, accuracy: 0.5)
        XCTAssertEqual(tiles.0.height, 28, accuracy: 0.5)
        // The spinner alone, with no fill round it: the loader's outline is 12 of its 16 grid, so
        // 13.5 at 18, centred where the tile is.
        XCTAssertEqual(tiles.1.midX, tiles.0.midX, accuracy: 0.5, "the spinner")
        XCTAssertEqual(tiles.1.midY, tiles.0.midY, accuracy: 0.5)
        XCTAssertEqual(tiles.1.width, 13.5, accuracy: 1)
        XCTAssertEqual(tiles.1.height, 13.5, accuracy: 1)
        let words = (try box(waiting, columns: 50..<300, rows: rows), try box(running, columns: 50..<300, rows: rows))
        XCTAssertEqual(words.0.minX, words.1.minX, accuracy: 0.5, "the title")
        XCTAssertEqual(words.0.minY, words.1.minY, accuracy: 0.5)
        XCTAssertEqual(words.0.maxY, words.1.maxY, accuracy: 0.5)
        // At the end: Stop's square centred where the chevron is, and on the tile's middle, with
        // neither fill nor edge round it, so the ink is no wider than its 16 point glyph.
        let ends = (try box(waiting, columns: 320..<366, rows: rows), try box(running, columns: 320..<366, rows: rows))
        XCTAssertEqual(ends.0.midX, ends.1.midX, accuracy: 1)
        XCTAssertEqual(ends.0.midY, ends.1.midY, accuracy: 0.5)
        XCTAssertEqual(ends.1.midY, tiles.1.midY, accuracy: 0.5)
        XCTAssertLessThanOrEqual(ends.1.width, 16)
        // A stopping run's row, with no Stop, is as tall and its words stay where they are.
        let stopping = try draw(menu(waiting: false, stop: false))
        XCTAssertEqual(stopping.size, running.size)
        XCTAssertEqual(try box(stopping, columns: 50..<300, rows: rows), words.1)
    }

    /// The notifications row's view with a button labelled `label`, or saying "Asking".
    func notifications(_ label: String?) -> MenuNotificationsView {
        let details = ["Open System Settings": "Turned off in macOS", "Try again": "macOS refused the request"]
        return MenuNotificationsView(
            title: "Notifications are off", detail: details[label ?? ""] ?? "You won\u{2019}t hear when a run fails",
            button: label.map { MenuNotificationsButtonView(label: $0, accessibilityLabel: "Allow notifications", action: .requestNotifications) },
            state: label == nil ? "Asking" : nil
        )
    }

    /// The notifications row is a Needs you row with a button where the chevron is: as tall, its
    /// tile and its words in the same places, and the button 28 high, ending where the row's
    /// padding does and centred on it, whichever label it has.
    func testTheNotificationsRowLinesUpWithANeedsYouRow() throws {
        let store = try store()
        func draw(_ menu: MenuView) throws -> NSBitmapImageRep {
            try drawn(EngineMenuScreen(menu: menu, store: store, screens: []).environment(\._accessibilityReduceTransparency, true))
        }
        let waiting = try draw(menu(waiting: true))
        let rows: Range<CGFloat> = 85..<138
        let tile = try box(waiting, columns: 9..<50, rows: rows)
        let words = try box(waiting, columns: 50..<200, rows: rows)
        // Where each row's words have ended and its button hasn't begun.
        for (label, end) in [("Allow", CGFloat(280)), ("Try again", 262), ("Open System Settings", 206)] {
            let row = try draw(menu(waiting: true, notifications: notifications(label), alone: true))
            XCTAssertEqual(row.size, waiting.size, label)
            XCTAssertEqual(try box(row, columns: 9..<50, rows: rows), tile, label)
            XCTAssertEqual(try box(row, columns: 50..<200, rows: rows).minX, words.minX, accuracy: 1, label)
            let button = try box(row, columns: end..<366, rows: rows)
            XCTAssertEqual(button.maxX, 352, accuracy: 0.5, label)
            XCTAssertEqual(button.height, 28, accuracy: 0.5, label)
            XCTAssertEqual(button.midY, tile.midY, accuracy: 0.5, label)
        }
        // "Asking" takes the button's place and leaves the row as tall.
        let row = try draw(menu(waiting: true, notifications: notifications(nil), alone: true))
        XCTAssertEqual(row.size, waiting.size)
        XCTAssertLessThan(try box(row, columns: 280..<366, rows: rows).height, 18, "words, with no button round them")
    }

    /// The arrow keys reach the row first in Needs you and Return presses its button; while it
    /// says "Asking" it has nothing to press and they pass it by.
    func testTheKeyboardReachesTheNotificationsButton() throws {
        func rows(_ label: String?) throws -> [(key: String, action: Action)] {
            EngineMenuScreen(menu: menu(waiting: true, notifications: notifications(label)), store: try store()).rows
        }
        let waiting = EngineMenuScreen.needsKey(menu(waiting: true).needsYou[0])
        let allow = try rows("Allow")
        XCTAssertEqual(allow.prefix(2).map(\.key), [EngineMenuScreen.notificationsKey, waiting])
        XCTAssertEqual(allow[0].action, .requestNotifications)
        XCTAssertEqual(try rows(nil).first?.key, waiting)
    }

    /// A run titled by its item keeps one line of each however long its names are: the item is cut
    /// short, and the command is before the step and the time are, which end where a short row's
    /// would at most.
    func testARowTitledByItsItemKeepsItsStepAndTime() throws {
        let store = try store()
        func draw(_ title: String, _ command: String) throws -> NSBitmapImageRep {
            let menu = menu(waiting: false, title: title, command: command)
            return try drawn(EngineMenuScreen(menu: menu, store: store, screens: []).environment(\._accessibilityReduceTransparency, true))
        }
        let short = try draw("Sync stalls", "Fix")
        let long = try draw(LongContentTests.prose(120), LongContentTests.prose(120))
        XCTAssertEqual(long.size, short.size, "one line each")
        // The end of the long row's second line holds the same ink as the short row's: " · 48s".
        let second: Range<CGFloat> = 113..<130
        let ends = (try box(short, columns: 50..<330, rows: second).maxX, try box(long, columns: 50..<330, rows: second).maxX)
        func tail(_ bitmap: NSBitmapImageRep, _ end: CGFloat) -> [CGFloat] {
            let scale = CGFloat(bitmap.pixelsWide) / bitmap.size.width
            return stride(from: end - 20, to: end, by: 1).map { x in
                stride(from: second.lowerBound, to: second.upperBound, by: 0.5).reduce(0) { sum, y in
                    sum + (bitmap.colorAt(x: Int(x * scale), y: Int(y * scale))?.brightnessComponent ?? 0)
                }
            }
        }
        XCTAssertGreaterThan(ends.1, ends.0)
        for (one, other) in zip(tail(short, ends.0), tail(long, ends.1)) { XCTAssertEqual(one, other, accuracy: 2) }
    }

    func testTheMenusStopIsBareInTheMutedInk() {
        for palette in [EnginePalette.light, .dark] {
            let stop = EngineIconButton(view: iconButton(.stop, "Stop"), palette: palette, bare: true, send: { _ in })
            XCTAssertEqual(stop.glyphColor(), palette.muted)
            XCTAssertEqual(stop.ground, .clear)
            XCTAssertEqual(size(stop), NSSize(width: 28, height: 28))
        }
    }
}
