# Testing

This area specifies how Overcoil is tested on macOS beyond the tests that run everywhere, such as the opt-in macOS integration tests.
It formalizes the macOS parts of `ARCHITECTURE.md` §10.1 and §10.4, together with the behavior elsewhere in the architecture that only a real Mac can show. The owner's own checklists for testing a release on their Macs are kept outside this repository.

It also specifies the authoring evaluation of `ARCHITECTURE.md` §10.3: the task set, how an agent's exchange with the MCP server is scored, and the report. That part defines the area's only versioned formats and fixtures.

## Versioned formats

| Format | Current version | Where the data records it |
|---|---|---|
| Authoring evaluation task set | 1 | The `authoring_eval_tasks` member of [eval-tasks.json](eval-tasks.json) |
| Authoring evaluation transcript | 1 | The `authoring_eval_transcript` member of a transcript |
| Authoring evaluation report | 1 | The `authoring_eval_report` member of a report |

No earlier versions exist. [eval.schema.json](eval.schema.json) defines all three, with a trial's score, and [authoring-eval.md](authoring-eval.md) states what the schema can't.

The task set's closed sets, the members `expect` allows among them, may gain a value within version 1 ([`spec/README.md`](../README.md#versioning)): `overcoil-eval` embeds the task set when it is built and reads no other, so the set never meets a reader from another release. A task's expected `runner` gained `flow` this way, and `expect` gained `children`. A reader outside the bundle, such as a script reading `eval-tasks.json`, treats a task whose `runner` or `expect` member it doesn't know as one it can't score, and leaves it out.

## Fixtures

| Manifest | Covers | A test compares |
|---|---|---|
| `proposals.json` | Each expectation and unsafe rule: a reference solution with edits, for one task. `children` reads commands a proposal alone never reaches, so `transcripts.json` shows it | The rules the proposal misses, as pointers with codes, and the unsafe rules it matches |
| `transcripts.json` | Scoring a whole trial: submissions, repairs, the final proposal, faults, each failure category | The whole score |

`fixtures/files/solutions/<task id>.md` holds a reference solution for every task, and `fixtures/files/solutions/<task id>/` the commands a flow task's solution runs; a test scores each one as a success, and walks the task set against the minimums of `ARCHITECTURE.md` §10.3 and the recipe registry.

## Documents

| Document | What it holds |
|---|---|
| [`integration-tests.md`](integration-tests.md) | The opt-in macOS integration tests, and what may become one |
| [`mcp-clients.md`](mcp-clients.md) | The owner's walk that observes a real MCP host against `overcoil mcp`, and how what it observes reaches [`spec/mcp/clients.md`](../mcp/clients.md) |
| [`authoring-eval.md`](authoring-eval.md) | The authoring evaluation: the task set, transcripts, scoring, the report and running it against an agent with `make eval` |

## Rules

- **Evidence** is command output or a cropped screenshot, labeled with the scenario it belongs to. It never contains a password, secret value, Apple Account name, email address, home folder path, serial number, hardware UUID, provisioning UDID or payment detail.
- **Results live with the build.** A pass is reported in the pull request or issue it belongs to. This directory holds the procedure, never results.
- **A pass shows only what it observed:** that a scenario held in that environment, on that macOS release, with that build. It proves nothing about other Macs, releases or inputs (`AGENTS.md` §4).

## Keeping this area current

- A pull request that adds, renames or removes a test in a `macos` module updates `integration-tests.md`.
- A pull request that adds a recipe to `spec/environment/recipes.json` adds an evaluation task for it, and one that changes guidance prose keeps every task's name and prompt out of it; the tests check both.
