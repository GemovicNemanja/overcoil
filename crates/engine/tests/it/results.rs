//! The result file reader against `spec/results/fixtures/`: `result-valid.json`,
//! `result-invalid.json`, `presence.json` and `deliverables.json`, and the `ARCHITECTURE.md` §10.2
//! invariant that a process outcome and a task outcome stay apart.

use std::path::{Path, PathBuf};

use overcoil_engine::deliverable;
use overcoil_engine::diagnostic::ResultsDiagnostic;
use overcoil_engine::locations::Reach;
use overcoil_engine::redact::Redaction;
use overcoil_engine::result::{self, Reading, Requirement, ResultFileState, ResultStatus};
use overcoil_fixtures::{Case, Manifest, check_cases};
use serde_json::{Value, json};

/// The diagnostics as the fixtures write them: no message, which tests never compare.
fn without_messages(diagnostics: &[ResultsDiagnostic]) -> Value {
    Value::Array(
        diagnostics
            .iter()
            .map(|diagnostic| {
                json!({
                    "code": diagnostic.code.as_str(),
                    "severity": diagnostic.severity.as_str(),
                    "field": diagnostic.field,
                })
            })
            .collect(),
    )
}

fn bytes_of(manifest: &Manifest, case: &Case) -> Result<Vec<u8>, String> {
    manifest
        .input_bytes(case.input().ok_or("no input")?)
        .map_err(|error| error.to_string())
}

/// A directory no test writes to, so every deliverable in these cases is unresolved.
fn nowhere() -> PathBuf {
    PathBuf::from("/nonexistent-overcoil-fixture/artifacts")
}

#[test]
fn valid_result_files_read_to_the_normalized_result_and_their_warnings() {
    let manifest = Manifest::load("results", "result-valid").unwrap();
    check_cases(&manifest, |case| {
        let bytes = bytes_of(&manifest, case)?;
        let expected = case.expected().ok_or("no expected")?;
        let (result, mut diagnostics) = result::parse(&bytes, &Redaction::none());
        let mut result = result.ok_or_else(|| format!("not valid: {diagnostics:?}"))?;
        // Deliverables have their own manifest, so here the Links stage follows Shape.
        diagnostics.extend(result::check_links(&mut result));
        let got = serde_json::to_value(&result).map_err(|e| e.to_string())?;
        if got != expected["result"] {
            return Err(format!("result {got} != {}", expected["result"]));
        }
        let got = without_messages(&diagnostics);
        if got != expected["diagnostics"] {
            return Err(format!("diagnostics {got} != {}", expected["diagnostics"]));
        }
        Ok(())
    })
    .unwrap();
}

#[test]
fn invalid_result_files_report_every_diagnostic_in_order() {
    let manifest = Manifest::load("results", "result-invalid").unwrap();
    check_cases(&manifest, |case| {
        let bytes = bytes_of(&manifest, case)?;
        let expected = case.expected().ok_or("no expected")?;
        let reading = result::read(
            Some(&bytes),
            Requirement::Optional,
            &Redaction::none(),
            &nowhere(),
            &[],
            &Reach::Everywhere,
            None,
        );
        if reading.state != ResultFileState::Invalid || reading.result.is_some() {
            return Err(format!("read as {:?}", reading.state));
        }
        let got = without_messages(&reading.diagnostics);
        if got != expected["diagnostics"] {
            return Err(format!("diagnostics {got} != {}", expected["diagnostics"]));
        }
        if reading.diagnostics.iter().any(|d| d.message.is_none()) {
            return Err("a diagnostic has no message for a person".to_owned());
        }
        Ok(())
    })
    .unwrap();
}

#[cfg(test)]
mod helpers {
    use super::*;

    /// A private scratch directory, removed on drop.
    pub struct Scratch(pub PathBuf);

    impl Scratch {
        pub fn new(name: &str) -> Self {
            let dir = std::env::temp_dir()
                .join(format!("overcoil-results-{name}-{}", std::process::id()));
            let _ = std::fs::remove_dir_all(&dir);
            std::fs::create_dir_all(&dir).unwrap();
            Self(dir)
        }
    }

    impl Drop for Scratch {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    /// Puts at `path` what a presence case describes: nothing, a regular file holding a minimal
    /// valid result, a symbolic link to such a file, or a directory.
    pub fn place(scratch: &Path, path: &Path, kind: &str) {
        let valid = br#"{"overcoil_result":1,"status":"complete"}"#;
        match kind {
            "absent" => {}
            "regular" => std::fs::write(path, valid).unwrap(),
            "symlink" => {
                let target = scratch.join("target.json");
                std::fs::write(&target, valid).unwrap();
                std::os::unix::fs::symlink(target, path).unwrap();
            }
            "directory" => std::fs::create_dir(path).unwrap(),
            other => panic!("unknown path kind {other}"),
        }
    }
}

use helpers::{Scratch, place};

#[test]
fn presence_decides_the_state_through_the_file_system() {
    let manifest = Manifest::load("results", "presence").unwrap();
    check_cases(&manifest, |case| {
        let input = case
            .input()
            .and_then(|i| i.get("json"))
            .ok_or("no json input")?;
        let expected = case.expected().ok_or("no expected")?;
        let scratch = Scratch::new(&case.name);
        let path = scratch.0.join("result.json");
        place(&scratch.0, &path, input["path"].as_str().ok_or("no path")?);
        let required = input["has_examples"] == Value::Bool(true)
            || input["run_kind"].as_str() != Some("ordinary");
        let reading: Reading = result::read(
            result::read_file(&path).as_deref(),
            if required {
                Requirement::Required
            } else {
                Requirement::Optional
            },
            &Redaction::none(),
            &scratch.0.join("artifacts"),
            &[],
            &Reach::Everywhere,
            None,
        );
        if reading.state.as_str() != expected["result_file"] {
            return Err(format!("state {:?}", reading.state));
        }
        let got = without_messages(&reading.diagnostics);
        if got != expected["diagnostics"] {
            return Err(format!("diagnostics {got} != {}", expected["diagnostics"]));
        }
        Ok(())
    })
    .unwrap();
}

#[test]
fn deliverable_paths_resolve_as_the_fixtures_say() {
    let manifest = Manifest::load("results", "deliverables").unwrap();
    check_cases(&manifest, |case| {
        let input = case
            .input()
            .and_then(|i| i.get("json"))
            .ok_or("no json input")?;
        let expected = case.expected().ok_or("no expected")?;
        let artifact_dir = PathBuf::from(input["artifact_dir"].as_str().ok_or("no dir")?);
        let folders: Vec<PathBuf> = input["output_folders"]
            .as_array()
            .ok_or("no folders")?
            .iter()
            .filter_map(Value::as_str)
            .map(PathBuf::from)
            .collect();
        let path = input["path"].as_str().ok_or("no path")?;
        // The fixture's home folder is on no Mac, so `exists` stands in for the file system:
        // the lexical rules decide, and a path they allow is unresolved exactly when nothing is
        // there.
        let (resolved, code) = match deliverable::locate(path, &artifact_dir, &folders) {
            Ok(located) => (
                json!(located.path.to_str()),
                if input["exists"] == Value::Bool(true) {
                    Value::Null
                } else {
                    json!("deliverable_unresolved")
                },
            ),
            Err(code) => (Value::Null, json!(code.as_str())),
        };
        if resolved != expected["resolved"] || code != expected["code"] {
            return Err(format!("{resolved} {code}"));
        }
        Ok(())
    })
    .unwrap();
}

#[test]
fn a_deliverable_fault_leaves_the_file_valid() {
    let scratch = Scratch::new("deliverables");
    let artifacts = scratch.0.join("artifacts");
    std::fs::create_dir_all(&artifacts).unwrap();
    std::fs::write(artifacts.join("report.md"), b"r").unwrap();
    let reading = result::read(
        Some(
            br#"{"overcoil_result":1,"status":"complete","deliverables":[
                {"path":"report.md"},{"path":"gone.md"},{"path":"../x"},{"path":"a\u0000b"}]}"#,
        ),
        Requirement::Required,
        &Redaction::none(),
        &artifacts,
        &[],
        &Reach::Everywhere,
        None,
    );
    assert_eq!(reading.state, ResultFileState::Valid);
    assert!(reading.result.is_some());
    assert_eq!(
        without_messages(&reading.diagnostics),
        json!([
            {"code": "deliverable_unresolved", "severity": "warning", "field": "/deliverables/1/path"},
            {"code": "deliverable_outside_run", "severity": "error", "field": "/deliverables/2/path"},
            {"code": "deliverable_path_invalid", "severity": "error", "field": "/deliverables/3/path"},
        ])
    );
}

#[test]
fn known_values_are_redacted_from_every_string_and_name() {
    let secret = "fake-token-4f1d";
    let bytes = format!(
        r#"{{"overcoil_result":1,"status":"failed","summary":"auth with {secret} failed",
        "checks":[{{"name":"used {secret}","ok":false,"evidence":"{secret}"}}],
        "findings":{{"{secret}":["{secret}"]}},"{secret}":1}}"#
    );
    let reading = result::read(
        Some(bytes.as_bytes()),
        Requirement::Optional,
        &Redaction::new([secret]),
        &nowhere(),
        &[],
        &Reach::Everywhere,
        None,
    );
    assert_eq!(reading.state, ResultFileState::Valid);
    let result = reading.result.unwrap();
    assert_eq!(result.summary, "auth with [redacted] failed");
    let shown = format!(
        "{} {:?}",
        serde_json::to_string(&result).unwrap(),
        reading.diagnostics
    );
    assert!(!shown.contains("4f1d"), "{shown}");
    assert_eq!(
        without_messages(&reading.diagnostics),
        json!([{"code": "result_field_unknown", "severity": "warning", "field": "/[redacted]"}])
    );
}

/// A link that carried a known value is refused rather than offered masked: the marker's
/// brackets fall outside the URL form. Its label is shown with the marker. The Links stage runs
/// after the Deliverables stage, so a deliverable's diagnostic comes first.
#[test]
fn a_link_carrying_a_known_value_is_refused_after_the_deliverables() {
    let secret = "fake-token-4f1d";
    let bytes = format!(
        r#"{{"overcoil_result":2,"status":"complete",
        "links":[{{"label":"Build","url":"https://ci.example.com/builds/7"}},
        {{"label":"Signed for {secret}","url":"https://ci.example.com/?token={secret}"}}],
        "deliverables":[{{"path":"gone.md"}}]}}"#
    );
    let reading = result::read(
        Some(bytes.as_bytes()),
        Requirement::Optional,
        &Redaction::new([secret]),
        &nowhere(),
        &[],
        &Reach::Everywhere,
        None,
    );
    assert_eq!(reading.state, ResultFileState::Valid);
    assert_eq!(
        without_messages(&reading.diagnostics),
        json!([
            {"code": "deliverable_unresolved", "severity": "warning", "field": "/deliverables/0/path"},
            {"code": "link_url_invalid", "severity": "error", "field": "/links/1/url"},
        ])
    );
    let result = serde_json::to_value(reading.result.unwrap()).unwrap();
    assert_eq!(
        result["links"],
        json!([{"label": "Build", "url": "https://ci.example.com/builds/7"}])
    );
    assert!(!result.to_string().contains("4f1d"), "{result}");
}

/// `ARCHITECTURE.md` §10.2: a routine's report never becomes a process fact, and a process fact never
/// becomes a task outcome. The reader sees only the file; a file saying `complete` reads as the
/// routine's `complete` whatever the process did, and a missing file has no task status at all,
/// whatever the exit code.
#[test]
fn the_task_outcome_is_the_routines_statement_and_nothing_else() {
    let complete = result::read(
        Some(br#"{"overcoil_result":1,"status":"incomplete"}"#),
        Requirement::Optional,
        &Redaction::none(),
        &nowhere(),
        &[],
        &Reach::Everywhere,
        None,
    );
    assert_eq!(
        complete.result.map(|result| result.status),
        Some(ResultStatus::Incomplete)
    );
    let missing = result::read(
        None,
        Requirement::Optional,
        &Redaction::none(),
        &nowhere(),
        &[],
        &Reach::Everywhere,
        None,
    );
    assert_eq!(missing.state, ResultFileState::Missing);
    assert!(missing.result.is_none() && missing.diagnostics.is_empty());
}

#[cfg(test)]
mod version_2 {
    use overcoil_fixtures::Manifest;
    use overcoil_format::v2::Command;
    use overcoil_format::{Document, parse_document};
    use serde_json::Value;

    /// A version 2 command file a manifest gives in an input form, parsed with no error.
    pub fn command(manifest: &Manifest, input: &Value) -> Command {
        let bytes = manifest.input_bytes(input).unwrap();
        match parse_document(&bytes).document {
            Some(Document::V2(command)) => *command,
            other => panic!("{input} isn't a valid version 2 command: {other:?}"),
        }
    }
}

/// `outputs.json`: version 3 result files for a command that declares outputs and one that
/// declares none, read after redaction of each case's known values. Every case compares the
/// state, the task outcome's status, the normalized result and the diagnostics, and no known
/// value reaches the reading.
#[test]
fn outputs_are_checked_after_redaction_against_the_declaration() {
    let manifest = Manifest::load("results", "outputs").unwrap();
    let commands: std::collections::BTreeMap<String, _> = manifest.document["commands"]
        .as_object()
        .unwrap()
        .iter()
        .map(|(name, file)| (name.clone(), version_2::command(&manifest, file)))
        .collect();
    check_cases(&manifest, |case| {
        let command = case
            .member("command")
            .and_then(Value::as_str)
            .and_then(|name| commands.get(name))
            .ok_or("no command")?;
        let known: Vec<&str> = case
            .member("known")
            .and_then(Value::as_array)
            .ok_or("no known values")?
            .iter()
            .filter_map(Value::as_str)
            .collect();
        let input = case.input().ok_or("no input")?;
        let bytes = match input.get("json") {
            Some(Value::Null) => None,
            _ => Some(bytes_of(&manifest, case)?),
        };
        let expected = case.expected().ok_or("no expected")?;
        let reading = result::read(
            bytes.as_deref(),
            Requirement::Optional,
            &Redaction::new(known.iter().copied()),
            &nowhere(),
            &[],
            &Reach::Everywhere,
            command.frontmatter.outputs.as_ref(),
        );
        if reading.state.as_str() != expected["result_file"] {
            return Err(format!("state {:?}", reading.state));
        }
        let status = json!(reading.task_status().map(|status| status.as_str()));
        if status != expected["task_status"] {
            return Err(format!("task status {status}"));
        }
        // Whether outputs were accepted is stated only for a command that declares them, and
        // holds exactly when the normalized result carries them.
        let accepted = command
            .frontmatter
            .outputs
            .as_ref()
            .map(|_| expected["result"]["outputs"].is_object());
        if reading.outputs_accepted() != accepted {
            return Err(format!("outputs accepted {:?}", reading.outputs_accepted()));
        }
        let got = serde_json::to_value(&reading.result).map_err(|e| e.to_string())?;
        if got != expected["result"] {
            return Err(format!("result {got} != {}", expected["result"]));
        }
        let got = without_messages(&reading.diagnostics);
        if got != expected["diagnostics"] {
            return Err(format!("diagnostics {got} != {}", expected["diagnostics"]));
        }
        if reading.diagnostics.iter().any(|d| d.message.is_none()) {
            return Err("a diagnostic has no message for a person".to_owned());
        }
        let shown = format!("{reading:?}");
        if known.iter().any(|value| shown.contains(value)) {
            return Err("a known value reached the reading".to_owned());
        }
        Ok(())
    })
    .unwrap();
}

/// A result's accepted outputs survive the store's round trip, and a version 3 result whose
/// outputs were refused keeps `outputs` null rather than losing the member.
#[test]
fn version_3_results_round_trip_as_stored() {
    let declared: overcoil_format::v2::ValueSchema = serde_json::from_value(json!({
        "type": "object",
        "required": ["count"],
        "properties": {"count": {"type": "integer"}}
    }))
    .unwrap();
    for (text, outputs) in [
        (
            r#"{"overcoil_result":3,"status":"complete","outputs":{"count":2}}"#,
            json!({"count": 2}),
        ),
        (
            r#"{"overcoil_result":3,"status":"complete","outputs":{"count":"2"}}"#,
            Value::Null,
        ),
    ] {
        let reading = result::read(
            Some(text.as_bytes()),
            Requirement::Optional,
            &Redaction::none(),
            &nowhere(),
            &[],
            &Reach::Everywhere,
            Some(&declared),
        );
        let stored = serde_json::to_string(&reading.result).unwrap();
        let back: Option<result::ResultFile> = serde_json::from_str(&stored).unwrap();
        assert_eq!(back, reading.result, "{text}");
        assert_eq!(serde_json::to_value(&back).unwrap()["outputs"], outputs);
    }
}

/// `parse` runs the stages before Outputs, so a version 3 result holds `outputs` null there
/// whatever the file wrote, and only `read` against a declaration accepts any.
#[test]
fn only_the_outputs_stage_accepts_outputs() {
    let text = br#"{"overcoil_result":3,"status":"complete","outputs":{"count":2}}"#;
    let (parsed, diagnostics) = result::parse(text, &Redaction::none());
    let parsed = parsed.unwrap();
    assert!(diagnostics.is_empty());
    assert_eq!(parsed.outputs, Some(Value::Null));
    assert_eq!(parsed.accepted_outputs(), None);
}

/// `ARCHITECTURE.md` §10.2: outputs that redaction changed never bind into a later step, and outputs
/// that don't match their schema fail the task. A flow binds only accepted outputs, so neither
/// leaves any, whatever the routine reported, and the task fails beside the routine's own
/// `complete`.
#[test]
fn refused_outputs_never_bind_and_fail_the_task() {
    let declared: overcoil_format::v2::ValueSchema = serde_json::from_value(json!({
        "type": "object",
        "required": ["branch"],
        "properties": {"branch": {"type": "string", "maxLength": 64}}
    }))
    .unwrap();
    let redaction = Redaction::new(["fake-token-1234"]);
    for text in [
        r#"{"overcoil_result":3,"status":"complete","outputs":{"branch":"fake-token-1234"}}"#,
        r#"{"overcoil_result":3,"status":"complete","outputs":{"branch":"x-fake-token-1234-y"}}"#,
        r#"{"overcoil_result":3,"status":"complete","outputs":{"fake-token-1234":"main","branch":"main"}}"#,
        r#"{"overcoil_result":3,"status":"complete","outputs":{"branch":7}}"#,
    ] {
        let reading = result::read(
            Some(text.as_bytes()),
            Requirement::Optional,
            &redaction,
            &nowhere(),
            &[],
            &Reach::Everywhere,
            Some(&declared),
        );
        let result = reading.result.as_ref().unwrap();
        assert_eq!(result.accepted_outputs(), None, "{text}");
        assert_eq!(result.status, ResultStatus::Complete, "{text}");
        assert_eq!(reading.task_status(), Some(ResultStatus::Failed), "{text}");
        assert_eq!(reading.outputs_accepted(), Some(false), "{text}");
        assert!(
            !format!("{reading:?}").contains("fake-token-1234"),
            "{text}"
        );
    }
}
