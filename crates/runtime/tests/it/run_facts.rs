//! What run lists and the run record report beside a run's state, over the real sockets
//! (`spec/protocol/operations.md`, `run.status`, `command.list` and `history.list`): the
//! requester by the name its enrollment gave it and never the name it claimed, the app as `app`;
//! the timeout, the admission and the kind of scope the dispatch record rested on; the
//! confirmation with when the person answered it, a decline included, and never its target or
//! fingerprint; what retention holds of the output and the bound the age limit in force sets;
//! and a command's last run with its task outcome and rejection code.

#![cfg(debug_assertions)]

use crate::support;

use std::sync::Arc;
use std::sync::atomic::{AtomicI64, Ordering};

use overcoil_protocol::envelope::Response;
use overcoil_protocol::ops::{Capability, ClientKind};
use overcoil_protocol::time::{parse_time, to_time};
use overcoil_runtime::base64;
use overcoil_runtime::serve::start;
use overcoil_store::invocation::Scope;
use overcoil_store::open::Store;
use overcoil_store::policy::{ClientEnrollment, Payload, Policy};
use overcoil_store::runs::PrincipalRow;
use serde_json::{Map, Value, json};
use support::{Client, FakeClock, FakeVerifier, NOW_MS, Temp, exact_word, variant};

#[cfg(test)]
mod helpers {
    use super::*;

    pub const AGENT: &str = "prn_01j8x3n1b3c5d7e9f1g3h5j7mb";
    pub const AGENT_KEY: [u8; 32] = [7; 32];
    pub const ARGV: &str = "[\"/usr/bin/printf\", \"%s\", {\"param\": \"word\"}]";
    pub const DAY_MS: i64 = 86_400_000;

    /// Three commands printing a word: one the person confirms, one any valid inputs run, one
    /// only the saved inputs run; and an `mcp` agent whose enrollment names it `claude-code`
    /// while the name it claimed when it began was another.
    pub fn world() -> Temp {
        let temp = Temp::new();
        let mut store = temp.open_store();
        temp.register_root(&mut store);
        for (suffix, name, policy, scope) in [
            ("3101", "confirmed", Policy::Confirm, None),
            ("3102", "scoped", Policy::AllowScoped, Some(Scope::AnyValid)),
            (
                "3103",
                "saved",
                Policy::AllowScoped,
                Some(exact_word("hello")),
            ),
        ] {
            let bytes = temp.write_command(name, &variant(suffix, name, ARGV));
            temp.admit(&mut store, &format!("{name}.md"), &bytes, policy, scope);
        }
        enroll_agent(&mut store);
        temp
    }

    fn enroll_agent(store: &mut Store) {
        store
            .ensure_principal(&PrincipalRow {
                principal_id: AGENT.to_owned(),
                name: "claimed-name".to_owned(),
                kind: ClientKind::Mcp,
                display_name: "Agent".to_owned(),
                client_version: "test".to_owned(),
                claimed_info_json: "{}".to_owned(),
                key: AGENT_KEY,
                created_at: NOW_MS,
            })
            .unwrap();
        store
            .append(
                Payload::ClientEnrollment(ClientEnrollment {
                    capabilities: vec![
                        Capability::CatalogueRead,
                        Capability::RunsRequest,
                        Capability::RunsObserveOwn,
                    ],
                    client_kind: ClientKind::Mcp,
                    enrollment_id: "enr_01j8x3n1b3c5d7e9f1g3h5j7mb".to_owned(),
                    name: "claude-code".to_owned(),
                    principal_id: AGENT.to_owned(),
                    writable_roots: Vec::new(),
                }),
                NOW_MS,
            )
            .unwrap();
    }

    pub fn agent_credential() -> overcoil_protocol::credential::Credential {
        overcoil_protocol::credential::Credential {
            overcoil_credential: 1,
            principal_id: AGENT.to_owned(),
            name: "claude-code".to_owned(),
            key: base64::encode_url(&AGENT_KEY),
            enrollment_id: "enr_01j8x3n1b3c5d7e9f1g3h5j7mb".to_owned(),
            created_at: "2026-03-02T09:04:00Z".to_owned(),
        }
    }

    pub fn ok(response: Response) -> Map<String, Value> {
        assert!(response.ok, "{:?}", response.error);
        response.result.unwrap()
    }

    pub async fn request(client: &mut Client, command: &str, id: &str) -> String {
        ok(client
            .call(
                "run.request",
                json!({"command": command, "inputs": {}, "expected_schema_digest": null}),
                Some(id),
            )
            .await)["run_id"]
            .as_str()
            .unwrap()
            .to_owned()
    }

    pub async fn status(client: &mut Client, run_id: &str) -> Map<String, Value> {
        ok(client
            .call("run.status", json!({"run_id": run_id}), None)
            .await)["run"]
            .as_object()
            .unwrap()
            .clone()
    }

    /// Declines a waiting run as the app does, with the fingerprint `run.pending` shows.
    pub async fn decline(app: &mut Client, run_id: &str) {
        let pending = ok(app.call("run.pending", json!({}), None).await);
        let run = pending["runs"]
            .as_array()
            .unwrap()
            .iter()
            .find(|run| run["run_id"] == run_id)
            .unwrap()
            .clone();
        ok(app
            .call(
                "decision.confirm_run",
                json!({
                    "run_id": run_id,
                    "answer": "decline",
                    "invocation_fingerprint": run["invocation_fingerprint"],
                    "target": null,
                    "presence": null
                }),
                None,
            )
            .await);
    }

    /// The `ended_at` of a run object, plus `age_ms`.
    pub fn after_end(run: &Map<String, Value>, age_ms: i64) -> Value {
        json!(to_time(
            parse_time(run["ended_at"].as_str().unwrap()).unwrap() + age_ms
        ))
    }
}

use helpers::*;

#[tokio::test]
async fn the_run_record_reports_its_requester_basis_answer_and_keeping() {
    let temp = world();
    let clock = Arc::new(FakeClock(AtomicI64::new(NOW_MS + 60_000)));
    let running = start(temp.config_with(FakeVerifier::accepting(), clock.clone()))
        .await
        .unwrap();
    let mut app = Client::connect(&running.approval_socket()).await;
    assert!(app.hello().await.ok);
    let mut agent = Client::connect(&running.protocol_socket()).await;
    let authenticated = agent.authenticate(&agent_credential()).await;
    assert!(authenticated.ok, "{:?}", authenticated.error);

    // Waiting for the person: nothing is dispatched or answered yet, and nothing has ended.
    let confirmed = request(&mut app, "confirmed", "facts-1").await;
    let waiting = status(&mut app, &confirmed).await;
    assert_eq!(waiting["state"], "awaiting_confirmation");
    assert_eq!(
        waiting["requested_by"],
        json!({
            "kind": "principal",
            "principal_id": waiting["requested_by"]["principal_id"],
            "principal_name": "app",
            "principal_kind": "app",
            "schedule_id": null,
            "verification_id": null
        })
    );
    assert_eq!(
        waiting["confirmation"],
        json!({
            "policy": "confirm",
            "state": "pending",
            "created_at": to_time(NOW_MS + 60_000),
            "expires_at": to_time(NOW_MS + 60_000 + overcoil_runtime::CONFIRMATION_LIFETIME_MS),
            "answered_at": null
        }),
        "never the target or the fingerprint"
    );
    for member in ["timeout_seconds", "admission", "scope_kind"] {
        assert_eq!(waiting[member], Value::Null, "{member} before the boundary");
    }
    assert_eq!(
        waiting["payloads"],
        json!({"removed_at": null, "kept_until": null})
    );

    // The person confirms a second later; the run rests on generation 1, recorded at NOW_MS.
    clock.0.store(NOW_MS + 61_000, Ordering::SeqCst);
    ok(app.confirm_pending(&confirmed).await);
    let ended = app.wait_for_run(&confirmed).await;
    assert_eq!(ended["state"], "succeeded");
    assert_eq!(ended["timeout_seconds"], 10);
    assert_eq!(
        ended["admission"],
        json!({"generation": 1, "recorded_at": to_time(NOW_MS)})
    );
    assert_eq!(
        ended["scope_kind"],
        Value::Null,
        "a confirmation let it through"
    );
    assert_eq!(ended["confirmation"]["state"], "used");
    assert_eq!(
        ended["confirmation"]["answered_at"],
        json!(to_time(NOW_MS + 61_000))
    );
    assert_eq!(
        ended["payloads"],
        json!({"removed_at": null, "kept_until": after_end(&ended, 30 * DAY_MS)}),
        "the default age limit from the run's end"
    );

    // A smaller global age limit moves the bound earlier.
    let mut keep = json!({
        "command_id": null,
        "artifact_budget_bytes": null,
        "artifact_max_age_ms": null,
        "metadata_only": false,
        "run_max_age_ms": 7 * DAY_MS,
        "run_max_count": null,
        "run_max_output_bytes": null,
    });
    ok(app.retain(keep.clone()).await);
    assert_eq!(
        status(&mut app, &confirmed).await["payloads"]["kept_until"],
        after_end(&ended, 7 * DAY_MS)
    );
    // A command's own smaller limit applies to its runs only.
    keep["command_id"] = json!("4b3a2c1d-0e9f-4a8b-9c7d-6e5f4a3b3101");
    keep["run_max_age_ms"] = json!(2 * DAY_MS);
    ok(app.retain(keep).await);
    assert_eq!(
        status(&mut app, &confirmed).await["payloads"]["kept_until"],
        after_end(&ended, 2 * DAY_MS)
    );

    // The agent's runs: any valid inputs, then the saved inputs, each let through by a scope,
    // under the name its enrollment gave it rather than the one it claimed.
    for (command, kind) in [("scoped", "any_valid"), ("saved", "exact")] {
        let run = request(&mut agent, command, &format!("facts-{command}")).await;
        let ended = agent.wait_for_run(&run).await;
        assert_eq!(ended["state"], "succeeded", "{command}");
        assert_eq!(ended["scope_kind"], kind, "{command}");
        assert_eq!(ended["confirmation"], Value::Null, "{command}");
        assert_eq!(ended["requested_by"]["principal_name"], "claude-code");
        assert_eq!(ended["requested_by"]["principal_kind"], "mcp");
        assert_eq!(
            ended["payloads"]["kept_until"],
            after_end(&ended, 7 * DAY_MS),
            "{command} follows the global limit"
        );
    }

    // A decline is an answer: the run never reached the boundary.
    let declined = request(&mut agent, "confirmed", "facts-2").await;
    clock.0.store(NOW_MS + 65_000, Ordering::SeqCst);
    decline(&mut app, &declined).await;
    let rejected = status(&mut app, &declined).await;
    assert_eq!(rejected["state"], "rejected");
    assert_eq!(rejected["confirmation"]["state"], "declined");
    assert_eq!(
        rejected["confirmation"]["answered_at"],
        json!(to_time(NOW_MS + 65_000))
    );
    for member in ["timeout_seconds", "admission", "scope_kind"] {
        assert_eq!(rejected[member], Value::Null, "{member} of a declined run");
    }
    assert_eq!(
        rejected["payloads"]["kept_until"],
        after_end(&rejected, 2 * DAY_MS)
    );

    // The command's last run carries both outcomes, in the listing and in the command object.
    let listed = ok(app
        .call("command.list", json!({"query": "confirmed"}), None)
        .await);
    let last = &listed["items"][0]["last_run"];
    assert_eq!(last["run_id"], json!(declined));
    assert_eq!(last["rejection_code"], "confirmation_declined");
    assert_eq!(
        last["task_outcome"],
        Value::Null,
        "no process, no task outcome"
    );
    let shown = ok(app
        .call("command.show", json!({"command": "scoped"}), None)
        .await);
    assert_eq!(
        shown["last_run"]["task_outcome"],
        json!({"status": null, "result_file": "missing"})
    );
    assert_eq!(shown["last_run"]["rejection_code"], Value::Null);

    // The history names both requesters and tells a declined run from a finished one.
    let entries = ok(app
        .call("history.list", json!({"kinds": ["run"]}), None)
        .await)["items"]
        .as_array()
        .unwrap()
        .clone();
    let entry = |run: &str| {
        entries
            .iter()
            .find(|entry| entry["run_id"] == run)
            .unwrap()
            .clone()
    };
    let first = entry(&confirmed);
    assert_eq!(
        (&first["principal_name"], &first["principal_kind"]),
        (&json!("app"), &json!("app"))
    );
    assert_eq!(
        first["task_outcome"],
        json!({"status": null, "result_file": "missing"})
    );
    assert_eq!(first["rejection_code"], Value::Null);
    let refused = entry(&declined);
    assert_eq!(
        (&refused["principal_name"], &refused["principal_kind"]),
        (&json!("claude-code"), &json!("mcp"))
    );
    assert_eq!(refused["task_outcome"], Value::Null);
    assert_eq!(refused["rejection_code"], "confirmation_declined");
    running.stop().await;
}
