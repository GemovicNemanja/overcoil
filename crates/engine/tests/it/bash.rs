//! The `bash` runner against a real Bash 5: the invocation `spec/environment/bash.md` fixes, the
//! startup controls it leaves inert, and the `ARCHITECTURE.md` §10.2 invariant that `BASH_ENV`, exported
//! functions and hostile inherited variables have no effect.
//!
//! Each test runs against the Bash `overcoil_fixtures::bash::locate` finds: the pinned build in
//! `target/bash/dist/` when `make bash` has run, otherwise a system Bash 5. With neither, each
//! test prints `SKIPPED` and its reason to standard error and returns.

use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

use overcoil_engine::bash;
use overcoil_engine::bind::{Bound, BoundInput, Value};
use overcoil_engine::capture::{Piece, Stream};
use overcoil_engine::environment::{self, Baseline, LoginUser, RunBindings};
use overcoil_engine::process::{
    self, Errors, Event, GroupSignal, Groups, Invocation, Outcome, Spawned, Supervision,
    standard_command,
};
use overcoil_engine::redact::Redaction;
use overcoil_fixtures::bash::{Located, locate_or_skip};
use tokio::sync::{mpsc, watch};

/// Set in the environment of the child test process the hostile-environment test starts.
const CHILD_FLAG: &str = "OVERCOIL_ENGINE_TEST_HOSTILE_CHILD";

/// The startup files a login or interactive Bash would read from `HOME`.
const DOTFILES: [&str; 4] = [".bashrc", ".bash_profile", ".bash_login", ".profile"];

/// Reports what the shell was started with, one `key=value` per line, then the environment a
/// child process sees.
const PROBE: &str = r#"printf 'args=%s\n' "$#"
printf 'zero=%s\n' "$0"
printf 'source=%s\n' "${BASH_SOURCE[0]}"
printf 'bash=%s\n' "$BASH"
printf 'version=%s\n' "$BASH_VERSION"
printf 'login=%s\n' "$(shopt -q login_shell && echo yes || echo no)"
printf 'interactive=%s\n' "$(case $- in *i*) echo yes;; *) echo no;; esac)"
printf 'shellopts=%s\n' "$SHELLOPTS"
printf 'uname=%s\n' "$(type -t uname)"
printf 'cdpath=%s\n' "${CDPATH-unset}"
printf 'globignore=%s\n' "${GLOBIGNORE-unset}"
printf 'path_first=%s\n' "${PATH%%:*}"
printf 'command_bash=%s\n' "$(command -v bash)"
if { : 3<&0; } 2>/dev/null; then printf 'fd0=open\n'; else printf 'fd0=closed\n'; fi
if read -r _ 2>/dev/null; then printf 'stdin=input\n'; else printf 'stdin=eof\n'; fi
printf 'word=%s\n' "$OC_WORD"
printf 'literal={{word}}\n'
env | LC_ALL=C sort | sed 's/^/env:/'
"#;

/// The scratch directories, the runner call and the probe's assertions the tests share.
#[cfg(test)]
mod helpers {
    use super::*;

    /// Starts each run in a process group of its own and never stops one: these runs end on
    /// their own, and stopping is the `process` module's tests' concern.
    pub struct Unstopped;

    impl Groups for Unstopped {
        fn spawn(&self, invocation: &Invocation, errors: Errors) -> std::io::Result<Spawned> {
            use std::os::unix::process::CommandExt;
            let mut command = standard_command(invocation, errors);
            command.process_group(0);
            Spawned::from_child(command.spawn()?)
        }

        fn signal(&self, _group: u32, _signal: GroupSignal) -> std::io::Result<()> {
            Err(std::io::Error::other("these tests stop no run"))
        }

        fn occupied(&self, _group: u32) -> bool {
            false
        }
    }

    pub struct Scratch {
        pub dir: PathBuf,
    }

    impl Scratch {
        pub fn new(name: &str) -> Self {
            let dir = std::env::temp_dir().join(format!(
                "overcoil-engine-bash-test-{name}-{}",
                std::process::id()
            ));
            let _ = fs::remove_dir_all(&dir);
            for sub in ["home", "run/tmp", "run/artifacts", "state"] {
                fs::create_dir_all(dir.join(sub)).unwrap();
            }
            let dir = fs::canonicalize(dir).unwrap();
            // A home whose startup files would announce themselves if any of them were read.
            for file in DOTFILES {
                fs::write(
                    dir.join("home").join(file),
                    format!("touch \"$HOME/{file}.ran\"\n"),
                )
                .unwrap();
            }
            Self { dir }
        }

        pub fn home(&self) -> PathBuf {
            self.dir.join("home")
        }

        pub fn script(&self) -> PathBuf {
            self.dir.join("run").join("script.bash")
        }

        pub fn dotfiles_read(&self) -> Vec<&'static str> {
            DOTFILES
                .into_iter()
                .filter(|file| self.home().join(format!("{file}.ran")).exists())
                .collect()
        }
    }

    impl Drop for Scratch {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.dir);
        }
    }

    pub struct Ran {
        pub outcome: Outcome,
        pub stdout: String,
        pub stderr: String,
        pub env: BTreeMap<String, String>,
    }

    pub fn word(value: &str) -> Bound {
        let mut bound = Bound::new();
        bound.insert(
            "word".to_owned(),
            BoundInput {
                value: Value::Text(value.to_owned()),
                sensitive: false,
                defaulted: false,
            },
        );
        bound
    }

    /// Runs `source` the way the runtime does: the environment built from nothing, the script
    /// written to a private file, and the invocation started by the one runner.
    pub async fn run(bash: &Located, scratch: &Scratch, source: &str, bound: &Bound) -> Ran {
        let user = LoginUser {
            home: scratch.home(),
            name: "testuser".to_owned(),
        };
        let run_dir = scratch.dir.join("run");
        let bindings = RunBindings {
            run_id: "run_0123456789abcdefghjkmnpqrs".to_owned(),
            result: run_dir.join("result.json"),
            artifact_dir: run_dir.join("artifacts"),
            state_dir: scratch.dir.join("state"),
            verify: None,
            version_2: Default::default(),
        };
        let env = environment::build(
            &Baseline {
                user: &user,
                tmpdir: &run_dir.join("tmp"),
                bash_dir: Some(&bash.dir),
                bindings: &bindings,
            },
            &environment::Grants::none(),
            &BTreeMap::new(),
            bound,
        )
        .unwrap();
        let _ = fs::remove_file(scratch.script());
        bash::write_script(&scratch.script(), source).unwrap();
        let invocation =
            bash::invocation(&bash.path, &scratch.script(), scratch.home(), env.clone()).unwrap();
        let (tx, mut rx) = mpsc::channel(16);
        let (_cancel, cancel) = watch::channel(false);
        let supervision = Supervision {
            groups: std::sync::Arc::new(Unstopped),
            timeout: std::time::Duration::from_secs(60),
            kill_after: process::STOP_GRACE,
            grace: process::STOP_GRACE,
            cancel,
            shutdown: watch::channel(false).1,
            disclaimed: None,
        };
        let runner = tokio::spawn(process::run(invocation, tx, supervision, Redaction::none()));
        let mut stdout = Vec::new();
        let mut stderr = Vec::new();
        while let Some(event) = rx.recv().await {
            if let Event::Output(pieces) = event {
                for (stream, piece) in pieces {
                    if let Piece::Data { bytes, .. } = piece {
                        match stream {
                            Stream::Stdout => stdout.extend(bytes),
                            Stream::Stderr => stderr.extend(bytes),
                        }
                    }
                }
            }
        }
        Ran {
            outcome: runner.await.unwrap(),
            stdout: String::from_utf8(stdout).unwrap(),
            stderr: String::from_utf8(stderr).unwrap(),
            env,
        }
    }

    pub fn value<'a>(stdout: &'a str, key: &str) -> &'a str {
        stdout
            .lines()
            .find_map(|line| line.strip_prefix(&format!("{key}=")))
            .unwrap_or_else(|| panic!("{key} missing from:\n{stdout}"))
    }

    /// Everything `spec/environment/bash.md` promises about a run, checked from the probe's report.
    pub fn assert_clean_invocation(bash: &Located, scratch: &Scratch, ran: &Ran) {
        let out = &ran.stdout;
        assert_eq!(
            ran.outcome.exit_code,
            Some(0),
            "{:?}\n{}",
            ran.outcome,
            ran.stderr
        );
        assert_eq!(ran.outcome.spawn_error, None);
        assert_eq!(ran.stderr, "", "nothing traced or complained");
        let script = scratch.script();
        assert_eq!(
            value(out, "args"),
            "0",
            "no positional argument follows the script"
        );
        assert_eq!(value(out, "zero"), script.to_str().unwrap());
        assert_eq!(value(out, "source"), script.to_str().unwrap());
        assert_eq!(
            value(out, "bash"),
            bash.path.to_str().unwrap(),
            "$BASH is the bundled Bash"
        );
        assert_eq!(value(out, "version"), bash.version);
        assert_eq!(value(out, "login"), "no");
        assert_eq!(value(out, "interactive"), "no");
        assert_eq!(
            value(out, "shellopts"),
            "braceexpand:hashall:interactive-comments",
            "Overcoil adds no shell option and none is inherited"
        );
        assert_eq!(
            value(out, "uname"),
            "file",
            "no exported function replaced a command"
        );
        assert_eq!(value(out, "cdpath"), "unset");
        assert_eq!(value(out, "globignore"), "unset");
        assert_eq!(value(out, "path_first"), bash.dir.to_str().unwrap());
        assert_eq!(value(out, "command_bash"), bash.path.to_str().unwrap());
        assert_eq!(value(out, "fd0"), "open", "standard input is open");
        assert_eq!(value(out, "stdin"), "eof", "and reads end of file at once");
        assert_eq!(
            scratch.dotfiles_read(),
            Vec::<&str>::new(),
            "no startup file was read"
        );
        // A child sees the built environment and the three variables the shell itself adds.
        let seen: Vec<&str> = out
            .lines()
            .filter_map(|line| line.strip_prefix("env:"))
            .filter(|line| {
                !["PWD=", "SHLVL=", "_=", "OLDPWD="]
                    .iter()
                    .any(|own| line.starts_with(own))
            })
            .collect();
        let built: Vec<String> = ran
            .env
            .iter()
            .map(|(name, value)| format!("{name}={value}"))
            .collect();
        assert_eq!(seen, built, "the child saw exactly the built environment");
    }

    /// The hostile environment the runtime's own process might hold: every startup control, an
    /// exported function shadowing `uname`, a loader variable and an API key.
    pub fn hostile_environment(scratch: &Path) -> Vec<(String, String)> {
        let marker = scratch.join("bash_env.ran");
        let startup = scratch.join("startup.sh");
        fs::write(&startup, format!("touch '{}'\n", marker.display())).unwrap();
        let elsewhere = scratch.join("elsewhere");
        fs::create_dir_all(elsewhere.join("target")).unwrap();
        [
            ("BASH_ENV", startup.to_string_lossy().into_owned()),
            ("ENV", startup.to_string_lossy().into_owned()),
            ("BASH_FUNC_uname%%", "() {  echo hijacked\n}".to_owned()),
            ("SHELLOPTS", "xtrace:noglob".to_owned()),
            ("BASHOPTS", "nullglob:xpg_echo".to_owned()),
            ("CDPATH", elsewhere.to_string_lossy().into_owned()),
            ("GLOBIGNORE", "*".to_owned()),
            ("DYLD_PRINT_LIBRARIES", "1".to_owned()),
            ("FAKE_PROVIDER_API_KEY", "fake-key-for-tests".to_owned()),
        ]
        .into_iter()
        .map(|(name, value)| (name.to_owned(), value))
        .collect()
    }
}

use helpers::*;

#[tokio::test]
async fn a_bash_block_runs_as_the_invocation_fixes_with_no_startup_file_read() {
    let Some(bash) =
        locate_or_skip("a_bash_block_runs_as_the_invocation_fixes_with_no_startup_file_read")
    else {
        return;
    };
    let scratch = Scratch::new("clean");
    let ran = run(&bash, &scratch, PROBE, &word("hi")).await;
    assert_clean_invocation(&bash, &scratch, &ran);
    assert_eq!(value(&ran.stdout, "word"), "hi");
    assert_eq!(
        value(&ran.stdout, "literal"),
        "{{word}}",
        "nothing is substituted into source"
    );
}

#[tokio::test]
async fn parameters_arrive_only_as_variables_and_are_never_evaluated() {
    let Some(bash) = locate_or_skip("parameters_arrive_only_as_variables_and_are_never_evaluated")
    else {
        return;
    };
    let scratch = Scratch::new("inputs");
    let pwned = scratch.dir.join("pwned");
    let hostile = format!("$(touch {0}); `touch {0}` --flag", pwned.display());
    let ran = run(
        &bash,
        &scratch,
        "printf '%s\\n' \"$OC_WORD\"\n",
        &word(&hostile),
    )
    .await;
    assert_eq!(ran.outcome.exit_code, Some(0));
    assert_eq!(ran.stdout, format!("{hostile}\n"));
    assert!(!pwned.exists(), "the value was data, never code");
}

#[tokio::test]
async fn the_outcome_is_the_process_outcome_as_for_argv() {
    let Some(bash) = locate_or_skip("the_outcome_is_the_process_outcome_as_for_argv") else {
        return;
    };
    let scratch = Scratch::new("outcome");
    let ran = run(
        &bash,
        &scratch,
        "printf out\nprintf err >&2\nexit 7\n",
        &Bound::new(),
    )
    .await;
    assert_eq!(ran.outcome.exit_code, Some(7));
    assert_eq!(ran.stdout, "out");
    assert_eq!(ran.stderr, "err");
    assert_eq!(ran.outcome.stdout.total_bytes, 3);
    let ran = run(&bash, &scratch, "kill -TERM $$\n", &Bound::new()).await;
    assert_eq!(ran.outcome.exit_code, None);
    assert_eq!(ran.outcome.signal.as_deref(), Some("SIGTERM"));
}

/// `spec/environment/baseline.md`: standard input is the null device, so a script that reads it
/// ends at once with nothing read, a command substitution included. With descriptor 0 closed,
/// `$(cat)` never ends, because the substitution's own pipe takes descriptor 0.
#[tokio::test]
async fn a_script_reading_standard_input_ends_at_once() {
    let Some(bash) = locate_or_skip("a_script_reading_standard_input_ends_at_once") else {
        return;
    };
    let scratch = Scratch::new("stdin");
    let source = "x=$(cat)\nprintf 'substitution=%s\\n' \"${#x}\"\ncat\nprintf 'done\\n'\n";
    let ran = tokio::time::timeout(
        std::time::Duration::from_secs(30),
        run(&bash, &scratch, source, &Bound::new()),
    )
    .await
    .expect("the script ends instead of waiting for input");
    assert_eq!(ran.outcome.exit_code, Some(0), "{:?}", ran.outcome);
    assert_eq!(ran.stdout, "substitution=0\ndone\n");
    assert_eq!(ran.stderr, "");
}

#[tokio::test]
async fn the_version_probe_reports_bash_version() {
    let Some(bash) = locate_or_skip("the_version_probe_reports_bash_version") else {
        return;
    };
    assert_eq!(
        bash::version(&bash.path, std::sync::Arc::new(Unstopped))
            .await
            .unwrap(),
        bash.version
    );
    let major = bash
        .version
        .split('.')
        .next()
        .and_then(|m| m.parse::<u32>().ok());
    assert!(major >= Some(5), "{}", bash.version);
}

/// `ARCHITECTURE.md` §10.2: the bundled Bash runs with startup controls removed. The test starts itself
/// again as a child process whose own environment holds every hostile variable, because the
/// runtime's environment is the one they would leak from, and the child runs the probe through
/// the runner. Before that, the child starts the same Bash with the environment inherited, to show
/// the controls are live on it and their absence in the run is the runner's doing.
#[tokio::test]
async fn the_runtime_environment_never_reaches_bash() {
    const NAME: &str = "the_runtime_environment_never_reaches_bash";
    // The test's path in the crate's test executable, which `--exact` matches whole.
    const EXACT: &str = "bash::the_runtime_environment_never_reaches_bash";
    let Some(bash) = locate_or_skip(NAME) else {
        return;
    };
    if std::env::var_os(CHILD_FLAG).is_some() {
        let scratch = Scratch::new("hostile-child");
        let marker = std::env::temp_dir().join(std::env::var(CHILD_FLAG).unwrap());
        // The control: the same Bash, inheriting this process's environment.
        fs::write(scratch.script(), PROBE).unwrap();
        let inherited = Command::new(&bash.path)
            .args(["--noprofile", "--norc"])
            .arg(scratch.script())
            .stdin(std::process::Stdio::null())
            .output()
            .unwrap();
        let inherited_out = String::from_utf8_lossy(&inherited.stdout);
        assert_eq!(
            value(&inherited_out, "uname"),
            "function",
            "the control run was hijacked"
        );
        assert!(
            marker.join("bash_env.ran").exists(),
            "the control run read BASH_ENV"
        );
        fs::remove_file(marker.join("bash_env.ran")).unwrap();

        let ran = run(&bash, &scratch, PROBE, &word("hi")).await;
        assert_clean_invocation(&bash, &scratch, &ran);
        assert!(
            !marker.join("bash_env.ran").exists(),
            "BASH_ENV was never read"
        );
        assert!(
            !ran.stdout.contains("fake-key-for-tests"),
            "the API key never reached the run"
        );
        eprintln!("hostile child: every assertion held");
        return;
    }
    let scratch = Scratch::new("hostile-parent");
    let relative = scratch
        .dir
        .strip_prefix(std::env::temp_dir().canonicalize().unwrap())
        .map(Path::to_path_buf)
        .unwrap_or_else(|_| scratch.dir.clone());
    let child = Command::new(std::env::current_exe().unwrap())
        .args(["--exact", EXACT, "--nocapture", "--test-threads=1"])
        .envs(hostile_environment(&scratch.dir))
        .env(CHILD_FLAG, &relative)
        .output()
        .unwrap();
    let stdout = String::from_utf8_lossy(&child.stdout);
    let stderr = String::from_utf8_lossy(&child.stderr);
    assert!(
        child.status.success(),
        "the child failed:\n{stdout}\n{stderr}"
    );
    assert!(
        stdout.contains("1 passed"),
        "the child ran the test:\n{stdout}"
    );
    assert!(
        stderr.contains("hostile child: every assertion held"),
        "the child reached the end:\n{stderr}"
    );
}
