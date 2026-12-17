// The engine app's look (spec/design/visual-system.md, the windows and the menu; the canvas pages
// "Engine app (Graphite)" and "Engine app (Graphite dark)"): one palette per appearance, the
// `graphite-light/*` tokens in light and the `graphite/*` tokens in dark, the Inter type, and the
// measures every window, the menu and their parts share.
// The menu, the decision window, the result, the Secrets, Commands and Connections windows and
// setup all take their colors and measures from here. Nothing here is a word a person reads.

import AppKit
import OvercoilCore
import SwiftUI

/// The canvas's color tokens for one appearance: the Graphite pages' `graphite-light/*` tokens in
/// light and their `graphite/*` tokens in dark, each stored under the token's own name. The roles
/// the surfaces draw with (`pane`, `quiet`, `accent`, ...) are each one of those tokens, named in
/// `spec/design/visual-system.md`, color roles. The paper tint has no Graphite token, and keeps
/// its `oc/*` value in both appearances.
struct EnginePalette: Equatable {
    // The Graphite tokens.
    /// The window's ground, under its panels.
    let canvas: Color
    /// A panel's, the title bar's, the footer's and the menu's fill; a secondary button's.
    let surface: Color
    /// A selected row, a tile, the window controls and an off switch's track.
    let raised: Color
    /// Code and output lines, a notice and a segmented switch's track.
    let inset: Color
    /// Every hairline: a panel's border, the bar's and the footer's rules, a divider.
    let edge: Color
    /// A control's border: a secondary or small button's and a field's.
    let controlEdge: Color
    /// Titles and strong words.
    let ink: Color
    /// Values and sentences.
    let body: Color
    /// Labels, captions, meta lines and glyphs that carry no state.
    let muted: Color
    /// The primary button's fill and an on switch's track, and the text on it.
    let action: Color
    let actionText: Color
    /// The success, warning and danger tones, each with its badge's fill.
    let ok: Color
    let okBg: Color
    let warn: Color
    let warnBg: Color
    let danger: Color
    let dangerBg: Color
    /// A danger panel's border, a destructive button's fill and the text on it.
    let dangerBorder: Color
    let dangerFill: Color
    let onDanger: Color
    // The paper tint, which the Graphite pages don't draw (visual-system.md, link buttons).
    let paper: Color
    let paperRule: Color
    let paperLabel: Color
    let paperBorder: Color
    let paperInk: Color
    /// The window's shadow color, `0 24 48`.
    let windowShadow: Color
    /// The menu's shadow color, `0 18 40`.
    let menuShadow: Color
    /// Whether this is the dark palette, for the few places the canvas draws apart in dark.
    let dark: Bool

    static let light = EnginePalette(
        canvas: Color(rgb: 0xF1F5F9),
        surface: Color(rgb: 0xFFFFFF),
        raised: Color(rgb: 0xE2E8F0),
        inset: Color(rgb: 0xF8FAFC),
        edge: Color(rgb: 0xCBD5E1),
        controlEdge: Color(rgb: 0x94A3B8),
        ink: Color(rgb: 0x0F172A),
        body: Color(rgb: 0x334155),
        muted: Color(rgb: 0x475569),
        action: Color(rgb: 0x1E293B),
        actionText: Color(rgb: 0xFFFFFF),
        ok: Color(rgb: 0x047857),
        okBg: Color(rgb: 0xECFDF5),
        warn: Color(rgb: 0x92400E),
        warnBg: Color(rgb: 0xFFFBEB),
        danger: Color(rgb: 0xB91C1C),
        dangerBg: Color(rgb: 0xFEF2F2),
        dangerBorder: Color(rgb: 0xFECACA),
        dangerFill: Color(rgb: 0xB91C1C),
        // The light pages set the text on a destructive fill in `graphite/on-danger`.
        onDanger: Color(rgb: 0xFFFFFF),
        paper: Color(rgb: 0xF8F6F1),
        paperRule: Color(rgb: 0xD8CBA8),
        paperLabel: Color(rgb: 0x6B5E45),
        paperBorder: Color(rgb: 0xECE6D8),
        paperInk: Color(rgb: 0x2C2A25),
        windowShadow: Color(rgb: 0x0F172A, opacity: 0.12),
        menuShadow: Color(rgb: 0x0F172A, opacity: 0.14),
        dark: false
    )

    static let dark = EnginePalette(
        canvas: Color(rgb: 0x12151b),
        surface: Color(rgb: 0x1A1E26),
        raised: Color(rgb: 0x262B36),
        inset: Color(rgb: 0x151820),
        edge: Color(rgb: 0x313745),
        controlEdge: Color(rgb: 0x6B7389),
        ink: Color(rgb: 0xEEF1F8),
        body: Color(rgb: 0xD2D7E4),
        muted: Color(rgb: 0x99A1B7),
        action: Color(rgb: 0xDFE3F0),
        actionText: Color(rgb: 0x161A22),
        ok: Color(rgb: 0x34D399),
        okBg: Color(rgb: 0x10B981, opacity: Double(0x29) / 255),
        warn: Color(rgb: 0xF59E42),
        warnBg: Color(rgb: 0xF59E42, opacity: Double(0x29) / 255),
        danger: Color(rgb: 0xFB7185),
        dangerBg: Color(rgb: 0xF43F5E, opacity: Double(0x24) / 255),
        dangerBorder: Color(rgb: 0xF43F5E, opacity: Double(0x52) / 255),
        dangerFill: Color(rgb: 0xBE123C),
        onDanger: Color(rgb: 0xFFFFFF),
        paper: Color(rgb: 0xF8F6F1),
        paperRule: Color(rgb: 0xD8CBA8),
        paperLabel: Color(rgb: 0x6B5E45),
        paperBorder: Color(rgb: 0xECE6D8),
        paperInk: Color(rgb: 0x2C2A25),
        windowShadow: Color(rgb: 0x000000, opacity: 0.45),
        menuShadow: Color(rgb: 0x000000, opacity: 0.5),
        dark: true
    )

    static func of(_ scheme: ColorScheme) -> EnginePalette {
        scheme == .dark ? .dark : .light
    }

    // The roles the surfaces draw with, each the Graphite token visual-system.md maps it to.

    /// A window's ground.
    var pane: Color { canvas }
    /// The title bar, the footer and a filled box: a panel's fill.
    var quiet: Color { surface }
    /// A quiet pill's or a track's fill.
    var sidebar: Color { raised }
    /// Every hairline.
    var rule: Color { edge }
    /// A control's border, a ring and an off track.
    var border: Color { controlEdge }
    /// Explanatory lines, label columns and hints.
    var secondary: Color { muted }
    /// A rule inside the code box, which Graphite draws on the inset fill.
    var control: Color { edge }
    /// The primary decision's fill, a link and an on switch: Graphite has no accent hue.
    var accent: Color { action }
    var onAccent: Color { actionText }
    /// A selected row and a tile's fill.
    var selected: Color { raised }
    var attention: Color { warn }
    var attentionSoft: Color { warnBg }
    var success: Color { ok }
    var successSoft: Color { okBg }
    var failure: Color { danger }
    var failureSoft: Color { dangerBg }
    /// A diff's added and removed lines, on the tones' badge fills.
    var added: Color { okBg }
    var removed: Color { dangerBg }
    /// The code and output box, its lines and a standard error line.
    var output: Color { inset }
    var outputText: Color { body }
    var outputError: Color { danger }
}

/// The canvas's type: Inter (`graphite/font`) for every word Overcoil sets, in the three faces the
/// Graphite pages use and the bold face the wordmark's first part takes, and the system's
/// monospaced face (`oc/mono`) for quoted data. The app bundle carries the faces in `Contents/Resources/Fonts` and registers them at launch through
/// `ATSApplicationFontsPath`; the offscreen tests, which run with no app bundle, register the
/// repository's copies with `register(directory:)`.
enum EngineFont {
    /// The family the canvas names.
    static let family = "Inter"
    /// The faces the bundle carries, by PostScript name.
    static let faces = ["Inter-Regular", "Inter-Medium", "Inter-SemiBold", "Inter-Bold"]

    /// The face for a weight: the canvas uses 400, 500 and 600, and 700 for the wordmark alone, so
    /// a lighter weight takes the regular face and a heavier one the bold.
    static func face(_ weight: Font.Weight) -> String {
        switch weight {
        case .medium: return "Inter-Medium"
        case .semibold: return "Inter-SemiBold"
        case .bold, .heavy, .black: return "Inter-Bold"
        default: return "Inter-Regular"
        }
    }

    /// Inter at `size` and `weight`, at that size whatever the text size setting says.
    static func font(_ size: CGFloat, _ weight: Font.Weight = .regular) -> Font {
        .custom(face(weight), fixedSize: size)
    }

    /// The system's monospaced face, for quoted data.
    static func mono(_ size: CGFloat, _ weight: Font.Weight = .regular) -> Font {
        .system(size: size, weight: weight, design: .monospaced)
    }

    /// The AppKit face of `font(_:_:)`, for measuring and for the menu bar's image. Without the
    /// registered face, AppKit's own font stands in, so a measure is never missing.
    static func nsFont(_ size: CGFloat, _ weight: Font.Weight = .regular) -> NSFont {
        NSFont(name: face(weight), size: size) ?? NSFont.systemFont(ofSize: size, weight: nsWeight(weight))
    }

    /// The AppKit face of `mono(_:_:)`.
    static func nsMono(_ size: CGFloat, _ weight: Font.Weight = .regular) -> NSFont {
        NSFont.monospacedSystemFont(ofSize: size, weight: nsWeight(weight))
    }

    static func nsWeight(_ weight: Font.Weight) -> NSFont.Weight {
        switch weight {
        case .ultraLight: return .ultraLight
        case .thin: return .thin
        case .light: return .light
        case .medium: return .medium
        case .semibold: return .semibold
        case .bold: return .bold
        case .heavy: return .heavy
        case .black: return .black
        default: return .regular
        }
    }

    /// Registers every face in `directory` for this process, for the offscreen tests; a face
    /// already registered stays as it is. Returns whether every face named in `faces` is then
    /// available.
    @discardableResult
    static func register(directory: URL) -> Bool {
        for face in faces where NSFont(name: face, size: 12) == nil {
            let url = directory.appendingPathComponent("\(face).otf") as CFURL
            CTFontManagerRegisterFontsForURL(url, .process, nil)
        }
        return faces.allSatisfy { NSFont(name: $0, size: 12) != nil }
    }
}

/// The engine app's measures, from the canvas.
enum EngineMetrics {
    /// The decision window, a run's result, the Secrets and the Connections windows.
    static let windowWidth: CGFloat = 560
    /// Every window's tallest: a longer body scrolls once, between the title bar and the footer
    /// (`spec/design/visual-system.md`, long content). `engineCanvas(width:)` stops every window
    /// here.
    static let windowMaxHeight: CGFloat = 800
    /// The menu's tallest, lower than a window's: its sections scroll as one between its head and
    /// its foot rows past it (`spec/design/visual-system.md`, the menu).
    static let menuMaxHeight: CGFloat = 720
    /// What a window and the menu keep clear of the screen's visible frame, above and below, on a
    /// screen too low for their bound.
    static let screenMargin: CGFloat = 20
    /// The canvas's three radii (`graphite/radius-sm`, `-md`, `-lg`): a badge's and a small mark's,
    /// a button's, a field's, a row's and a tile's, and a panel's.
    static let radiusSmall: CGFloat = 4
    static let radiusMedium: CGFloat = 6
    static let radiusLarge: CGFloat = 8
    /// A window's corner, as the canvas draws its frame.
    static let windowRadius: CGFloat = 10
    /// The title bar's height.
    static let barHeight: CGFloat = 40
    /// The window controls' and the pager's slots at either end of the title bar.
    static let barSlot: CGFloat = 80
    /// A window body's padding and the space between its blocks.
    static let bodyAcross: CGFloat = 24
    static let bodyDown: CGFloat = 24
    static let blockGap: CGFloat = 20
    /// A footer's padding and its sentence's widest, and the widest of a refusal's sentence in
    /// the failure ink.
    static let footerDown: CGFloat = 16
    static let footerNoteWidth: CGFloat = 240
    static let footerFailureWidth: CGFloat = 240
    /// A button's height, its padding across and the space between its glyph and its label.
    static let buttonHeight: CGFloat = 36
    static let buttonAcross: CGFloat = 12
    static let buttonGlyphGap: CGFloat = 8
    /// A primary button's glyph: the Touch ID mark.
    static let buttonGlyph: CGFloat = 15
    /// A secondary button's glyph, Wonder's drawn at 18: Add folder, Pause all and Run again.
    static let secondaryGlyph: CGFloat = 18
    /// A Wonder glyph beside a button's label at its own 16: a ghost button's, Fix with's and
    /// Get started's.
    static let labelGlyph: CGFloat = 16
    /// A small button's heights, a row's 28 and a card's 32, and its padding across.
    static let smallButtonHeight: CGFloat = 28
    static let cardButtonHeight: CGFloat = 32
    static let smallButtonAcross: CGFloat = 10
    /// A panel's corner.
    static let boxRadius: CGFloat = radiusLarge
    /// A panel's padding: a list's 20 across and 16 down, its heading's 20 by 12, and its rows 12
    /// apart.
    static let factAcross: CGFloat = 20
    static let factDown: CGFloat = 16
    static let factGap: CGFloat = 12
    static let panelHeadingDown: CGFloat = 12
    /// The space between a property's label and its value.
    static let propertyGap: CGFloat = 24
    /// A label column the decision window's pages keep beside a field.
    static let factLabel: CGFloat = 112
    /// The menu's width.
    static let menuWidth: CGFloat = 368
    /// The menu's corner where it draws its own, over the snapshots' backdrop, as the canvas's
    /// "Menu Bar Menu Glass" draws it; in the app the system's panel gives its own.
    static let menuRadius: CGFloat = 16
    /// The stop question's width.
    static let questionWidth: CGFloat = 420
    /// Setup's window, its pages' padding across and the space between a step's blocks.
    static let setupWidth: CGFloat = 720
    static let setupAcross: CGFloat = 32
    static let setupBlockGap: CGFloat = 20
}

/// A line of the canvas's type: Inter at `size` and `weight`, or with `monospaced` the system's
/// monospaced face, in a line box `leading` times its size (nil: the face's own line, the
/// canvas's `leading-normal`), tracked, in `color`.
struct EngineType: ViewModifier {
    let size: CGFloat
    var weight: Font.Weight = .regular
    var leading: CGFloat? = EngineLeading.standard
    var tracking: CGFloat = 0
    var monospaced = false
    let color: Color

    func body(content: Content) -> some View {
        content
            .font(monospaced ? EngineFont.mono(size, weight) : EngineFont.font(size, weight))
            .tracking(tracking)
            .foregroundStyle(color)
            .lineBox(size, leading, monospaced: monospaced)
    }
}

extension View {
    /// This text in the canvas's type.
    func engineType(_ size: CGFloat, _ weight: Font.Weight = .regular, leading: CGFloat? = EngineLeading.standard, tracking: CGFloat = 0, mono: Bool = false, color: Color) -> some View {
        modifier(EngineType(size: size, weight: weight, leading: leading, tracking: tracking, monospaced: mono, color: color))
    }
}

/// The canvas's line heights, as multiples of the size.
enum EngineLeading {
    /// A heading's (`leading-tight`).
    static let tight: CGFloat = 1.25
    /// A footer's sentence (`leading-normal`).
    static let normal: CGFloat = 1.5
    /// Every line that names no other.
    static let standard: CGFloat = 1.45
    /// A summary's and a sentence in a panel.
    static let relaxed: CGFloat = 1.6
    /// A notice's words.
    static let notice: CGFloat = 1.67
    /// A line of code or output (`leading-loose`).
    static let code: CGFloat = 2
}

/// The appearance the settings file names, as AppKit draws it: nil follows the Mac's.
enum EngineAppearance {
    static func name(_ choice: AppearanceChoice?) -> NSAppearance.Name? {
        switch choice {
        case .light: return .aqua
        case .dark: return .darkAqua
        case .system, .none: return nil
        }
    }

    static func appearance(_ choice: AppearanceChoice?) -> NSAppearance? {
        name(choice).flatMap { NSAppearance(named: $0) }
    }
}
