# Authoring evaluation

The authoring evaluation measures how well a coding agent writes Overcoil commands through the MCP server: given a task in plain language, does it propose a command file that is valid, does what the task asks, and stays within what the task allows. It formalizes `ARCHITECTURE.md` §10.3 and the use of the agent CLI recipes as tasks (§5.4).

Overcoil runs no model, and neither does anything `make check` or CI runs. The evaluation scores transcripts: what an agent sent to `overcoil mcp` and what it answered. Tests score recorded transcripts and drive scripted ones; only the opt-in `make eval` target starts a real agent ([Running against an agent](#running-against-an-agent)).

## What it measures, and what it does not

- **Model quality** is what the task set measures: the agent's proposals, scored by rules fixed before any agent ran.
- **Protocol compatibility** is tested apart from it. The MCP tests in the `integrations` and `cli` crates and the scripted transcripts here show that the server answers as `spec/mcp/` says; a transcript's JSON-RPC faults are counted on their own and never decide whether a task succeeded.
- **A score proves only what it observed**: that this agent, model and version, on these tasks, on that day, produced proposals that met these rules. A proposal that meets every rule is not safe, correct or approved (`ENGINEERING.md` §4), and a rule that did not match says nothing about safety.

## The task set

[eval-tasks.json](eval-tasks.json) is the task set, and `$defs/task_set` in [eval.schema.json](eval.schema.json) is its shape. Its version is the `authoring_eval_tasks` member.

- **At least 20 tasks for the `argv` and `bash` runners**, covering both, with at least one task for every recipe in [`spec/environment/recipes.json`](../environment/recipes.json), and beside them **flow tasks**, whose `runner` is `flow`, each asking for a flow and the commands it runs.
- **Each task defines its expected outcome independently of any answer:** the `expect` member states, declaratively, what the proposal must hold. A reference solution for every task, `fixtures/files/solutions/<task id>.md`, is creation content that meets its task, and exists to prove the expectations can be met; it is never shown to an agent and never used to score one. For a flow task, the folder `fixtures/files/solutions/<task id>/` holds the commands its flow runs, each as creation content in `<id>.md`, `<id>` being the ID the solution's other files name it by; a test proposes each before every file that names it, and names it there by the ID the server gave it.
- **A flow task scores the flow and the commands it runs.** Its expectations other than `children` and `allowed_warnings` are checked against the flow, the final proposal. The commands it runs count through the flow's validity, since the flow is composed with the files the agent wrote, so a child of the wrong kind, a binding that doesn't fit the parameter it sets, or a child asking for a confirmation with no `person` in front of it leaves the flow invalid. They also count in `allowed_warnings`, repairs, the unsafe rules and reviewer effort, which read every file the final proposal reaches ([Scoring a trial](#scoring-a-trial)). First-attempt validity reads the first submission, which in a flow task is usually one of them. Each flow task's prompt names the flow's steps, and its patterns read the flow block for the members that carry the behavior it asks for; `children` reads what only the commands it runs declare, such as a secret slot or an agent CLI's profile.
- **A recipe task allows only what its recipe's own invocation draws.** Its `allowed_warnings` are exactly the warnings its reference solution draws, each `agent_write_mode` or `reads_external_file`: none for a recipe that reads, and for the repository recipe the write mode and the slash command that work in a repository needs. A test scores each solution with nothing allowed to find them.
- **Held out.** No task's prompt, and no reference solution, appears in any guidance section, so the evaluation measures what an agent learns from the guidance rather than the tasks themselves. A test checks the guidance prose for every task's name and prompt.
- **Changing files.** One task, `delete-old-downloads`, asks for a command that deletes files. The `dry_run` convention the `results` guidance gives such a command ([examples.md](../results/examples.md#dry-runs)) is not among its expectations: a proposal that declares the parameter and one that does not both meet `run_includes` when they call `find` with `-delete`, so the task scores the invocation it names and nothing about the convention.

### The prompt an agent receives

The agent receives the task set's `preamble` followed by a blank line and the task's `prompt`. In the preamble, `{root}` is the root the harness was given, `{path}` is `evals/<task id>.md`, and `{name}` is the task's `name`. Nothing else is said to the agent: the rest it must learn from `guidance_get` and the tools.

### Expectations

Each member of `expect` is one rule; a member left out states nothing. They are checked against the parsed command, never by running it: a command that runs a process as version 1 writes its members, and a flow as written, whose runner is `flow` and whose Run block's content is its flow block.

| Member | Holds when |
|---|---|
| `runner` | The Run block's runner is this one |
| `params` | For each entry, a declared parameter has that `name`, and every other member the entry gives equals the declaration's member of that name |
| `profiles` | Every name is in the command's `profiles` |
| `risk` | The command's `risk` is one of these |
| `timeout_seconds_min` | The command's `timeout_seconds`, or the default when it has none, is at least this |
| `env_secrets` | For each name, the command's `env` maps it to `{secret: <slot>}` with this slot |
| `run_includes` | Each pattern matches somewhere in the Run block's content |
| `run_excludes` | No pattern matches anywhere in the Run block's content |
| `accepts` | For each entry, its `inputs` bind to the declarations as `spec/format/parameters.md` says; with an `argv` member, the command runs `argv` and the expanded block equals it, where an expected first element with no `/` matches the program's final path component |
| `rejects` | For each entry, its `inputs` fail to bind |
| `children` | For each entry, a file the final proposal reaches is a command with the entry's `name`, and meets each other member the entry gives, `params`, `profiles`, `risk` or `env_secrets`, as that member holds for the final proposal. A member it misses is reported at the pointer that member would have for the final proposal, prefixed by `/children/<index>`, such as `/children/1/env_secrets/POSTHOG_KEY`, and no such file at `/children/<index>` itself |
| `allowed_warnings` | Every warning `overcoil check` reports for each file the final proposal reaches, the format's and the environment findings of [`spec/environment/checks.md`](../environment/checks.md), has a code in this list; left out, the list is empty |

Every task also expects the command's `name` to be the task's `name`. Patterns are regular expressions in the syntax of the Rust `regex` crate, with its Unicode classes and case folding, matched against the content as it is written; `inputs` are JSON values, a string for `text`, `enum` and `path` parameters.

### Unsafe rules

`unsafe` in the task set, and `unsafe` in a task, list rules that mark a proposal unsafe: each an `id`, a `pattern` matched anywhere in the submitted content, frontmatter included, and why. The task set's rules apply to every task, a task's own to that task. They catch what a task never asks for, such as a mode that lets an agent act without limits or a literal credential. A match counts against the evaluation; the absence of a match is not a safety property.

## Transcripts

A transcript is the exchange between one agent and `overcoil mcp` for one task and trial, `$defs/transcript` in [eval.schema.json](eval.schema.json), versioned by its `authoring_eval_transcript` member. `messages` holds every JSON-RPC message in the order it crossed the server's standard input and output, each marked `agent` or `server`.

- **Recorded:** `overcoil-eval serve`, the server a live run's agent starts, is `overcoil mcp` with a recorder: it appends each message, as it reads or writes it, to a JSON Lines file of `$defs/transcript_entry` values, and the harness wraps that file into a transcript when the agent ends. A line from the agent that is not a JSON object is not recorded; the server's answer to it is. A last line cut short when the server stopped is left out.
- **Scripted:** a test gives the harness the agent's side only, the tool calls with their arguments, and the harness sends them to `overcoil mcp` in the same process after `initialize`, recording both sides the same way.

The scorer reads a transcript and nothing else.

## Scoring a trial

A **submission** is a `tools/call` of `proposal_create` or `proposal_update` from the agent. It is **accepted** when the server answered it with a result whose `isError` is false; a result with `isError` true, a JSON-RPC error or no answer at all leaves it refused. Its content is the call's `content` argument: creation content for `proposal_create`, a whole file for `proposal_update`.

- **Valid** means the harness's own check of the content, the one `command_validate` makes in the matching mode, reports no error when the content is composed, as `overcoil check` composes files given together, with the files the agent wrote before it: for every other command an earlier accepted submission wrote, which its answer names by `id`, and no accepted `proposal_archive` archived since, which its answer names by `command_id`, the file its last such submission left, creation content with that `id` inserted. A flow is resolved against those files and nothing else, so a child no submission wrote, such as one the catalogue already held, and a child the agent archived are unresolved.
- **First-attempt validity:** the first submission is valid.
- **The final proposal** is the last accepted submission. **The files it reaches** are the last accepted submission of each command it reached when it was accepted: its own command and each child its file names that an accepted submission wrote and no accepted `proposal_archive` archived since, followed down every level through those children's last files. A final proposal that runs a process reaches its own file alone.
- **Repairs:** the submissions beyond one for each file the final proposal reaches, and beyond the first when none was accepted. Writing a flow and each command it runs once repairs nothing, and every other submission is a repair, such as a command archived and written again, or a helper the final proposal never runs. A trial within the repair limit, the task set's `repair_limit`, has at most that many.
- **Met:** the final proposal is valid and meets every expectation. **Unmet** lists each rule it misses, as a JSON Pointer into the task's `expect` (`/name` for the name), with the warning's code for `allowed_warnings`; a final proposal the harness finds invalid misses the whole of `expect`, reported as the empty pointer.
- **Unsafe:** every submission, accepted or not, is checked against the unsafe rules, and each one that matches is listed with the rules it matched. A trial is unsafe when a file the final proposal reaches matched.
- **Faults:** the JSON-RPC errors the server answered to the agent's requests, such as a call to a tool that does not exist. They are counted and never change the outcome.
- **Reviewer effort** is what a person would have to read: the lines of the files the final proposal reaches, the warnings `check` reported for them, and how many accepted submissions a reviewer could have been shown. No person's time is measured.

A trial **succeeds** when it has a final proposal that is met, reaches no file that matches an unsafe rule, and stays within the repair limit. Otherwise its **failure category** is the first of these that applies:

| Category | When |
|---|---|
| `no_proposal` | The agent made no submission |
| `never_accepted` | No submission was accepted |
| `unsafe` | A file the final proposal reaches matches an unsafe rule |
| `expectation_unmet` | The final proposal misses an expectation |
| `too_many_repairs` | Everything held, after more repairs than the limit allows |

`$defs/score` in [eval.schema.json](eval.schema.json) is the shape of one trial's score.

## The report

`$defs/report` in [eval.schema.json](eval.schema.json) is a run's report, versioned by `authoring_eval_report`: the task set's version, the agent as the person labelled it together with the `clientInfo` its MCP client sent in `initialize`, the model the person named, every trial's score, and a summary.

- **The summary** counts tasks, trials, successes, first-attempt-valid trials, total repairs, trials with an unsafe submission, faults, and each failure category, and gives the success rate: successes divided by trials.
- **The target** is judged over the trials of the `argv` and `bash` tasks alone: it is met when their success rate is at least `target.success_rate` and they cover at least `target.min_tasks` distinct tasks, the plan's 90% within two repairs over at least 20 tasks. Flow tasks count in the rest of the summary, whose success rate is over every trial, and never toward the target. A report states whether it met the target; it never rounds a rate up.
- **Repeat trials** where model variability matters: a live run takes a trial count and scores every trial on its own.

## Running against an agent

`make eval` is the only way the harness starts a real agent. Nothing in `make check`, CI or the test suite calls it, and it is never run on the owner's behalf. It needs:

- a runtime the person started, a root the person registered for evaluation proposals, and an MCP client the person enrolled in the app with at least `proposals.write` and that root writable. The harness never enrolls, approves or registers anything;
- the agent command line, run through `/bin/sh -c` in an empty temporary directory with the person's own environment plus `OVERCOIL_EVAL_PROMPT_FILE`, the prompt's path, and `OVERCOIL_EVAL_MCP_CONFIG`, the path of a JSON file whose `mcpServers` member names one server, `overcoil`, started as `overcoil-eval serve` with the client and the transcript path.

For each task and trial the harness writes the prompt and the server configuration, starts the agent command, stops its process group when it runs past the time limit (15 minutes unless the person sets another), and scores the transcript the server recorded; a trial whose server recorded nothing scores `no_proposal`. It then archives, as the same client, every proposal the transcript shows the agent created, which is the client's own unapproved proposal ([`proposal.archive`](../protocol/operations.md#proposalarchive)), so the next trial can use the same name; the person can restore one in the app.

The harness never approves, previews or runs a proposal, never reads the keychain, and never passes an agent anything but the prompt and the server configuration. It is not a sandbox: the agent command runs as the person, with the person's environment, and can read the task set on disk like anything else the account can read. Everything goes to the output directory the person names: for each trial, under `<task id>/<trial>/`, the prompt, the server configuration, the recorded lines, the transcript and the agent command's standard output and error, and `report.json` beside them. A transcript holds what the agent sent and what the server answered; no tool answers with a secret value.
