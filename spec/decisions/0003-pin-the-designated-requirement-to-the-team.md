# 0003 — Pin the designated requirement to the team

**Status:** Accepted
**Date:** 2026-09-16
**Supersedes:** —
**Superseded by:** 0047 in part: the designated requirement's form, which accepts the Developer ID
intermediate and leaf beside the development intermediate

## Context

Record 0001's sibling, [0002](0002-sign-everything-with-one-identity.md), decided to sign every
Overcoil executable with one personal-team identity, on the condition that the owner confirm one fact
with a real certificate: that certificate signing produces a designated requirement naming the team
and no code directory hash. The owner created an Apple Development certificate on 2026-09-16 and the
runbook's second and third steps ran that day on the reference Mac (macOS 27.0, Xcode 27.0, Rust
1.98.0). The raw output is in
`spikes/signing/evidence/owner-run/`.

Three things were observed.

1. **The condition holds.** Two consecutive builds signed with the certificate carry
   `TeamIdentifier=8XXACAU7T2` on all four executables. Every designated requirement has the form
   `identifier "<id>" and anchor apple generic and certificate leaf[subject.CN] = "<certificate name>"
   and certificate 1[field.1.2.840.113635.100.6.2.1]`, none contains a `cdhash`, and the two builds
   differ only in their code directory hashes (`first.txt`, `second.txt`). `spctl --assess` rejects
   the bundle, as 0002 expected of a certificate that is not a Developer ID.
2. **The default requirement names the certificate, not the team.** `codesign` binds the requirement
   to `leaf[subject.CN]`, which is the certificate's own name and carries its identifier. A rebuild
   keeps it; a renewed or reissued certificate changes it, and every grant stored against it stops
   matching. Signing with an explicit requirement of the form `... certificate leaf[subject.OU] =
   "<team>" ...` is accepted, verifies strictly, and the executable satisfies it
   (`explicit-requirement.txt`). That requirement names only the team and the Apple intermediate, so it
   survives renewal.
3. **The keychain items the spike creates are partitioned to the tool that made them.** The runbook
   creates its items with `security add-generic-password`, which puts them in the `apple-tool:`
   partition. Every lookup by a certificate-signed executable then hit `ACL partition mismatch:
   client teamid:8XXACAU7T2` and macOS asked the person, including for an item whose access control
   list allows every application (`keychain-cycle.txt`). The probe waits ten seconds and the person
   answered after that, so the cycle recorded `no-answer-in-10s` at every step and `securityd` recorded
   `adding XARA partition 'teamid:8XXACAU7T2'` when the answer came. Prompt-free access after the
   repair was therefore not observed, and the case that matters to Overcoil, an item created by the
   signed runtime itself, is not one the spike tests.

Also outstanding: the runbook's fourth step, Full Disk Access across a rebuild, needs the bundle in
`/Applications` and a grant made in System Settings. It has not run.

## Decision

- 0002's decision stands and its status becomes Accepted: one personal-team identity signs the app,
  the runtime helper, the command-line tool and the bundled Bash.
- Signed builds pass an explicit designated requirement to `codesign` for every executable:
  `identifier "<bundle or tool identifier>" and anchor apple generic and certificate
  leaf[subject.OU] = "<team identifier>" and certificate 1[field.1.2.840.113635.100.6.2.1] /* exists
  */`. The default requirement is never used for a signed build. The team identifier is the frozen
  value 0002 names; it is read from the certificate at build time and checked against the frozen
  value, never typed into a script.
- Secret slots are created by the signed runtime through the keychain API, never by the `security`
  tool or another process, so the item's partition list is the team's from the start. The secrets
  specification states this, and its conformance run on a Mac checks that a rebuilt runtime reads a
  slot the previous build created without a prompt.
- The bounded, non-interactive lookup 0002 requires stays. It is what turns a prompt into a
  repairable failure, whatever the partition list holds.
- The spike stays until the fourth runbook step has run, and the owner's run is kept under
  `spikes/signing/evidence/owner-run/` as the record's evidence.

## Consequences

- **`ARCHITECTURE.md` §2.3 gains the explicit requirement.** Without it a certificate renewal in
  September 2027 would silently invalidate every Full Disk Access grant and keychain access
  control entry, and the person would re-grant everything after an ordinary update.
- **The build and install scripts carry the requirement string.** It is one more thing the signing
  gate reviews, and a mistake in it is invisible until a grant fails to match.
- **The secrets specification has a concrete conformance case** instead of an open question, and one
  that can only run on a Mac with the certificate.
- **Two facts remain undemonstrated:** prompt-free keychain access across a rebuild for a slot the
  runtime created, and Full Disk Access across a rebuild for an installed bundle. Both are the
  runbook's remaining steps, and nothing in this record claims them.
- **Cost:** a second run of the runbook, with the person at the keyboard, after the secrets
  specification and the first signed runtime exist.
