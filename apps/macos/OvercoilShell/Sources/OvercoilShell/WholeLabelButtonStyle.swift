// The plain button style whose whole label frame takes the click, which every plain button with
// a label of its own takes (`RowButtonTests`).

import SwiftUI

/// A plain button whose whole label frame takes the click. The platform's plain style answers
/// only where the label draws ink, so a row's empty space, its spacer and the gaps between its
/// texts would ignore a click; this style draws exactly as the plain one and gives the label a
/// rectangular hit shape. A row that should answer across its width fills it, with a spacer or
/// a frame of its own.
struct WholeLabelButtonStyle: PrimitiveButtonStyle {
    func makeBody(configuration: Configuration) -> some View {
        Button(role: configuration.role, action: configuration.trigger) {
            configuration.label.contentShape(Rectangle())
        }
        .buttonStyle(.plain)
    }
}

extension PrimitiveButtonStyle where Self == WholeLabelButtonStyle {
    /// The plain look, with the whole label frame taking the click.
    static var wholeLabel: WholeLabelButtonStyle { WholeLabelButtonStyle() }
}
