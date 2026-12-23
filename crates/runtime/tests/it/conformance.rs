//! The protocol and policy fixtures whose behavior the runtime performs: framing, envelopes,
//! negotiation, authentication, deduplication, scopes, confirmations and invocation
//! fingerprints, loaded from `spec/`, never copied.
//!
//! Not asserted here, with the reason:
//! - `framing.json`'s `reads_payload`: the length prefix is decoded by the `protocol` crate,
//!   whose own tests prove the payload is never read past an out-of-bounds prefix.

#![cfg(debug_assertions)]

use crate::support;

use std::collections::BTreeMap;

use overcoil_engine::bind::{Bound, BoundInput, Value as InputValue};
use overcoil_fixtures::{Manifest, check_cases, spec_json};
use overcoil_protocol::envelope::ProtocolError;
use overcoil_protocol::ops::ClientKind;
use overcoil_runtime::confirmations::{self, Standing};
use overcoil_runtime::envelope::{Validated, validate};
use overcoil_runtime::gates::{self, covers};
use overcoil_runtime::negotiation::{Negotiation, VERSIONS_FIELD, negotiate};
use overcoil_runtime::{auth, base64, digests, error, strict_json};
use overcoil_store::invocation::{ConfirmationPolicy, PreparedInvocation, Scope};
use overcoil_store::open::Store;
use overcoil_store::runs::{
    self, Dispatch, DispatchDecision, DispatchFacts, DispatchOutcome, ExpireDecision,
    NewConfirmation, NewRun, PrincipalRow, Request, RequestDecision, RequestOutcome,
};
use serde_json::{Value, json};
use support::{NOW_MS, Temp};

fn expected_str<'a>(case: &'a overcoil_fixtures::Case, key: &str) -> Option<&'a str> {
    case.expected()
        .and_then(|e| e.get(key))
        .and_then(Value::as_str)
}

#[test]
fn framing_cases_decode_or_are_refused_before_the_payload() {
    let manifest = Manifest::load("protocol", "framing").unwrap();
    check_cases(&manifest, |case| {
        let bytes = manifest
            .input_bytes(case.input().ok_or("no input")?)
            .map_err(|e| e.to_string())?;
        let expected = case.expected().ok_or("no expected")?;
        match (strict_json::frames(&bytes), expected.get("frames")) {
            (Ok(frames), Some(Value::Array(want))) => {
                let got: Vec<Value> = frames.into_iter().map(Value::Object).collect();
                (got == *want)
                    .then_some(())
                    .ok_or_else(|| format!("decoded {got:?}, expected {want:?}"))
            }
            (Err(_), None) => (expected_str(case, "error") == Some("invalid_frame"))
                .then_some(())
                .ok_or_else(|| "refused a stream the manifest accepts".to_owned()),
            (Ok(_), _) => Err("accepted a stream the manifest refuses".to_owned()),
            (Err(e), Some(_)) => Err(format!("refused: {e}")),
        }
    })
    .unwrap();
}

#[test]
fn envelope_cases_give_the_kind_or_the_member_at_fault() {
    let manifest = Manifest::load("protocol", "envelopes").unwrap();
    check_cases(&manifest, |case| {
        let input = case.input().ok_or("no input")?;
        let expected = case.expected().ok_or("no expected")?;
        let valid = expected["valid"].as_bool().unwrap_or(false);
        let bytes = manifest.input_bytes(input).map_err(|e| e.to_string())?;
        let object = match strict_json::strict_object(&bytes) {
            Ok(object) => object,
            Err(_) => {
                return (!valid && expected["code"] == "invalid_frame")
                    .then_some(())
                    .ok_or_else(|| "refused as a frame".to_owned());
            }
        };
        match validate(&object, 1) {
            Ok(kind) => {
                let got = match kind {
                    Validated::Request(_) => "request",
                    Validated::Response => "response",
                    Validated::Event => "event",
                };
                (valid && expected["kind"] == got)
                    .then_some(())
                    .ok_or_else(|| format!("validated as {got}, expected {expected}"))
            }
            Err(invalid) => (!valid
                && expected["code"] == "invalid_envelope"
                && expected["field"] == invalid.field)
                .then_some(())
                .ok_or_else(|| format!("refused at {}, expected {expected}", invalid.field)),
        }
    })
    .unwrap();
}

#[test]
fn negotiation_cases_select_or_refuse() {
    let manifest = Manifest::load("protocol", "negotiation").unwrap();
    check_cases(&manifest, |case| {
        let input = case
            .input()
            .and_then(|i| i.get("json"))
            .ok_or("no json input")?;
        let offered: Vec<u64> =
            serde_json::from_value(input["hello"]["params"]["versions"].clone())
                .map_err(|e| e.to_string())?;
        let runtime: Vec<u64> =
            serde_json::from_value(input["runtime_versions"].clone()).map_err(|e| e.to_string())?;
        let expected = case.expected().ok_or("no expected")?;
        let outcome = negotiate(&offered, &runtime);
        let matches = match outcome {
            Negotiation::Selected(version) => expected["selected"] == version,
            Negotiation::Incompatible { next_step } => {
                expected["code"] == "incompatible_runtime" && expected["next_step"] == next_step
            }
            Negotiation::InvalidOffer => {
                expected["code"] == "invalid_params" && expected["field"] == VERSIONS_FIELD
            }
        };
        matches
            .then_some(())
            .ok_or_else(|| format!("{outcome:?} does not match {expected}"))
    })
    .unwrap();
}

#[test]
fn authentication_vectors_verify_with_the_fixtures_fake_keys() {
    let manifest = Manifest::load("protocol", "authentication").unwrap();
    check_cases(&manifest, |case| {
        let input = case
            .input()
            .and_then(|i| i.get("json"))
            .ok_or("no json input")?;
        let key: [u8; 32] = base64::decode_url(input["key"].as_str().ok_or("key")?)
            .ok_or("key is not base64url")?
            .try_into()
            .map_err(|_| "key is not 32 bytes")?;
        let session_id = input["session_id"].as_str().ok_or("session_id")?;
        let principal_id = input["principal_id"].as_str().ok_or("principal_id")?;
        let challenge = base64::decode_url(input["challenge"].as_str().ok_or("challenge")?)
            .ok_or("challenge is not base64url")?;
        let proof = input["proof"].as_str().ok_or("proof")?;
        let message: String = auth::proof_message(session_id, principal_id, &challenge)
            .iter()
            .map(|b| format!("{b:02x}"))
            .collect();
        if Some(message.as_str()) != expected_str(case, "message_hex") {
            return Err("the proof message differs".to_owned());
        }
        let verified = auth::verify_proof(&key, session_id, principal_id, &challenge, proof);
        let outcome = if verified {
            "authenticated"
        } else {
            "authentication_failed"
        };
        (expected_str(case, "outcome") == Some(outcome))
            .then_some(())
            .ok_or_else(|| format!("verified as {outcome}"))
    })
    .unwrap();
}

/// Every case of `nested-runs.json` through the decision the session makes at `session.hello`,
/// on either endpoint. The caller is process 300, a child of 200, a child of the system's first
/// process; the case's `ancestry` says which processes the runs that have not ended recorded.
/// A run that ended is not among them, and a reused process ID is recorded with another start
/// time. `tests/it/concurrency.rs` proves the same with real processes inside real runs.
#[test]
fn nested_run_cases_are_refused_by_run_context_or_ancestry() {
    use overcoil_runtime::nested::{self, Ancestor, ProcessIdentity};

    let manifest = Manifest::load("protocol", "nested-runs").unwrap();
    let lookup = |pid: u32| match pid {
        300 => Some(Ancestor {
            started_at_ms: 30,
            parent: 200,
        }),
        200 => Some(Ancestor {
            started_at_ms: 20,
            parent: 1,
        }),
        _ => None,
    };
    let identity = |pid, started_at_ms| ProcessIdentity { pid, started_at_ms };
    check_cases(&manifest, |case| {
        let input = &case.input().ok_or("no input")?["json"];
        let runs = match input["ancestry"].as_str() {
            Some("none") => vec![identity(900, 90)],
            Some("active_run") => vec![identity(200, 20)],
            Some("terminal_run") => Vec::new(),
            Some("reused_process_id") => vec![identity(200, 19)],
            other => return Err(format!("ancestry {other:?}")),
        };
        let run_context = input["hello"]["params"]["caller"]["run_context"].as_str();
        let got = nested::signal(run_context, Some(300), &runs, lookup);
        let want = match expected_str(case, "outcome") {
            Some("accepted") => None,
            Some("refused") => {
                if expected_str(case, "code") != Some("nested_runs_unsupported") {
                    return Err("an unexpected code".to_owned());
                }
                Some(expected_str(case, "signal").ok_or("no signal")?)
            }
            other => return Err(format!("outcome {other:?}")),
        };
        (got.map(nested::Signal::as_str) == want)
            .then_some(())
            .ok_or_else(|| format!("got {got:?}, expected {want:?}"))
    })
    .unwrap();
}

#[test]
fn every_gate_and_boundary_code_records_the_request_id() {
    let gates = spec_json("policy/gates.json").unwrap();
    let mut codes: Vec<String> = gates["gates"]
        .as_array()
        .unwrap()
        .iter()
        .flat_map(|gate| gate["codes"].as_array().unwrap().clone())
        .filter_map(|code| code.as_str().map(str::to_owned))
        .collect();
    codes.extend(
        gates["boundary_checks"]
            .as_array()
            .unwrap()
            .iter()
            .filter_map(|check| check["code"].as_str().map(str::to_owned)),
    );
    assert!(!codes.is_empty());
    for code in codes {
        assert!(error::is_registered(&code), "{code} is not in errors.json");
        // The caller gate's codes end the session or cancel the run, or answer a button
        // client's command as one that doesn't exist, rather than record a refusal; every other
        // gate refusal is a record.
        let caller_code = [
            "capability_denied",
            "nested_runs_unsupported",
            "client_revoked",
            "command_not_found",
        ]
        .contains(&code.as_str());
        assert_eq!(
            error::consumes_request_id(&code),
            !caller_code,
            "{code} disagrees with the registry"
        );
    }
}

fn principal_row(id: &str) -> PrincipalRow {
    PrincipalRow {
        principal_id: id.to_owned(),
        name: id.to_owned(),
        kind: ClientKind::Cli,
        display_name: id.to_owned(),
        client_version: "test".to_owned(),
        claimed_info_json: "{}".to_owned(),
        key: [7u8; 32],
        created_at: NOW_MS,
    }
}

/// Every submission of every case, through the request transaction. A refusal the registry
/// records reaches the transaction as a gate refusal; one it does not record never reaches it.
#[test]
fn deduplication_cases_through_the_request_transaction() {
    let manifest = Manifest::load("protocol", "deduplication").unwrap();
    let temp = Temp::new();
    let mut store = temp.open_store();
    let mut counter = 0u64;
    check_cases(&manifest, |case| {
        let input = case
            .input()
            .and_then(|i| i.get("json"))
            .ok_or("no json input")?;
        let submissions = input["submissions"].as_array().ok_or("submissions")?;
        let expected = case
            .expected()
            .and_then(|e| e["outcomes"].as_array())
            .ok_or("outcomes")?;
        let mut run_ids: Vec<String> = Vec::new();
        let mut outcomes: Vec<Value> = Vec::new();
        for submission in submissions {
            counter += 1;
            // Request IDs are scoped to the principal and the case, so each case gets its own
            // principal identities.
            let principal_id = format!(
                "{}-{}",
                submission["principal"].as_str().ok_or("principal")?,
                case.name
            );
            store
                .ensure_principal(&principal_row(&principal_id))
                .map_err(|e| e.to_string())?;
            let request = &submission["request"];
            let op = request["op"].as_str().ok_or("op")?;
            let params_digest = digests::sha256_hex(request["params"].to_string().as_bytes());
            let refused_with = submission["refused_with"].as_str();
            if let Some(code) = refused_with
                && !error::consumes_request_id(code)
            {
                run_ids.push(String::new());
                outcomes.push(json!({"outcome": "refused", "code": code}));
                continue;
            }
            let run_id = format!("run_{counter:026}");
            let outcome = store
                .request_run(
                    &Request {
                        principal_id: principal_id.clone(),
                        request_id: request["request_id"]
                            .as_str()
                            .ok_or("request_id")?
                            .to_owned(),
                        op: op.to_owned(),
                        params_digest,
                        submitted_at: NOW_MS,
                    },
                    &NewRun {
                        run_id: run_id.clone(),
                        command_id: "8730cfc7-f70a-4e48-b37f-bff7d321c5e0".to_owned(),
                        root_id: temp.root_id.clone(),
                        path: "print-message.md".to_owned(),
                        name: "print-message".to_owned(),
                        title: None,
                        principal_id: principal_id.clone(),
                        request_id: request["request_id"]
                            .as_str()
                            .unwrap_or_default()
                            .to_owned(),
                        requested_at: NOW_MS,
                        full_file_revision: "0".repeat(64),
                        executable_digest: "0".repeat(64),
                        schema_digest: "0".repeat(64),
                        inputs_json: "{}".to_owned(),
                        flow: false,
                    },
                    |_| match refused_with {
                        Some(code) => RequestDecision::Rejected {
                            error_json: serde_json::to_string(&*error::simple(code, "refused"))
                                .unwrap_or_default(),
                        },
                        None => RequestDecision::Queued,
                    },
                    &mut runs::never,
                )
                .map_err(|e| e.to_string())?;
            let value = match outcome {
                RequestOutcome::Created { .. } => {
                    run_ids.push(run_id);
                    match refused_with {
                        Some(code) => json!({"outcome": "refused", "code": code}),
                        None => json!({"outcome": "created"}),
                    }
                }
                RequestOutcome::Replayed(earlier) => {
                    let of = run_ids
                        .iter()
                        .position(|id| *id == earlier.run_id)
                        .ok_or("replayed an unknown run")?;
                    run_ids.push(String::new());
                    match earlier.rejection_json.as_deref() {
                        Some(rejection) => {
                            let error: ProtocolError =
                                serde_json::from_str(rejection).map_err(|e| e.to_string())?;
                            json!({"outcome": "replayed", "of": of, "code": error.code})
                        }
                        None => json!({"outcome": "replayed", "of": of}),
                    }
                }
                RequestOutcome::Conflict { .. } => {
                    run_ids.push(String::new());
                    json!({"outcome": "conflict", "code": "request_id_conflict"})
                }
            };
            outcomes.push(value);
        }
        (outcomes == *expected)
            .then_some(())
            .ok_or_else(|| format!("outcomes {outcomes:?}, expected {expected:?}"))
    })
    .unwrap();
}

#[test]
fn scope_cases_cover_or_refuse() {
    let manifest = Manifest::load("policy", "scopes").unwrap();
    let command_id = manifest.document["command_id"].as_str().unwrap().to_owned();
    let key = base64::decode_url(manifest.document["commitment_key"].as_str().unwrap()).unwrap();
    let declarations = manifest.document["declarations"]
        .as_object()
        .unwrap()
        .clone();
    for commitment in manifest.document["commitments"].as_array().unwrap() {
        assert_eq!(
            auth::commitment(
                &key,
                &command_id,
                commitment["param"].as_str().unwrap(),
                commitment["value"].as_str().unwrap()
            ),
            commitment["commitment"].as_str().unwrap()
        );
    }
    check_cases(&manifest, |case| {
        let input = case
            .input()
            .and_then(|i| i.get("json"))
            .ok_or("no json input")?;
        let expected = case.expected().ok_or("no expected")?;
        let scope: Option<Scope> =
            serde_json::from_value(input["scope"].clone()).map_err(|e| e.to_string())?;
        let current = input["current"].as_bool().unwrap_or(true);
        let mut bound = Bound::new();
        for (name, value) in input["inputs"].as_object().ok_or("inputs")? {
            let sensitive = declarations
                .get(name)
                .and_then(|d| d["sensitive"].as_bool())
                .unwrap_or(false);
            let value = match value {
                Value::String(text) => InputValue::Text(text.clone()),
                Value::Number(n) => InputValue::Integer(n.as_i64().ok_or("integer")?),
                Value::Bool(b) => InputValue::Boolean(*b),
                _ => return Err("unsupported input".to_owned()),
            };
            bound.insert(
                name.clone(),
                BoundInput {
                    value,
                    sensitive,
                    defaulted: false,
                },
            );
        }
        let covered = current
            && scope
                .as_ref()
                .is_some_and(|scope| covers(scope, &bound, &command_id, &key));
        (expected["covered"] == covered)
            .then_some(())
            .ok_or_else(|| format!("covered {covered}, expected {expected}"))
    })
    .unwrap();
    let _unused: BTreeMap<String, String> = BTreeMap::new();
}

/// The two payloads `presence.json` fingerprints, through the runtime's canonical bytes.
#[test]
fn presence_fixture_fingerprints_are_the_sha256_of_the_canonical_payload() {
    use overcoil_runtime::presence::decision_fingerprint;
    use overcoil_store::policy::Payload;
    let manifest = spec_json("policy/fixtures/presence.json").unwrap();
    let fingerprints = manifest["fingerprints"].as_array().unwrap();
    assert_eq!(fingerprints.len(), 2);
    for entry in fingerprints {
        let payload: Payload = serde_json::from_value(entry["payload"].clone()).unwrap();
        assert_eq!(
            decision_fingerprint(&payload),
            entry["decision_fingerprint"].as_str().unwrap(),
            "{}",
            entry["payload"]["kind"]
        );
    }
    // An output folder's registration is covered by its review, alone and beside other records.
    let outputs = Manifest::load("storage", "output-folders").unwrap();
    let case = outputs
        .cases
        .iter()
        .find(|case| case.name == "parent-and-child")
        .and_then(|case| case.expected())
        .unwrap();
    let typed = |name: &str| serde_json::from_value::<Payload>(case[name].clone()).unwrap();
    let (add, remove) = (typed("registration"), typed("removal"));
    assert_eq!(decision_fingerprint(&add), case["add_fingerprint"]);
    assert_eq!(decision_fingerprint(&remove), case["remove_fingerprint"]);
    let covered = serde_json::json!([case["registration"]["review"], case["removal"]]);
    assert_eq!(
        overcoil_runtime::presence::decisions_fingerprint(&[add, remove]),
        overcoil_store::crypto::sha256_hex(&overcoil_format::canonical_json(&covered))
    );
    assert_eq!(
        manifest["challenge_lifetime_seconds"].as_i64().unwrap() * 1000,
        overcoil_runtime::presence::CHALLENGE_LIFETIME_MS
    );
}

/// Every case of `presence.json`: whether the decision needs presence comes from the
/// registry, and an assertion's fate from the rule verifier, with the challenge state and
/// binding the case describes.
#[test]
fn presence_cases_are_decided_by_the_registry_and_the_rules() {
    use overcoil_protocol::presence::{PresenceAssertion, PresenceMethod};
    use overcoil_protocol::time::parse_time;
    use overcoil_runtime::presence::{
        IssuedChallenge, PresenceVerifier, RuleVerifier, requires_presence,
    };
    use overcoil_store::policy::PayloadKind;
    let manifest = Manifest::load("policy", "presence").unwrap();
    let fingerprint = "555e4687526b1cf1e3fa1c328ecee6bcd45ce975719dfeef25c45c2d10a4b81d";
    let other_fingerprint = "0000000000000000000000000000000000000000000000000000000000000001";
    let challenge_value = "MDEyMzQ1Njc4OWFiY2RlZjAxMjM0NTY3ODlhYmNkZWY";
    let other_challenge = "ZmVkY2JhOTg3NjU0MzIxMGZlZGNiYTk4NzY1NDMyMTA";
    let lifetime = overcoil_runtime::presence::CHALLENGE_LIFETIME_MS;
    check_cases(&manifest, |case| {
        let input = case
            .input()
            .and_then(|input| input.get("json"))
            .ok_or("no json input")?;
        // A per-run confirmation has no payload kind: it needs presence for a `touch_id` run it
        // confirms, read through the recorded policies, and its challenge names the run.
        let confirm_run = input["decision"] == "confirm_run";
        let required = if confirm_run {
            let setting = input["run_setting"].as_str().ok_or("no run_setting")?;
            let answer = input["answer"].as_str().ok_or("no answer")?;
            setting == "touch_id" && answer == "confirm"
        } else {
            let kind_name = input["payload_kind"].as_str().ok_or("no payload_kind")?;
            let kind = PayloadKind::ALL
                .iter()
                .copied()
                .find(|k| k.as_str() == kind_name)
                .ok_or_else(|| format!("unknown kind {kind_name}"))?;
            let condition = input["condition_holds"].as_bool().unwrap_or(false);
            requires_presence(kind, condition)
        };
        let expected = case.expected().ok_or("no expected")?;
        let outcome: Result<(), &'static str> = if !required {
            Ok(())
        } else {
            match input.get("assertion").filter(|a| !a.is_null()) {
                None => RuleVerifier
                    .verify(None, None, fingerprint, 0)
                    .map_err(|r| r.reason()),
                Some(a) => {
                    let issued_at = parse_time(a["issued_at"].as_str().ok_or("issued_at")?)
                        .ok_or("issued_at")?;
                    let received_at = parse_time(a["received_at"].as_str().ok_or("received_at")?)
                        .ok_or("received_at")?;
                    let state = a["challenge_state"].as_str().ok_or("challenge_state")?;
                    let binds = a["binds_decision"].as_bool().unwrap_or(false);
                    let names_the_run = a["names_the_run"].as_bool().unwrap_or(true);
                    let run = confirm_run.then_some("run_01j8x3m0a2b4c6d8e0f2g4h6j8");
                    let issued_for = if names_the_run {
                        run
                    } else {
                        Some("run_01j8x3m0a2b4c6d8e0f2g4h6j9")
                    };
                    let issued = (state != "unknown").then(|| {
                        IssuedChallenge {
                            challenge: challenge_value.to_owned(),
                            decision_fingerprint: fingerprint.to_owned(),
                            expires_at_ms: issued_at + lifetime,
                            used: state == "used",
                        }
                        .for_run(issued_for, run)
                    });
                    let assertion = PresenceAssertion {
                        presence_assertion: 1,
                        challenge: if state == "unknown" {
                            other_challenge.to_owned()
                        } else {
                            challenge_value.to_owned()
                        },
                        decision_fingerprint: if binds {
                            fingerprint.to_owned()
                        } else {
                            other_fingerprint.to_owned()
                        },
                        method: match a["method"].as_str() {
                            Some("password") => PresenceMethod::Password,
                            _ => PresenceMethod::Biometry,
                        },
                        authenticated_at: a["authenticated_at"]
                            .as_str()
                            .ok_or("authenticated_at")?
                            .to_owned(),
                    };
                    RuleVerifier
                        .verify(issued.as_ref(), Some(&assertion), fingerprint, received_at)
                        .map_err(|r| r.reason())
                }
            }
        };
        let accepted = expected["accepted"].as_bool().unwrap_or(false);
        match outcome {
            Ok(()) if accepted => Ok(()),
            Ok(()) => Err("accepted a decision the manifest refuses".to_owned()),
            Err(reason) if !accepted && expected["reason"].as_str() == Some(reason) => Ok(()),
            Err(reason) => Err(format!("refused with {reason}, expected {expected}")),
        }
    })
    .unwrap();
}

/// The instant a manifest writes as a time string.
fn instant(value: &Value) -> Result<i64, String> {
    value
        .as_str()
        .and_then(overcoil_protocol::time::parse_time)
        .ok_or_else(|| format!("{value} is not a time"))
}

/// A run request that waits for the person, with a confirmation created at `created_at`.
fn request_awaiting(
    store: &mut Store,
    temp: &Temp,
    run_id: &str,
    request_id: &str,
    created_at: i64,
) -> Result<(), String> {
    store
        .request_run(
            &Request {
                principal_id: "prn-confirmations".to_owned(),
                request_id: request_id.to_owned(),
                op: "run.request".to_owned(),
                params_digest: "0".repeat(64),
                submitted_at: created_at,
            },
            &NewRun {
                run_id: run_id.to_owned(),
                command_id: "4b3a2c1d-0e9f-4a8b-9c7d-6e5f4a3b2c1d".to_owned(),
                root_id: temp.root_id.clone(),
                path: "base.md".to_owned(),
                name: "base-command".to_owned(),
                title: None,
                principal_id: "prn-confirmations".to_owned(),
                request_id: request_id.to_owned(),
                requested_at: created_at,
                full_file_revision: "0".repeat(64),
                executable_digest: "0".repeat(64),
                schema_digest: "0".repeat(64),
                inputs_json: "{}".to_owned(),
                flow: false,
            },
            |_| {
                RequestDecision::AwaitingConfirmation(NewConfirmation {
                    confirmation_id: format!("cfm-{run_id}"),
                    fingerprint: CONFIRMED_FINGERPRINT.to_owned(),
                    policy: ConfirmationPolicy::Confirm,
                    target_json: "null".to_owned(),
                    created_at,
                    expires_at: created_at + overcoil_runtime::CONFIRMATION_LIFETIME_MS,
                })
            },
            &mut runs::never,
        )
        .map(|_| ())
        .map_err(|e| e.to_string())
}

/// The fingerprint a confirmation in these cases binds, and the one the boundary recomputes when
/// the file, the admission or anything else in the canonical form changed.
const CONFIRMED_FINGERPRINT: &str =
    "fb1509f433e0a386096248b2266fccb57cabbce5b3fb2697c4f41349d92deb2f";
const CHANGED_FINGERPRINT: &str =
    "0000000000000000000000000000000000000000000000000000000000000000";

/// `confirmations.json` through the store's request, confirm, decline, expire, dispatch and
/// recover transactions, with the runtime's judgment (`confirmations::judge`) deciding in the
/// expire transaction at the dispatch instant and the invocation gate's confirmation half
/// (`gates::confirmation`) deciding at the boundary. `state` is the case's confirmation as the
/// store holds it afterwards; `dispatched` is whether the dispatch committed; `code` is the case
/// run's rejection, null for a run cancelled before its boundary, or, when the run no longer
/// reaches the boundary, the refusal the confirmation gets when presented again.
///
/// An event is what it does to the store: `confirmed` and `declined` are the person's answers,
/// `file_edited` and `admission_superseded` change the
/// fingerprint a preparation recomputes, `profile_revised` and `command_disabled` make a gate
/// refuse the preparation, and `runtime_restarted` opens the store again and recovers. Which gate
/// refuses a real world is `tests/it/gates.rs`'s and `tests/it/confirmation.rs`'s; `cancelled` is
/// the cancel transaction for the case's principal. Named here and not driven, with the reason:
/// `mac-woke-from-sleep`, because no wake event reaches the runtime.
#[test]
fn confirmation_cases_through_the_run_transactions() {
    let manifest = Manifest::load("policy", "confirmations").unwrap();
    let document = spec_json("policy/fixtures/confirmations.json").unwrap();
    assert_eq!(
        document["lifetime_seconds"].as_i64().unwrap() * 1000,
        overcoil_runtime::CONFIRMATION_LIFETIME_MS
    );
    let not_driven = ["mac-woke-from-sleep"];
    let mut named = Vec::new();
    check_cases(&manifest, |case| {
        let expected = case.expected().ok_or("no expected")?;
        if let Some(code) = expected["code"].as_str()
            && !error::is_registered(code)
        {
            return Err(format!("{code} is not a registered code"));
        }
        if not_driven.contains(&case.name.as_str()) {
            named.push(case.name.clone());
            return Ok(());
        }
        let input = &case.input().ok_or("no input")?["json"];
        let created_at = instant(&input["created_at"])?;
        let dispatch = &input["dispatch"];
        let at = instant(&dispatch["at"])?;

        let temp = Temp::new();
        let mut store = temp.open_store();
        temp.register_root(&mut store);
        store
            .ensure_principal(&principal_row("prn-confirmations"))
            .map_err(|e| e.to_string())?;
        let run = "run-case";
        request_awaiting(&mut store, &temp, run, "req-case", created_at)?;
        let mut boundary_fingerprint = CONFIRMED_FINGERPRINT;
        let mut refused = false;
        if input["initial_state"] == "used" {
            store
                .confirm_run(run, created_at, &mut runs::never)
                .map_err(|e| e.to_string())?;
            let used = store
                .dispatch_run(
                    run,
                    created_at + 1_000,
                    |facts| decide(facts, run, CONFIRMED_FINGERPRINT, created_at + 1_000),
                    &mut runs::never,
                )
                .map_err(|e| e.to_string())?;
            if used != DispatchOutcome::Dispatched {
                return Err(format!("the first use did not dispatch: {used:?}"));
            }
        }
        for event in input["events"].as_array().ok_or("events")? {
            let when = instant(&event["at"])?;
            match event["event"].as_str().ok_or("event")? {
                "confirmed" => {
                    store
                        .confirm_run(run, when, &mut runs::never)
                        .map_err(|e| e.to_string())?;
                }
                "declined" => {
                    let error = error::simple("confirmation_declined", "The person declined.");
                    let json = serde_json::to_string(&error).map_err(|e| e.to_string())?;
                    store
                        .decline_run(run, &json, when)
                        .map_err(|e| e.to_string())?;
                }
                "file_edited" | "admission_superseded" => {
                    boundary_fingerprint = CHANGED_FINGERPRINT
                }
                "profile_revised" | "command_disabled" => refused = true,
                "cancelled" => {
                    store
                        .cancel_run(run, Some("prn-confirmations"), when, &mut runs::never)
                        .map_err(|e| e.to_string())?;
                }
                "runtime_restarted" => {
                    drop(store);
                    store = temp.open_store();
                    store.recover(when).map_err(|e| e.to_string())?;
                }
                other => return Err(format!("event {other}")),
            }
        }
        if dispatch["fingerprint_matches"] == false {
            boundary_fingerprint = CHANGED_FINGERPRINT;
        }

        // The runtime ends what can no longer be used before anything reaches the boundary.
        store
            .expire_confirmations(
                at,
                |_, candidate, row| {
                    if candidate.run_id != run {
                        return ExpireDecision::Keep;
                    }
                    let standing = if refused {
                        Standing::Refused { cancels: false }
                    } else {
                        Standing::Prepared(boundary_fingerprint)
                    };
                    confirmations::judge(row, standing, at)
                },
                &mut runs::never,
            )
            .map_err(|e| e.to_string())?;

        // The run the boundary decides: the case's own, or, when the confirmation is presented
        // for another run, a second run holding no confirmation of its own.
        let presented = store.confirmation(run).map_err(|e| e.to_string())?;
        let dispatched_run = if dispatch["run_matches"] == false {
            let other = "run-other";
            store
                .request_run(
                    &Request {
                        principal_id: "prn-confirmations".to_owned(),
                        request_id: "req-other".to_owned(),
                        op: "run.request".to_owned(),
                        params_digest: "1".repeat(64),
                        submitted_at: created_at,
                    },
                    &NewRun {
                        run_id: other.to_owned(),
                        command_id: "4b3a2c1d-0e9f-4a8b-9c7d-6e5f4a3b2c1e".to_owned(),
                        root_id: temp.root_id.clone(),
                        path: "other.md".to_owned(),
                        name: "other".to_owned(),
                        title: None,
                        principal_id: "prn-confirmations".to_owned(),
                        request_id: "req-other".to_owned(),
                        requested_at: created_at,
                        full_file_revision: "0".repeat(64),
                        executable_digest: "0".repeat(64),
                        schema_digest: "0".repeat(64),
                        inputs_json: "{}".to_owned(),
                        flow: false,
                    },
                    |_| RequestDecision::Queued,
                    &mut runs::never,
                )
                .map_err(|e| e.to_string())?;
            other
        } else {
            run
        };
        let outcome = store
            .dispatch_run(
                dispatched_run,
                at,
                |facts| {
                    let mut facts = facts.clone();
                    facts.confirmation = presented.clone();
                    decide(&facts, dispatched_run, boundary_fingerprint, at)
                },
                &mut runs::never,
            )
            .map_err(|e| e.to_string())?;

        let row = store
            .confirmation(run)
            .map_err(|e| e.to_string())?
            .ok_or("no row")?;
        let rejection = store
            .run(dispatched_run)
            .map_err(|e| e.to_string())?
            .and_then(|row| row.rejection_json)
            .map(|json| serde_json::from_str::<ProtocolError>(&json).map(|e| e.code))
            .transpose()
            .map_err(|e| e.to_string())?;
        let presented_again = gates::confirmation(Some(&row), run, boundary_fingerprint, at);
        let cancelled = store
            .run(run)
            .map_err(|e| e.to_string())?
            .is_some_and(|row| row.state == "cancelled");
        let (state, code) = match (&rejection, &outcome) {
            (Some(code), _) => (row.state.clone(), Some(code.clone())),
            (None, _) if cancelled => (row.state.clone(), None),
            (None, DispatchOutcome::Dispatched) => (row.state.clone(), None),
            (None, _) => match &presented_again {
                Ok(_) => (row.state.clone(), None),
                Err(refusal) => (row.state.clone(), Some(refusal.error.code.clone())),
            },
        };
        let got = json!({
            "state": state,
            "dispatched": outcome == DispatchOutcome::Dispatched,
            "code": code,
        });
        (got == *expected)
            .then_some(())
            .ok_or_else(|| format!("reached {got}, expected {expected}"))
    })
    .unwrap();
    assert_eq!(named, not_driven, "every case not driven is named");
}

/// The dispatch decision the executor makes about the confirmation, over the facts the store
/// read: the invocation gate's confirmation half, and nothing else.
fn decide(facts: &DispatchFacts, run_id: &str, fingerprint: &str, at: i64) -> DispatchDecision {
    match gates::confirmation(facts.confirmation.as_ref(), run_id, fingerprint, at) {
        Ok(confirmation_id) => DispatchDecision::Dispatch(Dispatch {
            fingerprint: fingerprint.to_owned(),
            decided_at: at,
            basis_json: json!({"admission": 1, "policy": null, "profiles": [], "root": 1})
                .to_string(),
            confirmation_id: Some(confirmation_id),
            invocation_json: "{}".to_owned(),
        }),
        Err(refusal) => DispatchDecision::Refuse {
            error_json: serde_json::to_string(&refusal.error).unwrap_or_default(),
            confirmation: refusal.end,
        },
    }
}

/// `invocations.json`: the runtime's fingerprint is the SHA-256 of exactly the canonical bytes the
/// manifest gives, for the base invocation and every edit of it.
#[test]
fn invocation_fingerprints_are_the_manifests() {
    let manifest = Manifest::load("policy", "invocations").unwrap();
    let bases = manifest.document["invocations"].as_object().unwrap();
    check_cases(&manifest, |case| {
        let spec = &case.input().ok_or("no input")?["json"]["invocation"];
        let base: PreparedInvocation =
            serde_json::from_value(bases[spec["base"].as_str().ok_or("base")?].clone())
                .map_err(|e| e.to_string())?;
        let mut value = serde_json::to_value(&base).map_err(|e| e.to_string())?;
        for edit in spec["edits"].as_array().ok_or("edits")? {
            overcoil_fixtures::set_pointer(
                &mut value,
                edit["set"].as_str().ok_or("set")?,
                edit["value"].clone(),
            )
            .map_err(|e| e.to_string())?;
        }
        let invocation: PreparedInvocation =
            serde_json::from_value(value).map_err(|e| e.to_string())?;
        let expected = case.expected().ok_or("no expected")?;
        let canonical = serde_json::to_value(&invocation)
            .map_err(|e| e.to_string())?
            .to_string();
        let hex: String = canonical.bytes().map(|b| format!("{b:02x}")).collect();
        if Some(hex.as_str()) != expected["canonical_hex"].as_str() {
            return Err(format!("canonical bytes {canonical}"));
        }
        let fingerprint = gates::fingerprint(&invocation);
        if Some(fingerprint.as_str()) != expected["fingerprint"].as_str() {
            return Err(format!("fingerprint {fingerprint}"));
        }
        let changed = fingerprint != gates::fingerprint(&base);
        (Some(changed) == expected["fingerprint_changed"].as_bool())
            .then_some(())
            .ok_or_else(|| "fingerprint_changed differs".to_owned())
    })
    .unwrap();
}
