// The Commands window (spec/design/core-screens.md, the Commands window; the canvas's "Commands
// Window" and "Commands Remove Folder"): the core's `CommandsWindowView`. The summary, then the
// note on Touch ID, then one list with its column heads, then each registered folder's header with
// Show in Finder and Remove, the question Remove asks under it while it is open, and a row per
// command in it with its line, its Raycast and Deck switches and its actions: Run, Disable or
// Enable and Archive as square icon buttons, each with its name as its tooltip, or Review and
// Archive for a version waiting for approval, with a run's line and Stop in Run's place while one
// of the command is under way (the canvas's "Commands Running"); then the archived ones with Restore; and Add folder
// beside Done. Every switch and button sends the action the core put on it; the core decides which
// take Touch ID and which are off and why, which the glyph, the tooltip and the screen reader's
// words show. A folder's full path, which the core gives, is the help of its shortened path and of an
// archived row's line, which its window shows as a tooltip (`engineTooltip`) and a screen reader
// says as the hint.

import OvercoilCore
import SwiftUI

public struct CommandsWindowScreen: View {
    let window: CommandsWindowView
    @ObservedObject var store: ShellStore
    @Environment(\.colorScheme) private var scheme

    /// The Commands window's width, wider than the other windows for its columns.
    static let width: CGFloat = 640
    /// A switch column's width, its head centred over its switches, and the actions column's.
    static let switchColumn: CGFloat = 76
    static let actionsColumn: CGFloat = 144
    /// The table's header and "Archived · N": 36 high on the raised fill, their rule inside.
    static let headHeight: CGFloat = 36

    public init(window: CommandsWindowView, store: ShellStore) {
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
                        EngineQuietNote(text: note, glyph: .touchID, palette: palette)
                            .engineTransition(.reveal)
                    }
                    list
                }
                .frame(maxWidth: .infinity, alignment: .leading)
                .engineAnimates(.reveal, value: window.note)
                .padding(.horizontal, EngineMetrics.bodyAcross)
                .padding(.vertical, EngineMetrics.bodyDown)
            }
            footer
        }
        .engineCanvas(width: Self.width)
        .background(palette.pane)
    }

    func send(_ action: Action) {
        store.send(action)
    }

    // MARK: The list

    /// The table: its header on the raised fill, each folder's header and, while it asks, its
    /// question, then a row per command in the folder under its rule, then "Archived · N" on the
    /// raised fill and a row per archived command.
    var list: some View {
        EngineBox(palette: palette) {
            VStack(spacing: 0) {
                header
                ForEach(window.folders, id: \.name) { folder in
                    folderHeader(folder)
                        .engineTransition(.list)
                    if let removing = folder.removing {
                        EngineRemoveFolderQuestion(question: removing, palette: palette, send: send)
                            .engineTransition(.reveal)
                    }
                    ForEach(folder.rows, id: \.commandId) { row in
                        commandRow(row)
                            .engineTransition(.list)
                        if let question = row.stopQuestion {
                            EngineRemoveFolderQuestion(question: question, palette: palette, send: send)
                                .engineTransition(.reveal)
                        }
                    }
                }
                if let archived = window.archivedLabel {
                    Text(archived)
                        .engineType(12, .medium, color: palette.body)
                        .frame(maxWidth: .infinity, alignment: .leading)
                        .padding(.horizontal, 20)
                        .frame(height: Self.headHeight - LineBox.border)
                        .background(palette.raised)
                        .ruled(.bottom, palette.edge)
                        .accessibilityAddTraits(.isHeader)
                    ForEach(window.archived, id: \.commandId) { row in
                        archivedRow(row)
                            .engineTransition(.list)
                    }
                }
            }
            .engineAnimates(.list, value: Self.rows(window))
            .engineAnimates(.reveal, value: Self.questions(window))
            .padding(LineBox.border)
        }
    }

    /// The list's rows by their keys, folders and archived included: a row that joins or leaves
    /// animates on `list`.
    static func rows(_ window: CommandsWindowView) -> [String] {
        window.folders.flatMap { ["folder:" + $0.name] + $0.rows.map(\.commandId) }
            + window.archived.map { "archived:" + $0.commandId }
    }

    /// Where a question asks in the list, by the key of the folder or the command it asks under.
    static func questions(_ window: CommandsWindowView) -> [String] {
        window.folders.flatMap { folder in
            (folder.removing == nil ? [] : ["folder:" + folder.name])
                + folder.rows.filter { $0.stopQuestion != nil }.map(\.commandId)
        }
    }

    /// The table's header, 36 high on the raised fill over its rule, 20 across, its columns 12
    /// apart: "Command" at 12 medium in the body ink, then each switch's head centred over its
    /// column, its 14 point mark and its name at 12 semibold in the ink, 6 apart (Raycast's the
    /// command key, Deck's the grid of keys), then the actions column, empty.
    var header: some View {
        HStack(spacing: 12) {
            Text(window.commandColumn)
                .engineType(12, .medium, color: palette.body)
                .frame(maxWidth: .infinity, alignment: .leading)
            columnHead(window.raycastColumn, glyph: .command)
            columnHead(window.deckColumn, glyph: .grid)
            Color.clear.frame(width: Self.actionsColumn, height: 1)
        }
        .padding(.horizontal, 20)
        .frame(height: Self.headHeight - LineBox.border)
        .background(palette.raised)
        .ruled(.bottom, palette.edge)
        .accessibilityElement(children: .ignore)
    }

    func columnHead(_ name: String, glyph: EngineGlyph) -> some View {
        HStack(spacing: 6) {
            EngineGlyphView(glyph: glyph, size: 14, color: palette.ink)
            Text(name)
                .engineType(12, .semibold, color: palette.ink)
                .fixedSize()
        }
        .frame(width: Self.switchColumn)
    }

    /// A folder's header, on the table's own surface over its rule, 20 across and 8 down, its
    /// parts 6 apart and each on a 16 point line, so it recedes behind the rows: the 16 point
    /// folder (its 20 point drawing) in the control edge in light and the muted ink in dark, then
    /// at 11 in the muted ink the folder's name in medium, its path in the monospaced face, cut
    /// short at its end when it can't fit, with the full path as its help, and its count, and at
    /// its end Show in Finder and Remove, bare words at 11 medium in the muted ink, 16 apart,
    /// Remove ending where the rows' actions end.
    func folderHeader(_ folder: FolderGroupView) -> some View {
        HStack(spacing: 6) {
            EngineGlyphView(glyph: .folder, size: 16, color: palette.dark ? palette.muted : palette.controlEdge,
                            large: true)
            Text(folder.name)
                .engineType(11, .medium, leading: Self.folderLeading, color: palette.muted)
                .lineLimit(1)
                .truncationMode(.tail)
                .layoutPriority(1)
            if let path = folder.path {
                Text(path)
                    .engineType(11, leading: Self.folderLeading, mono: true, color: palette.muted)
                    .lineLimit(1)
                    .truncationMode(.tail)
                    .engineTooltip(folder.fullPath ?? "")
            }
            Text(folder.count)
                .engineType(11, leading: Self.folderLeading, color: palette.muted)
                .fixedSize()
                .layoutPriority(2)
            Spacer(minLength: 0)
            HStack(spacing: Self.folderLinkGap) {
                ForEach(Array(Self.headerButtons(folder).enumerated()), id: \.offset) { _, button in
                    Button { send(button.action) } label: {
                        Text(button.label)
                            .engineType(11, .medium, leading: Self.folderLeading, color: palette.muted)
                    }
                    .buttonStyle(.wholeLabel)
                    .disabled(button.off)
                    .opacity(button.off ? 0.4 : 1)
                    .fixedSize()
                    .accessibilityLabel("\(button.label) \(folder.name)")
                }
            }
            .layoutPriority(3)
        }
        .padding(.horizontal, 20)
        .padding(.vertical, 8)
        .frame(maxWidth: .infinity, alignment: .leading)
        .ruled(.bottom, palette.edge)
        .accessibilityElement(children: .contain)
        .accessibilityAddTraits(.isHeader)
    }

    /// A folder header's line: 16 points for its 11 point words.
    static let folderLeading: CGFloat = 16.0 / 11.0
    /// How far apart Show in Finder and Remove sit: the header's gap of 6 and Remove's 10.
    static let folderLinkGap: CGFloat = 16

    /// What a folder's header ends with, in order: Show in Finder, then Remove; neither for a
    /// folder `root.list` didn't list.
    static func headerButtons(_ folder: FolderGroupView) -> [WindowButtonView] {
        [folder.showInFinder, folder.remove].compactMap { $0 }
    }

    /// A command's row, at least 57 high, 20 across and 12 down over its rule: its title at 13
    /// medium over its line at 12, its two switches and its actions. While a run of it is under
    /// way, or has just ended, the run's line fades in over its own, which keeps its room, so the
    /// row keeps its height.
    func commandRow(_ row: CommandRowView) -> some View {
        HStack(spacing: 12) {
            VStack(alignment: .leading, spacing: 2) {
                Text(row.title)
                    .engineType(13, .medium, color: row.dimmed ? palette.muted : palette.ink)
                    .fixedSize(horizontal: false, vertical: true)
                ZStack(alignment: .topLeading) {
                    Text(row.line)
                        .engineType(12, color: row.attention ? palette.warn : palette.muted)
                        .fixedSize(horizontal: false, vertical: true)
                        .engineShown(row.runLine == nil)
                        .accessibilityHidden(row.runLine != nil)
                    if let line = row.runLine {
                        EngineCommandRunLine(line: line, palette: palette, send: send)
                            .id(EngineCommandRunLine.key(line))
                            .engineTransition(.state)
                    }
                }
                .engineAnimates(.state, value: row.runLine.map(EngineCommandRunLine.key))
            }
            .frame(maxWidth: .infinity, alignment: .leading)
            .accessibilityElement(children: .combine)
            EngineButtonSwitch(view: row.raycast, label: "\(row.title), \(window.raycastColumn)", palette: palette, send: send)
                .frame(width: Self.switchColumn)
            EngineButtonSwitch(view: row.deck, label: "\(row.title), \(window.deckColumn)", palette: palette, send: send)
                .frame(width: Self.switchColumn)
            rowActions(row)
                .frame(width: Self.actionsColumn, alignment: .trailing)
        }
        .padding(.horizontal, 20)
        .padding(.vertical, 12)
        .frame(minHeight: 57 - LineBox.border)
        .ruled(.bottom, palette.edge)
        .accessibilityElement(children: .contain)
    }

    /// A row's actions, 6 apart at the column's end: Review on the action fill, or Run and Allow
    /// several runs at once, then Disable or Enable, then Archive.
    func rowActions(_ row: CommandRowView) -> some View {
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

    /// A row's icon buttons in order: Run, Allow several runs at once, Disable or Enable, then
    /// Archive.
    static func iconButtons(_ row: CommandRowView) -> [RowIconButtonView] {
        [row.run, row.several, row.lifecycle, row.archive].compactMap { $0 }
    }

    /// An archived command's row, at least 57 high with no rule: its title and its line in the
    /// muted ink, the line's help the full path of the folder it came from, and Restore.
    func archivedRow(_ row: ArchivedRowView) -> some View {
        HStack(spacing: 12) {
            VStack(alignment: .leading, spacing: 2) {
                Text(row.title)
                    .engineType(13, .medium, color: palette.muted)
                    .fixedSize(horizontal: false, vertical: true)
                EngineLine.text(row.line, size: 12, color: palette.muted, palette: palette)
                    .engineType(12, color: palette.muted)
                    .accessibilityLabel(StatusLine.plain(row.line))
                    .engineTooltip(row.fullPath ?? "")
            }
            .frame(maxWidth: .infinity, alignment: .leading)
            .accessibilityElement(children: .combine)
            // The combined element says the path as its hint, as the line's help would alone.
            .accessibilityHint(row.fullPath ?? "")
            smallButton(row.restore)
        }
        .padding(.horizontal, 20)
        .padding(.vertical, 12)
        .frame(minHeight: 57)
    }

    func smallButton(_ button: WindowButtonView) -> some View {
        Button(button.label) { send(button.action) }
            .buttonStyle(EngineSmallPillStyle(palette: palette, touchID: button.touchId))
            .disabled(button.off)
            .accessibilityHint(button.touchIdLabel ?? "")
    }

    // MARK: Footer

    var footer: some View {
        EngineLeadingFooter(lead: window.addFolder, glyph: .folderPlus, note: footerNote.text,
                            noteColor: footerNote.color, done: window.done, palette: palette, send: send)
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
}

/// A command row's line about its run: a 12 point mark, 6, then the core's words at 12 in the body
/// ink, their digits of one width so the time counts up in place. The mark is the loader, turning,
/// while the run is under way, then the check in the success ink, the cross in the danger ink, or
/// in the muted ink for a run a stop cancelled. Once the run ended the line is a button that opens
/// its result.
struct EngineCommandRunLine: View {
    let line: CommandRunLineView
    let palette: EnginePalette
    let send: (Action) -> Void

    static let markSize: CGFloat = 12

    /// What the line crossfades on: another run or another mark, never the time.
    static func key(_ line: CommandRunLineView) -> String {
        "\(line.runId) \(line.mark)"
    }

    static func look(_ mark: CommandRunMark, _ palette: EnginePalette) -> (glyph: EngineGlyph, ink: Color, spins: Bool) {
        switch mark {
        case .waiting, .running, .stopping: return (.loader, palette.body, true)
        case .finished: return (.check, palette.ok, false)
        case .failed: return (.close, palette.danger, false)
        case .stopped: return (.close, palette.muted, false)
        }
    }

    var body: some View {
        if let open = line.open {
            Button { send(open) } label: { content }
                .buttonStyle(.wholeLabel)
        } else {
            content
        }
    }

    var content: some View {
        HStack(spacing: 6) {
            mark
            Text(line.words)
                .monospacedDigit()
                .engineType(12, color: palette.body)
                .lineLimit(1)
                .engineStill()
        }
    }

    @ViewBuilder var mark: some View {
        let look = Self.look(line.mark, palette)
        let glyph = EngineGlyphView(glyph: look.glyph, size: Self.markSize, color: look.ink)
        if look.spins {
            glyph.engineSpinning()
        } else {
            glyph
        }
    }
}

/// The question Remove asks under its folder's header, and Stop under its command's row: on the danger background over the danger
/// border as its rule, 20 across and 12 down, its title at 13 medium in the ink over its message at
/// 12 in the body ink, 4 apart, then 12 below them Cancel and Remove on the danger fill, small, at
/// its end. Remove carries no Touch ID mark: removing a folder takes none.
struct EngineRemoveFolderQuestion: View {
    let question: WindowQuestionView
    let palette: EnginePalette
    let send: (Action) -> Void

    var body: some View {
        VStack(alignment: .leading, spacing: 12) {
            VStack(alignment: .leading, spacing: 4) {
                Text(question.title)
                    .engineType(13, .medium, color: palette.ink)
                    .fixedSize(horizontal: false, vertical: true)
                    .accessibilityAddTraits(.isHeader)
                Text(question.message)
                    .engineType(12, color: palette.body)
                    .fixedSize(horizontal: false, vertical: true)
            }
            HStack(spacing: 8) {
                Spacer(minLength: 0)
                Button(question.cancel.label) { send(question.cancel.action) }
                    .buttonStyle(EngineSmallPillStyle(palette: palette))
                    .disabled(question.cancel.off)
                Button(question.confirm.label) { send(question.confirm.action) }
                    .buttonStyle(EngineSmallPillStyle(palette: palette, touchID: question.confirm.touchId, fill: .danger))
                    .disabled(question.confirm.off)
                    .accessibilityHint(question.confirm.touchIdLabel ?? "")
            }
        }
        .padding(.horizontal, 20)
        .padding(.vertical, 12)
        .frame(maxWidth: .infinity, alignment: .leading)
        .background(palette.dangerBg)
        .ruled(.bottom, palette.dangerBorder)
        .accessibilityElement(children: .contain)
    }
}

/// A Raycast or Deck switch, as Graphite draws one: 32 by 18 with 2 inside; on, the action track
/// with a 14 point knob in the action text at its end; off, the raised track inside the edge with
/// a 12 point knob at its start, on the surface inside the control edge's ring. It is off for a
/// press while the core gives no toggle, its help saying why, and said with the core's words when
/// turning it on takes Touch ID. It is a button rather than a platform toggle so the core, not
/// the control, decides its state.
struct EngineButtonSwitch: View {
    let view: ButtonSwitchView
    let label: String
    let palette: EnginePalette
    let send: (Action) -> Void

    var body: some View {
        Button {
            if let toggle = view.toggle { send(toggle) }
        } label: {
            EngineSwitchLook(on: view.on, palette: palette)
                .contentShape(Capsule())
        }
        .buttonStyle(.wholeLabel)
        .disabled(view.toggle == nil)
        .engineTooltip(view.help ?? "")
        .accessibilityLabel(label)
        // The platform's own toggle trait says whether it is on.
        .accessibilityAddTraits(view.on ? [.isToggle, .isSelected] : .isToggle)
        .accessibilityHint(view.help ?? view.touchIdLabel ?? "")
    }
}

/// How Graphite's switch looks, on or off: 32 by 18, its knob 2 in from its end. It has one
/// knob, which slides to its other end on `state` as the core turns it on or off while its track
/// and its knob's fill and ring crossfade; under Reduce Motion the knob stays put at each end and
/// the two crossfade.
struct EngineSwitchLook: View {
    let on: Bool
    let palette: EnginePalette

    static let size = CGSize(width: 32, height: 18)

    var body: some View {
        EngineMotionLookReader { look in
            ZStack(alignment: .topLeading) {
                Capsule().fill(palette.raised)
                    .overlay(Capsule().strokeBorder(palette.edge, lineWidth: 1))
                    .engineShown(!on)
                Capsule().fill(palette.action)
                    .engineShown(on)
                if look.reduceMotion {
                    knob(on: false).engineShown(!on)
                    knob(on: true).engineShown(on)
                } else {
                    knob(on: on)
                }
            }
            .frame(width: Self.size.width, height: Self.size.height)
            .engineAnimates(.state, value: on)
        }
    }

    /// The knob at one end: on, 14 across in the action text, 2 in from the end; off, 12 across,
    /// the surface inside the control edge's ring, 2 in from its start inside the track's edge.
    func knob(on: Bool) -> some View {
        let side: CGFloat = on ? 14 : 12
        let center = on ? Self.size.width - 2 - side / 2 : 2 + LineBox.border + side / 2
        return Circle().fill(on ? palette.actionText : Self.offKnob(palette).fill)
            .overlay(Circle().strokeBorder(Self.offKnob(palette).ring.opacity(on ? 0 : 1), lineWidth: 1))
            .frame(width: side, height: side)
            .position(x: center, y: Self.size.height / 2)
    }

    /// The off knob, the same in both appearances: the surface inside the control edge's ring.
    static func offKnob(_ palette: EnginePalette) -> (fill: Color, ring: Color) {
        (palette.surface, palette.controlEdge)
    }
}
