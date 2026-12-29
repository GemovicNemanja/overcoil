//! A flow's scopes, with a real runtime (`spec/format/flows.md`, scopes and services;
//! `spec/results/flows.md`, services and leases; `spec/environment/baseline.md`, stopping a
//! run): a scope takes its leases, starts its services, runs its inner steps once every service
//! reported ready, binding their readiness values and its leases, and stops its services once its
//! inner steps settled; a service that never becomes ready keeps its scope's inner steps from
//! starting; and a service's run ends in the state the first stop or its exit gives it. The
//! flows and children are approved by writing their admissions, as the app's approval would,
//! and the flows are requested in process, as only a debug build can.

#![cfg(debug_assertions)]

use crate::support;

use std::sync::Arc;
use std::sync::atomic::{AtomicI64, Ordering};
use std::time::Duration;

use serde_json::{Map, Value, json};

use overcoil_format::{Document, Risk, parse_document};
use overcoil_runtime::serve::{Running, start};
use overcoil_store::invocation::{BoundInputs, MixedKind, MixedScope, Scope};
use overcoil_store::open::Store;
use overcoil_store::policy::{
    Admission, ChildPin, FlowAdmission, Payload, Policy, Revocation, RevocationSubject, StepGrant,
    UnattendedVerdict,
};
use support::{
    BOUND, Client, FakeClock, FakeVerifier, NOW_MS, OUTLASTING_SECONDS, Temp, outlasting,
    rows_as_reported,
};

const FLOW: &str = "ac6d5b7f-2a8e-4d4f-b1b2-6e7f8091a2e1";
/// The sub-flow a test's flow runs as its `flow` step, when the test nests its scope in one.
const SUB: &str = "ac6d5b7f-2a8e-4d4f-b1b2-6e7f8091a2e2";

#[cfg(test)]
pub(crate) mod helpers {
    use super::*;

    /// A child's command ID from its suffix.
    pub fn child_id(suffix: &str) -> String {
        format!("4b3a2c1d-0e9f-4a8b-9c7d-6e5f4a3b{suffix}")
    }

    /// A flow's ID from its suffix.
    pub fn flow_id(suffix: &str) -> String {
        format!("ac6d5b7f-2a8e-4d4f-b1b2-6e7f8091{suffix}")
    }

    /// The file beside the support directory a test's children wait on.
    pub fn file(temp: &Temp, name: &str) -> std::path::PathBuf {
        temp.support.parent().unwrap().join(name)
    }

    /// Lets every child waiting on `name` go on.
    pub fn release(temp: &Temp, name: &str) {
        std::fs::write(file(temp, name), b"").unwrap();
    }

    /// The shell lines that wait until the test releases `name`.
    pub fn wait_for(temp: &Temp, name: &str) -> String {
        format!(
            "while [ ! -e '{}' ]; do /bin/sleep 0.01; done; ",
            file(temp, name).display()
        )
    }

    /// A version 2 command of the kind `members` makes it, declaring the parameters and the
    /// other members given as YAML, and running `script` under `/bin/sh`.
    pub fn command(suffix: &str, name: &str, members: &str, script: &str) -> Vec<u8> {
        format!(
            "---\novercoil: 2\nid: \"{}\"\nname: {name}\ntitle: A child\nrisk: low\ncwd: /tmp\n\
             {members}---\n\n# A child\n\nRuns one process.\n\n## Run\n\n```argv\n{}\n```\n",
            child_id(suffix),
            serde_json::to_string(&json!(["/bin/sh", "-c", script])).unwrap(),
        )
        .into_bytes()
    }

    /// The longest readiness timeout a service may declare, a bound no test reaches.
    pub const READY_OUTLASTING_SECONDS: u32 = 1800;

    /// The timeouts of a service when neither is the test's subject. Both count real time from
    /// its spawn, and the service runs while the test makes its moves, until its scope stops it
    /// or, before it reports ready, until the test releases it, so each is a bound no test
    /// reaches. Its script serves with `exec /bin/sleep 3600` for the same reason.
    pub const SERVING: (u32, u32) = (OUTLASTING_SECONDS, READY_OUTLASTING_SECONDS);

    /// A service reporting a port within 5181 to 5190, running `script`, with the parameters
    /// given as YAML list items, its `timeout_seconds` and its `ready_timeout_seconds`.
    pub fn service(
        suffix: &str,
        name: &str,
        params: &str,
        timeouts: (u32, u32),
        script: &str,
    ) -> Vec<u8> {
        let params = if params.is_empty() {
            String::new()
        } else {
            format!("params:\n{params}")
        };
        command(
            suffix,
            name,
            &format!(
                "lifetime: service\ntimeout_seconds: {}\nready_timeout_seconds: {}\n{params}\
                 ready:\n  type: object\n  required: [port]\n  properties:\n    port: \
                 {{type: integer, minimum: 5181, maximum: 5190}}\n",
                timeouts.0, timeouts.1
            ),
            script,
        )
    }

    /// A work command declaring the integer parameters named, each optional, running `script`
    /// within [`OUTLASTING_SECONDS`], since most of them wait for the test to release them.
    pub fn work(suffix: &str, name: &str, integers: &[&str], script: &str) -> Vec<u8> {
        let params: String = integers
            .iter()
            .map(|param| format!("  - name: {param}\n    type: integer\n    default: 0\n"))
            .collect();
        let params = if params.is_empty() {
            String::new()
        } else {
            format!("params:\n{params}")
        };
        command(
            suffix,
            name,
            &format!("timeout_seconds: {OUTLASTING_SECONDS}\n{params}"),
            script,
        )
    }

    /// A flow with the ID `id`, its deadline, its parameters as YAML list items and its block.
    pub fn flow(id: &str, name: &str, timeout_seconds: u32, params: &str, block: &str) -> Vec<u8> {
        let params = if params.is_empty() {
            String::new()
        } else {
            format!("params:\n{params}")
        };
        format!(
            "---\novercoil: 2\nid: \"{id}\"\nname: {name}\ntitle: A flow\nrisk: low\n\
             timeout_seconds: {timeout_seconds}\n{params}---\n\n# A flow\n\nRuns its steps.\n\n\
             ## Run\n\n```flow\n{block}```\n"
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

    /// Writes a command file and admits it as the app would, under `allow_scoped` with
    /// `any_valid` and, for a flow, its pins and step grants, answering its pin.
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

    /// A step's or service's `allow_scoped` grant covering any valid value of each parameter
    /// named.
    pub fn grant(step: &str, suffix: &str, any_valid: &[&str]) -> StepGrant {
        StepGrant {
            command_id: child_id(suffix),
            policy: Policy::AllowScoped,
            scope: Some(MixedScope {
                any_valid: any_valid.iter().map(|name| (*name).to_owned()).collect(),
                exact: BoundInputs::new(),
                kind: MixedKind::Mixed,
            }),
            step: step.to_owned(),
            target: None,
        }
    }

    /// A `flow` step's `allow_scoped` grant over the sub-flow `id`, which binds nothing.
    pub fn flow_grant(step: &str, id: &str) -> StepGrant {
        StepGrant {
            command_id: id.to_owned(),
            ..grant(step, "0000", &[])
        }
    }

    pub fn db(temp: &Temp) -> rusqlite::Connection {
        temp.db()
    }

    /// Polls `read` until it gives a value, within a bound no passing test reaches.
    pub async fn once<T>(what: &str, read: impl Fn() -> Option<T>) -> T {
        tokio::time::timeout(BOUND, async {
            loop {
                if let Some(found) = read() {
                    return found;
                }
                tokio::time::sleep(Duration::from_millis(25)).await;
            }
        })
        .await
        .unwrap_or_else(|_| panic!("{what} never happened"))
    }

    /// Waits until `run_id` is recorded as running. The store records it once the process has
    /// been spawned, which can be after the process has already written a file, so a file a held
    /// run wrote doesn't say its record has changed yet.
    pub async fn running_recorded(temp: &Temp, run_id: &str) {
        once(&format!("{run_id} recorded as running"), || {
            Some(()).filter(|()| run_of(temp, run_id).0 == "running")
        })
        .await;
    }

    /// The run ID of the flow's latest step run of `step` once there is one in `state`.
    pub async fn step_run_in(temp: &Temp, flow_run_id: &str, step: &str, state: &str) -> String {
        once(&format!("a run of {step} in {state}"), || {
            db(temp)
                .query_row(
                    "SELECT s.run_id FROM flow_step_runs s JOIN runs r ON r.run_id = s.run_id
                     WHERE s.flow_run_id = ?1 AND s.step = ?2 AND r.state = ?3
                     ORDER BY r.rowid DESC LIMIT 1",
                    [flow_run_id, step, state],
                    |row| row.get(0),
                )
                .ok()
        })
        .await
    }

    /// The readiness value the step run `run_id` reported, once it did.
    pub async fn ready_of(temp: &Temp, run_id: &str) -> Value {
        let text: String = once(&format!("{run_id} reporting ready"), || {
            db(temp)
                .query_row(
                    "SELECT ready_json FROM flow_step_runs WHERE run_id = ?1
                       AND ready_at IS NOT NULL",
                    [run_id],
                    |row| row.get(0),
                )
                .ok()
        })
        .await;
        serde_json::from_str(&text).unwrap()
    }

    /// A step run's parentage: when it reported ready, its readiness value and what stopped it.
    pub fn parentage(temp: &Temp, run_id: &str) -> (Option<i64>, Option<String>, Option<String>) {
        db(temp)
            .query_row(
                "SELECT ready_at, ready_json, stopped_by FROM flow_step_runs WHERE run_id = ?1",
                [run_id],
                |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
            )
            .unwrap()
    }

    /// A run's state, when it was requested, and the inputs it bound.
    pub fn run_of(temp: &Temp, run_id: &str) -> (String, i64, Value) {
        let (state, requested_at, inputs): (String, i64, String) = db(temp)
            .query_row(
                "SELECT state, requested_at, inputs_json FROM runs WHERE run_id = ?1",
                [run_id],
                |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
            )
            .unwrap();
        (state, requested_at, serde_json::from_str(&inputs).unwrap())
    }

    /// A run's end, on the runtime's clock.
    pub fn ended_at(temp: &Temp, run_id: &str) -> i64 {
        db(temp)
            .query_row(
                "SELECT ended_at FROM runs WHERE run_id = ?1",
                [run_id],
                |row| row.get(0),
            )
            .unwrap()
    }

    /// The diagnostics a run's result recorded, as their JSON text.
    pub fn diagnostics(temp: &Temp, run_id: &str) -> Value {
        let text: Option<String> = db(temp)
            .query_row(
                "SELECT diagnostics_json FROM run_results WHERE run_id = ?1",
                [run_id],
                |row| row.get(0),
            )
            .ok();
        text.map_or(Value::Null, |text| serde_json::from_str(&text).unwrap())
    }

    /// The settlement and reason of the instance of `step`.
    pub fn settled_as(temp: &Temp, flow_run_id: &str, step: &str) -> (String, Option<String>) {
        db(temp)
            .query_row(
                "SELECT settled, reason FROM flow_steps
                 WHERE flow_run_id = ?1 AND step = ?2 AND items_json = '[]'",
                [flow_run_id, step],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .unwrap_or_else(|_| panic!("no instance of {step}"))
    }

    /// The leases each flow's live items hold, by name and integer.
    pub fn leases(temp: &Temp) -> Vec<(String, String, i64)> {
        let db = db(temp);
        let mut statement = db
            .prepare("SELECT flow_run_id, name, value FROM flow_leases ORDER BY name, value")
            .unwrap();
        statement
            .query_map([], |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)))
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

    pub async fn local(temp: &Temp, running: &Running) -> Client {
        let mut client = Client::connect(&running.protocol_socket()).await;
        assert!(client.authenticate(&temp.credential()).await.ok);
        client
    }

    /// Requests the flow `id` with `inputs` as the built-in principal, answering its run's ID
    /// once the request queued it.
    pub async fn request(temp: &Temp, running: &Running, id: &str, inputs: &Value) -> String {
        let empty = Map::new();
        let (run_id, state) = running
            .request_flow(
                &temp.credential().principal_id,
                id,
                inputs.as_object().unwrap_or(&empty),
                &format!("request-{id}"),
            )
            .await
            .unwrap();
        let rejection: Option<String> = db(temp)
            .query_row(
                "SELECT rejection_json FROM runs WHERE run_id = ?1",
                [&run_id],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(state, "queued", "{id}: {rejection:?}");
        run_id
    }
}

use helpers::*;

#[cfg(test)]
mod drivers {
    use super::*;

    /// The run ID of the flow's step run of `step`, once it has one, whatever its state.
    pub async fn step_run_of(temp: &Temp, flow_run_id: &str, step: &str) -> String {
        once(&format!("a run of {step}"), || {
            db(temp)
                .query_row(
                    "SELECT run_id FROM flow_step_runs WHERE flow_run_id = ?1 AND step = ?2
                     ORDER BY rowid DESC LIMIT 1",
                    [flow_run_id, step],
                    |row| row.get(0),
                )
                .ok()
        })
        .await
    }

    /// A run's state once it ended.
    pub async fn ended_state(temp: &Temp, run_id: &str) -> String {
        once(&format!("the end of {run_id}"), || {
            db(temp)
                .query_row(
                    "SELECT state FROM runs WHERE run_id = ?1
                       AND state NOT IN ('requested', 'awaiting_confirmation', 'queued', 'starting',
                                         'running')",
                    [run_id],
                    |row| row.get::<_, String>(0),
                )
                .ok()
        })
        .await
    }

    /// Where [`drive_stop`] runs its scope, and whose cancellation or deadline its
    /// `cancellation` and `deadline` cases begin.
    #[derive(Debug, Clone, Copy, PartialEq, Eq)]
    pub enum Nesting {
        /// In the flow requested, whose cancellation or deadline it is.
        Alone,
        /// In a sub-flow, its parent's cancellation, or its parent's deadline due first.
        ParentsStop,
        /// In a sub-flow, its own run's cancellation, or its own deadline due first.
        OwnStop,
    }

    /// How one [`drive_stop`] case ended: the service's run state, whether it had reported
    /// ready, and what its step run records stopped it.
    #[derive(Debug)]
    pub struct Stopped {
        pub state: String,
        pub reported_ready: bool,
        pub stopped_by: Option<String>,
    }

    /// The shell lines that put a check's content at the readiness path: the bytes, or, for null,
    /// nothing there.
    pub fn write_check(check: &Value) -> String {
        match check.as_str() {
            Some(bytes) => format!("printf '%s' '{bytes}' > \"$OC_READY\"; "),
            None => "rm -f \"$OC_READY\"; ".to_owned(),
        }
    }

    /// The shell lines a service runs to report it is ready on port 5181.
    pub const REPORT_READY: &str = "printf '{\"port\":5181}' > \"$OC_READY\"; ";

    /// Drives one `spec/environment/fixtures/stops.json` case: a scope whose service `server` is
    /// stopped, or exits, first as the case says, before or after it reported ready, and the state
    /// its run ends in. Its scope's inner step waits for the file `inner`, which the test writes
    /// once the service is ready when the scope's end stops it, and otherwise once its run ended; a
    /// scope's end before readiness comes from a second service, `gone`, which exits without
    /// reporting ready once `server` runs. Under a parent, the scope is the one step of the
    /// sub-flow [`SUB`], which the flow requested runs as its one `flow` step: the cancellation
    /// and the deadline are the ones [`Nesting`] names. The flows' clock is a [`FakeClock`] the
    /// test moves past the deadline once the service reported ready, so how long the service takes
    /// to report it never decides which stop began first.
    pub async fn drive_stop(case: &str, input: &Value, nesting: Nesting) -> Stopped {
        let first = input["first"].as_str().unwrap();
        let ready = input["ready"] == true;
        let temp = Temp::new();
        let mut store = temp.open_store();
        temp.register_root(&mut store);
        let report = if ready { REPORT_READY } else { "" };
        let (timeouts, script) = match first {
            "scope_end" | "cancellation" | "deadline" => {
                (SERVING, format!("{report}exec /bin/sleep 3600"))
            }
            "readiness_timeout" => ((OUTLASTING_SECONDS, 1), "exec /bin/sleep 3600".to_owned()),
            "timeout" => (
                (1, READY_OUTLASTING_SECONDS),
                format!("{report}exec /bin/sleep 3600"),
            ),
            "exit" => (
                SERVING,
                format!(
                    "{report}{}exit {}",
                    wait_for(&temp, "exit"),
                    input["exit_code"].as_u64().unwrap()
                ),
            ),
            other => panic!("{case}: no stop {other}"),
        };
        let server = service("0521", "server", "", timeouts, &script);
        let inner = work(
            "0522",
            "inner",
            &[],
            &format!("{}exit 0", wait_for(&temp, "inner")),
        );
        let mut pins = vec![
            approve(&temp, &mut store, "server", &server, None),
            approve(&temp, &mut store, "inner", &inner, None),
        ];
        let mut grants = vec![grant("server", "0521", &[]), grant("inner", "0522", &[])];
        let mut services = format!(
            "      - id: server\n        command: {{id: \"{}\"}}\n",
            child_id("0521")
        );
        let before_ready_end = first == "scope_end" && !ready;
        if before_ready_end {
            let gone = service(
                "0523",
                "gone",
                "",
                SERVING,
                &format!("{}exit 0", wait_for(&temp, "gone")),
            );
            pins.push(approve(&temp, &mut store, "gone", &gone, None));
            grants.push(grant("gone", "0523", &[]));
            services.push_str(&format!(
                "      - id: gone\n        command: {{id: \"{}\"}}\n",
                child_id("0523")
            ));
        }
        let block = format!(
            "steps:\n  - id: site\n    services:\n{services}    steps:\n      - id: inner\n        \
             command: {{id: \"{}\"}}\n",
            child_id("0522"),
        );
        let deadline = |of: Nesting| {
            if first == "deadline" && of == nesting {
                DEADLINE_SECONDS
            } else {
                OUTLASTING_SECONDS
            }
        };
        let nested = nesting != Nesting::Alone;
        if nested {
            let sub = approve(
                &temp,
                &mut store,
                "sub",
                &flow(SUB, "scoped", deadline(Nesting::OwnStop), "", &block),
                Some((pins, grants)),
            );
            approve(
                &temp,
                &mut store,
                "flow",
                &flow(
                    FLOW,
                    "stops",
                    deadline(Nesting::ParentsStop),
                    "",
                    &format!("steps:\n  - id: nested\n    flow: {{id: \"{SUB}\"}}\n"),
                ),
                Some((vec![sub], vec![flow_grant("nested", SUB)])),
            );
        } else {
            approve(
                &temp,
                &mut store,
                "flow",
                &flow(FLOW, "stops", deadline(Nesting::Alone), "", &block),
                Some((pins, grants)),
            );
        }
        drop(store);

        let clock = Arc::new(FakeClock(AtomicI64::new(NOW_MS)));
        let running = start(temp.config_with(FakeVerifier::accepting(), clock.clone()))
            .await
            .unwrap();
        let mut client = local(&temp, &running).await;
        let flow_run = request(&temp, &running, FLOW, &json!({})).await;
        let scope_run = if nested {
            step_run_of(&temp, &flow_run, "nested").await
        } else {
            flow_run.clone()
        };
        let server_run = step_run_of(&temp, &scope_run, "server").await;
        if ready {
            ready_of(&temp, &server_run).await;
        }
        match first {
            "cancellation" => {
                let cancelled = if nesting == Nesting::OwnStop {
                    &scope_run
                } else {
                    &flow_run
                };
                let cancelled = client
                    .call("run.cancel", json!({"run_id": cancelled}), None)
                    .await;
                assert!(cancelled.ok, "{case}: {:?}", cancelled.error);
            }
            "deadline" => {
                clock
                    .0
                    .fetch_add(i64::from(DEADLINE_SECONDS + 1) * 1_000, Ordering::SeqCst);
            }
            "exit" => release(&temp, "exit"),
            _ if before_ready_end => {
                step_run_in(&temp, &scope_run, "server", "running").await;
                release(&temp, "gone");
            }
            "scope_end" => release(&temp, "inner"),
            _ => {}
        }
        let state = ended_state(&temp, &server_run).await;
        release(&temp, "inner");
        client.wait_for_run(&flow_run).await;
        // The sub-flow's run ended before its parent's, with what its scope held.
        assert!(
            !matches!(run_of(&temp, &scope_run).0.as_str(), "running" | "queued"),
            "{case}"
        );
        // The scope ran, as its service did, whichever stop came first, its flow's deadline or
        // its parent's included.
        assert_eq!(
            settled_as(&temp, &scope_run, "site"),
            ("ran".to_owned(), None),
            "{case}"
        );
        let (ready_at, _, stopped_by) = parentage(&temp, &server_run);
        running.stop().await;
        Stopped {
            state,
            reported_ready: ready_at.is_some(),
            stopped_by,
        }
    }

    /// The deadline, in seconds, of the flow whose deadline a `deadline` case passes.
    const DEADLINE_SECONDS: u32 = 3;

    /// Approves a child `use` runs, under the ID suffix `suffix`: it binds the integers `port`,
    /// `slot` and `lock`, the lease names the cases use, and waits for the file its `hold` names. Runs of one child outside a flow wait for
    /// each other, so the flows that hold leases while another flow takes them run a child of their
    /// own.
    pub fn approve_use(temp: &Temp, store: &mut Store, suffix: &str) -> ChildPin {
        let child = outlasting(command(
            suffix,
            &format!("use-{suffix}"),
            "timeout_seconds: 30\nparams:\n  - name: port\n    type: integer\n    default: 0\n  - \
             name: slot\n    type: integer\n    default: 0\n  - name: lock\n    type: integer\n    \
             default: 0\n  - name: hold\n    type: text\n",
            "while [ ! -e \"$OC_HOLD\" ]; do /bin/sleep 0.01; done; exit 0",
        ));
        approve(temp, store, &format!("use-{suffix}"), &child, None)
    }

    /// Approves a flow `id` whose one scope leases each `(name, low, high)` of `leases` and whose
    /// inner step `use` runs the child pinned as `pin`, binding each lease to a parameter of its name and
    /// waiting for the file `hold`.
    pub fn lease_flow(
        temp: &Temp,
        store: &mut Store,
        pin: &ChildPin,
        id: &str,
        leases: &[(&str, u64, u64)],
        hold: &str,
    ) {
        let declared: Vec<String> = leases
            .iter()
            .map(|(name, low, high)| format!("{name}: {{range: [{low}, {high}]}}"))
            .collect();
        let mut bound: Vec<String> = leases
            .iter()
            .map(|(name, _, _)| format!("{name}: {{lease: {name}}}"))
            .collect();
        bound.push(format!("hold: '{}'", file(temp, hold).display()));
        let block = format!(
            "steps:\n  - id: site\n    leases: {{{}}}\n    steps:\n      - id: use\n        command: \
             {{id: \"{}\"}}\n        inputs: {{{}}}\n",
            declared.join(", "),
            pin.command_id,
            bound.join(", "),
        );
        let suffix = &id[id.len() - 4..];
        approve(
            temp,
            store,
            &format!("flow-{suffix}"),
            &flow(
                id,
                &format!("leasing-{suffix}"),
                OUTLASTING_SECONDS,
                "",
                &block,
            ),
            Some((
                vec![pin.clone()],
                vec![StepGrant {
                    command_id: pin.command_id.clone(),
                    ..grant("use", "0000", &["port", "slot", "lock", "hold"])
                }],
            )),
        );
    }

    /// Whether the scope of the flow's run `flow_run_id` waits for its leases.
    pub fn waits_for_leases(temp: &Temp, flow_run_id: &str) -> bool {
        db(temp)
            .query_row(
                "SELECT lease_wait_at IS NOT NULL FROM flow_steps
                 WHERE flow_run_id = ?1 AND step = 'site' AND items_json = '[]'",
                [flow_run_id],
                |row| row.get(0),
            )
            .unwrap_or(false)
    }

    /// The integers the flow's run `flow_run_id` holds, by name.
    pub fn held_by(temp: &Temp, flow_run_id: &str) -> Map<String, Value> {
        leases(temp)
            .into_iter()
            .filter(|(run, _, _)| run == flow_run_id)
            .map(|(_, name, value)| (name, Value::from(value)))
            .collect()
    }

    /// What a flow's rows wait on, read with `run.steps`, until `until` holds of them.
    pub async fn rows_once(
        client: &mut Client,
        run_id: &str,
        until: impl Fn(&[overcoil_protocol::ops::StepRow]) -> bool,
    ) -> Vec<overcoil_protocol::ops::StepRow> {
        tokio::time::timeout(BOUND, async {
            loop {
                let listed = client
                    .call("run.steps", json!({"run_id": run_id}), None)
                    .await;
                assert!(listed.ok, "{:?}", listed.error);
                let rows = overcoil_fixtures::round_trip::<overcoil_protocol::ops::RunStepsResult>(
                    &Value::Object(listed.result.unwrap()),
                )
                .unwrap()
                .items;
                if until(&rows) {
                    return rows;
                }
                tokio::time::sleep(Duration::from_millis(25)).await;
            }
        })
        .await
        .unwrap_or_else(|_| panic!("the rows of {run_id} never reached what the test waits for"))
    }

    /// What the row of `step` waits on, with the runs it names.
    pub fn waiting(
        rows: &[overcoil_protocol::ops::StepRow],
        step: &str,
    ) -> Option<(overcoil_protocol::ops::WaitingOn, Vec<String>)> {
        rows.iter()
            .find(|row| row.step == step)
            .and_then(|row| row.waiting.as_ref())
            .map(|waiting| (waiting.on, waiting.run_ids.clone()))
    }
}

use drivers::*;

/// A scope takes its lease, starts its service with it, and runs its inner step once the
/// service reported ready, binding the readiness value; once the inner step settled, the
/// service is stopped as its scope's end and ends `succeeded`, the scope settles `ran` and its
/// lease is released, and a step after the scope reads the inner step's outputs. The service ran
/// with its readiness file at `OC_READY`, which only it receives.
#[tokio::test]
async fn a_scope_runs_its_steps_once_its_service_is_ready_and_then_stops_it() {
    let temp = Temp::new();
    let mut store = temp.open_store();
    temp.register_root(&mut store);
    let server = service(
        "0501",
        "server",
        "  - name: port\n    type: integer\n",
        SERVING,
        "printf '{\"port\":%s}' \"$OC_PORT\" > \"$OC_READY.tmp\"; mv \"$OC_READY.tmp\" \"$OC_READY\"; exec /bin/sleep 3600",
    );
    let check = command(
        "0502",
        "check",
        "timeout_seconds: 30\nparams:\n  - name: port\n    type: integer\noutputs:\n  type: object\n  \
         required: [seen]\n  properties:\n    seen: {type: integer}\n",
        "printf '{\"overcoil_result\":3,\"status\":\"complete\",\"summary\":\"seen\",\"outputs\":{\"seen\":%s}}' \
         \"$OC_PORT\" > \"$OC_RESULT\"; [ -z \"${OC_READY:-}\" ]",
    );
    let after = work("0503", "after", &["seen"], "exit 0");
    let pins = vec![
        approve(&temp, &mut store, "server", &server, None),
        approve(&temp, &mut store, "check", &check, None),
        approve(&temp, &mut store, "after", &after, None),
    ];
    let block = format!(
        "steps:\n  - id: site\n    leases: {{port: {{range: [5181, 5190]}}}}\n    services:\n      \
         - id: server\n        command: {{id: \"{}\"}}\n        inputs: {{port: {{lease: port}}}}\n    \
         steps:\n      - id: check\n        command: {{id: \"{}\"}}\n        inputs: {{port: \
         {{service: server, ready: /port}}}}\n  - id: after\n    command: {{id: \"{}\"}}\n    \
         inputs: {{seen: {{from: check, output: /seen}}}}\n",
        child_id("0501"),
        child_id("0502"),
        child_id("0503"),
    );
    approve(
        &temp,
        &mut store,
        "flow",
        &flow(FLOW, "scoped", OUTLASTING_SECONDS, "", &block),
        Some((
            pins,
            vec![
                grant("server", "0501", &["port"]),
                grant("check", "0502", &["port"]),
                grant("after", "0503", &["seen"]),
            ],
        )),
    );
    drop(store);

    let running = start(temp.config()).await.unwrap();
    let mut client = local(&temp, &running).await;
    let flow_run = request(&temp, &running, FLOW, &json!({})).await;
    let ended = client.wait_for_run(&flow_run).await;
    assert_eq!(ended["state"], "succeeded", "{ended:?}");

    let server_run = step_run_in(&temp, &flow_run, "server", "succeeded").await;
    let check_run = step_run_in(&temp, &flow_run, "check", "succeeded").await;
    let after_run = step_run_in(&temp, &flow_run, "after", "succeeded").await;
    let (ready_at, ready_json, stopped_by) = parentage(&temp, &server_run);
    assert_eq!(
        serde_json::from_str::<Value>(&ready_json.unwrap()).unwrap(),
        json!({"port": 5181}),
        "the service reported the lowest port of its lease's range"
    );
    assert_eq!(stopped_by.as_deref(), Some("scope_end"));
    let (_, server_requested, server_inputs) = run_of(&temp, &server_run);
    assert_eq!(server_inputs, json!({"port": 5181}));
    let (_, check_requested, check_inputs) = run_of(&temp, &check_run);
    assert_eq!(check_inputs, json!({"port": 5181}));
    assert!(
        server_requested <= check_requested && ready_at.unwrap() <= check_requested,
        "no inner step begins before its scope's service reported ready"
    );
    assert_eq!(run_of(&temp, &after_run).2, json!({"seen": 5181}));
    for step in ["site", "server", "check", "after"] {
        assert_eq!(
            settled_as(&temp, &flow_run, step),
            ("ran".to_owned(), None),
            "{step}"
        );
    }
    let result = flow_result(&temp, &flow_run);
    assert_eq!(result["steps"]["site"]["failed"], false);
    assert_eq!(result["steps"]["site"]["run_state"], Value::Null);
    assert_eq!(result["steps"]["server"]["run_state"], "succeeded");
    assert!(leases(&temp).is_empty(), "the scope released its lease");
    running.stop().await;
}

/// An inner step of a scope that fans out runs one item per element, each binding its scope's
/// readiness value beside its item, and a later inner step collects what the items reported;
/// the scope's row and the fan-out's row as a whole take `began_at`, and the service is stopped
/// at its scope's end once both inner steps settled.
#[tokio::test]
async fn a_fan_out_inside_a_scope_binds_the_readiness_value_and_is_collected() {
    let temp = Temp::new();
    let mut store = temp.open_store();
    temp.register_root(&mut store);
    let server = service(
        "0561",
        "server",
        "",
        SERVING,
        &format!("{REPORT_READY}exec /bin/sleep 3600"),
    );
    let check = command(
        "0562",
        "check",
        "timeout_seconds: 30\nparams:\n  - name: port\n    type: integer\n  - name: page\n    \
         type: text\noutputs:\n  type: object\n  required: [seen]\n  properties:\n    seen: \
         {type: integer}\n",
        "printf '{\"overcoil_result\":3,\"status\":\"complete\",\"summary\":\"seen\",\"outputs\":{\"seen\":%s}}' \
         \"$OC_PORT\" > \"$OC_RESULT\"",
    );
    let summary = command(
        "0563",
        "summary",
        "timeout_seconds: 30\nparams:\n  - name: results\n    type: json\n    schema: {type: \
         array, maxItems: 2, items: {type: integer}}\n",
        "exit 0",
    );
    let pins = vec![
        approve(&temp, &mut store, "server", &server, None),
        approve(&temp, &mut store, "check", &check, None),
        approve(&temp, &mut store, "summary", &summary, None),
    ];
    let block = format!(
        "steps:\n  - id: site\n    services:\n      - id: server\n        command: {{id: \"{}\"}}\n    \
         steps:\n      - id: check\n        for_each: {{over: {{literal: [a, b]}}, as: page, \
         max_items: 2, max_parallel: 2}}\n        command: {{id: \"{}\"}}\n        inputs: {{port: \
         {{service: server, ready: /port}}, page: {{each: page, path: \"\"}}}}\n      - id: summary\n        \
         needs: [check]\n        command: {{id: \"{}\"}}\n        inputs: {{results: {{from: check, \
         collect: /seen}}}}\n",
        child_id("0561"),
        child_id("0562"),
        child_id("0563"),
    );
    approve(
        &temp,
        &mut store,
        "flow",
        &flow(FLOW, "fanned", OUTLASTING_SECONDS, "", &block),
        Some((
            pins,
            vec![
                grant("server", "0561", &[]),
                grant("check", "0562", &["port", "page"]),
                grant("summary", "0563", &["results"]),
            ],
        )),
    );
    drop(store);

    let running = start(temp.config()).await.unwrap();
    let mut client = local(&temp, &running).await;
    let flow_run = request(&temp, &running, FLOW, &json!({})).await;
    let ended = client.wait_for_run(&flow_run).await;
    assert_eq!(ended["state"], "succeeded", "{ended:?}");

    let items: Vec<(String, String)> = {
        let db = db(&temp);
        let mut statement = db
            .prepare(
                "SELECT items_json, run_id FROM flow_step_runs
                 WHERE flow_run_id = ?1 AND step = 'check' ORDER BY items_json",
            )
            .unwrap();
        statement
            .query_map([&flow_run], |row| Ok((row.get(0)?, row.get(1)?)))
            .unwrap()
            .collect::<Result<_, _>>()
            .unwrap()
    };
    assert_eq!(items.len(), 2);
    for ((items_json, run_id), page) in items.iter().zip(["a", "b"]) {
        assert_eq!(
            run_of(&temp, run_id).2,
            json!({"port": 5181, "page": page}),
            "{items_json}"
        );
    }
    let summary_run = step_run_in(&temp, &flow_run, "summary", "succeeded").await;
    assert_eq!(
        run_of(&temp, &summary_run).2,
        json!({"results": [5181, 5181]})
    );
    for row in ["site", "check"] {
        let began_at: Option<i64> = db(&temp)
            .query_row(
                "SELECT began_at FROM flow_steps
                 WHERE flow_run_id = ?1 AND step = ?2 AND items_json = '[]'",
                [&flow_run, row],
                |row| row.get(0),
            )
            .unwrap();
        assert!(began_at.is_some(), "{row} took began_at");
    }
    let server_run = step_run_in(&temp, &flow_run, "server", "succeeded").await;
    assert_eq!(
        parentage(&temp, &server_run).2.as_deref(),
        Some("scope_end")
    );
    running.stop().await;
}

/// `spec/results/fixtures/readiness.json` through a real runtime: `serve-site`, with a sensitive
/// parameter bound to the case's known value, holds at its readiness path what each check of the
/// case finds, each after the test lets it go on: a check before the one the case finds the
/// service ready at is let go only once the runtime has checked what the one before it holds,
/// and a check after it only once the runtime recorded it ready. A service that
/// becomes ready has the case's readiness value recorded and bound into its scope's inner step,
/// and is stopped at its scope's end; one that never does is stopped by its readiness timeout,
/// ends `timed_out`, keeps its inner step from starting, and carries the case's diagnostic. No
/// known value reaches a readiness value or a diagnostic.
#[tokio::test]
async fn readiness_cases_through_a_service_of_a_scope() {
    let manifest = overcoil_fixtures::Manifest::load("results", "readiness").unwrap();
    let serve_site = String::from_utf8(manifest.file("files/serve-site.md").unwrap()).unwrap();
    let service_id = parse_document(serve_site.as_bytes())
        .document
        .map(|document| match document {
            Document::V2(command) => command.frontmatter.id,
            Document::V1(command) => command.frontmatter.id,
        })
        .unwrap();
    for case in &manifest.cases {
        let input = &case.input().unwrap()["json"];
        let expected = case.expected().unwrap();
        let [known] = input["known"].as_array().unwrap().as_slice() else {
            panic!("{}: one known value", case.name);
        };
        let known = known.as_str().unwrap();
        let checks = input["checks"].as_array().unwrap();
        let at_check = expected["at_check"].as_u64();
        let temp = Temp::new();
        let mut store = temp.open_store();
        temp.register_root(&mut store);
        let mut script = String::new();
        for (index, check) in checks.iter().enumerate() {
            if index > 0 {
                script.push_str(&wait_for(&temp, &format!("check-{index}")));
            }
            script.push_str(&write_check(check));
        }
        script.push_str("exec /bin/sleep 3600");
        let mut service = serve_site
            .replace(
                "[\"/usr/bin/true\"]",
                &serde_json::to_string(&json!(["/bin/sh", "-c", script])).unwrap(),
            )
            .replace(
                "params:\n",
                "params:\n  - name: note\n    type: text\n    sensitive: true\n",
            );
        // A service that never becomes ready ends at its readiness timeout, which counts real
        // time from its start. The case's diagnostic is what the last check found, so a case
        // whose service writes something gives the runtime a timeout no passing run's start and
        // first checks reach; one that writes nothing has nothing to find and ends sooner.
        if at_check.is_none() {
            let writes = checks.iter().any(|check| !check.is_null());
            let timeout = if writes { 10 } else { 1 };
            service = service.replace(
                "ready_timeout_seconds: 120\n",
                &format!("ready_timeout_seconds: {timeout}\n"),
            );
        }
        let check = work("0512", "check", &["port"], "exit 0");
        let pins = vec![
            approve(&temp, &mut store, "serve-site", service.as_bytes(), None),
            approve(&temp, &mut store, "check", &check, None),
        ];
        let block = format!(
            "steps:\n  - id: site\n    services:\n      - id: server\n        command: {{id: \
             \"{service_id}\"}}\n        inputs: {{port: 5181, note: {{input: note}}}}\n    \
             steps:\n      - id: check\n        command: {{id: \"{}\"}}\n        inputs: {{port: \
             {{service: server, ready: /port}}}}\n",
            child_id("0512"),
        );
        approve(
            &temp,
            &mut store,
            "flow",
            &flow(
                FLOW,
                "ready",
                OUTLASTING_SECONDS,
                "  - name: note\n    type: text\n    sensitive: true\n",
                &block,
            ),
            Some((
                pins,
                vec![
                    StepGrant {
                        command_id: service_id.clone(),
                        ..grant("server", "0000", &["port", "note"])
                    },
                    grant("check", "0512", &["port"]),
                ],
            )),
        );
        drop(store);

        let running = start(temp.config()).await.unwrap();
        let mut client = local(&temp, &running).await;
        let flow_run = request(&temp, &running, FLOW, &json!({"note": known})).await;
        let server_run = step_run_of(&temp, &flow_run, "server").await;
        let path = temp
            .support
            .join("runs")
            .join(&server_run)
            .join("ready.json");
        for index in 1..checks.len() {
            match at_check {
                Some(at) if at < index as u64 => {
                    ready_of(&temp, &server_run).await;
                }
                // What the check before the ready one finds is read before the service goes on,
                // so the ready check reads the file again.
                Some(_) => {
                    let written = checks[index - 1].as_str();
                    once("the check's content in place", || {
                        (std::fs::read_to_string(&path).ok().as_deref() == written).then_some(())
                    })
                    .await;
                    // Of the checks counted from now on, the first may have read the file
                    // before the content was in place; the second began after it ended, so it
                    // read that content.
                    let seen = running.readiness_checks(&server_run);
                    once("a check of that content", || {
                        (running.readiness_checks(&server_run) > seen + 1).then_some(())
                    })
                    .await;
                }
                None => {}
            }
            release(&temp, &format!("check-{index}"));
        }
        let ended = client.wait_for_run(&flow_run).await;
        let (_, ready_json, stopped_by) = parentage(&temp, &server_run);
        let server_state = ended_state(&temp, &server_run).await;
        let ready_diagnostics: Vec<Value> = diagnostics(&temp, &server_run)
            .as_array()
            .into_iter()
            .flatten()
            .filter(|diagnostic| {
                diagnostic["code"]
                    .as_str()
                    .is_some_and(|code| code.starts_with("ready_"))
            })
            .map(|diagnostic| {
                json!({
                    "code": diagnostic["code"],
                    "severity": diagnostic["severity"],
                    "field": diagnostic["field"],
                })
            })
            .collect();
        assert_eq!(
            Value::Array(ready_diagnostics),
            expected["diagnostics"],
            "{}",
            case.name
        );
        let recorded = format!("{ready_json:?} {}", diagnostics(&temp, &server_run));
        assert!(!recorded.contains(known), "{}: {recorded}", case.name);
        if expected["ready"].is_null() {
            assert_eq!(ready_json, None, "{}", case.name);
            assert_eq!(server_state, "timed_out", "{}", case.name);
            assert_eq!(
                stopped_by.as_deref(),
                Some("readiness_timeout"),
                "{}",
                case.name
            );
            assert_eq!(
                settled_as(&temp, &flow_run, "check"),
                ("skipped".to_owned(), Some("service_not_ready".to_owned())),
                "{}",
                case.name
            );
            assert_eq!(
                settled_as(&temp, &flow_run, "site"),
                ("ran".to_owned(), None),
                "{}",
                case.name
            );
            assert_eq!(
                flow_result(&temp, &flow_run)["steps"]["site"]["failed"],
                true
            );
            assert_eq!(ended["state"], "failed", "{}", case.name);
        } else {
            assert_eq!(
                serde_json::from_str::<Value>(&ready_json.unwrap()).unwrap(),
                expected["ready"],
                "{}",
                case.name
            );
            assert_eq!(server_state, "succeeded", "{}", case.name);
            assert_eq!(stopped_by.as_deref(), Some("scope_end"), "{}", case.name);
            let check_run = step_run_of(&temp, &flow_run, "check").await;
            assert_eq!(
                run_of(&temp, &check_run).2,
                json!({"port": expected["ready"]["port"]}),
                "{}",
                case.name
            );
            assert_eq!(ended["state"], "succeeded", "{}", case.name);
        }
        running.stop().await;
    }
}

/// `spec/environment/fixtures/stops.json` through a real runtime: a service's run ends in the
/// state of what began first, its scope's end, its readiness timeout, its own timeout, its flow's
/// deadline, a cancellation or its exit, and whether it had reported ready, which each case's
/// service did exactly when the case says.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_services_run_ends_as_what_began_first() {
    let manifest = overcoil_fixtures::Manifest::load("environment", "stops").unwrap();
    for case in &manifest.cases {
        let input = &case.input().unwrap()["json"];
        assert_eq!(input["lifetime"], "service", "{}", case.name);
        let stopped = drive_stop(&case.name, input, Nesting::Alone).await;
        assert_eq!(
            stopped.state,
            case.expected().unwrap()["state"],
            "{}",
            case.name
        );
        assert_eq!(
            stopped.reported_ready,
            input["ready"] == true,
            "{}",
            case.name
        );
        assert_stopped_by(&case.name, input, &stopped);
    }
}

/// `spec/environment/fixtures/stops.json` through a scope inside a sub-flow: the sub-flow runs
/// its scope as any flow does, and its parent's cancellation and deadline reach the service of
/// its scope, as its own deadline does, and it ends in each case's state as it does in a flow of
/// its own (`spec/storage/transactions.md`, flow.cancel and flow.deadline, at any depth of
/// sub-flows).
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_service_in_a_sub_flows_scope_ends_as_what_began_first() {
    let manifest = overcoil_fixtures::Manifest::load("environment", "stops").unwrap();
    for case in &manifest.cases {
        let input = &case.input().unwrap()["json"];
        let stopped = drive_stop(&case.name, input, Nesting::ParentsStop).await;
        assert_eq!(
            stopped.state,
            case.expected().unwrap()["state"],
            "{}",
            case.name
        );
        assert_eq!(
            stopped.reported_ready,
            input["ready"] == true,
            "{}",
            case.name
        );
        assert_stopped_by(&case.name, input, &stopped);
        if input["first"] == "deadline" || input["first"] == "cancellation" {
            let stopped = drive_stop(&case.name, input, Nesting::OwnStop).await;
            let own = format!("{}: its own", case.name);
            assert_eq!(stopped.state, case.expected().unwrap()["state"], "{own}");
            assert_stopped_by(&own, input, &stopped);
        }
    }
}

/// A service's step run records the cancellation or the flow's deadline that stopped it.
fn assert_stopped_by(case: &str, input: &Value, stopped: &Stopped) {
    let by = match input["first"].as_str() {
        Some("cancellation") => "cancellation",
        Some("deadline") => "flow_deadline",
        _ => return,
    };
    assert_eq!(stopped.stopped_by.as_deref(), Some(by), "{case}");
}

/// `spec/results/fixtures/leases.json` through a real runtime: each integer the case holds is
/// held by a scope of a flow of its own leasing just that integer under its name, and the case's
/// scope then takes, for each name, the lowest integer of its range no live item holds under
/// that name, which its inner step binds; or, when a name has none free, waits holding none,
/// and takes them once the holders end.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn lease_cases_through_scopes_of_live_flows() {
    let manifest = overcoil_fixtures::Manifest::load("results", "leases").unwrap();
    for case in &manifest.cases {
        let input = &case.input().unwrap()["json"];
        let expected = &case.expected().unwrap()["taken"];
        let temp = Temp::new();
        let mut store = temp.open_store();
        temp.register_root(&mut store);
        let pin = approve_use(&temp, &mut store, "0531");
        let mut holders = Vec::new();
        for (name, values) in input["held"].as_object().unwrap() {
            for value in values.as_array().unwrap() {
                let value = value.as_u64().unwrap();
                let id = flow_id(&format!("a2f{}", holders.len()));
                lease_flow(
                    &temp,
                    &mut store,
                    &pin,
                    &id,
                    &[(name, value, value)],
                    "hold",
                );
                holders.push((id, name.clone(), value));
            }
        }
        let ranges: Vec<(String, u64, u64)> = input["leases"]
            .as_object()
            .unwrap()
            .iter()
            .map(|(name, range)| {
                (
                    name.clone(),
                    range[0].as_u64().unwrap(),
                    range[1].as_u64().unwrap(),
                )
            })
            .collect();
        let named: Vec<(&str, u64, u64)> = ranges
            .iter()
            .map(|(name, low, high)| (name.as_str(), *low, *high))
            .collect();
        let taker = approve_use(&temp, &mut store, "0532");
        lease_flow(&temp, &mut store, &taker, FLOW, &named, "free");
        drop(store);

        let running = start(temp.config()).await.unwrap();
        let mut client = local(&temp, &running).await;
        for (id, name, value) in &holders {
            let run = request(&temp, &running, id, &json!({})).await;
            let held = once(&format!("{}: {id} holding its lease", case.name), || {
                Some(held_by(&temp, &run)).filter(|held| !held.is_empty())
            })
            .await;
            assert_eq!(held, *json!({name: value}).as_object().unwrap());
        }
        let flow_run = request(&temp, &running, FLOW, &json!({})).await;
        release(&temp, "free");
        if expected.is_null() {
            once(&format!("{}: the scope waiting", case.name), || {
                waits_for_leases(&temp, &flow_run).then_some(())
            })
            .await;
            assert!(held_by(&temp, &flow_run).is_empty(), "{}", case.name);
            release(&temp, "hold");
        }
        let ended = client.wait_for_run(&flow_run).await;
        assert_eq!(ended["state"], "succeeded", "{}", case.name);
        let use_run = step_run_of(&temp, &flow_run, "use").await;
        let bound = run_of(&temp, &use_run).2;
        let taken: Map<String, Value> = ranges
            .iter()
            .map(|(name, _, _)| (name.clone(), bound[name].clone()))
            .collect();
        if expected.is_null() {
            // Once the holders ended, every integer is free again.
            let lowest: Map<String, Value> = ranges
                .iter()
                .map(|(name, low, _)| (name.clone(), Value::from(*low)))
                .collect();
            assert_eq!(taken, lowest, "{}", case.name);
        } else {
            assert_eq!(Value::Object(taken), *expected, "{}", case.name);
        }
        release(&temp, "hold");
        running.stop().await;
    }
}

/// Items waiting for the same lease name take it in the order they began to wait, of whichever
/// flows they are: a released integer goes to the earliest waiter, and the next waits until that
/// one releases it. A waiter holds back no item whose every name has an integer it can't take
/// itself: one that needs another name, or the same name over a wider range.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn items_waiting_for_a_name_take_it_in_the_order_they_began_to_wait() {
    let temp = Temp::new();
    let mut store = temp.open_store();
    temp.register_root(&mut store);
    let holder = flow_id("a2f0");
    let (first, second, other, wide) = (
        flow_id("a2f1"),
        flow_id("a2f2"),
        flow_id("a2f3"),
        flow_id("a2f4"),
    );
    let port = [("port", 5181, 5181)];
    for (index, (id, leases, hold)) in [
        (&holder, &port[..], "holder"),
        (&first, &port[..], "first"),
        (&second, &port[..], "second"),
        (&other, &[("slot", 2, 2)][..], "other"),
        (&wide, &[("port", 5181, 5182)][..], "wide"),
    ]
    .into_iter()
    .enumerate()
    {
        let pin = approve_use(&temp, &mut store, &format!("054{index}"));
        lease_flow(&temp, &mut store, &pin, id, leases, hold);
    }
    drop(store);

    let running = start(temp.config()).await.unwrap();
    let mut client = local(&temp, &running).await;
    let holder_run = request(&temp, &running, &holder, &json!({})).await;
    once("the holder holding the port", || {
        Some(()).filter(|()| !held_by(&temp, &holder_run).is_empty())
    })
    .await;
    let first_run = request(&temp, &running, &first, &json!({})).await;
    once("the first waiting", || {
        waits_for_leases(&temp, &first_run).then_some(())
    })
    .await;
    let second_run = request(&temp, &running, &second, &json!({})).await;
    once("the second waiting", || {
        waits_for_leases(&temp, &second_run).then_some(())
    })
    .await;
    let other_run = request(&temp, &running, &other, &json!({})).await;
    release(&temp, "other");
    assert_eq!(
        client.wait_for_run(&other_run).await["state"],
        "succeeded",
        "a waiter for another name holds nothing back"
    );
    let wide_run = request(&temp, &running, &wide, &json!({})).await;
    release(&temp, "wide");
    assert_eq!(
        client.wait_for_run(&wide_run).await["state"],
        "succeeded",
        "a waiter holds back no port it can't take"
    );
    let wide_use = step_run_of(&temp, &wide_run, "use").await;
    assert_eq!(run_of(&temp, &wide_use).2["port"], 5182);

    release(&temp, "holder");
    client.wait_for_run(&holder_run).await;
    once("the first taking the port", || {
        Some(()).filter(|()| !held_by(&temp, &first_run).is_empty())
    })
    .await;
    assert!(
        waits_for_leases(&temp, &second_run) && held_by(&temp, &second_run).is_empty(),
        "the second still waits, holding none"
    );
    release(&temp, "first");
    client.wait_for_run(&first_run).await;
    release(&temp, "second");
    assert_eq!(client.wait_for_run(&second_run).await["state"], "succeeded");
    let second_use = step_run_of(&temp, &second_run, "use").await;
    assert_eq!(run_of(&temp, &second_use).2["port"], 5181);
    running.stop().await;
}

/// `ARCHITECTURE.md` §10.2: a restart never replays a step. A flow whose scope's service was running ends
/// `interrupted_unknown` with the service's run so, as a step run's at a restart; nothing of the
/// scope runs again, the step after it settles skipped, and the scope's lease is released with
/// the flow's end. The scope's row and the flow result report the scope `ran` and failed, since
/// its service began.
#[tokio::test]
async fn a_restart_ends_a_flow_whose_service_was_running() {
    let temp = Temp::new();
    let mut store = temp.open_store();
    temp.register_root(&mut store);
    let server = service(
        "0551",
        "server",
        "",
        SERVING,
        &format!("{REPORT_READY}exec /bin/sleep 3600"),
    );
    let inner = work(
        "0552",
        "inner",
        &[],
        &format!("{}exit 0", wait_for(&temp, "inner")),
    );
    let pins = vec![
        approve(&temp, &mut store, "server", &server, None),
        approve(&temp, &mut store, "inner", &inner, None),
    ];
    let block = format!(
        "steps:\n  - id: site\n    leases: {{port: {{range: [5181, 5181]}}}}\n    services:\n      \
         - id: server\n        command: {{id: \"{}\"}}\n    steps:\n      - id: inner\n        \
         command: {{id: \"{}\"}}\n  - id: after\n    command: {{id: \"{}\"}}\n",
        child_id("0551"),
        child_id("0552"),
        child_id("0553"),
    );
    let mut pins = pins;
    pins.push(approve(
        &temp,
        &mut store,
        "after",
        &work("0553", "after", &[], "exit 0"),
        None,
    ));
    approve(
        &temp,
        &mut store,
        "flow",
        &flow(FLOW, "restarted", OUTLASTING_SECONDS, "", &block),
        Some((
            pins,
            vec![
                grant("server", "0551", &[]),
                grant("inner", "0552", &[]),
                grant("after", "0553", &[]),
            ],
        )),
    );
    drop(store);

    let running = start(temp.config()).await.unwrap();
    let flow_run = request(&temp, &running, FLOW, &json!({})).await;
    let server_run = step_run_in(&temp, &flow_run, "server", "running").await;
    ready_of(&temp, &server_run).await;
    let inner_run = step_run_in(&temp, &flow_run, "inner", "running").await;
    assert_eq!(leases(&temp).len(), 1);
    running.stop().await;

    let running = start(temp.config()).await.unwrap();
    let mut client = local(&temp, &running).await;
    let ended = client.wait_for_run(&flow_run).await;
    assert_eq!(ended["state"], "interrupted_unknown");
    let (state, _, _) = run_of(&temp, &server_run);
    assert_eq!(state, "interrupted_unknown");
    assert_eq!(parentage(&temp, &server_run).2.as_deref(), Some("restart"));
    let result = flow_result(&temp, &flow_run);
    assert_eq!(result["state"], "interrupted_unknown");
    assert_eq!(
        result["steps"]["server"]["run_state"],
        "interrupted_unknown"
    );
    assert_eq!(run_of(&temp, &inner_run).0, "interrupted_unknown");
    assert_eq!(
        (
            &result["steps"]["site"]["settled"],
            &result["steps"]["site"]["failed"]
        ),
        (&json!("ran"), &json!(true))
    );
    assert_eq!(
        settled_at(&temp, &flow_run, "site", "[]"),
        ("ran".to_owned(), None)
    );
    assert!(failed_at(&temp, &flow_run, "site", "[]"));
    assert_eq!(result["steps"]["after"]["settled"], "skipped");
    assert!(
        leases(&temp).is_empty(),
        "the flow's end released its lease"
    );
    running.stop().await;
}

/// `ARCHITECTURE.md` §10.2: a restart never replays a step. A flow whose scope's service was claimed but
/// whose run still waited for the person's confirmation, its step grant being `confirm`, while
/// the step `holder` ran, ends `interrupted_unknown` once the restart ends `holder`'s run so; the
/// service's run ends before its boundary and its row is skipped with `flow_interrupted`. The
/// scope's row and the flow result report the scope `ran`, since its service began, and failed,
/// since the service never reported ready, though no row the scope holds failed.
#[tokio::test]
async fn a_restart_fails_a_scope_whose_service_never_reported_ready() {
    let temp = Temp::new();
    let mut store = temp.open_store();
    temp.register_root(&mut store);
    let holder = work(
        "0671",
        "holder",
        &[],
        &format!("{}exit 0", wait_for(&temp, "holder")),
    );
    let server = service(
        "0672",
        "server",
        "",
        SERVING,
        &format!("{REPORT_READY}exec /bin/sleep 3600"),
    );
    let inner = work("0673", "inner", &[], "exit 0");
    let pins = vec![
        approve(&temp, &mut store, "holder", &holder, None),
        approve(&temp, &mut store, "server", &server, None),
        approve(&temp, &mut store, "inner", &inner, None),
    ];
    let block = format!(
        "steps:\n  - id: holder\n    command: {{id: \"{}\"}}\n  - id: site\n    needs: []\n    \
         services:\n      - id: server\n        command: {{id: \"{}\"}}\n    steps:\n      - id: \
         inner\n        command: {{id: \"{}\"}}\n",
        child_id("0671"),
        child_id("0672"),
        child_id("0673"),
    );
    approve(
        &temp,
        &mut store,
        "flow",
        &parallel(&flow(FLOW, "restarted", OUTLASTING_SECONDS, "", &block), 2),
        Some((
            pins,
            vec![
                grant("holder", "0671", &[]),
                StepGrant {
                    policy: Policy::Confirm,
                    scope: None,
                    ..grant("server", "0672", &[])
                },
                grant("inner", "0673", &[]),
            ],
        )),
    );
    drop(store);

    let running = start(temp.config()).await.unwrap();
    let flow_run = request(&temp, &running, FLOW, &json!({})).await;
    let holder_run = step_run_in(&temp, &flow_run, "holder", "running").await;
    let server_run = step_run_in(&temp, &flow_run, "server", "awaiting_confirmation").await;
    running.stop().await;

    let running = start(temp.config()).await.unwrap();
    let mut client = local(&temp, &running).await;
    assert_eq!(
        client.wait_for_run(&flow_run).await["state"],
        "interrupted_unknown"
    );
    assert_eq!(run_of(&temp, &holder_run).0, "interrupted_unknown");
    assert_eq!(run_of(&temp, &server_run).0, "rejected");
    assert_eq!(
        settled_at(&temp, &flow_run, "server", "[]"),
        ("skipped".to_owned(), Some("flow_interrupted".to_owned()))
    );
    assert_eq!(
        settled_at(&temp, &flow_run, "site", "[]"),
        ("ran".to_owned(), None)
    );
    assert!(failed_at(&temp, &flow_run, "site", "[]"));
    let result = flow_result(&temp, &flow_run);
    assert_eq!(
        (
            &result["steps"]["site"]["settled"],
            &result["steps"]["site"]["failed"]
        ),
        (&json!("ran"), &json!(true))
    );
    assert_eq!(result["steps"]["server"]["settled"], "skipped");
    assert_eq!(result["steps"]["inner"]["settled"], "skipped");
    running.stop().await;
}

/// Approves the sub-flow [`SUB`], whose one scope leases `port` from 5181 to 5181, starts the
/// service `server` reporting it ready and runs the inner step `inner`, which binds the readiness
/// value's port and waits for the file `inner`; and the flow [`FLOW`] running it as its `flow` step
/// `nested`, then the step `after`.
fn approve_nested_scope(temp: &Temp, store: &mut Store) {
    let server = service(
        "0561",
        "server",
        "",
        SERVING,
        &format!("{REPORT_READY}exec /bin/sleep 3600"),
    );
    let inner = work(
        "0562",
        "inner",
        &["port"],
        &format!("{}exit 0", wait_for(temp, "inner")),
    );
    let pins = vec![
        approve(temp, store, "server", &server, None),
        approve(temp, store, "inner", &inner, None),
    ];
    let block = format!(
        "steps:\n  - id: site\n    leases: {{port: {{range: [5181, 5181]}}}}\n    services:\n      \
         - id: server\n        command: {{id: \"{}\"}}\n    steps:\n      - id: inner\n        \
         command: {{id: \"{}\"}}\n        inputs: {{port: {{service: server, ready: /port}}}}\n",
        child_id("0561"),
        child_id("0562"),
    );
    let sub = approve(
        temp,
        store,
        "sub",
        &flow(SUB, "scoped", OUTLASTING_SECONDS, "", &block),
        Some((
            pins,
            vec![
                grant("server", "0561", &[]),
                grant("inner", "0562", &["port"]),
            ],
        )),
    );
    let after = approve(
        temp,
        store,
        "after",
        &work("0563", "after", &[], "exit 0"),
        None,
    );
    approve(
        temp,
        store,
        "flow",
        &flow(
            FLOW,
            "nesting",
            OUTLASTING_SECONDS,
            "",
            &format!(
                "steps:\n  - id: nested\n    flow: {{id: \"{SUB}\"}}\n  - id: after\n    command: \
                 {{id: \"{}\"}}\n",
                child_id("0563")
            ),
        ),
        Some((
            vec![sub, after],
            vec![flow_grant("nested", SUB), grant("after", "0563", &[])],
        )),
    );
}

/// A scope inside a sub-flow runs as a flow's own does: it takes its lease under the sub-flow's
/// run, starts its service, runs its inner step with the readiness value, and stops its service
/// at its end; the sub-flow ends with what its scope held released, and its parent goes on.
#[tokio::test]
async fn a_scope_inside_a_sub_flow_runs_and_ends_with_it() {
    let temp = Temp::new();
    let mut store = temp.open_store();
    temp.register_root(&mut store);
    approve_nested_scope(&temp, &mut store);
    drop(store);

    let running = start(temp.config()).await.unwrap();
    let mut client = local(&temp, &running).await;
    let flow_run = request(&temp, &running, FLOW, &json!({})).await;
    let sub_run = step_run_of(&temp, &flow_run, "nested").await;
    let server_run = step_run_in(&temp, &sub_run, "server", "running").await;
    assert_eq!(ready_of(&temp, &server_run).await, json!({"port": 5181}));
    let inner_run = step_run_in(&temp, &sub_run, "inner", "running").await;
    assert_eq!(
        leases(&temp),
        [(sub_run.clone(), "port".to_owned(), 5181)],
        "the sub-flow's run holds its scope's lease"
    );
    release(&temp, "inner");
    let ended = client.wait_for_run(&flow_run).await;
    assert_eq!(ended["state"], "succeeded", "{ended:?}");
    assert_eq!(run_of(&temp, &sub_run).0, "succeeded");
    assert_eq!(run_of(&temp, &inner_run).2, json!({"port": 5181}));
    assert_eq!(run_of(&temp, &server_run).0, "succeeded");
    assert_eq!(
        parentage(&temp, &server_run).2.as_deref(),
        Some("scope_end")
    );
    for step in ["site", "server", "inner"] {
        assert_eq!(
            settled_as(&temp, &sub_run, step),
            ("ran".to_owned(), None),
            "{step}"
        );
    }
    assert_eq!(
        settled_as(&temp, &flow_run, "after"),
        ("ran".to_owned(), None)
    );
    assert!(
        leases(&temp).is_empty(),
        "the sub-flow's end released its lease"
    );
    running.stop().await;
}

/// `ARCHITECTURE.md` §10.2: a restart never replays a step. A sub-flow whose scope's service was running
/// ends `interrupted_unknown` with its service's and inner step's runs, level by level up to its
/// parent; nothing of the scope runs again, the parent's later step settles skipped, and the
/// sub-flow's lease is released with its end.
#[tokio::test]
async fn a_restart_ends_a_sub_flow_whose_service_was_running() {
    let temp = Temp::new();
    let mut store = temp.open_store();
    temp.register_root(&mut store);
    approve_nested_scope(&temp, &mut store);
    drop(store);

    let running = start(temp.config()).await.unwrap();
    let flow_run = request(&temp, &running, FLOW, &json!({})).await;
    let sub_run = step_run_of(&temp, &flow_run, "nested").await;
    let server_run = step_run_in(&temp, &sub_run, "server", "running").await;
    ready_of(&temp, &server_run).await;
    let inner_run = step_run_in(&temp, &sub_run, "inner", "running").await;
    assert_eq!(leases(&temp).len(), 1);
    running.stop().await;

    let running = start(temp.config()).await.unwrap();
    let mut client = local(&temp, &running).await;
    let ended = client.wait_for_run(&flow_run).await;
    assert_eq!(ended["state"], "interrupted_unknown");
    for run_id in [&sub_run, &server_run, &inner_run] {
        assert_eq!(run_of(&temp, run_id).0, "interrupted_unknown", "{run_id}");
    }
    assert_eq!(parentage(&temp, &server_run).2.as_deref(), Some("restart"));
    assert_eq!(
        flow_result(&temp, &sub_run)["steps"]["server"]["run_state"],
        "interrupted_unknown"
    );
    assert_eq!(
        flow_result(&temp, &flow_run)["steps"]["after"]["settled"],
        "skipped"
    );
    assert!(
        leases(&temp).is_empty(),
        "the sub-flow's end released its lease"
    );
    running.stop().await;
}

/// `run.steps` says what a scope and what it holds wait on: the scope and its service and inner
/// step its lease while another flow holds the only integer, then the inner step its service's
/// readiness, naming the service's run, and nothing once the service reported ready.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_scopes_rows_say_what_they_wait_on() {
    use overcoil_protocol::ops::WaitingOn;
    let temp = Temp::new();
    let mut store = temp.open_store();
    temp.register_root(&mut store);
    let holder = flow_id("a2f0");
    let pin = approve_use(&temp, &mut store, "0561");
    lease_flow(
        &temp,
        &mut store,
        &pin,
        &holder,
        &[("port", 5181, 5181)],
        "holder",
    );
    let server = service(
        "0562",
        "server",
        "",
        SERVING,
        &format!(
            "{}{REPORT_READY}exec /bin/sleep 3600",
            wait_for(&temp, "ready")
        ),
    );
    let inner = work("0563", "inner", &["port"], "exit 0");
    let pins = vec![
        approve(&temp, &mut store, "server", &server, None),
        approve(&temp, &mut store, "inner", &inner, None),
    ];
    let block = format!(
        "steps:\n  - id: site\n    leases: {{port: {{range: [5181, 5181]}}}}\n    services:\n      \
         - id: server\n        command: {{id: \"{}\"}}\n    steps:\n      - id: inner\n        \
         command: {{id: \"{}\"}}\n        inputs: {{port: {{lease: port}}}}\n",
        child_id("0562"),
        child_id("0563"),
    );
    approve(
        &temp,
        &mut store,
        "flow",
        &flow(FLOW, "waiting", OUTLASTING_SECONDS, "", &block),
        Some((
            pins,
            vec![
                grant("server", "0562", &[]),
                grant("inner", "0563", &["port"]),
            ],
        )),
    );
    drop(store);

    let running = start(temp.config()).await.unwrap();
    let mut client = local(&temp, &running).await;
    let holder_run = request(&temp, &running, &holder, &json!({})).await;
    once("the holder holding the port", || {
        Some(()).filter(|()| !held_by(&temp, &holder_run).is_empty())
    })
    .await;
    let flow_run = request(&temp, &running, FLOW, &json!({})).await;
    let rows = rows_once(&mut client, &flow_run, |rows| {
        waiting(rows, "site").is_some_and(|(on, _)| on == WaitingOn::Lease)
    })
    .await;
    for step in ["server", "inner"] {
        assert_eq!(
            waiting(&rows, step),
            Some((WaitingOn::Lease, Vec::new())),
            "{step}"
        );
    }
    release(&temp, "holder");
    let server_run = step_run_in(&temp, &flow_run, "server", "running").await;
    let rows = rows_once(&mut client, &flow_run, |rows| {
        waiting(rows, "inner").is_some_and(|(on, _)| on == WaitingOn::Readiness)
    })
    .await;
    assert_eq!(
        waiting(&rows, "inner"),
        Some((WaitingOn::Readiness, vec![server_run.clone()]))
    );
    assert_eq!(waiting(&rows, "site"), None, "the scope holds its lease");
    release(&temp, "ready");
    assert_eq!(client.wait_for_run(&flow_run).await["state"], "succeeded");
    running.stop().await;
}

/// A clean-up scope runs after a cancellation, as a clean-up step does: its service starts and
/// reports ready, its inner step runs with the readiness value, and its scope's end stops the
/// service; the flow ends `cancelled`.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_clean_up_scope_runs_after_a_cancellation() {
    let temp = Temp::new();
    let mut store = temp.open_store();
    temp.register_root(&mut store);
    let held = work(
        "0571",
        "held",
        &[],
        &format!("{}exit 0", wait_for(&temp, "never")),
    );
    let server = service(
        "0572",
        "server",
        "",
        SERVING,
        &format!("{REPORT_READY}exec /bin/sleep 3600"),
    );
    let inner = work("0573", "inner", &["port"], "exit 0");
    let pins = vec![
        approve(&temp, &mut store, "held", &held, None),
        approve(&temp, &mut store, "server", &server, None),
        approve(&temp, &mut store, "inner", &inner, None),
    ];
    let block = format!(
        "steps:\n  - id: work\n    command: {{id: \"{}\"}}\n  - id: tidy\n    always: true\n    \
         services:\n      - id: server\n        command: {{id: \"{}\"}}\n    steps:\n      - id: \
         inner\n        command: {{id: \"{}\"}}\n        inputs: {{port: {{service: server, ready: \
         /port}}}}\n",
        child_id("0571"),
        child_id("0572"),
        child_id("0573"),
    );
    approve(
        &temp,
        &mut store,
        "flow",
        &flow(FLOW, "tidied", OUTLASTING_SECONDS, "", &block),
        Some((
            pins,
            vec![
                grant("work", "0571", &[]),
                grant("server", "0572", &[]),
                grant("inner", "0573", &["port"]),
            ],
        )),
    );
    drop(store);

    let running = start(temp.config()).await.unwrap();
    let mut client = local(&temp, &running).await;
    let flow_run = request(&temp, &running, FLOW, &json!({})).await;
    step_run_in(&temp, &flow_run, "work", "running").await;
    let cancelled = client
        .call("run.cancel", json!({"run_id": flow_run}), None)
        .await;
    assert!(cancelled.ok, "{:?}", cancelled.error);
    let ended = client.wait_for_run(&flow_run).await;
    assert_eq!(ended["state"], "cancelled");
    let server_run = step_run_of(&temp, &flow_run, "server").await;
    assert_eq!(run_of(&temp, &server_run).0, "succeeded");
    assert_eq!(
        parentage(&temp, &server_run).2.as_deref(),
        Some("scope_end")
    );
    let inner_run = step_run_of(&temp, &flow_run, "inner").await;
    assert_eq!(run_of(&temp, &inner_run), {
        let (_, requested_at, _) = run_of(&temp, &inner_run);
        ("succeeded".to_owned(), requested_at, json!({"port": 5181}))
    });
    assert_eq!(
        settled_as(&temp, &flow_run, "tidy"),
        ("ran".to_owned(), None)
    );
    running.stop().await;
}

/// Approves the sub-flow [`SUB`], whose step `use` binds its integer parameters `port` and `lock`
/// and waits for the file `inner`, with a clean-up step `wrap` after it; and the flow [`FLOW`],
/// whose scope `site` leases `lock` at 3, starts the service `server` reporting port 5181 and
/// runs the sub-flow as its inner `flow` step `nested`, binding the readiness value's port and the
/// lease, then the step `after`. With `cleanup`, the flow's steps `work`, which waits for the file
/// `work`, and `after` come first, and the scope is a clean-up step after them.
fn approve_scoped_sub_flow(temp: &Temp, store: &mut Store, cleanup: bool) {
    let integers = "  - {name: port, type: integer}\n  - {name: lock, type: integer}\n";
    let used = approve(
        temp,
        store,
        "use",
        &work(
            "0581",
            "use",
            &["port", "lock"],
            &format!("{}exit 0", wait_for(temp, "inner")),
        ),
        None,
    );
    let wrap = approve(
        temp,
        store,
        "wrap",
        &work("0582", "wrap", &[], "exit 0"),
        None,
    );
    let sub = approve(
        temp,
        store,
        "sub",
        &flow(
            SUB,
            "consuming",
            OUTLASTING_SECONDS,
            integers,
            &format!(
                "steps:\n  - id: use\n    command: {{id: \"{}\"}}\n    inputs: {{port: {{input: \
                 port}}, lock: {{input: lock}}}}\n  - id: wrap\n    always: true\n    command: \
                 {{id: \"{}\"}}\n",
                child_id("0581"),
                child_id("0582"),
            ),
        ),
        Some((
            vec![used, wrap],
            vec![
                grant("use", "0581", &["port", "lock"]),
                grant("wrap", "0582", &[]),
            ],
        )),
    );
    let server = approve(
        temp,
        store,
        "server",
        &service(
            "0583",
            "server",
            "",
            SERVING,
            &format!("{REPORT_READY}exec /bin/sleep 3600"),
        ),
        None,
    );
    let after = approve(
        temp,
        store,
        "after",
        &work("0584", "after", &[], "exit 0"),
        None,
    );
    let mut pins = vec![sub, server, after];
    let mut grants = vec![
        StepGrant {
            command_id: SUB.to_owned(),
            ..grant("nested", "0000", &["port", "lock"])
        },
        grant("server", "0583", &[]),
        grant("after", "0584", &[]),
    ];
    let after_step = format!(
        "  - id: after\n    command: {{id: \"{}\"}}\n",
        child_id("0584")
    );
    let site = format!(
        "  - id: site\n{}    leases: {{lock: {{range: [3, 3]}}}}\n    services:\n      - id: server\n        \
         command: {{id: \"{}\"}}\n    steps:\n      - id: nested\n        flow: {{id: \"{SUB}\"}}\n        \
         inputs: {{port: {{service: server, ready: /port}}, lock: {{lease: lock}}}}\n",
        if cleanup { "    always: true\n" } else { "" },
        child_id("0583"),
    );
    let block = if cleanup {
        pins.push(approve(
            temp,
            store,
            "work",
            &work(
                "0585",
                "work",
                &[],
                &format!("{}exit 0", wait_for(temp, "work")),
            ),
            None,
        ));
        grants.push(grant("work", "0585", &[]));
        // A clean-up step is written after every other step of its list.
        format!(
            "steps:\n  - id: work\n    command: {{id: \"{}\"}}\n{after_step}{site}",
            child_id("0585")
        )
    } else {
        format!("steps:\n{site}{after_step}")
    };
    approve(
        temp,
        store,
        "flow",
        &flow(FLOW, "scoping", OUTLASTING_SECONDS, "", &block),
        Some((pins, grants)),
    );
}

/// A `flow` step inside a scope runs its sub-flow under its parent's scope: the sub-flow binds
/// the scope's readiness value and lease as its inputs and passes them on to its own step, the
/// service runs on while the sub-flow does, and the scope's end stops it only once the sub-flow
/// ended; the lease is the parent's run's, released at the scope's end, and the step after the
/// scope runs.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_flow_step_inside_a_scope_runs_its_sub_flow_with_what_the_scope_holds() {
    let temp = Temp::new();
    let mut store = temp.open_store();
    temp.register_root(&mut store);
    approve_scoped_sub_flow(&temp, &mut store, false);
    drop(store);

    let running = start(temp.config()).await.unwrap();
    let mut client = local(&temp, &running).await;
    let flow_run = request(&temp, &running, FLOW, &json!({})).await;
    let server_run = step_run_in(&temp, &flow_run, "server", "running").await;
    assert_eq!(ready_of(&temp, &server_run).await, json!({"port": 5181}));
    let sub_run = step_run_in(&temp, &flow_run, "nested", "running").await;
    let use_run = step_run_in(&temp, &sub_run, "use", "running").await;
    let bound = json!({"port": 5181, "lock": 3});
    assert_eq!(run_of(&temp, &sub_run).2, bound);
    assert_eq!(run_of(&temp, &use_run).2, bound);
    assert_eq!(
        leases(&temp),
        [(flow_run.clone(), "lock".to_owned(), 3)],
        "the parent's run holds its scope's lease"
    );
    assert_eq!(run_of(&temp, &server_run).0, "running");
    release(&temp, "inner");
    let ended = client.wait_for_run(&flow_run).await;
    assert_eq!(ended["state"], "succeeded", "{ended:?}");
    assert_eq!(run_of(&temp, &sub_run).0, "succeeded");
    assert_eq!(run_of(&temp, &server_run).0, "succeeded");
    assert_eq!(
        parentage(&temp, &server_run).2.as_deref(),
        Some("scope_end")
    );
    assert!(ended_at(&temp, &server_run) >= ended_at(&temp, &sub_run));
    for step in ["site", "server", "nested", "after"] {
        assert_eq!(
            settled_as(&temp, &flow_run, step),
            ("ran".to_owned(), None),
            "{step}"
        );
    }
    assert!(
        leases(&temp).is_empty(),
        "the scope's end released its lease"
    );
    running.stop().await;
}

/// `ARCHITECTURE.md` §10.2: a restart never replays a step. A sub-flow a scope's `flow` step runs ends
/// `interrupted_unknown` at a restart with its step's run, level by level, and so does the
/// scope's service; nothing of the scope runs again, the step after it settles skipped, and the
/// scope's lease is released with the flow's end.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_restart_ends_a_scopes_sub_flow_and_its_service() {
    let temp = Temp::new();
    let mut store = temp.open_store();
    temp.register_root(&mut store);
    approve_scoped_sub_flow(&temp, &mut store, false);
    drop(store);

    let running = start(temp.config()).await.unwrap();
    let flow_run = request(&temp, &running, FLOW, &json!({})).await;
    let server_run = step_run_in(&temp, &flow_run, "server", "running").await;
    ready_of(&temp, &server_run).await;
    let sub_run = step_run_in(&temp, &flow_run, "nested", "running").await;
    let use_run = step_run_in(&temp, &sub_run, "use", "running").await;
    assert_eq!(leases(&temp).len(), 1);
    running.stop().await;

    let running = start(temp.config()).await.unwrap();
    let mut client = local(&temp, &running).await;
    let ended = client.wait_for_run(&flow_run).await;
    assert_eq!(ended["state"], "interrupted_unknown");
    for run_id in [&sub_run, &server_run, &use_run] {
        assert_eq!(run_of(&temp, run_id).0, "interrupted_unknown", "{run_id}");
    }
    assert_eq!(parentage(&temp, &server_run).2.as_deref(), Some("restart"));
    let result = flow_result(&temp, &flow_run);
    assert_eq!(
        result["steps"]["nested"]["run_state"],
        "interrupted_unknown"
    );
    assert_eq!(result["steps"]["after"]["settled"], "skipped");
    assert!(
        leases(&temp).is_empty(),
        "the flow's end released its lease"
    );
    running.stop().await;
}

/// How [`a_clean_up_scopes_sub_flow_runs_after_its_flow_stopped`] stops its flow while `work`
/// runs.
#[derive(Debug, Clone, Copy)]
enum CleanUpStop {
    /// `run.cancel` of the flow's run.
    Cancellation,
    /// A revocation of the requesting client's enrollment, after which `work` ends by itself.
    Withdrawn,
}

/// A sub-flow a clean-up scope's `flow` step runs is a clean-up member as the scope's other
/// members are (`spec/format/flows.md`, clean-up steps): after a cancellation or a withdrawn
/// requester, it is claimed, crosses its boundary and runs every step of its own, its requester
/// in force whatever its parent's, with the scope's readiness value and lease; the step `after`,
/// which isn't a clean-up step, settles skipped, and the flow ends `cancelled`.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_clean_up_scopes_sub_flow_runs_after_its_flow_stopped() {
    for stop in [CleanUpStop::Cancellation, CleanUpStop::Withdrawn] {
        let temp = Temp::new();
        let mut store = temp.open_store();
        temp.register_root(&mut store);
        approve_scoped_sub_flow(&temp, &mut store, true);
        drop(store);

        let running = start(temp.config()).await.unwrap();
        let mut client = local(&temp, &running).await;
        let flow_run = request(&temp, &running, FLOW, &json!({})).await;
        step_run_in(&temp, &flow_run, "work", "running").await;
        match stop {
            CleanUpStop::Cancellation => {
                let cancelled = client
                    .call("run.cancel", json!({"run_id": flow_run}), None)
                    .await;
                assert!(cancelled.ok, "{:?}", cancelled.error);
            }
            CleanUpStop::Withdrawn => {
                let mut store = temp.open_store();
                store
                    .append(
                        Payload::Revocation(Revocation {
                            capability: None,
                            command_id: None,
                            generation: None,
                            output_folder_id: None,
                            principal_id: Some(temp.credential().principal_id),
                            root_id: None,
                            running_flows: None,
                            schedule_id: None,
                            subject: RevocationSubject::ClientEnrollment,
                        }),
                        NOW_MS,
                    )
                    .unwrap();
                drop(store);
                release(&temp, "work");
            }
        }
        let sub_run = step_run_in(&temp, &flow_run, "nested", "running").await;
        let use_run = step_run_in(&temp, &sub_run, "use", "running").await;
        assert_eq!(
            run_of(&temp, &use_run).2,
            json!({"port": 5181, "lock": 3}),
            "{stop:?}"
        );
        release(&temp, "inner");
        assert_eq!(ended_state(&temp, &flow_run).await, "cancelled", "{stop:?}");
        assert_eq!(run_of(&temp, &sub_run).0, "succeeded", "{stop:?}");
        for step in ["use", "wrap"] {
            assert_eq!(
                settled_as(&temp, &sub_run, step),
                ("ran".to_owned(), None),
                "{stop:?}: {step}"
            );
        }
        let server_run = step_run_of(&temp, &flow_run, "server").await;
        assert_eq!(
            parentage(&temp, &server_run).2.as_deref(),
            Some("scope_end"),
            "{stop:?}"
        );
        assert_eq!(
            settled_as(&temp, &flow_run, "after"),
            ("skipped".to_owned(), Some("flow_stopped".to_owned())),
            "{stop:?}"
        );
        running.stop().await;
    }
}

/// `spec/policy/flows.md`, the flow-run caller: a hand-off is made only while its flow runs and
/// nothing has stopped it, so a detached inner step of a clean-up scope hands nothing off after a
/// cancellation or a withdrawn requester, although the scope's other inner step still runs as a
/// clean-up step. The detached step settles skipped with `flow_stopped`, the scope ends, and the
/// flow ends `cancelled` instead of waiting for its deadline.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_clean_up_scopes_detached_step_hands_nothing_off_after_a_stop() {
    for stop in [CleanUpStop::Cancellation, CleanUpStop::Withdrawn] {
        let temp = Temp::new();
        let mut store = temp.open_store();
        temp.register_root(&mut store);
        let held = work(
            "05a1",
            "held",
            &[],
            &format!("{}exit 0", wait_for(&temp, "work")),
        );
        let late = work("05a2", "late", &["port"], "exit 0");
        let tidy = work("05a3", "tidy", &["port"], "exit 0");
        let pins = vec![
            approve(&temp, &mut store, "held", &held, None),
            approve(&temp, &mut store, "late", &late, None),
            approve(&temp, &mut store, "tidy", &tidy, None),
        ];
        let block = format!(
            "steps:\n  - id: work\n    command: {{id: \"{}\"}}\n  - id: site\n    always: true\n    \
             leases: {{port: {{range: [5181, 5181]}}}}\n    steps:\n      - id: hand\n        \
             command: {{id: \"{}\"}}\n        inputs: {{port: {{lease: port}}}}\n        \
             detach: {{dedupe_key: {{lease: port}}, max_live: 1, max_per_day: 5}}\n      - id: \
             tidy\n        command: {{id: \"{}\"}}\n        inputs: {{port: {{lease: port}}}}\n",
            child_id("05a1"),
            child_id("05a2"),
            child_id("05a3"),
        );
        approve(
            &temp,
            &mut store,
            "flow",
            &flow(FLOW, "tidied", OUTLASTING_SECONDS, "", &block),
            Some((
                pins,
                vec![
                    grant("work", "05a1", &[]),
                    grant("hand", "05a2", &["port"]),
                    grant("tidy", "05a3", &["port"]),
                ],
            )),
        );
        drop(store);

        let running = start(temp.config()).await.unwrap();
        let mut client = local(&temp, &running).await;
        let flow_run = request(&temp, &running, FLOW, &json!({})).await;
        step_run_in(&temp, &flow_run, "work", "running").await;
        match stop {
            CleanUpStop::Cancellation => {
                let cancelled = client
                    .call("run.cancel", json!({"run_id": flow_run}), None)
                    .await;
                assert!(cancelled.ok, "{:?}", cancelled.error);
            }
            CleanUpStop::Withdrawn => {
                let mut store = temp.open_store();
                store
                    .append(
                        Payload::Revocation(Revocation {
                            capability: None,
                            command_id: None,
                            generation: None,
                            output_folder_id: None,
                            principal_id: Some(temp.credential().principal_id),
                            root_id: None,
                            running_flows: None,
                            schedule_id: None,
                            subject: RevocationSubject::ClientEnrollment,
                        }),
                        NOW_MS,
                    )
                    .unwrap();
                drop(store);
                release(&temp, "work");
            }
        }
        let tidy_run = step_run_of(&temp, &flow_run, "tidy").await;
        assert_eq!(ended_state(&temp, &flow_run).await, "cancelled", "{stop:?}");
        assert_eq!(run_of(&temp, &tidy_run).0, "succeeded", "{stop:?}");
        assert_eq!(
            settled_as(&temp, &flow_run, "hand"),
            ("skipped".to_owned(), Some("flow_stopped".to_owned())),
            "{stop:?}"
        );
        assert_eq!(
            settled_as(&temp, &flow_run, "site"),
            ("ran".to_owned(), None),
            "{stop:?}"
        );
        let handed: i64 = db(&temp)
            .query_row(
                "SELECT COUNT(*) FROM flow_step_runs WHERE flow_run_id = ?1 AND step = 'hand'",
                [&flow_run],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(handed, 0, "{stop:?}: nothing was handed off");
        running.stop().await;
    }
}

/// `decision.skip_cleanup` reaches into a clean-up scope's sub-flow: the flow's cancellation was
/// requested already, so the sub-flow's step in flight is left to its run, and the sub-flow's
/// clean-up step, not yet claimed, settles skipped by the person; the scope then ends, stopping
/// its service.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn skipping_clean_up_steps_reaches_a_clean_up_scopes_sub_flow() {
    let temp = Temp::new();
    let mut store = temp.open_store();
    temp.register_root(&mut store);
    approve_scoped_sub_flow(&temp, &mut store, true);
    drop(store);

    let running = start(temp.config()).await.unwrap();
    let mut client = local(&temp, &running).await;
    let flow_run = request(&temp, &running, FLOW, &json!({})).await;
    step_run_in(&temp, &flow_run, "work", "running").await;
    let cancelled = client
        .call("run.cancel", json!({"run_id": flow_run}), None)
        .await;
    assert!(cancelled.ok, "{:?}", cancelled.error);
    let sub_run = step_run_in(&temp, &flow_run, "nested", "running").await;
    let use_run = step_run_in(&temp, &sub_run, "use", "running").await;
    let mut app = Client::connect(&running.approval_socket()).await;
    assert!(app.hello().await.ok);
    let skipped = app
        .call("decision.skip_cleanup", json!({"run_id": flow_run}), None)
        .await;
    assert!(skipped.ok, "{:?}", skipped.error);
    assert_eq!(skipped.result.unwrap()["cancel"], "already_requested");
    assert_eq!(
        settled_as(&temp, &sub_run, "wrap"),
        ("skipped".to_owned(), Some("person_skipped".to_owned()))
    );
    release(&temp, "inner");
    assert_eq!(ended_state(&temp, &flow_run).await, "cancelled");
    assert_eq!(run_of(&temp, &use_run).0, "succeeded");
    let server_run = step_run_of(&temp, &flow_run, "server").await;
    assert_eq!(
        parentage(&temp, &server_run).2.as_deref(),
        Some("scope_end")
    );
    running.stop().await;
}

#[cfg(test)]
mod items {
    use super::*;

    /// A flow file with `max_parallel` set in its frontmatter.
    pub fn parallel(bytes: &[u8], max_parallel: u32) -> Vec<u8> {
        String::from_utf8(bytes.to_vec())
            .unwrap()
            .replacen(
                "\n---\n",
                &format!("\nmax_parallel: {max_parallel}\n---\n"),
                1,
            )
            .into_bytes()
    }

    /// The integers of each lease of the flow's run `flow_run_id`, by the scope item holding them.
    pub fn leases_by_item(temp: &Temp, flow_run_id: &str) -> Vec<(String, String, i64)> {
        let db = db(temp);
        let mut statement = db
            .prepare(
                "SELECT items_json, name, value FROM flow_leases WHERE flow_run_id = ?1
                 ORDER BY items_json, name",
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

    /// The step runs of `step` in the flow's run, each with its items path and its run's state, in
    /// the order they were requested.
    pub fn runs_of_step(
        temp: &Temp,
        flow_run_id: &str,
        step: &str,
    ) -> Vec<(String, String, String)> {
        let db = db(temp);
        let mut statement = db
            .prepare(
                "SELECT s.run_id, s.items_json, r.state FROM flow_step_runs s
                 JOIN runs r ON r.run_id = s.run_id
                 WHERE s.flow_run_id = ?1 AND s.step = ?2 ORDER BY r.rowid",
            )
            .unwrap();
        statement
            .query_map([flow_run_id, step], |row| {
                Ok((row.get(0)?, row.get(1)?, row.get(2)?))
            })
            .unwrap()
            .collect::<Result<_, _>>()
            .unwrap()
    }

    /// How many of `runs` are past their boundary and haven't ended.
    pub fn live(runs: &[(String, String, String)]) -> usize {
        runs.iter()
            .filter(|(_, _, state)| matches!(state.as_str(), "starting" | "running"))
            .count()
    }
}

use items::*;

/// A weekly evaluation: a scope over the week's splits, one at a time, leases a port and a
/// profile slot for each split, starts a server bound to them, waits for it to report ready,
/// and tests each of the split's cases two at a time against it, while the tests' shared
/// `exclusive` name keeps any two from running at once; each split then scores its cases, and a
/// later step collects the scores. Each split's server stops once its tests and score settled,
/// which releases its leases, so the next split takes the same integers; every binding reads its
/// own split's item, readiness value and leases (`spec/format/flows.md`, fan-out and scopes and
/// services; `spec/results/flows.md`, services and leases).
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_weekly_evaluation_runs_each_split_in_its_own_scope_item() {
    use overcoil_protocol::ops::WaitingOn;
    let temp = Temp::new();
    let mut store = temp.open_store();
    temp.register_root(&mut store);
    let server = outlasting(command(
        "0601",
        "server",
        "lifetime: service\ntimeout_seconds: 60\nready_timeout_seconds: 30\nparams:\n  - name: \
         port\n    type: integer\n  - name: slot\n    type: integer\nready:\n  type: object\n  \
         required: [port, slot]\n  properties:\n    port: {type: integer, minimum: 5181, maximum: \
         5190}\n    slot: {type: integer, minimum: 2, maximum: 8}\n",
        "printf '{\"port\":%s,\"slot\":%s}' \"$OC_PORT\" \"$OC_SLOT\" > \"$OC_READY.tmp\"; mv \
         \"$OC_READY.tmp\" \"$OC_READY\"; exec /bin/sleep 3600",
    ));
    let go = file(&temp, "go");
    let test = outlasting(command(
        "0602",
        "test",
        "timeout_seconds: 60\nexclusive: [evaluation_browser]\nparams:\n  - name: split\n    \
         type: text\n  - name: case\n    type: text\n  - name: port\n    type: integer\n  - \
         name: slot\n    type: integer\noutputs:\n  type: object\n  required: [case]\n  \
         properties:\n    case: {type: string, maxLength: 8}\n",
        &format!(
            "while [ ! -e '{}'-\"$OC_SPLIT\"-\"$OC_CASE\" ]; do /bin/sleep 0.01; done; printf \
             '{{\"overcoil_result\":3,\"status\":\"complete\",\"summary\":\"tested\",\"outputs\":\
             {{\"case\":\"%s\"}}}}' \"$OC_CASE\" > \"$OC_RESULT\"",
            go.display()
        ),
    ));
    let score = command(
        "0603",
        "score",
        "timeout_seconds: 30\nparams:\n  - name: split\n    type: text\n  - name: cases\n    \
         type: json\n    schema: {type: array, maxItems: 4, items: {type: string, maxLength: \
         8}}\noutputs:\n  type: object\n  required: [split]\n  properties:\n    split: {type: \
         string, maxLength: 8}\n",
        "printf '{\"overcoil_result\":3,\"status\":\"complete\",\"summary\":\"scored\",\"outputs\":\
         {\"split\":\"%s\"}}' \"$OC_SPLIT\" > \"$OC_RESULT\"",
    );
    let report = command(
        "0604",
        "report",
        "timeout_seconds: 30\nparams:\n  - name: splits\n    type: json\n    schema: {type: \
         array, maxItems: 4, items: {type: string, maxLength: 8}}\n",
        "exit 0",
    );
    let pins = vec![
        approve(&temp, &mut store, "server", &server, None),
        approve(&temp, &mut store, "test", &test, None),
        approve(&temp, &mut store, "score", &score, None),
        approve(&temp, &mut store, "report", &report, None),
    ];
    let block = format!(
        "steps:\n  - id: splits\n    for_each: {{over: {{input: splits}}, as: split, max_items: 4, \
         max_parallel: 1}}\n    leases: {{port: {{range: [5181, 5190]}}, slot: {{range: [2, \
         8]}}}}\n    services:\n      - id: server\n        command: {{id: \"{}\"}}\n        \
         inputs: {{port: {{lease: port}}, slot: {{lease: slot}}}}\n    steps:\n      - id: test\n        \
         for_each: {{over: {{each: split, path: /cases}}, as: case, max_items: 4, max_parallel: \
         2}}\n        command: {{id: \"{}\"}}\n        inputs: {{split: {{each: split, path: \
         /name}}, case: {{each: case, path: \"\"}}, port: {{service: server, ready: /port}}, \
         slot: {{service: server, ready: /slot}}}}\n      - id: score\n        command: {{id: \
         \"{}\"}}\n        inputs: {{split: {{each: split, path: /name}}, cases: {{from: test, \
         collect: /case}}}}\n  - id: report\n    command: {{id: \"{}\"}}\n    inputs: {{splits: \
         {{from: score, collect: /split}}}}\noutputs:\n  scored: {{from: score, collect: \
         /split}}\n",
        child_id("0601"),
        child_id("0602"),
        child_id("0603"),
        child_id("0604"),
    );
    approve(
        &temp,
        &mut store,
        "flow",
        &parallel(
            &flow(
                FLOW,
                "weekly",
                OUTLASTING_SECONDS,
                "  - name: splits\n    type: json\n    schema:\n      type: array\n      maxItems: 4\n      \
             items:\n        type: object\n        required: [name, cases]\n        properties:\n          \
             name: {type: string, maxLength: 8}\n          cases: {type: array, maxItems: 4, \
             items: {type: string, maxLength: 8}}\n",
                &block,
            ),
            4,
        ),
        Some((
            pins,
            vec![
                grant("server", "0601", &["port", "slot"]),
                grant("test", "0602", &["split", "case", "port", "slot"]),
                grant("score", "0603", &["split", "cases"]),
                grant("report", "0604", &["splits"]),
            ],
        )),
    );
    drop(store);

    let running = start(temp.config()).await.unwrap();
    let mut client = local(&temp, &running).await;
    let flow_run = request(
        &temp,
        &running,
        FLOW,
        &json!({"splits": [{"name": "a", "cases": ["x", "y"]}, {"name": "b", "cases": ["z"]}]}),
    )
    .await;
    // Each test run in turn: it runs alone, under its split's one live server, and a second
    // case of its split waits behind it for the shared name rather than for a place under the
    // fan-out's `max_parallel`.
    let mut released: Vec<String> = Vec::new();
    for (split, waits_behind) in [("a", true), ("a", false), ("b", false)] {
        let (tested, items) = once("a test running", || {
            runs_of_step(&temp, &flow_run, "test")
                .into_iter()
                .find(|(run_id, _, state)| state == "running" && !released.contains(run_id))
                .map(|(run_id, items, _)| (run_id, items))
        })
        .await;
        released.push(tested.clone());
        assert_eq!(live(&runs_of_step(&temp, &flow_run, "test")), 1, "{items}");
        assert_eq!(
            live(&runs_of_step(&temp, &flow_run, "server")),
            1,
            "{items}"
        );
        let inputs = run_of(&temp, &tested).2;
        assert_eq!(
            (&inputs["split"], &inputs["port"], &inputs["slot"]),
            (&json!(split), &json!(5181), &json!(2)),
            "{items}"
        );
        if waits_behind {
            let rows = rows_once(&mut client, &flow_run, |rows| {
                rows.iter().any(|row| {
                    row.step == "test"
                        && row.items == [0, 1]
                        && row
                            .waiting
                            .as_ref()
                            .is_some_and(|w| w.on == WaitingOn::RunAhead)
                })
            })
            .await;
            let queued = rows
                .iter()
                .find(|row| row.step == "test" && row.items == [0, 1])
                .unwrap();
            assert_eq!(
                queued.waiting.as_ref().unwrap().run_ids,
                std::slice::from_ref(&tested),
                "the second case waits behind the first for the shared name"
            );
        }
        release(
            &temp,
            &format!("go-{split}-{}", inputs["case"].as_str().unwrap()),
        );
    }
    let ended = client.wait_for_run(&flow_run).await;
    assert_eq!(ended["state"], "succeeded", "{ended:?}");

    // One split at a time: the second split's server was requested after the first one's
    // ended, with the same integers its leases freed.
    let servers = runs_of_step(&temp, &flow_run, "server");
    assert_eq!(
        servers
            .iter()
            .map(|(run_id, items, state)| (items.as_str(), state.as_str(), run_of(&temp, run_id).2))
            .collect::<Vec<_>>(),
        [
            ("[0]", "succeeded", json!({"port": 5181, "slot": 2})),
            ("[1]", "succeeded", json!({"port": 5181, "slot": 2})),
        ]
    );
    assert!(ended_at(&temp, &servers[0].0) <= run_of(&temp, &servers[1].0).1);
    for (run_id, _, _) in &servers {
        assert_eq!(parentage(&temp, run_id).2.as_deref(), Some("scope_end"));
    }
    // Each test binds its own split, case and server's readiness values.
    let tests: Vec<(String, Value)> = runs_of_step(&temp, &flow_run, "test")
        .into_iter()
        .map(|(run_id, items, _)| (items, run_of(&temp, &run_id).2))
        .collect();
    let mut tests = tests;
    tests.sort_by(|a, b| a.0.cmp(&b.0));
    assert_eq!(
        tests,
        [
            (
                "[0,0]".to_owned(),
                json!({"split": "a", "case": "x", "port": 5181, "slot": 2})
            ),
            (
                "[0,1]".to_owned(),
                json!({"split": "a", "case": "y", "port": 5181, "slot": 2})
            ),
            (
                "[1,0]".to_owned(),
                json!({"split": "b", "case": "z", "port": 5181, "slot": 2})
            ),
        ]
    );
    // No two tests ran at once.
    let mut spans: Vec<(i64, i64)> = runs_of_step(&temp, &flow_run, "test")
        .iter()
        .map(|(run_id, _, _)| {
            let started: i64 = db(&temp)
                .query_row(
                    "SELECT started_at FROM runs WHERE run_id = ?1",
                    [run_id],
                    |row| row.get(0),
                )
                .unwrap();
            (started, ended_at(&temp, run_id))
        })
        .collect();
    spans.sort_unstable();
    assert!(
        spans.windows(2).all(|pair| pair[0].1 <= pair[1].0),
        "{spans:?}"
    );
    // Each split scores its own cases, and the later step collects the scores.
    let scores: Vec<Value> = runs_of_step(&temp, &flow_run, "score")
        .iter()
        .map(|(run_id, _, _)| run_of(&temp, run_id).2)
        .collect();
    assert_eq!(
        scores,
        [
            json!({"split": "a", "cases": ["x", "y"]}),
            json!({"split": "b", "cases": ["z"]})
        ]
    );
    let report = step_run_in(&temp, &flow_run, "report", "succeeded").await;
    assert_eq!(run_of(&temp, &report).2, json!({"splits": ["a", "b"]}));
    let result = flow_result(&temp, &flow_run);
    assert_eq!(result["outputs"], json!({"scored": ["a", "b"]}));
    assert_eq!(
        result["steps"]["test"]["items"]
            .as_array()
            .unwrap()
            .iter()
            .map(|item| item["items"].as_array().unwrap().len())
            .collect::<Vec<_>>(),
        [2, 1]
    );
    assert_eq!(
        result["steps"]["server"]["items"][1]["run_state"],
        "succeeded"
    );
    assert_eq!(result["steps"]["splits"]["settled"], "ran");
    assert!(leases(&temp).is_empty(), "every split released its leases");
    let rows = rows_once(&mut client, &flow_run, |_| true).await;
    assert_eq!(
        rows.iter()
            .filter(|row| row.step == "test")
            .map(|row| (row.items.clone(), row.fans_out))
            .collect::<Vec<_>>(),
        [
            (vec![0], true),
            (vec![0, 0], false),
            (vec![0, 1], false),
            (vec![1], true),
            (vec![1, 0], false),
        ]
    );
    running.stop().await;
}

/// Items of a fan-out scope live at once each hold integers no other live item holds under the
/// same name, and each item's services stop, and its leases are released, when its own inner
/// steps settle, while another item goes on holding its own.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_fan_out_scopes_live_items_hold_distinct_leases_and_end_apart() {
    let temp = Temp::new();
    let mut store = temp.open_store();
    temp.register_root(&mut store);
    let server = service(
        "0611",
        "server",
        "  - name: port\n    type: integer\n",
        SERVING,
        "printf '{\"port\":%s}' \"$OC_PORT\" > \"$OC_READY.tmp\"; mv \"$OC_READY.tmp\" \
         \"$OC_READY\"; exec /bin/sleep 3600",
    );
    let go = file(&temp, "go");
    let check = outlasting(command(
        "0612",
        "check",
        "timeout_seconds: 60\nparams:\n  - name: port\n    type: integer\n",
        &format!(
            "while [ ! -e '{}'-\"$OC_PORT\" ]; do /bin/sleep 0.01; done; exit 0",
            go.display()
        ),
    ));
    let pins = vec![
        approve(&temp, &mut store, "server", &server, None),
        approve(&temp, &mut store, "check", &check, None),
    ];
    let block = format!(
        "steps:\n  - id: sites\n    for_each: {{over: {{literal: [a, b]}}, as: \
         site, max_items: 2, max_parallel: 2}}\n    leases: {{port: {{range: [5181, 5190]}}}}\n    \
         services:\n      - id: server\n        command: {{id: \"{}\"}}\n        inputs: {{port: \
         {{lease: port}}}}\n    steps:\n      - id: check\n        command: {{id: \"{}\"}}\n        \
         inputs: {{port: {{service: server, ready: /port}}}}\n",
        child_id("0611"),
        child_id("0612"),
    );
    approve(
        &temp,
        &mut store,
        "flow",
        &parallel(&flow(FLOW, "sites", OUTLASTING_SECONDS, "", &block), 2),
        Some((
            pins,
            vec![
                grant("server", "0611", &["port"]),
                grant("check", "0612", &["port"]),
            ],
        )),
    );
    drop(store);

    let running = start(temp.config()).await.unwrap();
    let mut client = local(&temp, &running).await;
    let flow_run = request(&temp, &running, FLOW, &json!({})).await;
    let both = once("both sites checking", || {
        let checks = runs_of_step(&temp, &flow_run, "check");
        Some(checks).filter(|checks| live(checks) == 2)
    })
    .await;
    assert_eq!(
        leases_by_item(&temp, &flow_run),
        [
            ("[0]".to_owned(), "port".to_owned(), 5181),
            ("[1]".to_owned(), "port".to_owned(), 5182),
        ]
    );
    // The items' checks are requested in whichever order their servers reported ready, so they
    // are compared in item order.
    let mut ports: Vec<(String, Value)> = both
        .iter()
        .map(|(run_id, items, _)| (items.clone(), run_of(&temp, run_id).2["port"].clone()))
        .collect();
    ports.sort_by(|a, b| a.0.cmp(&b.0));
    assert_eq!(
        ports,
        [
            ("[0]".to_owned(), json!(5181)),
            ("[1]".to_owned(), json!(5182))
        ]
    );
    // The first site's check settles: its server stops and its lease is released, while the
    // second site's goes on.
    release(&temp, "go-5181");
    let servers = runs_of_step(&temp, &flow_run, "server");
    let first = servers
        .iter()
        .find(|(_, items, _)| items == "[0]")
        .unwrap()
        .0
        .clone();
    let second = servers
        .iter()
        .find(|(_, items, _)| items == "[1]")
        .unwrap()
        .0
        .clone();
    assert_eq!(ended_state(&temp, &first).await, "succeeded");
    assert_eq!(parentage(&temp, &first).2.as_deref(), Some("scope_end"));
    once("the first site's lease released", || {
        Some(()).filter(|()| {
            leases_by_item(&temp, &flow_run) == [("[1]".to_owned(), "port".to_owned(), 5182)]
        })
    })
    .await;
    assert_eq!(run_of(&temp, &second).0, "running");
    release(&temp, "go-5182");
    let ended = client.wait_for_run(&flow_run).await;
    assert_eq!(ended["state"], "succeeded", "{ended:?}");
    assert!(leases(&temp).is_empty());
    running.stop().await;
}

/// `ARCHITECTURE.md` §10.2: a fan-out scope whose list is longer than its `max_items` fails without
/// running any item: no lease is taken and no service or inner step starts.
#[tokio::test]
async fn a_fan_out_scope_over_its_maximum_runs_no_item() {
    let temp = Temp::new();
    let mut store = temp.open_store();
    temp.register_root(&mut store);
    let server = service(
        "0621",
        "server",
        "",
        SERVING,
        &format!("{REPORT_READY}exec /bin/sleep 3600"),
    );
    let inner = work("0622", "inner", &[], "exit 0");
    let pins = vec![
        approve(&temp, &mut store, "server", &server, None),
        approve(&temp, &mut store, "inner", &inner, None),
    ];
    let block = format!(
        "steps:\n  - id: sites\n    for_each: {{over: {{literal: [a, b, c]}}, as: site, max_items: \
         2}}\n    leases: {{port: {{range: [5181, 5190]}}}}\n    services:\n      - id: server\n        \
         command: {{id: \"{}\"}}\n    steps:\n      - id: inner\n        command: {{id: \"{}\"}}\n",
        child_id("0621"),
        child_id("0622"),
    );
    approve(
        &temp,
        &mut store,
        "flow",
        &flow(FLOW, "too-many", OUTLASTING_SECONDS, "", &block),
        Some((
            pins,
            vec![grant("server", "0621", &[]), grant("inner", "0622", &[])],
        )),
    );
    drop(store);

    let running = start(temp.config()).await.unwrap();
    let mut client = local(&temp, &running).await;
    let flow_run = request(&temp, &running, FLOW, &json!({})).await;
    let ended = client.wait_for_run(&flow_run).await;
    assert_eq!(ended["state"], "failed", "{ended:?}");
    assert_eq!(
        settled_as(&temp, &flow_run, "sites"),
        ("refused".to_owned(), Some("too_many_items".to_owned()))
    );
    let rows: i64 = db(&temp)
        .query_row(
            "SELECT count(*) FROM flow_steps WHERE flow_run_id = ?1",
            [&flow_run],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(rows, 1, "no item, service or inner step began");
    assert!(runs_of_step(&temp, &flow_run, "server").is_empty());
    assert!(runs_of_step(&temp, &flow_run, "inner").is_empty());
    assert!(leases(&temp).is_empty());
    let result = flow_result(&temp, &flow_run);
    assert_eq!(result["steps"]["sites"]["items"], Value::Null);
    assert_eq!(result["steps"]["inner"]["settled"], "skipped");
    running.stop().await;
}

#[cfg(test)]
mod sites {
    use super::*;

    /// Approves [`FLOW`]: the step `work`, which waits for the file `work`, then the scope `sites`
    /// over the sites `a` and `b`, one at a time, each leasing a port, starting the service `server`
    /// and running the inner step `check`, which waits for the file `check-<site>`, then the
    /// clean-up inner step `wrap`. With `cleanup`, the scope itself is a clean-up step. The flow's
    /// deadline is one no test reaches.
    pub fn approve_sites(temp: &Temp, store: &mut Store, cleanup: bool) {
        approve_sites_within(temp, store, cleanup, OUTLASTING_SECONDS);
    }

    /// Approves [`FLOW`] as [`approve_sites`] does, its deadline `timeout_seconds`.
    pub fn approve_sites_within(
        temp: &Temp,
        store: &mut Store,
        cleanup: bool,
        timeout_seconds: u32,
    ) {
        let held = work(
            "0631",
            "held",
            &[],
            &format!("{}exit 0", wait_for(temp, "work")),
        );
        let server = service(
            "0632",
            "server",
            "",
            SERVING,
            &format!("{REPORT_READY}exec /bin/sleep 3600"),
        );
        let check = outlasting(command(
            "0633",
            "check",
            "timeout_seconds: 60\nparams:\n  - name: site\n    type: text\n",
            &format!(
                "while [ ! -e '{}'-\"$OC_SITE\" ]; do /bin/sleep 0.01; done; exit 0",
                file(temp, "check").display()
            ),
        ));
        let wrap = work("0634", "wrap", &[], "exit 0");
        let pins = vec![
            approve(temp, store, "held", &held, None),
            approve(temp, store, "server", &server, None),
            approve(temp, store, "check", &check, None),
            approve(temp, store, "wrap", &wrap, None),
        ];
        let block = format!(
            "steps:\n  - id: work\n    command: {{id: \"{}\"}}\n  - id: sites\n{}    for_each: {{over: \
             {{literal: [a, b]}}, as: site, max_items: 2}}\n    leases: {{port: {{range: [5181, \
             5190]}}}}\n    services:\n      - id: server\n        command: {{id: \"{}\"}}\n    \
             steps:\n      - id: check\n        command: {{id: \"{}\"}}\n        inputs: {{site: \
             {{each: site, path: \"\"}}}}\n      - id: wrap\n        always: true\n        command: \
             {{id: \"{}\"}}\n",
            child_id("0631"),
            if cleanup {
                "    always: true\n"
            } else {
                "    needs: []\n"
            },
            child_id("0632"),
            child_id("0633"),
            child_id("0634"),
        );
        approve(
            temp,
            store,
            "flow",
            &parallel(&flow(FLOW, "sites", timeout_seconds, "", &block), 2),
            Some((
                pins,
                vec![
                    grant("work", "0631", &[]),
                    grant("server", "0632", &[]),
                    grant("check", "0633", &["site"]),
                    grant("wrap", "0634", &[]),
                ],
            )),
        );
    }

    /// The settlement and reason of the instance of `step` at the items path `items`.
    pub fn settled_at(
        temp: &Temp,
        flow_run_id: &str,
        step: &str,
        items: &str,
    ) -> (String, Option<String>) {
        db(temp)
            .query_row(
                "SELECT settled, reason FROM flow_steps
                 WHERE flow_run_id = ?1 AND step = ?2 AND items_json = ?3",
                [flow_run_id, step, items],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .unwrap_or_else(|_| panic!("no instance of {step} at {items}"))
    }

    /// Whether the instance of `step` at the items path `items` settled failed.
    pub fn failed_at(temp: &Temp, flow_run_id: &str, step: &str, items: &str) -> bool {
        db(temp)
            .query_row(
                "SELECT failed FROM flow_steps
                 WHERE flow_run_id = ?1 AND step = ?2 AND items_json = ?3",
                [flow_run_id, step, items],
                |row| row.get::<_, Option<bool>>(0),
            )
            .unwrap_or_else(|_| panic!("no instance of {step} at {items}"))
            .unwrap_or_else(|| panic!("{step} at {items} hasn't settled"))
    }
}

use sites::*;

/// A clean-up scope with `for_each` runs each of its items after a cancellation, as a clean-up
/// step does: each item starts its service, runs its inner steps and stops its service at its
/// own end, one item at a time; the flow ends `cancelled`.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_clean_up_fan_out_scope_runs_each_item_after_a_cancellation() {
    let temp = Temp::new();
    let mut store = temp.open_store();
    temp.register_root(&mut store);
    approve_sites(&temp, &mut store, true);
    drop(store);

    let running = start(temp.config()).await.unwrap();
    let mut client = local(&temp, &running).await;
    let flow_run = request(&temp, &running, FLOW, &json!({})).await;
    step_run_in(&temp, &flow_run, "work", "running").await;
    let cancelled = client
        .call("run.cancel", json!({"run_id": flow_run}), None)
        .await;
    assert!(cancelled.ok, "{:?}", cancelled.error);
    release(&temp, "check-a");
    release(&temp, "check-b");
    let ended = client.wait_for_run(&flow_run).await;
    assert_eq!(ended["state"], "cancelled");
    let servers = runs_of_step(&temp, &flow_run, "server");
    assert_eq!(
        servers
            .iter()
            .map(|(_, items, state)| (items.as_str(), state.as_str()))
            .collect::<Vec<_>>(),
        [("[0]", "succeeded"), ("[1]", "succeeded")]
    );
    assert!(ended_at(&temp, &servers[0].0) <= run_of(&temp, &servers[1].0).1);
    for (items, site) in [("[0]", "a"), ("[1]", "b")] {
        let checks = runs_of_step(&temp, &flow_run, "check");
        let (run_id, _, state) = checks.iter().find(|(_, at, _)| at == items).unwrap();
        assert_eq!(state, "succeeded");
        assert_eq!(run_of(&temp, run_id).2, json!({"site": site}));
        assert_eq!(
            settled_at(&temp, &flow_run, "wrap", items),
            ("ran".to_owned(), None)
        );
    }
    assert!(leases(&temp).is_empty());
    running.stop().await;
}

/// `decision.skip_cleanup` reaches a clean-up inner step of a fan-out scope in the item that
/// started, which settles skipped by the person, while its check in flight is stopped; the item
/// that hasn't started settles skipped for the stop, and its members with it.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn skipping_clean_up_steps_reaches_a_fan_out_scopes_started_item() {
    let temp = Temp::new();
    let mut store = temp.open_store();
    temp.register_root(&mut store);
    approve_sites(&temp, &mut store, false);
    drop(store);

    let running = start(temp.config()).await.unwrap();
    let flow_run = request(&temp, &running, FLOW, &json!({})).await;
    let check_run = step_run_in(&temp, &flow_run, "check", "running").await;
    let mut app = Client::connect(&running.approval_socket()).await;
    assert!(app.hello().await.ok);
    let skipped = app
        .call("decision.skip_cleanup", json!({"run_id": flow_run}), None)
        .await;
    assert!(skipped.ok, "{:?}", skipped.error);
    let skipped = skipped.result.unwrap();
    assert_eq!(skipped["cancel"], "requested");
    assert_eq!(skipped["skipped"], json!(["wrap"]));
    assert_eq!(ended_state(&temp, &flow_run).await, "cancelled");
    assert_eq!(run_of(&temp, &check_run).0, "cancelled");
    assert_eq!(
        settled_at(&temp, &flow_run, "wrap", "[0]"),
        ("skipped".to_owned(), Some("person_skipped".to_owned()))
    );
    assert_eq!(
        settled_at(&temp, &flow_run, "sites", "[1]"),
        ("skipped".to_owned(), Some("flow_stopped".to_owned()))
    );
    for member in ["server", "check", "wrap"] {
        assert_eq!(
            settled_at(&temp, &flow_run, member, "[1]"),
            ("skipped".to_owned(), Some("flow_stopped".to_owned())),
            "{member}"
        );
    }
    assert_eq!(runs_of_step(&temp, &flow_run, "server").len(), 1);
    assert!(leases(&temp).is_empty());
    running.stop().await;
}

/// `ARCHITECTURE.md` §10.2: a restart never replays a step. A flow whose fan-out scope's first item had
/// its service and inner step running ends `interrupted_unknown` with those runs so; the item
/// after it never starts, and the first item's lease is released with the flow's end. The flow
/// result reports the scope, its service and its inner step as `ran`, since the scope's list was
/// read, with the first item's runs `interrupted_unknown` and the second item skipped; the
/// scope's rows read the same: its row as a whole and its first item `ran` and failed, as what
/// they hold did, and its second item, in which nothing began, skipped.
#[tokio::test]
async fn a_restart_ends_a_flow_whose_scope_item_was_running() {
    let temp = Temp::new();
    let mut store = temp.open_store();
    temp.register_root(&mut store);
    approve_sites(&temp, &mut store, false);
    drop(store);

    let running = start(temp.config()).await.unwrap();
    let flow_run = request(&temp, &running, FLOW, &json!({})).await;
    let server_run = step_run_in(&temp, &flow_run, "server", "running").await;
    ready_of(&temp, &server_run).await;
    let check_run = step_run_in(&temp, &flow_run, "check", "running").await;
    assert_eq!(
        leases_by_item(&temp, &flow_run),
        [("[0]".to_owned(), "port".to_owned(), 5181)]
    );
    running.stop().await;

    let running = start(temp.config()).await.unwrap();
    let mut client = local(&temp, &running).await;
    let ended = client.wait_for_run(&flow_run).await;
    assert_eq!(ended["state"], "interrupted_unknown");
    assert_eq!(run_of(&temp, &server_run).0, "interrupted_unknown");
    assert_eq!(run_of(&temp, &check_run).0, "interrupted_unknown");
    let result = flow_result(&temp, &flow_run);
    assert_eq!(result["state"], "interrupted_unknown");
    let settled = |value: &Value| (value["settled"].clone(), value["failed"].clone());
    let ran = (Value::from("ran"), Value::from(true));
    let skipped = (Value::from("skipped"), Value::from(false));
    for step in ["sites", "server", "check"] {
        let reported = &result["steps"][step];
        assert_eq!(settled(reported), ran, "{step}");
        assert_eq!(settled(&reported["items"][0]), ran, "{step}");
        assert_eq!(settled(&reported["items"][1]), skipped, "{step}");
    }
    for step in ["server", "check"] {
        assert_eq!(
            result["steps"][step]["items"][0]["run_state"], "interrupted_unknown",
            "{step}"
        );
    }
    for items in ["[]", "[0]"] {
        assert_eq!(
            settled_at(&temp, &flow_run, "sites", items),
            ("ran".to_owned(), None),
            "{items}"
        );
        assert!(failed_at(&temp, &flow_run, "sites", items), "{items}");
    }
    assert_eq!(
        settled_at(&temp, &flow_run, "sites", "[1]"),
        ("skipped".to_owned(), Some("flow_interrupted".to_owned()))
    );
    assert_eq!(runs_of_step(&temp, &flow_run, "server").len(), 1);
    assert!(
        leases(&temp).is_empty(),
        "the flow's end released its lease"
    );
    running.stop().await;
}

/// The flow's deadline while the first item of the fan-out scope `sites` runs its service and its
/// inner step, and the step `work` beside it runs: the deadline stops each run, and the scope
/// settles from what it holds once they end, as a restart settles it. Its row as a whole and its
/// first item `ran` and failed, as what they hold did; its clean-up inner step, which no deadline
/// leaves to run, is skipped with `flow_deadline`; and its second item, which holds no row, is
/// skipped with `flow_deadline` too, as are its members. `run.steps` reads the rows as the flow
/// result reports them, and the flow's end releases the lease.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_deadline_settles_a_scope_from_what_it_holds() {
    let temp = Temp::new();
    let mut store = temp.open_store();
    temp.register_root(&mut store);
    approve_sites_within(&temp, &mut store, false, 60);
    drop(store);

    let clock = Arc::new(FakeClock(AtomicI64::new(NOW_MS)));
    let running = start(temp.config_with(FakeVerifier::accepting(), clock.clone()))
        .await
        .unwrap();
    let mut client = local(&temp, &running).await;
    let flow_run = request(&temp, &running, FLOW, &json!({})).await;
    step_run_in(&temp, &flow_run, "work", "running").await;
    let server_run = step_run_in(&temp, &flow_run, "server", "running").await;
    ready_of(&temp, &server_run).await;
    let check_run = step_run_in(&temp, &flow_run, "check", "running").await;
    clock.0.fetch_add(61_000, Ordering::SeqCst);
    assert_eq!(client.wait_for_run(&flow_run).await["state"], "timed_out");
    assert_eq!(run_of(&temp, &check_run).0, "timed_out");
    assert_eq!(
        parentage(&temp, &server_run).2.as_deref(),
        Some("flow_deadline")
    );
    let ran = |failed: bool| ("ran".to_owned(), None, Some(failed));
    let deadline = || {
        (
            "skipped".to_owned(),
            Some("flow_deadline".to_owned()),
            Some(false),
        )
    };
    let expected = [
        ("work", vec![], ran(true)),
        ("sites", vec![], ran(true)),
        ("sites", vec![0], ran(true)),
        ("sites", vec![1], deadline()),
        ("server", vec![0], ran(true)),
        ("server", vec![1], deadline()),
        ("check", vec![0], ran(true)),
        ("check", vec![1], deadline()),
        ("wrap", vec![0], deadline()),
        ("wrap", vec![1], deadline()),
    ];
    let rows = rows_once(&mut client, &flow_run, |_| true).await;
    rows_as_reported(&rows, &flow_result(&temp, &flow_run), &expected);
    assert!(
        leases(&temp).is_empty(),
        "the flow's end released its lease"
    );
    running.stop().await;
}

/// A service's `stop_grace_seconds` holds at its flow's deadline, where no clean-up step runs:
/// the service traps `SIGTERM` and takes 3 seconds to stop what it started, longer than the
/// 2 seconds every other run has, so its handler finishes, leaves its mark and exits with its own
/// code instead of being forced with `SIGKILL` (`spec/environment/baseline.md`, Stopping a run).
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_services_stop_grace_lets_it_stop_what_it_started_at_the_deadline() {
    let temp = Temp::new();
    let mut store = temp.open_store();
    temp.register_root(&mut store);
    let stopped = file(&temp, "stopped");
    let server = outlasting(command(
        "0661",
        "server",
        "lifetime: service\ntimeout_seconds: 60\nstop_grace_seconds: 30\nready:\n  type: object\n  \
         required: [port]\n  properties:\n    port: {type: integer, minimum: 5181, maximum: 5190}\n",
        &format!(
            "trap '/bin/sleep 3; : > \"{}\"; exit 0' TERM; {REPORT_READY}\
             while :; do /bin/sleep 0.05; done",
            stopped.display()
        ),
    ));
    let inner = work(
        "0662",
        "inner",
        &[],
        &format!("{}exit 0", wait_for(&temp, "inner")),
    );
    let pins = vec![
        approve(&temp, &mut store, "server", &server, None),
        approve(&temp, &mut store, "inner", &inner, None),
    ];
    let block = format!(
        "steps:\n  - id: site\n    services:\n      - id: server\n        command: {{id: \"{}\"}}\n    \
         steps:\n      - id: inner\n        command: {{id: \"{}\"}}\n",
        child_id("0661"),
        child_id("0662"),
    );
    approve(
        &temp,
        &mut store,
        "flow",
        &flow(FLOW, "graced", 60, "", &block),
        Some((
            pins,
            vec![grant("server", "0661", &[]), grant("inner", "0662", &[])],
        )),
    );
    drop(store);

    let clock = Arc::new(FakeClock(AtomicI64::new(NOW_MS)));
    let running = start(temp.config_with(FakeVerifier::accepting(), clock.clone()))
        .await
        .unwrap();
    let mut client = local(&temp, &running).await;
    let flow_run = request(&temp, &running, FLOW, &json!({})).await;
    let server_run = step_run_in(&temp, &flow_run, "server", "running").await;
    ready_of(&temp, &server_run).await;
    step_run_in(&temp, &flow_run, "inner", "running").await;
    clock.0.fetch_add(61_000, Ordering::SeqCst);
    assert_eq!(client.wait_for_run(&flow_run).await["state"], "timed_out");
    assert_eq!(run_of(&temp, &server_run).0, "timed_out");
    assert_eq!(
        parentage(&temp, &server_run).2.as_deref(),
        Some("flow_deadline")
    );
    let outcome: (Option<i64>, Option<String>) = db(&temp)
        .query_row(
            "SELECT exit_code, signal FROM runs WHERE run_id = ?1",
            [&server_run],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .unwrap();
    assert_eq!(outcome, (Some(0), None), "the handler was not forced");
    assert!(stopped.exists(), "the handler finished its stop");
    running.stop().await;
}

/// Person steps inside a fan-out scope act in each item: an offering inner step makes one offer
/// per scope item, under the item's index, and a waiting inner step parks in each item, which
/// `decision.answer_wait` names by the scope's item index; an index the scope has no item at, or
/// none, is `invalid_params` at `/params/item`.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn person_steps_in_a_fan_out_scope_act_in_each_item() {
    let temp = Temp::new();
    let mut store = temp.open_store();
    temp.register_root(&mut store);
    let ask = work("0641", "ask", &[], "exit 0");
    let give = command(
        "0642",
        "give",
        "timeout_seconds: 30\nparams:\n  - name: site\n    type: text\n",
        "exit 0",
    );
    let pins = vec![
        approve(&temp, &mut store, "ask", &ask, None),
        approve(&temp, &mut store, "give", &give, None),
    ];
    let block = format!(
        "steps:\n  - id: sites\n    for_each: {{over: {{literal: [a, b]}}, as: site, max_items: 2, \
         max_parallel: 2}}\n    steps:\n      - id: ask\n        person: wait\n        \
         wait_seconds: 600\n        command: {{id: \"{}\"}}\n      - id: give\n        needs: []\n        \
         person: offer\n        command: {{id: \"{}\"}}\n        inputs: {{site: {{each: site, path: \
         \"\"}}}}\n",
        child_id("0641"),
        child_id("0642"),
    );
    approve(
        &temp,
        &mut store,
        "flow",
        &flow(FLOW, "asking", OUTLASTING_SECONDS, "", &block),
        Some((pins, vec![grant("ask", "0641", &[])])),
    );
    drop(store);

    let running = start(temp.config()).await.unwrap();
    let mut client = local(&temp, &running).await;
    let flow_run = request(&temp, &running, FLOW, &json!({})).await;
    let parked = || {
        db(&temp)
            .query_row(
                "SELECT count(*) FROM flow_steps WHERE flow_run_id = ?1 AND step = 'ask'
                   AND lane = 'parked'",
                [&flow_run],
                |row| row.get::<_, i64>(0),
            )
            .unwrap()
    };
    let made = || -> Vec<(String, String)> {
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
    let offers = once("both items parked and offered", || {
        Some(made()).filter(|offers| parked() == 2 && offers.len() == 2)
    })
    .await;
    assert_eq!(
        offers
            .iter()
            .map(|(items, inputs)| (
                items.as_str(),
                serde_json::from_str::<Value>(inputs).unwrap()
            ))
            .collect::<Vec<_>>(),
        [("[0]", json!({"site": "a"})), ("[1]", json!({"site": "b"}))]
    );
    let mut app = Client::connect(&running.approval_socket()).await;
    assert!(app.hello().await.ok);
    for item in [json!(2), Value::Null] {
        let refused = app
            .call(
                "decision.answer_wait",
                json!({"run_id": flow_run, "step": "ask", "item": item, "answer": "skip"}),
                None,
            )
            .await;
        let error = refused.error.unwrap();
        assert_eq!(error.code, "invalid_params", "{item}");
        assert_eq!(error.field.as_deref(), Some("/params/item"), "{item}");
    }
    // The step fans out by its scope alone, so it names no scope item beside its item.
    let refused = app
        .call(
            "decision.answer_wait",
            json!({"run_id": flow_run, "step": "ask", "scope_item": 0, "item": 1, "answer": "skip"}),
            None,
        )
        .await;
    let error = refused.error.unwrap();
    assert_eq!(error.code, "invalid_params");
    assert_eq!(error.field.as_deref(), Some("/params/scope_item"));
    let skipped = app
        .call(
            "decision.answer_wait",
            json!({"run_id": flow_run, "step": "ask", "item": 1, "answer": "skip"}),
            None,
        )
        .await;
    assert!(skipped.ok, "{:?}", skipped.error);
    assert_eq!(
        settled_at(&temp, &flow_run, "ask", "[1]"),
        ("skipped".to_owned(), Some("person_skipped".to_owned()))
    );
    let opened = app
        .call(
            "decision.answer_wait",
            json!({"run_id": flow_run, "step": "ask", "item": 0, "answer": "open"}),
            None,
        )
        .await;
    assert!(opened.ok, "{:?}", opened.error);
    let step_run = opened.result.unwrap()["step_run_id"]
        .as_str()
        .unwrap()
        .to_owned();
    assert_eq!(run_of(&temp, &step_run).0, "awaiting_confirmation");
    assert_eq!(
        runs_of_step(&temp, &flow_run, "ask"),
        [(
            step_run,
            "[0]".to_owned(),
            "awaiting_confirmation".to_owned()
        )]
    );
    let cancelled = client
        .call("run.cancel", json!({"run_id": flow_run}), None)
        .await;
    assert!(cancelled.ok, "{:?}", cancelled.error);
    assert_eq!(client.wait_for_run(&flow_run).await["state"], "cancelled");
    running.stop().await;
}

/// A retried step and a `flow` step inside a fan-out scope run in each scope item: the retried
/// step's second attempt is its item's own, binding the item's site and lease, and the `flow`
/// step's sub-flow binds the item's site; each settles at the item's index. While the first item
/// holds the one integer of the range, the second waits for its lease, and `run.steps` lists a
/// row for each of its members at its index: its first inner step waiting on that lease, and the
/// step after it on that step.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_retry_and_a_sub_flow_in_a_fan_out_scope_run_in_each_item() {
    use overcoil_protocol::ops::WaitingOn;
    let temp = Temp::new();
    let mut store = temp.open_store();
    temp.register_root(&mut store);
    let tried = file(&temp, "tried");
    let flaky = command(
        "0651",
        "flaky",
        "timeout_seconds: 30\nparams:\n  - name: site\n    type: text\n  - name: port\n    \
         type: integer\n",
        &format!(
            "if [ -e '{0}'-\"$OC_SITE\" ]; then exit 0; fi; : > '{0}'-\"$OC_SITE\"; exit 1",
            tried.display()
        ),
    );
    let used = outlasting(command(
        "0652",
        "use",
        "timeout_seconds: 30\nparams:\n  - name: site\n    type: text\n",
        &format!(
            "while [ ! -e '{}'-\"$OC_SITE\" ]; do /bin/sleep 0.01; done; exit 0",
            file(&temp, "go").display()
        ),
    ));
    let used = approve(&temp, &mut store, "use", &used, None);
    let sub = approve(
        &temp,
        &mut store,
        "sub",
        &flow(
            SUB,
            "using",
            OUTLASTING_SECONDS,
            "  - {name: site, type: text}\n",
            &format!(
                "steps:\n  - id: use\n    command: {{id: \"{}\"}}\n    inputs: {{site: {{input: \
                 site}}}}\n",
                child_id("0652")
            ),
        ),
        Some((vec![used], vec![grant("use", "0652", &["site"])])),
    );
    let pins = vec![approve(&temp, &mut store, "flaky", &flaky, None), sub];
    let block = format!(
        "steps:\n  - id: sites\n    for_each: {{over: {{literal: [a, b]}}, as: site, max_items: 2, \
         max_parallel: 2}}\n    leases: {{port: {{range: [5181, 5181]}}}}\n    steps:\n      - id: \
         flaky\n        command: {{id: \"{}\"}}\n        inputs: {{site: {{each: site, path: \
         \"\"}}, port: {{lease: port}}}}\n        retry: {{attempts: 1, states: [failed]}}\n      \
         - id: nested\n        flow: {{id: \"{SUB}\"}}\n        inputs: {{site: {{each: site, \
         path: \"\"}}}}\n",
        child_id("0651"),
    );
    approve(
        &temp,
        &mut store,
        "flow",
        &parallel(&flow(FLOW, "retrying", OUTLASTING_SECONDS, "", &block), 2),
        Some((
            pins,
            vec![
                grant("flaky", "0651", &["site", "port"]),
                StepGrant {
                    command_id: SUB.to_owned(),
                    ..grant("nested", "0000", &["site"])
                },
            ],
        )),
    );
    drop(store);

    let running = start(temp.config()).await.unwrap();
    let mut client = local(&temp, &running).await;
    let flow_run = request(&temp, &running, FLOW, &json!({})).await;
    let rows = rows_once(&mut client, &flow_run, |rows| {
        rows.iter().any(|row| {
            row.step == "sites"
                && row.items == [1]
                && row
                    .waiting
                    .as_ref()
                    .is_some_and(|waiting| waiting.on == WaitingOn::Lease)
        })
    })
    .await;
    for (member, on) in [("flaky", WaitingOn::Lease), ("nested", WaitingOn::Steps)] {
        let row = rows
            .iter()
            .find(|row| row.step == member && row.items == [1])
            .unwrap_or_else(|| panic!("no row of {member} at [1]"));
        assert_eq!(
            row.waiting.as_ref().map(|waiting| waiting.on),
            Some(on),
            "{member}"
        );
    }
    let first_sub = step_run_in(&temp, &flow_run, "nested", "running").await;
    step_run_in(&temp, &first_sub, "use", "running").await;
    release(&temp, "go-a");
    release(&temp, "go-b");
    let ended = client.wait_for_run(&flow_run).await;
    assert_eq!(ended["state"], "succeeded", "{ended:?}");

    let bound = |step: &str| -> Vec<(String, String, Value)> {
        runs_of_step(&temp, &flow_run, step)
            .into_iter()
            .map(|(run_id, items, state)| (items, state, run_of(&temp, &run_id).2))
            .collect()
    };
    assert_eq!(
        bound("flaky"),
        [
            (
                "[0]".to_owned(),
                "failed".to_owned(),
                json!({"site": "a", "port": 5181})
            ),
            (
                "[0]".to_owned(),
                "succeeded".to_owned(),
                json!({"site": "a", "port": 5181})
            ),
            (
                "[1]".to_owned(),
                "failed".to_owned(),
                json!({"site": "b", "port": 5181})
            ),
            (
                "[1]".to_owned(),
                "succeeded".to_owned(),
                json!({"site": "b", "port": 5181})
            ),
        ],
        "each item retries its own run, after the first item released the lease"
    );
    let subs = bound("nested");
    assert_eq!(
        subs,
        [
            (
                "[0]".to_owned(),
                "succeeded".to_owned(),
                json!({"site": "a"})
            ),
            (
                "[1]".to_owned(),
                "succeeded".to_owned(),
                json!({"site": "b"})
            ),
        ]
    );
    for (run_id, _, _) in runs_of_step(&temp, &flow_run, "nested") {
        let site = run_of(&temp, &run_id).2["site"].clone();
        let used = runs_of_step(&temp, &run_id, "use");
        assert_eq!(used.len(), 1, "{site}");
        assert_eq!(run_of(&temp, &used[0].0).2, json!({"site": site}));
    }
    for step in ["flaky", "nested"] {
        for items in ["[0]", "[1]"] {
            assert_eq!(
                settled_at(&temp, &flow_run, step, items),
                ("ran".to_owned(), None),
                "{step} {items}"
            );
        }
    }
    let result = flow_result(&temp, &flow_run);
    for step in ["flaky", "nested"] {
        assert_eq!(
            result["steps"][step]["items"]
                .as_array()
                .unwrap()
                .iter()
                .map(|item| item["run_state"].clone())
                .collect::<Vec<_>>(),
            [json!("succeeded"), json!("succeeded")],
            "{step}"
        );
    }
    assert!(leases(&temp).is_empty());
    running.stop().await;
}

/// A waiting step with its own `for_each` inside a fan-out scope parks in each of its items in
/// each scope item, two levels out, and `decision.answer_wait` names one by the scope's item in
/// `scope_item` and the step's own in `item`, echoing both, to skip one or open another; a
/// decision that leaves out the scope's item, or names one either fan-out has no item at, is
/// `invalid_params` at that member.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_waiting_fan_out_in_a_fan_out_scope_is_answered_by_both_items() {
    let temp = Temp::new();
    let mut store = temp.open_store();
    temp.register_root(&mut store);
    let ask = work("0661", "ask", &[], "exit 0");
    let pins = vec![approve(&temp, &mut store, "ask", &ask, None)];
    let block = format!(
        "steps:\n  - id: sites\n    for_each: {{over: {{literal: [a, b]}}, as: site, max_items: 2, \
         max_parallel: 2}}\n    steps:\n      - id: ask\n        for_each: {{over: {{literal: [c, \
         d]}}, as: case, max_items: 2, max_parallel: 2}}\n        person: wait\n        \
         wait_seconds: 600\n        command: {{id: \"{}\"}}\n",
        child_id("0661"),
    );
    approve(
        &temp,
        &mut store,
        "flow",
        &flow(FLOW, "asking", OUTLASTING_SECONDS, "", &block),
        Some((pins, vec![grant("ask", "0661", &[])])),
    );
    drop(store);

    let running = start(temp.config()).await.unwrap();
    let mut client = local(&temp, &running).await;
    let flow_run = request(&temp, &running, FLOW, &json!({})).await;
    let parked = once("every item of each scope item parked", || {
        let db = db(&temp);
        let mut statement = db
            .prepare(
                "SELECT items_json FROM flow_steps WHERE flow_run_id = ?1 AND step = 'ask'
                   AND lane = 'parked' ORDER BY items_json",
            )
            .unwrap();
        let parked: Vec<String> = statement
            .query_map([&flow_run], |row| row.get(0))
            .unwrap()
            .collect::<Result<_, _>>()
            .unwrap();
        Some(parked).filter(|parked| parked.len() == 4)
    })
    .await;
    assert_eq!(parked, ["[0,0]", "[0,1]", "[1,0]", "[1,1]"]);
    let mut app = Client::connect(&running.approval_socket()).await;
    assert!(app.hello().await.ok);
    for (named, field) in [
        (json!({"item": 0}), "/params/scope_item"),
        (json!({"item": 0, "scope_item": 2}), "/params/scope_item"),
        (json!({"item": 2, "scope_item": 1}), "/params/item"),
        (json!({"item": null, "scope_item": 1}), "/params/item"),
    ] {
        let mut params = json!({"run_id": flow_run, "step": "ask", "answer": "skip"});
        params
            .as_object_mut()
            .unwrap()
            .extend(named.as_object().unwrap().clone());
        let refused = app.call("decision.answer_wait", params, None).await;
        let error = refused.error.unwrap();
        assert_eq!(error.code, "invalid_params", "{named}");
        assert_eq!(error.field.as_deref(), Some(field), "{named}");
    }
    let skipped = app
        .call(
            "decision.answer_wait",
            json!({"run_id": flow_run, "step": "ask", "scope_item": 1, "item": 0, "answer": "skip"}),
            None,
        )
        .await;
    assert!(skipped.ok, "{:?}", skipped.error);
    let answered = skipped.result.unwrap();
    assert_eq!(
        (&answered["scope_item"], &answered["item"]),
        (&json!(1), &json!(0))
    );
    assert_eq!(
        settled_at(&temp, &flow_run, "ask", "[1,0]"),
        ("skipped".to_owned(), Some("person_skipped".to_owned()))
    );
    for items in ["[0,0]", "[0,1]", "[1,1]"] {
        let lane: String = db(&temp)
            .query_row(
                "SELECT lane FROM flow_steps WHERE flow_run_id = ?1 AND step = 'ask'
                   AND items_json = ?2",
                [&flow_run, items],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(lane, "parked", "{items}");
    }
    let opened = app
        .call(
            "decision.answer_wait",
            json!({"run_id": flow_run, "step": "ask", "scope_item": 0, "item": 1, "answer": "open"}),
            None,
        )
        .await;
    assert!(opened.ok, "{:?}", opened.error);
    let step_run = opened.result.unwrap()["step_run_id"]
        .as_str()
        .unwrap()
        .to_owned();
    assert_eq!(
        runs_of_step(&temp, &flow_run, "ask"),
        [(
            step_run,
            "[0,1]".to_owned(),
            "awaiting_confirmation".to_owned()
        )]
    );
    let cancelled = client
        .call("run.cancel", json!({"run_id": flow_run}), None)
        .await;
    assert!(cancelled.ok, "{:?}", cancelled.error);
    assert_eq!(client.wait_for_run(&flow_run).await["state"], "cancelled");
    running.stop().await;
}

/// `spec/results/flows.md`, leases, with `spec/protocol/operations.md`, detached runs: a scope's
/// inner step hands its run off with its service's readiness value and its lease's integer bound
/// as inputs and its key, settles `handed_off` at once, and the scope ends without waiting for
/// the run: its service is stopped as its scope's end and its lease released while the detached
/// run still runs. The run holds no lease of its own, so another flow's scope takes the same
/// integer meanwhile. The run gets its flow's run ID, and neither the flow's scratch folder nor
/// the service's readiness file.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_scopes_detached_step_leaves_its_scope_to_end_and_holds_no_lease() {
    let temp = Temp::new();
    let mut store = temp.open_store();
    temp.register_root(&mut store);
    let server = service(
        "0591",
        "server",
        "  - name: port\n    type: integer\n",
        SERVING,
        "printf '{\"port\":%s}' \"$OC_PORT\" > \"$OC_READY.tmp\"; mv \"$OC_READY.tmp\" \"$OC_READY\"; exec /bin/sleep 3600",
    );
    let seen = file(&temp, "seen");
    let late = work(
        "0592",
        "late",
        &["port", "slot"],
        &format!(
            "printf '%s %s %s' \"$OC_PARENT_RUN_ID\" \"${{OC_FLOW_DIR:-none}}\" \
             \"${{OC_READY:-none}}\" > '{}'; {}exit 0",
            seen.display(),
            wait_for(&temp, "go")
        ),
    );
    let pins = vec![
        approve(&temp, &mut store, "server", &server, None),
        approve(&temp, &mut store, "late", &late, None),
    ];
    let block = format!(
        "steps:\n  - id: site\n    leases: {{port: {{range: [5181, 5181]}}}}\n    services:\n      \
         - id: server\n        command: {{id: \"{}\"}}\n        inputs: {{port: {{lease: port}}}}\n    \
         steps:\n      - id: hand\n        command: {{id: \"{}\"}}\n        inputs: {{port: \
         {{service: server, ready: /port}}, slot: {{lease: port}}}}\n        \
         detach: {{dedupe_key: {{lease: port}}, max_live: 1, max_per_day: 5}}\n",
        child_id("0591"),
        child_id("0592"),
    );
    approve(
        &temp,
        &mut store,
        "flow",
        &flow(FLOW, "scoped", OUTLASTING_SECONDS, "", &block),
        Some((
            pins,
            vec![
                grant("server", "0591", &["port"]),
                grant("hand", "0592", &["port", "slot"]),
            ],
        )),
    );
    let use_pin = approve_use(&temp, &mut store, "0593");
    let other = flow_id("a2f9");
    lease_flow(
        &temp,
        &mut store,
        &use_pin,
        &other,
        &[("port", 5181, 5181)],
        "hold",
    );
    drop(store);

    let running = start(temp.config()).await.unwrap();
    let mut client = local(&temp, &running).await;
    let flow_run = request(&temp, &running, FLOW, &json!({})).await;
    let ended = client.wait_for_run(&flow_run).await;
    assert_eq!(ended["state"], "succeeded", "{ended:?}");
    let detached: String = db(&temp)
        .query_row(
            "SELECT run_id FROM flow_step_runs
             WHERE flow_run_id = ?1 AND step = 'hand' AND detached = 1",
            [&flow_run],
            |row| row.get(0),
        )
        .unwrap();
    let written = once("the detached run starting", || {
        std::fs::read_to_string(&seen)
            .ok()
            .filter(|text| !text.is_empty())
    })
    .await;
    assert_eq!(written, format!("{flow_run} none none"));
    running_recorded(&temp, &detached).await;
    assert_eq!(
        run_of(&temp, &detached).2,
        json!({"port": 5181, "slot": 5181})
    );
    assert_eq!(
        settled_as(&temp, &flow_run, "hand"),
        ("handed_off".to_owned(), None)
    );
    assert_eq!(
        settled_as(&temp, &flow_run, "site"),
        ("ran".to_owned(), None)
    );
    let server_run = step_run_in(&temp, &flow_run, "server", "succeeded").await;
    assert_eq!(
        parentage(&temp, &server_run).2.as_deref(),
        Some("scope_end")
    );
    assert!(leases(&temp).is_empty(), "the scope released its lease");
    let result = flow_result(&temp, &flow_run);
    assert_eq!(result["steps"]["hand"]["settled"], "handed_off");
    assert_eq!(
        result["steps"]["hand"]["inputs"],
        json!({"port": 5181, "slot": 5181})
    );

    // Another flow's scope takes the integer while the detached run still runs.
    let other_run = request(&temp, &running, &other, &json!({})).await;
    let taken = once("the other scope taking its lease", || {
        Some(held_by(&temp, &other_run)).filter(|held| !held.is_empty())
    })
    .await;
    assert_eq!(Value::Object(taken), json!({"port": 5181}));
    assert_eq!(run_of(&temp, &detached).0, "running");
    release(&temp, "hold");
    assert_eq!(client.wait_for_run(&other_run).await["state"], "succeeded");
    release(&temp, "go");
    assert_eq!(ended_state(&temp, &detached).await, "succeeded");
    running.stop().await;
}

/// A version 2 child taking a `site` and a `port`, which writes them and the folders it got to a
/// file of its site and then waits for the test to release `go`.
fn site_child(temp: &Temp, suffix: &str) -> Vec<u8> {
    outlasting(command(
        suffix,
        "hand",
        "timeout_seconds: 30\nparams:\n  - name: site\n    type: text\n  - name: port\n    \
         type: integer\n",
        &format!(
            "printf '%s %s %s' \"$OC_PORT\" \"$OC_PARENT_RUN_ID\" \"${{OC_FLOW_DIR:-none}}\" > \
             '{}'-\"$OC_SITE\"; {}exit 0",
            file(temp, "seen").display(),
            wait_for(temp, "go")
        ),
    ))
}

/// `spec/protocol/operations.md`, detached runs, inside a fan-out scope: each scope item hands its
/// own run off, keyed by its site, and ends without waiting for it, releasing its lease while the
/// run goes on, so the next item takes the same integer; the run holds none of the item's leases
/// and gets no scratch folder. The key is the step's across the scope's items, so a later item of
/// a site already handed off is deduplicated. The flow ends while both runs still run.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn each_item_of_a_fan_out_scope_hands_off_without_waiting_for_its_run() {
    let temp = Temp::new();
    let mut store = temp.open_store();
    temp.register_root(&mut store);
    let child = site_child(&temp, "05c1");
    let pin = approve(&temp, &mut store, "hand", &child, None);
    let block = format!(
        "steps:\n  - id: sites\n    for_each: {{over: {{literal: [a, b, a]}}, as: site, max_items: \
         3}}\n    leases: {{port: {{range: [5181, 5181]}}}}\n    steps:\n      - id: hand\n        \
         command: {{id: \"{}\"}}\n        inputs: {{site: {{each: site, path: \"\"}}, port: \
         {{lease: port}}}}\n        detach: {{dedupe_key: {{each: site, path: \"\"}}, max_live: 5, \
         max_per_day: 5}}\n",
        child_id("05c1"),
    );
    approve(
        &temp,
        &mut store,
        "flow",
        &flow(FLOW, "handing", OUTLASTING_SECONDS, "", &block),
        Some((vec![pin], vec![grant("hand", "05c1", &["site", "port"])])),
    );
    drop(store);

    let running = start(temp.config()).await.unwrap();
    let mut client = local(&temp, &running).await;
    let flow_run = request(&temp, &running, FLOW, &json!({})).await;
    let ended = client.wait_for_run(&flow_run).await;
    assert_eq!(ended["state"], "succeeded", "{ended:?}");
    assert_eq!(
        ["[0]", "[1]", "[2]"].map(|items| settled_at(&temp, &flow_run, "hand", items)),
        [
            ("handed_off".to_owned(), None),
            ("handed_off".to_owned(), None),
            ("skipped".to_owned(), Some("deduplicated".to_owned())),
        ]
    );
    for items in ["[0]", "[1]", "[2]"] {
        assert_eq!(
            settled_at(&temp, &flow_run, "sites", items),
            ("ran".to_owned(), None),
            "{items}"
        );
    }
    let handed = runs_of_step(&temp, &flow_run, "hand");
    assert_eq!(
        handed
            .iter()
            .map(|(run_id, items, _)| (items.as_str(), run_of(&temp, run_id).2))
            .collect::<Vec<_>>(),
        [
            ("[0]", json!({"site": "a", "port": 5181})),
            ("[1]", json!({"site": "b", "port": 5181})),
        ]
    );
    // Each run still runs, past its item's end and its flow's, holding no lease.
    for (site, (run_id, _, _)) in ["a", "b"].iter().zip(&handed) {
        let seen = file(&temp, &format!("seen-{site}"));
        let written = once("the detached run starting", || {
            std::fs::read_to_string(&seen)
                .ok()
                .filter(|text| !text.is_empty())
        })
        .await;
        assert_eq!(written, format!("5181 {flow_run} none"));
        running_recorded(&temp, run_id).await;
    }
    assert!(leases(&temp).is_empty(), "each item released its lease");
    let result = flow_result(&temp, &flow_run);
    let items: Vec<(&Value, &Value)> = result["steps"]["hand"]["items"]
        .as_array()
        .unwrap()
        .iter()
        .map(|item| (&item["settled"], &item["inputs"]["site"]))
        .collect();
    assert_eq!(
        items,
        [
            (&json!("handed_off"), &json!("a")),
            (&json!("handed_off"), &json!("b")),
            (&json!("skipped"), &Value::Null),
        ]
    );
    release(&temp, "go");
    for (run_id, _, _) in &handed {
        assert_eq!(ended_state(&temp, run_id).await, "succeeded");
    }
    running.stop().await;
}

/// `spec/policy/flows.md`, the flow-run caller, in each item of a clean-up fan-out scope: after a
/// cancellation or a withdrawn requester, every item still runs its plain inner step as a
/// clean-up step, while its detached inner step hands nothing off and settles skipped with
/// `flow_stopped`; the flow ends `cancelled`.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_clean_up_fan_out_scopes_detached_step_hands_nothing_off_in_any_item() {
    for stop in [CleanUpStop::Cancellation, CleanUpStop::Withdrawn] {
        let temp = Temp::new();
        let mut store = temp.open_store();
        temp.register_root(&mut store);
        let held = work(
            "05d1",
            "held",
            &[],
            &format!("{}exit 0", wait_for(&temp, "work")),
        );
        let late = work("05d2", "late", &["port"], "exit 0");
        let tidy = work("05d3", "tidy", &["port"], "exit 0");
        let pins = vec![
            approve(&temp, &mut store, "held", &held, None),
            approve(&temp, &mut store, "late", &late, None),
            approve(&temp, &mut store, "tidy", &tidy, None),
        ];
        let block = format!(
            "steps:\n  - id: work\n    command: {{id: \"{}\"}}\n  - id: sites\n    always: true\n    \
             for_each: {{over: {{literal: [a, b]}}, as: site, max_items: 2}}\n    \
             leases: {{port: {{range: [5181, 5181]}}}}\n    steps:\n      - id: hand\n        \
             command: {{id: \"{}\"}}\n        inputs: {{port: {{lease: port}}}}\n        \
             detach: {{dedupe_key: {{each: site, path: \"\"}}, max_live: 5, max_per_day: 5}}\n      \
             - id: tidy\n        command: {{id: \"{}\"}}\n        inputs: {{port: {{lease: port}}}}\n",
            child_id("05d1"),
            child_id("05d2"),
            child_id("05d3"),
        );
        approve(
            &temp,
            &mut store,
            "flow",
            &flow(FLOW, "tidied", OUTLASTING_SECONDS, "", &block),
            Some((
                pins,
                vec![
                    grant("work", "05d1", &[]),
                    grant("hand", "05d2", &["port"]),
                    grant("tidy", "05d3", &["port"]),
                ],
            )),
        );
        drop(store);

        let running = start(temp.config()).await.unwrap();
        let mut client = local(&temp, &running).await;
        let flow_run = request(&temp, &running, FLOW, &json!({})).await;
        step_run_in(&temp, &flow_run, "work", "running").await;
        match stop {
            CleanUpStop::Cancellation => {
                let cancelled = client
                    .call("run.cancel", json!({"run_id": flow_run}), None)
                    .await;
                assert!(cancelled.ok, "{:?}", cancelled.error);
            }
            CleanUpStop::Withdrawn => {
                let mut store = temp.open_store();
                store
                    .append(
                        Payload::Revocation(Revocation {
                            capability: None,
                            command_id: None,
                            generation: None,
                            output_folder_id: None,
                            principal_id: Some(temp.credential().principal_id),
                            root_id: None,
                            running_flows: None,
                            schedule_id: None,
                            subject: RevocationSubject::ClientEnrollment,
                        }),
                        NOW_MS,
                    )
                    .unwrap();
                drop(store);
                release(&temp, "work");
            }
        }
        assert_eq!(ended_state(&temp, &flow_run).await, "cancelled", "{stop:?}");
        let tidied = runs_of_step(&temp, &flow_run, "tidy");
        assert_eq!(
            tidied
                .iter()
                .map(|(_, items, state)| (items.as_str(), state.as_str()))
                .collect::<Vec<_>>(),
            [("[0]", "succeeded"), ("[1]", "succeeded")],
            "{stop:?}"
        );
        for items in ["[0]", "[1]"] {
            assert_eq!(
                settled_at(&temp, &flow_run, "hand", items),
                ("skipped".to_owned(), Some("flow_stopped".to_owned())),
                "{stop:?} {items}"
            );
            assert_eq!(
                settled_at(&temp, &flow_run, "sites", items),
                ("ran".to_owned(), None),
                "{stop:?} {items}"
            );
        }
        assert!(
            runs_of_step(&temp, &flow_run, "hand").is_empty(),
            "{stop:?}: nothing was handed off"
        );
        assert!(leases(&temp).is_empty(), "{stop:?}");
        running.stop().await;
    }
}

#[cfg(test)]
mod counting {
    use super::*;

    /// The run counts `runtime.status` reports.
    pub async fn runs(client: &mut Client) -> Value {
        let response = client.call("runtime.status", json!({}), None).await;
        assert!(response.ok, "{:?}", response.error);
        response.result.unwrap()["runs"].clone()
    }

    /// The runtime serving a fan-out scope under a cap of 1: the flow [`FLOW`] runs the scope over
    /// two sites at once, each item leasing a port, starting its service `server` on it and then
    /// its step `check`, which waits for the file `go-<port>`. Answers once both services report
    /// ready, with one check holding the one place and the other waiting for it: the runtime, the
    /// built-in principal's client, the flow's run and the two checks' runs, the running one
    /// first. The command `outside`, `child_id("0703")`, is approved to run alone.
    pub async fn serving_sites(temp: &Temp) -> (Running, Client, String, [String; 2]) {
        let mut store = temp.open_store();
        temp.register_root(&mut store);
        let server = service(
            "0701",
            "server",
            "  - name: port\n    type: integer\n",
            SERVING,
            "printf '{\"port\":%s}' \"$OC_PORT\" > \"$OC_READY.tmp\"; mv \"$OC_READY.tmp\" \
             \"$OC_READY\"; exec /bin/sleep 3600",
        );
        let go = file(temp, "go");
        let check = outlasting(command(
            "0702",
            "check",
            "timeout_seconds: 60\nparams:\n  - name: port\n    type: integer\n",
            &format!(
                "while [ ! -e '{}'-\"$OC_PORT\" ]; do /bin/sleep 0.01; done; exit 0",
                go.display()
            ),
        ));
        let pins = vec![
            approve(temp, &mut store, "server", &server, None),
            approve(temp, &mut store, "check", &check, None),
        ];
        approve(
            temp,
            &mut store,
            "outside",
            &work("0703", "outside", &[], "exit 0"),
            None,
        );
        let block = format!(
            "steps:\n  - id: sites\n    for_each: {{over: {{literal: [a, b]}}, as: \
             site, max_items: 2, max_parallel: 2}}\n    leases: {{port: {{range: [5181, 5190]}}}}\n    \
             services:\n      - id: server\n        command: {{id: \"{}\"}}\n        inputs: {{port: \
             {{lease: port}}}}\n    steps:\n      - id: check\n        command: {{id: \"{}\"}}\n        \
             inputs: {{port: {{service: server, ready: /port}}}}\n",
            child_id("0701"),
            child_id("0702"),
        );
        approve(
            temp,
            &mut store,
            "flow",
            &parallel(&flow(FLOW, "sites", OUTLASTING_SECONDS, "", &block), 2),
            Some((
                pins,
                vec![
                    grant("server", "0701", &["port"]),
                    grant("check", "0702", &["port"]),
                ],
            )),
        );
        drop(store);

        let mut config = temp.config();
        config.limits = overcoil_runtime::gates::Limits {
            running: 1,
            ..overcoil_runtime::gates::Limits::default()
        };
        let running = start(config).await.unwrap();
        let client = local(temp, &running).await;
        let flow_run = request(temp, &running, FLOW, &json!({})).await;
        let checks = once("both services ready and one check running", || {
            let servers = runs_of_step(temp, &flow_run, "server");
            let ready = servers
                .iter()
                .filter(|(run_id, _, _)| parentage(temp, run_id).0.is_some())
                .count();
            let checks = runs_of_step(temp, &flow_run, "check");
            let queued = checks
                .iter()
                .filter(|(_, _, state)| state == "queued")
                .count();
            Some(checks).filter(|checks| ready == 2 && live(checks) == 1 && queued == 1)
        })
        .await;
        assert_eq!(live(&runs_of_step(temp, &flow_run, "server")), 2);
        let first = checks
            .iter()
            .find(|(_, _, state)| matches!(state.as_str(), "starting" | "running"))
            .unwrap()
            .0
            .clone();
        let second = checks
            .iter()
            .find(|(run_id, _, _)| *run_id != first)
            .unwrap()
            .0
            .clone();
        (running, client, flow_run, [first, second])
    }

    /// Lets the check `run_id` end, by the port its service's readiness gave it.
    pub fn release_check(temp: &Temp, run_id: &str) {
        let port = run_of(temp, run_id).2["port"].as_u64().unwrap();
        release(temp, &format!("go-{port}"));
    }
}

use counting::{release_check, runs, serving_sites};

/// `spec/policy/flows.md`, slots: a service's run takes no place in the running limit and never
/// waits for one. Under a cap of 1, a fan-out scope's two items each start their service, and
/// their checks take the one place in turn, where the services would otherwise fill it and keep
/// every check waiting until the deadline. `runtime.status` counts the services apart, in
/// `serving`, and a run a client requested waits for the place the running check holds, not for
/// the service still serving, and starts once that check ends.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn services_take_no_place_so_their_scopes_run_under_a_cap_they_would_fill() {
    let temp = Temp::new();
    let (running, mut client, flow_run, [first, second]) = serving_sites(&temp).await;
    assert_eq!(
        runs(&mut client).await,
        json!({"running": 1, "serving": 2, "queued": 1, "running_limit": 1, "queue_limit": 64})
    );
    release_check(&temp, &first);
    assert_eq!(client.wait_for_run(&first).await["state"], "succeeded");
    running_recorded(&temp, &second).await;
    // The first check's end ends its item's scope, which stops that item's service.
    once("the first item's service stopped", || {
        Some(()).filter(|()| live(&runs_of_step(&temp, &flow_run, "server")) == 1)
    })
    .await;
    assert_eq!(
        runs(&mut client).await,
        json!({"running": 1, "serving": 1, "queued": 0, "running_limit": 1, "queue_limit": 64})
    );

    // Requested once the second check holds the place, so one run waits for it: had the first
    // check's end found both waiting, which of them took its place would turn on where in the
    // executor's pass that end committed.
    let outside = client
        .call(
            "run.request",
            json!({"command": child_id("0703"), "inputs": {}, "expected_schema_digest": null}),
            Some("outside-1"),
        )
        .await;
    assert!(outside.ok, "{:?}", outside.error);
    let outside = outside.result.unwrap()["run_id"]
        .as_str()
        .unwrap()
        .to_owned();
    assert_eq!(run_of(&temp, &outside).0, "queued");
    assert_eq!(
        runs(&mut client).await,
        json!({"running": 1, "serving": 1, "queued": 1, "running_limit": 1, "queue_limit": 64})
    );
    release_check(&temp, &second);
    assert_eq!(client.wait_for_run(&second).await["state"], "succeeded");
    assert_eq!(client.wait_for_run(&outside).await["state"], "succeeded");
    let ended = client.wait_for_run(&flow_run).await;
    assert_eq!(ended["state"], "succeeded", "{ended:?}");
    for (run_id, _, _) in runs_of_step(&temp, &flow_run, "server") {
        assert_eq!(run_of(&temp, &run_id).0, "succeeded");
        assert_eq!(parentage(&temp, &run_id).2.as_deref(), Some("scope_end"));
    }
    assert_eq!(
        runs(&mut client).await,
        json!({"running": 0, "serving": 0, "queued": 0, "running_limit": 1, "queue_limit": 64})
    );
    running.stop().await;
}

/// `spec/policy/decisions.md`, draining: the drain lets a service's run go on as any run past its
/// boundary, so its answer counts the services among the runs still running, while
/// `runtime.status` keeps them apart in `serving`. A drained runtime moves no flow on, so once
/// the running check ends the waiting check stays queued and both services still serve, which
/// the update and uninstall steps go on counting.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_drain_counts_the_services_still_serving_among_its_running_runs() {
    let temp = Temp::new();
    let (running, mut client, _, [first, second]) = serving_sites(&temp).await;
    let mut app = Client::connect(&running.approval_socket()).await;
    assert!(app.hello().await.ok);
    let drained = app.call("decision.drain", json!({}), None).await;
    assert!(drained.ok, "{:?}", drained.error);
    let drained = drained.result.unwrap();
    assert_eq!(
        (&drained["running"], &drained["queued"]),
        (&json!(3), &json!(1))
    );
    assert_eq!(
        runs(&mut client).await,
        json!({"running": 1, "serving": 2, "queued": 1, "running_limit": 1, "queue_limit": 64})
    );
    release_check(&temp, &first);
    assert_eq!(client.wait_for_run(&first).await["state"], "succeeded");
    assert_eq!(
        runs(&mut client).await,
        json!({"running": 0, "serving": 2, "queued": 1, "running_limit": 1, "queue_limit": 64})
    );
    assert_eq!(run_of(&temp, &second).0, "queued");
    running.stop().await;
}
