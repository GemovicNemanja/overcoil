//! Whether a process of a run may be running, which decides whether "Keep this Mac awake while a
//! step runs" holds the Mac awake (`spec/policy/decisions.md`, keeping the Mac awake).

use crate::support;

use overcoil_store::migrations::Migrations;
use overcoil_store::open::Store;
use support::{NOW_MS, OPTIONS, TempSupport};

const ID: &str = "4b3a2c1d-0e9f-4a8b-9c7d-6e5f4a3b2c1d";

#[cfg(test)]
mod helpers {
    use super::*;

    pub fn open(temp: &TempSupport) -> Store {
        Store::open(&temp.path, &Migrations::builtin(), &OPTIONS, temp.keys()).unwrap()
    }

    /// Writes a run in `state` straight into the file, as the run transactions leave one.
    pub fn insert_run(temp: &TempSupport, run_id: &str, state: &str) {
        temp.raw()
            .execute(
                "INSERT INTO runs (run_id, command_id, root_id, path, name, requested_by, state,
                    requested_at, full_file_revision, executable_digest, schema_digest,
                    inputs_json, last_output_seq)
                 VALUES (?1, ?2, 'root_01j8x3n1b3c5d7e9f1g3h5j7k9', 'one.md', 'one', 'flow', ?3,
                    ?4, ?5, ?5, ?5, '{}', 0)",
                rusqlite::params![run_id, ID, state, NOW_MS, "b".repeat(64)],
            )
            .unwrap();
    }

    pub fn set_state(temp: &TempSupport, run_id: &str, state: &str) {
        temp.raw()
            .execute(
                "UPDATE runs SET state = ?2 WHERE run_id = ?1",
                [run_id, state],
            )
            .unwrap();
    }
}

use helpers::*;

#[test]
fn only_a_run_past_the_boundary_that_has_not_ended_is_held() {
    let temp = TempSupport::new("awake-runs");
    let store = open(&temp);
    assert!(store.held_runs().unwrap().is_empty());
    insert_run(&temp, "run_01j8x3n1b3c5d7e9f1g3h5j7m1", "queued");
    assert!(
        store.held_runs().unwrap().is_empty(),
        "a queued run is before the boundary"
    );
    for (state, held) in [
        ("starting", true),
        ("running", true),
        ("succeeded", false),
        ("failed", false),
        ("cancelled", false),
        ("interrupted_unknown", false),
    ] {
        set_state(&temp, "run_01j8x3n1b3c5d7e9f1g3h5j7m1", state);
        assert_eq!(!store.held_runs().unwrap().is_empty(), held, "{state}");
    }
}

/// A flow's own run holds nothing, so a parked flow keeps no Mac awake; a poll's step run holds
/// only while an attempt is starting or running, never between attempts.
#[test]
fn a_waiting_flow_and_a_poll_between_attempts_are_not_held() {
    let temp = TempSupport::new("awake-flows");
    let store = open(&temp);
    let flow = "run_01j8x3n1b3c5d7e9f1g3h5j7f1";
    insert_run(&temp, flow, "running");
    temp.raw()
        .execute("UPDATE runs SET flow = 1 WHERE run_id = ?1", [flow])
        .unwrap();
    assert!(
        store.held_runs().unwrap().is_empty(),
        "a flow's own run starts no process"
    );
    let poll = "run_01j8x3n1b3c5d7e9f1g3h5j7p1";
    insert_run(&temp, poll, "running");
    // The attempt alone decides here, so its step and flow rows are left out.
    let attempt = |number: i64, state: &str| {
        let raw = temp.raw();
        raw.execute_batch("PRAGMA foreign_keys = OFF").unwrap();
        raw.execute(
            "INSERT INTO poll_attempts (run_id, attempt, claim, dispatch, state, claimed_at)
                 VALUES (?1, ?2, 1, ?2, ?3, ?4)",
            rusqlite::params![poll, number, state, NOW_MS],
        )
        .unwrap();
    };
    attempt(1, "running");
    assert!(!store.held_runs().unwrap().is_empty(), "an attempt runs");
    temp.raw()
        .execute(
            "UPDATE poll_attempts SET state = 'succeeded' WHERE run_id = ?1",
            [poll],
        )
        .unwrap();
    assert!(store.held_runs().unwrap().is_empty(), "between attempts");
    attempt(2, "starting");
    assert!(!store.held_runs().unwrap().is_empty(), "the next attempt");
}

/// Each run held names its command and the schedule that requested it, which the runtime
/// resolves `runs.keep_mac_awake` for.
#[test]
fn a_run_held_names_its_command_and_schedule() {
    use overcoil_store::keep_awake::HeldRun;
    let temp = TempSupport::new("awake-scopes");
    let store = open(&temp);
    insert_run(&temp, "run_01j8x3n1b3c5d7e9f1g3h5j7m1", "running");
    insert_run(&temp, "run_01j8x3n1b3c5d7e9f1g3h5j7m2", "starting");
    // The schedule alone is read here, so its row is left out.
    let raw = temp.raw();
    raw.execute_batch("PRAGMA foreign_keys = OFF").unwrap();
    raw.execute(
        "UPDATE runs SET requested_by = 'schedule', schedule_id = 'sched-1' WHERE run_id = ?1",
        ["run_01j8x3n1b3c5d7e9f1g3h5j7m2"],
    )
    .unwrap();
    assert_eq!(
        store.held_runs().unwrap(),
        vec![
            HeldRun {
                command_id: ID.to_owned(),
                schedule_id: None,
            },
            HeldRun {
                command_id: ID.to_owned(),
                schedule_id: Some("sched-1".to_owned()),
            },
        ]
    );
}

/// Both the power assertion and a client's occupied slots use the outer
/// request even when the running step is inside a nested flow.
#[test]
fn a_nested_process_follows_the_request_that_started_the_flow() {
    use overcoil_store::runs::{DispatchDecision, DispatchOutcome, never};
    let temp = TempSupport::new("flow-scopes");
    let mut store = open(&temp);
    let (outer, inner, child, candidate) = ("outer", "inner", "process", "candidate");
    for id in [outer, inner, child] {
        insert_run(&temp, id, "running");
    }
    insert_run(&temp, candidate, "queued");
    // Only the parent edges and requester columns participate in this read.
    let raw = temp.raw();
    raw.execute_batch("PRAGMA foreign_keys = OFF;
        UPDATE runs SET flow = 1 WHERE run_id IN ('outer', 'inner');
        UPDATE runs SET requested_by = 'schedule', schedule_id = 'morning' WHERE run_id = 'outer';
        UPDATE runs SET requested_by = 'principal', principal_id = 'one' WHERE run_id = 'candidate';
        INSERT INTO flow_step_runs (run_id, flow_run_id, step, items_json, attempt, claim, detached)
         VALUES ('process', 'inner', 'work', '[]', 1, 1, 0), ('inner', 'outer', 'nested', '[]', 1, 1, 0);
    ").unwrap();
    let held = store.held_runs().unwrap();
    assert_eq!(held.len(), 1);
    assert_eq!(held[0].schedule_id.as_deref(), Some("morning"));
    let mut check = |slots: Option<(&str, u64)>| {
        let outcome = store
            .dispatch_run(
                candidate,
                NOW_MS,
                |facts| {
                    assert_eq!(facts.running, 1);
                    assert_eq!(
                        facts
                            .client_slots
                            .as_ref()
                            .map(|(name, count)| (name.as_str(), *count)),
                        slots
                    );
                    DispatchDecision::Wait
                },
                &mut never,
            )
            .unwrap();
        assert_eq!(outcome, DispatchOutcome::Waiting);
    };
    check(None);
    raw.execute("UPDATE runs SET requested_by = 'principal', principal_id = 'one', schedule_id = NULL WHERE run_id = 'outer'",[]).unwrap();
    check(Some(("one", 1)));
    raw.execute(
        "UPDATE runs SET principal_id = 'two' WHERE run_id = 'outer'",
        [],
    )
    .unwrap();
    check(None);
}

/// A verification's run takes the slot of the client that asked for the verification, which
/// its row names, since the run itself names no principal.
#[test]
fn a_verifications_run_takes_its_requesters_slot() {
    use overcoil_store::runs::{DispatchDecision, never};
    let temp = TempSupport::new("verification-slots");
    let mut store = open(&temp);
    insert_run(&temp, "case", "running");
    insert_run(&temp, "candidate", "queued");
    let raw = temp.raw();
    raw.execute_batch("PRAGMA foreign_keys = OFF").unwrap();
    raw.execute(
        "INSERT INTO verifications (verification_id, command_id, principal_id, request_id, state,
            started_at, full_file_revision, executable_digest, examples_revision, proposal)
         VALUES ('v-1', ?1, 'one', 'q-1', 'in_progress', ?2, ?3, ?3, ?3, 0)",
        rusqlite::params![ID, NOW_MS, "b".repeat(64)],
    )
    .unwrap();
    raw.execute_batch(
        "UPDATE runs SET requested_by = 'verification', verification_id = 'v-1',
                verification_case = 'one', verification_repetition = 1
          WHERE run_id = 'case';
         UPDATE runs SET requested_by = 'principal', principal_id = 'one'
          WHERE run_id = 'candidate';",
    )
    .unwrap();
    let mut slots = None;
    store
        .dispatch_run(
            "candidate",
            NOW_MS,
            |facts| {
                slots.clone_from(&facts.client_slots);
                DispatchDecision::Wait
            },
            &mut never,
        )
        .unwrap();
    assert_eq!(slots, Some(("one".to_owned(), 1)));
}
