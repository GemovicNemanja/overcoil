//! The walking skeleton, end to end: a proposal is refused, the app's approval-channel client
//! admits it under `confirm`, the CLI requests a run, the app's client reads it from
//! `run.pending` and confirms it with the fingerprint it showed, and the CLI reads its result.
//! Beside it, the app's profile decisions reach the same runtime in the form it reads.
//!
//! The test at the top runs everywhere, with the runtime in this process behind a verifier
//! that accepts this process as the app. The `macos` module does the same through the signed
//! executables: `overcoil serve` as a subprocess, and `overcoil-approve` as the backend the
//! runtime's real peer check admits.

#![cfg(debug_assertions)]

use crate::support;

use std::sync::Arc;
use std::time::{Duration, Instant};

use overcoil_app::approval::ApprovalClient;
use overcoil_cli::{Environment, Host};
use overcoil_protocol::decisions::{
    AdmissionDecision, ConfirmRunChoice, DECISION_ADMIT, DecisionChallengeParams,
    DecisionConfirmRunParams, RunAnswer,
};
use overcoil_protocol::ops::{ClientKind, RunPolicy, RunState};
use overcoil_protocol::presence::{PresenceAssertion, PresenceMethod};
use serde_json::{Map, Value, json};
use support::runtime::{AcceptingVerifier, Fixture};
use support::{Captured, base_command, cli};

/// The CLI as the built-in principal, polling a run to its end, and the checks every layer
/// of the skeleton makes.
#[cfg(test)]
mod helpers {
    use super::*;

    pub fn local() -> Environment {
        Environment {
            client: Some("local".to_owned()),
            run_context: None,
        }
    }

    pub fn run(args: &[&str], stdin: &[u8], host: &Host) -> Captured {
        cli(args, stdin, &local(), host)
    }

    /// Polls `run status` until the run is terminal.
    pub fn wait_terminal(host: &Host, run_id: &str) -> Captured {
        let started = Instant::now();
        loop {
            let captured = run(&["--json", "run", "status", run_id], b"", host);
            let document = captured.document();
            assert_eq!(captured.code, 0, "{document:?}");
            let state = document.state.clone().unwrap();
            if overcoil_cli::document::TERMINAL_STATES.contains(&state.as_str()) {
                return captured;
            }
            assert!(
                started.elapsed() < Duration::from_secs(20),
                "the run {run_id} never ended"
            );
            std::thread::sleep(Duration::from_millis(50));
        }
    }

    /// Before the admission: the run is refused at the gate, recorded as rejected, and the
    /// refusal names it.
    pub fn assert_refused_before_approval(host: &Host) {
        let refused = run(
            &[
                "--json",
                "run",
                "base-command",
                "--param",
                "word=hi",
                "--request-id",
                "before-1",
            ],
            b"",
            host,
        );
        let document = refused.document();
        assert_eq!(refused.code, 6, "{document:?}");
        assert!(!document.ok);
        let error = document.error.unwrap();
        assert_eq!(error.code, "not_approved");
        let run_id = document.run_id.expect("the refusal names the rejected run");
        assert_eq!(error.details["run_id"], run_id);
        let rejected = run(&["--json", "run", "status", &run_id], b"", host);
        assert_eq!(rejected.code, 0);
        assert_eq!(rejected.document().state.as_deref(), Some("rejected"));
    }

    /// Waits until `run.pending`, read by `pending`, lists the run (any run when `run_id` is
    /// none), then answers it with `confirm` and the fingerprint that listing showed.
    pub fn confirm_when_pending(
        run_id: Option<&str>,
        mut pending: impl FnMut() -> Vec<(String, String)>,
        mut confirm: impl FnMut(&str, &str),
    ) {
        let started = Instant::now();
        loop {
            let listed = pending();
            if let Some((found, fingerprint)) = listed
                .iter()
                .find(|(found, _)| run_id.is_none_or(|id| found == id))
            {
                confirm(found, fingerprint);
                return;
            }
            assert!(
                started.elapsed() < Duration::from_secs(20),
                "no run became pending"
            );
            std::thread::sleep(Duration::from_millis(50));
        }
    }

    /// After the admission: `run` is accepted and waits for its confirmation, which `confirm`
    /// gives through the app's client; `run status`, `run output` and `run --wait` read the
    /// result back.
    pub fn assert_runs_and_reads_back(host: &Host, confirm: &(dyn Fn(Option<&str>) + Sync)) {
        let requested = run(
            &[
                "--json",
                "run",
                "base-command",
                "--param",
                "word=hi",
                "--request-id",
                "after-1",
            ],
            b"",
            host,
        );
        let document = requested.document();
        assert_eq!(document.command, "run");
        assert!(document.ok, "{document:?}");
        assert_eq!(document.request_id.as_deref(), Some("after-1"));
        assert_eq!(document.deduplicated, Some(false));
        // A `confirm` admission makes the request wait for the person; the document says so.
        assert_eq!(requested.code, 7, "{document:?}");
        assert_eq!(document.state.as_deref(), Some("awaiting_confirmation"));
        assert_eq!(document.next_step.unwrap().action, "wait_for_person");
        let run_id = document.run_id.clone().unwrap();
        assert_eq!(document.result.unwrap()["command"]["name"], "base-command");
        let waiting = run(&["--json", "run", "status", &run_id], b"", host);
        assert_eq!(
            waiting.document().state.as_deref(),
            Some("awaiting_confirmation"),
            "nothing but the app moves it on"
        );
        confirm(Some(&run_id));

        let status = wait_terminal(host, &run_id);
        let document = status.document();
        assert_eq!(document.command, "run status");
        assert_eq!(document.state.as_deref(), Some("succeeded"));
        assert_eq!(document.run_id.as_deref(), Some(run_id.as_str()));
        let record = &document.result.unwrap()["run"];
        assert_eq!(record["command"]["name"], "base-command");
        assert_eq!(record["inputs"], json!({"word": "hi"}));
        assert_eq!(record["process_outcome"]["exit_code"], 0);
        assert_eq!(record["request_id"], "after-1");

        let output = run(&["--json", "run", "output", &run_id], b"", host);
        let document = output.document();
        assert_eq!(output.code, 0);
        assert_eq!(document.command, "run output");
        let result = document.result.unwrap();
        assert_eq!(result["chunks"][0]["stream"], "stdout");
        assert_eq!(result["chunks"][0]["data"], "hi");
        assert_eq!(result["complete"], true);
        let human = run(&["run", "output", &run_id], b"", host);
        assert_eq!(human.code, 0, "{}", human.stderr_text());
        assert_eq!(human.stdout_text(), "hi");

        // `run --wait` blocks until the run ends, while the person confirms it in the app.
        let waited = std::thread::scope(|scope| {
            scope.spawn(|| confirm(None));
            run(
                &[
                    "--json",
                    "run",
                    "base-command",
                    "--param",
                    "word=bye",
                    "--wait",
                ],
                b"",
                host,
            )
        });
        let document = waited.document();
        assert_eq!(waited.code, 0, "{document:?}");
        assert_eq!(document.state.as_deref(), Some("succeeded"));
        let record = &document.result.unwrap()["run"];
        assert_eq!(record["inputs"], json!({"word": "bye"}));
        assert_eq!(record["process_outcome"]["exit_code"], 0);
    }

    /// The proposal the catalogue lists, and the digests its admission must name.
    pub fn proposal(listing: &Map<String, Value>) -> (String, String) {
        let items = listing["items"].as_array().expect("a listing");
        assert_eq!(items.len(), 1, "{items:?}");
        assert_eq!(items[0]["name"], "base-command");
        let id = items[0]["id"].as_str().unwrap().to_owned();
        let state = items[0]["review_state"].as_str().unwrap().to_owned();
        (id, state)
    }
}

use helpers::*;

/// The skeleton with the runtime in this process: the verifier behind the platform interface
/// accepts this process as the app, and `ApprovalClient` admits the proposal under `confirm`.
#[test]
fn an_approval_through_the_channel_turns_a_refusal_into_a_result() {
    let mut fixture = Fixture::new();
    // `run: touch_id`, so every run waits for the person's confirmation in the app.
    let asking = String::from_utf8(base_command())
        .unwrap()
        .replace("risk: low\n", "risk: low\nrun: touch_id\n");
    fixture.command("base", asking.as_bytes(), None);
    fixture.peer_verifier = Arc::new(AcceptingVerifier);
    fixture.start();
    let host = fixture.host();

    assert_refused_before_approval(&host);

    // The app's client, on the approval endpoint, sees the proposal and admits it.
    let socket = fixture.running.as_ref().unwrap().approval_socket();
    let uid = overcoil_runtime::platform::current_uid();
    let mut app = ApprovalClient::connect(&socket, uid, "test").unwrap();
    assert_eq!(app.principal().kind, ClientKind::App);
    assert!(app.operations().iter().any(|op| op == DECISION_ADMIT));
    let listing = app.call("command.list", json!({})).unwrap();
    let (id, state) = proposal(&listing);
    assert_eq!(state, "proposed");
    let shown = app.call("command.show", json!({"command": id})).unwrap();
    let digest = |member: &str| shown[member].as_str().unwrap().to_owned();
    let decision = AdmissionDecision {
        command_id: id.clone(),
        executable_digest: digest("executable_digest"),
        schema_digest: digest("schema_digest"),
        policy: RunPolicy::Confirm,
        scope: None,
        target: None,
        profiles: Vec::new(),
        secret_grants: Vec::new(),
        examples_override: false,
        children: None,
        step_grants: None,
        approve_children: Vec::new(),
        reacknowledge: Vec::new(),
    };
    // One tap: the challenge, and the assertion the person's Touch ID gives for it.
    let challenge = app.challenge(&decision).unwrap().challenge;
    let presence = PresenceAssertion {
        presence_assertion: challenge.presence_assertion,
        challenge: challenge.challenge,
        decision_fingerprint: challenge.decision_fingerprint,
        method: PresenceMethod::Biometry,
        authenticated_at: challenge.issued_at,
    };
    let admitted = app.admit(&decision, Some(presence)).unwrap();
    assert_eq!(admitted.generation, 1);
    assert_eq!(admitted.decision_fingerprint.len(), 64);
    let listing = app.call("command.list", json!({})).unwrap();
    assert_eq!(proposal(&listing), (id, "approved".to_owned()));
    drop(app);

    // The person confirms each run in the app, over a connection of its own.
    let confirm = |run_id: Option<&str>| {
        let mut app = ApprovalClient::connect(&socket, uid, "test").unwrap();
        confirm_when_pending(
            run_id,
            || {
                app.pending()
                    .unwrap()
                    .runs
                    .into_iter()
                    .map(|run| (run.run_id, run.invocation_fingerprint))
                    .collect()
            },
            |found, fingerprint| {
                // The run is `touch_id`, so the answer carries the assertion the person's Touch
                // ID gives for the challenge that names the run and the invocation.
                let mut app = ApprovalClient::connect(&socket, uid, "test").unwrap();
                let challenge = app
                    .challenge_for(&DecisionChallengeParams::confirm_run(ConfirmRunChoice {
                        run_id: found.to_owned(),
                        invocation_fingerprint: fingerprint.to_owned(),
                    }))
                    .unwrap()
                    .challenge;
                let presence = PresenceAssertion {
                    presence_assertion: challenge.presence_assertion,
                    challenge: challenge.challenge,
                    decision_fingerprint: challenge.decision_fingerprint,
                    method: PresenceMethod::Biometry,
                    authenticated_at: challenge.issued_at,
                };
                let answered = app
                    .confirm_run(&DecisionConfirmRunParams {
                        run_id: found.to_owned(),
                        answer: RunAnswer::Confirm,
                        invocation_fingerprint: fingerprint.to_owned(),
                        target: None,
                        presence: Some(presence),
                    })
                    .unwrap();
                assert_eq!(answered.state, RunState::Queued);
            },
        );
    };
    assert_runs_and_reads_back(&host, &confirm);
    fixture.stop();
}

/// The skeleton through the signed executables, on a Mac with the owner's identity. Without
/// `OC_SIGN_IDENTITY` only the ad-hoc refusal runs, since a cargo-built binary carries no team.
#[cfg(target_os = "macos")]
mod macos {
    use std::io::Read;
    use std::path::{Path, PathBuf};
    use std::process::{Child, Command, Stdio};
    use std::time::{Duration, Instant};

    use super::*;

    /// The signed `overcoil serve` as a subprocess, stopped when dropped if it is still running.
    #[cfg(test)]
    mod signed {
        use super::*;

        /// The test executable lives in `target/<profile>/deps`; the workspace's binaries sit
        /// beside its parent.
        pub fn target_dir() -> PathBuf {
            let exe = std::env::current_exe().unwrap();
            exe.parent().unwrap().parent().unwrap().to_path_buf()
        }

        pub fn repo_root() -> PathBuf {
            Path::new(env!("CARGO_MANIFEST_DIR"))
                .parent()
                .unwrap()
                .parent()
                .unwrap()
                .to_path_buf()
        }

        pub struct Serve {
            child: Option<Child>,
        }

        impl Serve {
            /// `keychain` is a keychain file for the chain key and head, so the signed runtime
            /// never writes the login keychain.
            pub fn spawn(binary: &Path, fixture: &Fixture, keychain: &Path) -> Self {
                let child = Command::new(binary)
                    .arg("serve")
                    .arg("--support")
                    .arg(&fixture.support)
                    .arg("--root")
                    .arg(format!("fixtures={}", fixture.root.display()))
                    .arg("--keychain")
                    .arg(keychain)
                    .env_clear()
                    .stdin(Stdio::null())
                    .stdout(Stdio::piped())
                    .stderr(Stdio::piped())
                    .spawn()
                    .unwrap();
                Self { child: Some(child) }
            }

            /// Waits until the runtime says it is ready on the protocol socket, or returns how
            /// it exited. It binds the socket before restart recovery finishes, and says
            /// `starting` until then.
            pub fn wait_for_socket(&mut self, socket: &Path) -> Result<(), String> {
                let started = Instant::now();
                let child = self.child.as_mut().unwrap();
                while started.elapsed() < Duration::from_secs(20) {
                    if socket.exists() && support::runtime::says_ready(socket) {
                        return Ok(());
                    }
                    if let Some(status) = child.try_wait().unwrap() {
                        let mut stderr = String::new();
                        if let Some(mut pipe) = child.stderr.take() {
                            let _ = pipe.read_to_string(&mut stderr);
                        }
                        return Err(format!("exited with {status}: {stderr}"));
                    }
                    std::thread::sleep(Duration::from_millis(50));
                }
                Err("the runtime did not bind its socket in time".to_owned())
            }

            /// Sends an interrupt and returns the exit status with what stderr held.
            pub fn interrupt(mut self) -> (Option<i32>, String, Vec<u8>) {
                let child = self.child.take().unwrap();
                let sent = Command::new("kill")
                    .arg("-INT")
                    .arg(child.id().to_string())
                    .status()
                    .unwrap();
                assert!(sent.success());
                let output = child.wait_with_output().unwrap();
                (
                    output.status.code(),
                    String::from_utf8_lossy(&output.stderr).into_owned(),
                    output.stdout,
                )
            }
        }

        impl Drop for Serve {
            fn drop(&mut self) {
                if let Some(mut child) = self.child.take() {
                    let _ = child.kill();
                    let _ = child.wait();
                }
            }
        }

        pub fn backend(binary: &Path, support: &Path, args: &[&str]) -> (bool, String, String) {
            let output = Command::new(binary)
                .arg("--support")
                .arg(support)
                .args(args)
                .env_clear()
                .stdin(Stdio::null())
                .output()
                .unwrap();
            (
                output.status.success(),
                String::from_utf8_lossy(&output.stdout).into_owned(),
                String::from_utf8_lossy(&output.stderr).into_owned(),
            )
        }
    }

    use signed::*;

    #[test]
    #[ignore]
    fn a_signed_runtime_and_backend_carry_an_approval_to_a_result() {
        let fixture = Fixture::new();
        // The file only: the signed runtime registers the root itself, in a chain signed with
        // the key it keeps in the disposable keychain below.
        std::fs::write(fixture.root.join("base.md"), base_command()).unwrap();
        let keychain =
            overcoil_platform_macos::keychain::DisposableKeychain::create(&fixture.temp.base)
                .expect("a keychain file in the test's own directory");
        let host = fixture.host();
        let socket = overcoil_cli::client::protocol_socket(&fixture.support);
        let built_cli = PathBuf::from(env!("CARGO_BIN_EXE_overcoil"));
        let built_approve = target_dir().join("overcoil-approve");
        assert!(
            built_approve.exists(),
            "{} is built by the workspace test build",
            built_approve.display()
        );

        // The binary cargo built is ad-hoc signed: no team, so `serve` refuses before binding.
        let mut refused = Serve::spawn(&built_cli, &fixture, keychain.path());
        let reason = refused.wait_for_socket(&socket).unwrap_err();
        assert!(
            reason.contains("runtime_start_failed") && reason.contains("team identifier"),
            "an ad-hoc runtime refuses to serve: {reason}"
        );
        assert!(!socket.exists(), "nothing was bound");
        drop(refused);

        let Ok(identity) = std::env::var("OC_SIGN_IDENTITY") else {
            eprintln!(
                "not run: the signed path needs OC_SIGN_IDENTITY, the Apple Development identity name"
            );
            return;
        };

        // Copies of the CLI and the backend, each signed once by the script: the CLI as the
        // runtime, since `overcoil serve` is the runtime in the foreground, and the backend as
        // the app.
        let overcoil = fixture.temp.path("overcoil");
        let approve = fixture.temp.path("overcoil-approve");
        std::fs::copy(&built_cli, &overcoil).unwrap();
        std::fs::copy(&built_approve, &approve).unwrap();
        let signed = Command::new(repo_root().join("scripts/sign-debug-backend.sh"))
            .arg(&overcoil)
            .arg(&approve)
            .env("OC_SIGN_IDENTITY", &identity)
            .stdin(Stdio::null())
            .output()
            .unwrap();
        assert!(
            signed.status.success(),
            "signing: {}",
            String::from_utf8_lossy(&signed.stderr)
        );

        let mut serve = Serve::spawn(&overcoil, &fixture, keychain.path());
        serve.wait_for_socket(&socket).unwrap();

        assert_refused_before_approval(&host);

        // The signed backend passes the runtime's peer check, lists the proposal and admits it.
        let (ok, stdout, stderr) = backend(&approve, &fixture.support, &["list"]);
        assert!(ok, "list: {stderr}");
        let listing: Map<String, Value> = serde_json::from_str(&stdout).unwrap();
        let (id, state) = proposal(&listing);
        assert_eq!(state, "proposed");
        let (ok, stdout, stderr) = backend(
            &approve,
            &fixture.support,
            &["approve", &id, "--policy", "confirm"],
        );
        assert!(ok, "approve: {stderr}");
        let admitted: Value = serde_json::from_str(&stdout).unwrap();
        assert_eq!(admitted["generation"], 1);
        let (ok, stdout, stderr) = backend(&approve, &fixture.support, &["list"]);
        assert!(ok, "list: {stderr}");
        let listing: Map<String, Value> = serde_json::from_str(&stdout).unwrap();
        assert_eq!(proposal(&listing), (id, "approved".to_owned()));

        // The signed backend reads each waiting run and confirms it with the fingerprint shown.
        let confirm = |run_id: Option<&str>| {
            confirm_when_pending(
                run_id,
                || {
                    let (ok, stdout, stderr) = backend(&approve, &fixture.support, &["pending"]);
                    assert!(ok, "pending: {stderr}");
                    let listed: Value = serde_json::from_str(&stdout).unwrap();
                    listed["runs"]
                        .as_array()
                        .unwrap()
                        .iter()
                        .map(|run| {
                            (
                                run["run_id"].as_str().unwrap().to_owned(),
                                run["invocation_fingerprint"].as_str().unwrap().to_owned(),
                            )
                        })
                        .collect()
                },
                |found, fingerprint| {
                    let (ok, stdout, stderr) = backend(
                        &approve,
                        &fixture.support,
                        &["confirm", found, "--fingerprint", fingerprint],
                    );
                    assert!(ok, "confirm: {stderr}");
                    let answered: Value = serde_json::from_str(&stdout).unwrap();
                    assert_eq!(answered["state"], "queued");
                },
            );
        };
        assert_runs_and_reads_back(&host, &confirm);

        // An interrupt stops the signed runtime cleanly, and the socket goes with it.
        let (code, stderr, stdout) = serve.interrupt();
        assert_eq!(code, Some(0), "{stderr}");
        assert!(stderr.contains("serving"), "{stderr}");
        assert!(stdout.is_empty(), "serve writes nothing to stdout");
        assert!(!socket.exists(), "the socket is removed at shutdown");
        let gone = run(&["--json", "run", "status", "run_x"], b"", &host);
        assert_eq!(gone.code, 8);
        assert_eq!(
            gone.document().error.unwrap().details["reason"],
            "socket_missing"
        );
    }
}
