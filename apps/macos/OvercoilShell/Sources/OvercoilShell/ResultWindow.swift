// A run's result in its own window, titled "Result" (spec/design/core-screens.md, run result; the
// canvas's "Result Success", "Result Failure" and "Result Running"): the core's `ResultWindowView`. The head's
// outcome chip and line, the command's title over the routine's summary, what Overcoil saw beside
// what the routine reports, the files and links, the checks, the output, or for a run that never
// started why it didn't, and for a failed run Fix with's box. Every button sends the action the core put on it; a file opens through the effect
// the core carries. Whether the folded output is opened is the window's own state, and opening
// it grows the window to fit, up to its bound (`EngineWindowHost`). Fix with's
// split button and its menu are `FixWithSplitButton`'s, and what the last press did is
// `FixWithDoneLine`'s, in the box.

import OvercoilCore
import SwiftUI

public struct ResultWindowScreen: View {
    let result: ResultWindowView
    @ObservedObject var store: ShellStore
    @Environment(\.colorScheme) private var scheme
    /// Whether the folded output of a run that succeeded is opened.
    @SwiftUI.State private var outputOpen = false

    public init(result: ResultWindowView, store: ShellStore, outputOpen: Bool = false) {
        self.result = result
        self.store = store
        _outputOpen = SwiftUI.State(initialValue: outputOpen)
    }

    var palette: EnginePalette { .of(scheme) }

    public var body: some View {
        VStack(spacing: 0) {
            EngineWindowBar(title: result.windowTitle, palette: palette)
            EngineScrollingBody {
                content
                    .padding(.horizontal, EngineMetrics.bodyAcross)
                    .padding(.vertical, EngineMetrics.bodyDown)
            }
            // The question Stop asks, across the window above the footer, while it asks.
            if let question = result.stopQuestion {
                EngineStopRunQuestion(question: question, place: .window, palette: palette, send: send)
                    .engineTransition(.reveal, from: .bottom)
            }
            footer
        }
        .engineAnimates(.reveal, value: result.stopQuestion != nil)
        .engineCanvas(width: EngineMetrics.windowWidth)
        .background(palette.pane)
        .background {
            // Escape closes the window.
            Button("") { send(result.done.action) }
                .keyboardShortcut(.cancelAction)
                .opacity(0)
                .accessibilityHidden(true)
        }
    }

    func send(_ action: Action) {
        store.send(action)
    }

    // MARK: Content

    var content: some View {
        VStack(alignment: .leading, spacing: EngineMetrics.blockGap) {
            head
            if let outcome = result.outcome {
                ResultOutcomePair(outcome: outcome, palette: palette)
            }
            ForEach(Array(result.files.enumerated()), id: \.offset) { _, file in
                ResultFileCard(file: file, palette: palette, store: store)
            }
            if !result.links.isEmpty {
                EngineFlowLayout(spacing: 8) {
                    ForEach(Array(result.links.enumerated()), id: \.offset) { _, link in
                        ResultLinkButton(link: link, palette: palette, store: store)
                    }
                }
            }
            if let title = result.checksTitle {
                ResultChecks(title: title, caption: result.checksCaption, checks: result.checks, palette: palette)
            }
            output
            if let fix = result.fixWith {
                ResultFixBox(fix: fix, palette: palette, store: store)
            }
        }
        .engineAnimates(.reveal, value: Self.boxShown(result.output, open: outputOpen))
        .frame(maxWidth: .infinity, alignment: .leading)
    }

    /// Whether the output shows in its box rather than folded: the person opened it, or the core
    /// never folded it. Either way the box arrives on `reveal`, as when a running result's output
    /// grows past the fold.
    static func boxShown(_ output: ResultOutputView?, open: Bool) -> Bool {
        output.map { !$0.folded || open } ?? false
    }

    var head: some View {
        VStack(alignment: .leading, spacing: 8) {
            HStack(spacing: 10) {
                ResultOutcomeChip(word: result.chip, tone: result.chipTone, running: result.running, palette: palette)
                EngineLine.text(result.line, size: 12, color: palette.muted, palette: palette)
                    .engineType(12, color: palette.muted)
                    .accessibilityLabel(StatusLine.plain(result.line))
            }
            Text(result.title)
                .engineType(22, .semibold, leading: EngineLeading.tight, tracking: -0.5, color: palette.ink)
                .fixedSize(horizontal: false, vertical: true)
                .accessibilityAddTraits(.isHeader)
            if let summary = result.summary {
                Text(summary)
                    .engineType(13, leading: EngineLeading.relaxed, color: palette.body)
                    .fixedSize(horizontal: false, vertical: true)
            }
            // A flow's first failed step and why, in its child's words, below the summary.
            if let failed = result.failedStep {
                Text(failed)
                    .engineType(13, leading: EngineLeading.relaxed, color: palette.body)
                    .fixedSize(horizontal: false, vertical: true)
            }
            // A run that never started says why in the runtime's words, in the summary's place.
            if let why = result.didntStart {
                Text(why)
                    .engineType(13, leading: EngineLeading.relaxed, color: palette.body)
                    .fixedSize(horizontal: false, vertical: true)
            }
        }
    }

    @ViewBuilder var output: some View {
        if let output = result.output {
            outputPanel(output)
        }
    }

    @ViewBuilder func outputPanel(_ output: ResultOutputView) -> some View {
        if output.folded && !outputOpen {
            // The folded output: a 44 high panel, its chevron, its label and its size.
            Button { outputOpen = true } label: {
                HStack(spacing: 10) {
                    EngineGlyphView(glyph: .chevronRight, size: 16, color: palette.muted)
                    Text(output.label)
                        .engineType(13, .medium, color: palette.ink)
                        .frame(maxWidth: .infinity, alignment: .leading)
                    Text(output.size).engineType(12, color: palette.muted)
                }
                .padding(.horizontal, 16 + LineBox.border)
                .frame(maxWidth: .infinity)
                .frame(height: 44)
                .background(RoundedRectangle(cornerRadius: EngineMetrics.radiusLarge).fill(palette.surface))
                .overlay(
                    RoundedRectangle(cornerRadius: EngineMetrics.radiusLarge)
                        .strokeBorder(palette.edge, lineWidth: 1)
                )
                .contentShape(Rectangle())
            }
            .buttonStyle(.wholeLabel)
            // The folded panel gives its place to the output at once, which fades in there.
            .transition(EngineMotion.pageTransition)
        } else {
            ResultOutputBox(output: output, palette: palette, send: send)
                .engineTransition(.reveal)
        }
    }

    // MARK: Footer

    var footer: some View {
        HStack(spacing: 16) {
            EngineFooterLink(label: result.copyDetails.label, glyph: result.copyDetailsCopied ? .check : .copy,
                             palette: palette) {
                send(result.copyDetails.action)
            }
            .disabled(result.copyDetails.off)
            if let refusal = result.refusal {
                Text(refusal)
                    .engineType(12, leading: EngineLeading.standard, color: palette.attention)
                    .fixedSize(horizontal: false, vertical: true)
                    .engineTransition(.state)
            }
            Spacer(minLength: 0)
            HStack(spacing: 8) {
                if let review = result.review {
                    Button { send(review.action) } label: { Text(review.label) }
                        .buttonStyle(EnginePillStyle(kind: .secondary, palette: palette))
                        .disabled(review.off)
                }
                if let again = result.runAgain {
                    Button { send(again.action) } label: {
                        HStack(spacing: EngineMetrics.buttonGlyphGap) {
                            EngineGlyphView(glyph: again.touchId ? .touchID : .retry,
                                            size: again.touchId ? EngineMetrics.buttonGlyph : EngineMetrics.secondaryGlyph,
                                            color: again.off ? palette.muted : palette.body)
                            Text(again.label)
                        }
                    }
                    .buttonStyle(EnginePillStyle(kind: .secondary, palette: palette))
                    .disabled(again.off)
                    .accessibilityHint(again.touchIdLabel ?? "")
                }
                // A run under way has Stop before Done, the core leaving it out while its
                // question asks.
                if let stop = result.stop {
                    Button { send(stop.action) } label: {
                        HStack(spacing: EngineMetrics.buttonGlyphGap) {
                            EngineGlyphView(glyph: .square, size: EngineMetrics.secondaryGlyph,
                                            color: stop.off ? palette.muted : palette.body)
                            Text(stop.label)
                        }
                    }
                    .buttonStyle(EnginePillStyle(kind: .secondary, palette: palette))
                    .disabled(stop.off)
                }
                // A failed run's footer holds Fix with where a finished one's holds Done, as the
                // canvas draws them; Escape still closes either.
                if let fix = result.fixWith {
                    FixWithSplitButton(fix: fix, store: store)
                } else {
                    EngineWindowButton(button: result.done, kind: .primary, palette: palette, send: send)
                }
            }
        }
        .engineAnimates(.reveal, value: result.refusal)
        .padding(.horizontal, EngineMetrics.bodyAcross)
        .padding(.vertical, EngineMetrics.footerDown)
        .background(palette.quiet)
        .ruled(.top, palette.rule)
    }
}

/// The outcome chip: the run's row word as its tone's badge, after a check for a run that
/// finished, a cross for one that failed, or the loader the menu's Running row shows for one
/// under way.
struct ResultOutcomeChip: View {
    let word: String
    let tone: Tone
    var running = false
    let palette: EnginePalette

    var body: some View {
        let (fill, ink, glyph) = look
        // A run that ends changes the chip in place: its fill, ink and mark crossfade.
        EngineBadge(text: word, glyph: glyph, ink: ink, fill: fill, spins: running)
            .engineCrossfade(Look(word: word, tone: tone, running: running))
    }

    /// What the chip shows, whose change crossfades it.
    struct Look: Hashable {
        let word: String
        let tone: Tone
        let running: Bool
    }

    var look: (Color, Color, EngineGlyph?) {
        if running { return (palette.raised, palette.muted, .loader) }
        switch tone {
        case .success: return (palette.okBg, palette.ok, .check)
        case .failure: return (palette.dangerBg, palette.danger, .close)
        case .caution: return (palette.warnBg, palette.warn, nil)
        case .neutral: return (palette.raised, palette.muted, nil)
        }
    }
}

/// A panel's heading: its title at 13 semibold in the ink and its caption at 12 in the muted ink
/// at its end, 20 across and 12 down over the panel's rule.
struct ResultPanelHeading: View {
    let title: String
    let caption: String?
    let palette: EnginePalette

    var body: some View {
        HStack(spacing: 12) {
            Text(title)
                .engineType(13, .semibold, color: palette.ink)
                .accessibilityAddTraits(.isHeader)
            Spacer(minLength: 0)
            if let caption {
                Text(caption)
                    .engineType(12, color: palette.muted)
                    .multilineTextAlignment(.trailing)
                    .fixedSize(horizontal: false, vertical: true)
            }
        }
        .padding(.horizontal, EngineMetrics.factAcross + LineBox.border)
        .padding(.top, EngineMetrics.panelHeadingDown + LineBox.border)
        .padding(.bottom, EngineMetrics.panelHeadingDown)
        .ruled(.bottom, palette.edge)
    }
}

/// What Overcoil saw beside what the routine reports: two columns, each its label at 11 over its
/// outcome at 13, never merged.
struct ResultOutcomePair: View {
    let outcome: OutcomePairView
    let palette: EnginePalette

    var body: some View {
        HStack(alignment: .top, spacing: 16) {
            column(label: outcome.sawLabel, words: outcome.saw, ink: palette.ink)
            if let reports = outcome.reports {
                column(label: reports.label, words: reports.outcome, ink: tone(reports.tone))
            }
        }
    }

    func column(label: String, words: String, ink: Color) -> some View {
        VStack(alignment: .leading, spacing: 4) {
            Text(label).engineType(11, color: palette.secondary)
            Text(words)
                .engineType(13, color: ink)
                .fixedSize(horizontal: false, vertical: true)
        }
        .frame(maxWidth: .infinity, alignment: .leading)
        .accessibilityElement(children: .combine)
    }

    func tone(_ tone: Tone) -> Color {
        switch tone {
        case .success: return palette.success
        case .failure: return palette.failure
        case .caution: return palette.attention
        case .neutral: return palette.ink
        }
    }
}

/// A file the routine named, in a panel: its tile, its name over its folder, and Open.
struct ResultFileCard: View {
    let file: ResultFileView
    let palette: EnginePalette
    let store: ShellStore

    var body: some View {
        HStack(spacing: 12) {
            EngineGlyphView(glyph: .file, size: 16, color: palette.body)
                .frame(width: 32, height: 32)
                .background(RoundedRectangle(cornerRadius: EngineMetrics.radiusMedium).fill(palette.raised))
            VStack(alignment: .leading, spacing: 0) {
                Text(file.name)
                    .engineType(13, .medium, color: palette.ink)
                    .fixedSize(horizontal: false, vertical: true)
                Text(file.folder)
                    .engineType(12, mono: true, color: palette.muted)
                    .fixedSize(horizontal: false, vertical: true)
            }
            .frame(maxWidth: .infinity, alignment: .leading)
            Button { store.perform(effect: file.open) } label: {
                Text(file.openLabel)
                    .engineType(13, .medium, color: palette.body)
                    .fixedSize()
                    .padding(.horizontal, 12 + LineBox.border)
                    .frame(height: EngineMetrics.cardButtonHeight)
                    .background(RoundedRectangle(cornerRadius: EngineMetrics.radiusMedium).fill(palette.surface))
                    .overlay(
                        RoundedRectangle(cornerRadius: EngineMetrics.radiusMedium)
                            .strokeBorder(palette.controlEdge, lineWidth: 1)
                    )
                    .contentShape(Rectangle())
            }
            .buttonStyle(.wholeLabel)
        }
        .padding(.horizontal, 16 + LineBox.border)
        .padding(.vertical, 14 + LineBox.border)
        .background(RoundedRectangle(cornerRadius: EngineMetrics.radiusLarge).fill(palette.surface))
        .overlay(RoundedRectangle(cornerRadius: EngineMetrics.radiusLarge).strokeBorder(palette.edge, lineWidth: 1))
    }
}

/// A link the routine reports, as visual-system.md draws a link button: in the paper tint, the
/// external-link mark in the accent, the routine's label and the host Overcoil read. It opens only on a press,
/// through the core's action, and Copy link in its menu sends the core's. The menu closes with the
/// press, so while the core says the link was copied its tooltip shows the row's "Copied" at once,
/// as an icon button's does.
struct ResultLinkButton: View {
    let link: LinkButtonView
    let palette: EnginePalette
    let store: ShellStore

    var body: some View {
        Button { store.send(link.open) } label: {
            HStack(spacing: 6) {
                EngineGlyphView(glyph: .externalLink, size: 14, color: EnginePalette.light.accent)
                Text(link.label).engineType(12.5, .medium, color: palette.paperInk)
                Text(link.host).engineType(11.5, mono: true, color: EnginePalette.light.secondary)
            }
            .padding(.horizontal, 10)
            .frame(height: 30)
            // The routine's words keep the paper's light treatment in both appearances, as the
            // paper tint has no dark token.
            .background(RoundedRectangle(cornerRadius: 8).fill(EnginePalette.light.pane))
            .overlay(RoundedRectangle(cornerRadius: 8).strokeBorder(palette.paperBorder, lineWidth: 1))
            .contentShape(Rectangle())
        }
        .buttonStyle(.wholeLabel)
        .engineTooltip(link.copied ? link.copyLabel : link.url, pinned: link.copied)
        .accessibilityLabel(link.accessibilityLabel)
        .contextMenu {
            Button(link.copyLabel) { store.send(link.copy) }
        }
    }
}

/// The routine's checks in a panel: its heading, "Checks" with how many passed, then each check,
/// a 14 point check in the success ink or a cross in the danger ink, 10 before its name.
struct ResultChecks: View {
    let title: String
    let caption: String?
    let checks: [ResultCheckView]
    let palette: EnginePalette

    var body: some View {
        EngineBox(palette: palette) {
            VStack(alignment: .leading, spacing: 0) {
                ResultPanelHeading(title: title, caption: caption, palette: palette)
                VStack(alignment: .leading, spacing: EngineMetrics.factGap) {
                    ForEach(Array(checks.enumerated()), id: \.offset) { _, check in
                        HStack(spacing: 10) {
                            EngineGlyphView(glyph: check.ok ? .check : .close, size: 16,
                                            color: check.ok ? palette.ok : palette.danger)
                            Text(check.name)
                                .engineType(13, color: palette.body)
                                .fixedSize(horizontal: false, vertical: true)
                        }
                        .accessibilityElement(children: .combine)
                    }
                }
                .padding(.horizontal, EngineMetrics.factAcross + LineBox.border)
                .padding(.top, EngineMetrics.factDown)
                .padding(.bottom, EngineMetrics.factDown + LineBox.border)
            }
        }
    }
}

/// The output in a panel: its heading, the label with the exit at its end, then the lines on the
/// inset fill, 8 down, each 20 across in the monospaced face at 12 on a line twice its size,
/// standard output in the body ink and a standard error line in the danger ink on the danger
/// fill across the panel, and Show the whole log while lines are left out.
struct ResultOutputBox: View {
    let output: ResultOutputView
    let palette: EnginePalette
    let send: (Action) -> Void

    var body: some View {
        EngineBox(palette: palette) {
            VStack(alignment: .leading, spacing: 0) {
                ResultPanelHeading(title: output.label, caption: output.exit, palette: palette)
                VStack(alignment: .leading, spacing: 0) {
                    if let empty = output.empty {
                        Text(empty)
                            .engineType(12, leading: EngineLeading.code, color: palette.muted)
                            .padding(.horizontal, EngineMetrics.factAcross + LineBox.border)
                    }
                    if !output.lines.isEmpty {
                        // A line is kept as written: a line wider than the box scrolls across
                        // in it.
                        EngineWideLines {
                            VStack(alignment: .leading, spacing: 0) {
                                ForEach(Array(output.lines.enumerated()), id: \.offset) { _, entry in
                                    line(entry)
                                }
                            }
                            // Streamed lines arrive as they are written, never animated.
                            .engineStill()
                        }
                    }
                    if let whole = output.whole {
                        Button { send(whole.action) } label: {
                            Text(whole.label)
                                .engineType(12, .medium, leading: EngineLeading.code, color: palette.body)
                                .underline()
                                .contentShape(Rectangle())
                        }
                        .buttonStyle(.wholeLabel)
                        .padding(.horizontal, EngineMetrics.factAcross + LineBox.border)
                    }
                }
                .padding(.top, 8)
                .padding(.bottom, 8 + LineBox.border)
                .frame(maxWidth: .infinity, alignment: .leading)
                .background(palette.inset)
            }
        }
    }

    @ViewBuilder func line(_ entry: OutputEntry) -> some View {
        switch entry {
        case let .line(_, stderr, line, _):
            Text(OutputEntryRow.attributed(line))
                .engineType(12, leading: EngineLeading.code, mono: true, color: stderr ? palette.danger : palette.body)
                .lineLimit(1)
                .fixedSize()
                .padding(.horizontal, EngineMetrics.factAcross + LineBox.border)
                .frame(maxWidth: .infinity, alignment: .leading)
                .background(stderr ? palette.dangerBg : Color.clear)
                .accessibilityLabel(stderr ? "\(output.stderrLabel) \(String(OutputEntryRow.attributed(line).characters))" : String(OutputEntryRow.attributed(line).characters))
        case let .gap(text):
            Text(text)
                .engineType(12, leading: EngineLeading.code, mono: true, color: palette.muted)
                .padding(.horizontal, EngineMetrics.factAcross + LineBox.border)
        }
    }
}

/// Fix with's panel: what is sent, at 13 in the body ink, over the optional note's field, 64 high
/// on the surface inside the control edge, each keystroke of which goes to the core, and what the
/// last press did.
struct ResultFixBox: View {
    let fix: FixWithView
    let palette: EnginePalette
    @ObservedObject var store: ShellStore

    var body: some View {
        EngineBox(palette: palette) {
            VStack(alignment: .leading, spacing: 12) {
                Text(fix.text)
                    .engineType(13, leading: EngineLeading.relaxed, color: palette.body)
                    .fixedSize(horizontal: false, vertical: true)
                TextField(fix.notePlaceholder, text: Binding(
                    get: { fix.note },
                    set: { store.send(.window(act: .editFixNote(text: $0))) }
                ), prompt: Text(fix.notePlaceholder).foregroundColor(palette.muted), axis: .vertical)
                .textFieldStyle(.plain)
                .font(EngineFont.font(13))
                .foregroundStyle(palette.ink)
                .lineLimit(1...)
                .padding(.horizontal, 12 + LineBox.border)
                .padding(.vertical, 10 + LineBox.border)
                .frame(maxWidth: .infinity, minHeight: 64, alignment: .topLeading)
                // The dark page sets the field on the inset fill, the light one on the surface.
                .background(
                    RoundedRectangle(cornerRadius: EngineMetrics.radiusMedium)
                        .fill(palette.dark ? palette.inset : palette.surface)
                )
                .overlay(
                    RoundedRectangle(cornerRadius: EngineMetrics.radiusMedium)
                        .strokeBorder(palette.controlEdge, lineWidth: 1)
                )
                FixWithDoneLine(fix: fix)
            }
            .padding(.horizontal, EngineMetrics.factAcross + LineBox.border)
            .padding(.vertical, EngineMetrics.factDown + LineBox.border)
        }
    }
}
