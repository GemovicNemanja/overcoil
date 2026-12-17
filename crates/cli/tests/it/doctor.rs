//! `overcoil doctor` against a runtime in this process, and with none: the local checks, the
//! runtime's passive report, a probe run only when `--probe` names it, and the exit code an
//! `error` finding gives. The runtime-side checks and the probes against fake agent CLIs are
//! the runtime crate's `tests/it/doctor.rs`.

#![cfg(debug_assertions)]

use crate::support;

use std::fs;
use std::os::unix::fs::PermissionsExt;

use overcoil_cli::Environment;
use overcoil_fixtures::spec_json;
use serde_json::{Map, Value};
use support::runtime::Fixture;
use support::{Captured, base_command, cli};

#[cfg(test)]
mod helpers {
    use super::*;

    pub fn as_client(name: Option<&str>) -> Environment {
        Environment {
            client: name.map(str::to_owned),
            run_context: None,
        }
    }

    pub fn checks(result: &Map<String, Value>) -> Vec<(String, String)> {
        result["findings"]
            .as_array()
            .unwrap()
            .iter()
            .map(|finding| {
                (
                    finding["check"].as_str().unwrap().to_owned(),
                    finding["severity"].as_str().unwrap().to_owned(),
                )
            })
            .collect()
    }

    pub fn result_of(captured: &Captured) -> Map<String, Value> {
        let document = captured.document();
        assert!(document.ok, "{:?}", document.error);
        assert_eq!(document.command, "doctor");
        document.result.unwrap()
    }

    /// Every finding carries the members the operation schema's `finding` requires.
    pub fn well_formed(result: &Map<String, Value>) {
        let schema = spec_json("protocol/operations.schema.json").unwrap();
        let required: Vec<&str> = schema["$defs"]["finding"]["required"]
            .as_array()
            .unwrap()
            .iter()
            .map(|member| member.as_str().unwrap())
            .collect();
        for finding in result["findings"].as_array().unwrap() {
            let members: Vec<&str> = finding
                .as_object()
                .unwrap()
                .keys()
                .map(String::as_str)
                .collect();
            let mut sorted_required = required.clone();
            sorted_required.sort_unstable();
            let mut sorted = members.clone();
            sorted.sort_unstable();
            assert_eq!(sorted, sorted_required, "{finding}");
        }
        assert!(result["generated_at"].is_string());
        assert!(result["probes_available"].is_array());
    }
}

use helpers::*;

#[test]
fn without_a_runtime_the_local_checks_are_the_report_and_exit_twelve() {
    let fixture = Fixture::new();
    let captured = cli(
        &["--json", "doctor"],
        b"",
        &as_client(None),
        &fixture.host(),
    );
    assert_eq!(captured.code, 12, "{}", captured.stderr_text());
    let result = result_of(&captured);
    well_formed(&result);
    assert_eq!(
        checks(&result),
        [
            ("runtime.connection".to_owned(), "error".to_owned()),
            ("client.credential".to_owned(), "error".to_owned()),
        ]
    );
    assert_eq!(result["findings"][0]["details"]["reason"], "socket_missing");
    assert_eq!(result["findings"][0]["next_step"]["action"], "open_app");
    assert_eq!(result["findings"][1]["details"]["reason"], "no_credential");

    // Human mode says the same on stdout, with the next step.
    let human = cli(&["doctor"], b"", &as_client(None), &fixture.host());
    assert_eq!(human.code, 12);
    let text = human.stdout_text();
    assert!(
        text.contains("error   runtime.connection: Overcoil isn't running."),
        "{text}"
    );
    assert!(text.contains("next: Open Overcoil.app"), "{text}");
}

#[test]
fn a_report_runs_the_passive_checks_and_a_probe_only_when_named() {
    let mut fixture = Fixture::new();
    fixture.command("hello", &base_command(), None);
    // A bundled Bash in place, which the report looks at and never starts.
    let bash_dir = fixture.temp.path("bash");
    fs::create_dir(&bash_dir).unwrap();
    fs::write(bash_dir.join("bash"), "#!/bin/sh\nexit 1\n").unwrap();
    fs::set_permissions(bash_dir.join("bash"), fs::Permissions::from_mode(0o755)).unwrap();
    fixture.bash_dir = Some(bash_dir);
    fixture.start();
    let host = fixture.host();

    let captured = cli(&["--json", "doctor"], b"", &as_client(Some("local")), &host);
    assert_eq!(captured.code, 0, "{}", captured.stdout_text());
    let result = result_of(&captured);
    well_formed(&result);
    let found = checks(&result);
    let names: Vec<&str> = found.iter().map(|(check, _)| check.as_str()).collect();
    assert_eq!(
        names,
        [
            "runtime.connection",
            "client.credential",
            "runtime.version",
            "runtime.integrity",
            "runtime.full_disk_access",
            "runtime.queue",
            "runtime.keep_awake",
            "runtime.auto_update",
            "runtime.bash",
            "environment.session_snapshot",
            "environment.profile_paths",
            "environment.command_executables",
            "environment.developer_tools",
        ]
    );
    assert!(found.iter().all(|(_, severity)| severity != "error"));
    assert!(result.get("probes").is_none(), "no probe was named");
    assert_eq!(
        result["probes_available"],
        serde_json::json!([
            "runtime.privacy_grants",
            "environment.agent_cli_version",
            "environment.agent_cli_sign_in"
        ])
    );
    let human = cli(&["doctor"], b"", &as_client(Some("local")), &host);
    assert_eq!(human.code, 0);
    assert!(
        human
            .stderr_text()
            .contains("overcoil doctor --probe <check>"),
        "{}",
        human.stderr_text()
    );

    // A named probe runs, and says what it ran: with no agent CLI profile stored, nothing.
    let probed = cli(
        &[
            "--json",
            "doctor",
            "--probe",
            "environment.agent_cli_version",
        ],
        b"",
        &as_client(Some("local")),
        &host,
    );
    assert_eq!(probed.code, 0);
    let probed = result_of(&probed);
    well_formed(&probed);
    let last = probed["findings"]
        .as_array()
        .unwrap()
        .last()
        .unwrap()
        .clone();
    assert_eq!(last["check"], "environment.agent_cli_version");
    assert_eq!(
        probed["probes"],
        serde_json::json!([{
            "check": "environment.agent_cli_version",
            "ran": false,
            "disclosure": "Ran nothing: no agent CLI a probe may start was found on a stored profile\u{2019}s PATH."
        }])
    );

    // A passive check is not a probe; the runtime refuses it and nothing runs.
    let refused = cli(
        &["--json", "doctor", "--probe", "runtime.queue"],
        b"",
        &as_client(Some("local")),
        &host,
    );
    let document = refused.document();
    assert!(!document.ok);
    let error = document.error.unwrap();
    assert_eq!(error.code, "invalid_params");
    assert_eq!(
        error.details["unknown_checks"],
        serde_json::json!(["runtime.queue"])
    );

    // A client without a credential still gets a report of what it found.
    let stranger = cli(
        &["--json", "doctor"],
        b"",
        &as_client(Some("stranger")),
        &host,
    );
    assert_eq!(stranger.code, 12);
    let stranger = result_of(&stranger);
    assert_eq!(
        checks(&stranger),
        [
            ("runtime.connection".to_owned(), "ok".to_owned()),
            ("client.credential".to_owned(), "error".to_owned()),
        ]
    );
    assert_eq!(
        stranger["findings"][1]["next_step"]["action"],
        "enroll_client"
    );
}

#[test]
fn probes_are_named_once_each() {
    let fixture = Fixture::new();
    let twice = cli(
        &[
            "--json",
            "doctor",
            "--probe",
            "environment.agent_cli_version",
            "--probe=environment.agent_cli_version",
        ],
        b"",
        &as_client(None),
        &fixture.host(),
    );
    assert_eq!(twice.code, 2);
    assert_eq!(twice.document().error.unwrap().code, "usage_error");
    let extra = cli(
        &["--json", "doctor", "now"],
        b"",
        &as_client(None),
        &fixture.host(),
    );
    assert_eq!(extra.code, 2);
}

#[test]
fn in_lockdown_the_report_names_the_cause() {
    let mut fixture = Fixture::new();
    fixture.command("hello", &base_command(), None);
    // A first start writes the built-in principal's credential. Then the chain's records stay
    // and its key is gone, so the runtime serves in lockdown and refuses to authenticate.
    fixture.start();
    fixture.stop();
    fixture.keys = std::sync::Arc::new(overcoil_store::keys::MemoryKeyStore::new());
    fixture.start();
    let captured = cli(
        &["--json", "doctor"],
        b"",
        &as_client(Some("local")),
        &fixture.host(),
    );
    assert_eq!(captured.code, 12, "{}", captured.stdout_text());
    let result = result_of(&captured);
    well_formed(&result);
    assert_eq!(
        checks(&result),
        [
            ("runtime.connection".to_owned(), "ok".to_owned()),
            ("client.credential".to_owned(), "ok".to_owned()),
            ("runtime.integrity".to_owned(), "error".to_owned()),
        ]
    );
    let integrity = &result["findings"][2];
    assert!(integrity["details"]["cause"].is_string(), "{integrity}");
    assert_eq!(integrity["next_step"]["action"], "resolve_lockdown");
}
