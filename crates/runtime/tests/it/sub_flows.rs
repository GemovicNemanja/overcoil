//! Sub-flows with a real runtime (`ARCHITECTURE.md` §3.10, §4.9 and §10.2; `spec/policy/flows.md`,
//! `spec/results/flows.md`, `spec/results/run-directories.md`, `spec/storage/transactions.md`,
//! flows): a `flow` step runs its child as a flow's run of its own under the flow's run, which
//! passes its parent's capture, pin and grant and its own boundary's capture of its children,
//! reports its outputs and its report to its parent, shares its parent's scratch folder, stops as
//! its parent's stops say, and is settled level by level at a restart. The flows and children are
//! approved by writing their admissions, as the app's approval would, and the flows are requested
//! in process, as only a debug build can.

#![cfg(debug_assertions)]

use crate::support;

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicI64, Ordering};
use std::time::Duration;

use serde_json::{Map, Value, json};

use overcoil_format::{Document, Risk, parse_document};
use overcoil_protocol::decisions::{PendingRequester, PendingRun, RunPendingResult};
use overcoil_runtime::serve::{Running, start};
use overcoil_store::instant::to_time;
use overcoil_store::invocation::{BoundInputs, MixedKind, MixedScope, Scope};
use overcoil_store::open::Store;
use overcoil_store::policy::{
    Admission, ChildPin, CommandDisable, CommandSettings, FlowAdmission, Payload, Policy,
    Revocation, RevocationSubject, StepGrant, UnattendedVerdict,
};
use support::{
    BOUND, Client, FakeClock, FakeVerifier, GateWaiter, HeldClock, NOW_MS, OUTLASTING_SECONDS,
    RecordingNotifier, Temp, outlasting, scratch, scratch_removed, variant,
};

/// The flows' IDs: the flow a test requests, and the sub-flows below it, outermost first.
const TOP: &str = "ac6d5b7f-2a8e-4d4f-b1b2-6e7f8091a2d1";
const SUB: &str = "ac6d5b7f-2a8e-4d4f-b1b2-6e7f8091a2d2";
const DEEPER: &str = "ac6d5b7f-2a8e-4d4f-b1b2-6e7f8091a2d3";
const DEEPEST: &str = "ac6d5b7f-2a8e-4d4f-b1b2-6e7f8091a2d4";

#[cfg(test)]
mod helpers {
    use super::*;

    /// A child's command ID from its suffix, as `support::variant` writes it.
    pub fn child_id(suffix: &str) -> String {
        format!("4b3a2c1d-0e9f-4a8b-9c7d-6e5f4a3b{suffix}")
    }

    /// The folder beside the support directory the tests' children write into and wait on.
    pub fn base(temp: &Temp) -> PathBuf {
        temp.support.parent().unwrap().to_path_buf()
    }

    /// A flow with the ID `id`, its timeout and its `flow` block, declaring the text parameter
    /// `word`.
    pub fn flow(id: &str, name: &str, timeout_seconds: u32, block: &str) -> Vec<u8> {
        format!(
            "---\novercoil: 2\nid: \"{id}\"\nname: {name}\ntitle: A flow\nrisk: low\n\
             timeout_seconds: {timeout_seconds}\nparams:\n  - name: word\n    type: text\n    \
             default: hello\n---\n\n# A flow\n\nRuns its steps.\n\n## Run\n\n```flow\n{block}```\n"
        )
        .into_bytes()
    }

    /// One step running the version 1 child `suffix` with `word` bound to `binding`.
    pub fn command_step(name: &str, suffix: &str, binding: &str) -> String {
        format!(
            "  - id: {name}\n    command: {{id: \"{}\"}}\n    inputs: {{word: {binding}}}\n",
            child_id(suffix)
        )
    }

    /// One `flow` step running the sub-flow `id` with `word` bound to `binding`.
    pub fn flow_step(name: &str, id: &str, binding: &str) -> String {
        format!("  - id: {name}\n    flow: {{id: \"{id}\"}}\n    inputs: {{word: {binding}}}\n")
    }

    /// A version 1 child that waits for the file `file` beside the support directory and then
    /// exits 0, [`outlasting`] any test.
    pub fn held(temp: &Temp, suffix: &str, name: &str, file: &str) -> Vec<u8> {
        let argv = serde_json::to_string(&json!([
            "/bin/sh",
            "-c",
            format!(
                "while [ ! -e '{}' ]; do /bin/sleep 0.01; done",
                base(temp).join(file).display()
            ),
        ]))
        .unwrap();
        outlasting(variant(suffix, name, &argv))
    }

    /// The version 1 child that prints the word it is given.
    pub fn say(suffix: &str) -> Vec<u8> {
        variant(
            suffix,
            &format!("say-{suffix}"),
            "[\"/usr/bin/printf\", \"%s\", {\"param\": \"word\"}]",
        )
    }

    /// A version 2 work command with the ID suffix `suffix`, declaring the text parameter `word`
    /// and `outputs`, running `script` under `/bin/sh` with the word as `$1`.
    pub fn work(suffix: &str, name: &str, outputs: &str, script: &str) -> Vec<u8> {
        format!(
            "---\novercoil: 2\nid: \"{}\"\nname: {name}\ntitle: A child\nrisk: low\n\
             cwd: '/tmp'\ntimeout_seconds: 30\nparams:\n  - name: word\n    type: text\n\
             {outputs}---\n\n# A child\n\nRuns one process.\n\n## Run\n\n```argv\n{}\n```\n",
            child_id(suffix),
            serde_json::to_string(&json!(["/bin/sh", "-c", script, "sh", {"param": "word"}]))
                .unwrap(),
        )
        .into_bytes()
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

    /// Writes a command file of either version and admits it as the app would, under `policy`,
    /// with `any_valid` for `allow_scoped`, and for a flow its pins and step grants, answering
    /// its pin.
    pub fn approve_under(
        temp: &Temp,
        store: &mut Store,
        name: &str,
        bytes: &[u8],
        policy: Policy,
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
                    policy,
                    profiles: Vec::new(),
                    root: temp.root_id.clone(),
                    schema_digest: document.schema_digest(),
                    scope: (policy == Policy::AllowScoped).then_some(Scope::AnyValid),
                    secret_grants: Vec::new(),
                    source: overcoil_protocol::ops::Source {
                        root: "fixtures".to_owned(),
                        path: format!("{name}.md"),
                    },
                    target: None,
                    examples: None,
                    flow: flow.map(|(mut children, step_grants)| {
                        children.sort_by(|a, b| a.command_id.cmp(&b.command_id));
                        children.dedup();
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

    /// [`approve_under`] with `allow_scoped`.
    pub fn approve(
        temp: &Temp,
        store: &mut Store,
        name: &str,
        bytes: &[u8],
        flow: Option<(Vec<ChildPin>, Vec<StepGrant>)>,
    ) -> ChildPin {
        approve_under(temp, store, name, bytes, Policy::AllowScoped, flow)
    }

    /// A step's grant of the child `command_id`: `allow_scoped`, covering any valid `word`.
    pub fn grant(step: &str, command_id: &str) -> StepGrant {
        StepGrant {
            command_id: command_id.to_owned(),
            policy: Policy::AllowScoped,
            scope: Some(MixedScope {
                any_valid: vec!["word".to_owned()],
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

    /// The flow's step runs in claim order: the step, the run's ID and its state.
    pub fn step_runs(temp: &Temp, flow_run_id: &str) -> Vec<(String, String, String)> {
        let db = db(temp);
        let mut statement = db
            .prepare(
                "SELECT s.step, s.run_id, r.state FROM flow_step_runs s
                 JOIN runs r ON r.run_id = s.run_id
                 WHERE s.flow_run_id = ?1 ORDER BY r.rowid",
            )
            .unwrap();
        statement
            .query_map([flow_run_id], |row| {
                Ok((row.get(0)?, row.get(1)?, row.get(2)?))
            })
            .unwrap()
            .collect::<Result<_, _>>()
            .unwrap()
    }

    /// The run ID of the flow's latest step run of `step`, once there is one in `state`.
    pub async fn step_run_in(temp: &Temp, flow_run_id: &str, step: &str, state: &str) -> String {
        tokio::time::timeout(BOUND, async {
            loop {
                let found: Option<String> = db(temp)
                    .query_row(
                        "SELECT s.run_id FROM flow_step_runs s JOIN runs r ON r.run_id = s.run_id
                         WHERE s.flow_run_id = ?1 AND s.step = ?2 AND r.state = ?3
                         ORDER BY r.rowid DESC LIMIT 1",
                        [flow_run_id, step, state],
                        |row| row.get(0),
                    )
                    .ok();
                if let Some(run_id) = found {
                    return run_id;
                }
                tokio::time::sleep(Duration::from_millis(25)).await;
            }
        })
        .await
        .unwrap_or_else(|_| panic!("no step run of {step} reached {state}"))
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

    /// What stopped a step run, as its parentage row records it.
    pub fn stopped_by(temp: &Temp, run_id: &str) -> Option<String> {
        db(temp)
            .query_row(
                "SELECT stopped_by FROM flow_step_runs WHERE run_id = ?1",
                [run_id],
                |row| row.get(0),
            )
            .unwrap()
    }

    /// How each step of the flow settled: its settlement, empty while it hasn't, and its reason.
    pub fn settled(temp: &Temp, flow_run_id: &str) -> Vec<(String, String, Option<String>)> {
        let db = db(temp);
        let mut statement = db
            .prepare(
                "SELECT step, coalesce(settled, ''), reason FROM flow_steps WHERE flow_run_id = ?1
                 ORDER BY rowid",
            )
            .unwrap();
        statement
            .query_map([flow_run_id], |row| {
                Ok((row.get(0)?, row.get(1)?, row.get(2)?))
            })
            .unwrap()
            .collect::<Result<_, _>>()
            .unwrap()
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

    /// The refusal a run records.
    pub fn rejection(temp: &Temp, run_id: &str) -> Value {
        let text: Option<String> = db(temp)
            .query_row(
                "SELECT rejection_json FROM runs WHERE run_id = ?1",
                [run_id],
                |row| row.get(0),
            )
            .unwrap();
        text.map(|text| serde_json::from_str(&text).unwrap())
            .unwrap_or(Value::Null)
    }

    /// The run's record as `run.status` reports it.
    pub async fn status(client: &mut Client, run_id: &str) -> Map<String, Value> {
        let answered = client
            .call("run.status", json!({"run_id": run_id}), None)
            .await;
        assert!(answered.ok, "{:?}", answered.error);
        answered.result.unwrap()["run"].as_object().unwrap().clone()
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

    /// Requests the flow `TOP` with the word `hi` as the built-in principal, answering its
    /// run's ID once the request queued it.
    pub async fn request(temp: &Temp, running: &Running) -> String {
        request_as(temp, running, TOP, "top-1").await
    }

    /// Requests the flow `flow_id` with the word `hi` as the built-in principal under the
    /// request ID `request_id`, answering its run's ID and the state the request left it in.
    pub async fn requested(
        temp: &Temp,
        running: &Running,
        flow_id: &str,
        request_id: &str,
    ) -> (String, String) {
        let mut inputs = Map::new();
        inputs.insert("word".to_owned(), Value::from("hi"));
        running
            .request_flow(
                &temp.credential().principal_id,
                flow_id,
                &inputs,
                request_id,
            )
            .await
            .unwrap()
    }

    /// [`requested`], answering the run's ID once the request queued it.
    pub async fn request_as(
        temp: &Temp,
        running: &Running,
        flow_id: &str,
        request_id: &str,
    ) -> String {
        let (run_id, state) = requested(temp, running, flow_id, request_id).await;
        assert_eq!(state, "queued", "{:?}", rejection(temp, &run_id));
        run_id
    }

    /// Requests the command `command` outside any flow with its defaults, answering its run's ID.
    pub async fn request_command(client: &mut Client, command: &str, request_id: &str) -> String {
        let requested = client
            .call(
                "run.request",
                json!({"command": command, "inputs": {}, "expected_schema_digest": null}),
                Some(request_id),
            )
            .await;
        assert!(requested.ok, "{:?}", requested.error);
        requested.result.unwrap()["run_id"]
            .as_str()
            .unwrap()
            .to_owned()
    }

    /// The runs `run.pending` lists, read as the protocol's own shape.
    pub async fn pending(app: &mut Client) -> Vec<PendingRun> {
        let listed = app.call("run.pending", json!({}), None).await;
        assert!(listed.ok, "{:?}", listed.error);
        let result = Value::Object(listed.result.unwrap());
        overcoil_fixtures::round_trip::<RunPendingResult>(&result)
            .unwrap()
            .runs
    }

    /// Answers the waiting run `run_id` with the fingerprint `run.pending` showed for it.
    pub async fn answer(app: &mut Client, run_id: &str, answer: &str) -> Value {
        let listed = pending(app).await;
        let run = listed
            .iter()
            .find(|run| run.run_id == run_id)
            .unwrap_or_else(|| panic!("{run_id} isn't waiting"));
        let fingerprint = Value::from(run.invocation_fingerprint.clone());
        let presence = if answer == "confirm" {
            app.run_presence(run_id, &fingerprint).await
        } else {
            Value::Null
        };
        let answered = app
            .call(
                "decision.confirm_run",
                json!({
                    "run_id": run_id,
                    "answer": answer,
                    "invocation_fingerprint": fingerprint,
                    "target": null,
                    "presence": presence
                }),
                None,
            )
            .await;
        assert!(answered.ok, "{:?}", answered.error);
        Value::Object(answered.result.unwrap())
    }

    /// Confirms the waiting run `run_id`.
    pub async fn confirm(app: &mut Client, run_id: &str) {
        answer(app, run_id, "confirm").await;
    }

    /// The one sub-flow run of `step` in the flow's run `flow_run_id`, once it is `running`.
    pub async fn sub_flow_run(temp: &Temp, flow_run_id: &str, step: &str) -> String {
        step_run_in(temp, flow_run_id, step, "running").await
    }

    /// Writes the file `name` beside the support directory, releasing the children held on it.
    pub fn release(temp: &Temp, name: &str) {
        std::fs::write(base(temp).join(name), b"").unwrap();
    }

    /// A flow `TOP` whose step `inner` runs the sub-flow `SUB`, whose steps are `sub_block`,
    /// over children approved already, each pin with the step that names it; then the steps
    /// of `TOP` after `inner`, each over its own pinned child.
    pub fn top_over_sub(
        temp: &Temp,
        store: &mut Store,
        sub_block: &str,
        sub_children: &[(&str, ChildPin)],
        after: &[(&str, ChildPin, String)],
        timeout_seconds: u32,
    ) {
        let sub_pin = approve(
            temp,
            store,
            "sub",
            &flow(SUB, "sub", OUTLASTING_SECONDS, sub_block),
            Some((
                sub_children.iter().map(|(_, pin)| pin.clone()).collect(),
                sub_children
                    .iter()
                    .map(|(step, pin)| grant(step, &pin.command_id))
                    .collect(),
            )),
        );
        let mut block = format!("steps:\n{}", flow_step("inner", SUB, "{input: word}"));
        let mut pins = vec![sub_pin];
        let mut grants = vec![grant("inner", SUB)];
        for (step, pin, written) in after {
            block.push_str(written);
            pins.push(pin.clone());
            grants.push(grant(step, &pin.command_id));
        }
        approve(
            temp,
            store,
            "top",
            &flow(TOP, "top", timeout_seconds, &block),
            Some((pins, grants)),
        );
    }

    /// A flow ID of its own for each `n` below 1000, beside [`TOP`] and the sub-flows below it.
    pub fn flow_id(n: u16) -> String {
        format!("ac6d5b7f-2a8e-4d4f-b1b2-6e7f8091b{n:03}")
    }

    /// `TOP` over `SUB`, whose one step `say` runs the child `say_suffix`, with the grant of
    /// `TOP`'s step `inner` asking first; then `TOP`'s step `later` over the child
    /// `later_suffix`, which only `TOP` pins.
    pub fn top_asking_for_sub(
        temp: &Temp,
        store: &mut Store,
        say_suffix: &str,
        later_suffix: &str,
    ) {
        let say_pin = approve(temp, store, "say", &say(say_suffix), None);
        let later_pin = approve(temp, store, "later", &say(later_suffix), None);
        let sub_pin = approve(
            temp,
            store,
            "sub",
            &flow(
                SUB,
                "sub",
                OUTLASTING_SECONDS,
                &format!(
                    "steps:\n{}",
                    command_step("say", say_suffix, "{input: word}")
                ),
            ),
            Some((
                vec![say_pin.clone()],
                vec![grant("say", &say_pin.command_id)],
            )),
        );
        approve(
            temp,
            store,
            "top",
            &flow(
                TOP,
                "top",
                OUTLASTING_SECONDS,
                &format!(
                    "steps:\n{}{}",
                    flow_step("inner", SUB, "{input: word}"),
                    command_step("later", later_suffix, "{input: word}"),
                ),
            ),
            Some((
                vec![sub_pin, later_pin.clone()],
                vec![
                    StepGrant {
                        policy: Policy::Confirm,
                        scope: None,
                        ..grant("inner", SUB)
                    },
                    grant("later", &later_pin.command_id),
                ],
            )),
        );
    }

    /// With `SUB`'s step `wait` over a child held until the test releases it: a run of `SUB`
    /// outside `TOP` requested and its step running, then `TOP` requested and the sub-flow's run
    /// of its step `inner` `queued` behind it. Answers the outside run, `TOP`'s run and the
    /// sub-flow's run.
    pub async fn queued_behind_outside(temp: &Temp, running: &Running) -> (String, String, String) {
        let outside = request_as(temp, running, SUB, "sub-1").await;
        step_run_in(temp, &outside, "wait", "running").await;
        let top = request(temp, running).await;
        let sub = step_run_in(temp, &top, "inner", "queued").await;
        (outside, top, sub)
    }

    /// The run's state once it ended.
    pub async fn ended_state(temp: &Temp, run_id: &str) -> String {
        tokio::time::timeout(BOUND, async {
            loop {
                let state = run_state(temp, run_id);
                if ![
                    "requested",
                    "awaiting_confirmation",
                    "queued",
                    "starting",
                    "running",
                ]
                .contains(&state.as_str())
                {
                    return state;
                }
                tokio::time::sleep(Duration::from_millis(25)).await;
            }
        })
        .await
        .unwrap_or_else(|_| panic!("the run {run_id} did not end"))
    }

    /// Whether the flow's run passed its boundary: it has its `flow_runs` row.
    pub fn past_boundary(temp: &Temp, run_id: &str) -> bool {
        db(temp)
            .query_row(
                "SELECT EXISTS (SELECT 1 FROM flow_runs WHERE run_id = ?1)",
                [run_id],
                |row| row.get(0),
            )
            .unwrap()
    }
}

use helpers::*;

/// A clock a test moves by hand whose wall clock it can set apart from the clock that counts
/// time since boot, as a person setting the Mac's clock does; the flow's clock decides a deadline
/// on the second, and a run is requested at the first.
#[cfg(test)]
mod split_clock {
    use std::sync::atomic::{AtomicI64, Ordering};

    use overcoil_runtime::clock::{Clock, Readings};

    pub struct SplitClock {
        pub wall: AtomicI64,
        pub continuous: AtomicI64,
    }

    impl SplitClock {
        pub fn at(wall_ms: i64, continuous_ms: i64) -> Self {
            Self {
                wall: AtomicI64::new(wall_ms),
                continuous: AtomicI64::new(continuous_ms),
            }
        }

        /// Both clocks move on by `ms`.
        pub fn advance(&self, ms: i64) {
            self.wall.fetch_add(ms, Ordering::SeqCst);
            self.continuous.fetch_add(ms, Ordering::SeqCst);
        }
    }

    impl Clock for SplitClock {
        fn now_ms(&self) -> i64 {
            self.wall.load(Ordering::SeqCst)
        }

        fn readings(&self) -> Readings {
            let continuous = self.continuous.load(Ordering::SeqCst);
            Readings {
                wall_ms: self.now_ms(),
                continuous_ms: continuous,
                uptime_ms: continuous,
                boot: String::new(),
            }
        }
    }
}

use split_clock::SplitClock;

/// A `flow` step runs its sub-flow as a flow's run of its own under the flow's run: requested by
/// the flow-run caller and recorded as a flow's run, it captures its own children at its own
/// boundary and runs them; its steps get the scratch folder of the flow that started it and the
/// sub-flow's own run ID; its outputs reach the parent's later step and the parent's own outputs,
/// and the parent takes its report when it is the result step. The sub-flow owns no scratch
/// folder, and the parent's is gone once it ends.
#[tokio::test]
async fn a_sub_flow_runs_as_a_flow_of_its_own_and_passes_its_outputs_up() {
    let temp = Temp::new();
    let mut store = temp.open_store();
    temp.register_root(&mut store);
    let seen = base(&temp).join("seen");
    let report = work(
        "0201",
        "report",
        "outputs:\n  type: object\n  required: [said]\n  properties:\n    said: {type: string, maxLength: 16}\n",
        &format!(
            "printf '%s\\n%s\\n' \"$OC_FLOW_DIR\" \"$OC_PARENT_RUN_ID\" > '{}' && \
             printf '{{\"overcoil_result\": 3, \"status\": \"complete\", \"summary\": \"Said %s\", \"outputs\": {{\"said\": \"%s\"}}}}' \"$1\" \"$1\" > \"$OC_RESULT\"",
            seen.display()
        ),
    );
    let echoed = base(&temp).join("echoed");
    let echo = work(
        "0202",
        "echo",
        "",
        &format!("printf '%s' \"$1\" > '{}'", echoed.display()),
    );
    let report_pin = approve(&temp, &mut store, "report", &report, None);
    let echo_pin = approve(&temp, &mut store, "echo", &echo, None);
    let sub_pin = approve(
        &temp,
        &mut store,
        "sub",
        &flow(
            SUB,
            "sub",
            OUTLASTING_SECONDS,
            &format!(
                "steps:\n{}outputs:\n  said: {{from: say, output: /said}}\nresult: [say]\n",
                command_step("say", "0201", "{input: word}")
            ),
        ),
        Some((
            vec![report_pin.clone()],
            vec![grant("say", &report_pin.command_id)],
        )),
    );
    approve(
        &temp,
        &mut store,
        "top",
        &flow(
            TOP,
            "top",
            OUTLASTING_SECONDS,
            &format!(
                "steps:\n{}{}outputs:\n  said: {{from: inner, output: /said}}\nresult: [inner]\n",
                flow_step("inner", SUB, "{input: word}"),
                command_step("echo", "0202", "{from: inner, output: /said}"),
            ),
        ),
        Some((
            vec![sub_pin, echo_pin.clone()],
            vec![grant("inner", SUB), grant("echo", &echo_pin.command_id)],
        )),
    );
    drop(store);

    let running = start(temp.config()).await.unwrap();
    let mut client = local(&temp, &running).await;
    let top = request(&temp, &running).await;
    let ended = client.wait_for_run(&top).await;
    assert_eq!(
        ended["state"],
        "succeeded",
        "{:?}",
        flow_result(&temp, &top)
    );

    let runs = step_runs(&temp, &top);
    assert_eq!(
        runs.iter()
            .map(|(step, _, state)| (step.as_str(), state.as_str()))
            .collect::<Vec<_>>(),
        [("inner", "succeeded"), ("echo", "succeeded")]
    );
    let sub = runs[0].1.clone();
    let sub_status = status(&mut client, &sub).await;
    assert_eq!(sub_status["requested_by"]["kind"], "flow");
    assert_eq!(sub_status["parent"]["run_id"], json!(top));
    assert_eq!(sub_status["parent"]["step"], "inner");
    assert!(sub_status["flow"]["deadline_at"].is_string());
    assert_eq!(sub_status["flow"]["stop"], Value::Null);
    let captured: Vec<String> = {
        let db = db(&temp);
        let mut statement = db
            .prepare("SELECT command_id FROM flow_captures WHERE flow_run_id = ?1")
            .unwrap();
        statement
            .query_map([&sub], |row| row.get(0))
            .unwrap()
            .collect::<Result<_, _>>()
            .unwrap()
    };
    assert_eq!(captured, [report_pin.command_id]);

    // The sub-flow's step got the parent's scratch folder and the sub-flow's own run ID.
    let seen = std::fs::read_to_string(&seen).unwrap();
    let mut lines = seen.lines();
    assert_eq!(
        lines.next().map(Path::new),
        Some(scratch(&temp, &top).as_path())
    );
    assert_eq!(lines.next(), Some(sub.as_str()));
    scratch_removed(&temp, &top).await;
    assert!(!scratch(&temp, &sub).exists());

    // Its outputs reached the parent's later step and the parent's own outputs, and the parent
    // took its report.
    assert_eq!(std::fs::read_to_string(&echoed).unwrap(), "hi");
    let sub_result = flow_result(&temp, &sub);
    assert_eq!(sub_result["outputs"], json!({"said": "hi"}));
    let result = flow_result(&temp, &top);
    assert_eq!(result["outputs"], json!({"said": "hi"}));
    assert_eq!(result["summary"], "Said hi");
    assert_eq!(result["task_status"], "complete");
    assert_eq!(result["steps"]["inner"]["run_state"], "succeeded");
    assert_eq!(result["steps"]["inner"]["task_status"], "complete");
    assert_eq!(result["steps"]["inner"]["inputs"], json!({"word": "hi"}));
    running.stop().await;
}

/// Sub-flows nest to the depth composition admits: a flow over three levels of sub-flows runs
/// each as a flow's run under the one above it, to the command at the bottom, and every level's
/// run is read and followed from the flow the principal requested.
#[tokio::test]
async fn sub_flows_nest_to_the_depth_composition_admits() {
    let temp = Temp::new();
    let mut store = temp.open_store();
    temp.register_root(&mut store);
    let say_pin = approve(&temp, &mut store, "say", &say("0301"), None);
    let mut below = (
        DEEPEST,
        approve(
            &temp,
            &mut store,
            "deepest",
            &flow(
                DEEPEST,
                "deepest",
                OUTLASTING_SECONDS,
                &format!("steps:\n{}", command_step("say", "0301", "{input: word}")),
            ),
            Some((
                vec![say_pin.clone()],
                vec![grant("say", &say_pin.command_id)],
            )),
        ),
    );
    for (id, name) in [(DEEPER, "deeper"), (SUB, "sub"), (TOP, "top")] {
        let pin = approve(
            &temp,
            &mut store,
            name,
            &flow(
                id,
                name,
                OUTLASTING_SECONDS,
                &format!("steps:\n{}", flow_step("nested", below.0, "{input: word}")),
            ),
            Some((vec![below.1.clone()], vec![grant("nested", below.0)])),
        );
        below = (id, pin);
    }
    drop(store);

    let running = start(temp.config()).await.unwrap();
    let mut client = local(&temp, &running).await;
    let top = request(&temp, &running).await;
    assert_eq!(client.wait_for_run(&top).await["state"], "succeeded");
    let mut flow_run = top.clone();
    for command_id in [SUB, DEEPER, DEEPEST] {
        let runs = step_runs(&temp, &flow_run);
        assert_eq!(runs.len(), 1, "{command_id}");
        let (_, run_id, state) = runs[0].clone();
        assert_eq!(state, "succeeded");
        let record = status(&mut client, &run_id).await;
        assert_eq!(record["command"]["id"], command_id);
        assert_eq!(record["parent"]["run_id"], json!(flow_run));
        flow_run = run_id;
    }
    let bottom = step_runs(&temp, &flow_run);
    assert_eq!(bottom.len(), 1);
    assert_eq!(bottom[0].2, "succeeded");
    running.stop().await;
}

/// `ARCHITECTURE.md` §10.2: a sub-flow's own boundary checks its own pins, so a new generation of a
/// command only the sub-flow pins refuses the sub-flow's run at its claim with `child_changed`
/// and fails the parent's step, though the parent's own pins all hold.
#[tokio::test]
async fn a_sub_flows_own_pins_are_checked_at_its_own_boundary() {
    let temp = Temp::new();
    let mut store = temp.open_store();
    temp.register_root(&mut store);
    let say_pin = approve(&temp, &mut store, "say", &say("0401"), None);
    top_over_sub(
        &temp,
        &mut store,
        &format!("steps:\n{}", command_step("say", "0401", "{input: word}")),
        &[("say", say_pin)],
        &[],
        OUTLASTING_SECONDS,
    );
    // The child only the sub-flow pins is approved again.
    approve(&temp, &mut store, "say", &say("0401"), None);
    drop(store);

    let running = start(temp.config()).await.unwrap();
    let mut client = local(&temp, &running).await;
    let top = request(&temp, &running).await;
    assert_eq!(client.wait_for_run(&top).await["state"], "failed");
    let runs = step_runs(&temp, &top);
    assert_eq!(runs.len(), 1);
    let (_, sub, state) = &runs[0];
    assert_eq!(state, "rejected");
    let refusal = rejection(&temp, sub);
    assert_eq!(refusal["code"], "not_approved", "{refusal}");
    assert_eq!(refusal["details"]["reason"], "child_changed");
    assert!(step_runs(&temp, sub).is_empty());
    running.stop().await;
}

/// A cancellation of the parent is the sub-flow's own stop: it is written on the sub-flow's run,
/// which stops its step run in flight and lets its clean-up step run; the sub-flow ends
/// `cancelled` reporting the cancellation, and so does its parent.
#[tokio::test]
async fn cancelling_the_parent_cancels_its_sub_flow_whose_clean_up_steps_still_run() {
    let temp = Temp::new();
    let mut store = temp.open_store();
    temp.register_root(&mut store);
    let held_pin = approve(
        &temp,
        &mut store,
        "held",
        &held(&temp, "0501", "held", "go"),
        None,
    );
    let say_pin = approve(&temp, &mut store, "say", &say("0502"), None);
    top_over_sub(
        &temp,
        &mut store,
        &format!(
            "steps:\n{}{}    always: true\n",
            command_step("wait", "0501", "{input: word}"),
            command_step("tidy", "0502", "{input: word}"),
        ),
        &[("wait", held_pin), ("tidy", say_pin)],
        &[],
        OUTLASTING_SECONDS,
    );
    drop(store);

    let running = start(temp.config()).await.unwrap();
    let mut client = local(&temp, &running).await;
    let top = request(&temp, &running).await;
    let sub = sub_flow_run(&temp, &top, "inner").await;
    let wait = step_run_in(&temp, &sub, "wait", "running").await;
    let cancelled = client
        .call("run.cancel", json!({"run_id": top}), None)
        .await;
    assert!(cancelled.ok, "{:?}", cancelled.error);

    let ended = client.wait_for_run(&top).await;
    assert_eq!(ended["state"], "cancelled");
    assert_eq!(ended["flow"]["stop"]["cause"], "cancellation");
    assert_eq!(run_state(&temp, &wait), "cancelled");
    assert_eq!(stopped_by(&temp, &wait).as_deref(), Some("cancellation"));
    assert_eq!(run_state(&temp, &sub), "cancelled");
    let sub_status = status(&mut client, &sub).await;
    assert_eq!(sub_status["flow"]["stop"]["cause"], "cancellation");
    let tidy = flow_result(&temp, &sub)["steps"]["tidy"].clone();
    assert_eq!(tidy["settled"], "ran");
    assert_eq!(tidy["run_state"], "succeeded");
    assert_eq!(
        flow_result(&temp, &top)["steps"]["inner"]["run_state"],
        "cancelled"
    );
    running.stop().await;
}

/// `ARCHITECTURE.md` §10.2: a stop of the parent that isn't written on the sub-flow's rows stops it
/// through the flow-run caller: a new generation of a child only the parent pins lets the
/// sub-flow's step in flight finish and starts no later step of it. The sub-flow ends `cancelled`
/// with no stop of its own to report; its parent reports the new generation.
#[tokio::test]
async fn a_new_generation_of_a_child_only_the_parent_pins_stops_its_sub_flow() {
    let temp = Temp::new();
    let mut store = temp.open_store();
    temp.register_root(&mut store);
    let held_pin = approve(
        &temp,
        &mut store,
        "held",
        &held(&temp, "0601", "held", "go"),
        None,
    );
    let say_pin = approve(&temp, &mut store, "say", &say("0602"), None);
    let after_bytes = say("0603");
    let after_pin = approve(&temp, &mut store, "after", &after_bytes, None);
    top_over_sub(
        &temp,
        &mut store,
        &format!(
            "steps:\n{}{}",
            command_step("wait", "0601", "{input: word}"),
            command_step("next", "0602", "{input: word}"),
        ),
        &[("wait", held_pin), ("next", say_pin)],
        &[(
            "after",
            after_pin,
            command_step("after", "0603", "{input: word}"),
        )],
        OUTLASTING_SECONDS,
    );
    drop(store);

    let running = start(temp.config()).await.unwrap();
    let mut client = local(&temp, &running).await;
    let top = request(&temp, &running).await;
    let sub = sub_flow_run(&temp, &top, "inner").await;
    let wait = step_run_in(&temp, &sub, "wait", "running").await;
    let changed_at = {
        let mut store = temp.open_store();
        approve(&temp, &mut store, "after", &after_bytes, None);
        store
            .records()
            .unwrap()
            .last()
            .map(|record| record.recorded_at.clone())
            .unwrap()
    };
    release(&temp, "go");

    let ended = client.wait_for_run(&top).await;
    assert_eq!(ended["state"], "cancelled");
    assert_eq!(
        ended["flow"]["stop"],
        json!({"cause": "new_generation", "at": changed_at, "command_id": child_id("0603")})
    );
    assert_eq!(run_state(&temp, &wait), "succeeded");
    assert_eq!(run_state(&temp, &sub), "cancelled");
    assert_eq!(
        settled(&temp, &sub),
        [
            ("wait".to_owned(), "ran".to_owned(), None),
            (
                "next".to_owned(),
                "skipped".to_owned(),
                Some("flow_stopped".to_owned())
            ),
        ]
    );
    assert_eq!(status(&mut client, &sub).await["flow"]["stop"], Value::Null);
    assert_eq!(
        flow_result(&temp, &top)["steps"]["after"]["settled"],
        "skipped"
    );
    running.stop().await;
}

/// The parent's deadline bounds its sub-flow: its stop is written on the sub-flow's rows too, so
/// the sub-flow's step run in flight ends `timed_out` and the sub-flow and its parent end
/// `timed_out`, each reporting its deadline stop.
#[tokio::test]
async fn the_parents_deadline_times_its_sub_flow_out() {
    let temp = Temp::new();
    let mut store = temp.open_store();
    temp.register_root(&mut store);
    let held_pin = approve(
        &temp,
        &mut store,
        "held",
        &held(&temp, "0701", "held", "go"),
        None,
    );
    top_over_sub(
        &temp,
        &mut store,
        &format!("steps:\n{}", command_step("wait", "0701", "{input: word}")),
        &[("wait", held_pin)],
        &[],
        5,
    );
    drop(store);

    let clock = Arc::new(FakeClock(AtomicI64::new(NOW_MS)));
    let running = start(temp.config_with(FakeVerifier::accepting(), clock.clone()))
        .await
        .unwrap();
    let mut client = local(&temp, &running).await;
    let top = request(&temp, &running).await;
    let sub = sub_flow_run(&temp, &top, "inner").await;
    let wait = step_run_in(&temp, &sub, "wait", "running").await;
    clock.0.fetch_add(6_000, Ordering::SeqCst);

    let ended = client.wait_for_run(&top).await;
    assert_eq!(ended["state"], "timed_out");
    assert_eq!(ended["flow"]["stop"]["cause"], "deadline");
    assert_eq!(run_state(&temp, &wait), "timed_out");
    assert_eq!(stopped_by(&temp, &wait).as_deref(), Some("flow_deadline"));
    assert_eq!(run_state(&temp, &sub), "timed_out");
    let sub_status = status(&mut client, &sub).await;
    assert_eq!(
        sub_status["flow"]["stop"],
        json!({"cause": "deadline", "at": to_time(NOW_MS + 6_000), "command_id": null})
    );
    running.stop().await;
}

/// A sub-flow whose step grant asks waits for the person at its own boundary, in a flow started
/// by hand, listed as the step of its parent with the sub-flow's invocation; once confirmed it
/// runs, and its parent with it.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_sub_flow_its_grant_does_not_cover_waits_for_the_persons_confirmation() {
    let temp = Temp::new();
    let mut store = temp.open_store();
    temp.register_root(&mut store);
    let say_pin = approve(&temp, &mut store, "say", &say("0801"), None);
    let sub_pin = approve(
        &temp,
        &mut store,
        "sub",
        &flow(
            SUB,
            "sub",
            OUTLASTING_SECONDS,
            &format!("steps:\n{}", command_step("say", "0801", "{input: word}")),
        ),
        Some((
            vec![say_pin.clone()],
            vec![grant("say", &say_pin.command_id)],
        )),
    );
    approve(
        &temp,
        &mut store,
        "top",
        &flow(
            TOP,
            "top",
            OUTLASTING_SECONDS,
            &format!("steps:\n{}", flow_step("inner", SUB, "{input: word}")),
        ),
        Some((
            vec![sub_pin],
            vec![StepGrant {
                policy: Policy::Confirm,
                scope: None,
                ..grant("inner", SUB)
            }],
        )),
    );
    drop(store);

    let running = start(temp.config()).await.unwrap();
    let mut client = local(&temp, &running).await;
    let top = request(&temp, &running).await;
    let sub = step_run_in(&temp, &top, "inner", "awaiting_confirmation").await;
    let mut app = app(&running).await;
    let waiting = pending(&mut app).await;
    let listed = waiting.iter().find(|run| run.run_id == sub).unwrap();
    assert!(
        matches!(&listed.requested_by, PendingRequester::Step(_)),
        "{:?}",
        listed.requested_by
    );
    let listed = serde_json::to_value(listed).unwrap();
    assert_eq!(
        listed["requested_by"]["flow_run_id"],
        json!(top),
        "{listed}"
    );
    assert_eq!(listed["requested_by"]["step"], "inner", "{listed}");
    assert_eq!(listed["invocation"]["runner"], "flow", "{listed}");
    confirm(&mut app, &sub).await;
    assert_eq!(client.wait_for_run(&top).await["state"], "succeeded");
    assert_eq!(run_state(&temp, &sub), "succeeded");
    running.stop().await;
}

/// `decision.skip_cleanup` stops a flow and skips the clean-up steps of every sub-flow running
/// under it too, so the sub-flow ends without them.
#[tokio::test]
async fn skipping_clean_up_steps_reaches_the_sub_flows() {
    let temp = Temp::new();
    let mut store = temp.open_store();
    temp.register_root(&mut store);
    let held_pin = approve(
        &temp,
        &mut store,
        "held",
        &held(&temp, "0901", "held", "go"),
        None,
    );
    let say_pin = approve(&temp, &mut store, "say", &say("0902"), None);
    top_over_sub(
        &temp,
        &mut store,
        &format!(
            "steps:\n{}{}    always: true\n",
            command_step("wait", "0901", "{input: word}"),
            command_step("tidy", "0902", "{input: word}"),
        ),
        &[("wait", held_pin), ("tidy", say_pin)],
        &[],
        OUTLASTING_SECONDS,
    );
    drop(store);

    let running = start(temp.config()).await.unwrap();
    let mut client = local(&temp, &running).await;
    let top = request(&temp, &running).await;
    let sub = sub_flow_run(&temp, &top, "inner").await;
    step_run_in(&temp, &sub, "wait", "running").await;
    let mut app = app(&running).await;
    let skipped = app
        .call("decision.skip_cleanup", json!({"run_id": top}), None)
        .await;
    assert!(skipped.ok, "{:?}", skipped.error);
    let skipped = skipped.result.unwrap();
    assert_eq!(skipped["cancel"], "requested");
    assert_eq!(skipped["skipped"], json!([]));

    assert_eq!(client.wait_for_run(&top).await["state"], "cancelled");
    assert_eq!(
        settled(&temp, &sub)
            .into_iter()
            .find(|(step, _, _)| step == "tidy"),
        Some((
            "tidy".to_owned(),
            "skipped".to_owned(),
            Some("person_skipped".to_owned())
        ))
    );
    assert!(
        step_runs(&temp, &sub)
            .iter()
            .all(|(step, _, _)| step != "tidy")
    );
    running.stop().await;
}

/// `spec/results/fixtures/keep.json`, the case over sub-flows: each of the case's `flow` steps
/// runs a sub-flow of its own that keeps the deliverable its one step names, and when the parent
/// ends, what a kept `flow` step's sub-flow kept outlives it while what a sub-flow `keep` doesn't
/// name kept is removed with `flow_ended`.
#[tokio::test]
async fn a_kept_flow_step_keeps_what_its_sub_flow_kept() {
    let manifest = overcoil_fixtures::Manifest::load("results", "keep").unwrap();
    let case = manifest
        .cases
        .iter()
        .find(|case| case.name == "sub-flow-kept-and-not")
        .unwrap();
    let input = &case.input().unwrap()["json"];
    let expected = case.expected().unwrap();

    let temp = Temp::new();
    let mut store = temp.open_store();
    temp.register_root(&mut store);
    let mut block = "steps:\n".to_owned();
    let mut pins = Vec::new();
    let mut grants = Vec::new();
    // Each kept artifact's run, by the step whose sub-flow made it.
    let mut named = Vec::new();
    let runs = input["runs"].as_array().unwrap();
    for (index, (run, sub_id)) in runs.iter().zip([SUB, DEEPER, DEEPEST]).enumerate() {
        assert_eq!(run["kind"], "sub_flow");
        let step = run["step"].as_str().unwrap();
        let [kept] = run["kept_by_sub_flow"].as_array().unwrap().as_slice() else {
            panic!("one artifact per sub-flow");
        };
        let path = kept["path"].as_str().unwrap();
        let result = json!({
            "overcoil_result": 1,
            "status": "complete",
            "deliverables": [{"path": path, "label": "made"}],
        });
        let script = format!(
            "printf x > \"$OC_ARTIFACT_DIR/{path}\" && printf '%s' '{result}' > \"$OC_RESULT\""
        );
        let suffix = format!("11{index:02}");
        let maker = variant(
            &suffix,
            &format!("make-{step}"),
            &serde_json::to_string(&json!(["/bin/sh", "-c", script])).unwrap(),
        );
        let maker_pin = approve(&temp, &mut store, &format!("make-{step}"), &maker, None);
        let sub_pin = approve(
            &temp,
            &mut store,
            &format!("sub-{step}"),
            &flow(
                sub_id,
                &format!("sub-{step}"),
                OUTLASTING_SECONDS,
                &format!(
                    "steps:\n{}keep: [make]\n",
                    command_step("make", &suffix, "{input: word}")
                ),
            ),
            Some((
                vec![maker_pin.clone()],
                vec![grant("make", &maker_pin.command_id)],
            )),
        );
        block.push_str(&flow_step(step, sub_id, "{input: word}"));
        pins.push(sub_pin);
        grants.push(grant(step, sub_id));
        named.push((step.to_owned(), kept["run"].as_str().unwrap().to_owned()));
    }
    block.push_str(&format!("keep: {}\n", input["keep"]));
    approve(
        &temp,
        &mut store,
        "top",
        &flow(TOP, "top", OUTLASTING_SECONDS, &block),
        Some((pins, grants)),
    );
    drop(store);

    let running = start(temp.config()).await.unwrap();
    let mut client = local(&temp, &running).await;
    let top = request(&temp, &running).await;
    assert_eq!(client.wait_for_run(&top).await["state"], "succeeded");
    // The case names the run inside each sub-flow; it is found through the step that names it.
    let mut case_runs = Vec::new();
    for (step, sub) in step_runs(&temp, &top)
        .into_iter()
        .map(|(step, run_id, _)| (step, run_id))
    {
        let inner = step_runs(&temp, &sub);
        let case_run = &named.iter().find(|(named, _)| *named == step).unwrap().1;
        case_runs.push((inner[0].1.clone(), case_run.clone()));
    }
    let db = db(&temp);
    let mut statement = db
        .prepare("SELECT run_id, path, removal_reason FROM artifacts ORDER BY run_id, path")
        .unwrap();
    let artifacts: Vec<(String, String, Option<String>)> = statement
        .query_map([], |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)))
        .unwrap()
        .collect::<Result<_, _>>()
        .unwrap();
    assert_eq!(artifacts.len(), runs.len());
    let case_run = |run_id: &str| {
        case_runs
            .iter()
            .find(|(id, _)| id == run_id)
            .map(|(_, run)| run.clone())
            .unwrap()
    };
    let kept: Vec<Value> = artifacts
        .iter()
        .filter(|(_, _, removed)| removed.is_none())
        .map(|(run_id, path, _)| json!({"run": case_run(run_id), "path": path}))
        .collect();
    assert_eq!(Value::Array(kept), expected["kept"]);
    assert!(
        artifacts
            .iter()
            .filter(|(_, _, removed)| removed.is_some())
            .all(|(_, _, removed)| removed.as_deref() == Some("flow_ended"))
    );
    running.stop().await;
}

#[cfg(test)]
mod drivers {
    use super::*;

    /// Drives one `flow-recovery.json` case over a sub-flow: the parent's first step runs a sub-flow
    /// whose one step is in the state the case names when the runtime stops, a step that waits for
    /// its confirmation running a child whose own approval asks first; every later step of the
    /// parent hasn't begun. Then a start on the same support directory, and what the case expects
    /// of both levels.
    pub async fn drive_sub_flow_recovery(case: &str, input: &Value, expected: &Value) {
        let temp = Temp::new();
        let mut store = temp.open_store();
        temp.register_root(&mut store);
        assert_eq!(input["deadline_committed"], false, "{case}");
        let steps = input["steps"].as_array().unwrap();
        let inner = &steps[0]["sub_flow"]["steps"][0];
        let inner_step = inner["step"].as_str().unwrap();
        let inner_state = inner["run_state"].as_str().unwrap();
        let asks = inner_state == "awaiting_confirmation";
        let inner_pin = approve_under(
            &temp,
            &mut store,
            "inner",
            &held(&temp, "1201", "inner", "go"),
            if asks {
                Policy::Confirm
            } else {
                Policy::AllowScoped
            },
            None,
        );
        let sub_pin = approve(
            &temp,
            &mut store,
            "sub",
            &flow(
                SUB,
                "sub",
                OUTLASTING_SECONDS,
                &format!(
                    "steps:\n{}",
                    command_step(inner_step, "1201", "{input: word}")
                ),
            ),
            Some((vec![inner_pin], vec![grant(inner_step, &child_id("1201"))])),
        );
        let outer_step = steps[0]["step"].as_str().unwrap();
        let mut block = format!("steps:\n{}", flow_step(outer_step, SUB, "{input: word}"));
        let mut pins = vec![sub_pin];
        let mut grants = vec![grant(outer_step, SUB)];
        for (index, later) in steps[1..].iter().enumerate() {
            assert_eq!(later["run_state"], Value::Null, "{case}");
            let name = later["step"].as_str().unwrap();
            let suffix = format!("13{index:02}");
            pins.push(approve(&temp, &mut store, name, &say(&suffix), None));
            grants.push(grant(name, &child_id(&suffix)));
            block.push_str(&command_step(name, &suffix, "{input: word}"));
        }
        approve(
            &temp,
            &mut store,
            "top",
            &flow(TOP, "top", OUTLASTING_SECONDS, &block),
            Some((pins, grants)),
        );
        drop(store);

        let running = start(temp.config()).await.unwrap();
        let top = request(&temp, &running).await;
        let sub = sub_flow_run(&temp, &top, outer_step).await;
        let first = step_run_in(&temp, &sub, inner_step, inner_state).await;
        running.stop().await;

        let running = start(temp.config()).await.unwrap();
        assert_eq!(run_state(&temp, &top), expected["flow_state"], "{case}");
        for step_expected in expected["steps"].as_array().unwrap() {
            let name = step_expected["step"].as_str().unwrap();
            let run = step_runs(&temp, &top)
                .into_iter()
                .find(|(step, _, _)| step == name);
            assert_eq!(
                run.as_ref().map(|(_, _, state)| state.as_str()),
                step_expected["run_state"].as_str(),
                "{case}: {name}"
            );
            match step_expected["step_state"].as_str().unwrap() {
                // The sub-flow's step is still in flight in its parent.
                "running" => assert!(
                    settled(&temp, &top)
                        .iter()
                        .any(|(step, settled, _)| step == name && settled.is_empty()),
                    "{case}: {name}"
                ),
                "interrupted_unknown" => assert_eq!(
                    flow_result(&temp, &top)["steps"][name]["run_state"],
                    "interrupted_unknown",
                    "{case}: {name}"
                ),
                "skipped" => assert_eq!(
                    flow_result(&temp, &top)["steps"][name]["settled"],
                    "skipped",
                    "{case}: {name}"
                ),
                other => panic!("{case}: no step is {other} here"),
            }
        }
        let sub_expected = &expected["steps"][0]["sub_flow"]["steps"][0];
        assert_eq!(
            run_state(&temp, &first),
            sub_expected["run_state"],
            "{case}"
        );
        match sub_expected["step_state"].as_str().unwrap() {
            "interrupted_unknown" => {
                assert_eq!(run_state(&temp, &sub), "interrupted_unknown", "{case}");
                assert_eq!(
                    flow_result(&temp, &sub)["steps"][inner_step]["run_state"],
                    "interrupted_unknown",
                    "{case}"
                );
            }
            // Claimed again under a new run, once the restart ended the first before its boundary.
            "ready" => assert_eq!(run_state(&temp, &sub), "running", "{case}"),
            other => panic!("{case}: no sub-flow step is {other} here"),
        }
        let runs_before = (step_runs(&temp, &top).len(), step_runs(&temp, &sub).len());
        if expected["may_dispatch"] == true {
            let again = step_run_in(
                &temp,
                &sub,
                inner_step,
                if asks {
                    "awaiting_confirmation"
                } else {
                    "running"
                },
            )
            .await;
            assert_ne!(again, first, "{case}");
            if asks {
                confirm(&mut app(&running).await, &again).await;
            }
            step_run_in(&temp, &sub, inner_step, "running").await;
            release(&temp, "go");
            let mut client = local(&temp, &running).await;
            assert_eq!(client.wait_for_run(&top).await["state"], "succeeded");
            assert_eq!(run_state(&temp, &sub), "succeeded", "{case}");
        } else {
            assert_eq!(
                (step_runs(&temp, &top).len(), step_runs(&temp, &sub).len()),
                runs_before,
                "{case}: nothing of either flow ran again"
            );
        }
        running.stop().await;
    }
}

use drivers::*;

/// `ARCHITECTURE.md` §10.2: the cases of `spec/policy/fixtures/flow-recovery.json` over a sub-flow, which
/// `tests/it/flows.rs` lists as driven here: a restart settles a sub-flow as a flow from its own
/// step runs and then its parent, and never replays a step at either level.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_restart_settles_a_sub_flow_and_then_its_parent() {
    let manifest = overcoil_fixtures::Manifest::load("policy", "flow-recovery").unwrap();
    let mut driven = 0;
    for case in &manifest.cases {
        let input = &case.input().unwrap()["json"];
        if input["steps"][0]["sub_flow"].is_null() {
            continue;
        }
        drive_sub_flow_recovery(&case.name, input, case.expected().unwrap()).await;
        driven += 1;
    }
    assert_eq!(driven, 2);
}

/// `ARCHITECTURE.md` §10.2: the parent's boundary pins a sub-flow as it pins a command, so nothing of the
/// parent starts when the sub-flow was approved again since the parent pinned it, is disabled by
/// the person or by its file, or has a composition error.
#[tokio::test]
async fn the_parents_boundary_refuses_a_sub_flow_whose_pin_or_definition_does_not_hold() {
    let temp = Temp::new();
    let mut store = temp.open_store();
    temp.register_root(&mut store);
    let say_pin = approve(&temp, &mut store, "say", &say("1401"), None);
    let say_step = command_step("say", "1401", "{input: word}");
    let disabled_by_file = |bytes: Vec<u8>| {
        String::from_utf8(bytes)
            .unwrap()
            .replace("risk: low\n", "risk: low\nenabled: false\n")
            .into_bytes()
    };
    // Each case: its name, the sub-flow's file, and the refusal of the parent's run.
    let cases: [(&str, Vec<u8>, Value); 4] = [
        (
            "approved-again",
            flow(
                &flow_id(11),
                "sub-again",
                OUTLASTING_SECONDS,
                &format!("steps:\n{say_step}"),
            ),
            json!({"code": "not_approved", "reason": "child_changed"}),
        ),
        (
            "disabled",
            flow(
                &flow_id(12),
                "sub-disabled",
                OUTLASTING_SECONDS,
                &format!("steps:\n{say_step}"),
            ),
            json!({"code": "command_disabled", "by": "person"}),
        ),
        (
            "disabled-by-file",
            disabled_by_file(flow(
                &flow_id(13),
                "sub-off",
                OUTLASTING_SECONDS,
                &format!("steps:\n{say_step}"),
            )),
            json!({"code": "command_disabled", "by": "file"}),
        ),
        (
            "composition-error",
            flow(
                &flow_id(14),
                "sub-broken",
                OUTLASTING_SECONDS,
                &format!("steps:\n{}", command_step("say", "1499", "{input: word}")),
            ),
            json!({"code": "command_invalid"}),
        ),
    ];
    let sub_admission = || {
        Some((
            vec![say_pin.clone()],
            vec![grant("say", &say_pin.command_id)],
        ))
    };
    for (index, (name, sub_bytes, _)) in cases.iter().enumerate() {
        let sub_id = flow_id(11 + index as u16);
        let sub_pin = approve(&temp, &mut store, name, sub_bytes, sub_admission());
        approve(
            &temp,
            &mut store,
            &format!("top-{name}"),
            &flow(
                &flow_id(21 + index as u16),
                &format!("top-{name}"),
                OUTLASTING_SECONDS,
                &format!("steps:\n{}", flow_step("inner", &sub_id, "{input: word}")),
            ),
            Some((vec![sub_pin], vec![grant("inner", &sub_id)])),
        );
        match *name {
            "approved-again" => {
                approve(&temp, &mut store, name, sub_bytes, sub_admission());
            }
            "disabled" => {
                store
                    .append(
                        Payload::CommandDisable(CommandDisable {
                            command_id: sub_id.clone(),
                            disabled: true,
                        }),
                        NOW_MS,
                    )
                    .unwrap();
            }
            _ => {}
        }
    }
    drop(store);

    let running = start(temp.config()).await.unwrap();
    let mut client = local(&temp, &running).await;
    for (index, (name, _, expected)) in cases.iter().enumerate() {
        let (top, _) = requested(&temp, &running, &flow_id(21 + index as u16), name).await;
        assert_eq!(
            client.wait_for_run(&top).await["state"],
            "rejected",
            "{name}"
        );
        let refusal = rejection(&temp, &top);
        assert_eq!(refusal["code"], expected["code"], "{name}: {refusal}");
        for detail in ["reason", "by"] {
            if !expected[detail].is_null() {
                assert_eq!(
                    refusal["details"][detail], expected[detail],
                    "{name}: {refusal}"
                );
            }
        }
        assert!(step_runs(&temp, &top).is_empty(), "{name}");
    }
    running.stop().await;
}

/// A sub-flow's run waits at its boundary behind a run of the sub-flow outside its parent, as a
/// step run waits behind a run of its command, and dispatches once that run ends.
#[tokio::test]
async fn a_sub_flow_waits_behind_its_run_outside_the_parent() {
    let temp = Temp::new();
    let mut store = temp.open_store();
    temp.register_root(&mut store);
    let held_pin = approve(
        &temp,
        &mut store,
        "held",
        &held(&temp, "1501", "held", "go"),
        None,
    );
    top_over_sub(
        &temp,
        &mut store,
        &format!("steps:\n{}", command_step("wait", "1501", "{input: word}")),
        &[("wait", held_pin)],
        &[],
        OUTLASTING_SECONDS,
    );
    drop(store);

    let running = start(temp.config()).await.unwrap();
    let mut client = local(&temp, &running).await;
    let (outside, top, sub) = queued_behind_outside(&temp, &running).await;
    assert_eq!(run_state(&temp, &outside), "running");
    assert!(!past_boundary(&temp, &sub));
    assert!(step_runs(&temp, &sub).is_empty());

    release(&temp, "go");
    assert_eq!(client.wait_for_run(&outside).await["state"], "succeeded");
    assert_eq!(client.wait_for_run(&top).await["state"], "succeeded");
    assert_eq!(run_state(&temp, &sub), "succeeded");
    running.stop().await;
}

/// `ARCHITECTURE.md` §10.2: a sub-flow's run waiting at its boundary when its parent stops is cancelled
/// there by the flow-run caller gate, with `stopped_by` `flow_stopped`, and never starts.
#[tokio::test]
async fn a_sub_flow_waiting_at_its_boundary_is_cancelled_when_its_parent_stops() {
    let temp = Temp::new();
    let mut store = temp.open_store();
    temp.register_root(&mut store);
    let held_pin = approve(
        &temp,
        &mut store,
        "held",
        &held(&temp, "1601", "held", "go"),
        None,
    );
    let after_bytes = say("1602");
    let after_pin = approve(&temp, &mut store, "after", &after_bytes, None);
    top_over_sub(
        &temp,
        &mut store,
        &format!("steps:\n{}", command_step("wait", "1601", "{input: word}")),
        &[("wait", held_pin)],
        &[(
            "after",
            after_pin,
            command_step("after", "1602", "{input: word}"),
        )],
        OUTLASTING_SECONDS,
    );
    drop(store);

    let running = start(temp.config()).await.unwrap();
    let mut client = local(&temp, &running).await;
    let (outside, top, sub) = queued_behind_outside(&temp, &running).await;
    // A new generation of a child only the parent pins stops the parent.
    {
        let mut store = temp.open_store();
        approve(&temp, &mut store, "after", &after_bytes, None);
    }
    release(&temp, "go");

    let ended = client.wait_for_run(&top).await;
    assert_eq!(ended["state"], "cancelled");
    assert_eq!(ended["flow"]["stop"]["cause"], "new_generation");
    assert_eq!(run_state(&temp, &sub), "cancelled");
    assert_eq!(stopped_by(&temp, &sub).as_deref(), Some("flow_stopped"));
    assert!(!past_boundary(&temp, &sub));
    assert_eq!(client.wait_for_run(&outside).await["state"], "succeeded");
    running.stop().await;
}

/// `ARCHITECTURE.md` §10.2: a sub-flow's own pins are checked again at its `flow.dispatch`, so a child
/// only the sub-flow pins, approved again while its run waited at its boundary, refuses it with
/// `child_changed` and fails the parent's step, though nothing stopped the parent.
#[tokio::test]
async fn a_sub_flow_whose_own_pin_changed_while_it_waited_is_refused_at_its_boundary() {
    let temp = Temp::new();
    let mut store = temp.open_store();
    temp.register_root(&mut store);
    let held_bytes = held(&temp, "1701", "held", "go");
    let held_pin = approve(&temp, &mut store, "held", &held_bytes, None);
    top_over_sub(
        &temp,
        &mut store,
        &format!("steps:\n{}", command_step("wait", "1701", "{input: word}")),
        &[("wait", held_pin)],
        &[],
        OUTLASTING_SECONDS,
    );
    drop(store);

    let running = start(temp.config()).await.unwrap();
    let mut client = local(&temp, &running).await;
    let (outside, top, sub) = queued_behind_outside(&temp, &running).await;
    {
        let mut store = temp.open_store();
        approve(&temp, &mut store, "held", &held_bytes, None);
    }
    release(&temp, "go");

    let ended = client.wait_for_run(&top).await;
    assert_eq!(ended["state"], "failed");
    assert_eq!(ended["flow"]["stop"], Value::Null);
    assert_eq!(run_state(&temp, &sub), "rejected");
    let refusal = rejection(&temp, &sub);
    assert_eq!(refusal["code"], "not_approved", "{refusal}");
    assert_eq!(refusal["details"]["reason"], "child_changed");
    assert_eq!(stopped_by(&temp, &sub), None);
    client.wait_for_run(&outside).await;
    running.stop().await;
}

/// A sub-flow's run confirmed into a queue that filled while it waited for the person is
/// refused at its boundary with `queue_full`, and its step fails. The queue's one place is taken
/// by another flow's sub-flow run waiting behind a run of its sub-flow outside it, which waits
/// before it meets the queue check, so only the confirmed run can be the one refused, whenever
/// the confirmation lands among the coordinators' moves.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_sub_flow_confirmed_into_a_full_queue_is_refused_at_its_boundary() {
    let temp = Temp::new();
    let mut store = temp.open_store();
    temp.register_root(&mut store);
    top_asking_for_sub(&temp, &mut store, "1801", "1802");
    let held_pin = approve(
        &temp,
        &mut store,
        "held",
        &held(&temp, "1803", "held", "go"),
        None,
    );
    let other_sub = flow_id(32);
    let other_sub_pin = approve(
        &temp,
        &mut store,
        "other-sub",
        &flow(
            &other_sub,
            "other-sub",
            OUTLASTING_SECONDS,
            &format!("steps:\n{}", command_step("wait", "1803", "{input: word}")),
        ),
        Some((
            vec![held_pin.clone()],
            vec![grant("wait", &held_pin.command_id)],
        )),
    );
    let other = flow_id(31);
    approve(
        &temp,
        &mut store,
        "other",
        &flow(
            &other,
            "other",
            OUTLASTING_SECONDS,
            &format!("steps:\n{}", flow_step("nest", &other_sub, "{input: word}")),
        ),
        Some((vec![other_sub_pin], vec![grant("nest", &other_sub)])),
    );
    drop(store);

    let mut config = temp.config();
    config.limits = overcoil_runtime::gates::Limits {
        queued: 1,
        ..overcoil_runtime::gates::Limits::default()
    };
    let running = start(config).await.unwrap();
    let mut client = local(&temp, &running).await;
    let top = request(&temp, &running).await;
    let sub = step_run_in(&temp, &top, "inner", "awaiting_confirmation").await;
    // While it waits, the other flow's sub-flow run fills the queue, waiting behind the run of
    // its sub-flow outside it.
    let outside = request_as(&temp, &running, &other_sub, "other-sub-1").await;
    step_run_in(&temp, &outside, "wait", "running").await;
    let other_run = request_as(&temp, &running, &other, "other-1").await;
    let waiting = step_run_in(&temp, &other_run, "nest", "queued").await;

    confirm(&mut app(&running).await, &sub).await;
    assert_eq!(client.wait_for_run(&top).await["state"], "failed");
    assert_eq!(run_state(&temp, &sub), "rejected");
    assert_eq!(rejection(&temp, &sub)["code"], "queue_full");
    assert!(!past_boundary(&temp, &sub));
    assert_eq!(run_state(&temp, &waiting), "queued");
    release(&temp, "go");
    assert_eq!(client.wait_for_run(&outside).await["state"], "succeeded");
    assert_eq!(client.wait_for_run(&other_run).await["state"], "succeeded");
    running.stop().await;
}

/// A sub-flow's run waiting for the person fails its parent's step when the person declines it
/// or its confirmation expires, and is cancelled with `stopped_by` `flow_stopped` when its parent
/// stops meanwhile.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_waiting_sub_flow_fails_when_declined_or_expired_and_ends_when_its_parent_stops() {
    let temp = Temp::new();
    let mut store = temp.open_store();
    temp.register_root(&mut store);
    top_asking_for_sub(&temp, &mut store, "1901", "1902");
    drop(store);

    let clock = Arc::new(FakeClock(AtomicI64::new(NOW_MS)));
    let running = start(temp.config_with(FakeVerifier::accepting(), clock.clone()))
        .await
        .unwrap();
    let mut client = local(&temp, &running).await;
    let mut app = app(&running).await;

    // Declined: the sub-flow's run is refused, its step fails, and the parent with it.
    let declined = request_as(&temp, &running, TOP, "top-1").await;
    let sub = step_run_in(&temp, &declined, "inner", "awaiting_confirmation").await;
    assert_eq!(answer(&mut app, &sub, "decline").await["state"], "rejected");
    assert_eq!(client.wait_for_run(&declined).await["state"], "failed");
    assert_eq!(rejection(&temp, &sub)["code"], "confirmation_declined");
    assert!(!past_boundary(&temp, &sub));

    // Expired: past its lifetime the confirmation ends, and the step fails.
    let expired = request_as(&temp, &running, TOP, "top-2").await;
    let sub = step_run_in(&temp, &expired, "inner", "awaiting_confirmation").await;
    clock.0.fetch_add(
        overcoil_runtime::CONFIRMATION_LIFETIME_MS + 1,
        Ordering::SeqCst,
    );
    assert!(pending(&mut app).await.is_empty());
    assert_eq!(client.wait_for_run(&expired).await["state"], "failed");
    assert_eq!(rejection(&temp, &sub)["code"], "confirmation_expired");

    // Stopped: a disable of a child only the parent pins stops it, and the waiting sub-flow's run
    // is cancelled before its boundary with the stop recorded.
    let stopped = request_as(&temp, &running, TOP, "top-3").await;
    let sub = step_run_in(&temp, &stopped, "inner", "awaiting_confirmation").await;
    let disabled = app
        .call(
            "decision.disable_command",
            json!({"command_id": child_id("1902"), "disabled": true, "presence": null}),
            None,
        )
        .await;
    assert!(disabled.ok, "{:?}", disabled.error);
    assert!(pending(&mut app).await.is_empty());
    assert_eq!(client.wait_for_run(&stopped).await["state"], "cancelled");
    assert_eq!(run_state(&temp, &sub), "cancelled");
    assert_eq!(stopped_by(&temp, &sub).as_deref(), Some("flow_stopped"));
    running.stop().await;
}

/// `decision.skip_cleanup` reaches the clean-up steps of a sub-flow two levels below the flow it
/// names, so that sub-flow ends without them.
#[tokio::test]
async fn skipping_clean_up_steps_reaches_a_sub_flow_two_levels_down() {
    let temp = Temp::new();
    let mut store = temp.open_store();
    temp.register_root(&mut store);
    let held_pin = approve(
        &temp,
        &mut store,
        "held",
        &held(&temp, "2001", "held", "go"),
        None,
    );
    let say_pin = approve(&temp, &mut store, "say", &say("2002"), None);
    let deeper_pin = approve(
        &temp,
        &mut store,
        "deeper",
        &flow(
            DEEPER,
            "deeper",
            OUTLASTING_SECONDS,
            &format!(
                "steps:\n{}{}    always: true\n",
                command_step("wait", "2001", "{input: word}"),
                command_step("tidy", "2002", "{input: word}"),
            ),
        ),
        Some((
            vec![held_pin.clone(), say_pin.clone()],
            vec![
                grant("wait", &held_pin.command_id),
                grant("tidy", &say_pin.command_id),
            ],
        )),
    );
    top_over_sub(
        &temp,
        &mut store,
        &format!("steps:\n{}", flow_step("nested", DEEPER, "{input: word}")),
        &[("nested", deeper_pin)],
        &[],
        OUTLASTING_SECONDS,
    );
    drop(store);

    let running = start(temp.config()).await.unwrap();
    let mut client = local(&temp, &running).await;
    let top = request(&temp, &running).await;
    let sub = sub_flow_run(&temp, &top, "inner").await;
    let deeper = sub_flow_run(&temp, &sub, "nested").await;
    step_run_in(&temp, &deeper, "wait", "running").await;
    let skipped = app(&running)
        .await
        .call("decision.skip_cleanup", json!({"run_id": top}), None)
        .await;
    assert!(skipped.ok, "{:?}", skipped.error);

    assert_eq!(client.wait_for_run(&top).await["state"], "cancelled");
    assert_eq!(run_state(&temp, &deeper), "cancelled");
    assert_eq!(
        settled(&temp, &deeper)
            .into_iter()
            .find(|(step, _, _)| step == "tidy"),
        Some((
            "tidy".to_owned(),
            "skipped".to_owned(),
            Some("person_skipped".to_owned())
        ))
    );
    assert!(
        step_runs(&temp, &deeper)
            .iter()
            .all(|(step, _, _)| step != "tidy")
    );
    running.stop().await;
}

/// `run.cancel` naming a `flow` step cancels the sub-flow's run and, through it, the sub-flow's
/// step run in flight, and lists in `step_runs` only the run of the named instance.
#[tokio::test]
async fn cancelling_a_flow_step_lists_only_the_sub_flows_run() {
    let temp = Temp::new();
    let mut store = temp.open_store();
    temp.register_root(&mut store);
    let held_pin = approve(
        &temp,
        &mut store,
        "held",
        &held(&temp, "2101", "held", "go"),
        None,
    );
    top_over_sub(
        &temp,
        &mut store,
        &format!("steps:\n{}", command_step("wait", "2101", "{input: word}")),
        &[("wait", held_pin)],
        &[],
        OUTLASTING_SECONDS,
    );
    drop(store);

    let running = start(temp.config()).await.unwrap();
    let mut client = local(&temp, &running).await;
    let top = request(&temp, &running).await;
    let sub = sub_flow_run(&temp, &top, "inner").await;
    let wait = step_run_in(&temp, &sub, "wait", "running").await;
    let cancelled = client
        .call("run.cancel", json!({"run_id": top, "step": "inner"}), None)
        .await;
    assert!(cancelled.ok, "{:?}", cancelled.error);
    let cancelled = cancelled.result.unwrap();
    assert_eq!(cancelled["cancel"], "requested");
    let listed: Vec<&str> = cancelled["step_runs"]
        .as_array()
        .unwrap()
        .iter()
        .map(|run| run["run_id"].as_str().unwrap())
        .collect();
    assert_eq!(listed, [sub.as_str()]);

    assert_eq!(client.wait_for_run(&top).await["state"], "failed");
    assert_eq!(run_state(&temp, &sub), "cancelled");
    assert_eq!(run_state(&temp, &wait), "cancelled");
    running.stop().await;
}

/// `spec/protocol/operations.md`, a flow's first stop: the parent's deadline is the sub-flow's
/// own stop even when the sub-flow is read after the deadline passed and before the parent's
/// stop commits. The wall clock set back between the parent's request and the sub-flow's claim
/// has the coordinator read the sub-flow first; its next step's run waits at its boundary when
/// the deadline passes. The parent's deadline commits first, so the sub-flow and its parent end
/// `timed_out`, each reporting its deadline stop.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_parents_deadline_read_before_its_commit_is_the_sub_flows_own_stop() {
    let temp = Temp::new();
    let mut store = temp.open_store();
    temp.register_root(&mut store);
    let held_pin = approve(
        &temp,
        &mut store,
        "held",
        &held(&temp, "2201", "held", "go"),
        None,
    );
    let sub_pin = approve(
        &temp,
        &mut store,
        "sub",
        &flow(
            SUB,
            "sub",
            60,
            &format!("steps:\n{}", command_step("next", "2201", "{input: word}")),
        ),
        Some((
            vec![held_pin.clone()],
            vec![grant("next", &held_pin.command_id)],
        )),
    );
    // The parent asks first, so the wall clock is set back while nothing of it runs.
    approve_under(
        &temp,
        &mut store,
        "top",
        &flow(
            TOP,
            "top",
            5,
            &format!("steps:\n{}", flow_step("inner", SUB, "{input: word}")),
        ),
        Policy::Confirm,
        Some((vec![sub_pin], vec![grant("inner", SUB)])),
    );
    drop(store);

    let clock = Arc::new(SplitClock::at(NOW_MS + 10_000, NOW_MS));
    let running = start(temp.config_with(FakeVerifier::accepting(), clock.clone()))
        .await
        .unwrap();
    let mut client = local(&temp, &running).await;
    // A run of the sub-flow's child outside the flows, which its step's run waits behind.
    let (top, state) = requested(&temp, &running, TOP, "top-1").await;
    assert_eq!(state, "awaiting_confirmation");
    clock.wall.store(NOW_MS, Ordering::SeqCst);
    let outside = request_command(&mut client, "held", "held-1").await;
    confirm(&mut app(&running).await, &top).await;
    let sub = sub_flow_run(&temp, &top, "inner").await;
    let next = step_run_in(&temp, &sub, "next", "queued").await;
    clock.advance(6_000);
    // The outside run ends, and the coordinator reads the flows again.
    release(&temp, "go");

    let ended = client.wait_for_run(&top).await;
    assert_eq!(ended["state"], "timed_out");
    assert_eq!(ended["flow"]["stop"]["cause"], "deadline");
    assert_eq!(run_state(&temp, &sub), "timed_out");
    assert_eq!(
        status(&mut client, &sub).await["flow"]["stop"],
        json!({"cause": "deadline", "at": to_time(NOW_MS + 6_000), "command_id": null})
    );
    assert_eq!(run_state(&temp, &next), "cancelled");
    assert_eq!(stopped_by(&temp, &next).as_deref(), Some("flow_deadline"));
    assert_eq!(client.wait_for_run(&outside).await["state"], "succeeded");
    running.stop().await;
}

/// A sub-flow a clean-up step names runs every step of its own after its parent's requester was
/// withdrawn, as the clean-up step does: the withdrawn requester is no stop of that sub-flow
/// (`spec/policy/flows.md`, the flow-run caller), while the parent ends `cancelled` reporting it.
#[tokio::test]
async fn a_clean_up_sub_flow_runs_after_its_parents_requester_was_withdrawn() {
    let temp = Temp::new();
    let mut store = temp.open_store();
    temp.register_root(&mut store);
    let held_pin = approve(
        &temp,
        &mut store,
        "held",
        &held(&temp, "2301", "held", "go"),
        None,
    );
    let say_pin = approve(&temp, &mut store, "say", &say("2302"), None);
    let later_pin = approve(&temp, &mut store, "later", &say("2303"), None);
    let sub_pin = approve(
        &temp,
        &mut store,
        "sub",
        &flow(
            SUB,
            "sub",
            OUTLASTING_SECONDS,
            &format!("steps:\n{}", command_step("say", "2302", "{input: word}")),
        ),
        Some((
            vec![say_pin.clone()],
            vec![grant("say", &say_pin.command_id)],
        )),
    );
    approve(
        &temp,
        &mut store,
        "top",
        &flow(
            TOP,
            "top",
            OUTLASTING_SECONDS,
            &format!(
                "steps:\n{}{}{}    always: true\n",
                command_step("wait", "2301", "{input: word}"),
                command_step("later", "2303", "{input: word}"),
                flow_step("tidy", SUB, "{input: word}"),
            ),
        ),
        Some((
            vec![held_pin.clone(), later_pin.clone(), sub_pin],
            vec![
                grant("wait", &held_pin.command_id),
                grant("later", &later_pin.command_id),
                grant("tidy", SUB),
            ],
        )),
    );
    drop(store);

    let running = start(temp.config()).await.unwrap();
    let top = request(&temp, &running).await;
    step_run_in(&temp, &top, "wait", "running").await;
    {
        let mut store = temp.open_store();
        store
            .append(
                Payload::Revocation(Revocation {
                    capability: None,
                    command_id: None,
                    generation: None,
                    principal_id: Some(temp.credential().principal_id),
                    root_id: None,
                    running_flows: None,
                    schedule_id: None,
                    subject: RevocationSubject::ClientEnrollment,
                }),
                NOW_MS,
            )
            .unwrap();
    }
    release(&temp, "go");

    assert_eq!(ended_state(&temp, &top).await, "cancelled");
    assert_eq!(
        settled(&temp, &top)
            .into_iter()
            .find(|(step, _, _)| step == "later"),
        Some((
            "later".to_owned(),
            "skipped".to_owned(),
            Some("flow_stopped".to_owned())
        ))
    );
    assert_eq!(
        flow_result(&temp, &top)["steps"]["tidy"]["run_state"],
        "succeeded"
    );
    let sub = step_runs(&temp, &top)
        .into_iter()
        .find(|(step, _, _)| step == "tidy")
        .map(|(_, run_id, _)| run_id)
        .unwrap();
    assert_eq!(
        step_runs(&temp, &sub)
            .into_iter()
            .map(|(step, _, state)| (step, state))
            .collect::<Vec<_>>(),
        [("say".to_owned(), "succeeded".to_owned())]
    );
    running.stop().await;
}

/// What a sub-flow's steps add with a clock the test moves: polls, retries, waiting steps and
/// offers. Time passes on a `FakeClock` and the test sees a park commit through the deadline the
/// scheduler arms its `GateWaiter` with, since a park is the next flow wake.
#[cfg(test)]
mod parks {
    use super::*;
    use overcoil_runtime::clock::Waiter;

    /// A version 2 work command declaring `word` and the output `done`: each run counts itself
    /// in a file of its own and reports `done` from run `done_at` on.
    pub fn polled(temp: &Temp, suffix: &str, done_at: u32) -> Vec<u8> {
        let counter = base(temp).join(format!("count-{suffix}"));
        work(
            suffix,
            &format!("watch-{suffix}"),
            "outputs:\n  type: object\n  required: [done]\n  properties:\n    done: {type: boolean}\n",
            &format!(
                "n=$(cat '{counter}' 2>/dev/null || echo 0); n=$((n+1)); echo $n > '{counter}'; \
                 if [ $n -ge {done_at} ]; then d=true; else d=false; fi; \
                 printf '{{\"overcoil_result\": 3, \"status\": \"complete\", \"outputs\": {{\"done\": %s}}}}' $d > \"$OC_RESULT\"",
                counter = counter.display(),
            ),
        )
    }

    /// A version 1 command that counts its runs in a file of its own and fails its first.
    pub fn flaky(temp: &Temp, suffix: &str) -> Vec<u8> {
        let counter = base(temp).join(format!("count-{suffix}"));
        let script = format!(
            "n=$(cat '{counter}' 2>/dev/null || echo 0); n=$((n+1)); echo $n > '{counter}'; \
             [ $n -gt 1 ]",
            counter = counter.display(),
        );
        variant(
            suffix,
            &format!("flaky-{suffix}"),
            &serde_json::to_string(&json!(["/bin/sh", "-c", script])).unwrap(),
        )
    }

    /// A step polling the child `suffix` every 10 s, for at most 600 s, until `done`.
    pub fn poll_step(name: &str, suffix: &str) -> String {
        format!(
            "{}    poll: {{every_seconds: 10, max_seconds: 600, until: {{check: equals, path: \
             /done, value: true}}}}\n",
            command_step(name, suffix, "{input: word}")
        )
    }

    /// A step running the child `suffix` alongside the steps before it, with `rest` after it.
    pub fn beside(name: &str, suffix: &str, rest: &str) -> String {
        format!(
            "{}    needs: []\n{rest}",
            command_step(name, suffix, "{input: word}")
        )
    }

    pub const WAITS: &str = "    person: wait\n    wait_seconds: 3600\n";
    pub const RETRIES: &str = "    retry: {attempts: 1, states: [failed], delay_seconds: 10}\n";

    /// A runtime on `clock` with `waiter`, posting through `notifier`.
    pub async fn on_clock(
        temp: &Temp,
        clock: &Arc<FakeClock>,
        waiter: &Arc<GateWaiter>,
        notifier: Option<Arc<RecordingNotifier>>,
    ) -> Running {
        let mut config = temp.config_with(FakeVerifier::accepting(), clock.clone());
        config.waiter = waiter.clone();
        if let Some(notifier) = notifier {
            config.notifier = notifier;
        }
        start(config).await.unwrap()
    }

    pub fn clock() -> Arc<FakeClock> {
        Arc::new(FakeClock(AtomicI64::new(NOW_MS)))
    }

    /// Moves the clock on by `ms` and wakes the scheduler, which evaluates the flows again.
    pub fn advance(clock: &FakeClock, waiter: &GateWaiter, ms: i64) {
        clock.0.fetch_add(ms, Ordering::SeqCst);
        waiter.nudge();
    }

    /// Each step of the flow's run with its lane and what it is parked on, by step.
    pub fn parks(temp: &Temp, flow_run_id: &str) -> Vec<(String, String, Option<String>)> {
        let db = db(temp);
        let mut statement = db
            .prepare(
                "SELECT step, lane, parked_on FROM flow_steps WHERE flow_run_id = ?1 ORDER BY step",
            )
            .unwrap();
        statement
            .query_map([flow_run_id], |row| {
                Ok((row.get(0)?, row.get(1)?, row.get(2)?))
            })
            .unwrap()
            .collect::<Result<_, _>>()
            .unwrap()
    }

    /// A step parked on `on`, as [`parks`] reads it.
    pub fn parked(step: &str, on: &str) -> (String, String, Option<String>) {
        (step.to_owned(), "parked".to_owned(), Some(on.to_owned()))
    }

    /// Waits until the flow's run has exactly `expected` among its steps' rows.
    pub async fn parked_as(
        temp: &Temp,
        flow_run_id: &str,
        expected: &[(String, String, Option<String>)],
    ) {
        tokio::time::timeout(BOUND, async {
            while !expected
                .iter()
                .all(|park| parks(temp, flow_run_id).contains(park))
            {
                tokio::time::sleep(Duration::from_millis(25)).await;
            }
        })
        .await
        .unwrap_or_else(|_| panic!("{flow_run_id} never parked as {expected:?}"));
    }

    /// The runs of a poll's attempts: each attempt with whether its `until` held.
    pub fn attempts(temp: &Temp, run_id: &str) -> Vec<(u32, Option<bool>)> {
        let db = db(temp);
        let mut statement = db
            .prepare(
                "SELECT attempt, until_held FROM poll_attempts WHERE run_id = ?1
                 ORDER BY attempt, claim",
            )
            .unwrap();
        statement
            .query_map([run_id], |row| Ok((row.get(0)?, row.get(1)?)))
            .unwrap()
            .collect::<Result<_, _>>()
            .unwrap()
    }

    /// The person's answer to the waiting step `step` of the flow's run `run_id`.
    pub async fn answer_wait(app: &mut Client, run_id: &str, step: &str, answer: &str) -> Value {
        let answered = app
            .call(
                "decision.answer_wait",
                json!({"run_id": run_id, "step": step, "item": null, "answer": answer}),
                None,
            )
            .await;
        assert!(answered.ok, "{:?}", answered.error);
        Value::Object(answered.result.unwrap())
    }

    /// What `offer.list` lists: each item's kind with the flow run it waits under.
    pub async fn listed(client: &mut Client) -> Vec<(String, String)> {
        let listed = client.call("offer.list", json!({}), None).await;
        assert!(listed.ok, "{:?}", listed.error);
        listed.result.unwrap()["items"]
            .as_array()
            .unwrap()
            .iter()
            .map(|item| {
                (
                    item["kind"].as_str().unwrap().to_owned(),
                    item["run_id"].as_str().unwrap().to_owned(),
                )
            })
            .collect()
    }

    /// `SUB` retrying the child `0904`, which fails its first run, beside polling the child
    /// `0901` and waiting on the person before the child `0902`, under `TOP`, whose deadline is
    /// `timeout_seconds` away and whose step `flaky` retries the child `0903`, which fails its
    /// first run too. Each retried step is written first, so that it runs first within the one
    /// step run its flow keeps live.
    pub fn top_parking_over_sub(temp: &Temp, store: &mut Store, timeout_seconds: u32) {
        let watch = approve(temp, store, "watch", &polled(temp, "0901", 2), None);
        let deploy = approve(temp, store, "deploy", &say("0902"), None);
        let flaky_pin = approve(temp, store, "flaky", &flaky(temp, "0903"), None);
        let again = approve(temp, store, "again", &flaky(temp, "0904"), None);
        let sub_pin = approve(
            temp,
            store,
            "sub",
            &flow(
                SUB,
                "sub",
                OUTLASTING_SECONDS,
                &format!(
                    "steps:\n{}{}    needs: []\n{}",
                    command_step("again", "0904", "{input: word}") + RETRIES,
                    poll_step("watch", "0901"),
                    beside("deploy", "0902", WAITS),
                ),
            ),
            Some((
                vec![watch.clone(), deploy, again.clone()],
                vec![
                    grant("watch", &watch.command_id),
                    grant("again", &again.command_id),
                ],
            )),
        );
        approve(
            temp,
            store,
            "top",
            &flow(
                TOP,
                "top",
                timeout_seconds,
                &format!(
                    "steps:\n{}{}    needs: []\n",
                    command_step("flaky", "0903", "{input: word}") + RETRIES,
                    flow_step("inner", SUB, "{input: word}"),
                ),
            ),
            Some((
                vec![sub_pin, flaky_pin.clone()],
                vec![grant("inner", SUB), grant("flaky", &flaky_pin.command_id)],
            )),
        );
    }
}

use parks::*;

/// `ARCHITECTURE.md` §10.2 and `spec/policy/dispatch.md`, recovery: a flow parked at every level when
/// the runtime stops resumes at every level after the restart. The parent is parked on its
/// retry's delay and its sub-flow on its own retry's delay, on a poll between its attempts and on
/// a waiting step; the new runtime keeps all four parks, the sub-flow's run and its parent
/// `running`, and when the parks end the poll's next attempt runs under its one run and the
/// sub-flow's retry as a run of its own, while the waiting step stays parked until the person
/// skips it, naming the sub-flow's run; the parent's retry then runs as a run of its own, once
/// the sub-flow's run no longer takes the one step run the parent keeps live.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_sub_flows_parks_resume_after_a_restart_at_every_level() {
    let temp = Temp::new();
    let mut store = temp.open_store();
    temp.register_root(&mut store);
    top_parking_over_sub(&temp, &mut store, OUTLASTING_SECONDS);
    drop(store);

    let (clock, waiter) = (clock(), GateWaiter::new());
    let running = on_clock(&temp, &clock, &waiter, None).await;
    let top = request(&temp, &running).await;
    let sub = sub_flow_run(&temp, &top, "inner").await;
    let sub_parks = [
        parked("again", "next_attempt"),
        parked("deploy", "person"),
        parked("watch", "next_attempt"),
    ];
    parked_as(&temp, &sub, &sub_parks).await;
    parked_as(&temp, &top, &[parked("flaky", "next_attempt")]).await;
    running.stop().await;

    // The same clock as before the stop, so the parks end as far off as they did.
    let (clock, waiter) = (parks::clock(), GateWaiter::new());
    let running = on_clock(&temp, &clock, &waiter, None).await;
    assert_eq!(run_state(&temp, &top), "running");
    assert_eq!(run_state(&temp, &sub), "running");
    assert_eq!(
        parks(&temp, &sub),
        sub_parks,
        "the restart kept the sub-flow's parks"
    );
    assert!(
        parks(&temp, &top).contains(&parked("flaky", "next_attempt")),
        "the restart kept the parent's park"
    );
    let poll = step_runs(&temp, &sub)
        .into_iter()
        .find(|(step, _, _)| step == "watch")
        .map(|(_, run_id, _)| run_id)
        .unwrap();
    assert_eq!(run_state(&temp, &poll), "running");

    waiter.armed_at(NOW_MS + 10_000).await;
    advance(&clock, &waiter, 10_000);
    assert_eq!(ended_state(&temp, &poll).await, "succeeded");
    assert_eq!(attempts(&temp, &poll), [(1, Some(false)), (2, Some(true))]);
    step_run_in(&temp, &sub, "again", "succeeded").await;
    assert_eq!(
        step_runs(&temp, &sub)
            .into_iter()
            .filter(|(step, _, _)| step == "again")
            .map(|(_, _, state)| state)
            .collect::<Vec<_>>(),
        ["failed", "succeeded"],
        "the sub-flow's retry ran once its park ended"
    );
    assert_eq!(run_state(&temp, &sub), "running");
    assert!(
        parks(&temp, &sub).contains(&sub_parks[1]),
        "the person's park stays"
    );

    let mut app = app(&running).await;
    answer_wait(&mut app, &sub, "deploy", "skip").await;
    let mut client = local(&temp, &running).await;
    assert_eq!(client.wait_for_run(&top).await["state"], "succeeded");
    assert_eq!(run_state(&temp, &sub), "succeeded");
    assert_eq!(
        step_runs(&temp, &top)
            .into_iter()
            .filter(|(step, _, _)| step == "flaky")
            .map(|(_, _, state)| state)
            .collect::<Vec<_>>(),
        ["failed", "succeeded"]
    );
    assert!(
        settled(&temp, &sub).contains(&(
            "deploy".to_owned(),
            "skipped".to_owned(),
            Some("person_skipped".to_owned())
        )),
        "{:?}",
        settled(&temp, &sub)
    );
    running.stop().await;
}

/// The parent's cancellation and deadline are a sub-flow's own stops, and reach it parked: a
/// sub-flow parked on a retry's delay, on a poll between its attempts and on a waiting step ends
/// as its parent does, its poll's run ending with the parent's stop and no attempt after it, its
/// retried step with no run after its first, and its waiting step settled without a run. Past the
/// parent's deadline and the parks' ends at once, the deadline is read first.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_parents_stop_reaches_its_parked_sub_flow() {
    for (stop, ended, by) in [
        ("cancel", "cancelled", "cancellation"),
        ("deadline", "timed_out", "flow_deadline"),
    ] {
        let temp = Temp::new();
        let mut store = temp.open_store();
        temp.register_root(&mut store);
        top_parking_over_sub(&temp, &mut store, 30);
        drop(store);

        let (clock, waiter) = (clock(), GateWaiter::new());
        let running = on_clock(&temp, &clock, &waiter, None).await;
        let mut client = local(&temp, &running).await;
        let top = request(&temp, &running).await;
        let sub = sub_flow_run(&temp, &top, "inner").await;
        parked_as(
            &temp,
            &sub,
            &[
                parked("again", "next_attempt"),
                parked("deploy", "person"),
                parked("watch", "next_attempt"),
            ],
        )
        .await;
        let poll = step_runs(&temp, &sub)
            .into_iter()
            .find(|(step, _, _)| step == "watch")
            .map(|(_, run_id, _)| run_id)
            .unwrap();
        if stop == "cancel" {
            let cancelled = client
                .call("run.cancel", json!({"run_id": top}), None)
                .await;
            assert!(cancelled.ok, "{stop}: {:?}", cancelled.error);
        } else {
            advance(&clock, &waiter, 31_000);
        }

        assert_eq!(client.wait_for_run(&top).await["state"], ended, "{stop}");
        assert_eq!(run_state(&temp, &sub), ended, "{stop}");
        assert_eq!(run_state(&temp, &poll), ended, "{stop}");
        assert_eq!(stopped_by(&temp, &poll).as_deref(), Some(by), "{stop}");
        assert_eq!(
            attempts(&temp, &poll).len(),
            1,
            "{stop}: no attempt after it"
        );
        assert_eq!(
            step_runs(&temp, &sub)
                .into_iter()
                .filter(|(step, _, _)| step == "again")
                .map(|(_, _, state)| state)
                .collect::<Vec<_>>(),
            ["failed"],
            "{stop}: no retry after it"
        );
        let sub_status = status(&mut client, &sub).await;
        assert_eq!(
            sub_status["flow"]["stop"]["cause"],
            if stop == "cancel" {
                "cancellation"
            } else {
                "deadline"
            },
            "{stop}"
        );
        assert!(
            parks(&temp, &sub)
                .iter()
                .all(|(_, lane, _)| lane == "settled"),
            "{stop}: {:?}",
            parks(&temp, &sub)
        );
        let deploy = flow_result(&temp, &sub)["steps"]["deploy"].clone();
        assert_eq!(deploy["run_state"], Value::Null, "{stop}: {deploy}");
        running.stop().await;
    }
}

/// `spec/policy/flows.md`, waiting steps: a sub-flow's waiting step nobody opens settles skipped
/// with `wait_expired` once its `wait_seconds` pass on the flow's clock, under deadlines further
/// off, and its flows go on to their ends. What waited under the origin's item, the flow run the
/// principal requested, is gone: `offer.list` lists nothing.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_sub_flows_waiting_step_nobody_opens_expires() {
    let temp = Temp::new();
    let mut store = temp.open_store();
    temp.register_root(&mut store);
    let deploy = approve(&temp, &mut store, "deploy", &say("0941"), None);
    let sub_pin = approve(
        &temp,
        &mut store,
        "sub",
        &flow(
            SUB,
            "sub",
            7200,
            &format!(
                "steps:\n{}{WAITS}",
                command_step("deploy", "0941", "{input: word}")
            ),
        ),
        Some((
            vec![deploy.clone()],
            vec![grant("deploy", &deploy.command_id)],
        )),
    );
    approve(
        &temp,
        &mut store,
        "top",
        &flow(
            TOP,
            "top",
            7200,
            &format!("steps:\n{}", flow_step("inner", SUB, "{input: word}")),
        ),
        Some((vec![sub_pin], vec![grant("inner", SUB)])),
    );
    drop(store);

    let notifier = Arc::new(RecordingNotifier::default());
    let (clock, waiter) = (clock(), GateWaiter::new());
    let running = on_clock(&temp, &clock, &waiter, Some(notifier.clone())).await;
    let mut client = local(&temp, &running).await;
    let top = request(&temp, &running).await;
    let sub = sub_flow_run(&temp, &top, "inner").await;
    parked_as(&temp, &sub, &[parked("deploy", "person")]).await;
    notifier.posted_under(&format!("flow.{top}")).await;
    assert_eq!(
        listed(&mut client).await,
        [("waiting_step".to_owned(), sub.clone())]
    );

    advance(&clock, &waiter, 3_600_001);
    assert_eq!(client.wait_for_run(&top).await["state"], "succeeded");
    assert_eq!(run_state(&temp, &sub), "succeeded");
    assert_eq!(
        settled(&temp, &sub),
        [(
            "deploy".to_owned(),
            "skipped".to_owned(),
            Some("wait_expired".to_owned())
        )]
    );
    assert!(step_runs(&temp, &sub).is_empty(), "the step never ran");
    assert_eq!(
        listed(&mut client).await,
        [],
        "nothing waits under the origin's item"
    );
    running.stop().await;
}

/// `spec/design/core-screens.md`, notifications: what waits for the person under a sub-flow, an
/// offer and a waiting step, posts under the item of its origin, the flow run the principal
/// requested, and never under the sub-flow's own run. `offer.list` lists both with the sub-flow's
/// run; the person opens the waiting step naming that run and confirms its run, and takes the
/// offer, which requests its child for the app and names the sub-flow's run as the offer's.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn what_a_sub_flow_leaves_for_the_person_posts_under_its_origins_item() {
    let temp = Temp::new();
    let mut store = temp.open_store();
    temp.register_root(&mut store);
    let remove = approve(&temp, &mut store, "remove", &say("0911"), None);
    let deploy = approve(&temp, &mut store, "deploy", &say("0912"), None);
    top_over_sub(
        &temp,
        &mut store,
        &format!(
            "steps:\n{}    person: offer\n{}",
            command_step("remove", "0911", "{input: word}"),
            beside("deploy", "0912", WAITS),
        ),
        &[("remove", remove), ("deploy", deploy)],
        &[],
        OUTLASTING_SECONDS,
    );
    drop(store);

    let notifier = Arc::new(RecordingNotifier::default());
    let (clock, waiter) = (clock(), GateWaiter::new());
    let running = on_clock(&temp, &clock, &waiter, Some(notifier.clone())).await;
    let mut client = local(&temp, &running).await;
    let mut app = app(&running).await;
    let top = request(&temp, &running).await;
    let sub = sub_flow_run(&temp, &top, "inner").await;
    parked_as(&temp, &sub, &[parked("deploy", "person")]).await;
    let origin = format!("flow.{top}");
    notifier.posted_under(&origin).await;
    let flow_items = || -> Vec<String> {
        notifier
            .posted()
            .into_iter()
            .map(|notice| notice.item)
            .filter(|item| item.starts_with("flow."))
            .collect()
    };
    assert_eq!(flow_items(), std::slice::from_ref(&origin));

    let listed = client.call("offer.list", json!({}), None).await;
    assert!(listed.ok, "{:?}", listed.error);
    let listed = listed.result.unwrap();
    let items = listed["items"].as_array().unwrap();
    assert_eq!(
        items
            .iter()
            .map(|item| (
                item["kind"].as_str().unwrap(),
                item["step"].as_str().unwrap(),
                item["run_id"].as_str().unwrap(),
                item["flow"]["name"].as_str().unwrap()
            ))
            .collect::<Vec<_>>(),
        [
            ("offer", "remove", sub.as_str(), "sub"),
            ("waiting_step", "deploy", sub.as_str(), "sub")
        ],
        "{listed:?}"
    );

    let opened = answer_wait(&mut app, &sub, "deploy", "open").await;
    let step_run = opened["step_run_id"].as_str().unwrap().to_owned();
    assert_eq!(run_state(&temp, &step_run), "awaiting_confirmation");
    let waiting = pending(&mut app).await;
    let listed = waiting.iter().find(|run| run.run_id == step_run).unwrap();
    assert_eq!(
        serde_json::to_value(&listed.requested_by).unwrap()["flow_run_id"],
        json!(sub)
    );
    confirm(&mut app, &step_run).await;
    assert_eq!(client.wait_for_run(&top).await["state"], "succeeded");
    assert_eq!(run_state(&temp, &step_run), "succeeded");

    let offer_id = items[0]["offer_id"].as_str().unwrap();
    let taken = app
        .call(
            "decision.take_offer",
            json!({"offer_id": offer_id, "sensitive_inputs": {}}),
            None,
        )
        .await;
    assert!(taken.ok, "{:?}", taken.error);
    let taken_run = taken.result.unwrap()["run_id"].as_str().unwrap().to_owned();
    let taken = client.wait_for_run(&taken_run).await;
    assert_eq!(taken["state"], "succeeded", "{taken:?}");
    let shown = app
        .call("run.status", json!({"run_id": taken_run}), None)
        .await
        .result
        .unwrap()["run"]
        .clone();
    assert_eq!(shown["requested_by"]["principal_kind"], "app");
    assert_eq!(
        shown["offer"],
        json!({"offer_id": offer_id, "run_id": sub, "step": "remove", "items": []})
    );
    assert_eq!(flow_items(), [origin], "nothing posted under another item");
    running.stop().await;
}

/// `spec/policy/flows.md`, person steps: a `flow` step takes a person in front of its sub-flow
/// as a command step does. A waiting one parks on the person and, opened, requests the
/// sub-flow's run, which waits for its confirmation and then runs under its parent; an offering
/// one offers the sub-flow, and the person's taking it requests the sub-flow as a flow of its
/// own for the app, which runs it to its end.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_flow_step_waits_for_the_person_or_offers_its_sub_flow() {
    let temp = Temp::new();
    let mut store = temp.open_store();
    temp.register_root(&mut store);
    let say_pin = approve(&temp, &mut store, "say", &say("0921"), None);
    let sub_pin = approve(
        &temp,
        &mut store,
        "sub",
        &flow(
            SUB,
            "sub",
            OUTLASTING_SECONDS,
            &format!("steps:\n{}", command_step("say", "0921", "{input: word}")),
        ),
        Some((
            vec![say_pin.clone()],
            vec![grant("say", &say_pin.command_id)],
        )),
    );
    approve(
        &temp,
        &mut store,
        "top",
        &flow(
            TOP,
            "top",
            OUTLASTING_SECONDS,
            &format!(
                "steps:\n{}{WAITS}{}    needs: []\n    person: offer\n",
                flow_step("waits", SUB, "{input: word}"),
                flow_step("offers", SUB, "{input: word}"),
            ),
        ),
        Some((vec![sub_pin], vec![grant("waits", SUB)])),
    );
    drop(store);

    let (clock, waiter) = (clock(), GateWaiter::new());
    let running = on_clock(&temp, &clock, &waiter, None).await;
    let mut client = local(&temp, &running).await;
    let mut app = app(&running).await;
    let top = request(&temp, &running).await;
    parked_as(&temp, &top, &[parked("waits", "person")]).await;
    assert!(step_runs(&temp, &top).is_empty(), "nothing of it ran");

    // The offering step needs nothing, so it runs beside the waiting one, and its offer can
    // land after the park.
    let listed = tokio::time::timeout(BOUND, async {
        loop {
            let listed = client
                .call("offer.list", json!({"run_id": top}), None)
                .await;
            assert!(listed.ok, "{:?}", listed.error);
            let listed = listed.result.unwrap();
            if listed["items"]
                .as_array()
                .is_some_and(|items| items.len() > 1)
            {
                break listed;
            }
            tokio::time::sleep(Duration::from_millis(25)).await;
        }
    })
    .await
    .expect("the offering step never offered");
    let items = listed["items"].as_array().unwrap();
    assert_eq!(items.len(), 2, "{listed:?}");
    let offer = items
        .iter()
        .find(|item| item["kind"] == "offer")
        .unwrap()
        .clone();
    assert_eq!(offer["child"]["id"], SUB);
    assert_eq!(offer["inputs"], json!({"word": "hi"}));

    // Opened, the sub-flow's run waits for its confirmation, however its grant covers it.
    let opened = answer_wait(&mut app, &top, "waits", "open").await;
    let sub = opened["step_run_id"].as_str().unwrap().to_owned();
    assert_eq!(run_state(&temp, &sub), "awaiting_confirmation");
    confirm(&mut app, &sub).await;
    assert_eq!(client.wait_for_run(&top).await["state"], "succeeded");
    assert_eq!(run_state(&temp, &sub), "succeeded");
    let sub_status = status(&mut client, &sub).await;
    assert_eq!(sub_status["requested_by"]["kind"], "flow");
    assert_eq!(sub_status["parent"]["step"], "waits");
    assert_eq!(
        step_runs(&temp, &sub)
            .into_iter()
            .map(|(step, _, state)| (step, state))
            .collect::<Vec<_>>(),
        [("say".to_owned(), "succeeded".to_owned())]
    );

    let taken = app
        .call(
            "decision.take_offer",
            json!({"offer_id": offer["offer_id"], "sensitive_inputs": {}}),
            None,
        )
        .await;
    assert!(taken.ok, "{:?}", taken.error);
    let taken_run = taken.result.unwrap()["run_id"].as_str().unwrap().to_owned();
    let ended = client.wait_for_run(&taken_run).await;
    assert_eq!(ended["state"], "succeeded", "{ended:?}");
    let shown = status(&mut app, &taken_run).await;
    assert_eq!(shown["command"]["id"], SUB);
    assert_eq!(shown["requested_by"]["principal_kind"], "app");
    assert!(shown.get("parent").is_none(), "a taken flow is no sub-flow");
    assert_eq!(shown["offer"]["run_id"], json!(top));
    assert_eq!(
        step_runs(&temp, &taken_run)
            .into_iter()
            .map(|(step, _, state)| (step, state))
            .collect::<Vec<_>>(),
        [("say".to_owned(), "succeeded".to_owned())]
    );
    running.stop().await;
}

/// `spec/policy/decisions.md`, draining: once the runtime drains, opening a `flow` step that
/// waits on the person and taking an offer of a sub-flow each answer `shutting_down` and record
/// no run of the sub-flow, so the step stays parked on the person and the offer stays listed.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_drained_runtime_neither_opens_a_flow_step_nor_takes_a_sub_flows_offer() {
    let temp = Temp::new();
    let mut store = temp.open_store();
    temp.register_root(&mut store);
    let say_pin = approve(&temp, &mut store, "say", &say("0961"), None);
    let sub_pin = approve(
        &temp,
        &mut store,
        "sub",
        &flow(
            SUB,
            "sub",
            OUTLASTING_SECONDS,
            &format!("steps:\n{}", command_step("say", "0961", "{input: word}")),
        ),
        Some((
            vec![say_pin.clone()],
            vec![grant("say", &say_pin.command_id)],
        )),
    );
    approve(
        &temp,
        &mut store,
        "top",
        &flow(
            TOP,
            "top",
            OUTLASTING_SECONDS,
            &format!(
                "steps:\n{}{WAITS}{}    needs: []\n    person: offer\n",
                flow_step("waits", SUB, "{input: word}"),
                flow_step("offers", SUB, "{input: word}"),
            ),
        ),
        Some((vec![sub_pin], vec![grant("waits", SUB)])),
    );
    drop(store);

    let (clock, waiter) = (clock(), GateWaiter::new());
    let running = on_clock(&temp, &clock, &waiter, None).await;
    let mut app = app(&running).await;
    let top = request(&temp, &running).await;
    parked_as(&temp, &top, &[parked("waits", "person")]).await;
    /// The open offer `offer.list` lists under the flow's run.
    async fn offered(app: &mut Client, top: &str) -> Option<String> {
        let listed = app.call("offer.list", json!({"run_id": top}), None).await;
        assert!(listed.ok, "{:?}", listed.error);
        listed.result.unwrap()["items"]
            .as_array()
            .unwrap()
            .iter()
            .find(|item| item["kind"] == "offer")
            .map(|item| item["offer_id"].as_str().unwrap().to_owned())
    }
    let offer_id = tokio::time::timeout(BOUND, async {
        loop {
            if let Some(offer_id) = offered(&mut app, &top).await {
                break offer_id;
            }
            tokio::time::sleep(Duration::from_millis(25)).await;
        }
    })
    .await
    .expect("the offering step never offered");

    let drained = app.call("decision.drain", json!({}), None).await;
    assert!(drained.ok, "{:?}", drained.error);
    let opened = app
        .call(
            "decision.answer_wait",
            json!({"run_id": top, "step": "waits", "item": null, "answer": "open"}),
            None,
        )
        .await;
    assert_eq!(opened.error.unwrap().code, "shutting_down");
    let taken = app
        .call(
            "decision.take_offer",
            json!({"offer_id": offer_id, "sensitive_inputs": {}}),
            None,
        )
        .await;
    assert_eq!(taken.error.unwrap().code, "shutting_down");
    assert!(parks(&temp, &top).contains(&parked("waits", "person")));
    assert_eq!(offered(&mut app, &top).await, Some(offer_id));
    let sub_runs: i64 = db(&temp)
        .query_row(
            "SELECT count(*) FROM runs WHERE command_id = ?1",
            [SUB],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(sub_runs, 0, "no run of the sub-flow was recorded");
    drop(app);
    running.stop().await;
}

/// The approval endpoint's `decision.admit`, as the app calls it.
#[cfg(test)]
mod admitted {
    use super::*;
    use support::answering;

    fn document(bytes: &[u8]) -> Document {
        parse_document(bytes)
            .document
            .unwrap_or_else(|| panic!("{:?}", parse_document(bytes).diagnostics))
    }

    fn id_of(bytes: &[u8]) -> String {
        match document(bytes) {
            Document::V1(command) => command.frontmatter.id.clone(),
            Document::V2(command) => command.frontmatter.id.clone(),
        }
    }

    /// The approval of a command's current file under `allow_scoped` for every valid input.
    pub fn decision(bytes: &[u8]) -> Value {
        let document = document(bytes);
        json!({
            "command_id": id_of(bytes), "executable_digest": document.executable_digest(),
            "schema_digest": document.schema_digest(), "policy": "allow_scoped",
            "scope": {"kind": "any_valid"}, "target": null, "profiles": [], "secret_grants": []
        })
    }

    pub fn pin(bytes: &[u8], generation: u64) -> Value {
        json!({
            "command_id": id_of(bytes), "executable_digest": document(bytes).executable_digest(),
            "generation": generation
        })
    }

    /// `decision.admit` of `decision` with the assertion the app obtains for it.
    pub async fn admit(app: &mut Client, decision: &Value) -> Map<String, Value> {
        let issued = app
            .call("decision.challenge", json!({"decision": decision}), None)
            .await;
        assert!(issued.ok, "{:?}", issued.error);
        let challenge = issued.result.unwrap()["challenge"].clone();
        let admitted = app
            .call(
                "decision.admit",
                json!({"decision": decision, "presence": answering(&challenge)}),
                None,
            )
            .await;
        assert!(admitted.ok, "{:?}", admitted.error);
        admitted.result.unwrap()
    }

    /// Approves a flow pinning `children`, each of its `steps` under the grant the forecast
    /// derives for it under `allow_scoped`.
    pub async fn approve_flow(app: &mut Client, flow: &[u8], steps: &[&str], children: Value) {
        let asked = decision(flow);
        let forecast = app.call("admission.forecast", asked, None).await;
        assert!(forecast.ok, "{:?}", forecast.error);
        let forecast = forecast.result.unwrap();
        let derived = forecast["flow"]["steps"].as_array().unwrap();
        assert_eq!(
            derived
                .iter()
                .map(|step| step["step"].clone())
                .collect::<Vec<_>>(),
            steps.iter().map(|step| json!(step)).collect::<Vec<_>>()
        );
        assert!(
            derived.iter().all(|step| step["exceeds"].is_null()),
            "{forecast:?}"
        );
        let mut approve = decision(flow);
        approve["children"] = children;
        approve["step_grants"] = forecast["flow"]["steps"]
            .as_array()
            .unwrap()
            .iter()
            .map(|step| step["grant"].clone())
            .collect();
        admit(app, &approve).await;
    }
}

/// `spec/policy/decisions.md`, `decision.admit`: a sub-flow whose step runs a version 2 work
/// command, the command, the sub-flow and the flow over it each approved on the approval endpoint
/// with the step grants the forecast derives, runs when a client requests the flow: the sub-flow's
/// boundary admits the work command under the grant its own approval holds, and the command gets
/// the word the flow was given.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_sub_flows_work_commands_approved_through_the_app_run() {
    let temp = Temp::new();
    {
        let mut store = temp.open_store();
        temp.register_root(&mut store);
    }
    let said = base(&temp).join("said");
    let say = temp.write_command(
        "say",
        &work(
            "0931",
            "say",
            "",
            &format!("printf '%s' \"$1\" > '{}'", said.display()),
        ),
    );
    let sub = temp.write_command(
        "sub",
        &flow(
            SUB,
            "sub",
            OUTLASTING_SECONDS,
            &format!("steps:\n{}", command_step("say", "0931", "{input: word}")),
        ),
    );
    let top = temp.write_command(
        "top",
        &flow(
            TOP,
            "top",
            OUTLASTING_SECONDS,
            &format!("steps:\n{}", flow_step("inner", SUB, "{input: word}")),
        ),
    );
    let running = start(temp.config()).await.unwrap();
    let mut app = app(&running).await;
    admitted::admit(&mut app, &admitted::decision(&say)).await;
    admitted::approve_flow(&mut app, &sub, &["say"], json!([admitted::pin(&say, 1)])).await;
    admitted::approve_flow(&mut app, &top, &["inner"], json!([admitted::pin(&sub, 1)])).await;

    let mut client = local(&temp, &running).await;
    let requested = client
        .call(
            "run.request",
            json!({"command": TOP, "inputs": {"word": "there"}, "expected_schema_digest": null}),
            Some("top-1"),
        )
        .await;
    assert!(requested.ok, "{:?}", requested.error);
    let top_run = requested.result.unwrap()["run_id"]
        .as_str()
        .unwrap()
        .to_owned();
    let ended = client.wait_for_run(&top_run).await;
    assert_eq!(
        ended["state"],
        "succeeded",
        "{:?}",
        flow_result(&temp, &top_run)
    );
    let sub_run = step_runs(&temp, &top_run)[0].1.clone();
    assert_eq!(
        step_runs(&temp, &sub_run)
            .into_iter()
            .map(|(step, _, state)| (step, state))
            .collect::<Vec<_>>(),
        [("say".to_owned(), "succeeded".to_owned())]
    );
    assert_eq!(std::fs::read_to_string(&said).unwrap(), "there");
    running.stop().await;
}

#[cfg(test)]
mod losing {
    use super::*;

    /// A flow whose waiting `flow` step binds its sensitive input `word` into a sub-flow that
    /// passes it to the command `0941`, all three declaring `word` sensitive and approved.
    pub fn sensitive_waiting_flow(temp: &Temp) {
        let sensitive = |bytes: Vec<u8>| -> Vec<u8> {
            String::from_utf8(bytes)
                .unwrap()
                .replace("    default: hello\n", "    sensitive: true\n")
                .into_bytes()
        };
        let mut store = temp.open_store();
        temp.register_root(&mut store);
        let say_pin = approve(temp, &mut store, "say", &sensitive(say("0941")), None);
        let sub_pin = approve(
            temp,
            &mut store,
            "sub",
            &sensitive(flow(
                SUB,
                "sub",
                OUTLASTING_SECONDS,
                &format!("steps:\n{}", command_step("say", "0941", "{input: word}")),
            )),
            Some((
                vec![say_pin.clone()],
                vec![grant("say", &say_pin.command_id)],
            )),
        );
        approve(
            temp,
            &mut store,
            "top",
            &sensitive(flow(
                TOP,
                "top",
                OUTLASTING_SECONDS,
                &format!(
                    "steps:\n{}{WAITS}",
                    flow_step("waits", SUB, "{input: word}")
                ),
            )),
            Some((vec![sub_pin], vec![grant("waits", SUB)])),
        );
        drop(store);
    }

    /// The waiting `flow` step opened into a sub-flow's run waiting for its confirmation, and
    /// the runtime stopped and started again: the run is rejected, the step parked on the
    /// person again, and the sensitive input it binds lost.
    pub async fn opened_and_restarted(temp: &Temp) -> (Running, String) {
        let (clock, waiter) = (clock(), GateWaiter::new());
        let running = on_clock(temp, &clock, &waiter, None).await;
        let top = request(temp, &running).await;
        parked_as(temp, &top, &[parked("waits", "person")]).await;
        let opened = answer_wait(&mut app(&running).await, &top, "waits", "open").await;
        let sub = opened["step_run_id"].as_str().unwrap().to_owned();
        assert_eq!(run_state(temp, &sub), "awaiting_confirmation");
        running.stop().await;

        let (clock, waiter) = (parks::clock(), GateWaiter::new());
        let running = on_clock(temp, &clock, &waiter, None).await;
        assert_eq!(run_state(temp, &sub), "rejected");
        assert_eq!(parks(temp, &top), [parked("waits", "person")]);
        (running, top)
    }
}

use losing::*;

/// `spec/format/flows.md`, when an input isn't available, and `spec/policy/fixtures/
/// flow-recovery.json`, a waiting step the person opened: a waiting `flow` step the person opened,
/// whose sub-flow's run waited for its confirmation at a restart, parks on the person again with
/// that run rejected. Its step binds a sensitive input of its flow, which the restart lost, so
/// when the person opens it again no sub-flow's run is requested, the step fails and so does its
/// flow.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_waiting_flow_step_opened_again_after_losing_a_sensitive_input_fails() {
    let temp = Temp::new();
    sensitive_waiting_flow(&temp);
    let (running, top) = opened_and_restarted(&temp).await;
    let reopened = answer_wait(&mut app(&running).await, &top, "waits", "open").await;
    assert_eq!(reopened["step_run_id"], Value::Null, "{reopened}");
    let mut client = local(&temp, &running).await;
    assert_eq!(client.wait_for_run(&top).await["state"], "failed");
    assert_eq!(
        settled(&temp, &top),
        [("waits".to_owned(), "ran".to_owned(), None)]
    );
    assert_eq!(
        step_runs(&temp, &top).len(),
        1,
        "no sub-flow's run after it"
    );
    running.stop().await;
}

/// `spec/policy/decisions.md`, draining: while the runtime drains, opening a waiting step whose
/// inputs no longer bind answers `shutting_down` as any open does, and the step stays parked on
/// the person instead of settling: the waiting `flow` step of the test above, opened again once
/// a restart lost its sensitive input, after the runtime drained.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_drained_runtime_settles_no_waiting_step_whose_inputs_dont_bind() {
    let temp = Temp::new();
    sensitive_waiting_flow(&temp);
    let (running, top) = opened_and_restarted(&temp).await;
    let mut app = app(&running).await;
    let drained = app.call("decision.drain", json!({}), None).await;
    assert!(drained.ok, "{:?}", drained.error);
    let reopened = app
        .call(
            "decision.answer_wait",
            json!({"run_id": top, "step": "waits", "item": null, "answer": "open"}),
            None,
        )
        .await;
    assert_eq!(reopened.error.unwrap().code, "shutting_down");
    assert_eq!(parks(&temp, &top), [parked("waits", "person")]);
    assert_eq!(
        settled(&temp, &top),
        [("waits".to_owned(), String::new(), None)],
        "the step didn't settle"
    );
    assert_eq!(run_state(&temp, &top), "running");
    drop(app);
    running.stop().await;
}

/// `spec/protocol/operations.md`, detached runs, inside a sub-flow: the sub-flow's detached step
/// hands its run off under the sub-flow's run, which the run's parentage names and its
/// `OC_PARENT_RUN_ID` gives, with no scratch folder, and neither the sub-flow nor its parent waits
/// for it. The run's origin is the parent's, so `history.list` lists it for the parent's
/// requester. Its key is held for the sub-flow's command and step, so the parent requested again
/// deduplicates the next sub-flow's hand-off, naming the first run.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_sub_flows_detached_step_hands_its_run_off_under_the_sub_flow() {
    let temp = Temp::new();
    let mut store = temp.open_store();
    temp.register_root(&mut store);
    let seen = base(&temp).join("seen");
    let script = format!(
        "printf '%s %s' \"$OC_PARENT_RUN_ID\" \"${{OC_FLOW_DIR:-none}}\" > '{}'; \
         while [ ! -e '{}' ]; do /bin/sleep 0.01; done",
        seen.display(),
        base(&temp).join("go").display()
    );
    let late = approve(
        &temp,
        &mut store,
        "late",
        &outlasting(work("1901", "late", "", &script)),
        None,
    );
    let hand = format!(
        "steps:\n{}    detach: {{dedupe_key: {{input: word}}, max_live: 2, max_per_day: 5}}\n",
        command_step("hand", "1901", "{input: word}")
    );
    top_over_sub(&temp, &mut store, &hand, &[("hand", late)], &[], 60);
    drop(store);
    let running = start(temp.config()).await.unwrap();
    let mut client = local(&temp, &running).await;

    let top = request(&temp, &running).await;
    assert_eq!(client.wait_for_run(&top).await["state"], "succeeded");
    let (step, sub, sub_state) = step_runs(&temp, &top).remove(0);
    assert_eq!((step.as_str(), sub_state.as_str()), ("inner", "succeeded"));
    let detached: String = db(&temp)
        .query_row(
            "SELECT run_id FROM flow_step_runs
             WHERE flow_run_id = ?1 AND step = 'hand' AND detached = 1",
            [&sub],
            |row| row.get(0),
        )
        .unwrap();
    let handed_off: (String, Option<String>) = db(&temp)
        .query_row(
            "SELECT settled, reason FROM flow_steps WHERE flow_run_id = ?1 AND step = 'hand'",
            [&sub],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .unwrap();
    assert_eq!(handed_off, ("handed_off".to_owned(), None));
    let written = tokio::time::timeout(BOUND, async {
        loop {
            if let Ok(text) = std::fs::read_to_string(&seen)
                && !text.is_empty()
            {
                return text;
            }
            tokio::time::sleep(Duration::from_millis(25)).await;
        }
    })
    .await
    .expect("the detached run starts within the bound");
    assert_eq!(written, format!("{sub} none"));
    // The store records the run as running once its process has been spawned, which can be
    // after the process has written its file.
    assert_eq!(step_run_in(&temp, &sub, "hand", "running").await, detached);
    let record = status(&mut client, &detached).await;
    assert_eq!(
        record["parent"],
        json!({
            "run_id": sub,
            "step": "hand",
            "items": [],
            "attempt": 1,
            "claim": 1,
            "detached": true,
            "stopped_by": null
        })
    );
    let history = client
        .call("history.list", json!({"kinds": ["run"]}), None)
        .await;
    let listed: Vec<Value> = history.result.unwrap()["items"]
        .as_array()
        .unwrap()
        .iter()
        .map(|item| item["run_id"].clone())
        .collect();
    assert!(listed.contains(&json!(detached)), "{listed:?}");
    assert!(!listed.contains(&json!(sub)), "{listed:?}");

    let again = request_as(&temp, &running, TOP, "top-2").await;
    assert_eq!(client.wait_for_run(&again).await["state"], "succeeded");
    let (_, sub_again, _) = step_runs(&temp, &again).remove(0);
    let deduplicated: (String, Option<String>, Option<String>) = db(&temp)
        .query_row(
            "SELECT settled, reason, duplicate_of_run_id FROM flow_steps
             WHERE flow_run_id = ?1 AND step = 'hand'",
            [&sub_again],
            |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
        )
        .unwrap();
    assert_eq!(
        deduplicated,
        (
            "skipped".to_owned(),
            Some("deduplicated".to_owned()),
            Some(detached.clone())
        )
    );
    release(&temp, "go");
    assert_eq!(ended_state(&temp, &detached).await, "succeeded");
    running.stop().await;
}

/// Detached flows: a `flow` step with `detach` hands its sub-flow off as a flow's run of its own
/// (`spec/protocol/operations.md`, detached runs; `spec/policy/flows.md`, the flow-run caller;
/// `spec/results/run-directories.md`, a flow's scratch folder).
#[cfg(test)]
mod handing {
    use super::*;

    /// The `detach` member of a step keyed by its `word`, with its caps.
    pub fn detach(max_live: u32, max_per_day: u32) -> String {
        format!(
            "    detach: {{dedupe_key: {{input: word}}, max_live: {max_live}, max_per_day: {max_per_day}}}\n"
        )
    }

    /// A version 2 child that writes its `OC_FLOW_DIR` and `OC_PARENT_RUN_ID` to `seen-<word>`
    /// beside the support directory, then waits for `go-<word>` there, [`outlasting`] any test.
    pub fn watcher(temp: &Temp, suffix: &str) -> Vec<u8> {
        let base = base(temp);
        outlasting(work(
            suffix,
            "watch",
            "",
            &format!(
                "printf '%s|%s' \"${{OC_FLOW_DIR:-none}}\" \"$OC_PARENT_RUN_ID\" > '{}/seen-'\"$1\"; \
                 while [ ! -e '{}/go-'\"$1\" ]; do /bin/sleep 0.01; done",
                base.display(),
                base.display()
            ),
        ))
    }

    /// `TOP`, whose step `hand` hands `SUB` off under `detach` with the grant `hand_grant`, then
    /// the steps `after` writes, each over its own pinned child; `SUB` runs `sub_block` over
    /// `sub_children`. Answers `SUB`'s pin.
    pub fn top_handing_off(
        temp: &Temp,
        store: &mut Store,
        (sub_block, sub_children): (&str, &[(&str, ChildPin)]),
        (detach, hand_grant): (&str, Option<StepGrant>),
        after: &[(&str, ChildPin, String)],
        timeout_seconds: u32,
    ) -> ChildPin {
        let sub_pin = approve(
            temp,
            store,
            "sub",
            &flow(SUB, "sub", OUTLASTING_SECONDS, sub_block),
            Some((
                sub_children.iter().map(|(_, pin)| pin.clone()).collect(),
                sub_children
                    .iter()
                    .map(|(step, pin)| grant(step, &pin.command_id))
                    .collect(),
            )),
        );
        let mut block = format!(
            "steps:\n{}{detach}",
            flow_step("hand", SUB, "{input: word}")
        );
        let mut pins = vec![sub_pin.clone()];
        let mut grants: Vec<StepGrant> = hand_grant.into_iter().collect();
        for (step, pin, written) in after {
            block.push_str(written);
            pins.push(pin.clone());
            grants.push(grant(step, &pin.command_id));
        }
        approve(
            temp,
            store,
            "top",
            &flow(TOP, "top", timeout_seconds, &block),
            Some((pins, grants)),
        );
        sub_pin
    }

    /// Requests the flow `flow_id` with `word` under `request_id`, answering its run's ID once
    /// the request queued it.
    pub async fn request_word(
        temp: &Temp,
        running: &Running,
        flow_id: &str,
        word: &str,
        request_id: &str,
    ) -> String {
        let mut inputs = Map::new();
        inputs.insert("word".to_owned(), Value::from(word));
        let (run_id, state) = running
            .request_flow(
                &temp.credential().principal_id,
                flow_id,
                &inputs,
                request_id,
            )
            .await
            .unwrap();
        assert_eq!(state, "queued", "{:?}", rejection(temp, &run_id));
        run_id
    }

    /// The run a detached instance of `step` at `items_json` handed off.
    pub fn handed_off_run(temp: &Temp, flow_run_id: &str, step: &str, items_json: &str) -> String {
        db(temp)
            .query_row(
                "SELECT run_id FROM flow_step_runs
                 WHERE flow_run_id = ?1 AND step = ?2 AND items_json = ?3 AND detached = 1",
                [flow_run_id, step, items_json],
                |row| row.get(0),
            )
            .unwrap_or_else(|_| panic!("{step} {items_json} handed nothing off"))
    }

    /// How each item of the fan-out `step` settled, by its items path: its settlement, its
    /// reason and the run or offer that held its key.
    pub fn items(
        temp: &Temp,
        flow_run_id: &str,
        step: &str,
    ) -> Vec<(String, String, Option<String>, Option<String>)> {
        let db = db(temp);
        let mut statement = db
            .prepare(
                "SELECT items_json, coalesce(settled, ''), reason,
                        coalesce(duplicate_of_run_id, duplicate_of_offer_id)
                 FROM flow_steps WHERE flow_run_id = ?1 AND step = ?2 AND items_json <> '[]'
                 ORDER BY rowid",
            )
            .unwrap();
        statement
            .query_map([flow_run_id, step], |row| {
                Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?))
            })
            .unwrap()
            .collect::<Result<_, _>>()
            .unwrap()
    }

    /// The text of the file `name` beside the support directory once it is written.
    pub async fn written(temp: &Temp, name: &str) -> String {
        let path = base(temp).join(name);
        tokio::time::timeout(BOUND, async {
            loop {
                if let Ok(text) = std::fs::read_to_string(&path)
                    && !text.is_empty()
                {
                    return text;
                }
                tokio::time::sleep(Duration::from_millis(25)).await;
            }
        })
        .await
        .unwrap_or_else(|_| panic!("{name} was not written"))
    }

    /// The run IDs `history.list` lists for the client.
    pub async fn history(client: &mut Client) -> Vec<Value> {
        let listed = client
            .call("history.list", json!({"kinds": ["run"]}), None)
            .await;
        assert!(listed.ok, "{:?}", listed.error);
        listed.result.unwrap()["items"]
            .as_array()
            .unwrap()
            .iter()
            .map(|item| item["run_id"].clone())
            .collect()
    }

    /// The step `name` of a list, settled as `settled` with `reason`.
    pub fn row(
        name: &str,
        settled: &str,
        reason: Option<&str>,
    ) -> (String, String, Option<String>) {
        (
            name.to_owned(),
            settled.to_owned(),
            reason.map(str::to_owned),
        )
    }
}

use handing::*;

/// `spec/protocol/operations.md`, detached runs: a `flow` step with `detach` hands its sub-flow
/// off as a flow's run of its own, and its step settles `handed_off` at the hand-off, so the
/// parent goes on and ends while the detached flow runs. The detached flow records its parent
/// with `detached` true, owns a scratch folder of its own, which its steps receive with its own
/// run ID, and outlives the parent's; `history.list` lists it for the parent's requester, and
/// its end settles nothing in the parent.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_detached_flow_step_hands_its_sub_flow_off_as_a_flow_of_its_own() {
    let temp = Temp::new();
    let mut store = temp.open_store();
    temp.register_root(&mut store);
    let watch = approve(&temp, &mut store, "watch", &watcher(&temp, "2601"), None);
    let next = approve(&temp, &mut store, "next", &say("2602"), None);
    let after = approve(&temp, &mut store, "after", &say("2603"), None);
    top_handing_off(
        &temp,
        &mut store,
        (
            &format!(
                "steps:\n{}{}",
                command_step("watch", "2601", "{input: word}"),
                command_step("next", "2602", "{input: word}")
            ),
            &[("watch", watch), ("next", next)],
        ),
        (&detach(2, 5), Some(grant("hand", SUB))),
        &[(
            "after",
            after,
            command_step("after", "2603", "{input: word}"),
        )],
        OUTLASTING_SECONDS,
    );
    drop(store);
    let running = start(temp.config()).await.unwrap();
    let mut client = local(&temp, &running).await;

    let top = request(&temp, &running).await;
    assert_eq!(client.wait_for_run(&top).await["state"], "succeeded");
    assert_eq!(
        settled(&temp, &top),
        [row("hand", "handed_off", None), row("after", "ran", None)]
    );
    let detached = handed_off_run(&temp, &top, "hand", "[]");
    assert_eq!(
        written(&temp, "seen-hi").await,
        format!("{}|{detached}", scratch(&temp, &detached).display())
    );
    assert!(scratch(&temp, &detached).is_dir());
    scratch_removed(&temp, &top).await;
    assert_eq!(run_state(&temp, &detached), "running");
    let record = status(&mut client, &detached).await;
    assert_eq!(record["requested_by"]["kind"], "flow");
    assert_eq!(
        record["parent"],
        json!({
            "run_id": top,
            "step": "hand",
            "items": [],
            "attempt": 1,
            "claim": 1,
            "detached": true,
            "stopped_by": null
        })
    );
    assert!(record["flow"]["deadline_at"].is_string());
    let (_, watching, _) = step_runs(&temp, &detached).remove(0);
    let listed = history(&mut client).await;
    assert!(listed.contains(&json!(detached)), "{listed:?}");
    assert!(!listed.contains(&json!(watching)), "{listed:?}");
    assert_eq!(
        flow_result(&temp, &top)["steps"]["hand"]["settled"],
        "handed_off"
    );
    assert_eq!(
        flow_result(&temp, &top)["steps"]["hand"]["inputs"],
        json!({"word": "hi"})
    );

    release(&temp, "go-hi");
    assert_eq!(ended_state(&temp, &detached).await, "succeeded");
    assert_eq!(
        settled(&temp, &detached),
        [row("watch", "ran", None), row("next", "ran", None)]
    );
    scratch_removed(&temp, &detached).await;
    assert_eq!(
        settled(&temp, &top),
        [row("hand", "handed_off", None), row("after", "ran", None)]
    );
    assert_eq!(run_state(&temp, &top), "succeeded");
    running.stop().await;
}

/// `ARCHITECTURE.md` §10.2 and `spec/policy/flows.md`, the flow-run caller: once handed off, a detached
/// flow needs nothing of its parent. The parent's cancellation leaves it running; a hand-off
/// waiting at its boundary behind a run of the sub-flow outside its parent, the first detached
/// flow, is reached by neither its parent's deadline nor its parent's end, and passes its
/// boundary afterwards; and a parent whose deadline passes while its later step runs ends
/// `timed_out` while its detached flow runs on to its end.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn neither_its_parents_cancellation_nor_its_deadline_reaches_a_detached_flow() {
    let temp = Temp::new();
    let mut store = temp.open_store();
    temp.register_root(&mut store);
    let watch = approve(&temp, &mut store, "watch", &watcher(&temp, "2701"), None);
    let held_pin = approve(
        &temp,
        &mut store,
        "held",
        &held(&temp, "2702", "held", "top-go"),
        None,
    );
    top_handing_off(
        &temp,
        &mut store,
        (
            &format!("steps:\n{}", command_step("watch", "2701", "{input: word}")),
            &[("watch", watch)],
        ),
        (&detach(2, 5), Some(grant("hand", SUB))),
        &[(
            "wait",
            held_pin,
            command_step("wait", "2702", "{input: word}"),
        )],
        5,
    );
    drop(store);
    let clock = Arc::new(FakeClock(AtomicI64::new(NOW_MS)));
    let running = start(temp.config_with(FakeVerifier::accepting(), clock.clone()))
        .await
        .unwrap();
    let mut client = local(&temp, &running).await;

    let first = request_word(&temp, &running, TOP, "a", "top-1").await;
    step_run_in(&temp, &first, "wait", "running").await;
    let first_detached = handed_off_run(&temp, &first, "hand", "[]");
    written(&temp, "seen-a").await;
    let cancelled = client
        .call("run.cancel", json!({"run_id": first}), None)
        .await;
    assert!(cancelled.ok, "{:?}", cancelled.error);
    assert_eq!(client.wait_for_run(&first).await["state"], "cancelled");
    assert_eq!(run_state(&temp, &first_detached), "running");
    assert_eq!(
        status(&mut client, &first_detached).await["flow"]["stop"],
        Value::Null
    );

    let second = request_word(&temp, &running, TOP, "b", "top-2").await;
    step_run_in(&temp, &second, "wait", "running").await;
    let second_detached = handed_off_run(&temp, &second, "hand", "[]");
    assert_eq!(run_state(&temp, &second_detached), "queued");
    clock.0.fetch_add(6_000, Ordering::SeqCst);
    let ended = client.wait_for_run(&second).await;
    assert_eq!(ended["state"], "timed_out");
    assert_eq!(run_state(&temp, &second_detached), "queued");
    assert_eq!(stopped_by(&temp, &second_detached), None);
    assert!(!past_boundary(&temp, &second_detached));

    release(&temp, "go-a");
    assert_eq!(ended_state(&temp, &first_detached).await, "succeeded");
    assert_eq!(
        written(&temp, "seen-b").await,
        format!(
            "{}|{second_detached}",
            scratch(&temp, &second_detached).display()
        )
    );
    release(&temp, "go-b");
    assert_eq!(ended_state(&temp, &second_detached).await, "succeeded");
    assert_eq!(settled(&temp, &second)[0], row("hand", "handed_off", None));

    let third = request_word(&temp, &running, TOP, "c", "top-3").await;
    step_run_in(&temp, &third, "wait", "running").await;
    let third_detached = handed_off_run(&temp, &third, "hand", "[]");
    written(&temp, "seen-c").await;
    clock.0.fetch_add(6_000, Ordering::SeqCst);
    assert_eq!(client.wait_for_run(&third).await["state"], "timed_out");
    assert_eq!(run_state(&temp, &third_detached), "running");
    assert_eq!(stopped_by(&temp, &third_detached), None);
    assert_eq!(
        status(&mut client, &third_detached).await["flow"]["stop"],
        Value::Null
    );
    release(&temp, "go-c");
    assert_eq!(ended_state(&temp, &third_detached).await, "succeeded");
    assert_eq!(settled(&temp, &third)[0], row("hand", "handed_off", None));
    running.stop().await;
}

/// `spec/policy/flows.md`, the flow-run caller: a detached flow takes its requester from its
/// parent, so a withdrawal of the parent's principal stops it, though the parent ended long
/// before: its step in flight finishes and no later step of it starts. One a clean-up scope's
/// step handed off stops the same way, since its hand-off was made only while nothing had
/// stopped its parent and it is no sub-flow a clean-up step runs.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_detached_flow_stops_when_its_parents_requester_is_withdrawn() {
    let temp = Temp::new();
    let mut store = temp.open_store();
    temp.register_root(&mut store);
    let watch = approve(&temp, &mut store, "watch", &watcher(&temp, "2801"), None);
    let next = approve(&temp, &mut store, "next", &say("2802"), None);
    // Both detached flows run at once.
    for command_id in [watch.command_id.clone(), SUB.to_owned()] {
        store
            .append(
                Payload::CommandSettings(CommandSettings {
                    allow_parallel_runs: true,
                    command_id,
                }),
                NOW_MS,
            )
            .unwrap();
    }
    let sub_pin = top_handing_off(
        &temp,
        &mut store,
        (
            &format!(
                "steps:\n{}{}",
                command_step("watch", "2801", "{input: word}"),
                command_step("next", "2802", "{input: word}")
            ),
            &[("watch", watch), ("next", next)],
        ),
        (&detach(2, 2), Some(grant("hand", SUB))),
        &[],
        OUTLASTING_SECONDS,
    );
    let cleaning = flow_id(41);
    approve(
        &temp,
        &mut store,
        "cleaning",
        &flow(
            &cleaning,
            "cleaning",
            OUTLASTING_SECONDS,
            &format!(
                "steps:\n  - id: site\n    always: true\n    steps:\n      - id: hand\n        \
                 flow: {{id: \"{SUB}\"}}\n        inputs: {{word: {{input: word}}}}\n    {}",
                detach(2, 2)
            ),
        ),
        Some((vec![sub_pin], vec![grant("hand", SUB)])),
    );
    drop(store);
    let running = start(temp.config()).await.unwrap();
    let mut client = local(&temp, &running).await;
    let top = request_word(&temp, &running, TOP, "a", "top-1").await;
    let cleaned = request_word(&temp, &running, &cleaning, "b", "cleaning-1").await;
    let mut detached = Vec::new();
    for parent in [&top, &cleaned] {
        assert_eq!(client.wait_for_run(parent).await["state"], "succeeded");
        detached.push(
            db(&temp)
                .query_row(
                    "SELECT run_id FROM flow_step_runs WHERE flow_run_id = ?1 AND detached = 1",
                    [parent],
                    |row| row.get::<_, String>(0),
                )
                .unwrap(),
        );
    }
    written(&temp, "seen-a").await;
    written(&temp, "seen-b").await;
    {
        let mut store = temp.open_store();
        store
            .append(
                Payload::Revocation(Revocation {
                    capability: None,
                    command_id: None,
                    generation: None,
                    principal_id: Some(temp.credential().principal_id),
                    root_id: None,
                    running_flows: None,
                    schedule_id: None,
                    subject: RevocationSubject::ClientEnrollment,
                }),
                NOW_MS,
            )
            .unwrap();
    }
    release(&temp, "go-a");
    release(&temp, "go-b");
    for run_id in &detached {
        assert_eq!(ended_state(&temp, run_id).await, "cancelled");
        assert_eq!(
            settled(&temp, run_id),
            [
                row("watch", "ran", None),
                row("next", "skipped", Some("flow_stopped"))
            ]
        );
    }
    assert_eq!(settled(&temp, &top), [row("hand", "handed_off", None)]);
    running.stop().await;
}

/// A detached flow its step grant doesn't cover waits for the person at its own boundary, in a
/// flow started by hand, while its parent ends; the person confirms it after that, and it runs.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_detached_flow_waits_for_the_persons_confirmation_after_its_parent_ended() {
    let temp = Temp::new();
    let mut store = temp.open_store();
    temp.register_root(&mut store);
    let say_pin = approve(&temp, &mut store, "say", &say("2901"), None);
    top_handing_off(
        &temp,
        &mut store,
        (
            &format!("steps:\n{}", command_step("say", "2901", "{input: word}")),
            &[("say", say_pin)],
        ),
        (
            &detach(1, 1),
            Some(StepGrant {
                policy: Policy::Confirm,
                scope: None,
                ..grant("hand", SUB)
            }),
        ),
        &[],
        OUTLASTING_SECONDS,
    );
    drop(store);
    let running = start(temp.config()).await.unwrap();
    let mut client = local(&temp, &running).await;
    let top = request(&temp, &running).await;
    assert_eq!(client.wait_for_run(&top).await["state"], "succeeded");
    let detached = handed_off_run(&temp, &top, "hand", "[]");
    assert_eq!(run_state(&temp, &detached), "awaiting_confirmation");
    let mut app = app(&running).await;
    let waiting = pending(&mut app).await;
    let listed = waiting.iter().find(|run| run.run_id == detached).unwrap();
    let listed = serde_json::to_value(listed).unwrap();
    assert_eq!(
        listed["requested_by"]["flow_run_id"],
        json!(top),
        "{listed}"
    );
    assert_eq!(listed["invocation"]["runner"], "flow", "{listed}");
    confirm(&mut app, &detached).await;
    assert_eq!(ended_state(&temp, &detached).await, "succeeded");
    assert_eq!(settled(&temp, &detached), [row("say", "ran", None)]);
    assert_eq!(settled(&temp, &top), [row("hand", "handed_off", None)]);
    running.stop().await;
}

/// `ARCHITECTURE.md` §10.2: a detached flow passes every gate of its boundary under the generation its
/// parent pinned, after its parent ended too: one waiting behind a run of its sub-flow outside
/// its parent when the sub-flow is approved again is refused there with `child_changed`, and its
/// parent's step stays handed off.
#[tokio::test]
async fn a_detached_flow_whose_pin_changed_while_it_waited_is_refused_at_its_boundary() {
    let temp = Temp::new();
    let mut store = temp.open_store();
    temp.register_root(&mut store);
    let watch = approve(&temp, &mut store, "watch", &watcher(&temp, "3001"), None);
    let sub_block = format!("steps:\n{}", command_step("watch", "3001", "{input: word}"));
    top_handing_off(
        &temp,
        &mut store,
        (&sub_block, &[("watch", watch.clone())]),
        (&detach(1, 1), Some(grant("hand", SUB))),
        &[],
        OUTLASTING_SECONDS,
    );
    drop(store);
    let running = start(temp.config()).await.unwrap();
    let mut client = local(&temp, &running).await;
    let outside = request_as(&temp, &running, SUB, "sub-1").await;
    step_run_in(&temp, &outside, "watch", "running").await;
    let top = request(&temp, &running).await;
    assert_eq!(client.wait_for_run(&top).await["state"], "succeeded");
    let detached = handed_off_run(&temp, &top, "hand", "[]");
    assert_eq!(run_state(&temp, &detached), "queued");
    {
        let mut store = temp.open_store();
        approve(
            &temp,
            &mut store,
            "sub",
            &flow(SUB, "sub", OUTLASTING_SECONDS, &sub_block),
            Some((vec![watch.clone()], vec![grant("watch", &watch.command_id)])),
        );
    }
    release(&temp, "go-hi");
    // The new generation stops the run outside too, which still ends once its step does.
    client.wait_for_run(&outside).await;
    assert_eq!(ended_state(&temp, &detached).await, "rejected");
    let refusal = rejection(&temp, &detached);
    assert_eq!(refusal["code"], "not_approved", "{refusal}");
    assert_eq!(refusal["details"]["reason"], "child_changed", "{refusal}");
    assert!(!past_boundary(&temp, &detached));
    assert_eq!(settled(&temp, &top), [row("hand", "handed_off", None)]);
    running.stop().await;
}

/// `spec/protocol/operations.md`, a flow's first stop: a detached flow waiting at its boundary
/// when its parent's principal is revoked still passes its boundary, which reads nothing of its
/// parent, and its first step's caller gate then reads the withdrawal from its parent's head. No
/// step of it starts, it ends `cancelled`, and `run.status` reports that withdrawal as its first
/// stop and as its `requester_withdrawn_at`, though the chain recorded it before its own boundary.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_detached_flow_reports_its_parents_requester_withdrawn_while_it_waited() {
    let temp = Temp::new();
    let mut store = temp.open_store();
    temp.register_root(&mut store);
    let watch = approve(&temp, &mut store, "watch", &watcher(&temp, "3401"), None);
    top_handing_off(
        &temp,
        &mut store,
        (
            &format!("steps:\n{}", command_step("watch", "3401", "{input: word}")),
            &[("watch", watch)],
        ),
        (&detach(1, 1), Some(grant("hand", SUB))),
        &[],
        OUTLASTING_SECONDS,
    );
    drop(store);
    let running = start(temp.config()).await.unwrap();
    let mut client = local(&temp, &running).await;
    let outside = request_as(&temp, &running, SUB, "sub-1").await;
    step_run_in(&temp, &outside, "watch", "running").await;
    let top = request(&temp, &running).await;
    assert_eq!(client.wait_for_run(&top).await["state"], "succeeded");
    let detached = handed_off_run(&temp, &top, "hand", "[]");
    assert_eq!(run_state(&temp, &detached), "queued");
    temp.open_store()
        .append(
            Payload::Revocation(Revocation {
                capability: None,
                command_id: None,
                generation: None,
                principal_id: Some(temp.credential().principal_id),
                root_id: None,
                running_flows: None,
                schedule_id: None,
                subject: RevocationSubject::ClientEnrollment,
            }),
            NOW_MS,
        )
        .unwrap();
    release(&temp, "go-hi");
    ended_state(&temp, &outside).await;
    assert_eq!(ended_state(&temp, &detached).await, "cancelled");
    assert!(past_boundary(&temp, &detached));
    assert_eq!(
        settled(&temp, &detached),
        [row("watch", "skipped", Some("flow_stopped"))]
    );
    let mut app = app(&running).await;
    let flow = status(&mut app, &detached).await["flow"].clone();
    assert_eq!(flow["stop"]["cause"], "requester_withdrawn", "{flow}");
    assert!(flow["requester_withdrawn_at"].is_string(), "{flow}");
    assert_eq!(flow["stop"]["at"], flow["requester_withdrawn_at"], "{flow}");
    assert_eq!(settled(&temp, &top), [row("hand", "handed_off", None)]);
    running.stop().await;
}

/// A detached flow waiting in `queued` whose parent's captured source can no longer be read back
/// is refused at its boundary with `child_changed`, as a detached run is, and the inputs the
/// runtime held for it are dropped with it.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_detached_flow_whose_parent_cant_be_read_is_refused_at_its_boundary() {
    let temp = Temp::new();
    let mut store = temp.open_store();
    temp.register_root(&mut store);
    let watch = approve(&temp, &mut store, "watch", &watcher(&temp, "3601"), None);
    top_handing_off(
        &temp,
        &mut store,
        (
            &format!("steps:\n{}", command_step("watch", "3601", "{input: word}")),
            &[("watch", watch)],
        ),
        (&detach(1, 1), Some(grant("hand", SUB))),
        &[],
        OUTLASTING_SECONDS,
    );
    drop(store);
    let running = start(temp.config()).await.unwrap();
    let mut client = local(&temp, &running).await;
    let outside = request_as(&temp, &running, SUB, "sub-1").await;
    step_run_in(&temp, &outside, "watch", "running").await;
    let top = request(&temp, &running).await;
    assert_eq!(client.wait_for_run(&top).await["state"], "succeeded");
    let detached = handed_off_run(&temp, &top, "hand", "[]");
    assert_eq!(run_state(&temp, &detached), "queued");
    assert!(running.holds_flow_inputs(&detached));
    db(&temp)
        .execute(
            "UPDATE command_revisions SET source = NULL, source_expired_at = ?2
             WHERE command_id = ?1",
            rusqlite::params![TOP, NOW_MS],
        )
        .unwrap();
    release(&temp, "go-hi");
    client.wait_for_run(&outside).await;
    assert_eq!(ended_state(&temp, &detached).await, "rejected");
    let refusal = rejection(&temp, &detached);
    assert_eq!(refusal["code"], "not_approved", "{refusal}");
    assert_eq!(refusal["details"]["reason"], "child_changed", "{refusal}");
    assert!(!past_boundary(&temp, &detached));
    assert!(!running.holds_flow_inputs(&detached));
    running.stop().await;
}

/// `spec/policy/dispatch.md`, recovery: a restart settles a detached flow as a flow of its own.
/// One past its boundary whose step was running ends `interrupted_unknown` with it, and one
/// waiting at its boundary is cancelled with `stopped_by` `restart`; the parents that handed them
/// off stay as they ended, their steps handed off, and each key stays held.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_restart_settles_each_detached_flow_as_a_flow_of_its_own() {
    let temp = Temp::new();
    let mut store = temp.open_store();
    temp.register_root(&mut store);
    let watch = approve(&temp, &mut store, "watch", &watcher(&temp, "3101"), None);
    top_handing_off(
        &temp,
        &mut store,
        (
            &format!("steps:\n{}", command_step("watch", "3101", "{input: word}")),
            &[("watch", watch)],
        ),
        (&detach(5, 5), Some(grant("hand", SUB))),
        &[],
        OUTLASTING_SECONDS,
    );
    drop(store);
    let running = start(temp.config()).await.unwrap();
    let mut client = local(&temp, &running).await;
    let first = request_word(&temp, &running, TOP, "a", "top-1").await;
    assert_eq!(client.wait_for_run(&first).await["state"], "succeeded");
    let first_detached = handed_off_run(&temp, &first, "hand", "[]");
    written(&temp, "seen-a").await;
    let second = request_word(&temp, &running, TOP, "b", "top-2").await;
    assert_eq!(client.wait_for_run(&second).await["state"], "succeeded");
    let second_detached = handed_off_run(&temp, &second, "hand", "[]");
    assert_eq!(run_state(&temp, &second_detached), "queued");
    running.stop().await;

    let running = start(temp.config()).await.unwrap();
    let mut client = local(&temp, &running).await;
    assert_eq!(run_state(&temp, &first_detached), "interrupted_unknown");
    let (_, watching, watch_state) = step_runs(&temp, &first_detached).remove(0);
    assert_eq!(watch_state, "interrupted_unknown");
    assert_eq!(stopped_by(&temp, &watching).as_deref(), Some("restart"));
    assert!(!scratch(&temp, &first_detached).exists());
    assert_eq!(run_state(&temp, &second_detached), "cancelled");
    assert_eq!(
        stopped_by(&temp, &second_detached).as_deref(),
        Some("restart")
    );
    for parent in [&first, &second] {
        assert_eq!(run_state(&temp, parent), "succeeded");
        assert_eq!(settled(&temp, parent), [row("hand", "handed_off", None)]);
    }
    let again = request_word(&temp, &running, TOP, "b", "top-3").await;
    assert_eq!(client.wait_for_run(&again).await["state"], "succeeded");
    let deduplicated: (String, Option<String>, Option<String>) = db(&temp)
        .query_row(
            "SELECT settled, reason, duplicate_of_run_id FROM flow_steps
             WHERE flow_run_id = ?1 AND step = 'hand'",
            [&again],
            |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
        )
        .unwrap();
    assert_eq!(
        deduplicated,
        (
            "skipped".to_owned(),
            Some("deduplicated".to_owned()),
            Some(second_detached)
        )
    );
    release(&temp, "go-a");
    running.stop().await;
}

/// `spec/storage/transactions.md`, recover, and `spec/policy/dispatch.md`, recovery: a detached
/// flow parked on its poll between attempts when the runtime stops, after its parent ended, is
/// left `running` by the restart as any flow's run is, and resumes as a flow of its own. Its
/// requester is read back from its parent's rows, its poll's next attempt runs when its park
/// ends, and its next step receives its own scratch folder and its own run ID; it ends
/// `succeeded`, and its parent stays as it ended.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_detached_flow_parked_across_a_restart_resumes_as_a_flow_of_its_own() {
    let temp = Temp::new();
    let mut store = temp.open_store();
    temp.register_root(&mut store);
    let poll = approve(&temp, &mut store, "poll", &polled(&temp, "3501", 2), None);
    let watch = approve(&temp, &mut store, "watch", &watcher(&temp, "3502"), None);
    top_handing_off(
        &temp,
        &mut store,
        (
            &format!(
                "steps:\n{}{}",
                poll_step("poll", "3501"),
                command_step("watch", "3502", "{input: word}")
            ),
            &[("poll", poll), ("watch", watch)],
        ),
        (&detach(1, 1), Some(grant("hand", SUB))),
        &[],
        OUTLASTING_SECONDS,
    );
    drop(store);

    let (clock, waiter) = (clock(), GateWaiter::new());
    let running = on_clock(&temp, &clock, &waiter, None).await;
    let mut client = local(&temp, &running).await;
    let top = request(&temp, &running).await;
    assert_eq!(client.wait_for_run(&top).await["state"], "succeeded");
    let detached = handed_off_run(&temp, &top, "hand", "[]");
    parked_as(&temp, &detached, &[parked("poll", "next_attempt")]).await;
    running.stop().await;

    // The same clock as before the stop, so the park ends as far off as it did.
    let (clock, waiter) = (parks::clock(), GateWaiter::new());
    let running = on_clock(&temp, &clock, &waiter, None).await;
    let mut client = local(&temp, &running).await;
    assert_eq!(run_state(&temp, &detached), "running");
    assert!(parks(&temp, &detached).contains(&parked("poll", "next_attempt")));
    waiter.armed_at(NOW_MS + 10_000).await;
    advance(&clock, &waiter, 10_000);
    assert_eq!(
        written(&temp, "seen-hi").await,
        format!("{}|{detached}", scratch(&temp, &detached).display())
    );
    assert!(scratch(&temp, &detached).is_dir());
    release(&temp, "go-hi");
    assert_eq!(ended_state(&temp, &detached).await, "succeeded");
    assert_eq!(
        settled(&temp, &detached),
        [row("poll", "ran", None), row("watch", "ran", None)]
    );
    scratch_removed(&temp, &detached).await;
    let record = status(&mut client, &detached).await;
    assert_eq!(record["parent"]["detached"], true);
    assert_eq!(record["flow"]["stop"], Value::Null);
    assert_eq!(run_state(&temp, &top), "succeeded");
    assert_eq!(settled(&temp, &top), [row("hand", "handed_off", None)]);
    running.stop().await;
}

/// `spec/protocol/operations.md`, detached runs: a detached `flow` step with `person: offer`
/// offers its sub-flow, whatever its caps, and the offer holds the hand-off's key, so the same
/// key handed off again is deduplicated against the offer. No sub-flow runs.
#[tokio::test]
async fn a_detached_flow_step_with_person_offer_offers_its_sub_flow_under_its_key() {
    let temp = Temp::new();
    let mut store = temp.open_store();
    temp.register_root(&mut store);
    let say_pin = approve(&temp, &mut store, "say", &say("3201"), None);
    top_handing_off(
        &temp,
        &mut store,
        (
            &format!("steps:\n{}", command_step("say", "3201", "{input: word}")),
            &[("say", say_pin)],
        ),
        (&format!("    person: offer\n{}", detach(1, 1)), None),
        &[],
        OUTLASTING_SECONDS,
    );
    drop(store);
    let running = start(temp.config()).await.unwrap();
    let mut client = local(&temp, &running).await;
    let top = request(&temp, &running).await;
    assert_eq!(client.wait_for_run(&top).await["state"], "succeeded");
    assert_eq!(
        settled(&temp, &top),
        [row("hand", "offered", Some("person_offer"))]
    );
    let (offer_id, command_id, key, state): (String, String, String, String) = db(&temp)
        .query_row(
            "SELECT offer_id, command_id, dedupe_key, state FROM offers WHERE flow_run_id = ?1",
            [&top],
            |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?)),
        )
        .unwrap();
    assert_eq!(
        (command_id.as_str(), key.as_str(), state.as_str()),
        (SUB, "\"hi\"", "open")
    );
    assert_eq!(
        flow_result(&temp, &top)["steps"]["hand"]["inputs"],
        json!({"word": "hi"})
    );
    let again = request_as(&temp, &running, TOP, "top-2").await;
    assert_eq!(client.wait_for_run(&again).await["state"], "succeeded");
    let duplicate_of: Option<String> = db(&temp)
        .query_row(
            "SELECT duplicate_of_offer_id FROM flow_steps WHERE flow_run_id = ?1 AND step = 'hand'",
            [&again],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(duplicate_of, Some(offer_id));
    let sub_runs: i64 = db(&temp)
        .query_row(
            "SELECT count(*) FROM runs WHERE command_id = ?1",
            [SUB],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(sub_runs, 0);
    running.stop().await;
}

/// The shape of an hourly triage: `triage` lists the open issues, then fans out over them,
/// handing each off to the sub-flow `fix-issue` keyed by the issue, at most 3 live and 6 a day,
/// and offering the rest (`ARCHITECTURE.md` §3.10, §4.9 and §10.2; `spec/protocol/operations.md`,
/// detached runs). Each run of `triage` is requested as the hour's would be, with the issues
/// `list` reads that hour.
///
/// - The first hour lists five issues: three are handed off and run at once, each a flow of its
///   own, and the other two are offered over `max_live`.
/// - The second hour lists an issue whose fix still runs and one whose offer is open, both
///   deduplicated against what holds their key; two new issues are handed off, waiting behind the
///   fix still running, and a third is offered over `max_live`.
/// - The third hour, with every fix ended, deduplicates the issue whose offer is open, hands off
///   the sixth issue of the day and offers the next over `max_per_day`.
/// - The person then takes I-4's offer: the fix runs as a flow of its own for the app, and the
///   next run listing I-4 deduplicates it against the taken offer, which holds its key.
///
/// No item is ever dropped: every listed issue is handed off, deduplicated or offered, and every
/// triage run ends `succeeded` without waiting for a fix.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn an_hourly_triage_hands_each_issue_off_within_its_caps_and_offers_the_rest() {
    let temp = Temp::new();
    let mut store = temp.open_store();
    temp.register_root(&mut store);
    let issues = base(&temp).join("issues.json");
    let list = approve(
        &temp,
        &mut store,
        "list",
        &work(
            "3301",
            "list",
            "outputs:\n  type: object\n  required: [issues]\n  properties:\n    issues: {type: array, maxItems: 16, items: {type: string, maxLength: 16}}\n",
            &format!(
                "printf '{{\"overcoil_result\": 3, \"status\": \"complete\", \"outputs\": {{\"issues\": %s}}}}' \"$(cat '{}')\" > \"$OC_RESULT\"",
                issues.display()
            ),
        ),
        None,
    );
    let watch = approve(&temp, &mut store, "watch", &watcher(&temp, "3302"), None);
    // The person lets the fixes' command run beside itself, so each fix runs at once.
    store
        .append(
            Payload::CommandSettings(CommandSettings {
                allow_parallel_runs: true,
                command_id: watch.command_id.clone(),
            }),
            NOW_MS,
        )
        .unwrap();
    let fix_issue = approve(
        &temp,
        &mut store,
        "fix-issue",
        &flow(
            SUB,
            "fix-issue",
            OUTLASTING_SECONDS,
            &format!(
                "steps:\n{}",
                command_step("attempt", "3302", "{input: word}")
            ),
        ),
        Some((
            vec![watch.clone()],
            vec![grant("attempt", &watch.command_id)],
        )),
    );
    let block = format!(
        "steps:\n  - id: list\n    command: {{id: \"{}\"}}\n    inputs: {{word: {{input: word}}}}\n  \
         - id: fix\n    for_each: {{over: {{from: list, output: /issues}}, as: issue, max_items: 16}}\n    \
         flow: {{id: \"{SUB}\"}}\n    inputs: {{word: {{each: issue, path: \"\"}}}}\n    \
         detach: {{dedupe_key: {{each: issue, path: \"\"}}, max_live: 3, max_per_day: 6}}\n",
        list.command_id
    );
    approve(
        &temp,
        &mut store,
        "triage",
        &flow(TOP, "triage", OUTLASTING_SECONDS, &block),
        Some((
            vec![list.clone(), fix_issue],
            vec![grant("list", &list.command_id), grant("fix", SUB)],
        )),
    );
    drop(store);
    // A clock that stands still, so every hour's hand-offs count against one day.
    let clock = Arc::new(FakeClock(AtomicI64::new(NOW_MS)));
    let running = start(temp.config_with(FakeVerifier::accepting(), clock))
        .await
        .unwrap();
    let mut client = local(&temp, &running).await;
    let hour = |listed: &[&str]| {
        std::fs::write(&issues, serde_json::to_vec(&json!(listed)).unwrap()).unwrap();
    };
    let settles = |items: &[(&str, Option<&str>)]| -> Vec<(String, Option<String>)> {
        items
            .iter()
            .map(|(settled, reason)| ((*settled).to_owned(), reason.map(str::to_owned)))
            .collect()
    };
    let read = |run_id: &str| -> Vec<(String, Option<String>)> {
        items(&temp, run_id, "fix")
            .into_iter()
            .map(|(_, settled, reason, _)| (settled, reason))
            .collect()
    };

    // The first hour: three fixes run at once, and the rest are offered over `max_live`.
    hour(&["I-1", "I-2", "I-3", "I-4", "I-5"]);
    let first = request_word(&temp, &running, TOP, "h1", "hour-1").await;
    assert_eq!(client.wait_for_run(&first).await["state"], "succeeded");
    assert_eq!(
        read(&first),
        settles(&[
            ("handed_off", None),
            ("handed_off", None),
            ("handed_off", None),
            ("offered", Some("live_cap")),
            ("offered", Some("live_cap")),
        ])
    );
    let fixes: Vec<String> = (0..3)
        .map(|index| handed_off_run(&temp, &first, "fix", &format!("[{index}]")))
        .collect();
    for (fix, issue) in fixes.iter().zip(["I-1", "I-2", "I-3"]) {
        assert_eq!(
            written(&temp, &format!("seen-{issue}")).await,
            format!("{}|{fix}", scratch(&temp, fix).display())
        );
    }
    let offered: Vec<(String, String)> = {
        let db = db(&temp);
        let mut statement = db
            .prepare(
                "SELECT dedupe_key, state FROM offers WHERE flow_run_id = ?1 ORDER BY items_json",
            )
            .unwrap();
        statement
            .query_map([&first], |row| Ok((row.get(0)?, row.get(1)?)))
            .unwrap()
            .collect::<Result<_, _>>()
            .unwrap()
    };
    assert_eq!(
        offered,
        [
            ("\"I-4\"".to_owned(), "open".to_owned()),
            ("\"I-5\"".to_owned(), "open".to_owned())
        ]
    );
    release(&temp, "go-I-1");
    release(&temp, "go-I-2");
    for fix in &fixes[..2] {
        assert_eq!(ended_state(&temp, fix).await, "succeeded");
    }

    // The second hour: I-3 is still being fixed and I-4's offer is open, so both are
    // deduplicated; I-6 and I-7 are handed off beside the fix still live, and I-8 is offered.
    hour(&["I-3", "I-4", "I-6", "I-7", "I-8"]);
    let second = request_word(&temp, &running, TOP, "h2", "hour-2").await;
    assert_eq!(client.wait_for_run(&second).await["state"], "succeeded");
    let holders: Vec<Option<String>> = items(&temp, &second, "fix")
        .into_iter()
        .map(|(_, _, _, holder)| holder)
        .collect();
    let i4_offer: String = db(&temp)
        .query_row(
            "SELECT offer_id FROM offers WHERE dedupe_key = '\"I-4\"'",
            [],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(
        read(&second),
        settles(&[
            ("skipped", Some("deduplicated")),
            ("skipped", Some("deduplicated")),
            ("handed_off", None),
            ("handed_off", None),
            ("offered", Some("live_cap")),
        ])
    );
    assert_eq!(
        holders,
        [
            Some(fixes[2].clone()),
            Some(i4_offer.clone()),
            None,
            None,
            None
        ]
    );
    let later: Vec<String> = (2..4)
        .map(|index| handed_off_run(&temp, &second, "fix", &format!("[{index}]")))
        .collect();
    for fix in &later {
        assert_eq!(run_state(&temp, fix), "queued");
    }
    release(&temp, "go-I-3");
    release(&temp, "go-I-6");
    release(&temp, "go-I-7");
    for fix in fixes[2..].iter().chain(&later) {
        assert_eq!(ended_state(&temp, fix).await, "succeeded");
    }

    // The third hour: I-8's offer is open, I-9 is the day's sixth hand-off, and I-10 is offered
    // over `max_per_day`.
    hour(&["I-8", "I-9", "I-10"]);
    let third = request_word(&temp, &running, TOP, "h3", "hour-3").await;
    assert_eq!(client.wait_for_run(&third).await["state"], "succeeded");
    assert_eq!(
        read(&third),
        settles(&[
            ("skipped", Some("deduplicated")),
            ("handed_off", None),
            ("offered", Some("daily_cap")),
        ])
    );
    let last = handed_off_run(&temp, &third, "fix", "[1]");
    written(&temp, "seen-I-9").await;
    release(&temp, "go-I-9");
    assert_eq!(ended_state(&temp, &last).await, "succeeded");

    // Every fix is listed for the person who asked for the triage, under its own run.
    let listed = history(&mut client).await;
    for fix in fixes.iter().chain(&later).chain([&last]) {
        assert!(listed.contains(&json!(fix)), "{fix}: {listed:?}");
    }
    let open: i64 = db(&temp)
        .query_row(
            "SELECT count(*) FROM offers WHERE state = 'open'",
            [],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(open, 4, "I-4, I-5, I-8 and I-10 wait for the person");

    // The person takes I-4's offer: its fix runs as a flow of its own for the app, and the taken
    // offer holds I-4's key, so the next run listing I-4 hands nothing off.
    let mut app = app(&running).await;
    let taken = app
        .call(
            "decision.take_offer",
            json!({"offer_id": i4_offer, "sensitive_inputs": {}}),
            None,
        )
        .await;
    assert!(taken.ok, "{:?}", taken.error);
    let taken_run = taken.result.unwrap()["run_id"].as_str().unwrap().to_owned();
    assert_eq!(
        written(&temp, "seen-I-4").await,
        format!("{}|{taken_run}", scratch(&temp, &taken_run).display())
    );
    release(&temp, "go-I-4");
    assert_eq!(app.wait_for_run(&taken_run).await["state"], "succeeded");
    let shown = status(&mut app, &taken_run).await;
    assert_eq!(shown["command"]["id"], SUB);
    assert_eq!(shown["requested_by"]["principal_kind"], "app");
    assert!(
        shown.get("parent").is_none(),
        "a taken fix is no detached flow"
    );
    assert_eq!(shown["offer"]["run_id"], json!(first));
    hour(&["I-4"]);
    let fourth = request_word(&temp, &running, TOP, "h4", "hour-4").await;
    assert_eq!(client.wait_for_run(&fourth).await["state"], "succeeded");
    assert_eq!(
        items(&temp, &fourth, "fix")
            .into_iter()
            .map(|(_, settled, reason, holder)| (settled, reason, holder))
            .collect::<Vec<_>>(),
        [(
            "skipped".to_owned(),
            Some("deduplicated".to_owned()),
            Some(i4_offer)
        )]
    );
    running.stop().await;
}

/// `spec/policy/decisions.md`, draining: a drain answered while the executor's pass moves a
/// running flow on leaves the sub-flow's run it claimed `queued`. The pass that passes the
/// parent's boundary claims the sub-flow's step and is held at its next read of the flow's clock,
/// before the sub-flow's boundary; the runtime drains, and once the pass goes on and ends, the
/// sub-flow's run has not passed its boundary.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_drain_answered_during_a_pass_starts_no_sub_flow() {
    use overcoil_runtime::clock::Waiter;

    let temp = Temp::new();
    let mut store = temp.open_store();
    temp.register_root(&mut store);
    let say_pin = approve(&temp, &mut store, "say", &say("0901"), None);
    top_over_sub(
        &temp,
        &mut store,
        &format!("steps:\n{}", command_step("say", "0901", "{input: word}")),
        &[("say", say_pin)],
        &[],
        OUTLASTING_SECONDS,
    );
    drop(store);

    let clock = HeldClock::at(NOW_MS);
    let waiter = GateWaiter::new();
    let mut config = temp.config_with(FakeVerifier::accepting(), clock.clone());
    config.waiter = waiter.clone();
    let running = start(config).await.unwrap();
    let mut app = app(&running).await;
    // The scheduler armed its waiter as it started; the parent's boundary nudges it in the pass
    // under test, whose end its next evaluation waits for.
    waiter.armed_after(0).await;
    let arms = waiter.arms();

    let held = clock.hold_while_queued(&temp, SUB);
    let top = request(&temp, &running).await;
    held.read_waits().await;
    let drained = app.call("decision.drain", json!({}), None).await;
    assert!(drained.ok, "{:?}", drained.error);
    held.release();
    waiter.nudge();
    waiter.armed_after(arms).await;

    let runs = step_runs(&temp, &top);
    assert_eq!(runs.len(), 1);
    let (step, sub, state) = &runs[0];
    assert_eq!((step.as_str(), state.as_str()), ("inner", "queued"));
    assert!(!past_boundary(&temp, sub));
    running.stop().await;
}

/// `spec/policy/decisions.md`, draining: from the drain's answer on the runtime takes no runs,
/// so a move of a flow under way when the drain comes claims no sub-flow's run. Two `flow` steps
/// that run side by side under the flow's `max_parallel` both wait to be claimed; the pass claims the first and is held at its
/// next read of the flow's clock, in the move that would claim the second. The runtime drains,
/// and once the pass goes on and ends, only the first step has a run, still `queued`.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_drain_answered_during_a_move_claims_no_sub_flow() {
    use overcoil_runtime::clock::Waiter;

    let temp = Temp::new();
    let mut store = temp.open_store();
    temp.register_root(&mut store);
    let say_pin = approve(&temp, &mut store, "say", &say("0901"), None);
    let beside = flow_id(1);
    let sub_block = format!("steps:\n{}", command_step("say", "0901", "{input: word}"));
    let mut sub_pins = Vec::new();
    for (id, name) in [(SUB, "sub"), (beside.as_str(), "beside")] {
        sub_pins.push(approve(
            &temp,
            &mut store,
            name,
            &flow(id, name, OUTLASTING_SECONDS, &sub_block),
            Some((
                vec![say_pin.clone()],
                vec![grant("say", &say_pin.command_id)],
            )),
        ));
    }
    let block = format!(
        "steps:\n{}{}    needs: []\n",
        flow_step("inner", SUB, "{input: word}"),
        flow_step("again", &beside, "{input: word}"),
    );
    let side_by_side = String::from_utf8(flow(TOP, "top", OUTLASTING_SECONDS, &block))
        .unwrap()
        .replace(
            &format!("timeout_seconds: {OUTLASTING_SECONDS}\n"),
            &format!("timeout_seconds: {OUTLASTING_SECONDS}\nmax_parallel: 2\n"),
        );
    approve(
        &temp,
        &mut store,
        "top",
        side_by_side.as_bytes(),
        Some((sub_pins, vec![grant("inner", SUB), grant("again", &beside)])),
    );
    drop(store);

    let clock = HeldClock::at(NOW_MS);
    let waiter = GateWaiter::new();
    let mut config = temp.config_with(FakeVerifier::accepting(), clock.clone());
    config.waiter = waiter.clone();
    let running = start(config).await.unwrap();
    let mut app = app(&running).await;
    // The scheduler armed its waiter as it started; the parent's boundary nudges it in the pass
    // under test, whose end its next evaluation waits for.
    waiter.armed_after(0).await;
    let arms = waiter.arms();

    let held = clock.hold_while_queued(&temp, SUB);
    let top = request(&temp, &running).await;
    held.read_waits().await;
    let drained = app.call("decision.drain", json!({}), None).await;
    assert!(drained.ok, "{:?}", drained.error);
    held.release();
    waiter.nudge();
    waiter.armed_after(arms).await;

    let runs = step_runs(&temp, &top);
    assert_eq!(runs.len(), 1, "{runs:?}");
    let (step, sub, state) = &runs[0];
    assert_eq!((step.as_str(), state.as_str()), ("inner", "queued"));
    assert!(!past_boundary(&temp, sub));
    running.stop().await;
}

/// A sub-flow's poll whose later attempt waits for a place when the parent's deadline passes
/// ends with that deadline (`spec/storage/transactions.md`, flow.deadline), written on the
/// sub-flow's rows: the poll's run `timed_out` with `stopped_by` `flow_deadline` and no
/// cancellation before dispatch, since its first attempt dispatched. The one place is held by a
/// run outside the flows, so the attempt claimed at the poll's next instant still waits.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_sub_flows_poll_waiting_for_a_place_times_out_with_its_parent() {
    let temp = Temp::new();
    let mut store = temp.open_store();
    temp.register_root(&mut store);
    let watch = approve(&temp, &mut store, "watch", &polled(&temp, "0911", 2), None);
    approve(
        &temp,
        &mut store,
        "held",
        &held(&temp, "0912", "held", "go"),
        None,
    );
    top_over_sub(
        &temp,
        &mut store,
        &format!("steps:\n{}", poll_step("watch", "0911")),
        &[("watch", watch)],
        &[],
        15,
    );
    drop(store);

    let (clock, waiter) = (parks::clock(), GateWaiter::new());
    let mut config = temp.config_with(FakeVerifier::accepting(), clock.clone());
    config.waiter = waiter.clone();
    config.limits = overcoil_runtime::gates::Limits {
        running: 1,
        ..overcoil_runtime::gates::Limits::default()
    };
    let running = start(config).await.unwrap();
    let mut client = local(&temp, &running).await;
    let top = request(&temp, &running).await;
    let sub = sub_flow_run(&temp, &top, "inner").await;
    parked_as(&temp, &sub, &[parked("watch", "next_attempt")]).await;
    let poll = step_runs(&temp, &sub)[0].1.clone();
    let holding = request_command(&mut client, "held", "o-1").await;
    // Each wait reads a watch of its own, silent past `BOUND` only when the runtime is stuck.
    let mut watching = local(&temp, &running).await;
    let watched = watching
        .call("run.watch", json!({"run_id": holding}), None)
        .await;
    assert!(watched.ok, "{:?}", watched.error);
    if watched.result.unwrap()["state"] != "running" {
        loop {
            let event = watching.next_object_within(BOUND).await.expect("an event");
            assert_ne!(event["event"], "subscription.ended", "the held run ended");
            if event["event"] == "run.state" && event["data"]["state"] == "running" {
                break;
            }
        }
    }

    // The sub-flow's watch reports the poll's row active again once its next attempt is claimed.
    let mut watching = local(&temp, &running).await;
    let watched = watching
        .call("run.watch", json!({"run_id": sub}), None)
        .await;
    assert!(watched.ok, "{:?}", watched.error);
    advance(&clock, &waiter, 10_000);
    loop {
        let event = watching.next_object_within(BOUND).await.expect("an event");
        assert_ne!(event["event"], "subscription.ended", "the sub-flow ended");
        let row = &event["data"]["row"];
        if event["event"] == "run.step" && row["step"] == "watch" && row["lane"] == "active" {
            break;
        }
    }
    assert_eq!(
        attempts(&temp, &poll),
        [(1, Some(false)), (2, None)],
        "the attempt waits for the place"
    );
    // The pass that claimed the attempt goes on to its boundary at the same instant, so the
    // deadline is due only for the passes after it.
    waiter.passes_ended().await;

    advance(&clock, &waiter, 5_000);
    assert_eq!(client.wait_for_run(&top).await["state"], "timed_out");
    assert_eq!(run_state(&temp, &sub), "timed_out");
    assert_eq!(run_state(&temp, &poll), "timed_out");
    assert_eq!(stopped_by(&temp, &poll).as_deref(), Some("flow_deadline"));
    let before_dispatch: Option<bool> = db(&temp)
        .query_row(
            "SELECT cancel_before_dispatch FROM runs WHERE run_id = ?1",
            [&poll],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(before_dispatch, None, "the poll's run dispatched");

    release(&temp, "go");
    assert_eq!(client.wait_for_run(&holding).await["state"], "succeeded");
    running.stop().await;
}
