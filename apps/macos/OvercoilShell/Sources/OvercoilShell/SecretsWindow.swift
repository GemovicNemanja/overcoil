// The Secrets window (spec/design/core-screens.md, the Secrets window; the canvas's "Secrets
// Window", "Secrets Replace" and "Secrets Delete"): the core's `SecretsWindowView`. Under the
// summary its notice; then the add row, always at the top of the list, with a name field, whose
// text the core checks, and a secure field; then each saved secret by its name, with the commands
// that use it and when it was saved, never its value, with Replace and Delete as icon buttons. Replace opens a secure field for that name;
// the value of either field goes to the core only through `sendSecretValue` once Touch ID
// answered, and Delete asks once before it takes Touch ID. Every button sends the action the core
// put on it, and Escape presses Done.

import OvercoilCore
import SwiftUI

public struct SecretsWindowScreen: View {
    let window: SecretsWindowView
    @ObservedObject var store: ShellStore
    @Environment(\.colorScheme) private var scheme
    @StateObject private var field = SecretFieldValue()
    /// The add row's value, apart from Replace's, so neither row's value reaches the other.
    @StateObject private var addField = SecretFieldValue()

    public init(window: SecretsWindowView, store: ShellStore) {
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
                        EngineQuietNote(text: note, glyph: .key, palette: palette)
                            .engineTransition(.reveal)
                    }
                    EngineBox(palette: palette) {
                        VStack(spacing: 0) {
                            SecretAddRow(view: window.addRow, value: addField, palette: palette, send: send) {
                                // The value this row holds is the one its Save asks for.
                                store.secretField = addField
                                send(window.addRow.save.action)
                            }
                            ForEach(window.rows, id: \.name) { secret in
                                row(secret)
                            }
                        }
                        .engineAnimates(.list, value: window.rows.map(\.name))
                        .engineAnimates(.reveal, value: window.replacing?.name)
                        .padding(LineBox.border)
                    }
                    if let empty = window.empty {
                        Text(empty).engineType(13, color: palette.muted)
                    }
                    if let deleting = window.deleting {
                        EngineWindowQuestion(question: deleting, palette: palette, send: send)
                            .engineTransition(.reveal)
                    }
                }
                .engineAnimates(.reveal, value: window.deleting != nil)
                .frame(maxWidth: .infinity, alignment: .leading)
                .engineAnimates(.reveal, value: window.note)
                .padding(.horizontal, EngineMetrics.bodyAcross)
                .padding(.vertical, EngineMetrics.bodyDown)
            }
            EngineFooter(note: footerNote.text, noteColor: footerNote.color, palette: palette) {
                EngineWindowButton(button: window.done, kind: .primary, palette: palette, send: send)
                    .keyboardShortcut(.cancelAction)
            }
        }
        .engineCanvas(width: EngineMetrics.windowWidth)
        .background(palette.pane)
        .onChange(of: window.replacing == nil) { _, closed in
            if closed { field.text = "" }
        }
        .onDisappear {
            field.text = ""
            addField.text = ""
            if store.secretField === field || store.secretField === addField {
                store.secretField = nil
            }
        }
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

    func send(_ action: Action) {
        store.send(action)
    }

    /// A secret's row, at least 57 high, 20 across and 12 down over its rule: its name in the
    /// monospaced face at 12 medium over its line at 12 in the muted ink, Replace and Delete at
    /// its end as icon buttons, 6 apart; Replace's field, when it is open for this name, in a row of its own under it.
    @ViewBuilder func row(_ row: SecretRowView) -> some View {
        HStack(spacing: 16) {
            VStack(alignment: .leading, spacing: 2) {
                Text(row.name)
                    .engineType(12, .medium, mono: true, color: palette.ink)
                    .fixedSize(horizontal: false, vertical: true)
                EngineLine.text(row.line, size: 12, color: palette.muted, palette: palette)
                    .engineType(12, color: palette.muted)
                    .fixedSize(horizontal: false, vertical: true)
                    .accessibilityLabel(StatusLine.plain(row.line))
            }
            .frame(maxWidth: .infinity, alignment: .leading)
            HStack(spacing: 6) {
                EngineIconButton(view: row.replace, palette: palette, send: send)
                EngineIconButton(view: row.delete, palette: palette, send: send)
            }
            .fixedSize()
        }
        .padding(.horizontal, 20)
        .padding(.vertical, 12)
        .frame(minHeight: 57 - LineBox.border)
        .ruled(.bottom, palette.edge)
        .accessibilityElement(children: .contain)
        .engineTransition(.list)
        if let replacing = window.replacing, replacing.name == row.name {
            SecretReplaceField(view: replacing, value: field, palette: palette) {
                // The value this field holds is the one its Save asks for.
                store.secretField = field
                send(replacing.save.action)
            } cancel: {
                field.text = ""
                send(replacing.cancel.action)
            }
            .engineTransition(.reveal)
        }
    }
}

/// The add row at the top of the list, on the inset fill over its rule, 20 across and 12 down: on
/// one line, 8 apart, the name field 150 wide and 32 high, its text and placeholder in the
/// monospaced face at 12, which sends what is typed to the core; the secure field filling the rest,
/// which tells the core only whether it holds anything; and Save on the action fill with the Touch
/// ID mark, off until the core says both fields hold something and the name can be one. Under the
/// line, 8 below, the core's hint at 12, in the muted ink, the warning ink when Save replaces a
/// saved value, or the danger ink when the name can't be one.
struct SecretAddRow: View {
    let view: SecretAddView
    @ObservedObject var value: SecretFieldValue
    let palette: EnginePalette
    let send: (Action) -> Void
    let save: () -> Void

    var body: some View {
        VStack(alignment: .leading, spacing: 8) {
            HStack(spacing: 8) {
                TextField(view.nameLabel, text: Binding(
                    get: { view.name },
                    set: { send(.window(act: .secretsEditName(text: $0))) }
                ), prompt: Text(view.namePlaceholder).foregroundColor(palette.muted))
                .textFieldStyle(.plain)
                .font(EngineFont.mono(12))
                .foregroundStyle(palette.ink)
                .autocorrectionDisabled()
                .lineLimit(1)
                .padding(.horizontal, 12 + LineBox.border)
                .frame(width: 150, height: EngineMetrics.cardButtonHeight)
                .background(SecretFieldChrome(palette: palette))
                .disabled(view.nameOff)
                .accessibilityLabel(view.nameLabel)
                SecureField(view.fieldLabel, text: $value.text, prompt: Text(view.fieldLabel).foregroundColor(palette.muted))
                    .textFieldStyle(.plain)
                    .font(EngineFont.font(13))
                    .foregroundStyle(palette.ink)
                    .padding(.horizontal, 12 + LineBox.border)
                    .frame(maxWidth: .infinity)
                    .frame(height: EngineMetrics.cardButtonHeight)
                    .background(SecretFieldChrome(palette: palette))
                    .accessibilityLabel(view.fieldLabel)
                    .onChange(of: value.text.isEmpty) { _, empty in
                        send(.window(act: .secretsEditValue(filled: !empty)))
                    }
                Button(view.save.label, action: save)
                    .buttonStyle(EngineSmallPillStyle(palette: palette, touchID: view.save.touchId, fill: .action))
                    .disabled(view.save.off)
                    .accessibilityHint(view.save.touchIdLabel ?? "")
            }
            Text(view.hint)
                .engineType(12, color: hintColor)
                .fixedSize(horizontal: false, vertical: true)
        }
        .padding(.horizontal, 20)
        .padding(.vertical, 12)
        .frame(maxWidth: .infinity, alignment: .leading)
        .background(palette.inset)
        .ruled(.bottom, palette.edge)
        .accessibilityElement(children: .contain)
    }

    var hintColor: Color {
        switch view.hintTone {
        case .failure: return palette.danger
        case .caution: return palette.warn
        case .success, .neutral: return palette.muted
        }
    }
}

/// A secure or name field's ground: radius 6 inside the control edge, on the canvas fill in dark
/// and the surface in light.
struct SecretFieldChrome: View {
    let palette: EnginePalette

    var body: some View {
        RoundedRectangle(cornerRadius: EngineMetrics.radiusMedium)
            .fill(palette.dark ? palette.canvas : palette.surface)
            .overlay(
                RoundedRectangle(cornerRadius: EngineMetrics.radiusMedium)
                    .strokeBorder(palette.controlEdge, lineWidth: 1)
            )
    }
}

/// Replace's row under the secret's: on the inset fill, 20 across and 12 down, the secure field,
/// 32 high on the surface inside the control edge, then Cancel and Save, Save on the action fill
/// with the Touch ID mark.
struct SecretReplaceField: View {
    let view: SecretFieldView
    @ObservedObject var value: SecretFieldValue
    let palette: EnginePalette
    let save: () -> Void
    let cancel: () -> Void

    var body: some View {
        HStack(spacing: 8) {
            SecureField(view.fieldLabel, text: $value.text, prompt: Text(view.fieldLabel).foregroundColor(palette.muted))
                .textFieldStyle(.plain)
                .font(EngineFont.font(13))
                .foregroundStyle(palette.ink)
                .padding(.horizontal, 12 + LineBox.border)
                .frame(height: EngineMetrics.cardButtonHeight)
                // The dark page sets the field on the canvas fill, the light one on the surface.
                .background(
                    RoundedRectangle(cornerRadius: EngineMetrics.radiusMedium)
                        .fill(palette.dark ? palette.canvas : palette.surface)
                )
                .overlay(
                    RoundedRectangle(cornerRadius: EngineMetrics.radiusMedium)
                        .strokeBorder(palette.controlEdge, lineWidth: 1)
                )
                .accessibilityLabel(view.fieldLabel)
            Button(view.cancel.label, action: cancel)
                .buttonStyle(EngineSmallPillStyle(palette: palette))
                .disabled(view.cancel.off)
            Button(view.save.label, action: save)
                .buttonStyle(EngineSmallPillStyle(palette: palette, touchID: view.save.touchId, fill: .action))
                .disabled(view.save.off)
                .accessibilityHint(view.save.touchIdLabel ?? "")
        }
        .padding(.horizontal, 20)
        .padding(.vertical, 12)
        .background(palette.inset)
    }
}

/// A question a window asks once before it decides, in a danger panel: on the danger fill inside
/// the danger border at radius 8, 16 in, its title at 13 medium in the ink over its message at
/// 12 in the body ink, then Cancel and the decision, small, at its end, the decision on the
/// danger fill with the Touch ID mark when it asks.
struct EngineWindowQuestion: View {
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
        .padding(16 + LineBox.border)
        .frame(maxWidth: .infinity, alignment: .leading)
        .background(RoundedRectangle(cornerRadius: EngineMetrics.radiusLarge).fill(palette.dangerBg))
        .overlay(
            RoundedRectangle(cornerRadius: EngineMetrics.radiusLarge)
                .strokeBorder(palette.dangerBorder, lineWidth: 1)
        )
    }
}
