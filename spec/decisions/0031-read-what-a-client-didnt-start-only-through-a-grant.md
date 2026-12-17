# 0031 — Read what a client didn't start only through a grant

**Status:** Proposed
**Date:** 2026-12-04
**Supersedes:** 0016 in part: that only an MCP client may be granted reading scheduled runs
**Superseded by:** —

## Context

`spec/protocol/capabilities.json` proposed `runs.observe_all` and `repair.read_all` to the `cli`
kind, so the person's terminal reads every run, its output and files, and every repair package.
[Decision 0016](0016-grant-reading-scheduled-results-apart-from-enrollment.md) put reading
scheduled runs behind a separate grant with Touch ID for `mcp` clients, and covered results only,
not output.

A kind is a claim (`spec/protocol/principals.md`). Any program that can reach the socket can begin
an enrollment that claims `cli`, and once the person taps Touch ID on its Connect page it reads
every scheduled run's output, around the grant decision 0016 requires. A review of the defaults on
2026-12-04 found this, and the owner decided that reading what a client didn't start takes a
separate grant for every kind, the CLI included, while the CLI keeps reading the runs it started.

The live alternatives:

- **Keep the `cli` set.** The terminal is the person's, and a program with a shell can read the
  store's file directly anyway (`ARCHITECTURE.md` §4.1 promises no isolation from the same user). But the
  Connect page then grants an agent posing as the terminal everything decision 0016 holds back,
  and the person can't tell the two apart from the page.
- **Narrow only new enrollments.** The chain keeps every record as written, so an enrollment that
  already claims `cli` would keep reading everything.
- **Narrow the set and read every enrollment as its kind's current set.** Existing terminals lose
  those reads until the person grants them.

## Decision

**No proposed set reads what its client didn't start.** The `cli` set holds `runs.observe_own` in
place of `runs.observe_all`, and `repair.read_shared` and a new `repair.read_own` in place of
`repair.read_all`. `repair.read_own` reads the packages of the runs the client reads through
`runs.observe_own` or `runs.observe_all`, so the packages `overcoil repair` builds for its own
runs stay readable. The set keeps `runs.cancel_all`, which reads nothing. `repair.read_all` is the
app's alone.

**An enrollment holds what its kind's set still proposes.** The runtime reads every enrollment's
recorded set narrowed to its kind's current set, each capability `capabilities.json`'s new
`narrowed` lists read as the narrower ones it gives (`runs.observe_all` as `runs.observe_own`,
`repair.read_all` as `repair.read_shared` and `repair.read_own`), plus the retired capabilities,
which allow nothing and which it now lists under `retired`, plus every grant in force. The
records stay as written. A set that narrows therefore narrows every enrollment of the kind at the
next start.

**Reading scheduled runs is granted to the CLI as to an agent.** `runs.observe_scheduled` lists
`cli` beside `mcp`. A command-line client asks for it with `overcoil request create
grant_capability`, and the person allows it on the same page, with Touch ID.

**Access to every run is one grant to the CLI.** `runs.observe_all` is granted apart to `cli`,
requiring `runs.observe_own` and `proposals.write`, the second because `state.list` names
`runs.observe_all` beside `proposals.write`, so the grant never adds an operation. With
`repair.read_own` it also reads every run's packages, so the person allows the whole of what the
terminal read before with one Touch ID, on one request page, "Let the command line see every
run?". One capability keeps the grant, its withdrawal and the request one record each, where two
granted together would need a decision that grants both and a page that names both.
`overcoil client request-access` asks for it. The request page is drawn with the app's change;
until then the decision window leaves out a grant request it has no page for, rather than show it
on the scheduled-runs page, which says less than this grant allows.

## Consequences

- **An agent that claims the `cli` kind reads only its own runs** until the person grants more,
  and reads scheduled runs only through the grant decision 0016 made.
- **The person's own terminal reads less after the update, until they allow it.** `overcoil
  history`, `run status`, `run output`, `results`, `artifacts`, `run steps` and `offers` show the
  runs that client started, plus scheduled runs with `runs.observe_scheduled`. Runs started from
  the app, the menu, Raycast, Stream Deck or another client are `run_not_found` to it. `show
  --source` and `state` read only commands in its writable roots. `repair show` reads its own
  runs' packages and the ones the person shared with it. `overcoil client request-access` and one
  Touch ID bring everything back. The app shows every run either way.
- **A program running as the person still reads the store's file directly** (`ARCHITECTURE.md` §4.1). The
  narrowing closes Overcoil's own interface, not the same-user boundary.
- **The registry grows** by `retired`, `narrowed`, one entry's kinds, a granted-apart entry and the
  `repair.read_own` capability, and the CLI by `client request-access`. Nothing in the chain
  changes, so no migration is needed.
- **Spec changes in the same pull request:** `ARCHITECTURE.md` §4.5 and §9.3;
  `spec/protocol/capabilities.json`, `principals.md`, `operations.md`, `operations.schema.json`,
`cli.md` and the protocol README; `spec/results/corrections.md`;
  `spec/policy/fixtures/capability-grants.json`; and `spec/design/core-screens.md`'s capability
  sentences and its note on who asks for scheduled-runs access.
