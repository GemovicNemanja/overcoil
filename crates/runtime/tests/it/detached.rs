//! A flow's detached hand-offs with a real runtime (`spec/protocol/operations.md`, detached runs;
//! `spec/policy/flows.md`; `spec/storage/transactions.md`, step.hand_off): a step with `detach`
//! hands its child off as a run of its own that the flow doesn't wait for, deduplicated by its
//! key for 7 days and within its live and daily caps, and makes an offer holding the key over a
//! cap. The run passes every gate of a step run at its own boundary, whether or not its flow still
//! runs, never receives its flow's scratch folder, outlives its flow's end and any stop of it,
//! and is read and listed as a run of the flow's requester. The flows and children are approved
//! by writing their admissions, as the app's approval would, the flows are requested in process,
//! as only a debug build can, and the clock is moved by hand.

#![cfg(debug_assertions)]

use crate::support;

use std::path::PathBuf;
use std::sync::atomic::{AtomicI64, Ordering};
use std::sync::{Arc, Condvar, Mutex};
use std::time::Duration;

use jiff::Timestamp;
use jiff::tz::TimeZone;
use serde_json::{Map, Value, json};
use tokio::runtime::RuntimeFlavor;

use overcoil_format::{Document, Risk, parse_document};
use overcoil_runtime::clock::Clock;
use overcoil_runtime::notifications::NotificationState;
use overcoil_runtime::serve::{Running, start};
use overcoil_store::invocation::{BoundInputs, MixedKind, MixedScope, Scope};
use overcoil_store::open::Store;
use overcoil_store::policy::{
    Admission, ChildPin, FlowAdmission, Payload, Policy, Revocation, RevocationSubject, StepGrant,
    UnattendedVerdict,
};
use support::{BOUND, Client, FakeNotifier, FakeVerifier, NOW_MS, OUTLASTING_SECONDS, Temp};

const FLOW: &str = "ac6d5b7f-2a8e-4d4f-b1b2-6e7f8091a2f1";
const FIX: &str = "0001";
const OTHER: &str = "0002";
const TIDY: &str = "0003";

#[cfg(test)]
mod helpers {
    use super::*;

    /// A clock a test moves by hand, set to a time zone of its choosing.
    pub struct ZonedClock {
        pub now: AtomicI64,
        pub zone: TimeZone,
    }

    impl ZonedClock {
        pub fn at(now: i64, zone: &str) -> Arc<Self> {
            Arc::new(Self {
                now: AtomicI64::new(now),
                zone: TimeZone::get(zone).unwrap(),
            })
        }

        pub fn set(&self, now: i64) {
            self.now.store(now, Ordering::SeqCst);
        }
    }

    impl Clock for ZonedClock {
        fn now_ms(&self) -> i64 {
            self.now.load(Ordering::SeqCst)
        }

        fn time_zone(&self) -> TimeZone {
            self.zone.clone()
        }
    }

    /// A child's command ID from its suffix.
    pub fn child_id(suffix: &str) -> String {
        format!("4b3a2c1d-0e9f-4a8b-9c7d-6e5f4a3b{suffix}")
    }

    /// The folder beside the support directory the children wait on.
    pub fn base(temp: &Temp) -> PathBuf {
        temp.support.parent().unwrap().to_path_buf()
    }

    /// Lets the run `run_id` of a child that waits end; `all` lets every one end.
    pub fn release(temp: &Temp, run_id: &str) {
        std::fs::write(base(temp).join(run_id), b"").unwrap();
    }

    /// A version 1 child with the text parameter `word`, running `script` under `/bin/sh` within
    /// a timeout no test reaches.
    pub fn command(suffix: &str, name: &str, script: &str) -> Vec<u8> {
        let argv = serde_json::to_string(&json!(["/bin/sh", "-c", script])).unwrap();
        format!(
            "---\novercoil: 1\nid: \"{}\"\nname: {name}\ntitle: A child\nrisk: low\ncwd: /tmp\n\
             timeout_seconds: 3600\nparams:\n  - name: word\n    type: text\n    \
             default: hello\n---\n\n# A child\n\nRuns one process.\n\n## Run\n\n```argv\n\
             {argv}\n```\n",
            child_id(suffix)
        )
        .into_bytes()
    }

    /// A child that runs until the test releases its run, or every run.
    pub fn waiting(temp: &Temp, suffix: &str, name: &str) -> Vec<u8> {
        command(suffix, name, &wait_script(temp))
    }

    /// A version 2 work command with the text parameter `word` and the frontmatter lines
    /// `members`, running `script` under `/bin/sh` within a timeout no test reaches.
    pub fn work(suffix: &str, name: &str, members: &str, script: &str) -> Vec<u8> {
        let argv = serde_json::to_string(&json!(["/bin/sh", "-c", script])).unwrap();
        format!(
            "---\novercoil: 2\nid: \"{}\"\nname: {name}\ntitle: A work command\nrisk: low\n\
             cwd: /tmp\ntimeout_seconds: 3600\nparams:\n  - name: word\n    type: text\n    \
             default: hello\n{members}---\n\n# A work command\n\nRuns one process.\n\n\
             ## Run\n\n```argv\n{argv}\n```\n",
            child_id(suffix)
        )
        .into_bytes()
    }

    /// The shell loop that runs until the test releases the run, or every run.
    pub fn wait_script(temp: &Temp) -> String {
        format!(
            "while [ ! -e '{dir}/'\"$OC_RUN_ID\" ] && [ ! -e '{dir}/all' ]; do /bin/sleep 0.01; done",
            dir = base(temp).display()
        )
    }

    /// A flow with the text parameter `word` and its `flow` block, within a timeout no test
    /// reaches.
    pub fn flow(block: &str) -> Vec<u8> {
        flow_within(block, OUTLASTING_SECONDS)
    }

    /// A flow with the text parameter `word` and its `flow` block, timing out after
    /// `timeout_seconds`.
    pub fn flow_within(block: &str, timeout_seconds: u32) -> Vec<u8> {
        format!(
            "---\novercoil: 2\nid: \"{FLOW}\"\nname: hands\ntitle: Hand each item off\n\
             risk: low\ntimeout_seconds: {timeout_seconds}\nparams:\n  - name: word\n    \
             type: text\n    default: hello\n---\n\n# Hand each item off\n\nHands its items \
             off.\n\n## Run\n\n```flow\n{block}```\n"
        )
        .into_bytes()
    }

    /// A step named `name` calling the child `suffix`, binding its `word` to `word`, with the YAML
    /// lines `members` after it.
    pub fn step(name: &str, suffix: &str, word: &str, members: &str) -> String {
        format!(
            "  - id: {name}\n    command: {{id: \"{}\"}}\n    inputs: {{word: {word}}}\n{members}",
            child_id(suffix)
        )
    }

    /// `detach` keyed on `key`, within the caps given.
    pub fn detach(key: &str, max_live: u64, max_per_day: u64) -> String {
        format!(
            "    detach: {{dedupe_key: {key}, max_live: {max_live}, max_per_day: {max_per_day}}}\n"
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
    /// `allow_scoped` with `any_valid` and, for a flow, its pins and step grants, answering its
    /// pin.
    pub fn approve(
        temp: &Temp,
        store: &mut Store,
        name: &str,
        bytes: &[u8],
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
                    secret_grants: Vec::new(),
                    source: overcoil_protocol::ops::Source {
                        root: "fixtures".to_owned(),
                        path: format!("{name}.md"),
                    },
                    target: None,
                    examples: None,
                    flow: flow.map(|(children, step_grants)| {
                        Box::new(FlowAdmission {
                            children,
                            effective_risk: Risk::Low,
                            step_grants,
                            unattended: UnattendedVerdict {
                                eligible: false,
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

    /// A step's grant of the child `suffix` under `policy`: an `allow_scoped` one covers any valid
    /// `word`.
    pub fn grant(step: &str, suffix: &str, policy: Policy) -> StepGrant {
        StepGrant {
            command_id: child_id(suffix),
            policy,
            scope: (policy == Policy::AllowScoped).then(|| MixedScope {
                any_valid: vec!["word".to_owned()],
                exact: BoundInputs::new(),
                kind: MixedKind::Mixed,
            }),
            step: step.to_owned(),
            target: None,
        }
    }

    pub fn db(temp: &Temp) -> rusqlite::Connection {
        rusqlite::Connection::open(temp.support.join("store").join("overcoil.db")).unwrap()
    }

    pub async fn local(temp: &Temp, running: &Running) -> Client {
        let mut client = Client::connect(&running.protocol_socket()).await;
        assert!(client.authenticate(&temp.credential()).await.ok);
        client
    }

    /// The app, on the approval endpoint, which the accepting verifier lets through.
    pub async fn app(running: &Running) -> Client {
        let mut client = Client::connect(&running.approval_socket()).await;
        assert!(client.hello().await.ok);
        client
    }

    /// Requests the flow with `word` as the built-in principal, answering its run's ID once it
    /// queued.
    pub async fn request(temp: &Temp, running: &Running, word: &str, request_id: &str) -> String {
        let mut inputs = Map::new();
        inputs.insert("word".to_owned(), Value::from(word));
        let (run_id, state) = running
            .request_flow(&temp.credential().principal_id, FLOW, &inputs, request_id)
            .await
            .unwrap();
        assert_eq!(state, "queued");
        run_id
    }

    /// Waits within the bound until `read` answers some value, and answers it.
    pub async fn until<T>(what: &str, read: impl Fn() -> Option<T>) -> T {
        tokio::time::timeout(BOUND, async {
            loop {
                if let Some(value) = read() {
                    return value;
                }
                tokio::time::sleep(Duration::from_millis(25)).await;
            }
        })
        .await
        .unwrap_or_else(|_| panic!("{what} never happened within the bound"))
    }

    /// How one instance of the flow's step settled: its settlement, its reason, and the run or
    /// offer holding its key when it was deduplicated.
    pub type Settled = (
        Option<String>,
        Option<String>,
        Option<String>,
        Option<String>,
    );

    pub fn settled(temp: &Temp, flow_run_id: &str, step: &str, items: &str) -> Settled {
        db(temp)
            .query_row(
                "SELECT settled, reason, duplicate_of_run_id, duplicate_of_offer_id
                 FROM flow_steps WHERE flow_run_id = ?1 AND step = ?2 AND items_json = ?3",
                [flow_run_id, step, items],
                |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?)),
            )
            .unwrap()
    }

    /// The run an instance handed off, or the offer it made, when it did.
    pub fn handed_off(temp: &Temp, flow_run_id: &str, step: &str, items: &str) -> Option<String> {
        db(temp)
            .query_row(
                "SELECT run_id FROM flow_step_runs
                 WHERE flow_run_id = ?1 AND step = ?2 AND items_json = ?3 AND detached = 1",
                [flow_run_id, step, items],
                |row| row.get(0),
            )
            .ok()
    }

    pub fn offer_of(temp: &Temp, flow_run_id: &str, step: &str, items: &str) -> Option<String> {
        db(temp)
            .query_row(
                "SELECT offer_id FROM offers
                 WHERE flow_run_id = ?1 AND step = ?2 AND items_json = ?3",
                [flow_run_id, step, items],
                |row| row.get(0),
            )
            .ok()
    }

    pub fn run_state(temp: &Temp, run_id: &str) -> String {
        db(temp)
            .query_row(
                "SELECT state FROM runs WHERE run_id = ?1",
                [run_id],
                |row| row.get(0),
            )
            .unwrap()
    }

    /// Waits until the run is in `state`.
    pub async fn reaches(temp: &Temp, run_id: &str, state: &str) {
        until(&format!("{run_id} {state}"), || {
            (run_state(temp, run_id) == state).then_some(())
        })
        .await;
    }

    /// The runtime over `temp` with `clock`, the notifier `notifier` and the limits given.
    pub async fn start_with(
        temp: &Temp,
        clock: Arc<dyn Clock>,
        notifier: &Arc<FakeNotifier>,
        limits: overcoil_runtime::gates::Limits,
    ) -> Running {
        let mut config = temp.config_with(FakeVerifier::accepting(), clock);
        config.notifier = notifier.clone();
        config.limits = limits;
        start(config).await.unwrap()
    }

    pub fn notifier() -> Arc<FakeNotifier> {
        FakeNotifier::with(NotificationState::Authorized)
    }

    /// Answers a run's confirmation as the app does, with the fingerprint `run.pending` reports.
    pub async fn confirm(app: &mut Client, run_id: &str) {
        let pending = app.call("run.pending", json!({}), None).await;
        let runs = pending.result.expect("run.pending answers")["runs"].clone();
        let run = runs
            .as_array()
            .unwrap()
            .iter()
            .find(|run| run["run_id"] == run_id)
            .unwrap_or_else(|| panic!("{run_id} is pending: {runs}"))
            .clone();
        let presence = app
            .run_presence(run_id, &run["invocation_fingerprint"])
            .await;
        let answered = app
            .call(
                "decision.confirm_run",
                json!({
                    "run_id": run_id,
                    "answer": "confirm",
                    "invocation_fingerprint": run["invocation_fingerprint"],
                    "target": null,
                    "presence": presence
                }),
                None,
            )
            .await;
        assert!(answered.ok, "{:?}", answered.error);
    }

    /// What one hand-off made: its run or its offer.
    pub type Made = (Option<String>, Option<String>);

    /// What one hand-off of a `detached.json` case did, in the case's terms, with what each
    /// earlier hand-off made.
    pub fn outcome(made: &[Made], settled: &Settled) -> Value {
        let held_by = |id: &Option<String>, of: fn(&Made) -> &Option<String>| {
            id.as_ref()
                .and_then(|id| made.iter().position(|each| of(each).as_ref() == Some(id)))
        };
        let (settlement, reason, by_run, by_offer) = settled;
        let holder = held_by(by_run, |each| &each.0).or(held_by(by_offer, |each| &each.1));
        json!({
            "outcome": settlement,
            "reason": reason,
            "held_by": holder,
        })
    }

    /// The flow's composed result.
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

    pub fn instant(text: &str) -> i64 {
        text.parse::<Timestamp>().unwrap().as_millisecond()
    }

    /// A clock a test moves by hand whose first reading of its time zone, which a hand-off makes
    /// after its evaluation read the flow and before the hand-off's transaction, waits until the
    /// test lets it go, within the bound.
    pub struct ZoneGate {
        pub now: AtomicI64,
        /// Whether the time zone was read, and whether the test let that reading go.
        state: Mutex<(bool, bool)>,
        changed: Condvar,
    }

    impl ZoneGate {
        pub fn at(now: i64) -> Arc<Self> {
            Arc::new(Self {
                now: AtomicI64::new(now),
                state: Mutex::new((false, false)),
                changed: Condvar::new(),
            })
        }

        pub fn reached(&self) -> bool {
            self.state.lock().unwrap().0
        }

        pub fn release(&self) {
            self.state.lock().unwrap().1 = true;
            self.changed.notify_all();
        }

        fn wait_first(&self) {
            let mut state = self.state.lock().unwrap();
            if state.0 {
                return;
            }
            state.0 = true;
            let (_state, waited) = self
                .changed
                .wait_timeout_while(state, BOUND, |state| !state.1)
                .unwrap();
            assert!(!waited.timed_out(), "the test never let the hand-off go");
        }
    }

    impl Clock for ZoneGate {
        fn now_ms(&self) -> i64 {
            self.now.load(Ordering::SeqCst)
        }

        fn time_zone(&self) -> TimeZone {
            // The hand-off reads the zone on a runtime worker, whose next task may be the one the
            // test waits on, so a waiting read first hands that worker's tasks to another thread.
            let on_worker = tokio::runtime::Handle::try_current()
                .is_ok_and(|runtime| runtime.runtime_flavor() == RuntimeFlavor::MultiThread);
            if on_worker {
                tokio::task::block_in_place(|| self.wait_first());
            } else {
                self.wait_first();
            }
            TimeZone::UTC
        }
    }

    /// A world where the flow hands the child `fix` off once a run of `fix` requested outside the
    /// flow runs, so the detached run waits in `queued` behind it after its flow ended, once the
    /// person confirmed it when its step's grant is `confirm`. The command `other` runs at once.
    pub struct Behind {
        pub temp: Temp,
        pub clock: Arc<ZonedClock>,
        pub running: Running,
        pub client: Client,
        /// The app, which still reads runs in lockdown.
        pub app: Client,
        pub flow_run: String,
        pub blocker: String,
        pub detached: String,
    }

    pub async fn queued_behind(policy: Policy) -> Behind {
        let temp = Temp::new();
        let mut store = temp.open_store();
        temp.register_root(&mut store);
        let pin = approve(&temp, &mut store, "fix", &waiting(&temp, FIX, "fix"), None);
        approve(
            &temp,
            &mut store,
            "other",
            &command(OTHER, "other", "exit 0"),
            None,
        );
        let block = format!(
            "steps:\n{}{}",
            step("fix", FIX, "{input: word}", ""),
            detach("{input: word}", 2, 10)
        );
        approve(
            &temp,
            &mut store,
            "hands",
            &flow(&block),
            Some((vec![pin], vec![grant("fix", FIX, policy)])),
        );
        drop(store);
        let clock = ZonedClock::at(NOW_MS, "UTC");
        let running = start_with(
            &temp,
            clock.clone(),
            &notifier(),
            overcoil_runtime::gates::Limits::default(),
        )
        .await;
        let mut client = local(&temp, &running).await;
        let mut app = app(&running).await;
        let blocker = ok_run(&mut client, "fix", "b-1").await;
        reaches(&temp, &blocker, "running").await;
        let flow_run = request(&temp, &running, "issue-1", "h-1").await;
        assert_eq!(client.wait_for_run(&flow_run).await["state"], "succeeded");
        let detached = handed_off(&temp, &flow_run, "fix", "[]").unwrap();
        if policy == Policy::Confirm {
            reaches(&temp, &detached, "awaiting_confirmation").await;
            confirm(&mut app, &detached).await;
        }
        reaches(&temp, &detached, "queued").await;
        Behind {
            temp,
            clock,
            running,
            client,
            app,
            flow_run,
            blocker,
            detached,
        }
    }

    /// Requests `command` with its defaults through `run.request`, answering the run's ID.
    pub async fn ok_run(client: &mut Client, command: &str, request_id: &str) -> String {
        let response = client
            .call(
                "run.request",
                json!({"command": command, "inputs": {}, "expected_schema_digest": null}),
                Some(request_id),
            )
            .await;
        assert!(response.ok, "{command}: {:?}", response.error);
        response.result.unwrap()["run_id"]
            .as_str()
            .unwrap()
            .to_owned()
    }

    /// The run's parentage, as `run.status` reports it.
    pub async fn parent(client: &mut Client, run_id: &str) -> Value {
        let status = client
            .call("run.status", json!({"run_id": run_id}), None)
            .await;
        status.result.unwrap()["run"]["parent"].clone()
    }
}

use helpers::*;

/// Every case of `spec/protocol/fixtures/detached.json`, each in a world of its own: one flow with
/// one detached step of a child that runs until the test lets it end, on a clock set to the
/// case's time zone and moved to each event's instant. Each hand-off is one run of the flow with
/// the key as its input, which ends once its step settles; a case whose keys aren't all strings
/// has only hand-offs, made by one run of the flow whose step fans out over the keys. A run ends
/// when the test lets it, and the app takes or dismisses an offer; an offer expires as the
/// clock passes its end.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn every_detached_case_hands_off_dedupes_and_caps() {
    let manifest = overcoil_fixtures::Manifest::load("protocol", "detached").unwrap();
    for case in &manifest.cases {
        let name = case.name.as_str();
        let input = &case.input().unwrap()["json"];
        let events = input["events"].as_array().unwrap();
        let max_live = input["step"]["max_live"].as_u64().unwrap();
        let max_per_day = input["step"]["max_per_day"].as_u64().unwrap();
        let first_at = instant(events[0]["at"].as_str().unwrap());
        let clock = ZonedClock::at(first_at, input["time_zone"].as_str().unwrap());
        let keys: Vec<&Value> = events.iter().filter_map(|e| e.get("hand_off")).collect();
        let fans_out = keys.iter().any(|key| !key.is_string());

        let temp = Temp::new();
        let mut store = temp.open_store();
        temp.register_root(&mut store);
        let pin = approve(&temp, &mut store, "fix", &waiting(&temp, FIX, "fix"), None);
        let block = if fans_out {
            assert!(
                events.iter().all(|event| event.get("hand_off").is_some()),
                "{name}: a case whose keys aren't all strings has only hand-offs"
            );
            format!(
                "steps:\n{}    for_each: {{over: {{literal: {}}}, as: key, max_items: {}, max_parallel: 1}}\n{}",
                step("fix", FIX, "hi", ""),
                Value::Array(keys.iter().map(|key| (*key).clone()).collect()),
                keys.len(),
                detach("{each: key, path: \"\"}", max_live, max_per_day)
            )
        } else {
            format!(
                "steps:\n{}{}",
                step("fix", FIX, "{input: word}", ""),
                detach("{input: word}", max_live, max_per_day)
            )
        };
        approve(
            &temp,
            &mut store,
            "hands",
            &flow(&block),
            Some((vec![pin], vec![grant("fix", FIX, Policy::AllowScoped)])),
        );
        drop(store);
        let notifier = notifier();
        let running = start_with(
            &temp,
            clock.clone(),
            &notifier,
            overcoil_runtime::gates::Limits::default(),
        )
        .await;
        let mut client = local(&temp, &running).await;
        let mut app = app(&running).await;

        let mut made: Vec<Made> = Vec::new();
        let mut outcomes = Vec::new();
        let mut taken = Vec::new();
        if fans_out {
            let flow_run = request(&temp, &running, "hi", "h-0").await;
            assert_eq!(client.wait_for_run(&flow_run).await["state"], "succeeded");
            for index in 0..keys.len() {
                let items = format!("[{index}]");
                let row = settled(&temp, &flow_run, "fix", &items);
                outcomes.push(outcome(&made, &row));
                made.push((
                    handed_off(&temp, &flow_run, "fix", &items),
                    offer_of(&temp, &flow_run, "fix", &items),
                ));
            }
        } else {
            for (index, event) in events.iter().enumerate() {
                clock.set(instant(event["at"].as_str().unwrap()));
                if let Some(key) = event.get("hand_off") {
                    let flow_run = request(
                        &temp,
                        &running,
                        key.as_str().unwrap(),
                        &format!("h-{index}"),
                    )
                    .await;
                    assert_eq!(
                        client.wait_for_run(&flow_run).await["state"],
                        "succeeded",
                        "{name}"
                    );
                    let row = settled(&temp, &flow_run, "fix", "[]");
                    outcomes.push(outcome(&made, &row));
                    made.push((
                        handed_off(&temp, &flow_run, "fix", "[]"),
                        offer_of(&temp, &flow_run, "fix", "[]"),
                    ));
                } else if let Some(of) = event["run_ends"].as_u64() {
                    let run = made[of as usize].0.clone().unwrap();
                    release(&temp, &run);
                    assert_eq!(client.wait_for_run(&run).await["state"], "succeeded");
                } else {
                    let offer = made[event["of"].as_u64().unwrap() as usize]
                        .1
                        .clone()
                        .unwrap();
                    let (op, params) = match event["offer"].as_str().unwrap() {
                        "taken" => (
                            "decision.take_offer",
                            json!({"offer_id": offer, "sensitive_inputs": {}}),
                        ),
                        _ => ("decision.dismiss_offer", json!({"offer_id": offer})),
                    };
                    let decided = app.call(op, params, None).await;
                    assert!(decided.ok, "{name}: {:?}", decided.error);
                    if let Some(run) = decided
                        .result
                        .unwrap()
                        .get("run_id")
                        .and_then(Value::as_str)
                    {
                        taken.push(run.to_owned());
                    }
                }
            }
        }
        assert_eq!(
            Value::Array(outcomes),
            case.expected().unwrap()["hand_offs"],
            "{name}"
        );
        // Every run ends before the runtime stops.
        std::fs::write(base(&temp).join("all"), b"").unwrap();
        for run in made.iter().filter_map(|each| each.0.as_ref()) {
            client.wait_for_run(run).await;
        }
        for run in &taken {
            app.wait_for_run(run).await;
        }
        running.stop().await;
    }
}

/// A detached run is independent of its flow once handed off: the flow settles its step at once
/// and goes on, a cancellation of the flow stops its own steps but not the detached run, which
/// runs to its end after the flow ended. `run.status` names where it came from, `run.steps` the
/// run the step handed off, the flow's result the inputs it bound and nothing of the run, and
/// `history.list` lists it as a run of the flow's requester while the flow's own step run stays
/// under the flow.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_detached_run_outlives_its_flow_and_its_stop() {
    let temp = Temp::new();
    let mut store = temp.open_store();
    temp.register_root(&mut store);
    let fix = approve(&temp, &mut store, "fix", &waiting(&temp, FIX, "fix"), None);
    let hold = approve(
        &temp,
        &mut store,
        "hold",
        &waiting(&temp, OTHER, "hold"),
        None,
    );
    let block = format!(
        "steps:\n{}{}{}",
        step("fix", FIX, "{input: word}", ""),
        detach("{input: word}", 2, 10),
        step("hold", OTHER, "hi", "")
    );
    approve(
        &temp,
        &mut store,
        "hands",
        &flow(&block),
        Some((
            vec![fix, hold],
            vec![
                grant("fix", FIX, Policy::AllowScoped),
                grant("hold", OTHER, Policy::AllowScoped),
            ],
        )),
    );
    drop(store);
    let clock = ZonedClock::at(NOW_MS, "Europe/Belgrade");
    let running = start_with(
        &temp,
        clock,
        &notifier(),
        overcoil_runtime::gates::Limits::default(),
    )
    .await;
    let mut client = local(&temp, &running).await;

    let flow_run = request(&temp, &running, "issue-1", "h-1").await;
    let detached = until("the hand-off", || handed_off(&temp, &flow_run, "fix", "[]")).await;
    reaches(&temp, &detached, "running").await;
    assert_eq!(
        settled(&temp, &flow_run, "fix", "[]"),
        (Some("handed_off".to_owned()), None, None, None)
    );
    let hold_run = until("the next step's run", || {
        db(&temp)
            .query_row(
                "SELECT run_id FROM flow_step_runs WHERE flow_run_id = ?1 AND step = 'hold'",
                [&flow_run],
                |row| row.get::<_, String>(0),
            )
            .ok()
    })
    .await;
    reaches(&temp, &hold_run, "running").await;

    // Where the detached run came from, while it runs.
    let status = client
        .call("run.status", json!({"run_id": detached}), None)
        .await;
    let record = &status.result.unwrap()["run"];
    assert_eq!(record["requested_by"]["kind"], "flow");
    assert_eq!(
        record["parent"],
        json!({
            "run_id": flow_run,
            "step": "fix",
            "items": [],
            "attempt": 1,
            "claim": 1,
            "detached": true,
            "stopped_by": null
        })
    );

    // Cancelling the flow stops its own step and leaves the detached run running.
    let cancelled = client
        .call("run.cancel", json!({"run_id": flow_run}), None)
        .await;
    assert!(cancelled.ok, "{:?}", cancelled.error);
    assert_eq!(client.wait_for_run(&flow_run).await["state"], "cancelled");
    assert_eq!(run_state(&temp, &hold_run), "cancelled");
    assert_eq!(run_state(&temp, &detached), "running");
    let steps = client
        .call("run.steps", json!({"run_id": flow_run}), None)
        .await;
    let rows = steps.result.unwrap()["items"].clone();
    assert_eq!(rows[0]["step"], "fix");
    assert_eq!(rows[0]["settled"], "handed_off");
    assert_eq!(rows[0]["handed_off_run_id"], detached.as_str());
    assert_eq!(
        flow_result(&temp, &flow_run)["steps"]["fix"],
        json!({
            "settled": "handed_off",
            "failed": false,
            "run_state": null,
            "task_status": null,
            "inputs": {"word": "issue-1"},
            "items": null
        })
    );

    release(&temp, &detached);
    assert_eq!(client.wait_for_run(&detached).await["state"], "succeeded");
    let history = client
        .call("history.list", json!({"kinds": ["run"]}), None)
        .await;
    let listed: Vec<Value> = history.result.unwrap()["items"]
        .as_array()
        .unwrap()
        .iter()
        .map(|item| item["run_id"].clone())
        .collect();
    assert!(listed.contains(&json!(flow_run)), "{listed:?}");
    assert!(listed.contains(&json!(detached)), "{listed:?}");
    assert!(!listed.contains(&json!(hold_run)), "{listed:?}");
    running.stop().await;
}

/// A detached version 2 work command receives the run ID of the flow that handed it off and never
/// that flow's scratch folder, which a step of the same flow that isn't detached receives
/// (`spec/results/run-directories.md`, a flow's scratch folder).
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_detached_work_command_gets_no_scratch_folder() {
    let temp = Temp::new();
    let mut store = temp.open_store();
    temp.register_root(&mut store);
    let seen = base(&temp).join("seen");
    std::fs::create_dir(&seen).unwrap();
    let prints = work(
        FIX,
        "prints",
        "",
        &format!(
            "printf '%s|%s' \"${{OC_FLOW_DIR-unset}}\" \"${{OC_PARENT_RUN_ID-unset}}\" > '{}/'\"$OC_RUN_ID\"",
            seen.display()
        ),
    );
    let pin = approve(&temp, &mut store, "prints", &prints, None);
    let block = format!(
        "steps:\n{}{}{}",
        step("fix", FIX, "{input: word}", ""),
        detach("{input: word}", 2, 10),
        step("plain", FIX, "hi", "")
    );
    approve(
        &temp,
        &mut store,
        "hands",
        &flow(&block),
        Some((
            vec![pin],
            vec![
                grant("fix", FIX, Policy::AllowScoped),
                grant("plain", FIX, Policy::AllowScoped),
            ],
        )),
    );
    drop(store);
    let running = start_with(
        &temp,
        ZonedClock::at(NOW_MS, "UTC"),
        &notifier(),
        overcoil_runtime::gates::Limits::default(),
    )
    .await;
    let mut client = local(&temp, &running).await;
    let flow_run = request(&temp, &running, "issue-1", "h-1").await;
    assert_eq!(client.wait_for_run(&flow_run).await["state"], "succeeded");
    let detached = handed_off(&temp, &flow_run, "fix", "[]").unwrap();
    assert_eq!(client.wait_for_run(&detached).await["state"], "succeeded");
    let plain: String = db(&temp)
        .query_row(
            "SELECT run_id FROM flow_step_runs WHERE flow_run_id = ?1 AND step = 'plain'",
            [&flow_run],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(
        std::fs::read_to_string(seen.join(&detached)).unwrap(),
        format!("unset|{flow_run}")
    );
    let step_saw = std::fs::read_to_string(seen.join(&plain)).unwrap();
    let (flow_dir, parent) = step_saw.split_once('|').unwrap();
    assert!(flow_dir.ends_with(&flow_run), "{step_saw}");
    assert_eq!(parent, flow_run);
    running.stop().await;
}

/// A detached run its step's grant doesn't cover waits for the person's confirmation in a flow
/// started by hand, under the flow's one attention item, and is taken to its boundary once
/// confirmed, though the flow that handed it off has ended.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_detached_run_waits_for_its_confirmation_after_its_flow_ended() {
    let temp = Temp::new();
    let mut store = temp.open_store();
    temp.register_root(&mut store);
    let pin = approve(&temp, &mut store, "fix", &waiting(&temp, FIX, "fix"), None);
    let block = format!(
        "steps:\n{}{}",
        step("fix", FIX, "{input: word}", ""),
        detach("{input: word}", 1, 1)
    );
    approve(
        &temp,
        &mut store,
        "hands",
        &flow(&block),
        Some((vec![pin], vec![grant("fix", FIX, Policy::Confirm)])),
    );
    drop(store);
    let notifier = notifier();
    let running = start_with(
        &temp,
        ZonedClock::at(NOW_MS, "UTC"),
        &notifier,
        overcoil_runtime::gates::Limits::default(),
    )
    .await;
    let mut client = local(&temp, &running).await;
    let mut app = app(&running).await;
    let flow_run = request(&temp, &running, "issue-1", "h-1").await;
    assert_eq!(client.wait_for_run(&flow_run).await["state"], "succeeded");
    let detached = handed_off(&temp, &flow_run, "fix", "[]").unwrap();
    assert_eq!(run_state(&temp, &detached), "awaiting_confirmation");
    let item = format!("flow.{flow_run}");
    until("the flow's attention item", || {
        notifier.items().contains(&item).then_some(())
    })
    .await;
    confirm(&mut app, &detached).await;
    reaches(&temp, &detached, "running").await;
    release(&temp, &detached);
    assert_eq!(client.wait_for_run(&detached).await["state"], "succeeded");
    // The run held its step's one live place and its one start of the day: a later hand-off of
    // another key is offered over the daily cap.
    let later = request(&temp, &running, "issue-2", "h-2").await;
    assert_eq!(client.wait_for_run(&later).await["state"], "succeeded");
    assert_eq!(
        settled(&temp, &later, "fix", "[]"),
        (
            Some("offered".to_owned()),
            Some("daily_cap".to_owned()),
            None,
            None
        )
    );
    // The flow's result records the inputs the offer holds (`spec/results/flows.md`).
    assert_eq!(
        flow_result(&temp, &later)["steps"]["fix"]["inputs"],
        json!({"word": "issue-2"})
    );
    running.stop().await;
}

/// A detached run the person confirmed after its flow ended waits in `queued` behind a run of its
/// child outside the flow, its confirmation pending until its boundary. Another request, which
/// judges every pending confirmation again, finds its gates still holding and leaves it waiting,
/// since it needs nothing of its flow; it runs once the run ahead of it ends.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_confirmed_detached_run_waits_behind_its_child_after_its_flow_ended() {
    let Behind {
        temp,
        running,
        mut client,
        flow_run,
        blocker,
        detached,
        ..
    } = queued_behind(Policy::Confirm).await;
    let other = ok_run(&mut client, "other", "o-1").await;
    assert_eq!(client.wait_for_run(&other).await["state"], "succeeded");
    assert_eq!(run_state(&temp, &detached), "queued");
    assert_eq!(
        parent(&mut client, &detached).await["stopped_by"],
        Value::Null
    );
    assert_eq!(run_state(&temp, &flow_run), "succeeded");

    release(&temp, &blocker);
    assert_eq!(client.wait_for_run(&blocker).await["state"], "succeeded");
    reaches(&temp, &detached, "running").await;
    release(&temp, &detached);
    assert_eq!(client.wait_for_run(&detached).await["state"], "succeeded");
    running.stop().await;
}

/// A detached run takes a place in the running limit at its turn among the runs outside flows,
/// in the order the runs were recorded, though its flow has ended. With one place, held by a run
/// outside any flow: a detached run handed off before a run outside its flow is requested takes
/// the place that run frees, and the run outside waits for it; and the reverse.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_freed_place_goes_to_the_run_recorded_first_a_detached_one_included() {
    for detached_first in [true, false] {
        let temp = Temp::new();
        let mut store = temp.open_store();
        temp.register_root(&mut store);
        let pin = approve(&temp, &mut store, "fix", &waiting(&temp, FIX, "fix"), None);
        approve(
            &temp,
            &mut store,
            "other",
            &waiting(&temp, OTHER, "other"),
            None,
        );
        approve(
            &temp,
            &mut store,
            "tidy",
            &waiting(&temp, TIDY, "tidy"),
            None,
        );
        let block = format!(
            "steps:\n{}{}",
            step("fix", FIX, "{input: word}", ""),
            detach("{input: word}", 1, 1)
        );
        approve(
            &temp,
            &mut store,
            "hands",
            &flow(&block),
            Some((vec![pin], vec![grant("fix", FIX, Policy::AllowScoped)])),
        );
        drop(store);
        let limits = overcoil_runtime::gates::Limits {
            running: 1,
            ..overcoil_runtime::gates::Limits::default()
        };
        let running = start_with(&temp, ZonedClock::at(NOW_MS, "UTC"), &notifier(), limits).await;
        let mut client = local(&temp, &running).await;
        let holding = ok_run(&mut client, "tidy", "o-1").await;
        reaches(&temp, &holding, "running").await;
        let outside_first = if detached_first {
            None
        } else {
            Some(ok_run(&mut client, "other", "o-2").await)
        };
        let flow_run = request(&temp, &running, "issue-1", "h-1").await;
        assert_eq!(client.wait_for_run(&flow_run).await["state"], "succeeded");
        let detached = handed_off(&temp, &flow_run, "fix", "[]").unwrap();
        let outside = match outside_first {
            Some(outside) => outside,
            None => ok_run(&mut client, "other", "o-2").await,
        };
        assert_eq!(run_state(&temp, &detached), "queued");
        assert_eq!(run_state(&temp, &outside), "queued");

        release(&temp, &holding);
        let (first, second) = if detached_first {
            (&detached, &outside)
        } else {
            (&outside, &detached)
        };
        reaches(&temp, first, "running").await;
        assert_eq!(
            run_state(&temp, second),
            "queued",
            "detached first: {detached_first}"
        );
        release(&temp, first);
        reaches(&temp, second, "running").await;
        release(&temp, second);
        for run_id in [first, second] {
            assert_eq!(client.wait_for_run(run_id).await["state"], "succeeded");
        }
        running.stop().await;
    }
}

/// A detached run waiting in `queued` whose flow's captured source can no longer be read back
/// is refused at its boundary, as a step whose captured source is gone is, rather than holding
/// its place in the queue and under its step's `max_live` until a restart.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_detached_run_whose_flow_cant_be_read_is_refused_at_its_boundary() {
    let Behind {
        temp,
        running,
        mut client,
        blocker,
        detached,
        ..
    } = queued_behind(Policy::AllowScoped).await;
    db(&temp)
        .execute(
            "UPDATE command_revisions SET source = NULL, source_expired_at = ?2
             WHERE command_id = ?1",
            rusqlite::params![FLOW, NOW_MS],
        )
        .unwrap();
    // A run requested wakes the executor, which takes the detached run to its boundary.
    let other = ok_run(&mut client, "other", "o-1").await;
    let status = client.wait_for_run(&detached).await;
    assert_eq!(status["state"], "rejected");
    assert_eq!(status["rejection"]["code"], "not_approved", "{status:?}");
    assert_eq!(status["rejection"]["details"]["reason"], "child_changed");
    client.wait_for_run(&other).await;
    release(&temp, &blocker);
    client.wait_for_run(&blocker).await;
    running.stop().await;
}

/// A detached run needs nothing of its flow, but every other gate still applies at its own
/// boundary after its flow ended: a new generation of its child refuses it, as a lockdown does.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_detached_run_is_refused_at_its_boundary_by_its_childs_new_generation() {
    let Behind {
        temp,
        running,
        mut client,
        blocker,
        detached,
        ..
    } = queued_behind(Policy::AllowScoped).await;
    approve(
        &temp,
        &mut temp.open_store(),
        "fix",
        &waiting(&temp, FIX, "fix"),
        None,
    );
    release(&temp, &blocker);
    assert_eq!(client.wait_for_run(&blocker).await["state"], "succeeded");
    let status = client.wait_for_run(&detached).await;
    assert_eq!(status["state"], "rejected");
    assert_eq!(status["rejection"]["code"], "not_approved", "{status:?}");
    assert_eq!(status["rejection"]["details"]["reason"], "child_changed");
    running.stop().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_detached_run_is_refused_at_its_boundary_in_lockdown() {
    let Behind {
        temp,
        clock,
        running,
        mut client,
        mut app,
        blocker,
        detached,
        ..
    } = queued_behind(Policy::AllowScoped).await;
    // The key goes; the next run requested verifies the chain and observes the lockdown.
    clock.set(NOW_MS + 1_000);
    temp.keys.remove(overcoil_store::keys::KeyItem::Key);
    let refused = client
        .call(
            "run.request",
            json!({"command": "other", "inputs": {}, "expected_schema_digest": null}),
            Some("o-1"),
        )
        .await;
    assert_eq!(refused.error.unwrap().code, "integrity_lockdown");
    release(&temp, &blocker);
    app.wait_for_run(&blocker).await;
    let status = app.wait_for_run(&detached).await;
    assert_eq!(status["state"], "rejected");
    assert_eq!(
        status["rejection"]["code"], "integrity_lockdown",
        "{status:?}"
    );
    running.stop().await;
}

/// The flow's deadline stops the flow's own step and leaves a detached run it handed off alone:
/// the run waits in `queued` through the flow's end `timed_out` and runs once the run of its
/// child ahead of it ends.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_detached_run_outlives_its_flows_deadline() {
    let temp = Temp::new();
    let mut store = temp.open_store();
    temp.register_root(&mut store);
    let fix = approve(&temp, &mut store, "fix", &waiting(&temp, FIX, "fix"), None);
    let hold = approve(
        &temp,
        &mut store,
        "hold",
        &waiting(&temp, OTHER, "hold"),
        None,
    );
    let block = format!(
        "steps:\n{}{}{}",
        step("fix", FIX, "{input: word}", ""),
        detach("{input: word}", 2, 10),
        step("hold", OTHER, "hi", "")
    );
    approve(
        &temp,
        &mut store,
        "hands",
        &flow_within(&block, 60),
        Some((
            vec![fix, hold],
            vec![
                grant("fix", FIX, Policy::AllowScoped),
                grant("hold", OTHER, Policy::AllowScoped),
            ],
        )),
    );
    drop(store);
    let clock = ZonedClock::at(NOW_MS, "UTC");
    let running = start_with(
        &temp,
        clock.clone(),
        &notifier(),
        overcoil_runtime::gates::Limits::default(),
    )
    .await;
    let mut client = local(&temp, &running).await;
    let blocker = ok_run(&mut client, "fix", "b-1").await;
    reaches(&temp, &blocker, "running").await;
    let flow_run = request(&temp, &running, "issue-1", "h-1").await;
    let detached = until("the hand-off", || handed_off(&temp, &flow_run, "fix", "[]")).await;
    let hold_run = until("the next step's run", || {
        db(&temp)
            .query_row(
                "SELECT run_id FROM flow_step_runs WHERE flow_run_id = ?1 AND step = 'hold'",
                [&flow_run],
                |row| row.get::<_, String>(0),
            )
            .ok()
    })
    .await;
    reaches(&temp, &hold_run, "running").await;
    assert_eq!(run_state(&temp, &detached), "queued");

    clock.set(NOW_MS + 61_000);
    assert_eq!(client.wait_for_run(&flow_run).await["state"], "timed_out");
    assert_eq!(run_state(&temp, &hold_run), "timed_out");
    assert_eq!(run_state(&temp, &detached), "queued");
    assert_eq!(
        parent(&mut client, &detached).await["stopped_by"],
        Value::Null
    );

    release(&temp, &blocker);
    assert_eq!(client.wait_for_run(&blocker).await["state"], "succeeded");
    reaches(&temp, &detached, "running").await;
    release(&temp, &detached);
    assert_eq!(client.wait_for_run(&detached).await["state"], "succeeded");
    running.stop().await;
}

/// A hand-off is made only while its flow runs unstopped (`spec/policy/flows.md`, the flow-run
/// caller): a stop that commits after the evaluation read the flow and before the hand-off's
/// transaction, here a revocation of the child's approval, leaves the instance pending with
/// nothing requested, and the next evaluation skips it with `flow_stopped` as the flow ends.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_hand_off_after_a_stop_hands_nothing_off() {
    let temp = Temp::new();
    let mut store = temp.open_store();
    temp.register_root(&mut store);
    let pin = approve(&temp, &mut store, "fix", &waiting(&temp, FIX, "fix"), None);
    let block = format!(
        "steps:\n{}{}",
        step("fix", FIX, "{input: word}", ""),
        detach("{input: word}", 2, 10)
    );
    approve(
        &temp,
        &mut store,
        "hands",
        &flow(&block),
        Some((vec![pin], vec![grant("fix", FIX, Policy::AllowScoped)])),
    );
    drop(store);
    let clock = ZoneGate::at(NOW_MS);
    let running = start_with(
        &temp,
        clock.clone(),
        &notifier(),
        overcoil_runtime::gates::Limits::default(),
    )
    .await;
    let mut client = local(&temp, &running).await;
    let flow_run = request(&temp, &running, "issue-1", "h-1").await;
    until("the hand-off's read of the time zone", || {
        clock.reached().then_some(())
    })
    .await;
    temp.open_store()
        .append(
            Payload::Revocation(Revocation {
                capability: None,
                command_id: Some(child_id(FIX)),
                generation: Some(1),
                output_folder_id: None,
                principal_id: None,
                root_id: None,
                running_flows: None,
                schedule_id: None,
                subject: RevocationSubject::Admission,
            }),
            NOW_MS,
        )
        .unwrap();
    clock.release();
    assert_eq!(client.wait_for_run(&flow_run).await["state"], "cancelled");
    assert_eq!(
        settled(&temp, &flow_run, "fix", "[]"),
        (
            Some("skipped".to_owned()),
            Some("flow_stopped".to_owned()),
            None,
            None
        )
    );
    assert_eq!(handed_off(&temp, &flow_run, "fix", "[]"), None);
    let child_runs: i64 = db(&temp)
        .query_row(
            "SELECT count(*) FROM runs WHERE command_id = ?1",
            [child_id(FIX)],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(child_runs, 0);
    running.stop().await;
}

/// A detached step with `person: offer` offers each item in place of its run, whatever its
/// caps, the offer holding the key, so the same item handed off again while it is open is
/// deduplicated rather than offered twice; the flow's result records the offer's inputs
/// (`spec/protocol/operations.md`, detached runs).
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_detached_step_that_offers_dedupes_its_offers() {
    let temp = Temp::new();
    let mut store = temp.open_store();
    temp.register_root(&mut store);
    let pin = approve(&temp, &mut store, "fix", &waiting(&temp, FIX, "fix"), None);
    let block = format!(
        "steps:\n{}{}",
        step("fix", FIX, "{input: word}", "    person: offer\n"),
        detach("{input: word}", 1, 1)
    );
    approve(
        &temp,
        &mut store,
        "hands",
        &flow(&block),
        Some((vec![pin], Vec::new())),
    );
    drop(store);
    let running = start_with(
        &temp,
        ZonedClock::at(NOW_MS, "UTC"),
        &notifier(),
        overcoil_runtime::gates::Limits::default(),
    )
    .await;
    let mut client = local(&temp, &running).await;
    let mut ran = Vec::new();
    for (key, request_id) in [("issue-1", "h-1"), ("issue-1", "h-2"), ("issue-2", "h-3")] {
        let flow_run = request(&temp, &running, key, request_id).await;
        assert_eq!(client.wait_for_run(&flow_run).await["state"], "succeeded");
        ran.push(flow_run);
    }
    let first_offer = offer_of(&temp, &ran[0], "fix", "[]").unwrap();
    assert_eq!(
        settled(&temp, &ran[0], "fix", "[]"),
        (
            Some("offered".to_owned()),
            Some("person_offer".to_owned()),
            None,
            None
        )
    );
    assert_eq!(
        settled(&temp, &ran[1], "fix", "[]"),
        (
            Some("skipped".to_owned()),
            Some("deduplicated".to_owned()),
            None,
            Some(first_offer)
        )
    );
    // Another key is offered too, past the step's caps, which bound only its runs.
    assert_eq!(
        settled(&temp, &ran[2], "fix", "[]").1.as_deref(),
        Some("person_offer")
    );
    assert_eq!(
        flow_result(&temp, &ran[0])["steps"]["fix"]["inputs"],
        json!({"word": "issue-1"})
    );
    assert_eq!(
        flow_result(&temp, &ran[1])["steps"]["fix"]["inputs"],
        Value::Null
    );
    let runs: i64 = db(&temp)
        .query_row(
            "SELECT count(*) FROM runs WHERE command_id = ?1",
            [child_id(FIX)],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(runs, 0);
    running.stop().await;
}

/// An offer a hand-off makes over its daily cap lasts its step's `offer_seconds`, here 3 days, on
/// the flow's clock: `offer.list` shows it ending then, it is still open 2 days on, past the 24
/// hours a step that leaves the member out gives, and it expires once its 3 days have passed.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn an_offer_over_a_cap_lasts_its_steps_offer_seconds() {
    const THREE_DAYS_MS: i64 = 3 * 86_400_000;
    let temp = Temp::new();
    let mut store = temp.open_store();
    temp.register_root(&mut store);
    let pin = approve(&temp, &mut store, "fix", &waiting(&temp, FIX, "fix"), None);
    let block = format!(
        "steps:\n{}{}    offer_seconds: 259200\n",
        step("fix", FIX, "{input: word}", ""),
        detach("{input: word}", 1, 1)
    );
    approve(
        &temp,
        &mut store,
        "hands",
        &flow(&block),
        Some((vec![pin], vec![grant("fix", FIX, Policy::AllowScoped)])),
    );
    drop(store);
    let clock = ZonedClock::at(NOW_MS, "UTC");
    let running = start_with(
        &temp,
        clock.clone(),
        &notifier(),
        overcoil_runtime::gates::Limits::default(),
    )
    .await;
    let mut client = local(&temp, &running).await;
    let first = request(&temp, &running, "issue-1", "h-1").await;
    assert_eq!(client.wait_for_run(&first).await["state"], "succeeded");
    let detached = handed_off(&temp, &first, "fix", "[]").unwrap();
    release(&temp, &detached);
    assert_eq!(client.wait_for_run(&detached).await["state"], "succeeded");
    let later = request(&temp, &running, "issue-2", "h-2").await;
    assert_eq!(client.wait_for_run(&later).await["state"], "succeeded");
    assert_eq!(
        settled(&temp, &later, "fix", "[]").1.as_deref(),
        Some("daily_cap")
    );
    let offer = offer_of(&temp, &later, "fix", "[]").unwrap();
    let made: i64 = db(&temp)
        .query_row(
            "SELECT made_at FROM offers WHERE offer_id = ?1",
            [&offer],
            |row| row.get(0),
        )
        .unwrap();
    let listed = client.call("offer.list", json!({}), None).await;
    assert!(listed.ok, "{:?}", listed.error);
    let listed = listed.result.unwrap();
    assert_eq!(listed["items"][0]["offer_id"], offer.as_str());
    assert_eq!(
        listed["items"][0]["expires_at"],
        overcoil_store::instant::to_time(made + THREE_DAYS_MS)
    );
    for (at, open) in [
        (made + 2 * 86_400_000, true),
        (made + THREE_DAYS_MS, true),
        (made + THREE_DAYS_MS + 1_000, false),
    ] {
        clock.set(at);
        // `offer.list` closes the offers that ended before it reads them.
        let listed = client.call("offer.list", json!({}), None).await;
        assert!(listed.ok, "{:?}", listed.error);
        let items = listed.result.unwrap()["items"].as_array().unwrap().len();
        assert_eq!(items == 1, open, "open at {at}");
    }
    let closed: String = db(&temp)
        .query_row(
            "SELECT state FROM offers WHERE offer_id = ?1",
            [&offer],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(closed, "expired");
    running.stop().await;
}

/// A hand-off its gates refuse when it requests its run, here because the queue is full, still
/// settles handed off and holds its key for 7 days, whatever the run did
/// (`spec/protocol/operations.md`, detached runs): the same key handed off again is deduplicated
/// naming the refused run.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_hand_off_refused_for_a_full_queue_still_holds_its_key() {
    let temp = Temp::new();
    let mut store = temp.open_store();
    temp.register_root(&mut store);
    let fix = approve(&temp, &mut store, "fix", &waiting(&temp, FIX, "fix"), None);
    let first = approve(
        &temp,
        &mut store,
        "first",
        &waiting(&temp, OTHER, "first"),
        None,
    );
    let lock = "exclusive: [lock]\n";
    approve(
        &temp,
        &mut store,
        "holder",
        &work(TIDY, "holder", lock, &wait_script(&temp)),
        None,
    );
    approve(
        &temp,
        &mut store,
        "behind",
        &work("0004", "behind", lock, &wait_script(&temp)),
        None,
    );
    let block = format!(
        "steps:\n{}{}{}",
        step("first", OTHER, "hi", ""),
        step("fix", FIX, "{input: word}", ""),
        detach("{input: word}", 2, 10)
    );
    approve(
        &temp,
        &mut store,
        "hands",
        &flow(&block),
        Some((
            vec![fix, first],
            vec![
                grant("first", OTHER, Policy::AllowScoped),
                grant("fix", FIX, Policy::AllowScoped),
            ],
        )),
    );
    drop(store);
    let limits = overcoil_runtime::gates::Limits {
        queued: 1,
        ..overcoil_runtime::gates::Limits::default()
    };
    let running = start_with(&temp, ZonedClock::at(NOW_MS, "UTC"), &notifier(), limits).await;
    let mut client = local(&temp, &running).await;

    let flow_run = request(&temp, &running, "issue-1", "h-1").await;
    let first_run = until("the first step's run", || {
        db(&temp)
            .query_row(
                "SELECT run_id FROM flow_step_runs WHERE flow_run_id = ?1 AND step = 'first'",
                [&flow_run],
                |row| row.get::<_, String>(0),
            )
            .ok()
    })
    .await;
    reaches(&temp, &first_run, "running").await;
    // One run holds the name `lock` and another waits for it, which fills the queue. The second
    // is requested only once the first left the queue, which a queued first would fill.
    let mut requested = Vec::new();
    for (command, request_id) in [("holder", "o-1"), ("behind", "o-2")] {
        let response = client
            .call(
                "run.request",
                json!({"command": command, "inputs": {}, "expected_schema_digest": null}),
                Some(request_id),
            )
            .await;
        assert!(response.ok, "{command}: {:?}", response.error);
        requested.push(
            response.result.unwrap()["run_id"]
                .as_str()
                .unwrap()
                .to_owned(),
        );
        if command == "holder" {
            reaches(&temp, &requested[0], "running").await;
        }
    }
    assert_eq!(run_state(&temp, &requested[1]), "queued");

    release(&temp, &first_run);
    assert_eq!(client.wait_for_run(&flow_run).await["state"], "succeeded");
    let refused = handed_off(&temp, &flow_run, "fix", "[]").unwrap();
    let status = client.wait_for_run(&refused).await;
    assert_eq!(status["state"], "rejected");
    assert_eq!(status["rejection"]["code"], "queue_full", "{status:?}");
    assert_eq!(
        settled(&temp, &flow_run, "fix", "[]"),
        (Some("handed_off".to_owned()), None, None, None)
    );

    std::fs::write(base(&temp).join("all"), b"").unwrap();
    for run in &requested {
        client.wait_for_run(run).await;
    }
    let again = request(&temp, &running, "issue-1", "h-2").await;
    assert_eq!(client.wait_for_run(&again).await["state"], "succeeded");
    assert_eq!(
        settled(&temp, &again, "fix", "[]"),
        (
            Some("skipped".to_owned()),
            Some("deduplicated".to_owned()),
            Some(refused),
            None
        )
    );
    running.stop().await;
}

/// `spec/results/fixtures/keep.json`'s `detached-and-taken-runs`: a detached run and a run taken
/// from an offer keep what their own commands keep when the flow ends, whatever its `keep`, while
/// the flow's own step runs lose what `keep` doesn't name. Each of the case's runs ends before the
/// flow does, which a last step that runs until the test lets it holds back; its own artifact is
/// removed with the reason `flow_ended`.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_detached_run_and_a_taken_offer_keep_their_own_artifacts() {
    let manifest = overcoil_fixtures::Manifest::load("results", "keep").unwrap();
    let case = manifest
        .cases
        .iter()
        .find(|case| case.name == "detached-and-taken-runs")
        .unwrap();
    let input = &case.input().unwrap()["json"];
    let temp = Temp::new();
    let mut store = temp.open_store();
    temp.register_root(&mut store);
    let mut pins = Vec::new();
    let mut grants = Vec::new();
    let mut block = "steps:\n".to_owned();
    let mut names = Vec::new();
    for (index, run) in input["runs"].as_array().unwrap().iter().enumerate() {
        let name = run["step"].as_str().unwrap();
        let suffix = format!("01{index:02}");
        let mut script = String::new();
        for artifact in run["artifacts"].as_array().unwrap() {
            script.push_str(&format!(
                "printf x > \"$OC_ARTIFACT_DIR/{}\" && ",
                artifact.as_str().unwrap()
            ));
        }
        let deliverables: Vec<Value> = run["deliverables"]
            .as_array()
            .unwrap()
            .iter()
            .map(|path| json!({"path": path, "label": path}))
            .collect();
        let result =
            json!({"overcoil_result": 1, "status": "complete", "deliverables": deliverables});
        script.push_str(&format!("printf '%s' '{result}' > \"$OC_RESULT\""));
        pins.push(approve(
            &temp,
            &mut store,
            name,
            &command(&suffix, name, &script),
            None,
        ));
        let members = match run["kind"].as_str().unwrap() {
            "detached" => detach("{input: word}", 1, 1),
            "taken_offer" => "    person: offer\n".to_owned(),
            other => panic!("no run of the kind {other} here"),
        };
        if run["kind"] == "detached" {
            grants.push(grant(name, &suffix, Policy::AllowScoped));
        }
        block.push_str(&step(name, &suffix, "{input: word}", &members));
        names.push((
            run["run"].as_str().unwrap().to_owned(),
            name.to_owned(),
            run["kind"] == "detached",
        ));
    }
    let hold_script = format!(
        "printf x > \"$OC_ARTIFACT_DIR/held.txt\" && {}",
        wait_script(&temp)
    );
    pins.push(approve(
        &temp,
        &mut store,
        "hold",
        &command(TIDY, "hold", &hold_script),
        None,
    ));
    grants.push(grant("hold", TIDY, Policy::AllowScoped));
    block.push_str(&step("hold", TIDY, "hi", ""));
    block.push_str(&format!("keep: {}\n", input["keep"]));
    pins.sort_by(|a, b| a.command_id.cmp(&b.command_id));
    approve(
        &temp,
        &mut store,
        "hands",
        &flow(&block),
        Some((pins, grants)),
    );
    drop(store);
    let running = start_with(
        &temp,
        ZonedClock::at(NOW_MS, "UTC"),
        &notifier(),
        overcoil_runtime::gates::Limits::default(),
    )
    .await;
    let mut client = local(&temp, &running).await;
    let mut app = app(&running).await;

    let flow_run = request(&temp, &running, "issue-1", "h-1").await;
    let mut run_of = Vec::new();
    for (case_run, name, detached) in &names {
        let run_id = if *detached {
            until("the hand-off", || handed_off(&temp, &flow_run, name, "[]")).await
        } else {
            let offer = until("the offer", || offer_of(&temp, &flow_run, name, "[]")).await;
            let taken = app
                .call(
                    "decision.take_offer",
                    json!({"offer_id": offer, "sensitive_inputs": {}}),
                    None,
                )
                .await;
            assert!(taken.ok, "{:?}", taken.error);
            taken.result.unwrap()["run_id"].as_str().unwrap().to_owned()
        };
        assert_eq!(app.wait_for_run(&run_id).await["state"], "succeeded");
        run_of.push((run_id, case_run.clone()));
    }
    let hold_run: String = db(&temp)
        .query_row(
            "SELECT run_id FROM flow_step_runs WHERE flow_run_id = ?1 AND step = 'hold'",
            [&flow_run],
            |row| row.get(0),
        )
        .unwrap();
    release(&temp, &hold_run);
    assert_eq!(client.wait_for_run(&flow_run).await["state"], "succeeded");

    let db = db(&temp);
    let mut statement = db
        .prepare("SELECT run_id, path, removal_reason FROM artifacts ORDER BY run_id, path")
        .unwrap();
    let artifacts: Vec<(String, String, Option<String>)> = statement
        .query_map([], |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)))
        .unwrap()
        .collect::<Result<_, _>>()
        .unwrap();
    let mut kept: Vec<Value> = artifacts
        .iter()
        .filter(|(_, _, removed)| removed.is_none())
        .map(|(run_id, path, _)| {
            let case_run = &run_of.iter().find(|(id, _)| id == run_id).unwrap().1;
            json!({"run": case_run, "path": path})
        })
        .collect();
    kept.sort_by_key(|artifact| artifact.to_string());
    assert_eq!(Value::Array(kept), case.expected().unwrap()["kept"]);
    assert!(
        artifacts.contains(&(
            hold_run,
            "held.txt".to_owned(),
            Some("flow_ended".to_owned())
        )),
        "{artifacts:?}"
    );
    running.stop().await;
}

/// `spec/policy/fixtures/flow-recovery.json`'s `a-detached-run-running`: a restart settles a
/// detached run past its boundary as a run of its own and leaves the flow that handed it off
/// running with its step handed off, and the flow dispatches its later steps. The flow is held
/// running by a waiting step parked on the person after the detached step, which a restart
/// leaves parked; opening it afterwards runs its step.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_detached_run_running_at_a_restart() {
    let manifest = overcoil_fixtures::Manifest::load("policy", "flow-recovery").unwrap();
    let case = manifest
        .cases
        .iter()
        .find(|case| case.name == "a-detached-run-running")
        .unwrap();
    let input = &case.input().unwrap()["json"];
    let expected = case.expected().unwrap();
    let world = &input["steps"][0];
    assert_eq!(world["detached"], true);
    assert_eq!(world["run_state"], "running");
    assert_eq!(input["open_offers"], 0);
    let name = world["step"].as_str().unwrap();

    let temp = Temp::new();
    let mut store = temp.open_store();
    temp.register_root(&mut store);
    let fix = approve(&temp, &mut store, "fix", &waiting(&temp, FIX, "fix"), None);
    let later = approve(
        &temp,
        &mut store,
        "later",
        &waiting(&temp, OTHER, "later"),
        None,
    );
    let block = format!(
        "steps:\n{}{}{}",
        step(name, FIX, "{input: word}", ""),
        detach("{input: word}", 1, 1),
        step(
            "later",
            OTHER,
            "hi",
            "    person: wait\n    wait_seconds: 3600\n"
        )
    );
    approve(
        &temp,
        &mut store,
        "hands",
        &flow(&block),
        Some((
            vec![fix, later],
            vec![
                grant(name, FIX, Policy::AllowScoped),
                grant("later", OTHER, Policy::Confirm),
            ],
        )),
    );
    drop(store);
    let clock = ZonedClock::at(NOW_MS, "UTC");
    let running = start_with(
        &temp,
        clock.clone(),
        &notifier(),
        overcoil_runtime::gates::Limits::default(),
    )
    .await;
    let flow_run = request(&temp, &running, "issue-1", "h-1").await;
    let detached = until("the hand-off", || handed_off(&temp, &flow_run, name, "[]")).await;
    reaches(&temp, &detached, "running").await;
    until("the waiting step's park", || {
        db(&temp)
            .query_row(
                "SELECT lane FROM flow_steps WHERE flow_run_id = ?1 AND step = 'later'",
                [&flow_run],
                |row| row.get::<_, String>(0),
            )
            .ok()
            .filter(|lane| lane == "parked")
    })
    .await;
    running.stop().await;

    let running = start_with(
        &temp,
        clock,
        &notifier(),
        overcoil_runtime::gates::Limits::default(),
    )
    .await;
    assert_eq!(run_state(&temp, &flow_run), expected["flow_state"]);
    let step_expected = &expected["steps"][0];
    assert_eq!(step_expected["step"], name);
    assert_eq!(run_state(&temp, &detached), step_expected["run_state"]);
    assert_eq!(
        settled(&temp, &flow_run, name, "[]").0.as_deref(),
        step_expected["step_state"].as_str()
    );
    let open_offers: i64 = db(&temp)
        .query_row(
            "SELECT count(*) FROM offers WHERE flow_run_id = ?1 AND state = 'open'",
            [&flow_run],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(Some(open_offers), expected["open_offers"].as_i64());
    assert_eq!(expected["may_dispatch"], true);
    let mut app = app(&running).await;
    let opened = app
        .call(
            "decision.answer_wait",
            json!({"run_id": flow_run, "step": "later", "item": null, "answer": "open"}),
            None,
        )
        .await;
    assert!(opened.ok, "{:?}", opened.error);
    let step_run = opened.result.unwrap()["step_run_id"]
        .as_str()
        .unwrap()
        .to_owned();
    confirm(&mut app, &step_run).await;
    reaches(&temp, &step_run, "running").await;
    release(&temp, &step_run);
    let mut client = local(&temp, &running).await;
    assert_eq!(client.wait_for_run(&flow_run).await["state"], "succeeded");
    running.stop().await;
}

/// `spec/protocol/operations.md`, where a run came from: a run taken from an item's offer carries
/// the offer's own label and a detached run handed off for an item has one by the same rule, each
/// still there once the flow and its lists are gone; a step run, a flow's own run and a run of its
/// command alone carry none. A sensitive input of the run never shows in it, its notices name the
/// label with the command, and a client that may not read the run is told only that there is none.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_run_made_for_one_item_carries_its_label() {
    const SECRET: &str = "s3cret-value";
    let long = "Search ".repeat(18)[..120].to_owned();
    let hidden = "Sync   stalls\u{200b} on\u{202e} large files";
    let temp = Temp::new();
    temp.write_settings("notifications:\n  when_a_run_finishes: all\n");
    let mut store = temp.open_store();
    temp.register_root(&mut store);
    let token = "  - name: token\n    type: text\n    sensitive: true\n";
    let mut pins = vec![
        approve(
            &temp,
            &mut store,
            "fix",
            &work(FIX, "fix", token, "exit 0"),
            None,
        ),
        approve(
            &temp,
            &mut store,
            "hand",
            &work(OTHER, "hand", "", "exit 0"),
            None,
        ),
        approve(
            &temp,
            &mut store,
            "tidy",
            &work(TIDY, "tidy", "", "exit 0"),
            None,
        ),
    ];
    pins.sort_by(|a, b| a.command_id.cmp(&b.command_id));
    let items = json!([long, hidden]);
    let fan = |name: &str| {
        format!(
            "    for_each: {{over: {{literal: {items}}}, as: {name}_issue, max_items: 2, max_parallel: 2}}\n"
        )
    };
    let each = |name: &str| format!("{{each: {name}_issue, path: \"\"}}");
    let block = format!(
        "steps:\n{}{}{}",
        step(
            "fix",
            FIX,
            &format!("{}, token: {{input: token}}", each("fix")),
            &format!("{}    person: offer\n", fan("fix"))
        ),
        step(
            "hand",
            OTHER,
            &each("hand"),
            &format!("{}{}", fan("hand"), detach(&each("hand"), 2, 9))
        ),
        step("tidy", TIDY, &each("tidy"), &fan("tidy")),
    );
    let source = String::from_utf8(flow(&block)).unwrap().replace(
        "default: hello\n---",
        &format!("default: hello\n{token}---"),
    );
    approve(
        &temp,
        &mut store,
        "hands",
        source.as_bytes(),
        Some((
            pins,
            vec![
                grant("hand", OTHER, Policy::AllowScoped),
                grant("tidy", TIDY, Policy::AllowScoped),
            ],
        )),
    );
    let stranger = support::enroll_agent_host(&mut store, false);
    drop(store);
    let notifier = notifier();
    let running = start_with(
        &temp,
        ZonedClock::at(NOW_MS, "UTC"),
        &notifier,
        overcoil_runtime::gates::Limits::default(),
    )
    .await;
    let mut app = app(&running).await;
    let mut other = Client::connect(&running.protocol_socket()).await;
    assert!(other.authenticate(&stranger).await.ok);
    let given = json!({"word": "hi", "token": SECRET})
        .as_object()
        .unwrap()
        .clone();
    let (flow_run, _) = running
        .request_flow(&temp.credential().principal_id, FLOW, &given, "h-1")
        .await
        .unwrap();
    let ended = app.wait_for_run(&flow_run).await;
    assert_eq!(ended["state"], "succeeded", "{:?}", ended["rejection"]);

    let cut = format!("{}\u{2026}", long[..79].trim_end());
    let labels = [cut.as_str(), "Sync stalls\u{200b} on\u{202e} large files"];
    let listed = app
        .call("offer.list", json!({}), None)
        .await
        .result
        .unwrap();
    for (item, label) in labels.iter().enumerate() {
        let at = format!("[{item}]");
        let handed = until("the hand-off", || handed_off(&temp, &flow_run, "hand", &at)).await;
        let shown = app.wait_for_run(&handed).await;
        assert_eq!(shown["item_label"], json!(label), "{shown:?}");

        let offer = offer_of(&temp, &flow_run, "fix", &at).unwrap();
        let offered = listed["items"]
            .as_array()
            .unwrap()
            .iter()
            .find(|listed| listed["offer_id"] == json!(offer))
            .unwrap();
        let taken = app
            .call(
                "decision.take_offer",
                json!({"offer_id": offer, "sensitive_inputs": {"token": SECRET}}),
                None,
            )
            .await;
        assert!(taken.ok, "{:?}", taken.error);
        let run_id = taken.result.unwrap()["run_id"].as_str().unwrap().to_owned();
        let shown = app.wait_for_run(&run_id).await;
        assert_eq!(shown["state"], "succeeded", "{shown:?}");
        assert_eq!(shown["item_label"], json!(label));
        assert_eq!(shown["item_label"], offered["item_label"]);
        assert_eq!(shown["inputs"]["token"]["masked"], true);
        assert!(!Value::from(shown.clone()).to_string().contains(SECRET));

        let step_run: String = db(&temp)
            .query_row(
                "SELECT run_id FROM flow_step_runs
                 WHERE flow_run_id = ?1 AND step = 'tidy' AND items_json = ?2",
                [&flow_run, &at],
                |row| row.get(0),
            )
            .unwrap();
        for plain in [&step_run, &flow_run] {
            assert_eq!(app.wait_for_run(plain).await.get("item_label"), None);
        }

        let notice = notifier
            .posted
            .lock()
            .unwrap()
            .clone()
            .into_iter()
            .find(|notice| notice.opens == run_id)
            .unwrap();
        let named = label
            .replace('\u{200b}', "\\u{200b}")
            .replace('\u{202e}', "\\u{202e}");
        assert_eq!(notice.title, named);
        assert!(
            notice.body.starts_with("A work command \u{b7} Finished"),
            "{notice:?}"
        );

        let refused = other
            .call("run.status", json!({"run_id": run_id}), None)
            .await
            .error
            .unwrap();
        assert_eq!(refused.code, "run_not_found");
        assert!(!serde_json::to_string(&refused).unwrap().contains(label));
    }
    running.stop().await;
}
