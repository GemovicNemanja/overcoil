//! The gates and run policies at the dispatch boundary, against real worlds: a command file in a
//! root, the chain's records in a store, and the profile rows beside them. Each case of
//! `spec/policy/fixtures/gate-cases.json` and `policy-cases.json` builds its world from the
//! manifest's base with the case's edits, then evaluates the boundary the way the dispatch
//! transaction does: every gate through `gates::evaluate`, the invocation gate's confirmation
//! half through `gates::confirmation`, then `gates::boundary` and `gates::full_disk_access`,
//! with a Full Disk Access check that did not find the grant.
//!
//! A world in lockdown is built by deleting the chain key from the in-memory keychain and
//! verifying the chain again, which is what a store observes when the key is gone.
//!
//! Named here and not asserted, with the reason:
//! - `caller-runs-inside-another-run`: nesting is a fact of the requesting session, refused by
//!   `run.request` before any run record exists (`tests/it/serve.rs`), not a fact a dispatch reads.

#![cfg(debug_assertions)]

use crate::support;

use std::collections::BTreeMap;

use overcoil_catalogue::{Entry, Root, scan};
use overcoil_engine::bind::{Bound, BoundInput, Value as InputValue};
use overcoil_engine::environment::LoginUser;
use overcoil_engine::profile::Profile;
use overcoil_fixtures::{Manifest, check_cases, set_pointer};
use overcoil_protocol::envelope::ProtocolError;
use overcoil_protocol::ops::{Capability, ClientKind, FullDiskAccess, Source};
use overcoil_runtime::confirmations::{self, Standing};
use overcoil_runtime::gates::{self, Facts};
use overcoil_runtime::profiles::definition_digest;
use overcoil_store::chain::ProfileWrite;
use overcoil_store::flows::StoppedBy;
use overcoil_store::invocation::{ConfirmationState, Scope};
use overcoil_store::keys::KeyItem;
use overcoil_store::open::Store;
use overcoil_store::policy::{
    Admission, ClientEnrollment, CommandDisable, Payload, Policy, ProfileDefinition, ProfileUse,
    Revocation, RevocationSubject, RootRegistration, RunPolicyRecord, ScheduleEnablement,
    SecretGrant, Target,
};
use overcoil_store::runs::{ConfirmationRow, ExpireDecision};
use serde_json::Value;
use support::{NOW_MS, Temp, base_command};

#[cfg(test)]
mod helpers {
    use super::*;

    pub const PRINCIPAL: &str = "prn_01j8x3n1b3c5d7e9f1g3h5j7k9";
    pub const RUN: &str = "run_01j8x3n1b3c5d7e9f1g3h5j7k9";
    pub const SCHEDULE: &str = "sch_01j8x3n1b3c5d7e9f1g3h5j7k9";
    pub const PROFILE: &str = "local-bin";

    /// The base command listing one profile, as the worlds' admission names it.
    pub fn command() -> String {
        String::from_utf8(base_command())
            .unwrap()
            .replace("risk: low\n", "risk: confirm\n")
            .replace(
                "timeout_seconds: 10\n",
                &format!("timeout_seconds: 10\nprofiles:\n  - {PROFILE}\n"),
            )
    }

    /// Another executable content under the same identity: what a superseded generation named.
    pub fn earlier_command() -> String {
        command().replace("\"%s\"", "\"%s\\n\"")
    }

    pub fn profile(revision: u64) -> Profile {
        let mut profile = Profile::empty();
        profile.path_prepend = vec![format!("/opt/local-bin/{revision}")];
        profile
    }

    pub fn store_profile(store: &mut Store, revision: u64) {
        let content = profile(revision);
        store
            .append_decision(
                vec![Payload::ProfileDefinition(ProfileDefinition {
                    definition_digest: definition_digest(&content),
                    name: PROFILE.to_owned(),
                    revision,
                })],
                &[ProfileWrite {
                    name: PROFILE.to_owned(),
                    revision,
                    preset: None,
                    definition_json: serde_json::to_string(&content).unwrap(),
                }],
                None,
                NOW_MS,
            )
            .unwrap();
    }

    pub fn append(store: &mut Store, payload: Payload) {
        store.append(payload, NOW_MS).unwrap();
    }

    pub fn register_root(temp: &Temp, store: &mut Store) {
        append(
            store,
            Payload::RootRegistration(RootRegistration {
                name: "fixtures".to_owned(),
                path: temp.root.to_string_lossy().into_owned(),
                root_id: temp.root_id.clone(),
            }),
        );
    }

    pub fn enroll(store: &mut Store, capabilities: Vec<Capability>) {
        append(
            store,
            Payload::ClientEnrollment(ClientEnrollment {
                capabilities,
                client_kind: ClientKind::Cli,
                enrollment_id: "enr_01j8x3n1b3c5d7e9f1g3h5j7k9".to_owned(),
                name: "local".to_owned(),
                principal_id: PRINCIPAL.to_owned(),
                writable_roots: Vec::new(),
            }),
        );
    }

    /// An admission of `text` at `generation`, naming the profile at revision 1.
    pub fn admission(temp: &Temp, text: &str, generation: u64, policy: Policy) -> Admission {
        let command = overcoil_format::parse(text.as_bytes()).command.unwrap();
        Admission {
            buttons: None,
            command_id: command.frontmatter.id.clone(),
            executable_digest: overcoil_format::executable_digest(&command),
            full_file_revision: overcoil_format::full_file_revision(text.as_bytes()),
            generation,
            policy,
            profiles: vec![ProfileUse {
                name: PROFILE.to_owned(),
                revision: 1,
            }],
            root: temp.root_id.clone(),
            schema_digest: overcoil_format::schema_digest(&command),
            scope: (policy == Policy::AllowScoped).then_some(Scope::AnyValid),
            secret_grants: Vec::new(),
            source: Source {
                root: "fixtures".to_owned(),
                path: "base.md".to_owned(),
            },
            target: None,
            examples: None,
            flow: None,
        }
    }

    pub fn command_id() -> String {
        overcoil_format::parse(command().as_bytes())
            .command
            .unwrap()
            .frontmatter
            .id
    }

    pub fn entry(temp: &Temp, path: &str, text: &str) -> Entry {
        scan::classify(
            Root {
                root_id: temp.root_id.clone(),
                name: "fixtures".to_owned(),
                path: temp.root.clone(),
            },
            path.to_owned(),
            temp.root.join(path),
            text.as_bytes().to_vec(),
            None,
        )
    }

    pub fn bound() -> Bound {
        let mut bound = Bound::new();
        bound.insert(
            "word".to_owned(),
            BoundInput {
                value: InputValue::Text("hello".to_owned()),
                sensitive: false,
                defaulted: true,
            },
        );
        bound
    }

    /// The outcome the boundary reaches: `dispatch`, `reject` or `cancel`, the gate that decided
    /// (from the registry, by the refusal's code) and the code a rejection records.
    #[derive(Debug, PartialEq, Eq)]
    pub struct Outcome {
        pub outcome: &'static str,
        pub gate: Option<String>,
        pub code: Option<String>,
    }

    pub fn refused(error: &ProtocolError, cancel: bool) -> Outcome {
        Outcome {
            outcome: if cancel { "cancel" } else { "reject" },
            gate: gates::gate_of(&error.code),
            code: (!cancel).then(|| error.code.clone()),
        }
    }

    /// A confirmation as the invocation gate would read it.
    pub struct Presented {
        pub state: String,
        pub fingerprint_matches: bool,
        pub run_matches: bool,
    }

    /// Evaluates the boundary over the world a temp directory and store hold.
    pub fn boundary(
        temp: &Temp,
        store: &Store,
        conflict: &[&Entry],
        confirmation: Option<&Presented>,
    ) -> Outcome {
        boundary_as(temp, store, conflict, confirmation, None)
    }

    /// [`boundary`] for a run the schedule requested when one is named: its caller gate reads
    /// the schedule's enablement, and a refusal there cancels the run.
    pub fn boundary_as(
        temp: &Temp,
        store: &Store,
        conflict: &[&Entry],
        confirmation: Option<&Presented>,
        schedule: Option<&str>,
    ) -> Outcome {
        let records = store.records().unwrap();
        let profiles = store.profiles().unwrap();
        let user = LoginUser {
            home: temp.root.clone(),
            name: "someone".to_owned(),
        };
        let session = BTreeMap::new();
        let bound = bound();
        let facts = Facts {
            entry: conflict[0],
            conflict,
            records: &records,
            integrity: store.integrity(),
            principal_id: PRINCIPAL,
            schedule_id: schedule,
            bound: &bound,
            active_runs: &[],
            queued: 0,
            commitment_key: &[9; 32],
            user: &user,
            bash_dir: None,
            profiles: &profiles,
            session: &session,
            captured_digest: None,
            // Without the grant, so every case shows that a command outside the protected
            // locations runs whether or not Overcoil holds Full Disk Access.
            full_disk_access: FullDiskAccess::Missing,
            queue_limit: gates::QUEUE_LIMIT,
            basis: None,
            proposal: false,
            step: None,
            run_dir: None,
            unapproved: None,
        };
        let prepared = match gates::evaluate(&facts) {
            Ok(prepared) => prepared,
            Err(error) => {
                let cancel = match schedule {
                    Some(_) => gates::gate_of(&error.code).as_deref() == Some("caller"),
                    None => gates::cancels_at_boundary(&error, &records, PRINCIPAL),
                };
                return refused(&error, cancel);
            }
        };
        if !prepared.covered {
            let row = confirmation.map(|presented| ConfirmationRow {
                confirmation_id: "cfm_01j8x3n1b3c5d7e9f1g3h5j7k9".to_owned(),
                run_id: if presented.run_matches {
                    RUN.to_owned()
                } else {
                    "run_01j8x3n1b3c5d7e9f1g3h5j7kz".to_owned()
                },
                fingerprint: if presented.fingerprint_matches {
                    prepared.fingerprint.clone()
                } else {
                    "0".repeat(64)
                },
                policy: "confirm".to_owned(),
                target_json: "null".to_owned(),
                created_at: NOW_MS,
                expires_at: NOW_MS + overcoil_runtime::CONFIRMATION_LIFETIME_MS,
                state: presented.state.clone(),
                answered_at: None,
            });
            if let Err(refusal) =
                gates::confirmation(row.as_ref(), RUN, &prepared.fingerprint, NOW_MS + 1_000)
            {
                return refused(&refusal.error, false);
            }
        }
        if let Err(error) = gates::boundary(&facts, "base-command") {
            return refused(&error, false);
        }
        if let Err(error) = gates::full_disk_access(&prepared) {
            return refused(&error, false);
        }
        Outcome {
            outcome: "dispatch",
            gate: None,
            code: None,
        }
    }

    /// Builds the world a gate case describes and evaluates the boundary over it.
    pub fn gate_world(world: &Value) -> Result<Outcome, String> {
        let temp = Temp::new();
        let mut store = temp.open_store();
        let definition = &world["definition"];
        let admission_world = &world["admission"];
        let caller = &world["caller"];

        // The chain, in the order a person's decisions would have written it.
        register_root(&temp, &mut store);
        store_profile(&mut store, 1);
        let enrolled = caller["enrolled"].as_bool() != Some(false);
        let mut capabilities = vec![Capability::RunsObserveOwn];
        if caller["has_run_capability"].as_bool() != Some(false) {
            capabilities.push(Capability::RunsRequest);
        }
        enroll(&mut store, capabilities);
        if !enrolled {
            append(
                &mut store,
                Payload::Revocation(Revocation {
                    capability: None,
                    command_id: None,
                    generation: None,
                    output_folder_id: None,
                    principal_id: Some(PRINCIPAL.to_owned()),
                    root_id: None,
                    running_flows: None,
                    schedule_id: None,
                    subject: RevocationSubject::ClientEnrollment,
                }),
            );
        }
        let scope_covers = world["invocation"]["scope_covers"].as_bool() == Some(true);
        if !admission_world.is_null() {
            append(
                &mut store,
                Payload::Admission(admission(&temp, &earlier_command(), 1, Policy::Confirm)),
            );
            let policy = if scope_covers {
                Policy::AllowScoped
            } else {
                Policy::Confirm
            };
            append(
                &mut store,
                Payload::Admission(admission(&temp, &command(), 2, policy)),
            );
            if admission_world["revoked"].as_bool() == Some(true) {
                append(
                    &mut store,
                    Payload::Revocation(Revocation {
                        capability: None,
                        command_id: Some(command_id()),
                        generation: Some(2),
                        output_folder_id: None,
                        principal_id: None,
                        root_id: None,
                        running_flows: None,
                        schedule_id: None,
                        subject: RevocationSubject::Admission,
                    }),
                );
            }
            if admission_world["root_current"].as_bool() == Some(false) {
                register_root(&temp, &mut store);
            }
        }
        for now in world["profiles_now"].as_array().ok_or("profiles_now")? {
            let revision = now["revision"].as_u64().ok_or("revision")?;
            if revision > 1 {
                store_profile(&mut store, revision);
            }
        }
        if world["disabled"].as_bool() == Some(true) {
            append(
                &mut store,
                Payload::CommandDisable(CommandDisable {
                    command_id: command_id(),
                    disabled: true,
                }),
            );
        }

        // The file on disk, which the valid-definition and enabled gates read at the boundary.
        let mut text = command();
        if definition["enabled_in_file"].as_bool() == Some(false) {
            text = text.replace(
                "timeout_seconds: 10\n",
                "timeout_seconds: 10\nenabled: false\n",
            );
        }
        if definition["risk"].as_str() == Some("low") {
            text = text.replace("risk: confirm\n", "risk: low\n");
        }
        match definition["executable_digest"].as_str() {
            Some(digest) if digest.starts_with('7') => {
                text = text.replace("\"%s\"", "\"%s%s\"");
            }
            Some(digest) if digest.starts_with('a') => text = earlier_command(),
            _ => {}
        }
        let scanned = entry(&temp, "base.md", &text);
        let twin = entry(&temp, "twin.md", &text);
        let mut conflict = vec![&scanned];
        match definition["state"].as_str().ok_or("state")? {
            "valid" => {
                temp.write_command("base", text.as_bytes());
            }
            "invalid" => {
                temp.write_command(
                    "base",
                    text.replace("name: base-command", "name: ").as_bytes(),
                );
            }
            // Version 2 is one this runtime reads, so a version no runtime reads stands for it.
            "unsupported_version" => {
                temp.write_command(
                    "base",
                    text.replace("overcoil: 1", "overcoil: 3").as_bytes(),
                );
            }
            "missing" => {}
            "identity_conflict" => {
                temp.write_command("base", text.as_bytes());
                temp.write_command("twin", text.as_bytes());
                conflict.push(&twin);
            }
            other => return Err(format!("definition state {other}")),
        }

        let presented = world["invocation"]["confirmation"]
            .as_object()
            .map(|confirmation| Presented {
                state: confirmation["state"]
                    .as_str()
                    .unwrap_or("pending")
                    .to_owned(),
                fingerprint_matches: confirmation["fingerprint_matches"].as_bool() != Some(false),
                run_matches: confirmation["run_matches"].as_bool() != Some(false),
            });
        // A schedule's caller gate reads its enablement record.
        let schedule = (caller["kind"].as_str() == Some("schedule")).then_some(SCHEDULE);
        if schedule.is_some() {
            append(
                &mut store,
                Payload::ScheduleEnablement(ScheduleEnablement {
                    command_id: command_id(),
                    enabled: caller["enabled"].as_bool() == Some(true),
                    generation: Some(caller["generation"].as_u64().ok_or("generation")?),
                    running_flows: None,
                    schedule_id: SCHEDULE.to_owned(),
                }),
            );
        }
        if world["integrity"].as_str() == Some("lockdown") {
            temp.keys.remove(KeyItem::Key);
            store.verify().unwrap();
        }
        Ok(boundary_as(
            &temp,
            &store,
            &conflict,
            presented.as_ref(),
            schedule,
        ))
    }

    /// The base object a case names, with its edits applied, leaving out the edits at `skip`.
    pub fn edited(base: &Value, edits: &[Value], skip: &[&str]) -> Result<Value, String> {
        let mut value = base.clone();
        for edit in edits {
            let pointer = edit["set"].as_str().ok_or("set")?;
            if skip.contains(&pointer) {
                continue;
            }
            set_pointer(&mut value, pointer, edit["value"].clone()).map_err(|e| e.to_string())?;
        }
        Ok(value)
    }
}

use helpers::*;

#[test]
fn gate_cases_reach_the_outcome_the_manifest_gives() {
    let manifest = Manifest::load("policy", "gate-cases").unwrap();
    let not_asserted = ["caller-runs-inside-another-run"];
    let mut skipped = Vec::new();
    check_cases(&manifest, |case| {
        if not_asserted.contains(&case.name.as_str()) {
            skipped.push(case.name.clone());
            return Ok(());
        }
        let world = &case.input().ok_or("no input")?["json"]["world"];
        let base = &manifest.document["worlds"][world["base"].as_str().ok_or("base")?];
        let edits = world["edits"].as_array().ok_or("edits")?;
        let world = edited(base, edits, &[])?;
        let got = gate_world(&world)?;
        let expected = case.expected().ok_or("no expected")?;
        let want = Outcome {
            outcome: match expected["outcome"].as_str() {
                Some("dispatch") => "dispatch",
                Some("reject") => "reject",
                Some("cancel") => "cancel",
                other => return Err(format!("outcome {other:?}")),
            },
            gate: expected["gate"].as_str().map(str::to_owned),
            code: expected["code"].as_str().map(str::to_owned),
        };
        (got == want)
            .then_some(())
            .ok_or_else(|| format!("reached {got:?}, expected {want:?}"))
    })
    .unwrap();
    assert_eq!(skipped, not_asserted, "every case not asserted is named");
}

/// `policy-cases.json`: each proposed change is made the way it reaches a real world — an edit
/// to the file, a run policy record inside the generation, a new profile revision, a secret the
/// file now names, a root registration that supersedes the one in force — and the admission
/// gate decides whether the standing generation still covers it. A change that needs a new
/// generation is refused with `not_approved` until one exists.
#[test]
fn policy_cases_need_a_new_generation_exactly_when_the_manifest_says() {
    let manifest = Manifest::load("policy", "policy-cases").unwrap();
    check_cases(&manifest, |case| {
        let input = &case.input().ok_or("no input")?["json"];
        let admissions = &manifest.document["admissions"];
        let current = &admissions[input["admission"].as_str().ok_or("admission")?];
        let proposed = &input["proposed"];
        let base = &admissions[proposed["base"].as_str().ok_or("base")?];
        let proposed = edited(base, proposed["edits"].as_array().ok_or("edits")?, &[])?;

        let temp = Temp::new();
        let mut store = temp.open_store();
        register_root(&temp, &mut store);
        store_profile(&mut store, 1);
        enroll(&mut store, vec![Capability::RunsRequest]);

        // The standing admission, as the manifest gives it, over the command on disk.
        let policy: Policy =
            serde_json::from_value(current["policy"].clone()).map_err(|e| e.to_string())?;
        let scope: Option<Scope> =
            serde_json::from_value(current["scope"].clone()).map_err(|e| e.to_string())?;
        append(
            &mut store,
            Payload::Admission(admission(&temp, &earlier_command(), 1, Policy::Confirm)),
        );
        let mut standing = admission(&temp, &command(), 2, policy);
        standing.scope = scope;
        append(&mut store, Payload::Admission(standing));

        // The proposed state, reached without a new admission.
        let mut text = command();
        if proposed["executable_digest"] != current["executable_digest"] {
            text = text.replace("\"%s\"", "\"%s%s\"");
        }
        if proposed["full_file_revision"] != current["full_file_revision"] {
            text = text.replace("Prints one word.", "Prints one word, and says so.");
        }
        if proposed["policy"] != current["policy"] || proposed["scope"] != current["scope"] {
            append(
                &mut store,
                Payload::RunPolicy(RunPolicyRecord {
                    command_id: command_id(),
                    generation: 2,
                    policy: serde_json::from_value(proposed["policy"].clone())
                        .map_err(|e| e.to_string())?,
                    scope: serde_json::from_value(proposed["scope"].clone())
                        .map_err(|e| e.to_string())?,
                    target: None,
                }),
            );
        }
        if proposed["profiles"] != current["profiles"] {
            store_profile(&mut store, 2);
        }
        let grants: Vec<SecretGrant> =
            serde_json::from_value(proposed["secret_grants"].clone()).map_err(|e| e.to_string())?;
        for grant in &grants {
            text = text.replace(
                "timeout_seconds: 10\n",
                &format!(
                    "timeout_seconds: 10\nenv:\n  {}:\n    secret: {}\n",
                    grant.variable, grant.slot
                ),
            );
        }
        if proposed["root_current"].as_bool() == Some(false) {
            register_root(&temp, &mut store);
        }
        temp.write_command("base", text.as_bytes());
        let scanned = entry(&temp, "base.md", &text);

        let got = boundary(
            &temp,
            &store,
            &[&scanned],
            Some(&Presented {
                state: "pending".to_owned(),
                fingerprint_matches: true,
                run_matches: true,
            }),
        );
        let expected = case.expected().ok_or("no expected")?;
        let needs_new_generation = expected["needs_new_generation"].as_bool().ok_or("needs")?;
        let want_code = expected["code"].as_str().map(str::to_owned);
        let refused_by_admission =
            got.outcome == "reject" && got.gate.as_deref() == Some("admission");
        if refused_by_admission != needs_new_generation
            || (needs_new_generation && got.code != want_code)
        {
            return Err(format!(
                "reached {got:?}; the manifest says a new generation is {}needed",
                if needs_new_generation { "" } else { "not " }
            ));
        }
        if !needs_new_generation && got.outcome != "dispatch" {
            return Err(format!("a change inside the generation reached {got:?}"));
        }
        Ok(())
    })
    .unwrap();
}

/// A run policy narrows inside its generation: a stricter policy asks for a confirmation where
/// the admission's scope would have covered the run, and a narrower scope covers only what both
/// cover.
#[test]
fn a_run_policy_narrows_what_the_admission_covers() {
    let temp = Temp::new();
    let mut store = temp.open_store();
    register_root(&temp, &mut store);
    store_profile(&mut store, 1);
    enroll(&mut store, vec![Capability::RunsRequest]);
    append(
        &mut store,
        Payload::Admission(admission(&temp, &command(), 1, Policy::AllowScoped)),
    );
    temp.write_command("base", command().as_bytes());
    let scanned = entry(&temp, "base.md", &command());

    // Covered by the admission's scope: no confirmation is needed.
    assert_eq!(
        boundary(&temp, &store, &[&scanned], None).outcome,
        "dispatch"
    );

    // A narrower exact scope that does not match the inputs: the run needs a confirmation.
    let mut other = BTreeMap::new();
    other.insert(
        "word".to_owned(),
        overcoil_store::invocation::BoundValue::Text("other".to_owned()),
    );
    append(
        &mut store,
        Payload::RunPolicy(RunPolicyRecord {
            command_id: command_id(),
            generation: 1,
            policy: Policy::AllowScoped,
            scope: Some(Scope::Exact { inputs: other }),
            target: None,
        }),
    );
    let refused = boundary(&temp, &store, &[&scanned], None);
    assert_eq!(
        (refused.outcome, refused.code.as_deref()),
        ("reject", Some("confirmation_expired"))
    );

    // Moving to confirm asks for a confirmation on every run.
    append(
        &mut store,
        Payload::RunPolicy(RunPolicyRecord {
            command_id: command_id(),
            generation: 1,
            policy: Policy::Confirm,
            scope: None,
            target: None,
        }),
    );
    assert_eq!(
        boundary(&temp, &store, &[&scanned], None).code.as_deref(),
        Some("confirmation_expired")
    );
    let confirmed = boundary(
        &temp,
        &store,
        &[&scanned],
        Some(&Presented {
            state: "pending".to_owned(),
            fingerprint_matches: true,
            run_matches: true,
        }),
    );
    assert_eq!(confirmed.outcome, "dispatch");
}

/// `gates::widens` against every direction a run policy can move from an admission.
#[test]
fn widening_is_any_move_that_covers_more() {
    let temp = Temp::new();
    let base = admission(&temp, &command(), 1, Policy::Confirm);
    let record = |policy: Policy, scope: Option<Scope>| RunPolicyRecord {
        command_id: base.command_id.clone(),
        generation: 1,
        policy,
        scope,
        target: None,
    };
    let exact = |pairs: &[(&str, &str)]| {
        Some(Scope::Exact {
            inputs: pairs
                .iter()
                .map(|(name, value)| {
                    (
                        (*name).to_owned(),
                        overcoil_store::invocation::BoundValue::Text((*value).to_owned()),
                    )
                })
                .collect(),
        })
    };
    let confirm = base.clone();
    assert!(gates::widens(
        &confirm,
        &record(Policy::AllowScoped, Some(Scope::AnyValid))
    ));
    assert!(!gates::widens(&confirm, &record(Policy::Confirm, None)));
    assert!(!gates::widens(
        &confirm,
        &record(Policy::ConfirmTarget, None)
    ));

    let mut any = base.clone();
    any.policy = Policy::AllowScoped;
    any.scope = Some(Scope::AnyValid);
    assert!(!gates::widens(
        &any,
        &record(Policy::AllowScoped, exact(&[("word", "a")]))
    ));
    assert!(!gates::widens(&any, &record(Policy::Confirm, None)));

    let mut pinned = any.clone();
    pinned.scope = exact(&[("word", "a"), ("count", "7")]);
    assert!(gates::widens(
        &pinned,
        &record(Policy::AllowScoped, Some(Scope::AnyValid))
    ));
    assert!(!gates::widens(
        &pinned,
        &record(Policy::AllowScoped, exact(&[("word", "a")]))
    ));
    assert!(gates::widens(
        &pinned,
        &record(Policy::AllowScoped, exact(&[("word", "b")]))
    ));
    assert!(gates::widens(&pinned, &record(Policy::AllowScoped, None)));

    let mut target = base.clone();
    target.policy = Policy::ConfirmTarget;
    target.target = Some(overcoil_store::policy::Target::Label {
        text: "production".to_owned(),
    });
    assert!(gates::widens(&target, &record(Policy::ConfirmTarget, None)));
    assert!(gates::widens(&target, &record(Policy::Confirm, None)));
    let mut kept = record(Policy::ConfirmTarget, None);
    kept.target = target.target.clone();
    assert!(!gates::widens(&target, &kept));
}

/// A root registration that supersedes the one an admission relied on, and a secret the
/// admission does not grant, each refuse the run with `not_approved` until a new admission.
#[test]
fn a_superseded_root_and_an_ungranted_secret_need_a_new_admission() {
    let temp = Temp::new();
    let mut store = temp.open_store();
    register_root(&temp, &mut store);
    store_profile(&mut store, 1);
    enroll(&mut store, vec![Capability::RunsRequest]);
    let secret = command().replace(
        "timeout_seconds: 10\n",
        "timeout_seconds: 10\nenv:\n  SERVICE_TOKEN:\n    secret: fake_service_token\n",
    );
    append(
        &mut store,
        Payload::Admission(admission(&temp, &secret, 1, Policy::AllowScoped)),
    );
    temp.write_command("base", secret.as_bytes());
    let scanned = entry(&temp, "base.md", &secret);
    let refused = boundary(&temp, &store, &[&scanned], None);
    assert_eq!(
        (refused.gate.as_deref(), refused.code.as_deref()),
        (Some("admission"), Some("not_approved")),
        "the admission grants no slot"
    );

    let mut granted = admission(&temp, &secret, 2, Policy::AllowScoped);
    granted.secret_grants = vec![SecretGrant {
        slot: "fake_service_token".to_owned(),
        variable: "SERVICE_TOKEN".to_owned(),
    }];
    append(&mut store, Payload::Admission(granted.clone()));
    assert_eq!(
        boundary(&temp, &store, &[&scanned], None).outcome,
        "dispatch"
    );

    register_root(&temp, &mut store);
    let refused = boundary(&temp, &store, &[&scanned], None);
    assert_eq!(
        refused.code.as_deref(),
        Some("not_approved"),
        "the root was registered again"
    );
    granted.generation = 3;
    append(&mut store, Payload::Admission(granted));
    assert_eq!(
        boundary(&temp, &store, &[&scanned], None).outcome,
        "dispatch"
    );
}

/// Evaluates the gates for `principal` with the digest a request captured, as the dispatch
/// transaction does.
#[cfg(test)]
fn prepare_at_boundary(
    temp: &Temp,
    store: &Store,
    scanned: &Entry,
    principal: &str,
    captured: Option<&str>,
) -> Result<gates::Prepared, Box<ProtocolError>> {
    prepare_with(temp, store, scanned, principal, captured, false)
}

/// [`prepare_at_boundary`] for a run that is, or isn't, a case run of a proposal verification.
#[cfg(test)]
fn prepare_with(
    temp: &Temp,
    store: &Store,
    scanned: &Entry,
    principal: &str,
    captured: Option<&str>,
    proposal: bool,
) -> Result<gates::Prepared, Box<ProtocolError>> {
    let records = store.records().unwrap();
    let profiles = store.profiles().unwrap();
    let user = LoginUser {
        home: temp.root.clone(),
        name: "someone".to_owned(),
    };
    let session = BTreeMap::new();
    let bound = bound();
    gates::evaluate(&Facts {
        entry: scanned,
        conflict: &[scanned],
        records: &records,
        integrity: store.integrity(),
        principal_id: principal,
        schedule_id: None,
        bound: &bound,
        active_runs: &[],
        queued: 0,
        commitment_key: &[9; 32],
        user: &user,
        bash_dir: None,
        profiles: &profiles,
        session: &session,
        captured_digest: captured,
        full_disk_access: FullDiskAccess::Missing,
        queue_limit: gates::QUEUE_LIMIT,
        basis: None,
        proposal,
        step: None,
        run_dir: None,
        unapproved: None,
    })
}

/// `ARCHITECTURE.md` §10.2: source edited after the request either blocks before dispatch or affects
/// only a later run. A behavior edit is refused at the boundary against the digest the request
/// captured; a prose edit changes the fingerprint, so a pending confirmation authorizes nothing,
/// while a scope still decides a run of its own.
#[test]
fn an_edit_after_the_request_blocks_the_dispatch_or_leaves_a_scope_to_decide() {
    for policy in [Policy::Confirm, Policy::AllowScoped] {
        let temp = Temp::new();
        let mut store = temp.open_store();
        register_root(&temp, &mut store);
        store_profile(&mut store, 1);
        enroll(&mut store, vec![Capability::RunsRequest]);
        append(
            &mut store,
            Payload::Admission(admission(&temp, &command(), 1, policy)),
        );
        temp.write_command("base", command().as_bytes());
        let scanned = entry(&temp, "base.md", &command());
        let requested = prepare_at_boundary(&temp, &store, &scanned, PRINCIPAL, None).unwrap();
        let captured = requested.executable_digest.clone();
        let confirmation = ConfirmationRow {
            confirmation_id: "cfm_01j8x3n1b3c5d7e9f1g3h5j7k9".to_owned(),
            run_id: RUN.to_owned(),
            fingerprint: requested.fingerprint.clone(),
            policy: "confirm".to_owned(),
            target_json: "null".to_owned(),
            created_at: NOW_MS,
            expires_at: NOW_MS + overcoil_runtime::CONFIRMATION_LIFETIME_MS,
            state: "pending".to_owned(),
            answered_at: None,
        };

        // Prose only: the gates pass, the fingerprint moves.
        let prose = command().replace("Prints one word.", "Prints one word, edited.");
        temp.write_command("base", prose.as_bytes());
        let at_boundary =
            prepare_at_boundary(&temp, &store, &scanned, PRINCIPAL, Some(&captured)).unwrap();
        assert_ne!(at_boundary.fingerprint, requested.fingerprint);
        match policy {
            Policy::AllowScoped => assert!(at_boundary.covered, "the scope decides its own run"),
            _ => {
                let refusal = gates::confirmation(
                    Some(&confirmation),
                    RUN,
                    &at_boundary.fingerprint,
                    NOW_MS + 1_000,
                )
                .unwrap_err();
                assert_eq!(refusal.error.code, "confirmation_expired");
                assert_eq!(refusal.end.as_str(), "invalidated");
            }
        }

        // Behavior: refused against the captured digest, whatever the policy.
        let behavior = command().replace("timeout_seconds: 10", "timeout_seconds: 11");
        temp.write_command("base", behavior.as_bytes());
        let refused =
            prepare_at_boundary(&temp, &store, &scanned, PRINCIPAL, Some(&captured)).unwrap_err();
        assert_eq!(refused.code, "not_approved");
        assert_eq!(refused.details["reason"], "changed_since_approval");
    }
}

/// `ARCHITECTURE.md` §10.2: one command and input set resolves identically from every surface. Two
/// principals, each with its own enrollment record, preparing the same invocation get the same
/// canonical form and the same fingerprint: the requester stays outside it
/// (`spec/policy/dispatch.md`).
#[test]
fn the_same_invocation_has_one_fingerprint_whoever_asks() {
    let temp = Temp::new();
    let mut store = temp.open_store();
    register_root(&temp, &mut store);
    store_profile(&mut store, 1);
    enroll(&mut store, vec![Capability::RunsRequest]);
    append(
        &mut store,
        Payload::ClientEnrollment(ClientEnrollment {
            capabilities: vec![Capability::RunsRequest],
            client_kind: ClientKind::Mcp,
            enrollment_id: "enr_01j8x3n1b3c5d7e9f1g3h5j7kz".to_owned(),
            name: "agent".to_owned(),
            principal_id: "prn_01j8x3n1b3c5d7e9f1g3h5j7kz".to_owned(),
            writable_roots: Vec::new(),
        }),
    );
    append(
        &mut store,
        Payload::Admission(admission(&temp, &command(), 1, Policy::Confirm)),
    );
    temp.write_command("base", command().as_bytes());
    let scanned = entry(&temp, "base.md", &command());
    let cli = prepare_at_boundary(&temp, &store, &scanned, PRINCIPAL, None).unwrap();
    let mcp = prepare_at_boundary(
        &temp,
        &store,
        &scanned,
        "prn_01j8x3n1b3c5d7e9f1g3h5j7kz",
        None,
    )
    .unwrap();
    assert_eq!(mcp.invocation, cli.invocation);
    assert_eq!(mcp.fingerprint, cli.fingerprint);
    assert_eq!(gates::fingerprint(&mcp.invocation), cli.fingerprint);
}

/// `spec/policy/decisions.md`: a waiting run's confirmation ends at once when a disable record or
/// a withdrawn enrollment makes a gate refuse its invocation. No operation appends either record,
/// so the world is built through the store and the runtime's judgment is asked directly: the
/// disable invalidates the confirmation and rejects the run with `confirmation_expired`, and the
/// withdrawn enrollment cancels the run instead, as at the boundary.
#[test]
fn a_disable_or_a_withdrawn_enrollment_ends_a_waiting_confirmation() {
    let temp = Temp::new();
    let mut store = temp.open_store();
    register_root(&temp, &mut store);
    store_profile(&mut store, 1);
    enroll(&mut store, vec![Capability::RunsRequest]);
    append(
        &mut store,
        Payload::Admission(admission(&temp, &command(), 1, Policy::Confirm)),
    );
    temp.write_command("base", command().as_bytes());
    let scanned = entry(&temp, "base.md", &command());
    let prepared = prepare_at_boundary(&temp, &store, &scanned, PRINCIPAL, None).unwrap();
    let row = ConfirmationRow {
        confirmation_id: "cfm_01j8x3n1b3c5d7e9f1g3h5j7k9".to_owned(),
        run_id: "run_01j8x3n1b3c5d7e9f1g3h5j7k9".to_owned(),
        fingerprint: prepared.fingerprint.clone(),
        policy: "confirm".to_owned(),
        target_json: "null".to_owned(),
        created_at: NOW_MS,
        expires_at: NOW_MS + overcoil_runtime::CONFIRMATION_LIFETIME_MS,
        state: "pending".to_owned(),
        answered_at: None,
    };
    let judged = |store: &Store| {
        let standing = match prepare_at_boundary(&temp, store, &scanned, PRINCIPAL, None) {
            Ok(prepared) => {
                return confirmations::judge(
                    &row,
                    Standing::Prepared(&prepared.fingerprint),
                    NOW_MS,
                );
            }
            Err(error) => Standing::Refused {
                cancels: gates::cancels_at_boundary(&error, &store.records().unwrap(), PRINCIPAL),
            },
        };
        confirmations::judge(&row, standing, NOW_MS)
    };
    assert_eq!(judged(&store), ExpireDecision::Keep);

    append(
        &mut store,
        Payload::CommandDisable(CommandDisable {
            command_id: command_id(),
            disabled: true,
        }),
    );
    let ExpireDecision::End { state, error_json } = judged(&store) else {
        panic!("a disable ends the confirmation");
    };
    assert_eq!(state, ConfirmationState::Invalidated);
    let error: ProtocolError = serde_json::from_str(&error_json).unwrap();
    assert_eq!(error.code, "confirmation_expired");
    assert_eq!(error.details["run_id"], row.run_id.as_str());

    append(
        &mut store,
        Payload::CommandDisable(CommandDisable {
            command_id: command_id(),
            disabled: false,
        }),
    );
    assert_eq!(judged(&store), ExpireDecision::Keep);
    append(
        &mut store,
        Payload::Revocation(Revocation {
            capability: None,
            command_id: None,
            generation: None,
            output_folder_id: None,
            principal_id: Some(PRINCIPAL.to_owned()),
            root_id: None,
            running_flows: None,
            schedule_id: None,
            subject: RevocationSubject::ClientEnrollment,
        }),
    );
    assert_eq!(judged(&store), ExpireDecision::Cancel { stopped_by: None });

    // A step run whose flow stopped is cancelled with the stop, unless its lifetime passed first.
    assert_eq!(
        confirmations::judge(&row, Standing::Stopped(StoppedBy::FlowDeadline), NOW_MS),
        ExpireDecision::Cancel {
            stopped_by: Some(StoppedBy::FlowDeadline)
        }
    );
    assert!(matches!(
        confirmations::judge(
            &row,
            Standing::Stopped(StoppedBy::FlowStopped),
            row.expires_at + 1
        ),
        ExpireDecision::End {
            state: ConfirmationState::Expired,
            ..
        }
    ));
}

/// `spec/policy/gates.md`: the app principal holds no enrollment record, and the caller gate holds
/// for it as if it were enrolled with `runs.request`, both at the boundary and in the forecast.
/// Every other gate still applies to it. Any other principal still needs a current enrollment
/// that grants `runs.request`: without the capability it is refused, and without an enrollment,
/// revoked or never made, the boundary cancels its run.
#[test]
fn the_app_passes_the_caller_gate_and_every_other_principal_still_needs_the_capability() {
    const APP: &str = "prn_00000000000000000000000000";
    let temp = Temp::new();
    let mut store = temp.open_store();
    register_root(&temp, &mut store);
    store_profile(&mut store, 1);
    enroll(&mut store, vec![Capability::CatalogueRead]);
    append(
        &mut store,
        Payload::Admission(admission(&temp, &command(), 1, Policy::Confirm)),
    );
    temp.write_command("base", command().as_bytes());
    let scanned = entry(&temp, "base.md", &command());

    let app = prepare_at_boundary(&temp, &store, &scanned, APP, None).unwrap();
    let principal = prepare_at_boundary(&temp, &store, &scanned, PRINCIPAL, None).unwrap_err();
    assert_eq!(principal.code, "capability_denied");
    assert!(!gates::cancels_at_boundary(
        &principal,
        &store.records().unwrap(),
        PRINCIPAL
    ));
    // The requester stays out of the fingerprint, the app included.
    enroll(&mut store, vec![Capability::RunsRequest]);
    let enrolled = prepare_at_boundary(&temp, &store, &scanned, PRINCIPAL, None).unwrap();
    assert_eq!(app.fingerprint, enrolled.fingerprint);

    // Revoked, the principal's run is cancelled at the boundary; the app's is not affected.
    append(
        &mut store,
        Payload::Revocation(Revocation {
            capability: None,
            command_id: None,
            generation: None,
            output_folder_id: None,
            principal_id: Some(PRINCIPAL.to_owned()),
            root_id: None,
            running_flows: None,
            schedule_id: None,
            subject: RevocationSubject::ClientEnrollment,
        }),
    );
    let revoked = prepare_at_boundary(&temp, &store, &scanned, PRINCIPAL, None).unwrap_err();
    assert_eq!(revoked.code, "client_revoked");
    let records = store.records().unwrap();
    assert!(gates::cancels_at_boundary(&revoked, &records, PRINCIPAL));
    let never = "prn_01j8x3n1b3c5d7e9f1g3h5j7m9";
    let absent = prepare_at_boundary(&temp, &store, &scanned, never, None).unwrap_err();
    assert_eq!(absent.code, "capability_denied");
    assert!(gates::cancels_at_boundary(&absent, &records, never));
    assert!(prepare_at_boundary(&temp, &store, &scanned, APP, None).is_ok());

    // Every other gate still applies to the app: a disable refuses its run.
    append(
        &mut store,
        Payload::CommandDisable(CommandDisable {
            command_id: command_id(),
            disabled: true,
        }),
    );
    let disabled = prepare_at_boundary(&temp, &store, &scanned, APP, None).unwrap_err();
    assert_eq!(disabled.code, "command_disabled");
}

/// Evaluates the gates and the Full Disk Access check, with the check having found `found`, for
/// the command and inputs `world` makes from the home folder's path, while nobody may look inside
/// the home folder's Documents: anything read there to decide the run fails to read.
#[cfg(test)]
fn prepare_in_home(
    world: impl Fn(&str) -> (String, Bound),
    found: FullDiskAccess,
) -> Result<gates::Prepared, Box<ProtocolError>> {
    use std::os::unix::fs::PermissionsExt;

    let temp = Temp::new();
    // The root doubles as the home folder, so its Documents folder is a protected location.
    let documents = temp.root.join("Documents");
    std::fs::create_dir_all(documents.join("reports")).unwrap();
    let (text, bound) = world(&temp.root.display().to_string());
    temp.write_command("base", text.as_bytes());
    let mut store = temp.open_store();
    register_root(&temp, &mut store);
    store_profile(&mut store, 1);
    enroll(&mut store, vec![Capability::RunsRequest]);
    append(
        &mut store,
        Payload::Admission(admission(&temp, &text, 1, Policy::AllowScoped)),
    );
    let scanned = entry(&temp, "base.md", &text);
    let records = store.records().unwrap();
    let profiles = store.profiles().unwrap();
    let user = LoginUser {
        home: temp.root.clone(),
        name: "someone".to_owned(),
    };
    let session = BTreeMap::new();
    std::fs::set_permissions(&documents, std::fs::Permissions::from_mode(0o000)).unwrap();
    let prepared = gates::evaluate(&Facts {
        entry: &scanned,
        conflict: &[&scanned],
        records: &records,
        integrity: store.integrity(),
        principal_id: PRINCIPAL,
        schedule_id: None,
        bound: &bound,
        active_runs: &[],
        queued: 0,
        commitment_key: &[9; 32],
        user: &user,
        bash_dir: None,
        profiles: &profiles,
        session: &session,
        captured_digest: None,
        full_disk_access: found,
        queue_limit: gates::QUEUE_LIMIT,
        basis: None,
        proposal: false,
        step: None,
        run_dir: None,
        unapproved: None,
    })
    .and_then(|prepared| gates::full_disk_access(&prepared).map(|()| prepared));
    std::fs::set_permissions(&documents, std::fs::Permissions::from_mode(0o700)).unwrap();
    prepared
}

/// `ARCHITECTURE.md` §2.5 and §10.2: a run that names a protected location without Full Disk Access is
/// refused with `full_disk_access_missing`, naming the location and what names it, and nothing
/// inside the location is read to decide it; with the grant the same run is prepared as usual.
#[test]
fn a_run_that_names_a_protected_location_needs_full_disk_access() {
    let cwd_in_documents = |_: &str| {
        let text = command().replace(
            "cwd: /tmp\n",
            "cwd:\n  workspace: home\n  path: Documents/reports\n",
        );
        (text, bound())
    };
    let tool_in_documents = |home: &str| {
        let text = command().replace("/usr/bin/printf", &format!("{home}/Documents/printf"));
        (text, bound())
    };
    let input_in_documents = |home: &str| {
        let text = command().replace(
            "params:\n",
            "params:\n  - name: target\n    type: path\n    must_exist: true\n",
        );
        let mut bound = bound();
        bound.insert(
            "target".to_owned(),
            BoundInput {
                value: InputValue::Text(format!("{home}/Documents/notes.txt")),
                sensitive: false,
                defaulted: false,
            },
        );
        (text, bound)
    };
    let refusal = |error: Box<ProtocolError>| {
        assert_eq!(error.code, "full_disk_access_missing", "{}", error.message);
        (
            error.message.clone(),
            serde_json::to_value(&error.details).unwrap(),
        )
    };

    for found in [FullDiskAccess::Missing, FullDiskAccess::Unknown] {
        let (message, details) = refusal(prepare_in_home(cwd_in_documents, found).unwrap_err());
        assert_eq!(
            details,
            serde_json::json!({"location": "documents", "named_by": "working_directory"})
        );
        match found {
            FullDiskAccess::Missing => {
                assert!(message.contains("doesn\u{2019}t have"), "{message}")
            }
            _ => assert!(message.contains("couldn\u{2019}t check"), "{message}"),
        }
        let (_, details) = refusal(prepare_in_home(tool_in_documents, found).unwrap_err());
        assert_eq!(
            details,
            serde_json::json!({"location": "documents", "named_by": "executable"})
        );
        let (message, details) = refusal(prepare_in_home(input_in_documents, found).unwrap_err());
        assert_eq!(
            details,
            serde_json::json!({"location": "documents", "named_by": "input", "input": "target"})
        );
        assert!(
            !message.contains("notes.txt"),
            "a refusal never names a value"
        );
    }

    // With the grant nothing is refused for the location: the working directory is the one
    // inside Documents, and a path input there is read and checked like any other, which this
    // sealed one fails.
    let prepared = prepare_in_home(cwd_in_documents, FullDiskAccess::Granted).unwrap();
    assert_eq!(prepared.protected, None);
    assert!(prepared.cwd.ends_with("Documents/reports"));
    let error = prepare_in_home(input_in_documents, FullDiskAccess::Granted).unwrap_err();
    assert_eq!(error.code, "invalid_input");
}

/// The proposal basis of `decision.verify_proposal`: with no admission, only a proposal
/// verification's case run passes the admission gate. Its policy is the registry's proposed one
/// for the risk with no scope, so every run waits for the person, a `confirm_target` one naming
/// every declared parameter; its prepared invocation names no admission and no generation; and
/// it composes the profiles the file lists at their stored revisions, a profile the store
/// doesn't hold needing an approval.
#[test]
fn the_proposal_basis_rests_on_no_admission_and_always_asks() {
    let temp = Temp::new();
    let mut store = temp.open_store();
    register_root(&temp, &mut store);
    enroll(&mut store, vec![Capability::RunsRequest]);
    temp.write_command("base", command().as_bytes());
    let scanned = entry(&temp, "base.md", &command());
    let refusal = prepare_with(&temp, &store, &scanned, PRINCIPAL, None, true).unwrap_err();
    assert_eq!(refusal.code, "not_approved");
    assert_eq!(refusal.details["reason"], "needs_acknowledgment");
    store_profile(&mut store, 1);
    let refusal = prepare_with(&temp, &store, &scanned, PRINCIPAL, None, false).unwrap_err();
    assert_eq!(refusal.details["reason"], "never_approved");

    let prepared = prepare_with(&temp, &store, &scanned, PRINCIPAL, None, true).unwrap();
    assert_eq!(prepared.policy, Policy::Confirm);
    assert_eq!(
        (prepared.scope.clone(), prepared.target.clone()),
        (None, None)
    );
    assert!(!prepared.covered);
    assert_eq!(prepared.invocation.basis.admission, None);
    assert_eq!(prepared.invocation.generation, None);
    assert_eq!(
        prepared.invocation.profiles,
        Some(vec![ProfileUse {
            name: PROFILE.to_owned(),
            revision: 1
        }])
    );

    let destructive = command().replace("risk: confirm\n", "risk: destructive\n");
    temp.write_command("base", destructive.as_bytes());
    let scanned = entry(&temp, "base.md", &destructive);
    let prepared = prepare_with(&temp, &store, &scanned, PRINCIPAL, None, true).unwrap();
    let declared: Vec<String> = prepared
        .command
        .frontmatter
        .params
        .iter()
        .flatten()
        .map(|param| param.name().to_owned())
        .collect();
    assert!(!declared.is_empty());
    assert_eq!(prepared.policy, Policy::ConfirmTarget);
    assert_eq!(prepared.target, Some(Target::Inputs { params: declared }));
}

/// A service runs only as a step run of a flow's scope: any other run of one is refused at the
/// valid-definition gate with `unsupported_format_version`, before its approval is looked at.
#[test]
fn a_service_runs_only_as_a_step_run() {
    let temp = Temp::new();
    let mut store = temp.open_store();
    register_root(&temp, &mut store);
    enroll(&mut store, vec![Capability::RunsRequest]);
    let service = "---\novercoil: 2\nid: \"4b3a2c1d-0e9f-4a8b-9c7d-6e5f4a3b0601\"\nname: serve\n\
        title: A service\nrisk: low\ncwd: /tmp\nlifetime: service\ntimeout_seconds: 30\nready:\n  \
        type: object\n---\n\n# A service\n\nServes.\n\n## Run\n\n```argv\n[\"/bin/sleep\", \"30\"]\n```\n";
    temp.write_command("serve", service.as_bytes());
    let scanned = entry(&temp, "serve.md", service);
    assert!(scanned.version_2.is_some(), "{scanned:?}");
    let refusal = prepare_at_boundary(&temp, &store, &scanned, PRINCIPAL, None).unwrap_err();
    assert_eq!(refusal.code, "unsupported_format_version", "{refusal:?}");
    assert_eq!(refusal.details["version"], 2);
}
