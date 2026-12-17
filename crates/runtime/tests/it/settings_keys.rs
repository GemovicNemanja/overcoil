//! The settings file's safety keys the runtime honours beyond the chain's own records
//! (`spec/storage/settings-file.md`, safety values): retention, which applies only the values the
//! chain holds, and deletes only once the record of a stricter value exists, which a line alone
//! never appends; the person's retention decision in the app, which is the value a line is judged
//! against; replacing a saved secret, which sends the commands that use it back for approval
//! when the chain says so; and the dependency folders the catalogue skips. Every file and folder
//! is in the test's own directory, never the person's.

#![cfg(debug_assertions)]

use crate::retention::helpers::{DAY_MS, connected, db, finished, has_payloads, world};
use crate::settings_safety::helpers::{approve, connect_app, setting_changes, started};
use crate::support;

use std::time::{Duration, Instant};

use overcoil_store::invocation::Scope;
use overcoil_store::policy::{Policy, SecretGrant};
use serde_json::{Value, json};
use support::{Client, Temp, start_runtime};

#[cfg(test)]
mod helpers {
    use super::*;

    /// Saves `text` as the settings file and answers the pages waiting once the runtime judged
    /// it.
    pub async fn save(temp: &Temp, app: &mut Client, text: &str) -> Vec<Value> {
        crate::settings_safety::helpers::save(temp, app, text).await
    }

    /// The kinds of every record the chain holds, in sequence order.
    pub fn kinds(temp: &Temp) -> Vec<String> {
        let conn =
            rusqlite::Connection::open(temp.support.join("store").join("overcoil.db")).unwrap();
        let mut statement = conn
            .prepare("SELECT kind FROM policy_records ORDER BY seq")
            .unwrap();
        statement
            .query_map([], |row| row.get::<_, String>(0))
            .unwrap()
            .collect::<Result<_, _>>()
            .unwrap()
    }

    /// Sets `slot` to a fake value in the app, as the person does.
    pub async fn set_slot(app: &mut Client, slot: &str, value: &str) -> Value {
        let issued = app
            .call(
                "decision.challenge",
                json!({"secret_set": {"slot": slot}}),
                None,
            )
            .await;
        let challenge = &issued.result.expect("a challenge")["challenge"];
        let set = app
            .call(
                "decision.secret_set",
                json!({"slot": slot, "value": value, "presence": support::answering(challenge)}),
                None,
            )
            .await;
        assert!(set.ok, "{:?}", set.error);
        Value::Object(set.result.unwrap())
    }

    /// The paths `command.list` lists.
    pub async fn listed(client: &mut Client) -> Vec<String> {
        let listing = client
            .call("command.list", json!({}), None)
            .await
            .result
            .unwrap();
        listing["items"]
            .as_array()
            .unwrap()
            .iter()
            .filter_map(|item| item["source"]["path"].as_str().map(str::to_owned))
            .collect()
    }
}

use helpers::*;

/// A line asking for shorter retention changes nothing until the person approves it: the run
/// keeps its output while the page waits, and loses it once the record exists, at once.
#[tokio::test]
async fn shorter_retention_removes_output_only_once_approved() {
    let temp = world();
    let running = start_runtime(&temp).await;
    let mut client = connected(&temp, &running).await;
    let mut app = connect_app(&running).await;
    started(&temp, &mut app).await;
    let run = finished(&mut client, "k-1").await;
    db(&temp)
        .execute(
            "UPDATE runs SET ended_at = ended_at - ?2 WHERE run_id = ?1",
            rusqlite::params![run, 2 * DAY_MS],
        )
        .unwrap();

    let waiting = save(&temp, &mut app, "retention:\n  run_payload_age_days: 1\n").await;
    assert_eq!(waiting.len(), 1, "{waiting:?}");
    assert_eq!(waiting[0]["changes"][0]["direction"], "stricter");
    assert!(
        setting_changes(&temp).is_empty(),
        "a line alone records nothing"
    );
    assert!(
        has_payloads(&mut client, &run).await,
        "a line alone deletes nothing"
    );

    let approved = approve(&mut app, &waiting[0]["page_id"]).await;
    assert!(approved.ok, "{:?}", approved.error);
    assert_eq!(setting_changes(&temp)[0]["value"], 1);
    assert!(
        !has_payloads(&mut client, &run).await,
        "removed once recorded"
    );
    running.stop().await;
}

/// The person's retention decision in the app is the value a line meets: a line stating it asks
/// for nothing, and one keeping more is a looser change from it, which waits.
#[tokio::test]
async fn a_retention_decision_in_the_app_is_the_value_in_force() {
    let temp = world();
    let running = start_runtime(&temp).await;
    let mut app = connect_app(&running).await;
    started(&temp, &mut app).await;
    let mut week = support::retention(None);
    week.run_max_age_ms = Some(7 * DAY_MS as u64);
    let decided = app.retain(serde_json::to_value(&week).unwrap()).await;
    assert!(decided.ok, "{:?}", decided.error);

    let same = save(&temp, &mut app, "retention:\n  run_payload_age_days: 7\n").await;
    assert_eq!(same, Vec::<Value>::new());
    assert!(setting_changes(&temp).is_empty());

    let more = save(&temp, &mut app, "retention:\n  run_payload_age_days: 14\n").await;
    assert_eq!(more.len(), 1, "{more:?}");
    let change = &more[0]["changes"][0];
    assert_eq!(change["in_force"], 7);
    assert_eq!(change["asked"], 14);
    assert_eq!(change["direction"], "looser");
    running.stop().await;
}

/// Replacing a saved secret sends back for approval the commands whose approval grants it only
/// when `secrets.replacing_needs_approval` is true in force: by default a replacement revokes
/// nothing, and once a stricter line recorded true, the next one revokes the approval in force.
/// Saving a value under a new name replaces nothing.
#[tokio::test]
async fn replacing_a_secret_sends_its_commands_back_only_when_the_chain_says() {
    const SLOT: &str = "fake_rotation_slot";
    let temp = world();
    let bytes = std::fs::read(temp.root.join("keeper.md")).unwrap();
    let mut store = temp.open_store();
    temp.admit_granting(
        &mut store,
        "keeper.md",
        &bytes,
        Policy::AllowScoped,
        Some(Scope::AnyValid),
        vec![SecretGrant {
            slot: SLOT.to_owned(),
            variable: "FAKE_TOKEN".to_owned(),
        }],
    );
    drop(store);
    let running = start_runtime(&temp).await;
    let mut app = connect_app(&running).await;
    started(&temp, &mut app).await;
    let revocations = |temp: &Temp| {
        kinds(temp)
            .iter()
            .filter(|kind| *kind == "revocation")
            .count()
    };

    assert_eq!(
        set_slot(&mut app, SLOT, "fake-one").await["replaced"],
        false
    );
    assert_eq!(set_slot(&mut app, SLOT, "fake-two").await["replaced"], true);
    assert_eq!(revocations(&temp), 0, "the default sends nothing back");

    let waiting = save(
        &temp,
        &mut app,
        "secrets:\n  replacing_needs_approval: true\n",
    )
    .await;
    assert_eq!(
        waiting,
        Vec::<Value>::new(),
        "a stricter value applies on save"
    );
    assert_eq!(setting_changes(&temp).len(), 1);
    assert_eq!(
        set_slot(&mut app, SLOT, "fake-three").await["replaced"],
        true
    );
    assert_eq!(revocations(&temp), 1, "the approval in force is revoked");
    // Already sent back, the command has no approval left to revoke.
    set_slot(&mut app, SLOT, "fake-four").await;
    assert_eq!(revocations(&temp), 1);
    running.stop().await;
}

/// The catalogue reads a dependency folder only once the person approved turning
/// `catalogue.skip_dependency_folders` off: the line alone leaves it skipped.
#[tokio::test]
async fn dependency_folders_are_read_only_once_approved() {
    let temp = world();
    let dependency = temp.root.join("node_modules/pkg");
    std::fs::create_dir_all(&dependency).unwrap();
    let keeper = std::fs::read_to_string(temp.root.join("keeper.md")).unwrap();
    std::fs::write(
        dependency.join("dep.md"),
        keeper
            .replace(
                "6d5c4b3a-2e1f-4a0b-9c8d-7e6f5a4b3c01",
                "6d5c4b3a-2e1f-4a0b-9c8d-7e6f5a4b3c02",
            )
            .replace("name: keeper", "name: dependency"),
    )
    .unwrap();
    let running = start_runtime(&temp).await;
    let mut client = connected(&temp, &running).await;
    let mut app = connect_app(&running).await;
    started(&temp, &mut app).await;
    const DEP: &str = "node_modules/pkg/dep.md";
    assert!(!listed(&mut client).await.contains(&DEP.to_owned()));

    let waiting = save(
        &temp,
        &mut app,
        "catalogue:\n  skip_dependency_folders: false\n",
    )
    .await;
    assert_eq!(waiting.len(), 1, "{waiting:?}");
    assert_eq!(waiting[0]["changes"][0]["direction"], "looser");
    assert!(!listed(&mut client).await.contains(&DEP.to_owned()));

    let approved = approve(&mut app, &waiting[0]["page_id"]).await;
    assert!(approved.ok, "{:?}", approved.error);
    let deadline = Instant::now() + Duration::from_secs(30);
    while !listed(&mut client).await.contains(&DEP.to_owned()) {
        assert!(Instant::now() < deadline, "the folder was never read");
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    running.stop().await;
}
