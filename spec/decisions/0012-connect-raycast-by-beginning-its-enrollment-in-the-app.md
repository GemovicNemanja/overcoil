# 0012 — Connect Raycast by beginning its enrollment in the app

**Status:** Proposed
**Date:** 2026-10-01
**Supersedes:** —
**Superseded by:** 0023 in part: that the app begins an enrollment for Raycast only; 0027 in part: that exporting doesn't limit which commands Raycast may ask to run

## Context

Raycast runs Overcoil commands through exported shims, and each shim runs the command-line tool as
the principal named `raycast` (`spec/protocol/cli.md`, what shims rely on). That principal has to be
enrolled like any client: the person approves it in the app with human presence (`ARCHITECTURE.md` §4.5,
§4.7).

Until now, enrollment could only begin from a client. A greeted, unauthenticated session on the
protocol endpoint sends `client.enroll.begin`, writes its credential file, shows its pairing code,
and waits while the person checks the code in the app and approves (`spec/protocol/principals.md`,
enrollment). Raycast has no process that does this. So the person had to run
`overcoil client enroll --kind raycast --name raycast` in Terminal and then find the request in the
app. The app had no screen that showed a Raycast request: onboarding matched only the agent hosts,
and the enrolled-clients view was never drawn. The redesigned Raycast settings offer "Connect
Raycast…" instead.

The constraints:

- **The human decision stays the one that exists.** Approving is `decision.enroll_client` with
  presence. No new path may grant a principal anything.
- **The approval must cover exactly the request the person started.** If another process began a
  `raycast` request under the same name, Connect must never approve that one in its place.
- **The key stays out of everything but the credential file.** This includes the runtime's own
  writes: the runtime never writes `<support>/clients/` (`spec/storage/README.md`).
- **The app connects only to the approval endpoint** (`spec/protocol/transport.md`).

Three ways were considered.

1. **The app runs the command-line tool as a child,** `overcoil client enroll --kind raycast --name
   raycast`, reads the enrollment ID the child prints, and approves that ID. Nothing in the protocol
   changes. But the app gains a step that starts a process: it depends on the installed link to the
   tool, parses another program's output, and binds the approval to whatever that output says. The
   flow is also hard to exercise without the tool in place.
2. **A new human decision on the approval endpoint creates the principal and its key in one step,**
   and the runtime writes the credential file. There is no pending request to bind. But it is a
   second enrollment path with its own payload, presence rule and record, and it would make the
   runtime a writer of `<support>/clients/`.
3. **The app begins the enrollment itself, on the approval endpoint, for Raycast only.** It writes
   the credential file as a client would and approves that one enrollment through the existing
   decision.

## Decision

Option 3. `spec/protocol/principals.md` (connecting Raycast in the app) states the flow, and
`spec/protocol/operations.md` (`client.enroll.begin`) the operation's new endpoint:

- **The approval endpoint serves `client.enroll.begin` to the app principal,** for the kind
  `raycast` and the name `raycast` only. Any other kind or name there is `invalid_params` at its
  member. The runtime handles the request exactly as it handles a client's: same pending principal,
  proposed set, pairing code, expiry and limits.
- **The app draws the 32-byte key** from a cryptographically secure source. It writes
  `<support>/clients/raycast.json` as soon as begin answers, with the modes and the rename that every
  client's credential file uses, and keeps the key nowhere else.
- **The app approves only the enrollment ID its own begin returned in the same flow,** once
  `client.pending` lists that ID with the kind and name it asked for. It sends
  `decision.enroll_client` with the whole set proposed for the kind, no writable roots and the name
  `raycast`. The decision needs presence, as every enrollment does. The app shows no pairing code,
  because there is no request elsewhere to compare.
- **On cancel, failed presence or a refused decision,** the app rejects the still-pending enrollment
  with `decision.reject_client` and deletes the file it wrote. When it finds the enrollment expired,
  it deletes the file too.
- **A `raycast` request begun anywhere else is never approved by Connect.** It holds the name, so the
  app's begin is refused with `already_exists`. The app offers to reject it, and it stays approvable
  only the usual way, by its pairing code.
- **Disconnecting stays `decision.revoke_client`.**
- **The connection's abilities are stated in plain words** beside the capability set, and the app
  never describes the connection as limited to exported commands. The `raycast` set includes
  `runs.request`, which covers every approved command, and `catalogue.read`, which lists every
  command. Exporting chooses which commands appear in Raycast, not which ones Raycast may ask to run.

## Consequences

- **No new human decision.** Presence binds the same `client_enrollment` payload as before, and the
  runtime's checks on `decision.enroll_client` are unchanged.
- **The binding rests on an ID the app holds itself.** It never relies on another process's output
  or on the person reading a code.
- **The key crosses one socket once, as every client's does.** The runtime still never writes
  `<support>/clients/`.
- **The flow is testable without macOS:**
  - in the runtime's tests, over the approval endpoint;
  - in the `app` crate's tests, over the fake channel, with the credential file written to a
    disposable support directory.
- **Costs:**
  - The app now writes one file under `<support>/clients/` and holds a key briefly. Its handling is a
    Security boundaries concern from now on.
  - `client.enroll.begin` answers differently by endpoint.
  - The approval endpoint now serves one operation that creates state before any decision: a pending
    request, which grants nothing.
  - A `raycast` request left pending elsewhere blocks Connect until the person rejects it or it
    expires 10 minutes after it began.
- **Raycast only.** Any other client still begins its own enrollment. Extending the in-app begin to
  another kind needs its own record.
- **Spec changes:**
  - `spec/protocol/principals.md` and `spec/protocol/operations.md`;
  - `spec/policy/decisions.md` (enrollment);
  - `spec/storage/layout.md` and `spec/storage/README.md` (who writes `<support>/clients/`);
  - `spec/export/README.md`.
- **Design text to change with the redesigned screens:** the Raycast export header and standing note
  in `spec/design/core-screens.md`. They still say the person enrolls Raycast in Terminal, and that
  the screen chooses which commands Raycast can run.
- **`ARCHITECTURE.md` doesn't change.** §4.5 already has the person enroll Raycast as a principal, with human
  presence.
