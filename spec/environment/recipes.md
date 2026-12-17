# Agent CLI recipes

A recipe is what Overcoil knows about one agent CLI, or one way of calling it: how to call it so it finishes without waiting for anyone, which profile puts it on `PATH`, how its sign-in must already be arranged, and where its output goes. [recipes.json](recipes.json) is the registry; this document states what a recipe means, what it does not promise, and what has been demonstrated for each pinned version.

An agent CLI is a program a command runs, like any other. Overcoil calls no model itself, and a recipe adds no inference, no wrapper and no interception. It is knowledge about a program's command line.

## What a recipe fixes

| Part of a recipe | In the registry | Meaning |
|---|---|---|
| The program | `executable`, `subcommand` | The name a script calls, and the subcommand that makes it non-interactive when it has one |
| A variant | `variant_of` | The recipe this one is another way of calling, whose program it shares. A variant states only what differs: every member it leaves out is that recipe's, and each group in its `required_flags` replaces, in order, that recipe's groups with the same `id`. Which of the two a call follows is in [checks.md](checks.md#recipes-that-share-a-program) |
| Tested versions | `tested_versions` | The versions the recipe was demonstrated against. `doctor` compares the installed version with these |
| Non-interactive invocation | `required_flags` with `id` `non_interactive` and `machine_output` | The flags without which the CLI opens a session or writes prose |
| Never waiting | `required_flags` with `id` `never_waits`, and `prompting_flags` | The setting that makes anything needing a person fail rather than block, and the flags that undo it |
| Read-only mode | `required_flags` with `id` `read_only`, and `unrestricted_flags` | The mode to ask the CLI for, in which it says the agent changes no files, and the flags that turn off the agent's own permission checks or sandbox |
| Own configuration | `required_flags` with `id` `own_configuration`, `external_file_flags` and `slash_commands` | The settings that keep configuration the CLI would load by itself out of the run, one group for each kind, such as the user's and the project's settings files or the account's MCP servers; the flags that load instructions or configuration from a named file, directory or URL, and whether a prompt that starts with a slash command reads its instructions from a file |
| The agent's shell | `agent_shell` | The variable an invocation sets to name the shell the CLI runs the agent's commands in, or null when the recipe needs none; `check` reports an invocation that leaves it unset ([checks.md](checks.md#write-mode-unrestricted-flags-and-files-the-approval-doesnt-pin)) |
| Instruction files | `instruction_files` | The instruction files the CLI finds by itself when the run starts, where it looks, and the flags that turn that reading off; `check` notes the reading on an invocation that passes none of them |
| The profile | `profile` | The profile a command must name to find the program at all |
| Sign-in | `sign_in` | How the login user signs in beforehand, and the probe that reports whether they did |
| Output | `output` | Which stream or file carries the result, and where the routine's own JSON sits inside it |
| Limits | `limits` | The bound the CLI itself offers, and the bound Overcoil enforces |

## The invocations

Each script writes its result under `OC_ARTIFACT_DIR`, so a saved example's checks can read it (`results` area).

Claude Code:

```bash
set -euo pipefail
claude --print \
  --output-format json \
  --permission-mode plan \
  --permission-prompts none \
  --setting-sources '' \
  --strict-mcp-config \
  --max-budget-usd 1 \
  --no-session-persistence \
  > "$OC_ARTIFACT_DIR/agent.json" <<'PROMPT'
Reply with only this JSON and nothing else, with no code fence: {"ok": true}
PROMPT
```

Codex:

```bash
set -euo pipefail
codex exec \
  --json \
  --sandbox read-only \
  -c approval_policy=never \
  --ignore-user-config \
  --skip-git-repo-check \
  --ephemeral \
  --cd "$PWD" \
  --output-last-message "$OC_ARTIFACT_DIR/agent.json" \
  > "$OC_ARTIFACT_DIR/agent-events.jsonl" <<'PROMPT'
Reply with only this JSON and nothing else, with no code fence: {"ok": true}
PROMPT
```

Claude Code in a repository, the `claude-code-repo` recipe, which [running in a repository](#running-in-a-repository) explains: a clone over HTTPS whose credential helper reads the token from `GH_TOKEN`, the repository's own slash command run with that token unset, and the push.

```bash
set -euo pipefail
: "${GH_TOKEN:?}"
export CLAUDE_CODE_SHELL="$BASH"
export GIT_CONFIG_NOSYSTEM=1 GIT_CONFIG_GLOBAL=/dev/null GIT_TERMINAL_PROMPT=0
helper='!f() { test "$1" = get || return 0; printf "username=x-access-token\n"; printf "password=%s\n" "$GH_TOKEN"; }; f'
git clone -q -c credential.helper= -c "credential.helper=$helper" "$OC_REMOTE" "$TMPDIR/work"
cd "$TMPDIR/work"
git config user.name "Overcoil routine"
git config user.email routine@example.invalid
git switch -q -c "fix/$OC_RUN_ID"
(
  unset GH_TOKEN
  claude --print \
    --output-format json \
    --permission-mode acceptEdits \
    --permission-prompts none \
    --setting-sources project \
    --strict-mcp-config \
    --allowedTools "Read Edit Bash(git add:*) Bash(git commit:*) Bash(git status:*)" \
    --max-budget-usd 1 \
    --no-session-persistence \
    > "$OC_ARTIFACT_DIR/agent.json" <<'PROMPT'
/fix-spelling README.md
PROMPT
)
git push -q origin "fix/$OC_RUN_ID"
```

`GIT_CONFIG_GLOBAL=/dev/null` leaves the login user's git identity out with the rest of their configuration, so the script sets the one the agent's commits carry on the clone. `check` reports this script's `--permission-mode acceptEdits` as `agent_write_mode` and its slash command as `reads_external_file`, and notes the repository's `CLAUDE.md` files, as it should: the person approving it sees in review that the agent writes and follows the repository's own instructions.

Each script pins what would otherwise come from the login user's own configuration, so less of a scheduled run depends on files review never saw: `--setting-sources ''` and `--ignore-user-config`, the `own_configuration` groups, keep project and user settings, and the MCP servers they name, out of the run, and `--no-session-persistence` and `--ephemeral` keep a routine from leaving resumable sessions behind, though Claude Code still leaves a few small folders under the login user's `~/.claude` ([decision 0021](../decisions/0021-run-claude-code-in-a-repository-with-its-grants-on-the-command-line.md)). `--strict-mcp-config`, Claude Code's second `own_configuration` group, keeps out every MCP server but those `--mcp-config` names, which here is none; the group's `why` says which servers that leaves out. `--setting-sources ''` also keeps Claude Code from reading the project's `CLAUDE.md` files; `--ignore-user-config` leaves Codex reading the project's `AGENTS.md` files, which the approval doesn't pin, so `check` notes them (the recipe's `instruction_files`). `--permission-mode plan` and `--sandbox read-only`, the `read_only` groups, ask the CLI for the mode in which it doesn't change files. The CLI enforces that mode, Overcoil doesn't, and tools such as MCP servers can still act elsewhere. A command that wants the configuration, or needs the agent to write, says so by dropping the flag, in the script a person reviews, and `check` reports it so the review shows it ([checks.md](checks.md#write-mode-unrestricted-flags-and-files-the-approval-doesnt-pin)).

## Reading the output

The two CLIs differ, and the difference is the recipe's job to state:

- Claude Code writes one JSON object to standard output: the CLI's own envelope. The routine's JSON is the `result` member, as a string, so a check parses the envelope, then parses that string. `is_error` reports the CLI's view of the turn, which is not the task's outcome and not the process's exit code.
- Codex writes the agent's last message to the file `--output-last-message` names, so that file holds the reply with nothing of the CLI's around it. With `--json`, standard output carries the event stream as JSON Lines, which is a log, not the result.

An exit code of 0 means the CLI finished, never that the task succeeded. The routine states its own outcome in its JSON, and the `results` area decides what a check may conclude from it.

### Fenced JSON

A model asked for JSON may still wrap its reply in a Markdown code fence, ` ```json ` before and ` ``` ` after, and both CLIs hand the reply over as the model wrote it: Claude Code as the `result` string, Codex as the last-message file. A fenced reply is not JSON, so `fromjson` on the string, or `jq` on the file, fails. A routine handles it in three places:

1. **The prompt forbids the fence.** The instruction says so in words, beside the request for JSON alone, as the invocations above do: `Reply with only this JSON and nothing else, with no code fence:`. This removes most fences and none reliably.
2. **The parse strips one fence anyway.** Before `fromjson`, the routine removes a fence that opens at the very start of the reply and closes at its very end, with an optional language word after the opening fence, and nothing else. In `jq`, which `/usr/bin` puts on the baseline `PATH`:

   ```bash
   unfence='sub("^\\s*```[a-z]*\\s*"; "") | sub("\\s*```\\s*$"; "")'
   # Claude Code: the reply is the envelope's result string.
   jq -e ".result | $unfence | fromjson" "$OC_ARTIFACT_DIR/agent.json" > "$OC_ARTIFACT_DIR/reply.json"
   # Codex: the reply is the whole last-message file, read as one string.
   jq -Rs -e "$unfence | fromjson" "$OC_ARTIFACT_DIR/agent.json" > "$OC_ARTIFACT_DIR/reply.json"
   ```

   `-e` makes `jq` exit non-zero when the parse fails, and under `set -e` that stops the script, so a routine tests the parse in an `if` before it relies on the output. The idiom removes a fence and only a fence: a reply with prose around the fence still fails to parse, which is right, because a routine that dug JSON out of prose would be guessing which JSON the model meant.
3. **A reply that still fails to parse is an unfinished task, stated honestly.** The routine writes its result file with `status` `failed`, or `incomplete` when part of the work stands, a `summary` that says the agent did not reply with the JSON asked for, and the raw reply kept as a deliverable so the person can read it. It moves no checkpoint or state forward, so the next run tries the same inputs again. It never substitutes a default, a previous run's reply or an empty result for the JSON it did not get, and it exits 0 when nothing else went wrong: the CLI finished, which is the process outcome; the task did not, which is the task outcome ([result-file.md](../results/result-file.md)).

## Sign-in

Sign-in happens once, outside Overcoil, as the login user. Nothing in a run performs it, and nothing in a run can be made to perform it:

- A subscription login is stored for the login user by the CLI itself. A run reaches it because it runs as that user with the baseline `HOME` and `USER`, not because anything was passed in. Claude Code reads it from the login keychain under the account `USER` names, in an item whose name follows its configuration folder, so a run that sets `CLAUDE_CONFIG_DIR` finds no sign-in.
- An API key reaches the CLI only through a secret grant, which the person approves and which injects the named variable at dispatch. A profile never carries a key, and no baseline variable does.

`doctor` runs the recipe's sign-in probe on request and reports only whether the CLI is signed in and by which method. The account, address, organization and subscription a probe's output may contain are not stored, logged or shown.

## Limits of control

- The permission or sandbox mode an agent runs under is written in the script a person reviews. Overcoil shows it; it does not impose it and cannot change what the agent does inside it.
- A recipe is advice about a command line, not a guarantee about behavior. `check`'s findings about it are advisory and never make a file invalid ([checks.md](checks.md)).
- An approval pins the command file, not the files an agent reads when it runs: settings, a prompt file, a plugin, a slash command's file, a repository's own instructions, such as its `CLAUDE.md` or `AGENTS.md` files, the hooks and permission rules its settings declare, or the login user's shell rc file, which Claude Code sources for the shell it runs the agent's commands in. A run that reads one does what that file says on the day it runs.
- A recipe pins the versions it was demonstrated against. A newer CLI may rename a flag, change its output or add a way to wait for a person, and the recipe says nothing about versions it was not run against.
- Agent routines usually need a larger `timeout_seconds` than the default, up to the maximum the `format` area allows.

## Agent routines

A command is an agent routine when its `profiles` list names a recipe's `profile`, or its Run block calls a recipe's `executable` as a command word, detected as `check`'s findings detect the call ([checks.md](checks.md)), or the scan of its `bash` block stops at [its bound](checks.md#the-scans-bound), past which such a call can't be ruled out. The `results` area repeats an agent routine's saved examples at least three times ([examples.md](../results/examples.md#repetitions)), because the same inputs can give different output on each run.

## Running in a repository

A routine that works in a repository, through the repository's own slash commands and instructions, follows the `claude-code-repo` recipe, a variant of `claude-code` that lists the `claude-code-repo` profile and accepts `--setting-sources project` in its first `own_configuration` group. What Claude Code then does was established on version 2.1.301 ([decision 0021](../decisions/0021-run-claude-code-in-a-repository-with-its-grants-on-the-command-line.md)), and a script written for it follows from that:

- **`--setting-sources project`** loads the project's `.claude/commands/` files, its `CLAUDE.md` files and the hooks its `.claude/settings.json` declares. A prompt that begins with a slash command, on standard input or as the argument, runs that command, and the rest of the prompt becomes the command's arguments. The prompt goes on standard input, so text from elsewhere never reaches an argv.
- **Trust decides the project's permission rules.** The CLI keeps trust per repository, as the person accepted it in an interactive session: a worktree of a trusted repository is trusted, and a repository at a path nobody trusted is not. A folder that isn't trusted keeps its commands, `CLAUDE.md` and hooks, and loses the `permissions.allow` rules and `permissions.additionalDirectories` of its project settings: the CLI ignores them and says so on standard error. A trusted one applies them, adding grants the script doesn't show. The script names the tools it allows with `--allowedTools` and each folder beyond the working folder with `--add-dir`, where review shows them, and doesn't count on the project's own rules being ignored.
- **The agent's shell** is the login user's shell unless `CLAUDE_CODE_SHELL` names another. Claude Code sources that shell's rc file, such as `~/.zshrc`, inside the run, with the run's variables and secrets in its environment, and keeps the functions and aliases it defines for every command the agent runs. `export CLAUDE_CODE_SHELL="$BASH"` runs the agent's commands in the bundled Bash instead, which sources only a `~/.bashrc`, when the login user has one. The recipe's `agent_shell` names the variable, and `check` reports a call that leaves it unset as `agent_shell_unpinned`.
- **An allow-list is not a boundary.** In `acceptEdits` mode the CLI also runs commands it judges read-only, and file changes inside its working folders, that no rule names. What the agent can reach elsewhere is bounded by the credentials the run holds, such as a token's scope.
- **MCP secrets** go in a server's `headers` as a `${NAME}` reference, in an `--mcp-config` file, with `--strict-mcp-config`. The CLI expands the reference in its own process, so the value is in no argv. A reference to a variable the run doesn't hold is sent as its literal text, so the script stops before starting the CLI when a variable it references is empty.
- **`git push` over HTTPS** takes a token from a variable through a credential helper written inline with shell builtins, `!f() { test "$1" = get || return 0; printf "username=x-access-token\n"; printf "password=%s\n" "$GH_TOKEN"; }; f`, set on the clone after an empty `credential.helper` that clears every other helper, with `GIT_CONFIG_NOSYSTEM=1` and `GIT_CONFIG_GLOBAL=/dev/null`. No process holds the token in its argv, and the keychain helper Apple's Git configures is never asked or handed it. A token never goes into a remote URL, where it is in git's argv and git's stored configuration; `check` reports a secret variable in a URL's user part as `secret_in_url`. The agent needs no token, so the call runs with it unset.
- **A run of it changes something elsewhere and may share a checkout.** Its dry run unsets every token after the clone, passes no `--mcp-config` and pushes nothing, reporting the push it would have made; as a work command it declares `effects: external`, and names a checkout other runs share in `exclusive` ([runners.md](../format/runners.md)); in a flow it works in a worktree under `$OC_FLOW_DIR` that an `always` step removes ([flows.md](../format/flows.md)).
- **`DISABLE_AUTOUPDATER=1`** in the profile keeps a run from updating the installation. The `claude-code` and `claude-code-repo` presets set it; a profile stored from an earlier `claude-code` preset keeps what it was stored with ([profiles.md](profiles.md#presets)). It doesn't hold the installed version still: the login user's own sessions update the same installation. Pinning is the person's, by turning the background update off for the login user and updating by hand, after which the agent routines' saved examples are verified again; `doctor` reports an installed version the recipe wasn't demonstrated against, and says when it is newer than every one that was ([checks.md](checks.md#what-each-check-reports)).

## Delivery

Recipes reach a person's coding agent as authoring guidance through the MCP server, which the `mcp` area specifies, and the same recipes are the tasks the authoring evaluation uses ([`spec/testing/authoring-eval.md`](../testing/authoring-eval.md)): every recipe has at least one task.

## Demonstration record

Versions 2.1.273 and 0.154.0 were run by hand on macOS 27.0 (build 26A428) on Apple silicon. Every run used a stripped environment built to match [the baseline](baseline.md#the-baseline-variables) — `env -i` with `HOME`, `USER`, `LOGNAME`, `TMPDIR`, `LANG=en_US.UTF-8`, a `PATH` of the profile's directory plus `/usr/bin:/bin:/usr/sbin:/sbin`, and `OC_ARTIFACT_DIR` — and ran the script through `bash --noprofile --norc <file>`. The shell was the system Bash at `/bin/bash`, version 3.2.57, because the runs predate the bundled build. The startup controls in [bash.md](bash.md#startup-files) were checked on the bundled build, GNU Bash 5.3.20, in `spikes/bundled-bash/evidence/startup-controls.txt`. Version 2.1.301 was run on macOS 27.0.1 (build 26A434) by the launcher in `spikes/agent-cli/`, which builds the same environment with no terminal and `/dev/null` as standard input, under the bundled Bash 5.3.20 ([decision 0021](../decisions/0021-run-claude-code-in-a-repository-with-its-grants-on-the-command-line.md)). Version 2.1.325 was run on macOS 27.2 (build 26B123) by the same launcher and Bash, with Apple Git 2.54.0, under the `claude-code-repo` preset's `PATH` entry and `DISABLE_AUTOUPDATER=1`, in a scratch repository that `spikes/agent-cli/scripts/setup-scratch.sh` builds, with a project command that fixes one misspelled word and commits it. Its remote was a local smart-HTTP git server that demands Basic credentials, its MCP server a local stand-in, and its token an obviously fake value; a thread counted the process listings, about five a second, in which an argv held that value. The `claude-code` recipe's own invocation was run once on 2.1.325, on the same Mac, launcher and Bash, with `DISABLE_AUTOUPDATER=1` and a `PATH` of the Bash's directory, `~/.local/bin` and `/usr/bin:/bin:/usr/sbin:/sbin`, in a scratch repository from the same script, with a three-line file to read beside the project commands, the settings file's allow rule, additional directory and two hooks, and a local bare remote; no token, fake or real, was in the environment. It passed `--output-format stream-json --verbose` in place of `--output-format json`, both of which `machine_output` allows, to see what loaded. Version 2.1.326 was run on the same Mac, still macOS 27.2 (build 26B123), with the same launcher, Bash, Git, scratch layout, local servers and fake value, and each recipe's `PATH` and `DISABLE_AUTOUPDATER=1` as on 2.1.325: the `claude-code` invocation once, this time with `--output-format json` as written, and the three repository runs. The launcher injects one secret variable, so the MCP run's script copied the fake value from `GH_TOKEN` into `AI_FAKE_KEY` before the CLI's subshell unset `GH_TOKEN`. These runs, like the 2.1.301 ones, reproduce the run environment by hand; none ran inside the helper launchd starts, which is what decision 0021's owner check shows.

| Recipe | Version | What ran | What was observed |
|---|---|---|---|
| `claude-code` | 2.1.273 | The invocation above | Exit 0 in about 2.5 seconds. Standard output held one JSON object with `type` `result`, `subtype` `success`, `is_error` `false`, `num_turns` 1, `permission_denials` empty, and `result` the string `{"ok": true}` |
| `claude-code` | 2.1.273 | `claude auth status --json` | Exit 0, one JSON object with `loggedIn` `true` and `authMethod` naming the subscription login |
| `claude-code` | 2.1.273 | `claude --version` | Exit 0, matching the registry's version pattern |
| `claude-code` | 2.1.301 | The invocation above | Exit 0 in about 6.3 seconds. Standard output held one JSON object with `type` `result`, `subtype` `success`, `is_error` `false`, `num_turns` 1, `permission_denials` empty, and `result` the string `{"ok": true}` |
| `claude-code` | 2.1.301 | `claude auth status --json` | Exit 0, one JSON object with `loggedIn` `true` and `authMethod` naming the subscription login |
| `claude-code` | 2.1.301 | `claude --version` | Exit 0, matching the registry's version pattern |
| `claude-code` | 2.1.325 | The invocation above, with `--output-format stream-json --verbose`, and a prompt asking it to read the file, change nothing and reply with JSON only | Exit 0 in about 8.5 seconds. The result event had `subtype` `success`, `is_error` `false`, 2 turns and `permission_denials` empty, and the reply was the JSON asked for, with no fence. The init event named `permissionMode` `plan`, no MCP server, no `claude.ai` connector and only built-in plugins; no setting source loaded, so no project command or additional directory, and no project hook ran. The one tool call was a read of the file; nothing was written or edited, no shell command ran, and no file changed. It waited for nothing and wrote nothing to standard error |
| `claude-code-repo` | 2.1.325 | `claude --version` | Exit 0, `2.1.325 (Claude Code)`, matching the registry's version pattern |
| `claude-code-repo` | 2.1.325 | The repository invocation above, cloning from the local server, with the project command `/demo-fix NOTES.md` | Exit 0. The envelope had `subtype` `success`, `is_error` `false`, 4 turns, `permission_denials` empty, and the reply the prompt asked for. The file was fixed and one commit added; the push authenticated through the helper, the server seeing the fake value as the Basic password on every request after its challenge, and the remote branch's head was the agent's commit. Both project hooks ran; the folder was not trusted, and the CLI said on standard error that it ignored the project's `permissions.allow` rule and `additionalDirectories` entry. No `zsh` ran under the CLI, and none of 152 listings held the value |
| `claude-code-repo` | 2.1.325 | The same flags with `--output-format stream-json --verbose` and one `--mcp-config` server, written by `jq`, whose `Authorization` header was the reference `Bearer ${AI_FAKE_KEY}` | Exit 0, `success`. The init event listed that server alone, connected, and its one tool as the only MCP tool: with `--strict-mcp-config` none of the account's claude.ai connectors loaded. The server saw the fake value on all 6 requests, and the tool call returned its word. Four plugins loaded, all `builtin`. None of 142 listings held the value |
| `claude-code-repo` | 2.1.325 | A dry run of the repository invocation: the clone made with the token, then the token unset for the rest of the script, no `--mcp-config`, and no push | Exit 0, `success`, one commit made locally, no `GH_TOKEN` in the environment after the clone, and nothing pushed. None of 159 listings held the value |
| `claude-code` | 2.1.326 | The invocation above, as written, with a prompt asking it to read the file, change nothing and reply with JSON only | Exit 0 in about 17 seconds. Standard output held one JSON object, on one line, with `type` `result`, `subtype` `success`, `is_error` `false`, `num_turns` 2, `permission_denials` empty, `terminal_reason` `completed`, and `result` the string of the JSON asked for, with no fence, which `fromjson` parsed. Beside those it carried the CLI's other members, among them `session_id`, `total_cost_usd`, `usage` and `subagent_stats`, which counted no subagent. No file changed, no project hook ran, and it wrote nothing to standard error |
| `claude-code-repo` | 2.1.326 | `claude --version` | Exit 0, `2.1.326 (Claude Code)`, matching the registry's version pattern |
| `claude-code-repo` | 2.1.326 | The repository invocation above, cloning from the local server, with the project command `/demo-fix NOTES.md` | Exit 0. The envelope had `subtype` `success`, `is_error` `false`, 4 turns, `permission_denials` empty, and the reply the prompt asked for. The file was fixed and one commit added; the push authenticated through the helper, the server seeing the fake value as the Basic password on every request after its challenge, and the remote branch's head was the agent's commit. Both project hooks ran; the folder was not trusted, and the CLI said on standard error that it ignored the project's `permissions.allow` rule and `additionalDirectories` entry. No `zsh` ran under the CLI, and none of 63 listings held the value |
| `claude-code-repo` | 2.1.326 | The same flags with `--output-format stream-json --verbose` and one `--mcp-config` server, written by `jq`, whose `Authorization` header was the reference `Bearer ${AI_FAKE_KEY}` | Exit 0, `success`, 6 turns. The init event listed that server alone, connected, and its one tool as the only MCP tool: with `--strict-mcp-config` none of the account's claude.ai connectors loaded. Its only additional directory was the working folder. The server saw the fake value on all 6 requests, and the tool call returned its word. Four plugins loaded, all `builtin`. The file was fixed, committed and pushed as in the run above. None of 136 listings held the value |
| `claude-code-repo` | 2.1.326 | A dry run of the repository invocation: the clone made with the token, then the token unset for the rest of the script, no `--mcp-config`, and no push | Exit 0, `success`, one commit made locally, no `GH_TOKEN` in the environment after the clone, and nothing pushed: the server saw only the clone's requests. None of 82 listings held the value |
| `codex` | 0.154.0 | The invocation above | Exit 0 in about 6 seconds. The `--output-last-message` file held exactly `{"ok": true}`; standard output held the JSON Lines event stream ending in `turn.completed`; the CLI asked for nothing |
| `codex` | 0.154.0 | `codex login status` | Exit 0, one line beginning `Logged in using` |
| `codex` | 0.154.0 | `codex --version` | Exit 0, matching the registry's version pattern |

Which instruction files each CLI reads was established apart from those runs:

- **Codex 0.154.0** ran in a disposable folder against a stand-in endpoint on 127.0.0.1 that recorded each request and answered it with an error. `HOME` and `CODEX_HOME` were in that folder, and `-c` named a model provider whose key came from a variable, so no model ran and no sign-in was read. A chain of folders each held an `AGENTS.md` asking for its own marker word: one folder above a folder holding `.git`, that folder, and the working folder inside it. With the invocation above, the request carried the markers of the `.git` folder and the working folder and not the one above it; with no `.git`, only the working folder's; with `-c project_doc_max_bytes=0` added, none.
- **Claude Code** 2.1.273 was not run for this, because a run reads its sign-in from the keychain, and that version was no longer installed. In the code shipped in version 2.1.300, the project's `CLAUDE.md` files, in the working folder and each folder above it, are read only while `project` is among the setting sources; `--restricted` sets the sources to none as `--setting-sources ''` does, and `--bare`, by its help text, skips `CLAUDE.md` discovery. Version 2.1.301 was run for it: in a disposable repository whose `CLAUDE.md` named a marker word, a run with `--setting-sources project` answered with the marker, and one with `--setting-sources ''` did not.

The 2.1.273 and 0.154.0 invocations ran with the prompt line `Reply with only this JSON and nothing else: {"ok": true}`; the words `with no code fence` were added to the invocations afterwards, from routines whose replies came back fenced, and neither demonstration run saw a fence. The 2.1.273 run also passed no `--strict-mcp-config`, which the invocation gained afterwards. What the flag does is from the CLI's help text, read on version 2.1.318: it uses only the MCP servers `--mcp-config` names, ignoring every other MCP configuration, and the entry for `--restricted`, which ignores the settings files, says to add it to skip MCP servers too. The help text doesn't name the account's claude.ai connectors: that they load under `--setting-sources ''` without the flag, and that none loads with it, was observed on version 2.1.301 ([decision 0021](../decisions/0021-run-claude-code-in-a-repository-with-its-grants-on-the-command-line.md), observation 4). The 2.1.301 run used the invocation as written above, `--strict-mcp-config` and `with no code fence` included.

Two findings from those runs are why the invocations look the way they do. Without `--ignore-user-config`, Codex loaded the login user's configuration: it tried to reach MCP servers that were not running, wrote transport errors to standard error, and failed the turn on a model the account could not use, while `--output-last-message` left the previous run's file untouched. Neither CLI was reachable on a `PATH` without its profile's directory, which is the failure the missing-profile finding exists to catch before a person waits for a scheduled run.

The 2.1.325 and 2.1.326 runs created a project folder under the login user's `~/.claude/projects/` for each working folder, each holding only an empty `memory` folder, which were removed afterwards with the scratch layout, and no transcript is kept. No control run without `--strict-mcp-config` was made on either version, since it would connect the account's real connectors; observation 4 of decision 0021 is the control on record. The `claude-code` run on 2.1.325 used `stream-json`, so the single JSON object `--output-format json` writes was not observed on that version; the run on 2.1.326 used `json` and observed it. Neither attempted a write, so plan mode's refusal of one was not exercised, and neither met a prompt, so a prompt denied rather than waited on was not either; the 2.1.273 and 2.1.301 records show neither.

Every recipe was demonstrated against an installation under `~/.local/bin`, which is what the presets prepend. An installation somewhere else, such as a package manager's directory, needs the profile edited; `doctor` reports the mismatch rather than searching for the program.
