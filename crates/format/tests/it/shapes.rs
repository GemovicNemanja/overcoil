//! The format crate's types against the fixtures and schemas under `spec/format/`.
//!
//! The canonical forms and diagnostics the manifests record are JSON, so they round-trip through
//! the types here. The frontmatter itself is YAML inside the stored files, which the parser reads;
//! its enums are checked against the schema's lists instead.

use overcoil_fixtures::{
    Manifest, check_cases, enum_matches, pointer, round_trip, spec_json, variant_strings,
};
use overcoil_format::{
    CANONICALIZATION_VERSION, CanonicalForm, Diagnostic, DiagnosticCode, FORMAT_VERSION,
    ParameterType, PathKind, Risk, Runner, Severity,
};
use serde_json::Value;

fn canonical_round_trip(canonical: &Value) -> Result<(), String> {
    let text = canonical
        .as_str()
        .ok_or_else(|| "canonical isn't a JSON string".to_owned())?;
    let value: Value =
        serde_json::from_str(text).map_err(|error| format!("canonical isn't JSON: {error}"))?;
    let form = round_trip::<CanonicalForm>(&value)?;
    if form.canonicalization != CANONICALIZATION_VERSION || form.format != FORMAT_VERSION {
        return Err(format!(
            "versions {} and {} aren't the ones this crate produces",
            form.canonicalization, form.format
        ));
    }
    Ok(())
}

fn diagnostics_round_trip(diagnostics: &Value) -> Result<(), String> {
    round_trip::<Vec<Diagnostic>>(diagnostics).map(drop)
}

#[test]
fn valid_canonical_forms_and_warnings_round_trip() {
    let manifest = Manifest::load("format", "valid").unwrap();
    check_cases(&manifest, |case| {
        let canonical = case.member("canonical").ok_or("no canonical member")?;
        canonical_round_trip(canonical)?;
        let diagnostics = case.member("diagnostics").ok_or("no diagnostics member")?;
        diagnostics_round_trip(diagnostics)
    })
    .unwrap();
}

#[test]
fn revision_bases_and_changed_canonical_forms_round_trip() {
    let manifest = Manifest::load("format", "revisions").unwrap();
    let bases = manifest.document["bases"]
        .as_object()
        .expect("revisions.json has bases");
    for (name, base) in bases {
        canonical_round_trip(&base["canonical"]).unwrap_or_else(|error| panic!("{name}: {error}"));
    }
    check_cases(&manifest, |case| match case.member("canonical") {
        Some(canonical) => canonical_round_trip(canonical),
        None => Ok(()),
    })
    .unwrap();
}

#[test]
fn invalid_diagnostics_round_trip() {
    let manifest = Manifest::load("format", "invalid").unwrap();
    check_cases(&manifest, |case| {
        let diagnostics = case.member("diagnostics").ok_or("no diagnostics member")?;
        let typed = round_trip::<Vec<Diagnostic>>(diagnostics)?;
        if typed.iter().any(|d| d.severity == Severity::Error) {
            Ok(())
        } else {
            Err("an invalid file has at least one error".to_owned())
        }
    })
    .unwrap();
}

/// The codes are version 1's list followed by the codes `diagnostic-2.schema.json` adds.
#[test]
fn diagnostic_enums_match_the_schema() {
    let schema = spec_json("format/diagnostic.schema.json").unwrap();
    let added = spec_json("format/diagnostic-2.schema.json").unwrap();
    let codes = variant_strings(DiagnosticCode::ALL).unwrap();
    let listed = pointer(&schema, "/properties/code/enum").unwrap();
    let count = listed.as_array().unwrap().len();
    enum_matches(&codes[..count], listed).unwrap();
    enum_matches(
        &codes[count..],
        pointer(&added, "/oneOf/1/properties/code/enum").unwrap(),
    )
    .unwrap();
    enum_matches(
        &variant_strings(Severity::ALL).unwrap(),
        pointer(&schema, "/properties/severity/enum").unwrap(),
    )
    .unwrap();
}

#[test]
fn frontmatter_enums_match_the_schema() {
    let schema = spec_json("format/frontmatter.schema.json").unwrap();
    // `high` is a word a file may write for a variant whose own word is the canonical form's.
    let mut risks = variant_strings(Risk::ALL).unwrap();
    risks.push("high".to_owned());
    enum_matches(&risks, pointer(&schema, "/properties/risk/enum").unwrap()).unwrap();
    assert_eq!(
        serde_json::from_value::<Risk>(serde_json::json!("high")).unwrap(),
        Risk::Destructive
    );
    enum_matches(
        &variant_strings(ParameterType::ALL).unwrap(),
        pointer(&schema, "/$defs/parameter/properties/type/enum").unwrap(),
    )
    .unwrap();
    let path_kind = schema["$defs"]["parameter"]["allOf"]
        .as_array()
        .unwrap()
        .iter()
        .find_map(|branch| branch.pointer("/then/properties/kind/enum"))
        .expect("the path branch lists kinds");
    enum_matches(&variant_strings(PathKind::ALL).unwrap(), path_kind).unwrap();
    assert_eq!(
        pointer(&schema, "/properties/overcoil/const").unwrap(),
        &Value::from(FORMAT_VERSION)
    );
}

#[test]
fn canonical_enums_match_the_schema() {
    let schema = spec_json("format/canonical.schema.json").unwrap();
    enum_matches(
        &variant_strings(Runner::ALL).unwrap(),
        pointer(&schema, "/properties/run/properties/runner/enum").unwrap(),
    )
    .unwrap();
    enum_matches(
        &variant_strings(Risk::ALL).unwrap(),
        pointer(&schema, "/properties/risk/enum").unwrap(),
    )
    .unwrap();
    assert_eq!(
        pointer(&schema, "/properties/canonicalization/const").unwrap(),
        &Value::from(CANONICALIZATION_VERSION)
    );
}
