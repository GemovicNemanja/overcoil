// The test cases' common ground: the Inter faces the app bundle carries, registered for this
// process from the repository before a case draws anything, since the tests run with no app
// bundle and so without the Info.plist's ATSApplicationFontsPath; and a Commands row's icon button
// as the core gives one.

import AppKit
import OvercoilCore
@testable import OvercoilShell
import XCTest

class ShellTestCase: XCTestCase {
    /// The repository's copies of the faces the bundle carries.
    static let fonts = URL(fileURLWithPath: #filePath)
        .deletingLastPathComponent()
        .deletingLastPathComponent()
        .deletingLastPathComponent()
        .deletingLastPathComponent()
        .appendingPathComponent("Overcoil/Fonts")

    override class func setUp() {
        super.setUp()
        EngineFont.register(directory: fonts)
    }

    /// A Commands row's icon button, on with its name as its tooltip, or off with `reason`.
    func iconButton(_ icon: RowIcon, _ label: String, reason: String? = nil) -> RowIconButtonView {
        RowIconButtonView(icon: icon, label: label, help: reason ?? label, action: reason == nil ? .refresh : nil,
                          touchId: false, hint: reason, off: false)
    }
}
