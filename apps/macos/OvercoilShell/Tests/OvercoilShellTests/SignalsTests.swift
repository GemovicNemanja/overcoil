// The launch's signal disposition: a write to a peer that already closed fails with EPIPE
// instead of ending the process, and the app sets that before it opens the store.

import Darwin
import Foundation
@testable import OvercoilShell
import XCTest

final class SignalsTests: ShellTestCase {
    /// SIGPIPE's current handler, read without changing it.
    private func brokenPipeHandler() -> Int {
        var current = sigaction()
        XCTAssertEqual(sigaction(SIGPIPE, nil, &current), 0)
        return unsafeBitCast(current.__sigaction_u.__sa_handler, to: Int.self)
    }

    func testIgnoringBrokenPipeTurnsAClosedPeerIntoAnError() {
        let saved = signal(SIGPIPE, SIG_DFL)
        defer { signal(SIGPIPE, saved) }
        XCTAssertEqual(brokenPipeHandler(), unsafeBitCast(SIG_DFL, to: Int.self))

        ProcessSignals.ignoreBrokenPipe()
        XCTAssertEqual(brokenPipeHandler(), unsafeBitCast(SIG_IGN, to: Int.self))
        ProcessSignals.ignoreBrokenPipe()
        XCTAssertEqual(brokenPipeHandler(), unsafeBitCast(SIG_IGN, to: Int.self), "a second call changes nothing")

        // A socket whose peer has closed: the write fails and this process carries on.
        var pair: [Int32] = [0, 0]
        XCTAssertEqual(socketpair(AF_UNIX, SOCK_STREAM, 0, &pair), 0)
        close(pair[1])
        let byte: [UInt8] = [0x7b]
        let written = byte.withUnsafeBytes { write(pair[0], $0.baseAddress, $0.count) }
        let failure = errno
        close(pair[0])
        XCTAssertEqual(written, -1)
        XCTAssertEqual(failure, EPIPE)
    }

    func testTheAppIgnoresBrokenPipeBeforeItOpensTheStore() throws {
        let app = URL(fileURLWithPath: #filePath)
            .deletingLastPathComponent()
            .deletingLastPathComponent()
            .deletingLastPathComponent()
            .deletingLastPathComponent()
            .appendingPathComponent("Overcoil/OvercoilApp.swift")
        let text = try String(contentsOf: app, encoding: .utf8)
        let ignore = try XCTUnwrap(text.range(of: "ProcessSignals.ignoreBrokenPipe()"), app.path)
        let open = try XCTUnwrap(text.range(of: "ShellStore.open()"), app.path)
        XCTAssertLessThan(ignore.lowerBound, open.lowerBound)
        XCTAssertEqual(text.components(separatedBy: "ProcessSignals.ignoreBrokenPipe()").count, 2, "once, at launch")
    }
}
