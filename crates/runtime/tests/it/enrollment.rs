//! Client enrollment and revocation over the real sockets: a client begins on the protocol
//! endpoint and learns its state with a proof, the person reads the request and approves it with
//! presence, rejects it or lets it expire on the approval endpoint, the enrolled client
//! authenticates and works, and a revocation closes its live sessions, cancels its waiting run
//! and refuses it afterwards. Every refusal appends nothing.

#![cfg(debug_assertions)]

use crate::support;

use std::sync::Arc;
use std::sync::atomic::{AtomicI64, Ordering};

use overcoil_protocol::capabilities;
use overcoil_protocol::envelope::Response;
use overcoil_protocol::ops::ClientKind;
use overcoil_runtime::base64;
use overcoil_runtime::serve::{Running, start};
use overcoil_store::policy::{Payload, Policy, RevocationSubject, RunningFlowsFinish};
use serde_json::{Map, Value, json};
use support::{Client, FakeClock, FakeVerifier, NOW_MS, Temp, base_command};

#[cfg(test)]
pub(crate) mod helpers {
    use super::*;

    pub const COMMAND_ID: &str = "4b3a2c1d-0e9f-4a8b-9c7d-6e5f4a3b2c1d";

    /// A runtime on the fixture root, with the fixture command admitted under `confirm` and a
    /// clock the test moves.
    pub async fn world(temp: &Temp) -> (Running, Arc<FakeClock>) {
        temp.write_command("base", &base_command());
        {
            let mut store = temp.open_store();
            temp.register_root(&mut store);
            temp.admit(
                &mut store,
                "base.md",
                &base_command(),
                Policy::Confirm,
                None,
            );
        }
        let clock = Arc::new(FakeClock(AtomicI64::new(NOW_MS)));
        let running = start(temp.config_with(FakeVerifier::accepting(), clock.clone()))
            .await
            .unwrap();
        (running, clock)
    }

    pub fn error_of(response: &Response) -> (&str, Option<&str>, &Map<String, Value>) {
        let error = response
            .error
            .as_ref()
            .unwrap_or_else(|| panic!("an error response: {:?}", response.result));
        (error.code.as_str(), error.field.as_deref(), &error.details)
    }

    pub fn ok(response: Response) -> Map<String, Value> {
        assert!(response.ok, "{:?}", response.error);
        response.result.unwrap()
    }

    /// The chain's length, read beside the running runtime.
    pub fn records(temp: &Temp) -> usize {
        temp.open_store().records().unwrap().len()
    }

    /// A fake client key: 32 bytes, never a real credential.
    pub fn key(n: u8) -> [u8; 32] {
        [n; 32]
    }

    /// A greeted session on the protocol endpoint, with its ID and challenge.
    pub struct Greeted {
        pub client: Client,
        pub session_id: String,
        pub challenge: Vec<u8>,
    }

    impl Greeted {
        pub async fn open(running: &Running) -> Self {
            let mut client = Client::connect(&running.protocol_socket()).await;
            let hello = ok(client.hello().await);
            Self {
                client,
                session_id: hello["session_id"].as_str().unwrap().to_owned(),
                challenge: base64::decode_url(hello["challenge"].as_str().unwrap()).unwrap(),
            }
        }

        pub fn proof(&self, key: &[u8; 32], principal_id: &str) -> String {
            overcoil_runtime::auth::proof(key, &self.session_id, principal_id, &self.challenge)
        }

        pub async fn begin(&mut self, name: &str, kind: &str, key: &[u8; 32]) -> Response {
            self.client
                .call(
                    "client.enroll.begin",
                    json!({
                        "name": name,
                        "kind": kind,
                        "display_name": "Claude Code",
                        "client_version": "0.1.0",
                        "claimed_info": {"clientInfo": {"name": "claude-code", "version": "2.1.0"}},
                        "key": base64::encode_url(key),
                    }),
                    None,
                )
                .await
        }

        pub fn status_params(
            &self,
            begun: &Map<String, Value>,
            key: &[u8; 32],
            wait_ms: u64,
        ) -> Value {
            let principal_id = begun["principal_id"].as_str().unwrap();
            json!({
                "enrollment_id": begun["enrollment_id"],
                "principal_id": principal_id,
                "proof": self.proof(key, principal_id),
                "wait_ms": wait_ms,
            })
        }

        pub async fn status(&mut self, begun: &Map<String, Value>, key: &[u8; 32]) -> Response {
            let params = self.status_params(begun, key, 0);
            self.client.call("client.enroll.status", params, None).await
        }

        pub async fn authenticate(&mut self, principal_id: &str, key: &[u8; 32]) -> Response {
            let proof = self.proof(key, principal_id);
            self.client
                .call(
                    "session.authenticate",
                    json!({"principal_id": principal_id, "proof": proof}),
                    None,
                )
                .await
        }
    }

    /// The app on the approval endpoint, after its hello.
    pub async fn app(running: &Running) -> Client {
        let mut app = Client::connect(&running.approval_socket()).await;
        ok(app.hello().await);
        app
    }

    pub fn decision(enrollment_id: &Value, name: &str, capabilities: Value, roots: Value) -> Value {
        json!({
            "enrollment_id": enrollment_id,
            "name": name,
            "capabilities": capabilities,
            "writable_roots": roots,
        })
    }

    /// A challenge for the decision, and the assertion the app would make after the person
    /// authenticated.
    pub async fn assertion(app: &mut Client, decision: &Value) -> Value {
        let issued = ok(app
            .call(
                "decision.challenge",
                json!({"enroll_client": decision}),
                None,
            )
            .await);
        let challenge = &issued["challenge"];
        json!({
            "presence_assertion": 1,
            "challenge": challenge["challenge"],
            "decision_fingerprint": challenge["decision_fingerprint"],
            "method": "biometry",
            "authenticated_at": challenge["issued_at"],
        })
    }

    /// Enrolls with a fresh challenge and assertion, or answers the challenge's refusal, which
    /// the decision itself would give too.
    pub async fn enroll(app: &mut Client, decision: Value) -> Response {
        let issued = app
            .call(
                "decision.challenge",
                json!({"enroll_client": decision}),
                None,
            )
            .await;
        if !issued.ok {
            return issued;
        }
        let presence = assertion(app, &decision).await;
        app.call(
            "decision.enroll_client",
            json!({"decision": decision, "presence": presence}),
            None,
        )
        .await
    }
}

use helpers::*;

#[tokio::test]
async fn a_client_enrolls_works_and_a_revocation_closes_its_live_sessions() {
    let temp = Temp::new();
    let (running, _clock) = world(&temp).await;
    let base = records(&temp);
    let secret = key(7);

    // The client asks, and is given the set the registry proposes for its kind.
    let mut asking = Greeted::open(&running).await;
    let begun = ok(asking.begin("claude-code", "mcp", &secret).await);
    let code = begun["pairing_code"].as_str().unwrap().to_owned();
    assert_eq!(code.len(), 9);
    assert_eq!(&code[4..5], "-");
    assert_eq!(begun["state"], "awaiting_person");
    assert_eq!(
        begun["proposed_capabilities"],
        serde_json::to_value(capabilities::proposed(ClientKind::Mcp).unwrap()).unwrap()
    );
    assert_eq!(begun["expires_at"], "2026-03-02T09:14:00Z");
    let principal_id = begun["principal_id"].as_str().unwrap().to_owned();
    assert_eq!(records(&temp), base, "a request appends nothing");

    // Only the holder of the key learns where it stands.
    let status = ok(asking.status(&begun, &secret).await);
    assert_eq!(status["state"], "awaiting_person");
    assert_eq!(status["principal"], Value::Null);
    let wrong = asking.status(&begun, &key(8)).await;
    assert_eq!(error_of(&wrong).0, "authentication_failed");
    let mut unknown = asking.status_params(&begun, &secret, 0);
    unknown["enrollment_id"] = json!("enr_01j8x3n1b3c5d7e9f1g3h5j7k9");
    let unknown = asking
        .client
        .call("client.enroll.status", unknown, None)
        .await;
    assert_eq!(
        error_of(&unknown),
        (
            "not_found",
            Some("/params/enrollment_id"),
            &json!({"resource": "enrollment"})
                .as_object()
                .unwrap()
                .clone()
        )
    );
    // A pending key authenticates nothing yet.
    let mut early = Greeted::open(&running).await;
    let pending = early.authenticate(&principal_id, &secret).await;
    let (code_of, _, details) = error_of(&pending);
    assert_eq!(code_of, "enrollment_pending");
    assert_eq!(details["enrollment_id"], begun["enrollment_id"]);

    // The app reads the request with the same code, and no key.
    let mut app = app(&running).await;
    let listed = ok(app.call("client.pending", json!({}), None).await);
    let requests = listed["enrollments"].as_array().unwrap();
    assert_eq!(requests.len(), 1);
    assert_eq!(requests[0]["pairing_code"], code.as_str());
    assert_eq!(requests[0]["name"], "claude-code");
    assert_eq!(requests[0]["kind"], "mcp");
    assert_eq!(
        requests[0]["claimed_info"]["clientInfo"]["version"],
        "2.1.0"
    );
    assert!(
        !Value::Object(listed.clone())
            .to_string()
            .contains(&base64::encode_url(&secret))
    );

    // A status that waits is answered as soon as the person decides.
    let waiting = asking.status_params(&begun, &secret, 30_000);
    let waiting_id = asking
        .client
        .request("client.enroll.status", waiting, None)
        .await;

    // Presence is required: without it, nothing is appended.
    let chosen = decision(
        &begun["enrollment_id"],
        "claude-code",
        json!(["catalogue.read", "runs.request", "runs.observe_own"]),
        json!([temp.root_id]),
    );
    let bare = app
        .call(
            "decision.enroll_client",
            json!({"decision": chosen, "presence": null}),
            None,
        )
        .await;
    assert_eq!(error_of(&bare).0, "presence_required");
    assert_eq!(error_of(&bare).2["reason"], "missing");
    assert_eq!(records(&temp), base);
    // An assertion for other capabilities doesn't carry to these.
    let wider = decision(
        &begun["enrollment_id"],
        "claude-code",
        json!([
            "catalogue.read",
            "runs.request",
            "runs.observe_own",
            "proposals.write"
        ]),
        json!([temp.root_id]),
    );
    let other = assertion(&mut app, &wider).await;
    let mismatched = app
        .call(
            "decision.enroll_client",
            json!({"decision": chosen, "presence": other}),
            None,
        )
        .await;
    assert_eq!(error_of(&mismatched).2["reason"], "decision_mismatch");
    assert_eq!(records(&temp), base);

    let enrolled = ok(enroll(&mut app, chosen.clone()).await);
    assert_eq!(enrolled["seq"], json!(base + 1));
    assert_eq!(enrolled["principal"]["principal_id"], principal_id.as_str());
    assert_eq!(
        enrolled["principal"]["capabilities"],
        json!(["catalogue.read", "runs.request", "runs.observe_own"])
    );
    let chain = temp.open_store().records().unwrap();
    let Payload::ClientEnrollment(record) = &chain.last().unwrap().payload else {
        panic!("{:?}", chain.last());
    };
    assert_eq!(record.principal_id, principal_id);
    assert_eq!(record.client_kind, ClientKind::Mcp);
    assert_eq!(record.writable_roots, std::slice::from_ref(&temp.root_id));

    let answered = asking.client.next_response().await;
    assert_eq!(answered.id.as_deref(), Some(waiting_id.as_str()));
    let answered = ok(answered);
    assert_eq!(answered["state"], "approved");
    assert_eq!(answered["principal"]["name"], "claude-code");
    assert_eq!(answered["note"], Value::Null);
    // The request is no longer pending, and approving it again is refused.
    let listed = ok(app.call("client.pending", json!({}), None).await);
    assert_eq!(listed["enrollments"], json!([]));
    let again = enroll(&mut app, chosen.clone()).await;
    assert_eq!(error_of(&again).0, "already_exists");

    // The enrolled client authenticates with its key, twice over, and works within what the
    // person granted.
    let mut first = Greeted::open(&running).await;
    let authenticated = ok(first.authenticate(&principal_id, &secret).await);
    assert_eq!(
        authenticated["principal"]["capabilities"],
        json!(["catalogue.read", "runs.request", "runs.observe_own"])
    );
    assert_eq!(
        authenticated["principal"]["writable_roots"],
        json!([temp.root_id])
    );
    ok(first.client.call("command.list", json!({}), None).await);
    let denied = first
        .client
        .call(
            "run.status",
            json!({"run_id": "run_01j8x3n1b3c5d7e9f1g3h5j7k9"}),
            None,
        )
        .await;
    assert_ne!(error_of(&denied).0, "capability_denied");
    let requested = ok(first
        .client
        .call(
            "run.request",
            json!({"command": COMMAND_ID, "inputs": {"word": "hello"}}),
            Some("enrolled-1"),
        )
        .await);
    assert_eq!(requested["state"], "awaiting_confirmation");
    let run_id = requested["run_id"].as_str().unwrap().to_owned();
    let mut second = Greeted::open(&running).await;
    ok(second.authenticate(&principal_id, &secret).await);
    // Another principal's session stays open through the revocation.
    let mut bystander = Client::connect(&running.protocol_socket()).await;
    ok(bystander.authenticate(&temp.credential()).await);

    // The person revokes it: both sessions are told and closed, the waiting run is cancelled
    // before dispatch, and the principal is refused afterwards.
    let revoked = ok(app
        .call(
            "decision.revoke_client",
            json!({"principal_id": principal_id}),
            None,
        )
        .await);
    assert_eq!(revoked["seq"], json!(base + 2));
    assert_eq!(revoked["principal_id"], principal_id.as_str());
    let chain = temp.open_store().records().unwrap();
    let Payload::Revocation(revocation) = &chain.last().unwrap().payload else {
        panic!("{:?}", chain.last());
    };
    assert_eq!(revocation.subject, RevocationSubject::ClientEnrollment);
    assert_eq!(
        revocation.principal_id.as_deref(),
        Some(principal_id.as_str())
    );
    // No choice for its running flows is a stop, which the record carries as no member.
    assert_eq!(revocation.running_flows, None);
    for session in [&mut first, &mut second] {
        let closing = session.client.next_object().await.unwrap();
        assert_eq!(closing["type"], "event");
        assert_eq!(closing["event"], "session.closing");
        assert_eq!(closing["data"], json!({"reason": "client_revoked"}));
        assert_eq!(session.client.next_object().await, None);
    }
    ok(bystander.call("runtime.status", json!({}), None).await);
    let run = ok(app
        .call("run.status", json!({"run_id": run_id}), None)
        .await);
    assert_eq!(run["run"]["state"], "cancelled");
    let mut late = Greeted::open(&running).await;
    let refused = late.authenticate(&principal_id, &secret).await;
    assert_eq!(error_of(&refused).0, "client_revoked");
    let twice = app
        .call(
            "decision.revoke_client",
            json!({"principal_id": principal_id}),
            None,
        )
        .await;
    assert_eq!(error_of(&twice).0, "client_revoked");
    assert_eq!(records(&temp), base + 2);

    // The list shows it revoked, with what it was granted.
    let local = temp.credential();
    let mut reader = Client::connect(&running.protocol_socket()).await;
    ok(reader.authenticate(&local).await);
    let listed = ok(reader.call("client.list", json!({}), None).await);
    let entry = listed["items"]
        .as_array()
        .unwrap()
        .iter()
        .find(|item| item["principal_id"] == principal_id.as_str())
        .unwrap()
        .clone();
    assert_eq!(entry["state"], "revoked");
    assert_eq!(entry["name"], "claude-code");
    assert_eq!(
        entry["capabilities"],
        json!(["catalogue.read", "runs.request", "runs.observe_own"])
    );
    // Its sessions authenticated before the revocation, so it was seen; so was the reader, by
    // the request that lists it.
    assert!(entry["last_seen_at"].is_string(), "{entry}");
    let reader_entry = listed["items"]
        .as_array()
        .unwrap()
        .iter()
        .find(|item| item["name"] == local.name.as_str())
        .unwrap()
        .clone();
    assert!(reader_entry["last_seen_at"].is_string(), "{reader_entry}");
    assert!(
        listed["items"]
            .as_array()
            .unwrap()
            .iter()
            .all(|item| item["kind"] != "app"),
        "the app principal is not a listed client"
    );

    // A revoked name can be asked for again, under a new principal.
    let mut again = Greeted::open(&running).await;
    let renewed = ok(again.begin("claude-code", "mcp", &key(9)).await);
    assert_ne!(renewed["principal_id"], principal_id.as_str());
    let pending_only = ok(reader
        .call("client.list", json!({"states": ["pending"]}), None)
        .await);
    assert_eq!(pending_only["items"].as_array().unwrap().len(), 1);
    assert_eq!(pending_only["items"][0]["last_seen_at"], Value::Null);
    assert_eq!(
        pending_only["items"][0]["principal_id"],
        renewed["principal_id"]
    );
    running.stop().await;
}

#[tokio::test]
async fn a_rejected_stale_or_unknown_request_is_never_enrolled() {
    let temp = Temp::new();
    let (running, clock) = world(&temp).await;
    let base = records(&temp);
    let mut app = app(&running).await;
    let mut asking = Greeted::open(&running).await;

    // The name app is reserved, and a client never claims the app's kind.
    let reserved = asking.begin("app", "cli", &key(1)).await;
    assert_eq!(error_of(&reserved).0, "invalid_params");
    assert_eq!(error_of(&reserved).1, Some("/params/name"));
    let as_app = asking.begin("helper", "app", &key(1)).await;
    assert_eq!(error_of(&as_app).1, Some("/params/kind"));
    // An enrolled name, and a pending one, are taken.
    let local = asking.begin("local", "cli", &key(1)).await;
    assert_eq!(error_of(&local).0, "already_exists");
    let first = ok(asking.begin("terminal", "cli", &key(2)).await);
    let taken = asking.begin("terminal", "mcp", &key(3)).await;
    assert_eq!(error_of(&taken).0, "already_exists");
    assert_eq!(error_of(&taken).1, Some("/params/name"));
    let listed = ok(app.call("client.pending", json!({}), None).await);
    assert_eq!(listed["enrollments"].as_array().unwrap().len(), 1);

    // Decisions refused before anything is appended.
    for op in ["decision.challenge", "decision.enroll_client"] {
        let decision = decision(&first["enrollment_id"], "app", json!([]), json!([]));
        let params = if op == "decision.challenge" {
            json!({"enroll_client": decision})
        } else {
            json!({"decision": decision, "presence": null})
        };
        let reserved = app.call(op, params, None).await;
        assert_eq!(error_of(&reserved).0, "invalid_params", "{op}");
        assert_eq!(error_of(&reserved).1, Some("/params/decision/name"), "{op}");
    }
    let unknown = app
        .call(
            "decision.challenge",
            json!({"enroll_client": decision(&json!("enr_01j8x3n1b3c5d7e9f1g3h5j7k9"), "terminal", json!([]), json!([]))}),
            None,
        )
        .await;
    assert_eq!(error_of(&unknown).0, "not_found");
    assert_eq!(error_of(&unknown).2["resource"], "enrollment");
    // The person may rename a client, but not onto a name that isn't one, nor onto one an
    // enrolled or another pending principal holds.
    let second = ok(asking.begin("second", "raycast", &key(5)).await);
    for (name, code) in [
        ("Not A Name", "invalid_params"),
        ("local", "already_exists"),
        ("second", "already_exists"),
    ] {
        let renamed = app
            .call(
                "decision.challenge",
                json!({"enroll_client": decision(&first["enrollment_id"], name, json!([]), json!([]))}),
                None,
            )
            .await;
        assert_eq!(error_of(&renamed).0, code, "{name}");
        assert_eq!(
            error_of(&renamed).1,
            Some("/params/decision/name"),
            "{name}"
        );
    }
    ok(app
        .call(
            "decision.reject_client",
            json!({"enrollment_id": second["enrollment_id"]}),
            None,
        )
        .await);
    // A client is granted at most its kind's set: runs.cancel_own is in the mcp and raycast
    // sets, not in a command-line client's, and runs.observe_all is in no set.
    for widening in ["runs.cancel_own", "runs.observe_all"] {
        let widened = app
            .call(
                "decision.challenge",
                json!({"enroll_client": decision(&first["enrollment_id"], "terminal", json!([widening]), json!([]))}),
                None,
            )
            .await;
        assert_eq!(
            error_of(&widened).1,
            Some("/params/decision/capabilities"),
            "{widening}"
        );
    }
    let widened = app
        .call(
            "decision.challenge",
            json!({"enroll_client": decision(&first["enrollment_id"], "terminal", json!(["keys.record"]), json!([]))}),
            None,
        )
        .await;
    assert_eq!(error_of(&widened).1, Some("/params/decision/capabilities"));
    let rootless = app
        .call(
            "decision.challenge",
            json!({"enroll_client": decision(&first["enrollment_id"], "terminal", json!([]), json!(["root_01j8x3n1b3c5d7e9f1g3h5j7m0"]))}),
            None,
        )
        .await;
    assert_eq!(error_of(&rootless).0, "not_found");
    assert_eq!(
        error_of(&rootless).1,
        Some("/params/decision/writable_roots/0")
    );
    assert_eq!(error_of(&rootless).2["resource"], "root");
    let pending_revoke = app
        .call(
            "decision.revoke_client",
            json!({"principal_id": first["principal_id"]}),
            None,
        )
        .await;
    assert_eq!(error_of(&pending_revoke).0, "enrollment_pending");
    let app_revoke = app
        .call(
            "decision.revoke_client",
            json!({"principal_id": "prn_00000000000000000000000000"}),
            None,
        )
        .await;
    assert_eq!(error_of(&app_revoke).1, Some("/params/principal_id"));
    let nobody = app
        .call(
            "decision.revoke_client",
            json!({"principal_id": "prn_01j8x3n1b3c5d7e9f1g3h5j7m0"}),
            None,
        )
        .await;
    assert_eq!(error_of(&nobody).2["resource"], "client");
    assert_eq!(records(&temp), base);

    // A rejection's note is bounded like a proposal's, and refused without writing anything.
    for (note, code) in [
        (String::new(), "invalid_params"),
        ("x".repeat(16_385), "too_large"),
    ] {
        let refused = app
            .call(
                "decision.reject_client",
                json!({"enrollment_id": first["enrollment_id"], "note": note}),
                None,
            )
            .await;
        assert_eq!(error_of(&refused).0, code);
        assert_eq!(error_of(&refused).1, Some("/params/note"));
    }
    assert_eq!(
        ok(asking.status(&first, &key(2)).await)["state"],
        "awaiting_person"
    );

    // A rejection: the client learns it with the person's note, can't authenticate, and the
    // request can't be decided again.
    let rejected = ok(app
        .call(
            "decision.reject_client",
            json!({"enrollment_id": first["enrollment_id"], "note": "Use the terminal client."}),
            None,
        )
        .await);
    assert_eq!(rejected["state"], "rejected");
    let status = ok(asking.status(&first, &key(2)).await);
    assert_eq!(status["state"], "rejected");
    assert_eq!(status["note"], "Use the terminal client.");
    let mut after = Greeted::open(&running).await;
    let refused = after
        .authenticate(first["principal_id"].as_str().unwrap(), &key(2))
        .await;
    assert_eq!(error_of(&refused).0, "enrollment_rejected");
    let late = enroll(
        &mut app,
        decision(&first["enrollment_id"], "terminal", json!([]), json!([])),
    )
    .await;
    assert_eq!(error_of(&late).0, "enrollment_rejected");
    let twice = app
        .call(
            "decision.reject_client",
            json!({"enrollment_id": first["enrollment_id"]}),
            None,
        )
        .await;
    assert_eq!(error_of(&twice).0, "enrollment_rejected");

    // A request is live through its expiry instant; a millisecond later it is stale, and so is
    // a challenge issued for it before.
    let stale = ok(asking.begin("terminal", "cli", &key(4)).await);
    let chosen = decision(
        &stale["enrollment_id"],
        "terminal",
        json!(["catalogue.read"]),
        json!([]),
    );
    clock.0.store(NOW_MS + 600_000, Ordering::SeqCst);
    let presence = assertion(&mut app, &chosen).await;
    assert_eq!(
        ok(app.call("client.pending", json!({}), None).await)["enrollments"]
            .as_array()
            .unwrap()
            .len(),
        1
    );
    clock.0.store(NOW_MS + 600_001, Ordering::SeqCst);
    let expired = app
        .call(
            "decision.enroll_client",
            json!({"decision": chosen, "presence": presence}),
            None,
        )
        .await;
    assert_eq!(error_of(&expired).0, "enrollment_expired");
    assert_eq!(
        ok(app.call("client.pending", json!({}), None).await)["enrollments"],
        json!([])
    );
    assert_eq!(ok(asking.status(&stale, &key(4)).await)["state"], "expired");
    let reject_late = app
        .call(
            "decision.reject_client",
            json!({"enrollment_id": stale["enrollment_id"]}),
            None,
        )
        .await;
    assert_eq!(error_of(&reject_late).0, "enrollment_expired");
    let refused = after
        .authenticate(stale["principal_id"].as_str().unwrap(), &key(4))
        .await;
    assert_eq!(error_of(&refused).0, "enrollment_expired");
    assert_eq!(records(&temp), base);

    // At most eight wait at once.
    let mut many = Greeted::open(&running).await;
    for n in 0..8u8 {
        ok(many
            .begin(&format!("agent-{n}"), "raycast", &key(10 + n))
            .await);
    }
    let full = many.begin("agent-9", "raycast", &key(20)).await;
    assert_eq!(error_of(&full).0, "too_many_enrollments");
    running.stop().await;
}

#[tokio::test]
async fn enrollment_needs_the_right_session_and_the_decisions_need_the_app() {
    let temp = Temp::new();
    let (running, _clock) = world(&temp).await;
    let base = records(&temp);

    // An authenticated session can't begin another enrollment; one that never said hello
    // can't do anything.
    let mut reader = Client::connect(&running.protocol_socket()).await;
    ok(reader.authenticate(&temp.credential()).await);
    let again = reader
        .call(
            "client.enroll.begin",
            json!({"name": "x", "kind": "cli", "display_name": "x", "client_version": "1", "claimed_info": {}, "key": base64::encode_url(&key(1))}),
            None,
        )
        .await;
    assert_eq!(error_of(&again).0, "session_not_ready");
    let mut silent = Client::connect(&running.protocol_socket()).await;
    let first = silent
        .call(
            "client.enroll.begin",
            json!({"name": "x", "kind": "cli", "display_name": "x", "client_version": "1", "claimed_info": {}, "key": base64::encode_url(&key(1))}),
            None,
        )
        .await;
    assert_eq!(error_of(&first).0, "session_not_ready");

    // Claimed information over 4 KiB is refused.
    let mut asking = Greeted::open(&running).await;
    let large = asking
        .client
        .call(
            "client.enroll.begin",
            json!({"name": "big", "kind": "cli", "display_name": "x", "client_version": "1", "claimed_info": {"blob": "x".repeat(4096)}, "key": base64::encode_url(&key(1))}),
            None,
        )
        .await;
    assert_eq!(error_of(&large).0, "too_large");
    assert_eq!(error_of(&large).1, Some("/params/claimed_info"));

    // A protocol-endpoint session never reaches a decision about a request, whatever it holds.
    let begun = ok(asking.begin("terminal", "cli", &key(2)).await);
    for (op, params) in [
        ("client.pending", json!({})),
        (
            "decision.enroll_client",
            json!({"decision": decision(&begun["enrollment_id"], "terminal", json!(["catalogue.read"]), json!([])), "presence": null}),
        ),
        (
            "decision.reject_client",
            json!({"enrollment_id": begun["enrollment_id"]}),
        ),
        (
            "decision.revoke_client",
            json!({"principal_id": temp.credential().principal_id}),
        ),
    ] {
        for client in [&mut asking.client, &mut reader] {
            let refused = client.call(op, params.clone(), None).await;
            assert_eq!(error_of(&refused).0, "approval_channel_required", "{op}");
        }
    }
    let status = ok(asking.status(&begun, &key(2)).await);
    assert_eq!(status["state"], "awaiting_person");
    assert_eq!(records(&temp), base);
    running.stop().await;
}

#[tokio::test]
async fn a_client_the_person_renames_keeps_working_under_the_new_name() {
    let temp = Temp::new();
    let (running, _clock) = world(&temp).await;
    let secret = key(7);
    let mut asking = Greeted::open(&running).await;
    let begun = ok(asking.begin("claude-code", "mcp", &secret).await);
    let principal_id = begun["principal_id"].as_str().unwrap().to_owned();
    let mut app = app(&running).await;

    // An mcp client is granted at most the mcp set: diagnostics.probe is the command line's.
    let widened = app
        .call(
            "decision.challenge",
            json!({"enroll_client": decision(&begun["enrollment_id"], "assistant", json!(["diagnostics.probe"]), json!([]))}),
            None,
        )
        .await;
    assert_eq!(error_of(&widened).1, Some("/params/decision/capabilities"));

    let enrolled = ok(enroll(
        &mut app,
        decision(
            &begun["enrollment_id"],
            "assistant",
            json!(["catalogue.read"]),
            json!([]),
        ),
    )
    .await);
    assert_eq!(enrolled["principal"]["name"], "assistant");
    let chain = temp.open_store().records().unwrap();
    let Payload::ClientEnrollment(record) = &chain.last().unwrap().payload else {
        panic!("{:?}", chain.last());
    };
    assert_eq!(record.name, "assistant");

    // The client learns its name and authenticates with the key it holds.
    let status = ok(asking.status(&begun, &secret).await);
    assert_eq!(status["principal"]["name"], "assistant");
    let mut session = Greeted::open(&running).await;
    let authenticated = ok(session.authenticate(&principal_id, &secret).await);
    assert_eq!(authenticated["principal"]["name"], "assistant");
    let listed = ok(session.client.call("client.list", json!({}), None).await);
    let entry = listed["items"]
        .as_array()
        .unwrap()
        .iter()
        .find(|item| item["principal_id"] == principal_id.as_str())
        .unwrap()
        .clone();
    assert_eq!(entry["name"], "assistant");

    // The new name is taken; the requested one is free.
    let mut next = Greeted::open(&running).await;
    let taken = next.begin("assistant", "cli", &key(8)).await;
    assert_eq!(error_of(&taken).0, "already_exists");
    ok(next.begin("claude-code", "cli", &key(9)).await);
    running.stop().await;
}

/// A revocation carries the person's choice for the flows the principal started that are
/// running: `finish` is recorded in the revocation, `stop` records nothing, and a choice the
/// schema doesn't list is refused before anything is appended. The choice is accepted and
/// recorded whether or not a flow is running.
#[tokio::test]
async fn a_revocation_records_whether_the_running_flows_finish() {
    let temp = Temp::new();
    let (running, _clock) = world(&temp).await;
    let mut app = app(&running).await;
    let mut principals = Vec::new();
    for (index, name) in ["finisher", "stopper"].into_iter().enumerate() {
        let mut asking = Greeted::open(&running).await;
        let secret = key(20 + u8::try_from(index).unwrap());
        let begun = ok(asking.begin(name, "cli", &secret).await);
        ok(enroll(
            &mut app,
            decision(&begun["enrollment_id"], name, json!([]), json!([])),
        )
        .await);
        principals.push(begun["principal_id"].as_str().unwrap().to_owned());
    }
    let base = records(&temp);

    let refused = app
        .call(
            "decision.revoke_client",
            json!({"principal_id": principals[0], "running_flows": "keep"}),
            None,
        )
        .await;
    assert_eq!(error_of(&refused).0, "invalid_params");
    assert_eq!(records(&temp), base);

    for (principal_id, choice, recorded) in [
        (&principals[0], "finish", Some(RunningFlowsFinish::Finish)),
        (&principals[1], "stop", None),
    ] {
        ok(app
            .call(
                "decision.revoke_client",
                json!({"principal_id": principal_id, "running_flows": choice}),
                None,
            )
            .await);
        let chain = temp.open_store().records().unwrap();
        let Payload::Revocation(revocation) = &chain.last().unwrap().payload else {
            panic!("{:?}", chain.last());
        };
        assert_eq!(
            revocation.principal_id.as_deref(),
            Some(principal_id.as_str())
        );
        assert_eq!(revocation.running_flows, recorded, "{choice}");
    }
    assert_eq!(records(&temp), base + 2);
    running.stop().await;
}

/// Enrolling refuses every bad assertion and appends nothing; rejecting a request and revoking a
/// client are ordinary decisions, which carry no presence member and have no challenge.
#[tokio::test]
async fn an_enrollment_refuses_every_bad_assertion_and_a_rejection_or_revocation_takes_none() {
    let temp = Temp::new();
    let (running, clock) = world(&temp).await;
    let mut app = app(&running).await;

    // A first client enrolled consumes its challenge, whose assertion is then a used one.
    let mut first = Greeted::open(&running).await;
    let begun = ok(first.begin("first", "cli", &key(1)).await);
    let chosen = decision(
        &begun["enrollment_id"],
        "first",
        json!(["catalogue.read"]),
        json!([]),
    );
    let used = assertion(&mut app, &chosen).await;
    let enrolled = ok(app
        .call(
            "decision.enroll_client",
            json!({"decision": chosen, "presence": used}),
            None,
        )
        .await);
    let principal_id = enrolled["principal"]["principal_id"].clone();

    let mut second = Greeted::open(&running).await;
    let begun = ok(second.begin("second", "cli", &key(2)).await);
    let chosen = decision(
        &begun["enrollment_id"],
        "second",
        json!(["catalogue.read"]),
        json!([]),
    );
    support::refuses_every_bad_assertion(
        &mut app,
        &temp,
        &clock,
        "decision.enroll_client",
        "enroll_client",
        &chosen,
        &used,
    )
    .await;
    ok(enroll(&mut app, chosen).await);

    // A rejection is an ordinary decision: a presence member is not its, and no challenge names
    // it. A revocation carries one only while the settings file's `presence.also_ask_for` lists
    // `disconnect`, which `settings_presence.rs` covers.
    let before = support::appended_and_consumed(&temp);
    let mut third = Greeted::open(&running).await;
    let begun = ok(third.begin("third", "cli", &key(3)).await);
    let refused = app
        .call(
            "decision.reject_client",
            json!({"enrollment_id": begun["enrollment_id"], "presence": null}),
            None,
        )
        .await;
    assert_eq!(error_of(&refused).0, "invalid_params");
    for member in ["reject_client", "confirm_run"] {
        let refused = app
            .call(
                "decision.challenge",
                json!({ member: {"principal_id": principal_id} }),
                None,
            )
            .await;
        assert_eq!(error_of(&refused).0, "invalid_params", "{member}");
    }
    assert_eq!(support::appended_and_consumed(&temp), before);
    ok(app
        .call(
            "decision.reject_client",
            json!({"enrollment_id": begun["enrollment_id"]}),
            None,
        )
        .await);
    let revoked = ok(app
        .call(
            "decision.revoke_client",
            json!({"principal_id": principal_id}),
            None,
        )
        .await);
    assert!(revoked["seq"].is_u64(), "{revoked:?}");
    assert_eq!(
        support::appended_and_consumed(&temp),
        (before.0 + 1, before.1),
        "only the revocation appends, and it consumes no challenge"
    );
    running.stop().await;
}

/// What the app sends on the approval endpoint to begin Raycast's enrollment
/// (`spec/protocol/principals.md`, connecting Raycast in the app), with another name or kind
/// when a test asks for one.
fn raycast_begin(name: &str, kind: &str, key: &[u8; 32]) -> Value {
    json!({
        "name": name,
        "kind": kind,
        "display_name": "Raycast",
        "client_version": "0.1.0",
        "claimed_info": {},
        "key": base64::encode_url(key),
    })
}

#[tokio::test]
async fn the_app_begins_raycasts_enrollment_and_only_presence_on_the_approval_endpoint_grants_it() {
    let temp = Temp::new();
    let (running, _clock) = world(&temp).await;
    let base = records(&temp);
    let secret = key(42);

    // The approval endpoint's hello names the operation, since the app principal may call it.
    let mut app = Client::connect(&running.approval_socket()).await;
    let hello = ok(app.hello().await);
    assert!(
        hello["operations"]
            .as_array()
            .unwrap()
            .iter()
            .any(|op| op == "client.enroll.begin")
    );

    // Only the four kind and name pairs: any other kind is refused at its member, and a name
    // its kind doesn't pair with at the name.
    for (name, kind, member) in [
        ("raycast", "cli", "/params/kind"),
        ("stream-deck", "cli", "/params/kind"),
        ("stream-deck", "raycast", "/params/name"),
        ("raycast", "stream_deck", "/params/name"),
        ("stream_deck", "stream_deck", "/params/name"),
        ("claude-code", "cli", "/params/kind"),
        ("claude-code", "raycast", "/params/name"),
        ("raycast", "mcp", "/params/name"),
        ("codex", "raycast", "/params/name"),
        ("mcp", "mcp", "/params/name"),
        ("cursor", "mcp", "/params/name"),
    ] {
        let refused = app
            .call(
                "client.enroll.begin",
                raycast_begin(name, kind, &secret),
                None,
            )
            .await;
        assert_eq!(
            (error_of(&refused).0, error_of(&refused).1),
            ("invalid_params", Some(member)),
            "{name} as {kind}"
        );
    }
    let as_app = app
        .call(
            "client.enroll.begin",
            raycast_begin("app", "app", &secret),
            None,
        )
        .await;
    assert_eq!(error_of(&as_app).0, "invalid_params");
    assert_eq!(
        ok(app.call("client.pending", json!({}), None).await)["enrollments"],
        json!([])
    );

    // A begin creates a pending request like any client's, and appends nothing.
    let begun = ok(app
        .call(
            "client.enroll.begin",
            raycast_begin("raycast", "raycast", &secret),
            None,
        )
        .await);
    assert_eq!(begun["state"], "awaiting_person");
    assert_eq!(
        begun["proposed_capabilities"],
        serde_json::to_value(capabilities::proposed(ClientKind::Raycast).unwrap()).unwrap()
    );
    assert_eq!(records(&temp), base, "a request appends nothing");
    let principal_id = begun["principal_id"].as_str().unwrap().to_owned();
    let listed = ok(app.call("client.pending", json!({}), None).await);
    let requests = listed["enrollments"].as_array().unwrap();
    assert_eq!(requests.len(), 1);
    assert_eq!(requests[0]["enrollment_id"], begun["enrollment_id"]);
    assert_eq!(requests[0]["name"], "raycast");
    assert_eq!(requests[0]["kind"], "raycast");
    // No read Overcoil serves carries the key.
    let encoded = base64::encode_url(&secret);
    let mut reader = Client::connect(&running.protocol_socket()).await;
    ok(reader.authenticate(&temp.credential()).await);
    let clients = ok(reader.call("client.list", json!({}), None).await);
    let app_clients = ok(app.call("client.list", json!({}), None).await);
    for read in [&listed, &begun, &clients, &app_clients] {
        assert!(
            !Value::Object(read.clone()).to_string().contains(&encoded),
            "a read carried the key"
        );
    }

    // The name is taken while the request waits, from either endpoint.
    let again = app
        .call(
            "client.enroll.begin",
            raycast_begin("raycast", "raycast", &key(43)),
            None,
        )
        .await;
    assert_eq!(
        (error_of(&again).0, error_of(&again).1),
        ("already_exists", Some("/params/name"))
    );
    let mut terminal = Greeted::open(&running).await;
    let elsewhere = terminal.begin("raycast", "raycast", &key(44)).await;
    assert_eq!(error_of(&elsewhere).0, "already_exists");

    // The key authenticates nothing while the request waits.
    let mut early = Greeted::open(&running).await;
    let pending = early.authenticate(&principal_id, &secret).await;
    assert_eq!(error_of(&pending).0, "enrollment_pending");

    // Neither the command line nor an agent's session reaches the decision, with or without a
    // credential, and the app's own decision needs presence.
    let chosen = decision(
        &begun["enrollment_id"],
        "raycast",
        serde_json::to_value(capabilities::proposed(ClientKind::Raycast).unwrap()).unwrap(),
        json!([]),
    );
    for client in [&mut reader, &mut terminal.client] {
        for op in ["decision.challenge", "decision.enroll_client"] {
            let params = if op == "decision.challenge" {
                json!({"enroll_client": chosen})
            } else {
                json!({"decision": chosen, "presence": null})
            };
            let refused = client.call(op, params, None).await;
            assert_eq!(error_of(&refused).0, "approval_channel_required", "{op}");
        }
    }
    let bare = app
        .call(
            "decision.enroll_client",
            json!({"decision": chosen, "presence": null}),
            None,
        )
        .await;
    assert_eq!(error_of(&bare).0, "presence_required");
    assert_eq!(records(&temp), base);

    // With presence, the app's own request is enrolled with the whole raycast set and no
    // writable root, and the key authenticates as Raycast with exactly that set.
    let enrolled = ok(enroll(&mut app, chosen.clone()).await);
    assert_eq!(enrolled["principal"]["principal_id"], principal_id.as_str());
    assert_eq!(enrolled["principal"]["kind"], "raycast");
    assert_eq!(records(&temp), base + 1);
    let mut raycast = Greeted::open(&running).await;
    let authenticated = ok(raycast.authenticate(&principal_id, &secret).await);
    assert_eq!(
        authenticated["principal"]["capabilities"],
        chosen["capabilities"]
    );
    assert_eq!(authenticated["principal"]["writable_roots"], json!([]));
    let taken = app
        .call(
            "client.enroll.begin",
            raycast_begin("raycast", "raycast", &key(45)),
            None,
        )
        .await;
    assert_eq!(error_of(&taken).0, "already_exists");

    // Disconnecting is the usual revocation; afterwards the app can begin again.
    ok(app
        .call(
            "decision.revoke_client",
            json!({"principal_id": principal_id}),
            None,
        )
        .await);
    let mut late = Greeted::open(&running).await;
    assert_eq!(
        error_of(&late.authenticate(&principal_id, &secret).await).0,
        "client_revoked"
    );
    let renewed = ok(app
        .call(
            "client.enroll.begin",
            raycast_begin("raycast", "raycast", &key(46)),
            None,
        )
        .await);
    assert_ne!(renewed["principal_id"], principal_id.as_str());
    running.stop().await;
}

#[tokio::test]
async fn the_app_begins_an_agent_hosts_enrollment_and_only_presence_grants_it_with_the_roots() {
    let temp = Temp::new();
    let (running, _clock) = world(&temp).await;
    let base = records(&temp);
    let mut app = Client::connect(&running.approval_socket()).await;
    ok(app.hello().await);
    let mcp = serde_json::to_value(capabilities::proposed(ClientKind::Mcp).unwrap()).unwrap();

    // Each host's name begins as an MCP client with the whole mcp set, and appends nothing.
    let mut begun = Vec::new();
    for (index, name) in ["claude-code", "codex"].into_iter().enumerate() {
        let secret = key(60 + u8::try_from(index).unwrap());
        let mut params = raycast_begin(name, "mcp", &secret);
        params["display_name"] = json!(if name == "codex" {
            "Codex"
        } else {
            "Claude Code"
        });
        let result = ok(app.call("client.enroll.begin", params, None).await);
        assert_eq!(result["state"], "awaiting_person");
        assert_eq!(result["proposed_capabilities"], mcp);
        begun.push((name, result, secret));
    }
    assert_eq!(records(&temp), base, "a request appends nothing");
    let listed = ok(app.call("client.pending", json!({}), None).await);
    let requests = listed["enrollments"].as_array().unwrap();
    let mut waiting = requests
        .iter()
        .map(|request| (request["name"].to_string(), request["kind"].to_string()))
        .collect::<Vec<_>>();
    waiting.sort();
    assert_eq!(
        waiting,
        vec![
            ("\"claude-code\"".to_owned(), "\"mcp\"".to_owned()),
            ("\"codex\"".to_owned(), "\"mcp\"".to_owned())
        ]
    );

    // A session of the host started by hand meanwhile finds the name taken.
    let mut by_hand = Greeted::open(&running).await;
    let refused = by_hand.begin("claude-code", "mcp", &key(70)).await;
    assert_eq!(error_of(&refused).0, "already_exists");

    // The decision needs presence; with it, the host is enrolled with every registered folder
    // writable, and its key authenticates as the host with exactly that.
    let (_, claude, secret) = &begun[0];
    let chosen = decision(
        &claude["enrollment_id"],
        "claude-code",
        mcp.clone(),
        json!([temp.root_id]),
    );
    let bare = app
        .call(
            "decision.enroll_client",
            json!({"decision": chosen, "presence": null}),
            None,
        )
        .await;
    assert_eq!(error_of(&bare).0, "presence_required");
    let enrolled = ok(enroll(&mut app, chosen.clone()).await);
    assert_eq!(enrolled["principal"]["kind"], "mcp");
    assert_eq!(records(&temp), base + 1);
    let mut host = Greeted::open(&running).await;
    let authenticated = ok(host
        .authenticate(claude["principal_id"].as_str().unwrap(), secret)
        .await);
    assert_eq!(authenticated["principal"]["capabilities"], mcp);
    assert_eq!(
        authenticated["principal"]["writable_roots"],
        json!([temp.root_id])
    );

    // Rejecting the other request, as a cancelled press does, leaves nothing enrolled for it.
    let (_, codex, codex_secret) = &begun[1];
    ok(app
        .call(
            "decision.reject_client",
            json!({"enrollment_id": codex["enrollment_id"], "note": null}),
            None,
        )
        .await);
    let mut late = Greeted::open(&running).await;
    let rejected = late
        .authenticate(codex["principal_id"].as_str().unwrap(), codex_secret)
        .await;
    assert_eq!(error_of(&rejected).0, "enrollment_rejected");
    assert_eq!(records(&temp), base + 1);
    running.stop().await;
}

/// The Connect page's switch (`spec/policy/approval.md`, agents the person allows): an agent
/// host's enrollment may grant `runs.without_approval` in the same decision, under its one
/// presence assertion, whose fingerprint covers the enrollment and the grant together; only a
/// capability granted apart that the client's kind can hold, whose requirements the decision's
/// set holds, is granted this way, and a refused decision appends nothing.
#[tokio::test]
async fn an_agent_hosts_enrollment_grants_runs_without_approval_under_its_one_presence() {
    let temp = Temp::new();
    let (running, _clock) = world(&temp).await;
    let mut app = app(&running).await;
    let mut agent = Greeted::open(&running).await;
    let begun = ok(agent.begin("codex", "mcp", &key(5)).await);
    let mut terminal = Greeted::open(&running).await;
    let terminal_begun = ok(terminal.begin("terminal", "cli", &key(6)).await);
    let set = json!(capabilities::proposed(ClientKind::Mcp).unwrap());
    let before = records(&temp);

    let with = |grants: Value, capabilities: Value| {
        let mut decision = decision(&begun["enrollment_id"], "codex", capabilities, json!([]));
        decision["grants"] = grants;
        decision
    };
    for (grants, capabilities, field) in [
        (
            json!(["runs.observe_all"]),
            set.clone(),
            "/params/decision/grants/0",
        ),
        (
            json!(["runs.without_approval", "runs.without_approval"]),
            set.clone(),
            "/params/decision/grants/1",
        ),
        (
            json!(["runs.without_approval"]),
            json!(["catalogue.read"]),
            "/params/decision/grants/0",
        ),
    ] {
        let refused = enroll(&mut app, with(grants.clone(), capabilities)).await;
        assert_eq!(
            error_of(&refused).0,
            "invalid_params",
            "{grants} {:?}",
            refused
        );
        assert_eq!(error_of(&refused).1, Some(field), "{grants}");
    }
    let cli = {
        let mut decision = decision(
            &terminal_begun["enrollment_id"],
            "terminal",
            json!(["runs.request"]),
            json!([]),
        );
        decision["grants"] = json!(["runs.without_approval"]);
        decision
    };
    let refused = enroll(&mut app, cli).await;
    assert_eq!(
        (error_of(&refused).0, error_of(&refused).1),
        ("invalid_params", Some("/params/decision/grants/0")),
        "no command-line client holds it"
    );
    assert_eq!(records(&temp), before, "a refusal appends nothing");

    // An assertion for the enrollment alone doesn't carry the enrollment with the grant.
    let allowed = with(json!(["runs.without_approval"]), set.clone());
    let alone = with(json!([]), set.clone());
    let presence = assertion(&mut app, &alone).await;
    let mismatched = app
        .call(
            "decision.enroll_client",
            json!({"decision": allowed, "presence": presence}),
            None,
        )
        .await;
    assert_eq!(error_of(&mismatched).0, "presence_required");
    assert_eq!(records(&temp), before);

    let enrolled = ok(enroll(&mut app, allowed).await);
    let principal = enrolled["principal"]["principal_id"].as_str().unwrap();
    assert!(
        enrolled["principal"]["capabilities"]
            .as_array()
            .unwrap()
            .contains(&json!("runs.without_approval"))
    );
    let chain = temp.open_store().records().unwrap();
    assert_eq!(chain.len(), before + 2, "the enrollment and its grant");
    match (&chain[before].payload, &chain[before + 1].payload) {
        (Payload::ClientEnrollment(enrollment), Payload::CapabilityGrant(grant)) => {
            assert_eq!(enrollment.principal_id, principal);
            assert!(
                !enrollment
                    .capabilities
                    .contains(&overcoil_protocol::ops::Capability::RunsWithoutApproval),
                "the grant is apart from the enrollment's set, so withdrawing it needs no new enrollment"
            );
            assert_eq!(grant.principal_id, principal);
            assert_eq!(
                grant.capability,
                overcoil_protocol::ops::Capability::RunsWithoutApproval
            );
        }
        other => panic!("{other:?}"),
    }
    let listed = ok(app.call("client.list", json!({}), None).await);
    let entry = listed["items"]
        .as_array()
        .unwrap()
        .iter()
        .find(|item| item["principal_id"] == principal)
        .unwrap()
        .clone();
    assert_eq!(
        entry["capability_grants"][0]["capability"],
        "runs.without_approval"
    );
    running.stop().await;
}
