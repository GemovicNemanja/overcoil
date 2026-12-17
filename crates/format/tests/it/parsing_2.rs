//! Format version 2 against the conformance fixtures under `spec/format/fixtures/`, read with
//! `parse_document`, and the version 1 entry point's refusal of every version 2 file.
//!
//! - `valid-2.json`: no error, the warnings exactly, the full-file revision, the version 2
//!   canonical form byte for byte, both digests, and every span and field the flow graph records
//!   against the file and the recorded canonical form.
//! - `invalid-2.json`: the diagnostics exactly, in order, checked against
//!   `diagnostic-2.schema.json`, and the full-file revision.
//! - `revisions-2.json`: every base and case is valid with the recorded revision, canonical bytes
//!   and digests, and each `_changed` flag says whether a digest differs from its base's.
//! - `composition-2.json`: every file of every case passes the first six stages with no error;
//!   the composition diagnostics themselves are the `catalogue` crate's.
//! - Every version 1 manifest gives the same diagnostics, command and digests through
//!   `parse_document` as through `parse`, and `parse` reports every valid version 2 file as
//!   `format_version_unsupported` and gives no command.

use std::collections::BTreeMap;

use overcoil_fixtures::{Manifest, check_cases, pointer, spec_json};
use overcoil_format::v2::{
    self, Assertion, Binding, Condition, ConditionForm, FlowGraph, FlowName, FlowStep, Kind,
    Source, SourceForm, StepBody,
};
use overcoil_format::{
    CanonicalForm, Diagnostic, DiagnosticCode, Document, ParsedDocument, Severity,
    full_file_revision, parse, parse_document,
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

fn compare_diagnostics(actual: &[Diagnostic], expected: &Value) -> Result<(), String> {
    let actual: Vec<Value> = actual.iter().map(diagnostic_json).collect();
    let expected = expected
        .as_array()
        .ok_or_else(|| "diagnostics isn't a list".to_owned())?;
    if actual == *expected {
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
        render(&actual)
    ))
}

/// Every diagnostic against `diagnostic-2.schema.json`: a version 1 code with the severity
/// `diagnostic.schema.json` gives it, or a code version 2 adds with its severity; spans inside
/// the file; fields that are JSON Pointers; and the order.
fn diagnostics_match_schema(diagnostics: &[Diagnostic], len: usize) -> Result<(), String> {
    let one = spec_json("format/diagnostic.schema.json").map_err(|e| e.to_string())?;
    let two = spec_json("format/diagnostic-2.schema.json").map_err(|e| e.to_string())?;
    let added = &two["oneOf"][1];
    let listed = |list: &Value, code: &str| {
        list.as_array()
            .is_some_and(|items| items.iter().any(|item| item.as_str() == Some(code)))
    };
    let mut previous: Option<(u64, u64, &str)> = None;
    for diagnostic in diagnostics {
        let code = diagnostic.code.as_str();
        let severity = diagnostic.severity.as_str();
        let expected = if listed(&one["properties"]["code"]["enum"], code) {
            if one["if"]["properties"]["code"]["const"].as_str() == Some(code) {
                &one["then"]["properties"]["severity"]["const"]
            } else {
                &one["else"]["properties"]["severity"]["const"]
            }
        } else if listed(&added["properties"]["code"]["enum"], code) {
            if listed(&added["if"]["properties"]["code"]["enum"], code) {
                &added["then"]["properties"]["severity"]["const"]
            } else {
                &added["else"]["properties"]["severity"]["const"]
            }
        } else {
            return Err(format!("{code} isn't in either schema"));
        };
        if expected.as_str() != Some(severity) {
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
        if previous.is_some_and(|previous| previous > key) {
            return Err(format!("{previous:?} is reported before {key:?}"));
        }
        previous = Some(key);
    }
    Ok(())
}

fn recorded<'c>(case: &'c Value, member: &str) -> Result<&'c str, String> {
    case.get(member)
        .and_then(Value::as_str)
        .ok_or_else(|| format!("no {member}"))
}

fn build(manifest: &Manifest, input: &Value) -> Result<Vec<u8>, String> {
    manifest
        .input_bytes(input)
        .map_err(|error| format!("input can't be built: {error}"))
}

/// A valid file's version 2 command, with its revision, canonical bytes, digests and graph
/// checked against the recorded members of `case`.
fn valid_command(manifest: &Manifest, case: &Value) -> Result<v2::Command, String> {
    let bytes = build(manifest, case.get("input").ok_or("no input")?)?;
    let parsed = parse_document(&bytes);
    diagnostics_match_schema(&parsed.diagnostics, bytes.len())?;
    compare_diagnostics(
        &parsed.diagnostics,
        case.get("diagnostics").unwrap_or(&json!([])),
    )?;
    let document = parsed.document.ok_or("a valid file has no command")?;
    let revision = full_file_revision(&bytes);
    if revision != recorded(case, "revision")? {
        return Err(format!("revision: computed {revision}"));
    }
    let canonical = recorded(case, "canonical")?;
    let produced = document.canonical_bytes();
    if produced != canonical.as_bytes() {
        return Err(format!(
            "canonical bytes differ\n  recorded: {canonical}\n  produced: {}",
            String::from_utf8_lossy(&produced)
        ));
    }
    for (member, computed) in [
        ("executable_digest", document.executable_digest()),
        ("schema_digest", document.schema_digest()),
    ] {
        if computed != recorded(case, member)? {
            return Err(format!("{member}: computed {computed}"));
        }
    }
    let Document::V2(command) = document else {
        return Err("a version 2 file parsed as version 1".to_owned());
    };
    let command = *command;
    let canonical: Value = serde_json::from_str(canonical).map_err(|e| e.to_string())?;
    if command.canonical_form() != canonical {
        return Err("the canonical form differs from its own bytes".to_owned());
    }
    crate::parsing::compare_schedule(
        command.frontmatter.schedule.as_deref(),
        &canonical,
        &spec_json("format/frontmatter.schema.json").map_err(|e| e.to_string())?,
    )?;
    if let v2::Run::Flow(block) = &command.run {
        if command.kind != Kind::Flow {
            return Err(format!("a flow block's kind is {}", command.kind));
        }
        let value = &canonical["run"]["flow"];
        if block.canonical != *value {
            return Err("the flow block's canonical value differs".to_owned());
        }
        check_graph(&block.graph, value, &bytes)?;
    }
    Ok(command)
}

/// The text a span covers, with the quotes of a quoted scalar removed.
fn spanned(bytes: &[u8], name: &FlowName) -> Result<String, String> {
    let text = bytes
        .get(name.span.start as usize..name.span.end as usize)
        .ok_or_else(|| format!("{} spans outside the file", name.field))?;
    let text = String::from_utf8_lossy(text);
    Ok(text.trim_matches(|c| c == '"' || c == '\'').to_owned())
}

/// A field resolved in the block's canonical value: `/run` and a pointer into the value.
fn at<'v>(value: &'v Value, field: &str) -> Result<&'v Value, String> {
    let inner = field
        .strip_prefix("/run")
        .ok_or_else(|| format!("{field} doesn't start with /run"))?;
    value
        .pointer(inner)
        .ok_or_else(|| format!("{field} resolves nowhere in the block"))
}

/// Every name in the graph spans its own text and points at itself in the block, a name read
/// from a key spans that key, and every step, source, condition and assertion points at its
/// mapping or value.
fn check_graph(graph: &FlowGraph, value: &Value, bytes: &[u8]) -> Result<(), String> {
    let name = |flow_name: &FlowName, key: bool| -> Result<(), String> {
        if spanned(bytes, flow_name)? != flow_name.name {
            return Err(format!("{} doesn't span its name", flow_name.field));
        }
        if !key && at(value, &flow_name.field)? != &json!(flow_name.name) {
            return Err(format!("{} doesn't point at its name", flow_name.field));
        }
        Ok(())
    };
    let source = |source: &Source| -> Result<(), String> {
        let written = at(value, &source.field)?;
        match &source.form {
            SourceForm::Literal(literal) => {
                if written != literal && written.get("literal") != Some(literal) {
                    return Err(format!("{} holds another literal", source.field));
                }
                Ok(())
            }
            SourceForm::Input(input) | SourceForm::Lease(input) => name(input, false),
            SourceForm::Output { from, pointer }
            | SourceForm::Collect { from, pointer }
            | SourceForm::Deliverable {
                from,
                label: pointer,
            } => {
                name(from, false)?;
                if !written
                    .as_object()
                    .is_some_and(|members| members.values().any(|member| member == &json!(pointer)))
                {
                    return Err(format!("{} lost its pointer", source.field));
                }
                Ok(())
            }
            SourceForm::Each { item, .. } => name(item, false),
            SourceForm::Ready { service, .. } => name(service, false),
        }
    };
    fn assertion(assertion: &Assertion, value: &Value) -> Result<(), String> {
        let written = at(value, &assertion.field)?;
        if written["check"] != json!(assertion.check) || written["path"] != json!(assertion.path) {
            return Err(format!("{} differs from the block", assertion.field));
        }
        Ok(())
    }
    fn condition(
        checked: &Condition,
        value: &Value,
        name: &dyn Fn(&FlowName, bool) -> Result<(), String>,
    ) -> Result<(), String> {
        at(value, &checked.field)?;
        match &checked.form {
            ConditionForm::Process { step, .. } | ConditionForm::Task { step, .. } => {
                name(step, false)
            }
            ConditionForm::Assert { step, assertion: a } => {
                name(step, false)?;
                assertion(a, value)
            }
            ConditionForm::Input {
                input,
                assertion: a,
            } => {
                name(input, false)?;
                assertion(a, value)
            }
            ConditionForm::All(all) | ConditionForm::Any(all) => all
                .iter()
                .try_for_each(|inner| condition(inner, value, name)),
            ConditionForm::Not(inner) => condition(inner, value, name),
        }
    }
    let bindings = |list: &[Binding]| -> Result<(), String> {
        for binding in list {
            name(&binding.parameter, true)?;
            source(&binding.source)?;
        }
        Ok(())
    };
    let steps: Vec<&FlowStep> = graph.all_steps();
    for step in steps {
        if at(value, &step.field)?["id"] != json!(step.id.name) {
            return Err(format!("{} doesn't point at its step", step.field));
        }
        name(&step.id, false)?;
        match &step.body {
            StepBody::Command(child) | StepBody::Flow(child) => {
                if at(value, &child.field)?["id"] != json!(child.id) {
                    return Err(format!("{} doesn't point at its child", child.field));
                }
            }
            StepBody::Scope(scope) => {
                for service in &scope.services {
                    name(&service.id, false)?;
                    if let Some(inputs) = &service.inputs {
                        bindings(&inputs.bindings)?;
                    }
                }
                for lease in &scope.leases {
                    name(&lease.name, true)?;
                }
            }
        }
        if let Some(inputs) = &step.inputs {
            bindings(&inputs.bindings)?;
        }
        for need in step.needs.iter().flatten() {
            name(need, false)?;
        }
        if let Some(when) = &step.when {
            condition(when, value, &name)?;
        }
        if let Some(for_each) = &step.for_each {
            source(&for_each.over)?;
            name(&for_each.item, false)?;
        }
        if let Some(poll) = &step.poll {
            assertion(&poll.until, value)?;
        }
        if let Some(detach) = &step.detach {
            source(&detach.dedupe_key)?;
        }
    }
    for output in &graph.outputs {
        name(&output.name, true)?;
        source(&output.source)?;
    }
    for step in graph.result.iter().chain(&graph.keep) {
        name(step, false)?;
    }
    Ok(())
}

#[test]
fn valid_version_2_files_parse_with_their_revision_canonical_bytes_digests_and_graph() {
    let manifest = Manifest::load("format", "valid-2").unwrap();
    check_cases(&manifest, |case| {
        valid_command(&manifest, &case.value).map(drop)
    })
    .unwrap();
}

#[test]
fn invalid_version_2_files_report_their_diagnostics_exactly() {
    let manifest = Manifest::load("format", "invalid-2").unwrap();
    check_cases(&manifest, |case| {
        let bytes = build(&manifest, case.input().ok_or("no input")?)?;
        let parsed = parse_document(&bytes);
        diagnostics_match_schema(&parsed.diagnostics, bytes.len())?;
        compare_diagnostics(
            &parsed.diagnostics,
            case.member("diagnostics").ok_or("no diagnostics")?,
        )?;
        super::parsing::typeset(&parsed.diagnostics)?;
        if parsed.is_valid() || parsed.document.is_some() {
            return Err("an invalid file parsed as valid".to_owned());
        }
        let revision = full_file_revision(&bytes);
        if revision != recorded(&case.value, "revision")? {
            return Err(format!("revision: computed {revision}"));
        }
        Ok(())
    })
    .unwrap();
}

#[test]
fn version_2_revisions_change_the_digests_exactly_when_the_manifest_says() {
    let manifest = Manifest::load("format", "revisions-2").unwrap();
    let bases: BTreeMap<String, Value> = manifest.document["bases"]
        .as_object()
        .expect("revisions-2.json has bases")
        .iter()
        .map(|(name, base)| (name.clone(), base.clone()))
        .collect();
    for (name, base) in &bases {
        valid_command(&manifest, base).unwrap_or_else(|error| panic!("base {name}: {error}"));
    }
    check_cases(&manifest, |case| {
        let before = recorded(&case.value, "before")?;
        let base = bases
            .get(before)
            .ok_or_else(|| format!("no base {before}"))?;
        let changed = case
            .member("executable_digest_changed")
            .and_then(Value::as_bool)
            .ok_or("no executable_digest_changed")?;
        let mut expected = case.value.clone();
        if !changed {
            if expected.get("canonical").is_some() {
                return Err("an unchanged case records its own canonical form".to_owned());
            }
            expected["canonical"] = base["canonical"].clone();
        }
        valid_command(&manifest, &expected)?;
        for (member, flag) in [
            ("executable_digest", "executable_digest_changed"),
            ("schema_digest", "schema_digest_changed"),
        ] {
            let recorded_changed = case
                .member(flag)
                .and_then(Value::as_bool)
                .ok_or_else(|| format!("no {flag}"))?;
            let differs = recorded(&case.value, member)? != recorded(base, member)?;
            if differs != recorded_changed {
                return Err(format!("{flag} is {recorded_changed}"));
            }
        }
        Ok(())
    })
    .unwrap();
}

/// Composition reads other files, so its diagnostics are the catalogue's; every file a
/// composition case holds is a valid file on its own.
#[test]
fn every_file_a_composition_case_names_is_valid_on_its_own() {
    let manifest = Manifest::load("format", "composition-2").unwrap();
    check_cases(&manifest, |case| {
        let files = case
            .member("files")
            .and_then(Value::as_array)
            .ok_or("no files")?;
        for (index, input) in files.iter().enumerate() {
            let bytes = build(&manifest, input)?;
            let parsed = parse_document(&bytes);
            diagnostics_match_schema(&parsed.diagnostics, bytes.len())?;
            if !parsed.is_valid() || parsed.document.is_none() {
                return Err(format!(
                    "file {index} has an error: {:?}",
                    parsed.diagnostics
                ));
            }
        }
        let flow = parse_document(&build(&manifest, &files[0])?);
        match flow.document {
            Some(Document::V2(command)) if command.kind == Kind::Flow => Ok(()),
            _ => Err("the first file isn't a flow".to_owned()),
        }
    })
    .unwrap();
}

/// The version 1 entry point, which every caller that runs a command uses, refuses a version 2
/// file with `format_version_unsupported` at its version's digits, as the format area allows an
/// implementation of version 1 alone to, so no version 2 file reaches a runner.
#[test]
fn the_version_1_entry_point_refuses_every_version_2_file() {
    for group in ["valid-2", "invalid-2"] {
        let manifest = Manifest::load("format", group).unwrap();
        check_cases(&manifest, |case| {
            let bytes = build(&manifest, case.input().ok_or("no input")?)?;
            let parsed = parse(&bytes);
            let refused = parsed.diagnostics.as_slice();
            let [only] = refused else {
                return Err(format!("{} diagnostics: {refused:?}", refused.len()));
            };
            let digits = &bytes[only.span.start as usize..only.span.end as usize];
            if only.code != DiagnosticCode::FormatVersionUnsupported
                || only.severity != Severity::Error
                || digits != b"2"
                || parsed.command.is_some()
            {
                return Err(format!("not refused: {only:?}"));
            }
            Ok(())
        })
        .unwrap();
    }
}

/// A version 1 file gets exactly what `parse` gives it from `parse_document`: the same
/// diagnostics, the same command and the same digests. Only the message of a version refusal
/// differs, naming the versions each entry point reads.
#[test]
fn version_1_files_read_the_same_through_either_entry_point() {
    for group in ["valid", "invalid", "revisions"] {
        let manifest = Manifest::load("format", group).unwrap();
        let mut inputs: Vec<(String, Value)> = manifest
            .cases
            .iter()
            .map(|case| (case.name.clone(), case.value["input"].clone()))
            .collect();
        if let Some(bases) = manifest.document.get("bases").and_then(Value::as_object) {
            inputs.extend(
                bases
                    .iter()
                    .map(|(name, base)| (name.clone(), base["input"].clone())),
            );
        }
        for (name, input) in inputs {
            let bytes = build(&manifest, &input).unwrap();
            let one = parse(&bytes);
            let either: ParsedDocument = parse_document(&bytes);
            // Messages aren't part of the format, and each entry point names the versions it
            // reads.
            let found = |list: &[Diagnostic]| list.iter().map(diagnostic_json).collect::<Vec<_>>();
            assert_eq!(
                found(&one.diagnostics),
                found(&either.diagnostics),
                "{group} {name}"
            );
            match (&one.command, &either.document) {
                (None, None) => {}
                (Some(command), Some(document @ Document::V1(same))) => {
                    assert_eq!(command, &**same, "{group} {name}");
                    let form = CanonicalForm::from_command(command);
                    assert_eq!(form.to_bytes(), document.canonical_bytes());
                    assert_eq!(form.schema_bytes(), document.schema_bytes());
                    assert_eq!(
                        overcoil_format::executable_digest(command),
                        document.executable_digest()
                    );
                    assert_eq!(
                        overcoil_format::schema_digest(command),
                        document.schema_digest()
                    );
                }
                _ => panic!("{group} {name}: the entry points disagree"),
            }
        }
    }
}

/// The kinds the worked examples declare, and the version 2 members each brings, read back from
/// the typed frontmatter and graph.
#[test]
fn the_worked_examples_read_into_their_kinds_and_members() {
    let manifest = Manifest::load("format", "valid-2").unwrap();
    let command = |name: &str| -> v2::Command {
        let case = manifest
            .cases
            .iter()
            .find(|case| case.name == name)
            .unwrap();
        let bytes = manifest.input_bytes(case.input().unwrap()).unwrap();
        match parse_document(&bytes).document {
            Some(Document::V2(command)) => *command,
            other => panic!("{name}: {other:?}"),
        }
    };
    let typed = command("typed-command");
    assert_eq!(typed.kind, Kind::Work);
    assert_eq!(typed.frontmatter.effects, Some(v2::Effects::None));
    assert_eq!(
        typed.frontmatter.exclusive.as_deref(),
        Some(&["disk_scan".to_owned()][..])
    );
    let params = typed.frontmatter.params.as_deref().unwrap();
    assert!(
        matches!(&params[0], v2::Parameter::Path { within: Some(roots), .. } if roots.len() == 2)
    );
    let v2::Parameter::Json {
        schema, default, ..
    } = &params[2]
    else {
        panic!("kinds is a json parameter");
    };
    assert!(schema.accepts(default.as_ref().unwrap()));
    assert!(!schema.accepts(&json!(["exe"])));
    let outputs = typed.frontmatter.outputs.as_ref().unwrap();
    assert_eq!(
        outputs.resolve("/files/0"),
        Some(&serde_json::from_value(json!({"type": "string", "maxLength": 1024})).unwrap())
    );

    let service = command("service-command");
    assert_eq!(service.kind, Kind::Service);
    assert_eq!(service.frontmatter.lifetime, Some(v2::Lifetime::Service));

    let scope = command("flow-scope");
    let v2::Run::Flow(block) = &scope.run else {
        panic!("flow-scope is a flow");
    };
    let graph = &block.graph;
    assert_eq!(graph.steps.len(), 4);
    assert_eq!(graph.all_steps().len(), 6);
    assert_eq!(graph.services().len(), 1);
    let per_site = &graph.steps[1];
    let StepBody::Scope(inner) = &per_site.body else {
        panic!("per_site is a scope");
    };
    assert_eq!((inner.leases[0].low, inner.leases[0].high), (5181, 5190));
    assert_eq!(per_site.on_failure, v2::OnFailure::Continue);
    let for_each = per_site.for_each.as_ref().unwrap();
    assert_eq!((for_each.max_items, for_each.max_parallel), (4, 1));
    let build = &graph.steps[0];
    let retry = build.retry.as_ref().unwrap();
    assert_eq!((retry.attempts, retry.delay_seconds), (2, 60));
    let notify = &graph.steps[3];
    assert_eq!(notify.detach.as_ref().unwrap().max_per_day, 10);
    assert!(matches!(
        &graph.outputs[0].source.form,
        SourceForm::Collect { pointer, .. } if pointer == "/report"
    ));
    assert_eq!(
        graph
            .result
            .iter()
            .map(|r| r.name.as_str())
            .collect::<Vec<_>>(),
        ["wait_publish", "build"]
    );

    let tidy = command("flow-tidy");
    let v2::Run::Flow(block) = &tidy.run else {
        panic!("flow-tidy is a flow");
    };
    let remove = &block.graph.steps[2];
    assert_eq!(remove.person, Some(v2::Person::Offer));
    let StepBody::Command(child) = &remove.body else {
        panic!("remove runs a command");
    };
    assert_eq!(child.name.as_ref().unwrap().name, "remove-files");
    assert!(block.graph.steps[3].always);
    assert_eq!(tidy.frontmatter.max_parallel, Some(2));
}

#[test]
fn the_version_2_enums_match_the_schemas() {
    use overcoil_fixtures::{enum_matches, variant_strings};
    let frontmatter = spec_json("format/frontmatter-2.schema.json").unwrap();
    let flow = spec_json("format/flow.schema.json").unwrap();
    enum_matches(
        &variant_strings(v2::Lifetime::ALL).unwrap(),
        pointer(&frontmatter, "/properties/lifetime/enum").unwrap(),
    )
    .unwrap();
    enum_matches(
        &variant_strings(v2::Effects::ALL).unwrap(),
        pointer(&frontmatter, "/properties/effects/enum").unwrap(),
    )
    .unwrap();
    enum_matches(
        &variant_strings(v2::ParameterType::ALL).unwrap(),
        pointer(&frontmatter, "/$defs/parameter/properties/type/enum").unwrap(),
    )
    .unwrap();
    enum_matches(
        &variant_strings(v2::OnFailure::ALL).unwrap(),
        pointer(&flow, "/$defs/step_members/properties/on_failure/enum").unwrap(),
    )
    .unwrap();
    enum_matches(
        &variant_strings(v2::Person::ALL).unwrap(),
        pointer(&flow, "/$defs/step_members/properties/person/enum").unwrap(),
    )
    .unwrap();
    assert_eq!(
        pointer(&frontmatter, "/properties/overcoil/const").unwrap(),
        &Value::from(v2::FORMAT_VERSION)
    );
    let canonical = spec_json("format/canonical-2.schema.json").unwrap();
    assert_eq!(
        pointer(&canonical, "/properties/canonicalization/const").unwrap(),
        &Value::from(v2::CANONICALIZATION_VERSION)
    );
}

/// A version 2 work command or service read as version 1 writes its members keeps every member
/// version 1 has, its Run block and its spans, drops `within` and every `json` parameter, and
/// is none for a flow, which runs no process.
#[test]
fn a_process_command_reads_as_version_1_writes_it_and_a_flow_does_not() {
    let manifest = Manifest::load("format", "valid-2").unwrap();
    let mut kinds = Vec::new();
    check_cases(&manifest, |case| {
        let bytes = build(&manifest, case.input().ok_or("no input")?)?;
        let Some(Document::V2(command)) = parse_document(&bytes).document else {
            return Err("not a valid version 2 file".to_owned());
        };
        let view = command.version_1();
        let v2::Run::Process(run) = &command.run else {
            return match view {
                None if command.kind == Kind::Flow => Ok(()),
                _ => Err(format!("a {} reads as version 1", command.kind)),
            };
        };
        kinds.push(command.kind);
        let view = view.ok_or("a process command has no version 1 view")?;
        let front = &command.frontmatter;
        let kept: Vec<Option<overcoil_format::Parameter>> = front
            .params
            .iter()
            .flatten()
            .map(v2::Parameter::version_1)
            .collect();
        let expected: Vec<_> = kept.iter().flatten().cloned().collect();
        let same = view.frontmatter.id == front.id
            && view.frontmatter.name == front.name
            && view.frontmatter.risk == front.risk
            && Some(&view.frontmatter.cwd) == front.cwd.as_ref()
            && view.frontmatter.env == front.env
            && view.frontmatter.profiles == front.profiles
            && view.frontmatter.timeout_seconds == front.timeout_seconds
            && view.frontmatter.params.clone().unwrap_or_default() == expected
            && &view.run == run
            && view.members == command.members
            && view.body == command.body;
        if !same {
            return Err(format!("view {view:?}"));
        }
        Ok(())
    })
    .unwrap();
    assert!(kinds.contains(&Kind::Work) && kinds.contains(&Kind::Service));
}
