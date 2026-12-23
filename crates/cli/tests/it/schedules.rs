//! `schedule list` and `schedule show` against a runtime in this process, as the built-in
//! `local` principal: `schedule propose` is no subcommand, since a schedule is an entry of its
//! command's file; a schedule enabled apart from its file before schedules moved into the files
//! is moved into the file at the start and listed and shown `enabled` in both output modes,
//! with its overlap choice; and no subcommand enables, pauses or removes one.

#![cfg(debug_assertions)]

use crate::support;

use overcoil_cli::{Environment, Host};
use overcoil_protocol::ops::ClientKind;
use overcoil_store::invocation::Scope;
use overcoil_store::policy::{Payload, Policy, ScheduleEnablement};
use overcoil_store::runs::{PrincipalRow, Request};
use overcoil_store::schedules::{
    NewSchedule, ProposeOutcome, ScheduleChange, ScheduleWrite, row_state,
};
use serde_json::{Value, json};
use support::runtime::Fixture;
use support::{Captured, base_command, cli};

#[cfg(test)]
mod helpers {
    use super::*;

    /// The base command's ID.
    pub const BASE: &str = "4b3a2c1d-0e9f-4a8b-9c7d-6e5f4a3b2c1d";
    /// Who proposed the schedules, before schedules moved into the files.
    pub const PROPOSER: &str = "prn_01j8x3n1b3c5d7e9f1g3h5j7m9";

    pub fn run(args: &[&str], stdin: &[u8], host: &Host) -> Captured {
        let local = Environment {
            client: Some("local".to_owned()),
            run_context: None,
        };
        cli(args, stdin, &local, host)
    }

    /// Stores a schedule of the base command as one proposed and then enabled against its
    /// approval before schedules moved into the files: the store's own writes. The runtime
    /// moves it into the file when it starts.
    pub fn enabled_apart(fixture: &Fixture, schedule_id: &str, definition: Value) -> String {
        let mut store = fixture.open_store();
        store
            .ensure_principal(&PrincipalRow {
                principal_id: PROPOSER.to_owned(),
                name: "proposer".to_owned(),
                kind: ClientKind::Mcp,
                display_name: "Proposer".to_owned(),
                client_version: "test".to_owned(),
                claimed_info_json: "{}".to_owned(),
                key: [3; 32],
                created_at: 0,
            })
            .unwrap();
        let outcome = store
            .propose_schedule(
                &Request {
                    principal_id: PROPOSER.to_owned(),
                    request_id: schedule_id.to_owned(),
                    op: "schedule.propose".to_owned(),
                    params_digest: "0".repeat(64),
                    submitted_at: 0,
                },
                &NewSchedule {
                    schedule_id: schedule_id.to_owned(),
                    command_id: BASE.to_owned(),
                    definition: serde_json::from_value(definition).unwrap(),
                    proposed_by: PROPOSER.to_owned(),
                    created_at: 0,
                },
                "{}",
            )
            .unwrap();
        assert_eq!(outcome, ProposeOutcome::Created);
        store
            .append_schedule_decision(
                vec![Payload::ScheduleEnablement(ScheduleEnablement {
                    command_id: BASE.to_owned(),
                    enabled: true,
                    generation: Some(1),
                    running_flows: None,
                    schedule_id: schedule_id.to_owned(),
                })],
                &ScheduleWrite {
                    schedule_id: schedule_id.to_owned(),
                    expect_state: row_state::PROPOSED.to_owned(),
                    expect_revision: 1,
                    change: ScheduleChange::Enable { group: None },
                    at: 0,
                },
                None,
                0,
            )
            .unwrap();
        schedule_id.to_owned()
    }
}

use helpers::*;

#[test]
fn a_schedule_is_listed_and_shown_and_never_proposed_or_enabled_here() {
    let mut fixture = Fixture::new();
    fixture.command(
        "base",
        &base_command(),
        Some((Policy::AllowScoped, Some(Scope::AnyValid))),
    );
    let id = enabled_apart(
        &fixture,
        "sch_01j8x3n1b3c5d7e9f1g3h5j7k1",
        json!({
            "overcoil_schedule": 1,
            "timing": {"kind": "daily", "times": ["09:00"], "time_zone": "Europe/Belgrade"},
            "inputs": {"word": "hello"},
            "missed": {"policy": "skip"},
        }),
    );
    // A schedule that skips overlaps quietly shows its choice.
    let quiet = enabled_apart(
        &fixture,
        "sch_01j8x3n1b3c5d7e9f1g3h5j7k2",
        json!({
            "overcoil_schedule": 1,
            "timing": {"kind": "daily", "times": ["10:00"], "time_zone": "Europe/Belgrade"},
            "inputs": {"word": "hi"},
            "missed": {"policy": "skip"},
            "overlap": "skip_quietly",
        }),
    );
    fixture.start();
    let host = fixture.host();

    // No subcommand proposes a schedule: the command's file holds them.
    let refused = run(
        &[
            "--json",
            "schedule",
            "propose",
            "base-command",
            "--schedule-json",
            "-",
        ],
        b"{}",
        &host,
    );
    assert_eq!(refused.code, 2);
    assert_eq!(refused.document().error.unwrap().code, "usage_error");

    let listed = run(&["--json", "schedule", "list"], b"", &host);
    let items = listed.document().result.unwrap()["items"].clone();
    assert_eq!(items.as_array().unwrap().len(), 2);
    assert_eq!(items[0]["schedule_id"], id.as_str());
    assert_eq!(items[0]["state"], "enabled");
    let human = run(
        &["schedule", "list", "--command", "base-command"],
        b"",
        &host,
    );
    assert_eq!(human.code, 0, "{}", human.stderr_text());
    assert!(human.stdout_text().contains(&format!("{id}\t")));
    assert!(human.stdout_text().contains("\tenabled\t"));

    let shown = run(&["--json", "schedule", "show", &id], b"", &host);
    let result = shown.document().result.unwrap();
    assert_eq!(result["schedule"]["state"], "enabled");
    assert_eq!(result["schedule"]["missed"], json!({"policy": "skip"}));
    assert_eq!(
        result["schedule"].get("overlap"),
        None,
        "absent reads as block"
    );
    let human = run(&["schedule", "show", &id], b"", &host);
    assert!(
        human.stdout_text().contains("timing: {"),
        "{}",
        human.stdout_text()
    );
    assert!(human.stdout_text().contains("\noverlap: block\n"));
    let missing = run(
        &[
            "--json",
            "schedule",
            "show",
            "sch_01j8x3n1b3c5d7e9f1g3h5j7k9",
        ],
        b"",
        &host,
    );
    assert_eq!(missing.document().error.unwrap().code, "not_found");

    // No subcommand enables, pauses or removes a schedule.
    for word in ["enable", "pause", "resume", "remove"] {
        let refused = run(&["--json", "schedule", word, &id], b"", &host);
        assert_eq!(refused.code, 2, "{word}");
        assert_eq!(refused.document().error.unwrap().code, "usage_error");
    }

    // The quiet one shows its choice.
    let shown = run(&["--json", "schedule", "show", &quiet], b"", &host);
    assert_eq!(
        shown.document().result.unwrap()["schedule"]["overlap"],
        "skip_quietly"
    );
    let human = run(&["schedule", "show", &quiet], b"", &host);
    assert!(human.stdout_text().contains("\noverlap: skip_quietly\n"));
}
