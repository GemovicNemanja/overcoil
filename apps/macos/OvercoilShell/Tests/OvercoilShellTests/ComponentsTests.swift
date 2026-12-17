// The line boxes, greedy lines and line heights every surface sets its text in, and the lockdown
// pages' footer: its choices and its sentence by the core's presence area, drawn offscreen in
// every state, so a layout that can't be drawn fails here.

import AppKit
import OvercoilCore
@testable import OvercoilShell
import SwiftUI
import XCTest

final class ComponentsTests: ShellTestCase {
    /// A line box keeps the design's height: what it adds above, below and between the face's own
    /// lines makes up the box, the same above as below, as the canvas centers a line in its box;
    /// with no multiple the face's own line is the box.
    func testALineBoxAddsUpToTheDesignsBox() {
        for size: CGFloat in [11, 12, 13, 14, 22] {
            for monospaced in [false, true] {
                let font = monospaced ? EngineFont.nsMono(size) : EngineFont.nsFont(size)
                let own = font.ascender.rounded() + (-font.descender).rounded()
                XCTAssertEqual(LineBox.faceLine(size: size, monospaced: monospaced), own)
                let insets = LineBox.insets(size: size, multiple: EngineLeading.standard, monospaced: monospaced)
                XCTAssertEqual(insets.top + insets.bottom + own, EngineLeading.standard * size, accuracy: 0.001, "\(size)")
                XCTAssertEqual(insets.top, insets.bottom)
                XCTAssertEqual(insets.between, insets.top + insets.bottom, accuracy: 0.001)
                let natural = LineBox.insets(size: size, monospaced: monospaced)
                XCTAssertEqual(natural.top + natural.bottom + natural.between, 0)
            }
        }
    }

    /// A paragraph breaks greedily: a line takes every word that fits, and the last may hold one
    /// word alone; a line feed starts a line. Its lines stand their line height apart: two
    /// relaxed lines at 12 are 39 high, where SwiftUI's own text rounds the space between them to
    /// a whole point.
    @MainActor
    func testGreedyLinesTakeEveryWordThatFits() {
        let layout = GreedyLines(text: "one two three", size: 12, weight: .regular, line: 15, spacing: 4.5)
        XCTAssertEqual(layout.lines(width: layout.width("one two")), [0..<2, 2..<3])
        XCTAssertEqual(layout.lines(width: nil), [0..<3])
        let fed = GreedyLines(text: "one\ntwo three", size: 12, weight: .regular, line: 15, spacing: 4.5)
        XCTAssertEqual(fed.lines(width: nil), [0..<1, 1..<3])
        XCTAssertEqual(fed.rest(from: 1), "two three")
        let two = NSHostingView(rootView: GreedyText("Hg\nHg", size: 12, multiple: Theme.Leading.relaxed).fixedSize())
        XCTAssertEqual(two.fittingSize.height, 2 * 12 * Theme.Leading.relaxed, accuracy: 0.01)
    }

    @MainActor
    func testALineHeightAddsItsLeadingOverTheLineSwiftUILaysOut() {
        // SwiftUI lays a 12 point line out 15 high: 1.625 makes it 19.5, the normal 1.5 makes
        // it 18.
        let natural = Theme.Leading.natural(12)
        XCTAssertEqual(natural, 15, accuracy: 1)
        XCTAssertEqual(Theme.Leading.extra(Theme.Leading.relaxed, size: 12), 19.5 - natural, accuracy: 0.001)
        XCTAssertEqual(Theme.Leading.extra(Theme.Leading.normal, size: 12), 18 - natural, accuracy: 0.001)
        // A line height under the font's own adds nothing.
        XCTAssertEqual(Theme.Leading.extra(1.0, size: 12), 0)
    }

    func area(_ status: PresenceStatus) -> PresenceArea {
        PresenceArea(status: status, waitingTitle: "Waiting for Touch ID", waitingDetail: "Use Touch ID or your password in the macOS dialog.")
    }

    func testALockdownFooterOffersTheChoicesOnlyWhileNothingWaits() {
        XCTAssertTrue(LockdownFooter<EmptyView>.choicesEnabled(.ready))
        XCTAssertTrue(LockdownFooter<EmptyView>.choicesEnabled(.failed(message: "Not confirmed.")))
        XCTAssertTrue(LockdownFooter<EmptyView>.choicesEnabled(.refused(message: "Refused.")))
        XCTAssertFalse(LockdownFooter<EmptyView>.choicesEnabled(.waiting))
        XCTAssertFalse(LockdownFooter<EmptyView>.choicesEnabled(.sending))
        // "Waiting for Touch ID" is announced when the dialog comes up, and at no other time.
        XCTAssertEqual(LockdownFooter<EmptyView>.announcement(area(.waiting)), "Waiting for Touch ID")
        for status: PresenceStatus in [.ready, .sending, .failed(message: "x"), .refused(message: "y")] {
            XCTAssertNil(LockdownFooter<EmptyView>.announcement(area(status)), "\(status)")
        }
    }

    /// The footer's sentence says where the decision stands: a refusal or a failure in the
    /// danger ink, the wait in the warning ink, nothing while it is sent, and otherwise its line.
    func testALockdownFootersSentenceFollowsThePresenceArea() {
        for palette in [EnginePalette.light, .dark] {
            func sentence(_ status: PresenceStatus) -> (text: String?, color: Color?) {
                LockdownFooter(area: area(status), line: "Recover asks for Touch ID.", palette: palette) { EmptyView() }.sentence
            }
            XCTAssertEqual(sentence(.ready).text, "Recover asks for Touch ID.")
            XCTAssertNil(sentence(.ready).color)
            XCTAssertEqual(sentence(.waiting).text, "Waiting for Touch ID")
            XCTAssertEqual(sentence(.waiting).color, palette.warn)
            XCTAssertNil(sentence(.sending).text)
            XCTAssertEqual(sentence(.failed(message: "Not confirmed.")).color, palette.danger)
            XCTAssertEqual(sentence(.refused(message: "Refused.")).text, "Refused.")
            XCTAssertEqual(sentence(.refused(message: "Refused.")).color, palette.danger)
        }
    }

    @MainActor
    func testALockdownFooterDrawsEveryStateOffscreen() throws {
        let statuses: [PresenceStatus] = [
            .ready, .waiting, .sending,
            .failed(message: "Overcoil couldn\u{2019}t confirm it was you, so nothing was sent."),
            .refused(message: "This decision needs a human-presence assertion."),
        ]
        for status in statuses {
            for palette in [EnginePalette.light, .dark] {
                let renderer = ImageRenderer(content: LockdownFooter(area: area(status), line: "Recover asks for Touch ID.", palette: palette) {
                    Button("Cancel") {}.buttonStyle(EnginePillStyle(kind: .secondary, palette: palette))
                    Button("Recover") {}.buttonStyle(EnginePillStyle(kind: .primary, palette: palette, touchID: true))
                }.frame(width: EngineMetrics.windowWidth))
                renderer.scale = 1
                XCTAssertNotNil(renderer.cgImage, "\(status)")
            }
        }
    }
}
