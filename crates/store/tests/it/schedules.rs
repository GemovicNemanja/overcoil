//! Schedules through a real store: a proposal with its request ID, the claim and skip
//! transactions, the schedule change transactions, a schedule decision appended with its row,
//! the dispatch transaction's occurrence half, and the reads.
//!
//! The crash points of the `claim` and `skip` transactions in `spec/storage/crash-points.json`,
//! and the occurrence and schedule halves of the `dispatch` points for a scheduled run, are each
//! walked by stopping the transaction at the point as a killed process would stop, opening the
//! same store again, and checking what it finds, what recovery settles and what holds
//! afterwards. The decisions are the test's own; which occurrence is due and what the runtime
//! decides are the runtime's tests.

use crate::support;

use overcoil_fixtures::spec_json;
use overcoil_protocol::ops::ClientKind;
use overcoil_protocol::scheduling::{Missed, Proposal, SavedInputs, Timing};
use overcoil_store::chain::StoreError;
use overcoil_store::migrations::Migrations;
use overcoil_store::open::Store;
use overcoil_store::policy::{
    Payload, Revocation, RevocationSubject, RootRegistration, ScheduleEnablement,
};
use overcoil_store::runs::{
    Dispatch, DispatchDecision, DispatchOutcome, Point, PrincipalRow, Recovered, Request, RunChange,
};
use overcoil_store::schedules::{
    Claim, ClaimOutcome, Group, NewSchedule, OccurrenceRecord, ProposeOutcome, ScheduleChange,
    SchedulePoint, ScheduleWrite, ScheduledRun, never, row_state,
};
use support::{NOW_MS, OPTIONS, TempSupport};

#[cfg(test)]
mod helpers {
    use super::*;

    pub const PRINCIPAL: &str = "prn_01j8x3n1b3c5d7e9f1g3h5j7k9";
    pub const SCHEDULE: &str = "sch_01j8x3n1b3c5d7e9f1g3h5j7k9";
    pub const COMMAND: &str = "4b3a2c1d-0e9f-4a8b-9c7d-6e5f4a3b2c1d";
    pub const HOUR: i64 = 3_600_000;

    pub fn open(temp: &TempSupport) -> Store {
        Store::open(&temp.path, &Migrations::builtin(), &OPTIONS, temp.keys()).unwrap()
    }

    pub fn proposal() -> Proposal {
        Proposal {
            overcoil_schedule: 1,
            timing: Timing::Interval {
                anchor: "2026-03-02T00:00:00Z".to_owned(),
                every_seconds: 3600,
            },
            inputs: SavedInputs::new(),
            missed: Some(Missed::Skip),
            overlap: None,
        }
    }

    pub fn request(request_id: &str, digest: char) -> Request {
        Request {
            principal_id: PRINCIPAL.to_owned(),
            request_id: request_id.to_owned(),
            op: "schedule.propose".to_owned(),
            params_digest: digest.to_string().repeat(64),
            submitted_at: NOW_MS,
        }
    }

    /// A store with the principal's row, a root registration, and one proposed schedule.
    pub fn proposed(name: &str) -> (TempSupport, Store) {
        let temp = TempSupport::new(name);
        let mut store = open(&temp);
        store
            .ensure_principal(&PrincipalRow {
                principal_id: PRINCIPAL.to_owned(),
                name: "local".to_owned(),
                kind: ClientKind::Cli,
                display_name: "Local".to_owned(),
                client_version: "test".to_owned(),
                claimed_info_json: "{}".to_owned(),
                key: [7; 32],
                created_at: NOW_MS,
            })
            .unwrap();
        store
            .append(
                Payload::RootRegistration(RootRegistration {
                    name: "fixtures".to_owned(),
                    path: "/tmp/fixtures".to_owned(),
                    root_id: "root_01j8x3n1b3c5d7e9f1g3h5j7k9".to_owned(),
                }),
                NOW_MS,
            )
            .unwrap();
        let outcome = store
            .propose_schedule(
                &request("req-1", '0'),
                &NewSchedule {
                    schedule_id: SCHEDULE.to_owned(),
                    command_id: COMMAND.to_owned(),
                    definition: proposal(),
                    proposed_by: PRINCIPAL.to_owned(),
                    created_at: NOW_MS,
                },
                "{\"schedule_id\":\"sch_01j8x3n1b3c5d7e9f1g3h5j7k9\"}",
            )
            .unwrap();
        assert_eq!(outcome, ProposeOutcome::Created);
        (temp, store)
    }

    /// The proposed schedule enabled at `NOW_MS` against generation 1, with its record.
    pub fn enabled(name: &str) -> (TempSupport, Store) {
        let (temp, mut store) = proposed(name);
        store
            .append_schedule_decision(
                vec![Payload::ScheduleEnablement(ScheduleEnablement {
                    command_id: COMMAND.to_owned(),
                    enabled: true,
                    generation: Some(1),
                    running_flows: None,
                    schedule_id: SCHEDULE.to_owned(),
                })],
                &write(
                    row_state::PROPOSED,
                    1,
                    ScheduleChange::Enable { group: None },
                ),
                None,
                NOW_MS,
            )
            .unwrap();
        (temp, store)
    }

    pub fn write(state: &str, revision: u64, change: ScheduleChange) -> ScheduleWrite {
        ScheduleWrite {
            schedule_id: SCHEDULE.to_owned(),
            expect_state: state.to_owned(),
            expect_revision: revision,
            change,
            at: NOW_MS,
        }
    }

    pub fn run_claim(run_id: &str, max_queued: u64) -> Claim {
        Claim::Run {
            run: Box::new(ScheduledRun {
                run_id: run_id.to_owned(),
                command_id: COMMAND.to_owned(),
                root_id: "root_01j8x3n1b3c5d7e9f1g3h5j7k9".to_owned(),
                path: "base.md".to_owned(),
                name: "base-command".to_owned(),
                title: None,
                requested_at: NOW_MS,
                full_file_revision: "1".repeat(64),
                executable_digest: "2".repeat(64),
                schema_digest: "3".repeat(64),
                inputs_json: "{}".to_owned(),
                flow: false,
            }),
            max_queued,
            queue_full_json: serde_json::json!({
                "code": "queue_full", "message": "The run queue is full.", "field": null,
                "spans": [], "diagnostics": [], "retryable": true, "next_step": null,
                "details": {"limit": max_queued, "run_id": run_id}
            })
            .to_string(),
            skip_when_ahead: false,
        }
    }

    /// A claim of a schedule that skips overlaps quietly, for a command that doesn't allow
    /// parallel runs.
    pub fn quiet_claim(run_id: &str) -> Claim {
        let mut claim = run_claim(run_id, 64);
        if let Claim::Run {
            skip_when_ahead, ..
        } = &mut claim
        {
            *skip_when_ahead = true;
        }
        claim
    }

    pub fn claim(store: &mut Store, run_id: &str, due: i64) -> ClaimOutcome {
        store
            .claim_occurrence(SCHEDULE, 1, due, &run_claim(run_id, 64), due, &mut never)
            .unwrap()
    }

    pub fn cursor(store: &Store) -> i64 {
        store.schedule(SCHEDULE).unwrap().unwrap().cursor_due_at
    }

    /// Every occurrence and skipped group as one comparable value.
    pub fn occurrences(temp: &TempSupport) -> Vec<String> {
        let raw = temp.raw();
        let mut statement = raw
            .prepare(
                "SELECT revision, due_at, outcome, reason, cause, run_id IS NOT NULL
                 FROM occurrences
                 UNION ALL
                 SELECT revision, first_due_at, 'skipped:' || last_due_at || ':' || count,
                        reason, cause, 0
                 FROM skipped_occurrences
                 ORDER BY 2, 3",
            )
            .unwrap();
        statement
            .query_map([], |row| {
                Ok(format!(
                    "{}|{}|{}|{:?}|{:?}|{}",
                    row.get::<_, i64>(0)?,
                    row.get::<_, i64>(1)?,
                    row.get::<_, String>(2)?,
                    row.get::<_, Option<String>>(3)?,
                    row.get::<_, Option<String>>(4)?,
                    row.get::<_, i64>(5)?,
                ))
            })
            .unwrap()
            .collect::<Result<_, _>>()
            .unwrap()
    }

    /// How many records, occurrences and skipped groups, hold the due instant.
    pub fn records_of(temp: &TempSupport, due: i64) -> i64 {
        temp.raw()
            .query_row(
                "SELECT (SELECT count(*) FROM occurrences WHERE due_at = ?1)
                      + (SELECT count(*) FROM skipped_occurrences
                         WHERE first_due_at <= ?1 AND last_due_at >= ?1)",
                [due],
                |row| row.get(0),
            )
            .unwrap()
    }

    pub fn run_state(store: &Store, run_id: &str) -> Option<String> {
        store.run(run_id).unwrap().map(|run| run.state)
    }

    /// The registry's points of the named transactions, in its order.
    pub fn registry_points(transactions: &[&str]) -> Vec<String> {
        spec_json("storage/crash-points.json").unwrap()["points"]
            .as_array()
            .unwrap()
            .iter()
            .filter(|point| {
                point["transaction"]
                    .as_str()
                    .is_some_and(|name| transactions.contains(&name))
            })
            .map(|point| point["point"].as_str().unwrap().to_owned())
            .collect()
    }

    pub fn dispatch_record() -> Dispatch {
        Dispatch {
            fingerprint: "f".repeat(64),
            decided_at: NOW_MS,
            basis_json: "{}".to_owned(),
            confirmation_id: None,
            invocation_json: "{}".to_owned(),
        }
    }
}

use helpers::*;

#[test]
fn a_proposal_is_stored_once_per_request_id() {
    let (_temp, mut store) = proposed("propose");
    let row = store.schedule(SCHEDULE).unwrap().unwrap();
    assert_eq!(row.state, row_state::PROPOSED);
    assert_eq!(row.revision, 1);
    assert_eq!(row.definition, proposal());
    assert_eq!(row.proposed_by.as_deref(), Some(PRINCIPAL));
    let again = NewSchedule {
        schedule_id: "sch_01j8x3n1b3c5d7e9f1g3h5j7m0".to_owned(),
        command_id: COMMAND.to_owned(),
        definition: proposal(),
        proposed_by: PRINCIPAL.to_owned(),
        created_at: NOW_MS,
    };
    assert_eq!(
        store
            .propose_schedule(&request("req-1", '0'), &again, "{}")
            .unwrap(),
        ProposeOutcome::Replayed {
            result_json: "{\"schedule_id\":\"sch_01j8x3n1b3c5d7e9f1g3h5j7k9\"}".to_owned()
        }
    );
    assert!(matches!(
        store
            .propose_schedule(&request("req-1", '1'), &again, "{}")
            .unwrap(),
        ProposeOutcome::Conflict { .. }
    ));
    assert_eq!(
        store.schedules().unwrap().len(),
        1,
        "nothing more is stored"
    );
}

/// A claim of a flow's schedule records the run as a flow's own run, which the coordinator takes
/// through the flow's boundary; any other claim records a run that is no flow's.
#[test]
fn a_claim_records_whether_its_run_is_a_flows() {
    let (_temp, mut store) = enabled("claim-flow");
    let due = NOW_MS + HOUR;
    let mut flow_claim = run_claim("run_01j8x3n1b3c5d7e9f1g3h5j7m1", 64);
    if let Claim::Run { run, .. } = &mut flow_claim {
        run.flow = true;
    }
    assert_eq!(
        store
            .claim_occurrence(SCHEDULE, 1, due, &flow_claim, due, &mut never)
            .unwrap(),
        ClaimOutcome::Queued
    );
    assert!(
        store
            .run("run_01j8x3n1b3c5d7e9f1g3h5j7m1")
            .unwrap()
            .unwrap()
            .flow
    );
    assert_eq!(
        claim(&mut store, "run_01j8x3n1b3c5d7e9f1g3h5j7m2", due + HOUR),
        ClaimOutcome::Queued
    );
    assert!(
        !store
            .run("run_01j8x3n1b3c5d7e9f1g3h5j7m2")
            .unwrap()
            .unwrap()
            .flow
    );
}

#[test]
fn a_claim_settles_an_identity_once_and_only_for_an_enabled_schedule() {
    let (temp, mut store) = proposed("claim-proposed");
    let due = NOW_MS + HOUR;
    assert_eq!(
        claim(&mut store, "run_01j8x3n1b3c5d7e9f1g3h5j7m1", due),
        ClaimOutcome::NotEligible,
        "a proposed schedule is not evaluated"
    );
    drop(store);
    drop(temp);

    let (temp, mut store) = enabled("claim");
    assert_eq!(cursor(&store), NOW_MS, "enabling starts the window");
    assert_eq!(
        claim(&mut store, "run_01j8x3n1b3c5d7e9f1g3h5j7m1", NOW_MS),
        ClaimOutcome::NotEligible,
        "nothing at or before the cursor"
    );
    assert_eq!(
        claim(&mut store, "run_01j8x3n1b3c5d7e9f1g3h5j7m1", due),
        ClaimOutcome::Queued
    );
    assert_eq!(cursor(&store), due);
    assert_eq!(
        run_state(&store, "run_01j8x3n1b3c5d7e9f1g3h5j7m1").as_deref(),
        Some("queued")
    );
    let changes = store.take_run_changes();
    assert!(matches!(&changes[..], [RunChange::State { state, .. }] if state == "queued"));
    assert_eq!(
        claim(&mut store, "run_01j8x3n1b3c5d7e9f1g3h5j7m2", due),
        ClaimOutcome::NotEligible,
        "a second claim of the identity writes nothing"
    );
    assert_eq!(
        store
            .claim_occurrence(
                SCHEDULE,
                2,
                due + HOUR,
                &run_claim("run_01j8x3n1b3c5d7e9f1g3h5j7m2", 64),
                due,
                &mut never
            )
            .unwrap(),
        ClaimOutcome::NotEligible,
        "another revision's claim writes nothing"
    );
    let run = store
        .run("run_01j8x3n1b3c5d7e9f1g3h5j7m1")
        .unwrap()
        .unwrap();
    assert_eq!(run.requested_by, "schedule");
    assert_eq!(run.schedule_id.as_deref(), Some(SCHEDULE));
    assert_eq!(run.principal_id, None);

    // A full queue blocks the occurrence and records its run rejected.
    let later = due + HOUR;
    assert_eq!(
        store
            .claim_occurrence(
                SCHEDULE,
                1,
                later,
                &run_claim("run_01j8x3n1b3c5d7e9f1g3h5j7m3", 1),
                later,
                &mut never
            )
            .unwrap(),
        ClaimOutcome::Blocked {
            reason: "queue_full".to_owned()
        }
    );
    let rejected = store
        .run("run_01j8x3n1b3c5d7e9f1g3h5j7m3")
        .unwrap()
        .unwrap();
    assert_eq!(rejected.state, "rejected");
    assert!(rejected.rejection_json.unwrap().contains("queue_full"));
    // Inputs that don't bind block the occurrence with no run.
    let binding = later + HOUR;
    assert_eq!(
        store
            .claim_occurrence(
                SCHEDULE,
                1,
                binding,
                &Claim::Blocked {
                    reason: "missing_input".to_owned(),
                    cause: None,
                },
                binding,
                &mut never
            )
            .unwrap(),
        ClaimOutcome::Blocked {
            reason: "missing_input".to_owned()
        }
    );
    assert_eq!(
        occurrences(&temp),
        vec![
            format!("1|{due}|queued|None|None|1"),
            format!("1|{later}|blocked|Some(\"queue_full\")|None|1"),
            format!("1|{binding}|blocked|Some(\"missing_input\")|None|0"),
        ]
    );
    let recent = store.schedule_occurrences(SCHEDULE, 2).unwrap();
    assert_eq!(
        recent.iter().map(|r| r.due_at).collect::<Vec<_>>(),
        vec![binding, later],
        "newest first, bounded"
    );
}

#[test]
fn a_skipped_group_is_one_record_and_moves_the_cursor() {
    let (temp, mut store) = enabled("skip");
    let group = Group {
        first: NOW_MS + HOUR,
        last: NOW_MS + 49 * HOUR,
        count: 49,
    };
    assert!(
        store
            .skip_occurrences(
                SCHEDULE,
                1,
                &group,
                "missed",
                Some("runtime_not_running"),
                NOW_MS,
                &mut never
            )
            .unwrap()
    );
    assert_eq!(cursor(&store), group.last);
    assert!(
        !store
            .skip_occurrences(SCHEDULE, 1, &group, "missed", None, NOW_MS, &mut never)
            .unwrap(),
        "the same range is not recorded twice"
    );
    let recent = store.schedule_occurrences(SCHEDULE, 20).unwrap();
    assert_eq!(recent.len(), 1);
    assert_eq!(recent[0].outcome, "skipped");
    assert_eq!(recent[0].count, 49);
    assert_eq!(recent[0].through_at, Some(group.last));
    assert_eq!(recent[0].cause.as_deref(), Some("runtime_not_running"));
    assert_eq!(occurrences(&temp).len(), 1);
}

/// `claim` and `skip` points: each stops its transaction as a killed process would stop, the
/// store is opened again, and the test checks what it finds, what recovery settles, and that the
/// next evaluation settles the identity or the range exactly once.
#[test]
fn every_claim_and_skip_crash_point_leaves_what_the_registry_says() {
    let known: Vec<&str> = SchedulePoint::ALL.iter().map(|p| p.as_str()).collect();
    assert_eq!(
        registry_points(&["claim", "skip"]),
        known,
        "the points are the registry's, in its order"
    );
    const RUN: &str = "run_01j8x3n1b3c5d7e9f1g3h5j7m1";
    let due = NOW_MS + HOUR;
    let group = Group {
        first: NOW_MS + HOUR,
        last: NOW_MS + 3 * HOUR,
        count: 3,
    };
    // A quiet skip's own points are walked by the next test.
    for point in SchedulePoint::ALL.into_iter().filter(|point| {
        !matches!(
            point,
            SchedulePoint::ClaimAfterInsertSkipped | SchedulePoint::ClaimAfterExtendSkipped
        )
    }) {
        let name = point.as_str();
        let (temp, mut store) = enabled(&name.replace('.', "-"));
        let claiming = name.starts_with("claim");
        let stopped = if claiming {
            // The blocked point is reached by a claim the queue has no room for.
            let max_queued = if point == SchedulePoint::ClaimAfterInsertBlocked {
                0
            } else {
                64
            };
            store
                .claim_occurrence(
                    SCHEDULE,
                    1,
                    due,
                    &run_claim(RUN, max_queued),
                    due,
                    &mut |at| at == point,
                )
                .map(drop)
        } else {
            store
                .skip_occurrences(
                    SCHEDULE,
                    1,
                    &group,
                    "missed",
                    Some("asleep"),
                    due,
                    &mut |at| at == point,
                )
                .map(drop)
        };
        assert!(
            matches!(stopped, Err(StoreError::ScheduleCrashed(at)) if at == point),
            "{name}: {stopped:?}"
        );
        drop(store);
        let mut store = open(&temp);
        let committed = matches!(
            point,
            SchedulePoint::ClaimAfterCommit | SchedulePoint::SkipAfterCommit
        );

        // What the store finds.
        let found = occurrences(&temp);
        if !committed {
            assert!(found.is_empty(), "{name}: no occurrence, found {found:?}");
            assert_eq!(cursor(&store), NOW_MS, "{name}: the cursor before");
            assert_eq!(run_state(&store, RUN), None, "{name}: no run");
        } else if claiming {
            assert_eq!(found, vec![format!("1|{due}|queued|None|None|1")], "{name}");
            assert_eq!(cursor(&store), due, "{name}: the cursor at the due instant");
            assert_eq!(run_state(&store, RUN).as_deref(), Some("queued"), "{name}");
        } else {
            assert_eq!(found.len(), 1, "{name}: the group");
            assert_eq!(cursor(&store), group.last, "{name}: the cursor at its end");
        }

        // What recovery settles.
        let recovered = store.recover(due + 1_000).unwrap();
        if committed && claiming {
            assert_eq!(recovered.cancelled, 1, "{name}");
            assert_eq!(recovered.occurrences_blocked, 1, "{name}");
            assert_eq!(
                occurrences(&temp),
                vec![format!(
                    "1|{due}|blocked|Some(\"runtime_restarted\")|None|1"
                )],
                "{name}"
            );
            assert_eq!(run_state(&store, RUN).as_deref(), Some("cancelled"));
        } else {
            assert_eq!(recovered, Recovered::default(), "{name}: nothing settles");
        }

        // What holds: the next evaluation settles the identity or the range once.
        let before = occurrences(&temp);
        let first = if claiming {
            claim(&mut store, "run_01j8x3n1b3c5d7e9f1g3h5j7m2", due) != ClaimOutcome::NotEligible
        } else {
            store
                .skip_occurrences(SCHEDULE, 1, &group, "missed", None, due, &mut never)
                .unwrap()
        };
        assert_eq!(
            first, !committed,
            "{name}: settled by the next evaluation once"
        );
        let settled = occurrences(&temp);
        let second = if claiming {
            claim(&mut store, "run_01j8x3n1b3c5d7e9f1g3h5j7m3", due) != ClaimOutcome::NotEligible
        } else {
            store
                .skip_occurrences(SCHEDULE, 1, &group, "missed", None, due, &mut never)
                .unwrap()
        };
        assert!(!second, "{name}: never twice");
        assert_eq!(occurrences(&temp), settled, "{name}");
        assert_eq!(settled.len(), 1, "{name}: one record, before {before:?}");
        if !claiming {
            // No due instant in a recorded range is ever claimed.
            assert_eq!(
                claim(&mut store, "run_01j8x3n1b3c5d7e9f1g3h5j7m4", group.last),
                ClaimOutcome::NotEligible,
                "{name}"
            );
        }
    }
}

/// The `claim` points a quiet skip passes, for a skip that starts a group and for one that
/// extends the group before it: with a queued run of the command ahead, a claim that skips
/// overlaps quietly stops at each, the store is opened again, and the test checks that it finds
/// the due instant skipped only after the commit, that recovery settles the run ahead as any
/// queued run and leaves the groups, and that the next evaluation settles the instant once.
#[test]
fn every_claim_point_of_a_quiet_skip_leaves_what_the_registry_says() {
    const AHEAD: &str = "run_01j8x3n1b3c5d7e9f1g3h5j7m1";
    const RUN: &str = "run_01j8x3n1b3c5d7e9f1g3h5j7m2";
    let first = NOW_MS + HOUR;
    let overlap = |from: i64, to: i64, count: u64| {
        format!("1|{from}|skipped:{to}:{count}|Some(\"overlap\")|None|0")
    };
    for (extending, point) in [
        (false, SchedulePoint::ClaimAfterInsertSkipped),
        (false, SchedulePoint::ClaimBeforeCommit),
        (false, SchedulePoint::ClaimAfterCommit),
        (true, SchedulePoint::ClaimAfterExtendSkipped),
        (true, SchedulePoint::ClaimBeforeCommit),
        (true, SchedulePoint::ClaimAfterCommit),
    ] {
        let name = format!(
            "{}{}",
            if extending { "extending " } else { "" },
            point.as_str()
        );
        let (temp, mut store) = enabled(&format!("quiet-{}", name.replace(['.', ' '], "-")));
        assert_eq!(claim(&mut store, AHEAD, first), ClaimOutcome::Queued);
        // When extending, the instant after the first is already skipped as a group of one.
        let before = if extending { first + HOUR } else { first };
        if extending {
            assert_eq!(
                store
                    .claim_occurrence(
                        SCHEDULE,
                        1,
                        before,
                        &quiet_claim("run_01j8x3n1b3c5d7e9f1g3h5j7m0"),
                        before,
                        &mut never
                    )
                    .unwrap(),
                ClaimOutcome::Skipped {
                    reason: "overlap".to_owned()
                },
                "{name}"
            );
        }
        let due = before + HOUR;
        let stopped = store
            .claim_occurrence(SCHEDULE, 1, due, &quiet_claim(RUN), due, &mut |at| {
                at == point
            })
            .map(drop);
        assert!(
            matches!(stopped, Err(StoreError::ScheduleCrashed(at)) if at == point),
            "{name}: {stopped:?}"
        );
        drop(store);
        let mut store = open(&temp);
        let committed = point == SchedulePoint::ClaimAfterCommit;
        let groups_before: Vec<String> = if extending {
            vec![overlap(before, before, 1)]
        } else {
            Vec::new()
        };
        let groups_after = if extending {
            vec![overlap(before, due, 2)]
        } else {
            vec![overlap(due, due, 1)]
        };
        let groups = if committed {
            &groups_after
        } else {
            &groups_before
        };

        // What the store finds.
        let mut expected = vec![format!("1|{first}|queued|None|None|1")];
        expected.extend(groups.iter().cloned());
        assert_eq!(occurrences(&temp), expected, "{name}");
        assert_eq!(
            cursor(&store),
            if committed { due } else { before },
            "{name}: the cursor"
        );
        assert_eq!(run_state(&store, RUN), None, "{name}: no run");

        // What recovery settles: the run ahead as any queued run, and nothing of the groups.
        let recovered = store.recover(due + 1_000).unwrap();
        assert_eq!(recovered.cancelled, 1, "{name}");
        assert_eq!(recovered.occurrences_blocked, 1, "{name}");
        let mut expected = vec![format!(
            "1|{first}|blocked|Some(\"runtime_restarted\")|None|1"
        )];
        expected.extend(groups.iter().cloned());
        assert_eq!(occurrences(&temp), expected, "{name}");

        // What holds: the next evaluation settles the instant once. With the run ahead
        // cancelled, nothing overlaps it any more.
        let next = store
            .claim_occurrence(SCHEDULE, 1, due, &quiet_claim(RUN), due, &mut never)
            .unwrap();
        assert_eq!(
            next,
            if committed {
                ClaimOutcome::NotEligible
            } else {
                ClaimOutcome::Queued
            },
            "{name}"
        );
        assert_eq!(
            store
                .claim_occurrence(
                    SCHEDULE,
                    1,
                    due,
                    &quiet_claim("run_01j8x3n1b3c5d7e9f1g3h5j7m3"),
                    due,
                    &mut never
                )
                .unwrap(),
            ClaimOutcome::NotEligible,
            "{name}: never twice"
        );
        assert_eq!(
            records_of(&temp, due),
            1,
            "{name}: one record of the instant, {:?}",
            occurrences(&temp)
        );
    }
}

/// Quiet skips at the claim are grouped like any skipped occurrences: a skip extends the
/// schedule's latest record when that record is an `overlap` group of the same revision ending
/// at the cursor, and starts a group of its own after any other record, a group of another
/// reason, or a new revision (`spec/scheduling/occurrences.md`, overlap and records).
#[test]
fn quiet_skips_at_the_claim_are_grouped() {
    let (temp, mut store) = enabled("skip-grouped");
    let due = |n: i64| NOW_MS + n * HOUR;
    let skipped = ClaimOutcome::Skipped {
        reason: "overlap".to_owned(),
    };
    let quiet = |store: &mut Store, revision: u64, n: i64| {
        store
            .claim_occurrence(
                SCHEDULE,
                revision,
                due(n),
                &quiet_claim(&format!("run_01j8x3n1b3c5d7e9f1g3h5j7{n:02}")),
                due(n),
                &mut never,
            )
            .unwrap()
    };

    // A run that has started is ahead of every later occurrence.
    const AHEAD: &str = "run_01j8x3n1b3c5d7e9f1g3h5j7m1";
    assert_eq!(claim(&mut store, AHEAD, due(1)), ClaimOutcome::Queued);
    store
        .dispatch_run(
            AHEAD,
            due(1),
            |_| DispatchDecision::Dispatch(dispatch_record()),
            &mut |_| false,
        )
        .unwrap();
    for n in 2..=4 {
        assert_eq!(quiet(&mut store, 1, n), skipped, "instant {n}");
    }
    assert_eq!(
        store.schedule_occurrences(SCHEDULE, 1).unwrap()[0],
        OccurrenceRecord {
            schedule_id: SCHEDULE.to_owned(),
            revision: 1,
            due_at: due(2),
            through_at: Some(due(4)),
            count: 3,
            outcome: "skipped".to_owned(),
            reason: Some("overlap".to_owned()),
            cause: None,
            run_id: None,
        },
        "one record of three instants"
    );

    // A group of another reason ends at the cursor: the next quiet skip starts its own.
    let missed = Group {
        first: due(5),
        last: due(5),
        count: 1,
    };
    assert!(
        store
            .skip_occurrences(
                SCHEDULE,
                1,
                &missed,
                "missed",
                Some("asleep"),
                due(5),
                &mut never
            )
            .unwrap()
    );
    assert_eq!(quiet(&mut store, 1, 6), skipped);

    // An edit makes a new revision and leaves the cursor at the group's end: the next quiet
    // skip starts a group of the new revision.
    store
        .change_schedule(&write(
            row_state::ENABLED,
            1,
            ScheduleChange::Edit {
                definition: proposal(),
                group: None,
                eligible_digest: None,
            },
        ))
        .unwrap();
    assert_eq!(cursor(&store), due(6));
    assert_eq!(quiet(&mut store, 2, 7), skipped);

    // An occurrence recorded after a group: the next quiet skip starts its own, and the one
    // after it joins that.
    assert_eq!(
        store
            .claim_occurrence(
                SCHEDULE,
                2,
                due(8),
                &run_claim("run_01j8x3n1b3c5d7e9f1g3h5j7m8", 64),
                due(8),
                &mut never
            )
            .unwrap(),
        ClaimOutcome::Queued
    );
    assert_eq!(quiet(&mut store, 2, 9), skipped);
    assert_eq!(quiet(&mut store, 2, 10), skipped);

    let overlap = |revision: u64, from: i64, to: i64, count: u64| {
        format!(
            "{revision}|{}|skipped:{}:{count}|Some(\"overlap\")|None|0",
            due(from),
            due(to)
        )
    };
    assert_eq!(
        occurrences(&temp),
        [
            format!("1|{}|dispatched|None|None|1", due(1)),
            overlap(1, 2, 4, 3),
            format!(
                "1|{}|skipped:{}:1|Some(\"missed\")|Some(\"asleep\")|0",
                due(5),
                due(5)
            ),
            overlap(1, 6, 6, 1),
            overlap(2, 7, 7, 1),
            format!("2|{}|queued|None|None|1", due(8)),
            overlap(2, 9, 10, 2),
        ]
    );
    assert_eq!(cursor(&store), due(10));
}

/// The occurrence and schedule halves of the `dispatch` points for a scheduled run: a stop
/// before the commit leaves the occurrence queued and recovery blocks it with
/// `runtime_restarted`; a stop after it leaves the occurrence settled, and a dispatched run
/// becomes `interrupted_unknown` and pauses its schedule.
#[test]
fn every_dispatch_crash_point_settles_a_scheduled_occurrence() {
    const RUN: &str = "run_01j8x3n1b3c5d7e9f1g3h5j7m1";
    let due = NOW_MS + HOUR;
    let points = [
        Point::DispatchAfterGateReads,
        Point::DispatchAfterConsumption,
        Point::DispatchBeforeCommit,
        Point::DispatchBlockedBeforeCommit,
        Point::DispatchBlockedAfterCommit,
        Point::DispatchAfterCommit,
    ];
    for point in points {
        let name = point.as_str();
        let (temp, mut store) = enabled(&name.replace('.', "-"));
        crate::support::pause_after_interrupted(&mut store, 1);
        assert_eq!(claim(&mut store, RUN, due), ClaimOutcome::Queued);
        let blocked = matches!(
            point,
            Point::DispatchBlockedBeforeCommit | Point::DispatchBlockedAfterCommit
        );
        let stopped = store.dispatch_run(
            RUN,
            due,
            |facts| {
                let occurrence = facts.occurrence.as_ref().expect("a scheduled run");
                assert_eq!(occurrence.due_at, due);
                assert_eq!(occurrence.schedule.schedule_id, SCHEDULE);
                if blocked {
                    DispatchDecision::Block {
                        reason: "paused".to_owned(),
                        cause: Some("person".to_owned()),
                    }
                } else {
                    DispatchDecision::Dispatch(dispatch_record())
                }
            },
            &mut |at| at == point,
        );
        assert!(
            matches!(stopped, Err(StoreError::Crashed(at)) if at == point),
            "{name}: {stopped:?}"
        );
        drop(store);
        let mut store = open(&temp);
        let committed = matches!(
            point,
            Point::DispatchBlockedAfterCommit | Point::DispatchAfterCommit
        );
        let found = occurrences(&temp);
        match (committed, blocked) {
            (false, _) => assert_eq!(found, vec![format!("1|{due}|queued|None|None|1")], "{name}"),
            (true, true) => assert_eq!(
                found,
                vec![format!(
                    "1|{due}|blocked|Some(\"paused\")|Some(\"person\")|1"
                )],
                "{name}"
            ),
            (true, false) => {
                assert_eq!(
                    found,
                    vec![format!("1|{due}|dispatched|None|None|1")],
                    "{name}"
                )
            }
        }
        store.recover(due + 1_000).unwrap();
        let row = store.schedule(SCHEDULE).unwrap().unwrap();
        match (committed, blocked) {
            (false, _) => {
                assert_eq!(
                    occurrences(&temp),
                    vec![format!(
                        "1|{due}|blocked|Some(\"runtime_restarted\")|None|1"
                    )],
                    "{name}"
                );
                assert_eq!(run_state(&store, RUN).as_deref(), Some("cancelled"));
                assert_eq!(row.state, row_state::ENABLED, "{name}");
            }
            (true, true) => {
                assert_eq!(run_state(&store, RUN).as_deref(), Some("cancelled"));
                assert_eq!(row.state, row_state::ENABLED, "{name}");
            }
            (true, false) => {
                assert_eq!(
                    run_state(&store, RUN).as_deref(),
                    Some("interrupted_unknown")
                );
                assert_eq!(row.state, row_state::PAUSED, "{name}");
                assert_eq!(row.pause_reason.as_deref(), Some("interrupted_run"));
            }
        }
        // The committed dispatch is never dispatched again.
        assert_eq!(
            store
                .dispatch_run(
                    RUN,
                    due,
                    |_| DispatchDecision::Dispatch(dispatch_record()),
                    &mut |_| false
                )
                .unwrap(),
            DispatchOutcome::NotQueued,
            "{name}"
        );
    }
}

#[test]
fn a_refusal_at_the_boundary_blocks_the_occurrence_with_its_code() {
    let (temp, mut store) = enabled("refused");
    let due = NOW_MS + HOUR;
    assert_eq!(
        claim(&mut store, "run_01j8x3n1b3c5d7e9f1g3h5j7m1", due),
        ClaimOutcome::Queued
    );
    let error = serde_json::json!({"code": "not_approved", "message": "x", "field": null,
        "spans": [], "diagnostics": [], "retryable": false, "next_step": null,
        "details": {"reason": "revoked"}})
    .to_string();
    let outcome = store
        .dispatch_run(
            "run_01j8x3n1b3c5d7e9f1g3h5j7m1",
            due,
            |_| DispatchDecision::Refuse {
                error_json: error.clone(),
                confirmation: overcoil_store::invocation::ConfirmationState::Invalidated,
            },
            &mut |_| false,
        )
        .unwrap();
    assert_eq!(outcome, DispatchOutcome::Refused);
    assert_eq!(
        occurrences(&temp),
        vec![format!("1|{due}|blocked|Some(\"not_approved\")|None|1")]
    );
}

/// A claim that skips quietly when a run is ahead: with no active run of the command it queues
/// as any claim; with one, the occurrence is skipped with reason `overlap` as a group of one, no
/// run is created, and the cursor moves past it in the same commit
/// (`spec/scheduling/occurrences.md`, overlap).
#[test]
fn a_claim_that_skips_quietly_skips_only_when_a_run_is_ahead() {
    let (temp, mut store) = enabled("skip-quietly");
    let due = NOW_MS + HOUR;
    assert_eq!(
        store
            .claim_occurrence(
                SCHEDULE,
                1,
                due,
                &quiet_claim("run_01j8x3n1b3c5d7e9f1g3h5j7m1"),
                due,
                &mut never
            )
            .unwrap(),
        ClaimOutcome::Queued,
        "nothing is ahead of the first"
    );
    store.take_run_changes();
    assert_eq!(
        store
            .claim_occurrence(
                SCHEDULE,
                1,
                due + HOUR,
                &quiet_claim("run_01j8x3n1b3c5d7e9f1g3h5j7m2"),
                due + HOUR,
                &mut never
            )
            .unwrap(),
        ClaimOutcome::Skipped {
            reason: "overlap".to_owned()
        },
        "the first run, still queued, is ahead of the second"
    );
    assert_eq!(cursor(&store), due + HOUR);
    assert_eq!(run_state(&store, "run_01j8x3n1b3c5d7e9f1g3h5j7m2"), None);
    assert!(store.take_run_changes().is_empty(), "no run was recorded");
    assert_eq!(
        occurrences(&temp),
        [
            format!("1|{due}|queued|None|None|1"),
            format!(
                "1|{}|skipped:{}:1|Some(\"overlap\")|None|0",
                due + HOUR,
                due + HOUR
            ),
        ]
    );
}

/// At the boundary a run conflicts only with the command's runs ahead of it: those past the
/// boundary, and those waiting that were recorded before it. Two runs claimed at one instant are
/// taken in the order they were recorded.
#[test]
fn only_a_run_ahead_conflicts_at_the_boundary() {
    let (_temp, mut store) = enabled("ahead");
    let due = NOW_MS + HOUR;
    for (index, run) in ["run_zz", "run_aa"].iter().enumerate() {
        let run_id = format!("{run}000000000000000000000000");
        assert_eq!(
            store
                .claim_occurrence(
                    SCHEDULE,
                    1,
                    due + index as i64 * 1_000,
                    &run_claim(&run_id, 64),
                    due,
                    &mut never
                )
                .unwrap(),
            ClaimOutcome::Queued
        );
    }
    let queued: Vec<String> = store
        .queued_runs()
        .unwrap()
        .into_iter()
        .map(|run| run.run_id)
        .collect();
    assert_eq!(
        queued,
        vec![
            "run_zz000000000000000000000000".to_owned(),
            "run_aa000000000000000000000000".to_owned()
        ],
        "recorded order, not ID order"
    );
    let mut ahead = Vec::new();
    store
        .dispatch_run(
            &queued[0],
            due,
            |facts| {
                ahead.push(facts.active_runs.clone());
                DispatchDecision::Dispatch(dispatch_record())
            },
            &mut |_| false,
        )
        .unwrap();
    store
        .dispatch_run(
            &queued[1],
            due,
            |facts| {
                ahead.push(facts.active_runs.clone());
                DispatchDecision::Wait
            },
            &mut |_| false,
        )
        .unwrap();
    assert_eq!(
        ahead,
        vec![Vec::<String>::new(), vec![queued[0].clone()]],
        "the first sees no run ahead; the second sees the first, now starting"
    );
}

#[test]
fn schedule_changes_settle_queued_runs_and_paused_ranges() {
    let (temp, mut store) = enabled("changes");
    let due = NOW_MS + HOUR;
    assert_eq!(
        claim(&mut store, "run_01j8x3n1b3c5d7e9f1g3h5j7m1", due),
        ClaimOutcome::Queued
    );
    store.take_run_changes();

    // A pause decision, appended with its record: the queued run is cancelled and its
    // occurrence blocked with the pause's cause.
    store
        .append_schedule_decision(
            vec![Payload::ScheduleEnablement(ScheduleEnablement {
                command_id: COMMAND.to_owned(),
                enabled: false,
                generation: Some(1),
                running_flows: None,
                schedule_id: SCHEDULE.to_owned(),
            })],
            &write(
                row_state::ENABLED,
                1,
                ScheduleChange::Pause {
                    cause: "person".to_owned(),
                },
            ),
            None,
            due,
        )
        .unwrap();
    let row = store.schedule(SCHEDULE).unwrap().unwrap();
    assert_eq!(
        (row.state.as_str(), row.pause_reason.as_deref()),
        (row_state::PAUSED, Some("person"))
    );
    assert_eq!(
        run_state(&store, "run_01j8x3n1b3c5d7e9f1g3h5j7m1").as_deref(),
        Some("cancelled")
    );
    assert!(
        matches!(&store.take_run_changes()[..], [RunChange::State { state, .. }] if state == "cancelled")
    );
    assert_eq!(
        occurrences(&temp),
        vec![format!(
            "1|{due}|blocked|Some(\"paused\")|Some(\"person\")|1"
        )]
    );

    // A stale decision changes nothing.
    assert!(matches!(
        store.change_schedule(&write(
            row_state::ENABLED,
            1,
            ScheduleChange::Resume { group: None }
        )),
        Err(StoreError::ScheduleChanged { .. })
    ));

    // Resuming records the paused range as one group and starts a fresh window.
    let paused = Group {
        first: due + HOUR,
        last: due + 4 * HOUR,
        count: 4,
    };
    let mut resume = write(
        row_state::PAUSED,
        1,
        ScheduleChange::Resume {
            group: Some(paused),
        },
    );
    resume.at = due + 4 * HOUR + 600_000;
    store.change_schedule(&resume).unwrap();
    let row = store.schedule(SCHEDULE).unwrap().unwrap();
    assert_eq!(row.state, row_state::ENABLED);
    assert_eq!(row.pause_reason, None);
    assert_eq!(row.cursor_due_at, resume.at);
    let recent = store.schedule_occurrences(SCHEDULE, 1).unwrap();
    assert_eq!(
        (
            recent[0].outcome.as_str(),
            recent[0].reason.as_deref(),
            recent[0].cause.as_deref(),
            recent[0].count
        ),
        ("skipped", Some("paused"), Some("person"), 4)
    );

    // An edit makes a new revision whose occurrences start after it, and a run still queued for
    // the old one is blocked with `revised`.
    let next = resume.at + HOUR;
    assert_eq!(
        claim(&mut store, "run_01j8x3n1b3c5d7e9f1g3h5j7m2", next),
        ClaimOutcome::Queued
    );
    let mut edited = proposal();
    edited.missed = Some(Missed::RunLatest {
        max_lateness_seconds: 7200,
    });
    let mut edit = write(
        row_state::ENABLED,
        1,
        ScheduleChange::Edit {
            definition: edited.clone(),
            group: None,
            eligible_digest: None,
        },
    );
    edit.at = next + 1_000;
    store.change_schedule(&edit).unwrap();
    let row = store.schedule(SCHEDULE).unwrap().unwrap();
    assert_eq!((row.revision, row.definition), (2, edited));
    assert_eq!(row.cursor_due_at, edit.at);
    assert_eq!(
        run_state(&store, "run_01j8x3n1b3c5d7e9f1g3h5j7m2").as_deref(),
        Some("cancelled")
    );
    assert!(occurrences(&temp).contains(&format!("1|{next}|blocked|Some(\"revised\")|None|1")));

    // Removing takes the schedule out of evaluation; its row and records stay.
    let later = edit.at + HOUR;
    assert_eq!(
        store
            .claim_occurrence(
                SCHEDULE,
                2,
                later,
                &run_claim("run_01j8x3n1b3c5d7e9f1g3h5j7m3", 64),
                later,
                &mut never
            )
            .unwrap(),
        ClaimOutcome::Queued
    );
    store
        .append_schedule_decision(
            vec![Payload::Revocation(Revocation {
                capability: None,
                command_id: None,
                generation: None,
                output_folder_id: None,
                principal_id: None,
                root_id: None,
                running_flows: None,
                schedule_id: Some(SCHEDULE.to_owned()),
                subject: RevocationSubject::ScheduleEnablement,
            })],
            &write(
                row_state::ENABLED,
                2,
                ScheduleChange::Remove { group: None },
            ),
            None,
            later,
        )
        .unwrap();
    let row = store.schedule(SCHEDULE).unwrap().unwrap();
    assert_eq!(row.state, row_state::REMOVED);
    assert!(occurrences(&temp).contains(&format!("2|{later}|blocked|Some(\"removed\")|None|1")));
    assert_eq!(
        claim(&mut store, "run_01j8x3n1b3c5d7e9f1g3h5j7m4", later + HOUR),
        ClaimOutcome::NotEligible
    );
    let kinds: Vec<String> = store
        .records()
        .unwrap()
        .iter()
        .map(|record| record.payload.kind().as_str().to_owned())
        .collect();
    assert_eq!(
        kinds,
        vec![
            "root_registration",
            "schedule_enablement",
            "schedule_enablement",
            "revocation"
        ]
    );
    assert_eq!(store.last_enablement_generation(SCHEDULE).unwrap(), Some(1));
}

#[test]
fn a_decision_that_fails_appends_nothing_and_changes_no_row() {
    let (_temp, mut store) = enabled("atomic");
    let before = store.records().unwrap().len();
    let refused = store.append_schedule_decision(
        vec![Payload::ScheduleEnablement(ScheduleEnablement {
            command_id: COMMAND.to_owned(),
            enabled: false,
            generation: Some(1),
            running_flows: None,
            schedule_id: SCHEDULE.to_owned(),
        })],
        &write(
            row_state::PAUSED,
            1,
            ScheduleChange::Pause {
                cause: "person".to_owned(),
            },
        ),
        None,
        NOW_MS,
    );
    assert!(matches!(refused, Err(StoreError::ScheduleChanged { .. })));
    assert_eq!(store.records().unwrap().len(), before);
    assert_eq!(
        store.schedule(SCHEDULE).unwrap().unwrap().state,
        row_state::ENABLED
    );
}

#[test]
fn a_carried_schedule_keeps_its_row_and_its_queued_run() {
    let (temp, mut store) = enabled("carry");
    let due = NOW_MS + HOUR;
    assert_eq!(
        claim(&mut store, "run_01j8x3n1b3c5d7e9f1g3h5j7m1", due),
        ClaimOutcome::Queued
    );
    store.take_run_changes();
    let before = store.schedule(SCHEDULE).unwrap().unwrap();
    let mut carry = write(row_state::ENABLED, 1, ScheduleChange::Carry);
    carry.at = due + 1_000;
    store
        .append_schedule_decision(
            vec![Payload::ScheduleEnablement(ScheduleEnablement {
                command_id: COMMAND.to_owned(),
                enabled: true,
                generation: Some(2),
                running_flows: None,
                schedule_id: SCHEDULE.to_owned(),
            })],
            &carry,
            None,
            carry.at,
        )
        .unwrap();
    let row = store.schedule(SCHEDULE).unwrap().unwrap();
    assert_eq!(
        (
            row.state.as_str(),
            row.pause_reason.as_deref(),
            row.revision,
            row.cursor_due_at,
            row.active_from_at,
        ),
        (
            row_state::ENABLED,
            None,
            before.revision,
            before.cursor_due_at,
            before.active_from_at,
        )
    );
    // Nothing is cancelled or settled: the schedule stays enabled throughout.
    assert_eq!(
        run_state(&store, "run_01j8x3n1b3c5d7e9f1g3h5j7m1").as_deref(),
        Some("queued")
    );
    assert!(store.take_run_changes().is_empty());
    assert_eq!(
        occurrences(&temp),
        vec![format!("1|{due}|queued|None|None|1")]
    );
    assert_eq!(store.last_enablement_generation(SCHEDULE).unwrap(), Some(2));
    // A carry the row no longer matches changes nothing.
    assert!(matches!(
        store.change_schedule(&write(row_state::PAUSED, 1, ScheduleChange::Carry)),
        Err(StoreError::ScheduleChanged { .. })
    ));
}

#[test]
fn lockdown_pauses_every_enabled_schedule() {
    let (temp, mut store) = enabled("lockdown");
    assert_eq!(
        claim(&mut store, "run_01j8x3n1b3c5d7e9f1g3h5j7m1", NOW_MS + HOUR),
        ClaimOutcome::Queued
    );
    assert_eq!(
        store
            .pause_enabled_schedules("lockdown", NOW_MS + HOUR)
            .unwrap(),
        1
    );
    let row = store.schedule(SCHEDULE).unwrap().unwrap();
    assert_eq!(row.pause_reason.as_deref(), Some("lockdown"));
    assert_eq!(
        occurrences(&temp),
        vec![format!(
            "1|{}|blocked|Some(\"paused\")|Some(\"lockdown\")|1",
            NOW_MS + HOUR
        )]
    );
    assert_eq!(
        store.pause_enabled_schedules("lockdown", NOW_MS).unwrap(),
        0,
        "a paused schedule is left as it is"
    );
}

#[test]
fn an_approval_creates_a_schedule_only_at_a_position_no_live_schedule_holds() {
    let (_temp, mut store) = proposed("create");
    let entry = "sch_01j8x3n1b3c5d7e9f1g3h5j7m1";
    let create = |schedule_id: &str, position: u64, at: i64| ScheduleWrite {
        schedule_id: schedule_id.to_owned(),
        expect_state: row_state::ENABLED.to_owned(),
        expect_revision: 1,
        change: ScheduleChange::Create {
            command_id: COMMAND.to_owned(),
            position,
            definition: proposal(),
            eligible_digest: None,
        },
        at,
    };
    store.change_schedule(&create(entry, 0, NOW_MS)).unwrap();
    let row = store.schedule(entry).unwrap().unwrap();
    assert_eq!(
        (
            row.state.as_str(),
            row.revision,
            row.position,
            row.proposed_by.as_deref(),
            row.active_from_at,
            row.cursor_due_at,
        ),
        (row_state::ENABLED, 1, Some(0), None, NOW_MS, NOW_MS),
        "a created schedule is enabled from the approval, with no proposer"
    );
    let proposed = store.schedule(SCHEDULE).unwrap().unwrap();
    assert_eq!(proposed.position, None, "a proposal holds no position");

    assert!(
        matches!(
            store.change_schedule(&create("sch_01j8x3n1b3c5d7e9f1g3h5j7m2", 0, NOW_MS)),
            Err(StoreError::ScheduleChanged { .. })
        ),
        "a position a live schedule holds is refused"
    );
    store
        .change_schedule(&create("sch_01j8x3n1b3c5d7e9f1g3h5j7m3", 1, NOW_MS))
        .unwrap();

    // Removing the entry frees its position for the next version's entry.
    store
        .change_schedule(&ScheduleWrite {
            schedule_id: entry.to_owned(),
            expect_state: row_state::ENABLED.to_owned(),
            expect_revision: 1,
            change: ScheduleChange::Remove { group: None },
            at: NOW_MS + HOUR,
        })
        .unwrap();
    store
        .change_schedule(&create("sch_01j8x3n1b3c5d7e9f1g3h5j7m4", 0, NOW_MS + HOUR))
        .unwrap();
    let positions: Vec<(String, Option<u64>, String)> = store
        .schedules()
        .unwrap()
        .into_iter()
        .map(|row| (row.schedule_id, row.position, row.state))
        .collect();
    assert_eq!(
        positions,
        vec![
            (SCHEDULE.to_owned(), None, row_state::PROPOSED.to_owned()),
            (entry.to_owned(), Some(0), row_state::REMOVED.to_owned()),
            (
                "sch_01j8x3n1b3c5d7e9f1g3h5j7m3".to_owned(),
                Some(1),
                row_state::ENABLED.to_owned()
            ),
            (
                "sch_01j8x3n1b3c5d7e9f1g3h5j7m4".to_owned(),
                Some(0),
                row_state::ENABLED.to_owned()
            ),
        ]
    );
    assert_eq!(
        store.last_admission_generation(COMMAND).unwrap(),
        None,
        "no admission names the command"
    );
}

/// What a version that runs without approval does to a schedule it already has: a restart moves
/// the cursor to now and cancels what was still queued as revised, a hold forgets the version and
/// cancels it for review with the cursor where it was, and a paused schedule takes the version
/// alone. An approval's own edit forgets the version too.
#[test]
fn a_restart_a_hold_and_an_edit_keep_or_forget_the_version_a_schedule_runs_on() {
    let version = "a".repeat(64);
    let restart = || ScheduleChange::Restart {
        eligible_digest: version.clone(),
    };
    let at = |write: ScheduleWrite, at: i64| ScheduleWrite { at, ..write };
    let facts = |store: &Store| {
        let row = store.schedule(SCHEDULE).unwrap().unwrap();
        (
            row.state,
            row.revision,
            row.cursor_due_at,
            row.eligible_digest,
        )
    };
    let due = NOW_MS + HOUR;
    for (change, reason, cause, cursor, kept) in [
        (
            restart(),
            "revised",
            None,
            due + HOUR,
            Some(version.clone()),
        ),
        (
            ScheduleChange::Hold,
            "needs_review",
            Some("eligibility_changed"),
            due,
            None,
        ),
    ] {
        let (temp, mut store) = enabled("version");
        claim(&mut store, "run_01j8x3n1b3c5d7e9f1g3h5j7m1", due);
        store
            .change_schedule(&at(write(row_state::ENABLED, 1, change), due + HOUR))
            .unwrap();
        assert_eq!(facts(&store), ("enabled".to_owned(), 1, cursor, kept));
        assert_eq!(
            occurrences(&temp),
            [format!("1|{due}|blocked|{:?}|{cause:?}|1", Some(reason))]
        );
    }

    let (_temp, mut store) = enabled("version-paused");
    let pause = ScheduleChange::Pause {
        cause: "person".to_owned(),
    };
    store
        .change_schedule(&write(row_state::ENABLED, 1, pause))
        .unwrap();
    let before = store.schedule(SCHEDULE).unwrap().unwrap();
    store
        .change_schedule(&at(write(row_state::PAUSED, 1, restart()), due))
        .unwrap();
    let after = store.schedule(SCHEDULE).unwrap().unwrap();
    assert_eq!(after.pause_reason.as_deref(), Some("person"));
    assert_eq!(after.active_from_at, before.active_from_at);
    assert_eq!(
        facts(&store),
        (
            "paused".to_owned(),
            1,
            before.cursor_due_at,
            Some(version.clone())
        )
    );
    let edit = ScheduleChange::Edit {
        definition: proposal(),
        group: None,
        eligible_digest: None,
    };
    store
        .change_schedule(&at(write(row_state::PAUSED, 1, edit), due))
        .unwrap();
    assert_eq!(facts(&store), ("paused".to_owned(), 2, due, None));
}
