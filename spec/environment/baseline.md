# The baseline environment

Every run starts from the same environment, whatever surface asked for it: the app, the CLI, MCP, a shim or the scheduler. The request carries no environment, and the runtime's own environment is not the run's.

## The baseline variables

A run's environment begins as exactly these variables and nothing else.

| Name | Value |
|---|---|
| `HOME` | The login user's home directory, as the operating system reports it for that user |
| `USER` | The login user's short name |
| `LOGNAME` | The same value as `USER` |
| `TMPDIR` | A private directory the runtime creates for this run, with an absolute path ending in `/`. It is owned by the login user, readable, writable and searchable only by that user, empty when the run starts, and removed when the job ends. Where it sits belongs to the `storage` area |
| `PATH` | The bundled Bash directory, then `/usr/bin`, `/bin`, `/usr/sbin`, `/sbin`, joined with `:` and in that order |
| `LANG` | `en_US.UTF-8` |
| `OC_RUN_ID`, `OC_RESULT`, `OC_ARTIFACT_DIR`, `OC_STATE_DIR` | The run's own bindings, whose values the `results` area defines |
| `OC_INPUT_DIR`, `OC_FLOW_DIR`, `OC_READY`, `OC_PARENT_RUN_ID` | Only on the runs of version 2 commands that the `results` area names, with the values it defines ([run-directories.md](../results/run-directories.md#bindings)) |
| One `OC_` name per declared parameter | The bound value's string form, as the `format` area's [environment bindings](../format/parameters.md#environment-bindings) define |

`LANG` is the only locale variable the baseline sets. No `LC_` name is set, so every locale category follows `LANG` unless a profile sets one.

Everything else is absent. There is no `SHELL`, no `TERM`, no `SSH_AUTH_SOCK`, no `LC_ALL`, no proxy variable, no agent or API credential, and no variable the launcher, the terminal, the MCP host or the runtime itself happened to hold. An agent CLI receives a credential only when a profile passes a named variable, or when a secret grant injects one.

## What may add to it

Three things, in this order, and nothing else: the granted profiles, then the command's `env`, then the parameter bindings and secret grants the table above and the `format` area already fix. [profiles.md](profiles.md#composition) states the order and the conflict rules; [protected-names.json](protected-names.json) states which names none of them may touch.

Widening is never a repair. When a command needs a directory, a variable or a credential that is missing, the run fails and `doctor` suggests a fix. The runtime never adds a variable, extends `PATH`, installs a tool or falls back to its own environment to make a run succeed.

## The login-session snapshot

A profile's `pass` copies a variable from the login session. That session is a snapshot, not a live lookup:

- The runtime takes the snapshot once, at startup, from its own process environment, and every run it serves reads that same snapshot until it restarts.
- A client's environment is never read. A run requested from a terminal, a shim or an MCP host takes nothing from that process, so the same command produces the same environment from every surface.
- The snapshot's content depends on how the runtime was started. Started by launchd, it holds the launchd user session's variables. Started in the foreground with `overcoil serve`, it holds that terminal's, which is a larger set. The `environment.session_snapshot` check in [checks.md](checks.md#doctor-checks) reports which one it is, so a profile that works in one is not mistaken for one that works in both.
- Variables that exist only inside a shell startup file are not in the session at all, whichever way the runtime started. A profile sets those as literals in `set`.
- A name in `pass` that the snapshot doesn't hold contributes no variable. The run proceeds without it, and `check` says nothing, because whether the snapshot holds a name is not in the file's bytes.

## Working directory

`cwd` comes from the command file. It resolves to one absolute path before inputs bind, and the same resolved path is used for the process, for relative path parameters and for preview.

- An absolute `cwd` resolves to itself.
- A workspace `cwd` resolves against the folder the named workspace points at on this machine. After resolving every symbolic link in the result, the path must still be the workspace folder or sit inside it; a path that escapes is refused, and the command is reported as invalid.
- The resolved path must exist and be a directory.
- When it doesn't resolve, the runtime starts no process. Preview reports it as an unresolved `cwd` fact instead of guessing, and a run request is recorded and ends without a process. Nothing is created, substituted or inherited to make it resolve.

Resolving a working directory is not confinement. The process may read and write anywhere the login user can, plus whatever Overcoil's Full Disk Access reaches.

## Executables

For an `argv` block, the first element is the executable.

- An absolute path is used as written.
- A bare name is searched along the final `PATH`, left to right, taking the first entry where the name is a regular file the login user may execute. Because the bundled Bash directory is first, a bare `bash` is always the bundled Bash.
- Preview shows the absolute path the search found. Dispatch searches again, so a preview is a description of what was true when it ran, not a promise about the file that will be executed.
- A bare name that no entry provides, or an absolute path that isn't an executable file, refuses the run with the `protocol` area's `executable_not_found`, naming the executable.

For a `bash` block the executable is always the bundled Bash, at a path Overcoil ships, so the search never applies and `executable_not_found` never arises from the runner itself.

## Protected locations

macOS lets the runtime helper, and everything it spawns, into some locations only with Full Disk Access, which the person grants to `Overcoil.app` ([decision 0008](../decisions/0008-probe-full-disk-access-before-dispatch.md)). Without the grant, reading inside one can raise a consent dialog that nobody is there to answer, and a scheduled run then waits instead of failing. [protected-locations.json](protected-locations.json) lists them.

**Folders the person adds.** The safety setting `protected_locations.extra` adds folders to the list ([settings.json](../storage/settings.json)). Each is an absolute path, or one starting `~/` for the login user's home folder, and is named by its entry as written: that is the location a refusal's details and a preview's reasons name. Its value is the one in force on the signed chain, read once for each evaluation of a run, a preview or a decision, and never from the file ([settings-file.md](../storage/settings-file.md#safety-values-the-file-asks-the-chain-decides)). An added folder is a location's folder after `.` and `..` are applied to its entry, both as written and with its own links resolved as a path is placed among the registry's locations, so a path that reaches it through a link is in it. Every rule below holds for it as for a registry location, except what the runtime reads beside a run, which follows the registry alone, since no consent dialog guards an added folder. A chain that can't be verified leaves the locations in force unknown, never the registry's alone: no path is shown to be outside one, and the integrity gate refuses every run.

**Placing a path.** A path is in a location when it is the location's folder or sits below it: the login user's home folder followed by the location's `path` for `home`, or `/` followed by it for `root`. Components are compared after lowercase mapping, because the startup disk ignores case, so `~/documents` is in `documents` and `~/Documents2` is in nothing. Before it is compared, a path's symbolic links are resolved one component at a time from the root, as the kernel looks a path up, and resolution stops at the first component that is itself a location's folder: nothing inside a location is ever read to place a path. `..` takes away the component before it. From a component that doesn't exist, a link that can't be read, or the 33rd link, the rest of the path is taken as written.

**What an invocation names.** The resolved working directory; the executable, as an absolute path or as each `PATH` entry the search reaches; and every path input, resolved against the working directory as the `format` area's [path parameters](../format/parameters.md) are, whether or not its declaration asks anything of the file system.

**Without the grant.** Whenever the runtime's check for a run does not find the grant, including when the check can't be made, preparation reads nothing inside a protected location:

- A workspace `cwd` has its links resolved only up to a protected location, and the escape check reads the path it placed.
- A path input in a protected location is not checked against `must_exist` or `kind`.
- A search for a bare executable that reaches a `PATH` entry in a protected location stops there, before it looks inside, since which file the name resolves to can't be known without looking; an absolute executable in one is not looked at.

The run is then refused with the `protocol` area's `full_disk_access_missing`, naming the location and what names it, at the Full Disk Access boundary check of [gates.md](../policy/gates.md#full-disk-access); a stopped executable search is refused with it where the executable check stands. A preview reports each of these facts as unresolved with the same reason. With the grant, every path is resolved and checked as the sections above state.

**Everything else the runtime reads.** The same rule holds for the registry's locations wherever the runtime itself reads beside a run, with the check it made last or makes then:

- A registered root in a protected location is unavailable with reason `full_disk_access` while the check doesn't find the grant: it is not scanned, a managed write into it is refused as `command_unavailable` with that reason, its command files are not read for `command.source` or at a dispatch, its saved-examples folders are not looked in (`example.put`, `example.remove`, `example.list` and a verification request refuse the command as `command_unavailable` with reason `full_disk_access`, and a command's examples revision is not computed), and its leftover temporary write files and example staging folders are not removed. A check that finds the grant changed scans the roots again, so the root follows the grant.
- A deliverable in a protected location is not resolved, as the `results` area's [deliverable paths](../results/result-file.md#deliverable-paths) state.
- `doctor` does not look at a profile's `PATH` directory in a protected location, and an agent CLI probe whose search reaches one runs nothing ([checks.md](checks.md#what-each-check-reports)).

**Volumes.** A path below `/Volumes/<name>` is on the volume whose mount point is `/Volumes/<name>`, compared as a location is. With the grant, before a run is dispatched, the runtime checks the volume of each path the invocation names, in the order above: the mount point is mounted when it is a folder on another device than `/Volumes`, or leads to the startup disk, and readable when its listing can be read. The first that isn't mounted, or can't be read, refuses the run with the `protocol` area's `volume_unavailable` at the volume boundary check of [gates.md](../policy/gates.md#full-disk-access), with reason `volume_not_mounted` or `volume_unreadable`; nothing is spawned. An executable on a volume that isn't mounted is `executable_not_found` first. A path on a mounted volume that doesn't exist, or that can't be read, is what the sections above already make of it: a working directory that isn't a directory ends the run without a process, and a path input fails `must_exist` or `kind`. A registered root on a volume that isn't mounted, or whose top folder can't be read, is unavailable with reason `offline`, never `missing`, so ejecting a drive deletes nothing from the catalogue.

**What placing does not see.** A path inside an argument's text, a variable's value or a script's own code is not an invocation's path, and what the process reads once it runs is its own. A command that reaches a protected location that way without the grant meets the operating system's refusal or dialog, and the run's timeout is what ends a wait on a dialog. Placing a path is not confinement: with the grant, a run reaches every location the login user can.

## Standard input

The process starts with `/dev/null` as its standard input: descriptor 0 is open for reading on the null device, so a read ends at once with end of file and no input reaches the command. It is never a closed descriptor, because a closed descriptor 0 is taken by the next file or pipe the process opens, and a command substitution in Bash that reads standard input then reads its own pipe and never ends. A command that waits for typed input, a terminal or an interactive prompt is unsupported. A `bash` block that reads its own here-document or opens a file supplies its own input and is unaffected.

## Session and process group

The process starts as the leader of a new session, which makes it the leader of a new process group whose ID is its process ID, with no controlling terminal. Opening `/dev/tty` fails, and no terminal's interrupt, hangup or job control reaches the run, however the runtime was started. Every process the command starts belongs to that group unless it moves itself to another group or session. The group is what the runtime supervises: a process that leaves it escapes supervision, and nothing Overcoil reports claims otherwise (`ARCHITECTURE.md` §5.6).

## Stopping a run

The runtime stops a run's process group in six cases:

- **Cancellation.** A `run.cancel` of a run past the dispatch boundary, or of the flow it is a step of, once the `storage` area's cancel transaction has recorded it ([transactions.md](../storage/transactions.md#cancel)). A cancellation recorded before the process exists starts no process.
- **Timeout.** The command's `timeout_seconds`, as the dispatch transaction prepared it, measured on a monotonic clock from the moment the process started; for a service that hasn't reported it is ready, also its `ready_timeout_seconds`, measured the same way ([flows.md](../results/flows.md#readiness)); and for a step run, its flow's deadline ([decision 0017](../decisions/0017-claim-flow-steps-before-dispatch-and-time-flows-on-continuous-time.md)).
- **A scope's end.** A service whose scope's inner steps have all settled ([flows.md](../results/flows.md#the-stop-at-the-scopes-end)).
- **What an ended process leaves.** The process exited, and its group still holds a process.
- **What an earlier runtime left.** A runtime that starts finds the group of a run an earlier runtime left running, recognized by its leader's process ID and start time ([transactions.md](../storage/transactions.md#recover)). Nobody reads its output streams, which ended with the earlier runtime, and its run is already `interrupted_unknown` and stays so.
- **The runtime stopping.** A runtime that stops, on `SIGTERM`, on `SIGINT` or when the helper's application is asked to quit, as loginwindow asks it at logout ([transport.md](../protocol/transport.md#singleton-startup), Shutdown), stops the group of every run past its dispatch boundary, all at once, before it closes its endpoints. A run it reaches before its process exists starts no process.

Stopping sends `SIGTERM` to the group, then `SIGKILL` to the group if a process remains at the end of the grace period. For cancellation, timeout and what an ended process leaves use the [scoped](../storage/settings-file.md#scopes) `runs.stop_grace_seconds` captured at dispatch. A service uses its own `stop_grace_seconds`, including its format default ([runners.md](../format/runners.md#what-the-members-mean)). Two fixed bounds take precedence over either: what an earlier runtime left, which a starting runtime stops after 2 seconds before it serves any request, and the runtime stopping, which forces every group 2 seconds after it asked it to end, a cancellation's or a timeout's already under way included, so the whole stop fits the time macOS gives the helper at logout ([decision 0045](../decisions/0045-stop-the-runtime-at-logout-through-a-quit-event.md)). The runtime drains both output streams throughout, and waits until the group holds no process, for at most 2 seconds after `SIGKILL`. A stream still open after that, held by a process that left the group, is read for at most 2 more seconds and then closed. Only then is the run finished.

The run's state follows what began first:

| What happened | State |
|---|---|
| A cancellation began stopping the group before the process exited, or arrived before the process existed | `cancelled` |
| A timeout began stopping the group before the process exited | `timed_out` |
| A scope's end began stopping a service that had reported it is ready, before its process exited | `succeeded`: it served until its scope no longer needed it |
| A scope's end began stopping a service that hadn't reported it is ready, before its process exited | `cancelled`: its scope gave up on it |
| The runtime stopping began stopping the group before the process exited, or arrived before the process existed | Nothing more is recorded: the run stays `starting` or `running`, and the next start settles it `interrupted_unknown` ([transactions.md](../storage/transactions.md#recover)) |
| The process ended on `SIGTERM` or `SIGKILL` before any stop of the run's began, and the runtime began stopping before it recorded the run's end | Nothing more is recorded, as when the runtime stopping began first: at a restart or a shutdown macOS signals every process as it asks the runtime to stop, so a process can end on its own `SIGTERM` an instant before the runtime's stop reaches it |
| Otherwise, the process exited before any stop began | `succeeded` or `failed`, from its exit alone; a cancellation recorded meanwhile stays on the run |

The process outcome records what the engine observed either way: the signal that ended the process, or the exit code of a process that handled `SIGTERM` and exited. Stopping a run ends processes; it cannot undo what they already did.
