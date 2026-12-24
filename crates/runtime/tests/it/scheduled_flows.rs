//! Schedules of flows and of version 2 work commands with a real runtime
//! (`spec/scheduling/schedules.md`, flows; `spec/scheduling/occurrences.md`;
//! `spec/policy/flows.md`, effective risk and unattended runs): a schedule is written into its
//! command's file, its saved inputs bound under version 2 rules, and the person turns it on with
//! the version's one tap in the app, which the engine's unattended verdict allows only for a flow
//! that runs with nobody there. Each occurrence requests the flow's own run, which passes every gate at its boundary, the
//! verdict computed again, and runs its steps with nobody asked: its offers wait in Needs you, its
//! detached hand-offs stay within their caps, and a run still going makes the next occurrence skip
//! quietly when the schedule says so. The children and flows are first approved by writing their
//! admissions, as the app's approval would, and the version that holds a schedule through the
//! approval endpoint; the clock is moved by hand and the scheduler's waiter woken by the test.

#![cfg(debug_assertions)]

use crate::support;

use std::sync::Arc;
use std::sync::atomic::{AtomicI64, Ordering};
use std::time::Duration;

use jiff::tz::TimeZone;
use serde_json::{Map, Value, json};

use overcoil_format::{Document, Risk, RunSetting, parse_document};
use overcoil_runtime::clock::{Clock, Waiter};
use overcoil_runtime::notifications::NotificationState;
use overcoil_runtime::serve::{Running, start};
use overcoil_runtime::watching::Change;
use overcoil_store::invocation::{BoundInputs, MixedKind, MixedScope, Scope};
use overcoil_store::open::Store;
use overcoil_store::policy::{
    Admission, ChildPin, CommandSettings, FlowAdmission, Payload, Policy, Revocation,
    RevocationSubject, RunPolicyRecord, StepGrant, UnattendedVerdict,
};
use support::{
    BOUND, Client, FakeNotifier, FakeUnapproved, FakeVerifier, FakeWatcher, GateWaiter, NOW_MS,
    Temp, answering, outlasting, variant,
};

const CLEANUP: &str = "ac6d5b7f-2a8e-4d4f-b1b2-6e7f8091a3c1";
const TRIAGE: &str = "ac6d5b7f-2a8e-4d4f-b1b2-6e7f8091a3c2";
const WAITS: &str = "ac6d5b7f-2a8e-4d4f-b1b2-6e7f8091a3c3";
const ASKS: &str = "ac6d5b7f-2a8e-4d4f-b1b2-6e7f8091a3c4";
const SUBFLOW: &str = "ac6d5b7f-2a8e-4d4f-b1b2-6e7f8091a3c5";
const PARENT: &str = "ac6d5b7f-2a8e-4d4f-b1b2-6e7f8091a3c6";

/// One minute and one hour, in milliseconds.
const MINUTE: i64 = 60_000;
const HOUR: i64 = 60 * MINUTE;

/// `NOW_MS` is 09:04 UTC; the daily schedules here are due at 09:10.
const DUE: i64 = NOW_MS + 6 * MINUTE;

#[cfg(test)]
mod helpers {
    use super::*;

    /// A clock the test moves by hand, set to UTC, so a detached step's day starts at midnight
    /// UTC.
    pub struct MovedClock(pub AtomicI64);

    impl MovedClock {
        pub fn at(now: i64) -> Arc<Self> {
            Arc::new(Self(AtomicI64::new(now)))
        }

        pub fn set(&self, now: i64) {
            self.0.store(now, Ordering::SeqCst);
        }
    }

    impl Clock for MovedClock {
        fn now_ms(&self) -> i64 {
            self.0.load(Ordering::SeqCst)
        }

        fn time_zone(&self) -> TimeZone {
            TimeZone::UTC
        }
    }

    /// A child's command ID from its suffix, as `support::variant` writes it.
    pub fn child_id(suffix: &str) -> String {
        format!("4b3a2c1d-0e9f-4a8b-9c7d-6e5f4a3b{suffix}")
    }

    /// The folder beside the support directory the children write to and wait on.
    pub fn file(temp: &Temp, name: &str) -> std::path::PathBuf {
        temp.support.parent().unwrap().join(name)
    }

    /// A version 1 child running `script` under `/bin/sh`, declaring `risk`, with the base
    /// command's `word`.
    pub fn shell(suffix: &str, name: &str, risk: &str, script: &str) -> Vec<u8> {
        let argv = serde_json::to_string(&json!(["/bin/sh", "-c", script])).unwrap();
        String::from_utf8(variant(suffix, name, &argv))
            .unwrap()
            .replace("risk: low", &format!("risk: {risk}"))
            .into_bytes()
    }

    /// A version 2 work command declaring the parameters, outputs and other members given as
    /// YAML, running `script` under `/bin/sh`.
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

    /// A flow with the ID `id`, declaring the `json` parameter `areas` and the parameters given
    /// as YAML list items, and its `flow` block.
    pub fn flow(id: &str, name: &str, params: &str, block: &str) -> Vec<u8> {
        format!(
            "---\novercoil: 2\nid: \"{id}\"\nname: {name}\ntitle: A flow\nrisk: low\n\
             timeout_seconds: 14400\nparams:\n  - name: areas\n    type: json\n    \
             schema: {{type: array, maxItems: 8, items: {{type: string, maxLength: 32}}}}\n\
             {params}---\n\n# A flow\n\nRuns its steps.\n\n## Run\n\n```flow\n{block}```\n"
        )
        .into_bytes()
    }

    /// One step of a flow block calling the child `suffix`, with the YAML lines `members` after
    /// it, binding its `word` when `word` is some.
    pub fn step(name: &str, suffix: &str, word: Option<&str>, members: &str) -> String {
        let inputs = word
            .map(|word| format!("    inputs: {{word: {word}}}\n"))
            .unwrap_or_default();
        format!(
            "  - id: {name}\n    command: {{id: \"{}\"}}\n{inputs}{members}",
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

    /// Writes a command file of either version and admits it as the app would, under `policy`,
    /// with `any_valid` for `allow_scoped`, and, for a flow, its pins and step grants, answering
    /// its pin. The verdict the flow's admission records is never read by a gate.
    pub fn approve(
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

    /// A step's grant of the child `suffix` under `policy`, covering any valid value of each of
    /// `params` for `allow_scoped`.
    pub fn grant(step: &str, suffix: &str, policy: Policy, params: &[&str]) -> StepGrant {
        StepGrant {
            command_id: child_id(suffix),
            policy,
            scope: (policy == Policy::AllowScoped).then(|| MixedScope {
                any_valid: params.iter().map(|param| (*param).to_owned()).collect(),
                exact: BoundInputs::new(),
                kind: MixedKind::Mixed,
            }),
            step: step.to_owned(),
            target: None,
        }
    }

    /// Narrows a command's approval in force to `confirm` with a run policy, within its
    /// generation, so a grant `allow_scoped` no longer lies within it.
    pub fn ask_first(store: &mut Store, command_id: &str) {
        let generation = next_generation(store, command_id) - 1;
        store
            .append(
                Payload::RunPolicy(RunPolicyRecord {
                    command_id: command_id.to_owned(),
                    generation,
                    policy: Policy::Confirm,
                    scope: None,
                    target: None,
                }),
                NOW_MS,
            )
            .unwrap();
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

    /// The cause of a schedule's settled occurrence due at `due`.
    pub fn cause_of(temp: &Temp, schedule_id: &str, due: i64) -> String {
        db(temp)
            .query_row(
                "SELECT cause FROM occurrences WHERE schedule_id = ?1 AND due_at = ?2",
                rusqlite::params![schedule_id, due],
                |row| row.get(0),
            )
            .unwrap()
    }

    pub fn db(temp: &Temp) -> rusqlite::Connection {
        temp.db()
    }

    /// A runtime whose scheduler reads the moved clock and waits on the gate the test opens.
    pub struct World {
        pub temp: Temp,
        pub clock: Arc<MovedClock>,
        pub waiter: Arc<GateWaiter>,
        pub notifier: Arc<FakeNotifier>,
        pub watcher: Arc<FakeWatcher>,
        pub running: Running,
        pub client: Client,
        pub app: Client,
    }

    impl World {
        pub async fn start(temp: Temp) -> Self {
            Self::with(temp, None).await
        }

        /// [`World::start`] in a runtime that starts a run without approval through `platform`.
        pub async fn with(temp: Temp, platform: Option<Arc<FakeUnapproved>>) -> Self {
            let clock = MovedClock::at(NOW_MS + MINUTE);
            let waiter = GateWaiter::new();
            let notifier = FakeNotifier::with(NotificationState::Authorized);
            let mut config = temp.config_with(FakeVerifier::accepting(), clock.clone());
            config.notifier = notifier.clone();
            config.waiter = waiter.clone();
            config.unapproved = platform
                .map(|platform| platform as Arc<dyn overcoil_runtime::unapproved::Platform>);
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
                notifier,
                watcher,
                running,
                client,
                app,
            }
        }

        /// Writes a command file and waits until the catalogue serves it, its change reported as
        /// the platform would.
        pub async fn edit(&mut self, name: &str, bytes: &[u8]) {
            self.temp.write_command(name, bytes);
            self.watcher
                .report(vec![Change::At(self.temp.root.clone())]);
            let revision = overcoil_format::full_file_revision(bytes);
            tokio::time::timeout(BOUND, async {
                loop {
                    let shown = self
                        .client
                        .call(
                            "command.show",
                            json!({"command": format!("fixtures/{name}.md")}),
                            None,
                        )
                        .await;
                    if shown
                        .result
                        .is_some_and(|result| result["full_file_revision"] == revision)
                    {
                        return;
                    }
                    tokio::time::sleep(Duration::from_millis(20)).await;
                }
            })
            .await
            .unwrap_or_else(|_| panic!("the catalogue never served {name}.md"));
        }

        /// Writes `entries` into the file `name` as its `schedule`, or takes it out when
        /// `entries` is null, and approves that version in the app with the person's one tap,
        /// as [`World::approve_present`] does: answers the schedules its file holds, in its
        /// order, or the approval's refusal.
        pub async fn turn_on(&mut self, name: &str, entries: Value) -> Result<Vec<String>, Value> {
            let bytes = std::fs::read(self.temp.root.join(format!("{name}.md"))).unwrap();
            let written = support::file_schedules::with_schedule(&bytes, &entries);
            self.edit(name, &written).await;
            let shown = self
                .client
                .call(
                    "command.show",
                    json!({"command": format!("fixtures/{name}.md")}),
                    None,
                )
                .await
                .result
                .unwrap();
            let command_id = shown["id"].as_str().unwrap().to_owned();
            self.approve_present(&command_id).await?;
            Ok(support::file_schedules::in_file_order(
                &self.temp,
                &command_id,
            ))
        }

        /// Writes `entries` into the file `name` as its `schedule` and answers the diagnostics
        /// the catalogue reports for it, the file being invalid, so no approval can turn the
        /// schedule on.
        pub async fn refused_entries(&mut self, name: &str, entries: Value) -> Vec<Value> {
            let bytes = std::fs::read(self.temp.root.join(format!("{name}.md"))).unwrap();
            let written = support::file_schedules::with_schedule(&bytes, &entries);
            self.edit(name, &written).await;
            let shown = self
                .client
                .call(
                    "command.show",
                    json!({"command": format!("fixtures/{name}.md")}),
                    None,
                )
                .await
                .result
                .unwrap();
            assert_eq!(shown["catalogue_state"], "invalid", "{name}: {shown:?}");
            shown["diagnostics"].as_array().unwrap().clone()
        }

        /// The one schedule a proposal's members written into the file `name` give it, turned
        /// on with the version's tap: answers its ID.
        pub async fn scheduled(&mut self, name: &str, proposal: Value) -> String {
            let mut ids = self.turn_on(name, entries(&[proposal])).await.unwrap();
            assert_eq!(ids.len(), 1, "{name}: {ids:?}");
            ids.remove(0)
        }

        /// Approves the command's present file in the app as the person's one tap does: the
        /// policy and scope its run setting records, and for a flow the pins and step grants of
        /// its approval in force, every child unchanged. Answers the refusal's code, reason, field and
        /// details.
        pub async fn approve_present(&mut self, command_id: &str) -> Result<(), Value> {
            let decision =
                support::file_schedules::admitted_decision(&self.temp, &mut self.app, command_id)
                    .await;
            let admitted = self.app.admit(json!({"decision": decision})).await;
            match admitted.error {
                None => Ok(()),
                Some(error) => Err(
                    json!({"code": error.code, "reason": error.details.get("reason").cloned().unwrap_or(Value::Null), "field": error.field, "details": error.details}),
                ),
            }
        }

        /// `schedule.show` of a schedule.
        pub async fn show(&mut self, schedule_id: &str) -> Map<String, Value> {
            let shown = self
                .client
                .call("schedule.show", json!({"schedule_id": schedule_id}), None)
                .await;
            assert!(shown.ok, "{:?}", shown.error);
            shown.result.unwrap()
        }

        /// The person's decision about a schedule in the app: its challenge, when one is issued,
        /// answered with presence, then the decision. Answers the decision's error, none when
        /// accepted.
        pub async fn decide(&mut self, schedule_id: &str, decision: Value) -> Option<Value> {
            let issued = self
                .app
                .call(
                    "decision.challenge",
                    json!({"schedule": {"schedule_id": schedule_id, "decision": decision}}),
                    None,
                )
                .await;
            let presence = issued
                .result
                .map_or(Value::Null, |result| answering(&result["challenge"]));
            let decided = self
                .app
                .call(
                    "decision.schedule",
                    json!({"schedule_id": schedule_id, "decision": decision, "presence": presence}),
                    None,
                )
                .await;
            decided.error.map(|error| {
                json!({"code": error.code, "reason": error.details.get("reason").cloned().unwrap_or(Value::Null)})
            })
        }

        /// Moves the clock to `at` and wakes the scheduler, which evaluates at that reading.
        pub fn due(&self, at: i64) {
            self.clock.set(at);
            self.waiter.nudge();
        }

        /// The settled occurrences of a schedule, oldest first: each due instant, outcome,
        /// reason and run.
        pub fn occurrences(
            &self,
            schedule_id: &str,
        ) -> Vec<(i64, String, Option<String>, Option<String>)> {
            let db = db(&self.temp);
            let mut statement = db
                .prepare(
                    "SELECT due_at, outcome, reason, run_id FROM occurrences
                     WHERE schedule_id = ?1 ORDER BY due_at",
                )
                .unwrap();
            statement
                .query_map([schedule_id], |row| {
                    Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?))
                })
                .unwrap()
                .collect::<Result<_, _>>()
                .unwrap()
        }

        /// Waits within the bound until the schedule has an occurrence due at `due` that is no
        /// longer queued, and answers it.
        pub async fn settled(
            &self,
            schedule_id: &str,
            due: i64,
        ) -> (String, Option<String>, Option<String>) {
            tokio::time::timeout(BOUND, async {
                loop {
                    if let Some((_, outcome, reason, run)) = self
                        .occurrences(schedule_id)
                        .into_iter()
                        .find(|(at, outcome, _, _)| *at == due && outcome != "queued")
                    {
                        return (outcome, reason, run);
                    }
                    tokio::time::sleep(Duration::from_millis(10)).await;
                }
            })
            .await
            .unwrap_or_else(|_| panic!("no occurrence of {schedule_id} settled at {due}"))
        }

        /// The flow's step rows, as `run.steps` lists them to the app: each step's state, its
        /// settlement and, for an offer or a hand-off, whether it has one.
        pub async fn steps(&mut self, flow_run: &str) -> Vec<Value> {
            let listed = self
                .app
                .call("run.steps", json!({"run_id": flow_run}), None)
                .await;
            assert!(listed.ok, "{:?}", listed.error);
            listed.result.unwrap()["items"].as_array().unwrap().clone()
        }

        pub async fn stop(self) {
            self.running.stop().await;
        }
    }

    /// The step row of `step` at `items` among `rows`.
    pub fn row<'a>(rows: &'a [Value], step: &str, items: &[u64]) -> &'a Value {
        rows.iter()
            .find(|row| row["step"] == step && row["items"] == json!(items))
            .unwrap_or_else(|| panic!("no row of {step} at {items:?}: {rows:?}"))
    }

    /// A file's `schedule` from proposals: each without its `overcoil_schedule`.
    pub fn entries(proposals: &[Value]) -> Value {
        Value::Array(
            proposals
                .iter()
                .map(|proposal| {
                    let mut entry = proposal.clone();
                    entry.as_object_mut().unwrap().remove("overcoil_schedule");
                    entry
                })
                .collect(),
        )
    }

    /// A daily timing at 09:10 UTC, the time `DUE` is.
    pub fn daily() -> Value {
        json!({"kind": "daily", "times": ["09:10"], "time_zone": "UTC"})
    }

    /// An hourly timing whose first instant is `DUE`.
    pub fn hourly() -> Value {
        json!({"kind": "interval", "anchor": "2026-03-02T09:10:00Z", "every_seconds": 3600})
    }

    /// The owner's daily clean-up as a flow: a scan, then caches and worktrees beside each other
    /// with nobody there, and the scratchpads, whose child is destructive, offered to the person.
    /// Every child but the destructive one is approved to run on its own and granted
    /// `allow_scoped`, and the flow too.
    pub fn cleanup(temp: &Temp, store: &mut Store) {
        cleanup_under(temp, store, Policy::AllowScoped);
    }

    /// [`cleanup`] with the flow's own approval under `policy`.
    pub fn cleanup_under(temp: &Temp, store: &mut Store, policy: Policy) {
        let scan = approve(
            temp,
            store,
            "scan",
            &cleanup_child(temp, "0301", "scan", "low"),
            Policy::AllowScoped,
            None,
        );
        let caches = approve(
            temp,
            store,
            "caches",
            &cleanup_child(temp, "0302", "caches", "low"),
            Policy::AllowScoped,
            None,
        );
        let worktrees = approve(
            temp,
            store,
            "worktrees",
            &cleanup_child(temp, "0303", "worktrees", "low"),
            Policy::AllowScoped,
            None,
        );
        let scratchpads = approve(
            temp,
            store,
            "scratchpads",
            &cleanup_child(temp, "0304", "scratchpads", "destructive"),
            Policy::Confirm,
            None,
        );
        let block = format!(
            "steps:\n{}{}{}{}",
            step("scan", "0301", Some("scanned"), ""),
            step("caches", "0302", Some("cleared"), "    needs: [scan]\n"),
            step("worktrees", "0303", Some("pruned"), "    needs: [scan]\n"),
            step(
                "scratchpads",
                "0304",
                Some("removed"),
                "    needs: [scan]\n    person: offer\n"
            ),
        );
        approve(
            temp,
            store,
            "cleanup",
            &flow(CLEANUP, "cleanup", "", &block),
            policy,
            Some((
                vec![scan, caches, worktrees, scratchpads],
                vec![
                    grant("scan", "0301", Policy::AllowScoped, &["word"]),
                    grant("caches", "0302", Policy::AllowScoped, &["word"]),
                    grant("worktrees", "0303", Policy::AllowScoped, &["word"]),
                ],
            )),
        );
    }

    /// A child of the clean-up flow: it appends the word it is given to the file named after it.
    pub fn cleanup_child(temp: &Temp, suffix: &str, name: &str, risk: &str) -> Vec<u8> {
        shell(
            suffix,
            name,
            risk,
            &format!(
                "printf '%s' \"$OC_WORD\" >> '{}'",
                file(temp, name).display()
            ),
        )
    }

    /// The forecast of the clean-up flow's schedule while its verdict holds.
    pub fn cleanup_forecast() -> Value {
        json!([
            {"step": "scan", "forecast": "unattended", "reason": null},
            {"step": "caches", "forecast": "unattended", "reason": null},
            {"step": "worktrees", "forecast": "unattended", "reason": null},
            {"step": "scratchpads", "forecast": "offered", "reason": null},
        ])
    }
}

use helpers::*;

/// The owner's daily clean-up, its schedule with a saved `json` input written into its file and
/// turned on with the version's tap in the app: its forecast says which steps run on their own and
/// which is offered, and at 09:10 the scheduler
/// requests the flow's run, which passes its boundary with nobody asked, runs the scan and then the
/// caches and worktrees under their grants, and offers the scratchpads, which wait in Needs you.
/// Nothing asks for a confirmation, and the occurrence is dispatched.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_daily_cleanup_runs_on_its_own_and_offers_the_rest() {
    let temp = Temp::new();
    {
        let mut store = temp.open_store();
        temp.register_root(&mut store);
        cleanup(&temp, &mut store);
    }
    let mut world = World::start(temp).await;
    let schedule = json!({
        "overcoil_schedule": 1,
        "timing": daily(),
        "inputs": {"areas": ["caches", "worktrees"]},
    });
    let wrong = world
        .refused_entries(
            "cleanup",
            entries(&[
                json!({"overcoil_schedule": 1, "timing": daily(), "inputs": {"areas": "caches"}}),
            ]),
        )
        .await;
    assert!(
        wrong
            .iter()
            .any(|diagnostic| diagnostic["field"] == "/schedule/0/inputs/areas"),
        "a flow's saved inputs are checked against its own declarations: {wrong:?}"
    );
    let schedule_id = world
        .turn_on("cleanup", entries(&[schedule]))
        .await
        .unwrap()
        .remove(0);
    let shown = world.show(&schedule_id).await;
    assert_eq!(shown["step_forecasts"], cleanup_forecast(), "{shown:?}");
    assert_eq!(shown["enable_refusal"], Value::Null);
    assert_eq!(
        shown["schedule"]["inputs"]["areas"],
        json!(["caches", "worktrees"])
    );
    assert_eq!(shown["schedule"]["state"], "enabled");

    world.due(DUE + 1_000);
    let (outcome, reason, run) = world.settled(&schedule_id, DUE).await;
    assert_eq!((outcome.as_str(), reason), ("dispatched", None));
    let flow_run = run.unwrap();
    let ended = world.app.wait_for_run(&flow_run).await;
    assert_eq!(ended["state"], "succeeded", "{ended:?}");
    assert_eq!(ended["requested_by"]["kind"], "schedule", "{ended:?}");

    let rows = world.steps(&flow_run).await;
    for step in ["scan", "caches", "worktrees"] {
        assert_eq!(row(&rows, step, &[])["settled"], "ran", "{step}: {rows:?}");
    }
    assert_eq!(row(&rows, "scratchpads", &[])["settled"], "offered");
    for (child, word) in [
        ("scan", "scanned"),
        ("caches", "cleared"),
        ("worktrees", "pruned"),
    ] {
        assert_eq!(
            std::fs::read_to_string(file(&world.temp, child)).unwrap(),
            word,
            "{child} ran once"
        );
    }
    assert!(
        !file(&world.temp, "scratchpads").exists(),
        "nobody took the offer"
    );
    let offers = world.app.call("offer.list", json!({}), None).await;
    let offers = offers.result.unwrap()["items"].clone();
    assert_eq!(offers.as_array().unwrap().len(), 1, "{offers}");
    assert_eq!(offers[0]["step"], "scratchpads");
    assert_eq!(offers[0]["reason"], "person_offer");
    let confirmations: i64 = db(&world.temp)
        .query_row("SELECT count(*) FROM confirmations", [], |row| row.get(0))
        .unwrap();
    assert_eq!(confirmations, 0, "nothing asked the person");
    world.stop().await;
}

/// The owner's hourly triage, a fetch whose issues each go to a detached hand-off within a daily
/// cap of 2: the first occurrence hands two issues off and offers the third over the cap, and the
/// next hour's occurrence hands off nothing new, every key already held by a run or an offer.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn an_hourly_triage_hands_new_issues_off_within_its_daily_cap() {
    let temp = Temp::new();
    {
        let mut store = temp.open_store();
        temp.register_root(&mut store);
        let fetch = approve(
            &temp,
            &mut store,
            "fetch",
            &work(
                "0311",
                "fetch",
                "outputs:\n  type: object\n  required: [issues]\n  properties:\n    \
                 issues: {type: array, maxItems: 8, items: {type: string, maxLength: 8}}\n",
                "printf '{\"overcoil_result\": 3, \"status\": \"complete\", \"outputs\": \
                 {\"issues\": [\"a\", \"b\", \"c\"]}}' > \"$OC_RESULT\"",
            ),
            Policy::AllowScoped,
            None,
        );
        let fix = approve(
            &temp,
            &mut store,
            "fix",
            &shell("0312", "fix", "low", "exit 0"),
            Policy::AllowScoped,
            None,
        );
        let block = format!(
            "steps:\n{}{}",
            step("fetch", "0311", None, ""),
            step(
                "fix",
                "0312",
                Some("{each: issue, path: \"\"}"),
                "    for_each: {over: {from: fetch, output: /issues}, as: issue, max_items: 8, \
                 max_parallel: 1}\n    detach: {dedupe_key: {each: issue, path: \"\"}, \
                 max_live: 4, max_per_day: 2}\n"
            ),
        );
        approve(
            &temp,
            &mut store,
            "triage",
            &flow(TRIAGE, "triage", "", &block),
            Policy::AllowScoped,
            Some((
                vec![fetch, fix],
                vec![
                    grant("fetch", "0311", Policy::AllowScoped, &[]),
                    grant("fix", "0312", Policy::AllowScoped, &["word"]),
                ],
            )),
        );
    }
    let mut world = World::start(temp).await;
    let schedule_id = world
        .turn_on(
            "triage",
            json!([{"timing": hourly(), "inputs": {"areas": ["team"]}, "overlap": "skip_quietly"}]),
        )
        .await
        .unwrap()
        .remove(0);
    let shown = world.show(&schedule_id).await;
    assert_eq!(
        shown["step_forecasts"],
        json!([
            {"step": "fetch", "forecast": "unattended", "reason": null},
            {"step": "fix", "forecast": "unattended", "reason": null},
        ])
    );

    let mut flow_runs = Vec::new();
    for (index, due) in [DUE, DUE + HOUR].into_iter().enumerate() {
        world.due(due + 1_000);
        let (outcome, _, run) = world.settled(&schedule_id, due).await;
        assert_eq!(outcome, "dispatched", "occurrence {index}");
        let flow_run = run.unwrap();
        let ended = world.app.wait_for_run(&flow_run).await;
        assert_eq!(ended["state"], "succeeded", "{ended:?}");
        flow_runs.push(flow_run);
    }

    let first = world.steps(&flow_runs[0]).await;
    let settled: Vec<(Value, Value)> = (0..3)
        .map(|item| {
            let row = row(&first, "fix", &[item]);
            (row["settled"].clone(), row["reason"].clone())
        })
        .collect();
    assert_eq!(
        settled
            .iter()
            .map(|(settlement, _)| settlement.clone())
            .collect::<Vec<_>>(),
        vec![json!("handed_off"), json!("handed_off"), json!("offered")],
        "{first:?}"
    );
    let offers = world.app.call("offer.list", json!({}), None).await;
    let offers = offers.result.unwrap()["items"].clone();
    assert_eq!(offers.as_array().unwrap().len(), 1, "{offers}");
    assert_eq!(offers[0]["reason"], "daily_cap");

    let second = world.steps(&flow_runs[1]).await;
    for item in 0..3 {
        let row = row(&second, "fix", &[item]);
        assert_eq!(row["settled"], "skipped", "{row}");
        assert_eq!(row["reason"], "deduplicated", "{row}");
    }
    world.stop().await;
}

/// A flow with a waiting step, or one whose child asks before each run, so the grant derived for
/// its step asks too, is never turned on: approving the version whose file schedules it is
/// refused at the tap with the reason, appending nothing, and its entry is no schedule.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_flow_that_needs_a_person_is_never_turned_on() {
    let temp = Temp::new();
    {
        let mut store = temp.open_store();
        temp.register_root(&mut store);
        let tidy = approve(
            &temp,
            &mut store,
            "tidy",
            &shell("0321", "tidy", "low", "exit 0"),
            Policy::AllowScoped,
            None,
        );
        let waits = format!(
            "steps:\n{}{}",
            step("look", "0321", Some("look"), ""),
            step(
                "tidy",
                "0321",
                Some("tidy"),
                "    person: wait\n    wait_seconds: 600\n"
            ),
        );
        approve(
            &temp,
            &mut store,
            "waits",
            &flow(WAITS, "waits", "", &waits),
            Policy::AllowScoped,
            Some((
                vec![tidy.clone()],
                vec![
                    grant("look", "0321", Policy::AllowScoped, &["word"]),
                    grant("tidy", "0321", Policy::Confirm, &[]),
                ],
            )),
        );
        // A child whose file asks before each run: the grant derived for its step asks too.
        let asker = approve(
            &temp,
            &mut store,
            "asker",
            &support::touch_id(shell("0322", "asker", "low", "exit 0")),
            Policy::Confirm,
            None,
        );
        let asks = format!(
            "steps:\n{}{}",
            step("look", "0321", Some("look"), ""),
            step("tidy", "0322", Some("tidy"), ""),
        );
        approve(
            &temp,
            &mut store,
            "asks",
            &flow(ASKS, "asks", "", &asks),
            Policy::AllowScoped,
            Some((
                vec![tidy, asker],
                vec![
                    grant("look", "0321", Policy::AllowScoped, &["word"]),
                    grant("tidy", "0322", Policy::Confirm, &[]),
                ],
            )),
        );
    }
    let mut world = World::start(temp).await;
    // The refusal names the entry and the first step the verdict names for its reason, with
    // what it names it for, so the decision window can say which; the registry defines each
    // member, and its step reasons are the record schema's.
    let registry = overcoil_fixtures::spec_json("scheduling/errors.json").unwrap();
    let members = &registry["codes"][0]["details"]["properties"];
    for member in ["reason", "entry", "step", "step_reason"] {
        assert!(members.get(member).is_some(), "{member}");
    }
    let record = overcoil_fixtures::spec_json("policy/record.schema.json").unwrap();
    assert_eq!(
        members["step_reason"]["enum"],
        record["$defs"]["unattended_reason"]["properties"]["reason"]["enum"]
    );
    for (flow, id, reason, step_reason) in [
        ("waits", WAITS, "flow_waits_for_person", "waiting_step"),
        ("asks", ASKS, "flow_not_unattended", "step_grant"),
    ] {
        let records = support::appended_and_consumed(&world.temp);
        assert_eq!(
            world
                .turn_on(flow, json!([{"timing": daily(), "inputs": {"areas": []}}]))
                .await,
            Err(
                json!({"code": "schedule_refused", "reason": reason, "field": null,
                "details": {"reason": reason, "entry": 1, "step": "tidy",
                    "step_reason": step_reason}})
            ),
            "{flow}"
        );
        assert_eq!(
            support::appended_and_consumed(&world.temp),
            records,
            "{flow}: a refusal appends nothing"
        );
        let listed = world
            .client
            .call("schedule.list", json!({"command": id}), None)
            .await
            .result
            .unwrap();
        assert_eq!(
            listed["items"],
            json!([]),
            "{flow}: an entry of a version never approved is no schedule"
        );
    }
    world.stop().await;
}

/// A verdict that fails after the schedule was turned on changes nothing about the schedule:
/// once a child's approval asks before each run, its step's grant no longer lies within it, so
/// the occurrence's flow run is refused at its boundary with `not_approved` and reason
/// `not_unattended`, nothing of the flow starts, and the schedule stays on. A child approved again
/// moves the flow's pin, which puts the schedule under review with cause `child_changed`; the
/// occurrence is then blocked before the flow's boundary for review, its run cancelled and never
/// refused, and no decision about the schedule alone turns it on.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_verdict_that_fails_later_blocks_each_occurrence() {
    let temp = Temp::new();
    {
        let mut store = temp.open_store();
        temp.register_root(&mut store);
        cleanup(&temp, &mut store);
    }
    let mut world = World::start(temp).await;
    let schedule_id = world
        .scheduled(
            "cleanup",
            json!({"overcoil_schedule": 1, "timing": hourly(), "inputs": {"areas": []}}),
        )
        .await;

    ask_first(&mut world.temp.open_store(), &child_id("0302"));
    let shown = world.show(&schedule_id).await;
    assert_eq!(
        shown["schedule"]["state"], "enabled",
        "the schedule stays on"
    );
    assert_eq!(shown["enable_refusal"], "flow_not_unattended");
    assert_eq!(shown["step_forecasts"][1]["forecast"], "blocked");
    world.due(DUE + 1_000);
    let (outcome, reason, run) = world.settled(&schedule_id, DUE).await;
    assert_eq!(
        (outcome.as_str(), reason.as_deref()),
        ("blocked", Some("not_approved"))
    );
    let rejected = world.app.wait_for_run(run.as_deref().unwrap()).await;
    assert_eq!(rejected["state"], "rejected");
    let rejection: Value = db(&world.temp)
        .query_row(
            "SELECT rejection_json FROM runs WHERE run_id = ?1",
            [run.as_deref().unwrap()],
            |row| row.get::<_, String>(0),
        )
        .map(|text| serde_json::from_str(&text).unwrap())
        .unwrap();
    assert_eq!(
        rejection["details"]["reason"], "not_unattended",
        "{rejection}"
    );
    assert!(
        !file(&world.temp, "scan").exists(),
        "nothing of the flow started"
    );
    assert!(
        world
            .notifier
            .items()
            .contains(&format!("failures.{CLEANUP}")),
        "the refusal is the flow's failure: {:?}",
        world.notifier.items()
    );

    // The child approved again, its file unchanged: the flow's pin no longer holds.
    {
        let mut store = world.temp.open_store();
        approve(
            &world.temp,
            &mut store,
            "caches",
            &cleanup_child(&world.temp, "0302", "caches", "low"),
            Policy::AllowScoped,
            None,
        );
    }
    let shown = world.show(&schedule_id).await;
    assert_eq!(
        (&shown["schedule"]["state"], &shown["schedule"]["cause"]),
        (&json!("needs_review"), &json!("child_changed"))
    );
    assert_eq!(shown["step_forecasts"][1]["reason"], "child_changed");
    world.due(DUE + HOUR + 1_000);
    let (outcome, reason, run) = world.settled(&schedule_id, DUE + HOUR).await;
    assert_eq!(
        (outcome.as_str(), reason.as_deref()),
        ("blocked", Some("needs_review"))
    );
    assert_eq!(
        cause_of(&world.temp, &schedule_id, DUE + HOUR),
        "child_changed"
    );
    assert_eq!(
        world.app.wait_for_run(run.as_deref().unwrap()).await["state"],
        "cancelled",
        "held for review, the run is cancelled before its boundary and never refused"
    );
    // Reconnecting is no decision: the flow's version, approved again, carries its schedule.
    assert_eq!(
        world
            .decide(&schedule_id, json!({"kind": "reconnect", "generation": 2}))
            .await,
        Some(json!({"code": "invalid_params", "reason": null}))
    );
    world.stop().await;
}

/// A flow's run is ahead of its next occurrence for as long as it runs: under `skip_quietly`
/// the next hour's occurrence is skipped with reason `overlap`, records no run and raises no
/// attention item, and the one after the run ended is dispatched again.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_flow_still_running_skips_its_next_occurrence_quietly() {
    let temp = Temp::new();
    let gate = file(&temp, "go");
    {
        let mut store = temp.open_store();
        temp.register_root(&mut store);
        let slow = approve(
            &temp,
            &mut store,
            "slow",
            &outlasting(shell(
                "0331",
                "slow",
                "low",
                &format!(
                    "while [ ! -e '{}' ]; do /bin/sleep 0.01; done",
                    gate.display()
                ),
            )),
            Policy::AllowScoped,
            None,
        );
        approve(
            &temp,
            &mut store,
            "triage",
            &flow(
                TRIAGE,
                "triage",
                "",
                &format!("steps:\n{}", step("slow", "0331", Some("hi"), "")),
            ),
            Policy::AllowScoped,
            Some((
                vec![slow],
                vec![grant("slow", "0331", Policy::AllowScoped, &["word"])],
            )),
        );
    }
    let mut world = World::start(temp).await;
    let schedule_id = world
        .scheduled(
            "triage",
            json!({
                "overcoil_schedule": 1,
                "timing": hourly(),
                "inputs": {"areas": []},
                "overlap": "skip_quietly",
            }),
        )
        .await;
    world.due(DUE + 1_000);
    let (outcome, _, run) = world.settled(&schedule_id, DUE).await;
    assert_eq!(outcome, "dispatched");
    let first = run.unwrap();

    world.due(DUE + HOUR + 1_000);
    let skipped: (i64, String, Option<String>) = tokio::time::timeout(BOUND, async {
        loop {
            let found = db(&world.temp)
                .query_row(
                    "SELECT first_due_at, reason, cause FROM skipped_occurrences
                     WHERE schedule_id = ?1",
                    [&schedule_id],
                    |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
                )
                .ok();
            if let Some(found) = found {
                return found;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .unwrap_or_else(|_| panic!("no quiet skip: {:?}", world.occurrences(&schedule_id)));
    assert_eq!(skipped, (DUE + HOUR, "overlap".to_owned(), None));
    assert!(
        world
            .notifier
            .items()
            .iter()
            .all(|item| !item.starts_with("failures.") && !item.starts_with("blocked.")),
        "a quiet skip raises nothing: {:?}",
        world.notifier.items()
    );

    std::fs::write(&gate, b"").unwrap();
    assert_eq!(world.app.wait_for_run(&first).await["state"], "succeeded");
    world.due(DUE + 2 * HOUR + 1_000);
    let (outcome, _, run) = world.settled(&schedule_id, DUE + 2 * HOUR).await;
    assert_eq!(outcome, "dispatched");
    assert_eq!(
        world.app.wait_for_run(run.as_deref().unwrap()).await["state"],
        "succeeded"
    );
    world.stop().await;
}

/// A version 2 work command's schedule saves a `json` input, and each occurrence's run receives
/// it as a file, as a request's run does; a command that became a service in a later revision has
/// its occurrences blocked with `service_only`, with no run.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_scheduled_work_command_gets_its_saved_json_input() {
    let temp = Temp::new();
    let seen = file(&temp, "seen");
    let members = "params:\n  - name: areas\n    type: json\n    \
                   schema: {type: array, maxItems: 8, items: {type: string, maxLength: 32}}\n";
    let sweep = work(
        "0341",
        "sweep",
        members,
        &format!("cat \"$OC_AREAS\" > '{}'", seen.display()),
    );
    {
        let mut store = temp.open_store();
        temp.register_root(&mut store);
        approve(
            &temp,
            &mut store,
            "sweep",
            &sweep,
            Policy::AllowScoped,
            None,
        );
    }
    let mut world = World::start(temp).await;
    let schedule_id = world
        .scheduled(
            "sweep",
            json!({
                "overcoil_schedule": 1,
                "timing": hourly(),
                "inputs": {"areas": ["caches", "worktrees"]},
            }),
        )
        .await;
    assert!(
        world
            .show(&schedule_id)
            .await
            .get("step_forecasts")
            .is_none()
    );
    world.due(DUE + 1_000);
    let (outcome, _, run) = world.settled(&schedule_id, DUE).await;
    assert_eq!(outcome, "dispatched");
    let ended = world.app.wait_for_run(run.as_deref().unwrap()).await;
    assert_eq!(ended["state"], "succeeded", "{ended:?}");
    assert_eq!(
        std::fs::read_to_string(&seen).unwrap(),
        r#"["caches","worktrees"]"#
    );

    // The same identity, now a service: it runs only in a flow's scope.
    let service = String::from_utf8(sweep).unwrap().replace(
        "timeout_seconds: 30\n",
        "timeout_seconds: 30\nlifetime: service\nready:\n  type: object\n  required: [up]\n  \
         properties:\n    up: {type: boolean}\n",
    );
    world.edit("sweep", service.as_bytes()).await;
    world.due(DUE + HOUR + 1_000);
    let (outcome, reason, run) = world.settled(&schedule_id, DUE + HOUR).await;
    assert_eq!(
        (outcome.as_str(), reason.as_deref(), run),
        ("blocked", Some("service_only"), None)
    );
    world.stop().await;
}

/// The cases of `spec/policy/fixtures/flow-gates.json` whose run is unattended, which a schedule
/// requests here; `tests/it/flows.rs` names them as driven apart.
const UNATTENDED_GATE_CASES: [&str; 5] = [
    "an-unattended-run-of-a-flow-that-cant-run-unattended",
    "a-removal-with-no-choice-stops-the-flow",
    "a-later-stop-ends-a-flow-let-finish",
    "a-clean-up-step-after-the-schedule-paused",
    "an-unattended-step-the-scope-does-not-cover",
];

#[cfg(test)]
mod gate_cases {
    use super::*;

    /// A case's world of `flow-gates.json`: its base with its edits applied.
    pub fn gate_world(manifest: &overcoil_fixtures::Manifest, input: &Value) -> Value {
        let named = &input["world"];
        let mut built = manifest.document["worlds"][named["base"].as_str().unwrap()].clone();
        for edit in named["edits"].as_array().unwrap() {
            overcoil_fixtures::set_pointer(
                &mut built,
                edit["set"].as_str().unwrap(),
                edit["value"].clone(),
            )
            .unwrap();
        }
        built
    }

    /// The gate a refusal's code belongs to, or the boundary check.
    pub fn gate_or_check(code: &str) -> Option<String> {
        overcoil_runtime::gates::gate_of(code).or_else(|| {
            overcoil_fixtures::spec_json("policy/gates.json").unwrap()["boundary_checks"]
                .as_array()
                .unwrap()
                .iter()
                .find(|check| check["code"] == code)
                .and_then(|check| check["check"].as_str())
                .map(str::to_owned)
        })
    }

    pub async fn drive_unattended_gate_case(case: &str, world: &Value, expected: &Value) {
        let temp = Temp::new();
        let release = file(&temp, "release");
        let flow_boundary = world["boundary"] == "flow";
        {
            let mut store = temp.open_store();
            temp.register_root(&mut store);
            let held = approve(
                &temp,
                &mut store,
                "held",
                &outlasting(shell(
                    "0351",
                    "held",
                    "low",
                    &format!(
                        "while [ ! -e '{}' ]; do /bin/sleep 0.01; done",
                        release.display()
                    ),
                )),
                Policy::AllowScoped,
                None,
            );
            let later = approve(
                &temp,
                &mut store,
                "later",
                &shell("0352", "later", "low", "exit 0"),
                Policy::AllowScoped,
                None,
            );
            let cleanup = if world["step_is_cleanup"] == true {
                "    always: true\n"
            } else {
                ""
            };
            // A clean-up step is written after every other step of its list.
            let block = format!(
                "steps:\n{}{}",
                step("later", "0352", Some("hi"), ""),
                step("target", "0351", Some("hi"), cleanup),
            );
            // A grant whose scope holds another word covers no run of the step.
            let mut target = grant("target", "0351", Policy::AllowScoped, &["word"]);
            if world["grant"]["scope_covers"] == false {
                let scope = target.scope.as_mut().unwrap();
                scope.any_valid.clear();
                scope.exact.insert(
                    "word".to_owned(),
                    overcoil_store::invocation::BoundValue::Text("other".to_owned()),
                );
            }
            approve(
                &temp,
                &mut store,
                "flow",
                &flow(TRIAGE, "gated", "", &block),
                Policy::AllowScoped,
                Some((
                    vec![held, later],
                    vec![
                        target,
                        grant("later", "0352", Policy::AllowScoped, &["word"]),
                    ],
                )),
            );
        }
        let mut world_ = World::start(temp).await;
        let case_grants = admission_of(&world_.temp.open_store(), TRIAGE)
            .flow
            .unwrap()
            .step_grants;
        let schedule_id = world_
            .scheduled(
                "flow",
                json!({"overcoil_schedule": 1, "timing": daily(), "inputs": {"areas": []}}),
            )
            .await;
        // The version's approval derives each step's grant; the case's own grants, a scope that
        // covers no run of the step included, come back in a later generation over the same
        // file, which keeps the schedule on.
        {
            let mut store = world_.temp.open_store();
            let mut admission = admission_of(&store, TRIAGE);
            admission.generation += 1;
            if let Some(flow) = admission.flow.as_mut() {
                flow.step_grants = case_grants;
            }
            store.append(Payload::Admission(admission), NOW_MS).unwrap();
        }

        if flow_boundary {
            assert_eq!(world["flow"]["can_run_unattended"], false, "{case}");
            // The child of `later` now asks before each run, which its `allow_scoped` grant no
            // longer lies within.
            ask_first(&mut world_.temp.open_store(), &child_id("0352"));
            world_.due(DUE + 1_000);
            let (outcome, reason, run) = world_.settled(&schedule_id, DUE).await;
            assert_eq!(expected["outcome"], "reject", "{case}");
            assert_eq!(
                (outcome.as_str(), reason.as_deref()),
                ("blocked", expected["code"].as_str()),
                "{case}"
            );
            let rejection: Value = db(&world_.temp)
                .query_row(
                    "SELECT rejection_json FROM runs WHERE run_id = ?1",
                    [run.as_deref().unwrap()],
                    |row| row.get::<_, String>(0),
                )
                .map(|text| serde_json::from_str(&text).unwrap())
                .unwrap();
            assert_eq!(rejection["code"], expected["code"], "{case}");
            assert_eq!(rejection["details"]["reason"], expected["reason"], "{case}");
            assert_eq!(
                gate_or_check(expected["code"].as_str().unwrap()).as_deref(),
                expected["gate"].as_str(),
                "{case}"
            );
            world_.stop().await;
            return;
        }

        // A run of the step's child outside the flow, which the step waits behind.
        let outside = world_
            .client
            .call(
                "run.request",
                json!({"command": "held", "inputs": {}, "expected_schema_digest": null}),
                Some("outside"),
            )
            .await;
        assert!(outside.ok, "{case}: {:?}", outside.error);
        let outside = outside.result.unwrap()["run_id"]
            .as_str()
            .unwrap()
            .to_owned();
        world_.due(DUE + 1_000);
        let (outcome, _, run) = world_.settled(&schedule_id, DUE).await;
        assert_eq!(outcome, "dispatched", "{case}");
        let flow_run = run.unwrap();
        let target_run = tokio::time::timeout(BOUND, async {
            loop {
                let rows = world_.steps(&flow_run).await;
                let target = row(&rows, "target", &[]);
                if let Some(run) = target["run_id"].as_str()
                    && target["run_state"] != "starting"
                {
                    return (run.to_owned(), target["run_state"].clone());
                }
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        })
        .await
        .unwrap_or_else(|_| panic!("{case}: the step was never claimed"));

        if world["grant"]["scope_covers"] == false {
            // Nobody is asked: the step run is refused when it is claimed.
            assert_eq!(target_run.1, "rejected", "{case}");
            let rejection: Value = db(&world_.temp)
                .query_row(
                    "SELECT rejection_json FROM runs WHERE run_id = ?1",
                    [&target_run.0],
                    |row| row.get::<_, String>(0),
                )
                .map(|text| serde_json::from_str(&text).unwrap())
                .unwrap();
            assert_eq!(expected["outcome"], "reject", "{case}");
            assert_eq!(rejection["code"], expected["code"], "{case}");
            assert_eq!(
                gate_or_check(expected["code"].as_str().unwrap()).as_deref(),
                expected["gate"].as_str(),
                "{case}"
            );
            std::fs::write(&release, b"").unwrap();
            world_.app.wait_for_run(&outside).await;
            world_.app.wait_for_run(&flow_run).await;
            world_.stop().await;
            return;
        }
        assert_eq!(
            target_run.1, "queued",
            "{case}: it waits behind the run outside"
        );

        let withdrawals = world["requester_withdrawn_since_the_flows_boundary"]
            .as_array()
            .unwrap();
        for (index, withdrawal) in withdrawals.iter().enumerate() {
            if index > 0 {
                // The person turned it on again between the two decisions.
                let generation = admission_of(&world_.temp.open_store(), TRIAGE).generation;
                assert_eq!(
                    world_
                        .decide(
                            &schedule_id,
                            json!({"kind": "resume", "generation": generation})
                        )
                        .await,
                    None,
                    "{case}"
                );
            }
            let kind = match withdrawal["by"].as_str().unwrap() {
                "schedule_pause" => "pause",
                "schedule_remove" => {
                    // Removing a schedule is approving a version of the file without it, which
                    // carries no choice for its running flows: the removal the case names is no
                    // decision the runtime takes, so nothing withdraws the step's requester.
                    let refused = world_
                        .app
                        .call(
                            "decision.schedule",
                            json!({"schedule_id": schedule_id, "decision": {"kind": "remove"}, "presence": null}),
                            None,
                        )
                        .await
                        .error
                        .unwrap();
                    assert_eq!(
                        (refused.code.as_str(), refused.field.as_deref()),
                        ("invalid_params", Some("/params/decision/kind")),
                        "{case}"
                    );
                    std::fs::write(&release, b"").unwrap();
                    world_.app.wait_for_run(&outside).await;
                    world_.app.wait_for_run(&target_run.0).await;
                    world_.app.wait_for_run(&flow_run).await;
                    world_.stop().await;
                    return;
                }
                other => panic!("{case}: no withdrawal by {other}"),
            };
            let mut decision = json!({"kind": kind});
            if let Some(choice) = withdrawal["running_flows"].as_str() {
                decision["running_flows"] = json!(choice);
            }
            let decided = world_
                .app
                .call(
                    "decision.schedule",
                    json!({"schedule_id": schedule_id, "decision": decision, "presence": null}),
                    None,
                )
                .await;
            assert!(decided.ok, "{case}: {:?}", decided.error);
        }
        std::fs::write(&release, b"").unwrap();
        world_.app.wait_for_run(&outside).await;
        let ended = world_.app.wait_for_run(&target_run.0).await;
        match expected["outcome"].as_str().unwrap() {
            "cancel" => {
                assert_eq!(ended["state"], "cancelled", "{case}: {ended:?}");
                assert_eq!(expected["gate"], "caller", "{case}");
            }
            "dispatch" => assert_eq!(ended["state"], "succeeded", "{case}: {ended:?}"),
            other => panic!("{case}: no step run ends {other}"),
        }
        world_.app.wait_for_run(&flow_run).await;
        world_.stop().await;
    }
}

use gate_cases::*;

/// Every case of `flow-gates.json` whose run is unattended, each in a world of its own: a flow a
/// schedule requests, turned on in the app. At the flow's boundary, a step grant no longer within
/// its child's policy fails the verdict. At a step's boundary, the step `target`, after `later`,
/// waits in `queued` behind a run of its child outside the flow, which holds until the release file
/// exists, while the person pauses or resumes the schedule with the choice the case names for its
/// running flows; a removal the case names is refused, since removing a schedule is approving its
/// file without it. A step the grant's scope doesn't cover is refused with nobody asked. Every
/// unattended case the manifest gains is driven here.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn every_unattended_flow_gate_case() {
    let manifest = overcoil_fixtures::Manifest::load("policy", "flow-gates").unwrap();
    for case in &manifest.cases {
        let world = gate_world(&manifest, &case.input().unwrap()["json"]);
        assert_eq!(
            world["run"] == "unattended",
            UNATTENDED_GATE_CASES.contains(&case.name.as_str()),
            "{}: an unattended case is driven here",
            case.name
        );
    }
    for name in UNATTENDED_GATE_CASES {
        let case = manifest
            .cases
            .iter()
            .find(|case| case.name == name)
            .unwrap();
        let world = gate_world(&manifest, &case.input().unwrap()["json"]);
        drive_unattended_gate_case(name, &world, case.expected().unwrap()).await;
    }
}

/// Every case of `spec/scheduling/fixtures/flows.json` through the requirements approving a
/// flow's version checks for its schedule (`schedules::enabling_refusal`, which
/// `approved_schedules` reads for each entry), against the generation the approval appends, with
/// the forecast the schedule then shows.
#[test]
fn every_flow_schedule_case_gets_the_manifest_outcome() {
    use overcoil_runtime::schedules::{self, CommandFacts, FlowFacts};
    let manifest = overcoil_fixtures::Manifest::load("scheduling", "flows").unwrap();
    overcoil_fixtures::check_cases(&manifest, |case| {
        let input = &case.input().ok_or("no input")?["json"];
        let world = &manifest.document["worlds"][input["world"].as_str().ok_or("world")?];
        let mut flow = world["flow"].clone();
        for (member, value) in input["flow"].as_object().into_iter().flatten() {
            flow[member] = value.clone();
        }
        let verdict: UnattendedVerdict =
            serde_json::from_value(flow["verdict"].clone()).map_err(|e| e.to_string())?;
        let steps: Vec<(String, Option<overcoil_format::v2::Person>)> = flow["steps"]
            .as_array()
            .ok_or("steps")?
            .iter()
            .map(|step| {
                (
                    step["step"].as_str().unwrap_or_default().to_owned(),
                    serde_json::from_value(step["person"].clone()).ok(),
                )
            })
            .collect();
        let unattended = overcoil_runtime::unattended::Unattended {
            effective_risk: serde_json::from_value(flow["effective_risk"].clone())
                .map_err(|e| e.to_string())?,
            verdict,
            steps,
        };
        // The approval records the file's run setting: `automatic` as `allow_scoped` with an
        // `any_valid` scope, which covers every valid saved input.
        let run_setting: RunSetting =
            serde_json::from_value(flow["run_setting"].clone()).map_err(|e| e.to_string())?;
        let appended = 1;
        let command = CommandFacts {
            current_generation: Some(appended),
            without_approval: false,
            allow_scoped: run_setting == RunSetting::Automatic,
            service: false,
            flow: Some(FlowFacts::of(&unattended)),
            file_admitted: true,
        };
        let reason = schedules::enabling_refusal(&command, Some(appended), || true);
        let got = json!({
            "accepted": reason.is_none(),
            "code": reason.map(|_| "schedule_refused"),
            "reason": reason,
            "forecast": serde_json::to_value(unattended.forecasts()).map_err(|e| e.to_string())?,
        });
        let expected = case.expected().ok_or("no expected")?;
        (got == *expected)
            .then_some(())
            .ok_or_else(|| format!("got {got}, expected {expected}"))
    })
    .unwrap();
}

/// Every decision case of `spec/scheduling/fixtures/services.json` through the rules of a resume
/// (`schedules::decide`) and the forecast `schedule.show` reports (`schedules::enabling_refusal`),
/// from the facts the case gives; its claim cases are the scheduler's, which
/// `a_scheduled_work_command_gets_its_saved_json_input` drives for a service.
#[test]
fn every_service_decision_case_gets_the_manifest_outcome() {
    use overcoil_protocol::scheduling::{SavedInputs, ScheduleState};
    use overcoil_runtime::schedules::{self, CommandFacts, Decision, Standing};
    let manifest = overcoil_fixtures::Manifest::load("scheduling", "services").unwrap();
    overcoil_fixtures::check_cases(&manifest, |case| {
        let input = &case.input().ok_or("no input")?["json"];
        if input["kind"] != "decision" {
            return Ok(());
        }
        let fact = |name: &str| input[name].as_bool().ok_or(format!("no {name}"));
        let command = CommandFacts {
            current_generation: Some(2),
            without_approval: false,
            allow_scoped: input["policy"] == "allow_scoped",
            service: fact("service")?,
            flow: None,
            file_admitted: true,
        };
        let named = if fact("generation_current")? { 2 } else { 1 };
        // A schedule a person paused, or, when the resume can't leave its state, an enabled one.
        let state = if fact("state_left")? {
            ScheduleState::Paused
        } else {
            ScheduleState::Enabled
        };
        let standing = Standing {
            state,
            cause: (state == ScheduleState::Paused).then(|| "person".to_owned()),
            generation: Some(1),
        };
        let covers = fact("scope_covers")?;
        let decided = schedules::decide(
            &standing,
            1,
            &SavedInputs::new(),
            &command,
            &Decision::Resume {
                generation: Some(named),
            },
            &|_| covers,
        );
        let reason = decided
            .err()
            .map(|refusal| refusal.error().details["reason"].clone());
        let forecast = schedules::enabling_refusal(&command, Some(named), || covers);
        let got = json!({
            "accepted": reason.is_none(),
            "reason": reason,
            "enable_refusal": forecast,
        });
        (got == *case.expected().ok_or("no expected")?)
            .then_some(())
            .ok_or_else(|| format!("got {got}"))
    })
    .unwrap();
}

/// The `skip-unattended` case of `spec/policy/fixtures/person-steps.json`, which
/// `tests/it/person_steps.rs` names as driven apart: in a flow a schedule requests, a step with
/// `person: skip` settles skipped with reason `unattended`, runs nothing and offers nothing, and
/// the flow goes on; the step needs no grant that runs on its own, so the schedule turns on.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_skip_step_is_skipped_in_an_unattended_run() {
    let manifest = overcoil_fixtures::Manifest::load("policy", "person-steps").unwrap();
    let case = manifest
        .cases
        .iter()
        .find(|case| case.name == "skip-unattended")
        .unwrap();
    let input = &case.input().unwrap()["json"];
    assert_eq!(
        (input["person"].as_str(), input["run"].as_str()),
        (Some("skip"), Some("unattended"))
    );
    let expected = case.expected().unwrap();
    let temp = Temp::new();
    {
        let mut store = temp.open_store();
        temp.register_root(&mut store);
        let deploy = approve(
            &temp,
            &mut store,
            "deploy",
            &cleanup_child(&temp, "0361", "deploy", "low"),
            Policy::AllowScoped,
            None,
        );
        let note = approve(
            &temp,
            &mut store,
            "note",
            &cleanup_child(&temp, "0362", "note", "low"),
            Policy::AllowScoped,
            None,
        );
        let policy: Policy = serde_json::from_value(input["grant_policy"].clone()).unwrap();
        let block = format!(
            "steps:\n{}{}",
            step("deploy", "0361", Some("deployed"), "    person: skip\n"),
            step("note", "0362", Some("noted"), "    needs: []\n"),
        );
        approve(
            &temp,
            &mut store,
            "skips",
            &flow(TRIAGE, "skips", "", &block),
            Policy::AllowScoped,
            Some((
                vec![deploy, note],
                vec![
                    grant("deploy", "0361", policy, &[]),
                    grant("note", "0362", Policy::AllowScoped, &["word"]),
                ],
            )),
        );
    }
    let mut world = World::start(temp).await;
    let schedule_id = world
        .scheduled(
            "skips",
            json!({"overcoil_schedule": 1, "timing": daily(), "inputs": {"areas": []}}),
        )
        .await;
    assert_eq!(
        world.show(&schedule_id).await["step_forecasts"][0],
        json!({"step": "deploy", "forecast": "skipped", "reason": null})
    );
    world.due(DUE + 1_000);
    let (outcome, _, run) = world.settled(&schedule_id, DUE).await;
    assert_eq!(outcome, "dispatched");
    let flow_run = run.unwrap();
    assert_eq!(
        world.app.wait_for_run(&flow_run).await["state"],
        "succeeded"
    );
    let rows = world.steps(&flow_run).await;
    let deploy = row(&rows, "deploy", &[]);
    assert_eq!(deploy["settled"], expected["step"], "{deploy}");
    assert_eq!(deploy["reason"], "unattended", "{deploy}");
    assert_eq!(deploy["offer_id"], expected["offer"], "{deploy}");
    assert!(
        !file(&world.temp, "deploy").exists(),
        "the skipped step ran nothing"
    );
    assert_eq!(
        std::fs::read_to_string(file(&world.temp, "note")).unwrap(),
        "noted"
    );
    world.stop().await;
}

/// A flow approved again with its file unchanged keeps its schedule on: the approval of the
/// version is the schedule's enablement, so the schedule needs no decision of its own, its next
/// occurrence runs the flow, and reconnecting it is no decision the runtime takes.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_flow_approved_again_keeps_its_schedule_on() {
    let temp = Temp::new();
    {
        let mut store = temp.open_store();
        temp.register_root(&mut store);
        cleanup(&temp, &mut store);
    }
    let mut world = World::start(temp).await;
    let schedule_id = world
        .scheduled(
            "cleanup",
            json!({"overcoil_schedule": 1, "timing": hourly(), "inputs": {"areas": []}}),
        )
        .await;
    world.approve_present(CLEANUP).await.unwrap();
    let shown = world.show(&schedule_id).await;
    assert_eq!(
        (&shown["schedule"]["state"], &shown["schedule"]["cause"]),
        (&json!("enabled"), &Value::Null)
    );
    assert_eq!(shown["admission_generation"], 3);
    assert_eq!(shown["enable_refusal"], Value::Null);
    assert_eq!(
        world
            .decide(&schedule_id, json!({"kind": "reconnect", "generation": 3}))
            .await,
        Some(json!({"code": "invalid_params", "reason": null}))
    );

    world.due(DUE + 1_000);
    let (outcome, _, run) = world.settled(&schedule_id, DUE).await;
    assert_eq!(outcome, "dispatched");
    assert_eq!(
        world.app.wait_for_run(run.as_deref().unwrap()).await["state"],
        "succeeded"
    );
    world.stop().await;
}

/// `spec/scheduling/schedules.md`, flows: an edit to a low-risk command of a high-risk flow leaves
/// the flow's schedule on. Its next occurrence runs the flow with nobody asked, the edited bytes in
/// it without approval. An edit that makes the command ask for Touch ID leaves the flow approved
/// but blocks its step with nobody there, so the occurrence's run is refused; one that makes it
/// high-risk puts the schedule under review, and nothing of the flow starts.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_schedule_of_a_high_risk_flow_runs_on_after_an_edit_to_a_low_risk_command() {
    let temp = Temp::new();
    {
        let mut store = temp.open_store();
        temp.register_root(&mut store);
        let low = |suffix, name| cleanup_child(&temp, suffix, name, "low");
        let scan = approve(
            &temp,
            &mut store,
            "scan",
            &low("0301", "scan"),
            Policy::AllowScoped,
            None,
        );
        let caches = approve(
            &temp,
            &mut store,
            "caches",
            &low("0302", "caches"),
            Policy::AllowScoped,
            None,
        );
        let block = format!(
            "steps:\n{}{}",
            step("scan", "0301", Some("scanned"), ""),
            step("caches", "0302", Some("cleared"), "    needs: [scan]\n"),
        );
        let high = String::from_utf8(flow(CLEANUP, "cleanup", "", &block))
            .unwrap()
            .replace("risk: low\n", "risk: high\nrun: automatic\n");
        approve(
            &temp,
            &mut store,
            "cleanup",
            high.as_bytes(),
            Policy::AllowScoped,
            Some((
                vec![scan, caches],
                vec![
                    grant("scan", "0301", Policy::AllowScoped, &["word"]),
                    grant("caches", "0302", Policy::AllowScoped, &["word"]),
                ],
            )),
        );
    }
    let fake = FakeUnapproved::new();
    let mut world = World::with(temp, Some(Arc::clone(&fake))).await;
    let schedule_id = world
        .scheduled(
            "cleanup",
            json!({"overcoil_schedule": 1, "timing": hourly(), "inputs": {"areas": []}}),
        )
        .await;
    let changed = |temp: &Temp, risk: &str| {
        shell(
            "0302",
            "caches",
            risk,
            &format!("printf 'edited' >> '{}'", file(temp, "caches").display()),
        )
    };

    let low = changed(&world.temp, "low");
    world.edit("caches", &low).await;
    let shown = world.show(&schedule_id).await;
    assert_eq!(
        (&shown["schedule"]["state"], &shown["schedule"]["cause"]),
        (&json!("enabled"), &Value::Null)
    );
    assert_eq!(
        shown["step_forecasts"][1]["forecast"], "unattended",
        "{shown:?}"
    );
    world.due(DUE + 1_000);
    let (outcome, reason, run) = world.settled(&schedule_id, DUE).await;
    assert_eq!((outcome.as_str(), reason), ("dispatched", None));
    let ended = world.app.wait_for_run(run.as_deref().unwrap()).await;
    assert_eq!(ended["state"], "succeeded", "{ended:?}");
    assert_ne!(ended["admission"], Value::Null, "{ended:?}");
    let read = |name: &str| std::fs::read_to_string(file(&world.temp, name)).unwrap();
    assert_eq!(
        (read("scan"), read("caches")),
        ("scanned".into(), "edited".into())
    );
    assert_eq!(fake.started().len(), 1, "only the edited command");
    assert!(
        !world
            .notifier
            .items()
            .contains(&format!("blocked.{CLEANUP}")),
        "nothing waits for the person"
    );

    let asking = support::touch_id(changed(&world.temp, "low"));
    world.edit("caches", &asking).await;
    let shown = world.show(&schedule_id).await;
    assert_eq!(shown["schedule"]["state"], "enabled");
    assert_eq!(shown["step_forecasts"][1]["reason"], "step_grant");
    world.due(DUE + HOUR + 1_000);
    let (_, _, run) = world.settled(&schedule_id, DUE + HOUR).await;
    let refused = world.app.wait_for_run(run.as_deref().unwrap()).await;
    assert_eq!(refused["state"], "rejected", "{refused:?}");
    assert_eq!(
        refused["rejection"]["details"]["reason"], "not_unattended",
        "{refused:?}"
    );

    let high = changed(&world.temp, "high\nrun: automatic");
    world.edit("caches", &high).await;
    let shown = world.show(&schedule_id).await;
    assert_eq!(
        (&shown["schedule"]["state"], &shown["schedule"]["cause"]),
        (&json!("needs_review"), &json!("child_changed"))
    );
    world.due(DUE + 2 * HOUR + 1_000);
    let (outcome, reason, _) = world.settled(&schedule_id, DUE + 2 * HOUR).await;
    assert_eq!(
        (outcome.as_str(), reason.as_deref()),
        ("blocked", Some("needs_review"))
    );
    assert_eq!(
        cause_of(&world.temp, &schedule_id, DUE + 2 * HOUR),
        "child_changed"
    );
    assert_eq!(
        std::fs::read_to_string(file(&world.temp, "scan")).unwrap(),
        "scanned",
        "neither later occurrence started anything"
    );
    world.stop().await;
}

/// `spec/scheduling/schedules.md`, flows: in a runtime that runs nothing without approval, a child's
/// file that changed so its approval no longer admits it breaks the flow's pin while the child's generation is still the one pinned. The
/// flow's schedule reads `needs_review` with cause `child_changed` in `schedule.list` and
/// `schedule.show`, so nothing says it will run; a due occurrence is claimed and blocked for
/// review before the flow's boundary, its run cancelled, no run refused, nothing of the flow
/// started and the person told the schedule waits for review. Approving the child and then the
/// flow again carries the schedule over, takes the notice back, and the next occurrence runs the
/// flow.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_flows_schedule_is_held_while_a_childs_file_changed() {
    let temp = Temp::new();
    {
        let mut store = temp.open_store();
        temp.register_root(&mut store);
        cleanup(&temp, &mut store);
    }
    let mut world = World::start(temp).await;
    let schedule_id = world
        .scheduled(
            "cleanup",
            json!({"overcoil_schedule": 1, "timing": hourly(), "inputs": {"areas": []}}),
        )
        .await;
    assert_eq!(
        world.show(&schedule_id).await["schedule"]["state"],
        "enabled"
    );

    // The child's file changes; its admission, the generation the flow pins, stays in force.
    let changed = shell(
        "0302",
        "caches",
        "low",
        &format!(
            "printf '%s' \"$OC_WORD\" >> '{}'; true",
            file(&world.temp, "caches").display()
        ),
    );
    world.edit("caches", &changed).await;
    let shown = world.show(&schedule_id).await;
    assert_eq!(
        (&shown["schedule"]["state"], &shown["schedule"]["cause"]),
        (&json!("needs_review"), &json!("child_changed"))
    );
    let listed = world
        .client
        .call("schedule.list", json!({}), None)
        .await
        .result
        .unwrap();
    let item = listed["items"]
        .as_array()
        .unwrap()
        .iter()
        .find(|item| item["schedule_id"] == schedule_id.as_str())
        .unwrap();
    assert_eq!(
        (&item["state"], &item["enabled"]),
        (&json!("needs_review"), &json!(false)),
        "{item}"
    );

    world.due(DUE + 1_000);
    let (outcome, reason, run) = world.settled(&schedule_id, DUE).await;
    assert_eq!(
        (outcome.as_str(), reason.as_deref()),
        ("blocked", Some("needs_review"))
    );
    assert_eq!(cause_of(&world.temp, &schedule_id, DUE), "child_changed");
    assert_eq!(
        world.app.wait_for_run(run.as_deref().unwrap()).await["state"],
        "cancelled"
    );
    let refused: i64 = db(&world.temp)
        .query_row(
            "SELECT COUNT(*) FROM runs WHERE state = 'rejected'",
            [],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(refused, 0, "no run of the held schedule is refused");
    assert!(
        !file(&world.temp, "scan").exists(),
        "nothing of the flow started"
    );
    let items = world.notifier.items();
    assert!(
        items.contains(&format!("blocked.{CLEANUP}")),
        "the schedule waits for review: {items:?}"
    );
    assert!(
        !items.contains(&format!("failures.{CLEANUP}")),
        "a schedule held for review is no failure: {items:?}"
    );

    // The person approves the changed child on its own page, then the flow with its new pin.
    let pin = approve(
        &world.temp,
        &mut world.temp.open_store(),
        "caches",
        &changed,
        Policy::AllowScoped,
        None,
    );
    assert_eq!(
        world.show(&schedule_id).await["schedule"]["cause"],
        "child_changed",
        "the flow still pins the child's earlier generation"
    );
    let mut decision =
        support::file_schedules::admitted_decision(&world.temp, &mut world.app, CLEANUP).await;
    for child in decision["children"].as_array_mut().unwrap() {
        if child["command_id"] == pin.command_id.as_str() {
            *child = serde_json::to_value(&pin).unwrap();
        }
    }
    let admitted = world.app.admit(json!({"decision": decision})).await;
    assert!(admitted.ok, "{:?}", admitted.error);
    let shown = world.show(&schedule_id).await;
    assert_eq!(
        (&shown["schedule"]["state"], &shown["schedule"]["cause"]),
        (&json!("enabled"), &Value::Null)
    );
    assert!(
        world
            .notifier
            .withdrawn()
            .contains(&format!("blocked.{CLEANUP}")),
        "the notice is taken back once the flow is approved again"
    );

    world.due(DUE + HOUR + 1_000);
    let (outcome, _, run) = world.settled(&schedule_id, DUE + HOUR).await;
    assert_eq!(outcome, "dispatched");
    assert_eq!(
        world.app.wait_for_run(run.as_deref().unwrap()).await["state"],
        "succeeded"
    );
    assert!(file(&world.temp, "scan").exists(), "the flow ran");
    world.stop().await;
}

#[cfg(test)]
mod fixtures {
    use super::*;

    /// A scheduled parent whose second step hands off to a sub-flow: the parent's first step waits
    /// for the file `go`, and the sub-flow's one step writes its word to the file `inner`. The
    /// sub-flow and its child are approved to run on their own and granted `allow_scoped`, and so is
    /// the parent.
    pub fn parent_over_sub_flow(temp: &Temp, store: &mut Store) {
        let hold = approve(
            temp,
            store,
            "hold",
            &outlasting(shell(
                "0391",
                "hold",
                "low",
                &format!(
                    "while [ ! -e '{}' ]; do /bin/sleep 0.01; done",
                    file(temp, "go").display()
                ),
            )),
            Policy::AllowScoped,
            None,
        );
        let inner = approve(
            temp,
            store,
            "inner",
            &cleanup_child(temp, "0392", "inner", "low"),
            Policy::AllowScoped,
            None,
        );
        let sub = approve(
            temp,
            store,
            "sub",
            &flow(
                SUBFLOW,
                "sub",
                "",
                &format!("steps:\n{}", step("say", "0392", Some("said"), "")),
            ),
            Policy::AllowScoped,
            Some((
                vec![inner],
                vec![grant("say", "0392", Policy::AllowScoped, &["word"])],
            )),
        );
        let block = format!(
            "steps:\n{}  - id: handoff\n    flow: {{id: \"{SUBFLOW}\"}}\n    \
             inputs: {{areas: {{input: areas}}}}\n    needs: [hold]\n",
            step("hold", "0391", Some("held"), ""),
        );
        approve(
            temp,
            store,
            "parent",
            &flow(PARENT, "parent", "", &block),
            Policy::AllowScoped,
            Some((
                vec![hold, sub],
                vec![
                    grant("hold", "0391", Policy::AllowScoped, &["word"]),
                    StepGrant {
                        command_id: SUBFLOW.to_owned(),
                        ..grant("handoff", "0391", Policy::AllowScoped, &["areas"])
                    },
                ],
            )),
        );
    }

    /// The parent's schedule written into its file and turned on, and its first occurrence
    /// claimed: answers the schedule and the parent's run, once its first step runs.
    pub async fn parent_running(world: &mut World) -> (String, String) {
        let schedule_id = world
            .scheduled(
                "parent",
                json!({"overcoil_schedule": 1, "timing": daily(), "inputs": {"areas": ["team"]}}),
            )
            .await;
        let shown = world.show(&schedule_id).await;
        assert_eq!(
            shown["step_forecasts"],
            json!([
                {"step": "hold", "forecast": "unattended", "reason": null},
                {"step": "handoff", "forecast": "unattended", "reason": null},
            ])
        );
        world.due(DUE + 1_000);
        let (outcome, _, run) = world.settled(&schedule_id, DUE).await;
        assert_eq!(outcome, "dispatched");
        let parent = run.unwrap();
        tokio::time::timeout(BOUND, async {
            loop {
                let rows = world.steps(&parent).await;
                if row(&rows, "hold", &[])["run_state"] == "running" {
                    return;
                }
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        })
        .await
        .unwrap_or_else(|_| panic!("the parent's first step never ran"));
        (schedule_id, parent)
    }
}

use fixtures::*;

/// A scheduled flow's sub-flow runs unattended under it: the sub-flow's own boundary computes its
/// verdict again, which holds, and its step runs with nobody asked.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_scheduled_flows_sub_flow_runs_unattended() {
    let temp = Temp::new();
    {
        let mut store = temp.open_store();
        temp.register_root(&mut store);
        parent_over_sub_flow(&temp, &mut store);
    }
    let mut world = World::start(temp).await;
    let (_, parent) = parent_running(&mut world).await;
    std::fs::write(file(&world.temp, "go"), b"").unwrap();
    let ended = world.app.wait_for_run(&parent).await;
    assert_eq!(ended["state"], "succeeded", "{ended:?}");
    let rows = world.steps(&parent).await;
    let handoff = row(&rows, "handoff", &[]);
    assert_eq!(handoff["settled"], "ran", "{handoff}");
    assert_eq!(handoff["run_state"], "succeeded", "{handoff}");
    assert_eq!(
        std::fs::read_to_string(file(&world.temp, "inner")).unwrap(),
        "said"
    );
    let confirmations: i64 = db(&world.temp)
        .query_row("SELECT count(*) FROM confirmations", [], |row| row.get(0))
        .unwrap();
    assert_eq!(confirmations, 0, "nothing asked the person");
    world.stop().await;
}

/// A sub-flow whose verdict fails after its scheduled parent passed its own boundary is refused at
/// the sub-flow's boundary: its child's approval now asks before each run, so the sub-flow's grant
/// no longer lies within it, the sub-flow's run is refused with `not_approved` and reason
/// `not_unattended`, its step runs nothing, and the parent fails.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_sub_flow_that_cant_run_unattended_is_refused_under_a_scheduled_flow() {
    let temp = Temp::new();
    {
        let mut store = temp.open_store();
        temp.register_root(&mut store);
        parent_over_sub_flow(&temp, &mut store);
    }
    let mut world = World::start(temp).await;
    let (_, parent) = parent_running(&mut world).await;
    ask_first(&mut world.temp.open_store(), &child_id("0392"));
    std::fs::write(file(&world.temp, "go"), b"").unwrap();
    let ended = world.app.wait_for_run(&parent).await;
    assert_eq!(ended["state"], "failed", "{ended:?}");
    let rows = world.steps(&parent).await;
    let handoff = row(&rows, "handoff", &[]);
    assert_eq!(handoff["run_state"], "rejected", "{handoff}");
    let rejection: Value = db(&world.temp)
        .query_row(
            "SELECT rejection_json FROM runs WHERE run_id = ?1",
            [handoff["run_id"].as_str().unwrap()],
            |row| row.get::<_, String>(0),
        )
        .map(|text| serde_json::from_str(&text).unwrap())
        .unwrap();
    assert_eq!(
        (&rejection["code"], &rejection["details"]["reason"]),
        (&json!("not_approved"), &json!("not_unattended")),
        "{rejection}"
    );
    assert!(
        !file(&world.temp, "inner").exists(),
        "the sub-flow's step ran nothing"
    );
    world.stop().await;
}

/// A flow's schedule is judged as the flow its approval in force admits, never an edit nobody
/// approved: an edit that makes a step wait changes neither the forecast nor the refusal and puts
/// the schedule under review with `file_changed`, and a file that no longer holds the flow, a work
/// command now claiming its ID, still leaves the admitted flow's verdict to decide, which a child
/// that now asks first fails.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_flows_schedule_is_judged_as_the_revision_its_approval_admits() {
    let temp = Temp::new();
    {
        let mut store = temp.open_store();
        temp.register_root(&mut store);
        cleanup(&temp, &mut store);
    }
    let mut world = World::start(temp).await;
    let schedule_id = world
        .scheduled(
            "cleanup",
            json!({"overcoil_schedule": 1, "timing": daily(), "inputs": {"areas": []}}),
        )
        .await;
    let approved = std::fs::read_to_string(world.temp.root.join("cleanup.md")).unwrap();

    let waits = approved.replace(
        "    needs: [scan]\n    person: offer\n",
        "    needs: [scan]\n    person: wait\n    wait_seconds: 600\n",
    );
    assert_ne!(waits, approved);
    world.edit("cleanup", waits.as_bytes()).await;
    let shown = world.show(&schedule_id).await;
    assert_eq!(shown["step_forecasts"], cleanup_forecast(), "{shown:?}");
    assert_eq!(shown["enable_refusal"], Value::Null);
    assert_eq!(
        (&shown["schedule"]["state"], &shown["schedule"]["cause"]),
        (&json!("needs_review"), &json!("file_changed")),
        "nothing runs from a file nobody approved"
    );

    ask_first(&mut world.temp.open_store(), &child_id("0302"));
    let members = "params:\n  - name: areas\n    type: json\n    \
                   schema: {type: array, maxItems: 8, items: {type: string, maxLength: 32}}\n";
    let not_a_flow = String::from_utf8(work("0000", "cleanup", members, "exit 0"))
        .unwrap()
        .replace(&child_id("0000"), CLEANUP);
    world.edit("cleanup", not_a_flow.as_bytes()).await;
    let shown = world.show(&schedule_id).await;
    assert_eq!(shown["enable_refusal"], "flow_not_unattended", "{shown:?}");
    assert_eq!(shown["step_forecasts"][1]["forecast"], "blocked");
    assert_eq!(shown["schedule"]["cause"], "file_changed");
    world.stop().await;
}

/// Saved inputs bind as a request's do, under their command's version: a structure saved for a
/// version 1 parameter that isn't `json` makes the file invalid, and a work command's `path`
/// outside its `within` is refused when its version is approved, `scope_does_not_cover`; a path
/// inside it is turned on, and once a later revision of the file moves its `within` away, the
/// occurrence's claim binds it again and is blocked with the input's code, with no run.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn saved_inputs_bind_under_their_commands_version_at_the_approval_and_the_claim() {
    let temp = Temp::new();
    let kept = file(&temp, "kept");
    let inside = kept.join("inside");
    let elsewhere = file(&temp, "elsewhere");
    std::fs::create_dir_all(&inside).unwrap();
    std::fs::create_dir_all(&elsewhere).unwrap();
    let placed = |within: &std::path::Path| {
        work(
            "0401",
            "place",
            &format!(
                "params:\n  - name: place\n    type: path\n    kind: directory\n    \
                 within: ['{}']\n",
                within.display()
            ),
            "exit 0",
        )
    };
    {
        let mut store = temp.open_store();
        temp.register_root(&mut store);
        approve(
            &temp,
            &mut store,
            "word",
            &shell("0402", "word", "low", "exit 0"),
            Policy::AllowScoped,
            None,
        );
        approve(
            &temp,
            &mut store,
            "place",
            &placed(&kept),
            Policy::AllowScoped,
            None,
        );
    }
    let mut world = World::start(temp).await;
    // A structure saved for a version 1 `text` parameter is no value of it: the file is invalid.
    let refused = world
        .refused_entries(
            "word",
            entries(&[
                json!({"overcoil_schedule": 1, "timing": daily(), "inputs": {"word": ["x"]}}),
            ]),
        )
        .await;
    assert!(
        refused
            .iter()
            .any(|diagnostic| diagnostic["field"] == "/schedule/0/inputs/word"),
        "{refused:?}"
    );
    // A `path` outside its `within` is a value the format can't judge without the file system:
    // the approval binds it and refuses the version.
    let outside = world
        .turn_on(
            "place",
            entries(&[json!({"overcoil_schedule": 1, "timing": daily(),
                "inputs": {"place": elsewhere.to_string_lossy()}})]),
        )
        .await
        .unwrap_err();
    assert_eq!(
        (&outside["code"], &outside["reason"]),
        (&json!("schedule_refused"), &json!("scope_does_not_cover")),
        "{outside}"
    );

    let schedule_id = world
        .scheduled(
            "place",
            json!({"overcoil_schedule": 1, "timing": hourly(),
                   "inputs": {"place": inside.to_string_lossy()}}),
        )
        .await;
    world.edit("place", &placed(&elsewhere)).await;
    world.due(DUE + 1_000);
    assert_eq!(
        world.settled(&schedule_id, DUE).await,
        ("blocked".to_owned(), Some("invalid_input".to_owned()), None)
    );
    world.stop().await;
}

/// The owner's hourly triage in its real shape: each scheduled run lists the open issues and
/// hands each to the `fix-issue` sub-flow with `detach`, at most 3 live and 6 a day, the rest
/// offered (`spec/protocol/operations.md`, detached runs). A hand-off a scheduled run makes is an
/// unattended flow run of its own (`spec/policy/flows.md`, terms): its boundary computes its
/// verdict again, its `skip` step is skipped, and it takes its requester, the schedule, from the
/// triage run that handed it off.
#[cfg(test)]
mod hand_offs {
    use super::*;

    /// The sub-flow each issue is handed to, and the triages of the forecast cases.
    pub const FIX: &str = "ac6d5b7f-2a8e-4d4f-b1b2-6e7f8091a3d1";
    pub const FIX_ASKS: &str = "ac6d5b7f-2a8e-4d4f-b1b2-6e7f8091a3d2";
    pub const FIX_WAITS: &str = "ac6d5b7f-2a8e-4d4f-b1b2-6e7f8091a3d3";
    pub const ASKS_TRIAGE: &str = "ac6d5b7f-2a8e-4d4f-b1b2-6e7f8091a3d4";
    pub const OFFERS_TRIAGE: &str = "ac6d5b7f-2a8e-4d4f-b1b2-6e7f8091a3d5";
    pub const WAITS_TRIAGE: &str = "ac6d5b7f-2a8e-4d4f-b1b2-6e7f8091a3d6";

    /// The children's ID suffixes: the triage's list, and the fix's attempt, report and note.
    pub const LIST: &str = "0341";
    pub const ATTEMPT: &str = "0342";
    pub const REPORT: &str = "0343";
    pub const NOTE: &str = "0344";

    /// Lists `listed` as the open issues the next run of the list step reads.
    pub fn list_issues(temp: &Temp, listed: &[&str]) {
        std::fs::write(
            file(temp, "issues.json"),
            serde_json::to_vec(&json!(listed)).unwrap(),
        )
        .unwrap();
    }

    /// A version 1 child that writes `<name>-<word>` beside the support directory, [`outlasting`]
    /// any test, since it may wait while a test moves through the hours.
    fn marker(temp: &Temp, suffix: &str, name: &str, then: &str) -> Vec<u8> {
        outlasting(shell(
            suffix,
            name,
            "low",
            &format!(
                "printf x > '{}'-\"$OC_WORD\"{then}",
                file(temp, name).display()
            ),
        ))
    }

    /// The fix's attempt: it writes `seen-<issue>`, then waits for `go-<issue>`.
    pub fn attempt(temp: &Temp) -> Vec<u8> {
        marker(
            temp,
            ATTEMPT,
            "seen",
            &format!(
                "; while [ ! -e '{}'-\"$OC_WORD\" ]; do /bin/sleep 0.01; done",
                file(temp, "go").display()
            ),
        )
    }

    /// Lets the attempt on `issue` end.
    pub fn release(temp: &Temp, issue: &str) {
        std::fs::write(file(temp, &format!("go-{issue}")), b"").unwrap();
    }

    /// Whether the fix's step `name` wrote its marker for `issue`.
    pub fn marked(temp: &Temp, name: &str, issue: &str) -> bool {
        file(temp, &format!("{name}-{issue}")).exists()
    }

    /// Waits within the bound until the attempt on `issue` runs.
    pub async fn attempting(temp: &Temp, issue: &str) {
        tokio::time::timeout(BOUND, async {
            while !marked(temp, "seen", issue) {
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        })
        .await
        .unwrap_or_else(|_| panic!("the attempt on {issue} never ran"));
    }

    /// The flow block of a triage whose `fix` step hands each listed issue to the sub-flow
    /// `sub` under `members`.
    pub fn triage_block(sub: &str, members: &str) -> String {
        format!(
            "steps:\n{}  - id: fix\n    for_each: {{over: {{from: list, output: /issues}}, as: \
             issue, max_items: 16}}\n    flow: {{id: \"{sub}\"}}\n    inputs: {{issue: {{each: \
             issue, path: \"\"}}, areas: {{input: areas}}}}\n    detach: {{dedupe_key: {{each: \
             issue, path: \"\"}}, max_live: 3, max_per_day: 6}}\n{members}",
            step("list", LIST, None, ""),
        )
    }

    /// A sub-flow declaring the text parameter `issue` with `block`.
    pub fn sub_flow(id: &str, name: &str, block: &str) -> Vec<u8> {
        flow(id, name, "  - name: issue\n    type: text\n", block)
    }

    /// The grant of a triage's `fix` step on the sub-flow `sub`.
    pub fn fix_grant(sub: &str) -> StepGrant {
        StepGrant {
            command_id: sub.to_owned(),
            ..grant("fix", LIST, Policy::AllowScoped, &["issue", "areas"])
        }
    }

    /// The list step's child, and the hourly triage over `fix-issue`: an attempt that waits for
    /// its issue to be released, a report, and a note the person skips on a schedule. Every child
    /// and both flows are approved to run on their own; with `parallel`, the person lets the fixes
    /// and their attempts run beside each other, so every live fix runs at once. Answers the list
    /// step's pin.
    pub fn hourly_triage(temp: &Temp, store: &mut Store, parallel: bool) -> ChildPin {
        let list = approve(
            temp,
            store,
            "list",
            &work(
                LIST,
                "list",
                "outputs:\n  type: object\n  required: [issues]\n  properties:\n    \
                 issues: {type: array, maxItems: 16, items: {type: string, maxLength: 16}}\n",
                &format!(
                    "printf '{{\"overcoil_result\": 3, \"status\": \"complete\", \"outputs\": \
                     {{\"issues\": %s}}}}' \"$(cat '{}')\" > \"$OC_RESULT\"",
                    file(temp, "issues.json").display()
                ),
            ),
            Policy::AllowScoped,
            None,
        );
        let attempt = approve(
            temp,
            store,
            "attempt",
            &attempt(temp),
            Policy::AllowScoped,
            None,
        );
        let report = approve(
            temp,
            store,
            "report",
            &marker(temp, REPORT, "reported", ""),
            Policy::AllowScoped,
            None,
        );
        let note = approve(
            temp,
            store,
            "note",
            &marker(temp, NOTE, "noted", ""),
            Policy::AllowScoped,
            None,
        );
        let block = format!(
            "steps:\n{}{}{}",
            step("attempt", ATTEMPT, Some("{input: issue}"), ""),
            step(
                "report",
                REPORT,
                Some("{input: issue}"),
                "    needs: [attempt]\n"
            ),
            step(
                "note",
                NOTE,
                Some("{input: issue}"),
                "    needs: [report]\n    person: skip\n"
            ),
        );
        let fix = approve(
            temp,
            store,
            "fix-issue",
            &sub_flow(FIX, "fix-issue", &block),
            Policy::AllowScoped,
            Some((
                vec![attempt.clone(), report, note],
                vec![
                    grant("attempt", ATTEMPT, Policy::AllowScoped, &["word"]),
                    grant("report", REPORT, Policy::AllowScoped, &["word"]),
                    grant("note", NOTE, Policy::AllowScoped, &["word"]),
                ],
            )),
        );
        if parallel {
            for command_id in [FIX.to_owned(), attempt.command_id] {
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
        }
        approve(
            temp,
            store,
            "triage",
            &flow(TRIAGE, "triage", "", &triage_block(FIX, "")),
            Policy::AllowScoped,
            Some((
                vec![list.clone(), fix],
                vec![
                    grant("list", LIST, Policy::AllowScoped, &[]),
                    fix_grant(FIX),
                ],
            )),
        );
        list
    }

    /// Proposes the hourly triage's schedule, which skips an hour quietly while a triage still
    /// runs, and turns it on; answers its ID.
    pub async fn turned_on(world: &mut World) -> String {
        let schedule_id = world
            .scheduled(
                "triage",
                json!({
                    "overcoil_schedule": 1,
                    "timing": hourly(),
                    "inputs": {"areas": ["team"]},
                    "overlap": "skip_quietly",
                }),
            )
            .await;
        assert_eq!(
            world.show(&schedule_id).await["step_forecasts"],
            json!([
                {"step": "list", "forecast": "unattended", "reason": null},
                {"step": "fix", "forecast": "unattended", "reason": null},
            ])
        );
        schedule_id
    }

    /// The occurrence due `hours` after the first, with `listed` open: it is dispatched, and its
    /// triage run ends `succeeded` without waiting for a fix. Answers the triage run.
    pub async fn hour(world: &mut World, schedule_id: &str, hours: i64, listed: &[&str]) -> String {
        list_issues(&world.temp, listed);
        let due = DUE + hours * HOUR;
        world.due(due + 1_000);
        let (outcome, reason, run) = world.settled(schedule_id, due).await;
        assert_eq!(outcome, "dispatched", "hour {hours}: {reason:?}");
        let triage = run.unwrap();
        let ended = world.app.wait_for_run(&triage).await;
        assert_eq!(ended["state"], "succeeded", "hour {hours}: {ended:?}");
        triage
    }

    /// How each item of a triage run's `fix` step settled: its settlement and reason.
    pub async fn fixes(world: &mut World, triage: &str) -> Vec<(String, Option<String>)> {
        world
            .steps(triage)
            .await
            .iter()
            .filter(|row| row["step"] == "fix" && row["items"] != json!([]))
            .map(|row| {
                (
                    row["settled"].as_str().unwrap_or_default().to_owned(),
                    row["reason"].as_str().map(str::to_owned),
                )
            })
            .collect()
    }

    /// `settled` with `reason`, as [`fixes`] reads an item.
    pub fn settled_as(items: &[(&str, Option<&str>)]) -> Vec<(String, Option<String>)> {
        items
            .iter()
            .map(|(settled, reason)| ((*settled).to_owned(), reason.map(str::to_owned)))
            .collect()
    }

    /// The fix the item `item` of a triage run's `fix` step handed off.
    pub async fn handed_off(world: &mut World, triage: &str, item: u64) -> String {
        let rows = world.steps(triage).await;
        row(&rows, "fix", &[item])["handed_off_run_id"]
            .as_str()
            .unwrap_or_else(|| panic!("item {item} handed nothing off: {rows:?}"))
            .to_owned()
    }

    /// `run.status` of a run, read in the app.
    pub async fn status(world: &mut World, run_id: &str) -> Map<String, Value> {
        let shown = world
            .app
            .call("run.status", json!({"run_id": run_id}), None)
            .await;
        assert!(shown.ok, "{:?}", shown.error);
        shown.result.unwrap()["run"].as_object().unwrap().clone()
    }

    /// The run's state as the runtime records it now.
    pub fn state_of(temp: &Temp, run_id: &str) -> String {
        db(temp)
            .query_row(
                "SELECT state FROM runs WHERE run_id = ?1",
                [run_id],
                |row| row.get(0),
            )
            .unwrap()
    }

    /// The error a run was refused with.
    pub fn rejection(temp: &Temp, run_id: &str) -> Value {
        db(temp)
            .query_row(
                "SELECT rejection_json FROM runs WHERE run_id = ?1",
                [run_id],
                |row| row.get::<_, String>(0),
            )
            .map(|text| serde_json::from_str(&text).unwrap())
            .unwrap()
    }

    /// The open offers, as the app reads them: each one's inputs' issue and its reason.
    pub async fn open_offers(world: &mut World) -> Vec<(Value, Value, Value)> {
        let listed = world.app.call("offer.list", json!({}), None).await;
        assert!(listed.ok, "{:?}", listed.error);
        let mut offers: Vec<(Value, Value, Value)> = listed.result.unwrap()["items"]
            .as_array()
            .unwrap()
            .iter()
            .map(|offer| {
                (
                    offer["inputs"]["issue"].clone(),
                    offer["reason"].clone(),
                    offer["offer_id"].clone(),
                )
            })
            .collect();
        offers.sort_by_key(|(issue, _, _)| issue.to_string());
        offers
    }

    /// A new admission generation of `command_id` that copies the one in force, as approving it
    /// again with nothing changed records.
    pub fn approve_again(store: &mut Store, command_id: &str) -> u64 {
        let mut admission = admission_of(store, command_id);
        admission.generation += 1;
        let generation = admission.generation;
        store.append(Payload::Admission(admission), NOW_MS).unwrap();
        generation
    }
}

use hand_offs::*;

/// The owner's hourly triage on a moved clock, three occurrences of one day, each fix free to run
/// beside the others:
///
/// - 09:10, five issues: three are handed off and run at once, each as a flow of its own whose
///   parent is the triage run, and two are offered over `max_live`.
/// - 10:10, while the fix of I-3 still runs: the occurrence is dispatched, since a fix is no run
///   of the triage. I-3 and I-4 are deduplicated against the fix and the open offer, I-6 and I-7
///   are handed off and I-8 is offered over `max_live`.
/// - 11:10: I-8 is deduplicated against its offer, I-9 is the day's sixth hand-off and I-10 is
///   offered over `max_per_day`.
///
/// Every fix runs unattended: nobody is asked anything, and each skips its `skip` step. Each
/// triage run that offered raises its own `flow.<run ID>` item and nothing fails. The person then
/// takes I-4's offer in the app: its fix runs as the app's own run, started by hand, so its
/// `skip` step runs.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn an_hourly_triage_hands_off_fixes_within_its_caps_and_offers_the_rest() {
    let temp = Temp::new();
    {
        let mut store = temp.open_store();
        temp.register_root(&mut store);
        hourly_triage(&temp, &mut store, true);
    }
    let mut world = World::start(temp).await;
    let schedule_id = turned_on(&mut world).await;

    let first = hour(
        &mut world,
        &schedule_id,
        0,
        &["I-1", "I-2", "I-3", "I-4", "I-5"],
    )
    .await;
    assert_eq!(
        fixes(&mut world, &first).await,
        settled_as(&[
            ("handed_off", None),
            ("handed_off", None),
            ("handed_off", None),
            ("offered", Some("live_cap")),
            ("offered", Some("live_cap")),
        ])
    );
    let mut fixed = Vec::new();
    for (item, issue) in ["I-1", "I-2", "I-3"].into_iter().enumerate() {
        let fix = handed_off(&mut world, &first, item as u64).await;
        attempting(&world.temp, issue).await;
        let shown = status(&mut world, &fix).await;
        assert_eq!(shown["command"]["id"], FIX, "{shown:?}");
        assert_eq!(shown["requested_by"]["kind"], "flow", "{shown:?}");
        assert_eq!(
            (&shown["parent"]["run_id"], &shown["parent"]["detached"]),
            (&json!(first), &json!(true)),
            "{shown:?}"
        );
        fixed.push((fix, issue));
    }
    for (fix, issue) in &fixed[..2] {
        release(&world.temp, issue);
        assert_eq!(world.app.wait_for_run(fix).await["state"], "succeeded");
        assert!(marked(&world.temp, "reported", issue), "{issue}");
        assert!(
            !marked(&world.temp, "noted", issue),
            "{issue}: a fix a schedule's run handed off is unattended"
        );
        let rows = world.steps(fix).await;
        let note = row(&rows, "note", &[]);
        assert_eq!(
            (&note["settled"], &note["reason"]),
            (&json!("skipped"), &json!("unattended")),
            "{note}"
        );
    }

    let second = hour(
        &mut world,
        &schedule_id,
        1,
        &["I-3", "I-4", "I-6", "I-7", "I-8"],
    )
    .await;
    assert_eq!(
        state_of(&world.temp, &fixed[2].0),
        "running",
        "the fix of I-3 still runs"
    );
    assert_eq!(
        fixes(&mut world, &second).await,
        settled_as(&[
            ("skipped", Some("deduplicated")),
            ("skipped", Some("deduplicated")),
            ("handed_off", None),
            ("handed_off", None),
            ("offered", Some("live_cap")),
        ])
    );
    let rows = world.steps(&second).await;
    assert_eq!(
        row(&rows, "fix", &[0])["duplicate_of"]["run_id"],
        json!(fixed[2].0)
    );
    for (item, issue) in [(2, "I-6"), (3, "I-7")] {
        let fix = handed_off(&mut world, &second, item).await;
        attempting(&world.temp, issue).await;
        fixed.push((fix, issue));
    }
    for (fix, issue) in &fixed[2..] {
        release(&world.temp, issue);
        assert_eq!(world.app.wait_for_run(fix).await["state"], "succeeded");
    }

    let third = hour(&mut world, &schedule_id, 2, &["I-8", "I-9", "I-10"]).await;
    assert_eq!(
        fixes(&mut world, &third).await,
        settled_as(&[
            ("skipped", Some("deduplicated")),
            ("handed_off", None),
            ("offered", Some("daily_cap")),
        ])
    );
    let last = handed_off(&mut world, &third, 1).await;
    release(&world.temp, "I-9");
    assert_eq!(world.app.wait_for_run(&last).await["state"], "succeeded");

    let offers = open_offers(&mut world).await;
    assert_eq!(
        offers
            .iter()
            .map(|(issue, reason, _)| (issue.clone(), reason.clone()))
            .collect::<Vec<_>>(),
        [
            (json!("I-10"), json!("daily_cap")),
            (json!("I-4"), json!("live_cap")),
            (json!("I-5"), json!("live_cap")),
            (json!("I-8"), json!("live_cap")),
        ]
    );
    let confirmations: i64 = db(&world.temp)
        .query_row("SELECT count(*) FROM confirmations", [], |row| row.get(0))
        .unwrap();
    assert_eq!(confirmations, 0, "nothing asked the person");
    let items = world.notifier.items();
    for triage in [&first, &second, &third] {
        assert!(items.contains(&format!("flow.{triage}")), "{items:?}");
    }
    assert!(
        items
            .iter()
            .all(|item| !item.starts_with("failures.") && !item.starts_with("blocked.")),
        "{items:?}"
    );
    let occurrences: Vec<String> = world
        .occurrences(&schedule_id)
        .into_iter()
        .map(|(_, outcome, _, _)| outcome)
        .collect();
    assert_eq!(occurrences, ["dispatched", "dispatched", "dispatched"]);

    // The person takes I-4's offer: its fix is the app's own run, started by hand.
    let offer = offers[1].2.clone();
    let taken = world
        .app
        .call(
            "decision.take_offer",
            json!({"offer_id": offer, "sensitive_inputs": {}}),
            None,
        )
        .await;
    assert!(taken.ok, "{:?}", taken.error);
    let taken = taken.result.unwrap()["run_id"].as_str().unwrap().to_owned();
    attempting(&world.temp, "I-4").await;
    release(&world.temp, "I-4");
    assert_eq!(world.app.wait_for_run(&taken).await["state"], "succeeded");
    let shown = status(&mut world, &taken).await;
    assert_eq!(shown["requested_by"]["principal_kind"], "app", "{shown:?}");
    assert!(shown.get("parent").is_none_or(Value::is_null), "{shown:?}");
    assert_eq!(shown["offer"]["run_id"], json!(first), "{shown:?}");
    assert!(
        marked(&world.temp, "noted", "I-4"),
        "a fix taken from an offer is started by hand, so its skip step runs"
    );
    world.stop().await;
}

/// A fix a scheduled triage handed off is held to the sub-flow's unattended verdict at its own
/// boundary, computed again there: the fix of I-2 waits behind I-1's, and once the attempt's
/// approval asks before each run, the fix is refused with `not_approved` and reason
/// `not_unattended`, running nothing. Its item stays handed off and nothing is offered in its
/// place. The schedule stays on with the step blocked by its sub-flow, so the next occurrence is
/// refused at the triage's own boundary and raises the triage's failures item.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_fix_that_cant_run_unattended_is_refused_at_its_boundary() {
    let temp = Temp::new();
    {
        let mut store = temp.open_store();
        temp.register_root(&mut store);
        hourly_triage(&temp, &mut store, false);
    }
    let mut world = World::start(temp).await;
    let schedule_id = turned_on(&mut world).await;
    let first = hour(&mut world, &schedule_id, 0, &["I-1"]).await;
    let running = handed_off(&mut world, &first, 0).await;
    attempting(&world.temp, "I-1").await;
    let second = hour(&mut world, &schedule_id, 1, &["I-1", "I-2"]).await;
    assert_eq!(
        fixes(&mut world, &second).await,
        settled_as(&[("skipped", Some("deduplicated")), ("handed_off", None)])
    );
    let waiting = handed_off(&mut world, &second, 1).await;
    assert_eq!(
        state_of(&world.temp, &waiting),
        "queued",
        "it waits behind the fix of I-1"
    );

    ask_first(&mut world.temp.open_store(), &child_id(ATTEMPT));
    release(&world.temp, "I-1");
    assert_eq!(world.app.wait_for_run(&running).await["state"], "succeeded");
    assert_eq!(world.app.wait_for_run(&waiting).await["state"], "rejected");
    let refused = rejection(&world.temp, &waiting);
    assert_eq!(
        (&refused["code"], &refused["details"]["reason"]),
        (&json!("not_approved"), &json!("not_unattended")),
        "{refused}"
    );
    assert!(
        !marked(&world.temp, "seen", "I-2"),
        "the refused fix ran nothing"
    );
    let rows = world.steps(&second).await;
    let item = row(&rows, "fix", &[1]);
    assert_eq!(
        (&item["settled"], &item["handed_off_run_id"]),
        (&json!("handed_off"), &json!(waiting)),
        "{item}"
    );
    assert!(open_offers(&mut world).await.is_empty());

    let shown = world.show(&schedule_id).await;
    assert_eq!(shown["schedule"]["state"], "enabled");
    assert_eq!(shown["enable_refusal"], "flow_not_unattended");
    assert_eq!(
        shown["step_forecasts"],
        json!([
            {"step": "list", "forecast": "unattended", "reason": null},
            {"step": "fix", "forecast": "blocked", "reason": "sub_flow"},
        ])
    );
    list_issues(&world.temp, &["I-3"]);
    world.due(DUE + 2 * HOUR + 1_000);
    let (outcome, reason, run) = world.settled(&schedule_id, DUE + 2 * HOUR).await;
    assert_eq!(
        (outcome.as_str(), reason.as_deref()),
        ("blocked", Some("not_approved"))
    );
    let refused = world.app.wait_for_run(run.as_deref().unwrap()).await;
    assert_eq!(refused["state"], "rejected");
    assert_eq!(
        rejection(&world.temp, run.as_deref().unwrap())["details"]["reason"],
        "not_unattended"
    );
    assert!(
        world
            .notifier
            .items()
            .contains(&format!("failures.{TRIAGE}")),
        "{:?}",
        world.notifier.items()
    );
    world.stop().await;
}

/// Pausing the triage's schedule withdraws the requester of every fix its runs handed off, since
/// each takes its requester from the triage run (`spec/policy/flows.md`, a withdrawn requester):
/// with `stop`, which an absent choice means, the fix of I-1 finishes its attempt in flight and
/// starts nothing more, and the fix of I-2, which the next hour handed off and which waits at its
/// boundary behind it, passes its boundary and starts nothing, reporting the withdrawal as its
/// stop; with `finish`, both run to the end.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn pausing_the_schedule_reaches_the_fixes_it_handed_off() {
    for (decision, finished) in [
        (json!({"kind": "pause"}), false),
        (json!({"kind": "pause", "running_flows": "finish"}), true),
    ] {
        let temp = Temp::new();
        {
            let mut store = temp.open_store();
            temp.register_root(&mut store);
            hourly_triage(&temp, &mut store, false);
        }
        let mut world = World::start(temp).await;
        let schedule_id = turned_on(&mut world).await;
        let first = hour(&mut world, &schedule_id, 0, &["I-1"]).await;
        let running = handed_off(&mut world, &first, 0).await;
        attempting(&world.temp, "I-1").await;
        let second = hour(&mut world, &schedule_id, 1, &["I-1", "I-2"]).await;
        let waiting = handed_off(&mut world, &second, 1).await;
        assert_eq!(state_of(&world.temp, &waiting), "queued");

        assert_eq!(world.decide(&schedule_id, decision.clone()).await, None);
        // The fixes end a second after the decision, which they report as their stop.
        world.clock.set(DUE + HOUR + 2_000);
        release(&world.temp, "I-1");
        release(&world.temp, "I-2");
        let expected = if finished { "succeeded" } else { "cancelled" };
        for (fix, issue) in [(&running, "I-1"), (&waiting, "I-2")] {
            assert_eq!(
                world.app.wait_for_run(fix).await["state"],
                expected,
                "{decision}: {issue}"
            );
            assert_eq!(
                marked(&world.temp, "reported", issue),
                finished,
                "{decision}: {issue}"
            );
        }
        assert!(marked(&world.temp, "seen", "I-1"));
        assert_eq!(marked(&world.temp, "seen", "I-2"), finished, "{decision}");
        if !finished {
            let rows = world.steps(&running).await;
            let report = row(&rows, "report", &[]);
            assert_eq!(
                (&report["settled"], &report["reason"]),
                (&json!("skipped"), &json!("flow_stopped")),
                "{report}"
            );
            let flow = status(&mut world, &waiting).await["flow"].clone();
            assert_eq!(flow["stop"]["cause"], "requester_withdrawn", "{flow}");
        }
        world.stop().await;
    }
}

/// A change to the triage's own approval reaches no fix it already handed off: approved again over
/// the same file, the triage's schedule stays on, since that approval is its enablement, and the
/// fix of I-1 runs to its end, and so does the fix of I-2 after the generation it was approved again
/// under is revoked. A fix rests only on its own approval and its requester, which no pause or
/// removal withdrew.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_new_approval_of_the_triage_reaches_no_fix_it_handed_off() {
    let temp = Temp::new();
    {
        let mut store = temp.open_store();
        temp.register_root(&mut store);
        hourly_triage(&temp, &mut store, true);
    }
    let mut world = World::start(temp).await;
    let schedule_id = turned_on(&mut world).await;
    let triage = hour(&mut world, &schedule_id, 0, &["I-1", "I-2"]).await;
    let mut fixes = Vec::new();
    for (item, issue) in ["I-1", "I-2"].into_iter().enumerate() {
        fixes.push(handed_off(&mut world, &triage, item as u64).await);
        attempting(&world.temp, issue).await;
    }

    let generation = approve_again(&mut world.temp.open_store(), TRIAGE);
    let shown = world.show(&schedule_id).await;
    assert_eq!(shown["schedule"]["state"], "enabled");
    assert_eq!(shown["admission_generation"], generation);
    release(&world.temp, "I-1");
    assert_eq!(
        world.app.wait_for_run(&fixes[0]).await["state"],
        "succeeded"
    );
    assert!(marked(&world.temp, "reported", "I-1"));

    world
        .temp
        .open_store()
        .append(
            Payload::Revocation(Revocation {
                capability: None,
                command_id: Some(TRIAGE.to_owned()),
                generation: Some(generation),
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
    release(&world.temp, "I-2");
    assert_eq!(
        world.app.wait_for_run(&fixes[1]).await["state"],
        "succeeded"
    );
    assert!(marked(&world.temp, "reported", "I-2"));
    world.stop().await;
}

/// A change to `fix-issue`'s own approval stops a fix a scheduled triage handed off, as it stops
/// any flow's run (`spec/policy/flows.md`, the flow-run caller): approved again, or its
/// generation revoked, while the fix's attempt runs, the fix finishes the attempt in flight, starts
/// nothing more and reports the change as its stop.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_change_to_the_fixs_own_approval_stops_a_scheduled_fix() {
    for cause in ["new_generation", "revocation"] {
        let temp = Temp::new();
        {
            let mut store = temp.open_store();
            temp.register_root(&mut store);
            hourly_triage(&temp, &mut store, false);
        }
        let mut world = World::start(temp).await;
        let schedule_id = turned_on(&mut world).await;
        let triage = hour(&mut world, &schedule_id, 0, &["I-1"]).await;
        let fix = handed_off(&mut world, &triage, 0).await;
        attempting(&world.temp, "I-1").await;

        {
            let mut store = world.temp.open_store();
            if cause == "new_generation" {
                approve_again(&mut store, FIX);
            } else {
                let generation = admission_of(&store, FIX).generation;
                store
                    .append(
                        Payload::Revocation(Revocation {
                            capability: None,
                            command_id: Some(FIX.to_owned()),
                            generation: Some(generation),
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
            }
        }
        release(&world.temp, "I-1");
        assert_eq!(
            world.app.wait_for_run(&fix).await["state"],
            "cancelled",
            "{cause}"
        );
        assert!(!marked(&world.temp, "reported", "I-1"), "{cause}");
        let rows = world.steps(&fix).await;
        let report = row(&rows, "report", &[]);
        assert_eq!(
            (&report["settled"], &report["reason"]),
            (&json!("skipped"), &json!("flow_stopped")),
            "{cause}: {report}"
        );
        let stop = status(&mut world, &fix).await["flow"]["stop"].clone();
        assert_eq!(
            (&stop["cause"], &stop["command_id"]),
            (&json!(cause), &json!(FIX)),
            "{stop}"
        );
        world.stop().await;
    }
}

/// What a triage's schedule forecasts for a detached `fix` step, and whether it turns on, read
/// from the sub-flow it hands off (`spec/scheduling/schedules.md`, flows): a detached step runs
/// without a person, so it is held to its sub-flow's own verdict, whose steps the forecast doesn't
/// list. A sub-flow whose step asks before each run, or one with a waiting step, blocks the step
/// with `sub_flow`, and the schedule is refused with `flow_not_unattended`, never
/// `flow_waits_for_person`, which only the triage's own waiting step gives. The same step with
/// `person: offer` is offered, needs no grant and no verdict of its sub-flow, and turns on. Its
/// caps never change the forecast: what goes over them is offered when the hand-off is made.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_detached_steps_forecast_reads_the_sub_flow_it_hands_off() {
    let temp = Temp::new();
    {
        let mut store = temp.open_store();
        temp.register_root(&mut store);
        let list = hourly_triage(&temp, &mut store, false);
        let asker = approve(
            &temp,
            &mut store,
            "asker",
            &shell("0345", "asker", "low", "exit 0"),
            Policy::Confirm,
            None,
        );
        let fix_asks = approve(
            &temp,
            &mut store,
            "fix-asks",
            &sub_flow(
                FIX_ASKS,
                "fix-asks",
                &format!(
                    "steps:\n{}",
                    step("ask", "0345", Some("{input: issue}"), "")
                ),
            ),
            Policy::AllowScoped,
            Some((
                vec![asker.clone()],
                vec![grant("ask", "0345", Policy::AllowScoped, &["word"])],
            )),
        );
        let fix_waits = approve(
            &temp,
            &mut store,
            "fix-waits",
            &sub_flow(
                FIX_WAITS,
                "fix-waits",
                &format!(
                    "steps:\n{}",
                    step(
                        "ask",
                        "0345",
                        Some("{input: issue}"),
                        "    person: wait\n    wait_seconds: 600\n"
                    )
                ),
            ),
            Policy::AllowScoped,
            Some((
                vec![asker],
                vec![grant("ask", "0345", Policy::Confirm, &[])],
            )),
        );
        let list_grant = grant("list", LIST, Policy::AllowScoped, &[]);
        for (name, id, sub, members) in [
            ("asks-triage", ASKS_TRIAGE, &fix_asks, ""),
            (
                "offers-triage",
                OFFERS_TRIAGE,
                &fix_asks,
                "    person: offer\n",
            ),
            ("waits-triage", WAITS_TRIAGE, &fix_waits, ""),
        ] {
            let offered = !members.is_empty();
            let mut grants = vec![list_grant.clone()];
            if !offered {
                grants.push(fix_grant(&sub.command_id));
            }
            approve(
                &temp,
                &mut store,
                name,
                &flow(id, name, "", &triage_block(&sub.command_id, members)),
                Policy::AllowScoped,
                Some((vec![list.clone(), sub.clone()], grants)),
            );
        }
    }
    let mut world = World::start(temp).await;
    for (flow, fix, reason, refusal) in [
        (
            "asks-triage",
            "blocked",
            Some("sub_flow"),
            Some("flow_not_unattended"),
        ),
        ("offers-triage", "offered", None, None),
        (
            "waits-triage",
            "blocked",
            Some("sub_flow"),
            Some("flow_not_unattended"),
        ),
    ] {
        let turned = world
            .turn_on(flow, json!([{"timing": hourly(), "inputs": {"areas": []}}]))
            .await;
        let Some(refusal) = refusal else {
            let schedule_id = turned.unwrap().remove(0);
            let shown = world.show(&schedule_id).await;
            assert_eq!(
                shown["step_forecasts"],
                json!([
                    {"step": "list", "forecast": "unattended", "reason": null},
                    {"step": "fix", "forecast": fix, "reason": reason},
                ]),
                "{flow}"
            );
            assert_eq!(shown["enable_refusal"], Value::Null, "{flow}");
            continue;
        };
        assert_eq!(
            turned,
            Err(
                json!({"code": "schedule_refused", "reason": refusal, "field": null,
                "details": {"reason": refusal, "entry": 1, "step": "fix",
                    "step_reason": "sub_flow"}})
            ),
            "{flow}: the version's tap is refused, so the sub-flow's {reason:?} keeps it off"
        );
    }
    world.stop().await;
}
