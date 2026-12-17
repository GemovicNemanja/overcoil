// The one place the shell reads the time. Every "now" a view or a formatter takes defaults to
// `ShellClock.now()`, which is the system's clock unless something pins it. The offscreen
// snapshots pin it to the instant the recorded samples were taken at, so a sample's instants read
// against their own day and not against the day the images are drawn.

import Foundation
import SwiftUI

public enum ShellClock {
    /// The instant the clock stands at while pinned; nil while it reads the system's clock.
    static var pinned: Date?

    /// The instant the shell treats as now.
    public static func now() -> Date {
        pinned ?? Date()
    }

    /// `date` moved by whole days so it stands to the system's today as it stands to `now`, at
    /// the same time of day. The system's relative date formatters name a day ("Today",
    /// "Yesterday") against the system's own clock and take no other; this is what they are
    /// given, so they name the day `now` would. When `now` falls on the system's today, `date`
    /// comes back as it is.
    static func onSystemDay(_ date: Date, relativeTo now: Date) -> Date {
        let calendar = Calendar.current
        let shift = calendar.dateComponents(
            [.day],
            from: calendar.startOfDay(for: now),
            to: calendar.startOfDay(for: Date())
        ).day ?? 0
        guard shift != 0 else { return date }
        return calendar.date(byAdding: .day, value: shift, to: date) ?? date
    }

}
