//! The protocol client against the transport, principals and examples contracts: the session
//! proof vectors of `authentication.json`, the hello and authenticate exchange fed with
//! `examples.json`, the credential file refusals and the socket's client-side checks.

use crate::support;

use std::collections::VecDeque;
use std::fs;
use std::io::{Read, Write};
use std::os::unix::fs::{MetadataExt, PermissionsExt};
use std::os::unix::net::UnixListener;
use std::path::PathBuf;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Duration;

use overcoil_app::client::credential::CredentialError;
use overcoil_app::client::{
    ClientError, Greeted, ProtocolClient, SocketTransport, Transport, TransportError, base64,
    load_credential, ops, proof,
};
use overcoil_fixtures::Manifest;
use overcoil_protocol::credential::Credential;
use overcoil_protocol::envelope::{Envelope, Request};
use overcoil_protocol::frame;
use overcoil_protocol::ops::{CommandListParams, ExportStatusParams, ExportTarget, OperationName};
use overcoil_protocol::starting::StartingRetry;
use serde_json::{Value, json};
use support::Examples;

#[test]
fn the_proof_matches_the_authentication_vectors() {
    let manifest = Manifest::load("protocol", "authentication").unwrap();
    for case in &manifest.cases {
        let input = &case.input().unwrap()["json"];
        let key = base64::decode_url(input["key"].as_str().unwrap()).unwrap();
        let challenge = base64::decode_url(input["challenge"].as_str().unwrap()).unwrap();
        let session_id = input["session_id"].as_str().unwrap();
        let principal_id = input["principal_id"].as_str().unwrap();
        let expected = case.expected().unwrap();
        let message = proof::message(session_id, principal_id, &challenge);
        let hex: String = message.iter().map(|byte| format!("{byte:02x}")).collect();
        assert_eq!(
            hex,
            expected["message_hex"].as_str().unwrap(),
            "{}",
            case.name
        );
        let computed = proof::proof(&key, session_id, principal_id, &challenge);
        let given = input["proof"].as_str().unwrap();
        match expected["outcome"].as_str().unwrap() {
            "authenticated" => assert_eq!(computed, given, "{}", case.name),
            _ => assert_ne!(computed, given, "{}", case.name),
        }
    }
}

/// A transport over queues: what the test puts in `incoming` is what the client receives.
#[derive(Default)]
struct MemoryTransport {
    incoming: VecDeque<Vec<u8>>,
    sent: Vec<Vec<u8>>,
    /// The timeout each receive was given, in order.
    timeouts: Vec<Option<Duration>>,
}

impl Transport for MemoryTransport {
    fn send(&mut self, payload: &[u8]) -> Result<(), TransportError> {
        self.sent.push(payload.to_vec());
        Ok(())
    }

    fn receive(&mut self, timeout: Option<Duration>) -> Result<Vec<u8>, TransportError> {
        self.timeouts.push(timeout);
        self.incoming.pop_front().ok_or(if timeout.is_some() {
            TransportError::ConnectionClosed
        } else {
            TransportError::Io("closed".to_owned())
        })
    }
}

fn credential() -> Credential {
    // The key of the authentication vectors: a fixture key that protects nothing.
    Credential {
        overcoil_credential: 1,
        principal_id: "prn_01j8x3m0a2b4c6d8e0f2g4h6j8".to_owned(),
        name: "local".to_owned(),
        key: "AAECAwQFBgcICQoLDA0ODxAREhMUFRYXGBkaGxwdHh8".to_owned(),
        enrollment_id: "enr_01j8x3m0a2b4c6d8e0f2g4h6j8".to_owned(),
        created_at: "2026-09-14T18:00:00Z".to_owned(),
    }
}

#[cfg(test)]
mod responses {
    use super::*;

    pub fn response_bytes(examples: &Examples, name: &str, id: &str) -> Vec<u8> {
        let mut response = serde_json::to_value(&examples.by_name[name].response).unwrap();
        response["id"] = Value::String(id.to_owned());
        serde_json::to_vec(&response).unwrap()
    }
}

use responses::response_bytes;

#[test]
fn hello_authenticate_and_call_follow_the_examples() {
    let examples = Examples::load();
    let mut transport = MemoryTransport::default();
    transport
        .incoming
        .push_back(response_bytes(&examples, "session-hello", "1"));
    transport
        .incoming
        .push_back(response_bytes(&examples, "session-authenticate", "2"));
    let event = json!({
        "protocol": 1, "type": "event", "subscription": null, "seq": 1,
        "event": "session.closing", "data": {"reason": "update"}
    });
    transport
        .incoming
        .push_back(serde_json::to_vec(&event).unwrap());
    transport
        .incoming
        .push_back(response_bytes(&examples, "command-list", "3"));
    transport
        .incoming
        .push_back(response_bytes(&examples, "run-request-not-approved", "4"));

    let greeted = Greeted::hello(transport, "local").unwrap();
    assert_eq!(
        greeted.hello_result().session_id,
        "ses_01j8x3k9m2p4q6r8s0t2v4w6y8"
    );
    let mut session = greeted.authenticate(&credential()).unwrap();
    assert_eq!(session.principal().name, "cli");
    assert!(session.serves(OperationName::CommandList));
    assert!(!session.serves(OperationName::RunCancel));

    let listing = ops::command_list(&mut session, &CommandListParams::default()).unwrap();
    assert_eq!(listing.items.len(), 1);
    let events = session.take_events();
    assert_eq!(events.len(), 1);
    assert_eq!(events[0].event, "session.closing");
    let error = session
        .call(
            OperationName::RunRequest,
            support::empty(),
            Some("rid".to_owned()),
        )
        .unwrap_err();
    assert!(error.is_refusal("not_approved"));
    assert_eq!(error.code(), "not_approved");

    // Every sent frame is a strict request; the proof is the vectors' proof for this session.
    let sent: Vec<Request> = session_sent(&session)
        .iter()
        .map(
            |payload| match serde_json::from_slice::<Envelope>(payload).unwrap() {
                Envelope::Request(request) => request,
                other => panic!("sent {other:?}"),
            },
        )
        .collect();
    assert_eq!(sent[0].op, "session.hello");
    assert_eq!(sent[0].params["client"]["kind"], "app");
    assert_eq!(sent[0].params["caller"]["run_context"], Value::Null);
    assert_eq!(sent[1].op, "session.authenticate");
    assert_eq!(
        sent[1].params["proof"],
        "FiuiSye91X5fGyO29V2ADf79mR-G3RCkyc4PuPeecWE"
    );
    assert_eq!(sent[3].request_id.as_deref(), Some("rid"));
    assert_eq!(
        sent.iter()
            .map(|request| request.id.as_str())
            .collect::<Vec<_>>(),
        ["1", "2", "3", "4"]
    );
}

/// The facts the redesigned screens show arrive in the types the core's model keeps: a command's
/// approval in force and its revision's provenance, a revision's approval time, a schedule's
/// proposer, decisions and forecast, and a slot's time and the commands asking for it.
#[test]
fn the_approval_schedule_and_secret_facts_reach_the_model_types() {
    let examples = Examples::load();
    let mut transport = MemoryTransport::default();
    for (name, id) in [
        ("session-hello", "1"),
        ("session-authenticate", "2"),
        ("command-list", "3"),
        ("command-revisions", "4"),
        ("schedule-show", "5"),
        ("secret-list", "6"),
    ] {
        transport
            .incoming
            .push_back(response_bytes(&examples, name, id));
    }
    let greeted = Greeted::hello(transport, "local").unwrap();
    let mut session = greeted.authenticate(&credential()).unwrap();

    let listing = ops::command_list(&mut session, &CommandListParams::default()).unwrap();
    let core = &listing.items[0].core;
    let approval = core.approval.as_ref().unwrap();
    assert_eq!(approval.generation, 1);
    assert_eq!(approval.recorded_at, "2026-09-14T18:12:00.000Z");
    assert_eq!(core.disabled_at, None);
    let revision = core.current_revision.as_ref().unwrap();
    assert_eq!(
        revision.principal_id.as_deref(),
        Some("prn_01j8x3p0a2b4c6d8e0f2g4h6j8")
    );

    let revisions = ops::command_revisions(&mut session, "personal/print-message").unwrap();
    assert_eq!(
        revisions.items[0].approved_at.as_deref(),
        Some(approval.recorded_at.as_str())
    );

    let schedule = ops::schedule_show(&mut session, "sch_01j8x3k9m2p4q6r8s0t2v4w6y8").unwrap();
    assert_eq!(
        schedule.core.proposed_by.as_deref(),
        Some("prn_01j8x3m0a2b4c6d8e0f2g4h6j8")
    );
    assert_eq!(
        schedule.core.enablement_recorded_at.as_deref(),
        Some("2026-09-15T06:45:00.000Z")
    );
    assert_eq!(
        schedule.core.due_if_enabled_at.as_deref(),
        Some("2026-09-15T07:00:00.000Z")
    );
    assert_eq!(schedule.enable_refusal, None);

    let slots = ops::secret_list(&mut session, &Default::default()).unwrap();
    assert_eq!(slots.items[0].value_set_at, "2026-09-20T09:00:00.000Z");
    assert_eq!(slots.items[0].referenced_by[0].variable, "SERVICE_TOKEN");
}

/// The export and retention facts reach the model's types, and a measure of what is kept with a
/// preview of lower limits asks for both and reads both back.
#[test]
fn the_export_and_retention_facts_reach_the_model_types() {
    let examples = Examples::load();
    let mut transport = MemoryTransport::default();
    for (name, id) in [
        ("session-hello", "1"),
        ("session-authenticate", "2"),
        ("command-list", "3"),
        ("export-status", "4"),
        ("retention-show-usage-and-preview", "5"),
    ] {
        transport
            .incoming
            .push_back(response_bytes(&examples, name, id));
    }
    let greeted = Greeted::hello(transport, "local").unwrap();
    let mut session = greeted.authenticate(&credential()).unwrap();

    let listing = ops::command_list(&mut session, &CommandListParams::default()).unwrap();
    let core = &listing.items[0].core;
    assert_eq!(core.raycast_refusal, None);
    assert_eq!(
        core.retention.as_ref().unwrap().run_max_age_ms,
        Some(86_400_000)
    );
    let status = ops::export_status(
        &mut session,
        &ExportStatusParams {
            target: ExportTarget::Raycast,
            page: None,
        },
    )
    .unwrap();
    assert_eq!(status.items[0].generated_at, "2026-09-15T09:00:00.000Z");

    let mut fewer = core.retention.clone().unwrap();
    fewer.run_max_count = Some(100);
    let measured = ops::retention_measure(&mut session, core.id.as_deref(), Some(fewer)).unwrap();
    assert_eq!(measured.usage.unwrap().runs, 161);
    assert_eq!(measured.preview.unwrap().runs, 61);
    let sent = session_sent(&session);
    let request: Request = match serde_json::from_slice::<Envelope>(sent.last().unwrap()).unwrap() {
        Envelope::Request(request) => request,
        other => panic!("sent {other:?}"),
    };
    assert_eq!(request.op, "retention.show");
    assert_eq!(request.params["usage"], true);
    assert_eq!(request.params["preview"]["run_max_count"], 100);
}

fn session_sent(session: &overcoil_app::client::Session<MemoryTransport>) -> Vec<Vec<u8>> {
    session.transport().sent.clone()
}

#[cfg(test)]
mod refusals {
    use super::*;

    /// A `runtime_starting` refusal answering request `id`.
    pub fn starting(id: &str) -> Vec<u8> {
        serde_json::to_vec(&json!({
            "protocol": 1, "type": "response", "id": id, "ok": false,
            "error": {"code": "runtime_starting", "message": "Starting.", "field": null,
                "spans": [], "diagnostics": [], "retryable": true, "next_step": null, "details": {}}
        }))
        .unwrap()
    }
}

use refusals::starting;

/// While the runtime answers `runtime_starting`, authentication and each later request are sent
/// again until the runtime serves them; after the bound, the refusal is the answer.
#[test]
fn requests_are_sent_again_while_the_runtime_is_starting() {
    let examples = Examples::load();
    // A bound no test reaches, so the counts below never race the clock.
    let within_bound = StartingRetry {
        interval: Duration::from_millis(1),
        bound: Duration::from_secs(60),
    };
    // A bound the first refusal already passes, since no wait fits in it. What the bound allows
    // in between is `StartingRetry::allows`, tested without a clock in the protocol crate.
    let past_bound = StartingRetry {
        interval: Duration::from_millis(1),
        bound: Duration::ZERO,
    };
    let mut transport = MemoryTransport::default();
    transport
        .incoming
        .push_back(response_bytes(&examples, "session-hello", "1"));
    transport.incoming.push_back(starting("2"));
    transport.incoming.push_back(starting("3"));
    transport
        .incoming
        .push_back(response_bytes(&examples, "session-authenticate", "4"));
    transport.incoming.push_back(starting("5"));
    transport
        .incoming
        .push_back(response_bytes(&examples, "command-list", "6"));
    let greeted = Greeted::hello(transport, "local")
        .unwrap()
        .with_starting_retry(within_bound);
    let mut session = greeted.authenticate(&credential()).unwrap();
    let listing = ops::command_list(&mut session, &CommandListParams::default()).unwrap();
    assert_eq!(listing.items.len(), 1);
    let ops: Vec<String> = session_sent(&session)
        .iter()
        .map(|payload| serde_json::from_slice::<Request>(payload).unwrap().op)
        .collect();
    assert_eq!(
        ops,
        [
            "session.hello",
            "session.authenticate",
            "session.authenticate",
            "session.authenticate",
            "command.list",
            "command.list"
        ]
    );

    // Past the bound: the first refusal is the answer.
    let mut transport = MemoryTransport::default();
    transport
        .incoming
        .push_back(response_bytes(&examples, "session-hello", "1"));
    transport
        .incoming
        .push_back(response_bytes(&examples, "session-authenticate", "2"));
    for id in 3..=12 {
        transport.incoming.push_back(starting(&id.to_string()));
    }
    let mut session = Greeted::hello(transport, "local")
        .unwrap()
        .with_starting_retry(past_bound)
        .authenticate(&credential())
        .unwrap();
    let error = ops::command_list(&mut session, &CommandListParams::default()).unwrap_err();
    assert!(error.is_refusal("runtime_starting"), "{error}");
    let attempts = session_sent(&session).len() - 2;
    assert_eq!(attempts, 1, "{attempts} attempts");
}

#[test]
fn a_hello_the_client_cannot_use_is_a_handshake_error() {
    let examples = Examples::load();
    let mut transport = MemoryTransport::default();
    let mut hello = serde_json::to_value(&examples.by_name["session-hello"].response).unwrap();
    hello["result"]["challenge"] = Value::Null;
    transport
        .incoming
        .push_back(serde_json::to_vec(&hello).unwrap());
    let error = Greeted::hello(transport, "local").err().unwrap();
    assert!(matches!(error, ClientError::Handshake(_)), "{error}");

    let error = Greeted::hello(MemoryTransport::default(), "local")
        .err()
        .unwrap();
    assert_eq!(
        error,
        ClientError::Transport(TransportError::ConnectionClosed)
    );
    assert_eq!(error.code(), "runtime_unavailable");

    let mut transport = MemoryTransport::default();
    transport.incoming.push_back(b"[1]".to_vec());
    let error = Greeted::hello(transport, "local").err().unwrap();
    assert!(matches!(
        error,
        ClientError::Transport(TransportError::InvalidFrame(_))
    ));
    assert_eq!(error.code(), "internal_error");
}

#[cfg(test)]
mod dirs {
    use super::*;

    /// A directory under a prefix no other module's directories use: the modules share one
    /// process, so the process ID no longer tells them apart.
    pub fn temp_dir() -> PathBuf {
        static COUNTER: AtomicUsize = AtomicUsize::new(0);
        let base = std::env::temp_dir().join(format!(
            "ocl{}-{}",
            std::process::id(),
            COUNTER.fetch_add(1, Ordering::Relaxed)
        ));
        let _ = fs::remove_dir_all(&base);
        fs::create_dir_all(&base).unwrap();
        base
    }
}

use dirs::temp_dir;

#[test]
fn the_credential_file_is_refused_unless_it_is_private() {
    let dir = temp_dir();
    let path = dir.join("local.json");
    fs::write(&path, serde_json::to_vec(&credential()).unwrap()).unwrap();
    fs::set_permissions(&path, fs::Permissions::from_mode(0o600)).unwrap();
    let uid = fs::metadata(&path).unwrap().uid();
    let loaded = load_credential(&path, uid).unwrap();
    assert_eq!(loaded.principal_id, credential().principal_id);
    assert!(
        !format!("{loaded:?}").contains("AAECAwQF"),
        "the key never reaches Debug output"
    );

    fs::set_permissions(&path, fs::Permissions::from_mode(0o640)).unwrap();
    let error = load_credential(&path, uid).unwrap_err();
    assert_eq!(error, CredentialError::Untrusted { path: path.clone() });
    assert_eq!(error.reason(), Some("credential_untrusted"));
    fs::set_permissions(&path, fs::Permissions::from_mode(0o600)).unwrap();
    assert!(matches!(
        load_credential(&path, uid + 1).unwrap_err(),
        CredentialError::Untrusted { .. }
    ));

    let link = dir.join("link.json");
    std::os::unix::fs::symlink(&path, &link).unwrap();
    assert!(matches!(
        load_credential(&link, uid).unwrap_err(),
        CredentialError::Untrusted { .. }
    ));

    assert!(matches!(
        load_credential(&dir.join("missing.json"), uid).unwrap_err(),
        CredentialError::Missing { .. }
    ));

    fs::write(&path, b"{").unwrap();
    fs::set_permissions(&path, fs::Permissions::from_mode(0o600)).unwrap();
    assert!(matches!(
        load_credential(&path, uid).unwrap_err(),
        CredentialError::Malformed { .. }
    ));

    let mut old = serde_json::to_value(credential()).unwrap();
    old["overcoil_credential"] = json!(2);
    fs::write(&path, serde_json::to_vec(&old).unwrap()).unwrap();
    fs::set_permissions(&path, fs::Permissions::from_mode(0o600)).unwrap();
    let error = load_credential(&path, uid).unwrap_err();
    assert!(
        matches!(error, CredentialError::Malformed { .. }),
        "{error}"
    );
    assert_eq!(ClientError::from(error).code(), "client_not_enrolled");
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn the_socket_transport_checks_the_path_before_connecting() {
    let dir = temp_dir();
    let uid = fs::metadata(&dir).unwrap().uid();
    let socket = dir.join("p.sock");
    assert_eq!(
        SocketTransport::connect(&socket, uid).err().unwrap(),
        TransportError::SocketMissing
    );
    let long = dir.join("x".repeat(120));
    assert_eq!(
        SocketTransport::connect(&long, uid).err().unwrap(),
        TransportError::SocketPathTooLong
    );
    fs::write(&socket, b"").unwrap();
    assert_eq!(
        SocketTransport::connect(&socket, uid).err().unwrap(),
        TransportError::SocketUntrusted
    );
    fs::remove_file(&socket).unwrap();

    let listener = UnixListener::bind(&socket).unwrap();
    assert_eq!(
        SocketTransport::connect(&socket, uid + 1).err().unwrap(),
        TransportError::SocketUntrusted
    );
    let server = std::thread::spawn(move || {
        let (mut stream, _) = listener.accept().unwrap();
        let mut prefix = [0u8; 4];
        stream.read_exact(&mut prefix).unwrap();
        let length = u32::from_be_bytes(prefix) as usize;
        let mut payload = vec![0u8; length];
        stream.read_exact(&mut payload).unwrap();
        let reply = frame::encode(b"{\"echo\":true}").unwrap();
        stream.write_all(&reply).unwrap();
        stream.write_all(&0u32.to_be_bytes()).unwrap();
        payload
    });
    let mut transport = SocketTransport::connect(&socket, uid).unwrap();
    transport.send(b"{\"hello\":1}").unwrap();
    let reply = transport.receive(Some(Duration::from_secs(5))).unwrap();
    assert_eq!(reply, b"{\"echo\":true}");
    // A zero length prefix is refused before any payload is read.
    let error = transport.receive(Some(Duration::from_secs(5))).unwrap_err();
    assert!(matches!(error, TransportError::InvalidFrame(_)), "{error}");
    assert_eq!(server.join().unwrap(), b"{\"hello\":1}");

    // The listener is gone but its path remains: nothing accepts the connection. Its listener is
    // one only a short-lived child process ever held, for the reason `abandoned_socket` gives.
    drop(transport);
    let stale = dir.join("stale.sock");
    support::abandoned_socket(&stale);
    assert_eq!(
        SocketTransport::connect(&stale, uid).err().unwrap(),
        TransportError::ConnectionRefused
    );
    assert_eq!(
        TransportError::ConnectionRefused.reason(),
        Some("connection_refused")
    );
    let _ = fs::remove_dir_all(&dir);
}

/// Every response after the hello is waited for at most the approval channel's bound, so a
/// runtime that stops answering is a transport error, never a read that doesn't end.
#[test]
fn every_response_is_waited_for_within_a_bound() {
    let examples = Examples::load();
    let mut transport = MemoryTransport::default();
    transport
        .incoming
        .push_back(response_bytes(&examples, "session-hello", "1"));
    transport
        .incoming
        .push_back(response_bytes(&examples, "session-authenticate", "2"));
    transport
        .incoming
        .push_back(response_bytes(&examples, "command-list", "3"));
    let mut session = Greeted::hello(transport, "local")
        .unwrap()
        .authenticate(&credential())
        .unwrap();
    ops::command_list(&mut session, &CommandListParams::default()).unwrap();
    // Nothing more comes: the wait runs out as a transport error.
    let error = ops::command_list(&mut session, &CommandListParams::default()).unwrap_err();
    assert!(matches!(error, ClientError::Transport(_)), "{error}");
    let bound = Some(overcoil_app::approval::RESPONSE_TIMEOUT);
    assert_eq!(
        session.transport().timeouts,
        [
            Some(overcoil_app::client::HANDSHAKE_TIMEOUT),
            bound,
            bound,
            bound
        ]
    );
}

/// A wait that runs out before the first frame is the handshake's timeout; one after it is an
/// I/O error, since the hello was answered.
#[test]
fn a_read_that_runs_out_after_the_hello_is_not_the_handshakes() {
    let dir = temp_dir();
    let uid = fs::metadata(&dir).unwrap().uid();
    let socket = dir.join("t.sock");
    let listener = UnixListener::bind(&socket).unwrap();
    let (done, finished) = std::sync::mpsc::channel::<()>();
    let server = std::thread::spawn(move || {
        let (mut stream, _) = listener.accept().unwrap();
        let _ = finished.recv();
        stream
            .write_all(&frame::encode(b"{\"hello\":true}").unwrap())
            .unwrap();
        let _ = finished.recv();
    });
    let mut transport = SocketTransport::connect(&socket, uid).unwrap();
    assert_eq!(
        transport
            .receive(Some(Duration::from_millis(20)))
            .unwrap_err(),
        TransportError::HandshakeTimeout
    );
    done.send(()).unwrap();
    assert_eq!(
        transport.receive(Some(Duration::from_secs(5))).unwrap(),
        b"{\"hello\":true}"
    );
    let error = transport
        .receive(Some(Duration::from_millis(20)))
        .unwrap_err();
    assert!(matches!(error, TransportError::Io(_)), "{error}");
    done.send(()).unwrap();
    server.join().unwrap();
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn a_frame_buffered_before_the_runtime_closes_is_still_received() {
    let dir = temp_dir();
    let uid = fs::metadata(&dir).unwrap().uid();
    let socket = dir.join("c.sock");
    let listener = UnixListener::bind(&socket).unwrap();
    let server = std::thread::spawn(move || {
        let (mut stream, _) = listener.accept().unwrap();
        stream
            .write_all(&frame::encode(b"{\"last\":true}").unwrap())
            .unwrap();
    });
    let mut transport = SocketTransport::connect(&socket, uid).unwrap();
    // The runtime has written its frame and closed before the client first sets a timeout.
    server.join().unwrap();
    let reply = transport.receive(Some(Duration::from_secs(5))).unwrap();
    assert_eq!(reply, b"{\"last\":true}");
    // Only the operating system's refusal is passed over; a timeout it can't hold still fails.
    let error = transport.receive(Some(Duration::ZERO)).unwrap_err();
    assert!(matches!(error, TransportError::Io(_)), "{error}");
    assert_eq!(
        transport.receive(Some(Duration::from_secs(5))).unwrap_err(),
        TransportError::ConnectionClosed
    );
    let _ = fs::remove_dir_all(&dir);
}
