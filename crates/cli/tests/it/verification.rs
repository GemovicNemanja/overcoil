//! `examples` and `verify` against a runtime in this process, as the built-in `local`
//! principal: a case written from a directory, listed and removed under the revision it expects;
//! a waited verification exits 0 when every repetition passed and 11 when one failed.

#![cfg(debug_assertions)]

use crate::support;

use overcoil_cli::{Environment, Host};
use overcoil_store::invocation::Scope;
use overcoil_store::policy::Policy;
use serde_json::{Value, json};
use support::runtime::Fixture;
use support::{Captured, Temp, cli, variant};

#[cfg(test)]
mod helpers {
    use super::*;

    pub fn run(args: &[&str], host: &Host) -> Captured {
        let local = Environment {
            client: Some("local".to_owned()),
            run_context: None,
        };
        cli(args, b"", &local, host)
    }

    /// A case directory expecting the summary to be `expected` for the input `hi`.
    pub fn case_dir(temp: &Temp, name: &str, expected: &str) -> String {
        let example = json!({
            "overcoil_example": 1,
            "params": {"word": "hi"},
            "expect": [{"check": "equals", "path": "/summary", "value": expected}]
        });
        let dir = temp.path(name);
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("example.json"), example.to_string()).unwrap();
        dir.to_string_lossy().into_owned()
    }
}

use helpers::*;

#[test]
fn examples_are_written_from_a_directory_and_verify_waits_for_the_verdict() {
    let mut fixture = Fixture::new();
    fixture.command(
        "echo",
        &variant(
            "0007",
            "echo-result",
            r#"["/bin/sh", "-c", "printf '{\"overcoil_result\":1,\"status\":\"complete\",\"summary\":\"%s\"}' \"$1\" > \"$OC_RESULT\"", "sh", {"param": "word"}]"#,
        ),
        Some((Policy::AllowScoped, Some(Scope::AnyValid))),
    );
    fixture.start();
    let host = fixture.host();
    let temp = Temp::new();

    let put = run(
        &[
            "--json",
            "examples",
            "put",
            "echo-result",
            "right",
            "--dir",
            &case_dir(&temp, "right", "hi"),
            "--expect-revision",
            "none",
        ],
        &host,
    )
    .document();
    assert!(put.ok, "{put:?}");
    assert_eq!(put.exit_code, 0);
    let revision = put.result.unwrap()["examples_revision"]
        .as_str()
        .unwrap()
        .to_owned();
    let second = run(
        &[
            "--json",
            "examples",
            "put",
            "echo-result",
            "wrong",
            "--dir",
            &case_dir(&temp, "wrong", "bye"),
            "--expect-revision",
            &revision,
        ],
        &host,
    )
    .document();
    assert!(second.ok, "{second:?}");
    let listed = run(&["--json", "examples", "echo-result"], &host).document();
    let cases: Vec<Value> = listed.result.unwrap()["cases"].as_array().unwrap().clone();
    assert_eq!(cases, [json!({"name": "right"}), json!({"name": "wrong"})]);

    let passed = run(
        &[
            "--json",
            "verify",
            "echo-result",
            "--case",
            "right",
            "--wait",
        ],
        &host,
    )
    .document();
    assert_eq!(passed.state.as_deref(), Some("passed"), "{passed:?}");
    assert_eq!(passed.exit_code, 0);
    let failed = run(&["--json", "verify", "echo-result", "--wait"], &host).document();
    assert_eq!(failed.state.as_deref(), Some("failed"));
    assert_eq!(failed.exit_code, 11);
    let verification_id = failed.result.unwrap()["verification_id"]
        .as_str()
        .unwrap()
        .to_owned();
    let status = run(&["--json", "verify", "status", &verification_id], &host).document();
    assert_eq!(status.state.as_deref(), Some("failed"));
    assert_eq!(status.result.unwrap()["record"]["state"], "failed");

    // A stale revision is a conflict and changes nothing.
    let stale = run(
        &[
            "--json",
            "examples",
            "remove",
            "echo-result",
            "wrong",
            "--expect-revision",
            &revision,
        ],
        &host,
    )
    .document();
    assert_eq!(stale.error.unwrap().code, "revision_conflict");
    assert_eq!(stale.exit_code, 5);
    fixture.stop();
}
