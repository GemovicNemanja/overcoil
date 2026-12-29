// A run's result in its own window, titled "Result" (spec/design/core-screens.md, run result; the
// canvas's "Result Success", "Result Message", "Result Failure" and "Result Running"): the core's `ResultWindowView`. The way back to a flow's
// result from its step's, the head's
// outcome chip and line, the command's title over the routine's summary, what Overcoil saw beside
// what the routine reports, the files, a text file's words in full, and the links, a flow's steps, the checks, the output, or for a run that never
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
                ResultFile(file: file, palette: palette, store: store)
                    .engineTransition(.reveal)
            }
            ForEach(Array(result.links.enumerated()), id: \.offset) { _, link in
                ResultLinkCard(link: link, palette: palette, store: store)
                    .engineTransition(.reveal)
            }
            if let title = result.stepsTitle {
                ResultSteps(title: title, progress: result.stepsProgress, steps: result.steps, palette: palette, send: send)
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
        .engineAnimates(.reveal, value: ResultArrivals(result))
        .frame(maxWidth: .infinity, alignment: .leading)
    }

    /// What a new snapshot can bring into an open result, or fold in it, each of which arrives on
    /// `reveal` while what is under it makes room.
    struct ResultArrivals: Equatable {
        let words: [Bool]
        let files: Int
        let links: Int
        let summaries: [Bool]
        let unfolded: [Bool]

        init(_ result: ResultWindowView) {
            words = [result.summary, result.failedStep].map { $0 != nil }
            files = result.files.count
            links = result.links.count
            summaries = result.steps.map { $0.summary != nil || $0.latest != nil }
            unfolded = result.files.map { $0.fold?.open ?? false } + [result.output?.fold?.open ?? false]
        }
    }

    /// Whether the output shows in its box rather than folded: the person opened it, or the core
    /// never folded it. Either way the box arrives on `reveal`, as when a running result's output
    /// grows past the fold.
    static func boxShown(_ output: ResultOutputView?, open: Bool) -> Bool {
        output.map { !$0.folded || open } ?? false
    }

    var head: some View {
        VStack(alignment: .leading, spacing: 8) {
            if let back = result.back {
                ResultBackRow(back: back, palette: palette, send: send)
            }
            HStack(spacing: 10) {
                ResultOutcomeChip(word: result.chip, tone: result.chipTone, running: result.running, palette: palette)
                EngineLine.text(result.line, size: 12, color: palette.muted, palette: palette)
                    .engineType(12, color: palette.muted)
                    .engineStill()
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
                    .engineTransition(.reveal)
            }
            // A flow's first failed step and why, in its child's words, below the summary.
            if let failed = result.failedStep {
                Text(failed)
                    .engineType(13, leading: EngineLeading.relaxed, color: palette.body)
                    .fixedSize(horizontal: false, vertical: true)
                    .engineTransition(.reveal)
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

/// The way back from a step's result to its flow's: a chevron to the left at 14 in the muted ink,
/// 6, then the flow's title at 12 medium in the muted ink, in the ink under the pointer.
struct ResultBackRow: View {
    let back: ResultBackView
    let palette: EnginePalette
    let send: (Action) -> Void
    @SwiftUI.State private var hovered = false

    var body: some View {
        Button { send(back.action) } label: {
            HStack(spacing: 6) {
                EngineGlyphView(glyph: .chevronLeft, size: 14, color: palette.muted)
                Text(verbatim: back.label)
                    .engineType(12, .medium, color: hovered ? palette.ink : palette.muted)
                    .multilineTextAlignment(.leading)
                    .fixedSize(horizontal: false, vertical: true)
            }
            .contentShape(Rectangle())
        }
        .buttonStyle(.wholeLabel)
        .onHover { hovered = $0 }
        .accessibilityLabel(back.accessibilityLabel)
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
    /// Whether the caption is a count that changes, whose digits roll.
    var counts = false
    let palette: EnginePalette

    var body: some View {
        HStack(spacing: 12) {
            Text(title)
                .engineType(13, .semibold, color: palette.ink)
                .accessibilityAddTraits(.isHeader)
            Spacer(minLength: 0)
            if let caption {
                if counts {
                    Text(caption)
                        .monospacedDigit()
                        .engineType(12, color: palette.muted)
                        .fixedSize()
                        .engineNumber(caption)
                        .engineTransition(.state)
                } else {
                    Text(caption)
                        .engineType(12, color: palette.muted)
                        .multilineTextAlignment(.trailing)
                        .fixedSize(horizontal: false, vertical: true)
                }
            }
        }
        .engineAnimates(.state, value: caption != nil)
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

/// A card's or a text panel's Open: 32 high on the surface inside the control edge.
struct ResultOpenButton: View {
    let label: String
    let palette: EnginePalette
    let open: () -> Void

    var body: some View {
        Button(action: open) {
            Text(label)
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
}

/// A row for something the routine named, in a panel: its glyph on a 32 tile, its name over where
/// it is, and Open. With nowhere to name, the name is centred beside the tile.
struct ResultCard<Open: View>: View {
    let glyph: EngineGlyph
    let name: String
    let place: String
    let palette: EnginePalette
    @ViewBuilder let open: () -> Open

    var body: some View {
        HStack(spacing: 12) {
            EngineGlyphView(glyph: glyph, size: 16, color: palette.body)
                .frame(width: 32, height: 32)
                .background(RoundedRectangle(cornerRadius: EngineMetrics.radiusMedium).fill(palette.raised))
            VStack(alignment: .leading, spacing: 0) {
                Text(verbatim: name)
                    .engineType(13, .medium, color: palette.ink)
                    .fixedSize(horizontal: false, vertical: true)
                if !place.isEmpty {
                    Text(verbatim: place)
                        .engineType(12, mono: true, color: palette.muted)
                        .fixedSize(horizontal: false, vertical: true)
                }
            }
            .frame(maxWidth: .infinity, alignment: .leading)
            open()
        }
        .padding(.horizontal, 16 + LineBox.border)
        .padding(.vertical, 14 + LineBox.border)
        .background(RoundedRectangle(cornerRadius: EngineMetrics.radiusLarge).fill(palette.surface))
        .overlay(RoundedRectangle(cornerRadius: EngineMetrics.radiusLarge).strokeBorder(palette.edge, lineWidth: 1))
    }
}

/// A file the routine named: its text in full when the core read it, or its card.
struct ResultFile: View {
    let file: ResultFileView
    let palette: EnginePalette
    let store: ShellStore

    var body: some View {
        if let text = file.text {
            ResultFileText(name: file.name, text: text, fold: file.fold, palette: palette, send: { store.send($0) }) { openButton }
        } else {
            ResultCard(glyph: .file, name: file.name, place: file.folder, palette: palette) { openButton }
        }
    }

    var openButton: some View {
        ResultOpenButton(label: file.openLabel, palette: palette) { store.perform(effect: file.open) }
    }
}

/// A text file's whole text in a panel under its name and Open: the routine's words as plain
/// text, never Markdown and with no address pressable, wrapped, its line breaks kept, and
/// selectable. A long one is folded (`EngineFoldedText`).
struct ResultFileText<Open: View>: View {
    let name: String
    let text: String
    let fold: ResultFoldView?
    let palette: EnginePalette
    let send: (Action) -> Void
    @ViewBuilder let open: () -> Open

    var body: some View {
        EngineBox(palette: palette) {
            VStack(alignment: .leading, spacing: 0) {
                HStack(spacing: 12) {
                    Text(verbatim: name)
                        .engineType(13, .semibold, color: palette.ink)
                        .fixedSize(horizontal: false, vertical: true)
                        .frame(maxWidth: .infinity, alignment: .leading)
                        .accessibilityAddTraits(.isHeader)
                    open()
                }
                .padding(.leading, EngineMetrics.factAcross + LineBox.border)
                .padding(.trailing, EngineMetrics.fileHeadingEnd + LineBox.border)
                .padding(.top, EngineMetrics.fileHeadingDown + LineBox.border)
                .padding(.bottom, EngineMetrics.fileHeadingDown)
                .ruled(.bottom, palette.edge)
                .modifier(EngineHeadingReturns(open: fold?.open ?? false))
                EngineFoldedText(line: 13 * EngineLeading.relaxed, fold: fold,
                                 below: EngineMetrics.factDown + LineBox.border, palette: palette, send: send) {
                    Text(verbatim: text)
                        .engineType(13, leading: EngineLeading.relaxed, color: palette.body)
                        .fixedSize(horizontal: false, vertical: true)
                        .textSelection(.enabled)
                        .frame(maxWidth: .infinity, alignment: .leading)
                        .padding(.horizontal, EngineMetrics.factAcross + LineBox.border)
                }
                .padding(.top, EngineMetrics.factDown)
            }
        }
    }
}

/// A link the routine reports, drawn as a file's card is: the external-link mark on the tile, the
/// routine's label over the host Overcoil read, and Open. It opens only on Open's press, through
/// the core's action, and Copy link in the card's menu sends the core's. The menu closes with the
/// press, so while the core says the link was copied its tooltip shows the row's "Copied" at once,
/// as an icon button's does.
struct ResultLinkCard: View {
    let link: LinkButtonView
    let palette: EnginePalette
    let store: ShellStore

    var body: some View {
        ResultCard(glyph: .externalLink, name: link.label, place: link.host, palette: palette) {
            ResultOpenButton(label: link.openLabel, palette: palette) { store.send(link.open) }
                .accessibilityLabel(link.accessibilityLabel)
        }
        .contentShape(Rectangle())
        .engineTooltip(link.copied ? link.copyLabel : link.url, pinned: link.copied)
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

/// A flow's steps in a panel under "Steps" with how many are done while the flow runs, each as a
/// check is drawn: its 16 point mark, 10 before its title and how it stands, over its routine's
/// summary. A step whose run exists opens its result on a press, sending the core's action. The
/// rows are the core's by their step, so each stays where it is and changes in place.
struct ResultSteps: View {
    let title: String
    var progress: String?
    let steps: [ResultStepView]
    let palette: EnginePalette
    let send: (Action) -> Void

    var body: some View {
        EngineBox(palette: palette) {
            VStack(alignment: .leading, spacing: 0) {
                ResultPanelHeading(title: title, caption: progress, counts: true, palette: palette)
                VStack(alignment: .leading, spacing: EngineMetrics.factGap) {
                    ForEach(steps, id: \.step) { step in
                        ResultStepRow(step: step, palette: palette, send: send)
                    }
                }
                .padding(.horizontal, EngineMetrics.factAcross + LineBox.border)
                .padding(.top, EngineMetrics.factDown)
                .padding(.bottom, EngineMetrics.factDown + LineBox.border)
            }
        }
    }
}

/// One step's row. It is one button whatever the step does, taking a press only while the step
/// has a run to open, so its mark and its words crossfade in place as it begins and settles.
struct ResultStepRow: View {
    let step: ResultStepView
    let palette: EnginePalette
    let send: (Action) -> Void

    /// The first line's height, which the mark and the chevron are centred on.
    static let line = 13 * EngineLeading.standard

    var body: some View {
        Button(action: press) { row.contentShape(Rectangle()) }
            .buttonStyle(.wholeLabel)
            .allowsHitTesting(step.open != nil)
            // Said as one element, a button only while it opens something.
            .accessibilityElement(children: .ignore)
            .accessibilityLabel([step.title, step.state, step.summary ?? step.latest.map { $0 + (step.latestAge ?? "") }].compactMap { $0 }.joined(separator: ", "))
            .accessibilityAddTraits(step.open == nil ? [] : .isButton)
            .accessibilityAction { press() }
    }

    func press() {
        if let open = step.open { send(open) }
    }

    var row: some View {
        HStack(alignment: .top, spacing: 10) {
            ResultStepMark(mark: step.mark, palette: palette)
                .frame(width: 16, height: Self.line)
                .engineCrossfade(step.mark)
            VStack(alignment: .leading, spacing: 2) {
                HStack(alignment: .top, spacing: 12) {
                    Text(verbatim: step.title)
                        .engineType(13, color: Self.titleInk(step.mark, palette))
                        .fixedSize(horizontal: false, vertical: true)
                        .frame(maxWidth: .infinity, alignment: .leading)
                        .engineAnimates(.state, value: step.mark)
                    stands
                }
                if let summary = step.summary {
                    Text(verbatim: summary)
                        .engineType(13, color: palette.muted)
                        .fixedSize(horizontal: false, vertical: true)
                        .engineTransition(.reveal)
                } else if let latest = step.latest {
                    latestLine(latest).engineTransition(.reveal)
                }
            }
            .frame(maxWidth: .infinity, alignment: .leading)
            // A row that opens a result says so; the others keep its room, so the states align.
            EngineGlyphView(glyph: .chevronRight, size: 16, color: palette.muted)
                .frame(height: Self.line)
                .engineShown(step.open != nil)
        }
    }

    /// What a running step wrote last, on one line cut short at its end, and how old it is, which
    /// never is. A new line crossfades with the last; its age only changes.
    func latestLine(_ text: String) -> some View {
        HStack(spacing: 0) {
            Text(verbatim: text)
                .engineType(12, color: palette.muted)
                .lineLimit(1)
                .engineCrossfade(text)
            if let age = step.latestAge {
                Text(age)
                    .monospacedDigit()
                    .engineType(12, color: palette.muted)
                    .fixedSize()
                    .engineStill()
                    .layoutPriority(1)
            }
        }
    }

    /// How the step stands: a settled one at 13, one under way or not started at 12 on the same
    /// line. Its words crossfade when they change; its time and its count only change.
    var stands: some View {
        let settled = Self.isSettled(step.mark)
        let size: CGFloat = settled ? 13 : 12
        return Text(step.state)
            .monospacedDigit()
            .engineType(size, leading: Self.line / size, color: step.mark == .running ? palette.body : palette.muted)
            .fixedSize()
            .engineStill()
            .engineCrossfade(step.phase)
    }

    static func isSettled(_ mark: StepLineMark) -> Bool {
        switch mark {
        case .done, .failed, .stopped: return true
        case .running, .waiting, .ahead: return false
        }
    }

    static func titleInk(_ mark: StepLineMark, _ palette: EnginePalette) -> Color {
        switch mark {
        case .running, .waiting: return palette.ink
        case .ahead: return palette.muted
        case .done, .failed, .stopped: return palette.body
        }
    }
}

/// A step's mark at 16: a check's or a cross, a quiet one for a step that didn't run, the loader
/// turning for one under way, and a 12 point ring for one that hasn't started.
struct ResultStepMark: View {
    let mark: StepLineMark
    let palette: EnginePalette

    var body: some View {
        switch mark {
        case .done: EngineGlyphView(glyph: .check, size: 16, color: palette.ok)
        case .failed: EngineGlyphView(glyph: .close, size: 16, color: palette.danger)
        case .stopped: EngineGlyphView(glyph: .minusCircle, size: 16, color: palette.muted)
        case .running, .waiting:
            EngineGlyphView(glyph: .loader, size: 16, color: palette.body).engineSpinning()
        case .ahead:
            Circle().strokeBorder(palette.controlEdge, lineWidth: 1).frame(width: 12, height: 12)
        }
    }
}

/// The output in a panel: its heading, the label with the exit at its end, then the lines on the
/// inset fill, 8 down, each 20 across in the monospaced face at 12 on a line twice its size and
/// wrapped where it is wider than the panel,
/// standard output in the body ink and a standard error line in the danger ink on the danger
/// fill across the panel, and under long output the row that shows it whole.
struct ResultOutputBox: View {
    let output: ResultOutputView
    let palette: EnginePalette
    let send: (Action) -> Void

    var body: some View {
        EngineBox(palette: palette) {
            VStack(alignment: .leading, spacing: 0) {
                ResultPanelHeading(title: output.label, caption: output.exit, palette: palette)
                    .modifier(EngineHeadingReturns(open: output.fold?.open ?? false))
                VStack(alignment: .leading, spacing: 0) {
                    if let empty = output.empty {
                        Text(empty)
                            .engineType(12, leading: EngineLeading.code, color: palette.muted)
                            .padding(.horizontal, EngineMetrics.factAcross + LineBox.border)
                    }
                    VStack(alignment: .leading, spacing: 0) {
                        ForEach(Array(output.lines.enumerated()), id: \.offset) { _, entry in
                            line(entry)
                        }
                    }
                    // Streamed lines arrive as they are written, never animated.
                    .engineStill()
                }
                .padding(.top, 8)
                .padding(.bottom, 8 + LineBox.border)
                .frame(maxWidth: .infinity, alignment: .leading)
                .background(palette.inset)
                if let fold = output.fold {
                    EngineFoldRow(fold: fold, palette: palette, send: send)
                }
            }
        }
    }

    @ViewBuilder func line(_ entry: OutputEntry) -> some View {
        switch entry {
        case let .line(_, stderr, line, _):
            Text(OutputEntryRow.attributed(line))
                .engineType(12, leading: EngineLeading.code, mono: true, color: stderr ? palette.danger : palette.body)
                .fixedSize(horizontal: false, vertical: true)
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
