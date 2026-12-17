//! The store crate's types against the fixtures, schemas and registries under `spec/policy/` and
//! `spec/storage/`.

use overcoil_fixtures::{
    Manifest, check_cases, enum_matches, pointer, round_trip, set_pointer, spec_json, spec_text,
    variant_strings,
};
use overcoil_protocol::decisions::RunningFlows;
use overcoil_store::invocation::{
    ConfirmationPolicy, ConfirmationState, EnvSource, INVOCATION_CANONICALIZATION_VERSION,
    InvocationRunner, MixedKind, PreparedInvocation, Scope,
};
use overcoil_store::policy::{
    Head, LockdownCause, POLICY_RECORD_VERSION, Payload, PayloadKind, Policy, PolicyRecord,
    RevocationSubject, RunningFlowsFinish, SigningInput, UnattendedReasonKind,
};
use overcoil_store::schema::{APPLICATION_ID, STORE_SCHEMA_VERSION};
use serde_json::Value;

#[test]
fn every_chain_record_and_head_round_trips() {
    let manifest = Manifest::load("policy", "chain").unwrap();
    assert_eq!(
        manifest.document["policy_record"],
        Value::from(POLICY_RECORD_VERSION)
    );
    let chains = manifest.document["chains"].as_object().unwrap();
    for (name, chain) in chains {
        for record in chain["records"].as_array().unwrap() {
            let typed = round_trip::<PolicyRecord>(record)
                .unwrap_or_else(|error| panic!("{name} record: {error}"));
            assert_eq!(typed.policy_record, POLICY_RECORD_VERSION);
            let mut unsigned = record.clone();
            unsigned.as_object_mut().unwrap().remove("mac");
            round_trip::<SigningInput>(&unsigned)
                .unwrap_or_else(|error| panic!("{name} signing input: {error}"));
        }
        round_trip::<Head>(&chain["head"]).unwrap_or_else(|error| panic!("{name} head: {error}"));
    }
    // Every case edits a base chain; a record the edit replaces whole still has the record shape.
    check_cases(&manifest, |case| {
        let edits = case
            .input()
            .and_then(|i| i.pointer("/json/chain/edits"))
            .and_then(Value::as_array)
            .ok_or("no edits")?;
        for edit in edits {
            if let Some(record) = edit.get("record") {
                round_trip::<PolicyRecord>(record)?;
            }
        }
        Ok(())
    })
    .unwrap();
}

#[test]
fn fingerprinted_payloads_round_trip() {
    let manifest = Manifest::load("policy", "presence").unwrap();
    for entry in manifest.document["fingerprints"].as_array().unwrap() {
        round_trip::<Payload>(&entry["payload"]).unwrap();
    }
}

#[test]
fn prepared_invocations_and_their_edits_round_trip() {
    let manifest = Manifest::load("policy", "invocations").unwrap();
    assert_eq!(
        manifest.document["canonicalization"],
        Value::from(INVOCATION_CANONICALIZATION_VERSION)
    );
    let bases = manifest.document["invocations"].as_object().unwrap();
    for (name, base) in bases {
        round_trip::<PreparedInvocation>(base).unwrap_or_else(|error| panic!("{name}: {error}"));
    }
    check_cases(&manifest, |case| {
        let invocation = case
            .input()
            .and_then(|i| i.pointer("/json/invocation"))
            .ok_or("no invocation")?;
        let base = invocation["base"].as_str().ok_or("no base")?;
        let mut value = bases.get(base).ok_or("unknown base")?.clone();
        for edit in invocation["edits"].as_array().ok_or("no edits")? {
            let pointer = edit["set"].as_str().ok_or("edit isn't a set")?;
            set_pointer(&mut value, pointer, edit["value"].clone()).map_err(|e| e.to_string())?;
        }
        round_trip::<PreparedInvocation>(&value).map(drop)
    })
    .unwrap();
}

#[test]
fn scopes_in_scope_and_decision_cases_round_trip() {
    let scopes = Manifest::load("policy", "scopes").unwrap();
    check_cases(&scopes, |case| {
        let scope = case
            .input()
            .and_then(|i| i.pointer("/json/scope"))
            .ok_or("no scope")?;
        if scope.is_null() {
            Ok(())
        } else {
            round_trip::<Scope>(scope).map(drop)
        }
    })
    .unwrap();
    let decisions = Manifest::load("scheduling", "decisions").unwrap();
    for (name, world) in decisions.document["worlds"].as_object().unwrap() {
        let scope = &world["command"]["scope"];
        if !scope.is_null() {
            round_trip::<Scope>(scope).unwrap_or_else(|error| panic!("{name}: {error}"));
        }
    }
}

#[test]
fn payload_kinds_match_the_records_registry_and_schema() {
    let registry = spec_json("policy/records.json").unwrap();
    let kinds: Vec<Value> = registry["kinds"]
        .as_array()
        .unwrap()
        .iter()
        .map(|kind| kind["kind"].clone())
        .collect();
    enum_matches(
        &variant_strings(PayloadKind::ALL).unwrap(),
        &Value::Array(kinds),
    )
    .unwrap();
    let schema = spec_json("policy/record.schema.json").unwrap();
    let payload_refs: Vec<Value> = pointer(&schema, "/$defs/payload/oneOf")
        .unwrap()
        .as_array()
        .unwrap()
        .iter()
        .map(|branch| {
            let reference = branch["$ref"].as_str().unwrap();
            let name = reference.rsplit('/').next().unwrap();
            pointer(&schema, &format!("/$defs/{name}/properties/kind/const"))
                .unwrap()
                .clone()
        })
        .collect();
    enum_matches(
        &variant_strings(PayloadKind::ALL).unwrap(),
        &Value::Array(payload_refs),
    )
    .unwrap();
    for payload in PayloadKind::ALL {
        let kind = pointer(&schema, &format!("/$defs/{payload}/properties/kind/const")).unwrap();
        assert_eq!(kind, &Value::String(payload.to_string()));
    }
    enum_matches(
        &variant_strings(LockdownCause::ALL).unwrap(),
        pointer(&schema, "/$defs/lockdown_cause/enum").unwrap(),
    )
    .unwrap();
    enum_matches(
        &variant_strings(Policy::ALL).unwrap(),
        pointer(&schema, "/$defs/policy/enum").unwrap(),
    )
    .unwrap();
    enum_matches(
        &variant_strings(RevocationSubject::ALL).unwrap(),
        pointer(&schema, "/$defs/revocation/properties/subject/enum").unwrap(),
    )
    .unwrap();
    let policies = spec_json("policy/policies.json").unwrap();
    enum_matches(
        &variant_strings(Policy::ALL).unwrap(),
        &policies["strictness"],
    )
    .unwrap();
    assert_eq!(
        pointer(&schema, "/$defs/record/properties/policy_record/const").unwrap(),
        &Value::from(POLICY_RECORD_VERSION)
    );
}

/// The one value a record carries for a withdrawn requester's running flows is the schema's,
/// on exactly the payloads that may carry it, and only for `finish`.
#[test]
fn a_recorded_running_flows_choice_is_the_schemas() {
    let schema = spec_json("policy/record.schema.json").unwrap();
    enum_matches(
        &variant_strings(RunningFlowsFinish::ALL).unwrap(),
        &Value::Array(vec![
            pointer(&schema, "/$defs/running_flows_finish/const")
                .unwrap()
                .clone(),
        ]),
    )
    .unwrap();
    for payload in ["revocation", "schedule_enablement"] {
        assert_eq!(
            pointer(
                &schema,
                &format!("/$defs/{payload}/properties/running_flows/$ref")
            )
            .unwrap(),
            "#/$defs/running_flows_finish",
            "{payload}"
        );
    }
    for (payload, accepted) in [
        (
            serde_json::json!({"kind": "revocation", "subject": "client_enrollment", "principal_id": "prn_01j8x3m0a2b4c6d8e0f2g4h6j8", "running_flows": "finish"}),
            true,
        ),
        (
            serde_json::json!({"kind": "schedule_enablement", "schedule_id": "sch_01j8x3k9m2p4q6r8s0t2v4w6y8", "command_id": "4b3a2c1d-0e9f-4a8b-9c7d-6e5f4a3b2c1d", "generation": 1, "enabled": false, "running_flows": "finish"}),
            true,
        ),
        (
            serde_json::json!({"kind": "revocation", "subject": "client_enrollment", "principal_id": "prn_01j8x3m0a2b4c6d8e0f2g4h6j8", "running_flows": "stop"}),
            false,
        ),
        (
            serde_json::json!({"kind": "revocation", "subject": "schedule_enablement", "schedule_id": "sch_01j8x3k9m2p4q6r8s0t2v4w6y8", "running_flows": "finish"}),
            true,
        ),
        (
            serde_json::json!({"kind": "revocation", "subject": "admission", "command_id": "4b3a2c1d-0e9f-4a8b-9c7d-6e5f4a3b2c1d", "generation": 1, "running_flows": "finish"}),
            false,
        ),
        (
            serde_json::json!({"kind": "revocation", "subject": "root_registration", "root_id": "root_01j8x2z0a2b4c6d8e0f2g4h6j8", "running_flows": "finish"}),
            false,
        ),
        (
            serde_json::json!({"kind": "revocation", "subject": "capability_grant", "principal_id": "prn_01j8x3m0a2b4c6d8e0f2g4h6j8", "capability": "runs.observe_scheduled", "running_flows": "finish"}),
            false,
        ),
        (
            serde_json::json!({"kind": "schedule_enablement", "schedule_id": "sch_01j8x3k9m2p4q6r8s0t2v4w6y8", "command_id": "4b3a2c1d-0e9f-4a8b-9c7d-6e5f4a3b2c1d", "generation": 1, "enabled": true, "running_flows": "finish"}),
            false,
        ),
    ] {
        assert_eq!(
            round_trip::<Payload>(&payload).is_ok(),
            accepted,
            "{payload}"
        );
    }
    assert_eq!(
        RunningFlowsFinish::recorded(Some(RunningFlows::Finish)),
        Some(RunningFlowsFinish::Finish)
    );
    assert_eq!(RunningFlowsFinish::recorded(Some(RunningFlows::Stop)), None);
    assert_eq!(RunningFlowsFinish::recorded(None), None);
}

#[test]
fn invocation_enums_match_the_schema() {
    let schema = spec_json("policy/invocation.schema.json").unwrap();
    enum_matches(
        &variant_strings(EnvSource::ALL).unwrap(),
        pointer(&schema, "/$defs/env_entry/properties/source/enum").unwrap(),
    )
    .unwrap();
    enum_matches(
        &variant_strings(ConfirmationState::ALL).unwrap(),
        pointer(&schema, "/$defs/confirmation/properties/state/enum").unwrap(),
    )
    .unwrap();
    enum_matches(
        &variant_strings(ConfirmationPolicy::ALL).unwrap(),
        pointer(&schema, "/$defs/confirmation/properties/policy/enum").unwrap(),
    )
    .unwrap();
    assert_eq!(
        pointer(
            &schema,
            "/$defs/prepared_invocation/properties/canonicalization/const"
        )
        .unwrap(),
        &Value::from(INVOCATION_CANONICALIZATION_VERSION)
    );
    enum_matches(
        &variant_strings(InvocationRunner::ALL).unwrap(),
        pointer(&schema, "/$defs/prepared_invocation/properties/runner/enum").unwrap(),
    )
    .unwrap();
    enum_matches(
        &variant_strings(MixedKind::ALL).unwrap(),
        &Value::Array(vec![
            pointer(&schema, "/$defs/mixed_scope/properties/kind/const")
                .unwrap()
                .clone(),
        ]),
    )
    .unwrap();
}

/// A flow's admission with its pins, step grants and verdict, and a flow's prepared
/// invocation, which no manifest holds whole, have the shapes the schemas give: the admission
/// grants no profile or secret, and the invocation names its pins and no process.
#[test]
fn a_flows_admission_and_invocation_have_the_schema_shapes() {
    let record = spec_json("policy/record.schema.json").unwrap();
    enum_matches(
        &variant_strings(UnattendedReasonKind::ALL).unwrap(),
        pointer(&record, "/$defs/unattended_reason/properties/reason/enum").unwrap(),
    )
    .unwrap();
    let admission = serde_json::json!({
        "kind": "admission",
        "command_id": "00000000-0000-4000-8000-0000000000f1",
        "generation": 1,
        "source": {"root": "Commands", "path": "morning.md"},
        "full_file_revision": "7".repeat(64),
        "executable_digest": "f".repeat(64),
        "schema_digest": "e".repeat(64),
        "policy": "allow_scoped",
        "target": null,
        "scope": {"kind": "any_valid"},
        "profiles": [],
        "secret_grants": [],
        "root": "root_01j8x2z0a2b4c6d8e0f2g4h6j8",
        "flow": {
            "children": [{
                "command_id": "00000000-0000-4000-8000-0000000000a1",
                "executable_digest": "a".repeat(64),
                "generation": 3
            }],
            "step_grants": [{
                "step": "list",
                "command_id": "00000000-0000-4000-8000-0000000000a1",
                "policy": "allow_scoped",
                "target": null,
                "scope": {"kind": "mixed", "exact": {"max_age_days": 3}, "any_valid": ["root"]}
            }],
            "effective_risk": "low",
            "unattended": {"eligible": false, "reasons": [{"reason": "step_grant", "step": "list"}]}
        }
    });
    round_trip::<Payload>(&admission).unwrap();
    let mut granting = admission.clone();
    set_pointer(
        &mut granting,
        "/profiles",
        serde_json::json!([{"name": "homebrew", "revision": 1}]),
    )
    .unwrap();
    assert!(round_trip::<Payload>(&granting).is_err());

    let invocation = serde_json::json!({
        "basis": {"admission": 4, "policy": null, "profiles": [], "root": 1, "children": [2]},
        "canonicalization": 1,
        "command": {
            "executable_digest": "f".repeat(64),
            "full_file_revision": "7".repeat(64),
            "id": "00000000-0000-4000-8000-0000000000f1",
            "path": "morning.md",
            "root": "Commands",
            "schema_digest": "e".repeat(64),
        },
        "generation": 1,
        "inputs": {"root": "/tmp/fixture-caches"},
        "policy": "allow_scoped",
        "runner": "flow",
        "children": [{
            "command_id": "00000000-0000-4000-8000-0000000000a1",
            "executable_digest": "a".repeat(64),
            "generation": 3
        }],
        "timeout_seconds": 7200
    });
    let typed = round_trip::<PreparedInvocation>(&invocation).unwrap();
    assert_eq!(typed.runner, InvocationRunner::Flow);
    assert!(typed.cwd.is_none() && typed.env.is_none() && typed.executable.is_none());
}

#[test]
fn the_store_version_and_application_id_match_the_storage_contract() {
    let opening = Manifest::load("storage", "opening").unwrap();
    assert_eq!(
        opening.document["user_version"],
        Value::from(STORE_SCHEMA_VERSION)
    );
    assert_eq!(
        opening.document["application_id"],
        Value::from(APPLICATION_ID)
    );
    let retention = Manifest::load("storage", "retention").unwrap();
    assert_eq!(
        retention.document["user_version"],
        Value::from(STORE_SCHEMA_VERSION)
    );
    let tables = spec_json("storage/tables.json").unwrap();
    assert_eq!(tables["store_schema"], Value::from(STORE_SCHEMA_VERSION));
    let ddl = spec_text(&format!("storage/migrations/{STORE_SCHEMA_VERSION:04}.sql")).unwrap();
    assert!(ddl.contains(&format!("PRAGMA user_version = {STORE_SCHEMA_VERSION};")));
    assert!(ddl.contains(&format!("PRAGMA application_id = {APPLICATION_ID};")));
}
