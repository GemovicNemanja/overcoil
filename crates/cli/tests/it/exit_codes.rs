//! Exit codes follow `spec/protocol/errors.json` and the outcome table of `cli.md`, with the
//! cases of `spec/protocol/fixtures/exit-codes.json`. Every case's command is one this CLI
//! produces, so every case is computed.

use overcoil_cli::document::{Outcome, exit_code};
use overcoil_cli::registry;
use overcoil_fixtures::{Manifest, check_cases, spec_json};
use overcoil_protocol::cli_output::ResultDocument;
use overcoil_protocol::errors::ErrorRegistry;
use serde_json::Value;

#[test]
fn documents_exit_as_the_fixtures_state() {
    let manifest = Manifest::load("protocol", "exit-codes").unwrap();
    check_cases(&manifest, |case| {
        let document: ResultDocument =
            serde_json::from_value(case.input().unwrap()["json"].clone())
                .map_err(|e| e.to_string())?;
        let expected = case.expected().unwrap()["exit_code"].as_i64().unwrap() as i32;
        let computed = exit_code(
            &document.command,
            document.ok,
            document.state.as_deref(),
            document.result.as_ref(),
            document.error.as_ref(),
        );
        match computed {
            Some(code) if code == expected => Ok(()),
            Some(code) => Err(format!("computed {code}, the fixture expects {expected}")),
            None => Err(format!(
                "no exit code for command {}, which this CLI produces",
                document.command
            )),
        }
    })
    .unwrap();
}

#[test]
fn every_registered_error_exits_with_its_registry_exit() {
    let registry: ErrorRegistry =
        serde_json::from_value(spec_json("protocol/errors.json").unwrap()).unwrap();
    assert_eq!(registry.overcoil_cli, 1);
    for entry in &registry.codes {
        let Some(exit) = entry.exit else {
            continue;
        };
        assert_eq!(
            registry::exit_code(&entry.code),
            Some(exit),
            "{}",
            entry.code
        );
        let outcome = Outcome::error("run", registry::simple(&entry.code, "x"));
        let document = outcome.document();
        assert_eq!(document.exit_code, exit, "{}", entry.code);
        assert!(!document.ok);
        assert_eq!(
            document.error.as_ref().unwrap().retryable,
            entry.retryable,
            "{}",
            entry.code
        );
        let action = document
            .next_step
            .as_ref()
            .map_or("none", |step| step.action.as_str());
        assert_eq!(action, entry.next_step, "{}", entry.code);
        assert!(
            registry.exit_codes.iter().any(|row| row.exit == exit),
            "{} exits with a code the table names",
            entry.code
        );
    }
    for name in [
        "ok",
        "internal_error",
        "usage_error",
        "needs_person",
        "invalid_definition",
        "run_failed",
        "outcome_not_complete",
    ] {
        assert!(
            registry::exit_named(name).is_some(),
            "{name} is in the table"
        );
    }
    let json = spec_json("protocol/errors.json").unwrap();
    assert_eq!(json["overcoil_cli"], Value::from(1));
}

#[test]
fn an_awaiting_run_carries_the_wait_for_person_next_step() {
    let mut outcome = Outcome::ok("run", serde_json::Map::new());
    outcome.state = Some("awaiting_confirmation".to_owned());
    outcome.request_id = Some("r".to_owned());
    let document = outcome.document();
    assert_eq!(document.exit_code, 7);
    assert_eq!(document.next_step.unwrap().action, "wait_for_person");
    assert_eq!(document.deduplicated, Some(false));
}
