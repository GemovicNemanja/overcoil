// The decision window, titled "Needs you" (spec/design/core-screens.md, the decision window; the
// canvas's "Decision …" artboards): the core's `DecisionWindowView`, one page at a time with the
// pager in its title bar. Every page has the same parts: the line naming who asked and when, the
// title, what the page shows, and a footer with one sentence of what the decision covers, the
// button that dismisses it and the decision's own. Every button sends the action the core put on
// it; Touch ID is the core's effect. Closing the window or Escape sends the core's `close`, which
// decides nothing. It always shows a page: once nothing waits the core closes it. Focus starts on
// the dismissal, so a stray Return decides nothing.

import OvercoilCore
import SwiftUI

/// The secret a secure field holds (a Save a secret page's, or the Secrets window's Replace), until
/// the core asks for it with `sendSecretValue` once Touch ID answered. The field's own Save hands
/// it to the store as it is pressed, so the value goes to the decision that field made. The value
/// lives here and in the field only; no action, snapshot or log line carries it.
@MainActor
final class SecretFieldValue: ObservableObject {
    @Published var text = ""

    /// The value, emptied from the field as it is handed over.
    func take() -> String {
        let value = text
        text = ""
        return value
    }
}

public struct DecisionWindowScreen: View {
    let window: DecisionWindowView
    @ObservedObject var store: ShellStore
    @Environment(\.colorScheme) private var scheme

    public init(window: DecisionWindowView, store: ShellStore) {
        self.window = window
        self.store = store
    }

    var palette: EnginePalette { .of(scheme) }

    /// How wide the window is: the canvas's 560, whatever page it shows.
    static func width(_ window: DecisionWindowView) -> CGFloat {
        EngineMetrics.windowWidth
    }

    public var body: some View {
        VStack(spacing: 0) {
            EngineWindowBar(title: window.title, pager: pager, palette: palette)
            DecisionPageScreen(page: window.page, palette: palette, store: store)
                .enginePage(window.page.key)
        }
        .engineCanvas(width: Self.width(window))
        .background(palette.pane)
        .background {
            // Escape closes the window and decides nothing.
            Button("") { store.send(window.close) }
                .keyboardShortcut(.cancelAction)
                .opacity(0)
                .accessibilityHidden(true)
        }
    }

    var pager: EnginePager? {
        guard let position = window.position else { return nil }
        return EnginePager(
            position: position,
            previousLabel: window.previousLabel,
            previous: window.previous,
            nextLabel: window.nextLabel,
            next: window.next,
            palette: palette,
            send: { store.send($0) }
        )
    }
}

/// One page: its body, then its footer. A recovery or re-approval page is its sheet, which
/// draws its own heading, panels and footer with the sheet's actions.
struct DecisionPageScreen: View {
    let page: DecisionPageView
    let palette: EnginePalette
    @ObservedObject var store: ShellStore
    @StateObject private var secret = SecretFieldValue()
    @FocusState private var dismissFocused: Bool

    var body: some View {
        Group {
            switch page.body {
            case .recovery(let recovery):
                RecoverySheet(recovery: recovery, store: store)
            case .reapproval(let reapproval):
                ReapprovalSheet(reapproval: reapproval, store: store)
            default:
                VStack(spacing: 0) {
                    EngineScrollingBody {
                        content
                            .padding(.horizontal, EngineMetrics.bodyAcross)
                            .padding(.vertical, EngineMetrics.bodyDown)
                    }
                    footer
                }
            }
        }
        .accessibilityElement(children: .contain)
        .onAppear {
            dismissFocused = true
            AccessibilityNotification.Announcement(page.announcement).post()
        }
        .onDisappear {
            secret.text = ""
            if store.secretField === secret {
                store.secretField = nil
            }
        }
    }

    // MARK: Content

    var content: some View {
        VStack(alignment: .leading, spacing: EngineMetrics.blockGap) {
            DecisionHeading(asked: page.asked, title: page.title, palette: palette) {
                summary
            }
            if let refused = page.refused {
                DecisionRefusalBox(refused: refused, palette: palette, send: send)
                    .engineTransition(.reveal)
            }
            blocks
        }
        .engineAnimates(.reveal, value: page.refused != nil)
        .frame(maxWidth: .infinity, alignment: .leading)
    }

    @ViewBuilder var summary: some View {
        switch page.body {
        case .review(let review):
            if let description = review.description {
                DecisionSummary(text: description, palette: palette)
                    .frame(maxWidth: DecisionSummary.descriptionWidth, alignment: .leading)
            }
        case .changed(let changed):
            DecisionSummary(parts: changed.line, palette: palette)
        case .run(let run):
            HStack(spacing: 8) {
                if page.decide?.touchId == true {
                    EngineGlyphView(glyph: .touchID, size: 14, color: palette.muted)
                }
                Text(run.line).engineType(13, leading: EngineLeading.relaxed, color: palette.muted)
            }
        case .secret(let secret):
            DecisionSummary(text: secret.line, palette: palette)
        case .access(let access):
            if let line = access.line { DecisionSummary(text: line, palette: palette) }
        case .connect(let connect):
            DecisionSummary(text: connect.line, palette: palette)
        case .request(let request):
            if let line = request.line { DecisionSummary(parts: line, palette: palette) }
        case .settings(let settings):
            DecisionSummary(text: settings.line, palette: palette)
        case .secrets(let secrets):
            DecisionSummary(text: secrets.line, palette: palette)
        case .offer(let offer):
            if let reason = offer.reason { DecisionSummary(text: reason, palette: palette) }
        case .update(let update):
            DecisionSummary(text: update.line, palette: palette)
        case .settingsProblems(let problems):
            // The canvas sets this summary in the body ink.
            DecisionSummary(text: problems.line, palette: palette, color: palette.body)
        case .step, .cleanup, .recovery, .reapproval:
            EmptyView()
        }
    }

    @ViewBuilder var blocks: some View {
        switch page.body {
        case .review(let review):
            if let notice = review.notice {
                EngineQuietNote(text: notice, glyph: .warning, palette: palette)
            }
            if !review.facts.isEmpty {
                DecisionPanel(title: review.factsLabel, palette: palette) {
                    DecisionFactList(rows: review.facts, palette: palette, send: send)
                }
            }
            DecisionFlowLines(label: review.stepsLabel, steps: review.steps, palette: palette)
            DecisionFlowEdges(label: review.edgesLabel, edges: review.edges, palette: palette)
            DecisionReacknowledges(label: review.reacknowledgesLabel, flows: review.reacknowledges, palette: palette)
            // The Run block is the page's last panel, so showing its code moves nothing above it.
            if let block = review.runBlock {
                DecisionRunBlock(block: block, palette: palette, send: send)
            }
        case .changed(let changed):
            if let notice = changed.notice {
                EngineQuietNote(text: notice, glyph: .warning, palette: palette)
            }
            if !changed.changes.isEmpty {
                DecisionChanges(label: changed.changesLabel, changes: changed.changes, palette: palette)
            }
            DecisionDiff(changed: changed, palette: palette, send: send)
            if let attention = changed.attention {
                DecisionAttentionNote(text: attention, palette: palette)
            }
            ForEach(changed.children, id: \.commandId) { child in
                DecisionChangedChild(
                    child: child,
                    removedLabel: changed.removedLabel,
                    addedLabel: changed.addedLabel,
                    gapLabel: changed.gapLabel,
                    palette: palette
                )
            }
            DecisionFlowLines(label: changed.stepsLabel, steps: changed.steps, palette: palette)
            DecisionFlowEdges(label: changed.edgesLabel, edges: changed.edges, palette: palette)
            DecisionReacknowledges(label: changed.reacknowledgesLabel, flows: changed.reacknowledges, palette: palette)
        case .run(let run):
            if !run.target.isEmpty {
                DecisionPanel(title: nil, palette: palette) {
                    DecisionFactList(rows: run.target, palette: palette, send: send)
                }
            }
            if !run.inputs.isEmpty {
                DecisionPanel(title: run.inputsLabel, palette: palette) {
                    DecisionFactList(rows: run.inputs, palette: palette, send: send)
                }
            }
            DecisionWillRun(label: run.willRunLabel, text: run.willRun, palette: palette)
            if let ended = run.ended {
                DecisionAttentionNote(text: ended, palette: palette)
            }
        case .secret(let page):
            EngineQuietNote(text: page.note, glyph: .key, palette: palette)
            DecisionSecretField(page: page, value: secret, palette: palette)
        case .access(let access):
            EngineCanBox(can: access.can, cannot: access.cannot, palette: palette)
        case .connect(let connect):
            if let code = connect.code {
                DecisionPairingCode(code: code, palette: palette)
            }
            EngineCanBox(
                can: connect.can,
                cannot: connect.cannot,
                gap: EngineCanBox.gap(besideSwitch: connect.agentRuns != nil),
                palette: palette
            )
            if let runs = connect.agentRuns {
                AgentRunsRow(view: runs, palette: palette, send: send)
            }
        case .request(let request):
            if !request.facts.isEmpty {
                DecisionPanel(title: request.factsLabel, palette: palette) {
                    DecisionFactList(rows: request.facts, palette: palette, send: send)
                }
            }
        case .settings(let settings):
            DecisionSettingChanges(page: settings, palette: palette)
        case .secrets(let secrets):
            if secrets.copiedFromLabel == nil {
                DecisionTypedSecret(page: secrets, palette: palette)
            } else {
                DecisionSecretsCard(page: secrets, palette: palette)
            }
        case .step(let step):
            DecisionStepList(steps: step.steps, palette: palette)
        case .cleanup(let cleanup):
            DecisionStepList(
                steps: cleanup.steps,
                palette: palette,
                sectionLabel: cleanup.cleanupLabel,
                section: cleanup.cleanup
            )
        case .offer(let offer):
            if !offer.inputs.isEmpty {
                DecisionPanel(title: nil, palette: palette) {
                    DecisionFactList(rows: offer.inputs, palette: palette, send: send)
                }
            }
        case .update(let update):
            // The installed version and the release it tried, left out when none is named.
            if !update.versions.isEmpty {
                DecisionPanel(title: nil, palette: palette) {
                    DecisionFactList(rows: update.versions, palette: palette, send: send)
                }
            }
        case .settingsProblems(let problems):
            DecisionSettingsProblemList(rows: problems.rows, palette: palette)
            VStack(alignment: .leading, spacing: 8) {
                Text(problems.note)
                    .engineType(12, leading: EngineLeading.normal, color: palette.muted)
                    .fixedSize(horizontal: false, vertical: true)
                FixWithDoneLine(fix: problems.fixWith)
            }
        case .recovery, .reapproval:
            EmptyView()
        }
    }

    // MARK: Footer

    @ViewBuilder var footer: some View {
        if let note = page.note {
            DecisionDeclineNote(note: note, palette: palette, store: store)
        } else if case .settingsProblems(let problems) = page.body {
            settingsProblemsFooter(problems)
        } else {
            EngineFooter(
                note: footerNote.text,
                noteColor: footerNote.color,
                noteWidth: footerNote.width,
                alreadyRunning: alreadyRunning,
                palette: palette
            ) {
                if case .cleanup = page.body {
                    cleanupButtons
                } else {
                    buttons
                }
            }
        }
    }

    /// The settings file's problems: Open file as the footer's ghost on its left; Done, which
    /// decides nothing, as the second choice, where focus starts; and Fix with's split button,
    /// as the canvas draws them.
    func settingsProblemsFooter(_ problems: SettingsProblemsPageView) -> some View {
        HStack(spacing: 16) {
            EngineFooterLink(label: problems.openFile.label, glyph: .file, palette: palette) {
                send(problems.openFile.action)
            }
            .disabled(problems.openFile.off)
            Spacer(minLength: 0)
            HStack(spacing: 8) {
                Button(page.dismiss.label) { send(page.dismiss.action) }
                    .buttonStyle(EnginePillStyle(kind: .secondary, palette: palette))
                    .disabled(!page.dismiss.enabled)
                    .focused($dismissFocused)
                FixWithSplitButton(fix: problems.fixWith, store: store)
            }
        }
        .padding(.horizontal, EngineMetrics.bodyAcross)
        .padding(.vertical, EngineMetrics.footerDown)
        .background(palette.surface)
        .ruled(.top, palette.edge)
    }

    /// A flow's clean-up: the decision, Skip clean-up, first as the second choice, then the
    /// dismissal, Let it clean up, on the action fill, where focus starts, as the canvas draws
    /// them.
    @ViewBuilder var cleanupButtons: some View {
        if let decide = page.decide {
            Button(decide.label) { send(decide.action) }
                .buttonStyle(EnginePillStyle(kind: .secondary, palette: palette))
                .disabled(!decide.enabled)
        }
        Button(page.dismiss.label) { send(page.dismiss.action) }
            .buttonStyle(EnginePillStyle(kind: .primary, palette: palette))
            .disabled(!page.dismiss.enabled)
            .focused($dismissFocused)
    }

    @ViewBuilder var buttons: some View {
        Button(page.dismiss.label) { send(page.dismiss.action) }
            .buttonStyle(EnginePillStyle(kind: dismissKind, palette: palette))
            .disabled(!page.dismiss.enabled)
            .focused($dismissFocused)
        if let decide = page.decide {
            Button(decide.label) {
                // The value this page's field holds is the one its Save asks for.
                if case .secret = page.body {
                    store.secretField = secret
                }
                send(decide.action)
            }
                .buttonStyle(EnginePillStyle(kind: .primary, palette: palette, touchID: decide.touchId))
                .disabled(!decide.enabled)
                .accessibilityHint(decide.touchIdLabel ?? "")
        }
    }

    /// The dismissal is the second choice; a save that is done closes with its one button, Done,
    /// on the action fill.
    var dismissKind: EnginePillStyle.Kind {
        if case .secrets(let secrets) = page.body, secrets.done { return .primary }
        // The updater's failure decides nothing: its one button, Done, is on the action fill.
        if case .update = page.body { return .primary }
        return .secondary
    }

    /// The widest the sentence saying why the decision can't be made runs, as the canvas's
    /// "Decision Can't Be Approved" draws it, and the widest the page's own note runs, as
    /// "Decision Approve New Command" draws it.
    static let refusalWidth: CGFloat = 260
    static let noteWidth: CGFloat = 260
    /// The updater's failure page's note, "Turn updates off with auto_update in Settings.", runs
    /// up to 280 wide, as "Decision Update Failed" draws it.
    static let updateNoteWidth: CGFloat = 280
    /// The width of the footer's sentence for an offer whose command is already running.
    static let alreadyRunningNoteWidth: CGFloat = 270

    /// The footer's parts for an offer whose command is already running, unless the footer says
    /// that Touch ID is up or why the decision failed.
    var alreadyRunning: AlreadyRunningView? {
        guard case .offer(let offer) = page.body, page.waiting == nil, page.refusal == nil else { return nil }
        if case .failed = page.stage { return nil }
        return offer.alreadyRunning
    }

    /// The footer's sentence: while Touch ID is up, that the page waits for it; after a failed
    /// decision, the core's sentence in the danger ink, up to 240 wide as the canvas's refused
    /// pages draw it; the decision's refusal in the warning ink, up to 260 wide; or what the
    /// decision covers, up to 260 wide, or 270 for an offer whose command is already running.
    var footerNote: (text: String?, color: Color?, width: CGFloat) {
        let width = Self.noteWidth
        if let waiting = page.waiting {
            return (waiting, palette.warn, width)
        }
        if case let .failed(_, message) = page.stage {
            return (message, palette.danger, EngineMetrics.footerFailureWidth)
        }
        if let refusal = page.refusal {
            return (refusal, palette.warn, Self.refusalWidth)
        }
        if case .update = page.body {
            return (page.footer, nil, Self.updateNoteWidth)
        }
        if alreadyRunning != nil {
            return (page.footer, nil, Self.alreadyRunningNoteWidth)
        }
        return (page.footer, nil, width)
    }

    func send(_ action: Action) {
        store.send(action)
    }
}

// MARK: The heading

/// A page's heading, as the canvas draws it: who asked and when at 12 in the muted ink, the title
/// at 22 semibold in the ink on its tight line, and the summary under it, 8 apart.
struct DecisionHeading<Summary: View>: View {
    let asked: [StatusPart]
    let title: String
    let palette: EnginePalette
    @ViewBuilder let summary: () -> Summary

    var body: some View {
        VStack(alignment: .leading, spacing: 8) {
            if !asked.isEmpty {
                EngineLine.text(asked, size: 12, color: palette.muted, palette: palette)
                    .engineType(12, color: palette.muted)
                    .fixedSize(horizontal: false, vertical: true)
                    .accessibilityLabel(StatusLine.plain(asked))
            }
            Text(title)
                .engineType(22, .semibold, leading: EngineLeading.tight, tracking: -0.5, color: palette.ink)
                .fixedSize(horizontal: false, vertical: true)
                .accessibilityAddTraits(.isHeader)
            summary()
        }
    }
}

/// The sentence under a page's title: 13 in the muted ink at 1.6.
struct DecisionSummary: View {
    var text: String?
    var parts: [StatusPart]?
    let palette: EnginePalette
    /// The ink, when the page's canvas sets its summary in another than the muted one.
    var color: Color?

    /// The widest a review's description runs.
    static let descriptionWidth: CGFloat = 480

    init(text: String, palette: EnginePalette, color: Color? = nil) {
        self.text = text
        self.palette = palette
        self.color = color
    }

    init(parts: [StatusPart], palette: EnginePalette) {
        self.parts = parts
        self.palette = palette
    }

    var body: some View {
        if let parts {
            EngineLine.text(parts, size: 13, color: palette.muted, palette: palette)
                .engineType(13, leading: EngineLeading.relaxed, color: palette.muted)
                .fixedSize(horizontal: false, vertical: true)
                .accessibilityLabel(StatusLine.plain(parts))
        } else if let text {
            Text(text)
                .engineType(13, leading: EngineLeading.relaxed, color: color ?? palette.muted)
                .fixedSize(horizontal: false, vertical: true)
        }
    }
}

// MARK: Panels

/// A panel with its heading: the heading's title at 13 semibold in the ink, 20 across and 12
/// down, with what it carries at its end and a rule under it while the panel shows more; then the
/// panel's content. With no title the panel is its content alone.
struct DecisionPanel<Trailing: View, Content: View>: View {
    let title: String?
    var titleMono = false
    var ruled = true
    let palette: EnginePalette
    @ViewBuilder let trailing: () -> Trailing
    @ViewBuilder let content: () -> Content

    var body: some View {
        EngineBox(palette: palette) {
            VStack(alignment: .leading, spacing: 0) {
                if let title {
                    DecisionPanelHeading(title: title, mono: titleMono, palette: palette, trailing: trailing)
                        .ruled(.bottom, ruled ? palette.edge : nil)
                }
                content()
            }
        }
    }
}

extension DecisionPanel where Trailing == EmptyView {
    init(title: String?, palette: EnginePalette, @ViewBuilder content: @escaping () -> Content) {
        self.init(title: title, palette: palette, trailing: { EmptyView() }, content: content)
    }
}

/// A panel's heading row.
struct DecisionPanelHeading<Trailing: View>: View {
    let title: String
    var mono = false
    let palette: EnginePalette
    @ViewBuilder let trailing: () -> Trailing

    var body: some View {
        HStack(spacing: 16) {
            Text(title)
                .engineType(mono ? 12 : 13, mono ? .medium : .semibold, mono: mono, color: palette.ink)
                .lineLimit(1)
                .truncationMode(.middle)
                .accessibilityAddTraits(.isHeader)
            Spacer(minLength: 0)
            trailing()
        }
        .padding(.horizontal, EngineMetrics.factAcross)
        .padding(.vertical, EngineMetrics.panelHeadingDown)
        .frame(maxWidth: .infinity, alignment: .leading)
    }
}

/// A panel heading's control: its words at 12, then its 14 point glyph 6 after them, the whole
/// label the button. Open file is in the muted ink; the code's toggle in the body ink, medium.
struct DecisionHeadingLink: View {
    let label: String
    let glyph: EngineGlyph
    var strong = false
    let palette: EnginePalette
    let action: () -> Void

    var body: some View {
        let ink = strong ? palette.body : palette.muted
        Button(action: action) {
            HStack(spacing: 6) {
                Text(label).engineType(12, strong ? .medium : .regular, color: ink).fixedSize()
                EngineGlyphView(glyph: glyph, size: 14, color: ink)
            }
            .contentShape(Rectangle())
        }
        .buttonStyle(.wholeLabel)
    }
}

/// The property list inside a panel: 20 across and 16 down, the rows 12 apart.
struct DecisionFactList: View {
    let rows: [FactRowView]
    let palette: EnginePalette
    let send: (Action) -> Void

    var body: some View {
        let list = EngineFactsBox(rows: rows, palette: palette, send: send)
        VStack(alignment: .leading, spacing: EngineMetrics.factGap) {
            ForEach(Array(rows.enumerated()), id: \.offset) { _, row in
                list.factRow(row)
            }
        }
        .padding(.horizontal, EngineMetrics.factAcross)
        .padding(.vertical, EngineMetrics.factDown)
        .frame(maxWidth: .infinity, alignment: .leading)
    }
}

// MARK: Safety settings

/// A settings page's panel, as the canvas's "Decision Settings Change" draws it: headed
/// "Changes", then one row per change, each ruled from the one above.
struct DecisionSettingChanges: View {
    let page: SettingsPageView
    let palette: EnginePalette

    var body: some View {
        DecisionPanel(title: page.changesLabel, palette: palette) {
            VStack(alignment: .leading, spacing: 0) {
                ForEach(Array(page.rows.enumerated()), id: \.offset) { index, row in
                    DecisionSettingRow(row: row, palette: palette)
                        .ruled(.top, index == 0 ? nil : palette.edge)
                }
            }
        }
    }
}

/// The settings file's problems as the canvas's "Decision Settings Problem" draws them: one panel,
/// a rule between its rows.
struct DecisionSettingsProblemList: View {
    let rows: [SettingsProblemRowView]
    let palette: EnginePalette

    var body: some View {
        EngineBox(palette: palette) {
            VStack(alignment: .leading, spacing: 0) {
                ForEach(Array(rows.enumerated()), id: \.offset) { index, row in
                    DecisionSettingsProblemRow(row: row, palette: palette)
                        .ruled(.top, index == 0 ? nil : palette.edge)
                }
            }
        }
    }
}

/// One problem: the member's dotted name in the monospaced face at 12 in the ink, and its line
/// at 12 in the muted ink at the row's end, then 6 apart why it isn't applied at 13 in the body
/// ink at 1.6, 20 across and 14 down.
struct DecisionSettingsProblemRow: View {
    let row: SettingsProblemRowView
    let palette: EnginePalette

    var body: some View {
        VStack(alignment: .leading, spacing: 6) {
            HStack(alignment: .center, spacing: 12) {
                Text(row.member)
                    .engineType(12, mono: true, color: palette.ink)
                    .lineLimit(1)
                    .truncationMode(.middle)
                Spacer(minLength: 0)
                if let line = row.line {
                    Text(line)
                        .engineType(12, color: palette.muted)
                        .fixedSize()
                }
            }
            Text(row.reason)
                .engineType(13, leading: EngineLeading.relaxed, color: palette.body)
                .fixedSize(horizontal: false, vertical: true)
        }
        .padding(.horizontal, EngineMetrics.factAcross)
        .padding(.vertical, 14)
        .frame(maxWidth: .infinity, alignment: .leading)
        .accessibilityElement(children: .combine)
    }
}

/// One change: the scope at 12 in the muted ink with its badge at the line's end, then 6 apart
/// the key in the monospaced face at 13 in the ink, the values at 13 in the body ink, what the
/// key does at 12 in the muted ink, and what it reaches beyond it at 12 medium in the warning
/// ink, 20 across and 16 down.
struct DecisionSettingRow: View {
    let row: SettingRowView
    let palette: EnginePalette

    var body: some View {
        VStack(alignment: .leading, spacing: 6) {
            HStack(alignment: .center, spacing: 12) {
                Text(row.scope)
                    .engineType(12, color: palette.muted)
                    .fixedSize(horizontal: false, vertical: true)
                Spacer(minLength: 0)
                DecisionSettingBadge(text: row.badge, looser: row.looser, palette: palette)
            }
            Text(row.key)
                .engineType(13, mono: true, color: palette.ink)
                .fixedSize(horizontal: false, vertical: true)
            Text(row.fromTo)
                .engineType(13, color: palette.body)
                .fixedSize(horizontal: false, vertical: true)
            if let what = row.what {
                Text(what)
                    .engineType(12, leading: EngineLeading.normal, color: palette.muted)
                    .fixedSize(horizontal: false, vertical: true)
            }
            if let warning = row.warning {
                Text(warning)
                    .engineType(12, .medium, color: palette.warn)
                    .fixedSize(horizontal: false, vertical: true)
            }
        }
        .padding(.horizontal, EngineMetrics.factAcross)
        .padding(.vertical, EngineMetrics.factDown)
        .frame(maxWidth: .infinity, alignment: .leading)
        .accessibilityElement(children: .combine)
    }
}

/// A change's direction: "Looser" in the warning ink on its fill, "Stricter" muted on the
/// raised fill, at 11 medium, 8 across and 2 down at radius 4.
struct DecisionSettingBadge: View {
    let text: String
    let looser: Bool
    let palette: EnginePalette

    var body: some View {
        Text(text)
            .engineType(11, .medium, color: looser ? palette.warn : palette.muted)
            .fixedSize()
            .padding(.horizontal, 8)
            .padding(.vertical, 2)
            .background(
                RoundedRectangle(cornerRadius: EngineMetrics.radiusSmall)
                    .fill(looser ? palette.warnBg : palette.raised)
            )
    }
}

// MARK: The Run block

/// The Run block, the page's last panel: its head, "Run · bash", with the code's toggle and Open
/// file 16 apart at its end. While the code is hidden the panel is that row alone; shown, a rule
/// and the code follow inline on the inset fill, at its full length, with no scroll of its own:
/// the page scrolls once. Whether the code shows is the core's (`toggle`).
struct DecisionRunBlock: View {
    let block: RunBlockView
    let palette: EnginePalette
    let send: (Action) -> Void

    var body: some View {
        DecisionPanel(title: block.head, ruled: block.shown, palette: palette) {
            HStack(spacing: 16) {
                DecisionHeadingLink(
                    label: block.toggleLabel,
                    glyph: block.shown ? .chevronUp : .chevronDown,
                    strong: true,
                    palette: palette
                ) { send(block.toggle) }
                .accessibilityAddTraits(block.shown ? [.isButton, .isSelected] : .isButton)
                DecisionHeadingLink(label: block.openLabel, glyph: .externalLink, palette: palette) {
                    send(block.open)
                }
            }
        } content: {
            if block.shown {
                DecisionCodeLines(lines: block.lines, palette: palette)
                    .engineTransition(.reveal)
            }
        }
        .engineAnimates(.reveal, value: block.shown)
    }
}

/// The Run block's code: each line after its number, monospaced at 12 on its line of 24, on the
/// inset fill, 20 across and 12 down. A line wider than the panel wraps, its rows after the first
/// starting where its text does, under the code and never under the numbers: one number for each
/// line, on its first row.
struct DecisionCodeLines: View {
    let lines: [CodeLine]
    let palette: EnginePalette

    var body: some View {
        let numbers = DecisionLineNumbers.width(lines)
        VStack(alignment: .leading, spacing: 0) {
            ForEach(Array(lines.enumerated()), id: \.offset) { _, line in
                HStack(alignment: .firstTextBaseline, spacing: DecisionLineNumbers.gap) {
                    Text(String(line.number))
                        .engineType(12, leading: EngineLeading.code, mono: true, color: palette.muted)
                        .frame(width: numbers, alignment: .trailing)
                        .accessibilityHidden(true)
                    DecisionWrappedLine(text: line.text, color: palette.body)
                }
            }
        }
        .padding(.horizontal, EngineMetrics.factAcross)
        .padding(.vertical, 12)
        .frame(maxWidth: .infinity, alignment: .leading)
        .background(palette.inset)
    }
}

/// The line numbers' column: the canvas's 12, or as wide as the widest number, 16 before the code.
enum DecisionLineNumbers {
    static let least: CGFloat = 12
    static let gap: CGFloat = 16

    /// The column's width for `lines`: wide enough for the most digits any number has.
    static func width(_ lines: [CodeLine]) -> CGFloat {
        let digits = String(lines.map(\.number).max() ?? 1).count
        let advance = ("0" as NSString).size(withAttributes: [.font: EngineFont.nsMono(12)]).width
        return max(least, (CGFloat(digits) * advance).rounded(.up))
    }
}

/// A line of code as written, wrapping where it is wider than its room: its leading spaces become
/// the indent every row of it keeps, so a wrapped indented line stays to the right of its own
/// start.
struct DecisionWrappedLine: View {
    let text: String
    let color: Color

    /// The line's leading spaces and tabs, counted in columns, a tab as four, and the rest.
    static func indent(_ text: String) -> (columns: Int, rest: Substring) {
        var columns = 0
        var rest = Substring(text)
        while let first = rest.first, first == " " || first == "\t" {
            columns += first == "\t" ? 4 : 1
            rest = rest.dropFirst()
        }
        return (columns, rest)
    }

    var body: some View {
        let (columns, rest) = Self.indent(text)
        let advance = (" " as NSString).size(withAttributes: [.font: EngineFont.nsMono(12)]).width
        Text(String(rest))
            .engineType(12, leading: EngineLeading.code, mono: true, color: color)
            .fixedSize(horizontal: false, vertical: true)
            .padding(.leading, CGFloat(columns) * advance)
            // A zero minimum makes the line as wide as the panel offers, never wider: a line
            // wrapped at a space measures the space it ended its row on, a fraction past the edge.
            .frame(minWidth: 0, maxWidth: .infinity, alignment: .leading)
            .accessibilityLabel(text)
    }
}

// MARK: A changed version

/// What changed: its label at 12 in the muted ink, then each change as a badge: one that needs
/// the person in its tone, the others neutral, in the body ink on the raised fill.
struct DecisionChanges: View {
    let label: String
    let changes: [FactValueView]
    let palette: EnginePalette

    var body: some View {
        EngineFlowLayout(spacing: 8) {
            // As tall as a badge, so the label sits centred beside the first row of them.
            Text(label)
                .engineType(12, color: palette.muted)
                .fixedSize()
                .frame(height: 24)
                .accessibilityAddTraits(.isHeader)
            ForEach(Array(changes.enumerated()), id: \.offset) { _, change in
                let colors = change.tone.map { EngineBadge.colors($0, palette) } ?? (ink: palette.body, fill: palette.raised)
                EngineBadge(text: change.text, ink: colors.ink, fill: colors.fill)
            }
        }
    }
}

/// The change as a diff, in a panel headed by the file's name and Open file.
struct DecisionDiff: View {
    let changed: ChangedPageView
    let palette: EnginePalette
    let send: (Action) -> Void

    var body: some View {
        DecisionPanel(title: changed.fileName, titleMono: true, palette: palette) {
            DecisionHeadingLink(label: changed.openLabel, glyph: .externalLink, palette: palette) {
                send(changed.open)
            }
        } content: {
            DecisionDiffLines(
                lines: changed.diff,
                removedLabel: changed.removedLabel,
                addedLabel: changed.addedLabel,
                gapLabel: changed.gapLabel,
                palette: palette
            )
        }
    }
}

/// A command a changed flow runs that changed too, which the flow's tap approves with it again:
/// a panel headed "Also approves" and its title, with its tag as a neutral badge, holding the
/// diff of its file.
struct DecisionChangedChild: View {
    let child: ChangedChildView
    let removedLabel: String
    let addedLabel: String
    let gapLabel: String
    let palette: EnginePalette

    var body: some View {
        DecisionPanel(title: child.label, palette: palette) {
            EngineBadge(text: child.tag, ink: palette.body, fill: palette.raised, compact: true)
        } content: {
            DecisionDiffLines(
                lines: child.diff,
                removedLabel: removedLabel,
                addedLabel: addedLabel,
                gapLabel: gapLabel,
                palette: palette
            )
        }
    }
}

/// A diff's lines: each after its mark on the inset fill, a removed line on the danger fill and
/// an added one on the success fill, each said as removed or added, and the row between two
/// hunks in the muted ink with no mark, said in the core's words. A line wider than the panel
/// wraps under its own start.
struct DecisionDiffLines: View {
    let lines: [CodeLine]
    let removedLabel: String
    let addedLabel: String
    let gapLabel: String
    let palette: EnginePalette

    var body: some View {
        VStack(alignment: .leading, spacing: 0) {
            ForEach(Array(lines.enumerated()), id: \.offset) { _, line in
                row(line)
            }
        }
        .padding(.vertical, 8)
        .frame(maxWidth: .infinity, alignment: .leading)
        .background(palette.inset)
    }

    func row(_ line: CodeLine) -> some View {
        HStack(alignment: .firstTextBaseline, spacing: 12) {
            Text(DecisionDiffLines.mark(line))
                .engineType(12, leading: EngineLeading.code, mono: true, color: markColor(line))
                .frame(width: 8, alignment: .leading)
            DecisionWrappedLine(text: line.text, color: line.mark == .gap ? palette.muted : palette.body)
        }
        .padding(.horizontal, EngineMetrics.factAcross)
        .frame(maxWidth: .infinity, alignment: .leading)
        .background(fill(line))
        .accessibilityElement(children: .ignore)
        .accessibilityLabel(announcement(line))
    }

    /// A line's mark: the canvas's minus and plus.
    static func mark(_ line: CodeLine) -> String {
        switch line.mark {
        case .removed: return "-"
        case .added: return "+"
        case .same, .gap: return ""
        }
    }

    func markColor(_ line: CodeLine) -> Color {
        switch line.mark {
        case .removed: return palette.danger
        case .added: return palette.ok
        case .same, .gap: return palette.muted
        }
    }

    func fill(_ line: CodeLine) -> Color {
        switch line.mark {
        case .removed: return palette.removed
        case .added: return palette.added
        case .same, .gap: return .clear
        }
    }

    func announcement(_ line: CodeLine) -> String {
        switch line.mark {
        case .removed: return "\(removedLabel), \(line.text)"
        case .added: return "\(addedLabel), \(line.text)"
        case .same: return line.text
        case .gap: return gapLabel
        }
    }
}

/// A refused approval: on the danger fill inside the danger edge at radius 8, 16 across and 12
/// down with 8 between its parts, the 16 point warning mark and the title at 13 medium in the
/// danger ink, the words at 12 in the body ink on a line of 1.6, and the next step as a small
/// button 2 below them.
struct DecisionRefusalBox: View {
    let refused: RefusalBoxView
    let palette: EnginePalette
    let send: (Action) -> Void

    /// The box's mark: Wonder's warning at 16 in the danger ink.
    var mark: (glyph: EngineGlyph, size: CGFloat, color: Color) {
        (.warning, 16, palette.danger)
    }

    var body: some View {
        VStack(alignment: .leading, spacing: 8) {
            HStack(spacing: 8) {
                EngineGlyphView(glyph: mark.glyph, size: mark.size, color: mark.color)
                Text(refused.title)
                    .engineType(13, .medium, color: palette.danger)
                    .fixedSize(horizontal: false, vertical: true)
                    .accessibilityAddTraits(.isHeader)
            }
            Text(refused.text)
                .engineType(12, leading: EngineLeading.relaxed, color: palette.body)
                .fixedSize(horizontal: false, vertical: true)
                .frame(maxWidth: .infinity, alignment: .leading)
            if let next = refused.action {
                Button(next.label) { send(next.action) }
                    .buttonStyle(EngineSmallPillStyle(palette: palette))
                    .padding(.top, 2)
            }
        }
        .padding(.horizontal, 16)
        .padding(.vertical, 12)
        .frame(maxWidth: .infinity, alignment: .leading)
        .background(RoundedRectangle(cornerRadius: EngineMetrics.radiusLarge).fill(palette.dangerBg))
        .overlay(
            RoundedRectangle(cornerRadius: EngineMetrics.radiusLarge)
                .strokeBorder(palette.dangerBorder, lineWidth: 1)
        )
        .accessibilityElement(children: .contain)
    }
}

/// A note in the warning tone: its words at 13 medium on the warning fill at radius 8.
struct DecisionAttentionNote: View {
    let text: String
    let palette: EnginePalette

    var body: some View {
        Text(text)
            .engineType(13, .medium, leading: EngineLeading.standard, color: palette.warn)
            .fixedSize(horizontal: false, vertical: true)
            .padding(16)
            .frame(maxWidth: .infinity, alignment: .leading)
            .background(RoundedRectangle(cornerRadius: EngineMetrics.radiusLarge).fill(palette.warnBg))
    }
}

// MARK: A run

/// What will run, in a panel headed by its label: the prepared invocation monospaced at 12 on its
/// line of 24, wrapping, on the inset fill, 20 across and 12 down.
struct DecisionWillRun: View {
    let label: String
    let text: String
    let palette: EnginePalette

    var body: some View {
        DecisionPanel(title: label, palette: palette) {
            Text(text)
                .engineType(12, leading: EngineLeading.code, mono: true, color: palette.body)
                .fixedSize(horizontal: false, vertical: true)
                .textSelection(.enabled)
                .padding(.horizontal, EngineMetrics.factAcross)
                .padding(.vertical, 12)
                .frame(maxWidth: .infinity, alignment: .leading)
                .background(palette.inset)
        }
        .accessibilityElement(children: .combine)
    }
}

// MARK: Save a secret

/// Save a secret's field under its label: the label at 13 medium in the body ink, 8 over the
/// field, 40 high on the surface inside the control edge at radius 6, 12 across, its value in
/// Inter at 13 tracked 2, its reveal toggle at 16 in the muted ink at its end. Its value is the
/// page's own and leaves only through the core's `sendSecretValue`.
struct DecisionSecretField: View {
    let page: SecretPageView
    @ObservedObject var value: SecretFieldValue
    let palette: EnginePalette
    @SwiftUI.State private var revealed = false

    var body: some View {
        VStack(alignment: .leading, spacing: 8) {
            Text(page.valueLabel)
                .engineType(13, .medium, color: palette.body)
                .accessibilityHidden(true)
            HStack(spacing: 8) {
                Group {
                    if revealed {
                        TextField(page.fieldLabel, text: $value.text, prompt: Text(""))
                    } else {
                        SecureField(page.fieldLabel, text: $value.text, prompt: Text(""))
                    }
                }
                .textFieldStyle(.plain)
                .font(EngineFont.font(13))
                .tracking(2)
                .foregroundStyle(palette.ink)
                .accessibilityLabel(page.fieldLabel)
                Button { revealed.toggle() } label: {
                    EngineGlyphView(glyph: revealed ? .eyeOff : .eye, size: 16, color: palette.muted)
                        .engineCrossfade(revealed)
                        .contentShape(Rectangle())
                }
                .buttonStyle(.wholeLabel)
                .accessibilityHidden(true)
            }
            .padding(.horizontal, 12)
            .frame(height: 40)
            .background(RoundedRectangle(cornerRadius: EngineMetrics.radiusMedium).fill(palette.surface))
            .overlay(RoundedRectangle(cornerRadius: EngineMetrics.radiusMedium).strokeBorder(palette.controlEdge, lineWidth: 1))
        }
    }
}

// MARK: A flow's steps

/// A flow's steps in a panel, 8 in: each row 40 high at radius 6, 12 across, its 20 point mark,
/// its title at 13 and its state at 12, 12 apart. The step the page is about (the one waiting, or
/// a clean-up step that runs) sits on the raised fill, its title in the ink at medium. A mark is
/// a check on the success fill for one done, a cross on the danger fill for one that failed, a
/// square on the danger fill for one a stop kept from finishing, the number on the action fill
/// for the one waiting, an open ring for a clean-up step that runs and the number in a ring for
/// one not reached, whose title is muted. A stopped flow's clean-up steps follow under their
/// label, at 11 medium in the muted ink, in the same panel.
struct DecisionStepList: View {
    let steps: [DecisionStepLineView]
    let palette: EnginePalette
    var sectionLabel: String? = nil
    var section: [DecisionStepLineView] = []

    var body: some View {
        EngineBox(palette: palette) {
            VStack(alignment: .leading, spacing: 0) {
                rows(steps)
                if let sectionLabel, !section.isEmpty {
                    Text(sectionLabel)
                        .engineType(11, .medium, color: palette.muted)
                        .padding(.horizontal, 12)
                        .padding(.top, 12)
                        .padding(.bottom, 6)
                        .accessibilityAddTraits(.isHeader)
                    rows(section)
                }
            }
            .padding(8)
        }
    }

    func rows(_ lines: [DecisionStepLineView]) -> some View {
        ForEach(Array(lines.enumerated()), id: \.offset) { _, step in
            HStack(spacing: 12) {
                mark(step)
                    .engineCrossfade(step.mark)
                Text(step.title)
                    .engineType(13, stands(step) ? .medium : .regular, color: titleColor(step))
                    .fixedSize(horizontal: false, vertical: true)
                Spacer(minLength: 0)
                if !step.state.isEmpty {
                    Text(step.state)
                        .engineType(12, step.mark == .waiting ? .medium : .regular, color: stateColor(step))
                        .fixedSize()
                }
            }
            .padding(.horizontal, 12)
            .frame(minHeight: 40)
            .background(RoundedRectangle(cornerRadius: EngineMetrics.radiusMedium).fill(stands(step) ? palette.raised : .clear))
            .accessibilityElement(children: .combine)
        }
    }

    /// The step the page is about: the one waiting, or a clean-up step that runs.
    func stands(_ step: DecisionStepLineView) -> Bool {
        step.waiting || step.mark == .running
    }

    func titleColor(_ step: DecisionStepLineView) -> Color {
        if stands(step) { return palette.ink }
        return step.mark == .ahead ? palette.muted : palette.body
    }

    func stateColor(_ step: DecisionStepLineView) -> Color {
        switch step.mark {
        case .waiting: return palette.warn
        case .failed: return palette.danger
        default: return palette.muted
        }
    }

    @ViewBuilder func mark(_ step: DecisionStepLineView) -> some View {
        ZStack {
            switch step.mark {
            case .done:
                Circle().fill(palette.okBg)
                EngineGlyphView(glyph: .check, size: 14, color: palette.ok)
            case .failed:
                Circle().fill(palette.dangerBg)
                EngineGlyphView(glyph: .close, size: 14, color: palette.danger)
            case .stopped:
                Circle().fill(palette.dangerBg)
                EngineGlyphView(glyph: .square, size: 12, color: palette.danger)
            case .waiting:
                Circle().fill(palette.action)
                Text(step.number).engineType(11, .semibold, leading: nil, color: palette.actionText)
            case .running:
                EngineGlyphView(glyph: .loader, size: 16, color: palette.ink).engineSpinning()
            case .ahead:
                Circle().strokeBorder(palette.edge, lineWidth: 1)
                Text(step.number).engineType(11, .medium, leading: nil, color: palette.muted)
            }
        }
        .frame(width: 20, height: 20)
    }
}

/// A flow's steps under review, in a panel headed by its label, laid out as its property list is,
/// 20 across and 16 down with rows 12 apart: each row as tall as its 20 point ring, inside the
/// control edge, with the step's number at 11 medium in the muted ink, then 12 on its child at 13
/// in the ink, taking the room left and wrapping, and 12 on how it runs at 12 in the muted ink.
struct DecisionFlowLines: View {
    let label: String
    let steps: [FlowDecisionStepLineView]
    let palette: EnginePalette

    var body: some View {
        if !steps.isEmpty {
            DecisionPanel(title: label, palette: palette) {
                VStack(alignment: .leading, spacing: EngineMetrics.factGap) {
                    ForEach(Array(steps.enumerated()), id: \.offset) { _, step in
                        HStack(spacing: 12) {
                            ZStack {
                                Circle().strokeBorder(palette.controlEdge, lineWidth: 1)
                                Text(step.number).engineType(11, .medium, leading: nil, color: palette.muted)
                            }
                            .frame(width: 20, height: 20)
                            Text(step.child)
                                .engineType(13, color: palette.ink)
                                .fixedSize(horizontal: false, vertical: true)
                                .frame(maxWidth: .infinity, alignment: .leading)
                            Text(step.runs).engineType(12, color: palette.muted).fixedSize()
                        }
                        .frame(minHeight: 20)
                        .accessibilityElement(children: .combine)
                        if !step.inner.isEmpty {
                            DecisionInnerCommands(commands: step.inner, palette: palette)
                        }
                    }
                }
                .padding(.horizontal, EngineMetrics.factAcross)
                .padding(.vertical, EngineMetrics.factDown)
                .frame(maxWidth: .infinity, alignment: .leading)
            }
        }
    }
}

/// The commands inside a sub-flow that the same Touch ID approves, under its step: behind a 1
/// point line in the edge ink, 10 from the row's left, their names 21 past it, in line with the
/// steps' own, at 12 in the body ink and rows 8 apart, each with what it uses at its end at 12 in
/// the muted ink.
struct DecisionInnerCommands: View {
    let commands: [FlowInnerCommandView]
    let palette: EnginePalette

    var body: some View {
        VStack(alignment: .leading, spacing: 8) {
            ForEach(Array(commands.enumerated()), id: \.offset) { _, command in
                HStack(spacing: 12) {
                    Text(command.title)
                        .engineType(12, color: palette.body)
                        .fixedSize(horizontal: false, vertical: true)
                        .frame(maxWidth: .infinity, alignment: .leading)
                    if let uses = command.uses {
                        Text(uses)
                            .engineType(12, color: palette.muted)
                            .multilineTextAlignment(.trailing)
                            .fixedSize(horizontal: false, vertical: true)
                    }
                }
                .accessibilityElement(children: .combine)
            }
        }
        .padding(.leading, 22)
        .overlay(alignment: .leading) {
            Rectangle().fill(palette.edge).frame(width: 1)
        }
        .padding(.leading, 10)
    }
}

/// A flow's dynamic edges, the inputs its steps bind to values decided at run time, in a panel
/// headed by its label, laid out as its property list is, 20 across and 16 down with rows 12
/// apart: each edge as quoted data, at 12 in the monospaced face in the body ink, taking the room
/// left and wrapping, and 12 on its note, when an agent decides it, at 12 in the muted ink.
struct DecisionFlowEdges: View {
    let label: String
    let edges: [FlowEdgeLineView]
    let palette: EnginePalette

    var body: some View {
        if !edges.isEmpty {
            DecisionPanel(title: label, palette: palette) {
                VStack(alignment: .leading, spacing: EngineMetrics.factGap) {
                    ForEach(Array(edges.enumerated()), id: \.offset) { _, edge in
                        HStack(alignment: .firstTextBaseline, spacing: 12) {
                            Text(edge.text)
                                .engineType(12, mono: true, color: palette.body)
                                .fixedSize(horizontal: false, vertical: true)
                                .frame(maxWidth: .infinity, alignment: .leading)
                            if let note = edge.note {
                                Text(note).engineType(12, color: palette.muted).fixedSize()
                            }
                        }
                        .accessibilityElement(children: .combine)
                    }
                }
                .padding(.horizontal, EngineMetrics.factAcross)
                .padding(.vertical, EngineMetrics.factDown)
                .frame(maxWidth: .infinity, alignment: .leading)
            }
        }
    }
}

/// The flows the same tap re-acknowledges, in a panel headed by its label, each at 13 in the
/// body ink.
struct DecisionReacknowledges: View {
    let label: String
    let flows: [String]
    let palette: EnginePalette

    var body: some View {
        if !flows.isEmpty {
            DecisionPanel(title: label, palette: palette) {
                VStack(alignment: .leading, spacing: EngineMetrics.factGap) {
                    ForEach(Array(flows.enumerated()), id: \.offset) { _, flow in
                        Text(flow).engineType(13, color: palette.body)
                    }
                }
                .padding(.horizontal, EngineMetrics.factAcross)
                .padding(.vertical, EngineMetrics.factDown)
                .frame(maxWidth: .infinity, alignment: .leading)
            }
        }
    }
}

/// The note a decline sends the agent, in the footer while the person writes it: the prompt over
/// the field, whose every keystroke goes to the core, then Back and the decline itself.
struct DecisionDeclineNote: View {
    let note: DeclineNoteView
    let palette: EnginePalette
    @ObservedObject var store: ShellStore
    @FocusState private var focused: Bool

    var body: some View {
        VStack(alignment: .leading, spacing: 12) {
            Text(note.prompt).engineType(12, leading: EngineLeading.normal, color: palette.muted)
            TextField(note.prompt, text: Binding(
                get: { note.text },
                set: { store.send(.editDeclineNote(text: $0)) }
            ), axis: .vertical)
            .textFieldStyle(.plain)
            .font(EngineFont.font(13))
            .foregroundStyle(palette.ink)
            .lineLimit(2...4)
            .padding(10)
            .background(RoundedRectangle(cornerRadius: EngineMetrics.radiusMedium).fill(palette.surface))
            .overlay(RoundedRectangle(cornerRadius: EngineMetrics.radiusMedium).strokeBorder(palette.controlEdge, lineWidth: 1))
            .focused($focused)
            HStack(spacing: 8) {
                Spacer(minLength: 0)
                Button(note.backLabel) { store.send(note.back) }
                    .buttonStyle(EnginePillStyle(kind: .secondary, palette: palette))
                Button(note.sendLabel) { store.send(note.send) }
                    .buttonStyle(EnginePillStyle(kind: .primary, palette: palette))
            }
        }
        .padding(.horizontal, EngineMetrics.bodyAcross)
        .padding(.vertical, EngineMetrics.footerDown)
        .background(palette.surface)
        // The rule sits outside the padding, as the canvas's top border adds a point.
        .ruled(.top, palette.edge)
        .onAppear { focused = true }
    }
}

/// Lays its views out in rows, each taking every view that fits, `spacing` apart.
struct EngineFlowLayout: Layout {
    var spacing: CGFloat

    func sizeThatFits(proposal: ProposedViewSize, subviews: Subviews, cache: inout ()) -> CGSize {
        let width = proposal.width ?? .infinity
        let rows = arrange(subviews, width: width)
        let height = rows.reduce(0) { $0 + $1.height } + spacing * CGFloat(max(0, rows.count - 1))
        let widest = rows.map(\.width).max() ?? 0
        return CGSize(width: proposal.width ?? widest, height: height)
    }

    func placeSubviews(in bounds: CGRect, proposal: ProposedViewSize, subviews: Subviews, cache: inout ()) {
        var y = bounds.minY
        for row in arrange(subviews, width: bounds.width) {
            var x = bounds.minX
            for index in row.indices {
                let size = Self.size(of: subviews[index], width: bounds.width)
                subviews[index].place(at: CGPoint(x: x, y: y), proposal: ProposedViewSize(size))
                x += size.width + spacing
            }
            y += row.height + spacing
        }
    }

    struct Row {
        var indices: [Int] = []
        var width: CGFloat = 0
        var height: CGFloat = 0
    }

    /// A view's size on a row `width` wide: its own, or the row's width when it is wider, so a
    /// chip longer than the row wraps inside it rather than running past the row's end.
    static func size(of subview: LayoutSubview, width: CGFloat) -> CGSize {
        let size = subview.sizeThatFits(.unspecified)
        guard width.isFinite, size.width > width else { return size }
        return subview.sizeThatFits(ProposedViewSize(width: width, height: nil))
    }

    func arrange(_ subviews: Subviews, width: CGFloat) -> [Row] {
        var rows: [Row] = []
        var row = Row()
        for index in subviews.indices {
            let size = Self.size(of: subviews[index], width: width)
            let added = row.indices.isEmpty ? size.width : row.width + spacing + size.width
            if !row.indices.isEmpty, added > width {
                rows.append(row)
                row = Row()
            }
            row.width = row.indices.isEmpty ? size.width : row.width + spacing + size.width
            row.height = max(row.height, size.height)
            row.indices.append(index)
        }
        if !row.indices.isEmpty { rows.append(row) }
        return rows
    }
}


/// The pairing code of a request the client began itself, which the person matches with the one
/// the client shows: the core's line at 12 in the muted ink beside the code at 20 semibold in the
/// monospaced face tracked 2, on the inset fill inside the edge at radius 8, 20 across and 16
/// down.
struct DecisionPairingCode: View {
    let code: PairingCodeView
    let palette: EnginePalette

    var body: some View {
        HStack(alignment: .center, spacing: 16) {
            Text(code.line)
                .engineType(12, color: palette.muted)
                .fixedSize(horizontal: false, vertical: true)
            Spacer(minLength: 0)
            Text(code.code)
                .engineType(20, .semibold, leading: 1.2, tracking: 2, mono: true, color: palette.ink)
                .fixedSize()
        }
        .padding(.horizontal, EngineMetrics.factAcross)
        .padding(.vertical, EngineMetrics.factDown)
        .frame(maxWidth: .infinity, alignment: .leading)
        .background(RoundedRectangle(cornerRadius: EngineMetrics.radiusLarge).fill(palette.inset))
        .overlay(RoundedRectangle(cornerRadius: EngineMetrics.radiusLarge).strokeBorder(palette.edge, lineWidth: 1))
        .accessibilityElement(children: .combine)
    }
}

/// The secrets a client asked to save from a file, as the canvas's "Decision Secret Import"
/// artboards draw them: a panel headed by where the values come from, then a header row on the
/// inset fill naming the two columns at 11 medium in the muted ink, and one row per secret, the
/// name monospaced at 12 in the ink and its key monospaced at 12 in the muted ink, each column
/// half the row, with the core's note under the key in its tone. After a save that left entries
/// unsaved, each row leads with a check in the success ink or a cross in the danger ink.
struct DecisionSecretsCard: View {
    let page: SecretsPageView
    let palette: EnginePalette

    /// The marks' column, before the names.
    static let markWidth: CGFloat = 20

    var marked: Bool { page.rows.contains { $0.saved != nil } }

    var body: some View {
        DecisionPanel(title: nil, palette: palette) {
            VStack(spacing: 0) {
                HStack(alignment: .center, spacing: 16) {
                    Text(page.fromLabel).engineType(13, color: palette.muted).fixedSize()
                    Spacer(minLength: 0)
                    Text(page.from)
                        .engineType(page.fromCode ? 12 : 13, mono: page.fromCode, color: palette.body)
                        .multilineTextAlignment(.trailing)
                        .fixedSize(horizontal: false, vertical: true)
                }
                .padding(.horizontal, EngineMetrics.factAcross)
                .padding(.vertical, 12)
                .accessibilityElement(children: .combine)
                .ruled(.bottom, palette.edge)
                columns(mark: { Color.clear.frame(height: 1) }) {
                    Text(page.savedAsLabel).engineType(11, .medium, color: palette.muted)
                } second: {
                    if let copiedFrom = page.copiedFromLabel {
                        Text(copiedFrom).engineType(11, .medium, color: palette.muted)
                    }
                }
                .padding(.vertical, 10)
                .background(palette.inset)
                .accessibilityHidden(true)
                ForEach(Array(page.rows.enumerated()), id: \.offset) { index, row in
                    Rectangle().fill(palette.edge).frame(height: 1)
                    secretRow(row)
                }
            }
        }
    }

    /// A row's columns: the mark's, when the page marks its rows, then two halves 12 apart.
    func columns<Mark: View, First: View, Second: View>(
        alignment: VerticalAlignment = .center,
        @ViewBuilder mark: () -> Mark,
        @ViewBuilder first: () -> First,
        @ViewBuilder second: () -> Second
    ) -> some View {
        HStack(alignment: alignment, spacing: 12) {
            if marked {
                mark().frame(width: Self.markWidth, alignment: .leading)
            }
            first().frame(maxWidth: .infinity, alignment: .leading)
            second().frame(maxWidth: .infinity, alignment: .leading)
        }
        .padding(.horizontal, EngineMetrics.factAcross)
    }

    func secretRow(_ row: SecretsRowView) -> some View {
        columns(alignment: row.note == nil ? .center : .top) {
            if let saved = row.saved {
                EngineGlyphView(glyph: saved ? .check : .close, size: 16, color: saved ? palette.ok : palette.danger)
                    .padding(.top, row.note == nil ? 0 : 2)
            }
        } first: {
            Text(row.slot)
                .engineType(12, mono: true, color: palette.ink)
                .fixedSize(horizontal: false, vertical: true)
        } second: {
            VStack(alignment: .leading, spacing: 4) {
                if let key = row.key {
                    Text(key)
                        .engineType(12, mono: row.keyCode, color: palette.muted)
                        .fixedSize(horizontal: false, vertical: true)
                }
                if let note = row.note {
                    Text(note)
                        .engineType(12, color: row.noteTone.map { EngineLine.tone($0, palette) } ?? palette.muted)
                        .fixedSize(horizontal: false, vertical: true)
                }
            }
        }
        .padding(.vertical, 12)
        .accessibilityElement(children: .combine)
    }
}

/// A value typed into the command line, as the canvas's "Decision Secret Typed" draws it: a
/// property list of where it comes from and the name it is saved under, with the core's note
/// under the name in its tone.
struct DecisionTypedSecret: View {
    let page: SecretsPageView
    let palette: EnginePalette

    var body: some View {
        DecisionPanel(title: nil, palette: palette) {
            VStack(alignment: .leading, spacing: EngineMetrics.factGap) {
                row(page.fromLabel) {
                    Text(page.from)
                        .engineType(page.fromCode ? 12 : 13, mono: page.fromCode, color: palette.body)
                        .multilineTextAlignment(.trailing)
                        .fixedSize(horizontal: false, vertical: true)
                }
                ForEach(Array(page.rows.enumerated()), id: \.offset) { _, secret in
                    row(page.savedAsLabel) {
                        VStack(alignment: .trailing, spacing: 4) {
                            Text(secret.slot)
                                .engineType(12, mono: true, color: palette.body)
                                .multilineTextAlignment(.trailing)
                                .fixedSize(horizontal: false, vertical: true)
                            if let note = secret.note {
                                Text(note)
                                    .engineType(12, color: secret.noteTone.map { EngineLine.tone($0, palette) } ?? palette.muted)
                                    .multilineTextAlignment(.trailing)
                                    .fixedSize(horizontal: false, vertical: true)
                            }
                        }
                    }
                }
            }
            .padding(.horizontal, EngineMetrics.factAcross)
            .padding(.vertical, EngineMetrics.factDown)
            .frame(maxWidth: .infinity, alignment: .leading)
        }
    }

    func row<Value: View>(_ label: String, @ViewBuilder value: () -> Value) -> some View {
        HStack(alignment: .center, spacing: EngineMetrics.propertyGap) {
            Text(label).engineType(13, color: palette.muted).fixedSize()
            Spacer(minLength: 0)
            value()
        }
        .accessibilityElement(children: .combine)
    }
}
