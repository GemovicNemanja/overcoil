//! Creation content against the conformance fixtures under `spec/format/fixtures/`
//! (`spec/format/parsing.md`, creation content).
//!
//! - Every valid file, with its `id` member removed, is valid creation content: given the same
//!   ID back, the file it becomes has the recorded executable and parameter-schema digests, and
//!   its warnings are the file's warnings, located in the content.
//! - Every invalid file that holds an `id` member isn't creation content; one that holds none
//!   reports the recorded diagnostics exactly, with no `id` reported missing, except an empty
//!   frontmatter, which the inserted `id` makes a mapping.
//! - `parse_document_creation` judges every version 1 file as `parse_creation` does, and walks
//!   `valid-2.json` and `invalid-2.json` the same way: a valid version 2 file without its `id`
//!   has the recorded digests and its warnings, and an invalid one reports its recorded
//!   diagnostics, or, without its `id`, the file's own but the missing `id`.

use overcoil_fixtures::{Manifest, check_cases};
use overcoil_format::{
    Creation, Diagnostic, DiagnosticCode, Document, DocumentCreation, executable_digest, has_id,
    parse, parse_creation, parse_document, parse_document_creation, remove_member, schema_digest,
};
use serde_json::{Value, json};

fn diagnostic_json(diagnostic: &Diagnostic) -> Value {
    json!({
        "code": diagnostic.code.as_str(),
        "severity": diagnostic.severity.as_str(),
        "field": diagnostic.field,
        "span": {"start": diagnostic.span.start, "end": diagnostic.span.end},
    })
}

/// The members of a diagnostic that don't depend on where the `id` line stood.
fn kind(diagnostic: &Diagnostic) -> (DiagnosticCode, Option<String>) {
    (diagnostic.code, diagnostic.field.clone())
}

#[test]
fn a_valid_file_without_its_id_is_valid_creation_content() {
    let manifest = Manifest::load("format", "valid").unwrap();
    check_cases(&manifest, |case| {
        let input = case.input().ok_or("no input")?;
        let bytes = manifest
            .input_bytes(input)
            .map_err(|error| format!("input can't be built: {error}"))?;
        let original = parse(&bytes);
        let command = original
            .command
            .as_ref()
            .ok_or("a valid file has no command")?;
        let content = remove_member(&bytes, "id").map_err(|error| error.to_string())?;
        if has_id(&content) {
            return Err("the id member is still there".to_owned());
        }
        let Creation::Parsed {
            parsed,
            diagnostics,
            ..
        } = parse_creation(&content, &command.frontmatter.id)
        else {
            return Err("content without an id isn't creation content".to_owned());
        };
        let written = parsed
            .command
            .as_ref()
            .ok_or_else(|| format!("creation content is invalid: {:?}", parsed.diagnostics))?;
        let recorded = |member: &str| {
            case.value
                .get(member)
                .and_then(Value::as_str)
                .map(str::to_owned)
                .ok_or_else(|| format!("no {member}"))
        };
        if executable_digest(written) != recorded("executable_digest")? {
            return Err("the executable digest differs from the file's".to_owned());
        }
        if schema_digest(written) != recorded("schema_digest")? {
            return Err("the parameter-schema digest differs from the file's".to_owned());
        }
        let expected: Vec<_> = original.diagnostics.iter().map(kind).collect();
        let found: Vec<_> = diagnostics.iter().map(kind).collect();
        if found != expected {
            return Err(format!("warnings {found:?}, expected {expected:?}"));
        }
        if diagnostics
            .iter()
            .any(|d| d.span.start > d.span.end || d.span.end as usize > content.len())
        {
            return Err("a span leaves the content".to_owned());
        }
        Ok(())
    })
    .unwrap();
}

#[test]
fn an_invalid_file_is_reported_as_creation_content_would_be() {
    let manifest = Manifest::load("format", "invalid").unwrap();
    check_cases(&manifest, |case| {
        let input = case.input().ok_or("no input")?;
        let bytes = manifest
            .input_bytes(input)
            .map_err(|error| format!("input can't be built: {error}"))?;
        let id = "4b3a2c1d-0e9f-4a8b-9c7d-6e5f4a3b2c1d";
        match parse_creation(&bytes, id) {
            Creation::IdPresent if has_id(&bytes) => Ok(()),
            Creation::IdPresent => Err("no id member, yet not creation content".to_owned()),
            Creation::Parsed { .. } if has_id(&bytes) => {
                Err("an id member, yet creation content".to_owned())
            }
            Creation::Parsed { diagnostics, .. } => {
                let expected: Vec<Value> = case
                    .member("diagnostics")
                    .and_then(Value::as_array)
                    .ok_or("no diagnostics")?
                    .iter()
                    .filter(|d| !(d["code"] == "field_missing" && d["field"] == "/id"))
                    .cloned()
                    .collect();
                let found: Vec<Value> = diagnostics.iter().map(diagnostic_json).collect();
                if found == expected {
                    return Ok(());
                }
                // An empty frontmatter becomes a mapping that holds the `id`, so what it
                // reports is every other required member missing, at the opening `---`.
                let empty = expected.len() == 1
                    && expected[0]["code"] == "field_type"
                    && expected[0]["field"] == "";
                let missing: Vec<Value> = ["/overcoil", "/name", "/title", "/risk", "/cwd"]
                    .iter()
                    .map(|field| {
                        json!({"code": "field_missing", "severity": "error", "field": field,
                               "span": {"start": 0, "end": 3}})
                    })
                    .collect();
                if empty && found == missing {
                    return Ok(());
                }
                Err(format!("diagnostics {found:?}, expected {expected:?}"))
            }
        }
    })
    .unwrap();
}

/// `parse_document_creation` judges a version 1 file as `parse_creation` does: the same file,
/// validity and located diagnostics, whatever the file.
#[test]
fn document_creation_judges_version_1_content_as_creation_does() {
    let id = "4b3a2c1d-0e9f-4a8b-9c7d-6e5f4a3b2c1d";
    for name in ["valid", "invalid"] {
        let manifest = Manifest::load("format", name).unwrap();
        for case in &manifest.cases {
            let bytes = manifest.input_bytes(case.input().unwrap()).unwrap();
            let case = &case.name;
            let content = remove_member(&bytes, "id").unwrap_or(bytes);
            match (
                parse_creation(&content, id),
                parse_document_creation(&content, id),
            ) {
                (Creation::IdPresent, DocumentCreation::IdPresent) => {}
                (
                    Creation::Parsed {
                        file,
                        parsed,
                        diagnostics,
                    },
                    DocumentCreation::Parsed {
                        file: document_file,
                        parsed: document,
                        diagnostics: document_diagnostics,
                    },
                ) => {
                    // A version the file's reader doesn't take is reported by both, each saying
                    // which versions it takes, so messages aren't compared.
                    let shown = |list: &[Diagnostic]| -> Vec<Value> {
                        list.iter().map(diagnostic_json).collect()
                    };
                    assert_eq!(document_file, file, "{name}/{case}");
                    assert_eq!(
                        shown(&document_diagnostics),
                        shown(&diagnostics),
                        "{name}/{case}"
                    );
                    assert_eq!(document.is_valid(), parsed.is_valid(), "{name}/{case}");
                }
                (one, two) => panic!("{name}/{case}: {one:?} against {two:?}"),
            }
        }
    }
}

#[test]
fn a_valid_version_2_file_without_its_id_is_valid_creation_content() {
    let manifest = Manifest::load("format", "valid-2").unwrap();
    check_cases(&manifest, |case| {
        let bytes = manifest
            .input_bytes(case.input().ok_or("no input")?)
            .map_err(|error| format!("input can't be built: {error}"))?;
        let original = parse_document(&bytes);
        let id = match original
            .document
            .as_ref()
            .ok_or("a valid file has no command")?
        {
            Document::V2(command) => command.frontmatter.id.clone(),
            Document::V1(_) => return Err("a version 2 case read as version 1".to_owned()),
        };
        let content = remove_member(&bytes, "id").map_err(|error| error.to_string())?;
        if has_id(&content) || !has_id(&bytes) {
            return Err("has_id doesn't find the version 2 file's id".to_owned());
        }
        if parse_creation(&bytes, &id) != Creation::IdPresent {
            return Err("a version 2 file with an id is creation content".to_owned());
        }
        let DocumentCreation::Parsed {
            file,
            parsed,
            diagnostics,
        } = parse_document_creation(&content, &id)
        else {
            return Err("content without an id isn't creation content".to_owned());
        };
        let written = parsed
            .document
            .as_ref()
            .ok_or_else(|| format!("creation content is invalid: {:?}", parsed.diagnostics))?;
        let recorded = |member: &str| {
            case.value
                .get(member)
                .and_then(Value::as_str)
                .map(str::to_owned)
                .ok_or_else(|| format!("no {member}"))
        };
        if written.executable_digest() != recorded("executable_digest")? {
            return Err("the executable digest differs from the file's".to_owned());
        }
        if written.schema_digest() != recorded("schema_digest")? {
            return Err("the parameter-schema digest differs from the file's".to_owned());
        }
        if remove_member(&file, "id").map_err(|error| error.to_string())? != content {
            return Err("the written file differs from the content by more than its id".to_owned());
        }
        let expected: Vec<_> = original.diagnostics.iter().map(kind).collect();
        let found: Vec<_> = diagnostics.iter().map(kind).collect();
        if found != expected {
            return Err(format!("warnings {found:?}, expected {expected:?}"));
        }
        if diagnostics
            .iter()
            .any(|d| d.span.start > d.span.end || d.span.end as usize > content.len())
        {
            return Err("a span leaves the content".to_owned());
        }
        Ok(())
    })
    .unwrap();
}

#[test]
fn an_invalid_version_2_file_is_reported_as_creation_content_would_be() {
    let manifest = Manifest::load("format", "invalid-2").unwrap();
    check_cases(&manifest, |case| {
        let bytes = manifest
            .input_bytes(case.input().ok_or("no input")?)
            .map_err(|error| format!("input can't be built: {error}"))?;
        let id = "4b3a2c1d-0e9f-4a8b-9c7d-6e5f4a3b2c1d";
        match parse_document_creation(&bytes, id) {
            DocumentCreation::IdPresent if has_id(&bytes) => Ok(()),
            DocumentCreation::IdPresent => Err("no id member, yet not creation content".to_owned()),
            DocumentCreation::Parsed { .. } if has_id(&bytes) => {
                Err("an id member, yet creation content".to_owned())
            }
            DocumentCreation::Parsed { diagnostics, .. } => {
                let expected: Vec<Value> = case
                    .member("diagnostics")
                    .and_then(Value::as_array)
                    .ok_or("no diagnostics")?
                    .iter()
                    .filter(|d| !(d["code"] == "field_missing" && d["field"] == "/id"))
                    .cloned()
                    .collect();
                let found: Vec<Value> = diagnostics.iter().map(diagnostic_json).collect();
                if found == expected {
                    return Ok(());
                }
                Err(format!("diagnostics {found:?}, expected {expected:?}"))
            }
        }
    })
    .unwrap();
    // Most invalid cases hold an id; the content of each without it reports the file's own
    // diagnostics but those about the id.
    check_cases(&manifest, |case| {
        let bytes = manifest
            .input_bytes(case.input().ok_or("no input")?)
            .map_err(|error| format!("input can't be built: {error}"))?;
        let Ok(content) = remove_member(&bytes, "id") else {
            return Ok(());
        };
        if content == bytes {
            return Ok(());
        }
        let DocumentCreation::Parsed {
            parsed,
            diagnostics,
            ..
        } = parse_document_creation(&content, "4b3a2c1d-0e9f-4a8b-9c7d-6e5f4a3b2c1d")
        else {
            return Err("content without an id isn't creation content".to_owned());
        };
        let expected: Vec<_> = parse_document(&bytes)
            .diagnostics
            .iter()
            .filter(|d| d.field.as_deref() != Some("/id"))
            .map(kind)
            .collect();
        let found: Vec<_> = diagnostics.iter().map(kind).collect();
        if parsed.is_valid() == parse_document(&content).is_valid() && found.is_empty() {
            return Err("content without an id reports nothing".to_owned());
        }
        if found != expected {
            return Err(format!("diagnostics {found:?}, expected {expected:?}"));
        }
        Ok(())
    })
    .unwrap();
}

/// The ID is the last line of the frontmatter, plain when it begins with a letter and in double
/// quotes when it begins with a digit, and nothing else in the content changes.
#[test]
fn the_id_is_the_frontmatter_s_last_line_quoted_only_after_a_digit() {
    let content = "---\r\novercoil: 1\r\nname: sample\r\ntitle: Sample\r\nrisk: low\r\ncwd: /tmp\r\n---\r\n\r\n# Sample\r\n\r\n## Run\r\n\r\n```argv\r\n[\"/usr/bin/true\"]\r\n```\r\n";
    for (id, line) in [
        (
            "bc22a7d9-4f7a-4b6c-8d4e-3f2a1b0c9d8e",
            "id: bc22a7d9-4f7a-4b6c-8d4e-3f2a1b0c9d8e\r\n",
        ),
        (
            "716627e9-4f7a-4b6c-8d4e-3f2a1b0c9d8e",
            "id: \"716627e9-4f7a-4b6c-8d4e-3f2a1b0c9d8e\"\r\n",
        ),
    ] {
        let Creation::Parsed { file, parsed, .. } = parse_creation(content.as_bytes(), id) else {
            panic!("content without an id isn't creation content");
        };
        let expected = content.replacen("cwd: /tmp\r\n---", &format!("cwd: /tmp\r\n{line}---"), 1);
        assert_eq!(String::from_utf8(file).unwrap(), expected);
        assert_eq!(parsed.command.unwrap().frontmatter.id, id);
    }
}
