# Changelog

The notes of each published version of Overcoil, newest first. Each version's section says what changed since the published version before it: what you can do now and what was fixed. Its GitHub release page shows the same notes.

## 0.11.8 - 2026-12-31

- If macOS's notification service restarts, Overcoil reconnects by itself.
- Setup says when macOS refuses to ask about notifications, and lets you try again.
- After you press Allow for notifications, you can see that Overcoil is asking.

## 0.11.7 - 2026-12-30

- A long step shows what it's doing right now and how long it has been running.
- A command can run several times at once, if you allow it in the Commands window.
- An offer stays in Needs you until it really starts.
- The menu, results and notifications name the issue or item a run is for.
- A command with several steps shows them while it runs, and what each one did.
- Long reports in a result start collapsed, and you can expand them.
- Copy details copies the whole result, with its steps and reports.
- The running spinner is clearer, and windows have a thinner scrollbar.
- The menu's Running, Needs you and Recent sections are separate, and each scrolls by itself.
- A result shows its text in full, and links look like the rest of the window.
- Pressing Run shows right there that the command is running, with a Stop button, and how it ended.
- The menu's Running row lines up with the rows around it.
- Deleting a command removes its schedule from the Schedules window.
- If macOS stops showing Overcoil's notifications, Needs you says so and lets you turn them back on.
- Notifications keep working after an update.

## 0.11.1 - 2026-12-23

- Editing a low-risk command no longer sends the high-risk flows that use it back to you for approval.
- `update.sh` opens Overcoil again when the update is done.
- The history no longer says that commands which need no approval are awaiting review.

## 0.11.0 - 2026-12-23

**Low-risk commands run without asking**

- A command whose file says `risk: low` runs without your approval, on demand, on a schedule or from a button, also when it uses a saved secret, a profile or a protected folder. Creating and changing one doesn't ask either. A file can still ask for Touch ID on each run with `run: touch_id`.
- A command whose file says `risk: high` still waits for one Touch ID for each exact version. These are the two labels now. Files with the old words keep working: `destructive` means high, and `confirm` means low but still asks for Touch ID on each run, unless the file says otherwise.
- Whoever writes a command sets its risk, and Overcoil doesn't check it. If other people can edit your command folder, they could add a command that uses your secrets, and Overcoil wouldn't ask you.
- This applies to the commands you already have, from this update on. To be asked again before low-risk commands use secrets, profiles or protected folders, set `access: true` under `approval`, `needed_when` in `overcoil.yaml`. To approve every command, set `always: true` there.
- Setup asks which you want, and connecting an agent has a switch for letting it run low-risk commands. An agent you connected before keeps the access it has.
- One Touch ID on a flow also covers the low-risk flows inside it, and its page lists every command it approves.

**Settings**

- You can set notifications about finished runs for one command, folder, agent or schedule, keep the Mac awake for one command or schedule, and limit how many runs one agent has at a time.
- New in `overcoil.yaml`: how many runs may wait, how long a stopped run gets to finish, and whether turning off a command also stops its runs.

**Commands and results**

- A command file can carry properties of your own, such as the dates a note editor adds. Overcoil ignores them, and changing them never asks for approval.
- Command files in `.trash` and `.Trash` folders are ignored.
- A flow's result shows its summary and links, and names the step that failed and why.
- Offers a flow leaves in Needs you say what each one is for, and go away while their command's file is gone.
- Copy buttons show a check when the text was copied.

**Fixes**

- A `bash` command that runs without approval starts again. macOS had reported its copy of Bash as damaged.
- The menu no longer shows its sections on top of each other after closing during an animation.
- Windows whose content fits no longer show a scroll bar.

Install it with `brew install --cask gemovicnemanja/tap/overcoil`, or download Overcoil-0.11.0.zip from this release. It needs a Mac with Apple silicon and macOS 15 or later.

## 0.10.3 - 2026-12-18

**Motion**

- The app moves with spring animations: panels such as a schedule's editor, notes and Show code fade in as they open, rows ease into lists, the Appearance switch's thumb stretches as it slides, and buttons answer a press. A window grows on macOS's own resize when its content does. With Reduce Motion on, things fade in place instead of moving.

**Fixes**

- The background runtime keeps running when something asks Overcoil to quit while the app is closed, such as a script running `quit app "Overcoil"`. Before, it stopped, and runs and schedules waited until you opened the app again. It now stops only for a logout, restart or shut down.

Install it with `brew install --cask gemovicnemanja/tap/overcoil`, or download Overcoil-0.10.3.zip from this release. It needs a Mac with Apple silicon and macOS 15 or later.

## 0.10.2 - 2026-12-18

**Run without asking**

- A command can run automatically whatever its risk, when its file says `run: automatic`. When a destructive or confirm-risk command will run without asking you, its approval page says so before you approve it.

**Settings**

- When lines in `overcoil.yaml` can't be applied, Needs you lists each one with the reason, and Fix with hands them to your agent to correct. A change that loosens Overcoil's checks still waits for your Touch ID.

**Updates and installing**

- Overcoil also checks for an update each time it opens, not only at night, and installs what it finds by the same rules: signed by its author, once nothing is running.
- Overcoil keeps one installed copy. When both Applications folders hold it, the extra copy opens the installed one and quits; `install.sh` installs to /Applications and won't install beside another copy.

**License**

- From 0.10.2, Overcoil is licensed under the Apache License 2.0. Releases 0.10.1 and earlier remain under the Functional Source License, FSL-1.1-ALv2.

Install it with `brew install --cask gemovicnemanja/tap/overcoil`, or download Overcoil-0.10.2.zip from this release. It needs a Mac with Apple silicon and macOS 15 or later.

## 0.10.1 - 2026-12-17

The first public release. Overcoil turns the things you repeat on your Mac into commands your agents write and you approve, and runs them for you on demand or on a schedule.

**Write and approve**

- Claude Code or Codex writes each command over MCP as a plain Markdown file in a folder you choose, checks it against Overcoil, and can save example cases that show it works.
- One Touch ID approves each exact version, and changing the file asks again. A command that uses no secret, profile, schedule or button can run without approval for the agents you allow; it gets nothing Overcoil adds.

**Run**

- Run a command from the Commands window, the `overcoil` command line, Raycast, a Stream Deck key or your agent, or on a schedule you can pause and resume in the Schedules window.
- Flows chain approved commands into steps with typed outputs, conditions, retries and clean-up steps.
- The menu bar shows what needs you, what is running and your recent runs with who started them. Stop ends a run from the menu or its result: what it already did stays done, and a flow still runs its clean-up steps.

**Results and fixes**

- Every run keeps its output, a structured result and its artifacts. Notifications tell you when a run fails or something needs you.
- Fix with hands a failed run to your agent, and its fix comes back to you for one Touch ID.

**Secrets and settings**

- Secrets are kept in your Keychain and saved in the Secrets window. A command you approve can use one by its name, and values are never shown.
- Every default lives in `~/Overcoil/overcoil.yaml`. Preferences apply when you save it; a change that loosens Overcoil's checks, deletes kept data or cuts off access waits in the app for your Touch ID.
- Overcoil keeps itself up to date: each night it installs the newest release signed by its author, once nothing is running. Turn it off with `auto_update` in the settings file.

Install it with `brew install --cask gemovicnemanja/tap/overcoil`, or download Overcoil-0.10.1.zip from this release. It needs a Mac with Apple silicon and macOS 15 or later.
