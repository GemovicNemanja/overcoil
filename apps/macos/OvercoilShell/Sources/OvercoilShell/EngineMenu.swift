// The engine app's menu bar icon and the menu it opens (spec/design/core-screens.md, the menu bar
// icon and the menu; the canvas's "Menu Bar Menu", "Menu Bar Icon Idle", "Running", "Needs You",
// "Running Option C Flowing Coil" and "Menu Row Schedules Paused"). The menu draws the core's
// `MenuView` and decides nothing:
// every row sends the action the core put on it, and the core answers with a window, a page of
// the decision window or the settings file opened, closing the menu when the row opened
// something (`EngineMenuPanel`), once the window it opened has come forward. Its colors follow the appearance it is drawn in, which the settings file's
// `appearance` sets for the app. It is the app's one glass surface (`EngineGlass`).

import AppKit
import OvercoilCore
import os
import SwiftUI

// MARK: The icon

/// The menu bar icon: the Overcoil glyph, the spring as one line, 16 square, with the attention
/// badge at its upper right while anything waits. While any run is past its boundary the coil
/// flows: drawn at 30% with a solid segment a third of its length travelling along it, one loop
/// every 1.8 seconds, which `EngineIconFollower` turns frame by frame; where nothing moves, the
/// segment stands at a third of the way along. The icon carries no number, and keeps one size
/// in every state, the coil at its middle and the badge off it. One template image, so macOS
/// tints it with the menu bar; the coil's 30% is the image's alpha.
public enum EngineIconImage {
    /// The glyph's square.
    static let glyph: CGFloat = 16
    /// The badge's square, its ring included, and how far it reaches past the glyph's end and
    /// above its top.
    static let badge: CGFloat = 8
    static let badgeReach = CGSize(width: 1, height: 2)
    /// The image's size in every state: the glyph with the badge's reach kept on both sides, so
    /// the glyph sits at the image's middle. macOS centres the whole image in the menu bar's
    /// highlight, so room kept only on the badge's side would put the coil left of and below it.
    static let size = NSSize(width: glyph + 2 * badgeReach.width, height: glyph + 2 * badgeReach.height)
    /// Where the glyph's square sits in the flipped image: in from its left and top by the
    /// badge's reach, the image's middle.
    static let glyphOrigin = CGPoint(x: badgeReach.width, y: badgeReach.height)
    /// The badge's square, its ring included, in the flipped image: at the glyph's upper right,
    /// reaching `badgeReach` past its end and above its top, at the image's top right corner.
    static let badgeRect = NSRect(
        x: glyphOrigin.x + glyph + badgeReach.width - badge,
        y: glyphOrigin.y - badgeReach.height,
        width: badge,
        height: badge
    )
    /// How strongly the flowing coil is drawn under its segment.
    static let dim: CGFloat = 0.3
    /// The segment's length, as a share of the coil's: the canvas's dash of 34 on a path of 100.
    static let segment: CGFloat = 0.34
    /// One loop of the segment along the coil, linear, in seconds.
    static let loop: TimeInterval = 1.8
    /// How many times a second the flow turns to its next frame.
    static let framesPerSecond: Double = 30
    /// The frames one loop is drawn in.
    static let frameCount = Int((loop * framesPerSecond).rounded())
    /// How long each frame stays up.
    static let frameInterval: TimeInterval = loop / Double(frameCount)
    /// The pixel densities every image carries a bitmap for, each drawn ahead at its own: the
    /// menu bar draws the one its display has, never a bitmap scaled from another density, and
    /// a frame costs nothing to draw while the coil flows.
    static let scales: [CGFloat] = [1, 2]
    /// Where the segment starts while nothing moves (Reduce Motion, the label SwiftUI draws and
    /// the canvas's tile), as a share of the coil's length: the "Menu Bar Icon Running"
    /// artboard's dash offset of -33 on a path of 100.
    static let stillPhase: CGFloat = 0.33

    /// What changes the icon's image: its label is words for a screen reader and draws nothing.
    struct Marks: Hashable {
        let running: Bool
        let needsYou: Bool

        init(_ icon: MenuIconView) {
            self.init(running: icon.running, needsYou: icon.needsYou)
        }

        init(running: Bool, needsYou: Bool) {
            self.running = running
            self.needsYou = needsYou
        }

        var icon: MenuIconView {
            MenuIconView(running: running, needsYou: needsYou, label: "")
        }
    }

    /// The still image of each pair of marks, made once, so the same marks always get the same
    /// image.
    private static let stills: [Marks: NSImage] = Dictionary(uniqueKeysWithValues: [false, true].flatMap { running in
        [false, true].map { needsYou in
            let marks = Marks(running: running, needsYou: needsYou)
            return (marks, image(marks.icon, phase: running ? stillPhase : nil))
        }
    })
    /// One loop of frames without the badge and with it, each made once, when the coil first
    /// flows that way, so a change of what the icon says never redraws a loop mid-flow.
    private static let flowing = loopFrames(needsYou: false)
    private static let flowingBadged = loopFrames(needsYou: true)

    /// The icon's image where nothing moves: the solid coil while nothing runs, the still frame
    /// while anything does, with the badge while anything waits. The same image every time for
    /// the same marks.
    public static func image(_ icon: MenuIconView) -> NSImage {
        stills[Marks(icon)] ?? image(icon, phase: icon.running ? stillPhase : nil)
    }

    /// One image of the icon: with `phase`, the flowing coil with its segment starting that share
    /// of the way along the coil (the canvas's dash offset of -100 times it), and without, the
    /// solid coil. A template image of a bitmap at each of `scales`.
    static func image(_ icon: MenuIconView, phase: CGFloat?) -> NSImage {
        let drawing = NSImage(size: size, flipped: true) { _ in
            draw(at: glyphOrigin, phase: phase)
            if icon.needsYou {
                // At the glyph's upper right, ringed by 1 of the menu bar's own color, which
                // shows through a cleared band.
                let dot = badgeRect
                NSGraphicsContext.current?.compositingOperation = .clear
                NSBezierPath(ovalIn: dot).fill()
                NSGraphicsContext.current?.compositingOperation = .sourceOver
                NSColor.black.setFill()
                NSBezierPath(ovalIn: dot.insetBy(dx: 1, dy: 1)).fill()
            }
            return true
        }
        let image = NSImage(size: size)
        for scale in scales {
            guard let rep = NSBitmapImageRep(
                bitmapDataPlanes: nil, pixelsWide: Int(size.width * scale), pixelsHigh: Int(size.height * scale),
                bitsPerSample: 8, samplesPerPixel: 4, hasAlpha: true, isPlanar: false,
                colorSpaceName: .deviceRGB, bytesPerRow: 0, bitsPerPixel: 0
            ) else { continue }
            rep.size = size
            NSGraphicsContext.saveGraphicsState()
            NSGraphicsContext.current = NSGraphicsContext(bitmapImageRep: rep)
            drawing.draw(in: NSRect(origin: .zero, size: size))
            NSGraphicsContext.restoreGraphicsState()
            image.addRepresentation(rep)
        }
        // Without a bitmap, the drawing itself, which draws at whatever density it is asked for.
        let made = image.representations.isEmpty ? drawing : image
        made.isTemplate = true
        return made
    }

    /// The flowing icon's frames, one loop of them in order, frame `n` at phase `n / frameCount`.
    static func frames(_ icon: MenuIconView) -> [NSImage] {
        icon.needsYou ? flowingBadged : flowing
    }

    private static func loopFrames(needsYou: Bool) -> [NSImage] {
        let icon = Marks(running: true, needsYou: needsYou).icon
        return (0..<frameCount).map { image(icon, phase: CGFloat($0) / CGFloat(frameCount)) }
    }

    /// How far ahead of its frame's start a tick already counts as that frame, as a share of a
    /// frame. A display's ticks keep a steady phase against the loop, counted from its first
    /// tick: at 60 Hz two a frame, landing an eighth and five eighths of the way through it, and
    /// at 120 Hz four, at its odd eighths. None falls on a frame's boundary, where a millisecond's
    /// jitter would choose between two frames and hold one for one tick and the next for three.
    static let tickLead: Double = 0.125

    /// The frame of the loop due `elapsed` seconds after its first: the one under way, counted
    /// from `tickLead` of a frame ahead, so each frame stays up for the same number of a steady
    /// display's ticks, a tick a little early for its frame still puts that frame, and a tick
    /// that comes late puts the frame then due, skipping the ones it missed.
    static func frameIndex(elapsed: TimeInterval) -> Int {
        let turns = max(0, elapsed) / frameInterval + tickLead
        return Int(turns.rounded(.down)) % frameCount
    }

    /// The shares of the coil's length the segment covers when it starts at `phase`: one piece,
    /// or two where it runs past the coil's end and on from its start, as a dash does on a path
    /// of 100.
    static func pieces(phase: CGFloat) -> [ClosedRange<CGFloat>] {
        let start = phase - phase.rounded(.down)
        let end = start + segment
        guard end > 1 else { return [start...end] }
        return [start...1, 0...(end - 1)]
    }

    /// What is stroked for the coil on its 24 point grid, each path with its strength: the
    /// glyph's parts alone without `phase`; with it, the parts at `dim` under the segment's
    /// pieces at full strength.
    static func strokes(phase: CGFloat?) -> [(path: Path, lineWidth: CGFloat, alpha: CGFloat)] {
        EngineGlyph.overcoil.parts.flatMap { part -> [(path: Path, lineWidth: CGFloat, alpha: CGFloat)] in
            let path = GlyphPath.parse(part.data)
            guard let phase else { return [(path, part.lineWidth, 1)] }
            return [(path, part.lineWidth, dim)]
                + pieces(phase: phase).map { (path.trimmedPath(from: $0.lowerBound, to: $0.upperBound), part.lineWidth, 1) }
        }
    }

    /// The coil stroked in black on its 24 point grid scaled to 16, flowing at `phase` when it
    /// has one.
    static func draw(at origin: CGPoint, phase: CGFloat? = nil) {
        guard let context = NSGraphicsContext.current?.cgContext else { return }
        let scale = glyph / 24
        context.saveGState()
        context.translateBy(x: origin.x, y: origin.y)
        context.scaleBy(x: scale, y: scale)
        context.setLineCap(.round)
        context.setLineJoin(.round)
        for stroke in strokes(phase: phase) {
            context.setStrokeColor(NSColor.black.withAlphaComponent(stroke.alpha).cgColor)
            context.setLineWidth(stroke.lineWidth)
            context.addPath(stroke.path.cgPath)
            context.strokePath()
        }
        context.restoreGState()
    }
}

/// The coil as a view, in one color: solid without `phase`, flowing at it with.
struct EngineCoilView: View {
    var phase: CGFloat?
    let color: Color

    var body: some View {
        Canvas { context, canvasSize in
            let scale = canvasSize.width / 24
            let transform = CGAffineTransform(scaleX: scale, y: scale)
            for stroke in EngineIconImage.strokes(phase: phase) {
                context.stroke(
                    stroke.path.applying(transform),
                    with: .color(color.opacity(stroke.alpha)),
                    style: StrokeStyle(lineWidth: stroke.lineWidth * scale, lineCap: .round, lineJoin: .round)
                )
            }
        }
        .frame(width: EngineIconImage.glyph, height: EngineIconImage.glyph)
        .accessibilityHidden(true)
    }
}

/// The icon's label in the menu bar: the image, announced with the core's words. With the
/// store's `EngineIconFollower` it draws the image the follower holds for the icon, the frame
/// the flow is at while the coil flows, and without one the icon's still image.
///
/// The label is the only thing that puts an image on the status item's button. The menu bar
/// extra puts the label's image there again on every snapshot the store publishes, and each
/// time AppKit redraws the copies of the button the menu bar shows, which it does a moment after
/// every change to the button: it lends the button each copy's appearance to draw it, and
/// SwiftUI, which observes the button's `effectiveAppearance`, answers with the label's image.
/// An image anything else put there would last only until then, so the menu bar would show it
/// and the label's in turn.
public struct EngineIconLabel: View, Equatable {
    let icon: MenuIconView
    let follower: EngineIconFollower?

    /// The label for `icon`, drawing the flow of `store`'s follower when it has one.
    public init(icon: MenuIconView, store: ShellStore? = nil) {
        self.init(icon: icon, follower: store?.statusIcon)
    }

    init(icon: MenuIconView, follower: EngineIconFollower?) {
        self.icon = icon
        self.follower = follower
    }

    public static func == (lhs: EngineIconLabel, rhs: EngineIconLabel) -> Bool {
        lhs.icon == rhs.icon && lhs.follower === rhs.follower
    }

    public var body: some View {
        if let follower {
            EngineFollowedIcon(icon: icon, follower: follower)
        } else {
            Image(nsImage: EngineIconImage.image(icon))
                .accessibilityLabel(icon.label)
        }
    }
}

/// The label drawing what its follower holds for the icon, drawn again each time the follower
/// moves on to another image.
struct EngineFollowedIcon: View {
    let icon: MenuIconView
    @ObservedObject var follower: EngineIconFollower

    var body: some View {
        Image(nsImage: follower.image(for: icon))
            .accessibilityLabel(icon.label)
    }
}

/// What holds the icon in the menu bar: the status item's button, or a stand-in in a test. The
/// follower puts only the words for a screen reader there; the image is the label's.
@MainActor
protocol EngineIconHolding: AnyObject {
    func accessibilityLabel() -> String?
    func setAccessibilityLabel(_ accessibilityLabel: String?)
}

extension NSButton: EngineIconHolding {}

/// Holds the image the menu bar icon shows for the current snapshot's icon, which
/// `EngineIconLabel` draws: the icon's still image, or while the coil flows the frame it is at.
/// The store hands it every snapshot's icon and again on each turn of its timer, and it
/// publishes a new image only when the image changes, so the menu bar extra puts the label's
/// image on the status item's button only for a new frame or a new icon, and whenever it puts
/// it there of its own accord, puts the frame the flow is at.
///
/// While anything runs, and the Mac's Reduce Motion is off, it owns the coil's flow: the display
/// link ticks about `EngineIconImage.framesPerSecond` times a second, and each tick takes the
/// frame due when it reaches the screen, counted from the flow's first tick, so the loop keeps
/// its period and the frames come in order, each once on a steady tick. An icon handed between
/// ticks, as each new snapshot's is, keeps the frame the flow is at and the count it follows.
/// The link stops once nothing runs, Reduce Motion is on or the icon leaves the menu bar, so an
/// idle app does no work per frame.
@MainActor
final class EngineIconFollower: ObservableObject {
    /// The buttons whose words for a screen reader it keeps on the icon's: the app's status
    /// items' by default.
    private let holders: @MainActor () -> [EngineIconHolding]
    private let ticker: EngineTicking
    /// Whether the Mac asks for less motion, read each time the icon is followed or turned.
    private let reducesMotion: () -> Bool
    /// The icon last followed.
    private(set) var icon: MenuIconView?
    /// The image the label draws for the icon: its still image, or the frame the flow is at.
    @Published private(set) var image: NSImage?
    /// The frame of the loop the flow is at.
    private(set) var frame = 0
    /// When the loop's first frame was due, on the ticker's clock: set by the flow's first tick.
    private(set) var loopStarted: TimeInterval?

    init(
        holders: @escaping @MainActor () -> [EngineIconHolding] = { EngineMenuPanel.statusItems().compactMap(\.button) },
        ticker: EngineTicking? = nil,
        reducesMotion: @escaping () -> Bool = { NSWorkspace.shared.accessibilityDisplayShouldReduceMotion }
    ) {
        self.holders = holders
        // The display link is the main actor's, so it is made here rather than as a default argument.
        self.ticker = ticker ?? EngineDisplayLink()
        self.reducesMotion = reducesMotion
    }

    /// Whether the coil is flowing: the ticker turns its frames.
    var isFlowing: Bool { ticker.isRunning }

    /// The image the label draws for `icon`: the one held for it, or, for an icon with other
    /// marks than the one last followed, as before the first snapshot reaches the follower, that
    /// icon's still image.
    func image(for icon: MenuIconView) -> NSImage {
        guard let followed = self.icon, let image,
              EngineIconImage.Marks(followed) == EngineIconImage.Marks(icon)
        else { return EngineIconImage.image(icon) }
        return image
    }

    /// Holds `icon`'s image, or the frame its flow is at, and puts its label on every holder
    /// saying another. Without an icon the menu bar extra is out of the menu bar, nothing is
    /// drawn and the flow stops.
    func follow(_ icon: MenuIconView?) {
        guard let icon else {
            stopFlowing()
            self.icon = nil
            hold(nil)
            return
        }
        self.icon = icon
        if icon.running, !reducesMotion() {
            if !ticker.isRunning {
                frame = 0
                loopStarted = nil
                ticker.start(rate: EngineIconImage.framesPerSecond) { [weak self] time in self?.turn(at: time) }
            }
            hold(EngineIconImage.frames(icon)[frame])
        } else {
            stopFlowing()
            hold(EngineIconImage.image(icon))
        }
        put(label: icon.label)
    }

    /// One tick of the flow: the frame due at `time`, or the still image once Reduce Motion is on.
    func turn(at time: TimeInterval) {
        guard let icon else {
            stopFlowing()
            return
        }
        // The first tick holds the frame the flow is at and counts the loop on from it.
        let started = loopStarted ?? time - Double(frame) * EngineIconImage.frameInterval
        loopStarted = started
        frame = EngineIconImage.frameIndex(elapsed: time - started)
        follow(icon)
    }

    private func stopFlowing() {
        ticker.stop()
        frame = 0
        loopStarted = nil
    }

    /// Publishes `next` only when it is another image: each publication has the menu bar extra
    /// put the label's image on the button, and AppKit redraw the menu bar's copies of it.
    private func hold(_ next: NSImage?) {
        if image !== next {
            image = next
        }
    }

    /// Puts the label on every holder saying another.
    private func put(label: String) {
        for holder in holders() where holder.accessibilityLabel() != label {
            holder.setAccessibilityLabel(label)
        }
    }
}

/// The icon as the canvas draws it for review, on its 56 by 32 tile of the surface: the coil in
/// the ink, flowing as its still frame while anything runs, with the badge on it, ringed in the
/// tile's own fill.
struct EngineIconTile: View {
    let icon: MenuIconView

    var body: some View {
        EnginePaletteReader { palette in
            ZStack(alignment: .topTrailing) {
                EngineCoilView(phase: icon.running ? EngineIconImage.stillPhase : nil, color: palette.ink)
                if icon.needsYou {
                    Circle()
                        .fill(palette.warn)
                        .overlay(Circle().strokeBorder(palette.surface, lineWidth: 1))
                        .frame(width: EngineIconImage.badge, height: EngineIconImage.badge)
                        .offset(x: EngineIconImage.badgeReach.width, y: -EngineIconImage.badgeReach.height)
                }
            }
            .frame(width: 56, height: 32)
            .background(palette.surface)
            .accessibilityElement(children: .ignore)
            .accessibilityLabel(icon.label)
        }
    }
}

// MARK: The menu

/// The menu: 368 wide in glass (`engineGlassMenu`) and no taller than the screen less its margins,
/// its head over a rule, then Running, Needs you and Recent, each a list of its own that scrolls
/// past a few rows (`EngineMenuSections`), and the rows that open the windows, switch the
/// appearance, open the settings file and quit, each section under a rule but the one the head's
/// rule opens. The arrow keys move between rows and Return presses the focused one;
/// the menu opens with no row focused, whatever was focused when it last closed.
public struct EngineMenuScreen: View {
    let menu: MenuView
    @ObservedObject var store: ShellStore
    /// The visible frames of the screens the menu bounds itself by, or nil for every screen the
    /// Mac has, read each time the menu is laid out. A test gives its own, so the menu it draws
    /// is the same on any Mac.
    let screens: [CGRect]?
    /// Tells the core each time the panel comes on the screen or leaves it, or a test instead.
    let tellsOnScreen: (Bool) -> Void
    @Environment(\.colorScheme) private var scheme
    /// The row keyboard focus is on, by its key.
    @FocusState private var focused: String?
    /// Whether the menu's panel shows, so its motion runs: false until the panel is on the screen
    /// and again once it closes, when a new snapshot's changes are made at once
    /// (`EngineMenuOpenings`).
    @SwiftUI.State private var showing = false
    /// How many times the panel has left the screen. The menu is built anew each time, so a
    /// motion that was under way as the panel closed, of which SwiftUI runs no further frame, is
    /// dropped and its rows stand where a menu laid out fresh puts them.
    @SwiftUI.State private var closings = 0
    /// The heights of each section's rows, which their layouts share.
    @SwiftUI.State private var heights = EngineMenuSection.allCases.reduce(into: [:]) { $0[$1] = EngineRowHeights() }

    public init(menu: MenuView, store: ShellStore) {
        self.init(menu: menu, store: store, screens: nil)
    }

    init(menu: MenuView, store: ShellStore, screens: [CGRect]?, tellsOnScreen: ((Bool) -> Void)? = nil) {
        self.menu = menu
        self.store = store
        self.screens = screens
        self.tellsOnScreen = tellsOnScreen ?? { shows in
            store.inOrder { await $0.perform(.menuOnScreen(shows: shows)) }
        }
    }

    var palette: EnginePalette { .of(scheme) }

    public var body: some View {
        let tallest = EngineWindowPlacement.menuTallest(screens: screens ?? NSScreen.screens.map(\.visibleFrame))
        EngineMenuStack(tallest: tallest) {
            head
            if !shownSections.isEmpty {
                sections
            }
            footer
        }
        .id(closings)
        .engineCanvas(width: EngineMetrics.menuWidth)
        .environment(\.engineTallest, tallest)
        .environment(\.engineShowing, showing)
        .engineGlassMenu(palette)
        // A running row's Stop shows its help inside the menu, as a window's controls do.
        .engineTooltipHost()
        .onKeyPress(.downArrow) { move(by: 1) }
        .onKeyPress(.upArrow) { move(by: -1) }
        .onKeyPress(.return) { pressFocused() }
        .background(EngineMenuOpenings(ended: { focused = nil }, showing: shows))
    }

    /// Takes the panel's word on whether it shows, building the menu anew as it leaves the
    /// screen.
    func shows(_ now: Bool) {
        if showing, !now { closings += 1 }
        if showing != now { tellsOnScreen(now) }
        showing = now
    }

    // MARK: Keyboard

    /// Every row's key and its action, in the order they are drawn.
    var rows: [(key: String, action: Action)] {
        var rows: [(key: String, action: Action)] = []
        for row in menu.running { rows.append(("running-\(row.runId)", row.open)) }
        if let button = menu.notifications?.button { rows.append((Self.notificationsKey, button.action)) }
        for row in menu.needsYou { rows.append((Self.needsKey(row), row.open)) }
        for row in menu.recent { rows.append(("recent-\(row.runId)", row.open)) }
        for (key, item) in itemRows { rows.append((key, item.action)) }
        return rows
    }

    var itemRows: [(String, MenuItemRowView)] {
        [("commands", menu.commands), ("secrets", menu.secrets), ("connections", menu.connections),
         ("schedules", menu.schedules)]
            + [("settings", menu.openSettings), ("quit", menu.quit)]
    }

    /// The notifications row's key, which it answers to only while it has its button.
    static let notificationsKey = "notifications"

    /// A Needs you row's key, by the page it opens, so a row keeps it while others come and go.
    static func needsKey(_ row: WaitingPageView) -> String {
        "needs-\(String(describing: row.page))"
    }

    /// What the sections' rows are, by their keys: a row that joins or leaves animates on `list`.
    struct Rows: Equatable {
        let notifications: Bool
        let needsYou: [DecisionPage]
        let running: [String]
        let recent: [String]
    }

    var shownRows: Rows {
        Rows(notifications: menu.notifications != nil, needsYou: menu.needsYou.map(\.page), running: menu.running.map(\.runId), recent: menu.recent.map(\.runId))
    }

    func move(by step: Int) -> KeyPress.Result {
        guard let next = Self.next(from: focused, by: step, in: rows.map(\.key)) else { return .ignored }
        focused = next
        return .handled
    }

    /// The row an arrow key reaches from `key`: the next in the order shown, whatever its section,
    /// staying at the first and the last; from none, the first going down and the last going up.
    static func next(from key: String?, by step: Int, in keys: [String]) -> String? {
        guard !keys.isEmpty else { return nil }
        let index = key.flatMap { keys.firstIndex(of: $0) }
        return keys[index.map { min(max($0 + step, 0), keys.count - 1) } ?? (step > 0 ? 0 : keys.count - 1)]
    }

    func pressFocused() -> KeyPress.Result {
        guard let focused, let action = rows.first(where: { $0.key == focused })?.action else { return .ignored }
        store.send(action)
        return .handled
    }

    // MARK: Head

    var head: some View {
        VStack(alignment: .leading, spacing: 6) {
            EngineMenuBrandRow(title: menu.title, wordmark: menu.wordmark, chip: menu.chip, palette: palette)
            if let help = menu.chip?.help {
                Text(help)
                    .engineType(12, leading: EngineLeading.relaxed, color: palette.secondary)
                    .fixedSize(horizontal: false, vertical: true)
                    .engineTransition(.reveal)
            }
            // A copy run from outside the installed locations, which leaves the background item
            // alone, says so under the chip in the same words' style.
            if let note = menu.strayCopy {
                Text(note)
                    .engineType(12, leading: EngineLeading.relaxed, color: palette.secondary)
                    .fixedSize(horizontal: false, vertical: true)
            }
        }
        .padding(.horizontal, 16)
        .padding(.top, 14)
        .padding(.bottom, 12)
        .engineAnimates(.reveal, value: menu.chip)
        .ruled(.bottom, palette.edge)
    }

    // MARK: Sections

    /// The sections that hold anything, in the order they show.
    var shownSections: [EngineMenuSection] {
        [(EngineMenuSection.running, menu.running.isEmpty), (.needsYou, menu.needsYou.isEmpty && menu.notifications == nil), (.recent, menu.recent.isEmpty)]
            .filter { !$0.1 }.map(\.0)
    }

    /// Running, Needs you and Recent between the head and the foot rows, each with a list of its
    /// own. Only on a screen too low for a row of each do they scroll together as one list. A row
    /// the arrow keys reach scrolls into view in its list, and so does a question Stop opens.
    var sections: some View {
        ScrollViewReader { scroller in
            ViewThatFits(in: .vertical) {
                EngineMenuSections {
                    ForEach(shownSections, id: \.self) { section in
                        self.section(section, scrolls: true)
                            .engineTransition(.list)
                            .layoutValue(key: EngineMenuSectionList.self,
                                         value: EngineMenuSectionList.List(section: section, heights: rowHeights(section)))
                    }
                }
                .engineAnimates(.list, value: shownRows)
                EngineMenuList(tint: EngineGlassTokens.of(scheme).indicator) {
                    VStack(alignment: .leading, spacing: 0) {
                        ForEach(shownSections, id: \.self) { section in
                            self.section(section, scrolls: false).engineTransition(.list)
                        }
                    }
                    .engineAnimates(.list, value: shownRows)
                }
            }
            .onChange(of: focused) { _, key in
                if let key { scroller.scrollTo(key) }
            }
            .onChange(of: menu.running.first { $0.stopQuestion != nil }?.runId) { _, asked in
                if let asked { scroller.scrollTo(Self.questionKey(asked)) }
            }
        }
    }

    func rowHeights(_ section: EngineMenuSection) -> EngineRowHeights {
        heights[section] ?? EngineRowHeights()
    }

    static func questionKey(_ runId: String) -> String {
        "question-\(runId)"
    }

    /// A section: its label, which stays put, over its list, 8 above the one and below the other,
    /// under a rule unless it is the first. The rows are 8 in from the menu's edges and the list
    /// as wide as the menu, so its indicator stands between them and the edge.
    func section(_ section: EngineMenuSection, scrolls: Bool) -> some View {
        let spacing: CGFloat = section == .recent ? 0 : 2
        // The whole region measures its rows apart, so the lists' own heights stay theirs.
        let rows = EngineMenuRows(spacing: spacing, heights: scrolls ? rowHeights(section) : EngineRowHeights()) {
            switch section {
            case .running: running
            case .needsYou: needsYou
            case .recent: recent
            }
        }
        return VStack(alignment: .leading, spacing: spacing) {
            if let title = title(section) {
                listLabel(title).padding(.horizontal, 8)
            }
            if scrolls {
                EngineMenuList(tint: EngineGlassTokens.of(scheme).indicator) { rows }
            } else {
                rows
            }
        }
        .engineAnimates(.reveal, value: menu.running.map { $0.stopQuestion != nil })
        .padding(.vertical, 8)
        .ruled(.top, rule(after: shownSections.first != section))
    }

    func title(_ section: EngineMenuSection) -> String? {
        switch section {
        case .running: menu.runningLabel
        case .needsYou: menu.needsYouLabel
        case .recent: menu.recentLabel
        }
    }

    /// A section's label, 11 medium in the muted ink as the core words it, "Needs you · 2".
    func label(_ text: String) -> some View {
        Text(text)
            .engineType(11, .medium, color: palette.muted)
            .engineNumber(text)
            .accessibilityAddTraits(.isHeader)
    }

    /// A Needs you, Running or Recent label, 8 across, 4 above and 6 below inside its section's padding.
    func listLabel(_ text: String) -> some View {
        label(text)
            .padding(.horizontal, 8)
            .padding(.top, 4)
            .padding(.bottom, 6)
    }

    @ViewBuilder var needsYou: some View {
        if let notifications = menu.notifications {
            EngineNotificationsRow(row: notifications, key: Self.notificationsKey, focused: $focused, palette: palette) { store.send($0) }
                .padding(.horizontal, 8)
                .engineTransition(.list)
        }
        ForEach(menu.needsYou, id: \.page) { row in
            EngineMenuRow(key: Self.needsKey(row), focused: $focused, palette: palette, action: { store.send(row.open) }) {
                HStack(spacing: 12) {
                    EngineWaitingTile(icon: row.icon, palette: palette)
                    VStack(alignment: .leading, spacing: 0) {
                        Text(row.title).engineType(13, .medium, color: palette.ink)
                        if !row.words.isEmpty {
                            Text(row.words).engineType(12, color: palette.muted)
                        }
                    }
                    Spacer(minLength: 0)
                    EngineGlyphView(glyph: .chevronRight, size: 16, color: palette.muted)
                }
                .padding(8)
            }
            .padding(.horizontal, 8)
            .engineTransition(.list)
        }
    }

    /// Running: each run laid out as a Needs you row is, the spinner where its tile is, its command over the
    /// core's line, a flow's place among its steps or "Stopping" and its time so far. Stop, a button
    /// of its own over the row's, is centred on the whole row, its glyph under the other rows'
    /// chevrons; the question it asks sits under the row, 16 from the menu's edges.
    @ViewBuilder var running: some View {
        ForEach(menu.running, id: \.runId) { row in
            EngineMenuRow(key: "running-\(row.runId)", focused: $focused, palette: palette, action: { store.send(row.open) }) {
                HStack(spacing: 12) {
                    EngineRunningMark(palette: palette)
                    VStack(alignment: .leading, spacing: 0) {
                        Text(row.title).engineType(13, .medium, color: palette.ink)
                            .lineLimit(row.command == nil ? nil : 1)
                        // A run titled by its item has its command first in its line, cut short
                        // before the step and the time are.
                        HStack(spacing: 0) {
                            if let command = row.command {
                                Text(command).engineType(12, color: palette.muted).lineLimit(1)
                            }
                            if let line = row.line {
                                Text(line).monospacedDigit().engineType(12, color: palette.muted).engineStill()
                                    .fixedSize(horizontal: row.command != nil, vertical: false)
                                    .layoutPriority(1)
                            }
                        }
                    }
                    Spacer(minLength: 0)
                    if row.stop != nil {
                        Color.clear.frame(width: EngineIconButton.glyphSize, height: 1)
                    }
                }
                .padding(8)
                .accessibilityElement(children: .ignore)
                .accessibilityLabel(row.accessibilityLabel)
            }
            .engineTooltip(row.help)
            .overlay(alignment: .trailing) {
                if let stop = row.stop {
                    EngineIconButton(view: stop, palette: palette, bare: true) { store.send($0) }
                        .padding(.trailing, Self.stopInset)
                }
            }
            .padding(.horizontal, 8)
            .engineTransition(.list)
            if let question = row.stopQuestion {
                EngineStopRunQuestion(question: question, place: .menu, palette: palette) { store.send($0) }
                    .padding(.horizontal, 16)
                    .padding(.top, 4)
                    .padding(.bottom, 8)
                    .id(Self.questionKey(row.runId))
                    .engineTransition(.reveal)
                    .layoutValue(key: EngineBesideRows.self, value: true)
            }
        }
    }

    /// How far a running row's Stop is in from the row's end: its glyph, centred in it, ends 8 in,
    /// where a Needs you row's chevron does.
    static let stopInset: CGFloat = 8 - (EngineIconButton.side - EngineIconButton.glyphSize) / 2

    /// The rule over a section, which the head's own rule stands for when nothing comes between.
    func rule(after sections: Bool) -> Color? {
        sections ? palette.edge : nil
    }

    /// A Recent row's line: in the danger ink for a run that failed or didn't start, and in the
    /// muted ink otherwise.
    static func lineColor(_ tone: Tone, _ palette: EnginePalette) -> Color {
        tone == .failure ? palette.danger : palette.muted
    }

    @ViewBuilder var recent: some View {
        ForEach(menu.recent, id: \.runId) { row in
            EngineMenuRow(key: "recent-\(row.runId)", focused: $focused, palette: palette, action: { store.send(row.open) }) {
                HStack(spacing: 12) {
                    EngineOutcomeMark(tone: row.tone, palette: palette)
                    // The title and its line share the row: the title is cut short at its end
                    // while the line keeps its own width.
                    EngineSharedLine(spacing: 12) {
                        Text(row.title)
                            .engineType(13, color: palette.body)
                            .lineLimit(1)
                        EngineLine.text(row.line, size: 12, color: Self.lineColor(row.tone, palette), palette: palette)
                            .engineType(12, color: Self.lineColor(row.tone, palette))
                            .lineLimit(1)
                    }
                }
                .padding(.horizontal, 8)
                .padding(.vertical, 6)
                .accessibilityElement(children: .ignore)
                .accessibilityLabel([row.help, row.word, StatusLine.plain(row.line)].joined(separator: ", "))
            }
            .engineTooltip(row.help)
            .padding(.horizontal, 8)
            .engineTransition(.list)
        }
    }

    var footer: some View {
        VStack(alignment: .leading, spacing: 0) {
            item("commands", menu.commands, glyph: .list)
            item("secrets", menu.secrets, glyph: .key)
            item("connections", menu.connections, glyph: .link)
            item("schedules", menu.schedules, glyph: .recent)
            EngineAppearanceRow(appearance: menu.appearance, palette: palette, store: store)
            item("settings", menu.openSettings, glyph: .settings)
            item("quit", menu.quit, glyph: .logOut)
        }
        .padding(8)
        .ruled(.top, rule(after: !shownSections.isEmpty))
    }

    /// A foot row: 32 high, its 16 point glyph in the muted ink 10 before its label at 13 in the
    /// body ink, and its count, or its shortcut in a 24 point column, at 12 in the muted ink at
    /// its end. Settings answers its shortcut while the menu shows, as Quit's answers through the
    /// app's own menu.
    func item(_ key: String, _ item: MenuItemRowView, glyph: EngineGlyph) -> some View {
        EngineMenuRow(key: key, focused: $focused, palette: palette, shortcut: Self.keyEquivalent(key),
                      action: { store.send(item.action) }) {
            EngineMenuFootRow(label: item.label, detail: item.detail, shortcut: item.shortcut,
                              glyph: glyph, palette: palette)
        }
    }

    /// The key a foot row answers with Command held while the menu shows: the comma for Settings,
    /// macOS's key for an app's settings, and none for any other row.
    static func keyEquivalent(_ key: String) -> KeyEquivalent? {
        key == "settings" ? "," : nil
    }
}

/// The menu's head, its sections and its foot rows, top to bottom, as tall as the three while
/// that is no taller than `tallest` and otherwise `tallest`, the sections alone giving way,
/// whatever height it is offered. The menu bar's panel keeps the size it was first laid out at
/// and grows only to the least its content needs; laid out as a stack, a scroll view
/// needs no height, so a Needs you that arrived after the panel was sized, as it does when the
/// app starts before the runtime answers, got none, and the menu showed only its head and its
/// foot rows under a badged icon. Measured this way, the menu needs its whole height at any
/// height offered, and the panel grows to it.
struct EngineMenuStack: Layout {
    let tallest: CGFloat?

    /// Each part's height at `width`: the head's and the foot rows' their own, and what the sections
    /// take of the room `tallest` or `room` leaves between the two.
    func heights(width: CGFloat?, room: CGFloat?, subviews: Subviews) -> [CGFloat] {
        var heights = subviews.map { $0.sizeThatFits(ProposedViewSize(width: width, height: nil)).height }
        guard heights.count == 3, let head = heights.first, let foot = heights.last else { return heights }
        let bound = [tallest, room].compactMap { $0 }.min() ?? .infinity
        // The sections answer what they show in the room between the two, at most that room, which
        // is a whole number of rows of each and so may be less.
        let left = max(0, bound - head - foot)
        heights[1] = min(left, subviews[1].sizeThatFits(ProposedViewSize(width: width, height: left)).height)
        return heights
    }

    func sizeThatFits(proposal: ProposedViewSize, subviews: Subviews, cache: inout ()) -> CGSize {
        let width = proposal.width ?? subviews.map { $0.sizeThatFits(.unspecified).width }.max() ?? 0
        return CGSize(width: width, height: heights(width: width, room: nil, subviews: subviews).reduce(0, +))
    }

    func placeSubviews(in bounds: CGRect, proposal: ProposedViewSize, subviews: Subviews, cache: inout ()) {
        var top = bounds.minY
        for (subview, height) in zip(subviews, heights(width: bounds.width, room: bounds.height, subviews: subviews)) {
            subview.place(at: CGPoint(x: bounds.minX, y: top), anchor: .topLeading,
                          proposal: ProposedViewSize(width: bounds.width, height: height))
            top += height
        }
    }
}

/// Ends the keyboard's place in the menu each time its panel becomes key, as it opens, and
/// resigns it, as it closes. The menu bar's panel keeps its content from one opening to the next,
/// and with it the row a click or an arrow key focused, which AppKit makes first responder again
/// when the panel becomes key; without this the menu would open with a row drawn selected long
/// after it was pressed.
///
/// It also says whether the panel shows, each time that changes. The panel keeps its content
/// while it is closed and the store's timer still publishes snapshots to it, but SwiftUI runs no
/// frame of a motion in a panel that isn't on the screen: a second change of the menu's rows met
/// the first one's motion unstarted and left the sections where the first found them, Recent
/// drawn under the Needs you rows that came in and a gap above the foot rows. A motion under way
/// as the panel closes freezes the same way. So the menu moves only while its panel shows, takes
/// what changes while it is closed at once, and is built anew as the panel leaves the screen,
/// which drops a motion it froze.
struct EngineMenuOpenings: NSViewRepresentable {
    let ended: () -> Void
    let showing: (Bool) -> Void

    func makeNSView(context: Context) -> EngineMenuOpeningsView {
        EngineMenuOpeningsView(ended: ended, showing: showing)
    }

    func updateNSView(_ view: EngineMenuOpeningsView, context: Context) {
        view.ended = ended
        view.showing = showing
    }
}

/// What the menu's panel says about itself: whether it is on the screen. `NSWindow` is one; a
/// test gives a stand-in.
@MainActor
protocol EngineMenuPanelShowing: AnyObject {
    var isVisible: Bool { get }
}

extension NSWindow: EngineMenuPanelShowing {}

/// The view that watches the panel it is in. `watched` is the panel, which the view takes when it
/// moves into one; a test sets it to any object to post the panel's notifications with no window.
final class EngineMenuOpeningsView: NSView {
    /// The panel's notifications that end the keyboard's place.
    static let names: [Notification.Name] = [NSWindow.didBecomeKeyNotification, NSWindow.didResignKeyNotification]
    /// The panel's notifications after which it may have come on the screen or left it: ordering
    /// in and out changes its occlusion, and it becomes key as it opens and resigns as it closes.
    static let showingNames: [Notification.Name] = names + [NSWindow.didChangeOcclusionStateNotification]

    var ended: () -> Void
    var showing: (Bool) -> Void
    weak var watched: AnyObject? {
        didSet { if watched !== oldValue { observe() } }
    }
    private var observers: [NSObjectProtocol] = []
    /// What `showing` was last told, none before the first time.
    private(set) var told: Bool?

    init(ended: @escaping () -> Void, showing: @escaping (Bool) -> Void = { _ in }) {
        self.ended = ended
        self.showing = showing
        super.init(frame: .zero)
    }

    /// Whether `panel` is on the screen: it is, and it is visible. No panel, as before the view
    /// is in one, is not.
    static func onScreen(_ panel: AnyObject?) -> Bool {
        (panel as? EngineMenuPanelShowing)?.isVisible == true
    }

    /// Tells `showing` whether the watched panel is on the screen, when that changed.
    func tellShowing() {
        let now = Self.onScreen(watched)
        guard now != told else { return }
        told = now
        showing(now)
    }

    @available(*, unavailable)
    required init?(coder: NSCoder) {
        nil
    }

    deinit {
        observers.forEach(NotificationCenter.default.removeObserver)
    }

    override func viewDidMoveToWindow() {
        super.viewDidMoveToWindow()
        watched = window
        if let window {
            EngineMenuPanel.shown = window
        }
    }

    private func observe() {
        observers.forEach(NotificationCenter.default.removeObserver)
        observers = []
        // On the next turn, outside the update that moved the view into its panel.
        DispatchQueue.main.async { [weak self] in self?.tellShowing() }
        guard let watched else { return }
        observers = Self.showingNames.map { name in
            let endsFocus = Self.names.contains(name)
            return NotificationCenter.default.addObserver(forName: name, object: watched, queue: nil) { [weak self] _ in
                // On the next turn the panel has settled and AppKit has restored its first
                // responder. An occlusion change alone must leave keyboard focus intact.
                DispatchQueue.main.async {
                    if endsFocus { self?.ended() }
                    self?.tellShowing()
                }
            }
        }
    }
}

/// The menu's panel, which closes as a macOS menu closes once a row opens something: when the
/// core's `closeMenu` effect says so, for a row that brought a window forward or opened the
/// settings file, and never for one that acts in place. The shell keeps no list of rows; the
/// effect is the core's. The store closes it only after the snapshot's windows came forward: the
/// panel holds the keyboard without Overcoil being the active app, and macOS activates the app
/// for the window the row opened only while it does (`ShellStore.aroundWindows(_:)`).
@MainActor
enum EngineMenuPanel {
    /// The panel the menu is drawn in, which `EngineMenuOpeningsView` takes as it moves into it;
    /// a test sets any object that closes, so no window is made.
    static weak var shown: EngineMenuPanelClosing?

    /// The menu bar's own selectors, which AppKit offers without declaring them: the status item
    /// a status bar window holds, and, from macOS 27, the session a window-style menu bar extra
    /// presents its panel through and that session's cancel.
    enum Selectors {
        static let statusItem = NSSelectorFromString("statusItem")
        static let session = NSSelectorFromString("expandedInterfaceSession")
        static let cancel = NSSelectorFromString("cancel")
        /// The status item's ask, from macOS 27, that the menu bar present its panel through a
        /// session, as a click on the icon does.
        static let request = NSSelectorFromString("_requestExpandedInterfaceSession")
    }

    /// Closes the panel the way the menu bar itself does, so the icon's next click opens it
    /// again: from macOS 27 by cancelling the session its status item presents it through,
    /// which ends the panel; before that, by closing the panel and turning the status item's
    /// button off, which SwiftUI reads as the panel's state. Hiding the panel alone would leave
    /// the menu bar holding it open, and the next click would only close it. A panel that isn't
    /// showing, as when a press in a window opens another, is left alone.
    static func close() {
        close(shown, statusItems: nil)
    }

    /// Closes `panel` as `close()` does, with the status items given, or the app's when nil.
    static func close(_ panel: EngineMenuPanelClosing?, statusItems: [NSStatusItem]?) {
        let items = statusItems ?? Self.statusItems()
        if let session = items.lazy.compactMap(session(of:)).first {
            session.perform(Selectors.cancel)
            return
        }
        guard let panel, panel.isVisible else { return }
        panel.close()
        for item in items {
            item.button?.state = .off
        }
    }

    /// Whether the panel shows: its status item presents it through a session (from macOS 27), or
    /// the panel the menu is drawn in is visible.
    static func isShowing(_ panel: EngineMenuPanelClosing?, statusItems: [NSStatusItem]) -> Bool {
        statusItems.contains { session(of: $0) != nil } || panel?.isVisible == true
    }

    /// Opens the panel as a click on the icon does, for the core's `openMenu`; a panel that shows
    /// is left open. The step is taken again on later turns while it asks to
    /// (`open(_:statusItems:openers:)`), `attempts` steps in all.
    static func open(attempts: Int = 20) {
        let items = statusItems()
        lookAgain(open(shown, statusItems: items, openers: openers(of: items)), attempts: attempts)
    }

    /// One step of opening the panel: true to look again on a later turn. A panel that shows is
    /// left open. From macOS 27 the menu bar draws the icon in a process of its own, and a press
    /// of the app's own button no longer opens the panel, so the status item asks the menu bar
    /// for the panel's session, again on each step until the panel shows: an ask made before the
    /// menu bar has taken the item, as just after a link started the app, is lost, and one made
    /// while the panel opens or shows changes nothing. Before macOS 27 the button is pressed
    /// once, as a click does, since a second press would close what the first opened. With no
    /// status item yet, as while the menu bar extra puts it in, it looks again.
    static func open(_ panel: EngineMenuPanelClosing?, statusItems: [NSStatusItem], openers: [EngineMenuOpening]) -> Bool {
        guard !isShowing(panel, statusItems: statusItems) else { return false }
        guard let opener = openers.first else { return true }
        if opener.askForPanel() { return true }
        opener.pressButton()
        return false
    }

    /// Opens the panel, or closes it while it shows, for the core's `toggleMenu`: the menu's
    /// shortcut, pressed again, closes what it opened. Opening takes its step again on later
    /// turns as `open(attempts:)` does.
    static func toggle(attempts: Int = 20) {
        let items = statusItems()
        lookAgain(toggle(shown, statusItems: items, openers: openers(of: items)), attempts: attempts)
    }

    /// After a step of opening that asks to look again, looks on the main queue's next turn, a
    /// tenth of a second later, and takes the step again while the panel doesn't show, `attempts`
    /// steps in all. The log says whether the panel showed, so a walk can tell a panel that
    /// opened from one the menu bar never presented.
    private static func lookAgain(_ again: Bool, attempts: Int) {
        guard again else { return }
        guard attempts > 1 else {
            menuLog.error("menu panel not opened: the menu bar presented none")
            return
        }
        DispatchQueue.main.asyncAfter(deadline: .now() + 0.1) {
            MainActor.assumeIsolated {
                let items = statusItems()
                if isShowing(shown, statusItems: items) {
                    menuLog.notice("menu panel opened")
                    return
                }
                lookAgain(open(shown, statusItems: items, openers: openers(of: items)), attempts: attempts - 1)
            }
        }
    }

    /// One step of `toggle()` with the status items and what opens the panel given: closes a
    /// panel that shows, and otherwise takes `open(_:statusItems:openers:)`'s step, returning
    /// whether to look again.
    static func toggle(_ panel: EngineMenuPanelClosing?, statusItems: [NSStatusItem], openers: [EngineMenuOpening]) -> Bool {
        if isShowing(panel, statusItems: statusItems) {
            close(panel, statusItems: statusItems)
            return false
        }
        return open(panel, statusItems: statusItems, openers: openers)
    }

    /// What opens the panel among `items`: the status items with a button. From macOS 27 the app
    /// also holds copies of its item for the menu bar's other places, such as another display's,
    /// each with no button, which open nothing.
    static func openers(of items: [NSStatusItem]) -> [EngineMenuOpening] {
        items.filter { $0.button != nil }
    }

    /// The session a status item presents its panel through while it shows, from macOS 27.
    static func session(of item: NSStatusItem) -> NSObject? {
        guard item.responds(to: Selectors.session),
              let session = item.perform(Selectors.session)?.takeUnretainedValue() as? NSObject,
              session.responds(to: Selectors.cancel)
        else { return nil }
        return session
    }

    /// The app's status items: the menu bar extra's, read from the status bar windows that hold
    /// them, asked only of a window that answers for one.
    static func statusItems() -> [NSStatusItem] {
        (NSApp?.windows ?? []).compactMap { window in
            guard window.responds(to: Selectors.statusItem) else { return nil }
            return window.perform(Selectors.statusItem)?.takeUnretainedValue() as? NSStatusItem
        }
    }
}

/// What closes the menu's panel: the panel itself, an `NSWindow`, closed only while it shows.
@MainActor
protocol EngineMenuPanelClosing: AnyObject {
    var isVisible: Bool { get }
    func close()
}

extension NSWindow: EngineMenuPanelClosing {}

/// What opens the menu's panel the way the menu bar does, so the menu bar extra keeps the panel's
/// state: the menu bar extra's status item, or a stand-in in the tests.
@MainActor
protocol EngineMenuOpening: AnyObject {
    /// Asks the menu bar to present the panel through its session, as a click on the icon does
    /// from macOS 27; false, asking nothing, where the status item has no such ask, before it.
    func askForPanel() -> Bool
    /// Presses the status item's button as a click does, which opens the panel before macOS 27.
    func pressButton()
}

extension NSStatusItem: EngineMenuOpening {
    func askForPanel() -> Bool {
        guard responds(to: EngineMenuPanel.Selectors.request) else { return false }
        _ = perform(EngineMenuPanel.Selectors.request)
        return true
    }

    func pressButton() {
        button?.performClick(nil)
    }
}

/// A row of the menu: the whole row the button, at radius 6, on the raised fill while the
/// keyboard is on it.
struct EngineMenuRow<Content: View>: View {
    let key: String
    var focused: FocusState<String?>.Binding
    let palette: EnginePalette
    /// The key the row answers with Command held, when it has a shortcut.
    var shortcut: KeyEquivalent?
    let action: () -> Void
    @ViewBuilder let content: () -> Content

    var body: some View {
        Button(action: action) {
            content()
                .frame(maxWidth: .infinity, alignment: .leading)
                .contentShape(Rectangle())
        }
        .buttonStyle(.wholeLabel)
        .keyboardShortcut(shortcut.map { KeyboardShortcut($0, modifiers: .command) })
        .focusable()
        .focused(focused, equals: key)
        .id(key)
        .background(
            // Keyboard focus moves between rows at once, as a native menu's does.
            RoundedRectangle(cornerRadius: EngineMetrics.radiusMedium)
                .fill(focused.wrappedValue == key ? palette.raised : Color.clear)
                .engineStill()
        )
    }
}

/// Needs you's first row while macOS lets the helper post nothing (the canvas's "Menu
/// Notifications Off", "Menu Notifications Refused" and "Menu Notifications Blocked"):
/// laid out as the rows under it, with the warning tile and, at its end, its one button or "Asking" in the button's place. Only the button
/// takes a click; the arrow keys reach it, drawing the row on the raised fill as any other.
struct EngineNotificationsRow: View {
    let row: MenuNotificationsView
    let key: String
    var focused: FocusState<String?>.Binding
    let palette: EnginePalette
    let send: (Action) -> Void

    var body: some View {
        HStack(spacing: 12) {
            EngineWaitingTile(icon: .warning, palette: palette)
                .accessibilityHidden(true)
            VStack(alignment: .leading, spacing: 0) {
                Text(row.title).engineType(13, .medium, color: palette.ink)
                Text(row.detail).engineType(12, color: palette.muted)
            }
            .frame(maxWidth: .infinity, alignment: .leading)
            .accessibilityElement(children: .combine)
            end.engineCrossfade(row.button?.label ?? row.state)
        }
        .padding(8)
        .id(key)
        .background(
            RoundedRectangle(cornerRadius: EngineMetrics.radiusMedium)
                .fill(row.button != nil && focused.wrappedValue == key ? palette.raised : Color.clear)
                .engineStill()
        )
    }

    @ViewBuilder var end: some View {
        if let button = row.button {
            Button(button.label) { send(button.action) }
                .buttonStyle(EngineMenuButtonStyle(palette: palette))
                .focusable()
                .focused(focused, equals: key)
                .accessibilityLabel(button.accessibilityLabel)
        } else if let state = row.state {
            Text(state).engineType(12, color: palette.muted).fixedSize()
        }
    }
}

/// A button in the menu: 28 high at radius 6, 10 across inside its 1 point edge, its label at 12
/// medium, on `glass-control-button` where the Appearance switch is glass and drawn as a row's
/// small button where the switch is solid.
struct EngineMenuButtonStyle: ButtonStyle {
    let palette: EnginePalette
    @Environment(\.accessibilityReduceTransparency) private var reduceTransparency
    @Environment(\.colorSchemeContrast) private var contrast
    @Environment(\.colorScheme) private var scheme

    func makeBody(configuration: Configuration) -> some View {
        let glass = EngineGlass.switchIsGlass(
            EngineGlassLook(reduceTransparency: reduceTransparency, increaseContrast: contrast == .increased)
        )
        let tokens = EngineGlassTokens.of(scheme).controlButton
        let shape = RoundedRectangle(cornerRadius: EngineMetrics.radiusMedium)
        configuration.label
            .engineType(12, .medium, color: glass ? palette.ink : palette.body)
            .fixedSize()
            .padding(.horizontal, EngineMetrics.smallButtonAcross + LineBox.border)
            .frame(height: EngineMetrics.smallButtonHeight)
            .background(shape.fill(glass ? tokens.fill.color : palette.surface))
            .overlay(shape.strokeBorder(glass ? tokens.edge.color : palette.controlEdge, lineWidth: 1))
            .contentShape(shape)
            .enginePressed(configuration.isPressed)
    }
}

/// The runtime's state in the menu's head: its tone's badge, its word after a 6 point dot, 8
/// across and 4 down at radius 4.
/// The head's first row: the brand, heard as the title, and at its end the runtime's chip while
/// the core gives one, which it does only while something is wrong. The row is never shorter than
/// the chip, so the head keeps its height whether a chip shows or not.
struct EngineMenuBrandRow: View {
    /// The chip's height, 4 above and below its 11 point line.
    static let minHeight: CGFloat = 24

    let title: String
    let wordmark: WordmarkView
    let chip: MenuChipView?
    let palette: EnginePalette

    var body: some View {
        HStack(spacing: 8) {
            // The brand: the bare coil, 8 apart from the wordmark, heard as the title.
            BrandHead(wordmark: wordmark, ink: palette.ink)
                .accessibilityElement(children: .ignore)
                .accessibilityLabel(title)
                .accessibilityAddTraits(.isHeader)
            Spacer(minLength: 0)
            if let chip {
                EngineRuntimeChip(word: chip.word, tone: chip.tone, palette: palette)
                    .engineTransition(.state)
            }
        }
        .frame(minHeight: Self.minHeight)
    }
}

struct EngineRuntimeChip: View {
    let word: String
    let tone: Tone
    let palette: EnginePalette

    var body: some View {
        let (fill, ink) = colors
        HStack(spacing: 6) {
            Circle().fill(ink).frame(width: 6, height: 6)
            Text(word).engineType(11, .medium, color: ink).fixedSize()
        }
        .padding(.horizontal, 8)
        .padding(.vertical, 4)
        .background(RoundedRectangle(cornerRadius: EngineMetrics.radiusSmall).fill(fill))
    }

    var colors: (Color, Color) {
        switch tone {
        case .success: return (palette.okBg, palette.ok)
        case .failure: return (palette.dangerBg, palette.danger)
        case .caution: return (palette.warnBg, palette.warn)
        case .neutral: return (palette.raised, palette.muted)
        }
    }
}

/// A Needs you row's 28 square tile at radius 6: its glyph at 18, in the warning's ink on its
/// fill for what only the person can give (a secret, a Touch ID, an answer to a request), and in
/// the body ink on the raised fill for a version or a client to look at.
struct EngineWaitingTile: View {
    let icon: WaitingIcon
    let palette: EnginePalette

    var body: some View {
        let (glyph, fill, ink) = look
        ZStack {
            RoundedRectangle(cornerRadius: EngineMetrics.radiusMedium).fill(fill)
            EngineGlyphView(glyph: glyph, size: Self.glyphSize(glyph), color: ink)
        }
        .frame(width: 28, height: 28)
    }

    /// A tile's glyph is 18, Wonder's 20 point drawing where it has one; the fingerprint keeps
    /// the 14 the other Touch ID marks beside words are drawn at.
    static func glyphSize(_ glyph: EngineGlyph) -> CGFloat {
        glyph == .touchID ? 14 : 18
    }

    var look: (EngineGlyph, Color, Color) {
        switch icon {
        case .secret: return (.key, palette.warnBg, palette.warn)
        case .changed: return (.pencil, palette.raised, palette.body)
        case .new: return (.file, palette.raised, palette.body)
        case .run: return (.touchID, palette.warnBg, palette.warn)
        case .offer: return (.play, palette.raised, palette.body)
        case .connect: return (.link, palette.raised, palette.body)
        case .request: return (.circleCheck, palette.warnBg, palette.warn)
        case .warning: return (.warning, palette.warnBg, palette.warn)
        case .settings: return (.settings, palette.warnBg, palette.warn)
        }
    }
}

/// A Running row's spinner: the loader at 18 in the ink, with no fill behind it, centred in the 28
/// square a Needs you row's tile takes, so the titles line up.
struct EngineRunningMark: View {
    let palette: EnginePalette

    static let glyphSize: CGFloat = 18

    var body: some View {
        EngineGlyphView(glyph: .loader, size: Self.glyphSize, color: palette.ink)
            .engineSpinning()
            .frame(width: 28, height: 28)
    }
}

/// A Recent row's 20 point mark at radius 4: a check on the success fill, a cross on the danger
/// fill, or for a run that ended neither way, which a stop cancelled, a cross in the muted ink on
/// the raised fill.
struct EngineOutcomeMark: View {
    let tone: Tone
    let palette: EnginePalette

    var body: some View {
        let shape = RoundedRectangle(cornerRadius: EngineMetrics.radiusSmall)
        ZStack {
            switch tone {
            case .success:
                shape.fill(palette.okBg)
                EngineGlyphView(glyph: .check, size: 14, color: palette.ok)
            case .failure:
                shape.fill(palette.dangerBg)
                EngineGlyphView(glyph: .close, size: 14, color: palette.danger)
            case .caution, .neutral:
                shape.fill(palette.raised)
                EngineGlyphView(glyph: .close, size: 14, color: palette.muted)
            }
        }
        .frame(width: 20, height: 20)
    }
}

/// A foot row's content: 32 high and 8 across, its glyph, its label, and its count or its
/// shortcut, the shortcut right-aligned in a column `shortcutColumn` wide.
struct EngineMenuFootRow: View {
    let label: String
    let detail: String?
    var shortcut: String?
    let glyph: EngineGlyph
    let palette: EnginePalette

    /// The width of the shortcuts' column, so Settings' and Quit's line up at the row's end.
    static let shortcutColumn: CGFloat = 24

    var body: some View {
        HStack(spacing: 10) {
            EngineGlyphView(glyph: glyph, size: 18, color: palette.muted)
            Text(label).engineType(13, color: palette.body)
            Spacer(minLength: 0)
            if let detail {
                Text(detail).engineType(12, color: palette.muted).fixedSize().engineNumber(detail)
            }
            if let shortcut {
                Text(shortcut)
                    .engineType(12, color: palette.muted)
                    .fixedSize()
                    .frame(minWidth: Self.shortcutColumn, alignment: .trailing)
            }
        }
        .padding(.horizontal, 8)
        .frame(height: 32)
    }
}

/// The Appearance row, 36 high: its glyph, its label and the three-way switch; each option sends
/// the action the core put on it. The switch is glass, as the menu is: a pill track, 2 in with
/// its options 2 apart, the chosen option on a pill of its own. With Reduce transparency or
/// Increase contrast it is solid: an inset track inside an edge at radius 6, 2 in, the chosen
/// option on the surface inside an edge at radius 4.
///
/// The chosen option's pill is one thumb under the options, which travels to the option the core
/// says is chosen with its two edges on two springs (`EngineEdgeSprings`), so it stretches toward
/// where it goes and settles as its back edge catches up; under Reduce Motion it fades out where
/// it was and in where it lands. Every option holds the width of its chosen face, so the labels
/// stay still under it, and each label's ink and weight crossfade. The thumb moves only when the
/// core's next snapshot names another option, never on the click itself.
struct EngineAppearanceRow: View {
    let appearance: AppearanceSwitchView
    let palette: EnginePalette
    let store: ShellStore
    /// The thumb's edges, which follow the chosen option's measured frame.
    @StateObject private var springs: EngineEdgeSprings
    /// Each option's frame in the track, by its place.
    @SwiftUI.State private var frames: [Int: CGRect] = [:]
    @Environment(\.accessibilityReduceTransparency) private var reduceTransparency
    @Environment(\.colorSchemeContrast) private var contrast
    @Environment(\.colorScheme) private var scheme
    @Environment(\.accessibilityReduceMotion) private var reduceMotion

    init(appearance: AppearanceSwitchView, palette: EnginePalette, store: ShellStore, springs: EngineEdgeSprings? = nil) {
        self.appearance = appearance
        self.palette = palette
        self.store = store
        _springs = StateObject(wrappedValue: springs ?? EngineEdgeSprings())
    }

    /// The coordinate space the options' frames are measured in.
    static let trackSpace = "engine-appearance-track"

    /// Whether the switch is drawn in glass in this environment.
    var glass: Bool {
        EngineGlass.switchIsGlass(EngineGlassLook(reduceTransparency: reduceTransparency, increaseContrast: contrast == .increased))
    }

    /// The chosen option's place, as the core says it.
    var chosen: Int? {
        appearance.options.firstIndex(where: \.selected)
    }

    /// Whether the one thumb under the options draws the chosen pill: once it has been placed,
    /// unless Reduce Motion fades each option's own.
    var travels: Bool {
        !reduceMotion && springs.edges != nil
    }

    var body: some View {
        HStack(spacing: 10) {
            EngineGlyphView(glyph: .contrast, size: 18, color: palette.muted)
            Text(appearance.label).engineType(13, color: palette.body)
            Spacer(minLength: 0)
            track
                .accessibilityElement(children: .contain)
                .accessibilityLabel(appearance.label)
        }
        .padding(.horizontal, 8)
        .frame(height: 36)
    }

    /// Where the thumb is to be: the options' frames and the chosen one.
    struct Placement: Equatable {
        let frames: [Int: CGRect]
        let chosen: Int?
    }

    @ViewBuilder var track: some View {
        let travels = self.travels
        let options = HStack(spacing: 2) {
            ForEach(Array(appearance.options.enumerated()), id: \.offset) { index, option in
                Button { store.send(option.action) } label: {
                    self.option(option, ownThumb: !travels)
                }
                .buttonStyle(.wholeLabel)
                .accessibilityLabel(option.label)
                .accessibilityAddTraits(option.selected ? .isSelected : [])
                .onGeometryChange(for: CGRect.self) { $0.frame(in: .named(Self.trackSpace)) } action: { frames[index] = $0 }
            }
        }
        .background(alignment: .topLeading) {
            if travels, let chosen, let frame = frames[chosen] {
                EngineSelectionThumb(springs: springs, top: frame.minY, height: frame.height,
                                     glass: glass, palette: palette, pill: EngineGlassTokens.of(scheme).controlThumb)
            }
        }
        .coordinateSpace(.named(Self.trackSpace))
        .onChange(of: Placement(frames: frames, chosen: chosen), initial: true) { _, placement in
            follow(placement)
        }
        .padding(2 + LineBox.border)
        if glass {
            options.engineGlassPill(EngineGlassTokens.of(scheme).controlTrack)
        } else {
            options
                .background(RoundedRectangle(cornerRadius: EngineMetrics.radiusMedium).fill(palette.inset))
                .overlay(RoundedRectangle(cornerRadius: EngineMetrics.radiusMedium).strokeBorder(palette.edge, lineWidth: 1))
        }
    }

    /// Hands the chosen option's frame to the thumb's edges.
    func follow(_ placement: Placement) {
        guard let chosen = placement.chosen, let frame = placement.frames[chosen] else { return }
        springs.follow(EngineEdgeSprings.Edges(leading: frame.minX, trailing: frame.maxX), chosen: chosen,
                       reduceMotion: reduceMotion)
    }

    /// One option, 2 down and 10 across in glass or 8 solid, with the point the chosen pill's
    /// edge takes outside that, as the canvas's border adds it: its label in the chosen face, at
    /// 12 medium in the ink, over the other face, at 12 in the body ink in glass or the muted ink
    /// solid, the one shown crossfading on `state`. The chosen face holds the option's width
    /// whichever is chosen. With `ownThumb` the option draws the chosen pill itself, fading on
    /// `select`, as it does under Reduce Motion and before the thumb is placed.
    func option(_ option: AppearanceOptionView, ownThumb: Bool = true) -> some View {
        let selected = option.selected
        return ZStack {
            Text(option.label)
                .engineType(12, .medium, color: palette.ink)
                .engineShown(selected)
            Text(option.label)
                .engineType(12, .regular, color: glass ? palette.body : palette.muted)
                .engineShown(!selected)
        }
        .fixedSize()
        .padding(.horizontal, glass ? Self.glassAcross : 8)
        .padding(.vertical, 2)
        .padding(LineBox.border)
        .background {
            if ownThumb {
                EngineSelectionThumb.pill(glass: glass, palette: palette, pill: EngineGlassTokens.of(scheme).controlThumb)
                    .engineShown(selected, .select)
            }
        }
        .contentShape(glass ? AnyShape(Capsule()) : AnyShape(RoundedRectangle(cornerRadius: EngineMetrics.radiusSmall)))
    }

    /// An option's padding across in glass.
    static let glassAcross: CGFloat = 10

    /// The chosen option's look when the switch is solid, the same in both appearances: the
    /// surface inside the edge.
    static func chosen(_ palette: EnginePalette) -> (fill: Color, edge: Color) {
        (palette.surface, palette.edge)
    }
}

/// The Appearance switch's one thumb: the chosen pill between its two edges as they are now, drawn
/// at its true width each frame, so its corners, edge, highlight and shadow stay exact while it
/// stretches.
struct EngineSelectionThumb: View {
    @ObservedObject var springs: EngineEdgeSprings
    let top: CGFloat
    let height: CGFloat
    let glass: Bool
    let palette: EnginePalette
    let pill: EngineGlassPill

    var body: some View {
        if let edges = springs.edges {
            Self.pill(glass: glass, palette: palette, pill: pill)
                .frame(width: max(edges.width, 0), height: height)
                .offset(x: edges.leading, y: top)
                .allowsHitTesting(false)
                .accessibilityHidden(true)
        }
    }

    /// The chosen pill filling its frame: glass on `glass-control-thumb`, or solid on the surface
    /// inside the edge at radius 4.
    @ViewBuilder static func pill(glass: Bool, palette: EnginePalette, pill: EngineGlassPill) -> some View {
        if glass {
            Color.clear.engineGlassPill(pill)
        } else {
            let shape = RoundedRectangle(cornerRadius: EngineMetrics.radiusSmall)
            shape.fill(EngineAppearanceRow.chosen(palette).fill)
                .overlay(shape.strokeBorder(EngineAppearanceRow.chosen(palette).edge, lineWidth: 1))
        }
    }
}
