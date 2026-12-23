//! The shell's surface and the shared connection underneath it, against a fake approval
//! endpoint on a real Unix socket: one session serves the protocol client and the approval
//! channel, the deduplicated operations carry their request ID, a broken session is remade on
//! the next call, a request the runtime never read goes once more on a new session and one it
//! may have read never does, and an [`Application`] opened on a support directory drives the library from
//! the protocol's examples and answers in the forms a generated binding reads.

use crate::support;

use std::fs;
use std::io::{Read, Write};
use std::net::Shutdown;
use std::os::unix::fs::{DirBuilderExt, MetadataExt};
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::thread::JoinHandle;

use overcoil_app::approval::{SharedConnection, connection::admission_decision};
use overcoil_app::bindings::{Application, ShellError, authenticate_presence, platform_identity};
use overcoil_app::client::{ClientError, Paths, ProtocolClient, TransportError};
use overcoil_app::core::{
    Action, Admission, ApprovalChannel, ChannelError, ChildPin, Decision, DecisionPage,
    FlowDecision, LifecycleDecision, Reapproval, Recovery, Rejection, Scope, SecretGrant, State,
    WindowAction,
};
use overcoil_protocol::decisions::{
    ADMISSION_FORECAST, AdmissionDecision, AdmissionForecastParams, AdmissionForecastResult,
    DECISION_ADMIT, DECISION_ANSWER_WAIT, DECISION_ARCHIVE_COMMAND, DECISION_ARTIFACT,
    DECISION_CHALLENGE, DECISION_COMMAND_SETTINGS, DECISION_CONFIRM_RUN, DECISION_DISABLE_COMMAND,
    DECISION_DISMISS_OFFER, DECISION_PROFILE_DELETE, DECISION_PROFILE_SAVE, DECISION_RECOVER,
    DECISION_REGISTER_ROOT, DECISION_REJECT, DECISION_REMOVE_ROOT, DECISION_REQUEST_NOTIFICATIONS,
    DECISION_RESTORE_COMMAND, DECISION_RETENTION, DECISION_REVOKE_ADMISSION,
    DECISION_REVOKE_CLIENT, DECISION_SCHEDULE, DECISION_SHARE_REPAIR_PACKAGE,
    DECISION_SKIP_CLEANUP, DECISION_STATE_RESET, DECISION_TAKE_OFFER, DecisionConfirmRunParams,
    HUMAN_DECISIONS, RUN_PENDING, RecoveryResolution, RunAnswer, SETTINGS_SET, TargetResponse,
};
use overcoil_protocol::frame;
use overcoil_protocol::ops::{OperationName, ProfileUse, RunPolicy, Source};
use overcoil_protocol::presence::{PresenceAssertion, PresenceMethod};
use serde_json::{Map, Value, json};
use support::Examples;

#[cfg(test)]
mod helpers {
    use super::*;

    /// A short-lived support directory whose socket path fits the address limit.
    pub struct Support(pub PathBuf);

    impl Support {
        pub fn new() -> Self {
            static COUNTER: AtomicUsize = AtomicUsize::new(0);
            let path = std::env::temp_dir().join(format!(
                "ocb{}-{}",
                std::process::id(),
                COUNTER.fetch_add(1, Ordering::Relaxed)
            ));
            let _ = fs::remove_dir_all(&path);
            fs::DirBuilder::new().mode(0o700).create(&path).unwrap();
            fs::DirBuilder::new()
                .mode(0o700)
                .create(path.join("run"))
                .unwrap();
            Self(path)
        }

        pub fn paths(&self) -> Paths {
            Paths::new(&self.0)
        }

        pub fn socket(&self) -> PathBuf {
            self.paths().approval_socket()
        }

        pub fn own_uid(&self) -> u32 {
            fs::metadata(&self.0).unwrap().uid()
        }
    }

    impl Drop for Support {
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

    /// The hello result of an approval-endpoint session: the app principal, with the
    /// operations the examples answer plus the human decisions.
    pub fn hello_result(examples: &Examples) -> Value {
        let mut operations: Vec<&str> = examples.by_op.keys().map(String::as_str).collect();
        operations.extend(HUMAN_DECISIONS);
        operations.push(RUN_PENDING);
        operations.push(SETTINGS_SET);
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
            "operations": operations,
            "limits": {"max_frame_bytes": 8388608, "max_in_flight": 32, "max_subscriptions": 16, "max_page_limit": 200}
        })
    }

    pub fn challenge_result() -> Value {
        json!({
            "challenge": {
                "presence_assertion": 1,
                "challenge": "AAECAwQFBgcICQoLDA0ODxAREhMUFRYXGBkaGxwdHh8",
                "decision_fingerprint": "0f3b7c2e9a4d6b1c8e5f2a7d4c9b6e3f1a8d5c2b7e4f9a6d3c0b8e5f2a7d4c91",
                "issued_at": "2026-09-15T08:00:00.000Z",
                "expires_at": "2026-09-15T08:02:00.000Z"
            },
            "payload": {}
        })
    }

    /// One run of the example command waiting for the person under `confirm_target`, in the
    /// shape of `spec/policy/decisions.schema.json`'s `pending_run`. It was requested now by the
    /// platform's clock, which the application reads, so it is inside its window.
    pub fn pending_result() -> Value {
        let now = overcoil_protocol::time::parse_time(&overcoil_app::bindings::now()).unwrap();
        json!({"runs": [{
            "run_id": "run_01j8x9a0b2c4d6e8f0g2h4j6k8",
            "command": {"id": "8730cfc7-f70a-4e48-b37f-bff7d321c5e0", "root": "personal", "name": "print-message", "title": "Print a message"},
            "requested_by": {"principal_id": "prn_01j8x3m0a2b4c6d8e0f2g4h6j8", "name": "claude-code"},
            "requested_at": overcoil_protocol::time::to_time(now),
            "expires_at": overcoil_protocol::time::to_time(now + 300_000),
            "policy": "confirm_target",
            "run_setting": "touch_id",
            "inputs": {"message": "Hello"},
            "invocation": {
                "runner": "argv",
                "executable": "/usr/bin/printf",
                "argv": ["/usr/bin/printf", "Hello"],
                "cwd": "/tmp",
                "environment": [{"name": "HOME", "source": "baseline"}],
                "profiles": [],
                "timeout_seconds": 10
            },
            "target": {"kind": "inputs", "params": ["message"]},
            "invocation_fingerprint": "a".repeat(64)
        }]})
    }

    /// A fake approval endpoint that accepts one connection and answers every request by its
    /// operation: the hello, the human decisions, one pending run, and every other operation from the first
    /// successful example the contract shows for it. `history.list`, which the runtime does not
    /// serve, and an operation without an example get `unknown_operation`. Ends when the client
    /// closes the connection, or after `limit` requests when one is given, which is what a
    /// runtime going away looks like.
    pub fn serve_examples(
        path: &Path,
        limit: Option<usize>,
    ) -> JoinHandle<Vec<Map<String, Value>>> {
        let listener = UnixListener::bind(path).unwrap();
        std::thread::spawn(move || {
            let examples = Examples::load();
            let (mut stream, _) = listener.accept().unwrap();
            let mut received = Vec::new();
            while limit.is_none_or(|limit| received.len() < limit)
                && let Some(request) = read_frame(&mut stream)
            {
                let id = request["id"].clone();
                let op = request["op"].as_str().unwrap_or_default().to_owned();
                let reply = match op.as_str() {
                    "session.hello" => response(id, hello_result(&examples)),
                    // A registration's challenge names the root ID it binds.
                    DECISION_CHALLENGE if request["params"].get("register_root").is_some() => {
                        let mut result = challenge_result();
                        result["payload"] = json!({"root_id": "root_01j8x3n1b3c5d7e9f1g3h5j7k1"});
                        response(id, result)
                    }
                    DECISION_CHALLENGE => response(id, challenge_result()),
                    ADMISSION_FORECAST => response(id, forecast_fixture()),
                    DECISION_REGISTER_ROOT => response(
                        id,
                        json!({"seq": 11, "recorded_at": "2026-03-02T09:04:00Z", "root": {
                            "root_id": request["params"]["root_id"], "name": request["params"]["decision"]["name"],
                            "path": request["params"]["decision"]["path"], "state": "available",
                            "registered_at": "2026-03-02T09:04:00Z", "writable": true
                        }, "created": true, "example": "print-message.command.md", "decision_fingerprint": "8".repeat(64)}),
                    ),
                    DECISION_REMOVE_ROOT => response(
                        id,
                        json!({"seq": 12, "recorded_at": "2026-03-02T09:04:00Z", "root_id": request["params"]["root_id"]}),
                    ),
                    DECISION_REQUEST_NOTIFICATIONS => {
                        response(id, json!({"notifications": "authorized"}))
                    }
                    DECISION_ADMIT => response(
                        id,
                        json!({"seq": 2, "recorded_at": "2026-03-02T09:04:00Z", "generation": 1, "decision_fingerprint": "5".repeat(64)}),
                    ),
                    DECISION_REJECT => response(
                        id,
                        json!({"command_id": request["params"]["command_id"], "full_file_revision": "1".repeat(64), "recorded_at": "2026-03-02T09:04:00Z"}),
                    ),
                    DECISION_PROFILE_SAVE | DECISION_PROFILE_DELETE => response(
                        id,
                        json!({"seq": 3, "recorded_at": "2026-03-02T09:04:00Z", "name": request["params"]["decision"]["name"], "revision": 2, "decision_fingerprint": "6".repeat(64), "needs_acknowledgment": ["4b3a2c1d-0e9f-4a8b-9c7d-6e5f4a3b2c1d"]}),
                    ),
                    DECISION_RECOVER => response(
                        id,
                        json!({"resolution": request["params"]["decision"]["resolution"], "seq": 4, "recorded_at": "2026-03-02T09:04:00Z", "carried": 3, "decision_fingerprint": "7".repeat(64)}),
                    ),
                    DECISION_DISABLE_COMMAND => response(
                        id,
                        json!({"seq": 5, "recorded_at": "2026-03-02T09:04:00Z", "command_id": request["params"]["command_id"], "disabled": request["params"]["disabled"]}),
                    ),
                    DECISION_COMMAND_SETTINGS => response(
                        id,
                        json!({"seq": 8, "recorded_at": "2026-03-02T09:04:00Z", "command_id": request["params"]["command_id"], "allow_parallel_runs": request["params"]["allow_parallel_runs"]}),
                    ),
                    DECISION_REVOKE_ADMISSION => response(
                        id,
                        json!({"seq": 6, "recorded_at": "2026-03-02T09:04:00Z", "command_id": request["params"]["command_id"], "generation": 1}),
                    ),
                    DECISION_ARCHIVE_COMMAND => response(
                        id,
                        json!({"command_id": request["params"]["command_id"], "full_file_revision": request["params"]["full_file_revision"], "archived_at": "2026-03-02T09:04:00Z", "seq": null, "review_state": "archived"}),
                    ),
                    DECISION_RESTORE_COMMAND => response(
                        id,
                        json!({"command_id": request["params"]["command_id"], "source": {"root": "fixtures", "path": "base.md"}, "full_file_revision": "0".repeat(64), "restored_at": "2026-03-02T09:04:00Z", "review_state": "proposed"}),
                    ),
                    DECISION_SHARE_REPAIR_PACKAGE => response(
                        id,
                        json!({"repair_package_id": request["params"]["repair_package_id"], "shared_with": [request["params"]["principal_id"]], "recorded_at": "2026-03-02T09:04:00Z"}),
                    ),
                    DECISION_RETENTION => response(
                        id,
                        json!({"seq": 10, "recorded_at": "2026-03-02T09:04:00Z", "settings": request["params"]}),
                    ),
                    DECISION_ARTIFACT => response(
                        id,
                        json!({"run_id": request["params"]["run_id"], "artifact": {"name": request["params"]["name"], "size": 15, "media_type": null, "created_at": "2026-03-02T09:00:00Z", "expires_at": null, "removed_at": null, "removal_reason": null}, "recorded_at": "2026-03-02T09:04:00Z"}),
                    ),
                    DECISION_STATE_RESET => response(
                        id,
                        json!({"command_id": request["params"]["command_id"], "reset_at": "2026-03-02T09:04:00Z", "backed_up": true}),
                    ),
                    DECISION_REVOKE_CLIENT => response(
                        id,
                        json!({"seq": 13, "recorded_at": "2026-03-02T09:04:00Z", "principal_id": request["params"]["principal_id"]}),
                    ),
                    DECISION_SCHEDULE => response(
                        id,
                        json!({"schedule_id": request["params"]["schedule_id"], "seq": 9, "recorded_at": "2026-03-02T09:04:00Z", "decision_fingerprint": "8".repeat(64), "schedule": null}),
                    ),
                    DECISION_ANSWER_WAIT => response(
                        id,
                        json!({"run_id": request["params"]["run_id"], "step": request["params"]["step"],
                            "item": request["params"]["item"], "answer": request["params"]["answer"],
                            "step_run_id": "run_01j9w0a0b2c4d6e8f0g2h4j6k8", "answered_at": "2026-10-16T05:03:40.000Z"}),
                    ),
                    DECISION_TAKE_OFFER => response(
                        id,
                        json!({"offer_id": request["params"]["offer_id"], "run_id": "run_01j9t0a0b2c4d6e8f0g2h4j6k8",
                            "state": "queued", "taken_at": "2026-10-16T05:03:40.000Z"}),
                    ),
                    DECISION_DISMISS_OFFER => response(
                        id,
                        json!({"offer_id": request["params"]["offer_id"], "dismissed_at": "2026-10-16T05:03:40.000Z"}),
                    ),
                    DECISION_SKIP_CLEANUP => response(
                        id,
                        json!({"run_id": request["params"]["run_id"], "cancel": "requested",
                            "skipped": ["note"], "decided_at": "2026-10-16T05:03:40.000Z"}),
                    ),
                    // The runtime answers the line as written, which is the line asked for.
                    SETTINGS_SET => response(id, request["params"].clone()),
                    "decision.write_repair_file" => response(
                        id,
                        json!({"repair_package_id": request["params"]["repair_package_id"],
                            "run_id": "run_01j8x5b0c2d4e6f8g0h2j4k6m8",
                            "path": "/s/fixes/run_01j8x5b0c2d4e6f8g0h2j4k6m8.json",
                            "written_at": "2026-09-15T09:05:01.000Z"}),
                    ),
                    RUN_PENDING => response(id, pending_result()),
                    DECISION_CONFIRM_RUN => response(
                        id,
                        json!({"run_id": request["params"]["run_id"], "answer": request["params"]["answer"], "state": "queued", "answered_at": "2026-09-15T08:01:00.000Z"}),
                    ),
                    "history.list" => error(id, "unknown_operation"),
                    other => match examples.by_op.get(other) {
                        Some(example) => {
                            response(id, Value::Object(example.response.result.clone().unwrap()))
                        }
                        None => error(id, "unknown_operation"),
                    },
                };
                received.push(request);
                write_frame(&mut stream, &reply);
            }
            // Shutting the socket ends the session even while a process another test thread
            // forked holds a copy of this descriptor, which dropping it alone would not.
            let _ = stream.shutdown(Shutdown::Both);
            received
        })
    }

    pub fn admission() -> Admission {
        Admission {
            command_id: "4b3a2c1d-0e9f-4a8b-9c7d-6e5f4a3b2c1d".to_owned(),
            source: Source {
                root: "fixtures".to_owned(),
                path: "base.md".to_owned(),
            },
            full_file_revision: "0".repeat(64),
            executable_digest: "1".repeat(64),
            schema_digest: "2".repeat(64),
            policy: RunPolicy::AllowScoped,
            scope: Some(Scope::AnyValid),
            profiles: vec![ProfileUse {
                name: "python".to_owned(),
                revision: 3,
            }],
            secret_grants: vec![SecretGrant {
                slot: "service_token".to_owned(),
                variable: "SERVICE_TOKEN".to_owned(),
            }],
            root_id: Some("root_00000000000000000000000000".to_owned()),
            examples_override: false,
            flow: None,
            reacknowledge: Vec::new(),
        }
    }

    /// The forecast `spec/policy/fixtures/forecasts.json` expects for a flow whose step grants
    /// are derived from its children.
    pub fn forecast_fixture() -> Value {
        let manifest = overcoil_fixtures::Manifest::load("policy", "forecasts").unwrap();
        let case = manifest
            .cases
            .into_iter()
            .find(|case| case.name == "each-step-derives-its-grant-from-its-child")
            .unwrap();
        case.expected().unwrap()["result"].clone()
    }

    pub fn assertion() -> PresenceAssertion {
        PresenceAssertion {
            presence_assertion: 1,
            challenge: "AAECAwQFBgcICQoLDA0ODxAREhMUFRYXGBkaGxwdHh8".to_owned(),
            decision_fingerprint:
                "0f3b7c2e9a4d6b1c8e5f2a7d4c9b6e3f1a8d5c2b7e4f9a6d3c0b8e5f2a7d4c91".to_owned(),
            method: PresenceMethod::Biometry,
            authenticated_at: "2026-09-15T08:01:00.000Z".to_owned(),
        }
    }
}

use helpers::*;

#[test]
fn the_admission_takes_the_wire_form_the_runtime_reads() {
    let wire = admission_decision(&admission()).unwrap();
    assert_eq!(wire.policy, RunPolicy::AllowScoped);
    assert_eq!(
        wire.scope,
        Some(json!({"kind": "any_valid"}).as_object().cloned().unwrap())
    );
    assert_eq!(wire.target, None);
    assert_eq!(
        wire.profiles,
        vec![
            json!({"name": "python", "revision": 3})
                .as_object()
                .cloned()
                .unwrap()
        ]
    );
    assert_eq!(
        wire.secret_grants,
        vec![
            json!({"slot": "service_token", "variable": "SERVICE_TOKEN"})
                .as_object()
                .cloned()
                .unwrap()
        ]
    );
    // The members the runtime fills from the command's current state are not sent.
    let value = serde_json::to_value(&wire).unwrap();
    for absent in ["source", "full_file_revision", "root_id"] {
        assert!(value.get(absent).is_none(), "{absent} is the runtime's");
    }
    // An exact scope carries its bound inputs in the form `invocation.schema.json` states.
    let exact = Admission {
        scope: Some(Scope::Exact {
            inputs: [
                (
                    "mailboxes".to_owned(),
                    overcoil_protocol::ops::BoundValue::Text("support".to_owned()),
                ),
                (
                    "limit".to_owned(),
                    overcoil_protocol::ops::BoundValue::Integer(5),
                ),
            ]
            .into_iter()
            .collect(),
        }),
        ..admission()
    };
    assert_eq!(
        admission_decision(&exact).unwrap().scope,
        Some(
            json!({"kind": "exact", "inputs": {"limit": 5, "mailboxes": "support"}})
                .as_object()
                .cloned()
                .unwrap()
        )
    );
}

#[test]
fn a_flows_admission_and_its_forecast_take_the_wire_form_the_runtime_reads() {
    let forecast: AdmissionForecastResult = serde_json::from_value(forecast_fixture()).unwrap();
    let flow = forecast.flow.clone().unwrap();
    let grants: Vec<Map<String, Value>> = flow
        .steps
        .iter()
        .filter_map(|step| step.grant.clone())
        .collect();
    // No decision widens a child (`spec/policy/approval.md`, flows), so the flow sends no
    // `widen`; the app's own member stays empty until its approval follows the run setting.
    let decided = Admission {
        command_id: forecast.command_id.clone(),
        policy: RunPolicy::Confirm,
        scope: None,
        profiles: Vec::new(),
        secret_grants: Vec::new(),
        flow: Some(Box::new(FlowDecision {
            children: vec![ChildPin {
                command_id: "00000000-0000-4000-8000-0000000000a1".to_owned(),
                executable_digest: "a".repeat(64),
                generation: 3,
            }],
            step_grants: grants.clone(),
            approve_children: Vec::new(),
        })),
        reacknowledge: vec![overcoil_protocol::decisions::Reacknowledgment {
            command_id: "00000000-0000-4000-8000-0000000000f9".to_owned(),
        }],
        ..admission()
    };
    let wire = admission_decision(&decided).unwrap();
    assert_eq!(
        wire.children,
        Some(vec![
            json!({"command_id": "00000000-0000-4000-8000-0000000000a1",
                "executable_digest": "a".repeat(64), "generation": 3})
            .as_object()
            .cloned()
            .unwrap()
        ])
    );
    assert_eq!(wire.step_grants, Some(grants));
    assert_eq!(wire.reacknowledge, decided.reacknowledge);
    assert!(decided.requires_presence());
    // Any other command sends no flow member at all.
    let plain = serde_json::to_value(admission_decision(&admission()).unwrap()).unwrap();
    for absent in ["children", "step_grants", "reacknowledge"] {
        assert!(plain.get(absent).is_none(), "{absent}");
    }

    // The forecast is read on the same session and answers in its typed form.
    let support = Support::new();
    let server = serve_examples(&support.socket(), None);
    let mut connection = SharedConnection::new(support.paths(), support.own_uid());
    let params = AdmissionForecastParams {
        command_id: forecast.command_id.clone(),
        executable_digest: "f".repeat(64),
        schema_digest: "e".repeat(64),
        policy: RunPolicy::Confirm,
        scope: None,
        target: None,
        profiles: Vec::new(),
        secret_grants: Vec::new(),
    };
    assert_eq!(connection.forecast(&params).unwrap(), forecast);
    drop(connection);
    let received = server.join().unwrap();
    assert_eq!(received[1]["op"], ADMISSION_FORECAST);
    assert_eq!(
        received[1]["params"],
        serde_json::to_value(&params).unwrap(),
        "the forecast takes the command's own approval and no step choice"
    );
}

#[test]
fn one_session_serves_the_protocol_client_and_the_approval_channel() {
    let support = Support::new();
    let server = serve_examples(&support.socket(), None);
    let mut connection = SharedConnection::new(support.paths(), support.own_uid());

    // The protocol client's role: an operation with its request ID, an operation without one,
    // and a refusal that keeps the session.
    let status = connection
        .call(OperationName::RuntimeStatus, Map::new(), None)
        .unwrap();
    assert_eq!(status["state"], "ready");
    let mut params = Map::new();
    params.insert("command".to_owned(), json!("print-message"));
    params.insert("inputs".to_owned(), json!({}));
    params.insert("expected_schema_digest".to_owned(), Value::Null);
    connection
        .call(
            OperationName::RunRequest,
            params,
            Some("instance-1".to_owned()),
        )
        .unwrap();
    match connection.call(OperationName::HistoryList, Map::new(), None) {
        Err(ClientError::Refused(error)) => assert_eq!(error.code, "unknown_operation"),
        other => panic!("{other:?}"),
    }

    // The approval channel's role over the same session.
    let decision = Decision::Admission(admission());
    let challenge = connection.challenge(&decision).unwrap().challenge;
    assert_eq!(challenge.presence_assertion, 1);
    let outcome = connection.send(&decision, Some(&assertion())).unwrap();
    assert_eq!(outcome.seq, Some(2));
    let rejection = Decision::Rejection(Rejection {
        command_id: "4b3a2c1d-0e9f-4a8b-9c7d-6e5f4a3b2c1d".to_owned(),
        full_file_revision: "0".repeat(64),
        note: "print two words".to_owned(),
    });
    match connection.challenge(&rejection) {
        Err(ChannelError::Encoding(_)) => {}
        other => panic!("{other:?}"),
    }
    let outcome = connection.send(&rejection, None).unwrap();
    assert_eq!(outcome.seq, None);
    assert!(connection.with(|inner| inner.is_connected()));
    drop(connection);

    let received = server.join().unwrap();
    let ops: Vec<&str> = received
        .iter()
        .map(|request| request["op"].as_str().unwrap())
        .collect();
    assert_eq!(
        ops,
        [
            "session.hello",
            "runtime.status",
            "run.request",
            "history.list",
            DECISION_CHALLENGE,
            DECISION_ADMIT,
            DECISION_REJECT
        ],
        "one hello, then every call on the same connection"
    );
    assert_eq!(received[2]["request_id"], "instance-1");
    assert!(
        received
            .iter()
            .enumerate()
            .all(|(i, r)| i == 2 || !r.contains_key("request_id")),
        "only the deduplicated operation carries a request ID"
    );
    assert_eq!(received[5]["params"]["presence"]["method"], "biometry");
    assert_eq!(
        received[5]["params"]["decision"]["scope"]["kind"],
        "any_valid"
    );
    assert_eq!(received[6]["params"]["note"], "print two words");
}

#[test]
fn a_missing_or_closed_endpoint_is_unavailable_and_the_next_call_reconnects() {
    let support = Support::new();
    let mut connection = SharedConnection::new(support.paths(), support.own_uid());
    match connection.call(OperationName::RuntimeStatus, Map::new(), None) {
        Err(ClientError::Transport(TransportError::SocketMissing)) => {}
        other => panic!("{other:?}"),
    }
    match connection.send(&Decision::Admission(admission()), Some(&assertion())) {
        Err(ChannelError::Unavailable(reason)) => assert!(reason.contains("socket_missing")),
        other => panic!("{other:?}"),
    }

    // A runtime that answers the hello and one call, then goes away with its socket. The next
    // call finds the session closed before writing anything and tries one new session, which
    // finds no runtime.
    let first = serve_examples(&support.socket(), Some(2));
    connection
        .call(OperationName::RuntimeStatus, Map::new(), None)
        .unwrap();
    assert!(connection.with(|inner| inner.is_connected()));
    assert_eq!(first.join().unwrap().len(), 2);
    fs::remove_file(support.socket()).unwrap();
    match connection.call(OperationName::RuntimeStatus, Map::new(), None) {
        Err(ClientError::Transport(TransportError::SocketMissing)) => {}
        other => panic!("{other:?}"),
    }
    assert!(
        !connection.with(|inner| inner.is_connected()),
        "a session the runtime ended is dropped"
    );

    // The runtime is back: the next call says hello again on a new session.
    let second = serve_examples(&support.socket(), None);
    let status = connection
        .call(OperationName::RuntimeStatus, Map::new(), None)
        .unwrap();
    assert_eq!(status["state"], "ready");
    drop(connection);
    let received = second.join().unwrap();
    let ops: Vec<&str> = received
        .iter()
        .map(|request| request["op"].as_str().unwrap())
        .collect();
    assert_eq!(ops, ["session.hello", "runtime.status"]);
}

/// What one session of a fake endpoint received, by operation.
#[cfg(test)]
fn ops_of(received: &[Map<String, Value>]) -> Vec<&str> {
    received
        .iter()
        .map(|request| request["op"].as_str().unwrap())
        .collect()
}

/// A runtime that restarts while the person answers: the session the challenge came from ends
/// with `session.closing`, and the answer goes, once, on a new session, whose runtime never
/// issued that challenge and says so. The ended session receives nothing after it closed.
#[test]
fn a_decision_whose_session_ended_goes_once_on_a_new_session_and_shows_its_answer() {
    let support = Support::new();
    let listener = UnixListener::bind(support.socket()).unwrap();
    let (closed_tx, closed_rx) = std::sync::mpsc::channel();
    let server = std::thread::spawn(move || {
        let examples = Examples::load();
        let (mut first, _) = listener.accept().unwrap();
        let mut before = Vec::new();
        for _ in 0..2 {
            let request = read_frame(&mut first).unwrap();
            let id = request["id"].clone();
            let reply = match request["op"].as_str().unwrap() {
                "session.hello" => response(id, hello_result(&examples)),
                _ => response(id, challenge_result()),
            };
            write_frame(&mut first, &reply);
            before.push(request);
        }
        write_frame(
            &mut first,
            &json!({"protocol": 1, "type": "event", "subscription": null, "seq": 0,
                "event": "session.closing", "data": {"reason": "shutdown"}}),
        );
        closed_tx.send(()).unwrap();
        // Read until the client lets the ended session go: anything it wrote is here.
        let mut after = Vec::new();
        while let Some(request) = read_frame(&mut first) {
            after.push(request);
        }
        let (mut second, _) = listener.accept().unwrap();
        let mut resent = Vec::new();
        while let Some(request) = read_frame(&mut second) {
            let id = request["id"].clone();
            let reply = match request["op"].as_str().unwrap() {
                "session.hello" => response(id, hello_result(&examples)),
                _ => json!({"protocol": 1, "type": "response", "id": id, "ok": false, "error": {
                    "code": "presence_required", "message": "fake", "field": null, "spans": [],
                    "diagnostics": [], "retryable": false, "next_step": null,
                    "details": {"reason": "unknown_challenge"}
                }}),
            };
            write_frame(&mut second, &reply);
            resent.push(request);
        }
        (before, after, resent)
    });

    let mut connection = SharedConnection::new(support.paths(), support.own_uid());
    let decision = Decision::Admission(admission());
    connection.challenge(&decision).unwrap();
    closed_rx.recv().unwrap();
    match connection.send(&decision, Some(&assertion())) {
        Err(ChannelError::Refused(error)) => {
            assert_eq!(error.code, "presence_required");
            assert_eq!(error.details["reason"], "unknown_challenge");
        }
        other => panic!("{other:?}"),
    }
    assert_eq!(connection.sessions(), 2);
    drop(connection);

    let (before, after, resent) = server.join().unwrap();
    assert_eq!(ops_of(&before), ["session.hello", DECISION_CHALLENGE]);
    assert!(after.is_empty(), "the ended session got {after:?}");
    assert_eq!(ops_of(&resent), ["session.hello", DECISION_ADMIT]);
    assert_eq!(
        resent[1]["params"]["decision"],
        serde_json::to_value(admission_decision(&admission()).unwrap()).unwrap()
    );
    assert_eq!(
        resent[1]["params"]["presence"],
        serde_json::to_value(assertion()).unwrap(),
        "the same assertion, for the same decision"
    );
}

/// A `session.closing` that arrives with an answer ends the session as well: the next call
/// writes nothing on it and goes on a new session.
#[test]
fn a_session_closing_read_with_an_answer_sends_the_next_call_on_a_new_session() {
    let support = Support::new();
    let listener = UnixListener::bind(support.socket()).unwrap();
    let server = std::thread::spawn(move || {
        let examples = Examples::load();
        let status = Value::Object(
            examples.by_op["runtime.status"]
                .response
                .result
                .clone()
                .unwrap(),
        );
        let mut sessions = Vec::new();
        for session in 0..2 {
            let (mut stream, _) = listener.accept().unwrap();
            let mut received = Vec::new();
            while let Some(request) = read_frame(&mut stream) {
                let id = request["id"].clone();
                if request["op"] == "session.hello" {
                    write_frame(&mut stream, &response(id, hello_result(&examples)));
                } else {
                    if session == 0 {
                        write_frame(
                            &mut stream,
                            &json!({"protocol": 1, "type": "event", "subscription": null,
                                "seq": 0, "event": "session.closing",
                                "data": {"reason": "shutdown"}}),
                        );
                    }
                    write_frame(&mut stream, &response(id, status.clone()));
                }
                received.push(request);
            }
            sessions.push(received);
        }
        sessions
    });

    let mut connection = SharedConnection::new(support.paths(), support.own_uid());
    for _ in 0..2 {
        connection
            .call(OperationName::RuntimeStatus, Map::new(), None)
            .unwrap();
    }
    assert_eq!(connection.sessions(), 2);
    drop(connection);
    let sessions = server.join().unwrap();
    assert_eq!(ops_of(&sessions[0]), ["session.hello", "runtime.status"]);
    assert_eq!(ops_of(&sessions[1]), ["session.hello", "runtime.status"]);
}

/// A runtime that goes away while the request is written: the write fails before the frame is
/// whole, nothing of a response follows, and the request goes, once, on a new session. The
/// note is larger than a socket's buffer, so the write is still under way when the runtime
/// closes.
#[test]
fn a_request_whose_write_failed_goes_once_on_a_new_session() {
    let support = Support::new();
    let listener = UnixListener::bind(support.socket()).unwrap();
    let server = std::thread::spawn(move || {
        let examples = Examples::load();
        let (mut first, _) = listener.accept().unwrap();
        let hello = read_frame(&mut first).unwrap();
        write_frame(
            &mut first,
            &response(hello["id"].clone(), hello_result(&examples)),
        );
        // The first bytes of the next frame, then the close.
        let mut prefix = [0u8; 4];
        first.read_exact(&mut prefix).unwrap();
        drop(first);
        let (mut second, _) = listener.accept().unwrap();
        let mut resent = Vec::new();
        while let Some(request) = read_frame(&mut second) {
            let id = request["id"].clone();
            let reply = match request["op"].as_str().unwrap() {
                "session.hello" => response(id, hello_result(&examples)),
                _ => response(
                    id,
                    json!({"command_id": request["params"]["command_id"],
                        "full_file_revision": "1".repeat(64), "recorded_at": "2026-03-02T09:04:00Z"}),
                ),
            };
            write_frame(&mut second, &reply);
            resent.push(request);
        }
        resent
    });

    let note = "x".repeat(4 << 20);
    let mut connection = SharedConnection::new(support.paths(), support.own_uid());
    let rejection = Decision::Rejection(Rejection {
        command_id: "4b3a2c1d-0e9f-4a8b-9c7d-6e5f4a3b2c1d".to_owned(),
        full_file_revision: "0".repeat(64),
        note: note.clone(),
    });
    connection.send(&rejection, None).unwrap();
    assert_eq!(connection.sessions(), 2);
    drop(connection);

    let resent = server.join().unwrap();
    assert_eq!(ops_of(&resent), ["session.hello", DECISION_REJECT]);
    assert_eq!(resent[1]["params"]["note"], note.as_str());
}

/// A runtime that read the request and closed without answering may have acted on it, so the
/// request is never sent again: the failure is the answer, and no new session is opened for it.
#[test]
fn a_request_the_runtime_may_have_read_is_never_sent_again() {
    let support = Support::new();
    let listener = UnixListener::bind(support.socket()).unwrap();
    let server = std::thread::spawn(move || {
        let examples = Examples::load();
        let (mut first, _) = listener.accept().unwrap();
        let hello = read_frame(&mut first).unwrap();
        write_frame(
            &mut first,
            &response(hello["id"].clone(), hello_result(&examples)),
        );
        let request = read_frame(&mut first).unwrap();
        drop(first);
        (listener, request)
    });

    let mut connection = SharedConnection::new(support.paths(), support.own_uid());
    match connection.send(&Decision::Admission(admission()), Some(&assertion())) {
        Err(ChannelError::Unavailable(reason)) => {
            assert_eq!(reason, "the runtime closed the connection");
        }
        other => panic!("{other:?}"),
    }
    assert_eq!(connection.sessions(), 1);
    assert!(!connection.with(|inner| inner.is_connected()));

    let (listener, request) = server.join().unwrap();
    assert_eq!(request["op"], DECISION_ADMIT);
    // A connection the client made would wait here to be accepted.
    listener.set_nonblocking(true).unwrap();
    match listener.accept() {
        Err(error) if error.kind() == std::io::ErrorKind::WouldBlock => {}
        other => panic!("a second session was opened: {other:?}"),
    }
}

#[test]
fn an_application_drives_the_menu_from_the_examples() {
    let support = Support::new();
    let server = serve_examples(&support.socket(), None);
    let application = Application::open(
        support.0.to_string_lossy().into_owned(),
        support.own_uid(),
        None,
    )
    .unwrap();

    // Nothing is connected before the first action.
    assert!(application.state().menu.is_none());

    application.dispatch(Action::Refresh).unwrap();
    let state = application.state();
    let menu = state.menu.clone().expect("the menu was read");
    assert_eq!(menu.commands.detail.as_deref(), Some("1"));
    let json = application.state_json().unwrap();
    let back: State = serde_json::from_str(&json).unwrap();
    assert_eq!(back, state);

    // The waiting run is a page of the decision window.
    assert!(menu.needs_you.iter().any(|row| matches!(
        &row.page,
        DecisionPage::Run { run_id } if run_id == "run_01j8x9a0b2c4d6e8f0g2h4j6k8"
    )));

    // A refused action is a typed error and a readable notice, never a panic.
    match application.dispatch(Action::from(WindowAction::ResultRunAgain)) {
        Err(ShellError::Action { message }) => {
            assert_eq!(message, "no run\u{2019}s result is open")
        }
        other => panic!("{other:?}"),
    }
    assert_eq!(application.state().notice.unwrap().code, "action");
    drop(application);
    let received = server.join().unwrap();
    assert_eq!(received[0]["op"], "session.hello");
    assert!(received.len() > 1);
}

#[test]
fn a_pending_run_is_read_and_answered_through_the_shared_connection() {
    let support = Support::new();
    let server = serve_examples(&support.socket(), None);
    let mut connection = SharedConnection::new(support.paths(), support.own_uid());
    let pending = connection.pending().unwrap();
    assert_eq!(pending.runs.len(), 1);
    let run = &pending.runs[0];
    let answered = connection
        .answer_run(&DecisionConfirmRunParams {
            run_id: run.run_id.clone(),
            answer: RunAnswer::Confirm,
            invocation_fingerprint: run.invocation_fingerprint.clone(),
            target: Some(TargetResponse::Inputs {
                values: [("message".to_owned(), "Hello".to_owned())].into(),
            }),
            presence: None,
        })
        .unwrap();
    assert_eq!(answered.state, overcoil_protocol::ops::RunState::Queued);
    drop(connection);
    let received = server.join().unwrap();
    let ops: Vec<&str> = received
        .iter()
        .map(|request| request["op"].as_str().unwrap())
        .collect();
    assert_eq!(ops, ["session.hello", RUN_PENDING, DECISION_CONFIRM_RUN]);
    assert_eq!(
        received[2]["params"],
        json!({
            "run_id": "run_01j8x9a0b2c4d6e8f0g2h4j6k8",
            "answer": "confirm",
            "invocation_fingerprint": "a".repeat(64),
            "target": {"kind": "inputs", "values": {"message": "Hello"}},
            "presence": null
        })
    );
}

#[test]
fn the_platform_steps_answer_for_this_platform() {
    let support = Support::new();
    let identity = platform_identity();
    if cfg!(target_os = "macos") {
        let identity = identity.unwrap();
        assert_eq!(identity.uid, support.own_uid());
        // A test binary's main bundle is its own folder.
        assert!(!identity.bundle.is_empty());
        assert!(
            identity
                .support
                .ends_with("/Library/Application Support/Overcoil"),
            "{}",
            identity.support
        );
    } else {
        assert!(matches!(identity, Err(ShellError::Platform { .. })));
        // No dialog exists here, so the answer is a failure the core words itself; on macOS
        // the dialog is the owner's run, never a test's.
        assert_eq!(
            authenticate_presence("approve this command".to_owned(), 7, 110, true),
            Action::PresenceFailed { token: 7 }
        );
    }

    // Opening needs no runtime and no directory: the connection is made on the first action,
    // and a runtime that is not there is a readable notice.
    let application =
        Application::open("/nonexistent".to_owned(), support.own_uid(), None).unwrap();
    match application.dispatch(Action::Refresh) {
        Err(ShellError::Action { message }) => {
            assert!(message.contains("socket_missing"), "{message}")
        }
        other => panic!("{other:?}"),
    }
    assert_eq!(
        application.state().notice.unwrap().code,
        "runtime_unavailable"
    );
}

#[test]
fn opening_judges_the_bundle_it_is_given() {
    use overcoil_app::core::{Effect, strings};
    let support = Support::new();
    // Without the login home, only the shared Applications folder is an installed location.
    for (bundle, installed) in [
        (None, true),
        (Some("/Applications/Overcoil.app"), true),
        (Some("/tmp/overcoil/dist/build/Overcoil.app"), false),
    ] {
        let application = Application::open(
            "/nonexistent".to_owned(),
            support.own_uid(),
            bundle.map(str::to_owned),
        )
        .unwrap();
        assert!(application.dispatch(Action::Refresh).is_err());
        let state = application.state();
        assert_eq!(
            state.effects.contains(&Effect::CheckBackground),
            installed,
            "{bundle:?}"
        );
        assert_eq!(
            state.menu.unwrap().stray_copy,
            (!installed).then(strings::stray_copy_note),
            "{bundle:?}"
        );
    }
    // With a support directory in a login home, that home's Applications folder is one too.
    let application = Application::open(
        "/Users/someone/Library/Application Support/Overcoil".to_owned(),
        support.own_uid(),
        Some("/Users/someone/Applications/Overcoil.app".to_owned()),
    )
    .unwrap();
    assert!(application.dispatch(Action::Refresh).is_err());
    assert_eq!(application.state().menu.unwrap().stray_copy, None);

    // A copy opened from Downloads asks at its launch whether to move; a build folder's never
    // does.
    for (bundle, asks) in [
        ("/tmp/Downloads/Overcoil.app", true),
        ("/tmp/overcoil/apps/macos/build/Overcoil.app", false),
        ("/Applications/Overcoil.app", false),
    ] {
        let application = Application::open(
            "/nonexistent".to_owned(),
            support.own_uid(),
            Some(bundle.to_owned()),
        )
        .unwrap();
        let _ = application.dispatch(Action::Launched { at_login: false });
        assert_eq!(
            application.state().move_question.is_some(),
            asks,
            "{bundle}"
        );
    }
}

#[test]
fn the_revision_moves_only_with_the_snapshot() {
    let support = Support::new();
    let application =
        Application::open("/nonexistent".to_owned(), support.own_uid(), None).unwrap();
    let opened = application.revision();

    // An unreachable runtime's notice is a new snapshot.
    assert!(application.dispatch(Action::Refresh).is_err());
    let refused = application.revision();
    assert!(refused > opened);

    // The next action clears it; the one after leaves the snapshot as it was.
    application.dispatch(Action::CloseDiskAccessHelper).unwrap();
    let cleared = application.revision();
    assert!(cleared > refused);
    let state = application.state();
    application.dispatch(Action::CloseDiskAccessHelper).unwrap();
    assert_eq!(application.revision(), cleared);
    assert_eq!(application.state(), state);
}

#[test]
fn a_recovery_leaves_through_the_same_session_in_its_wire_form() {
    let support = Support::new();
    let server = serve_examples(&support.socket(), None);
    let mut connection = SharedConnection::new(support.paths(), support.own_uid());
    let recovery = Decision::Recovery(Recovery {
        resolution: RecoveryResolution::Retrust,
    });
    assert_eq!(recovery.command_id(), None);
    connection.challenge(&recovery).unwrap();
    let outcome = connection.send(&recovery, Some(&assertion())).unwrap();
    assert_eq!(outcome.seq, Some(4));
    assert_eq!(outcome.carried, Some(3));
    drop(connection);

    let received = server.join().unwrap();
    let ops: Vec<&str> = received
        .iter()
        .map(|request| request["op"].as_str().unwrap())
        .collect();
    assert_eq!(ops, ["session.hello", DECISION_CHALLENGE, DECISION_RECOVER]);
    assert_eq!(
        received[1]["params"],
        json!({"recover": {"resolution": "retrust"}})
    );
    assert_eq!(
        received[2]["params"]["decision"],
        json!({"resolution": "retrust"})
    );
    assert_eq!(received[2]["params"]["presence"]["method"], "biometry");
}

#[test]
fn a_reapproval_leaves_as_one_admission_step_with_readmit() {
    let support = Support::new();
    let server = serve_examples(&support.socket(), None);
    let mut connection = SharedConnection::new(support.paths(), support.own_uid());
    let command = |id: &str| AdmissionDecision {
        command_id: id.to_owned(),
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
    };
    let first = command("00000000-0000-4000-8000-000000000001");
    let second = command("00000000-0000-4000-8000-000000000002");
    let reapproval = Decision::Reapproval(Reapproval {
        commands: vec![first.clone(), second.clone()],
    });
    assert_eq!(reapproval.command_id(), None);
    connection.challenge(&reapproval).unwrap();
    let outcome = connection.send(&reapproval, Some(&assertion())).unwrap();
    assert_eq!(outcome.seq, Some(2));
    // A step with no command has no wire form, and nothing leaves for it.
    assert!(matches!(
        connection.challenge(&Decision::Reapproval(Reapproval {
            commands: Vec::new()
        })),
        Err(ChannelError::Encoding(_))
    ));
    drop(connection);

    let received = server.join().unwrap();
    let ops: Vec<&str> = received
        .iter()
        .map(|request| request["op"].as_str().unwrap())
        .collect();
    assert_eq!(ops, ["session.hello", DECISION_CHALLENGE, DECISION_ADMIT]);
    let decision = serde_json::to_value(&first).unwrap();
    let readmit = serde_json::to_value(vec![second]).unwrap();
    assert_eq!(
        received[1]["params"],
        json!({"decision": decision, "readmit": readmit})
    );
    assert_eq!(received[2]["params"]["decision"], decision);
    assert_eq!(received[2]["params"]["readmit"], readmit);
    assert_eq!(received[2]["params"]["presence"]["method"], "biometry");
}

#[test]
fn lifecycle_decisions_leave_through_the_same_session_in_their_wire_form() {
    let support = Support::new();
    let server = serve_examples(&support.socket(), None);
    let mut connection = SharedConnection::new(support.paths(), support.own_uid());
    let id = "4b3a2c1d-0e9f-4a8b-9c7d-6e5f4a3b2c1d".to_owned();
    let decisions = [
        LifecycleDecision::Disable {
            command_id: id.clone(),
            disabled: true,
        },
        LifecycleDecision::Settings {
            command_id: id.clone(),
            allow_parallel_runs: true,
        },
        LifecycleDecision::RevokeApproval {
            command_id: id.clone(),
        },
        LifecycleDecision::Archive {
            command_id: id.clone(),
            full_file_revision: "0".repeat(64),
        },
        LifecycleDecision::Restore {
            command_id: id.clone(),
        },
    ];
    let mut seqs = Vec::new();
    for decision in decisions {
        let restore = matches!(decision, LifecycleDecision::Restore { .. });
        let decision = Decision::Lifecycle(decision);
        assert_eq!(decision.command_id(), Some(id.as_str()));
        // Every restore carries presence by default (`spec/policy/decisions.md`); disabling and
        // an archive carry it only when the settings file asks it, and the settings and a
        // revocation never, so those two have no challenge.
        let never = matches!(
            decision,
            Decision::Lifecycle(
                LifecycleDecision::Settings { .. } | LifecycleDecision::RevokeApproval { .. }
            )
        );
        if restore {
            connection.challenge(&decision).unwrap();
            seqs.push(connection.send(&decision, Some(&assertion())).unwrap().seq);
        } else {
            if never {
                assert!(matches!(
                    connection.challenge(&decision),
                    Err(ChannelError::Encoding(_))
                ));
            }
            seqs.push(connection.send(&decision, None).unwrap().seq);
        }
    }
    // Enabling carries presence too, under `disable_command`.
    let enable = Decision::Lifecycle(LifecycleDecision::Disable {
        command_id: id.clone(),
        disabled: false,
    });
    connection.challenge(&enable).unwrap();
    seqs.push(connection.send(&enable, Some(&assertion())).unwrap().seq);
    assert_eq!(seqs, [Some(5), Some(8), Some(6), None, None, Some(5)]);
    drop(connection);

    let received = server.join().unwrap();
    let ops: Vec<&str> = received
        .iter()
        .map(|request| request["op"].as_str().unwrap())
        .collect();
    assert_eq!(
        ops,
        [
            "session.hello",
            DECISION_DISABLE_COMMAND,
            DECISION_COMMAND_SETTINGS,
            DECISION_REVOKE_ADMISSION,
            DECISION_ARCHIVE_COMMAND,
            DECISION_CHALLENGE,
            DECISION_RESTORE_COMMAND,
            DECISION_CHALLENGE,
            DECISION_DISABLE_COMMAND
        ]
    );
    assert_eq!(
        received[1]["params"],
        json!({"command_id": id, "disabled": true, "presence": null})
    );
    assert_eq!(
        received[2]["params"],
        json!({"command_id": id, "allow_parallel_runs": true})
    );
    assert_eq!(received[3]["params"], json!({"command_id": id}));
    assert_eq!(
        received[4]["params"],
        json!({"command_id": id, "full_file_revision": "0".repeat(64)})
    );
    assert_eq!(
        received[5]["params"],
        json!({"restore_command": {"command_id": id}})
    );
    assert_eq!(received[6]["params"]["command_id"], json!(id));
    assert_eq!(received[6]["params"]["presence"]["method"], "biometry");
    assert_eq!(
        received[7]["params"],
        json!({"disable_command": {"command_id": id, "disabled": false}})
    );
    assert_eq!(received[8]["params"]["disabled"], json!(false));
    assert_eq!(received[8]["params"]["presence"]["method"], "biometry");
}

/// A running flow's decisions leave through the same session in their wire forms, none with a
/// challenge: a waiting step opened and skipped, an offer taken with its sensitive input entered
/// again and dismissed, and a flow stopped with its clean-up steps skipped. The entered value is
/// in the frame that takes the offer and in nothing the channel answers.
#[test]
fn a_running_flows_decisions_leave_through_the_session_in_their_wire_forms() {
    use overcoil_app::core::SecretInput;
    use overcoil_protocol::decisions::{DecisionAnswerWaitParams, WaitAnswer};
    let support = Support::new();
    let server = serve_examples(&support.socket(), None);
    let mut connection = SharedConnection::new(support.paths(), support.own_uid());
    let opened = connection
        .answer_wait(&DecisionAnswerWaitParams {
            run_id: "run_01j9f5a0b2c4d6e8f0g2h4j6k8".to_owned(),
            step: "approve".to_owned(),
            item: Some(2),
            scope_item: None,
            answer: WaitAnswer::Open,
            presence: None,
        })
        .unwrap();
    assert_eq!(
        opened.step_run_id.as_deref(),
        Some("run_01j9w0a0b2c4d6e8f0g2h4j6k8")
    );
    connection
        .answer_wait(&DecisionAnswerWaitParams {
            run_id: "run_01j9f5a0b2c4d6e8f0g2h4j6k8".to_owned(),
            step: "approve".to_owned(),
            item: None,
            scope_item: None,
            answer: WaitAnswer::Skip,
            presence: None,
        })
        .unwrap();
    let entered = std::collections::BTreeMap::from([(
        "token".to_owned(),
        SecretInput::new("hunter2-entered".to_owned()),
    )]);
    let taken = connection
        .take_offer("ofr_01j9f2d0e2f4g6h8j0k2m4n6p8", &entered, None)
        .unwrap();
    assert_eq!(taken.run_id, "run_01j9t0a0b2c4d6e8f0g2h4j6k8");
    assert!(!format!("{taken:?}").contains("hunter2-entered"));
    connection
        .dismiss_offer("ofr_01j9f2d0e2f4g6h8j0k2m4n6p8")
        .unwrap();
    drop(connection);
    let received = server.join().unwrap();
    let ops: Vec<&str> = received
        .iter()
        .map(|request| request["op"].as_str().unwrap())
        .collect();
    assert_eq!(
        ops,
        [
            "session.hello",
            DECISION_ANSWER_WAIT,
            DECISION_ANSWER_WAIT,
            DECISION_TAKE_OFFER,
            DECISION_DISMISS_OFFER,
        ]
    );
    assert_eq!(
        received[1]["params"],
        json!({"run_id": "run_01j9f5a0b2c4d6e8f0g2h4j6k8", "step": "approve", "item": 2, "answer": "open"})
    );
    assert_eq!(
        received[2]["params"],
        json!({"run_id": "run_01j9f5a0b2c4d6e8f0g2h4j6k8", "step": "approve", "item": null, "answer": "skip"})
    );
    assert_eq!(
        received[3]["params"],
        json!({"offer_id": "ofr_01j9f2d0e2f4g6h8j0k2m4n6p8", "sensitive_inputs": {"token": "hunter2-entered"}})
    );
    assert_eq!(
        received[4]["params"],
        json!({"offer_id": "ofr_01j9f2d0e2f4g6h8j0k2m4n6p8"})
    );
}

/// A settings file line leaves through the same session as `settings.set`, one member in its
/// wire form with no presence member, and the runtime's answer comes back typed.
#[test]
fn a_settings_line_leaves_through_the_session_in_its_wire_form() {
    use overcoil_app::core::ApprovalChannel;
    use overcoil_protocol::decisions::SettingChange;
    use overcoil_protocol::ops::Appearance;
    let support = Support::new();
    let server = serve_examples(&support.socket(), None);
    let mut connection = SharedConnection::new(support.paths(), support.own_uid());
    let written = connection
        .set_setting(SettingChange::Appearance(Appearance::Dark))
        .unwrap();
    assert_eq!(written, SettingChange::Appearance(Appearance::Dark));
    connection
        .set_setting(SettingChange::AskEachTime(true))
        .unwrap();
    drop(connection);
    let received = server.join().unwrap();
    assert_eq!(received[1]["op"], SETTINGS_SET);
    assert_eq!(
        received[1]["params"],
        json!({"member": "appearance", "value": "dark"})
    );
    assert_eq!(
        received[2]["params"],
        json!({"member": "fix_failed_runs.ask_each_time", "value": true})
    );
}

/// Remove in the Commands window's question leaves as `decision.remove_root`, naming the root
/// alone and carrying no presence while the settings file asks none for it.
#[test]
fn a_folders_removal_leaves_through_the_session_in_its_wire_form() {
    use overcoil_app::core::{ApprovalChannel, Decision, RemoveRoot};
    let support = Support::new();
    let server = serve_examples(&support.socket(), None);
    let mut connection = SharedConnection::new(support.paths(), support.own_uid());
    let removal = Decision::RemoveRoot(RemoveRoot {
        root_id: "root_01j8x2z0a2b4c6d8e0f2g4h6j8".to_owned(),
    });
    let outcome = connection.send(&removal, None).unwrap();
    assert_eq!(outcome.seq, Some(12));
    drop(connection);
    let received = server.join().unwrap();
    let removed = received
        .iter()
        .find(|request| request["op"] == DECISION_REMOVE_ROOT)
        .expect("the removal was sent");
    assert_eq!(
        removed["params"],
        json!({"root_id": "root_01j8x2z0a2b4c6d8e0f2g4h6j8"})
    );
    assert!(
        received
            .iter()
            .all(|request| request["op"] != DECISION_CHALLENGE)
    );
}

/// Fix with's package file is asked for on the approval endpoint as
/// `decision.write_repair_file`, naming the package alone, and its path comes back.
#[test]
fn a_repair_file_is_written_through_the_session_in_its_wire_form() {
    use overcoil_app::core::ApprovalChannel;
    let support = Support::new();
    let server = serve_examples(&support.socket(), None);
    let mut connection = SharedConnection::new(support.paths(), support.own_uid());
    let written = connection
        .write_repair_file("rpk_01j8x6a0b2c4d6e8f0g2h4j6k8")
        .unwrap();
    assert_eq!(written.path, "/s/fixes/run_01j8x5b0c2d4e6f8g0h2j4k6m8.json");
    assert_eq!(written.run_id, "run_01j8x5b0c2d4e6f8g0h2j4k6m8");
    drop(connection);
    let received = server.join().unwrap();
    assert_eq!(received[1]["op"], "decision.write_repair_file");
    assert_eq!(
        received[1]["params"],
        json!({"repair_package_id": "rpk_01j8x6a0b2c4d6e8f0g2h4j6k8"})
    );
}

/// Raycast's enrollment begins on the approval endpoint as `client.enroll.begin`, in the
/// parameters' wire form, over the same session as everything else.
#[test]
fn raycasts_enrollment_begins_through_the_session_in_its_wire_form() {
    use overcoil_protocol::ops::{ClientEnrollBeginParams, ClientKind, EnrollmentProgress};
    let support = Support::new();
    let server = serve_examples(&support.socket(), None);
    let mut connection = SharedConnection::new(support.paths(), support.own_uid());
    let params = ClientEnrollBeginParams {
        name: "raycast".to_owned(),
        kind: ClientKind::Raycast,
        display_name: "Raycast".to_owned(),
        client_version: "0.1.0".to_owned(),
        claimed_info: Map::new(),
        key: "AAECAwQFBgcICQoLDA0ODxAREhMUFRYXGBkaGxwdHh8".to_owned(),
    };
    let begun = connection.begin_enrollment(&params).unwrap();
    assert_eq!(begun.enrollment_id, "enr_01j8x3m0a2b4c6d8e0f2g4h6j8");
    assert_eq!(begun.state, EnrollmentProgress::AwaitingPerson);
    drop(connection);
    let received = server.join().unwrap();
    assert_eq!(received.len(), 2);
    assert_eq!(received[1]["op"], "client.enroll.begin");
    assert_eq!(
        received[1]["params"],
        json!({"name": "raycast", "kind": "raycast", "display_name": "Raycast",
               "client_version": "0.1.0", "claimed_info": {},
               "key": "AAECAwQFBgcICQoLDA0ODxAREhMUFRYXGBkaGxwdHh8"})
    );
}

#[test]
fn a_schedule_decision_leaves_through_the_session_in_its_wire_form() {
    use overcoil_protocol::decisions::{ScheduleChoice, ScheduleDecision};

    let support = Support::new();
    let server = serve_examples(&support.socket(), None);
    let mut connection = SharedConnection::new(support.paths(), support.own_uid());
    let choice = ScheduleChoice {
        schedule_id: "sch_01j8x3k9m2p4q6r8s0t2v4w6y8".to_owned(),
        decision: ScheduleDecision::Resume {
            generation: Some(1),
        },
    };
    let decision = Decision::Schedule(choice);
    assert_eq!(decision.command_id(), None);
    connection.challenge(&decision).unwrap();
    assert_eq!(
        connection.send(&decision, Some(&assertion())).unwrap().seq,
        Some(9)
    );
    drop(connection);
    let received = server.join().unwrap();
    let ops: Vec<&str> = received
        .iter()
        .map(|request| request["op"].as_str().unwrap())
        .collect();
    assert_eq!(
        ops,
        ["session.hello", DECISION_CHALLENGE, DECISION_SCHEDULE]
    );
    assert_eq!(
        received[1]["params"],
        json!({"schedule": {"schedule_id": "sch_01j8x3k9m2p4q6r8s0t2v4w6y8",
                            "decision": {"kind": "resume", "generation": 1}}})
    );
    assert_eq!(
        received[2]["params"]["decision"],
        json!({"kind": "resume", "generation": 1})
    );
    assert_eq!(
        received[2]["params"]["schedule_id"],
        "sch_01j8x3k9m2p4q6r8s0t2v4w6y8"
    );
    assert_eq!(received[2]["params"]["presence"]["method"], "biometry");
}

/// A pause leaves with the person's choice for the schedule's running flows as `running_flows`,
/// with no challenge and no presence, and one that lists no flow carries none.
#[test]
fn a_pause_carries_the_choice_for_the_running_flows() {
    use overcoil_protocol::decisions::{RunningFlows, ScheduleChoice, ScheduleDecision};

    let support = Support::new();
    let server = serve_examples(&support.socket(), None);
    let mut connection = SharedConnection::new(support.paths(), support.own_uid());
    let choice = |decision| {
        Decision::Schedule(ScheduleChoice {
            schedule_id: "sch_01j8x3k9m2p4q6r8s0t2v4w6y8".to_owned(),
            decision,
        })
    };
    for decision in [
        ScheduleDecision::Pause {
            running_flows: Some(RunningFlows::Finish),
        },
        ScheduleDecision::Pause {
            running_flows: Some(RunningFlows::Stop),
        },
        ScheduleDecision::Pause {
            running_flows: None,
        },
    ] {
        connection.send(&choice(decision), None).unwrap();
    }
    drop(connection);
    let received = server.join().unwrap();
    let ops: Vec<&str> = received
        .iter()
        .map(|request| request["op"].as_str().unwrap())
        .collect();
    assert_eq!(
        ops,
        [
            "session.hello",
            DECISION_SCHEDULE,
            DECISION_SCHEDULE,
            DECISION_SCHEDULE
        ]
    );
    let decisions: Vec<&Value> = received[1..]
        .iter()
        .map(|request| &request["params"]["decision"])
        .collect();
    assert_eq!(
        decisions,
        [
            &json!({"kind": "pause", "running_flows": "finish"}),
            &json!({"kind": "pause", "running_flows": "stop"}),
            &json!({"kind": "pause"}),
        ]
    );
    assert!(
        received[1..]
            .iter()
            .all(|request| request["params"].get("presence").is_none_or(Value::is_null))
    );
}

/// A client's disconnection leaves as `decision.revoke_client` with the person's choice for the
/// flows it started that are running as `running_flows`, with no challenge and no presence, and
/// one whose dialog listed no flow carries none.
#[test]
fn a_disconnection_carries_the_choice_for_the_running_flows() {
    use overcoil_app::core::RevokeClient;
    use overcoil_protocol::decisions::RunningFlows;

    let support = Support::new();
    let server = serve_examples(&support.socket(), None);
    let mut connection = SharedConnection::new(support.paths(), support.own_uid());
    for running_flows in [Some(RunningFlows::Finish), Some(RunningFlows::Stop), None] {
        let decision = Decision::RevokeClient(RevokeClient {
            principal_id: "prn_01j8x3p0a2b4c6d8e0f2g4h6c1".to_owned(),
            running_flows,
        });
        assert_eq!(connection.send(&decision, None).unwrap().seq, Some(13));
    }
    drop(connection);
    let received = server.join().unwrap();
    let ops: Vec<&str> = received
        .iter()
        .map(|request| request["op"].as_str().unwrap())
        .collect();
    assert_eq!(
        ops,
        [
            "session.hello",
            DECISION_REVOKE_CLIENT,
            DECISION_REVOKE_CLIENT,
            DECISION_REVOKE_CLIENT
        ]
    );
    let params: Vec<&Value> = received[1..]
        .iter()
        .map(|request| &request["params"])
        .collect();
    assert_eq!(
        params,
        [
            &json!({"principal_id": "prn_01j8x3p0a2b4c6d8e0f2g4h6c1", "running_flows": "finish"}),
            &json!({"principal_id": "prn_01j8x3p0a2b4c6d8e0f2g4h6c1", "running_flows": "stop"}),
            &json!({"principal_id": "prn_01j8x3p0a2b4c6d8e0f2g4h6c1"}),
        ]
    );
}

/// Schedule events are kept until taken, `events.watch` follows the connection into a new
/// session, and the connection counts its sessions, so the core knows a subscription it opened in
/// an earlier one is gone.
#[test]
fn schedule_events_are_kept_and_the_subscription_follows_a_new_session() {
    let support = Support::new();
    let listener = UnixListener::bind(support.socket()).unwrap();
    let event = json!({
        "protocol": 1, "type": "event", "subscription": "sub_01j8x3n1b3c5d7e9f1g3h5j7k9",
        "seq": 1, "event": "schedule.changed",
        "data": {"schedule_id": "sch_01j8x3k9m2p4q6r8s0t2v4w6y8",
                 "command_id": "5b0f3c7e-2d4a-4e6b-8f1c-9a7d3e5b1c20",
                 "state": "enabled", "next_due_at": "2026-06-01T07:00:00Z"}
    });
    let (ended_tx, ended_rx) = std::sync::mpsc::channel();
    let server = std::thread::spawn(move || {
        let examples = Examples::load();
        let status = Value::Object(
            examples.by_op["runtime.status"]
                .response
                .result
                .clone()
                .unwrap(),
        );
        let mut ops = Vec::new();
        for session in 0..2 {
            let (mut stream, _) = listener.accept().unwrap();
            while let Some(request) = read_frame(&mut stream) {
                let id = request["id"].clone();
                let op = request["op"].as_str().unwrap().to_owned();
                ops.push(op.clone());
                match op.as_str() {
                    "session.hello" => {
                        write_frame(&mut stream, &response(id, hello_result(&examples)))
                    }
                    "events.watch" => write_frame(
                        &mut stream,
                        &response(
                            id,
                            json!({"subscription_id": "sub_01j8x3n1b3c5d7e9f1g3h5j7k9"}),
                        ),
                    ),
                    _ => {
                        // The event arrives before the response the client waits for.
                        write_frame(&mut stream, &event);
                        write_frame(&mut stream, &response(id, status.clone()));
                        if session == 0 {
                            stream.shutdown(Shutdown::Both).unwrap();
                            ended_tx.send(()).unwrap();
                            break;
                        }
                    }
                }
            }
        }
        ops
    });
    let mut connection = SharedConnection::new(support.paths(), support.own_uid());
    assert_eq!(connection.sessions(), 0, "nothing connected yet");
    let mut params = Map::new();
    params.insert("topics".to_owned(), json!(["schedules"]));
    connection
        .call(OperationName::EventsWatch, params, None)
        .unwrap();
    assert_eq!(connection.sessions(), 1);
    assert!(connection.take_events().is_empty());
    let status = connection
        .call(OperationName::RuntimeStatus, Map::new(), None)
        .unwrap();
    assert_eq!(status["state"], "ready");
    let events = connection.take_events();
    assert_eq!(events.len(), 1);
    assert_eq!(events[0].event, "schedule.changed");
    assert_eq!(events[0].data["state"], "enabled");
    assert!(connection.take_events().is_empty(), "taken once");

    // The runtime ended the session while it was idle. The next call finds it closed before
    // writing and goes, once, on a new session, which subscribes again before the call.
    ended_rx.recv().unwrap();
    connection
        .call(OperationName::RuntimeStatus, Map::new(), None)
        .unwrap();
    assert_eq!(
        connection.sessions(),
        2,
        "a subscription of the first is gone"
    );
    assert_eq!(connection.take_events().len(), 1);
    drop(connection);
    assert_eq!(
        server.join().unwrap(),
        [
            "session.hello",
            "events.watch",
            "runtime.status",
            "session.hello",
            "events.watch",
            "runtime.status"
        ]
    );
}

#[test]
fn a_folder_registration_and_the_notification_request_leave_in_their_wire_forms() {
    use overcoil_protocol::decisions::RootDecision;
    use overcoil_protocol::ops::Notifications;

    let support = Support::new();
    let server = serve_examples(&support.socket(), None);
    let mut connection = SharedConnection::new(support.paths(), support.own_uid());
    let root = RootDecision {
        name: "commands".to_owned(),
        path: "/Users/someone/Overcoil".to_owned(),
        create: true,
    };
    let challenge = connection.challenge_root(&root).unwrap();
    assert_eq!(challenge.root_id, "root_01j8x3n1b3c5d7e9f1g3h5j7k1");
    let registered = connection
        .register_root(&challenge.root_id, &root, true, Some(&assertion()))
        .unwrap();
    assert_eq!(registered.root.name, "commands");
    assert_eq!(
        registered.example.as_deref(),
        Some("print-message.command.md")
    );
    assert_eq!(
        connection.request_notifications().unwrap(),
        Notifications::Authorized
    );
    drop(connection);
    let received = server.join().unwrap();
    let ops: Vec<&str> = received
        .iter()
        .map(|request| request["op"].as_str().unwrap())
        .collect();
    assert_eq!(
        ops,
        [
            "session.hello",
            DECISION_CHALLENGE,
            DECISION_REGISTER_ROOT,
            DECISION_REQUEST_NOTIFICATIONS
        ]
    );
    let decision = json!({"name": "commands", "path": "/Users/someone/Overcoil", "create": true});
    assert_eq!(received[1]["params"], json!({"register_root": decision}));
    assert_eq!(
        received[2]["params"]["root_id"],
        "root_01j8x3n1b3c5d7e9f1g3h5j7k1"
    );
    assert_eq!(received[2]["params"]["decision"], decision);
    assert_eq!(received[2]["params"]["example"], true);
    // Setup's folder step has the runtime write the settings file when there is none.
    assert_eq!(received[2]["params"]["settings_file"], true);
    assert_eq!(received[2]["params"]["presence"]["method"], "biometry");
    assert_eq!(received[3]["params"], json!({}));
}

#[test]
fn a_challenge_without_a_root_id_registers_nothing() {
    use overcoil_protocol::decisions::RootDecision;

    let support = Support::new();
    let path = support.socket();
    let listener = UnixListener::bind(&path).unwrap();
    let server = std::thread::spawn(move || {
        let examples = Examples::load();
        let (mut stream, _) = listener.accept().unwrap();
        let mut ops = Vec::new();
        while let Some(request) = read_frame(&mut stream) {
            let id = request["id"].clone();
            ops.push(request["op"].as_str().unwrap_or_default().to_owned());
            let reply = match request["op"].as_str() {
                Some("session.hello") => response(id, hello_result(&examples)),
                _ => response(id, challenge_result()),
            };
            write_frame(&mut stream, &reply);
        }
        ops
    });
    let mut connection = SharedConnection::new(support.paths(), support.own_uid());
    let root = RootDecision {
        name: "commands".to_owned(),
        path: "/Users/someone/Overcoil".to_owned(),
        create: true,
    };
    assert!(matches!(
        connection.challenge_root(&root),
        Err(ChannelError::Encoding(_))
    ));
    drop(connection);
    assert_eq!(
        server.join().unwrap(),
        ["session.hello", DECISION_CHALLENGE]
    );
}

#[test]
fn configuring_an_agent_reports_its_outcome_for_the_host() {
    use overcoil_app::bindings::configure_agent;
    use overcoil_app::core::{AgentConfiguration, AgentHost};

    // A test binary is no app bundle, so the command-line tool isn't there and no file is
    // touched.
    let Action::AgentConfigured {
        host,
        configuration,
    } = configure_agent(AgentHost::Codex)
    else {
        panic!("configure_agent answers with AgentConfigured");
    };
    assert_eq!(host, AgentHost::Codex);
    assert!(
        matches!(configuration, AgentConfiguration::Failed { .. }),
        "{configuration:?}"
    );
}

#[test]
fn a_runtime_that_shares_no_version_says_which_side_to_update() {
    for (action, text) in [
        ("update_runtime", "Update Overcoil.app."),
        (
            "update_client",
            "Use the command-line tool installed with the running app.",
        ),
    ] {
        let support = Support::new();
        let listener = UnixListener::bind(support.socket()).unwrap();
        let server = std::thread::spawn(move || {
            let (mut stream, _) = listener.accept().unwrap();
            let request = read_frame(&mut stream).unwrap();
            assert_eq!(request["op"], "session.hello");
            let offered = request["params"]["versions"].clone();
            write_frame(
                &mut stream,
                &json!({"protocol": 1, "type": "response", "id": request["id"], "ok": false,
                    "error": {"code": "incompatible_runtime",
                        "message": "The client and the runtime share no protocol version.",
                        "field": null, "spans": [], "diagnostics": [], "retryable": false,
                        "next_step": {"action": action, "text": text, "command": null},
                        "details": {"client_versions": offered, "runtime_versions": [2],
                            "runtime_version": "9.9.9"}}}),
            );
            offered
        });
        let application = Application::open(
            support.0.to_string_lossy().into_owned(),
            support.own_uid(),
            None,
        )
        .unwrap();
        assert!(application.dispatch(Action::Refresh).is_err());
        assert_eq!(server.join().unwrap(), json!([1]));
        let state = application.state();
        let notice = state.notice.expect("a notice");
        assert_eq!(notice.code, "incompatible_runtime");
        assert_eq!(notice.next_step.as_deref(), Some(text));
        assert!(state.menu.is_none(), "nothing is served");
    }
}

#[test]
fn the_update_reads_the_runtime_version_from_a_new_hello() {
    use overcoil_app::background::{ChannelDrain, Drain};

    let support = Support::new();
    let mut runtime = ChannelDrain::new(support.paths(), support.own_uid());
    assert_eq!(runtime.answering(), Ok(None), "no socket, no runtime");
    let server = serve_examples(&support.socket(), Some(1));
    assert_eq!(runtime.answering(), Ok(Some("fake".to_owned())));
    assert_eq!(server.join().unwrap().len(), 1);
    assert_eq!(runtime.answering(), Ok(None), "a socket nobody serves");
}

/// The drain waits for the services' runs too: `runtime.status` counts them apart from the runs
/// that take a place under the running cap, in `serving`, and the update and uninstall steps
/// count a run past its boundary either way. An update drains the runtime still installed, whose
/// earlier release answers with no `serving` and counts the services' runs in `running`.
#[test]
fn the_drain_counts_the_services_runs_still_serving() {
    use overcoil_app::background::{ChannelDrain, Drain};

    let support = Support::new();
    let listener = UnixListener::bind(support.socket()).unwrap();
    let (ended_tx, ended_rx) = std::sync::mpsc::channel();
    let server = std::thread::spawn(move || {
        let examples = Examples::load();
        let (mut stream, _) = listener.accept().unwrap();
        let mut statuses = [(1, Some(1)), (0, Some(1)), (2, None), (0, Some(0))].into_iter();
        let mut ops = Vec::new();
        while let Some(request) = read_frame(&mut stream) {
            let id = request["id"].clone();
            let op = request["op"].as_str().unwrap_or_default().to_owned();
            let reply = match op.as_str() {
                "session.hello" => response(id, hello_result(&examples)),
                "decision.drain" => response(
                    id,
                    json!({"draining_since": "2026-03-02T09:04:00Z", "running": 2, "queued": 0}),
                ),
                "runtime.status" => {
                    let (running, serving) = statuses.next().unwrap();
                    let mut status = Value::Object(
                        examples.by_op["runtime.status"]
                            .response
                            .result
                            .clone()
                            .unwrap(),
                    );
                    status["runs"]["running"] = json!(running);
                    match serving {
                        Some(serving) => status["runs"]["serving"] = json!(serving),
                        None => {
                            status["runs"].as_object_mut().unwrap().remove("serving");
                        }
                    }
                    response(id, status)
                }
                _ => error(id, "unknown_operation"),
            };
            write_frame(&mut stream, &reply);
            ops.push(op);
            if ops.len() == 6 {
                // The runtime stops once the runs are done.
                stream.shutdown(Shutdown::Both).unwrap();
                ended_tx.send(()).unwrap();
                break;
            }
        }
        ops
    });
    let mut runtime = ChannelDrain::new(support.paths(), support.own_uid());
    assert_eq!(runtime.drain(), Ok(Some(2)));
    assert_eq!(
        runtime.running(),
        Ok(2),
        "a run taking a place and a service"
    );
    assert_eq!(runtime.running(), Ok(1), "a service alone");
    assert_eq!(
        runtime.running(),
        Ok(2),
        "an earlier release's status, without serving"
    );
    assert_eq!(runtime.running(), Ok(0));
    ended_rx.recv().unwrap();
    assert_eq!(
        runtime.running(),
        Ok(0),
        "a runtime that stopped serving runs nothing"
    );
    drop(runtime);
    assert_eq!(
        server.join().unwrap(),
        [
            "session.hello",
            "decision.drain",
            "runtime.status",
            "runtime.status",
            "runtime.status",
            "runtime.status"
        ]
    );
}

/// The separator a shell draws between phrases is the core's middle dot, never a bullet.
#[test]
fn the_phrase_separator_is_the_cores_middle_dot() {
    assert_eq!(
        overcoil_app::bindings::phrase_separator(),
        overcoil_app::core::strings::SOURCE_SEPARATOR
    );
    assert_eq!(overcoil_app::bindings::phrase_separator(), " \u{b7} ");
}

#[test]
fn the_more_marks_are_three_bullets_or_three_middle_dots() {
    assert_eq!(
        overcoil_app::bindings::more_mark(false),
        "\u{2022}\u{2022}\u{2022}"
    );
    assert_eq!(
        overcoil_app::bindings::more_mark(true),
        "\u{b7}\u{b7}\u{b7}"
    );
    assert_eq!(overcoil_app::bindings::close_mark(), "\u{d7}");
}

#[test]
fn what_is_left_of_a_wait_counts_minutes_up_and_hours_down() {
    use overcoil_app::bindings::remaining_words;
    assert_eq!(remaining_words(-5), "Less than a minute left");
    assert_eq!(remaining_words(59), "Less than a minute left");
    assert_eq!(remaining_words(60), "1 minute left");
    assert_eq!(remaining_words(11 * 60 + 1), "12 minutes left");
    assert_eq!(remaining_words(3600), "1 hour left");
    assert_eq!(remaining_words(3 * 3600 - 1), "2 hours left");
}

#[test]
fn a_choice_label_starts_with_its_filled_or_open_mark() {
    assert_eq!(
        overcoil_app::bindings::choice_label("Ask me first".to_owned(), true),
        "\u{25cf} Ask me first"
    );
    assert_eq!(
        overcoil_app::bindings::choice_label("Start over".to_owned(), false),
        "\u{25cb} Start over"
    );
}
