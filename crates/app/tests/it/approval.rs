//! The approval-channel client against a fake approval endpoint: the client-side checks, the
//! hello that carries the app principal, a decision's round trip, and the runtime's rejection
//! frame. The runtime itself is not started here; the `runtime` crate's tests prove the
//! endpoint, and the `macos` module below proves the two together on a signed build.

use std::fs;
use std::io::{Read, Write};
use std::os::unix::fs::{DirBuilderExt, MetadataExt};
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::thread::JoinHandle;
use std::time::Duration;

use overcoil_app::approval::{ApprovalClient, ClientError, UnavailableReason, check_endpoint};
use overcoil_protocol::decisions::{
    AdmissionDecision, DECISION_ADMIT, DecisionConfirmRunParams, HUMAN_DECISIONS, RunAnswer,
};
use overcoil_protocol::frame;
use overcoil_protocol::ops::RunPolicy;
use overcoil_protocol::presence::{PresenceAssertion, PresenceMethod};
use overcoil_protocol::starting::StartingRetry;
use serde_json::{Map, Value, json};

#[cfg(test)]
mod helpers {
    use super::*;

    /// A short-lived directory whose socket path fits the address limit.
    pub struct Temp(pub PathBuf);

    impl Temp {
        pub fn new() -> Self {
            static COUNTER: AtomicUsize = AtomicUsize::new(0);
            let path = std::env::temp_dir().join(format!(
                "oca{}-{}",
                std::process::id() % 100_000,
                COUNTER.fetch_add(1, Ordering::Relaxed)
            ));
            let _ = fs::remove_dir_all(&path);
            fs::DirBuilder::new().mode(0o700).create(&path).unwrap();
            Self(path)
        }

        pub fn socket(&self) -> PathBuf {
            self.0.join("approval.sock")
        }

        /// The user this test runs as, read from a directory it created.
        pub fn own_uid(&self) -> u32 {
            fs::metadata(&self.0).unwrap().uid()
        }
    }

    impl Drop for Temp {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    pub fn read_frame(stream: &mut UnixStream) -> Option<Map<String, Value>> {
        let mut prefix = [0u8; 4];
        stream.read_exact(&mut prefix).ok()?;
        let length = u32::from_be_bytes(prefix) as usize;
        let mut payload = vec![0u8; length];
        stream.read_exact(&mut payload).ok()?;
        frame::payload_object(&payload).ok()
    }

    pub fn write_frame(stream: &mut UnixStream, value: &Value) {
        let bytes = frame::encode(value.to_string().as_bytes()).unwrap();
        stream.write_all(&bytes).unwrap();
    }

    pub fn response(id: Value, result: Value) -> Value {
        json!({"protocol": 1, "type": "response", "id": id, "ok": true, "result": result})
    }

    pub fn error(id: Value, code: &str) -> Value {
        json!({"protocol": 1, "type": "response", "id": id, "ok": false, "error": {
            "code": code, "message": "fake", "field": null, "spans": [], "diagnostics": [],
            "retryable": false, "next_step": null, "details": {}
        }})
    }

    pub fn hello_result() -> Value {
        json!({
            "selected_version": 1,
            "session_id": "ses_00000000000000000000000000",
            "runtime_version": "fake",
            "state": "ready",
            "challenge": null,
            "principal": {
                "principal_id": "prn_00000000000000000000000000",
                "name": "app", "kind": "app", "display_name": "Overcoil",
                "capabilities": ["catalogue.read"], "writable_roots": []
            },
            "operations": HUMAN_DECISIONS.to_vec(),
            "limits": {"max_frame_bytes": 8388608, "max_in_flight": 32, "max_subscriptions": 16, "max_page_limit": 200}
        })
    }

    /// One step of a fake endpoint's script: the request it received, and the frame to send
    /// back, or none to close.
    pub type Step = Box<dyn FnOnce(&Map<String, Value>) -> Option<Value> + Send>;

    /// A fake endpoint that answers one connection with the given script.
    pub fn serve(path: &Path, script: Vec<Step>) -> JoinHandle<Vec<Map<String, Value>>> {
        let listener = UnixListener::bind(path).unwrap();
        std::thread::spawn(move || {
            let (mut stream, _) = listener.accept().unwrap();
            let mut received = Vec::new();
            for step in script {
                let Some(request) = read_frame(&mut stream) else {
                    break;
                };
                let reply = step(&request);
                received.push(request);
                match reply {
                    Some(frame) => write_frame(&mut stream, &frame),
                    None => break,
                }
            }
            received
        })
    }

    pub fn decision() -> AdmissionDecision {
        AdmissionDecision {
            command_id: "4b3a2c1d-0e9f-4a8b-9c7d-6e5f4a3b2c1d".to_owned(),
            executable_digest: "1".repeat(64),
            schema_digest: "2".repeat(64),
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
        }
    }
}

use helpers::*;

#[test]
fn the_client_side_checks_refuse_what_is_not_the_runtime_socket() {
    let temp = Temp::new();
    let uid = temp.own_uid();
    assert_eq!(
        check_endpoint(&temp.socket(), uid),
        Err(UnavailableReason::SocketMissing)
    );
    let long = PathBuf::from(format!("/{}", "x".repeat(103)));
    assert_eq!(
        check_endpoint(&long, uid),
        Err(UnavailableReason::SocketPathTooLong)
    );
    let file = temp.0.join("file.sock");
    fs::write(&file, b"").unwrap();
    assert_eq!(
        check_endpoint(&file, uid),
        Err(UnavailableReason::SocketUntrusted)
    );
    let _listener = UnixListener::bind(temp.socket()).unwrap();
    assert_eq!(check_endpoint(&temp.socket(), uid), Ok(()));
    assert_eq!(
        check_endpoint(&temp.socket(), uid + 1),
        Err(UnavailableReason::SocketUntrusted)
    );
    let link = temp.0.join("link.sock");
    std::os::unix::fs::symlink(temp.socket(), &link).unwrap();
    assert_eq!(
        check_endpoint(&link, uid),
        Err(UnavailableReason::SocketUntrusted)
    );
    match ApprovalClient::connect(&link, uid, "0") {
        Err(ClientError::Unavailable(UnavailableReason::SocketUntrusted)) => {}
        other => panic!("{other:?}"),
    }
}

#[test]
fn a_hello_makes_the_session_the_app_principal_and_a_decision_round_trips() {
    let temp = Temp::new();
    let server = serve(
        &temp.socket(),
        vec![
            Box::new(|request| {
                assert_eq!(request["op"], "session.hello");
                assert_eq!(request["params"]["client"]["kind"], "app");
                assert_eq!(request["params"]["caller"]["run_context"], Value::Null);
                Some(response(request["id"].clone(), hello_result()))
            }),
            Box::new(|request| {
                assert_eq!(request["op"], DECISION_ADMIT);
                assert_eq!(request["params"]["decision"]["policy"], "confirm");
                assert_eq!(request["params"]["presence"], Value::Null);
                Some(response(
                    request["id"].clone(),
                    json!({"seq": 2, "recorded_at": "2026-03-02T09:04:00Z", "generation": 1, "decision_fingerprint": "5".repeat(64)}),
                ))
            }),
            Box::new(|request| {
                assert_eq!(request["op"], "decision.reject");
                Some(error(request["id"].clone(), "command_not_found"))
            }),
        ],
    );
    let mut client = ApprovalClient::connect(&temp.socket(), temp.own_uid(), "0").unwrap();
    assert_eq!(client.principal().name, "app");
    assert_eq!(client.operations(), HUMAN_DECISIONS);
    let admitted = client.admit(&decision(), None).unwrap();
    assert_eq!((admitted.seq, admitted.generation), (2, 1));
    match client.reject("4b3a2c1d-0e9f-4a8b-9c7d-6e5f4a3b2c1d", "no") {
        Err(ClientError::Protocol(error)) => assert_eq!(error.code, "command_not_found"),
        other => panic!("{other:?}"),
    }
    let received = server.join().unwrap();
    assert_eq!(received.len(), 3);
    // Request IDs are distinct and the envelope carries no request_id member.
    assert_ne!(received[0]["id"], received[1]["id"]);
    assert!(received.iter().all(|r| !r.contains_key("request_id")));
}

/// A slot is set and removed in the protocol's shapes, with no assertion, since the client asks
/// for no challenge; the value travels in the set's frame and in no reply.
#[test]
fn a_secret_slot_is_set_and_removed_in_the_protocols_shapes() {
    let temp = Temp::new();
    let server = serve(
        &temp.socket(),
        vec![
            Box::new(|request| Some(response(request["id"].clone(), hello_result()))),
            Box::new(|request| {
                assert_eq!(request["op"], "decision.secret_set");
                assert_eq!(
                    request["params"],
                    json!({"slot": "fake_slot", "value": "fake-value-0e7a", "presence": null})
                );
                Some(response(
                    request["id"].clone(),
                    json!({"slot": "fake_slot", "replaced": false, "created_at": "2026-03-02T09:04:00Z", "rotated_at": "2026-03-02T09:04:00Z"}),
                ))
            }),
            Box::new(|request| {
                assert_eq!(request["op"], "decision.secret_remove");
                assert_eq!(
                    request["params"],
                    json!({"slot": "fake_slot", "presence": null})
                );
                Some(response(
                    request["id"].clone(),
                    json!({"slot": "fake_slot", "removed_at": "2026-03-02T09:05:00Z", "grants": [
                        {"command_id": "4b3a2c1d-0e9f-4a8b-9c7d-6e5f4a3b2c1d", "variable": "TOKEN", "executable_digest": "0".repeat(64)}
                    ]}),
                ))
            }),
        ],
    );
    let mut client = ApprovalClient::connect(&temp.socket(), temp.own_uid(), "0").unwrap();
    let set = client
        .set_secret("fake_slot", "fake-value-0e7a", None)
        .unwrap();
    assert!(!set.replaced);
    assert!(!format!("{set:?}").contains("fake-value-0e7a"));
    let removed = client.remove_secret("fake_slot", None).unwrap();
    assert_eq!(removed.grants[0].variable, "TOKEN");
    assert_eq!(server.join().unwrap().len(), 3);
}

#[test]
fn a_root_is_registered_and_removed_and_notifications_asked_in_the_protocols_shapes() {
    let temp = Temp::new();
    let root_id = "root_01j8x3n1b3c5d7e9f1g3h5j7k9";
    let entry = json!({"root_id": root_id, "name": "commands", "path": "/Users/fake/Overcoil",
        "state": "available", "registered_at": "2026-03-02T09:04:00Z", "writable": false});
    let result_entry = entry.clone();
    let server = serve(
        &temp.socket(),
        vec![
            Box::new(|request| Some(response(request["id"].clone(), hello_result()))),
            Box::new(move |request| {
                assert_eq!(request["op"], "decision.register_root");
                assert_eq!(
                    request["params"],
                    json!({"root_id": root_id,
                        "decision": {"name": "commands", "path": "/Users/fake/Overcoil", "create": true},
                        "example": true, "settings_file": true, "presence": null})
                );
                Some(response(
                    request["id"].clone(),
                    json!({"seq": 2, "recorded_at": "2026-03-02T09:04:00Z", "root": result_entry,
                        "created": true, "example": "print-message.md",
                        "settings_file": "/Users/fake/Overcoil/overcoil.yaml",
                        "decision_fingerprint": "0".repeat(64)}),
                ))
            }),
            Box::new(move |request| {
                assert_eq!(request["op"], "decision.remove_root");
                assert_eq!(request["params"], json!({"root_id": root_id}));
                Some(response(
                    request["id"].clone(),
                    json!({"seq": 3, "recorded_at": "2026-03-02T09:05:00Z", "root_id": root_id}),
                ))
            }),
            Box::new(|request| {
                assert_eq!(request["op"], "decision.request_notifications");
                assert_eq!(request["params"], json!({}));
                Some(response(
                    request["id"].clone(),
                    json!({"notifications": "not_asked"}),
                ))
            }),
        ],
    );
    let mut client = ApprovalClient::connect(&temp.socket(), temp.own_uid(), "0").unwrap();
    let decision = overcoil_protocol::decisions::RootDecision {
        name: "commands".to_owned(),
        path: "/Users/fake/Overcoil".to_owned(),
        create: true,
    };
    let registered = client
        .register_root(root_id, &decision, true, None)
        .unwrap();
    assert!(registered.created);
    assert_eq!(registered.example.as_deref(), Some("print-message.md"));
    assert_eq!(
        registered.settings_file.as_deref(),
        Some("/Users/fake/Overcoil/overcoil.yaml")
    );
    assert_eq!(serde_json::to_value(&registered.root).unwrap(), entry);
    assert_eq!(client.remove_root(root_id, None).unwrap().seq, 3);
    assert_eq!(
        client.request_notifications().unwrap().notifications,
        overcoil_protocol::ops::Notifications::NotAsked
    );
    assert_eq!(server.join().unwrap().len(), 4);
}

#[test]
fn a_pending_run_is_read_and_answered_with_the_fingerprint_it_showed() {
    let temp = Temp::new();
    let fingerprint = "a".repeat(64);
    let listed = fingerprint.clone();
    let server = serve(
        &temp.socket(),
        vec![
            Box::new(|request| Some(response(request["id"].clone(), hello_result()))),
            Box::new(move |request| {
                assert_eq!(request["op"], "run.pending");
                assert_eq!(request["params"], json!({}));
                Some(response(
                    request["id"].clone(),
                    json!({"runs": [{
                        "run_id": "run_01j8x4a0b2c4d6e8f0g2h4j6k8",
                        "command": {"id": "4b3a2c1d-0e9f-4a8b-9c7d-6e5f4a3b2c1d", "root": "work", "name": "deploy", "title": "Deploy"},
                        "requested_by": {"principal_id": "prn_01j8x3m0a2b4c6d8e0f2g4h6j8", "name": "cli"},
                        "requested_at": "2026-03-02T10:00:00Z",
                        "expires_at": "2026-03-02T10:05:00Z",
                        "policy": "confirm_target",
                        "run_setting": "touch_id",
                        "inputs": {"target": "prod", "token": "t0ken"},
                        "invocation": {
                            "runner": "argv",
                            "executable": "/usr/bin/printf",
                            "argv": ["/usr/bin/printf", "%s", "prod", "t0ken"],
                            "cwd": "/tmp",
                            "environment": [{"name": "HOME", "source": "baseline"}],
                            "profiles": [],
                            "timeout_seconds": 10
                        },
                        "target": {"kind": "inputs", "params": ["target"]},
                        "invocation_fingerprint": listed
                    }]}),
                ))
            }),
            Box::new(|request| {
                assert_eq!(request["op"], "decision.confirm_run");
                Some(response(
                    request["id"].clone(),
                    json!({
                        "run_id": request["params"]["run_id"],
                        "answer": "confirm",
                        "state": "queued",
                        "answered_at": "2026-03-02T10:00:10Z"
                    }),
                ))
            }),
        ],
    );
    let mut client = ApprovalClient::connect(&temp.socket(), temp.own_uid(), "0").unwrap();
    let pending = client.pending().unwrap();
    let run = &pending.runs[0];
    assert_eq!(run.command.name, "deploy");
    assert_eq!(run.invocation_fingerprint, fingerprint);
    // The run is `touch_id`: the answer carries the assertion the person gave for it, as sent.
    let presence = PresenceAssertion {
        presence_assertion: 1,
        challenge: "MDEyMzQ1Njc4OWFiY2RlZjAxMjM0NTY3ODlhYmNkZWY".to_owned(),
        decision_fingerprint: fingerprint.clone(),
        method: PresenceMethod::Password,
        authenticated_at: "2026-03-02T10:00:05Z".to_owned(),
    };
    let answered = client
        .confirm_run(&DecisionConfirmRunParams {
            run_id: run.run_id.clone(),
            answer: RunAnswer::Confirm,
            invocation_fingerprint: run.invocation_fingerprint.clone(),
            target: None,
            presence: Some(presence),
        })
        .unwrap();
    assert_eq!(answered.state, overcoil_protocol::ops::RunState::Queued);
    let received = server.join().unwrap();
    assert_eq!(
        received[2]["params"],
        json!({
            "run_id": "run_01j8x4a0b2c4d6e8f0g2h4j6k8",
            "answer": "confirm",
            "invocation_fingerprint": fingerprint,
            "target": null,
            "presence": {
                "presence_assertion": 1,
                "challenge": "MDEyMzQ1Njc4OWFiY2RlZjAxMjM0NTY3ODlhYmNkZWY",
                "decision_fingerprint": fingerprint,
                "method": "password",
                "authenticated_at": "2026-03-02T10:00:05Z"
            }
        })
    );
}

#[test]
fn the_rejection_frame_ends_the_attempt() {
    let temp = Temp::new();
    let server = serve(
        &temp.socket(),
        vec![Box::new(|_| {
            Some(error(Value::Null, "approval_channel_rejected"))
        })],
    );
    match ApprovalClient::connect(&temp.socket(), temp.own_uid(), "0") {
        Err(ClientError::Rejected) => {}
        other => panic!("{other:?}"),
    }
    assert_eq!(server.join().unwrap().len(), 1, "only the hello was sent");
}

#[test]
fn a_rejection_the_runtime_buffered_before_closing_is_still_received() {
    let temp = Temp::new();
    let listener = UnixListener::bind(temp.socket()).unwrap();
    let server = std::thread::spawn(move || {
        let (mut stream, _) = listener.accept().unwrap();
        write_frame(
            &mut stream,
            &error(Value::Null, "approval_channel_rejected"),
        );
    });
    let stream = UnixStream::connect(temp.socket()).unwrap();
    // The runtime has written its rejection and closed before the client sets a timeout, sends
    // its hello or reads.
    server.join().unwrap();
    match ApprovalClient::handshake(stream, "0") {
        Err(ClientError::Rejected) => {}
        other => panic!("{other:?}"),
    }
}

#[test]
fn a_runtime_that_closed_with_nothing_buffered_is_reported_as_closed() {
    let temp = Temp::new();
    let listener = UnixListener::bind(temp.socket()).unwrap();
    let server = std::thread::spawn(move || {
        let _ = listener.accept().unwrap();
    });
    let stream = UnixStream::connect(temp.socket()).unwrap();
    server.join().unwrap();
    match ApprovalClient::handshake(stream, "0") {
        Err(ClientError::Unavailable(UnavailableReason::ConnectionClosed)) => {}
        other => panic!("{other:?}"),
    }
}

#[test]
fn a_closed_or_absent_runtime_is_reported_as_unavailable() {
    let temp = Temp::new();
    let server = serve(&temp.socket(), vec![Box::new(|_| None)]);
    match ApprovalClient::connect(&temp.socket(), temp.own_uid(), "0") {
        Err(ClientError::Unavailable(UnavailableReason::ConnectionClosed)) => {}
        other => panic!("{other:?}"),
    }
    server.join().unwrap();
    // The socket path stays after the listener is gone: nothing accepts. Its listener is one only
    // a short-lived child process ever held, for the reason `abandoned_socket` gives.
    let stale = temp.0.join("stale.sock");
    crate::support::abandoned_socket(&stale);
    match ApprovalClient::connect(&stale, temp.own_uid(), "0") {
        Err(ClientError::Unavailable(UnavailableReason::ConnectionRefused)) => {}
        other => panic!("{other:?}"),
    }
}

/// The signed runtime and the signed trusted backend together, on this Mac.
///
/// Without `OC_SIGN_IDENTITY` only the part that needs no certificate runs: the ad-hoc-signed
/// runtime cargo built refuses to serve, because its signature carries no team. With the
/// identity, `scripts/sign-debug-backend.sh` signs copies of both executables, the runtime
/// serves a fixture root, the signed backend lists the proposal, approves it, reads the
/// admission back, and an ad-hoc-signed copy of the backend is refused. The runtime keeps its
/// chain key and head in a keychain file the test creates in its temporary directory and
/// deletes afterwards (`--keychain`, a debug build's option), never in the login keychain. No
/// dialog is expected: `codesign` is bounded, every keychain call is non-interactive, and the
/// approval uses `confirm`, which needs no presence.
#[cfg(target_os = "macos")]
mod macos {
    use std::path::PathBuf;
    use std::process::Command;

    use super::helpers::Temp;
    use signed::*;

    #[cfg(test)]
    mod signed {
        use std::path::{Path, PathBuf};
        use std::process::{Child, Command, Stdio};
        use std::time::{Duration, Instant};

        pub fn target_dir() -> PathBuf {
            // The test executable lives in target/<profile>/deps; the binaries beside it.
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

        pub fn base_command() -> Vec<u8> {
            let manifest = overcoil_fixtures::Manifest::load("format", "valid").unwrap();
            let case = manifest
                .cases
                .iter()
                .find(|case| case.name == "base-command")
                .unwrap();
            manifest.input_bytes(case.input().unwrap()).unwrap()
        }

        pub struct Runtime {
            child: Child,
        }

        impl Drop for Runtime {
            fn drop(&mut self) {
                let _ = self.child.kill();
                let _ = self.child.wait();
            }
        }

        pub fn start_runtime(
            binary: &Path,
            support: &Path,
            root: &Path,
            keychain: &Path,
        ) -> Result<Runtime, String> {
            let mut child = Command::new(binary)
                .arg("--support")
                .arg(support)
                .arg("--root")
                .arg(format!("fixtures={}", root.display()))
                .arg("--keychain")
                .arg(keychain)
                .stdout(Stdio::null())
                .stderr(Stdio::piped())
                .spawn()
                .unwrap();
            let socket = support.join("run").join("approval.sock");
            let started = Instant::now();
            while started.elapsed() < Duration::from_secs(20) {
                if socket.exists() {
                    return Ok(Runtime { child });
                }
                if let Some(status) = child.try_wait().unwrap() {
                    let mut stderr = String::new();
                    if let Some(mut pipe) = child.stderr.take() {
                        use std::io::Read;
                        let _ = pipe.read_to_string(&mut stderr);
                    }
                    return Err(format!("exited with {status}: {stderr}"));
                }
                std::thread::sleep(Duration::from_millis(100));
            }
            let _ = child.kill();
            let _ = child.wait();
            Err("the runtime did not bind its endpoints in time".to_owned())
        }

        pub fn run_backend(binary: &Path, support: &Path, args: &[&str]) -> (bool, String, String) {
            let output = Command::new(binary)
                .arg("--support")
                .arg(support)
                .args(args)
                .output()
                .unwrap();
            (
                output.status.success(),
                String::from_utf8_lossy(&output.stdout).into_owned(),
                String::from_utf8_lossy(&output.stderr).into_owned(),
            )
        }
    }

    #[test]
    #[ignore]
    fn a_signed_backend_approves_and_an_ad_hoc_one_is_refused() {
        let temp = Temp::new();
        let built_runtime = target_dir().join("overcoil-runtime");
        assert!(
            built_runtime.exists(),
            "{} is built by the workspace test build",
            built_runtime.display()
        );
        let built_approve = PathBuf::from(env!("CARGO_BIN_EXE_overcoil-approve"));
        let root = temp.0.join("root");
        std::fs::create_dir(&root).unwrap();
        std::fs::write(root.join("base.md"), base_command()).unwrap();
        let keychain = overcoil_platform_macos::keychain::DisposableKeychain::create(&temp.0)
            .expect("a keychain file in the test's own directory");

        // The runtime cargo built is ad-hoc signed: no team, so it refuses to serve.
        let unsigned_support = temp.0.join("u");
        let refused = match start_runtime(&built_runtime, &unsigned_support, &root, keychain.path())
        {
            Err(refused) => refused,
            Ok(_) => panic!("an ad-hoc-signed runtime served"),
        };
        assert!(
            refused.contains("no team identifier"),
            "an ad-hoc runtime refuses to serve: {refused}"
        );

        let Ok(identity) = std::env::var("OC_SIGN_IDENTITY") else {
            eprintln!(
                "not run: the signed path needs OC_SIGN_IDENTITY, the Apple Development identity name"
            );
            return;
        };

        // Signed copies, each signed once by the script.
        let runtime = temp.0.join("overcoil-runtime");
        let approve = temp.0.join("overcoil-approve");
        std::fs::copy(&built_runtime, &runtime).unwrap();
        std::fs::copy(&built_approve, &approve).unwrap();
        let signed = Command::new(repo_root().join("scripts/sign-debug-backend.sh"))
            .arg(&runtime)
            .arg(&approve)
            .env("OC_SIGN_IDENTITY", &identity)
            .output()
            .unwrap();
        assert!(
            signed.status.success(),
            "signing: {}",
            String::from_utf8_lossy(&signed.stderr)
        );

        let support = temp.0.join("s");
        let _running = start_runtime(&runtime, &support, &root, keychain.path()).unwrap();

        let (ok, stdout, stderr) = run_backend(&approve, &support, &["list"]);
        assert!(ok, "list: {stderr}");
        let listing: serde_json::Value = serde_json::from_str(&stdout).unwrap();
        assert_eq!(listing["items"][0]["review_state"], "proposed");
        let id = listing["items"][0]["id"].as_str().unwrap().to_owned();

        let (ok, stdout, stderr) =
            run_backend(&approve, &support, &["approve", &id, "--policy", "confirm"]);
        assert!(ok, "approve: {stderr}");
        let admitted: serde_json::Value = serde_json::from_str(&stdout).unwrap();
        assert_eq!(admitted["generation"], 1);

        let (ok, stdout, _) = run_backend(&approve, &support, &["list"]);
        assert!(ok);
        let listing: serde_json::Value = serde_json::from_str(&stdout).unwrap();
        assert_eq!(listing["items"][0]["review_state"], "approved");

        // An ad-hoc-signed copy with the app's identifier carries no team and is refused.
        let adhoc = temp.0.join("adhoc-approve");
        std::fs::copy(&built_approve, &adhoc).unwrap();
        let resigned = Command::new("codesign")
            .args(["--force", "--sign", "-", "--identifier", "dev.overcoil.app"])
            .arg(&adhoc)
            .output()
            .unwrap();
        assert!(resigned.status.success());
        let (ok, _, stderr) = run_backend(&adhoc, &support, &["list"]);
        assert!(!ok);
        assert!(
            stderr.contains("approval_channel_rejected"),
            "the ad-hoc copy is refused: {stderr}"
        );
    }
}

/// While the runtime answers `runtime_starting`, a decision is sent again, with the same request
/// ID, until the runtime serves it.
#[test]
fn a_request_is_sent_again_while_the_runtime_is_starting() {
    let temp = Temp::new();
    let mut script: Vec<Step> = vec![Box::new(|request| {
        Some(response(request["id"].clone(), hello_result()))
    })];
    for _ in 0..2 {
        script.push(Box::new(|request| {
            Some(error(request["id"].clone(), "runtime_starting"))
        }));
    }
    script.push(Box::new(|request| {
        Some(response(request["id"].clone(), json!({"pending": []})))
    }));
    let server = serve(&temp.socket(), script);
    let mut client = ApprovalClient::connect(&temp.socket(), temp.own_uid(), "0").unwrap();
    // A bound no test reaches, so the count below never races the clock.
    client.set_starting_retry(StartingRetry {
        interval: Duration::from_millis(1),
        bound: Duration::from_secs(60),
    });
    let result = client
        .call_with_request_id("decision.confirm_run", json!({}), Some("req-1".to_owned()))
        .unwrap();
    assert_eq!(result["pending"], json!([]));
    drop(client);
    let received = server.join().unwrap();
    let retried: Vec<_> = received[1..]
        .iter()
        .map(|request| (request["id"].clone(), request["request_id"].clone()))
        .collect();
    assert_eq!(
        retried,
        [
            (json!("2"), json!("req-1")),
            (json!("3"), json!("req-1")),
            (json!("4"), json!("req-1"))
        ]
    );
}

/// After the bound, `runtime_starting` is the answer; another refusal is the answer at once.
#[test]
fn after_the_bound_the_runtime_starting_refusal_is_the_answer() {
    let temp = Temp::new();
    let mut script: Vec<Step> = vec![Box::new(|request| {
        Some(response(request["id"].clone(), hello_result()))
    })];
    for _ in 0..10 {
        script.push(Box::new(|request| {
            let code = if request["op"] == "run.pending" {
                "runtime_starting"
            } else {
                "shutting_down"
            };
            Some(error(request["id"].clone(), code))
        }));
    }
    let server = serve(&temp.socket(), script);
    let mut client = ApprovalClient::connect(&temp.socket(), temp.own_uid(), "0").unwrap();
    // A bound the first refusal already passes, since no wait fits in it. What the bound allows
    // in between is `StartingRetry::allows`, tested without a clock in the protocol crate.
    client.set_starting_retry(StartingRetry {
        interval: Duration::from_millis(1),
        bound: Duration::ZERO,
    });
    match client.call("run.pending", json!({})) {
        Err(ClientError::Protocol(error)) => assert_eq!(error.code, "runtime_starting"),
        other => panic!("{other:?}"),
    }
    match client.call("client.pending", json!({})) {
        Err(ClientError::Protocol(error)) => assert_eq!(error.code, "shutting_down"),
        other => panic!("{other:?}"),
    }
    drop(client);
    let received = server.join().unwrap();
    // No wait fits in the bound, so the first refusal is the answer.
    let starting = received
        .iter()
        .filter(|request| request["op"] == "run.pending")
        .count();
    assert_eq!(starting, 1, "{starting} attempts");
    let other = received
        .iter()
        .filter(|request| request["op"] == "client.pending")
        .count();
    assert_eq!(other, 1);
}
