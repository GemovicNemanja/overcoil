// The desktop the snapshots draw the menu's glass over. An offscreen view has no desktop behind
// it, so the system's panel would show nothing through the menu's tint; the menu is drawn instead
// over a fixed backdrop like the canvas's "Menu Bar Menu Glass" stage (a blue, purple and pink
// gradient with orange, green and blue shapes and a dark terminal), with the canvas's recipe in
// place of the system's material: the backdrop blurred by 40 and saturated 1.5 times under the
// menu's tint (`EngineGlassBackdrop`).

import AppKit
import CoreImage
@testable import OvercoilShell
import SwiftUI

/// The backdrop at one size, sharp and as the glass sees it.
struct StageBackdrop {
    /// The room round the surface, where the backdrop and the shadow show.
    static let margin: CGFloat = 48
    /// The pixels to a point the backdrop is drawn at.
    static let scale: CGFloat = 2
    /// The menu's shadow, `0 18 40` (`spec/design/visual-system.md`, the menu).
    static let shadowY: CGFloat = 18
    static let shadowBlur: CGFloat = 40

    let size: CGSize
    let sharp: CGImage
    let blurred: CGImage
    /// The surface's shadow, with nothing under the surface itself, as the panel's shadow never
    /// shows through its glass; none for a surface with no one corner, as the icon's tile over
    /// its menu.
    let shadow: CGImage?

    /// The backdrop for a surface of `surface`'s size, with the margin round it, and the shadow
    /// in `color` of the surface's rounded rectangle at `corner`.
    static func around(_ surface: CGSize, corner: CGFloat?, shadow color: CGColor) -> StageBackdrop? {
        let size = CGSize(width: surface.width + 2 * margin, height: surface.height + 2 * margin)
        guard let sharp = draw(size), let blurred = recipe(sharp) else { return nil }
        let rect = CGRect(x: margin, y: margin, width: surface.width, height: surface.height)
        return StageBackdrop(size: size, sharp: sharp, blurred: blurred,
                             shadow: corner.flatMap { shade(rect, corner: $0, in: size, color: color) })
    }

    /// `rect`'s shadow on a clear image `size` large.
    static func shade(_ rect: CGRect, corner: CGFloat, in size: CGSize, color: CGColor) -> CGImage? {
        guard let space = CGColorSpace(name: CGColorSpace.sRGB),
              let context = CGContext(data: nil, width: Int(size.width * scale), height: Int(size.height * scale),
                                      bitsPerComponent: 8, bytesPerRow: 0, space: space,
                                      bitmapInfo: CGImageAlphaInfo.premultipliedLast.rawValue)
        else { return nil }
        context.scaleBy(x: scale, y: scale)
        context.translateBy(x: 0, y: size.height)
        context.scaleBy(x: 1, y: -1)
        let shape = CGPath(roundedRect: rect, cornerWidth: corner, cornerHeight: corner, transform: nil)
        // The context is flipped, so the shadow's offset down the stage is a negative height in
        // the base space; its blur is in pixels.
        context.setShadow(offset: CGSize(width: 0, height: -shadowY * scale), blur: shadowBlur * scale, color: color)
        context.setFillColor(CGColor(gray: 0, alpha: 1))
        context.addPath(shape)
        context.fillPath()
        context.setShadow(offset: .zero, blur: 0, color: nil)
        context.setBlendMode(.clear)
        context.addPath(shape)
        context.fillPath()
        return context.makeImage()
    }

    /// The canvas stage's desktop, its shapes placed by the stage's size so the menu has some of
    /// each behind its head, its rows and its foot.
    static func draw(_ size: CGSize) -> CGImage? {
        let width = Int(size.width * scale), height = Int(size.height * scale)
        guard let space = CGColorSpace(name: CGColorSpace.sRGB),
              let context = CGContext(data: nil, width: width, height: height, bitsPerComponent: 8, bytesPerRow: 0,
                                      space: space, bitmapInfo: CGImageAlphaInfo.premultipliedLast.rawValue)
        else { return nil }
        context.scaleBy(x: scale, y: scale)
        // Drawn top down, as the views are laid out.
        context.translateBy(x: 0, y: size.height)
        context.scaleBy(x: 1, y: -1)
        func color(_ rgb: UInt32, _ alpha: CGFloat = 1) -> CGColor {
            CGColor(srgbRed: CGFloat((rgb >> 16) & 0xFF) / 255, green: CGFloat((rgb >> 8) & 0xFF) / 255,
                    blue: CGFloat(rgb & 0xFF) / 255, alpha: alpha)
        }
        let colors = [color(0x2563EB), color(0x7C3AED), color(0xDB2777)] as CFArray
        if let gradient = CGGradient(colorsSpace: space, colors: colors, locations: [0, 0.55, 1]) {
            context.drawLinearGradient(gradient, start: .zero, end: CGPoint(x: size.width, y: size.height), options: [])
        }
        let w = size.width, h = size.height
        // An orange disc behind the head's start.
        context.setFillColor(color(0xF97316))
        context.fillEllipse(in: CGRect(x: w * 0.08, y: -h * 0.02, width: 220, height: 220))
        // A green tile behind the end.
        context.setFillColor(color(0x22C55E))
        context.addPath(CGPath(roundedRect: CGRect(x: w * 0.72, y: h * 0.3, width: 240, height: 180),
                               cornerWidth: 36, cornerHeight: 36, transform: nil))
        context.fillPath()
        // A blue disc low at the start.
        context.setFillColor(color(0x38BDF8))
        context.fillEllipse(in: CGRect(x: -40, y: h * 0.62, width: 260, height: 260))
        // A dark terminal across the foot, with lines of output.
        let terminal = CGRect(x: w * 0.4, y: h - 150, width: min(420, w * 0.55), height: 170)
        context.setFillColor(color(0x0F172A))
        context.addPath(CGPath(roundedRect: terminal, cornerWidth: 12, cornerHeight: 12, transform: nil))
        context.fillPath()
        let lines: [(UInt32, CGFloat)] = [(0x34D399, 0.6), (0xE2E8F0, 0.8), (0xE2E8F0, 0.45), (0xFBBF24, 0.7), (0xE2E8F0, 0.55)]
        for (index, line) in lines.enumerated() {
            context.setFillColor(color(line.0))
            context.fill(CGRect(x: terminal.minX + 20, y: terminal.minY + 24 + CGFloat(index) * 22,
                                width: (terminal.width - 40) * line.1, height: 8))
        }
        return context.makeImage()
    }

    /// The glass's view of `image`: blurred by the recipe's 40 and saturated by its 1.5.
    static func recipe(_ image: CGImage) -> CGImage? {
        let input = CIImage(cgImage: image)
        let blurred = input.clampedToExtent().applyingFilter("CIGaussianBlur", parameters: [
            kCIInputRadiusKey: EngineGlass.blur * scale,
        ])
        let saturated = blurred.applyingFilter("CIColorControls", parameters: [
            kCIInputSaturationKey: EngineGlass.saturation,
        ]).cropped(to: input.extent)
        return CIContext().createCGImage(saturated, from: input.extent)
    }
}

/// A surface over the stage's backdrop, the margin round it, its glass seeing the backdrop.
struct GlassStage<Content: View>: View {
    let backdrop: StageBackdrop
    @ViewBuilder let content: () -> Content

    var body: some View {
        ZStack(alignment: .topLeading) {
            Image(decorative: backdrop.sharp, scale: StageBackdrop.scale)
                .resizable()
                .frame(width: backdrop.size.width, height: backdrop.size.height)
            if let shadow = backdrop.shadow {
                Image(decorative: shadow, scale: StageBackdrop.scale)
                    .resizable()
                    .frame(width: backdrop.size.width, height: backdrop.size.height)
            }
            content()
                .padding(StageBackdrop.margin)
        }
        .frame(width: backdrop.size.width, height: backdrop.size.height, alignment: .topLeading)
        .coordinateSpace(.named(EngineGlass.stageSpace))
        .environment(\.engineGlassBackdrop, EngineGlassBackdrop(image: backdrop.blurred, size: backdrop.size))
    }
}
