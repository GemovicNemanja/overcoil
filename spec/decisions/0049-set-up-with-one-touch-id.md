# 0049 — Set up with one Touch ID

**Status:** Proposed
**Date:** 2026-12-16
**Supersedes:** —
**Superseded by:** —

## Context

First-run setup asked for Touch ID at every step that decided something: once to register the
command folder, once for each agent host connected, and once on the decision window's Connect page
for Raycast and for Stream Deck. A person connecting Claude Code and Raycast touched the sensor
three times in two minutes. Each touch was a real presence assertion for a real decision, but the
person made all of them at one sitting, in one window, about one setup. The prompts didn't make
any decision safer than one prompt that names them all would.

The approval channel took one presence assertion per decision: a challenge binds the fingerprint
of exactly the records one decision appends ([presence.md](../policy/presence.md)), and decisions
that append several records already bind them as one array (a re-approval after a re-trust, a
settings page, an enrollment with its grants).

## Decision

- **One decision, `decision.setup`.** Setup's review sends the folder's registration and the
  enrollments the app began for the tools the person chose as one decision on the approval
  endpoint ([decisions.md](../policy/decisions.md#decisionsetup)). The runtime checks each part
  exactly as its own decision checks it, and appends one signed record for each, the
  `root_registration`, then each `client_enrollment` followed by its `capability_grant`, in one
  transaction that consumes one challenge. The challenge's fingerprint is the SHA-256 of the array
  of those payloads in append order, as every decision that appends several records binds them, so
  the one assertion covers exactly what the review listed and nothing else.
- **Only while no folder is registered.** The runtime serves `decision.setup` only while the chain
  registers no root in force, and the decision registers one, so the transaction that commits it
  ends the state it is served in: every later `decision.setup`, a replay of the same assertion
  included, is `setup_done`. That is the state in which the app shows setup by itself, so "first
  run" is a fact the runtime checks, not a claim the app makes. The other choice was a chain that
  never registered a root: stricter, but a person who removed every folder would then meet a setup
  that can't finish. Either way the batch can't widen anything a person hasn't just seen listed.
- **The rest is unchanged.** Presence is asked exactly when the values in force ask it of any part:
  a folder's registration (`presence.add_folder`), a connection (`presence.connect_client`), or a
  grant, and runs without approval always ask. Lockdown refuses it as it refuses every decision but
  recovery, a chain the store can't read refuses it, and the protocol endpoint answers it with
  `approval_channel_required`. No new presence key, token, session or timer exists: the assertion
  is used once and expires with its challenge.
- **The app.** Steps 1 and 2 only record choices: Continue registers nothing, and a tool's Connect
  chooses it, with no Touch ID mark. A new review state of step 4, "Ready to set up", lists them,
  and its Set up first has the shell add Overcoil's server to each chosen agent host's
  configuration, then draws the folder's root ID with a `register_root` challenge, begins each
  chosen tool's enrollment as the app's own and writes its credential file, asks for the one
  challenge and Touch ID, and sends the decision. A host whose file can't be edited, a begin the
  runtime refuses, a cancelled or failed dialog and a refused decision set nothing up: the app
  withdraws every enrollment it began and deletes their files, and the review says what wasn't set
  up and why, so the person can retry or leave a tool out. Once committed, the settings-file lines
  the person chose (`auto_update`, `agent.use`, `agent.open_in`) are written with `settings.set`,
  which decides nothing.
- **Outside first-run setup nothing changes.** Add folder in the Commands window, Connect in the
  Connections window, a request's Connect page, and setup's own cards once a folder is registered
  each keep their own Touch ID.

## Consequences

- First-run setup asks for Touch ID once, however many tools the person connects.
- What one assertion decides is wider than any other single decision's: a folder and up to four
  connections, one with runs without approval. The review lists every one of them before the
  dialog, and the assertion binds exactly those records.
- A host whose configuration is edited and then not connected, because another tool failed or the
  person cancelled, keeps Overcoil's server entry in its file, as a one-press connection that failed
  after configuring always has; the server can't authenticate without an enrollment.
- The fallback path, setup's cards connecting one at a time once a folder is registered, stays for a
  folder registered elsewhere while setup was open.
