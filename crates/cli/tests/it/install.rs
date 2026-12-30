//! The install, update and uninstall scripts (`scripts/install.sh`, `scripts/update.sh`,
//! `scripts/uninstall.sh`) against a disposable release directory and home folder, and
//! `scripts/forget-builds.sh` against bundles made there. Every macOS tool they call (`uname`,
//! `codesign`, `xattr`, `spctl`, `ditto`, `pgrep`, `launchctl`, `sqlite3`, `lsregister`,
//! `killall`, `defaults`, `security`, `tccutil`), and
//! `sleep`, is a fake earlier on `PATH` that records its call, and the app's executable is a fake
//! that records the step it was asked for and from which bundle, so nothing here signs, registers,
//! unregisters, starts, stops, kills, opens or reads anything of the person's, and the tests run on
//! Linux as on macOS. Installing, updating and uninstalling a real signed build are the release walk's
//! `install`, `update`, `update-failure`, `uninstall` and `uninstall-remove-data` scenarios.

use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};
use std::sync::atomic::{AtomicU64, Ordering};

#[cfg(test)]
mod world {
    use super::*;

    pub const TEAM: &str = "ABCDE12345";
    /// The version the release's bundle carries, and the one an earlier installation carried.
    pub const VERSION: &str = "1.2.3";
    pub const PREVIOUS_VERSION: &str = "1.2.2";

    pub fn repo_root() -> PathBuf {
        Path::new(env!("CARGO_MANIFEST_DIR"))
            .parent()
            .unwrap()
            .parent()
            .unwrap()
            .to_path_buf()
    }

    fn executable(path: &Path, text: &str) {
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        overcoil_fixtures::executable::write(path, text, 0o755).unwrap();
    }

    /// An in-process copy can leave another test's fork holding a writable descriptor.
    pub fn copy_executable(source: &Path, destination: &Path) {
        executable(destination, &fs::read_to_string(source).unwrap());
    }

    /// The fakes. Each appends its name and arguments to `$FAKE_LOG`, and behaves as the
    /// variables the test sets say.
    const FAKES: &[(&str, &str)] = &[
        ("uname", "echo \"${FAKE_UNAME:-Darwin}\"\n"),
        // Reading a signature gives the team, `ZZZZZ99999` for a path `FAKE_OTHER_TEAM_AT` names
        // and `FAKE_INSTALLED_TEAM`'s for an installed copy when it is set, and, for `-r-`, the
        // designated requirement of decision 0047 for the code's identifier and team, or the
        // default one with `FAKE_DEFAULT_REQUIREMENT`. A check against the installed app's
        // requirement fails with `FAKE_REQUIREMENT_UNMET`.
        (
            "codesign",
            r#"echo "codesign $*" >> "$FAKE_LOG"
target="${!#}"
case "$1" in
  --verify)
    [ -z "${FAKE_BROKEN:-}" ] || exit 1
    case " $* " in *" --test-requirement "*) [ -z "${FAKE_REQUIREMENT_UNMET:-}" ] || exit 3 ;; esac ;;
  -d)
    team="$FAKE_TEAM"
    case "$target" in */home/Applications/*) team="${FAKE_INSTALLED_TEAM:-$team}" ;; esac
    case "$target" in *"${FAKE_OTHER_TEAM_AT:-/nowhere/}"*) team="ZZZZZ99999" ;; esac
    case "$target" in
      */LoginItems/OvercoilRuntime.app) identifier=dev.overcoil.runtime ;;
      */Helpers/overcoil) identifier=dev.overcoil.cli ;;
      */bash/bash) identifier=dev.overcoil.bash ;;
      *) identifier=dev.overcoil.app ;;
    esac
    if [ "$2" = "-r-" ]; then
      if [ -n "${FAKE_DEFAULT_REQUIREMENT:-}" ]; then
        echo 'designated => cdhash H"0000"' >&2
      else
        echo "designated => identifier \"$identifier\" and anchor apple generic and certificate leaf[subject.OU] = $team and (certificate 1[field.1.2.840.113635.100.6.2.6] /* exists */ and certificate leaf[field.1.2.840.113635.100.6.1.13] /* exists */ or certificate 1[field.1.2.840.113635.100.6.2.1] /* exists */)" >&2
      fi
    else
      echo "Identifier=$identifier" >&2
      echo "TeamIdentifier=$team" >&2
    fi ;;
  *) exit 64 ;;
esac
"#,
        ),
        // Gatekeeper accepts a bundle unless `FAKE_GATEKEEPER_REJECTS` is set.
        (
            "spctl",
            r#"echo "spctl $*" >> "$FAKE_LOG"
[ -z "${FAKE_GATEKEEPER_REJECTS:-}" ] || exit 3
"#,
        ),
        (
            "xattr",
            r#"echo "xattr $*" >> "$FAKE_LOG"
if [ -n "${FAKE_QUARANTINE:-}" ]; then echo "${!#}: com.apple.quarantine: 0083;00000000;Safari;"; fi
"#,
        ),
        (
            "ditto",
            r#"echo "ditto $*" >> "$FAKE_LOG"
[ -z "${FAKE_DITTO_FAILS:-}" ] || { mkdir -p "$2/Contents"; exit 1; }
cp -R "$1" "$2"
"#,
        ),
        // A process named `OvercoilRuntime` runs with `FAKE_RUNTIME_RUNNING`, and any other the
        // scripts look for with `FAKE_APP_OPEN`. The notification service runs, as process 501,
        // with `FAKE_SERVICE_LOOKS`: after a `killall` it is still found for that many looks, and
        // then the one launchd started in its place, 777, is.
        (
            "pgrep",
            r#"echo "pgrep $*" >> "$FAKE_LOG"
case "$*" in
  *OvercoilRuntime*) [ -n "${FAKE_RUNTIME_RUNNING:-}" ] ;;
  *usernoted*)
    [ -n "${FAKE_SERVICE_LOOKS:-}" ] || exit 1
    if grep -q '^killall ' "$FAKE_LOG"; then
      echo look >> "$FAKE_LOG.looks"
      if [ "$(grep -c look "$FAKE_LOG.looks")" -gt "$FAKE_SERVICE_LOOKS" ]; then
        echo 777
        exit 0
      fi
    fi
    echo 501 ;;
  *) [ -n "${FAKE_APP_OPEN:-}" ] ;;
esac
"#,
        ),
        // `sleep 1`, the update's wait between looks at the runtime, returns at once, so a wait
        // the scripts count in seconds costs the tests nothing and shows in the log, and so does
        // `sleep 0.1`, its wait between looks at the notification service. Any longer
        // one is a bounded step's timer (`run_bounded` in `bundle-checks.sh`), which writes its
        // process ID to `$FAKE_LOG.timers` and ends once a stand-in that never ends has started
        // and left `$FAKE_LOG.hangs`, and otherwise runs until the step's end stops it: no test's
        // outcome rests on how soon a process is scheduled, and no test waits out a real bound.
        // Like the real one, it never runs longer than its seconds, so a timer nothing stops
        // still ends. A wait of a second writes the defaults file of each domain
        // `FAKE_PREFS_COME_BACK` names again, as cfprefsd may in its own time.
        (
            "sleep",
            r#"echo "sleep $*" >> "$FAKE_LOG"
if [ "$1" = 1 ]; then
  for id in ${FAKE_PREFS_COME_BACK:-}; do
    echo '<dict/>' > "$HOME/Library/Preferences/$id.plist"
  done
  exit 0
fi
[ "$1" != 0.1 ] || exit 0
echo "$$" >> "$FAKE_LOG.timers"
until [ -e "$FAKE_LOG.hangs" ] || [ "$SECONDS" -ge "$1" ]; do /bin/sleep 0.01; done
/bin/rm -f "$FAKE_LOG.hangs"
"#,
        ),
        // Starting the helper is when a new runtime would migrate the store: with
        // `FAKE_BACKUP_FROM`, the first start leaves the backup a migration from that version
        // takes and, unless `FAKE_MIGRATION_FAILS`, a migrated store with its WAL file. Each
        // start is counted in `$FAKE_LOG.starts`. A start spawns the helper's process, which
        // `print` then names by its pid until a `kill` ends it, except that with
        // `FAKE_SPAWNS_FROM_START` the starts before that count spawn nothing. With
        // `FAKE_EXITS_AFTER_LOOKS`, a list of counts, one for each `kill` in turn and the last
        // for any after them, a killed process still runs, answering nothing, for that many
        // looks at the job, as the runtime's does while its shutdown finishes; a start asked
        // for meanwhile spawns nothing, as launchd's does for a job whose process runs, and
        // none follows the process's clean exit.
        (
            "launchctl",
            r#"echo "launchctl $*" >> "$FAKE_LOG"
if [ -e "$FAKE_LOG.exiting" ] && [ "$(cat "$FAKE_LOG.exiting")" -le 0 ]; then
  rm -f "$FAKE_LOG.exiting" "$FAKE_LOG.running"
fi
case "$1" in
  kickstart)
    echo start >> "$FAKE_LOG.starts"
    if [ ! -e "$FAKE_LOG.exiting" ] &&
      [ "$(wc -l < "$FAKE_LOG.starts")" -ge "${FAKE_SPAWNS_FROM_START:-1}" ]; then
      touch "$FAKE_LOG.running"
    fi
    store="$HOME/Library/Application Support/Overcoil/store"
    if [ -n "${FAKE_BACKUP_FROM:-}" ] && [ ! -e "$FAKE_LOG.started" ]; then
      touch "$FAKE_LOG.started"
      mkdir -p "$store/backups"
      cp "$store/overcoil.db" "$store/backups/overcoil-v$FAKE_BACKUP_FROM-$(($(date +%s) * 1000)).db"
      if [ -z "${FAKE_MIGRATION_FAILS:-}" ]; then
        echo migrated > "$store/overcoil.db"
        echo wal > "$store/overcoil.db-wal"
      fi
    fi
    exit "${FAKE_KICKSTART_EXIT:-0}" ;;
  kill)
    echo kill >> "$FAKE_LOG.kills"
    kills="$(wc -l < "$FAKE_LOG.kills")"
    set -- ${FAKE_EXITS_AFTER_LOOKS:-0}
    looks="${!kills:-${!#}}"
    if [ -e "$FAKE_LOG.running" ] && [ "$looks" -gt 0 ]; then
      echo "$looks" > "$FAKE_LOG.exiting"
    else
      rm -f "$FAKE_LOG.running"
    fi
    exit "${FAKE_KILL_EXIT:-0}" ;;
  print)
    echo "$2 = {"
    if [ -e "$FAKE_LOG.running" ]; then
      printf '\tstate = running\n\tpid = 4242\n'
      if [ -e "$FAKE_LOG.exiting" ]; then
        echo $(($(cat "$FAKE_LOG.exiting") - 1)) > "$FAKE_LOG.exiting"
      fi
    else
      printf '\tstate = not running\n'
    fi
    echo "}" ;;
  *) exit 64 ;;
esac
"#,
        ),
        (
            "sqlite3",
            r#"echo "sqlite3 $*" >> "$FAKE_LOG"
echo "${FAKE_LIVE_VERSION:-}"
"#,
        ),
        // Launch Services' tool, which the scripts find after everything on `PATH`. With
        // `FAKE_LSREGISTER_HANGS`, it writes its process ID to `$FAKE_LOG.lsregister`, leaves
        // `$FAKE_LOG.hangs`, which ends the bound's timer, and never ends on its own.
        (
            "lsregister",
            r#"echo "lsregister $*" >> "$FAKE_LOG"
if [ -n "${FAKE_LSREGISTER_HANGS:-}" ]; then
  echo "$$" > "$FAKE_LOG.lsregister"
  : > "$FAKE_LOG.hangs"
  exec /bin/sleep 600
fi
exit "${FAKE_LSREGISTER_EXIT:-0}"
"#,
        ),
        // The tool the update restarts the notification service with. No test removes it: on
        // macOS the next one on `PATH` is the real one. With `FAKE_KILLALL_HANGS`, it writes its
        // process ID to `$FAKE_LOG.killall`, leaves `$FAKE_LOG.hangs`, which ends the bound's
        // timer, and never ends on its own.
        (
            "killall",
            r#"echo "killall $*" >> "$FAKE_LOG"
if [ -n "${FAKE_KILLALL_HANGS:-}" ]; then
  echo "$$" > "$FAKE_LOG.killall"
  : > "$FAKE_LOG.hangs"
  exec /bin/sleep 600
fi
exit "${FAKE_KILLALL_EXIT:-0}"
"#,
        ),
        // `defaults read <domain>` succeeds for a domain `FAKE_DEFAULTS_DOMAINS` names, and
        // `defaults delete <domain>` ends as `FAKE_DEFAULTS_DELETE_EXIT` says. A deletion that
        // succeeds writes the domain's file back emptied, as cfprefsd does, with
        // `FAKE_DEFAULTS_WRITES_BACK`.
        (
            "defaults",
            r#"echo "defaults $*" >> "$FAKE_LOG"
case "$1" in
  read)
    case " ${FAKE_DEFAULTS_DOMAINS:-} " in *" $2 "*) echo "{ }"; exit 0 ;; esac
    echo "Domain $2 does not exist" >&2
    exit 1 ;;
  delete)
    status="${FAKE_DEFAULTS_DELETE_EXIT:-0}"
    if [ "$status" = 0 ] && [ -n "${FAKE_DEFAULTS_WRITES_BACK:-}" ]; then
      mkdir -p "$HOME/Library/Preferences"
      echo '<dict/>' > "$HOME/Library/Preferences/$2.plist"
    fi
    exit "$status" ;;
  *) exit 64 ;;
esac
"#,
        ),
        // `security delete-generic-password -s <service>` deletes one of the items the file
        // `$FAKE_LOG.keychain.<service>` counts, printing what names it, ends with 44 when it
        // counts none, and with 51 for a service `FAKE_SECURITY_FAILS_FOR` names.
        (
            "security",
            r#"echo "security $*" >> "$FAKE_LOG"
[ "$1" = delete-generic-password ] && [ "$2" = -s ] && [ $# -eq 3 ] || exit 64
case " ${FAKE_SECURITY_FAILS_FOR:-} " in *" $3 "*) exit 51 ;; esac
store="$FAKE_LOG.keychain.$3"
count="$(cat "$store" 2>/dev/null || echo 0)"
if [ "$count" -le 0 ]; then
  echo "security: SecKeychainSearchCopyNext: The specified item could not be found in the keychain." >&2
  exit 44
fi
echo $((count - 1)) > "$store"
echo "keychain: \"login.keychain-db\""
echo "    \"acct\"<blob>=\"fake-slot-$count\""
"#,
        ),
        // `tccutil reset All <identifier>` fails for an identifier `FAKE_TCCUTIL_FAILS_FOR` names.
        (
            "tccutil",
            r#"echo "tccutil $*" >> "$FAKE_LOG"
[ "$1" = reset ] && [ "$2" = All ] && [ $# -eq 3 ] || exit 64
case " ${FAKE_TCCUTIL_FAILS_FOR:-} " in *" $3 "*) exit 1 ;; esac
"#,
        ),
        // `open -g <app>`, which the update the app starts opens the app with again.
        (
            "open",
            r#"echo "open $*" >> "$FAKE_LOG"
"#,
        ),
        // `plutil -extract <key> raw -o - <file>`: the key's string from an XML property list.
        (
            "plutil",
            r#"echo "plutil $*" >> "$FAKE_LOG"
[ "$1" = -extract ] && [ "$3" = raw ] && [ "$4" = -o ] && [ "$5" = - ] || exit 64
[ -f "$6" ] || { echo "$6: file does not exist" >&2; exit 1; }
value="$(perl -0777 -ne 'print $1 if /<key>\Q'"$2"'\E<\/key>\s*<string>([^<]*)<\/string>/' "$6")"
[ -n "$value" ] || { echo "$6: no value at $2" >&2; exit 1; }
echo "$value"
"#,
        ),
    ];

    /// The command-line tool and the runtime helper, like the app's executable and the bundled
    /// Bash, record each start in `$FAKE_LOG`. Each reports the release's version, or
    /// the one `FAKE_CLI_VERSION` or `FAKE_RUNTIME_VERSION` gives it, on `--version`.
    const CLI_EXECUTABLE: &str = r#"echo "cli $*" >> "$FAKE_LOG"
[ "$1" = --version ] || exit 64
echo "overcoil ${FAKE_CLI_VERSION:-$FAKE_VERSION}"
echo "protocol versions: 1"
"#;
    const HELPER_EXECUTABLE: &str = r#"echo "helper $*" >> "$FAKE_LOG"
[ "$1" = --version ] || exit 64
echo "overcoil-runtime ${FAKE_RUNTIME_VERSION:-$FAKE_VERSION}"
"#;

    /// A bundle's property list naming `version`, in the two spellings the real ones use.
    pub fn plist(version: &str, on_one_line: bool) -> String {
        let pair = if on_one_line {
            format!("  <key>CFBundleShortVersionString</key><string>{version}</string>\n")
        } else {
            format!("\t<key>CFBundleShortVersionString</key>\n\t<string>{version}</string>\n")
        };
        format!(
            "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n<plist version=\"1.0\">\n<dict>\n\
             <key>CFBundleIdentifier</key><string>dev.overcoil.app</string>\n{pair}\
             <key>CFBundleVersion</key><string>7</string>\n</dict>\n</plist>\n"
        )
    }

    /// The app's executable: records the step, the bundle it ran from and whether the support
    /// directory was there while it ran, and ends as the variables for that step say. The claim
    /// ends as `FAKE_CLAIM_EXIT` says. The update's steps fail from a bundle whose path contains
    /// `FAKE_STOP_FAILS_IN`, and the waits
    /// for a runtime as `FAKE_AWAIT_EXIT` and, with `--any-version`, `FAKE_ANY_EXIT` say, and
    /// never answer while launchd runs no process for the helper, or only a stopped one. With
    /// `FAKE_ANSWERS_FROM_START`, the wait for the new version is answered only once launchd was
    /// asked to start the helper that many times.
    const APP_EXECUTABLE: &str = r#"echo "Overcoil $*" >> "$FAKE_LOG"
bundle="$(basename "$(dirname "$(dirname "$(dirname "$0")")")")"
echo "$bundle $(cat "$(dirname "$0")/../marker") $*" >> "$FAKE_LOG"
if [ -d "$HOME/Library/Application Support/Overcoil" ]; then
  echo "support present during $1" >> "$FAKE_LOG"
fi
case "$1" in
  --drain-for-update) exit "${FAKE_DRAIN_EXIT:-0}" ;;
  --claim-background) exit "${FAKE_CLAIM_EXIT:-0}" ;;
  --await-runtime-stop)
    case "$0" in *"${FAKE_STOP_FAILS_IN:-/nowhere/}"*) exit 1 ;; esac
    exit 0 ;;
  --await-runtime)
    [ -e "$FAKE_LOG.running" ] && [ ! -e "$FAKE_LOG.exiting" ] || exit 1
    if [ "${2:-}" = --any-version ]; then exit "${FAKE_ANY_EXIT:-0}"; fi
    if [ -n "${FAKE_ANSWERS_FROM_START:-}" ]; then
      starts="$(wc -l < "$FAKE_LOG.starts" 2>/dev/null || echo 0)"
      [ "$starts" -ge "$FAKE_ANSWERS_FROM_START" ]; exit
    fi
    exit "${FAKE_AWAIT_EXIT:-0}" ;;
esac
exit "${FAKE_STEP_EXIT:-0}"
"#;

    static NEXT: AtomicU64 = AtomicU64::new(0);

    /// The line naming the shared Applications folder in the scripts that look at it.
    const SHARED_LINE: &str = "SHARED_APPLICATIONS=/Applications\n";

    /// A release directory beside the fakes and an empty home folder, removed when dropped.
    pub struct World {
        pub dir: PathBuf,
        pub release: PathBuf,
        pub home: PathBuf,
        pub fakes: PathBuf,
        pub log: PathBuf,
        pub env: Vec<(String, String)>,
    }

    impl World {
        pub fn new() -> Self {
            let dir = std::env::temp_dir().join(format!(
                "overcoil-install-{}-{}",
                std::process::id(),
                NEXT.fetch_add(1, Ordering::SeqCst)
            ));
            let _ = fs::remove_dir_all(&dir);
            let release = dir.join("release");
            let home = dir.join("home");
            let fakes = dir.join("fakes");
            fs::create_dir_all(&home).unwrap();
            for (name, body) in FAKES {
                executable(&fakes.join(name), &format!("#!/usr/bin/env bash\n{body}"));
            }
            // The scripts' shared Applications folder is one in the world, which no test makes
            // unless it needs one, so the default installation lands in the home folder's.
            let shared = dir.join("shared");
            for script in [
                "install.sh",
                "update.sh",
                "uninstall.sh",
                "bundle-checks.sh",
            ] {
                let mut text =
                    fs::read_to_string(repo_root().join("scripts").join(script)).unwrap();
                // install.sh and update.sh take the folder from bundle-checks.sh, which they
                // source; uninstall.sh ships alone in the bundle and names it itself.
                let names = ["uninstall.sh", "bundle-checks.sh"].contains(&script);
                assert_eq!(
                    text.matches(SHARED_LINE).count(),
                    usize::from(names),
                    "{script}"
                );
                text = text.replace(
                    SHARED_LINE,
                    &format!("SHARED_APPLICATIONS={}\n", shared.display()),
                );
                executable(&release.join(script), &text);
            }
            fs::write(
                release.join("signing-team"),
                format!("# the frozen team\n{TEAM}\n"),
            )
            .unwrap();
            let app = release.join("Overcoil.app/Contents");
            executable(
                &app.join("MacOS/Overcoil"),
                &format!("#!/usr/bin/env bash\n{APP_EXECUTABLE}"),
            );
            fs::write(app.join("marker"), "new").unwrap();
            fs::write(app.join("Info.plist"), plist(VERSION, false)).unwrap();
            executable(
                &app.join("Helpers/overcoil"),
                &format!("#!/usr/bin/env bash\n{CLI_EXECUTABLE}"),
            );
            executable(
                &app.join("Resources/bash/bash"),
                "#!/bin/sh\necho \"bash $*\" >> \"$FAKE_LOG\"\n",
            );
            let helper = app.join("Library/LoginItems/OvercoilRuntime.app/Contents");
            executable(
                &helper.join("MacOS/OvercoilRuntime"),
                &format!("#!/usr/bin/env bash\n{HELPER_EXECUTABLE}"),
            );
            fs::write(helper.join("Info.plist"), plist(VERSION, true)).unwrap();
            let log = dir.join("log");
            fs::write(&log, "").unwrap();
            Self {
                dir,
                release,
                home,
                fakes,
                log,
                env: vec![
                    ("FAKE_TEAM".to_owned(), TEAM.to_owned()),
                    ("FAKE_VERSION".to_owned(), VERSION.to_owned()),
                ],
            }
        }

        pub fn set(&mut self, name: &str, value: &str) {
            self.env.push((name.to_owned(), value.to_owned()));
        }

        /// Runs a script with the fakes first on `PATH` and the world's home folder.
        pub fn run(&self, script: &Path, args: &[&str]) -> Output {
            let mut command = Command::new(script);
            command
                .args(args)
                .env_clear()
                .env("HOME", &self.home)
                .env("PATH", format!("{}:/usr/bin:/bin", self.fakes.display()))
                .env("FAKE_LOG", &self.log)
                // No script reaches a remote: git refuses every transport but the file system.
                .env("GIT_ALLOW_PROTOCOL", "file")
                .env("GIT_SSH_COMMAND", "false");
            for (name, value) in &self.env {
                command.env(name, value);
            }
            let output = command.output().unwrap();
            // Every line a script writes is plain text for a terminal, with its characters as
            // they are, never escaped for HTML.
            for text in [stdout(&output), stderr(&output)] {
                assert_eq!(html_entity(&text), None, "{text}");
            }
            // A bounded step awaits its timer's end, so no timer outlives the script.
            let left = self.timers_running();
            assert!(left.is_empty(), "timers still running: {left:?}");
            output
        }

        /// The process IDs of the bounded steps' timers that are still running.
        pub fn timers_running(&self) -> Vec<String> {
            let Ok(text) = fs::read_to_string(format!("{}.timers", self.log.display())) else {
                return Vec::new();
            };
            text.lines()
                .filter(|pid| {
                    Command::new("/bin/sh")
                        .args(["-c", "kill -0 \"$1\" 2>/dev/null", "sh", pid])
                        .status()
                        .unwrap()
                        .success()
                })
                .map(str::to_owned)
                .collect()
        }

        /// Gives each item the runtime filed under `service` a count in the fake keychain.
        pub fn keychain_holds(&self, service: &str, count: usize) {
            fs::write(
                format!("{}.keychain.{service}", self.log.display()),
                count.to_string(),
            )
            .unwrap();
        }

        /// How many items the fake keychain still holds under `service`.
        pub fn keychain_count(&self, service: &str) -> usize {
            fs::read_to_string(format!("{}.keychain.{service}", self.log.display()))
                .map(|text| text.trim().parse().unwrap())
                .unwrap_or(0)
        }

        pub fn install(&self, args: &[&str]) -> Output {
            self.run(&self.release.join("install.sh"), args)
        }

        pub fn update(&self, args: &[&str]) -> Output {
            self.run(&self.release.join("update.sh"), args)
        }

        /// An installation from an earlier release: the release installed, then marked old
        /// and given the previous version, with launchd running its runtime's process.
        pub fn installed_earlier(&self) {
            let output = self.install(&[]);
            assert_eq!(output.status.code(), Some(0), "{}", stderr(&output));
            fs::write(self.installed().join("Contents/marker"), "old").unwrap();
            self.set_installed_plist(&plist(PREVIOUS_VERSION, false));
            fs::write(&self.log, "").unwrap();
            fs::write(format!("{}.running", self.log.display()), "").unwrap();
        }

        /// What the installed bundle's property list says.
        pub fn set_installed_plist(&self, text: &str) {
            fs::write(self.installed().join("Contents/Info.plist"), text).unwrap();
        }

        /// Which release the installed bundle is.
        pub fn installed_marker(&self) -> String {
            fs::read_to_string(self.installed().join("Contents/marker")).unwrap()
        }

        /// The store directory, with a store the earlier runtime left.
        pub fn store(&self) -> PathBuf {
            let store = self.home.join("Library/Application Support/Overcoil/store");
            fs::create_dir_all(&store).unwrap();
            if !store.join("overcoil.db").exists() {
                fs::write(store.join("overcoil.db"), "earlier").unwrap();
            }
            store
        }

        /// The steps the app's executable took, as `<bundle> <marker> <arguments>`.
        pub fn steps(&self) -> Vec<String> {
            self.calls()
                .into_iter()
                .filter(|call| is_step(call))
                .map(|call| step(&call))
                .collect()
        }

        /// The launchctl calls, with the user's domain as `<uid>`.
        pub fn launchctl(&self) -> Vec<String> {
            let domain = domain();
            self.calls()
                .into_iter()
                .filter(|call| call.starts_with("launchctl "))
                .map(|call| call.replace(&domain, "gui/<uid>/"))
                .collect()
        }

        /// In the order they came: the requests to launchd, without the looks at the job between
        /// them, the waits of a second, and the app's waits for a runtime to answer or stop.
        pub fn starts_and_waits(&self) -> Vec<String> {
            let domain = domain();
            self.calls_without_timers()
                .into_iter()
                .filter_map(|call| {
                    if call.starts_with("launchctl print ") {
                        None
                    } else if call.starts_with("launchctl ") {
                        Some(call.replace(&domain, "gui/<uid>/"))
                    } else if call.starts_with("sleep ") {
                        Some(call)
                    } else if is_step(&call) && call.contains(" --await-runtime") {
                        Some(step(&call))
                    } else {
                        None
                    }
                })
                .collect()
        }

        pub fn uninstall(&self, args: &[&str]) -> Output {
            let script = self.release.join("uninstall.sh");
            self.run(&script, args)
        }

        pub fn installed(&self) -> PathBuf {
            self.home.join("Applications/Overcoil.app")
        }

        /// The world's shared Applications folder, which the scripts take for /Applications.
        pub fn shared_folder(&self) -> PathBuf {
            self.dir.join("shared")
        }

        pub fn shared(&self) -> PathBuf {
            self.shared_folder().join("Overcoil.app")
        }

        pub fn link(&self) -> PathBuf {
            self.home.join(".local/bin/overcoil")
        }

        /// The calls without the timers of the bounded steps, the registration with Launch
        /// Services and the notification service's restart: whether a timer starts before its
        /// step's stand-in ends depends on how soon each is scheduled, so the timers are counted
        /// only for a stand-in that never ends (`bounded_waits`).
        pub fn calls_without_timers(&self) -> Vec<String> {
            self.calls()
                .into_iter()
                .filter(|call| !is_timer(call))
                .collect()
        }

        /// The timers of the bounded steps, each of which shows only once it started.
        pub fn bounded_waits(&self) -> Vec<String> {
            self.calls()
                .into_iter()
                .filter(|call| is_timer(call))
                .collect()
        }

        /// The calls restarting a service with killall.
        pub fn killed(&self) -> Vec<String> {
            self.calls()
                .into_iter()
                .filter(|call| call.starts_with("killall"))
                .collect()
        }

        /// The calls registering bundles with Launch Services, with the world's folder as
        /// `<dir>`.
        pub fn registered(&self) -> Vec<String> {
            let dir = self.dir.display().to_string();
            self.calls()
                .into_iter()
                .filter(|call| call.starts_with("lsregister -f "))
                .map(|call| call.replace(&dir, "<dir>"))
                .collect()
        }

        pub fn calls(&self) -> Vec<String> {
            fs::read_to_string(&self.log)
                .unwrap()
                .lines()
                .map(str::to_owned)
                .collect()
        }

        /// What the Applications folder holds, staging leftovers included.
        pub fn applications(&self) -> Vec<String> {
            match fs::read_dir(self.home.join("Applications")) {
                Ok(entries) => {
                    let mut names: Vec<String> = entries
                        .map(|entry| entry.unwrap().file_name().to_string_lossy().into_owned())
                        .collect();
                    names.sort();
                    names
                }
                Err(_) => Vec::new(),
            }
        }
    }

    /// Whether a call is a bounded step's timer rather than a wait between looks.
    fn is_timer(call: &str) -> bool {
        call.starts_with("sleep ") && call != "sleep 1" && call != "sleep 0.1"
    }

    fn is_step(call: &str) -> bool {
        call.starts_with("Overcoil.app ") || call.starts_with(".Overcoil")
    }

    /// A step the app's executable took, as `<bundle> <marker> <arguments>`.
    fn step(call: &str) -> String {
        // The staging and aside names end in the script's process ID.
        let mut words: Vec<String> = call.split(' ').map(str::to_owned).collect();
        if let Some((kept, _)) = words[0].rsplit_once('.')
            && words[0].starts_with(".Overcoil")
        {
            words[0] = kept.to_owned();
        }
        words.join(" ")
    }

    /// The user's launchd domain, as the scripts name it.
    fn domain() -> String {
        let uid = String::from_utf8(Command::new("id").arg("-u").output().unwrap().stdout).unwrap();
        format!("gui/{}/", uid.trim())
    }

    /// A copy of the release's bundle at `to`, as an earlier installation in that folder left it,
    /// marked `marker` and at the previous version.
    pub fn earlier_copy(world: &World, to: &Path, marker: &str) {
        fs::create_dir_all(to.parent().unwrap()).unwrap();
        let copied = Command::new("cp")
            .arg("-R")
            .arg(world.release.join("Overcoil.app"))
            .arg(to)
            .status()
            .unwrap();
        assert!(copied.success());
        fs::write(to.join("Contents/marker"), marker).unwrap();
        fs::write(
            to.join("Contents/Info.plist"),
            plist(PREVIOUS_VERSION, false),
        )
        .unwrap();
    }

    impl Drop for World {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.dir);
        }
    }

    /// The ways a bundle can name two versions, each with what the refusal says: the command-line
    /// tool or the runtime reports another version, the helper's property list names another, or
    /// the app's property list names none.
    pub type MixedBundle = (&'static str, Box<dyn Fn(&mut World)>, &'static str);

    pub fn mixed_bundles() -> Vec<MixedBundle> {
        vec![
            (
                "cli",
                Box::new(|world| world.set("FAKE_CLI_VERSION", "9.9.9")),
                "its command-line tool reports '9.9.9'; the bundle mixes releases",
            ),
            (
                "runtime",
                Box::new(|world| world.set("FAKE_RUNTIME_VERSION", "1.2.4")),
                "its runtime reports '1.2.4'; the bundle mixes releases",
            ),
            (
                "helper plist",
                Box::new(|world| {
                    fs::write(
                        world.release.join(
                            "Overcoil.app/Contents/Library/LoginItems/OvercoilRuntime.app/Contents/Info.plist",
                        ),
                        plist("1.2.4", true),
                    )
                    .unwrap();
                }),
                "its runtime helper's Info.plist names '1.2.4'; the bundle mixes releases",
            ),
            (
                "no version",
                Box::new(|world| {
                    fs::remove_file(world.release.join("Overcoil.app/Contents/Info.plist"))
                        .unwrap();
                }),
                "names no version in its Info.plist",
            ),
        ]
    }

    /// A support directory with a store in it, a registered folder with a command file, the
    /// settings file, and an agent configuration file the app edited beside the copy it kept.
    pub fn data(world: &World) -> (PathBuf, Vec<(PathBuf, &'static str)>) {
        let support = world.home.join("Library/Application Support/Overcoil");
        fs::create_dir_all(support.join("store")).unwrap();
        fs::write(support.join("store/overcoil.db"), "store").unwrap();
        let folder = world.home.join("Commands");
        fs::create_dir_all(&folder).unwrap();
        fs::create_dir_all(world.home.join("Overcoil")).unwrap();
        let kept = vec![
            (folder.join("report.md"), "command"),
            (world.home.join("Overcoil/overcoil.yaml"), "settings"),
            (
                world.home.join(".claude.json"),
                r#"{"mcpServers": {"overcoil": {}}}"#,
            ),
            (world.home.join(".claude.json.before-overcoil"), "{}"),
        ];
        for (path, text) in &kept {
            fs::write(path, text).unwrap();
        }
        (support, kept)
    }

    /// The folders macOS keeps for the app and the runtime helper under their bundle identifiers,
    /// each made with a file in it, and one of another app's beside them.
    pub fn app_folders(world: &World) -> (Vec<PathBuf>, PathBuf) {
        let library = world.home.join("Library");
        let ours = vec![
            library.join("Caches/dev.overcoil.app"),
            library.join("HTTPStorages/dev.overcoil.app"),
            library.join("Saved Application State/dev.overcoil.app.savedState"),
            library.join("Caches/dev.overcoil.runtime"),
            library.join("HTTPStorages/dev.overcoil.runtime"),
            library.join("Saved Application State/dev.overcoil.runtime.savedState"),
        ];
        let other = library.join("Caches/com.example.other");
        for folder in ours.iter().chain([&other]) {
            fs::create_dir_all(folder).unwrap();
            fs::write(folder.join("data"), "kept by macOS").unwrap();
        }
        (ours, other)
    }

    /// Two command bundles under the support directory, one waiting in `.removing`, and a folder
    /// whose name is no command id, which is no bundle of the runtime's.
    pub const BUNDLE_IDS: [&str; 2] = [
        "0b6f1c3e-2a4d-4e8f-9c1a-7d3e5f2b8a90",
        "5e2d7c1b-8f3a-4b6e-a9d2-1c4f7e8b3a65",
    ];

    pub fn command_bundles(support: &Path) -> Vec<PathBuf> {
        let commands = support.join("bash/commands");
        let bundles = vec![
            commands.join(format!("{}.app", BUNDLE_IDS[0])),
            commands.join(format!(".removing/{}.app", BUNDLE_IDS[1])),
        ];
        for bundle in bundles.iter().chain([&commands.join("not-a-command.app")]) {
            fs::create_dir_all(bundle.join("Contents")).unwrap();
        }
        bundles
    }

    pub const NOTIFICATIONS: &str = "macOS keeps the notification permission it gave Overcoil, which no uninstall can remove; change it in System Settings > Notifications";

    pub fn defaults_calls(world: &World) -> Vec<String> {
        world
            .calls()
            .into_iter()
            .filter(|call| call.starts_with("defaults "))
            .collect()
    }

    /// The first HTML character reference in `text`, such as `&gt;` or `&#62;`, if any.
    pub fn html_entity(text: &str) -> Option<String> {
        text.match_indices('&').find_map(|(at, _)| {
            let rest = &text[at + 1..];
            let end = rest.find(';')?;
            let name = &rest[..end];
            let named = !name.is_empty() && name.chars().all(|c| c.is_ascii_alphanumeric());
            let numeric = name
                .strip_prefix('#')
                .map(|n| n.strip_prefix(['x', 'X']).unwrap_or(n))
                .is_some_and(|n| !n.is_empty() && n.chars().all(|c| c.is_ascii_hexdigit()));
            (named || numeric).then(|| text[at..at + end + 2].to_owned())
        })
    }

    pub fn stderr(output: &Output) -> String {
        String::from_utf8_lossy(&output.stderr).into_owned()
    }

    pub fn stdout(output: &Output) -> String {
        String::from_utf8_lossy(&output.stdout).into_owned()
    }

    /// Runs `bash -c <body>` with `scripts/bundle-checks.sh` as `$1` and `args` after it, in a
    /// process group of its own, and answers how it ended and whether a process of that group
    /// still ran once it had. Whatever was left is stopped before it answers.
    pub fn bounded_calls(body: &str, args: &[&Path]) -> (std::process::ExitStatus, bool) {
        use std::os::unix::process::CommandExt;
        let script = repo_root().join("scripts/bundle-checks.sh");
        let mut calls = Command::new("bash")
            .args(["-c", body, "bash"])
            .arg(&script)
            .args(args)
            .env_clear()
            .env("PATH", "/usr/bin:/bin")
            // No script reaches a remote: git refuses every transport but the file system.
            .env("GIT_ALLOW_PROTOCOL", "file")
            .env("GIT_SSH_COMMAND", "false")
            .stdin(std::process::Stdio::null())
            .process_group(0)
            .spawn()
            .unwrap();
        let group = format!("-{}", calls.id());
        let status = calls.wait().unwrap();
        let signal = |signal: &str| {
            Command::new("/bin/sh")
                .args([
                    "-c",
                    "kill -s \"$1\" -- \"$2\" 2>/dev/null",
                    "sh",
                    signal,
                    &group,
                ])
                .status()
                .unwrap()
                .success()
        };
        let left = signal("0");
        signal("KILL");
        (status, left)
    }
}

use world::*;

/// The registration of the installed bundle and its runtime helper with Launch Services.
const REGISTERED: &str = "lsregister -f <dir>/home/Applications/Overcoil.app <dir>/home/Applications/Overcoil.app/Contents/Library/LoginItems/OvercoilRuntime.app";

#[test]
fn a_checked_bundle_is_installed_with_its_link_and_nothing_else() {
    let world = World::new();
    let output = world.install(&[]);
    assert_eq!(output.status.code(), Some(0), "{}", stderr(&output));
    let installed = world.installed();
    assert!(installed.join("Contents/MacOS/Overcoil").is_file());
    assert_eq!(
        world.applications(),
        ["Overcoil.app"],
        "no staging copy is left"
    );
    assert_eq!(
        fs::read_link(world.link()).unwrap(),
        installed.join("Contents/Helpers/overcoil")
    );
    assert!(stdout(&output).contains("Open "), "{}", stdout(&output));
    // The source and the copy are each verified strictly, and each of the four executables is
    // checked for the team and the explicit requirement, before and after the copy.
    let calls = world.calls();
    assert_eq!(
        calls
            .iter()
            .filter(|call| call.starts_with("codesign --verify --deep --strict"))
            .count(),
        2
    );
    assert_eq!(
        calls
            .iter()
            .filter(|call| call.starts_with("codesign -d -r-"))
            .count(),
        8
    );
    assert!(
        calls
            .iter()
            .any(|call| call.starts_with("xattr -r -l ") && call.ends_with("release/Overcoil.app"))
    );
    // Each check of the bundle reads the versions of its property lists and of its two
    // executables, and only once every signature in it has been checked.
    let plist_reads = calls
        .iter()
        .filter(|call| call.starts_with("plutil -extract CFBundleShortVersionString raw -o - "))
        .count();
    assert_eq!(plist_reads, 4, "{calls:?}");
    assert_eq!(
        calls.iter().filter(|call| *call == "cli --version").count(),
        2
    );
    assert_eq!(
        calls
            .iter()
            .filter(|call| *call == "helper --version")
            .count(),
        2
    );
    let first_version_read = calls
        .iter()
        .position(|call| call.starts_with("plutil "))
        .unwrap();
    let last_signature_check_of_the_source = calls
        .iter()
        .position(|call| call.starts_with("ditto "))
        .map(|copy| {
            calls[..copy]
                .iter()
                .rposition(|call| call.starts_with("codesign "))
                .unwrap()
        })
        .unwrap();
    assert!(first_version_read > last_signature_check_of_the_source);
    // Nothing is opened or started, and the only registration is the installed bundle's and
    // its helper's with Launch Services, once the bundle is in place. No notification service is
    // restarted: nothing has started the runtime, so nothing of this installation has posted a
    // notification.
    assert!(!calls.iter().any(|call| call.starts_with("Overcoil")));
    assert_eq!(world.registered(), [REGISTERED]);
    assert!(world.killed().is_empty(), "{calls:?}");
    let registration = calls
        .iter()
        .position(|call| call.starts_with("lsregister "))
        .unwrap();
    assert!(
        calls[registration + 1..]
            .iter()
            .all(|call| !call.starts_with("codesign ") && !call.starts_with("ditto ")),
        "{calls:?}"
    );
    assert!(
        stdout(&output).contains(&format!(
            "registered {} and its runtime helper with Launch Services, which the Dock, Finder and notifications take their icon from\n",
            installed.display()
        )),
        "{}",
        stdout(&output)
    );
    // The home folder holds the app and the link, and nothing else.
    let mut top: Vec<String> = fs::read_dir(&world.home)
        .unwrap()
        .map(|entry| entry.unwrap().file_name().to_string_lossy().into_owned())
        .collect();
    top.sort();
    assert_eq!(top, [".local", "Applications"]);
}

#[test]
fn a_bundle_that_fails_a_check_is_not_installed() {
    let cases: &[(&str, &str, &str)] = &[
        ("FAKE_BROKEN", "1", "does not verify"),
        (
            "FAKE_OTHER_TEAM_AT",
            "Helpers/overcoil",
            "is not signed by team",
        ),
        (
            "FAKE_DEFAULT_REQUIREMENT",
            "1",
            "lacks the explicit designated requirement",
        ),
        ("FAKE_UNAME", "Linux", "only on macOS"),
    ];
    for (name, value, says) in cases {
        let mut world = World::new();
        world.set(name, value);
        let output = world.install(&[]);
        assert_eq!(output.status.code(), Some(1), "{name}");
        assert!(world.registered().is_empty(), "{name}");
        assert!(
            stderr(&output).contains(says),
            "{name}: {}",
            stderr(&output)
        );
        assert!(world.applications().is_empty(), "{name}");
        assert!(fs::symlink_metadata(world.link()).is_err(), "{name}");
    }
    // A bundle missing one of its executables.
    let world = World::new();
    fs::remove_file(
        world
            .release
            .join("Overcoil.app/Contents/Resources/bash/bash"),
    )
    .unwrap();
    let output = world.install(&[]);
    assert_eq!(output.status.code(), Some(1));
    assert!(stderr(&output).contains("missing from the bundle"));
}

#[test]
fn a_bundle_that_mixes_releases_is_not_installed() {
    for (name, mix, says) in mixed_bundles() {
        let mut world = World::new();
        mix(&mut world);
        let output = world.install(&[]);
        assert_eq!(output.status.code(), Some(1), "{name}");
        assert!(
            stderr(&output).contains(says),
            "{name}: {}",
            stderr(&output)
        );
        assert!(world.applications().is_empty(), "{name}");
        assert!(fs::symlink_metadata(world.link()).is_err(), "{name}");
    }
    // A bundle whose versions agree with each other is not held to any particular value.
    let mut world = World::new();
    world.set("FAKE_VERSION", "3.0.0");
    fs::write(
        world.release.join("Overcoil.app/Contents/Info.plist"),
        plist("3.0.0", false),
    )
    .unwrap();
    fs::write(
        world.release.join(
            "Overcoil.app/Contents/Library/LoginItems/OvercoilRuntime.app/Contents/Info.plist",
        ),
        plist("3.0.0", true),
    )
    .unwrap();
    let output = world.install(&[]);
    assert_eq!(output.status.code(), Some(0), "{}", stderr(&output));
}

/// What a script says when Gatekeeper rejects the release's quarantined bundle, the only thing
/// it says, and that it refused it before anything in the new bundle was started or checked:
/// Gatekeeper blocks a quarantined executable it rejects with a dialog, and only extended
/// attributes were read and Gatekeeper asked.
fn refused_by_gatekeeper_with_nothing_started(script: &str, world: &World, output: &Output) {
    assert_eq!(output.status.code(), Some(1), "{}", stderr(output));
    let release = world.release.join("Overcoil.app");
    assert_eq!(
        stderr(output),
        format!(
            "{script}: Gatekeeper rejects {}: it is not a notarized Overcoil signed with Developer ID. Download it again from its release page, or build it with make release, which leaves no quarantine attribute\n",
            release.display()
        )
    );
    let calls = world.calls();
    let release = release.display().to_string();
    assert!(
        calls
            .iter()
            .any(|call| call.starts_with("xattr -r -l ") && call.ends_with(&release)),
        "{calls:?}"
    );
    assert!(
        calls.contains(&format!("spctl --assess --type execute {release}")),
        "{calls:?}"
    );
    for started in ["Overcoil ", "helper ", "cli ", "bash "] {
        assert!(
            !calls.iter().any(|call| call.starts_with(started)),
            "{started}was started: {calls:?}"
        );
    }
    for check in ["codesign ", "plutil ", "ditto "] {
        assert!(
            !calls
                .iter()
                .any(|call| call.starts_with(check) && call.contains("/release/")),
            "{check}ran on the new bundle before the refusal: {calls:?}"
        );
    }
    assert!(world.registered().is_empty(), "{calls:?}");
}

#[test]
fn a_quarantined_bundle_gatekeeper_rejects_is_refused_before_anything_in_it_starts() {
    let mut world = World::new();
    world.set("FAKE_QUARANTINE", "1");
    world.set("FAKE_GATEKEEPER_REJECTS", "1");
    let output = world.install(&[]);
    refused_by_gatekeeper_with_nothing_started("install", &world, &output);
    assert!(world.applications().is_empty());
    assert!(fs::symlink_metadata(world.link()).is_err());
}

/// A notarized release downloaded in a browser carries the quarantine attribute: Gatekeeper is
/// asked first, and once it accepts, the bundle is checked and installed as any other.
#[test]
fn a_quarantined_bundle_gatekeeper_accepts_is_checked_and_installed() {
    let mut world = World::new();
    world.set("FAKE_QUARANTINE", "1");
    let output = world.install(&[]);
    assert_eq!(output.status.code(), Some(0), "{}", stderr(&output));
    assert!(world.installed().join("Contents/MacOS/Overcoil").is_file());
    let calls = world.calls();
    let release = world.release.join("Overcoil.app").display().to_string();
    let assessed = calls
        .iter()
        .position(|call| *call == format!("spctl --assess --type execute {release}"))
        .unwrap();
    let first_start = calls
        .iter()
        .position(|call| call.starts_with("cli ") || call.starts_with("helper "))
        .unwrap();
    assert!(assessed < first_start, "{calls:?}");
    assert!(
        stdout(&output).contains(&format!("Gatekeeper accepts {release}\n")),
        "{}",
        stdout(&output)
    );
}

#[test]
fn a_failed_copy_leaves_no_partial_app() {
    let mut world = World::new();
    world.set("FAKE_DITTO_FAILS", "1");
    let output = world.install(&[]);
    assert_eq!(output.status.code(), Some(1));
    assert!(
        world.applications().is_empty(),
        "{:?}",
        world.applications()
    );
}

#[test]
fn an_existing_installation_or_link_is_left_untouched() {
    let world = World::new();
    assert_eq!(world.install(&[]).status.code(), Some(0));
    let marker = world.installed().join("Contents/marker");
    fs::write(&marker, "kept").unwrap();
    let output = world.install(&[]);
    assert_eq!(output.status.code(), Some(1));
    assert!(stderr(&output).contains("already exists"));
    assert!(marker.is_file());

    // A file at the link's place is not replaced, and nothing is copied.
    let world = World::new();
    fs::create_dir_all(world.link().parent().unwrap()).unwrap();
    fs::write(world.link(), "someone else's").unwrap();
    let output = world.install(&[]);
    assert_eq!(output.status.code(), Some(1));
    assert!(world.applications().is_empty());
    assert_eq!(fs::read_to_string(world.link()).unwrap(), "someone else's");
}

#[test]
fn the_places_can_be_chosen_and_the_link_left_out() {
    let world = World::new();
    let to = format!("{}/", world.home.join("Applications").display());
    let bin = world.dir.join("tools");
    let output = world.install(&["--to", &to, "--bin", bin.to_str().unwrap()]);
    assert_eq!(output.status.code(), Some(0), "{}", stderr(&output));
    assert!(world.installed().is_dir());
    assert!(fs::symlink_metadata(bin.join("overcoil")).is_ok());
    // Written with a trailing slash, the folder still names the installed location, which is
    // registered with Launch Services.
    assert_eq!(world.registered(), [REGISTERED]);

    // Only ~/Applications and /Applications hold a copy that runs its background item, so any
    // other folder is refused before anything is checked or copied.
    let world = World::new();
    let to = world.dir.join("apps");
    let output = world.install(&["--to", to.to_str().unwrap()]);
    assert_eq!(output.status.code(), Some(1));
    assert!(
        stderr(&output).contains("is not ~/Applications or /Applications"),
        "{}",
        stderr(&output)
    );
    assert!(!to.exists());
    assert!(fs::symlink_metadata(world.link()).is_err());
    assert!(world.calls().is_empty(), "{:?}", world.calls());

    let world = World::new();
    let output = world.install(&["--no-link"]);
    assert_eq!(output.status.code(), Some(0));
    assert!(fs::symlink_metadata(world.link()).is_err());

    for bad in [&["--to"][..], &["--wait", "5"][..], &["extra"][..]] {
        assert_eq!(World::new().install(bad).status.code(), Some(2), "{bad:?}");
    }
}

#[test]
fn the_uninstall_runs_the_apps_step_then_removes_the_app_and_its_link_and_keeps_the_rest() {
    let world = World::new();
    assert_eq!(world.install(&[]).status.code(), Some(0));
    let support = world.home.join("Library/Application Support/Overcoil");
    fs::create_dir_all(&support).unwrap();
    fs::write(support.join("overcoil.db"), "store").unwrap();
    let folder = world.home.join("Commands");
    fs::create_dir_all(&folder).unwrap();
    fs::write(folder.join("report.md"), "command").unwrap();
    let settings = world.home.join("Overcoil/overcoil.yaml");
    fs::create_dir_all(settings.parent().unwrap()).unwrap();
    fs::write(&settings, "settings").unwrap();
    let logs = world.home.join("Library/Logs/Overcoil");
    fs::create_dir_all(&logs).unwrap();
    fs::write(logs.join("runtime.log"), "log").unwrap();

    let output = world.uninstall(&["--wait", "30"]);
    assert_eq!(output.status.code(), Some(0), "{}", stderr(&output));
    let executable = world.installed().join("Contents/MacOS/Overcoil");
    assert!(
        world
            .calls()
            .contains(&"Overcoil --unregister-background --wait 30".to_owned()),
        "{:?}",
        world.calls()
    );
    assert!(
        world.calls().iter().any(
            |call| call.starts_with("pgrep -f ") && call.contains(executable.to_str().unwrap())
        )
    );
    assert!(
        world.applications().is_empty(),
        "{:?}",
        world.applications()
    );
    assert!(fs::symlink_metadata(world.link()).is_err());
    assert_eq!(
        fs::read_to_string(support.join("overcoil.db")).unwrap(),
        "store"
    );
    assert_eq!(
        fs::read_to_string(folder.join("report.md")).unwrap(),
        "command"
    );
    // The settings file is the person's, as their command files are (`spec/storage/layout.md`).
    assert_eq!(fs::read_to_string(&settings).unwrap(), "settings");
    assert!(stdout(&output).contains("kept "), "{}", stdout(&output));
    // The runtime log is kept without --remove-data, and the script says so.
    assert_eq!(fs::read_to_string(logs.join("runtime.log")).unwrap(), "log");
    assert!(
        stdout(&output).contains(&format!("kept {}: the runtime log", logs.display())),
        "{}",
        stdout(&output)
    );
    // The app's own step unregisters its login item; macOS may keep an inert entry, and the
    // script says so rather than promising a clean domain.
    assert!(
        stdout(&output).contains("inert entry for the login item"),
        "{}",
        stdout(&output)
    );

    // Without --wait the app's step uses its own bound.
    let world = World::new();
    assert_eq!(world.install(&[]).status.code(), Some(0));
    assert_eq!(world.uninstall(&[]).status.code(), Some(0));
    assert!(
        world
            .calls()
            .contains(&"Overcoil --unregister-background".to_owned())
    );
}

#[test]
fn nothing_is_removed_when_the_apps_step_fails_or_the_app_is_open() {
    let mut world = World::new();
    assert_eq!(world.install(&[]).status.code(), Some(0));
    world.set("FAKE_STEP_EXIT", "1");
    let output = world.uninstall(&[]);
    assert_eq!(output.status.code(), Some(1));
    assert!(stderr(&output).contains("still registered"));
    assert!(world.installed().is_dir());
    assert!(fs::symlink_metadata(world.link()).is_ok());

    let mut world = World::new();
    assert_eq!(world.install(&[]).status.code(), Some(0));
    world.set("FAKE_APP_OPEN", "1");
    let output = world.uninstall(&[]);
    assert_eq!(output.status.code(), Some(1));
    assert!(stderr(&output).contains("is open"));
    // Open with only its menu bar item, the app has no window to close: the refusal says where
    // Quit is.
    assert!(
        stderr(&output).contains("quit it with Quit Overcoil")
            && stderr(&output).contains("in the menu bar item's"),
        "{}",
        stderr(&output)
    );
    assert!(world.installed().is_dir());
    assert!(
        !world
            .calls()
            .iter()
            .any(|call| call.starts_with("Overcoil ")),
        "the step never ran"
    );
}

#[test]
fn with_remove_data_the_apps_step_removes_the_keychain_items_and_then_the_support_directory_goes() {
    let world = World::new();
    assert_eq!(world.install(&[]).status.code(), Some(0));
    let (support, kept) = data(&world);
    let logs = world.home.join("Library/Logs/Overcoil");
    fs::create_dir_all(&logs).unwrap();
    fs::write(logs.join("runtime.log"), "log").unwrap();
    fs::write(logs.join("runtime.log.1"), "older").unwrap();

    let output = world.uninstall(&["--remove-data", "--wait", "30"]);
    assert_eq!(output.status.code(), Some(0), "{}", stderr(&output));
    assert_eq!(
        world.steps(),
        ["Overcoil.app new --unregister-background --remove-keychain-items --wait 30"]
    );
    assert!(
        world
            .calls()
            .contains(&"support present during --unregister-background".to_owned()),
        "the support directory is removed only after the app's step: {:?}",
        world.calls()
    );
    assert!(!support.exists());
    assert_eq!(
        fs::read_dir(support.parent().unwrap()).unwrap().count(),
        0,
        "nothing is left aside"
    );
    assert!(world.applications().is_empty());
    assert!(fs::symlink_metadata(world.link()).is_err());
    for (path, text) in &kept {
        assert_eq!(
            fs::read_to_string(path).unwrap(),
            *text,
            "{}",
            path.display()
        );
    }
    let out = stdout(&output);
    assert!(
        out.contains(&format!("removed {}: the store", support.display())),
        "{out}"
    );
    assert!(out.contains("registered folder"), "{out}");
    assert!(out.contains(".before-overcoil"), "{out}");
    assert!(out.contains("--remove-data never removes"), "{out}");
    assert!(!out.contains("kept the keychain items"), "{out}");
    // The runtime log goes after the support directory, leaving nothing aside.
    assert!(!logs.exists());
    assert_eq!(
        fs::read_dir(logs.parent().unwrap()).unwrap().count(),
        0,
        "nothing is left aside"
    );
    assert!(
        out.contains(&format!("removed {}: the runtime log", logs.display())),
        "{out}"
    );

    // With no support directory there is nothing to remove, and the uninstall says so.
    let world = World::new();
    assert_eq!(world.install(&[]).status.code(), Some(0));
    let output = world.uninstall(&["--remove-data"]);
    assert_eq!(output.status.code(), Some(0), "{}", stderr(&output));
    assert!(stdout(&output).contains("found no support directory"));
    assert_eq!(
        world.steps(),
        ["Overcoil.app new --unregister-background --remove-keychain-items"]
    );
}

#[test]
fn with_remove_data_the_defaults_domains_caches_and_saved_state_go_and_notifications_are_said() {
    let mut world = World::new();
    assert_eq!(world.install(&[]).status.code(), Some(0));
    let (support, _) = data(&world);
    let (ours, other) = app_folders(&world);
    world.set(
        "FAKE_DEFAULTS_DOMAINS",
        "dev.overcoil.app dev.overcoil.runtime",
    );

    let output = world.uninstall(&["--remove-data"]);
    assert_eq!(output.status.code(), Some(0), "{}", stderr(&output));
    assert_eq!(
        defaults_calls(&world),
        [
            "defaults read dev.overcoil.app",
            "defaults delete dev.overcoil.app",
            "defaults read dev.overcoil.runtime",
            "defaults delete dev.overcoil.runtime",
        ]
    );
    // After the app's step, with the support directory gone before them.
    let calls = world.calls();
    let step = calls
        .iter()
        .position(|call| call.starts_with("Overcoil --unregister-background"))
        .unwrap();
    let first_defaults = calls
        .iter()
        .position(|call| call.starts_with("defaults "))
        .unwrap();
    assert!(step < first_defaults, "{calls:?}");
    assert!(!support.exists());
    let out = stdout(&output);
    for folder in &ours {
        assert!(!folder.exists(), "{}", folder.display());
        assert!(
            out.contains(&format!("removed {}\n", folder.display())),
            "{out}"
        );
    }
    assert_eq!(
        fs::read_to_string(other.join("data")).unwrap(),
        "kept by macOS"
    );
    for id in ["dev.overcoil.app", "dev.overcoil.runtime"] {
        assert!(
            out.contains(&format!("removed the defaults domain {id}: ")),
            "{out}"
        );
    }
    assert!(out.contains(NOTIFICATIONS), "{out}");
    assert!(
        out.find(&format!("removed {}: the store", support.display()))
            < out.find("removed the defaults domain"),
        "{out}"
    );

    // A domain that does not exist is skipped, one that defaults does not delete is said with the
    // command that does, and a link in a folder's place is left with its target.
    let mut world = World::new();
    assert_eq!(world.install(&[]).status.code(), Some(0));
    world.set("FAKE_DEFAULTS_DOMAINS", "dev.overcoil.runtime");
    world.set("FAKE_DEFAULTS_DELETE_EXIT", "1");
    let elsewhere = world.dir.join("cache-elsewhere");
    fs::create_dir_all(&elsewhere).unwrap();
    fs::write(elsewhere.join("data"), "not ours").unwrap();
    let cache = world.home.join("Library/Caches/dev.overcoil.app");
    fs::create_dir_all(cache.parent().unwrap()).unwrap();
    std::os::unix::fs::symlink(&elsewhere, &cache).unwrap();
    let output = world.uninstall(&["--remove-data"]);
    assert_eq!(output.status.code(), Some(0), "{}", stderr(&output));
    assert_eq!(
        defaults_calls(&world),
        [
            "defaults read dev.overcoil.app",
            "defaults read dev.overcoil.runtime",
            "defaults delete dev.overcoil.runtime",
        ]
    );
    let out = stdout(&output);
    assert!(
        out.contains("left the defaults domain dev.overcoil.runtime, which defaults delete did not remove; run defaults delete dev.overcoil.runtime to remove it"),
        "{out}"
    );
    assert!(!out.contains("removed the defaults domain"), "{out}");
    assert!(
        out.contains(&format!(
            "left {}, which is a symbolic link\n",
            cache.display()
        )),
        "{out}"
    );
    assert_eq!(fs::read_link(&cache).unwrap(), elsewhere);
    assert_eq!(
        fs::read_to_string(elsewhere.join("data")).unwrap(),
        "not ours"
    );
    assert!(world.applications().is_empty());
    assert!(out.contains(NOTIFICATIONS), "{out}");
}

#[test]
fn the_default_uninstall_leaves_the_defaults_domains_caches_and_saved_state() {
    let mut world = World::new();
    assert_eq!(world.install(&[]).status.code(), Some(0));
    let (ours, _) = app_folders(&world);
    world.set(
        "FAKE_DEFAULTS_DOMAINS",
        "dev.overcoil.app dev.overcoil.runtime",
    );
    let output = world.uninstall(&[]);
    assert_eq!(output.status.code(), Some(0), "{}", stderr(&output));
    assert!(defaults_calls(&world).is_empty(), "{:?}", world.calls());
    for folder in &ours {
        assert_eq!(
            fs::read_to_string(folder.join("data")).unwrap(),
            "kept by macOS",
            "{}",
            folder.display()
        );
    }
    assert!(
        !stdout(&output).contains(NOTIFICATIONS),
        "{}",
        stdout(&output)
    );
    assert!(world.applications().is_empty());
}

#[test]
fn with_remove_data_nothing_is_removed_when_the_apps_step_fails_or_the_app_is_open() {
    let mut world = World::new();
    assert_eq!(world.install(&[]).status.code(), Some(0));
    let (support, kept) = data(&world);
    let (ours, _) = app_folders(&world);
    world.set(
        "FAKE_DEFAULTS_DOMAINS",
        "dev.overcoil.app dev.overcoil.runtime",
    );
    world.set("FAKE_STEP_EXIT", "1");
    let output = world.uninstall(&["--remove-data"]);
    assert_eq!(output.status.code(), Some(1));
    assert!(
        stderr(&output).contains("the support directory, the link and the app were not removed"),
        "{}",
        stderr(&output)
    );
    assert_eq!(
        fs::read_to_string(support.join("store/overcoil.db")).unwrap(),
        "store"
    );
    assert!(world.installed().is_dir());
    assert!(fs::symlink_metadata(world.link()).is_ok());
    for (path, text) in &kept {
        assert_eq!(fs::read_to_string(path).unwrap(), *text);
    }
    assert!(defaults_calls(&world).is_empty(), "{:?}", world.calls());
    for folder in &ours {
        assert!(folder.join("data").is_file(), "{}", folder.display());
    }
    assert!(!stdout(&output).contains(NOTIFICATIONS));

    let mut world = World::new();
    assert_eq!(world.install(&[]).status.code(), Some(0));
    let (support, _) = data(&world);
    let (ours, _) = app_folders(&world);
    world.set(
        "FAKE_DEFAULTS_DOMAINS",
        "dev.overcoil.app dev.overcoil.runtime",
    );
    world.set("FAKE_APP_OPEN", "1");
    let output = world.uninstall(&["--remove-data"]);
    assert_eq!(output.status.code(), Some(1));
    assert!(stderr(&output).contains("is open"));
    assert!(support.join("store/overcoil.db").is_file());
    assert!(world.steps().is_empty(), "the step never ran");
    assert!(defaults_calls(&world).is_empty(), "{:?}", world.calls());
    for folder in &ours {
        assert!(folder.join("data").is_file(), "{}", folder.display());
    }
}

#[test]
fn remove_data_is_refused_on_a_usage_error_with_nothing_run_or_removed() {
    for bad in [
        &["--remove-data", "--remove-data"][..],
        &["--remove-data", "extra"],
        &["--remove-data=yes"],
        &["--remove-data", "--wait"],
    ] {
        let world = World::new();
        assert_eq!(world.install(&[]).status.code(), Some(0));
        let (support, _) = data(&world);
        let output = world.uninstall(bad);
        assert_eq!(output.status.code(), Some(2), "{bad:?}");
        assert!(stderr(&output).contains("[--remove-data]"), "{bad:?}");
        assert!(world.steps().is_empty(), "{bad:?}");
        assert!(support.join("store/overcoil.db").is_file(), "{bad:?}");
        assert!(world.installed().is_dir(), "{bad:?}");
    }
}

#[test]
fn remove_data_leaves_a_support_or_log_path_that_is_a_symbolic_link() {
    let world = World::new();
    assert_eq!(world.install(&[]).status.code(), Some(0));
    let elsewhere = world.dir.join("elsewhere");
    fs::create_dir_all(&elsewhere).unwrap();
    fs::write(elsewhere.join("overcoil.db"), "not ours").unwrap();
    let support = world.home.join("Library/Application Support/Overcoil");
    fs::create_dir_all(support.parent().unwrap()).unwrap();
    std::os::unix::fs::symlink(&elsewhere, &support).unwrap();
    // A link in the log folder's place is left too.
    let logs_elsewhere = world.dir.join("logs-elsewhere");
    fs::create_dir_all(&logs_elsewhere).unwrap();
    fs::write(logs_elsewhere.join("runtime.log"), "not ours").unwrap();
    let logs = world.home.join("Library/Logs/Overcoil");
    fs::create_dir_all(logs.parent().unwrap()).unwrap();
    std::os::unix::fs::symlink(&logs_elsewhere, &logs).unwrap();
    let output = world.uninstall(&["--remove-data"]);
    assert_eq!(output.status.code(), Some(0), "{}", stderr(&output));
    assert!(stdout(&output).contains("which is a symbolic link"));
    assert!(
        stdout(&output).contains("which is a symbolic link, not the runtime log folder"),
        "{}",
        stdout(&output)
    );
    assert_eq!(fs::read_link(&logs).unwrap(), logs_elsewhere);
    assert_eq!(
        fs::read_to_string(logs_elsewhere.join("runtime.log")).unwrap(),
        "not ours"
    );
    assert_eq!(fs::read_link(&support).unwrap(), elsewhere);
    assert_eq!(
        fs::read_to_string(elsewhere.join("overcoil.db")).unwrap(),
        "not ours"
    );
    assert!(world.applications().is_empty());
}

/// Copies the uninstall into `app` as a bundle carries it, `Contents/Resources/uninstall.sh`,
/// and answers its path there.
fn carried_uninstall(world: &World, app: &Path) -> PathBuf {
    let script = app.join("Contents/Resources/uninstall.sh");
    copy_executable(&world.release.join("uninstall.sh"), &script);
    script
}

#[test]
fn the_uninstall_a_bundle_carries_removes_that_bundle() {
    let world = World::new();
    assert_eq!(world.install(&[]).status.code(), Some(0));
    let script = carried_uninstall(&world, &world.installed());

    let output = world.run(&script, &[]);
    assert_eq!(output.status.code(), Some(0), "{}", stderr(&output));
    assert!(
        world
            .calls()
            .contains(&"Overcoil --unregister-background".to_owned()),
        "{:?}",
        world.calls()
    );
    // The bundle the script ran from is gone, its last lines were still read and said, and
    // nothing of it is left in the folder.
    assert!(!world.installed().exists());
    assert!(
        world.applications().is_empty(),
        "{:?}",
        world.applications()
    );
    let out = stdout(&output);
    assert!(
        out.contains(&format!("removed {}\n", world.installed().display())),
        "{out}"
    );
    assert!(
        out.ends_with("macOS may keep an inert entry for the login item that opened Overcoil in the menu bar\n"),
        "{out}"
    );
    assert!(fs::symlink_metadata(world.link()).is_err());
}

#[test]
fn the_uninstall_a_copy_elsewhere_carries_removes_the_installed_copy_and_leaves_itself() {
    let world = World::new();
    assert_eq!(world.install(&[]).status.code(), Some(0));
    // A copy outside the installed locations, such as one left in Downloads, is not the one its
    // uninstall removes: that is the installed copy, as from a release folder.
    let downloads = world.dir.join("Downloads/Overcoil.app");
    copy_executable(
        &world.release.join("Overcoil.app/Contents/MacOS/Overcoil"),
        &downloads.join("Contents/MacOS/Overcoil"),
    );
    let script = carried_uninstall(&world, &downloads);

    let output = world.run(&script, &["--wait", "5"]);
    assert_eq!(output.status.code(), Some(0), "{}", stderr(&output));
    assert!(!world.installed().exists());
    assert!(script.is_file());
    assert!(downloads.join("Contents/MacOS/Overcoil").is_file());
}

#[test]
fn a_link_that_points_elsewhere_is_left_and_a_missing_app_is_refused() {
    let world = World::new();
    assert_eq!(world.install(&["--no-link"]).status.code(), Some(0));
    fs::create_dir_all(world.link().parent().unwrap()).unwrap();
    std::os::unix::fs::symlink("/usr/local/bin/other", world.link()).unwrap();
    let output = world.uninstall(&[]);
    assert_eq!(output.status.code(), Some(0), "{}", stderr(&output));
    assert_eq!(
        fs::read_link(world.link()).unwrap(),
        Path::new("/usr/local/bin/other")
    );
    assert!(world.applications().is_empty());

    // Nothing is installed now, so a second uninstall finds no app and changes nothing.
    let output = world.uninstall(&[]);
    assert_eq!(output.status.code(), Some(1));
    assert!(stderr(&output).contains("no installed Overcoil"));
    let elsewhere = world.dir.join("Other.app");
    fs::create_dir_all(&elsewhere).unwrap();
    let output = world.uninstall(&["--app", elsewhere.to_str().unwrap()]);
    assert_eq!(output.status.code(), Some(1));
    assert!(stderr(&output).contains("is not an Overcoil.app"));
    assert!(elsewhere.is_dir());
    assert_eq!(world.uninstall(&["--wait"]).status.code(), Some(2));
}

#[test]
fn with_remove_data_the_defaults_files_cfprefsd_writes_back_go_too() {
    let mut world = World::new();
    assert_eq!(world.install(&[]).status.code(), Some(0));
    let preferences = world.home.join("Library/Preferences");
    let app_plist = preferences.join("dev.overcoil.app.plist");
    let runtime_plist = preferences.join("dev.overcoil.runtime.plist");
    let other = preferences.join("com.example.other.plist");
    fs::create_dir_all(&preferences).unwrap();
    fs::write(&app_plist, "<dict><key>window</key></dict>").unwrap();
    fs::write(&other, "<dict/>").unwrap();
    world.set(
        "FAKE_DEFAULTS_DOMAINS",
        "dev.overcoil.app dev.overcoil.runtime",
    );
    world.set("FAKE_DEFAULTS_WRITES_BACK", "1");
    let output = world.uninstall(&["--remove-data"]);
    assert_eq!(output.status.code(), Some(0), "{}", stderr(&output));
    // The file goes after the deletion that writes it back, and stays gone.
    assert!(!app_plist.exists() && !runtime_plist.exists());
    assert_eq!(fs::read_to_string(&other).unwrap(), "<dict/>");
    let out = stdout(&output);
    for plist in [&app_plist, &runtime_plist] {
        let id = plist.file_stem().unwrap().to_str().unwrap();
        assert!(
            out.contains(&format!(
                "removed the defaults domain {id} and its file {}: ",
                plist.display()
            )),
            "{out}"
        );
    }
    let calls = world.calls();
    let deleted = calls
        .iter()
        .position(|call| call == "defaults delete dev.overcoil.app")
        .unwrap();
    assert_eq!(calls[deleted + 1], "sleep 1", "{calls:?}");

    // A file left by an earlier uninstall, whose domain no longer exists, goes too.
    let world = World::new();
    assert_eq!(world.install(&[]).status.code(), Some(0));
    fs::create_dir_all(world.home.join("Library/Preferences")).unwrap();
    let left = world
        .home
        .join("Library/Preferences/dev.overcoil.runtime.plist");
    fs::write(&left, "<dict/>").unwrap();
    let output = world.uninstall(&["--remove-data"]);
    assert_eq!(output.status.code(), Some(0), "{}", stderr(&output));
    assert!(!left.exists());
    let out = stdout(&output);
    assert!(
        out.contains(&format!(
            "removed {}, the defaults file macOS kept for dev.overcoil.runtime\n",
            left.display()
        )),
        "{out}"
    );
    assert!(!out.contains("removed the defaults domain"), "{out}");

    // A file macOS keeps writing again is said as left, never as removed, after three looks.
    let mut world = World::new();
    assert_eq!(world.install(&[]).status.code(), Some(0));
    world.set("FAKE_DEFAULTS_DOMAINS", "dev.overcoil.app");
    world.set("FAKE_DEFAULTS_WRITES_BACK", "1");
    world.set("FAKE_PREFS_COME_BACK", "dev.overcoil.app");
    let output = world.uninstall(&["--remove-data"]);
    assert_eq!(output.status.code(), Some(0), "{}", stderr(&output));
    let plist = world
        .home
        .join("Library/Preferences/dev.overcoil.app.plist");
    assert!(plist.exists());
    let out = stdout(&output);
    assert!(
        out.contains(&format!(
            "removed the defaults domain dev.overcoil.app, but macOS wrote {0} again; rm {0} removes it\n",
            plist.display()
        )),
        "{out}"
    );
    assert!(
        !out.contains("removed the defaults domain dev.overcoil.app and its file"),
        "{out}"
    );
    assert_eq!(
        world
            .calls()
            .iter()
            .filter(|call| *call == "sleep 1")
            .count(),
        3
    );

    // A domain defaults did not delete keeps its file, and a link in a file's place is left.
    let mut world = World::new();
    assert_eq!(world.install(&[]).status.code(), Some(0));
    let preferences = world.home.join("Library/Preferences");
    fs::create_dir_all(&preferences).unwrap();
    let kept = preferences.join("dev.overcoil.app.plist");
    fs::write(&kept, "<dict/>").unwrap();
    let elsewhere = world.dir.join("prefs-elsewhere.plist");
    fs::write(&elsewhere, "not ours").unwrap();
    let linked = preferences.join("dev.overcoil.runtime.plist");
    std::os::unix::fs::symlink(&elsewhere, &linked).unwrap();
    world.set("FAKE_DEFAULTS_DOMAINS", "dev.overcoil.app");
    world.set("FAKE_DEFAULTS_DELETE_EXIT", "1");
    let output = world.uninstall(&["--remove-data"]);
    assert_eq!(output.status.code(), Some(0), "{}", stderr(&output));
    assert_eq!(fs::read_to_string(&kept).unwrap(), "<dict/>");
    assert_eq!(fs::read_link(&linked).unwrap(), elsewhere);
    assert_eq!(fs::read_to_string(&elsewhere).unwrap(), "not ours");
    let out = stdout(&output);
    assert!(
        out.contains(&format!(
            "left {}, which is a symbolic link\n",
            linked.display()
        )),
        "{out}"
    );
    assert!(
        out.contains("left the defaults domain dev.overcoil.app"),
        "{out}"
    );
}

#[test]
fn after_an_uninstall_that_kept_the_data_remove_data_removes_it_without_the_app() {
    let mut world = World::new();
    assert_eq!(world.install(&[]).status.code(), Some(0));
    let (support, kept) = data(&world);
    let bundles = command_bundles(&support);
    let (ours, other) = app_folders(&world);
    let logs = world.home.join("Library/Logs/Overcoil");
    fs::create_dir_all(&logs).unwrap();
    fs::write(logs.join("runtime.log"), "log").unwrap();
    world.keychain_holds("dev.overcoil.secret-slots", 2);
    world.keychain_holds("dev.overcoil.policy-chain", 2);
    world.set(
        "FAKE_DEFAULTS_DOMAINS",
        "dev.overcoil.app dev.overcoil.runtime",
    );
    let output = world.uninstall(&[]);
    assert_eq!(output.status.code(), Some(0), "{}", stderr(&output));
    assert!(support.join("store/overcoil.db").is_file());
    assert!(!world.installed().exists());

    fs::write(&world.log, "").unwrap();
    let output = world.uninstall(&["--remove-data"]);
    assert_eq!(output.status.code(), Some(0), "{}", stderr(&output));
    let calls = world.calls();
    assert!(
        !calls.iter().any(|call| call.starts_with("Overcoil ")),
        "no app's step ran: {calls:?}"
    );
    assert!(
        calls.contains(&"pgrep -x OvercoilRuntime".to_owned()),
        "{calls:?}"
    );
    assert!(calls.contains(&"pgrep -x Overcoil".to_owned()), "{calls:?}");
    // Each command bundle's records, as the app's step removes them, before any keychain item.
    let privacy: Vec<&String> = calls
        .iter()
        .filter(|call| call.starts_with("lsregister ") || call.starts_with("tccutil "))
        .collect();
    let mut expected = Vec::new();
    for (bundle, id) in bundles.iter().zip(BUNDLE_IDS) {
        expected.push(format!("lsregister -f {}", bundle.display()));
        expected.push(format!("tccutil reset All dev.overcoil.run.{id}"));
        expected.push(format!("lsregister -u {}", bundle.display()));
    }
    assert_eq!(privacy, expected.iter().collect::<Vec<_>>());
    let last_privacy = calls
        .iter()
        .rposition(|call| call.starts_with("lsregister "))
        .unwrap();
    let first_security = calls
        .iter()
        .position(|call| call.starts_with("security "))
        .unwrap();
    assert!(last_privacy < first_security, "{calls:?}");
    // The secret slots first, the chain key and head last, each until none is left.
    let security: Vec<&String> = calls
        .iter()
        .filter(|call| call.starts_with("security "))
        .collect();
    assert_eq!(
        security,
        [
            "security delete-generic-password -s dev.overcoil.secret-slots",
            "security delete-generic-password -s dev.overcoil.secret-slots",
            "security delete-generic-password -s dev.overcoil.secret-slots",
            "security delete-generic-password -s dev.overcoil.policy-chain",
            "security delete-generic-password -s dev.overcoil.policy-chain",
            "security delete-generic-password -s dev.overcoil.policy-chain",
        ]
    );
    assert_eq!(world.keychain_count("dev.overcoil.secret-slots"), 0);
    assert_eq!(world.keychain_count("dev.overcoil.policy-chain"), 0);
    let first_defaults = calls
        .iter()
        .position(|call| call.starts_with("defaults "))
        .unwrap();
    assert!(first_security < first_defaults, "{calls:?}");

    assert!(!support.exists());
    assert!(!logs.exists());
    for folder in &ours {
        assert!(!folder.exists(), "{}", folder.display());
    }
    assert!(other.join("data").is_file());
    for (path, text) in &kept {
        assert_eq!(
            fs::read_to_string(path).unwrap(),
            *text,
            "{}",
            path.display()
        );
    }
    let out = stdout(&output);
    assert!(
        out.starts_with(
            "found no installed Overcoil, so this removes the data an earlier uninstall kept\n"
        ),
        "{out}"
    );
    assert!(
        out.contains("removed the privacy records macOS kept for 2 commands\u{2019} bundles\n"),
        "{out}"
    );
    assert!(
        out.contains("removed 2 secret slot items from the login keychain\n"),
        "{out}"
    );
    assert!(
        out.contains("removed 2 policy chain items from the login keychain\n"),
        "{out}"
    );
    assert!(
        out.contains(&format!("removed {}: the store", support.display())),
        "{out}"
    );
    assert!(
        out.contains(&format!("removed {}: the runtime log", logs.display())),
        "{out}"
    );
    for id in ["dev.overcoil.app", "dev.overcoil.runtime"] {
        assert!(
            out.contains(&format!("removed the defaults domain {id}: ")),
            "{out}"
        );
    }
    assert!(out.contains("--remove-data never removes"), "{out}");
    assert!(out.contains(NOTIFICATIONS), "{out}");
    // The security tool's own output, which names the items, is never shown.
    assert!(
        !out.contains("fake-slot") && !stderr(&output).contains("fake-slot"),
        "{out}"
    );

    // Run again, it finds nothing left and says so.
    let output = world.uninstall(&["--remove-data"]);
    assert_eq!(output.status.code(), Some(0), "{}", stderr(&output));
    let out = stdout(&output);
    assert!(out.contains("found no support directory"), "{out}");
    assert!(
        out.contains("removed 0 secret slot items from the login keychain\n"),
        "{out}"
    );
}

#[test]
fn without_the_app_remove_data_names_the_records_it_could_not_remove_and_goes_on() {
    let mut world = World::new();
    let support = world.home.join("Library/Application Support/Overcoil");
    let bundles = command_bundles(&support);
    world.keychain_holds("dev.overcoil.policy-chain", 1);
    world.set(
        "FAKE_TCCUTIL_FAILS_FOR",
        &format!("dev.overcoil.run.{}", BUNDLE_IDS[0]),
    );
    let output = world.uninstall(&["--remove-data"]);
    assert_eq!(output.status.code(), Some(0), "{}", stderr(&output));
    let out = stdout(&output);
    assert!(
        out.contains(&format!(
            "the privacy records macOS keeps for {} couldn\u{2019}t be removed (tccutil did not reset them); remove them in System Settings, Privacy & Security\n",
            bundles[0].display()
        )),
        "{out}"
    );
    assert!(
        out.contains("removed the privacy records macOS kept for 1 command\u{2019}s bundle\n"),
        "{out}"
    );
    // The bundle is registered no more even though its reset failed.
    assert!(
        world
            .calls()
            .contains(&format!("lsregister -u {}", bundles[0].display()))
    );
    assert!(
        out.contains("removed 1 policy chain item from the login keychain\n"),
        "{out}"
    );
    assert!(!support.exists());
}

#[test]
fn without_the_app_remove_data_removes_nothing_while_overcoil_runs_or_a_keychain_item_stays() {
    for running in ["FAKE_RUNTIME_RUNNING", "FAKE_APP_OPEN"] {
        let mut world = World::new();
        let (support, _) = data(&world);
        world.keychain_holds("dev.overcoil.policy-chain", 2);
        world.set(running, "1");
        let output = world.uninstall(&["--remove-data"]);
        assert_eq!(output.status.code(), Some(1), "{running}");
        assert!(
            stderr(&output).contains("still running, so nothing was removed"),
            "{}",
            stderr(&output)
        );
        assert!(support.join("store/overcoil.db").is_file());
        assert_eq!(world.keychain_count("dev.overcoil.policy-chain"), 2);
        assert!(
            !world
                .calls()
                .iter()
                .any(|call| call.starts_with("security ")
                    || call.starts_with("tccutil ")
                    || call.starts_with("defaults ")),
            "{:?}",
            world.calls()
        );
    }

    // An item that can't be deleted stops the removal: the items before it stay deleted, and
    // nothing else is removed.
    let mut world = World::new();
    let (support, _) = data(&world);
    let (ours, _) = app_folders(&world);
    world.keychain_holds("dev.overcoil.secret-slots", 1);
    world.keychain_holds("dev.overcoil.policy-chain", 2);
    world.set("FAKE_SECURITY_FAILS_FOR", "dev.overcoil.policy-chain");
    world.set("FAKE_DEFAULTS_DOMAINS", "dev.overcoil.app");
    let output = world.uninstall(&["--remove-data"]);
    assert_eq!(output.status.code(), Some(1));
    let err = stderr(&output);
    assert!(
        err.contains(
            "could not delete a keychain item under dev.overcoil.policy-chain (status 51)"
        ),
        "{err}"
    );
    assert!(
        err.contains("so the support directory was not removed"),
        "{err}"
    );
    assert!(
        stdout(&output).contains("removed 1 secret slot item from the login keychain\n"),
        "{}",
        stdout(&output)
    );
    assert_eq!(world.keychain_count("dev.overcoil.secret-slots"), 0);
    assert_eq!(world.keychain_count("dev.overcoil.policy-chain"), 2);
    assert!(support.join("store/overcoil.db").is_file());
    assert!(defaults_calls(&world).is_empty(), "{:?}", world.calls());
    for folder in &ours {
        assert!(folder.join("data").is_file(), "{}", folder.display());
    }
}

#[test]
fn without_remove_data_or_beside_an_installed_copy_a_missing_app_removes_nothing() {
    // Nothing installed and no --remove-data: the refusal names the option that removes what
    // an earlier uninstall kept.
    let world = World::new();
    let (support, _) = data(&world);
    let output = world.uninstall(&[]);
    assert_eq!(output.status.code(), Some(1));
    assert!(
        stderr(&output).contains(
            "pass --app with its location, or --remove-data to remove the data an earlier uninstall kept"
        ),
        "{}",
        stderr(&output)
    );
    assert!(support.join("store/overcoil.db").is_file());

    // --app naming a missing copy while one is installed: the data belongs to that one, so
    // nothing is removed and no keychain item is touched.
    let world = World::new();
    assert_eq!(world.install(&[]).status.code(), Some(0));
    fs::write(&world.log, "").unwrap();
    let (support, _) = data(&world);
    world.keychain_holds("dev.overcoil.policy-chain", 2);
    let missing = world.dir.join("Elsewhere/Overcoil.app");
    let output = world.uninstall(&["--remove-data", "--app", missing.to_str().unwrap()]);
    assert_eq!(output.status.code(), Some(1));
    let err = stderr(&output);
    assert!(err.contains("pass --app with its location"), "{err}");
    assert!(!err.contains("--remove-data to remove"), "{err}");
    assert!(support.join("store/overcoil.db").is_file());
    assert!(world.installed().is_dir());
    assert_eq!(world.keychain_count("dev.overcoil.policy-chain"), 2);
    assert!(
        !world
            .calls()
            .iter()
            .any(|call| call.starts_with("security ") || call.starts_with("pgrep ")),
        "{:?}",
        world.calls()
    );
}

#[test]
fn no_line_the_scripts_write_is_escaped_for_html() {
    assert_eq!(html_entity("System Settings > Notifications"), None);
    assert_eq!(html_entity("Privacy & Security; then"), None);
    assert_eq!(html_entity("a &gt; b"), Some("&gt;".to_owned()));
    assert_eq!(html_entity("&lt;run id&gt;"), Some("&lt;".to_owned()));
    assert_eq!(html_entity("&#62; and &#x3E;"), Some("&#62;".to_owned()));
    // Every script run here is checked by `World::run`; these are the lines with the characters
    // HTML escapes, written as they are.
    let mut world = World::new();
    assert_eq!(world.install(&[]).status.code(), Some(0));
    world.set("FAKE_APP_OPEN", "1");
    let output = world.uninstall(&[]);
    assert!(stderr(&output).contains("menu bar item's \u{22ef} menu"));
    let world = World::new();
    assert_eq!(world.install(&[]).status.code(), Some(0));
    let output = world.uninstall(&["--remove-data"]);
    assert!(stdout(&output).contains("System Settings > Notifications"));
}

#[test]
fn an_update_drains_stops_swaps_starts_and_confirms_the_new_runtime() {
    let world = World::new();
    world.installed_earlier();
    let output = world.update(&["--wait", "45"]);
    assert_eq!(output.status.code(), Some(0), "{}", stderr(&output));
    assert_eq!(world.installed_marker(), "new");
    assert_eq!(
        world.applications(),
        ["Overcoil.app"],
        "nothing is left aside"
    );
    // The link points into the same path, so it follows the swap.
    assert_eq!(
        fs::read_link(world.link()).unwrap(),
        world.installed().join("Contents/Helpers/overcoil")
    );
    // The new bundle drains and waits from where it is staged, and claims the background item
    // and confirms from its place.
    assert_eq!(
        world.steps(),
        [
            ".Overcoil.app.updating new --drain-for-update --wait 45",
            ".Overcoil.app.updating new --await-runtime-stop --wait 30",
            "Overcoil.app new --claim-background",
            "Overcoil.app new --await-runtime --wait 60",
        ]
    );
    // The stopped runtime's process was gone at the first look, and launchd spawned the helper
    // at the first request, so the update waited for nothing more before it gave the runtime
    // the whole bound to answer.
    assert_eq!(
        world.launchctl(),
        [
            "launchctl kill SIGTERM gui/<uid>/dev.overcoil.runtime",
            "launchctl print gui/<uid>/dev.overcoil.runtime",
            "launchctl kickstart gui/<uid>/dev.overcoil.runtime",
            "launchctl print gui/<uid>/dev.overcoil.runtime",
        ]
    );
    assert!(
        !world
            .calls_without_timers()
            .iter()
            .any(|call| call.starts_with("sleep"))
    );
    // The new bundle was checked as an installation checks it, before and after the copy.
    let calls = world.calls();
    assert_eq!(
        calls
            .iter()
            .filter(|call| call.starts_with("codesign --verify --deep --strict"))
            .count(),
        2
    );
    assert!(
        calls
            .iter()
            .any(|call| call.starts_with("xattr -r -l ") && call.ends_with("release/Overcoil.app"))
    );
    assert!(stdout(&output).contains("updated "), "{}", stdout(&output));
    // The person quit the app only for the update, so it opens again, last.
    assert_eq!(
        calls.last().unwrap(),
        &format!("open -g {}", world.installed().display())
    );

    // Without --wait the drain uses the script's bound.
    let world = World::new();
    world.installed_earlier();
    assert_eq!(world.update(&[]).status.code(), Some(0));
    assert_eq!(
        world.steps()[0],
        ".Overcoil.app.updating new --drain-for-update --wait 120"
    );
}

#[test]
fn nothing_changes_when_the_runtime_is_not_drained_or_does_not_stop() {
    for (name, value, says) in [
        ("FAKE_DRAIN_EXIT", "1", "was not drained"),
        ("FAKE_STOP_FAILS_IN", ".updating.", "did not stop"),
    ] {
        let mut world = World::new();
        world.installed_earlier();
        world.set(name, value);
        let output = world.update(&[]);
        assert_eq!(output.status.code(), Some(1), "{name}");
        assert!(
            stderr(&output).contains(says),
            "{name}: {}",
            stderr(&output)
        );
        assert_eq!(world.installed_marker(), "old", "{name}");
        assert_eq!(world.applications(), ["Overcoil.app"], "{name}");
        assert!(
            !world
                .launchctl()
                .iter()
                .any(|call| call.starts_with("launchctl kickstart")),
            "{name}: nothing is started"
        );
    }
}

#[test]
fn a_bundle_that_fails_a_check_or_a_missing_or_open_app_is_not_updated() {
    let cases: &[(&str, &str, &str)] = &[
        ("FAKE_BROKEN", "1", "does not verify"),
        (
            "FAKE_OTHER_TEAM_AT",
            "Helpers/overcoil",
            "is not signed by team",
        ),
        (
            "FAKE_DEFAULT_REQUIREMENT",
            "1",
            "lacks the explicit designated requirement",
        ),
        // The installed app's team is the one the new bundle must carry, whatever the release
        // folder's signing-team says.
        (
            "FAKE_INSTALLED_TEAM",
            "YYYYY11111",
            "is not signed by team YYYYY11111",
        ),
        (
            "FAKE_REQUIREMENT_UNMET",
            "1",
            "does not satisfy the designated requirement of the installed",
        ),
        // Open with only its menu bar item, the app has no window to close: the refusal says
        // where Quit is.
        ("FAKE_APP_OPEN", "1", "quit it with Quit Overcoil"),
        ("FAKE_APP_OPEN", "1", "in the menu bar item's"),
        ("FAKE_UNAME", "Linux", "only on macOS"),
    ];
    for (name, value, says) in cases {
        let mut world = World::new();
        world.installed_earlier();
        world.set(name, value);
        let output = world.update(&[]);
        assert_eq!(output.status.code(), Some(1), "{name}");
        assert!(
            stderr(&output).contains(says),
            "{name}: {}",
            stderr(&output)
        );
        assert_eq!(world.installed_marker(), "old", "{name}");
        assert_eq!(world.applications(), ["Overcoil.app"], "{name}");
        assert!(
            world.steps().is_empty(),
            "{name}: the runtime is not drained"
        );
        assert!(world.launchctl().is_empty(), "{name}");
    }

    let world = World::new();
    let output = world.update(&[]);
    assert_eq!(output.status.code(), Some(1));
    assert!(stderr(&output).contains("install it with install.sh"));
    assert!(world.applications().is_empty());

    for bad in [
        &["--wait", "3601"][..],
        &["--wait", "-1"][..],
        &["--wait", "soon"][..],
        &["--wait"][..],
        &["--no-link"][..],
    ] {
        assert_eq!(World::new().update(bad).status.code(), Some(2), "{bad:?}");
    }
}

#[test]
fn a_bundle_that_mixes_releases_is_not_updated() {
    for (name, mix, says) in mixed_bundles() {
        let mut world = World::new();
        world.installed_earlier();
        mix(&mut world);
        let output = world.update(&[]);
        assert_eq!(output.status.code(), Some(1), "{name}");
        assert!(
            stderr(&output).contains(says),
            "{name}: {}",
            stderr(&output)
        );
        assert_eq!(world.installed_marker(), "old", "{name}");
        assert_eq!(world.applications(), ["Overcoil.app"], "{name}");
        assert!(
            world.steps().is_empty(),
            "{name}: the runtime is not drained"
        );
        assert!(world.launchctl().is_empty(), "{name}");
    }
}

#[test]
fn a_quarantined_bundle_gatekeeper_rejects_is_not_updated_to_and_nothing_starts() {
    let mut world = World::new();
    world.installed_earlier();
    world.set("FAKE_QUARANTINE", "1");
    world.set("FAKE_GATEKEEPER_REJECTS", "1");
    let output = world.update(&[]);
    refused_by_gatekeeper_with_nothing_started("update", &world, &output);
    assert_eq!(world.installed_marker(), "old");
    assert_eq!(world.applications(), ["Overcoil.app"]);
    assert!(world.launchctl().is_empty());
}

/// The update trusts the installed app, not the release folder: its team is read from the
/// installed copy before anything else, the release's signing-team is not needed, and the new
/// bundle is checked against the installed app's designated requirement.
#[test]
fn an_update_takes_the_team_and_the_requirement_from_the_installed_app() {
    let mut world = World::new();
    world.installed_earlier();
    fs::remove_file(world.release.join("signing-team")).unwrap();
    world.set("FAKE_QUARANTINE", "1");
    let output = world.update(&[]);
    assert_eq!(output.status.code(), Some(0), "{}", stderr(&output));
    assert_eq!(world.installed_marker(), "new");
    let calls = world.calls();
    let installed = world.installed().display().to_string();
    let release = world.release.join("Overcoil.app").display().to_string();
    let team_read = calls
        .iter()
        .position(|call| *call == format!("codesign -d --verbose=2 {installed}"))
        .unwrap();
    let assessed = calls
        .iter()
        .position(|call| *call == format!("spctl --assess --type execute {release}"))
        .unwrap();
    assert!(team_read < assessed, "{calls:?}");
    let required = calls
        .iter()
        .position(|call| {
            call.starts_with(
                "codesign --verify --strict --test-requirement =identifier \"dev.overcoil.app\" ",
            ) && call.ends_with(&release)
        })
        .unwrap();
    assert!(
        calls[..required]
            .iter()
            .any(|call| *call == format!("codesign -d -r- {installed}")),
        "{calls:?}"
    );
    // The requirement is checked before anything is drained.
    let drained = calls
        .iter()
        .position(|call| call.contains("--drain-for-update"))
        .unwrap();
    assert!(required < drained, "{calls:?}");
}

#[test]
fn an_update_to_the_installed_version_is_refused_with_nothing_changed() {
    // The same release installed: the new runtime could not be told from the previous one.
    let world = World::new();
    assert_eq!(world.install(&[]).status.code(), Some(0));
    fs::write(world.installed().join("Contents/marker"), "old").unwrap();
    fs::write(&world.log, "").unwrap();
    let output = world.update(&[]);
    assert_eq!(output.status.code(), Some(1), "{}", stderr(&output));
    assert!(
        stderr(&output).contains(&format!(
            "already version {VERSION}, the version this release carries; to install it again, run uninstall.sh and then install.sh"
        )),
        "{}",
        stderr(&output)
    );
    assert_eq!(world.installed_marker(), "old");
    assert_eq!(world.applications(), ["Overcoil.app"], "nothing is copied");
    let calls = world.calls();
    assert!(!calls.iter().any(|call| call.starts_with("ditto ")));
    assert!(world.steps().is_empty(), "the runtime is not drained");
    assert!(world.launchctl().is_empty());
    // The installed version is read from the installed bundle's own property list.
    assert!(
        calls.iter().any(|call| call.starts_with("plutil ")
            && call.ends_with("Applications/Overcoil.app/Contents/Info.plist")),
        "{calls:?}"
    );

    // An installation whose version can't be read is refused too, rather than updated blind.
    let world = World::new();
    world.installed_earlier();
    fs::remove_file(world.installed().join("Contents/Info.plist")).unwrap();
    let output = world.update(&[]);
    assert_eq!(output.status.code(), Some(1));
    assert!(
        stderr(&output).contains("names no version in its Info.plist, so an update could not tell its runtime from the new one"),
        "{}",
        stderr(&output)
    );
    assert_eq!(world.installed_marker(), "old");
    assert!(world.steps().is_empty());
}

#[test]
fn without_a_launchd_job_the_update_ends_with_the_new_bundle_in_place() {
    let mut world = World::new();
    world.installed_earlier();
    world.set("FAKE_KICKSTART_EXIT", "113");
    let output = world.update(&[]);
    assert_eq!(output.status.code(), Some(0), "{}", stderr(&output));
    assert_eq!(world.installed_marker(), "new");
    assert_eq!(world.applications(), ["Overcoil.app"]);
    assert!(
        stdout(&output).contains("when you open Overcoil"),
        "{}",
        stdout(&output)
    );
    assert!(
        !world
            .steps()
            .iter()
            .any(|step| step.contains("--await-runtime --")),
        "no runtime is awaited"
    );
}

#[test]
fn a_new_runtime_that_answers_only_when_started_again_is_kept() {
    let mut world = World::new();
    world.installed_earlier();
    let store = world.store();
    world.set("FAKE_ANSWERS_FROM_START", "2");
    let output = world.update(&[]);
    assert_eq!(output.status.code(), Some(0), "{}", stderr(&output));
    assert_eq!(world.installed_marker(), "new");
    assert_eq!(
        world.applications(),
        ["Overcoil.app"],
        "nothing is left aside"
    );
    assert_eq!(
        world.steps(),
        [
            ".Overcoil.app.updating new --drain-for-update --wait 120",
            ".Overcoil.app.updating new --await-runtime-stop --wait 30",
            "Overcoil.app new --claim-background",
            "Overcoil.app new --await-runtime --wait 60",
            "Overcoil.app new --await-runtime --wait 30",
        ]
    );
    assert_eq!(
        world.launchctl(),
        [
            "launchctl kill SIGTERM gui/<uid>/dev.overcoil.runtime",
            "launchctl print gui/<uid>/dev.overcoil.runtime",
            "launchctl kickstart gui/<uid>/dev.overcoil.runtime",
            "launchctl print gui/<uid>/dev.overcoil.runtime",
            "launchctl kickstart gui/<uid>/dev.overcoil.runtime",
            "launchctl print gui/<uid>/dev.overcoil.runtime",
        ]
    );
    assert!(
        stderr(&output).contains("asking launchd to start it once more"),
        "{}",
        stderr(&output)
    );
    assert!(stdout(&output).contains("updated "), "{}", stdout(&output));
    assert!(
        !stderr(&output).contains("rolling back"),
        "{}",
        stderr(&output)
    );
    assert_eq!(
        fs::read_to_string(store.join("overcoil.db")).unwrap(),
        "earlier"
    );
}

const KILL: &str = "launchctl kill SIGTERM gui/<uid>/dev.overcoil.runtime";
const START: &str = "launchctl kickstart gui/<uid>/dev.overcoil.runtime";

/// What one start the update makes looks like when launchd spawns nothing for any request: three
/// requests, each followed by five seconds of looking for a process.
fn start_without_a_process() -> Vec<&'static str> {
    let mut calls = Vec::new();
    for _ in 0..3 {
        calls.push(START);
        calls.extend(["sleep 1"; 5]);
    }
    calls
}

#[test]
fn a_start_launchd_accepts_without_a_process_is_asked_again_within_seconds() {
    // launchd accepts the first request and spawns nothing, and the second starts the helper.
    let mut world = World::new();
    world.installed_earlier();
    world.set("FAKE_SPAWNS_FROM_START", "2");
    let output = world.update(&[]);
    assert_eq!(output.status.code(), Some(0), "{}", stderr(&output));
    assert_eq!(world.installed_marker(), "new");
    assert_eq!(world.applications(), ["Overcoil.app"]);
    // Five seconds without a process, not the minute the runtime gets to answer, then the
    // runtime gets that whole minute once its process runs.
    let mut expected = vec![
        KILL,
        ".Overcoil.app.updating new --await-runtime-stop --wait 30",
        START,
    ];
    expected.extend(["sleep 1"; 5]);
    expected.extend([START, "Overcoil.app new --await-runtime --wait 60"]);
    assert_eq!(world.starts_and_waits(), expected);
    assert!(
        stderr(&output)
            .contains("no process runs for the runtime yet; asking launchd to start it again"),
        "{}",
        stderr(&output)
    );
    assert!(
        !stderr(&output).contains("once more"),
        "{}",
        stderr(&output)
    );
    assert!(stdout(&output).contains("updated "), "{}", stdout(&output));
}

#[test]
fn a_runtime_launchd_never_spawns_is_asked_for_three_times_a_start_and_rolled_back_as_before() {
    let mut world = World::new();
    world.installed_earlier();
    let store = world.store();
    world.set("FAKE_SPAWNS_FROM_START", "1000");
    let output = world.update(&[]);
    assert_eq!(output.status.code(), Some(1));
    // launchd started nothing, which the update says as it is, pointing at the installed copy,
    // whose opening takes the background item back; no runtime failed to answer.
    let said = stderr(&output);
    for line in [
        "update: launchd started no process for the runtime; asking it to start the runtime once more",
        "update: launchd started no process for the new runtime; rolling back to the previous version",
        &format!(
            "update: the update was rolled back, but launchd started no process for the runtime; open {}, which takes its background item back, and launchd starts the runtime",
            world.installed().display()
        ),
    ] {
        assert!(said.contains(line), "{line}: {said}");
    }
    assert!(!said.contains("the new runtime did not answer"), "{said}");
    assert!(!said.contains("no runtime answers"), "{said}");
    assert_eq!(world.installed_marker(), "old");
    assert_eq!(world.applications(), ["Overcoil.app"]);
    // Each start, the rollback's included, is asked for a bounded number of times; the waits for
    // an answer and the rollback around them are those of a runtime that never answers.
    let mut expected = vec![
        KILL,
        ".Overcoil.app.updating new --await-runtime-stop --wait 30",
    ];
    expected.extend(start_without_a_process());
    expected.push("Overcoil.app new --await-runtime --wait 60");
    expected.extend(start_without_a_process());
    expected.extend([
        "Overcoil.app new --await-runtime --wait 30",
        KILL,
        "Overcoil.app new --await-runtime-stop --wait 30",
    ]);
    expected.extend(start_without_a_process());
    expected.push(".Overcoil.app.failed new --await-runtime --any-version --wait 60");
    assert_eq!(world.starts_and_waits(), expected);
    assert_eq!(
        fs::read_to_string(store.join("overcoil.db")).unwrap(),
        "earlier"
    );
}

#[test]
fn the_swap_waits_for_the_stopped_runtimes_process_to_end() {
    // The runtime stops answering as its shutdown begins, and its process ends a moment later.
    // A start asked for in between would reach launchd while it still runs that process, start
    // nothing, and leave nothing to start once it ends, so the update looks at the job until
    // the process is gone, and only then swaps and starts.
    let mut world = World::new();
    world.installed_earlier();
    world.set("FAKE_EXITS_AFTER_LOOKS", "1");
    let output = world.update(&[]);
    assert_eq!(output.status.code(), Some(0), "{}", stderr(&output));
    assert_eq!(world.installed_marker(), "new");
    assert_eq!(world.applications(), ["Overcoil.app"]);
    assert_eq!(
        world.starts_and_waits(),
        [
            KILL,
            ".Overcoil.app.updating new --await-runtime-stop --wait 30",
            "sleep 1",
            START,
            "Overcoil.app new --await-runtime --wait 60",
        ]
    );
    // The bundles were swapped only once launchd ran no process for the helper.
    let calls = world.calls();
    let looks: Vec<usize> = calls
        .iter()
        .enumerate()
        .filter(|(_, call)| call.starts_with("launchctl print "))
        .map(|(at, _)| at)
        .collect();
    let started = calls
        .iter()
        .position(|call| call.starts_with("launchctl kickstart "))
        .unwrap();
    assert_eq!(looks.iter().filter(|&&at| at < started).count(), 2);
    assert!(
        !stderr(&output).contains("launchd"),
        "one request started the new runtime: {}",
        stderr(&output)
    );
    assert!(stdout(&output).contains("updated "), "{}", stdout(&output));
}

#[test]
fn a_stopped_runtime_whose_process_does_not_end_is_not_swapped() {
    let mut world = World::new();
    world.installed_earlier();
    world.set("FAKE_EXITS_AFTER_LOOKS", "1000");
    let output = world.update(&[]);
    assert_eq!(output.status.code(), Some(1));
    assert!(
        stderr(&output).contains(
            "the runtime stopped answering, but its process did not end within 30 s, so nothing was updated"
        ),
        "{}",
        stderr(&output)
    );
    assert_eq!(world.installed_marker(), "old");
    assert_eq!(world.applications(), ["Overcoil.app"]);
    let mut expected = vec![
        KILL,
        ".Overcoil.app.updating new --await-runtime-stop --wait 30",
    ];
    expected.extend(["sleep 1"; 30]);
    assert_eq!(world.starts_and_waits(), expected);
}

#[test]
fn a_rollback_touches_the_store_only_once_the_new_runtimes_process_ended() {
    // The new runtime's process ends two looks after it stops answering: the store its migration
    // changed is restored once it has, and the previous runtime is started after that.
    let mut world = World::new();
    world.installed_earlier();
    let store = world.store();
    world.set("FAKE_AWAIT_EXIT", "1");
    world.set("FAKE_BACKUP_FROM", "7");
    world.set("FAKE_LIVE_VERSION", "8");
    world.set("FAKE_EXITS_AFTER_LOOKS", "0 2");
    let output = world.update(&[]);
    assert_eq!(output.status.code(), Some(1));
    assert!(
        stdout(&output).contains("restored the store from"),
        "{}",
        stdout(&output)
    );
    assert!(
        stderr(&output).contains("previous version's runtime answers"),
        "{}",
        stderr(&output)
    );
    assert_eq!(
        fs::read_to_string(store.join("overcoil.db")).unwrap(),
        "earlier"
    );
    let waits = world.starts_and_waits();
    let stop = waits
        .iter()
        .position(|call| call == "Overcoil.app new --await-runtime-stop --wait 30")
        .unwrap();
    assert_eq!(
        waits[stop..],
        [
            "Overcoil.app new --await-runtime-stop --wait 30",
            "sleep 1",
            "sleep 1",
            START,
            ".Overcoil.app.failed new --await-runtime --any-version --wait 60",
        ]
    );

    // A process that does not end leaves the store as the new runtime left it.
    let mut world = World::new();
    world.installed_earlier();
    let store = world.store();
    world.set("FAKE_AWAIT_EXIT", "1");
    world.set("FAKE_BACKUP_FROM", "7");
    world.set("FAKE_LIVE_VERSION", "8");
    world.set("FAKE_EXITS_AFTER_LOOKS", "0 1000");
    let output = world.update(&[]);
    assert_eq!(output.status.code(), Some(1));
    assert!(
        stderr(&output).contains("the new runtime did not stop, so the store it migrated was left"),
        "{}",
        stderr(&output)
    );
    assert_eq!(
        fs::read_to_string(store.join("overcoil.db")).unwrap(),
        "migrated\n"
    );
    assert_eq!(world.installed_marker(), "old");
}

#[test]
fn a_new_runtime_that_does_not_answer_is_rolled_back() {
    let mut world = World::new();
    world.installed_earlier();
    let store = world.store();
    world.set("FAKE_AWAIT_EXIT", "1");
    let output = world.update(&[]);
    assert_eq!(output.status.code(), Some(1));
    assert!(
        stderr(&output).contains("previous version's runtime answers"),
        "{}",
        stderr(&output)
    );
    assert_eq!(world.installed_marker(), "old");
    assert_eq!(
        world.applications(),
        ["Overcoil.app"],
        "nothing is left aside"
    );
    // The previous bundle, back in place, claims the background item before its start.
    assert_eq!(
        world.steps(),
        [
            ".Overcoil.app.updating new --drain-for-update --wait 120",
            ".Overcoil.app.updating new --await-runtime-stop --wait 30",
            "Overcoil.app new --claim-background",
            "Overcoil.app new --await-runtime --wait 60",
            "Overcoil.app new --await-runtime --wait 30",
            "Overcoil.app new --await-runtime-stop --wait 30",
            "Overcoil.app old --claim-background",
            ".Overcoil.app.failed new --await-runtime --any-version --wait 60",
        ]
    );
    // launchd is asked to start the new runtime twice before the rollback, then the previous.
    assert_eq!(
        world.launchctl(),
        [
            "launchctl kill SIGTERM gui/<uid>/dev.overcoil.runtime",
            "launchctl print gui/<uid>/dev.overcoil.runtime",
            "launchctl kickstart gui/<uid>/dev.overcoil.runtime",
            "launchctl print gui/<uid>/dev.overcoil.runtime",
            "launchctl kickstart gui/<uid>/dev.overcoil.runtime",
            "launchctl print gui/<uid>/dev.overcoil.runtime",
            "launchctl kill SIGTERM gui/<uid>/dev.overcoil.runtime",
            "launchctl print gui/<uid>/dev.overcoil.runtime",
            "launchctl kickstart gui/<uid>/dev.overcoil.runtime",
            "launchctl print gui/<uid>/dev.overcoil.runtime",
        ]
    );
    assert!(
        stderr(&output).contains("asking launchd to start it once more"),
        "{}",
        stderr(&output)
    );
    // No migration ran, so the store is not touched and its version is not even read.
    assert_eq!(
        fs::read_to_string(store.join("overcoil.db")).unwrap(),
        "earlier"
    );
    assert!(!world.calls().iter().any(|call| call.starts_with("sqlite3")));

    // A previous runtime that doesn't answer either is said as it is.
    let mut world = World::new();
    world.installed_earlier();
    world.set("FAKE_AWAIT_EXIT", "1");
    world.set("FAKE_ANY_EXIT", "1");
    let output = world.update(&[]);
    assert_eq!(output.status.code(), Some(1));
    assert!(
        stderr(&output).contains("no runtime answers"),
        "{}",
        stderr(&output)
    );
    assert_eq!(world.installed_marker(), "old");
}

#[test]
fn a_rollback_restores_the_backup_a_migration_took_and_keeps_the_migrated_store() {
    let mut world = World::new();
    world.installed_earlier();
    let store = world.store();
    // A backup from an earlier update stays as it is.
    fs::create_dir_all(store.join("backups")).unwrap();
    fs::write(store.join("backups/overcoil-v6-1000.db"), "older").unwrap();
    world.set("FAKE_AWAIT_EXIT", "1");
    world.set("FAKE_BACKUP_FROM", "7");
    world.set("FAKE_LIVE_VERSION", "8");
    let output = world.update(&[]);
    assert_eq!(output.status.code(), Some(1));
    assert!(
        stdout(&output).contains("restored the store from"),
        "{}",
        stdout(&output)
    );
    assert_eq!(world.installed_marker(), "old");
    assert_eq!(
        fs::read_to_string(store.join("overcoil.db")).unwrap(),
        "earlier"
    );
    assert_eq!(
        fs::metadata(store.join("overcoil.db"))
            .unwrap()
            .permissions()
            .mode()
            & 0o777,
        0o600
    );
    assert!(!store.join("overcoil.db-wal").exists());
    let mut kept: Vec<String> = fs::read_dir(store.join("backups"))
        .unwrap()
        .map(|entry| entry.unwrap().file_name().to_string_lossy().into_owned())
        .collect();
    kept.sort();
    assert_eq!(kept.len(), 4, "{kept:?}");
    assert!(kept[0].starts_with("overcoil-update-failed-"), "{kept:?}");
    let migrated = store.join("backups").join(&kept[0]);
    assert_eq!(fs::read_to_string(&migrated).unwrap(), "migrated\n");
    assert_eq!(
        fs::read_to_string(format!("{}-wal", migrated.display())).unwrap(),
        "wal\n"
    );
    assert_eq!(kept[2], "overcoil-v6-1000.db");
    assert!(kept[3].starts_with("overcoil-v7-"), "{kept:?}");
    assert!(world.calls().iter().any(
        |call| call.starts_with("sqlite3 -readonly ") && call.ends_with("PRAGMA user_version;")
    ));
}

#[test]
fn a_rollback_leaves_the_store_when_the_migration_failed_or_the_runtime_still_answers() {
    // The migration failed and rolled back: the store is at the version the backup holds.
    let mut world = World::new();
    world.installed_earlier();
    let store = world.store();
    world.set("FAKE_AWAIT_EXIT", "1");
    world.set("FAKE_BACKUP_FROM", "7");
    world.set("FAKE_MIGRATION_FAILS", "1");
    world.set("FAKE_LIVE_VERSION", "7");
    assert_eq!(world.update(&[]).status.code(), Some(1));
    assert_eq!(
        fs::read_to_string(store.join("overcoil.db")).unwrap(),
        "earlier"
    );
    assert_eq!(fs::read_dir(store.join("backups")).unwrap().count(), 1);

    // The new runtime would not stop, so its store is not replaced under it.
    let mut world = World::new();
    world.installed_earlier();
    let store = world.store();
    world.set("FAKE_AWAIT_EXIT", "1");
    world.set("FAKE_BACKUP_FROM", "7");
    world.set("FAKE_LIVE_VERSION", "8");
    world.set("FAKE_STOP_FAILS_IN", "Applications/Overcoil.app/");
    let output = world.update(&[]);
    assert_eq!(output.status.code(), Some(1));
    assert!(
        stderr(&output).contains("the new runtime did not stop, so the store it migrated was left"),
        "{}",
        stderr(&output)
    );
    assert_eq!(
        fs::read_to_string(store.join("overcoil.db")).unwrap(),
        "migrated\n"
    );
    assert_eq!(world.installed_marker(), "old");

    // A version the store can't be read at leaves it too.
    let mut world = World::new();
    world.installed_earlier();
    let store = world.store();
    world.set("FAKE_AWAIT_EXIT", "1");
    world.set("FAKE_BACKUP_FROM", "7");
    let output = world.update(&[]);
    assert_eq!(output.status.code(), Some(1));
    assert!(stderr(&output).contains("could not read the store's version"));
    assert_eq!(
        fs::read_to_string(store.join("overcoil.db")).unwrap(),
        "migrated\n"
    );
}

#[test]
fn the_installed_bundle_claims_the_background_item_before_every_start() {
    // A start from the swap and one from the rollback: each is preceded by a claim from the
    // bundle then at the installed path, and the claim runs nothing else.
    let mut world = World::new();
    world.installed_earlier();
    world.set("FAKE_AWAIT_EXIT", "1");
    let output = world.update(&[]);
    assert_eq!(output.status.code(), Some(1));
    let calls = world.calls();
    let claims: Vec<usize> = calls
        .iter()
        .enumerate()
        .filter(|(_, call)| {
            call.starts_with("Overcoil.app ") && call.ends_with(" --claim-background")
        })
        .map(|(at, _)| at)
        .collect();
    assert_eq!(claims.len(), 2, "{calls:?}");
    let first_start = |from: usize| {
        calls[from..]
            .iter()
            .position(|call| call.starts_with("launchctl kickstart "))
            .map(|at| at + from)
            .unwrap()
    };
    // The swap's claim runs from the new bundle in place, not where it was staged, before its
    // first start, and the rollback's from the previous bundle back in place before its start.
    assert!(
        calls[claims[0]].starts_with("Overcoil.app new "),
        "{calls:?}"
    );
    assert!(
        calls[claims[1]].starts_with("Overcoil.app old "),
        "{calls:?}"
    );
    for claim in claims {
        let start = first_start(claim);
        assert!(
            calls[claim + 1..start]
                .iter()
                .all(|call| !call.starts_with("launchctl ")),
            "{calls:?}"
        );
    }
}

#[test]
fn a_claim_that_fails_is_said_and_the_update_goes_on() {
    let mut world = World::new();
    world.installed_earlier();
    world.set("FAKE_CLAIM_EXIT", "1");
    let output = world.update(&[]);
    assert_eq!(output.status.code(), Some(0), "{}", stderr(&output));
    assert_eq!(world.installed_marker(), "new");
    assert!(
        stderr(&output).contains(&format!(
            "update: the background item may still name another copy of Overcoil; if the runtime does not start, open {}",
            world.installed().display()
        )),
        "{}",
        stderr(&output)
    );
    assert!(stdout(&output).contains("updated "), "{}", stdout(&output));
}

#[test]
fn a_rollback_to_a_version_without_the_claim_starts_without_it() {
    // The last version without the step would open its window for an option it does not know,
    // so the rollback starts its runtime from the item the swap's claim pointed at this path.
    for (previous, claims) in [("0.8.1", false), ("0.8.0", false), ("0.8.2", true)] {
        let mut world = World::new();
        world.installed_earlier();
        world.set_installed_plist(&plist(previous, false));
        world.set("FAKE_AWAIT_EXIT", "1");
        let output = world.update(&[]);
        assert_eq!(output.status.code(), Some(1), "{previous}");
        assert_eq!(world.installed_marker(), "old", "{previous}");
        let steps = world.steps();
        assert!(
            steps.contains(&"Overcoil.app new --claim-background".to_owned()),
            "{previous}: {steps:?}"
        );
        assert_eq!(
            steps.contains(&"Overcoil.app old --claim-background".to_owned()),
            claims,
            "{previous}: {steps:?}"
        );
    }
}

/// What an update says once it restarted the notification service.
const RESTARTED: &str =
    "restarted macOS\u{2019}s notification service so notifications show the current icon\n";

/// What an update or an installation says when lsregister exits with `status` while registering
/// the installed app at `app`: 127 is the status a shell gives a command it does not find.
fn not_registered(script: &str, status: &str, app: &Path) -> String {
    let app = app.display();
    if status == "127" {
        format!(
            "{script}: this Mac has no lsregister, so {app} was not registered with Launch Services, and the Dock, Finder and notifications may still show an earlier icon"
        )
    } else {
        format!(
            "{script}: Launch Services refused to register {app}, so the Dock, Finder and notifications may still show an earlier icon"
        )
    }
}

/// Asserts that each registration came once the bundle marked by its place in `markers` was in
/// place and before the claim and the start that follow it, and that nothing started a runtime
/// from a bundle not yet registered.
fn registers_before_each_start(world: &World, markers: &[&str]) {
    let calls = world.calls_without_timers();
    let registrations: Vec<usize> = calls
        .iter()
        .enumerate()
        .filter(|(_, call)| call.starts_with("lsregister -f "))
        .map(|(at, _)| at)
        .collect();
    assert_eq!(registrations.len(), markers.len(), "{calls:?}");
    assert_eq!(world.registered(), vec![REGISTERED; markers.len()]);
    for (at, marker) in registrations.iter().zip(markers) {
        // The claim names the bundle in place by its marker, and comes before the start.
        assert_eq!(
            calls[at + 1..]
                .iter()
                .find(|call| call.starts_with("Overcoil.app ")
                    || call.starts_with("launchctl kickstart ")),
            Some(&format!("Overcoil.app {marker} --claim-background")),
            "{calls:?}"
        );
        // The runtime before was asked to stop, and nothing was started since.
        let before = calls[..*at].iter().rfind(|call| {
            call.starts_with("launchctl kill ") || call.starts_with("launchctl kickstart ")
        });
        assert!(
            before.is_some_and(|call| call.starts_with("launchctl kill ")),
            "{calls:?}"
        );
    }
}

/// Asserts that the notification service was restarted exactly once, after the new bundle's
/// registration and before its claim, with nothing but looks at the service between them, so
/// before any start: a helper that runs while the service restarts can't post until it starts
/// again. Answers how many looks came after the restart.
fn restarts_the_service_before_any_start(world: &World) -> usize {
    assert_eq!(world.killed(), ["killall usernoted"]);
    let calls = world.calls_without_timers();
    let steps: Vec<&str> = calls
        .iter()
        .map(String::as_str)
        .skip_while(|call| !call.starts_with("lsregister -f "))
        .take_while(|call| !call.ends_with(" --claim-background"))
        .collect();
    let is_look = |call: &&str| call.starts_with("pgrep -x -U ") && call.ends_with(" usernoted");
    assert!(steps.len() > 2 && is_look(&steps[1]), "{calls:?}");
    assert_eq!(steps[2], "killall usernoted", "{calls:?}");
    let after = &steps[3..];
    assert!(
        after
            .iter()
            .all(|call| is_look(call) || *call == "sleep 0.1"),
        "{calls:?}"
    );
    after.iter().filter(|call| is_look(call)).count()
}

#[test]
fn the_new_runtime_starts_only_once_the_notification_service_that_ran_before_ended() {
    // Gone at the first look, and only at the fourth: the claim and the start follow the look
    // that no longer finds it, though a new service runs by then.
    for (still_runs, looks) in [("0", 1), ("3", 4)] {
        let mut world = World::new();
        world.installed_earlier();
        world.set("FAKE_SERVICE_LOOKS", still_runs);
        let output = world.update(&[]);
        assert_eq!(output.status.code(), Some(0), "{}", stderr(&output));
        assert_eq!(
            restarts_the_service_before_any_start(&world),
            looks,
            "{still_runs}: {:?}",
            world.calls()
        );
        assert!(stdout(&output).contains(RESTARTED), "{}", stdout(&output));
    }
}

#[test]
fn a_notification_service_that_does_not_end_is_said_and_the_runtime_starts() {
    let mut world = World::new();
    world.installed_earlier();
    world.set("FAKE_SERVICE_LOOKS", "1000");
    let output = world.update(&[]);
    assert_eq!(output.status.code(), Some(0), "{}", stderr(&output));
    assert_eq!(world.installed_marker(), "new");
    // The look right after the restart and one after each of the fifty waits, and no more.
    assert_eq!(restarts_the_service_before_any_start(&world), 51);
    registers_before_each_start(&world, &["new"]);
    assert_eq!(
        stderr(&output)
            .matches("update: macOS\u{2019}s notification service was asked to restart but has not ended yet, so Overcoil may post no notifications until its runtime starts again\n")
            .count(),
        1,
        "{}",
        stderr(&output)
    );
    assert!(!stdout(&output).contains(RESTARTED), "{}", stdout(&output));
    assert!(stdout(&output).contains("updated "), "{}", stdout(&output));
}

#[test]
fn a_restart_that_fails_or_finds_no_service_waits_for_none() {
    // Whether no service ran, or the restart of one that runs failed, nothing is looked for after.
    for (exit, service) in [("0", None), ("1", Some("1000"))] {
        let mut world = World::new();
        world.installed_earlier();
        world.set("FAKE_KILLALL_EXIT", exit);
        if let Some(looks) = service {
            world.set("FAKE_SERVICE_LOOKS", looks);
        }
        let output = world.update(&[]);
        assert_eq!(output.status.code(), Some(0), "{}", stderr(&output));
        assert_eq!(restarts_the_service_before_any_start(&world), 0, "{exit}");
        assert!(!stderr(&output).contains("has not ended yet"), "{exit}");
    }
}

#[test]
fn an_update_registers_and_restarts_the_service_before_the_new_runtime_starts() {
    // Answering at the first start and only at the second: either way the bundle is registered
    // and the notification service restarted once, before the first.
    for answers_from in ["1", "2"] {
        let mut world = World::new();
        world.installed_earlier();
        world.set("FAKE_ANSWERS_FROM_START", answers_from);
        let output = world.update(&[]);
        assert_eq!(output.status.code(), Some(0), "{}", stderr(&output));
        registers_before_each_start(&world, &["new"]);
        let calls = world.calls_without_timers();
        let confirmed = calls
            .iter()
            .rposition(|call| call.starts_with("Overcoil.app new --await-runtime --wait "))
            .unwrap();
        restarts_the_service_before_any_start(&world);
        // Once the runtime answers, only the app opens again.
        assert_eq!(
            calls[confirmed + 1..],
            [format!("open -g {}", world.installed().display())],
            "{answers_from}"
        );
        let app = world.installed();
        let app = app.display();
        assert!(
            stdout(&output).contains(&format!(
                "registered {app} and its runtime helper with Launch Services, which the Dock, Finder and notifications take their icon from\n{RESTARTED}"
            )),
            "{answers_from}: {}",
            stdout(&output)
        );
        assert!(
            stdout(&output).ends_with(&format!("updated {app}\n")),
            "{answers_from}: {}",
            stdout(&output)
        );
        assert!(
            !stderr(&output).contains("Launch Services"),
            "{answers_from}: {}",
            stderr(&output)
        );
    }
}

#[test]
fn a_rollback_registers_the_previous_app_before_its_runtime_starts() {
    // The registration succeeds, fails, or never ends: each time both bundles are registered
    // before their runtime starts, and the rollback goes on. The notification service restarts
    // only for the new bundle, once it is registered.
    for (name, value, says) in [
        ("FAKE_LSREGISTER_EXIT", "0", None),
        (
            "FAKE_LSREGISTER_EXIT",
            "1",
            Some("Launch Services refused to register "),
        ),
        (
            "FAKE_LSREGISTER_HANGS",
            "1",
            Some("Launch Services did not register "),
        ),
    ] {
        let mut world = World::new();
        world.installed_earlier();
        world.set("FAKE_AWAIT_EXIT", "1");
        world.set(name, value);
        let output = world.update(&[]);
        assert_eq!(output.status.code(), Some(1), "{name}");
        assert_eq!(world.installed_marker(), "old", "{name}");
        assert_eq!(world.applications(), ["Overcoil.app"], "{name}");
        registers_before_each_start(&world, &["new", "old"]);
        assert!(
            stderr(&output).contains("previous version's runtime answers"),
            "{name}: {}",
            stderr(&output)
        );
        assert_eq!(
            stderr(&output)
                .matches(says.unwrap_or("Launch Services"))
                .count(),
            if says.is_some() { 2 } else { 0 },
            "{name}: {}",
            stderr(&output)
        );
        if says.is_none() {
            restarts_the_service_before_any_start(&world);
        } else {
            assert!(world.killed().is_empty(), "{name}: {:?}", world.calls());
        }
    }
}

#[test]
fn a_registration_that_fails_or_finds_no_lsregister_is_said_and_the_update_succeeds() {
    for status in ["1", "127"] {
        let mut world = World::new();
        world.installed_earlier();
        world.set("FAKE_LSREGISTER_EXIT", status);
        let output = world.update(&[]);
        assert_eq!(
            output.status.code(),
            Some(0),
            "{status}: {}",
            stderr(&output)
        );
        assert_eq!(world.installed_marker(), "new", "{status}");
        assert_eq!(world.applications(), ["Overcoil.app"], "{status}");
        registers_before_each_start(&world, &["new"]);
        let says = not_registered("update", status, &world.installed());
        assert!(
            stderr(&output).contains(&says),
            "{status}: {}",
            stderr(&output)
        );
        assert!(
            stdout(&output).contains("updated "),
            "{status}: {}",
            stdout(&output)
        );
        assert!(
            !stdout(&output).contains("registered "),
            "{status}: {}",
            stdout(&output)
        );
        // An icon Launch Services was not given is not worth restarting the service for.
        assert!(world.killed().is_empty(), "{status}: {:?}", world.calls());
        assert!(
            !stdout(&output).contains("notification service"),
            "{status}: {}",
            stdout(&output)
        );
    }

    // Where neither PATH nor Launch Services' folder holds lsregister, as on Linux, the update
    // says so the same way. On macOS that folder holds the real tool, which no test runs.
    if cfg!(not(target_os = "macos")) {
        let world = World::new();
        world.installed_earlier();
        fs::remove_file(world.fakes.join("lsregister")).unwrap();
        let output = world.update(&[]);
        assert_eq!(output.status.code(), Some(0), "{}", stderr(&output));
        let says = not_registered("update", "127", &world.installed());
        assert!(stderr(&output).contains(&says), "{}", stderr(&output));
        assert!(world.killed().is_empty(), "{:?}", world.calls());
    }
}

/// A bounded step awaits its timer's end, so once `run_bounded` returns, nothing it started still
/// runs. Each call here bounds a command that ends at once, so the timer is stopped while it may
/// still be starting. The calls run in a process group of their own, which is empty once they have
/// ended.
#[test]
fn a_bounded_step_leaves_no_process_running_once_it_returns() {
    let (status, left) = bounded_calls(
        "source \"$1\"; for ((i = 0; i < 40; i++)); do run_bounded 30 true || exit; done",
        &[],
    );
    assert!(status.success(), "{status}");
    assert!(!left, "a process of the bounded calls still runs");
}

/// Bash runs a trap only between two commands, so a stop that comes just before a `wait` blocks
/// is seen when that wait ends, and a timer stopped that way ran its whole bound for a command
/// that had ended at once. So a bounded step sets no trap and stops what it started with `SIGKILL`
/// alone, which no process can miss: here a trap or any other signal ends the script with 99.
#[test]
fn a_bounded_step_stops_its_timer_with_a_signal_that_cannot_be_missed() {
    let (status, left) = bounded_calls(
        r#"source "$1"
trap() { builtin kill -KILL $$; }
kill() {
  [ "$1" = -KILL ] || exit 99
  builtin kill "$@"
}
run_bounded 30 true
"#,
        &[],
    );
    assert_eq!(status.code(), Some(0), "{status}");
    assert!(!left, "a process of the bounded call still runs");
}

/// A bounded step ends with the command's own status, one that a signal ended included, and with
/// 124 only when its timer ended first, also for a command that ignores `SIGTERM`.
#[test]
fn a_bounded_step_ends_with_the_commands_status_or_124_at_its_bound() {
    let (status, left) = bounded_calls(
        r#"source "$1"
ends_with() {
  local expected="$1" status=0
  shift
  call=$((call + 1))
  run_bounded "$@" || status=$?
  [ "$status" -eq "$expected" ] || exit "$((100 + call))"
}
call=0
ends_with 0 30 true
ends_with 7 30 sh -c 'exit 7'
ends_with 127 30 no-such-tool
ends_with 143 30 sh -c 'kill -TERM $$'
ends_with 137 30 sh -c 'kill -KILL $$'
ends_with 124 0 sleep 30
ends_with 124 0 sh -c 'trap "" TERM; exec sleep 30'
"#,
        &[],
    );
    assert_eq!(
        status.code(),
        Some(0),
        "{status}: 101 is the first call, 102 the second, and so on"
    );
    assert!(!left, "a process of the bounded calls still runs");
}

/// The watcher kills the command and then ends, and the step may look between the two. Here the
/// watcher ends only once the step has gone on to stop the timer, every time: the bound that
/// passed is still told from a command that something else killed.
#[test]
fn a_bounded_step_tells_its_bound_from_another_kill_however_late_its_watcher_ends() {
    let world = World::new();
    let went_on = world.dir.join("went-on");
    let (status, left) = bounded_calls(
        r#"source "$1"
went_on="$2"
kill() {
  local status=0
  builtin kill "$@" || status=$?
  if [ "$2" != "$pid" ]; then
    : >"$went_on"
  elif [ "$status" -eq 0 ]; then
    until [ -e "$went_on" ]; do :; done
  fi
  return "$status"
}
status=0
run_bounded 0 sleep 30 || status=$?
exit "$status"
"#,
        &[&went_on],
    );
    assert_eq!(status.code(), Some(124), "{status}");
    assert!(!left, "a process of the bounded call still runs");
}

#[test]
fn a_registration_that_does_not_end_is_killed_at_its_bound_and_the_update_succeeds() {
    let mut world = World::new();
    world.installed_earlier();
    world.set("FAKE_LSREGISTER_HANGS", "1");
    let output = world.update(&[]);
    assert_eq!(output.status.code(), Some(0), "{}", stderr(&output));
    assert_eq!(world.installed_marker(), "new");
    // One timer of the thirty-second bound, at whose end the tool is killed and its end awaited.
    assert_eq!(world.bounded_waits(), ["sleep 30"]);
    registers_before_each_start(&world, &["new"]);
    let pid = fs::read_to_string(format!("{}.lsregister", world.log.display())).unwrap();
    let alive = Command::new("sh")
        .arg("-c")
        .arg(format!("kill -0 {} 2>/dev/null", pid.trim()))
        .status()
        .unwrap();
    assert!(!alive.success(), "the stand-in {} still runs", pid.trim());
    assert!(
        stderr(&output).contains(&format!(
            "update: Launch Services did not register {} within 30 s, so the Dock, Finder and notifications may still show an earlier icon",
            world.installed().display()
        )),
        "{}",
        stderr(&output)
    );
    assert!(stdout(&output).contains("updated "), "{}", stdout(&output));
    assert!(world.killed().is_empty(), "{:?}", world.calls());
}

#[test]
fn a_restart_of_the_notification_service_that_fails_is_said_and_the_update_succeeds() {
    // killall ends with 1 when no usernoted runs.
    let mut world = World::new();
    world.installed_earlier();
    world.set("FAKE_KILLALL_EXIT", "1");
    let output = world.update(&[]);
    assert_eq!(output.status.code(), Some(0), "{}", stderr(&output));
    assert_eq!(world.installed_marker(), "new");
    assert_eq!(world.applications(), ["Overcoil.app"]);
    registers_before_each_start(&world, &["new"]);
    restarts_the_service_before_any_start(&world);
    assert!(
        stderr(&output).contains(
            "update: killall usernoted ended with status 1, so macOS\u{2019}s notification service was not restarted and notifications may still show an earlier icon\n"
        ),
        "{}",
        stderr(&output)
    );
    assert!(
        stdout(&output).ends_with(&format!("updated {}\n", world.installed().display())),
        "{}",
        stdout(&output)
    );
}

#[test]
fn a_restart_of_the_notification_service_that_does_not_end_is_killed_at_its_bound() {
    let mut world = World::new();
    world.installed_earlier();
    world.set("FAKE_KILLALL_HANGS", "1");
    let output = world.update(&[]);
    assert_eq!(output.status.code(), Some(0), "{}", stderr(&output));
    assert_eq!(world.installed_marker(), "new");
    // The restart's timer of the thirty-second bound, at whose end killall is killed and its end
    // awaited. The registration's timer shows too when it started before lsregister's stand-in
    // ended; the registration's test counts a timer that ends.
    let waits = world.bounded_waits();
    assert!(
        (1..=2).contains(&waits.len()) && waits.iter().all(|wait| wait == "sleep 30"),
        "{waits:?}"
    );
    restarts_the_service_before_any_start(&world);
    let pid = fs::read_to_string(format!("{}.killall", world.log.display())).unwrap();
    let alive = Command::new("sh")
        .arg("-c")
        .arg(format!("kill -0 {} 2>/dev/null", pid.trim()))
        .status()
        .unwrap();
    assert!(!alive.success(), "the stand-in {} still runs", pid.trim());
    assert!(
        stderr(&output).contains(
            "update: killall usernoted did not end within 30 s, so notifications may still show an earlier icon\n"
        ),
        "{}",
        stderr(&output)
    );
    assert!(
        !stdout(&output).contains("restarted "),
        "{}",
        stdout(&output)
    );
}

#[test]
fn an_update_registers_and_restarts_only_for_a_bundle_it_put_in_place() {
    let cases: &[(&str, &str, Option<i32>, &[&str])] = &[
        // Refused or failed before the swap.
        ("FAKE_BROKEN", "1", Some(1), &[]),
        ("FAKE_DRAIN_EXIT", "1", Some(1), &[]),
        ("FAKE_STOP_FAILS_IN", ".updating.", Some(1), &[]),
        // Rolled back, whether or not the previous runtime answers.
        ("FAKE_AWAIT_EXIT", "1", Some(1), &["new", "old"]),
        ("FAKE_SPAWNS_FROM_START", "1000", Some(1), &["new", "old"]),
        // The same with a restart that fails or never ends: a rollback doesn't try another.
        ("FAKE_KILLALL_EXIT", "1", Some(1), &["new", "old"]),
        ("FAKE_KILLALL_HANGS", "1", Some(1), &["new", "old"]),
        // Updated, with no launchd job to start, so no runtime answered.
        ("FAKE_KICKSTART_EXIT", "113", Some(0), &["new"]),
    ];
    for (name, value, code, registered) in cases {
        let mut world = World::new();
        world.installed_earlier();
        world.set(name, value);
        if name.starts_with("FAKE_KILLALL") {
            world.set("FAKE_AWAIT_EXIT", "1");
        }
        let output = world.update(&[]);
        assert_eq!(output.status.code(), *code, "{name}: {}", stderr(&output));
        registers_before_each_start(&world, registered);
        if registered.is_empty() {
            assert!(world.killed().is_empty(), "{name}: {:?}", world.calls());
        } else {
            restarts_the_service_before_any_start(&world);
        }
    }
}

#[test]
fn an_update_of_a_copy_outside_the_applications_folders_registers_nothing() {
    let world = World::new();
    world.installed_earlier();
    let elsewhere = world.home.join("Elsewhere");
    fs::rename(world.home.join("Applications"), &elsewhere).unwrap();
    let app = elsewhere.join("Overcoil.app");
    let output = world.update(&["--app", app.to_str().unwrap()]);
    assert_eq!(output.status.code(), Some(0), "{}", stderr(&output));
    assert!(world.registered().is_empty(), "{:?}", world.calls());
    assert!(world.killed().is_empty(), "{:?}", world.calls());
    assert!(
        stderr(&output).contains(&format!(
            "update: {} is not in ~/Applications or /Applications, so it was not registered with Launch Services",
            app.display()
        )),
        "{}",
        stderr(&output)
    );
}

#[test]
fn an_installation_whose_registration_fails_is_said_and_succeeds() {
    for status in ["1", "127"] {
        let mut world = World::new();
        world.set("FAKE_LSREGISTER_EXIT", status);
        let output = world.install(&[]);
        assert_eq!(
            output.status.code(),
            Some(0),
            "{status}: {}",
            stderr(&output)
        );
        assert!(world.installed().join("Contents/MacOS/Overcoil").is_file());
        assert!(world.link().is_symlink(), "{status}");
        assert_eq!(world.registered(), [REGISTERED], "{status}");
        let says = not_registered("install", status, &world.installed());
        assert!(
            stderr(&output).contains(&says),
            "{status}: {}",
            stderr(&output)
        );
        assert!(
            stdout(&output).contains("Open "),
            "{status}: {}",
            stdout(&output)
        );
        assert!(world.killed().is_empty(), "{status}: {:?}", world.calls());
    }
}

#[cfg(test)]
mod forget {
    use super::*;

    /// Runs `forget-builds.sh` from the repository with the fakes first on `PATH`.
    pub fn forget(world: &World, bundles: &[&Path]) -> Output {
        let script = repo_root().join("scripts/forget-builds.sh");
        let args: Vec<&str> = bundles.iter().map(|path| path.to_str().unwrap()).collect();
        world.run(&script, &args)
    }

    /// A bundle folder at `path`.
    pub fn bundle(path: &Path) -> PathBuf {
        fs::create_dir_all(path.join("Contents")).unwrap();
        path.to_path_buf()
    }

    /// The `lsregister` calls, with the world's folder as `<dir>`.
    pub fn unregistered(world: &World) -> Vec<String> {
        let dir = fs::canonicalize(&world.dir).unwrap();
        world
            .calls()
            .into_iter()
            .filter(|call| call.starts_with("lsregister "))
            .map(|call| call.replace(&dir.display().to_string(), "<dir>"))
            .collect()
    }
}

#[test]
fn a_builds_bundles_are_removed_from_launch_services() {
    let world = World::new();
    let build = forget::bundle(&world.dir.join("dist/build/Overcoil.app"));
    let package = forget::bundle(&world.dir.join("dist/Overcoil-0123456789ab/Overcoil.app"));
    let output = forget::forget(
        &world,
        &[&build, &package, &world.dir.join("gone/Overcoil.app")],
    );
    assert_eq!(output.status.code(), Some(0), "{}", stderr(&output));
    // Each bundle that is there, by its folder with every link resolved; the missing one is
    // skipped.
    assert_eq!(
        forget::unregistered(&world),
        [
            "lsregister -u <dir>/dist/build/Overcoil.app",
            "lsregister -u <dir>/dist/Overcoil-0123456789ab/Overcoil.app",
        ]
    );
    assert!(
        stdout(&output).contains("removed the Launch Services record of "),
        "{}",
        stdout(&output)
    );

    // A record Launch Services keeps is said, and the build goes on.
    let mut world = World::new();
    world.set("FAKE_LSREGISTER_EXIT", "1");
    let build = forget::bundle(&world.dir.join("dist/build/Overcoil.app"));
    let output = forget::forget(&world, &[&build]);
    assert_eq!(output.status.code(), Some(0));
    assert!(
        stderr(&output).contains("Launch Services kept its record of "),
        "{}",
        stderr(&output)
    );

    assert_eq!(forget::forget(&World::new(), &[]).status.code(), Some(2));
}

#[test]
fn the_installed_app_keeps_its_launch_services_record() {
    let world = World::new();
    let build = forget::bundle(&world.dir.join("dist/build/Overcoil.app"));
    let installed = forget::bundle(&world.installed());
    // By its own path, with a trailing slash, and through a link to it.
    let link = world.dir.join("link.app");
    std::os::unix::fs::symlink(&installed, &link).unwrap();
    let trailing = PathBuf::from(format!("{}/", installed.display()));
    for named in [&installed, &trailing, &link] {
        let output = forget::forget(&world, &[&build, named]);
        assert_eq!(output.status.code(), Some(1), "{}", named.display());
        assert!(
            stderr(&output)
                .contains("is the installed Overcoil, which keeps its record; nothing was changed"),
            "{}",
            stderr(&output)
        );
        assert!(
            forget::unregistered(&world).is_empty(),
            "{}",
            named.display()
        );
    }
}

/// The process ID of a process that has ended, as the app's is once it quit.
#[expect(clippy::unwrap_used, reason = "a test helper outside a test module")]
fn ended_process() -> String {
    let mut child = Command::new("/bin/sh")
        .arg("-c")
        .arg("exit 0")
        .spawn()
        .unwrap();
    child.wait().unwrap();
    child.id().to_string()
}

/// The update the app starts from a staged release (`spec/scheduling/auto-update.md`, the swap):
/// it takes the staged bundle with `--source`, waits for the app that started it to end instead
/// of refusing while it is open, writes what happened for the runtime that starts next, and opens
/// the app again.
#[test]
fn an_update_the_app_starts_waits_for_it_to_end_records_the_outcome_and_opens_it_again() {
    let world = World::new();
    world.installed_earlier();
    let staged = world.dir.join("staged/Overcoil.app");
    fs::create_dir_all(staged.parent().unwrap()).unwrap();
    let copied = Command::new("cp")
        .arg("-R")
        .arg(world.release.join("Overcoil.app"))
        .arg(&staged)
        .status()
        .unwrap();
    assert!(copied.success());
    fs::write(staged.join("Contents/marker"), "staged").unwrap();
    let outcome = world
        .home
        .join("Library/Caches/Overcoil/updates/install.json");
    let pid = ended_process();
    let output = world.update(&[
        "--source",
        staged.to_str().unwrap(),
        "--after-app-quits",
        &pid,
        "--newer-only",
        "--reopen-app",
        "--outcome",
        outcome.to_str().unwrap(),
    ]);
    assert_eq!(output.status.code(), Some(0), "{}", stderr(&output));
    assert_eq!(world.installed_marker(), "staged");
    assert_eq!(
        fs::read_to_string(&outcome).unwrap(),
        format!(
            "{{\"outcome\":\"installed\",\"from\":\"{PREVIOUS_VERSION}\",\"to\":\"{VERSION}\"}}\n"
        )
    );
    let calls = world.calls();
    assert_eq!(
        calls.last().unwrap(),
        &format!("open -g {}", world.installed().display()),
        "the app opens again last"
    );
}

#[test]
fn an_update_the_app_starts_records_what_stopped_it_and_opens_the_app_again() {
    // The app never ended, so nothing was updated.
    let world = World::new();
    world.installed_earlier();
    let outcome = world.dir.join("install.json");
    let output = world.update(&[
        "--after-app-quits",
        &std::process::id().to_string(),
        "--reopen-app",
        "--outcome",
        outcome.to_str().unwrap(),
    ]);
    assert_eq!(output.status.code(), Some(1));
    assert!(
        stderr(&output).contains("did not quit within 30 s"),
        "{}",
        stderr(&output)
    );
    assert_eq!(world.installed_marker(), "old");
    assert!(
        fs::read_to_string(&outcome)
            .unwrap()
            .contains("\"outcome\":\"not_updated\"")
    );
    assert!(
        world
            .calls()
            .contains(&format!("open -g {}", world.installed().display()))
    );

    // A drain that found runs still running ends the drain, so the runtime takes runs again.
    let mut world = World::new();
    world.installed_earlier();
    world.set("FAKE_DRAIN_EXIT", "1");
    let output = world.update(&["--outcome", outcome.to_str().unwrap()]);
    assert_eq!(output.status.code(), Some(1));
    assert_eq!(
        world.steps(),
        [
            ".Overcoil.app.updating new --drain-for-update --wait 120",
            ".Overcoil.app.updating new --undrain",
        ]
    );
    assert!(
        fs::read_to_string(&outcome)
            .unwrap()
            .contains("\"outcome\":\"not_updated\"")
    );

    // A new runtime that doesn't answer is rolled back, and says so.
    let mut world = World::new();
    world.installed_earlier();
    world.store();
    world.set("FAKE_AWAIT_EXIT", "1");
    let output = world.update(&["--outcome", outcome.to_str().unwrap()]);
    assert_eq!(output.status.code(), Some(1));
    assert_eq!(
        fs::read_to_string(&outcome).unwrap(),
        format!(
            "{{\"outcome\":\"rolled_back\",\"from\":\"{PREVIOUS_VERSION}\",\"to\":\"{VERSION}\"}}\n"
        )
    );
}

#[test]
fn with_newer_only_an_update_to_an_earlier_version_is_refused() {
    let world = World::new();
    world.installed_earlier();
    world.set_installed_plist(&plist("9.9.9", false));
    let output = world.update(&["--newer-only"]);
    assert_eq!(output.status.code(), Some(1));
    assert!(
        stderr(&output).contains("isn't later than the installed 9.9.9"),
        "{}",
        stderr(&output)
    );
    assert_eq!(world.installed_marker(), "old");
    assert!(world.steps().is_empty(), "{:?}", world.steps());
}

#[test]
fn with_remove_data_the_updaters_caches_go_too() {
    let world = World::new();
    assert_eq!(world.install(&[]).status.code(), Some(0));
    let caches = world.home.join("Library/Caches/Overcoil");
    fs::create_dir_all(caches.join("source/target")).unwrap();
    fs::write(caches.join("source/target/built"), "a build").unwrap();
    let output = world.uninstall(&["--remove-data"]);
    assert_eq!(output.status.code(), Some(0), "{}", stderr(&output));
    assert!(!caches.exists());
    assert!(
        stdout(&output).contains(&format!(
            "removed {}: the updater\u{2019}s source, build and staged release",
            caches.display()
        )),
        "{}",
        stdout(&output)
    );
}

#[test]
fn a_default_installation_goes_to_the_shared_folder_when_it_can_be_written() {
    let world = World::new();
    fs::create_dir_all(world.shared_folder()).unwrap();
    let output = world.install(&[]);
    assert_eq!(output.status.code(), Some(0), "{}", stderr(&output));
    assert!(world.shared().join("Contents/MacOS/Overcoil").is_file());
    assert!(
        world.applications().is_empty(),
        "{:?}",
        world.applications()
    );
    assert_eq!(
        fs::read_link(world.link()).unwrap(),
        world.shared().join("Contents/Helpers/overcoil")
    );
    assert_eq!(
        world.registered(),
        [
            "lsregister -f <dir>/shared/Overcoil.app <dir>/shared/Overcoil.app/Contents/Library/LoginItems/OvercoilRuntime.app"
        ]
    );

    // A shared folder the person can't write to, or none, leaves the home folder's.
    let world = World::new();
    fs::create_dir_all(world.shared_folder()).unwrap();
    fs::set_permissions(world.shared_folder(), fs::Permissions::from_mode(0o555)).unwrap();
    let output = world.install(&[]);
    fs::set_permissions(world.shared_folder(), fs::Permissions::from_mode(0o755)).unwrap();
    assert_eq!(output.status.code(), Some(0), "{}", stderr(&output));
    assert!(world.installed().is_dir());
    assert!(!world.shared().exists());
}

#[test]
fn an_installation_beside_a_copy_in_either_folder_is_refused() {
    for in_home in [true, false] {
        let world = World::new();
        fs::create_dir_all(world.shared_folder()).unwrap();
        let (existing, other) = if in_home {
            (world.installed(), world.shared())
        } else {
            (world.shared(), world.installed())
        };
        earlier_copy(&world, &existing, "kept");
        let to = other.parent().unwrap().to_str().unwrap().to_owned();
        let output = world.install(&["--to", &to, "--no-link"]);
        assert_eq!(output.status.code(), Some(1), "{}", stdout(&output));
        assert!(
            stderr(&output).contains(&format!("{} already exists", existing.display())),
            "{}",
            stderr(&output)
        );
        assert!(
            !other.exists(),
            "nothing was copied beside {}",
            existing.display()
        );
        assert_eq!(
            fs::read_to_string(existing.join("Contents/marker")).unwrap(),
            "kept"
        );
        // Refused before the bundle is checked or anything in it starts.
        assert!(world.calls().is_empty(), "{:?}", world.calls());
    }
}

#[test]
fn an_update_finds_the_installed_copy_in_either_folder_and_refuses_two() {
    let world = World::new();
    earlier_copy(&world, &world.shared(), "shared");
    fs::write(format!("{}.running", world.log.display()), "").unwrap();
    let output = world.update(&[]);
    assert_eq!(output.status.code(), Some(0), "{}", stderr(&output));
    assert_eq!(
        fs::read_to_string(world.shared().join("Contents/marker")).unwrap(),
        "new"
    );
    assert!(world.applications().is_empty());
    assert!(
        stdout(&output).contains(&format!("updated {}\n", world.shared().display())),
        "{}",
        stdout(&output)
    );

    // With a copy in each folder, the update names both and changes nothing.
    let world = World::new();
    earlier_copy(&world, &world.installed(), "home");
    earlier_copy(&world, &world.shared(), "shared");
    let output = world.update(&[]);
    assert_eq!(output.status.code(), Some(1));
    let err = stderr(&output);
    assert!(
        err.contains(&format!(
            "Overcoil is installed at both {} and {}; pass --app",
            world.installed().display(),
            world.shared().display()
        )),
        "{err}"
    );
    assert_eq!(world.installed_marker(), "home");
    assert_eq!(
        fs::read_to_string(world.shared().join("Contents/marker")).unwrap(),
        "shared"
    );
    assert!(world.steps().is_empty(), "{:?}", world.steps());
    // --app names the one to update.
    fs::write(format!("{}.running", world.log.display()), "").unwrap();
    let app = world.installed();
    let output = world.update(&["--app", app.to_str().unwrap()]);
    assert_eq!(output.status.code(), Some(0), "{}", stderr(&output));
    assert_eq!(world.installed_marker(), "new");
    assert_eq!(
        fs::read_to_string(world.shared().join("Contents/marker")).unwrap(),
        "shared"
    );
}

#[test]
fn an_uninstall_finds_the_copy_in_either_folder_and_keeps_the_data_another_copy_uses() {
    let world = World::new();
    earlier_copy(&world, &world.shared(), "shared");
    let output = world.uninstall(&[]);
    assert_eq!(output.status.code(), Some(0), "{}", stderr(&output));
    assert!(!world.shared().exists());
    assert!(
        world
            .calls()
            .contains(&"Overcoil --unregister-background".to_owned()),
        "{:?}",
        world.calls()
    );

    // A copy in each folder: from a release folder, the uninstall names both and removes nothing.
    let world = World::new();
    earlier_copy(&world, &world.installed(), "home");
    earlier_copy(&world, &world.shared(), "shared");
    let (support, _) = data(&world);
    let output = world.uninstall(&["--remove-data"]);
    assert_eq!(output.status.code(), Some(1));
    assert!(
        stderr(&output).contains(&format!(
            "Overcoil is installed at both {} and {}; pass --app with the one to remove",
            world.installed().display(),
            world.shared().display()
        )),
        "{}",
        stderr(&output)
    );
    // Naming one with --remove-data is refused too, since the other copy's runtime uses the
    // data: no step runs and nothing goes.
    let shared = world.shared();
    let output = world.uninstall(&["--remove-data", "--app", shared.to_str().unwrap()]);
    assert_eq!(output.status.code(), Some(1));
    assert!(
        stderr(&output).contains(&format!(
            "Overcoil is also installed at {}, whose runtime uses the data --remove-data removes, so nothing was removed",
            world.installed().display()
        )),
        "{}",
        stderr(&output)
    );
    assert!(world.steps().is_empty(), "{:?}", world.steps());
    assert!(world.shared().is_dir() && world.installed().is_dir());
    assert!(support.join("store/overcoil.db").is_file());
    // Without it, the copy the bundle's own uninstall sits in goes, and the other stays.
    let script = carried_uninstall(&world, &world.shared());
    let output = world.run(&script, &[]);
    assert_eq!(output.status.code(), Some(0), "{}", stderr(&output));
    assert!(!world.shared().exists());
    assert_eq!(world.installed_marker(), "home");
    assert!(support.join("store/overcoil.db").is_file());
}
