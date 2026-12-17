//! The runtime crate's types against the schemas under `spec/results/`.
//!
//! No manifest carries a whole verification record or repair package: the protocol examples carry
//! `record` as null and `package` as an empty object, and the results manifests describe the
//! aggregation inputs rather than the record. So the shapes are checked against the schemas'
//! member lists and enums, and the assertion outcomes against `assertions.json`.

use overcoil_fixtures::{
    Manifest, check_cases, enum_matches, member_names, pointer, spec_json, variant_strings,
};
use overcoil_runtime::repair::{
    REPAIR_PACKAGE_VERSION, RepairCommand, RepairEnvironment, RepairPackage,
};
use overcoil_runtime::verification::{
    AssertionFailure, VERIFICATION_VERSION, VerificationRecord, VerificationState, VerifiedCase,
};
use serde_json::Value;

#[test]
fn the_verification_record_has_exactly_the_schema_members() {
    let schema = spec_json("results/verification.schema.json").unwrap();
    let record = VerificationRecord {
        overcoil_verification: VERIFICATION_VERSION,
        verification_id: "ver_0000000000000000000000000".to_owned(),
        command_id: "00000000-0000-4000-8000-000000000001".to_owned(),
        full_file_revision: "0".repeat(64),
        executable_digest: "0".repeat(64),
        examples_revision: "0".repeat(64),
        started_at: "2026-01-01T00:00:00Z".to_owned(),
        completed_at: "2026-01-01T00:01:00Z".to_owned(),
        state: VerificationState::Passed,
        cases: vec![VerifiedCase {
            case: "known-error".to_owned(),
            passed: Some(true),
            repetitions: vec![],
        }],
    };
    enum_matches(
        &member_names(&record).unwrap(),
        pointer(&schema, "/required").unwrap(),
    )
    .unwrap();
    enum_matches(
        &member_names(&record.cases[0]).unwrap(),
        pointer(&schema, "/properties/cases/items/required").unwrap(),
    )
    .unwrap();
    enum_matches(
        &variant_strings(VerificationState::ALL).unwrap(),
        pointer(&schema, "/properties/state/enum").unwrap(),
    )
    .unwrap();
    let reasons: Vec<Value> = pointer(
        &schema,
        "/$defs/assertion_outcome/properties/reason/oneOf/0/enum",
    )
    .unwrap()
    .as_array()
    .unwrap()
    .clone();
    enum_matches(
        &variant_strings(AssertionFailure::ALL).unwrap(),
        &Value::Array(reasons),
    )
    .unwrap();
    assert_eq!(
        pointer(&schema, "/properties/overcoil_verification/const").unwrap(),
        &Value::from(VERIFICATION_VERSION)
    );
}

#[test]
fn assertion_reasons_in_the_fixtures_are_failures_this_crate_names() {
    let manifest = Manifest::load("results", "assertions").unwrap();
    check_cases(&manifest, |case| {
        let reason = case
            .expected()
            .and_then(|e| e.get("reason"))
            .ok_or("no reason")?;
        if reason.is_null() {
            return Ok(());
        }
        serde_json::from_value::<AssertionFailure>(reason.clone())
            .map(drop)
            .map_err(|error| format!("reason {reason} isn't a failure this crate names: {error}"))
    })
    .unwrap();
}

#[test]
fn the_repair_package_has_exactly_the_schema_members() {
    let schema = spec_json("results/repair-package.schema.json").unwrap();
    let package = RepairPackage {
        overcoil_repair_package: REPAIR_PACKAGE_VERSION,
        command: RepairCommand {
            command_id: "00000000-0000-4000-8000-000000000001".to_owned(),
            name: "log-report".to_owned(),
            full_file_revision: "0".repeat(64),
            executable_digest: "0".repeat(64),
            source: String::new(),
        },
        run: None,
        environment: RepairEnvironment {
            overcoil_version: "0.1.0".to_owned(),
            macos_version: "15.0".to_owned(),
            bash_version: None,
            cwd: None,
            executable: None,
            profiles: vec![],
            env_names: vec![],
            secret_slots: vec![],
        },
        note: None,
    };
    enum_matches(
        &member_names(&package).unwrap(),
        pointer(&schema, "/required").unwrap(),
    )
    .unwrap();
    enum_matches(
        &member_names(&package.command).unwrap(),
        pointer(&schema, "/properties/command/required").unwrap(),
    )
    .unwrap();
    enum_matches(
        &member_names(&package.environment).unwrap(),
        pointer(&schema, "/properties/environment/required").unwrap(),
    )
    .unwrap();
    assert_eq!(
        pointer(&schema, "/properties/overcoil_repair_package/const").unwrap(),
        &Value::from(REPAIR_PACKAGE_VERSION)
    );
}
