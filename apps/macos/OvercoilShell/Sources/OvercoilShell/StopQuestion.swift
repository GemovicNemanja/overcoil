// The stop question (spec/design/core-screens.md, the stop question; the canvas's "Stop Running
// Flows Question"): pausing the schedules or disconnecting a client while flows they started run
// asks whether those flows stop or finish. It draws the core's `StopQuestionView`: Cancel, which
// decides nothing and takes Escape, "Stop them", and "Let them finish", the default. None asks for
// Touch ID; each sends the action the core put on it.

import OvercoilCore
import SwiftUI

public struct StopQuestionScreen: View {
    let question: StopQuestionView
    @ObservedObject var store: ShellStore
    @Environment(\.colorScheme) private var scheme

    public init(question: StopQuestionView, store: ShellStore) {
        self.question = question
        self.store = store
    }

    var palette: EnginePalette { .of(scheme) }

    /// The body 24 in with the title and its sentence 8 apart; the buttons under it on the same
    /// surface with no rule, 24 across and 20 below, Cancel hanging 8 into the padding.
    public var body: some View {
        VStack(alignment: .leading, spacing: 0) {
            EngineScrollingBody {
                VStack(alignment: .leading, spacing: 8) {
                    Text(question.title)
                        .engineType(15, .semibold, leading: 1.4, color: palette.ink)
                        .fixedSize(horizontal: false, vertical: true)
                        .accessibilityAddTraits(.isHeader)
                    Text(question.message)
                        .engineType(13, leading: EngineLeading.relaxed, color: palette.muted)
                        .fixedSize(horizontal: false, vertical: true)
                }
                .frame(maxWidth: .infinity, alignment: .leading)
                .padding(EngineMetrics.bodyAcross)
            }
            HStack(spacing: 8) {
                button(question.cancel, kind: .plain)
                    .keyboardShortcut(.cancelAction)
                    .padding(.leading, -8)
                Spacer(minLength: 0)
                button(question.stop, kind: .secondary)
                button(question.finish, kind: .primary)
                    .keyboardShortcut(.defaultAction)
            }
            .padding(.horizontal, EngineMetrics.bodyAcross)
            .padding(.bottom, 20)
        }
        .engineCanvas(width: EngineMetrics.questionWidth)
        .background(palette.surface)
    }

    func button(_ view: WindowButtonView, kind: EnginePillStyle.Kind) -> some View {
        Button(view.label) { store.send(view.action) }
            .buttonStyle(EnginePillStyle(kind: kind, palette: palette, touchID: view.touchId))
            .disabled(view.off)
    }
}
