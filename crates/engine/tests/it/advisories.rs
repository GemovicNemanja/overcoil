//! The review's static advisories (`spec/format/advisories.md`): every case of
//! `spec/format/fixtures/advisories.json` through the analysis, including the ones that show a
//! miss and a false alarm, and the registry walked against what the analysis can report.

use std::collections::BTreeSet;

use overcoil_engine::advisories::{self, Advisory};
use overcoil_fixtures::{Manifest, check_cases};
use overcoil_format::parse;
use serde_json::{Value, json};

fn as_fixture(advisory: &Advisory) -> Value {
    json!({
        "kind": advisory.kind,
        "detail": advisory.detail,
        "subject": advisory.subject,
        "span": {"start": advisory.span.start, "end": advisory.span.end},
    })
}

fn analyzed(
    manifest: &Manifest,
    case: &overcoil_fixtures::Case,
) -> Result<(Vec<u8>, Vec<Advisory>), String> {
    let bytes = manifest
        .input_bytes(case.input().ok_or("no input")?)
        .map_err(|e| e.to_string())?;
    let parsed = parse(&bytes);
    let command = parsed
        .command
        .ok_or_else(|| format!("the file is invalid: {:?}", parsed.diagnostics))?;
    let found = advisories::analyze(&bytes, &command).map_err(|e| e.to_string())?;
    Ok((bytes, found))
}

#[test]
fn every_case_gives_exactly_its_advisories_in_order() {
    let manifest = Manifest::load("format", "advisories").unwrap();
    check_cases(&manifest, |case| {
        let (_, found) = analyzed(&manifest, case)?;
        let found: Vec<Value> = found.iter().map(as_fixture).collect();
        let expected = case.member("advisories").ok_or("no advisories")?;
        if &Value::Array(found.clone()) != expected {
            return Err(format!("got {}", Value::Array(found)));
        }
        Ok(())
    })
    .unwrap();
}

/// A credential-looking literal is reported by where it is and which pattern matched it: no
/// advisory of any case carries its text.
#[test]
fn no_advisory_carries_a_credential_literal() {
    let manifest = Manifest::load("format", "advisories").unwrap();
    for case in &manifest.cases {
        let (bytes, found) = analyzed(&manifest, case).unwrap();
        let subjects: Vec<&str> = found.iter().filter_map(|a| a.subject.as_deref()).collect();
        for advisory in found
            .iter()
            .filter(|a| a.kind == advisories::CREDENTIAL_LITERAL)
        {
            assert_eq!(advisory.subject, None, "{}", case.name);
            let literal = String::from_utf8_lossy(
                &bytes[advisory.span.start as usize..advisory.span.end as usize],
            )
            .into_owned();
            for subject in &subjects {
                assert!(!subject.contains(&literal), "{}: {subject}", case.name);
            }
            assert!(!advisory.detail.contains(&literal), "{}", case.name);
        }
    }
}

/// The registry names the kinds the analysis reports, in the order it sorts them, and every
/// credential detail the analysis can produce, with nothing more; the fixtures cover every kind
/// and every credential detail.
#[test]
fn the_registry_names_what_the_analysis_reports_and_the_fixtures_cover_it() {
    let registry = advisories::registry().unwrap();
    assert_eq!(registry.advisories, 1);
    assert_eq!(
        registry.kinds,
        [
            advisories::REMOTE_HOST,
            advisories::FILE_MOVE,
            advisories::FILE_DELETE,
            advisories::CREDENTIAL_LITERAL,
            advisories::SECRET_PRINT
        ]
    );
    let credentials = &registry.credential_literal;
    let mut producible: BTreeSet<String> = [
        "private_key",
        "url_password",
        "jwt",
        "bearer_token",
        "named_assignment",
    ]
    .into_iter()
    .map(str::to_owned)
    .collect();
    producible.extend(credentials.prefixed_tokens.iter().map(|t| t.detail.clone()));
    let listed: BTreeSet<String> = credentials.details.iter().cloned().collect();
    assert_eq!(listed, producible);
    assert_eq!(listed.len(), credentials.details.len(), "each detail once");

    let manifest = Manifest::load("format", "advisories").unwrap();
    let mut kinds = BTreeSet::new();
    let mut details = BTreeSet::new();
    for case in &manifest.cases {
        let (_, found) = analyzed(&manifest, case).unwrap();
        for advisory in found {
            if advisory.kind == advisories::CREDENTIAL_LITERAL {
                details.insert(advisory.detail.clone());
            }
            kinds.insert(advisory.kind);
        }
    }
    let every_kind: BTreeSet<String> = registry.kinds.iter().cloned().collect();
    assert_eq!(kinds, every_kind);
    assert_eq!(details, listed);
}
