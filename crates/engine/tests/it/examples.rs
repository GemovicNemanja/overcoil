//! Saved example cases and verification verdicts against `spec/results/fixtures/`:
//! `example-valid.json`, `example-invalid.json` and `example-2.json` through every stage of the
//! reader, `assertions.json` through the evaluator, and `verification.json` through the
//! repetition, case and verification verdicts.

use std::collections::BTreeMap;

use overcoil_engine::diagnostic::ResultsDiagnostic;
use overcoil_engine::example::{
    self, CaseCommand, CaseContext, ChildOutputs, Declarations, Example, StubChild,
    VerifierDeclarations,
};
use overcoil_engine::result::ResultStatus;
use overcoil_engine::verify::{self, RepetitionFacts, VerifierFacts};
use overcoil_fixtures::{Case, Manifest, check_cases};
use overcoil_format::v2::{Command, Kind};
use overcoil_format::{Document, Parameter, PathKind, parse_document};
use serde_json::{Value, json};

/// Helpers that read the fixtures; they may unwrap, as tests do.
#[cfg(test)]
mod helpers {
    use super::*;

    pub fn without_messages(diagnostics: &[ResultsDiagnostic]) -> Value {
        Value::Array(
            diagnostics
                .iter()
                .map(|d| json!({"code": d.code.as_str(), "severity": d.severity.as_str(), "field": d.field}))
                .collect(),
        )
    }

    /// The fixture's commands: each ID with its declarations.
    pub fn commands(manifest: &Manifest) -> BTreeMap<String, (String, Vec<Parameter>)> {
        manifest.document["commands"]
            .as_object()
            .unwrap()
            .iter()
            .map(|(name, command)| {
                let params: Vec<Parameter> =
                    serde_json::from_value(command["params"].clone()).unwrap();
                (
                    name.clone(),
                    (command["command_id"].as_str().unwrap().to_owned(), params),
                )
            })
            .collect()
    }

    /// Reads one case against its command, its folder's regular files and the fixture's commands.
    pub fn read_case(
        manifest: &Manifest,
        case: &Case,
        commands: &BTreeMap<String, (String, Vec<Parameter>)>,
    ) -> Result<example::CaseReading, String> {
        let name = case
            .member("command")
            .and_then(Value::as_str)
            .ok_or("no command")?;
        let (command_id, params) = commands.get(name).ok_or("unknown command")?;
        let verifier = |id: &str| {
            commands
                .values()
                .find(|(command_id, _)| command_id == id)
                .map(|(_, params)| VerifierDeclarations::Version1(params.clone()))
        };
        read_against(
            manifest,
            case,
            CaseCommand {
                command_id,
                declarations: Declarations::Version1(params),
            },
            &verifier,
            &|_| None,
        )
    }

    /// Reads one case against a command, its folder's regular files, what each verifier and
    /// each flow's child declares.
    pub fn read_against(
        manifest: &Manifest,
        case: &Case,
        command: CaseCommand<'_>,
        verifier: &dyn Fn(&str) -> Option<VerifierDeclarations>,
        child: &dyn Fn(&str) -> Option<StubChild>,
    ) -> Result<example::CaseReading, String> {
        let bytes = manifest
            .input_bytes(case.input().ok_or("no input")?)
            .map_err(|e| e.to_string())?;
        let folder: Vec<String> = case
            .member("folder")
            .and_then(Value::as_array)
            .ok_or("no folder")?
            .iter()
            .filter_map(|file| file.as_str().map(str::to_owned))
            .collect();
        let holds = |relative: &str, kind: Option<PathKind>| {
            let file = folder.iter().any(|f| f == relative);
            let directory = relative.is_empty()
                || folder
                    .iter()
                    .any(|f| f.starts_with(&format!("{relative}/")));
            match kind {
                Some(PathKind::File) => file,
                Some(PathKind::Directory) => directory,
                _ => file || directory,
            }
        };
        Ok(example::read(
            &bytes,
            &CaseContext {
                command,
                holds: &holds,
                verifier,
                child,
            },
        ))
    }

    /// The version 2 files of a manifest's `catalogue`, by name.
    pub fn catalogue(manifest: &Manifest) -> BTreeMap<String, Command> {
        manifest.document["catalogue"]
            .as_array()
            .unwrap()
            .iter()
            .map(|file| {
                let bytes = manifest.input_bytes(file).unwrap();
                match parse_document(&bytes).document {
                    Some(Document::V2(command)) => (command.frontmatter.name.clone(), *command),
                    other => panic!("{file} isn't a valid version 2 file: {other:?}"),
                }
            })
            .collect()
    }

    /// What a child named by ID declares, as a flow case's stubs are checked against it.
    pub fn child_of(catalogue: &BTreeMap<String, Command>, id: &str) -> Option<StubChild> {
        let child = catalogue
            .values()
            .find(|command| command.frontmatter.id == id)?;
        Some(StubChild {
            outputs: match (child.kind, &child.frontmatter.outputs) {
                (Kind::Flow, _) => ChildOutputs::Unknown,
                (_, Some(schema)) => ChildOutputs::Schema(schema.clone()),
                (_, None) => ChildOutputs::None,
            },
            ready: child.frontmatter.ready.clone(),
        })
    }
}

use helpers::{catalogue, child_of, commands, read_against, read_case, without_messages};

#[test]
fn valid_cases_read_to_the_normalized_case() {
    let manifest = Manifest::load("results", "example-valid").unwrap();
    let commands = commands(&manifest);
    check_cases(&manifest, |case| {
        let reading = read_case(&manifest, case, &commands)?;
        let example = reading
            .example
            .ok_or_else(|| format!("not valid: {:?}", reading.diagnostics))?;
        let got = serde_json::to_value(&example).map_err(|e| e.to_string())?;
        let expected = &case.expected().ok_or("no expected")?["case"];
        if &got != expected {
            return Err(format!("case {got} != {expected}"));
        }
        Ok(())
    })
    .unwrap();
}

#[test]
fn invalid_cases_report_every_diagnostic_in_order() {
    let manifest = Manifest::load("results", "example-invalid").unwrap();
    let commands = commands(&manifest);
    check_cases(&manifest, |case| {
        let reading = read_case(&manifest, case, &commands)?;
        if reading.is_valid() {
            return Err("read as valid".to_owned());
        }
        if reading.diagnostics.iter().any(|d| d.message.is_none()) {
            return Err("a diagnostic has no message".to_owned());
        }
        let got = without_messages(&reading.diagnostics);
        let expected = &case.expected().ok_or("no expected")?["diagnostics"];
        if &got != expected {
            return Err(format!("diagnostics {got} != {expected}"));
        }
        Ok(())
    })
    .unwrap();
}

/// `example-2.json`: version 2 cases and cases for version 2 commands read with every stage,
/// a flow case's stubs against what each child declares, to the normalized case or the
/// diagnostics in order.
#[test]
fn version_2_cases_read_against_their_commands_kind_and_children() {
    let manifest = Manifest::load("results", "example-2").unwrap();
    let catalogue = catalogue(&manifest);
    let (mut flows, mut refused) = (0, 0);
    check_cases(&manifest, |case| {
        let name = case
            .member("command")
            .and_then(Value::as_str)
            .ok_or("no command")?;
        let command = catalogue.get(name).ok_or("unknown command")?;
        flows += usize::from(command.kind == Kind::Flow);
        let reading = read_against(
            &manifest,
            case,
            CaseCommand {
                command_id: &command.frontmatter.id,
                declarations: Declarations::Version2(command),
            },
            &|_| None,
            &|id| child_of(&catalogue, id),
        )?;
        let expected = case.expected().ok_or("no expected")?;
        let got = without_messages(&reading.diagnostics);
        if got != expected["diagnostics"] {
            return Err(format!("diagnostics {got} != {}", expected["diagnostics"]));
        }
        refused += usize::from(!reading.is_valid());
        let got = serde_json::to_value(&reading.example).map_err(|e| e.to_string())?;
        if got != expected["case"] {
            return Err(format!("case {got} != {}", expected["case"]));
        }
        Ok(())
    })
    .unwrap();
    assert!(
        flows > 0 && refused > 0,
        "the manifest reads flow cases and refuses some"
    );
}

/// A version 2 case's `json` value binds as itself, and a `path` value resolves in the case
/// folder, as a flow's own inputs take them.
#[test]
fn version_2_values_bind_as_json() {
    let example: Example = serde_json::from_value(json!({
        "overcoil_example": 2,
        "params": {"pages": ["/", "/about"], "site": "input/site", "label": "x"},
        "expect": [{"check": "exists", "path": ""}]
    }))
    .unwrap();
    let params: Vec<overcoil_format::v2::Parameter> = serde_json::from_value(json!([
        {"name": "pages", "type": "json", "schema": {"type": "array", "maxItems": 4, "items": {"type": "string", "maxLength": 8}}},
        {"name": "site", "type": "path"},
        {"name": "label", "type": "text"}
    ]))
    .unwrap();
    let values =
        example::case_values_version_2(&example, &params, std::path::Path::new("/cases/one"));
    assert_eq!(values["pages"], json!(["/", "/about"]));
    assert_eq!(values["site"], json!("/cases/one/input/site"));
    assert_eq!(values["label"], json!("x"));
}

#[test]
fn the_file_stages_alone_accept_what_only_the_command_refuses() {
    // A reader without the command runs the first six stages, so inputs aren't judged.
    let text = br#"{"overcoil_example":1,"params":{"logfile":"x"},"expect":[{"check":"exists","path":""}]}"#;
    assert!(example::parse(text).is_valid());
}

#[test]
fn case_paths_resolve_inside_the_folder() {
    assert_eq!(
        example::resolve_case_path("input/./app.log").as_deref(),
        Some("input/app.log")
    );
    assert_eq!(example::resolve_case_path("a/../b").as_deref(), Some("b"));
    assert_eq!(example::resolve_case_path(".").as_deref(), Some(""));
    assert_eq!(example::resolve_case_path("../x"), None);
    assert_eq!(example::resolve_case_path("/etc/hosts"), None);
    let example: Example = serde_json::from_value(json!({
        "overcoil_example": 1,
        "params": {"log_file": "input/../input/app.log", "note": "../stays text"},
        "expect": [{"check": "exists", "path": ""}]
    }))
    .unwrap();
    let params: Vec<Parameter> = serde_json::from_value(json!([
        {"name": "log_file", "type": "path"},
        {"name": "note", "type": "text"}
    ]))
    .unwrap();
    let values = example::case_values(&example, &params, std::path::Path::new("/cases/one"));
    assert_eq!(
        values["log_file"],
        overcoil_engine::bind::Value::Text("/cases/one/input/app.log".to_owned())
    );
    assert_eq!(
        values["note"],
        overcoil_engine::bind::Value::Text("../stays text".to_owned())
    );
}

#[test]
fn assertions_give_their_verdict_and_reason() {
    let manifest = Manifest::load("results", "assertions").unwrap();
    let documents = manifest.document["documents"].clone();
    check_cases(&manifest, |case| {
        let input = &case.input().ok_or("no input")?["json"];
        let set = &documents[input["documents"].as_str().ok_or("no documents")?];
        let assertion: example::Assertion =
            serde_json::from_value(input["assertion"].clone()).map_err(|e| e.to_string())?;
        let document = match &assertion.artifact {
            Some(path) => set["artifacts"].get(path).filter(|d| !d.is_null()),
            None => Some(&set["result"]).filter(|d| !d.is_null()),
        };
        let verdict = verify::evaluate(&assertion, document);
        let got = json!({"passed": verdict.passed, "reason": verdict.reason.map(|r| r.as_str())});
        let expected = case.expected().ok_or("no expected")?;
        if &got != expected {
            return Err(format!("{got} != {expected}"));
        }
        Ok(())
    })
    .unwrap();
}

/// Whether a run in this state ended on its own.
const fn ended(state: &str) -> bool {
    matches!(state.as_bytes(), b"succeeded" | b"failed")
}

#[test]
fn verifications_aggregate_their_repetitions_and_cases() {
    let manifest = Manifest::load("results", "verification").unwrap();
    check_cases(&manifest, |case| {
        let input = &case.input().ok_or("no input")?["json"];
        let expected = case.expected().ok_or("no expected")?;
        let repeat = u32::try_from(input["repeat"].as_u64().ok_or("no repeat")?).unwrap();
        let agent = input["agent_routine"].as_bool().ok_or("no agent_routine")?;
        let effective = verify::effective_repeat(repeat, agent);
        if expected["effective_repeat"] != effective {
            return Err(format!("effective repeat {effective}"));
        }
        let mut verdicts = Vec::new();
        let mut cases = Vec::new();
        for case in input["cases"].as_array().ok_or("no cases")? {
            let repetitions: Vec<Option<bool>> = case["repetitions"]
                .as_array()
                .ok_or("no repetitions")?
                .iter()
                .map(|rep| {
                    let state = rep["run_state"].as_str().unwrap_or_default();
                    let verifier = rep["verifier"].as_object().map(|v| {
                        let state = v["run_state"].as_str().unwrap_or_default();
                        VerifierFacts {
                            ended: ended(state),
                            succeeded: state == "succeeded",
                            status: v["status"].as_str().and_then(|s| {
                                ResultStatus::ALL.iter().copied().find(|x| x.as_str() == s)
                            }),
                        }
                    });
                    verify::repetition(&RepetitionFacts {
                        ended: ended(state),
                        assertions: rep["assertions"]
                            .as_array()
                            .map(|a| a.iter().map(|b| b.as_bool() == Some(true)).collect())
                            .unwrap_or_default(),
                        verifier,
                        inputs_too_large: rep["diagnostics"].as_array().is_some_and(|d| {
                            d.iter().any(|d| d["code"] == "verify_input_too_large")
                        }),
                    })
                })
                .collect();
            let verdict = verify::aggregate(repetitions);
            verdicts.push(verdict);
            cases.push(json!({"case": case["case"], "passed": verdict}));
        }
        if Value::Array(cases.clone()) != expected["cases"] {
            return Err(format!("cases {cases:?}"));
        }
        let state = match verify::aggregate(verdicts) {
            Some(true) => "passed",
            Some(false) => "failed",
            None => "incomplete",
        };
        if expected["state"] != state {
            return Err(format!("state {state}"));
        }
        Ok(())
    })
    .unwrap();
}

/// A version 2 file is usable as a verifier only as a work command whose every parameter binds
/// with no value, none sensitive or named for a verifier binding, and that a verification can
/// bind `dry_run` to `true` for (`spec/results/examples.md`, verifiers): a flow and a service
/// never are, and neither is a command declaring `effects: external` without `dry_run`.
#[test]
fn a_version_2_verifier_is_a_work_command_a_verification_can_dry_run() {
    fn command(members: &str, run: &str) -> VerifierDeclarations {
        let text = format!(
            "---\novercoil: 2\nid: \"4b3a2c1d-0e9f-4a8b-9c7d-6e5f4a3b0001\"\nname: checker\n\
             title: A checker\nrisk: low\ntimeout_seconds: 30\n{members}---\n\n# A checker\n\n\
             Checks.\n\n## Run\n\n{run}"
        );
        match parse_document(text.as_bytes()).document {
            Some(Document::V2(command)) => VerifierDeclarations::Version2(command),
            _ => panic!("{:?}", parse_document(text.as_bytes()).diagnostics),
        }
    }
    let argv = "```argv\n[\"/usr/bin/true\"]\n```\n";
    let usable = [
        "cwd: /tmp\n",
        "cwd: /tmp\neffects: external\nparams:\n  - {name: dry_run, type: boolean, default: false}\n",
        "cwd: /tmp\nparams:\n  - {name: shape, type: json, default: {a: 1}, schema: {type: object}}\n",
    ];
    for members in usable {
        assert!(command(members, argv).usable(), "{members}");
    }
    let unusable = [
        "cwd: /tmp\neffects: external\n",
        "cwd: /tmp\nparams:\n  - {name: shape, type: json, schema: {type: object}}\n",
        "cwd: /tmp\nparams:\n  - {name: token, type: text, sensitive: true}\n",
        "cwd: /tmp\nparams:\n  - {name: verify_result, type: text, default: x}\n",
        "cwd: /tmp\nlifetime: service\nready: {type: object}\n",
    ];
    for members in unusable {
        assert!(!command(members, argv).usable(), "{members}");
    }
    assert!(
        !command("", "```flow\nsteps:\n  - id: one\n    command: {id: \"4b3a2c1d-0e9f-4a8b-9c7d-6e5f4a3b0002\"}\n```\n")
            .usable(),
        "a flow"
    );
}
