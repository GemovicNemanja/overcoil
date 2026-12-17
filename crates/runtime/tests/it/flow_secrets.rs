//! Secret slots delivered to flow steps with a real runtime (`ARCHITECTURE.md` §8.4 and §8.5;
//! `spec/policy/flows.md`, what a flow's approval binds; `spec/policy/dispatch.md`, secrets;
//! `spec/results/result-file.md`, outputs): a step whose child's own approval grants a slot
//! receives its value in the granted variable, whether the flow was requested, handed off as a
//! detached sub-flow or started by its schedule. The value is redacted from the step's output and
//! its result, outputs that carried it are refused rather than bound masked, and neither a step
//! row, the flow result nor any byte the runtime stored holds it. A slot that doesn't resolve ends
//! the step's run without a process, and a child whose approval doesn't grant the slot it names
//! keeps the flow from starting.
//!
//! The keychain is the in-memory one behind the store's interface and every value is fake. The
//! children and flows are approved by writing their admissions, as the app's approval would, the
//! person sets the slot on the approval endpoint, the flows are requested in process, as only a
//! debug build can, and the clock is moved by hand.

#![cfg(debug_assertions)]

use crate::support;

use std::path::Path;
use std::sync::Arc;
use std::sync::atomic::{AtomicI64, Ordering};
use std::time::Duration;

use jiff::tz::TimeZone;
use serde_json::{Map, Value, json};

use overcoil_format::{Document, Risk, parse_document};
use overcoil_runtime::clock::{Clock, Waiter};
use overcoil_runtime::notifications::NotificationState;
use overcoil_runtime::serve::{Running, start};
use overcoil_store::invocation::{BoundInputs, MixedKind, MixedScope, Scope};
use overcoil_store::keys::SecretFailure;
use overcoil_store::open::Store;
use overcoil_store::policy::{
    Admission, ChildPin, FlowAdmission, Payload, Policy, SecretGrant, StepGrant, UnattendedVerdict,
};
use support::{BOUND, Client, FakeNotifier, FakeVerifier, FakeWatcher, GateWaiter, NOW_MS, Temp};

/// The flows: the one a test requests or schedules, the sub-flow it hands off, and the flow over
/// the child whose approval grants nothing.
const FLOW: &str = "ac6d5b7f-2a8e-4d4f-b1b2-6e7f8091a4e1";
const SUB: &str = "ac6d5b7f-2a8e-4d4f-b1b2-6e7f8091a4e2";
const UNGRANTED_FLOW: &str = "ac6d5b7f-2a8e-4d4f-b1b2-6e7f8091a4e3";

/// The children's ID suffixes: the one that uses the token, the one whose outputs carry it, the
/// one after them that names no slot, and the one whose approval grants nothing.
const USE: &str = "0501";
const LEAK: &str = "0502";
const AFTER: &str = "0503";
const UNGRANTED: &str = "0504";

const SLOT: &str = "fake_service_slot";
const FAKE: &str = "fake-secret-7c3e91d4a0";

/// One minute, in milliseconds.
const MINUTE: i64 = 60_000;

/// `NOW_MS` is 09:04 UTC; the daily schedule here is due at 09:10.
const DUE: i64 = NOW_MS + 6 * MINUTE;

#[cfg(test)]
mod helpers {
    use super::*;

    /// A clock the test moves by hand, in UTC.
    pub struct MovedClock(pub AtomicI64);

    impl Clock for MovedClock {
        fn now_ms(&self) -> i64 {
            self.0.load(Ordering::SeqCst)
        }

        fn time_zone(&self) -> TimeZone {
            TimeZone::UTC
        }
    }

    /// A child's command ID from its suffix.
    pub fn child_id(suffix: &str) -> String {
        format!("4b3a2c1d-0e9f-4a8b-9c7d-6e5f4a3b{suffix}")
    }

    /// The file beside the support directory a child writes.
    pub fn file(temp: &Temp, name: &str) -> std::path::PathBuf {
        temp.support.parent().unwrap().join(name)
    }

    /// The `env` that fills `SERVICE_TOKEN` from the slot.
    pub const ENV: &str = "env:\n  SERVICE_TOKEN: {secret: fake_service_slot}\n";

    /// A version 2 work command with no parameters and the frontmatter lines `members`, running
    /// `script` under `/bin/sh`.
    pub fn work(suffix: &str, name: &str, members: &str, script: &str) -> Vec<u8> {
        format!(
            "---\novercoil: 2\nid: \"{}\"\nname: {name}\ntitle: A child\nrisk: low\ncwd: /tmp\n\
             timeout_seconds: 30\n{members}---\n\n# A child\n\nRuns one process.\n\n## Run\n\n\
             ```argv\n{}\n```\n",
            child_id(suffix),
            serde_json::to_string(&json!(["/bin/sh", "-c", script])).unwrap(),
        )
        .into_bytes()
    }

    /// The child that uses the token: it writes the value to both streams with its length, which
    /// is not redacted, so a test sees the run received the whole value, then reports the value
    /// in its summary and only the length in its outputs.
    pub fn uses() -> Vec<u8> {
        work(
            USE,
            "use-token",
            &format!(
                "{ENV}outputs:\n  type: object\n  required: [length]\n  properties:\n    \
                 length: {{type: integer, minimum: 0, maximum: 1000}}\n"
            ),
            "printf 'out:%s|len:%s' \"$SERVICE_TOKEN\" \"${#SERVICE_TOKEN}\"; \
             printf 'err:%s' \"$SERVICE_TOKEN\" >&2; \
             printf '{\"overcoil_result\": 3, \"status\": \"complete\", \"summary\": \"Used %s\", \
             \"outputs\": {\"length\": %s}}' \"$SERVICE_TOKEN\" \"${#SERVICE_TOKEN}\" \
             > \"$OC_RESULT\"",
        )
    }

    /// The child whose outputs carry the token itself, which the Outputs stage refuses.
    pub fn leaks() -> Vec<u8> {
        work(
            LEAK,
            "leak-token",
            &format!(
                "{ENV}outputs:\n  type: object\n  required: [token]\n  properties:\n    \
                 token: {{type: string, maxLength: 64}}\n"
            ),
            "printf '{\"overcoil_result\": 3, \"status\": \"complete\", \
             \"outputs\": {\"token\": \"%s\"}}' \"$SERVICE_TOKEN\" > \"$OC_RESULT\"",
        )
    }

    /// The child that names no slot and writes the file `after` when it runs.
    pub fn after(temp: &Temp) -> Vec<u8> {
        work(
            AFTER,
            "after",
            "",
            &format!("printf x > '{}'", file(temp, "after").display()),
        )
    }

    /// The child that names the slot and writes the file `ungranted` when it runs, which its
    /// approval never grants the slot.
    pub fn ungranted(temp: &Temp) -> Vec<u8> {
        work(
            UNGRANTED,
            "ungranted",
            ENV,
            &format!("printf x > '{}'", file(temp, "ungranted").display()),
        )
    }

    /// A flow with the ID `id`, the text parameter `word` and its `flow` block.
    pub fn flow(id: &str, name: &str, block: &str) -> Vec<u8> {
        format!(
            "---\novercoil: 2\nid: \"{id}\"\nname: {name}\ntitle: A flow\nrisk: low\n\
             timeout_seconds: 600\nparams:\n  - name: word\n    type: text\n    \
             default: hello\n---\n\n# A flow\n\nRuns its steps.\n\n## Run\n\n```flow\n{block}```\n"
        )
        .into_bytes()
    }

    /// One step of a flow block calling the child `suffix`, which takes no inputs, with the YAML
    /// lines `members` after it.
    pub fn step(name: &str, suffix: &str, members: &str) -> String {
        format!(
            "  - id: {name}\n    command: {{id: \"{}\"}}\n{members}",
            child_id(suffix)
        )
    }

    fn next_generation(store: &Store, command_id: &str) -> u64 {
        store
            .records()
            .unwrap()
            .iter()
            .filter(|record| {
                matches!(&record.payload, Payload::Admission(admission)
                    if admission.command_id == command_id)
            })
            .count() as u64
            + 1
    }

    /// Writes a command file of either version and admits it as the app would, under
    /// `allow_scoped` with `any_valid`, granting `secrets`, and for a flow its pins and step
    /// grants; answers its pin.
    pub fn approve(
        temp: &Temp,
        store: &mut Store,
        name: &str,
        bytes: &[u8],
        secrets: Vec<SecretGrant>,
        flow: Option<(Vec<ChildPin>, Vec<StepGrant>)>,
    ) -> ChildPin {
        temp.write_command(name, bytes);
        let document = parse_document(bytes)
            .document
            .unwrap_or_else(|| panic!("{name}: {:?}", parse_document(bytes).diagnostics));
        let id = match &document {
            Document::V1(command) => command.frontmatter.id.clone(),
            Document::V2(command) => command.frontmatter.id.clone(),
        };
        let generation = next_generation(store, &id);
        store
            .append(
                Payload::Admission(Admission {
                    buttons: None,
                    command_id: id.clone(),
                    executable_digest: document.executable_digest(),
                    full_file_revision: overcoil_format::full_file_revision(bytes),
                    generation,
                    policy: Policy::AllowScoped,
                    profiles: Vec::new(),
                    root: temp.root_id.clone(),
                    schema_digest: document.schema_digest(),
                    scope: Some(Scope::AnyValid),
                    secret_grants: secrets,
                    source: overcoil_protocol::ops::Source {
                        root: "fixtures".to_owned(),
                        path: format!("{name}.md"),
                    },
                    target: None,
                    examples: None,
                    flow: flow.map(|(mut children, step_grants)| {
                        children.sort_by(|a, b| a.command_id.cmp(&b.command_id));
                        Box::new(FlowAdmission {
                            children,
                            effective_risk: Risk::Low,
                            step_grants,
                            unattended: UnattendedVerdict {
                                eligible: true,
                                reasons: Vec::new(),
                            },
                        })
                    }),
                }),
                NOW_MS,
            )
            .unwrap();
        ChildPin {
            command_id: id,
            executable_digest: document.executable_digest(),
            generation,
        }
    }

    /// The child's own grant of the slot to `SERVICE_TOKEN`.
    pub fn token() -> Vec<SecretGrant> {
        vec![SecretGrant {
            slot: SLOT.to_owned(),
            variable: "SERVICE_TOKEN".to_owned(),
        }]
    }

    /// A step's `allow_scoped` grant of the child `command_id`, covering any valid value of each
    /// of `params`.
    pub fn grant(step: &str, command_id: &str, params: &[&str]) -> StepGrant {
        StepGrant {
            command_id: command_id.to_owned(),
            policy: Policy::AllowScoped,
            scope: Some(MixedScope {
                any_valid: params.iter().map(|param| (*param).to_owned()).collect(),
                exact: BoundInputs::new(),
                kind: MixedKind::Mixed,
            }),
            step: step.to_owned(),
            target: None,
        }
    }

    pub fn db(temp: &Temp) -> rusqlite::Connection {
        temp.db()
    }

    /// The flow's step runs in claim order: the step and the run's ID.
    pub fn step_runs(temp: &Temp, flow_run_id: &str) -> Vec<(String, String)> {
        let db = db(temp);
        let mut statement = db
            .prepare(
                "SELECT s.step, s.run_id FROM flow_step_runs s JOIN runs r ON r.run_id = s.run_id
                 WHERE s.flow_run_id = ?1 ORDER BY r.rowid",
            )
            .unwrap();
        statement
            .query_map([flow_run_id], |row| Ok((row.get(0)?, row.get(1)?)))
            .unwrap()
            .collect::<Result<_, _>>()
            .unwrap()
    }

    /// The run of the flow's step `step`.
    pub fn step_run(temp: &Temp, flow_run_id: &str, step: &str) -> String {
        step_runs(temp, flow_run_id)
            .into_iter()
            .find(|(name, _)| name == step)
            .unwrap_or_else(|| panic!("{step} requested no run"))
            .1
    }

    /// The flow result its end recorded.
    pub fn flow_result(temp: &Temp, flow_run_id: &str) -> Value {
        let text: String = db(temp)
            .query_row(
                "SELECT result_json FROM run_results WHERE run_id = ?1",
                [flow_run_id],
                |row| row.get(0),
            )
            .unwrap();
        serde_json::from_str(&text).unwrap()
    }

    /// Whether any file under `dir` holds `needle`.
    pub fn stored_under(dir: &Path, needle: &str) -> bool {
        std::fs::read_dir(dir).unwrap().any(|entry| {
            let path = entry.unwrap().path();
            if path.is_dir() {
                stored_under(&path, needle)
            } else {
                std::fs::read(&path).is_ok_and(|bytes| {
                    bytes
                        .windows(needle.len())
                        .any(|window| window == needle.as_bytes())
                })
            }
        })
    }

    /// Fails when `what` holds the value.
    pub fn holds_no_value(what: &str, value: &impl std::fmt::Debug) {
        let text = format!("{value:?}");
        assert!(!text.contains(FAKE), "{what} holds the value: {text}");
    }

    /// A runtime on a clock the test moves and a scheduler waiter the test opens, with the
    /// built-in principal on the protocol endpoint and the app on the approval one.
    pub struct World {
        pub temp: Temp,
        pub clock: Arc<MovedClock>,
        pub waiter: Arc<GateWaiter>,
        pub running: Running,
        pub client: Client,
        pub app: Client,
    }

    impl World {
        pub async fn start(temp: Temp) -> Self {
            let clock = Arc::new(MovedClock(AtomicI64::new(NOW_MS + MINUTE)));
            let waiter = GateWaiter::new();
            let mut config = temp.config_with(FakeVerifier::accepting(), clock.clone());
            config.notifier = FakeNotifier::with(NotificationState::Authorized);
            config.waiter = waiter.clone();
            let watcher = FakeWatcher::new();
            config.watcher = watcher.clone();
            let running = start(config).await.unwrap();
            watcher.until_watched(1).await;
            let mut client = Client::connect(&running.protocol_socket()).await;
            assert!(client.authenticate(&temp.credential()).await.ok);
            let mut app = Client::connect(&running.approval_socket()).await;
            assert!(app.hello().await.ok);
            Self {
                temp,
                clock,
                waiter,
                running,
                client,
                app,
            }
        }

        /// Sets the slot to the fake value in the app, as the person does.
        pub async fn set_slot(&mut self) {
            let issued = self
                .app
                .call(
                    "decision.challenge",
                    json!({"secret_set": {"slot": SLOT}}),
                    None,
                )
                .await;
            let challenge = &issued.result.expect("a challenge")["challenge"];
            let set = self
                .app
                .call(
                    "decision.secret_set",
                    json!({"slot": SLOT, "value": FAKE, "presence": support::answering(challenge)}),
                    None,
                )
                .await;
            assert!(set.ok, "{:?}", set.error);
        }

        /// Requests the flow `id` as the built-in principal, answering its run's ID and the state
        /// the request left it in.
        pub async fn request(&self, id: &str, request_id: &str) -> (String, String) {
            let mut inputs = Map::new();
            inputs.insert("word".to_owned(), Value::from("hi"));
            self.running
                .request_flow(
                    &self.temp.credential().principal_id,
                    id,
                    &inputs,
                    request_id,
                )
                .await
                .unwrap()
        }

        /// The answer to `op` for the run `run_id`, which must succeed.
        pub async fn read(&mut self, op: &str, run_id: &str) -> Map<String, Value> {
            let params = if op == "run.output" {
                json!({"run_id": run_id, "after_seq": 0, "limit": 1000})
            } else {
                json!({"run_id": run_id})
            };
            let answered = self.client.call(op, params, None).await;
            assert!(answered.ok, "{op}: {:?}", answered.error);
            answered.result.unwrap()
        }

        /// Every byte of the run's stored output, both streams, in order.
        pub async fn output(&mut self, run_id: &str) -> String {
            self.read("run.output", run_id).await["chunks"]
                .as_array()
                .unwrap()
                .iter()
                .filter_map(|chunk| chunk["data"].as_str())
                .collect()
        }

        /// The step run of the child that uses the token received the whole value in its
        /// granted variable, and its output, its result and its run record hold only the
        /// redaction marker or the slot's name.
        pub async fn delivered(&mut self, run_id: &str) {
            let output = self.output(run_id).await;
            assert!(
                output.contains(&format!("len:{}", FAKE.len())),
                "the step received the whole value: {output}"
            );
            assert!(output.contains("out:[redacted]"), "{output}");
            assert!(output.contains("err:[redacted]"), "{output}");
            holds_no_value("the output", &output);

            let result = self.read("result.get", run_id).await;
            assert_eq!(result["state"], "succeeded", "{result:?}");
            assert_eq!(result["result"]["summary"], "Used [redacted]");
            assert_eq!(
                result["result"]["outputs"],
                json!({"length": FAKE.len()}),
                "outputs that hold no value are accepted"
            );
            assert_eq!(result["task_outcome"]["status"], "complete");
            holds_no_value("result.get", &result);

            let status = self.read("run.status", run_id).await;
            let variable = status["run"]["environment"]
                .as_array()
                .unwrap()
                .iter()
                .find(|variable| variable["name"] == "SERVICE_TOKEN")
                .unwrap_or_else(|| panic!("no SERVICE_TOKEN: {status:?}"))
                .clone();
            assert_eq!(variable["source"], "secret");
            assert_eq!(variable["slot"], SLOT);
            holds_no_value("run.status", &status);
        }

        /// The flow run's step rows, its status and its result, read over the protocol, and the
        /// flow result its end recorded, none holding the value.
        pub async fn reports_no_value(&mut self, flow_run: &str) {
            for op in ["run.steps", "run.status", "result.get"] {
                let answered = self.read(op, flow_run).await;
                holds_no_value(op, &answered);
            }
            holds_no_value("the flow result", &flow_result(&self.temp, flow_run));
        }

        /// Stops the runtime and checks that no byte it stored holds the value, which the
        /// keychain still does.
        pub async fn stop(self) {
            self.running.stop().await;
            assert!(
                !stored_under(&self.temp.support, FAKE),
                "no stored byte holds the value"
            );
            assert_eq!(self.temp.keys.secret(SLOT).unwrap().expose(), FAKE);
        }
    }
}

use helpers::*;

/// `ARCHITECTURE.md` §10.2, secrets: a step whose child's own approval grants the slot receives the value
/// in the granted variable, and nothing the flow reports holds it. The first step's output and
/// summary carry the marker, its outputs, which hold only the length, are accepted and become
/// the flow's, and its summary is the flow's. The second step's outputs carry the value itself,
/// so they are refused with `outputs_redacted` and its task fails, which the flow goes on past.
/// No step row, flow result or stored byte holds the value.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_granted_slot_reaches_a_flow_step_and_nothing_the_flow_reports() {
    let temp = Temp::new();
    {
        let mut store = temp.open_store();
        temp.register_root(&mut store);
        let uses = approve(&temp, &mut store, "use-token", &uses(), token(), None);
        let leaks = approve(&temp, &mut store, "leak-token", &leaks(), token(), None);
        let block = format!(
            "steps:\n{}{}outputs:\n  length: {{from: use, output: /length}}\nresult: [use]\n",
            step("use", USE, ""),
            step("leak", LEAK, "    on_failure: continue\n"),
        );
        approve(
            &temp,
            &mut store,
            "uses-token",
            &flow(FLOW, "uses-token", &block),
            Vec::new(),
            Some((
                vec![uses.clone(), leaks.clone()],
                vec![
                    grant("use", &uses.command_id, &[]),
                    grant("leak", &leaks.command_id, &[]),
                ],
            )),
        );
    }
    let mut world = World::start(temp).await;
    world.set_slot().await;

    let (flow_run, state) = world.request(FLOW, "f-1").await;
    assert_eq!(state, "queued");
    let ended = world.client.wait_for_run(&flow_run).await;
    assert_eq!(ended["state"], "succeeded", "{ended:?}");

    let used = step_run(&world.temp, &flow_run, "use");
    world.delivered(&used).await;

    let leaked = step_run(&world.temp, &flow_run, "leak");
    let result = world.read("result.get", &leaked).await;
    assert_eq!(result["state"], "succeeded", "its process exited 0");
    assert_eq!(result["result"]["outputs"], Value::Null, "{result:?}");
    let codes: Vec<&Value> = result["result_diagnostics"]
        .as_array()
        .unwrap()
        .iter()
        .map(|diagnostic| &diagnostic["code"])
        .collect();
    assert!(codes.contains(&&json!("outputs_redacted")), "{result:?}");
    assert_eq!(result["task_outcome"]["status"], "failed");
    holds_no_value("the refused outputs' result", &result);

    let recorded = flow_result(&world.temp, &flow_run);
    assert_eq!(recorded["state"], "succeeded");
    assert_eq!(recorded["result_step"], "use");
    assert_eq!(recorded["summary"], "Used [redacted]");
    assert_eq!(recorded["task_status"], "complete");
    assert_eq!(recorded["outputs"], json!({"length": FAKE.len()}));
    assert_eq!(recorded["continued_past_failure"], true);
    assert_eq!(recorded["steps"]["use"]["failed"], false);
    assert_eq!(recorded["steps"]["leak"]["failed"], true);
    assert_eq!(recorded["steps"]["leak"]["task_status"], "failed");
    world.reports_no_value(&flow_run).await;
    world.stop().await;
}

/// A step's slot that doesn't resolve fails closed at the step's boundary: before the person
/// sets it, and while the keychain needs a person, the step's run ends `rejected` with
/// `secret_unavailable` naming the slot and the reason, with no process and no value, and the
/// step after it never runs. A child whose own approval doesn't grant the slot its file names is
/// a pin that doesn't hold, so its flow is refused at its boundary and nothing of it starts.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_step_whose_slot_cannot_resolve_or_is_not_granted_fails_closed() {
    let temp = Temp::new();
    {
        let mut store = temp.open_store();
        temp.register_root(&mut store);
        let uses = approve(&temp, &mut store, "use-token", &uses(), token(), None);
        let after = approve(&temp, &mut store, "after", &after(&temp), Vec::new(), None);
        let block = format!(
            "steps:\n{}{}",
            step("use", USE, ""),
            step("after", AFTER, ""),
        );
        approve(
            &temp,
            &mut store,
            "uses-token",
            &flow(FLOW, "uses-token", &block),
            Vec::new(),
            Some((
                vec![uses.clone(), after.clone()],
                vec![
                    grant("use", &uses.command_id, &[]),
                    grant("after", &after.command_id, &[]),
                ],
            )),
        );
        let ungranted = approve(
            &temp,
            &mut store,
            "ungranted",
            &ungranted(&temp),
            Vec::new(),
            None,
        );
        approve(
            &temp,
            &mut store,
            "over-ungranted",
            &flow(
                UNGRANTED_FLOW,
                "over-ungranted",
                &format!("steps:\n{}", step("use", UNGRANTED, "")),
            ),
            Vec::new(),
            Some((
                vec![ungranted.clone()],
                vec![grant("use", &ungranted.command_id, &[])],
            )),
        );
    }
    let mut world = World::start(temp).await;

    for (failure, reason) in [
        (None, "slot_missing"),
        (Some(SecretFailure::Locked), "keychain_locked"),
    ] {
        if failure.is_some() {
            world.set_slot().await;
        }
        world.temp.keys.set_secret_failure(failure);
        let (flow_run, state) = world.request(FLOW, &format!("f-{reason}")).await;
        assert_eq!(state, "queued", "{reason}");
        let ended = world.client.wait_for_run(&flow_run).await;
        assert_eq!(ended["state"], "failed", "{reason}: {ended:?}");

        let used = step_run(&world.temp, &flow_run, "use");
        let status = world.read("run.status", &used).await;
        let run = &status["run"];
        assert_eq!(run["state"], "rejected", "{reason}: {run:?}");
        assert_eq!(run["rejection"]["code"], "secret_unavailable");
        assert_eq!(
            run["rejection"]["details"],
            json!({"reason": reason, "slot": SLOT})
        );
        assert!(run["started_at"].is_null(), "no process: {run:?}");

        let recorded = flow_result(&world.temp, &flow_run);
        assert_eq!(recorded["steps"]["use"]["settled"], "ran");
        assert_eq!(recorded["steps"]["use"]["run_state"], "rejected");
        assert_eq!(recorded["steps"]["use"]["failed"], true);
        assert_eq!(recorded["steps"]["after"]["settled"], "skipped");
        assert!(!file(&world.temp, "after").exists(), "{reason}");
        world.reports_no_value(&flow_run).await;
    }
    world.temp.keys.set_secret_failure(None);

    let (refused, state) = world.request(UNGRANTED_FLOW, "f-ungranted").await;
    assert_eq!(state, "rejected");
    let status = world.read("run.status", &refused).await;
    assert_eq!(status["run"]["rejection"]["code"], "not_approved");
    assert_eq!(
        status["run"]["rejection"]["details"]["reason"],
        "child_changed"
    );
    assert!(step_runs(&world.temp, &refused).is_empty());
    assert!(!file(&world.temp, "ungranted").exists());
    world.stop().await;
}

/// A flow hands a sub-flow off detached, as the owner's triage hands each issue to its fix: the
/// sub-flow's step receives the value its child's approval grants, and the detached run's output,
/// result and flow result hold only the marker, as the parent's report holds no value.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_detached_sub_flows_step_receives_the_slot() {
    let temp = Temp::new();
    {
        let mut store = temp.open_store();
        temp.register_root(&mut store);
        let uses = approve(&temp, &mut store, "use-token", &uses(), token(), None);
        let sub = approve(
            &temp,
            &mut store,
            "fix",
            &flow(
                SUB,
                "fix",
                &format!("steps:\n{}result: [use]\n", step("use", USE, "")),
            ),
            Vec::new(),
            Some((
                vec![uses.clone()],
                vec![grant("use", &uses.command_id, &[])],
            )),
        );
        let block = format!(
            "steps:\n  - id: fix\n    flow: {{id: \"{SUB}\"}}\n    inputs: {{word: {{input: \
             word}}}}\n    detach: {{dedupe_key: {{input: word}}, max_live: 3, max_per_day: 6}}\n"
        );
        approve(
            &temp,
            &mut store,
            "hands",
            &flow(FLOW, "hands", &block),
            Vec::new(),
            Some((vec![sub], vec![grant("fix", SUB, &["word"])])),
        );
    }
    let mut world = World::start(temp).await;
    world.set_slot().await;

    let (flow_run, state) = world.request(FLOW, "f-1").await;
    assert_eq!(state, "queued");
    let ended = world.client.wait_for_run(&flow_run).await;
    assert_eq!(ended["state"], "succeeded", "{ended:?}");
    let detached: String = db(&world.temp)
        .query_row(
            "SELECT run_id FROM flow_step_runs
             WHERE flow_run_id = ?1 AND step = 'fix' AND detached = 1",
            [&flow_run],
            |row| row.get(0),
        )
        .unwrap();
    let fixed = world.client.wait_for_run(&detached).await;
    assert_eq!(fixed["state"], "succeeded", "{fixed:?}");

    let used = step_run(&world.temp, &detached, "use");
    world.delivered(&used).await;
    let recorded = flow_result(&world.temp, &detached);
    assert_eq!(recorded["result_step"], "use");
    assert_eq!(recorded["summary"], "Used [redacted]");
    world.reports_no_value(&detached).await;
    world.reports_no_value(&flow_run).await;
    world.stop().await;
}

/// A flow the person turned on to run daily, with nobody there: at 09:10 the scheduler requests
/// its run, whose step receives the value its child's approval grants, and nothing the run
/// reports holds it.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_scheduled_flows_step_receives_the_slot() {
    let temp = Temp::new();
    {
        let mut store = temp.open_store();
        temp.register_root(&mut store);
        let uses = approve(&temp, &mut store, "use-token", &uses(), token(), None);
        approve(
            &temp,
            &mut store,
            "daily-token",
            &support::file_schedules::with_schedule(
                &flow(
                    FLOW,
                    "daily-token",
                    &format!("steps:\n{}result: [use]\n", step("use", USE, "")),
                ),
                &json!([{"timing": {"kind": "daily", "times": ["09:10"], "time_zone": "UTC"}}]),
            ),
            Vec::new(),
            Some((
                vec![uses.clone()],
                vec![grant("use", &uses.command_id, &[])],
            )),
        );
    }
    let mut world = World::start(temp).await;
    world.set_slot().await;

    // The flow's file holds its schedule, which the version's tap in the app turns on.
    let schedule_id =
        support::file_schedules::approve_as_admitted(&world.temp, &mut world.app, FLOW)
            .await
            .remove(0);

    world.clock.0.store(DUE + 1_000, Ordering::SeqCst);
    world.waiter.nudge();
    let flow_run = tokio::time::timeout(BOUND, async {
        loop {
            let found: Option<(String, Option<String>)> = db(&world.temp)
                .query_row(
                    "SELECT outcome, run_id FROM occurrences
                     WHERE schedule_id = ?1 AND due_at = ?2 AND outcome != 'queued'",
                    rusqlite::params![schedule_id, DUE],
                    |row| Ok((row.get(0)?, row.get(1)?)),
                )
                .ok();
            if let Some((outcome, run)) = found {
                assert_eq!(outcome, "dispatched");
                return run.unwrap();
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .unwrap_or_else(|_| panic!("the occurrence at {DUE} never settled"));
    let ended = world.app.wait_for_run(&flow_run).await;
    assert_eq!(ended["state"], "succeeded", "{ended:?}");
    assert_eq!(ended["requested_by"]["kind"], "schedule");

    let used = step_run(&world.temp, &flow_run, "use");
    world.delivered(&used).await;
    assert_eq!(
        flow_result(&world.temp, &flow_run)["summary"],
        "Used [redacted]"
    );
    world.reports_no_value(&flow_run).await;
    world.stop().await;
}
