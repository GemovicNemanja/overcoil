//! `problems` and `problems show` against a runtime in this process, as the built-in `local`
//! principal: a failed run and a refused one each leave a problem that `problems` lists, newest
//! first, filtered by kind and command, in JSON and in human mode; `problems show` reads one with
//! every member; and an unknown problem is `not_found`.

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

    pub fn run(args: &[&str], host: &Host) -> Captured {
        let local = Environment {
            client: Some("local".to_owned()),
            run_context: None,
        };
        cli(args, b"", &local, host)
    }

    /// Runs `command` and waits until its run reaches `state`, returning the run's ID.
    pub fn ended(command: &str, state: &str, host: &Host) -> String {
        let run_id = run(&["--json", "run", command], host)
            .document()
            .run_id
            .unwrap();
        let started = Instant::now();
        while run(&["--json", "run", "status", &run_id], host)
            .document()
            .state
            .as_deref()
            != Some(state)
        {
            assert!(
                started.elapsed() < Duration::from_secs(20),
                "the run never reached {state}"
            );
            std::thread::sleep(Duration::from_millis(50));
        }
        run_id
    }

    /// The listed problems of a `problems` document.
    pub fn listed(captured: &Captured) -> Vec<Value> {
        let document = captured.document();
        assert_eq!(captured.code, 0, "{document:?}");
        assert_eq!(document.command, "problems");
        document.result.unwrap()["items"]
            .as_array()
            .unwrap()
            .clone()
    }
}

use helpers::*;

#[test]
fn problems_lists_and_shows_what_went_wrong() {
    let mut fixture = Fixture::new();
    fixture.command(
        "fail",
        &variant("0002", "fail-command", "[\"/usr/bin/false\"]"),
        Some((Policy::AllowScoped, Some(Scope::AnyValid))),
    );
    // Never approved, so its run is refused at the admission gate.
    fixture.command(
        "unapproved",
        &variant("0003", "unapproved-command", "[\"/usr/bin/true\"]"),
        None,
    );
    fixture.start();
    let host = fixture.host();
    let failed = ended("fail-command", "failed", &host);
    let refused = ended("unapproved-command", "rejected", &host);

    // Newest first: the refusal, then the failure, each pointing at its run.
    let open = listed(&run(&["--json", "problems"], &host));
    let runs: Vec<&str> = open
        .iter()
        .map(|problem| problem["run_id"].as_str().unwrap())
        .collect();
    assert_eq!(runs, [refused.as_str(), failed.as_str()], "{open:?}");
    assert_eq!(open[0]["kind"], "run_rejected");
    assert_eq!(open[0]["code"], "not_approved");
    assert_eq!(open[0]["command"]["name"], "unapproved-command");
    assert_eq!(open[1]["kind"], "run_failed");
    assert_eq!(open[1]["code"], Value::Null);
    assert_eq!(open[1]["reason"], "failed");
    assert_eq!(open[1]["next_step"]["action"], "fix_file");
    assert_eq!(open[1]["resolved_by"], Value::Null);

    // Filters: by kind, by command, and every problem with --all.
    let kinds = listed(&run(&["--json", "problems", "--kind", "run_failed"], &host));
    assert_eq!(kinds.len(), 1);
    assert_eq!(kinds[0]["run_id"], failed.as_str());
    let by_command = listed(&run(
        &["--json", "problems", "--command", "unapproved-command"],
        &host,
    ));
    assert_eq!(by_command.len(), 1);
    assert_eq!(by_command[0]["run_id"], refused.as_str());
    assert_eq!(listed(&run(&["--json", "problems", "--all"], &host)), open);
    let paged = run(&["--json", "problems", "--limit", "1"], &host);
    assert_eq!(listed(&paged).len(), 1);
    let cursor = paged.document().result.unwrap()["next_cursor"]
        .as_str()
        .unwrap()
        .to_owned();
    let rest = listed(&run(&["--json", "problems", "--cursor", &cursor], &host));
    assert_eq!(rest, open[1..]);

    // Human mode: one line per problem, its next step below it.
    let human = run(&["problems"], &host);
    assert_eq!(human.code, 0, "{}", human.stderr_text());
    let text = human.stdout_text();
    let lines: Vec<&str> = text.lines().collect();
    assert!(
        lines[0].contains("\trun_rejected\tfixtures/unapproved-command\tnot_approved\topen\t"),
        "{text}"
    );
    assert!(lines[1].starts_with("\tnext step: "), "{text}");
    assert!(
        lines[2].contains("\trun_failed\tfixtures/fail-command\tfailed\topen\t"),
        "{text}"
    );
    assert_eq!(lines[3], "\tnext step: Fix the command file.", "{text}");

    // `problems show` reads one problem whole, in both modes.
    let problem_id = open[1]["problem_id"].as_str().unwrap().to_owned();
    let shown = run(&["--json", "problems", "show", &problem_id], &host);
    let document = shown.document();
    assert_eq!(shown.code, 0, "{document:?}");
    assert_eq!(document.command, "problems show");
    assert_eq!(document.result.unwrap()["problem"], open[1]);
    let human = run(&["problems", "show", &problem_id], &host);
    assert_eq!(human.code, 0, "{}", human.stderr_text());
    let text = human.stdout_text();
    assert!(
        text.starts_with(&format!("problem_id: {problem_id}\nkind: run_failed\n")),
        "{text}"
    );
    assert!(text.contains(&format!("\nrun_id: {failed}\n")), "{text}");
    assert!(text.ends_with("\nresolved_by: -\n"), "{text}");

    // An unknown problem is not_found, exit 4; one with a request ID never reaches the runtime.
    let missing = run(
        &[
            "--json",
            "problems",
            "show",
            "prb_00000000000000000000000000",
        ],
        &host,
    );
    assert_eq!(missing.code, 4);
    let error = missing.document().error.unwrap();
    assert_eq!(error.code, "not_found");
    assert_eq!(error.details["resource"], "problem");
    let with_id = run(
        &[
            "--json",
            "problems",
            "show",
            &problem_id,
            "--request-id",
            "r",
        ],
        &host,
    );
    assert_eq!(with_id.code, 2);
    assert_eq!(with_id.document().error.unwrap().code, "usage_error");
}
