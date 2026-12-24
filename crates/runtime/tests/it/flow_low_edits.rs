//! A changed command that needs no approval inside a flow that needs one (`spec/policy/flows.md`,
//! when a pin holds) with a real runtime over the fake platform, and the `ARCHITECTURE.md` §10.2 engine
//! invariants for it:
//!
//! - an edit to a low-risk child keeps the flow's approval in force: its steps of the child run
//!   the edited bytes without approval, and every other step runs under its grant as before;
//! - a child that needs approval, was declined or is disabled sends the flow back to review and
//!   nothing of it starts, whatever approval the child has of its own;
//! - a changed low-risk sub-flow follows the same rule, and a high-risk command below it runs only
//!   under its own approval;
//! - a running flow runs what its boundary captured, and a new approval, a revocation or a disable
//!   of the changed child stops it as it stops one that pins the child;
//! - an edit to the flow's own file needs its review.
//!
//! The same on a schedule is `scheduled_flows`'s. The platform is `support::FakeUnapproved`, whose
//! spawn starts the process through the standard library and counts it, so these tests run on
//! Linux.

#![cfg(debug_assertions)]

use crate::support;

use std::sync::Arc;

use serde_json::{Value, json};

use overcoil_format::parse_document;
use overcoil_protocol::decisions::SettingScope;
use overcoil_runtime::serve::{Running, start};
use overcoil_runtime::watching::Change;
use overcoil_store::invocation::Scope;
use overcoil_store::open::Store;
use overcoil_store::policy::{
    Admission, ChildPin, Payload, Policy, Revocation, RevocationSubject, StepGrant,
};
use support::{BOUND, Client, FakeUnapproved, FakeWatcher, OUTLASTING_SECONDS, Temp};

use crate::approval_settings::helpers::{ACCESS, record};
use crate::flows::helpers::{
    approve_flow, child, child_id, db, flow, grant, held_on, local, pending, rejection, settled,
    shell, step, step_run_in, step_runs,
};

const FLOW: &str = "ac6d5b7f-2a8e-4d4f-b1b2-6e7f8091a7c1";
const SUB: &str = "ac6d5b7f-2a8e-4d4f-b1b2-6e7f8091a7c2";

const EDITED: &str = "0701";
const KEPT: &str = "0702";
const RISKY: &str = "0703";
const HELD: &str = "0704";

#[cfg(test)]
mod helpers {
    use super::*;

    /// A child that appends `text` to the file named after it.
    pub fn writing(temp: &Temp, suffix: &str, name: &str, text: &str) -> Vec<u8> {
        let written = temp.support.parent().unwrap().join(name);
        shell(
            suffix,
            name,
            &format!("printf '%s' '{text}' >> '{}'", written.display()),
        )
    }

    /// What the runs of the child `name` wrote, in order.
    pub fn written(temp: &Temp, name: &str) -> String {
        std::fs::read_to_string(temp.support.parent().unwrap().join(name)).unwrap_or_default()
    }

    pub fn high(bytes: &[u8]) -> Vec<u8> {
        replaced(bytes, "risk: low\n", "risk: high\nrun: automatic\n")
    }

    pub fn replaced(bytes: &[u8], from: &str, to: &str) -> Vec<u8> {
        let text = String::from_utf8(bytes.to_vec()).unwrap();
        assert!(text.contains(from), "{text}");
        text.replacen(from, to, 1).into_bytes()
    }

    /// `bytes` with `env` filling `TOKEN` from the saved secret `token`.
    pub fn with_secret(bytes: &[u8]) -> Vec<u8> {
        replaced(
            bytes,
            "timeout_seconds: 10\n",
            "timeout_seconds: 10\nenv:\n  TOKEN: {secret: token}\n",
        )
    }

    /// The pin of the sub-flow's file at its first generation.
    pub fn sub_pin(bytes: &[u8]) -> ChildPin {
        let document = parse_document(bytes).document.unwrap();
        ChildPin {
            command_id: SUB.to_owned(),
            executable_digest: document.executable_digest(),
            generation: 1,
        }
    }

    /// The command's latest admission.
    pub fn admission_of(store: &Store, command_id: &str) -> Admission {
        store
            .records()
            .unwrap()
            .into_iter()
            .rev()
            .find_map(|record| match record.payload {
                Payload::Admission(admission) if admission.command_id == command_id => {
                    Some(admission)
                }
                _ => None,
            })
            .unwrap()
    }

    pub fn registered() -> (Temp, Store) {
        let temp = Temp::new();
        let mut store = temp.open_store();
        temp.register_root(&mut store);
        (temp, store)
    }

    /// The high-risk flow over the steps `block`, approved with `pins` and `grants`.
    pub fn approved(
        temp: &Temp,
        store: &mut Store,
        block: &str,
        pins: Vec<ChildPin>,
        grants: Vec<StepGrant>,
    ) -> Vec<u8> {
        let bytes = high(&flow(
            FLOW,
            "ship",
            OUTLASTING_SECONDS,
            &format!("steps:\n{block}"),
        ));
        approve_flow(temp, store, "flow", &bytes, pins, grants);
        bytes
    }

    /// The approved flow over the children `edited` and `kept`, both low-risk and approved.
    pub fn over_two(temp: &Temp, store: &mut Store) -> Vec<u8> {
        let edited = child(
            temp,
            store,
            "edited",
            &writing(temp, EDITED, "edited", "old"),
        );
        let kept = child(temp, store, "kept", &writing(temp, KEPT, "kept", "kept"));
        approved(
            temp,
            store,
            &format!(
                "{}{}",
                step("first", EDITED, "hi", "stop"),
                step("second", KEPT, "{input: word}", "stop"),
            ),
            vec![edited, kept],
            vec![grant("first", EDITED), grant("second", KEPT)],
        )
    }

    /// A served root, with a client, the app and what starts disclaimed.
    pub struct World {
        pub temp: Temp,
        pub running: Running,
        pub watcher: Arc<FakeWatcher>,
        pub fake: Arc<FakeUnapproved>,
        pub client: Client,
        pub app: Client,
        requests: usize,
    }

    impl World {
        pub async fn start(temp: Temp) -> Self {
            let watcher = FakeWatcher::new();
            let fake = FakeUnapproved::new();
            let mut config = temp.config();
            config.watcher = watcher.clone();
            config.unapproved =
                Some(Arc::clone(&fake) as Arc<dyn overcoil_runtime::unapproved::Platform>);
            let running = start(config).await.unwrap();
            watcher.until_watched(1).await;
            let client = local(&temp, &running).await;
            let mut app = Client::connect(&running.approval_socket()).await;
            assert!(app.hello().await.ok);
            Self {
                temp,
                running,
                watcher,
                fake,
                client,
                app,
                requests: 0,
            }
        }

        /// Writes a command file and waits until the catalogue serves it.
        pub async fn edit(&mut self, name: &str, bytes: &[u8]) {
            self.temp.write_command(name, bytes);
            self.watcher
                .report(vec![Change::At(self.temp.root.clone())]);
            let revision = overcoil_format::full_file_revision(bytes);
            tokio::time::timeout(BOUND, async {
                let named = json!({"command": format!("fixtures/{name}.md")});
                while self
                    .app
                    .call("command.show", named.clone(), None)
                    .await
                    .result
                    .is_none_or(|shown| shown["full_file_revision"] != revision.as_str())
                {
                    tokio::time::sleep(std::time::Duration::from_millis(20)).await;
                }
            })
            .await
            .unwrap_or_else(|_| panic!("the catalogue never served {name}.md"));
        }

        pub async fn ok(&mut self, op: &str, params: Value) -> Value {
            let answer = self.app.call(op, params, None).await;
            Value::Object(
                answer
                    .result
                    .unwrap_or_else(|| panic!("{op}: {:?}", answer.error)),
            )
        }

        pub async fn show(&mut self, name: &str) -> Value {
            self.ok(
                "command.show",
                json!({"command": format!("fixtures/{name}.md")}),
            )
            .await
        }

        pub async fn review_state(&mut self, name: &str) -> Value {
            self.show(name).await["review_state"].clone()
        }

        /// The flow's forecast admission gate, and the preview's fingerprint.
        pub async fn forecast(&mut self) -> (Value, Value) {
            let preview = self
                .ok("run.preview", json!({"command": FLOW, "inputs": {}}))
                .await;
            let gate = preview["gates"]
                .as_array()
                .unwrap()
                .iter()
                .find(|gate| gate["gate"] == "admission")
                .unwrap()
                .clone();
            (gate, preview["invocation_fingerprint"].clone())
        }

        /// Requests the command `id`, answering its run and the state the request left it in.
        pub async fn request(&mut self, id: &str) -> (String, String) {
            self.requests += 1;
            let mut inputs = serde_json::Map::new();
            inputs.insert("word".to_owned(), json!("hi"));
            self.running
                .request_flow(
                    &self.temp.credential().principal_id,
                    id,
                    &inputs,
                    &format!("edits-{}", self.requests),
                )
                .await
                .unwrap()
        }

        /// Runs the flow to its end, which must succeed.
        pub async fn run(&mut self) -> String {
            let (run_id, state) = self.request(FLOW).await;
            assert_eq!(state, "queued", "{}", rejection(&self.temp, &run_id));
            let ended = self.client.wait_for_run(&run_id).await;
            assert_eq!(
                ended["state"],
                "succeeded",
                "{ended:?} {:?}",
                step_runs(&self.temp, &run_id)
            );
            assert_ne!(ended["admission"], Value::Null, "the flow has its approval");
            run_id
        }

        /// The flow's run is refused with `reason` before anything of it starts, and the flow
        /// waits for the person's review.
        pub async fn refused(&mut self, reason: &str) {
            assert_eq!(self.review_state("flow").await, "needs_review", "{reason}");
            let (gate, fingerprint) = self.forecast().await;
            assert_eq!(gate["status"], "fail", "{gate}");
            assert_eq!(gate["details"]["reason"], reason, "{gate}");
            assert_eq!(fingerprint, Value::Null);
            let (run_id, state) = self.request(FLOW).await;
            assert_eq!(state, "rejected");
            let refusal = rejection(&self.temp, &run_id);
            assert_eq!(refusal["code"], "not_approved", "{refusal}");
            assert_eq!(refusal["details"]["reason"], reason, "{refusal}");
            assert!(step_runs(&self.temp, &run_id).is_empty());
        }

        /// The status of the flow's run of the step `step`.
        pub async fn step_status(&mut self, flow_run: &str, step: &str) -> Value {
            let run_id: String = db(&self.temp)
                .query_row(
                    "SELECT run_id FROM flow_step_runs WHERE flow_run_id = ?1 AND step = ?2",
                    [flow_run, step],
                    |row| row.get(0),
                )
                .unwrap();
            Value::Object(self.client.wait_for_run(&run_id).await)
        }

        /// The prepared invocation the run's boundary recorded.
        pub fn invocation(&self, run_id: &str) -> Value {
            let text: String = db(&self.temp)
                .query_row(
                    "SELECT invocation_json FROM dispatch_records WHERE run_id = ?1",
                    [run_id],
                    |row| row.get(0),
                )
                .unwrap();
            serde_json::from_str(&text).unwrap()
        }

        /// Lets every child waiting on `file` go on.
        pub fn release(&self, file: &str) {
            std::fs::write(self.temp.support.parent().unwrap().join(file), b"").unwrap();
        }
    }
}

use helpers::*;

/// `ARCHITECTURE.md` §10.2: a low-risk command edited inside an approved high-risk flow leaves the flow
/// approved. The preview passes, the run rests on the flow's approval, the changed child's step
/// runs the edited bytes without approval and disclaimed, and the other step runs under its grant.
/// The flow's record pins only the child that still matches, and its evidence says the other ran
/// without approval.
#[tokio::test]
async fn an_edited_low_risk_command_runs_in_its_approved_flow() {
    let (temp, mut store) = registered();
    over_two(&temp, &mut store);
    drop(store);
    let mut world = World::start(temp).await;
    world.run().await;
    assert!(world.fake.started().is_empty(), "every pin matched");

    let edited = writing(&world.temp, EDITED, "edited", "new");
    world.edit("edited", &edited).await;
    // `flow-gates.json`, `a-low-risk-child-edited-on-disk`.
    let case = overcoil_fixtures::Manifest::load("policy", "flow-gates")
        .unwrap()
        .cases
        .into_iter()
        .find(|case| case.name == "a-low-risk-child-edited-on-disk")
        .unwrap();
    assert_eq!(case.expected().unwrap()["outcome"], "dispatch");
    assert_eq!(world.review_state("flow").await, "approved");
    let (gate, fingerprint) = world.forecast().await;
    assert_eq!(gate["status"], "pass", "{gate}");
    assert!(fingerprint.is_string());
    let graph = world.ok("command.graph", json!({"command": FLOW})).await;
    let holds: Vec<&Value> = graph["children"]
        .as_array()
        .unwrap()
        .iter()
        .map(|child| &child["pin"]["holds"])
        .collect();
    assert_eq!(holds, [&json!(false), &json!(true)], "{graph}");

    let run = world.run().await;
    assert_eq!(written(&world.temp, "edited"), "oldnew");
    let first = world.step_status(&run, "first").await;
    assert_eq!(first["admission"], Value::Null, "{first}");
    assert_eq!(first["access"]["full_disk_access"], json!(false));
    let second = world.step_status(&run, "second").await;
    assert_eq!(second["admission"]["generation"], 1, "{second}");
    assert_eq!(world.fake.started().len(), 1);
    let invocation = world.invocation(&run);
    assert_eq!(invocation["generation"], 1);
    assert_eq!(invocation["children"].as_array().unwrap().len(), 1);
    assert_eq!(invocation["children"][0]["command_id"], child_id(KEPT));
    assert_eq!(invocation["basis"]["children"].as_array().unwrap().len(), 1);
    let evidence: Vec<(&Value, &Value)> = invocation["basis"]["eligibility"]
        .as_array()
        .unwrap()
        .iter()
        .map(|found| (&found["command_id"], &found["basis"]))
        .collect();
    assert_eq!(
        evidence,
        [
            (&json!(child_id(EDITED)), &json!("ordinary")),
            (&json!(child_id(KEPT)), &json!("admitted")),
            (&json!(FLOW), &json!("admitted")),
        ]
    );
    world.running.stop().await;
}

/// An edit that makes the low-risk command read a saved secret leaves the flow approved too, and
/// its step gets the slot its own file names; once the person asks for approval of such access,
/// the child needs its own and the flow goes back to review.
#[tokio::test]
async fn an_edit_that_adds_a_secret_keeps_the_flow_until_a_stricter_setting_covers_it() {
    let (temp, mut store) = registered();
    over_two(&temp, &mut store);
    drop(store);
    let mut world = World::start(temp).await;
    let edited = with_secret(&writing(&world.temp, EDITED, "edited", "new"));
    world.edit("edited", &edited).await;
    assert_eq!(world.review_state("flow").await, "approved");
    // No value is saved for the slot, so the step gets as far as resolving it.
    let (run, _) = world.request(FLOW).await;
    let ended = world.client.wait_for_run(&run).await;
    assert_eq!(ended["state"], "failed", "{ended:?}");
    let first = world.step_status(&run, "first").await;
    assert_eq!(first["admission"], Value::Null, "{first}");
    assert_eq!(first["access"]["secrets"], json!(["token"]), "{first}");
    assert_eq!(first["rejection"]["code"], "secret_unavailable", "{first}");

    record(
        &mut world.temp.open_store(),
        ACCESS,
        SettingScope::Global,
        json!(true),
        None,
    );
    world.refused("child_changed").await;
    assert_eq!(world.show("edited").await["needs_approval"], true);
    assert!(world.fake.started().is_empty());
    world.running.stop().await;
}

/// `ARCHITECTURE.md` §10.2: a changed child that needs approval, was declined or is disabled never runs in
/// the flow: the flow goes back to review and nothing of it starts. An approval the high-risk child
/// has of its own since doesn't bring the flow back.
#[tokio::test]
async fn a_changed_child_that_does_not_qualify_sends_the_flow_back_to_review() {
    for case in [
        "high",
        "declined",
        "disabled",
        "disabled by its file",
        "gone",
    ] {
        let (temp, mut store) = registered();
        over_two(&temp, &mut store);
        drop(store);
        let mut world = World::start(temp).await;
        let low = writing(&world.temp, EDITED, "edited", "new");
        let bytes = match case {
            "high" => high(&low),
            "disabled by its file" => replaced(&low, "risk: low\n", "risk: low\nenabled: false\n"),
            _ => low,
        };
        world.edit("edited", &bytes).await;
        match case {
            "high" => {
                world.refused("child_changed").await;
                assert_eq!(world.show("edited").await["needs_approval"], true);
                world.temp.admit(
                    &mut world.temp.open_store(),
                    "edited.md",
                    &bytes,
                    Policy::AllowScoped,
                    Some(Scope::AnyValid),
                );
                assert_eq!(world.review_state("edited").await, "approved");
            }
            "declined" => {
                assert_eq!(world.review_state("flow").await, "approved");
                world
                    .ok(
                        "decision.reject",
                        json!({"command_id": child_id(EDITED), "note": "Not this one."}),
                    )
                    .await;
            }
            "disabled" => {
                world
                    .ok(
                        "decision.disable_command",
                        json!({"command_id": child_id(EDITED), "disabled": true, "presence": null}),
                    )
                    .await;
            }
            "gone" => {
                std::fs::remove_file(world.temp.root.join("edited.md")).unwrap();
                let (run, state) = world.request(FLOW).await;
                assert_eq!(state, "rejected", "{case}");
                assert!(step_runs(&world.temp, &run).is_empty());
                world.running.stop().await;
                continue;
            }
            _ => {}
        }
        world.refused("child_changed").await;
        assert_eq!(written(&world.temp, "edited"), "", "{case}");
        assert_eq!(written(&world.temp, "kept"), "", "{case}");
        world.running.stop().await;
    }
}

/// An edit to the flow's own file needs its review, whatever its children need.
#[tokio::test]
async fn an_edit_to_the_flow_itself_needs_its_review() {
    let (temp, mut store) = registered();
    let bytes = over_two(&temp, &mut store);
    drop(store);
    let mut world = World::start(temp).await;
    let edited = writing(&world.temp, EDITED, "edited", "new");
    world.edit("edited", &edited).await;
    world
        .edit("flow", &replaced(&bytes, "{word: hi}", "{word: ho}"))
        .await;
    world.refused("changed_since_approval").await;
    world.running.stop().await;
}

/// Condition 8 for a changed child (`spec/policy/flows.md`, at the flow's boundary): an agent host
/// without the person's grant to run commands without approval is refused the flow before anything
/// starts, though it runs the flow while every pin matches.
#[tokio::test]
async fn an_agent_host_without_the_grant_never_runs_a_changed_child_in_a_flow() {
    let (temp, mut store) = registered();
    over_two(&temp, &mut store);
    let credential = support::enroll_agent_host(&mut store, false);
    drop(store);
    let mut world = World::start(temp).await;
    let mut agent = Client::connect(&world.running.protocol_socket()).await;
    assert!(agent.authenticate(&credential).await.ok);
    let request = json!({"command": FLOW, "inputs": {}, "expected_schema_digest": null});
    let taken = agent
        .call("run.request", request.clone(), Some("a-1"))
        .await;
    let run = taken.result.unwrap()["run_id"].as_str().unwrap().to_owned();
    assert_eq!(agent.wait_for_run(&run).await["state"], "succeeded");

    let edited = writing(&world.temp, EDITED, "edited", "new");
    world.edit("edited", &edited).await;
    let refused = agent.call("run.request", request, Some("a-2")).await;
    let error = refused.error.unwrap();
    assert_eq!(error.code, "not_approved");
    assert_eq!(error.details["reason"], "client_not_allowed");
    assert!(error.message.contains("edited"), "{}", error.message);
    assert_eq!(world.review_state("flow").await, "approved");
    assert_eq!(written(&world.temp, "edited"), "old");
    world.running.stop().await;
}

/// `spec/policy/flows.md`, when a pin holds: a changed low-risk sub-flow runs without approval in
/// its approved parent, with every low-risk command below it. One that now runs a high-risk command
/// with no approval sends the parent back to review and starts nothing; once the person approves
/// that command on its own page, the parent runs again and the command runs under that approval.
#[tokio::test]
async fn a_changed_low_risk_sub_flow_runs_and_a_high_risk_command_below_it_needs_its_own_approval()
{
    let (temp, mut store) = registered();
    let below = child(
        &temp,
        &mut store,
        "edited",
        &writing(&temp, EDITED, "edited", "old"),
    );
    let sub = flow(
        SUB,
        "sub",
        OUTLASTING_SECONDS,
        &format!("steps:\n{}", step("low", EDITED, "hi", "stop")),
    );
    approve_flow(
        &temp,
        &mut store,
        "sub",
        &sub,
        vec![below],
        vec![grant("low", EDITED)],
    );
    let nested = StepGrant {
        command_id: SUB.to_owned(),
        ..grant("nested", EDITED)
    };
    approved(
        &temp,
        &mut store,
        &format!("  - id: nested\n    flow: {{id: \"{SUB}\"}}\n    inputs: {{word: hi}}\n"),
        vec![sub_pin(&sub)],
        vec![nested],
    );
    drop(store);
    let mut world = World::start(temp).await;
    world.run().await;
    assert!(world.fake.started().is_empty());

    // The command below changes: the sub-flow, which needs no approval, leaves its own behind.
    let edited = writing(&world.temp, EDITED, "edited", "new");
    world.edit("edited", &edited).await;
    assert_eq!(world.review_state("flow").await, "approved");
    let run = world.run().await;
    let nested = world.step_status(&run, "nested").await;
    assert_eq!(nested["admission"], Value::Null, "{nested}");
    assert_eq!(written(&world.temp, "edited"), "oldnew");

    // The sub-flow's own file changes.
    let again = replaced(&sub, "{word: hi}", "{word: again}");
    world.edit("sub", &again).await;
    assert_eq!(world.review_state("flow").await, "approved");
    world.run().await;
    assert_eq!(written(&world.temp, "edited"), "oldnewnew");
    assert_eq!(world.fake.started().len(), 2);

    // It runs a high-risk command now, which nobody approved.
    let risky = high(&writing(&world.temp, RISKY, "risky", "risky"));
    world.edit("risky", &risky).await;
    let block = format!(
        "steps:\n{}{}",
        step("low", EDITED, "hi", "stop"),
        step("high", RISKY, "hi", "stop"),
    );
    world
        .edit("sub", &flow(SUB, "sub", OUTLASTING_SECONDS, &block))
        .await;
    world.refused("child_changed").await;
    assert_eq!(written(&world.temp, "risky"), "");
    assert_eq!(written(&world.temp, "edited"), "oldnewnew");

    world.temp.admit(
        &mut world.temp.open_store(),
        "risky.md",
        &risky,
        Policy::AllowScoped,
        Some(Scope::AnyValid),
    );
    assert_eq!(world.review_state("flow").await, "approved");
    let run = world.run().await;
    let sub_run = step_run_in(&world.temp, &run, "nested", "succeeded").await;
    let ran = world.step_status(&sub_run, "high").await;
    assert_ne!(ran["admission"], Value::Null, "{ran}");
    assert_eq!(written(&world.temp, "risky"), "risky");

    // An edit to the high-risk command leaves its approval behind, and the parent with it.
    let risky = high(&writing(&world.temp, RISKY, "risky", "riskier"));
    world.edit("risky", &risky).await;
    world.refused("child_changed").await;
    assert_eq!(written(&world.temp, "risky"), "risky");
    world.running.stop().await;
}

/// `spec/policy/flows.md`, at the flow's boundary and the flow-run caller: a running flow runs the
/// bytes its boundary captured, whether the child was changed before it or is changed since, and a
/// new approval, a revocation or a disable of a child that was changed before it stops the flow, as
/// it stops one that pins the child.
#[tokio::test]
async fn a_running_flow_keeps_what_it_captured_and_stops_as_one_that_pins_the_child() {
    for case in ["edit", "approve", "revoke", "disable", "tighten"] {
        let (temp, mut store) = registered();
        let held = child(
            &temp,
            &mut store,
            "held",
            &held_on(&temp, HELD, "held", "go"),
        );
        let edited = child(
            &temp,
            &mut store,
            "edited",
            &writing(&temp, EDITED, "edited", "old"),
        );
        approved(
            &temp,
            &mut store,
            &format!(
                "{}{}",
                step("wait", HELD, "hi", "stop"),
                step("then", EDITED, "hi", "stop"),
            ),
            vec![held, edited],
            vec![grant("wait", HELD), grant("then", EDITED)],
        );
        drop(store);
        let mut world = World::start(temp).await;
        let captured = with_secret(&writing(&world.temp, EDITED, "edited", "captured"));
        let captured = if case == "tighten" {
            captured
        } else {
            writing(&world.temp, EDITED, "edited", "captured")
        };
        world.edit("edited", &captured).await;
        if case == "revoke" || case == "tighten" {
            // An approval of its own, which the flow doesn't pin and no step falls back to.
            world.temp.admit(
                &mut world.temp.open_store(),
                "edited.md",
                &captured,
                Policy::AllowScoped,
                Some(Scope::AnyValid),
            );
            assert_eq!(world.review_state("flow").await, "approved");
        }
        let (run, _) = world.request(FLOW).await;
        step_run_in(&world.temp, &run, "wait", "running").await;
        match case {
            "edit" => {
                let later = writing(&world.temp, EDITED, "edited", "later");
                world.edit("edited", &later).await;
            }
            "approve" => world.temp.admit(
                &mut world.temp.open_store(),
                "edited.md",
                &captured,
                Policy::AllowScoped,
                Some(Scope::AnyValid),
            ),
            "revoke" => {
                world
                    .temp
                    .open_store()
                    .append(
                        Payload::Revocation(Revocation {
                            capability: None,
                            command_id: Some(child_id(EDITED)),
                            generation: Some(2),
                            output_folder_id: None,
                            principal_id: None,
                            root_id: None,
                            running_flows: None,
                            schedule_id: None,
                            subject: RevocationSubject::Admission,
                        }),
                        support::NOW_MS,
                    )
                    .unwrap();
            }
            "disable" => {
                world
                    .ok(
                        "decision.disable_command",
                        json!({"command_id": child_id(EDITED), "disabled": true, "presence": null}),
                    )
                    .await;
            }
            _ => record(
                &mut world.temp.open_store(),
                ACCESS,
                SettingScope::Global,
                json!(true),
                None,
            ),
        }
        world.release("go");
        let ended = world.client.wait_for_run(&run).await;
        match case {
            "edit" => {
                assert_eq!(ended["state"], "succeeded", "{ended:?}");
                assert_eq!(written(&world.temp, "edited"), "captured");
                world.run().await;
                assert_eq!(written(&world.temp, "edited"), "capturedlater");
            }
            "tighten" => {
                assert_eq!(ended["state"], "failed", "{ended:?}");
                let refused = world.step_status(&run, "then").await;
                assert_eq!(refused["rejection"]["code"], "not_approved", "{refused}");
                assert_eq!(written(&world.temp, "edited"), "");
            }
            _ => {
                let cause = match case {
                    "approve" => "new_generation",
                    "revoke" => "revocation",
                    _ => "disable",
                };
                assert_eq!(ended["flow"]["stop"]["cause"], cause, "{ended:?}");
                assert_eq!(ended["flow"]["stop"]["command_id"], child_id(EDITED));
                assert_eq!(written(&world.temp, "edited"), "", "{case}");
            }
        }
        world.running.stop().await;
    }
}

/// A flow's run queued at its boundary keeps the approval it was requested on, and captures the
/// child as it is when it passes: the edited bytes run. A flow waiting for the person's
/// confirmation is asked again, since what it would run changed.
#[tokio::test]
async fn an_edit_while_the_flow_waits_runs_the_edited_bytes_or_asks_again() {
    let (temp, mut store) = registered();
    let held = child(
        &temp,
        &mut store,
        "held",
        &held_on(&temp, HELD, "held", "go"),
    );
    let edited = child(
        &temp,
        &mut store,
        "edited",
        &writing(&temp, EDITED, "edited", "old"),
    );
    let sub = high(&flow(
        SUB,
        "sub",
        OUTLASTING_SECONDS,
        &format!(
            "steps:\n{}{}",
            step("wait", HELD, "hi", "stop"),
            step("then", EDITED, "hi", "stop"),
        ),
    ));
    approve_flow(
        &temp,
        &mut store,
        "sub",
        &sub,
        vec![held, edited],
        vec![grant("wait", HELD), grant("then", EDITED)],
    );
    let nested = StepGrant {
        command_id: SUB.to_owned(),
        ..grant("nested", EDITED)
    };
    approved(
        &temp,
        &mut store,
        &format!("  - id: nested\n    flow: {{id: \"{SUB}\"}}\n    inputs: {{word: hi}}\n"),
        vec![sub_pin(&sub)],
        vec![nested],
    );
    drop(store);
    let mut world = World::start(temp).await;
    // The sub-flow running on its own holds the parent's run of it in the queue.
    let (outside, _) = world.request(SUB).await;
    step_run_in(&world.temp, &outside, "wait", "running").await;
    let (run, _) = world.request(FLOW).await;
    let queued = step_run_in(&world.temp, &run, "nested", "queued").await;
    let bytes = writing(&world.temp, EDITED, "edited", "new");
    world.edit("edited", &bytes).await;
    world.release("go");
    let ended = world.client.wait_for_run(&outside).await;
    assert_eq!(ended["state"], "succeeded", "{ended:?}");
    let ended = world.client.wait_for_run(&run).await;
    assert_eq!(ended["state"], "succeeded", "{ended:?}");
    assert_eq!(
        written(&world.temp, "edited"),
        "oldnew",
        "the running one its captured bytes, the queued one the edited"
    );
    assert_ne!(
        world.client.wait_for_run(&queued).await["admission"],
        Value::Null,
        "the high-risk sub-flow keeps its own approval"
    );

    crate::flows::helpers::ask_first(&mut world.temp.open_store(), FLOW);
    let (waiting, state) = world.request(FLOW).await;
    assert_eq!(state, "awaiting_confirmation");
    assert_eq!(pending(&mut world.app).await.len(), 1);
    // The parent pins the sub-flow alone, so only a change to that asks again.
    let next = replaced(&sub, "Runs its steps.", "Runs its two steps.");
    world.edit("sub", &next).await;
    assert!(pending(&mut world.app).await.is_empty());
    assert_eq!(
        crate::flows::helpers::run_state(&world.temp, &waiting),
        "rejected"
    );
    world.running.stop().await;
}

/// A step that offers a changed child, and one that hands it off, rest on the captured revision
/// instead of a pinned generation (`spec/policy/flows.md`, offers): the hand-off runs the edited
/// bytes without approval, and the offer ends once the child changes again.
#[tokio::test]
async fn an_offer_and_a_hand_off_of_a_changed_child_rest_on_its_captured_revision() {
    let (temp, mut store) = registered();
    let edited = child(
        &temp,
        &mut store,
        "edited",
        &writing(&temp, EDITED, "edited", "old"),
    );
    let block = format!(
        "{}    person: offer\n{}    detach: {{dedupe_key: {{input: word}}, max_live: 1, max_per_day: 5}}\n",
        step("offer", EDITED, "hi", "stop"),
        step("away", EDITED, "hi", "stop"),
    );
    approved(
        &temp,
        &mut store,
        &block,
        vec![edited],
        vec![grant("away", EDITED)],
    );
    drop(store);
    let mut world = World::start(temp).await;
    let bytes = writing(&world.temp, EDITED, "edited", "new");
    world.edit("edited", &bytes).await;
    let run = world.run().await;
    let away = world.step_status(&run, "away").await;
    assert_eq!(away["state"], "succeeded", "{away}");
    assert_eq!(away["admission"], Value::Null, "{away}");
    assert_eq!(written(&world.temp, "edited"), "new");
    assert_eq!(settled(&world.temp, &run).len(), 2);
    let offers = world.temp.open_store().open_offers().unwrap();
    assert_eq!(offers.len(), 1);
    assert_eq!(offers[0].generation, None);
    let later = writing(&world.temp, EDITED, "edited", "later");
    world.edit("edited", &later).await;
    assert_eq!(world.ok("offer.list", json!({})).await["items"], json!([]));
    assert!(world.temp.open_store().open_offers().unwrap().is_empty());
    world.running.stop().await;
}

/// `spec/policy/flows.md`, re-acknowledging the flows, condition 1: approving a changed high-risk
/// command can re-acknowledge a flow whose other, low-risk command changed too, since that pin
/// holds; the flow then pins the new approval and keeps the pin it had of the other.
#[tokio::test]
async fn a_high_risk_commands_approval_carries_a_flow_whose_low_risk_command_changed() {
    let (temp, mut store) = registered();
    let edited = child(
        &temp,
        &mut store,
        "edited",
        &writing(&temp, EDITED, "edited", "old"),
    );
    let risky = high(&writing(&temp, RISKY, "risky", "old"));
    let risky = child(&temp, &mut store, "risky", &risky);
    let pins = vec![edited.clone(), risky];
    let block = format!(
        "{}{}",
        step("first", EDITED, "{input: word}", "stop"),
        step("second", RISKY, "{input: word}", "stop"),
    );
    approved(
        &temp,
        &mut store,
        &block,
        pins,
        vec![grant("first", EDITED), grant("second", RISKY)],
    );
    // The verdict an approval records is compared, so it is the engine's own.
    let mut admission = admission_of(&store, FLOW);
    admission.generation = 2;
    admission.flow.as_mut().unwrap().effective_risk = overcoil_format::Risk::Destructive;
    store
        .append(Payload::Admission(admission), support::NOW_MS)
        .unwrap();
    drop(store);
    let mut world = World::start(temp).await;
    let low = writing(&world.temp, EDITED, "edited", "new");
    world.edit("edited", &low).await;
    let riskier = high(&writing(&world.temp, RISKY, "risky", "new"));
    world.edit("risky", &riskier).await;
    world.refused("child_changed").await;

    let mut decision =
        support::file_schedules::admitted_decision(&world.temp, &mut world.app, &child_id(RISKY))
            .await;
    decision["reacknowledge"] = json!([{"command_id": FLOW}]);
    let admitted = world.app.admit(json!({"decision": decision})).await;
    assert!(admitted.ok, "{:?}", admitted.error);
    let carried = admission_of(&world.temp.open_store(), FLOW);
    assert_eq!(carried.generation, 3);
    let flow = carried.flow.unwrap();
    assert_eq!(flow.children[0], edited, "the pin it had");
    assert_eq!(flow.children[1].generation, 2);
    assert_eq!(world.review_state("flow").await, "approved");
    world.run().await;
    assert_eq!(written(&world.temp, "edited"), "new");
    assert_eq!(written(&world.temp, "risky"), "new");
    assert_eq!(world.fake.started().len(), 1);
    world.running.stop().await;
}

/// A runtime that can't start a run disclaimed runs no changed child: the flow goes back to
/// review, as every command needs approval there.
#[tokio::test]
async fn a_runtime_that_cant_start_a_run_disclaimed_refuses_the_changed_child() {
    let (temp, mut store) = registered();
    over_two(&temp, &mut store);
    drop(store);
    temp.write_command("edited", &writing(&temp, EDITED, "edited", "new"));
    let running = start(temp.config()).await.unwrap();
    let mut inputs = serde_json::Map::new();
    inputs.insert("word".to_owned(), json!("hi"));
    let (run, state) = running
        .request_flow(&temp.credential().principal_id, FLOW, &inputs, "edits")
        .await
        .unwrap();
    assert_eq!(state, "rejected");
    assert_eq!(rejection(&temp, &run)["details"]["reason"], "child_changed");
    running.stop().await;
}
