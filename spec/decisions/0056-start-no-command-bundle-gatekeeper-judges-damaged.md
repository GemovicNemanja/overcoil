# 0056 — Start no command bundle Gatekeeper judges damaged

**Status:** Proposed
**Date:** 2026-12-18
**Supersedes:** 0028 in part: that a `bash` run without approval starts from its command's bundle whatever signs the bundled Bash
**Superseded by:** 0065 in part: that no command bundle starts while the bundled Bash carries a Developer ID signature

## Context

[Decision 0028](0028-give-each-command-its-own-privacy-identity.md) starts every `bash` run without
approval, and every `argv` one that resolves to the bundled Bash, from the command's own bundle,
`<support>/bash/commands/<command id>.app`: an `Info.plist` named after the command around an
unchanged APFS clone of the bundled Bash, so macOS names the run by the command's identifier. Its
spike signed the Bash with the owner's Apple Development certificate. Its observation 3 found that
macOS names such a bundle's program by the unsealed `Info.plist`, though `codesign --verify`
rejects the bundle (`code has no resources but signature indicates they must be present`): a
signature made for a lone executable seals no `Info.plist` and no resources.

[Decision 0047](0047-sign-releases-with-developer-id-and-trust-the-team.md) then signed releases,
the bundled Bash included, with Developer ID. On the first such releases every `bash` run without
approval failed before it started: the version probe reported `signal: 9 (SIGKILL)`.

**Observed**, on the owner's Mac (macOS 27.2, Apple silicon), with a small program that starts a
program with `posix_spawn` and the flags and disclaim call `overcoil_platform_macos::spawn` uses,
and the system log read with `/usr/bin/log`:

1. **A clone of the Developer ID-signed Bash inside an `.app` folder with that `Info.plist` is
   killed, disclaimed or not.** The same clone in the same folders without the `Info.plist`, and at
   a plain path, prints its version. So does a clone of the Apple Development-signed Bash of an
   earlier release inside the same bundle. Every clone carries the `com.apple.provenance`
   attribute a file written by a downloaded app gets, which can't be removed, so it isn't what
   differs.
2. **Gatekeeper kills it.** For the killed process `syspolicyd` logs `Evaluation needs to prompt
   independent of scan` for team `8XXACAU7T2` and identifier `dev.overcoil.bash`, then `present
   prompt: type=BundleIntegrity`, and `Terminating process due to Gatekeeper rejection`; the kernel
   logs `ASP: Security policy would not allow process`. The prompt is a dialog on the person's
   screen saying the app is damaged, whose Move to Trash button moves the bundle to the Trash.
3. **The owner's own runs met the same.** The log of the failing runs holds the same rejection for
   the bundle of each, and `moved ... to trash` from `CoreServicesUIAgent`; two copies of that
   bundle lay in the Trash. One reproduction raised the dialog once more on the owner's screen.
4. **Nothing static tells the two signatures' bundles apart.** `codesign --verify --strict` and
   `spctl --assess --type execute` reject both bundles alike, without starting anything. What
   differs is the leaf certificate: Gatekeeper judges the integrity of a bundle whose program
   carries a Developer ID Application signature, and lets one with a development signature start.

The `runtime.privacy_grants` probe starts each command's bundle the same way, so it raises the
same dialog. No bundle can be made whole without signing it again, which 0028 rules out, so
Gatekeeper's verdict can only be avoided by not starting the bundle.

## Decision

**With a Developer ID Application signature on the bundled Bash or a failed signature check,
runs without approval and built-in probes skip command bundles. Running the bundled Bash needs
approval.**

1. **The signature decides, read without starting anything.** The runtime asks once, from the
   bundled Bash's signature on disk, whether it satisfies `anchor apple generic and certificate
   1[field.1.2.840.113635.100.6.2.6] exists and certificate leaf[field.1.2.840.113635.100.6.1.13]
   exists` (`overcoil_platform_macos::peer::developer_id_signed`). A match or an error rules
   out the bundle (`unapproved::Platform::refuses_bundle`); an
   ad-hoc, Apple or development signature lets the bundle start, as 0028 has it. A new bundled Bash
   comes only with a new runtime, so the answer holds for the runtime's life.
2. **Such a run needs approval.** A `bash` block, and an `argv` executable that resolves to the
   bundled Bash, are refused at the admission gate with `not_approved` and the reason the admission
   state gives, as when the bundle can't be written, with a message explaining the signature rule. `needs_approval`
   covers a `bash` block, an absolute path to the bundled executable and the literal program
   `bash` when the bundled directory at the front of `PATH` supplies it. An approved run starts the bundled
   Bash itself, under its admission, as before.
3. **Leave existing bundles in place.** The runtime writes no command bundle. Archiving a
   command still removes its bundle and its records.
   An `argv` run without approval whose executable, or the interpreter its `#!` line names,
   resolves inside any command's bundle, its own included, is refused as in 2
   (`unapproved::Starter::in_refused_bundle`), and so is a profile's doctor probe whose
   program or direct interpreter lies there. An absolute program path inside a command's
   bundle also sets `needs_approval`.
4. **The privacy probe asks only from the shared copy**, which lies outside every bundle.
5. **A run of another program is unchanged.** An `argv` run of the person's own program needs no
   bundle and still runs without approval.

This is a stopgap: a later record decides how a command's bundle is made one Gatekeeper accepts.

## Consequences

- **An approved `argv` run keeps its resolved executable.** If it explicitly uses a leftover
  bundle or a script with an interpreter there, Gatekeeper can still reject it and show a dialog.
- **On a release, every `bash` command needs approval**, though it uses nothing Overcoil adds,
  until a later record lets its bundle start. The owner's Apple Development builds keep 0028's
  behavior.
- **The check trusts the certificate, not Gatekeeper.** If a later macOS judges a bundle around a
  development or ad-hoc signature the same way, the dialog returns for those builds; if it stops
  judging Developer ID bundles, runs need approval that wouldn't have to. Neither is observed.
- **The privacy probe omits per-command grants** while runs without approval skip those bundles.
  Existing grants can remain until the command is archived.
- **What changed with it.** `spec/policy/approval.md`, `spec/storage/layout.md` and
  `spec/protocol/operations.md` (`runtime.privacy_grants`); `crates/platform-macos/src/peer.rs`;
  `crates/runtime/src/unapproved.rs`, `gates.rs`, `doctor.rs` and `platform.rs`.
- **Unverified:** an Intel Mac, another macOS release, and whether Gatekeeper treats a Mac App
  Store or other distribution signature as it treats Developer ID.
