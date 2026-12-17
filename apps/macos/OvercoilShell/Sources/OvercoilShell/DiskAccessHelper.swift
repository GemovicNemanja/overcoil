// The panel beside System Settings whose icon the person drags into the Full Disk Access list
// (`spec/design/core-screens.md`, setup's Full Disk Access step). macOS lets no app turn the
// grant on itself, so this is as far as Overcoil can carry it: the core puts the panel in the
// state when it opens the pane and takes it out once the helper's check reports the grant or the
// person closes it; the shell shows it as a floating panel that never takes focus from System
// Settings, keeps it beside System Settings' window, and makes its icon the outer
// `Overcoil.app` bundle's file to drag, since the grant belongs to the app bundle and never to the
// nested helper (decision 0008).

import AppKit
import OvercoilCore
import SwiftUI

/// What the panel's icon drags: the app bundle's file, read at run time.
public enum DiskAccessDrag {
    /// The outermost application bundle that holds `url`, so a process inside a nested bundle
    /// still drags `Overcoil.app`; `url` itself when no folder on its path is an app bundle.
    public static func item(for url: URL) -> URL {
        let standard = url.standardizedFileURL
        let parts = standard.pathComponents
        guard let index = parts.firstIndex(where: { $0.lowercased().hasSuffix(".app") }) else {
            return standard
        }
        return URL(fileURLWithPath: NSString.path(withComponents: Array(parts[...index])), isDirectory: true)
    }

    /// The running app's own bundle.
    public static var appItem: URL { item(for: Bundle.main.bundleURL) }

    /// What a drag puts on the pasteboard: the bundle's file URL, as Finder drags an app.
    public static func writer(for item: URL) -> NSPasteboardWriting {
        item as NSURL
    }

    /// What a drag offers another app: a copy or a link of the file, as Finder offers System
    /// Settings; nothing inside Overcoil, which takes no drop.
    public static func operations(outside: Bool) -> NSDragOperation {
        outside ? [.copy, .link, .generic] : []
    }
}

/// Where the panel goes: beside System Settings' window where the screen has room, so it covers
/// none of the list, and at the bottom-right corner of the screen the person pressed Grant on
/// while the window's frame can't be read. It follows the window while it shows, since System
/// Settings can take seconds to open its window and moves it as it opens the pane, until the
/// person moves the panel themselves. Every frame is in AppKit's screen coordinates, the origin at
/// the bottom left.
public enum DiskAccessPlacement {
    /// The space between the panel and the window, and between the panel and the screen's edge.
    public static let gap: CGFloat = 12
    public static let margin: CGFloat = 20
    /// How long the panel waits between two looks for System Settings' window.
    static let interval: UInt64 = 250_000_000
    /// System Settings' bundle identifier.
    static let settingsApp = "com.apple.systempreferences"
    /// The smallest a window of System Settings' may be to be the one the panel sits beside:
    /// System Settings keeps small windows of its own on the screen, some of them past its edges,
    /// and its settings window is never smaller than this.
    static let smallest = CGSize(width: 300, height: 300)

    /// What the panel does at one look: moves to the origin beside System Settings' window, stays
    /// where it is, or stays there for good once the person moved it.
    public enum Step: Equatable {
        case move(CGPoint)
        case stay
        case stop
    }

    /// The step from where the panel was `placed` last, where it is now, `current`, and the origin
    /// beside System Settings' window, `wanted`, nil while the window can't be read. A panel no
    /// longer where it was placed was moved by the person, and stays where they put it.
    public static func step(placed: CGPoint, current: CGPoint, wanted: CGPoint?) -> Step {
        guard abs(current.x - placed.x) < 1, abs(current.y - placed.y) < 1 else { return .stop }
        guard let wanted, abs(wanted.x - current.x) >= 1 || abs(wanted.y - current.y) >= 1 else { return .stay }
        return .move(CGPoint(x: wanted.x.rounded(), y: wanted.y.rounded()))
    }

    /// The panel's origin for a panel of `panel`'s size: right of the window, else left of it,
    /// else under it at its right edge, each only where the panel fits whole on the visible part
    /// of the screen; otherwise the visible part's bottom-right corner.
    public static func origin(panel: CGSize, settings: CGRect?, visible: CGRect) -> CGPoint {
        let corner = CGPoint(x: visible.maxX - margin - panel.width, y: visible.minY + margin)
        guard let settings else { return corner }
        let middle = min(max(settings.midY - panel.height / 2, visible.minY), visible.maxY - panel.height)
        let right = settings.maxX + gap
        if right + panel.width <= visible.maxX {
            return CGPoint(x: right, y: middle)
        }
        let left = settings.minX - gap - panel.width
        if left >= visible.minX {
            return CGPoint(x: left, y: middle)
        }
        let below = settings.minY - gap - panel.height
        if below >= visible.minY {
            let x = min(max(settings.maxX - panel.width, visible.minX), visible.maxX - panel.width)
            return CGPoint(x: x, y: below)
        }
        return corner
    }

    /// The frontmost ordinary window of the given processes in a window list as
    /// `CGWindowListCopyWindowInfo` returns it, front to back, in AppKit's coordinates: one that
    /// shows, is at least `smallest`, and lies at least partly on one of `screens`. Its bounds,
    /// owner, layer and opacity are listed without any permission; only a window's title needs
    /// Screen Recording, and this reads none.
    public static func frontWindow(in list: [[String: Any]], owners: Set<pid_t>, primaryHeight: CGFloat, screens: [CGRect]) -> CGRect? {
        for info in list {
            guard let owner = info[kCGWindowOwnerPID as String] as? pid_t, owners.contains(owner),
                  (info[kCGWindowLayer as String] as? Int) == 0,
                  (info[kCGWindowAlpha as String] as? Double ?? 1) > 0,
                  let bounds = info[kCGWindowBounds as String] as? NSDictionary,
                  let frame = CGRect(dictionaryRepresentation: bounds as CFDictionary),
                  frame.width >= smallest.width, frame.height >= smallest.height
            else { continue }
            // The window list measures from the top of the primary screen, AppKit from its
            // bottom.
            let window = CGRect(x: frame.minX, y: primaryHeight - frame.maxY, width: frame.width, height: frame.height)
            guard holding(window, screens: screens) != nil else { continue }
            return window
        }
        return nil
    }

    /// The index of the screen in `screens` that holds most of `frame`, or nil when none holds
    /// any of it.
    public static func holding(_ frame: CGRect, screens: [CGRect]) -> Int? {
        var best: (index: Int, area: CGFloat)?
        for (index, screen) in screens.enumerated() {
            let held = area(screen.intersection(frame))
            if held > 0, held > (best?.area ?? 0) {
                best = (index, held)
            }
        }
        return best?.index
    }

    /// System Settings' frontmost window on the screen now, or nil while it has none.
    @MainActor
    static func settingsWindow() -> CGRect? {
        let owners = Set(NSRunningApplication.runningApplications(withBundleIdentifier: settingsApp).map(\.processIdentifier))
        guard !owners.isEmpty,
              let list = CGWindowListCopyWindowInfo([.optionOnScreenOnly, .excludeDesktopElements], kCGNullWindowID) as? [[String: Any]],
              let primary = NSScreen.screens.first
        else { return nil }
        return frontWindow(in: list, owners: owners, primaryHeight: primary.frame.height, screens: NSScreen.screens.map(\.frame))
    }

    /// The visible part of the screen that holds most of `frame`, or, with no frame or none on a
    /// screen, of `fallback`, the screen of the window whose press opened the panel, or of the
    /// main screen.
    @MainActor
    static func visibleFrame(for frame: CGRect?, fallback: NSScreen?) -> CGRect {
        let screens = NSScreen.screens
        let index = frame.flatMap { holding($0, screens: screens.map(\.frame)) }
        return (index.map { screens[$0] } ?? fallback ?? NSScreen.main ?? screens.first)?.visibleFrame ?? .zero
    }

    private static func area(_ rect: CGRect) -> CGFloat {
        rect.isNull ? 0 : rect.width * rect.height
    }
}

/// The panel's content (the canvas's "Setup Disk Access Helper"): the app's icon to drag, the
/// core's instruction over what it does, and the close button, on a white card.
public struct DiskAccessHelperContent: View {
    let helper: DiskAccessHelperView
    let icon: NSImage
    let item: URL
    @ObservedObject var store: ShellStore

    public static let width: CGFloat = 360
    static let iconSide: CGFloat = 44
    static let closeSide: CGFloat = 20

    public init(helper: DiskAccessHelperView, icon: NSImage, item: URL, store: ShellStore) {
        self.helper = helper
        self.icon = icon
        self.item = item
        self.store = store
    }

    /// What a screen reader hears for the icon: its name, then what to do with it.
    public static func iconSpeech(_ helper: DiskAccessHelperView) -> (label: String, hint: String) {
        (helper.itemLabel, helper.title)
    }

    public var body: some View {
        let shape = RoundedRectangle(cornerRadius: Theme.Radius.window)
        let speech = Self.iconSpeech(helper)
        HStack(alignment: .center, spacing: Theme.Space.l) {
            DiskAccessDragSource(icon: icon, item: item)
                .frame(width: Self.iconSide, height: Self.iconSide)
                .help(helper.title)
                .accessibilityElement()
                .accessibilityLabel(speech.label)
                .accessibilityHint(speech.hint)
            VStack(alignment: .leading, spacing: Theme.Space.xxs) {
                Text(helper.title)
                    .font(Theme.Tier.body.weight(.semibold))
                    .foregroundStyle(Theme.ink)
                    .panelLeading(13, weight: .semibold)
                Text(helper.line)
                    .panelSupporting()
            }
            .fixedSize(horizontal: false, vertical: true)
            .frame(maxWidth: .infinity, alignment: .leading)
            .accessibilityElement(children: .combine)
            Button {
                store.send(helper.close)
            } label: {
                EngineGlyphView(glyph: .close, size: 16, color: Theme.secondary)
                    .frame(width: Self.closeSide, height: Self.closeSide)
                    .contentShape(Rectangle())
            }
            .buttonStyle(.wholeLabel)
            .help(helper.closeLabel)
            .accessibilityLabel(helper.closeLabel)
        }
        // The canvas draws the hairline inside the card's padding box.
        .padding(.horizontal, Theme.Space.xl + LineBox.border)
        .padding(.vertical, 14 + LineBox.border)
        .frame(width: Self.width)
        .background(Theme.pane, in: shape)
        .overlay(shape.strokeBorder(Theme.rule))
        .accessibilityElement(children: .contain)
    }
}

/// The icon as AppKit's drag source, so the drag carries the bundle's file as Finder's does and
/// starts on the first click in a panel that never becomes key.
struct DiskAccessDragSource: NSViewRepresentable {
    let icon: NSImage
    let item: URL

    func makeNSView(context: Context) -> DragSourceView {
        let view = DragSourceView()
        view.imageScaling = .scaleProportionallyUpOrDown
        view.isEditable = false
        view.setAccessibilityElement(false)
        update(view)
        return view
    }

    func updateNSView(_ view: DragSourceView, context: Context) {
        update(view)
    }

    private func update(_ view: DragSourceView) {
        view.image = icon
        view.item = item
    }
}

final class DragSourceView: NSImageView, NSDraggingSource {
    var item: URL?

    override func acceptsFirstMouse(for event: NSEvent?) -> Bool { true }

    // The drag starts on the first move with the button down; the image view's own handling
    // would take the click as the start of an edit.
    override func mouseDown(with event: NSEvent) {}

    override func mouseDragged(with event: NSEvent) {
        guard let item, let image else { return }
        let dragged = NSDraggingItem(pasteboardWriter: DiskAccessDrag.writer(for: item))
        dragged.setDraggingFrame(bounds, contents: image)
        beginDraggingSession(with: [dragged], event: event, source: self)
    }

    func draggingSession(_ session: NSDraggingSession, sourceOperationMaskFor context: NSDraggingContext) -> NSDragOperation {
        DiskAccessDrag.operations(outside: context == .outsideApplication)
    }
}

/// Shows and closes the panel; the store tells it what the state holds.
@MainActor
public protocol DiskAccessPanelPresenting: AnyObject {
    func show(_ helper: DiskAccessHelperView, store: ShellStore)
    func close()
}

/// Follows the state's panel: shows it when it appears or its words change, and closes it when
/// the core takes it out, after the grant or the close button.
struct DiskAccessFollower {
    private(set) var shown: DiskAccessHelperView?

    @MainActor
    mutating func follow(_ helper: DiskAccessHelperView?, presenter: DiskAccessPanelPresenting, store: ShellStore) {
        defer { shown = helper }
        if let helper {
            if helper != shown {
                presenter.show(helper, store: store)
            }
        } else if shown != nil {
            presenter.close()
        }
    }
}

/// The panel on the screen: borderless and non-activating, floating over System Settings on
/// every space, never key or main, so the person's clicks and keys stay with System Settings.
@MainActor
public final class SystemDiskAccessPanel: DiskAccessPanelPresenting {
    private var panel: HelperPanel?
    private var host: FirstMouseHostingView<DiskAccessHelperContent>?
    private var placing: Task<Void, Never>?

    public init() {}

    public func show(_ helper: DiskAccessHelperView, store: ShellStore) {
        let item = DiskAccessDrag.appItem
        let content = DiskAccessHelperContent(
            helper: helper,
            icon: NSWorkspace.shared.icon(forFile: item.path),
            item: item,
            store: store
        )
        if let host {
            host.rootView = content
            return
        }
        let host = FirstMouseHostingView(rootView: content)
        let size = host.fittingSize
        host.frame = NSRect(origin: .zero, size: size)
        let panel = HelperPanel(
            contentRect: NSRect(origin: .zero, size: size),
            styleMask: [.borderless, .nonactivatingPanel],
            backing: .buffered,
            defer: false
        )
        panel.contentView = host
        panel.isFloatingPanel = true
        panel.level = .floating
        panel.hidesOnDeactivate = false
        panel.becomesKeyOnlyIfNeeded = true
        panel.isReleasedWhenClosed = false
        panel.isMovableByWindowBackground = true
        panel.backgroundColor = .clear
        panel.isOpaque = false
        panel.hasShadow = true
        panel.collectionBehavior = [.canJoinAllSpaces, .fullScreenAuxiliary]
        // Light, as the window keeps itself (`RootView`), so the platform's parts match the card.
        panel.appearance = NSAppearance(named: .aqua)
        // Grant's window, setup, holds the panel while System Settings' window can't be read.
        let fallback = store.actionWindow.flatMap { $0.isVisible ? $0.screen : nil }
        let settings = DiskAccessPlacement.settingsWindow()
        let visible = DiskAccessPlacement.visibleFrame(for: settings, fallback: fallback)
        panel.setFrameOrigin(DiskAccessPlacement.origin(panel: size, settings: settings, visible: visible).rounded)
        panel.orderFrontRegardless()
        panel.invalidateShadow()
        self.panel = panel
        self.host = host
        followSettings(panel, fallback: fallback)
    }

    public func close() {
        placing?.cancel()
        placing = nil
        panel?.orderOut(nil)
        panel = nil
        host = nil
    }

    /// System Settings opens its window after the panel when it wasn't running, seconds later on a
    /// busy Mac, and moves it as it opens the pane: look for the window while the panel shows and
    /// keep beside it (`DiskAccessPlacement.step(placed:current:wanted:)`), until the person moves
    /// the panel, which then stays where they put it.
    private func followSettings(_ panel: HelperPanel, fallback: NSScreen?) {
        placing?.cancel()
        placing = Task { @MainActor [weak panel] in
            var placed = panel?.frame.origin ?? .zero
            while !Task.isCancelled {
                try? await Task.sleep(nanoseconds: DiskAccessPlacement.interval)
                guard !Task.isCancelled, let panel else { return }
                let wanted = DiskAccessPlacement.settingsWindow().map { settings in
                    DiskAccessPlacement.origin(
                        panel: panel.frame.size,
                        settings: settings,
                        visible: DiskAccessPlacement.visibleFrame(for: settings, fallback: fallback)
                    )
                }
                switch DiskAccessPlacement.step(placed: placed, current: panel.frame.origin, wanted: wanted) {
                case .move(let origin):
                    panel.setFrameOrigin(origin)
                    placed = panel.frame.origin
                case .stay:
                    continue
                case .stop:
                    return
                }
            }
        }
    }
}

private extension CGPoint {
    var rounded: CGPoint { CGPoint(x: x.rounded(), y: y.rounded()) }
}

/// A panel that is never key or main, so it takes no focus from System Settings.
final class HelperPanel: NSPanel {
    override var canBecomeKey: Bool { false }
    override var canBecomeMain: Bool { false }
}

/// A hosting view whose first click acts, since the panel is never key.
final class FirstMouseHostingView<Content: View>: NSHostingView<Content> {
    override func acceptsFirstMouse(for event: NSEvent?) -> Bool { true }
}

/// The panel's line boxes: its lines set at one and a half times their size, the design's normal
/// leading, as the panel was drawn beside setup's permissions.
enum PanelMetrics {
    /// The design's normal line height, as a multiple of the size.
    static let normal: CGFloat = 1.5

    struct Face: Hashable {
        let size: CGFloat
        let weight: Font.Weight
    }

    /// The height SwiftUI gives one line of Inter at a size and weight, measured once:
    /// the text system rounds each line to whole points, so a line stands taller than the font's
    /// ascender and descender, and a line height counted from those would put a point too many
    /// into every line.
    @MainActor
    static func line(_ size: CGFloat, weight: Font.Weight) -> CGFloat {
        let face = Face(size: size, weight: weight)
        if let measured = lines[face] {
            return measured
        }
        let text = Text("Ag").font(EngineFont.font(size, weight)).fixedSize()
        let measured = NSHostingView(rootView: text).fittingSize.height
        lines[face] = measured
        return measured
    }

    @MainActor private static var lines: [Face: CGFloat] = [:]
}

extension View {
    /// Text at `multiple` times its size, the design's normal leading unless another is named:
    /// the space over SwiftUI's own line goes between its lines and, split in half, above and
    /// below it, as the design's line boxes place it.
    @MainActor
    func panelLeading(_ size: CGFloat, weight: Font.Weight = .regular, multiple: CGFloat = PanelMetrics.normal) -> some View {
        let extra = max(0, size * multiple - PanelMetrics.line(size, weight: weight))
        return lineSpacing(extra)
            .padding(.vertical, extra / 2)
    }

    /// Supporting text, 12 in the secondary ink at the relaxed leading.
    @MainActor
    func panelSupporting() -> some View {
        font(Theme.Tier.small)
            .foregroundStyle(Theme.secondary)
            .panelLeading(12, multiple: Theme.Leading.relaxed)
    }
}
