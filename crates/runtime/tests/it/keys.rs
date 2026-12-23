//! Stream Deck keys over the real socket (`spec/export/stream-deck.md`): a `stream_deck`
//! principal records the commands its keys name with `key.record`, which the runtime keeps without
//! looking them up and which make each command need approval from every surface; it reaches only
//! the commands whose file lists `stream_deck`; a command entry's `key_refusal` says why a key
//! can't be given a command; and the app begins the plugin's enrollment on the approval endpoint.

#![cfg(debug_assertions)]

use crate::support;

use std::sync::Arc;

use overcoil_fixtures::Manifest;
use overcoil_protocol::capabilities;
use overcoil_protocol::credential::Credential;
use overcoil_protocol::envelope::Response;
use overcoil_protocol::ops::ClientKind;
use overcoil_runtime::serve::{Running, start};
use overcoil_store::open::Store;
use overcoil_store::policy::{ClientEnrollment, Payload};
use overcoil_store::runs::PrincipalRow;
use serde_json::{Value, json};
use support::{Client, FakeUnapproved, NOW_MS, Temp, base_command};

#[cfg(test)]
mod helpers {
    use super::*;

    /// The ID `base_command` declares.
    pub const BASE_ID: &str = "4b3a2c1d-0e9f-4a8b-9c7d-6e5f4a3b2c1d";
    /// An ID no file claims.
    pub const UNCLAIMED: &str = "0f1e2d3c-4b5a-4968-8776-655443322110";
    pub const DECK: &str = "prn_01j8x3n1b3c5d7e9f1g3h5j7d1";
    pub const DECK_KEY: [u8; 32] = [53; 32];

    /// Enrolls the Stream Deck plugin's principal with the set its kind is proposed.
    pub fn enroll_deck(store: &mut Store) {
        store
            .ensure_principal(&PrincipalRow {
                principal_id: DECK.to_owned(),
                name: "stream-deck".to_owned(),
                kind: ClientKind::StreamDeck,
                display_name: "Stream Deck".to_owned(),
                client_version: "test".to_owned(),
                claimed_info_json: "{}".to_owned(),
                key: DECK_KEY,
                created_at: NOW_MS,
            })
            .unwrap();
        store
            .append(
                Payload::ClientEnrollment(ClientEnrollment {
                    capabilities: capabilities::proposed(ClientKind::StreamDeck).unwrap(),
                    client_kind: ClientKind::StreamDeck,
                    enrollment_id: enrollment(),
                    name: "stream-deck".to_owned(),
                    principal_id: DECK.to_owned(),
                    writable_roots: Vec::new(),
                }),
                NOW_MS,
            )
            .unwrap();
    }

    fn enrollment() -> String {
        format!("enr_{}", &DECK[4..])
    }

    /// A runtime that can start runs without approval, over the fake platform.
    pub async fn serving(temp: &Temp) -> Running {
        let mut config = temp.config();
        config.unapproved =
            Some(FakeUnapproved::new() as Arc<dyn overcoil_runtime::unapproved::Platform>);
        start(config).await.unwrap()
    }

    /// A session of the Stream Deck plugin's principal, authenticated.
    pub async fn deck_client(running: &Running) -> Client {
        let mut client = Client::connect(&running.protocol_socket()).await;
        let credential = Credential {
            overcoil_credential: 1,
            principal_id: DECK.to_owned(),
            name: "stream-deck".to_owned(),
            key: overcoil_runtime::base64::encode_url(&DECK_KEY),
            enrollment_id: enrollment(),
            created_at: "2026-03-02T09:04:00Z".to_owned(),
        };
        assert!(client.authenticate(&credential).await.ok);
        client
    }

    pub async fn local(temp: &Temp, running: &Running) -> Client {
        let mut client = Client::connect(&running.protocol_socket()).await;
        assert!(client.authenticate(&temp.credential()).await.ok);
        client
    }

    pub async fn record(client: &mut Client, command_id: &str) -> Response {
        client
            .call("key.record", json!({"command_id": command_id}), None)
            .await
    }

    pub async fn request(client: &mut Client, command: &str, request_id: &str) -> Response {
        client
            .call(
                "run.request",
                json!({"command": command, "inputs": {}, "expected_schema_digest": null}),
                Some(request_id),
            )
            .await
    }

    /// The listed entry of the command named `name`.
    pub async fn entry(client: &mut Client, name: &str) -> Value {
        let listing = client
            .call("command.list", json!({}), None)
            .await
            .result
            .unwrap();
        listing["items"]
            .as_array()
            .unwrap()
            .iter()
            .find(|item| item["name"] == name || item["source"]["path"] == format!("{name}.md"))
            .unwrap_or_else(|| panic!("{name} is listed"))
            .clone()
    }

    /// The listed `key_refusal` of the command named `name`.
    pub async fn key_refusal(client: &mut Client, name: &str) -> Value {
        entry(client, name).await["key_refusal"].clone()
    }

    /// The code, the pointer and the details of a refusal.
    pub fn refusal(response: &Response) -> (String, Option<String>, Value) {
        let error = response.error.as_ref().expect("a refusal");
        (
            error.code.clone(),
            error.field.clone(),
            Value::Object(error.details.clone()),
        )
    }

    /// Every `key_records` row, as command ID, principal and time, read from the database file.
    pub fn key_rows(temp: &Temp) -> Vec<(String, String, i64)> {
        let db =
            rusqlite::Connection::open(temp.support.join("store").join("overcoil.db")).unwrap();
        let mut statement = db
            .prepare(
                "SELECT command_id, principal_id, recorded_at FROM key_records
                 ORDER BY command_id",
            )
            .unwrap();
        statement
            .query_map([], |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)))
            .unwrap()
            .collect::<Result<_, _>>()
            .unwrap()
    }

    /// The file with `buttons` set as given.
    pub fn on(bytes: &[u8], buttons: Value) -> Vec<u8> {
        overcoil_format::set_member(bytes, "buttons", &buttons).unwrap()
    }
}

use helpers::*;

/// `ARCHITECTURE.md` §10.2: once the person asks for approval of commands on a button, one a key has
/// named needs it from every surface. The record is
/// kept as given, never looked up and never repeated, so its answer is the same for a command
/// that exists and for one that doesn't.
#[tokio::test]
async fn a_key_record_makes_a_command_need_approval_and_reveals_nothing() {
    let temp = Temp::new();
    temp.write_command("base", &base_command());
    {
        let mut store = temp.open_store();
        temp.register_root(&mut store);
        enroll_deck(&mut store);
        crate::without_approval::helpers::ask_for_access(&mut store);
    }
    let running = serving(&temp).await;
    let mut cli = local(&temp, &running).await;
    assert_eq!(
        entry(&mut cli, "base-command").await["needs_approval"],
        false
    );

    let mut deck = deck_client(&running).await;
    let known = record(&mut deck, BASE_ID).await;
    assert!(known.ok, "{:?}", known.error);
    let unclaimed = record(&mut deck, UNCLAIMED).await;
    assert_eq!(
        (unclaimed.ok, &unclaimed.result),
        (known.ok, &known.result),
        "an ID no file claims answers as a command's does"
    );
    assert_eq!(known.result.unwrap(), serde_json::Map::new());
    let rows = key_rows(&temp);
    assert_eq!(
        rows.iter()
            .map(|(id, principal, _)| (id.as_str(), principal.as_str()))
            .collect::<Vec<_>>(),
        [(UNCLAIMED, DECK), (BASE_ID, DECK)]
    );

    // From then on the command needs approval, whoever asks for it.
    assert_eq!(
        entry(&mut cli, "base-command").await["needs_approval"],
        true
    );
    let refused = request(&mut cli, "base-command", "k-1").await;
    assert_eq!(
        refusal(&refused).0,
        "not_approved",
        "a command on a key runs only once it is approved"
    );

    // A second record of the same ID changes nothing, from any principal holding the capability.
    assert!(record(&mut deck, BASE_ID).await.ok);
    assert_eq!(key_rows(&temp), rows);

    // An ID that isn't a command ID is refused at its member; a principal without the
    // capability is refused before anything is read.
    let malformed = record(&mut deck, "personal/base-command").await;
    assert_eq!(
        (refusal(&malformed).0, refusal(&malformed).1),
        (
            "invalid_params".to_owned(),
            Some("/params/command_id".to_owned())
        )
    );
    let denied = record(&mut cli, BASE_ID).await;
    assert_eq!(refusal(&denied).0, "capability_denied");
    assert_eq!(refusal(&denied).2["capability"], "keys.record");
    assert_eq!(key_rows(&temp), rows);
    running.stop().await;
}

/// A Stream Deck client sees and runs only the commands whose file lists `stream_deck`, and an
/// approved one runs from it; a press is a request like any other, so it never approves.
#[tokio::test]
async fn a_stream_deck_client_reaches_only_the_commands_on_its_button() {
    let temp = Temp::new();
    let hello = Manifest::load("export", "shims")
        .unwrap()
        .file("files/hello.md")
        .unwrap();
    let keyed = on(&hello, json!(["stream_deck"]));
    temp.write_command("hello", &keyed);
    temp.write_command("base", &base_command());
    {
        let mut store = temp.open_store();
        temp.register_root(&mut store);
        enroll_deck(&mut store);
        crate::without_approval::helpers::ask_for_access(&mut store);
    }
    let running = serving(&temp).await;
    let mut deck = deck_client(&running).await;
    let listing = deck
        .call("command.list", json!({}), None)
        .await
        .result
        .unwrap();
    let names: Vec<&Value> = listing["items"]
        .as_array()
        .unwrap()
        .iter()
        .map(|item| &item["name"])
        .collect();
    assert_eq!(names, [&json!("hello")]);
    let off = request(&mut deck, "base-command", "d-1").await;
    assert_eq!(refusal(&off).0, "command_not_found");
    // The file lists the button, but nothing approved it: the press runs nothing.
    let unapproved = request(&mut deck, "hello", "d-2").await;
    assert_eq!(refusal(&unapproved).0, "not_approved");
    // Cancelling and opening the app aren't in its set.
    let cancel = deck
        .call(
            "run.cancel",
            json!({"run_id": "run_01j8x3n1b3c5d7e9f1g3h5j7k9"}),
            None,
        )
        .await;
    assert_eq!(refusal(&cancel).0, "capability_denied");

    // The person's one tap records the file's button, and the key's press then runs it.
    let mut app = Client::connect(&running.approval_socket()).await;
    assert!(app.hello().await.ok);
    let shown = app
        .call("command.show", json!({"command": "hello"}), None)
        .await
        .result
        .unwrap();
    let admitted = app
        .admit(json!({"decision": {
            "command_id": shown["id"],
            "executable_digest": shown["executable_digest"],
            "schema_digest": shown["schema_digest"],
            "policy": "allow_scoped",
            "scope": {"kind": "any_valid"},
            "target": null,
            "profiles": [],
            "secret_grants": [],
        }}))
        .await;
    assert!(admitted.ok, "{:?}", admitted.error);
    let ran = request(&mut deck, "hello", "d-3").await;
    assert!(ran.ok, "{:?}", ran.error);
    let run_id = ran.result.unwrap()["run_id"].as_str().unwrap().to_owned();
    assert_eq!(deck.wait_for_run(&run_id).await["state"], "succeeded");
    running.stop().await;
}

/// Each command entry says why a key can't be given it, the first reason that applies:
/// `unavailable`, `service`, `button`, then `inputs` with every parameter that has no default.
#[tokio::test]
async fn an_entry_says_why_a_key_cannot_be_given_it() {
    let shims = Manifest::load("export", "shims").unwrap();
    let valid = Manifest::load("format", "valid-2").unwrap();
    let hello = shims.file("files/hello.md").unwrap();
    let sensitive = b"---\novercoil: 1\nid: \"6e1d0c4b-2a3f-4d5e-8b7c-9a0f1e2d3c4b\"\nname: token-check\ntitle: Check a token\nrisk: low\ncwd: /\nparams:\n  - name: token\n    type: text\n    sensitive: true\n  - name: label\n    type: text\n    default: none\n  - name: count\n    type: integer\n---\n\n## Run\n\n```argv\n[\"/usr/bin/true\"]\n```\n".to_vec();
    let temp = Temp::new();
    temp.write_command("hello", &on(&hello, json!(["stream_deck"])));
    temp.write_command("plain", &base_command());
    temp.write_command("token-check", &on(&sensitive, json!(["stream_deck"])));
    temp.write_command("serve", &valid.file("files/service-command.md").unwrap());
    temp.write_command("broken", b"---\novercoil: 1\nname: broken\n---\n");
    {
        let mut store = temp.open_store();
        temp.register_root(&mut store);
    }
    let running = serving(&temp).await;
    let mut cli = local(&temp, &running).await;
    assert_eq!(key_refusal(&mut cli, "hello").await, Value::Null);
    assert_eq!(
        key_refusal(&mut cli, "base-command").await,
        json!({"reason": "button", "parameters": []})
    );
    // A sensitive input with no default is one a key can't give either, in declaration order.
    assert_eq!(
        key_refusal(&mut cli, "token-check").await,
        json!({"reason": "inputs", "parameters": ["token", "count"]})
    );
    assert_eq!(
        key_refusal(&mut cli, "static-preview").await,
        json!({"reason": "service", "parameters": []})
    );
    assert_eq!(
        key_refusal(&mut cli, "broken").await,
        json!({"reason": "unavailable", "parameters": []})
    );
    running.stop().await;
}

/// The app begins the Stream Deck plugin's enrollment on the approval endpoint under its one
/// kind and name, with its kind's set, which holds `keys.record`.
#[tokio::test]
async fn the_app_begins_the_stream_deck_enrollment_with_its_set() {
    let temp = Temp::new();
    {
        let mut store = temp.open_store();
        temp.register_root(&mut store);
    }
    let running = serving(&temp).await;
    let mut app = Client::connect(&running.approval_socket()).await;
    assert!(app.hello().await.ok);
    let begun = app
        .call(
            "client.enroll.begin",
            json!({
                "name": "stream-deck",
                "kind": "stream_deck",
                "display_name": "Stream Deck",
                "client_version": "0.1.0",
                "claimed_info": {},
                "key": overcoil_runtime::base64::encode_url(&[7; 32]),
            }),
            None,
        )
        .await;
    assert!(begun.ok, "{:?}", begun.error);
    let begun = begun.result.unwrap();
    assert_eq!(begun["state"], "awaiting_person");
    assert_eq!(
        begun["proposed_capabilities"],
        json!([
            "catalogue.read",
            "runs.request",
            "runs.observe_own",
            "keys.record"
        ])
    );
    let pending = app
        .call("client.pending", json!({}), None)
        .await
        .result
        .unwrap();
    assert_eq!(pending["enrollments"][0]["kind"], "stream_deck");
    running.stop().await;
}

/// Once the person asks for approval of commands on a button, a key record judges the command it
/// names (`spec/policy/flows.md`, a flow without approval): a flow whose child a key names needs
/// no approval itself and is refused for that child, which waits for its own; and once a key
/// names the flow, the flow needs approval too.
#[tokio::test]
async fn a_key_record_judges_a_flow_and_its_children_apart() {
    use crate::flows::helpers::{child_id, flow, step};
    use support::variant;

    const FLOW: &str = "ac6d5b7f-2a8e-4d4f-b1b2-6e7f8091a6d1";
    const SAY: &str = "0611";
    const ECHO: &str = "0612";
    const PRINTF: &str = "[\"/usr/bin/printf\", \"%s\", {\"param\": \"word\"}]";

    let temp = Temp::new();
    let mut store = temp.open_store();
    temp.register_root(&mut store);
    enroll_deck(&mut store);
    crate::without_approval::helpers::ask_for_access(&mut store);
    drop(store);
    temp.write_command("say", &variant(SAY, "say", PRINTF));
    temp.write_command("echo", &variant(ECHO, "echo", PRINTF));
    let block = format!(
        "steps:\n{}{}result: [second]\n",
        step("first", ECHO, "hi", "stop"),
        step("second", SAY, "{input: word}", "stop"),
    );
    temp.write_command("flow", &flow(FLOW, "keyed-steps", 60, &block));
    let running = serving(&temp).await;
    let mut deck = deck_client(&running).await;
    let mut client = local(&temp, &running).await;
    let run = |name: &str| json!({"command": name, "inputs": {"word": "hi"}, "expected_schema_digest": null});

    assert!(record(&mut deck, &child_id(ECHO)).await.ok);
    assert_eq!(
        entry(&mut client, "echo").await["needs_approval"],
        json!(true)
    );
    assert_eq!(
        entry(&mut client, "keyed-steps").await["needs_approval"],
        json!(false),
        "a key on a child leaves the flow without approval"
    );
    let refused = client
        .call("run.request", run("keyed-steps"), Some("kf-1"))
        .await
        .error
        .expect("refused for its child");
    assert_eq!(refused.code, "not_approved");
    assert!(refused.message.contains("echo"), "{}", refused.message);
    let alone = client.call("run.request", run("echo"), Some("kf-2")).await;
    assert_eq!(
        alone.error.map(|error| error.code).as_deref(),
        Some("not_approved"),
        "the child a key names needs approval on its own"
    );

    assert!(record(&mut deck, FLOW).await.ok);
    assert_eq!(
        entry(&mut client, "keyed-steps").await["needs_approval"],
        json!(true)
    );
    let keyed = client
        .call("run.request", run("keyed-steps"), Some("kf-3"))
        .await;
    assert_eq!(
        keyed.error.map(|error| error.code).as_deref(),
        Some("not_approved"),
        "a flow a key names needs approval"
    );
    running.stop().await;
}
