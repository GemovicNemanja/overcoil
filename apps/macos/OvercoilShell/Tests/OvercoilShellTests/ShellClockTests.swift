// The shell's one clock: every form that reads "now" or "today" reads it from `ShellClock`, so a
// pinned clock (the offscreen snapshots pin it to their samples' instant) names its own day as
// the system names today, and no other source reads the system's time.

import Foundation
import OvercoilCore
@testable import OvercoilShell
import XCTest

final class ShellClockTests: ShellTestCase {
    /// Noon, so an instant ten minutes on falls on the same day in every time zone.
    let pinned = "2026-09-15T12:00:00Z"
    let later = "2026-09-15T12:10:00Z"

    override func tearDown() {
        ShellClock.pinned = nil
        super.tearDown()
    }

    /// `instant`'s time of day on the system's today, built apart from the clock.
    private func onToday(_ instant: Date, adding days: Int = 0) throws -> String {
        let calendar = Calendar.current
        let time = calendar.dateComponents([.hour, .minute, .second], from: instant)
        let today = try XCTUnwrap(calendar.date(byAdding: .day, value: days, to: Date()))
        let moved = try XCTUnwrap(calendar.date(
            bySettingHour: time.hour ?? 0,
            minute: time.minute ?? 0,
            second: time.second ?? 0,
            of: today
        ))
        return ISO8601DateFormatter().string(from: moved)
    }

    func testAPinnedClockIsTheNowEveryFormReads() throws {
        let now = try XCTUnwrap(Formatting.date(from: pinned))
        let instant = try XCTUnwrap(Formatting.date(from: later))
        ShellClock.pinned = now
        XCTAssertEqual(ShellClock.now(), now)

        // The pinned day reads as today, in the words the system gives today, and not as a date.
        let today = Formatting.dayAndClock(later, startsSentence: true)
        let systemToday = try onToday(instant)
        ShellClock.pinned = nil
        XCTAssertEqual(today, Formatting.dayAndClock(systemToday, startsSentence: true))
        XCTAssertNotEqual(today, instant.formatted(.dateTime.weekday(.wide).month(.abbreviated).day().hour().minute()))

        ShellClock.pinned = now
        XCTAssertEqual(Formatting.clock(later), instant.formatted(date: .omitted, time: .shortened))
        XCTAssertEqual(Formatting.relative(later), Formatting.relative(later, now: now))
        let tomorrow = Formatting.day("2026-09-16T12:00:00Z")
        let systemTomorrow = try onToday(instant, adding: 1)
        ShellClock.pinned = nil
        XCTAssertEqual(tomorrow, Formatting.day(systemTomorrow))
    }

    /// Only the clock reads the system's time; everything else takes `ShellClock.now()`.
    func testNoSourceReadsTheSystemsTimeButTheClock() throws {
        for (name, text) in try sources() where name != "ShellClock.swift" {
            for (number, line) in text.components(separatedBy: .newlines).enumerated() {
                XCTAssertFalse(
                    line.contains("Date()") || line.contains("Date.now"),
                    "\(name):\(number + 1) reads the system's time: `\(line.trimmingCharacters(in: .whitespaces))`"
                )
            }
        }
    }
}
