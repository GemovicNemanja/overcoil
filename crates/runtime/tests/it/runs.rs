//! A run's durable lifecycle over the real sockets (`ARCHITECTURE.md` section 5.5,
//! `spec/protocol/operations.md`): `run.watch` reports every state change as its commit returns,
//! the stored output and the end, again from any sequence number; `subscription.cancel` ends a
//! subscription before its response; a session holds at most 16; `run.cancel` ends a run before
//! the dispatch boundary, waiting for the person or queued, frees its command and is answered
//! once, while a run past the boundary is recorded as cancelled after it and stopped; and
//! `history.list` lists what each principal may read, newest first, with stable entry IDs
//! across a restart, in pages that resume after the entry each ended with.
//!
//! How a started run's process group is stopped is `tests/it/cancellation.rs`.

#![cfg(debug_assertions)]

use crate::support;

use std::fs;

use overcoil_protocol::credential::Credential;
use overcoil_protocol::envelope::Response;
use overcoil_protocol::ops::{Capability, ClientKind};
use overcoil_runtime::base64;
use overcoil_runtime::gates::RUNNING_LIMIT;
use overcoil_runtime::serve::Running;
use overcoil_store::invocation::Scope;
use overcoil_store::open::Store;
use overcoil_store::policy::{ClientEnrollment, Payload, Policy};
use overcoil_store::runs::{NewRun, PrincipalRow, Request, RequestDecision, never};
use serde_json::{Map, Value, json};
use support::{Client, NOW_MS, Temp, outlasting};

#[cfg(test)]
mod helpers {
    use super::*;

    pub const AGENT: &str = "prn_01j8x3n1b3c5d7e9f1g3h5j7ma";
    pub const AGENT_KEY: [u8; 32] = [9; 32];

    /// A command under `policy` running `argv`.
    pub fn command(suffix: &str, name: &str, argv: &str) -> Vec<u8> {
        format!(
            "---\novercoil: 1\nid: \"4b3a2c1d-0e9f-4a8b-9c7d-6e5f4a3b{suffix}\"\nname: {name}\n\
             title: {name}\nrisk: confirm\ncwd: /tmp\ntimeout_seconds: 10\n---\n\n# {name}\n\n\
             Runs one program.\n\n## Run\n\n```argv\n{argv}\n```\n"
        )
        .into_bytes()
    }

    /// A command that runs until `release` exists, [`outlasting`] any test.
    pub fn hold(suffix: &str, name: &str, release: &str) -> Vec<u8> {
        outlasting(command(
            suffix,
            name,
            &format!(
                "[\"/bin/sh\", \"-c\", \"while [ ! -e \\\"$0\\\" ]; do /bin/sleep 0.05; done\", \"{release}\"]"
            ),
        ))
    }

    /// Writes and admits each command, registers the root, and enrolls an `mcp` agent that sees
    /// and cancels only its own runs.
    pub fn world(commands: &[(&str, Vec<u8>, Policy)]) -> Temp {
        world_in(Temp::new(), commands)
    }

    pub fn world_in(temp: Temp, commands: &[(&str, Vec<u8>, Policy)]) -> Temp {
        let mut store = temp.open_store();
        temp.register_root(&mut store);
        for (name, bytes, policy) in commands {
            temp.write_command(name, bytes);
            let scope = (*policy == Policy::AllowScoped).then_some(Scope::AnyValid);
            temp.admit(&mut store, &format!("{name}.md"), bytes, *policy, scope);
        }
        enroll_agent(&mut store);
        temp
    }

    fn enroll_agent(store: &mut Store) {
        store
            .ensure_principal(&PrincipalRow {
                principal_id: AGENT.to_owned(),
                name: "agent".to_owned(),
                kind: ClientKind::Mcp,
                display_name: "Agent".to_owned(),
                client_version: "test".to_owned(),
                claimed_info_json: "{}".to_owned(),
                key: AGENT_KEY,
                created_at: NOW_MS,
            })
            .unwrap();
        store
            .append(
                Payload::ClientEnrollment(ClientEnrollment {
                    capabilities: vec![
                        Capability::CatalogueRead,
                        Capability::ProposalsWrite,
                        Capability::RunsRequest,
                        Capability::RunsObserveOwn,
                        Capability::RunsCancelOwn,
                    ],
                    client_kind: ClientKind::Mcp,
                    enrollment_id: "enr_01j8x3n1b3c5d7e9f1g3h5j7ma".to_owned(),
                    name: "agent".to_owned(),
                    principal_id: AGENT.to_owned(),
                    writable_roots: Vec::new(),
                }),
                NOW_MS,
            )
            .unwrap();
    }

    pub fn agent_credential() -> Credential {
        Credential {
            overcoil_credential: 1,
            principal_id: AGENT.to_owned(),
            name: "agent".to_owned(),
            key: base64::encode_url(&AGENT_KEY),
            enrollment_id: "enr_01j8x3n1b3c5d7e9f1g3h5j7ma".to_owned(),
            created_at: "2026-03-02T09:04:00Z".to_owned(),
        }
    }

    /// The built-in `local` principal (the `cli` set: every run), the agent (its own runs) and
    /// the app.
    pub async fn clients(temp: &Temp, running: &Running) -> (Client, Client, Client) {
        let mut local = Client::connect(&running.protocol_socket()).await;
        assert!(local.authenticate(&temp.credential()).await.ok);
        let mut agent = Client::connect(&running.protocol_socket()).await;
        let authenticated = agent.authenticate(&agent_credential()).await;
        assert!(authenticated.ok, "{:?}", authenticated.error);
        let mut app = Client::connect(&running.approval_socket()).await;
        assert!(app.hello().await.ok);
        (local, agent, app)
    }

    pub fn ok(response: Response) -> Map<String, Value> {
        assert!(response.ok, "{:?}", response.error);
        response.result.unwrap()
    }

    pub fn refusal(response: &Response) -> (String, Option<String>, Map<String, Value>) {
        let error = response.error.as_ref().expect("an error response");
        (
            error.code.clone(),
            error.field.clone(),
            error.details.clone(),
        )
    }

    pub async fn request(client: &mut Client, command: &str, id: &str) -> Map<String, Value> {
        ok(client
            .call(
                "run.request",
                json!({"command": command, "inputs": {}, "expected_schema_digest": null}),
                Some(id),
            )
            .await)
    }

    pub async fn run_id(client: &mut Client, command: &str, id: &str) -> String {
        request(client, command, id).await["run_id"]
            .as_str()
            .unwrap()
            .to_owned()
    }

    pub async fn status(client: &mut Client, run_id: &str) -> Map<String, Value> {
        ok(client
            .call("run.status", json!({"run_id": run_id}), None)
            .await)["run"]
            .as_object()
            .unwrap()
            .clone()
    }

    pub async fn wait_for_state(client: &mut Client, run_id: &str, state: &str) {
        for _ in 0..200 {
            if status(client, run_id).await["state"] == state {
                return;
            }
            tokio::time::sleep(std::time::Duration::from_millis(25)).await;
        }
        panic!("{run_id} never reached {state}");
    }

    /// Opens a watch and returns its subscription ID and the state the response reported.
    pub async fn watch(client: &mut Client, params: Value) -> (String, String) {
        let result = ok(client.call("run.watch", params, None).await);
        (
            result["subscription_id"].as_str().unwrap().to_owned(),
            result["state"].as_str().unwrap().to_owned(),
        )
    }

    /// Reads events until the subscription's `subscription.ended`, checking that each belongs to
    /// it and that the sequence numbers run from 1 without a gap.
    pub async fn events_until_end(
        client: &mut Client,
        subscription: &str,
    ) -> Vec<Map<String, Value>> {
        let mut events = Vec::new();
        loop {
            let event = client.next_object().await.expect("an event");
            assert_eq!(event["type"], "event", "{event:?}");
            assert_eq!(event["subscription"], subscription);
            assert_eq!(
                event["seq"],
                json!(events.len() + 1),
                "consecutive sequence numbers"
            );
            let ended = event["event"] == "subscription.ended";
            events.push(event);
            if ended {
                return events;
            }
        }
    }

    pub fn names(events: &[Map<String, Value>]) -> Vec<String> {
        events
            .iter()
            .map(|event| event["event"].as_str().unwrap().to_owned())
            .collect()
    }

    pub fn states(events: &[Map<String, Value>]) -> Vec<String> {
        events
            .iter()
            .filter(|event| event["event"] == "run.state")
            .map(|event| event["data"]["state"].as_str().unwrap().to_owned())
            .collect()
    }

    pub fn output(events: &[Map<String, Value>]) -> String {
        events
            .iter()
            .filter(|event| event["event"] == "run.output")
            .map(|event| event["data"]["chunk"]["data"].as_str().unwrap().to_owned())
            .collect()
    }

    /// A protocol time as Unix milliseconds, which sort where the strings may not.
    pub fn instant(value: &Value) -> i64 {
        overcoil_protocol::time::parse_time(value.as_str().unwrap()).unwrap()
    }

    pub async fn history(client: &mut Client, params: Value) -> Vec<Value> {
        ok(client.call("history.list", params, None).await)["items"]
            .as_array()
            .unwrap()
            .clone()
    }
}

use helpers::*;

#[tokio::test]
async fn a_watch_reports_every_state_change_the_output_and_the_end() {
    let temp = world(&[(
        "hello",
        command("4001", "hello", "[\"/usr/bin/printf\", \"hi\\\\n\"]"),
        Policy::Confirm,
    )]);
    let running = support::start_runtime(&temp).await;
    let (mut local, _agent, mut app) = clients(&temp, &running).await;

    let requested = request(&mut local, "hello", "w-1").await;
    assert_eq!(requested["state"], "awaiting_confirmation");
    let run = requested["run_id"].as_str().unwrap().to_owned();
    let (subscription, state) = watch(&mut local, json!({"run_id": run})).await;
    assert!(subscription.starts_with("sub_"));
    assert_eq!(state, "awaiting_confirmation");

    assert!(app.confirm_pending(&run).await.ok);
    let events = events_until_end(&mut local, &subscription).await;
    assert_eq!(
        states(&events),
        ["queued", "starting", "running", "succeeded"],
        "every change, in order, each once"
    );
    assert_eq!(output(&events), "hi\n");
    let names = names(&events);
    assert_eq!(
        &names[names.len() - 2..],
        ["run.ended", "subscription.ended"]
    );
    let running_at = names.iter().position(|n| n == "run.state").unwrap() + 2;
    let first_output = names.iter().position(|n| n == "run.output").unwrap();
    assert!(
        first_output > running_at,
        "output follows the start: {names:?}"
    );
    for event in events.iter().filter(|event| event["event"] == "run.state") {
        assert_eq!(event["data"]["run_id"], json!(run));
        assert_eq!(
            event["data"]["command_id"],
            "4b3a2c1d-0e9f-4a8b-9c7d-6e5f4a3b4001"
        );
        assert!(event["data"]["at"].is_string());
        assert_eq!(event["data"]["rejection"], Value::Null);
    }
    let ended = &events[events.len() - 2]["data"];
    assert_eq!(ended["state"], "succeeded");
    assert_eq!(ended["process_outcome"]["exit_code"], 0);
    assert_eq!(ended["task_outcome"]["result_file"], "missing");
    assert_eq!(events.last().unwrap()["data"]["reason"], "completed");

    // A watch of an ended run: the stored chunks, the end, and nothing else; the same chunks the
    // live watch saw, from any sequence number.
    let (again, state) = watch(&mut local, json!({"run_id": run, "after_seq": 0})).await;
    assert_eq!(state, "succeeded");
    let replay = events_until_end(&mut local, &again).await;
    assert_eq!(
        names_of(&replay),
        ["run.output", "run.ended", "subscription.ended"]
    );
    assert_eq!(output(&replay), "hi\n");
    let last_seq = status(&mut local, &run).await["last_output_seq"].clone();
    let (after, _) = watch(&mut local, json!({"run_id": run, "after_seq": last_seq})).await;
    assert_eq!(
        names_of(&events_until_end(&mut local, &after).await),
        ["run.ended", "subscription.ended"]
    );
    let (quiet, _) = watch(&mut local, json!({"run_id": run, "include_output": false})).await;
    assert_eq!(
        names_of(&events_until_end(&mut local, &quiet).await),
        ["run.ended", "subscription.ended"]
    );
    running.stop().await;
}

fn names_of(events: &[Map<String, Value>]) -> Vec<String> {
    names(events)
}

#[tokio::test]
async fn subscriptions_end_when_cancelled_and_a_session_holds_sixteen() {
    let temp = world(&[(
        "hello",
        command("4002", "hello", "[\"/usr/bin/printf\", \"hi\"]"),
        Policy::Confirm,
    )]);
    let running = support::start_runtime(&temp).await;
    let (mut local, mut agent, _app) = clients(&temp, &running).await;
    let run = run_id(&mut local, "hello", "s-1").await;

    // The subscription's last event comes before the response that ends it.
    let (subscription, _) = watch(&mut local, json!({"run_id": run})).await;
    let id = local
        .request(
            "subscription.cancel",
            json!({"subscription_id": subscription}),
            None,
        )
        .await;
    let ended = local.next_object().await.unwrap();
    assert_eq!(ended["type"], "event");
    assert_eq!(ended["event"], "subscription.ended");
    assert_eq!(ended["subscription"], json!(subscription));
    assert_eq!(ended["seq"], 1);
    assert_eq!(ended["data"]["reason"], "cancelled");
    let response = local.next_response().await;
    assert_eq!(response.id.as_deref(), Some(id.as_str()));
    let result = ok(response);
    assert_eq!(result["subscription_id"], json!(subscription));
    assert_eq!(result["ended"], true);
    let again = local
        .call(
            "subscription.cancel",
            json!({"subscription_id": subscription}),
            None,
        )
        .await;
    let (code, field, details) = refusal(&again);
    assert_eq!(code, "not_found");
    assert_eq!(field.as_deref(), Some("/params/subscription_id"));
    assert_eq!(details["resource"], "subscription");

    // Sixteen at once, then session_busy; ending one makes room.
    let mut open = Vec::new();
    for _ in 0..16 {
        open.push(watch(&mut local, json!({"run_id": run})).await.0);
    }
    let busy = local.call("run.watch", json!({"run_id": run}), None).await;
    let (code, _, details) = refusal(&busy);
    assert_eq!(code, "session_busy");
    assert_eq!(details["limit"], 16);
    let id = local
        .request(
            "subscription.cancel",
            json!({"subscription_id": open[0]}),
            None,
        )
        .await;
    assert_eq!(
        local.next_object().await.unwrap()["event"],
        "subscription.ended"
    );
    assert_eq!(local.next_response().await.id.as_deref(), Some(id.as_str()));
    watch(&mut local, json!({"run_id": run})).await;

    // A run the principal can't see is one that doesn't exist.
    let unknown = local
        .call(
            "run.watch",
            json!({"run_id": "run_01j8x4a0b2c4d6e8f0g2h4j6k8"}),
            None,
        )
        .await;
    assert_eq!(refusal(&unknown).0, "run_not_found");
    let hidden = agent.call("run.watch", json!({"run_id": run}), None).await;
    assert_eq!(refusal(&hidden).0, "run_not_found");
    running.stop().await;
}

#[tokio::test]
async fn a_runtime_that_stops_ends_every_subscription_first() {
    let temp = world(&[(
        "hello",
        command("4005", "hello", "[\"/usr/bin/printf\", \"hi\"]"),
        Policy::Confirm,
    )]);
    let running = support::start_runtime(&temp).await;
    let (mut local, _agent, _app) = clients(&temp, &running).await;
    let run = run_id(&mut local, "hello", "x-1").await;
    let (subscription, _) = watch(&mut local, json!({"run_id": run})).await;
    let stopping = tokio::spawn(running.stop());
    let ended = events_until_end(&mut local, &subscription).await;
    assert_eq!(names(&ended), ["subscription.ended"]);
    assert_eq!(ended[0]["data"]["reason"], "shutting_down");
    let closing = local.next_object().await.expect("session.closing");
    assert_eq!(
        closing["event"], "session.closing",
        "the session's last frame"
    );
    assert_eq!(closing["data"]["reason"], "shutdown");
    assert_eq!(local.next_object().await, None);
    stopping.await.unwrap();
}

#[tokio::test]
async fn cancelling_a_waiting_run_ends_it_before_the_boundary_and_frees_its_command() {
    let temp = world(&[
        (
            "hello",
            command("4003", "hello", "[\"/usr/bin/printf\", \"hi\"]"),
            Policy::Confirm,
        ),
        (
            "quick",
            command("4004", "quick", "[\"/usr/bin/printf\", \"ok\"]"),
            Policy::AllowScoped,
        ),
    ]);
    let running = support::start_runtime(&temp).await;
    let (mut local, mut agent, mut app) = clients(&temp, &running).await;

    let run = run_id(&mut agent, "hello", "c-1").await;
    // Watched from another session, whose events never interleave with the agent's responses.
    let (subscription, _) = watch(&mut local, json!({"run_id": run})).await;
    let cancelled = ok(agent.call("run.cancel", json!({"run_id": run}), None).await);
    assert_eq!(
        Value::Object(cancelled),
        json!({"run_id": run, "state": "cancelled", "cancel": "requested", "before_dispatch": true})
    );
    let events = events_until_end(&mut local, &subscription).await;
    assert_eq!(states(&events), ["cancelled"]);
    assert_eq!(names(&events)[1..], ["run.ended", "subscription.ended"]);
    assert_eq!(events[1]["data"]["process_outcome"], Value::Null);

    let recorded = status(&mut agent, &run).await;
    assert_eq!(recorded["state"], "cancelled");
    assert_eq!(
        recorded["cancellation"]["principal_id"],
        json!(AGENT),
        "the requester is recorded"
    );
    assert_eq!(recorded["cancellation"]["before_dispatch"], true);
    assert!(recorded["ended_at"].is_string());
    assert_eq!(recorded["started_at"], Value::Null);
    assert_eq!(
        recorded["environment"],
        Value::Null,
        "it never passed the boundary"
    );

    // The confirmation is gone: the app no longer lists it, and an answer finds it ended.
    let pending = ok(app.call("run.pending", json!({}), None).await);
    assert!(pending["runs"].as_array().unwrap().is_empty());
    let answer = app
        .call(
            "decision.confirm_run",
            json!({
                "run_id": run,
                "answer": "confirm",
                "invocation_fingerprint": "0".repeat(64),
                "target": null,
                "presence": null
            }),
            None,
        )
        .await;
    assert_eq!(refusal(&answer).0, "confirmation_expired");

    // Answered once; the command is free again.
    let repeated = ok(agent.call("run.cancel", json!({"run_id": run}), None).await);
    assert_eq!(repeated["cancel"], "already_requested");
    assert_eq!(repeated["before_dispatch"], true);
    let second = request(&mut agent, "hello", "c-2").await;
    assert_eq!(
        second["state"], "awaiting_confirmation",
        "not already_running"
    );

    // The agent sees and cancels only its own runs; the app cancels any run.
    let local_run = run_id(&mut local, "quick", "c-3").await;
    let hidden = agent
        .call("run.cancel", json!({"run_id": local_run}), None)
        .await;
    assert_eq!(refusal(&hidden).0, "run_not_found");
    let unknown = agent
        .call(
            "run.cancel",
            json!({"run_id": "run_01j8x4a0b2c4d6e8f0g2h4j6k8"}),
            None,
        )
        .await;
    assert_eq!(refusal(&unknown).0, "run_not_found");
    let second = second["run_id"].as_str().unwrap().to_owned();
    let by_app = ok(app
        .call("run.cancel", json!({"run_id": second}), None)
        .await);
    assert_eq!(by_app["cancel"], "requested");
    assert_eq!(
        status(&mut agent, &second).await["cancellation"]["principal_id"],
        "prn_00000000000000000000000000"
    );

    // An ended run needs nothing.
    let finished = support::Client::wait_for_run(&mut local, &local_run).await;
    assert_eq!(finished["state"], "succeeded");
    let not_needed = ok(local
        .call("run.cancel", json!({"run_id": local_run}), None)
        .await);
    assert_eq!(
        Value::Object(not_needed),
        json!({"run_id": local_run, "state": "succeeded", "cancel": "not_needed", "before_dispatch": null})
    );
    running.stop().await;
}

#[tokio::test]
async fn a_queued_run_is_cancelled_before_it_starts_and_a_started_one_is_stopped() {
    let temp = Temp::new();
    let release = temp.root.join("release").to_string_lossy().into_owned();
    let mut commands: Vec<(String, Vec<u8>, Policy)> = (0..RUNNING_LIMIT)
        .map(|index| {
            (
                format!("hold-{index}"),
                hold(&format!("41{index:02}"), &format!("hold-{index}"), &release),
                Policy::AllowScoped,
            )
        })
        .collect();
    commands.push((
        "quick".to_owned(),
        command("4200", "quick", "[\"/usr/bin/printf\", \"ok\"]"),
        Policy::AllowScoped,
    ));
    let borrowed: Vec<(&str, Vec<u8>, Policy)> = commands
        .iter()
        .map(|(name, bytes, policy)| (name.as_str(), bytes.clone(), *policy))
        .collect();
    let temp = world_in(temp, &borrowed);
    let release = temp.root.join("release");
    let running = support::start_runtime(&temp).await;
    let (mut local, _agent, _app) = clients(&temp, &running).await;

    let mut holders = Vec::new();
    for index in 0..RUNNING_LIMIT {
        holders.push(run_id(&mut local, &format!("hold-{index}"), &format!("h-{index}")).await);
    }
    for holder in &holders {
        wait_for_state(&mut local, holder, "running").await;
    }

    // A queued run is cancelled and never starts, even once slots free.
    let queued = request(&mut local, "quick", "q-1").await;
    assert_eq!(queued["state"], "queued");
    let queued = queued["run_id"].as_str().unwrap().to_owned();
    let cancelled = ok(local
        .call("run.cancel", json!({"run_id": queued}), None)
        .await);
    assert_eq!(cancelled["state"], "cancelled");
    assert_eq!(cancelled["before_dispatch"], true);

    // A run past the boundary has its cancellation recorded after the boundary and is stopped,
    // which frees its running slot; the cancelled queued run still never starts.
    let stopped = ok(local
        .call("run.cancel", json!({"run_id": holders[0]}), None)
        .await);
    assert_eq!(stopped["cancel"], "requested");
    assert_eq!(stopped["before_dispatch"], false);
    let held = support::Client::wait_for_run(&mut local, &holders[0]).await;
    assert_eq!(held["state"], "cancelled");
    assert_eq!(held["cancellation"]["before_dispatch"], false);
    let holders = &holders[1..];

    fs::write(&release, b"").unwrap();
    for holder in holders {
        assert_eq!(
            support::Client::wait_for_run(&mut local, holder).await["state"],
            "succeeded"
        );
    }
    let after = status(&mut local, &queued).await;
    assert_eq!(after["state"], "cancelled");
    assert_eq!(after["started_at"], Value::Null);
    assert_eq!(after["environment"], Value::Null);
    running.stop().await;
}

#[tokio::test]
async fn history_lists_what_each_principal_may_read_newest_first() {
    let temp = world(&[
        (
            "hello",
            command("4301", "hello", "[\"/usr/bin/printf\", \"hi\"]"),
            Policy::Confirm,
        ),
        (
            "fail",
            command("4302", "fail", "[\"/bin/sh\", \"-c\", \"exit 3\"]"),
            Policy::AllowScoped,
        ),
    ]);
    let running = support::start_runtime(&temp).await;
    let (mut local, mut agent, mut app) = clients(&temp, &running).await;

    // The agent: two failed runs, a cancelled one, and two revisions of a proposal, the first
    // rejected with a note.
    for id in ["f-1", "f-2"] {
        let run = run_id(&mut agent, "fail", id).await;
        assert_eq!(
            support::Client::wait_for_run(&mut agent, &run).await["state"],
            "failed"
        );
    }
    let waiting = run_id(&mut agent, "hello", "h-1").await;
    ok(agent
        .call("run.cancel", json!({"run_id": waiting}), None)
        .await);
    let content = "---\novercoil: 1\nname: draft\ntitle: Draft\nrisk: confirm\ncwd: /tmp\n---\n\n## Run\n\n```argv\n[\"/usr/bin/printf\", \"one\"]\n```\n";
    let created = ok(local
        .call(
            "proposal.create",
            json!({"root": "fixtures", "path": "draft.md", "content": content}),
            Some("p-1"),
        )
        .await);
    // The local principal wrote it, so it is local's proposal; the agent has no writable root.
    ok(app
        .call(
            "decision.reject",
            json!({"command_id": created["command"]["id"], "note": "Print two words."}),
            None,
        )
        .await);
    let updated_content = content
        .replace(
            "name: draft\n",
            &format!(
                "id: \"{}\"\nname: draft\n",
                created["command"]["id"].as_str().unwrap()
            ),
        )
        .replace("\"one\"", "\"one two\"");
    ok(local
        .call(
            "proposal.update",
            json!({
                "command": created["command"]["id"],
                "expected_revision": created["command"]["full_file_revision"],
                "content": updated_content
            }),
            Some("p-2"),
        )
        .await);
    let app_run = run_id(&mut app, "fail", "a-1").await;
    support::Client::wait_for_run(&mut app, &app_run).await;

    // The agent reads its own runs only.
    let mine = history(&mut agent, json!({})).await;
    let kinds: Vec<&str> = mine.iter().map(|e| e["kind"].as_str().unwrap()).collect();
    assert_eq!(
        kinds,
        ["run", "run", "run"],
        "no proposal of its own, no other run"
    );
    assert!(
        mine.iter()
            .all(|entry| entry["principal_id"] == json!(AGENT))
    );
    // Named as its enrollment record names it.
    assert!(
        mine.iter()
            .all(|entry| entry["principal_name"] == "agent" && entry["principal_kind"] == "mcp")
    );
    // A run cancelled before it started has neither outcome; one whose process failed and left
    // no result file has the file's state and no report of its own.
    assert_eq!(mine[0]["task_outcome"], Value::Null);
    assert_eq!(mine[0]["rejection_code"], Value::Null);
    assert_eq!(
        mine[1]["task_outcome"],
        json!({"status": null, "result_file": "missing"})
    );
    assert_eq!(mine[1]["rejection_code"], Value::Null);
    assert_eq!(mine[0]["state"], "cancelled");
    assert_eq!(mine[0]["run_id"], json!(waiting));
    assert_eq!(
        mine[0]["summary"],
        "Run of hello was cancelled before it started."
    );
    assert_eq!(mine[1]["state"], "failed");
    assert_eq!(
        mine[1]["summary"], mine[2]["summary"],
        "runs that ended the same way read the same"
    );
    assert_eq!(mine[1]["summary"], "Run of fail failed with exit code 3.");
    for entry in &mine {
        assert!(entry["entry_id"].as_str().unwrap().starts_with("h_"));
        assert_eq!(entry["note"], Value::Null);
        assert_eq!(entry["schedule_id"], Value::Null);
        assert_eq!(entry["verification_id"], Value::Null);
    }
    let ats: Vec<i64> = mine.iter().map(|e| instant(&e["at"])).collect();
    let mut sorted = ats.clone();
    sorted.sort_by(|a, b| b.cmp(a));
    assert_eq!(ats, sorted, "newest first");

    // The local principal (the cli set) reads every run, and its own proposals.
    let every = history(&mut local, json!({"kinds": ["run"]})).await;
    assert_eq!(every.len(), 4);
    assert!(every.iter().any(|entry| entry["run_id"] == json!(app_run)));
    let app_entry = every
        .iter()
        .find(|entry| entry["run_id"] == json!(app_run))
        .unwrap();
    assert_eq!(
        (&app_entry["principal_name"], &app_entry["principal_kind"]),
        (&json!("app"), &json!("app")),
        "the app principal reads as the app"
    );
    let proposals = history(&mut local, json!({"kinds": ["proposal"]})).await;
    assert_eq!(proposals.len(), 2);
    for proposal in &proposals {
        assert_eq!(proposal["principal_name"], "local");
        assert_eq!(proposal["principal_kind"], "cli");
        assert_eq!(proposal["task_outcome"], Value::Null);
        assert_eq!(proposal["rejection_code"], Value::Null);
    }
    assert_eq!(proposals[0]["state"], "proposed");
    assert_eq!(proposals[0]["note"], Value::Null);
    assert_eq!(proposals[1]["state"], "rejected");
    assert_eq!(proposals[1]["note"], "Print two words.");
    assert_eq!(proposals[1]["summary"], "Proposal draft was rejected.");
    assert_eq!(proposals[0]["command_id"], created["command"]["id"]);

    // Filters: a command, an instant range, pages.
    let failures = history(&mut local, json!({"kinds": ["run"], "command": "fail"})).await;
    assert_eq!(failures.len(), 3);
    let newest_at = every[0]["at"].clone();
    let since = history(&mut local, json!({"kinds": ["run"], "since": newest_at})).await;
    assert!(
        since
            .iter()
            .all(|entry| instant(&entry["at"]) >= instant(&newest_at))
    );
    assert!(
        since
            .iter()
            .any(|entry| entry["entry_id"] == every[0]["entry_id"])
    );
    let until = history(&mut local, json!({"kinds": ["run"], "until": newest_at})).await;
    assert!(
        until
            .iter()
            .all(|entry| instant(&entry["at"]) < instant(&newest_at))
    );
    assert_eq!(since.len() + until.len(), 4);
    let first = ok(local
        .call(
            "history.list",
            json!({"kinds": ["run"], "page": {"limit": 3}}),
            None,
        )
        .await);
    let cursor = first["next_cursor"].clone();
    assert!(cursor.is_string());
    let rest = ok(local
        .call(
            "history.list",
            json!({"kinds": ["run"], "page": {"limit": 3, "cursor": cursor}}),
            None,
        )
        .await);
    let paged: Vec<Value> = first["items"]
        .as_array()
        .unwrap()
        .iter()
        .chain(rest["items"].as_array().unwrap())
        .cloned()
        .collect();
    assert_eq!(paged, every);
    assert_eq!(rest["next_cursor"], Value::Null);
    let crossed = local
        .call(
            "history.list",
            json!({"kinds": ["proposal"], "page": {"limit": 3, "cursor": cursor}}),
            None,
        )
        .await;
    assert_eq!(refusal(&crossed).0, "invalid_cursor");

    // Refusals.
    for (params, code, field) in [
        (
            json!({"kinds": []}),
            "invalid_params",
            Some("/params/kinds"),
        ),
        (
            json!({"kinds": ["run", "run"]}),
            "invalid_params",
            Some("/params/kinds"),
        ),
        (
            json!({"since": "yesterday"}),
            "invalid_params",
            Some("/params/since"),
        ),
        (
            json!({"command": "nothing"}),
            "command_not_found",
            Some("/params/command"),
        ),
    ] {
        let refused = local.call("history.list", params.clone(), None).await;
        let (got, got_field, _) = refusal(&refused);
        assert_eq!(
            (got.as_str(), got_field.as_deref()),
            (code, field),
            "{params}"
        );
    }

    // Entry IDs are the same after a restart.
    running.stop().await;
    let running = support::start_runtime(&temp).await;
    let (mut local, _agent, _app) = clients(&temp, &running).await;
    let again = history(&mut local, json!({"kinds": ["run"]})).await;
    assert_eq!(again, every);
    running.stop().await;
}

#[cfg(test)]
mod paging {
    use super::*;

    /// Seeds the store with `count` of the agent's runs, requested in groups of `tied` at one
    /// instant ten milliseconds apart, before the runtime starts.
    pub fn seed_runs(temp: &Temp, count: usize, tied: usize) {
        let mut store = temp.open_store();
        for index in 0..count {
            let run_id = format!("run_seeded{index:02}");
            let at = NOW_MS + 10 * i64::try_from(index / tied).unwrap();
            store
                .request_run(
                    &Request {
                        principal_id: AGENT.to_owned(),
                        request_id: run_id.clone(),
                        op: "run.request".to_owned(),
                        params_digest: "0".repeat(64),
                        submitted_at: at,
                    },
                    &NewRun {
                        run_id: run_id.clone(),
                        command_id: "4b3a2c1d-0e9f-4a8b-9c7d-6e5f4a3b4401".to_owned(),
                        root_id: temp.root_id.clone(),
                        path: "seeded.md".to_owned(),
                        name: "seeded".to_owned(),
                        title: None,
                        principal_id: AGENT.to_owned(),
                        request_id: run_id,
                        requested_at: at,
                        full_file_revision: "1".repeat(64),
                        executable_digest: "2".repeat(64),
                        schema_digest: "3".repeat(64),
                        inputs_json: "{}".to_owned(),
                        flow: false,
                    },
                    |_| RequestDecision::Queued,
                    &mut never,
                )
                .unwrap();
        }
    }

    /// Every page of a listing from its first, with how many records the store read for each.
    pub async fn pages(
        client: &mut Client,
        running: &Running,
        params: &Value,
        limit: u64,
    ) -> Vec<(Vec<Value>, u64)> {
        let mut pages = Vec::new();
        let mut cursor = Value::Null;
        loop {
            let mut call = params.clone();
            call["page"] = json!({"limit": limit, "cursor": cursor});
            let before = running.history_rows();
            let page = ok(client.call("history.list", call, None).await);
            let read = running.history_rows() - before;
            pages.push((page["items"].as_array().unwrap().clone(), read));
            cursor = page["next_cursor"].clone();
            if cursor.is_null() {
                return pages;
            }
        }
    }
}

use paging::*;

/// A page of `history.list` resumes after the entry the last one ended with, in the order newest
/// first and then by entry ID, ties across a page boundary included, so a run requested during
/// a traversal moves nothing after its place; `since` and `kinds` select within the pages; and
/// each page reads from the store no more than its limit and one more of each kind it lists.
#[tokio::test]
async fn history_pages_resume_after_the_entry_they_ended_with() {
    let temp = world(&[(
        "hello",
        command("4401", "hello", "[\"/usr/bin/printf\", \"hi\"]"),
        Policy::Confirm,
    )]);
    // Four instants of three runs each.
    seed_runs(&temp, 12, 3);
    let running = support::start_runtime(&temp).await;
    let (mut local, mut agent, _app) = clients(&temp, &running).await;
    for (path, id) in [("one.md", "p-1"), ("two.md", "p-2")] {
        let content = "---\novercoil: 1\nname: draft\ntitle: Draft\nrisk: confirm\ncwd: /tmp\n---\n\n## Run\n\n```argv\n[\"/usr/bin/printf\", \"one\"]\n```\n"
            .replace("name: draft", &format!("name: {}", path.trim_end_matches(".md")));
        ok(local
            .call(
                "proposal.create",
                json!({"root": "fixtures", "path": path, "content": content}),
                Some(id),
            )
            .await);
    }

    let kinds = json!({"kinds": ["run", "proposal"]});
    let mut whole = kinds.clone();
    whole["page"] = json!({"limit": 200});
    let every = ok(local.call("history.list", whole, None).await)["items"]
        .as_array()
        .unwrap()
        .clone();
    assert_eq!(every.len(), 14, "twelve runs and two proposals");
    let order: Vec<(i64, String)> = every
        .iter()
        .map(|e| {
            (
                instant(&e["at"]),
                e["entry_id"].as_str().unwrap().to_owned(),
            )
        })
        .collect();
    let mut sorted = order.clone();
    sorted.sort_by(|a, b| b.0.cmp(&a.0).then_with(|| a.1.cmp(&b.1)));
    assert_eq!(order, sorted, "newest first, then by entry ID");

    // Pages of 2 split every group of three runs requested together. A run requested after the
    // first page is newer than its place, so it appears in no later page and moves none.
    let mut cursor = Value::Null;
    let mut paged = Vec::new();
    let mut first = true;
    loop {
        let mut call = kinds.clone();
        call["page"] = json!({"limit": 2, "cursor": cursor});
        let before = running.history_rows();
        let page = ok(local.call("history.list", call, None).await);
        assert!(
            running.history_rows() - before <= 2 * 3,
            "a page and one more of each kind"
        );
        paged.extend(page["items"].as_array().unwrap().iter().cloned());
        cursor = page["next_cursor"].clone();
        if first {
            first = false;
            let requested = request(&mut agent, "hello", "h-1").await;
            assert_eq!(requested["state"], "awaiting_confirmation");
        }
        if cursor.is_null() {
            break;
        }
    }
    assert_eq!(paged, every, "every entry once, in order");

    // `since` within pages: the entries at or after the second instant of the runs.
    let since_at = every
        .iter()
        .filter(|e| e["kind"] == "run")
        .map(|e| instant(&e["at"]))
        .min()
        .unwrap()
        + 10;
    let since = json!({"kinds": ["run"], "since": overcoil_store::instant::to_time(since_at)});
    let listed: Vec<Value> = pages(&mut local, &running, &since, 4)
        .await
        .into_iter()
        .flat_map(|(items, read)| {
            assert!(read <= 5, "a page of runs and one more");
            items
        })
        .collect();
    let expected: Vec<Value> = every
        .iter()
        .filter(|e| e["kind"] == "run" && instant(&e["at"]) >= since_at)
        .cloned()
        .collect();
    assert_eq!(
        listed.len(),
        10,
        "nine seeded runs and the one requested since"
    );
    assert_eq!(
        listed[1..],
        expected[..],
        "the seeded runs after the newest, in order"
    );

    // `kinds`: the proposals alone, and no run read for them.
    let proposals = pages(&mut local, &running, &json!({"kinds": ["proposal"]}), 1).await;
    assert_eq!(proposals.len(), 2);
    for (items, read) in &proposals {
        assert_eq!(items.len(), 1);
        assert_eq!(items[0]["kind"], "proposal");
        assert!(*read <= 2, "the page's proposal and one more, and no run");
    }

    // A cursor whose place no page wrote is refused, as another listing's is.
    let mut call = kinds.clone();
    call["page"] = json!({"limit": 2});
    let cursor = ok(local.call("history.list", call, None).await)["next_cursor"]
        .as_str()
        .unwrap()
        .to_owned();
    let (_, key) = cursor.rsplit_once('.').unwrap();
    for forged in [
        format!("soon:h_0.{key}"),
        format!("{NOW_MS}.{key}"),
        "1.2".to_owned(),
    ] {
        let mut call = kinds.clone();
        call["page"] = json!({"limit": 2, "cursor": forged});
        let refused = local.call("history.list", call, None).await;
        assert_eq!(refusal(&refused).0, "invalid_cursor", "{forged}");
    }
    running.stop().await;
}
