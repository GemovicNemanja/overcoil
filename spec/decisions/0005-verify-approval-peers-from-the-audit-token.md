# 0005 — Verify approval peers from the audit token

**Status:** Proposed
**Date:** 2026-09-16
**Supersedes:** —
**Superseded by:** —

## Context

`ARCHITECTURE.md` §4.5 to §4.7 rest on four things macOS has to deliver: a Unix-socket listener that admits
only the app's signed backend, a keychain item only Overcoil's signed executables can read, detection
of a policy store rolled back behind the keychain head, and a LocalAuthentication assertion the
runtime can bind to one decision. `spec/protocol/transport.md` and `spec/policy/` write those down as
contracts. This spike asked whether the platform keeps them.

**What was built.** A prototype in `spikes/approval-channel/`:
one Rust executable installed as the app bundle, the command-line tool, an ad-hoc copy with the app's
identifier, an unsigned copy, and two copies altered after signing, one in a sealed resource and one
in the executable's bytes. Signed variants carry decision 0003's explicit designated requirement,
with the team read from the certificate. The listener reads the peer's audit token with
`getsockopt(LOCAL_PEERTOKEN)`, asks `SecCodeCopyGuestWithAttributes` for the code that token names,
and checks it against a requirement built from the listener's own team identifier and the app's
expected identifier, dynamically with `SecCodeCheckValidity` and on disk with
`SecStaticCodeCheckValidity` over nested code and resources. Every keychain call runs after
`SecKeychainSetUserInteractionAllowed(false)`. The chain verifier and the presence check are the
rules in `chain.md` and `presence.md`, and both were run against the policy area's own fixtures.

**The machine.** macOS 27.0 (26A428) on arm64, Rust 1.98.0, the Apple Development certificate of
team `8XXACAU7T2`. Raw output is in `spikes/approval-channel/evidence/agent-run/`; the case tables in
`spikes/approval-channel/fixtures/` say which cases were observed.

**What was observed.**

- **The peer check separates the app from everything else.** The signed app passed both checks. The
  command-line tool (same team, other identifier), the ad-hoc copy (right identifier, no team) and
  `/usr/bin/nc` all failed the dynamic check with `errSecCSReqFailed` (-67050). The bundle with an
  altered resource passed the dynamic check and failed the static one with `errSecCSBadResource`
  (-67054): the kernel judges the running image, and only the static check covers the bundle. The
  executable altered after signing did start and connect; the code-signing subsystem had no code
  object for its audit token (`errSecCSNoSuchCode`, -67065), and the kernel killed the process. The
  unsigned executable never ran, so it never connected. Judged on disk by the same requirement, the
  altered executable fails with `errSecCSSignatureFailed` (-67061) and the unsigned one with
  `errSecCSUnsigned` (-67062). Rejected peers received one frame,
  `{"id": null, "error": {"code": "approval_channel_rejected"}}`, and the endpoint went on to accept
  the app afterwards. An ad-hoc signed listener, having no team, refused to serve.
- **An item the signed app creates is readable by a rebuild and refused to other code, with no
  dialog.** The app created a generic password through `SecKeychainAddGenericPassword` and read it
  back. The command-line tool and the ad-hoc copy were refused with `errSecAuthFailed` (-25293)
  rather than prompted. `securityd` logged the item's access control list: its trusted-application
  entry stores the app's path and its designated requirement, which is 0003's explicit team
  requirement, so the app rebuilt with a new code directory hash and re-signed with the same identity
  read the item without a prompt. That is the fact 0003 left undemonstrated. Two things the access
  control list did not refuse: the bundle with an altered resource, and the executable altered after
  signing, which read the item before the kernel had faulted on a changed page.
- **Rollback is detected.** A three-record chain with its key and head in the keychain verified;
  restoring the store copied after record 2 gave `head_behind` at the head's sequence number 3; an
  edited record gave `record_altered` at 2; a deleted record gave `chain_broken` at 3; the
  command-line tool verifying the intact store could not read the key non-interactively and got
  `key_unreadable`; deleting the key gave `key_missing`. The verifier reproduced all eight signing
  inputs and record hashes in `spec/policy/fixtures/chain.json` and every one of its fifteen verdicts.
- **The presence check reproduces every case in `spec/policy/fixtures/presence.json`**, seventeen of
  seventeen, using `records.json` to decide which decisions need presence. The LocalAuthentication
  probe is built and not run: it needs the owner at the keyboard, and the runbook states the expected
  output.
- **Launching an executable altered after signing costs a crash dialog.** Each such launch ended in
  `SIGKILL` (`Code Signature Invalid`) with a crash report and a "quit unexpectedly" dialog; six were
  produced before the scripts stopped launching that variant and judged it on disk instead. The
  unsigned executable dies at `exec` without a report.

## Decision

**Go.** The approval endpoint, the chain key and the head are built on the mechanisms the prototype
exercised:

- The listener identifies a peer by the audit token from `LOCAL_PEERTOKEN`, never by a process ID
  lookup, and verifies it against `identifier "<app identifier>" and anchor apple generic and
  certificate leaf[subject.OU] = "<own team>" and certificate 1[field.1.2.840.113635.100.6.2.1]`,
  where the team is read from the runtime's own signature at startup. It runs both the dynamic check
  and the static check with nested code and resources, rejects on any failure, refuses to serve when
  its own signature carries no team, and compares the audit token again before acting on a frame.
- The chain key and head are generic passwords the signed runtime creates through the keychain API,
  and every read runs with user interaction disallowed, so a caller the access control list does not
  name gets `errSecAuthFailed` and the integrity gate reports `key_unreadable`.
- The presence assertion is produced by `LAContext`, biometry first and the account password on
  fallback, and checked as `presence.md` states. Its remaining step is the owner's runbook.

**The spike code is kept** until the owner has run `scripts/presence-owner.sh` and recorded the
outcome in `fixtures/presence.json`. Then `spikes/approval-channel/` is deleted in the pull request
that records it.

No `ARCHITECTURE.md` or specification text changes: everything observed matches `transport.md`, `chain.md` and
`presence.md` as written.

## Consequences

- **The keychain is not the boundary against a tampered process; the peer check and the kernel
  are.** The access control list admitted a process whose executable had been altered after signing
  until the kernel killed it, and admitted a bundle with an altered resource. The chain key is
  therefore protected from other code identities, not from a modified copy of Overcoil's own
  executable that has not yet faulted. The approval endpoint's static check is what refuses that
  copy, and it must stay in the dispatch path for the app principal.
- **The static check is one more cost per connection.** Validating nested code and resources reads
  the whole bundle on disk; the prototype's bundle is small and the cost was not measured. The real
  app bundle is larger, and the check runs once per connection, not per frame.
- **Prompt-free keychain access across a rebuild is now observed, for an item the runtime created.**
  0003's remaining keychain question is answered; its Full Disk Access step is not this record's.
- **Rejected callers get an error, not a dialog, only because the runtime asks for that.** With
  interaction allowed the same lookups would prompt, as 0002 saw. `gates.md`'s rule that every
  dispatch-path read is non-interactive is load-bearing.
- **Two gaps in `chain.md` surfaced.** It names no lockdown cause for a head item that is absent
  while the key exists, and none for a record that fails the schema; the prototype reports the first
  as `head_behind` and the second as `record_altered`. Both need a spec decision before the
  implementation ticket.
- **The record and the head are two writes.** The prototype writes the SQLite record, then the
  keychain head; a crash between them verifies as `head_behind`. Whether the storage spec treats
  that as recovery or as a lockdown is open.
- **Learning `method` costs a second dialog when the person chooses the password.** The probe
  evaluates the biometric policy and falls back to the password policy. If `method` need not be
  known, one `deviceOwnerAuthentication` evaluation is enough; the spec keeps the member, so the app
  pays the second dialog or the spec drops it.
- **Negative tests that execute tampered code cost the person a crash dialog each.** Tests of the
  modified-executable case judge the file on disk, and any test that must launch such a process runs
  once and says so.
- **Untested:** a client signed by another team with the right identifier, a peer from another user
  account, and the LocalAuthentication dialog itself.
