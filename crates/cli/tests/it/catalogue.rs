//! `list` and `show` against a runtime in this process, as the built-in `local` principal, and
//! the `--state` routing of `list`, walked over the catalogue-state and review-state enums of
//! `spec/protocol/operations.schema.json`.

use crate::support;

use std::ffi::OsString;

use overcoil_cli::args::{self, Command, ListArgs};
use overcoil_fixtures::{pointer, spec_json};
use overcoil_protocol::ops::{CatalogueState, ReviewState};

#[cfg(test)]
mod helpers {
    use super::*;

    pub fn parse_list(words: &[&str]) -> Result<ListArgs, args::Usage> {
        let mut argv = vec![OsString::from("list")];
        argv.extend(words.iter().map(OsString::from));
        args::parse(&argv).map(|invocation| match invocation.command {
            Command::List(list) => list,
            other => panic!("list parses as list, not {other:?}"),
        })
    }

    pub fn schema_enum(name: &str) -> Vec<String> {
        let schema = spec_json("protocol/operations.schema.json").unwrap();
        pointer(&schema, &format!("/$defs/{name}/enum"))
            .unwrap()
            .as_array()
            .unwrap()
            .iter()
            .map(|value| value.as_str().unwrap().to_owned())
            .collect()
    }
}

use helpers::*;

#[test]
fn each_state_lands_in_the_filter_whose_values_include_it() {
    let catalogue = schema_enum("catalogue_state");
    let review = schema_enum("review_state");
    assert!(
        catalogue.iter().all(|state| !review.contains(state)),
        "no value names both a catalogue state and a review state, so routing is unambiguous"
    );
    for state in &catalogue {
        let list = parse_list(&["--state", state]).unwrap();
        assert_eq!(
            list.catalogue_states
                .iter()
                .map(|s| s.as_str())
                .collect::<Vec<_>>(),
            [state.as_str()]
        );
        assert!(list.review_states.is_empty(), "{state}");
    }
    for state in &review {
        let list = parse_list(&["--state", state]).unwrap();
        assert_eq!(
            list.review_states
                .iter()
                .map(|s| s.as_str())
                .collect::<Vec<_>>(),
            [state.as_str()]
        );
        assert!(list.catalogue_states.is_empty(), "{state}");
    }

    // Both filters at once, each value sent once, in the order given.
    let list = parse_list(&[
        "--state",
        "needs_review",
        "--state=invalid",
        "--state",
        "needs_review",
        "--state",
        "valid",
        "--tag",
        "ops",
        "--tag",
        "ops",
        "--tag",
        "reports",
        "--root",
        "personal",
        "--query",
        "weekly report",
        "--limit",
        "5",
        "--cursor",
        "c1",
    ])
    .unwrap();
    assert_eq!(
        list,
        ListArgs {
            root: Some("personal".to_owned()),
            catalogue_states: vec![CatalogueState::Invalid, CatalogueState::Valid],
            review_states: vec![ReviewState::NeedsReview],
            tags: vec!["ops".to_owned(), "reports".to_owned()],
            query: Some("weekly report".to_owned()),
            archived: false,
            limit: Some(5),
            cursor: Some("c1".to_owned()),
        }
    );
}

#[test]
fn list_and_show_refuse_what_they_do_not_take() {
    let cases: &[(&[&str], Option<&str>)] = &[
        // A value in neither enum, including a near miss in case or spelling.
        (&["list", "--state", "Valid"], Some("Valid")),
        (&["list", "--state", "needs-review"], Some("needs-review")),
        (&["list", "--state", ""], Some("")),
        (&["list", "extra"], Some("extra")),
        (&["list", "--root", "a", "--root", "b"], Some("--root")),
        (&["list", "--query", "a", "--query", "b"], Some("--query")),
        (&["list", "--limit", "-1"], Some("-1")),
        (&["list", "--limit", "many"], Some("many")),
        (&["list", "--source"], Some("--source")),
        (&["list", "--request-id", "r"], Some("--request-id")),
        (&["show"], None),
        (&["show", "a", "b"], Some("b")),
        (&["show", "a", "--state", "valid"], Some("--state")),
        (&["show", "a", "--source=yes"], Some("--source=yes")),
        (&["show", "a", "--request-id", "r"], Some("--request-id")),
    ];
    for (words, argument) in cases {
        let argv: Vec<OsString> = words.iter().map(OsString::from).collect();
        let error = args::parse(&argv).unwrap_err();
        assert_eq!(error.argument.as_deref(), *argument, "{words:?}: {error:?}");
    }
    let Command::Show(show) = args::parse(&[
        OsString::from("show"),
        OsString::from("fixtures/base"),
        OsString::from("--revisions"),
    ])
    .unwrap()
    .command
    else {
        panic!("show parses as show");
    };
    assert_eq!(
        (show.command.as_str(), show.source, show.revisions),
        ("fixtures/base", false, true)
    );
}

#[test]
fn an_unknown_state_is_a_usage_error_before_anything_is_sent() {
    // No runtime is reachable here, so an answer other than `usage_error` would show that the
    // CLI tried to connect.
    let captured = support::cli(
        &["--json", "list", "--state", "stale"],
        b"",
        &overcoil_cli::Environment::default(),
        &support::no_host(),
    );
    let document = captured.document();
    assert_eq!(document.command, "list");
    let error = document.error.unwrap();
    assert_eq!(error.code, "usage_error");
    assert_eq!(error.details["argument"], "stale");
    assert!(
        error.message.contains("needs_review") && error.message.contains("identity_conflict"),
        "the message lists both filters' values: {}",
        error.message
    );
    assert_eq!(
        Some(captured.code),
        overcoil_cli::registry::exit_code("usage_error")
    );
}

#[cfg(debug_assertions)]
#[cfg(test)]
mod against_the_runtime {
    use overcoil_cli::{Environment, Host};
    use overcoil_protocol::cli_output::ShowResult;
    use overcoil_store::invocation::Scope;
    use overcoil_store::policy::Policy;
    use serde_json::Value;

    use super::support::runtime::Fixture;
    use super::support::{Captured, base_command, cli, variant};

    fn run(args: &[&str], host: &Host) -> Captured {
        let local = Environment {
            client: Some("local".to_owned()),
            run_context: None,
        };
        cli(args, b"", &local, host)
    }

    /// The `root/name` of every item a `list` document carries, in order, or `root/path` for a
    /// file whose name couldn't be read.
    fn names(captured: &Captured) -> Vec<String> {
        let document = captured.document();
        assert!(document.ok, "{document:?}");
        document.result.unwrap()["items"]
            .as_array()
            .unwrap()
            .iter()
            .map(|item| match item["name"].as_str() {
                Some(name) => format!("{}/{name}", item["root"].as_str().unwrap()),
                None => format!(
                    "{}/{}",
                    item["source"]["root"].as_str().unwrap(),
                    item["source"]["path"].as_str().unwrap()
                ),
            })
            .collect()
    }

    /// The bytes of a command file that names a parameter it doesn't declare.
    fn broken() -> Vec<u8> {
        variant(
            "0003",
            "broken",
            "[\"/usr/bin/printf\", {\"param\": \"nope\"}]",
        )
    }

    /// An approved command, a tagged proposal and an invalid file.
    fn fixture() -> Fixture {
        let mut fixture = Fixture::new();
        fixture.command(
            "base",
            &base_command(),
            Some((Policy::AllowScoped, Some(Scope::AnyValid))),
        );
        let tagged = String::from_utf8(variant("0002", "weekly-report", "[\"/usr/bin/true\"]"))
            .unwrap()
            .replace("risk: low\n", "tags: [reports]\nrisk: low\n")
            .replace("title: Base command", "title: Weekly report");
        fixture.command("weekly", tagged.as_bytes(), None);
        fixture.command("broken", &broken(), None);
        fixture.start();
        fixture
    }

    #[test]
    fn list_filters_by_state_tag_query_and_root_and_pages() {
        let fixture = fixture();
        let host = fixture.host();

        let all = run(&["--json", "list"], &host);
        assert_eq!(all.code, 0);
        assert_eq!(
            names(&all),
            [
                "fixtures/base-command",
                "fixtures/weekly-report",
                "fixtures/broken.md"
            ]
        );
        let document = all.document();
        assert_eq!(document.command, "list");
        assert!(document.state.is_none() && document.run_id.is_none());
        assert!(document.request_id.is_none() && document.deduplicated.is_none());

        // A catalogue state, a review state, and both together: an entry matches every filter.
        assert_eq!(
            names(&run(&["--json", "list", "--state", "invalid"], &host)),
            ["fixtures/broken.md"]
        );
        assert_eq!(
            names(&run(&["--json", "list", "--state", "approved"], &host)),
            ["fixtures/base-command"]
        );
        assert_eq!(
            names(&run(
                &["--json", "list", "--state", "valid", "--state", "proposed"],
                &host
            )),
            ["fixtures/weekly-report"]
        );
        assert_eq!(
            names(&run(
                &[
                    "--json", "list", "--state", "invalid", "--state", "approved"
                ],
                &host
            )),
            Vec::<String>::new()
        );
        assert_eq!(
            names(&run(&["--json", "list", "--tag", "reports"], &host)),
            ["fixtures/weekly-report"]
        );
        assert_eq!(
            names(&run(&["--json", "list", "--query", "WEEKLY"], &host)),
            ["fixtures/weekly-report"]
        );
        assert_eq!(
            names(&run(&["--json", "list", "--root", "elsewhere"], &host)),
            Vec::<String>::new()
        );

        // Paging: the cursor the first page gives reads the next.
        let first = run(&["--json", "list", "--limit", "2"], &host).document();
        let result = first.result.unwrap();
        assert_eq!(result["items"].as_array().unwrap().len(), 2);
        let cursor = result["next_cursor"].as_str().unwrap().to_owned();
        let second = run(
            &["--json", "list", "--limit", "2", "--cursor", &cursor],
            &host,
        );
        assert_eq!(names(&second), ["fixtures/broken.md"]);
        assert_eq!(
            second.document().result.unwrap()["next_cursor"],
            Value::Null
        );
        let refused = run(&["--json", "list", "--cursor", "nonsense"], &host);
        assert_eq!(refused.document().error.unwrap().code, "invalid_cursor");
        assert_eq!(
            Some(refused.code),
            overcoil_cli::registry::exit_code("invalid_cursor")
        );

        // Human mode: one line per entry on stdout, the next cursor on stderr.
        let human = run(&["list", "--limit", "2"], &host);
        assert_eq!(human.code, 0, "{}", human.stderr_text());
        assert_eq!(
            human.stdout_text(),
            "fixtures/base-command\tvalid\tapproved\tBase command\n\
             fixtures/weekly-report\tvalid\tproposed\tWeekly report\n"
        );
        assert_eq!(
            human.stderr_text(),
            format!("more entries follow: --cursor {cursor}\n")
        );
    }

    #[test]
    fn show_combines_the_command_its_source_and_its_revisions() {
        let fixture = fixture();
        let host = fixture.host();

        // Without options: the command, and nulls for what wasn't asked.
        let bare = run(&["--json", "show", "base-command"], &host);
        assert_eq!(bare.code, 0, "{}", bare.stdout_text());
        let document = bare.document();
        assert_eq!(document.command, "show");
        let result = document.result.unwrap();
        let shown: ShowResult = serde_json::from_value(Value::Object(result.clone())).unwrap();
        assert!(shown.source.is_none() && shown.revisions.is_none());
        assert_eq!(result["source"], Value::Null);
        assert_eq!(result["revisions"], Value::Null);
        assert_eq!(result["command"]["name"], "base-command");
        assert_eq!(result["command"]["review_state"], "approved");
        assert_eq!(result["command"]["authored"]["params"][0]["name"], "word");

        // Both: the file's bytes and the revisions Overcoil observed.
        let full = run(
            &[
                "--json",
                "show",
                "fixtures/base-command",
                "--source",
                "--revisions",
            ],
            &host,
        );
        assert_eq!(full.code, 0, "{}", full.stdout_text());
        let result = full.document().result.unwrap();
        let shown: ShowResult = serde_json::from_value(Value::Object(result.clone())).unwrap();
        let source = shown.source.unwrap();
        assert_eq!(source.content.as_bytes(), base_command().as_slice());
        assert_eq!(
            Some(&source.full_file_revision),
            shown.command.core.full_file_revision.as_ref()
        );
        let revisions = shown.revisions.unwrap();
        assert_eq!(revisions.items.len(), 1);
        assert_eq!(
            revisions.items[0].full_file_revision,
            source.full_file_revision
        );
        assert_eq!(result["revisions"]["items"][0]["origin"], "external_edit");

        // One without the other.
        let result = run(&["--json", "show", "weekly-report", "--revisions"], &host)
            .document()
            .result
            .unwrap();
        assert_eq!(result["source"], Value::Null);
        assert_eq!(result["revisions"]["items"].as_array().unwrap().len(), 1);

        // An invalid file declares no ID and no name: its path shows it, source and all.
        let invalid = run(
            &[
                "--json",
                "show",
                "fixtures/broken.md",
                "--source",
                "--revisions",
            ],
            &host,
        );
        assert_eq!(invalid.code, 0, "{}", invalid.stdout_text());
        let result = invalid.document().result.unwrap();
        let shown: ShowResult = serde_json::from_value(Value::Object(result.clone())).unwrap();
        assert_eq!(shown.command.core.id, None);
        assert_eq!(result["command"]["catalogue_state"], "invalid");
        let invalid_source = shown.source.unwrap();
        assert_eq!(invalid_source.command_id, None);
        assert_eq!(invalid_source.content.as_bytes(), broken().as_slice());
        assert!(shown.revisions.unwrap().items.is_empty());
        let labelled = run(&["show", "fixtures/broken.md"], &host);
        assert_eq!(labelled.code, 0, "{}", labelled.stderr_text());
        assert!(
            labelled
                .stdout_text()
                .contains("command: fixtures/broken.md\n"),
            "{}",
            labelled.stdout_text()
        );

        // A command nobody wrote: the runtime's `command_not_found`, whatever else was asked.
        let missing = run(&["--json", "show", "nothing-here", "--source"], &host);
        let document = missing.document();
        assert_eq!(document.command, "show");
        assert_eq!(document.error.unwrap().code, "command_not_found");
        assert_eq!(
            Some(missing.code),
            overcoil_cli::registry::exit_code("command_not_found")
        );

        // Human mode: the command's members, the file's bytes, one line per revision.
        let human = run(&["show", "base-command", "--source", "--revisions"], &host);
        assert_eq!(human.code, 0, "{}", human.stderr_text());
        let text = human.stdout_text();
        let revision = source.full_file_revision.as_str();
        for expected in [
            "command: fixtures/base-command\n",
            "title: Base command\n",
            "catalogue state: valid\n",
            "review state: approved\n",
            "inputs: word (text)\n",
            &format!("source at revision {revision}:\n"),
            "Prints one word.\n",
            "revisions:\n",
            &format!("\texternal_edit\t{revision}\tapproved\n"),
        ] {
            assert!(text.contains(expected), "{expected:?} in {text}");
        }
        assert!(human.stderr.is_empty(), "{}", human.stderr_text());
    }
}
