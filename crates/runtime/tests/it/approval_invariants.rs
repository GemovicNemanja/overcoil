//! Approvals live in the signed chain, never in the catalogue or the person's files
//! (`ARCHITECTURE.md` §4.6, §8.3 and §10.2, `ENGINEERING.md` §4, file over app). Deleting every catalogue row
//! while no runtime runs makes the next start rebuild the catalogue from the files, and every
//! command lists as it did, the chain holds the same records and the approved command still runs
//! on its approval. The command files alone, copied under a root registered in a fresh store with
//! a fresh keychain, list every command and approve none. Approving a version, running it by hand
//! and on its schedule, pausing the schedule and reading the history that recorded leave every
//! byte, permission and modification time under the root as the person wrote it. The keychain is
//! the in-memory one `Temp` holds, never the login keychain.
//!
//! Uninstalling without `--remove-data` keeps the command folders and the settings file:
//! `crates/cli/tests/it/install.rs` drives the script against disposable homes.

#![cfg(debug_assertions)]

use crate::support;

use crate::scheduling::helpers::{Harness, instant, show};

use std::collections::BTreeMap;
use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::Path;
use std::time::SystemTime;

use overcoil_runtime::gates::Limits;
use overcoil_runtime::schedules::Decision;
use overcoil_store::invocation::Scope;
use overcoil_store::policy::Policy;
use serde_json::{Value, json};
use support::{Client, Temp, base_command, file_schedules, start_runtime, variant};

#[cfg(test)]
mod helpers {
    use super::*;

    /// The command the chain approves, beside `base_command`, which no approval covers.
    pub const APPROVED_ID: &str = "4b3a2c1d-0e9f-4a8b-9c7d-6e5f4a3b2c2e";

    /// A world whose chain registers the root and admits the approved command, beside the base
    /// command.
    pub fn world() -> Temp {
        let temp = Temp::new();
        temp.write_command("base", &base_command());
        let approved = temp.write_command(
            "approved",
            &variant(
                "2c2e",
                "approved-command",
                "[\"/usr/bin/printf\", \"%s\", {\"param\": \"word\"}]",
            ),
        );
        let mut store = temp.open_store();
        temp.register_root(&mut store);
        temp.admit(
            &mut store,
            "approved.md",
            &approved,
            Policy::AllowScoped,
            Some(Scope::AnyValid),
        );
        temp
    }

    /// The app on the approval endpoint, after hello.
    pub async fn approval_client(running: &overcoil_runtime::serve::Running) -> Client {
        let mut app = Client::connect(&running.approval_socket()).await;
        assert!(app.hello().await.ok);
        app
    }

    /// Requests a run of `command` and answers the state it ended in.
    pub async fn run(client: &mut Client, command: &str, request_id: &str) -> String {
        let requested = client
            .call(
                "run.request",
                json!({"command": command, "inputs": {"word": "kept"}, "expected_schema_digest": null}),
                Some(request_id),
            )
            .await;
        assert!(requested.ok, "{:?}", requested.error);
        let run_id = requested.result.unwrap()["run_id"]
            .as_str()
            .unwrap()
            .to_owned();
        client.wait_for_run(&run_id).await["state"]
            .as_str()
            .unwrap()
            .to_owned()
    }

    /// Every listed command, in the order of its ID.
    pub async fn listed(client: &mut Client) -> Vec<Value> {
        let listing = client.call("command.list", json!({}), None).await;
        assert!(listing.ok, "{:?}", listing.error);
        let mut items = listing.result.unwrap()["items"].as_array().unwrap().clone();
        items.sort_by(|a, b| a["id"].as_str().cmp(&b["id"].as_str()));
        items
    }

    /// Every policy record's canonical bytes, in chain order.
    pub fn records(temp: &Temp) -> Vec<String> {
        let conn = temp.db();
        let mut statement = conn
            .prepare("SELECT record_json FROM policy_records ORDER BY chain_id, seq")
            .unwrap();
        statement
            .query_map([], |row| row.get(0))
            .unwrap()
            .collect::<Result<_, _>>()
            .unwrap()
    }

    /// One entry under a root: its mode, its modification time, and a file's bytes.
    #[derive(Debug, PartialEq)]
    pub struct Entry {
        pub mode: u32,
        pub modified: SystemTime,
        pub bytes: Option<Vec<u8>>,
    }

    /// Every entry under `root`, the root itself included, by its path relative to the root.
    pub fn snapshot(root: &Path) -> BTreeMap<String, Entry> {
        fn walk(root: &Path, at: &Path, into: &mut BTreeMap<String, Entry>) {
            let metadata = fs::symlink_metadata(at).unwrap();
            let relative = at
                .strip_prefix(root)
                .unwrap()
                .to_string_lossy()
                .into_owned();
            let bytes = metadata.is_file().then(|| fs::read(at).unwrap());
            into.insert(
                relative,
                Entry {
                    mode: metadata.permissions().mode(),
                    modified: metadata.modified().unwrap(),
                    bytes,
                },
            );
            if metadata.is_dir() {
                for entry in fs::read_dir(at).unwrap() {
                    walk(root, &entry.unwrap().path(), into);
                }
            }
        }
        let mut entries = BTreeMap::new();
        walk(root, root, &mut entries);
        entries
    }
}

use helpers::*;

/// `ARCHITECTURE.md` §10.2, rebuilding the catalogue never changes approvals.
#[tokio::test]
async fn deleting_the_catalogue_rebuilds_it_and_changes_no_approval() {
    let temp = world();
    let running = start_runtime(&temp).await;
    let mut app = approval_client(&running).await;
    let before = listed(&mut app).await;
    assert_eq!(before.len(), 2, "{before:?}");
    let approved = before
        .iter()
        .find(|item| item["id"] == APPROVED_ID)
        .unwrap();
    assert_eq!(approved["review_state"], "approved");
    running.stop().await;
    let chain = records(&temp);

    let deleted = temp
        .db()
        .execute("DELETE FROM catalogue_entries", [])
        .unwrap();
    assert_eq!(deleted, 2);

    let running = start_runtime(&temp).await;
    let mut app = approval_client(&running).await;
    assert_eq!(listed(&mut app).await, before);
    assert_eq!(
        run(&mut app, "approved-command", "rebuilt-1").await,
        "succeeded",
        "the approval in force still covers the rebuilt entry"
    );
    running.stop().await;
    assert_eq!(
        records(&temp),
        chain,
        "the rebuild appended or changed no record"
    );
}

/// The person's files carry definitions, never trust (`ARCHITECTURE.md` §4.2, §4.6): copied to a fresh
/// store and keychain under a root registered there, every command lists and none is approved.
#[tokio::test]
async fn the_files_alone_give_every_command_and_approve_none() {
    let first = world();
    let running = start_runtime(&first).await;
    let mut app = approval_client(&running).await;
    assert_eq!(
        run(&mut app, "approved-command", "files-1").await,
        "succeeded"
    );
    let before = listed(&mut app).await;
    running.stop().await;

    let fresh = Temp::new();
    let mut copied = Vec::new();
    for name in ["base.md", "approved.md"] {
        let bytes = fs::read(first.root.join(name)).unwrap();
        fs::write(fresh.root.join(name), &bytes).unwrap();
        copied.push((name, bytes));
    }
    fresh.register_root(&mut fresh.open_store());
    assert!(fresh.keys.secret_slots().is_empty());

    let running = start_runtime(&fresh).await;
    let mut app = approval_client(&running).await;
    let after = listed(&mut app).await;
    assert_eq!(
        after.iter().map(|item| &item["id"]).collect::<Vec<_>>(),
        before.iter().map(|item| &item["id"]).collect::<Vec<_>>(),
        "every command is visible"
    );
    for item in &after {
        assert_eq!(item["catalogue_state"], "valid", "{item}");
        assert_ne!(item["review_state"], "approved", "{item}");
        assert!(item["approval"].is_null(), "{item}");
    }
    running.stop().await;
    for (name, bytes) in copied {
        assert_eq!(
            fs::read(fresh.root.join(name)).unwrap(),
            bytes,
            "{name} was written"
        );
    }
    let admissions = records(&fresh)
        .iter()
        .filter(|record| record.contains("\"kind\":\"admission\""))
        .count();
    assert_eq!(admissions, 0, "the fresh chain admits nothing");
}

/// File over app: what the person approves, runs, pauses and looks back on is recorded outside
/// their files. A version approved in one tap, a run by hand, a run its schedule starts, a pause
/// and a history read leave the root exactly as the person's last edit left it.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn approving_running_pausing_and_history_write_nothing_under_the_root() {
    let mut harness = Harness::new(instant("2026-06-01T06:30:00Z"), Limits::default());
    let report = harness.command(0, "report", 0, Scope::AnyValid);
    harness.start().await;
    let hourly = json!([
        {"timing": {"kind": "interval", "anchor": "2026-06-01T00:00:00Z", "every_seconds": 3600}},
    ]);
    let edited = file_schedules::with_schedule(
        &fs::read(harness.temp.root.join("report.md")).unwrap(),
        &hourly,
    );
    let mut client = harness.local().await;
    file_schedules::serve(
        &harness.temp,
        &harness.watcher,
        &mut client,
        "report",
        &edited,
    )
    .await;
    let written = snapshot(&harness.temp.root);
    assert_eq!(written.len(), 2, "the root and report.md: {written:?}");

    let mut app = harness.app().await;
    let approved = file_schedules::approve_present(&mut app, &report).await;
    assert!(approved.ok, "{:?}", approved.error);
    let [schedule] =
        <[String; 1]>::try_from(file_schedules::in_file_order(&harness.temp, &report)).unwrap();

    fs::write(harness.release_file(), b"").unwrap();
    let requested = client
        .call(
            "run.request",
            json!({"command": "report", "inputs": {}, "expected_schema_digest": null}),
            Some("by-hand-1"),
        )
        .await;
    assert!(requested.ok, "{:?}", requested.error);
    let run_id = requested.result.unwrap()["run_id"]
        .as_str()
        .unwrap()
        .to_owned();
    assert_eq!(client.wait_for_run(&run_id).await["state"], "succeeded");

    harness.advance_to(instant("2026-06-01T07:30:00Z"), 0).await;
    assert_eq!(
        show(&mut client, &schedule).await["last_occurrence"]["outcome"],
        "dispatched"
    );
    harness
        .decide(
            &schedule,
            &Decision::Pause {
                running_flows: None,
            },
        )
        .await
        .unwrap();
    assert_eq!(
        show(&mut client, &schedule).await["schedule"]["state"],
        "paused"
    );

    let history = client
        .call("history.list", json!({"command": "report"}), None)
        .await;
    assert!(history.ok, "{:?}", history.error);
    let items = history.result.unwrap()["items"].clone();
    let kinds = items
        .as_array()
        .unwrap()
        .iter()
        .map(|item| {
            (
                item["kind"].as_str().unwrap().to_owned(),
                item["schedule_id"].as_str() == Some(schedule.as_str()),
                item["run_id"] == run_id.as_str(),
            )
        })
        .collect::<Vec<_>>();
    for recorded in [
        ("run", false, true),
        ("run", true, false),
        ("schedule_occurrence", true, false),
    ] {
        let recorded = (recorded.0.to_owned(), recorded.1, recorded.2);
        assert!(kinds.contains(&recorded), "{recorded:?} in {items:#}");
    }
    harness.stop().await;

    assert_eq!(snapshot(&harness.temp.root), written);
}
