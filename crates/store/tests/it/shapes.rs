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
fn folder_history_transition_payloads_match_the_schema_and_canonical_bytes() {
    let manifest = Manifest::load("policy", "folder-history").unwrap();
    assert_eq!(manifest.document["policy_record"], POLICY_RECORD_VERSION);
    let record = spec_json("policy/record.schema.json").unwrap();
    let schema = &record["$defs"]["folder_history"];
    let transitions = schema["properties"]["transition"]["oneOf"]
        .as_array()
        .unwrap();
    let registry = spec_json("policy/records.json").unwrap();
    let entry = registry["kinds"]
        .as_array()
        .unwrap()
        .iter()
        .find(|entry| entry["kind"] == schema["properties"]["kind"]["const"])
        .unwrap();
    assert_eq!(entry["presence"], "not_required");
    assert!(entry["revokes"].as_array().unwrap().is_empty());
    assert!(entry["supersedes"].is_null());
    assert_eq!(entry["only_at_seq_1"], false);
    check_cases(&manifest, |case| {
        let mut payload = manifest.document["binding"].clone();
        let change = case
            .input()
            .and_then(|v| v.pointer("/json/transition"))
            .ok_or("transition")?;
        payload["transition"] = change.clone();
        let keys = payload
            .as_object()
            .ok_or("payload")?
            .keys()
            .cloned()
            .collect::<Vec<_>>();
        enum_matches(&keys, &schema["required"])?;
        if payload["kind"] != schema["properties"]["kind"]["const"] {
            return Err("unexpected kind".into());
        }
        let matches = transitions
            .iter()
            .filter(|branch| {
                if let Some(values) = branch["enum"].as_array() {
                    return values.contains(change);
                }
                change.as_object().is_some_and(|members| {
                    let keys = members.keys().cloned().collect::<Vec<_>>();
                    enum_matches(&keys, &branch["required"]).is_ok()
                })
            })
            .count();
        if matches != 1 {
            return Err(format!("matched {matches} transition shapes"));
        }
        let fingerprint =
            overcoil_store::crypto::sha256_hex(&overcoil_format::canonical_json(&payload));
        if case.expected().and_then(|v| v["sha256"].as_str()) != Some(fingerprint.as_str()) {
            return Err("canonical payload changed".into());
        }
        if serde_json::from_value::<Payload>(payload).is_ok() {
            return Err("replace the pending history check with a round trip".into());
        }
        Ok(())
    })
    .unwrap();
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
    // Remove each entry when the signed store gains that payload.
    const ELIGIBILITY_KINDS: [&str; 3] = ["signer_trust", "folder_reviewer", "script_review"];
    let mut known = variant_strings(PayloadKind::ALL).unwrap();
    for kind in ELIGIBILITY_KINDS {
        assert!(
            !known.iter().any(|name| name == kind),
            "{kind} is implemented"
        );
        assert!(kinds.iter().any(|value| value == kind), "{kind}");
        known.push(kind.to_owned());
    }
    let subjects = variant_strings(RevocationSubject::ALL).unwrap();
    // History writers add the typed payload. Keep the full comparison and require
    // removal of the exception as soon as the type gains its kind.
    const PENDING_HISTORY_PAYLOADS: [&str; 1] = ["folder_history"];
    for kind in PENDING_HISTORY_PAYLOADS {
        assert!(
            serde_json::from_value::<PayloadKind>(Value::String(kind.to_owned())).is_err(),
            "{kind}"
        );
        assert!(!known.iter().any(|name| name == kind));
        known.push(kind.to_owned());
    }
    enum_matches(&known, &Value::Array(kinds)).unwrap();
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
    enum_matches(&known, &Value::Array(payload_refs)).unwrap();
    for kind in ELIGIBILITY_KINDS {
        assert_eq!(schema["$defs"][kind]["properties"]["kind"]["const"], kind);
    }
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
    // The registry's own list of what a revocation withdraws is the schema's.
    let revokes = registry["kinds"]
        .as_array()
        .unwrap()
        .iter()
        .find(|entry| entry["kind"] == "revocation")
        .unwrap()["revokes"]
        .clone();
    enum_matches(&subjects, &revokes).unwrap();
    enum_matches(
        &subjects,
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

// Check every shared type, code and fingerprint independently of the writer, so a change in
// serialization cannot silently widen a review.
#[test]
fn output_folder_cases_bind_the_review_before_creation() {
    use overcoil_format::canonical_json;
    use overcoil_store::crypto::sha256_hex;

    let cases = Manifest::load("storage", "output-folders").unwrap();
    let diagnostics = spec_json("results/diagnostic.schema.json").unwrap();
    let policy = spec_json("policy/errors.json").unwrap();
    let protocol = spec_json("protocol/errors.json").unwrap();
    let fingerprint = |data: &Value| sha256_hex(&canonical_json(data));
    let mut checked = false;
    check_cases(&cases, |case| {
        let input = &case.input().ok_or("missing input")?["json"];
        let steps = input["steps"].as_array().ok_or("missing steps")?;
        assert!(!steps.is_empty());
        assert!(
            steps
                .iter()
                .all(|step| step.as_str().is_some_and(|s| !s.is_empty()))
        );
        let expected = case.expected().ok_or("missing outcome")?;
        if let Some(code) = expected.get("diagnostic") {
            assert!(
                diagnostics["properties"]["code"]["enum"]
                    .as_array()
                    .unwrap()
                    .contains(code)
            );
        }
        if let Some(code) = expected.get("error") {
            assert!([&policy, &protocol].into_iter().any(|area| {
                area["codes"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .any(|entry| entry["code"] == *code)
            }));
        }
        if let Some(payload) = expected.get("registration") {
            let review = &payload["review"];
            let removal = &expected["removal"];
            let covered = |payload: &Value| {
                round_trip::<Payload>(payload)
                    .map(|typed| fingerprint(&typed.presence_value().unwrap()))
            };
            assert_eq!(expected["add_fingerprint"], covered(payload)?);
            assert_eq!(expected["remove_fingerprint"], covered(removal)?);
            assert_eq!(review["anchor"], fingerprint(&input["anchor"]));
            assert_eq!(payload["identity"], fingerprint(&input["folder"]));
            assert_ne!(review["anchor"], payload["identity"]);
            assert_eq!(removal["subject"], payload["kind"]);
            assert_eq!(removal["output_folder_id"], review["output_folder_id"]);
            assert_eq!(expected["add_fingerprint"], fingerprint(review));
            assert_ne!(expected["add_fingerprint"], fingerprint(payload));
            assert_eq!(expected["remove_fingerprint"], fingerprint(removal));
            checked = true;
        }
        Ok(())
    })
    .unwrap();
    assert!(checked);
}

/// Chain verification's schema check is the parse, so the parse refuses what the schema does:
/// each of these breaks one rule of an output folder's registration or revocation.
#[test]
fn an_output_folder_record_outside_the_schema_is_refused() {
    let cases = Manifest::load("storage", "output-folders").unwrap();
    let expected = cases
        .cases
        .iter()
        .find(|case| case.name == "parent-and-child")
        .and_then(|case| case.expected())
        .unwrap();
    let registration = &expected["registration"];
    for (pointer, value) in [
        (
            "/review/output_folder_id",
            serde_json::json!("root_01j8x3p0a2b4c6d8e0f2g4h6j8"),
        ),
        (
            "/review/output_folder_id",
            serde_json::json!("out_01j8x3p0a2b4c6d8e0f2g4h6ji"),
        ),
        ("/review/request_id", serde_json::json!("req_1")),
        ("/review/anchor", serde_json::json!("A".repeat(64))),
        ("/identity", serde_json::json!("0".repeat(63))),
        ("/review/missing", serde_json::json!(3)),
        ("/review/missing", serde_json::json!(-1)),
        ("/review/decision/create", serde_json::json!(false)),
        ("/review/decision/name", serde_json::json!("")),
        ("/review/decision/name", serde_json::json!("a/b")),
        ("/review/decision/name", serde_json::json!("n".repeat(129))),
        (
            "/review/decision/path",
            serde_json::json!("outside/Reports"),
        ),
    ] {
        let mut broken = registration.clone();
        set_pointer(&mut broken, pointer, value.clone()).unwrap();
        assert!(
            serde_json::from_value::<Payload>(broken).is_err(),
            "{pointer} {value}"
        );
    }
    let removal = &expected["removal"];
    let id = &removal["output_folder_id"];
    let root = "root_01j8x2z0a2b4c6d8e0f2g4h6j8";
    for broken in [
        serde_json::json!({"kind": "revocation", "subject": "output_folder_registration"}),
        serde_json::json!({"kind": "revocation", "subject": "output_folder_registration", "output_folder_id": "out_1"}),
        serde_json::json!({"kind": "revocation", "subject": "output_folder_registration", "output_folder_id": id, "root_id": root}),
        serde_json::json!({"kind": "revocation", "subject": "output_folder_registration", "output_folder_id": id, "running_flows": "finish"}),
        serde_json::json!({"kind": "revocation", "subject": "root_registration", "root_id": root, "output_folder_id": id}),
    ] {
        assert!(
            serde_json::from_value::<Payload>(broken.clone()).is_err(),
            "{broken}"
        );
    }
}
