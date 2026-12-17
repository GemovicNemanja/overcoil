# 0007 — Render native shells over a Rust application core

**Status:** Proposed
**Date:** 2026-09-22
**Supersedes:** —
**Superseded by:** —

## Context

`ARCHITECTURE.md` §2.2 leaves the desktop framework to a decision record, and §9.1 fixes what any choice
must deliver: a signed `Overcoil.app` whose native backend is the only client of the approval
channel, a human-presence assertion from `LocalAuthentication`, keyboard operation, VoiceOver
labels and focus management, and command Markdown and output rendered as inert content with no
privileged bridge exposed to rendered content. Decisions 0004, 0005, 0008 and 0009 have since
fixed the helper's registration, the peer check on the approval channel, the privacy grant and
notifications, all of them macOS mechanisms.

The design work produced the three core screens as artboards and as
[`spec/design/core-screens.md`](../design/core-screens.md), and a static HTML prototype under
`spikes/ui-prototype/` reproduces the artboards for clicking through. Neither is application code.

The owner's requirement is twofold: an app that can be used and tested on macOS now, and no
lock-in that would make Windows and Linux versions with full functionality a rewrite later. Three
shapes were weighed against §9.1 and §12:

1. **A native SwiftUI window over a Rust core.** Every §9.1 requirement is first-class; the
   window is macOS-only code.
2. **A web view shell** (Tauri, or a WKWebView wrapper) reusing the prototype. The whole interface
   becomes a script bridge, which is what §9.1 forbids for rendered content; accessibility and
   focus through a web view are second-class; a JavaScript toolchain joins a Rust and Swift bundle.
3. **A Rust-native toolkit** (egui, iced, gpui) for all platforms. One language, but the weakest
   assistive-technology support of the three, and accessibility is a release requirement.

What all three share is more decisive than what separates them: the background helper, human
presence, peer identity, secrets, protected-folder access, notifications, signing, install and
update are platform mechanisms in every case. A second platform reimplements those whatever the
window is written in. The portability that can be protected today is everything above them: the
application's state, behavior, strings and rendering model.

## Decision

**Go**: the application is a Rust core that owns everything except drawing, and one thin native
shell per platform draws it. macOS ships first with SwiftUI.

1. **The `app` crate is the application.** It holds the view models for every screen `ARCHITECTURE.md`
   §9.1 names, the actions a person can take, navigation, the protocol client, the
   approval-channel client, every user-visible string, and the inert document model that command
   Markdown and captured output are rendered into. It compiles and its tests run on Linux, with
   fakes behind the platform interfaces and a fake shell driving the actions. A macOS API that
   reaches this crate is a defect.
2. **State flows one way.** A shell sends actions to the core and receives state snapshots; it
   holds no state of its own beyond scroll positions, window geometry and focus. A shell contains
   no business logic, no protocol access and no strings beyond the operating system's own idiom
   (menu titles, window controls). What the core emits is enough to render every screen in
   [`core-screens.md`](../design/core-screens.md); claim provenance (author, routine, engine) is
   a semantic attribute of the state, so the dashed and solid panels are the core's decision.
3. **Inert content is a document model, never markup.** The core renders Markdown and captured
   output into a tree of paragraphs, spans, code blocks, escaped control sequences and link
   actions. A shell draws that tree with its native text system. No shell ever receives HTML to
   display.
4. **Platform mechanisms sit behind traits in Rust, one adapter crate per operating system.**
   Presence, peer identity, secret storage, background registration, notifications, protected
   access and process control are traits with a macOS implementation now
   (`LocalAuthentication`, audit-token code-signature verification, the login keychain,
   `SMAppService`, `UNUserNotificationCenter`, the privacy database probe). Their evidence is
   decisions 0004, 0005, 0008 and 0009 and the spikes behind them.
5. **The macOS shell is SwiftUI, with AppKit where SwiftUI cannot reach.** It is generated
   bindings to the core (a C ABI from the `app` crate, with Swift bindings generated at build
   time; the same generator serves other languages later), the window and navigation, native
   text views for the document model, sheets for human decisions, the open-URL handler of
   decision 0009, and nothing else. The Swift code that calls `LocalAuthentication` and opens the
   approval channel is the trusted backend `ARCHITECTURE.md` §4.5 names, and it forwards the assertion
   to the core rather than interpreting it.
6. **The first shell renders the three core screens as designed** — library, review with the
   approval moment, run result — plus the run sheet and the first-run steps, matching
   `spec/design/`, and it ships inside the signed bundle 0002 and 0003 lay down, built by
   `xcodebuild` around the Rust executables. This replaces the plan's minimal window; the
   headless trusted backend of the walking skeleton stays as the end-to-end test's client.
7. **Windows and Linux follow the same shape, later.** Each is its own decision record with its
   own spike, as `ARCHITECTURE.md` §12 requires, and each is exactly: one platform adapter crate
   implementing the traits of item 4, one thin shell generated from the same core bindings, a
   bundled Bash built for that platform, and its rows in the test matrix. The known substitutions
   are recorded now so nothing in the core is designed against them: Windows Hello and the
   Credential Manager for presence and secrets, a per-user service or scheduled task for the
   helper, Authenticode identity over a named pipe for peers, toast notifications; PAM or
   `fprintd` and the Secret Service for Linux, a `systemd` user unit, `SO_PEERCRED` plus an
   executable hash for peers, D-Bus notifications. Two macOS properties have no equal and the
   records for those platforms must say so: the team-scoped code-signature identity of the
   personal certificate, and the privacy grant, which simply does not exist elsewhere.
8. **The guarantee is mechanical.** Continuous integration builds and tests `app` on Linux on
   every pull request; the macOS job builds the Swift shell on pushes to `main`. A change that
   makes `app` fail to build on Linux is a red check, whatever it does on a Mac.

## Consequences

- **`ARCHITECTURE.md` §2.2's `app` row names the core and the shell separately**, §1.5 says which parts are
  portable and why, and §12's Windows and Linux entry names the recipe in item 7. The plan's
  minimal window becomes the SwiftUI shell over the core.
- **Two languages, one owner of behavior.** Swift is rendering and lifecycle; every test of what
  the app does runs in Rust on Linux. The cost is a binding layer, generated, and a build that
  runs `cargo` before `xcodebuild`.
- **The artboards and the HTML prototype are a visual contract, not a source.** Wonder's
  design-to-code path emits web components, which no shell here consumes; the SwiftUI views are
  checked against [`core-screens.md`](../design/core-screens.md) and the artboard renders.
- **A second platform is a bounded project**: an adapter crate, a shell, a Bash build and matrix
  rows. It is not free, and this record does not schedule it; it makes the size of the work
  knowable in advance and keeps the core from growing macOS assumptions in the meantime.
- **What this forecloses:** reusing the prototype's HTML, and shipping any surface through a web
  view. What it costs now: SwiftUI's own limits, met with AppKit where they bite, and one more
  generated layer in the build.
- **Undemonstrated and not claimed:** that the binding generator and the document model perform
  acceptably for a 1 MiB captured output, and that VoiceOver reads the rendered document model as
  the design requires. Both are checks for the first shell's pull request, on a Mac.
