//! Negative cases of the approval channel over the real sockets, with the verifier substituted
//! behind the platform interface: forged, malformed and oversized frames, a session that skips
//! or repeats its hello, a presence assertion carried to another decision or past a change of
//! state, replayed and racing decisions, and a protocol-endpoint client presenting itself as
//! the app. Every refusal is checked to append nothing.

#![cfg(debug_assertions)]

use crate::support;

use overcoil_protocol::decisions::APPROVAL_ONLY;
use overcoil_protocol::envelope::Response;
use overcoil_protocol::frame::MAX_FRAME_BYTES;
use overcoil_store::policy::Policy;
use serde_json::{Map, Value, json};
use support::{Client, Temp, base_command, start_runtime};

#[cfg(test)]
mod helpers {
    use super::*;

    pub const COMMAND_ID: &str = "4b3a2c1d-0e9f-4a8b-9c7d-6e5f4a3b2c1d";
    pub const APP_PRINCIPAL_ID: &str = "prn_00000000000000000000000000";

    pub fn code(response: &Response) -> &str {
        response
            .error
            .as_ref()
            .map_or("", |error| error.code.as_str())
    }

    pub fn reason(response: &Response) -> Option<&str> {
        response
            .error
            .as_ref()
            .and_then(|error| error.details.get("reason"))
            .and_then(Value::as_str)
    }

    /// The admission decision for the fixture command's current digests.
    pub fn decision(shown: &Map<String, Value>, policy: &str, scope: Value) -> Value {
        json!({
            "command_id": COMMAND_ID,
            "executable_digest": shown["executable_digest"],
            "schema_digest": shown["schema_digest"],
            "policy": policy,
            "scope": scope,
            "target": null,
            "profiles": [],
            "secret_grants": [],
        })
    }

    pub fn assertion(challenge: &Value) -> Value {
        json!({
            "presence_assertion": 1,
            "challenge": challenge["challenge"],
            "decision_fingerprint": challenge["decision_fingerprint"],
            "method": "biometry",
            "authenticated_at": challenge["issued_at"],
        })
    }

    pub async fn show(client: &mut Client) -> Map<String, Value> {
        client
            .call("command.show", json!({"command": COMMAND_ID}), None)
            .await
            .result
            .unwrap()
    }

    pub async fn app(running: &overcoil_runtime::serve::Running) -> Client {
        let mut app = Client::connect(&running.approval_socket()).await;
        let hello = app.hello().await;
        assert!(hello.ok, "{:?}", hello.error);
        app
    }

    pub fn records(temp: &Temp) -> usize {
        temp.open_store().records().unwrap().len()
    }

    pub fn frame(payload: &[u8]) -> Vec<u8> {
        let mut bytes = u32::try_from(payload.len()).unwrap().to_be_bytes().to_vec();
        bytes.extend_from_slice(payload);
        bytes
    }
}

use helpers::*;

#[tokio::test]
async fn forged_and_malformed_frames_on_the_approval_endpoint_change_nothing() {
    let temp = Temp::new();
    temp.write_command("base", &base_command());
    let running = start_runtime(&temp).await;
    let before = records(&temp);
    let shown = show(&mut app(&running).await).await;
    let admit = json!({
        "protocol": 1, "type": "request", "id": "9", "op": "decision.admit",
        "params": {"decision": decision(&shown, "confirm", Value::Null), "presence": null}
    });

    // Frames the framing refuses: each is answered once with a null `id` and `invalid_frame`,
    // the connection closes, and a decision inside one is never acted on. `N` of zero, `N` past
    // the bound (whose payload is never read), bytes that aren't UTF-8, a top-level array, a
    // duplicated member that would name two operations, and a fractional number.
    let too_long = (MAX_FRAME_BYTES + 1).to_be_bytes().to_vec();
    let duplicated = admit.to_string().replacen(
        "\"op\":\"decision.admit\"",
        "\"op\":\"decision.admit\",\"op\":\"run.pending\"",
        1,
    );
    let fractional = admit
        .to_string()
        .replacen("\"protocol\":1", "\"protocol\":1.0", 1);
    assert_ne!(duplicated, admit.to_string());
    assert_ne!(fractional, admit.to_string());
    let refused_frames: Vec<(&str, Vec<u8>)> = vec![
        ("empty", vec![0, 0, 0, 0]),
        ("too long", too_long),
        ("not UTF-8", frame(&[0x7b, 0xff, 0x7d])),
        ("an array", frame(b"[]")),
        ("a duplicated member", frame(duplicated.as_bytes())),
        ("a fractional number", frame(fractional.as_bytes())),
    ];
    for (what, bytes) in &refused_frames {
        // As the first frame, and after a hello.
        for greet in [false, true] {
            let mut peer = if greet {
                app(&running).await
            } else {
                Client::connect(&running.approval_socket()).await
            };
            peer.send_bytes(bytes).await;
            let response = peer.next_response().await;
            assert_eq!(response.id, None, "{what}");
            assert_eq!(code(&response), "invalid_frame", "{what}");
            assert_eq!(
                peer.next_object().await,
                None,
                "{what}: the connection closes"
            );
        }
    }

    // Envelopes the runtime refuses without acting on them: a response or an event the peer
    // forges, another protocol version, a request ID on an operation that takes none, and an
    // unknown member. After a hello the session stays open, and still decides nothing.
    let forged = [
        json!({"protocol": 1, "type": "response", "id": "9", "ok": true, "result": {}}),
        json!({"protocol": 1, "type": "event", "subscription": null, "seq": 1, "event": "session.closing", "data": {"reason": "shutdown"}}),
        {
            let mut other = admit.clone();
            other["protocol"] = json!(2);
            other
        },
        {
            let mut with_request_id = admit.clone();
            with_request_id["request_id"] = json!("r-1");
            with_request_id
        },
        {
            let mut extra = admit.clone();
            extra["approved"] = json!(true);
            extra
        },
    ];
    let mut peer = app(&running).await;
    for envelope in &forged {
        peer.send_payload(envelope.to_string().as_bytes()).await;
        let response = peer.next_response().await;
        assert_eq!(code(&response), "invalid_envelope", "{envelope}");
    }
    let listed = peer.call("command.list", json!({}), None).await;
    assert!(listed.ok, "the session is still open: {:?}", listed.error);

    // A second hello on a session that already has one is refused, and changes nothing.
    let again = peer.hello().await;
    assert_eq!(code(&again), "session_not_ready");

    assert_eq!(records(&temp), before, "no frame above appended a record");
    assert_eq!(show(&mut peer).await["review_state"], "proposed");
    running.stop().await;
}

#[tokio::test]
async fn a_session_that_skips_its_hello_is_closed_before_anything_is_decided() {
    let temp = Temp::new();
    temp.write_command("base", &base_command());
    let running = start_runtime(&temp).await;
    let before = records(&temp);
    let shown = show(&mut app(&running).await).await;

    // Every approval-only operation, and an ordinary one, as the first frame of a verified
    // connection: `session_not_ready`, then the connection closes.
    let mut first_frames: Vec<(String, Value)> = APPROVAL_ONLY
        .iter()
        .map(|op| ((*op).to_owned(), json!({})))
        .collect();
    first_frames.push((
        "decision.admit".to_owned(),
        json!({"decision": decision(&shown, "confirm", Value::Null), "presence": null}),
    ));
    first_frames.push(("command.list".to_owned(), json!({})));
    for (op, params) in first_frames {
        let mut peer = Client::connect(&running.approval_socket()).await;
        let refused = peer.call(&op, params, None).await;
        assert_eq!(code(&refused), "session_not_ready", "{op}");
        assert_eq!(
            refused.error.as_ref().unwrap().details["state"],
            "connected",
            "{op}"
        );
        assert_eq!(
            peer.next_object().await,
            None,
            "{op}: the connection closes"
        );
    }

    // A hello the runtime refuses leaves no session behind either: a caller inside a run, and
    // an offer out of order.
    for (hello, expected) in [
        (
            json!({"versions": [1], "client": {"kind": "app", "name": "app", "version": "0"}, "caller": {"run_context": "run_01j8x3n1b3c5d7e9f1g3h5j7k9"}}),
            "nested_runs_unsupported",
        ),
        (
            json!({"versions": [2, 1], "client": {"kind": "app", "name": "app", "version": "0"}, "caller": {"run_context": null}}),
            "invalid_params",
        ),
    ] {
        let mut peer = Client::connect(&running.approval_socket()).await;
        let refused = peer.call("session.hello", hello, None).await;
        assert_eq!(code(&refused), expected);
        assert_eq!(
            peer.next_object().await,
            None,
            "{expected}: the connection closes"
        );
    }
    assert_eq!(records(&temp), before);
    running.stop().await;
}

#[tokio::test]
async fn a_presence_assertion_binds_one_decision_in_one_state() {
    let temp = Temp::new();
    temp.write_command("base", &base_command());
    let running = start_runtime(&temp).await;
    let mut app = app(&running).await;
    let shown = show(&mut app).await;
    let scoped = decision(&shown, "allow_scoped", json!({"kind": "any_valid"}));
    let before = records(&temp);

    // An assertion for a profile decision carried to an admission.
    let profile = app
        .call(
            "decision.challenge",
            json!({"profile_save": {"name": "tools", "base_revision": null, "profile": {"overcoil_profile": 1, "path_prepend": [], "pass": [], "set": {}}}}),
            None,
        )
        .await;
    assert!(profile.ok, "{:?}", profile.error);
    let for_profile = assertion(&profile.result.unwrap()["challenge"]);
    let refused = app
        .call(
            "decision.admit",
            json!({"decision": scoped, "presence": for_profile}),
            None,
        )
        .await;
    assert_eq!(
        (code(&refused), reason(&refused)),
        ("presence_required", Some("decision_mismatch"))
    );

    // An assertion for this admission, obtained before another admission changed what this one
    // would append: the generation moved, so the payload is not the one the person saw.
    let issued = app
        .call("decision.challenge", json!({"decision": scoped}), None)
        .await
        .result
        .unwrap();
    assert_eq!(issued["payload"]["generation"], 1);
    let for_generation_one = assertion(&issued["challenge"]);
    let other = app.admit(json!({"decision": scoped})).await;
    assert!(other.ok, "{:?}", other.error);
    let refused = app
        .call(
            "decision.admit",
            json!({"decision": scoped, "presence": for_generation_one}),
            None,
        )
        .await;
    assert_eq!(
        (code(&refused), reason(&refused)),
        ("presence_required", Some("decision_mismatch"))
    );
    // The refusal consumed nothing: the challenge is still unused, and still can't carry the
    // admission it no longer describes.
    let row = temp
        .open_store()
        .challenge(issued["challenge"]["challenge"].as_str().unwrap())
        .unwrap()
        .unwrap();
    assert!(!row.consumed);

    // An assertion carried on a decision that takes none: a rejection has no member for one. A
    // per-run confirmation takes one only for the run its challenge names, and one for no run is
    // refused before its assertion is read.
    let refused = app
        .call(
            "decision.confirm_run",
            json!({"run_id": "run_01j8x3n1b3c5d7e9f1g3h5j7k9", "answer": "confirm", "invocation_fingerprint": "0".repeat(64), "target": null, "presence": for_generation_one}),
            None,
        )
        .await;
    assert_eq!(code(&refused), "run_not_found");
    let refused = app
        .call(
            "decision.reject",
            json!({"command_id": COMMAND_ID, "note": "no", "presence": for_generation_one}),
            None,
        )
        .await;
    assert_eq!(code(&refused), "invalid_params");

    // A decision that needs no presence but carries an assertion for another decision is
    // refused rather than let through: a profile no approved command names.
    let refused = app
        .call(
            "decision.profile_save",
            json!({"decision": {"name": "tools", "base_revision": null, "profile": {"overcoil_profile": 1, "path_prepend": [], "pass": [], "set": {}}}, "presence": for_generation_one}),
            None,
        )
        .await;
    assert_eq!(
        (code(&refused), reason(&refused)),
        ("presence_required", Some("decision_mismatch"))
    );

    assert_eq!(
        records(&temp),
        before + 1,
        "only the other admission was appended"
    );
    running.stop().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn racing_decisions_are_decided_one_at_a_time() {
    let temp = Temp::new();
    temp.write_command("base", &base_command());
    let running = start_runtime(&temp).await;
    let mut first = app(&running).await;
    let shown = show(&mut first).await;
    let scoped = decision(&shown, "allow_scoped", json!({"kind": "any_valid"}));
    let before = records(&temp);

    // One assertion sent eight times at once over four sessions: exactly one append.
    let issued = first
        .call("decision.challenge", json!({"decision": scoped}), None)
        .await
        .result
        .unwrap();
    let shared_assertion = assertion(&issued["challenge"]);
    let mut racers = Vec::new();
    for _ in 0..4 {
        let socket = running.approval_socket();
        let scoped = scoped.clone();
        let presence = shared_assertion.clone();
        racers.push(tokio::spawn(async move {
            let mut app = Client::connect(&socket).await;
            assert!(app.hello().await.ok);
            let mut answers = Vec::new();
            let params = json!({"decision": scoped, "presence": presence});
            let a = app.request("decision.admit", params.clone(), None).await;
            let b = app.request("decision.admit", params, None).await;
            for _ in [&a, &b] {
                answers.push(app.next_response().await);
            }
            answers
        }));
    }
    let mut answers = Vec::new();
    for racer in racers {
        answers.extend(racer.await.unwrap());
    }
    let admitted: Vec<&Response> = answers.iter().filter(|answer| answer.ok).collect();
    assert_eq!(admitted.len(), 1, "{answers:?}");
    for refused in answers.iter().filter(|answer| !answer.ok) {
        assert_eq!(
            (code(refused), reason(refused)),
            ("presence_required", Some("used")),
            "{refused:?}"
        );
    }
    assert_eq!(records(&temp), before + 1);

    // Eight admissions at once, each with its own assertion for the payload the chain gave it
    // then, the next generation: each is decided against the chain the one before it left, so
    // the first appends generation 2 and the payload the others were shown is gone.
    let mut assertions = Vec::new();
    for _ in 0..8 {
        let issued = first
            .call("decision.challenge", json!({"decision": scoped}), None)
            .await
            .result
            .unwrap();
        assert_eq!(issued["payload"]["generation"], 2);
        assertions.push(assertion(&issued["challenge"]));
    }
    let mut racers = Vec::new();
    for presence in assertions {
        let socket = running.approval_socket();
        let scoped = scoped.clone();
        racers.push(tokio::spawn(async move {
            let mut app = Client::connect(&socket).await;
            assert!(app.hello().await.ok);
            app.call(
                "decision.admit",
                json!({"decision": scoped, "presence": presence}),
                None,
            )
            .await
        }));
    }
    let mut generations = Vec::new();
    for racer in racers {
        let answer = racer.await.unwrap();
        match answer.result {
            Some(result) => generations.push(result["generation"].as_u64().unwrap()),
            None => assert_eq!(
                (code(&answer), reason(&answer)),
                ("presence_required", Some("decision_mismatch")),
                "{answer:?}"
            ),
        }
    }
    assert_eq!(generations, vec![2]);
    assert_eq!(records(&temp), before + 2);
    running.stop().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_run_answered_twice_at_once_runs_once() {
    let temp = Temp::new();
    let bytes = temp.write_command("base", &base_command());
    {
        let mut store = temp.open_store();
        temp.register_root(&mut store);
        temp.admit(&mut store, "base.md", &bytes, Policy::Confirm, None);
    }
    let running = start_runtime(&temp).await;
    let mut cli = Client::connect(&running.protocol_socket()).await;
    assert!(cli.authenticate(&temp.credential()).await.ok);
    let requested = cli
        .call(
            "run.request",
            json!({"command": "base-command", "inputs": {"word": "once"}, "expected_schema_digest": null}),
            Some("r-race"),
        )
        .await;
    assert!(requested.ok, "{:?}", requested.error);
    let requested = requested.result.unwrap();
    assert_eq!(requested["state"], "awaiting_confirmation");
    let run_id = requested["run_id"].as_str().unwrap().to_owned();

    let mut app = app(&running).await;
    let pending = app
        .call("run.pending", json!({}), None)
        .await
        .result
        .unwrap();
    let fingerprint = pending["runs"][0]["invocation_fingerprint"].clone();
    let presence = app.run_presence(&run_id, &fingerprint).await;
    let answer = json!({
        "run_id": run_id,
        "answer": "confirm",
        "invocation_fingerprint": fingerprint,
        "target": null,
        "presence": presence
    });

    // Six confirmations of the same run at once, with the same assertion, over three sessions.
    let mut racers = Vec::new();
    for _ in 0..3 {
        let socket = running.approval_socket();
        let answer = answer.clone();
        racers.push(tokio::spawn(async move {
            let mut app = Client::connect(&socket).await;
            assert!(app.hello().await.ok);
            app.request("decision.confirm_run", answer.clone(), None)
                .await;
            app.request("decision.confirm_run", answer, None).await;
            vec![app.next_response().await, app.next_response().await]
        }));
    }
    let mut answers = Vec::new();
    for racer in racers {
        answers.extend(racer.await.unwrap());
    }
    assert_eq!(
        answers.iter().filter(|answer| answer.ok).count(),
        1,
        "{answers:?}"
    );
    for refused in answers.iter().filter(|answer| !answer.ok) {
        assert_eq!(code(refused), "confirmation_expired", "{refused:?}");
    }

    // The run ran once, and a replay of the same answer afterwards changes nothing.
    let run = cli.wait_for_run(&run_id).await;
    assert_eq!(run["state"], "succeeded", "{run:?}");
    let replayed = app.call("decision.confirm_run", answer, None).await;
    assert_eq!(code(&replayed), "confirmation_expired");
    let output = cli
        .call("run.output", json!({"run_id": run_id}), None)
        .await
        .result
        .unwrap();
    let text: String = output["chunks"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|chunk| chunk["data"].as_str())
        .collect();
    assert_eq!(text, "once");
    running.stop().await;
}

#[tokio::test]
async fn a_protocol_client_presenting_itself_as_the_app_gets_no_decision() {
    let temp = Temp::new();
    temp.write_command("base", &base_command());
    let running = start_runtime(&temp).await;
    let before = records(&temp);

    // Claims in the hello are metadata: a client naming itself the app is greeted like any
    // other, with no principal and nothing to call but authentication and enrollment.
    let mut impostor = Client::connect(&running.protocol_socket()).await;
    let hello = impostor
        .call(
            "session.hello",
            json!({"versions": [1], "client": {"kind": "app", "name": "app", "version": "0"}, "caller": {"run_context": null}}),
            None,
        )
        .await;
    assert!(hello.ok, "{:?}", hello.error);
    let greeted = hello.result.unwrap();
    assert_eq!(greeted["principal"], Value::Null);
    assert_eq!(
        greeted["operations"],
        json!([
            "session.authenticate",
            "client.enroll.begin",
            "client.enroll.status"
        ])
    );

    // The app principal has no enrollment, so no proof authenticates as it here.
    for _ in 0..2 {
        let refused = impostor
            .call(
                "session.authenticate",
                json!({"principal_id": APP_PRINCIPAL_ID, "proof": "AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA"}),
                None,
            )
            .await;
        assert_eq!(code(&refused), "client_not_enrolled");
    }

    // Every approval-only operation, with an assertion-shaped member or not, is
    // `approval_channel_required` on this endpoint.
    for op in APPROVAL_ONLY {
        let refused = impostor
            .call(
                op,
                json!({"presence": {"presence_assertion": 1}, "principal": APP_PRINCIPAL_ID}),
                None,
            )
            .await;
        assert_eq!(code(&refused), "approval_channel_required", "{op}");
    }

    // The third failed authentication closes the session.
    let refused = impostor
        .call(
            "session.authenticate",
            json!({"principal_id": APP_PRINCIPAL_ID, "proof": "AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA"}),
            None,
        )
        .await;
    assert_eq!(code(&refused), "client_not_enrolled");
    assert_eq!(impostor.next_object().await, None);
    assert_eq!(records(&temp), before);
    running.stop().await;
}
