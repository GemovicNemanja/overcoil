# The bundled Bash

A `bash` block runs under the GNU Bash 5 executable Overcoil ships, never `/bin/bash`. The release pins the exact version, ships its license and corresponding source, and records the version on every run. Minor and patch updates ship with a release without re-approval; moving to another Bash major version changes what an approval covers and is a format change.

## Where the runtime finds it

The bundled Bash directory is `Contents/Resources/bash` inside the app bundle: the executable `bash` with its license and corresponding source beside it ([decision 0006](../decisions/0006-bundle-a-pinned-bash-built-from-source.md)). A runtime takes it from where its own executable sits, with symbolic links resolved:

| The runtime's executable | Its bundled Bash directory |
|---|---|
| The helper launchd starts, with no arguments, at `<app>.app/Contents/Library/LoginItems/OvercoilRuntime.app/Contents/MacOS/OvercoilRuntime` | `<app>.app/Contents/Resources/bash` |
| The command-line tool at `<app>.app/Contents/Helpers/overcoil`, running `overcoil serve` | `<app>.app/Contents/Resources/bash` |
| Any other path, such as a build outside the bundle | None |

- A directory named when the runtime starts (`--bash-dir`, which development and tests use) takes the place of the bundle's.
- Nothing else is searched. With no directory, or one that holds no executable `bash`, no `bash` block runs and `doctor`'s `runtime.bash` is an error ([operations.md](../protocol/operations.md)); a system Bash never stands in.

## The invocation

The prepared script is written to a file only the login user can read, and Bash is started as:

```text
<bundled bash> --noprofile --norc <script file>
```

- No other argument and no shell option. `set -euo pipefail`, or its absence, is the author's choice and part of the reviewed script.
- No positional argument follows the script file, so `$#` is 0.
- The script file's path is a private temporary path, so `$0` and `BASH_SOURCE` name it and nothing can be derived from either. The file is removed when the job ends.
- The environment is the composed one ([profiles.md](profiles.md#composition)), and parameters arrive only as `OC_` variables. Nothing is substituted into the script's bytes: the file Bash executes is the source the executable digest covers.

## Startup files

Bash reads several files before a script's first line, each of which could run code that was never reviewed. The flags and the protected names between them leave exactly none of that in play.

| Source | Read when | Why it is suppressed |
|---|---|---|
| `/etc/profile`, `~/.bash_profile`, `~/.bash_login`, `~/.profile` | A login shell starts | `--noprofile`. On macOS `/etc/profile` runs `path_helper`, which rewrites `PATH` from `/etc/paths` and `/etc/paths.d`; the run's `PATH` is the one a person reviewed, so nothing may rewrite it |
| `~/.bashrc`, `/etc/bashrc` | An interactive shell starts | `--norc`. The run is not interactive, and the flag keeps that true regardless of how Bash was built or invoked |
| The file `BASH_ENV` names | Every non-interactive shell starts | The name is protected, so it is absent. This is the one startup file a non-interactive Bash would still read |
| The file `ENV` names | A shell invoked as `sh` starts | The name is protected |
| `BASH_FUNC_*` variables | Any shell starts | The names are protected. Bash turns them into shell functions before the script runs, and a function can take over a command the script calls by name |
| `SHELLOPTS`, `BASHOPTS` | Any shell starts | The names are protected. Either one sets shell options before the script's first line |

`CDPATH` and `GLOBIGNORE` are protected for the same reason without being startup files. `CDPATH` changes what `cd` means from the script's first line. An inherited `GLOBIGNORE` takes effect once the script assigns the variable, so a script that appends to it would inherit entries nobody reviewed. [protected-names.json](protected-names.json) carries the whole list with what each one controls.

The registry is closed. A startup control that is not in it is not suppressed, so adding a newly relevant name is a change to the registry, reviewed like any other contract change.

## Helper scripts

The bundled Bash's directory is first on `PATH`, so inside a run:

- `bash helper.sh` and a helper whose first line is `#!/usr/bin/env bash` both get Bash 5.
- A helper whose first line is `#!/bin/bash` gets macOS's Bash 3.2, because that line names an absolute path and `PATH` has nothing to do with it. Authoring guidance is to run a helper as `"$BASH" helper.sh`, which is the running shell's own path and needs no assumption about either.

A helper script is not reviewed content. It is a file on disk that the reviewed script chooses to run, exactly like any other program.

## What this is not

Suppressing startup files makes a run reproducible and keeps unreviewed code out of the shell. It is not isolation. The script can do anything the login user can, plus whatever Overcoil's Full Disk Access reaches, and any lint finding about it is advisory.
