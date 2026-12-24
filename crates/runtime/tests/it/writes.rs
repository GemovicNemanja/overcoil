//! Managed writes over the real socket: `proposal.create`, `proposal.update` and
//! `proposal.adopt` against the protocol examples, deduplication, every refusal the operations
//! list, the `ARCHITECTURE.md` §10.2 invariants about files (stale writes conflict; symlink and root
//! escapes, partial saves and disappearing roots fail clearly), that a write never approves
//! anything, and the crash points `spec/storage/crash-points.json` lists for the `write`
//! transaction. Every root is a disposable temporary directory.

#![cfg(debug_assertions)]

use crate::support;

use std::fs;
use std::os::unix::fs::{PermissionsExt, symlink};
use std::sync::Mutex;

use overcoil_catalogue::{Root, is_command_id, scan};
use overcoil_fixtures::spec_json;
use overcoil_format::{full_file_revision, remove_member};
use overcoil_protocol::envelope::Diagnostic;
use overcoil_runtime::clock::{Clock, SystemClock};
use overcoil_runtime::digests::sha256_hex;
use overcoil_runtime::writes::{self, Expect, Plan, Point, Refusal, Target};
use overcoil_store::catalogue::{CatalogueRow, NewRevision, RevisionOrigin};
use overcoil_store::invocation::Scope;
use overcoil_store::policy::Policy;
use overcoil_store::runs::Request as Submission;
use overcoil_store::writes::WriteRecord;
use serde_json::{Value, json};
use support::{Client, Temp, base_command, start_runtime};

/// Helpers that unwrap, which clippy allows in a test module and not at the top level of an
/// integration test file.
#[cfg(test)]
mod helpers {
    use overcoil_fixtures::Manifest;
    use overcoil_protocol::envelope::{Diagnostic, ProtocolError, Response};
    use serde_json::{Map, Value};

    pub fn members(value: &Value) -> Vec<String> {
        let mut names: Vec<String> = value.as_object().unwrap().keys().cloned().collect();
        names.sort();
        names
    }

    /// A protocol example's request parameters and expected response.
    pub fn example(name: &str) -> (Map<String, Value>, Value) {
        let manifest = Manifest::load("protocol", "examples").unwrap();
        let case = manifest
            .cases
            .iter()
            .find(|case| case.name == name)
            .unwrap();
        let params = case.input().unwrap()["json"]["params"]
            .as_object()
            .unwrap()
            .clone();
        (params, case.expected().unwrap()["response"].clone())
    }

    pub fn ok(response: Response) -> Map<String, Value> {
        assert!(response.ok, "{:?}", response.error);
        response.result.unwrap()
    }

    pub fn refused(response: Response) -> ProtocolError {
        assert!(!response.ok, "{:?}", response.result);
        response.error.unwrap()
    }

    /// The base command without its `id` line and with another name: a file adoption gives an
    /// ID to.
    pub fn without_id(name: &str) -> Vec<u8> {
        String::from_utf8(super::base_command())
            .unwrap()
            .replace("id: \"4b3a2c1d-0e9f-4a8b-9c7d-6e5f4a3b2c1d\"\n", "")
            .replace("name: base-command", &format!("name: {name}"))
            .into_bytes()
    }

    /// A version 2 work command named `name`, with no `id`, taking an integer `port`.
    pub fn work_2(name: &str) -> String {
        format!(
            "---\novercoil: 2\nname: {name}\ntitle: A work command\nrisk: low\ncwd: /tmp\n\
             timeout_seconds: 30\nparams:\n  - name: port\n    type: integer\n    default: 0\n\
             ---\n\n# A work command\n\nReads a port.\n\n## Run\n\n\
             ```argv\n[\"/bin/echo\", {{\"param\": \"port\"}}]\n```\n"
        )
    }

    /// A version 2 service named `name`, with no `id`, reporting a port when it is ready.
    pub fn service_2(name: &str) -> String {
        format!(
            "---\novercoil: 2\nname: {name}\ntitle: A service\nrisk: low\ncwd: /tmp\n\
             lifetime: service\ntimeout_seconds: 60\nready_timeout_seconds: 30\nready:\n  \
             type: object\n  required: [port]\n  properties:\n    port: \
             {{type: integer, minimum: 5181, maximum: 5190}}\n---\n\n# A service\n\n\
             Serves a port.\n\n## Run\n\n```argv\n[\"/bin/sh\", \"-c\", \"true\"]\n```\n"
        )
    }

    /// A version 2 flow named `name`, with no `id`, whose `flow` block is `block`.
    pub fn flow_2(name: &str, block: &str) -> String {
        format!(
            "---\novercoil: 2\nname: {name}\ntitle: A flow\nrisk: low\ntimeout_seconds: 600\n\
             ---\n\n# A flow\n\nRuns its steps.\n\n## Run\n\n```flow\n{block}```\n"
        )
    }

    /// A flow block whose scope starts the service `service` and runs the work command `work`
    /// with the port it reports, the work step's name hint `hint`.
    pub fn scoped(service: &str, work: &str, hint: &str) -> String {
        format!(
            "steps:\n  - id: site\n    services:\n      - id: server\n        command: \
             {{id: \"{service}\"}}\n    steps:\n      - id: use\n        command: \
             {{id: \"{work}\", name: {hint}}}\n        inputs: {{port: {{service: server, \
             ready: /port}}}}\n"
        )
    }

    /// A diagnostic's code, field and the content its first span covers.
    pub fn covering(diagnostic: &Diagnostic, content: &str) -> (String, String, String) {
        let span = &diagnostic.spans[0];
        (
            diagnostic.code.clone(),
            diagnostic.field.clone().unwrap_or_default(),
            content[span.start.offset as usize..span.end.offset as usize].to_owned(),
        )
    }
}

use helpers::{
    covering, example, flow_2, members, ok, refused, scoped, service_2, without_id, work_2,
};

#[tokio::test]
async fn the_proposal_operations_write_command_files() {
    let temp = Temp::new();
    temp.write_command("notes", &without_id("notes"));
    temp.write_command("broken", b"---\novercoil: 1\nname: broken\n---\n");
    {
        let mut store = temp.open_store();
        temp.register_root(&mut store);
    }
    let running = start_runtime(&temp).await;
    let mut client = Client::connect(&running.protocol_socket()).await;
    let credential = temp.credential();
    let authenticated = ok(client.authenticate(&credential).await);
    for op in ["proposal.create", "proposal.update", "proposal.adopt"] {
        assert!(
            authenticated["operations"]
                .as_array()
                .unwrap()
                .iter()
                .any(|o| o == op),
            "{op} is served"
        );
    }

    // proposal.create, from the protocol example.
    let (mut params, expected) = example("proposal-create");
    params.insert("root".to_owned(), json!("fixtures"));
    let content = params["content"].as_str().unwrap().to_owned();
    let response = client
        .call(
            "proposal.create",
            Value::Object(params.clone()),
            Some("c-1"),
        )
        .await;
    assert_eq!(response.deduplicated, Some(false));
    assert_eq!(response.request_id.as_deref(), Some("c-1"));
    let created = ok(response);
    let example_result = &expected["result"];
    assert_eq!(
        members(&Value::Object(created.clone())),
        members(example_result)
    );
    assert_eq!(
        members(&created["command"]),
        members(&example_result["command"])
    );
    let command = &created["command"];
    let id = command["id"].as_str().unwrap().to_owned();
    assert!(is_command_id(&id));
    assert_eq!(command["root"], "fixtures");
    assert_eq!(command["name"], "log-report");
    assert_eq!(
        command["source"],
        json!({"root": "fixtures", "path": "reports/log-report.md"})
    );
    assert_eq!(command["review_state"], "proposed");
    assert_eq!(created["diagnostics"], json!([]));
    // The file holds the content with the generated ID inserted and nothing else changed.
    let on_disk = fs::read(temp.root.join("reports").join("log-report.md")).unwrap();
    assert_eq!(command["full_file_revision"], full_file_revision(&on_disk));
    assert_eq!(remove_member(&on_disk, "id").unwrap(), content.as_bytes());
    assert!(String::from_utf8_lossy(&on_disk).contains(&id));
    let revision = command["full_file_revision"].as_str().unwrap().to_owned();
    let created_bytes = on_disk.clone();
    let revisions = ok(client
        .call("command.revisions", json!({"command": id}), None)
        .await);
    assert_eq!(
        revisions["items"],
        json!([{
            "full_file_revision": revision,
            "observed_at": revisions["items"][0]["observed_at"],
            "origin": "managed_write",
            "principal_id": credential.principal_id,
            "executable_digest": revisions["items"][0]["executable_digest"],
            "approved": false,
            "approved_at": null,
            "source_retained": true
        }])
    );
    let shown = ok(client
        .call(
            "command.show",
            json!({"command": "fixtures/log-report"}),
            None,
        )
        .await);
    assert_eq!(shown["review_state"], "proposed");
    assert_eq!(shown["full_file_revision"], revision);

    // The same request ID and parameters replay the write; other parameters conflict.
    let replay = client
        .call(
            "proposal.create",
            Value::Object(params.clone()),
            Some("c-1"),
        )
        .await;
    assert_eq!(replay.deduplicated, Some(true));
    assert_eq!(ok(replay), created);
    let mut other = params.clone();
    other.insert("path".to_owned(), json!("elsewhere.md"));
    let conflict = refused(
        client
            .call("proposal.create", Value::Object(other), Some("c-1"))
            .await,
    );
    assert_eq!(conflict.code, "request_id_conflict");
    assert!(!temp.root.join("elsewhere.md").exists());

    // Creation expects absence: a file, or a command of the same name, is already there.
    let exists = refused(
        client
            .call(
                "proposal.create",
                Value::Object(params.clone()),
                Some("c-2"),
            )
            .await,
    );
    assert_eq!(exists.code, "already_exists");
    assert_eq!(exists.details["revision"], json!(revision));
    let mut renamed = params.clone();
    renamed.insert("path".to_owned(), json!("again.md"));
    let exists = refused(
        client
            .call("proposal.create", Value::Object(renamed), Some("c-3"))
            .await,
    );
    assert_eq!(exists.code, "already_exists");
    assert!(!temp.root.join("again.md").exists());

    // Invalid content, from the protocol example: the diagnostics locate the request's
    // content, nothing is written, and the request ID stays unused.
    let (mut invalid, expected) = example("proposal-create-invalid-content");
    invalid.insert("root".to_owned(), json!("fixtures"));
    let error = refused(
        client
            .call(
                "proposal.create",
                Value::Object(invalid.clone()),
                Some("c-4"),
            )
            .await,
    );
    assert_eq!(error.code, "validation_failed");
    assert_eq!(
        error.field,
        expected["error"]["field"].as_str().map(str::to_owned)
    );
    assert!(!error.diagnostics.is_empty());
    let invalid_length = invalid["content"].as_str().unwrap().len() as u64;
    assert!(
        error
            .diagnostics
            .iter()
            .flat_map(|d| &d.spans)
            .all(|span| span.source == "request" && span.end.offset <= invalid_length)
    );
    assert!(
        !error
            .diagnostics
            .iter()
            .any(|d| d.field.as_deref() == Some("/id"))
    );
    assert!(!temp.root.join("reports").join("broken.md").exists());
    let argv_command = String::from_utf8(without_id("second")).unwrap();
    invalid.insert("content".to_owned(), json!(argv_command));
    let second = ok(client
        .call("proposal.create", Value::Object(invalid), Some("c-4"))
        .await);
    assert_eq!(second["command"]["name"], "second");

    // A written command is a proposal: it runs only once the person approves it.
    let run = refused(
        client
            .call(
                "run.request",
                json!({"command": "fixtures/second", "inputs": {}, "expected_schema_digest": null}),
                Some("r-1"),
            )
            .await,
    );
    assert_eq!(run.code, "not_approved");

    // Parameter refusals.
    let mut with_id = params.clone();
    with_id.insert("path".to_owned(), json!("with-id.md"));
    with_id.insert(
        "content".to_owned(),
        json!(String::from_utf8(base_command()).unwrap()),
    );
    let error = refused(
        client
            .call("proposal.create", Value::Object(with_id), Some("c-5"))
            .await,
    );
    assert_eq!(
        (error.code.as_str(), &error.details["reason"]),
        ("invalid_params", &json!("id_present"))
    );
    let too_deep = format!("{}deep.md", "d/".repeat(overcoil_catalogue::MAX_DEPTH + 1));
    for (path, why) in [
        ("../escape.md", "a parent segment"),
        ("/abs.md", "an absolute path"),
        ("notes.txt", "not a command file"),
        ("node_modules/dep.md", "a directory the catalogue skips"),
        ("notes.examples/case.md", "a saved-examples folder"),
        ("a//b.md", "an empty segment"),
        (".md", "a file name that is .md alone"),
        (too_deep.as_str(), "deeper than the walk goes"),
    ] {
        let mut escaping = params.clone();
        escaping.insert("path".to_owned(), json!(path));
        let error = refused(
            client
                .call("proposal.create", Value::Object(escaping), Some("c-6"))
                .await,
        );
        assert_eq!(error.code, "invalid_params", "{why}");
        assert_eq!(error.field.as_deref(), Some("/params/path"), "{why}");
    }
    assert!(!temp.root.parent().unwrap().join("escape.md").exists());
    // Nothing the refused paths name was created, not even a directory on the way.
    for created in ["node_modules", "notes.examples", "a", ".md", "d"] {
        assert!(!temp.root.join(created).exists(), "{created}");
    }
    let mut unknown = params.clone();
    unknown.insert("root".to_owned(), json!("nowhere"));
    let error = refused(
        client
            .call("proposal.create", Value::Object(unknown), Some("c-7"))
            .await,
    );
    assert_eq!(error.code, "not_found");
    assert_eq!(error.details["resource"], "root");
    let mut huge = params.clone();
    huge.insert("path".to_owned(), json!("huge.md"));
    huge.insert(
        "content".to_owned(),
        json!(format!("{content}{}", "\u{e9}".repeat(600_000))),
    );
    let error = refused(
        client
            .call("proposal.create", Value::Object(huge), Some("c-8"))
            .await,
    );
    assert_eq!(error.code, "too_large");
    assert_eq!(
        error.details,
        json!({"limit": 1_048_576, "unit": "bytes"})
            .as_object()
            .unwrap()
            .clone()
    );

    // proposal.update, from the protocol example.
    let (mut update, expected) = example("proposal-update");
    let example_id = update["command"].as_str().unwrap().to_owned();
    update.insert("command".to_owned(), json!(id));
    update.insert("expected_revision".to_owned(), json!(revision));
    let updated_content = update["content"]
        .as_str()
        .unwrap()
        .replace(&example_id, &id);
    update.insert("content".to_owned(), json!(updated_content));
    let updated = ok(client
        .call(
            "proposal.update",
            Value::Object(update.clone()),
            Some("u-1"),
        )
        .await);
    assert_eq!(
        members(&Value::Object(updated.clone())),
        members(&expected["result"])
    );
    assert_eq!(updated["previous_revision"], json!(revision));
    assert_eq!(updated["command"]["review_state"], "proposed");
    assert_eq!(updated["command"]["id"], json!(id));
    let on_disk = fs::read(temp.root.join("reports").join("log-report.md")).unwrap();
    assert_eq!(on_disk, updated_content.as_bytes());
    let current = full_file_revision(&on_disk);
    assert_eq!(updated["command"]["full_file_revision"], json!(current));
    let revisions = ok(client
        .call("command.revisions", json!({"command": id}), None)
        .await);
    let origins: Vec<(&str, &str)> = revisions["items"]
        .as_array()
        .unwrap()
        .iter()
        .map(|item| {
            (
                item["full_file_revision"].as_str().unwrap(),
                item["origin"].as_str().unwrap(),
            )
        })
        .collect();
    assert_eq!(origins.len(), 2);
    assert!(origins.contains(&(revision.as_str(), "managed_write")));
    assert!(origins.contains(&(current.as_str(), "managed_write")));
    let source = ok(client
        .call(
            "command.source",
            json!({"command": id, "revision": revision}),
            None,
        )
        .await);
    // The revision the update replaced keeps its bytes.
    assert_eq!(
        source["content"],
        json!(String::from_utf8(created_bytes).unwrap())
    );

    // A stale expected revision, from the protocol example, conflicts with the current one.
    let (mut stale, expected) = example("proposal-update-stale-revision");
    stale.insert("command".to_owned(), json!(id));
    stale.insert(
        "content".to_owned(),
        json!(updated_content.replace("|| true", "")),
    );
    let error = refused(
        client
            .call("proposal.update", Value::Object(stale), Some("u-2"))
            .await,
    );
    assert_eq!(error.code, expected["error"]["code"]);
    assert_eq!(
        error.field,
        expected["error"]["field"].as_str().map(str::to_owned)
    );
    assert_eq!(error.details["current_revision"], json!(current));
    assert_eq!(
        fs::read(temp.root.join("reports").join("log-report.md")).unwrap(),
        updated_content.as_bytes()
    );
    let mut changed_id = update.clone();
    changed_id.insert("expected_revision".to_owned(), json!(current));
    changed_id.insert(
        "content".to_owned(),
        json!(updated_content.replace(&id, "11111111-2222-4333-8444-555555555555")),
    );
    let error = refused(
        client
            .call("proposal.update", Value::Object(changed_id), Some("u-3"))
            .await,
    );
    assert_eq!(
        (error.code.as_str(), &error.details["reason"]),
        ("invalid_params", &json!("id_changed"))
    );
    let mut invalid = update.clone();
    invalid.insert("expected_revision".to_owned(), json!(current));
    invalid.insert("content".to_owned(), json!("---\novercoil: 1\n---\n"));
    let error = refused(
        client
            .call("proposal.update", Value::Object(invalid), Some("u-4"))
            .await,
    );
    assert_eq!(error.code, "validation_failed");
    let missing = refused(
        client
            .call(
                "proposal.update",
                json!({"command": "fixtures/nothing", "expected_revision": current, "content": updated_content}),
                Some("u-5"),
            )
            .await,
    );
    assert_eq!(missing.code, "command_not_found");

    // proposal.adopt, from the protocol example.
    let unadopted = without_id("notes");
    let (mut adopt, expected) = example("proposal-adopt");
    adopt.insert("root".to_owned(), json!("fixtures"));
    adopt.insert("path".to_owned(), json!("notes.md"));
    adopt.insert(
        "expected_revision".to_owned(),
        json!(full_file_revision(&unadopted)),
    );
    let adopted = ok(client
        .call("proposal.adopt", Value::Object(adopt.clone()), Some("a-1"))
        .await);
    assert_eq!(
        members(&Value::Object(adopted.clone())),
        members(&expected["result"])
    );
    let adopted_id = adopted["command"]["id"].as_str().unwrap().to_owned();
    assert!(is_command_id(&adopted_id));
    assert_eq!(adopted["command"]["name"], "notes");
    assert_eq!(adopted["command"]["review_state"], "proposed");
    let on_disk = fs::read(temp.root.join("notes.md")).unwrap();
    assert_eq!(remove_member(&on_disk, "id").unwrap(), unadopted);
    let revisions = ok(client
        .call("command.revisions", json!({"command": adopted_id}), None)
        .await);
    let mut origins: Vec<String> = revisions["items"]
        .as_array()
        .unwrap()
        .iter()
        .map(|item| {
            format!(
                "{} {}",
                item["origin"].as_str().unwrap(),
                item["full_file_revision"].as_str().unwrap()
            )
        })
        .collect();
    origins.sort();
    // The file as it was, kept before the write, and the file as adoption left it, recorded
    // as an adoption by the principal that asked for it.
    assert_eq!(
        origins,
        [
            format!("adoption {}", full_file_revision(&on_disk)),
            format!("external_edit {}", full_file_revision(&unadopted)),
        ]
    );
    let adoption = revisions["items"]
        .as_array()
        .unwrap()
        .iter()
        .find(|item| item["origin"] == "adoption")
        .unwrap();
    assert_eq!(adoption["principal_id"], json!(credential.principal_id));
    let again = refused(
        client
            .call(
                "proposal.adopt",
                json!({"root": "fixtures", "path": "notes.md", "expected_revision": full_file_revision(&on_disk)}),
                Some("a-2"),
            )
            .await,
    );
    assert_eq!(
        (again.code.as_str(), &again.details["reason"]),
        ("not_adoptable", &json!("has_id"))
    );
    let broken = fs::read(temp.root.join("broken.md")).unwrap();
    let invalid = refused(
        client
            .call(
                "proposal.adopt",
                json!({"root": "fixtures", "path": "broken.md", "expected_revision": full_file_revision(&broken)}),
                Some("a-3"),
            )
            .await,
    );
    assert_eq!(
        (invalid.code.as_str(), &invalid.details["reason"]),
        ("not_adoptable", &json!("invalid"))
    );
    assert!(!invalid.diagnostics.is_empty());
    assert_eq!(fs::read(temp.root.join("broken.md")).unwrap(), broken);
    let stale = refused(
        client
            .call(
                "proposal.adopt",
                json!({"root": "fixtures", "path": "broken.md", "expected_revision": "0".repeat(64)}),
                Some("a-4"),
            )
            .await,
    );
    assert_eq!(stale.code, "revision_conflict");
    assert_eq!(
        stale.details["current_revision"],
        json!(full_file_revision(&broken))
    );
    let nothing = refused(
        client
            .call(
                "proposal.adopt",
                json!({"root": "fixtures", "path": "absent.md", "expected_revision": "0".repeat(64)}),
                Some("a-5"),
            )
            .await,
    );
    assert_eq!(nothing.code, "command_not_found");

    // The app principal holds no writable roots, so it proposes nothing here.
    let mut app = Client::connect(&running.approval_socket()).await;
    ok(app.hello().await);
    let mut elsewhere = params.clone();
    elsewhere.insert("path".to_owned(), json!("from-app.md"));
    let error = refused(
        app.call("proposal.create", Value::Object(elsewhere), Some("p-1"))
            .await,
    );
    assert_eq!(error.code, "root_not_writable");
    assert_eq!(error.details["root"], "fixtures");
    assert!(!temp.root.join("from-app.md").exists());

    // Everything written survives a restart: the scan finds the files at the recorded
    // revisions and records nothing new.
    running.stop().await;
    let running = start_runtime(&temp).await;
    let mut client = Client::connect(&running.protocol_socket()).await;
    client.authenticate(&credential).await;
    let revisions = ok(client
        .call("command.revisions", json!({"command": id}), None)
        .await);
    assert_eq!(revisions["items"].as_array().unwrap().len(), 2);
    let shown = ok(client
        .call("command.show", json!({"command": id}), None)
        .await);
    assert_eq!(shown["full_file_revision"], json!(current));
    running.stop().await;
}

#[tokio::test]
async fn a_write_changes_no_approval() {
    let temp = Temp::new();
    let base = temp.write_command("base", &base_command());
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
    client.authenticate(&temp.credential()).await;
    let text = String::from_utf8(base.clone()).unwrap();

    // Prose alone: the admission still covers the executable digest.
    let prose = text.replace("title: Base command", "title: Base command, reworded");
    let written = ok(client
        .call(
            "proposal.update",
            json!({"command": "base-command", "expected_revision": full_file_revision(&base), "content": prose}),
            Some("w-1"),
        )
        .await);
    assert_eq!(written["command"]["review_state"], "approved");
    let run = ok(client
        .call(
            "run.request",
            json!({"command": "base-command", "inputs": {}, "expected_schema_digest": null}),
            Some("r-1"),
        )
        .await);
    let finished = client.wait_for_run(run["run_id"].as_str().unwrap()).await;
    assert_eq!(finished["state"], "succeeded");
    assert_eq!(
        finished["full_file_revision"],
        json!(full_file_revision(prose.as_bytes()))
    );

    // A behavior change needs review before it runs again.
    let behavior = prose.replace("\"%s\"", "\"%s!\"");
    let written = ok(client
        .call(
            "proposal.update",
            json!({"command": "base-command", "expected_revision": full_file_revision(prose.as_bytes()), "content": behavior}),
            Some("w-2"),
        )
        .await);
    assert_eq!(written["command"]["review_state"], "needs_review");
    let shown = ok(client
        .call("command.show", json!({"command": "base-command"}), None)
        .await);
    assert_eq!(shown["review_state"], "needs_review");
    assert_eq!(shown["changed_since_review"]["behavior"], true);
    let refusal = refused(
        client
            .call(
                "run.request",
                json!({"command": "base-command", "inputs": {}, "expected_schema_digest": null}),
                Some("r-2"),
            )
            .await,
    );
    assert_eq!(refusal.code, "not_approved");
    let revisions = ok(client
        .call(
            "command.revisions",
            json!({"command": "base-command"}),
            None,
        )
        .await);
    let approved: Vec<(String, bool)> = revisions["items"]
        .as_array()
        .unwrap()
        .iter()
        .map(|item| {
            (
                item["origin"].as_str().unwrap().to_owned(),
                item["approved"].as_bool().unwrap(),
            )
        })
        .collect();
    // Only the revision the person approved is approved; the managed writes are not.
    assert_eq!(approved.iter().filter(|(_, approved)| *approved).count(), 1);
    assert_eq!(
        approved
            .iter()
            .filter(|(origin, _)| origin == "managed_write")
            .count(),
        2
    );
    running.stop().await;
    let store = temp.open_store();
    let admissions = store
        .records()
        .unwrap()
        .into_iter()
        .filter(|record| {
            matches!(
                record.payload,
                overcoil_store::policy::Payload::Admission(_)
            )
        })
        .count();
    assert_eq!(admissions, 1, "no write appended an admission");
}

#[tokio::test]
async fn escapes_partial_saves_and_disappearing_roots_fail_clearly() {
    let temp = Temp::new();
    let base = temp.write_command("base", &base_command());
    let outside = temp.root.parent().unwrap().join("outside");
    fs::create_dir(&outside).unwrap();
    {
        let mut store = temp.open_store();
        temp.register_root(&mut store);
    }
    let running = start_runtime(&temp).await;
    let mut client = Client::connect(&running.protocol_socket()).await;
    client.authenticate(&temp.credential()).await;
    let proposal = String::from_utf8(without_id("fresh")).unwrap();

    // A directory link inside the root leads out of it.
    symlink(&outside, temp.root.join("linked")).unwrap();
    let error = refused(
        client
            .call(
                "proposal.create",
                json!({"root": "fixtures", "path": "linked/fresh.md", "content": proposal}),
                Some("e-1"),
            )
            .await,
    );
    assert_eq!(error.code, "path_outside_root");
    assert_eq!(fs::read_dir(&outside).unwrap().count(), 0);

    // The command file replaced by a link to a file outside the root, with the same bytes.
    fs::write(outside.join("base.md"), &base).unwrap();
    fs::remove_file(temp.root.join("base.md")).unwrap();
    symlink(outside.join("base.md"), temp.root.join("base.md")).unwrap();
    let edited = String::from_utf8(base.clone())
        .unwrap()
        .replace("title: Base command", "title: Edited");
    let error = refused(
        client
            .call(
                "proposal.update",
                json!({"command": "base-command", "expected_revision": full_file_revision(&base), "content": edited}),
                Some("e-2"),
            )
            .await,
    );
    assert_eq!(error.code, "path_outside_root");
    assert_eq!(fs::read(outside.join("base.md")).unwrap(), base);

    // A partial save by another editor: the managed write conflicts with what is there now
    // and writes nothing.
    fs::remove_file(temp.root.join("base.md")).unwrap();
    let partial = &base[..40];
    fs::write(temp.root.join("base.md"), partial).unwrap();
    let error = refused(
        client
            .call(
                "proposal.update",
                json!({"command": "base-command", "expected_revision": full_file_revision(&base), "content": edited}),
                Some("e-3"),
            )
            .await,
    );
    assert_eq!(error.code, "revision_conflict");
    assert_eq!(
        error.details["current_revision"],
        json!(full_file_revision(partial))
    );
    assert_eq!(fs::read(temp.root.join("base.md")).unwrap(), partial);
    // The file gone altogether conflicts with no current revision.
    fs::remove_file(temp.root.join("base.md")).unwrap();
    let error = refused(
        client
            .call(
                "proposal.update",
                json!({"command": "base-command", "expected_revision": full_file_revision(&base), "content": edited}),
                Some("e-4"),
            )
            .await,
    );
    assert_eq!(error.code, "revision_conflict");
    assert_eq!(error.details["current_revision"], Value::Null);
    fs::write(temp.root.join("base.md"), &base).unwrap();

    // The root disappears: every write fails with the root's reason, and nothing is written
    // anywhere.
    let away = temp.root.parent().unwrap().join("away");
    fs::rename(&temp.root, &away).unwrap();
    let error = refused(
        client
            .call(
                "proposal.create",
                json!({"root": "fixtures", "path": "fresh.md", "content": proposal}),
                Some("e-5"),
            )
            .await,
    );
    assert_eq!(error.code, "command_unavailable");
    assert_eq!(error.details["reason"], "missing");
    let error = refused(
        client
            .call(
                "proposal.update",
                json!({"command": "base-command", "expected_revision": full_file_revision(&base), "content": edited}),
                Some("e-6"),
            )
            .await,
    );
    assert_eq!(error.code, "command_unavailable");
    assert!(!temp.root.exists());
    // A link where the root was is not the root.
    symlink(&away, &temp.root).unwrap();
    let error = refused(
        client
            .call(
                "proposal.create",
                json!({"root": "fixtures", "path": "fresh.md", "content": proposal}),
                Some("e-7"),
            )
            .await,
    );
    assert_eq!(error.code, "path_outside_root");
    assert!(!away.join("fresh.md").exists());
    fs::remove_file(&temp.root).unwrap();
    fs::rename(&away, &temp.root).unwrap();

    // The root back: the same request ID, never consumed by a refusal, writes.
    let created = ok(client
        .call(
            "proposal.create",
            json!({"root": "fixtures", "path": "fresh.md", "content": proposal}),
            Some("e-5"),
        )
        .await);
    assert_eq!(created["command"]["name"], "fresh");
    assert!(temp.root.join("fresh.md").exists());
    running.stop().await;
}

/// The `write` points of `spec/storage/crash-points.json`: for each, a write is stopped at the
/// point as a killed process would stop, the runtime starts again on the same store and root,
/// and the test checks what the point says the store `finds`, what the restart `settles`, and
/// that what it `holds` is true.
#[tokio::test]
async fn every_write_crash_point_leaves_what_the_registry_says() {
    let registry = spec_json("storage/crash-points.json").unwrap();
    let points: Vec<String> = registry["points"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|point| point["transaction"] == "write")
        .map(|point| point["point"].as_str().unwrap().to_owned())
        .collect();
    let known: Vec<String> = Point::ALL.iter().map(|p| p.as_str().to_owned()).collect();
    assert_eq!(
        points, known,
        "the write points are the registry's, in its order"
    );

    // The write happens now, on the runtime's clock: the retention job the restart runs keeps a
    // revision and a request ID by their age.
    let now = SystemClock.now_ms();
    for point in Point::ALL {
        let temp = Temp::new();
        temp.write_command("base", &base_command());
        {
            let mut store = temp.open_store();
            temp.register_root(&mut store);
        }
        // A first start records the file and enrolls the principal; then another editor
        // saves a revision the store has not seen.
        start_runtime(&temp).await.stop().await;
        let text = String::from_utf8(base_command()).unwrap();
        let prior = text.replace("title: Base command", "title: Edited elsewhere");
        fs::write(temp.root.join("base.md"), &prior).unwrap();
        let prior_revision = full_file_revision(prior.as_bytes());
        let next = prior.replace("title: Edited elsewhere", "title: Written");
        let next_revision = full_file_revision(next.as_bytes());
        let credential = temp.credential();
        let params = json!({
            "command": "base-command",
            "expected_revision": prior_revision,
            "content": next,
        });
        let recorded_result = json!({"command": {"name": "base-command"}, "recorded": true});

        let root = Root {
            root_id: temp.root_id.clone(),
            name: "fixtures".to_owned(),
            path: temp.root.clone(),
        };
        let entry = scan::classify(
            root.clone(),
            "base.md".to_owned(),
            temp.root.join("base.md"),
            next.clone().into_bytes(),
            None,
        );
        let plan = Plan {
            target: Target {
                root,
                path: "base.md".to_owned(),
                reach: overcoil_engine::locations::Reach::Everywhere,
            },
            expect: Expect::Revision(prior_revision.clone()),
            bytes: next.clone().into_bytes(),
            record: WriteRecord {
                revision: NewRevision {
                    command_id: "4b3a2c1d-0e9f-4a8b-9c7d-6e5f4a3b2c1d".to_owned(),
                    full_file_revision: next_revision.clone(),
                    origin: RevisionOrigin::Managed,
                    written_by: Some(credential.principal_id.clone()),
                    first_observed_at: now,
                    source: next.clone().into_bytes(),
                },
                row: CatalogueRow {
                    root_id: temp.root_id.clone(),
                    path: "base.md".to_owned(),
                    command_id: entry.id.clone(),
                    name: entry.name.clone(),
                    catalogue_state: entry.state,
                    full_file_revision: entry.full_file_revision.clone(),
                    executable_digest: entry.executable_digest.clone(),
                    schema_digest: entry.schema_digest.clone(),
                    title: entry.title.clone(),
                    risk: entry.risk,
                    tags_json: "[]".to_owned(),
                    diagnostics_json: "[]".to_owned(),
                    file_device: None,
                    file_inode: None,
                    file_size: None,
                    observed_at: now,
                },
                request: Submission {
                    principal_id: credential.principal_id.clone(),
                    request_id: "crash-1".to_owned(),
                    op: "proposal.update".to_owned(),
                    params_digest: sha256_hex(params.to_string().as_bytes()),
                    submitted_at: now,
                },
                result_json: recorded_result.to_string(),
            },
            now_ms: now,
        };
        let store = Mutex::new(temp.open_store());
        let stopped = writes::write(&store, &plan, &mut |at| at == point);
        assert_eq!(stopped, Err(Refusal::Crashed(point)), "{}", point.as_str());

        // What the store finds after the kill, before anything restarts.
        let store = store.into_inner().unwrap();
        let prior_kept = store
            .revision_source("4b3a2c1d-0e9f-4a8b-9c7d-6e5f4a3b2c1d", &prior_revision)
            .unwrap();
        assert_eq!(
            prior_kept,
            Some(Some(prior.clone().into_bytes())),
            "{}",
            point.as_str()
        );
        let new_row = store
            .revisions("4b3a2c1d-0e9f-4a8b-9c7d-6e5f4a3b2c1d")
            .unwrap()
            .into_iter()
            .find(|row| row.full_file_revision == next_revision);
        let submission = store
            .earlier_submission(&credential.principal_id, "crash-1")
            .unwrap();
        let on_disk = fs::read(temp.root.join("base.md")).unwrap();
        let entry_row = store
            .catalogue_entries()
            .unwrap()
            .into_iter()
            .find(|row| row.path == "base.md")
            .unwrap();
        match point {
            Point::AfterPriorSaved => {
                assert_eq!(on_disk, prior.as_bytes());
                assert!(new_row.is_none());
                assert!(submission.is_none());
            }
            Point::AfterRename => {
                assert_eq!(on_disk, next.as_bytes());
                assert!(new_row.is_none());
                assert!(submission.is_none());
            }
            Point::AfterCommit => {
                assert_eq!(on_disk, next.as_bytes());
                let row = new_row.unwrap();
                assert_eq!(row.origin, RevisionOrigin::Managed);
                assert_eq!(
                    row.written_by.as_deref(),
                    Some(credential.principal_id.as_str())
                );
                assert_eq!(
                    entry_row.full_file_revision.as_deref(),
                    Some(next_revision.as_str())
                );
                assert!(entry_row.file_inode.is_some());
                assert_eq!(
                    submission.unwrap().result_json.as_deref(),
                    Some(recorded_result.to_string().as_str())
                );
            }
        }
        // No temporary file is left where the scan would read it.
        assert!(fs::read_dir(&temp.root).unwrap().all(|entry| {
            let name = entry.unwrap().file_name().to_string_lossy().into_owned();
            name == "base.md" || !name.ends_with(".md")
        }));
        drop(store);

        // What the restart settles, and what holds afterwards.
        let running = start_runtime(&temp).await;
        let mut client = Client::connect(&running.protocol_socket()).await;
        client.authenticate(&credential).await;
        let revisions = ok(client
            .call(
                "command.revisions",
                json!({"command": "base-command"}),
                None,
            )
            .await);
        let origin_of = |revision: &str| {
            revisions["items"]
                .as_array()
                .unwrap()
                .iter()
                .find(|item| item["full_file_revision"] == revision)
                .map(|item| item["origin"].as_str().unwrap().to_owned())
        };
        let source = ok(client
            .call(
                "command.source",
                json!({"command": "base-command", "revision": prior_revision}),
                None,
            )
            .await);
        assert_eq!(source["content"], json!(prior), "{}", point.as_str());
        let retry = client
            .call("proposal.update", params.clone(), Some("crash-1"))
            .await;
        match point {
            Point::AfterPriorSaved => {
                assert_eq!(origin_of(&next_revision), None);
                assert_eq!(retry.deduplicated, Some(false));
                let written = ok(retry);
                assert_eq!(
                    written["command"]["full_file_revision"],
                    json!(next_revision)
                );
                assert_eq!(
                    fs::read(temp.root.join("base.md")).unwrap(),
                    next.as_bytes()
                );
            }
            Point::AfterRename => {
                assert_eq!(origin_of(&next_revision).as_deref(), Some("external_edit"));
                let error = refused(retry);
                assert_eq!(error.code, "revision_conflict");
                assert_eq!(error.details["current_revision"], json!(next_revision));
            }
            Point::AfterCommit => {
                assert_eq!(origin_of(&next_revision).as_deref(), Some("managed_write"));
                assert_eq!(retry.deduplicated, Some(true));
                assert_eq!(Value::Object(ok(retry)), recorded_result);
            }
        }
        running.stop().await;
    }
}

/// The argv block of the `base-command` fixture, kept by every variant here.
const BASE_ARGV: &str = "[\"/usr/bin/printf\", \"%s\", {\"param\": \"word\"}]";

/// The names of the files directly in a directory, sorted.
fn names_in(dir: &std::path::Path) -> Vec<String> {
    let mut names: Vec<String> = fs::read_dir(dir)
        .into_iter()
        .flatten()
        .flatten()
        .map(|entry| entry.file_name().to_string_lossy().into_owned())
        .collect();
    names.sort();
    names
}

/// `proposal.update` refuses a rename onto a name another command in the root uses, and a
/// command whose ID several files claim; a refused write writes nothing and leaves its request
/// ID unused, so the same ID then writes.
#[tokio::test]
async fn renames_onto_used_names_and_claimed_ids_are_refused() {
    let temp = Temp::new();
    let one = temp.write_command("one", &support::variant("0001", "one", BASE_ARGV));
    let two = temp.write_command("two", &support::variant("0002", "two", BASE_ARGV));
    let base = temp.write_command("base", &base_command());
    let twin = String::from_utf8(base.clone())
        .unwrap()
        .replace("name: base-command", "name: twin");
    temp.write_command("twin", twin.as_bytes());
    {
        let mut store = temp.open_store();
        temp.register_root(&mut store);
    }
    let running = start_runtime(&temp).await;
    let mut client = Client::connect(&running.protocol_socket()).await;
    client.authenticate(&temp.credential()).await;
    let before = names_in(&temp.root);

    // A rename onto a name another command in the root already uses.
    let onto_two = String::from_utf8(one.clone())
        .unwrap()
        .replace("name: one", "name: two");
    let error = refused(
        client
            .call(
                "proposal.update",
                json!({"command": "fixtures/one", "expected_revision": full_file_revision(&one), "content": onto_two}),
                Some("n-1"),
            )
            .await,
    );
    assert_eq!(error.code, "already_exists");
    assert_eq!(error.field.as_deref(), Some("/params/content"));
    assert_eq!(error.details["revision"], json!(full_file_revision(&two)));
    assert_eq!(fs::read(temp.root.join("one.md")).unwrap(), one);
    assert_eq!(names_in(&temp.root), before);

    // The same request ID, never consumed, renames onto a free name.
    let onto_three = String::from_utf8(one.clone())
        .unwrap()
        .replace("name: one", "name: three");
    let renamed = client
        .call(
            "proposal.update",
            json!({"command": "fixtures/one", "expected_revision": full_file_revision(&one), "content": onto_three}),
            Some("n-1"),
        )
        .await;
    assert_eq!(renamed.deduplicated, Some(false));
    assert_eq!(ok(renamed)["command"]["name"], "three");
    // An update that keeps its name is not a rename, whatever else is in the root.
    let reworded = onto_three.replace("title: Base command", "title: Three");
    let kept = ok(client
        .call(
            "proposal.update",
            json!({"command": "fixtures/three", "expected_revision": full_file_revision(onto_three.as_bytes()), "content": reworded}),
            Some("n-2"),
        )
        .await);
    assert_eq!(kept["command"]["name"], "three");

    // A command whose ID two files claim.
    let id = "4b3a2c1d-0e9f-4a8b-9c7d-6e5f4a3b2c1d";
    let edited = String::from_utf8(base.clone())
        .unwrap()
        .replace("title: Base command", "title: Edited");
    let error = refused(
        client
            .call(
                "proposal.update",
                json!({"command": id, "expected_revision": full_file_revision(&base), "content": edited}),
                Some("n-3"),
            )
            .await,
    );
    assert_eq!(error.code, "identity_conflict");
    let mut sources: Vec<String> = error.details["sources"]
        .as_array()
        .unwrap()
        .iter()
        .map(|source| {
            format!(
                "{}/{}",
                source["root"].as_str().unwrap(),
                source["path"].as_str().unwrap()
            )
        })
        .collect();
    sources.sort();
    assert_eq!(sources, ["fixtures/base.md", "fixtures/twin.md"]);
    assert_eq!(fs::read(temp.root.join("base.md")).unwrap(), base);
    assert_eq!(
        fs::read(temp.root.join("twin.md")).unwrap(),
        twin.as_bytes()
    );
    running.stop().await;
    let store = temp.open_store();
    let credential = temp.credential();
    for (request_id, recorded) in [("n-1", true), ("n-2", true), ("n-3", false)] {
        assert_eq!(
            store
                .earlier_submission(&credential.principal_id, request_id)
                .unwrap()
                .is_some(),
            recorded,
            "{request_id}"
        );
    }
}

/// Each write operation answers a root that is gone or cannot be read with
/// `command_unavailable` and the root's reason, records nothing and leaves its request ID
/// unused; adoption refuses a path the catalogue never reads, whether or not a file is there.
#[tokio::test]
async fn unavailable_roots_and_unread_paths_are_refused_for_every_write() {
    let temp = Temp::new();
    let base = temp.write_command("base", &base_command());
    let notes = temp.write_command("notes", &without_id("notes"));
    fs::create_dir(temp.root.join("node_modules")).unwrap();
    fs::write(
        temp.root.join("node_modules").join("dep.md"),
        without_id("dep"),
    )
    .unwrap();
    fs::write(temp.root.join(".md"), without_id("bare")).unwrap();
    {
        let mut store = temp.open_store();
        temp.register_root(&mut store);
    }
    let running = start_runtime(&temp).await;
    let mut client = Client::connect(&running.protocol_socket()).await;
    let credential = temp.credential();
    client.authenticate(&credential).await;

    for path in ["node_modules/dep.md", ".md"] {
        let bytes = fs::read(temp.root.join(path)).unwrap();
        let error = refused(
            client
                .call(
                    "proposal.adopt",
                    json!({"root": "fixtures", "path": path, "expected_revision": full_file_revision(&bytes)}),
                    Some("u-0"),
                )
                .await,
        );
        assert_eq!(error.code, "invalid_params", "{path}");
        assert_eq!(error.field.as_deref(), Some("/params/path"), "{path}");
        assert_eq!(fs::read(temp.root.join(path)).unwrap(), bytes);
    }

    let proposal = String::from_utf8(without_id("fresh")).unwrap();
    let edited = String::from_utf8(base.clone())
        .unwrap()
        .replace("title: Base command", "title: Edited");
    let writes = [
        (
            "proposal.create",
            json!({"root": "fixtures", "path": "fresh.md", "content": proposal}),
        ),
        (
            "proposal.update",
            json!({"command": "base-command", "expected_revision": full_file_revision(&base), "content": edited}),
        ),
        (
            "proposal.adopt",
            json!({"root": "fixtures", "path": "notes.md", "expected_revision": full_file_revision(&notes)}),
        ),
    ];
    let before = names_in(&temp.root);

    // The root cannot be read: a permission the runtime lacks, as an offline volume is.
    let offline = overcoil_runtime::platform::current_uid() != 0;
    if offline {
        fs::set_permissions(&temp.root, fs::Permissions::from_mode(0o000)).unwrap();
        for (index, (op, params)) in writes.iter().enumerate() {
            let error = refused(
                client
                    .call(op, params.clone(), Some(&format!("u-{index}")))
                    .await,
            );
            assert_eq!(error.code, "command_unavailable", "{op}");
            assert_eq!(error.details["reason"], "offline", "{op}");
        }
        fs::set_permissions(&temp.root, fs::Permissions::from_mode(0o700)).unwrap();
    } else {
        eprintln!("skipped the offline root: permission bits do not stop the superuser");
    }

    // The root is gone.
    let away = temp.root.parent().unwrap().join("away");
    fs::rename(&temp.root, &away).unwrap();
    for (index, (op, params)) in writes.iter().enumerate() {
        let error = refused(
            client
                .call(op, params.clone(), Some(&format!("u-{index}")))
                .await,
        );
        assert_eq!(error.code, "command_unavailable", "{op}");
        assert_eq!(error.details["reason"], "missing", "{op}");
    }
    assert!(!temp.root.exists());
    fs::rename(&away, &temp.root).unwrap();
    assert_eq!(names_in(&temp.root), before);
    assert_eq!(fs::read(temp.root.join("base.md")).unwrap(), base);
    assert_eq!(fs::read(temp.root.join("notes.md")).unwrap(), notes);

    // The root back: every request ID the refusals saw is still unused.
    for (index, (op, params)) in writes.iter().enumerate() {
        let response = client
            .call(op, params.clone(), Some(&format!("u-{index}")))
            .await;
        assert_eq!(response.deduplicated, Some(false), "{op}");
        ok(response);
    }
    running.stop().await;
}

/// At startup the runtime removes the temporary files killed writes left in the directories a
/// write can target, matched by their exact name pattern, and nothing else: not a similar
/// name, not a directory or link with the pattern's name, not a file where no write reaches,
/// and not a file outside the registered roots.
#[tokio::test]
async fn startup_removes_exactly_the_leftover_write_files() {
    let temp = Temp::new();
    temp.write_command("base", &base_command());
    let leftover = ".base.md.0123456789abcdef.overcoil-write";
    fs::create_dir_all(temp.root.join("nested")).unwrap();
    fs::create_dir_all(temp.root.join("node_modules")).unwrap();
    let outside = temp.root.parent().unwrap().join("outside");
    fs::create_dir(&outside).unwrap();
    let removed = [
        temp.root.join(leftover),
        temp.root
            .join("nested")
            .join(".log report.md.fedcba9876543210.overcoil-write"),
    ];
    let similar = [
        "base.md.0123456789abcdef.overcoil-write",
        ".base.md.0123456789abcdef.overcoil-write.bak",
        // Another target's name, since a volume may compare names without case.
        ".other.md.0123456789ABCDEF.overcoil-write",
        ".base.md.0123456789abcde.overcoil-write",
        ".base.txt.0123456789abcdef.overcoil-write",
        ".base.md.overcoil-write",
        "notes.overcoil-write",
    ];
    for path in &removed {
        fs::write(path, b"partial").unwrap();
    }
    for name in similar {
        fs::write(temp.root.join(name), b"kept").unwrap();
    }
    fs::write(temp.root.join("node_modules").join(leftover), b"kept").unwrap();
    fs::write(outside.join(leftover), b"kept").unwrap();
    fs::create_dir(
        temp.root
            .join("nested")
            .join(".dir.md.0123456789abcdef.overcoil-write"),
    )
    .unwrap();
    symlink(
        outside.join(leftover),
        temp.root.join(".link.md.0123456789abcdef.overcoil-write"),
    )
    .unwrap();
    {
        let mut store = temp.open_store();
        temp.register_root(&mut store);
    }
    let mut expected_root = names_in(&temp.root);
    expected_root.retain(|name| name != leftover);

    let running = start_runtime(&temp).await;
    for path in &removed {
        assert!(!path.exists(), "{} was removed", path.display());
    }
    assert_eq!(names_in(&temp.root), expected_root);
    assert_eq!(
        names_in(&temp.root.join("nested")),
        [".dir.md.0123456789abcdef.overcoil-write"]
    );
    assert_eq!(names_in(&temp.root.join("node_modules")), [leftover]);
    assert_eq!(fs::read(outside.join(leftover)).unwrap(), b"kept");
    for name in similar {
        assert_eq!(fs::read(temp.root.join(name)).unwrap(), b"kept", "{name}");
    }
    // The command the scan reads is served as before.
    let mut client = Client::connect(&running.protocol_socket()).await;
    client.authenticate(&temp.credential()).await;
    let shown = ok(client
        .call("command.show", json!({"command": "base-command"}), None)
        .await);
    assert_eq!(
        shown["full_file_revision"],
        json!(full_file_revision(&base_command()))
    );
    running.stop().await;
}

/// The commands `spec/format/fixtures/adoption.json` wraps existing scripts in are adopted as
/// they stand: each file gains its `id` line and nothing else, the command is only proposed, and
/// adoption starts nothing, so the history holds the adoptions and no run (`ARCHITECTURE.md` §9.6).
#[tokio::test]
async fn an_adopted_script_is_proposed_and_nothing_runs() {
    let manifest = overcoil_fixtures::Manifest::load("format", "adoption").unwrap();
    let mut files: Vec<String> = manifest
        .cases
        .iter()
        .map(|case| case.input().unwrap()["file"].as_str().unwrap().to_owned())
        .collect();
    files.sort();
    files.dedup();
    let temp = Temp::new();
    let mut written = Vec::new();
    for file in &files {
        let name = file
            .trim_start_matches("files/adopt-")
            .trim_end_matches(".md");
        let bytes = temp.write_command(name, &manifest.file(file).unwrap());
        written.push((format!("{name}.md"), bytes));
    }
    {
        let mut store = temp.open_store();
        temp.register_root(&mut store);
    }
    let running = start_runtime(&temp).await;
    let mut client = Client::connect(&running.protocol_socket()).await;
    ok(client.authenticate(&temp.credential()).await);
    for (index, (path, before)) in written.iter().enumerate() {
        let adopted = ok(client
            .call(
                "proposal.adopt",
                json!({"root": "fixtures", "path": path, "expected_revision": full_file_revision(before)}),
                Some(&format!("adopt-{index}")),
            )
            .await);
        assert_eq!(adopted["command"]["review_state"], "proposed", "{path}");
        let after = fs::read(temp.root.join(path)).unwrap();
        assert_eq!(&remove_member(&after, "id").unwrap(), before, "{path}");
    }
    let history = ok(client.call("history.list", json!({}), None).await);
    let kinds: Vec<&str> = history["items"]
        .as_array()
        .unwrap()
        .iter()
        .map(|item| item["kind"].as_str().unwrap())
        .collect();
    assert_eq!(kinds, vec!["proposal"; written.len()]);
    running.stop().await;
}

/// A child of a flow that no command claims.
const MISSING_CHILD: &str = "4b3a2c1d-0e9f-4a8b-9c7d-6e5f4a3b0999";

#[tokio::test]
async fn version_2_files_are_proposed_updated_and_adopted() {
    let temp = Temp::new();
    // Files to adopt: a work command, a service, a flow whose children are a work command and a
    // service the catalogue holds, and a flow whose child nothing claims.
    let fixed = "4b3a2c1d-0e9f-4a8b-9c7d-6e5f4a3b0901";
    let fixed_service = "4b3a2c1d-0e9f-4a8b-9c7d-6e5f4a3b0902";
    let with_id = |content: String, id: &str| {
        content.replacen(
            "---\novercoil: 2\n",
            &format!("---\novercoil: 2\nid: \"{id}\"\n"),
            1,
        )
    };
    temp.write_command(
        "fixed-work",
        with_id(work_2("fixed-work"), fixed).as_bytes(),
    );
    temp.write_command(
        "fixed-service",
        with_id(service_2("fixed-service"), fixed_service).as_bytes(),
    );
    let mut unadopted = Vec::new();
    for (name, content) in [
        ("adopt-work", work_2("adopt-work")),
        ("adopt-service", service_2("adopt-service")),
        (
            "adopt-flow",
            flow_2("adopt-flow", &scoped(fixed_service, fixed, "fixed-work")),
        ),
        (
            "orphan-flow",
            flow_2("orphan-flow", &scoped(fixed_service, MISSING_CHILD, "gone")),
        ),
    ] {
        unadopted.push((name, temp.write_command(name, content.as_bytes())));
    }
    {
        let mut store = temp.open_store();
        temp.register_root(&mut store);
    }
    let running = start_runtime(&temp).await;
    let mut client = Client::connect(&running.protocol_socket()).await;
    ok(client.authenticate(&temp.credential()).await);

    // A flow whose child doesn't resolve is refused like any invalid content, at the ID it
    // names; nothing is written and the request ID stays unused.
    let orphan = flow_2("site-check", &scoped(MISSING_CHILD, MISSING_CHILD, "gone"));
    let error = refused(
        client
            .call(
                "proposal.create",
                json!({"root": "fixtures", "path": "flows/site-check.md", "content": orphan}),
                Some("v2-flow"),
            )
            .await,
    );
    assert_eq!(error.code, "validation_failed");
    let quoted = format!("\"{MISSING_CHILD}\"");
    let found: Vec<_> = error
        .diagnostics
        .iter()
        .map(|d| covering(d, &orphan))
        .collect();
    assert_eq!(
        found,
        [
            (
                "child_unresolved".to_owned(),
                "/run/steps/0/services/0/command/id".to_owned(),
                quoted.clone()
            ),
            (
                "child_unresolved".to_owned(),
                "/run/steps/0/steps/0/command/id".to_owned(),
                quoted.clone()
            ),
        ]
    );
    assert!(error.diagnostics[0].message.contains(MISSING_CHILD));
    assert!(error.diagnostics[0].spans[0].source == "request");
    assert!(!temp.root.join("flows").join("site-check.md").exists());

    // Its children are proposed first, each answered with its generated ID, unapproved.
    let mut created = Vec::new();
    for (index, (path, content)) in [
        ("flows/port-reader.md", work_2("port-reader")),
        ("flows/site-server.md", service_2("site-server")),
    ]
    .into_iter()
    .enumerate()
    {
        let result = ok(client
            .call(
                "proposal.create",
                json!({"root": "fixtures", "path": path, "content": content}),
                Some(&format!("v2-child-{index}")),
            )
            .await);
        assert_eq!(result["command"]["review_state"], "proposed", "{path}");
        assert_eq!(result["diagnostics"], json!([]), "{path}");
        let on_disk = fs::read(temp.root.join(path)).unwrap();
        assert_eq!(remove_member(&on_disk, "id").unwrap(), content.as_bytes());
        created.push((
            result["command"]["id"].as_str().unwrap().to_owned(),
            result["command"]["full_file_revision"]
                .as_str()
                .unwrap()
                .to_owned(),
            on_disk,
        ));
    }
    let (work_id, service_id) = (created[0].0.clone(), created[1].0.clone());

    // Then the flow, under the request ID its refusal left unused. A child still a proposal
    // resolves; its name hint's warning is the one `command.show` reports.
    let content = flow_2("site-check", &scoped(&service_id, &work_id, "old-name"));
    let flow = ok(client
        .call(
            "proposal.create",
            json!({"root": "fixtures", "path": "flows/site-check.md", "content": content}),
            Some("v2-flow"),
        )
        .await);
    assert_eq!(flow["command"]["review_state"], "proposed");
    let warnings: Vec<Diagnostic> = serde_json::from_value(flow["diagnostics"].clone()).unwrap();
    assert_eq!(
        warnings
            .iter()
            .map(|d| covering(d, &content))
            .collect::<Vec<_>>(),
        [(
            "child_name_mismatch".to_owned(),
            "/run/steps/0/steps/0/command/name".to_owned(),
            "old-name".to_owned()
        )]
    );
    let flow_id = flow["command"]["id"].as_str().unwrap().to_owned();
    let shown = ok(client
        .call("command.show", json!({"command": flow_id}), None)
        .await);
    assert_eq!(shown["catalogue_state"], "valid");
    assert_eq!(shown["review_state"], "proposed");
    let shown_warnings: Vec<Diagnostic> =
        serde_json::from_value(shown["diagnostics"].clone()).unwrap();
    assert_eq!(
        shown_warnings
            .iter()
            .map(|d| (d.code.clone(), d.field.clone()))
            .collect::<Vec<_>>(),
        warnings
            .iter()
            .map(|d| (d.code.clone(), d.field.clone()))
            .collect::<Vec<_>>()
    );

    // A flow whose sub-flow is missing is refused at the ID; naming the flow just proposed, a
    // sub-flow still a proposal, it is written.
    let outer_block = |child: &str, hint: &str| {
        format!("steps:\n  - id: check\n    flow: {{id: \"{child}\"{hint}}}\n")
    };
    let outer = flow_2("site-round", &outer_block(MISSING_CHILD, ""));
    let error = refused(
        client
            .call(
                "proposal.create",
                json!({"root": "fixtures", "path": "flows/site-round.md", "content": outer}),
                Some("v2-outer"),
            )
            .await,
    );
    assert_eq!(error.code, "validation_failed");
    assert_eq!(
        error
            .diagnostics
            .iter()
            .map(|d| covering(d, &outer))
            .collect::<Vec<_>>(),
        [(
            "child_unresolved".to_owned(),
            "/run/steps/0/flow/id".to_owned(),
            quoted.clone()
        )]
    );
    assert!(!temp.root.join("flows").join("site-round.md").exists());
    let outer = ok(client
        .call(
            "proposal.create",
            json!({"root": "fixtures", "path": "flows/site-round.md", "content": flow_2("site-round", &outer_block(&flow_id, ""))}),
            Some("v2-outer"),
        )
        .await);
    assert_eq!(outer["command"]["review_state"], "proposed");
    assert_eq!(outer["diagnostics"], json!([]));
    let outer_id = outer["command"]["id"].as_str().unwrap().to_owned();
    // An update that leaves a stale name hint is written, with the hint's warning.
    let outer_path = temp.root.join("flows").join("site-round.md");
    let outer_bytes = fs::read(&outer_path).unwrap();
    let hinted = String::from_utf8(outer_bytes.clone()).unwrap().replace(
        &outer_block(&flow_id, ""),
        &outer_block(&flow_id, ", name: old-check"),
    );
    assert_ne!(hinted.as_bytes(), outer_bytes.as_slice());
    let updated = ok(client
        .call(
            "proposal.update",
            json!({"command": outer_id, "expected_revision": full_file_revision(&outer_bytes), "content": hinted}),
            Some("v2-outer-hint"),
        )
        .await);
    let warnings: Vec<Diagnostic> = serde_json::from_value(updated["diagnostics"].clone()).unwrap();
    assert_eq!(
        warnings
            .iter()
            .map(|d| covering(d, &hinted))
            .collect::<Vec<_>>(),
        [(
            "child_name_mismatch".to_owned(),
            "/run/steps/0/flow/name".to_owned(),
            "old-check".to_owned()
        )]
    );
    assert_eq!(updated["diagnostics"][0]["severity"], "warning");
    assert_eq!(fs::read_to_string(&outer_path).unwrap(), hinted);

    // Each is updated against its revision.
    let flow_bytes = fs::read(temp.root.join("flows").join("site-check.md")).unwrap();
    let mut updates = vec![
        (
            work_id.clone(),
            created[0].1.clone(),
            String::from_utf8(created[0].2.clone())
                .unwrap()
                .replace("/bin/echo", "/usr/bin/printf"),
        ),
        (
            service_id.clone(),
            created[1].1.clone(),
            String::from_utf8(created[1].2.clone())
                .unwrap()
                .replace("ready_timeout_seconds: 30", "ready_timeout_seconds: 20"),
        ),
    ];
    updates.push((
        flow_id.clone(),
        full_file_revision(&flow_bytes),
        String::from_utf8(flow_bytes.clone())
            .unwrap()
            .replace("name: old-name", "name: port-reader"),
    ));
    for (index, (command, revision, content)) in updates.iter().enumerate() {
        let updated = ok(client
            .call(
                "proposal.update",
                json!({"command": command, "expected_revision": revision, "content": content}),
                Some(&format!("v2-update-{index}")),
            )
            .await);
        assert_eq!(updated["command"]["id"], json!(command));
        assert_eq!(updated["command"]["review_state"], "proposed");
        assert_eq!(updated["diagnostics"], json!([]), "{command}");
        assert_eq!(
            updated["command"]["full_file_revision"],
            json!(full_file_revision(content.as_bytes()))
        );
    }
    let flow_path = temp.root.join("flows").join("site-check.md");
    assert_eq!(
        fs::read_to_string(&flow_path).unwrap(),
        updates[2].2,
        "the updated flow is on disk"
    );

    // An update that names a missing child is refused, naming it, and leaves the file as it was.
    let orphaned = updates[2].2.replace(&work_id, MISSING_CHILD);
    let error = refused(
        client
            .call(
                "proposal.update",
                json!({"command": flow_id, "expected_revision": full_file_revision(updates[2].2.as_bytes()), "content": orphaned}),
                Some("v2-orphaned"),
            )
            .await,
    );
    assert_eq!(error.code, "validation_failed");
    assert_eq!(
        error
            .diagnostics
            .iter()
            .map(|d| covering(d, &orphaned))
            .collect::<Vec<_>>(),
        [(
            "child_unresolved".to_owned(),
            "/run/steps/0/steps/0/command/id".to_owned(),
            quoted.clone()
        )]
    );
    assert_eq!(fs::read_to_string(&flow_path).unwrap(), updates[2].2);

    // A file without an ID of each kind is adopted, and a flow whose child nothing claims isn't.
    for (name, before) in &unadopted {
        let response = client
            .call(
                "proposal.adopt",
                json!({"root": "fixtures", "path": format!("{name}.md"), "expected_revision": full_file_revision(before)}),
                Some(&format!("v2-adopt-{name}")),
            )
            .await;
        let after = fs::read(temp.root.join(format!("{name}.md"))).unwrap();
        if *name == "orphan-flow" {
            let error = refused(response);
            assert_eq!(
                (error.code.as_str(), &error.details["reason"]),
                ("not_adoptable", &json!("invalid"))
            );
            let text = String::from_utf8(before.clone()).unwrap();
            assert_eq!(
                error
                    .diagnostics
                    .iter()
                    .map(|d| covering(d, &text))
                    .collect::<Vec<_>>(),
                [(
                    "child_unresolved".to_owned(),
                    "/run/steps/0/steps/0/command/id".to_owned(),
                    quoted.clone()
                )]
            );
            assert_eq!(
                error.diagnostics[0].spans[0].source,
                "fixtures/orphan-flow.md"
            );
            assert_eq!(&after, before);
            continue;
        }
        let adopted = ok(response);
        assert_eq!(adopted["command"]["name"], json!(name));
        assert_eq!(adopted["command"]["review_state"], "proposed", "{name}");
        assert_eq!(&remove_member(&after, "id").unwrap(), before, "{name}");
        let shown = ok(client
            .call(
                "command.show",
                json!({"command": adopted["command"]["id"]}),
                None,
            )
            .await);
        assert_eq!(shown["catalogue_state"], "valid", "{name}");
    }

    // Nothing ran.
    let history = ok(client.call("history.list", json!({}), None).await);
    assert!(
        history["items"]
            .as_array()
            .unwrap()
            .iter()
            .all(|item| item["kind"] == "proposal")
    );
    running.stop().await;
}

#[tokio::test]
async fn an_update_by_edits_and_every_result_reports_what_the_review_will() {
    let temp = Temp::new();
    {
        let mut store = temp.open_store();
        temp.register_root(&mut store);
    }
    let running = start_runtime(&temp).await;
    let mut client = Client::connect(&running.protocol_socket()).await;
    ok(client.authenticate(&temp.credential()).await);

    // A file whose env names a slot this Mac holds no secret for: the creation's result warns
    // about it, at that variable, located in the content as sent, as command.show does.
    let content = String::from_utf8(without_id("edited")).unwrap().replace(
        "timeout_seconds: 10\n",
        "timeout_seconds: 10\nenv:\n  KEY: {secret: api_key}\n",
    );
    let created = ok(client
        .call(
            "proposal.create",
            json!({"root": "fixtures", "path": "edited.md", "content": content}),
            Some("e-1"),
        )
        .await);
    assert!(created["advisories"].is_array(), "{created:?}");
    let slot_warning = |diagnostics: &Value| -> Value {
        diagnostics
            .as_array()
            .unwrap()
            .iter()
            .find(|d| d["code"] == "secret_slot_missing")
            .cloned()
            .unwrap_or_else(|| panic!("{diagnostics}"))
    };
    let warning = slot_warning(&created["diagnostics"]);
    assert_eq!(warning["severity"], "warning");
    assert_eq!(warning["field"], "/env/KEY");
    assert!(warning["message"].as_str().unwrap().contains("api_key"));
    let start = warning["spans"][0]["start"]["offset"].as_u64().unwrap() as usize;
    assert_eq!(warning["spans"][0]["source"], "request");
    assert!(content[start..].starts_with("KEY:"), "{warning}");
    let id = created["command"]["id"].as_str().unwrap().to_owned();
    let revision = created["command"]["full_file_revision"]
        .as_str()
        .unwrap()
        .to_owned();
    let shown = ok(client
        .call("command.show", json!({"command": id}), None)
        .await);
    assert_eq!(slot_warning(&shown["diagnostics"])["field"], "/env/KEY");

    // Edits replace exact text in the file at the expected revision, in order, and leave the
    // rest, the id line included, as it was.
    let path = temp.root.join("edited.md");
    let before = fs::read_to_string(&path).unwrap();
    let edited = ok(client
        .call(
            "proposal.update",
            json!({"command": id, "expected_revision": revision, "edits": [
                {"old": "Prints one word.", "new": "Prints one word, then stops."},
                {"old": "then stops.", "new": "then stops at once."},
            ]}),
            Some("e-2"),
        )
        .await);
    let after = fs::read_to_string(&path).unwrap();
    assert_eq!(
        after,
        before.replace("Prints one word.", "Prints one word, then stops at once.")
    );
    assert_eq!(edited["previous_revision"], json!(revision));
    assert!(edited["advisories"].is_array());
    assert_eq!(slot_warning(&edited["diagnostics"])["field"], "/env/KEY");
    let current = edited["command"]["full_file_revision"]
        .as_str()
        .unwrap()
        .to_owned();

    // Text that isn't there, or is there more than once, is refused at that edit, and nothing
    // is written.
    for (edits, reason, field) in [
        (
            json!([{"old": "Prints one word", "new": "x"}, {"old": "absent", "new": "y"}]),
            "edit_not_found",
            "/params/edits/1/old",
        ),
        (
            json!([{"old": "word", "new": "term"}]),
            "edit_not_unique",
            "/params/edits/0/old",
        ),
    ] {
        let error = refused(
            client
                .call(
                    "proposal.update",
                    json!({"command": id, "expected_revision": current, "edits": edits}),
                    Some(reason),
                )
                .await,
        );
        assert_eq!(error.code, "invalid_params", "{error:?}");
        assert_eq!(error.details["reason"], reason);
        assert_eq!(error.field.as_deref(), Some(field));
        assert_eq!(fs::read_to_string(&path).unwrap(), after);
    }
    // The revision is checked before any edit.
    let stale = refused(
        client
            .call(
                "proposal.update",
                json!({"command": id, "expected_revision": revision, "edits": [
                    {"old": "absent", "new": "y"}
                ]}),
                Some("e-stale"),
            )
            .await,
    );
    assert_eq!(stale.code, "revision_conflict");
    // Content and edits together, or neither, is refused.
    for params in [
        json!({"command": id, "expected_revision": current}),
        json!({"command": id, "expected_revision": current, "content": after,
               "edits": [{"old": "word", "new": "term"}]}),
    ] {
        let error = refused(client.call("proposal.update", params, Some("e-both")).await);
        assert_eq!(error.code, "invalid_params", "{error:?}");
    }
    // An edit that breaks the file is judged as content is.
    let invalid = refused(
        client
            .call(
                "proposal.update",
                json!({"command": id, "expected_revision": current, "edits": [
                    {"old": "name: edited\n", "new": ""}
                ]}),
                Some("e-invalid"),
            )
            .await,
    );
    assert_eq!(invalid.code, "validation_failed", "{invalid:?}");
    assert_eq!(fs::read_to_string(&path).unwrap(), after);
}

/// A version that needs no approval waits for no one, so its history never says a review is due.
#[tokio::test]
async fn history_says_which_proposals_need_no_approval() {
    let temp = Temp::new();
    {
        let mut store = temp.open_store();
        temp.register_root(&mut store);
    }
    let mut config = temp.config();
    config.unapproved = Some(crate::support::FakeUnapproved::new()
        as std::sync::Arc<dyn overcoil_runtime::unapproved::Platform>);
    let running = overcoil_runtime::serve::start(config).await.unwrap();
    let mut client = Client::connect(&running.protocol_socket()).await;
    ok(client.authenticate(&temp.credential()).await);
    for (name, risk) in [("quiet", "low"), ("loud", "high")] {
        let content = work_2(name).replace("risk: low", &format!("risk: {risk}"));
        ok(client
            .call(
                "proposal.create",
                json!({"root": "fixtures", "path": format!("{name}.md"), "content": content}),
                Some(&format!("create-{name}")),
            )
            .await);
    }
    let history = ok(client
        .call("history.list", json!({"kinds": ["proposal"]}), None)
        .await);
    let mut said: Vec<(&str, &str)> = history["items"]
        .as_array()
        .unwrap()
        .iter()
        .map(|item| {
            (
                item["summary"].as_str().unwrap(),
                item["state"].as_str().unwrap(),
            )
        })
        .collect();
    said.sort_unstable();
    assert_eq!(
        said,
        [
            ("Proposal loud is awaiting review.", "proposed"),
            ("Proposal quiet needs no approval.", "proposed"),
        ]
    );
    running.stop().await;
}
