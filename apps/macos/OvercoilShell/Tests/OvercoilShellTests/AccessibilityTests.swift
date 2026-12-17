// What the views declare for a screen reader, checked as the strings they compose. The tree
// itself is only built for a window on the screen, so walking it is the owner's audit with the
// Accessibility Inspector on a launched app, not a test here.

import OvercoilCore
@testable import OvercoilShell
import XCTest

final class AccessibilityTests: ShellTestCase {
    func testAnEscapedControlSequenceIsReadAsTheTextTheCoreWrote() {
        let line = Line(segments: [.text(text: "done "), .escaped(text: "\\x07")])
        XCTAssertEqual(String(OutputEntryRow.attributed(line).characters), "done \\x07")
        XCTAssertEqual(String(OutputEntryRow.attributed(Line(segments: [])).characters), " ", "an empty line keeps its height")
    }

    func testARedactionMarkerIsReadAsWritten() {
        let line = Line(segments: [.text(text: "token="), .redacted(text: "[redacted]"), .text(text: " done")])
        let entry = OutputEntry.line(number: 1, stderr: true, line: line, matched: false)
        XCTAssertEqual(OutputEntryRow.announcement(entry, stderrLabel: "Standard error"), "Standard error: token=[redacted] done")
    }
}
