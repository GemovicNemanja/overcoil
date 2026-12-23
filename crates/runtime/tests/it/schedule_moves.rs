//! The one-time move of the schedules stored apart from the command files into them
//! (`spec/scheduling/schedules.md`, moving existing schedules into the files), over the real
//! socket. Each test builds a store at version 19 the way an earlier release left it, with
//! schedules enabled against admissions through `schedule_enablement` records, in a disposable
//! support directory and root, and starts the runtime over it.

#![cfg(debug_assertions)]

use crate::support;

use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::sync::Arc;

use overcoil_protocol::scheduling::{Missed, Proposal, SCHEDULE_VERSION, SavedValue, Timing};
use overcoil_runtime::serve::{Running, start};
use overcoil_store::migrations::Migrations;
use overcoil_store::open::{OpenOptions, Store};
use overcoil_store::policy::{FileMove, Moved, Payload, Policy, ScheduleEnablement};
use overcoil_store::schedule_moves::{ScheduleMoveOutcome, ScheduleMoveReason};
use serde_json::{Value, json};
use support::file_schedules::with_schedule;
use support::{Client, NOW_MS, RecordingNotifier, Temp, base_command, variant};

#[cfg(test)]
mod helpers {
    use super::*;

    pub const MOVED: &str = "4b3a2c1d-0e9f-4a8b-9c7d-6e5f4a3b2c1d";
    pub const LOCKED: &str = "4b3a2c1d-0e9f-4a8b-9c7d-6e5f4a3b0002";
    pub const CHANGED: &str = "4b3a2c1d-0e9f-4a8b-9c7d-6e5f4a3b0003";

    pub const DAILY: &str = "sch_01j8x3n1b3c5d7e9f1g3h5j7ka";
    pub const HOURLY: &str = "sch_01j8x3n1b3c5d7e9f1g3h5j7kb";
    pub const PROPOSED: &str = "sch_01j8x3n1b3c5d7e9f1g3h5j7kc";
    pub const LOCKED_DAILY: &str = "sch_01j8x3n1b3c5d7e9f1g3h5j7kd";
    pub const CHANGED_DAILY: &str = "sch_01j8x3n1b3c5d7e9f1g3h5j7ke";

    /// A store at version 19 with the root registered, as the release before the move left it.
    pub fn store_at_19(temp: &Temp) -> Store {
        let through_19 = Migrations::new(
            Migrations::builtin()
                .steps()
                .iter()
                .filter(|step| step.version <= 19)
                .cloned()
                .collect(),
        )
        .unwrap();
        let mut store = Store::open(
            &temp.support,
            &through_19,
            &OpenOptions {
                product_version: "previous",
                now_ms: NOW_MS,
            },
            temp.keys.clone(),
        )
        .unwrap();
        temp.register_root(&mut store);
        store
    }

    pub fn daily() -> Proposal {
        Proposal {
            overcoil_schedule: SCHEDULE_VERSION,
            timing: Timing::Daily {
                times: vec!["09:00".to_owned()],
                time_zone: "Europe/Belgrade".to_owned(),
            },
            inputs: [("word".to_owned(), SavedValue::Text("hi".to_owned()))].into(),
            missed: Some(Missed::Skip),
            overlap: None,
        }
    }

    pub fn hourly() -> Proposal {
        Proposal {
            overcoil_schedule: SCHEDULE_VERSION,
            timing: Timing::Interval {
                anchor: "2026-03-02T09:00:00Z".to_owned(),
                every_seconds: 3600,
            },
            inputs: Default::default(),
            missed: Some(Missed::RunLatest {
                max_lateness_seconds: 600,
            }),
            overlap: None,
        }
    }

    /// A schedule row stored apart from its file, as `schedule.propose` and enabling it left one,
    /// with its cursor at the real clock's now so nothing comes due while the test runs.
    pub fn stored_apart(
        temp: &Temp,
        schedule_id: &str,
        command_id: &str,
        definition: &Proposal,
        state: &str,
        pause_reason: Option<&str>,
    ) {
        let now = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_millis() as i64;
        rusqlite::Connection::open(temp.support.join("store").join("overcoil.db"))
            .unwrap()
            .execute(
                "INSERT INTO schedules (schedule_id, command_id, revision, definition_json, state,
                    pause_reason, proposed_by, active_from_at, cursor_due_at, created_at,
                    updated_at)
                 VALUES (?1, ?2, 1, ?3, ?4, ?5, NULL, ?6, ?6, ?6, ?6)",
                rusqlite::params![
                    schedule_id,
                    command_id,
                    serde_json::to_string(definition).unwrap(),
                    state,
                    pause_reason,
                    now
                ],
            )
            .unwrap();
    }

    pub fn enablement(store: &mut Store, schedule_id: &str, command_id: &str, enabled: bool) {
        store
            .append(
                Payload::ScheduleEnablement(ScheduleEnablement {
                    command_id: command_id.to_owned(),
                    enabled,
                    generation: Some(1),
                    running_flows: None,
                    schedule_id: schedule_id.to_owned(),
                }),
                NOW_MS,
            )
            .unwrap();
    }

    /// The entries the move writes for the moved command: the daily schedule with its input,
    /// and the hourly one with its missed-run policy.
    pub fn moved_entries() -> Value {
        json!([
            {
                "timing": {"kind": "daily", "times": ["09:00"], "time_zone": "Europe/Belgrade"},
                "inputs": {"word": "hi"}
            },
            {
                "timing": {"kind": "interval", "anchor": "2026-03-02T09:00:00Z", "every_seconds": 3600},
                "missed": {"policy": "run_latest", "max_lateness_seconds": 600}
            }
        ])
    }

    pub async fn start_noticed(temp: &Temp) -> (Running, Arc<RecordingNotifier>) {
        let notifier = Arc::new(RecordingNotifier::default());
        let mut config = temp.config();
        config.notifier = Arc::clone(&notifier) as _;
        (start(config).await.unwrap(), notifier)
    }

    pub async fn local(temp: &Temp, running: &Running) -> Client {
        let mut client = Client::connect(&running.protocol_socket()).await;
        assert!(client.authenticate(&temp.credential()).await.ok);
        client
    }

    pub async fn ok(client: &mut Client, op: &str, params: Value) -> Value {
        let response = client.call(op, params, None).await;
        assert!(response.ok, "{op}: {:?}", response.error);
        Value::Object(response.result.unwrap())
    }

    /// The schedule's state as `schedule.show` reports it, or the refusal's code.
    pub async fn shown(client: &mut Client, schedule_id: &str) -> Value {
        let response = client
            .call("schedule.show", json!({"schedule_id": schedule_id}), None)
            .await;
        match response.error {
            Some(error) => json!({"code": error.code}),
            None => {
                let schedule = &response.result.unwrap()["schedule"];
                json!({"state": schedule["state"], "revision": schedule["revision"]})
            }
        }
    }

    /// Runs the command and waits for its end state.
    pub async fn run(client: &mut Client, command: &str, request_id: &str) -> Value {
        let response = client
            .call(
                "run.request",
                json!({"command": command, "inputs": {}, "expected_schema_digest": null}),
                Some(request_id),
            )
            .await;
        assert!(response.ok, "{:?}", response.error);
        let run_id = response.result.unwrap()["run_id"]
            .as_str()
            .unwrap()
            .to_owned();
        client.wait_for_run(&run_id).await["state"].clone()
    }

    /// The `file_move` records the chain holds, as stored.
    pub fn moves(store: &Store) -> Vec<FileMove> {
        store
            .records_as_stored()
            .unwrap()
            .into_iter()
            .filter_map(|record| match record.payload {
                Payload::FileMove(moved) => Some(moved),
                _ => None,
            })
            .collect()
    }
}

use helpers::*;

/// The `ARCHITECTURE.md` section 10.2 invariant "every enabled schedule of an updated install is in its
/// file and still runs": the first start writes each command's schedules in force into its file
/// as a managed edit, appends one signed `file_move`, keeps each schedule's ID, revision and
/// pause, removes what it couldn't write and names it in one attention item, and happens once.
#[tokio::test]
async fn the_schedules_move_into_their_files_once_and_keep_their_approval() {
    let temp = Temp::new();
    let moved = temp.write_command("moved", &base_command());
    let argv = "[\"/usr/bin/printf\", \"%s\", {\"param\": \"word\"}]";
    let changed = temp.write_command("changed", &variant("0003", "changed", argv));
    // A command in a folder the runtime can read but not write.
    let locked_dir = temp.root.join("locked");
    fs::create_dir(&locked_dir).unwrap();
    let locked = variant("0002", "locked", argv);
    fs::write(locked_dir.join("locked.md"), &locked).unwrap();
    {
        let mut store = store_at_19(&temp);
        temp.admit(
            &mut store,
            "moved.md",
            &moved,
            Policy::AllowScoped,
            Some(overcoil_store::invocation::Scope::AnyValid),
        );
        temp.admit(
            &mut store,
            "locked/locked.md",
            &locked,
            Policy::AllowScoped,
            Some(overcoil_store::invocation::Scope::AnyValid),
        );
        temp.admit(
            &mut store,
            "changed.md",
            &changed,
            Policy::AllowScoped,
            Some(overcoil_store::invocation::Scope::AnyValid),
        );
        for (id, command) in [
            (DAILY, MOVED),
            (HOURLY, MOVED),
            (LOCKED_DAILY, LOCKED),
            (CHANGED_DAILY, CHANGED),
        ] {
            enablement(&mut store, id, command, true);
        }
        // The person paused the hourly one.
        enablement(&mut store, HOURLY, MOVED, false);
    }
    stored_apart(&temp, DAILY, MOVED, &daily(), "enabled", None);
    stored_apart(&temp, HOURLY, MOVED, &hourly(), "paused", Some("person"));
    stored_apart(&temp, PROPOSED, MOVED, &daily(), "proposed", None);
    stored_apart(&temp, LOCKED_DAILY, LOCKED, &daily(), "enabled", None);
    stored_apart(&temp, CHANGED_DAILY, CHANGED, &daily(), "enabled", None);
    // The changed command's file is no longer the one its approval admitted.
    temp.write_command(
        "changed",
        &variant(
            "0003",
            "changed",
            "[\"/usr/bin/true\", {\"param\": \"word\"}]",
        ),
    );
    fs::set_permissions(&locked_dir, fs::Permissions::from_mode(0o555)).unwrap();

    let (running, notifier) = start_noticed(&temp).await;
    let mut client = local(&temp, &running).await;

    // The file is exactly the managed edit of its bytes, recorded as a managed write.
    let written = with_schedule(&moved, &moved_entries());
    assert_eq!(fs::read(temp.root.join("moved.md")).unwrap(), written);
    let revisions = ok(&mut client, "command.revisions", json!({"command": MOVED})).await;
    let origin = revisions["items"]
        .as_array()
        .unwrap()
        .iter()
        .find(|item| item["full_file_revision"] == overcoil_format::full_file_revision(&written))
        .map(|item| item["origin"].clone());
    assert_eq!(origin, Some(json!("managed_write")), "{revisions}");

    // The approval from before carries over to the file as written: it is approved and runs.
    let review = ok(&mut client, "command.show", json!({"command": MOVED})).await;
    assert_eq!(review["review_state"], "approved", "{review}");
    assert_eq!(run(&mut client, MOVED, "m-1").await, "succeeded");

    // Each schedule keeps its ID, revision and pause; the proposed one is removed.
    assert_eq!(
        shown(&mut client, DAILY).await,
        json!({"state": "enabled", "revision": 1})
    );
    assert_eq!(
        shown(&mut client, HOURLY).await,
        json!({"state": "paused", "revision": 1})
    );
    for id in [PROPOSED, LOCKED_DAILY, CHANGED_DAILY] {
        assert_eq!(
            shown(&mut client, id).await,
            json!({"code": "not_found"}),
            "{id}"
        );
    }

    // The files it couldn't write keep their bytes and are named in the one attention item,
    // with each schedule's timing; the moved command, whose file holds its schedules, is not.
    assert_eq!(fs::read(locked_dir.join("locked.md")).unwrap(), locked);
    notifier.posted_under("schedule-move").await;
    let notice = notifier
        .posted()
        .into_iter()
        .find(|notice| notice.item == "schedule-move")
        .unwrap();
    for name in ["locked (daily at 09:00, Europe/Belgrade)", "changed (daily"] {
        assert!(notice.body.contains(name), "{name}: {}", notice.body);
    }
    assert!(!notice.body.contains("base-command"), "{}", notice.body);
    running.stop().await;

    // One signed record carries the approval over; the admission's own bytes are unchanged, and
    // the store reads it as naming the written digest.
    {
        let store = temp.open_store();
        // A record appended before a rename that failed names a file no root holds, so it
        // covers nothing; only the moved command's is checked here.
        let records: Vec<FileMove> = moves(&store)
            .into_iter()
            .filter(|moved| moved.command_id == MOVED)
            .collect();
        let document = overcoil_format::parse_document(&written).document.unwrap();
        let admitted = overcoil_format::parse_document(&moved)
            .document
            .unwrap()
            .executable_digest();
        assert_eq!(
            records,
            [FileMove {
                command_id: MOVED.to_owned(),
                executable_digest: admitted.clone(),
                full_file_revision: overcoil_format::full_file_revision(&written),
                generation: 1,
                moved: Moved::Schedule,
                schedule_ids: Some(vec![DAILY.to_owned(), HOURLY.to_owned()]),
                written_executable_digest: Some(document.executable_digest()),
            }]
        );
        let raw = store.records_as_stored().unwrap();
        let read = store.records().unwrap();
        let digest = |records: &[overcoil_store::chain::ChainRecord]| {
            records.iter().find_map(|record| match &record.payload {
                Payload::Admission(admission) if admission.command_id == MOVED => {
                    Some(admission.executable_digest.clone())
                }
                _ => None,
            })
        };
        assert_eq!(digest(&raw), Some(admitted));
        assert_eq!(digest(&read), Some(document.executable_digest()));
        let rows = store.schedule_moves().unwrap();
        let outcome = |id: &str| {
            rows.iter()
                .find(|row| row.command_id == id)
                .and_then(|row| row.outcome)
        };
        assert_eq!(outcome(MOVED), Some(ScheduleMoveOutcome::Written));
        assert_eq!(
            outcome(CHANGED),
            Some(ScheduleMoveOutcome::NotWritten(ScheduleMoveReason::Changed))
        );
        assert_eq!(
            outcome(LOCKED),
            Some(ScheduleMoveOutcome::NotWritten(ScheduleMoveReason::Refused))
        );
        let left: Vec<String> = store
            .schedules_left_by_move()
            .unwrap()
            .into_iter()
            .map(|row| row.schedule_id)
            .collect();
        assert_eq!(left.len(), 3);
        for id in [PROPOSED, LOCKED_DAILY, CHANGED_DAILY] {
            assert!(left.contains(&id.to_owned()), "{id}");
        }
    }

    // The move happens once, and the item clears once the files it couldn't write hold a
    // schedule.
    fs::set_permissions(&locked_dir, fs::Permissions::from_mode(0o755)).unwrap();
    fs::write(
        locked_dir.join("locked.md"),
        with_schedule(&locked, &json!([{"timing": {"kind": "daily", "times": ["09:00"], "time_zone": "Europe/Belgrade"}}])),
    )
    .unwrap();
    let changed_now = fs::read(temp.root.join("changed.md")).unwrap();
    temp.write_command(
        "changed",
        &with_schedule(&changed_now, &json!([{"timing": {"kind": "daily", "times": ["10:00"], "time_zone": "Europe/Belgrade"}}])),
    );
    let (running, notifier) = start_noticed(&temp).await;
    let mut client = local(&temp, &running).await;
    assert_eq!(fs::read(temp.root.join("moved.md")).unwrap(), written);
    let review = ok(&mut client, "command.show", json!({"command": MOVED})).await;
    assert_eq!(review["review_state"], "approved", "{review}");
    assert!(
        notifier
            .posted()
            .iter()
            .all(|notice| notice.item != "schedule-move"),
        "{:?}",
        notifier.posted()
    );
    running.stop().await;
    let after: Vec<FileMove> = moves(&temp.open_store())
        .into_iter()
        .filter(|moved| moved.command_id == MOVED)
        .collect();
    assert_eq!(after.len(), 1);
}

/// A start after a crash between the rename and the settlement finds the chain's record and the
/// file it names, and settles the move written without a second record or a second write.
#[tokio::test]
async fn a_start_after_a_crash_settles_the_move_the_chain_recorded() {
    let temp = Temp::new();
    let moved = temp.write_command("moved", &base_command());
    let written = with_schedule(&moved, &json!([moved_entries()[0].clone()]));
    let admitted = overcoil_format::parse_document(&moved)
        .document
        .unwrap()
        .executable_digest();
    let record = FileMove {
        command_id: MOVED.to_owned(),
        executable_digest: admitted,
        full_file_revision: overcoil_format::full_file_revision(&written),
        generation: 1,
        moved: Moved::Schedule,
        schedule_ids: Some(vec![DAILY.to_owned()]),
        written_executable_digest: Some(
            overcoil_format::parse_document(&written)
                .document
                .unwrap()
                .executable_digest(),
        ),
    };
    {
        let mut store = store_at_19(&temp);
        temp.admit(
            &mut store,
            "moved.md",
            &moved,
            Policy::AllowScoped,
            Some(overcoil_store::invocation::Scope::AnyValid),
        );
        enablement(&mut store, DAILY, MOVED, true);
    }
    stored_apart(&temp, DAILY, MOVED, &daily(), "enabled", None);
    // The earlier start migrated the store, appended the record and renamed the file, then
    // stopped before it settled the row.
    {
        let mut store = temp.open_store();
        store
            .append(Payload::FileMove(record.clone()), NOW_MS)
            .unwrap();
    }
    temp.write_command("moved", &written);

    let running = support::start_runtime(&temp).await;
    let mut client = local(&temp, &running).await;
    assert_eq!(fs::read(temp.root.join("moved.md")).unwrap(), written);
    assert_eq!(
        shown(&mut client, DAILY).await,
        json!({"state": "enabled", "revision": 1})
    );
    let review = ok(&mut client, "command.show", json!({"command": MOVED})).await;
    assert_eq!(review["review_state"], "approved", "{review}");
    running.stop().await;
    let store = temp.open_store();
    assert_eq!(moves(&store), [record]);
    assert_eq!(
        store.schedule_moves().unwrap()[0].outcome,
        Some(ScheduleMoveOutcome::Written)
    );
}
