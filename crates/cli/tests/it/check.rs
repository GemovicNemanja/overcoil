//! `overcoil check` against the format fixtures: every case of `spec/format/fixtures/valid.json`
//! and `invalid.json` is written to a file and checked, in this process through the library
//! entry and, for a sample, through the built binary. Every case of
//! `spec/environment/fixtures/warnings.json` is checked the same way: the environment area's
//! findings follow the format diagnostics, and warnings alone exit 0.

use crate::support;

use std::process::{Command, Stdio};

use overcoil_fixtures::{Manifest, check_cases};
use overcoil_protocol::cli_output::CheckResult;
use serde_json::Value;
use support::{Captured, Temp, cli, no_host};

/// Checking a file in this process or through the binary, and comparing diagnostics.
#[cfg(test)]
mod helpers {
    use super::*;

    pub fn check_file(temp: &Temp, name: &str, bytes: &[u8], json: bool) -> Captured {
        let path = temp.write(name, bytes);
        let path = path.to_str().unwrap();
        let args: Vec<&str> = if json {
            vec!["--json", "check", path]
        } else {
            vec!["check", path]
        };
        cli(&args, b"", &Default::default(), &no_host())
    }

    /// Compares the reported diagnostics with the fixture's, member by member: code, severity,
    /// field and the byte offsets of the one span, located in the path as given.
    pub fn compare(
        source: &str,
        reported: &[overcoil_protocol::envelope::Diagnostic],
        expected: &[Value],
    ) -> Result<(), String> {
        if reported.len() != expected.len() {
            return Err(format!(
                "{} diagnostics reported, {} expected: {reported:?}",
                reported.len(),
                expected.len()
            ));
        }
        for (found, wanted) in reported.iter().zip(expected) {
            let span = found
                .spans
                .first()
                .ok_or_else(|| format!("{}: no span", found.code))?;
            let got = serde_json::json!({
                "code": found.code,
                "severity": found.severity,
                "field": found.field,
                "span": {"start": span.start.offset, "end": span.end.offset},
            });
            if got != *wanted {
                return Err(format!("reported {got}, expected {wanted}"));
            }
            if span.source != source || span.start.line < 1 || span.start.column < 1 {
                return Err(format!(
                    "{}: span {span:?} isn't located in {source}",
                    found.code
                ));
            }
        }
        Ok(())
    }

    pub fn run_manifest(group: &str, valid: bool) {
        let manifest = Manifest::load("format", group).unwrap();
        let temp = Temp::new();
        check_cases(&manifest, |case| {
            let bytes = manifest.input_bytes(case.input().unwrap()).unwrap();
            let captured = check_file(&temp, &format!("{}.md", case.name), &bytes, true);
            let document = captured.document();
            let expected_exit = if valid { 0 } else { 9 };
            if captured.code != expected_exit {
                return Err(format!(
                    "exit {} (stderr {:?}), expected {expected_exit}",
                    captured.code,
                    captured.stderr_text()
                ));
            }
            if !document.ok || document.command != "check" {
                return Err(format!("document {document:?}"));
            }
            let result: CheckResult =
                serde_json::from_value(Value::Object(document.result.unwrap()))
                    .map_err(|e| e.to_string())?;
            let file = &result.files[0];
            if file.valid != valid {
                return Err(format!("valid {} reported", file.valid));
            }
            let expected = case
                .member("diagnostics")
                .and_then(Value::as_array)
                .cloned()
                .unwrap_or_default();
            compare(&file.source, format_part(&file.diagnostics)?, &expected)
        })
        .unwrap();
    }

    /// The format diagnostics of a checked file. The format manifests state those alone; the
    /// environment area's findings, which `warnings.json` states, follow every one of them.
    pub fn format_part(
        diagnostics: &[overcoil_protocol::envelope::Diagnostic],
    ) -> Result<&[overcoil_protocol::envelope::Diagnostic], String> {
        let checks = overcoil_fixtures::spec_json("environment/checks.json").unwrap();
        let environment: Vec<&str> = checks["findings"]
            .as_array()
            .unwrap()
            .iter()
            .map(|finding| finding["code"].as_str().unwrap())
            .collect();
        let split = diagnostics
            .iter()
            .position(|d| environment.contains(&d.code.as_str()))
            .unwrap_or(diagnostics.len());
        if let Some(late) = diagnostics[split..]
            .iter()
            .find(|d| !environment.contains(&d.code.as_str()))
        {
            return Err(format!("{} follows an environment finding", late.code));
        }
        Ok(&diagnostics[..split])
    }

    /// The built binary, on the offline commands that need no support directory.
    pub fn binary(args: &[&str], stdin: &[u8]) -> Captured {
        use std::io::Write;
        let mut child = Command::new(env!("CARGO_BIN_EXE_overcoil"))
            .args(args)
            .env_clear()
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap();
        child.stdin.take().unwrap().write_all(stdin).unwrap();
        let output = child.wait_with_output().unwrap();
        Captured {
            code: output.status.code().unwrap(),
            stdout: output.stdout,
            stderr: output.stderr,
        }
    }
}

use helpers::*;

#[test]
fn valid_files_exit_zero_with_their_warnings() {
    run_manifest("valid", true);
}

#[test]
fn invalid_files_exit_nine_with_every_diagnostic() {
    run_manifest("invalid", false);
}

#[test]
fn environment_findings_are_warnings_and_notes_that_leave_the_file_valid() {
    let manifest = Manifest::load("environment", "warnings").unwrap();
    let temp = Temp::new();
    check_cases(&manifest, |case| {
        let bytes = manifest.input_bytes(case.input().unwrap()).unwrap();
        let captured = check_file(&temp, &format!("{}.md", case.name), &bytes, true);
        if captured.code != 0 {
            return Err(format!("exit {}", captured.code));
        }
        let result: CheckResult =
            serde_json::from_value(Value::Object(captured.document().result.unwrap()))
                .map_err(|e| e.to_string())?;
        let file = &result.files[0];
        if !file.valid {
            return Err("reported invalid".to_owned());
        }
        // The fixture's findings carry their spans as a list; the comparison takes the one span.
        let expected: Vec<Value> = case
            .member("findings")
            .and_then(Value::as_array)
            .unwrap()
            .iter()
            .map(|finding| {
                serde_json::json!({
                    "code": finding["code"],
                    "severity": finding["severity"],
                    "field": finding["field"],
                    "span": finding["spans"][0],
                })
            })
            .collect();
        compare(&file.source, &file.diagnostics, &expected)?;
        if file.diagnostics.iter().any(|d| d.message.is_empty()) {
            return Err("a finding without a message".to_owned());
        }
        // Human mode lists the same findings, one line each, and still exits 0.
        let human = check_file(&temp, &format!("{}.md", case.name), &bytes, false);
        let text = human.stdout_text();
        if human.code != 0
            || !expected
                .iter()
                .all(|e| text.contains(e["code"].as_str().unwrap()))
        {
            return Err(format!("human mode: exit {}, {text}", human.code));
        }
        // The summary counts the notes apart from the warnings.
        let notes = expected.iter().filter(|e| e["severity"] == "note").count();
        let warnings = expected.len() - notes;
        let summary = if notes > 0 {
            format!("0 error(s), {warnings} warning(s), {notes} note(s)")
        } else {
            format!("0 error(s), {warnings} warning(s)")
        };
        if !expected.is_empty() && !text.contains(&summary) {
            return Err(format!("human mode summary: {text}"));
        }
        Ok(())
    })
    .unwrap();
}

#[test]
fn creation_content_carries_the_note_located_in_the_content_as_written() {
    // The Codex case keeps its note; as creation content it has no id, so every finding's span
    // moves back by the id line and points into the content the agent sent.
    let manifest = Manifest::load("environment", "warnings").unwrap();
    let case = manifest
        .cases
        .iter()
        .find(|case| case.name == "codex-clean")
        .unwrap();
    let file = manifest.input_bytes(case.input().unwrap()).unwrap();
    let text = String::from_utf8(file.clone()).unwrap();
    let id_line = text.lines().find(|line| line.starts_with("id: ")).unwrap();
    let content = text.replacen(&format!("{id_line}\n"), "", 1);
    let expected = &case.member("findings").and_then(Value::as_array).unwrap()[0];
    assert_eq!(expected["code"], "agent_instruction_files");
    let word = &file[expected["spans"][0]["start"].as_u64().unwrap() as usize
        ..expected["spans"][0]["end"].as_u64().unwrap() as usize];

    let result =
        overcoil_cli::commands::check::creation_result("request", content.as_bytes()).unwrap();
    assert_eq!(result["valid"], true, "{result:?}");
    let diagnostics = result["diagnostics"].as_array().unwrap();
    assert_eq!(diagnostics.len(), 1, "{diagnostics:?}");
    let note = &diagnostics[0];
    assert_eq!(note["code"], "agent_instruction_files");
    assert_eq!(note["severity"], "note");
    let span = &note["spans"][0];
    assert_eq!(span["source"], "request");
    let start = span["start"]["offset"].as_u64().unwrap() as usize;
    let end = span["end"]["offset"].as_u64().unwrap() as usize;
    assert_eq!(&content.as_bytes()[start..end], word);
    let before = &content[..start];
    let line = before.matches('\n').count() + 1;
    let column = before.rsplit('\n').next().unwrap().chars().count() + 1;
    assert_eq!(span["start"]["line"].as_u64().unwrap() as usize, line);
    assert_eq!(span["start"]["column"].as_u64().unwrap() as usize, column);
}

#[test]
fn version_2_creation_content_is_judged_as_the_file_it_becomes() {
    // A version 2 work command's creation content is valid, and its canonical text is the
    // content as given, since version 2 defines no serialization.
    let content = "---\novercoil: 2\nname: fresh\ntitle: Fresh\nrisk: low\ncwd: /tmp\noutputs: {type: object, required: [ok], properties: {ok: {type: boolean}}}\n---\n\n## Run\n\n```argv\n[\"/usr/bin/true\"]\n```\n";
    let judged =
        overcoil_cli::commands::check::creation_result("request", content.as_bytes()).unwrap();
    assert_eq!(judged["valid"], true, "{judged:?}");
    assert_eq!(judged["diagnostics"], serde_json::json!([]));
    assert_eq!(judged["content"], content);

    // A flow alone resolves none of its children: each is `child_unresolved`, located at the
    // ID in the content as given, without the id line the runtime inserts.
    let flow = "---\novercoil: 2\nname: fresh-flow\ntitle: Fresh flow\nrisk: low\ntimeout_seconds: 600\n---\n\n## Run\n\n```flow\nsteps:\n  - id: only\n    command: {id: \"9b5c4a6e-1f7d-4c3e-a0a1-5d6e7f809102\"}\n```\n";
    let judged =
        overcoil_cli::commands::check::creation_result("request", flow.as_bytes()).unwrap();
    assert_eq!(judged["valid"], false, "{judged:?}");
    assert_eq!(judged["content"], Value::Null);
    let diagnostics = judged["diagnostics"].as_array().unwrap();
    assert_eq!(diagnostics.len(), 1, "{diagnostics:?}");
    assert_eq!(diagnostics[0]["code"], "child_unresolved");
    let span = &diagnostics[0]["spans"][0];
    let start = span["start"]["offset"].as_u64().unwrap() as usize;
    let end = span["end"]["offset"].as_u64().unwrap() as usize;
    assert_eq!(
        &flow[start..end],
        "\"9b5c4a6e-1f7d-4c3e-a0a1-5d6e7f809102\""
    );

    // Content that holds an `id` is refused first, as `proposal.create` refuses it.
    let with_id = content.replace(
        "name: fresh",
        "id: \"4b3a2c1d-0e9f-4a8b-9c7d-6e5f4a3b2c1d\"\nname: fresh",
    );
    let error =
        overcoil_cli::commands::check::creation_result("request", with_id.as_bytes()).unwrap_err();
    assert_eq!(error.code, "invalid_params");
    assert_eq!(error.details["reason"], "id_present");
    assert_eq!(error.field.as_deref(), Some("/params/content"));
}

#[test]
fn every_path_is_reported_in_order_and_one_error_decides_the_exit() {
    let manifest = Manifest::load("format", "invalid").unwrap();
    let invalid_case = &manifest.cases[1];
    let invalid = manifest.input_bytes(invalid_case.input().unwrap()).unwrap();
    let temp = Temp::new();
    let good = temp.write("good.md", &support::base_command());
    let bad = temp.write("bad.md", &invalid);
    let captured = cli(
        &[
            "--json",
            "check",
            good.to_str().unwrap(),
            bad.to_str().unwrap(),
        ],
        b"",
        &Default::default(),
        &no_host(),
    );
    assert_eq!(captured.code, 9);
    let result: CheckResult =
        serde_json::from_value(Value::Object(captured.document().result.unwrap())).unwrap();
    assert_eq!(result.files.len(), 2);
    assert_eq!(result.files[0].source, good.to_str().unwrap());
    assert!(result.files[0].valid);
    assert!(!result.files[1].valid);
    assert!(captured.stderr.is_empty(), "nothing on stderr in JSON mode");

    // Human mode names the source, line and column of each diagnostic and exits the same.
    let human = cli(
        &["check", bad.to_str().unwrap()],
        b"",
        &Default::default(),
        &no_host(),
    );
    assert_eq!(human.code, 9);
    let text = human.stdout_text();
    let expected_code = invalid_case.member("diagnostics").unwrap()[0]["code"]
        .as_str()
        .unwrap()
        .to_owned();
    assert!(
        text.contains(&format!("{}:", bad.display())) && text.contains(&expected_code),
        "{text}"
    );
    let ok = cli(
        &["check", good.to_str().unwrap()],
        b"",
        &Default::default(),
        &no_host(),
    );
    assert_eq!(ok.code, 0);
    assert_eq!(ok.stdout_text(), format!("{}: ok\n", good.display()));
}

#[test]
fn a_dash_reads_one_file_from_stdin() {
    let captured = cli(
        &["--json", "check", "-"],
        &support::base_command(),
        &Default::default(),
        &no_host(),
    );
    assert_eq!(captured.code, 0);
    let result: CheckResult =
        serde_json::from_value(Value::Object(captured.document().result.unwrap())).unwrap();
    assert_eq!(result.files[0].source, "-");
    assert!(result.files[0].valid);
    let twice = cli(
        &["--json", "check", "-", "-"],
        &support::base_command(),
        &Default::default(),
        &no_host(),
    );
    assert_eq!(twice.code, 2);
    assert_eq!(twice.document().error.unwrap().code, "usage_error");
}

#[test]
fn an_unreadable_path_is_a_usage_error() {
    let temp = Temp::new();
    let missing = temp.path("missing.md");
    let captured = cli(
        &["--json", "check", missing.to_str().unwrap()],
        b"",
        &Default::default(),
        &no_host(),
    );
    assert_eq!(captured.code, 2);
    let error = captured.document().error.unwrap();
    assert_eq!(error.code, "usage_error");
    assert_eq!(error.details["argument"], missing.to_str().unwrap());
}

#[test]
fn the_binary_checks_files_and_reports_usage_errors_as_documents() {
    let temp = Temp::new();
    let good = temp.write("good.md", &support::base_command());
    let manifest = Manifest::load("format", "invalid").unwrap();
    let invalid = manifest
        .input_bytes(manifest.cases[1].input().unwrap())
        .unwrap();
    let bad = temp.write("bad.md", &invalid);

    let ok = binary(
        &["--json", "--schema", "1", "check", good.to_str().unwrap()],
        b"",
    );
    assert_eq!(ok.code, 0, "{}", ok.stderr_text());
    assert!(ok.document().ok);

    let nine = binary(&["check", bad.to_str().unwrap(), "--json"], b"");
    assert_eq!(nine.code, 9);
    assert_eq!(nine.document().command, "check");

    let stdin = binary(&["--json", "check", "-"], &support::base_command());
    assert_eq!(stdin.code, 0);

    let usage = binary(&["--json", "--parm", "check", "x"], b"");
    assert_eq!(usage.code, 2);
    let error = usage.document().error.unwrap();
    assert_eq!(error.code, "usage_error");
    assert_eq!(error.details["argument"], "--parm");

    let human_usage = binary(&["check"], b"");
    assert_eq!(human_usage.code, 2);
    assert!(human_usage.stdout.is_empty());
    assert!(human_usage.stderr_text().contains("usage_error"));

    let schema = binary(
        &["--json", "--schema", "2", "check", good.to_str().unwrap()],
        b"",
    );
    assert_eq!(schema.code, 8);
    let error = schema.document().error.unwrap();
    assert_eq!(error.code, "unsupported_schema");
    assert_eq!(error.details["requested"], 2);
    assert_eq!(error.details["supported"], serde_json::json!([1]));

    let version = binary(&["--version", "--json"], b"");
    assert_eq!(version.code, 0);
    let document = version.document();
    assert_eq!(document.command, "version");
    let result = document.result.unwrap();
    assert_eq!(result["cli_version"], env!("CARGO_PKG_VERSION"));
    assert_eq!(result["protocol_versions"], serde_json::json!([1]));
    assert_eq!(result["output_versions"], serde_json::json!([1]));

    let help = binary(&["-h"], b"");
    assert_eq!(help.code, 0);
    assert!(help.stdout_text().starts_with("usage: overcoil"));
}

/// `check <command> --examples <dir>`: the saved-example fixtures read offline against a command
/// file built from each fixture command's declarations.
#[cfg(test)]
mod examples {
    use super::*;
    use overcoil_fixtures::Case;
    use overcoil_format::{Cwd, Frontmatter, Parameter, Risk, serialize};
    use serde_json::json;

    /// A valid command file declaring the fixture command's parameters and nothing else worth
    /// noting.
    pub fn command_file(params: Vec<Parameter>) -> Vec<u8> {
        let frontmatter = Frontmatter {
            buttons: None,
            overcoil: 1,
            id: "3f2a1b0c-9d8e-4f7a-8b6c-5d4e3f2a1b0c".to_owned(),
            name: "sample".to_owned(),
            title: "Sample".to_owned(),
            description: None,
            tags: None,
            risk: Risk::Confirm,
            run: None,
            schedule: None,
            params: (!params.is_empty()).then_some(params),
            cwd: Cwd::Absolute("/tmp".to_owned()),
            env: None,
            profiles: None,
            timeout_seconds: None,
            success_exit_codes: None,
            enabled: None,
            metadata: None,
            aliases: None,
            cssclasses: None,
        };
        serialize(
            &frontmatter,
            "\n# Sample\n\nA sample.\n\n## Run\n\n```bash\necho ok\n```\n",
        )
        .into_bytes()
    }

    /// Writes one fixture case as a case folder: its `example.json` from the input and every
    /// other file the folder lists, empty.
    pub fn write_case(manifest: &Manifest, case: &Case, folder: &Path, name: &str) {
        let dir = folder.join(name);
        std::fs::create_dir_all(&dir).unwrap();
        let bytes = manifest.input_bytes(case.input().unwrap()).unwrap();
        for file in case.member("folder").and_then(Value::as_array).unwrap() {
            let relative = file.as_str().unwrap();
            let path = dir.join(relative);
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            let content: &[u8] = if relative == "example.json" {
                &bytes
            } else {
                b""
            };
            std::fs::write(path, content).unwrap();
        }
    }

    pub fn check_examples(command: &Path, folder: &Path, json: bool) -> Captured {
        let mut args = vec![];
        if json {
            args.push("--json");
        }
        args.extend([
            "check",
            command.to_str().unwrap(),
            "--examples",
            folder.to_str().unwrap(),
        ]);
        cli(&args, b"", &Default::default(), &no_host())
    }

    pub fn result(captured: &Captured) -> CheckResult {
        serde_json::from_value(Value::Object(captured.document().result.unwrap())).unwrap()
    }

    use std::path::Path;

    /// Every case of both saved-example manifests, each in its own folder against a command
    /// file declaring its command's parameters: a valid case is reported valid with no
    /// diagnostic, an invalid one with the fixture's diagnostics by code, severity and member.
    /// The one stage `check` doesn't run is Verifier, which needs the catalogue, so the cases
    /// whose only diagnostic is `example_verifier_unusable` (`verifier-is-the-command`,
    /// `verifier-needs-inputs`) are reported valid here, and asserted so.
    #[test]
    fn every_fixture_case_reads_offline_as_the_reader_reads_it() {
        for (group, valid) in [("example-valid", true), ("example-invalid", false)] {
            let manifest = Manifest::load("results", group).unwrap();
            let commands = &manifest.document["commands"];
            let temp = Temp::new();
            check_cases(&manifest, |case| {
                let command = case.member("command").and_then(Value::as_str).unwrap();
                let params: Vec<Parameter> =
                    serde_json::from_value(commands[command]["params"].clone()).unwrap();
                let file = temp.write(&format!("{}.md", case.name), &command_file(params));
                let folder = temp.path(&format!("{}.examples", case.name));
                write_case(&manifest, case, &folder, "the-case");
                let captured = check_examples(&file, &folder, true);
                let result = result(&captured);
                if result.files.len() != 2 || !result.files[0].valid {
                    return Err(format!("files {:?}", result.files));
                }
                let reported = &result.files[1];
                if reported.source != format!("{}/the-case/example.json", folder.display()) {
                    return Err(format!("source {}", reported.source));
                }
                let expected: Vec<Value> = if valid {
                    Vec::new()
                } else {
                    case.expected().unwrap()["diagnostics"]
                        .as_array()
                        .unwrap()
                        .iter()
                        .filter(|d| d["code"] != "example_verifier_unusable")
                        .cloned()
                        .collect()
                };
                let got: Vec<Value> = reported
                    .diagnostics
                    .iter()
                    .map(|d| json!({"code": d.code, "severity": d.severity, "field": d.field}))
                    .collect();
                if got != expected {
                    return Err(format!("diagnostics {got:?}, expected {expected:?}"));
                }
                if reported.valid != expected.is_empty() {
                    return Err(format!("valid {}", reported.valid));
                }
                if reported
                    .diagnostics
                    .iter()
                    .any(|d| !d.spans.is_empty() || d.message.is_empty())
                {
                    return Err("a case diagnostic with a span or without a message".to_owned());
                }
                let expected_exit = if expected.is_empty() { 0 } else { 9 };
                if captured.code != expected_exit {
                    return Err(format!("exit {}", captured.code));
                }
                Ok(())
            })
            .unwrap();
        }
    }

    /// Cases come after the command file in name order, one error among them decides the exit,
    /// and human mode names each diagnostic's member where a file diagnostic has its position.
    #[test]
    fn cases_follow_the_command_file_in_order_and_human_mode_names_the_member() {
        let manifest = Manifest::load("results", "example-invalid").unwrap();
        let by_name = |name: &str| manifest.cases.iter().find(|c| c.name == name).unwrap();
        let commands = &manifest.document["commands"];
        let params: Vec<Parameter> =
            serde_json::from_value(commands["log-report"]["params"].clone()).unwrap();
        let temp = Temp::new();
        let file = temp.write("report.md", &command_file(params));
        let folder = temp.path("report.examples");
        write_case(&manifest, by_name("param-unknown"), &folder, "b-unknown");
        let valid = Manifest::load("results", "example-valid").unwrap();
        let worked = valid
            .cases
            .iter()
            .find(|c| c.name == "worked-example")
            .unwrap();
        write_case(&valid, worked, &folder, "a-worked");
        write_case(&manifest, by_name("check-not-allowed"), &folder, "c-shape");

        let captured = check_examples(&file, &folder, true);
        assert_eq!(captured.code, 9);
        let result = result(&captured);
        let sources: Vec<&str> = result.files.iter().map(|f| f.source.as_str()).collect();
        let folder_text = folder.to_str().unwrap();
        assert_eq!(
            sources,
            [
                file.to_str().unwrap(),
                &format!("{folder_text}/a-worked/example.json"),
                &format!("{folder_text}/b-unknown/example.json"),
                &format!("{folder_text}/c-shape/example.json"),
            ]
        );
        assert_eq!(
            result.files.iter().map(|f| f.valid).collect::<Vec<_>>(),
            [true, true, false, false]
        );

        let human = check_examples(&file, &folder, false);
        assert_eq!(human.code, 9);
        let text = human.stdout_text();
        assert!(
            text.contains(&format!("{folder_text}/a-worked/example.json: ok\n")),
            "{text}"
        );
        assert!(
            text.contains(&format!(
                "{folder_text}/b-unknown/example.json:/params/logfile: error example_param_unknown: "
            )),
            "{text}"
        );
        assert!(
            text.contains(&format!(
                "{folder_text}/c-shape/example.json:/expect/0/check: error example_value_not_allowed: "
            )),
            "{text}"
        );
    }

    /// An invalid command file has no declarations to bind against, so its cases run the stages
    /// that need only the file: a shape error is still reported, and a binding error is not.
    #[test]
    fn an_invalid_command_file_leaves_the_cases_to_the_file_stages() {
        let manifest = Manifest::load("results", "example-invalid").unwrap();
        let by_name = |name: &str| manifest.cases.iter().find(|c| c.name == name).unwrap();
        let temp = Temp::new();
        let mut broken = command_file(Vec::new());
        let text = String::from_utf8(broken.clone()).unwrap();
        broken = text.replace("title: Sample\n", "").into_bytes();
        let file = temp.write("broken.md", &broken);
        let folder = temp.path("broken.examples");
        write_case(&manifest, by_name("param-unknown"), &folder, "binding");
        write_case(&manifest, by_name("unknown-member"), &folder, "shape");

        let captured = check_examples(&file, &folder, true);
        assert_eq!(captured.code, 9);
        let result = result(&captured);
        assert!(!result.files[0].valid);
        assert!(result.files[1].source.ends_with("/binding/example.json"));
        assert!(result.files[1].valid, "{:?}", result.files[1]);
        assert!(!result.files[2].valid);
        assert_eq!(result.files[2].diagnostics[0].code, "example_field_unknown");
    }

    /// A folder the runtime would list no case from is a usage error naming what is wrong, and
    /// nothing is reported: a path that isn't a directory, a subdirectory that isn't a case
    /// name, and a case without a regular `example.json`.
    #[test]
    fn a_folder_the_runtime_would_not_read_is_a_usage_error() {
        let temp = Temp::new();
        let file = temp.write("sample.md", &command_file(Vec::new()));
        let not_a_dir = temp.write("not-a-dir", b"");
        let bad_name = temp.path("bad-name.examples");
        std::fs::create_dir_all(bad_name.join("Not_A_Case")).unwrap();
        let no_file = temp.path("no-file.examples");
        std::fs::create_dir_all(no_file.join("a-case")).unwrap();
        let linked = temp.path("linked.examples");
        std::fs::create_dir_all(linked.join("a-case")).unwrap();
        let target = temp.write("elsewhere.json", b"{}");
        std::os::unix::fs::symlink(&target, linked.join("a-case/example.json")).unwrap();

        for (folder, argument) in [
            (&not_a_dir, not_a_dir.to_str().unwrap().to_owned()),
            (&bad_name, bad_name.to_str().unwrap().to_owned()),
            (
                &no_file,
                format!("{}/a-case/example.json", no_file.display()),
            ),
            (&linked, format!("{}/a-case/example.json", linked.display())),
        ] {
            let captured = check_examples(&file, folder, true);
            assert_eq!(captured.code, 2, "{}", folder.display());
            let error = captured.document().error.unwrap();
            assert_eq!(error.code, "usage_error");
            assert_eq!(error.details["argument"], argument);
        }

        // A folder with no case at all reports the command file alone.
        let empty = temp.path("empty.examples");
        std::fs::create_dir_all(&empty).unwrap();
        let captured = check_examples(&file, &empty, true);
        assert_eq!(captured.code, 0);
        assert_eq!(result(&captured).files.len(), 1);
    }
}

/// Version 2 files: the `-2` format manifests checked one file at a time, the composition
/// manifest's flows checked with their children and alone, `format`, and `check --examples`
/// against a version 2 file's declarations.
#[cfg(test)]
mod version_2 {
    use super::*;
    use overcoil_fixtures::spec_path;
    use overcoil_format::v2::{Kind, Run, StepBody};
    use overcoil_format::{ByteSpan, Document, parse_document};
    use overcoil_runtime::spans::position;
    use std::path::{Path, PathBuf};

    fn is_flow(bytes: &[u8]) -> bool {
        matches!(
            parse_document(bytes).document,
            Some(Document::V2(command)) if command.kind == Kind::Flow
        )
    }

    fn check_paths<P: AsRef<Path>>(paths: &[P], json: bool) -> Captured {
        let mut args: Vec<&str> = if json {
            vec!["--json", "check"]
        } else {
            vec!["check"]
        };
        args.extend(paths.iter().map(|path| path.as_ref().to_str().unwrap()));
        cli(&args, b"", &Default::default(), &no_host())
    }

    fn result(captured: &Captured) -> CheckResult {
        serde_json::from_value(Value::Object(captured.document().result.unwrap())).unwrap()
    }

    /// Every case of `valid-2.json` and `invalid-2.json`, checked alone: the format diagnostics
    /// first, as the manifest gives them, and the validity it gives. A valid flow checked alone
    /// then reports every child it names as `child_unresolved`, so it is invalid and exits 9;
    /// any other valid file has only the environment area's findings after them.
    #[test]
    fn version_2_files_alone_report_their_format_diagnostics_first() {
        for (group, valid) in [("valid-2", true), ("invalid-2", false)] {
            let manifest = Manifest::load("format", group).unwrap();
            let temp = Temp::new();
            check_cases(&manifest, |case| {
                let bytes = manifest.input_bytes(case.input().unwrap()).unwrap();
                let captured = check_file(&temp, &format!("{}.md", case.name), &bytes, true);
                let document = captured.document();
                let result: CheckResult =
                    serde_json::from_value(Value::Object(document.result.unwrap()))
                        .map_err(|e| e.to_string())?;
                let file = &result.files[0];
                let expected = case
                    .member("diagnostics")
                    .and_then(Value::as_array)
                    .cloned()
                    .unwrap_or_default();
                if file.diagnostics.len() < expected.len() {
                    return Err(format!("diagnostics {:?}", file.diagnostics));
                }
                let (format, rest) = file.diagnostics.split_at(expected.len());
                compare(&file.source, format, &expected)?;
                let flow = valid && is_flow(&bytes);
                if flow {
                    if rest.is_empty()
                        || rest
                            .iter()
                            .any(|d| d.code != "child_unresolved" || d.spans.is_empty())
                    {
                        return Err(format!("after the format diagnostics: {rest:?}"));
                    }
                } else if !format_part(rest)?.is_empty() {
                    return Err(format!("after the format diagnostics: {rest:?}"));
                }
                let expected_valid = valid && !flow;
                if file.valid != expected_valid {
                    return Err(format!("valid {} reported", file.valid));
                }
                let expected_exit = if expected_valid { 0 } else { 9 };
                if captured.code != expected_exit {
                    return Err(format!("exit {}", captured.code));
                }
                Ok(())
            })
            .unwrap();
        }
    }

    /// Writes a composition case's files, the flow first, each under a name of its own.
    fn write_files(
        manifest: &Manifest,
        temp: &Temp,
        case: &overcoil_fixtures::Case,
    ) -> Vec<PathBuf> {
        case.member("files")
            .and_then(Value::as_array)
            .unwrap()
            .iter()
            .enumerate()
            .map(|(index, input)| {
                let bytes = manifest.input_bytes(input).unwrap();
                temp.write(&format!("{}-{index}.md", case.name), &bytes)
            })
            .collect()
    }

    /// Every case of `composition-2.json`, its files given to one `check`: the flow's
    /// diagnostics are exactly the case's composition diagnostics, with their spans in the flow,
    /// so a flow's children resolve among the files given as among the files the catalogue
    /// holds. The order the files are given in changes nothing.
    #[test]
    fn a_flow_checked_with_its_children_composes_as_the_catalogue_does() {
        let manifest = Manifest::load("format", "composition-2").unwrap();
        let temp = Temp::new();
        check_cases(&manifest, |case| {
            let paths = write_files(&manifest, &temp, case);
            let expected = case
                .member("diagnostics")
                .and_then(Value::as_array)
                .cloned()
                .unwrap();
            let refs: Vec<&Path> = paths.iter().map(PathBuf::as_path).collect();
            let mut reversed = refs.clone();
            reversed.reverse();
            for (order, given) in [("given", &refs), ("reversed", &reversed)] {
                let captured = check_paths(given.as_slice(), true);
                let result = result(&captured);
                let flow = result
                    .files
                    .iter()
                    .find(|file| file.source == paths[0].to_str().unwrap())
                    .ok_or("the flow isn't reported")?;
                compare(&flow.source, &flow.diagnostics, &expected)
                    .map_err(|e| format!("{order}: {e}"))?;
                let errors = expected.iter().any(|d| d["severity"] == "error");
                if flow.valid == errors {
                    return Err(format!("{order}: valid {}", flow.valid));
                }
                let any_invalid = result.files.iter().any(|file| !file.valid);
                if captured.code != if any_invalid { 9 } else { 0 } {
                    return Err(format!("{order}: exit {}", captured.code));
                }
            }
            Ok(())
        })
        .unwrap();
    }

    /// The ID and ID span of every child a flow's top-level steps name, in step order.
    fn children(bytes: &[u8]) -> Vec<(String, ByteSpan)> {
        let Some(Document::V2(command)) = parse_document(bytes).document else {
            panic!("not a valid version 2 file");
        };
        let Run::Flow(block) = &command.run else {
            panic!("not a flow");
        };
        block
            .graph
            .steps
            .iter()
            .map(|step| match &step.body {
                StepBody::Command(child) | StepBody::Flow(child) => {
                    (child.id.clone(), child.id_span)
                }
                StepBody::Scope(_) => panic!("a scope step"),
            })
            .collect()
    }

    fn declared_id(bytes: &[u8]) -> String {
        match parse_document(bytes).document {
            Some(Document::V2(command)) => command.frontmatter.id,
            _ => panic!("not a valid version 2 file"),
        }
    }

    /// A flow checked alone, and with only one of its two children, reports each child it can't
    /// resolve as `child_unresolved` at that child's ID, and human mode says so; a file given
    /// twice, under one path or two spellings of it, is one file, so a child given twice still
    /// resolves.
    #[test]
    fn a_flow_checked_without_its_children_reports_them_unresolved() {
        let manifest = Manifest::load("format", "composition-2").unwrap();
        let case = manifest
            .cases
            .iter()
            .find(|case| case.name == "composes-base-flow")
            .unwrap();
        let temp = Temp::new();
        let paths = write_files(&manifest, &temp, case);
        let flow_bytes = std::fs::read(&paths[0]).unwrap();
        let children = children(&flow_bytes);
        assert_eq!(children.len(), 2);
        let unresolved = |files: &[&PathBuf]| -> Vec<(u64, u64)> {
            let captured = check_paths(files, true);
            let file = result(&captured).files.remove(0);
            assert!(!file.valid);
            assert_eq!(captured.code, 9);
            file.diagnostics
                .iter()
                .map(|d| {
                    assert_eq!(d.code, "child_unresolved");
                    (d.spans[0].start.offset, d.spans[0].end.offset)
                })
                .collect()
        };
        let at = |(_, span): &(String, ByteSpan)| (span.start, span.end);
        assert_eq!(
            unresolved(&[&paths[0]]),
            children.iter().map(at).collect::<Vec<_>>()
        );
        // With one child given, only the other is unresolved.
        let given = declared_id(&std::fs::read(&paths[1]).unwrap());
        let missing: Vec<(u64, u64)> = children
            .iter()
            .filter(|(id, _)| *id != given)
            .map(at)
            .collect();
        assert_eq!(missing.len(), 1);
        assert_eq!(unresolved(&[&paths[0], &paths[1]]), missing);

        let both = check_paths(&[&paths[0], &paths[1], &paths[2], &paths[2]], true);
        assert_eq!(both.code, 0, "{}", both.stdout_text());
        assert_eq!(result(&both).files.len(), 4);
        let spelled = paths[2]
            .parent()
            .unwrap()
            .join(".")
            .join(paths[2].file_name().unwrap());
        let both = check_paths(&[&paths[0], &paths[1], &paths[2], &spelled], true);
        assert_eq!(both.code, 0, "{}", both.stdout_text());
        assert_eq!(result(&both).files[3].source, spelled.to_str().unwrap());

        let human = check_paths(&[&paths[0]], false);
        assert_eq!(human.code, 9);
        let text = human.stdout_text();
        let first = position(&flow_bytes, children[0].1.start);
        assert!(
            text.contains(&format!(
                "{}:{}:{}: error child_unresolved: ",
                paths[0].display(),
                first.line,
                first.column
            )),
            "{text}"
        );
        assert!(
            text.contains(&format!("{}: 2 error(s), 0 warning(s)", paths[0].display())),
            "{text}"
        );
    }

    /// A service is checked and formatted as any version 2 file that runs a process, but its
    /// examples folder is a usage error that reports nothing, since `example.put` refuses a
    /// service's cases: with a case in it and with none.
    #[test]
    fn a_service_checks_and_formats_but_keeps_no_examples() {
        let bytes = std::fs::read(spec_path("format/fixtures/files/service-command.md")).unwrap();
        assert!(matches!(
            parse_document(&bytes).document,
            Some(Document::V2(command)) if command.kind == Kind::Service
        ));
        let temp = Temp::new();
        let file = temp.write("service.md", &bytes);

        let checked = check_paths(&[&file], true);
        assert_eq!(checked.code, 0, "{}", checked.stdout_text());
        let reported = result(&checked).files.remove(0);
        assert!(reported.valid);
        assert!(
            reported
                .diagnostics
                .iter()
                .all(|d| d.severity != overcoil_protocol::envelope::DiagnosticSeverity::Error),
            "{:?}",
            reported.diagnostics
        );

        let formatted = format_path(&file, false);
        assert_eq!(formatted.code, 0, "{}", formatted.stderr_text());
        assert_eq!(formatted.stdout, bytes);

        let with_case = temp.path("service.examples");
        std::fs::create_dir_all(with_case.join("a-case")).unwrap();
        std::fs::write(with_case.join("a-case/example.json"), b"{}").unwrap();
        let empty = temp.path("empty.examples");
        std::fs::create_dir_all(&empty).unwrap();
        for folder in [&with_case, &empty] {
            let captured = examples::check_examples(&file, folder, true);
            assert_eq!(captured.code, 2, "{}", folder.display());
            let document = captured.document();
            assert!(document.result.is_none());
            let error = document.error.unwrap();
            assert_eq!(error.code, "usage_error");
            assert_eq!(error.details["argument"], folder.to_str().unwrap());
        }
    }

    fn format_path(path: &Path, json: bool) -> Captured {
        let path = path.to_str().unwrap();
        let args: Vec<&str> = if json {
            vec!["--json", "format", path]
        } else {
            vec!["format", path]
        };
        cli(&args, b"", &Default::default(), &no_host())
    }

    /// `format` checks one file alone and writes its canonical text: a version 1 file's
    /// serialized again, which formats to itself, and a version 2 file's as given. An invalid
    /// file, a flow alone among them, writes nothing to stdout, exits 9 and lists its
    /// diagnostics on stderr.
    #[test]
    fn format_writes_the_canonical_text_of_one_valid_file() {
        let temp = Temp::new();
        let base = support::base_command();
        let v1 = temp.write("base.md", &base);
        let formatted = format_path(&v1, false);
        assert_eq!(formatted.code, 0, "{}", formatted.stderr_text());
        let again = temp.write("again.md", &formatted.stdout);
        assert_eq!(format_path(&again, false).stdout, formatted.stdout);
        let document = format_path(&v1, true).document();
        assert_eq!(document.command, "format");
        let result = document.result.unwrap();
        assert_eq!(result["valid"], true);
        assert_eq!(
            result["content"].as_str().unwrap().as_bytes(),
            formatted.stdout
        );

        let manifest = Manifest::load("format", "composition-2").unwrap();
        let case = manifest
            .cases
            .iter()
            .find(|case| case.name == "composes-base-flow")
            .unwrap();
        let paths = write_files(&manifest, &temp, case);
        let typed = std::fs::read(&paths[1]).unwrap();
        let as_given = format_path(&paths[1], false);
        assert_eq!(as_given.code, 0, "{}", as_given.stderr_text());
        assert_eq!(as_given.stdout, typed);

        let flow = format_path(&paths[0], false);
        assert_eq!(flow.code, 9);
        assert!(flow.stdout.is_empty());
        assert!(
            flow.stderr_text().contains("child_unresolved"),
            "{}",
            flow.stderr_text()
        );
        let document = format_path(&paths[0], true).document();
        assert_eq!(document.exit_code, 9);
        let result = document.result.unwrap();
        assert_eq!(result["valid"], false);
        assert_eq!(result["content"], Value::Null);

        let broken = temp.write("broken.md", b"---\novercoil: 2\n---\n");
        let refused = format_path(&broken, false);
        assert_eq!(refused.code, 9);
        assert!(refused.stdout.is_empty());

        let missing = format_path(&temp.path("missing.md"), true);
        assert_eq!(missing.code, 2);
        assert_eq!(missing.document().error.unwrap().code, "usage_error");
        let two = cli(
            &[
                "--json",
                "format",
                v1.to_str().unwrap(),
                v1.to_str().unwrap(),
            ],
            b"",
            &Default::default(),
            &no_host(),
        );
        assert_eq!(two.code, 2);

        let binary = binary(&["format", paths[1].to_str().unwrap()], b"");
        assert_eq!(binary.code, 0);
        assert_eq!(binary.stdout, typed);
    }

    /// Every case of `example-2.json` in a folder of its own, checked offline against its
    /// command's file from the manifest's catalogue: each is reported with the fixture's
    /// diagnostics by code, severity and member, but for the Stubs stage, which needs the
    /// catalogue, so the two cases whose only diagnostic is `example_stub_invalid` are reported
    /// valid, and asserted so. A flow's cases are read against its declarations although the
    /// flow alone resolves none of its children.
    #[test]
    fn version_2_cases_read_offline_against_the_file_declarations() {
        let manifest = Manifest::load("results", "example-2").unwrap();
        let temp = Temp::new();
        let mut commands = std::collections::BTreeMap::new();
        for input in manifest.document["catalogue"].as_array().unwrap() {
            let bytes = manifest.input_bytes(input).unwrap();
            let Some(Document::V2(command)) = parse_document(&bytes).document else {
                panic!("a catalogue file isn't a valid version 2 file");
            };
            commands.insert(command.frontmatter.name.clone(), bytes);
        }
        let mut stubs_skipped = Vec::new();
        check_cases(&manifest, |case| {
            let name = case.member("command").and_then(Value::as_str).unwrap();
            let bytes = &commands[name];
            let file = temp.write(&format!("{}.md", case.name), bytes);
            let folder = temp.path(&format!("{}.examples", case.name));
            examples::write_case(&manifest, case, &folder, "the-case");
            let captured = examples::check_examples(&file, &folder, true);
            let result = result(&captured);
            if result.files.len() != 2 || result.files[0].valid == is_flow(bytes) {
                return Err(format!("files {:?}", result.files));
            }
            let all: Vec<Value> = case.expected().unwrap()["diagnostics"]
                .as_array()
                .unwrap()
                .iter()
                .map(|d| serde_json::json!({"code": d["code"], "severity": d["severity"], "field": d["field"]}))
                .collect();
            let expected: Vec<Value> = all
                .iter()
                .filter(|d| d["code"] != "example_stub_invalid")
                .cloned()
                .collect();
            if expected.len() != all.len() {
                stubs_skipped.push(case.name.clone());
            }
            let reported = &result.files[1];
            let got: Vec<Value> = reported
                .diagnostics
                .iter()
                .map(|d| serde_json::json!({"code": d.code, "severity": d.severity, "field": d.field}))
                .collect();
            if got != expected {
                return Err(format!("diagnostics {got:?}, expected {expected:?}"));
            }
            if reported.valid != expected.is_empty() {
                return Err(format!("valid {}", reported.valid));
            }
            Ok(())
        })
        .unwrap();
        assert_eq!(
            stubs_skipped,
            ["stub-outputs-invalid", "stub-ready-on-a-step"]
        );
    }
}
