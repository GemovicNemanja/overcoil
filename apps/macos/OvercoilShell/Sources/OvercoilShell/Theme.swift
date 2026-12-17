// The visual system of spec/design/visual-system.md as SwiftUI values: the color roles, the type
// scale, spacing and radii. Every view takes its colors, fonts and measures from here. Nothing
// here is a string a person reads.

import AppKit
import OvercoilCore
import SwiftUI

extension Color {
    init(rgb: UInt32) {
        self.init(
            red: Double((rgb >> 16) & 0xFF) / 255,
            green: Double((rgb >> 8) & 0xFF) / 255,
            blue: Double(rgb & 0xFF) / 255
        )
    }

    init(rgb: UInt32, opacity: Double) {
        self.init(
            red: Double((rgb >> 16) & 0xFF) / 255,
            green: Double((rgb >> 8) & 0xFF) / 255,
            blue: Double(rgb & 0xFF) / 255,
            opacity: opacity
        )
    }
}

public enum Theme {
    // MARK: Ink

    /// Titles, body text, values.
    public static let ink = Color(rgb: 0x1D1D22)
    /// Navigation labels, toolbar glyphs.
    public static let control = Color(rgb: 0x2C2C32)
    /// Field labels, quiet buttons, keycap glyphs, can't-run row titles.
    public static let strong = Color(rgb: 0x3A3A40)
    /// Explanatory lines, label columns, facts, hints.
    public static let secondary = Color(rgb: 0x5B5B63)
    /// Never text: outlined dots, offline glyphs, rules that carry no meaning.
    public static let faint = Color(rgb: 0x8A8A92)

    /// The ink of text that is dimmed: the secondary color, which keeps 4.5 to 1 on white where
    /// fading the ink would not.
    public static func ink(dimmed: Bool) -> Color {
        dimmed ? secondary : ink
    }

    // MARK: Accent

    public static let accent = Color(rgb: 0x2F62C4)
    public static let selectedRow = Color(rgb: 0xE5ECFA)
    /// A primary button that is off: the sidebar's fill with the secondary ink, which reads at
    /// 6 to 1.
    public static let disabledPrimaryFill = sidebar
    public static let disabledPrimaryLabel = secondary

    // MARK: Surfaces and hairlines

    public static let pane = Color.white
    public static let sidebar = Color(rgb: 0xF4F4F6)
    /// Every hairline: the sidebar's edge, a toolbar's, a pane's, a section's top and a row's
    /// bottom.
    public static let rule = Color(rgb: 0xE6E6EA)
    /// The inspector and the decision rail, a sheet's footer and the Touch ID area, the step
    /// rail, the waiting box and the code block.
    public static let quietFill = Color(rgb: 0xFAFAFB)
    /// A secondary button's border, a field's, the waiting box's and the context note's rule.
    public static let controlBorder = Color(rgb: 0xD6D6DC)

    // MARK: The paper tint, for the file's and the routine's own words

    public static let paper = Color(rgb: 0xF8F6F1)
    /// The quote's left edge.
    public static let paperRule = Color(rgb: 0xD8CBA8)
    /// Around a paper panel and an outcome card.
    public static let paperBorder = Color(rgb: 0xECE6D8)
    public static let paperLabel = Color(rgb: 0x6B5E45)
    public static let paperInk = Color(rgb: 0x2C2A25)

    // MARK: Tones

    /// The text of a done, on or approved state, and the runtime's dot while it runs.
    public static let success = Color(rgb: 0x1A6E30)
    /// The text of a proposed or new state.
    public static let proposed = Color(rgb: 0x1E56B0)
    /// The text of a state that needs the person: needs review, changed, blocked.
    public static let attention = Color(rgb: 0x805800)
    /// The text of an invalid or failed state, and of a destructive button.
    public static let failure = Color(rgb: 0xA32A18)
    /// The text of a conflict.
    public static let conflict = Color(rgb: 0x8C4A07)

    // MARK: Code and output

    public static let outputText = Color(rgb: 0xE6E6EA)
    public static let outputError = Color(rgb: 0xF2B8A8)

    // MARK: Sheets and toasts

    // MARK: Type

    /// The type scale. Inter is Overcoil's own voice; the system's monospaced font quotes data
    /// as it exists (`EngineFont`).
    public enum Tier {
        /// The selected command's or schedule's title, a review's question, a pane's heading.
        /// Drawn with `headingStyle()`, which adds the tracking and the tight leading.
        public static let screenHeading = EngineFont.font(22, .semibold)
        /// The heading's tracking: -0.025 em at 22.
        public static let screenHeadingTracking: CGFloat = -0.55
        /// The title of a row in a list of items: Needs you, runs, schedules, a sheet's choices.
        public static let rowTitle = EngineFont.font(14, .medium)
        public static let rowTitleSelected = EngineFont.font(14, .semibold)
        /// A waiting box's and a banner's title.
        public static let boxTitle = EngineFont.font(18, .medium)
        /// A notice's title inside a sheet: the recovery's "No new runs can start".
        public static let notice = EngineFont.font(16, .medium)
        /// Values, sentences, buttons and standalone links.
        public static let body = EngineFont.font(13)
        /// Label columns of grouped rows.
        public static let secondary = EngineFont.font(12.5)
        /// Status lines, notes, supporting text, a row's action; field labels take it in medium.
        public static let small = EngineFont.font(12)
        /// Keys, attributions, a navigation folder's count and the compact outcome labels.
        public static let label = EngineFont.font(11)
        /// Section labels, uppercased, in the secondary ink.
        public static let sectionLabel = EngineFont.font(11, .semibold)
        /// 0.025 em at 11.
        public static let sectionLabelTracking: CGFloat = 0.275
        /// Field values, identifiers, paths, code.
        public static let mono = EngineFont.mono(12)
    }

    /// Line heights as multiples of the font size, the way the design sets them: tight for a
    /// heading, relaxed for supporting text and notes, and the platform's own (normal) elsewhere.
    public enum Leading {
        /// The line height of all the design's text that names no other: one and a half times
        /// its size.
        public static let normal: CGFloat = 1.5
        public static let tight: CGFloat = 1.25
        /// Between tight and normal: a setup host card's name.
        public static let snug: CGFloat = 1.375
        public static let relaxed: CGFloat = 1.625

        struct Face: Hashable {
            let size: CGFloat
            let weight: Font.Weight
        }

        /// The heights SwiftUI gives one line of Inter, by size and weight, measured once each.
        @MainActor private static var measured: [Face: CGFloat] = [:]

        /// Inter's own line height at a size, as SwiftUI lays a line of it out: what a design's
        /// line height adds to. The text system rounds the ascender and the descender to whole
        /// points, so the line stands taller than the two add up to.
        @MainActor public static func natural(_ size: CGFloat, weight: Font.Weight = .regular) -> CGFloat {
            let face = Face(size: size, weight: weight)
            if let height = measured[face] { return height }
            let line = NSHostingView(rootView: Text(verbatim: "Hg").font(EngineFont.font(size, weight)).fixedSize())
            let height = line.fittingSize.height
            measured[face] = height
            return height
        }

        /// The space a line height adds over the font's own, which `leading(_:size:)` puts
        /// between lines and splits above and below the text.
        @MainActor public static func extra(_ multiple: CGFloat, size: CGFloat) -> CGFloat {
            max(0, size * multiple - natural(size))
        }
    }

    // MARK: Spacing and radii

    /// The 2 point grid and the paddings the design names.
    public enum Space {
        public static let xxs: CGFloat = 2
        public static let xs: CGFloat = 4
        public static let s: CGFloat = 6
        public static let m: CGFloat = 8
        public static let l: CGFloat = 12
        public static let xl: CGFloat = 16
        /// Between the blocks of a pane or a sheet, and above a section's label under its rule.
        public static let section: CGFloat = 20
        /// Between the shortcut bar's hints.
        public static let xxxl: CGFloat = 24
        /// A sheet's footer and the Touch ID area, on every side.
        public static let footer: CGFloat = xxxl
        public static let pane: CGFloat = 28
        public static let sheet: CGFloat = 28
        public static let settings: CGFloat = 28
        /// An item row's padding down; it has none across.
        public static let itemDown: CGFloat = 16
    }

    public enum Radius {
        /// Buttons, navigation rows, inputs and the segmented track.
        public static let small: CGFloat = 6
        /// Selected rows.
        public static let row: CGFloat = 6
        /// Primary buttons.
        public static let large: CGFloat = 6
        /// Boxes, code and output.
        public static let group: CGFloat = 6
        public static let window: CGFloat = 12
        /// Sheets, the settings panel among them: square, as the design draws them.
        public static let sheet: CGFloat = 0
    }

    /// The least height the design gives a sheet whose middle is short; the middle grows to fill
    /// it, and the footer stays at the bottom.
    public enum SheetHeight {
        /// The archive sheet.
        public static let archive: CGFloat = 620
    }

    // MARK: The window

    public enum Window {
    }
}

extension View {
    /// Text drawn at a line height of `multiple` times its `size`: the space over the font's own
    /// goes between its lines and, split in half, above and below it, as the design's line boxes
    /// place it.
    public func lineHeight(_ multiple: CGFloat, size: CGFloat) -> some View {
        let extra = Theme.Leading.extra(multiple, size: size)
        // Split on the half-point grid a 2x screen draws on, so the line keeps its height
        // rather than each half rounding up.
        let above = (extra).rounded(.down) / 2
        return lineSpacing(extra)
            .padding(.top, above)
            .padding(.bottom, extra - above)
    }

    /// A rule along the top or bottom edge, 1 point in the rule color, added outside the content
    /// as a border adds to a box whose content sets its height.
    public func rule(_ edge: VerticalEdge, shown: Bool = true) -> some View {
        padding(edge == .top ? .top : .bottom, shown ? 1 : 0)
            .overlay(alignment: edge == .top ? .top : .bottom) {
                if shown {
                    Rectangle().fill(Theme.rule).frame(height: 1)
                }
            }
    }

    /// Text at the design's normal line height: one and a half times its `size`.
    public func line(_ size: CGFloat) -> some View {
        lineHeight(Theme.Leading.normal, size: size)
    }

    /// A 22 point heading, a screen's, a pane's or a sheet's: semibold, tracked and tight.
    public func headingStyle() -> some View {
        font(Theme.Tier.screenHeading)
            .tracking(Theme.Tier.screenHeadingTracking)
            .lineHeight(Theme.Leading.tight, size: 22)
    }

    /// Supporting text under a heading, a note or a section's sentence: 12 in the secondary
    /// ink, relaxed.
    public func supportingStyle() -> some View {
        font(Theme.Tier.small)
            .foregroundStyle(Theme.secondary)
            .lineHeight(Theme.Leading.relaxed, size: 12)
    }
}
