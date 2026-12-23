//! The parser and the digests against the conformance fixtures under `spec/format/fixtures/`.
//!
//! Every case of every manifest runs, and every recorded member is asserted:
//!
//! - `valid.json`: no error, the warnings exactly (code, severity, span and field), the full-file
//!   revision, the canonical form byte for byte, the executable digest, the parameter-schema
//!   digest, and every member the
//!   parser produces against the recorded canonical form: the frontmatter's behavior fields,
//!   each parameter's written members, the Run block's runner and source, and the argv elements.
//! - `invalid.json`: the diagnostics exactly, in order, and the full-file revision.
//! - `revisions.json`: every base and case parses without error with the recorded revision,
//!   canonical bytes, executable digest and parameter-schema digest, and
//!   `executable_digest_changed` and `schema_digest_changed` say whether the case's digests
//!   differ from its base's.
//! - `examples-folder.json`: the saved examples folder name for each file name.
//!
//! A member the parser doesn't write is compared with the schema's declared default, which is
//! what the canonical form materializes; `must_exist` also follows `kind`, the one rule the
//! digest contract adds. That comparison reads the defaults from `frontmatter.schema.json`, so
//! the crate's own defaults can't drift from the schema's.

use std::collections::BTreeMap;

use overcoil_fixtures::{Manifest, check_cases, pointer, spec_json};
use overcoil_format::{
    ArgvElement, CanonicalForm, Command, Cwd, Diagnostic, Parameter, Parsed, PathKind, Severity,
    examples_folder, executable_digest, full_file_revision, parse, schema_digest,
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

fn actual_diagnostics(parsed: &Parsed) -> Vec<Value> {
    parsed.diagnostics.iter().map(diagnostic_json).collect()
}

fn expected_diagnostics(expected: &Value) -> Result<Vec<Value>, String> {
    expected
        .as_array()
        .map(|list| list.to_vec())
        .ok_or_else(|| "diagnostics isn't a list".to_owned())
}

fn compare_diagnostics(actual: &[Value], expected: &[Value]) -> Result<(), String> {
    if actual == expected {
        return Ok(());
    }
    let render = |list: &[Value]| {
        list.iter()
            .map(|d| format!("    {d}"))
            .collect::<Vec<_>>()
            .join("\n")
    };
    Err(format!(
        "diagnostics differ\n  expected:\n{}\n  actual:\n{}",
        render(expected),
        render(actual)
    ))
}

/// The severity a diagnostic schema's chain of `if`, `then` and `else` gives `code`: the `then`
/// of the first `if` whose code, a `const` or an `enum`, names it, or the last `else`.
pub(crate) fn severity_for<'s>(schema: &'s Value, code: &str) -> Option<&'s Value> {
    let condition = schema.get("if")?.pointer("/properties/code")?;
    let named = condition.get("const").and_then(Value::as_str) == Some(code)
        || condition
            .get("enum")
            .and_then(Value::as_array)
            .is_some_and(|codes| codes.iter().any(|item| item.as_str() == Some(code)));
    let next = if named {
        schema.get("then")?
    } else {
        schema.get("else")?
    };
    match next.get("if") {
        Some(_) => severity_for(next, code),
        None => next.pointer("/properties/severity/const"),
    }
}

/// Checks every diagnostic against `diagnostic.schema.json` without `message`: the code and
/// severity lists, the span shape, the field type, and the severity each code carries.
fn diagnostics_match_schema(parsed: &Parsed, schema: &Value, len: usize) -> Result<(), String> {
    let codes = pointer(schema, "/properties/code/enum").map_err(|e| e.to_string())?;
    let severities = pointer(schema, "/properties/severity/enum").map_err(|e| e.to_string())?;
    let listed = |list: &Value, text: &str| {
        list.as_array()
            .is_some_and(|items| items.iter().any(|item| item.as_str() == Some(text)))
    };
    let mut previous: Option<(u64, u64, &str)> = None;
    for diagnostic in &parsed.diagnostics {
        let code = diagnostic.code.as_str();
        let severity = diagnostic.severity.as_str();
        if !listed(codes, code) || !listed(severities, severity) {
            return Err(format!("{code} or {severity} isn't in the schema"));
        }
        if severity_for(schema, code).and_then(Value::as_str) != Some(severity) {
            return Err(format!("{code} carries severity {severity}"));
        }
        let (start, end) = (diagnostic.span.start, diagnostic.span.end);
        if start > end || end > len as u64 {
            return Err(format!(
                "{code} spans {start}..{end} in a file of {len} bytes"
            ));
        }
        if let Some(field) = &diagnostic.field
            && !field.is_empty()
            && !field.starts_with('/')
        {
            return Err(format!("{code} has field {field:?}, not a JSON Pointer"));
        }
        let key = (start, end, code);
        if let Some(previous) = previous
            && previous > key
        {
            return Err(format!("{previous:?} is reported before {key:?}"));
        }
        previous = Some(key);
    }
    Ok(())
}

fn canonical_text(canonical: &Value) -> Result<&str, String> {
    canonical
        .as_str()
        .ok_or_else(|| "canonical isn't a JSON string".to_owned())
}

fn canonical_value(canonical: &Value) -> Result<Value, String> {
    serde_json::from_str(canonical_text(canonical)?)
        .map_err(|error| format!("canonical isn't JSON: {error}"))
}

fn recorded_string<'c>(case: &'c Value, member: &str) -> Result<&'c str, String> {
    case.get(member)
        .and_then(Value::as_str)
        .ok_or_else(|| format!("no {member}"))
}

/// A parameter member the frontmatter leaves out, as the canonical form materializes it: the
/// schema's default, `must_exist` implied by `kind`, or null.
fn materialized_default(
    schema: &Value,
    parameter_type: &str,
    member: &str,
    kind: Option<PathKind>,
) -> Value {
    if member == "must_exist" && matches!(kind, Some(PathKind::File | PathKind::Directory)) {
        return Value::Bool(true);
    }
    if let Ok(value) = pointer(
        schema,
        &format!("/$defs/parameter/properties/{member}/default"),
    ) {
        return value.clone();
    }
    let branches = schema["$defs"]["parameter"]["allOf"]
        .as_array()
        .cloned()
        .unwrap_or_default();
    branches
        .iter()
        .find(|branch| branch["if"]["properties"]["type"]["const"].as_str() == Some(parameter_type))
        .and_then(|branch| {
            branch
                .pointer(&format!("/then/properties/{member}/default"))
                .cloned()
        })
        .unwrap_or(Value::Null)
}

fn compare_parameter(written: &Parameter, canonical: &Value, schema: &Value) -> Result<(), String> {
    let written_json = serde_json::to_value(written).map_err(|e| e.to_string())?;
    let members = canonical
        .as_object()
        .ok_or_else(|| "a canonical parameter isn't an object".to_owned())?;
    let parameter_type = written.parameter_type().as_str();
    let kind = match written {
        Parameter::Path { kind, .. } => *kind,
        _ => None,
    };
    for (member, value) in members {
        let expected = match written_json.get(member) {
            Some(written) => written.clone(),
            None => materialized_default(schema, parameter_type, member, kind),
        };
        if *value != expected {
            return Err(format!(
                "parameter {} member {member}: canonical {value}, parsed {expected}",
                written.name()
            ));
        }
    }
    for member in written_json.as_object().into_iter().flat_map(|o| o.keys()) {
        if member != "description" && !members.contains_key(member) {
            return Err(format!(
                "parameter {} writes {member}, which the canonical form lacks",
                written.name()
            ));
        }
    }
    Ok(())
}

/// Every member the parser produces against the canonical form the fixture records.
fn compare_with_canonical(
    command: &Command,
    canonical: &Value,
    frontmatter_schema: &Value,
) -> Result<(), String> {
    let canonical = canonical_value(canonical)?;
    let frontmatter = &command.frontmatter;
    let top_default = |member: &str| {
        pointer(frontmatter_schema, &format!("/properties/{member}/default"))
            .cloned()
            .unwrap_or(Value::Null)
    };
    let mut checks: Vec<(&str, Value)> = vec![
        ("format", json!(frontmatter.overcoil)),
        ("id", json!(frontmatter.id)),
        ("risk", json!(frontmatter.risk.as_str())),
        (
            "cwd",
            match &frontmatter.cwd {
                Cwd::Absolute(path) => json!({"path": path, "workspace": null}),
                Cwd::Workspace { workspace, path } => json!({"path": path, "workspace": workspace}),
            },
        ),
        (
            "env",
            frontmatter
                .env
                .as_ref()
                .map(|env| serde_json::to_value(env).unwrap_or(Value::Null))
                .unwrap_or_else(|| top_default("env")),
        ),
        (
            "profiles",
            frontmatter
                .profiles
                .as_ref()
                .map_or_else(|| top_default("profiles"), |p| json!(p)),
        ),
        (
            "timeout_seconds",
            frontmatter
                .timeout_seconds
                .map_or_else(|| top_default("timeout_seconds"), |t| json!(t)),
        ),
        (
            "success_exit_codes",
            frontmatter
                .success_exit_codes
                .as_ref()
                .map_or_else(|| top_default("success_exit_codes"), |c| json!(c)),
        ),
        ("run/runner", json!(command.run.runner.as_str())),
        ("run/source", json!(command.run.source)),
    ];
    for (member, produced) in checks.drain(..) {
        let recorded = canonical
            .pointer(&format!("/{member}"))
            .ok_or_else(|| format!("canonical has no {member}"))?;
        if *recorded != produced {
            return Err(format!("{member}: canonical {recorded}, parsed {produced}"));
        }
    }
    let written_params = frontmatter.params.as_deref().unwrap_or(&[]);
    let canonical_params = canonical["params"]
        .as_array()
        .ok_or_else(|| "canonical params isn't a list".to_owned())?;
    if written_params.len() != canonical_params.len() {
        return Err(format!(
            "params: canonical has {}, parsed {}",
            canonical_params.len(),
            written_params.len()
        ));
    }
    for (written, recorded) in written_params.iter().zip(canonical_params) {
        compare_parameter(written, recorded, frontmatter_schema)?;
    }
    compare_schedule(
        frontmatter.schedule.as_deref(),
        &canonical,
        frontmatter_schema,
    )?;
    compare_argv(command)
}

/// The written schedule against the canonical form's: absent exactly when the file has none,
/// and each entry's `timing` as written, with `inputs`, `missed` and `overlap` as written or, when
/// left out, the default the frontmatter schema declares for them.
pub fn compare_schedule(
    written: Option<&[overcoil_format::schedule::ScheduleEntry]>,
    canonical: &Value,
    frontmatter_schema: &Value,
) -> Result<(), String> {
    let recorded = canonical.get("schedule");
    let Some(written) = written else {
        return match recorded {
            None => Ok(()),
            Some(_) => Err("canonical has a schedule the file doesn\u{2019}t".to_owned()),
        };
    };
    let recorded = recorded
        .and_then(Value::as_array)
        .ok_or("the file has a schedule and canonical has none")?;
    if recorded.len() != written.len() {
        return Err(format!(
            "schedule: canonical has {} entries, parsed {}",
            recorded.len(),
            written.len()
        ));
    }
    for (entry, recorded) in written.iter().zip(recorded) {
        let entry = serde_json::to_value(entry).map_err(|error| error.to_string())?;
        for member in ["timing", "inputs", "missed", "overlap"] {
            let produced = entry.get(member).cloned().unwrap_or_else(|| {
                pointer(
                    frontmatter_schema,
                    &format!("/$defs/schedule_entry/properties/{member}/default"),
                )
                .cloned()
                .unwrap_or(Value::Null)
            });
            if recorded.get(member) != Some(&produced) {
                return Err(format!(
                    "schedule {member}: canonical {:?}, parsed {produced}",
                    recorded.get(member)
                ));
            }
        }
    }
    Ok(())
}

/// The argv elements against the block source read back as JSON.
fn compare_argv(command: &Command) -> Result<(), String> {
    if command.run.runner.as_str() != "argv" {
        if !command.run.argv.is_empty() {
            return Err("a bash block has argv elements".to_owned());
        }
        return Ok(());
    }
    let source: Value = serde_json::from_str(&command.run.source)
        .map_err(|error| format!("the argv source isn't JSON: {error}"))?;
    let expected: Vec<ArgvElement> = source
        .as_array()
        .ok_or_else(|| "the argv source isn't an array".to_owned())?
        .iter()
        .map(|element| match element {
            Value::String(text) => Ok(ArgvElement::Literal(text.clone())),
            Value::Object(members) => members
                .get("param")
                .and_then(Value::as_str)
                .map(|name| ArgvElement::Param(name.to_owned()))
                .ok_or_else(|| format!("unexpected element {element}")),
            other => Err(format!("unexpected element {other}")),
        })
        .collect::<Result<_, _>>()?;
    if command.run.argv != expected {
        return Err(format!(
            "argv elements differ\n  expected: {expected:?}\n  actual:   {:?}",
            command.run.argv
        ));
    }
    Ok(())
}

/// The canonical bytes, the executable digest and the parameter-schema digest against the
/// recorded ones.
fn compare_digest(
    command: &Command,
    canonical: &Value,
    digest: &str,
    recorded_schema_digest: &str,
) -> Result<(), String> {
    let recorded = canonical_text(canonical)?;
    let produced = CanonicalForm::from_command(command).to_bytes();
    if produced != recorded.as_bytes() {
        return Err(format!(
            "canonical bytes differ\n  recorded: {recorded}\n  produced: {}",
            String::from_utf8_lossy(&produced)
        ));
    }
    let computed = executable_digest(command);
    if computed != digest {
        return Err(format!(
            "executable digest: recorded {digest}, computed {computed}"
        ));
    }
    let computed = schema_digest(command);
    if computed != recorded_schema_digest {
        return Err(format!(
            "schema digest: recorded {recorded_schema_digest}, computed {computed}"
        ));
    }
    Ok(())
}

fn compare_revision(bytes: &[u8], revision: &str) -> Result<(), String> {
    let computed = full_file_revision(bytes);
    if computed != revision {
        return Err(format!(
            "revision: recorded {revision}, computed {computed}"
        ));
    }
    Ok(())
}

fn parse_case(manifest: &Manifest, input: &Value) -> Result<(Parsed, Vec<u8>), String> {
    let bytes = manifest
        .input_bytes(input)
        .map_err(|error| format!("input can't be built: {error}"))?;
    Ok((parse(&bytes), bytes))
}

/// A valid file's command, with its revision, canonical bytes and digest checked against the
/// recorded members of `case`.
fn valid_command(
    manifest: &Manifest,
    case: &Value,
    frontmatter_schema: &Value,
) -> Result<Command, String> {
    let input = case.get("input").ok_or("no input")?;
    let (parsed, bytes) = parse_case(manifest, input)?;
    if !parsed.is_valid() {
        return Err(format!(
            "a valid file has an error: {:?}",
            parsed.diagnostics
        ));
    }
    let command = parsed.command.ok_or("a valid file has no command")?;
    compare_revision(&bytes, recorded_string(case, "revision")?)?;
    let canonical = case.get("canonical").ok_or("no canonical")?;
    compare_with_canonical(&command, canonical, frontmatter_schema)?;
    compare_digest(
        &command,
        canonical,
        recorded_string(case, "executable_digest")?,
        recorded_string(case, "schema_digest")?,
    )?;
    Ok(command)
}

#[test]
fn valid_files_parse_with_their_warnings_revision_canonical_bytes_and_digest() {
    let manifest = Manifest::load("format", "valid").unwrap();
    let diagnostic_schema = spec_json("format/diagnostic.schema.json").unwrap();
    let frontmatter_schema = spec_json("format/frontmatter.schema.json").unwrap();
    check_cases(&manifest, |case| {
        let input = case.input().ok_or("no input")?;
        let (parsed, bytes) = parse_case(&manifest, input)?;
        diagnostics_match_schema(&parsed, &diagnostic_schema, bytes.len())?;
        let expected = expected_diagnostics(case.member("diagnostics").ok_or("no diagnostics")?)?;
        compare_diagnostics(&actual_diagnostics(&parsed), &expected)?;
        valid_command(&manifest, &case.value, &frontmatter_schema).map(drop)
    })
    .unwrap();
}

/// Each diagnostic's message sets its apostrophes as every sentence for a person does
/// (`spec/format/diagnostics.md`, messages).
pub fn typeset(diagnostics: &[Diagnostic]) -> Result<(), String> {
    match diagnostics.iter().find_map(|diagnostic| {
        overcoil_fixtures::words::straight_apostrophe(diagnostic.message.as_deref()?)
    }) {
        Some(word) => Err(format!(
            "a message writes {word} with a straight apostrophe"
        )),
        None => Ok(()),
    }
}

#[test]
fn invalid_files_report_their_diagnostics_exactly_and_keep_a_revision() {
    let manifest = Manifest::load("format", "invalid").unwrap();
    let diagnostic_schema = spec_json("format/diagnostic.schema.json").unwrap();
    check_cases(&manifest, |case| {
        let input = case.input().ok_or("no input")?;
        let (parsed, bytes) = parse_case(&manifest, input)?;
        diagnostics_match_schema(&parsed, &diagnostic_schema, bytes.len())?;
        let expected = expected_diagnostics(case.member("diagnostics").ok_or("no diagnostics")?)?;
        compare_diagnostics(&actual_diagnostics(&parsed), &expected)?;
        typeset(&parsed.diagnostics)?;
        if parsed.is_valid() || parsed.command.is_some() {
            return Err("an invalid file parsed as valid".to_owned());
        }
        if !parsed
            .diagnostics
            .iter()
            .any(|d| d.severity == Severity::Error)
        {
            return Err("an invalid file has no error".to_owned());
        }
        compare_revision(&bytes, recorded_string(&case.value, "revision")?)
    })
    .unwrap();
}

#[test]
fn revisions_change_the_digest_exactly_when_the_manifest_says() {
    let manifest = Manifest::load("format", "revisions").unwrap();
    let frontmatter_schema = spec_json("format/frontmatter.schema.json").unwrap();
    let bases: BTreeMap<String, Value> = manifest.document["bases"]
        .as_object()
        .expect("revisions.json has bases")
        .iter()
        .map(|(name, base)| (name.clone(), base.clone()))
        .collect();
    for (name, base) in &bases {
        valid_command(&manifest, base, &frontmatter_schema)
            .unwrap_or_else(|error| panic!("base {name}: {error}"));
    }
    check_cases(&manifest, |case| {
        let before = recorded_string(&case.value, "before")?;
        let base = bases
            .get(before)
            .ok_or_else(|| format!("no base {before}"))?;
        let changed = case
            .member("executable_digest_changed")
            .and_then(Value::as_bool)
            .ok_or("no executable_digest_changed")?;
        // A case that changes the digest records its own canonical form; one that doesn't
        // shares its base's.
        let mut expected = case.value.clone();
        if !changed {
            if expected.get("canonical").is_some() {
                return Err("an unchanged case records its own canonical form".to_owned());
            }
            expected["canonical"] = base["canonical"].clone();
        }
        valid_command(&manifest, &expected, &frontmatter_schema)?;
        for (member, flag) in [
            ("executable_digest", "executable_digest_changed"),
            ("schema_digest", "schema_digest_changed"),
        ] {
            let recorded_changed = case
                .member(flag)
                .and_then(Value::as_bool)
                .ok_or_else(|| format!("no {flag}"))?;
            let base_digest = recorded_string(base, member)?;
            let digest = recorded_string(&case.value, member)?;
            if (digest != base_digest) != recorded_changed {
                return Err(format!(
                    "{flag} is {recorded_changed}, but the {member} {} the base's",
                    if digest == base_digest {
                        "equals"
                    } else {
                        "differs from"
                    }
                ));
            }
        }
        // The declarations are part of the canonical form, so a case can't change the schema
        // digest without changing the executable digest.
        if case
            .member("schema_digest_changed")
            .and_then(Value::as_bool)
            == Some(true)
            && !changed
        {
            return Err("the schema digest changed but the executable digest didn't".to_owned());
        }
        Ok(())
    })
    .unwrap();
}

#[test]
fn examples_folders_follow_the_file_name() {
    let manifest = Manifest::load("format", "examples-folder").unwrap();
    check_cases(&manifest, |case| {
        let name = case
            .input()
            .and_then(|input| input.get("text"))
            .and_then(Value::as_str)
            .ok_or("the input is a file name as text")?;
        let folder = case.member("folder").ok_or("no folder")?;
        let expected = match folder {
            Value::Null => None,
            Value::String(folder) => Some(folder.clone()),
            other => return Err(format!("folder is {other}, not a string or null")),
        };
        let computed = examples_folder(name);
        if computed != expected {
            return Err(format!(
                "folder: recorded {expected:?}, computed {computed:?}"
            ));
        }
        Ok(())
    })
    .unwrap();
}
