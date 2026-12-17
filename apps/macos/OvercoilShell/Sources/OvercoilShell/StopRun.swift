// The question Stop asks before it stops a run (spec/design/core-screens.md, stopping a run; the
// canvas's "Menu Bar Menu Stop Question" and "Result Running Stop Question"): the core's
// `WindowQuestionView`, its title over its sentence and its Cancel and Stop at its end, each
// sending the action the core put on it. The menu asks in a box under the run's row, a result in a
// strip across the window above its footer.

import OvercoilCore
import SwiftUI

struct EngineStopRunQuestion: View {
    /// Where it asks, which sets its frame and its measures.
    enum Place {
        /// Under a running row of the menu: on the danger background inside the danger border at
        /// radius 6, 12 across and 10 down, its words 2 apart and its buttons 10 under them.
        case menu
        /// Across a result above its footer: on the danger background under a danger rule, 24
        /// across and 12 down, its words 4 apart and its buttons 12 under them.
        case window
    }

    let question: WindowQuestionView
    let place: Place
    let palette: EnginePalette
    let send: (Action) -> Void

    var body: some View {
        switch place {
        case .menu:
            content(words: 2, buttons: 10)
                .padding(.horizontal, 12 + LineBox.border)
                .padding(.vertical, 10 + LineBox.border)
                .frame(maxWidth: .infinity, alignment: .leading)
                .background(RoundedRectangle(cornerRadius: EngineMetrics.radiusMedium).fill(palette.dangerBg))
                .overlay(
                    RoundedRectangle(cornerRadius: EngineMetrics.radiusMedium)
                        .strokeBorder(palette.dangerBorder, lineWidth: LineBox.border)
                )
                .accessibilityElement(children: .contain)
        case .window:
            content(words: 4, buttons: 12)
                .padding(.horizontal, EngineMetrics.bodyAcross)
                .padding(.vertical, 12)
                .frame(maxWidth: .infinity, alignment: .leading)
                .background(palette.dangerBg)
                .ruled(.top, palette.dangerBorder)
                .accessibilityElement(children: .contain)
        }
    }

    func content(words: CGFloat, buttons: CGFloat) -> some View {
        VStack(alignment: .leading, spacing: buttons) {
            VStack(alignment: .leading, spacing: words) {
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
    }
}
