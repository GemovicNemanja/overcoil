// The whole-label button style: it draws exactly as the platform's plain style, and every plain
// button whose label is more than a title takes it, so a row's empty space answers a click. A
// click itself does not reach a window that is never ordered front, so where the button answers
// is the owner's walk on a launched app; what a test can hold is the look and the rule.

import AppKit
@testable import OvercoilShell
import SwiftUI
import XCTest

@MainActor
final class RowButtonTests: ShellTestCase {
    private func row<S: PrimitiveButtonStyle>(_ style: S) -> some View {
        Button {} label: {
            HStack {
                Text("Row").font(Theme.Tier.body)
                Spacer()
                Text("3").font(Theme.Tier.small)
            }
        }
        .buttonStyle(style)
        .frame(width: 300, height: 30)
    }

    private func pixels<V: View>(_ view: V) throws -> Data {
        let renderer = ImageRenderer(content: view)
        renderer.scale = 2
        let image = try XCTUnwrap(renderer.cgImage)
        return try XCTUnwrap(image.dataProvider?.data as Data?)
    }

    func testTheWholeLabelStyleDrawsAsThePlainOne() throws {
        let plain = try pixels(row(.plain))
        XCTAssertFalse(plain.allSatisfy { $0 == 0 }, "the row draws something")
        XCTAssertEqual(try pixels(row(.wholeLabel)), plain)
    }

    /// A plain button with a label of its own (`Button {`, `Button(action:`) answers only where
    /// that label draws; one with a title (`Button("Cancel")`) is its text, and clicking between
    /// its letters is the platform's own behavior.
    /// A menu drawn as plain text, which takes no other style than the platform's own, gives its
    /// label a whole hit shape instead.
    func testEveryPlainButtonWithALabelOfItsOwnTakesTheWholeLabelStyle() throws {
        for (name, text) in try sources() where name != "WholeLabelButtonStyle.swift" {
            var button: String?
            var shaped = false
            for line in text.components(separatedBy: .newlines) {
                if line.contains("Button {") || line.contains("Button(") || line.contains("Menu {") {
                    button = line.trimmingCharacters(in: .whitespaces)
                    shaped = false
                }
                if line.contains(".contentShape(") {
                    shaped = true
                }
                guard line.contains(".buttonStyle(.plain)") else { continue }
                let opener = try XCTUnwrap(button, "\(name): a plain style with no button before it")
                if opener.contains("Menu {") {
                    XCTAssertTrue(shaped, "\(name): a menu drawn plain gives its label a whole hit shape")
                    continue
                }
                let titled = opener.contains("Button(")
                    && !opener.contains("Button(action:")
                    && !opener.contains("Button(role:")
                XCTAssertTrue(titled, "\(name): `\(opener)` draws a label of its own, so it takes .wholeLabel")
            }
        }
    }
}
