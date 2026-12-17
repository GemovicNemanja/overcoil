// The question a copy opened outside the Applications folders asks once a launch
// (spec/design/core-screens.md, moving to Applications; the canvas's "Move To Applications
// Question"). It draws the core's `MoveQuestionView` as the stop question is drawn: the title and
// its sentence, why the last move didn't happen in the danger ink when the core says so, and the
// footer's "Quit", which takes Escape, and "Move to Applications", the default. Each sends the
// action the core put on it; the move itself is the core's effect.

import OvercoilCore
import SwiftUI

public struct MoveQuestionScreen: View {
    let question: MoveQuestionView
    @ObservedObject var store: ShellStore
    @Environment(\.colorScheme) private var scheme

    public init(question: MoveQuestionView, store: ShellStore) {
        self.question = question
        self.store = store
    }

    var palette: EnginePalette { .of(scheme) }

    /// The body 24 in with the title and its sentence 8 apart; the buttons under it on the same
    /// surface with no rule, at the footer's end, 24 across and 20 below.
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
                    if let problem = question.problem {
                        Text(problem)
                            .engineType(13, leading: EngineLeading.relaxed, color: palette.danger)
                            .fixedSize(horizontal: false, vertical: true)
                    }
                }
                .frame(maxWidth: .infinity, alignment: .leading)
                .padding(EngineMetrics.bodyAcross)
            }
            HStack(spacing: 8) {
                Spacer(minLength: 0)
                button(question.quit, kind: .secondary)
                    .keyboardShortcut(.cancelAction)
                button(question.moveApp, kind: .primary)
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
