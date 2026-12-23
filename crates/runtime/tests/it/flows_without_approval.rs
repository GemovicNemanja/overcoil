//! Flows without approval (`spec/policy/flows.md`, a flow without approval;
//! `spec/policy/approval.md`, condition 5) with a real runtime over the fake platform, and the
//! `ARCHITECTURE.md` §10.2 engine invariants for them:
//!
//! - a low-risk flow needs no approval whatever its children do: its boundary rests on no
//!   admission and pins nothing, and each step run is decided for its child, without approval when
//!   it qualifies and otherwise under the child's own approval;
//! - a child that needs approval and has none refuses the flow before anything starts, naming the
//!   child, unless its step waits for a person, and from no client's claim;
//! - a changed child that needs approval runs nothing until it is approved, and one that needs
//!   none runs without approval;
//! - a `touch_id` child still asks for Touch ID; a flow file with a `schedule`, a high-risk child
//!   and a declined version never run without approval;
//! - an offer or a hand-off of a flow without approval rests on the child's captured revision;
//! - no client reaches a human decision about a flow, and its runs without approval append no
//!   policy record;
//! - nothing the runtime reports about a flow without approval claims its runs are contained.
//!
//! The platform is `support::FakeUnapproved`, whose spawn starts the process through the standard
//! library and counts it, so these tests run on Linux.

#![cfg(debug_assertions)]

use crate::support;

use std::path::PathBuf;
use std::sync::Arc;

use serde_json::{Value, json};

use overcoil_protocol::decisions::APPROVAL_ONLY;
use overcoil_runtime::serve::{Running, start};
use overcoil_store::invocation::Scope;
use overcoil_store::open::Store;
use overcoil_store::policy::{Policy, SecretGrant};
use support::{Client, FakeUnapproved, Temp, answering, touch_id, variant};

use crate::flows::helpers::{
    approve_flow, child_id, db, flow, grant, local, settled, step, step_runs,
};

const FLOW: &str = "ac6d5b7f-2a8e-4d4f-b1b2-6e7f8091a6c1";
const SUB: &str = "ac6d5b7f-2a8e-4d4f-b1b2-6e7f8091a6c2";

const SAY: &str = "0601";
const ECHO: &str = "0602";
const PRINTF: &str = "[\"/usr/bin/printf\", \"%s\", {\"param\": \"word\"}]";

#[cfg(test)]
mod helpers {
    use super::*;

    /// A child that prints the word it is given.
    pub fn printing(suffix: &str, name: &str) -> Vec<u8> {
        variant(suffix, name, PRINTF)
    }

    /// `bytes` with `env` filling `TOKEN` from the saved secret `token`.
    pub fn with_secret(bytes: &[u8]) -> Vec<u8> {
        String::from_utf8(bytes.to_vec())
            .unwrap()
            .replace(
                "timeout_seconds: 10\n",
                "timeout_seconds: 10\nenv:\n  TOKEN: {secret: token}\n",
            )
            .into_bytes()
    }

    /// The two-step flow over `SAY` and `ECHO`, its file written.
    pub fn two_steps(temp: &Temp) -> Vec<u8> {
        let block = format!(
            "steps:\n{}{}result: [second]\n",
            step("first", ECHO, "hi", "stop"),
            step("second", SAY, "{input: word}", "stop"),
        );
        temp.write_command("flow", &flow(FLOW, "two-steps", 60, &block))
    }

    /// A store with the root registered and nothing approved.
    pub fn registered(temp: &Temp) -> Store {
        let mut store = temp.open_store();
        temp.register_root(&mut store);
        store
    }

    /// [`registered`], once the person asked for approval back for access, buttons and schedules.
    pub fn asking(temp: &Temp) -> Store {
        let mut store = registered(temp);
        crate::without_approval::helpers::ask_for_access(&mut store);
        store
    }

    pub async fn serving(temp: &Temp) -> (Running, Arc<FakeUnapproved>) {
        let fake = FakeUnapproved::new();
        let mut config = temp.config();
        config.unapproved =
            Some(Arc::clone(&fake) as Arc<dyn overcoil_runtime::unapproved::Platform>);
        (start(config).await.unwrap(), fake)
    }

    pub async fn request(
        client: &mut Client,
        name: &str,
        id: &str,
    ) -> overcoil_protocol::envelope::Response {
        client
            .call(
                "run.request",
                json!({"command": name, "inputs": {"word": "hi"}, "expected_schema_digest": null}),
                Some(id),
            )
            .await
    }

    pub fn run_id(response: overcoil_protocol::envelope::Response) -> String {
        response
            .result
            .unwrap_or_else(|| panic!("{:?}", response.error))["run_id"]
            .as_str()
            .unwrap()
            .to_owned()
    }

    /// The `needs_approval` `command.list` reports for the command named `name`.
    pub async fn needs(client: &mut Client, name: &str) -> Value {
        let listing = client.call("command.list", json!({}), None).await;
        let listing = listing.result.unwrap();
        listing["items"]
            .as_array()
            .unwrap()
            .iter()
            .find(|item| item["name"] == name)
            .unwrap_or_else(|| panic!("{name} isn't listed"))["needs_approval"]
            .clone()
    }

    /// The step runs of `flow_run_id`, in claim order.
    pub fn step_run_ids(temp: &Temp, flow_run_id: &str) -> Vec<String> {
        let db = db(temp);
        let mut statement = db
            .prepare(
                "SELECT s.run_id FROM flow_step_runs s JOIN runs r ON r.run_id = s.run_id
                 WHERE s.flow_run_id = ?1 ORDER BY r.rowid",
            )
            .unwrap();
        statement
            .query_map([flow_run_id], |row| row.get(0))
            .unwrap()
            .collect::<Result<_, _>>()
            .unwrap()
    }

    /// The error a refused request answered with, by its code and its reason.
    pub fn refused(response: &overcoil_protocol::envelope::Response) -> (String, Value) {
        let error = response
            .error
            .as_ref()
            .unwrap_or_else(|| panic!("the request was taken: {:?}", response.result));
        (
            error.code.clone(),
            error.details.get("reason").cloned().unwrap_or(Value::Null),
        )
    }

    pub fn never_approved() -> (String, Value) {
        ("not_approved".to_owned(), json!("never_approved"))
    }
}

use helpers::*;

/// `ARCHITECTURE.md` §10.2: a flow whose every child uses nothing Overcoil adds runs without approval,
/// each child disclaimed, and the record says it had no approval.
#[tokio::test]
async fn a_flow_whose_children_use_nothing_added_runs_without_approval_each_child_disclaimed() {
    let temp = Temp::new();
    drop(registered(&temp));
    temp.write_command("say", &printing(SAY, "say"));
    temp.write_command("echo", &printing(ECHO, "echo"));
    two_steps(&temp);
    let (running, fake) = serving(&temp).await;
    let mut client = local(&temp, &running).await;
    assert_eq!(needs(&mut client, "two-steps").await, json!(false));

    let preview = client
        .call(
            "run.preview",
            json!({"command": "two-steps", "inputs": {"word": "hi"}}),
            None,
        )
        .await;
    let preview = preview
        .result
        .unwrap_or_else(|| panic!("{:?}", preview.error));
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

    let flow_run = run_id(request(&mut client, "two-steps", "nf-1").await);
    let ended = client.wait_for_run(&flow_run).await;
    assert_eq!(ended["state"], "succeeded", "{ended:?}");
    assert_eq!(ended["admission"], Value::Null);
    assert_eq!(ended["scope_kind"], "any_valid");
    assert_eq!(
        step_runs(&temp, &flow_run),
        [
            ("first".to_owned(), "succeeded".to_owned(), None),
            ("second".to_owned(), "succeeded".to_owned(), None),
        ]
    );
    for step_run in step_run_ids(&temp, &flow_run) {
        let status = client.wait_for_run(&step_run).await;
        assert_eq!(status["admission"], Value::Null, "{status:?}");
        assert_eq!(status["scope_kind"], "any_valid", "{status:?}");
    }
    assert_eq!(
        fake.started(),
        [
            PathBuf::from("/usr/bin/printf"),
            PathBuf::from("/usr/bin/printf")
        ],
        "each child is started disclaimed"
    );
    // The flow's dispatch rests on no admission and pins nothing.
    let invocation: String = db(&temp)
        .query_row(
            "SELECT invocation_json FROM dispatch_records WHERE run_id = ?1",
            [&flow_run],
            |row| row.get(0),
        )
        .unwrap();
    let invocation: Value = serde_json::from_str(&invocation).unwrap();
    assert_eq!(invocation["generation"], Value::Null);
    assert_eq!(invocation["basis"]["admission"], Value::Null);
    assert_eq!(invocation["children"], json!([]));
    assert_eq!(invocation["basis"]["children"], json!([]));
    running.stop().await;
}

/// `ARCHITECTURE.md` §10.2: a child that needs approval refuses the flow, and nothing starts, until the
/// flow is approved; then it runs under its approval, and nothing of it is disclaimed.
#[tokio::test]
async fn a_child_that_needs_approval_refuses_the_flow_until_it_is_approved() {
    let temp = Temp::new();
    let mut store = asking(&temp);
    let secret_child = with_secret(&printing(ECHO, "echo"));
    temp.write_command("echo", &secret_child);
    temp.write_command("say", &printing(SAY, "say"));
    let flow_bytes = two_steps(&temp);
    drop(store);

    let (running, fake) = serving(&temp).await;
    let mut client = local(&temp, &running).await;
    assert_eq!(needs(&mut client, "echo").await, json!(true));
    // The child waits for its own approval, never the flow, and the refusal names it.
    assert_eq!(needs(&mut client, "two-steps").await, json!(false));
    let response = request(&mut client, "two-steps", "nf-2").await;
    assert_eq!(refused(&response), never_approved());
    let message = response.error.unwrap().message;
    assert!(message.contains("echo"), "{message}");
    assert!(fake.started().is_empty());
    running.stop().await;

    // The person approves both children and the flow.
    store = temp.open_store();
    temp.admit_granting(
        &mut store,
        "echo.md",
        &secret_child,
        Policy::AllowScoped,
        Some(Scope::AnyValid),
        vec![SecretGrant {
            slot: "token".to_owned(),
            variable: "TOKEN".to_owned(),
        }],
    );
    let echo_pin = crate::flows::helpers::child_pin_of(&secret_child);
    let say_pin = crate::flows::helpers::child(&temp, &mut store, "say", &printing(SAY, "say"));
    approve_flow(
        &temp,
        &mut store,
        "flow",
        &flow_bytes,
        vec![echo_pin, say_pin],
        vec![grant("first", ECHO), grant("second", SAY)],
    );
    drop(store);
    let (running, fake) = serving(&temp).await;
    let mut client = local(&temp, &running).await;
    let flow_run = run_id(request(&mut client, "two-steps", "nf-3").await);
    let ended = client.wait_for_run(&flow_run).await;
    assert_ne!(ended["admission"], Value::Null, "{ended:?}");
    assert!(
        fake.started().is_empty(),
        "an approved flow's steps run under their approvals"
    );
    running.stop().await;
}

/// The approval keys in force reach a flow and each child it names: with
/// `approval.needed_when.secret` true recorded, a flow whose child references a secret is refused
/// for that child; false again, as the person's approval records it, it runs without approval; with `approval.needed_when.always` true
/// recorded for the children's folder, it needs approval again.
#[tokio::test]
async fn the_approval_settings_reach_a_flow_and_its_children() {
    use crate::approval_settings::helpers::{ALWAYS, SECRET, folder, record};
    let temp = Temp::new();
    let mut store = registered(&temp);
    temp.write_command("echo", &with_secret(&printing(ECHO, "echo")));
    temp.write_command("say", &printing(SAY, "say"));
    two_steps(&temp);
    let everything = overcoil_protocol::decisions::SettingScope::Global;
    record(&mut store, SECRET, everything.clone(), json!(true), None);
    drop(store);
    let (running, fake) = serving(&temp).await;
    let mut client = local(&temp, &running).await;
    let response = request(&mut client, "two-steps", "nf-t").await;
    assert_eq!(refused(&response), never_approved());
    assert!(fake.started().is_empty());
    running.stop().await;

    let mut store = temp.open_store();
    record(&mut store, SECRET, everything, json!(false), None);
    drop(store);
    let (running, _fake) = serving(&temp).await;
    let mut client = local(&temp, &running).await;
    assert_eq!(needs(&mut client, "two-steps").await, json!(false));
    let flow_run = run_id(request(&mut client, "two-steps", "nf-s").await);
    let ended = client.wait_for_run(&flow_run).await;
    assert_eq!(ended["admission"], Value::Null, "{ended:?}");
    running.stop().await;

    let mut store = temp.open_store();
    record(&mut store, ALWAYS, folder("fixtures"), json!(true), None);
    drop(store);
    let (running, fake) = serving(&temp).await;
    let mut client = local(&temp, &running).await;
    assert_eq!(needs(&mut client, "two-steps").await, json!(true));
    let response = request(&mut client, "two-steps", "nf-a").await;
    assert_eq!(refused(&response), never_approved());
    assert!(fake.started().is_empty());
    running.stop().await;
}

/// Once the person asks for approval back, a child whose file puts its runs in a protected
/// location needs approval from its file, whatever its step binds: it is reported so, and the
/// flow is refused at its boundary before any step starts (`spec/policy/approval.md`, what the file
/// fixes). The home folder is the test\u{2019}s own.
#[tokio::test]
async fn a_child_whose_file_works_in_a_protected_folder_refuses_the_flow_once_asked_for() {
    let temp = Temp::new();
    drop(asking(&temp));
    let person = temp.person();
    let in_documents = String::from_utf8(printing(ECHO, "echo")).unwrap().replace(
        "cwd: /tmp\n",
        "cwd: {workspace: home, path: Documents/reports}\n",
    );
    temp.write_command("echo", in_documents.as_bytes());
    temp.write_command("say", &printing(SAY, "say"));
    two_steps(&temp);

    let fake = FakeUnapproved::new();
    let mut config = temp.config();
    config.unapproved = Some(Arc::clone(&fake) as Arc<dyn overcoil_runtime::unapproved::Platform>);
    config.login_user = Some(person);
    let running = start(config).await.unwrap();
    let mut client = local(&temp, &running).await;
    assert_eq!(needs(&mut client, "echo").await, json!(true));
    assert_eq!(needs(&mut client, "say").await, json!(false));
    assert_eq!(needs(&mut client, "two-steps").await, json!(false));
    let response = request(&mut client, "two-steps", "nf-p").await;
    assert_eq!(refused(&response), never_approved());
    assert!(fake.started().is_empty(), "no step started");
    running.stop().await;
}

/// `ARCHITECTURE.md` §10.2: a changed child that needs approval runs nothing until it is approved, and
/// the flow never falls back to running without approval for it; a changed child that still uses
/// nothing Overcoil adds lets the flow run without approval.
#[tokio::test]
async fn a_changed_child_runs_nothing_until_approved() {
    let temp = Temp::new();
    let mut store = asking(&temp);
    let secret_child = with_secret(&printing(ECHO, "echo"));
    temp.write_command("echo", &secret_child);
    temp.admit_granting(
        &mut store,
        "echo.md",
        &secret_child,
        Policy::AllowScoped,
        Some(Scope::AnyValid),
        vec![SecretGrant {
            slot: "token".to_owned(),
            variable: "TOKEN".to_owned(),
        }],
    );
    let echo_pin = crate::flows::helpers::child_pin_of(&secret_child);
    let say_pin = crate::flows::helpers::child(&temp, &mut store, "say", &printing(SAY, "say"));
    let flow_bytes = two_steps(&temp);
    approve_flow(
        &temp,
        &mut store,
        "flow",
        &flow_bytes,
        vec![echo_pin, say_pin],
        vec![grant("first", ECHO), grant("second", SAY)],
    );
    drop(store);
    // The child changes and still references the secret.
    let changed = String::from_utf8(secret_child.clone())
        .unwrap()
        .replace("\"%s\"", "\"%s\\n\"");
    temp.write_command("echo", changed.as_bytes());

    let (running, fake) = serving(&temp).await;
    let mut client = local(&temp, &running).await;
    let response = request(&mut client, "two-steps", "nf-4").await;
    assert_eq!(
        refused(&response),
        ("not_approved".to_owned(), json!("changed_since_approval"))
    );
    assert!(fake.started().is_empty());
    running.stop().await;

    // A change that drops the secret leaves a child that uses nothing Overcoil adds.
    let plain = String::from_utf8(printing(ECHO, "echo"))
        .unwrap()
        .replace("\"%s\"", "\"%s\\n\"");
    temp.write_command("echo", plain.as_bytes());
    let (running, fake) = serving(&temp).await;
    let mut client = local(&temp, &running).await;
    let flow_run = run_id(request(&mut client, "two-steps", "nf-5").await);
    let ended = client.wait_for_run(&flow_run).await;
    assert_eq!(ended["state"], "succeeded", "{ended:?}");
    assert_eq!(ended["admission"], Value::Null);
    assert_eq!(fake.started().len(), 2);
    running.stop().await;
}

/// A `touch_id` child of a flow without approval still asks: its step run waits for the person's
/// Touch ID, refused without the assertion, and is started disclaimed once confirmed.
#[tokio::test]
async fn a_touch_id_child_waits_for_touch_id_in_a_flow_without_approval() {
    let temp = Temp::new();
    drop(registered(&temp));
    temp.write_command("say", &printing(SAY, "say"));
    temp.write_command("echo", &touch_id(printing(ECHO, "echo")));
    two_steps(&temp);
    let (running, fake) = serving(&temp).await;
    let mut client = local(&temp, &running).await;
    let flow_run = run_id(request(&mut client, "two-steps", "nf-6").await);
    let waiting =
        crate::flows::helpers::step_run_in(&temp, &flow_run, "first", "awaiting_confirmation")
            .await;
    assert!(fake.started().is_empty());

    let mut app = Client::connect(&running.approval_socket()).await;
    assert!(app.hello().await.ok);
    let pending = crate::flows::helpers::pending(&mut app).await;
    let fingerprint = Value::from(
        pending
            .iter()
            .find(|run| run.run_id == waiting)
            .unwrap()
            .invocation_fingerprint
            .clone(),
    );
    let bare = app.confirm_with(&waiting, &fingerprint, Value::Null).await;
    assert_eq!(bare.error.unwrap().code, "presence_required");
    let issued = app
        .run_challenge(&waiting, &fingerprint)
        .await
        .result
        .unwrap();
    let confirmed = app
        .confirm_with(&waiting, &fingerprint, answering(&issued["challenge"]))
        .await;
    assert!(confirmed.ok, "{:?}", confirmed.error);
    let ended = client.wait_for_run(&flow_run).await;
    assert_eq!(ended["state"], "succeeded", "{ended:?}");
    assert_eq!(fake.started().len(), 2);
    running.stop().await;
}

/// A sub-flow of a flow without approval runs without approval too, its own children disclaimed;
/// a child two flows down that needs approval refuses the flow at its own boundary.
#[tokio::test]
async fn a_sub_flow_runs_without_approval_and_its_children_are_read_at_any_depth() {
    let temp = Temp::new();
    drop(asking(&temp));
    temp.write_command("say", &printing(SAY, "say"));
    temp.write_command("echo", &printing(ECHO, "echo"));
    let inner = format!(
        "steps:\n{}result: [inner]\n",
        step("inner", SAY, "{input: word}", "stop")
    );
    temp.write_command("sub", &flow(SUB, "sub", 60, &inner));
    let outer = format!(
        "steps:\n{}  - id: nested\n    flow: {{id: \"{SUB}\"}}\n    inputs: {{word: {{input: word}}}}\nresult: [nested]\n",
        step("first", ECHO, "hi", "stop"),
    );
    temp.write_command("flow", &flow(FLOW, "outer", 60, &outer));
    let (running, fake) = serving(&temp).await;
    let mut client = local(&temp, &running).await;
    assert_eq!(needs(&mut client, "outer").await, json!(false));
    let flow_run = run_id(request(&mut client, "outer", "nf-7").await);
    let ended = client.wait_for_run(&flow_run).await;
    assert_eq!(ended["state"], "succeeded", "{ended:?}");
    assert_eq!(fake.started().len(), 2, "the step and the sub-flow's step");
    running.stop().await;

    // The sub-flow's own child gains a secret: the outer flow is refused for it.
    temp.write_command("say", &with_secret(&printing(SAY, "say")));
    let (running, fake) = serving(&temp).await;
    let mut client = local(&temp, &running).await;
    assert_eq!(needs(&mut client, "outer").await, json!(false));
    let response = request(&mut client, "outer", "nf-8").await;
    assert_eq!(refused(&response), never_approved());
    assert!(fake.started().is_empty());
    running.stop().await;
}

/// What a flow's own file and its steps add makes it need approval, read from the files alone: a
/// `schedule` and `buttons` once the person asks for approval back. A high-risk child runs only
/// under its own approval, and a version the person declined, the flow's or a child's, never runs
/// without approval.
#[tokio::test]
async fn a_flow_that_adds_anything_or_was_declined_needs_approval() {
    let temp = Temp::new();
    drop(asking(&temp));
    temp.write_command("say", &printing(SAY, "say"));
    temp.write_command("echo", &printing(ECHO, "echo"));
    let base = String::from_utf8(two_steps(&temp)).unwrap();
    let adding = [
        (
            "a schedule",
            base.replace(
                "timeout_seconds: 60\n",
                "timeout_seconds: 60\nschedule:\n  - timing: {kind: weekly, days: [monday], times: [\"09:00\"], time_zone: Europe/Belgrade}\n",
            ),
        ),
        (
            "a button",
            base.replace("timeout_seconds: 60\n", "timeout_seconds: 60\nbuttons: [raycast]\n"),
        ),
    ];
    for (what, text) in adding {
        temp.write_command("flow", text.as_bytes());
        let (running, fake) = serving(&temp).await;
        let mut client = local(&temp, &running).await;
        assert_eq!(needs(&mut client, "two-steps").await, json!(true), "{what}");
        let response = request(&mut client, "two-steps", "nf-9").await;
        assert_eq!(refused(&response), never_approved(), "{what}");
        assert!(fake.started().is_empty(), "{what}");
        running.stop().await;
    }

    // A high-risk child always needs its own approval, which the flow never waits for: its step
    // says what happens with nobody there, as a high-risk child's step must, so it is read when
    // the flow reaches it, and refused.
    temp.write_command(
        "flow",
        base.replacen(
            "    on_failure: stop\n",
            "    on_failure: stop\n    person: skip\n",
            1,
        )
        .as_bytes(),
    );
    let destructive = String::from_utf8(printing(ECHO, "echo"))
        .unwrap()
        .replace("risk: low\n", "risk: destructive\n");
    temp.write_command("echo", destructive.as_bytes());
    let (running, fake) = serving(&temp).await;
    let mut client = local(&temp, &running).await;
    assert_eq!(needs(&mut client, "echo").await, json!(true));
    assert_eq!(needs(&mut client, "two-steps").await, json!(false));
    let flow_run = run_id(request(&mut client, "two-steps", "nf-d").await);
    let ended = client.wait_for_run(&flow_run).await;
    assert_ne!(ended["state"], "succeeded", "{ended:?}");
    assert!(fake.started().is_empty(), "a high-risk child");
    running.stop().await;
    temp.write_command("echo", &printing(ECHO, "echo"));

    // Declined: the flow's own version, then a child's.
    temp.write_command("flow", base.as_bytes());
    for declined in [FLOW.to_owned(), child_id(SAY)] {
        let (running, fake) = serving(&temp).await;
        let mut app = Client::connect(&running.approval_socket()).await;
        assert!(app.hello().await.ok);
        let rejected = app
            .call(
                "decision.reject",
                json!({"command_id": declined, "note": "Not this one."}),
                None,
            )
            .await;
        assert!(rejected.ok, "{:?}", rejected.error);
        let mut client = local(&temp, &running).await;
        assert_eq!(
            needs(&mut client, "two-steps").await,
            json!(declined == FLOW)
        );
        let response = request(&mut client, "two-steps", &format!("nf-{declined}")).await;
        assert_eq!(
            refused(&response),
            ("not_approved".to_owned(), json!("rejected"))
        );
        assert!(fake.started().is_empty());
        running.stop().await;
        // The agent's next version of what was declined.
        let (path, from, to) = if declined == FLOW {
            ("flow", "Runs its steps.", "Runs its steps again.")
        } else {
            ("say", "\"%s\"", "\"%s\\n\"")
        };
        let current = std::fs::read(temp.root.join(format!("{path}.md"))).unwrap();
        let next = String::from_utf8(current).unwrap().replace(from, to);
        temp.write_command(path, next.as_bytes());
    }
    let (running, fake) = serving(&temp).await;
    let mut client = local(&temp, &running).await;
    let flow_run = run_id(request(&mut client, "two-steps", "nf-10").await);
    let ended = client.wait_for_run(&flow_run).await;
    assert_eq!(ended["state"], "succeeded", "{ended:?}");
    assert_eq!(fake.started().len(), 2);
    assert_eq!(settled(&temp, &flow_run).len(), 2);
    running.stop().await;
}

/// A runtime that can't start a run disclaimed runs no flow without approval.
#[tokio::test]
async fn a_runtime_that_cant_start_a_run_disclaimed_runs_no_flow_without_approval() {
    let temp = Temp::new();
    drop(registered(&temp));
    temp.write_command("say", &printing(SAY, "say"));
    temp.write_command("echo", &printing(ECHO, "echo"));
    two_steps(&temp);
    let running = start(temp.config()).await.unwrap();
    let mut client = local(&temp, &running).await;
    assert_eq!(needs(&mut client, "two-steps").await, json!(true));
    let response = request(&mut client, "two-steps", "nf-11").await;
    assert_eq!(refused(&response), never_approved());
    running.stop().await;
}

/// `ARCHITECTURE.md` §10.2: no client reaches a human decision. Every approval-only operation is refused
/// to an authenticated client, whatever flow it names, the flow that needs approval stays refused
/// after them, and a flow's run without approval appends no policy record.
#[tokio::test]
async fn no_client_path_approves_a_flow_and_a_run_without_approval_records_no_decision() {
    let temp = Temp::new();
    drop(asking(&temp));
    temp.write_command("echo", &with_secret(&printing(ECHO, "echo")));
    temp.write_command("say", &printing(SAY, "say"));
    two_steps(&temp);
    let records = || -> i64 {
        db(&temp)
            .query_row("SELECT COUNT(*) FROM policy_records", [], |row| row.get(0))
            .unwrap()
    };
    let (running, fake) = serving(&temp).await;
    let mut client = local(&temp, &running).await;
    // Counted once the runtime has started and the client is authenticated, so what starting
    // records itself is left out.
    let before = records();
    for op in APPROVAL_ONLY {
        let response = client
            .call(op, json!({"command_id": FLOW, "run_id": null}), None)
            .await;
        assert_eq!(
            refused(&response).0,
            "approval_channel_required",
            "{op} reached the protocol endpoint"
        );
    }
    assert_eq!(needs(&mut client, "echo").await, json!(true));
    let response = request(&mut client, "two-steps", "nf-12").await;
    assert_eq!(refused(&response), never_approved());
    assert!(fake.started().is_empty());
    running.stop().await;
    assert_eq!(records(), before, "a refused client appends nothing");

    // Once the child uses nothing Overcoil adds, the flow runs without approval and still
    // appends no policy record: it rests on none.
    temp.write_command("echo", &printing(ECHO, "echo"));
    let (running, fake) = serving(&temp).await;
    let mut client = local(&temp, &running).await;
    let flow_run = run_id(request(&mut client, "two-steps", "nf-13").await);
    let ended = client.wait_for_run(&flow_run).await;
    assert_eq!(ended["state"], "succeeded", "{ended:?}");
    assert_eq!(fake.started().len(), 2);
    running.stop().await;
    assert_eq!(records(), before, "a run without approval appends nothing");
}

/// The words that would claim a run is contained, limited or proven safe (`ENGINEERING.md` §4,
/// honest claims; `ARCHITECTURE.md` §4.3).
const CONTAINMENT: [&str; 6] = ["contain", "sandbox", "isolat", "safe", "verified", "secure"];

/// Every string `value` holds, at any depth, members' names left out.
fn strings_in(value: &Value, found: &mut Vec<String>) {
    match value {
        Value::String(text) => found.push(text.clone()),
        Value::Array(items) => items.iter().for_each(|item| strings_in(item, found)),
        Value::Object(members) => members.values().for_each(|item| strings_in(item, found)),
        _ => {}
    }
}

/// `ARCHITECTURE.md` §10.2 and §4.3: nothing claims a run without approval is contained. What the runtime
/// reports about a flow without approval, its listing, its preview, its run, its steps and each
/// step run, says nothing that would call it contained, sandboxed, isolated, safe or verified.
#[tokio::test]
async fn nothing_reported_about_a_flow_without_approval_claims_it_is_contained() {
    let temp = Temp::new();
    drop(registered(&temp));
    temp.write_command("say", &printing(SAY, "say"));
    temp.write_command("echo", &printing(ECHO, "echo"));
    two_steps(&temp);
    let (running, _fake) = serving(&temp).await;
    let mut client = local(&temp, &running).await;

    let mut reported = Vec::new();
    for (op, params) in [
        ("command.list", json!({})),
        ("command.show", json!({"command": "two-steps"})),
        (
            "run.preview",
            json!({"command": "two-steps", "inputs": {"word": "hi"}}),
        ),
    ] {
        let response = client.call(op, params, None).await;
        reported.push(Value::Object(
            response
                .result
                .unwrap_or_else(|| panic!("{op}: {:?}", response.error)),
        ));
    }
    let flow_run = run_id(request(&mut client, "two-steps", "nf-14").await);
    let ended = client.wait_for_run(&flow_run).await;
    assert_eq!(ended["state"], "succeeded", "{ended:?}");
    assert_eq!(ended["admission"], Value::Null);
    reported.push(Value::Object(ended));
    let steps = client
        .call("run.steps", json!({"run_id": flow_run}), None)
        .await;
    reported.push(Value::Object(
        steps.result.unwrap_or_else(|| panic!("{:?}", steps.error)),
    ));
    for step_run in step_run_ids(&temp, &flow_run) {
        reported.push(Value::Object(client.wait_for_run(&step_run).await));
    }

    let mut found = Vec::new();
    reported
        .iter()
        .for_each(|value| strings_in(value, &mut found));
    assert!(!found.is_empty());
    for text in found {
        let lower = text.to_lowercase();
        assert!(
            CONTAINMENT.iter().all(|word| !lower.contains(word)),
            "{text:?} claims a run without approval is contained"
        );
    }
    running.stop().await;
}

/// Condition 8 for a flow (`spec/policy/flows.md`, a flow without approval): an agent host
/// without the person's grant is refused a flow that would run without approval, at the flow's
/// own boundary and before any step, while one holding it runs the flow and every step
/// without approval.
#[tokio::test]
async fn an_agent_host_runs_a_flow_without_approval_only_with_the_persons_grant() {
    let temp = Temp::new();
    let credential = {
        let mut store = registered(&temp);
        support::enroll_agent_host(&mut store, false)
    };
    temp.write_command("say", &printing(SAY, "say"));
    temp.write_command("echo", &printing(ECHO, "echo"));
    two_steps(&temp);
    let (running, fake) = serving(&temp).await;
    let mut agent = Client::connect(&running.protocol_socket()).await;
    assert!(agent.authenticate(&credential).await.ok);
    let answered = request(&mut agent, "two-steps", "agent-flow-1").await;
    assert_eq!(
        refused(&answered),
        ("not_approved".to_owned(), json!("client_not_allowed"))
    );
    assert!(fake.started().is_empty(), "no step started");
    let preview = agent
        .call(
            "run.preview",
            json!({"command": "two-steps", "inputs": {"word": "hi"}}),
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
    assert_eq!(
        admission["details"]["reason"], "client_not_allowed",
        "{admission}"
    );
    running.stop().await;

    // The same connection, once the person allowed it.
    {
        let mut store = temp.open_store();
        store
            .append(
                overcoil_store::policy::Payload::CapabilityGrant(
                    overcoil_store::policy::CapabilityGrant {
                        capability: overcoil_protocol::ops::Capability::RunsWithoutApproval,
                        principal_id: support::AGENT_HOST.to_owned(),
                    },
                ),
                support::NOW_MS,
            )
            .unwrap();
    }
    let (running, fake) = serving(&temp).await;
    let mut agent = Client::connect(&running.protocol_socket()).await;
    assert!(agent.authenticate(&credential).await.ok);
    let flow_run = run_id(request(&mut agent, "two-steps", "agent-flow-2").await);
    let ended = agent.wait_for_run(&flow_run).await;
    assert_eq!(ended["state"], "succeeded", "{ended:?}");
    assert_eq!(ended["admission"], Value::Null);
    assert_eq!(fake.started().len(), 2, "each child disclaimed");
    running.stop().await;
}

/// `spec/policy/flows.md`, a flow without approval: a step whose child is high-risk runs only
/// under the child's own approval, never the flow's, and its record says so, while the low-risk
/// step beside it, which uses a saved secret, runs without approval.
#[tokio::test]
async fn a_high_risk_step_runs_under_its_own_approval_in_a_flow_that_has_none() {
    let temp = Temp::new();
    let mut store = registered(&temp);
    let high = String::from_utf8(printing(ECHO, "echo"))
        .unwrap()
        .replace("risk: low\n", "risk: high\nrun: automatic\n");
    temp.write_command("echo", high.as_bytes());
    temp.write_command("say", &printing(SAY, "say"));
    let asking = String::from_utf8(two_steps(&temp)).unwrap().replacen(
        "    on_failure: stop\n",
        "    on_failure: stop\n    person: skip\n",
        1,
    );
    temp.write_command("flow", asking.as_bytes());
    temp.admit(
        &mut store,
        "echo.md",
        high.as_bytes(),
        Policy::AllowScoped,
        Some(Scope::AnyValid),
    );
    drop(store);
    let (running, fake) = serving(&temp).await;
    let mut client = local(&temp, &running).await;
    assert_eq!(needs(&mut client, "echo").await, json!(true));
    assert_eq!(needs(&mut client, "two-steps").await, json!(false));
    let flow_run = run_id(request(&mut client, "two-steps", "nf-h").await);
    let ended = client.wait_for_run(&flow_run).await;
    assert_eq!(ended["state"], "succeeded", "{ended:?}");
    assert_eq!(ended["admission"], Value::Null);
    assert_eq!(ended["access"], Value::Null, "a flow has no process");
    let steps = step_run_ids(&temp, &flow_run);
    let first = client.wait_for_run(&steps[0]).await;
    let second = client.wait_for_run(&steps[1]).await;
    assert_ne!(first["admission"], Value::Null, "{first:?}");
    assert_eq!(first["access"]["full_disk_access"], json!(true));
    assert_eq!(second["admission"], Value::Null, "{second:?}");
    assert_eq!(second["access"]["full_disk_access"], json!(false));
    assert_eq!(fake.started().len(), 1, "only the low-risk step");
    running.stop().await;
}

/// A flow without approval makes an offer of its child, which holds no generation: it stays open
/// while the child's file has the revision the flow captured, whatever its signature lines, and
/// while that file is missing, and closes once it has another (`spec/policy/flows.md`, offers).
#[tokio::test]
async fn an_offer_of_a_flow_without_approval_ends_when_its_child_changes() {
    let temp = Temp::new();
    drop(registered(&temp));
    let say = printing(SAY, "say");
    temp.write_command("say", &say);
    temp.write_command("echo", &printing(ECHO, "echo"));
    let offering = String::from_utf8(two_steps(&temp)).unwrap();
    let last = offering.rfind("    on_failure: stop\n").unwrap();
    let offering = format!(
        "{}    on_failure: stop\n    person: offer\n{}",
        &offering[..last],
        &offering[last + "    on_failure: stop\n".len()..]
    );
    temp.write_command("flow", offering.as_bytes());
    let (running, _fake) = serving(&temp).await;
    let mut client = local(&temp, &running).await;
    assert_eq!(needs(&mut client, "two-steps").await, json!(false));
    let flow_run = run_id(request(&mut client, "two-steps", "nf-o").await);
    client.wait_for_run(&flow_run).await;
    let offers = || {
        db(&temp)
            .query_row("SELECT state FROM offers", [], |row| {
                row.get::<_, String>(0)
            })
            .unwrap()
    };
    let listed = client.call("offer.list", json!({}), None).await;
    assert!(listed.ok, "{:?}", listed.error);
    assert_eq!(offers(), "open");
    running.stop().await;
    let held = temp.open_store().open_offers().unwrap();
    assert_eq!(held[0].generation, None, "it pins no generation");

    // A signature line changes nothing the offer rests on.
    let signed = String::from_utf8(say.clone()).unwrap().replacen(
        "---\n",
        "---\n# overcoil-signature none\n",
        1,
    );
    for (text, state) in [
        (Some(signed.clone()), "open"),
        (None, "open"),
        (Some(signed.replace("\"%s\"", "\"%s\\n\"")), "child_changed"),
    ] {
        match text {
            Some(text) => {
                temp.write_command("say", text.as_bytes());
            }
            None => std::fs::remove_file(temp.root.join("say.md")).unwrap(),
        }
        let (running, _fake) = serving(&temp).await;
        let mut client = local(&temp, &running).await;
        assert!(client.call("offer.list", json!({}), None).await.ok);
        assert_eq!(offers(), state);
        running.stop().await;
    }
}
