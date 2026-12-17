// Captured output on the dark log (spec/design/visual-system.md, code and output): both streams
// as the core ordered and numbered them, in the log's one ink, standard error marked with the
// core's "[stderr]" where the log writes it and in words for a screen reader, escapes and
// redaction markers as the core wrote them, the bytes a capture lost in words. Which lines match
// a search is the core's; the sheet scrolls to the current one.

import OvercoilCore
import SwiftUI

/// One entry: its number when the log is numbered, then the line, "[stderr]" before a line on
/// standard error where the log writes it.
struct OutputEntryRow: View {
    let entry: OutputEntry
    let stderrLabel: String
    let numbered: Bool
    var stderrPrefix: String?
    var lineHeight: CGFloat = Theme.Leading.relaxed

    /// What a screen reader says for a line: standard error in words before it.
    static func announcement(_ entry: OutputEntry, stderrLabel: String) -> String {
        switch entry {
        case .line(_, let stderr, let line, _):
            let text = OutputEntryRow.attributed(line).characters.map(String.init).joined()
            return stderr ? "\(stderrLabel): \(text)" : text
        case .gap(let text):
            return text
        }
    }

    var body: some View {
        switch entry {
        case .line(let number, let stderr, let line, _):
            Text(OutputEntryRow.attributed(
                line,
                number: numbered ? number : nil,
                prefix: stderr ? stderrPrefix : nil
            ))
            .font(Theme.Tier.mono)
            .foregroundStyle(Theme.outputText)
            .lineBox(12, lineHeight, monospaced: true)
            .textSelection(.enabled)
            .frame(maxWidth: .infinity, alignment: .leading)
            .accessibilityElement(children: .ignore)
            .accessibilityLabel(OutputEntryRow.announcement(entry, stderrLabel: stderrLabel))
        case .gap(let text):
            Text(text)
                .font(Theme.Tier.mono)
                .foregroundStyle(Theme.outputText)
                .lineBox(12, lineHeight, monospaced: true)
        }
    }

    /// The line's text, after its number and the standard error mark when given, each a space
    /// apart, escapes and redaction markers as the core wrote them.
    static func attributed(_ line: Line, number: UInt64? = nil, prefix: String? = nil) -> AttributedString {
        var result = AttributedString()
        if let number {
            result.append(AttributedString("\(number) "))
        }
        if let prefix {
            result.append(AttributedString("\(prefix) "))
        }
        for segment in line.segments {
            switch segment {
            case .text(let text), .escaped(let text), .redacted(let text):
                result.append(AttributedString(text))
            }
        }
        if result.characters.isEmpty {
            result = AttributedString(" ")
        }
        return result
    }
}
