//! `overcoil log` against a runtime in this process, and with none (`spec/protocol/cli.md`,
//! log): the runtime log's entries through `log.read` with the options as its parameters, the
//! files themselves when no runtime answers, human lines, and the options a usage error refuses.
//! What the runtime writes is the runtime crate's `tests/it/runtime_log.rs`.

#![cfg(debug_assertions)]

use crate::support;

use overcoil_cli::Environment;
use serde_json::Value;
use support::cli;
use support::runtime::Fixture;

#[cfg(test)]
mod helpers {
    use super::*;

    pub fn local() -> Environment {
        Environment {
            client: Some("local".to_owned()),
            run_context: None,
        }
    }

    pub fn events(result: &serde_json::Map<String, Value>) -> Vec<String> {
        result["entries"]
            .as_array()
            .unwrap()
            .iter()
            .map(|entry| entry["event"].as_str().unwrap().to_owned())
            .collect()
    }
}

use helpers::*;

#[test]
fn log_reads_through_the_runtime_and_the_files_when_none_answers() {
    let mut fixture = Fixture::new();
    fixture.start();
    let host = fixture.host();

    let captured = cli(
        &[
            "--json",
            "log",
            "--event",
            "runtime_started",
            "--level=info",
        ],
        b"",
        &local(),
        &host,
    );
    assert_eq!(captured.code, 0, "{}", captured.stdout_text());
    let document = captured.document();
    assert_eq!(document.command, "log");
    let result = document.result.unwrap();
    assert_eq!(events(&result), ["runtime_started"]);
    assert_eq!(result["truncated"], false);
    assert_eq!(captured.stderr_text(), "");

    // Human mode writes one line per entry.
    let human = cli(&["log", "--lines", "1"], b"", &local(), &host);
    assert_eq!(human.code, 0, "{}", human.stderr_text());
    let text = human.stdout_text();
    assert_eq!(text.lines().count(), 1, "{text}");
    assert!(text.contains("\tinfo\truntime_started\t-\t"), "{text}");
    assert!(
        human.stderr_text().contains("older entries are left out"),
        "{}",
        human.stderr_text()
    );

    // With no runtime, the files of the folder the runtime wrote are read, and stderr says so.
    fixture.stop();
    let captured = cli(&["--json", "log"], b"", &local(), &host);
    assert_eq!(captured.code, 0, "{}", captured.stderr_text());
    let result = captured.document().result.unwrap();
    let found = events(&result);
    assert!(found.contains(&"runtime_started".to_owned()), "{found:?}");
    assert_eq!(found.last().map(String::as_str), Some("runtime_stopped"));
    let note = captured.stderr_text();
    assert!(note.contains("no runtime answered"), "{note}");
    assert!(
        note.contains(&fixture.support.join("logs").display().to_string()),
        "{note}"
    );
    // The same filters apply, and a count out of range is refused as the runtime refuses it.
    let filtered = cli(&["--json", "log", "--level", "error"], b"", &local(), &host);
    assert_eq!(
        filtered.document().result.unwrap()["entries"],
        serde_json::json!([])
    );
    let refused = cli(&["--json", "log", "--lines", "0"], b"", &local(), &host);
    assert_eq!(refused.code, 3, "{}", refused.stdout_text());
    assert_eq!(refused.document().error.unwrap().code, "invalid_params");
}

#[test]
fn log_refuses_an_option_its_operation_does_not_take() {
    let fixture = Fixture::new();
    let host = fixture.host();
    for (args, argument) in [
        (&["log", "--level", "debug"][..], "debug"),
        (&["log", "--event", "started"], "started"),
        (&["log", "--since", "yesterday"], "yesterday"),
        (&["log", "--lines", "many"], "many"),
        (&["log", "extra"], "extra"),
        (&["log", "--request-id", "r"], "--request-id"),
        (&["log", "--level", "info", "--level", "error"], "--level"),
    ] {
        let mut argv = vec!["--json"];
        argv.extend_from_slice(args);
        let captured = cli(&argv, b"", &local(), &host);
        assert_eq!(captured.code, 2, "{args:?}: {}", captured.stdout_text());
        let error = captured.document().error.unwrap();
        assert_eq!(error.code, "usage_error", "{args:?}");
        assert!(
            error.details["argument"]
                .as_str()
                .is_some_and(|written| written.contains(argument)),
            "{args:?}: {:?}",
            error.details
        );
    }
}
