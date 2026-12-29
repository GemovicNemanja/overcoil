// The menu bar menu's glass (spec/design/visual-system.md, glass): its tint and the Appearance
// switch's tokens, how the menu is drawn with Reduce transparency and Increase contrast, the switch
// solid under either, every window still opaque, and the menu drawn offscreen over a backdrop that
// stands in for the desktop.

import AppKit
import OvercoilCore
@testable import OvercoilShell
import SwiftUI
import XCTest

@MainActor
final class GlassTests: ShellTestCase {
    func testTheTokensAreTheCanvasRecipe() {
        let light = EngineGlassTokens.light, dark = EngineGlassTokens.dark
        XCTAssertEqual(light.menu, EngineGlassTint(rgb: 0xFFFFFF, opacity: 0.58))
        XCTAssertEqual(light.edge, EngineGlassTint(rgb: 0xFFFFFF, opacity: 0.7))
        XCTAssertEqual(light.highlight, EngineGlassTint(rgb: 0xFFFFFF, opacity: 0.75))
        XCTAssertEqual(dark.menu, EngineGlassTint(rgb: 0x1A1E26, opacity: 0.55))
        XCTAssertEqual(dark.edge, EngineGlassTint(rgb: 0xFFFFFF, opacity: 0.14))
        XCTAssertEqual(dark.highlight, EngineGlassTint(rgb: 0xFFFFFF, opacity: 0.12))

        XCTAssertEqual(light.controlTrack, EngineGlassPill(
            fill: EngineGlassTint(rgb: 0xFFFFFF, opacity: 0.28), edge: EngineGlassTint(rgb: 0xFFFFFF, opacity: 0.55),
            highlight: EngineGlassTint(rgb: 0xFFFFFF, opacity: 0.6), shadow: nil))
        XCTAssertEqual(light.controlThumb, EngineGlassPill(
            fill: EngineGlassTint(rgb: 0xFFFFFF, opacity: 0.75), edge: EngineGlassTint(rgb: 0xFFFFFF, opacity: 0.9),
            highlight: EngineGlassTint(rgb: 0xFFFFFF, opacity: 1), shadow: EngineGlassTint(rgb: 0x0F172A, opacity: 0.12)))
        XCTAssertEqual(dark.controlTrack, EngineGlassPill(
            fill: EngineGlassTint(rgb: 0xFFFFFF, opacity: 0.06), edge: EngineGlassTint(rgb: 0xFFFFFF, opacity: 0.14),
            highlight: EngineGlassTint(rgb: 0xFFFFFF, opacity: 0.1), shadow: nil))
        XCTAssertEqual(dark.controlThumb, EngineGlassPill(
            fill: EngineGlassTint(rgb: 0xFFFFFF, opacity: 0.18), edge: EngineGlassTint(rgb: 0xFFFFFF, opacity: 0.22),
            highlight: EngineGlassTint(rgb: 0xFFFFFF, opacity: 0.25), shadow: EngineGlassTint(rgb: 0x000000, opacity: 0.3)))
        XCTAssertEqual(light.controlButton, EngineGlassButton(
            fill: EngineGlassTint(rgb: 0xFFFFFF, opacity: 0.75), edge: EngineGlassTint(rgb: 0xFFFFFF, opacity: 0.9)))
        XCTAssertEqual(dark.controlButton, EngineGlassButton(
            fill: EngineGlassTint(rgb: 0xFFFFFF, opacity: 0.12), edge: EngineGlassTint(rgb: 0xFFFFFF, opacity: 0.2)))
        XCTAssertEqual(EngineGlass.thumbShadowY, 1)
        XCTAssertEqual(EngineGlass.thumbShadowBlur, 3)

        XCTAssertEqual(EngineGlassTokens.of(.light), light)
        XCTAssertEqual(EngineGlassTokens.of(.dark), dark)
        XCTAssertEqual(EngineGlass.blur, 40)
        XCTAssertEqual(EngineGlass.saturation, 1.5)
        XCTAssertEqual(EngineMetrics.menuRadius, 16)
    }

    /// Every look the menu can be drawn with: each of Reduce transparency, Increase contrast and a
    /// recipe backdrop on and off.
    static var looks: [EngineGlassLook] {
        [false, true].flatMap { reduce in
            [false, true].flatMap { contrast in
                [false, true].map { backdrop in
                    EngineGlassLook(reduceTransparency: reduce, increaseContrast: contrast, backdrop: backdrop)
                }
            }
        }
    }

    func testTheMenuIsOnlyItsTintOverTheSystemsPanel() {
        XCTAssertEqual(EngineGlass.menuRendering(EngineGlassLook()), .tint)
        XCTAssertEqual(EngineGlass.menuRendering(EngineGlassLook(increaseContrast: true)), .tint)
        XCTAssertFalse(EngineGlass.menuDrawsShape(EngineGlassLook()), "the system's panel shapes the menu")
        XCTAssertEqual(EngineGlass.menuRendering(EngineGlassLook(backdrop: true)), .recipe)
        XCTAssertTrue(EngineGlass.menuDrawsShape(EngineGlassLook(backdrop: true)), "the menu shapes itself over the stage")
    }

    func testReduceTransparencyDrawsTheMenuSolid() {
        for look in Self.looks {
            XCTAssertEqual(EngineGlass.menuRendering(look) == .solid, look.reduceTransparency, "\(look)")
        }
        XCTAssertEqual(EngineGlass.edge(.light, .light, EngineGlassLook(reduceTransparency: true)), EnginePalette.light.edge)
        XCTAssertEqual(EngineGlass.edge(.dark, .dark, EngineGlassLook(reduceTransparency: true)), EnginePalette.dark.edge)
    }

    func testIncreaseContrastThickensTheTintAndTheEdge() {
        let look = EngineGlassLook(increaseContrast: true)
        for tokens in [EngineGlassTokens.light, .dark] {
            let tint = EngineGlass.menuTint(tokens, look)
            XCTAssertGreaterThanOrEqual(tint.opacity, EngineGlass.contrastOpacity)
            XCTAssertEqual(tint.rgb, tokens.menu.rgb, "the tint keeps its color")
            XCTAssertEqual(EngineGlass.menuTint(tokens, EngineGlassLook()), tokens.menu)
        }
        XCTAssertEqual(EngineGlass.edge(.light, .light, look), EnginePalette.light.controlEdge)
        XCTAssertEqual(EngineGlass.edge(.light, .light, EngineGlassLook()), EngineGlassTokens.light.edge.color)
    }

    func testTheSwitchIsGlassOnlyWithNeitherReduceTransparencyNorIncreaseContrast() {
        for look in Self.looks {
            XCTAssertEqual(EngineGlass.switchIsGlass(look), !look.reduceTransparency && !look.increaseContrast, "\(look)")
        }
    }

    func testEveryWindowStaysOpaque() {
        for surface in EngineSurface.all {
            let window = EngineWindowFollower.window(for: surface, host: NSView(), title: surface.key, deferred: true)
            XCTAssertTrue(window.isOpaque, surface.key)
            XCTAssertNotEqual(window.backgroundColor, .clear, surface.key)
            window.close()
        }
        XCTAssertFalse(Self.windowSources().isEmpty)
        for (name, source) in Self.windowSources() {
            XCTAssertFalse(source.contains("engineGlass"), "\(name) draws no glass: only the menu is glass")
        }
    }

    /// The source of every surface but the menu, which draws glass, and the glass itself.
    static func windowSources() -> [(String, String)] {
        let directory = URL(fileURLWithPath: #filePath)
            .deletingLastPathComponent().deletingLastPathComponent().deletingLastPathComponent()
            .appendingPathComponent("Sources/OvercoilShell")
        let names = (try? FileManager.default.contentsOfDirectory(atPath: directory.path)) ?? []
        return names.filter { $0.hasSuffix(".swift") && !["EngineMenu.swift", "EngineGlass.swift"].contains($0) }
            .sorted()
            .compactMap { name in
                (try? String(contentsOf: directory.appendingPathComponent(name), encoding: .utf8)).map { (name, $0) }
            }
    }

    func store() throws -> ShellStore {
        let support = FileManager.default.temporaryDirectory
            .appendingPathComponent("overcoil-glass-\(getpid())-\(UUID().uuidString)")
        let application = try Application.open(support: support.path, uid: getuid())
        return ShellStore(application: application, effects: RecordingEffects())
    }

    // MARK: Drawn

    static let backdropColor: [Int] = [220, 40, 40]

    /// `view` drawn at scale 2 in `appearance`, over a backdrop of one red when `backdrop`, with
    /// Reduce transparency and Increase contrast as given.
    func drawn<V: View>(_ view: V, appearance: NSAppearance.Name, backdrop: Bool, reduce: Bool,
                        contrast: Bool = false) throws -> NSBitmapImageRep {
        let scale: CGFloat = 2
        let size = NSHostingView(rootView: view).fittingSize
        let image = try XCTUnwrap(Self.solid(Self.backdropColor, size: size, scale: scale))
        let staged = ZStack(alignment: .topLeading) {
            if backdrop {
                Image(decorative: image, scale: scale).resizable().frame(width: size.width, height: size.height)
            }
            view.frame(width: size.width, height: size.height)
        }
        .coordinateSpace(.named(EngineGlass.stageSpace))
        .environment(\.engineGlassBackdrop, backdrop ? EngineGlassBackdrop(image: image, size: size) : nil)
        .environment(\._accessibilityReduceTransparency, reduce)
        .environment(\._colorSchemeContrast, contrast ? .increased : .standard)
        let host = NSHostingView(rootView: staged)
        host.appearance = NSAppearance(named: appearance)
        host.frame = NSRect(origin: .zero, size: size)
        host.layoutSubtreeIfNeeded()
        let bitmap = try XCTUnwrap(NSBitmapImageRep(
            bitmapDataPlanes: nil, pixelsWide: Int(size.width * scale), pixelsHigh: Int(size.height * scale),
            bitsPerSample: 8, samplesPerPixel: 4, hasAlpha: true, isPlanar: false, colorSpaceName: .deviceRGB,
            bytesPerRow: 0, bitsPerPixel: 0
        ))
        bitmap.size = size
        host.cacheDisplay(in: host.bounds, to: bitmap)
        return bitmap
    }

    static func solid(_ rgb: [Int], size: CGSize, scale: CGFloat) -> CGImage? {
        guard let space = CGColorSpace(name: CGColorSpace.sRGB) else { return nil }
        let context = CGContext(data: nil, width: Int(size.width * scale), height: Int(size.height * scale),
                                bitsPerComponent: 8, bytesPerRow: 0, space: space,
                                bitmapInfo: CGImageAlphaInfo.premultipliedLast.rawValue)
        context?.setFillColor(CGColor(srgbRed: CGFloat(rgb[0]) / 255, green: CGFloat(rgb[1]) / 255, blue: CGFloat(rgb[2]) / 255, alpha: 1))
        context?.fill(CGRect(x: 0, y: 0, width: size.width * scale, height: size.height * scale))
        return context?.makeImage()
    }

    func pixel(_ bitmap: NSBitmapImageRep, _ x: CGFloat, _ y: CGFloat) throws -> [Int] {
        try BrandTests.pixel(bitmap, x: x, y: y, scale: 2)
    }

    func rgb(_ color: Color) throws -> [Int] {
        let ns = try XCTUnwrap(NSColor(color).usingColorSpace(.sRGB))
        return [ns.redComponent, ns.greenComponent, ns.blueComponent].map { Int(($0 * 255).rounded()) }
    }

    func assertNear(_ drawn: [Int], _ wanted: [Int], _ message: String, accuracy: Int = 2,
                    file: StaticString = #filePath, line: UInt = #line) {
        XCTAssertTrue(zip(drawn, wanted).allSatisfy { abs($0 - $1) <= accuracy }, "\(message): \(drawn) against \(wanted)",
                      file: file, line: line)
    }

    /// `tint` over the backdrop's red, as the recipe lays it.
    func over(_ tint: EngineGlassTint) -> [Int] {
        let top = [Int((tint.rgb >> 16) & 0xFF), Int((tint.rgb >> 8) & 0xFF), Int(tint.rgb & 0xFF)]
        return zip(top, Self.backdropColor).map { Int((Double($0) * tint.opacity + Double($1) * (1 - tint.opacity)).rounded()) }
    }

    func testTheMenuShowsTheBackdropThroughItsTintAndIsSolidWithReduceTransparency() throws {
        for (appearance, palette, tokens) in [(NSAppearance.Name.aqua, EnginePalette.light, EngineGlassTokens.light),
                                              (.darkAqua, .dark, .dark)] {
            let panel = Color.clear.frame(width: 200, height: 120).engineGlassMenu(palette)
            let glass = try drawn(panel, appearance: appearance, backdrop: true, reduce: false)
            assertNear(try pixel(glass, 100, 60), over(tokens.menu), "\(appearance.rawValue): the menu is its tint over the backdrop", accuracy: 3)
            // Its corner is its own over the stage, the backdrop showing outside it.
            assertNear(try pixel(glass, 1, 1), Self.backdropColor, "\(appearance.rawValue): the menu's corner")
            let thick = try drawn(panel, appearance: appearance, backdrop: true, reduce: false, contrast: true)
            assertNear(try pixel(thick, 100, 60), over(tokens.menu.atLeast(EngineGlass.contrastOpacity)),
                       "\(appearance.rawValue): Increase contrast's thicker tint", accuracy: 3)
            let solid = try drawn(panel, appearance: appearance, backdrop: true, reduce: true)
            assertNear(try pixel(solid, 100, 60), try rgb(palette.surface), "\(appearance.rawValue): Reduce transparency's menu")
        }
    }

    /// The Appearance switch's track, drawn over the backdrop: glass, or the solid inset track
    /// with Reduce transparency or Increase contrast.
    func testTheSwitchIsGlassAndSolidUnderEitherFallback() throws {
        let store = try store()
        for (appearance, palette, tokens) in [(NSAppearance.Name.aqua, EnginePalette.light, EngineGlassTokens.light),
                                              (.darkAqua, .dark, .dark)] {
            let row = EngineAppearanceRow(
                appearance: AppearanceSwitchView(label: "Appearance", options: [
                    AppearanceOptionView(label: "System", selected: true, action: .refresh),
                    AppearanceOptionView(label: "Light", selected: false, action: .refresh),
                ]),
                palette: palette, store: store
            )
            let view = row.frame(width: 300)
            // Inside the last option, which is not chosen, past its label and inside the track's
            // end, which sits 8 from the row's end whether the switch is glass or solid.
            let size = NSHostingView(rootView: view).fittingSize
            let x = size.width - 8 - 6
            let y = size.height / 2
            let glass = try drawn(view, appearance: appearance, backdrop: true, reduce: false)
            assertNear(try pixel(glass, x, y), over(tokens.controlTrack.fill), "\(appearance.rawValue): the glass track", accuracy: 3)
            for (reduce, contrast) in [(true, false), (false, true)] {
                let solid = try drawn(view, appearance: appearance, backdrop: true, reduce: reduce, contrast: contrast)
                assertNear(try pixel(solid, x, y), try rgb(palette.inset),
                           "\(appearance.rawValue): the solid track with reduce \(reduce), contrast \(contrast)")
            }
        }
    }

    /// The chosen option is as large in dark as in light, in glass as solid.
    func testTheGlassChosenOptionIsTheSameSizeInBothAppearances() throws {
        let store = try store()
        func size(_ palette: EnginePalette, _ scheme: ColorScheme) -> CGSize {
            let row = EngineAppearanceRow(appearance: AppearanceSwitchView(label: "Appearance", options: []), palette: palette, store: store)
            let option = AppearanceOptionView(label: "Dark", selected: true, action: .refresh)
            return NSHostingView(rootView: row.option(option).environment(\.colorScheme, scheme)).fittingSize
        }
        XCTAssertEqual(size(.dark, .dark), size(.light, .light))
    }
}
