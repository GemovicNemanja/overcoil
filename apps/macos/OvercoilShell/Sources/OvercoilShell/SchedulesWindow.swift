// The Schedules window (spec/design/core-screens.md, the Schedules window; the canvas's
// "Schedules Window" and "Schedules Edit"): the core's `SchedulesWindowView`. Every schedule in
// the person's commands, each with its command's title and one line for its timing and its
// state, Edit, which opens the panel that changes its timing under the row, and Pause or Resume,
// which act at once; Pause all or Resume all on the footer's left and Done on its right. Every
// button, keystroke and choice sends the action the core put on it.

import OvercoilCore
import SwiftUI

public struct SchedulesWindowScreen: View {
    let window: SchedulesWindowView
    @ObservedObject var store: ShellStore
    @Environment(\.colorScheme) private var scheme

    public init(window: SchedulesWindowView, store: ShellStore) {
        self.window = window
        self.store = store
    }

    var palette: EnginePalette { .of(scheme) }

    public var body: some View {
        VStack(spacing: 0) {
            EngineWindowBar(title: window.title, palette: palette)
            EngineScrollingBody {
                VStack(alignment: .leading, spacing: 16) {
                    Text(window.subtitle)
                        .engineType(13, leading: EngineLeading.relaxed, color: palette.muted)
                        .fixedSize(horizontal: false, vertical: true)
                    if let note = window.note {
                        EngineQuietNote(text: note, glyph: Self.noteGlyph(window.noteGlyph), palette: palette)
                            .engineTransition(.reveal)
                    }
                    if let empty = window.empty {
                        Text(empty).engineType(13, color: palette.muted)
                    } else {
                        EngineBox(palette: palette) {
                            VStack(spacing: 0) {
                                ForEach(window.rows, id: \.scheduleId) { schedule in
                                    row(schedule, last: schedule.scheduleId == window.rows.last?.scheduleId)
                                        .engineTransition(.list)
                                }
                            }
                            .engineAnimates(.list, value: window.rows.map(\.scheduleId))
                            .padding(LineBox.border)
                        }
                    }
                }
                .frame(maxWidth: .infinity, alignment: .leading)
                .padding(.horizontal, EngineMetrics.bodyAcross)
                .padding(.vertical, EngineMetrics.bodyDown)
            }
            EngineLeadingFooter(lead: window.pauseAll, glyph: Self.glyph(window.pauseAllGlyph),
                                note: footerNote.text, noteColor: footerNote.color,
                                done: window.done, palette: palette, send: send)
        }
        .engineCanvas(width: EngineMetrics.windowWidth)
        .background(palette.pane)
    }

    /// The glyph before the footer's button, as the core names it: the Touch ID mark in place of
    /// the pause glyph while pausing asks for Touch ID.
    static func glyph(_ glyph: SchedulesFooterGlyph) -> EngineGlyph {
        switch glyph {
        case .pause: return .pause
        case .resume: return .play
        case .touchId: return .touchID
        }
    }

    /// The glyph that leads the notice, as the core names it: the clock, or the Touch ID
    /// fingerprint while pausing asks for Touch ID.
    static func noteGlyph(_ glyph: SchedulesNoteGlyph) -> EngineGlyph {
        switch glyph {
        case .clock: return .recent
        case .touchId: return .touchID
        }
    }

    var footerNote: (text: String?, color: Color?) {
        if case let .failed(_, message) = window.stage {
            return (message, palette.failure)
        }
        if let refusal = window.refusal {
            return (refusal, palette.attention)
        }
        return (nil, nil)
    }

    func send(_ action: Action) {
        store.send(action)
    }

    /// A schedule's row, at least 57 high, 20 across and 12 down over its rule: its command's
    /// title at 13 medium over its line at 12 in the muted ink, its state in its own tone, and
    /// Edit timing before Pause or Resume at its end as icon buttons, 6 apart, or Review on the
    /// action fill for a schedule under review. While its timing is edited, the panel
    /// under it and neither button. The last row, or its panel, leaves its rule to the table's
    /// edge.
    func row(_ row: ScheduleRowView, last: Bool) -> some View {
        VStack(spacing: 0) {
            HStack(spacing: 16) {
                VStack(alignment: .leading, spacing: 2) {
                    Text(row.title)
                        .engineType(13, .medium, color: palette.ink)
                        .fixedSize(horizontal: false, vertical: true)
                    EngineLine.text(row.line, size: 12, color: palette.muted, palette: palette)
                        .engineType(12, color: palette.muted)
                        .fixedSize(horizontal: false, vertical: true)
                        .accessibilityLabel(StatusLine.plain(row.line))
                }
                .frame(maxWidth: .infinity, alignment: .leading)
                HStack(spacing: 6) {
                    if let review = row.review {
                        Button(review.label) { send(review.action) }
                            .buttonStyle(EngineSmallPillStyle(palette: palette, fill: .action))
                            .disabled(review.off)
                            .fixedSize()
                            .accessibilityLabel("\(review.label) \(row.title)")
                    }
                    ForEach(Array(Self.iconButtons(row).enumerated()), id: \.offset) { _, button in
                        EngineIconButton(view: button, palette: palette, send: send)
                    }
                }
            }
            .padding(.horizontal, 20)
            .padding(.vertical, 12)
            .frame(minHeight: 57 - LineBox.border)
            .ruled(.bottom, last && row.editor == nil ? nil : palette.edge)
            if let editor = row.editor {
                ScheduleEditPanel(view: editor, palette: palette, send: send)
                    .ruled(.bottom, last ? nil : palette.edge)
                    .engineTransition(.reveal)
            }
        }
        .accessibilityElement(children: .contain)
    }

    /// A row's icon buttons in order: Edit timing, then Pause or Resume.
    static func iconButtons(_ row: ScheduleRowView) -> [RowIconButtonView] {
        [row.edit, row.button].compactMap { $0 }
    }
}

/// The panel Edit opens under a schedule's row (the canvas's "Schedules Edit"): on the inset
/// fill, 20 across and 12 down, its lines 12 apart and their parts 8 apart. The first line is
/// "Repeat" and the select of the core's kinds, then the controls of the kind the core names, wrapping onto a second line when more times
/// than fit share it: a
/// weekly timing's seven 28 point day chips 4 apart, the action fill on those chosen, "at" and
/// its 64 wide time fields in the monospaced face; a daily timing's "at" and time fields; an
/// interval's "every", its number and the unit select; a once timing's date field, "at" and its
/// time. Then the core's refusal, in the attention ink, with Review when the core offers it,
/// and the hint with Cancel and Save, Save on the action fill with the Touch ID mark. Every
/// keystroke and press is sent as the core's action; nothing here is decided.
struct ScheduleEditPanel: View {
    let view: ScheduleEditView
    let palette: EnginePalette
    let send: (Action) -> Void

    @Environment(\.accessibilityReduceMotion) private var reduceMotion

    static let chip: CGFloat = 28
    static let timeWidth: CGFloat = 64
    static let fieldHeight: CGFloat = EngineMetrics.cardButtonHeight

    var body: some View {
        VStack(alignment: .leading, spacing: 12) {
            // The first line wraps, its parts 8 apart either way, once more times than fit share it.
            EngineFlowLayout(spacing: 8) {
                label(view.repeatLabel)
                select(value: view.kindValue, options: view.kinds, name: view.repeatLabel)
                controls
            }
            if let refusal = view.refusal {
                HStack(spacing: 8) {
                    Text(refusal)
                        .engineType(12, leading: EngineLeading.normal, color: palette.attention)
                        .fixedSize(horizontal: false, vertical: true)
                        .frame(maxWidth: .infinity, alignment: .leading)
                    if let review = view.review {
                        Button(review.label) { send(review.action) }
                            .buttonStyle(EngineSmallPillStyle(palette: palette))
                            .disabled(review.off)
                            .fixedSize()
                    }
                }
                .engineTransition(.reveal)
            }
            HStack(spacing: 8) {
                Text(view.hint)
                    .engineType(12, color: palette.muted)
                    .fixedSize(horizontal: false, vertical: true)
                    .frame(maxWidth: .infinity, alignment: .leading)
                Button(view.cancel.label) { send(view.cancel.action) }
                    .buttonStyle(EngineSmallPillStyle(palette: palette))
                    .disabled(view.cancel.off)
                    .fixedSize()
                Button(view.save.label) { send(view.save.action) }
                    .buttonStyle(EngineSmallPillStyle(palette: palette, touchID: view.save.touchId, fill: .action))
                    .disabled(view.save.off)
                    .accessibilityHint(view.save.touchIdLabel ?? "")
                    .fixedSize()
            }
        }
        // Another kind's controls fade in where the last kind's were, and a refusal opens in place.
        .engineAnimates(.reveal, value: Self.shape(view))
        .padding(.horizontal, 20)
        .padding(.vertical, 12)
        .frame(maxWidth: .infinity, alignment: .leading)
        .background(palette.inset)
        .accessibilityElement(children: .contain)
    }

    /// What changes the panel's shape: its kind, how many times it holds and whether it refuses.
    struct Shape: Equatable {
        let kind: String
        let times: Int
        let refuses: Bool
    }

    static func shape(_ view: ScheduleEditView) -> Shape {
        Shape(kind: String(describing: view.kind), times: view.times.count, refuses: view.refusal != nil)
    }

    /// The controls the core's kind takes, after the select.
    @ViewBuilder var controls: some View {
        switch view.kind {
        case .weekly:
            HStack(spacing: 4) {
                ForEach(Array(view.days.enumerated()), id: \.offset) { _, day in
                    dayChip(day)
                }
            }
            .frame(height: Self.fieldHeight)
            times
        case .daily:
            times
        case .interval:
            label(view.everyLabel)
            field(text: view.every, width: 48, name: view.everyFieldLabel, mono: true) {
                send(.window(act: .schedulesEditEvery(text: $0)))
            }
            select(value: view.unitValue, options: view.units, name: view.everyLabel)
        case .once:
            field(text: view.date, width: 104, name: view.dateLabel, mono: true, prompt: view.dateLabel) {
                send(.window(act: .schedulesEditDate(text: $0)))
            }
            times
        }
    }

    /// "at" and one time field per time.
    @ViewBuilder var times: some View {
        label(view.atLabel)
        ForEach(Array(view.times.enumerated()), id: \.offset) { index, time in
            field(text: time, width: Self.timeWidth, name: view.timeLabel, mono: true) {
                send(.window(act: .schedulesEditTime(index: UInt32(index), text: $0)))
            }
        }
    }

    func label(_ text: String) -> some View {
        Text(text).engineType(12, .medium, color: palette.muted).fixedSize()
            .frame(height: Self.fieldHeight)
    }

    /// A day chip: 28 square at radius 6, the action fill and its ink when chosen, the surface
    /// inside the control edge otherwise. The chosen look grows from the chip's middle over the
    /// other on `state`, and shrinks back into it, so the letter stays sharp on whichever fill is
    /// under it; a crossfade of the fill and the ink passed through grey on grey. Under Reduce
    /// Motion the chosen look fades instead.
    func dayChip(_ day: ScheduleDayView) -> some View {
        let shape = RoundedRectangle(cornerRadius: EngineMetrics.radiusMedium)
        return Button { send(day.action) } label: {
            ZStack {
                Text(day.letter)
                    .engineType(12, .medium, color: palette.body)
                    .frame(width: Self.chip, height: Self.chip)
                    .background(shape.fill(palette.surface))
                    // The edge goes with the chosen look, so none shows round its corners.
                    .overlay(shape.strokeBorder(palette.controlEdge.opacity(day.selected ? 0 : 1), lineWidth: 1))
                Text(day.letter)
                    .engineType(12, .medium, color: palette.actionText)
                    .frame(width: Self.chip, height: Self.chip)
                    .background(shape.fill(palette.action))
                    .mask(shape.scaleEffect(day.selected || reduceMotion ? 1 : 0.001))
                    .opacity(day.selected || !reduceMotion ? 1 : 0)
            }
            .contentShape(shape)
            .engineAnimates(.state, value: day.selected)
        }
        // Pressed, it dims to `press` and eases back as the core's answer moves its look on
        // `state`; the plain style's deep dim snapped back first, a flash before the change.
        .buttonStyle(EngineIconPressStyle())
        .accessibilityLabel(day.name)
        .accessibilityAddTraits(day.selected ? .isSelected : [])
    }

    /// A select: the value at 12 medium and the chevron 6 after it, 10 across, 32 high on the
    /// surface inside the control edge; its menu holds the core's options, the chosen one ticked.
    func select(value: String, options: [ScheduleEditOptionView], name: String) -> some View {
        Menu {
            items(options)
        } label: {
            HStack(spacing: 6) {
                Text(value).engineType(12, .medium, color: palette.ink).fixedSize()
                EngineGlyphView(glyph: .chevronDown, size: 16, color: palette.muted)
            }
            .contentShape(Rectangle())
        }
        .menuStyle(.button)
        .buttonStyle(.plain)
        .menuIndicator(.hidden)
        .fixedSize()
        // The field is drawn round the menu, since a menu's own label is inset and clipped.
        .padding(.horizontal, 10 + LineBox.border)
        .frame(height: Self.fieldHeight)
        .background(SecretFieldChrome(palette: palette))
        .contentShape(RoundedRectangle(cornerRadius: EngineMetrics.radiusMedium))
        .accessibilityLabel(name)
        .accessibilityValue(value)
    }

    /// A select's menu items, the chosen one ticked.
    func items(_ options: [ScheduleEditOptionView]) -> some View {
        ForEach(Array(options.enumerated()), id: \.offset) { _, option in
            Button { send(option.action) } label: {
                if option.selected {
                    Label(option.label, systemImage: "checkmark")
                } else {
                    Text(option.label)
                }
            }
        }
    }

    /// A text field, 32 high, 10 across, on the surface inside the control edge; every
    /// keystroke goes to the core, whose text it shows.
    func field(text: String, width: CGFloat, name: String, mono: Bool, prompt: String? = nil,
               set: @escaping (String) -> Void) -> some View {
        TextField(name, text: Binding(get: { text }, set: set),
                  prompt: prompt.map { Text($0).foregroundColor(palette.muted) })
            .textFieldStyle(.plain)
            .font(mono ? EngineFont.mono(12) : EngineFont.font(12))
            .foregroundStyle(palette.ink)
            .autocorrectionDisabled()
            .lineLimit(1)
            .padding(.horizontal, 10 + LineBox.border)
            .frame(width: width, height: Self.fieldHeight)
            .background(SecretFieldChrome(palette: palette))
            .accessibilityLabel(name)
    }
}
