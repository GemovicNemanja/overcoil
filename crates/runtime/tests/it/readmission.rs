//! Re-approving unchanged commands together after a re-trust (`spec/policy/chain.md`, unchanged
//! commands after a re-trust; `spec/policy/decisions.md`, re-approving unchanged commands
//! together).
//!
//! The two manifests drive the rules as the runtime holds them:
//!
//! - `prior-approvals.json` through `readmission::prior_approval`. Each replaced record is signed
//!   with a fixture key by the store's own `record_code` and checked by the store's own
//!   `verifies_alone` under the key in force: a record that doesn't verify carries a code made
//!   under another key, and a world whose recovery drew a new key checks every record under that
//!   key. A prior approval names no schedule to reconnect, since a command's schedules are its
//!   file's; a record naming one of its schedules still counts.
//! - `readmissions.json` through `readmission::check_step`, the presence rules of
//!   `presence::RuleVerifier` over the fingerprint `presence::decisions_fingerprint` takes of the
//!   step's payloads, and the payloads in the order the runtime appends them. The manifest's files
//!   accept every decision under `decision.admit`'s own rules, so the ordinary rules are a step
//!   that builds the admission from the decision and the file's digests.
//!
//! The runtime tests below them run the same rules over a real store and the real socket.

use crate::support;

use std::collections::BTreeMap;

use overcoil_fixtures::{Manifest, check_cases, set_pointer};
use overcoil_protocol::decisions::{AdmissionDecision, RecoveryResolution};
use overcoil_protocol::envelope::ProtocolError;
use overcoil_protocol::ops::{PriorApproval, RunPolicy, Source};
use overcoil_protocol::presence::{PRESENCE_ASSERTION_VERSION, PresenceAssertion, PresenceMethod};
use overcoil_runtime::error;
use overcoil_runtime::presence::{self, IssuedChallenge, PresenceVerifier, Refusal, RuleVerifier};
use overcoil_runtime::readmission::{self, Facts, File};
use overcoil_store::chain::{ChainRecord, GENESIS_HASH, record_code, verifies_alone};
use overcoil_store::keys::ChainKey;
use overcoil_store::policy::{
    Admission, POLICY_RECORD_VERSION, Payload, PayloadKind, Policy, PolicyRecord, RootRegistration,
};
use overcoil_store::recovery::ReplacedRecord;
use serde_json::{Value, json};

#[cfg(test)]
mod helpers {
    use super::*;

    /// The base world a case names, with its edits applied.
    pub fn world(manifest: &Manifest, input: &Value) -> Result<Value, String> {
        let world = &input["json"]["world"];
        let mut value = manifest.document["worlds"][world["base"].as_str().ok_or("base")?].clone();
        for edit in world["edits"].as_array().ok_or("edits")? {
            let pointer = edit["set"].as_str().ok_or("set")?;
            set_pointer(&mut value, pointer, edit["value"].clone()).map_err(|e| e.to_string())?;
        }
        Ok(value)
    }

    /// The key the replaced chain was signed with, and two others.
    pub fn key(byte: u8) -> ChainKey {
        ChainKey::from_bytes([byte; 32])
    }

    /// A replaced chain's record as the store keeps it: signed under the old key, or, for one
    /// that does not verify, under another, then checked on its own under the key in force.
    pub fn replaced_record(entry: &Value, in_force: &ChainKey) -> Result<ReplacedRecord, String> {
        let seq = entry["seq"].as_u64().ok_or("seq")?;
        let record = PolicyRecord {
            mac: String::new(),
            payload: serde_json::from_value(entry["payload"].clone()).map_err(|e| e.to_string())?,
            policy_record: POLICY_RECORD_VERSION,
            previous_hash: GENESIS_HASH.to_owned(),
            recorded_at: entry["recorded_at"]
                .as_str()
                .ok_or("recorded_at")?
                .to_owned(),
            seq,
        };
        let mut value = serde_json::to_value(&record).map_err(|e| e.to_string())?;
        let signer = if entry["verifies"] == true {
            key(1)
        } else {
            key(3)
        };
        value["mac"] = Value::from(record_code(&signer, &value));
        let verified = verifies_alone(&value, in_force).map(|record| ChainRecord {
            chain_id: 1,
            seq: record.seq,
            recorded_at: record.recorded_at,
            payload: record.payload,
        });
        Ok(ReplacedRecord {
            json: value.to_string(),
            verified,
        })
    }

    /// `prior-approvals.json`: the command's prior approval in one world, or none.
    pub fn prior_of(world: &Value) -> Result<Option<PriorApproval>, String> {
        let command_id = world["command_id"].as_str().ok_or("command_id")?;
        let resolution = match world["recovery"]["resolution"].as_str() {
            Some("retrust") => RecoveryResolution::Retrust,
            Some("reset") => RecoveryResolution::Reset,
            other => return Err(format!("resolution {other:?}")),
        };
        let in_force = match world["recovery"]["key"].as_str() {
            Some("kept") => key(1),
            Some("new") => key(2),
            other => return Err(format!("key {other:?}")),
        };
        let replaced = world["replaced_chain"]
            .as_array()
            .ok_or("replaced_chain")?
            .iter()
            .map(|entry| replaced_record(entry, &in_force))
            .collect::<Result<Vec<_>, _>>()?;
        let admission_root = world["replaced_chain"]
            .as_array()
            .into_iter()
            .flatten()
            .find_map(|entry| entry["payload"]["root"].as_str())
            .ok_or("an admission names a root")?;
        let mut current = vec![];
        if world["current_chain"]["root_registered"] == true {
            current.push(ChainRecord {
                chain_id: 2,
                seq: 2,
                recorded_at: "2026-09-30T08:00:00Z".to_owned(),
                payload: Payload::RootRegistration(RootRegistration {
                    name: "work".to_owned(),
                    path: "/Users/example/work".to_owned(),
                    root_id: admission_root.to_owned(),
                }),
            });
        }
        if world["current_chain"]["admits_command"] == true {
            current.push(ChainRecord {
                chain_id: 2,
                seq: 3,
                recorded_at: "2026-09-30T08:01:00Z".to_owned(),
                payload: Payload::Admission(Admission {
                    buttons: None,
                    command_id: command_id.to_owned(),
                    executable_digest: "1".repeat(64),
                    full_file_revision: "3".repeat(64),
                    generation: 1,
                    policy: Policy::Confirm,
                    profiles: Vec::new(),
                    root: admission_root.to_owned(),
                    schema_digest: "2".repeat(64),
                    scope: None,
                    secret_grants: Vec::new(),
                    source: Source {
                        root: "work".to_owned(),
                        path: "weekly-report.md".to_owned(),
                    },
                    target: None,
                    examples: None,
                    flow: None,
                }),
            });
        }
        let file = &world["file"];
        let one = File {
            valid: file["valid"] == true,
            flow: file["flow"] == true,
            root: file["source"]["root"].as_str().ok_or("root")?,
            path: file["source"]["path"].as_str().ok_or("path")?,
            executable_digest: file["executable_digest"].as_str(),
            schema_digest: file["schema_digest"].as_str(),
        };
        let files = vec![one; file["present_files"].as_u64().ok_or("present_files")? as usize];
        let profiles_now: BTreeMap<String, u64> = world["profiles_now"]
            .as_array()
            .ok_or("profiles_now")?
            .iter()
            .filter_map(|p| Some((p["name"].as_str()?.to_owned(), p["revision"].as_u64()?)))
            .collect();
        let profile_revision = |name: &str| profiles_now.get(name).copied();
        let schedules: Vec<&str> = world["schedules"]
            .as_array()
            .ok_or("schedules")?
            .iter()
            .map(|s| s["schedule_id"].as_str().unwrap_or_default())
            .collect();
        let facts = Facts {
            command_id,
            resolution: Some(resolution),
            replaced: &replaced,
            current: &current,
            files: &files,
            archived: file["archived"] == true,
            profile_revision: &profile_revision,
            examples_failed: world["examples_status"] == "failed",
            schedules: &schedules,
        };
        Ok(readmission::prior_approval(&facts))
    }

    /// The admission the ordinary rules build for a decision against the manifest's files.
    pub fn admission_of(decision: &AdmissionDecision, files: &Value) -> Result<Admission, String> {
        let file = &files[&decision.command_id];
        let value = |member: &Option<serde_json::Map<String, Value>>| {
            member.clone().map(Value::Object).unwrap_or(Value::Null)
        };
        Ok(Admission {
            buttons: None,
            command_id: decision.command_id.clone(),
            executable_digest: file["executable_digest"]
                .as_str()
                .ok_or("digest")?
                .to_owned(),
            full_file_revision: "3".repeat(64),
            generation: 1,
            policy: match decision.policy {
                RunPolicy::Confirm => Policy::Confirm,
                RunPolicy::AllowScoped => Policy::AllowScoped,
                RunPolicy::ConfirmTarget => Policy::ConfirmTarget,
            },
            profiles: serde_json::from_value(Value::Array(
                decision
                    .profiles
                    .iter()
                    .cloned()
                    .map(Value::Object)
                    .collect(),
            ))
            .map_err(|e| e.to_string())?,
            root: "root_01j8x3m0a2b4c6d8e0f2g4h6j8".to_owned(),
            schema_digest: file["schema_digest"].as_str().ok_or("digest")?.to_owned(),
            scope: serde_json::from_value(value(&decision.scope)).map_err(|e| e.to_string())?,
            secret_grants: serde_json::from_value(Value::Array(
                decision
                    .secret_grants
                    .iter()
                    .cloned()
                    .map(Value::Object)
                    .collect(),
            ))
            .map_err(|e| e.to_string())?,
            source: Source {
                root: "work".to_owned(),
                path: format!("{}.md", decision.command_id),
            },
            target: serde_json::from_value(value(&decision.target)).map_err(|e| e.to_string())?,
            examples: None,
            flow: None,
        })
    }

    /// What a step comes to: the refusal, or the payloads appended in order.
    pub fn step_of(world: &Value) -> Result<Result<Vec<Payload>, Box<ProtocolError>>, String> {
        let priors: BTreeMap<String, PriorApproval> =
            serde_json::from_value(world["prior_approvals"].clone()).map_err(|e| e.to_string())?;
        let step = &world["step"];
        let decision: AdmissionDecision =
            serde_json::from_value(step["decision"].clone()).map_err(|e| e.to_string())?;
        let readmit: Vec<AdmissionDecision> =
            serde_json::from_value(step["readmit"].clone()).map_err(|e| e.to_string())?;
        let decisions: Vec<&AdmissionDecision> =
            std::iter::once(&decision).chain(&readmit).collect();
        let built = readmission::check_step(
            &decisions,
            |_, decision| {
                admission_of(decision, &world["files"])
                    .map_err(|e| error::simple("internal_error", e))
            },
            |id| priors.get(id).cloned(),
        );
        let built = match built {
            Ok(built) => built,
            Err(refusal) => return Ok(Err(refusal)),
        };
        // Every admission needs presence (`records.json`), so every step does.
        let required = presence::requires_presence(PayloadKind::Admission, false);
        let payloads: Vec<Payload> = built.into_iter().map(Payload::Admission).collect();
        let fingerprint = presence::decisions_fingerprint(&payloads);
        let challenge = "MDEyMzQ1Njc4OWFiY2RlZjAxMjM0NTY3ODlhYmNkZWY".to_owned();
        let issued = IssuedChallenge {
            challenge: challenge.clone(),
            decision_fingerprint: fingerprint.clone(),
            expires_at_ms: i64::MAX,
            used: false,
        };
        let assertion = (step["presence"] == "valid").then(|| PresenceAssertion {
            presence_assertion: PRESENCE_ASSERTION_VERSION,
            challenge,
            decision_fingerprint: fingerprint.clone(),
            method: PresenceMethod::Biometry,
            authenticated_at: "2026-09-30T08:00:00Z".to_owned(),
        });
        if (required || assertion.is_some())
            && let Err(refusal) =
                RuleVerifier.verify(Some(&issued), assertion.as_ref(), &fingerprint, 0)
        {
            return Ok(Err(refused_presence(refusal)));
        }
        Ok(Ok(payloads))
    }

    fn refused_presence(refusal: Refusal) -> Box<ProtocolError> {
        error::error(
            "presence_required",
            "The decision needs a human-presence assertion that binds it.",
            None,
            json!({"reason": refusal.reason()}),
        )
    }

    /// A payload as the manifest lists what was appended.
    pub fn listed(payload: &Payload) -> Value {
        match payload {
            Payload::Admission(admission) => json!({
                "kind": "admission",
                "command_id": admission.command_id,
                "policy": admission.policy.as_str(),
            }),
            Payload::ScheduleEnablement(enablement) => json!({
                "kind": "schedule_enablement",
                "schedule_id": enablement.schedule_id,
                "enabled": enablement.enabled,
            }),
            other => json!({"kind": other.kind().as_str()}),
        }
    }
}

use helpers::*;

#[test]
fn prior_approvals_are_the_manifests() {
    let manifest = Manifest::load("policy", "prior-approvals").unwrap();
    check_cases(&manifest, |case| {
        let world = world(&manifest, case.input().ok_or("no input")?)?;
        let got = serde_json::to_value(prior_of(&world)?).map_err(|e| e.to_string())?;
        let want = &case.expected().ok_or("no expected")?["prior_approval"];
        (got == *want)
            .then_some(())
            .ok_or_else(|| format!("offered {got}, expected {want}"))
    })
    .unwrap();
}

#[test]
fn readmissions_are_the_manifests() {
    let manifest = Manifest::load("policy", "readmissions").unwrap();
    check_cases(&manifest, |case| {
        let world = world(&manifest, case.input().ok_or("no input")?)?;
        let expected = case.expected().ok_or("no expected")?;
        let got = match step_of(&world)? {
            Ok(payloads) => json!({
                "accepted": true,
                "code": null,
                "reason": null,
                "command_id": null,
                "field": null,
                "appended": payloads.iter().map(listed).collect::<Vec<_>>(),
            }),
            Err(refusal) => json!({
                "accepted": false,
                "code": refusal.code,
                "reason": refusal.details.get("reason"),
                "command_id": refusal.details.get("command_id"),
                "field": refusal.field,
                "appended": [],
            }),
        };
        (got == *expected)
            .then_some(())
            .ok_or_else(|| format!("reached {got}, expected {expected}"))
    })
    .unwrap();
}

/// The same rules over a real store and the real socket: a library approved, a lockdown, a
/// recovery, and the offer and the step as the app and the other principals meet them. These
/// worlds rely on the debug build's root registration and built-in principal.
#[cfg(test)]
#[cfg(debug_assertions)]
mod over_the_socket {
    use super::support::{
        Client, Temp, answering, appended_and_consumed, base_command, exact_word, file_schedules,
        start_runtime, variant,
    };
    use overcoil_store::keys::KeyItem;
    use overcoil_store::policy::Policy;
    use serde_json::{Value, json};

    const A: &str = "4b3a2c1d-0e9f-4a8b-9c7d-6e5f4a3b2c1d";
    const B: &str = "4b3a2c1d-0e9f-4a8b-9c7d-6e5f4a3b2cff";
    const C: &str = "4b3a2c1d-0e9f-4a8b-9c7d-6e5f4a3b2cee";
    const ARGV: &str = "[\"/usr/bin/printf\", \"%s\", {\"param\": \"word\"}]";

    /// Three approved commands: the base command under `allow_scoped` for the word `hello`, and
    /// two under `confirm`.
    fn approved() -> Temp {
        let temp = Temp::new();
        let a = temp.write_command("base", &base_command());
        let b = temp.write_command("other", &variant("2cff", "other-command", ARGV));
        let c = temp.write_command("third", &variant("2cee", "third-command", ARGV));
        let mut store = temp.open_store();
        temp.register_root(&mut store);
        temp.admit(
            &mut store,
            "base.md",
            &a,
            Policy::AllowScoped,
            Some(exact_word("hello")),
        );
        temp.admit(&mut store, "other.md", &b, Policy::Confirm, None);
        temp.admit(&mut store, "third.md", &c, Policy::Confirm, None);
        temp
    }

    async fn connect_app(running: &overcoil_runtime::serve::Running) -> Client {
        let mut app = Client::connect(&running.approval_socket()).await;
        assert!(app.hello().await.ok);
        app
    }

    async fn local(temp: &Temp, running: &overcoil_runtime::serve::Running) -> Client {
        let mut client = Client::connect(&running.protocol_socket()).await;
        let authenticated = client.authenticate(&temp.credential()).await;
        assert!(authenticated.ok, "{:?}", authenticated.error);
        client
    }

    /// The base command's daily schedule for the word `hello`, written into its file and turned
    /// on by the person's approval of that version, which records its run setting `automatic`
    /// as `allow_scoped` with an `any_valid` scope, at generation 2.
    async fn enabled_schedule(temp: &Temp) -> String {
        let bytes = std::fs::read(temp.root.join("base.md")).unwrap();
        let entries = json!([{
            "timing": {"kind": "daily", "times": ["09:00"], "time_zone": "UTC"},
            "inputs": {"word": "hello"},
        }]);
        std::fs::write(
            temp.root.join("base.md"),
            file_schedules::with_schedule(&bytes, &entries),
        )
        .unwrap();
        let running = start_runtime(temp).await;
        let mut app = connect_app(&running).await;
        let decision = file_schedules::present_decision(&mut app, A).await;
        let admitted = app.admit(json!({"decision": decision})).await;
        assert!(admitted.ok, "{:?}", admitted.error);
        let mut ids = file_schedules::in_file_order(temp, A);
        assert_eq!(ids.len(), 1, "{ids:?}");
        running.stop().await;
        ids.remove(0)
    }

    /// Waits within the bound until the scheduler's evaluation in lockdown has paused the
    /// schedule with cause `lockdown`, so a test recovers from a known state.
    async fn paused_by_the_lockdown(temp: &Temp, schedule: &str) {
        let db = temp.support.join("store").join("overcoil.db");
        tokio::time::timeout(super::support::BOUND, async {
            loop {
                let paused = rusqlite::Connection::open(&db)
                    .and_then(|conn| {
                        conn.query_row(
                            "SELECT pause_reason FROM schedules WHERE schedule_id = ?1",
                            [schedule],
                            |row| row.get::<_, Option<String>>(0),
                        )
                    })
                    .ok()
                    .flatten();
                if paused.as_deref() == Some("lockdown") {
                    return;
                }
                tokio::time::sleep(std::time::Duration::from_millis(20)).await;
            }
        })
        .await
        .unwrap_or_else(|_| panic!("the lockdown never paused {schedule}"));
    }

    /// Puts the store into lockdown with its head one record ahead, as a store restored from an
    /// earlier copy leaves it.
    fn head_ahead(temp: &Temp) {
        let head: Value = serde_json::from_slice(&temp.keys.get(KeyItem::Head).unwrap()).unwrap();
        let ahead = json!({"hash": "ab".repeat(32), "policy_record": 1,
            "seq": head["seq"].as_u64().unwrap() + 1});
        temp.keys.set(KeyItem::Head, ahead.to_string().as_bytes());
    }

    /// The person's recovery with `resolution`, with presence.
    async fn recover(app: &mut Client, resolution: &str) {
        let issued = app
            .call(
                "decision.challenge",
                json!({"recover": {"resolution": resolution}}),
                None,
            )
            .await;
        let presence = answering(&issued.result.unwrap()["challenge"]);
        let recovered = app
            .call(
                "decision.recover",
                json!({"decision": {"resolution": resolution}, "presence": presence}),
                None,
            )
            .await;
        assert!(recovered.ok, "{:?}", recovered.error);
    }

    /// Every listed command's prior approval as one principal reads it, by command ID: the
    /// member's value, or null where it is absent.
    async fn offers(client: &mut Client) -> Value {
        let listed = client.call("command.list", json!({}), None).await;
        let items = listed.result.unwrap()["items"].clone();
        let mut offers = serde_json::Map::new();
        for item in items.as_array().unwrap() {
            let id = item["id"].as_str().unwrap().to_owned();
            offers.insert(
                id,
                item.get("prior_approval").cloned().unwrap_or(Value::Null),
            );
        }
        Value::Object(offers)
    }

    async fn show(client: &mut Client, command: &str) -> Value {
        Value::Object(
            client
                .call("command.show", json!({"command": command}), None)
                .await
                .result
                .unwrap(),
        )
    }

    /// The decision that repeats a command's prior approval, as the app builds it from the
    /// command object.
    async fn repeating(app: &mut Client, command: &str) -> Value {
        let shown = show(app, command).await;
        let prior = &shown["prior_approval"];
        assert!(prior.is_object(), "{command} carries a prior approval");
        json!({
            "command_id": command,
            "executable_digest": shown["executable_digest"],
            "schema_digest": shown["schema_digest"],
            "policy": prior["policy"],
            "scope": prior["scope"],
            "target": prior["target"],
            "profiles": prior["profiles"],
            "secret_grants": prior["secret_grants"],
        })
    }

    /// A plain `confirm` decision for a command's current file.
    async fn confirming(app: &mut Client, command: &str) -> Value {
        let shown = show(app, command).await;
        json!({
            "command_id": command,
            "executable_digest": shown["executable_digest"],
            "schema_digest": shown["schema_digest"],
            "policy": "confirm", "scope": null, "target": null,
            "profiles": [], "secret_grants": [],
        })
    }

    /// The admissions and enablements of the current chain, by kind and subject, in order.
    fn appended_since_recovery(temp: &Temp) -> Vec<(String, String)> {
        let conn =
            rusqlite::Connection::open(temp.support.join("store").join("overcoil.db")).unwrap();
        let mut statement = conn
            .prepare(
                "SELECT kind, coalesce(json_extract(record_json, '$.payload.schedule_id'),
                                       json_extract(record_json, '$.payload.command_id'), '')
                 FROM policy_records
                 WHERE chain_id = (SELECT max(chain_id) FROM policy_chains)
                   AND kind IN ('admission', 'schedule_enablement')
                 ORDER BY seq",
            )
            .unwrap();
        statement
            .query_map([], |row| Ok((row.get(0)?, row.get(1)?)))
            .unwrap()
            .map(Result::unwrap)
            .collect()
    }

    fn refusal(response: overcoil_protocol::envelope::Response) -> (String, Value, Option<String>) {
        let error = response.error.expect("a refusal");
        (error.code, Value::Object(error.details), error.field)
    }

    #[tokio::test]
    async fn after_a_retrust_the_app_alone_is_offered_the_unchanged_commands() {
        let temp = approved();
        let schedule = enabled_schedule(&temp).await;
        head_ahead(&temp);
        let running = start_runtime(&temp).await;
        let mut app = connect_app(&running).await;
        // In lockdown nothing is offered: the chain names nothing.
        assert!(show(&mut app, A).await.get("prior_approval").is_none());
        recover(&mut app, "retrust").await;

        // Every command's file is the one approved, so each is offered with what the replaced
        // chain recorded. None reconnects a schedule: the base command's is its file's, which the
        // approval carries over.
        let offered = offers(&mut app).await;
        assert_eq!(offered[A]["generation"], 2);
        assert_eq!(offered[A]["policy"], "allow_scoped");
        assert_eq!(offered[A]["scope"], json!({"kind": "any_valid"}));
        assert!(
            offered[A].get("reconnect_schedules").is_none(),
            "{}",
            offered[A]
        );
        assert_eq!(offered[B]["policy"], "confirm");
        assert_eq!(offered[B]["scope"], Value::Null);
        assert!(
            offered[B].get("reconnect_schedules").is_none(),
            "{}",
            offered[B]
        );
        assert!(offered[C].is_object());
        let shown = app
            .call("schedule.show", json!({"schedule_id": schedule}), None)
            .await
            .result
            .unwrap();
        assert_eq!(
            (&shown["schedule"]["state"], &shown["schedule"]["cause"]),
            (&json!("needs_review"), &json!("chain_replaced")),
            "no approval of its version is in the new chain"
        );

        // An offer grants nothing: the review state and the policy in force come from the new
        // chain alone, and a run is refused until the person approves again.
        let shown = show(&mut app, A).await;
        assert_eq!(shown["review_state"], "proposed");
        assert_eq!(shown["effective_policy"], Value::Null);
        let refused = app
            .call(
                "run.request",
                json!({"command": A, "inputs": {"word": "hello"}, "expected_schema_digest": null}),
                Some("before-reapproval"),
            )
            .await;
        assert_eq!(refusal(refused).0, "not_approved");

        // A client on the protocol endpoint never reads it, from the list or the command.
        let mut cli = local(&temp, &running).await;
        let theirs = offers(&mut cli).await;
        assert!(
            theirs.as_object().unwrap().values().all(Value::is_null),
            "{theirs}"
        );
        assert!(show(&mut cli, A).await.get("prior_approval").is_none());
        running.stop().await;
    }

    #[tokio::test]
    async fn one_assertion_reapproves_the_commands_the_person_saw_and_nothing_else() {
        let temp = approved();
        let schedule = enabled_schedule(&temp).await;
        head_ahead(&temp);
        let running = start_runtime(&temp).await;
        let mut app = connect_app(&running).await;
        paused_by_the_lockdown(&temp, &schedule).await;
        recover(&mut app, "retrust").await;
        let a = repeating(&mut app, A).await;
        let b = repeating(&mut app, B).await;
        let c = repeating(&mut app, C).await;
        let before = appended_and_consumed(&temp);

        // No step reconnects a schedule: naming one is refused, at the challenge and the
        // admission alike, and appends nothing.
        let mut reconnecting = a.clone();
        reconnecting["reconnect_schedules"] = json!([schedule]);
        for (op, params) in [
            (
                "decision.challenge",
                json!({"decision": reconnecting, "readmit": [b]}),
            ),
            (
                "decision.admit",
                json!({"decision": reconnecting, "readmit": [b], "presence": null}),
            ),
        ] {
            let (code, _, field) = refusal(app.call(op, params, None).await);
            assert_eq!(
                (code.as_str(), field.as_deref()),
                (
                    "invalid_params",
                    Some("/params/decision/reconnect_schedules")
                ),
                "{op}"
            );
        }

        // The challenge binds the whole step: each command's admission.
        let issued = app
            .call(
                "decision.challenge",
                json!({"decision": a, "readmit": [b]}),
                None,
            )
            .await;
        assert!(issued.ok, "{:?}", issued.error);
        let issued = issued.result.unwrap();
        assert_eq!(issued["payload"]["command_id"], A);
        assert_eq!(issued["payload"]["generation"], 1);
        assert!(issued.get("reconnections").is_none());
        assert_eq!(issued["readmissions"][0]["payload"]["command_id"], B);
        assert!(issued["readmissions"][0].get("reconnections").is_none());
        let presence = answering(&issued["challenge"]);
        let step = |presence: Value| json!({"decision": a, "readmit": [b], "presence": presence});

        // Presence is always required for the step, though B's confirm alone wouldn't need it.
        let (code, details, _) = refusal(app.call("decision.admit", step(Value::Null), None).await);
        assert_eq!(
            (code.as_str(), &details["reason"]),
            ("presence_required", &json!("missing"))
        );
        // An assertion for one step carries no other: B before A, or A, B and C. (A alone is
        // an ordinary approval, which records A's run setting rather than its prior approval.)
        let reordered = app
            .call(
                "decision.challenge",
                json!({"decision": b, "readmit": [a]}),
                None,
            )
            .await
            .result
            .unwrap();
        for (readmit, assertion) in [
            (json!([b]), answering(&reordered["challenge"])),
            (json!([b, c]), presence.clone()),
        ] {
            let (code, details, _) = refusal(
                app.call(
                    "decision.admit",
                    json!({"decision": a, "readmit": readmit, "presence": assertion}),
                    None,
                )
                .await,
            );
            assert_eq!(
                (code.as_str(), &details["reason"]),
                ("presence_required", &json!("decision_mismatch"))
            );
        }
        // The protocol endpoint has no path to it, with or without the person's assertion.
        let mut cli = local(&temp, &running).await;
        let refused = cli
            .call("decision.admit", step(presence.clone()), None)
            .await;
        assert_eq!(refusal(refused).0, "approval_channel_required");
        let refused = cli
            .call(
                "decision.challenge",
                json!({"decision": a, "readmit": [b]}),
                None,
            )
            .await;
        assert_eq!(refusal(refused).0, "approval_channel_required");
        assert_eq!(appended_and_consumed(&temp), before, "no refusal appends");

        // With the person's assertion, each command is its own admission at generation 1 of
        // the new chain, in one step, and the base command's approval turns its file's schedule
        // on again.
        let admitted = app.call("decision.admit", step(presence), None).await;
        assert!(admitted.ok, "{:?}", admitted.error);
        let admitted = admitted.result.unwrap();
        assert_eq!(admitted["generation"], 1);
        assert_eq!(admitted["readmitted"][0]["command_id"], B);
        assert_eq!(admitted["readmitted"][0]["generation"], 1);
        assert_eq!(
            admitted["decision_fingerprint"],
            issued["challenge"]["decision_fingerprint"]
        );
        assert_eq!(
            appended_since_recovery(&temp),
            [
                ("admission".to_owned(), A.to_owned()),
                ("admission".to_owned(), B.to_owned()),
            ]
        );
        assert_eq!(
            appended_and_consumed(&temp),
            (before.0 + 2, before.1 + 1),
            "two records and one challenge for the whole step"
        );

        // Both are approved and no longer offered; C, which the person left out, still is.
        let offered = offers(&mut app).await;
        assert_eq!(offered[A], Value::Null);
        assert_eq!(offered[B], Value::Null);
        assert!(offered[C].is_object());
        for command in [A, B] {
            assert_eq!(show(&mut app, command).await["review_state"], "approved");
        }
        let shown = app
            .call("schedule.show", json!({"schedule_id": schedule}), None)
            .await
            .result
            .unwrap();
        // The lockdown paused the schedule, and the approval leaves a pause as it is: the person
        // resumes it, against the new generation, with no presence.
        assert_eq!(
            (&shown["schedule"]["state"], &shown["schedule"]["cause"]),
            (&json!("paused"), &json!("lockdown"))
        );
        assert_eq!(shown["admission_generation"], 1);
        let resumed = app
            .call(
                "decision.schedule",
                json!({"schedule_id": schedule, "decision": {"kind": "resume", "generation": 1},
                       "presence": null}),
                None,
            )
            .await;
        assert!(resumed.ok, "{:?}", resumed.error);
        let shown = app
            .call("schedule.show", json!({"schedule_id": schedule}), None)
            .await
            .result
            .unwrap();
        assert_eq!(shown["schedule"]["state"], "enabled");
        running.stop().await;
    }

    /// Appends a `setting_change` of `approval.offer_unchanged_after_recovery` at the top level,
    /// as the runtime records a stricter line on a read (`false`) or the person's approval of a
    /// looser one (`true`).
    fn offering(temp: &Temp, previous: bool, value: bool) {
        let mut store = temp.open_store();
        store
            .append(
                overcoil_store::policy::Payload::SettingChange(
                    overcoil_store::policy::SettingChange {
                        generation: None,
                        key: "approval.offer_unchanged_after_recovery".to_owned(),
                        page_id: None,
                        previous: json!(previous),
                        read: 1,
                        scope: overcoil_protocol::decisions::SettingScope::Global,
                        value: json!(value),
                    },
                ),
                super::support::NOW_MS,
            )
            .unwrap();
    }

    /// `approval.offer_unchanged_after_recovery` false in force, which a re-trust carries over,
    /// offers no unchanged command, so a step of several is refused and each is approved again on
    /// its own; the value approved back to true offers them again.
    #[tokio::test]
    async fn the_approval_settings_can_withhold_the_offer_after_a_retrust() {
        let temp = approved();
        offering(&temp, true, false);
        head_ahead(&temp);
        let running = start_runtime(&temp).await;
        let mut app = connect_app(&running).await;
        recover(&mut app, "retrust").await;
        let offered = offers(&mut app).await;
        assert!(
            offered.as_object().unwrap().values().all(Value::is_null),
            "{offered}"
        );
        let a = confirming(&mut app, A).await;
        let b = confirming(&mut app, B).await;
        let (code, details, _) = refusal(
            app.call(
                "decision.challenge",
                json!({"decision": a, "readmit": [b]}),
                None,
            )
            .await,
        );
        assert_eq!(
            (code.as_str(), &details["reason"]),
            ("readmission_refused", &json!("no_prior_approval"))
        );
        running.stop().await;

        offering(&temp, false, true);
        let running = start_runtime(&temp).await;
        let mut app = connect_app(&running).await;
        let offered = offers(&mut app).await;
        assert!(
            offered[A].is_object() && offered[B].is_object(),
            "{offered}"
        );
        running.stop().await;
    }

    #[tokio::test]
    async fn a_step_that_differs_from_what_was_approved_is_refused_whole() {
        let temp = approved();
        head_ahead(&temp);
        let running = start_runtime(&temp).await;
        let mut app = connect_app(&running).await;
        recover(&mut app, "retrust").await;
        let a = repeating(&mut app, A).await;
        let b = repeating(&mut app, B).await;
        let before = appended_and_consumed(&temp);
        let mut wider = a.clone();
        wider["scope"] = json!({"kind": "any_valid"});
        let mut stricter = b.clone();
        stricter["policy"] = json!("confirm_target");
        stricter["target"] = json!({"kind": "inputs", "params": ["word"]});
        let mut granting = b.clone();
        granting["secret_grants"] = json!([{"slot": "fake_slot", "variable": "FAKE_TOKEN"}]);
        let mut overriding = b.clone();
        overriding["examples_override"] = json!(true);
        let cases = [
            (wider, b.clone(), "readmission_refused", Some(A), None),
            (a.clone(), stricter, "readmission_refused", Some(B), None),
            (a.clone(), granting, "readmission_refused", Some(B), None),
            (
                a.clone(),
                overriding,
                "invalid_params",
                None,
                Some("/params/readmit/0/examples_override"),
            ),
            (
                a.clone(),
                a.clone(),
                "invalid_params",
                None,
                Some("/params/readmit/0"),
            ),
        ];
        for (decision, further, code, command, field) in cases {
            for op in ["decision.challenge", "decision.admit"] {
                let params = match op {
                    "decision.admit" => {
                        json!({"decision": decision, "readmit": [further], "presence": null})
                    }
                    _ => json!({"decision": decision, "readmit": [further]}),
                };
                let (got, details, at) = refusal(app.call(op, params, None).await);
                assert_eq!(got, code, "{op}: {details}");
                assert_eq!(details["command_id"].as_str(), command, "{op}");
                assert_eq!(at.as_deref(), field, "{op}");
                if code == "readmission_refused" {
                    assert_eq!(details["reason"], "differs_from_prior_approval");
                }
            }
        }
        assert_eq!(appended_and_consumed(&temp), before);
        running.stop().await;
    }

    #[tokio::test]
    async fn a_tampered_record_or_a_changed_byte_takes_that_command_out_of_the_offer() {
        let temp = approved();
        // The third command's admission is edited behind the store's back.
        let conn =
            rusqlite::Connection::open(temp.support.join("store").join("overcoil.db")).unwrap();
        let changed = conn
            .execute(
                "UPDATE policy_records SET record_json =
                   json_set(record_json, '$.payload.policy', 'allow_scoped')
                 WHERE json_extract(record_json, '$.payload.command_id') = ?1",
                [C],
            )
            .unwrap();
        assert_eq!(changed, 1);
        drop(conn);
        let running = start_runtime(&temp).await;
        let mut app = connect_app(&running).await;
        recover(&mut app, "retrust").await;
        let offered = offers(&mut app).await;
        assert!(offered[A].is_object() && offered[B].is_object());
        assert_eq!(offered[C], Value::Null, "no fallback to anything");
        // Naming it in a step is refused, with nothing appended.
        let a = repeating(&mut app, A).await;
        let c = confirming(&mut app, C).await;
        let before = appended_and_consumed(&temp);
        let (code, details, _) = refusal(
            app.call(
                "decision.challenge",
                json!({"decision": a, "readmit": [c]}),
                None,
            )
            .await,
        );
        assert_eq!(code, "readmission_refused");
        assert_eq!(details["reason"], "no_prior_approval");
        assert_eq!(details["command_id"], C);
        assert_eq!(appended_and_consumed(&temp), before);
        running.stop().await;

        // One byte of the second command's file changes: it is no longer the file approved.
        let path = temp.root.join("other.md");
        let text = std::fs::read_to_string(&path).unwrap();
        std::fs::write(&path, text.replacen("%s", "%s.", 1)).unwrap();
        let running = start_runtime(&temp).await;
        let mut app = connect_app(&running).await;
        let offered = offers(&mut app).await;
        assert!(offered[A].is_object());
        assert_eq!(offered[B], Value::Null);
        running.stop().await;
    }

    /// `spec/policy/decisions.md`, `decision.admit`, the buttons: a re-approval repeats its
    /// prior approval only while the file lists no button that approval didn't record. The
    /// button is outside the digests, so the command is still offered, and the step that names
    /// it is refused.
    #[tokio::test]
    async fn a_file_that_gained_a_button_is_not_reapproved_with_the_others() {
        let temp = approved();
        head_ahead(&temp);
        let pressed = String::from_utf8(variant("2cff", "other-command", ARGV))
            .unwrap()
            .replace(
                "timeout_seconds: 10\n",
                "timeout_seconds: 10\nbuttons: [raycast]\n",
            );
        temp.write_command("other", pressed.as_bytes());
        let running = start_runtime(&temp).await;
        let mut app = connect_app(&running).await;
        recover(&mut app, "retrust").await;
        let a = repeating(&mut app, A).await;
        let b = repeating(&mut app, B).await;
        let c = repeating(&mut app, C).await;
        let before = appended_and_consumed(&temp);
        for step in [
            json!({"decision": a, "readmit": [b]}),
            json!({"decision": b, "readmit": [c]}),
        ] {
            let (code, details, _) = refusal(app.call("decision.challenge", step, None).await);
            assert_eq!(code, "readmission_refused");
            assert_eq!(details["reason"], "differs_from_prior_approval");
            assert_eq!(details["command_id"], B);
        }
        assert_eq!(appended_and_consumed(&temp), before, "no refusal appends");
        let together = app
            .call(
                "decision.challenge",
                json!({"decision": a, "readmit": [c]}),
                None,
            )
            .await;
        assert!(together.ok, "{:?}", together.error);
        running.stop().await;
    }

    #[tokio::test]
    async fn nothing_is_offered_after_a_reset_or_under_a_new_key() {
        let temp = approved();
        head_ahead(&temp);
        let running = start_runtime(&temp).await;
        let mut app = connect_app(&running).await;
        recover(&mut app, "reset").await;
        running.stop().await;
        // The next start registers the root again, so the commands are listed, unapproved.
        let running = start_runtime(&temp).await;
        let mut app = connect_app(&running).await;
        let offered = offers(&mut app).await;
        assert_eq!(offered.as_object().unwrap().len(), 3);
        assert!(offered.as_object().unwrap().values().all(Value::is_null));
        running.stop().await;

        let temp = approved();
        temp.keys.remove(KeyItem::Key);
        let running = start_runtime(&temp).await;
        let mut app = connect_app(&running).await;
        recover(&mut app, "retrust").await;
        let offered = offers(&mut app).await;
        assert_eq!(offered.as_object().unwrap().len(), 3);
        assert!(offered.as_object().unwrap().values().all(Value::is_null));
        // A step naming them is refused, with nothing appended.
        let b = confirming(&mut app, B).await;
        let c = confirming(&mut app, C).await;
        let before = appended_and_consumed(&temp);
        let (code, details, _) = refusal(
            app.call(
                "decision.admit",
                json!({"decision": b, "readmit": [c], "presence": null}),
                None,
            )
            .await,
        );
        assert_eq!(code, "readmission_refused");
        assert_eq!(details["command_id"], B);
        assert_eq!(appended_and_consumed(&temp), before);
        running.stop().await;
    }
}
