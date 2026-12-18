// The shell's key motions drawn offscreen as frame sequences at 60 frames a second, for a person to
// look at before a motion change lands (spec/design/visual-system.md, motion). Nothing here reads a
// clock: each frame is drawn from numbers. The Appearance switch's thumb is its own two-edge
// springs (`EngineEdgeSprings`) stepped on a stand-in ticker, so its frames are the ones the app
// draws. SwiftUI's own transitions can't be stepped with no window, so the other motions are drawn
// from the same parts at the progress their token's spring has at each frame's time: an arriving
// view through `EngineArrival`, the modifier its transition interpolates, and the gap it opens or
// closes at the same progress. `make snapshots` runs this with the still images; the frames land in
// `apps/macos/build/motion/<clip>-<appearance>/`, never committed.

import AppKit
import OvercoilCore
@testable import OvercoilShell
import SwiftUI
import XCTest

@MainActor
final class MotionFrameTests: XCTestCase {
    static let output = SnapshotTests.repository.appendingPathComponent("apps/macos/build/motion")
    static let rate: Double = 60
    static let appearances: [(name: String, appearance: NSAppearance.Name, scheme: ColorScheme)] = [
        ("light", .aqua, .light), ("dark", .darkAqua, .dark),
    ]

    override class func setUp() {
        super.setUp()
        EngineFont.register(directory: SnapshotTests.fonts)
    }

    /// Steps the thumb's edges only when the test says.
    final class Ticker: EngineTicking {
        private var tick: (@MainActor (TimeInterval) -> Void)?
        var isRunning: Bool { tick != nil }
        func start(rate: Double, _ tick: @escaping @MainActor (TimeInterval) -> Void) { self.tick = tick }
        func stop() { tick = nil }
        func fire(at time: TimeInterval) { tick?(time) }
    }

    /// Writes one clip's frames in order.
    final class Clip {
        let folder: URL
        private(set) var count = 0

        init(_ name: String) throws {
            folder = MotionFrameTests.output.appendingPathComponent(name)
            try? FileManager.default.removeItem(at: folder)
            try FileManager.default.createDirectory(at: folder, withIntermediateDirectories: true)
        }

        @MainActor
        func add(_ view: NSView) throws {
            let (data, _) = try OffscreenRenderer.png(view)
            try data.write(to: folder.appendingPathComponent(String(format: "frame-%03d.png", count)))
            count += 1
            XCTAssertEqual(OffscreenRenderer.windowCount(), 0, "drawing a frame opened no window")
        }

        @MainActor
        func hold(_ view: NSView, frames: Int) throws {
            for _ in 0..<frames { try add(view) }
        }
    }

    /// A spring's progress from 0 to 1 `time` seconds in.
    static func progress(_ spring: Spring, _ time: TimeInterval) -> Double {
        spring.value(target: 1.0, time: time)
    }

    /// The times of a motion's frames, from its first frame until `spring` has settled.
    static func times(_ spring: Spring) -> [TimeInterval] {
        let count = Int((spring.settlingDuration * rate).rounded(.up))
        return (1...max(count, 1)).map { Double($0) / rate }
    }

    static func host<V: View>(_ view: V, _ appearance: NSAppearance.Name) -> NSView {
        let host = OffscreenRenderer.host(view, size: nil, appearance: appearance)
        // Let the views' geometry reach their state, then lay them out again.
        RunLoop.main.run(until: Date(timeIntervalSinceNow: 0.01))
        OffscreenRenderer.settle(host)
        return host
    }

    // MARK: The Appearance switch

    /// System to Light to Dark and back to System, then Dark interrupted half way by System,
    /// in the glass menu over the stage's backdrop.
    func testTheAppearanceSwitchTravels() throws {
        let state = try SnapshotTests.state(named: "engine-menu")
        let menu = try XCTUnwrap(state.menu)
        let store = ShellStore(snapshot: state)
        for (name, appearance, scheme) in Self.appearances {
            let palette = EnginePalette.of(scheme)
            let size = CGSize(width: EngineMetrics.menuWidth, height: 52)
            let shadow = try XCTUnwrap(NSColor(palette.menuShadow).usingColorSpace(.sRGB)?.cgColor)
            let backdrop = try XCTUnwrap(StageBackdrop.around(size, corner: EngineMetrics.menuRadius, shadow: shadow))
            let ticker = Ticker()
            let springs = EngineEdgeSprings(ticker: ticker)
            func drawn(_ chosen: Int) -> NSView {
                let options = menu.appearance.options.enumerated().map { index, option in
                    AppearanceOptionView(label: option.label, selected: index == chosen, action: option.action)
                }
                let row = EngineAppearanceRow(appearance: AppearanceSwitchView(label: menu.appearance.label, options: options),
                                              palette: palette, store: store, springs: springs)
                    .padding(.vertical, 8)
                    .frame(width: size.width, height: size.height)
                    .engineGlassMenu(palette)
                return Self.host(GlassStage(backdrop: backdrop) { row }, appearance)
            }
            var time: TimeInterval = 0
            let clip = try Clip("appearance-switch-\(name)")
            try clip.hold(drawn(0), frames: 20)
            func move(to chosen: Int, frames most: Int = .max) throws {
                _ = drawn(chosen)
                XCTAssertTrue(ticker.isRunning, "choosing \(chosen) moves the thumb")
                var frames = 0
                while ticker.isRunning, frames < most {
                    time += 1 / Self.rate
                    ticker.fire(at: time)
                    try clip.add(drawn(chosen))
                    frames += 1
                }
            }
            for chosen in [1, 2, 0] {
                try move(to: chosen)
                try clip.hold(drawn(chosen), frames: 24)
            }
            try move(to: 2, frames: 9)
            try move(to: 0)
            try clip.hold(drawn(0), frames: 24)
            XCTAssertEqual(springs.edges, springs.target, "it settles where it was sent")
        }
    }

    // MARK: Rows

    /// A Needs you row as the menu draws it: its tile, its title over its words, its chevron.
    struct WaitingRow: View {
        let row: WaitingPageView
        let palette: EnginePalette

        var body: some View {
            HStack(spacing: 12) {
                EngineWaitingTile(icon: row.icon, palette: palette)
                VStack(alignment: .leading, spacing: 0) {
                    Text(row.title).engineType(13, .medium, color: palette.ink)
                    if !row.words.isEmpty { Text(row.words).engineType(12, color: palette.muted) }
                }
                Spacer(minLength: 0)
                EngineGlyphView(glyph: .chevronRight, size: 16, color: palette.muted)
            }
            .padding(8)
        }
    }

    /// A Recent row as the menu draws it: its mark, its command and its line.
    struct RecentRow: View {
        let row: MenuRecentView
        let palette: EnginePalette

        var body: some View {
            HStack(spacing: 12) {
                EngineOutcomeMark(tone: row.tone, palette: palette)
                EngineSharedLine(spacing: 12) {
                    Text(row.title).engineType(13, color: palette.body).lineLimit(1)
                    EngineLine.text(row.line, size: 12, color: EngineMenuScreen.lineColor(row.tone, palette), palette: palette)
                        .engineType(12, color: EngineMenuScreen.lineColor(row.tone, palette))
                        .lineLimit(1)
                }
            }
            .padding(.horizontal, 8)
            .padding(.vertical, 6)
        }
    }

    /// A section of rows under its label, with `moving` at the top on its way in or out:
    /// `arrival` its own progress, `room` the share of its height the rows below have made.
    struct Section<Row: View>: View {
        let label: String
        let rows: [Row]
        let moving: Row
        let height: CGFloat
        let arrival: Double
        let room: Double
        let palette: EnginePalette

        var body: some View {
            VStack(alignment: .leading, spacing: 0) {
                Text(label).engineType(11, .medium, color: palette.muted)
                    .padding(.horizontal, 8).padding(.top, 4).padding(.bottom, 6)
                moving
                    .modifier(EngineArrival(progress: arrival, distance: EngineMotion.rise, edge: .top))
                    .frame(height: height * room, alignment: .top)
                ForEach(Array(rows.enumerated()), id: \.offset) { _, row in row }
            }
            .padding(8)
            .frame(width: EngineMetrics.menuWidth, alignment: .topLeading)
            .frame(height: 8 + 25 + height * Double(rows.count + 1) + 8, alignment: .top)
            .background(palette.surface)
        }
    }

    /// A Needs you row arriving at the top of its section on `list`, waiting, and leaving.
    func testANeedsYouRowComesAndGoes() throws {
        let menu = try XCTUnwrap(try SnapshotTests.state(named: "engine-menu").menu)
        let rows = menu.needsYou
        let label = try XCTUnwrap(menu.needsYouLabel)
        XCTAssertGreaterThan(rows.count, 1)
        for (name, appearance, scheme) in Self.appearances {
            let palette = EnginePalette.of(scheme)
            let height = NSHostingView(rootView: WaitingRow(row: rows[0], palette: palette).frame(width: 352)).fittingSize.height
            func drawn(_ arrival: Double, _ room: Double) -> NSView {
                Self.host(Section(label: label, rows: rows.dropFirst().map { WaitingRow(row: $0, palette: palette) },
                                  moving: WaitingRow(row: rows[0], palette: palette), height: height,
                                  arrival: arrival, room: room, palette: palette), appearance)
            }
            let clip = try Clip("needs-you-row-\(name)")
            try clip.hold(drawn(0, 0), frames: 20)
            for time in Self.times(EngineMotion.list) {
                let progress = Self.progress(EngineMotion.list, time)
                try clip.add(drawn(progress, progress))
            }
            try clip.hold(drawn(1, 1), frames: 30)
            // Leaving, it fades where it is while the rows below close its gap.
            for time in Self.times(EngineMotion.list) {
                let progress = Self.progress(EngineMotion.list, time)
                try clip.add(drawn(1 - progress, 1 - progress))
            }
            try clip.hold(drawn(0, 0), frames: 20)
        }
    }

    /// A run that ended joining Recent at its top, the rows under it moving down on `list`.
    func testARecentRowInserts() throws {
        let menu = try XCTUnwrap(try SnapshotTests.state(named: "engine-menu").menu)
        let rows = menu.recent
        let label = try XCTUnwrap(menu.recentLabel)
        XCTAssertGreaterThan(rows.count, 1)
        for (name, appearance, scheme) in Self.appearances {
            let palette = EnginePalette.of(scheme)
            let height = NSHostingView(rootView: RecentRow(row: rows[0], palette: palette).frame(width: 352)).fittingSize.height
            func drawn(_ progress: Double) -> NSView {
                Self.host(Section(label: label, rows: rows.dropFirst().map { RecentRow(row: $0, palette: palette) },
                                  moving: RecentRow(row: rows[0], palette: palette), height: height,
                                  arrival: progress, room: progress, palette: palette), appearance)
            }
            let clip = try Clip("list-insert-\(name)")
            try clip.hold(drawn(0), frames: 20)
            for time in Self.times(EngineMotion.list) {
                try clip.add(drawn(Self.progress(EngineMotion.list, time)))
            }
            try clip.hold(drawn(1), frames: 30)
        }
    }

    // MARK: A disclosure

    /// The Run block's Show code: the code fades in 4 down from the heading on `reveal` while the
    /// panel grows to hold it, then Hide code takes it out on the quicker exit.
    func testShowCodeReveals() throws {
        let window = try XCTUnwrap(try SnapshotTests.state(named: "engine-approve-new-code-shown").decisionWindow)
        guard case let .review(review) = window.page.body else { return XCTFail("a review page") }
        let block = try XCTUnwrap(review.runBlock)
        for (name, appearance, scheme) in Self.appearances {
            let palette = EnginePalette.of(scheme)
            let code = NSHostingView(rootView: DecisionCodeLines(lines: block.lines, palette: palette).frame(width: 510)).fittingSize.height
            func drawn(shown: Bool, arrival: Double, room: Double) -> NSView {
                let panel = DecisionPanel(title: block.head, ruled: shown || room > 0, palette: palette) {
                    HStack(spacing: 16) {
                        DecisionHeadingLink(label: block.toggleLabel, glyph: shown ? .chevronUp : .chevronDown,
                                            strong: true, palette: palette) {}
                        DecisionHeadingLink(label: block.openLabel, glyph: .externalLink, palette: palette) {}
                    }
                } content: {
                    if room > 0 {
                        DecisionCodeLines(lines: block.lines, palette: palette)
                            .modifier(EngineArrival(progress: arrival, distance: EngineMotion.drop, edge: .top))
                            .frame(height: code * room, alignment: .top)
                    }
                }
                return Self.host(panel.frame(width: 512)
                    .padding(24)
                    .frame(height: 24 + 46 + code + 24, alignment: .top)
                    .background(palette.pane), appearance)
            }
            let clip = try Clip("show-code-\(name)")
            try clip.hold(drawn(shown: false, arrival: 0, room: 0), frames: 20)
            for time in Self.times(EngineMotion.revealIn) {
                let progress = Self.progress(EngineMotion.revealIn, time)
                try clip.add(drawn(shown: true, arrival: progress, room: progress))
            }
            try clip.hold(drawn(shown: true, arrival: 1, room: 1), frames: 30)
            for time in Self.times(EngineMotion.revealIn) {
                let fades = Self.progress(EngineMotion.revealOut, time)
                let closes = Self.progress(EngineMotion.revealIn, time)
                try clip.add(drawn(shown: false, arrival: 1 - fades, room: max(1 - closes, 0.0001)))
            }
            try clip.hold(drawn(shown: false, arrival: 0, room: 0), frames: 20)
        }
    }

    // MARK: Press

    /// A window's buttons pressed and let go: down to 85% at once, back over 0.12 s ease out.
    func testAPressDimsAtOnceAndEasesBack() throws {
        let page = try XCTUnwrap(try SnapshotTests.state(named: "engine-approve-new").decisionWindow).page
        let primary = try XCTUnwrap(page.decide)
        let secondary = page.dismiss
        for (name, appearance, scheme) in Self.appearances {
            let palette = EnginePalette.of(scheme)
            func drawn(_ opacity: Double) -> NSView {
                Self.host(HStack(spacing: 8) {
                    Button {} label: { Text(secondary.label) }
                        .buttonStyle(EnginePillStyle(kind: .secondary, palette: palette))
                    Button {} label: { Text(primary.label) }
                        .buttonStyle(EnginePillStyle(kind: .primary, palette: palette, touchID: primary.touchId))
                        .opacity(opacity)
                }
                .padding(24)
                .background(palette.surface), appearance)
            }
            let clip = try Clip("press-\(name)")
            for _ in 0..<2 {
                try clip.hold(drawn(1), frames: 20)
                try clip.hold(drawn(EngineMotion.pressedOpacity), frames: 12)
                let frames = Int((EngineMotion.pressRelease * Self.rate).rounded(.up))
                for frame in 1...frames {
                    let eased = UnitCurve.easeOut.value(at: min(Double(frame) / Self.rate / EngineMotion.pressRelease, 1))
                    try clip.add(drawn(EngineMotion.pressedOpacity + (1 - EngineMotion.pressedOpacity) * eased))
                }
            }
            try clip.hold(drawn(1), frames: 20)
        }
    }
}
