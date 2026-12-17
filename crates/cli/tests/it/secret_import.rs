//! Secrets imported from a file, end to end against the runtime in this process: `overcoil
//! secret import` makes the request and waits for the person; the app's approval-channel client
//! reads it from `request.pending` and saves it with the assertion its challenge binds;
//! `request status` reports it decided, `secret list` names the slots, and a command approved
//! with a grant of one receives its value, which no output, document or stored byte holds.
//!
//! Beside it, a value piped into `overcoil secret add` takes the same way to a command.
//!
//! The file and its values are fake, and the keychain is the fixture's in-memory one.

#![cfg(debug_assertions)]

use crate::support;

use std::sync::Arc;
use std::time::{Duration, Instant};

use overcoil_app::approval::ApprovalClient;
use overcoil_cli::{Environment, Host};
use overcoil_protocol::decisions::{
    AdmissionDecision, DecisionChallengeParams, SecretImportDecision,
};
use overcoil_protocol::ops::RunPolicy;
use overcoil_protocol::presence::{PresenceAssertion, PresenceChallenge, PresenceMethod};
use serde_json::json;
use support::runtime::{AcceptingVerifier, Fixture};
use support::{Captured, cli};

#[cfg(test)]
mod helpers {
    use super::*;

    pub const FAKE_TOKEN: &str = "fake-import-token-4d1a";
    pub const FAKE_OTHER: &str = "fake-import-other-90cb";
    pub const FAKE_TYPED: &str = "fake-typed-token-b37e";
    pub const COMMAND_ID: &str = "4b3a2c1d-0e9f-4a8b-9c7d-6e5f4a3b7a01";

    pub fn run(args: &[&str], host: &Host) -> Captured {
        let local = Environment {
            client: Some("local".to_owned()),
            run_context: None,
        };
        cli(args, b"", &local, host)
    }

    /// A command that writes its `SERVICE_TOKEN`, redacted in its output, and the value's
    /// length, which is not, so the test sees the run received the whole value.
    pub fn command() -> Vec<u8> {
        let script = r#"printf 'len:%s|value:%s' "${#SERVICE_TOKEN}" "$SERVICE_TOKEN""#;
        let argv = serde_json::to_string(&json!(["/bin/sh", "-c", script])).unwrap();
        format!(
            "---\novercoil: 1\nid: \"{COMMAND_ID}\"\nname: token-user\ntitle: Token user\n\
             risk: low\ncwd: /tmp\ntimeout_seconds: 30\nenv:\n  SERVICE_TOKEN: {{secret: fake_import_token}}\n\
             ---\n\n# Token user\n\nUses a token.\n\n## Run\n\n```argv\n{argv}\n```\n"
        )
        .into_bytes()
    }

    /// The assertion the person's Touch ID gives for `challenge`.
    pub fn presence(challenge: PresenceChallenge) -> PresenceAssertion {
        PresenceAssertion {
            presence_assertion: challenge.presence_assertion,
            challenge: challenge.challenge,
            decision_fingerprint: challenge.decision_fingerprint,
            method: PresenceMethod::Biometry,
            authenticated_at: challenge.issued_at,
        }
    }

    /// Approves `token-user` with a grant of `fake_import_token` through the app's client, runs
    /// it, and checks the run received the whole of `value`. Answers the run's request and its
    /// output.
    pub fn granted_run(mut app: ApprovalClient, host: &Host, value: &str) -> (Captured, Captured) {
        let shown = app
            .call("command.show", json!({"command": COMMAND_ID}))
            .unwrap();
        let digest = |member: &str| shown[member].as_str().unwrap().to_owned();
        let admission = AdmissionDecision {
            command_id: COMMAND_ID.to_owned(),
            executable_digest: digest("executable_digest"),
            schema_digest: digest("schema_digest"),
            policy: RunPolicy::AllowScoped,
            scope: json!({"kind": "any_valid"}).as_object().cloned(),
            target: None,
            profiles: Vec::new(),
            secret_grants: vec![
                json!({"slot": "fake_import_token", "variable": "SERVICE_TOKEN"})
                    .as_object()
                    .cloned()
                    .unwrap(),
            ],
            examples_override: false,
            children: None,
            step_grants: None,
            approve_children: Vec::new(),
            reacknowledge: Vec::new(),
        };
        let challenge = app.challenge(&admission).unwrap().challenge;
        app.admit(&admission, Some(presence(challenge))).unwrap();
        drop(app);
        let requested = run(&["--json", "run", "token-user"], host);
        let run_id = requested.document().run_id.expect("a run");
        let started = Instant::now();
        loop {
            let status = run(&["--json", "run", "status", &run_id], host).document();
            if status.state.as_deref() == Some("succeeded") {
                break;
            }
            assert!(
                !overcoil_cli::document::TERMINAL_STATES
                    .contains(&status.state.as_deref().unwrap()),
                "{status:?}"
            );
            assert!(started.elapsed() < Duration::from_secs(20), "{status:?}");
            std::thread::sleep(Duration::from_millis(50));
        }
        let output = run(&["run", "output", &run_id], host);
        let text = output.stdout_text();
        assert!(
            text.contains(&format!("len:{}", value.len())),
            "the run received the whole value: {text}"
        );
        (requested, output)
    }

    pub fn holds_no_fake(text: &str) {
        for fake in [FAKE_TOKEN, FAKE_OTHER, FAKE_TYPED] {
            assert!(!text.contains(fake), "a value reached {text}");
        }
    }

    /// Whether any file under `dir` holds `needle`.
    pub fn stored_under(dir: &std::path::Path, needle: &str) -> bool {
        std::fs::read_dir(dir).unwrap().any(|entry| {
            let path = entry.unwrap().path();
            if path.is_dir() {
                stored_under(&path, needle)
            } else {
                std::fs::read(&path)
                    .map(|bytes| {
                        bytes
                            .windows(needle.len())
                            .any(|window| window == needle.as_bytes())
                    })
                    .unwrap_or(false)
            }
        })
    }
}

use helpers::*;

#[test]
fn an_imported_secret_reaches_a_command_and_nothing_else() {
    let mut fixture = Fixture::new();
    fixture.command("token-user", &command(), None);
    fixture.peer_verifier = Arc::new(AcceptingVerifier);
    fixture.start();
    let host = fixture.host();
    let file = fixture.temp.write(
        "keys.env",
        format!("FAKE_TOKEN={FAKE_TOKEN}\nexport FAKE_OTHER='{FAKE_OTHER}'\n").as_bytes(),
    );
    let file = file.to_string_lossy().into_owned();

    // The agent asks; the request waits for the person, and the CLI exits 7.
    let asked = run(
        &[
            "--json",
            "secret",
            "import",
            "--from",
            &file,
            "--key",
            "FAKE_TOKEN",
            "--slot",
            "fake_import_token",
            "--key",
            "FAKE_OTHER",
            "--slot",
            "fake_import_other",
            "--key",
            "FAKE_MISSING",
            "--slot",
            "fake_import_missing",
            "--request-id",
            "import-1",
        ],
        &host,
    );
    let document = asked.document();
    assert_eq!(asked.code, 7, "{document:?}");
    assert_eq!(document.command, "secret import");
    assert_eq!(document.state.as_deref(), Some("pending"));
    let request_id = document.result.as_ref().unwrap()["request_id"]
        .as_str()
        .unwrap()
        .to_owned();
    let human = run(&["request", "status", &request_id], &host);
    assert_eq!(human.code, 7);
    assert!(human.stdout_text().contains("pending"));

    // The app reads it and the person saves it with one Touch ID.
    let socket = fixture.running.as_ref().unwrap().approval_socket();
    let uid = overcoil_runtime::platform::current_uid();
    let mut app = ApprovalClient::connect(&socket, uid, "test").unwrap();
    let pending = app.call("request.pending", json!({})).unwrap();
    let request = &pending["requests"][0];
    assert_eq!(request["kind"], "secret_import");
    assert_eq!(request["request_id"], json!(request_id));
    let decision: SecretImportDecision =
        serde_json::from_value(request["decision"].clone()).unwrap();
    assert_eq!(decision.file, file);
    let challenge = app
        .challenge_for(&DecisionChallengeParams::secret_import(
            &request_id,
            decision.clone(),
        ))
        .unwrap()
        .challenge;
    let saved = app
        .import_secrets(&request_id, &decision, Some(presence(challenge)))
        .unwrap();
    let slots: Vec<&str> = saved.slots.iter().map(|slot| slot.slot.as_str()).collect();
    assert_eq!(slots, ["fake_import_token", "fake_import_other"]);
    assert_eq!(saved.failures.len(), 1);
    assert_eq!(saved.failures[0].slot, "fake_import_missing");

    let decided = run(&["--json", "request", "status", &request_id], &host);
    assert_eq!(decided.code, 0);
    assert_eq!(decided.document().state.as_deref(), Some("decided"));
    let told = run(&["request", "status", &request_id], &host);
    assert!(
        told.stdout_text()
            .contains("not saved: fake_import_missing\tkey_not_found"),
        "{}",
        told.stdout_text()
    );
    let listed = run(&["--json", "secret", "list"], &host);
    assert_eq!(listed.code, 0);
    let items = listed.document().result.unwrap()["items"].clone();
    let names: Vec<&str> = items
        .as_array()
        .unwrap()
        .iter()
        .map(|item| item["slot"].as_str().unwrap())
        .collect();
    assert_eq!(names, ["fake_import_other", "fake_import_token"]);

    // The command's one tap grants the imported slot, and its run receives the value.
    let (requested, output) = granted_run(app, &host, FAKE_TOKEN);
    for captured in [
        &asked, &human, &decided, &told, &listed, &requested, &output,
    ] {
        holds_no_fake(&captured.stdout_text());
        holds_no_fake(&captured.stderr_text());
    }
    holds_no_fake(&serde_json::to_value(&saved).unwrap().to_string());
    fixture.stop();
    for fake in [FAKE_TOKEN, FAKE_OTHER] {
        assert!(
            !stored_under(&fixture.support, fake),
            "a stored byte holds {fake}"
        );
    }
    assert_eq!(
        fixture.keys.secret("fake_import_token").unwrap().expose(),
        FAKE_TOKEN
    );
}

/// Each `--key` or `--whole-file` pairs with the `--slot` after it, and a pair left open is a
/// usage error before anything is sent.
#[test]
fn the_pairs_are_read_in_the_order_written() {
    let host = support::no_host();
    for args in [
        &["secret", "import", "--from", "/k.env", "--slot", "a"][..],
        &["secret", "import", "--from", "/k.env", "--key", "A"][..],
        &[
            "secret", "import", "--from", "/k.env", "--key", "A", "--key", "B", "--slot", "b",
        ][..],
        &["secret", "import", "--from", "/k.env"][..],
        &["secret", "import", "--key", "A", "--slot", "a"][..],
    ] {
        let captured = run(&[&["--json"][..], args].concat(), &host);
        let document = captured.document();
        assert_eq!(
            document.error.as_ref().map(|error| error.code.as_str()),
            Some("usage_error"),
            "{args:?}: {document:?}"
        );
    }
}

/// A value piped into `overcoil secret add` waits for the person with a request that holds only
/// its slot; the app's client saves it with a fake assertion; a command granted the slot
/// receives it; and no output, document or stored byte holds it.
#[test]
fn a_typed_secret_reaches_a_command_and_nothing_else() {
    let mut fixture = Fixture::new();
    fixture.command("token-user", &command(), None);
    fixture.peer_verifier = Arc::new(AcceptingVerifier);
    fixture.start();
    let host = fixture.host();
    let local = Environment {
        client: Some("local".to_owned()),
        run_context: None,
    };
    let asked = cli(
        &["--json", "secret", "add", "fake_import_token"],
        format!("{FAKE_TYPED}\n").as_bytes(),
        &local,
        &host,
    );
    let document = asked.document();
    assert_eq!(asked.code, 7, "{document:?}");
    assert_eq!(document.command, "secret add");
    assert_eq!(document.state.as_deref(), Some("pending"));
    let request_id = document.result.as_ref().unwrap()["request_id"]
        .as_str()
        .unwrap()
        .to_owned();

    let socket = fixture.running.as_ref().unwrap().approval_socket();
    let uid = overcoil_runtime::platform::current_uid();
    let mut app = ApprovalClient::connect(&socket, uid, "test").unwrap();
    let pending = app.call("request.pending", json!({})).unwrap();
    assert_eq!(pending["requests"][0]["kind"], "secret_add");
    assert_eq!(
        pending["requests"][0]["decision"],
        json!({"slot": "fake_import_token"})
    );
    let challenge = app
        .challenge_for(&DecisionChallengeParams::secret_add(
            &request_id,
            "fake_import_token",
        ))
        .unwrap()
        .challenge;
    let saved = app
        .save_typed_secret(&request_id, "fake_import_token", Some(presence(challenge)))
        .unwrap();
    assert_eq!(saved.saved.slot, "fake_import_token");
    let decided = run(&["--json", "request", "status", &request_id], &host);
    assert_eq!(decided.document().state.as_deref(), Some("decided"));
    let listed = run(&["--json", "secret", "list"], &host);
    assert_eq!(
        listed.document().result.unwrap()["items"][0]["slot"],
        "fake_import_token"
    );

    let (requested, output) = granted_run(app, &host, FAKE_TYPED);
    for captured in [&asked, &decided, &listed, &requested, &output] {
        holds_no_fake(&captured.stdout_text());
        holds_no_fake(&captured.stderr_text());
    }
    holds_no_fake(&serde_json::Value::Object(pending).to_string());
    fixture.stop();
    assert!(
        !stored_under(&fixture.support, FAKE_TYPED),
        "a stored byte holds the value"
    );
    assert_eq!(
        fixture.keys.secret("fake_import_token").unwrap().expose(),
        FAKE_TYPED
    );
}

/// `secret add` takes the value from standard input only: a terminal, which would show it, is a
/// usage error before anything is sent, and so are a missing slot and an extra argument.
#[test]
fn a_typed_secret_comes_from_standard_input_only() {
    let local = Environment {
        client: Some("local".to_owned()),
        run_context: None,
    };
    let terminal = Host {
        support: Err("no support directory in this test".to_owned()),
        stdin_terminal: true,
    };
    let refused = cli(
        &["--json", "secret", "add", "fake_slot"],
        b"",
        &local,
        &terminal,
    );
    let document = refused.document();
    assert_eq!(refused.code, 2, "{document:?}");
    assert_eq!(document.error.unwrap().code, "usage_error");
    for args in [
        &["--json", "secret", "add"][..],
        &["--json", "secret", "add", "a", "b"][..],
        &["--json", "secret", "add", "a", "--value", "x"][..],
    ] {
        let captured = run(args, &support::no_host());
        assert_eq!(captured.code, 2, "{args:?}");
    }
}
