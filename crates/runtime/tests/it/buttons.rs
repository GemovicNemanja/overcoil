//! The buttons a command's file lists, over the real socket (`spec/policy/approval.md`, buttons;
//! `spec/protocol/principals.md`, capabilities): the admission records the file's buttons, a
//! button the admission doesn't record refuses every run with `button_not_approved` until an
//! approval records it, taking one away keeps the approval, and a Raycast client sees and runs
//! only the commands whose file lists `raycast`, checked again at the dispatch boundary.

#![cfg(debug_assertions)]

use crate::support;

use std::fs;

use overcoil_protocol::capabilities;
use overcoil_protocol::credential::Credential;
use overcoil_protocol::envelope::Response;
use overcoil_protocol::ops::ClientKind;
use overcoil_runtime::gates::RUNNING_LIMIT;
use overcoil_runtime::serve::Running;
use overcoil_store::open::Store;
use overcoil_store::policy::{ClientEnrollment, Payload, Policy};
use overcoil_store::runs::PrincipalRow;
use serde_json::{Map, Value, json};
use support::{Client, NOW_MS, Temp, base_command, outlasting, start_runtime, variant};

#[cfg(test)]
mod helpers {
    use super::*;

    pub const COMMAND_ID: &str = "4b3a2c1d-0e9f-4a8b-9c7d-6e5f4a3b2c1d";
    pub const RAYCAST: &str = "prn_01j8x3n1b3c5d7e9f1g3h5j7r1";
    pub const RAYCAST_KEY: [u8; 32] = [41; 32];

    /// A command file's bytes with `buttons` written after its `timeout_seconds`.
    pub fn on_buttons(bytes: Vec<u8>, buttons: &str) -> Vec<u8> {
        let text = String::from_utf8(bytes).unwrap();
        let start = text.find("\ntimeout_seconds: ").unwrap() + 1;
        let end = start + text[start..].find('\n').unwrap() + 1;
        format!("{}buttons: {buttons}\n{}", &text[..end], &text[end..]).into_bytes()
    }

    /// Replaces the file at `name` in one step, so a reader never meets it half written.
    pub fn replace(temp: &Temp, name: &str, bytes: &[u8]) {
        let edited = temp.root.join(format!("{name}.md.edited"));
        fs::write(&edited, bytes).unwrap();
        fs::rename(&edited, temp.root.join(format!("{name}.md"))).unwrap();
    }

    /// Enrolls the Raycast client with the set its kind is proposed.
    pub fn enroll_raycast(store: &mut Store) {
        store
            .ensure_principal(&PrincipalRow {
                principal_id: RAYCAST.to_owned(),
                name: "raycast".to_owned(),
                kind: ClientKind::Raycast,
                display_name: "Raycast".to_owned(),
                client_version: "test".to_owned(),
                claimed_info_json: "{}".to_owned(),
                key: RAYCAST_KEY,
                created_at: NOW_MS,
            })
            .unwrap();
        store
            .append(
                Payload::ClientEnrollment(ClientEnrollment {
                    capabilities: capabilities::proposed(ClientKind::Raycast).unwrap(),
                    client_kind: ClientKind::Raycast,
                    enrollment_id: enrollment(),
                    name: "raycast".to_owned(),
                    principal_id: RAYCAST.to_owned(),
                    writable_roots: Vec::new(),
                }),
                NOW_MS,
            )
            .unwrap();
    }

    fn enrollment() -> String {
        format!("enr_{}", &RAYCAST[4..])
    }

    /// A session of the Raycast client, authenticated.
    pub async fn raycast(running: &Running) -> Client {
        let mut client = Client::connect(&running.protocol_socket()).await;
        let credential = Credential {
            overcoil_credential: 1,
            principal_id: RAYCAST.to_owned(),
            name: "raycast".to_owned(),
            key: overcoil_runtime::base64::encode_url(&RAYCAST_KEY),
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

    pub async fn app(running: &Running) -> Client {
        let mut app = Client::connect(&running.approval_socket()).await;
        assert!(app.hello().await.ok);
        app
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

    pub async fn show(client: &mut Client, command: &str) -> Response {
        client
            .call("command.show", json!({"command": command}), None)
            .await
    }

    /// The code and the details' `reason` of a refusal.
    pub fn refusal(response: &Response) -> (String, Option<String>) {
        let error = response.error.as_ref().expect("a refusal");
        (
            error.code.clone(),
            error
                .details
                .get("reason")
                .and_then(Value::as_str)
                .map(str::to_owned),
        )
    }

    /// Approves the command's current file as the app does after the person's one tap, under
    /// its `automatic` run setting.
    pub async fn approve(app: &mut Client, command: &str) -> Map<String, Value> {
        let shown = show(app, command).await.result.unwrap();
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
        admitted.result.unwrap()
    }

    /// The `buttons` of the latest admission record of `command_id`, null when it has none.
    pub fn recorded_buttons(temp: &Temp, command_id: &str) -> Value {
        let db =
            rusqlite::Connection::open(temp.support.join("store").join("overcoil.db")).unwrap();
        let record: String = db
            .query_row(
                "SELECT record_json FROM policy_records
                 WHERE kind = 'admission'
                   AND json_extract(record_json, '$.payload.command_id') = ?1
                 ORDER BY seq DESC LIMIT 1",
                [command_id],
                |row| row.get(0),
            )
            .unwrap();
        let record: Value = serde_json::from_str(&record).unwrap();
        record["payload"]
            .get("buttons")
            .cloned()
            .unwrap_or(Value::Null)
    }

    /// The number of runs that got past their boundary.
    pub fn dispatched(temp: &Temp) -> i64 {
        let db =
            rusqlite::Connection::open(temp.support.join("store").join("overcoil.db")).unwrap();
        db.query_row(
            "SELECT COUNT(*) FROM runs WHERE state NOT IN ('rejected', 'cancelled')",
            [],
            |row| row.get(0),
        )
        .unwrap()
    }
}

use helpers::*;

/// `ARCHITECTURE.md` §10.2: a button added to a command's file never runs under an approval that doesn't
/// record it, and taking one away keeps the approval.
#[tokio::test]
async fn a_button_needs_an_approval_that_records_it_and_taking_one_away_keeps_it() {
    let temp = Temp::new();
    let approved = base_command();
    temp.write_command("base", &approved);
    {
        let mut store = temp.open_store();
        temp.register_root(&mut store);
        temp.admit(
            &mut store,
            "base.md",
            &approved,
            Policy::AllowScoped,
            Some(overcoil_store::invocation::Scope::AnyValid),
        );
    }
    // An agent adds a button: the executable digest stays, so this is the approved version,
    // but its admission records no button.
    let both = on_buttons(approved.clone(), "[stream_deck, raycast]");
    assert_eq!(
        overcoil_format::parse_document(&both)
            .document
            .unwrap()
            .executable_digest(),
        overcoil_format::parse_document(&approved)
            .document
            .unwrap()
            .executable_digest(),
        "buttons are outside the executable digest"
    );
    temp.write_command("base", &both);
    let running = start_runtime(&temp).await;
    let mut cli = local(&temp, &running).await;
    let refused = request(&mut cli, "base-command", "before").await;
    assert_eq!(
        refusal(&refused),
        (
            "not_approved".to_owned(),
            Some("button_not_approved".to_owned())
        )
    );
    assert_eq!(dispatched(&temp), 0, "nothing ran under the old approval");
    let mut app = app(&running).await;
    let shown = show(&mut app, COMMAND_ID).await.result.unwrap();
    assert_eq!(shown["review_state"], "needs_review");
    assert_eq!(shown["buttons"], json!(["raycast", "stream_deck"]));

    // The version's one tap records every button the file lists, in their order.
    let admitted = approve(&mut app, COMMAND_ID).await;
    assert_eq!(admitted["generation"], 2);
    assert_eq!(
        recorded_buttons(&temp, COMMAND_ID),
        json!(["raycast", "stream_deck"])
    );
    let shown = show(&mut app, COMMAND_ID).await.result.unwrap();
    assert_eq!(shown["review_state"], "approved");
    let ran = request(&mut cli, "base-command", "after").await;
    assert!(ran.ok, "{:?}", ran.error);
    let run_id = ran.result.unwrap()["run_id"].as_str().unwrap().to_owned();
    assert_eq!(cli.wait_for_run(&run_id).await["state"], "succeeded");
    running.stop().await;

    // Taking a button away, then both, leaves the approval covering the file.
    for (step, bytes) in [
        ("one", on_buttons(approved.clone(), "[raycast]")),
        ("none", approved.clone()),
    ] {
        replace(&temp, "base", &bytes);
        let running = start_runtime(&temp).await;
        let mut cli = local(&temp, &running).await;
        let shown = show(&mut cli, "base-command").await.result.unwrap();
        assert_eq!(shown["review_state"], "approved", "{step}");
        let ran = request(&mut cli, "base-command", step).await;
        assert!(ran.ok, "{step}: {:?}", ran.error);
        let run_id = ran.result.unwrap()["run_id"].as_str().unwrap().to_owned();
        assert_eq!(cli.wait_for_run(&run_id).await["state"], "succeeded");
        running.stop().await;
    }

    // Adding back a button the approval in force doesn't record refuses again: the approval of
    // generation 2 recorded both, so `stream_deck` alone is covered and nothing new is asked.
    replace(&temp, "base", &on_buttons(approved, "[stream_deck]"));
    let running = start_runtime(&temp).await;
    let mut cli = local(&temp, &running).await;
    let ran = request(&mut cli, "base-command", "again").await;
    assert!(ran.ok, "{:?}", ran.error);
    running.stop().await;
}

/// An approval recorded before the member records no button, so a file that lists one is
/// refused from every surface, the app's own requests included.
#[tokio::test]
async fn an_approval_from_before_the_member_records_no_button() {
    let temp = Temp::new();
    let bytes = temp.write_command("base", &on_buttons(base_command(), "[raycast]"));
    {
        let mut store = temp.open_store();
        temp.register_root(&mut store);
        temp.admit(
            &mut store,
            "base.md",
            &bytes,
            Policy::AllowScoped,
            Some(overcoil_store::invocation::Scope::AnyValid),
        );
    }
    assert_eq!(
        recorded_buttons(&temp, COMMAND_ID),
        Value::Null,
        "the record carries no member"
    );
    let running = start_runtime(&temp).await;
    let mut app = app(&running).await;
    let refused = request(&mut app, COMMAND_ID, "from-the-app").await;
    assert_eq!(
        refusal(&refused),
        (
            "not_approved".to_owned(),
            Some("button_not_approved".to_owned())
        )
    );
    let previewed = app
        .call(
            "run.preview",
            json!({"command": COMMAND_ID, "inputs": {}, "expected_schema_digest": null}),
            None,
        )
        .await;
    let gates = previewed.result.map(|result| result["gates"].clone());
    let admission = gates
        .as_ref()
        .and_then(|gates| gates.as_array())
        .and_then(|gates| gates.iter().find(|gate| gate["gate"] == "admission"))
        .cloned();
    assert_eq!(
        admission.map(|gate| (gate["status"].clone(), gate["details"]["reason"].clone())),
        Some((json!("fail"), json!("button_not_approved"))),
        "{gates:?}"
    );
    running.stop().await;
}

/// `ARCHITECTURE.md` §10.2: a Raycast client never sees or runs a command whose file doesn't list its
/// button. To it such a command doesn't exist, from the list, a reference, the schedules and
/// the history, and the other principals see every command as before.
#[tokio::test]
async fn a_raycast_client_reaches_only_the_commands_on_its_button() {
    let temp = Temp::new();
    let off = temp.write_command("base", &base_command());
    let on = temp.write_command(
        "pressed",
        &on_buttons(
            variant("0042", "pressed", "[\"/usr/bin/true\"]"),
            "[raycast]",
        ),
    );
    let deck = temp.write_command(
        "decked",
        &on_buttons(
            variant("0043", "decked", "[\"/usr/bin/true\"]"),
            "[stream_deck]",
        ),
    );
    {
        let mut store = temp.open_store();
        temp.register_root(&mut store);
        enroll_raycast(&mut store);
        for (path, bytes) in [("base.md", &off), ("pressed.md", &on), ("decked.md", &deck)] {
            temp.admit(
                &mut store,
                path,
                bytes,
                Policy::AllowScoped,
                Some(overcoil_store::invocation::Scope::AnyValid),
            );
        }
    }
    let running = start_runtime(&temp).await;
    let mut app = app(&running).await;
    // The approvals here record no button, so the person approves the two button commands
    // again, as an agent's `buttons` line asks.
    for command in [
        "4b3a2c1d-0e9f-4a8b-9c7d-6e5f4a3b0042",
        "4b3a2c1d-0e9f-4a8b-9c7d-6e5f4a3b0043",
    ] {
        approve(&mut app, command).await;
    }
    let mut cli = local(&temp, &running).await;
    let ran = request(&mut cli, "base-command", "cli-base").await;
    assert!(ran.ok, "the CLI reaches every command: {:?}", ran.error);
    let base_run = ran.result.unwrap()["run_id"].as_str().unwrap().to_owned();
    cli.wait_for_run(&base_run).await;

    let mut raycast = raycast(&running).await;
    let listed = raycast
        .call("command.list", json!({}), None)
        .await
        .result
        .unwrap();
    let names: Vec<&str> = listed["items"]
        .as_array()
        .unwrap()
        .iter()
        .map(|item| item["name"].as_str().unwrap())
        .collect();
    assert_eq!(
        names,
        ["pressed"],
        "only the command its file puts on Raycast"
    );
    let everyone = cli
        .call("command.list", json!({}), None)
        .await
        .result
        .unwrap();
    assert_eq!(everyone["items"].as_array().unwrap().len(), 3);

    for (index, command) in ["base-command", COMMAND_ID, "decked", "fixtures/base.md"]
        .into_iter()
        .enumerate()
    {
        let shown = show(&mut raycast, command).await;
        assert_eq!(refusal(&shown).0, "command_not_found", "{command}");
        let refused = request(&mut raycast, command, &format!("r-{index}")).await;
        assert_eq!(refusal(&refused).0, "command_not_found", "{command}");
        let source = raycast
            .call("command.source", json!({"command": command}), None)
            .await;
        assert_eq!(refusal(&source).0, "command_not_found", "{command}");
    }
    let history = raycast
        .call("history.list", json!({"command": "base-command"}), None)
        .await;
    assert_eq!(refusal(&history).0, "command_not_found");

    // The command on its button runs, and its run is the client's own to read.
    let pressed = request(&mut raycast, "pressed", "r-pressed").await;
    assert!(pressed.ok, "{:?}", pressed.error);
    let run_id = pressed.result.unwrap()["run_id"]
        .as_str()
        .unwrap()
        .to_owned();
    assert_eq!(raycast.wait_for_run(&run_id).await["state"], "succeeded");
    let history = raycast
        .call("history.list", json!({}), None)
        .await
        .result
        .unwrap();
    let commands: Vec<&str> = history["items"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|item| item["command_id"].as_str())
        .collect();
    assert_eq!(commands, ["4b3a2c1d-0e9f-4a8b-9c7d-6e5f4a3b0042"]);
    running.stop().await;
}

/// A command that runs until `release` exists, holding a running slot.
#[cfg(test)]
fn blocker(index: u64, release: &str) -> Vec<u8> {
    outlasting(variant(
        &format!("{:04}", 10 + index),
        &format!("blocker-{index}"),
        &format!(
            "[\"/bin/sh\", \"-c\", \"while [ ! -e \\\"$0\\\" ]; do /bin/sleep 0.05; done\", \"{release}\"]"
        ),
    ))
}

/// `ARCHITECTURE.md` §10.2: the caller gate reads the file again at the dispatch boundary, so a Raycast
/// run that waited while its command lost the button is refused, `command_not_found`, and nothing
/// spawns.
#[tokio::test]
async fn a_button_taken_away_while_a_raycast_run_waits_refuses_it_at_its_boundary() {
    let temp = Temp::new();
    let release = temp.root.join("release").to_string_lossy().into_owned();
    let pressed = temp.write_command("base", &on_buttons(base_command(), "[raycast]"));
    {
        let mut store = temp.open_store();
        temp.register_root(&mut store);
        enroll_raycast(&mut store);
        for index in 0..RUNNING_LIMIT {
            let bytes = temp.write_command(&format!("blocker-{index}"), &blocker(index, &release));
            temp.admit(
                &mut store,
                &format!("blocker-{index}.md"),
                &bytes,
                Policy::AllowScoped,
                Some(overcoil_store::invocation::Scope::AnyValid),
            );
        }
    }
    let running = start_runtime(&temp).await;
    let mut app = app(&running).await;
    approve(&mut app, COMMAND_ID).await;
    assert_eq!(recorded_buttons(&temp, COMMAND_ID), json!(["raycast"]));
    let mut cli = local(&temp, &running).await;
    let mut blockers = Vec::new();
    for index in 0..RUNNING_LIMIT {
        let started = request(&mut cli, &format!("blocker-{index}"), &format!("b-{index}"))
            .await
            .result
            .unwrap();
        blockers.push(started["run_id"].as_str().unwrap().to_owned());
    }
    for run_id in &blockers {
        cli.wait_until_running(run_id).await;
    }

    let mut raycast = raycast(&running).await;
    let waiting = request(&mut raycast, "base-command", "r-1")
        .await
        .result
        .unwrap();
    assert_eq!(waiting["state"], "queued");
    let run_id = waiting["run_id"].as_str().unwrap().to_owned();

    // The button goes; the approval still covers the file, so only the caller gate refuses.
    let text = String::from_utf8(pressed).unwrap();
    replace(
        &temp,
        "base",
        text.replace("buttons: [raycast]\n", "").as_bytes(),
    );
    fs::write(&release, b"").unwrap();
    for run_id in &blockers {
        assert_eq!(cli.wait_for_run(run_id).await["state"], "succeeded");
    }
    let refused = raycast.wait_for_run(&run_id).await;
    assert_eq!(refused["state"], "rejected", "{refused:?}");
    assert_eq!(refused["rejection"]["code"], "command_not_found");
    assert_eq!(refused["process_outcome"], Value::Null, "nothing spawned");
    running.stop().await;

    // Once the catalogue holds the file as it is, the command doesn't exist to the client, nor do
    // its entries in the history; the run it requested stays its own to read.
    let running = start_runtime(&temp).await;
    let mut raycast = helpers::raycast(&running).await;
    let history = raycast
        .call("history.list", json!({}), None)
        .await
        .result
        .unwrap();
    assert_eq!(history["items"], json!([]), "{history:?}");
    let status = raycast
        .call("run.status", json!({"run_id": run_id}), None)
        .await;
    assert!(status.ok, "{:?}", status.error);
    let listed = raycast
        .call("command.list", json!({}), None)
        .await
        .result
        .unwrap();
    assert_eq!(listed["items"], json!([]));
    running.stop().await;
}
