// Draws a SwiftUI view to a PNG with no window. `ImageRenderer` draws only what SwiftUI draws
// itself and puts a placeholder where AppKit draws (the split view, tables, lists, text fields,
// pickers), which is most of a screen here, so the view is hosted in an `NSHostingView` that is
// never put in a window, laid out at the size asked for, and drawn with `cacheDisplay(in:to:)`.
// Nothing is ordered on screen, no window is created and the application is never activated;
// `OffscreenRenderer.windowCount()` reads the window server's list for this process so the
// tests can say so.

import AppKit
import CoreGraphics
import SwiftUI

@MainActor
enum OffscreenRenderer {
    enum Failure: Error, CustomStringConvertible {
        case noBitmap(CGSize)
        case noPNG

        var description: String {
            switch self {
            case .noBitmap(let size): return "no bitmap for a view of \(size)"
            case .noPNG: return "the bitmap has no PNG form"
            }
        }
    }

    /// The windows the window server lists for this process, on screen or not.
    nonisolated static func windowCount() -> Int {
        let pid = getpid()
        let list = CGWindowListCopyWindowInfo([.optionAll], kCGNullWindowID) as? [[String: Any]] ?? []
        return list.filter { ($0[kCGWindowOwnerPID as String] as? Int32) == pid }.count
    }

    /// A view hosted with no window, laid out at `size`, or at its own fitting size when nil,
    /// in `appearance`.
    static func host<Content: View>(_ content: Content, size: CGSize?, appearance: NSAppearance.Name) -> NSHostingView<Content> {
        let view = NSHostingView(rootView: content)
        view.appearance = NSAppearance(named: appearance)
        if let size {
            view.frame = NSRect(origin: .zero, size: size)
        } else {
            view.frame = NSRect(origin: .zero, size: view.fittingSize)
        }
        settle(view)
        return view
    }

    /// Lays the view out and has every table and list make the rows it holds: a table makes
    /// its row views as a window shows them, and this one has no window.
    static func settle(_ view: NSView) {
        view.layoutSubtreeIfNeeded()
        for table in tables(in: view) {
            for row in 0..<table.numberOfRows {
                _ = table.rowView(atRow: row, makeIfNecessary: true)
                for column in 0..<table.numberOfColumns {
                    _ = table.view(atColumn: column, row: row, makeIfNecessary: true)
                }
            }
        }
        view.layoutSubtreeIfNeeded()
    }

    static func tables(in view: NSView) -> [NSTableView] {
        let own = (view as? NSTableView).map { [$0] } ?? []
        return own + view.subviews.flatMap { tables(in: $0) }
    }

    /// The view's pixels as a PNG, at the backing scale the bitmap reports.
    static func png(_ view: NSView) throws -> (data: Data, image: NSBitmapImageRep) {
        guard let bitmap = view.bitmapImageRepForCachingDisplay(in: view.bounds) else {
            throw Failure.noBitmap(view.bounds.size)
        }
        view.cacheDisplay(in: view.bounds, to: bitmap)
        guard let data = bitmap.representation(using: .png, properties: [:]) else {
            throw Failure.noPNG
        }
        return (data, bitmap)
    }

    /// How many distinct colors a coarse grid over the image holds: a blank or placeholder frame
    /// holds one or two.
    static func distinctColors(_ bitmap: NSBitmapImageRep) -> Int {
        var seen = Set<UInt32>()
        let step = 8
        var y = 0
        while y < bitmap.pixelsHigh {
            var x = 0
            while x < bitmap.pixelsWide {
                if let color = bitmap.colorAt(x: x, y: y)?.usingColorSpace(.sRGB) {
                    let r = UInt32(color.redComponent * 255) << 16
                    let g = UInt32(color.greenComponent * 255) << 8
                    let b = UInt32(color.blueComponent * 255)
                    seen.insert(r | g | b)
                }
                x += step
            }
            y += step
        }
        return seen.count
    }
}
