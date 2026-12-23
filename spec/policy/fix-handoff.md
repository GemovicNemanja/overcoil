# Fix with an agent

A failed run's result view offers "Fix with" and the name of an agent: one press hands the run's repair package to the person's own coding agent, opened in the command's folder with a request to fix the command (`ARCHITECTURE.md` §7.3, §9.1, [decision 0024](../decisions/0024-run-commands-as-an-engine-with-one-tap-per-change.md)). The press starts a program the person already has, with a prompt, so this document states what it hands over, what it starts, and what it never does. How the button and its menu look is [core-screens.md](../design/core-screens.md#run-result)'s.

## Targets

| Target | `agent.use` and `agent.open_in` | Found when | What the press does |
|---|---|---|---|
| Claude Code in a terminal | `claude-code`, `terminal` | A `claude` program is on the [login shell's `PATH`](#the-agent-program). The Claude app puts no `claude` program there, so the Claude app alone doesn't offer this target | Opens a new window of the [terminal](#the-terminal), already running `claude` in the command's folder with the fix prompt, so the session starts at once |
| Codex in a terminal | `codex`, `terminal` | A `codex` program is on the login shell's `PATH`, or else the one inside the ChatGPT app's bundle (`com.openai.codex`). The bundled path is undocumented, so it is read where the installed app keeps it and offered only when that program answers its version | The same, running `codex -C` with the command's folder and the fix prompt |
| The Claude app | `claude-code`, `app` | macOS lists an application for the `claude` link scheme | Opens `claude://code/new` with `q` the fix prompt and `folder` the command's folder: a new session in the app's Code tab with the request typed in, waiting for the person to send it |
| The ChatGPT app | `codex`, `app` | macOS lists an application for the `codex` link scheme | Opens `codex://new` with `prompt` the fix prompt and `path` the command's folder, waiting the same way |

- **Only what is installed is offered.** A target that isn't found is left out of the button and its menu. With none found, the result view offers "Copy fix prompt" alone.
- **A terminal target is named with its terminal,** "Claude Code in iTerm", in the button's help, the menu and setup, from the terminal detected when that surface is shown.
- **Desktop targets never send on their own.** The vendors' links only fill in a new session; the person reviews the request and presses Send in the agent's app.
- **The default** is the target the settings file's `agent` names ([settings-file.md](../storage/settings-file.md#what-a-key-means)): `agent.use` and `agent.open_in` together, so `claude-code` with `terminal` is Claude Code in the terminal and `codex` with `app` is the ChatGPT app. Setup's connect step writes `agent.use` for the first agent the person connects. With `fix_failed_runs.ask_each_time` true, with no valid `agent.use`, or with a default that isn't found, the main part of the button opens the menu.
- **The menu** under the button's arrow lists every target found in two groups, "Starts working right away" for the terminal targets and "Opens with the fix ready to send" for the apps, the default marked "Default", then "Copy fix prompt", then one "Ask me each time" checkbox. Picking a target hands the run to it and makes it the default, setting `agent.use` and `agent.open_in`; the checkbox sets `fix_failed_runs.ask_each_time`. Both write the settings file as [settings-file.md](../storage/settings-file.md#where-it-is-and-when-it-is-read) states.

## The terminal

A terminal target opens the person's default terminal, found again at each use and never cached, so a default the person changes is used from the next press.

- **The default terminal** is the application macOS opens a shell script with: the default handler Launch Services gives for the content type `com.apple.terminal.shell-script`, the type of a `.command` file, and, when it gives none, for `public.shell-script`. The app reads it with `NSWorkspace`'s `urlForApplication(toOpen:)` for a `UTType`, and names the terminal by the handler's bundle identifier:

  | Bundle identifier | Terminal | `terminal:` value |
  |---|---|---|
  | `com.apple.Terminal` | Terminal | `terminal` |
  | `com.googlecode.iterm2` | iTerm | `iterm` |
  | `com.mitchellh.ghostty` | Ghostty | `ghostty` |
  | `net.kovidgoyal.kitty` | kitty | `kitty` |
  | `dev.warp.Warp-Stable` | Warp | `warp` |

- **The settings file can name one.** `agent.terminal` is `default`, its default, which uses the detected terminal, or one of the values above, which uses that terminal whatever the default is, while it is installed.
- **Terminal is the fallback.** When Launch Services gives no handler, when the handler is none of the terminals above and so can't be told to run a command, or when the terminal the settings file names isn't installed, the target opens Terminal.
- **How each one starts.** Terminal and iTerm open a `.command` file Overcoil writes, opened with that application. The app writes it in its own per-user temporary folder, mode `0700`, and the file removes itself as it starts. Ghostty and kitty start through `open -na` with the command after `--args`, run by `zsh -lc`. None uses Apple Events, so no Automation permission is asked for. Warp can't be told to run a command: its target copies the command and opens Warp, and the person pastes it ("Copy the command and open").
- **Detection only reads.** Finding the terminal asks Launch Services and reads bundle identifiers; it never sets a default handler, registers a type or changes anything the person chose. It sits behind a platform interface (`ARCHITECTURE.md` §2.2, §4 principle 9 of `AGENTS.md`), which tests replace with a fake that reports a handler, none, or one that isn't a terminal.

**Documented and inferred.** Each claim this section relies on, and its basis:

| Claim | Basis |
|---|---|
| `urlForApplication(toOpen:)` taking a `UTType` returns the default application that opens that content type, or nil, on macOS 12 and later; `LSCopyDefaultRoleHandlerForContentType`, which takes a role, is deprecated since macOS 12 | Documented by Apple |
| `public.shell-script` is the identifier of the shell script type (`UTType.shellScript`) | Documented by Apple |
| `com.apple.terminal.shell-script` is the type of a `.command` or `.tool` file, conforms to `public.shell-script`, and Terminal claims it in the Shell role | Read from Terminal's own `Info.plist` on macOS; not on Apple's documentation pages |
| Making iTerm, Ghostty, kitty or Warp the default for that type makes it the handler Launch Services returns | Inferred from how Launch Services resolves handlers; tested on a Mac before the result view relies on it, in the release walk's `fix-with-terminals` |
| The bundle identifiers of Terminal and iTerm | Read from the installed applications |
| The bundle identifiers of Ghostty, kitty and Warp | Inferred from the vendors' releases; tested on a Mac before the result view relies on them, in the release walk's `fix-with-terminals` |
| The ChatGPT app keeps its own `codex` program in its bundle at `Contents/Resources/codex-cli/bin/codex`, the launcher its command-line package's `codex-package.json` names, and earlier releases at `Contents/Resources/codex`; the first of the two that answers its version is used | The first read from the installed app, the second inferred; the program is used only when it answers its version, and the release walk's `fix-with-terminals` checks the place |
| iTerm opening a `.command` file and kitty starting through `open -na` without a prompt on the current macOS | Inferred; tested on a Mac before the result view offers them, in the release walk's `fix-with-terminals` |


## The agent program

The same detection, at each use and behind the same interface, finds which program a terminal target starts. It looks for `claude` or `codex` on the `PATH` the person's login shell sets: the shell named by the account database, started with `-i -l -c` to print its `PATH` and nothing else, with no terminal and an empty standard input, and bounded at 5 seconds, after which nothing is found. The first executable regular file of that name in a directory of that `PATH` is the program. For Codex, when none is there, the program inside the ChatGPT app's bundle is used, as [Targets](#targets) states. The terminal then runs the program by that absolute path. A terminal starts an interactive login shell, and the line that adds the agents' folder, such as `~/.local/bin`, to `PATH` often sits in a file only an interactive shell reads, such as zsh's `~/.zshrc`, so the shell is started interactive too, and finds the programs a terminal finds. Starting it runs the person's own startup files, as opening a terminal does; the detection itself writes nothing.

The login shell and the bundled program's version probe start with their responsibility disclaimed, in the app's own environment and working directory, and so does `/usr/bin/open` for a press ([decision 0029](../decisions/0029-start-the-programs-overcoil-runs-for-itself-disclaimed.md)). Startup files, and the programs they and the `PATH` name, are files any process of the person's can change, so macOS judges each as the program it starts as, never as `Overcoil.app`, and Overcoil's Full Disk Access reaches none of it or anything it starts. macOS judges a disclaimed process by the bundle holding the program it starts as, so the app never starts a program that, its links resolved, lies in an application bundle Overcoil's team signed, or whose `#!` line names an interpreter there: a ChatGPT app's bundled program that does is never asked its version and isn't offered. An app that can't tell its own team, as an unsigned or ad-hoc build can't, counts every bundle as its own. Where the disclaim call is missing nothing starts: detection finds no program and no terminal target is offered, and a press falls back to "Copy fix prompt".

## What is handed over

- **The repair package, as the runtime built it.** The press asks the runtime for the run's repair package ([repair-package.schema.json](../results/repair-package.schema.json)), with every secret value omitted and every known sensitive value masked (`ARCHITECTURE.md` §7.3, §8.5). Nothing else of the run is handed over: no unredacted output, no artifact beyond what the package names, no input the package masks.
- **It goes into a file, never into a command line or a link.** The app asks with `decision.write_repair_file` ([decisions.md](decisions.md#decisionwrite_repair_file)), and the runtime writes the package to `<support>/fixes/<run id>.json` ([layout.md](../storage/layout.md)): exactly the document `repair.build` built and `repair.get` returns, redacted as it was built, with no secret value. It is a regular file of mode `0600` in a directory of mode `0700`, replacing any earlier one for that run, and a link at either place is refused, never followed. Retention removes the file when it removes the run's payloads or a repair package of the run ([retention.md](../storage/retention.md#the-job)).
- **The fix prompt names only the file, the command and the run's problem.** It is fixed text from the app's strings with the package file's absolute path, the command's title and its file's path, and, when the run has a problem ([operations.md](../protocol/operations.md#problems)), its ID and the command line `overcoil problems show <id>`, and asks the agent to read the package and propose a fix to the command file. An agent whose connection may read the problem reads it there; one that can't gets `not_found` and still has the package. The run's output, inputs and result never appear in the prompt, a program's arguments, a `.command` file or a link.
- **Paths are checked before they are used.** A folder or file path that holds a control character, or that the target's link would cut, is never passed: the press falls back to "Copy fix prompt" and says why. A link would cut what it carries when it is longer than 2,048 bytes, percent-encoded, whatever the target; the owner's release walk checks that bound against the ChatGPT app. Every path a `.command` file or `zsh -lc` receives is quoted as one shell word.

## The settings file's problems

The page of the settings file's problems ([core-screens.md](../design/core-screens.md#the-settings-files-problems)) offers the same split button, with the same targets, default, menu, terminal and agent program as a failed run's. Its press hands over the problems in place of a run:

- **No package and no decision.** The press asks the runtime for nothing: it writes no file and appends no record. The agent opens in the settings file's folder, `~/Overcoil`, with the settings prompt, and a terminal target's `.command` file is `overcoil-fix-settings.command`.
- **The prompt names only the file and its problems.** It is fixed text from the app's strings with the settings file's absolute path and, for each problem `runtime.status` reports, in its order, its line, its member's dotted name, its reason's code and the sentence the page shows for it, then the request to correct the file so Overcoil can apply it, keeping every other line and comment. Nothing the file holds is in it: no value of a line, no comment and no other line.
- **What only the person grants.** While a problem is `needs_the_app`, the prompt also says that such a line asks for what only the person can grant, in Overcoil's Connections window for a client's line, its Commands window for a folder's, or both, and that the agent must never try to grant it any other way and may only offer to take that line out. The settings file can't grant it either ([settings-file.md](../storage/settings-file.md#safety-values-the-file-asks-the-chain-decides)), so a line the agent writes back asks for nothing new.
- **Checked as a run's is.** The folder, the file's path and the prompt never hold a control character, and a link never carries more than its bound: a press that would falls back to "Copy fix prompt" and says why. A long list of problems may make the link too long for a desktop target, which then copies the prompt.
- Whatever the agent changes in the file is read as any edit is: a line that loosens a safety value waits for the person's Touch ID, and a line only the app grants stays a problem.

## What the press starts, and what it never does

- **It starts the person's own agent session,** under the person's own account, configuration and permission defaults. Overcoil passes no permission mode, no flag that skips the agent's own approvals, no MCP configuration and no credential, and adds nothing to the agent's environment.
- **It starts nothing Overcoil approves or runs.** The press is no run request: no gate is evaluated, no run is recorded, and no command runs. It grants nothing either: its one decision, `decision.write_repair_file`, is the person's share of the package, as `decision.share_repair_package` is, and appends no record.
- **Whatever the agent proposes comes back as an ordinary proposal** through its own connection, and the changed command needs its one tap before it runs again ([approval.md](approval.md#what-an-approval-covers)).
- **It is the person's explicit share.** Handing the package to an agent is the person's own action (`ARCHITECTURE.md` §4.5), made by pressing the button or a menu item, never on a notification's arrival or a run's end.
- **No claim of a fix.** The result view says the agent was asked; it never says the command was fixed, and a later run's outcome is the only evidence.

