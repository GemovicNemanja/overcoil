//! Runs without approval (`spec/policy/approval.md`, commands that need no approval; decisions
//! 0025, 0028 and 0065) and the `ARCHITECTURE.md` §10.2 engine invariants for them:
//!
//! - a command that uses nothing Overcoil adds passes the admission gate with no admission,
//!   under its file's run setting, and its run is started through the disclaimed spawn and
//!   recorded with no admission;
//! - a command that references a secret, names a profile, has a `schedule` in its file, is in
//!   the Raycast export manifest, is on a Stream Deck key or is requested by a Raycast or Stream
//!   Deck client
//!   never runs without an approval in force while the approval keys are at their defaults, and
//!   a client's claim never makes it count as one that needs none: the conditions are read from
//!   the file and the records alone (`approval_settings` covers the keys);
//! - one whose invocation names a protected location is refused, with the grant or without it,
//!   and nothing of it is read inside the location;
//! - one whose program, or the interpreter its `#!` line names, lies in an application bundle
//!   Overcoil's team signed needs approval, and the bundled Bash runs from the clone in the
//!   command's own bundle (decision 0028), made on its first run, kept across its revisions and
//!   removed, with the privacy records macOS keeps for it, when it is archived.
//!
//! The platform is `support::FakeUnapproved`: its spawn starts the process through the standard
//! library and counts it, so these tests run on Linux; that the macOS spawn disclaims is the
//! `macos` module's to show. Every path is in the test's own temporary directory: the "home"
//! whose `Documents` a test names is a folder the test makes.

#![cfg(debug_assertions)]

use crate::support;

use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use overcoil_catalogue::{Entry, Root, scan};
use overcoil_engine::bind::{Bound, BoundInput, Value as InputValue};
use overcoil_engine::environment::LoginUser;
use overcoil_protocol::envelope::ProtocolError;
use overcoil_protocol::ops::{Capability, ClientKind, FullDiskAccess};
use overcoil_runtime::gates::{self, Facts, Prepared};
use overcoil_runtime::serve::start;
use overcoil_runtime::unapproved::{Starter, Unapproved};
use overcoil_store::invocation::Scope;
use overcoil_store::open::Store;
use overcoil_store::policy::{ClientEnrollment, Payload, Policy};
use serde_json::{Value, json};
use support::{Client, FakeUnapproved, NOW_MS, Temp, answering, base_command, touch_id};

#[cfg(test)]
pub(crate) mod helpers {
    use super::*;

    pub const PRINCIPAL: &str = "prn_01j8x3n1b3c5d7e9f1g3h5j7k9";

    /// A world for the gates: a root with a store, a home folder of the test's own with the
    /// protected folders a test names, a bundled Bash directory, and the starter over the fake
    /// platform.
    pub struct World {
        pub temp: Temp,
        pub store: Store,
        pub home: PathBuf,
        pub bash_dir: PathBuf,
        pub starter: Starter,
        pub exported: BTreeSet<String>,
        pub keyed: BTreeSet<String>,
        pub declined: BTreeSet<(String, String)>,
        pub grant: FullDiskAccess,
        /// What the run was requested on, for a run waiting for its boundary.
        pub basis: Option<overcoil_store::invocation::EligibilityBasis>,
    }

    /// Records that the person wants approval back for access to secrets, profiles and protected
    /// locations, for buttons and for schedules, as the settings file's stricter lines record it.
    pub fn ask_for_access(store: &mut Store) {
        use crate::approval_settings::helpers::{BUTTON, global, record};
        for key in [
            overcoil_runtime::unapproved::NEEDED_WHEN_ACCESS,
            BUTTON,
            overcoil_runtime::unapproved::NEEDED_WHEN_SCHEDULE,
        ] {
            record(store, key, global(), json!(true), None);
        }
    }

    /// A world whose person asked for approval back, as [`ask_for_access`] records it.
    pub fn asking() -> World {
        let mut world = world();
        ask_for_access(&mut world.store);
        world
    }

    pub fn executable(path: &Path, text: &str) {
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, text).unwrap();
        fs::set_permissions(path, fs::Permissions::from_mode(0o755)).unwrap();
    }

    pub fn world() -> World {
        let temp = Temp::new();
        let base = temp.root.parent().unwrap().to_path_buf();
        let home = base.join("person");
        fs::create_dir_all(home.join("Documents/reports")).unwrap();
        let bash_dir = base.join("Overcoil.app/Contents/Resources/bash");
        executable(&bash_dir.join("bash"), "#!/bin/sh\necho the bundled bash\n");
        let mut store = temp.open_store();
        temp.register_root(&mut store);
        enroll(&mut store, ClientKind::Cli);
        let starter = Starter::new(FakeUnapproved::new(), &temp.support, Some(&bash_dir));
        World {
            temp,
            store,
            home: fs::canonicalize(&home).unwrap(),
            bash_dir,
            starter,
            exported: BTreeSet::new(),
            keyed: BTreeSet::new(),
            declined: BTreeSet::new(),
            grant: FullDiskAccess::Missing,
            basis: None,
        }
    }

    pub fn enroll(store: &mut Store, kind: ClientKind) {
        store
            .append(
                Payload::ClientEnrollment(ClientEnrollment {
                    capabilities: vec![Capability::RunsRequest],
                    client_kind: kind,
                    enrollment_id: "enr_01j8x3n1b3c5d7e9f1g3h5j7k9".to_owned(),
                    name: "local".to_owned(),
                    principal_id: PRINCIPAL.to_owned(),
                    writable_roots: Vec::new(),
                }),
                NOW_MS,
            )
            .unwrap();
    }

    pub fn command_id(text: &str) -> String {
        overcoil_format::parse(text.as_bytes())
            .command
            .unwrap()
            .frontmatter
            .id
    }

    pub fn base() -> String {
        String::from_utf8(base_command()).unwrap()
    }

    impl World {
        pub fn entry(&self, text: &str) -> Entry {
            self.temp.write_command("base", text.as_bytes());
            scan::classify(
                Root {
                    root_id: self.temp.root_id.clone(),
                    name: "fixtures".to_owned(),
                    path: self.temp.root.clone(),
                },
                "base.md".to_owned(),
                self.temp.root.join("base.md"),
                text.as_bytes().to_vec(),
                None,
            )
        }

        /// The gates for a run of `text` requested by `PRINCIPAL`, with `bound` its inputs, as
        /// the dispatch transaction evaluates them. `unapproved` false evaluates as a runtime
        /// that can't start a run without approval.
        pub fn evaluate_with(
            &self,
            text: &str,
            bound: &Bound,
            unapproved: bool,
            schedule: Option<&str>,
        ) -> Result<Prepared, Box<ProtocolError>> {
            let entry = self.entry(text);
            let records = self.store.records().unwrap();
            let profiles = self.store.profiles().unwrap();
            let user = LoginUser {
                home: self.home.clone(),
                name: "someone".to_owned(),
            };
            let session = BTreeMap::new();
            gates::evaluate(&Facts {
                entry: &entry,
                conflict: &[&entry],
                records: &records,
                integrity: self.store.integrity(),
                principal_id: PRINCIPAL,
                schedule_id: schedule,
                bound,
                active_runs: &[],
                queued: 0,
                commitment_key: &[9; 32],
                user: &user,
                bash_dir: Some(&self.bash_dir),
                profiles: &profiles,
                session: &session,
                captured_digest: None,
                full_disk_access: self.grant,
                queue_limit: gates::QUEUE_LIMIT,
                basis: self.basis,
                proposal: false,
                step: None,
                run_dir: None,
                unapproved: unapproved.then_some(Unapproved {
                    starter: &self.starter,
                    exported: &self.exported,
                    keyed: &self.keyed,
                    declined: &self.declined,
                    settled: true,
                }),
            })
        }

        /// The gates for a step run of `text` in a flow that runs without approval, as the
        /// step's boundary evaluates them: the source the flow's boundary captured, no pin and
        /// no grant (`spec/policy/flows.md`, a flow without approval).
        pub fn evaluate_step(&self, text: &str) -> Result<Prepared, Box<ProtocolError>> {
            let entry = self.entry(text);
            let records = self.store.records().unwrap();
            let profiles = self.store.profiles().unwrap();
            let user = LoginUser {
                home: self.home.clone(),
                name: "someone".to_owned(),
            };
            let session = BTreeMap::new();
            gates::evaluate(&Facts {
                entry: &entry,
                conflict: &[&entry],
                records: &records,
                integrity: self.store.integrity(),
                principal_id: "",
                schedule_id: None,
                bound: &word(),
                active_runs: &[],
                queued: 0,
                commitment_key: &[9; 32],
                user: &user,
                bash_dir: Some(&self.bash_dir),
                profiles: &profiles,
                session: &session,
                captured_digest: None,
                full_disk_access: self.grant,
                queue_limit: gates::QUEUE_LIMIT,
                basis: None,
                proposal: false,
                step: Some(gates::StepFacts {
                    source: text.as_bytes(),
                    pin: None,
                    stopped: None,
                    detached: false,
                }),
                run_dir: None,
                unapproved: Some(Unapproved {
                    starter: &self.starter,
                    exported: &self.exported,
                    keyed: &self.keyed,
                    declined: &self.declined,
                    settled: true,
                }),
            })
        }

        /// What `command.list` reports in `needs_approval` for `text` with these records.
        pub fn needs(&self, text: &str) -> Option<bool> {
            let records = self.store.records().unwrap();
            overcoil_runtime::unapproved::needs_approval(
                &self.entry(text),
                &overcoil_runtime::chain::ChainView::new(&records),
                Some((
                    &Unapproved {
                        starter: &self.starter,
                        exported: &self.exported,
                        keyed: &self.keyed,
                        declined: &self.declined,
                        settled: true,
                    },
                    &self.protection(&records),
                )),
            )
        }

        /// The protected locations in force on `records` for this world's home folder, as an
        /// evaluation reads them.
        pub fn protection(
            &self,
            records: &[overcoil_store::chain::ChainRecord],
        ) -> overcoil_engine::locations::Protection {
            overcoil_runtime::access::protection(records, self.store.integrity(), &self.home)
        }

        pub fn evaluate(&self, text: &str) -> Result<Prepared, Box<ProtocolError>> {
            self.evaluate_with(text, &word(), true, None)
        }

        /// The reason `not_approved` names for `text`, or what else refused it.
        pub fn refusal(&self, text: &str) -> (String, Value) {
            match self.evaluate(text) {
                Ok(prepared) => panic!("{text} was prepared: {:?}", prepared.executable),
                Err(error) => (
                    error.code.clone(),
                    error.details.get("reason").cloned().unwrap_or(Value::Null),
                ),
            }
        }

        pub fn admit(&mut self, text: &str) {
            self.temp.admit(
                &mut self.store,
                "base.md",
                text.as_bytes(),
                Policy::AllowScoped,
                Some(Scope::AnyValid),
            );
        }
    }

    pub fn word() -> Bound {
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

    /// The base command with its Run block running `program` with no argument.
    pub fn running(program: &Path) -> String {
        base().replace(
            "[\"/usr/bin/printf\", \"%s\", {\"param\": \"word\"}]",
            &format!("[\"{}\"]", program.display()),
        )
    }

    pub fn never_approved() -> (String, Value) {
        ("not_approved".to_owned(), json!("never_approved"))
    }
}

#[cfg(test)]
use helpers::*;

#[test]
fn a_command_that_uses_nothing_overcoil_adds_passes_the_admission_gate_with_no_admission() {
    let world = world();
    let prepared = world.evaluate(&base()).unwrap();
    assert!(prepared.without_approval);
    assert_eq!(prepared.invocation.generation, None);
    assert_eq!(prepared.invocation.basis.admission, None);
    assert_eq!(prepared.invocation.basis.policy, None);
    assert!(prepared.invocation.basis.profiles.is_empty());
    // Its file's `automatic` run setting, as an approval records it.
    assert_eq!(prepared.policy, Policy::AllowScoped);
    assert_eq!(prepared.scope, Some(Scope::AnyValid));
    assert!(prepared.covered);
    assert_eq!(prepared.executable, Path::new("/usr/bin/printf"));
    // The same facts prepare the same invocation, so the boundary authorizes what was requested.
    assert_eq!(
        world.evaluate(&base()).unwrap().fingerprint,
        prepared.fingerprint
    );
}

#[test]
fn a_runtime_that_cant_start_a_run_disclaimed_needs_approval_for_every_command() {
    let world = world();
    let refused = world
        .evaluate_with(&base(), &word(), false, None)
        .unwrap_err();
    assert_eq!(
        (refused.code.clone(), refused.details["reason"].clone()),
        never_approved()
    );
}

#[test]
fn a_touch_id_command_without_approval_still_waits_for_the_person() {
    let world = world();
    let prepared = world
        .evaluate(&String::from_utf8(touch_id(base_command())).unwrap())
        .unwrap();
    assert!(prepared.without_approval);
    assert_eq!(prepared.policy, Policy::Confirm);
    assert!(!prepared.covered, "every run waits for a confirmation");
    assert_eq!(prepared.run_setting().as_str(), "touch_id");
}

/// `ARCHITECTURE.md` §10.2: once the person asks for approval back, a command that references a secret,
/// names a profile, has a `schedule` in its file or is on a button never runs without an approval
/// in force.
#[test]
fn a_command_that_uses_anything_overcoil_adds_needs_approval() {
    let world = asking();
    let edits: [(&str, String); 3] = [
        (
            "a secret",
            base().replace(
                "timeout_seconds: 10\n",
                "timeout_seconds: 10\nenv:\n  TOKEN: {secret: token}\n",
            ),
        ),
        (
            "a profile",
            base().replace(
                "timeout_seconds: 10\n",
                "timeout_seconds: 10\nprofiles:\n  - local-bin\n",
            ),
        ),
        (
            "a schedule",
            base().replace(
                "risk: low\n",
                "risk: low\nschedule:\n  - timing: {kind: daily, times: [\"09:00\"], time_zone: UTC}\n",
            ),
        ),
    ];
    for (what, text) in edits {
        assert!(
            overcoil_format::parse(text.as_bytes()).command.is_some(),
            "{what} parses"
        );
        assert_eq!(world.refusal(&text), never_approved(), "{what}");
    }
    // `ARCHITECTURE.md` §10.2: a file with `buttons` never runs without approval, whichever button.
    for buttons in ["[raycast]", "[stream_deck]", "[raycast, stream_deck]"] {
        let text = base().replace("risk: low\n", &format!("risk: low\nbuttons: {buttons}\n"));
        assert!(
            overcoil_format::parse(text.as_bytes()).command.is_some(),
            "{buttons}"
        );
        assert_eq!(world.refusal(&text), never_approved(), "{buttons}");
    }
}

#[test]
fn a_command_on_a_button_needs_approval_from_every_surface() {
    let id = command_id(&base());
    let mut exported = asking();
    exported.exported.insert(id.clone());
    assert_eq!(exported.refusal(&base()), never_approved(), "exported");

    let mut keyed = asking();
    keyed.keyed.insert(id);
    assert_eq!(keyed.refusal(&base()), never_approved(), "on a key");

    for kind in [ClientKind::Raycast, ClientKind::StreamDeck] {
        let mut button = asking();
        enroll(&mut button.store, kind);
        assert_eq!(
            button.refusal(&base()),
            never_approved(),
            "requested by a {} client",
            kind.as_str()
        );
    }
}

/// The person grants `runs.without_approval` to the world's principal, with no presence: the
/// chain is written directly, as a decision would leave it.
#[cfg(test)]
fn grant_running_without_approval(store: &mut Store) {
    store
        .append(
            Payload::CapabilityGrant(overcoil_store::policy::CapabilityGrant {
                capability: Capability::RunsWithoutApproval,
                principal_id: PRINCIPAL.to_owned(),
            }),
            NOW_MS,
        )
        .unwrap();
}

#[cfg(test)]
fn client_not_allowed() -> (String, Value) {
    ("not_approved".to_owned(), json!("client_not_allowed"))
}

/// Condition 8 (`spec/policy/approval.md`, agents the person allows): an agent host, a principal
/// of kind `mcp`, runs a command that uses nothing Overcoil adds without approval only while the
/// person's grant of `runs.without_approval` is in force; the command-line tool needs none. A
/// withdrawal refuses its runs again, and a client's claim never stands in for the grant.
#[test]
fn an_agent_host_runs_without_approval_only_while_the_person_allows_it() {
    let mut world = world();
    assert!(
        world.evaluate(&base()).unwrap().without_approval,
        "the command-line tool reads no grant"
    );

    enroll(&mut world.store, ClientKind::Mcp);
    assert_eq!(world.refusal(&base()), client_not_allowed(), "no grant");

    grant_running_without_approval(&mut world.store);
    let prepared = world.evaluate(&base()).unwrap();
    assert!(prepared.without_approval);
    assert_eq!(prepared.invocation.basis.admission, None);

    world
        .store
        .append(
            Payload::Revocation(overcoil_store::policy::Revocation {
                capability: Some(Capability::RunsWithoutApproval),
                command_id: None,
                generation: None,
                output_folder_id: None,
                principal_id: Some(PRINCIPAL.to_owned()),
                root_id: None,
                running_flows: None,
                schedule_id: None,
                subject: overcoil_store::policy::RevocationSubject::CapabilityGrant,
            }),
            NOW_MS,
        )
        .unwrap();
    assert_eq!(world.refusal(&base()), client_not_allowed(), "withdrawn");
}

/// Condition 8 is read last: an agent host without the grant is told the reason a command needs
/// approval when it needs approval for another one, its approved commands run under their
/// admissions, and the grant never lets a command that needs approval run without one.
#[test]
fn an_agent_hosts_grant_changes_only_what_needs_no_approval() {
    let mut world = asking();
    enroll(&mut world.store, ClientKind::Mcp);
    let secret = base().replace(
        "timeout_seconds: 10\n",
        "timeout_seconds: 10\nenv:\n  TOKEN: {secret: token}\n",
    );
    assert_eq!(
        world.refusal(&secret),
        never_approved(),
        "a secret reference"
    );
    let documents = world.home.join("Documents/reports");
    assert_eq!(
        refusal_details(
            &world,
            &working_in(&documents.display().to_string()),
            &word()
        ),
        (
            "not_approved".to_owned(),
            json!({"reason": "never_approved", "location": "documents", "named_by": "working_directory"})
        ),
        "a protected folder its file fixes"
    );
    let declined = base();
    world.declined.insert((
        command_id(&declined),
        overcoil_format::full_file_revision(declined.as_bytes()),
    ));
    assert_eq!(
        world.refusal(&declined),
        ("not_approved".to_owned(), json!("rejected")),
        "the person's decline"
    );
    world.declined.clear();

    world.admit(&base());
    let approved = world.evaluate(&base()).unwrap();
    assert!(!approved.without_approval, "its approval covers it");

    grant_running_without_approval(&mut world.store);
    assert_eq!(
        world.refusal(&secret),
        ("not_approved".to_owned(), json!("changed_since_approval")),
        "granted, a version that adds a secret still needs its approval"
    );
    assert!(
        !world.evaluate(&base()).unwrap().without_approval,
        "granted, its approval still covers it"
    );
}

/// The owner's decision: a version the person declined never runs without approval, and a new
/// version of the file can run without approval again.
#[test]
fn a_declined_version_never_runs_without_approval_and_a_new_one_can() {
    let mut world = asking();
    let text = base();
    world.declined.insert((
        command_id(&text),
        overcoil_format::full_file_revision(text.as_bytes()),
    ));
    assert_eq!(
        world.refusal(&text),
        ("not_approved".to_owned(), json!("rejected"))
    );
    // A secret reference needs approval anyway, and keeps the admission state's reason.
    let secret = text.replace(
        "timeout_seconds: 10\n",
        "timeout_seconds: 10\nenv:\n  TOKEN: {secret: token}\n",
    );
    assert_eq!(world.refusal(&secret), never_approved());
    // Any edit makes a new revision, which the decline doesn't name.
    let edited = text.replace("title: Base command", "title: Base command, again");
    assert!(world.evaluate(&edited).unwrap().without_approval);
    // An approval still covers a declined revision's runs.
    world.admit(&text);
    assert!(!world.evaluate(&text).unwrap().without_approval);
}

/// `command.list`'s `needs_approval` and the admission gate agree on conditions 1 to 4 over the
/// same files and records, by default and once the person asks for approval back: the field is false exactly when a run requested by a client that is
/// no button's passes the gate without an admission.
#[test]
fn needs_approval_agrees_with_the_gate_on_what_a_file_and_the_records_add() {
    for asked in [false, true] {
        agrees_with_the_gate(if asked { asking } else { world });
    }
}

#[cfg(test)]
fn agrees_with_the_gate(world: fn() -> World) {
    let secret = base().replace(
        "timeout_seconds: 10\n",
        "timeout_seconds: 10\nenv:\n  TOKEN: {secret: token}\n",
    );
    let profile = base().replace(
        "timeout_seconds: 10\n",
        "timeout_seconds: 10\nprofiles:\n  - claude-code\n",
    );
    let schedule = base().replace(
        "risk: low\n",
        "risk: low\nschedule:\n  - timing: {kind: daily, times: [\"09:00\"], time_zone: UTC}\n",
    );
    let buttons = base().replace("risk: low\n", "risk: low\nbuttons: [raycast]\n");
    let destructive = base().replace("risk: low\n", "risk: destructive\n");
    let confirm = base().replace("risk: low\n", "risk: confirm\n");
    let touch = String::from_utf8(touch_id(base_command())).unwrap();
    let id = command_id(&base());
    let mut cases: Vec<(&str, World, String)> = vec![
        ("nothing added", world(), base()),
        ("touch_id", world(), touch),
        ("a secret", world(), secret),
        ("a profile", world(), profile),
        ("a schedule", world(), schedule),
        ("a button", world(), buttons),
        ("risk: destructive", world(), destructive),
        ("risk: confirm", world(), confirm),
    ];
    let mut exported = world();
    exported.exported.insert(id.clone());
    cases.push(("exported", exported, base()));
    let mut keyed = world();
    keyed.keyed.insert(id.clone());
    cases.push(("on a key", keyed, base()));
    let mut declined = world();
    declined
        .declined
        .insert((id, overcoil_format::full_file_revision(base().as_bytes())));
    cases.push(("declined", declined, base()));
    for (what, world, text) in &cases {
        let passes = world
            .evaluate(text)
            .map(|prepared| prepared.without_approval)
            .unwrap_or(false);
        assert_eq!(world.needs(text), Some(!passes), "{what}");
    }
    // A runtime that can't start a run disclaimed says every command needs approval, as its gate
    // refuses every one.
    let world = world();
    assert!(world.evaluate_with(&base(), &word(), false, None).is_err());
    assert_eq!(
        overcoil_runtime::unapproved::needs_approval(
            &world.entry(&base()),
            &overcoil_runtime::chain::ChainView::new(&[]),
            None,
        ),
        Some(true)
    );
    // A file that isn't valid is never said to need nothing.
    let broken = base().replace("risk: low\n", "risk: lowish\n");
    assert_eq!(world.needs(&broken), None);
}

/// A step run of a flow that runs without approval is a run without approval of the source its
/// flow captured (`spec/policy/flows.md`, a flow without approval): it reads no admission of its
/// child while it qualifies, the conditions of the captured source, a version the person declined,
/// and condition 6 of its own prepared invocation, with the grant or without. One that doesn't
/// qualify runs under its own approval, or is refused with the reason that approval's state gives.
#[test]
fn a_step_of_a_flow_without_approval_is_a_run_without_approval_of_its_child() {
    for grant in [FullDiskAccess::Missing, FullDiskAccess::Granted] {
        let mut world = world();
        world.grant = grant;
        let prepared = world.evaluate_step(&base()).unwrap();
        assert!(prepared.without_approval);
        assert_eq!(prepared.invocation.generation, None);
        assert_eq!(prepared.invocation.basis.admission, None);
        assert_eq!(prepared.invocation.basis.flow, None);
        assert_eq!(prepared.policy, Policy::AllowScoped);
        assert!(prepared.covered);

        // An approval of the child doesn't reach it: it still runs without approval.
        world.admit(&base());
        assert!(world.evaluate_step(&base()).unwrap().without_approval);

        // Its own schedule and buttons are its runs', never the flow's step's.
        let on_button = base().replace(
            "timeout_seconds: 10\n",
            "timeout_seconds: 10\nbuttons: [raycast]\n",
        );
        assert!(world.evaluate_step(&on_button).unwrap().without_approval);

        // A touch_id child asks.
        let asking = String::from_utf8(touch_id(base_command())).unwrap();
        let prepared = world.evaluate_step(&asking).unwrap();
        assert_eq!(prepared.policy, Policy::Confirm);
        assert!(!prepared.covered);

        let step_refusal = |world: &World, text: &str| {
            let error = world.evaluate_step(text).unwrap_err();
            (
                error.code.clone(),
                error.details.get("reason").cloned().unwrap_or(Value::Null),
            )
        };
        let secret = base().replace(
            "timeout_seconds: 10\n",
            "timeout_seconds: 10\nenv:\n  TOKEN: {secret: token}\n",
        );
        assert!(world.evaluate_step(&secret).unwrap().without_approval);
        ask_for_access(&mut world.store);
        let changed = ("not_approved".to_owned(), json!("changed_since_approval"));
        assert_eq!(step_refusal(&world, &secret), changed, "{grant:?}");
        let reports = world.home.join("Documents/reports");
        let in_documents = base().replace("cwd: /tmp\n", &format!("cwd: {}\n", reports.display()));
        assert_eq!(step_refusal(&world, &in_documents), changed, "{grant:?}");
        // Approved, the child runs under its own approval in a flow that has none.
        world.admit(&in_documents);
        let prepared = world.evaluate_step(&in_documents).unwrap();
        assert!(!prepared.without_approval);
        assert!(prepared.invocation.basis.admission.is_some());
        assert_eq!(prepared.invocation.basis.flow, None);
        let entry = world.entry(&base());
        world.declined.insert((
            command_id(&base()),
            entry.full_file_revision.clone().unwrap(),
        ));
        assert_eq!(
            step_refusal(&world, &base()),
            ("not_approved".to_owned(), json!("rejected"))
        );
    }
}

/// A schedule's run meets the conditions any other does, and its caller gate still stops one the
/// person paused.
#[test]
fn a_scheduled_request_runs_without_approval_by_the_same_conditions() {
    const SCHEDULE: &str = "sch_01j8x3n1b3c5d7e9f1g3h5j7k9";
    let mut world = world();
    let text = base().replace(
        "risk: low\n",
        "risk: low\nschedule:\n  - timing: {kind: daily, times: [\"09:00\"], time_zone: UTC}\n",
    );
    let scheduled =
        |world: &World, text: &str| world.evaluate_with(text, &word(), true, Some(SCHEDULE));
    let prepared = scheduled(&world, &text).unwrap();
    assert!(prepared.without_approval && prepared.covered);
    assert_eq!(prepared.invocation.basis.admission, None);
    let high = text.replace("risk: low\n", "risk: high\nrun: automatic\n");
    assert_eq!(scheduled(&world, &high).unwrap_err().code, "not_approved");
    assert_eq!(
        scheduled(&asking(), &text).unwrap_err().code,
        "not_approved"
    );

    world
        .store
        .append(
            Payload::ScheduleEnablement(overcoil_store::policy::ScheduleEnablement {
                command_id: command_id(&text),
                enabled: false,
                generation: None,
                running_flows: None,
                schedule_id: SCHEDULE.to_owned(),
            }),
            NOW_MS,
        )
        .unwrap();
    assert_eq!(
        scheduled(&world, &text).unwrap_err().code,
        "capability_denied"
    );
}

#[test]
fn an_approved_command_runs_under_its_admission_and_a_changed_one_by_its_file() {
    let mut world = asking();
    world.admit(&base());
    let approved = world.evaluate(&base()).unwrap();
    assert!(!approved.without_approval);
    assert!(approved.invocation.generation.is_some());

    // A change that still uses nothing Overcoil adds runs without approval; one that adds a
    // secret is refused under the reason its admission state gives.
    let changed = base().replace("\"%s\"", "\"%s\\n\"");
    assert!(world.evaluate(&changed).unwrap().without_approval);
    let secret = changed.replace(
        "timeout_seconds: 10\n",
        "timeout_seconds: 10\nenv:\n  TOKEN: {secret: token}\n",
    );
    assert_eq!(
        world.refusal(&secret),
        ("not_approved".to_owned(), json!("changed_since_approval"))
    );
}

/// `ARCHITECTURE.md` §10.2: a run whose invocation names a protected location is refused, with the
/// grant or without it, and an approved one naming it runs under the grant.
#[test]
fn an_invocation_that_names_a_protected_location_needs_approval_whatever_the_grant() {
    for grant in [FullDiskAccess::Missing, FullDiskAccess::Granted] {
        let mut world = asking();
        world.grant = grant;
        let reports = world.home.join("Documents/reports");
        let in_documents = base().replace("cwd: /tmp\n", &format!("cwd: {}\n", reports.display()));
        assert_eq!(world.refusal(&in_documents), never_approved(), "{grant:?}");

        let program = world.home.join("Documents/tool");
        executable(&program, "#!/bin/sh\n");
        assert_eq!(
            world.refusal(&running(&program)),
            never_approved(),
            "{grant:?}"
        );

        let input = base().replace(
            "params:\n  - name: word\n    type: text\n    default: hello\n",
            "params:\n  - name: word\n    type: path\n    must_exist: true\n",
        );
        let mut bound = Bound::new();
        bound.insert(
            "word".to_owned(),
            BoundInput {
                value: InputValue::Text(
                    world
                        .home
                        .join("Downloads/nothing-here")
                        .to_string_lossy()
                        .into_owned(),
                ),
                sensitive: false,
                defaulted: false,
            },
        );
        let refused = world.evaluate_with(&input, &bound, true, None).unwrap_err();
        // The file fixes nothing there, so nothing offers an approval: the refusal says so.
        assert_eq!(
            (
                refused.code.as_str(),
                Value::Object(refused.details.clone())
            ),
            (
                "not_approved",
                json!({"reason": "protected_location", "location": "downloads", "named_by": "input", "input": "word"})
            ),
            "a path input, never checked inside the location: {grant:?}"
        );
        assert!(
            refused.message.contains("Use a path outside it"),
            "{grant:?}"
        );

        world.admit(&in_documents);
        let approved = world.evaluate(&in_documents);
        match grant {
            FullDiskAccess::Granted => assert!(!approved.unwrap().without_approval),
            _ => assert!(approved.unwrap().protected.is_some()),
        }
    }
}

#[test]
fn a_program_inside_an_overcoil_bundle_needs_approval_and_the_bundled_bash_runs_from_the_commands_bundle()
 {
    let world = asking();
    let base_dir = world.temp.root.parent().unwrap().to_path_buf();
    let helper = base_dir.join("Overcoil.app/Contents/Helpers/overcoil");
    executable(&helper, "#!/bin/sh\n");
    assert_eq!(world.refusal(&running(&helper)), never_approved(), "inside");

    let link = base_dir.join("bin/overcoil");
    fs::create_dir_all(link.parent().unwrap()).unwrap();
    std::os::unix::fs::symlink(&helper, &link).unwrap();
    assert_eq!(
        world.refusal(&running(&link)),
        never_approved(),
        "a link in"
    );

    let script = base_dir.join("bin/script");
    executable(&script, &format!("#!{} -e\n", helper.display()));
    assert_eq!(
        world.refusal(&running(&script)),
        never_approved(),
        "its interpreter inside"
    );

    let elsewhere = base_dir.join("Other.app/Contents/MacOS/other");
    executable(&elsewhere, "#!/bin/sh\n");
    assert_eq!(
        world.evaluate(&running(&elsewhere)).unwrap().executable,
        elsewhere
    );
    let plain = base_dir.join("bin/plain");
    executable(&plain, "#!/bin/sh\necho\n");
    assert_eq!(world.evaluate(&running(&plain)).unwrap().executable, plain);

    let own = world.temp.support.join(format!(
        "bash/commands/{}.app/Contents/MacOS/bash",
        command_id(&base())
    ));
    let bundled = world.bash_dir.join("bash");
    assert_eq!(
        world.evaluate(&running(&bundled)).unwrap().executable,
        own,
        "an argv run of the bundled Bash"
    );
    let bash = base().replace(
        "```argv\n[\"/usr/bin/printf\", \"%s\", {\"param\": \"word\"}]\n```",
        "```bash\nprintf '%s' \"$OC_PARAM_WORD\"\n```",
    );
    assert!(overcoil_format::parse(bash.as_bytes()).command.is_some());
    let prepared = world.evaluate(&bash).unwrap();
    assert!(prepared.without_approval);
    assert_eq!(prepared.executable, own);
    assert_eq!(fs::read(&own).unwrap(), fs::read(&bundled).unwrap());
    assert_eq!(
        fs::read(world.temp.support.join("bash/bash")).unwrap(),
        fs::read(&bundled).unwrap(),
        "the copy it is made from"
    );

    // A program in a command's bundle is no program of Overcoil's: macOS names it by the
    // command's identifier.
    assert_eq!(world.evaluate(&running(&own)).unwrap().executable, own);
}

/// The owner\u{2019}s decision: a run without approval starts only from its own command\u{2019}s
/// bundle. One whose `argv` program, or the interpreter its `#!` line names, lies in another
/// command\u{2019}s bundle would be judged as that command, with its grants, so it is refused with
/// `not_approved` and the admission state\u{2019}s reason, saying the program belongs to another
/// command; a file that names such a program by its full path needs approval from its file.
#[test]
fn a_program_in_another_commands_bundle_needs_approval() {
    let world = asking();
    let bash = |id: &str, name: &str| {
        base()
            .replace("4b3a2c1d-0e9f-4a8b-9c7d-6e5f4a3b2c1d", id)
            .replace("name: base-command", &format!("name: {name}"))
            .replace(
                "```argv\n[\"/usr/bin/printf\", \"%s\", {\"param\": \"word\"}]\n```",
                "```bash\nprintf '%s' \"$OC_PARAM_WORD\"\n```",
            )
    };
    let other_id = "4b3a2c1d-0e9f-4a8b-9c7d-6e5f4a3b9999";
    let other = world.evaluate(&bash(other_id, "other-command")).unwrap();
    let own = world
        .evaluate(&bash(&command_id(&base()), "base-command"))
        .unwrap();
    assert_ne!(other.executable, own.executable);

    let refused = world.evaluate(&running(&other.executable)).unwrap_err();
    assert_eq!(refused.code, "not_approved");
    assert_eq!(refused.details["reason"], "never_approved");
    assert!(
        refused
            .message
            .contains("another command\u{2019}s own bundle"),
        "{}",
        refused.message
    );
    assert_eq!(world.needs(&running(&other.executable)), Some(true));

    let base_dir = world.temp.root.parent().unwrap().to_path_buf();
    let script = base_dir.join("bin/by-other");
    executable(
        &script,
        &format!("#!{}\necho\n", other.executable.display()),
    );
    let refused = world.evaluate(&running(&script)).unwrap_err();
    assert_eq!(refused.details["reason"], "never_approved");
    assert!(
        refused.message.contains("another command"),
        "{}",
        refused.message
    );

    // Its own bundle's program is its own, by path or through its own `#!` line.
    assert_eq!(
        world
            .evaluate(&running(&own.executable))
            .unwrap()
            .executable,
        own.executable
    );
    assert_eq!(world.needs(&running(&own.executable)), Some(false));
}

#[test]
fn a_bash_block_needs_approval_while_the_copy_cant_hold_the_bundled_bash() {
    let world = world();
    let bash = base().replace(
        "```argv\n[\"/usr/bin/printf\", \"%s\", {\"param\": \"word\"}]\n```",
        "```bash\nprintf '%s' \"$OC_PARAM_WORD\"\n```",
    );
    let dir = world.temp.support.join("bash");
    fs::remove_file(dir.join("bash")).unwrap();
    fs::set_permissions(&dir, fs::Permissions::from_mode(0o500)).unwrap();
    assert_eq!(world.refusal(&bash), never_approved());
    fs::set_permissions(&dir, fs::Permissions::from_mode(0o700)).unwrap();
    assert!(world.evaluate(&bash).unwrap().without_approval);
}

/// Decision 0065: while a command's bundle can't be signed, so Gatekeeper could refuse it, every run of the bundled Bash needs approval. `needs_approval`
/// says so, the gate refuses with the admission state's reason and says why, no bundle is written,
/// another program still runs without approval, and the approved command runs the bundled Bash.
#[test]
fn every_run_of_the_bundled_bash_needs_approval_while_no_bundle_can_be_signed() {
    let mut world = world();
    let fake = FakeUnapproved::new();
    fake.signing_fails
        .store(true, std::sync::atomic::Ordering::SeqCst);
    world.starter = Starter::new(fake, &world.temp.support, Some(&world.bash_dir));
    let bash = base().replace(
        "```argv\n[\"/usr/bin/printf\", \"%s\", {\"param\": \"word\"}]\n```",
        "```bash\nprintf '%s' \"$OC_PARAM_WORD\"\n```",
    );
    let bundled = world.bash_dir.join("bash");
    for (text, how) in [
        (bash.clone(), "a bash block"),
        (running(&bundled), "argv"),
        (running(Path::new("bash")), "argv by name"),
    ] {
        assert_eq!(world.needs(&text), Some(true), "{how}");
        let refused = world.evaluate(&text).unwrap_err();
        assert_eq!(
            (refused.code.clone(), refused.details["reason"].clone()),
            never_approved(),
            "{how}"
        );
        assert!(
            refused.message.contains("own copy of Bash"),
            "{how}: {}",
            refused.message
        );
    }
    assert!(
        !world
            .temp
            .support
            .join(format!("bash/commands/{}.app", command_id(&base())))
            .exists()
    );
    assert!(world.evaluate(&base()).unwrap().without_approval);
    assert_eq!(world.needs(&base()), Some(false));

    let system = running(Path::new("/bin/bash"));
    assert_eq!(world.needs(&system), Some(false));
    assert!(world.evaluate(&system).unwrap().without_approval);

    world.admit(&bash);
    let approved = world.evaluate(&bash).unwrap();
    assert!(!approved.without_approval);
    assert_eq!(approved.executable, bundled);

    // Without the first PATH candidate, the same name can find the system Bash.
    fs::remove_file(&bundled).unwrap();
    let by_name = running(Path::new("bash"));
    assert_eq!(world.needs(&by_name), Some(false));
    assert!(world.evaluate(&by_name).unwrap().without_approval);
}

/// Decision 0065: a run without approval never starts a bundle an earlier release left around the
/// bundled Bash's own signature, or any while none can be signed.
/// An `argv` run whose program, or the interpreter its `#!` line names, lies inside the
/// command's own bundle or another's is refused with the admission state's reason and says why,
/// and a file that names such a program by its full path needs approval.
#[test]
fn a_program_in_a_bundle_no_signature_seals_needs_approval() {
    let mut world = world();
    let bash = |id: &str| {
        base()
            .replace("4b3a2c1d-0e9f-4a8b-9c7d-6e5f4a3b2c1d", id)
            .replace(
                "```argv\n[\"/usr/bin/printf\", \"%s\", {\"param\": \"word\"}]\n```",
                "```bash\nprintf '%s' \"$OC_PARAM_WORD\"\n```",
            )
    };
    let own = world.evaluate(&bash(&command_id(&base()))).unwrap();
    let other = world
        .evaluate(&bash("4b3a2c1d-0e9f-4a8b-9c7d-6e5f4a3b9999"))
        .unwrap();
    assert!(own.without_approval && other.without_approval);
    assert_eq!(world.needs(&running(&own.executable)), Some(false));

    let script = world.temp.root.parent().unwrap().join("bin/by-own-bundle");
    executable(&script, &format!("#!{}\necho\n", own.executable.display()));
    let seals = [&own, &other].map(|run| {
        run.executable
            .ancestors()
            .nth(2)
            .unwrap()
            .join("_CodeSignature")
    });
    for unsigned in [true, false] {
        for seal in &seals {
            let aside = seal.with_extension("aside");
            if unsigned {
                fs::rename(seal, aside).unwrap();
            } else {
                fs::rename(aside, seal).unwrap();
            }
        }
        if !unsigned {
            let fake = FakeUnapproved::new();
            fake.signing_fails
                .store(true, std::sync::atomic::Ordering::SeqCst);
            world.starter = Starter::new(fake, &world.temp.support, Some(&world.bash_dir));
        }
        for (text, how) in [
            (running(&own.executable), "its own bundle"),
            (running(&other.executable), "another command's bundle"),
            (running(&script), "an interpreter in its own bundle"),
        ] {
            let refused = world.evaluate(&text).unwrap_err();
            assert_eq!(
                (refused.code.clone(), refused.details["reason"].clone()),
                never_approved(),
                "{how}"
            );
            assert!(
                refused.message.contains("own copy of Bash"),
                "{how}: {}",
                refused.message
            );
        }
    }
    assert_eq!(world.needs(&running(&own.executable)), Some(true));
    assert_eq!(world.needs(&running(&other.executable)), Some(true));
    // The bundles stay as they were left.
    assert!(own.executable.is_file() && other.executable.is_file());
}

/// The owner\u{2019}s decision: a command whose file says `risk: destructive` always needs the
/// person\u{2019}s approval of its version, whatever it uses and whatever its run setting
/// (`spec/policy/approval.md`, condition 7); one with `risk: confirm` asks for Touch ID on every
/// run and needs none. Approved, a destructive command runs under its admission.
#[test]
fn a_destructive_command_always_needs_approval() {
    let mut world = world();
    let destructive = base().replace("risk: low\n", "risk: destructive\n");
    assert!(
        overcoil_format::parse(destructive.as_bytes())
            .command
            .is_some()
    );
    assert_eq!(world.needs(&destructive), Some(true));
    assert_eq!(world.refusal(&destructive), never_approved());
    let step = world.evaluate_step(&destructive).unwrap_err();
    assert_eq!(
        step.details["reason"], "never_approved",
        "a step of a flow without approval"
    );

    let confirm = base().replace("risk: low\n", "risk: confirm\n");
    assert_eq!(world.needs(&confirm), Some(false));
    let prepared = world.evaluate(&confirm).unwrap();
    assert!(prepared.without_approval);
    assert!(!prepared.covered, "it waits for Touch ID");

    world.temp.admit(
        &mut world.store,
        "base.md",
        destructive.as_bytes(),
        Policy::Confirm,
        None,
    );
    let prepared = world.evaluate(&destructive).unwrap();
    assert!(!prepared.without_approval);
    assert!(!prepared.covered, "its approval asks on every run");
}

/// The base command working in `cwd`, written as the file's `cwd` member.
#[cfg(test)]
fn working_in(cwd: &str) -> String {
    base().replace("cwd: /tmp\n", &format!("cwd: {cwd}\n"))
}

/// The base command whose `word` is a `path` parameter with `default`.
#[cfg(test)]
fn defaulting_to(default: &Path) -> String {
    base().replace(
        "params:\n  - name: word\n    type: text\n    default: hello\n",
        &format!(
            "params:\n  - name: word\n    type: path\n    default: {}\n",
            default.display()
        ),
    )
}

/// A version 2 work command whose `path` parameter `file` lies within `roots`.
#[cfg(test)]
fn within(roots: &[&str]) -> String {
    let roots: String = roots
        .iter()
        .map(|root| format!("      - {root}\n"))
        .collect();
    format!(
        "---\novercoil: 2\nid: \"4b3a2c1d-0e9f-4a8b-9c7d-6e5f4a3b0201\"\nname: filed\n\
         title: Filed\nrisk: low\ncwd: /tmp\ntimeout_seconds: 10\nparams:\n  - name: file\n    \
         type: path\n    within:\n{roots}---\n\n# Filed\n\nPrints a path.\n\n## Run\n\n\
         ```argv\n[\"/usr/bin/printf\", \"%s\", {{\"param\": \"file\"}}]\n```\n"
    )
}

/// The refusal's code and details, for a run of `text` with `bound` its inputs.
#[cfg(test)]
fn refusal_details(world: &World, text: &str, bound: &Bound) -> (String, Value) {
    let refused = world
        .evaluate_with(text, bound, true, None)
        .err()
        .unwrap_or_else(|| panic!("{text} was prepared"));
    (refused.code.clone(), Value::Object(refused.details.clone()))
}

/// The owner\u{2019}s fix: a command whose file alone puts its runs in a protected location needs
/// approval from its file (`spec/policy/approval.md`, what the file fixes): `needs_approval` says
/// so, and a run is refused with the reason its admission state gives, naming the location, so
/// the person is offered the approval its runs need. One whose file puts nothing there still needs
/// none.
#[test]
fn a_file_that_puts_its_runs_in_a_protected_location_needs_approval() {
    let world = asking();
    let documents = world.home.join("Documents/reports");
    let program = world.home.join("Desktop/tool");
    executable(&program, "#!/bin/sh\n");
    let fixing: Vec<(&str, String, Value)> = vec![
        (
            "an absolute cwd",
            working_in(&documents.display().to_string()),
            json!({"reason": "never_approved", "location": "documents", "named_by": "working_directory"}),
        ),
        (
            "a workspace cwd",
            working_in("{workspace: home, path: Documents/reports}"),
            json!({"reason": "never_approved", "location": "documents", "named_by": "working_directory"}),
        ),
        (
            "a workspace cwd in another case",
            working_in("{workspace: home, path: documents}"),
            json!({"reason": "never_approved", "location": "documents", "named_by": "working_directory"}),
        ),
        (
            "a workspace cwd in another app's data",
            working_in("{workspace: home, path: Library/Containers/com.example.notes/Data}"),
            json!({"reason": "never_approved", "location": "app_containers", "named_by": "working_directory"}),
        ),
        (
            "an absolute executable",
            running(&program),
            json!({"reason": "never_approved", "location": "desktop", "named_by": "executable"}),
        ),
        (
            "a path default",
            defaulting_to(&world.home.join("Downloads/report.pdf")),
            json!({"reason": "never_approved", "location": "downloads", "named_by": "input", "input": "word"}),
        ),
        (
            "a path default in data apps share",
            defaulting_to(
                &world
                    .home
                    .join("Library/Group Containers/group.example.notes/notes.db"),
            ),
            json!({"reason": "never_approved", "location": "app_group_containers", "named_by": "input", "input": "word"}),
        ),
    ];
    for (what, text, details) in &fixing {
        assert!(
            overcoil_format::parse(text.as_bytes()).command.is_some(),
            "{what}"
        );
        assert_eq!(world.needs(text), Some(true), "{what}");
        assert_eq!(
            refusal_details(&world, text, &word_default(text)),
            ("not_approved".to_owned(), details.clone()),
            "{what}"
        );
    }

    // A version 2 parameter whose every `within` root is protected: every value it binds is.
    let filed = within(&["{workspace: home, path: Documents}", "/Volumes/Archive"]);
    assert!(
        overcoil_format::parse_document(filed.as_bytes())
            .document
            .is_some()
    );
    assert_eq!(world.needs(&filed), Some(true), "every root protected");
    let mut bound = Bound::new();
    bound.insert(
        "file".to_owned(),
        BoundInput {
            value: InputValue::Text(documents.join("a.txt").to_string_lossy().into_owned()),
            sensitive: false,
            defaulted: false,
        },
    );
    assert_eq!(
        refusal_details(&world, &filed, &bound),
        (
            "not_approved".to_owned(),
            json!({"reason": "never_approved", "location": "documents", "named_by": "input", "input": "file"})
        ),
        "a value within a protected root"
    );

    // Nothing the file fixes is protected: it still needs no approval and runs without one.
    let plain: Vec<(&str, String)> = vec![
        ("an unprotected cwd", base()),
        (
            "a folder beside a protected one",
            working_in("{workspace: home, path: Documents2}"),
        ),
        (
            "a default outside every location",
            defaulting_to(Path::new("/tmp/report.pdf")),
        ),
    ];
    for (what, text) in &plain {
        assert_eq!(world.needs(text), Some(false), "{what}");
        assert!(
            world
                .evaluate_with(text, &word_default(text), true, None)
                .unwrap()
                .without_approval,
            "{what}"
        );
    }
    let mixed = within(&["{workspace: home, path: Documents}", "/tmp"]);
    assert_eq!(
        world.needs(&mixed),
        Some(false),
        "a root outside every location"
    );

    // Once approved, a command that fixes a protected location runs under its admission.
    let mut world = world;
    world.grant = FullDiskAccess::Granted;
    let text = working_in("{workspace: home, path: Documents/reports}");
    world.admit(&text);
    let prepared = world.evaluate(&text).unwrap();
    assert!(!prepared.without_approval);
    assert!(prepared.invocation.generation.is_some());
}

/// The bound inputs a run of `text` takes with nothing supplied: `word`\u{2019}s default, whatever
/// its type.
#[cfg(test)]
fn word_default(text: &str) -> Bound {
    let default = text
        .split("    default: ")
        .nth(1)
        .and_then(|rest| rest.lines().next())
        .unwrap_or("hello");
    let mut bound = Bound::new();
    bound.insert(
        "word".to_owned(),
        BoundInput {
            value: InputValue::Text(default.to_owned()),
            sensitive: false,
            defaulted: true,
        },
    );
    bound
}

/// A program named by its full path inside an application bundle Overcoil\u{2019}s team signed is
/// fixed by the file too, while the bundled Bash, run from its copy, isn\u{2019}t.
#[test]
fn a_file_that_names_a_program_inside_an_overcoil_bundle_needs_approval() {
    let world = asking();
    let base_dir = world.temp.root.parent().unwrap().to_path_buf();
    let helper = base_dir.join("Overcoil.app/Contents/Helpers/overcoil");
    executable(&helper, "#!/bin/sh\n");
    assert_eq!(world.needs(&running(&helper)), Some(true));
    assert_eq!(world.refusal(&running(&helper)), never_approved());
    assert_eq!(
        world.needs(&running(&world.bash_dir.join("bash"))),
        Some(false)
    );
}

#[cfg(test)]
async fn serving(temp: &Temp) -> (overcoil_runtime::serve::Running, Arc<FakeUnapproved>) {
    let fake = FakeUnapproved::new();
    let mut config = temp.config();
    config.unapproved = Some(Arc::clone(&fake) as Arc<dyn overcoil_runtime::unapproved::Platform>);
    (start(config).await.unwrap(), fake)
}

#[cfg(test)]
async fn request(
    client: &mut Client,
    command: &str,
    id: &str,
) -> overcoil_protocol::envelope::Response {
    client
        .call(
            "run.request",
            json!({"command": command, "inputs": {}, "expected_schema_digest": null}),
            Some(id),
        )
        .await
}

#[tokio::test]
async fn a_run_without_approval_is_started_disclaimed_and_recorded_with_no_admission() {
    let temp = Temp::new();
    temp.write_command("base", &base_command());
    {
        let mut store = temp.open_store();
        temp.register_root(&mut store);
    }
    let (running, fake) = serving(&temp).await;
    let mut client = Client::connect(&running.protocol_socket()).await;
    client.authenticate(&temp.credential()).await;
    // `command.list` says it needs no approval, as the gate is about to find.
    let listing = client
        .call("command.list", json!({}), None)
        .await
        .result
        .unwrap();
    assert_eq!(listing["items"][0]["needs_approval"], json!(false));

    let preview = client
        .call(
            "run.preview",
            json!({"command": "base-command", "inputs": {}}),
            None,
        )
        .await
        .result
        .unwrap();
    let gate = |name: &str| {
        preview["gates"]
            .as_array()
            .unwrap()
            .iter()
            .find(|gate| gate["gate"] == name)
            .unwrap()["status"]
            .clone()
    };
    assert_eq!(gate("admission"), "pass");
    assert_eq!(gate("invocation"), "pass");
    assert_eq!(preview["confirmation"], "none", "it starts at once");

    let requested = request(&mut client, "base-command", "w-1").await;
    let run_id = requested.result.unwrap()["run_id"]
        .as_str()
        .unwrap()
        .to_owned();
    let run = client.wait_for_run(&run_id).await;
    assert_eq!(run["state"], "succeeded", "{run:?}");
    assert_eq!(
        run["admission"],
        Value::Null,
        "the record says it had no approval"
    );
    assert_eq!(run["policy"], "allow_scoped");
    assert_eq!(run["scope_kind"], "any_valid");
    assert_eq!(fake.started(), [PathBuf::from("/usr/bin/printf")]);
    running.stop().await;
}

/// A command\u{2019}s own privacy identity end to end (decision 0028): its first run without
/// approval makes its bundle under the support folder and starts from the clone inside it, a
/// later revision runs from the same bundle, a second command from a bundle of its own, and
/// archiving the command removes its bundle and the privacy records macOS keeps for its
/// identifier, so the restored command starts from a bundle made afresh.
#[tokio::test]
async fn each_command_runs_without_approval_from_its_own_bundle_until_it_is_archived() {
    let temp = Temp::new();
    let bash_dir = temp
        .root
        .parent()
        .unwrap()
        .join("Overcoil.app/Contents/Resources/bash");
    executable(&bash_dir.join("bash"), "#!/bin/sh\nprintf done\n");
    let bash = |id_suffix: &str, name: &str| {
        String::from_utf8(support::variant(id_suffix, name, "[]"))
            .unwrap()
            .replace(
                "```argv\n[]\n```",
                "```bash\nprintf '%s' \"$OC_PARAM_WORD\"\n```",
            )
    };
    let first = bash("2c1d", "first-command");
    let second = bash("0099", "second-command");
    temp.write_command("first", first.as_bytes());
    temp.write_command("second", second.as_bytes());
    {
        let mut store = temp.open_store();
        temp.register_root(&mut store);
    }
    let fake = FakeUnapproved::new();
    let watcher = support::FakeWatcher::new();
    let mut config = temp.config();
    config.bash_dir = Some(bash_dir);
    config.watcher = watcher.clone();
    config.unapproved = Some(Arc::clone(&fake) as Arc<dyn overcoil_runtime::unapproved::Platform>);
    let running = start(config).await.unwrap();
    let mut client = Client::connect(&running.protocol_socket()).await;
    client.authenticate(&temp.credential()).await;
    let commands = temp.support.join("bash/commands");
    let first_id = command_id(&first);
    let second_id = command_id(&second);
    let program = |id: &str| commands.join(format!("{id}.app/Contents/MacOS/bash"));
    assert!(!commands.join(format!("{first_id}.app")).exists());

    async fn run(client: &mut Client, command: &str, id: &str) {
        let requested = request(client, command, id).await;
        let run_id = requested
            .result
            .unwrap_or_else(|| panic!("{:?}", requested.error))["run_id"]
            .as_str()
            .unwrap()
            .to_owned();
        let run = client.wait_for_run(&run_id).await;
        assert_eq!(run["state"], "succeeded", "{run:?}");
        assert_eq!(run["admission"], Value::Null);
    }
    run(&mut client, "first-command", "i-1").await;
    assert_eq!(fake.started(), [program(&first_id)]);
    let plist = commands.join(format!("{first_id}.app/Contents/Info.plist"));
    assert_eq!(
        fs::read_to_string(&plist).unwrap(),
        overcoil_runtime::unapproved::info_plist(&first_id, "first-command")
    );

    // A later revision of the same command, which an agent may write without approval, runs
    // from the same bundle; another command from its own.
    let revised = first.replace("printf '%s'", "printf '[%s]'");
    support::file_schedules::serve(&temp, &watcher, &mut client, "first", revised.as_bytes()).await;
    run(&mut client, "first-command", "i-2").await;
    run(&mut client, "second-command", "i-3").await;
    assert_eq!(
        fake.started(),
        [program(&first_id), program(&first_id), program(&second_id)]
    );

    // Archiving removes the bundle and its records; the other command's stays.
    let mut app = Client::connect(&running.approval_socket()).await;
    assert!(app.hello().await.ok);
    let archived = app
        .call(
            "decision.archive_command",
            json!({"command_id": first_id, "full_file_revision": overcoil_format::full_file_revision(revised.as_bytes())}),
            None,
        )
        .await;
    assert!(archived.ok, "{:?}", archived.error);
    assert!(!commands.join(format!("{first_id}.app")).exists());
    assert!(!commands.join(format!(".removing/{first_id}.app")).exists());
    assert_eq!(
        *fake.forgotten.lock().unwrap(),
        [(
            commands.join(format!(".removing/{first_id}.app")),
            format!("dev.overcoil.run.{first_id}")
        )]
    );
    assert!(program(&second_id).exists());

    // Restored, it starts afresh: a new bundle on its next run.
    let issued = app
        .call(
            "decision.challenge",
            json!({"restore_command": {"command_id": first_id}}),
            None,
        )
        .await
        .result
        .unwrap();
    let restored = app
        .call(
            "decision.restore_command",
            json!({"command_id": first_id, "presence": answering(&issued["challenge"])}),
            None,
        )
        .await;
    assert!(restored.ok, "{:?}", restored.error);
    let shown = tokio::time::timeout(support::BOUND, async {
        loop {
            let listed = client
                .call("command.list", json!({}), None)
                .await
                .result
                .unwrap();
            if listed["items"]
                .as_array()
                .unwrap()
                .iter()
                .any(|item| item["name"] == "first-command")
            {
                return;
            }
            tokio::time::sleep(std::time::Duration::from_millis(25)).await;
        }
    })
    .await;
    assert!(shown.is_ok(), "the restored command is served");
    run(&mut client, "first-command", "i-4").await;
    assert_eq!(fake.started().last(), Some(&program(&first_id)));
    assert_eq!(fake.forgotten.lock().unwrap().len(), 1);
    running.stop().await;
}

/// The owner\u{2019}s fix, end to end over the real sockets: a command whose `cwd` is in a protected
/// location is proposed, reported as needing approval, refused naming the location, approved by the
/// person with presence, and then runs under its approval with the grant, never disclaimed; one
/// whose `cwd` is unprotected still needs none. The home folder is the test\u{2019}s own.
#[tokio::test]
async fn a_command_working_in_a_protected_folder_is_approved_with_presence_and_then_runs() {
    let temp = Temp::new();
    let person = temp.person();
    let text = working_in("{workspace: home, path: Documents/reports}");
    temp.write_command("base", text.as_bytes());
    temp.write_command(
        "plain",
        &support::variant(
            "0098",
            "plain",
            "[\"/usr/bin/printf\", \"%s\", {\"param\": \"word\"}]",
        ),
    );
    {
        let mut store = temp.open_store();
        temp.register_root(&mut store);
        ask_for_access(&mut store);
    }
    let fake = FakeUnapproved::new();
    let mut config = temp.config();
    config.unapproved = Some(Arc::clone(&fake) as Arc<dyn overcoil_runtime::unapproved::Platform>);
    config.access = support::FakeAccess::answering(FullDiskAccess::Granted);
    config.login_user = Some(person.clone());
    let running = start(config).await.unwrap();
    let mut client = Client::connect(&running.protocol_socket()).await;
    client.authenticate(&temp.credential()).await;

    let listed = |listing: &serde_json::Map<String, Value>, name: &str, member: &str| {
        listing["items"]
            .as_array()
            .unwrap()
            .iter()
            .find(|item| item["name"] == name)
            .unwrap()[member]
            .clone()
    };
    let listing = client
        .call("command.list", json!({}), None)
        .await
        .result
        .unwrap();
    assert_eq!(
        listed(&listing, "base-command", "needs_approval"),
        json!(true)
    );
    assert_eq!(
        listed(&listing, "base-command", "review_state"),
        json!("proposed")
    );
    assert_eq!(listed(&listing, "plain", "needs_approval"), json!(false));

    let preview = client
        .call(
            "run.preview",
            json!({"command": "base-command", "inputs": {}}),
            None,
        )
        .await
        .result
        .unwrap();
    let admission = preview["gates"]
        .as_array()
        .unwrap()
        .iter()
        .find(|gate| gate["gate"] == "admission")
        .unwrap()
        .clone();
    assert_eq!(admission["status"], "fail");
    assert_eq!(admission["code"], "not_approved");
    assert_eq!(
        admission["details"],
        json!({"reason": "never_approved", "location": "documents", "named_by": "working_directory"})
    );
    assert_eq!(
        preview["confirmation"],
        Value::Null,
        "no run is known to start"
    );
    let refused = request(&mut client, "base-command", "p-1")
        .await
        .error
        .unwrap();
    assert_eq!(refused.code, "not_approved");
    assert_eq!(refused.details["location"], "documents");
    assert!(fake.started().is_empty());

    // The person approves it in the app, with presence.
    let mut app = Client::connect(&running.approval_socket()).await;
    assert!(app.hello().await.ok);
    let decision = support::file_schedules::present_decision(&mut app, &command_id(&text)).await;
    let bare = app
        .call(
            "decision.admit",
            json!({"decision": decision, "presence": null}),
            None,
        )
        .await;
    assert_eq!(bare.error.unwrap().code, "presence_required");
    let admitted = support::file_schedules::approve_present(&mut app, &command_id(&text)).await;
    assert!(admitted.ok, "{:?}", admitted.error);

    let listing = client
        .call("command.list", json!({}), None)
        .await
        .result
        .unwrap();
    assert_eq!(
        listed(&listing, "base-command", "review_state"),
        json!("approved")
    );
    let requested = request(&mut client, "base-command", "p-2").await;
    let run_id = requested
        .result
        .unwrap_or_else(|| panic!("{:?}", requested.error))["run_id"]
        .as_str()
        .unwrap()
        .to_owned();
    let run = client.wait_for_run(&run_id).await;
    assert_eq!(run["state"], "succeeded", "{run:?}");
    assert_ne!(run["admission"], Value::Null, "it ran under its approval");
    assert!(
        fake.started().is_empty(),
        "an approved run is never disclaimed"
    );

    // The unprotected command still runs without approval.
    let requested = request(&mut client, "plain", "p-3").await;
    let run_id = requested
        .result
        .unwrap_or_else(|| panic!("{:?}", requested.error))["run_id"]
        .as_str()
        .unwrap()
        .to_owned();
    let run = client.wait_for_run(&run_id).await;
    assert_eq!(run["state"], "succeeded", "{run:?}");
    assert_eq!(run["admission"], Value::Null);
    assert_eq!(fake.started().len(), 1);
    running.stop().await;
}

/// `ARCHITECTURE.md` §10.2: a client's claim never makes a command count as one that needs none, and
/// a refused run starts nothing.
#[tokio::test]
async fn a_command_with_a_secret_reference_is_refused_and_starts_nothing() {
    let temp = Temp::new();
    let text = base().replace(
        "timeout_seconds: 10\n",
        "timeout_seconds: 10\nenv:\n  TOKEN: {secret: token}\n",
    );
    temp.write_command("base", text.as_bytes());
    {
        let mut store = temp.open_store();
        temp.register_root(&mut store);
        ask_for_access(&mut store);
    }
    let (running, fake) = serving(&temp).await;
    let mut client = Client::connect(&running.protocol_socket()).await;
    client.authenticate(&temp.credential()).await;
    let refused = request(&mut client, "base-command", "w-2").await;
    let error = refused.error.unwrap();
    assert_eq!(error.code, "not_approved");
    assert_eq!(error.details["reason"], "never_approved");
    assert!(fake.started().is_empty());
    running.stop().await;
}

/// Decision 0065: while a command's bundle can't be signed, `command.list` says a `bash` command
/// needs approval and its run is refused with `not_approved`, saying why, and starts nothing. Once
/// one can be, the next run needs none.
#[tokio::test]
async fn a_bash_run_whose_bundle_cant_be_signed_is_refused_until_one_can() {
    let temp = Temp::new();
    let text = base().replace(
        "```argv\n[\"/usr/bin/printf\", \"%s\", {\"param\": \"word\"}]\n```",
        "```bash\nprintf '%s' \"$OC_PARAM_WORD\"\n```",
    );
    temp.write_command("base", text.as_bytes());
    {
        let mut store = temp.open_store();
        temp.register_root(&mut store);
    }
    let bash_dir = temp.root.parent().unwrap().join("refused-bundle-bash");
    executable(&bash_dir.join("bash"), "#!/bin/sh\nprintf done\n");
    let fake = FakeUnapproved::new();
    fake.signing_fails
        .store(true, std::sync::atomic::Ordering::SeqCst);
    let mut config = temp.config();
    config.bash_dir = Some(bash_dir);
    config.unapproved = Some(Arc::clone(&fake) as Arc<dyn overcoil_runtime::unapproved::Platform>);
    let running = start(config).await.unwrap();
    let mut client = Client::connect(&running.protocol_socket()).await;
    client.authenticate(&temp.credential()).await;
    let listing = client
        .call("command.list", json!({}), None)
        .await
        .result
        .unwrap();
    assert_eq!(listing["items"][0]["needs_approval"], json!(true));
    let refused = request(&mut client, "base-command", "w-refused-bundle").await;
    let error = refused.error.unwrap();
    assert_eq!(error.code, "not_approved");
    assert_eq!(error.details["reason"], "never_approved");
    assert!(
        error.message.contains("own copy of Bash"),
        "{}",
        error.message
    );
    assert!(fake.started().is_empty());
    assert!(
        !temp.support.join("bash/commands").exists() || {
            fs::read_dir(temp.support.join("bash/commands"))
                .unwrap()
                .flatten()
                .all(|entry| entry.file_name() == ".removing")
        }
    );
    fake.signing_fails
        .store(false, std::sync::atomic::Ordering::SeqCst);
    let requested = request(&mut client, "base-command", "w-signed-bundle").await;
    let result = requested
        .result
        .unwrap_or_else(|| panic!("{:?}", requested.error));
    let run = client
        .wait_for_run(result["run_id"].as_str().unwrap())
        .await;
    assert_eq!(run["state"], "succeeded", "{run:?}");
    assert_eq!(run["admission"], Value::Null);
    assert_eq!(fake.started().len(), 1);
    let listing = client
        .call("command.list", json!({}), None)
        .await
        .result
        .unwrap();
    assert_eq!(listing["items"][0]["needs_approval"], json!(false));
    running.stop().await;
}

#[tokio::test]
async fn a_touch_id_run_without_approval_waits_for_the_persons_touch_id() {
    let temp = Temp::new();
    temp.write_command("base", &touch_id(base_command()));
    {
        let mut store = temp.open_store();
        temp.register_root(&mut store);
    }
    let (running, fake) = serving(&temp).await;
    let mut client = Client::connect(&running.protocol_socket()).await;
    client.authenticate(&temp.credential()).await;
    let preview = client
        .call(
            "run.preview",
            json!({"command": "base-command", "inputs": {}}),
            None,
        )
        .await
        .result
        .unwrap();
    assert_eq!(
        preview["confirmation"], "touch_id",
        "the preview says it will wait"
    );
    let requested = request(&mut client, "base-command", "w-3").await;
    let result = requested.result.unwrap();
    assert_eq!(result["state"], "awaiting_confirmation");
    let run_id = result["run_id"].as_str().unwrap().to_owned();
    assert!(fake.started().is_empty());

    let mut app = Client::connect(&running.approval_socket()).await;
    assert!(app.hello().await.ok);
    // A confirmation without the assertion its challenge binds is refused.
    let pending = app
        .call("run.pending", json!({}), None)
        .await
        .result
        .unwrap();
    let fingerprint = pending["runs"][0]["invocation_fingerprint"].clone();
    let bare = app.confirm_with(&run_id, &fingerprint, Value::Null).await;
    assert_eq!(bare.error.unwrap().code, "presence_required");
    let issued = app
        .run_challenge(&run_id, &fingerprint)
        .await
        .result
        .unwrap();
    let confirmed = app
        .confirm_with(&run_id, &fingerprint, answering(&issued["challenge"]))
        .await;
    assert!(confirmed.ok, "{:?}", confirmed.error);
    let run = client.wait_for_run(&run_id).await;
    assert_eq!(run["state"], "succeeded", "{run:?}");
    assert_eq!(fake.started().len(), 1);
    running.stop().await;
}

/// The owner's decision, through the approval endpoint: after Decline, a run of the declined
/// version is refused with `rejected` and starts nothing; the agent's next version runs.
#[tokio::test]
async fn a_version_the_person_declined_is_refused_until_the_file_changes() {
    let temp = Temp::new();
    temp.write_command("base", &base_command());
    {
        let mut store = temp.open_store();
        temp.register_root(&mut store);
    }
    let (running, fake) = serving(&temp).await;
    let mut app = Client::connect(&running.approval_socket()).await;
    assert!(app.hello().await.ok);
    let declined = app
        .call(
            "decision.reject",
            json!({"command_id": command_id(&base()), "note": "Not this one."}),
            None,
        )
        .await;
    assert!(declined.ok, "{:?}", declined.error);
    let mut client = Client::connect(&running.protocol_socket()).await;
    client.authenticate(&temp.credential()).await;
    let refused = request(&mut client, "base-command", "d-1").await;
    let error = refused.error.unwrap();
    assert_eq!(error.code, "not_approved");
    assert_eq!(error.details["reason"], "rejected");
    assert!(fake.started().is_empty());

    // The agent's next version, served by a runtime that reads the file again.
    running.stop().await;
    let edited = base().replace("\"%s\"", "\"%s\\n\"");
    temp.write_command("base", edited.as_bytes());
    let (running, fake) = serving(&temp).await;
    let mut client = Client::connect(&running.protocol_socket()).await;
    client.authenticate(&temp.credential()).await;
    let requested = request(&mut client, "base-command", "d-2").await;
    let run_id = requested
        .result
        .unwrap_or_else(|| panic!("{:?}", requested.error))["run_id"]
        .as_str()
        .unwrap()
        .to_owned();
    let run = client.wait_for_run(&run_id).await;
    assert_eq!(run["state"], "succeeded", "{run:?}");
    assert_eq!(fake.started().len(), 1);
    running.stop().await;
}

/// The owner's decision: a command that needs no approval has its saved examples verified
/// without approval, each case run started like its runs, through the disclaimed spawn.
#[tokio::test]
async fn a_command_that_needs_no_approval_has_its_examples_verified_without_approval() {
    let temp = Temp::new();
    let script = r#"printf '{"overcoil_result":1,"status":"complete","findings":{"word":"%s"}}' "$1" > "$OC_RESULT""#;
    let argv =
        serde_json::to_string(&json!(["/bin/sh", "-c", script, "sh", {"param": "word"}])).unwrap();
    temp.write_command("checked", &support::variant("0099", "checked", &argv));
    {
        let mut store = temp.open_store();
        temp.register_root(&mut store);
    }
    let (running, fake) = serving(&temp).await;
    let mut client = Client::connect(&running.protocol_socket()).await;
    client.authenticate(&temp.credential()).await;
    let example = json!({
        "overcoil_example": 1,
        "params": {"word": "seen"},
        "expect": [{"check": "equals", "path": "/findings/word", "value": "seen"}]
    });
    let put = client
        .call(
            "example.put",
            json!({
                "command": "checked",
                "case": "prints",
                "expected_examples_revision": null,
                "files": [{"path": "example.json", "encoding": "utf8", "content": example.to_string()}]
            }),
            Some("e-1"),
        )
        .await;
    assert!(put.ok, "{:?}", put.error);
    let requested = client
        .call(
            "verify.request",
            json!({"command": "checked", "cases": [], "expected_revision": null}),
            Some("v-1"),
        )
        .await;
    let result = requested
        .result
        .unwrap_or_else(|| panic!("{:?}", requested.error));
    let verification_id = result["verification_id"].as_str().unwrap().to_owned();
    let settled = client.wait_for_verification(&verification_id).await;
    assert_eq!(settled["state"], "passed", "{settled:?}");
    assert_eq!(settled["record"]["state"], "passed", "{settled:?}");
    let started = fake.started();
    assert!(!started.is_empty());
    assert!(
        started
            .iter()
            .all(|program| program == Path::new("/bin/sh"))
    );
    running.stop().await;
}

/// Condition 8 over the real sockets (`spec/policy/approval.md`, agents the person allows): an
/// agent host connected before the grant existed, which holds none, is refused a command that
/// needs no approval, as its preview forecasts, with a refusal that names Connections, while the
/// command-line tool runs it; it can't ask for the grant; the person allows it with presence in
/// Connections, and its runs then start without approval; a withdrawal refuses them again.
#[tokio::test]
async fn an_agent_host_connected_before_the_grant_runs_without_approval_once_the_person_allows_it()
{
    let temp = Temp::new();
    temp.write_command("base", &base_command());
    let credential = {
        let mut store = temp.open_store();
        temp.register_root(&mut store);
        support::enroll_agent_host(&mut store, false)
    };
    let (running, fake) = serving(&temp).await;
    let mut agent = Client::connect(&running.protocol_socket()).await;
    assert!(agent.authenticate(&credential).await.ok);
    let mut app = Client::connect(&running.approval_socket()).await;
    assert!(app.hello().await.ok);

    // The command itself needs no approval, whoever asks.
    let listing = agent
        .call("command.list", json!({}), None)
        .await
        .result
        .unwrap();
    assert_eq!(listing["items"][0]["needs_approval"], json!(false));
    let preview = agent
        .call(
            "run.preview",
            json!({"command": "base-command", "inputs": {}}),
            None,
        )
        .await
        .result
        .unwrap();
    let admission = preview["gates"]
        .as_array()
        .unwrap()
        .iter()
        .find(|gate| gate["gate"] == "admission")
        .unwrap()
        .clone();
    assert_eq!(admission["status"], "fail", "{admission}");
    assert_eq!(admission["code"], "not_approved", "{admission}");
    assert_eq!(
        admission["details"]["reason"], "client_not_allowed",
        "{admission}"
    );

    let refused = request(&mut agent, "base-command", "agent-1").await;
    let error = refused.error.unwrap();
    assert_eq!(error.code, "not_approved");
    assert_eq!(error.details["reason"], "client_not_allowed");
    assert!(error.message.contains("Connections"), "{}", error.message);
    // Reviewing the command lifts nothing, so the next step is the Connections window.
    let next = error.next_step.unwrap();
    assert_eq!(next.action, "open_app");
    assert!(next.text.contains("Connections window"), "{}", next.text);
    assert!(fake.started().is_empty(), "nothing started");
    // The problem the refusal leaves gives the same next step.
    let problems = agent
        .call("problem.list", json!({"kinds": ["run_rejected"]}), None)
        .await
        .result
        .unwrap();
    let problem = &problems["items"][0];
    assert_eq!(problem["reason"], "client_not_allowed", "{problem}");
    assert_eq!(problem["next_step"]["action"], "open_app", "{problem}");
    assert_eq!(problem["next_step"]["text"], next.text, "{problem}");

    // It can't ask for the grant: only the person turns it on.
    let asked = agent
        .call(
            "request.create",
            json!({"kind": "grant_capability",
                   "decision": {"principal_id": support::AGENT_HOST,
                                "capability": "runs.without_approval"}}),
            Some("agent-ask"),
        )
        .await;
    let asked = asked.error.unwrap();
    assert_eq!(
        (asked.code.as_str(), asked.field.as_deref()),
        ("invalid_params", Some("/params/decision"))
    );

    // The command-line tool reads no grant.
    let mut local = Client::connect(&running.protocol_socket()).await;
    local.authenticate(&temp.credential()).await;
    let run_id = request(&mut local, "base-command", "local-1")
        .await
        .result
        .unwrap()["run_id"]
        .as_str()
        .unwrap()
        .to_owned();
    assert_eq!(local.wait_for_run(&run_id).await["state"], "succeeded");

    // The person allows it in Connections, with presence.
    let decision =
        json!({"principal_id": support::AGENT_HOST, "capability": "runs.without_approval"});
    let bare = app
        .call(
            "decision.grant_capability",
            json!({"decision": decision, "presence": null}),
            None,
        )
        .await;
    assert_eq!(bare.error.unwrap().code, "presence_required");
    let issued = app
        .call(
            "decision.challenge",
            json!({"grant_capability": decision}),
            None,
        )
        .await
        .result
        .unwrap();
    let granted = app
        .call(
            "decision.grant_capability",
            json!({"decision": decision, "presence": answering(&issued["challenge"])}),
            None,
        )
        .await;
    assert!(granted.ok, "{:?}", granted.error);

    let run_id = request(&mut agent, "base-command", "agent-2")
        .await
        .result
        .unwrap()["run_id"]
        .as_str()
        .unwrap()
        .to_owned();
    let run = agent.wait_for_run(&run_id).await;
    assert_eq!(run["state"], "succeeded", "{run:?}");
    assert_eq!(run["admission"], Value::Null);
    assert_eq!(
        fake.started().len(),
        2,
        "the tool's run and the agent's, each disclaimed"
    );

    let withdrawn = app
        .call("decision.withdraw_capability", decision.clone(), None)
        .await;
    assert!(withdrawn.ok, "{:?}", withdrawn.error);
    let refused = request(&mut agent, "base-command", "agent-3").await;
    assert_eq!(
        refused.error.unwrap().details["reason"],
        "client_not_allowed"
    );
    running.stop().await;
}

/// The first-run example runs without approval as soon as setup writes it.
#[tokio::test]
async fn the_first_run_example_runs_without_approval() {
    let temp = Temp::new();
    let (running, fake) = serving(&temp).await;
    let mut app = Client::connect(&running.approval_socket()).await;
    assert!(app.hello().await.ok);
    let folder = temp.root.parent().unwrap().join("Overcoil Commands");
    let decision = json!({"name": "commands", "path": folder, "create": true});
    let issued = app
        .call(
            "decision.challenge",
            json!({"register_root": decision}),
            None,
        )
        .await
        .result
        .unwrap();
    let registered = app
        .call(
            "decision.register_root",
            json!({"root_id": issued["payload"]["root_id"], "decision": decision,
                "example": true, "presence": answering(&issued["challenge"])}),
            None,
        )
        .await;
    assert!(registered.ok, "{:?}", registered.error);

    let mut client = Client::connect(&running.protocol_socket()).await;
    client.authenticate(&temp.credential()).await;
    let requested = request(&mut client, "commands/print-message", "w-4").await;
    let result = requested
        .result
        .unwrap_or_else(|| panic!("{:?}", requested.error));
    let run_id = result["run_id"].as_str().unwrap().to_owned();
    let run = client.wait_for_run(&run_id).await;
    assert_eq!(run["state"], "succeeded", "{run:?}");
    assert_eq!(run["admission"], Value::Null);
    assert_eq!(fake.started(), [PathBuf::from("/usr/bin/printf")]);
    running.stop().await;
}

/// The platform's part of a run without approval on this Mac. A run is started through the real
/// disclaimed spawn, and the kernel's record says it and everything below it are their own
/// responsibility, not the runtime's; the real platform's signatures place the copy of the Bash
/// and refuse a disposable protected path, a folder named `Documents` in a home folder the test
/// makes. Nothing reads inside a protected location, so the privacy checks are never reached and
/// the privacy database is never written: macOS's own refusal of a disclaimed read is the
/// owner's release-walk run.
#[cfg(target_os = "macos")]
mod macos {
    use super::*;

    fn pids(file: &Path) -> Option<(u32, u32)> {
        let text = fs::read_to_string(file).ok()?;
        let mut lines = text.lines();
        let child = lines.next()?.parse().ok()?;
        let grandchild = lines.next()?.parse().ok()?;
        Some((child, grandchild))
    }

    #[tokio::test]
    #[ignore = "macOS integration test: starts a run through the platform's disclaimed spawn; run with make test-macos"]
    async fn a_run_without_approval_and_what_it_starts_are_their_own_responsible_processes() {
        let platform = overcoil_runtime::platform::unapproved()
            .expect("this macOS release can start a process with its responsibility disclaimed");
        let temp = Temp::new();
        let written = temp.root.parent().unwrap().join("pids");
        let script = format!(
            "echo $$ > {path}.tmp; /bin/sleep 60 & echo $! >> {path}.tmp; mv {path}.tmp {path}; wait",
            path = written.display()
        );
        let text = base().replace(
            "[\"/usr/bin/printf\", \"%s\", {\"param\": \"word\"}]",
            &format!(
                "[\"/bin/sh\", \"-c\", {}]",
                serde_json::to_string(&script).unwrap()
            ),
        );
        temp.write_command("base", text.as_bytes());
        {
            let mut store = temp.open_store();
            temp.register_root(&mut store);
        }
        let mut config = temp.config();
        config.unapproved = Some(platform);
        let running = start(config).await.unwrap();
        let mut client = Client::connect(&running.protocol_socket()).await;
        client.authenticate(&temp.credential()).await;
        let requested = request(&mut client, "base-command", "m-1").await;
        let run_id = requested
            .result
            .unwrap_or_else(|| panic!("{:?}", requested.error))["run_id"]
            .as_str()
            .unwrap()
            .to_owned();
        let deadline = std::time::Instant::now() + support::BOUND;
        let (child, grandchild) = loop {
            if let Some(found) = pids(&written) {
                break found;
            }
            assert!(
                std::time::Instant::now() < deadline,
                "the run never started"
            );
            tokio::time::sleep(std::time::Duration::from_millis(20)).await;
        };
        let own = std::process::id();
        assert_ne!(
            overcoil_runtime::platform::responsible_pid(own),
            Some(child)
        );
        assert_eq!(
            overcoil_runtime::platform::responsible_pid(child),
            Some(child),
            "the run is its own responsible process"
        );
        assert_eq!(
            overcoil_runtime::platform::responsible_pid(grandchild),
            Some(child),
            "what the run starts inherits it"
        );
        let cancelled = client
            .call("run.cancel", json!({"run_id": run_id}), None)
            .await;
        assert!(cancelled.ok, "{:?}", cancelled.error);
        let run = client.wait_for_run(&run_id).await;
        assert_eq!(run["state"], "cancelled", "{run:?}");
        assert_eq!(run["admission"], Value::Null);
        running.stop().await;
    }

    #[test]
    #[ignore = "macOS integration test: reads code signatures through the Security framework; run with make test-macos"]
    fn the_platform_places_the_copy_and_the_commands_bundle_and_refuses_a_disposable_protected_path()
     {
        let mut world = world();
        let bash_dir = world.temp.root.parent().unwrap().join("bundled-bash");
        fs::create_dir_all(&bash_dir).unwrap();
        fs::copy("/bin/bash", bash_dir.join("bash")).unwrap();
        world.bash_dir = bash_dir.clone();
        world.starter = Starter::new(
            overcoil_runtime::platform::unapproved().unwrap(),
            &world.temp.support,
            Some(&bash_dir),
        );
        let copy = world.temp.support.join("bash/bash");
        let id = command_id(&base());
        let bundle = world.temp.support.join(format!("bash/commands/{id}.app"));
        let clone = bundle.join("Contents/MacOS/bash");
        let bash = base().replace(
            "```argv\n[\"/usr/bin/printf\", \"%s\", {\"param\": \"word\"}]\n```",
            "```bash\nprintf '%s' \"$OC_PARAM_WORD\"\n```",
        );
        assert_eq!(world.evaluate(&bash).unwrap().executable, clone);
        // The copy keeps the bundled Bash's signature; the bundle is signed ad hoc as a whole, and
        // never started here.
        let code = |path: &Path| overcoil_platform_macos::peer::verified_code(path).unwrap();
        let bundled = code(&bash_dir.join("bash"));
        assert!(bundled.code_directory_hash.is_some());
        assert_eq!(code(&copy), bundled);
        let signed = code(&bundle);
        assert_eq!(
            signed.signing.identifier,
            Some(format!("dev.overcoil.run.{id}"))
        );
        assert_eq!(signed.signing.team, None);
        assert_ne!(signed.code_directory_hash, bundled.code_directory_hash);
        assert_eq!(
            fs::read_to_string(bundle.join("Contents/Info.plist")).unwrap(),
            overcoil_runtime::unapproved::info_plist(&id, "base-command")
        );
        // A new runtime signs the same bundle to the same hash, so it keeps the one there.
        let inode = |path: &Path| std::os::unix::fs::MetadataExt::ino(&fs::metadata(path).unwrap());
        let kept = inode(&clone);
        world.starter = Starter::new(
            overcoil_runtime::platform::unapproved().unwrap(),
            &world.temp.support,
            Some(&bash_dir),
        );
        assert_eq!(world.evaluate(&bash).unwrap().executable, clone);
        assert_eq!(inode(&clone), kept);
        // A copy or a bundle whose bytes changed is made again, and so is a bundle around the
        // bundled Bash's own signature, as earlier releases made them.
        fs::write(&copy, b"#!/bin/sh\n").unwrap();
        fs::write(&clone, b"#!/bin/sh\n").unwrap();
        assert_eq!(world.evaluate(&bash).unwrap().executable, clone);
        assert_eq!(code(&copy), bundled);
        assert_eq!(code(&bundle), signed);
        fs::remove_dir_all(bundle.join("Contents/_CodeSignature")).unwrap();
        fs::write(&clone, fs::read("/bin/bash").unwrap()).unwrap();
        assert!(overcoil_platform_macos::peer::verified_code(&bundle).is_err());
        assert_eq!(world.evaluate(&bash).unwrap().executable, clone);
        assert_eq!(code(&bundle), signed);

        // A low-risk file that fixes a protected folder needs no approval, and its run needs the
        // grant. Once the person asks for approval of such access, no grant stands in for it.
        let reports = world.home.join("Documents/reports");
        let in_documents = base().replace("cwd: /tmp\n", &format!("cwd: {}\n", reports.display()));
        for grant in [FullDiskAccess::Missing, FullDiskAccess::Granted] {
            world.grant = grant;
            let prepared = world.evaluate(&in_documents).unwrap();
            let refused = gates::full_disk_access(&prepared).map_err(|error| error.code.clone());
            let expected = match grant {
                FullDiskAccess::Granted => Ok(()),
                _ => Err("full_disk_access_missing".to_owned()),
            };
            assert_eq!(refused, expected, "{grant:?}");
        }
        ask_for_access(&mut world.store);
        for grant in [FullDiskAccess::Missing, FullDiskAccess::Granted] {
            world.grant = grant;
            assert_eq!(world.refusal(&in_documents), never_approved(), "{grant:?}");
        }
    }

    /// The privacy probe's preflight from a disclaimed copy of the Bash `make bash` built,
    /// outside every bundle, as the shared copy is: it replaces itself with the runtime's own
    /// executable as the probe program, which asks `TCCAccessPreflight` about every service and
    /// answers for each. Without that build, as on CI, it asks from the system's `/bin/bash`
    /// itself, since macOS kills a copy of a platform binary when it starts. A preflight writes no
    /// privacy record and raises no dialog (decision 0028, observation 4), and a release without
    /// the call fails here. What it answers for a grant, and for a command's bundle, is the
    /// owner's walk.
    #[test]
    #[ignore = "macOS integration test: asks the privacy daemon without a dialog from a disclaimed copy; run with make test-macos"]
    fn the_privacy_probe_asks_from_a_disclaimed_copy_and_hears_every_service() {
        let temp = Temp::new();
        let dir = temp.root.parent().unwrap().join("preflight");
        fs::create_dir_all(&dir).unwrap();
        let built = overcoil_fixtures::bash::built_bash();
        let program = if built.is_file() {
            let copy = dir.join("bash");
            fs::copy(&built, &copy).unwrap();
            copy
        } else {
            eprintln!(
                "{} is not built, so the probe asks from /bin/bash itself",
                built.display()
            );
            PathBuf::from("/bin/bash")
        };
        let env: BTreeMap<String, String> = [
            ("HOME", "/var/empty"),
            ("PATH", "/usr/bin:/bin"),
            ("LANG", "en_US.UTF-8"),
        ]
        .into_iter()
        .map(|(name, value)| (name.to_owned(), value.to_owned()))
        .collect();
        let probe = Path::new(env!("CARGO_BIN_EXE_overcoil-runtime"));
        let answers = overcoil_runtime::platform::preflight_from(&program, probe, &env)
            .expect("the probe program answers for every service");
        assert_eq!(answers.len(), overcoil_runtime::privacy::SERVICES.len());
        // A program that isn't a Bash, or a probe program that isn't one, can't tell.
        assert!(
            overcoil_runtime::platform::preflight_from(Path::new("/usr/bin/true"), probe, &env)
                .is_err()
        );
        assert!(
            overcoil_runtime::platform::preflight_from(&program, Path::new("/usr/bin/true"), &env)
                .is_err()
        );
    }
}

/// `spec/policy/eligibility.md`, what a run without approval gets: a low-risk command whose file
/// names a saved secret, a shipped profile nobody stored and a protected folder runs without
/// approval with all three, under Overcoil's responsibility, and its record says so. The preset
/// is stored once by its own record, before the run and never by a preview, and the value shows
/// in nothing the runtime reports. Without Full Disk Access the run is refused, saying so.
#[tokio::test]
async fn a_low_risk_run_gets_what_its_file_names() {
    const VALUE: &str = "fake-token-value";
    let temp = Temp::new();
    let person = temp.person();
    let text = working_in("{workspace: home, path: Documents/reports}")
        .replace(
            "timeout_seconds: 10\n",
            "timeout_seconds: 10\nprofiles:\n  - claude-code\nenv:\n  TOKEN: {secret: token}\n",
        )
        .replace(
            "[\"/usr/bin/printf\", \"%s\", {\"param\": \"word\"}]",
            "[\"/bin/sh\", \"-c\", \"test \\\"$TOKEN\\\" = fake-token-value && test \\\"$DISABLE_AUTOUPDATER\\\" = 1 && pwd\"]",
        );
    temp.write_command("base", text.as_bytes());
    temp.register_root(&mut temp.open_store());
    let presets = || -> i64 {
        crate::flows::helpers::db(&temp)
            .query_row(
                "SELECT COUNT(*) FROM policy_records WHERE kind = 'profile_definition'",
                [],
                |row| row.get(0),
            )
            .unwrap()
    };
    for grant in [FullDiskAccess::Missing, FullDiskAccess::Granted] {
        let fake = FakeUnapproved::new();
        let mut config = temp.config();
        config.unapproved =
            Some(Arc::clone(&fake) as Arc<dyn overcoil_runtime::unapproved::Platform>);
        config.access = support::FakeAccess::answering(grant);
        config.login_user = Some(person.clone());
        let running = start(config).await.unwrap();
        let mut client = Client::connect(&running.protocol_socket()).await;
        client.authenticate(&temp.credential()).await;
        if grant == FullDiskAccess::Missing {
            let listing = client.call("command.list", json!({}), None).await;
            let listed = listing.result.unwrap()["items"][0].clone();
            assert_eq!(listed["needs_approval"], json!(false));
            let access = json!({"full_disk_access": true, "secrets": ["token"], "profiles": ["claude-code"]});
            assert_eq!(
                listed["eligibility"],
                json!({"access": access, "basis": "ordinary", "script_review": "off", "signer": null})
            );
            let preview = client
                .call(
                    "run.preview",
                    json!({"command": "base-command", "inputs": {}}),
                    None,
                )
                .await;
            assert!(preview.ok, "{:?}", preview.error);
            assert_eq!(presets(), 0, "a preview stores nothing");
            let refused = request(&mut client, "base-command", "l-1").await;
            assert_eq!(refused.error.unwrap().code, "full_disk_access_missing");
            running.stop().await;
            continue;
        }
        let mut app = Client::connect(&running.approval_socket()).await;
        assert!(app.hello().await.ok);
        let issued = app
            .call(
                "decision.challenge",
                json!({"secret_set": {"slot": "token"}}),
                None,
            )
            .await
            .result
            .unwrap();
        let presence = answering(&issued["challenge"]);
        let set = app
            .call(
                "decision.secret_set",
                json!({"slot": "token", "value": VALUE, "presence": presence}),
                None,
            )
            .await;
        assert!(set.ok, "{:?}", set.error);
        for id in ["l-2", "l-3"] {
            let requested = request(&mut client, "base-command", id).await;
            let run_id = requested
                .result
                .unwrap_or_else(|| panic!("{:?}", requested.error))["run_id"]
                .as_str()
                .unwrap()
                .to_owned();
            let run = client.wait_for_run(&run_id).await;
            assert_eq!(run["state"], "succeeded", "{run:?}");
            assert_eq!(run["admission"], Value::Null);
            assert_eq!(
                run["access"],
                json!({"full_disk_access": true, "secrets": ["token"], "profiles": ["claude-code"]})
            );
            assert!(!Value::Object(run).to_string().contains(VALUE));
        }
        assert_eq!(presets(), 1, "stored once");
        assert!(
            fake.started().is_empty(),
            "a run given Full Disk Access is never disclaimed"
        );
        running.stop().await;
    }
}

/// An approval the person withdrew stops that very version, which would otherwise qualify; a
/// changed version is judged on its own.
#[test]
fn a_withdrawn_version_never_runs_without_approval_and_a_changed_one_can() {
    let mut world = world();
    world.admit(&base());
    let id = command_id(&base());
    let generation = crate::approval_settings::helpers::generation(&world, &base());
    world
        .store
        .append(
            Payload::Revocation(overcoil_store::policy::Revocation {
                capability: None,
                command_id: Some(id),
                generation: Some(generation),
                output_folder_id: None,
                principal_id: None,
                root_id: None,
                running_flows: None,
                schedule_id: None,
                subject: overcoil_store::policy::RevocationSubject::Admission,
            }),
            NOW_MS,
        )
        .unwrap();
    let refused = world.evaluate(&base()).unwrap_err();
    assert_eq!(refused.code, "not_approved");
    let changed = base().replace("\"%s\"", "\"%s\\n\"");
    assert!(world.evaluate(&changed).unwrap().without_approval);
}

/// While a settings file waits to be judged, the rules an earlier release held hold too.
#[test]
fn nothing_loosens_before_the_settings_file_is_judged() {
    let world = world();
    let records = world.store.records().unwrap();
    let chain = overcoil_runtime::chain::ChainView::new(&records);
    let needs =
        |settled| overcoil_runtime::unapproved::Needs::in_force(&chain, "id", None, None, settled);
    assert!(needs(false).access && needs(false).secret && needs(false).button);
    assert!(!needs(true).access && !needs(true).secret && !needs(true).button);
}

/// `spec/policy/eligibility.md`: a queued request never switches its basis. One made under an
/// approval that no longer covers the file is refused at its boundary, though a fresh request
/// would run without approval; one made without approval stays so when the person approves the
/// version meanwhile, and is refused once the settings ask for that approval.
#[test]
fn a_queued_request_never_switches_what_it_rests_on() {
    use overcoil_store::invocation::EligibilityBasis;
    let mut world = world();
    world.admit(&base());
    let on_button = base().replace("risk: low\n", "risk: low\nbuttons: [raycast]\n");
    assert!(world.evaluate(&on_button).unwrap().without_approval);
    world.basis = Some(EligibilityBasis::Admitted);
    assert_eq!(
        world.refusal(&on_button),
        ("not_approved".to_owned(), json!("button_not_approved"))
    );
    assert!(!world.evaluate(&base()).unwrap().without_approval);

    world.basis = Some(EligibilityBasis::Ordinary);
    assert!(world.evaluate(&base()).unwrap().without_approval);
    crate::approval_settings::helpers::record(
        &mut world.store,
        crate::approval_settings::helpers::ALWAYS,
        crate::approval_settings::helpers::global(),
        json!(true),
        None,
    );
    let refused = world.evaluate(&base()).unwrap_err();
    assert_eq!(refused.code, "not_approved");
    assert!(
        refused.message.contains("Request it again"),
        "{}",
        refused.message
    );
    world.basis = None;
    assert!(!world.evaluate(&base()).unwrap().without_approval);
}
