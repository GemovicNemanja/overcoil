// A line of the core's parts (spec/design/visual-system.md, list rows), the one way the shell
// draws the core's words around an instant: its words in their tone, the data it quotes in the
// monospaced font, and the instants it names in the forms of spec/design/core-screens.md (days
// and times), which the system formats. The core decides every word; the shell only formats an
// instant in the form the core names and colors each part, an instant included, by its tone.

import Foundation
import OvercoilCore
import SwiftUI

/// The colors of a line's tones.
enum RowColors {
    static func tone(_ tone: RowTone) -> Color {
        switch tone {
        case .proposed: return Theme.proposed
        case .attention: return Theme.attention
        case .failing: return Theme.failure
        case .done: return Theme.success
        case .neutral: return Theme.secondary
        }
    }
}

/// A line of parts: the core's words in their tone, and instants the system formats.
enum StatusLine {
    /// One part as text. An instant that starts the line starts a sentence, so a day the system
    /// names ("Tomorrow") is capitalized there and only there. The core's `onDate` words go
    /// before an instant whose day the system names by its date, and nowhere else.
    static func string(_ part: StatusPart, now: Date = ShellClock.now(), startsSentence: Bool = false) -> String {
        switch part {
        case .words(let text, _), .code(let text): return text
        case .time(let at, let style, _, let onDate):
            let formatted: String
            switch style {
            case .relative: formatted = Formatting.relative(at, now: now)
            case .left: formatted = Formatting.left(at, now: now)
            case .remaining: formatted = Formatting.remaining(at, now: now)
            case .clock: formatted = Formatting.clock(at, now: now, startsSentence: startsSentence)
            case .day: formatted = Formatting.day(at, now: now, startsSentence: startsSentence)
            case .date: formatted = Formatting.shortDate(at, now: now)
            case .dayAndClock: formatted = Formatting.dayAndClock(at, now: now, startsSentence: startsSentence)
            case .clockOrShortDay: formatted = Formatting.clockOrShortDay(at, now: now)
            }
            if let onDate, Formatting.namesByDate(at, now: now) {
                return onDate + formatted
            }
            return formatted
        }
    }

    static func strings(_ parts: [StatusPart], now: Date = ShellClock.now()) -> [String] {
        parts.enumerated().map { index, part in
            string(part, now: now, startsSentence: index == 0)
        }
    }

    /// The tone a part carries of its own, words or an instant; none for quoted data.
    static func tone(_ part: StatusPart) -> RowTone? {
        switch part {
        case .words(_, let tone), .time(_, _, let tone, _): return tone
        case .code: return nil
        }
    }

    /// The whole line as a screen reader says it.
    static func plain(_ parts: [StatusPart], now: Date = ShellClock.now()) -> String {
        strings(parts, now: now).joined()
    }

    /// The line drawn: each part in its own tone, or the line's.
    static func text(_ parts: [StatusPart], tone: RowTone, now: Date = ShellClock.now()) -> Text {
        zip(parts, strings(parts, now: now)).reduce(Text("")) { line, pair in
            let (part, string) = pair
            let color: Color
            switch part {
            case .words(_, let own), .time(_, _, let own, _): color = RowColors.tone(own ?? tone)
            case .code: return line + Text(string).font(Theme.Tier.mono).foregroundColor(RowColors.tone(tone))
            }
            return line + Text(string).foregroundColor(color)
        }
    }

    /// The line in one color, for a fact or a sentence that has no tone of its own.
    static func text(
        _ parts: [StatusPart],
        color: Color,
        codeFont: Font = Theme.Tier.mono,
        now: Date = ShellClock.now()
    ) -> Text {
        zip(parts, strings(parts, now: now)).reduce(Text("")) { line, pair in
            let (part, string) = pair
            if let own = StatusLine.tone(part) {
                return line + Text(string).foregroundColor(RowColors.tone(own))
            }
            if case .code = part {
                return line + Text(string).font(codeFont).foregroundColor(color)
            }
            return line + Text(string).foregroundColor(color)
        }
    }
}

/// A sentence of the core's parts in one font and color, wrapping, read whole by a screen reader.
public struct PartsView: View {
    let parts: [StatusPart]
    let font: Font
    let color: Color

    public init(_ parts: [StatusPart], font: Font = Theme.Tier.body, color: Color = Theme.ink) {
        self.parts = parts
        self.font = font
        self.color = color
    }

    public var body: some View {
        StatusLine.text(parts, color: color)
            .font(font)
            .fixedSize(horizontal: false, vertical: true)
            .accessibilityLabel(StatusLine.plain(parts))
    }
}
