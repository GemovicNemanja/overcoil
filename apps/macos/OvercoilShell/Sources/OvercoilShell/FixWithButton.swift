// Fix with's split button and its menu (spec/design/core-screens.md, Fix with; the canvas
// artboards "Result Failure" and "Fix With Menu"), a self-contained part the Result window's
// footer hosts. The button and the menu draw the core's `FixWithView` and send the actions it
// carries: the main part hands the run to the default, or opens the menu when the core says it
// does; the arrow opens the menu, which asks the core to find the targets again as it opens;
// each target, "Copy fix prompt" and "Ask me each time" send their own action. What a press
// starts is the bindings' (`handOffFix`), behind the platform interface; this view starts
// nothing and decides nothing.

import OvercoilCore
import SwiftUI

/// The split button: the main part and the arrow in one primary button, the menu in a popover
/// under it.
public struct FixWithSplitButton: View {
    let fix: FixWithView
    @ObservedObject var store: ShellStore
    @SwiftUI.State private var menuOpen = false
    @Environment(\.colorScheme) private var scheme

    public init(fix: FixWithView, store: ShellStore) {
        self.fix = fix
        self.store = store
    }

    public var body: some View {
        let palette = EnginePalette.of(scheme)
        FixWithPill(
            label: fix.mainLabel,
            terminal: Self.mainIsTerminal(fix),
            palette: palette,
            main: { pressMain() },
            arrow: { openMenu() }
        )
        .disabled(fix.handing)
        .engineTooltip(fix.mainHelp)
        .popover(isPresented: $menuOpen, arrowEdge: .bottom) {
            FixWithMenu(fix: fix, palette: palette) { action in
                menuOpen = false
                store.send(action)
            }
        }
    }

    /// Whether the main part names a terminal target, which the canvas marks with its terminal
    /// glyph; a desktop app's and the menu's main part carry none.
    static func mainIsTerminal(_ fix: FixWithView) -> Bool {
        fix.mainAction != nil && fix.terminals.contains(where: \.default)
    }

    private func pressMain() {
        if let action = fix.mainAction, !fix.mainOpensMenu {
            store.send(action)
        } else {
            openMenu()
        }
    }

    private func openMenu() {
        store.send(fix.menuOpened)
        menuOpen = true
    }
}

/// The split button as the canvas draws it: one primary button, 36 high on the action fill at
/// radius 6, the main part 12 across with the terminal glyph at 16 8 before its label at 13
/// medium, a full-height hairline in the control edge, and the arrow at 16, 8 across.
struct FixWithPill: View {
    let label: String
    let terminal: Bool
    let palette: EnginePalette
    let main: () -> Void
    let arrow: () -> Void
    @Environment(\.isEnabled) private var enabled

    var body: some View {
        let ink = enabled ? palette.actionText : palette.muted
        HStack(spacing: 0) {
            Button(action: main) {
                HStack(spacing: EngineMetrics.buttonGlyphGap) {
                    if terminal {
                        EngineGlyphView(glyph: .terminal, size: EngineMetrics.labelGlyph, color: ink)
                    }
                    Text(label)
                        .engineType(13, .medium, color: ink)
                        .lineLimit(1)
                        .fixedSize()
                }
                .padding(.horizontal, EngineMetrics.buttonAcross)
                .frame(maxHeight: .infinity)
                .contentShape(Rectangle())
            }
            .buttonStyle(.wholeLabel)
            Rectangle()
                .fill(palette.controlEdge)
                .frame(width: 1)
            Button(action: arrow) {
                EngineGlyphView(glyph: .chevronDown, size: 16, color: ink)
                    .padding(.horizontal, 8)
                    .frame(maxHeight: .infinity)
                    .contentShape(Rectangle())
            }
            .buttonStyle(.wholeLabel)
            .accessibilityLabel(Text(label))
        }
        .frame(height: EngineMetrics.buttonHeight)
        .background(enabled ? palette.action : palette.raised)
        .clipShape(RoundedRectangle(cornerRadius: EngineMetrics.radiusMedium))
    }
}

/// The menu as the canvas draws it, 300 wide on the surface and 6 in: each group's note at 11
/// medium in the muted ink over its targets, 13 in the body ink, the default's row on the raised
/// fill in the ink with "Default" as a neutral badge at its end; a rule; "Copy fix prompt" after
/// its glyph; a rule; and the "Ask me each time" checkbox. Each row sends its action through
/// `send`.
struct FixWithMenu: View {
    let fix: FixWithView
    let palette: EnginePalette
    let send: (Action) -> Void

    static let width: CGFloat = 300

    var body: some View {
        VStack(alignment: .leading, spacing: 0) {
            if !fix.terminals.isEmpty {
                note(fix.terminalsLabel)
                ForEach(Array(fix.terminals.enumerated()), id: \.offset) { _, row in
                    target(row)
                }
            }
            if !fix.apps.isEmpty {
                note(fix.appsLabel)
                ForEach(Array(fix.apps.enumerated()), id: \.offset) { _, row in
                    target(row)
                }
            }
            if !fix.terminals.isEmpty || !fix.apps.isEmpty {
                divider
            }
            FixWithMenuRow(palette: palette, selected: false, action: { send(fix.copyPromptAction) }) {
                HStack(spacing: 8) {
                    EngineGlyphView(glyph: fix.copyPromptCopied ? .check : .copy, size: 16, color: palette.muted)
                    Text(fix.copyPrompt)
                        .engineType(13, color: palette.body)
                }
                // For the moment after its press it reads "Copied" with a check.
                .engineCrossfade(fix.copyPrompt)
            }
            divider
            FixWithMenuRow(palette: palette, selected: false, action: { send(fix.askEachTimeAction) }) {
                HStack(spacing: 8) {
                    FixWithCheckbox(on: fix.askEachTime, palette: palette)
                    Text(fix.askEachTimeLabel)
                        .engineType(13, color: palette.body)
                }
            }
            .accessibilityAddTraits(fix.askEachTime ? .isSelected : [])
        }
        .padding(6)
        .frame(width: Self.width, alignment: .leading)
        .background(palette.surface)
    }

    private func note(_ text: String) -> some View {
        Text(text)
            .engineType(11, .medium, color: palette.muted)
            .padding(.horizontal, 10)
            .padding(.top, 8)
            .padding(.bottom, 4)
            .accessibilityAddTraits(.isHeader)
    }

    private func target(_ row: FixWithTargetView) -> some View {
        FixWithMenuRow(palette: palette, selected: row.default, action: { send(row.action) }) {
            HStack(spacing: 8) {
                Text(row.label)
                    .engineType(13, color: row.default ? palette.ink : palette.body)
                    .lineLimit(1)
                    .frame(maxWidth: .infinity, alignment: .leading)
                if row.default {
                    FixWithDefaultBadge(word: fix.defaultLabel, palette: palette)
                }
            }
        }
    }

    private var divider: some View {
        Rectangle()
            .fill(palette.edge)
            .frame(height: 1)
            .padding(.horizontal, 4)
            .padding(.vertical, 6)
    }
}

/// "Default" as the canvas's neutral badge: 11 medium in the muted ink, 6 across and 2 down
/// inside an edge at radius 4, on the surface.
struct FixWithDefaultBadge: View {
    let word: String
    let palette: EnginePalette

    var body: some View {
        let shape = RoundedRectangle(cornerRadius: EngineMetrics.radiusSmall)
        Text(word)
            .engineType(11, .medium, color: palette.muted)
            .fixedSize()
            .padding(.horizontal, 6 + LineBox.border)
            .padding(.vertical, 2 + LineBox.border)
            .background(shape.fill(Self.fill(palette)))
            .overlay(shape.strokeBorder(palette.edge, lineWidth: 1))
    }

    static func fill(_ palette: EnginePalette) -> Color {
        palette.surface
    }
}

/// One row of the menu: 32 high and 10 across at radius 6, on the raised fill when it is the
/// default or under the pointer.
struct FixWithMenuRow<Content: View>: View {
    let palette: EnginePalette
    let selected: Bool
    let action: () -> Void
    @ViewBuilder let content: () -> Content
    @SwiftUI.State private var hovered = false

    var body: some View {
        let shape = RoundedRectangle(cornerRadius: EngineMetrics.radiusMedium)
        Button(action: action) {
            content()
                .padding(.horizontal, 10)
                .frame(maxWidth: .infinity, minHeight: 32, alignment: .leading)
                .background(shape.fill(selected || hovered ? palette.raised : Color.clear))
                .contentShape(shape)
        }
        .buttonStyle(.wholeLabel)
        .onHover { hovered = $0 }
    }
}

/// The menu's checkbox: 14 square at radius 3, inside its control edge on the surface while off,
/// and the action fill with the check glyph while on.
struct FixWithCheckbox: View {
    let on: Bool
    let palette: EnginePalette

    var body: some View {
        let shape = RoundedRectangle(cornerRadius: 3)
        ZStack {
            if on {
                shape.fill(palette.action)
                EngineGlyphView(glyph: .check, size: 12, color: palette.actionText)
            } else {
                shape.fill(Self.offFill(palette))
                shape.strokeBorder(palette.controlEdge, lineWidth: 1)
            }
        }
        .frame(width: 14, height: 14)
        .accessibilityHidden(true)
    }

    static func offFill(_ palette: EnginePalette) -> Color {
        palette.surface
    }
}

/// What the last press did, in the box under its text: the core's words, at 13 in the ink. The
/// Result window's box hosts it beside its note.
public struct FixWithDoneLine: View {
    let fix: FixWithView
    @Environment(\.colorScheme) private var scheme

    public init(fix: FixWithView) {
        self.fix = fix
    }

    public var body: some View {
        if let done = fix.done {
            Text(done)
                .engineType(13, leading: EngineLeading.standard, color: EnginePalette.of(scheme).ink)
                .fixedSize(horizontal: false, vertical: true)
                .accessibilityAddTraits(.updatesFrequently)
        }
    }
}
