//! The catalogue over the real socket: `command.list` with invalid, unsupported, missing and
//! unavailable entries kept visible, `command.show` with the examples revision,
//! `command.source` current and at an observed revision, `command.revisions`, `root.list`,
//! pagination, what a restart records after files are edited, moved, removed or the root
//! goes away, files named by their path, an invalid one included, and version 2 files listed
//! and described with their identity, a flow, a work command and a service, each revision with
//! its executable digest.

#![cfg(debug_assertions)]

use crate::support;

use std::fs;

use overcoil_store::invocation::Scope;
use overcoil_store::policy::Policy;
use serde_json::{Value, json};
use support::{Client, NOW_MS, Temp, base_command, start_runtime, variant};

/// Helpers that unwrap, which clippy allows in a test module and not at the top level of an
/// integration test file.
#[cfg(test)]
mod helpers {
    use serde_json::{Map, Value};

    /// Each listed entry's name, path and state.
    pub fn names(listing: &Map<String, Value>) -> Vec<(Option<String>, String, String)> {
        listing["items"]
            .as_array()
            .unwrap()
            .iter()
            .map(|item| {
                (
                    item["name"].as_str().map(str::to_owned),
                    item["source"]["path"].as_str().unwrap().to_owned(),
                    item["catalogue_state"].as_str().unwrap().to_owned(),
                )
            })
            .collect()
    }
}

use helpers::names;

#[tokio::test]
async fn the_catalogue_is_served_persisted_and_reconciled_across_restarts() {
    let temp = Temp::new();
    let base = temp.write_command("base", &base_command());
    temp.write_command(
        "gone",
        &String::from_utf8(variant("0002", "gone", "[\"/usr/bin/true\"]"))
            .unwrap()
            .replacen("risk: low\n", "risk: low\ntags: [nightly-Sweep]\n", 1)
            .into_bytes(),
    );
    temp.write_command("broken", b"not a command\n");
    temp.write_command(
        "old",
        &String::from_utf8(base_command())
            .unwrap()
            .replace("overcoil: 1", "overcoil: 3")
            .into_bytes(),
    );
    let case = temp.root.join("base.examples").join("case");
    fs::create_dir_all(&case).unwrap();
    fs::write(case.join("example.json"), b"{}").unwrap();
    {
        let mut store = temp.open_store();
        temp.register_root(&mut store);
        temp.admit(
            &mut store,
            "base.md",
            &base,
            Policy::AllowScoped,
            Some(Scope::AnyValid),
        );
    }
    let running = start_runtime(&temp).await;
    let mut client = Client::connect(&running.protocol_socket()).await;
    let authenticated = client.authenticate(&temp.credential()).await;
    let operations = authenticated.result.unwrap()["operations"].clone();
    for op in ["command.source", "command.revisions", "root.list"] {
        assert!(
            operations.as_array().unwrap().iter().any(|o| o == op),
            "{op} is served"
        );
    }

    // Every entry is listed, problems included, in root, name then path order.
    let listing = client
        .call("command.list", json!({}), None)
        .await
        .result
        .unwrap();
    assert_eq!(
        names(&listing),
        [
            (
                Some("base-command".to_owned()),
                "base.md".to_owned(),
                "valid".to_owned()
            ),
            (
                Some("gone".to_owned()),
                "gone.md".to_owned(),
                "valid".to_owned()
            ),
            (None, "broken.md".to_owned(), "invalid".to_owned()),
            (None, "old.md".to_owned(), "unsupported_version".to_owned()),
        ]
    );
    let broken = &listing["items"][2];
    assert_eq!(broken["id"], Value::Null);
    assert_eq!(broken["authored"], Value::Null);
    assert_eq!(broken["review_state"], Value::Null);
    assert!(broken["full_file_revision"].is_string());
    let filtered = client
        .call(
            "command.list",
            json!({"catalogue_states": ["invalid", "unsupported_version"]}),
            None,
        )
        .await
        .result
        .unwrap();
    assert_eq!(filtered["items"].as_array().unwrap().len(), 2);
    // `query` finds a command by one of its tags too, ignoring case.
    let tagged = client
        .call("command.list", json!({"query": "SWEEP"}), None)
        .await
        .result
        .unwrap();
    assert_eq!(
        names(&tagged),
        [(
            Some("gone".to_owned()),
            "gone.md".to_owned(),
            "valid".to_owned()
        )]
    );

    // Pages follow their cursors, and a cursor belongs to the listing that gave it.
    let first = client
        .call("command.list", json!({"page": {"limit": 3}}), None)
        .await
        .result
        .unwrap();
    assert_eq!(first["items"].as_array().unwrap().len(), 3);
    let cursor = first["next_cursor"].as_str().unwrap().to_owned();
    let second = client
        .call(
            "command.list",
            json!({"page": {"limit": 3, "cursor": cursor}}),
            None,
        )
        .await
        .result
        .unwrap();
    assert_eq!(second["items"][0]["source"]["path"], "old.md");
    assert_eq!(second["next_cursor"], Value::Null);
    let elsewhere = client
        .call(
            "command.list",
            json!({"query": "base", "page": {"cursor": cursor}}),
            None,
        )
        .await;
    assert_eq!(elsewhere.error.unwrap().code, "invalid_cursor");
    let too_many = client
        .call("root.list", json!({"page": {"limit": 201}}), None)
        .await;
    assert_eq!(
        too_many.error.unwrap().field.as_deref(),
        Some("/params/page/limit")
    );

    // The examples folder next to the file has a revision; the others have none.
    let shown = client
        .call("command.show", json!({"command": "base-command"}), None)
        .await
        .result
        .unwrap();
    let examples = shown["examples_revision"].as_str().unwrap();
    assert_eq!(examples.len(), 64);
    let plain = client
        .call("command.show", json!({"command": "gone"}), None)
        .await
        .result
        .unwrap();
    assert_eq!(plain["examples_revision"], Value::Null);

    // The current source is the file as it is now, even after an edit the runtime did not see.
    let source = client
        .call("command.source", json!({"command": "base-command"}), None)
        .await
        .result
        .unwrap();
    assert_eq!(source["encoding"], "utf8");
    assert_eq!(source["content"].as_str().unwrap().as_bytes(), base);
    assert_eq!(source["size"], base.len());
    assert_eq!(
        source["source"],
        json!({"root": "fixtures", "path": "base.md"})
    );
    let revision = source["full_file_revision"].as_str().unwrap().to_owned();
    assert_eq!(shown["full_file_revision"], revision);
    let edited = String::from_utf8(base.clone())
        .unwrap()
        .replace("Prints one word.", "Prints one word, edited.");
    fs::write(temp.root.join("base.md"), &edited).unwrap();
    let current = client
        .call("command.source", json!({"command": "base-command"}), None)
        .await
        .result
        .unwrap();
    assert_eq!(current["content"], edited);
    assert_ne!(current["full_file_revision"], revision);

    // An observed revision comes from the store; one never observed does not exist.
    let observed = client
        .call(
            "command.source",
            json!({"command": "base-command", "revision": revision}),
            None,
        )
        .await
        .result
        .unwrap();
    assert_eq!(observed["content"].as_str().unwrap().as_bytes(), base);
    let unknown = client
        .call(
            "command.source",
            json!({"command": "base-command", "revision": "0".repeat(64)}),
            None,
        )
        .await;
    let unknown = unknown.error.unwrap();
    assert_eq!(unknown.code, "not_found");
    assert_eq!(unknown.details["resource"], "revision");

    let revisions = client
        .call(
            "command.revisions",
            json!({"command": "base-command"}),
            None,
        )
        .await
        .result
        .unwrap();
    assert_eq!(
        revisions["items"],
        json!([{
            "full_file_revision": revision,
            "observed_at": revisions["items"][0]["observed_at"],
            "origin": "external_edit",
            "principal_id": null,
            "executable_digest": shown["executable_digest"],
            "approved": true,
            "approved_at": overcoil_store::instant::to_time(NOW_MS),
            "source_retained": true
        }])
    );
    assert!(revisions["items"][0]["observed_at"].is_string());

    let roots = client
        .call("root.list", json!({}), None)
        .await
        .result
        .unwrap();
    // The debug build's built-in principal is enrolled with every registered root writable.
    assert_eq!(
        roots["items"],
        json!([{
            "root_id": temp.root_id,
            "name": "fixtures",
            "path": temp.root.to_string_lossy(),
            "state": "available",
            "registered_at": roots["items"][0]["registered_at"],
            "writable": true
        }])
    );
    assert!(roots["items"][0]["registered_at"].is_string());
    running.stop().await;

    // Files move, change and disappear between runs; the next start records each.
    fs::create_dir_all(temp.root.join("nested")).unwrap();
    fs::rename(temp.root.join("base.md"), temp.root.join("nested/base.md")).unwrap();
    fs::remove_file(temp.root.join("gone.md")).unwrap();
    let running = start_runtime(&temp).await;
    let mut client = Client::connect(&running.protocol_socket()).await;
    client.authenticate(&temp.credential()).await;
    let listing = client
        .call("command.list", json!({}), None)
        .await
        .result
        .unwrap();
    assert_eq!(
        names(&listing),
        [
            (
                Some("base-command".to_owned()),
                "nested/base.md".to_owned(),
                "valid".to_owned()
            ),
            (
                Some("gone".to_owned()),
                "gone.md".to_owned(),
                "missing".to_owned()
            ),
            (None, "broken.md".to_owned(), "invalid".to_owned()),
            (None, "old.md".to_owned(), "unsupported_version".to_owned()),
        ]
    );
    let missing = &listing["items"][1];
    assert_eq!(
        missing["authored"],
        json!({"title": "Base command", "risk": "low"})
    );
    assert_eq!(missing["review_state"], "proposed");
    // The prose edit before the restart changed the file, not what the admission covers.
    let shown = client
        .call("command.show", json!({"command": "base-command"}), None)
        .await
        .result
        .unwrap();
    assert_eq!(shown["review_state"], "approved");
    assert_eq!(
        shown["changed_since_review"],
        json!({"behavior": false, "prose": true})
    );
    let revisions = client
        .call(
            "command.revisions",
            json!({"command": "base-command"}),
            None,
        )
        .await
        .result
        .unwrap();
    let items = revisions["items"].as_array().unwrap();
    assert_eq!(items.len(), 2);
    assert_eq!(
        items[0]["full_file_revision"],
        current["full_file_revision"]
    );
    assert_eq!(items[0]["approved"], false);
    assert_eq!(items[1]["full_file_revision"], revision);
    assert_eq!(items[1]["approved"], true);

    // A missing command cannot be read or run, and says why.
    let unavailable = client
        .call("command.source", json!({"command": "gone"}), None)
        .await;
    let unavailable = unavailable.error.unwrap();
    assert_eq!(unavailable.code, "command_unavailable");
    assert_eq!(unavailable.details["reason"], "missing");
    // Its availability is checked before its inputs, which it has no declarations for.
    client.refuses_unavailable("gone", "missing", "g").await;
    running.stop().await;

    // The whole root goes away: nothing is dropped, and every entry says it is unavailable.
    fs::remove_dir_all(&temp.root).unwrap();
    let running = start_runtime(&temp).await;
    let mut client = Client::connect(&running.protocol_socket()).await;
    client.authenticate(&temp.credential()).await;
    let roots = client
        .call("root.list", json!({}), None)
        .await
        .result
        .unwrap();
    assert_eq!(roots["items"][0]["state"], "unavailable");
    let listing = client
        .call("command.list", json!({}), None)
        .await
        .result
        .unwrap();
    assert_eq!(listing["items"].as_array().unwrap().len(), 4);
    assert!(
        listing["items"]
            .as_array()
            .unwrap()
            .iter()
            .all(|item| item["catalogue_state"] == "unavailable")
    );
    let offline = client
        .call("command.source", json!({"command": "base-command"}), None)
        .await;
    let offline = offline.error.unwrap();
    assert_eq!(offline.code, "command_unavailable");
    assert_eq!(offline.details["reason"], "missing");
    client
        .refuses_unavailable("base-command", "missing", "root-gone")
        .await;
    // The observed bytes are still served from the store.
    let observed = client
        .call(
            "command.source",
            json!({"command": "base-command", "revision": revision}),
            None,
        )
        .await;
    assert!(observed.ok, "{:?}", observed.error);
    running.stop().await;
}

#[tokio::test]
async fn two_files_with_one_id_conflict_until_one_goes_and_a_name_in_two_roots_is_ambiguous() {
    let temp = Temp::new();
    temp.write_command("base", &base_command());
    fs::write(temp.root.join("copy.md"), base_command()).unwrap();
    {
        let mut store = temp.open_store();
        temp.register_root(&mut store);
    }
    let running = start_runtime(&temp).await;
    let mut client = Client::connect(&running.protocol_socket()).await;
    client.authenticate(&temp.credential()).await;
    let listing = client
        .call("command.list", json!({}), None)
        .await
        .result
        .unwrap();
    assert!(
        listing["items"]
            .as_array()
            .unwrap()
            .iter()
            .all(|item| item["catalogue_state"] == "identity_conflict")
    );
    // A name and either file's path resolve to every file that claims the identity.
    for reference in ["base-command", "fixtures/base.md", "fixtures/copy.md"] {
        let source = client
            .call("command.source", json!({"command": reference}), None)
            .await;
        let error = source.error.unwrap();
        assert_eq!(error.code, "identity_conflict", "{reference}");
        assert_eq!(error.details["sources"].as_array().unwrap().len(), 2);
    }
    running.stop().await;

    fs::remove_file(temp.root.join("copy.md")).unwrap();
    let running = start_runtime(&temp).await;
    let mut client = Client::connect(&running.protocol_socket()).await;
    client.authenticate(&temp.credential()).await;
    let listing = client
        .call("command.list", json!({}), None)
        .await
        .result
        .unwrap();
    assert_eq!(
        names(&listing),
        [(
            Some("base-command".to_owned()),
            "base.md".to_owned(),
            "valid".to_owned()
        )]
    );
    running.stop().await;
}

#[tokio::test]
async fn a_file_over_the_size_limit_is_shown_spanning_to_the_end_of_the_whole_file() {
    let temp = Temp::new();
    let mut long = base_command();
    long.resize(overcoil_format::MAX_FILE_SIZE + 10, b'x');
    long.extend_from_slice("\nline two \u{e9}\n\u{e9}t\u{e9}".as_bytes());
    temp.write_command("long", &long);
    {
        let mut store = temp.open_store();
        temp.register_root(&mut store);
    }
    let running = start_runtime(&temp).await;
    let mut client = Client::connect(&running.protocol_socket()).await;
    client.authenticate(&temp.credential()).await;

    let shown = client
        .call("command.show", json!({"command": "fixtures/long.md"}), None)
        .await
        .result
        .unwrap();
    assert_eq!(shown["catalogue_state"], "invalid");
    let [diagnostic] = shown["diagnostics"].as_array().unwrap().as_slice() else {
        panic!("{:?}", shown["diagnostics"]);
    };
    assert_eq!(diagnostic["code"], "file_too_large");
    let span = &diagnostic["spans"][0];
    let lines = long[..overcoil_format::MAX_FILE_SIZE]
        .iter()
        .filter(|byte| **byte == b'\n')
        .count() as u64;
    let column = String::from_utf8_lossy(
        &long[long[..overcoil_format::MAX_FILE_SIZE]
            .iter()
            .rposition(|byte| *byte == b'\n')
            .unwrap()
            + 1..overcoil_format::MAX_FILE_SIZE],
    )
    .chars()
    .count() as u64;
    assert_eq!(
        span["start"],
        json!({"line": lines + 1, "column": column + 1, "offset": overcoil_format::MAX_FILE_SIZE}),
        "the span starts at the limit"
    );
    // Two more lines after the limit, the last one three scalar values long.
    assert_eq!(
        span["end"],
        json!({"line": lines + 3, "column": 4, "offset": long.len()}),
        "and ends where the whole file ends, not where the bytes held end"
    );
    running.stop().await;
}

#[tokio::test]
async fn a_path_names_a_file_even_when_it_declares_no_id() {
    let temp = Temp::new();
    temp.write_command("base", &base_command());
    temp.write_command("broken", b"not a command\n");
    {
        let mut store = temp.open_store();
        temp.register_root(&mut store);
    }
    let running = start_runtime(&temp).await;
    let mut client = Client::connect(&running.protocol_socket()).await;
    client.authenticate(&temp.credential()).await;

    // An invalid file has no ID and no name; its path shows it with its diagnostics.
    let shown = client
        .call(
            "command.show",
            json!({"command": "fixtures/broken.md"}),
            None,
        )
        .await
        .result
        .unwrap();
    assert_eq!(shown["id"], Value::Null);
    assert_eq!(shown["name"], Value::Null);
    assert_eq!(shown["catalogue_state"], "invalid");
    assert_eq!(
        shown["source"],
        json!({"root": "fixtures", "path": "broken.md"})
    );
    assert!(!shown["diagnostics"].as_array().unwrap().is_empty());
    let source = client
        .call(
            "command.source",
            json!({"command": "fixtures/broken.md"}),
            None,
        )
        .await
        .result
        .unwrap();
    assert_eq!(source["command_id"], Value::Null);
    assert_eq!(source["content"], "not a command\n");
    assert_eq!(source["full_file_revision"], shown["full_file_revision"]);
    // Nothing is retained or recorded under a file without an ID.
    let revision = client
        .call(
            "command.source",
            json!({"command": "fixtures/broken.md", "revision": shown["full_file_revision"]}),
            None,
        )
        .await
        .error
        .unwrap();
    assert_eq!(revision.code, "not_found");
    assert_eq!(revision.details["resource"], "revision");
    let revisions = client
        .call(
            "command.revisions",
            json!({"command": "fixtures/broken.md"}),
            None,
        )
        .await
        .result
        .unwrap();
    assert_eq!(revisions["items"], json!([]));
    let history = client
        .call(
            "history.list",
            json!({"command": "fixtures/broken.md"}),
            None,
        )
        .await
        .result
        .unwrap();
    assert_eq!(history["items"], json!([]));

    // An operation that acts on an identity finds none, and records nothing.
    let inputs =
        json!({"command": "fixtures/broken.md", "inputs": {}, "expected_schema_digest": null});
    let preview = client.call("run.preview", inputs.clone(), None).await;
    assert_eq!(preview.error.unwrap().code, "command_not_found");
    let request = client.call("run.request", inputs, Some("path-1")).await;
    assert_eq!(request.error.unwrap().code, "command_not_found");
    let history = client
        .call("history.list", json!({}), None)
        .await
        .result
        .unwrap();
    assert_eq!(history["items"], json!([]));

    // A valid file's path names the same command as its name; the name's form is not a path.
    let by_name = client
        .call("command.show", json!({"command": "base-command"}), None)
        .await
        .result
        .unwrap();
    let by_path = client
        .call("command.show", json!({"command": "fixtures/base.md"}), None)
        .await
        .result
        .unwrap();
    assert_eq!(by_path, by_name);
    for reference in ["fixtures/base", "fixtures/nothing.md", "other/base.md"] {
        let missing = client
            .call("command.show", json!({"command": reference}), None)
            .await
            .error
            .unwrap();
        assert_eq!(missing.code, "command_not_found", "{reference}");
        assert_eq!(missing.details["reference"], reference);
    }
    running.stop().await;
}

/// A valid version 2 file is a command with its identity: `command.list` lists a flow, a work
/// command and a service `valid` with their IDs, the service alone kept out of a Raycast
/// export, and `command.show` describes each as its file
/// declares it, a flow with no working directory, environment or exit codes, its deadline as its
/// timeout and the composition's diagnostics, and a work command with its `json` parameter and
/// what `check` finds in its script. `run.preview` previews the work command, its approval
/// forecast to fail, and no flow, and refuses the service as `run.request` and `verify.request`
/// do, recording nothing. `run.request` finds the flow and the work
/// command by ID, path and name, and records each request, refused at its own gates: the work
/// command's with `not_approved`, since nobody approved it, and the flow's with
/// `command_invalid`, since it names commands no file holds. A case of either is read as a
/// version 2 case, and either with none has nothing to verify.
#[tokio::test]
async fn a_version_2_file_is_listed_with_its_identity_and_requested_at_its_gates() {
    let manifest = overcoil_fixtures::Manifest::load("format", "valid-2").unwrap();
    let temp = Temp::new();
    temp.write_command("flow", &manifest.file("files/flow-tidy.md").unwrap());
    temp.write_command("typed", &manifest.file("files/typed-command.md").unwrap());
    temp.write_command("serve", &manifest.file("files/service-command.md").unwrap());
    {
        let mut store = temp.open_store();
        temp.register_root(&mut store);
    }
    let running = start_runtime(&temp).await;
    let mut client = Client::connect(&running.protocol_socket()).await;
    client.authenticate(&temp.credential()).await;
    let flow_id = "7f3a2e4c-9d5b-4a1c-8e8f-3b4c5d6e7f80";
    let typed_id = "5d1e0c2a-7b3f-4e9a-8c6d-1f2e3a4b5c6d";
    let service_id = "6e2f1d3b-8c4a-4fab-9d7e-2a3b4c5d6e7f";
    let listing = client
        .call("command.list", json!({}), None)
        .await
        .result
        .unwrap();
    // Each needs approval: the flow and the service always do, and this runtime, which can start
    // no run disclaimed, starts none of the work command without one.
    let listed: Vec<(Value, Value, Value, Value)> = listing["items"]
        .as_array()
        .unwrap()
        .iter()
        .map(|item| {
            (
                item["id"].clone(),
                item["catalogue_state"].clone(),
                item["raycast_refusal"]["reason"].clone(),
                item["needs_approval"].clone(),
            )
        })
        .collect();
    assert_eq!(
        listed,
        [
            (json!(typed_id), json!("valid"), Value::Null, json!(true)),
            (
                json!(service_id),
                json!("valid"),
                json!("service"),
                json!(true)
            ),
            (json!(flow_id), json!("valid"), Value::Null, json!(true)),
        ]
    );

    let flow = client
        .call("command.show", json!({"command": "fixtures/flow.md"}), None)
        .await
        .result
        .unwrap();
    assert_eq!(flow["id"], flow_id);
    assert_eq!(flow["review_state"], "proposed");
    assert_eq!(flow["authored"]["runner"], "flow");
    assert_eq!(flow["authored"]["cwd"], Value::Null);
    assert_eq!(flow["authored"]["timeout_seconds"], 3600);
    for empty in ["profiles", "env", "success_exit_codes"] {
        assert_eq!(flow["authored"][empty], json!([]), "{empty}");
    }
    assert_eq!(flow["authored"]["params"][0]["name"], "folder");
    let codes: Vec<&str> = flow["diagnostics"]
        .as_array()
        .unwrap()
        .iter()
        .map(|diagnostic| diagnostic["code"].as_str().unwrap())
        .collect();
    assert!(
        codes.contains(&"child_unresolved"),
        "the composition's diagnostics are the flow's: {codes:?}"
    );
    assert_eq!(flow["advisories"], json!([]));

    let typed = client
        .call("command.show", json!({"command": "list-old-files"}), None)
        .await
        .result
        .unwrap();
    assert_eq!(typed["id"], typed_id);
    assert_eq!(typed["authored"]["runner"], "bash");
    assert_eq!(
        typed["authored"]["cwd"],
        json!({"workspace": "home", "path": "."})
    );
    let kinds = &typed["authored"]["params"][2];
    assert_eq!(kinds["type"], "json");
    assert_eq!(
        kinds["schema"]["items"]["enum"],
        json!(["log", "tmp", "cache"])
    );
    assert_eq!(typed["authored"]["success_exit_codes"], json!([0]));
    assert_eq!(typed["schema_digest"].as_str().unwrap().len(), 64);

    // A service is never asked for, and nothing is recorded for it.
    let asked = json!({"command": "static-preview", "inputs": {}, "expected_schema_digest": null});
    for (op, params, request_id) in [
        ("run.preview", asked.clone(), None),
        ("run.request", asked, Some("service")),
        (
            "verify.request",
            json!({"command": service_id, "cases": [], "expected_revision": null}),
            Some("service-verify"),
        ),
    ] {
        let error = client.call(op, params, request_id).await.error.unwrap();
        assert_eq!(error.code, "invalid_params", "{op}");
        assert_eq!(error.details["reason"], "service_only", "{op}");
        assert_eq!(error.field.as_deref(), Some("/params/command"), "{op}");
    }

    let folder = temp.root.to_string_lossy().into_owned();
    let mut refused = Vec::new();
    for (index, command) in [
        "fixtures/flow.md",
        "fixtures/typed.md",
        "tidy-folder",
        "fixtures/list-old-files",
        flow_id,
        typed_id,
    ]
    .into_iter()
    .enumerate()
    {
        let work =
            command.contains("typed") || command.contains("list-old-files") || command == typed_id;
        // A work command is previewed, its approval forecast to fail; a flow is previewed with
        // its valid definition forecast to fail, as its request is refused.
        let inputs = json!({
            "command": command,
            "inputs": {"folder": if work { "/tmp" } else { folder.as_str() }},
            "expected_schema_digest": null
        });
        let preview = client
            .call("run.preview", inputs, None)
            .await
            .result
            .unwrap_or_else(|| panic!("{command}"));
        if work {
            assert_eq!(preview["command"]["id"], typed_id, "{command}");
            assert_eq!(preview["gates"][2]["code"], "not_approved", "{command}");
        } else {
            assert_eq!(preview["command"]["id"], flow_id, "{command}");
            assert_eq!(preview["gates"][0]["code"], "command_invalid", "{command}");
            assert_eq!(preview["invocation_fingerprint"], Value::Null, "{command}");
        }
        let inputs = json!({
            "command": command,
            "inputs": {"folder": if work { "/tmp" } else { folder.as_str() }},
            "expected_schema_digest": null
        });
        let request = client
            .call("run.request", inputs, Some(&format!("version-2-{index}")))
            .await;
        let error = request.error.unwrap();
        if work {
            assert_eq!(error.code, "not_approved", "{command}");
            assert_eq!(error.details["reason"], "never_approved");
        } else {
            assert_eq!(error.code, "command_invalid", "{command}");
        }
        refused.push(error.details["run_id"].as_str().unwrap().to_owned());
    }
    // A case of a flow or a work command is read as a version 2 case, and one with none has
    // nothing to verify.
    for (index, (op, params, code)) in [
        (
            "example.put",
            json!({"command": flow_id, "case": "first", "files": [
                {"path": "example.json", "encoding": "utf8",
                 "content": json!({"overcoil_example": 2, "inputs": {}, "expect": {}}).to_string()},
            ], "expected_examples_revision": null}),
            "validation_failed",
        ),
        (
            "verify.request",
            json!({"command": flow_id, "cases": [], "expected_revision": null}),
            "not_found",
        ),
        (
            "example.put",
            json!({"command": typed_id, "case": "first", "files": [
                {"path": "example.json", "encoding": "utf8",
                 "content": json!({"overcoil_example": 2, "inputs": {}, "expect": {}}).to_string()},
            ], "expected_examples_revision": null}),
            "validation_failed",
        ),
        (
            "verify.request",
            json!({"command": typed_id, "cases": [], "expected_revision": null}),
            "not_found",
        ),
    ]
    .into_iter()
    .enumerate()
    {
        let error = client
            .call(op, params, Some(&format!("{op}-case-{index}")))
            .await
            .error
            .unwrap();
        assert_eq!(error.code, code, "{op}");
    }
    for command in [flow_id, typed_id] {
        let examples = client
            .call("example.list", json!({"command": command}), None)
            .await
            .result
            .unwrap();
        assert_eq!(examples["cases"], json!([]), "{command}");
    }
    let history = client
        .call("history.list", json!({}), None)
        .await
        .result
        .unwrap();
    let mut listed: Vec<String> = history["items"]
        .as_array()
        .unwrap()
        .iter()
        .map(|item| item["run_id"].as_str().unwrap_or_default().to_owned())
        .collect();
    listed.sort();
    refused.sort();
    assert_eq!(listed, refused);
    running.stop().await;
}

/// `command.revisions` gives a version 2 revision the executable digest of its own version's
/// canonical form, as `command.show` gives the current one: a work command, a flow and a
/// service alike. After a behavior edit the work command's approved revision keeps the digest
/// its approval covers beside the new revision's, which is what a comparison of the two reads.
#[tokio::test]
async fn a_version_2_revision_carries_its_executable_digest() {
    let manifest = overcoil_fixtures::Manifest::load("format", "valid-2").unwrap();
    let temp = Temp::new();
    let typed = temp.write_command("typed", &manifest.file("files/typed-command.md").unwrap());
    let flow = temp.write_command("flow", &manifest.file("files/flow-tidy.md").unwrap());
    let serve = temp.write_command("serve", &manifest.file("files/service-command.md").unwrap());
    {
        let mut store = temp.open_store();
        temp.register_root(&mut store);
        temp.admit(
            &mut store,
            "typed.md",
            &typed,
            Policy::AllowScoped,
            Some(Scope::AnyValid),
        );
    }
    let digest = |bytes: &[u8]| {
        overcoil_format::parse_document(bytes)
            .document
            .unwrap()
            .executable_digest()
    };
    let running = start_runtime(&temp).await;
    let mut client = Client::connect(&running.protocol_socket()).await;
    client.authenticate(&temp.credential()).await;
    for (path, bytes, approved) in [
        ("fixtures/typed.md", &typed, true),
        ("fixtures/flow.md", &flow, false),
        ("fixtures/serve.md", &serve, false),
    ] {
        let shown = client
            .call("command.show", json!({"command": path}), None)
            .await
            .result
            .unwrap();
        assert_eq!(shown["executable_digest"], digest(bytes), "{path}");
        let revisions = client
            .call("command.revisions", json!({"command": path}), None)
            .await
            .result
            .unwrap();
        let items = revisions["items"].as_array().unwrap();
        assert_eq!(items.len(), 1, "{path}");
        assert_eq!(
            items[0]["full_file_revision"], shown["full_file_revision"],
            "{path}"
        );
        assert_eq!(
            items[0]["executable_digest"], shown["executable_digest"],
            "{path}"
        );
        assert_eq!(items[0]["approved"], approved, "{path}");
    }
    running.stop().await;

    // A covered member changes, so the new revision has a digest of its own.
    let edited = temp.write_command(
        "typed",
        &String::from_utf8(typed.clone())
            .unwrap()
            .replace("timeout_seconds: 300", "timeout_seconds: 600")
            .into_bytes(),
    );
    assert_ne!(digest(&edited), digest(&typed));
    let running = start_runtime(&temp).await;
    let mut client = Client::connect(&running.protocol_socket()).await;
    client.authenticate(&temp.credential()).await;
    let revisions = client
        .call(
            "command.revisions",
            json!({"command": "fixtures/typed.md"}),
            None,
        )
        .await
        .result
        .unwrap();
    // Each revision by its full-file revision, so the check leaves the order to the listing's
    // own tests.
    let listed: std::collections::BTreeMap<String, (Value, Value)> = revisions["items"]
        .as_array()
        .unwrap()
        .iter()
        .map(|item| {
            (
                item["full_file_revision"].as_str().unwrap().to_owned(),
                (item["executable_digest"].clone(), item["approved"].clone()),
            )
        })
        .collect();
    assert_eq!(
        listed,
        std::collections::BTreeMap::from([
            (
                overcoil_format::full_file_revision(&edited),
                (json!(digest(&edited)), json!(false))
            ),
            (
                overcoil_format::full_file_revision(&typed),
                (json!(digest(&typed)), json!(true))
            ),
        ])
    );
    running.stop().await;
}

/// `command.graph` of a flow with a fan-out scope, a service, a clean-up step and a detached
/// step: every step, service and scope in written order with the scope around it, each child
/// once by ID with the role its steps give it, resolved only when a valid file claims it, the
/// places the block reads a step's or a service's run, and the scratch folder shared by every
/// call step and service but the detached one. A path to an invalid file, which declares no ID,
/// names no command.
#[tokio::test]
async fn a_flows_graph_names_its_steps_children_and_reads() {
    let manifest = overcoil_fixtures::Manifest::load("format", "valid-2").unwrap();
    let temp = Temp::new();
    temp.write_command("site", &manifest.file("files/flow-scope.md").unwrap());
    temp.write_command("serve", &manifest.file("files/service-command.md").unwrap());
    temp.write_command(
        "broken",
        b"---\novercoil: 2\nname: broken\n---\n\n## Run\n\n```flow\nsteps: []\n```\n",
    );
    {
        let mut store = temp.open_store();
        temp.register_root(&mut store);
    }
    let running = start_runtime(&temp).await;
    let mut client = Client::connect(&running.protocol_socket()).await;
    client.authenticate(&temp.credential()).await;
    let graph = client
        .call(
            "command.graph",
            json!({"command": "fixtures/site.md"}),
            None,
        )
        .await
        .result
        .unwrap();
    let steps: Vec<Value> = graph["steps"]
        .as_array()
        .unwrap()
        .iter()
        .map(|step| {
            json!([
                step["step"],
                step["kind"],
                step["scope"],
                step["follows"],
                step["always"],
                step["detached"]
            ])
        })
        .collect();
    assert_eq!(
        steps,
        [
            json!(["build", "call", null, [], false, false]),
            json!(["per_site", "scope", null, ["build"], false, false]),
            json!(["server", "service", "per_site", [], false, false]),
            json!(["check", "call", "per_site", [], false, false]),
            json!(["summarize", "call", "per_site", ["check"], true, false]),
            json!(["wait_publish", "call", null, ["per_site"], false, false]),
            json!(["notify", "call", null, ["per_site"], false, true]),
        ]
    );
    assert_eq!(graph["steps"][1]["child"], Value::Null);
    let children: Vec<Value> = graph["children"]
        .as_array()
        .unwrap()
        .iter()
        .map(|child| {
            json!([
                child["kind"],
                child["resolved"],
                child["name"],
                child["pin"]
            ])
        })
        .collect();
    assert_eq!(
        children,
        [
            json!(["command", false, null, null]),
            json!(["command", false, null, null]),
            json!(["service", true, "static-preview", null]),
            json!(["command", false, null, null]),
            json!(["command", false, null, null]),
            json!(["command", false, null, null]),
        ]
    );
    let edges: Vec<Value> = graph["edges"]
        .as_array()
        .unwrap()
        .iter()
        .map(|edge| json!([edge["from"], edge["to"], edge["via"], edge["field"]]))
        .collect();
    assert_eq!(
        edges,
        [
            json!(["server", "check", "binding", "/steps/1/steps/0/inputs/port"]),
            json!([
                "check",
                "summarize",
                "binding",
                "/steps/1/steps/1/inputs/results"
            ]),
            json!(["summarize", "notify", "for_each", "/steps/3/for_each/over"]),
            json!(["summarize", null, "output", "/outputs/reports"]),
        ]
    );
    assert_eq!(
        graph["scratch"],
        json!(["build", "server", "check", "summarize", "wait_publish"])
    );
    // A path that names a file with no ID names no command's identity.
    let invalid = client
        .call(
            "command.graph",
            json!({"command": "fixtures/broken.md"}),
            None,
        )
        .await
        .error
        .unwrap();
    assert_eq!(invalid.code, "command_not_found");
    running.stop().await;
}
