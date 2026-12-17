//! The Schedules window's new timing over the real socket (`spec/policy/decisions.md`,
//! `decision.set_schedule_timing`): the runtime rewrites one entry's `timing` in the command's
//! file and nothing else, and the one presence assertion approves the version it writes, so the
//! schedule keeps its ID, takes its next revision and comes due by the new timing. Every refusal
//! comes before anything is written: a stale revision, a file changed and not yet approved, a
//! timing the schema or the tz database refuses or a `once` timing in a gap, a schedule the
//! decision can't name, an approval that isn't the one the file's run setting records, a
//! `touch_id` command, and a missing or mismatched assertion.

#![cfg(debug_assertions)]

use crate::scheduling::helpers::{Harness, instant, show};
use crate::support;

use overcoil_protocol::envelope::Response;
use overcoil_runtime::gates::Limits;
use overcoil_store::invocation::Scope;
use overcoil_store::policy::{Payload, Policy};
use serde_json::{Map, Value, json};
use support::{Client, answering, appended_and_consumed, file_schedules};

#[cfg(test)]
mod helpers {
    use super::*;

    pub fn daily(time: &str) -> Value {
        json!({"kind": "daily", "times": [time], "time_zone": "UTC"})
    }

    /// The command `report`'s file, admitted under `allow_scoped` for any valid input, holding a
    /// daily schedule at 09:00 UTC with saved inputs and an hourly one, approved with one tap in
    /// a runtime whose clock reads 06:00 UTC on 1 June 2026; with the command's and the two
    /// schedules' IDs.
    pub async fn scheduled() -> (Harness, String, String, String) {
        let mut harness = Harness::new(instant("2026-06-01T06:00:00Z"), Limits::default());
        let report = harness.command(0, "report", 0, Scope::AnyValid);
        harness.start().await;
        let ids = harness
            .schedule(
                "report",
                &report,
                &json!([
                    {"timing": daily("09:00"), "inputs": {"word": "morning"}},
                    {"timing": {"kind": "interval", "anchor": "2026-06-01T00:00:00Z", "every_seconds": 3600}},
                ]),
            )
            .await;
        let [first, second] = <[String; 2]>::try_from(ids).unwrap();
        (harness, report, first, second)
    }

    pub fn file(harness: &Harness) -> Vec<u8> {
        std::fs::read(harness.temp.root.join("report.md")).unwrap()
    }

    pub fn revision(harness: &Harness) -> String {
        overcoil_format::full_file_revision(&file(harness))
    }

    /// The decision's parameters, without `presence`.
    pub fn decision(command_id: &str, schedule_id: &str, timing: Value, revision: &str) -> Value {
        json!({
            "command_id": command_id,
            "schedule_id": schedule_id,
            "timing": timing,
            "expected_revision": revision,
        })
    }

    /// `decision.challenge` naming the decision.
    pub async fn challenge(app: &mut Client, decision: &Value) -> Response {
        app.call(
            "decision.challenge",
            json!({"set_schedule_timing": decision}),
            None,
        )
        .await
    }

    /// The decision as the app makes it: a challenge, then the decision with the assertion that
    /// answers it.
    pub async fn decide(app: &mut Client, decision: &Value) -> Response {
        let issued = challenge(app, decision).await;
        let Some(issued) = issued.result else {
            return issued;
        };
        let mut params = decision.clone();
        params["presence"] = answering(&issued["challenge"]);
        app.call("decision.set_schedule_timing", params, None).await
    }

    /// The decision carrying `presence` as it is, with no challenge drawn for it.
    pub async fn unasserted(app: &mut Client, decision: &Value, presence: Value) -> Response {
        let mut params = decision.clone();
        params["presence"] = presence;
        app.call("decision.set_schedule_timing", params, None).await
    }

    pub fn ok(response: Response) -> Map<String, Value> {
        assert!(response.ok, "{:?}", response.error);
        response.result.unwrap()
    }

    /// The code, the field and the details' `reason` of a refusal.
    pub fn refusal(response: &Response) -> (String, Option<String>, Option<String>) {
        let error = response.error.as_ref().expect("a refusal");
        (
            error.code.clone(),
            error.field.clone(),
            error
                .details
                .get("reason")
                .and_then(Value::as_str)
                .map(str::to_owned),
        )
    }
}

use helpers::*;

/// The happy path: the challenge binds the admission of the file as the edit writes it, the
/// decision rewrites only the entry's `timing`, appends that admission and nothing else, and the
/// schedule keeps its ID, takes its next revision and comes due by the new timing; the other
/// schedule is untouched.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_new_timing_is_written_and_approved_with_one_touch_id() {
    let (harness, report, first, second) = scheduled().await;
    let before = file(&harness);
    let weekly = json!({
        "kind": "weekly", "days": ["monday", "wednesday"], "times": ["07:15"],
        "time_zone": "Europe/Belgrade",
    });
    let decided = decision(&report, &first, weekly.clone(), &revision(&harness));
    let mut app = harness.app().await;
    let appended = appended_and_consumed(&harness.temp);

    let issued = ok(challenge(&mut app, &decided).await);
    let payload = &issued["payload"];
    assert_eq!(payload["kind"], "admission", "{payload}");
    assert_eq!(payload["generation"], 3);
    let written = overcoil_format::set_schedule_timing(&before, 0, &weekly).unwrap();
    assert_eq!(
        payload["full_file_revision"],
        overcoil_format::full_file_revision(&written),
        "the challenge binds the exact bytes the edit writes"
    );
    assert_eq!(
        payload["executable_digest"],
        overcoil_format::parse_document(&written)
            .document
            .unwrap()
            .executable_digest()
    );

    let hold = harness.waiter.armed();
    harness.hold();
    let result = ok(decide(&mut app, &decided).await);
    harness.settled(hold).await;
    let after = file(&harness);
    assert_eq!(after, written);
    let (before_text, after_text) = (
        String::from_utf8(before).unwrap(),
        String::from_utf8(after.clone()).unwrap(),
    );
    let old = "      kind: daily\n      times: [\"09:00\"]\n      time_zone: UTC\n";
    let new = "      kind: weekly\n      days: [monday, wednesday]\n      times: [\"07:15\"]\n      time_zone: Europe/Belgrade\n";
    assert!(
        before_text.contains(old),
        "the entry as written:\n{before_text}"
    );
    assert_eq!(
        after_text,
        before_text.replacen(old, new, 1),
        "only the timing changed"
    );
    assert_eq!(result["generation"], 3);
    assert_eq!(
        result["full_file_revision"],
        overcoil_format::full_file_revision(&after)
    );
    assert_eq!(result["schedule_id"], json!(first));
    assert_eq!(result["schedule"]["revision"], 2);
    assert_eq!(result["schedule"]["timing"], weekly);
    assert_eq!(result.get("appended"), None);
    let (records, consumed) = appended_and_consumed(&harness.temp);
    assert_eq!(
        (records, consumed),
        (appended.0 + 1, appended.1 + 1),
        "one admission, and the challenge consumed"
    );
    let latest = harness.temp.open_store().records().unwrap();
    let Payload::Admission(admission) = &latest.last().unwrap().payload else {
        panic!("the decision appends an admission");
    };
    assert_eq!(admission.generation, 3);
    assert_eq!(
        admission.full_file_revision,
        overcoil_format::full_file_revision(&after)
    );
    assert_eq!(admission.policy, Policy::AllowScoped);
    assert_eq!(admission.scope, Some(Scope::AnyValid));

    let mut client = harness.local().await;
    let shown = show(&mut client, &first).await;
    assert_eq!(shown["state"], "enabled");
    assert_eq!(shown["revision"], 2);
    assert_eq!(shown["schedule"]["generation"], 3);
    // Monday 1 June 2026, 07:15 in Belgrade, is 05:15 UTC, before the decision: the next is
    // Wednesday's.
    assert_eq!(shown["next_due_at"], "2026-06-03T05:15:00Z");
    let other = show(&mut client, &second).await;
    assert_eq!(other["revision"], 1, "the other schedule is untouched");
    assert_eq!(other["state"], "enabled");
    let shown = show(&mut client, &first).await;
    assert_eq!(shown["recent_occurrences"], json!([]), "{shown:?}");

    // The next occurrence runs by the new timing: 09:00 UTC passes with nothing due.
    harness.advance_to(instant("2026-06-03T05:20:00Z"), 0).await;
    let shown = show(&mut client, &first).await;
    assert_eq!(shown["last_occurrence"]["due_at"], "2026-06-03T05:15:00Z");
    assert_eq!(shown["last_occurrence"]["revision"], 2);
    assert_eq!(shown["last_occurrence"]["outcome"], "dispatched");
}

/// Presence is always required, and an assertion binds exactly the decision it was drawn for:
/// none, one answering another decision's challenge and one whose fingerprint was changed each
/// refuse it with nothing written or appended.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_new_timing_never_commits_without_its_own_assertion() {
    let (harness, report, first, _) = scheduled().await;
    let before = file(&harness);
    let decided = decision(&report, &first, daily("10:00"), &revision(&harness));
    let mut app = harness.app().await;
    let appended = appended_and_consumed(&harness.temp);

    let missing = unasserted(&mut app, &decided, Value::Null).await;
    assert_eq!(
        refusal(&missing),
        (
            "presence_required".to_owned(),
            None,
            Some("missing".to_owned())
        )
    );

    // A challenge drawn for another timing doesn't bind this one.
    let other = decision(&report, &first, daily("11:00"), &revision(&harness));
    let issued = ok(challenge(&mut app, &other).await);
    let mismatched = unasserted(&mut app, &decided, answering(&issued["challenge"])).await;
    assert_eq!(
        refusal(&mismatched).0,
        "presence_required",
        "{mismatched:?}"
    );
    assert_eq!(refusal(&mismatched).2.as_deref(), Some("decision_mismatch"));

    let issued = ok(challenge(&mut app, &decided).await);
    let mut forged = answering(&issued["challenge"]);
    forged["decision_fingerprint"] = json!("0".repeat(64));
    let forged = unasserted(&mut app, &decided, forged).await;
    assert_eq!(refusal(&forged).0, "presence_required", "{forged:?}");

    assert_eq!(file(&harness), before, "nothing was written");
    assert_eq!(
        appended_and_consumed(&harness.temp).0,
        appended.0,
        "nothing was appended"
    );
    // The challenge drawn for the decision itself still commits it.
    let unused = answering(&issued["challenge"]);
    let accepted = ok(unasserted(&mut app, &decided, unused).await);
    assert_eq!(accepted["schedule"]["revision"], 2);
}

/// Every refusal before the approval question: the timing's shape, its zone and a `once` gap at
/// the member at fault, in the decision and in its challenge; a timing equal to the entry's; a
/// schedule no one lists or another command's; a stale revision; and a file changed and not
/// yet approved. Each leaves the file and the chain as they were.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_refused_timing_writes_nothing() {
    let (harness, report, first, _) = scheduled().await;
    let other = harness.command(1, "other", 0, Scope::AnyValid);
    let others = harness
        .schedule("other", &other, &json!([{"timing": daily("12:00")}]))
        .await;
    let before = file(&harness);
    let current = revision(&harness);
    let mut app = harness.app().await;
    let appended = appended_and_consumed(&harness.temp);

    let refused = [
        (
            decision(
                &report,
                &first,
                json!({"kind": "daily", "times": [], "time_zone": "UTC"}),
                &current,
            ),
            ("invalid_params", Some("/params/timing/times"), None),
        ),
        (
            decision(
                &report,
                &first,
                json!({"kind": "hourly", "time_zone": "UTC"}),
                &current,
            ),
            ("invalid_params", Some("/params/timing/kind"), None),
        ),
        (
            decision(
                &report,
                &first,
                json!({"kind": "daily", "times": ["09:00"], "time_zone": "Mars/Olympus"}),
                &current,
            ),
            ("invalid_params", Some("/params/timing/time_zone"), None),
        ),
        (
            // Clocks in Belgrade jump from 02:00 to 03:00 on 29 March 2026.
            decision(
                &report,
                &first,
                json!({"kind": "once", "local": "2026-03-29T02:30:00", "time_zone": "Europe/Belgrade"}),
                &current,
            ),
            ("invalid_params", Some("/params/timing/local"), None),
        ),
        (
            decision(&report, &first, daily("09:00"), &current),
            ("invalid_params", Some("/params/timing"), None),
        ),
        (
            decision(
                &report,
                "sch_01j8x3k9m2p4q6r8s0t2v4w6y8",
                daily("10:00"),
                &current,
            ),
            ("not_found", Some("/params/schedule_id"), None),
        ),
        (
            decision(&report, &others[0], daily("10:00"), &current),
            ("invalid_params", Some("/params/schedule_id"), None),
        ),
        (
            decision(&report, &first, daily("10:00"), &"0".repeat(64)),
            ("revision_conflict", Some("/params/expected_revision"), None),
        ),
    ];
    for (decided, (code, field, reason)) in &refused {
        let response = unasserted(&mut app, decided, Value::Null).await;
        assert_eq!(
            refusal(&response),
            (
                (*code).to_owned(),
                field.map(str::to_owned),
                reason.map(str::to_owned)
            ),
            "{decided}: {response:?}"
        );
    }
    // A challenge points into its own member.
    let gap = &refused[3].0;
    let issued = challenge(&mut app, gap).await;
    assert_eq!(
        refusal(&issued).1.as_deref(),
        Some("/params/set_schedule_timing/timing/local")
    );
    let same = challenge(&mut app, &refused[4].0).await;
    assert_eq!(
        refusal(&same).1.as_deref(),
        Some("/params/set_schedule_timing/timing")
    );

    // A file changed since its approval: the window's revision is stale, and the new one is a
    // version only its own review approves.
    let mut client = harness.local().await;
    let changed = String::from_utf8(before.clone())
        .unwrap()
        .replace("word: morning", "word: evening")
        .into_bytes();
    file_schedules::serve(
        &harness.temp,
        &harness.watcher,
        &mut client,
        "report",
        &changed,
    )
    .await;
    let stale = unasserted(
        &mut app,
        &decision(&report, &first, daily("10:00"), &current),
        Value::Null,
    )
    .await;
    assert_eq!(refusal(&stale).0, "revision_conflict");
    let unapproved = decision(
        &report,
        &first,
        daily("10:00"),
        &overcoil_format::full_file_revision(&changed),
    );
    for response in [
        challenge(&mut app, &unapproved).await,
        unasserted(&mut app, &unapproved, Value::Null).await,
    ] {
        assert_eq!(
            refusal(&response),
            (
                "schedule_refused".to_owned(),
                None,
                Some("file_changed".to_owned())
            )
        );
    }
    assert_eq!(file(&harness), changed, "nothing was written");
    assert_eq!(appended_and_consumed(&harness.temp), appended);
}

/// The admission repeats the approval in force, so only one the file's run setting would record
/// now can carry it: an approval narrowed to exact inputs is `approval_differs`, and a
/// `touch_id` command, which can't be scheduled, is `policy_not_allow_scoped`. Neither writes.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn only_an_approval_the_run_setting_records_carries_a_new_timing() {
    let (mut harness, report, first, _) = scheduled().await;
    let approved = file(&harness);

    // An approval recorded with an exact scope, as one under the earlier run policies was.
    harness.stop().await;
    {
        let mut store = harness.temp.open_store();
        harness.temp.admit(
            &mut store,
            "report.md",
            &approved,
            Policy::AllowScoped,
            Some(Scope::Exact {
                inputs: serde_json::from_value(json!({"word": "morning"})).unwrap(),
            }),
        );
    }
    harness.start().await;
    let mut app = harness.app().await;
    let decided = decision(&report, &first, daily("10:00"), &revision(&harness));
    let appended = appended_and_consumed(&harness.temp);
    for response in [
        challenge(&mut app, &decided).await,
        unasserted(&mut app, &decided, Value::Null).await,
    ] {
        assert_eq!(
            refusal(&response),
            (
                "schedule_refused".to_owned(),
                None,
                Some("approval_differs".to_owned())
            ),
            "{response:?}"
        );
    }
    assert_eq!(file(&harness), approved);
    assert_eq!(appended_and_consumed(&harness.temp), appended);

    // The same file asking for Touch ID on every run, approved as the run setting records it.
    harness.stop().await;
    let touch_id = support::touch_id(approved.clone());
    harness.temp.write_command("report", &touch_id);
    {
        let mut store = harness.temp.open_store();
        harness
            .temp
            .admit(&mut store, "report.md", &touch_id, Policy::Confirm, None);
    }
    harness.start().await;
    let mut app = harness.app().await;
    let decided = decision(&report, &first, daily("10:00"), &revision(&harness));
    let appended = appended_and_consumed(&harness.temp);
    for response in [
        challenge(&mut app, &decided).await,
        unasserted(&mut app, &decided, Value::Null).await,
    ] {
        assert_eq!(
            refusal(&response),
            (
                "schedule_refused".to_owned(),
                None,
                Some("policy_not_allow_scoped".to_owned())
            ),
            "{response:?}"
        );
    }
    assert_eq!(file(&harness), touch_id);
    assert_eq!(appended_and_consumed(&harness.temp), appended);
}
