// The Connections window (spec/design/core-screens.md, the Connections window; the canvas's
// "Connections Window" and "Connections Window Not Connected"): the core's
// `ConnectionsWindowView`. Under the summary its notice; then a row per client: a connected one
// with its name, the "Connected" pill, what it can do, each capability granted apart with
// Withdraw, and Disconnect; a tool not connected with its name, the pill saying where it stands,
// what connecting it gives, its Connect or Install and, for an agent host, the switch that press
// reads ("Connections Agent Connect"); Raycast's folder under Raycast's connected
// row; and Done. Every button sends the action the
// core put on it, unread.

import OvercoilCore
import SwiftUI

public struct ConnectionsWindowScreen: View {
    let window: ConnectionsWindowView
    @ObservedObject var store: ShellStore
    @Environment(\.colorScheme) private var scheme

    /// The Connections window's width, as the canvas draws it.
    static let width: CGFloat = 600

    public init(window: ConnectionsWindowView, store: ShellStore) {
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
                        EngineQuietNote(text: note, glyph: .infoCircle, palette: palette)
                            .engineTransition(.reveal)
                    }
                    if !window.rows.isEmpty {
                        EngineList(items: window.rows, key: \.key, palette: palette) { connection in
                            row(connection)
                        }
                    }
                }
                .frame(maxWidth: .infinity, alignment: .leading)
                .engineAnimates(.reveal, value: window.note)
                .padding(.horizontal, EngineMetrics.bodyAcross)
                .padding(.vertical, EngineMetrics.bodyDown)
            }
            EngineFooter(note: window.refusal, noteColor: palette.attention, palette: palette) {
                EngineWindowButton(button: window.done, kind: .primary, palette: palette, send: send)
                    .keyboardShortcut(.cancelAction)
            }
        }
        .engineCanvas(width: Self.width)
        .background(palette.pane)
    }

    func send(_ action: Action) {
        store.send(action)
    }

    /// How far each grant line sits below what is above it, as the canvas draws it.
    static let grantGap: CGFloat = 10

    /// A client's row, 20 across and 16 down over its rule: its name at 13 medium with its pill,
    /// what it can do or what connecting it gives at 12 in the muted ink and a press's detail under
    /// that, beside its button at its top end (Disconnect as an icon button, or Connect with the
    /// Touch ID mark, or Install); then each line under it in a box of its own across the row's whole width, under
    /// the button too. A screen reader hears the words, then the lines, then the button.
    /// What changes a row's shape: its grants, its detail, Raycast's folder and the agents' switch.
    static func shape(_ row: ConnectionRowView) -> [String] {
        row.grants.map(\.label) + [row.detail ?? "", row.folder == nil ? "" : "folder", row.agentRuns?.title ?? ""]
    }

    func row(_ row: ConnectionRowView) -> some View {
        VStack(alignment: .leading, spacing: 0) {
            HStack(alignment: .top, spacing: 16) {
                VStack(alignment: .leading, spacing: 4) {
                    HStack(spacing: 8) {
                        Text(row.name)
                            .engineType(13, .medium, color: palette.ink)
                            .fixedSize(horizontal: false, vertical: true)
                        let pill = Self.pillColors(row.pillTone, palette)
                        Text(row.pill)
                            .engineType(11, .medium, color: pill.ink)
                            .fixedSize()
                            .padding(.horizontal, 6)
                            .padding(.vertical, 2)
                            .background(RoundedRectangle(cornerRadius: EngineMetrics.radiusSmall).fill(pill.fill))
                    }
                    Text(row.line)
                        .engineType(12, color: palette.muted)
                        .fixedSize(horizontal: false, vertical: true)
                    if let detail = row.detail {
                        Text(detail)
                            .engineType(12, color: palette.muted)
                            .fixedSize(horizontal: false, vertical: true)
                            .engineTransition(.reveal)
                    }
                }
                .frame(maxWidth: .infinity, alignment: .leading)
                .accessibilitySortPriority(3)
                if let disconnect = row.disconnect {
                    EngineIconButton(view: disconnect, palette: palette, send: send)
                        .accessibilitySortPriority(1)
                } else if let button = row.button {
                    Button(button.label) { send(button.action) }
                        .buttonStyle(EngineSmallPillStyle(palette: palette, touchID: button.touchId))
                        .disabled(button.off)
                        .accessibilityHint(button.touchIdLabel ?? "")
                        .accessibilitySortPriority(1)
                }
            }
            ForEach(Array(row.grants.enumerated()), id: \.offset) { _, grant in
                grantLine(grant)
                    .padding(.top, Self.grantGap)
                    .accessibilitySortPriority(2)
                    .engineTransition(.reveal)
            }
            if let runs = row.agentRuns {
                agentRunsLine(runs)
                    .padding(.top, Self.grantGap)
                    .accessibilitySortPriority(2)
                    .engineTransition(.reveal)
            }
            if let folder = row.folder {
                RaycastFolderBox(folder: folder, palette: palette) { store.send($0) }
                    .padding(.top, Self.grantGap)
                    .accessibilitySortPriority(2)
                    .engineTransition(.reveal)
            }
        }
        // A grant, a detail or Raycast's folder opens in place; the pill's words change on `state`.
        .engineAnimates(.reveal, value: Self.shape(row))
        .padding(.horizontal, 20)
        .padding(.vertical, 16)
        .ruled(.bottom, palette.edge)
        .accessibilityElement(children: .contain)
    }

    /// A row's pill by the core's tone: "Connected" green on its fill, "Not connected" muted on
    /// the inset fill, as the canvas draws them, and a failed press in the danger ink.
    static func pillColors(_ tone: Tone, _ palette: EnginePalette) -> (ink: Color, fill: Color) {
        switch tone {
        case .success: return (palette.ok, palette.okBg)
        case .caution: return (palette.warn, palette.warnBg)
        case .failure: return (palette.danger, palette.dangerBg)
        case .neutral: return (palette.muted, palette.inset)
        }
    }

    /// The switch an agent host's press reads, across its row: on the inset fill inside the edge at
    /// radius 6, 12 across and 10 down, its title at 12 medium in the ink over what it lets the
    /// agent do at 12 in the muted ink, and Graphite's switch at its end.
    func agentRunsLine(_ view: AgentRunsSwitchView) -> some View {
        HStack(alignment: .top, spacing: 16) {
            VStack(alignment: .leading, spacing: 2) {
                Text(view.title).engineType(12, .medium, color: palette.ink)
                Text(view.detail)
                    .engineType(12, color: palette.muted)
                    .fixedSize(horizontal: false, vertical: true)
            }
            .frame(maxWidth: .infinity, alignment: .leading)
            .accessibilityHidden(true)
            AgentRunsSwitch(view: view, palette: palette, send: send)
        }
        .padding(.horizontal, 12 + LineBox.border)
        .padding(.vertical, 10 + LineBox.border)
        .background(RoundedRectangle(cornerRadius: EngineMetrics.radiusMedium).fill(palette.inset))
        .overlay(RoundedRectangle(cornerRadius: EngineMetrics.radiusMedium).strokeBorder(palette.edge, lineWidth: 1))
        .accessibilityElement(children: .contain)
    }

    /// A line under a client: on the inset fill inside the edge at radius 6, its words at 12 in
    /// the body ink and its button at its end, the compact small button with the Touch ID mark
    /// when the button asks for Touch ID (Allow), and otherwise the ghost (Withdraw, Install
    /// plugin, Update plugin).
    func grantLine(_ grant: GrantLineView) -> some View {
        HStack(spacing: 12) {
            Text(grant.label)
                .engineType(12, color: palette.body)
                .fixedSize(horizontal: false, vertical: true)
                .frame(maxWidth: .infinity, alignment: .leading)
            Button(grant.button.label) { send(grant.button.action) }
                .buttonStyle(EngineSmallPillStyle(
                    palette: palette,
                    touchID: grant.button.touchId,
                    compact: true,
                    fill: grant.button.touchId ? .surface : .ghost
                ))
                .disabled(grant.button.off)
                .accessibilityHint(grant.button.touchIdLabel ?? "")
        }
        .padding(.leading, 12 + LineBox.border)
        .padding(.trailing, 6 + LineBox.border)
        .padding(.vertical, 6 + LineBox.border)
        .frame(maxWidth: .infinity, alignment: .leading)
        .background(RoundedRectangle(cornerRadius: EngineMetrics.radiusMedium).fill(palette.inset))
        .overlay(RoundedRectangle(cornerRadius: EngineMetrics.radiusMedium).strokeBorder(palette.edge, lineWidth: 1))
        .background(GeometryReader { box in
            Color.clear.preference(key: ConnectionsGrantWidths.self, value: [box.size.width])
        })
        .accessibilityElement(children: .contain)
    }
}

/// The width each grant line is laid out at, which the tests read to see it spans its row.
struct ConnectionsGrantWidths: PreferenceKey {
    static let defaultValue: [CGFloat] = []

    static func reduce(value: inout [CGFloat], nextValue: () -> [CGFloat]) {
        value.append(contentsOf: nextValue())
    }
}

/// Raycast's folder and the one step that adds it in Raycast (the canvas's "Raycast Folder Step"
/// under Raycast's row in "Connections Window"), also below setup's cards: on the inset fill inside
/// the edge at radius 8, 12 across and 10 down, its parts 8 apart. The core's step at 12 in the
/// body ink, a sentence a line; the path row on the surface inside the edge at radius 6, 10 before
/// and 4 after, 4 down, the path at 12 in the monospaced face in the ink, cut at its end where it
/// doesn't fit, beside Copy path, the 28 point icon button with the copy glyph, which copies the
/// whole path the core gives, its glyph crossfading to a check and its tooltip, "Copied", shown at
/// once while the core says it was just pressed (the canvas's "Icon Button Copied"); and the hint
/// at 12 in the muted ink.
struct RaycastFolderBox: View {
    let folder: RaycastFolderView
    let palette: EnginePalette
    let send: (Action) -> Void

    var body: some View {
        VStack(alignment: .leading, spacing: 8) {
            Text(folder.step)
                .engineType(12, color: palette.body)
                .fixedSize(horizontal: false, vertical: true)
            HStack(spacing: 8) {
                Text(folder.path)
                    .engineType(12, mono: true, color: palette.ink)
                    .lineLimit(1)
                    .truncationMode(.tail)
                    .frame(maxWidth: .infinity, alignment: .leading)
                Button { send(folder.copy) } label: {
                    EngineGlyphView(glyph: folder.copied ? .check : .copy, size: EngineIconButton.glyphSize,
                                    color: palette.body)
                        .engineCrossfade(folder.copied)
                        .frame(width: EngineIconButton.side, height: EngineIconButton.side)
                        .background(RoundedRectangle(cornerRadius: EngineMetrics.radiusMedium).fill(palette.surface))
                        .overlay(RoundedRectangle(cornerRadius: EngineMetrics.radiusMedium)
                            .strokeBorder(palette.controlEdge, lineWidth: LineBox.border))
                        .contentShape(RoundedRectangle(cornerRadius: EngineMetrics.radiusMedium))
                }
                .buttonStyle(.wholeLabel)
                .engineTooltip(folder.copyLabel, pinned: folder.copied)
                .accessibilityLabel(folder.copyLabel)
            }
            .padding(.leading, 10 + LineBox.border)
            .padding(.trailing, 4 + LineBox.border)
            .padding(.vertical, 4 + LineBox.border)
            .background(RoundedRectangle(cornerRadius: EngineMetrics.radiusMedium).fill(palette.surface))
            .overlay(RoundedRectangle(cornerRadius: EngineMetrics.radiusMedium).strokeBorder(palette.edge, lineWidth: 1))
            Text(folder.hint)
                .engineType(12, color: palette.muted)
                .fixedSize(horizontal: false, vertical: true)
        }
        .padding(.horizontal, 12 + LineBox.border)
        .padding(.vertical, 10 + LineBox.border)
        .frame(maxWidth: .infinity, alignment: .leading)
        .background(RoundedRectangle(cornerRadius: EngineMetrics.radiusLarge).fill(palette.inset))
        .overlay(RoundedRectangle(cornerRadius: EngineMetrics.radiusLarge).strokeBorder(palette.edge, lineWidth: 1))
        .accessibilityElement(children: .contain)
    }
}
