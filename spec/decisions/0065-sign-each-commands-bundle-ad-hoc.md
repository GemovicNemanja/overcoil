# 0065 — Sign each command's bundle ad hoc

**Status:** Proposed
**Date:** 2026-12-22
**Supersedes:** 0028 in part: that the runtime signs nothing and a bundle's program keeps the bundled Bash's signature; 0056 in part: that no command bundle starts while the bundled Bash carries a Developer ID signature
**Superseded by:** —

## Context

[Decision 0028](0028-give-each-command-its-own-privacy-identity.md) starts every `bash` run without
approval from the command's own bundle, `<support>/bash/commands/<command id>.app`: an `Info.plist`
named after the command around an unchanged clone of the bundled Bash, so macOS keeps one command's
privacy grants from every other. Releases are signed with Developer ID
([decision 0047](0047-sign-releases-with-developer-id-and-trust-the-team.md)), and
[decision 0056](0056-start-no-command-bundle-gatekeeper-judges-damaged.md) records that Gatekeeper
judges such a bundle damaged: the Bash's signature was made for a lone executable and seals neither
an `Info.plist` nor resources. macOS kills the process and shows a dialog that offers to move the
bundle to the Trash. 0056 therefore starts no command bundle on a release, so there every `bash`
command needs approval.

A bundle signed as a whole isn't damaged. Only the person's own Mac can sign one per command, and
the runtime never holds the team's key.

**Observed**, on the development Mac (macOS 27.2.1, build 26B131, Apple silicon) and without starting any
bundle, around the bundled Bash of release 0.10.3, which carries a Developer ID signature:

1. **`codesign --sign -` seals the bundle as a whole.** With `--force --options runtime --identifier
   dev.overcoil.run.<id> --timestamp=none` the result has that identifier, no team, the flags
   `adhoc,runtime`, a bound `Info.plist` and sealed resources, and passes `codesign --verify
   --strict`. A changed `Info.plist`, a changed program, an added file and the unsigned original
   each fail the strict check.
2. **Signing is deterministic.** Thirty signings of the same bytes at thirty paths gave one code
   directory hash.
3. **The hash is the bundle's designated requirement**: `cdhash H"..."`, where the team's signature
   gives one that names the team.
4. **It needs no developer tools there.** `codesign` signed with `DEVELOPER_DIR` naming no folder and
   with `CODESIGN_ALLOCATE` naming no program. `/usr/bin/codesign_allocate` is a stand-in that
   looks for the developer tools, and `codesign` didn't use it.
5. **It is quick and small.** A signing took 53 ms at the median and 101 ms at most, a strict check
   as a process of its own 21 ms, and a bundle takes 1.2 MB.

0028's observation 3 did start one ad-hoc signed bundle, on the development Mac, which its spike built in a
terminal around a Bash with a development signature: macOS named it by its identifier and stored its
code directory hash as the requirement.

**One start, seen on 22 December 2026** on the development Mac (macOS 27.2.1), from a coding agent's
shell and not from Overcoil's runtime. The bundle held a byte copy of the Developer ID-signed Bash
of the installed 0.10.3 and the `Info.plist` this record describes, under a test identifier. It was
signed with the arguments of observation 1, passed the strict check, and was started once with
`posix_spawn` and its responsibility disclaimed. It printed its version and exited 0, with no dialog
and no rejection. `syspolicyd` assessed the bundle and the kernel logged `exec, allowed`.
`syspolicyd` also logged `was allowed: 0, show prompt: 1` for the bundle and for the test's own
unsigned program, and both ran. On the same Mac, 0056's shell test on 18 December, with a
bundle whose program kept the Developer ID signature, did raise the damaged dialog.

**Not observed.** That start says nothing of the rows below. The owner's release walk on the
notarized build answers the first four, as `spec/testing/matrix.md` has it
(`bundles-start-on-a-release` and `run-identity-per-command`):

| Question | Result |
|---|---|
| The installed runtime of a notarized release starts a command's bundle with no dialog | Not run |
| macOS names a run by `dev.overcoil.run.<id>` and the command's name, and a grant reaches only that command | Not run |
| The grant holds across a runtime restart, and is asked again after a rename | Not run |
| Archiving removes the grant, and `runtime.privacy_grants` names it without a dialog | Not run |
| The same holds for a release downloaded with a browser, where the walk installs a local copy | Not run |
| The grant is asked again after an update brings a new bundled Bash | Not run |
| A bundle is signed and starts on a Mac without developer tools | Not run |
| The same holds on macOS 15, the oldest release Overcoil supports | Not run |

**macOS 15 stays unverified**, and so does a Mac without developer tools: the walk's Mac has them.
A disposable virtual machine (`spec/testing/virtual-machines.md`) could show both and isn't required.

## Decision

**The runtime signs each command's bundle ad hoc, as a whole, on every build, and starts a run without
approval only from a bundle whose signature it has verified.**

1. **What is signed.** The runtime makes the bundle in `<support>/bash/commands/.signing/`: the
   `Info.plist` 0028 describes and the bytes of `<support>/bash/bash`. Those bytes must first pass a
   strict signature check of their own with the bundled Bash's code directory hash, so a changed Bash
   is never given a sound signature. It then runs `/usr/bin/codesign` with the arguments of
   observation 1, from `/`, within a time bound. Its environment holds only
   `CODESIGN_ALLOCATE=/usr/bin/false`: on a release whose `codesign` did need the helper, signing
   fails instead of offering to install the developer tools. `--sign -` uses no key and no keychain.
2. **What is checked.** Before every run, `SecStaticCodeCheckValidity` must accept the bundle strictly
   and for every architecture, its identifier must be the command's, it must carry no team, its
   `Info.plist` must be byte for byte the one the runtime writes, no folder or file of it may be a
   link, and its code directory hash must be the expected one.
3. **The expected hash is computed, never stored.** Anything of the person's can sign ad hoc, so a
   sound signature proves nothing about who made the bundle. The first time a runtime needs a
   command's bundle, it signs one afresh and keeps the hash in memory. A bundle on disk with that hash
   stays, so macOS keeps its grants; any other, one an earlier release left included, is replaced
   whole by a rename.
4. **The refusal of 0056 is the fallback.** When a signing fails, or its signature doesn't hold, runs of
   the bundled Bash need approval, `needs_approval` says so, the privacy probe asks only from the
   shared copy, and no command bundle is started. The runtime signs one trial bundle, which it never
   starts, before the first such answer, so a listing and the gate agree. A run requested after a
   failure tries again. The signature of the bundled Bash no longer decides.
5. **A bundle no signature seals is never started** without approval or by a probe: an `argv`
   executable or `#!` interpreter inside one is refused, as 0056 has it.

**Rejected:**

- *A requirement that names only the identifier*, given to `codesign`, so grants would survive a new
  Bash. Any program could sign itself ad hoc under that identifier and satisfy it.
- *Storing the hash beside the bundle.* It would add state another process can rewrite, for the cost
  of one signing per command and runtime.
- *Calling the Security framework's signer*, which has no public interface.

## Consequences

- **A grant follows the bundle's exact bytes** (observation 3), so macOS is expected to ask for a
  command's grants again when an update brings a new bundled Bash, and when the command is renamed,
  since its `Info.plist` carries the name. Leaving the name out would keep the grant across a rename,
  and dialogs would then have only the identifier to show.
- **Builds signed for development change too**: grants given to their bundles under the team's signature
  are expected to be asked for once more.
- **The runtime starts one more system tool**, once per command and runtime and again when a bundle
  must be replaced. A signing that hangs holds the request for the bound, 10 seconds.
- **The check trusts the signature, not Gatekeeper.** Nothing static tells whether macOS will start a
  bundle. If a macOS release rejects ad-hoc bundles, the dialog returns there; on macOS 15 neither
  outcome has been seen.
- **A process of the person's can still replace the bundle after the check**, as 0029 accepts.
- **An approved run is unchanged**: it starts the bundled Bash itself.
- **What changed with it.** `ARCHITECTURE.md` §2.5, `spec/policy/approval.md`, `spec/storage/layout.md`,
  `spec/protocol/operations.md` (`runtime.privacy_grants`), `spec/testing/`;
  `crates/platform-macos/src/{privacy,peer}.rs`; `crates/runtime/src/unapproved.rs`, `gates.rs`,
  `doctor.rs`, `platform.rs` and `flows/boundary.rs`.
