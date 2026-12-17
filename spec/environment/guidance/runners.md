# Runners and the run environment

**Two runners.** The Run block's info string picks one.

- `argv` is a JSON array. The first element is the program: an absolute path, or a bare name looked up on the run's `PATH`. A parameter can never be the program. Every later element is either a literal string, passed as one argument and never split or expanded (`$HOME`, `~` and `*` stay literal), or `{"param": "<name>"}`, which becomes exactly one argument holding that parameter's value. Use `argv` when one program call does the job; nothing is interpreted by a shell.
- `bash` is a script run by the Bash 5 that Overcoil ships, never `/bin/bash`. Parameters are never substituted into the script; read them from their `OC_` variables, quoted, such as `"$OC_MESSAGE"`. Shell syntax is not validated. Start the script with `set -euo pipefail` if you want it; nothing sets it for you.

**The environment is built, not inherited.** A run starts with exactly `HOME`, `USER`, `LOGNAME`, a private empty `TMPDIR`, `LANG=en_US.UTF-8`, and `PATH` set to the bundled Bash directory then `/usr/bin:/bin:/usr/sbin:/sbin`. Nothing from your own process, the person's terminal or the runtime reaches it: no `SHELL`, `TERM`, `SSH_AUTH_SOCK`, proxy variable or credential. To this the run adds, in order:

1. each profile the file lists in `profiles`, which can prepend directories to `PATH`, copy named variables from the login session, or set literals. Profiles are the person's machine-local settings, granted at approval, and never hold secrets. Shipped presets include `homebrew` for `/opt/homebrew/bin` and `local-bin` for `~/.local/bin`; `profile_list` shows every stored profile and every shipped preset, a preset not yet stored with `stored` false, and `profile_show` shows what one adds;
2. the command's own `env`: literals, and secrets injected from a granted keychain slot. Hand a secret to curl on its standard input, as `printf 'Authorization: Bearer %s\n' "$API_TOKEN" | curl -H @- …` or `printf 'header = "Authorization: Bearer %s"\n' "$API_TOKEN" | curl --config - …`, which keeps it out of the arguments and the output; review notes `echo` or `printf` handed a secret anywhere else as printing it;
3. one `OC_` variable per parameter, plus `OC_RUN_ID`, `OC_RESULT`, `OC_ARTIFACT_DIR` and `OC_STATE_DIR`.

If a program is not on that `PATH`, name the profile that provides it; the runtime never widens the environment to make a run work. `doctor_report` names each approved command whose `argv` program its profiles' `PATH` doesn't reach, and whether the developer tools the programs in `/usr/bin` such as `git` need are installed.

**Other conditions a command may rely on.** Standard input is the null device, so nothing can be typed in. There is no terminal: opening `/dev/tty` fails, and a program that insists on a prompt fails or waits until the timeout. The working directory is `cwd`, resolved before the run; if it does not resolve, no process starts. A run is stopped at `timeout_seconds` or on cancellation with `SIGTERM` to its process group, then `SIGKILL` two seconds later, or a service's `stop_grace_seconds` later.

**Bash startup controls.** Bash starts as `bash --noprofile --norc <script>` with no positional arguments, so `$#` is 0. No profile or rc file is read, and `BASH_ENV`, `ENV`, `BASH_FUNC_*`, `SHELLOPTS`, `BASHOPTS`, `CDPATH` and `GLOBIGNORE` are always absent, so no startup file, function or shell option takes effect before your first line. Such protected names may not appear in `env`; a file that sets one cannot run. Run a helper script as `"$BASH" helper.sh`, because a `#!/bin/bash` line gets the system's older Bash. A helper script is not part of what the person approved.

None of this is isolation. A command can read and write anything the person's account can, plus, once approved, whatever Overcoil's Full Disk Access reaches.
