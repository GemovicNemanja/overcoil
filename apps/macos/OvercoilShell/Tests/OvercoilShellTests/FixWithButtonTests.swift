// Fix with's split button and menu: its two glyphs on the canvas's grid, the terminal mark only
// on a main part that hands the run to a terminal target, "Default" readable on its neutral
// badge in both appearances, and the menu at the canvas's 300 width, a row for each target the
// core lists and none for a group it leaves empty.

import AppKit
import OvercoilCore
@testable import OvercoilShell
import SwiftUI
import XCTest

final class FixWithButtonTests: ShellTestCase {
    static func target(_ host: AgentHost, _ openIn: OpenIn, _ label: String, default isDefault: Bool = false) -> FixWithTargetView {
        let target = FixTarget(host: host, openIn: openIn)
        return FixWithTargetView(
            target: target,
            label: label,
            default: isDefault,
            action: .window(act: .fixWith(target: target))
        )
    }

    static func fix(terminals: [FixWithTargetView], apps: [FixWithTargetView], opensMenu: Bool = false) -> FixWithView {
        FixWithView(
            text: "Your agent gets this run\u{2019}s output and the command.",
            notePlaceholder: "Add a note (optional)",
            note: "",
            mainLabel: opensMenu ? "Fix with" : "Fix with Claude Code",
            mainOpensMenu: opensMenu,
            mainAction: opensMenu ? nil : .window(act: .fixWith(target: nil)),
            mainHelp: nil,
            terminalsLabel: "Starts working right away",
            terminals: terminals,
            appsLabel: "Opens with the fix ready to send",
            apps: apps,
            copyPrompt: "Copy fix prompt",
            copyPromptAction: .window(act: .copyFixPrompt),
            askEachTimeLabel: "Ask me each time",
            askEachTime: opensMenu,
            askEachTimeAction: .setAskEachTime(on: !opensMenu),
            defaultLabel: "Default",
            menuOpened: .refreshFixTargets,
            done: nil,
            handing: false
        )
    }

    func testTheGlyphsStayOnTheirGrid() {
        for glyph in [EngineGlyph.terminal, .chevronDown] {
            let grid = glyph.drawing.grid
            for part in glyph.parts {
                let box = GlyphPath.parse(part.data).boundingRect
                XCTAssertGreaterThan(box.width + box.height, 0, "\(glyph) draws something")
                XCTAssertGreaterThanOrEqual(box.minX, 0)
                XCTAssertLessThanOrEqual(box.maxX, grid)
                XCTAssertGreaterThanOrEqual(box.minY, 0)
                XCTAssertLessThanOrEqual(box.maxY, grid)
            }
        }
    }

    func testOnlyATerminalDefaultCarriesTheTerminalMark() {
        let terminal = Self.fix(
            terminals: [Self.target(.claudeCode, .terminal, "Claude Code in iTerm", default: true)],
            apps: [Self.target(.claudeCode, .app, "Claude app")]
        )
        XCTAssertTrue(FixWithSplitButton.mainIsTerminal(terminal))
        let app = Self.fix(
            terminals: [Self.target(.claudeCode, .terminal, "Claude Code in iTerm")],
            apps: [Self.target(.claudeCode, .app, "Claude app", default: true)]
        )
        XCTAssertFalse(FixWithSplitButton.mainIsTerminal(app))
        let asks = Self.fix(
            terminals: [Self.target(.claudeCode, .terminal, "Claude Code in iTerm")],
            apps: [],
            opensMenu: true
        )
        XCTAssertFalse(FixWithSplitButton.mainIsTerminal(asks))
    }

    /// "Default" is a neutral badge, the muted ink on the surface in both appearances, and the
    /// default's name is the ink on the raised fill; each reads at 4.5 to 1 or more.
    func testDefaultReadsOnItsBadgeAndRowInBothAppearances() {
        for palette in [EnginePalette.light, .dark] {
            XCTAssertGreaterThanOrEqual(EngineSurfacesTests.contrast(palette.muted, FixWithDefaultBadge.fill(palette)), 4.5)
            XCTAssertGreaterThanOrEqual(EngineSurfacesTests.contrast(palette.ink, palette.raised), 4.5)
        }
        XCTAssertEqual(FixWithDefaultBadge.fill(.light), EnginePalette.light.surface)
        XCTAssertEqual(FixWithDefaultBadge.fill(.dark), EnginePalette.dark.surface)
    }

    /// "Ask me each time" while off is an empty box on the surface, inside its control edge, in
    /// both appearances, as the canvas's Fix With Menu draws it.
    func testTheAskCheckboxIsOnTheSurfaceInBothAppearances() {
        XCTAssertEqual(FixWithCheckbox.offFill(.light), EnginePalette.light.surface)
        XCTAssertEqual(FixWithCheckbox.offFill(.dark), EnginePalette.dark.surface)
    }

    @MainActor
    func testTheMenuIsTheCanvasWidthAndGrowsWithItsTargets() {
        func height(_ fix: FixWithView) -> CGFloat {
            let view = NSHostingView(rootView: FixWithMenu(fix: fix, palette: .light) { _ in })
            let size = view.fittingSize
            XCTAssertEqual(size.width, FixWithMenu.width)
            return size.height
        }
        let none = height(Self.fix(terminals: [], apps: []))
        let one = height(Self.fix(terminals: [], apps: [Self.target(.codex, .app, "ChatGPT app")]))
        let four = height(Self.fix(
            terminals: [
                Self.target(.claudeCode, .terminal, "Claude Code in iTerm", default: true),
                Self.target(.codex, .terminal, "Codex in iTerm"),
            ],
            apps: [Self.target(.claudeCode, .app, "Claude app"), Self.target(.codex, .app, "ChatGPT app")]
        ))
        XCTAssertGreaterThan(one, none, "a group and its target add rows")
        XCTAssertGreaterThan(four, one)
    }
}
