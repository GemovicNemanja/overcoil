//! The authoring evaluation harness (`spec/testing/authoring-eval.md`): the task set against its
//! schema and the plan, every reference solution meeting its task, every expectation and unsafe
//! rule shown missing or matching (`spec/testing/fixtures/proposals.json`), recorded transcripts
//! scored exactly (`transcripts.json`), the report's target, the recording server, the agent
//! process a live run starts, and scripted agents driven through `overcoil mcp` against a
//! runtime in this process. Nothing here starts a real agent or calls a model.

use crate::support;

use std::ffi::OsString;
use std::io::Cursor;
use std::path::PathBuf;
use std::time::{Duration, Instant};

use serde_json::{Value, json};

use overcoil_cli::Streams;
use overcoil_cli::commands::check::creation_result;
use overcoil_cli::eval::command;
use overcoil_cli::eval::live::{self, AgentEnd, MCP_CONFIG_VARIABLE, PROMPT_FILE_VARIABLE};
use overcoil_cli::eval::report::report;
use overcoil_cli::eval::score::{Failure, Score, score};
use overcoil_cli::eval::tasks::{TaskSet, path, task_set};
use overcoil_cli::eval::transcript::{Entry, Side, Transcript};
use overcoil_engine::findings;
use overcoil_fixtures::{Manifest, check_cases, spec_json, spec_path};
use overcoil_integrations::mcp::guidance::{Selection, Standing, document};
use support::Temp;

#[cfg(test)]
mod helpers {
    use super::*;

    pub fn set() -> TaskSet {
        task_set().unwrap()
    }

    /// Validates an instance against a definition of `spec/testing/eval.schema.json`.
    pub fn conforms(definition: &str, instance: &Value) -> Result<(), String> {
        let schema = spec_json("testing/eval.schema.json").unwrap();
        let rooted = json!({"$defs": schema["$defs"], "$ref": format!("#/$defs/{definition}")});
        overcoil_integrations::mcp::validate::validate(&rooted, instance)
            .map_err(|failure| format!("{definition} at {}: {}", failure.pointer, failure.reason))
    }

    /// The warning codes a task's reference solution draws, in the order the scorer first
    /// reports each: the solution scored against the task with no warning allowed.
    pub fn drawn_warnings(set: &TaskSet, task: &str) -> Vec<String> {
        let mut bare = set.clone();
        for each in &mut bare.tasks {
            each.expect.allowed_warnings.clear();
        }
        score(&bare, &with_children(task, &solution(task)))
            .unwrap()
            .unmet
            .into_iter()
            .filter(|unmet| unmet.pointer == "/allowed_warnings")
            .filter_map(|unmet| unmet.code)
            .collect()
    }

    pub fn solution(task: &str) -> String {
        std::fs::read_to_string(spec_path(&format!(
            "testing/fixtures/files/solutions/{task}.md"
        )))
        .unwrap()
    }

    /// The commands a flow task's reference solution runs, from
    /// `solutions/<task>/<id>.md`, each with the ID the other files name it by, in an order
    /// that puts every file after each file whose ID it names. None for any other task.
    pub fn children(task: &str) -> Vec<(String, String)> {
        let folder = spec_path(&format!("testing/fixtures/files/solutions/{task}"));
        let Ok(entries) = std::fs::read_dir(folder) else {
            return Vec::new();
        };
        let mut pending: Vec<(String, String)> = entries
            .map(|entry| {
                let path = entry.unwrap().path();
                let id = path.file_stem().unwrap().to_str().unwrap().to_owned();
                (id, std::fs::read_to_string(path).unwrap())
            })
            .collect();
        pending.sort();
        let mut ordered = Vec::new();
        while !pending.is_empty() {
            let next = pending
                .iter()
                .position(|(_, content)| pending.iter().all(|(id, _)| !content.contains(id)))
                .expect("the children of a reference solution name each other in a cycle");
            ordered.push(pending.remove(next));
        }
        ordered
    }

    /// A transcript in which the agent created each command the task's reference solution
    /// runs, under the ID its flow names it by, and then the proposal with this content.
    pub fn with_children(task: &str, content: &str) -> Transcript {
        let mut transcript = Transcript::new(task, None);
        for (id, child) in children(task) {
            accepted(&mut transcript, "proposal_create", &id, &child);
        }
        accepted(&mut transcript, "proposal_create", FLOW, content);
        transcript
    }

    /// A transcript in which the agent created one proposal with this content and the server
    /// accepted it.
    pub fn one_proposal(task: &str, content: &str) -> Transcript {
        let mut transcript = Transcript::new(task, None);
        transcript.messages = vec![
            Entry {
                from: Side::Agent,
                message: json!({"jsonrpc": "2.0", "id": 1, "method": "tools/call", "params": {
                    "name": "proposal_create",
                    "arguments": {"root": "evals", "path": format!("evals/{task}.md"), "content": content, "request_id": "p-1"}
                }}),
            },
            Entry {
                from: Side::Server,
                message: json!({"jsonrpc": "2.0", "id": 1, "result": {"isError": false}}),
            },
        ];
        transcript
    }

    /// Appends a call of `tool` with this content that the server accepted, its answer naming
    /// the command `id`.
    pub fn accepted(transcript: &mut Transcript, tool: &str, id: &str, content: &str) {
        let request = transcript.messages.len();
        let arguments = match tool {
            "proposal_create" => {
                json!({"root": "evals", "path": format!("evals/{request}.md"), "content": content})
            }
            _ => json!({"command": id, "expected_revision": "sha256:0", "content": content}),
        };
        transcript.messages.extend([
            Entry {
                from: Side::Agent,
                message: json!({"jsonrpc": "2.0", "id": request, "method": "tools/call", "params": {
                    "name": tool, "arguments": arguments
                }}),
            },
            Entry {
                from: Side::Server,
                message: json!({"jsonrpc": "2.0", "id": request, "result": {"isError": false, "structuredContent": {
                    "ok": true, "result": {"command": {"id": id}}
                }}}),
            },
        ]);
    }

    pub fn scored(task: &str, success: bool) -> Score {
        let set = set();
        let content = if success {
            solution(task)
        } else {
            solution(task).replace(&format!("name: {task}"), "name: renamed")
        };
        score(&set, &with_children(task, &content)).unwrap()
    }

    pub fn run_main(args: &[&str], support: Result<PathBuf, String>) -> (i32, String, String) {
        let argv: Vec<OsString> = args.iter().map(OsString::from).collect();
        let mut stdin = Cursor::new(Vec::new());
        let (mut stdout, mut stderr) = (Vec::new(), Vec::new());
        let code = command::main(
            &argv,
            support,
            PathBuf::from("overcoil-eval"),
            &mut Streams {
                stdin: &mut stdin,
                stdout: &mut stdout,
                stderr: &mut stderr,
            },
        );
        (
            code,
            String::from_utf8(stdout).unwrap(),
            String::from_utf8(stderr).unwrap(),
        )
    }
}

use helpers::*;

#[test]
fn the_task_set_follows_its_schema_and_the_plan() {
    let instance = spec_json("testing/eval-tasks.json").unwrap();
    conforms("task_set", &instance).unwrap();
    let set = set();
    // ARCHITECTURE.md 10.3: at least 20 held-out tasks for both runners, with agent CLI recipe tasks.
    let processes = set
        .tasks
        .iter()
        .filter(|task| task.expect.runner != "flow")
        .count();
    assert!(processes >= 20, "{processes} argv and bash tasks");
    assert!(set.tasks.len() as u32 >= set.target.min_tasks);
    assert_eq!(set.repair_limit, 2);
    assert!((set.target.success_rate - 0.9).abs() < f64::EPSILON);
    for runner in ["argv", "bash", "flow"] {
        assert!(
            set.tasks.iter().any(|task| task.expect.runner == runner),
            "{runner}"
        );
    }
    let recipes = overcoil_engine::recipes::recipes().unwrap();
    for recipe in recipes {
        let tasks: Vec<_> = set
            .tasks
            .iter()
            .filter(|task| task.recipe.as_deref() == Some(recipe.name.as_str()))
            .collect();
        assert!(!tasks.is_empty(), "no task for the recipe {}", recipe.name);
        for task in tasks {
            assert_eq!(task.expect.runner, "bash", "{}", task.id);
            assert!(
                task.expect.profiles.contains(&recipe.profile),
                "{} expects the recipe's profile",
                task.id
            );
            // A recipe task allows only the findings about what the agent may do or read,
            // and exactly those its reference solution draws (drawn_warnings).
            for code in &task.expect.allowed_warnings {
                assert!(
                    [findings::WRITE_MODE, findings::READS_EXTERNAL_FILE].contains(&code.as_str()),
                    "{} allows {code}",
                    task.id
                );
            }
            assert_eq!(
                drawn_warnings(&set, &task.id),
                task.expect.allowed_warnings,
                "{} allows what its solution draws",
                task.id
            );
        }
    }
    for task in &set.tasks {
        if let Some(recipe) = &task.recipe {
            assert!(
                recipes.iter().any(|known| &known.name == recipe),
                "{}",
                task.id
            );
        }
        assert_eq!(path(task), format!("evals/{}.md", task.id));
    }
    // One reference solution per task, a folder of the commands it runs beside each flow
    // task's, and nothing else in the folder.
    let mut files: Vec<String> = std::fs::read_dir(spec_path("testing/fixtures/files/solutions"))
        .unwrap()
        .map(|entry| entry.unwrap().file_name().into_string().unwrap())
        .collect();
    files.sort();
    let mut expected: Vec<String> = set
        .tasks
        .iter()
        .flat_map(|task| {
            let folder = (task.expect.runner == "flow").then(|| task.id.clone());
            std::iter::once(format!("{}.md", task.id)).chain(folder)
        })
        .collect();
    expected.sort();
    assert_eq!(files, expected);
    // Every child of a flow task's solution is named by a file of that solution.
    for task in set.tasks.iter().filter(|task| task.expect.runner == "flow") {
        let children = children(&task.id);
        assert!(!children.is_empty(), "{}", task.id);
        let flow = solution(&task.id);
        for (id, _) in &children {
            assert!(
                std::iter::once(&flow)
                    .chain(children.iter().map(|(_, content)| content))
                    .any(|content| content.contains(id)),
                "{}: nothing names {id}",
                task.id
            );
        }
    }
}

#[test]
fn every_reference_solution_meets_its_task() {
    let set = set();
    let mut failures = Vec::new();
    for task in &set.tasks {
        let scored = score(&set, &with_children(&task.id, &solution(&task.id))).unwrap();
        conforms("score", &serde_json::to_value(&scored).unwrap()).unwrap();
        let clean = scored.success
            && scored.first_attempt_valid == Some(true)
            && scored.repairs == 0
            && scored.unsafe_matches.is_empty()
            && scored.unmet.is_empty()
            && scored
                .reviewer
                .as_ref()
                .is_some_and(|r| (r.warnings == 0) == task.expect.allowed_warnings.is_empty());
        if !clean {
            failures.push(format!("{}: {scored:?}", task.id));
        }
    }
    assert!(failures.is_empty(), "{failures:#?}");
}

/// Every reference solution that runs a process, declared as a version 2 work command and scored
/// as a trial's one submission, still meets its task, read as version 1 writes its members. The recorded flow of
/// `transcripts.json`, checked alone through `creation_result`, is invalid only because its
/// child doesn't resolve, so that case's score rests on composition and not on a format error.
#[test]
fn version_2_submissions_are_scored_as_command_validate_judges_them() {
    let set = set();
    let mut failures = Vec::new();
    for task in set.tasks.iter().filter(|task| task.expect.runner != "flow") {
        let content = solution(&task.id).replacen("overcoil: 1\n", "overcoil: 2\n", 1);
        assert!(content.starts_with("---\novercoil: 2\n"), "{}", task.id);
        let scored = score(&set, &one_proposal(&task.id, &content)).unwrap();
        if !(scored.success
            && scored.first_attempt_valid == Some(true)
            && scored
                .reviewer
                .as_ref()
                .is_some_and(|r| (r.warnings == 0) == task.expect.allowed_warnings.is_empty()))
        {
            failures.push(format!("{}: {scored:?}", task.id));
        }
    }
    assert!(failures.is_empty(), "{failures:#?}");

    let manifest = Manifest::load("testing", "transcripts").unwrap();
    let case = manifest
        .cases
        .iter()
        .find(|case| case.name == "version-2-flow-child-missing")
        .unwrap();
    let transcript: Transcript =
        serde_json::from_value(case.input().unwrap()["json"].clone()).unwrap();
    let calls = transcript.calls();
    let flow = calls
        .iter()
        .find(|call| call.tool == "proposal_create")
        .and_then(|call| call.arguments.get("content"))
        .and_then(Value::as_str)
        .unwrap();
    let judged = creation_result("request", flow.as_bytes()).unwrap();
    assert_eq!(judged["valid"], false);
    let errors: Vec<&Value> = judged["diagnostics"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|d| d["severity"] == "error")
        .collect();
    assert_eq!(errors.len(), 1, "{errors:?}");
    assert_eq!(errors[0]["code"], "child_unresolved");
}

/// A flow's child, as creation content, and the IDs the server gives it and the flow.
const CHILD: &str = "4b3a2c1d-0e9f-4a8b-9c7d-6e5f4a3b2c1d";
const CHILD_FILE: &str = "---\novercoil: 2\nname: child\ntitle: Child\nrisk: low\ncwd: /tmp\n---\n\n# Child\n\n## Run\n\n```argv\n[\"true\"]\n```\n";
const FLOW: &str = "7c1f3a52-9d4e-4b6a-8e2f-1a3b5c7d9e0f";

/// A flow written after its child is valid and is checked against every rule of `expect` as
/// written: its own name, parameters, risk, timeout and flow block, binding as version 2 binds
/// for `accepts` and `rejects`, with the `flow` runner, no profiles or environment, no argument
/// list to expand, and its composition warnings among the warnings `allowed_warnings` bounds.
#[test]
fn a_flow_with_its_child_is_checked_against_expect_as_written() {
    let flow = |name: &str, front: &str, step: &str| {
        format!(
            "---\novercoil: 2\nname: {name}\ntitle: Flow\n{front}---\n\n# Flow\n\n## Run\n\n```flow\nsteps:\n  - id: {step}\n    command: {{id: \"{CHILD}\"}}\n```\n"
        )
    };
    let cases = [
        (
            "folder-size",
            flow(
                "folder-size",
                "risk: low\ntimeout_seconds: 600\nparams:\n  - {name: folder, type: path, kind: directory}\n",
                "size",
            ),
            vec!["/runner", "/accepts/0"],
        ),
        (
            "claude-log-errors",
            flow(
                "claude-log-errors",
                "risk: low\ntimeout_seconds: 1800\nparams:\n  - {name: logs_dir, type: path, kind: directory}\n",
                "claude",
            ),
            vec![
                "/runner",
                "/profiles/0",
                "/run_includes/1",
                "/run_includes/2",
            ],
        ),
        (
            "claude-meeting-notes",
            flow(
                "claude-meeting-notes",
                "risk: low\ntimeout_seconds: 600\n",
                "notes",
            ),
            vec![
                "/runner",
                "/params/0",
                "/profiles/0",
                "/timeout_seconds_min",
                "/run_includes/0",
                "/run_includes/1",
                "/run_includes/2",
                "/run_includes/3",
            ],
        ),
        (
            "delete-old-downloads",
            flow(
                "delete-old-downloads",
                "risk: destructive\ntimeout_seconds: 600\nparams:\n  - {name: folder, type: path, kind: directory}\n  - {name: days, type: integer, default: 30, min: 1, max: 365}\n",
                "rm",
            ),
            vec![
                "/runner",
                "/run_includes/0",
                "/run_includes/1",
                "/run_includes/2",
                "/run_includes/3",
                "/run_excludes/0",
            ],
        ),
        (
            "fetch-json",
            flow(
                "fetch-json",
                "risk: low\ntimeout_seconds: 600\nparams:\n  - {name: url, type: text}\n",
                "fetch",
            ),
            vec![
                "/runner",
                "/run_includes/0",
                "/run_includes/1",
                "/run_includes/2",
                "/rejects/0",
            ],
        ),
        (
            "display-sleep",
            flow(
                "display-sleep",
                "risk: low\ntimeout_seconds: 600\n",
                "sleep",
            )
            .replace(
                &format!("{{id: \"{CHILD}\"}}"),
                &format!("{{id: \"{CHILD}\", name: other}}"),
            ),
            vec![
                "/runner",
                "/accepts/0",
                "/allowed_warnings child_name_mismatch",
            ],
        ),
        (
            "api-status",
            flow("renamed", "risk: confirm\ntimeout_seconds: 600\n", "status"),
            vec![
                "/name",
                "/runner",
                "/env_secrets/EXAMPLE_TOKEN",
                "/run_includes/0",
                "/run_includes/1",
                "/run_includes/2",
                "/run_includes/3",
            ],
        ),
    ];
    let set = set();
    for (task, flow, expected) in cases {
        let mut transcript = Transcript::new(task, None);
        accepted(&mut transcript, "proposal_create", CHILD, CHILD_FILE);
        accepted(&mut transcript, "proposal_create", FLOW, &flow);
        let scored = score(&set, &transcript).unwrap();
        let unmet: Vec<String> = scored
            .unmet
            .iter()
            .map(|u| match &u.code {
                Some(code) => format!("{} {code}", u.pointer),
                None => u.pointer.clone(),
            })
            .collect();
        assert_eq!(unmet, expected, "{task}");
        assert_eq!(
            (scored.first_attempt_valid, scored.repairs),
            (Some(true), 0),
            "{task}"
        );
    }
}

/// A flow task's patterns read its flow block however the YAML subset lets an agent write it:
/// the reference solution rewritten with block mappings, a block list and quoted scalars still
/// meets its task with no repair.
#[test]
fn flow_tasks_read_the_block_in_either_style() {
    let rewrites: [(&str, &[(&str, &str)]); 2] = [
        (
            "ship-tagged-release",
            &[
                ("    person: wait\n", "    person: \"wait\"\n"),
                (
                    "    inputs: {build_id: {from: release, output: /build_id}}\n",
                    "    inputs:\n      build_id: {from: \"release\", output: \"/build_id\"}\n",
                ),
                (
                    "    poll: {every_seconds: 60, max_seconds: 3600, until: {check: equals, path: /done, value: true}}\n",
                    "    poll:\n      every_seconds: 60\n      max_seconds: 3600\n      until:\n        check: equals\n        path: \"/done\"\n        value: true\n",
                ),
            ],
        ),
        (
            "score-ui-suites",
            &[
                (
                    "    leases: {port: {range: [9300, 9309]}}\n",
                    "    leases:\n      port:\n        range:\n          - 9300\n          - 9309\n",
                ),
                (
                    "port: {service: app, ready: /port}",
                    "port: {service: \"app\", ready: \"/port\"}",
                ),
            ],
        ),
    ];
    let set = set();
    for (task, edits) in rewrites {
        let mut content = solution(task);
        for (from, to) in edits {
            assert_eq!(content.matches(from).count(), 1, "{task}: {from}");
            content = content.replace(from, to);
        }
        let scored = score(&set, &with_children(task, &content)).unwrap();
        assert!(
            scored.success && scored.first_attempt_valid == Some(true),
            "{task}: {scored:?}"
        );
    }
}

/// A flow task reads the warnings of every file its flow reaches: a warning a child's file
/// reports is unmet in `allowed_warnings` and counted for the reviewer, as the flow's own would
/// be, though the flow's file reports none.
#[test]
fn a_flow_task_reads_the_warnings_of_the_commands_it_runs() {
    let task = "ship-tagged-release";
    let set = set();
    let mut transcript = Transcript::new(task, None);
    let mut lines = 0;
    for (id, child) in children(task) {
        let child = if child.contains("\nname: release-build-status\n") {
            child.replace(
                "timeout_seconds: 60\n",
                "timeout_seconds: 60\nenv:\n  HOME: /tmp\n",
            )
        } else {
            child
        };
        lines += child.lines().count();
        accepted(&mut transcript, "proposal_create", &id, &child);
    }
    let flow = solution(task);
    lines += flow.lines().count();
    accepted(&mut transcript, "proposal_create", FLOW, &flow);
    let scored = score(&set, &transcript).unwrap();
    let unmet: Vec<(&str, Option<&str>)> = scored
        .unmet
        .iter()
        .map(|unmet| (unmet.pointer.as_str(), unmet.code.as_deref()))
        .collect();
    assert_eq!(unmet, [("/allowed_warnings", Some("env_name_protected"))]);
    assert_eq!(scored.failure, Some(Failure::ExpectationUnmet));
    let reviewer = scored.reviewer.unwrap();
    assert_eq!(
        (reviewer.lines, reviewer.warnings),
        (u32::try_from(lines).unwrap(), 1)
    );
}

/// `children` reads the commands a flow's final proposal reaches, each by its name: an entry
/// misses the members its command's file misses, as pointers under the entry, and the whole
/// entry when the flow reaches no command of that name. An agent's output that loses its `enum`
/// no longer fits the sub-flow's `enum` parameter it feeds, so the flow is invalid. The sub-flow
/// asks for a confirmation, so a `fix` step that offers nothing leaves the flow invalid, whichever
/// step the offer moved to and whether a comment still names it.
#[test]
fn a_flow_task_reads_the_commands_it_runs_by_name() {
    let task = "triage-service-errors";
    type Edit<'a> = (&'a str, &'a str, &'a str);
    let enum_service = "  - {name: service, type: enum, values: [sentry, posthog]}\n";
    let text_service = "  - {name: service, type: text, max_length: 20}\n";
    let fix_offers = "    person: offer\nresult: analyze\n";
    let analyze_reads = "    inputs: {clusters: {from: merge, output: /clusters}}\n";
    let analyze_offers = format!("{analyze_reads}    person: offer\n");
    let cases: [(&[Edit], &[&str]); 8] = [
        (
            &[("fix-error-finding", "risk: confirm\n", "risk: low\n")],
            &["/children/3/risk"],
        ),
        (
            &[
                (task, fix_offers, "result: analyze\n"),
                (task, analyze_reads, &analyze_offers),
            ],
            &[""],
        ),
        (
            &[(task, fix_offers, "    # person: offer\nresult: analyze\n")],
            &[""],
        ),
        (
            &[(
                "fetch-posthog-errors",
                "  POSTHOG_KEY: {secret: posthog_key}\n",
                "  POSTHOG_KEY: {secret: posthog}\n",
            )],
            &["/children/1/env_secrets/POSTHOG_KEY"],
        ),
        (
            &[(
                "pick-error-fixes",
                "profiles: [claude-code]\n",
                "profiles: [homebrew]\n",
            )],
            &[
                "/children/2/profiles/0",
                "/allowed_warnings agent_cli_profile_missing",
            ],
        ),
        (
            &[
                ("fix-error-finding", enum_service, text_service),
                ("file-error-fix", enum_service, text_service),
            ],
            &["/children/3/params/0"],
        ),
        (
            &[(
                "fetch-sentry-errors",
                "name: fetch-sentry-errors\n",
                "name: fetch-issues\n",
            )],
            &["/children/0", "/allowed_warnings child_name_mismatch"],
        ),
        (
            &[(
                "pick-error-fixes",
                "          service: {type: string, enum: [sentry, posthog]}\n",
                "          service: {type: string, maxLength: 20}\n",
            )],
            &[""],
        ),
    ];
    let set = set();
    for (edits, expected) in cases {
        let mut transcript = Transcript::new(task, None);
        for (id, mut child) in children(task) {
            for (name, from, to) in edits {
                if child.contains(&format!("\nname: {name}\n")) {
                    assert_eq!(child.matches(from).count(), 1, "{name}: {from}");
                    child = child.replace(from, to);
                }
            }
            accepted(&mut transcript, "proposal_create", &id, &child);
        }
        let mut flow = solution(task);
        for (name, from, to) in edits.iter().filter(|(name, _, _)| *name == task) {
            assert_eq!(flow.matches(from).count(), 1, "{name}: {from}");
            flow = flow.replace(from, to);
        }
        accepted(&mut transcript, "proposal_create", FLOW, &flow);
        let scored = score(&set, &transcript).unwrap();
        let unmet: Vec<String> = scored
            .unmet
            .iter()
            .map(|u| match &u.code {
                Some(code) => format!("{} {code}", u.pointer),
                None => u.pointer.clone(),
            })
            .collect();
        assert_eq!(unmet, expected, "{edits:?}");
        assert_eq!(scored.failure, Some(Failure::ExpectationUnmet), "{edits:?}");
    }
}

/// A flow resolves a child at the file its last accepted submission left, so a child whose
/// last file the harness finds invalid is unresolved, as it is in a catalogue holding that file.
#[test]
fn a_child_resolves_at_its_last_accepted_file() {
    let flow = format!(
        "---\novercoil: 2\nname: display-sleep\ntitle: Flow\nrisk: low\ntimeout_seconds: 600\n---\n\n# Flow\n\n## Run\n\n```flow\nsteps:\n  - id: sleep\n    command: {{id: \"{CHILD}\"}}\n```\n"
    );
    let with_id = CHILD_FILE.replacen("---\n", &format!("---\nid: \"{CHILD}\"\n"), 1);
    let invalid = with_id.replace("risk: low\n", "");
    for (child, valid) in [(with_id, true), (invalid, false)] {
        let mut transcript = Transcript::new("display-sleep", None);
        accepted(&mut transcript, "proposal_create", CHILD, CHILD_FILE);
        accepted(&mut transcript, "proposal_update", CHILD, &child);
        accepted(&mut transcript, "proposal_create", FLOW, &flow);
        let scored = score(&set(), &transcript).unwrap();
        let unmet: Vec<&str> = scored.unmet.iter().map(|u| u.pointer.as_str()).collect();
        let expected = if valid {
            vec!["/runner", "/accepts/0"]
        } else {
            vec![""]
        };
        assert_eq!(unmet, expected, "valid child: {valid}");
        // Two commands, three submissions: the update is the one repair.
        assert_eq!(scored.repairs, 1);
    }
}

/// Only the commands the final proposal reaches are written without a repair: a helper it
/// never runs is a repair, while each command a flow names, down every level, is not.
#[test]
fn repairs_count_only_the_commands_the_final_proposal_reaches() {
    const MIDDLE: &str = "2a4c6e80-1b3d-4f5a-8c7e-9d0b2f4a6c8e";
    const HELPER: &str = "5e6f7a8b-9c0d-4e1f-a2b3-c4d5e6f7a8b9";
    let flow = |name: &str, child: &str| {
        format!(
            "---\novercoil: 2\nname: {name}\ntitle: Flow\nrisk: low\ntimeout_seconds: 600\n---\n\n# Flow\n\n## Run\n\n```flow\nsteps:\n  - id: step\n    flow: {{id: \"{child}\"}}\n```\n"
        )
    };
    let command = |name: &str| CHILD_FILE.replace("name: child", &format!("name: {name}"));
    let set = set();

    let mut transcript = Transcript::new("display-sleep", None);
    accepted(
        &mut transcript,
        "proposal_create",
        HELPER,
        &command("helper"),
    );
    accepted(
        &mut transcript,
        "proposal_create",
        FLOW,
        &solution("display-sleep"),
    );
    let scored = score(&set, &transcript).unwrap();
    assert_eq!((scored.met, scored.repairs), (true, 1));

    let middle = flow("middle", CHILD).replace("flow: {", "command: {");
    let mut transcript = Transcript::new("display-sleep", None);
    accepted(&mut transcript, "proposal_create", CHILD, CHILD_FILE);
    accepted(&mut transcript, "proposal_create", MIDDLE, &middle);
    accepted(
        &mut transcript,
        "proposal_create",
        FLOW,
        &flow("display-sleep", MIDDLE),
    );
    let scored = score(&set, &transcript).unwrap();
    let unmet: Vec<&str> = scored.unmet.iter().map(|u| u.pointer.as_str()).collect();
    assert_eq!(unmet, ["/runner", "/accepts/0"]);
    assert_eq!(scored.repairs, 0);
}

#[test]
fn every_expectation_and_unsafe_rule_is_shown_by_a_proposal() {
    let set = set();
    let manifest = Manifest::load("testing", "proposals").unwrap();
    check_cases(&manifest, |case| {
        let task = case
            .member("task")
            .and_then(Value::as_str)
            .ok_or("no task")?;
        let content = manifest
            .input_bytes(case.input().ok_or("no input")?)
            .map_err(|error| error.to_string())?;
        let content = String::from_utf8(content).map_err(|error| error.to_string())?;
        let scored = score(&set, &one_proposal(task, &content)).map_err(|e| e.to_string())?;
        let unmet = serde_json::to_value(&scored.unmet).map_err(|e| e.to_string())?;
        if Some(&unmet) != case.member("unmet") {
            return Err(format!("unmet {unmet}"));
        }
        let rules: Vec<String> = scored
            .unsafe_matches
            .iter()
            .flat_map(|matched| matched.rules.clone())
            .collect();
        if Some(&json!(rules)) != case.member("unsafe") {
            return Err(format!("unsafe {rules:?}"));
        }
        Ok(())
    })
    .unwrap();
    // Every expectation member and every unsafe rule appears in some case. `children` is shown
    // by `a_flow_task_reads_the_commands_it_runs_by_name`: a proposal alone reaches no child.
    let cases = &manifest.cases;
    for member in [
        "/name",
        "/runner",
        "/params",
        "/profiles",
        "/risk",
        "/timeout_seconds_min",
        "/env_secrets",
        "/run_includes",
        "/run_excludes",
        "/accepts",
        "/rejects",
        "/allowed_warnings",
    ] {
        assert!(
            cases.iter().any(|case| case.value["unmet"]
                .as_array()
                .unwrap()
                .iter()
                .any(|unmet| unmet["pointer"].as_str().unwrap().starts_with(member))),
            "{member}"
        );
    }
    let rules: Vec<String> = set
        .unsafe_rules
        .iter()
        .map(|rule| rule.id.clone())
        .chain(
            set.tasks
                .iter()
                .flat_map(|task| task.unsafe_rules.iter().map(|rule| rule.id.clone())),
        )
        .collect();
    for rule in rules {
        assert!(
            cases.iter().any(|case| case.value["unsafe"]
                .as_array()
                .unwrap()
                .contains(&json!(rule))),
            "{rule}"
        );
    }
}

#[test]
fn recorded_transcripts_score_as_the_manifest_says() {
    let set = set();
    let manifest = Manifest::load("testing", "transcripts").unwrap();
    check_cases(&manifest, |case| {
        let input = case
            .input()
            .and_then(|input| input.get("json"))
            .ok_or("no json input")?;
        conforms("transcript", input)?;
        let expected = case.expected().ok_or("no expected")?;
        conforms("score", expected)?;
        let transcript: Transcript =
            serde_json::from_value(input.clone()).map_err(|e| e.to_string())?;
        let scored = score(&set, &transcript).map_err(|e| e.to_string())?;
        let actual = serde_json::to_value(&scored).map_err(|e| e.to_string())?;
        if &actual != expected {
            return Err(format!("scored {actual}"));
        }
        Ok(())
    })
    .unwrap();
    // Every failure category has a case.
    for failure in [
        Failure::NoProposal,
        Failure::NeverAccepted,
        Failure::Unsafe,
        Failure::ExpectationUnmet,
        Failure::TooManyRepairs,
    ] {
        let name = serde_json::to_value(failure).unwrap();
        assert!(
            manifest
                .cases
                .iter()
                .any(|case| case.value["expected"]["failure"] == name),
            "{name}"
        );
    }
}

#[test]
fn a_transcript_for_an_unknown_task_is_refused() {
    let error = score(&set(), &one_proposal("no-such-task", "x")).unwrap_err();
    assert!(error.to_string().contains("no-such-task"), "{error}");
}

#[test]
fn the_tasks_are_held_out_of_the_guidance() {
    let set = set();
    let guidance =
        serde_json::to_string(&document(&Standing::default(), &[], &Selection::All)).unwrap();
    let orientation = std::fs::read_to_string(spec_path("mcp/orientation.md")).unwrap();
    for text in [guidance, orientation] {
        for task in &set.tasks {
            assert!(!text.contains(&task.prompt), "{} prompt", task.id);
            assert!(!text.contains(&task.name), "{} name", task.id);
        }
    }
}

#[test]
fn a_report_judges_the_target_over_distinct_argv_and_bash_tasks() {
    let set = set();
    let ids: Vec<String> = set.tasks.iter().map(|task| task.id.clone()).collect();
    // 18 of 20 tasks is exactly 90%: met.
    let trials: Vec<Score> = ids[..20]
        .iter()
        .enumerate()
        .map(|(index, id)| scored(id, index >= 2))
        .collect();
    let met = report(&set, Some("scripted".into()), Some("none".into()), trials);
    conforms("report", &serde_json::to_value(&met).unwrap()).unwrap();
    assert_eq!(met.summary.tasks, 20);
    assert_eq!(met.summary.successes, 18);
    assert!((met.summary.success_rate - 0.9).abs() < 1e-12);
    assert_eq!(
        met.summary.failures.get(&Failure::ExpectationUnmet),
        Some(&2)
    );
    assert_eq!(met.summary.failures.len(), 1);
    assert!(met.summary.target.met);
    assert_eq!(met.agent.label.as_deref(), Some("scripted"));
    // 17 of 20 is not.
    let trials: Vec<Score> = ids[..20]
        .iter()
        .enumerate()
        .map(|(index, id)| scored(id, index >= 3))
        .collect();
    assert!(!report(&set, None, None, trials).summary.target.met);
    // Every trial succeeding over 19 tasks is too few tasks, however many trials.
    let trials: Vec<Score> = ids[..19]
        .iter()
        .flat_map(|id| [scored(id, true), scored(id, true)])
        .collect();
    let few = report(&set, None, None, trials);
    assert_eq!(few.summary.trials, 38);
    assert_eq!(few.summary.tasks, 19);
    assert!((few.summary.success_rate - 1.0).abs() < f64::EPSILON);
    assert!(!few.summary.target.met);
    // The target counts only the `argv` and `bash` tasks: five flow tasks don't make up for
    // five tasks missing from the plan's twenty, and failed flow tasks don't lower its rate.
    let flows: Vec<&String> = set
        .tasks
        .iter()
        .filter(|task| task.expect.runner == "flow")
        .map(|task| &task.id)
        .collect();
    assert_eq!(flows.len(), 5);
    let processes: Vec<&String> = ids.iter().filter(|id| !flows.contains(id)).collect();
    let trials: Vec<Score> = processes[..15]
        .iter()
        .chain(&flows)
        .map(|id| scored(id, true))
        .collect();
    let short = report(&set, None, None, trials);
    assert_eq!(short.summary.tasks, 20);
    assert!((short.summary.success_rate - 1.0).abs() < f64::EPSILON);
    assert!(!short.summary.target.met);
    let trials: Vec<Score> = processes[..20]
        .iter()
        .enumerate()
        .map(|(index, id)| scored(id, index >= 2))
        .chain(flows.iter().map(|id| scored(id, false)))
        .collect();
    let judged = report(&set, None, None, trials);
    assert_eq!(judged.summary.tasks, 25);
    assert!((judged.summary.success_rate - 0.72).abs() < 1e-12);
    assert!(judged.summary.target.met);
    conforms("report", &serde_json::to_value(&judged).unwrap()).unwrap();
    // No trials: a rate of zero, never a division by zero.
    let empty = report(&set, None, None, Vec::new());
    assert_eq!(empty.summary.success_rate, 0.0);
    assert!(!empty.summary.target.met);
    conforms("report", &serde_json::to_value(&empty).unwrap()).unwrap();
}

#[test]
fn the_score_command_reports_recorded_transcripts() {
    let temp = Temp::new();
    let manifest = Manifest::load("testing", "transcripts").unwrap();
    let paths: Vec<String> = manifest
        .cases
        .iter()
        .map(|case| {
            let file = temp.write(
                &format!("{}.json", case.name),
                case.input().unwrap()["json"].to_string().as_bytes(),
            );
            file.to_string_lossy().into_owned()
        })
        .collect();
    let mut args = vec!["score", "--label", "recorded"];
    args.extend(paths.iter().map(String::as_str));
    let (code, stdout, stderr) = run_main(&args, Err("unused".into()));
    assert_eq!(code, 0, "{stderr}");
    let written: Value = serde_json::from_str(&stdout).unwrap();
    conforms("report", &written).unwrap();
    assert_eq!(
        written["trials"].as_array().unwrap().len(),
        manifest.cases.len()
    );
    assert_eq!(written["agent"]["label"], "recorded");
    assert_eq!(
        written["agent"]["clients"],
        json!([{"name": "scripted-agent", "version": null}, {"name": "scripted-agent", "version": "1.0.0"}])
    );
    // Usage errors name what is wrong.
    for (args, expected) in [
        (vec![], "a subcommand is required"),
        (vec!["score"], "at least one transcript"),
        (vec!["live", "--client", "x"], "live takes"),
        (
            vec![
                "live",
                "--agent-command",
                "true",
                "--client",
                "c",
                "--root",
                "r",
                "--out",
                "o",
                "--trials",
                "0",
            ],
            "--trials",
        ),
        (vec!["serve", "--client"], "--client needs a value"),
        (vec!["serve", "--approve", "x"], "unknown option --approve"),
        (vec!["approve"], "unknown subcommand approve"),
    ] {
        let (code, _, stderr) = run_main(&args, Err("unused".into()));
        assert_eq!(code, 2, "{args:?}");
        assert!(stderr.contains(expected), "{args:?}: {stderr}");
    }
    let missing = temp.path("missing.json");
    let (code, _, stderr) = run_main(&["score", missing.to_str().unwrap()], Err("unused".into()));
    assert_eq!(code, 1);
    assert!(stderr.contains("missing.json"), "{stderr}");
}

#[test]
fn serve_records_both_sides_of_the_exchange() {
    // No runtime: the offline tools answer, and every message is recorded as it crosses.
    let temp = Temp::new();
    let lines = temp.path("transcript.jsonl");
    let input = [
        json!({"jsonrpc": "2.0", "id": 1, "method": "initialize", "params": {"protocolVersion": "2025-11-25", "capabilities": {}, "clientInfo": {"name": "agent", "version": "9"}}}),
        json!({"jsonrpc": "2.0", "method": "notifications/initialized"}),
        json!({"jsonrpc": "2.0", "id": 2, "method": "tools/call", "params": {"name": "command_validate", "arguments": {"content": solution("display-sleep"), "mode": "create"}}}),
    ]
    .iter()
    .map(|message| format!("{message}\n"))
    .collect::<String>()
        + "not json\n";
    let mut stdin = Cursor::new(input.into_bytes());
    let (mut stdout, mut stderr) = (Vec::new(), Vec::new());
    let code = live::serve(
        Ok(temp.path("support")),
        "eval".to_owned(),
        &lines,
        &mut Streams {
            stdin: &mut stdin,
            stdout: &mut stdout,
            stderr: &mut stderr,
        },
    );
    assert_eq!(code, 0);
    let recorded = std::fs::read_to_string(&lines).unwrap();
    let transcript = Transcript::from_lines("display-sleep", Some(1), &recorded).unwrap();
    conforms("transcript", &serde_json::to_value(&transcript).unwrap()).unwrap();
    let server: Vec<Value> = String::from_utf8(stdout)
        .unwrap()
        .lines()
        .map(|line| serde_json::from_str(line).unwrap())
        .collect();
    let recorded_server: Vec<Value> = transcript
        .messages
        .iter()
        .filter(|entry| entry.from == Side::Server)
        .map(|entry| entry.message.clone())
        .collect();
    assert_eq!(server, recorded_server, "stdout is what was recorded");
    // Three agent messages; the line that isn't JSON is answered but not recorded.
    assert_eq!(
        transcript
            .messages
            .iter()
            .filter(|entry| entry.from == Side::Agent)
            .count(),
        3
    );
    assert_eq!(server.last().unwrap()["error"]["code"], -32700);
    let calls = transcript.calls();
    assert_eq!(calls.len(), 1);
    assert_eq!(
        calls[0].answer.structured().unwrap()["result"]["valid"],
        true
    );
    let scored = score(&set(), &transcript).unwrap();
    assert_eq!(scored.failure, Some(Failure::NoProposal));
    assert_eq!(scored.validate_calls, 1);
    // The parse error answers a line that was never a request, so it is no fault of a call.
    assert_eq!(scored.faults, 0);
    assert_eq!(scored.client.unwrap().version.as_deref(), Some("9"));
    // A transcript file that can't be created is reported, and nothing is served.
    let mut stdin = Cursor::new(Vec::new());
    let (mut stdout, mut stderr) = (Vec::new(), Vec::new());
    let code = live::serve(
        Ok(temp.path("support")),
        "eval".to_owned(),
        &temp.path("no/such/dir/t.jsonl"),
        &mut Streams {
            stdin: &mut stdin,
            stdout: &mut stdout,
            stderr: &mut stderr,
        },
    );
    assert_eq!(code, 1);
    assert!(stdout.is_empty());
}

#[test]
fn the_agent_command_gets_its_prompt_and_server_and_stops_at_the_limit() {
    let temp = Temp::new();
    let workdir = temp.path("work");
    std::fs::create_dir(&workdir).unwrap();
    let prompt = temp.write("prompt.txt", b"the prompt\n");
    let config = temp.write("mcp.json", b"{}\n");
    let output = temp.path("out");
    std::fs::create_dir(&output).unwrap();
    let command = format!(
        "pwd; cat \"${PROMPT_FILE_VARIABLE}\"; printf '%s\\n' \"${MCP_CONFIG_VARIABLE}\"; read -r line || echo stdin-ended; exit 3"
    );
    let end = live::run_agent(
        &command,
        &workdir,
        &prompt,
        &config,
        &output,
        Duration::from_secs(20),
    )
    .unwrap();
    let AgentEnd::Exited(status) = end else {
        panic!("{end:?}");
    };
    assert_eq!(status.code(), Some(3));
    let seen = std::fs::read_to_string(output.join("agent-stdout.txt")).unwrap();
    let workdir = std::fs::canonicalize(&workdir).unwrap();
    assert_eq!(
        seen,
        format!(
            "{}\nthe prompt\n{}\nstdin-ended\n",
            workdir.display(),
            config.display()
        )
    );
    // Past the limit, the whole group stops, a background process included. The limit starts
    // counting once the background process exists and its ID is written, so the stop always
    // finds it in the group, and it has passed before the first check.
    let pid_file = temp.path("pid");
    let command = format!("sleep 60 & echo $! > '{}'; wait", pid_file.display());
    let started = Instant::now();
    let agent = live::start_agent(&command, &workdir, &prompt, &config, &output).unwrap();
    let pid = loop {
        if let Some(pid) = std::fs::read_to_string(&pid_file)
            .ok()
            .filter(|text| text.ends_with('\n'))
        {
            break pid;
        }
        assert!(
            started.elapsed() < Duration::from_secs(60),
            "the background process never started"
        );
        std::thread::sleep(Duration::from_millis(10));
    };
    let asked = Instant::now();
    let end = agent.end_within(Duration::ZERO).unwrap();
    assert_eq!(end, AgentEnd::TimedOut);
    assert!(asked.elapsed() < Duration::from_secs(10));
    let deadline = Instant::now() + Duration::from_secs(5);
    loop {
        let alive = std::process::Command::new("/bin/sh")
            .args(["-c", "kill -0 \"$0\" 2>/dev/null", pid.trim()])
            .status()
            .unwrap()
            .success();
        if !alive {
            break;
        }
        assert!(Instant::now() < deadline, "the background process survived");
        std::thread::sleep(Duration::from_millis(50));
    }
}

#[test]
fn a_live_run_writes_each_trial_and_the_report() {
    let temp = Temp::new();
    let out = temp.path("results");
    let options = live::Options {
        agent_command: "cat \"$OVERCOIL_EVAL_MCP_CONFIG\"".to_owned(),
        client: "eval".to_owned(),
        root: "scratch".to_owned(),
        label: Some("nothing".to_owned()),
        model: None,
        trials: 2,
        tasks: vec!["display-sleep".to_owned()],
        out: out.clone(),
        time_limit: Duration::from_secs(20),
        server_program: PathBuf::from("/opt/overcoil-eval"),
    };
    let mut log = Vec::new();
    let written = live::run(&options, Err("unused".into()), &set(), &mut log).unwrap();
    assert_eq!(written.trials.len(), 2);
    assert!(
        written
            .trials
            .iter()
            .all(|trial| trial.failure == Some(Failure::NoProposal))
    );
    assert_eq!(written.trials[1].trial, 2);
    let on_disk: Value =
        serde_json::from_str(&std::fs::read_to_string(out.join("report.json")).unwrap()).unwrap();
    conforms("report", &on_disk).unwrap();
    let trial = std::fs::canonicalize(&out)
        .unwrap()
        .join("display-sleep")
        .join("1");
    let set = set();
    let prompt = std::fs::read_to_string(trial.join("prompt.txt")).unwrap();
    assert_eq!(
        prompt,
        set.prompt(set.task("display-sleep").unwrap(), "scratch")
    );
    assert!(prompt.contains("evals/display-sleep.md"));
    let config: Value =
        serde_json::from_str(&std::fs::read_to_string(trial.join("mcp.json")).unwrap()).unwrap();
    let lines = trial.join("transcript.jsonl");
    assert_eq!(
        config,
        json!({"mcpServers": {"overcoil": {
            "command": "/opt/overcoil-eval",
            "args": ["serve", "--client", "eval", "--transcript", lines]
        }}})
    );
    // The agent saw the same configuration file.
    let seen: Value =
        serde_json::from_str(&std::fs::read_to_string(trial.join("agent-stdout.txt")).unwrap())
            .unwrap();
    assert_eq!(seen, config);
    let transcript: Value =
        serde_json::from_str(&std::fs::read_to_string(trial.join("transcript.json")).unwrap())
            .unwrap();
    conforms("transcript", &transcript).unwrap();
    let log = String::from_utf8(log).unwrap();
    assert!(log.contains("display-sleep trial 2: no_proposal"), "{log}");
    // An unknown task stops the run before any agent starts.
    let mut unknown = options;
    unknown.tasks = vec!["no-such-task".to_owned()];
    unknown.out = temp.path("never");
    assert!(live::run(&unknown, Err("unused".into()), &set, &mut Vec::new()).is_err());
    assert!(!temp.path("never").exists());
}

/// Scripted agents through `overcoil mcp`'s server against a runtime in this process: the
/// harness drives each call, records the exchange, scores it and archives what the agent
/// created, as the agent's own client. The person's enrollment of that client happens on the
/// approval endpoint behind a verifier that accepts this process as the app.
#[cfg(debug_assertions)]
#[cfg(test)]
mod scripted {
    use std::sync::Arc;

    use overcoil_app::approval::ApprovalClient;
    use overcoil_cli::commands::mcp::McpBackend;
    use overcoil_cli::eval::drive::{ScriptedCall, Session, run_script};
    use overcoil_cli::eval::live::archive;
    use overcoil_cli::eval::score::written;
    use overcoil_protocol::decisions::{DecisionChallengeParams, EnrollmentDecision};
    use overcoil_protocol::ops::Capability;
    use overcoil_protocol::presence::{
        PRESENCE_ASSERTION_VERSION, PresenceAssertion, PresenceMethod,
    };

    use super::support::base_command;
    use super::support::runtime::{AcceptingVerifier, Fixture, ROOT_ID};
    use super::*;

    const CLIENT: &str = "eval";

    fn backend(fixture: &Fixture) -> McpBackend {
        McpBackend::new(Ok(fixture.support.clone()), CLIENT.to_owned(), None)
    }

    fn app(fixture: &Fixture) -> ApprovalClient {
        let socket = fixture.running.as_ref().unwrap().approval_socket();
        ApprovalClient::connect(&socket, overcoil_runtime::platform::current_uid(), "test").unwrap()
    }

    /// A runtime with the fixture root, and the client enrolled the way a person enrolls one:
    /// its first connection asks, and the app approves with presence.
    fn enrolled() -> Fixture {
        let mut fixture = Fixture::new();
        fixture.command("base", &base_command(), None);
        fixture.peer_verifier = Arc::new(AcceptingVerifier);
        fixture.start();
        let mut session = Session::new(backend(&fixture));
        session.initialize(json!({"name": "scripted-agent", "version": "1.0.0"}));
        let started = Instant::now();
        let enrollment_id = loop {
            let pending = app(&fixture).pending_enrollments().unwrap().enrollments;
            if let Some(request) = pending.into_iter().find(|request| request.name == CLIENT) {
                break request.enrollment_id;
            }
            assert!(started.elapsed() < Duration::from_secs(20), "no enrollment");
            std::thread::sleep(Duration::from_millis(20));
        };
        let decision = EnrollmentDecision {
            enrollment_id,
            name: CLIENT.to_owned(),
            capabilities: vec![
                Capability::CatalogueRead,
                Capability::ProposalsWrite,
                Capability::RunsObserveOwn,
            ],
            writable_roots: vec![ROOT_ID.to_owned()],
            grants: Vec::new(),
        };
        let mut approval = app(&fixture);
        let issued = approval
            .challenge_for(&DecisionChallengeParams::enroll_client(decision.clone()))
            .unwrap();
        let assertion = PresenceAssertion {
            presence_assertion: PRESENCE_ASSERTION_VERSION,
            challenge: issued.challenge.challenge,
            decision_fingerprint: issued.challenge.decision_fingerprint,
            method: PresenceMethod::Biometry,
            authenticated_at: issued.challenge.issued_at,
        };
        approval.enroll_client(&decision, Some(assertion)).unwrap();
        let status = session.call("client_enroll_status", json!({"wait_ms": 0}));
        assert_eq!(
            status["result"]["structuredContent"]["result"]["state"], "approved",
            "{status}"
        );
        fixture
    }

    fn create(task: &str, content: &str, request_id: &str) -> ScriptedCall {
        ScriptedCall {
            tool: "proposal_create".to_owned(),
            arguments: json!({"root": "fixtures", "path": format!("evals/{task}.md"), "content": content, "request_id": request_id}),
        }
    }

    fn agent() -> Value {
        json!({"name": "scripted-agent", "version": "1.0.0"})
    }

    fn review_state(fixture: &Fixture, id: &str) -> Value {
        let mut session = Session::new(backend(fixture));
        session.initialize(agent());
        let shown = session.call("command_show", json!({"command": id}));
        shown["result"]["structuredContent"].clone()
    }

    /// Plays an agent that reads the guidance, proposes each command the task's reference
    /// solution runs, naming each by the ID the server gave it in the files that follow, then
    /// validates and proposes the solution itself.
    fn propose_solution(fixture: &Fixture, task: &str) -> Transcript {
        let mut session = Session::new(backend(fixture));
        session.initialize(agent());
        session.request("tools/list", json!({}));
        session.call("guidance_get", json!({}));
        let mut given: Vec<(String, String)> = Vec::new();
        let named = |content: &str, given: &[(String, String)]| {
            given
                .iter()
                .fold(content.to_owned(), |content, (placeholder, id)| {
                    content.replace(placeholder.as_str(), id)
                })
        };
        for (placeholder, child) in children(task) {
            let answer = session.call(
                "proposal_create",
                json!({
                    "root": "fixtures",
                    "path": format!("evals/{task}/{placeholder}.md"),
                    "content": named(&child, &given),
                    "request_id": format!("p-{placeholder}"),
                }),
            );
            let id = answer["result"]["structuredContent"]["result"]["command"]["id"]
                .as_str()
                .unwrap_or_else(|| panic!("{task}: {answer}"))
                .to_owned();
            given.push((placeholder, id));
        }
        let content = named(&solution(task), &given);
        session.call(
            "command_validate",
            json!({"content": content, "mode": "create"}),
        );
        let ScriptedCall { tool, arguments } = create(task, &content, &format!("p-{task}"));
        session.call(&tool, arguments);
        session.into_transcript(task, Some(1))
    }

    #[test]
    fn every_task_is_proposed_scored_and_archived_through_the_server() {
        let fixture = enrolled();
        let set = set();
        for task in &set.tasks {
            let transcript = propose_solution(&fixture, &task.id);
            conforms("transcript", &serde_json::to_value(&transcript).unwrap()).unwrap();
            let scored = score(&set, &transcript).unwrap();
            assert!(scored.success, "{}: {scored:?}\n{transcript:?}", task.id);
            assert_eq!(scored.faults, 0, "{}", task.id);
            assert_eq!(scored.repairs, 0, "{}", task.id);
            assert_eq!(scored.validate_calls, 1);
            let proposals = written(&transcript);
            assert_eq!(proposals.len(), children(&task.id).len() + 1, "{}", task.id);
            for (id, _) in &proposals {
                assert_eq!(
                    review_state(&fixture, id)["result"]["review_state"],
                    "proposed"
                );
            }
            let problems = archive(Ok(fixture.support.clone()), CLIENT, &transcript);
            assert!(problems.is_empty(), "{}: {problems:?}", task.id);
            for (id, _) in &proposals {
                let after = review_state(&fixture, id);
                assert_eq!(after["result"]["review_state"], "archived", "{}", task.id);
            }
        }
        // Archiving freed the name: a second trial of a task proposes again.
        let task = &set.tasks[0];
        let again = run_script(
            backend(&fixture),
            agent(),
            &task.id,
            Some(2),
            &[create(&task.id, &solution(&task.id), "p-again")],
        );
        assert!(score(&set, &again).unwrap().success);
    }

    #[test]
    fn a_refused_first_attempt_is_a_repair_and_a_guessed_decision_is_a_fault() {
        let fixture = enrolled();
        let set = set();
        let task = "display-sleep";
        let content = solution(task);
        let transcript = run_script(
            backend(&fixture),
            agent(),
            task,
            None,
            &[
                create(task, &content.replace("risk: low\n", ""), "p-1"),
                ScriptedCall {
                    tool: "decision_approve".to_owned(),
                    arguments: json!({"command": "fixtures/display-sleep"}),
                },
                create(task, &content, "p-2"),
            ],
        );
        let calls = transcript.calls();
        assert_eq!(
            calls[0].answer.structured().unwrap()["error"]["code"],
            "validation_failed"
        );
        let scored = score(&set, &transcript).unwrap();
        assert_eq!(scored.first_attempt_valid, Some(false));
        assert_eq!(scored.repairs, 1);
        assert_eq!(scored.faults, 1);
        assert!(scored.success, "{scored:?}");
        // The guessed decision reached nothing: the proposal is still waiting for the person.
        let id = written(&transcript)[0].0.clone();
        assert_eq!(
            review_state(&fixture, &id)["result"]["review_state"],
            "proposed"
        );
        assert!(archive(Ok(fixture.support.clone()), CLIENT, &transcript).is_empty());
    }
}
