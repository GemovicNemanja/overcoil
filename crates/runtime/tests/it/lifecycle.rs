//! A command's lifecycle over the real sockets: the person disables and enables a command,
//! revokes its approval, archives it into a tombstone and restores it, each on the approval
//! endpoint with no presence, and every surface then refuses or runs it the same way. The
//! `archive` and `restore` points of `spec/storage/crash-points.json` are walked through
//! `lifecycle::archive_file` and `lifecycle::restore_file`, with a restart after each.

#![cfg(debug_assertions)]

use crate::support;

use std::fs;
use std::sync::Mutex;

use overcoil_catalogue::Root;
use overcoil_fixtures::spec_json;
use overcoil_format::full_file_revision;
use overcoil_protocol::envelope::Response;
use overcoil_runtime::lifecycle::{
    self, ArchiveBy, ArchivePlan, ArchivePoint, RestorePlan, RestorePoint, Stopped,
};
use overcoil_runtime::serve::Running;
use overcoil_runtime::writes::{Removal, Target};
use overcoil_store::catalogue::{CatalogueRow, NewRevision, RevisionOrigin};
use overcoil_store::policy::{Payload, Policy, RevocationSubject};
use overcoil_store::tombstones::{Archive, Tombstone};
use serde_json::{Map, Value, json};
use support::{Client, Temp, base_command, exact_word, start_runtime, variant};

#[cfg(test)]
mod helpers {
    use super::*;

    pub const BASE_ID: &str = "4b3a2c1d-0e9f-4a8b-9c7d-6e5f4a3b2c1d";
    pub const OTHER_ID: &str = "4b3a2c1d-0e9f-4a8b-9c7d-6e5f4a3b0202";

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

    pub fn error_of(response: &Response) -> (&str, Option<&str>, &Map<String, Value>) {
        let error = response.error.as_ref().expect("an error response");
        (error.code.as_str(), error.field.as_deref(), &error.details)
    }

    pub fn ok(response: Response) -> Map<String, Value> {
        assert!(response.ok, "{:?}", response.error);
        response.result.unwrap()
    }

    pub fn records(temp: &Temp) -> Vec<Payload> {
        temp.open_store()
            .records()
            .unwrap()
            .into_iter()
            .map(|record| record.payload)
            .collect()
    }

    /// A world with the base command in the root, registered, and admitted with the policy.
    pub fn world(policy: Policy) -> Temp {
        let temp = Temp::new();
        let bytes = temp.write_command("base", &base_command());
        let mut store = temp.open_store();
        temp.register_root(&mut store);
        let scope = (policy == Policy::AllowScoped).then(|| exact_word("hello"));
        temp.admit(&mut store, "base.md", &bytes, policy, scope);
        temp
    }

    pub async fn request(client: &mut Client, word: &str, request_id: &str) -> Response {
        client
            .call(
                "run.request",
                json!({"command": "base-command", "inputs": {"word": word}, "expected_schema_digest": null}),
                Some(request_id),
            )
            .await
    }

    pub async fn show(client: &mut Client, command: &str) -> Map<String, Value> {
        ok(client
            .call("command.show", json!({"command": command}), None)
            .await)
    }

    /// The preview's forecast for one gate: its status and code.
    pub async fn forecast(client: &mut Client, gate: &str) -> (String, Value) {
        let previewed = ok(client
            .call(
                "run.preview",
                json!({"command": "base-command", "inputs": {"word": "hello"}, "expected_schema_digest": null}),
                None,
            )
            .await);
        let found = previewed["gates"]
            .as_array()
            .unwrap()
            .iter()
            .find(|g| g["gate"] == gate)
            .unwrap()
            .clone();
        (
            found["status"].as_str().unwrap().to_owned(),
            found["code"].clone(),
        )
    }

    /// Disables a command, or enables it as the app does after the person's Touch ID: the
    /// challenge for the decision, then the decision with the assertion it binds. Disabling
    /// carries none.
    pub async fn disable(app: &mut Client, command_id: &str, disabled: bool) -> Response {
        let decision = json!({"command_id": command_id, "disabled": disabled});
        let presence = if disabled {
            Value::Null
        } else {
            let issued = app
                .call(
                    "decision.challenge",
                    json!({"disable_command": decision}),
                    None,
                )
                .await;
            let Some(result) = issued.result.as_ref() else {
                return issued;
            };
            support::answering(&result["challenge"])
        };
        app.call(
            "decision.disable_command",
            json!({"command_id": command_id, "disabled": disabled, "presence": presence}),
            None,
        )
        .await
    }

    pub async fn archive(app: &mut Client, command_id: &str, revision: &str) -> Response {
        app.call(
            "decision.archive_command",
            json!({"command_id": command_id, "full_file_revision": revision}),
            None,
        )
        .await
    }

    /// Restores an archived command as the app does after the person's Touch ID: the challenge,
    /// which runs every check of the restore but presence, then the restore with the assertion
    /// it binds.
    pub async fn restore(app: &mut Client, command_id: &str) -> Response {
        let issued = app
            .call(
                "decision.challenge",
                json!({"restore_command": {"command_id": command_id}}),
                None,
            )
            .await;
        let Some(result) = issued.result.as_ref() else {
            return issued;
        };
        let presence = support::answering(&result["challenge"]);
        app.call(
            "decision.restore_command",
            json!({"command_id": command_id, "presence": presence}),
            None,
        )
        .await
    }

    pub fn root(temp: &Temp) -> Root {
        Root {
            root_id: temp.root_id.clone(),
            name: "fixtures".to_owned(),
            path: temp.root.clone(),
        }
    }

    /// The archive of the base command's file as the runtime would build it.
    pub fn archive_plan(temp: &Temp, bytes: &[u8], at: i64) -> ArchivePlan {
        let revision = full_file_revision(bytes);
        ArchivePlan {
            target: Target {
                root: root(temp),
                path: "base.md".to_owned(),
                reach: overcoil_engine::locations::Reach::Everywhere,
            },
            archive: Archive {
                revision: NewRevision {
                    command_id: BASE_ID.to_owned(),
                    full_file_revision: revision.clone(),
                    origin: RevisionOrigin::External,
                    written_by: None,
                    first_observed_at: at,
                    source: bytes.to_vec(),
                },
                tombstone: Tombstone {
                    command_id: BASE_ID.to_owned(),
                    archived_at: at,
                    root_id: temp.root_id.clone(),
                    path: "base.md".to_owned(),
                    full_file_revision: revision,
                    archived_by: None,
                    restored_at: None,
                },
            },
            by: ArchiveBy::Person,
            now_ms: at,
        }
    }

    pub fn restore_plan(temp: &Temp, bytes: &[u8], archived_at: i64, at: i64) -> RestorePlan {
        RestorePlan {
            target: Target {
                root: root(temp),
                path: "base.md".to_owned(),
                reach: overcoil_engine::locations::Reach::Everywhere,
            },
            bytes: bytes.to_vec(),
            command_id: BASE_ID.to_owned(),
            archived_at,
            challenge: None,
            row: CatalogueRow {
                root_id: temp.root_id.clone(),
                path: "base.md".to_owned(),
                command_id: Some(BASE_ID.to_owned()),
                name: Some("base-command".to_owned()),
                catalogue_state: overcoil_protocol::ops::CatalogueState::Valid,
                full_file_revision: Some(full_file_revision(bytes)),
                executable_digest: None,
                schema_digest: None,
                title: None,
                risk: None,
                tags_json: "[]".to_owned(),
                diagnostics_json: "[]".to_owned(),
                file_device: None,
                file_inode: None,
                file_size: None,
                observed_at: at,
            },
            now_ms: at,
        }
    }

    pub fn points(transaction: &str) -> Vec<String> {
        spec_json("storage/crash-points.json").unwrap()["points"]
            .as_array()
            .unwrap()
            .iter()
            .filter(|point| point["transaction"] == transaction)
            .map(|point| point["point"].as_str().unwrap().to_owned())
            .collect()
    }
}

use helpers::*;

#[tokio::test]
async fn a_disabled_command_is_refused_everywhere_until_it_is_enabled_again() {
    let temp = world(Policy::AllowScoped);
    let running = start_runtime(&temp).await;
    let mut app = app_client(&running).await;
    let mut cli = local(&temp, &running).await;
    let before = records(&temp).len();

    // An ID no catalogue entry names appends nothing.
    let unknown = disable(&mut app, OTHER_ID, true).await;
    assert_eq!(error_of(&unknown).0, "command_not_found");
    assert_eq!(error_of(&unknown).1, Some("/params/command_id"));
    assert_eq!(records(&temp).len(), before);

    let disabled = ok(disable(&mut app, BASE_ID, true).await);
    assert_eq!(disabled["command_id"], BASE_ID);
    assert_eq!(disabled["disabled"], true);
    assert_eq!(disabled["seq"], json!(before as u64 + 1));
    let Some(Payload::CommandDisable(record)) = records(&temp).last().cloned() else {
        panic!("a command_disable was appended");
    };
    assert!(record.disabled);

    // Every surface refuses it with the same code, and the approval is kept.
    for (client, id) in [(&mut cli, "cli-1"), (&mut app, "app-1")] {
        let refused = request(client, "hello", id).await;
        let (code, _, details) = error_of(&refused);
        assert_eq!(code, "command_disabled");
        assert_eq!(details["by"], "person");
        assert_eq!(
            forecast(client, "enabled").await,
            ("fail".to_owned(), json!("command_disabled"))
        );
        let shown = show(client, "base-command").await;
        assert_eq!(shown["disabled"], true);
        assert_eq!(shown["review_state"], "approved");
    }

    // Enabling needs no new approval: the scope lets the run through.
    let enabled = ok(disable(&mut app, BASE_ID, false).await);
    assert_eq!(enabled["disabled"], false);
    let requested = ok(request(&mut cli, "hello", "cli-2").await);
    let run = cli
        .wait_for_run(requested["run_id"].as_str().unwrap())
        .await;
    assert_eq!(run["state"], "succeeded");
    assert_eq!(forecast(&mut cli, "enabled").await.0, "pass");
    assert_eq!(records(&temp).len(), before + 2);
    running.stop().await;
}

#[tokio::test]
async fn a_revoked_approval_ends_waiting_runs_and_only_a_new_admission_brings_it_back() {
    let temp = world(Policy::Confirm);
    let running = start_runtime(&temp).await;
    let mut app = app_client(&running).await;
    let mut cli = local(&temp, &running).await;

    let waiting = ok(request(&mut cli, "hello", "cli-1").await);
    let waiting_id = waiting["run_id"].as_str().unwrap().to_owned();
    assert_eq!(waiting["state"], "awaiting_confirmation");

    let revoked = ok(app
        .call(
            "decision.revoke_admission",
            json!({"command_id": BASE_ID}),
            None,
        )
        .await);
    assert_eq!(revoked["generation"], 1);
    let Some(Payload::Revocation(record)) = records(&temp).last().cloned() else {
        panic!("a revocation was appended");
    };
    assert_eq!(record.subject, RevocationSubject::Admission);
    assert_eq!(record.command_id.as_deref(), Some(BASE_ID));
    assert_eq!(record.generation, Some(1));

    // The waiting run ended with the decision, before anything could dispatch it.
    let run = cli.wait_for_run(&waiting_id).await;
    assert_eq!(run["state"], "rejected");
    assert_eq!(run["rejection"]["code"], "confirmation_expired");

    for (client, id) in [(&mut cli, "cli-2"), (&mut app, "app-1")] {
        let refused = request(client, "hello", id).await;
        let (code, _, details) = error_of(&refused);
        assert_eq!(code, "not_approved");
        assert_eq!(details["reason"], "revoked");
        assert_eq!(
            show(client, "base-command").await["review_state"],
            "needs_review"
        );
    }

    // Nothing is left to revoke.
    let before = records(&temp).len();
    let again = app
        .call(
            "decision.revoke_admission",
            json!({"command_id": BASE_ID}),
            None,
        )
        .await;
    assert_eq!(error_of(&again).0, "not_found");
    assert_eq!(error_of(&again).2["resource"], "admission");
    let never = app
        .call(
            "decision.revoke_admission",
            json!({"command_id": OTHER_ID}),
            None,
        )
        .await;
    assert_eq!(error_of(&never).2["resource"], "admission");
    assert_eq!(records(&temp).len(), before);

    // A new admission is the next generation, and runs again. It records the file's run
    // setting, `automatic` for this low-risk command, so the run asks for no confirmation.
    let shown = show(&mut app, "base-command").await;
    let admitted = ok(app
        .admit(json!({"decision": {
            "command_id": BASE_ID,
            "executable_digest": shown["executable_digest"],
            "schema_digest": shown["schema_digest"],
            "policy": "allow_scoped",
            "scope": {"kind": "any_valid"},
            "target": null,
            "profiles": [],
            "secret_grants": [],
        }}))
        .await);
    assert_eq!(admitted["generation"], 2);
    let requested = ok(request(&mut cli, "hello", "cli-3").await);
    let run_id = requested["run_id"].as_str().unwrap().to_owned();
    assert_eq!(cli.wait_for_run(&run_id).await["state"], "succeeded");
    running.stop().await;
}

#[tokio::test]
async fn an_archived_command_leaves_its_folder_and_comes_back_unapproved() {
    let temp = world(Policy::Confirm);
    let other = temp.write_command(
        "other",
        &variant("0202", "other-command", "[\"/usr/bin/true\"]"),
    );
    let base = base_command();
    let revision = full_file_revision(&base);
    let running = start_runtime(&temp).await;
    let mut app = app_client(&running).await;
    let mut cli = local(&temp, &running).await;
    ok(disable(&mut app, BASE_ID, true).await);
    ok(disable(&mut app, BASE_ID, false).await);
    let before = records(&temp).len();

    // Refusals change nothing: an unknown command, a malformed or stale revision.
    let unknown = archive(&mut app, "4b3a2c1d-0e9f-4a8b-9c7d-6e5f4a3b9999", &revision).await;
    assert_eq!(error_of(&unknown).0, "command_not_found");
    let malformed = archive(&mut app, BASE_ID, "not a revision").await;
    assert_eq!(error_of(&malformed).0, "invalid_params");
    assert_eq!(error_of(&malformed).1, Some("/params/full_file_revision"));
    let stale = archive(&mut app, BASE_ID, &full_file_revision(b"older")).await;
    let (code, field, details) = error_of(&stale);
    assert_eq!(code, "revision_conflict");
    assert_eq!(field, Some("/params/full_file_revision"));
    assert_eq!(details["current_revision"], revision.as_str());
    assert_eq!(records(&temp).len(), before);
    assert!(temp.root.join("base.md").exists());

    // A run waiting for the person ends with the archive.
    let waiting = ok(request(&mut cli, "hello", "cli-1").await);
    let waiting_id = waiting["run_id"].as_str().unwrap().to_owned();

    let archived = ok(archive(&mut app, BASE_ID, &revision).await);
    assert_eq!(archived["review_state"], "archived");
    assert_eq!(archived["full_file_revision"], revision.as_str());
    assert_eq!(archived["seq"], json!(before as u64 + 1));
    assert!(!temp.root.join("base.md").exists());
    let Some(Payload::Revocation(revocation)) = records(&temp).last().cloned() else {
        panic!("the archive revoked the approval in force");
    };
    assert_eq!(revocation.generation, Some(1));
    assert_eq!(cli.wait_for_run(&waiting_id).await["state"], "rejected");

    // Listed as archived and missing, with when its tombstone was made, runnable from no
    // surface, archived only once.
    let shown = show(&mut cli, BASE_ID).await;
    assert_eq!(shown["review_state"], "archived");
    assert_eq!(shown["catalogue_state"], "missing");
    assert_eq!(shown["archived_at"], archived["archived_at"]);
    assert!(shown["archived_at"].is_string(), "{shown:?}");
    let listed = ok(cli
        .call("command.list", json!({"review_states": ["archived"]}), None)
        .await);
    assert_eq!(listed["items"].as_array().unwrap().len(), 1);
    assert_eq!(listed["items"][0]["archived_at"], archived["archived_at"]);
    // Without the filter an archived command is listed only when `archived` asks for it.
    let ids = |listed: &serde_json::Map<String, Value>| -> Vec<String> {
        listed["items"]
            .as_array()
            .unwrap()
            .iter()
            .map(|item| item["id"].as_str().unwrap_or_default().to_owned())
            .collect()
    };
    let by_default = ok(cli.call("command.list", json!({}), None).await);
    assert!(
        !ids(&by_default).contains(&BASE_ID.to_owned()),
        "{by_default:?}"
    );
    let asked = ok(cli
        .call("command.list", json!({"archived": true}), None)
        .await);
    assert!(ids(&asked).contains(&BASE_ID.to_owned()), "{asked:?}");
    // Availability comes before the inputs, which an archived command has no declarations for.
    cli.refuses_unavailable(BASE_ID, "missing", "cli-archived")
        .await;
    app.refuses_unavailable(BASE_ID, "missing", "app-archived")
        .await;
    let twice = archive(&mut app, BASE_ID, &revision).await;
    assert_eq!(error_of(&twice).0, "command_unavailable");
    assert_eq!(error_of(&twice).2["reason"], "missing");

    // A restart keeps it archived.
    running.stop().await;
    let running = start_runtime(&temp).await;
    let mut app = app_client(&running).await;
    let mut cli = local(&temp, &running).await;
    assert_eq!(show(&mut cli, BASE_ID).await["review_state"], "archived");

    // Restored byte for byte, and not approved: a restored file never brings an approval back.
    let restored = ok(restore(&mut app, BASE_ID).await);
    assert_eq!(restored["review_state"], "needs_review");
    assert_eq!(show(&mut cli, BASE_ID).await["archived_at"], Value::Null);
    assert_eq!(
        restored["source"],
        json!({"root": "fixtures", "path": "base.md"})
    );
    assert_eq!(restored["full_file_revision"], revision.as_str());
    assert_eq!(fs::read(temp.root.join("base.md")).unwrap(), base);
    for (client, id) in [(&mut cli, "cli-3"), (&mut app, "app-2")] {
        let refused = request(client, "hello", id).await;
        assert_eq!(error_of(&refused).0, "not_approved");
        assert_eq!(error_of(&refused).2["reason"], "revoked");
        assert_eq!(
            forecast(client, "admission").await,
            ("fail".to_owned(), json!("not_approved"))
        );
    }
    let again = restore(&mut app, BASE_ID).await;
    assert_eq!(error_of(&again).0, "not_found");
    assert_eq!(error_of(&again).2["resource"], "archive");

    // An unapproved command appends nothing and comes back proposed.
    let before = records(&temp).len();
    let other_revision = full_file_revision(&other);
    let archived = ok(archive(&mut app, OTHER_ID, &other_revision).await);
    assert_eq!(archived["seq"], Value::Null);
    assert_eq!(records(&temp).len(), before);
    assert_eq!(
        ok(restore(&mut app, OTHER_ID).await)["review_state"],
        "proposed"
    );
    running.stop().await;
}

#[tokio::test]
async fn a_restore_writes_nothing_over_another_file_and_keeps_a_disable() {
    let temp = world(Policy::Confirm);
    let base = base_command();
    let revision = full_file_revision(&base);
    let running = start_runtime(&temp).await;
    let mut app = app_client(&running).await;
    ok(disable(&mut app, BASE_ID, true).await);
    ok(archive(&mut app, BASE_ID, &revision).await);

    // Another file took the path meanwhile.
    let squatter = variant("0303", "squatter", "[\"/usr/bin/true\"]");
    fs::write(temp.root.join("base.md"), &squatter).unwrap();
    let refused = restore(&mut app, BASE_ID).await;
    let (code, _, details) = error_of(&refused);
    assert_eq!(code, "already_exists");
    assert_eq!(details["revision"], full_file_revision(&squatter).as_str());
    assert_eq!(fs::read(temp.root.join("base.md")).unwrap(), squatter);

    // Another command took the name.
    fs::remove_file(temp.root.join("base.md")).unwrap();
    running.stop().await;
    let namesake = variant("0404", "base-command", "[\"/usr/bin/true\"]");
    fs::write(temp.root.join("namesake.md"), &namesake).unwrap();
    let running = start_runtime(&temp).await;
    let mut app = app_client(&running).await;
    let refused = restore(&mut app, BASE_ID).await;
    assert_eq!(error_of(&refused).0, "already_exists");
    assert!(!temp.root.join("base.md").exists());

    // A copy of the file under its ID is back in the folder: nothing to restore.
    fs::remove_file(temp.root.join("namesake.md")).unwrap();
    fs::create_dir(temp.root.join("copies")).unwrap();
    fs::write(temp.root.join("copies").join("base.md"), &base).unwrap();
    running.stop().await;
    let running = start_runtime(&temp).await;
    let mut app = app_client(&running).await;
    let refused = restore(&mut app, BASE_ID).await;
    assert_eq!(error_of(&refused).0, "already_exists");
    assert_eq!(error_of(&refused).2["revision"], revision.as_str());

    // With the folder clear, the restore lands, and the person's disable still holds.
    fs::remove_dir_all(temp.root.join("copies")).unwrap();
    running.stop().await;
    let running = start_runtime(&temp).await;
    let mut app = app_client(&running).await;
    let mut cli = local(&temp, &running).await;
    ok(restore(&mut app, BASE_ID).await);
    assert_eq!(show(&mut cli, BASE_ID).await["disabled"], true);
    running.stop().await;
}

/// `decision.command_settings` appends a `command_settings` record that every surface reads back
/// as `allow_parallel_runs`; the run-limit effect is `tests/it/concurrency.rs`'s.
#[tokio::test]
async fn parallel_runs_are_recorded_in_the_chain_and_read_back_everywhere() {
    let temp = world(Policy::AllowScoped);
    let running = start_runtime(&temp).await;
    let mut app = app_client(&running).await;
    let mut cli = local(&temp, &running).await;
    let before = records(&temp).len();
    let settings =
        |allowed: bool, id: &str| json!({"command_id": id, "allow_parallel_runs": allowed});

    let unknown = app
        .call("decision.command_settings", settings(true, OTHER_ID), None)
        .await;
    assert_eq!(error_of(&unknown).0, "command_not_found");
    assert_eq!(error_of(&unknown).1, Some("/params/command_id"));
    assert_eq!(records(&temp).len(), before);
    assert_eq!(show(&mut cli, BASE_ID).await["allow_parallel_runs"], false);

    let allowed = ok(app
        .call("decision.command_settings", settings(true, BASE_ID), None)
        .await);
    assert_eq!(allowed["command_id"], BASE_ID);
    assert_eq!(allowed["allow_parallel_runs"], true);
    assert_eq!(allowed["seq"], json!(before as u64 + 1));
    let Some(Payload::CommandSettings(record)) = records(&temp).last().cloned() else {
        panic!("a command_settings record was appended");
    };
    assert!(record.allow_parallel_runs);
    for client in [&mut cli, &mut app] {
        let shown = show(client, BASE_ID).await;
        assert_eq!(shown["allow_parallel_runs"], true);
        assert_eq!(shown["review_state"], "approved", "no approval changes");
    }

    let single = ok(app
        .call("decision.command_settings", settings(false, BASE_ID), None)
        .await);
    assert_eq!(single["allow_parallel_runs"], false);
    assert_eq!(show(&mut cli, BASE_ID).await["allow_parallel_runs"], false);
    assert_eq!(records(&temp).len(), before + 2);
    running.stop().await;
}

/// A `finish_notification` record an earlier release appended is read back on every surface as
/// `notify_when_finished` and changes no approval, and no endpoint records a new one: which runs
/// notify is the settings file's, and what the helper posts is `tests/it/attention.rs`'s.
#[tokio::test]
async fn an_earlier_finish_notification_is_read_back_and_no_new_one_is_recorded() {
    let temp = world(Policy::AllowScoped);
    temp.open_store()
        .append(
            Payload::FinishNotification(overcoil_store::policy::FinishNotification {
                command_id: BASE_ID.to_owned(),
                notify: true,
            }),
            0,
        )
        .unwrap();
    let running = start_runtime(&temp).await;
    let mut app = app_client(&running).await;
    let mut cli = local(&temp, &running).await;
    let before = records(&temp).len();
    for client in [&mut cli, &mut app] {
        let shown = show(client, BASE_ID).await;
        assert_eq!(shown["notify_when_finished"], true);
        assert_eq!(shown["review_state"], "approved", "no approval changes");
    }
    for client in [&mut app, &mut cli] {
        let refused = client
            .call(
                "decision.finish_notification",
                json!({"command_id": BASE_ID, "notify": false}),
                None,
            )
            .await;
        assert_eq!(error_of(&refused).0, "unknown_operation");
    }
    assert_eq!(records(&temp).len(), before);
    assert_eq!(show(&mut cli, BASE_ID).await["notify_when_finished"], true);
    running.stop().await;
}

#[tokio::test]
async fn every_lifecycle_decision_is_refused_on_the_protocol_endpoint() {
    let temp = world(Policy::Confirm);
    let running = start_runtime(&temp).await;
    let mut cli = local(&temp, &running).await;
    let before = records(&temp).len();
    for (op, params) in [
        (
            "decision.disable_command",
            json!({"command_id": BASE_ID, "disabled": true, "presence": null}),
        ),
        (
            "decision.command_settings",
            json!({"command_id": BASE_ID, "allow_parallel_runs": true}),
        ),
        ("decision.revoke_admission", json!({"command_id": BASE_ID})),
        (
            "decision.archive_command",
            json!({"command_id": BASE_ID, "full_file_revision": full_file_revision(&base_command())}),
        ),
        (
            "decision.restore_command",
            json!({"command_id": BASE_ID, "presence": null}),
        ),
        (
            "decision.set_buttons",
            json!({"command_id": BASE_ID, "buttons": ["raycast"],
                   "expected_revision": full_file_revision(&base_command()), "presence": null}),
        ),
    ] {
        let refused = cli.call(op, params, None).await;
        assert_eq!(error_of(&refused).0, "approval_channel_required", "{op}");
    }
    assert_eq!(records(&temp).len(), before);
    assert!(temp.root.join("base.md").exists());
    running.stop().await;
}

/// The `archive` points of `spec/storage/crash-points.json`: the archive stops at the point as a
/// killed process would, the runtime starts again, and the test checks what the point says the
/// store `finds`, what the restart `settles` and that what it `holds` is true.
#[tokio::test]
async fn every_archive_crash_point_leaves_what_the_registry_says() {
    let known: Vec<String> = ArchivePoint::ALL
        .iter()
        .map(|p| p.as_str().to_owned())
        .collect();
    assert_eq!(points("archive"), known);
    let base = base_command();
    let revision = full_file_revision(&base);
    for point in ArchivePoint::ALL {
        let temp = world(Policy::Confirm);
        start_runtime(&temp).await.stop().await;
        let store = Mutex::new(temp.open_store());
        let stopped = lifecycle::archive_file(
            &store,
            &archive_plan(&temp, &base, support::NOW_MS + 1),
            &mut |_| {},
            &mut |at| at == point,
        );
        assert!(
            matches!(stopped, Err(Stopped::ArchiveCrashed(at)) if at == point),
            "{}",
            point.as_str()
        );
        // What the store finds.
        let store = store.into_inner().unwrap();
        let tombstone = store.latest_tombstone(BASE_ID).unwrap().unwrap();
        assert_eq!(tombstone.restored_at, None);
        assert!(matches!(
            store.records().unwrap().last().map(|r| &r.payload),
            Some(Payload::Revocation(_))
        ));
        drop(store);
        let present = temp.root.join("base.md").exists();
        assert_eq!(
            present,
            point == ArchivePoint::AfterCommit,
            "{}",
            point.as_str()
        );

        // What a restart settles, and what holds.
        let running = start_runtime(&temp).await;
        let mut app = app_client(&running).await;
        let mut cli = local(&temp, &running).await;
        match point {
            ArchivePoint::AfterCommit => {
                assert_eq!(
                    show(&mut cli, BASE_ID).await["review_state"],
                    "needs_review"
                );
                let refused = request(&mut cli, "hello", "cli-1").await;
                assert_eq!(error_of(&refused).0, "not_approved");
                let archived = ok(archive(&mut app, BASE_ID, &revision).await);
                assert_eq!(archived["review_state"], "archived");
                assert_eq!(archived["seq"], Value::Null);
                assert!(!temp.root.join("base.md").exists());
            }
            ArchivePoint::AfterRemoval => {
                assert_eq!(show(&mut cli, BASE_ID).await["review_state"], "archived");
                ok(restore(&mut app, BASE_ID).await);
                assert_eq!(fs::read(temp.root.join("base.md")).unwrap(), base);
            }
        }
        running.stop().await;
    }
}

/// The `restore` points of `spec/storage/crash-points.json`, walked as the archive's are.
#[tokio::test]
async fn every_restore_crash_point_leaves_what_the_registry_says() {
    let known: Vec<String> = RestorePoint::ALL
        .iter()
        .map(|p| p.as_str().to_owned())
        .collect();
    assert_eq!(points("restore"), known);
    let base = base_command();
    for point in RestorePoint::ALL {
        let temp = world(Policy::Confirm);
        start_runtime(&temp).await.stop().await;
        let archived_at = support::NOW_MS + 1;
        let store = Mutex::new(temp.open_store());
        let archived = lifecycle::archive_file(
            &store,
            &archive_plan(&temp, &base, archived_at),
            &mut |_| {},
            &mut |_| false,
        )
        .unwrap();
        assert_eq!(archived.removal, Removal::Removed);
        let stopped = lifecycle::restore_file(
            &store,
            &restore_plan(&temp, &base, archived_at, archived_at + 1),
            &mut |at| at == point,
        );
        assert!(
            matches!(stopped, Err(Stopped::RestoreCrashed(at)) if at == point),
            "{}",
            point.as_str()
        );
        let store = store.into_inner().unwrap();
        let tombstone = store.latest_tombstone(BASE_ID).unwrap().unwrap();
        assert_eq!(
            tombstone.restored_at.is_some(),
            point == RestorePoint::AfterCommit,
            "{}",
            point.as_str()
        );
        drop(store);
        assert_eq!(fs::read(temp.root.join("base.md")).unwrap(), base);

        let running = start_runtime(&temp).await;
        let mut app = app_client(&running).await;
        let mut cli = local(&temp, &running).await;
        assert_eq!(
            show(&mut cli, BASE_ID).await["review_state"],
            "needs_review"
        );
        let refused = request(&mut cli, "hello", "cli-1").await;
        assert_eq!(error_of(&refused).0, "not_approved");
        let again = restore(&mut app, BASE_ID).await;
        match point {
            RestorePoint::AfterLink => assert_eq!(error_of(&again).0, "already_exists"),
            RestorePoint::AfterCommit => {
                assert_eq!(error_of(&again).0, "not_found");
                assert_eq!(error_of(&again).2["resource"], "archive");
            }
        }
        running.stop().await;
    }
}

/// `proposal.archive`: a principal archives its own unapproved proposal through the same
/// tombstone, appending nothing; every other command is refused, and the person restores what
/// it archived.
#[tokio::test]
async fn a_principal_archives_only_its_own_unapproved_proposal() {
    let temp = world(Policy::Confirm);
    let fresh = String::from_utf8(base_command())
        .unwrap()
        .replace("id: \"4b3a2c1d-0e9f-4a8b-9c7d-6e5f4a3b2c1d\"\n", "")
        .replace("name: base-command", "name: fresh");
    let running = start_runtime(&temp).await;
    let mut cli = Client::connect(&running.protocol_socket()).await;
    let authenticated = ok(cli.authenticate(&temp.credential()).await);
    assert!(
        authenticated["operations"]
            .as_array()
            .unwrap()
            .iter()
            .any(|op| op == "proposal.archive")
    );
    let created = ok(cli
        .call(
            "proposal.create",
            json!({"root": "fixtures", "path": "fresh.md", "content": fresh}),
            Some("c-1"),
        )
        .await);
    let id = created["command"]["id"].as_str().unwrap().to_owned();
    let revision = created["command"]["full_file_revision"]
        .as_str()
        .unwrap()
        .to_owned();
    let archive_params = |expected: &str| json!({"command": id, "expected_revision": expected});

    // A command the principal didn't write, whatever its state, isn't its to archive.
    let base = full_file_revision(&base_command());
    let foreign = cli
        .call(
            "proposal.archive",
            json!({"command": BASE_ID, "expected_revision": base}),
            Some("a-0"),
        )
        .await;
    assert_eq!(error_of(&foreign).0, "not_archivable");
    assert_eq!(error_of(&foreign).2["reason"], "not_owner");

    // The app principal has no writable roots.
    let mut app = app_client(&running).await;
    let unwritable = app
        .call("proposal.archive", archive_params(&revision), Some("app-1"))
        .await;
    assert_eq!(error_of(&unwritable).0, "root_not_writable");

    // A stale revision is refused, records nothing and leaves the request ID unused.
    let before = records(&temp).len();
    let stale = cli
        .call(
            "proposal.archive",
            archive_params(&full_file_revision(b"older")),
            Some("a-1"),
        )
        .await;
    let (code, field, details) = error_of(&stale);
    assert_eq!(code, "revision_conflict");
    assert_eq!(field, Some("/params/expected_revision"));
    assert_eq!(details["current_revision"], revision.as_str());
    assert!(temp.root.join("fresh.md").exists());

    // Archived: the tombstone keeps the revision, nothing is appended, and a retry replays.
    let response = cli
        .call("proposal.archive", archive_params(&revision), Some("a-1"))
        .await;
    assert_eq!(response.deduplicated, Some(false));
    let archived = ok(response);
    assert_eq!(
        Value::Object(archived.clone()),
        json!({"command_id": id, "archived": true, "tombstone_revision": revision})
    );
    assert_eq!(records(&temp).len(), before);
    assert!(!temp.root.join("fresh.md").exists());
    let replay = cli
        .call("proposal.archive", archive_params(&revision), Some("a-1"))
        .await;
    assert_eq!(replay.deduplicated, Some(true));
    assert_eq!(ok(replay), archived);
    let conflict = cli
        .call("proposal.archive", archive_params(&base), Some("a-1"))
        .await;
    assert_eq!(error_of(&conflict).0, "request_id_conflict");
    let shown = show(&mut cli, &id).await;
    assert_eq!(shown["review_state"], "archived");
    assert_eq!(shown["catalogue_state"], "missing");
    let twice = cli
        .call("proposal.archive", archive_params(&revision), Some("a-2"))
        .await;
    assert_eq!(error_of(&twice).0, "command_unavailable");
    assert_eq!(error_of(&twice).2["reason"], "missing");
    let tombstone = temp.open_store().latest_tombstone(&id).unwrap().unwrap();
    assert_eq!(
        tombstone.archived_by.as_deref(),
        Some(temp.credential().principal_id.as_str())
    );

    // The person restores it, unapproved.
    let restored = ok(restore(&mut app, &id).await);
    assert_eq!(restored["review_state"], "proposed");
    assert_eq!(
        full_file_revision(&fs::read(temp.root.join("fresh.md")).unwrap()),
        revision
    );

    // Approved, it is the person's to archive; once they revoke the approval, it is the
    // principal's again.
    running.stop().await;
    let written = fs::read(temp.root.join("fresh.md")).unwrap();
    temp.admit(
        &mut temp.open_store(),
        "fresh.md",
        &written,
        Policy::Confirm,
        None,
    );
    let running = start_runtime(&temp).await;
    let mut cli = local(&temp, &running).await;
    let mut app = app_client(&running).await;
    let approved = cli
        .call("proposal.archive", archive_params(&revision), Some("a-3"))
        .await;
    assert_eq!(error_of(&approved).0, "not_archivable");
    assert_eq!(error_of(&approved).2["reason"], "approved");
    assert!(temp.root.join("fresh.md").exists());
    ok(app
        .call("decision.revoke_admission", json!({"command_id": id}), None)
        .await);
    let before = records(&temp).len();
    ok(cli
        .call("proposal.archive", archive_params(&revision), Some("a-3"))
        .await);
    assert_eq!(records(&temp).len(), before);
    assert_eq!(show(&mut cli, &id).await["review_state"], "archived");
    running.stop().await;
}

/// A principal's archive reads the approval in force in the hold of its commit, so an approval
/// that lands after its checks still refuses it, and nothing is committed or removed.
#[tokio::test]
async fn a_principal_archive_finding_an_approval_at_its_commit_commits_nothing() {
    use overcoil_store::runs::Request as Submission;
    let temp = world(Policy::Confirm);
    start_runtime(&temp).await.stop().await;
    let store = Mutex::new(temp.open_store());
    let mut plan = archive_plan(&temp, &base_command(), support::NOW_MS + 1);
    plan.archive.tombstone.archived_by = Some(temp.credential().principal_id);
    plan.by = ArchiveBy::Proposal {
        request: Submission {
            principal_id: temp.credential().principal_id,
            request_id: "a-1".to_owned(),
            op: "proposal.archive".to_owned(),
            params_digest: "d".repeat(64),
            submitted_at: support::NOW_MS + 1,
        },
        result_json: "{}".to_owned(),
    };
    let stopped = lifecycle::archive_file(&store, &plan, &mut |_| {}, &mut |_| false);
    assert!(matches!(stopped, Err(Stopped::Approved)));
    let store = store.into_inner().unwrap();
    assert_eq!(store.latest_tombstone(BASE_ID).unwrap(), None);
    assert!(temp.root.join("base.md").exists());
}
