// The menu bar menu's glass (spec/design/visual-system.md, glass; the canvas's "Menu Bar Menu
// Glass" light and dark). The menu is the one glass surface, as the system's own menu bar menus
// are: it sits in the system's panel, which draws its material, its corner, its edge and its
// shadow, and Overcoil lays only its tint over it. Its rows, tiles, badges and buttons keep their
// own fills; its Appearance switch and the button in its notifications row are glass too. Reduce transparency draws the menu on its solid
// `surface` and the switch as it is drawn solid, and Increase contrast thickens the tint and draws
// the switch solid. Windows, popovers and questions stay solid. Nothing here is a word a person
// reads or a decision.

import SwiftUI

/// A glass token: a color at an opacity over what the glass shows through.
struct EngineGlassTint: Equatable {
    let rgb: UInt32
    let opacity: Double

    var color: Color { Color(rgb: rgb, opacity: opacity) }

    /// The same color at least `opacity` opaque.
    func atLeast(_ least: Double) -> EngineGlassTint {
        EngineGlassTint(rgb: rgb, opacity: max(opacity, least))
    }
}

/// A glass control's pill: its fill, its 1 point border, the 1 point light inside its top edge and,
/// for the chosen option, its shadow, `0 1 3`.
struct EngineGlassPill: Equatable {
    let fill: EngineGlassTint
    let edge: EngineGlassTint
    let highlight: EngineGlassTint
    let shadow: EngineGlassTint?
}

/// A glass button: its fill and its 1 point border.
struct EngineGlassButton: Equatable {
    let fill: EngineGlassTint
    let edge: EngineGlassTint
}

/// The canvas's glass tokens for one appearance, each stored under its token's name
/// (`glass-menu`, `glass-control-track`, ...).
struct EngineGlassTokens: Equatable {
    /// The menu's tint over the system's panel.
    let menu: EngineGlassTint
    /// The 1 point border round the menu where Overcoil draws its shape, over the snapshots'
    /// backdrop; in the app the system's panel draws its own.
    let edge: EngineGlassTint
    /// The 1 point light along the menu's top edge, inside its border, with `edge`.
    let highlight: EngineGlassTint
    /// The indicator of a menu's list that scrolls.
    let indicator: EngineGlassTint
    /// The Appearance switch's track.
    let controlTrack: EngineGlassPill
    /// The Appearance switch's chosen option.
    let controlThumb: EngineGlassPill
    /// A button in one of the menu's rows.
    let controlButton: EngineGlassButton

    static let light = EngineGlassTokens(
        menu: EngineGlassTint(rgb: 0xFFFFFF, opacity: 0.58),
        edge: EngineGlassTint(rgb: 0xFFFFFF, opacity: 0.7),
        highlight: EngineGlassTint(rgb: 0xFFFFFF, opacity: 0.75),
        indicator: EngineGlassTint(rgb: 0x0F172A, opacity: 0.28),
        controlTrack: EngineGlassPill(
            fill: EngineGlassTint(rgb: 0xFFFFFF, opacity: 0.28),
            edge: EngineGlassTint(rgb: 0xFFFFFF, opacity: 0.55),
            highlight: EngineGlassTint(rgb: 0xFFFFFF, opacity: 0.6),
            shadow: nil
        ),
        controlThumb: EngineGlassPill(
            fill: EngineGlassTint(rgb: 0xFFFFFF, opacity: 0.75),
            edge: EngineGlassTint(rgb: 0xFFFFFF, opacity: 0.9),
            highlight: EngineGlassTint(rgb: 0xFFFFFF, opacity: 1),
            shadow: EngineGlassTint(rgb: 0x0F172A, opacity: 0.12)
        ),
        controlButton: EngineGlassButton(
            fill: EngineGlassTint(rgb: 0xFFFFFF, opacity: 0.75),
            edge: EngineGlassTint(rgb: 0xFFFFFF, opacity: 0.9)
        )
    )

    static let dark = EngineGlassTokens(
        menu: EngineGlassTint(rgb: 0x1A1E26, opacity: 0.55),
        edge: EngineGlassTint(rgb: 0xFFFFFF, opacity: 0.14),
        highlight: EngineGlassTint(rgb: 0xFFFFFF, opacity: 0.12),
        indicator: EngineGlassTint(rgb: 0xFFFFFF, opacity: 0.3),
        controlTrack: EngineGlassPill(
            fill: EngineGlassTint(rgb: 0xFFFFFF, opacity: 0.06),
            edge: EngineGlassTint(rgb: 0xFFFFFF, opacity: 0.14),
            highlight: EngineGlassTint(rgb: 0xFFFFFF, opacity: 0.1),
            shadow: nil
        ),
        controlThumb: EngineGlassPill(
            fill: EngineGlassTint(rgb: 0xFFFFFF, opacity: 0.18),
            edge: EngineGlassTint(rgb: 0xFFFFFF, opacity: 0.22),
            highlight: EngineGlassTint(rgb: 0xFFFFFF, opacity: 0.25),
            shadow: EngineGlassTint(rgb: 0x000000, opacity: 0.3)
        ),
        controlButton: EngineGlassButton(
            fill: EngineGlassTint(rgb: 0xFFFFFF, opacity: 0.12),
            edge: EngineGlassTint(rgb: 0xFFFFFF, opacity: 0.2)
        )
    )

    static func of(_ scheme: ColorScheme) -> EngineGlassTokens {
        scheme == .dark ? .dark : .light
    }
}

/// How the menu's glass is drawn.
enum EngineGlassRendering: Equatable {
    /// The solid `surface`: Reduce transparency.
    case solid
    /// The tint alone, over the material the system's panel draws.
    case tint
    /// The canvas's recipe, a blurred and saturated backdrop under the tint, for the offscreen
    /// snapshots and tests, which have no desktop behind them.
    case recipe
}

/// What the glass reads from its environment, resolved once per surface.
struct EngineGlassLook: Equatable {
    var reduceTransparency = false
    var increaseContrast = false
    /// Whether a recipe backdrop stands in for the desktop (`engineGlassBackdrop`).
    var backdrop = false
}

enum EngineGlass {
    /// The canvas's blur and saturation behind the glass, which the recipe draws.
    static let blur: CGFloat = 40
    static let saturation: CGFloat = 1.5
    /// The tint's least opacity while Increase contrast is on.
    static let contrastOpacity: Double = 0.85
    /// The chosen option's shadow, `0 1 3`: its offset down and its blur.
    static let thumbShadowY: CGFloat = 1
    static let thumbShadowBlur: CGFloat = 3
    /// The coordinate space a recipe backdrop is laid out in (`EngineGlassBackdrop`).
    static let stageSpace = "engine-glass-stage"

    /// How the menu is drawn with `look`.
    static func menuRendering(_ look: EngineGlassLook) -> EngineGlassRendering {
        if look.reduceTransparency { return .solid }
        return look.backdrop ? .recipe : .tint
    }

    /// The tint the menu lays over the panel's material with `look`: thicker while Increase
    /// contrast is on.
    static func menuTint(_ tokens: EngineGlassTokens, _ look: EngineGlassLook) -> EngineGlassTint {
        look.increaseContrast ? tokens.menu.atLeast(contrastOpacity) : tokens.menu
    }

    /// Whether the menu draws its own corner and edge: only over a recipe backdrop, since the
    /// system's panel shapes and edges itself.
    static func menuDrawsShape(_ look: EngineGlassLook) -> Bool {
        look.backdrop
    }

    /// The menu's border where it draws its own: the glass edge, the control edge with Increase
    /// contrast on, or the edge on its solid fill.
    static func edge(_ palette: EnginePalette, _ tokens: EngineGlassTokens, _ look: EngineGlassLook) -> Color {
        if look.increaseContrast { return palette.controlEdge }
        if look.reduceTransparency { return palette.edge }
        return tokens.edge.color
    }

    /// Whether the Appearance switch is glass: not with Reduce transparency or Increase contrast,
    /// which draw it solid.
    static func switchIsGlass(_ look: EngineGlassLook) -> Bool {
        !look.reduceTransparency && !look.increaseContrast
    }
}

// MARK: The recipe backdrop

/// The desktop the offscreen snapshots and tests draw glass over: `image` is the backdrop blurred
/// and saturated as the canvas's recipe has it, laid out at `size` in the `EngineGlass.stageSpace`
/// coordinate space. With none, the glass is the system's.
struct EngineGlassBackdrop {
    let image: CGImage
    let size: CGSize
}

private struct GlassBackdropKey: EnvironmentKey {
    static let defaultValue: EngineGlassBackdrop? = nil
}

extension EnvironmentValues {
    var engineGlassBackdrop: EngineGlassBackdrop? {
        get { self[GlassBackdropKey.self] }
        set { self[GlassBackdropKey.self] = newValue }
    }
}

// MARK: Drawing

/// Reads the glass's environment into a look.
struct EngineGlassLookReader<Content: View>: View {
    @Environment(\.accessibilityReduceTransparency) private var reduceTransparency
    @Environment(\.colorSchemeContrast) private var contrast
    @Environment(\.engineGlassBackdrop) private var backdrop
    @Environment(\.colorScheme) private var scheme
    let content: (EngineGlassLook, EngineGlassTokens, EngineGlassBackdrop?) -> Content

    init(@ViewBuilder content: @escaping (EngineGlassLook, EngineGlassTokens, EngineGlassBackdrop?) -> Content) {
        self.content = content
    }

    var body: some View {
        let look = EngineGlassLook(
            reduceTransparency: reduceTransparency,
            increaseContrast: contrast == .increased,
            backdrop: backdrop != nil
        )
        content(look, EngineGlassTokens.of(scheme), backdrop)
    }
}

/// The menu's glass, filling its frame, as its look resolves it.
struct EngineGlassMenuLayer: View {
    let palette: EnginePalette

    var body: some View {
        EngineGlassLookReader { look, tokens, backdrop in
            let tint = EngineGlass.menuTint(tokens, look).color
            switch EngineGlass.menuRendering(look) {
            case .solid:
                palette.surface
            case .tint:
                tint
            case .recipe:
                ZStack {
                    if let backdrop { RecipeBackdrop(backdrop: backdrop) }
                    tint
                }
            }
        }
    }
}

/// The recipe backdrop's blurred image, placed so the part behind this view shows in it.
private struct RecipeBackdrop: View {
    let backdrop: EngineGlassBackdrop

    var body: some View {
        GeometryReader { proxy in
            let frame = proxy.frame(in: .named(EngineGlass.stageSpace))
            Image(decorative: backdrop.image, scale: CGFloat(backdrop.image.width) / max(backdrop.size.width, 1))
                .resizable()
                .frame(width: backdrop.size.width, height: backdrop.size.height)
                .offset(x: -frame.minX, y: -frame.minY)
        }
        .clipped()
        .accessibilityHidden(true)
    }
}

/// The menu's border and the light along its top, inside its corner, where it draws its own.
private struct GlassMenuEdge: View {
    let palette: EnginePalette

    var body: some View {
        EngineGlassLookReader { look, tokens, _ in
            ZStack(alignment: .top) {
                RoundedRectangle(cornerRadius: EngineMetrics.menuRadius, style: .continuous)
                    .strokeBorder(EngineGlass.edge(palette, tokens, look), lineWidth: 1)
                if !look.reduceTransparency {
                    Rectangle()
                        .fill(tokens.highlight.color)
                        .frame(height: 1)
                        .padding(.horizontal, EngineMetrics.menuRadius)
                        .padding(.top, 1)
                }
            }
        }
        .allowsHitTesting(false)
        .accessibilityHidden(true)
    }
}

/// The menu glass throughout, in the system's panel or, over a recipe backdrop, in its own corner.
private struct GlassMenuModifier: ViewModifier {
    let palette: EnginePalette

    func body(content: Content) -> some View {
        EngineGlassLookReader { look, _, _ in
            if EngineGlass.menuDrawsShape(look) {
                content
                    .background(EngineGlassMenuLayer(palette: palette))
                    .clipShape(RoundedRectangle(cornerRadius: EngineMetrics.menuRadius, style: .continuous))
                    .overlay(GlassMenuEdge(palette: palette))
            } else {
                content.background(EngineGlassMenuLayer(palette: palette))
            }
        }
    }
}

/// The 1 point light inside a pill's top edge, as an inset shadow `0 1 0` draws it: the pill less
/// itself moved a point down.
struct EngineGlassInsetHighlight: View {
    let color: Color

    var body: some View {
        Capsule()
            .fill(color)
            .mask {
                ZStack {
                    Capsule()
                    Capsule().offset(y: 1).blendMode(.destinationOut)
                }
                .compositingGroup()
            }
            .allowsHitTesting(false)
            .accessibilityHidden(true)
    }
}

/// A glass pill behind a view: its fill, the light inside its top edge and its border, and the
/// chosen option's shadow.
private struct GlassPillModifier: ViewModifier {
    let pill: EngineGlassPill

    func body(content: Content) -> some View {
        let shadow = pill.shadow
        content
            .background(
                Capsule()
                    .fill(pill.fill.color)
                    .shadow(color: shadow?.color ?? .clear, radius: shadow == nil ? 0 : EngineGlass.thumbShadowBlur / 2,
                            x: 0, y: shadow == nil ? 0 : EngineGlass.thumbShadowY)
            )
            .overlay(EngineGlassInsetHighlight(color: pill.highlight.color).padding(LineBox.border))
            .overlay(Capsule().strokeBorder(pill.edge.color, lineWidth: 1))
    }
}

extension View {
    /// This menu glass throughout (`spec/design/visual-system.md`, glass).
    func engineGlassMenu(_ palette: EnginePalette) -> some View {
        modifier(GlassMenuModifier(palette: palette))
    }

    /// This view on a glass pill: the Appearance switch's track or its chosen option.
    func engineGlassPill(_ pill: EngineGlassPill) -> some View {
        modifier(GlassPillModifier(pill: pill))
    }
}
