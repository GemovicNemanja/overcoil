//! `overcoil mcp` driven over its stdio by a scripted MCP client, against a runtime in this
//! process: the first connection enrolls as kind `mcp` and the person's approval in the app
//! brings the full tool set with one `list_changed`; the agent reads, proposes and requests runs
//! through tools, a version 2 work command's with a `json` value included; nothing it sends approves, grants or confirms anything; a revocation answers
//! every later call; and an unreachable runtime is a tool result, not a fault. The person's side
//! runs on the approval endpoint behind a verifier that accepts this process as the app; the
//! adapter never reaches it.

#![cfg(debug_assertions)]

use crate::support;

use std::sync::Arc;
use std::time::{Duration, Instant};

use serde_json::{Value, json};

use overcoil_cli::Environment;
use overcoil_protocol::decisions::APPROVAL_ONLY;
use overcoil_protocol::ops::Capability;
use overcoil_store::invocation::Scope;
use overcoil_store::policy::Policy;
use support::mcp::{Mcp, app, approve, approve_with, body, pending, without_id};
use support::runtime::{AcceptingVerifier, Fixture};
use support::{base_command, cli, variant};

/// A version 2 work command taking a `json` value.
const SHAPED: &str = "---\novercoil: 2\nid: \"4b3a2c1d-0e9f-4a8b-9c7d-6e5f4a3b0301\"\nname: shaped\n\
    title: Shaped\nrisk: low\ncwd: /tmp\ntimeout_seconds: 30\nparams:\n  - name: shape\n    \
    type: json\n    schema: {type: object}\n---\n\n# Shaped\n\nReads a shape.\n\n## Run\n\n\
    ```argv\n[\"/usr/bin/true\"]\n```\n";

#[test]
fn an_agent_enrolls_proposes_and_runs_and_decides_nothing() {
    let mut fixture = Fixture::new();
    fixture.command(
        "base",
        &base_command(),
        Some((Policy::AllowScoped, Some(Scope::AnyValid))),
    );
    fixture.command(
        "shaped",
        SHAPED.as_bytes(),
        Some((Policy::AllowScoped, Some(Scope::AnyValid))),
    );
    fixture.peer_verifier = Arc::new(AcceptingVerifier);
    fixture.start();
    let mut mcp = Mcp::start(fixture.host());

    // The first connection: no credential, so the adapter begins enrolling itself, as kind mcp,
    // and offers only what a greeted session may call.
    let initialized = mcp.initialize();
    assert_eq!(initialized["result"]["protocolVersion"], "2025-11-25");
    assert!(
        initialized["result"]["instructions"]
            .as_str()
            .is_some_and(|text| !text.is_empty())
    );
    assert_eq!(
        mcp.tools(),
        ["client_enroll_status", "command_validate", "guidance_get"]
    );
    let (enrollment_id, code) = pending(&fixture, "mcp");
    let guidance = mcp.call("guidance_get", json!({}));
    let session = &body(&guidance)["result"]["session"];
    assert_eq!(session["enrollment"]["pairing_code"], code.as_str());
    assert_eq!(session["principal"], Value::Null);
    let waiting = mcp.call("client_enroll_status", json!({}));
    assert_eq!(body(&waiting)["result"]["state"], "awaiting_person");
    // The app sees the MCP client's claims as metadata: its kind and what clientInfo said.
    let request = app(&fixture)
        .pending_enrollments()
        .unwrap()
        .enrollments
        .into_iter()
        .find(|request| request.name == "mcp")
        .unwrap();
    assert_eq!(request.kind.as_str(), "mcp");
    assert_eq!(request.display_name, "Claude Code");
    assert_eq!(request.client_version, "2.1.273");
    assert_eq!(request.claimed_info["name"], "claude-code");

    // The person approves in the app; the next status reports it, and the list changes once.
    let principal_id = approve(&fixture, &enrollment_id);
    let approved = mcp.call("client_enroll_status", json!({"wait_ms": 0}));
    assert_eq!(body(&approved)["result"]["state"], "approved");
    let changes = mcp
        .messages()
        .iter()
        .filter(|message| message["method"] == "notifications/tools/list_changed")
        .count();
    assert_eq!(changes, 1);
    let tools = mcp.tools();
    for expected in [
        "command_list",
        "command_show",
        "command_source",
        "command_graph",
        "command_dependents",
        "proposal_create",
        "run_request",
        "run_status",
        "run_output",
        "run_steps",
        "run_cancel",
        "result_get",
        "artifact_list",
        "artifact_read",
        "example_list",
        "example_put",
        "example_remove",
        "verify_request",
        "verify_status",
        "doctor_report",
        "retention_show",
        "guidance_get",
        "command_validate",
    ] {
        assert!(
            tools.iter().any(|tool| tool == expected),
            "{expected}: {tools:?}"
        );
    }
    // Capabilities the person didn't grant offer nothing.
    assert!(
        !tools
            .iter()
            .any(|tool| tool == "doctor_probe" || tool == "app_open")
    );

    // The guidance comes as its contents, then the sections asked for, each a size a host shows.
    let contents = mcp.call("guidance_get", json!({}));
    assert_eq!(contents["result"]["isError"], false, "{contents}");
    let listed: Vec<String> = body(&contents)["result"]["contents"]
        .as_array()
        .unwrap()
        .iter()
        .map(|entry| entry["id"].as_str().unwrap().to_owned())
        .collect();
    assert!(listed.iter().any(|id| id == "limits"), "{listed:?}");
    assert_eq!(body(&contents)["result"]["sections"], json!([]));
    let profiles = mcp.call("profile_list", json!({}));
    assert_eq!(profiles["result"]["isError"], false, "{profiles}");
    assert!(
        body(&profiles)["result"]["items"]
            .as_array()
            .unwrap()
            .iter()
            .any(|item| item["name"] == "claude-code" && item["stored"] == false),
        "{profiles}"
    );
    for id in &listed {
        let one = mcp.call("guidance_get", json!({"sections": [id]}));
        assert_eq!(one["result"]["isError"], false, "{one}");
        let text = one["result"]["content"][0]["text"].as_str().unwrap();
        assert!(text.len() <= 32_768, "{id}: {} bytes", text.len());
        assert_eq!(body(&one)["result"]["sections"][0]["id"], id.as_str());
    }
    let unknown = mcp.call("guidance_get", json!({"sections": ["no_such_section"]}));
    assert_eq!(unknown["result"]["isError"], true, "{unknown}");
    assert_eq!(
        body(&unknown)["error"]["details"]["unknown_sections"],
        json!(["no_such_section"])
    );

    // The runtime's own log, which the kind's diagnostics.read reads.
    let log = mcp.call(
        "log_read",
        json!({"events": ["runtime_started"], "lines": 5}),
    );
    assert_eq!(log["result"]["isError"], false, "{log}");
    let entries = body(&log)["result"]["entries"].as_array().unwrap().clone();
    assert_eq!(entries.len(), 1, "{log}");
    assert_eq!(entries[0]["event"], "runtime_started");
    assert_eq!(entries[0]["level"], "info");
    // A count out of range never reaches the runtime: the input schema refuses it.
    let refused = mcp.call("log_read", json!({"lines": 0}));
    assert_eq!(refused["error"]["data"]["pointer"], "/lines", "{refused}");

    // Reading, validating and proposing.
    let retention = mcp.call("retention_show", json!({}));
    assert_eq!(retention["result"]["isError"], false, "{retention}");
    assert_eq!(
        body(&retention)["result"]["global"]["run_max_count"],
        100_000
    );
    let listed = mcp.call("command_list", json!({}));
    assert_eq!(listed["result"]["isError"], false, "{listed}");
    assert!(
        body(&listed)["result"]["items"]
            .as_array()
            .unwrap()
            .iter()
            .any(|item| item["name"] == "base-command")
    );
    let validated = mcp.call(
        "command_validate",
        json!({"content": String::from_utf8(base_command()).unwrap(), "source": "base.md"}),
    );
    assert_eq!(body(&validated)["result"]["valid"], true, "{validated}");
    assert!(body(&validated)["result"]["content"].is_string());
    let arguments = json!({
        "root": "fixtures",
        "path": "agent/fresh.md",
        "content": without_id("fresh"),
        "request_id": "p-1"
    });
    let created = mcp.call("proposal_create", arguments.clone());
    assert_eq!(created["result"]["isError"], false, "{created}");
    assert_eq!(body(&created)["request_id"], "p-1");
    assert_eq!(body(&created)["deduplicated"], false);
    assert_eq!(
        body(&created)["result"]["command"]["review_state"],
        "proposed"
    );
    let fresh = body(&created)["result"]["command"]["id"]
        .as_str()
        .unwrap()
        .to_owned();
    let replayed = mcp.call("proposal_create", arguments);
    assert_eq!(body(&replayed)["deduplicated"], true);
    assert!(
        body(&created)["result"]["advisories"].is_array(),
        "{created}"
    );

    // In a session, command_validate composes a flow with the commands the catalogue holds,
    // and warns about a slot this Mac holds no secret for.
    let flow = format!(
        "---\novercoil: 2\nname: wraps-fresh\ntitle: Wraps fresh\nrisk: low\ntimeout_seconds: 60\n---\n\n# Wraps fresh\n\n## Run\n\n```flow\nsteps:\n  - id: fresh\n    command: {{id: \"{fresh}\"}}\n```\n"
    );
    let composed = mcp.call(
        "command_validate",
        json!({"content": flow, "mode": "create"}),
    );
    assert_eq!(body(&composed)["result"]["valid"], true, "{composed}");
    let secret = without_id("keyed").replace(
        "timeout_seconds: 10\n",
        "timeout_seconds: 10\nenv:\n  KEY: {secret: api_key}\n",
    );
    let warned = mcp.call(
        "command_validate",
        json!({"content": secret, "mode": "create"}),
    );
    let warning = body(&warned)["result"]["diagnostics"]
        .as_array()
        .unwrap()
        .iter()
        .find(|d| d["code"] == "secret_slot_missing")
        .cloned();
    assert_eq!(
        warning.map(|w| w["field"].clone()),
        Some(json!("/env/KEY")),
        "{warned}"
    );

    // An update by edits changes exact text and keeps the rest of the file.
    let revision = body(&created)["result"]["command"]["full_file_revision"].clone();
    let edited = mcp.call(
        "proposal_update",
        json!({"command": fresh, "expected_revision": revision,
               "edits": [{"old": "Prints one word.", "new": "Prints one word, edited."}],
               "request_id": "p-2"}),
    );
    assert_eq!(edited["result"]["isError"], false, "{edited}");
    let source = mcp.call("command_source", json!({"command": fresh}));
    assert!(
        body(&source)["result"]["content"]
            .as_str()
            .unwrap()
            .contains("Prints one word, edited."),
        "{source}"
    );
    let unknown = mcp.call(
        "proposal_update",
        json!({"command": fresh,
               "expected_revision": body(&edited)["result"]["command"]["full_file_revision"],
               "edits": [{"old": "nowhere in the file", "new": "x"}],
               "request_id": "p-3"}),
    );
    assert_eq!(
        body(&unknown)["error"]["details"]["reason"],
        "edit_not_found"
    );

    // A proposal cannot run: the refusal is a tool result carrying the runtime's error.
    let refused = mcp.call(
        "run_request",
        json!({"command": fresh, "inputs": {"word": "hi"}, "expected_schema_digest": null,
               "request_id": "r-1"}),
    );
    assert_eq!(refused["result"]["isError"], true, "{refused}");
    assert_eq!(body(&refused)["error"]["code"], "not_approved");
    assert_eq!(body(&refused)["request_id"], "r-1");

    // The refusal is in the problem log, where the agent reads why it didn't run.
    let problems = mcp.call("problem_list", json!({"command": fresh}));
    assert_eq!(problems["result"]["isError"], false, "{problems}");
    let items = body(&problems)["result"]["items"]
        .as_array()
        .unwrap()
        .clone();
    assert_eq!(items.len(), 1, "{problems}");
    assert_eq!(items[0]["kind"], "run_rejected");
    assert_eq!(items[0]["code"], "not_approved");
    let problem = mcp.call(
        "problem_show",
        json!({"problem_id": items[0]["problem_id"]}),
    );
    assert_eq!(body(&problem)["result"]["problem"], items[0], "{problem}");

    // No name, and no argument, reaches a human decision.
    for op in APPROVAL_ONLY {
        let guessed = mcp.call(&op.replace('.', "_"), json!({"command": fresh}));
        assert_eq!(guessed["error"]["code"], -32602, "{op}");
    }
    for member in ["approve", "presence", "policy", "decision"] {
        let mut smuggled = json!({"command": fresh});
        smuggled[member] = json!(true);
        let refused = mcp.call("command_show", smuggled);
        assert_eq!(refused["error"]["code"], -32602, "{member}");
    }
    let shown = mcp.call("command_show", json!({"command": fresh}));
    assert_eq!(body(&shown)["result"]["review_state"], "proposed");

    // The approved command runs, and the agent reads its outcome.
    let requested = mcp.call(
        "run_request",
        json!({"command": "fixtures/base-command", "inputs": {"word": "hello"},
               "expected_schema_digest": null, "request_id": "r-2"}),
    );
    assert_eq!(requested["result"]["isError"], false, "{requested}");
    let run_id = body(&requested)["result"]["run_id"]
        .as_str()
        .unwrap()
        .to_owned();
    let started = Instant::now();
    loop {
        let status = mcp.call("run_status", json!({"run_id": run_id}));
        if body(&status)["result"]["run"]["state"] == "succeeded"
            || body(&status)["result"]["state"] == "succeeded"
        {
            break;
        }
        assert!(started.elapsed() < Duration::from_secs(20), "{status}");
        std::thread::sleep(Duration::from_millis(50));
    }
    // A version 2 work command is requested as any command is, a `json` input as its value.
    let shaped = mcp.call(
        "run_request",
        json!({"command": "shaped", "inputs": {"shape": {"size": 2}},
               "expected_schema_digest": null, "request_id": "r-3"}),
    );
    assert_eq!(shaped["result"]["isError"], false, "{shaped}");
    assert_eq!(body(&shaped)["result"]["state"], "queued");

    // A flow's step rows are a tool like any read; this run is no flow's.
    let steps = mcp.call("run_steps", json!({"run_id": run_id}));
    assert_eq!(steps["result"]["isError"], true, "{steps}");
    assert_eq!(body(&steps)["error"]["details"]["reason"], "not_a_flow");
    // So is a flow's graph and the flows that use a command; this command is no flow.
    let graph = mcp.call("command_graph", json!({"command": "base-command"}));
    assert_eq!(graph["result"]["isError"], true, "{graph}");
    assert_eq!(body(&graph)["error"]["details"]["reason"], "not_a_flow");
    let dependents = mcp.call("command_dependents", json!({"command": "base-command"}));
    assert_eq!(dependents["result"]["isError"], false, "{dependents}");
    assert_eq!(body(&dependents)["result"]["items"], json!([]));
    let output = mcp.call("run_output", json!({"run_id": run_id}));
    assert!(
        body(&output)["result"].to_string().contains("hello"),
        "{output}"
    );
    // The command writes no result file and has no saved examples: the process outcome is the
    // engine's, and the task outcome says only that no file was there.
    let result = mcp.call("result_get", json!({"run_id": run_id}));
    assert_eq!(result["result"]["isError"], false, "{result}");
    let result = &body(&result)["result"];
    assert_eq!(result["process_outcome"]["exit_code"], 0);
    assert_eq!(
        result["task_outcome"],
        json!({"status": null, "result_file": "missing"})
    );
    assert_eq!(result["result"], Value::Null);
    // It left no artifact, so the listing is empty.
    let artifacts = mcp.call("artifact_list", json!({"run_id": run_id}));
    assert_eq!(artifacts["result"]["isError"], false, "{artifacts}");
    assert_eq!(body(&artifacts)["result"]["items"], json!([]));

    // Revoked in the app: every later call answers with the revocation.
    app(&fixture)
        .revoke_client(&principal_id, None, None)
        .unwrap();
    for _ in 0..2 {
        let after = mcp.call("command_list", json!({}));
        assert_eq!(after["result"]["isError"], true, "{after}");
        assert_eq!(body(&after)["error"]["code"], "client_revoked");
    }
    assert!(mcp.tools().iter().any(|tool| tool == "command_list"));

    let stderr = mcp.stderr.text();
    let stdout = mcp.stdout.text();
    assert_eq!(mcp.finish(), 0);
    assert!(stderr.contains(&code), "the pairing code goes to stderr");
    let credential =
        std::fs::read_to_string(fixture.support.join("clients").join("mcp.json")).unwrap();
    let key: Value = serde_json::from_str(&credential).unwrap();
    let key = key["key"].as_str().unwrap();
    assert!(
        !stdout.contains(key) && !stderr.contains(key),
        "the key stays in its file"
    );
    fixture.stop();
}

#[test]
fn an_agent_reads_a_repair_package_only_once_the_person_shares_it() {
    let mut fixture = Fixture::new();
    fixture.command(
        "fail",
        &variant("0002", "fail-command", "[\"/usr/bin/false\"]"),
        Some((Policy::AllowScoped, Some(Scope::AnyValid))),
    );
    fixture.peer_verifier = Arc::new(AcceptingVerifier);
    fixture.start();
    let host = fixture.host();

    // The person's terminal runs the command and builds a package from its failure.
    let local = Environment {
        client: Some("local".to_owned()),
        run_context: None,
    };
    let run_id = cli(
        &["--json", "run", "fail-command", "--wait"],
        b"",
        &local,
        &host,
    )
    .document()
    .run_id
    .unwrap();
    let built = cli(&["--json", "repair", &run_id], b"", &local, &host).document();
    assert!(built.ok, "{built:?}");
    let package_id = built.result.unwrap()["repair_package_id"]
        .as_str()
        .unwrap()
        .to_owned();

    // An agent the person enrolled to read shared packages, and nothing more about them.
    let mut mcp = Mcp::start(fixture.host());
    mcp.initialize();
    let (enrollment_id, _) = pending(&fixture, "mcp");
    let principal_id = approve_with(&fixture, &enrollment_id, &[Capability::RepairReadShared]);
    mcp.call("client_enroll_status", json!({"wait_ms": 0}));
    let tools = mcp.tools();
    assert!(tools.iter().any(|tool| tool == "repair_get"), "{tools:?}");
    assert!(
        !tools.iter().any(|tool| tool == "repair_build"),
        "{tools:?}"
    );

    // Unshared, the package is not found; the agent can't share it itself.
    let unshared = mcp.call("repair_get", json!({"repair_package_id": package_id}));
    assert_eq!(unshared["result"]["isError"], true, "{unshared}");
    assert_eq!(body(&unshared)["error"]["code"], "not_found");
    assert_eq!(
        body(&unshared)["error"]["details"]["resource"],
        "repair_package"
    );
    let guessed = mcp.call(
        "decision_share_repair_package",
        json!({"repair_package_id": package_id, "principal_id": principal_id}),
    );
    assert_eq!(guessed["error"]["code"], -32602, "{guessed}");

    // The person shares it in the app; now the agent reads it, without who else may.
    let decided = app(&fixture)
        .share_repair_package(&package_id, &principal_id)
        .unwrap();
    assert_eq!(decided.shared_with, std::slice::from_ref(&principal_id));
    let shared = mcp.call("repair_get", json!({"repair_package_id": package_id}));
    assert_eq!(shared["result"]["isError"], false, "{shared}");
    let result = &body(&shared)["result"];
    assert_eq!(result["repair_package_id"], package_id.as_str());
    assert_eq!(result["run_id"], run_id.as_str());
    assert_eq!(result["package"]["run"]["state"], "failed");
    assert_eq!(result["shared_with"], Value::Null);
    assert_eq!(result["created_by"], Value::Null);
    assert_eq!(mcp.finish(), 0);
    fixture.stop();
}

/// `command_validate` judges version 2 content offline, alone, in both modes: a work command
/// is valid with the content as given for its canonical text, `file` mode reports a missing
/// `id` that `create` mode inserts, and a flow, whose children no other content resolves,
/// reports each as `child_unresolved` at its ID in the content as given.
#[test]
fn command_validate_judges_version_2_content_alone_in_both_modes() {
    let fixture = Fixture::new();
    let mut mcp = Mcp::start(fixture.host());
    mcp.initialize();
    // Creation content: the file without its `id` line.
    let drop_id = |file: &str| -> String {
        file.lines()
            .filter(|line| !line.starts_with("id: "))
            .map(|line| format!("{line}\n"))
            .collect()
    };
    let validate = |mcp: &mut Mcp, content: &str, mode: &str| -> Value {
        let answer = mcp.call(
            "command_validate",
            json!({"content": content, "mode": mode}),
        );
        assert_eq!(answer["result"]["isError"], false, "{answer}");
        body(&answer)["result"].clone()
    };

    let as_file = validate(&mut mcp, SHAPED, "file");
    assert_eq!(as_file["valid"], true, "{as_file}");
    assert_eq!(as_file["content"], SHAPED);
    let creation = drop_id(SHAPED);
    let missing = validate(&mut mcp, &creation, "file");
    assert_eq!(missing["valid"], false);
    assert_eq!(missing["diagnostics"][0]["field"], "/id");
    let created = validate(&mut mcp, &creation, "create");
    assert_eq!(created["valid"], true, "{created}");
    assert_eq!(created["content"], creation.as_str());

    let flow = "---\novercoil: 2\nid: \"4b3a2c1d-0e9f-4a8b-9c7d-6e5f4a3b0302\"\nname: wraps\n\
        title: Wraps\nrisk: low\ntimeout_seconds: 60\n---\n\n# Wraps\n\n## Run\n\n```flow\n\
        steps:\n  - id: shape\n    command: {id: \"4b3a2c1d-0e9f-4a8b-9c7d-6e5f4a3b0301\"}\n```\n";
    for (content, mode) in [(flow.to_owned(), "file"), (drop_id(flow), "create")] {
        let judged = validate(&mut mcp, &content, mode);
        assert_eq!(judged["valid"], false, "{judged}");
        assert_eq!(judged["content"], Value::Null);
        let diagnostics = judged["diagnostics"].as_array().unwrap();
        assert_eq!(diagnostics.len(), 1, "{diagnostics:?}");
        assert_eq!(diagnostics[0]["code"], "child_unresolved");
        let span = &diagnostics[0]["spans"][0];
        assert_eq!(span["source"], "request");
        let start = span["start"]["offset"].as_u64().unwrap() as usize;
        let end = span["end"]["offset"].as_u64().unwrap() as usize;
        assert_eq!(
            &content[start..end],
            "\"4b3a2c1d-0e9f-4a8b-9c7d-6e5f4a3b0301\"",
            "{mode}"
        );
    }
    assert_eq!(mcp.finish(), 0);
}

#[test]
fn an_unreachable_runtime_is_a_tool_result_and_offline_tools_still_work() {
    let fixture = Fixture::new();
    let mut mcp = Mcp::start(fixture.host());
    let initialized = mcp.initialize();
    assert!(initialized.get("result").is_some());
    assert_eq!(mcp.tools(), ["command_validate", "guidance_get"]);
    let listed = mcp.call("command_list", json!({}));
    assert_eq!(listed["result"]["isError"], true);
    let error = &body(&listed)["error"];
    assert_eq!(error["code"], "runtime_unavailable");
    assert_eq!(error["details"]["reason"], "socket_missing");
    assert_eq!(error["next_step"]["command"], Value::Null);
    let validated = mcp.call("command_validate", json!({"content": "not a command file"}));
    assert_eq!(body(&validated)["result"]["valid"], false);
    assert_eq!(body(&validated)["result"]["source"], "request");
    // Creation content: the file without its id, judged as the file proposal_create writes.
    let content = "---\novercoil: 1\nname: fresh\ntitle: Fresh\nrisk: low\ncwd: /tmp\n---\n\n## Run\n\n```argv\n[\"/usr/bin/true\"]\n```\n";
    let as_file = mcp.call("command_validate", json!({"content": content}));
    let as_file = &body(&as_file)["result"];
    assert_eq!(as_file["valid"], false);
    assert_eq!(as_file["diagnostics"][0]["field"], "/id");
    let created = mcp.call(
        "command_validate",
        json!({"content": content, "mode": "create"}),
    );
    assert_eq!(created["result"]["isError"], false);
    let created = &body(&created)["result"];
    assert_eq!(created["valid"], true);
    assert_eq!(created["diagnostics"], json!([]));
    let canonical = created["content"].as_str().unwrap();
    assert!(canonical.starts_with("---\novercoil: 1\nname: fresh\n"));
    assert!(!canonical.contains("\nid:"));
    let with_id = content.replace(
        "name: fresh",
        "id: \"4b3a2c1d-0e9f-4a8b-9c7d-6e5f4a3b2c1d\"\nname: fresh",
    );
    let refused = mcp.call(
        "command_validate",
        json!({"content": with_id, "mode": "create"}),
    );
    assert_eq!(refused["result"]["isError"], true, "{refused}");
    let error = &body(&refused)["error"];
    assert_eq!(error["code"], "invalid_params");
    assert_eq!(error["details"]["reason"], "id_present");
    assert_eq!(error["field"], "/params/content");
    let guidance = mcp.call("guidance_get", json!({}));
    assert_eq!(
        body(&guidance)["result"]["session"]["principal"],
        Value::Null
    );
    assert_eq!(mcp.finish(), 0);
}

/// Condition 8 end to end (`spec/policy/approval.md`, agents the person allows): an agent
/// connected over `overcoil mcp` without the person's grant asks to run a command that needs no
/// approval and gets a tool result naming `client_not_allowed`, while the command-line tool
/// runs the same command; once the person allows the agent with presence on the approval
/// endpoint, its run starts without approval.
#[test]
fn an_agent_runs_a_command_that_needs_no_approval_only_once_the_person_allows_it() {
    let mut fixture = Fixture::new();
    fixture.command("base", &base_command(), None);
    fixture.peer_verifier = Arc::new(AcceptingVerifier);
    fixture.unapproved = Some(Arc::new(support::runtime::Undisclaimed));
    fixture.start();
    let mut mcp = Mcp::start(fixture.host());
    mcp.initialize();
    let (enrollment_id, _) = pending(&fixture, "mcp");
    let principal_id = approve(&fixture, &enrollment_id);
    mcp.call("client_enroll_status", json!({"wait_ms": 0}));

    let listed = mcp.call("command_show", json!({"command": "base-command"}));
    assert_eq!(body(&listed)["result"]["needs_approval"], false, "{listed}");
    let refused = mcp.call(
        "run_request",
        json!({"command": "base-command", "inputs": {"word": "hi"},
               "expected_schema_digest": null, "request_id": "na-1"}),
    );
    assert_eq!(refused["result"]["isError"], true, "{refused}");
    assert_eq!(body(&refused)["error"]["code"], "not_approved");
    assert_eq!(
        body(&refused)["error"]["details"]["reason"],
        "client_not_allowed"
    );
    // Its next step is the Connections window, never reviewing the command.
    assert_eq!(
        body(&refused)["error"]["next_step"]["action"],
        "open_app",
        "{refused}"
    );

    // The command-line tool reads no grant.
    let local = Environment {
        client: Some("local".to_owned()),
        run_context: None,
    };
    let ran = cli(
        &[
            "--json",
            "run",
            "base-command",
            "--param",
            "word=hi",
            "--wait",
        ],
        b"",
        &local,
        &fixture.host(),
    );
    assert_eq!(ran.code, 0, "{:?}", ran.document());
    assert_eq!(ran.document().state.as_deref(), Some("succeeded"));

    // The person allows the agent in Connections, with presence.
    let decision = overcoil_protocol::decisions::CapabilityDecision {
        principal_id,
        capability: Capability::RunsWithoutApproval,
    };
    let mut app = app(&fixture);
    let issued = app
        .challenge_for(
            &overcoil_protocol::decisions::DecisionChallengeParams::grant_capability(
                decision.clone(),
            ),
        )
        .unwrap();
    let assertion = overcoil_protocol::presence::PresenceAssertion {
        presence_assertion: overcoil_protocol::presence::PRESENCE_ASSERTION_VERSION,
        challenge: issued.challenge.challenge,
        decision_fingerprint: issued.challenge.decision_fingerprint,
        method: overcoil_protocol::presence::PresenceMethod::Biometry,
        authenticated_at: issued.challenge.issued_at,
    };
    app.grant_capability(&decision, Some(assertion)).unwrap();

    let requested = mcp.call(
        "run_request",
        json!({"command": "base-command", "inputs": {"word": "hi"},
               "expected_schema_digest": null, "request_id": "na-2"}),
    );
    assert_eq!(requested["result"]["isError"], false, "{requested}");
    let run_id = body(&requested)["result"]["run_id"]
        .as_str()
        .unwrap()
        .to_owned();
    let started = Instant::now();
    loop {
        let status = mcp.call("run_status", json!({"run_id": run_id}));
        let run = &body(&status)["result"]["run"];
        if run["state"] == "succeeded" {
            assert_eq!(run["admission"], Value::Null, "it ran without approval");
            break;
        }
        assert!(started.elapsed() < Duration::from_secs(20), "{status}");
        std::thread::sleep(Duration::from_millis(50));
    }
}
