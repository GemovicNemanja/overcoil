//! A flow's person steps with a real runtime (`spec/policy/flows.md`, person steps;
//! `spec/policy/decisions.md`, flows): a step with `person: offer` makes its offer and settles at
//! once, and the offer outlives its flow and a restart for its lifetime; a step with
//! `person: wait` parks on the person until they open it in the app, which asks for an ordinary
//! confirmation, skip it, or its wait ends; a step with `person: skip` runs as any step in a flow
//! started by hand. Taking an offer is an ordinary run request of its child by the app, made once;
//! `offer.list` lists what the flows left; and each flow that waits for the person raises one
//! attention item. The flows and children are approved by writing their admissions, as the app's
//! approval would, the flows are requested in process, as only a debug build can, and the clock
//! is moved by hand.

#![cfg(debug_assertions)]

use crate::support;

use std::sync::Arc;
use std::sync::atomic::{AtomicI64, Ordering};
use std::time::Duration;

use serde_json::{Map, Value, json};

use overcoil_format::{Document, Risk, parse_document};
use overcoil_runtime::notifications::NotificationState;
use overcoil_runtime::serve::{Running, start};
use overcoil_runtime::watching::Change;
use overcoil_store::invocation::{BoundInputs, MixedKind, MixedScope, Scope};
use overcoil_store::open::Store;
use overcoil_store::policy::{
    Admission, ChildPin, FlowAdmission, Payload, Policy, StepGrant, UnattendedVerdict,
};
use support::{
    BOUND, Client, FakeClock, FakeNotifier, FakeVerifier, FakeWatcher, NOW_MS, Temp, outlasting,
    variant,
};

const FLOW: &str = "ac6d5b7f-2a8e-4d4f-b1b2-6e7f8091a2e1";
const PROBE: &str = "ac6d5b7f-2a8e-4d4f-b1b2-6e7f8091a2e2";

#[cfg(test)]
mod helpers {
    use super::*;

    /// A child's command ID from its suffix, as `support::variant` writes it.
    pub fn child_id(suffix: &str) -> String {
        format!("4b3a2c1d-0e9f-4a8b-9c7d-6e5f4a3b{suffix}")
    }

    /// The file beside the support directory a held child waits for.
    pub fn file(temp: &Temp, name: &str) -> std::path::PathBuf {
        temp.support.parent().unwrap().join(name)
    }

    /// A version 1 child running `script` under `/bin/sh`, with the base command's `word`.
    pub fn shell(suffix: &str, name: &str, script: &str) -> Vec<u8> {
        let argv = serde_json::to_string(&json!(["/bin/sh", "-c", script])).unwrap();
        variant(suffix, name, &argv)
    }

    /// A version 1 child that waits for the file `name` beside the support directory,
    /// [`outlasting`] any test.
    pub fn held(temp: &Temp, suffix: &str, child: &str, name: &str) -> Vec<u8> {
        outlasting(shell(
            suffix,
            child,
            &format!(
                "while [ ! -e '{}' ]; do /bin/sleep 0.01; done; exit 0",
                file(temp, name).display()
            ),
        ))
    }

    /// A version 2 work command with the child ID `suffix`, declaring the text parameter `word`,
    /// which it prints under `/bin/sh`.
    pub fn work(suffix: &str, name: &str) -> Vec<u8> {
        let argv =
            serde_json::to_string(&json!(["/bin/sh", "-c", "printf '%s' \"$OC_WORD\""])).unwrap();
        format!(
            "---\novercoil: 2\nid: \"{}\"\nname: {name}\ntitle: A work command\nrisk: low\n\
             cwd: /tmp\ntimeout_seconds: 10\nparams:\n  - name: word\n    type: text\n    \
             default: hello\n---\n\n# A work command\n\nPrints its word.\n\n## Run\n\n\
             ```argv\n{argv}\n```\n",
            child_id(suffix)
        )
        .into_bytes()
    }

    /// A flow with the ID `id`, its deadline and its `flow` block.
    pub fn flow(id: &str, name: &str, timeout_seconds: u32, block: &str) -> Vec<u8> {
        format!(
            "---\novercoil: 2\nid: \"{id}\"\nname: {name}\ntitle: A flow\nrisk: low\n\
             timeout_seconds: {timeout_seconds}\nparams:\n  - name: word\n    type: text\n    \
             default: hello\n---\n\n# A flow\n\nRuns its steps.\n\n## Run\n\n```flow\n{block}```\n"
        )
        .into_bytes()
    }

    /// One step of a flow block calling the child `suffix` with the word `hi`, with the YAML
    /// lines `members` after it.
    pub fn step(name: &str, suffix: &str, members: &str) -> String {
        format!(
            "  - id: {name}\n    command: {{id: \"{}\"}}\n    inputs: {{word: hi}}\n{members}",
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

    pub fn inputs(word: &str) -> Map<String, Value> {
        let mut inputs = Map::new();
        inputs.insert("word".to_owned(), Value::from(word));
        inputs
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

    /// The person allows the command several runs at once.
    pub async fn allow_several(app: &mut Client, command_id: &str) {
        let allowed = app
            .call(
                "decision.command_settings",
                json!({"command_id": command_id, "allow_parallel_runs": true}),
                None,
            )
            .await;
        assert!(allowed.ok, "{:?}", allowed.error);
    }

    /// Requests the flow `id` as the built-in principal, answering its run's ID once it queued.
    pub async fn request(temp: &Temp, running: &Running, id: &str, request_id: &str) -> String {
        let (run_id, state) = running
            .request_flow(
                &temp.credential().principal_id,
                id,
                &inputs("hi"),
                request_id,
            )
            .await
            .unwrap();
        assert_eq!(state, "queued", "{id}");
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

    /// A step row as the tests read it: its lane, its settlement, its reason, whether it failed
    /// and when it began.
    pub type Row = (String, Option<String>, Option<String>, Option<bool>, i64);

    pub fn row(temp: &Temp, flow_run_id: &str, step: &str, items: &str) -> Option<Row> {
        db(temp)
            .query_row(
                "SELECT lane, settled, reason, failed, began_at FROM flow_steps
                 WHERE flow_run_id = ?1 AND step = ?2 AND items_json = ?3",
                [flow_run_id, step, items],
                |row| {
                    Ok((
                        row.get(0)?,
                        row.get(1)?,
                        row.get(2)?,
                        row.get::<_, Option<i64>>(3)?.map(|failed| failed == 1),
                        row.get::<_, Option<i64>>(4)?.unwrap_or_default(),
                    ))
                },
            )
            .ok()
    }

    /// The step's latest step run and its state.
    pub fn latest_run(temp: &Temp, flow_run_id: &str, step: &str) -> Option<(String, String)> {
        db(temp)
            .query_row(
                "SELECT s.run_id, r.state FROM flow_step_runs s JOIN runs r ON r.run_id = s.run_id
                 WHERE s.flow_run_id = ?1 AND s.step = ?2 ORDER BY r.rowid DESC LIMIT 1",
                [flow_run_id, step],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .ok()
    }

    /// The offer the flow's step made, with its state.
    pub fn offer_of(temp: &Temp, flow_run_id: &str, step: &str) -> Option<(String, String)> {
        db(temp)
            .query_row(
                "SELECT offer_id, state FROM offers WHERE flow_run_id = ?1 AND step = ?2",
                [flow_run_id, step],
                |row| Ok((row.get(0)?, row.get(1)?)),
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

    /// Answers a step run's confirmation as the app does, with the fingerprint `run.pending`
    /// reports.
    pub async fn answer(app: &mut Client, run_id: &str, answer: &str) {
        let pending = app.call("run.pending", json!({}), None).await;
        let runs = pending.result.expect("run.pending answers")["runs"].clone();
        let run = runs
            .as_array()
            .unwrap()
            .iter()
            .find(|run| run["run_id"] == run_id)
            .unwrap_or_else(|| panic!("{run_id} is pending: {runs}"))
            .clone();
        let presence = if answer == "confirm" {
            app.run_presence(run_id, &run["invocation_fingerprint"])
                .await
        } else {
            Value::Null
        };
        let answered = app
            .call(
                "decision.confirm_run",
                json!({
                    "run_id": run_id,
                    "answer": answer,
                    "invocation_fingerprint": run["invocation_fingerprint"],
                    "target": null,
                    "presence": presence
                }),
                None,
            )
            .await;
        assert!(answered.ok, "{:?}", answered.error);
    }

    /// The runtime over `temp` with the clock `clock` and the notifier `notifier`.
    pub async fn start_with(
        temp: &Temp,
        clock: &Arc<FakeClock>,
        notifier: &Arc<FakeNotifier>,
    ) -> Running {
        let mut config = temp.config_with(FakeVerifier::accepting(), clock.clone());
        config.notifier = notifier.clone();
        start(config).await.unwrap()
    }

    /// [`start_with`], its roots followed through `watcher`.
    pub async fn start_watched(
        temp: &Temp,
        clock: &Arc<FakeClock>,
        notifier: &Arc<FakeNotifier>,
        watcher: &Arc<FakeWatcher>,
    ) -> Running {
        let mut config = temp.config_with(FakeVerifier::accepting(), clock.clone());
        config.notifier = notifier.clone();
        config.watcher = Arc::clone(watcher) as _;
        start(config).await.unwrap()
    }

    /// Writes the command file `name` with `bytes`, or removes it when there are none, reports
    /// the change as the platform would, and waits until `command.list` says the command `id` is
    /// there or missing.
    pub async fn put_file(
        temp: &Temp,
        client: &mut Client,
        watcher: &FakeWatcher,
        (name, id): (&str, &str),
        bytes: Option<&[u8]>,
    ) {
        match bytes {
            Some(bytes) => drop(temp.write_command(name, bytes)),
            None => std::fs::remove_file(temp.root.join(format!("{name}.md"))).unwrap(),
        }
        watcher.report(vec![Change::At(temp.root.clone())]);
        let expected = if bytes.is_some() { "valid" } else { "missing" };
        tokio::time::timeout(BOUND, async {
            loop {
                let listed = client.call("command.list", json!({}), None).await;
                let listed = listed.result.unwrap();
                if listed["items"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .any(|entry| entry["id"] == id && entry["catalogue_state"] == expected)
                {
                    return;
                }
                tokio::time::sleep(Duration::from_millis(25)).await;
            }
        })
        .await
        .unwrap_or_else(|_| panic!("{name} never read {expected}"));
    }

    /// The items `offer.list` lists.
    pub async fn listed(client: &mut Client) -> Vec<Value> {
        let listed = client.call("offer.list", json!({}), None).await;
        assert!(listed.ok, "{:?}", listed.error);
        listed.result.unwrap()["items"].as_array().unwrap().clone()
    }

    /// Requests the probe flow and waits for it to end. Every running flow is evaluated in the
    /// order its run was requested, so once the probe, requested later, has ended, the runtime
    /// has evaluated every earlier flow at least once at the clock's reading now.
    pub async fn probe(temp: &Temp, running: &Running, client: &mut Client, request_id: &str) {
        let probe = request(temp, running, PROBE, request_id).await;
        assert_eq!(client.wait_for_run(&probe).await["state"], "succeeded");
    }
}

use helpers::*;

/// The `person-steps.json` case whose run is unattended and whose step behaves otherwise in a
/// flow started by hand, which `tests/it/scheduled_flows.rs` drives in a flow a schedule requests.
const PERSON_CASES_DRIVEN_APART: &[&str] = &["skip-unattended"];

/// The `person-steps.json` cases whose run is unattended that are driven in a flow started by
/// hand: an offer step does the same in both (`spec/policy/flows.md`, person steps), so the
/// case's offer is made and ends as it says. `tests/it/scheduled_flows.rs` makes one in a flow a
/// schedule requests.
const UNATTENDED_OFFERS_DRIVEN_BY_HAND: &[&str] = &[
    "offer-unattended",
    "an-offer-outlives-its-flow",
    "an-offer-taken",
    "an-offer-taken-twice",
    "an-offer-while-its-child-runs",
    "an-offer-once-its-childs-run-ended",
    "an-offer-while-its-child-allows-several-runs",
    "an-offer-at-the-last-second-of-its-lifetime",
    "an-offer-one-second-past-its-lifetime",
    "an-offer-that-outlives-24-hours",
    "an-offer-one-second-past-its-own-lifetime",
    "an-offer-at-the-last-second-of-the-longest-lifetime",
    "an-offers-child-changed",
    "an-offer-while-its-childs-file-is-gone",
    "an-offer-while-its-flows-file-is-gone",
    "an-offer-whose-childs-file-is-back",
    "an-offer-that-expires-while-its-childs-file-is-gone",
    "an-offers-child-archived",
    "an-offer-dismissed",
];

#[cfg(test)]
mod cases {
    use super::*;

    /// What a case left of the step, as its `expected.step` names it: `parked` while it waits on
    /// the person, `awaiting_confirmation` or `dispatched` by its latest run, and otherwise how it
    /// settled, a failed run as `failed`.
    pub fn step_state(temp: &Temp, flow_run: &str) -> Option<String> {
        let (lane, settled, _, failed, _) = row(temp, flow_run, "deploy", "[]")?;
        Some(match lane.as_str() {
            "parked" => "parked".to_owned(),
            "settled" if failed == Some(true) => "failed".to_owned(),
            "settled" => settled.unwrap_or_default(),
            _ => match latest_run(temp, flow_run, "deploy")?.1.as_str() {
                "awaiting_confirmation" => "awaiting_confirmation".to_owned(),
                "starting" | "running" => "dispatched".to_owned(),
                other => other.to_owned(),
            },
        })
    }

    /// Drives one case of `spec/policy/fixtures/person-steps.json`: a flow of one step, `deploy`,
    /// with the case's person, grant, wait and offer lifetime, then each event at its instant, in
    /// seconds after the step began, and what the case expects of the step, its offer and the last
    /// decision refused.
    pub async fn drive(name: &str, input: &Value, expected: &Value) {
        let temp = Temp::new();
        let mut store = temp.open_store();
        temp.register_root(&mut store);
        let child_bytes = held(&temp, "0301", "deploy-child", "go");
        let child = approve(&temp, &mut store, "deploy-child", &child_bytes, None);
        let quick = approve(
            &temp,
            &mut store,
            "quick",
            &shell("0302", "quick", "exit 0"),
            None,
        );
        let events = input["events"].as_array().unwrap();
        let timeout = if events.iter().any(|event| event["event"] == "deadline") {
            600
        } else {
            86_400
        };
        let mut members = String::new();
        if let Some(person) = input["person"].as_str() {
            members.push_str(&format!("    person: {person}\n"));
        }
        if let Some(wait) = input["wait_seconds"].as_u64() {
            members.push_str(&format!("    wait_seconds: {wait}\n"));
        }
        if let Some(lifetime) = input["offer_seconds"].as_u64() {
            members.push_str(&format!("    offer_seconds: {lifetime}\n"));
        }
        let grants = match input["grant_policy"].as_str() {
            Some("allow_scoped") => vec![grant("deploy", "0301", Policy::AllowScoped)],
            Some("confirm") => vec![grant("deploy", "0301", Policy::Confirm)],
            None => Vec::new(),
            Some(other) => panic!("{name}: no grant policy {other}"),
        };
        approve(
            &temp,
            &mut store,
            "flow",
            &flow(
                FLOW,
                "release",
                timeout,
                &format!("steps:\n{}", step("deploy", "0301", &members)),
            ),
            Some((vec![child.clone()], grants)),
        );
        approve(
            &temp,
            &mut store,
            "probe",
            &flow(
                PROBE,
                "probe",
                60,
                &format!("steps:\n{}", step("only", "0302", "")),
            ),
            Some((
                vec![quick],
                vec![grant("only", "0302", Policy::AllowScoped)],
            )),
        );
        drop(store);

        let clock = Arc::new(FakeClock(AtomicI64::new(NOW_MS)));
        let notifier = FakeNotifier::with(NotificationState::Authorized);
        let watcher = FakeWatcher::new();
        let mut running = start_watched(&temp, &clock, &notifier, &watcher).await;
        let mut client = local(&temp, &running).await;
        let mut app_client = app(&running).await;
        let child_file = ("deploy-child", child_id("0301"));
        let child_file = (child_file.0, child_file.1.as_str());
        let flow_run = request(&temp, &running, FLOW, "f-1").await;
        let began = until(&format!("{name}: the step began"), || {
            row(&temp, &flow_run, "deploy", "[]").map(|row| row.4)
        })
        .await;
        let mut refusal: Option<String> = None;
        let mut child_run: Option<String> = None;
        for (index, event) in events.iter().enumerate() {
            clock.0.store(
                began + event["at"].as_i64().unwrap() * 1_000,
                Ordering::SeqCst,
            );
            let offer_id = || offer_of(&temp, &flow_run, "deploy").map(|(id, _)| id);
            match event["event"].as_str().unwrap() {
                "open" | "skip" => {
                    let answered = app_client
                        .call(
                            "decision.answer_wait",
                            json!({"run_id": flow_run, "step": "deploy", "item": null,
                                   "answer": event["event"]}),
                            None,
                        )
                        .await;
                    assert!(answered.ok, "{name}: {:?}", answered.error);
                    if event["event"] == "open" {
                        let step_run = answered.result.unwrap()["step_run_id"]
                            .as_str()
                            .unwrap()
                            .to_owned();
                        assert_eq!(run_state(&temp, &step_run), "awaiting_confirmation");
                    }
                }
                "confirm" | "decline" => {
                    let (step_run, _) = latest_run(&temp, &flow_run, "deploy").unwrap();
                    answer(&mut app_client, &step_run, event["event"].as_str().unwrap()).await;
                }
                "confirmation_expired" => {
                    let (step_run, _) = latest_run(&temp, &flow_run, "deploy").unwrap();
                    until(&format!("{name}: the confirmation expired"), || {
                        (run_state(&temp, &step_run) == "rejected").then_some(())
                    })
                    .await;
                }
                "restart" => {
                    drop(client);
                    drop(app_client);
                    running.stop().await;
                    running = start_watched(&temp, &clock, &notifier, &watcher).await;
                    client = local(&temp, &running).await;
                    app_client = app(&running).await;
                }
                "observe" => probe(&temp, &running, &mut client, &format!("p-{index}")).await,
                "deadline" | "flow_ends" => {
                    client.wait_for_run(&flow_run).await;
                }
                "take" | "dismiss" => {
                    let offer_id = offer_id().unwrap();
                    let (op, params) = if event["event"] == "take" {
                        (
                            "decision.take_offer",
                            json!({"offer_id": offer_id, "sensitive_inputs": {}}),
                        )
                    } else {
                        ("decision.dismiss_offer", json!({"offer_id": offer_id}))
                    };
                    let decided = app_client.call(op, params, None).await;
                    refusal = decided.error.map(|error| error.code);
                }
                "child_runs" => {
                    let requested = client
                        .call(
                            "run.request",
                            json!({"command": child_file.1, "inputs": {}, "expected_schema_digest": null}),
                            Some("c-1"),
                        )
                        .await;
                    assert!(requested.ok, "{name}: {:?}", requested.error);
                    let run_id = requested.result.unwrap()["run_id"]
                        .as_str()
                        .unwrap()
                        .to_owned();
                    client.wait_until_running(&run_id).await;
                    child_run = Some(run_id);
                }
                "child_run_ends" => {
                    std::fs::write(file(&temp, "go"), b"").unwrap();
                    let ended = client.wait_for_run(child_run.as_deref().unwrap()).await;
                    assert_eq!(ended["state"], "succeeded", "{name}");
                }
                "allow_several" => allow_several(&mut app_client, child_file.1).await,
                "child_changed" => {
                    approve(
                        &temp,
                        &mut temp.open_store(),
                        "deploy-child",
                        &child_bytes,
                        None,
                    );
                }
                "child_file_gone" => {
                    put_file(&temp, &mut client, &watcher, child_file, None).await;
                }
                "child_file_back" => {
                    put_file(&temp, &mut client, &watcher, child_file, Some(&child_bytes)).await;
                }
                "flow_file_gone" => {
                    put_file(&temp, &mut client, &watcher, ("flow", FLOW), None).await;
                }
                "child_archived" => {
                    let archived = app_client
                        .call(
                            "decision.archive_command",
                            json!({"command_id": child_file.1,
                                   "full_file_revision": overcoil_format::full_file_revision(&child_bytes)}),
                            None,
                        )
                        .await;
                    assert!(archived.ok, "{name}: {:?}", archived.error);
                }
                other => panic!("{name}: no event {other}"),
            }
        }

        let expected_step = expected["step"].as_str().unwrap();
        until(&format!("{name}: the step is {expected_step}"), || {
            (step_state(&temp, &flow_run).as_deref() == Some(expected_step)).then_some(())
        })
        .await;
        // `run.steps` closes the offers that ended before it reads them.
        let listed = client
            .call("run.steps", json!({"run_id": flow_run}), None)
            .await;
        assert!(listed.ok, "{name}: {:?}", listed.error);
        assert_eq!(
            offer_of(&temp, &flow_run, "deploy").map(|(_, state)| state),
            expected["offer"].as_str().map(str::to_owned),
            "{name}"
        );
        assert_eq!(
            refusal.as_deref(),
            expected["refusal"].as_str(),
            "{name}: the last refusal"
        );
        std::fs::write(file(&temp, "go"), b"").unwrap();
        drop(client);
        drop(app_client);
        running.stop().await;
    }
}

use cases::*;

/// Every case of `spec/policy/fixtures/person-steps.json` through a real runtime, each in a
/// world of its own; the one a flow started by hand can't make is driven apart, and the
/// unattended offers are made in a flow started by hand, where an offer step does the same.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn every_person_step_case() {
    let manifest = overcoil_fixtures::Manifest::load("policy", "person-steps").unwrap();
    let names: Vec<&str> = manifest
        .cases
        .iter()
        .map(|case| case.name.as_str())
        .collect();
    for name in PERSON_CASES_DRIVEN_APART {
        assert!(names.contains(name), "no case {name}");
    }
    for name in UNATTENDED_OFFERS_DRIVEN_BY_HAND {
        assert!(names.contains(name), "no case {name}");
    }
    let mut driven = 0;
    for case in &manifest.cases {
        if PERSON_CASES_DRIVEN_APART.contains(&case.name.as_str()) {
            continue;
        }
        driven += 1;
        let input = &case.input().unwrap()["json"];
        if input["run"] == "unattended" {
            assert!(
                UNATTENDED_OFFERS_DRIVEN_BY_HAND.contains(&case.name.as_str()),
                "{} is unattended",
                case.name
            );
        }
        drive(&case.name, input, case.expected().unwrap()).await;
    }
    assert_eq!(driven, names.len() - PERSON_CASES_DRIVEN_APART.len());
}

/// A flow that offers one step and parks another on the person: `offer.list` lists both, the
/// offer with its reason and inputs and the waiting step with none, each with when it ends; the
/// flow raises one attention item, `flow.<run ID>`, posted once, however many things of it wait,
/// a step run's confirmation included, which counts under it and not on its own. The offer
/// outlives the flow, and once the person takes it, an ordinary run of its child the app
/// requested, which names the offer, nothing of the flow waits and the item clears, which takes
/// its notice back.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn what_a_flow_leaves_for_the_person_is_listed_under_one_item() {
    let temp = Temp::new();
    let mut store = temp.open_store();
    temp.register_root(&mut store);
    let offered = approve(
        &temp,
        &mut store,
        "remove",
        &held(&temp, "0311", "remove", "go"),
        None,
    );
    let waits = approve(
        &temp,
        &mut store,
        "deploy",
        &held(&temp, "0312", "deploy", "go"),
        None,
    );
    approve(
        &temp,
        &mut store,
        "flow",
        &flow(
            FLOW,
            "release",
            86_400,
            &format!(
                "steps:\n{}{}",
                step("remove", "0311", "    person: offer\n"),
                step(
                    "deploy",
                    "0312",
                    "    person: wait\n    wait_seconds: 3600\n"
                ),
            ),
        ),
        Some((
            vec![offered, waits],
            vec![grant("deploy", "0312", Policy::Confirm)],
        )),
    );
    drop(store);

    let clock = Arc::new(FakeClock(AtomicI64::new(NOW_MS)));
    let notifier = FakeNotifier::with(NotificationState::Authorized);
    let running = start_with(&temp, &clock, &notifier).await;
    let mut client = local(&temp, &running).await;
    let mut app_client = app(&running).await;
    let flow_run = request(&temp, &running, FLOW, "f-1").await;
    until("the step parked", || {
        row(&temp, &flow_run, "deploy", "[]")
            .filter(|row| row.0 == "parked")
            .map(drop)
    })
    .await;
    let item = format!("flow.{flow_run}");
    until("the flow's item opened", || {
        notifier.items().contains(&item).then_some(())
    })
    .await;
    assert_eq!(attention(&mut client).await, 1);

    let listed = client.call("offer.list", json!({}), None).await;
    assert!(listed.ok, "{:?}", listed.error);
    let listed = listed.result.unwrap();
    let items = listed["items"].as_array().unwrap();
    assert_eq!(items.len(), 2, "{listed:?}");
    let (offer, waiting) = (&items[0], &items[1]);
    assert_eq!(offer["kind"], "offer");
    assert_eq!(offer["step"], "remove");
    assert_eq!(offer["reason"], "person_offer");
    assert_eq!(offer["inputs"], json!({"word": "hi"}));
    assert_eq!(offer["child"]["name"], "remove");
    assert_eq!(offer["flow"]["name"], "release");
    assert_eq!(
        offer["expires_at"],
        overcoil_store::instant::to_time(NOW_MS + 86_400_000)
    );
    assert_eq!(waiting["kind"], "waiting_step");
    assert_eq!(waiting["step"], "deploy");
    assert_eq!(waiting["offer_id"], Value::Null);
    assert_eq!(waiting["inputs"], Value::Null);
    assert_eq!(waiting["reason"], Value::Null);
    assert_eq!(waiting["child"]["name"], "deploy");
    assert_eq!(
        waiting["expires_at"],
        overcoil_store::instant::to_time(NOW_MS + 3_600_000)
    );
    let of_run = client
        .call("offer.list", json!({"run_id": flow_run}), None)
        .await;
    assert_eq!(of_run.result.unwrap()["items"], listed["items"]);

    // Opened, the step's run waits for its confirmation, under the flow's item alone.
    let opened = app_client
        .call(
            "decision.answer_wait",
            json!({"run_id": flow_run, "step": "deploy", "item": null, "answer": "open"}),
            None,
        )
        .await;
    assert!(opened.ok, "{:?}", opened.error);
    let step_run = opened.result.unwrap()["step_run_id"]
        .as_str()
        .unwrap()
        .to_owned();
    assert_eq!(run_state(&temp, &step_run), "awaiting_confirmation");
    assert_eq!(attention(&mut client).await, 1);
    // A step run is no flow: offer.list refuses it.
    let refused = client
        .call("offer.list", json!({"run_id": step_run}), None)
        .await
        .error
        .unwrap();
    assert_eq!(refused.code, "invalid_params");
    assert_eq!(refused.details["reason"], "not_a_flow");

    // Declined, the step fails and the flow ends; its offer outlives it.
    answer(&mut app_client, &step_run, "decline").await;
    assert_eq!(client.wait_for_run(&flow_run).await["state"], "failed");
    let still = client.call("offer.list", json!({}), None).await;
    assert_eq!(still.result.unwrap()["items"].as_array().unwrap().len(), 1);
    assert_eq!(attention(&mut client).await, 1);

    assert!(
        notifier.withdrawn().is_empty(),
        "the offer still waits under the flow's item"
    );

    // Taken, the offer is a run of its child the app requested, which names it.
    let offer_id = offer["offer_id"].as_str().unwrap();
    let taken = app_client
        .call(
            "decision.take_offer",
            json!({"offer_id": offer_id, "sensitive_inputs": {}}),
            None,
        )
        .await;
    assert!(taken.ok, "{:?}", taken.error);
    let taken = taken.result.unwrap();
    assert_eq!(taken["offer_id"], offer_id);
    let taken_run = taken["run_id"].as_str().unwrap().to_owned();
    let status = app_client
        .call("run.status", json!({"run_id": taken_run}), None)
        .await;
    assert!(status.ok, "{:?}", status.error);
    let run = status.result.unwrap()["run"].clone();
    assert_eq!(run["requested_by"]["principal_kind"], "app");
    assert_eq!(run["command"]["name"], "remove");
    assert_eq!(run["inputs"], json!({"word": "hi"}));
    assert_eq!(
        run["offer"],
        json!({"offer_id": offer_id, "run_id": flow_run, "step": "remove", "items": []})
    );
    assert_eq!(run.get("parent"), None, "a taken run is no step run");
    let posted = || {
        notifier
            .items()
            .iter()
            .filter(|posted| **posted == item)
            .count()
    };
    assert_eq!(posted(), 1, "the flow's item posted once");
    until("the flow's item cleared", || {
        (attention_now(&temp) == 0).then_some(())
    })
    .await;
    // The runtime clears the item at the end of the evaluation whose commit emptied the rows,
    // after they read so, and takes its notice back then: nothing waits under it any more.
    attention_reaches(&mut client, 0).await;
    assert_eq!(attention(&mut client).await, 0);
    assert_eq!(notifier.withdrawn(), std::slice::from_ref(&item));
    assert_eq!(
        client
            .call("offer.list", json!({}), None)
            .await
            .result
            .unwrap()["items"],
        json!([])
    );
    std::fs::write(file(&temp, "go"), b"").unwrap();
    client.wait_for_run(&taken_run).await;
    running.stop().await;
}

/// `spec/policy/flows.md`, while a file is gone: while the child's file, or the file of the flow
/// that made it, is missing, an open offer is left out of `offer.list`, its notice is withdrawn and
/// its item counts for nothing, and taking it is `command_unavailable`, across a restart too. Back,
/// the same offer waits again, notifies, and is taken.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn an_offer_waits_only_while_its_files_are_there() {
    let child_bytes = shell("0315", "remove", "exit 0");
    let flow_bytes = flow(
        FLOW,
        "release",
        86_400,
        &format!("steps:\n{}", step("remove", "0315", "    person: offer\n")),
    );
    let child = child_id("0315");
    for (what, bytes) in [
        (("remove", child.as_str()), &child_bytes),
        (("flow", FLOW), &flow_bytes),
    ] {
        let name = what.0;
        let temp = Temp::new();
        let mut store = temp.open_store();
        temp.register_root(&mut store);
        let offered = approve(&temp, &mut store, "remove", &child_bytes, None);
        approve(
            &temp,
            &mut store,
            "flow",
            &flow_bytes,
            Some((vec![offered], Vec::new())),
        );
        drop(store);

        let clock = Arc::new(FakeClock(AtomicI64::new(NOW_MS)));
        let notifier = FakeNotifier::with(NotificationState::Authorized);
        let watcher = FakeWatcher::new();
        let running = start_watched(&temp, &clock, &notifier, &watcher).await;
        let mut client = local(&temp, &running).await;
        let flow_run = request(&temp, &running, FLOW, "f-1").await;
        assert_eq!(client.wait_for_run(&flow_run).await["state"], "succeeded");
        let before = listed(&mut client).await;
        assert_eq!(before.len(), 1, "{name}: {before:?}");
        attention_reaches(&mut client, 1).await;
        let item = format!("flow.{flow_run}");

        put_file(&temp, &mut client, &watcher, what, None).await;
        assert_eq!(listed(&mut client).await, Vec::<Value>::new(), "{name}");
        let of_run = client
            .call("offer.list", json!({"run_id": flow_run}), None)
            .await;
        assert_eq!(of_run.result.unwrap()["items"], json!([]), "{name}");
        until("the flow's notice was withdrawn", || {
            notifier.withdrawn().contains(&item).then_some(())
        })
        .await;
        drop(client);
        running.stop().await;

        let notifier = FakeNotifier::with(NotificationState::Authorized);
        let running = start_watched(&temp, &clock, &notifier, &watcher).await;
        let mut client = local(&temp, &running).await;
        let mut app_client = app(&running).await;
        assert_eq!(listed(&mut client).await, Vec::<Value>::new(), "{name}");
        let take = json!({"offer_id": before[0]["offer_id"], "sensitive_inputs": {}});
        let refused = app_client
            .call("decision.take_offer", take.clone(), None)
            .await
            .error
            .unwrap_or_else(|| panic!("{name}: the take is refused"));
        assert_eq!(refused.code, "command_unavailable", "{name}");
        assert_eq!(refused.details["reason"], "missing", "{name}");
        assert_eq!(
            offer_of(&temp, &flow_run, "remove").unwrap().1,
            "open",
            "{name}"
        );
        assert!(!notifier.items().contains(&item), "{name}");

        put_file(&temp, &mut client, &watcher, what, Some(bytes)).await;
        assert_eq!(listed(&mut client).await, before, "{name}");
        until("the flow's notice posted again", || {
            notifier.items().contains(&item).then_some(())
        })
        .await;
        let taken = app_client.call("decision.take_offer", take, None).await;
        assert!(taken.ok, "{name}: {:?}", taken.error);
        let run_id = taken.result.unwrap()["run_id"].as_str().unwrap().to_owned();
        client.wait_for_run(&run_id).await;
        running.stop().await;
    }
}

/// `spec/storage/transactions.md`, `offer.close`: a tombstone alone ends an offer of the archived
/// command, as for a child with no approval to revoke, but not one from before the offer was made.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn an_archive_since_the_offer_ends_it_with_no_approval_revoked() {
    let temp = Temp::new();
    let mut store = temp.open_store();
    temp.register_root(&mut store);
    let child_bytes = shell("0316", "remove", "exit 0");
    let offered = approve(&temp, &mut store, "remove", &child_bytes, None);
    approve(
        &temp,
        &mut store,
        "flow",
        &flow(
            FLOW,
            "release",
            86_400,
            &format!("steps:\n{}", step("remove", "0316", "    person: offer\n")),
        ),
        Some((vec![offered], Vec::new())),
    );
    drop(store);
    let clock = Arc::new(FakeClock(AtomicI64::new(NOW_MS)));
    let notifier = FakeNotifier::with(NotificationState::Authorized);
    let running = start_with(&temp, &clock, &notifier).await;
    let mut client = local(&temp, &running).await;
    let flow_run = request(&temp, &running, FLOW, "f-1").await;
    client.wait_for_run(&flow_run).await;
    for (archived_at, left) in [(NOW_MS - 1, 1), (NOW_MS, 0)] {
        db(&temp)
            .execute(
                "INSERT INTO tombstones (command_id, archived_at, root_id, path,
                    full_file_revision) VALUES (?1, ?2, ?3, 'remove.md', ?4)",
                rusqlite::params![
                    child_id("0316"),
                    archived_at,
                    temp.root_id,
                    overcoil_format::full_file_revision(&child_bytes)
                ],
            )
            .unwrap();
        assert_eq!(listed(&mut client).await.len(), left, "{archived_at}");
    }
    assert_eq!(
        offer_of(&temp, &flow_run, "remove").unwrap().1,
        "child_changed"
    );
    running.stop().await;
}

/// `spec/protocol/operations.md`, `offer.list`: what a flow leaves at one instant is listed in
/// step row order, whatever its kind, so a waiting step written before an offering step is
/// listed before its offer.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn what_a_flow_leaves_at_one_instant_is_listed_in_step_row_order() {
    let temp = Temp::new();
    let mut store = temp.open_store();
    temp.register_root(&mut store);
    let waits = approve(
        &temp,
        &mut store,
        "deploy",
        &held(&temp, "0371", "deploy", "go"),
        None,
    );
    let offered = approve(
        &temp,
        &mut store,
        "remove",
        &held(&temp, "0372", "remove", "go"),
        None,
    );
    approve(
        &temp,
        &mut store,
        "flow",
        &flow(
            FLOW,
            "release",
            86_400,
            &format!(
                "steps:\n{}{}",
                step(
                    "deploy",
                    "0371",
                    "    person: wait\n    wait_seconds: 3600\n"
                ),
                step("remove", "0372", "    person: offer\n    needs: []\n"),
            ),
        ),
        Some((
            vec![waits, offered],
            vec![grant("deploy", "0371", Policy::Confirm)],
        )),
    );
    drop(store);

    let clock = Arc::new(FakeClock(AtomicI64::new(NOW_MS)));
    let notifier = FakeNotifier::with(NotificationState::Authorized);
    let running = start_with(&temp, &clock, &notifier).await;
    let mut client = local(&temp, &running).await;
    let mut app_client = app(&running).await;
    let flow_run = request(&temp, &running, FLOW, "f-1").await;
    until("the step parked and the offer was made", || {
        (row(&temp, &flow_run, "deploy", "[]").is_some_and(|row| row.0 == "parked")
            && offer_of(&temp, &flow_run, "remove").is_some())
        .then_some(())
    })
    .await;
    let listed = client.call("offer.list", json!({}), None).await;
    assert!(listed.ok, "{:?}", listed.error);
    let listed = listed.result.unwrap();
    let items = listed["items"].as_array().unwrap();
    assert_eq!(items.len(), 2, "{listed:?}");
    assert_eq!(items[0]["made_at"], items[1]["made_at"], "{listed:?}");
    assert_eq!(
        (&items[0]["step"], &items[1]["step"]),
        (&json!("deploy"), &json!("remove")),
        "{listed:?}"
    );

    let skipped = app_client
        .call(
            "decision.answer_wait",
            json!({"run_id": flow_run, "step": "deploy", "item": null, "answer": "skip"}),
            None,
        )
        .await;
    assert!(skipped.ok, "{:?}", skipped.error);
    assert_eq!(client.wait_for_run(&flow_run).await["state"], "succeeded");
    running.stop().await;
}

#[cfg(test)]
mod counting {
    use super::*;

    /// The attention count `runtime.status` reports.
    pub async fn attention(client: &mut Client) -> Value {
        client
            .call("runtime.status", json!({}), None)
            .await
            .result
            .unwrap()["attention_items"]
            .clone()
    }

    /// Waits until `runtime.status` reports `count` attention items: the runtime reconciles a
    /// flow's item at the end of the evaluation whose commit changed what it reads, so the rows
    /// can say it before `runtime.status` does. The bound is one no healthy runtime reaches.
    pub async fn attention_reaches(client: &mut Client, count: u64) {
        tokio::time::timeout(BOUND, async {
            while attention(client).await != count {
                tokio::time::sleep(Duration::from_millis(25)).await;
            }
        })
        .await
        .unwrap_or_else(|_| panic!("runtime.status never reported {count} attention items"));
    }

    /// Whether anything of a flow waits for the person, as the attention item reads the rows.
    pub fn attention_now(temp: &Temp) -> i64 {
        db(temp)
            .query_row(
                "SELECT (SELECT count(*) FROM offers WHERE state = 'open')
                      + (SELECT count(*) FROM flow_steps WHERE lane = 'parked' AND parked_on = 'person')
                      + (SELECT count(*) FROM runs WHERE state = 'awaiting_confirmation')",
                [],
                |row| row.get(0),
            )
            .unwrap()
    }
}

use counting::*;

/// `spec/policy/decisions.md`, `decision.answer_wait`, `decision.take_offer` and
/// `decision.dismiss_offer`: a run ID naming no run is `run_not_found`; a run that is no flow's,
/// a step not declared with `person: wait`, an item a step doesn't have and an absent `item` are
/// `invalid_params` at the member; a step not parked on the person now is `not_found` with `waiting_step`; an
/// offer ID no offer has is `not_found` with `offer`, and a closed one `offer_closed` with how it
/// closed; a sensitive input the offer doesn't hold is `invalid_params`. None is served on the
/// protocol endpoint.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn the_person_step_decisions_refuse_what_they_cant_decide() {
    let temp = Temp::new();
    let mut store = temp.open_store();
    temp.register_root(&mut store);
    let offered = approve(
        &temp,
        &mut store,
        "remove",
        &held(&temp, "0321", "remove", "go"),
        None,
    );
    let waits = approve(
        &temp,
        &mut store,
        "deploy",
        &held(&temp, "0322", "deploy", "go"),
        None,
    );
    approve(
        &temp,
        &mut store,
        "flow",
        &flow(
            FLOW,
            "release",
            86_400,
            &format!(
                "steps:\n{}{}{}",
                step("remove", "0321", "    person: offer\n"),
                step(
                    "deploy",
                    "0322",
                    "    person: wait\n    wait_seconds: 3600\n"
                ),
                step("after", "0322", ""),
            ),
        ),
        Some((
            vec![offered, waits],
            vec![
                grant("deploy", "0322", Policy::Confirm),
                grant("after", "0322", Policy::AllowScoped),
            ],
        )),
    );
    drop(store);

    let clock = Arc::new(FakeClock(AtomicI64::new(NOW_MS)));
    let notifier = FakeNotifier::with(NotificationState::Authorized);
    let running = start_with(&temp, &clock, &notifier).await;
    let mut client = local(&temp, &running).await;
    let mut app_client = app(&running).await;
    let flow_run = request(&temp, &running, FLOW, "f-1").await;
    until("the step parked", || {
        row(&temp, &flow_run, "deploy", "[]")
            .filter(|row| row.0 == "parked")
            .map(drop)
    })
    .await;
    let offer_id = offer_of(&temp, &flow_run, "remove").unwrap().0;

    let wait = |run_id: &str, step: &str, item: Value| json!({"run_id": run_id, "step": step, "item": item, "answer": "skip"});
    for (params, code, field, resource) in [
        (
            wait("run_01j8x3n1b3c5d7e9f1g3h5j7k9", "deploy", Value::Null),
            "run_not_found",
            None,
            None,
        ),
        (
            wait(&flow_run, "after", Value::Null),
            "invalid_params",
            Some("/params/step"),
            None,
        ),
        (
            wait(&flow_run, "missing", Value::Null),
            "invalid_params",
            Some("/params/step"),
            None,
        ),
        (
            wait(&flow_run, "deploy", json!(0)),
            "invalid_params",
            Some("/params/item"),
            None,
        ),
        (
            json!({"run_id": flow_run, "step": "deploy", "answer": "skip"}),
            "invalid_params",
            Some("/params/item"),
            None,
        ),
    ] {
        let refused = app_client
            .call("decision.answer_wait", params.clone(), None)
            .await
            .error
            .unwrap_or_else(|| panic!("{params} is refused"));
        assert_eq!(refused.code, code, "{params}");
        assert_eq!(refused.field.as_deref(), field, "{params}");
        assert_eq!(
            refused.details.get("resource").and_then(Value::as_str),
            resource,
            "{params}"
        );
    }
    let take = |offer_id: &str, sensitive: Value| json!({"offer_id": offer_id, "sensitive_inputs": sensitive});
    let refused = app_client
        .call(
            "decision.take_offer",
            take(&offer_id, json!({"word": "hi"})),
            None,
        )
        .await
        .error
        .unwrap();
    assert_eq!(refused.code, "invalid_params");
    assert_eq!(refused.field.as_deref(), Some("/params/sensitive_inputs"));
    for op in ["decision.take_offer", "decision.dismiss_offer"] {
        let refused = app_client
            .call(
                op,
                json!({"offer_id": "ofr_01j8x3n1b3c5d7e9f1g3h5j7k9", "sensitive_inputs": {}}),
                None,
            )
            .await
            .error
            .unwrap();
        // The dismissal's parameters hold no `sensitive_inputs`, so its refusal is the member's.
        if op == "decision.take_offer" {
            assert_eq!(refused.code, "not_found", "{op}");
            assert_eq!(refused.details["resource"], "offer", "{op}");
        } else {
            assert_eq!(refused.code, "invalid_params", "{op}");
        }
    }
    // Nothing on the protocol endpoint makes one of these decisions.
    for (op, params) in [
        (
            "decision.answer_wait",
            wait(&flow_run, "deploy", Value::Null),
        ),
        ("decision.take_offer", take(&offer_id, json!({}))),
        ("decision.dismiss_offer", json!({"offer_id": offer_id})),
    ] {
        let refused = client.call(op, params, None).await.error.unwrap();
        assert_eq!(refused.code, "approval_channel_required", "{op}");
    }

    // Skipped, the step settles with `person_skipped`, and the flow goes on.
    let skipped = app_client
        .call(
            "decision.answer_wait",
            wait(&flow_run, "deploy", Value::Null),
            None,
        )
        .await;
    assert!(skipped.ok, "{:?}", skipped.error);
    assert_eq!(skipped.result.unwrap()["step_run_id"], Value::Null);
    let (_, settled, reason, _, _) = row(&temp, &flow_run, "deploy", "[]").unwrap();
    assert_eq!(
        (settled.as_deref(), reason.as_deref()),
        (Some("skipped"), Some("person_skipped"))
    );
    let refused = app_client
        .call(
            "decision.answer_wait",
            wait(&flow_run, "deploy", Value::Null),
            None,
        )
        .await
        .error
        .unwrap();
    assert_eq!(refused.code, "not_found");
    assert_eq!(refused.details["resource"], "waiting_step");

    // Dismissed, the offer is closed, and neither a take nor another dismissal reaches it.
    let dismissed = app_client
        .call(
            "decision.dismiss_offer",
            json!({"offer_id": offer_id}),
            None,
        )
        .await;
    assert!(dismissed.ok, "{:?}", dismissed.error);
    for (op, params) in [
        ("decision.take_offer", take(&offer_id, json!({}))),
        ("decision.dismiss_offer", json!({"offer_id": offer_id})),
    ] {
        let refused = app_client.call(op, params, None).await.error.unwrap();
        assert_eq!(refused.code, "offer_closed", "{op}");
        assert_eq!(refused.details["state"], "dismissed", "{op}");
    }
    std::fs::write(file(&temp, "go"), b"").unwrap();
    assert_eq!(client.wait_for_run(&flow_run).await["state"], "succeeded");
    running.stop().await;
}

/// `spec/policy/decisions.md`, `decision.answer_wait`: a step whose wait has passed is no longer
/// parked on the person, even before an evaluation settles it, so neither skipping nor opening
/// it reaches it, and it settles skipped with `wait_expired`, never `person_skipped`.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_waiting_step_past_its_wait_is_neither_skipped_nor_opened() {
    let temp = Temp::new();
    let mut store = temp.open_store();
    temp.register_root(&mut store);
    let waits = approve(
        &temp,
        &mut store,
        "deploy",
        &held(&temp, "0361", "deploy", "go"),
        None,
    );
    let quick = approve(
        &temp,
        &mut store,
        "quick",
        &shell("0362", "quick", "exit 0"),
        None,
    );
    approve(
        &temp,
        &mut store,
        "flow",
        &flow(
            FLOW,
            "release",
            86_400,
            &format!(
                "steps:\n{}",
                step("deploy", "0361", "    person: wait\n    wait_seconds: 60\n")
            ),
        ),
        Some((vec![waits], vec![grant("deploy", "0361", Policy::Confirm)])),
    );
    approve(
        &temp,
        &mut store,
        "probe",
        &flow(
            PROBE,
            "probe",
            60,
            &format!("steps:\n{}", step("only", "0362", "")),
        ),
        Some((
            vec![quick],
            vec![grant("only", "0362", Policy::AllowScoped)],
        )),
    );
    drop(store);

    let clock = Arc::new(FakeClock(AtomicI64::new(NOW_MS)));
    let notifier = FakeNotifier::with(NotificationState::Authorized);
    let running = start_with(&temp, &clock, &notifier).await;
    let mut client = local(&temp, &running).await;
    let mut app_client = app(&running).await;
    let flow_run = request(&temp, &running, FLOW, "f-1").await;
    let began = until("the step parked", || {
        row(&temp, &flow_run, "deploy", "[]")
            .filter(|row| row.0 == "parked")
            .map(|row| row.4)
    })
    .await;
    clock.0.store(began + 61_000, Ordering::SeqCst);
    for answer in ["skip", "open"] {
        let refused = app_client
            .call(
                "decision.answer_wait",
                json!({"run_id": flow_run, "step": "deploy", "item": null, "answer": answer}),
                None,
            )
            .await
            .error
            .unwrap_or_else(|| panic!("{answer} is refused"));
        assert_eq!(refused.code, "not_found", "{answer}");
        assert_eq!(refused.details["resource"], "waiting_step", "{answer}");
    }
    probe(&temp, &running, &mut client, "p-1").await;
    let (_, settled, reason, _, _) = until("the step settled", || {
        row(&temp, &flow_run, "deploy", "[]").filter(|row| row.0 == "settled")
    })
    .await;
    assert_eq!(
        (settled.as_deref(), reason.as_deref()),
        (Some("skipped"), Some("wait_expired"))
    );
    assert_eq!(client.wait_for_run(&flow_run).await["state"], "succeeded");
    running.stop().await;
}

/// `spec/policy/flows.md`, waiting steps: a park on the person lasts through the instant its wait
/// names, so an evaluation at that instant ends no park and goes on. A step beside the waiting
/// step that can begin at that instant begins and runs then, on a clock that doesn't move, while
/// the waiting step stays parked, and the person can still skip it at that instant.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_step_beside_a_wait_runs_at_the_instant_the_wait_names() {
    let temp = Temp::new();
    let mut store = temp.open_store();
    temp.register_root(&mut store);
    let waits = approve(
        &temp,
        &mut store,
        "deploy",
        &held(&temp, "0381", "deploy", "never"),
        None,
    );
    let first = approve(
        &temp,
        &mut store,
        "first",
        &held(&temp, "0382", "first", "go"),
        None,
    );
    let then = approve(
        &temp,
        &mut store,
        "then",
        &shell("0383", "then", "exit 0"),
        None,
    );
    approve(
        &temp,
        &mut store,
        "flow",
        &flow(
            FLOW,
            "release",
            86_400,
            &format!(
                "steps:\n{}{}{}",
                step("deploy", "0381", "    person: wait\n    wait_seconds: 60\n"),
                step("first", "0382", "    needs: []\n"),
                step("then", "0383", ""),
            ),
        ),
        Some((
            vec![waits, first, then],
            vec![
                grant("deploy", "0381", Policy::Confirm),
                grant("first", "0382", Policy::AllowScoped),
                grant("then", "0383", Policy::AllowScoped),
            ],
        )),
    );
    drop(store);

    let clock = Arc::new(FakeClock(AtomicI64::new(NOW_MS)));
    let notifier = FakeNotifier::with(NotificationState::Authorized);
    let running = start_with(&temp, &clock, &notifier).await;
    let mut client = local(&temp, &running).await;
    let flow_run = request(&temp, &running, FLOW, "f-1").await;
    let began = until("the step parked", || {
        row(&temp, &flow_run, "deploy", "[]")
            .filter(|row| row.0 == "parked")
            .map(|row| row.4)
    })
    .await;
    until("the step beside it runs", || {
        latest_run(&temp, &flow_run, "first")
            .filter(|(_, state)| state == "running")
            .map(drop)
    })
    .await;
    // The instant the wait names: its park is due, but lasts through it.
    clock.0.store(began + 60_000, Ordering::SeqCst);
    std::fs::write(file(&temp, "go"), b"").unwrap();
    until("the step after it ran at that instant", || {
        latest_run(&temp, &flow_run, "then")
            .filter(|(_, state)| state == "succeeded")
            .map(drop)
    })
    .await;
    assert_eq!(
        row(&temp, &flow_run, "deploy", "[]").map(|row| row.0),
        Some("parked".to_owned()),
        "the waiting step stays parked through the instant"
    );

    let mut app_client = app(&running).await;
    let skipped = app_client
        .call(
            "decision.answer_wait",
            json!({"run_id": flow_run, "step": "deploy", "item": null, "answer": "skip"}),
            None,
        )
        .await;
    assert!(skipped.ok, "{:?}", skipped.error);
    assert_eq!(client.wait_for_run(&flow_run).await["state"], "succeeded");
    let (_, settled, reason, _, _) = row(&temp, &flow_run, "deploy", "[]").unwrap();
    assert_eq!(
        (settled.as_deref(), reason.as_deref()),
        (Some("skipped"), Some("person_skipped"))
    );
    running.stop().await;
}

/// `spec/policy/flows.md`, waiting steps, and `spec/format/flows.md`, retries: a waiting step the
/// person opened whose run failed in a state its `retry` lists runs its child again under its
/// step grant, so the next attempt of a step granted `confirm` waits for a confirmation of its
/// own, and runs once the person confirms it.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_retried_waiting_step_asks_again_at_its_next_attempt() {
    let temp = Temp::new();
    let mut store = temp.open_store();
    temp.register_root(&mut store);
    let marker = file(&temp, "failed-once");
    let child = approve(
        &temp,
        &mut store,
        "deploy",
        &shell(
            "0391",
            "deploy",
            &format!(
                "if [ -e '{0}' ]; then exit 0; fi; : > '{0}'; exit 1",
                marker.display()
            ),
        ),
        None,
    );
    approve(
        &temp,
        &mut store,
        "flow",
        &flow(
            FLOW,
            "release",
            86_400,
            &format!(
                "steps:\n{}",
                step(
                    "deploy",
                    "0391",
                    "    person: wait\n    wait_seconds: 3600\n    \
                     retry: {attempts: 1, states: [failed]}\n"
                )
            ),
        ),
        Some((vec![child], vec![grant("deploy", "0391", Policy::Confirm)])),
    );
    drop(store);

    let clock = Arc::new(FakeClock(AtomicI64::new(NOW_MS)));
    let notifier = FakeNotifier::with(NotificationState::Authorized);
    let running = start_with(&temp, &clock, &notifier).await;
    let mut client = local(&temp, &running).await;
    let mut app_client = app(&running).await;
    let flow_run = request(&temp, &running, FLOW, "f-1").await;
    until("the step parked", || {
        row(&temp, &flow_run, "deploy", "[]")
            .filter(|row| row.0 == "parked")
            .map(drop)
    })
    .await;
    let opened = app_client
        .call(
            "decision.answer_wait",
            json!({"run_id": flow_run, "step": "deploy", "item": null, "answer": "open"}),
            None,
        )
        .await;
    assert!(opened.ok, "{:?}", opened.error);
    let first = opened.result.unwrap()["step_run_id"]
        .as_str()
        .unwrap()
        .to_owned();
    answer(&mut app_client, &first, "confirm").await;
    assert_eq!(client.wait_for_run(&first).await["state"], "failed");

    let (second, state) = until("the next attempt was claimed", || {
        latest_run(&temp, &flow_run, "deploy").filter(|(run_id, _)| *run_id != first)
    })
    .await;
    assert_eq!(
        state, "awaiting_confirmation",
        "the next attempt asks under the step's grant"
    );
    answer(&mut app_client, &second, "confirm").await;
    assert_eq!(client.wait_for_run(&second).await["state"], "succeeded");
    assert_eq!(client.wait_for_run(&flow_run).await["state"], "succeeded");
    running.stop().await;
}

/// `ARCHITECTURE.md` §10.2 and `spec/policy/flows.md`, waiting steps: opening a waiting step is the
/// person's act, so its run always asks, and the confirmation takes Touch ID only when the step
/// run's setting is `touch_id`. A step whose grant follows an `automatic` child is confirmed with
/// no assertion, since the answer can't widen what the child's approval covers; one whose grant
/// asks is refused `presence_required` without one, still waits, and runs once confirmed with it.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn an_opened_waiting_step_takes_touch_id_only_under_a_grant_that_asks() {
    let temp = Temp::new();
    let mut store = temp.open_store();
    temp.register_root(&mut store);
    let automatic = approve(&temp, &mut store, "say", &work("0397", "say"), None);
    let asking = approve(&temp, &mut store, "deploy", &work("0398", "deploy"), None);
    let waits = "    needs: []\n    person: wait\n    wait_seconds: 3600\n";
    approve(
        &temp,
        &mut store,
        "flow",
        &flow(
            FLOW,
            "release",
            86_400,
            &format!(
                "steps:\n{}{}",
                step("automatic", "0397", waits),
                step("asking", "0398", waits)
            ),
        ),
        Some((
            vec![automatic, asking],
            vec![
                grant("automatic", "0397", Policy::AllowScoped),
                grant("asking", "0398", Policy::Confirm),
            ],
        )),
    );
    drop(store);

    let clock = Arc::new(FakeClock(AtomicI64::new(NOW_MS)));
    let notifier = FakeNotifier::with(NotificationState::Authorized);
    let running = start_with(&temp, &clock, &notifier).await;
    let mut client = local(&temp, &running).await;
    let mut app_client = app(&running).await;
    let flow_run = request(&temp, &running, FLOW, "f-1").await;
    for step in ["automatic", "asking"] {
        until("the step parked", || {
            row(&temp, &flow_run, step, "[]")
                .filter(|row| row.0 == "parked")
                .map(drop)
        })
        .await;
    }
    let mut open = async |step: &str| {
        let opened = app_client
            .call(
                "decision.answer_wait",
                json!({"run_id": flow_run, "step": step, "item": null, "answer": "open"}),
                None,
            )
            .await;
        assert!(opened.ok, "{:?}", opened.error);
        opened.result.unwrap()["step_run_id"]
            .as_str()
            .unwrap()
            .to_owned()
    };
    let unprompted = open("automatic").await;
    let held = open("asking").await;
    let pending = app_client.call("run.pending", json!({}), None).await;
    let runs = pending.result.unwrap()["runs"].clone();
    let pending_run = |run_id: &str| {
        runs.as_array()
            .unwrap()
            .iter()
            .find(|run| run["run_id"] == run_id)
            .unwrap_or_else(|| panic!("{run_id} waits for a confirmation: {runs}"))
            .clone()
    };
    let fingerprint = |run_id: &str| pending_run(run_id)["invocation_fingerprint"].clone();
    // `run.pending` reports the run setting each confirmation is answered under, which is what
    // the app asks for Touch ID by.
    assert_eq!(pending_run(&unprompted)["run_setting"], "automatic");
    assert_eq!(pending_run(&held)["run_setting"], "touch_id");
    let confirmed = app_client
        .confirm_with(&unprompted, &fingerprint(&unprompted), Value::Null)
        .await;
    assert!(confirmed.ok, "{:?}", confirmed.error);
    assert_eq!(client.wait_for_run(&unprompted).await["state"], "succeeded");

    let refused = app_client
        .confirm_with(&held, &fingerprint(&held), Value::Null)
        .await
        .error
        .unwrap();
    assert_eq!(
        (refused.code.as_str(), &refused.details["reason"]),
        ("presence_required", &json!("missing"))
    );
    assert_eq!(
        latest_run(&temp, &flow_run, "asking").unwrap().1,
        "awaiting_confirmation"
    );
    answer(&mut app_client, &held, "confirm").await;
    assert_eq!(client.wait_for_run(&held).await["state"], "succeeded");
    assert_eq!(client.wait_for_run(&flow_run).await["state"], "succeeded");
    running.stop().await;
}

/// `spec/policy/decisions.md`, `decision.take_offer`: taking an offer requests its child exactly
/// as `run.request` does, so an offer of an approved version 2 work command runs it as the app's
/// run with the offer's inputs, as a client's request of one runs it, and the offer is taken in
/// the commit that records the run and stays taken.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn taking_an_offer_of_a_version_2_command_runs_it() {
    let temp = Temp::new();
    let mut store = temp.open_store();
    temp.register_root(&mut store);
    let offered = approve(&temp, &mut store, "say", &work("0351", "say"), None);
    approve(
        &temp,
        &mut store,
        "flow",
        &flow(
            FLOW,
            "release",
            86_400,
            &format!("steps:\n{}", step("say", "0351", "    person: offer\n")),
        ),
        Some((vec![offered], Vec::new())),
    );
    drop(store);

    let clock = Arc::new(FakeClock(AtomicI64::new(NOW_MS)));
    let notifier = FakeNotifier::with(NotificationState::Authorized);
    let running = start_with(&temp, &clock, &notifier).await;
    let mut client = local(&temp, &running).await;
    let mut app_client = app(&running).await;
    let flow_run = request(&temp, &running, FLOW, "f-1").await;
    assert_eq!(client.wait_for_run(&flow_run).await["state"], "succeeded");
    let (offer_id, state) = offer_of(&temp, &flow_run, "say").unwrap();
    assert_eq!(state, "open");

    let take = json!({"offer_id": offer_id, "sensitive_inputs": {}});
    let taken = app_client
        .call("decision.take_offer", take.clone(), None)
        .await;
    assert!(taken.ok, "{:?}", taken.error);
    let run_id = taken.result.unwrap()["run_id"].as_str().unwrap().to_owned();
    let ran = app_client.wait_for_run(&run_id).await;
    assert_eq!(ran["state"], "succeeded", "{ran:?}");
    let output = app_client
        .call("run.output", json!({"run_id": run_id}), None)
        .await
        .result
        .unwrap();
    assert_eq!(output["chunks"][0]["data"], "hi");
    let taken_by: Option<String> = db(&temp)
        .query_row(
            "SELECT taken_run_id FROM offers WHERE offer_id = ?1",
            [&offer_id],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(taken_by.as_deref(), Some(run_id.as_str()));
    assert_eq!(offer_of(&temp, &flow_run, "say").unwrap().1, "taken");
    let status = app_client
        .call("run.status", json!({"run_id": run_id}), None)
        .await;
    assert!(status.ok, "{:?}", status.error);
    let run = status.result.unwrap()["run"].clone();
    assert_eq!(run["requested_by"]["principal_kind"], "app");
    assert_eq!(run["inputs"], json!({"word": "hi"}));
    assert_eq!(run["offer"]["offer_id"], offer_id.as_str());

    // Taken once, the offer refuses another take.
    let again = app_client
        .call("decision.take_offer", take, None)
        .await
        .error
        .unwrap();
    assert_eq!(again.code, "offer_closed");
    assert_eq!(again.details["state"], "taken");
    running.stop().await;
}

/// `spec/policy/decisions.md`, `decision.take_offer`: an offer whose child's ID a flow's file
/// claims by the time the person takes it requests that flow as `run.request` would, which its
/// own gates refuse, since nothing approved it as a flow; the refused run is recorded and the
/// offer is taken in its commit.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn taking_an_offer_whose_child_became_a_flow_records_its_refused_run() {
    let temp = Temp::new();
    let mut store = temp.open_store();
    temp.register_root(&mut store);
    let offered = approve(&temp, &mut store, "say", &work("0351", "say"), None);
    approve(
        &temp,
        &mut store,
        "flow",
        &flow(
            FLOW,
            "release",
            86_400,
            &format!("steps:\n{}", step("say", "0351", "    person: offer\n")),
        ),
        Some((vec![offered], Vec::new())),
    );
    drop(store);

    let clock = Arc::new(FakeClock(AtomicI64::new(NOW_MS)));
    let notifier = FakeNotifier::with(NotificationState::Authorized);
    let running = start_with(&temp, &clock, &notifier).await;
    let mut client = local(&temp, &running).await;
    let flow_run = request(&temp, &running, FLOW, "f-1").await;
    assert_eq!(client.wait_for_run(&flow_run).await["state"], "succeeded");
    let (offer_id, _) = offer_of(&temp, &flow_run, "say").unwrap();
    running.stop().await;

    // The child's file now declares a flow under the same ID, which nobody approved as one, over
    // a command that is there.
    temp.write_command("other", &work("0352", "other"));
    temp.write_command(
        "say",
        &flow(
            &child_id("0351"),
            "say",
            60,
            &format!("steps:\n{}", step("again", "0352", "")),
        ),
    );
    let running = start_with(&temp, &clock, &notifier).await;
    let mut app_client = app(&running).await;
    let refused = app_client
        .call(
            "decision.take_offer",
            json!({"offer_id": offer_id, "sensitive_inputs": {}}),
            None,
        )
        .await
        .error
        .unwrap();
    assert_eq!(refused.code, "not_approved", "{refused:?}");
    let run_id = refused.details["run_id"].as_str().unwrap().to_owned();
    assert_eq!(run_state(&temp, &run_id), "rejected");
    let taken_by: Option<String> = db(&temp)
        .query_row(
            "SELECT taken_run_id FROM offers WHERE offer_id = ?1",
            [&offer_id],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(taken_by.as_deref(), Some(run_id.as_str()));
    running.stop().await;
}

/// `spec/policy/decisions.md`, `decision.take_offer`, while a run of the child is ahead: of two
/// offers of one child taken at once, one runs it and the other is `already_running` naming that
/// run, with no run recorded and its offer still open; once that run ended the offer is taken as
/// before. The same for a command and for a sub-flow, whose request takes its own path.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn two_offers_taken_at_once_run_one_and_leave_the_other_open() {
    for sub_flow in [false, true] {
        let temp = Temp::new();
        let mut store = temp.open_store();
        temp.register_root(&mut store);
        let held_child = approve(
            &temp,
            &mut store,
            "remove",
            &held(&temp, "0331", "remove", "go"),
            None,
        );
        let (offered, named) = if sub_flow {
            let pin = approve(
                &temp,
                &mut store,
                "sub",
                &flow(
                    PROBE,
                    "resolve",
                    86_400,
                    &format!("steps:\n{}", step("remove", "0331", "")),
                ),
                Some((
                    vec![held_child],
                    vec![grant("remove", "0331", Policy::AllowScoped)],
                )),
            );
            (pin, format!("flow: {{id: \"{PROBE}\"}}"))
        } else {
            (
                held_child,
                format!("command: {{id: \"{}\"}}", child_id("0331")),
            )
        };
        let child = offered.command_id.clone();
        approve(
            &temp,
            &mut store,
            "flow",
            &flow(
                FLOW,
                "triage",
                86_400,
                &format!(
                    "steps:\n  - id: offers\n    {named}\n    for_each: {{over: {{literal: [a, \
                     b]}}, as: item, max_items: 2, max_parallel: 2}}\n    inputs: {{word: \
                     {{each: item, path: \"\"}}}}\n    person: offer\n"
                ),
            ),
            Some((vec![offered], Vec::new())),
        );
        drop(store);

        let clock = Arc::new(FakeClock(AtomicI64::new(NOW_MS)));
        let notifier = FakeNotifier::with(NotificationState::Authorized);
        let running = start_with(&temp, &clock, &notifier).await;
        let mut client = local(&temp, &running).await;
        let flow_run = request(&temp, &running, FLOW, "f-1").await;
        assert_eq!(client.wait_for_run(&flow_run).await["state"], "succeeded");
        let offers = |state: &str| -> Vec<String> {
            let db = db(&temp);
            let mut statement = db
                .prepare("SELECT offer_id FROM offers WHERE state = ?1 ORDER BY rowid")
                .unwrap();
            statement
                .query_map([state], |row| row.get(0))
                .unwrap()
                .collect::<Result<_, _>>()
                .unwrap()
        };
        let runs_of_child = || -> i64 {
            db(&temp)
                .query_row(
                    "SELECT count(*) FROM runs WHERE command_id = ?1",
                    [&child],
                    |row| row.get(0),
                )
                .unwrap()
        };
        let open = offers("open");
        assert_eq!(open.len(), 2);
        let take = |offer_id: &str| json!({"offer_id": offer_id, "sensitive_inputs": {}});

        let mut first_app = app(&running).await;
        let mut second_app = app(&running).await;
        let (first, second) = tokio::join!(
            first_app.call("decision.take_offer", take(&open[0]), None),
            second_app.call("decision.take_offer", take(&open[1]), None),
        );
        let (taken, refused, left) = if first.ok {
            (first, second, &open[1])
        } else {
            (second, first, &open[0])
        };
        assert!(taken.ok, "{:?}", taken.error);
        let run_id = taken.result.unwrap()["run_id"].as_str().unwrap().to_owned();
        let refused = refused.error.expect("the second take is refused");
        assert_eq!(refused.code, "already_running");
        assert_eq!(
            Value::Object(refused.details.clone()),
            json!({"active_run_id": run_id}),
            "the refusal names the run ahead and none of its own"
        );
        assert_eq!(offers("open"), std::slice::from_ref(left));
        assert_eq!(runs_of_child(), 1, "the refused take recorded no run");
        let waiting = first_app
            .call("offer.list", json!({}), None)
            .await
            .result
            .unwrap();
        assert_eq!(waiting["items"][0]["offer_id"], left.as_str());

        // Once that run ended the offer is taken as any open one.
        std::fs::write(file(&temp, "go"), b"").unwrap();
        assert_eq!(client.wait_for_run(&run_id).await["state"], "succeeded");
        let taken = first_app
            .call("decision.take_offer", take(left), None)
            .await;
        assert!(taken.ok, "{:?}", taken.error);
        let run_id = taken.result.unwrap()["run_id"].as_str().unwrap().to_owned();
        assert_eq!(client.wait_for_run(&run_id).await["state"], "succeeded");
        assert_eq!(offers("open"), Vec::<String>::new());
        assert_eq!(runs_of_child(), 2);
        running.stop().await;
    }
}

/// Any gate's refusal but a run ahead still takes the offer: a disabled child's run is recorded
/// `rejected` and the offer is `taken`, even while another run of the child is active.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn another_gates_refusal_still_takes_the_offer_beside_a_run_of_its_child() {
    let temp = Temp::new();
    let mut store = temp.open_store();
    temp.register_root(&mut store);
    let offered = approve(
        &temp,
        &mut store,
        "remove",
        &held(&temp, "0331", "remove", "go"),
        None,
    );
    approve(
        &temp,
        &mut store,
        "flow",
        &flow(
            FLOW,
            "release",
            86_400,
            &format!("steps:\n{}", step("remove", "0331", "    person: offer\n")),
        ),
        Some((vec![offered], Vec::new())),
    );
    drop(store);
    let clock = Arc::new(FakeClock(AtomicI64::new(NOW_MS)));
    let notifier = FakeNotifier::with(NotificationState::Authorized);
    let running = start_with(&temp, &clock, &notifier).await;
    let mut client = local(&temp, &running).await;
    let mut app_client = app(&running).await;
    let flow_run = request(&temp, &running, FLOW, "f-1").await;
    assert_eq!(client.wait_for_run(&flow_run).await["state"], "succeeded");
    let (offer_id, _) = offer_of(&temp, &flow_run, "remove").unwrap();
    let requested = client
        .call(
            "run.request",
            json!({"command": child_id("0331"), "inputs": {}, "expected_schema_digest": null}),
            Some("c-1"),
        )
        .await;
    assert!(requested.ok, "{:?}", requested.error);
    let active = requested.result.unwrap()["run_id"]
        .as_str()
        .unwrap()
        .to_owned();
    client.wait_until_running(&active).await;
    // The record alone, as a disable that leaves active runs alone appends it.
    temp.open_store()
        .append(
            Payload::CommandDisable(overcoil_store::policy::CommandDisable {
                command_id: child_id("0331"),
                disabled: true,
            }),
            NOW_MS,
        )
        .unwrap();
    let refused = app_client
        .call(
            "decision.take_offer",
            json!({"offer_id": offer_id, "sensitive_inputs": {}}),
            None,
        )
        .await
        .error
        .unwrap();
    assert_eq!(refused.code, "command_disabled");
    let rejected = refused.details["run_id"].as_str().unwrap();
    assert_eq!(run_state(&temp, rejected), "rejected");
    assert_eq!(offer_of(&temp, &flow_run, "remove").unwrap().1, "taken");
    std::fs::write(file(&temp, "go"), b"").unwrap();
    client.wait_for_run(&active).await;
    running.stop().await;
}

/// A waiting step and an offering step that fan out: each item parks or offers on its own, the
/// person opens one item of the waiting step by its index, an index the fan-out doesn't have is
/// `invalid_params` at `/params/item`, and the fan-out settles once its items have.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn each_item_of_a_fan_out_waits_or_offers_on_its_own() {
    let temp = Temp::new();
    let mut store = temp.open_store();
    temp.register_root(&mut store);
    let offered = approve(
        &temp,
        &mut store,
        "remove",
        &held(&temp, "0331", "remove", "go"),
        None,
    );
    let waits = approve(
        &temp,
        &mut store,
        "deploy",
        &held(&temp, "0332", "deploy", "go"),
        None,
    );
    let fan = |name: &str, suffix: &str, members: &str| {
        format!(
            "  - id: {name}\n    command: {{id: \"{}\"}}\n    for_each: {{over: {{literal: [a, \
             b]}}, as: {name}_word, max_items: 2, max_parallel: 2}}\n    inputs: {{word: {{each: \
             {name}_word, path: \"\"}}}}\n{members}",
            child_id(suffix)
        )
    };
    approve(
        &temp,
        &mut store,
        "flow",
        &flow(
            FLOW,
            "release",
            86_400,
            &format!(
                "steps:\n{}{}",
                fan("remove", "0331", "    person: offer\n"),
                fan(
                    "deploy",
                    "0332",
                    "    person: wait\n    wait_seconds: 3600\n"
                ),
            ),
        ),
        Some((
            vec![offered, waits],
            vec![grant("deploy", "0332", Policy::Confirm)],
        )),
    );
    drop(store);

    let clock = Arc::new(FakeClock(AtomicI64::new(NOW_MS)));
    let notifier = FakeNotifier::with(NotificationState::Authorized);
    let running = start_with(&temp, &clock, &notifier).await;
    let mut client = local(&temp, &running).await;
    let mut app_client = app(&running).await;
    let flow_run = request(&temp, &running, FLOW, "f-1").await;
    until("both items parked", || {
        (row(&temp, &flow_run, "deploy", "[0]").is_some_and(|row| row.0 == "parked")
            && row(&temp, &flow_run, "deploy", "[1]").is_some_and(|row| row.0 == "parked"))
        .then_some(())
    })
    .await;
    let offers: Vec<(String, String)> = {
        let db = db(&temp);
        let mut statement = db
            .prepare(
                "SELECT items_json, inputs_json FROM offers WHERE flow_run_id = ?1
                 ORDER BY items_json",
            )
            .unwrap();
        statement
            .query_map([&flow_run], |row| Ok((row.get(0)?, row.get(1)?)))
            .unwrap()
            .collect::<Result<_, _>>()
            .unwrap()
    };
    assert_eq!(
        offers,
        [
            ("[0]".to_owned(), r#"{"word":"a"}"#.to_owned()),
            ("[1]".to_owned(), r#"{"word":"b"}"#.to_owned())
        ]
    );
    assert_eq!(
        row(&temp, &flow_run, "remove", "[]").map(|row| row.0),
        Some("settled".to_owned())
    );

    // Each offer is named by its item, and a waiting step by none.
    let labels = |listed: Vec<Value>| -> Vec<(Value, Value)> {
        listed
            .iter()
            .map(|listed| (listed["step"].clone(), listed["item_label"].clone()))
            .collect()
    };
    let named = [(json!("remove"), json!("a")), (json!("remove"), json!("b"))];
    let unnamed = (json!("deploy"), Value::Null);
    assert_eq!(
        labels(listed(&mut client).await),
        [&named[..], &[unnamed.clone(), unnamed]].concat()
    );

    // An index the fan-out doesn't have is no item of it, whatever the answer.
    for (item, answer) in [(2, "open"), (5, "skip"), (1000, "skip")] {
        let refused = app_client
            .call(
                "decision.answer_wait",
                json!({"run_id": flow_run, "step": "deploy", "item": item, "answer": answer}),
                None,
            )
            .await
            .error
            .unwrap_or_else(|| panic!("item {item} is refused"));
        assert_eq!(refused.code, "invalid_params", "item {item}");
        assert_eq!(
            refused.field.as_deref(),
            Some("/params/item"),
            "item {item}"
        );
    }

    let opened = app_client
        .call(
            "decision.answer_wait",
            json!({"run_id": flow_run, "step": "deploy", "item": 1, "answer": "open"}),
            None,
        )
        .await;
    assert!(opened.ok, "{:?}", opened.error);
    let step_run = opened.result.unwrap()["step_run_id"]
        .as_str()
        .unwrap()
        .to_owned();
    assert_eq!(
        row(&temp, &flow_run, "deploy", "[0]").map(|row| row.0),
        Some("parked".to_owned()),
        "the other item still waits"
    );
    answer(&mut app_client, &step_run, "confirm").await;
    std::fs::write(file(&temp, "go"), b"").unwrap();
    let skipped = app_client
        .call(
            "decision.answer_wait",
            json!({"run_id": flow_run, "step": "deploy", "item": 0, "answer": "skip"}),
            None,
        )
        .await;
    assert!(skipped.ok, "{:?}", skipped.error);
    assert_eq!(client.wait_for_run(&flow_run).await["state"], "succeeded");
    assert_eq!(run_state(&temp, &step_run), "succeeded");
    // The offers outlive the flow, and so do their names.
    assert_eq!(labels(listed(&mut client).await), named);
    running.stop().await;
}

/// `spec/policy/fixtures/flow-recovery.json`, the cases of a waiting step: a step parked on the
/// person stays parked across a restart, and one the person had opened, whose run waited for its
/// confirmation, parks on the person again, its run rejected; the flow keeps running, and the
/// step can still be opened and dispatched.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_waiting_step_keeps_its_park_across_a_restart() {
    let manifest = overcoil_fixtures::Manifest::load("policy", "flow-recovery").unwrap();
    for name in ["a-waiting-step-parked", "a-waiting-step-the-person-opened"] {
        let case = manifest
            .cases
            .iter()
            .find(|case| case.name == name)
            .unwrap_or_else(|| panic!("no case {name}"));
        let input = &case.input().unwrap()["json"];
        let expected = case.expected().unwrap();
        let step_input = &input["steps"][0];
        let step_name = step_input["step"].as_str().unwrap();

        let temp = Temp::new();
        let mut store = temp.open_store();
        temp.register_root(&mut store);
        let child = approve(
            &temp,
            &mut store,
            "deploy",
            &held(&temp, "0341", "deploy", "go"),
            None,
        );
        approve(
            &temp,
            &mut store,
            "flow",
            &flow(
                FLOW,
                "release",
                86_400,
                &format!(
                    "steps:\n{}",
                    step(
                        step_name,
                        "0341",
                        "    person: wait\n    wait_seconds: 3600\n"
                    )
                ),
            ),
            Some((vec![child], vec![grant(step_name, "0341", Policy::Confirm)])),
        );
        drop(store);

        let clock = Arc::new(FakeClock(AtomicI64::new(NOW_MS)));
        let notifier = FakeNotifier::with(NotificationState::Authorized);
        let running = start_with(&temp, &clock, &notifier).await;
        let flow_run = request(&temp, &running, FLOW, "f-1").await;
        until(&format!("{name}: the step parked"), || {
            row(&temp, &flow_run, step_name, "[]")
                .filter(|row| row.0 == "parked")
                .map(drop)
        })
        .await;
        let mut app_client = app(&running).await;
        let open = json!({"run_id": flow_run, "step": step_name, "item": null, "answer": "open"});
        if step_input["opened_by_person"] == true {
            let opened = app_client
                .call("decision.answer_wait", open.clone(), None)
                .await;
            assert!(opened.ok, "{name}: {:?}", opened.error);
        }
        assert_eq!(
            latest_run(&temp, &flow_run, step_name).map(|(_, state)| state),
            step_input["run_state"].as_str().map(str::to_owned),
            "{name}"
        );
        drop(app_client);
        running.stop().await;

        let running = start_with(&temp, &clock, &notifier).await;
        assert_eq!(
            run_state(&temp, &flow_run),
            expected["flow_state"].as_str().unwrap(),
            "{name}"
        );
        let step_expected = &expected["steps"][0];
        assert_eq!(step_expected["step_state"], "parked_on_person", "{name}");
        assert_eq!(
            row(&temp, &flow_run, step_name, "[]").map(|row| row.0),
            Some("parked".to_owned()),
            "{name}"
        );
        assert_eq!(
            latest_run(&temp, &flow_run, step_name).map(|(_, state)| state),
            step_expected["run_state"].as_str().map(str::to_owned),
            "{name}"
        );
        assert_eq!(expected["may_dispatch"], true, "{name}");
        let mut app_client = app(&running).await;
        let opened = app_client.call("decision.answer_wait", open, None).await;
        assert!(opened.ok, "{name}: {:?}", opened.error);
        let step_run = opened.result.unwrap()["step_run_id"]
            .as_str()
            .unwrap()
            .to_owned();
        answer(&mut app_client, &step_run, "confirm").await;
        std::fs::write(file(&temp, "go"), b"").unwrap();
        let mut client = local(&temp, &running).await;
        assert_eq!(client.wait_for_run(&flow_run).await["state"], "succeeded");
        running.stop().await;
    }
}

/// `spec/protocol/fixtures/flow-observation.json`, `taken-from-own-flows-offer`: a run taken from
/// an offer is the app's, whoever requested the flow, so the principal that requested the flow
/// reads the run as the case expects, while it reads its own flow's run.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_run_taken_from_an_offer_is_the_apps() {
    use overcoil_protocol::capabilities;
    use overcoil_protocol::ops::{Capability, ClientKind};
    use overcoil_store::policy::{CapabilityGrant, ClientEnrollment};
    use overcoil_store::runs::PrincipalRow;

    const PRINCIPAL: &str = "prn_01j8x3n1b3c5d7e9f1g3h5j7md";
    const KEY: [u8; 32] = [21; 32];
    let manifest = overcoil_fixtures::Manifest::load("protocol", "flow-observation").unwrap();
    let case = manifest
        .cases
        .iter()
        .find(|case| case.name == "taken-from-own-flows-offer")
        .unwrap();
    let input = &case.input().unwrap()["json"];
    assert_eq!(input["run"], "taken_offer");
    let held_capabilities: Vec<Capability> =
        serde_json::from_value(input["capabilities"].clone()).unwrap();

    let temp = Temp::new();
    let mut store = temp.open_store();
    temp.register_root(&mut store);
    store
        .ensure_principal(&PrincipalRow {
            principal_id: PRINCIPAL.to_owned(),
            name: "claude-code".to_owned(),
            kind: ClientKind::Mcp,
            display_name: "Claude Code".to_owned(),
            client_version: "test".to_owned(),
            claimed_info_json: "{}".to_owned(),
            key: KEY,
            created_at: NOW_MS,
        })
        .unwrap();
    let apart =
        |capability: &Capability| matches!(capabilities::granted_apart(*capability), Ok(Some(_)));
    store
        .append(
            Payload::ClientEnrollment(ClientEnrollment {
                capabilities: held_capabilities
                    .iter()
                    .filter(|c| !apart(c))
                    .copied()
                    .collect(),
                client_kind: ClientKind::Mcp,
                enrollment_id: "enr_01j8x3n1b3c5d7e9f1g3h5j7md".to_owned(),
                name: "claude-code".to_owned(),
                principal_id: PRINCIPAL.to_owned(),
                writable_roots: Vec::new(),
            }),
            NOW_MS,
        )
        .unwrap();
    for capability in held_capabilities.iter().filter(|c| apart(c)) {
        store
            .append(
                Payload::CapabilityGrant(CapabilityGrant {
                    capability: *capability,
                    principal_id: PRINCIPAL.to_owned(),
                }),
                NOW_MS,
            )
            .unwrap();
    }
    let offered = approve(
        &temp,
        &mut store,
        "remove",
        &shell("0351", "remove", "exit 0"),
        None,
    );
    approve(
        &temp,
        &mut store,
        "flow",
        &flow(
            FLOW,
            "release",
            86_400,
            &format!("steps:\n{}", step("remove", "0351", "    person: offer\n")),
        ),
        Some((vec![offered], Vec::new())),
    );
    drop(store);

    let clock = Arc::new(FakeClock(AtomicI64::new(NOW_MS)));
    let notifier = FakeNotifier::with(NotificationState::Authorized);
    let running = start_with(&temp, &clock, &notifier).await;
    let (flow_run, _) = running
        .request_flow(PRINCIPAL, FLOW, &inputs("hi"), "f-1")
        .await
        .unwrap();
    let mut session = Client::connect(&running.protocol_socket()).await;
    let credential = overcoil_protocol::credential::Credential {
        overcoil_credential: 1,
        principal_id: PRINCIPAL.to_owned(),
        name: "claude-code".to_owned(),
        key: overcoil_runtime::base64::encode_url(&KEY),
        enrollment_id: "enr_01j8x3n1b3c5d7e9f1g3h5j7md".to_owned(),
        created_at: "2026-03-02T09:04:00Z".to_owned(),
    };
    assert!(session.authenticate(&credential).await.ok);
    assert_eq!(session.wait_for_run(&flow_run).await["state"], "succeeded");
    let offer_id = until("the offer was made", || {
        offer_of(&temp, &flow_run, "remove").map(|(id, _)| id)
    })
    .await;
    let mut app_client = app(&running).await;
    let taken = app_client
        .call(
            "decision.take_offer",
            json!({"offer_id": offer_id, "sensitive_inputs": {}}),
            None,
        )
        .await;
    assert!(taken.ok, "{:?}", taken.error);
    let taken_run = taken.result.unwrap()["run_id"].as_str().unwrap().to_owned();
    let response = session
        .call(
            input["operation"].as_str().unwrap(),
            json!({"run_id": taken_run}),
            None,
        )
        .await;
    let actual = match response.error {
        None => json!({"served": true, "code": null, "capability": null, "output_events": null}),
        Some(error) => json!({
            "served": false,
            "code": error.code,
            "capability": error.details.get("capability").cloned().unwrap_or(Value::Null),
            "output_events": null
        }),
    };
    assert_eq!(&actual, case.expected().unwrap());
    app_client.wait_for_run(&taken_run).await;
    running.stop().await;
}

/// A flow parked on a waiting step has no process running, so it keeps no Mac awake with the
/// person's setting on, its deadline counting on all the same (`spec/policy/decisions.md`, keeping
/// the Mac awake; decision 0032): not while it waits, not in a runtime that starts with it still
/// parked, and not when it ends.
#[tokio::test]
async fn a_flow_parked_on_the_person_keeps_no_mac_awake() {
    let temp = Temp::new();
    let mut store = temp.open_store();
    temp.register_root(&mut store);
    let child = approve(
        &temp,
        &mut store,
        "deploy",
        &held(&temp, "0342", "deploy", "go"),
        None,
    );
    approve(
        &temp,
        &mut store,
        "flow",
        &flow(
            FLOW,
            "release",
            86_400,
            &format!(
                "steps:\n{}",
                step(
                    "deploy",
                    "0342",
                    "    person: wait\n    wait_seconds: 3600\n"
                )
            ),
        ),
        Some((vec![child], vec![grant("deploy", "0342", Policy::Confirm)])),
    );
    drop(store);

    let clock = Arc::new(FakeClock(AtomicI64::new(NOW_MS)));
    let config = |power: &Arc<support::FakePower>| {
        let mut config = temp.config_with(FakeVerifier::accepting(), clock.clone());
        config.notifier = FakeNotifier::with(NotificationState::Authorized);
        config.power = power.clone();
        config
    };
    temp.write_settings("runs:\n  keep_mac_awake: true\n");
    let power = Arc::new(support::FakePower::default());
    let running = start(config(&power)).await.unwrap();
    let app_client = app(&running).await;
    assert_eq!(power.counts(), (0, 0));

    let flow_run = request(&temp, &running, FLOW, "f-awake").await;
    until("the step parked", || {
        row(&temp, &flow_run, "deploy", "[]")
            .filter(|row| row.0 == "parked")
            .map(drop)
    })
    .await;
    assert_eq!(latest_run(&temp, &flow_run, "deploy"), None, "no step run");
    assert_eq!(power.counts(), (0, 0), "the parked flow holds nothing");
    drop(app_client);
    running.stop().await;
    assert_eq!(power.counts(), (0, 0));

    let power = Arc::new(support::FakePower::default());
    let running = start(config(&power)).await.unwrap();
    assert_eq!(
        power.counts(),
        (0, 0),
        "the flow still parked holds nothing from the start"
    );
    let mut app_client = app(&running).await;
    let skipped = app_client
        .call(
            "decision.answer_wait",
            json!({"run_id": flow_run, "step": "deploy", "item": null, "answer": "skip"}),
            None,
        )
        .await;
    assert!(skipped.ok, "{:?}", skipped.error);
    let mut client = local(&temp, &running).await;
    client.wait_for_run(&flow_run).await;
    assert_eq!(power.counts(), (0, 0), "nothing was held");
    running.stop().await;
}

#[cfg(test)]
mod draining {
    use super::*;

    use overcoil_protocol::envelope::Response;
    use support::HeldClock;

    /// A flow whose first step offers the version 2 work command `0395` and whose second waits
    /// for the person to open a run of the work command `0396`, which its grant covers, both
    /// approved.
    pub fn offering_and_waiting(temp: &Temp) {
        let mut store = temp.open_store();
        temp.register_root(&mut store);
        let offered = approve(temp, &mut store, "say", &work("0395", "say"), None);
        let waited = approve(temp, &mut store, "deploy", &work("0396", "deploy"), None);
        approve(
            temp,
            &mut store,
            "flow",
            &flow(
                FLOW,
                "release",
                86_400,
                &format!(
                    "steps:\n{}{}",
                    step("offers", "0395", "    person: offer\n"),
                    step(
                        "waits",
                        "0396",
                        "    needs: []\n    person: wait\n    wait_seconds: 3600\n"
                    ),
                ),
            ),
            Some((
                vec![offered, waited],
                vec![grant("waits", "0396", Policy::AllowScoped)],
            )),
        );
    }

    /// Requests the flow and waits until its offer is made and its waiting step parked;
    /// answers the flow's run, `decision.answer_wait`'s parameters to open the step and
    /// `decision.take_offer`'s to take the offer.
    pub async fn left_for_the_person(temp: &Temp, running: &Running) -> (String, Value, Value) {
        let flow_run = request(temp, running, FLOW, "f-1").await;
        let offer_id = until("the step offered", || {
            offer_of(temp, &flow_run, "offers").map(|(offer_id, _)| offer_id)
        })
        .await;
        until("the step parked", || {
            row(temp, &flow_run, "waits", "[]")
                .filter(|row| row.0 == "parked")
                .map(drop)
        })
        .await;
        let open = json!({"run_id": flow_run, "step": "waits", "item": null, "answer": "open"});
        let take = json!({"offer_id": offer_id, "sensitive_inputs": {}});
        (flow_run, open, take)
    }

    /// How many runs of the child `suffix` the store holds.
    pub fn runs_of(temp: &Temp, suffix: &str) -> i64 {
        db(temp)
            .query_row(
                "SELECT count(*) FROM runs WHERE command_id = ?1",
                [child_id(suffix)],
                |row| row.get(0),
            )
            .unwrap()
    }

    /// Asserts that nothing of the flow was used: its step parked, its offer open and no run of
    /// either child recorded.
    pub fn left_as_it_was(temp: &Temp, flow_run: &str) {
        assert_eq!(row(temp, flow_run, "waits", "[]").unwrap().0, "parked");
        assert_eq!(offer_of(temp, flow_run, "offers").unwrap().1, "open");
        assert_eq!((runs_of(temp, "0395"), runs_of(temp, "0396")), (0, 0));
    }

    /// Makes the decision `op` on one app connection while every reading of the flow's clock is
    /// held, drains the runtime on a second once a read waits, then lets the reads go on and
    /// answers the decision's response. The decision's first reading of the flow's clock comes
    /// before its transaction, so the drain is answered while it is under way.
    pub async fn decided_while_draining(
        clock: &Arc<HeldClock>,
        running: &Running,
        op: &'static str,
        params: Value,
    ) -> Response {
        let mut deciding = app(running).await;
        let mut draining = app(running).await;
        let held = clock.hold_while(|| true);
        let decided = tokio::spawn(async move { deciding.call(op, params, None).await });
        held.read_waits().await;
        let drained = draining.call("decision.drain", json!({}), None).await;
        assert!(drained.ok, "{:?}", drained.error);
        held.release();
        tokio::time::timeout(BOUND, decided)
            .await
            .unwrap_or_else(|_| panic!("{op} never answered"))
            .unwrap()
    }
}

use draining::*;

/// `spec/policy/decisions.md`, draining: once the runtime drains, opening a waiting step and
/// taking an offer whose child is a command each answer `shutting_down` and record no run, so the
/// step stays parked on the person and the offer open; the runtime that starts next answers both.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_drained_runtime_neither_opens_a_waiting_step_nor_takes_an_offer() {
    let temp = Temp::new();
    offering_and_waiting(&temp);

    let clock = Arc::new(FakeClock(AtomicI64::new(NOW_MS)));
    let notifier = FakeNotifier::with(NotificationState::Authorized);
    let running = start_with(&temp, &clock, &notifier).await;
    let mut app_client = app(&running).await;
    let (flow_run, open, take) = left_for_the_person(&temp, &running).await;

    let drained = app_client.call("decision.drain", json!({}), None).await;
    assert!(drained.ok, "{:?}", drained.error);
    let opened = app_client
        .call("decision.answer_wait", open.clone(), None)
        .await;
    assert_eq!(opened.error.unwrap().code, "shutting_down");
    let taken = app_client
        .call("decision.take_offer", take.clone(), None)
        .await;
    assert_eq!(taken.error.unwrap().code, "shutting_down");
    left_as_it_was(&temp, &flow_run);
    drop(app_client);
    running.stop().await;

    // The runtime that starts next takes runs again, and answers both.
    let running = start_with(&temp, &clock, &notifier).await;
    let mut app_client = app(&running).await;
    let opened = app_client.call("decision.answer_wait", open, None).await;
    assert!(opened.ok, "{:?}", opened.error);
    let step_run = opened.result.unwrap()["step_run_id"]
        .as_str()
        .unwrap()
        .to_owned();
    assert_eq!(run_state(&temp, &step_run), "awaiting_confirmation");
    let taken = app_client.call("decision.take_offer", take, None).await;
    assert!(taken.ok, "{:?}", taken.error);
    let taken_run = taken.result.unwrap()["run_id"].as_str().unwrap().to_owned();
    assert_eq!(
        app_client.wait_for_run(&taken_run).await["state"],
        "succeeded"
    );
    assert_eq!(offer_of(&temp, &flow_run, "offers").unwrap().1, "taken");
    drop(app_client);
    running.stop().await;
}

/// `spec/policy/decisions.md`, draining: a drain answered while the person's open or take is
/// under way still refuses it, since its transaction reads the drain. Each decision is held at
/// its reading of the flow's clock before its transaction while a second app connection drains
/// the runtime; once it goes on it answers `shutting_down`, and nothing of the flow was used. The
/// take is made on a runtime started again, which the open's drain no longer holds.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_drain_answered_during_an_open_or_a_take_refuses_it() {
    let temp = Temp::new();
    offering_and_waiting(&temp);
    let clock = support::HeldClock::at(NOW_MS);
    let running = start(temp.config_with(FakeVerifier::accepting(), clock.clone()))
        .await
        .unwrap();
    let (flow_run, open, take) = left_for_the_person(&temp, &running).await;

    let opened = decided_while_draining(&clock, &running, "decision.answer_wait", open).await;
    assert_eq!(opened.error.unwrap().code, "shutting_down");
    left_as_it_was(&temp, &flow_run);
    running.stop().await;

    let running = start(temp.config_with(FakeVerifier::accepting(), clock.clone()))
        .await
        .unwrap();
    let taken = decided_while_draining(&clock, &running, "decision.take_offer", take).await;
    assert_eq!(taken.error.unwrap().code, "shutting_down");
    left_as_it_was(&temp, &flow_run);
    running.stop().await;
}
