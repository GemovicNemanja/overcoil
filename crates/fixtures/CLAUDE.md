# Agent rules — fixtures

The `fixtures` crate, package `overcoil-fixtures` imported as `overcoil_fixtures`, loads the conformance fixtures under `spec/` for the workspace's tests. It implements the fixture convention in `spec/README.md`: one manifest per group, five input forms, generated inputs checked by SHA-256, every case run and every failure named. It is a development dependency only and is not a module in `ARCHITECTURE.md` §2.2.

## Purpose

- Find `spec/` from any workspace crate and load a manifest, failing on a missing or empty corpus.
- Build a case's input bytes from the `text`, `json`, `file`, `base` plus `edits` and `generate` forms.
- Run a check over every case and report every failing case at once.
- Round-trip a JSON value through a serde type, normalize one against an expected value, and compare a code enum's variants with a schema or registry list.
- Read the run outcome words of `spec/design/core-screens.md` (Run outcomes), the row word of each run state and of each task outcome, so every crate that says how a run ended is checked against one home (`words`).
- Write the executables tests start (`executable`) from a short-lived `/bin/sh`, so the test's own process never holds the file open for writing and Linux never refuses to start it as busy.
- Find a Bash 5 for tests that start one (`bash`): the pinned build in `target/bash/dist/` when `make bash` has run, otherwise `/bin/bash` or `/usr/bin/bash` when it is Bash 5, otherwise a reason that `locate_or_skip` prints as `SKIPPED`.

## Boundaries

- **Owns:** fixture discovery, input construction, the JSON Pointer helpers the `json`-base manifests need, the comparison helpers tests share, the executables tests start (`executable`) and the Bash they start (`bash`).
- **Depends on:** `serde`, `serde_json` and `sha2`. No workspace crate, so every crate can use it in tests without a cycle.
- **Must not depend on:** any `overcoil-*` crate.
- **Platform code:** none.
- **Sign-off gates:** none. Changing how fixtures are read never changes a contract, but a helper that silently skipped a case would weaken every conformance test, so a change here is reviewed like a test change.

## Public API

- `spec_dir`, `spec_path`, `spec_json`, `spec_text`: paths and documents under `spec/`.
- `Manifest::load(area, group)`, `Manifest::input_bytes`, `Manifest::file`, `Manifest::document`, `Manifest::cases`.
- `Case`: `name`, `covers`, `input()`, `expected()`, `member()`.
- `check_cases`, `Failures`: run every case, collect every failure.
- `round_trip`, `normalizes_to`, `enum_matches`, `variant_strings`, `member_names`, `pointer`, `set_pointer`, `sha256_hex`.
- `words::{run_outcomes, RunOutcomes}`: the Run outcomes words, read from the design contract.
- `words::straight_apostrophe(text)`: the first word that writes its apostrophe straight, where the runtime's messages, the format diagnostics and the engine's findings set `’` (`spec/protocol/errors.md`, messages); the format, engine and runtime tests check their messages with it.
- `bash::{locate, locate_or_skip, built_bash, Located, Origin, SYSTEM_BASH}`: the Bash a test starts.
- `executable::write(path, text, mode)`: a file a test starts, written and given its mode.
- `signing::{sign, verified}`: a fake platform's stand-in for signing a command's bundle and checking its signature.
- `Error`: every way a manifest or a passage a test reads can be wrong. A loader error means the manifest is wrong, not the implementation.

## Internal patterns

- This is library code, so it returns errors and never panics; the tests that call it unwrap.
- Reads happen only when a test asks. Nothing is cached or copied.
- `CARGO_MANIFEST_DIR` of this crate resolves `spec/`, because every crate sits at `crates/<crate>/`.

## Test expectations

- Unit tests in `src/lib.rs` cover every input form, every error variant a manifest can trigger, the digest check, and the comparison helpers. They read `spec/format/fixtures/` as read-only data. `src/words.rs` reads the Run outcomes words from the design contract and refuses a passage without them. `src/executable.rs` writes text a shell or `printf` could reinterpret and checks it arrives unchanged with its mode and starts, that a second write replaces it, and that a path it can't write or a text holding a NUL is an error.
- No test here is macOS-only or ignored.

## Gotchas

- An `edits` entry whose `replace` string occurs zero or several times is a manifest defect. Report it as one; never pick an occurrence.
- A `generate` input can be megabytes. Build it once per case and pass bytes, never a path.
- `json` inputs are serialized compactly for byte-level tests; a test that wants the value uses the `json` member directly.
- The `policy` and `scheduling` manifests edit `json` bases with JSON Pointer assignments (`set`), which is a different edit form from the `base` plus `edits` text form. `set_pointer` serves the first; `input_bytes` the second.

## When to update this file

- `spec/README.md` changes the fixture layout, an input form or a loading rule.
- A helper is added or its failure modes change.
