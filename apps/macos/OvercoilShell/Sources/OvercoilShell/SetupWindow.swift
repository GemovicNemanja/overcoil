// Setup's window (spec/design/core-screens.md, onboarding; the canvas's "Setup …" artboards): the
// core's `SetupWindowView`, one page at a time. The welcome says what Overcoil is, lists the four
// steps of using it and starts setup from its footer; each of the four steps has "Step N of 4" in its title bar over the stepper, its heading, what
// the step shows, and a footer with Back and the step's forward button. Step 4 is first the
// review, whose Set up sets up everything chosen with one Touch ID, then "You're set". Every control sends the
// action the core put on it, and Touch ID is the core's effect. Closing the window sends the core's
// `closeSetup`, which undoes nothing.

import OvercoilCore
import SwiftUI

public struct SetupWindowScreen: View {
    let window: SetupWindowView
    @ObservedObject var store: ShellStore
    @Environment(\.colorScheme) private var scheme

    public init(window: SetupWindowView, store: ShellStore) {
        self.window = window
        self.store = store
    }

    var palette: EnginePalette { .of(scheme) }

    /// The window's title, which the title bar shows on a step and the window's own title holds
    /// for the system: the step's "Step N of 4", or the welcome's title, the words its heading
    /// and lockup read.
    static func title(_ window: SetupWindowView) -> String {
        if let label = window.stepLabel { return label }
        if case .welcome(let welcome) = window.body { return welcome.title }
        return ""
    }

    public var body: some View {
        VStack(spacing: 0) {
            SetupWindowBar(label: window.stepLabel, palette: palette)
            if !window.stepper.isEmpty {
                SetupStepper(reached: window.stepper, palette: palette)
            }
            EngineScrollingBody {
                switch window.body {
                case .welcome(let welcome):
                    SetupWelcomePage(welcome: welcome, palette: palette)
                case .folder(let folder):
                    SetupStepBody(heading: folder.heading, palette: palette) {
                        SetupFolderStep(folder: folder, palette: palette, store: store)
                    }
                case .connect(let connect):
                    SetupStepBody(heading: connect.heading, palette: palette) {
                        SetupConnectStep(connect: connect, palette: palette, store: store)
                    }
                case .permissions(let permissions):
                    SetupStepBody(heading: permissions.heading, palette: palette) {
                        SetupPermissionsStep(permissions: permissions, palette: palette, store: store)
                    }
                case .review(let review):
                    SetupStepBody(heading: review.heading, palette: palette) {
                        SetupReviewStep(review: review, palette: palette, store: store)
                    }
                case .ready(let ready):
                    SetupStepBody(heading: ready.heading, palette: palette) {
                        SetupReadyStep(ready: ready, palette: palette, store: store)
                    }
                }
            }
            .enginePage(window.page)
            if let footer = window.footer {
                SetupNavFooter(nav: footer, palette: palette, store: store)
            } else if case .welcome(let welcome) = window.body {
                SetupWelcomeFooter(welcome: welcome, palette: palette, store: store)
            }
        }
        .engineCanvas(width: EngineMetrics.setupWidth)
        .background(palette.pane)
        .accessibilityElement(children: .contain)
    }
}

// MARK: The frame

/// Setup's title bar: a window's 40 point bar on the surface with its rule, "Step N of 4" as its
/// title on a step and no title on the welcome.
struct SetupWindowBar: View {
    let label: String?
    let palette: EnginePalette

    var body: some View {
        EngineWindowBar(title: label ?? "", palette: palette)
    }
}

/// The stepper: four bars 4 high and 6 apart, 32 in from either side and 24 under the bar, the
/// steps reached on the action fill and the rest on the raised one.
struct SetupStepper: View {
    let reached: [Bool]
    let palette: EnginePalette

    var body: some View {
        HStack(spacing: 6) {
            ForEach(Array(reached.enumerated()), id: \.offset) { _, filled in
                // A step newly reached fills from its leading edge.
                Capsule()
                    .fill(palette.raised)
                    .overlay(alignment: .leading) {
                        GeometryReader { proxy in
                            Capsule()
                                .fill(palette.action)
                                .frame(width: filled ? proxy.size.width : 0)
                        }
                    }
                    .frame(height: 4)
                    .frame(maxWidth: .infinity)
            }
        }
        .engineAnimates(.state, value: reached)
        .padding(.horizontal, EngineMetrics.setupAcross)
        .padding(.top, 24)
        .accessibilityHidden(true)
    }
}

/// A step's body: 32 across and 24 down, its blocks 20 apart, led by its heading, the title at 22
/// semibold on a tight line over its line at 13 in the muted ink at 1.6.
struct SetupStepBody<Content: View>: View {
    let heading: SetupHeadingView
    let palette: EnginePalette
    @ViewBuilder let content: () -> Content

    var body: some View {
        VStack(alignment: .leading, spacing: EngineMetrics.setupBlockGap) {
            VStack(alignment: .leading, spacing: 8) {
                Text(heading.title)
                    .engineType(22, .semibold, leading: EngineLeading.tight, tracking: -0.5, color: palette.ink)
                    .fixedSize(horizontal: false, vertical: true)
                    .accessibilityAddTraits(.isHeader)
                Text(heading.line)
                    .engineType(13, leading: EngineLeading.relaxed, color: palette.muted)
                    .fixedSize(horizontal: false, vertical: true)
            }
            content()
        }
        .frame(maxWidth: .infinity, alignment: .leading)
        .padding(.horizontal, EngineMetrics.setupAcross)
        .padding(.vertical, 24)
    }
}

/// A step's footer on the surface under its rule, 32 across and 16 down: Back as the ghost at its
/// start and the forward button, with the Touch ID mark when it asks for Touch ID, at its end.
struct SetupNavFooter: View {
    let nav: SetupNavView
    let palette: EnginePalette
    let store: ShellStore

    var body: some View {
        HStack(spacing: 24) {
            Button(nav.backLabel) { store.send(nav.back) }
                .buttonStyle(EnginePillStyle(kind: .plain, palette: palette))
                // The ghost's padding hangs into the footer's, as the canvas pulls it 8 to the start.
                .padding(.leading, -8)
            Spacer(minLength: 0)
            Button(nav.forward.label) { store.send(nav.forward.action) }
                .buttonStyle(EnginePillStyle(kind: .primary, palette: palette, touchID: nav.forward.touchId))
                .disabled(!nav.forward.enabled)
        }
        .padding(.horizontal, EngineMetrics.setupAcross)
        .padding(.vertical, EngineMetrics.footerDown)
        .background(palette.surface)
        // The rule sits outside the padding, as the canvas's top border adds a point.
        .ruled(.top, palette.edge)
    }
}

// MARK: Shared parts

/// A setup card: a panel on the surface inside its edge at radius 8.
struct SetupCard<Content: View>: View {
    let palette: EnginePalette
    @ViewBuilder let content: () -> Content

    var body: some View {
        content()
            .frame(maxWidth: .infinity, alignment: .leading)
            .background(RoundedRectangle(cornerRadius: EngineMetrics.radiusLarge).fill(palette.surface))
            .overlay(
                RoundedRectangle(cornerRadius: EngineMetrics.radiusLarge)
                    .strokeBorder(palette.edge, lineWidth: 1)
            )
    }
}

/// A card's button on the surface inside the control edge at radius 6: a card's 32 high, 12
/// across, its label at 13 medium, or a tool card's 28 high, 10 across, at 12 medium; in the body
/// ink, led by the 14 point Touch ID mark when it asks for Touch ID, or by its own 16 point
/// `leading` glyph, and ended by a 16 point `trailing` one, each 6 from the label.
struct SetupSmallPillStyle: ButtonStyle {
    var compact = false
    var touchID = false
    var leading: EngineGlyph?
    var trailing: EngineGlyph?
    let palette: EnginePalette
    @Environment(\.isEnabled) private var enabled

    func makeBody(configuration: Configuration) -> some View {
        let ink = enabled ? palette.body : palette.muted
        return HStack(spacing: 6) {
            if touchID {
                EngineGlyphView(glyph: .touchID, size: 14, color: ink)
            } else if let leading {
                EngineGlyphView(glyph: leading, size: 16, color: ink)
            }
            configuration.label
                .engineType(compact ? 12 : 13, .medium, color: ink)
                .fixedSize()
            if let trailing {
                EngineGlyphView(glyph: trailing, size: 16, color: ink)
            }
        }
        .padding(.horizontal, (compact ? EngineMetrics.smallButtonAcross : 12) + LineBox.border)
        .frame(height: compact ? EngineMetrics.smallButtonHeight : EngineMetrics.cardButtonHeight)
        .background(RoundedRectangle(cornerRadius: EngineMetrics.radiusMedium).fill(palette.surface))
        .overlay(
            RoundedRectangle(cornerRadius: EngineMetrics.radiusMedium)
                .strokeBorder(palette.controlEdge, lineWidth: 1)
        )
        .contentShape(RoundedRectangle(cornerRadius: EngineMetrics.radiusMedium))
        .enginePressed(configuration.isPressed)
    }
}

/// A button of setup drawn as a card's button, with the Touch ID mark when it asks for Touch ID,
/// as Connect does.
struct SetupSmallButton: View {
    let button: SetupButtonView
    var compact = false
    var leading: EngineGlyph?
    var trailing: EngineGlyph?
    let palette: EnginePalette
    let store: ShellStore

    var body: some View {
        Button(button.label) { store.send(button.action) }
            .buttonStyle(SetupSmallPillStyle(
                compact: compact, touchID: button.touchId, leading: leading, trailing: trailing, palette: palette
            ))
            .disabled(!button.enabled)
    }
}

/// Why something failed, at 12 in the danger ink.
struct SetupMessage: View {
    let text: String
    let palette: EnginePalette

    var body: some View {
        Text(text)
            .engineType(12, leading: EngineLeading.standard, color: palette.danger)
            .fixedSize(horizontal: false, vertical: true)
    }
}

/// Where something stands, as its tone's badge: a check before "On", the word alone otherwise.
struct SetupStateChip: View {
    let word: String
    let tone: Tone
    let palette: EnginePalette

    var body: some View {
        let (fill, ink) = colors
        EngineBadge(text: word, glyph: tone == .success ? .check : nil, ink: ink, fill: fill)
    }

    var colors: (Color, Color) {
        switch tone {
        case .success: return (palette.okBg, palette.ok)
        case .failure: return (palette.dangerBg, palette.danger)
        case .caution: return (palette.warnBg, palette.warn)
        case .neutral: return (palette.raised, palette.muted)
        }
    }
}

// MARK: The welcome

/// The welcome, 40 in: its heading, "Welcome to" at 26 semibold tracked -0.6 and 8 after it the
/// brand's lockup, the bare coil 28 across and 6 before the wordmark at the same size, over its
/// line at 14 in the muted ink at 1.6, at most 540 wide, 8 apart; then, 24 below, the four
/// numbered steps 12 apart.
struct SetupWelcomePage: View {
    let welcome: SetupWelcomeView
    let palette: EnginePalette

    var body: some View {
        VStack(alignment: .leading, spacing: 24) {
            VStack(alignment: .leading, spacing: 8) {
                SetupWelcomeHeading(welcome: welcome, ink: palette.ink)
                Text(welcome.line)
                    .engineType(14, leading: EngineLeading.relaxed, color: palette.muted)
                    .fixedSize(horizontal: false, vertical: true)
                    .frame(maxWidth: 540, alignment: .leading)
            }
            VStack(alignment: .leading, spacing: 12) {
                ForEach(Array(welcome.steps.enumerated()), id: \.offset) { _, step in
                    SetupWelcomeStep(step: step, palette: palette)
                }
            }
        }
        .frame(maxWidth: .infinity, alignment: .leading)
        .padding(40)
    }
}

/// The welcome's heading on one line: "Welcome to" at 26 semibold tracked -0.6 on a 1.2 line, 8
/// before the brand's lockup, the bare coil 28 across stroked as the menu's head strokes it, 6
/// before the wordmark at the same size and tracking, all in `ink`. A screen reader reads the
/// core's whole title.
struct SetupWelcomeHeading: View {
    let welcome: SetupWelcomeView
    let ink: Color

    static let size: CGFloat = 26
    static let tracking: CGFloat = -0.6
    static let leading: CGFloat = 1.2
    static let coil: CGFloat = 28
    static let lockupGap: CGFloat = 8
    static let coilGap: CGFloat = 6

    var body: some View {
        HStack(alignment: .center, spacing: Self.lockupGap) {
            Text(welcome.lead)
                .engineType(Self.size, .semibold, leading: Self.leading, tracking: Self.tracking, color: ink)
                .fixedSize()
            HStack(alignment: .center, spacing: Self.coilGap) {
                BrandSpring(ink: ink, size: Self.coil, lineWidth: BrandHead.lineWidth)
                BrandWordmark(
                    wordmark: welcome.wordmark, size: Self.size, tracking: Self.tracking, leading: Self.leading,
                    color: ink
                )
            }
        }
        .accessibilityElement(children: .ignore)
        .accessibilityLabel(welcome.title)
        .accessibilityAddTraits(.isHeader)
    }
}

/// One of the welcome's steps: its number at 11 semibold in the body ink on a 20 point round
/// badge on the raised fill, 12 before its words at 14 in the body ink, both from the top.
struct SetupWelcomeStep: View {
    let step: SetupWelcomeStepView
    let palette: EnginePalette

    static let badge: CGFloat = 20

    var body: some View {
        HStack(alignment: .top, spacing: 12) {
            Text(step.number)
                .engineType(11, .semibold, leading: nil, color: palette.body)
                .fixedSize()
                .frame(width: Self.badge, height: Self.badge)
                .background(Circle().fill(palette.raised))
                .accessibilityHidden(true)
            Text(step.text)
                .engineType(14, color: palette.body)
                .fixedSize(horizontal: false, vertical: true)
                .frame(maxWidth: .infinity, alignment: .leading)
        }
        .accessibilityElement(children: .combine)
    }
}

/// The welcome's footer, a step's without Back: Get started as the primary button at its end,
/// its arrow 8 after its label.
struct SetupWelcomeFooter: View {
    let welcome: SetupWelcomeView
    let palette: EnginePalette
    let store: ShellStore

    var body: some View {
        HStack(spacing: 0) {
            Spacer(minLength: 0)
            Button { store.send(welcome.start) } label: {
                HStack(spacing: EngineMetrics.buttonGlyphGap) {
                    Text(welcome.startLabel)
                    EngineGlyphView(glyph: .arrowRight, size: EngineMetrics.labelGlyph, color: palette.actionText)
                }
            }
            .buttonStyle(EnginePillStyle(kind: .primary, palette: palette))
        }
        .padding(.horizontal, EngineMetrics.setupAcross)
        .padding(.vertical, EngineMetrics.footerDown)
        .background(palette.surface)
        .ruled(.top, palette.edge)
    }
}

// MARK: Step 1: the command folder

/// The folder's panel, its tile, its name over its path and Change while no folder is
/// registered, then the example's checkbox and why a registration failed.
struct SetupFolderStep: View {
    let folder: SetupFolderView
    let palette: EnginePalette
    let store: ShellStore

    var body: some View {
        VStack(alignment: .leading, spacing: EngineMetrics.setupBlockGap) {
            SetupCard(palette: palette) {
                HStack(spacing: 12) {
                    EngineGlyphView(glyph: .folder, size: 20, color: palette.body)
                        .frame(width: 32, height: 32)
                        .background(RoundedRectangle(cornerRadius: EngineMetrics.radiusMedium).fill(palette.raised))
                        .accessibilityHidden(true)
                    VStack(alignment: .leading, spacing: 0) {
                        Text(folder.name).engineType(13, .medium, color: palette.ink)
                        HStack(spacing: 6) {
                            Text(folder.path).engineType(12, mono: true, color: palette.muted)
                            if let state = folder.state {
                                Text(state).engineType(12, color: palette.muted)
                            }
                        }
                    }
                    .accessibilityElement(children: .combine)
                    Spacer(minLength: 0)
                    if let change = folder.change {
                        SetupSmallButton(button: change, palette: palette, store: store)
                    }
                }
                .padding(.horizontal, 16 + LineBox.border)
                .padding(.vertical, 14 + LineBox.border)
            }
            if let example = folder.example {
                SetupCheckbox(check: example, palette: palette, store: store)
            }
            // Keeping Overcoil up to date takes the example's checkbox until the canvas draws
            // its own control (spec/design/core-screens.md, updates).
            if let autoUpdate = folder.autoUpdate {
                SetupCheckbox(check: autoUpdate, palette: palette, store: store)
            }
            if let lowRisk = folder.lowRisk {
                SetupCheckbox(check: lowRisk, palette: palette, store: store)
            }
            if let message = folder.message {
                SetupMessage(text: message, palette: palette)
            }
        }
    }
}

/// A checkbox: the 16 point box at radius 4, ticked on the action fill, or on the surface inside
/// the control edge, 12 before its title at 13 medium over its line at 12 in the muted ink, and the
/// note a choice has 8 under that, drawn as the line is.
struct SetupCheckbox: View {
    let check: SetupCheckView
    let palette: EnginePalette
    let store: ShellStore

    var body: some View {
        Button { store.send(check.toggle) } label: {
            HStack(alignment: .top, spacing: 12) {
                ZStack {
                    if check.checked {
                        RoundedRectangle(cornerRadius: EngineMetrics.radiusSmall).fill(palette.action)
                        EngineGlyphView(glyph: .check, size: 14, color: palette.actionText)
                    } else {
                        RoundedRectangle(cornerRadius: EngineMetrics.radiusSmall).fill(palette.surface)
                        RoundedRectangle(cornerRadius: EngineMetrics.radiusSmall).strokeBorder(palette.controlEdge, lineWidth: 1)
                    }
                }
                .frame(width: 16, height: 16)
                .engineCrossfade(check.checked)
                .padding(.top, 2)
                VStack(alignment: .leading, spacing: 2) {
                    Text(check.title).engineType(13, .medium, color: palette.ink)
                    Text(check.line)
                        .engineType(12, color: palette.muted)
                        .fixedSize(horizontal: false, vertical: true)
                    if let note = check.note {
                        Text(note)
                            .engineType(12, color: palette.muted)
                            .fixedSize(horizontal: false, vertical: true)
                            .padding(.top, 6)
                    }
                }
                Spacer(minLength: 0)
            }
            .contentShape(Rectangle())
        }
        .buttonStyle(.wholeLabel)
        .accessibilityElement(children: .combine)
        .accessibilityAddTraits(check.checked ? .isSelected : [])
    }
}

// MARK: Step 2: connect your tools

/// A card per tool in two columns 12 apart (`SetupCardGrid`), Raycast's folder while Raycast is
/// connected, the restart notes, "Let agents run low-risk commands" and "Your agent", 20 apart.
struct SetupConnectStep: View {
    let connect: SetupConnectView
    let palette: EnginePalette
    let store: ShellStore

    var body: some View {
        VStack(alignment: .leading, spacing: EngineMetrics.setupBlockGap) {
            SetupCardGrid(spacing: SetupCardGrid.gap) {
                ForEach(Array(connect.cards.enumerated()), id: \.offset) { _, card in
                    SetupToolCard(card: card, palette: palette, store: store)
                }
            }
            if let folder = connect.raycastFolder {
                RaycastFolderBox(folder: folder, palette: palette) { store.send($0) }
                    .engineTransition(.reveal)
            }
            ForEach(Array(connect.notes.enumerated()), id: \.offset) { _, note in
                Text(note)
                    .engineType(12, color: palette.muted)
                    .fixedSize(horizontal: false, vertical: true)
            }
            AgentRunsRow(view: connect.agentRuns, palette: palette) { store.send($0) }
            if let agent = connect.agent {
                SetupAgentChoice(agent: agent, palette: palette, store: store)
            }
        }
        .engineAnimates(.reveal, value: connect.raycastFolder != nil)
    }
}

/// The connect step's cards two to a row, `spacing` apart both ways, each column half the width
/// less the gap, and every card as tall as the tallest one at that width: the grid is as tall as
/// its rows, whatever height it is offered, so no row spreads apart from the next and every card
/// keeps one height.
struct SetupCardGrid: Layout {
    static let gap: CGFloat = 12
    static let columns = 2

    var spacing: CGFloat

    /// Each column's width in `width`.
    func column(_ width: CGFloat) -> CGFloat {
        max(0, (width - spacing * CGFloat(Self.columns - 1)) / CGFloat(Self.columns))
    }

    /// The one height every card takes: the tallest card's own at the column's width.
    func cell(_ subviews: Subviews, column: CGFloat) -> CGFloat {
        subviews.map { $0.sizeThatFits(ProposedViewSize(width: column, height: nil)).height }.max() ?? 0
    }

    func rows(_ count: Int) -> Int {
        (count + Self.columns - 1) / Self.columns
    }

    func sizeThatFits(proposal: ProposedViewSize, subviews: Subviews, cache: inout ()) -> CGSize {
        let width = proposal.width ?? EngineMetrics.setupWidth - 2 * EngineMetrics.setupAcross
        let rows = rows(subviews.count)
        guard rows > 0 else { return CGSize(width: width, height: 0) }
        let cell = cell(subviews, column: column(width))
        return CGSize(width: width, height: cell * CGFloat(rows) + spacing * CGFloat(rows - 1))
    }

    func placeSubviews(in bounds: CGRect, proposal: ProposedViewSize, subviews: Subviews, cache: inout ()) {
        let column = column(bounds.width)
        let cell = cell(subviews, column: column)
        for (index, subview) in subviews.enumerated() {
            let x = bounds.minX + CGFloat(index % Self.columns) * (column + spacing)
            let y = bounds.minY + CGFloat(index / Self.columns) * (cell + spacing)
            subview.place(
                at: CGPoint(x: x, y: y), anchor: .topLeading, proposal: ProposedViewSize(width: column, height: cell)
            )
        }
    }
}

/// A tool's card, at least 64 high, 16 across and 12 down, filling the height its grid gives it:
/// its name at 13 medium over where it stands at 12 in its tone on one line, cut short at its end
/// when it doesn't fit, how far an install has come, why a press failed, and its one action, or a
/// check in the success ink once connected.
struct SetupToolCard: View {
    let card: SetupToolCardView
    let palette: EnginePalette
    let store: ShellStore

    static let minHeight: CGFloat = 64

    /// What the card's end shows: its button, its check that takes the choice back, the check
    /// of a connected tool, or nothing.
    static func end(_ card: SetupToolCardView) -> String {
        if let button = card.button { return "button " + button.label }
        if card.unchoose != nil { return "unchoose" }
        return card.connected ? "connected" : "none"
    }

    var body: some View {
        SetupCard(palette: palette) {
            HStack(spacing: 12) {
                VStack(alignment: .leading, spacing: 0) {
                    Text(card.name).engineType(13, .medium, color: palette.ink)
                    Text(card.status)
                        .engineType(12, color: statusInk)
                        .lineLimit(1)
                        .truncationMode(.tail)
                        .engineTooltip(card.status)
                    if let progress = card.progress {
                        SetupProgressBar(percent: progress, palette: palette)
                            .padding(.top, 6)
                    }
                    if let detail = card.detail {
                        Text(detail)
                            .engineType(12, leading: EngineLeading.standard, color: palette.muted)
                            .fixedSize(horizontal: false, vertical: true)
                            .padding(.top, 4)
                    }
                }
                .accessibilityElement(children: .combine)
                Spacer(minLength: 0)
                // A connected card that still offers something, as Stream Deck's does while the
                // plugin isn't the bundle's, shows its button in the check's place.
                Group {
                if let button = card.button {
                    SetupSmallButton(button: button, compact: true, palette: palette, store: store)
                } else if let unchoose = card.unchoose {
                    // A chosen tool's check takes the choice back; its name is its tooltip.
                    Button { store.send(unchoose.action) } label: {
                        EngineGlyphView(glyph: .check, size: 16, color: palette.ok)
                            .contentShape(Rectangle())
                    }
                    .buttonStyle(.wholeLabel)
                    .engineTooltip(unchoose.label)
                    .accessibilityLabel(unchoose.label)
                } else if card.connected {
                    EngineGlyphView(glyph: .check, size: 16, color: palette.ok)
                        .accessibilityHidden(true)
                }
                }
                // Its check fades in as the tool is chosen or connected, in place of its button.
                .engineCrossfade(Self.end(card))
            }
            .padding(.horizontal, 16 + LineBox.border)
            .padding(.vertical, 12 + LineBox.border)
            // The card fills its cell inside its own background, so the cards of a grid match.
            .frame(minHeight: Self.minHeight, maxHeight: .infinity, alignment: .leading)
        }
    }

    var statusInk: Color {
        switch card.tone {
        case .success: return palette.ok
        case .failure: return palette.danger
        case .caution: return palette.warn
        case .neutral: return palette.muted
        }
    }
}

/// How far an install has come: the action fill over a 4 point raised track.
struct SetupProgressBar: View {
    let percent: UInt32
    let palette: EnginePalette

    var body: some View {
        GeometryReader { proxy in
            ZStack(alignment: .leading) {
                Capsule().fill(palette.raised)
                Capsule()
                    .fill(palette.action)
                    .frame(width: proxy.size.width * CGFloat(min(percent, 100)) / 100)
            }
        }
        // It eases toward its value with no bounce, so it never runs backward.
        .engineAnimates(.state, value: percent)
        .frame(height: 4)
        .accessibilityHidden(true)
    }
}

/// The switch that lets an agent run low-risk commands, wherever it is drawn: Graphite's switch,
/// which sends the core's toggle, heard as its title, what it lets the agent do and whether it is
/// on, and off its press while the core says it can't be turned.
struct AgentRunsSwitch: View {
    let view: AgentRunsSwitchView
    let palette: EnginePalette
    let send: (Action) -> Void

    var body: some View {
        Button { send(view.toggle) } label: {
            EngineSwitchLook(on: view.on, palette: palette)
                .contentShape(Capsule())
        }
        .buttonStyle(.wholeLabel)
        .disabled(!view.enabled)
        .accessibilityLabel(view.title)
        .accessibilityHint(view.detail)
        .accessibilityAddTraits(view.on ? [.isToggle, .isSelected] : .isToggle)
    }
}

/// "Let agents run low-risk commands" in a panel, 16 across and 14 down: its title at 13 medium,
/// what it lets the agent hosts do at 12 in the muted ink, and Graphite's switch 24 after them,
/// which sends the core's toggle; the core says whether it is on. Setup's connect step and an
/// agent's own Connect page show it.
struct AgentRunsRow: View {
    let view: AgentRunsSwitchView
    let palette: EnginePalette
    let send: (Action) -> Void

    var body: some View {
        HStack(alignment: .top, spacing: 24) {
            VStack(alignment: .leading, spacing: 2) {
                Text(view.title).engineType(13, .medium, color: palette.ink)
                Text(view.detail)
                    .engineType(12, color: palette.muted)
                    .fixedSize(horizontal: false, vertical: true)
            }
            .frame(maxWidth: .infinity, alignment: .leading)
            .accessibilityHidden(true)
            AgentRunsSwitch(view: view, palette: palette, send: send)
                .padding(.top, 2)
        }
        .padding(.horizontal, 16 + LineBox.border)
        .padding(.vertical, 14 + LineBox.border)
        .background(RoundedRectangle(cornerRadius: EngineMetrics.radiusLarge).fill(palette.surface))
        .overlay(RoundedRectangle(cornerRadius: EngineMetrics.radiusLarge).strokeBorder(palette.edge, lineWidth: 1))
    }
}

/// "Your agent" in a panel: its title and line, and the menu of the targets found as a 36 high
/// field on the surface inside the control edge, the default's name at 13 and a chevron, each
/// target sending the core's pick.
struct SetupAgentChoice: View {
    let agent: AgentChoiceView
    let palette: EnginePalette
    let store: ShellStore

    var body: some View {
        HStack(spacing: 24) {
            VStack(alignment: .leading, spacing: 2) {
                Text(agent.title).engineType(13, .medium, color: palette.ink)
                Text(agent.line)
                    .engineType(12, color: palette.muted)
                    .fixedSize(horizontal: false, vertical: true)
            }
            .frame(maxWidth: .infinity, alignment: .leading)
            Menu {
                options
            } label: {
                HStack(spacing: 8) {
                    Text(agent.value).engineType(13, color: palette.ink).fixedSize()
                    EngineGlyphView(glyph: .chevronDown, size: 16, color: palette.muted)
                }
                .contentShape(Rectangle())
            }
            .menuStyle(.button)
            .buttonStyle(.plain)
            .menuIndicator(.hidden)
            .fixedSize()
            // The field is drawn round the menu, since a menu's own label is inset and clipped.
            .padding(.horizontal, 12 + LineBox.border)
            .frame(height: EngineMetrics.buttonHeight)
            // The dark page sets the field on the inset fill, the light one on the surface.
            .background(
                RoundedRectangle(cornerRadius: EngineMetrics.radiusMedium)
                    .fill(palette.dark ? palette.inset : palette.surface)
            )
            .overlay(
                RoundedRectangle(cornerRadius: EngineMetrics.radiusMedium)
                    .strokeBorder(palette.controlEdge, lineWidth: 1)
            )
            .contentShape(RoundedRectangle(cornerRadius: EngineMetrics.radiusMedium))
            .accessibilityLabel(agent.title)
            .accessibilityValue(agent.value)
        }
        .padding(.horizontal, 16 + LineBox.border)
        .padding(.vertical, 14 + LineBox.border)
        .background(RoundedRectangle(cornerRadius: EngineMetrics.radiusLarge).fill(palette.surface))
        .overlay(RoundedRectangle(cornerRadius: EngineMetrics.radiusLarge).strokeBorder(palette.edge, lineWidth: 1))
    }

    /// The menu's items, the default target ticked.
    var options: some View {
        ForEach(Array(agent.options.enumerated()), id: \.offset) { _, option in
            Button { store.send(option.action) } label: {
                if option.default {
                    Label(option.label, systemImage: "checkmark")
                } else {
                    Text(option.label)
                }
            }
        }
    }
}

// MARK: Step 3: permissions

/// The permissions in one panel, a rule between rows.
struct SetupPermissionsStep: View {
    let permissions: SetupPermissionsView
    let palette: EnginePalette
    let store: ShellStore

    var body: some View {
        SetupCard(palette: palette) {
            VStack(spacing: 0) {
                ForEach(Array(permissions.rows.enumerated()), id: \.offset) { index, row in
                    if index > 0 {
                        Rectangle().fill(palette.edge).frame(height: 1)
                    }
                    rowView(row)
                }
            }
            .padding(LineBox.border)
        }
    }

    /// A permission's row, 20 across and 16 down: its title at 13 medium over what it is for at
    /// 12 in the muted ink, then where it stands as its badge and its button, the one that opens
    /// System Settings ended by the external-link glyph.
    func rowView(_ row: SetupPermissionRowView) -> some View {
        HStack(spacing: 24) {
            VStack(alignment: .leading, spacing: 2) {
                Text(row.title).engineType(13, .medium, color: palette.ink)
                Text(row.detail)
                    .engineType(12, color: palette.muted)
                    .fixedSize(horizontal: false, vertical: true)
            }
            .frame(maxWidth: .infinity, alignment: .leading)
            .accessibilityElement(children: .combine)
            if let state = row.state {
                SetupStateChip(word: state, tone: row.tone, palette: palette)
            }
            if let button = row.button {
                SetupSmallButton(
                    button: button, trailing: row.opensSettings ? .externalLink : nil, palette: palette, store: store
                )
            }
        }
        .padding(.horizontal, 20)
        .padding(.vertical, 16)
    }
}

// MARK: Step 4: you're set

/// The example's panel with Try it, then the next steps under "Then".
/// The review: what Set up sets up, as the decision window's property list draws a page's
/// facts, and under it why the last Set up set nothing up.
struct SetupReviewStep: View {
    let review: SetupReviewView
    let palette: EnginePalette
    let store: ShellStore

    var body: some View {
        VStack(alignment: .leading, spacing: 8) {
            EngineFactsBox(rows: review.rows, palette: palette, send: { store.send($0) })
            if let message = review.message {
                SetupMessage(text: message, palette: palette)
            }
        }
    }
}

struct SetupReadyStep: View {
    let ready: SetupReadyView
    let palette: EnginePalette
    let store: ShellStore

    var body: some View {
        VStack(alignment: .leading, spacing: EngineMetrics.setupBlockGap) {
            if let example = ready.example {
                VStack(alignment: .leading, spacing: 8) {
                    SetupCard(palette: palette) {
                        HStack(spacing: 16) {
                            VStack(alignment: .leading, spacing: 2) {
                                Text(example.title).engineType(13, .medium, color: palette.ink)
                                Text(example.line)
                                    .engineType(12, color: palette.muted)
                                    .fixedSize(horizontal: false, vertical: true)
                            }
                            .accessibilityElement(children: .combine)
                            Spacer(minLength: 0)
                            SetupSmallButton(button: example.tryIt, leading: .play, palette: palette, store: store)
                        }
                        .padding(.horizontal, 16 + LineBox.border)
                        .padding(.vertical, 14 + LineBox.border)
                    }
                    if let message = example.message {
                        SetupMessage(text: message, palette: palette)
                    }
                }
            }
            if !ready.ideas.isEmpty {
                VStack(alignment: .leading, spacing: 10) {
                    if let then = ready.thenLabel {
                        Text(then)
                            .engineType(11, .medium, color: palette.muted)
                            .accessibilityAddTraits(.isHeader)
                    }
                    ForEach(Array(ready.ideas.enumerated()), id: \.offset) { _, idea in
                        HStack(spacing: 10) {
                            EngineGlyphView(glyph: Self.glyph(idea.icon), size: 16, color: palette.muted)
                            Text(idea.text)
                                .engineType(13, color: palette.body)
                                .fixedSize(horizontal: false, vertical: true)
                        }
                    }
                }
            }
        }
    }

    static func glyph(_ icon: SetupIdeaIcon) -> EngineGlyph {
        switch icon {
        case .agent: return .terminal
        case .raycast: return .command
        case .streamDeck: return .grid
        }
    }
}
