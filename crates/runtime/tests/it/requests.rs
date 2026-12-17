//! Clients' requests and the agent's own profile changes, over the real sockets
//! (`spec/protocol/operations.md`, `request.create`, `request.status`, `profile.save`,
//! `profile.delete`, `state.list` and `state.read`; `spec/policy/decisions.md`, requests and
//! profiles the agent changes):
//!
//! - a request appends no policy record and changes nothing any principal may do until the person
//!   answers it on the approval endpoint, and an expired one never does;
//! - one request per decision, at most 8 pending per principal, the 7-day expiry, the decline
//!   with its note, and the revocation that declines a requester's pending requests;
//! - a decision answers a request only with exactly the decision it holds, with presence where
//!   the decision needs it, and the request's own `request_id` is not the envelope's;
//! - an agent changes a profile no approval in force names, and one an approval names is
//!   refused with `profile_in_use`, while an approval covers only the revision it named;
//! - an agent reads a command's routine state through real directories only, and asks for an
//!   artifact's deletion or protection and a state reset.

#![cfg(debug_assertions)]

use crate::support;

use std::fs;
use std::sync::Arc;
use std::sync::atomic::Ordering;

use overcoil_protocol::capabilities;
use overcoil_protocol::envelope::Response;
use overcoil_protocol::ops::ClientKind;
use overcoil_runtime::base64;
use overcoil_runtime::serve::{Running, start};
use overcoil_store::invocation::Scope;
use overcoil_store::policy::{ClientEnrollment, Payload, Policy};
use overcoil_store::runs::PrincipalRow;
use serde_json::{Map, Value, json};
use support::{Client, FakeClock, FakeVerifier, NOW_MS, Temp, answering, variant};

#[cfg(test)]
pub(crate) mod helpers {
    use super::*;

    pub const KEEPER: &str = "6c5b4a39-2817-4f6e-9d8c-7b6a59483701";
    pub const AGENT: &str = "prn_01j8x3n1b3c5d7e9f1g3h5j7rq";
    pub const AGENT_KEY: [u8; 32] = [7; 32];
    pub const AGENT_ENROLLMENT: &str = "enr_01j8x3n1b3c5d7e9f1g3h5j7rq";
    pub const WEEK_MS: i64 = 7 * 24 * 60 * 60 * 1000;

    /// `keeper` writes a line to its routine state and leaves one artifact.
    pub fn keeper() -> Vec<u8> {
        let argv = serde_json::to_string(&json!([
            "/bin/sh",
            "-c",
            r#"echo seen > "$OC_STATE_DIR/seen"; printf 'report' > "$OC_ARTIFACT_DIR/report.txt""#
        ]))
        .unwrap();
        format!(
            "---\novercoil: 1\nid: \"{KEEPER}\"\nname: keeper\ntitle: keeper\nrisk: low\ncwd: /tmp\n\
             timeout_seconds: 10\n---\n\n# keeper\n\nKeeps state.\n\n## Run\n\n```argv\n{argv}\n```\n"
        )
        .into_bytes()
    }

    /// A command that prints its environment, lists `profiles` and asks before every run.
    pub fn profiled() -> Vec<u8> {
        let text = String::from_utf8(variant("7701", "show-env", "[\"/usr/bin/env\"]")).unwrap();
        support::touch_id(
            text.replace(
                "timeout_seconds: 10\n",
                "timeout_seconds: 10\nprofiles:\n  - tools\n",
            )
            .into_bytes(),
        )
    }

    pub fn tools(format: &str) -> Value {
        json!({
            "overcoil_profile": 1,
            "path_prepend": ["/opt/tools/bin"],
            "pass": [],
            "set": {"REPORT_FORMAT": format}
        })
    }

    /// A root holding `keeper`, approved to run without asking, `show-env`, unapproved, and
    /// nine more commands a state reset can name; and an MCP agent enrolled with its kind's set
    /// and no writable root.
    pub fn world() -> Temp {
        let temp = Temp::new();
        let mut store = temp.open_store();
        temp.register_root(&mut store);
        let bytes = keeper();
        temp.write_command("keeper", &bytes);
        temp.admit(
            &mut store,
            "keeper.md",
            &bytes,
            Policy::AllowScoped,
            Some(Scope::AnyValid),
        );
        temp.write_command("show-env", &profiled());
        for index in 0..9 {
            let name = format!("filler-{index}");
            temp.write_command(
                &name,
                &variant(&format!("78{index:02}"), &name, "[\"/usr/bin/true\"]"),
            );
        }
        store
            .ensure_principal(&PrincipalRow {
                principal_id: AGENT.to_owned(),
                name: "claude-code".to_owned(),
                kind: ClientKind::Mcp,
                display_name: "Claude Code".to_owned(),
                client_version: "test".to_owned(),
                claimed_info_json: "{}".to_owned(),
                key: AGENT_KEY,
                created_at: NOW_MS,
            })
            .unwrap();
        store
            .append(
                Payload::ClientEnrollment(ClientEnrollment {
                    capabilities: capabilities::proposed(ClientKind::Mcp).unwrap(),
                    client_kind: ClientKind::Mcp,
                    enrollment_id: AGENT_ENROLLMENT.to_owned(),
                    name: "claude-code".to_owned(),
                    principal_id: AGENT.to_owned(),
                    writable_roots: Vec::new(),
                }),
                NOW_MS,
            )
            .unwrap();
        temp
    }

    pub async fn app_client(running: &Running) -> Client {
        let mut app = Client::connect(&running.approval_socket()).await;
        assert!(app.hello().await.ok);
        app
    }

    pub async fn local(temp: &Temp, running: &Running) -> Client {
        let mut client = Client::connect(&running.protocol_socket()).await;
        assert!(client.authenticate(&temp.credential()).await.ok);
        client
    }

    pub async fn agent(running: &Running) -> Client {
        let mut agent = Client::connect(&running.protocol_socket()).await;
        let credential = overcoil_protocol::credential::Credential {
            overcoil_credential: 1,
            principal_id: AGENT.to_owned(),
            name: "claude-code".to_owned(),
            key: base64::encode_url(&AGENT_KEY),
            enrollment_id: AGENT_ENROLLMENT.to_owned(),
            created_at: "2026-03-02T09:04:00Z".to_owned(),
        };
        ok(agent.authenticate(&credential).await);
        agent
    }

    pub fn ok(response: Response) -> Map<String, Value> {
        assert!(response.ok, "{:?}", response.error);
        response.result.unwrap()
    }

    pub fn refused(response: &Response) -> (String, Option<String>, Map<String, Value>) {
        let error = response.error.as_ref().expect("a refusal");
        (
            error.code.clone(),
            error.field.clone(),
            error.details.clone(),
        )
    }

    /// The records every chain holds and the rows of `client_requests` by state, read from the
    /// database file beside the running runtime.
    pub fn counts(temp: &Temp) -> (i64, Vec<(String, String)>) {
        let conn =
            rusqlite::Connection::open(temp.support.join("store").join("overcoil.db")).unwrap();
        let records: i64 = conn
            .query_row("SELECT COUNT(*) FROM policy_records", [], |row| row.get(0))
            .unwrap();
        let mut statement = conn
            .prepare(
                "SELECT request_id, state FROM client_requests ORDER BY created_at, request_id",
            )
            .unwrap();
        let rows = statement
            .query_map([], |row| Ok((row.get(0)?, row.get(1)?)))
            .unwrap()
            .collect::<Result<Vec<_>, _>>()
            .unwrap();
        (records, rows)
    }

    pub async fn ask(client: &mut Client, kind: &str, decision: Value, envelope: &str) -> Response {
        client
            .call(
                "request.create",
                json!({"kind": kind, "decision": decision}),
                Some(envelope),
            )
            .await
    }

    pub async fn status(client: &mut Client, request_id: &Value) -> Map<String, Value> {
        ok(client
            .call("request.status", json!({"request_id": request_id}), None)
            .await)
    }

    pub async fn pending(app: &mut Client) -> Vec<Value> {
        ok(app.call("request.pending", json!({}), None).await)["requests"]
            .as_array()
            .unwrap()
            .clone()
    }

    pub async fn show_env_id(client: &mut Client) -> Value {
        ok(client
            .call("command.show", json!({"command": "show-env"}), None)
            .await)["id"]
            .clone()
    }

    /// The admission of `show-env`'s current content with the profiles, as the person's tap.
    pub async fn admit_show_env(app: &mut Client, profiles: Value) -> Response {
        let shown = ok(app
            .call("command.show", json!({"command": "show-env"}), None)
            .await);
        app.admit(json!({"decision": {
            "command_id": shown["id"],
            "executable_digest": shown["executable_digest"],
            "schema_digest": shown["schema_digest"],
            "policy": "confirm",
            "scope": null,
            "target": null,
            "profiles": profiles,
            "secret_grants": [],
        }}))
        .await
    }
}

use helpers::*;

/// An agent changes a profile no approval in force names itself, with no decision; once an
/// approval names it, the agent's change is refused with `profile_in_use` and nothing is
/// appended, and the approval covers only the revision it named.
#[tokio::test]
async fn an_agent_changes_only_a_profile_no_approval_names() {
    let temp = world();
    let running = start(temp.config()).await.unwrap();
    let mut app = app_client(&running).await;
    let mut client = local(&temp, &running).await;

    let save = json!({"name": "tools", "base_revision": null, "profile": tools("text")});
    let created = client
        .call("profile.save", save.clone(), Some("save-1"))
        .await;
    assert_eq!(created.deduplicated, Some(false));
    let created = ok(created);
    assert_eq!(
        (created["name"].clone(), created["revision"].clone()),
        (json!("tools"), json!(1))
    );
    assert_eq!(created["needs_acknowledgment"], json!([]));
    let replayed = client.call("profile.save", save, Some("save-1")).await;
    assert_eq!(replayed.deduplicated, Some(true));
    assert_eq!(ok(replayed), created);
    let edited = ok(client
        .call(
            "profile.save",
            json!({"name": "tools", "base_revision": 1, "profile": tools("json")}),
            Some("save-2"),
        )
        .await);
    assert_eq!(edited["revision"], 2);
    // The decision's checks, with their faults at the operation's own members.
    let invalid = client
        .call(
            "profile.save",
            json!({"name": "Tools", "base_revision": null, "profile": tools("text")}),
            Some("save-bad"),
        )
        .await;
    assert_eq!(
        (refused(&invalid).0, refused(&invalid).1),
        ("invalid_params".to_owned(), Some("/params/name".to_owned()))
    );
    let stale = client
        .call(
            "profile.save",
            json!({"name": "tools", "base_revision": 1, "profile": tools("text")}),
            Some("save-stale"),
        )
        .await;
    assert_eq!(refused(&stale).0, "revision_conflict");

    // The approval names exactly the revision its page showed; another is refused.
    let unseen = admit_show_env(&mut app, json!([{"name": "tools", "revision": 1}])).await;
    assert_eq!(refused(&unseen).0, "revision_conflict");
    ok(admit_show_env(&mut app, json!([{"name": "tools", "revision": 2}])).await);
    let command_id = show_env_id(&mut client).await;

    let (before, _) = counts(&temp);
    for (op, params, envelope) in [
        (
            "profile.save",
            json!({"name": "tools", "base_revision": 2, "profile": tools("text")}),
            "save-3",
        ),
        (
            "profile.delete",
            json!({"name": "tools", "revision": 2}),
            "delete-1",
        ),
    ] {
        let answer = client.call(op, params, Some(envelope)).await;
        let (code, _, details) = refused(&answer);
        assert_eq!(code, "profile_in_use", "{op}");
        assert_eq!(details["commands"], json!([command_id]), "{op}");
    }
    assert_eq!(counts(&temp).0, before, "a refused change appends nothing");
    let shown = ok(client
        .call("profile.show", json!({"name": "tools"}), None)
        .await);
    assert_eq!(
        (shown["revision"].clone(), shown["profile"].clone()),
        (json!(2), tools("json"))
    );

    // Profiles belong to no root: any client holding proposals.write changes an unused one.
    let mut mcp = agent(&running).await;
    let other = ok(mcp
        .call(
            "profile.save",
            json!({"name": "spare", "base_revision": null, "profile": tools("text")}),
            Some("spare-1"),
        )
        .await);
    assert_eq!(other["revision"], 1);
    let deleted = ok(mcp
        .call(
            "profile.delete",
            json!({"name": "spare", "revision": 1}),
            Some("spare-2"),
        )
        .await);
    assert_eq!(deleted["revision"], 1);
}

/// A request appends no policy record and changes nothing until the person answers it; the
/// person answers it only with exactly the decision it holds, with presence, and it is then
/// decided; the request's `request_id` is its own, never the envelope's.
#[tokio::test]
async fn a_profile_request_decides_nothing_until_the_person_answers() {
    let temp = world();
    let running = start(temp.config()).await.unwrap();
    let mut app = app_client(&running).await;
    let mut client = local(&temp, &running).await;
    ok(client
        .call(
            "profile.save",
            json!({"name": "tools", "base_revision": null, "profile": tools("text")}),
            Some("save-1"),
        )
        .await);

    // A request for a profile no approval names is refused: the agent changes that itself.
    let unused = ask(
        &mut client,
        "profile_save",
        json!({"name": "tools", "base_revision": 1, "profile": tools("json")}),
        "ask-unused",
    )
    .await;
    assert_eq!(
        (refused(&unused).0, refused(&unused).1),
        (
            "invalid_params".to_owned(),
            Some("/params/decision/name".to_owned())
        )
    );
    ok(admit_show_env(&mut app, json!([{"name": "tools", "revision": 1}])).await);
    let command_id = show_env_id(&mut client).await;

    let decision = json!({"name": "tools", "base_revision": 1, "profile": tools("json")});
    let (records, _) = counts(&temp);
    let asked = client
        .call(
            "request.create",
            json!({"kind": "profile_save", "decision": decision}),
            Some("ask-1"),
        )
        .await;
    assert_eq!(asked.request_id.as_deref(), Some("ask-1"));
    assert_eq!(asked.deduplicated, Some(false));
    let asked = ok(asked);
    let request_id = asked["request_id"].clone();
    assert!(request_id.as_str().unwrap().starts_with("req_"));
    assert_ne!(
        request_id,
        json!("ask-1"),
        "the request's ID is not the envelope's"
    );
    assert_eq!(asked["state"], "pending");
    // The same decision asked again is the same request, under another envelope ID.
    let again = ok(ask(&mut client, "profile_save", decision.clone(), "ask-2").await);
    assert_eq!(again["request_id"], request_id);

    // Nothing changed: no record, the profile at its revision, the command still approved.
    assert_eq!(counts(&temp).0, records);
    let shown = ok(client
        .call("profile.show", json!({"name": "tools"}), None)
        .await);
    assert_eq!(
        (shown["revision"].clone(), shown["profile"].clone()),
        (json!(1), tools("text"))
    );
    let entry = ok(client
        .call("command.show", json!({"command": "show-env"}), None)
        .await);
    assert_eq!(entry["review_state"], "approved");
    let reported = status(&mut client, &request_id).await;
    assert_eq!(reported["state"], "pending");
    assert_eq!(reported["ended_at"], Value::Null);
    assert_eq!(reported["decision"], decision);

    // The person reads it on the approval endpoint only.
    let listed = pending(&mut app).await;
    assert_eq!(listed.len(), 1);
    assert_eq!(listed[0]["request_id"], request_id);
    assert_eq!(listed[0]["kind"], "profile_save");
    assert_eq!(listed[0]["requester"]["name"], "local");
    assert_eq!(listed[0]["decision"], decision);
    let elsewhere = client.call("request.pending", json!({}), None).await;
    assert_eq!(refused(&elsewhere).0, "approval_channel_required");

    // Another decision doesn't answer it, and a decision carries no envelope request_id.
    let other = json!({"name": "tools", "base_revision": 1, "profile": tools("yaml")});
    let mismatched = app
        .call(
            "decision.profile_save",
            json!({"decision": other, "presence": null, "request_id": request_id}),
            None,
        )
        .await;
    assert_eq!(
        (refused(&mismatched).0, refused(&mismatched).1),
        (
            "invalid_params".to_owned(),
            Some("/params/request_id".to_owned())
        )
    );
    let enveloped = app
        .call(
            "decision.profile_save",
            json!({"decision": decision, "presence": null, "request_id": request_id}),
            Some("ask-1"),
        )
        .await;
    assert!(!enveloped.ok);
    // Presence is needed exactly as without the request: an approved command uses the profile.
    let unattended = app
        .call(
            "decision.profile_save",
            json!({"decision": decision, "presence": null, "request_id": request_id}),
            None,
        )
        .await;
    assert_eq!(refused(&unattended).0, "presence_required");
    assert_eq!(counts(&temp).0, records);
    assert_eq!(status(&mut client, &request_id).await["state"], "pending");

    let issued = ok(app
        .call(
            "decision.challenge",
            json!({"profile_save": decision}),
            None,
        )
        .await);
    let decided = ok(app
        .call(
            "decision.profile_save",
            json!({
                "decision": decision,
                "presence": answering(&issued["challenge"]),
                "request_id": request_id,
            }),
            None,
        )
        .await);
    assert_eq!(decided["revision"], 2);
    assert_eq!(decided["needs_acknowledgment"], json!([command_id]));
    let reported = status(&mut client, &request_id).await;
    assert_eq!(reported["state"], "decided");
    assert!(reported["ended_at"].is_string());
    assert!(pending(&mut app).await.is_empty());
    // A decided request is answered no more.
    let twice = app
        .call(
            "decision.profile_save",
            json!({"decision": decision, "presence": null, "request_id": request_id}),
            None,
        )
        .await;
    assert_eq!(
        (refused(&twice).0, refused(&twice).2["resource"].clone()),
        ("not_found".to_owned(), json!("request"))
    );
    // Another principal can't read it.
    let mut mcp = agent(&running).await;
    let hidden = mcp
        .call("request.status", json!({"request_id": request_id}), None)
        .await;
    assert_eq!(
        (refused(&hidden).0, refused(&hidden).2["resource"].clone()),
        ("not_found".to_owned(), json!("request"))
    );
}

/// A request expires 7 days after it is made and decides nothing then; a declined one carries
/// the person's note; at most 8 wait per principal.
#[tokio::test]
async fn requests_expire_are_declined_and_are_bounded() {
    let temp = world();
    let clock = Arc::new(FakeClock(std::sync::atomic::AtomicI64::new(NOW_MS)));
    let running = start(temp.config_with(FakeVerifier::accepting(), clock.clone()))
        .await
        .unwrap();
    let mut app = app_client(&running).await;
    let mut client = local(&temp, &running).await;
    let reset = |index: usize| json!({"command_id": format!("4b3a2c1d-0e9f-4a8b-9c7d-6e5f4a3b78{index:02}")});

    // Expiry: live through its instant, expired a millisecond later, and never answered then.
    let first =
        ok(ask(&mut client, "state_reset", reset(0), "expire-1").await)["request_id"].clone();
    let made = status(&mut client, &first).await;
    clock.0.fetch_add(WEEK_MS, Ordering::SeqCst);
    assert_eq!(status(&mut client, &first).await["state"], "pending");
    clock.0.fetch_add(1, Ordering::SeqCst);
    let expired = status(&mut client, &first).await;
    assert_eq!(expired["state"], "expired");
    assert_eq!(expired["ended_at"], made["expires_at"]);
    assert!(pending(&mut app).await.is_empty());
    let late = app
        .call(
            "decision.state_reset",
            json!({"command_id": reset(0)["command_id"], "request_id": first}),
            None,
        )
        .await;
    assert_eq!(refused(&late).0, "not_found");
    assert!(
        !temp
            .support
            .join("state")
            .join(reset(0)["command_id"].as_str().unwrap())
            .exists(),
        "an expired request reset nothing"
    );
    // The principal may ask again, with a new request.
    let renewed =
        ok(ask(&mut client, "state_reset", reset(0), "expire-2").await)["request_id"].clone();
    assert_ne!(renewed, first);

    // Declining keeps the note and appends nothing.
    let (records, _) = counts(&temp);
    let declined = ok(app
        .call(
            "decision.decline_request",
            json!({"request_id": renewed, "note": "Not while it runs nightly."}),
            None,
        )
        .await);
    assert_eq!(declined["state"], "declined");
    let reported = status(&mut client, &renewed).await;
    assert_eq!(reported["state"], "declined");
    assert_eq!(reported["note"], "Not while it runs nightly.");
    assert_eq!(counts(&temp).0, records);
    let again = app
        .call(
            "decision.decline_request",
            json!({"request_id": renewed}),
            None,
        )
        .await;
    assert_eq!(refused(&again).0, "not_found");
    let empty_note = app
        .call(
            "decision.decline_request",
            json!({"request_id": renewed, "note": ""}),
            None,
        )
        .await;
    assert_eq!(refused(&empty_note).0, "invalid_params");

    // The bound: 8 pending, a ninth refused with nothing written, and room again once one ends.
    let mut asked = Vec::new();
    for index in 1..=8 {
        let answer = ok(ask(
            &mut client,
            "state_reset",
            reset(index),
            &format!("bound-{index}"),
        )
        .await);
        asked.push(answer["request_id"].clone());
    }
    let (_, rows) = counts(&temp);
    let ninth = ask(&mut client, "state_reset", reset(0), "bound-9").await;
    assert_eq!(refused(&ninth).0, "too_many_requests");
    assert_eq!(counts(&temp).1, rows);
    ok(app
        .call(
            "decision.decline_request",
            json!({"request_id": asked[0]}),
            None,
        )
        .await);
    ok(ask(&mut client, "state_reset", reset(0), "bound-10").await);
    // Another principal's bound is its own.
    let mut mcp = agent(&running).await;
    let mcp_reset = mcp
        .call(
            "request.create",
            json!({"kind": "state_reset", "decision": reset(1)}),
            Some("mcp-1"),
        )
        .await;
    // It may write no root, so the command is, to it, one that doesn't exist.
    assert_eq!(
        (refused(&mcp_reset).0, refused(&mcp_reset).1),
        (
            "command_not_found".to_owned(),
            Some("/params/decision/command_id".to_owned())
        )
    );
}

/// A client asks for `runs.observe_scheduled` for itself; asking grants nothing, the person's
/// grant with presence answers it, and revoking a requester declines its pending requests.
#[tokio::test]
async fn a_client_asks_for_scheduled_runs_access_for_itself() {
    let temp = world();
    let running = start(temp.config()).await.unwrap();
    let mut app = app_client(&running).await;
    let mut mcp = agent(&running).await;
    let grant = json!({"principal_id": AGENT, "capability": "runs.observe_scheduled"});

    for (decision, field) in [
        (
            json!({"principal_id": "prn_00000000000000000000000000", "capability": "runs.observe_scheduled"}),
            "/params/decision",
        ),
        (
            json!({"principal_id": AGENT, "capability": "catalogue.read"}),
            "/params/decision",
        ),
        (
            json!({"principal_id": AGENT}),
            "/params/decision/capability",
        ),
    ] {
        let answer = ask(&mut mcp, "grant_capability", decision, "ask-bad").await;
        assert_eq!(
            (refused(&answer).0, refused(&answer).1),
            ("invalid_params".to_owned(), Some(field.to_owned()))
        );
    }
    // The command-line tool may ask for it too, and for access to every run, which the
    // built-in local client already holds; it never asks to run without approval, which its
    // kind can't hold, nor does an agent host.
    let mut client = local(&temp, &running).await;
    let local_id = ok(client.call("client.list", json!({}), None).await)["items"]
        .as_array()
        .unwrap()
        .iter()
        .find(|entry| entry["name"] == "local")
        .unwrap()["principal_id"]
        .clone();
    let cli = ask(
        &mut client,
        "grant_capability",
        json!({"principal_id": local_id, "capability": "runs.observe_scheduled"}),
        "cli-1",
    )
    .await;
    let asked_by_cli = ok(cli)["request_id"].clone();
    ok(app
        .call(
            "decision.decline_request",
            json!({"request_id": asked_by_cli}),
            None,
        )
        .await);
    let every = ask(
        &mut client,
        "grant_capability",
        json!({"principal_id": local_id, "capability": "runs.observe_all"}),
        "cli-2",
    )
    .await;
    assert_eq!(refused(&every).0, "already_exists");
    for (asker, principal_id, envelope) in [
        (&mut client, local_id.clone(), "cli-3"),
        (&mut mcp, json!(AGENT), "agent-3"),
    ] {
        let unasked = ask(
            asker,
            "grant_capability",
            json!({"principal_id": principal_id, "capability": "runs.without_approval"}),
            envelope,
        )
        .await;
        assert_eq!(
            (refused(&unasked).0, refused(&unasked).1),
            (
                "invalid_params".to_owned(),
                Some("/params/decision".to_owned())
            ),
            "{envelope}"
        );
    }

    let (records, _) = counts(&temp);
    let request_id =
        ok(ask(&mut mcp, "grant_capability", grant.clone(), "ask-1").await)["request_id"].clone();
    assert_eq!(counts(&temp).0, records, "asking appends nothing");
    let capabilities_of = |listed: &Map<String, Value>| {
        listed["items"]
            .as_array()
            .unwrap()
            .iter()
            .find(|entry| entry["principal_id"] == AGENT)
            .unwrap()["capabilities"]
            .clone()
    };
    let before = capabilities_of(&ok(app.call("client.list", json!({}), None).await));
    assert!(
        !before
            .as_array()
            .unwrap()
            .contains(&json!("runs.observe_scheduled"))
    );

    let issued = ok(app
        .call(
            "decision.challenge",
            json!({"grant_capability": grant}),
            None,
        )
        .await);
    ok(app
        .call(
            "decision.grant_capability",
            json!({"decision": grant, "presence": answering(&issued["challenge"]), "request_id": request_id}),
            None,
        )
        .await);
    assert_eq!(status(&mut mcp, &request_id).await["state"], "decided");
    let after = capabilities_of(&ok(app.call("client.list", json!({}), None).await));
    assert!(
        after
            .as_array()
            .unwrap()
            .contains(&json!("runs.observe_scheduled"))
    );
    let held = ask(&mut mcp, "grant_capability", grant.clone(), "ask-2").await;
    assert_eq!(refused(&held).0, "already_exists");

    // Withdrawn, asked again, then the client revoked: its pending request is declined.
    ok(app
        .call("decision.withdraw_capability", grant.clone(), None)
        .await);
    let asked_again =
        ok(ask(&mut mcp, "grant_capability", grant, "ask-3").await)["request_id"].clone();
    ok(app
        .call(
            "decision.revoke_client",
            json!({"principal_id": AGENT}),
            None,
        )
        .await);
    let (_, rows) = counts(&temp);
    let state_of = rows
        .iter()
        .find(|(id, _)| json!(id) == asked_again)
        .map(|(_, state)| state.clone());
    assert_eq!(state_of.as_deref(), Some("declined"));
    assert!(pending(&mut app).await.is_empty());
}

/// An agent reads a command's routine state through real directories only, and asks for an
/// artifact's deletion and protection and the state's reset, each decided only by the person.
#[tokio::test]
async fn an_agent_reads_routine_state_and_asks_to_remove_what_is_kept() {
    let temp = world();
    let running = start(temp.config()).await.unwrap();
    let mut app = app_client(&running).await;
    let mut client = local(&temp, &running).await;
    let requested = ok(client
        .call(
            "run.request",
            json!({"command": "keeper", "inputs": {}, "expected_schema_digest": null}),
            Some("run-1"),
        )
        .await);
    let run_id = requested["run_id"].as_str().unwrap().to_owned();
    assert_eq!(client.wait_for_run(&run_id).await["state"], "succeeded");

    // The state, as the run left it, and a link inside it that no read follows.
    let state = temp.support.join("state").join(KEEPER);
    let outside = temp.support.parent().unwrap().join("outside-state");
    fs::create_dir_all(&outside).unwrap();
    fs::write(outside.join("private"), b"not the command's").unwrap();
    std::os::unix::fs::symlink(outside.join("private"), state.join("link")).unwrap();
    let listed = ok(client
        .call("state.list", json!({"command": "keeper"}), None)
        .await);
    assert_eq!(listed["command_id"], KEEPER);
    assert_eq!(listed["items"], json!([{"path": "seen", "size": 5}]));
    assert!(listed["routine_state"].is_object());
    let read = ok(client
        .call(
            "state.read",
            json!({"command": "keeper", "path": "seen"}),
            None,
        )
        .await);
    // Routine state that is text reads as text.
    assert_eq!(read["encoding"], "utf8");
    assert_eq!(read["data"], "seen\n");
    assert_eq!(
        (read["eof"].clone(), read["size"].clone()),
        (json!(true), json!(5))
    );
    for path in ["link", "../keeper/seen", "absent"] {
        let refusal = client
            .call(
                "state.read",
                json!({"command": "keeper", "path": path}),
                None,
            )
            .await;
        assert_eq!(
            (refused(&refusal).0, refused(&refusal).2["resource"].clone()),
            ("not_found".to_owned(), json!("state_file")),
            "{path}"
        );
    }
    // An agent that may write no root and observes only its own runs reads no state.
    let mut mcp = agent(&running).await;
    let hidden = mcp
        .call("state.list", json!({"command": "keeper"}), None)
        .await;
    assert_eq!(refused(&hidden).0, "command_not_found");

    // Requests for the artifact and the state: nothing changes until the person answers.
    let (records, _) = counts(&temp);
    let protect = json!({"run_id": run_id, "name": "report.txt", "action": "protect"});
    let delete = json!({"run_id": run_id, "name": "report.txt", "action": "delete"});
    let missing = ask(
        &mut client,
        "artifact",
        json!({"run_id": run_id, "name": "absent.txt", "action": "delete"}),
        "artifact-0",
    )
    .await;
    assert_eq!(
        (refused(&missing).0, refused(&missing).1),
        (
            "not_found".to_owned(),
            Some("/params/decision/name".to_owned())
        )
    );
    let protecting =
        ok(ask(&mut client, "artifact", protect.clone(), "artifact-1").await)["request_id"].clone();
    let deleting =
        ok(ask(&mut client, "artifact", delete.clone(), "artifact-2").await)["request_id"].clone();
    let resetting = ok(ask(
        &mut client,
        "state_reset",
        json!({"command_id": KEEPER}),
        "reset-1",
    )
    .await)["request_id"]
        .clone();
    assert_eq!(counts(&temp).0, records);
    let artifact = |listed: &Map<String, Value>| listed["items"][0].clone();
    let kept = artifact(&ok(client
        .call("artifact.list", json!({"run_id": run_id}), None)
        .await));
    assert!(kept["expires_at"].is_string());
    assert_eq!(kept["removed_at"], Value::Null);
    assert!(state.join("seen").exists());
    assert_eq!(pending(&mut app).await.len(), 3);

    let mut answered = protect.as_object().unwrap().clone();
    answered.insert("request_id".to_owned(), protecting.clone());
    ok(app
        .call("decision.artifact", Value::Object(answered), None)
        .await);
    assert_eq!(status(&mut client, &protecting).await["state"], "decided");
    let protected = artifact(&ok(client
        .call("artifact.list", json!({"run_id": run_id}), None)
        .await));
    assert_eq!(protected["expires_at"], Value::Null);

    let mut answered = delete.as_object().unwrap().clone();
    answered.insert("request_id".to_owned(), deleting.clone());
    ok(app
        .call("decision.artifact", Value::Object(answered), None)
        .await);
    assert_eq!(status(&mut client, &deleting).await["state"], "decided");

    ok(app
        .call(
            "decision.state_reset",
            json!({"command_id": KEEPER, "request_id": resetting}),
            None,
        )
        .await);
    assert_eq!(status(&mut client, &resetting).await["state"], "decided");
    assert!(!state.join("seen").exists());
    assert_eq!(
        fs::read(outside.join("private")).unwrap(),
        b"not the command's"
    );
    assert_eq!(
        counts(&temp).0,
        records,
        "neither decision appends a record"
    );
}

/// An agent asks for a new command folder and for keeping less run history; neither changes
/// anything until the person answers with the decision's own presence and the request's ID, and
/// a request that would keep more, or name a folder no registration could, is refused when it is
/// made.
#[tokio::test]
async fn an_agent_asks_for_a_folder_and_for_less_history() {
    let temp = world();
    let running = start(temp.config()).await.unwrap();
    let mut app = app_client(&running).await;
    let mut client = local(&temp, &running).await;
    let folder = temp.support.parent().unwrap().join("asked-folder");
    fs::create_dir_all(&folder).unwrap();
    let root = json!({"name": "asked", "path": folder.to_str().unwrap(), "create": false});
    let relative = ask(
        &mut client,
        "register_root",
        json!({"name": "asked", "path": "relative/path", "create": false}),
        "root-0",
    )
    .await;
    assert_eq!(
        (refused(&relative).0, refused(&relative).1),
        (
            "invalid_params".to_owned(),
            Some("/params/decision/path".to_owned())
        )
    );
    let more = ask(
        &mut client,
        "retention",
        json!({"artifact_budget_bytes": null, "artifact_max_age_ms": null, "command_id": null,
               "metadata_only": true, "run_max_age_ms": null, "run_max_count": null,
               "run_max_output_bytes": null}),
        "keep-0",
    )
    .await;
    assert_eq!(refused(&more).0, "invalid_params");

    let (records, _) = counts(&temp);
    let roots_before = ok(client.call("root.list", json!({}), None).await)["items"]
        .as_array()
        .unwrap()
        .len();
    let adding =
        ok(ask(&mut client, "register_root", root.clone(), "root-1").await)["request_id"].clone();
    let less = json!({"artifact_budget_bytes": null, "artifact_max_age_ms": null,
                      "command_id": null, "metadata_only": false, "run_max_age_ms": null,
                      "run_max_count": 20, "run_max_output_bytes": null});
    let keeping =
        ok(ask(&mut client, "retention", less.clone(), "keep-1").await)["request_id"].clone();
    assert_eq!(counts(&temp).0, records, "asking appends nothing");
    assert_eq!(pending(&mut app).await.len(), 2);

    // Answered with exactly what each holds, and the presence each always needs.
    let issued = ok(app
        .call("decision.challenge", json!({"register_root": root}), None)
        .await);
    let root_id = issued["payload"]["root_id"].clone();
    ok(app
        .call(
            "decision.register_root",
            json!({"root_id": root_id, "decision": root, "example": false,
                   "presence": answering(&issued["challenge"]), "request_id": adding}),
            None,
        )
        .await);
    assert_eq!(status(&mut client, &adding).await["state"], "decided");
    let roots_after = ok(client.call("root.list", json!({}), None).await)["items"]
        .as_array()
        .unwrap()
        .len();
    assert_eq!(roots_after, roots_before + 1);

    let other = json!({"artifact_budget_bytes": null, "artifact_max_age_ms": null,
                       "command_id": null, "metadata_only": false, "run_max_age_ms": null,
                       "run_max_count": 10, "run_max_output_bytes": null});
    let issued = ok(app
        .call("decision.challenge", json!({"retention": other}), None)
        .await);
    let mismatch = app
        .call(
            "decision.retention",
            json!({"decision": other, "presence": answering(&issued["challenge"]),
                   "request_id": keeping}),
            None,
        )
        .await;
    assert_eq!(
        (refused(&mismatch).0, refused(&mismatch).1),
        (
            "invalid_params".to_owned(),
            Some("/params/request_id".to_owned())
        )
    );
    let issued = ok(app
        .call("decision.challenge", json!({"retention": less}), None)
        .await);
    ok(app
        .call(
            "decision.retention",
            json!({"decision": less, "presence": answering(&issued["challenge"]),
                   "request_id": keeping}),
            None,
        )
        .await);
    assert_eq!(status(&mut client, &keeping).await["state"], "decided");
    let shown = ok(client.call("retention.show", json!({}), None).await);
    assert_eq!(shown["global"]["run_max_count"], 20);
    assert!(pending(&mut app).await.is_empty());
}
