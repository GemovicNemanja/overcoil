//! `run cancel`, `results`, `artifacts`, `history`, `root list`, `profile list`, `profile show` and `retention show` against a runtime in
//! this process, as the built-in `local` principal: each sends its one operation and writes the
//! result unchanged, exits 0 when the operation completed whatever the state it reports, and
//! exits with the registry's code when the runtime refuses.

#![cfg(debug_assertions)]

use crate::support;

use std::time::{Duration, Instant};

use overcoil_cli::{Environment, Host};
use overcoil_store::invocation::Scope;
use overcoil_store::policy::Policy;
use serde_json::{Value, json};
use support::runtime::Fixture;
use support::{Captured, base_command, cli, variant};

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

    /// Requests a run and returns its ID.
    pub fn request(host: &Host, command: &str) -> String {
        let captured = run(&["--json", "run", command], host);
        let document = captured.document();
        assert!(document.ok, "{document:?}");
        document.run_id.unwrap()
    }

    /// Polls `run status` until the run is terminal.
    pub fn wait_terminal(host: &Host, run_id: &str) {
        let started = Instant::now();
        loop {
            let document = run(&["--json", "run", "status", run_id], host).document();
            let state = document.state.clone().unwrap();
            if overcoil_cli::document::TERMINAL_STATES.contains(&state.as_str()) {
                return;
            }
            assert!(
                started.elapsed() < Duration::from_secs(20),
                "the run {run_id} never ended"
            );
            std::thread::sleep(Duration::from_millis(50));
        }
    }
}

use helpers::*;

#[test]
fn run_cancel_reports_what_the_runtime_did_and_exits_zero() {
    let mut fixture = Fixture::new();
    fixture.command(
        "base",
        &variant("0002", "done-command", "[\"/usr/bin/true\"]"),
        Some((Policy::AllowScoped, Some(Scope::AnyValid))),
    );
    fixture.command(
        "waits",
        &variant("0003", "confirm-command", "[\"/usr/bin/true\"]"),
        Some((Policy::Confirm, None)),
    );
    fixture.start();
    let host = fixture.host();

    // A run awaiting confirmation is before the dispatch boundary: it is cancelled there and
    // then, and a cancelled run still exits 0, because the cancel completed.
    let waiting = request(&host, "confirm-command");
    let cancelled = run(&["--json", "run", "cancel", &waiting], &host);
    let document = cancelled.document();
    assert_eq!(cancelled.code, 0, "{document:?}");
    assert!(document.ok);
    assert_eq!(document.command, "run cancel");
    assert_eq!(document.run_id.as_deref(), Some(waiting.as_str()));
    assert_eq!(document.state.as_deref(), Some("cancelled"));
    assert!(document.request_id.is_none() && document.deduplicated.is_none());
    assert!(document.next_step.is_none());
    let result = document.result.unwrap();
    assert_eq!(result["run_id"], waiting.as_str());
    assert_eq!(result["state"], "cancelled");
    assert_eq!(result["cancel"], "requested");
    assert_eq!(result["before_dispatch"], true);
    assert!(cancelled.stderr.is_empty());
    let status = run(&["--json", "run", "status", &waiting], &host).document();
    assert_eq!(status.state.as_deref(), Some("cancelled"));

    // Repeating the cancel reports it as already requested; cancelling a run that ended any
    // other way needs nothing. Both complete, so both exit 0.
    let again = run(&["--json", "run", "cancel", &waiting], &host);
    assert_eq!(again.code, 0);
    assert_eq!(
        again.document().result.unwrap()["cancel"],
        "already_requested"
    );
    let done = request(&host, "done-command");
    wait_terminal(&host, &done);
    let ended = run(&["--json", "run", "cancel", &done], &host);
    let document = ended.document();
    assert_eq!(ended.code, 0, "{document:?}");
    assert_eq!(document.state.as_deref(), Some("succeeded"));
    let result = document.result.unwrap();
    assert_eq!(result["cancel"], "not_needed");
    assert_eq!(result["before_dispatch"], Value::Null);

    // Human mode says what happened on stdout.
    let second = request(&host, "confirm-command");
    let human = run(&["run", "cancel", &second], &host);
    assert_eq!(human.code, 0, "{}", human.stderr_text());
    assert_eq!(
        human.stdout_text(),
        format!("{second}: cancellation requested; state cancelled\nno process started\n")
    );
    assert!(human.stderr.is_empty());
    let human = run(&["run", "cancel", &done], &host);
    assert_eq!(
        human.stdout_text(),
        format!("{done}: the run had already ended; state succeeded\n")
    );

    // An unknown run is the runtime's `run_not_found`, with its registry exit.
    let unknown = "run_01j8x3n1b3c5d7e9f1g3h5j7k9";
    let missing = run(&["--json", "run", "cancel", unknown], &host);
    let document = missing.document();
    let error = document.error.unwrap();
    assert_eq!(error.code, "run_not_found");
    assert_eq!(
        Some(missing.code),
        overcoil_cli::registry::exit_code("run_not_found")
    );
    assert_eq!(document.run_id.as_deref(), Some(unknown));
    let human = run(&["run", "cancel", unknown], &host);
    assert!(human.stdout.is_empty());
    assert!(human.stderr_text().contains("run_not_found"));
}

#[test]
fn history_lists_the_records_newest_first_and_pages() {
    let mut fixture = Fixture::new();
    fixture.command(
        "base",
        &base_command(),
        Some((Policy::AllowScoped, Some(Scope::AnyValid))),
    );
    fixture.command(
        "fail",
        &variant("0002", "fail-command", "[\"/usr/bin/false\"]"),
        Some((Policy::AllowScoped, Some(Scope::AnyValid))),
    );
    fixture.start();
    let host = fixture.host();

    let first = run(
        &["--json", "run", "base-command", "--param", "word=a"],
        &host,
    )
    .document()
    .run_id
    .unwrap();
    wait_terminal(&host, &first);
    let failed = request(&host, "fail-command");
    wait_terminal(&host, &failed);

    let listed = run(&["--json", "history"], &host);
    let document = listed.document();
    assert_eq!(listed.code, 0, "{document:?}");
    assert_eq!(document.command, "history");
    assert!(document.state.is_none() && document.run_id.is_none());
    let result = document.result.unwrap();
    let items = result["items"].as_array().unwrap();
    let runs: Vec<&str> = items
        .iter()
        .filter(|item| item["kind"] == "run")
        .map(|item| item["run_id"].as_str().unwrap())
        .collect();
    assert_eq!(runs, [failed.as_str(), first.as_str()], "newest first");
    let failure = &items[0];
    assert_eq!(failure["state"], "failed");
    assert!(
        failure["summary"]
            .as_str()
            .unwrap()
            .contains("fail-command"),
        "{failure}"
    );
    assert_eq!(result["next_cursor"], Value::Null);

    // `--command` and `--kind` filter; `--limit` and `--cursor` page through the same listing.
    let one = run(
        &[
            "--json",
            "history",
            "--command",
            "base-command",
            "--kind",
            "run",
        ],
        &host,
    );
    let items = one.document().result.unwrap()["items"].clone();
    assert_eq!(items.as_array().unwrap().len(), 1);
    assert_eq!(items[0]["run_id"], first.as_str());
    let page = run(
        &["--json", "history", "--kind", "run", "--limit", "1"],
        &host,
    )
    .document()
    .result
    .unwrap();
    assert_eq!(page["items"][0]["run_id"], failed.as_str());
    let cursor = page["next_cursor"].as_str().unwrap().to_owned();
    let next = run(
        &[
            "--json", "history", "--kind", "run", "--limit", "1", "--cursor", &cursor,
        ],
        &host,
    )
    .document()
    .result
    .unwrap();
    assert_eq!(next["items"][0]["run_id"], first.as_str());

    // Human mode: one line per entry on stdout, and the next page's cursor on stderr.
    let human = run(&["history", "--kind", "run", "--limit", "1"], &host);
    assert_eq!(human.code, 0, "{}", human.stderr_text());
    let text = human.stdout_text();
    assert_eq!(text.lines().count(), 1, "{text}");
    let fields: Vec<&str> = text.trim_end().split('\t').collect();
    // A run's state is what Overcoil saw and what the routine reports, apart.
    assert_eq!(fields[1..3], ["run", "Failed \u{b7} no report"], "{text}");
    assert!(
        human.stderr_text().contains(&format!("--cursor {cursor}")),
        "{}",
        human.stderr_text()
    );

    // The runtime's refusals keep their codes: a cursor it didn't issue, a page too large, a
    // command that doesn't exist.
    for (args, code) in [
        (
            &["--json", "history", "--cursor", "forged"][..],
            "invalid_cursor",
        ),
        (&["--json", "history", "--limit", "0"][..], "invalid_params"),
        (
            &["--json", "history", "--command", "no-such-command"][..],
            "command_not_found",
        ),
    ] {
        let refused = run(args, &host);
        let document = refused.document();
        assert_eq!(document.error.unwrap().code, code, "{args:?}");
        assert_eq!(
            Some(refused.code),
            overcoil_cli::registry::exit_code(code),
            "{args:?}"
        );
    }
}

/// `secret list` names slots and never a value, in both modes.
#[test]
fn secret_slots_are_listed_by_name_only() {
    let mut fixture = Fixture::new();
    fixture.command("base", &base_command(), None);
    fixture.set_secret("fake_listed_slot", "fake-cli-value-2f8c");
    fixture.start();
    let host = fixture.host();

    let listed = run(&["--json", "secret", "list"], &host);
    let document = listed.document();
    assert_eq!(listed.code, 0, "{document:?}");
    assert_eq!(document.command, "secret list");
    let result = document.result.unwrap();
    assert_eq!(result["items"][0]["slot"], "fake_listed_slot");
    assert_eq!(result["items"][0]["grants"], serde_json::json!([]));
    assert!(!listed.stdout_text().contains("fake-cli-value-2f8c"));

    let human = run(&["secret", "list"], &host);
    assert_eq!(human.code, 0, "{}", human.stderr_text());
    assert_eq!(
        human.stdout_text(),
        "fake_listed_slot\tcreated 2026-03-02T09:04:00Z\tgranted to none\n"
    );
}

/// `retention show` reads the global limits in force and a command's own, and changes nothing.
#[test]
fn retention_is_read_globally_and_for_a_command() {
    let mut fixture = Fixture::new();
    fixture.command("base", &base_command(), None);
    fixture.start();
    let host = fixture.host();

    let shown = run(
        &["--json", "retention", "show", "--command", "base-command"],
        &host,
    );
    let document = shown.document();
    assert_eq!(shown.code, 0, "{document:?}");
    assert_eq!(document.command, "retention show");
    let result = document.result.unwrap();
    assert_eq!(result["global"]["run_max_count"], 100_000);
    assert_eq!(result["global"]["artifact_budget_bytes"], 1_073_741_824_u64);
    assert_eq!(result["command"]["run_max_count"], Value::Null);
    assert_eq!(result["command"]["metadata_only"], false);
    let command_id = result["command"]["command_id"].as_str().unwrap().to_owned();

    let global = run(&["--json", "retention", "show"], &host);
    assert_eq!(global.document().result.unwrap()["command"], Value::Null);

    let human = run(&["retention", "show", "--command", "base-command"], &host);
    assert_eq!(human.code, 0, "{}", human.stderr_text());
    let text = human.stdout_text();
    assert!(
        text.starts_with("global\trun_max_age_ms\t2592000000\n"),
        "{text}"
    );
    assert!(
        text.contains(&format!("{command_id}\trun_max_count\tglobal\n")),
        "{text}"
    );
    assert!(
        text.ends_with(&format!("{command_id}\tmetadata_only\tno\n")),
        "{text}"
    );

    let unknown = run(
        &[
            "--json",
            "retention",
            "show",
            "--command",
            "no-such-command",
        ],
        &host,
    );
    assert_eq!(unknown.document().error.unwrap().code, "command_not_found");
    let usage = run(&["--json", "retention"], &host);
    assert_eq!(usage.document().error.unwrap().code, "usage_error");
}

#[test]
fn roots_and_profiles_are_read_without_changing_them() {
    let mut fixture = Fixture::new();
    fixture.command("base", &base_command(), None);
    fixture.start();
    let host = fixture.host();

    let roots = run(&["--json", "root", "list"], &host);
    let document = roots.document();
    assert_eq!(roots.code, 0, "{document:?}");
    assert_eq!(document.command, "root list");
    let result = document.result.unwrap();
    let root = &result["items"][0];
    assert_eq!(root["name"], "fixtures");
    assert_eq!(root["state"], "available");
    assert_eq!(
        root["path"],
        fixture.root.to_string_lossy().as_ref(),
        "{root}"
    );
    let human = run(&["root", "list"], &host);
    assert_eq!(human.code, 0);
    let access = if root["writable"] == true {
        "writable"
    } else {
        "read-only"
    };
    assert_eq!(
        human.stdout_text(),
        format!(
            "fixtures\tavailable\t{access}\t{}\n",
            fixture.root.to_string_lossy()
        )
    );

    let profiles = run(&["--json", "profile", "list"], &host);
    let document = profiles.document();
    assert_eq!(profiles.code, 0, "{document:?}");
    assert_eq!(document.command, "profile list");
    // The shipped presets are listed before any grant stores them.
    let items = document.result.unwrap()["items"].clone();
    let homebrew = items
        .as_array()
        .unwrap()
        .iter()
        .find(|item| item["name"] == "homebrew")
        .cloned();
    assert_eq!(
        homebrew,
        Some(
            json!({"name": "homebrew", "revision": 1, "preset": "homebrew", "stored": false, "used_by": 0})
        )
    );
    let human = run(&["profile", "list"], &host);
    assert_eq!(human.code, 0, "{}", human.stderr_text());
    assert!(
        human
            .stdout_text()
            .contains("homebrew\trevision 1\tpreset homebrew\tused by 0\tshipped, not stored\n"),
        "{}",
        human.stdout_text()
    );

    // A shipped preset no grant has stored is shown at the revision its first grant stores.
    let shown = run(&["--json", "profile", "show", "homebrew"], &host);
    let document = shown.document();
    assert_eq!(shown.code, 0, "{document:?}");
    assert_eq!(document.command, "profile show");
    let result = document.result.unwrap();
    assert_eq!(result["name"], "homebrew");
    assert_eq!(result["stored"], false);
    assert_eq!(result["preset"], "homebrew");
    assert_eq!(result["revision"], 1);
    let human = run(&["profile", "show", "homebrew"], &host);
    assert_eq!(human.code, 0, "{}", human.stderr_text());
    let text = human.stdout_text();
    assert!(
        text.starts_with("profile: homebrew\nrevision: 1\npreset: homebrew\n"),
        "{text}"
    );
    assert!(text.contains("used by: none"), "{text}");

    let missing = run(&["--json", "profile", "show", "no-such-profile"], &host);
    let document = missing.document();
    let error = document.error.unwrap();
    assert_eq!(error.code, "not_found");
    assert_eq!(
        Some(missing.code),
        overcoil_cli::registry::exit_code("not_found")
    );
}

/// `results` sends `result.get` and writes it unchanged in JSON mode; in human mode the process
/// outcome and the routine's report are on separate lines, the report labeled as the routine's.
/// A version 2 result carries its links as data, the one whose URL the form refuses removed with
/// its diagnostic.
#[test]
fn results_show_both_outcomes_apart() {
    let mut fixture = Fixture::new();
    fixture.command(
        "report",
        &variant(
            "0003",
            "report-command",
            &serde_json::json!([
                "/bin/sh",
                "-c",
                r#"printf '{"overcoil_result":2,"status":"incomplete","summary":"half done","links":[{"label":"Pull request 7","url":"https://code.example.com/pull/7"},{"label":"Plain","url":"http://code.example.com/"}]}' > "$OC_RESULT""#
            ])
            .to_string(),
        ),
        Some((Policy::AllowScoped, Some(Scope::AnyValid))),
    );
    fixture.start();
    let host = fixture.host();
    let run_id = request(&host, "report-command");
    wait_terminal(&host, &run_id);

    let captured = run(&["--json", "results", &run_id], &host);
    let document = captured.document();
    assert_eq!(captured.code, 0, "{document:?}");
    assert_eq!(document.command, "results");
    assert_eq!(document.run_id.as_deref(), Some(run_id.as_str()));
    assert_eq!(document.state.as_deref(), Some("succeeded"));
    let result = document.result.unwrap();
    assert_eq!(result["task_outcome"]["status"], "incomplete");
    assert_eq!(result["result"]["summary"], "half done");
    assert_eq!(
        result["result"]["links"],
        serde_json::json!([{"label": "Pull request 7", "url": "https://code.example.com/pull/7"}])
    );
    assert_eq!(result["result_diagnostics"][0]["code"], "link_url_invalid");
    assert_eq!(result["result_diagnostics"][0]["field"], "/links/1/url");

    let human = run(&["results", &run_id], &host);
    assert_eq!(human.code, 0);
    let text = human.stdout_text();
    assert!(
        text.contains("process (observed by Overcoil): exit code 0"),
        "{text}"
    );
    assert!(
        text.contains(
            "task (reported by the routine, not verified): incomplete (result file valid)"
        ),
        "{text}"
    );
    assert!(
        text.contains("summary (the routine's words): half done"),
        "{text}"
    );
    assert!(
        text.contains(
            "link (the routine's statement): https://code.example.com/pull/7 (Pull request 7)"
        ),
        "{text}"
    );
    assert!(!text.contains("http://"), "{text}");
    assert!(
        human
            .stderr_text()
            .contains("error link_url_invalid at /links/1/url"),
        "{}",
        human.stderr_text()
    );

    let unknown = run(
        &["--json", "results", "run_01j8x3n1b3c5d7e9f1g3h5j7kz"],
        &host,
    );
    assert_ne!(unknown.code, 0);
    assert_eq!(unknown.document().error.unwrap().code, "run_not_found");
}

/// `artifacts` lists a run's admitted files in JSON and human mode, and with a name and `--output`
/// writes the artifact's bytes, range after range, to a file it creates or to stdout; it never
/// overwrites a file, and leaves none behind when the read is refused.
#[test]
fn artifacts_list_and_write_what_the_run_left() {
    let mut fixture = Fixture::new();
    fixture.command(
        "leaver",
        &variant(
            "0004",
            "leaver",
            &serde_json::json!([
                "/bin/sh",
                "-c",
                r#"printf '# Error report\n' > "$OC_ARTIFACT_DIR/report.md"; dd if=/dev/zero of="$OC_ARTIFACT_DIR/big.bin" bs=1024 count=1536 2>/dev/null"#
            ])
            .to_string(),
        ),
        Some((Policy::AllowScoped, Some(Scope::AnyValid))),
    );
    fixture.start();
    let host = fixture.host();
    let run_id = request(&host, "leaver");
    wait_terminal(&host, &run_id);

    let listed = run(&["--json", "artifacts", &run_id], &host);
    let document = listed.document();
    assert_eq!(listed.code, 0, "{document:?}");
    assert_eq!(document.command, "artifacts");
    assert_eq!(document.run_id.as_deref(), Some(run_id.as_str()));
    let result = document.result.unwrap();
    let names: Vec<&str> = result["items"]
        .as_array()
        .unwrap()
        .iter()
        .map(|item| item["name"].as_str().unwrap())
        .collect();
    assert_eq!(names, ["big.bin", "report.md"]);
    let human = run(&["artifacts", &run_id, "--limit", "1"], &host);
    assert_eq!(human.code, 0);
    assert!(
        human
            .stdout_text()
            .starts_with("big.bin  1572864 bytes  -  kept until "),
        "{}",
        human.stdout_text()
    );
    assert!(
        String::from_utf8_lossy(&human.stderr).contains("more entries follow: --cursor "),
        "the next page is named"
    );

    let out = fixture.temp.path("report-copy.md");
    let written = run(
        &[
            "artifacts",
            &run_id,
            "report.md",
            "--output",
            out.to_str().unwrap(),
        ],
        &host,
    );
    assert_eq!(
        written.code,
        0,
        "{}",
        String::from_utf8_lossy(&written.stderr)
    );
    assert!(written.stdout.is_empty());
    assert_eq!(std::fs::read(&out).unwrap(), b"# Error report\n");
    assert_eq!(
        String::from_utf8_lossy(&written.stderr),
        "report.md: 15 bytes\n"
    );

    std::fs::write(&out, b"mine").unwrap();
    let refused = run(
        &[
            "--json",
            "artifacts",
            &run_id,
            "report.md",
            "--output",
            out.to_str().unwrap(),
        ],
        &host,
    );
    assert_eq!(refused.code, 2);
    assert_eq!(refused.document().error.unwrap().code, "usage_error");
    assert_eq!(std::fs::read(&out).unwrap(), b"mine", "never overwritten");

    let piped = run(&["artifacts", &run_id, "big.bin", "--output", "-"], &host);
    assert_eq!(piped.code, 0);
    assert_eq!(piped.stdout.len(), 1_572_864, "every range, in order");
    assert!(piped.stdout.iter().all(|byte| *byte == 0));

    let absent = fixture.temp.path("absent-copy");
    let missing = run(
        &[
            "--json",
            "artifacts",
            &run_id,
            "absent",
            "--output",
            absent.to_str().unwrap(),
        ],
        &host,
    );
    assert_eq!(missing.code, 4);
    assert_eq!(missing.document().error.unwrap().code, "not_found");
    assert!(!absent.exists(), "no file is left behind");
}
