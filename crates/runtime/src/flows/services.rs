//! Scopes, their services and their leases (`spec/format/flows.md`, scopes and services;
//! `spec/results/flows.md`, services; `spec/storage/transactions.md`, lease.take, step.ready and
//! step.settle).
//!
//! **A scope's stages.** Each item of a scope runs all of it: a scope that doesn't fan out has
//! one item, its row, and a scope with `for_each` one per element of its list, each while it has
//! a place under the scope's `max_parallel` ([`super::control::admitted`]). An item takes its
//! leases first, through `lease.take`, in the order items began to wait for a name; then its
//! services begin, are claimed beside each other whatever the flow's `max_parallel` holds, and
//! pass their boundaries as step runs; its inner steps begin once every service of the item
//! reported ready, or settle skipped with `service_not_ready` when one settled without ever
//! reporting ready ([`super::control::stage`]). Once every inner step of the item settled, each
//! of its services still running is stopped as its scope's end, and once those services' runs
//! ended the item's row settles and its leases are released, so a later item can take them.
//!
//! **Readiness.** A service's run is watched from the moment its process started: its readiness
//! file is checked every [`CHECK_EVERY`] until a check finds a value valid against its `ready`,
//! its process exits, a stop of its run begins, or its `ready_timeout_seconds` passes, which
//! stops it as a timeout does. The first value found is committed with `step.ready`, so a restart
//! reads it from the rows; nothing else reads the file.

use std::path::PathBuf;
use std::sync::{Arc, PoisonError};
use std::time::Duration;

use serde_json::Value;
use tokio::sync::watch;

use overcoil_engine::diagnostic::ResultsDiagnostic;
use overcoil_engine::ready::Readiness;
use overcoil_engine::redact::Redaction;
use overcoil_engine::result;
use overcoil_format::v2::ValueSchema;
use overcoil_store::chain::StoreError;
use overcoil_store::flows::{
    FlowClock, Instance, Lane, LeaseOutcome, LeaseRange, StoppedBy, never,
};
use overcoil_store::open::Store;

use super::control::{self, Stage};
use super::plan::{Plan, PlanKind, PlanStep};
use super::{View, attempts, stop_runs};
use crate::server::Shared;

/// How often a service's readiness file is checked until it reports ready: more often than the
/// once a second the results area asks for.
pub(crate) const CHECK_EVERY: Duration = Duration::from_millis(250);

impl View {
    /// Whether the latest run of `service` in the scope item `at` reported ready.
    pub(super) fn ready(&self, service: &str, at: &[u16]) -> bool {
        self.ready_value(service, at).is_some()
    }

    /// The readiness value the latest run of `service` in the scope item `at` reported, once it
    /// did.
    pub(super) fn ready_value(&self, service: &str, at: &[u16]) -> Option<Value> {
        let row = control::row_at(&self.instances, service, at)?;
        let run = self.latest_run(&row.instance)?;
        run.ready_at?;
        serde_json::from_str(run.ready_json.as_deref()?).ok()
    }

    /// Whether the item `at` of `scope` holds every lease the scope declares: it declares none,
    /// the item holds its rows, or the flow's run is a flow case's, whose scope items hold the
    /// lowest integers of their ranges without taking them.
    pub(super) fn leased(&self, scope: &PlanStep, at: &[u16]) -> bool {
        scope.leases.is_empty()
            || super::play::is_flow_case(&self.run)
            || self
                .leases
                .iter()
                .any(|lease| lease.item == Instance::new(&self.run.run_id, &scope.name, at))
    }

    /// Where the item `at` of `scope` stands for its services and inner steps.
    pub(super) fn stage(&self, plan: &Plan, scope: &PlanStep, at: &[u16]) -> Stage {
        control::stage(
            &self.instances,
            plan,
            scope,
            at,
            self.leased(scope, at),
            &|service| self.ready(service, at),
        )
    }

    /// Whether a step's turn has come in the scope item `at`, at no item for a top-level step:
    /// for a service or an inner step, its scope item settled with no run, so it settles as the
    /// item did; a service's once its scope item holds its leases; an inner step's once its
    /// scope item's services are ready, or one never became ready, and the steps of its list it
    /// follows settled there.
    pub(super) fn member_turn(&self, plan: &Plan, step: &PlanStep, at: &[u16]) -> bool {
        let Some(scope) = plan.scope_of(step) else {
            return control::turn_has_come(&self.instances, plan, step, at);
        };
        if self.scope_settled_without_running(scope, at).is_some() {
            return true;
        }
        match (step.kind, self.stage(plan, scope, at)) {
            (PlanKind::Service, Stage::Services) => true,
            (PlanKind::Service, _) => false,
            (_, Stage::Ready | Stage::NotReady) => {
                control::turn_has_come(&self.instances, plan, step, at)
            }
            _ => false,
        }
    }

    /// How the item `at` of a scope that never started settled, which its services and inner
    /// steps settle as too: skipped for a stop, its list's failure, its fan-out's failure or its
    /// condition. None while it hasn't settled, or once it ran.
    pub(super) fn scope_settled_without_running(
        &self,
        scope: &PlanStep,
        at: &[u16],
    ) -> Option<overcoil_store::flows::Settlement> {
        let row = control::row_at(&self.instances, &scope.name, at)?;
        match row.settlement? {
            overcoil_store::flows::Settlement::Ran { .. } => None,
            settlement => Some(settlement),
        }
    }
}

/// The leases of each item, of any flow, that began to wait for its leases before `item`, in
/// the order they began to wait, which `lease.take` lets take first (`spec/results/flows.md`,
/// leases). Each waiter's leases are read from the plan its flow's boundary captured.
fn waiting_ahead(store: &Store, item: &Instance) -> Result<Vec<Vec<LeaseRange>>, StoreError> {
    let mut ahead = Vec::new();
    for waiter in store.lease_waiters()? {
        if waiter.instance == *item {
            break;
        }
        if let Some(scope) = attempts::plan_of(store, &waiter.instance.flow_run_id)?
            .as_ref()
            .and_then(|plan| plan.step(&waiter.instance.step))
        {
            ahead.push(scope.leases.clone());
        }
    }
    Ok(ahead)
}

/// The `lease.take` transaction for the first scope item of the flow, in written order and item
/// order, that has a place under its scope's `max_parallel`, hasn't started and holds none of the
/// leases its scope declares, when its flow's stop leaves it to run: it takes every lease in one
/// commit, or waits holding none. Answers whether it moved: it took them, or began to wait; an
/// item still waiting is no move.
pub(super) async fn take_leases(
    shared: &Arc<Shared>,
    view: &View,
    plan: &Plan,
    stop_of: &(dyn Fn(&PlanStep) -> Option<StoppedBy> + Sync),
    clock: &FlowClock,
) -> Result<bool, String> {
    if super::play::is_flow_case(&view.run) {
        return Ok(false);
    }
    for scope in plan
        .steps
        .iter()
        .filter(|step| step.kind == PlanKind::Scope && !step.leases.is_empty())
    {
        if stop_of(scope).is_some() {
            continue;
        }
        for items in control::scope_items(&view.instances, scope) {
            let Some(row) = control::row_at(&view.instances, &scope.name, &items) else {
                continue;
            };
            if row.lane != Lane::Pending
                || view.leased(scope, &items)
                || !control::admitted(&view.instances, scope, &items)
                || control::started(&view.instances, &scope.name, plan, &items)
            {
                continue;
            }
            let item = row.instance.clone();
            let leases = scope.leases.clone();
            let began_to_wait = row.lease_wait_at.is_none();
            let at = clock.wall_ms;
            let outcome = shared
                .with_store(move |store| {
                    let ahead = waiting_ahead(store, &item)?;
                    store.take_leases(&item, &leases, &ahead, at, &mut never)
                })
                .await?
                .map_err(|e| e.to_string())?;
            match outcome {
                LeaseOutcome::Taken(_) => return Ok(true),
                LeaseOutcome::Waiting { .. } if began_to_wait => return Ok(true),
                _ => {}
            }
        }
    }
    Ok(false)
}

/// The services still running of each scope item whose inner steps have all settled, which no
/// stop has reached yet: `stopped_by` `scope_end` is recorded on each in one `step.settle`
/// commit, and then each is stopped (`spec/results/flows.md`, the stop at the scope's end). Each
/// item's services stop at its own end, whatever its scope's other items are doing. Answers
/// whether it stopped any.
pub(super) async fn end_scopes(
    shared: &Arc<Shared>,
    view: &View,
    plan: &Plan,
    clock: &FlowClock,
) -> Result<bool, String> {
    let mut ending = Vec::new();
    for (scope, at) in control::ended_scopes(&view.instances, plan) {
        for service in plan.services_of(scope) {
            let Some(run_id) = control::row_at(&view.instances, &service.name, &at)
                .and_then(|row| row.active_run_id.clone())
            else {
                continue;
            };
            let running = view
                .runs
                .get(&run_id)
                .is_some_and(|run| matches!(run.state.as_str(), "starting" | "running"));
            let stopping = view
                .step_runs
                .iter()
                .any(|step_run| step_run.run_id == run_id && step_run.stopped_by.is_some());
            if running && !stopping {
                ending.push(run_id);
            }
        }
    }
    if ending.is_empty() {
        return Ok(false);
    }
    let id = view.run.run_id.clone();
    let at = clock.wall_ms;
    let recorded = ending.clone();
    shared
        .with_store(move |store| store.settle_steps(&id, &[], &[], &recorded, at, &mut never))
        .await?
        .map_err(|e| e.to_string())?;
    stop_runs(shared, &ending);
    Ok(true)
}

/// What the readiness of one service's run is watched with.
pub(crate) struct Watching {
    pub run_id: String,
    /// The readiness file, `OC_READY`.
    pub path: PathBuf,
    pub ready: ValueSchema,
    pub timeout: Duration,
    /// The values the run's output is redacted of, which a readiness value never carries.
    pub redaction: Redaction,
}

/// What became of a service's readiness by the time its watch ended.
#[derive(Debug, Clone, Default, PartialEq)]
pub(crate) struct Watched {
    /// Whether it reported ready, and the `step.ready` commit recorded it.
    pub ready: bool,
    /// Whether its readiness timeout began the stop of its run.
    pub timed_out: bool,
    /// What the last check found when it found a file that broke a rule and the service never
    /// became ready.
    pub diagnostic: Option<ResultsDiagnostic>,
}

/// Watches a service's readiness from `started`, the instant its process started, until a check
/// finds it ready, `exited` says its process ended, a stop of its run began, or its readiness
/// timeout passes on the monotonic clock, which begins its stop unless another stop began first.
pub(crate) async fn watch(
    shared: Arc<Shared>,
    watching: Watching,
    started: tokio::time::Instant,
    mut exited: watch::Receiver<bool>,
) -> Watched {
    let mut stop = shared
        .stops
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .get(&watching.run_id)
        .map(watch::Sender::subscribe);
    let mut readiness = Readiness::new();
    let never_ready = |readiness: &Readiness, timed_out: bool| Watched {
        ready: false,
        timed_out,
        diagnostic: readiness.diagnostic().cloned(),
    };
    loop {
        let stopping = stop.as_ref().is_some_and(|stop| *stop.borrow());
        if *exited.borrow() || stopping {
            return never_ready(&readiness, false);
        }
        let found = result::read_file(&watching.path);
        let observed = readiness
            .observe(found.as_deref(), &watching.redaction, &watching.ready)
            .cloned();
        #[cfg(debug_assertions)]
        {
            *shared
                .readiness_checks
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .entry(watching.run_id.clone())
                .or_default() += 1;
        }
        if let Some(value) = observed {
            let ready = record(&shared, &watching.run_id, &value).await;
            if ready {
                shared.executor.notify_one();
            }
            return Watched {
                ready,
                timed_out: false,
                diagnostic: None,
            };
        }
        let elapsed = started.elapsed();
        if elapsed >= watching.timeout {
            return never_ready(&readiness, begin_stop(&shared, &watching.run_id));
        }
        let wait = CHECK_EVERY.min(watching.timeout.saturating_sub(elapsed));
        tokio::select! {
            () = tokio::time::sleep(wait) => {}
            _ = exited.changed() => {}
            () = stopped(&mut stop) => {}
        }
    }
}

/// Ends once a stop of the run began; never, for a run with no stop request.
async fn stopped(stop: &mut Option<watch::Receiver<bool>>) {
    match stop {
        Some(stop) => {
            if stop.wait_for(|stopping| *stopping).await.is_err() {
                std::future::pending::<()>().await;
            }
        }
        None => std::future::pending::<()>().await,
    }
}

/// Begins the stop of a service's run for its readiness timeout, unless another stop began
/// first. Answers whether this one began it.
fn begin_stop(shared: &Shared, run_id: &str) -> bool {
    shared
        .stops
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .get(run_id)
        .is_some_and(|stop| {
            stop.send_if_modified(|stopping| {
                let begins = !*stopping;
                *stopping = true;
                begins
            })
        })
}

/// The `step.ready` transaction for a service's run that reported `value`. Answers whether it
/// was recorded now: a run no longer running records nothing.
async fn record(shared: &Arc<Shared>, run_id: &str, value: &Value) -> bool {
    let Ok(json) = serde_json::to_string(value) else {
        return false;
    };
    let id = run_id.to_owned();
    let at = shared.now_ms();
    match shared
        .with_store(move |store| store.record_ready(&id, at, &json, &mut never))
        .await
    {
        Ok(Ok(recorded)) => return recorded,
        Ok(Err(error)) => {
            eprintln!("overcoil-runtime: recording that run {run_id} is ready failed: {error}");
        }
        Err(error) => {
            eprintln!("overcoil-runtime: recording that run {run_id} is ready failed: {error}");
        }
    }
    shared.log.failed(crate::runtime_log::Failure::RunRecord(
        crate::runtime_log::RunPart::Ready,
    ));
    false
}
