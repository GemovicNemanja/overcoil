//! The scheduler in a running runtime, with time driven by hand: a clock the test moves, whose
//! readings carry the two boot clocks and the boot session, and a waiter the test fires where
//! the kernel's timer and the clock and time zone notifications would. Nothing here sleeps for
//! a due instant.
//!
//! - Every case of `spec/scheduling/fixtures/timelines.json` runs real commands through the
//!   scheduler, the executor and the dispatch boundary, with the case's limits injected, and
//!   compares every settlement the store holds with the manifest's. A `down` or `reboot` event
//!   stops the runtime and starts another on the same store, and `prune` deletes the settled
//!   occurrence records before its instant with the runtime serving, which the storage area's
//!   retention never does, to show the cursor alone keeps an identity settled.
//!   A case's schedules are entries of their command's file, approved in one tap, and an edit or
//!   a removal is the approval of a version that changes or leaves out the entry.
//! - Every case of `decisions.json` through the decision rules (`schedules::decide`).
//! - A version's approval turning on, revising and removing the schedules its file holds, what
//!   it refuses, a changed file blocking every run until it is approved, `schedule.list` and
//!   `schedule.show` over the protocol endpoint, no operation proposing a schedule, one proposed
//!   before schedules moved into the files never turning on, and a person's pauses and resumptions through `decision.schedule` on the approval
//!   endpoint, with no presence.
//! - A lockdown observed at a scheduled run's boundary pauses every schedule.
//! - An occurrence whose run names a protected location, with the Full Disk Access check
//!   `missing`, is blocked with `full_disk_access_missing` and spawns nothing.

#![cfg(debug_assertions)]

use crate::support;

use std::collections::BTreeMap;
use std::sync::atomic::{AtomicI64, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use overcoil_fixtures::{Manifest, check_cases};
use overcoil_protocol::decisions::RunningFlows;
use overcoil_protocol::envelope::ProtocolError;
use overcoil_protocol::scheduling::{SavedInputs, ScheduleState};
use overcoil_protocol::time::to_time;
use overcoil_runtime::clock::{Clock, Power, Readings, Waiter};
use overcoil_runtime::gates::Limits;
use overcoil_runtime::occurrences::{self, parse_instant};
use overcoil_runtime::schedules::{self, CommandFacts, Decision, Record, Refusal, Standing};
use overcoil_runtime::serve::{Running, start};
use overcoil_store::invocation::Scope;
use overcoil_store::keys::KeyItem;
use overcoil_store::policy::{Payload, Policy, RunningFlowsFinish};
use serde_json::{Map, Value, json};
use support::file_schedules;
use support::{
    Client, FakeAccess, FakeNotifier, FakeVerifier, FakeWatcher, Temp, answering, outlasting,
    variant,
};

#[cfg(test)]
pub(crate) mod helpers {
    use super::*;

    /// A clock the test moves: the wall clock and the two boot clocks, in milliseconds, and the
    /// boot session.
    pub struct SimClock {
        pub wall: AtomicI64,
        pub continuous: AtomicI64,
        pub uptime: AtomicI64,
        pub boot: AtomicU64,
    }

    impl SimClock {
        pub fn at(wall: i64) -> Arc<Self> {
            Arc::new(Self {
                wall: AtomicI64::new(wall),
                continuous: AtomicI64::new(60_000),
                uptime: AtomicI64::new(60_000),
                boot: AtomicU64::new(1),
            })
        }

        /// Awake: every clock moves by the same amount.
        pub fn awake(&self, by: i64) {
            self.wall.fetch_add(by, Ordering::SeqCst);
            self.continuous.fetch_add(by, Ordering::SeqCst);
            self.uptime.fetch_add(by, Ordering::SeqCst);
        }

        /// Asleep: the wall clock and the clock that counts sleep move; uptime doesn't.
        pub fn asleep_until(&self, wall: i64) {
            let by = wall - self.wall.load(Ordering::SeqCst);
            assert!(by >= 0, "sleep into the past");
            self.wall.store(wall, Ordering::SeqCst);
            self.continuous.fetch_add(by, Ordering::SeqCst);
        }

        pub fn now(&self) -> i64 {
            self.wall.load(Ordering::SeqCst)
        }
    }

    impl Clock for SimClock {
        fn now_ms(&self) -> i64 {
            self.now()
        }

        fn readings(&self) -> Readings {
            Readings {
                wall_ms: self.now(),
                continuous_ms: self.continuous.load(Ordering::SeqCst),
                uptime_ms: self.uptime.load(Ordering::SeqCst),
                boot: format!("boot-{}", self.boot.load(Ordering::SeqCst)),
            }
        }
    }

    #[derive(Default)]
    pub struct WaitState {
        pub deadline: Option<i64>,
        pub waiting: bool,
        pub armed: u64,
        pub fired: bool,
        pub nudged: bool,
        pub nudges: u64,
    }

    /// A waiter the test fires: it records the deadline the scheduler armed and returns only
    /// when fired or nudged, and counts the nudges. `power` is the power state it reads.
    #[derive(Default)]
    pub struct FakeWaiter {
        pub state: Mutex<WaitState>,
        pub changed: std::sync::Condvar,
        pub power: Mutex<Power>,
    }

    impl Waiter for FakeWaiter {
        fn wait_until(&self, deadline_ms: i64, _now_ms: i64) {
            let mut state = self.state.lock().unwrap();
            state.deadline = Some(deadline_ms);
            state.waiting = true;
            state.armed += 1;
            while !state.fired && !state.nudged {
                state = self.changed.wait(state).unwrap();
            }
            state.fired = false;
            state.nudged = false;
            state.waiting = false;
        }

        fn nudge(&self) {
            let mut state = self.state.lock().unwrap();
            state.nudged = true;
            state.nudges += 1;
            self.changed.notify_all();
        }

        fn power(&self) -> Power {
            *self.power.lock().unwrap()
        }
    }

    impl FakeWaiter {
        pub fn armed(&self) -> u64 {
            self.state.lock().unwrap().armed
        }

        pub fn nudges(&self) -> u64 {
            self.state.lock().unwrap().nudges
        }

        /// Ends the wait under way, as the timer or a notification would.
        pub fn fire(&self) {
            let mut state = self.state.lock().unwrap();
            assert!(state.waiting, "the scheduler is waiting");
            state.fired = true;
            self.changed.notify_all();
        }

        /// The deadline armed by a wait that began after `before` waits, once one has.
        pub async fn armed_after(&self, before: u64) -> i64 {
            for _ in 0..20_000 {
                {
                    let state = self.state.lock().unwrap();
                    if state.waiting && state.armed > before {
                        return state.deadline.unwrap();
                    }
                }
                tokio::time::sleep(Duration::from_millis(1)).await;
            }
            panic!("the scheduler never waited again");
        }
    }

    /// Whether `item` is a command's approval notice's.
    fn is_approval(item: &str) -> bool {
        item.starts_with(overcoil_runtime::notifications::APPROVAL_PREFIX)
    }

    /// A runtime whose scheduler waits on the fake waiter and reads the moved clock.
    pub struct Harness {
        pub temp: Temp,
        pub clock: Arc<SimClock>,
        pub waiter: Arc<FakeWaiter>,
        pub limits: Limits,
        pub running: Option<Running>,
        /// The platform a run without approval starts on; a runtime that can't start one when
        /// none, where every command needs approval.
        pub unapproved: Option<Arc<support::FakeUnapproved>>,
        /// The person whose home folder the runs see; the runtime's own when none.
        pub login_user: Option<overcoil_engine::environment::LoginUser>,
        /// The Full Disk Access probe the runtime starts with; `Unchecked` when none.
        pub access: Option<Arc<FakeAccess>>,
        /// What the runtime would have posted.
        pub notifier: Arc<FakeNotifier>,
        /// The root watcher, through which a test reports the command files it writes.
        pub watcher: Arc<FakeWatcher>,
        /// Each command's ID by name, as [`Harness::command`] wrote it, and the entries its file
        /// holds, as [`Harness::enable_in_file`] wrote them.
        pub written: Mutex<BTreeMap<String, (String, Vec<Value>)>>,
    }

    impl Harness {
        /// The notices the runtime posted about the schedules' runs, in order: every one but
        /// the approval notices the harness's own file edits raise until it approves them,
        /// which `tests/it/needs_you.rs` covers.
        pub fn notices(&self) -> Vec<overcoil_runtime::notifications::Notice> {
            self.notifier
                .posted
                .lock()
                .unwrap()
                .iter()
                .filter(|notice| !is_approval(&notice.item))
                .cloned()
                .collect()
        }

        /// The items of [`Harness::notices`], in order.
        pub fn items(&self) -> Vec<String> {
            self.notices()
                .into_iter()
                .map(|notice| notice.item)
                .collect()
        }

        /// The items withdrawn, in order, but the approval notices' as [`Harness::notices`].
        pub fn withdrawn(&self) -> Vec<String> {
            self.notifier
                .withdrawn()
                .into_iter()
                .filter(|item| !is_approval(item))
                .collect()
        }

        pub fn new(wall: i64, limits: Limits) -> Self {
            let temp = Temp::new();
            let mut store = temp.open_store();
            temp.register_root(&mut store);
            Self {
                temp,
                clock: SimClock::at(wall),
                waiter: Arc::new(FakeWaiter::default()),
                limits,
                running: None,
                unapproved: None,
                login_user: None,
                access: None,
                notifier: FakeNotifier::with(
                    overcoil_runtime::notifications::NotificationState::Authorized,
                ),
                watcher: FakeWatcher::new(),
                written: Mutex::new(BTreeMap::new()),
            }
        }

        /// The file whose presence lets every command's run end: a run is held until the
        /// harness creates it, so a run the timeline expects to overlap another is still running
        /// when the other reaches its boundary, however slow the machine is.
        pub fn release_file(&self) -> std::path::PathBuf {
            self.temp.support.join("release")
        }

        /// Writes a command whose run waits for the release file and then exits with
        /// `exit_code`, and admits it under `allow_scoped` with `scope`.
        pub fn command(&self, index: usize, name: &str, exit_code: i64, scope: Scope) -> String {
            self.command_under(
                index,
                name,
                exit_code,
                "low",
                Policy::AllowScoped,
                Some(scope),
            )
        }

        /// Writes a command declaring `risk` whose run waits for the release file and then
        /// exits with `exit_code`, [`outlasting`] any test, and admits it under `policy` with
        /// `scope`.
        pub fn command_under(
            &self,
            index: usize,
            name: &str,
            exit_code: i64,
            risk: &str,
            policy: Policy,
            scope: Option<Scope>,
        ) -> String {
            self.command_written(index, name, exit_code, risk, |bytes| bytes, policy, scope)
        }

        /// Writes a low-risk command whose file writes `run: touch_id`, and admits it under
        /// `confirm`, as an approval under the run setting records it
        /// (`spec/policy/policies.json`, `run_settings`).
        pub fn touch_id_command(&self, index: usize, name: &str) -> String {
            self.command_written(
                index,
                name,
                0,
                "low",
                support::touch_id,
                Policy::Confirm,
                None,
            )
        }

        /// [`Harness::command_under`] with the file's bytes passed through `edit` before they
        /// are written and admitted.
        #[expect(
            clippy::too_many_arguments,
            reason = "a test helper that writes and admits a command in one step"
        )]
        fn command_written(
            &self,
            index: usize,
            name: &str,
            exit_code: i64,
            risk: &str,
            edit: impl FnOnce(Vec<u8>) -> Vec<u8>,
            policy: Policy,
            scope: Option<Scope>,
        ) -> String {
            let id_suffix = format!("{:04x}", index + 1);
            let argv = format!(
                "[\"/bin/sh\", \"-c\", \"while [ ! -e '{}' ]; do /bin/sleep 0.01; done; exit {exit_code}\"]",
                self.release_file().display()
            );
            let text = String::from_utf8(outlasting(variant(&id_suffix, name, &argv)))
                .unwrap()
                .replace("risk: low", &format!("risk: {risk}"));
            let bytes = self.temp.write_command(name, &edit(text.into_bytes()));
            let mut store = self.temp.open_store();
            self.temp
                .admit(&mut store, &format!("{name}.md"), &bytes, policy, scope);
            let id = format!("4b3a2c1d-0e9f-4a8b-9c7d-6e5f4a3b{id_suffix}");
            self.written
                .lock()
                .unwrap()
                .insert(name.to_owned(), (id.clone(), Vec::new()));
            id
        }

        pub async fn start(&mut self) {
            self.start_with_power(None).await;
        }

        pub async fn start_with_power(&mut self, power: Option<Arc<support::FakePower>>) {
            self.hold();
            let before = self.waiter.armed();
            let mut config = self
                .temp
                .config_with(FakeVerifier::accepting(), self.clock.clone());
            if let Some(power) = power {
                config.power = power;
            }
            config.waiter = self.waiter.clone();
            config.limits = self.limits;
            if let Some(access) = &self.access {
                config.access = access.clone();
            }
            if let Some(fake) = &self.unapproved {
                config.unapproved =
                    Some(fake.clone() as Arc<dyn overcoil_runtime::unapproved::Platform>);
            }
            if let Some(person) = &self.login_user {
                config.login_user = Some(person.clone());
            }
            config.notifier = self.notifier.clone();
            config.watcher = self.watcher.clone();
            let watches = self.watcher.watched().len();
            self.running = Some(start(config).await.unwrap());
            self.watcher.until_watched(watches + 1).await;
            self.settled(before).await;
        }

        /// Writes `entries`, each a schedule as a file's `schedule` holds it, into the file of
        /// the command `name` as its `schedule`, waits until the catalogue serves that version,
        /// and approves it as the person's one tap does; answers the approval. After an
        /// accepted approval the scheduler, nudged, waits again.
        pub async fn approve_schedule(
            &self,
            name: &str,
            command_id: &str,
            entries: &Value,
        ) -> overcoil_protocol::envelope::Response {
            self.hold();
            let before = self.waiter.armed();
            let path = self.temp.root.join(format!("{name}.md"));
            let bytes = file_schedules::with_schedule(&std::fs::read(&path).unwrap(), entries);
            let mut client = self.local().await;
            file_schedules::serve(&self.temp, &self.watcher, &mut client, name, &bytes).await;
            let mut app = self.app().await;
            let response = file_schedules::approve_present(&mut app, command_id).await;
            if response.ok {
                self.settled(before).await;
            }
            response
        }

        /// Adds `proposal`, a schedule proposal's members, to the end of the
        /// `schedule` of the command `name`'s file, and approves that version: answers the new
        /// entry's schedule ID.
        pub async fn enable_in_file(&self, name: &str, proposal: Value) -> String {
            let mut entry = proposal;
            if let Some(entry) = entry.as_object_mut() {
                entry.remove("overcoil_schedule");
            }
            let (command_id, entries) = {
                let mut written = self.written.lock().unwrap();
                let (command_id, entries) = written.get_mut(name).unwrap();
                entries.push(entry);
                (command_id.clone(), entries.clone())
            };
            let ids = self
                .schedule(name, &command_id, &Value::Array(entries))
                .await;
            ids.last().unwrap().clone()
        }

        /// [`Harness::approve_schedule`], accepted: the IDs of the schedules the file holds, in
        /// the order of its entries.
        pub async fn schedule(&self, name: &str, command_id: &str, entries: &Value) -> Vec<String> {
            let response = self.approve_schedule(name, command_id, entries).await;
            assert!(response.ok, "{:?}", response.error);
            file_schedules::in_file_order(&self.temp, command_id)
        }

        pub async fn stop(&mut self) {
            if let Some(running) = self.running.take() {
                running.stop().await;
            }
        }

        pub fn running(&self) -> &Running {
            self.running.as_ref().unwrap()
        }

        pub async fn local(&self) -> Client {
            let mut client = Client::connect(&self.running().protocol_socket()).await;
            assert!(client.authenticate(&self.temp.credential()).await.ok);
            client
        }

        pub async fn app(&self) -> Client {
            let mut app = Client::connect(&self.running().approval_socket()).await;
            assert!(app.hello().await.ok);
            app
        }

        /// Holds every run started from now on until the harness releases it.
        pub fn hold(&self) {
            let _ = std::fs::remove_file(self.release_file());
        }

        /// Lets the held runs end once nothing claimed can still reach its boundary while they
        /// hold their slots: no run waits in the queue, or every running slot is taken. A run
        /// the timeline expects to be running when another reaches its boundary is so until
        /// then, whatever the timing.
        pub fn release_when_ready(&self) {
            let db = self.db();
            let count = |sql: &str| -> u64 {
                let found: i64 = db.query_row(sql, [], |row| row.get(0)).unwrap();
                u64::try_from(found).unwrap()
            };
            let queued = count("SELECT count(*) FROM runs WHERE state = 'queued'");
            let busy = count("SELECT count(*) FROM runs WHERE state IN ('starting', 'running')");
            if queued == 0 || busy >= self.limits.running {
                std::fs::write(self.release_file(), b"").unwrap();
            }
        }

        /// Waits until the scheduler waits again after `before` and no run is active: what it
        /// claimed has run and ended. Held runs are released as soon as that can change nothing
        /// the timeline states.
        pub async fn settled(&self, before: u64) -> i64 {
            let deadline = self.waiter.armed_after(before).await;
            for _ in 0..20_000 {
                self.release_when_ready();
                if self.active_runs() == 0 {
                    return self.waiter.armed_after(before).await.max(deadline);
                }
                tokio::time::sleep(Duration::from_millis(2)).await;
            }
            panic!("runs never ended");
        }

        /// Fires the scheduler's wait and waits for what that evaluation started to end.
        pub async fn fire(&self) {
            self.hold();
            let before = self.waiter.armed();
            self.waiter.fire();
            self.settled(before).await;
        }

        /// The runtime log's `schedules_held` entries, oldest first.
        pub fn held_entries(&self) -> Vec<overcoil_protocol::ops::LogEntry> {
            overcoil_runtime::runtime_log::read(
                &self.temp.support.join("logs"),
                &overcoil_protocol::ops::LogReadParams {
                    lines: Some(1000),
                    events: Some(vec![overcoil_protocol::ops::LogEvent::SchedulesHeld]),
                    ..Default::default()
                },
            )
            .entries
        }

        pub fn db(&self) -> rusqlite::Connection {
            rusqlite::Connection::open(self.temp.support.join("store").join("overcoil.db")).unwrap()
        }

        pub fn active_runs(&self) -> i64 {
            self.db()
                .query_row(
                    "SELECT count(*) FROM runs WHERE state IN ('queued', 'starting', 'running')",
                    [],
                    |row| row.get(0),
                )
                .unwrap()
        }

        /// Awake with the runtime up until `target`: every timer the scheduler arms fires on
        /// the way, `latency` after its deadline.
        pub async fn advance_to(&self, target: i64, latency: i64) {
            loop {
                let deadline = self.waiter.state.lock().unwrap().deadline.unwrap();
                let fire = deadline + latency;
                if fire > target {
                    break;
                }
                assert!(fire > self.clock.now(), "a timer armed for the past");
                self.clock.awake(fire - self.clock.now());
                self.fire().await;
            }
            if target > self.clock.now() {
                self.clock.awake(target - self.clock.now());
            }
        }

        /// A person's decision through the approval endpoint, as the app makes it: a challenge
        /// first, and the person's assertion when the payload it binds enables the schedule.
        /// After an accepted decision the scheduler, nudged, waits again.
        pub async fn decide(
            &self,
            schedule_id: &str,
            decision: &impl serde::Serialize,
        ) -> Result<Map<String, Value>, Box<ProtocolError>> {
            self.hold();
            let before = self.waiter.armed();
            let mut app = self.app().await;
            let issued = app
                .call(
                    "decision.challenge",
                    json!({"schedule": {"schedule_id": schedule_id, "decision": decision}}),
                    None,
                )
                .await;
            let presence = match issued.result {
                Some(issued) if issued["payload"]["enabled"] == true => {
                    answering(&issued["challenge"])
                }
                _ => Value::Null,
            };
            let response = app
                .call(
                    "decision.schedule",
                    json!({"schedule_id": schedule_id, "decision": decision, "presence": presence}),
                    None,
                )
                .await;
            let decided = match response.error {
                None => Ok(response.result.unwrap()),
                Some(error) => Err(Box::new(error)),
            };
            // A refused decision changes nothing and wakes nothing.
            if decided.is_ok() {
                self.settled(before).await;
            } else {
                assert_eq!(self.waiter.armed(), before, "a refusal wakes nothing");
            }
            decided
        }

        /// Stores a schedule of `command_id` as `schedule.propose` stored one before schedules
        /// moved into the files, proposed by the built-in principal at the clock's instant, and
        /// answers its ID: the store's own write, since no operation proposes a schedule now.
        pub fn propose(&self, command_id: &str, schedule: Value, request_id: &str) -> String {
            // One proposal per command: the command ID's last four digits make it apart.
            let schedule_id = format!(
                "sch_01j8x3n1b3c5d7e9f1g3{}",
                &command_id[command_id.len() - 4..]
            );
            let principal_id = self.temp.credential().principal_id;
            let now = self.clock.wall.load(Ordering::SeqCst);
            let outcome = self
                .temp
                .open_store()
                .propose_schedule(
                    &overcoil_store::runs::Request {
                        principal_id: principal_id.clone(),
                        request_id: request_id.to_owned(),
                        op: "schedule.propose".to_owned(),
                        params_digest: "0".repeat(64),
                        submitted_at: now,
                    },
                    &overcoil_store::schedules::NewSchedule {
                        schedule_id: schedule_id.clone(),
                        command_id: command_id.to_owned(),
                        definition: occurrences::check_proposal(&schedule).unwrap(),
                        proposed_by: principal_id,
                        created_at: now,
                    },
                    "{}",
                )
                .unwrap();
            assert_eq!(outcome, overcoil_store::schedules::ProposeOutcome::Created);
            schedule_id
        }

        /// Every settlement the store holds, as the timelines manifest writes them, with the
        /// case-local schedule names.
        pub fn settlements(&self, names: &BTreeMap<String, String>) -> Vec<Value> {
            let db = self.db();
            let mut statement = db
                .prepare(
                    "SELECT o.schedule_id, o.revision, o.due_at, NULL, 1, o.outcome, o.reason,
                            o.cause, r.state
                     FROM occurrences o LEFT JOIN runs r ON r.run_id = o.run_id
                     UNION ALL
                     SELECT schedule_id, revision, first_due_at, last_due_at, count, 'skipped',
                            reason, cause, NULL
                     FROM skipped_occurrences",
                )
                .unwrap();
            statement
                .query_map([], |row| {
                    let id: String = row.get(0)?;
                    let outcome: String = row.get(5)?;
                    let count: i64 = row.get(4)?;
                    let mut settlement = Map::new();
                    settlement.insert(
                        "schedule".to_owned(),
                        Value::from(names.get(&id).cloned().unwrap_or(id)),
                    );
                    settlement.insert("revision".to_owned(), Value::from(row.get::<_, i64>(1)?));
                    settlement.insert(
                        "due_at".to_owned(),
                        Value::from(to_time(row.get::<_, i64>(2)?)),
                    );
                    if count > 1 {
                        settlement.insert(
                            "through_at".to_owned(),
                            Value::from(to_time(row.get::<_, i64>(3)?)),
                        );
                        settlement.insert("count".to_owned(), Value::from(count));
                    }
                    settlement.insert("outcome".to_owned(), Value::from(outcome.clone()));
                    if let Some(reason) = row.get::<_, Option<String>>(6)? {
                        settlement.insert("reason".to_owned(), Value::from(reason));
                    }
                    if let Some(cause) = row.get::<_, Option<String>>(7)? {
                        settlement.insert("cause".to_owned(), Value::from(cause));
                    }
                    if outcome == "dispatched" {
                        settlement.insert(
                            "run_state".to_owned(),
                            Value::from(row.get::<_, Option<String>>(8)?),
                        );
                    }
                    Ok(Value::Object(settlement))
                })
                .unwrap()
                .collect::<Result<Vec<_>, _>>()
                .unwrap()
        }
    }

    /// `schedule.show`'s result for a schedule.
    pub async fn show(client: &mut Client, id: &str) -> Map<String, Value> {
        client
            .call("schedule.show", json!({"schedule_id": id}), None)
            .await
            .result
            .unwrap()
    }

    pub fn instant(text: &str) -> i64 {
        parse_instant(text).unwrap()
    }

    pub fn key(settlement: &Value) -> (String, i64, String) {
        (
            settlement["schedule"].as_str().unwrap().to_owned(),
            settlement["revision"].as_i64().unwrap(),
            settlement["due_at"].as_str().unwrap().to_owned(),
        )
    }

    /// Plays one timeline case and answers every settlement, in the manifest's order.
    pub async fn play(defaults: &Value, input: &Value) -> Vec<Value> {
        let mut config = defaults["config"].clone();
        if let Some(overrides) = input["config"].as_object() {
            for (key, value) in overrides {
                config[key] = value.clone();
            }
        }
        assert_eq!(config["grace_seconds"], 60, "the contract's grace period");
        assert_eq!(config["wait_cap_seconds"], 3600, "the contract's cap");
        let limits = Limits {
            running: config["max_running"].as_u64().unwrap(),
            queued: config["max_queued"].as_u64().unwrap(),
        };
        let latency = 1000
            * input["timer_latency_seconds"]
                .as_i64()
                .or(defaults["timer_latency_seconds"].as_i64())
                .unwrap_or(0);
        let start_wall = instant(input["start"]["wall"].as_str().unwrap());
        let mut harness = Harness::new(start_wall, limits);

        let mut commands: BTreeMap<String, String> = BTreeMap::new();
        for schedule in input["schedules"].as_array().unwrap() {
            let name = schedule["command"].as_str().unwrap().to_owned();
            if !commands.contains_key(&name) {
                let exit_code = schedule["exit_code"].as_i64().unwrap_or(0);
                let id = harness.command(commands.len(), &name, exit_code, Scope::AnyValid);
                commands.insert(name, id);
            }
        }
        harness.start().await;
        // Each command's file holds its schedules in the case's order, approved in one tap, and
        // the commands are approved in the order the case first names them, so the schedules
        // are created, and evaluated, in the case's order.
        let mut entries: Vec<(String, Vec<(String, Value)>)> = Vec::new();
        for schedule in input["schedules"].as_array().unwrap() {
            let mut entry = json!({"timing": schedule["timing"]});
            if !schedule["missed"].is_null() {
                entry["missed"] = schedule["missed"].clone();
            }
            let name = schedule["command"].as_str().unwrap().to_owned();
            let at = match entries.iter().position(|(listed, _)| *listed == name) {
                Some(at) => at,
                None => {
                    entries.push((name, Vec::new()));
                    entries.len() - 1
                }
            };
            entries[at]
                .1
                .push((schedule["id"].as_str().unwrap().to_owned(), entry));
        }
        let mut ids: BTreeMap<String, String> = BTreeMap::new();
        for (name, listed) in &entries {
            let file: Value = listed.iter().map(|(_, entry)| entry.clone()).collect();
            let scheduled = harness.schedule(name, &commands[name], &file).await;
            for ((local, _), id) in listed.iter().zip(scheduled) {
                ids.insert(local.clone(), id);
            }
        }
        let names: BTreeMap<String, String> = ids
            .iter()
            .map(|(local, id)| (id.clone(), local.clone()))
            .collect();
        let mut pruned: Vec<Value> = Vec::new();

        for event in input["events"].as_array().unwrap() {
            let at = |member: &str| instant(event[member].as_str().unwrap());
            // Every event but a dark wake finds the Mac fully awake, or wakes it fully.
            *harness.waiter.power.lock().unwrap() = Power::FullyAwake;
            match event["type"].as_str().unwrap() {
                "advance_to" => harness.advance_to(at("wall"), latency).await,
                "dark_wake" => {
                    harness.clock.asleep_until(at("wall"));
                    let before = harness.settlements(&names);
                    let held_before = harness.held_entries().len();
                    // The timer fires as the Mac wakes, while macOS still reads it as asleep;
                    // then the power state notification ends the wait with the dark wake
                    // recorded.
                    for (power, said) in [
                        (Power::Asleep, "macOS reads the Mac as asleep"),
                        (Power::DarkWake, "the Mac is in a dark wake"),
                    ] {
                        *harness.waiter.power.lock().unwrap() = power;
                        harness.fire().await;
                        assert_eq!(
                            harness.settlements(&names),
                            before,
                            "a wake read as {power:?} settles nothing"
                        );
                        let armed = harness.waiter.state.lock().unwrap().deadline.unwrap();
                        assert!(
                            armed <= harness.clock.now() + 60_000,
                            "a wake read as {power:?} looks again within the grace period"
                        );
                        // Each case's dark wakes come after an occurrence is due, so each held
                        // evaluation is logged, saying what held it.
                        let held = harness.held_entries();
                        let last = held.last().expect("a held evaluation is logged");
                        assert!(last.message.contains(said), "{}", last.message);
                    }
                    assert_eq!(harness.held_entries().len(), held_before + 2);
                }
                "sleep_until" => {
                    harness.clock.asleep_until(at("wall"));
                    harness.fire().await;
                }
                "set_clock" => {
                    harness.clock.wall.store(at("wall"), Ordering::SeqCst);
                    harness.fire().await;
                }
                "set_zone" | "repeat_timer" => harness.fire().await,
                "down" => {
                    harness.stop().await;
                    let by = at("until") - harness.clock.now();
                    harness.clock.awake(by);
                    harness.start().await;
                }
                "reboot" => {
                    harness.stop().await;
                    harness.clock.wall.store(at("until"), Ordering::SeqCst);
                    harness.clock.continuous.store(60_000, Ordering::SeqCst);
                    harness.clock.uptime.store(60_000, Ordering::SeqCst);
                    harness.clock.boot.fetch_add(1, Ordering::SeqCst);
                    harness.start().await;
                }
                "pause" | "resume" => {
                    let id = &ids[event["schedule"].as_str().unwrap()];
                    let decision = if event["type"] == "pause" {
                        Decision::Pause {
                            running_flows: None,
                        }
                    } else {
                        let mut client = harness.local().await;
                        let generation =
                            show(&mut client, id).await["admission_generation"].as_u64();
                        Decision::Resume { generation }
                    };
                    harness.decide(id, &decision).await.unwrap();
                }
                // Editing and removing a schedule are approving a version of its command's file
                // that changes or leaves out its entry.
                "edit" | "remove" => {
                    let local = event["schedule"].as_str().unwrap();
                    let (name, listed) = entries
                        .iter_mut()
                        .find(|(_, listed)| listed.iter().any(|(id, _)| id == local))
                        .unwrap();
                    let position = listed.iter().position(|(id, _)| id == local).unwrap();
                    if event["type"] == "edit" {
                        assert_eq!(
                            show(&mut harness.local().await, &ids[local]).await["revision"],
                            event["from_revision"]
                        );
                        listed[position].1 = json!({"timing": event["timing"]});
                    } else {
                        assert_eq!(position, listed.len() - 1, "only a last entry leaves alone");
                        listed.pop();
                    }
                    let file: Value = if listed.is_empty() {
                        Value::Null
                    } else {
                        listed.iter().map(|(_, entry)| entry.clone()).collect()
                    };
                    let approved = harness.approve_schedule(name, &commands[name], &file).await;
                    assert!(approved.ok, "{:?}", approved.error);
                }
                "revoke" => {
                    let command = &commands[event["command"].as_str().unwrap()];
                    let mut app = harness.app().await;
                    let before = harness.waiter.armed();
                    let revoked = app
                        .call(
                            "decision.revoke_admission",
                            json!({"command_id": command}),
                            None,
                        )
                        .await;
                    assert!(revoked.ok, "{:?}", revoked.error);
                    // The scheduler learns nothing from a revocation until it next evaluates.
                    assert_eq!(harness.waiter.armed(), before);
                }
                "prune" => {
                    let before = at("before");
                    let snapshot = harness.settlements(&names);
                    let db = harness.db();
                    db.execute("DELETE FROM occurrences WHERE due_at < ?1", [before])
                        .unwrap();
                    db.execute(
                        "DELETE FROM skipped_occurrences WHERE last_due_at < ?1",
                        [before],
                    )
                    .unwrap();
                    let kept = harness.settlements(&names);
                    pruned.extend(snapshot.into_iter().filter(|s| !kept.contains(s)));
                }
                other => panic!("event {other}"),
            }
        }
        harness.fire().await;
        let mut settlements = harness.settlements(&names);
        settlements.extend(pruned);
        settlements.sort_by_key(key);
        harness.stop().await;
        settlements
    }
}

use helpers::*;

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn every_timeline_settles_what_the_manifest_says() {
    let manifest = Manifest::load("scheduling", "timelines").unwrap();
    let defaults = manifest.document["defaults"].clone();
    let mut failures = Vec::new();
    for case in &manifest.cases {
        let input = &case.input().unwrap()["json"];
        let expected: Vec<Value> = case.expected().unwrap().as_array().unwrap().clone();
        let mut expected_sorted = expected.clone();
        expected_sorted.sort_by_key(key);
        let got = play(&defaults, input).await;
        if got != expected_sorted {
            failures.push(format!(
                "{}:\n  got      {}\n  expected {}",
                case.name,
                Value::from(got),
                Value::from(expected_sorted)
            ));
        }
    }
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}

#[test]
fn every_decision_case_meets_the_rules() {
    let manifest = Manifest::load("scheduling", "decisions").unwrap();
    let worlds = manifest.document["worlds"].clone();
    check_cases(&manifest, |case| {
        let input = &case.input().ok_or("no input")?["json"];
        let expected = case.expected().ok_or("no expected")?;
        let world = &worlds[input["world"].as_str().ok_or("world")?];
        let mut schedule = world["schedule"].clone();
        let mut command = world["command"].clone();
        for (target, overrides) in [
            (&mut schedule, &input["schedule"]),
            (&mut command, &input["command"]),
        ] {
            if let Some(overrides) = overrides.as_object() {
                for (key, value) in overrides {
                    target[key] = value.clone();
                }
            }
        }
        let state: ScheduleState =
            serde_json::from_value(schedule["state"].clone()).map_err(|e| e.to_string())?;
        let standing = Standing {
            state,
            cause: schedule["cause"].as_str().map(str::to_owned),
            generation: schedule["generation"].as_u64(),
        };
        let inputs: SavedInputs =
            serde_json::from_value(schedule["inputs"].clone()).map_err(|e| e.to_string())?;
        let revision = schedule["revision"].as_u64().ok_or("revision")?;
        let facts = CommandFacts {
            current_generation: command["current_generation"].as_u64(),
            without_approval: false,
            allow_scoped: command["policy"] == "allow_scoped",
            service: false,
            flow: None,
            file_admitted: command["file_admitted"] == true,
        };
        let scope = command["scope"].clone();
        let covers = move |saved: &SavedInputs| match scope["kind"].as_str() {
            Some("any_valid") => true,
            Some("exact") => serde_json::to_value(saved).ok().as_ref() == Some(&scope["inputs"]),
            _ => false,
        };
        // Each case's decision is in the approval endpoint's wire form. A kind no schedule is
        // decided by is refused at its kind before the rest of it is read.
        let retired = json!({
            "accepted": false,
            "code": "invalid_params",
            "reason": null,
            "presence_required": null,
            "record": null,
            "state": standing.state,
            "cause": standing.cause,
            "revision": revision,
        });
        let outcome = if let Err(error) =
            schedules::decided_kind(Some(&input["decision"]), "/params/decision")
        {
            if error.field.as_deref() != Some("/params/decision/kind") {
                return Err(format!("refused at {:?}", error.field));
            }
            retired
        } else {
            let decision: Decision =
                serde_json::from_value(input["decision"].clone()).map_err(|e| e.to_string())?;
            match schedules::decide(&standing, revision, &inputs, &facts, &decision, &covers) {
                Ok(decided) => json!({
                    "accepted": true,
                    "code": null,
                    "reason": null,
                    "presence_required": schedules::requires_presence(decided.record),
                    "record": decided.record.map(Record::kind),
                    "state": decided.standing.as_ref().map(|s| s.state),
                    "cause": decided.standing.as_ref().and_then(|s| s.cause.clone()),
                    "revision": decided.revision,
                }),
                Err(Refusal::Schedule(reason)) => json!({
                    "accepted": false,
                    "code": "schedule_refused",
                    "reason": reason,
                    "presence_required": null,
                    "record": null,
                    "state": standing.state,
                    "cause": standing.cause,
                    "revision": revision,
                }),
                Err(Refusal::Retired) => return Err("a retired kind was decided".to_owned()),
                Err(Refusal::Params(refusal)) => return Err(format!("invalid_params {refusal}")),
            }
        };
        if &outcome == expected {
            Ok(())
        } else {
            Err(format!("got {outcome}, expected {expected}"))
        }
    })
    .unwrap();
}

/// No operation proposes a schedule: `schedule.propose` is unknown on both endpoints, and a
/// schedule is an entry of its command's file. A row only proposed apart from its file before
/// schedules moved into the files, which the move removes, reads as removed: neither endpoint
/// lists or shows it, it is never evaluated and it enables nothing; the refusals of the reads
/// come in the order of `spec/protocol/errors.md`.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn no_operation_proposes_a_schedule_and_an_earlier_proposal_never_enables() {
    let start_wall = instant("2026-06-01T06:00:00Z");
    let mut harness = Harness::new(start_wall, Limits::default());
    let command = harness.command(0, "report", 0, Scope::AnyValid);
    harness.start().await;
    let mut client = harness.local().await;
    let mut app = harness.app().await;
    let daily = json!({
        "overcoil_schedule": 1,
        "timing": {"kind": "daily", "times": ["09:00"], "time_zone": "Europe/Belgrade"},
        "inputs": {"word": "hello"},
    });
    for endpoint in [&mut client, &mut app] {
        let refused = endpoint
            .call(
                "schedule.propose",
                json!({"command": "report", "schedule": daily}),
                None,
            )
            .await;
        assert_eq!(refused.error.unwrap().code, "unknown_operation");
    }

    let id = harness.propose(&command, daily.clone(), "propose-1");
    for client in [&mut client, &mut app] {
        let listed = client.call("schedule.list", json!({}), None).await;
        let items = listed.result.unwrap()["items"].as_array().unwrap().clone();
        assert!(items.is_empty(), "a row only proposed reads as removed");
        let shown = client
            .call("schedule.show", json!({"schedule_id": id}), None)
            .await;
        assert_eq!(shown.error.unwrap().details["resource"], "schedule");
    }
    let unknown = client
        .call(
            "schedule.show",
            json!({"schedule_id": "sch_01j8x3n1b3c5d7e9f1g3h5j7k9"}),
            None,
        )
        .await;
    assert_eq!(unknown.error.unwrap().details["resource"], "schedule");
    let filtered = client
        .call("schedule.list", json!({"command": "nothing"}), None)
        .await;
    assert_eq!(filtered.error.unwrap().code, "command_not_found");

    // Nothing was appended, and nothing comes due from the row through a due instant.
    let schedule_records = harness
        .temp
        .open_store()
        .records()
        .unwrap()
        .iter()
        .filter(|record| matches!(record.payload, Payload::ScheduleEnablement(_)))
        .count();
    assert_eq!(schedule_records, 0);
    harness.advance_to(instant("2026-06-02T08:00:00Z"), 0).await;
    harness.fire().await;
    assert!(harness.settlements(&BTreeMap::new()).is_empty());
    harness.stop().await;
}

/// A sensitive parameter can't be scheduled: a file that declares one and holds a schedule is
/// invalid, with the format's diagnostic at its `schedule`, so no approval can turn it on and
/// nothing is stored.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_command_with_a_sensitive_parameter_cannot_be_scheduled() {
    let mut harness = Harness::new(instant("2026-06-01T06:00:00Z"), Limits::default());
    let bytes = String::from_utf8(variant("0001", "secretive", "[\"/bin/true\"]"))
        .unwrap()
        .replace("    type: text\n", "    type: text\n    sensitive: true\n")
        .replace("    default: hello\n", "");
    let written = harness.temp.write_command("secretive", bytes.as_bytes());
    let mut store = harness.temp.open_store();
    harness.temp.admit(
        &mut store,
        "secretive.md",
        &written,
        Policy::AllowScoped,
        Some(Scope::AnyValid),
    );
    drop(store);
    harness.start().await;
    let path = harness.temp.root.join("secretive.md");
    let scheduled = file_schedules::with_schedule(
        &std::fs::read(&path).unwrap(),
        &json!([{"timing": {"kind": "interval", "anchor": "2026-06-01T00:00:00Z",
            "every_seconds": 3600}}]),
    );
    let mut client = harness.local().await;
    file_schedules::serve(
        &harness.temp,
        &harness.watcher,
        &mut client,
        "secretive",
        &scheduled,
    )
    .await;
    let shown = client
        .call(
            "command.show",
            json!({"command": "fixtures/secretive.md"}),
            None,
        )
        .await
        .result
        .unwrap();
    assert_eq!(shown["catalogue_state"], "invalid", "{shown:?}");
    assert!(
        shown["diagnostics"]
            .as_array()
            .unwrap()
            .iter()
            .any(|diagnostic| diagnostic["field"] == "/schedule"),
        "{shown:?}"
    );
    assert_eq!(
        harness
            .db()
            .query_row("SELECT COUNT(*) FROM schedules", [], |row| row
                .get::<_, i64>(0))
            .unwrap(),
        0
    );
    harness.stop().await;
}

/// A version's approval is the enablement of the schedules its file holds (`ARCHITECTURE.md` §10.2: an
/// agent schedules a command by editing its file and one tap turns it on; a changed schedule
/// blocks every run until approved). One tap turns on every entry, each with a schedule ID by
/// its position and no record of its own; a pause appends one and a resumption another; a
/// version that changes an entry revises its schedule and one that leaves an entry out removes
/// it. A file changed and not yet approved puts every schedule of the command under review, with
/// every occurrence blocked `not_approved` and every manual run refused, and an entry of a
/// version never approved is no schedule. `decision.schedule` refuses enabling, reconnecting,
/// editing and removing, appending nothing.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_version_turns_on_revises_and_removes_its_schedules() {
    let mut harness = Harness::new(instant("2026-06-01T06:00:00Z"), Limits::default());
    let report = harness.command(0, "report", 0, Scope::AnyValid);
    let other = harness.command(1, "other", 0, Scope::AnyValid);
    harness.start().await;
    let hourly = |anchor: &str| {
        json!({
            "timing": {"kind": "interval", "anchor": anchor, "every_seconds": 3600},
            "inputs": {"word": "hello"},
        })
    };
    let daily = json!({"timing": {"kind": "daily", "times": ["09:00"], "time_zone": "UTC"}});
    let records = |harness: &Harness| harness.temp.open_store().records().unwrap();
    let appended = records(&harness).len();

    let ids = harness
        .schedule(
            "report",
            &report,
            &json!([hourly("2026-06-01T00:00:00Z"), daily]),
        )
        .await;
    let [first, second] = <[String; 2]>::try_from(ids.clone()).unwrap();
    let after = records(&harness);
    assert_eq!(after.len(), appended + 1, "one admission and nothing else");
    assert!(matches!(
        after.last().unwrap().payload,
        Payload::Admission(_)
    ));
    let mut client = harness.local().await;
    for (id, next) in [
        (&first, "2026-06-01T07:00:00Z"),
        (&second, "2026-06-01T09:00:00Z"),
    ] {
        let shown = show(&mut client, id).await;
        assert_eq!(shown["state"], "enabled");
        assert_eq!(shown["revision"], 1);
        assert_eq!(shown["schedule"]["generation"], 2);
        assert_eq!(shown["next_due_at"], next);
    }

    harness.advance_to(instant("2026-06-01T07:30:00Z"), 0).await;
    let shown = show(&mut client, &first).await;
    assert_eq!(shown["last_occurrence"]["outcome"], "dispatched");
    assert_eq!(shown["last_occurrence"]["due_at"], "2026-06-01T07:00:00Z");

    harness
        .decide(
            &first,
            &Decision::Pause {
                running_flows: None,
            },
        )
        .await
        .unwrap();
    assert_eq!(
        show(&mut client, &first).await["schedule"]["cause"],
        "person"
    );
    harness.advance_to(instant("2026-06-01T10:30:00Z"), 0).await;
    harness
        .decide(
            &first,
            &Decision::Resume {
                generation: Some(2),
            },
        )
        .await
        .unwrap();
    assert_eq!(
        records(&harness).len(),
        appended + 3,
        "the pause and the resumption"
    );
    let recent = show(&mut client, &first).await["recent_occurrences"].clone();
    assert_eq!(recent[0]["outcome"], "skipped");
    assert_eq!(recent[0]["reason"], "paused");
    assert_eq!(recent[0]["count"], 3);

    // A version that changes the first entry revises its schedule and keeps the second as it is.
    let revised = harness
        .schedule(
            "report",
            &report,
            &json!([hourly("2026-06-01T00:30:00Z"), daily]),
        )
        .await;
    assert_eq!(revised, ids, "identity follows the entry's position");
    assert_eq!(show(&mut client, &first).await["revision"], 2);
    assert_eq!(show(&mut client, &second).await["revision"], 1);
    assert_eq!(
        records(&harness).len(),
        appended + 4,
        "the approval appends its admission alone"
    );

    // A file changed and not approved: every schedule of the command needs review, every
    // occurrence is blocked and every manual run refused, and nothing of the new file runs.
    let path = harness.temp.root.join("report.md");
    let approved = std::fs::read(&path).unwrap();
    let changed =
        file_schedules::with_schedule(&approved, &json!([hourly("2026-06-01T00:15:00Z")]));
    file_schedules::serve(
        &harness.temp,
        &harness.watcher,
        &mut client,
        "report",
        &changed,
    )
    .await;
    for id in [&first, &second] {
        let shown = show(&mut client, id).await;
        assert_eq!(
            (shown["state"].clone(), shown["schedule"]["cause"].clone()),
            (json!("needs_review"), json!("file_changed"))
        );
    }
    harness.advance_to(instant("2026-06-01T11:45:00Z"), 0).await;
    let shown = show(&mut client, &first).await;
    assert_eq!(shown["last_occurrence"]["due_at"], "2026-06-01T11:30:00Z");
    assert_eq!(shown["last_occurrence"]["outcome"], "blocked");
    assert_eq!(
        (
            &shown["last_occurrence"]["reason"],
            &shown["last_occurrence"]["cause"]
        ),
        (&json!("needs_review"), &json!("file_changed")),
        "{shown:?}"
    );
    let manual = client
        .call(
            "run.request",
            json!({"command": "report", "inputs": {"word": "hello"}, "expected_schema_digest": null}),
            Some("manual-1"),
        )
        .await;
    assert_eq!(manual.error.unwrap().code, "not_approved");

    // Approving a version with one entry removes the second schedule and brings the first back.
    let kept = harness
        .schedule("report", &report, &json!([hourly("2026-06-01T00:30:00Z")]))
        .await;
    assert_eq!(kept, std::slice::from_ref(&first));
    assert_eq!(show(&mut client, &first).await["state"], "enabled");
    assert_eq!(show(&mut client, &first).await["revision"], 2);
    let removed = client
        .call("schedule.show", json!({"schedule_id": second}), None)
        .await;
    assert_eq!(removed.error.unwrap().code, "not_found");

    // An entry of a version never approved is no schedule.
    let unapproved = file_schedules::with_schedule(
        &std::fs::read(harness.temp.root.join("other.md")).unwrap(),
        &json!([daily]),
    );
    file_schedules::serve(
        &harness.temp,
        &harness.watcher,
        &mut client,
        "other",
        &unapproved,
    )
    .await;
    let listed = client
        .call("schedule.list", json!({"command": other}), None)
        .await
        .result
        .unwrap();
    assert_eq!(listed["items"], json!([]));

    // Enabling, reconnecting, editing and removing aren't decisions about a schedule: each is
    // refused at its kind, before anything else of it is read.
    let before = records(&harness).len();
    for decision in [
        json!({"kind": "enable", "generation": 3}),
        json!({"kind": "enable", "generation": 3, "allow_saved_inputs": true}),
        json!({"kind": "reconnect", "generation": 3}),
        json!({"kind": "edit", "revision": 2, "timing": {"kind": "interval", "anchor": "2026-06-01T00:45:00Z", "every_seconds": 3600}, "inputs": {}, "missed": {"policy": "skip"}}),
        json!({"kind": "remove"}),
        json!({"kind": "remove", "running_flows": "finish", "unknown": 1}),
    ] {
        let refused = harness.decide(&first, &decision).await.unwrap_err();
        assert_eq!(
            (refused.code.as_str(), refused.field.as_deref()),
            ("invalid_params", Some("/params/decision/kind")),
            "{decision}"
        );
    }
    assert_eq!(records(&harness).len(), before, "no refusal appends");

    // The removed schedule dispatches nothing more.
    let names = BTreeMap::from([(second.clone(), "second".to_owned())]);
    let of_second = |harness: &Harness| {
        harness
            .settlements(&names)
            .into_iter()
            .filter(|settlement| settlement["schedule"] == "second")
            .count()
    };
    let settled = of_second(&harness);
    harness.advance_to(instant("2026-06-02T10:00:00Z"), 0).await;
    assert_eq!(of_second(&harness), settled);
    harness.stop().await;
}

/// Presence on `decision.schedule` (`spec/policy/decisions.md`, schedules): neither a pause nor a
/// resume needs one, though a resume of a person's pause appends an enablement; an assertion
/// sent with a resume is checked and consumed as any. A kind of decision a schedule of a file
/// isn't decided by takes no challenge. The protocol endpoint serves none of it (`ARCHITECTURE.md`
/// §10.2: the CLI, MCP and shims can't pause or resume schedules).
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn pausing_and_resuming_need_no_presence() {
    let mut harness = Harness::new(instant("2026-06-01T06:00:00Z"), Limits::default());
    let report = harness.command(0, "report", 0, Scope::AnyValid);
    harness.start().await;
    let hourly = json!({
        "timing": {"kind": "interval", "anchor": "2026-06-01T00:00:00Z", "every_seconds": 3600},
    });
    let [first] =
        <[String; 1]>::try_from(harness.schedule("report", &report, &json!([hourly])).await)
            .unwrap();
    let consumed = |harness: &Harness| -> (usize, i64) {
        let records = harness.temp.open_store().records().unwrap().len();
        let consumed = harness
            .db()
            .query_row(
                "SELECT count(*) FROM presence_challenges WHERE consumed_by_seq IS NOT NULL",
                [],
                |row| row.get(0),
            )
            .unwrap();
        (records, consumed)
    };
    let mut app = harness.app().await;
    let challenge = |id: &str, decision: &Decision| json!({"schedule": {"schedule_id": id, "decision": decision}});
    let send = |id: &str, decision: &Decision, presence: Value| json!({"schedule_id": id, "decision": decision, "presence": presence});

    // Resuming a person's pause appends an enablement with no assertion; one the app sends
    // anyway is checked and consumed.
    let pause = Decision::Pause {
        running_flows: None,
    };
    let resume = Decision::Resume {
        generation: Some(2),
    };
    let other = app
        .call("decision.challenge", challenge(&first, &pause), None)
        .await
        .result
        .unwrap();
    for asserted in [false, true] {
        let paused = app
            .call("decision.schedule", send(&first, &pause, Value::Null), None)
            .await;
        assert!(paused.ok, "{:?}", paused.error);
        assert_eq!(paused.result.unwrap()["schedule"]["state"], "paused");
        let presence = if asserted {
            let issued = app
                .call("decision.challenge", challenge(&first, &resume), None)
                .await
                .result
                .unwrap();
            assert_eq!(issued["payload"]["enabled"], true);
            assert_eq!(issued["payload"]["generation"], 2);
            let mismatched = app
                .call(
                    "decision.schedule",
                    send(&first, &resume, answering(&other["challenge"])),
                    None,
                )
                .await
                .error
                .unwrap();
            assert_eq!(mismatched.code, "presence_required");
            answering(&issued["challenge"])
        } else {
            Value::Null
        };
        let before = consumed(&harness);
        let resumed = app
            .call("decision.schedule", send(&first, &resume, presence), None)
            .await;
        assert!(resumed.ok, "{:?}", resumed.error);
        let resumed = resumed.result.unwrap();
        assert_eq!(resumed["schedule"]["state"], "enabled");
        assert_eq!(resumed["schedule"]["generation"], 2);
        assert_eq!(
            consumed(&harness),
            (before.0 + 1, before.1 + i64::from(asserted)),
            "the resume appended its enablement"
        );
    }

    // A kind a schedule of a file isn't decided by has no challenge.
    let edit = json!({"kind": "edit", "revision": 1, "timing": {"kind": "interval", "anchor": "2026-06-01T00:30:00Z", "every_seconds": 3600}, "inputs": {}, "missed": {"policy": "skip"}});
    let refused = app
        .call(
            "decision.challenge",
            json!({"schedule": {"schedule_id": first, "decision": edit}}),
            None,
        )
        .await
        .error
        .unwrap();
    assert_eq!(
        (refused.code.as_str(), refused.field.as_deref()),
        ("invalid_params", Some("/params/schedule/decision/kind"))
    );

    // A client, whatever its capabilities, reaches none of this.
    let mut client = harness.local().await;
    for (op, params) in [
        ("decision.schedule", send(&first, &pause, Value::Null)),
        ("decision.challenge", challenge(&first, &pause)),
    ] {
        let refused = client.call(op, params, None).await.error.unwrap();
        assert_eq!(refused.code, "approval_channel_required", "{op}");
    }
    harness.stop().await;
}

/// A schedule runs only while an approval in force covers its version: once a person revokes it,
/// every schedule of the file needs review with cause `admission_revoked`, its occurrences are
/// blocked `not_approved`, `schedule.show` reports no approval to name, and nothing resumes it.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_revoked_approval_puts_the_files_schedules_under_review() {
    let mut harness = Harness::new(instant("2026-06-01T06:00:00Z"), Limits::default());
    let command = harness.command(0, "report", 0, Scope::AnyValid);
    harness.start().await;
    let hourly = json!({
        "timing": {"kind": "interval", "anchor": "2026-06-01T00:00:00Z", "every_seconds": 3600},
    });
    let [id] =
        <[String; 1]>::try_from(harness.schedule("report", &command, &json!([hourly])).await)
            .unwrap();
    let mut client = harness.local().await;
    assert_eq!(show(&mut client, &id).await["admission_generation"], 2);
    let mut app = harness.app().await;
    let revoked = app
        .call(
            "decision.revoke_admission",
            json!({"command_id": command}),
            None,
        )
        .await;
    assert!(revoked.ok, "{:?}", revoked.error);
    let shown = show(&mut client, &id).await;
    assert_eq!(
        (shown["state"].clone(), shown["schedule"]["cause"].clone()),
        (json!("needs_review"), json!("admission_revoked"))
    );
    assert_eq!(shown["admission_generation"], Value::Null);
    harness.advance_to(instant("2026-06-01T07:30:00Z"), 0).await;
    let shown = show(&mut client, &id).await;
    assert_eq!(shown["last_occurrence"]["outcome"], "blocked");
    assert_eq!(shown["last_occurrence"]["reason"], "not_approved");
    let records = harness.temp.open_store().records().unwrap().len();
    let refused = harness
        .decide(
            &id,
            &Decision::Resume {
                generation: Some(2),
            },
        )
        .await
        .unwrap_err();
    assert_eq!(
        (refused.code.as_str(), refused.details["reason"].as_str()),
        ("schedule_refused", Some("generation_not_current")),
        "the generation is checked before the state"
    );
    assert_eq!(
        harness.temp.open_store().records().unwrap().len(),
        records,
        "the refusal appends nothing"
    );
    harness.stop().await;
}

/// What a schedule reports of its decisions (`spec/protocol/operations.md`, `schedule.list`): a
/// schedule of its file was proposed by no client and turned on when its version was approved;
/// a pause is the chain's latest time for it, with the first run a resume would have, and once
/// the approval is withdrawn, the requirement that would refuse a resume, which decides nothing.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_schedule_reports_its_approval_its_pause_and_its_first_run() {
    let opened = instant("2026-06-01T06:30:00Z");
    let mut harness = Harness::new(opened, Limits::default());
    let report = harness.command(0, "report", 0, Scope::AnyValid);
    harness.start().await;
    let mut client = harness.local().await;

    // Approved a quarter of an hour after the start: no proposer, the approval's time, and the
    // next due instant instead of a forecast.
    let approved = instant("2026-06-01T06:45:00Z");
    harness.advance_to(approved, 0).await;
    let entry = json!({
        "timing": {"kind": "interval", "anchor": "2026-06-01T00:00:00Z", "every_seconds": 3600},
    });
    let [id] = <[String; 1]>::try_from(harness.schedule("report", &report, &json!([entry])).await)
        .unwrap();
    let shown = show(&mut client, &id).await;
    assert_eq!(shown["proposed_by"], Value::Null);
    assert_eq!(shown["proposed_at"], to_time(approved));
    assert_eq!(shown["enablement_recorded_at"], to_time(approved));
    assert_eq!(shown["due_if_enabled_at"], Value::Null);
    assert_eq!(shown["enable_refusal"], Value::Null);
    assert_eq!(
        shown["next_due_at"],
        to_time(instant("2026-06-01T07:00:00Z"))
    );
    let listed = client
        .call("schedule.list", json!({"command": report}), None)
        .await
        .result
        .unwrap();
    for fact in [
        "proposed_by",
        "proposed_at",
        "enablement_recorded_at",
        "due_if_enabled_at",
    ] {
        assert_eq!(listed["items"][0][fact], shown[fact], "{fact}");
    }

    // Paused by the person after its first run: the pause's time, and its first run if resumed
    // now.
    let paused = instant("2026-06-01T07:30:00Z");
    harness.advance_to(paused, 0).await;
    harness
        .decide(
            &id,
            &Decision::Pause {
                running_flows: None,
            },
        )
        .await
        .unwrap();
    let shown = show(&mut client, &id).await;
    assert_eq!(shown["state"], "paused");
    assert_eq!(shown["enablement_recorded_at"], to_time(paused));
    assert_eq!(shown["next_due_at"], Value::Null);
    assert_eq!(
        shown["due_if_enabled_at"],
        to_time(instant("2026-06-01T08:00:00Z"))
    );
    assert_eq!(shown["enable_refusal"], Value::Null);

    // The pause holds through a withdrawn approval, and a resume is forecast refused.
    let mut app = harness.app().await;
    let revoked = app
        .call(
            "decision.revoke_admission",
            json!({"command_id": report}),
            None,
        )
        .await;
    assert!(revoked.ok, "{:?}", revoked.error);
    let shown = show(&mut client, &id).await;
    assert_eq!(shown["state"], "paused");
    assert_eq!(shown["admission_generation"], Value::Null);
    assert_eq!(shown["enable_refusal"], "generation_not_current");
    harness.stop().await;
}

/// A pause carries the person's choice for the flows the schedule started that are running:
/// `finish` is recorded in the enablement a pause appends, in the payload the challenge binds
/// too, and `stop` or no choice records nothing. The choice is accepted and recorded whether or
/// not a flow is running.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_pause_records_whether_the_running_flows_finish() {
    let mut harness = Harness::new(instant("2026-06-01T06:00:00Z"), Limits::default());
    let report = harness.command(0, "report", 0, Scope::AnyValid);
    harness.start().await;
    let hourly = json!({
        "timing": {"kind": "interval", "anchor": "2026-06-01T00:00:00Z", "every_seconds": 3600},
        "inputs": {"word": "hello"},
    });
    let [finishing, stopping] = <[String; 2]>::try_from(
        harness
            .schedule("report", &report, &json!([hourly, hourly]))
            .await,
    )
    .unwrap();
    let last = |harness: &Harness| {
        harness
            .temp
            .open_store()
            .records()
            .unwrap()
            .pop()
            .unwrap()
            .payload
    };
    let mut app = harness.app().await;
    let finish = Decision::Pause {
        running_flows: Some(RunningFlows::Finish),
    };
    let issued = app
        .call(
            "decision.challenge",
            json!({"schedule": {"schedule_id": finishing, "decision": finish}}),
            None,
        )
        .await;
    assert_eq!(issued.result.unwrap()["payload"]["running_flows"], "finish");

    for (id, decision, recorded) in [
        (&finishing, finish, Some(RunningFlowsFinish::Finish)),
        (
            &stopping,
            Decision::Pause {
                running_flows: Some(RunningFlows::Stop),
            },
            None,
        ),
    ] {
        harness.decide(id, &decision).await.unwrap();
        let Payload::ScheduleEnablement(enablement) = last(&harness) else {
            panic!("a pause appends an enablement");
        };
        assert_eq!(enablement.schedule_id, *id);
        assert!(!enablement.enabled);
        assert_eq!(enablement.running_flows, recorded);
    }
    harness.stop().await;
}

/// The `schedules` topic of `events.watch`: a version's approval that turns a schedule on, a
/// claim that moves the next due instant and a pause each deliver `schedule.changed` with the
/// schedule's state and next due instant, in order; a removal delivers none. Another topic
/// subscribes to nothing.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn the_schedules_topic_delivers_each_change() {
    let mut harness = Harness::new(instant("2026-06-01T06:30:00Z"), Limits::default());
    let sync = harness.command(0, "sync", 0, Scope::AnyValid);
    harness.start().await;
    let mut watcher = harness.app().await;
    let refused = watcher
        .call(
            "events.watch",
            json!({"topics": ["schedules", "runs"]}),
            None,
        )
        .await
        .error
        .unwrap();
    assert_eq!(
        (refused.code.as_str(), refused.field.as_deref()),
        ("invalid_params", Some("/params/topics"))
    );
    let subscribed = watcher
        .call("events.watch", json!({"topics": ["schedules"]}), None)
        .await;
    assert!(subscribed.ok, "{:?}", subscribed.error);
    let subscription = subscribed.result.unwrap()["subscription_id"].clone();
    let mut seq = 0;
    let mut next_event = async |watcher: &mut Client| {
        let event = tokio::time::timeout(Duration::from_secs(10), watcher.next_object())
            .await
            .expect("an event arrives")
            .unwrap();
        seq += 1;
        assert_eq!(event["type"], "event");
        assert_eq!(event["subscription"], subscription);
        assert_eq!(event["seq"], seq);
        assert_eq!(event["event"], "schedule.changed");
        event["data"].clone()
    };

    let hourly = |seconds: u64| json!({"timing": {"kind": "interval", "anchor": "2026-06-01T00:00:00Z", "every_seconds": seconds}});
    let [id] = <[String; 1]>::try_from(
        harness
            .schedule("sync", &sync, &json!([hourly(3600)]))
            .await,
    )
    .unwrap();
    let enabled = next_event(&mut watcher).await;
    assert_eq!(enabled["schedule_id"], id.as_str());
    assert_eq!(enabled["state"], "enabled");
    assert_eq!(enabled["next_due_at"], "2026-06-01T07:00:00Z");

    harness.advance_to(instant("2026-06-01T07:30:00Z"), 0).await;
    let claimed = next_event(&mut watcher).await;
    assert_eq!(claimed["state"], "enabled");
    assert_eq!(claimed["next_due_at"], "2026-06-01T08:00:00Z");

    harness
        .decide(
            &id,
            &Decision::Pause {
                running_flows: None,
            },
        )
        .await
        .unwrap();
    let paused = next_event(&mut watcher).await;
    assert_eq!(paused["state"], "paused");
    assert_eq!(paused["next_due_at"], Value::Null);

    // A removal leaves nothing to describe; the next change of another schedule comes next, a
    // new one at the position the removed one held, since an ID is never reused.
    let removed = harness.approve_schedule("sync", &sync, &Value::Null).await;
    assert!(removed.ok, "{:?}", removed.error);
    let [other] = <[String; 1]>::try_from(
        harness
            .schedule("sync", &sync, &json!([hourly(7200)]))
            .await,
    )
    .unwrap();
    assert_ne!(other, id);
    assert_eq!(next_event(&mut watcher).await["schedule_id"], json!(other));
    harness.stop().await;
}

/// A lockdown observed at a scheduled run's boundary refuses the run and pauses every enabled
/// schedule with cause `lockdown`; nothing dispatches until a person recovers.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_lockdown_pauses_every_schedule() {
    let mut harness = Harness::new(instant("2026-06-01T06:30:00Z"), Limits::default());
    harness.command(0, "sync", 0, Scope::AnyValid);
    harness.start().await;
    let id = harness.enable_in_file("sync", json!({"overcoil_schedule": 1,
                "timing": {"kind": "interval", "anchor": "2026-06-01T00:00:00Z", "every_seconds": 3600},
                "inputs": {}})).await;
    harness.temp.keys.remove(KeyItem::Key);
    harness.advance_to(instant("2026-06-01T07:30:00Z"), 0).await;
    harness.fire().await;
    let names = BTreeMap::from([(id.clone(), "sync".to_owned())]);
    assert_eq!(
        harness.settlements(&names),
        vec![
            json!({"schedule": "sync", "revision": 1, "due_at": "2026-06-01T07:00:00Z",
            "outcome": "blocked", "reason": "integrity_lockdown"})
        ]
    );
    let row_state: (String, Option<String>) = harness
        .db()
        .query_row(
            "SELECT state, pause_reason FROM schedules WHERE schedule_id = ?1",
            [&id],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .unwrap();
    assert_eq!(
        row_state,
        ("paused".to_owned(), Some("lockdown".to_owned()))
    );
    harness.advance_to(instant("2026-06-01T10:30:00Z"), 0).await;
    assert_eq!(
        harness.settlements(&names).len(),
        1,
        "nothing more is settled"
    );
    harness.stop().await;
}

/// A test whose assertion fails drops its tokio runtime with the server still running, and that
/// drop waits for every blocking task the runtime still runs. The scheduler's wait is one, and
/// its deadline can be the cap, an hour away, so the test would hang for that hour instead of
/// failing. Dropping the scheduler's task with its wait under way nudges the waiter, which ends
/// the wait. The current-thread tokio runtime here is shut down without waiting for its blocking
/// tasks, so a wait left under way fails this test rather than hanging it; that shutdown drops
/// every task, the scheduler's among them, before it returns.
#[test]
fn dropping_the_scheduler_with_its_wait_under_way_ends_the_wait() {
    let tokio = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    let mut harness = Harness::new(instant("2026-06-01T06:30:00Z"), Limits::default());
    tokio.block_on(harness.start());
    let before = harness.waiter.nudges();
    // Never stopped, as by a test whose assertion failed.
    let running = harness.running.take();
    tokio.shutdown_background();
    assert_eq!(
        harness.waiter.nudges(),
        before + 1,
        "the wait under way is ended once"
    );
    drop(running);
}

/// A drained runtime (`spec/policy/decisions.md`, draining) claims no occurrence: what comes
/// due is left to the next start, and no run is created.
/// Decision 0042, the bound: a reading of sleep that stays while the Mac runs, as powerd's record
/// never does, holds the scheduler for at most `ASLEEP_HOLD_MAX_MS` of awake time, and the first
/// evaluation past it settles as on a full wake and logs `power_state_stuck` once. A dark wake
/// holds with no such bound, looking again within the grace period.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_stuck_asleep_reading_releases_after_its_bound_and_a_dark_wake_holds() {
    use overcoil_runtime::scheduler::{ASLEEP_HOLD_MAX_MS, DARK_WAKE_RECHECK_MS};
    let mut harness = Harness::new(instant("2026-06-01T06:30:00Z"), Limits::default());
    harness.command(0, "sync", 0, Scope::AnyValid);
    harness.start().await;
    let late = json!({"policy": "run_latest", "max_lateness_seconds": 10800});
    let id = harness
        .enable_in_file("sync", json!({"overcoil_schedule": 1,
                "timing": {"kind": "interval", "anchor": "2026-06-01T00:00:00Z", "every_seconds": 3600},
                "inputs": {}, "missed": late}))
        .await;
    let names = BTreeMap::from([(id.clone(), "sync".to_owned())]);
    let stuck = |harness: &Harness| {
        overcoil_runtime::runtime_log::read(
            &harness.temp.support.join("logs"),
            &overcoil_protocol::ops::LogReadParams {
                events: Some(vec![overcoil_protocol::ops::LogEvent::PowerStateStuck]),
                ..Default::default()
            },
        )
        .entries
        .len()
    };

    // A dark wake that lasts far past the asleep bound still settles nothing.
    *harness.waiter.power.lock().unwrap() = Power::DarkWake;
    harness.advance_to(instant("2026-06-01T07:00:00Z"), 0).await;
    let dark_until = harness.clock.now() + 3 * ASLEEP_HOLD_MAX_MS;
    while harness.clock.now() < dark_until {
        let armed = harness.waiter.state.lock().unwrap().deadline.unwrap();
        assert!(armed <= harness.clock.now() + DARK_WAKE_RECHECK_MS);
        harness.clock.awake(armed - harness.clock.now());
        harness.fire().await;
        assert!(harness.settlements(&names).is_empty(), "a dark wake holds");
    }

    // A reading of sleep holds until the row has lasted the bound of awake time.
    *harness.waiter.power.lock().unwrap() = Power::Asleep;
    harness.fire().await;
    let row_began = harness.clock.now();
    while harness.clock.now() + DARK_WAKE_RECHECK_MS < row_began + ASLEEP_HOLD_MAX_MS {
        harness.clock.awake(DARK_WAKE_RECHECK_MS);
        harness.fire().await;
        assert!(
            harness.settlements(&names).is_empty(),
            "within the bound it holds"
        );
    }
    assert_eq!(stuck(&harness), 0);
    harness
        .clock
        .awake(row_began + ASLEEP_HOLD_MAX_MS - harness.clock.now());
    harness.fire().await;
    let settled = harness.settlements(&names);
    assert_eq!(settled.len(), 1, "{settled:?}");
    assert_eq!(settled[0]["due_at"], "2026-06-01T07:00:00Z");
    assert_eq!(settled[0]["outcome"], "dispatched");
    assert_eq!(stuck(&harness), 1);
    // The rest of the row is evaluated as awake, and logged no more.
    harness.advance_to(instant("2026-06-01T08:00:30Z"), 0).await;
    assert_eq!(harness.settlements(&names).len(), 2);
    assert_eq!(stuck(&harness), 1);
    harness.stop().await;
}

#[tokio::test]
async fn a_drained_runtime_claims_no_occurrence() {
    let mut harness = Harness::new(instant("2026-06-01T06:30:00Z"), Limits::default());
    harness.command(0, "sync", 0, Scope::AnyValid);
    harness.start().await;
    let id = harness.enable_in_file("sync", json!({"overcoil_schedule": 1,
                "timing": {"kind": "interval", "anchor": "2026-06-01T00:00:00Z", "every_seconds": 3600},
                "inputs": {}})).await;
    let mut app = harness.app().await;
    let drained = app.call("decision.drain", json!({}), None).await;
    assert!(drained.ok, "{:?}", drained.error);
    harness.advance_to(instant("2026-06-01T08:30:00Z"), 0).await;
    harness.fire().await;
    let names = BTreeMap::from([(id.clone(), "sync".to_owned())]);
    assert!(harness.settlements(&names).is_empty());
    let runs: i64 = harness
        .db()
        .query_row("SELECT COUNT(*) FROM runs", [], |row| row.get(0))
        .unwrap();
    assert_eq!(runs, 0);
    harness.stop().await;
}

/// `ARCHITECTURE.md` §2.5 and §6: a scheduled run whose working directory is in a protected location,
/// dispatched while the Full Disk Access check finds no grant, is refused at its boundary and
/// its occurrence is blocked with `full_disk_access_missing`. The location is a volume that is
/// not mounted, so nothing would be read even with the grant.
#[tokio::test]
async fn an_occurrence_on_a_protected_location_is_blocked_without_full_disk_access() {
    blocked_on_a_volume(
        overcoil_protocol::ops::FullDiskAccess::Missing,
        "full_disk_access_missing",
    )
    .await;
}

/// With the grant, the same occurrence is blocked by the volume check: its volume is not
/// mounted.
#[tokio::test]
async fn an_occurrence_on_a_volume_that_is_not_mounted_is_blocked_with_the_grant() {
    blocked_on_a_volume(
        overcoil_protocol::ops::FullDiskAccess::Granted,
        "volume_unavailable",
    )
    .await;
}

/// Schedules the command whose working directory is on a volume that is not mounted, with the
/// check finding `found`, and requires its first occurrence blocked with `reason` and nothing
/// past the boundary.
#[cfg(test)]
async fn blocked_on_a_volume(found: overcoil_protocol::ops::FullDiskAccess, reason: &str) {
    let mut harness = Harness::new(instant("2026-06-01T06:30:00Z"), Limits::default());
    let text = String::from_utf8(variant("0001", "sync", "[\"/bin/sh\", \"-c\", \"exit 0\"]"))
        .unwrap()
        .replace(
            "cwd: /tmp\n",
            &format!(
                "cwd: /Volumes/OvercoilTestNoSuchVolume{}/reports\n",
                std::process::id()
            ),
        );
    let bytes = harness.temp.write_command("sync", text.as_bytes());
    {
        let mut store = harness.temp.open_store();
        harness.temp.admit(
            &mut store,
            "sync.md",
            &bytes,
            Policy::AllowScoped,
            Some(Scope::AnyValid),
        );
    }
    harness.written.lock().unwrap().insert(
        "sync".to_owned(),
        (
            "4b3a2c1d-0e9f-4a8b-9c7d-6e5f4a3b0001".to_owned(),
            Vec::new(),
        ),
    );
    harness.access = Some(FakeAccess::answering(found));
    harness.start().await;
    let id = harness.enable_in_file("sync", json!({"overcoil_schedule": 1,
                "timing": {"kind": "interval", "anchor": "2026-06-01T00:00:00Z", "every_seconds": 3600},
                "inputs": {}})).await;
    harness.advance_to(instant("2026-06-01T07:30:00Z"), 0).await;
    harness.fire().await;
    let names = BTreeMap::from([(id.clone(), "sync".to_owned())]);
    assert_eq!(
        harness.settlements(&names),
        vec![
            json!({"schedule": "sync", "revision": 1, "due_at": "2026-06-01T07:00:00Z",
            "outcome": "blocked", "reason": reason})
        ]
    );
    let spawned: i64 = harness
        .db()
        .query_row(
            "SELECT COUNT(*) FROM runs WHERE state NOT IN ('rejected', 'cancelled')",
            [],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(spawned, 0, "nothing passed the boundary");
    harness.stop().await;
}

/// `ARCHITECTURE.md` §9.5: failed scheduled runs are one item per routine, notified once however often
/// they fail, and a schedule an occurrence finds waiting for review is notified as blocked, once
/// more after a restart, a notice the approval of its version takes back.
#[tokio::test]
async fn failures_are_notified_once_per_routine_and_a_blocked_schedule_is_notified() {
    let mut harness = Harness::new(instant("2026-06-01T06:30:00Z"), Limits::default());
    let command_id = harness.command(0, "sync", 3, Scope::AnyValid);
    harness.start().await;
    harness
        .enable_in_file(
            "sync",
            json!({"timing": {"kind": "interval", "anchor": "2026-06-01T00:00:00Z", "every_seconds": 3600}}),
        )
        .await;
    harness.advance_to(instant("2026-06-01T07:30:00Z"), 0).await;
    harness.fire().await;
    harness.advance_to(instant("2026-06-01T08:30:00Z"), 0).await;
    harness.fire().await;
    let failures = format!("failures.{command_id}");
    // Both runs failed; the second updated the same item without posting again.
    for _ in 0..100 {
        if harness.items().contains(&failures) {
            break;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    assert_eq!(harness.items(), std::slice::from_ref(&failures));
    let notice = harness.notices()[0].clone();
    assert!(notice.body.contains("failed"), "{}", notice.body);

    // A changed file and not yet approved: the next occurrence waits for review and the schedule
    // is notified as blocked.
    let path = harness.temp.root.join("sync.md");
    let changed = String::from_utf8(std::fs::read(&path).unwrap())
        .unwrap()
        .replace("exit 3", "exit 4");
    let mut client = harness.local().await;
    file_schedules::serve(
        &harness.temp,
        &harness.watcher,
        &mut client,
        "sync",
        changed.as_bytes(),
    )
    .await;
    harness.advance_to(instant("2026-06-01T09:30:00Z"), 0).await;
    harness.fire().await;
    let blocked = format!("blocked.{command_id}");
    for _ in 0..100 {
        if harness.items().contains(&blocked) {
            break;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    assert_eq!(harness.items(), [failures.clone(), blocked.clone()]);
    assert!(harness.withdrawn().is_empty(), "both still stand");

    // A restart forgets which items were open: the schedule still blocked posts again, once,
    // while the failures notice, which reports what happened, doesn't.
    harness.stop().await;
    harness.start().await;
    let blocked_count = |harness: &Harness| {
        harness
            .items()
            .iter()
            .filter(|item| **item == blocked)
            .count()
    };
    for _ in 0..250 {
        if blocked_count(&harness) == 2 {
            break;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    assert_eq!(
        harness.items(),
        [failures.clone(), blocked.clone(), blocked.clone()]
    );

    // Approved, the schedule no longer waits for review: its notice is taken back, and the
    // failures notice, which reports what happened, stays.
    let mut app = harness.app().await;
    let approved = file_schedules::approve_present(&mut app, &command_id).await;
    assert!(approved.ok, "{:?}", approved.error);
    assert_eq!(harness.withdrawn(), [blocked]);
    // The changed version's own approval notice goes too, once Needs you is read again.
    let approval = format!("approval.{command_id}");
    for _ in 0..250 {
        if harness.notifier.withdrawn().contains(&approval) {
            break;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    assert!(
        harness.notifier.withdrawn().contains(&approval),
        "{:?}",
        harness.notifier.withdrawn()
    );
    harness.stop().await;
}

#[cfg(test)]
mod by_hand {
    use super::*;

    /// Requests a run of `name` as the person's agent does and answers the state it ended in.
    pub async fn run_by_hand(client: &mut Client, name: &str, id: &str) -> Value {
        let requested = client
            .call(
                "run.request",
                json!({"command": name, "inputs": {}, "expected_schema_digest": null}),
                Some(id),
            )
            .await;
        assert!(requested.ok, "{:?}", requested.error);
        let run_id = requested.result.unwrap()["run_id"]
            .as_str()
            .unwrap()
            .to_owned();
        client.wait_for_run(&run_id).await["state"].clone()
    }

    /// What `runtime.status` counts as needing the person.
    pub async fn attention(client: &mut Client) -> u64 {
        let status = client.call("runtime.status", json!({}), None).await;
        status.result.unwrap()["attention_items"].as_u64().unwrap()
    }

    /// Waits until `item` was posted `count` times, and answers how often it was.
    pub async fn posted(harness: &Harness, item: &str, count: usize) -> usize {
        let times = || harness.items().iter().filter(|each| *each == item).count();
        for _ in 0..250 {
            if times() >= count {
                break;
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        times()
    }
}

/// `spec/design/core-screens.md`, Notifications: a command's failures item stands until a later
/// run of the command succeeds, whoever started it. Fixed and run by hand, it clears at once, so
/// the next scheduled failure is notified again; a run by hand that fails changes nothing.
#[tokio::test]
async fn a_successful_run_by_hand_clears_a_scheduled_failure() {
    use by_hand::*;
    let mut harness = Harness::new(instant("2026-06-01T06:30:00Z"), Limits::default());
    // Fails until the `fixed` file is there, as a command whose cause the person fixed outside
    // its file does.
    let fixed = harness.temp.support.join("fixed");
    let script = format!(
        "while [ ! -e '{}' ]; do /bin/sleep 0.01; done; [ -e '{}' ] && exit 0; exit 3",
        harness.release_file().display(),
        fixed.display()
    );
    let argv = serde_json::to_string(&json!(["/bin/sh", "-c", script])).unwrap();
    let bytes = harness
        .temp
        .write_command("sync", &outlasting(variant("0001", "sync", &argv)));
    {
        let mut store = harness.temp.open_store();
        harness.temp.admit(
            &mut store,
            "sync.md",
            &bytes,
            Policy::AllowScoped,
            Some(Scope::AnyValid),
        );
    }
    let command_id = "4b3a2c1d-0e9f-4a8b-9c7d-6e5f4a3b0001".to_owned();
    harness
        .written
        .lock()
        .unwrap()
        .insert("sync".to_owned(), (command_id.clone(), Vec::new()));
    harness.start().await;
    harness
        .enable_in_file(
            "sync",
            json!({"timing": {"kind": "interval", "anchor": "2026-06-01T00:00:00Z", "every_seconds": 3600}}),
        )
        .await;
    let failures = format!("failures.{command_id}");
    let mut client = harness.local().await;

    harness.advance_to(instant("2026-06-01T07:30:00Z"), 0).await;
    assert_eq!(posted(&harness, &failures, 1).await, 1);
    assert_eq!(attention(&mut client).await, 1);

    // A run by hand that fails too leaves the item as it was.
    assert_eq!(
        run_by_hand(&mut client, "sync", "by-hand-1").await,
        "failed"
    );
    assert_eq!(attention(&mut client).await, 1);

    // Fixed, a run by hand succeeds and clears it.
    std::fs::write(&fixed, b"").unwrap();
    assert_eq!(
        run_by_hand(&mut client, "sync", "by-hand-2").await,
        "succeeded"
    );
    assert_eq!(attention(&mut client).await, 0);

    // Broken again, the next scheduled failure is news, and is notified.
    std::fs::remove_file(&fixed).unwrap();
    harness.advance_to(instant("2026-06-01T08:30:00Z"), 0).await;
    assert_eq!(posted(&harness, &failures, 2).await, 2);
    assert_eq!(attention(&mut client).await, 1);
    harness.stop().await;
}

#[cfg(test)]
mod finishing {
    use super::*;

    /// A command whose run waits for the release file and then reports its task done, admitted
    /// under `allow_scoped` with any valid inputs, [`outlasting`] any test.
    pub fn reporting_command(harness: &Harness, index: usize, name: &str) -> String {
        let script = format!(
            "while [ ! -e '{}' ]; do /bin/sleep 0.01; done; \
             printf '{{\"overcoil_result\":1,\"status\":\"complete\"}}' > \"$OC_RESULT\"",
            harness.release_file().display()
        );
        let argv = serde_json::to_string(&json!(["/bin/sh", "-c", script])).unwrap();
        let id_suffix = format!("{:04x}", index + 1);
        let bytes = harness
            .temp
            .write_command(name, &outlasting(variant(&id_suffix, name, &argv)));
        let mut store = harness.temp.open_store();
        harness.temp.admit(
            &mut store,
            &format!("{name}.md"),
            &bytes,
            Policy::AllowScoped,
            Some(Scope::AnyValid),
        );
        let id = format!("4b3a2c1d-0e9f-4a8b-9c7d-6e5f4a3b{id_suffix}");
        harness
            .written
            .lock()
            .unwrap()
            .insert(name.to_owned(), (id.clone(), Vec::new()));
        id
    }

    /// Has every finished run post, through the settings file the runtime reads at start.
    pub fn notify_every_end(harness: &Harness) {
        harness
            .temp
            .write_settings("notifications:\n  when_a_run_finishes: all\n");
    }

    /// Waits until the notifier holds `count` notices and answers them as (item, body).
    pub async fn posted(harness: &Harness, count: usize) -> Vec<(String, String)> {
        for _ in 0..250 {
            if harness.notices().len() >= count {
                break;
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        harness
            .notices()
            .iter()
            .map(|notice| (notice.item.clone(), notice.body.clone()))
            .collect()
    }

    /// The finish notices among `notices`, as (item, body), and the other items, each sorted.
    pub fn split(notices: &[(String, String)]) -> (Vec<(String, String)>, Vec<String>) {
        let mut finished: Vec<(String, String)> = notices
            .iter()
            .filter(|(item, _)| item.starts_with("finished."))
            .cloned()
            .collect();
        let mut others: Vec<String> = notices
            .iter()
            .filter(|(item, _)| !item.starts_with("finished."))
            .map(|(item, _)| item.clone())
            .collect();
        finished.sort();
        others.sort();
        (finished, others)
    }
}

use finishing::*;

/// `spec/design/core-screens.md`, Notifications: with every finished run posting, a scheduled
/// run that succeeded posts the finish notification; a failure is the failure notice's alone,
/// which says more, posted once and nothing more while that item is still open; an occurrence
/// blocked for review posts the blocked notice alone, since its run never started.
#[tokio::test]
async fn a_scheduled_run_posts_the_finish_notification_where_no_schedule_notice_says_more() {
    let mut harness = Harness::new(instant("2026-06-01T06:30:00Z"), Limits::default());
    let failing = harness.command(0, "sync", 3, Scope::AnyValid);
    let reporting = reporting_command(&harness, 1, "report");
    notify_every_end(&harness);
    harness.start().await;
    for name in ["sync", "report"] {
        harness
            .enable_in_file(
                name,
                json!({"timing": {"kind": "interval", "anchor": "2026-06-01T00:00:00Z", "every_seconds": 3600}}),
            )
            .await;
    }
    let finished = |id: &str, words: &str| (format!("finished.{id}"), words.to_owned());
    let done = finished(&reporting, "Finished \u{b7} reports done");

    // The first failure: its notice alone. The success: the finish notification.
    harness.advance_to(instant("2026-06-01T07:30:00Z"), 0).await;
    let (first, others) = split(&posted(&harness, 2).await);
    assert_eq!(first, std::slice::from_ref(&done));
    assert_eq!(others, [format!("failures.{failing}")]);

    // A failure while the failures item is still open posts nothing: the success beside it does.
    harness.advance_to(instant("2026-06-01T08:30:00Z"), 0).await;
    let (second, others) = split(&posted(&harness, 3).await);
    assert_eq!(second, [done.clone(), done.clone()]);
    assert_eq!(others, [format!("failures.{failing}")]);

    // A changed file leaves the next occurrence waiting for review: blocked, and nothing more.
    // Every notice is in by then, so none was posted for the second failure.
    let path = harness.temp.root.join("sync.md");
    let changed = support::touch_id(std::fs::read(&path).unwrap());
    let mut client = harness.local().await;
    file_schedules::serve(
        &harness.temp,
        &harness.watcher,
        &mut client,
        "sync",
        &changed,
    )
    .await;
    harness.advance_to(instant("2026-06-01T09:30:00Z"), 0).await;
    let (third, others) = split(&posted(&harness, 5).await);
    let expected = vec![done.clone(), done.clone(), done];
    assert_eq!(third, expected);
    let mut items = vec![format!("blocked.{failing}"), format!("failures.{failing}")];
    items.sort();
    assert_eq!(others, items);
    harness.stop().await;
}

/// The schedule's own preferences work for unattended runs and an edit takes
/// effect at the next occurrence without changing the file or its approval.
#[tokio::test]
async fn a_schedules_finish_and_awake_preferences_yield_to_its_command() {
    let mut harness = Harness::new(instant("2026-06-01T06:30:00Z"), Limits::default());
    let command = harness.command(0, "report", 0, Scope::AnyValid);
    let power = Arc::new(support::FakePower::default());
    harness.start_with_power(Some(power.clone())).await;
    let schedule = harness.enable_in_file(
        "report", json!({"timing":{"kind":"interval","anchor":"2026-06-01T00:00:00Z","every_seconds":3600}})
    ).await;
    let mut local = harness.local().await;
    let settings = format!(
        "notifications:\n  when_a_run_finishes: none\nschedules:\n  \"{schedule}\":\n    notifications:\n      when_a_run_finishes: all\n    runs:\n      keep_mac_awake: true\n"
    );
    let read = harness
        .temp
        .saved_settings(&mut local, &settings, |status| {
            status["settings"]["notifications"]["when_a_run_finishes"] == "none"
        })
        .await;
    assert_eq!(read["settings"]["problems"], json!([]));
    harness.advance_to(instant("2026-06-01T07:30:00Z"), 0).await;
    // The harness sees a run's end in the store file, which the hold that commits it writes before
    // it moves the assertion. An answer that reads the store comes after that hold.
    let status = local.call("runtime.status", json!({}), None).await;
    assert_eq!(status.result.unwrap()["keep_awake"]["holding"], false);
    assert_eq!(power.counts(), (1, 0));
    let finished = format!("finished.{command}");
    assert_eq!(harness.items(), std::slice::from_ref(&finished));
    let changed = format!(
        "commands:\n  \"{command}\":\n    notifications:\n      when_a_run_finishes: none\n    runs:\n      keep_mac_awake: false\n{settings}"
    );
    let before = local
        .call("runtime.status", json!({}), None)
        .await
        .result
        .unwrap()["settings"]["read"]["number"]
        .as_u64()
        .unwrap();
    let read = harness
        .temp
        .saved_settings(&mut local, &changed, |status| {
            status["settings"]["read"]["number"].as_u64() > Some(before)
        })
        .await;
    assert_eq!(read["settings"]["problems"], json!([]));
    harness.advance_to(instant("2026-06-01T08:30:00Z"), 0).await;
    let status = local.call("runtime.status", json!({}), None).await;
    assert_eq!(status.result.unwrap()["keep_awake"]["holding"], false);
    assert_eq!(power.counts(), (1, 0));
    assert_eq!(harness.items(), [finished]);
    assert_eq!(
        harness
            .db()
            .query_row(
                "SELECT count(*) FROM runs WHERE state = 'succeeded'",
                [],
                |row| row.get::<_, i64>(0)
            )
            .unwrap(),
        2
    );
    harness.stop().await;
}

/// `spec/design/core-screens.md`, Notifications: an occurrence that waited for a running slot
/// until it was too late, and was blocked as missed at the boundary, was cancelled before it
/// started, and posts no finish notification, whatever the setting.
#[tokio::test]
async fn an_occurrence_blocked_at_its_boundary_posts_no_finish_notification() {
    let limits = Limits {
        running: 1,
        ..Limits::default()
    };
    let mut harness = Harness::new(instant("2026-06-01T06:30:00Z"), limits);
    let slow = harness.command(0, "slow", 0, Scope::AnyValid);
    harness.command(1, "sync", 0, Scope::AnyValid);
    notify_every_end(&harness);
    harness.start().await;
    let schedule = harness
        .enable_in_file(
            "sync",
            json!({"timing": {"kind": "interval", "anchor": "2026-06-01T00:00:00Z", "every_seconds": 3600}}),
        )
        .await;

    // A run of another command holds the only slot until the release file appears.
    harness.hold();
    let mut client = harness.local().await;
    let requested = client
        .call(
            "run.request",
            json!({"command": "slow", "inputs": {}, "expected_schema_digest": null}),
            Some("r-1"),
        )
        .await;
    assert!(requested.ok, "{:?}", requested.error);
    let count = |state: &str| -> i64 {
        harness
            .db()
            .query_row(
                "SELECT count(*) FROM runs WHERE state = ?1",
                [state],
                |row| row.get(0),
            )
            .unwrap()
    };
    let until = |state: &'static str| async move {
        for _ in 0..500 {
            if count(state) > 0 {
                return;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        panic!("no run became {state}");
    };
    until("running").await;

    // The occurrence is claimed on time and waits in the queue for the slot.
    let deadline = harness.waiter.armed_after(harness.waiter.armed() - 1).await;
    harness.clock.awake(deadline - harness.clock.now());
    harness.waiter.fire();
    until("queued").await;

    // The slot frees only after the occurrence's lateness passed what its missed-run policy
    // allows, so the boundary blocks it as missed.
    harness.clock.awake(10 * 60 * 1000);
    std::fs::write(harness.release_file(), b"").unwrap();
    for _ in 0..500 {
        if harness.active_runs() == 0 {
            break;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    assert_eq!(harness.active_runs(), 0);
    let names = BTreeMap::from([(schedule.clone(), "sync".to_owned())]);
    let settled = harness.settlements(&names);
    assert_eq!(settled.len(), 1, "{settled:?}");
    assert_eq!(settled[0]["outcome"], "blocked");
    assert_eq!(settled[0]["reason"], "missed");

    // Another run of `slow` is dispatched after the blocked one was settled and notified; its
    // finish notification is the second, and none names `sync`.
    let again = client
        .call(
            "run.request",
            json!({"command": "slow", "inputs": {}, "expected_schema_digest": null}),
            Some("r-2"),
        )
        .await;
    assert!(again.ok, "{:?}", again.error);
    let notices = posted(&harness, 2).await;
    let slow_finished = (
        format!("finished.{slow}"),
        "Finished \u{b7} no report".to_owned(),
    );
    assert_eq!(notices, [slow_finished.clone(), slow_finished]);
    harness.stop().await;
}

/// What approving a version refuses (`spec/scheduling/schedules.md`, schedules in the command
/// file): an entry whose time zone the runtime's tz database doesn't know, and a `once` timing
/// whose local time falls in a gap of its zone, are `invalid_params` at the decision, naming the
/// entry; `reconnect_schedules` that names any schedule is `invalid_params` at the member, since
/// the approval carries the file's schedules over. Each refusal, at the challenge and at the
/// decision, appends nothing and lists no schedule.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn approving_a_version_refuses_an_entry_that_could_never_run() {
    let mut harness = Harness::new(instant("2026-06-01T06:00:00Z"), Limits::default());
    let report = harness.command(0, "report", 0, Scope::AnyValid);
    harness.start().await;
    let records = |harness: &Harness| harness.temp.open_store().records().unwrap().len();
    let before = records(&harness);
    let mut client = harness.local().await;
    let mut app = harness.app().await;
    let path = harness.temp.root.join("report.md");
    let approved = std::fs::read(&path).unwrap();
    for (entries, field, words) in [
        (
            json!([{"timing": {"kind": "daily", "times": ["09:00"], "time_zone": "UTC"}},
                {"timing": {"kind": "daily", "times": ["09:00"], "time_zone": "Europe/Atlantis"}}]),
            "/params/decision",
            "Schedule 2 ",
        ),
        (
            json!([{"timing": {"kind": "once", "local": "2026-03-29T02:30:00", "time_zone": "Europe/Belgrade"}}]),
            "/params/decision",
            "Schedule 1 ",
        ),
    ] {
        let bytes = file_schedules::with_schedule(&approved, &entries);
        file_schedules::serve(
            &harness.temp,
            &harness.watcher,
            &mut client,
            "report",
            &bytes,
        )
        .await;
        let decision = file_schedules::present_decision(&mut app, &report).await;
        for (op, params) in [
            ("decision.challenge", json!({"decision": decision})),
            (
                "decision.admit",
                json!({"decision": decision, "presence": null}),
            ),
        ] {
            let refused = app.call(op, params, None).await.error.unwrap();
            assert_eq!(
                (refused.code.as_str(), refused.field.as_deref()),
                ("invalid_params", Some(field)),
                "{op} {entries}"
            );
            assert!(refused.message.starts_with(words), "{}", refused.message);
        }
    }
    let bytes = file_schedules::with_schedule(
        &approved,
        &json!([{"timing": {"kind": "daily", "times": ["09:00"], "time_zone": "UTC"}}]),
    );
    file_schedules::serve(
        &harness.temp,
        &harness.watcher,
        &mut client,
        "report",
        &bytes,
    )
    .await;
    let mut decision = file_schedules::present_decision(&mut app, &report).await;
    decision["reconnect_schedules"] = json!(["sch_01j8x3n1b3c5d7e9f1g3h5j7k9"]);
    let refused = app
        .call(
            "decision.admit",
            json!({"decision": decision, "presence": null}),
            None,
        )
        .await
        .error
        .unwrap();
    assert_eq!(
        (refused.code.as_str(), refused.field.as_deref()),
        (
            "invalid_params",
            Some("/params/decision/reconnect_schedules")
        )
    );
    assert_eq!(records(&harness), before, "no refusal appends");
    let listed = client
        .call("schedule.list", json!({}), None)
        .await
        .result
        .unwrap();
    assert_eq!(listed["items"], json!([]));
    harness.stop().await;
}

#[cfg(test)]
pub(crate) mod overlapping {
    use super::*;
    use rusqlite::OptionalExtension;

    /// Requests a run of `command` as the built-in principal; it is held until the harness
    /// releases it.
    pub async fn request(harness: &Harness, command: &str, request_id: &str) {
        let mut client = harness.local().await;
        let response = client
            .call(
                "run.request",
                json!({"command": command, "inputs": {}, "expected_schema_digest": null}),
                Some(request_id),
            )
            .await;
        assert!(response.ok, "{request_id}: {:?}", response.error);
    }

    /// How many runs of the command are past their boundary.
    pub fn started(harness: &Harness, command_id: &str) -> i64 {
        harness
            .db()
            .query_row(
                "SELECT count(*) FROM runs
                 WHERE command_id = ?1 AND state IN ('starting', 'running')",
                [command_id],
                |row| row.get(0),
            )
            .unwrap()
    }

    pub async fn until(mut done: impl FnMut() -> bool, what: &str) {
        for _ in 0..2_500 {
            if done() {
                return;
            }
            tokio::time::sleep(Duration::from_millis(2)).await;
        }
        panic!("{what} never happened");
    }

    /// The schedule's one settlement as `overlaps.json` states it: the outcome, the reason, the
    /// state its run's dispatch transaction left it in (`starting` once a dispatch record
    /// exists), null without a run, and whether an attention item was posted.
    pub fn settlement(harness: &Harness, schedule_id: &str) -> Value {
        let db = harness.db();
        let (outcome, reason, run_state): (String, Option<String>, Option<String>) = db
            .query_row(
                "SELECT o.outcome, o.reason,
                        CASE WHEN d.run_id IS NOT NULL THEN 'starting' ELSE r.state END
                 FROM occurrences o
                 LEFT JOIN runs r ON r.run_id = o.run_id
                 LEFT JOIN dispatch_records d ON d.run_id = o.run_id
                 WHERE o.schedule_id = ?1
                 UNION ALL
                 SELECT 'skipped', reason, NULL FROM skipped_occurrences WHERE schedule_id = ?1",
                [schedule_id],
                |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
            )
            .unwrap();
        json!({"outcome": outcome, "reason": reason, "run_state": run_state,
            "attention": !harness.items().is_empty()})
    }

    /// The person's parallel-runs setting for the command, on the approval endpoint.
    pub async fn parallel_runs(harness: &Harness, command_id: &str, allowed: bool) {
        let mut app = harness.app().await;
        let decided = app
            .call(
                "decision.command_settings",
                json!({"command_id": command_id, "allow_parallel_runs": allowed}),
                None,
            )
            .await;
        assert!(decided.ok, "{:?}", decided.error);
    }

    /// The outcome of the schedule's one occurrence, none when it has no occurrence row.
    pub fn outcome(harness: &Harness, schedule_id: &str) -> Option<String> {
        harness
            .db()
            .query_row(
                "SELECT outcome FROM occurrences WHERE schedule_id = ?1",
                [schedule_id],
                |row| row.get(0),
            )
            .optional()
            .unwrap()
    }

    /// Waits until whatever the executor's last queue attempt posts has been posted: the
    /// scheduler's evaluation takes `Shared::scheduler`, which the executor holds through a queue
    /// attempt and the notices of the runs it refused or blocked there, so an evaluation that
    /// ends after the occurrence settled ends after its notices.
    pub async fn notices_posted(harness: &Harness) {
        let before = harness.waiter.armed();
        harness.waiter.armed_after(before.saturating_sub(1)).await;
        harness.waiter.fire();
        harness.waiter.armed_after(before).await;
    }

    /// Plays one case of `overlaps.json`: a schedule of `sync` due at 07:00 with the case's
    /// overlap choice, the person allowing the command parallel runs when the case says so, and
    /// a held run of `sync` requested before 07:00 when one is ahead. A run ahead only at the
    /// boundary is the person's change between the two: the command allows parallel runs at the
    /// claim, so the occurrence is claimed and its run waits behind the held one for the only
    /// running slot, and the person then turns parallel runs off, so the executor's next attempt
    /// at its boundary finds the held run ahead of it.
    pub async fn play(input: &Value) -> Value {
        let at_claim = input["ahead_at_claim"].as_bool().unwrap();
        let at_boundary = input["ahead_at_boundary"].as_bool().unwrap();
        let only_at_boundary = at_boundary && !at_claim;
        let limits = Limits {
            running: if only_at_boundary { 1 } else { 4 },
            ..Limits::default()
        };
        let mut harness = Harness::new(instant("2026-06-01T06:30:00Z"), limits);
        let sync = harness.command(0, "sync", 0, Scope::AnyValid);
        harness.start().await;
        if input["allow_parallel_runs"] == true || only_at_boundary {
            parallel_runs(&harness, &sync, true).await;
        }
        let id = harness
            .enable_in_file(
                "sync",
                json!({"timing": {"kind": "interval", "anchor": "2026-06-01T07:00:00Z",
                        "every_seconds": 3600},
                    "overlap": input["overlap"]}),
            )
            .await;
        harness.hold();
        if at_claim || at_boundary {
            request(&harness, "sync", "ahead").await;
            until(|| started(&harness, &sync) == 1, "the run ahead starting").await;
        }
        harness
            .clock
            .awake(instant("2026-06-01T07:00:30Z") - harness.clock.now());
        let before = harness.waiter.armed();
        harness.waiter.fire();
        if !only_at_boundary {
            // Released once the occurrence's run left the queue, so a run ahead still runs at
            // its boundary.
            harness.settled(before).await;
        } else {
            harness.waiter.armed_after(before).await;
            assert_eq!(
                outcome(&harness, &id).as_deref(),
                Some("queued"),
                "claimed behind the run ahead, waiting for the running slot"
            );
            parallel_runs(&harness, &sync, false).await;
            until(
                || outcome(&harness, &id).as_deref() != Some("queued"),
                "the occurrence settled",
            )
            .await;
            std::fs::write(harness.release_file(), b"").unwrap();
        }
        // A failure notice follows the refusal it reports.
        if input["overlap"] == "block" && at_claim {
            until(|| !harness.items().is_empty(), "the failure notice").await;
        }
        notices_posted(&harness).await;
        let settled = settlement(&harness, &id);
        harness.stop().await;
        settled
    }
}

/// Every case of `overlaps.json` through a running runtime: the claim, the dispatch boundary
/// and the notices, for each overlap choice, with a run of the command ahead at the claim, only
/// at the boundary, or not at all, and with parallel runs allowed.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn every_overlap_case_settles_what_the_manifest_says() {
    let manifest = Manifest::load("scheduling", "overlaps").unwrap();
    let mut failures = Vec::new();
    for case in &manifest.cases {
        let got = overlapping::play(&case.input().unwrap()["json"]).await;
        let expected = case.expected().unwrap();
        if &got != expected {
            failures.push(format!(
                "{}:\n  got      {got}\n  expected {expected}",
                case.name
            ));
        }
    }
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}

/// A schedule's overlap choice is its entry's (`spec/scheduling/schedules.md`, what a schedule
/// states): an entry that writes `skip_quietly` skips, a version that leaves the choice out
/// blocks, which revises the schedule, and one that writes `block` changes nothing more, since a
/// member written at its default is the member left out. A blocking schedule's object leaves
/// the member out.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_schedules_overlap_choice_is_its_entrys() {
    let mut harness = Harness::new(instant("2026-06-01T06:30:00Z"), Limits::default());
    let sync = harness.command(0, "sync", 0, Scope::AnyValid);
    harness.start().await;
    let timing =
        json!({"kind": "interval", "anchor": "2026-06-01T00:00:00Z", "every_seconds": 3600});
    let mut client = harness.local().await;
    let [id] = <[String; 1]>::try_from(
        harness
            .schedule(
                "sync",
                &sync,
                &json!([{"timing": timing, "overlap": "skip_quietly"}]),
            )
            .await,
    )
    .unwrap();
    let shown = show(&mut client, &id).await;
    assert_eq!(
        (
            shown["schedule"]["overlap"].clone(),
            shown["revision"].clone()
        ),
        (json!("skip_quietly"), json!(1))
    );
    for (entry, revision) in [
        (json!({"timing": timing}), 2),
        (json!({"timing": timing, "overlap": "block"}), 2),
    ] {
        let kept = harness.schedule("sync", &sync, &json!([entry])).await;
        assert_eq!(kept, std::slice::from_ref(&id));
        let blocking = show(&mut client, &id).await;
        assert_eq!(
            blocking["schedule"].get("overlap"),
            None,
            "a blocking schedule leaves the member out"
        );
        assert_eq!(blocking["revision"], revision, "{entry}");
    }
    harness.stop().await;
}

/// `ARCHITECTURE.md` §10.2, a changed command, its scheduled runs included, never runs until its new
/// version is approved: a schedule enabled against the approval of a command that runs on its
/// own, whose file then writes `run: touch_id`, blocks its next occurrence with `not_approved`,
/// and nothing passes the boundary, the version approved before included.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_changed_run_setting_blocks_the_schedules_next_occurrence() {
    let mut harness = Harness::new(instant("2026-06-01T06:30:00Z"), Limits::default());
    harness.command(0, "report", 0, Scope::AnyValid);
    harness.start().await;
    let id = harness
        .enable_in_file(
            "report",
            json!({"timing": {"kind": "interval", "anchor": "2026-06-01T00:00:00Z", "every_seconds": 3600},
                "inputs": {"word": "hello"}}),
        )
        .await;
    // The admission gate reads the file again from disk at the boundary.
    let path = harness.temp.root.join("report.md");
    let approved = std::fs::read(&path).unwrap();
    std::fs::write(&path, support::touch_id(approved)).unwrap();
    harness.advance_to(instant("2026-06-01T07:30:00Z"), 0).await;
    harness.fire().await;
    let names = BTreeMap::from([(id.clone(), "report".to_owned())]);
    assert_eq!(
        harness.settlements(&names),
        vec![
            json!({"schedule": "report", "revision": 1, "due_at": "2026-06-01T07:00:00Z",
            "outcome": "blocked", "reason": "not_approved"})
        ]
    );
    let spawned: i64 = harness
        .db()
        .query_row(
            "SELECT COUNT(*) FROM runs WHERE state NOT IN ('rejected', 'cancelled')",
            [],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(spawned, 0, "nothing passed the boundary");
    harness.stop().await;
}

/// `ARCHITECTURE.md` §10.2, a `touch_id` run never dispatches without a valid presence assertion: a
/// command whose file writes `run: touch_id` and a schedule can't be approved. The approval is
/// refused with `schedule_refused` and `policy_not_allow_scoped`, at the challenge and at the
/// decision, before any Touch ID; nothing is appended, no schedule is listed, and no occurrence
/// is claimed.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_touch_id_command_is_never_scheduled() {
    let mut harness = Harness::new(instant("2026-06-01T06:30:00Z"), Limits::default());
    let report = harness.touch_id_command(0, "report");
    harness.start().await;
    let path = harness.temp.root.join("report.md");
    let scheduled = file_schedules::with_schedule(
        &std::fs::read(&path).unwrap(),
        &json!([{"timing": {"kind": "interval", "anchor": "2026-06-01T00:00:00Z", "every_seconds": 3600},
            "inputs": {"word": "hello"}}]),
    );
    let mut client = harness.local().await;
    file_schedules::serve(
        &harness.temp,
        &harness.watcher,
        &mut client,
        "report",
        &scheduled,
    )
    .await;
    let before = harness.temp.open_store().records().unwrap().len();
    let mut app = harness.app().await;
    // The decision records the file's run setting, `touch_id` as `confirm`.
    let mut decision = file_schedules::present_decision(&mut app, &report).await;
    decision["policy"] = json!("confirm");
    decision["scope"] = Value::Null;
    for (op, params) in [
        ("decision.challenge", json!({"decision": decision})),
        (
            "decision.admit",
            json!({"decision": decision, "presence": null}),
        ),
    ] {
        let refused = app.call(op, params, None).await.error.unwrap();
        assert_eq!(
            (refused.code.as_str(), refused.details["reason"].as_str()),
            ("schedule_refused", Some("policy_not_allow_scoped")),
            "{op}"
        );
    }
    assert_eq!(
        harness.temp.open_store().records().unwrap().len(),
        before,
        "no refusal appends"
    );
    let listed = client
        .call("schedule.list", json!({}), None)
        .await
        .result
        .unwrap();
    assert_eq!(listed["items"], json!([]));

    harness.advance_to(instant("2026-06-01T08:30:00Z"), 0).await;
    harness.fire().await;
    assert_eq!(harness.settlements(&BTreeMap::new()), Vec::<Value>::new());
    let runs: i64 = harness
        .db()
        .query_row("SELECT COUNT(*) FROM runs", [], |row| row.get(0))
        .unwrap();
    assert_eq!(runs, 0, "nothing was requested");
    harness.stop().await;
}
