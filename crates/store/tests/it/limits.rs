//! The limits the store reads from the signed chain (`crate::limits` of the store): the
//! settings catalogue's defaults when no record sets one, the latest record of a scope deciding,
//! whether a person's retention decision in the app or a `setting_change` the settings file
//! asked for; a command's value only tightening unless the person approved its loosening for
//! that command's admission in force; nothing known in lockdown, where the job removes nothing;
//! and schedules paused after the number of interrupted runs in a row the chain holds.

use crate::retention::helpers::{COMMAND, decide, own, run, settings, with_principal};
use crate::support::{self, NOW_MS};

use std::collections::BTreeMap;

use overcoil_fixtures::spec_json;
use overcoil_store::artifacts::{ARTIFACT_BUDGET_BYTES, ARTIFACT_MAX_AGE_MS, ArtifactLimits};
use overcoil_store::chain::{Integrity, StoreError};
use overcoil_store::keys::KeyItem;
use overcoil_store::limits::{Limit, PAUSE_AFTER_INTERRUPTED};
use overcoil_store::migrations::Migrations;
use overcoil_store::open::Store;
use overcoil_store::policy::{Payload, SettingChange, SettingScope};
use overcoil_store::retention::{
    Candidate, CommandLimits, Loosened, RUN_MAX_AGE_MS, RUN_MAX_COUNT, RUN_MAX_OUTPUT_BYTES,
    RunLimits, losing_payloads,
};
use rusqlite::params;
use serde_json::{Value, json};

const DAY_MS: u64 = 86_400_000;

#[cfg(test)]
mod helpers {
    use super::*;

    /// The `setting_change` the chain records for one value of `key` at `scope`.
    pub fn change(
        key: &str,
        scope: SettingScope,
        value: Value,
        generation: Option<Option<u64>>,
    ) -> Payload {
        Payload::SettingChange(SettingChange {
            generation,
            key: key.to_owned(),
            page_id: None,
            previous: value.clone(),
            read: 1,
            scope,
            value,
        })
    }

    pub fn command() -> SettingScope {
        SettingScope::Command {
            name: COMMAND.to_owned(),
        }
    }

    /// An admission of [`COMMAND`] at `generation`.
    pub fn admitted(store: &mut Store, generation: u64) {
        let mut admission = crate::retention::helpers::admission("rev");
        admission.generation = generation;
        store.append(Payload::Admission(admission), NOW_MS).unwrap();
    }

    /// The catalogue entry of `key`.
    pub fn catalogue_key(key: &str) -> Value {
        spec_json("storage/settings.json").unwrap()["keys"]
            .as_array()
            .unwrap()
            .iter()
            .find(|entry| entry["key"] == key)
            .cloned()
            .unwrap_or_else(|| panic!("{key} is no catalogue key"))
    }

    /// A size as the catalogue writes one, in bytes.
    pub fn bytes(written: &Value) -> u64 {
        overcoil_protocol::settings::parse_size(written.as_str().unwrap()).unwrap()
    }

    /// A store in lockdown: the chain's head is gone, so nothing verifies.
    pub fn locked(temp: &support::TempSupport) -> Store {
        temp.memory.remove(KeyItem::Head);
        let store = Store::open(
            &temp.path,
            &Migrations::builtin(),
            &support::OPTIONS,
            temp.keys(),
        )
        .unwrap();
        assert_ne!(store.integrity(), Integrity::Verified);
        store
    }

    /// Whether a run still keeps its output and result.
    pub fn kept(raw: &rusqlite::Connection, run_id: &str) -> bool {
        raw.query_row(
            "SELECT payloads_expired_at IS NULL FROM runs WHERE run_id = ?1",
            [run_id],
            |row| row.get(0),
        )
        .unwrap()
    }
}

use helpers::*;

/// With no record, every limit is the catalogue's default, and what admission keeps under when
/// no limit is known is the largest value the catalogue allows.
#[test]
fn the_defaults_are_the_catalogues() {
    for limit in Limit::ALL {
        let entry = catalogue_key(limit.key());
        assert_eq!(entry["class"], "safety", "{}", limit.key());
        let default = &entry["default"];
        let expected = match limit {
            Limit::RunMaxAge | Limit::ArtifactMaxAge => default.as_u64().unwrap() * DAY_MS,
            Limit::RunMaxOutput | Limit::ArtifactBudget => bytes(default),
            Limit::MetadataOnly => u64::from(default.as_bool().unwrap()),
            Limit::RunMaxCount | Limit::PauseAfterInterrupted => default.as_u64().unwrap(),
        };
        assert_eq!(limit.default_value(), expected, "{}", limit.key());
        assert!(entry.get("default_today").is_none(), "{}", limit.key());
    }
    assert_eq!(
        RunLimits::DEFAULT,
        RunLimits {
            max_age_ms: RUN_MAX_AGE_MS,
            max_count: RUN_MAX_COUNT,
            max_output_bytes: RUN_MAX_OUTPUT_BYTES,
        }
    );
    assert_eq!(PAUSE_AFTER_INTERRUPTED, 3);
    let (_temp, store) = with_principal("limits-defaults");
    let limits = store.limits().unwrap();
    assert_eq!(limits.run_limits(), RunLimits::DEFAULT);
    assert_eq!(
        limits.artifact_limits(COMMAND),
        ArtifactLimits {
            budget_bytes: ARTIFACT_BUDGET_BYTES,
            max_age_ms: ARTIFACT_MAX_AGE_MS,
            metadata_only: false,
        }
    );
    assert_eq!(limits.recorded(), vec![]);
    let budget = catalogue_key(Limit::ArtifactBudget.key());
    let age = catalogue_key(Limit::ArtifactMaxAge.key());
    assert_eq!(
        ArtifactLimits::KEEPING,
        ArtifactLimits {
            budget_bytes: bytes(&budget["type"]["maximum"]),
            max_age_ms: (age["type"]["maximum"].as_u64().unwrap() * DAY_MS) as i64,
            metadata_only: false,
        }
    );
}

/// The latest record of a scope decides: a stricter file line recorded after the person's
/// decision in the app replaces it, and a later decision in the app replaces that line's value,
/// a null in it putting the default back.
#[test]
fn the_latest_record_of_either_kind_decides() {
    let (_temp, mut store) = with_principal("limits-latest");
    settings(&mut store, 7 * DAY_MS as i64, 50_000, 1_000_000);
    let limits = store.limits().unwrap();
    assert_eq!(limits.global(Limit::RunMaxAge), 7 * DAY_MS);
    assert_eq!(limits.global(Limit::RunMaxCount), 50_000);
    // Ages as the file states them, rounded up to whole days.
    assert!(limits.recorded().contains(&(
        Limit::RunMaxAge.key(),
        None,
        overcoil_protocol::settings::SettingValue::Integer(7)
    )));

    store
        .append(
            change(Limit::RunMaxAge.key(), SettingScope::Global, json!(3), None),
            NOW_MS,
        )
        .unwrap();
    store
        .append(
            change(
                Limit::RunMaxOutput.key(),
                SettingScope::Global,
                json!("4 GiB"),
                None,
            ),
            NOW_MS,
        )
        .unwrap();
    let limits = store.limits().unwrap();
    assert_eq!(limits.global(Limit::RunMaxAge), 3 * DAY_MS);
    assert_eq!(limits.global(Limit::RunMaxOutput), 4 << 30);
    assert_eq!(limits.global(Limit::RunMaxCount), 50_000);

    // A decision in the app sets every limit of its scope; a null puts back the default.
    settings(&mut store, 10 * DAY_MS as i64, 20_000, 2_000_000);
    decide(
        &mut store,
        overcoil_store::policy::RetentionSettings {
            run_max_count: None,
            command_id: None,
            ..own(COMMAND)
        },
    );
    let limits = store.limits().unwrap();
    assert_eq!(limits.global(Limit::RunMaxAge), RUN_MAX_AGE_MS as u64);
    assert_eq!(limits.global(Limit::RunMaxCount), RUN_MAX_COUNT);
    assert_eq!(limits.global(Limit::RunMaxOutput), RUN_MAX_OUTPUT_BYTES);
}

/// A command's value tightens only: one looser than the global value that the person didn't
/// approve as a loosening for that command has no effect, even once a later global value made
/// it looser. A looser value approved for the command's admission in force applies to it alone,
/// and stops applying once the command is approved again at another generation.
#[test]
fn a_commands_value_tightens_unless_its_loosening_was_approved() {
    let (_temp, mut store) = with_principal("limits-command");
    admitted(&mut store, 1);
    store
        .append(
            change(Limit::RunMaxAge.key(), command(), json!(10), None),
            NOW_MS,
        )
        .unwrap();
    let limits = store.limits().unwrap();
    assert_eq!(limits.for_command(COMMAND, Limit::RunMaxAge), 10 * DAY_MS);
    // A later, stricter global value leaves the command's stricter-then value without effect.
    store
        .append(
            change(Limit::RunMaxAge.key(), SettingScope::Global, json!(5), None),
            NOW_MS,
        )
        .unwrap();
    let limits = store.limits().unwrap();
    assert_eq!(limits.for_command(COMMAND, Limit::RunMaxAge), 5 * DAY_MS);
    assert_eq!(limits.own(COMMAND, Limit::RunMaxAge), None);

    // An approved loosening bound to generation 1 applies to the command alone.
    store
        .append(
            change(Limit::RunMaxAge.key(), command(), json!(90), Some(Some(1))),
            NOW_MS,
        )
        .unwrap();
    store
        .append(
            change(
                Limit::MetadataOnly.key(),
                SettingScope::Global,
                json!(true),
                None,
            ),
            NOW_MS,
        )
        .unwrap();
    store
        .append(
            change(Limit::MetadataOnly.key(), command(), json!(false), None),
            NOW_MS,
        )
        .unwrap();
    let limits = store.limits().unwrap();
    assert_eq!(limits.global(Limit::RunMaxAge), 5 * DAY_MS);
    assert_eq!(limits.for_command(COMMAND, Limit::RunMaxAge), 90 * DAY_MS);
    let commands = limits.command_limits();
    assert!(commands[COMMAND].loosened.max_age_ms);
    assert_eq!(
        commands[COMMAND].within(limits.run_limits()).max_age_ms,
        (90 * DAY_MS) as i64
    );
    // Metadata only, true globally, stays on: the command's false wasn't an approved loosening.
    assert!(limits.artifact_limits(COMMAND).metadata_only);
    assert!(limits.command_choice(COMMAND).metadata_only);

    // Approved again at generation 2, the loosening no longer holds.
    admitted(&mut store, 2);
    let limits = store.limits().unwrap();
    assert_eq!(limits.for_command(COMMAND, Limit::RunMaxAge), 5 * DAY_MS);
}

/// A limit loosened for one command holds its runs in place of the global one, and the global
/// count and budget leave them out; a run of another command still meets the global ones.
#[test]
fn a_loosened_commands_runs_are_left_out_of_the_shared_count() {
    let global = RunLimits {
        max_age_ms: 100,
        max_count: 1,
        max_output_bytes: 1_000,
    };
    let loosened = CommandLimits {
        max_age_ms: Some(1_000),
        max_count: Some(3),
        max_output_bytes: None,
        loosened: Loosened {
            max_age_ms: true,
            max_count: true,
            max_output_bytes: false,
        },
    };
    let commands = BTreeMap::from([("a".to_owned(), loosened)]);
    let candidates: Vec<Candidate> = [
        ("run_0", "a", 1_000),
        ("run_1", "a", 999),
        ("run_2", "a", 500),
        ("run_3", "a", 400),
        ("run_4", "b", 990),
        ("run_5", "b", 980),
    ]
    .into_iter()
    .map(|(run_id, command_id, ended_at)| Candidate {
        run_id: run_id.to_owned(),
        command_id: command_id.to_owned(),
        ended_at,
        output_bytes: 1,
    })
    .collect();
    // Command a keeps its three newest runs, one of them older than the global age; its fourth
    // passes its own count. Command b keeps one run, the global count, and loses the next.
    assert_eq!(
        losing_payloads(&candidates, 1_000, global, &commands),
        ["run_5", "run_3"]
    );
}

/// The job removes what a recorded tightening no longer covers, under the chain's values; in
/// lockdown, where no limit is known, it removes no payload, and admission keeps a run's files
/// as long as any value allows.
#[test]
fn lockdown_keeps_every_payload() {
    let (temp, mut store) = with_principal("limits-lockdown");
    let raw = temp.raw();
    run(&raw, "run_new", COMMAND, "succeeded", Some(NOW_MS), 10);
    run(
        &raw,
        "run_old",
        COMMAND,
        "succeeded",
        Some(NOW_MS - 2 * DAY_MS as i64),
        10,
    );
    raw.execute(
        "INSERT INTO artifacts (run_id, path, size_bytes, admitted_at, expires_at)
         VALUES ('run_old', 'a.txt', 1, 0, ?1)",
        params![NOW_MS - 1],
    )
    .unwrap();
    store
        .append(
            change(Limit::RunMaxAge.key(), SettingScope::Global, json!(1), None),
            NOW_MS,
        )
        .unwrap();
    drop(store);

    let mut locked = locked(&temp);
    assert!(matches!(locked.limits(), Err(StoreError::Lockdown(_))));
    assert!(matches!(
        locked.artifact_limits(COMMAND),
        Err(StoreError::Lockdown(_))
    ));
    let swept = locked.retention_batch(NOW_MS, &mut |_| false).unwrap();
    assert!(swept.payloads_removed.is_empty());
    assert!(swept.artifacts.is_empty());
    assert!(
        locked
            .expire_artifacts(NOW_MS, &mut |_| false)
            .unwrap()
            .is_empty()
    );
    assert!(kept(&raw, "run_old"));
}

/// The job applies a recorded tightening: a run past the chain's age loses its payloads.
#[test]
fn the_job_applies_the_chains_values() {
    let (temp, mut store) = with_principal("limits-job");
    let raw = temp.raw();
    run(&raw, "run_new", COMMAND, "succeeded", Some(NOW_MS), 10);
    run(
        &raw,
        "run_old",
        COMMAND,
        "succeeded",
        Some(NOW_MS - 2 * DAY_MS as i64),
        10,
    );
    let swept = store.retention_batch(NOW_MS, &mut |_| false).unwrap();
    assert!(swept.payloads_removed.is_empty(), "the default keeps both");
    store
        .append(
            change(Limit::RunMaxAge.key(), SettingScope::Global, json!(1), None),
            NOW_MS,
        )
        .unwrap();
    let swept = store.retention_batch(NOW_MS, &mut |_| false).unwrap();
    assert_eq!(swept.payloads_removed, ["run_old"]);
    assert!(kept(&raw, "run_new"));
}

#[cfg(test)]
mod pausing {
    use super::*;

    pub const SCHEDULE: &str = "sch_1";

    /// An enabled schedule of [`COMMAND`], earlier runs of it ended in `states`, oldest first,
    /// and a run of its occurrence the runtime left running.
    pub fn left(name: &str, states: &[&str]) -> (support::TempSupport, Store) {
        let (temp, store) = with_principal(name);
        let raw = temp.raw();
        raw.execute(
            "INSERT INTO schedules (schedule_id, command_id, revision, definition_json, state,
                pause_reason, proposed_by, active_from_at, cursor_due_at, created_at, updated_at)
             VALUES (?1, ?2, 1, '{}', 'enabled', NULL, NULL, ?3, ?3, ?3, ?3)",
            params![SCHEDULE, COMMAND, NOW_MS],
        )
        .unwrap();
        for (i, state) in states.iter().enumerate() {
            run(
                &raw,
                &format!("run_{i}"),
                COMMAND,
                state,
                Some(NOW_MS - 10_000 + i as i64),
                0,
            );
        }
        run(&raw, "run_left", COMMAND, "running", None, 0);
        raw.execute(
            "INSERT INTO occurrences (schedule_id, revision, due_at, outcome, reason, run_id,
                claimed_at)
             VALUES (?1, 1, ?2, 'dispatched', NULL, 'run_left', ?2)",
            params![SCHEDULE, NOW_MS],
        )
        .unwrap();
        (temp, store)
    }

    pub fn paused(temp: &support::TempSupport) -> bool {
        temp.raw()
            .query_row(
                "SELECT pause_reason FROM schedules WHERE schedule_id = ?1",
                [SCHEDULE],
                |row| row.get::<_, Option<String>>(0),
            )
            .unwrap()
            .as_deref()
            == Some("interrupted_run")
    }
}

/// By default the third run in a row that ends `interrupted_unknown` pauses its schedule; two
/// leave it on, a run that ended another way starts the count again, a stricter global value of
/// 1 pauses after one, and a command's own value applies to it.
#[test]
fn schedules_pause_after_the_chains_number_of_interrupted_runs() {
    use pausing::*;
    let (temp, mut store) = left("pause-two", &["interrupted_unknown"]);
    assert_eq!(store.recover(NOW_MS + 1_000).unwrap().schedules_paused, 0);
    assert!(!paused(&temp));

    let (temp, mut store) = left(
        "pause-three",
        &["interrupted_unknown", "interrupted_unknown"],
    );
    assert_eq!(store.recover(NOW_MS + 1_000).unwrap().schedules_paused, 1);
    assert!(paused(&temp));

    let (_temp, mut store) = left(
        "pause-reset",
        &["interrupted_unknown", "succeeded", "interrupted_unknown"],
    );
    assert_eq!(store.recover(NOW_MS + 1_000).unwrap().schedules_paused, 0);

    let (_temp, mut store) = left("pause-one", &[]);
    support::pause_after_interrupted(&mut store, 1);
    assert_eq!(store.recover(NOW_MS + 1_000).unwrap().schedules_paused, 1);

    let (_temp, mut store) = left("pause-command", &["interrupted_unknown"]);
    store
        .append(
            change(
                Limit::PauseAfterInterrupted.key(),
                command(),
                json!(2),
                None,
            ),
            NOW_MS,
        )
        .unwrap();
    assert_eq!(store.recover(NOW_MS + 1_000).unwrap().schedules_paused, 1);
}

/// In lockdown, where the chain holds nothing, the first interrupted run pauses its schedule.
#[test]
fn lockdown_pauses_after_one_interrupted_run() {
    use pausing::*;
    let (temp, mut store) = left("pause-lockdown", &[]);
    admitted(&mut store, 1);
    drop(store);
    let mut store = locked(&temp);
    assert_eq!(store.recover(NOW_MS + 1_000).unwrap().schedules_paused, 1);
}
