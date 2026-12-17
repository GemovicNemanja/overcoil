//! The `doctor` probes of `spec/environment/checks.md`: an agent CLI's version and sign-in,
//! asked of the program itself and read through its recipe.
//!
//! A probe starts a process, so a caller runs one only when a person asks for it. The program
//! starts with exactly the environment it is handed, standard input the null device, and its
//! standard error discarded unread; its standard output is read up to [`MAX_PROBE_OUTPUT`]
//! bytes within [`PROBE_TIMEOUT`]. It starts in a process group of its own, which is stopped
//! when the time bound is reached or when the program ends and leaves a process in it.
//! What the output says is reduced here to the version, or to whether the CLI is signed in and
//! by which method. Nothing else from it leaves this module, so an account, address,
//! organization or subscription the output names is never stored, logged or shown.

use std::sync::Arc;
use std::time::Duration;

use regex::{Regex, RegexBuilder};
use serde_json::Value;

use crate::environment;
use crate::process::{self, Bounded, BoundedError, Groups, Invocation};
use crate::recipes::{Recipe, RegistryError, SignInProbe};

/// How long one probe may take before it is killed.
pub const PROBE_TIMEOUT: Duration = Duration::from_secs(10);

/// The most standard output a probe reads.
pub const MAX_PROBE_OUTPUT: usize = 65_536;

/// The longest sign-in method a probe reports.
pub const MAX_METHOD_CHARS: usize = 64;

/// Why a probe produced no output to read.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ProbeError {
    /// The process didn't start, or the composed environment was refused before it could.
    Spawn(String),
    /// The process didn't finish within [`PROBE_TIMEOUT`].
    TimedOut,
    /// Reading its output or waiting for it failed.
    Io(String),
}

impl std::fmt::Display for ProbeError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Spawn(reason) => write!(f, "the program didn\u{2019}t start: {reason}"),
            Self::TimedOut => write!(
                f,
                "the program didn\u{2019}t finish within {PROBE_TIMEOUT:?}"
            ),
            Self::Io(reason) => write!(
                f,
                "the program\u{2019}s output couldn\u{2019}t be read: {reason}"
            ),
        }
    }
}

impl std::error::Error for ProbeError {}

/// What a probe's process did: its exit code and the standard output it wrote, up to the bound.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Probed {
    pub exit_code: Option<i32>,
    pub stdout: Vec<u8>,
    /// Whether the output reached [`MAX_PROBE_OUTPUT`] and the rest was not read.
    pub truncated: bool,
}

/// Starts the invocation in a process group of its own and reads its standard output, within
/// the bounds; nothing it started is left in its group afterwards.
pub async fn run(invocation: &Invocation, groups: Arc<dyn Groups>) -> Result<Probed, ProbeError> {
    run_within(invocation, groups, PROBE_TIMEOUT).await
}

async fn run_within(
    invocation: &Invocation,
    groups: Arc<dyn Groups>,
    timeout: Duration,
) -> Result<Probed, ProbeError> {
    environment::check_composed(&invocation.env)
        .map_err(|error| ProbeError::Spawn(error.to_string()))?;
    // Standard error is never read: nothing a probe reports comes from it.
    let Bounded { status, mut stdout } =
        process::run_bounded(invocation, groups, timeout, MAX_PROBE_OUTPUT)
            .await
            .map_err(|error| match error {
                BoundedError::Spawn(reason) => ProbeError::Spawn(reason),
                BoundedError::TimedOut => ProbeError::TimedOut,
                BoundedError::Io(reason) => ProbeError::Io(reason),
            })?;
    let truncated = stdout.len() > MAX_PROBE_OUTPUT;
    stdout.truncate(MAX_PROBE_OUTPUT);
    Ok(Probed {
        exit_code: status.code(),
        stdout,
        truncated,
    })
}

fn compile(recipe: &Recipe, pattern: &str) -> Result<Regex, RegistryError> {
    RegexBuilder::new(pattern)
        .multi_line(true)
        .build()
        .map_err(|error| {
            RegistryError(format!(
                "recipes.json: {} has a pattern that doesn\u{2019}t compile: {error}",
                recipe.name
            ))
        })
}

/// The lines of a probe's output, without their terminators. Output that isn't UTF-8 has none.
fn text(stdout: &[u8]) -> Option<String> {
    String::from_utf8(stdout.to_vec())
        .ok()
        .map(|text| text.replace("\r\n", "\n"))
}

/// The installed version, from the version probe's output: the `version` group of the first
/// line the recipe's pattern matches. `Ok(None)` when no line matches.
pub fn read_version(recipe: &Recipe, stdout: &[u8]) -> Result<Option<String>, RegistryError> {
    let pattern = compile(recipe, &recipe.version.pattern)?;
    let Some(text) = text(stdout) else {
        return Ok(None);
    };
    Ok(pattern
        .captures(&text)
        .and_then(|captures| captures.name("version"))
        .map(|version| version.as_str().to_owned()))
}

/// What a sign-in probe established.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SignedIn {
    pub signed_in: bool,
    /// The method as the CLI names it, when it is at most [`MAX_METHOD_CHARS`] printable ASCII
    /// characters with no `@`; anything else could name the account, so it is left out.
    pub method: Option<String>,
}

/// Whether the CLI is signed in and by which method, from the sign-in probe's output.
/// `Ok(None)` when the output doesn't say: not UTF-8, not the JSON the pointers read, or a
/// signed-in member that isn't a boolean.
pub fn read_sign_in(recipe: &Recipe, stdout: &[u8]) -> Result<Option<SignedIn>, RegistryError> {
    let probe: &SignInProbe = &recipe.sign_in.probe;
    let Some(text) = text(stdout) else {
        return Ok(None);
    };
    if let Some(pointer) = &probe.signed_in_pointer {
        let Ok(document) = serde_json::from_str::<Value>(text.trim()) else {
            return Ok(None);
        };
        let Some(Value::Bool(signed_in)) = document.pointer(pointer) else {
            return Ok(None);
        };
        let method = probe
            .method_pointer
            .as_ref()
            .and_then(|pointer| document.pointer(pointer))
            .and_then(Value::as_str)
            .and_then(disclosable);
        return Ok(Some(SignedIn {
            signed_in: *signed_in,
            method: method.filter(|_| *signed_in),
        }));
    }
    let Some(signed_in_pattern) = &probe.signed_in_pattern else {
        return Err(RegistryError(format!(
            "recipes.json: {} has a sign-in probe with neither a pointer nor a pattern",
            recipe.name
        )));
    };
    let signed_in = compile(recipe, signed_in_pattern)?.is_match(&text);
    let method = match &probe.method_pattern {
        Some(pattern) if signed_in => compile(recipe, pattern)?
            .captures(&text)
            .and_then(|captures| captures.name("method"))
            .and_then(|method| disclosable(method.as_str())),
        _ => None,
    };
    Ok(Some(SignedIn { signed_in, method }))
}

/// A method name short and plain enough to show; anything else is withheld.
fn disclosable(method: &str) -> Option<String> {
    let method = method.trim();
    let plain = !method.is_empty()
        && method.chars().count() <= MAX_METHOD_CHARS
        && method.chars().all(|c| c.is_ascii_graphic() || c == ' ')
        && !method.contains('@');
    plain.then(|| method.to_owned())
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;
    use std::path::PathBuf;

    use super::*;
    use crate::process::testing::{ShellGroups, held_until, kill, written_pid};
    use crate::recipes;

    fn recipe(name: &str) -> &'static Recipe {
        recipes::recipe(name).unwrap().unwrap()
    }

    #[test]
    fn a_version_is_the_group_of_the_first_matching_line() {
        let claude = recipe("claude-code");
        assert_eq!(
            read_version(claude, b"2.1.273 (Claude Code)\n").unwrap(),
            Some("2.1.273".to_owned())
        );
        assert_eq!(
            read_version(claude, b"note: update available\r\n2.2.0 (Claude Code)\r\n").unwrap(),
            Some("2.2.0".to_owned())
        );
        assert_eq!(read_version(claude, b"claude 2.1.273\n").unwrap(), None);
        assert_eq!(read_version(claude, b"\xff\xfe").unwrap(), None);
        assert_eq!(
            read_version(recipe("codex"), b"codex-cli 0.154.0\n").unwrap(),
            Some("0.154.0".to_owned())
        );
    }

    #[test]
    fn a_pointer_probe_reports_the_state_and_withholds_what_could_name_the_account() {
        let claude = recipe("claude-code");
        let signed_in = br#"{"loggedIn": true, "authMethod": "claude.ai", "email": "person@example.com", "orgName": "Example"}"#;
        assert_eq!(
            read_sign_in(claude, signed_in).unwrap(),
            Some(SignedIn {
                signed_in: true,
                method: Some("claude.ai".to_owned())
            })
        );
        let named = br#"{"loggedIn": true, "authMethod": "person@example.com"}"#;
        assert_eq!(read_sign_in(claude, named).unwrap().unwrap().method, None);
        assert_eq!(
            read_sign_in(claude, br#"{"loggedIn": false}"#).unwrap(),
            Some(SignedIn {
                signed_in: false,
                method: None
            })
        );
        assert_eq!(read_sign_in(claude, b"Not logged in").unwrap(), None);
        assert_eq!(
            read_sign_in(claude, br#"{"loggedIn": "yes"}"#).unwrap(),
            None
        );
    }

    #[test]
    fn a_pattern_probe_reads_the_lines() {
        let codex = recipe("codex");
        assert_eq!(
            read_sign_in(codex, b"Logged in using ChatGPT\n").unwrap(),
            Some(SignedIn {
                signed_in: true,
                method: Some("ChatGPT".to_owned())
            })
        );
        assert_eq!(
            read_sign_in(codex, b"Not logged in\n").unwrap(),
            Some(SignedIn {
                signed_in: false,
                method: None
            })
        );
        let long = format!("Logged in using {}\n", "x".repeat(MAX_METHOD_CHARS + 1));
        assert_eq!(
            read_sign_in(codex, long.as_bytes())
                .unwrap()
                .unwrap()
                .method,
            None
        );
    }

    fn scratch(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "overcoil-engine-probe-{name}-{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn script(dir: &std::path::Path, body: &str) -> PathBuf {
        let path = dir.join("program");
        overcoil_fixtures::executable::write(&path, &format!("#!/bin/sh\n{body}"), 0o755).unwrap();
        path
    }

    fn groups() -> Arc<dyn Groups> {
        Arc::new(ShellGroups)
    }

    /// Whether the process whose ID the program wrote to `file` still exists.
    fn alive(file: &std::path::Path) -> bool {
        let pid = std::fs::read_to_string(file).unwrap();
        kill("0", pid.trim())
    }

    fn invocation(executable: PathBuf, env: BTreeMap<String, String>) -> Invocation {
        Invocation {
            executable,
            args: vec!["--version".to_owned()],
            cwd: PathBuf::from("/"),
            env,
        }
    }

    #[tokio::test]
    async fn a_probe_reads_standard_output_alone_with_exactly_its_environment() {
        let dir = scratch("output");
        let program = script(
            &dir,
            "echo \"$1 $PROBE_VAR ${HOME:-unset}\"; echo secret >&2; read line; echo \"read:$line\"; exit 3\n",
        );
        let env = BTreeMap::from([("PROBE_VAR".to_owned(), "given".to_owned())]);
        let probed = run(&invocation(program, env), groups()).await.unwrap();
        assert_eq!(
            String::from_utf8(probed.stdout).unwrap(),
            "--version given unset\nread:\n"
        );
        assert_eq!(probed.exit_code, Some(3));
        assert!(!probed.truncated);
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[tokio::test]
    async fn a_probe_is_bounded_in_output_and_refused_a_protected_environment() {
        let dir = scratch("bounds");
        let program = script(&dir, "yes overcoil\n");
        let probed = run(&invocation(program.clone(), BTreeMap::new()), groups())
            .await
            .unwrap();
        assert_eq!(probed.stdout.len(), MAX_PROBE_OUTPUT);
        assert!(probed.truncated);
        let hostile = BTreeMap::from([("BASH_ENV".to_owned(), "/tmp/rc".to_owned())]);
        assert!(matches!(
            run(&invocation(program, hostile), groups()).await,
            Err(ProbeError::Spawn(_))
        ));
        let missing = run(&invocation(dir.join("absent"), BTreeMap::new()), groups()).await;
        assert!(matches!(missing, Err(ProbeError::Spawn(_))));
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[tokio::test]
    async fn a_probe_leaves_no_process_in_its_group() {
        let dir = scratch("leftover");
        let pid = dir.join("child.pid");
        let program = script(
            &dir,
            &format!(
                "sleep 30 >/dev/null 2>&1 &\necho $! > '{}'\necho 1.0\n",
                pid.display()
            ),
        );
        let probed = run(&invocation(program, BTreeMap::new()), groups())
            .await
            .unwrap();
        assert_eq!(probed.stdout, b"1.0\n");
        assert!(!alive(&pid), "the probe's background process was stopped");
        std::fs::remove_dir_all(dir).unwrap();
    }

    /// The bound is held until the program has started its child and written the child's ID, so
    /// the stop always finds the child in the group.
    #[tokio::test(start_paused = true)]
    async fn a_probe_that_outlasts_its_bound_is_stopped_with_its_group() {
        let dir = scratch("timeout");
        let pid = dir.join("child.pid");
        // The child keeps standard output open, so reading alone would wait for it.
        let program = script(
            &dir,
            &format!("sleep 30 &\necho $! > '{}'\nwait\n", pid.display()),
        );
        let invocation = invocation(program, BTreeMap::new());
        let probe = run_within(&invocation, groups(), Duration::from_millis(300));
        let probed = held_until(probe, || written_pid(&pid).is_some()).await;
        assert_eq!(probed, Err(ProbeError::TimedOut));
        assert!(!alive(&pid), "the probe's child was stopped with its group");
        std::fs::remove_dir_all(dir).unwrap();
    }
}
