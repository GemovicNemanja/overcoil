//! Polls and retries with a real runtime (`spec/format/flows.md`, polls and retries;
//! `spec/results/flows.md`; `spec/storage/transactions.md`, step.claim, step.finish and
//! park.end): a poll runs its child again under its one run until its `until` holds over an
//! attempt's outputs, failing at once on a failed attempt and once its `max_seconds` passed, and
//! holds no process and no running slot between attempts, its later attempt taking a freed slot
//! at its claim's turn among the queued runs; a retry runs its child again as a run
//! of its own after a run ended in a state it lists; a stop or the deadline of the flow fails
//! a step between its attempts; and a flow parked between attempts resumes after a restart.
//! Time passes on a clock the test moves, and the test waits for a park through the deadline
//! the scheduler arms its waiter with, which the coordinator's park makes the next flow wake.

#![cfg(debug_assertions)]

use crate::support;

use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicI64, AtomicU32, Ordering};

use serde_json::{Map, Value, json};

use overcoil_format::{Document, Risk, parse_document};
use overcoil_runtime::clock::Waiter;
use overcoil_runtime::serve::{Running, start};
use overcoil_store::invocation::{BoundInputs, BoundValue, MixedKind, MixedScope, Scope};
use overcoil_store::open::Store;
use overcoil_store::policy::{
    Admission, ChildPin, FlowAdmission, Payload, Policy, StepGrant, UnattendedVerdict,
};
use support::{
    BOUND, Client, FakeClock, FakeVerifier, GateWaiter, NOW_MS, Temp, outlasting, variant,
};

const FLOW: &str = "ac6d5b7f-2a8e-4d4f-b1b2-6e7f8091a2d1";

#[cfg(test)]
mod helpers {
    use super::*;

    pub fn child_id(suffix: &str) -> String {
        format!("4b3a2c1d-0e9f-4a8b-9c7d-6e5f4a3b{suffix}")
    }

    /// The folder beside the support directory the children keep their counters in.
    pub fn base(temp: &Temp) -> PathBuf {
        temp.support.parent().unwrap().to_path_buf()
    }

    /// A version 2 work command polled for `done`: each attempt counts itself in a file of its
    /// own, prints `attempt <n>`, writes the artifact `attempt-<n>.txt` and names it as its
    /// deliverable, and reports `done` from attempt `done_at` on and its `count`; attempt
    /// `fail_at` exits 1 instead.
    pub fn polled(temp: &Temp, suffix: &str, done_at: u32, fail_at: Option<u32>) -> Vec<u8> {
        polled_child(
            suffix,
            30,
            "    default: plain\n",
            &polled_script(temp, suffix, done_at, fail_at),
        )
    }

    /// What a [`polled`] child runs.
    pub fn polled_script(temp: &Temp, suffix: &str, done_at: u32, fail_at: Option<u32>) -> String {
        let counter = base(temp).join(format!("count-{suffix}"));
        let fail = fail_at.map_or(String::new(), |at| {
            format!("if [ $n -eq {at} ]; then exit 1; fi; ")
        });
        format!(
            "n=$(cat '{counter}' 2>/dev/null || echo 0); n=$((n+1)); echo $n > '{counter}'; \
             echo \"attempt $n\"; {fail}\
             printf 'note %s' $n > \"$OC_ARTIFACT_DIR/attempt-$n.txt\"; \
             if [ $n -ge {done_at} ]; then d=true; else d=false; fi; \
             printf '{{\"overcoil_result\": 3, \"status\": \"complete\", \"summary\": \"Attempt %s\", \
             \"deliverables\": [{{\"label\": \"note\", \"path\": \"attempt-%s.txt\"}}], \
             \"outputs\": {{\"done\": %s, \"count\": %s}}}}' $n $n $d $n > \"$OC_RESULT\"",
            counter = counter.display(),
        )
    }

    /// A version 2 work command declaring the outputs `done` and `count` and the text parameter
    /// `tag`, with `tag_rest` the rest of its declaration, that runs `script` under `/bin/sh`
    /// within `timeout_seconds`.
    pub fn polled_child(
        suffix: &str,
        timeout_seconds: u32,
        tag_rest: &str,
        script: &str,
    ) -> Vec<u8> {
        format!(
            "---\novercoil: 2\nid: \"{}\"\nname: watch-{suffix}\ntitle: A polled child\n\
             risk: low\ncwd: '/tmp'\ntimeout_seconds: {timeout_seconds}\nparams:\n  - name: tag\n    \
             type: text\n{tag_rest}outputs:\n  type: object\n  required: [done, count]\n  properties:\n\
             \x20   done: {{type: boolean}}\n    count: {{type: integer}}\n---\n\n# A polled child\n\n\
             Reports whether it is done.\n\n## Run\n\n```argv\n{}\n```\n",
            child_id(suffix),
            serde_json::to_string(&json!(["/bin/sh", "-c", script])).unwrap(),
        )
        .into_bytes()
    }

    /// A version 1 command that counts its runs in a file of its own, writes the artifact
    /// `name` and names it as its deliverable, and exits 1 through run `fail_through`.
    pub fn retried(temp: &Temp, suffix: &str, artifact: &str, fail_through: u32) -> Vec<u8> {
        let counter = base(temp).join(format!("count-{suffix}"));
        let result = json!({
            "overcoil_result": 1,
            "status": "complete",
            "deliverables": [{"path": artifact, "label": artifact}],
        });
        let script = format!(
            "n=$(cat '{counter}' 2>/dev/null || echo 0); n=$((n+1)); echo $n > '{counter}'; \
             printf x > \"$OC_ARTIFACT_DIR/{artifact}\"; printf '%s' '{result}' > \"$OC_RESULT\"; \
             [ $n -gt {fail_through} ]",
            counter = counter.display(),
        );
        variant(
            suffix,
            &format!("retried-{suffix}"),
            &serde_json::to_string(&json!(["/bin/sh", "-c", script])).unwrap(),
        )
    }

    /// A flow with its timeout and its `flow` block, declaring the text parameter `word`.
    pub fn flow(name: &str, timeout_seconds: u32, block: &str) -> Vec<u8> {
        flow_declaring(
            name,
            timeout_seconds,
            "  - name: word\n    type: text\n    default: hello\n",
            block,
        )
    }

    /// A flow with its timeout, the parameters `params` declares and its `flow` block.
    pub fn flow_declaring(name: &str, timeout_seconds: u32, params: &str, block: &str) -> Vec<u8> {
        format!(
            "---\novercoil: 2\nid: \"{FLOW}\"\nname: {name}\ntitle: A flow\nrisk: low\n\
             timeout_seconds: {timeout_seconds}\nparams:\n{params}---\n\n# A flow\n\nRuns its steps.\n\n\
             ## Run\n\n```flow\n{block}```\n"
        )
        .into_bytes()
    }

    /// A step polling the child `suffix` every 10 s for at most `max_seconds`, until `done`.
    pub fn poll_step(name: &str, suffix: &str, max_seconds: u32) -> String {
        format!(
            "  - id: {name}\n    command: {{id: \"{}\"}}\n    poll: {{every_seconds: 10, \
             max_seconds: {max_seconds}, until: {{check: equals, path: /done, value: true}}}}\n",
            child_id(suffix)
        )
    }

    /// A step running the version 1 child `suffix` with `word: hi` and `retry`.
    pub fn retry_step(name: &str, suffix: &str, retry: &str, rest: &str) -> String {
        format!(
            "  - id: {name}\n    command: {{id: \"{}\"}}\n    inputs: {{word: hi}}\n    \
             retry: {retry}\n{rest}",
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

    /// A step's `allow_scoped` grant holding each literal or default exactly.
    pub fn grant(step: &str, suffix: &str, exact: &[(&str, &str)]) -> StepGrant {
        StepGrant {
            command_id: child_id(suffix),
            policy: Policy::AllowScoped,
            scope: Some(MixedScope {
                any_valid: Vec::new(),
                exact: exact
                    .iter()
                    .map(|(name, value)| {
                        ((*name).to_owned(), BoundValue::Text((*value).to_owned()))
                    })
                    .collect::<BoundInputs>(),
                kind: MixedKind::Mixed,
            }),
            step: step.to_owned(),
            target: None,
        }
    }

    /// A runtime on a clock the test moves, with the waiter and the running limit given.
    pub async fn runtime(
        temp: &Temp,
        clock: &Arc<FakeClock>,
        waiter: &Arc<GateWaiter>,
        running: u64,
    ) -> Running {
        let mut config = temp.config_with(FakeVerifier::accepting(), clock.clone());
        config.waiter = waiter.clone();
        config.limits = overcoil_runtime::gates::Limits {
            running,
            ..overcoil_runtime::gates::Limits::default()
        };
        start(config).await.unwrap()
    }

    /// Moves the clock on by `ms` and wakes the scheduler, which evaluates the flows again.
    pub fn advance(clock: &FakeClock, waiter: &GateWaiter, ms: i64) {
        clock.0.fetch_add(ms, Ordering::SeqCst);
        waiter.nudge();
    }

    /// A step run as the tests read it: its step, run, attempt and claim, state and stop.
    pub type StepRun = (String, String, u32, u32, String, Option<String>);

    /// An attempt record: its attempt and claim, dispatch, state and whether `until` held.
    pub type Attempt = (u32, u32, Option<u32>, String, Option<bool>);

    /// An instance: its step, items, lane, settlement, reason and failure.
    pub type InstanceRead = (
        String,
        String,
        String,
        Option<String>,
        Option<String>,
        Option<bool>,
    );

    pub fn db(temp: &Temp) -> rusqlite::Connection {
        temp.db()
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

    /// The flow's step runs in claim order: the step, the run, its attempt and claim, its state
    /// and what stopped it.
    pub fn step_runs(temp: &Temp, flow_run_id: &str) -> Vec<StepRun> {
        let db = db(temp);
        let mut statement = db
            .prepare(
                "SELECT s.step, s.run_id, s.attempt, s.claim, r.state, s.stopped_by
                 FROM flow_step_runs s JOIN runs r ON r.run_id = s.run_id
                 WHERE s.flow_run_id = ?1 ORDER BY r.rowid",
            )
            .unwrap();
        statement
            .query_map([flow_run_id], |row| {
                Ok((
                    row.get(0)?,
                    row.get(1)?,
                    row.get(2)?,
                    row.get(3)?,
                    row.get(4)?,
                    row.get(5)?,
                ))
            })
            .unwrap()
            .collect::<Result<_, _>>()
            .unwrap()
    }

    /// The flow's one step run, as [`step_runs`] reads it.
    pub fn only_run(temp: &Temp, flow_run_id: &str) -> StepRun {
        let runs = step_runs(temp, flow_run_id);
        assert_eq!(runs.len(), 1, "{runs:?}");
        runs.into_iter().next().unwrap()
    }

    /// A poll's attempt records: the attempt and claim, its dispatch, its state and whether its
    /// `until` held.
    pub fn attempts(temp: &Temp, run_id: &str) -> Vec<Attempt> {
        let db = db(temp);
        let mut statement = db
            .prepare(
                "SELECT attempt, claim, dispatch, state, until_held FROM poll_attempts
                 WHERE run_id = ?1 ORDER BY attempt, claim",
            )
            .unwrap();
        statement
            .query_map([run_id], |row| {
                Ok((
                    row.get(0)?,
                    row.get(1)?,
                    row.get(2)?,
                    row.get(3)?,
                    row.get(4)?,
                ))
            })
            .unwrap()
            .collect::<Result<_, _>>()
            .unwrap()
    }

    /// How each instance settled: the step, its items, its lane, settlement, reason and failure.
    pub fn instances(temp: &Temp, flow_run_id: &str) -> Vec<InstanceRead> {
        let db = db(temp);
        let mut statement = db
            .prepare(
                "SELECT step, items_json, lane, settled, reason, failed FROM flow_steps
                 WHERE flow_run_id = ?1 ORDER BY rowid",
            )
            .unwrap();
        statement
            .query_map([flow_run_id], |row| {
                Ok((
                    row.get(0)?,
                    row.get(1)?,
                    row.get(2)?,
                    row.get(3)?,
                    row.get(4)?,
                    row.get(5)?,
                ))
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

    /// The output a run keeps, its chunks joined.
    pub fn output(temp: &Temp, run_id: &str) -> String {
        let db = db(temp);
        let mut statement = db
            .prepare("SELECT data FROM output_chunks WHERE run_id = ?1 AND data IS NOT NULL ORDER BY seq")
            .unwrap();
        let chunks: Vec<Vec<u8>> = statement
            .query_map([run_id], |row| row.get(0))
            .unwrap()
            .collect::<Result<_, _>>()
            .unwrap();
        String::from_utf8(chunks.concat()).unwrap()
    }

    /// Every artifact row: its run, its path and why it was removed.
    pub fn artifacts(temp: &Temp) -> Vec<(String, String, Option<String>)> {
        let db = db(temp);
        let mut statement = db
            .prepare("SELECT run_id, path, removal_reason FROM artifacts ORDER BY run_id, path")
            .unwrap();
        statement
            .query_map([], |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)))
            .unwrap()
            .collect::<Result<_, _>>()
            .unwrap()
    }

    pub async fn local(temp: &Temp, running: &Running) -> Client {
        let mut client = Client::connect(&running.protocol_socket()).await;
        assert!(client.authenticate(&temp.credential()).await.ok);
        client
    }

    /// Requests the flow as the built-in principal, answering its run's ID once it queued.
    pub async fn request(temp: &Temp, running: &Running, request_id: &str) -> String {
        let mut inputs = Map::new();
        inputs.insert("word".to_owned(), Value::from("hi"));
        let (run_id, state) = running
            .request_flow(&temp.credential().principal_id, FLOW, &inputs, request_id)
            .await
            .unwrap();
        assert_eq!(state, "queued");
        run_id
    }

    /// Waits until the run is in `state`, on a watch of its own. A watch that ends first, or is
    /// silent past `BOUND`, which no passing run reaches whatever its processes take, fails the
    /// test.
    pub async fn watched_into(temp: &Temp, running: &Running, run_id: &str, state: &str) {
        let mut watching = local(temp, running).await;
        let watched = watching
            .call(
                "run.watch",
                json!({"run_id": run_id, "include_output": false}),
                None,
            )
            .await;
        assert!(watched.ok, "{:?}", watched.error);
        let mut now = watched.result.unwrap()["state"]
            .as_str()
            .unwrap()
            .to_owned();
        while now != state {
            let event = watching.next_object_within(BOUND).await.expect("an event");
            assert_ne!(
                event["event"], "subscription.ended",
                "{run_id} ended in {now}, never {state}"
            );
            if event["event"] == "run.state" {
                now = event["data"]["state"].as_str().unwrap().to_owned();
            }
        }
    }

    /// The flow's step rows as `run.steps` reports them.
    pub async fn steps(client: &mut Client, flow_run_id: &str) -> Vec<Value> {
        let answered = client
            .call("run.steps", json!({"run_id": flow_run_id}), None)
            .await;
        assert!(answered.ok, "{:?}", answered.error);
        answered.result.unwrap()["items"]
            .as_array()
            .unwrap()
            .clone()
    }

    pub fn time(ms: i64) -> String {
        overcoil_store::instant::to_time(ms)
    }

    pub fn clock() -> Arc<FakeClock> {
        Arc::new(FakeClock(AtomicI64::new(NOW_MS)))
    }
}

use helpers::*;

/// A poll runs its child again under its one run, every 10 s on the flow's clock, until its
/// `until` holds over an attempt's accepted outputs. Between attempts the run is `running` with no
/// process and holds no running slot, so another run takes the only one; its step row is parked
/// on `next_attempt` until the next attempt is due. Each attempt has its own record and
/// dispatch, the run keeps only its last attempt's output, result and artifacts, and the flow's
/// outputs read the last attempt's.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_poll_runs_its_child_again_until_its_until_holds() {
    let temp = Temp::new();
    let mut store = temp.open_store();
    temp.register_root(&mut store);
    let pin = approve(
        &temp,
        &mut store,
        "watch",
        &polled(&temp, "0301", 3, None),
        None,
    );
    approve(
        &temp,
        &mut store,
        "say",
        &variant(
            "0302",
            "say",
            "[\"/usr/bin/printf\", \"%s\", {\"param\": \"word\"}]",
        ),
        None,
    );
    let block = format!(
        "steps:\n{}outputs:\n  count: {{from: watch, output: /count}}\nresult: [watch]\nkeep: [watch]\n",
        poll_step("watch", "0301", 60)
    );
    approve(
        &temp,
        &mut store,
        "flow",
        &flow("polls", 600, &block),
        Some((vec![pin], vec![grant("watch", "0301", &[("tag", "plain")])])),
    );
    drop(store);

    let (clock, waiter) = (clock(), GateWaiter::new());
    let running = runtime(&temp, &clock, &waiter, 1).await;
    let mut client = local(&temp, &running).await;
    let flow_run = request(&temp, &running, "f-1").await;

    waiter.armed_at(NOW_MS + 10_000).await;
    let (step, poll, attempt, claim, state, by) = only_run(&temp, &flow_run);
    assert_eq!(
        (step.as_str(), attempt, claim, state.as_str(), by),
        ("watch", 1, 1, "running", None)
    );
    let rows = steps(&mut client, &flow_run).await;
    assert_eq!(rows[0]["lane"], "parked");
    assert_eq!(
        rows[0]["waiting"],
        json!({"on": "next_attempt", "until": time(NOW_MS + 10_000), "run_ids": []})
    );
    assert_eq!(rows[0]["run_id"], poll.as_str());
    assert_eq!(rows[0]["attempts"].as_array().unwrap().len(), 1);
    assert_eq!(rows[0]["attempts"][0]["until_held"], false);
    assert!(
        !temp
            .support
            .join("runs")
            .join(&poll)
            .join("result.json")
            .exists(),
        "the attempt's result file made way for the next"
    );
    // The poll holds no running slot between its attempts: a run outside the flow takes the one.
    let outside = client
        .call(
            "run.request",
            json!({"command": "say", "inputs": {"word": "hi"}, "expected_schema_digest": null}),
            Some("o-1"),
        )
        .await;
    assert!(outside.ok, "{:?}", outside.error);
    let outside = outside.result.unwrap()["run_id"]
        .as_str()
        .unwrap()
        .to_owned();
    assert_eq!(client.wait_for_run(&outside).await["state"], "succeeded");
    assert_eq!(run_state(&temp, &poll), "running");

    advance(&clock, &waiter, 10_000);
    waiter.armed_at(NOW_MS + 20_000).await;
    advance(&clock, &waiter, 10_000);
    watched_into(&temp, &running, &flow_run, "succeeded").await;

    assert_eq!(
        step_runs(&temp, &flow_run).len(),
        1,
        "every attempt ran under one run"
    );
    assert_eq!(
        attempts(&temp, &poll),
        [
            (1, 1, Some(1), "succeeded".to_owned(), Some(false)),
            (2, 1, Some(2), "succeeded".to_owned(), Some(false)),
            (3, 1, Some(3), "succeeded".to_owned(), Some(true)),
        ]
    );
    assert_eq!(run_state(&temp, &poll), "succeeded");
    assert_eq!(output(&temp, &poll), "attempt 3\n");
    let result = flow_result(&temp, &flow_run);
    assert_eq!(result["outputs"], json!({"count": 3}));
    assert_eq!(result["summary"], "Attempt 3");
    assert_eq!(result["steps"]["watch"]["failed"], false);
    assert_eq!(result["steps"]["watch"]["run_state"], "succeeded");
    assert_eq!(
        artifacts(&temp),
        [(poll.clone(), "attempt-3.txt".to_owned(), None)],
        "only the last attempt's artifacts were admitted, and keep keeps them"
    );
    let rows = steps(&mut client, &flow_run).await;
    let ran: Vec<(&str, Value)> = rows[0]["attempts"]
        .as_array()
        .unwrap()
        .iter()
        .map(|attempt| {
            (
                attempt["run_id"].as_str().unwrap(),
                attempt["until_held"].clone(),
            )
        })
        .collect();
    assert_eq!(
        ran,
        [
            (poll.as_str(), json!(false)),
            (poll.as_str(), json!(false)),
            (poll.as_str(), json!(true)),
        ]
    );
    running.stop().await;
}

/// A step row has no bound on its size: a poll's row lists every attempt record, and each restart
/// that cancels a queued attempt leaves one more, under the next claim. A `run.step` whose frame
/// alone is longer than the session's event budget is never sent, however much the client reads:
/// the watch ends with `event_too_large`, the event taking no `seq`, rather than going on without
/// it. The row is still read with `run.steps`, whose page fits a frame. The test writes the
/// records 40,000 such restarts would leave, beside the running runtime, then lets the next
/// attempt's claim change the row.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_step_row_past_the_event_budget_ends_its_watch_as_too_large() {
    const RESTARTS: u32 = 40_000;
    let temp = Temp::new();
    let mut store = temp.open_store();
    temp.register_root(&mut store);
    let pin = approve(
        &temp,
        &mut store,
        "watch",
        &polled(&temp, "0395", 3, None),
        None,
    );
    let block = format!("steps:\n{}", poll_step("watch", "0395", 600));
    approve(
        &temp,
        &mut store,
        "flow",
        &flow("polls", 900, &block),
        Some((vec![pin], vec![grant("watch", "0395", &[("tag", "plain")])])),
    );
    drop(store);

    let (clock, waiter) = (clock(), GateWaiter::new());
    let running = runtime(&temp, &clock, &waiter, 1).await;
    let mut client = local(&temp, &running).await;
    let flow_run = request(&temp, &running, "f-1").await;
    waiter.armed_at(NOW_MS + 10_000).await;
    let (_, poll, ..) = only_run(&temp, &flow_run);

    let mut watching = local(&temp, &running).await;
    let watched = watching
        .call(
            "run.watch",
            json!({"run_id": flow_run, "include_output": false}),
            None,
        )
        .await;
    assert!(watched.ok, "{:?}", watched.error);
    let subscription = watched.result.unwrap()["subscription_id"].clone();

    // One statement writes every record, so the test holds the store's write lock only as long
    // as SQLite takes to insert them: the runtime's own writes wait for it meanwhile, each for
    // the 5 seconds its connection waits, and a debug build's row-by-row insert from here takes
    // longer than that on a loaded machine.
    let inserted = db(&temp)
        .execute(
            "WITH RECURSIVE claims(claim) AS (
                 SELECT 1 UNION ALL SELECT claim + 1 FROM claims WHERE claim < ?2
             )
             INSERT INTO poll_attempts (run_id, attempt, claim, state, claimed_at, ended_at)
             SELECT ?1, 2, claim, 'cancelled', ?3, ?3 FROM claims",
            rusqlite::params![poll, RESTARTS, NOW_MS],
        )
        .unwrap();
    assert_eq!(inserted, RESTARTS as usize);

    advance(&clock, &waiter, 10_000);
    let mut seq = 0;
    let ended = loop {
        let event = watching.next_object_within(BOUND).await.expect("an event");
        assert_eq!(event["subscription"], subscription);
        seq += 1;
        assert_eq!(event["seq"], seq, "no event was skipped");
        if event["event"] == "subscription.ended" {
            break event;
        }
        assert_ne!(event["event"], "run.ended", "{event:?}");
    };
    assert_eq!(ended["data"]["reason"], "event_too_large");

    let rows = steps(&mut client, &flow_run).await;
    assert_eq!(
        rows[0]["attempts"].as_array().unwrap().len(),
        RESTARTS as usize + 2,
        "the first attempt, the cancelled records and the one the claim queued"
    );
    running.stop().await;
}

/// An attempt that fails fails its poll at once, its run ending with that attempt's outcome, and
/// records no `until_held` when it wrote no outputs; an attempt whose next one would be due once
/// `max_seconds` has passed since the first attempt started, measured on the flow's clock, ends
/// the poll failed though its run succeeded, so no attempt starts past the bound; and under
/// `on_failure: stop` the flow fails.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_poll_fails_on_a_failed_attempt_and_once_its_bound_passed() {
    let temp = Temp::new();
    let mut store = temp.open_store();
    temp.register_root(&mut store);
    let failing = approve(
        &temp,
        &mut store,
        "fails",
        &polled(&temp, "0311", 9, Some(2)),
        None,
    );
    let never = approve(
        &temp,
        &mut store,
        "never",
        &polled(&temp, "0312", 9, None),
        None,
    );
    let block = format!(
        "steps:\n{}    on_failure: continue\n{}",
        poll_step("fails", "0311", 60),
        poll_step("bounded", "0312", 20),
    );
    approve(
        &temp,
        &mut store,
        "flow",
        &flow("bounded", 600, &block),
        Some((
            vec![failing, never],
            vec![
                grant("fails", "0311", &[("tag", "plain")]),
                grant("bounded", "0312", &[("tag", "plain")]),
            ],
        )),
    );
    drop(store);

    let (clock, waiter) = (clock(), GateWaiter::new());
    let running = runtime(&temp, &clock, &waiter, 4).await;
    let flow_run = request(&temp, &running, "f-1").await;
    waiter.armed_at(NOW_MS + 10_000).await;
    advance(&clock, &waiter, 10_000);
    // The second attempt of `fails` exits 1, so `bounded` begins and parks.
    waiter.armed_at(NOW_MS + 20_000).await;
    advance(&clock, &waiter, 10_000);
    watched_into(&temp, &running, &flow_run, "failed").await;

    let runs = step_runs(&temp, &flow_run);
    let (fails, bounded) = (&runs[0].1, &runs[1].1);
    assert_eq!(
        attempts(&temp, fails),
        [
            (1, 1, Some(1), "succeeded".to_owned(), Some(false)),
            (2, 1, Some(2), "failed".to_owned(), None),
        ]
    );
    assert_eq!(run_state(&temp, fails), "failed");
    assert_eq!(
        attempts(&temp, bounded)
            .iter()
            .map(|attempt| attempt.4)
            .collect::<Vec<_>>(),
        [Some(false), Some(false)],
        "attempts at 10 s and 20 s; the next would be due at 30 s, 20 s after the first started"
    );
    assert_eq!(run_state(&temp, bounded), "succeeded");
    let result = flow_result(&temp, &flow_run);
    assert_eq!(result["state"], "failed");
    assert_eq!(result["continued_past_failure"], true);
    for step in ["fails", "bounded"] {
        assert_eq!(result["steps"][step]["failed"], true, "{step}");
    }
    running.stop().await;
}

/// A poll between its attempts holds no process, so a stop of its flow ends its run at once and
/// fails its step: a cancellation ends the run `cancelled` and the flow `cancelled`, and the
/// flow's deadline ends the run `timed_out` and the flow `timed_out`.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_poll_between_attempts_fails_when_its_flow_stops_or_ends() {
    for (stop, run_state_after, flow_state, stopped_by) in [
        ("cancel", "cancelled", "cancelled", "cancellation"),
        ("deadline", "timed_out", "timed_out", "flow_deadline"),
    ] {
        let temp = Temp::new();
        let mut store = temp.open_store();
        temp.register_root(&mut store);
        let pin = approve(
            &temp,
            &mut store,
            "watch",
            &polled(&temp, "0321", 9, None),
            None,
        );
        approve(
            &temp,
            &mut store,
            "flow",
            &flow(
                "stopped",
                15,
                &format!("steps:\n{}", poll_step("watch", "0321", 60)),
            ),
            Some((vec![pin], vec![grant("watch", "0321", &[("tag", "plain")])])),
        );
        drop(store);

        let (clock, waiter) = (clock(), GateWaiter::new());
        let running = runtime(&temp, &clock, &waiter, 4).await;
        let mut client = local(&temp, &running).await;
        let flow_run = request(&temp, &running, "f-1").await;
        waiter.armed_at(NOW_MS + 10_000).await;
        let poll = step_runs(&temp, &flow_run)[0].1.clone();
        if stop == "cancel" {
            let cancelled = client
                .call("run.cancel", json!({"run_id": flow_run}), None)
                .await;
            assert!(cancelled.ok, "{:?}", cancelled.error);
        } else {
            // Past the deadline and the park's end at once: the deadline is read first.
            advance(&clock, &waiter, 15_000);
        }
        watched_into(&temp, &running, &flow_run, flow_state).await;
        let (_, _, attempt, claim, state, by) = only_run(&temp, &flow_run);
        assert_eq!(
            (attempt, claim, state.as_str(), by.as_deref()),
            (1, 1, run_state_after, Some(stopped_by)),
            "{stop}"
        );
        assert_eq!(
            attempts(&temp, &poll).len(),
            1,
            "{stop}: no attempt after the stop"
        );
        assert_eq!(
            instances(&temp, &flow_run)[0],
            (
                "watch".to_owned(),
                "[]".to_owned(),
                "settled".to_owned(),
                Some("ran".to_owned()),
                None,
                Some(true)
            ),
            "{stop}"
        );
        running.stop().await;
    }
}

/// A retry runs its child again as a run of its own, the next attempt with claim 1, after a run
/// ended in a state it lists, up to `attempts` more times; a run that ended in a state it doesn't
/// list is not retried. The step's settlement and the flow read its last attempt.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_retry_runs_its_child_again_after_a_state_it_lists() {
    let temp = Temp::new();
    let mut store = temp.open_store();
    temp.register_root(&mut store);
    let flaky = approve(
        &temp,
        &mut store,
        "flaky",
        &retried(&temp, "0331", "a.txt", 1),
        None,
    );
    let broken = approve(
        &temp,
        &mut store,
        "broken",
        &retried(&temp, "0332", "b.txt", 9),
        None,
    );
    let unlisted = approve(
        &temp,
        &mut store,
        "unlisted",
        &retried(&temp, "0333", "c.txt", 9),
        None,
    );
    let block = format!(
        "steps:\n{}{}{}",
        retry_step(
            "flaky",
            "0331",
            "{attempts: 2, states: [failed]}",
            "    on_failure: continue\n"
        ),
        retry_step(
            "broken",
            "0332",
            "{attempts: 2, states: [failed, timed_out]}",
            "    on_failure: continue\n"
        ),
        retry_step(
            "unlisted",
            "0333",
            "{attempts: 3, states: [timed_out]}",
            "    on_failure: continue\n"
        ),
    );
    approve(
        &temp,
        &mut store,
        "flow",
        &flow("retries", 600, &block),
        Some((
            vec![flaky, broken, unlisted],
            vec![
                grant("flaky", "0331", &[("word", "hi")]),
                grant("broken", "0332", &[("word", "hi")]),
                grant("unlisted", "0333", &[("word", "hi")]),
            ],
        )),
    );
    drop(store);

    let (clock, waiter) = (clock(), GateWaiter::new());
    let running = runtime(&temp, &clock, &waiter, 4).await;
    let flow_run = request(&temp, &running, "f-1").await;
    watched_into(&temp, &running, &flow_run, "succeeded").await;

    let identities: Vec<(String, u32, u32, String)> = step_runs(&temp, &flow_run)
        .into_iter()
        .map(|(step, _, attempt, claim, state, _)| (step, attempt, claim, state))
        .collect();
    let at = |step: &str, attempt, state: &str| (step.to_owned(), attempt, 1, state.to_owned());
    assert_eq!(
        identities,
        [
            at("flaky", 1, "failed"),
            at("flaky", 2, "succeeded"),
            at("broken", 1, "failed"),
            at("broken", 2, "failed"),
            at("broken", 3, "failed"),
            at("unlisted", 1, "failed"),
        ]
    );
    let result = flow_result(&temp, &flow_run);
    assert_eq!(result["steps"]["flaky"]["failed"], false);
    assert_eq!(result["steps"]["flaky"]["run_state"], "succeeded");
    for step in ["broken", "unlisted"] {
        assert_eq!(result["steps"][step]["failed"], true, "{step}");
        assert_eq!(result["steps"][step]["run_state"], "failed", "{step}");
    }
    assert_eq!(result["continued_past_failure"], true);
    running.stop().await;
}

/// The `keep.json` case of a kept fan-out step and a kept retried step, with the retry after a
/// delay: the instance parks on `next_attempt` until the delay passed on the flow's clock, its
/// next attempt is a run of its own, and when the flow ends every item's deliverables and only
/// the last attempt's are kept, every other artifact removed with `flow_ended`.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn keep_keeps_every_item_and_only_the_last_attempt() {
    let manifest = overcoil_fixtures::Manifest::load("results", "keep").unwrap();
    let case = manifest
        .cases
        .iter()
        .find(|case| case.name == "every-item-and-the-last-attempt")
        .unwrap();
    let input = &case.input().unwrap()["json"];
    let expected = case.expected().unwrap();
    // The case's runs: two items of `check`, then two attempts of `publish`.
    let runs = input["runs"].as_array().unwrap();
    let shape: Vec<(&str, &str)> = runs
        .iter()
        .map(|run| (run["step"].as_str().unwrap(), run["kind"].as_str().unwrap()))
        .collect();
    assert_eq!(
        shape,
        [
            ("check", "step"),
            ("check", "step"),
            ("publish", "earlier_attempt"),
            ("publish", "step"),
        ]
    );
    let artifact = |index: usize| runs[index]["deliverables"][0].as_str().unwrap().to_owned();
    assert_eq!(
        artifact(2),
        artifact(3),
        "both attempts write the same path"
    );

    let temp = Temp::new();
    let mut store = temp.open_store();
    temp.register_root(&mut store);
    // Each item writes the page its item names, and names it as its deliverable.
    let check_script = "printf x > \"$OC_ARTIFACT_DIR/$1\" && printf '{\"overcoil_result\": 1, \
         \"status\": \"complete\", \"deliverables\": [{\"path\": \"%s\", \"label\": \"%s\"}]}' \
         \"$1\" \"$1\" > \"$OC_RESULT\"";
    let check = variant(
        "0341",
        "check",
        &serde_json::to_string(&json!(["/bin/sh", "-c", check_script, "sh", {"param": "word"}]))
            .unwrap(),
    );
    let check_pin = approve(&temp, &mut store, "check", &check, None);
    let publish_pin = approve(
        &temp,
        &mut store,
        "publish",
        &retried(&temp, "0342", &artifact(3), 1),
        None,
    );
    let pages = json!([artifact(0), artifact(1)]);
    let block = format!(
        "steps:\n  - id: check\n    command: {{id: \"{}\"}}\n    for_each: {{over: {{literal: {pages}}}, as: page, \
         max_items: 2, max_parallel: 1}}\n    inputs: {{word: {{each: page, path: \"\"}}}}\n{}keep: {}\n",
        child_id("0341"),
        retry_step(
            "publish",
            "0342",
            "{attempts: 1, states: [failed], delay_seconds: 30}",
            ""
        ),
        input["keep"],
    );
    let mut check_grant = grant("check", "0341", &[]);
    check_grant.scope.as_mut().unwrap().any_valid = vec!["word".to_owned()];
    approve(
        &temp,
        &mut store,
        "flow",
        &flow("keeps", 600, &block),
        Some((
            vec![check_pin, publish_pin],
            vec![check_grant, grant("publish", "0342", &[("word", "hi")])],
        )),
    );
    drop(store);

    let (clock, waiter) = (clock(), GateWaiter::new());
    let running = runtime(&temp, &clock, &waiter, 4).await;
    let mut client = local(&temp, &running).await;
    let flow_run = request(&temp, &running, "f-1").await;
    waiter.armed_at(NOW_MS + 30_000).await;
    let rows = steps(&mut client, &flow_run).await;
    let publish = rows.iter().find(|row| row["step"] == "publish").unwrap();
    assert_eq!(publish["lane"], "parked");
    assert_eq!(publish["waiting"]["on"], "next_attempt");
    assert_eq!(publish["waiting"]["until"], json!(time(NOW_MS + 30_000)));
    advance(&clock, &waiter, 30_000);
    watched_into(&temp, &running, &flow_run, "succeeded").await;

    let step_runs = step_runs(&temp, &flow_run);
    assert_eq!(step_runs.len(), 4);
    let case_run = |run_id: &str| -> String {
        let index = step_runs.iter().position(|run| run.1 == run_id).unwrap();
        runs[index]["run"].as_str().unwrap().to_owned()
    };
    assert_eq!(
        (step_runs[2].2, step_runs[3].2),
        (1, 2),
        "the retry is the next attempt"
    );
    let all = artifacts(&temp);
    let mut kept: Vec<Value> = all
        .iter()
        .filter(|(_, _, removed)| removed.is_none())
        .map(|(run_id, path, _)| json!({"run": case_run(run_id), "path": path}))
        .collect();
    kept.sort_by_key(|artifact| artifact.to_string());
    assert_eq!(Value::Array(kept), expected["kept"]);
    let removed: Vec<(String, Option<String>)> = all
        .iter()
        .filter(|(_, _, removed)| removed.is_some())
        .map(|(run_id, _, removed)| (case_run(run_id), removed.clone()))
        .collect();
    assert_eq!(removed, [("r3".to_owned(), Some("flow_ended".to_owned()))]);
    running.stop().await;
}

/// `spec/policy/fixtures/flow-recovery.json`, a poll between its attempts at a restart: the new
/// runtime leaves its run `running` and its step parked until its next attempt is due, the flow
/// running, and resumes it then, the next attempt under the same run. A retry parked for its
/// delay resumes the same way, its next attempt a run of its own. `ARCHITECTURE.md` §10.2: only a flow
/// with no step past its dispatch boundary resumes, a parked one included.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_flow_parked_between_attempts_resumes_after_a_restart() {
    let manifest = overcoil_fixtures::Manifest::load("policy", "flow-recovery").unwrap();
    let case = manifest
        .cases
        .iter()
        .find(|case| case.name == "a-poll-between-attempts")
        .unwrap();
    let input = &case.input().unwrap()["json"];
    let expected = case.expected().unwrap();
    assert_eq!(input["flow_state"], "running");
    assert_eq!(input["deadline_committed"], false);
    let [found] = input["steps"].as_array().unwrap().as_slice() else {
        panic!("one step");
    };
    assert_eq!(
        (&found["run_state"], &found["parked"]),
        (&json!("running"), &json!("poll"))
    );
    let [step_expected] = expected["steps"].as_array().unwrap().as_slice() else {
        panic!("one step");
    };
    assert_eq!(step_expected["step_state"], "parked_on_poll");
    assert_eq!(expected["may_dispatch"], true);
    let name = found["step"].as_str().unwrap();

    for polls in [true, false] {
        let temp = Temp::new();
        let mut store = temp.open_store();
        temp.register_root(&mut store);
        let (step, pin, step_grant) = if polls {
            (
                poll_step(name, "0351", 600),
                approve(
                    &temp,
                    &mut store,
                    "watch",
                    &polled(&temp, "0351", 2, None),
                    None,
                ),
                grant(name, "0351", &[("tag", "plain")]),
            )
        } else {
            (
                retry_step(
                    name,
                    "0352",
                    "{attempts: 1, states: [failed], delay_seconds: 10}",
                    "",
                ),
                approve(
                    &temp,
                    &mut store,
                    "flaky",
                    &retried(&temp, "0352", "a.txt", 1),
                    None,
                ),
                grant(name, "0352", &[("word", "hi")]),
            )
        };
        approve(
            &temp,
            &mut store,
            "flow",
            &flow("resumes", 600, &format!("steps:\n{step}")),
            Some((vec![pin], vec![step_grant])),
        );
        drop(store);

        let (clock, waiter) = (clock(), GateWaiter::new());
        let running = runtime(&temp, &clock, &waiter, 4).await;
        let flow_run = request(&temp, &running, "f-1").await;
        waiter.armed_at(NOW_MS + 10_000).await;
        running.stop().await;

        // The same clock as before the stop, so the park ends as far off as it did.
        let (clock, waiter) = (self::clock(), GateWaiter::new());
        let running = runtime(&temp, &clock, &waiter, 4).await;
        assert_eq!(
            run_state(&temp, &flow_run),
            expected["flow_state"].as_str().unwrap(),
            "{polls}"
        );
        let (_, first, attempt, claim, state, by) = only_run(&temp, &flow_run);
        assert_eq!(
            (attempt, claim, by),
            (1, 1, None),
            "{polls}: the restart left the run as it was"
        );
        let instance = &instances(&temp, &flow_run)[0];
        assert_eq!(instance.2, "parked", "{polls}");
        let parked_on: Option<String> = db(&temp)
            .query_row(
                "SELECT parked_on FROM flow_steps WHERE flow_run_id = ?1",
                [&flow_run],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(parked_on.as_deref(), Some("next_attempt"), "{polls}");
        if polls {
            assert_eq!(state, step_expected["run_state"].as_str().unwrap());
        } else {
            assert_eq!(state, "failed");
        }
        waiter.armed_at(NOW_MS + 10_000).await;
        advance(&clock, &waiter, 10_000);
        watched_into(&temp, &running, &flow_run, "succeeded").await;
        let identities: Vec<(u32, u32, String)> = step_runs(&temp, &flow_run)
            .into_iter()
            .map(|(_, _, attempt, claim, state, _)| (attempt, claim, state))
            .collect();
        if polls {
            assert_eq!(identities, [(1, 1, "succeeded".to_owned())]);
            assert_eq!(
                attempts(&temp, &first)
                    .iter()
                    .map(|attempt| (attempt.0, attempt.4))
                    .collect::<Vec<_>>(),
                [(1, Some(false)), (2, Some(true))]
            );
        } else {
            assert_eq!(
                identities,
                [(1, 1, "failed".to_owned()), (2, 1, "succeeded".to_owned())]
            );
        }
        running.stop().await;
    }
}

/// A step run its own timeout stopped is recorded with `stopped_by` `timeout`: a poll's attempt
/// that timed out ends its poll `timed_out` and fails its step, and a retry listing `timed_out`
/// runs the child again as a run of its own. Each child's first run outlasts its timeout, so the
/// test waits that long: the poll's one second, and the retried child's 10 seconds, which its
/// second run must finish inside.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_run_its_own_timeout_stopped_records_the_stop_and_is_retried() {
    let temp = Temp::new();
    let mut store = temp.open_store();
    temp.register_root(&mut store);
    let stalls = approve(
        &temp,
        &mut store,
        "stalls",
        &polled_child("0361", 1, "    default: plain\n", "exec /bin/sleep 30"),
        None,
    );
    // The first run of `slow` outlasts any timeout, and the second ends with the shell's own
    // builtins once it starts. Its timeout counts real time from each spawn, so it keeps the
    // example's 10 seconds, which a loaded machine's start of the second never reaches.
    let started = base(&temp).join("started-0362");
    let slow_once = format!(
        "if [ -e '{started}' ]; then exit 0; fi; : > '{started}'; exec /bin/sleep 3600",
        started = started.display(),
    );
    let slow = variant(
        "0362",
        "slow",
        &serde_json::to_string(&json!(["/bin/sh", "-c", slow_once])).unwrap(),
    );
    assert!(String::from_utf8_lossy(&slow).contains("\ntimeout_seconds: 10\n"));
    let slow = approve(&temp, &mut store, "slow", &slow, None);
    let block = format!(
        "steps:\n{}    on_failure: continue\n{}",
        poll_step("stalls", "0361", 60),
        retry_step("slow", "0362", "{attempts: 1, states: [timed_out]}", ""),
    );
    approve(
        &temp,
        &mut store,
        "flow",
        &flow("timeouts", 600, &block),
        Some((
            vec![stalls, slow],
            vec![
                grant("stalls", "0361", &[("tag", "plain")]),
                grant("slow", "0362", &[("word", "hi")]),
            ],
        )),
    );
    drop(store);

    let (clock, waiter) = (clock(), GateWaiter::new());
    let running = runtime(&temp, &clock, &waiter, 4).await;
    let flow_run = request(&temp, &running, "f-1").await;
    watched_into(&temp, &running, &flow_run, "succeeded").await;

    let identities: Vec<(String, u32, String, Option<String>)> = step_runs(&temp, &flow_run)
        .into_iter()
        .map(|(step, _, attempt, _, state, by)| (step, attempt, state, by))
        .collect();
    let timed_out = Some("timeout".to_owned());
    assert_eq!(
        identities,
        [
            (
                "stalls".to_owned(),
                1,
                "timed_out".to_owned(),
                timed_out.clone()
            ),
            ("slow".to_owned(), 1, "timed_out".to_owned(), timed_out),
            ("slow".to_owned(), 2, "succeeded".to_owned(), None),
        ]
    );
    let poll = &step_runs(&temp, &flow_run)[0].1;
    assert_eq!(
        attempts(&temp, poll),
        [(1, 1, Some(1), "timed_out".to_owned(), None)]
    );
    let result = flow_result(&temp, &flow_run);
    assert_eq!(result["steps"]["stalls"]["failed"], true);
    assert_eq!(result["steps"]["slow"]["failed"], false);
    assert_eq!(result["continued_past_failure"], true);
    running.stop().await;
}

/// A retry parked for its delay when its flow is cancelled settles `ran`, failed, and runs no
/// more: a clean-up step's retry too, though a clean-up step still starts after a
/// cancellation. The run before it keeps its own end, with nothing recorded as stopping it.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_retry_parked_when_its_flow_is_cancelled_runs_no_more() {
    for cleanup in [false, true] {
        let temp = Temp::new();
        let mut store = temp.open_store();
        temp.register_root(&mut store);
        let broken = approve(
            &temp,
            &mut store,
            "broken",
            &retried(&temp, "0371", "a.txt", 9),
            None,
        );
        let works = approve(
            &temp,
            &mut store,
            "works",
            &retried(&temp, "0372", "b.txt", 0),
            None,
        );
        let retrying = |rest: &str| {
            retry_step(
                "broken",
                "0371",
                "{attempts: 2, states: [failed], delay_seconds: 30}",
                rest,
            )
        };
        let mut pins = vec![broken];
        let mut grants = vec![grant("broken", "0371", &[("word", "hi")])];
        let block = if cleanup {
            pins.push(works);
            grants.push(grant("works", "0372", &[("word", "hi")]));
            format!(
                "steps:\n  - id: works\n    command: {{id: \"{}\"}}\n    inputs: {{word: hi}}\n{}",
                child_id("0372"),
                retrying("    always: true\n"),
            )
        } else {
            format!("steps:\n{}", retrying(""))
        };
        approve(
            &temp,
            &mut store,
            "flow",
            &flow("cancelled", 600, &block),
            Some((pins, grants)),
        );
        drop(store);

        let (clock, waiter) = (clock(), GateWaiter::new());
        let running = runtime(&temp, &clock, &waiter, 4).await;
        let mut client = local(&temp, &running).await;
        let flow_run = request(&temp, &running, "f-1").await;
        waiter.armed_at(NOW_MS + 30_000).await;
        let cancelled = client
            .call("run.cancel", json!({"run_id": flow_run}), None)
            .await;
        assert!(cancelled.ok, "{cleanup}: {:?}", cancelled.error);
        watched_into(&temp, &running, &flow_run, "cancelled").await;

        let broken_runs: Vec<(u32, String, Option<String>)> = step_runs(&temp, &flow_run)
            .into_iter()
            .filter(|run| run.0 == "broken")
            .map(|(_, _, attempt, _, state, by)| (attempt, state, by))
            .collect();
        assert_eq!(broken_runs, [(1, "failed".to_owned(), None)], "{cleanup}");
        let broken_row = instances(&temp, &flow_run)
            .into_iter()
            .find(|row| row.0 == "broken")
            .unwrap();
        assert_eq!(
            (broken_row.2.as_str(), broken_row.3.as_deref(), broken_row.5),
            ("settled", Some("ran"), Some(true)),
            "{cleanup}"
        );
        running.stop().await;
    }
}

/// `run.cancel` naming a poll's step between its attempts ends the poll's run `cancelled` at
/// once, with `stopped_by` `cancellation`, since it has no process, and fails its step; the flow
/// goes on to fail.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_step_cancel_ends_a_poll_between_its_attempts() {
    let temp = Temp::new();
    let mut store = temp.open_store();
    temp.register_root(&mut store);
    let pin = approve(
        &temp,
        &mut store,
        "watch",
        &polled(&temp, "0381", 9, None),
        None,
    );
    approve(
        &temp,
        &mut store,
        "flow",
        &flow(
            "step-cancel",
            600,
            &format!("steps:\n{}", poll_step("watch", "0381", 60)),
        ),
        Some((vec![pin], vec![grant("watch", "0381", &[("tag", "plain")])])),
    );
    drop(store);

    let (clock, waiter) = (clock(), GateWaiter::new());
    let running = runtime(&temp, &clock, &waiter, 4).await;
    let mut client = local(&temp, &running).await;
    let flow_run = request(&temp, &running, "f-1").await;
    waiter.armed_at(NOW_MS + 10_000).await;
    let poll = only_run(&temp, &flow_run).1;
    let cancelled = client
        .call(
            "run.cancel",
            json!({"run_id": flow_run, "step": "watch"}),
            None,
        )
        .await;
    assert!(cancelled.ok, "{:?}", cancelled.error);
    let cancelled = cancelled.result.unwrap();
    assert_eq!(cancelled["cancel"], "requested");
    assert_eq!(cancelled["before_dispatch"], Value::Null);
    let reached: Vec<(&str, &str)> = cancelled["step_runs"]
        .as_array()
        .unwrap()
        .iter()
        .map(|run| {
            (
                run["run_id"].as_str().unwrap(),
                run["state"].as_str().unwrap(),
            )
        })
        .collect();
    assert_eq!(reached, [(poll.as_str(), "cancelled")]);
    watched_into(&temp, &running, &flow_run, "failed").await;

    let (_, _, attempt, claim, state, by) = only_run(&temp, &flow_run);
    assert_eq!(
        (attempt, claim, state.as_str(), by.as_deref()),
        (1, 1, "cancelled", Some("cancellation"))
    );
    assert_eq!(
        attempts(&temp, &poll).len(),
        1,
        "no attempt after the cancel"
    );
    assert_eq!(instances(&temp, &flow_run)[0].5, Some(true));
    running.stop().await;
}

/// A flow parked on a poll between its attempts and on a waiting step at once when the runtime
/// stops: the new runtime keeps both parks, each ending as its own kind does in the one
/// `park.end` an evaluation runs. The poll's next attempt runs when its park ends, while the
/// waiting step stays parked on the person, who skips it from the app, and the flow then ends.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_flow_parked_on_a_poll_and_on_the_person_resumes_both_after_a_restart() {
    let temp = Temp::new();
    let mut store = temp.open_store();
    temp.register_root(&mut store);
    let watched = approve(
        &temp,
        &mut store,
        "watch",
        &polled(&temp, "0351", 2, None),
        None,
    );
    let waited = approve(
        &temp,
        &mut store,
        "deploy",
        &polled(&temp, "0352", 1, None),
        None,
    );
    let block = format!(
        "steps:\n{}  - id: deploy\n    command: {{id: \"{}\"}}\n    needs: []\n    \
         person: wait\n    wait_seconds: 3600\n",
        poll_step("watch", "0351", 600),
        child_id("0352"),
    );
    approve(
        &temp,
        &mut store,
        "flow",
        &flow("both", 7_200, &block),
        Some((
            vec![watched, waited],
            vec![grant("watch", "0351", &[("tag", "plain")])],
        )),
    );
    drop(store);

    let (clock, waiter) = (clock(), GateWaiter::new());
    let running = runtime(&temp, &clock, &waiter, 4).await;
    let flow_run = request(&temp, &running, "f-1").await;
    waiter.armed_at(NOW_MS + 10_000).await;
    running.stop().await;

    let parks = |temp: &Temp| -> Vec<(String, String, Option<String>)> {
        let db = db(temp);
        let mut statement = db
            .prepare(
                "SELECT step, lane, parked_on FROM flow_steps WHERE flow_run_id = ?1 ORDER BY step",
            )
            .unwrap();
        statement
            .query_map([&flow_run], |row| {
                Ok((row.get(0)?, row.get(1)?, row.get(2)?))
            })
            .unwrap()
            .collect::<Result<_, _>>()
            .unwrap()
    };
    let both = vec![
        (
            "deploy".to_owned(),
            "parked".to_owned(),
            Some("person".to_owned()),
        ),
        (
            "watch".to_owned(),
            "parked".to_owned(),
            Some("next_attempt".to_owned()),
        ),
    ];
    assert_eq!(parks(&temp), both, "before the stop");

    // The same clock as before the stop, so the poll's park ends as far off as it did.
    let (clock, waiter) = (self::clock(), GateWaiter::new());
    let running = runtime(&temp, &clock, &waiter, 4).await;
    assert_eq!(run_state(&temp, &flow_run), "running");
    assert_eq!(parks(&temp), both, "the restart kept both parks");
    let (_, poll_run, attempt, claim, state, by) = only_run(&temp, &flow_run);
    assert_eq!(
        (attempt, claim, state.as_str(), by),
        (1, 1, "running", None)
    );

    waiter.armed_at(NOW_MS + 10_000).await;
    advance(&clock, &waiter, 10_000);
    watched_into(&temp, &running, &poll_run, "succeeded").await;
    assert_eq!(
        attempts(&temp, &poll_run)
            .iter()
            .map(|attempt| (attempt.0, attempt.4))
            .collect::<Vec<_>>(),
        [(1, Some(false)), (2, Some(true))]
    );
    assert_eq!(run_state(&temp, &flow_run), "running");
    assert_eq!(
        parks(&temp)[0],
        both[0],
        "the poll's park ending left the person's"
    );

    let mut app = Client::connect(&running.approval_socket()).await;
    assert!(app.hello().await.ok);
    let skipped = app
        .call(
            "decision.answer_wait",
            json!({"run_id": flow_run, "step": "deploy", "item": null, "answer": "skip"}),
            None,
        )
        .await;
    assert!(skipped.ok, "{:?}", skipped.error);
    watched_into(&temp, &running, &flow_run, "succeeded").await;
    let deploy = instances(&temp, &flow_run)
        .into_iter()
        .find(|instance| instance.0 == "deploy")
        .unwrap();
    assert_eq!(
        (deploy.3.as_deref(), deploy.4.as_deref()),
        (Some("skipped"), Some("person_skipped"))
    );
    running.stop().await;
}

/// `spec/policy/flows.md`, conflicts and `exclusive`, and `spec/format/flows.md`, polls: nothing
/// runs between a poll's attempts, so its run, though `running`, holds none of its child's
/// `exclusive` names then (`Store::other_runs_ahead`), and a client's run of another version 2
/// work command declaring the name runs to its end while the poll waits for its next attempt,
/// which then runs and ends the poll.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_poll_between_attempts_holds_no_exclusive_name() {
    let temp = Temp::new();
    let mut store = temp.open_store();
    temp.register_root(&mut store);
    let watched = approve(
        &temp,
        &mut store,
        "watch",
        &polled_child(
            "0351",
            30,
            "    default: plain\nexclusive: [lock]\n",
            &polled_script(&temp, "0351", 2, None),
        ),
        None,
    );
    let work = |suffix: &str, name: &str, members: &str| {
        format!(
            "---\novercoil: 2\nid: \"{}\"\nname: {name}\ntitle: A command\nrisk: low\n\
             cwd: /tmp\ntimeout_seconds: 30\n{members}---\n\n# A command\n\nExits.\n\n\
             ## Run\n\n```argv\n[\"/bin/sh\", \"-c\", \"exit 0\"]\n```\n",
            child_id(suffix)
        )
        .into_bytes()
    };
    approve(
        &temp,
        &mut store,
        "beside",
        &work("0354", "beside", "exclusive: [lock]\n"),
        None,
    );
    approve(
        &temp,
        &mut store,
        "flow",
        &flow(
            "locks",
            600,
            &format!("steps:\n{}", poll_step("watch", "0351", 600)),
        ),
        Some((
            vec![watched],
            vec![grant("watch", "0351", &[("tag", "plain")])],
        )),
    );
    drop(store);

    let (clock, waiter) = (clock(), GateWaiter::new());
    let running = runtime(&temp, &clock, &waiter, 4).await;
    let flow_run = request(&temp, &running, "f-1").await;
    waiter.armed_at(NOW_MS + 10_000).await;
    let (_, poll_run, _, _, state, _) = only_run(&temp, &flow_run);
    assert_eq!(state, "running", "the poll is between its attempts");

    let mut client = local(&temp, &running).await;
    let requested = client
        .call(
            "run.request",
            json!({"command": "beside", "inputs": {}, "expected_schema_digest": null}),
            Some("beside"),
        )
        .await;
    assert!(requested.ok, "{:?}", requested.error);
    let beside = requested.result.unwrap()["run_id"]
        .as_str()
        .unwrap()
        .to_owned();
    assert_eq!(
        client.wait_for_run(&beside).await["state"],
        "succeeded",
        "a run sharing the name runs between the poll's attempts"
    );
    assert_eq!(run_state(&temp, &poll_run), "running");
    assert_eq!(
        instances(&temp, &flow_run)[0].2,
        "parked",
        "the poll still waits for its next attempt"
    );

    advance(&clock, &waiter, 10_000);
    watched_into(&temp, &running, &flow_run, "succeeded").await;
    assert_eq!(
        attempts(&temp, &poll_run)
            .iter()
            .map(|attempt| (attempt.0, attempt.4))
            .collect::<Vec<_>>(),
        [(1, Some(false)), (2, Some(true))]
    );
    running.stop().await;
}

/// A poll whose later attempt was claimed, its record `queued`, when the runtime stopped: the
/// restart cancels that record and leaves the run `running` and the step pending, and the next
/// runtime claims the same attempt again under the next claim, under the same run. The claim
/// the runtime made is committed here by the store's own transactions while no runtime runs, as
/// a stop right after that commit leaves it.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_polls_queued_attempt_at_a_restart_is_claimed_again() {
    let temp = Temp::new();
    let mut store = temp.open_store();
    temp.register_root(&mut store);
    let pin = approve(
        &temp,
        &mut store,
        "watch",
        &polled(&temp, "0391", 2, None),
        None,
    );
    approve(
        &temp,
        &mut store,
        "flow",
        &flow(
            "queued",
            600,
            &format!("steps:\n{}", poll_step("watch", "0391", 600)),
        ),
        Some((vec![pin], vec![grant("watch", "0391", &[("tag", "plain")])])),
    );
    drop(store);

    let (clock, waiter) = (clock(), GateWaiter::new());
    let running = runtime(&temp, &clock, &waiter, 4).await;
    let flow_run = request(&temp, &running, "f-1").await;
    waiter.armed_at(NOW_MS + 10_000).await;
    running.stop().await;

    let later = NOW_MS + 10_000;
    let at = overcoil_store::flows::FlowClock {
        boot: String::new(),
        continuous_ms: later,
        wall_ms: later,
    };
    let instance = overcoil_store::flows::Instance::new(&flow_run, "watch", &[]);
    let mut store = temp.open_store();
    let never = &mut overcoil_store::flows::never;
    assert_eq!(store.end_parks(&flow_run, &at, never).unwrap().len(), 1);
    assert!(matches!(
        store.claim_poll_attempt(&instance, later, never).unwrap(),
        overcoil_store::flows::ClaimOutcome::Claimed {
            attempt: 2,
            claim: 1,
            ..
        }
    ));
    drop(store);
    let poll = only_run(&temp, &flow_run).1;
    assert_eq!(
        attempts(&temp, &poll)[1],
        (2, 1, None, "queued".to_owned(), None)
    );

    let (clock, waiter) = (self::clock(), GateWaiter::new());
    advance(&clock, &waiter, 10_000);
    let running = runtime(&temp, &clock, &waiter, 4).await;
    watched_into(&temp, &running, &flow_run, "succeeded").await;
    assert_eq!(
        attempts(&temp, &poll),
        [
            (1, 1, Some(1), "succeeded".to_owned(), Some(false)),
            (2, 1, None, "cancelled".to_owned(), None),
            (2, 2, Some(2), "succeeded".to_owned(), Some(true)),
        ]
    );
    let (_, run, attempt, claim, state, by) = only_run(&temp, &flow_run);
    assert_eq!(
        (run.as_str(), attempt, claim, state.as_str(), by),
        (poll.as_str(), 1, 1, "succeeded", None)
    );
    running.stop().await;
}

/// `spec/policy/decisions.md`, draining, and `spec/storage/transactions.md`, step.claim: a drain
/// answered during the move that would claim a poll's next attempt records no attempt. The poll
/// parks between its attempts; once the clock passes its next attempt, the park ends and the
/// pass is held at its next reading of the flow's clock, in the move that would claim the
/// attempt. The runtime drains, and once the pass goes on and ends, the poll still has its one
/// attempt and its instance is pending.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_drain_answered_during_a_move_claims_no_polls_attempt() {
    let temp = Temp::new();
    let mut store = temp.open_store();
    temp.register_root(&mut store);
    let pin = approve(
        &temp,
        &mut store,
        "watch",
        &polled(&temp, "0397", 2, None),
        None,
    );
    approve(
        &temp,
        &mut store,
        "flow",
        &flow(
            "drained",
            600,
            &format!("steps:\n{}", poll_step("watch", "0397", 600)),
        ),
        Some((vec![pin], vec![grant("watch", "0397", &[("tag", "plain")])])),
    );
    drop(store);

    let clock = support::HeldClock::at(NOW_MS);
    let waiter = GateWaiter::new();
    let mut config = temp.config_with(FakeVerifier::accepting(), clock.clone());
    config.waiter = waiter.clone();
    let running = start(config).await.unwrap();
    let mut app = Client::connect(&running.approval_socket()).await;
    assert!(app.hello().await.ok);
    let flow_run = request(&temp, &running, "f-1").await;
    waiter.armed_at(NOW_MS + 10_000).await;
    let poll = only_run(&temp, &flow_run).1;
    assert_eq!(
        attempts(&temp, &poll),
        [(1, 1, Some(1), "succeeded".to_owned(), Some(false))]
    );

    let database = temp.support.join("store").join("overcoil.db");
    let pending = flow_run.clone();
    let held = clock.hold_while(move || {
        crate::support::open_database(&database)
            .and_then(|db| {
                db.query_row(
                    "SELECT EXISTS (SELECT 1 FROM flow_steps WHERE flow_run_id = ?1
                                    AND step = 'watch' AND lane = 'pending')",
                    [&pending],
                    |row| row.get::<_, bool>(0),
                )
            })
            .unwrap_or(false)
    });
    let arms = waiter.arms();
    clock.advance(10_000);
    waiter.nudge();
    held.read_waits().await;
    let drained = app.call("decision.drain", json!({}), None).await;
    assert!(drained.ok, "{:?}", drained.error);
    held.release();
    // The evaluation the nudge began armed the waiter once; the next arm comes from an
    // evaluation that waited for the held pass to end.
    waiter.nudge();
    waiter.armed_after(arms + 1).await;

    assert_eq!(
        attempts(&temp, &poll),
        [(1, 1, Some(1), "succeeded".to_owned(), Some(false))]
    );
    assert_eq!(
        instances(&temp, &flow_run)[0].2,
        "pending",
        "{:?}",
        instances(&temp, &flow_run)
    );
    assert_eq!(run_state(&temp, &poll), "running");
    running.stop().await;
}

/// `spec/format/flows.md`, when an input isn't available: a poll or a retry between its attempts
/// at a restart, whose step binds a sensitive flow input, lost it, so its next attempt doesn't
/// run and its step fails. A poll's run ends `cancelled` with `stopped_by` `restart`; a retry's
/// earlier run keeps its own end.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_next_attempt_that_lost_a_sensitive_input_fails_its_step() {
    for polls in [true, false] {
        let temp = Temp::new();
        let mut store = temp.open_store();
        temp.register_root(&mut store);
        let (step, pin, mut step_grant) = if polls {
            (
                format!(
                    "  - id: lost\n    command: {{id: \"{}\"}}\n    inputs: {{tag: {{input: secret}}}}\n    \
                     poll: {{every_seconds: 10, max_seconds: 600, until: {{check: equals, path: /done, \
                     value: true}}}}\n",
                    child_id("0401")
                ),
                approve(
                    &temp,
                    &mut store,
                    "watch",
                    &polled_child(
                        "0401",
                        30,
                        "    sensitive: true\n",
                        &polled_script(&temp, "0401", 9, None),
                    ),
                    None,
                ),
                grant("lost", "0401", &[]),
            )
        } else {
            let retried = String::from_utf8(retried(&temp, "0402", "a.txt", 9))
                .unwrap()
                .replace("    default: hello\n", "    sensitive: true\n");
            (
                format!(
                    "  - id: lost\n    command: {{id: \"{}\"}}\n    inputs: {{word: {{input: secret}}}}\n    \
                     retry: {{attempts: 1, states: [failed], delay_seconds: 10}}\n",
                    child_id("0402")
                ),
                approve(&temp, &mut store, "flaky", retried.as_bytes(), None),
                grant("lost", "0402", &[]),
            )
        };
        step_grant.scope.as_mut().unwrap().any_valid =
            vec![if polls { "tag" } else { "word" }.to_owned()];
        approve(
            &temp,
            &mut store,
            "flow",
            &flow_declaring(
                "sensitive",
                600,
                "  - name: secret\n    type: text\n    sensitive: true\n",
                &format!("steps:\n{step}"),
            ),
            Some((vec![pin], vec![step_grant])),
        );
        drop(store);

        let (clock, waiter) = (clock(), GateWaiter::new());
        let running = runtime(&temp, &clock, &waiter, 4).await;
        let mut secret = Map::new();
        secret.insert("secret".to_owned(), Value::from("s3cret"));
        let (flow_run, state) = running
            .request_flow(&temp.credential().principal_id, FLOW, &secret, "f-1")
            .await
            .unwrap();
        assert_eq!(state, "queued", "{polls}");
        waiter.armed_at(NOW_MS + 10_000).await;
        running.stop().await;

        let (clock, waiter) = (self::clock(), GateWaiter::new());
        let running = runtime(&temp, &clock, &waiter, 4).await;
        waiter.armed_at(NOW_MS + 10_000).await;
        advance(&clock, &waiter, 10_000);
        watched_into(&temp, &running, &flow_run, "failed").await;

        let (_, run, attempt, claim, state, by) = only_run(&temp, &flow_run);
        if polls {
            assert_eq!(
                (attempt, claim, state.as_str(), by.as_deref()),
                (1, 1, "cancelled", Some("restart"))
            );
            assert_eq!(
                attempts(&temp, &run)
                    .iter()
                    .map(|attempt| attempt.3.as_str())
                    .collect::<Vec<_>>(),
                ["succeeded"],
                "no attempt after the restart"
            );
        } else {
            assert_eq!(
                (attempt, claim, state.as_str(), by),
                (1, 1, "failed", None),
                "no retry after the restart"
            );
        }
        let lost = &instances(&temp, &flow_run)[0];
        assert_eq!(
            (lost.2.as_str(), lost.3.as_deref(), lost.5),
            ("settled", Some("ran"), Some(true)),
            "{polls}"
        );
        running.stop().await;
    }
}

/// A poll whose attempt left what the runtime can't remove before the next one, here a folder
/// in its artifact directory the attempt made unwritable, ends failed instead of starting the
/// next attempt over it, and admits nothing of it; its run keeps the attempt's own end.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_poll_whose_attempt_wont_clear_ends_failed() {
    let temp = Temp::new();
    let mut store = temp.open_store();
    temp.register_root(&mut store);
    let script = "mkdir \"$OC_ARTIFACT_DIR/locked\" && printf x > \"$OC_ARTIFACT_DIR/locked/x\" \
         && chmod 500 \"$OC_ARTIFACT_DIR/locked\"; printf '{\"overcoil_result\": 3, \"status\": \
         \"complete\", \"summary\": \"Locked\", \"outputs\": {\"done\": false, \"count\": 1}}' \
         > \"$OC_RESULT\"";
    let pin = approve(
        &temp,
        &mut store,
        "watch",
        &polled_child("0411", 30, "    default: plain\n", script),
        None,
    );
    approve(
        &temp,
        &mut store,
        "flow",
        &flow(
            "locked",
            600,
            &format!("steps:\n{}", poll_step("watch", "0411", 60)),
        ),
        Some((vec![pin], vec![grant("watch", "0411", &[("tag", "plain")])])),
    );
    drop(store);

    let (clock, waiter) = (clock(), GateWaiter::new());
    let running = runtime(&temp, &clock, &waiter, 4).await;
    let flow_run = request(&temp, &running, "f-1").await;
    watched_into(&temp, &running, &flow_run, "failed").await;
    let (_, poll, _, _, state, _) = only_run(&temp, &flow_run);
    let locked = temp
        .support
        .join("runs")
        .join(&poll)
        .join("artifacts")
        .join("locked");
    let unlocked =
        std::fs::set_permissions(&locked, std::os::unix::fs::PermissionsExt::from_mode(0o700));
    assert_eq!(state, "succeeded");
    assert_eq!(
        attempts(&temp, &poll),
        [(1, 1, Some(1), "succeeded".to_owned(), Some(false))],
        "no attempt over what the first left"
    );
    assert!(artifacts(&temp).is_empty(), "{:?}", artifacts(&temp));
    assert_eq!(instances(&temp, &flow_run)[0].5, Some(true));
    unlocked.unwrap();
    running.stop().await;
}

/// A poll's later attempt takes its turn among every queued run by when it was claimed
/// (`spec/storage/transactions.md`, dispatch), not after the runs its flow's coordinator reaches
/// last. With one place, held by a run outside the flow: an attempt claimed before a run outside
/// the flow was requested takes the place that run frees first, and an attempt claimed after it
/// takes the place only after it. The order the place went in is the order of the two dispatch
/// records, since each holds the one place until it ends.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_polls_attempt_takes_a_freed_place_at_its_claims_turn() {
    for attempt_first in [true, false] {
        let temp = Temp::new();
        let mut store = temp.open_store();
        temp.register_root(&mut store);
        let pin = approve(
            &temp,
            &mut store,
            "watch",
            &polled(&temp, "0421", 2, None),
            None,
        );
        let release = base(&temp).join("release");
        let holding_argv = serde_json::to_string(&json!([
            "/bin/sh",
            "-c",
            format!(
                "while [ ! -e '{}' ]; do /bin/sleep 0.01; done",
                release.display()
            ),
        ]))
        .unwrap();
        approve(
            &temp,
            &mut store,
            "held",
            &outlasting(variant("0422", "held", &holding_argv)),
            None,
        );
        approve(
            &temp,
            &mut store,
            "outside",
            &variant("0423", "outside", "[\"/usr/bin/true\"]"),
            None,
        );
        approve(
            &temp,
            &mut store,
            "flow",
            &flow(
                "turns",
                600,
                &format!("steps:\n{}", poll_step("watch", "0421", 600)),
            ),
            Some((vec![pin], vec![grant("watch", "0421", &[("tag", "plain")])])),
        );
        drop(store);

        let (clock, waiter) = (clock(), GateWaiter::new());
        let running = runtime(&temp, &clock, &waiter, 1).await;
        let mut client = local(&temp, &running).await;
        let flow_run = request(&temp, &running, "f-1").await;
        waiter.armed_at(NOW_MS + 10_000).await;
        let (_, poll, _, _, state, _) = only_run(&temp, &flow_run);
        assert_eq!(state, "running", "the poll is between its attempts");

        let mut request_outside = async |command: &str, request_id: &str| {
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
        };
        let holding = request_outside("held", "o-1").await;
        watched_into(&temp, &running, &holding, "running").await;

        // The flow's watch reports the poll's row active again once its next attempt is claimed.
        let mut watching = local(&temp, &running).await;
        let watched = watching
            .call("run.watch", json!({"run_id": flow_run}), None)
            .await;
        assert!(watched.ok, "{:?}", watched.error);
        let claimed = async |watching: &mut Client| loop {
            let event = watching.next_object_within(BOUND).await.expect("an event");
            assert_ne!(event["event"], "subscription.ended", "the flow ended");
            let row = &event["data"]["row"];
            if event["event"] == "run.step" && row["step"] == "watch" && row["lane"] == "active" {
                return;
            }
        };
        let outside = if attempt_first {
            advance(&clock, &waiter, 10_000);
            claimed(&mut watching).await;
            advance(&clock, &waiter, 1);
            request_outside("outside", "o-2").await
        } else {
            advance(&clock, &waiter, 5_000);
            let outside = request_outside("outside", "o-2").await;
            advance(&clock, &waiter, 5_000);
            claimed(&mut watching).await;
            outside
        };
        assert_eq!(
            run_state(&temp, &outside),
            "queued",
            "attempt first: {attempt_first}"
        );
        assert_eq!(
            attempts(&temp, &poll)[1],
            (2, 1, None, "queued".to_owned(), None),
            "attempt first: {attempt_first}"
        );

        std::fs::write(&release, b"").unwrap();
        assert_eq!(
            client.wait_for_run(&outside).await["state"],
            "succeeded",
            "attempt first: {attempt_first}"
        );
        watched_into(&temp, &running, &flow_run, "succeeded").await;
        assert_eq!(
            attempts(&temp, &poll)
                .iter()
                .map(|attempt| (attempt.0, attempt.2, attempt.4))
                .collect::<Vec<_>>(),
            [(1, Some(1), Some(false)), (2, Some(2), Some(true))],
            "attempt first: {attempt_first}"
        );
        let dispatched = |run_id: &str, dispatch: u32| -> i64 {
            db(&temp)
                .query_row(
                    "SELECT rowid FROM dispatch_records WHERE run_id = ?1 AND dispatch = ?2",
                    rusqlite::params![run_id, dispatch],
                    |row| row.get(0),
                )
                .unwrap()
        };
        assert_eq!(
            dispatched(&poll, 2) < dispatched(&outside, 1),
            attempt_first,
            "the place went to the {} first",
            if attempt_first {
                "attempt claimed"
            } else {
                "run requested"
            }
        );
        running.stop().await;
    }
}

/// A poll's later attempt that waits for a place when its flow's deadline passes ends with the
/// flow's deadline (`spec/storage/transactions.md`, flow.deadline): its run `timed_out` with
/// `stopped_by` `flow_deadline`, its queued attempt record `cancelled`, and no cancellation
/// before dispatch, since its first attempt dispatched. The one place is held by a run outside
/// the flow, so the attempt claimed at the poll's next instant still waits at the deadline.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_polls_attempt_waiting_for_a_place_times_out_with_its_flow() {
    let temp = Temp::new();
    let mut store = temp.open_store();
    temp.register_root(&mut store);
    let pin = approve(
        &temp,
        &mut store,
        "watch",
        &polled(&temp, "0431", 2, None),
        None,
    );
    let release = base(&temp).join("release");
    let holding_argv = serde_json::to_string(&json!([
        "/bin/sh",
        "-c",
        format!(
            "while [ ! -e '{}' ]; do /bin/sleep 0.01; done",
            release.display()
        ),
    ]))
    .unwrap();
    approve(
        &temp,
        &mut store,
        "held",
        &outlasting(variant("0432", "held", &holding_argv)),
        None,
    );
    approve(
        &temp,
        &mut store,
        "flow",
        &flow(
            "deadline",
            15,
            &format!("steps:\n{}", poll_step("watch", "0431", 600)),
        ),
        Some((vec![pin], vec![grant("watch", "0431", &[("tag", "plain")])])),
    );
    drop(store);

    let (clock, waiter) = (clock(), GateWaiter::new());
    let running = runtime(&temp, &clock, &waiter, 1).await;
    let mut client = local(&temp, &running).await;
    let flow_run = request(&temp, &running, "f-1").await;
    waiter.armed_at(NOW_MS + 10_000).await;
    let poll = step_runs(&temp, &flow_run)[0].1.clone();

    let requested = client
        .call(
            "run.request",
            json!({"command": "held", "inputs": {}, "expected_schema_digest": null}),
            Some("o-1"),
        )
        .await;
    assert!(requested.ok, "{:?}", requested.error);
    let holding = requested.result.unwrap()["run_id"]
        .as_str()
        .unwrap()
        .to_owned();
    watched_into(&temp, &running, &holding, "running").await;

    // The flow's watch reports the poll's row active again once its next attempt is claimed.
    let mut watching = local(&temp, &running).await;
    let watched = watching
        .call("run.watch", json!({"run_id": flow_run}), None)
        .await;
    assert!(watched.ok, "{:?}", watched.error);
    advance(&clock, &waiter, 10_000);
    loop {
        let event = watching.next_object_within(BOUND).await.expect("an event");
        assert_ne!(event["event"], "subscription.ended", "the flow ended");
        let row = &event["data"]["row"];
        if event["event"] == "run.step" && row["step"] == "watch" && row["lane"] == "active" {
            break;
        }
    }
    assert_eq!(
        attempts(&temp, &poll)[1],
        (2, 1, None, "queued".to_owned(), None),
        "the attempt waits for the place"
    );
    // The pass that claimed the attempt goes on to its boundary at the same instant, so the
    // deadline is due only for the passes after it.
    waiter.passes_ended().await;

    advance(&clock, &waiter, 5_000);
    watched_into(&temp, &running, &flow_run, "timed_out").await;
    let (_, _, attempt, claim, state, by) = only_run(&temp, &flow_run);
    assert_eq!(
        (attempt, claim, state.as_str(), by.as_deref()),
        (1, 1, "timed_out", Some("flow_deadline"))
    );
    let before_dispatch: Option<bool> = db(&temp)
        .query_row(
            "SELECT cancel_before_dispatch FROM runs WHERE run_id = ?1",
            [&poll],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(before_dispatch, None, "the poll's run dispatched");
    assert_eq!(
        attempts(&temp, &poll)
            .iter()
            .map(|attempt| (attempt.0, attempt.2, attempt.3.as_str()))
            .collect::<Vec<_>>(),
        [(1, Some(1), "succeeded"), (2, None, "cancelled")]
    );
    assert_eq!(
        instances(&temp, &flow_run)[0],
        (
            "watch".to_owned(),
            "[]".to_owned(),
            "settled".to_owned(),
            Some("ran".to_owned()),
            None,
            Some(true)
        )
    );

    std::fs::write(&release, b"").unwrap();
    assert_eq!(client.wait_for_run(&holding).await["state"], "succeeded");
    running.stop().await;
}

/// `spec/storage/transactions.md`, step.dispatch: a poll's later attempt whose flow's deadline
/// falls due between the pass's turn for it and its own transaction still ends with the flow's
/// deadline, never cancelled before dispatch. The attempt waits for the one place, held by a run
/// outside the flow, as above. The flow's scratch folder is removed, so the pass's turn for the
/// attempt, which reads the flow's clock, creates it again before the attempt's own transaction
/// reads the clock, in its hold on the store; that reading is held while the folder exists, and
/// the clock reaches the deadline before it goes on. The transaction leaves the attempt queued,
/// and the coordinator, at that same reading of the clock, records the deadline, which ends the
/// poll's run `timed_out`.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_deadline_due_in_a_polls_attempt_transaction_times_it_out() {
    let temp = Temp::new();
    let mut store = temp.open_store();
    temp.register_root(&mut store);
    let pin = approve(
        &temp,
        &mut store,
        "watch",
        &polled(&temp, "0433", 2, None),
        None,
    );
    let release = base(&temp).join("release");
    let holding_argv = serde_json::to_string(&json!([
        "/bin/sh",
        "-c",
        format!(
            "while [ ! -e '{}' ]; do /bin/sleep 0.01; done",
            release.display()
        ),
    ]))
    .unwrap();
    approve(
        &temp,
        &mut store,
        "held",
        &outlasting(variant("0434", "held", &holding_argv)),
        None,
    );
    approve(
        &temp,
        &mut store,
        "flow",
        &flow(
            "deadline",
            15,
            &format!("steps:\n{}", poll_step("watch", "0433", 600)),
        ),
        Some((vec![pin], vec![grant("watch", "0433", &[("tag", "plain")])])),
    );
    drop(store);

    let clock = support::HeldClock::at(NOW_MS);
    let waiter = GateWaiter::new();
    let mut config = temp.config_with(FakeVerifier::accepting(), clock.clone());
    config.waiter = waiter.clone();
    config.limits = overcoil_runtime::gates::Limits {
        running: 1,
        ..overcoil_runtime::gates::Limits::default()
    };
    let running = start(config).await.unwrap();
    let mut client = local(&temp, &running).await;
    let flow_run = request(&temp, &running, "f-1").await;
    waiter.armed_at(NOW_MS + 10_000).await;
    let poll = step_runs(&temp, &flow_run)[0].1.clone();

    let requested = client
        .call(
            "run.request",
            json!({"command": "held", "inputs": {}, "expected_schema_digest": null}),
            Some("o-1"),
        )
        .await;
    assert!(requested.ok, "{:?}", requested.error);
    let holding = requested.result.unwrap()["run_id"]
        .as_str()
        .unwrap()
        .to_owned();
    watched_into(&temp, &running, &holding, "running").await;

    let mut watching = local(&temp, &running).await;
    let watched = watching
        .call("run.watch", json!({"run_id": flow_run}), None)
        .await;
    assert!(watched.ok, "{:?}", watched.error);
    clock.advance(10_000);
    waiter.nudge();
    loop {
        let event = watching.next_object_within(BOUND).await.expect("an event");
        assert_ne!(event["event"], "subscription.ended", "the flow ended");
        let row = &event["data"]["row"];
        if event["event"] == "run.step" && row["step"] == "watch" && row["lane"] == "active" {
            break;
        }
    }
    drop(watching);
    assert_eq!(
        attempts(&temp, &poll)[1],
        (2, 1, None, "queued".to_owned(), None),
        "the attempt waits for the place"
    );
    waiter.passes_ended().await;

    let scratch = temp.support.join("flows").join(&flow_run);
    std::fs::remove_dir_all(&scratch).unwrap();
    let recreated = scratch.clone();
    let held = clock.hold_while(move || recreated.exists());
    waiter.nudge();
    held.read_waits().await;
    clock.advance(5_000);
    held.release();

    // Nothing moves the clock again: the pass the held reading belongs to records the deadline.
    watched_into(&temp, &running, &flow_run, "timed_out").await;
    let (_, _, attempt, claim, state, by) = only_run(&temp, &flow_run);
    assert_eq!(
        (attempt, claim, state.as_str(), by.as_deref()),
        (1, 1, "timed_out", Some("flow_deadline"))
    );
    let (before_dispatch, deadline_stopped_at): (Option<bool>, Option<i64>) = db(&temp)
        .query_row(
            "SELECT r.cancel_before_dispatch, f.deadline_stopped_at FROM runs r, flow_runs f
             WHERE r.run_id = ?1 AND f.run_id = ?2",
            [&poll, &flow_run],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .unwrap();
    assert_eq!(before_dispatch, None, "the poll's run dispatched");
    assert_eq!(deadline_stopped_at, Some(NOW_MS + 15_000));
    assert_eq!(
        attempts(&temp, &poll)
            .iter()
            .map(|attempt| (attempt.0, attempt.2, attempt.3.as_str()))
            .collect::<Vec<_>>(),
        [(1, Some(1), "succeeded"), (2, None, "cancelled")]
    );

    std::fs::write(&release, b"").unwrap();
    assert_eq!(client.wait_for_run(&holding).await["state"], "succeeded");
    running.stop().await;
}

/// The same race on the coordinator's own path (`spec/storage/transactions.md`, step.dispatch):
/// with a place free, the evaluation that ends the poll's park claims the next attempt and takes
/// it to its boundary, its move reading the clock before the deadline. The attempt's own
/// transaction reads the clock again in its hold on the store, the second reading once the
/// attempt is `queued`, and that reading is held while the clock reaches the deadline. The
/// transaction leaves the attempt queued, and the coordinator's next evaluation records the
/// deadline with no further move of the clock and no nudge, which ends the poll's run
/// `timed_out`.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_deadline_due_in_the_coordinators_attempt_transaction_times_it_out() {
    let temp = Temp::new();
    let mut store = temp.open_store();
    temp.register_root(&mut store);
    let pin = approve(
        &temp,
        &mut store,
        "watch",
        &polled(&temp, "0435", 2, None),
        None,
    );
    approve(
        &temp,
        &mut store,
        "flow",
        &flow(
            "deadline",
            15,
            &format!("steps:\n{}", poll_step("watch", "0435", 600)),
        ),
        Some((vec![pin], vec![grant("watch", "0435", &[("tag", "plain")])])),
    );
    drop(store);

    let clock = support::HeldClock::at(NOW_MS);
    let waiter = GateWaiter::new();
    let mut config = temp.config_with(FakeVerifier::accepting(), clock.clone());
    config.waiter = waiter.clone();
    let running = start(config).await.unwrap();
    let flow_run = request(&temp, &running, "f-1").await;
    waiter.armed_at(NOW_MS + 10_000).await;
    let poll = step_runs(&temp, &flow_run)[0].1.clone();
    waiter.passes_ended().await;

    // Each reading the hold answers false for is one reading, so the count names the second
    // reading made once the attempt is `queued`; from it on, every reading waits.
    let database = temp.support.join("store").join("overcoil.db");
    let attempt_of = poll.clone();
    let (seen, holding) = (AtomicU32::new(0), AtomicBool::new(false));
    let held = clock.hold_while(move || {
        if holding.load(Ordering::SeqCst) {
            return true;
        }
        let queued = crate::support::open_database(&database)
            .and_then(|db| {
                db.query_row(
                    "SELECT EXISTS (SELECT 1 FROM poll_attempts WHERE run_id = ?1
                                    AND attempt = 2 AND state = 'queued')",
                    [&attempt_of],
                    |row| row.get::<_, bool>(0),
                )
            })
            .unwrap_or(false);
        if queued && seen.fetch_add(1, Ordering::SeqCst) + 1 == 2 {
            holding.store(true, Ordering::SeqCst);
        }
        holding.load(Ordering::SeqCst)
    });
    clock.advance(10_000);
    waiter.nudge();
    held.read_waits().await;
    assert_eq!(
        attempts(&temp, &poll)[1],
        (2, 1, None, "queued".to_owned(), None),
        "the attempt is at its boundary"
    );
    clock.advance(5_000);
    held.release();

    watched_into(&temp, &running, &flow_run, "timed_out").await;
    let (_, _, attempt, claim, state, by) = only_run(&temp, &flow_run);
    assert_eq!(
        (attempt, claim, state.as_str(), by.as_deref()),
        (1, 1, "timed_out", Some("flow_deadline"))
    );
    let (before_dispatch, deadline_stopped_at): (Option<bool>, Option<i64>) = db(&temp)
        .query_row(
            "SELECT r.cancel_before_dispatch, f.deadline_stopped_at FROM runs r, flow_runs f
             WHERE r.run_id = ?1 AND f.run_id = ?2",
            [&poll, &flow_run],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .unwrap();
    assert_eq!(before_dispatch, None, "the poll's run dispatched");
    assert_eq!(deadline_stopped_at, Some(NOW_MS + 15_000));
    assert_eq!(
        attempts(&temp, &poll)
            .iter()
            .map(|attempt| (attempt.0, attempt.2, attempt.3.as_str()))
            .collect::<Vec<_>>(),
        [(1, Some(1), "succeeded"), (2, None, "cancelled")]
    );
    running.stop().await;
}
