# Engineering principles

The rules Overcoil's code is held to: what it never does, the architecture principles every crate
follows, the coding standards and the testing discipline. The code and the specifications cite
them as `ENGINEERING.md` §4 and the like, so the section numbers are stable and skip the parts
that cover the private workflow.

## 2. North star and non-goals

**Goal.** Overcoil is the engine that lets a person's agents create and run commands on their Mac, and lets the person run them from Raycast, a Stream Deck or by asking their agent. A coding agent captures a procedure as a command file, one Touch ID approves each version, and one local runtime runs it on demand or on a schedule, keeps the results, and turns corrections into checked revisions.

**Non-goals.**

- Nothing from `ARCHITECTURE.md` §12. Don't scaffold later capabilities, add extension points "for later", or stub runners that aren't in scope.
- No model inference inside the runtime. Commands may call agent CLIs; Overcoil itself never calls a model.
- Not a sandbox. Never describe approval, preview or validation as isolation or proof of safety.

---

## 4. Architecture principles

These hold everywhere. Code that violates them is wrong by default. A genuinely necessary exception needs a decision record in `spec/decisions/`.

1. **Human decisions are app-only.** Approving a version (one Touch ID, with its run setting, its schedules and the saved secrets it uses), confirming a `touch_id` run, saving, importing, replacing and deleting secrets, pausing and resuming schedules, disabling, enabling, archiving and restoring a command, client enrollment and disconnection, root registration, output folder registration and removal, retention, changes to a profile an approved command uses, and lockdown recovery reach the runtime only through the app's approval channel (`ARCHITECTURE.md` §4.3–§4.7, `spec/policy/approval.md`), except that a narrowing the settings file asks for which deletes nothing and cuts nothing off applies on save, as below. So do the decisions composed commands add (`ARCHITECTURE.md` §4.9): re-acknowledging flows after a child changes, taking an offer, answering a waiting step and skipping a flow's clean-up steps when cancelling it. The app offers that last one (`decision.skip_cleanup`) only on its Skip clean-up page, opened from a stopping flow's row in the menu, so without the person a flow's clean-up steps always run after a cancellation (`spec/policy/decisions.md`, `spec/design/core-screens.md`). So do granting a client `runs.observe_scheduled` or the CLI access to every run (`ARCHITECTURE.md` §9.3, §4.7) and allowing an agent host to run commands without approval, when connecting it or later, which no client may ask for (`ARCHITECTURE.md` §4.3, `spec/policy/approval.md`). A client may ask for one of those profile changes, `runs.observe_scheduled`, access to every run, an artifact's deletion or protection, a routine state reset, a root’s or output folder’s registration, less retention, a secret import or saving a value typed into the command line with a request, which decides nothing and expires after 7 days: only the person's answer in the app decides (`spec/policy/decisions.md`, requests). An import's request names a file, its keys and the slots, never a value, and the runtime reads the file only once the person approves it with Touch ID; a typed value's request names its slot, and the runtime holds the value in memory only until the person saves it with Touch ID or the request ends. An agent changes a profile no approved command uses itself, since nothing approved reads it. The CLI, MCP and shims never gain a path to them: no flags, tokens, environment switches, settings-file values or test hooks in release builds. The settings file holds every default and decision a person may change, and no gate trusts a value it reads there (`ARCHITECTURE.md` §8.6, `spec/storage/settings-file.md`). A preference in it (notifications, the running cap, keeping the Mac awake, the menu bar icon, opening at login, the appearance, the agent a run is handed to and the like) is no human decision: it applies when the person or their agent saves the file. A safety value in it is only a proposal. One that narrows applies on save as a signed record with no presence, as pausing a schedule narrows without one. One that widens, and one that narrows by deleting kept data or cutting off access (less history kept, metadata only, a folder removed, a client disconnected, a capability withdrawn: each key `spec/storage/settings.json` marks `tighten_needs_presence`), takes effect only when the person approves it with Touch ID in the app, which appends the signed record. The value in force of every safety setting is the signed chain's, never the file's. Whether a command needs no approval is an engine-resolved fact from its file and the runtime's records, never a client's claim.
2. **One runtime owns execution and durable state** (`ARCHITECTURE.md` §2.1). Clients never spawn commands or write the store.
   The signed app alone edits agent configurations.
3. **The `format` module is pure.** Bytes in; structure, spans, diagnostics and digest input out. No I/O, clock or environment access (`ARCHITECTURE.md` §3.8).
4. **The runtime adds no inference.** Commands call agent CLIs like any other program (`ARCHITECTURE.md` §1.3).
5. **Parity outside human decisions.** Everything a person can do that isn't a human decision is reachable from the CLI and MCP (`ARCHITECTURE.md` §9.2–§9.3).
6. **Honest claims.**
   - Never label a command safe, verified or sandboxed because it validated, previewed or exited 0.
   - Never describe a run without approval as contained or limited. Report the saved secrets, the profiles and any Full Disk Access its file gives it, and say plainly that its `low` risk is the author's word (`ARCHITECTURE.md` §4.3, §4.8).
   - Keep process outcome separate from task outcome, and author statements separate from engine-resolved facts (`ARCHITECTURE.md` §4.8, §7.1).
7. **Fail closed.** Missing, corrupt or unverifiable policy blocks dispatch. Never fall back to a cached definition, a plaintext secret or a default grant (`ARCHITECTURE.md` §4.2, §4.6, §8.4).
8. **Secrets stay out.** Secret values never reach logs, argv, generated source, plans, diagnostics, fixtures, snapshots or test output. Tests use fake slots (`ARCHITECTURE.md` §8.4–§8.5).
9. **Platform code stays behind interfaces.** macOS process, permission, notification, keychain and LocalAuthentication calls live in platform modules. Portable crates build and test on Linux (`ARCHITECTURE.md` §1.5, §2.2).
10. **Contracts before code.** When a spec is missing, ambiguous or wrong, stop and propose the spec change instead of coding around it.
11. **File over app**, as the block below states. The two agree: approvals, grants and secrets are trust decisions about the person's files, so they stay out of them.
    A command version that needs no Touch ID requires no approval or manual confirmation.
    Separate decisions such as deleting a secret or disconnecting a client keep their
    own requirements.
    Keep trust decisions, local approvals, grants and private keys outside the file.
    Apply `spec/policy/eligibility.md` to every source, flow and invocation.
    A low-risk command never asks for approval, a confirmation, Touch ID or a signing
    notice, on creation or on any edit, on demand, on a schedule or on a button, also when
    it uses a saved secret, names a profile or works in a protected folder. A high-risk
    one always needs approval, `low` and `high` are the only labels to write, and a flow asks only where a step does. The rule is about
    commands: secret values, clients, folders, trust and looser settings stay the person's
    decisions, and a stricter setting the person chose holds. A run gets only the access
    its file names, and its record says what. `approval.needed_when.access` is the person's one
    choice to be asked again, shown in setup and off by default.

<!-- file-over-app: begin -->
**File over app.** The person's files are complete without the app: everything the person or
their agents define lives in plain files, in a format with a published specification, that any
editor can read and change. The app is a view and a helper over them.

1. **The files hold every definition and every value the person sets.** State outside them holds
   only caches of the files, the machine's own bookkeeping, trust decisions about the files,
   secret values and history.
2. **Every piece of state outside the files has a class,** a reason, a statement of whether
   altering it is detected, and the decision record that chose them. The class says what losing
   it costs:
   - *rebuildable*: rebuilt from the files with the same result; losing it costs time;
   - *disposable*: losing it costs history, speed or a question the person answers again, never
     a fact the files hold;
   - *authoritative*: losing it is repaired neither from the files nor by asking once; the product
     fails closed or shows the loss, never a grant or a success. Allowed only for a trust decision
     that any process able to write the files could otherwise forge, a secret value, or a record
     of something that happened which the files cannot reconstruct.
   Losing any piece never loosens anything. A piece whose alteration is not detected says so and
   names the threat-model section that accepts it. The product says which classes it allows;
   allowing another is a change to this rule. A product may keep a state register that lists every
   piece; one that does keeps it complete, and the state-register check enforces it. A product
   without a register is not out of compliance.
3. **Hand edits are first-class.** Any editor may change any file at any time. The app detects,
   validates and records the change, never prevents it, and never reverts it without the person.
   An automatic write changes only the bytes it targets. A hand edit that would loosen a value the
   product keeps out of force until the person confirms it waits for the person in the app; it is
   neither applied nor discarded silently.
4. **Invalid stays visible.** A file that is invalid, unreadable, of a newer version or unavailable
   is shown with its diagnostics. It is never replaced by a cached copy, read as empty or dropped.
5. **Nothing derived is stored as truth.** Computed values are recomputed from the files. They are
   never written back as facts or kept as the only copy.
6. **No lock-in.** No account, no server, and no format without a published specification, inside
   the files or out. Copying or restoring files carries definitions, never trust. Uninstall and
   cleanup never remove or rewrite the person's files; in another program's file they change at
   most the entries the product added.
7. **Weakening this rule is gated.** A change to this text, new state outside the files, a changed
   class, or code that departs from it needs the owner's explicit sign-off under the Rules gate.
<!-- file-over-app: end -->

12. **Ship procedures as commands.** Across Overcoil, express each procedure the product
    supplies as an ordinary, editable Markdown command or flow. Use the same runtime,
    scheduling, approval, history and repair paths as for a command the person or their agent
    wrote. When instances need independent schedules or repairs, give each its own command.
    Keep the working file accessible to the person and their agents. A repair changes that
    file so subsequent runs use the revision once eligible. Preserve edits across restarts
    and updates.

    The app may offer controls over these files and omit internal commands from the default
    list. Keep them discoverable for inspection and repair. Always surface failures and
    decisions that need the person. Visibility and origin confer no trust or extra access.

    Keep native code to the mechanisms that make commands possible, including enforcing
    policy, obtaining human decisions, platform access and rendering. When adding or changing
    a feature, check which parts can be commands. If a procedure needs a dedicated mechanism,
    explain why a command cannot do the work and follow this section's exception process.


---

## 5. Coding standards

- **Toolchain.** Rust edition 2024, with the toolchain pinned by `rust-toolchain.toml`. The workspace `Cargo.toml` sets the resolver, plus the edition, `publish = false` and the workspace lints, which every crate inherits with `edition.workspace = true`, `publish.workspace = true` and `[lints] workspace = true`. `cargo fmt` is authoritative. `cargo clippy --workspace --all-targets -- -D warnings` must be clean.
- **Crates.** Workspace packages are named `overcoil-<crate>` and live in `crates/<crate>/`, where `<crate>` is the module name from `ARCHITECTURE.md` §2.2, so no package shares a name with a crates.io package in dependency specifications, `cargo tree -p` or `cargo update -p`. Rust code imports a crate as `overcoil_<crate>`.
- **One product version.** The workspace `Cargo.toml` sets `[workspace.package] version`, which every crate inherits with `version.workspace = true`. Every executable reports it from `env!("CARGO_PKG_VERSION")`, never from a literal, and `scripts/version.sh` reads the same line for the bundles' `CFBundleShortVersionString`, with `git rev-list --count HEAD` as `CFBundleVersion`. An update tells releases apart by it (`spec/protocol/transport.md`, version negotiation), so every release raises it.
- **`unsafe`** only inside platform modules. The workspace lints deny `unsafe_code`, so a platform module opts in with `#[expect(unsafe_code, reason = "...")]`, and every block gets a `// SAFETY:` comment stating the invariant it relies on, which the workspace lint `clippy::undocumented_unsafe_blocks` enforces. All other crates use `#![forbid(unsafe_code)]`.
- **Errors.**
  - Library crates return typed errors.
  - No `unwrap`, `expect` or `panic!` on any path reachable from user input, files, IPC, the environment or the OS. `expect` is allowed only for a true internal invariant, with a message naming it and `#[expect(clippy::expect_used, reason = "...")]` on the enclosing function or statement.
  - Tests may unwrap, expect and panic.
  - Lints enforce this rule. The workspace denies clippy's `unwrap_used`, `expect_used`, `panic`, `todo` and `unimplemented`, and the root `clippy.toml` allows unwrap, expect and panic in tests. Clippy counts `#[test]` functions and `#[cfg(test)]` modules as tests, but not a helper function at the top level of an integration test module: put such a helper in a `#[cfg(test)]` module, or give it an `#[expect(...)]` naming the lint and the reason.
- **Suppressions.** Every `#[allow(...)]` or `#[expect(...)]` names the lint and gives the reason on the same line.
- **Swift and `xcodebuild`**, in `apps/macos/` only.
  - The bindings are generated: the `app` crate's view models, actions and document model carry `uniffi` derives beside their `serde` ones, `scripts/macos-bindings.sh` builds the crate as a static library and generates `OvercoilCore.swift` and the XCFramework from it, and nothing generated is committed. A Swift type for a view model is never written by hand.
  - Swift holds rendering and lifecycle only: no strings a person reads beyond the platform's idiom (the core's `strings` module is their home), no decisions, no protocol access, no fallback. Identifiers that cross the boundary as strings are echoed, never compared.
  - The package manifest is tools version 6.0 in the Swift 5 language mode, the deployment target is macOS 15.0 and the architecture is arm64 (decision 0004). The Xcode project never signs (`CODE_SIGNING_ALLOWED = NO`); signing is `scripts/sign-app.sh`, bounded, with `OC_SIGN_IDENTITY`.
  - SwiftUI views take names that keep clear of the generated records (`ResultWindowScreen` beside the core's `ResultWindowView`), and `OvercoilCore.Document` is qualified where the platform has a `Document` of its own.
  - Tests run through `make test-shell`, and the offscreen screen snapshots through `make snapshots`, with no app host, and nothing in a test launches the app, opens a window on the screen or shows a dialog.
- **JavaScript and Node.js**, in `plugins/stream-deck/` only (decision 0026).
  - The plugin is plain JavaScript modules run by Stream Deck's own Node.js 24: no npm package, no `package.json`, no lock file, no build step and no transpiler. It uses Node's built-in modules, `WebSocket` client and test runner, and nothing else.
  - The plugin reaches Overcoil only by starting the command-line tool as `spec/export/stream-deck.md` states. It holds no credential, opens no socket of Overcoil's, reads nothing under `<support>`, starts no shell and keeps, logs and shows none of a run's output.
  - Every word it shows lives in `bin/words.mjs`, with `’` for the apostrophe. Key settings, `ui/key.html`, take every word and every decision from the plugin's view (`bin/settings.mjs`) and hold none of their own; their script is a classic script, since a page Stream Deck loads from a file may not import modules.
  - Its type is Inter: key settings load the faces with `@font-face` from the plugin's own `fonts` folder, which holds Inter 4.1's regular, medium and semibold faces, the same files as `apps/macos/Overcoil/Fonts`, with their `LICENSE.txt`. The key images name Inter first; Stream Deck draws them in the system's face where it has no Inter.
  - Its glyphs are Wonder's icons (aquila-lab/wonder-icons, MIT), as the app's are: `bin/images.mjs` holds each on its own grid, Wonder's filled outlines on 16 beside the Touch ID fingerprint, Lucide's, stroked on 24, and the repository's `THIRD_PARTY_NOTICES.md` holds both notices, which `scripts/assemble.mjs` copies into the plugin folder, refusing to assemble without it. No other glyph comes from Lucide or anywhere else.
  - Its manifest's `Version` is the product version followed by `.0`, which its tests check, so a release that raises the product version raises it too. `scripts/pack-stream-deck.sh` assembles and zips the installer into `target/stream-deck/`, which `make app` and `make release` embed in the bundle.
  - Tests are files `plugins/stream-deck/test/*.test.mjs` run by `make test-plugin`, offline and with no clock-dependent waits: a key's timers are injected, the tool is the stand-in `test/fake-overcoil.mjs`, and Stream Deck is the stand-in server in `test/support.mjs`. Nothing in a test installs the plugin, opens the Stream Deck app or starts the installed `overcoil`.
- **Dependencies.** Add only what the change needs, with `Cargo.lock` committed. A new dependency that brings native code, network access, cryptography or a build script is justified in the pull request's Why section.
- **Comments** explain why, never what. They never mention tickets or pull requests.
- **No emoji** in the repository or in commit messages: source, specs, fixtures, docs and comments.
- **Apostrophes.** The app's own sentences, the runtime's messages, the `format` area's diagnostics and the engine's findings set the apostrophe as `’`, written `\u{2019}` in a Rust string literal (`spec/protocol/errors.md`, messages). Tests find a straight one with `overcoil_fixtures::words::straight_apostrophe`. The messages the CLI and the MCP adapter write themselves are outside this rule.
- **Say it once.** Every fact has one home, and everything else points at it.
  - A shape is declared once and referenced. A subschema that appears twice becomes a definition.
  - A document links to the schema or registry that holds a shape or a mapping; it never restates it.
  - A fixture pins behavior no schema or registry states. Where a registry already carries a mapping, a test walks the registry instead of taking a case per entry.
  - Captured output is committed only when a claim rests on it, and never when it restates its own input.

  Cover a rule and the boundaries around it, not every value that obeys it. A pull request that adds a file, a case or a captured artifact can say which claim would be unprovable without it.
- **Verify every symbol.** Any type, function, flag, error code or path written into a spec, doc, error message or example must exist; grep before you write it.
- **Remove what no longer serves a purpose.** Remove code, dependencies, configuration,
  commands, settings, controls, protocol fields and documentation when they lose their
  last use. Clean up their callers and references in the same change. Apply this rule
  to dead remnants you find in the area you touch. Check all supported consumers first.
  Reading older data, migrating it or enforcing an invariant is a current use.
  Preserve the person's files and the evidence those checks need.
  The only exception for an inactive item is a confirmed return in a specific later
  release. Record what will use it, why it must stay and which release will restore it.
  Recheck at that release or when the plan changes. Remove it if the commitment lapses.
  A possible future use is insufficient.
- **Describe what exists.** No "coming soon", "not yet implemented", "for now" or other status hedges in specs, docs or comments. If something is absent, say so plainly.

---

## 6. Testing discipline

- **Every new code path gets tests in the same pull request.**
- **Invariants arrive with their behavior.** The `ARCHITECTURE.md` §10.2 invariants become tests in the pull request that introduces the behavior they protect, not in a later clean-up.
- **Unit tests are offline, deterministic and fast.** They use no network, real keychain, real launchd, clock-dependent sleeps or personal files. Inject fakes at the platform interfaces instead.
- **Time bounds stay off the clock.** A test of client code that waits within a time bound, such as the `runtime_starting` retry, gives it either a bound no test reaches, when it counts the attempts made before the answer changes, or a bound the first refusal already passes, when it checks what happens after the bound. Only the pure policy's own test covers the bound's edges, without a clock (`overcoil_protocol::starting::StartingRetry::allows`). A count asserted against a short real bound fails on a slower machine.
- **A crate's integration tests are modules of its one test executable.** Add them as a file in `crates/<crate>/tests/it/` declared with `mod <name>;` in `tests/it/main.rs`, which the crate's `Cargo.toml` names after the crate as a `[[test]]`, never as a new file directly under `tests/`: cargo links each of those into an executable of its own, tens of megabytes each, and a workspace of them fills the disk. The modules share one process, so a temporary directory is named apart from every other module's, not by the process ID alone, and a test that signals its own process lives in a second executable, as the `cli` crate's `tests/signals/` does.
- **A script a test writes and then starts is written with `overcoil_fixtures::executable::write`.** On Linux a file written in the test's own process fails to start now and then while other test threads start processes; the helper's module says why and how it avoids that.
- **macOS integration tests are opt-in.** They live in a module named `macos`, declared as `#[cfg(target_os = "macos")] mod macos { ... }`, are `#[ignore]`d, run explicitly with `make test-macos`, and are listed in `spec/testing/integration-tests.md`, which also says what may be one. `make test-macos` selects them by the `macos::` in their path, so no other module name, a test file's included, may end in `macos`.
- **Fixtures are the source of truth.** Conformance fixtures under `spec/` are loaded by tests, never copied into them. `spec/README.md` says where they live and how tests load them. A fixture earns its place by pinning something no schema or registry states (§5).
- **Never weaken a check to get green.** Don't loosen a test, assertion, threshold, lint or type. A red check is information; fix the cause. A flaky test is fixed, or quarantined with `#[ignore = "quarantined: <issue link>"]` outside any `macos` module, where neither `make test-macos` nor any CI job runs it. It is never retried until it passes.
- **A spec ahead of the code.** When a spec change adds names the crates' types don't define, a test that compares a type with the spec sets them aside only in a named list beside it, with the reason. The test asserts that each name is in the spec, keeps every other comparison whole, and fails once the type gains the name, so the list goes with the implementation. A case it can't run is checked as far as it can be, never skipped.
- **Destructive behavior is tested only against disposable fixtures.** Never use production services, real credentials or personal data.

---
