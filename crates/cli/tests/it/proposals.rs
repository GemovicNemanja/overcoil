//! `new`, `edit`, `adopt` and `archive` against a runtime in this process, as the built-in `local`
//! principal: each writes a command file through the managed write path, reports it as a
//! proposal, replays on a repeated request ID, and exits with the registry's code when the
//! runtime refuses.

#![cfg(debug_assertions)]

use crate::support;

use std::fs;

use overcoil_cli::{Environment, Host};
use overcoil_format::{full_file_revision, remove_member};
use serde_json::json;
use support::runtime::Fixture;
use support::{Captured, base_command, cli};

/// The CLI as the built-in principal.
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

    /// The base command without its ID and with another name.
    pub fn without_id(name: &str) -> Vec<u8> {
        String::from_utf8(base_command())
            .unwrap()
            .replace("id: \"4b3a2c1d-0e9f-4a8b-9c7d-6e5f4a3b2c1d\"\n", "")
            .replace("name: base-command", &format!("name: {name}"))
            .into_bytes()
    }
}

use helpers::*;

#[test]
fn new_edit_and_adopt_write_proposals() {
    let mut fixture = Fixture::new();
    fixture.command("base", &base_command(), None);
    fs::write(fixture.root.join("legacy.md"), without_id("legacy")).unwrap();
    fixture.start();
    let host = fixture.host();

    // `new` from stdin, in JSON mode.
    let proposal = without_id("fresh");
    let created = run(
        &[
            "--json",
            "new",
            "--root",
            "fixtures",
            "--path",
            "team/fresh.md",
            "--file",
            "-",
            "--request-id",
            "n-1",
        ],
        &proposal,
        &host,
    );
    let document = created.document();
    assert_eq!(created.code, 0, "{document:?}");
    assert_eq!(document.command, "new");
    assert_eq!(document.request_id.as_deref(), Some("n-1"));
    assert_eq!(document.deduplicated, Some(false));
    let result = document.result.unwrap();
    assert_eq!(result["command"]["review_state"], "proposed");
    let id = result["command"]["id"].as_str().unwrap().to_owned();
    let on_disk = fs::read(fixture.root.join("team").join("fresh.md")).unwrap();
    assert_eq!(remove_member(&on_disk, "id").unwrap(), proposal);
    assert_eq!(
        result["command"]["full_file_revision"],
        json!(full_file_revision(&on_disk))
    );

    // The same request ID replays the write.
    let replayed = run(
        &[
            "--json",
            "new",
            "--root",
            "fixtures",
            "--path",
            "team/fresh.md",
            "--file",
            "-",
            "--request-id",
            "n-1",
        ],
        &proposal,
        &host,
    );
    let document = replayed.document();
    assert_eq!(replayed.code, 0);
    assert_eq!(document.deduplicated, Some(true));
    assert_eq!(document.result.unwrap()["command"]["id"], json!(id));

    // `edit` from a file, in human mode: the result on stdout, the reminder on stderr.
    let edited = String::from_utf8(on_disk.clone())
        .unwrap()
        .replace("title: Base command", "title: Fresh");
    let file = fixture.temp.write("edited.md", edited.as_bytes());
    let revision = full_file_revision(&on_disk);
    let human = run(
        &[
            "edit",
            &id,
            "--file",
            file.to_str().unwrap(),
            "--expect-revision",
            &revision,
        ],
        b"",
        &host,
    );
    assert_eq!(human.code, 0, "{}", human.stderr_text());
    assert!(human.stdout_text().contains("fixtures/fresh"));
    assert!(
        human
            .stdout_text()
            .contains(&format!("previous revision: {revision}"))
    );
    assert!(human.stdout_text().contains("review state: proposed"));
    assert!(human.stderr_text().contains("approves it in the app"));
    assert_eq!(
        fs::read(fixture.root.join("team").join("fresh.md")).unwrap(),
        edited.as_bytes()
    );

    // `edit --edits` reads the edits as JSON, here from stdin, and changes only that text.
    let by_edits = run(
        &[
            "--json",
            "edit",
            &id,
            "--edits",
            "-",
            "--expect-revision",
            &full_file_revision(edited.as_bytes()),
        ],
        br#"[{"old": "title: Fresh", "new": "title: Fresher"}]"#,
        &host,
    );
    assert_eq!(by_edits.code, 0, "{}", by_edits.stderr_text());
    let edited = edited.replace("title: Fresh", "title: Fresher");
    assert_eq!(
        fs::read(fixture.root.join("team").join("fresh.md")).unwrap(),
        edited.as_bytes()
    );
    let not_json = run(
        &[
            "--json",
            "edit",
            &id,
            "--edits",
            "-",
            "--expect-revision",
            &full_file_revision(edited.as_bytes()),
        ],
        b"[{",
        &host,
    );
    assert_eq!(not_json.document().error.unwrap().code, "usage_error");

    // A stale revision is `revision_conflict`, exit 5, and nothing is written.
    let stale = run(
        &[
            "--json",
            "edit",
            &id,
            "--file",
            file.to_str().unwrap(),
            "--expect-revision",
            &revision,
        ],
        b"",
        &host,
    );
    let document = stale.document();
    assert_eq!(stale.code, 5);
    let error = document.error.unwrap();
    assert_eq!(error.code, "revision_conflict");
    assert_eq!(
        error.details["current_revision"],
        json!(full_file_revision(edited.as_bytes()))
    );

    // Invalid content is `validation_failed`, exit 9, with the diagnostics.
    let invalid = run(
        &[
            "--json", "new", "--root", "fixtures", "--path", "bad.md", "--file", "-",
        ],
        b"---\novercoil: 1\n---\n",
        &host,
    );
    let document = invalid.document();
    assert_eq!(invalid.code, 9);
    let error = document.error.unwrap();
    assert_eq!(error.code, "validation_failed");
    assert!(!error.diagnostics.is_empty());
    assert!(!fixture.root.join("bad.md").exists());
    let human = run(
        &[
            "new", "--root", "fixtures", "--path", "bad.md", "--file", "-",
        ],
        b"---\novercoil: 1\n---\n",
        &host,
    );
    assert_eq!(human.code, 9);
    assert!(human.stdout.is_empty());
    assert!(
        human
            .stderr_text()
            .contains("request:1:1: error field_missing:"),
        "{}",
        human.stderr_text()
    );

    // `adopt` gives the file its ID.
    let legacy = without_id("legacy");
    let adopted = run(
        &[
            "--json",
            "adopt",
            "fixtures/legacy.md",
            "--expect-revision",
            &full_file_revision(&legacy),
        ],
        b"",
        &host,
    );
    let document = adopted.document();
    assert_eq!(adopted.code, 0, "{document:?}");
    assert_eq!(document.command, "adopt");
    let result = document.result.unwrap();
    assert_eq!(result["command"]["name"], "legacy");
    let on_disk = fs::read(fixture.root.join("legacy.md")).unwrap();
    assert_eq!(remove_member(&on_disk, "id").unwrap(), legacy);
    let again = run(
        &[
            "--json",
            "adopt",
            "fixtures/legacy.md",
            "--expect-revision",
            &full_file_revision(&on_disk),
        ],
        b"",
        &host,
    );
    assert_eq!(again.code, 5);
    assert_eq!(again.document().error.unwrap().details["reason"], "has_id");

    // `archive` takes the adopted proposal out of its folder; the base command, which this
    // client never wrote, stays.
    let adopted_id = result["command"]["id"].as_str().unwrap().to_owned();
    let archived = run(
        &[
            "archive",
            &adopted_id,
            "--expect-revision",
            &full_file_revision(&on_disk),
        ],
        b"",
        &host,
    );
    assert_eq!(archived.code, 0, "{}", archived.stderr_text());
    assert!(!fixture.root.join("legacy.md").exists());
    assert!(
        archived
            .stderr_text()
            .contains("The person can restore it in the app.")
    );
    let foreign = run(
        &[
            "--json",
            "archive",
            "base-command",
            "--expect-revision",
            &full_file_revision(&base_command()),
        ],
        b"",
        &host,
    );
    assert_eq!(foreign.code, 6);
    let error = foreign.document().error.unwrap();
    assert_eq!(error.code, "not_archivable");
    assert_eq!(error.details["reason"], "not_owner");
    assert!(fixture.root.join("base.md").exists());

    // A file that can't be read is a usage error before anything is sent.
    let unreadable = run(
        &[
            "--json",
            "edit",
            &id,
            "--file",
            "/nonexistent/overcoil-proposal.md",
            "--expect-revision",
            &revision,
        ],
        b"",
        &host,
    );
    assert_eq!(unreadable.code, 2);
    assert_eq!(unreadable.document().error.unwrap().code, "usage_error");
}
