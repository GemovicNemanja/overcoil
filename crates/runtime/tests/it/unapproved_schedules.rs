//! Schedules of low-risk commands and flows, which run without approval
//! (`spec/scheduling/schedules.md`, schedules in the command file;
//! `spec/policy/eligibility.md`, schedules, buttons and flows):
//!
//! - writing the file turns its schedule on from that instant, with no decision and no record of
//!   one, and each run says in its dispatch record that it rested on no approval;
//! - nothing due before a version qualified, changed or qualified again ever runs, over an edit, a
//!   grant, a wake and a restart, while an unchanged schedule keeps its missed-run policy;
//! - a person's pause outlasts every edit, and a resume names no generation;
//! - a stricter setting, a declined version, a disabled or archived command, a folder no longer
//!   registered and a lockdown each stop it, checked again at every dispatch;
//! - high-risk versions and ones that ask on each run never start by themselves.
//!
//! The clock and the scheduler's waits are the tests' own, and the platform is
//! `support::FakeUnapproved`, so these run on Linux.

#![cfg(debug_assertions)]

use std::collections::BTreeMap;
use std::sync::Arc;
use std::time::Duration;

use overcoil_protocol::time::to_time;
use overcoil_runtime::schedules::Decision;
use overcoil_runtime::unapproved::NEEDED_WHEN_SCHEDULE;
use overcoil_runtime::watching::Change;
use overcoil_store::invocation::EligibilityBasis;
use overcoil_store::keys::KeyItem;
use overcoil_store::policy::Payload;
use serde_json::{Value, json};

use crate::approval_settings::helpers::{ACCESS, global, record};
use crate::flows::helpers::{child_id, flow, step};
use crate::scheduling::helpers::{Harness, instant, show};
use crate::support::{self, FakeUnapproved, file_schedules, variant};

const NAME: &str = "report";
const SUFFIX: &str = "0a01";
const FLOW: &str = "ac6d5b7f-2a8e-4d4f-b1b2-6e7f8091a8c1";

#[cfg(test)]
mod helpers {
    use super::*;

    /// A runtime that can run without approval, over a folder with nothing approved.
    pub fn harness(at: &str) -> (Harness, Arc<FakeUnapproved>) {
        let mut harness = Harness::new(instant(at), Default::default());
        let fake = FakeUnapproved::new();
        harness.unapproved = Some(Arc::clone(&fake));
        (harness, fake)
    }

    /// Due every hour on the hour.
    pub fn hourly() -> Value {
        json!({"timing": {"kind": "interval", "anchor": "2026-06-01T00:00:00Z", "every_seconds": 3600}})
    }

    /// [`hourly`], running a missed occurrence up to three hours late.
    pub fn catching_up() -> Value {
        let mut entry = hourly();
        entry["missed"] = json!({"policy": "run_latest", "max_lateness_seconds": 10800});
        entry
    }

    /// A low-risk command that prints a word, with `entries` as its `schedule`.
    pub fn low(suffix: &str, name: &str, entries: &Value) -> Vec<u8> {
        file_schedules::with_schedule(
            &variant(
                suffix,
                name,
                "[\"/usr/bin/printf\", \"%s\", {\"param\": \"word\"}]",
            ),
            entries,
        )
    }

    pub fn report(entries: &Value) -> Vec<u8> {
        low(SUFFIX, NAME, entries)
    }

    pub fn edited(bytes: &[u8], from: &str, to: &str) -> Vec<u8> {
        let text = String::from_utf8(bytes.to_vec()).unwrap();
        assert!(text.contains(from), "{from:?} in {text}");
        text.replace(from, to).into_bytes()
    }

    /// Has the scheduler evaluate again and waits until it, and what it started, is done: twice,
    /// since an evaluation under way may have read the files before the change under test.
    pub async fn evaluated(harness: &Harness) {
        for _ in 0..2 {
            let before = harness.waiter.armed();
            overcoil_runtime::clock::Waiter::nudge(harness.waiter.as_ref());
            harness.settled(before).await;
        }
    }

    /// Writes a command file as an agent or an editor does, and waits until the runtime serves it
    /// and has evaluated its schedules.
    pub async fn write(harness: &Harness, name: &str, bytes: &[u8]) {
        let mut client = harness.local().await;
        file_schedules::serve(&harness.temp, &harness.watcher, &mut client, name, bytes).await;
        evaluated(harness).await;
    }

    /// The schedules the store holds for a command that aren't removed, by position: each ID with
    /// its revision and its state.
    pub fn held(harness: &Harness, command_id: &str) -> Vec<(String, i64, String)> {
        let db = harness.db();
        let mut rows = db
            .prepare(
                "SELECT schedule_id, revision, state FROM schedules
                 WHERE command_id = ?1 AND state <> 'removed' ORDER BY position",
            )
            .unwrap();
        rows.query_map([command_id], |row| {
            Ok((row.get(0)?, row.get(1)?, row.get(2)?))
        })
        .unwrap()
        .collect::<Result<_, _>>()
        .unwrap()
    }

    /// The one schedule the store holds for `report`.
    pub fn only(harness: &Harness) -> String {
        let held = held(harness, &child_id(SUFFIX));
        assert_eq!(held.len(), 1, "{held:?}");
        held[0].0.clone()
    }

    /// Every settlement as "due outcome reason cause", in due order.
    pub fn settled(harness: &Harness) -> Vec<String> {
        let mut found: Vec<String> = harness
            .settlements(&BTreeMap::new())
            .iter()
            .map(|settlement| {
                ["due_at", "through_at", "outcome", "reason", "cause"]
                    .iter()
                    .filter_map(|member| settlement[*member].as_str())
                    .map(|word| {
                        word.trim_start_matches("2026-06-01T")
                            .trim_end_matches(":00Z")
                    })
                    .collect::<Vec<_>>()
                    .join(" ")
            })
            .collect();
        found.sort();
        found
    }

    /// The person's decision on the approval endpoint, with no presence.
    pub async fn decide(harness: &Harness, op: &str, params: Value) {
        let mut app = harness.app().await;
        let decided = app.call(op, params, None).await;
        assert!(decided.ok, "{op}: {:?}", decided.error);
        evaluated(harness).await;
    }

    /// Deletes a command file, and waits until the runtime lists no schedule.
    pub async fn remove(harness: &Harness, name: &str) {
        std::fs::remove_file(harness.temp.root.join(format!("{name}.md"))).unwrap();
        harness
            .watcher
            .report(vec![Change::At(harness.temp.root.clone())]);
        wait_listed(harness, 0).await;
        evaluated(harness).await;
    }

    /// Puts a deleted command file back, and waits until its schedule is listed. The missing
    /// entry remembers the same revision, so serving the revision doesn't say the file was read.
    pub async fn put_back(harness: &Harness, name: &str, bytes: &[u8]) {
        harness.temp.write_command(name, bytes);
        harness
            .watcher
            .report(vec![Change::At(harness.temp.root.clone())]);
        wait_listed(harness, 1).await;
        evaluated(harness).await;
    }

    /// Waits until `schedule.list` reports `count` schedules; the bound is one no healthy runtime
    /// reaches.
    async fn wait_listed(harness: &Harness, count: usize) {
        tokio::time::timeout(Duration::from_secs(60), async {
            while listed(harness).await.len() != count {
                tokio::time::sleep(Duration::from_millis(25)).await;
            }
        })
        .await
        .unwrap_or_else(|_| panic!("the runtime never listed {count} schedules"));
    }

    /// The IDs `schedule.list` reports.
    pub async fn listed(harness: &Harness) -> Vec<String> {
        let mut client = harness.local().await;
        let answer = client.call("schedule.list", json!({}), None).await;
        assert!(answer.ok, "{:?}", answer.error);
        answer.result.unwrap()["items"]
            .as_array()
            .unwrap()
            .iter()
            .map(|item| item["schedule_id"].as_str().unwrap().to_owned())
            .collect()
    }

    /// How many problems the runtime has recorded.
    pub async fn problems(harness: &Harness) -> usize {
        let mut client = harness.local().await;
        let answer = client.call("problem.list", json!({}), None).await;
        assert!(answer.ok, "{:?}", answer.error);
        answer.result.unwrap()["items"].as_array().unwrap().len()
    }

    pub async fn pause(harness: &Harness, id: &str) {
        let decision = Decision::Pause {
            running_flows: None,
        };
        harness.decide(id, &decision).await.unwrap();
    }

    /// The state, cause and generation `schedule.show` reports.
    pub async fn standing(harness: &Harness, id: &str) -> (Value, Value, Value) {
        let mut client = harness.local().await;
        let shown = show(&mut client, id).await;
        (
            shown["state"].clone(),
            shown["schedule"]["cause"].clone(),
            shown["schedule"]["generation"].clone(),
        )
    }

    /// The records on the chain that a person's approval or a schedule's decision appends.
    pub fn decisions(harness: &Harness) -> usize {
        harness
            .temp
            .open_store()
            .records()
            .unwrap()
            .iter()
            .filter(|record| {
                matches!(
                    record.payload,
                    Payload::Admission(_) | Payload::ScheduleEnablement(_)
                )
            })
            .count()
    }

    /// The basis and the generation each dispatched run of the command recorded, in order.
    pub fn bases(harness: &Harness, command_id: &str) -> Vec<(EligibilityBasis, Value)> {
        let db = harness.db();
        let mut rows = db
            .prepare(
                "SELECT d.invocation_json FROM dispatch_records d
                 JOIN runs r ON r.run_id = d.run_id WHERE r.command_id = ?1 ORDER BY r.rowid",
            )
            .unwrap();
        rows.query_map([command_id], |row| row.get::<_, String>(0))
            .unwrap()
            .map(|json| {
                let invocation: Value = serde_json::from_str(&json.unwrap()).unwrap();
                let evidence = invocation["basis"]["eligibility"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .find(|found| found["command_id"] == command_id)
                    .unwrap()
                    .clone();
                (
                    serde_json::from_value(evidence["basis"].clone()).unwrap(),
                    invocation["generation"].clone(),
                )
            })
            .collect()
    }
}

use helpers::*;

/// A low-risk file's schedule is on as soon as the file is there, from that instant, and its runs
/// record that they rested on no approval. Nothing on the chain says anyone decided it.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_low_risk_files_schedule_turns_on_by_itself_from_that_instant() {
    let (mut harness, fake) = harness("2026-06-01T06:30:00Z");
    harness.start().await;
    write(&harness, NAME, &report(&json!([catching_up()]))).await;

    let id = only(&harness);
    let mut client = harness.local().await;
    let shown = show(&mut client, &id).await;
    assert_eq!(shown["state"], "enabled");
    assert_eq!(shown["schedule"]["revision"], 1);
    assert_eq!(shown["schedule"]["generation"], Value::Null);
    assert_eq!(shown["admission_generation"], Value::Null);
    assert_eq!(shown["enable_refusal"], Value::Null);
    assert_eq!(shown["enablement_recorded_at"], Value::Null);
    assert_eq!(
        shown["next_due_at"],
        to_time(instant("2026-06-01T07:00:00Z"))
    );
    // 06:00 came due before the file, within the three hours a missed run may be late.
    assert!(settled(&harness).is_empty(), "{:?}", settled(&harness));

    harness.advance_to(instant("2026-06-01T08:30:00Z"), 0).await;
    assert_eq!(settled(&harness), ["07:00 dispatched", "08:00 dispatched"]);
    assert_eq!(fake.started().len(), 2);
    assert_eq!(
        bases(&harness, &child_id(SUFFIX)),
        vec![(EligibilityBasis::Ordinary, Value::Null); 2]
    );
    assert_eq!(decisions(&harness), 0);
    harness.stop().await;
}

/// Each edit takes effect from when it is read: a changed entry is the schedule's next revision,
/// a changed body keeps the revision, an added entry is a schedule of its own and a dropped one
/// is removed. Nothing due before an edit runs because of it, the policy that would run it late
/// notwithstanding.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn an_edit_applies_from_when_it_is_read_and_never_runs_what_was_due_before() {
    let (mut harness, fake) = harness("2026-06-01T06:30:00Z");
    let command = child_id(SUFFIX);
    let first = report(&json!([catching_up()]));
    harness.temp.write_command(NAME, &first);
    harness.start().await;
    evaluated(&harness).await;
    let id = only(&harness);

    // The Mac sleeps over 07:00 and 08:00, and the file changes before the scheduler looks.
    harness.clock.asleep_until(instant("2026-06-01T08:10:00Z"));
    let body = edited(&first, "\"%s\"", "\"%s\\n\"");
    write(&harness, NAME, &body).await;
    assert_eq!(
        settled(&harness),
        [
            "07:00 skipped missed asleep",
            "08:00 blocked needs_review eligibility_changed"
        ]
    );
    assert!(fake.started().is_empty());
    assert_eq!(
        held(&harness, &command),
        [(id.clone(), 1, "enabled".to_owned())]
    );

    // A changed entry and an added one.
    let mut half_hourly = hourly();
    half_hourly["timing"]["every_seconds"] = json!(1800);
    let two = file_schedules::with_schedule(&body, &json!([half_hourly, hourly()]));
    write(&harness, NAME, &two).await;
    let rows = held(&harness, &command);
    assert_eq!(rows.len(), 2);
    assert_eq!(rows[0], (id.clone(), 2, "enabled".to_owned()));
    assert_eq!(rows[1].1, 1);
    harness.advance_to(instant("2026-06-01T08:40:00Z"), 0).await;
    assert_eq!(settled(&harness).last().unwrap(), "08:30 dispatched");
    assert_eq!(fake.started().len(), 1);

    // The second entry gone, then the whole member.
    write(
        &harness,
        NAME,
        &file_schedules::with_schedule(&two, &json!([half_hourly])),
    )
    .await;
    assert_eq!(held(&harness, &command).len(), 1);
    write(
        &harness,
        NAME,
        &file_schedules::with_schedule(&two, &Value::Null),
    )
    .await;
    assert!(held(&harness, &command).is_empty());
    harness.advance_to(instant("2026-06-01T11:00:00Z"), 0).await;
    assert_eq!(fake.started().len(), 1);
    harness.stop().await;
}

/// An unchanged file keeps its schedule's missed-run policy through a sleep and through a restart,
/// and a file changed while the runtime was stopped starts afresh when it is read.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn an_unchanged_schedule_catches_up_over_a_restart_and_a_changed_one_never_does() {
    let (mut harness, fake) = harness("2026-06-01T06:30:00Z");
    let first = report(&json!([catching_up()]));
    harness.temp.write_command(NAME, &first);
    harness.start().await;
    evaluated(&harness).await;
    let id = only(&harness);

    harness.clock.asleep_until(instant("2026-06-01T07:20:00Z"));
    harness.fire().await;
    assert_eq!(settled(&harness), ["07:00 dispatched"]);

    harness.stop().await;
    harness.clock.awake(3_600_000);
    harness.start().await;
    evaluated(&harness).await;
    assert_eq!(settled(&harness), ["07:00 dispatched", "08:00 dispatched"]);
    assert_eq!(fake.started().len(), 2);

    harness.stop().await;
    harness.clock.awake(3_600_000);
    harness
        .temp
        .write_command(NAME, &edited(&first, "\"%s\"", "\"%s\\n\""));
    harness.start().await;
    evaluated(&harness).await;
    assert_eq!(
        settled(&harness).last().unwrap(),
        "09:00 blocked needs_review eligibility_changed"
    );
    assert_eq!(only(&harness), id);
    assert_eq!(fake.started().len(), 2);
    harness.advance_to(instant("2026-06-01T10:05:00Z"), 0).await;
    assert_eq!(settled(&harness).last().unwrap(), "10:00 dispatched");
    harness.stop().await;
}

/// A person's pause holds through every edit, the entry's own included, and only the person's
/// resume ends it, naming no generation. What came due meanwhile is recorded as paused.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_pause_outlasts_every_edit_and_a_resume_names_no_generation() {
    let (mut harness, fake) = harness("2026-06-01T06:30:00Z");
    let first = report(&json!([catching_up()]));
    harness.temp.write_command(NAME, &first);
    harness.start().await;
    evaluated(&harness).await;
    let id = only(&harness);
    pause(&harness, &id).await;
    assert_eq!(
        standing(&harness, &id).await,
        (json!("paused"), json!("person"), Value::Null)
    );

    let body = edited(&first, "\"%s\"", "\"%s\\n\"");
    write(&harness, NAME, &body).await;
    let mut slower = catching_up();
    slower["timing"]["every_seconds"] = json!(7200);
    write(
        &harness,
        NAME,
        &file_schedules::with_schedule(&body, &json!([slower])),
    )
    .await;
    assert_eq!(
        held(&harness, &child_id(SUFFIX)),
        [(id.clone(), 2, "paused".to_owned())]
    );
    harness.advance_to(instant("2026-06-01T09:00:00Z"), 0).await;
    evaluated(&harness).await;
    assert!(settled(&harness).is_empty());

    // A generation the command never had names nothing to resume against.
    let refused = harness
        .decide(
            &id,
            &Decision::Resume {
                generation: Some(1),
            },
        )
        .await
        .unwrap_err();
    assert_eq!(refused.details["reason"], "generation_not_current");
    harness
        .decide(&id, &Decision::Resume { generation: None })
        .await
        .unwrap();
    assert_eq!(
        standing(&harness, &id).await,
        (json!("enabled"), Value::Null, Value::Null)
    );
    let recorded: Vec<(bool, Option<u64>)> = harness
        .temp
        .open_store()
        .records()
        .unwrap()
        .into_iter()
        .filter_map(|record| match record.payload {
            Payload::ScheduleEnablement(enablement) => {
                Some((enablement.enabled, enablement.generation))
            }
            _ => None,
        })
        .collect();
    assert_eq!(recorded, [(false, None), (true, None)]);
    assert!(fake.started().is_empty());
    harness.advance_to(instant("2026-06-01T10:05:00Z"), 0).await;
    assert_eq!(
        settled(&harness),
        ["08:00 skipped paused person", "10:00 dispatched"]
    );
    harness.stop().await;
}

/// Everything that takes back what lets the version run stops its schedule by the next occurrence,
/// and none of it is made up for afterwards.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn whatever_stops_the_command_stops_its_schedule() {
    let command = child_id(SUFFIX);
    let revision = overcoil_format::full_file_revision(&report(&json!([catching_up()])));
    for (what, reason) in [
        ("a stricter setting", "needs_review eligibility_changed"),
        ("declined", "needs_review eligibility_changed"),
        ("the folder removed", "command_unavailable"),
        ("high risk now", "needs_review eligibility_changed"),
        ("asks each time now", "needs_review eligibility_changed"),
        ("disabled", "command_disabled"),
        ("archived", "command_unavailable"),
    ] {
        let (mut harness, fake) = harness("2026-06-01T06:30:00Z");
        let first = report(&json!([catching_up()]));
        harness.temp.write_command(NAME, &first);
        harness.start().await;
        harness.advance_to(instant("2026-06-01T07:30:00Z"), 0).await;
        assert_eq!(settled(&harness), ["07:00 dispatched"], "{what}");
        let id = only(&harness);

        match what {
            "a stricter setting" => {
                record(
                    &mut harness.temp.open_store(),
                    NEEDED_WHEN_SCHEDULE,
                    global(),
                    json!(true),
                    None,
                );
                evaluated(&harness).await;
            }
            "declined" => {
                let params = json!({"command_id": command, "note": "Not this one."});
                decide(&harness, "decision.reject", params).await;
            }
            "the folder removed" => {
                let params = json!({"root_id": harness.temp.root_id});
                decide(&harness, "decision.remove_root", params).await;
            }
            "high risk now" => {
                write(
                    &harness,
                    NAME,
                    &edited(&first, "risk: low", "risk: high\nrun: automatic"),
                )
                .await;
            }
            "asks each time now" => {
                write(
                    &harness,
                    NAME,
                    &edited(&first, "risk: low", "risk: low\nrun: touch_id"),
                )
                .await;
            }
            "disabled" => {
                let params = json!({"command_id": command, "disabled": true, "presence": null});
                decide(&harness, "decision.disable_command", params).await;
            }
            _ => {
                let params = json!({"command_id": command, "full_file_revision": revision});
                decide(&harness, "decision.archive_command", params).await;
            }
        }
        if !["disabled", "archived"].contains(&what) {
            assert_eq!(
                standing(&harness, &id).await,
                (
                    json!("needs_review"),
                    json!("eligibility_changed"),
                    Value::Null
                ),
                "{what}"
            );
        }
        harness.advance_to(instant("2026-06-01T08:30:00Z"), 0).await;
        evaluated(&harness).await;
        let found = settled(&harness);
        assert_eq!(found.len(), 2, "{what}: {found:?}");
        let outcome = if what == "archived" {
            "skipped"
        } else {
            "blocked"
        };
        assert_eq!(found[1], format!("08:00 {outcome} {reason}"), "{what}");
        assert_eq!(fake.started().len(), 1, "{what}");
        assert_eq!(only(&harness), id, "{what}: held, never removed");
        harness.stop().await;
    }
}

/// A deleted command's schedule leaves the list, raises nothing while it is gone and keeps one
/// record of what came due. With the file back it goes on from then, and one the person paused is
/// still paused.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_deleted_commands_schedule_is_hidden_and_quiet_until_the_file_is_back() {
    for paused in [false, true] {
        let (mut harness, fake) = harness("2026-06-01T06:30:00Z");
        let bytes = report(&json!([catching_up()]));
        harness.temp.write_command(NAME, &bytes);
        harness.start().await;
        harness.advance_to(instant("2026-06-01T07:30:00Z"), 0).await;
        let id = only(&harness);
        if paused {
            pause(&harness, &id).await;
        }
        let ran = fake.started().len();

        remove(&harness, NAME).await;
        for hour in ["08", "09", "10"] {
            harness
                .advance_to(instant(&format!("2026-06-01T{hour}:30:00Z")), 0)
                .await;
        }
        assert_eq!(listed(&harness).await, Vec::<String>::new());
        assert_eq!(problems(&harness).await, 0);
        assert_eq!(fake.started().len(), ran);
        if !paused {
            assert_eq!(
                settled(&harness),
                [
                    "07:00 dispatched",
                    "08:00 10:00 skipped command_unavailable"
                ]
            );
        }

        put_back(&harness, NAME, &bytes).await;
        assert_eq!(listed(&harness).await, std::slice::from_ref(&id));
        let state = if paused { "paused" } else { "enabled" };
        assert_eq!(standing(&harness, &id).await.0, json!(state));
        assert_eq!(fake.started().len(), ran, "nothing is made up for");
        harness.advance_to(instant("2026-06-01T11:30:00Z"), 0).await;
        assert_eq!(fake.started().len(), ran + usize::from(!paused));
        harness.stop().await;
    }
}

/// A lockdown pauses the schedule, and only a person's resume starts it again, with no record of
/// its own since nobody paused it.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_lockdown_pauses_a_schedule_without_approval() {
    let (mut harness, fake) = harness("2026-06-01T06:30:00Z");
    harness
        .temp
        .write_command(NAME, &report(&json!([hourly()])));
    harness.start().await;
    evaluated(&harness).await;
    let command = child_id(SUFFIX);
    harness.temp.keys.remove(KeyItem::Key);
    harness.advance_to(instant("2026-06-01T07:30:00Z"), 0).await;
    evaluated(&harness).await;
    assert_eq!(held(&harness, &command)[0].2, "paused");
    harness.advance_to(instant("2026-06-01T09:30:00Z"), 0).await;
    assert!(fake.started().is_empty());
    harness.stop().await;
}

/// The same bytes that stopped qualifying and qualify again start from then: what came due while
/// they didn't is recorded as blocked once, and never runs.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_schedule_that_qualifies_again_starts_from_then() {
    let (mut harness, fake) = harness("2026-06-01T06:30:00Z");
    harness
        .temp
        .write_command(NAME, &report(&json!([catching_up()])));
    record(
        &mut harness.temp.open_store(),
        NEEDED_WHEN_SCHEDULE,
        global(),
        json!(true),
        None,
    );
    harness.start().await;
    evaluated(&harness).await;
    assert!(held(&harness, &child_id(SUFFIX)).is_empty(), "never on yet");
    harness.advance_to(instant("2026-06-01T07:30:00Z"), 0).await;
    let set = |harness: &Harness, value: bool| {
        record(
            &mut harness.temp.open_store(),
            NEEDED_WHEN_SCHEDULE,
            global(),
            json!(value),
            None,
        );
    };
    set(&harness, false);
    evaluated(&harness).await;
    let id = only(&harness);
    assert!(settled(&harness).is_empty());

    set(&harness, true);
    evaluated(&harness).await;
    harness.advance_to(instant("2026-06-01T08:30:00Z"), 0).await;
    // It sleeps over 09:00, and the person lets it run again before the scheduler looks.
    harness.clock.asleep_until(instant("2026-06-01T09:10:00Z"));
    set(&harness, false);
    evaluated(&harness).await;
    assert_eq!(
        settled(&harness),
        [
            "08:00 blocked needs_review eligibility_changed",
            "09:00 blocked needs_review eligibility_changed"
        ]
    );
    assert!(fake.started().is_empty());
    assert_eq!(only(&harness), id);
    harness.advance_to(instant("2026-06-01T10:05:00Z"), 0).await;
    assert_eq!(settled(&harness).last().unwrap(), "10:00 dispatched");
    harness.stop().await;
}

/// The setting that asks before a command uses a secret reaches its schedule, and leaves the
/// schedule of one that uses none alone.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_stricter_setting_holds_only_the_schedules_it_covers() {
    let (mut harness, _fake) = harness("2026-06-01T06:30:00Z");
    let entries = json!([hourly()]);
    harness.temp.write_command(NAME, &report(&entries));
    let sending = edited(
        &low("0a02", "sending", &entries),
        "risk: low",
        "risk: low\nenv:\n  TOKEN: {secret: token}",
    );
    harness.temp.write_command("sending", &sending);
    record(
        &mut harness.temp.open_store(),
        ACCESS,
        global(),
        json!(true),
        None,
    );
    harness.start().await;
    evaluated(&harness).await;
    assert_eq!(held(&harness, &child_id(SUFFIX)).len(), 1);
    assert!(held(&harness, &child_id("0a02")).is_empty());
    harness.stop().await;
}

/// An occurrence still waiting for its boundary never outlives what it was claimed on. An edit of
/// the timing or of the body cancels it as revised, or for review when its boundary meets the
/// edited file before the evaluation that records the revision does, and a setting turned stricter
/// meanwhile stops it at the boundary, before the scheduler looks again. The run is cancelled each
/// time, never refused.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_change_stops_the_occurrence_still_waiting() {
    let mut slower = hourly();
    slower["timing"]["every_seconds"] = json!(7200);
    for what in ["timing", "body", "setting"] {
        let (mut harness, fake) = harness("2026-06-01T06:30:00Z");
        harness.limits.running = 1;
        let first = report(&json!([hourly()]));
        harness.temp.write_command(NAME, &first);
        let holding = harness.command(0, "holding", 0, overcoil_store::invocation::Scope::AnyValid);
        harness.start().await;
        evaluated(&harness).await;

        // A held run takes the only place, so 07:00's waits.
        harness.hold();
        crate::scheduling::overlapping::request(&harness, "holding", "hold-1").await;
        let count =
            |sql: &str| -> i64 { harness.db().query_row(sql, [], |row| row.get(0)).unwrap() };
        let until = async |sql: &str| {
            tokio::time::timeout(support::BOUND, async {
                while count(sql) == 0 {
                    tokio::time::sleep(std::time::Duration::from_millis(2)).await;
                }
            })
            .await
            .unwrap_or_else(|_| panic!("never: {sql}"));
        };
        until("SELECT count(*) FROM runs WHERE state = 'running'").await;
        harness.clock.awake(1_800_000);
        overcoil_runtime::clock::Waiter::nudge(harness.waiter.as_ref());
        until("SELECT count(*) FROM runs WHERE state = 'queued'").await;

        let next = match what {
            "timing" => Some(file_schedules::with_schedule(&first, &json!([slower]))),
            "body" => Some(edited(&first, "\"%s\"", "\"%s\\n\"")),
            _ => None,
        };
        let review = "07:00 blocked needs_review eligibility_changed";
        let expected = if let Some(next) = next {
            let mut client = harness.local().await;
            file_schedules::serve(&harness.temp, &harness.watcher, &mut client, NAME, &next).await;
            &["07:00 blocked revised", review][..]
        } else {
            record(
                &mut harness.temp.open_store(),
                NEEDED_WHEN_SCHEDULE,
                global(),
                json!(true),
                None,
            );
            std::fs::write(harness.release_file(), b"").unwrap();
            &[review][..]
        };
        until("SELECT count(*) FROM occurrences WHERE outcome = 'blocked'").await;
        evaluated(&harness).await;
        let found = settled(&harness);
        assert_eq!(found.len(), 1, "{what}: {found:?}");
        assert!(expected.contains(&found[0].as_str()), "{what}: {found:?}");
        assert_eq!(
            count(
                "SELECT count(*) FROM runs WHERE schedule_id IS NOT NULL AND state = 'cancelled'"
            ),
            1,
            "{what}"
        );
        assert!(fake.started().is_empty());
        assert!(!holding.is_empty());
        harness.stop().await;
    }
}

/// An edit on disk that the catalogue doesn't hold yet stops a waiting occurrence at its boundary,
/// which reads the file: the run is cancelled for review, never refused.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn an_edit_the_catalogue_has_not_read_cancels_the_run_at_its_boundary() {
    let (mut harness, fake) = harness("2026-06-01T06:30:00Z");
    harness.limits.running = 1;
    let first = report(&json!([hourly()]));
    harness.temp.write_command(NAME, &first);
    harness.command(0, "holding", 0, overcoil_store::invocation::Scope::AnyValid);
    harness.start().await;
    evaluated(&harness).await;

    harness.hold();
    crate::scheduling::overlapping::request(&harness, "holding", "hold-1").await;
    let count = |sql: &str| -> i64 { harness.db().query_row(sql, [], |row| row.get(0)).unwrap() };
    let until = async |sql: &str| {
        tokio::time::timeout(support::BOUND, async {
            while count(sql) == 0 {
                tokio::time::sleep(std::time::Duration::from_millis(2)).await;
            }
        })
        .await
        .unwrap_or_else(|_| panic!("never: {sql}"));
    };
    until("SELECT count(*) FROM runs WHERE state = 'running'").await;
    harness.clock.awake(1_800_000);
    overcoil_runtime::clock::Waiter::nudge(harness.waiter.as_ref());
    until("SELECT count(*) FROM runs WHERE state = 'queued'").await;

    // No change is reported, so the catalogue goes on serving the first version.
    harness
        .temp
        .write_command(NAME, &edited(&first, "\"%s\"", "\"%s\\n\""));
    std::fs::write(harness.release_file(), b"").unwrap();
    until("SELECT count(*) FROM occurrences WHERE outcome = 'blocked'").await;
    assert_eq!(
        settled(&harness),
        ["07:00 blocked needs_review eligibility_changed"]
    );
    assert_eq!(
        count("SELECT count(*) FROM runs WHERE schedule_id IS NOT NULL AND state = 'cancelled'"),
        1
    );
    assert!(fake.started().is_empty());
    harness.stop().await;
}

/// A high-risk version waits for its approval, which starts it from then as before, and its
/// schedule rests on that approval. A later low-risk version leaves the approval behind.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_high_risk_version_waits_for_its_approval_and_a_low_one_takes_over() {
    let (mut harness, fake) = harness("2026-06-01T06:30:00Z");
    let command = child_id(SUFFIX);
    let low = report(&json!([catching_up()]));
    let high = edited(&low, "risk: low", "risk: high\nrun: automatic");
    harness.temp.write_command(NAME, &high);
    harness.start().await;
    harness.advance_to(instant("2026-06-01T07:30:00Z"), 0).await;
    assert!(held(&harness, &command).is_empty());

    let mut app = harness.app().await;
    let approved = file_schedules::approve_present(&mut app, &command).await;
    assert!(approved.ok, "{:?}", approved.error);
    evaluated(&harness).await;
    let id = only(&harness);
    assert_eq!(
        standing(&harness, &id).await,
        (json!("enabled"), Value::Null, json!(1))
    );
    assert!(settled(&harness).is_empty());
    harness.advance_to(instant("2026-06-01T08:30:00Z"), 0).await;
    write(&harness, NAME, &low).await;
    assert_eq!(
        standing(&harness, &id).await,
        (json!("enabled"), Value::Null, Value::Null)
    );
    harness.advance_to(instant("2026-06-01T09:30:00Z"), 0).await;
    assert_eq!(settled(&harness), ["08:00 dispatched", "09:00 dispatched"]);
    assert_eq!(
        bases(&harness, &command),
        [
            (EligibilityBasis::Admitted, json!(1)),
            (EligibilityBasis::Ordinary, Value::Null)
        ]
    );
    assert_eq!(fake.started().len(), 1, "only the second ran without one");
    harness.stop().await;
}

/// Files that can't run with nobody there turn nothing on: one that asks on each run, and one
/// whose saved input names a protected folder its file doesn't open.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_file_that_cant_run_unattended_turns_nothing_on() {
    let (mut harness, _fake) = harness("2026-06-01T06:30:00Z");
    let person = harness.temp.person();
    let touch_id = edited(
        &report(&json!([hourly()])),
        "risk: low",
        "risk: low\nrun: touch_id",
    );
    harness.temp.write_command(NAME, &touch_id);
    let mut saved = hourly();
    let folder = person.home.join("Documents");
    std::fs::create_dir_all(&folder).unwrap();
    saved["inputs"] = json!({"word": folder});
    let reading = edited(
        &variant(
            "0a02",
            "reading",
            "[\"/usr/bin/printf\", \"%s\", {\"param\": \"word\"}]",
        ),
        "    type: text\n    default: hello\n",
        "    type: path\n",
    );
    harness.login_user = Some(person);
    harness.temp.write_command(
        "reading",
        &file_schedules::with_schedule(&reading, &json!([saved])),
    );
    harness.start().await;
    evaluated(&harness).await;
    assert!(held(&harness, &child_id(SUFFIX)).is_empty());
    assert!(held(&harness, &child_id("0a02")).is_empty());
    harness.stop().await;
}

/// A low-risk flow's schedule turns on by itself once every step that runs with nobody there can:
/// a high-risk step holds it until that command's own approval, which runs nothing due before,
/// and withdrawing the approval stops it again.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_low_risk_flows_schedule_waits_only_for_its_steps() {
    let (mut harness, fake) = harness("2026-06-01T06:30:00Z");
    let block = format!(
        "steps:\n{}{}result: [second]\n",
        step("first", SUFFIX, "hi", "stop"),
        step("second", "0a02", "{input: word}", "stop"),
    );
    let morning =
        file_schedules::with_schedule(&flow(FLOW, "morning", 60, &block), &json!([catching_up()]));
    harness.temp.write_command(NAME, &report(&Value::Null));
    let second = low("0a02", "second", &Value::Null);
    harness.temp.write_command("second", &second);
    harness.temp.write_command("morning", &morning);
    harness.start().await;
    harness.advance_to(instant("2026-06-01T07:30:00Z"), 0).await;
    assert_eq!(settled(&harness), ["07:00 dispatched"]);
    assert_eq!(fake.started().len(), 2);
    assert_eq!(
        bases(&harness, FLOW),
        [(EligibilityBasis::Ordinary, Value::Null)]
    );
    let id = held(&harness, FLOW)[0].0.clone();
    let mut client = harness.local().await;
    let forecasts = show(&mut client, &id).await["step_forecasts"].clone();
    assert_eq!(
        forecasts,
        json!([
            {"step": "first", "forecast": "unattended", "reason": null},
            {"step": "second", "forecast": "unattended", "reason": null}
        ])
    );

    // A step that is high risk now and never approved.
    write(
        &harness,
        "second",
        &edited(&second, "risk: low", "risk: high\nrun: automatic"),
    )
    .await;
    assert_eq!(standing(&harness, &id).await.0, "needs_review");
    harness.advance_to(instant("2026-06-01T08:30:00Z"), 0).await;
    assert_eq!(settled(&harness).len(), 2);
    assert_eq!(fake.started().len(), 2, "no step of it starts");

    let mut app = harness.app().await;
    let approved = file_schedules::approve_present(&mut app, &child_id("0a02")).await;
    assert!(approved.ok, "{:?}", approved.error);
    evaluated(&harness).await;
    assert_eq!(
        standing(&harness, &id).await,
        (json!("enabled"), Value::Null, Value::Null)
    );
    assert_eq!(settled(&harness).len(), 2, "08:00 isn't made up for");
    harness.advance_to(instant("2026-06-01T09:30:00Z"), 0).await;
    assert_eq!(settled(&harness).last().unwrap(), "09:00 dispatched");
    assert_eq!(
        fake.started().len(),
        3,
        "the approved step isn't disclaimed"
    );

    decide(
        &harness,
        "decision.revoke_admission",
        json!({"command_id": child_id("0a02")}),
    )
    .await;
    harness.advance_to(instant("2026-06-01T10:30:00Z"), 0).await;
    assert_eq!(standing(&harness, &id).await.0, "needs_review");
    assert_eq!(settled(&harness).len(), 4);
    assert_eq!(fake.started().len(), 3);
    harness.stop().await;
}

/// A file that can't be read as a command is no removal: its schedule waits, and runs again once
/// the file is back.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_broken_file_holds_its_schedule_and_removes_nothing() {
    let (mut harness, fake) = harness("2026-06-01T06:30:00Z");
    let first = report(&json!([hourly()]));
    harness.temp.write_command(NAME, &first);
    harness.start().await;
    evaluated(&harness).await;
    let id = only(&harness);
    write(&harness, NAME, &edited(&first, "risk: low", "risk: lowish")).await;
    assert_eq!(only(&harness), id);
    harness.advance_to(instant("2026-06-01T07:30:00Z"), 0).await;
    assert!(fake.started().is_empty());
    write(&harness, NAME, &first).await;
    harness.advance_to(instant("2026-06-01T08:30:00Z"), 0).await;
    assert_eq!(settled(&harness).last().unwrap(), "08:00 dispatched");
    assert_eq!(only(&harness), id);
    harness.stop().await;
}
