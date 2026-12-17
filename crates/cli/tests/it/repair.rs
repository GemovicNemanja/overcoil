//! `repair` and `repair show` against a runtime in this process, as the built-in `local`
//! principal: `repair` reads the note from a file or stdin before connecting, builds a package
//! for a run and replays it under the same request ID; `repair show` reads it back; and a
//! refusal exits with the registry's code.

#![cfg(debug_assertions)]

use crate::support;

use std::time::{Duration, Instant};

use overcoil_cli::{Environment, Host};
use overcoil_store::invocation::Scope;
use overcoil_store::policy::Policy;
use serde_json::Value;
use support::runtime::Fixture;
use support::{Captured, cli, variant};

#[cfg(test)]
mod helpers {
    use super::*;

    pub fn run(args: &[&str], stdin: &[u8], host: &Host) -> Captured {
        let local = Environment {
            client: Some("local".to_owned()),
            run_context: None,
        };
        cli(args, stdin, &local, host)
    }

    /// Runs `fail-command` to its end and returns the run's ID.
    pub fn failed_run(host: &Host) -> String {
        let run_id = run(&["--json", "run", "fail-command"], b"", host)
            .document()
            .run_id
            .unwrap();
        let started = Instant::now();
        while run(&["--json", "run", "status", &run_id], b"", host)
            .document()
            .state
            .as_deref()
            != Some("failed")
        {
            assert!(
                started.elapsed() < Duration::from_secs(20),
                "the run never failed"
            );
            std::thread::sleep(Duration::from_millis(50));
        }
        run_id
    }
}

use helpers::*;

#[test]
fn repair_builds_a_package_from_a_run_and_repair_show_reads_it() {
    let mut fixture = Fixture::new();
    fixture.command(
        "fail",
        &variant("0002", "fail-command", "[\"/usr/bin/false\"]"),
        Some((Policy::AllowScoped, Some(Scope::AnyValid))),
    );
    fixture.start();
    let host = fixture.host();
    let run_id = failed_run(&host);

    // The note comes from stdin, in JSON mode.
    let built = run(
        &[
            "--json",
            "repair",
            &run_id,
            "--note-file",
            "-",
            "--request-id",
            "r-1",
        ],
        b"It should succeed.",
        &host,
    );
    let document = built.document();
    assert_eq!(built.code, 0, "{document:?}");
    assert_eq!(document.command, "repair");
    assert_eq!(document.run_id.as_deref(), Some(run_id.as_str()));
    assert_eq!(document.deduplicated, Some(false));
    let result = document.result.unwrap();
    let package_id = result["repair_package_id"].as_str().unwrap().to_owned();
    assert_eq!(result["package"]["note"], "It should succeed.");
    assert_eq!(result["package"]["run"]["state"], "failed");

    // Human mode replays the same package and says what the person does with it.
    let human = run(
        &["repair", &run_id, "--note-file", "-", "--request-id", "r-1"],
        b"It should succeed.",
        &host,
    );
    assert_eq!(human.code, 0, "{}", human.stderr_text());
    assert!(
        human
            .stdout_text()
            .starts_with(&format!("repair package {package_id}\n"))
    );
    assert!(
        human
            .stderr_text()
            .contains("shares it with an agent in the app")
    );

    let shown = run(&["--json", "repair", "show", &package_id], b"", &host);
    let document = shown.document();
    assert_eq!(shown.code, 0, "{document:?}");
    assert_eq!(document.command, "repair show");
    let shown = document.result.unwrap();
    assert_eq!(shown["package"], result["package"]);
    // Who a package is shared with is the app's to read, with repair.read_all.
    assert_eq!(shown["shared_with"], Value::Null);

    // Refusals: an unknown package from the runtime, an unreadable note before connecting, and
    // a request ID on the command that sends none.
    let missing = run(
        &["--json", "repair", "show", "rpk_00000000000000000000000000"],
        b"",
        &host,
    );
    assert_eq!(missing.code, 4);
    assert_eq!(missing.document().error.unwrap().code, "not_found");
    let unreadable = run(
        &[
            "--json",
            "repair",
            &run_id,
            "--note-file",
            "/nonexistent/overcoil-note.txt",
        ],
        b"",
        &host,
    );
    assert_eq!(unreadable.code, 2);
    assert_eq!(unreadable.document().error.unwrap().code, "usage_error");
    let with_id = run(
        &["--json", "repair", "show", &package_id, "--request-id", "r"],
        b"",
        &host,
    );
    assert_eq!(with_id.code, 2);
}
