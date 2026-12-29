// The parts every engine app window shares, as the Graphite pages draw them: the 40 point title bar
// with its title and the decision window's pager, the footer with its one sentence and its
// buttons, panels, badges, the property list, the box of what a client can and can't do, the code
// box, notices, and a line of the core's parts in a palette's colors. A part draws the words the
// core gave it and sends the actions the core put on it; it decides nothing from a label.

import OvercoilCore
import SwiftUI

/// Whether a window's own controls are drawn as the canvas draws them: three dots in the title
/// bar's start. A real window shows macOS's controls there instead, so the app leaves the slot
/// empty and the offscreen snapshots draw the dots.
private struct DrawsWindowControlsKey: EnvironmentKey {
    static let defaultValue = false
}

extension EnvironmentValues {
    var engineDrawsWindowControls: Bool {
        get { self[DrawsWindowControlsKey.self] }
        set { self[DrawsWindowControlsKey.self] = newValue }
    }
}

/// The palette of the appearance a view is drawn in.
struct EnginePaletteReader<Content: View>: View {
    @Environment(\.colorScheme) private var scheme
    let content: (EnginePalette) -> Content

    init(@ViewBuilder content: @escaping (EnginePalette) -> Content) {
        self.content = content
    }

    var body: some View {
        content(EnginePalette.of(scheme))
    }
}

// MARK: Lines of the core's parts

enum EngineLine {
    /// A row tone's ink in `palette`.
    static func tone(_ tone: RowTone, _ palette: EnginePalette) -> Color {
        switch tone {
        case .proposed: return palette.accent
        case .attention: return palette.attention
        case .failing: return palette.failure
        case .done: return palette.success
        case .neutral: return palette.secondary
        }
    }

    /// The core's parts as one text in `color`, each part in its own tone where it carries one,
    /// quoted data in the monospaced face at `size` less one.
    static func text(_ parts: [StatusPart], size: CGFloat, color: Color, palette: EnginePalette) -> Text {
        zip(parts, StatusLine.strings(parts)).reduce(Text("")) { line, pair in
            let (part, string) = pair
            if let own = StatusLine.tone(part) {
                return line + Text(string).foregroundColor(tone(own, palette))
            }
            if case .code = part {
                return line + Text(string).font(EngineFont.mono(size - 1)).foregroundColor(color)
            }
            return line + Text(string).foregroundColor(color)
        }
    }
}

// MARK: The title bar

/// A window's title bar: on the surface, 40 high with its rule, the window controls' slot, the
/// title centered at 13 medium and, for the decision window, the pager at its end.
struct EngineWindowBar: View {
    let title: String
    var pager: EnginePager?
    let palette: EnginePalette
    @Environment(\.engineDrawsWindowControls) private var drawsControls

    var body: some View {
        HStack(spacing: 0) {
            HStack(spacing: 8) {
                if drawsControls {
                    ForEach(0..<3, id: \.self) { _ in
                        Circle()
                            .fill(palette.raised)
                            .overlay(Circle().strokeBorder(palette.edge, lineWidth: 1))
                            .frame(width: 12, height: 12)
                    }
                }
            }
            .frame(width: EngineMetrics.barSlot, alignment: .leading)
            .accessibilityHidden(true)
            Spacer(minLength: 0)
            Text(title)
                .engineType(13, .medium, color: palette.ink)
                .accessibilityAddTraits(.isHeader)
            Spacer(minLength: 0)
            Group {
                if let pager {
                    pager
                } else {
                    Color.clear.frame(height: 1)
                }
            }
            .frame(width: EngineMetrics.barSlot, alignment: .trailing)
        }
        .padding(.horizontal, 16)
        .frame(height: EngineMetrics.barHeight)
        .background(palette.surface)
        // The bar is 40 with its rule, as the canvas's fixed height holds its bottom border.
        .overlay(alignment: .bottom) {
            Rectangle().fill(palette.edge).frame(height: 1)
        }
    }
}

/// The decision window's pager: "N of M" at 12 in the muted ink between two 16 point chevrons,
/// the one with nowhere to go at 40% opacity and off.
struct EnginePager: View {
    let position: String
    let previousLabel: String
    let previous: Action?
    let nextLabel: String
    let next: Action?
    let palette: EnginePalette
    let send: (Action) -> Void

    var body: some View {
        HStack(spacing: 6) {
            arrow(.chevronLeft, label: previousLabel, action: previous)
            Text(position)
                .engineType(12, color: palette.muted)
                .fixedSize()
                .engineNumber(position)
            arrow(.chevronRight, label: nextLabel, action: next)
        }
    }

    func arrow(_ glyph: EngineGlyph, label: String, action: Action?) -> some View {
        Button {
            if let action { send(action) }
        } label: {
            EngineGlyphView(glyph: glyph, size: 16, color: palette.muted)
                .contentShape(Rectangle())
        }
        .buttonStyle(.wholeLabel)
        .opacity(action == nil ? 0.4 : 1)
        .disabled(action == nil)
        .accessibilityLabel(label)
    }
}

// MARK: Buttons

/// A window's button, as the Graphite pages draw it: 36 high at radius 6, 12 across with its
/// 1 point edge, its glyph 15 square and 8 before its label at 13 medium. The decision's is on the
/// action fill in the action text; the second choice is on the surface inside the control edge in
/// the body ink; a destructive one is on the danger fill in the text on danger; and a plain one
/// (a ghost) has no frame and 8 across. One that is off keeps its frame in the muted ink, and a
/// decision that is off sits on the raised fill.
struct EnginePillStyle: ButtonStyle {
    enum Kind {
        case primary
        case secondary
        /// A choice that stops or deletes something.
        case stopping
        /// Unframed: the stop question's Cancel and a footer's link.
        case plain
    }

    let kind: Kind
    let palette: EnginePalette
    var touchID = false
    @Environment(\.isEnabled) private var enabled

    func makeBody(configuration: Configuration) -> some View {
        let look = self.look
        return HStack(spacing: EngineMetrics.buttonGlyphGap) {
            if touchID {
                EngineGlyphView(glyph: .touchID, size: EngineMetrics.buttonGlyph, color: look.ink)
            }
            configuration.label
                .engineType(13, .medium, color: look.ink)
                .fixedSize()
        }
        .padding(.horizontal, kind == .plain ? 8 : EngineMetrics.buttonAcross + LineBox.border)
        .frame(height: EngineMetrics.buttonHeight)
        .background(RoundedRectangle(cornerRadius: EngineMetrics.radiusMedium).fill(look.fill))
        .overlay(RoundedRectangle(cornerRadius: EngineMetrics.radiusMedium).strokeBorder(look.edge, lineWidth: 1))
        .contentShape(RoundedRectangle(cornerRadius: EngineMetrics.radiusMedium))
        .enginePressed(configuration.isPressed)
    }

    var look: (fill: Color, edge: Color, ink: Color) {
        switch kind {
        case .primary:
            return enabled ? (palette.action, palette.action, palette.actionText) : (palette.raised, palette.raised, palette.muted)
        case .secondary:
            return (palette.surface, palette.controlEdge, enabled ? palette.body : palette.muted)
        case .stopping:
            return enabled ? (palette.dangerFill, palette.dangerFill, palette.onDanger) : (palette.raised, palette.raised, palette.muted)
        case .plain:
            return (.clear, .clear, enabled ? palette.body : palette.muted)
        }
    }
}

// MARK: The footer

/// A window's footer: on the surface under its rule, 24 across and 16 down, its one sentence at
/// 12 in the muted ink at 1.5, at most 240 wide unless the page says otherwise,
/// at its start, and its buttons, 8 apart, at its end.
struct EngineFooter<Buttons: View>: View {
    var note: String?
    var noteColor: Color?
    var noteWidth: CGFloat = EngineMetrics.footerNoteWidth
    /// The note's own drawing, when its lines aren't broken by its width alone.
    var alreadyRunning: AlreadyRunningView?
    let palette: EnginePalette
    @ViewBuilder let buttons: () -> Buttons

    var body: some View {
        HStack(spacing: 24) {
            if let alreadyRunning {
                EngineAlreadyRunningNote(view: alreadyRunning, palette: palette)
                    .frame(maxWidth: noteWidth, alignment: .leading)
                    .engineTransition(.state)
            } else if let note, !note.isEmpty {
                // Broken greedily, as the canvas breaks it: SwiftUI's own text would carry a word
                // down to keep the last one company.
                GreedyText(note, size: 12, multiple: EngineLeading.normal)
                    .foregroundStyle(noteColor ?? palette.muted)
                    .frame(maxWidth: noteWidth, alignment: .leading)
                    .fixedSize(horizontal: false, vertical: true)
                    // Fades in and out; a new sentence takes its place at once, since greedy
                    // text measured inside a crossfade's stack lays out taller.
                    .engineTransition(.state)
            }
            Spacer(minLength: 0)
            HStack(spacing: 8) {
                buttons()
            }
        }
        .engineAnimates(.state, value: note)
        .padding(.horizontal, EngineMetrics.bodyAcross)
        .padding(.vertical, EngineMetrics.footerDown)
        .background(palette.surface)
        // The rule sits outside the padding, as the canvas's top border adds a point.
        .ruled(.top, palette.edge)
    }
}

/// The footer's note for an offer whose command is already running: each sentence on its own line,
/// a long title cut at its end so the first keeps to one.
struct EngineAlreadyRunningNote: View {
    let view: AlreadyRunningView
    let palette: EnginePalette

    var body: some View {
        VStack(alignment: .leading, spacing: 0) {
            HStack(spacing: 0) {
                line(view.command).truncationMode(.tail)
                line(view.runs).fixedSize()
            }
            line(view.both)
        }
        .accessibilityElement(children: .ignore)
        .accessibilityLabel("\(view.command)\(view.runs) \(view.both)")
    }

    func line(_ words: String) -> some View {
        Text(words)
            .engineType(12, leading: EngineLeading.normal, color: palette.muted)
            .lineLimit(1)
    }
}

/// A window's footer with a secondary button on its left, as the Commands window's Add folder
/// sits: the button at 36 high led by its 18 point glyph in the body ink, the refusal or failure
/// note beside it, and Done on the right.
struct EngineLeadingFooter: View {
    let lead: WindowButtonView
    let glyph: EngineGlyph
    var note: String?
    var noteColor: Color?
    let done: WindowButtonView
    let palette: EnginePalette
    let send: (Action) -> Void

    var body: some View {
        HStack(spacing: 16) {
            Button { send(lead.action) } label: {
                HStack(spacing: EngineMetrics.buttonGlyphGap) {
                    EngineGlyphView(glyph: glyph, size: EngineMetrics.secondaryGlyph,
                                    color: lead.off ? palette.muted : palette.body)
                    Text(lead.label)
                }
            }
            .buttonStyle(EnginePillStyle(kind: .secondary, palette: palette))
            .disabled(lead.off)
            .accessibilityHint(lead.touchIdLabel ?? "")
            if let note {
                Text(note)
                    .engineType(12, leading: EngineLeading.normal, color: noteColor ?? palette.muted)
                    .fixedSize(horizontal: false, vertical: true)
                    .engineCrossfade(note)
                    .engineTransition(.state)
            }
            Spacer(minLength: 0)
            EngineWindowButton(button: done, kind: .primary, palette: palette, send: send)
                .keyboardShortcut(.cancelAction)
        }
        .engineAnimates(.state, value: note)
        .padding(.horizontal, EngineMetrics.bodyAcross)
        .padding(.vertical, EngineMetrics.footerDown)
        .background(palette.surface)
        .ruled(.top, palette.edge)
    }
}

// MARK: Boxes

/// A panel: on the surface inside its 1 point edge, at radius 8.
struct EngineBox<Content: View>: View {
    let palette: EnginePalette
    @ViewBuilder let content: () -> Content

    var body: some View {
        content()
            .frame(maxWidth: .infinity, alignment: .leading)
            .background(palette.surface)
            .clipShape(RoundedRectangle(cornerRadius: EngineMetrics.radiusLarge))
            .overlay(
                RoundedRectangle(cornerRadius: EngineMetrics.radiusLarge)
                    .strokeBorder(palette.edge, lineWidth: 1)
            )
    }
}

/// A badge: a tone's words at 11 medium on its fill at radius 4, 8 across and 4 down (6 and 2
/// compact, as a note's badge beside a value is), led by a 14 point glyph 6 before them when it
/// has one.
struct EngineBadge: View {
    let text: String
    var glyph: EngineGlyph?
    let ink: Color
    let fill: Color
    var compact = false
    /// Whether its glyph is the loader turning, as a run under way's chip draws it.
    var spins = false

    var body: some View {
        HStack(spacing: 6) {
            if let glyph {
                if spins {
                    EngineGlyphView(glyph: glyph, size: 14, color: ink).engineSpinning()
                } else {
                    EngineGlyphView(glyph: glyph, size: 14, color: ink)
                }
            }
            Text(text)
                .engineType(11, .medium, color: ink)
                .fixedSize()
        }
        .padding(.horizontal, compact ? 6 : 8)
        .padding(.vertical, compact ? 2 : 4)
        .background(RoundedRectangle(cornerRadius: EngineMetrics.radiusSmall).fill(fill))
        .accessibilityElement(children: .combine)
    }

    /// A row tone's badge colors in `palette`: its ink on its fill, the neutral one muted on the
    /// raised fill.
    static func colors(_ tone: RowTone, _ palette: EnginePalette) -> (ink: Color, fill: Color) {
        switch tone {
        case .done: return (palette.ok, palette.okBg)
        case .attention: return (palette.warn, palette.warnBg)
        case .failing: return (palette.danger, palette.dangerBg)
        case .proposed, .neutral: return (palette.muted, palette.raised)
        }
    }

    /// A note's badge colors: a tone's, and the neutral one in the body ink on the raised fill,
    /// as "Overcoil creates it" is drawn.
    static func noteColors(_ tone: RowTone, _ palette: EnginePalette) -> (ink: Color, fill: Color) {
        tone == .neutral ? (palette.body, palette.raised) : colors(tone, palette)
    }

    /// The mark a marked badge leads with: a check for a done tone, a cross for a failing one.
    static func mark(_ tone: RowTone) -> EngineGlyph? {
        switch tone {
        case .done: return .check
        case .failing: return .close
        default: return nil
        }
    }
}

/// The property list: one row per fact in a panel, 20 across and 16 down, the rows 12 apart with
/// no rule between them, each its label at 13 in the muted ink at its start and its values at its
/// end: Overcoil's words at 13 in the body ink, quoted data in the monospaced face at 12, a toned
/// value as its tone's badge, each with its note at 12 in the muted ink beside it.
struct EngineFactsBox: View {
    let rows: [FactRowView]
    let palette: EnginePalette
    let send: (Action) -> Void

    var body: some View {
        EngineBox(palette: palette) {
            VStack(alignment: .leading, spacing: EngineMetrics.factGap) {
                ForEach(Array(rows.enumerated()), id: \.offset) { _, row in
                    factRow(row)
                }
            }
            .padding(.horizontal, EngineMetrics.factAcross)
            .padding(.vertical, EngineMetrics.factDown)
        }
    }

    func factRow(_ row: FactRowView) -> some View {
        // A value with a line under it holds its row's items to the top, as the canvas's
        // Schedule row with its next run does.
        let tall = row.values.contains { !$0.nextLine.isEmpty }
        return HStack(alignment: tall ? .top : .center, spacing: EngineMetrics.propertyGap) {
            Text(row.label)
                .engineType(13, color: palette.muted)
                .fixedSize()
            Spacer(minLength: 0)
            VStack(alignment: .trailing, spacing: 4) {
                ForEach(Array(row.values.enumerated()), id: \.offset) { _, value in
                    EngineFactValue(value: value, palette: palette, send: send)
                }
            }
        }
        .accessibilityElement(children: .combine)
    }
}

/// One value of a fact row, with its note beside it and any line under it; a value the core put an action on is a
/// button that sends it.
struct EngineFactValue: View {
    let value: FactValueView
    let palette: EnginePalette
    let send: (Action) -> Void

    /// Whether the value's note is words beside it, as a schedule's missed-run policy is, rather
    /// than a badge: the value then stays whole on its line, a timing never broken mid-phrase,
    /// and the words wrap beside it where the row is too narrow for both.
    static func keepsWhole(_ value: FactValueView) -> Bool {
        value.note != nil && value.noteTone == nil && value.tone == nil
    }

    var body: some View {
        VStack(alignment: .trailing, spacing: 2) {
            // The timing and its note share a baseline above a next run, as the canvas sets them;
            // a value and its badge stay centred.
            HStack(alignment: value.nextLine.isEmpty ? .center : .firstTextBaseline, spacing: 8) {
                if let action = value.action {
                    Button { send(action) } label: { whole.contentShape(Rectangle()) }
                        .buttonStyle(.wholeLabel)
                } else {
                    whole
                }
                if let note = value.note {
                    if let tone = value.noteTone {
                        let colors = EngineBadge.noteColors(tone, palette)
                        // A state beside a value ("Saved") is the compact badge; a neutral remark
                        // ("Overcoil creates it") the full one, as the canvas draws each.
                        EngineBadge(text: note, ink: colors.ink, fill: colors.fill, compact: tone != .neutral)
                    } else {
                        Text(note)
                            .engineType(12, color: palette.muted)
                            .multilineTextAlignment(.trailing)
                            .fixedSize(horizontal: false, vertical: true)
                    }
                }
            }
            if !value.nextLine.isEmpty {
                // A line of its own under the value: a schedule's next run, which the system
                // formats ("next tomorrow at 9:00").
                EngineLine.text(value.nextLine, size: 12, color: palette.muted, palette: palette)
                    .engineType(12, color: palette.muted)
                    .fixedSize()
                    .accessibilityLabel(StatusLine.plain(value.nextLine))
            }
        }
    }

    /// The value's words, kept on one line beside a note of words (`keepsWhole(_:)`).
    @ViewBuilder
    var whole: some View {
        if Self.keepsWhole(value) {
            words.fixedSize()
        } else {
            words
        }
    }

    @ViewBuilder
    var words: some View {
        if let tone = value.tone {
            let colors = EngineBadge.colors(tone, palette)
            EngineBadge(text: value.text, glyph: value.marked ? EngineBadge.mark(tone) : nil, ink: colors.ink, fill: colors.fill)
        } else {
            Text(value.text)
                .engineType(value.code ? 12 : 13, mono: value.code, color: palette.body)
                .multilineTextAlignment(.trailing)
                .fixedSize(horizontal: false, vertical: true)
        }
    }
}

/// What a client can do, each led by a check in the success ink, and what it can't, each by a
/// cross in the muted ink, in a panel 20 across and 16 down, the rows 12 apart, their words at 13
/// in the body ink.
struct EngineCanBox: View {
    let can: [String]
    let cannot: [String]
    var gap: CGFloat = EngineMetrics.factGap
    let palette: EnginePalette

    /// Between the rows: closer on an agent's Connect page, which holds a switch under the box, so
    /// the whole page shows without scrolling.
    static func gap(besideSwitch: Bool) -> CGFloat {
        besideSwitch ? 8 : EngineMetrics.factGap
    }

    var body: some View {
        EngineBox(palette: palette) {
            VStack(alignment: .leading, spacing: gap) {
                ForEach(Array(can.enumerated()), id: \.offset) { _, line in
                    row(line, glyph: .check, mark: palette.ok)
                }
                ForEach(Array(cannot.enumerated()), id: \.offset) { _, line in
                    row(line, glyph: .close, mark: palette.muted)
                }
            }
            .padding(.horizontal, EngineMetrics.factAcross)
            .padding(.vertical, EngineMetrics.factDown)
        }
    }

    func row(_ line: String, glyph: EngineGlyph, mark: Color) -> some View {
        HStack(alignment: .top, spacing: 10) {
            EngineGlyphView(glyph: glyph, size: 16, color: mark)
                .padding(.top, 2)
            Text(line)
                .engineType(13, color: palette.body)
                .fixedSize(horizontal: false, vertical: true)
            Spacer(minLength: 0)
        }
        .accessibilityElement(children: .combine)
    }
}

/// The box code and output lines sit in: the inset fill inside the panel's edge, at radius 8.
struct EngineOutputBox<Content: View>: View {
    let palette: EnginePalette
    @ViewBuilder let content: () -> Content

    var body: some View {
        content()
            .frame(maxWidth: .infinity, alignment: .leading)
            .background(palette.inset)
            .clipShape(RoundedRectangle(cornerRadius: EngineMetrics.radiusLarge))
            .overlay {
                RoundedRectangle(cornerRadius: EngineMetrics.radiusLarge)
                    .strokeBorder(palette.edge, lineWidth: 1)
            }
    }
}

/// A window's frame as the canvas draws it around its content: the canvas fill at radius 10
/// inside its edge, for the offscreen snapshots; a real window draws its own.
struct EngineWindowFrame<Content: View>: View {
    let palette: EnginePalette
    @ViewBuilder let content: () -> Content

    var body: some View {
        content()
            .background(palette.canvas)
            .clipShape(RoundedRectangle(cornerRadius: EngineMetrics.windowRadius))
            .overlay(
                RoundedRectangle(cornerRadius: EngineMetrics.windowRadius)
                    .strokeBorder(palette.edge, lineWidth: 1)
            )
    }
}

/// A row's own action as a square icon button (`spec/design/visual-system.md`, buttons): 28 square
/// inside a 1 point control-edge border on the surface fill at radius 6, its 16 point glyph in
/// the body ink, Enable's in the ink and Delete's in the danger ink. Off, for a reason the core
/// gives as its help or while a decision waits, it is drawn at 40 percent. Its help is its
/// tooltip, drawn inside its window (`engineTooltip`), its name what a screen reader says, with
/// the core's hint after it. The Commands, Secrets, Connections and Schedules windows' rows draw
/// their own actions with it. A Run just pressed takes no press and turns the loader at full
/// strength, since it is at work rather than off.
struct EngineIconButton: View {
    let view: RowIconButtonView
    let palette: EnginePalette
    /// As a running row's Stop is drawn in the menu: neither fill nor edge until the pointer is on
    /// it, then the raised fill, its glyph in the muted ink.
    var bare = false
    let send: (Action) -> Void
    @SwiftUI.State private var hovered = false

    static let side: CGFloat = 28
    static let glyphSize: CGFloat = 16
    static let offOpacity: Double = 0.4

    var isOn: Bool { view.action != nil && !view.off }
    /// Whether it is drawn at full strength.
    var isStrong: Bool { isOn || view.icon == .starting }

    static func glyph(_ icon: RowIcon) -> EngineGlyph {
        switch icon {
        case .run, .resume: return .play
        case .starting: return .loader
        case .disable: return .minusCircle
        case .enable: return .circleCheck
        case .archive: return .archive
        case .replace, .edit: return .pencil
        case .delete: return .delete
        case .disconnect: return .unlink
        case .pause: return .pause
        case .stop: return .square
        case .several: return .copy
        }
    }

    func glyphColor() -> Color {
        if view.filled { return palette.actionText }
        switch view.icon {
        case .enable: return palette.ink
        case .delete: return palette.danger
        default: return bare ? palette.muted : palette.body
        }
    }

    @ViewBuilder var glyph: some View {
        let glyph = EngineGlyphView(glyph: Self.glyph(view.icon), size: Self.glyphSize, color: glyphColor())
        if view.icon == .starting {
            glyph.engineSpinning()
        } else {
            glyph
        }
    }

    var body: some View {
        Button {
            if let action = view.action { send(action) }
        } label: {
            glyph
                // Pause turning to Resume, or Run to its loader and then to Stop, crossfades in place.
                .engineCrossfade(view.icon)
                .frame(width: Self.side, height: Self.side)
                .background(RoundedRectangle(cornerRadius: EngineMetrics.radiusMedium).fill(ground).engineStill())
                .overlay(RoundedRectangle(cornerRadius: EngineMetrics.radiusMedium)
                    .strokeBorder(bare || view.filled ? .clear : palette.controlEdge, lineWidth: LineBox.border))
                .contentShape(RoundedRectangle(cornerRadius: EngineMetrics.radiusMedium))
        }
        .buttonStyle(EngineIconPressStyle())
        .disabled(!isOn)
        .opacity(isStrong ? 1 : Self.offOpacity)
        .onHover { hovered = $0 }
        .engineTooltip(view.help)
        .accessibilityLabel(view.label)
        .accessibilityHint(view.hint ?? "")
    }

    var ground: Color {
        if view.filled { return palette.action }
        return bare ? (hovered ? palette.raised : .clear) : palette.surface
    }
}

/// An icon button's press: the whole label takes the click, and it dims at once on press and
/// eases back on release, as every button does (`EngineMotion`, press).
struct EngineIconPressStyle: ButtonStyle {
    func makeBody(configuration: Configuration) -> some View {
        configuration.label
            .contentShape(Rectangle())
            .enginePressed(configuration.isPressed)
    }
}

/// A row's small button: 28 high (24 compact) at radius 6, on the surface inside the control edge,
/// 10 across (8 compact), its label at 12 medium in the body ink, or the danger ink for a
/// deletion, led by the 14 point Touch ID glyph 6 before it when the decision asks for Touch ID.
/// The decision of a question asked in place takes the action fill, or the danger fill when it
/// deletes, with no edge; a ghost has neither fill nor edge, radius 4, its label underlined.
struct EngineSmallPillStyle: ButtonStyle {
    enum Fill {
        case surface
        case action
        case danger
        case ghost
    }

    let palette: EnginePalette
    var destructive = false
    var touchID = false
    var compact = false
    var fill: Fill = .surface
    /// Its padding across, which a surface may widen.
    var across: CGFloat = EngineMetrics.smallButtonAcross
    @Environment(\.isEnabled) private var enabled

    func makeBody(configuration: Configuration) -> some View {
        let look = self.look
        let radius = fill == .ghost ? EngineMetrics.radiusSmall : EngineMetrics.radiusMedium
        return HStack(spacing: 6) {
            if touchID {
                EngineGlyphView(glyph: .touchID, size: 14, color: look.ink)
            }
            configuration.label
                .engineType(12, .medium, color: look.ink)
                .underline(fill == .ghost)
                .fixedSize()
        }
        .padding(.horizontal, (compact ? 8 : across) + (fill == .surface ? LineBox.border : 0))
        .frame(height: compact ? 24 : EngineMetrics.smallButtonHeight)
        .background(RoundedRectangle(cornerRadius: radius).fill(look.fill))
        .overlay(RoundedRectangle(cornerRadius: radius).strokeBorder(look.edge, lineWidth: 1))
        .contentShape(RoundedRectangle(cornerRadius: radius))
        .enginePressed(configuration.isPressed)
    }

    var look: (fill: Color, edge: Color, ink: Color) {
        switch fill {
        case .surface:
            let ink = !enabled ? palette.muted : (destructive ? palette.danger : palette.body)
            return (palette.surface, palette.controlEdge, ink)
        case .action:
            return enabled ? (palette.action, .clear, palette.actionText) : (palette.raised, .clear, palette.muted)
        case .danger:
            return enabled ? (palette.dangerFill, .clear, palette.onDanger) : (palette.raised, .clear, palette.muted)
        case .ghost:
            return (.clear, .clear, enabled ? palette.body : palette.muted)
        }
    }
}

/// A footer's ghost button with its glyph: the glyph at 16 in the muted ink, 8 before the label
/// at 13 medium in the body ink, 8 across, as the canvas draws Copy details. A new glyph or label,
/// as Copy details turning to the check and "Copied", crossfades in place.
struct EngineFooterLink: View {
    let label: String
    let glyph: EngineGlyph
    let palette: EnginePalette
    let action: () -> Void

    var body: some View {
        Button(action: action) {
            HStack(spacing: EngineMetrics.buttonGlyphGap) {
                EngineGlyphView(glyph: glyph, size: EngineMetrics.labelGlyph, color: palette.muted)
                Text(label).engineType(13, .medium, color: palette.body)
            }
            .engineCrossfade(label)
            .padding(.horizontal, 8)
            .frame(height: EngineMetrics.buttonHeight)
            .contentShape(Rectangle())
        }
        .buttonStyle(.wholeLabel)
        // The ghost's padding hangs into the footer's, as the canvas pulls it 8 to the start.
        .padding(.leading, -8)
    }
}

/// A window's table: a panel with a rule under every row, the last one's beside the panel's own
/// edge, as the Graphite tables draw them. Each row is keyed by the core's identity for it, so a
/// row that joins or leaves moves alone, on `list`.
struct EngineList<Item, Key: Hashable, Row: View>: View {
    let items: [Item]
    let key: KeyPath<Item, Key>
    let palette: EnginePalette
    @ViewBuilder let row: (Item) -> Row

    var body: some View {
        EngineBox(palette: palette) {
            VStack(spacing: 0) {
                ForEach(items, id: key) { item in
                    row(item).engineTransition(.list)
                }
            }
            .engineAnimates(.list, value: items.map { $0[keyPath: key] })
            .padding(LineBox.border)
        }
    }
}

/// A notice, on the inset fill inside the edge at radius 8, as a panel's, its words at 12 in the
/// muted ink.
/// Led by its 16 point glyph in the muted ink, 12 before the words and centred on them, it is the
/// one a window or a page puts at its top, under its summary: compact, 16 across and 10 down.
/// Without a glyph, as the lockdown pages' notes are, it is 16 in, its words at the top.
struct EngineQuietNote: View {
    let text: String
    var glyph: EngineGlyph?
    let palette: EnginePalette

    var body: some View {
        HStack(alignment: glyph == nil ? .top : .center, spacing: 12) {
            if let glyph {
                EngineGlyphView(glyph: glyph, size: 16, color: palette.muted)
                    .padding(.top, 1)
            }
            Text(text)
                .engineType(12, leading: EngineLeading.notice, color: palette.muted)
                .fixedSize(horizontal: false, vertical: true)
                .frame(maxWidth: .infinity, alignment: .leading)
        }
        .padding(.horizontal, 16 + LineBox.border)
        .padding(.vertical, (glyph == nil ? 16 : Self.compactDown) + LineBox.border)
        .background(RoundedRectangle(cornerRadius: EngineMetrics.radiusLarge).fill(palette.inset))
        .overlay(RoundedRectangle(cornerRadius: EngineMetrics.radiusLarge).strokeBorder(palette.edge, lineWidth: 1))
        .accessibilityElement(children: .combine)
    }

    /// How far a notice led by its glyph sits in from its top and bottom edges.
    static let compactDown: CGFloat = 10
}

/// A window button the core gave, in the style its role takes, said with the core's words when
/// it asks for Touch ID.
struct EngineWindowButton: View {
    let button: WindowButtonView
    let kind: EnginePillStyle.Kind
    let palette: EnginePalette
    let send: (Action) -> Void

    var body: some View {
        Button(button.label) { send(button.action) }
            .buttonStyle(EnginePillStyle(kind: kind, palette: palette, touchID: button.touchId))
            .disabled(button.off)
            .accessibilityHint(button.touchIdLabel ?? "")
    }
}

extension View {
    /// A hairline at the top or the bottom edge, outside the padding, as a border is: the view
    /// grows by the line, which `color` nil leaves out.
    func ruled(_ edge: VerticalEdge, _ color: Color?) -> some View {
        VStack(spacing: 0) {
            if edge == .top, let color {
                Rectangle().fill(color).frame(height: 1)
            }
            self
            if edge == .bottom, let color {
                Rectangle().fill(color).frame(height: 1)
            }
        }
    }
}

// MARK: Long content

/// Lays a surface out at its canvas width (`spec/design/visual-system.md`, long content): its
/// content is offered exactly `width`, sits at its top leading corner, and is as tall as it is at
/// that width. A view that can't fit the width is a defect the surface's tests catch, so the
/// layout reports the content's own width when it is wider, rather than centring it on the
/// window and cutting off both its edges as a fixed frame would. With a `maxHeight`, the content
/// is as tall as it is on its own while that fits, and otherwise offered exactly that height, so a
/// window sized to its content stops there and its body gives way below it; a height proposed is
/// never offered past it either.
struct EngineCanvasWidth: Layout {
    let width: CGFloat
    var maxHeight: CGFloat? = nil

    /// The height the content is offered: the one proposed, and no more than `maxHeight`.
    func offered(_ height: CGFloat?) -> CGFloat? {
        guard let maxHeight, let height else { return height }
        return min(height, maxHeight)
    }

    func sizeThatFits(proposal: ProposedViewSize, subviews: Subviews, cache: inout ()) -> CGSize {
        let measure = { (height: CGFloat?) in
            subviews.map { $0.sizeThatFits(ProposedViewSize(width: width, height: height)) }
        }
        var sizes = measure(offered(proposal.height))
        // Asked for its own height, the content keeps it below the bound, so nothing that fills
        // the room it is offered grows to the bound; past it, the content is laid out at the bound.
        if proposal.height == nil, let maxHeight, (sizes.map(\.height).max() ?? 0) > maxHeight {
            sizes = measure(maxHeight)
        }
        return CGSize(
            width: max(width, sizes.map(\.width).max() ?? 0),
            height: sizes.map(\.height).max() ?? 0
        )
    }

    func placeSubviews(in bounds: CGRect, proposal: ProposedViewSize, subviews: Subviews, cache: inout ()) {
        for subview in subviews {
            subview.place(
                at: bounds.origin,
                anchor: .topLeading,
                proposal: ProposedViewSize(width: bounds.width, height: offered(bounds.height))
            )
        }
    }
}

/// The tallest a surface's canvas lets it grow: `EngineMetrics.windowMaxHeight` for every window,
/// the menu's own for the menu (`EngineWindowPlacement.menuTallest`), and nil only where the
/// offscreen snapshots draw a long surface whole.
private struct TallestKey: EnvironmentKey {
    static let defaultValue: CGFloat? = EngineMetrics.windowMaxHeight
}

extension EnvironmentValues {
    var engineTallest: CGFloat? {
        get { self[TallestKey.self] }
        set { self[TallestKey.self] = newValue }
    }
}

/// A surface at its canvas width and no taller than its environment's `engineTallest`.
struct EngineCanvas<Content: View>: View {
    let width: CGFloat
    let content: Content
    @Environment(\.engineTallest) private var tallest

    var body: some View {
        EngineCanvasWidth(width: width, maxHeight: tallest) { content }
    }
}

extension View {
    /// This surface at its canvas width, whatever it holds, and no taller than 800
    /// (`EngineMetrics.windowMaxHeight`), or the bound its environment's `engineTallest` gives.
    /// Every window and the menu lay out through it, so none can grow past its bound.
    func engineCanvas(width: CGFloat) -> some View {
        EngineCanvas(width: width, content: self)
    }
}

/// A window's body between its title bar and its footer: laid out whole while there is room for
/// it, and otherwise the one thing that scrolls, when the surface stops at its bound
/// (`engineCanvas(width:)`) or at the screen's (`EngineWindowPlacement`), so the footer and its
/// buttons stay in view. It scrolls with the menu's thin indicator over its edge and never with
/// the system's bar, so its content keeps its width whatever macOS is set to.
struct EngineScrollingBody<Content: View>: View {
    @ViewBuilder let content: () -> Content
    @Environment(\.colorScheme) private var scheme

    var body: some View {
        ViewThatFits(in: .vertical) {
            EngineWholePoints { content() }
            ScrollViewReader { proxy in
                ScrollView(.vertical) {
                    content()
                        .environment(\.engineScroll, proxy)
                        .engineIndicator(EngineGlassTokens.of(scheme).indicator)
                }
                .scrollIndicators(.never)
            }
        }
    }
}

/// Content measured to the whole point below its height, so a body less than a point taller than
/// its room, which the pixel grid can leave it, counts as fitting and is laid out whole rather
/// than in a scroll view that scrolls by a fraction of a point. It answers its own height
/// whatever height it is offered and lays its content out at that height: content that gives a
/// fraction of a point when offered less, as text does, would otherwise answer below the height
/// `ViewThatFits` measured it at, be given that much room and no longer fit it, and the body would
/// scroll by that fraction in a window fitted to it.
struct EngineWholePoints: Layout {
    func sizeThatFits(proposal: ProposedViewSize, subviews: Subviews, cache: inout ()) -> CGSize {
        let size = subviews.first?.sizeThatFits(ProposedViewSize(width: proposal.width, height: nil)) ?? .zero
        return CGSize(width: size.width, height: size.height.rounded(.down))
    }

    func placeSubviews(in bounds: CGRect, proposal: ProposedViewSize, subviews: Subviews, cache: inout ()) {
        subviews.first?.place(at: bounds.origin, anchor: .topLeading, proposal: ProposedViewSize(width: bounds.width, height: nil))
    }
}

/// Two views on one line, the first at the start and the second at the end, each one line cut
/// short at its end when they don't both fit: each keeps its own width while both fit; otherwise
/// the first, a Recent row's title, is cut short and the second keeps its own width. Only a second
/// so long that the first would keep less than `firstLeast` is cut short too.
struct EngineSharedLine: Layout {
    var spacing: CGFloat

    /// The width the first view keeps however long the second is.
    static let firstLeast: CGFloat = 64

    func widths(_ subviews: Subviews, in width: CGFloat?) -> [CGFloat] {
        Self.widths(ideals: subviews.map { $0.sizeThatFits(.unspecified).width }, in: width, spacing: spacing)
    }

    /// The widths two views with these ideal widths take on a line `width` wide.
    static func widths(ideals: [CGFloat], in width: CGFloat?, spacing: CGFloat) -> [CGFloat] {
        guard let width, ideals.count == 2 else { return ideals }
        let room = max(0, width - spacing)
        if ideals[0] + ideals[1] <= room { return ideals }
        let least = min(ideals[0], room, firstLeast)
        let second = min(ideals[1], room - least)
        return [room - second, second]
    }

    func sizeThatFits(proposal: ProposedViewSize, subviews: Subviews, cache: inout ()) -> CGSize {
        let widths = widths(subviews, in: proposal.width)
        let heights = zip(subviews, widths).map { subview, width in
            subview.sizeThatFits(ProposedViewSize(width: width, height: nil)).height
        }
        let used = widths.reduce(0, +) + spacing * CGFloat(max(0, widths.count - 1))
        return CGSize(width: proposal.width ?? used, height: heights.max() ?? 0)
    }

    func placeSubviews(in bounds: CGRect, proposal: ProposedViewSize, subviews: Subviews, cache: inout ()) {
        let widths = widths(subviews, in: bounds.width)
        for (index, subview) in subviews.enumerated() {
            let last = index == subviews.count - 1 && index > 0
            subview.place(
                at: CGPoint(x: last ? bounds.maxX : bounds.minX, y: bounds.midY),
                anchor: last ? .trailing : .leading,
                proposal: ProposedViewSize(width: widths[index], height: nil)
            )
        }
    }
}
