// The way back from integrity lockdown (spec/design/core-screens.md, lockdown): the recovery
// page and the page for approving unchanged commands again after a re-trust, which the decision
// window shows as pages of its own, with the Graphite parts every page draws with: the heading,
// panels and the footer with the page's choices. Every word is the core's. A selection or a
// checkbox sends the core's action, and a decision's primary button sends the core's action that
// asks for presence with an effect, which the shell performs as every other. Nothing here reaches
// the presence dialog.

import OvercoilCore
import SwiftUI

// MARK: The recovery page

/// The recovery from integrity lockdown, the decision window's width: its heading, that no new
/// runs can start, what Overcoil found and what the store holds, collapsed, and the two
/// resolutions as a radio list, then the footer. Selecting a resolution sends `selectRecovery`
/// and decides nothing; Recover sends `chooseRecovery` naming the resolution the core marks
/// selected. Not now sends `cancelRecovery`.
public struct RecoverySheet: View {
    let recovery: RecoveryView
    @ObservedObject var store: ShellStore
    @Environment(\.colorScheme) private var scheme
    /// Whether what the store holds is shown: the disclosure's own state, collapsed at first.
    @SwiftUI.State private var storeShown: Bool

    public init(recovery: RecoveryView, store: ShellStore, storeShown: Bool = false) {
        self.recovery = recovery
        self.store = store
        _storeShown = SwiftUI.State(initialValue: storeShown)
    }

    var palette: EnginePalette { .of(scheme) }

    /// Whether a choice or Not now can be pressed: not while the dialog is up or the decision is
    /// on its way.
    public static func canChoose(_ recovery: RecoveryView) -> Bool {
        LockdownFooter<EmptyView>.choicesEnabled(recovery.presenceArea.status)
    }

    /// The action selecting a choice sends: the core's, naming the resolution as it came.
    public static func select(_ choice: RecoveryChoice) -> Action {
        .selectRecovery(resolution: choice.resolution)
    }

    /// The action Recover sends: the core's, naming the resolution it marks selected, or none
    /// while nothing is selected.
    public static func recover(_ recovery: RecoveryView) -> Action? {
        guard recovery.canRecover, let choice = recovery.choices.first(where: { $0.selected }) else {
            return nil
        }
        return .chooseRecovery(resolution: choice.resolution)
    }

    /// What a screen reader says on entering the sheet.
    public static func announcement(_ recovery: RecoveryView) -> String {
        "\(recovery.title). \(recovery.cause)"
    }

    /// What a screen reader says of one choice: its label, then when to pick it and what it
    /// keeps and withdraws.
    public static func announcement(_ choice: RecoveryChoice) -> String {
        "\(choice.label). \(choice.detail)"
    }

    /// What a screen reader says of one group of what the store holds: its label, then each
    /// entry, or the line for none.
    public static func announcement(_ group: RecoveryGroup) -> String {
        if group.entries.isEmpty {
            return "\(group.label), \(group.empty)"
        }
        let entries = group.entries.map { "\($0.name), \($0.detail)" }
        return ([group.label] + entries).joined(separator: ". ")
    }

    public var body: some View {
        VStack(spacing: 0) {
            EngineScrollingBody {
                content
            }
            LockdownFooter(area: recovery.presenceArea, line: recovery.footnote, palette: palette) {
                Button(recovery.cancelLabel) {
                    store.send(.cancelRecovery)
                }
                .buttonStyle(EnginePillStyle(kind: .secondary, palette: palette))
                .disabled(!RecoverySheet.canChoose(recovery))
                Button(recovery.recoverLabel) {
                    if let action = RecoverySheet.recover(recovery) {
                        store.send(action)
                    }
                }
                // The design draws Recover and the re-approval's Approve plain, the footer's line saying
                // why Touch ID is asked (spec/design/visual-system.md, buttons).
                .buttonStyle(EnginePillStyle(kind: .primary, palette: palette))
                .disabled(RecoverySheet.recover(recovery) == nil)
            }
        }
        .frame(width: EngineMetrics.windowWidth)
        .accessibilityElement(children: .contain)
        .accessibilityLabel(RecoverySheet.announcement(recovery))
    }

    var content: some View {
        VStack(alignment: .leading, spacing: EngineMetrics.blockGap) {
            DecisionHeading(asked: [], title: recovery.title, palette: palette) {
                DecisionSummary(text: recovery.intro, palette: palette)
            }
            stoppedNotice
            causePanel
            choicesPanel
            if let note = recovery.choicesNote {
                EngineQuietNote(text: note, palette: palette)
            }
            if let notice = store.state.notice, drawsNotice(beside: recovery.presenceArea) {
                NoticeView(notice: notice, palette: palette)
            }
        }
        .padding(.horizontal, EngineMetrics.bodyAcross)
        .padding(.vertical, EngineMetrics.bodyDown)
        .frame(maxWidth: .infinity, alignment: .leading)
    }

    /// That no new runs can start, at 13 semibold in the danger ink, over what can cause it at 12
    /// in the body ink, on the danger fill inside its edge at radius 8.
    var stoppedNotice: some View {
        VStack(alignment: .leading, spacing: 4) {
            Text(recovery.stoppedTitle)
                .engineType(13, .semibold, color: palette.danger)
            Text(recovery.stoppedLine)
                .engineType(12, leading: EngineLeading.relaxed, color: palette.body)
                .fixedSize(horizontal: false, vertical: true)
        }
        .padding(.horizontal, EngineMetrics.factAcross)
        .padding(.vertical, EngineMetrics.factDown)
        .frame(maxWidth: .infinity, alignment: .leading)
        .background(RoundedRectangle(cornerRadius: EngineMetrics.radiusLarge).fill(palette.dangerBg))
        .overlay(RoundedRectangle(cornerRadius: EngineMetrics.radiusLarge).strokeBorder(palette.dangerBorder, lineWidth: 1))
        .accessibilityElement(children: .combine)
    }

    /// What Overcoil found, as one paragraph, then what the store holds, collapsed until the
    /// person opens it, in a panel headed by its label.
    var causePanel: some View {
        DecisionPanel(title: recovery.causeLabel, palette: palette) {
            VStack(alignment: .leading, spacing: EngineMetrics.factGap) {
                EngineLine.text(recovery.found, size: 13, color: palette.body, palette: palette)
                    .engineType(13, leading: EngineLeading.relaxed, color: palette.body)
                    .fixedSize(horizontal: false, vertical: true)
                    .accessibilityLabel(StatusLine.plain(recovery.found))
                Button {
                    storeShown.toggle()
                } label: {
                    HStack(alignment: .center, spacing: 6) {
                        Text(recovery.storeLabel).engineType(12, .medium, color: palette.body)
                        Text(recovery.storeSummary).engineType(12, color: palette.muted)
                        EngineGlyphView(glyph: storeShown ? .chevronUp : .chevronDown, size: 14, color: palette.body)
                            .engineCrossfade(storeShown)
                    }
                    .contentShape(Rectangle())
                }
                .buttonStyle(.wholeLabel)
                .accessibilityAddTraits(storeShown ? [.isButton, .isSelected] : .isButton)
                if storeShown {
                    storeGroups
                        .engineTransition(.reveal)
                }
            }
            .engineAnimates(.reveal, value: storeShown)
            .padding(.horizontal, EngineMetrics.factAcross)
            .padding(.vertical, EngineMetrics.factDown)
            .frame(maxWidth: .infinity, alignment: .leading)
        }
    }

    /// What the store holds, a group to a row: its label at 13 in the muted ink in a column of
    /// its own, each entry's name at 13 in the body ink beside its line at 12 in the muted ink.
    var storeGroups: some View {
        VStack(alignment: .leading, spacing: EngineMetrics.factGap) {
            ForEach(Array(recovery.store.enumerated()), id: \.offset) { _, group in
                HStack(alignment: .firstTextBaseline, spacing: 12) {
                    Text(group.label)
                        .engineType(13, color: palette.muted)
                        .frame(width: 150, alignment: .leading)
                    VStack(alignment: .leading, spacing: 4) {
                        if group.entries.isEmpty {
                            Text(group.empty).engineType(13, color: palette.muted)
                        } else {
                            ForEach(Array(group.entries.enumerated()), id: \.offset) { _, entry in
                                HStack(alignment: .firstTextBaseline, spacing: 8) {
                                    Text(entry.name).engineType(13, color: palette.body)
                                    Text(entry.detail)
                                        .engineType(12, color: palette.muted)
                                        .lineLimit(1)
                                        .truncationMode(.middle)
                                }
                            }
                        }
                    }
                    Spacer(minLength: 0)
                }
                .accessibilityElement(children: .ignore)
                .accessibilityLabel(RecoverySheet.announcement(group))
            }
        }
        .padding(.top, EngineMetrics.factGap)
        .ruled(.top, palette.edge)
    }

    /// The two resolutions as rows of a radio list in a panel headed by its label: the title,
    /// which carries the core's mark, at 13 medium in the ink, over when to pick it and what it
    /// keeps and withdraws at 12 in the muted ink, a rule between rows, the selected one on the
    /// raised fill.
    var choicesPanel: some View {
        DecisionPanel(title: recovery.choicesLabel, palette: palette) {
            VStack(alignment: .leading, spacing: 0) {
                ForEach(Array(recovery.choices.enumerated()), id: \.offset) { index, choice in
                    if index > 0 {
                        Rectangle().fill(palette.edge).frame(height: 1)
                    }
                    Button {
                        store.send(RecoverySheet.select(choice))
                    } label: {
                        VStack(alignment: .leading, spacing: 4) {
                            Text(choiceLabel(label: choice.label, chosen: choice.selected))
                                .engineType(13, .medium, color: palette.ink)
                            Text(choice.detail)
                                .engineType(12, leading: EngineLeading.relaxed, color: palette.muted)
                                .fixedSize(horizontal: false, vertical: true)
                        }
                        .padding(.horizontal, EngineMetrics.factAcross)
                        .padding(.vertical, 14)
                        .frame(maxWidth: .infinity, alignment: .leading)
                        .background(choice.selected ? palette.raised : Color.clear)
                        .contentShape(Rectangle())
                    }
                    .buttonStyle(.wholeLabel)
                    .disabled(!RecoverySheet.canChoose(recovery))
                    .accessibilityLabel(RecoverySheet.announcement(choice))
                    .accessibilityAddTraits(choice.selected ? [.isButton, .isSelected] : .isButton)
                }
            }
        }
    }
}

/// Whether a page draws the core's notice: not while its footer already shows the refusal the
/// notice carries, so the page doesn't say it twice.
func drawsNotice(beside area: PresenceArea) -> Bool {
    if case .refused = area.status {
        return false
    }
    return true
}

// MARK: Approving unchanged commands again

/// Approving unchanged commands again after a re-trust: the heading; what Overcoil checked; each
/// command the core offers as a checked row, its folder, file and how it runs under it; what each
/// approval repeats, as facts; the standing note; and the footer with Review one by one instead,
/// Cancel and Approve. Nothing on it can be changed but the checks. Approve sends
/// `confirmReapproval`; the core asks for presence with an effect, once for every checked
/// command. Cancel and Review one by one instead send `cancelReapproval`.
public struct ReapprovalSheet: View {
    let reapproval: ReapprovalView
    @ObservedObject var store: ShellStore
    @Environment(\.colorScheme) private var scheme

    public init(reapproval: ReapprovalView, store: ShellStore) {
        self.reapproval = reapproval
        self.store = store
    }

    var palette: EnginePalette { .of(scheme) }

    /// Whether a checkbox can change: never while the dialog is up or the decision is sent, so
    /// what goes out is what the sheet showed.
    public static func canToggle(_ stage: ApprovalStage) -> Bool {
        switch stage {
        case .deciding, .failed:
            return true
        case .authenticating, .sending:
            return false
        }
    }

    var choicesEnabled: Bool {
        LockdownFooter<EmptyView>.choicesEnabled(reapproval.presenceArea.status)
    }

    public var body: some View {
        VStack(spacing: 0) {
            EngineScrollingBody {
                content
            }
            LockdownFooter(area: reapproval.presenceArea, line: reapproval.presenceFootnote, palette: palette) {
                Button(reapproval.reviewLabel) { store.send(.cancelReapproval) }
                    .buttonStyle(EnginePillStyle(kind: .plain, palette: palette))
                    .disabled(!choicesEnabled)
                Button(reapproval.cancelLabel) {
                    store.send(.cancelReapproval)
                }
                .buttonStyle(EnginePillStyle(kind: .secondary, palette: palette))
                .disabled(!choicesEnabled)
                Button(reapproval.approveLabel) {
                    store.send(.confirmReapproval)
                }
                // The design draws Recover and the re-approval's Approve plain, the footer's line saying
                // why Touch ID is asked (spec/design/visual-system.md, buttons).
                .buttonStyle(EnginePillStyle(kind: .primary, palette: palette))
                .disabled(!reapproval.canApprove)
            }
        }
        .frame(width: EngineMetrics.windowWidth)
        .accessibilityElement(children: .contain)
        .accessibilityLabel(reapproval.title)
    }

    var content: some View {
        VStack(alignment: .leading, spacing: EngineMetrics.blockGap) {
            DecisionHeading(asked: [], title: reapproval.title, palette: palette) {
                DecisionSummary(text: reapproval.subtitle, palette: palette)
            }
            Text(reapproval.intro)
                .engineType(13, leading: EngineLeading.relaxed, color: palette.body)
                .fixedSize(horizontal: false, vertical: true)
            DecisionPanel(title: nil, palette: palette) {
                VStack(alignment: .leading, spacing: 0) {
                    ForEach(Array(reapproval.commands.enumerated()), id: \.element.commandId) { index, row in
                        if index > 0 {
                            Rectangle().fill(palette.edge).frame(height: 1)
                        }
                        checkRow(title: row.title, detail: row.detail, checked: row.checked) {
                            store.send(.toggleReapprovalCommand(commandId: row.commandId))
                        }
                        .accessibilityLabel(row.announcement)
                    }
                }
            }
            DecisionPanel(title: reapproval.approvalsLabel, palette: palette) {
                VStack(alignment: .leading, spacing: EngineMetrics.factGap) {
                    ForEach(Array(reapproval.approvals.enumerated()), id: \.offset) { _, fact in
                        HStack(alignment: .firstTextBaseline, spacing: EngineMetrics.propertyGap) {
                            Text(fact.label).engineType(13, color: palette.muted)
                            Spacer(minLength: 0)
                            EngineLine.text(fact.value, size: 13, color: palette.body, palette: palette)
                                .engineType(13, color: palette.body)
                                .multilineTextAlignment(.trailing)
                                .fixedSize(horizontal: false, vertical: true)
                        }
                        .accessibilityElement(children: .combine)
                    }
                }
                .padding(.horizontal, EngineMetrics.factAcross)
                .padding(.vertical, EngineMetrics.factDown)
                .frame(maxWidth: .infinity, alignment: .leading)
            }
            EngineQuietNote(text: reapproval.note, palette: palette)
            if let notice = store.state.notice, drawsNotice(beside: reapproval.presenceArea) {
                NoticeView(notice: notice, palette: palette)
            }
        }
        .padding(.horizontal, EngineMetrics.bodyAcross)
        .padding(.vertical, EngineMetrics.bodyDown)
        .frame(maxWidth: .infinity, alignment: .leading)
    }

    /// A row of the list that checks a command: its title, which carries the core's mark, at 13
    /// medium in the ink over its detail at 12 in the muted ink, the whole row the control.
    func checkRow(title: String, detail: String, checked: Bool, toggle: @escaping () -> Void) -> some View {
        Button(action: toggle) {
            VStack(alignment: .leading, spacing: 4) {
                Text(title).engineType(13, .medium, color: palette.ink)
                Text(detail)
                    .engineType(12, color: palette.muted)
                    .fixedSize(horizontal: false, vertical: true)
            }
            .padding(.horizontal, EngineMetrics.factAcross)
            .padding(.vertical, 12)
            .frame(maxWidth: .infinity, alignment: .leading)
            .contentShape(Rectangle())
        }
        .buttonStyle(.wholeLabel)
        .disabled(!ReapprovalSheet.canToggle(reapproval.stage))
        .accessibilityAddTraits(checked ? [.isButton, .isSelected] : .isButton)
    }
}

// MARK: The footer

/// A lockdown page's footer, as every decision page's: its one sentence and the page's choices.
/// The sentence says where the decision stands, from the core's `PresenceArea`: the refusal's or
/// the failure's sentence in the danger ink, "Waiting for Touch ID" in the warning ink while the
/// dialog is up, nothing while the decision is on its way, and otherwise what pressing asks. The
/// choices are off while the dialog is up or the decision is on its way, a spinner before them
/// while it is.
struct LockdownFooter<Choices: View>: View {
    let area: PresenceArea
    let line: String?
    let palette: EnginePalette
    @ViewBuilder let choices: () -> Choices

    /// Whether the page's choices can be pressed: not while the dialog is up or the decision is
    /// on its way.
    static func choicesEnabled(_ status: PresenceStatus) -> Bool {
        switch status {
        case .ready, .failed, .refused: return true
        case .waiting, .sending: return false
        }
    }

    /// What a screen reader is told when the dialog comes up, once.
    static func announcement(_ area: PresenceArea) -> String? {
        if case .waiting = area.status {
            return area.waitingTitle
        }
        return nil
    }

    var sentence: (text: String?, color: Color?) {
        switch area.status {
        case .refused(let message), .failed(let message): return (message, palette.danger)
        case .waiting: return (area.waitingTitle, palette.warn)
        case .sending: return (nil, nil)
        case .ready: return (line, nil)
        }
    }

    var body: some View {
        EngineFooter(note: sentence.text, noteColor: sentence.color, palette: palette) {
            if case .sending = area.status {
                ProgressView().controlSize(.small)
            }
            choices()
                .disabled(!Self.choicesEnabled(area.status))
        }
        // Said once each time the dialog comes up, including when the page opens with it up.
        .task(id: Self.announcement(area)) {
            if let announcement = Self.announcement(area) {
                AccessibilityNotification.Announcement(announcement).post()
            }
        }
    }
}

/// A readable notice from the core: its text at 13 in the ink and the next step when it names
/// one at 12 in the muted ink, on the danger fill at radius 8, 12 in.
struct NoticeView: View {
    let notice: Notice
    let palette: EnginePalette

    var body: some View {
        VStack(alignment: .leading, spacing: 2) {
            Text(notice.text)
                .engineType(13, color: palette.ink)
                .fixedSize(horizontal: false, vertical: true)
            if let next = notice.nextStep {
                Text(next)
                    .engineType(12, color: palette.muted)
                    .fixedSize(horizontal: false, vertical: true)
            }
        }
        .padding(12)
        .frame(maxWidth: .infinity, alignment: .leading)
        .background(RoundedRectangle(cornerRadius: EngineMetrics.radiusLarge).fill(palette.dangerBg))
        .accessibilityElement(children: .combine)
    }
}
