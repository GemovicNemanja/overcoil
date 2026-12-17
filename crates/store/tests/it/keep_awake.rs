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
    assert!(!store.holds_runs_past_boundary().unwrap());
    insert_run(&temp, "run_01j8x3n1b3c5d7e9f1g3h5j7m1", "queued");
    assert!(
        !store.holds_runs_past_boundary().unwrap(),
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
        assert_eq!(store.holds_runs_past_boundary().unwrap(), held, "{state}");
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
        !store.holds_runs_past_boundary().unwrap(),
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
    assert!(store.holds_runs_past_boundary().unwrap(), "an attempt runs");
    temp.raw()
        .execute(
            "UPDATE poll_attempts SET state = 'succeeded' WHERE run_id = ?1",
            [poll],
        )
        .unwrap();
    assert!(
        !store.holds_runs_past_boundary().unwrap(),
        "between attempts"
    );
    attempt(2, "starting");
    assert!(
        store.holds_runs_past_boundary().unwrap(),
        "the next attempt"
    );
}
