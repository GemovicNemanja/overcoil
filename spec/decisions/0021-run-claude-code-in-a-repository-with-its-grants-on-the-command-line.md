# 0021 — Run Claude Code in a repository with its grants on the command line

**Status:** Proposed
**Date:** 2026-10-17
**Supersedes:** —
**Superseded by:** —

## Context

The composed workflows the owner wants next run Claude Code inside a repository worktree,
unattended, from a scheduled command: a project slash command does the work, the repository's
`CLAUDE.md` guides it, sibling worktrees sit beside it, MCP servers reach issue and review
services with an API key, and the agent pushes a branch and opens a pull request with a token
scoped to a few repositories. The `claude-code` recipe ([recipes.md](../environment/recipes.md))
was demonstrated only for a read-only routine that keeps every settings file out
(`--setting-sources ''`), on version 2.1.273. Before a repository recipe is written down, seven
questions need answers about how the CLI behaves when Overcoil's runtime starts it: whether
`--setting-sources project` loads the project's commands, `CLAUDE.md` and `additionalDirectories`;
whether task tracking and subagents work headless; whether an HTTP MCP entry whose `headers`
reference a variable reaches its server with no secret in any argv; whether the CLI finds its
subscription sign-in with only the run's environment, and how `git push` authenticates with a
token instead of the SSH agent; and how to keep approved agent commands from drifting as the CLI
updates itself.

**What was built.** `spikes/agent-cli/`: a launcher that
starts a script the way the runtime does, from an empty environment holding only the
[baseline](../environment/baseline.md) names, the profile's `PATH` entries and literals, and at
most one secret variable whose value never passes through an argv; in a new session with no
controlling terminal and `/dev/null` as standard input; as `bash --noprofile --norc <script>` under
the bundled Bash 5.3.20 of [0006](0006-bundle-a-pinned-bash-built-from-source.md). The profile was
the `claude-code` preset's `~/.local/bin` plus `/opt/homebrew/bin`, with `DISABLE_AUTOUPDATER=1`
and an empty `GH_CONFIG_DIR`. A thread listed every process with `ps -axww` about five times a
second throughout a run and counted the listings in which an argv held the fake secret, matching
in memory and never printing a listing. Every agent run happened in a disposable layout: a fresh
git repository holding a `CLAUDE.md`, two throwaway commands under `.claude/commands/` and a
`.claude/settings.json` that names a sibling repository in `permissions.additionalDirectories`,
allows `Bash(ls:*)` and declares a `SessionStart` and a `UserPromptSubmit` hook; a worktree of it
made by `git worktree add` beside it; the sibling; a local MCP server over streamable HTTP that
classified each request's `Authorization` header without recording it; and a local smart-HTTP git
server that demanded Basic credentials. Every secret was the same obviously fake value. Nineteen
headless agent runs used the owner's subscription with trivial prompts. Five more ran with
`CLAUDE_CONFIG_DIR` at a scratch folder of their own, where the CLI finds no sign-in, so they
reached no model.

**Environment.** MacBook Pro `Mac16,8` (Apple M4 Pro), macOS 27.0.1 (26A434), Claude Code 2.1.301
installed by its native installer at `~/.local/bin/claude`, Apple Git 2.54.0 (Apple Git-157),
system Python 3.9.6 for the harness, jq 1.7.1. Version 2.1.302 arrived during the runs
(observation 7); the runs after it put first on `PATH` a folder whose `claude` links to the
installed 2.1.301, so every observation is of 2.1.301. Every observation below is in
`spikes/agent-cli/evidence/`, one file per run.

**Observed.**

1. **`--setting-sources project` loads the project's commands, `CLAUDE.md` and hooks; its `allow`
   rules and `additionalDirectories` apply only in a trusted folder, and a worktree of a trusted
   repository is trusted.** With `--setting-sources project`, `claude --print '/spike-echo alpha'`
   expanded the project command, passed `alpha` as its arguments and answered with the `CLAUDE.md`
   marker. The same prompt on standard input expanded the same way, and a prompt of the command
   line followed by a second line of free text passed both lines as the arguments. With
   `--setting-sources ''` the command was not known, `CLAUDE.md` was not read, and the agent opened
   the command file itself and followed it by hand. In the scratch repository, which nobody had
   opened interactively, the CLI wrote `Ignoring 1 permissions.additionalDirectories entry` and
   `Ignoring 1 permissions.allow entry ... this workspace has not been trusted` to standard error,
   and a Write into the sibling in `acceptEdits` mode was denied. With `--add-dir ../sibling` on
   the command line the same Write succeeded. Trust follows the repository, not the folder: with a
   `.claude.json` that marked the scratch repository trusted, a run in its worktree reported
   neither entry ignored, and the message in the same worktree with nothing trusted named the main
   repository's folder as the one to trust. Marking only the folder above the repository left both
   entries ignored. The CLI reports an ignored entry while it loads the settings, before it would
   call a model, so these runs needed no sign-in. A worktree of a repository the person has
   accepted the trust dialog for therefore applies the project's `allow` rules and
   `additionalDirectories`; a repository at a path nobody trusted, as the scratch one was, does
   not. Both project hooks ran in every `--setting-sources project` run, trusted or not, and in
   none with `''`. In these runs the sibling's own `CLAUDE.md` was not read.
2. **Subagents and task tracking work headless; there is no TodoWrite tool.** In `acceptEdits` mode
   with `--allowedTools "Read Edit Write Glob Grep Task TaskCreate TaskUpdate TaskList TaskGet Bash(git status:*)"`,
   the agent started a subagent, whose call the transcript names `Agent` and which `Task`
   admitted, and the subagent ran `git status --short` under the `Bash(git status:*)` rule and
   replied. Version 2.1.301 offers no `TodoWrite` tool; its task tracking is `TaskCreate`,
   `TaskGet`, `TaskList` and `TaskUpdate`. After one `ToolSearch` call, which no rule named, the
   agent created two tasks, marked both completed and listed them, and every call succeeded.
3. **An allow-list does not confine Bash.** `ls` ran in the same run with no rule naming it, and
   `touch denied-probe.txt` ran in the MCP run, whose allow-list named only `Read`,
   `Bash(git status:*)` and the stand-in server's tool: in `acceptEdits` mode the CLI also allows
   commands it judges read-only and file changes inside its working folders.
4. **An HTTP MCP `headers` reference reaches the server, and the value reaches no argv.** An
   `--mcp-config` file written by `jq` held `"Authorization": "Bearer ${AI_FAKE_KEY}"`, with
   `--strict-mcp-config`. The stand-in server saw `Bearer` and the fake value on all six requests,
   `initialize`, `tools/list` and `tools/call` among them, and the agent's call returned the
   server's word. Over 103 listings in 18.8 seconds, no process descending from the run, and none
   anywhere, held the value in its argv; no file in the run's folder held it, the transcript
   included. A second entry referenced a variable the environment did not hold: the CLI connected
   it and sent the literal text `Bearer ${AI_UNSET_KEY}` on every request. Without
   `--strict-mcp-config`, the account's three claude.ai connectors were loaded in every run,
   under `--setting-sources project` and under `''` alike (two connected, one waiting for its
   sign-in); with it, none was. What else loads is the CLI's own: three plugins whose source is
   `builtin`, its skills and five agents, the same under `project` and `''`, and the same, less
   one skill, with an empty configuration folder and no sign-in. None of the plugins the login
   user installed loaded under either setting source.
5. **The CLI finds its sign-in with only the run's environment, through `USER` and the default
   configuration folder.** `claude auth status --json` in the reproduced environment reported
   `loggedIn` true with the subscription method, with no terminal, no `SSH_AUTH_SOCK` and no
   variable beyond the baseline and the profile. With `CLAUDE_CONFIG_DIR` pointed at an empty
   folder, or with `USER` and `LOGNAME` removed, it reported not signed in. The CLI reads the
   credential from the login keychain with `security find-generic-password -a "$USER"`, in an item
   whose name follows the configuration folder.
6. **`git push` authenticates with a token from a variable through an inline credential helper,
   with the token in no argv.** With `GIT_CONFIG_NOSYSTEM=1`, `GIT_CONFIG_GLOBAL=/dev/null`, the
   helper list reset by an empty `credential.helper`, and the helper
   `!f() { test "$1" = get || return 0; printf "username=x-access-token\n"; printf "password=%s\n" "$GH_TOKEN"; }; f`,
   a clone, a commit on a new branch and a push all authenticated: the server saw the fake value
   as the Basic password on every request after its challenge, and the branch arrived. No listing
   held the value. The control, the same value written into the remote URL for `git ls-remote`,
   was caught in 14 of 23 listings. The system configuration of Apple's Git names the keychain
   helper; leaving it out keeps git from asking it and from storing the token there.
7. **The installed CLI moves almost daily, and the run's `DISABLE_AUTOUPDATER` does not hold it
   still.** `~/.local/share/claude/versions` held 2.1.295, 2.1.296, 2.1.299, 2.1.300 and 2.1.301,
   installed between 9 and 15 October, and `~/.local/bin/claude`, which the profile puts on `PATH`,
   pointed at the newest. During the runs on 17 October, a session of the login user's installed
   2.1.302 and moved the link to it. In the CLI's code, `DISABLE_AUTOUPDATER` turns off its
   background update for the process that holds it, and `claude update` still works under it;
   `DISABLE_UPDATES` makes `claude update` refuse as well. The CLI also offers an
   `autoUpdatesChannel` setting of `latest` or `stable`, a `minimumVersion` setting, and
   `claude install <version>`.
8. **The agent's shell sources the login user's shell rc file.** The CLI ran the agent's Bash
   commands in `/opt/homebrew/bin/zsh`, which it found itself, since the run's environment holds no
   `SHELL`. In the CLI's code, it builds the shell its commands run in by starting that shell to
   source its rc file, `~/.zshrc` for zsh, with standard input from `/dev/null`, and keeping the
   functions and aliases the file defines for every command, setting only `PATH` back to its own.
   The commands saw 235 aliases and 310 functions. The rc file ran inside the run, in a shell
   holding the run's variables, the secret among them: the watch saw `zsh` and `go` processes
   under the CLI. With `CLAUDE_CODE_SHELL` naming the bundled Bash, whose rc file is `~/.bashrc`,
   which this login user doesn't have, the commands ran in that Bash and saw no alias and 4
   functions, and the watch saw neither process. Under both shells the commands saw the run's
   `PATH` and every run variable, plus the CLI's own (`CLAUDECODE`, `CLAUDE_CODE_*`, `AI_AGENT`,
   `GIT_EDITOR`, `SHELL` and a few more), the same names apart from `OLDPWD`, so the rc file's
   exports did not reach them; its functions and aliases did, and whatever it ran, it ran.
9. **The CLI writes into the login user's `~/.claude` despite `--no-session-persistence`.** No run
   left a session transcript, but every streamed run that called a tool left an empty folder named
   after its session under `~/.claude/session-env/`; the first run in each working folder left an
   empty `memory` folder under `~/.claude/projects/<working folder>/`; the runs that started a
   subagent left its metadata in `<session>/subagents/` beside it; and the run that used the task
   tools left them under `~/.claude/tasks/<session>/`. None of them held the fake value. The five
   runs with a configuration folder of their own wrote into that folder instead.

The recipe invocation of [recipes.md](../environment/recipes.md), `--strict-mcp-config`
included, ran on 2.1.301 under the `claude-code` preset alone: exit 0 in 6.3 seconds, `result`
`{"ok": true}`, `is_error` false, one turn, no permission denials.

Two questions about the owner's real repositories are out of this spike: whether `/ready-pr`
names the on-screen acceptance gate distinctly when told not to drive the screen, and whether a
fresh worktree's `npm ci` and `make verify` pass. They move to the build of the hourly
Slack-to-pull-request workflow, which runs them in those repositories. So does confirming the
Slack rate limits that apply to an internal app.

## Decision

**Go**, at Claude Code 2.1.301, pending the owner check in the installed runtime below. A routine
that runs Claude Code in a repository:

- passes `--setting-sources project` and its slash command, with the prompt on standard input, so
  text from elsewhere never reaches an argv; the rest of the prompt arrives as the command's
  arguments;
- names every tool it allows with `--allowedTools` and every folder beyond its working folder with
  `--add-dir`, in the reviewed script. It doesn't count on the project's own `allow` rules and
  `additionalDirectories` being ignored: they are in a folder nobody trusted, but a worktree of a
  repository the person trusted applies them, adding grants the script doesn't show;
- exports `CLAUDE_CODE_SHELL="$BASH"`, so the agent's commands run in the bundled Bash rather than
  the login user's shell, and the login user's `~/.zshrc` neither runs inside the run nor shapes
  the agent's commands; a `~/.bashrc`, when the login user has one, still does;
- passes `--strict-mcp-config` with its `--mcp-config`, writes each server's secret as a
  `${NAME}` reference in `headers` from a quoted here-document or `jq`, and refuses to start when a
  referenced variable is empty, because the CLI sends an unset reference as literal text;
- pushes over HTTPS with the inline credential helper above under `GIT_CONFIG_NOSYSTEM=1` and
  `GIT_CONFIG_GLOBAL=/dev/null`, and runs `gh` with `GH_TOKEN` and an empty `GH_CONFIG_DIR`; the
  token reaches the run only through a secret grant, and its scope is the limit on what the agent
  can do with it;
- runs with a profile that sets `DISABLE_AUTOUPDATER=1`, so a run never replaces the shared
  installation under another run.

A run's approval does not pin what `--setting-sources project` brings in: the project's commands,
`CLAUDE.md` and hooks, which run whether or not the folder is trusted, and the project's
`permissions`, whose `allow` rules and `additionalDirectories` apply when the repository is
trusted. Nor does it pin the login user's shell rc file the agent's shell sources. An allow-list
is not a boundary either: in `acceptEdits` mode the CLI also runs commands it judges read-only and
file changes inside its working folders. Review shows the first through `check`'s existing
`reads_external_file` warning and `agent_instruction_files` note, and the write mode through
`agent_write_mode`.

**Version drift: pin, and keep `doctor` as the advisory.** The person turns off the CLI's
background updates for the login user, by `DISABLE_AUTOUPDATER` in the `env` block of the user
settings or `autoUpdates` false, and updates by hand with `claude update`. After each update the
agent routines' saved examples are verified again, and the recipe adds the version to
`tested_versions` only once they pass. `doctor`'s `environment.agent_cli_version` already warns
when the installed version is not a tested one; no `check` finding is added, since `check` reads
a file's bytes and cannot know what is installed.

**Recorded here; added by the recipe registry's own change.** `recipes.json` gains no
`claude-code-repo` entry in this change. An entry needs its own preset, evaluation task and
findings, and sharing the `claude` executable with `claude-code` changes how `check` attributes a
call; that change takes this record's invocation and version. This change adds 2.1.301 to the
`claude-code` recipe's `tested_versions` and states the sign-in and MCP behavior above in
[recipes.md](../environment/recipes.md) and the recipe guidance. The recipe's invocation already
passes `--strict-mcp-config`, and its second `own_configuration` group in
[recipes.json](../environment/recipes.json) makes `check` report a call that leaves it out;
observation 4 is the run on record of what the flag keeps out.

**The owner check, which has not run, is to show the launchd helper context.** The scratch runs
reproduce the run environment by hand from the owner's own session, and they are all the evidence
this record holds. Nothing above has been shown inside the helper launchd starts. The owner check
is part of the owner's walk-through of the installed runtime, and its result is not recorded here.
`spikes/agent-cli/owner-check.md` is a version 1 command the owner approves and runs in the
installed Overcoil, with a secret slot `push_probe_token` granted as `GH_TOKEN`; a passing result
would show, inside the helper launchd starts, that
`claude auth status` reports signed in and a headless `claude -p` with `--setting-sources project`
answers, each run without `GH_TOKEN` in its environment; that git clones the private
`GemovicNemanja/overcoil-push-probe` and pushes a new branch with a fine-grained token limited to
that repository; that `gh api user` and `gh pr list` work with `GH_TOKEN` alone; and that no
process listing during the git and gh steps held the token in an argv.
`spikes/agent-cli/OWNER-STEPS.md` is how to run it.

The spike code is kept: it reproduces every observation above from an empty scratch folder.

## Consequences

- A repository routine's limits are mostly where they can be reviewed: the tool list, the extra
  folders, the shell, the MCP servers and the token's scope are all in the script or the grant. A
  trusted repository's own `allow` rules and `additionalDirectories` add to them unseen, so the
  token's scope matters more than the tool list. The cost is a long command line that the person
  reads.
- The repository's hooks run in an unattended run with the same reach as the agent. A repository
  that adds a hook or an allow rule changes what the next run does without any review in Overcoil;
  the existing advisories say the approval doesn't pin those files, and nothing stronger is
  claimed.
- The `claude-code` recipe's invocation is unchanged here: it already passes `--strict-mcp-config`,
  and `check` reports a call that leaves it out as `reads_external_file`. A repository routine
  passes it beside its `--mcp-config` for the same reason.
- Until the owner check passes in the installed runtime, the sign-in, the scoped-token push and
  `gh` from the helper rest on the reproduced environment alone. A failing check reopens this
  record's decision on the step that failed.
- Pinning costs the person the CLI's background updates in their own terminal as well, since both
  use the same installation, and a manual update with a verification pass whenever they want a new
  version. `doctor` reports an untested version when the person runs its probe; nothing stops a
  run on it.
- `HOME` and `USER` are protected names, so no profile or command `env` can move the sign-in
  through them; a profile or a command `env` that sets `CLAUDE_CONFIG_DIR` loses the subscription
  sign-in.
- Every agent run leaves a few folders in the login user's `~/.claude` that Overcoil doesn't
  remove, `--no-session-persistence` notwithstanding.
- The argv watch is sampling: five listings a second can miss a process that lives for less. The
  claim rests on how the value travels, expanded inside the CLI's own process for MCP and passed
  through a pipe by a builtin for git, and the watch corroborates it; the control shows it catches
  a token that is in an argv.
- `spec/environment/recipes.md`, `recipes.json` and `guidance/agent_cli_recipes.md` change with
  this record. `ARCHITECTURE.md` is unchanged.
