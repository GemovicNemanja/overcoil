// The one kind of text the shell produces itself: an instant the state carries in RFC 3339
// form, formatted with the system's formatters in the person's time zone in one of the five
// forms of spec/design/core-screens.md (days and times: `clock`, `day`, `dayAndClock`,
// `shortDate` and Recent's `clockOrShortDay`) or from now (`relative`), and a byte count. Every
// word around an instant is the core's. "Now" and "today" are `ShellClock.now()`'s unless a
// caller passes its own.

import Foundation
import OvercoilCore

public enum Formatting {
    private static let fractional: ISO8601DateFormatter = {
        let formatter = ISO8601DateFormatter()
        formatter.formatOptions = [.withInternetDateTime, .withFractionalSeconds]
        return formatter
    }()

    private static let whole: ISO8601DateFormatter = {
        let formatter = ISO8601DateFormatter()
        formatter.formatOptions = [.withInternetDateTime]
        return formatter
    }()

    /// The locale every form writes in: the person's, or the one an offscreen snapshot pins so
    /// an image reads alike on any Mac.
    public static var locale: Locale = .autoupdatingCurrent

    /// The instant an RFC 3339 timestamp names, with or without fractional seconds.
    public static func date(from timestamp: String) -> Date? {
        fractional.date(from: timestamp) ?? whole.date(from: timestamp)
    }

    /// A timestamp as the system says it relative to now, or the timestamp itself when it
    /// cannot be read.
    public static func relative(_ timestamp: String, now: Date = ShellClock.now()) -> String {
        guard let date = date(from: timestamp) else { return timestamp }
        // The design's short words, "in 4 min" and "2 h ago", are the core's.
        return relativeWords(seconds: Int64(date.timeIntervalSince(now).rounded()))
    }

    /// What is left until an instant, in the core's words: "12 more min".
    public static func left(_ timestamp: String, now: Date = ShellClock.now()) -> String {
        guard let date = date(from: timestamp) else { return timestamp }
        return timeLeft(seconds: Int64(date.timeIntervalSince(now).rounded()))
    }

    /// What is left of a wait ending at an instant, on its own, in the core's words: "12 minutes
    /// left".
    public static func remaining(_ timestamp: String, now: Date = ShellClock.now()) -> String {
        guard let date = date(from: timestamp) else { return timestamp }
        return remainingWords(seconds: Int64(date.timeIntervalSince(now).rounded()))
    }

    /// Time: the time of day of an instant of today, "10:31"; an instant of another day reads
    /// as day and time.
    public static func clock(_ timestamp: String, now: Date = ShellClock.now(), startsSentence: Bool = false) -> String {
        guard let date = date(from: timestamp) else { return timestamp }
        if Calendar.current.isDate(date, inSameDayAs: now) {
            return timeOfDay(date)
        }
        return dayAndClock(timestamp, now: now, startsSentence: startsSentence)
    }

    /// When a run in the menu's Recent ended: the time of day of an instant of today, "9:00";
    /// by its short weekday within six days of today, "Mon" for yesterday and "Fri"; and
    /// otherwise by its short date, "Sep 8", with the year when it isn't this year's,
    /// "Sep 8, 2025".
    public static func clockOrShortDay(_ timestamp: String, now: Date = ShellClock.now()) -> String {
        guard let date = date(from: timestamp) else { return timestamp }
        let calendar = Calendar.current
        let days = calendar.dateComponents([.day], from: calendar.startOfDay(for: now), to: calendar.startOfDay(for: date)).day ?? Int.max
        if days == 0 {
            return timeOfDay(date)
        }
        if (1...6).contains(abs(days)) {
            return date.formatted(.dateTime.locale(locale).weekday(.abbreviated))
        }
        return shortDate(timestamp, now: now)
    }

    /// The time of day of an instant alone, "10:31", for a line that already names its day.
    public static func time(_ timestamp: String) -> String {
        guard let date = date(from: timestamp) else { return timestamp }
        return timeOfDay(date)
    }

    /// The time of day as every form writes it, in the system's clock: "9:30", or "9:30 AM" on a
    /// 12-hour clock. The day-and-time forms put this same text where the system's own would
    /// write the hour its own way, "09:30" in some regions, so an instant reads alike wherever
    /// it shows.
    static func timeOfDay(_ date: Date) -> String {
        date.formatted(Date.FormatStyle(date: .omitted, time: .shortened, locale: locale, timeZone: .current))
    }

    /// `text`, a day and time the system wrote with `systemTime` as its time of day, with that
    /// time written as `timeOfDay` writes it; the text as it is when it holds no such time.
    static func withTimeOfDay(_ text: String, systemTime: String, date: Date) -> String {
        guard let range = text.range(of: systemTime, options: .backwards) else { return text }
        return text.replacingCharacters(in: range, with: timeOfDay(date))
    }

    /// A timestamp's day: named relative to today where the system names it ("today",
    /// "tomorrow"), capitalized when it starts a sentence; by its weekday alone within the coming
    /// week ("Sunday"); and otherwise by its weekday and date ("Saturday, Oct 4").
    public static func day(_ timestamp: String, now: Date = ShellClock.now(), startsSentence: Bool = false) -> String {
        guard let date = date(from: timestamp) else { return timestamp }
        if let named = relativeDay(date, now: now, withTime: false, startsSentence: startsSentence) {
            return named
        }
        if let weekday = weekdayInWeek(date, now: now, withTime: false) {
            return weekday
        }
        return date.formatted(.dateTime.locale(locale).weekday(.wide).month(.abbreviated).day())
    }

    /// A timestamp's day and time of day: "tomorrow at 7:00", "Sunday at 9:00" within the coming
    /// week, "Saturday, Oct 4 at 10:00" beyond it, in the system's words and clock.
    public static func dayAndClock(_ timestamp: String, now: Date = ShellClock.now(), startsSentence: Bool = false) -> String {
        guard let date = date(from: timestamp) else { return timestamp }
        if let named = relativeDay(date, now: now, withTime: true, startsSentence: startsSentence) {
            return named
        }
        if let weekday = weekdayInWeek(date, now: now, withTime: true) {
            return weekday
        }
        return withTimeOfDay(
            date.formatted(.dateTime.locale(locale).weekday(.wide).month(.abbreviated).day().hour().minute()),
            systemTime: date.formatted(.dateTime.locale(locale).hour().minute()),
            date: date
        )
    }

    /// Date: "Sep 18", with the year when it isn't this year's, "Sep 18, 2025".
    public static func shortDate(_ timestamp: String, now: Date = ShellClock.now()) -> String {
        guard let date = date(from: timestamp) else { return timestamp }
        let calendar = Calendar.current
        if calendar.component(.year, from: date) == calendar.component(.year, from: now) {
            return date.formatted(.dateTime.locale(locale).month(.abbreviated).day())
        }
        return date.formatted(.dateTime.locale(locale).month(.abbreviated).day().year())
    }

    /// Whether the system names a timestamp's day by its date, being further than one day from
    /// today, rather than as today, tomorrow or yesterday; false for one that cannot be read.
    public static func namesByDate(_ timestamp: String, now: Date = ShellClock.now()) -> Bool {
        guard let date = date(from: timestamp) else { return false }
        return namesByDate(date, now: now)
    }

    static func namesByDate(_ date: Date, now: Date) -> Bool {
        let calendar = Calendar.current
        let days = calendar.dateComponents(
            [.day],
            from: calendar.startOfDay(for: now),
            to: calendar.startOfDay(for: date)
        ).day ?? Int.max
        return abs(days) > 1
    }

    /// The system's own name for a day within one of today, with the time of day when asked;
    /// none for a day further away, which the system names by its date.
    static func relativeDay(_ date: Date, now: Date, withTime: Bool, startsSentence: Bool) -> String? {
        guard !namesByDate(date, now: now) else { return nil }
        let formatter = DateFormatter()
        formatter.dateStyle = .medium
        formatter.timeStyle = withTime ? .short : .none
        formatter.doesRelativeDateFormatting = true
        formatter.formattingContext = startsSentence ? .beginningOfSentence : .middleOfSentence
        formatter.locale = locale
        let shown = ShellClock.onSystemDay(date, relativeTo: now)
        let named = formatter.string(from: shown)
        guard withTime else { return named }
        // The relative formatter writes the time of day in its own short style; it is written
        // as every other form writes it.
        let time = DateFormatter()
        time.locale = locale
        time.dateStyle = .none
        time.timeStyle = .short
        return withTimeOfDay(named, systemTime: time.string(from: shown), date: shown)
    }

    /// A day within six days of today that the system doesn't name, before yesterday or after
    /// tomorrow, named by its weekday alone, with the time of day when asked, "Monday at 8:30":
    /// the system's words around a named day and its time, as it writes "Today at 8:30", with the
    /// weekday in the day's place. None for any other day.
    static func weekdayInWeek(_ date: Date, now: Date, withTime: Bool) -> String? {
        let calendar = Calendar.current
        let days = calendar.dateComponents([.day], from: calendar.startOfDay(for: now), to: calendar.startOfDay(for: date)).day ?? 0
        guard (2...6).contains(abs(days)) else { return nil }
        let weekday = date.formatted(.dateTime.locale(locale).weekday(.wide))
        guard withTime else { return weekday }
        guard let today = calendar.date(byAdding: .day, value: -days, to: date),
              let named = relativeDay(today, now: now, withTime: true, startsSentence: true),
              let day = relativeDay(today, now: now, withTime: false, startsSentence: true),
              let range = named.range(of: day)
        else { return nil }
        return named.replacingCharacters(in: range, with: weekday)
    }

    /// A byte count as the system says it.
    public static func bytes(_ count: UInt64) -> String {
        ByteCountFormatter.string(fromByteCount: Int64(clamping: count), countStyle: .file)
    }
}
