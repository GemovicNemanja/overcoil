//! The order of a flow's steps, what a failure and a stop keep from starting, when a step's
//! condition holds, and which pending instances may be claimed under the flow's and a fan-out's
//! `max_parallel` (`spec/format/flows.md`, steps, conditions and fan-out;
//! `spec/storage/transactions.md`, step.begin and step.settle).
//!
//! Each reading here is of an evaluation's rows alone, so the coordinator decides from them as
//! decision 0017 asks: what a step follows has settled when its row says so, and a fan-out's row
//! as a whole settles once its items' rows have.

use serde_json::{Map, Value};

use overcoil_engine::verify;
use overcoil_format::v2::OnFailure;
use overcoil_store::flows::{
    Instance, InstanceRow, Lane, ParkedOn, Settlement, SkipReason, StoppedBy,
};

use super::plan::{Condition, Plan, PlanKind, PlanStep};

/// What a step settles as when a stop of its flow keeps it from starting.
pub(super) fn skipped_by(by: StoppedBy) -> Settlement {
    Settlement::Skipped(if by == StoppedBy::FlowDeadline {
        SkipReason::FlowDeadline
    } else {
        SkipReason::FlowStopped
    })
}

/// The row of `step` at the items path `at`: its one instance there, or the row of a fan-out
/// step's whole list there. Outside a fan-out scope `at` is empty; inside one it is the scope's
/// item.
pub(super) fn row_at<'a>(
    instances: &'a [InstanceRow],
    step: &str,
    at: &[u16],
) -> Option<&'a InstanceRow> {
    instances
        .iter()
        .find(|row| row.instance.step == step && row.instance.items == at)
}

/// The row of `step` as a whole at no item: its one instance, or the row of a fan-out step's
/// whole list.
pub(super) fn row_of<'a>(instances: &'a [InstanceRow], step: &str) -> Option<&'a InstanceRow> {
    row_at(instances, step, &[])
}

/// The rows one index below `at` of `step`, in item order: a fan-out's items there, or a fan-out
/// scope's items under no item.
pub(super) fn items_at<'a>(
    instances: &'a [InstanceRow],
    step: &str,
    at: &[u16],
) -> Vec<&'a InstanceRow> {
    let mut items: Vec<&InstanceRow> = instances
        .iter()
        .filter(|row| {
            row.instance.step == step
                && row.instance.items.len() == at.len() + 1
                && row.instance.items.starts_with(at)
        })
        .collect();
    items.sort_by(|a, b| a.instance.items.cmp(&b.instance.items));
    items
}

/// The rows of a fan-out step's items at no item, in item order.
pub(super) fn items_of<'a>(instances: &'a [InstanceRow], step: &str) -> Vec<&'a InstanceRow> {
    items_at(instances, step, &[])
}

/// The items paths of a scope's items, in item order: each item of a scope with `for_each` whose
/// list was read, or the scope's one instance.
pub(super) fn scope_items(instances: &[InstanceRow], scope: &PlanStep) -> Vec<Vec<u16>> {
    if scope.for_each.is_some() {
        items_of(instances, &scope.name)
            .into_iter()
            .map(|row| row.instance.items.clone())
            .collect()
    } else {
        row_of(instances, &scope.name)
            .map(|_| Vec::new())
            .into_iter()
            .collect()
    }
}

fn settled(instances: &[InstanceRow], step: &str, at: &[u16]) -> bool {
    row_at(instances, step, at).is_some_and(|row| row.lane == Lane::Settled)
}

/// Whether a step's turn has come in the scope item `at`: every step it follows settled there,
/// and, for a clean-up step, every step of its list that isn't one. A service's and an inner
/// step's turn also waits on their scope ([`stage`]).
pub(super) fn turn_has_come(
    instances: &[InstanceRow],
    plan: &Plan,
    step: &PlanStep,
    at: &[u16],
) -> bool {
    step.follows.iter().all(|name| settled(instances, name, at))
        && (!step.always
            || plan
                .list(step.scope.as_deref())
                .filter(|other| !other.always)
                .all(|other| settled(instances, &other.name, at)))
}

/// Whether a step failed in the scope item `at`: its row there settled failed, or, for a fan-out
/// step, an item's did.
pub(super) fn failed(instances: &[InstanceRow], step: &PlanStep, at: &[u16]) -> bool {
    let failed = |row: &InstanceRow| row.settlement.is_some_and(Settlement::failed);
    row_at(instances, &step.name, at).is_some_and(failed)
        || (step.for_each.is_some() && items_at(instances, &step.name, at).into_iter().any(failed))
}

/// Whether a failure stopped the list `scope` holds in its item `at`, the top-level list for
/// none: a step of it under `on_failure: stop` failed, so no further step of it starts but its
/// clean-up steps.
pub(super) fn list_failed(
    instances: &[InstanceRow],
    plan: &Plan,
    scope: Option<&str>,
    at: &[u16],
) -> bool {
    plan.list(scope)
        .any(|step| step.on_failure == OnFailure::Stop && failed(instances, step, at))
}

/// Where a scope item stands for its services and inner steps (`spec/results/flows.md`, services
/// and leases).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Stage {
    /// Not begun, settled, waiting for a place under its scope's `max_parallel`, or waiting for
    /// its leases: nothing of it begins.
    Closed,
    /// Holding its leases: its services begin, and its inner steps wait for them to be ready.
    Services,
    /// Every service reported ready, or it has none: its inner steps begin.
    Ready,
    /// A service settled without ever reporting ready: its inner steps settle skipped.
    NotReady,
}

/// Whether the item `at` of `scope` has a place under the scope's `max_parallel`: a scope that
/// doesn't fan out has one item, which always has; a fan-out scope's item has one while it is
/// among the first `max_parallel` of its items that haven't settled, in item order. Items only
/// ever settle, so an item that has a place keeps it until it settles, and the next one takes the
/// place it frees (`spec/format/flows.md`, fan-out).
pub(super) fn admitted(instances: &[InstanceRow], scope: &PlanStep, at: &[u16]) -> bool {
    let Some(fan) = &scope.for_each else {
        return true;
    };
    items_of(instances, &scope.name)
        .into_iter()
        .filter(|row| row.lane != Lane::Settled)
        .take(usize::try_from(fan.max_parallel).unwrap_or(usize::MAX))
        .any(|row| row.instance.items == at)
}

/// Where the item `at` of `scope` stands: `leased` says whether it holds every lease it declares,
/// and `ready` whether a service's latest run in the item reported ready.
pub(super) fn stage(
    instances: &[InstanceRow],
    plan: &Plan,
    scope: &PlanStep,
    at: &[u16],
    leased: bool,
    ready: &dyn Fn(&str) -> bool,
) -> Stage {
    let open = row_at(instances, &scope.name, at)
        .is_some_and(|row| row.lane == Lane::Pending && row.lease_wait_at.is_none());
    if !open || !leased || !admitted(instances, scope, at) {
        return Stage::Closed;
    }
    let mut services = plan.services_of(&scope.name).peekable();
    if services.peek().is_none() {
        return Stage::Ready;
    }
    let mut all_ready = true;
    for service in services {
        let Some(row) = row_at(instances, &service.name, at) else {
            return Stage::Services;
        };
        let is_ready = ready(&service.name);
        if row.lane == Lane::Settled && !is_ready {
            return Stage::NotReady;
        }
        all_ready &= is_ready;
    }
    if all_ready {
        Stage::Ready
    } else {
        Stage::Services
    }
}

/// Whether the item `at` of a scope has started: one of its services or inner steps has a row
/// there.
pub(super) fn started(instances: &[InstanceRow], scope: &str, plan: &Plan, at: &[u16]) -> bool {
    plan.steps
        .iter()
        .filter(|member| member.scope.as_deref() == Some(scope))
        .any(|member| row_at(instances, &member.name, at).is_some())
}

/// The scope items whose inner steps have all settled, each as its scope and its items path, so
/// their services that still run are stopped (`spec/results/flows.md`, the stop at the scope's
/// end).
pub(super) fn ended_scopes<'a>(
    instances: &[InstanceRow],
    plan: &'a Plan,
) -> Vec<(&'a str, Vec<u16>)> {
    let mut ended = Vec::new();
    for scope in plan
        .steps
        .iter()
        .filter(|step| step.kind == PlanKind::Scope)
    {
        for at in scope_items(instances, scope) {
            if started(instances, &scope.name, plan, &at)
                && plan
                    .list(Some(&scope.name))
                    .all(|inner| settled(instances, &inner.name, &at))
            {
                ended.push((scope.name.as_str(), at));
            }
        }
    }
    ended
}

/// What one evaluation reads of a step's latest run for a condition: the state its run ended in
/// and its task outcome's status, each none when it has none, and its accepted outputs.
#[derive(Debug, Clone, Default, PartialEq)]
pub(super) struct RunRead {
    pub state: Option<String>,
    pub task_status: Option<String>,
    pub outputs: Option<Map<String, Value>>,
}

/// Whether a condition holds. A `step`, `process`, `task` or `assert` condition doesn't hold
/// when its step didn't run, which `ran` answers with none, or when the outputs it reads aren't
/// available; an `input` condition doesn't hold when the flow parameter has no value, which
/// `input` answers with none; `all`, `any` and `not` combine the results as usual.
pub(super) fn holds(
    condition: &Condition,
    ran: &dyn Fn(&str) -> Option<RunRead>,
    input: &dyn Fn(&str) -> Option<Value>,
) -> bool {
    match condition {
        Condition::Process { step, states } => ran(step)
            .and_then(|run| run.state)
            .is_some_and(|state| states.contains(&state)),
        Condition::Task { step, statuses } => ran(step)
            .and_then(|run| run.task_status)
            .is_some_and(|status| statuses.contains(&status)),
        Condition::Assert { step, assertion } => {
            ran(step)
                .and_then(|run| run.outputs)
                .is_some_and(|outputs| {
                    verify::evaluate(assertion, Some(&Value::Object(outputs))).passed
                })
        }
        Condition::Input {
            input: name,
            assertion,
        } => input(name).is_some_and(|value| verify::evaluate(assertion, Some(&value)).passed),
        Condition::All(all) => all.iter().all(|each| holds(each, ran, input)),
        Condition::Any(any) => any.iter().any(|each| holds(each, ran, input)),
        Condition::Not(not) => !holds(not, ran, input),
    }
}

/// Where a scope item stands, by its scope and its items path.
pub(super) type Stages<'a> = dyn Fn(&PlanStep, &[u16]) -> Stage + 'a;

/// Whether a service's latest run in a scope item reported ready, by its name and the item's
/// items path.
pub(super) type Readiness<'a> = dyn Fn(&str, &[u16]) -> bool + 'a;

/// The settlements an evaluation makes with no run (`spec/storage/transactions.md`,
/// step.settle), with the rows of the fan-outs and scopes whose members they move out of
/// `pending`:
///
/// - once the flow is stopped, every pending instance, and every one parked, skipped for the
///   stop, except those of the clean-up steps that still run, which `stop_of` answers none for.
///   An instance between a poll's or a retry's attempts is settled for `stopped`, the flow's own
///   stop, a clean-up step's too, and the store settles it `ran`, failed, instead;
/// - every other pending instance a failure keeps from starting: one of a step that isn't a
///   clean-up step once its list stopped, and an item of a fan-out under `on_failure: stop` once
///   another of its items failed, a fan-out scope's item that hasn't started included. A fan-out
///   that started is a step that started, so another step's failure leaves its items to go on,
///   and so is an instance between a poll's or a retry's attempts, which `between` answers for,
///   so a failure never keeps it from its next attempt;
/// - every pending service of a scope item one of whose services settled without reporting
///   ready, skipped with `service_not_ready`, which `stages` answers for each scope item;
/// - the row of a fan-out step as a whole once its items settled, `ran`, failed when an item did;
///   and a scope item's row once it started and every service and inner step of it settled,
///   `ran`, failed when one of them failed or a service never reported ready, which `ready`
///   answers. A scope item that started is settled by nothing else; one that hasn't is skipped
///   as a step is.
pub(super) fn settlements(
    instances: &[InstanceRow],
    plan: &Plan,
    stopped: Option<StoppedBy>,
    stop_of: &dyn Fn(&PlanStep) -> Option<StoppedBy>,
    between: &dyn Fn(&Instance) -> bool,
    stages: &Stages<'_>,
    ready: &Readiness<'_>,
) -> (Vec<(Instance, Settlement)>, Vec<Instance>) {
    let mut settle = Vec::new();
    let mut enclosing: Vec<Instance> = Vec::new();
    for row in instances {
        let Some(step) = plan.step(&row.instance.step) else {
            continue;
        };
        if row.lane == Lane::Settled {
            continue;
        }
        let items = &row.instance.items;
        let at = plan.at_of(step, items);
        let depth = plan.depth(step);
        // A step with `for_each` has its row as a whole one index above its items.
        if step.for_each.is_some() && items.len() + 1 == depth {
            let listed = items_at(instances, &step.name, items);
            if listed.iter().all(|item| item.lane == Lane::Settled) {
                let failed = listed
                    .iter()
                    .any(|item| item.settlement.is_some_and(Settlement::failed));
                settle.push((row.instance.clone(), Settlement::Ran { failed }));
            }
            continue;
        }
        // A scope's item: its members sit at its own items path.
        if step.kind == PlanKind::Scope && started(instances, &step.name, plan, items) {
            let members: Vec<&PlanStep> = plan
                .steps
                .iter()
                .filter(|member| member.scope.as_deref() == Some(step.name.as_str()))
                .collect();
            let done = members
                .iter()
                .all(|member| settled(instances, &member.name, items));
            if done {
                let failed = members.iter().any(|member| {
                    failed(instances, member, items)
                        || (member.kind == PlanKind::Service && !ready(&member.name, items))
                });
                settle.push((row.instance.clone(), Settlement::Ran { failed }));
            }
            continue;
        }
        let next_attempt = row.lane == Lane::Parked && row.parked_on == Some(ParkedOn::NextAttempt);
        let waiting = row.lane == Lane::Pending
            || next_attempt
            || (row.lane == Lane::Parked && row.parked_on == Some(ParkedOn::Person));
        if !waiting {
            continue;
        }
        let started = next_attempt || (row.lane == Lane::Pending && between(&row.instance));
        // An item of a fan-out: its siblings are the rows one index below its row as a whole.
        let item_of_fan_out = step.for_each.is_some() && items.len() == depth;
        let item_failed = item_of_fan_out
            && step.on_failure == OnFailure::Stop
            && items
                .split_last()
                .map(|(_, whole)| items_at(instances, &step.name, whole))
                .unwrap_or_default()
                .iter()
                .any(|item| item.settlement.is_some_and(Settlement::failed));
        let list_failed = step.kind != PlanKind::Service
            && list_failed(instances, plan, step.scope.as_deref(), at);
        let not_ready = step.kind == PlanKind::Service
            && row.lane == Lane::Pending
            && plan
                .scope_of(step)
                .is_some_and(|scope| stages(scope, at) == Stage::NotReady);
        let stop = if started { stopped } else { stop_of(step) };
        let settlement = match stop {
            Some(by) => skipped_by(by),
            None if started => continue,
            None if not_ready => Settlement::Skipped(SkipReason::ServiceNotReady),
            None if row.lane == Lane::Pending
                && ((list_failed && !step.always && !item_of_fan_out) || item_failed) =>
            {
                Settlement::Skipped(SkipReason::StoppedByFailure)
            }
            None => continue,
        };
        for whole in enclosing_rows(plan, &row.instance) {
            if !enclosing.contains(&whole) {
                enclosing.push(whole);
            }
        }
        settle.push((row.instance.clone(), settlement));
    }
    (settle, enclosing)
}

/// The rows an instance sits in, which take its `began_at` when it first leaves `pending`: a
/// fan-out's row as a whole for one of its items, and for a service or an inner step its scope's
/// item, with a fan-out scope's row as a whole.
pub(super) fn enclosing_rows(plan: &Plan, instance: &Instance) -> Vec<Instance> {
    let mut rows = Vec::new();
    let Some(step) = plan.step(&instance.step) else {
        // A step the plan doesn't hold is read as a top-level one.
        if let Some((_, whole)) = instance.items.split_last() {
            rows.push(Instance::new(&instance.flow_run_id, &instance.step, whole));
        }
        return rows;
    };
    let at = plan.at_of(step, &instance.items);
    if step.for_each.is_some()
        && instance.items.len() == plan.depth(step)
        && let Some((_, whole)) = instance.items.split_last()
    {
        rows.push(Instance::new(&instance.flow_run_id, &instance.step, whole));
    }
    if let Some(scope) = plan.scope_of(step) {
        rows.push(Instance::new(&instance.flow_run_id, &scope.name, at));
        if scope.for_each.is_some() {
            rows.push(Instance::new(&instance.flow_run_id, &scope.name, &[]));
        }
    }
    rows
}

/// The pending instances that may be claimed now, in written order and item order: each of a
/// step `stop_of` leaves to run, while fewer than the flow's `max_parallel` call steps' instances
/// are active, counting each fan-out item, and, for an item, fewer than its fan-out's
/// `max_parallel` of its items are, counted within its scope item. A service counts toward
/// neither, and its run is claimed whatever they hold (`spec/format/runners.md`,
/// `max_parallel`). Each is counted as active once listed, so claiming every one keeps both
/// bounds.
pub(super) fn claimable<'a>(
    instances: &'a [InstanceRow],
    plan: &Plan,
    stop_of: &dyn Fn(&PlanStep) -> Option<StoppedBy>,
) -> Vec<&'a InstanceRow> {
    let call = |name: &str| {
        plan.step(name)
            .is_some_and(|step| step.kind == PlanKind::Call)
    };
    let mut live = instances
        .iter()
        .filter(|row| row.lane == Lane::Active && call(&row.instance.step))
        .count();
    let flow_max = usize::try_from(plan.max_parallel).unwrap_or(usize::MAX);
    let mut claimable = Vec::new();
    for step in plan.steps.iter().filter(|step| step.runs_a_child()) {
        if stop_of(step).is_some() {
            continue;
        }
        // The rows that hold its runs, in item order, each with the row as a whole it sits in.
        let depth = plan.depth(step);
        let mut runs: Vec<&InstanceRow> = instances
            .iter()
            .filter(|row| row.instance.step == step.name && row.instance.items.len() == depth)
            .collect();
        runs.sort_by(|a, b| a.instance.items.cmp(&b.instance.items));
        if step.kind == PlanKind::Service {
            claimable.extend(runs.into_iter().filter(|row| row.lane == Lane::Pending));
            continue;
        }
        let fan_max = step.for_each.as_ref().map_or(usize::MAX, |fan| {
            usize::try_from(fan.max_parallel).unwrap_or(usize::MAX)
        });
        let whole_of = |row: &InstanceRow| -> Vec<u16> {
            if step.for_each.is_some() {
                row.instance
                    .items
                    .split_last()
                    .map(|(_, whole)| whole.to_vec())
                    .unwrap_or_default()
            } else {
                row.instance.items.clone()
            }
        };
        let mut taken: Vec<(Vec<u16>, usize)> = Vec::new();
        for row in &runs {
            if row.lane == Lane::Active {
                count(&mut taken, whole_of(row));
            }
        }
        for row in runs.into_iter().filter(|row| row.lane == Lane::Pending) {
            if live >= flow_max {
                break;
            }
            let whole = whole_of(row);
            if taken
                .iter()
                .find(|(of, _)| *of == whole)
                .is_some_and(|(_, live)| *live >= fan_max)
            {
                continue;
            }
            count(&mut taken, whole);
            claimable.push(row);
            live += 1;
        }
    }
    claimable
}

/// Counts one more live run under the row as a whole `whole`.
fn count(taken: &mut Vec<(Vec<u16>, usize)>, whole: Vec<u16>) {
    match taken.iter_mut().find(|(of, _)| *of == whole) {
        Some((_, live)) => *live += 1,
        None => taken.push((whole, 1)),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::flows::plan::{Binding, FanOut};
    use overcoil_engine::example::{Assertion, AssertionCheck};

    const FLOW: &str = "run_f";

    fn row(step: &str, items: &[u16], lane: Lane, settlement: Option<Settlement>) -> InstanceRow {
        InstanceRow {
            instance: Instance::new(FLOW, step, items),
            lane,
            parked_on: None,
            parked_at: None,
            until: None,
            active_run_id: None,
            lease_wait_at: None,
            settlement,
            duplicate_of_run_id: None,
            duplicate_of_offer_id: None,
            began_at: None,
            settled_at: None,
        }
    }

    fn ran(failed: bool) -> Option<Settlement> {
        Some(Settlement::Ran { failed })
    }

    fn step(name: &str, follows: &[&str]) -> PlanStep {
        PlanStep {
            follows: follows.iter().map(|name| (*name).to_owned()).collect(),
            ..PlanStep::new(name, "c")
        }
    }

    fn fan(name: &str, max_parallel: u32) -> PlanStep {
        PlanStep {
            for_each: Some(FanOut {
                over: Binding::Literal(Value::Array(Vec::new())),
                item: name.to_owned(),
                max_items: 10,
                max_parallel,
            }),
            ..step(name, &[])
        }
    }

    fn plan(steps: Vec<PlanStep>, max_parallel: u32) -> Plan {
        Plan {
            steps,
            max_parallel,
            ..Plan::default()
        }
    }

    const RUNS: fn(&PlanStep) -> Option<StoppedBy> = |_| None;

    /// No instance is between a poll's or a retry's attempts.
    const FRESH: fn(&Instance) -> bool = |_| false;

    /// No scope holds a service.
    const CLOSED: fn(&PlanStep, &[u16]) -> Stage = |_, _| Stage::Closed;

    /// No service reported ready.
    const NOT_READY: fn(&str, &[u16]) -> bool = |_, _| false;

    #[test]
    fn a_step_waits_for_what_it_follows_and_a_clean_up_step_for_its_whole_list() {
        let tidy = PlanStep {
            always: true,
            ..step("tidy", &["side"])
        };
        let plan = plan(vec![step("list", &[]), step("side", &[]), tidy.clone()], 2);
        let side_done = [
            row("list", &[], Lane::Active, None),
            row("side", &[], Lane::Settled, ran(false)),
        ];
        assert!(turn_has_come(&[], &plan, &plan.steps[1], &[]));
        assert!(!turn_has_come(&side_done, &plan, &tidy, &[]));
        let all_done = [
            row("list", &[], Lane::Settled, ran(true)),
            row("side", &[], Lane::Settled, ran(false)),
        ];
        assert!(turn_has_come(&all_done, &plan, &tidy, &[]));
    }

    #[test]
    fn a_failure_under_stop_keeps_the_rest_of_the_list_and_its_items_from_starting() {
        let tidy = PlanStep {
            always: true,
            ..step("tidy", &[])
        };
        let mut each = fan("each", 1);
        each.on_failure = OnFailure::Continue;
        let mut stopping = fan("stopping", 1);
        stopping.on_failure = OnFailure::Stop;
        let plan = plan(
            vec![step("fetch", &[]), step("later", &[]), each, stopping, tidy],
            8,
        );
        let instances = [
            row("fetch", &[], Lane::Settled, ran(true)),
            row("later", &[], Lane::Pending, None),
            row("each", &[], Lane::Pending, None),
            row("each", &[0], Lane::Settled, ran(true)),
            row("each", &[1], Lane::Pending, None),
            row("stopping", &[], Lane::Pending, None),
            row("stopping", &[0], Lane::Settled, ran(true)),
            row("stopping", &[1], Lane::Pending, None),
            row("tidy", &[], Lane::Pending, None),
        ];
        let (settle, enclosing) =
            settlements(&instances, &plan, None, &RUNS, &FRESH, &CLOSED, &NOT_READY);
        let by_failure = Settlement::Skipped(SkipReason::StoppedByFailure);
        assert_eq!(
            settle,
            [
                (Instance::new(FLOW, "later", &[]), by_failure),
                (Instance::new(FLOW, "stopping", &[1]), by_failure),
            ],
            "a fan-out that started goes on with its items unless its own item failed under \
             stop, and a clean-up step is never kept from starting by a failure"
        );
        assert_eq!(enclosing, [Instance::new(FLOW, "stopping", &[])]);
        assert!(list_failed(&instances, &plan, None, &[]));
    }

    #[test]
    fn a_stop_skips_what_waits_but_the_clean_up_steps_it_leaves_to_run() {
        let tidy = PlanStep {
            always: true,
            ..step("tidy", &[])
        };
        let plan = plan(vec![step("fetch", &[]), tidy], 1);
        let mut parked = row("fetch", &[], Lane::Parked, None);
        parked.parked_on = Some(ParkedOn::Person);
        let instances = [parked, row("tidy", &[], Lane::Pending, None)];
        let cancelled = |step: &PlanStep| (!step.always).then_some(StoppedBy::Cancellation);
        let (settle, _) = settlements(
            &instances,
            &plan,
            Some(StoppedBy::Cancellation),
            &cancelled,
            &FRESH,
            &CLOSED,
            &NOT_READY,
        );
        assert_eq!(
            settle,
            [(
                Instance::new(FLOW, "fetch", &[]),
                Settlement::Skipped(SkipReason::FlowStopped)
            )]
        );
        let deadline = |_: &PlanStep| Some(StoppedBy::FlowDeadline);
        let (settle, _) = settlements(
            &instances,
            &plan,
            Some(StoppedBy::FlowDeadline),
            &deadline,
            &FRESH,
            &CLOSED,
            &NOT_READY,
        );
        assert_eq!(settle.len(), 2);
        assert!(
            settle
                .iter()
                .all(|(_, settled)| *settled == Settlement::Skipped(SkipReason::FlowDeadline))
        );
        assert!(claimable(&instances, &plan, &deadline).is_empty());
    }

    /// An instance between a poll's or a retry's attempts, parked on `next_attempt` or pending
    /// again, has started: a failure of its list or of another item never keeps it from its next
    /// attempt, and only a stop of its flow settles it, which the store makes `ran`, failed.
    #[test]
    fn an_instance_between_attempts_goes_on_until_its_flow_stops() {
        let mut each = fan("each", 2);
        each.on_failure = OnFailure::Stop;
        let plan = plan(vec![step("fetch", &[]), step("watch", &[]), each], 4);
        let mut parked = row("watch", &[], Lane::Parked, None);
        parked.parked_on = Some(ParkedOn::NextAttempt);
        let instances = [
            row("fetch", &[], Lane::Settled, ran(true)),
            parked,
            row("each", &[], Lane::Pending, None),
            row("each", &[0], Lane::Settled, ran(true)),
            row("each", &[1], Lane::Pending, None),
        ];
        let retrying = |instance: &Instance| instance.items == [1];
        let (settle, _) = settlements(
            &instances, &plan, None, &RUNS, &retrying, &CLOSED, &NOT_READY,
        );
        assert!(settle.is_empty(), "{settle:?}");
        let (settle, _) = settlements(&instances, &plan, None, &RUNS, &FRESH, &CLOSED, &NOT_READY);
        assert_eq!(
            settle,
            [(
                Instance::new(FLOW, "each", &[1]),
                Settlement::Skipped(SkipReason::StoppedByFailure)
            )]
        );
        let revoked = |_: &PlanStep| Some(StoppedBy::FlowStopped);
        let (settle, _) = settlements(
            &instances,
            &plan,
            Some(StoppedBy::FlowStopped),
            &revoked,
            &retrying,
            &CLOSED,
            &NOT_READY,
        );
        let stopped = Settlement::Skipped(SkipReason::FlowStopped);
        assert_eq!(
            settle,
            [
                (Instance::new(FLOW, "watch", &[]), stopped),
                (Instance::new(FLOW, "each", &[1]), stopped),
            ]
        );
    }

    /// After a cancellation a clean-up step still starts, but one between its retry's or its
    /// poll's attempts is settled for the flow's stop, so no next attempt follows; one that
    /// hasn't started is left to run.
    #[test]
    fn a_clean_up_step_between_attempts_settles_when_its_flow_stops() {
        let tidy = PlanStep {
            always: true,
            ..step("tidy", &[])
        };
        let fresh = PlanStep {
            always: true,
            ..step("fresh", &[])
        };
        let plan = plan(vec![step("fetch", &[]), tidy, fresh], 2);
        let mut parked = row("tidy", &[], Lane::Parked, None);
        parked.parked_on = Some(ParkedOn::NextAttempt);
        let instances = [
            row("fetch", &[], Lane::Settled, ran(false)),
            parked,
            row("fresh", &[], Lane::Pending, None),
        ];
        let cancelled = |step: &PlanStep| (!step.always).then_some(StoppedBy::Cancellation);
        let (settle, _) = settlements(&instances, &plan, None, &RUNS, &FRESH, &CLOSED, &NOT_READY);
        assert!(settle.is_empty(), "{settle:?}");
        let (settle, _) = settlements(
            &instances,
            &plan,
            Some(StoppedBy::Cancellation),
            &cancelled,
            &FRESH,
            &CLOSED,
            &NOT_READY,
        );
        assert_eq!(
            settle,
            [(
                Instance::new(FLOW, "tidy", &[]),
                Settlement::Skipped(SkipReason::FlowStopped)
            )]
        );
    }

    #[test]
    fn a_fan_outs_row_settles_once_its_items_have() {
        let plan = plan(vec![fan("each", 2), fan("none", 1)], 4);
        let waiting = [
            row("each", &[], Lane::Pending, None),
            row("each", &[0], Lane::Settled, ran(true)),
            row("each", &[1], Lane::Active, None),
        ];
        assert!(
            settlements(&waiting, &plan, None, &RUNS, &FRESH, &CLOSED, &NOT_READY)
                .0
                .is_empty()
        );
        let done = [
            row("each", &[], Lane::Pending, None),
            row("each", &[0], Lane::Settled, ran(true)),
            row("each", &[1], Lane::Settled, ran(false)),
            row("none", &[], Lane::Pending, None),
        ];
        assert_eq!(
            settlements(&done, &plan, None, &RUNS, &FRESH, &CLOSED, &NOT_READY).0,
            [
                (
                    Instance::new(FLOW, "each", &[]),
                    Settlement::Ran { failed: true }
                ),
                (
                    Instance::new(FLOW, "none", &[]),
                    Settlement::Ran { failed: false }
                ),
            ],
            "an empty list settles without failing"
        );
    }

    #[test]
    fn claims_keep_the_flows_and_each_fan_outs_max_parallel() {
        let plan = plan(vec![fan("each", 2), step("side", &[])], 3);
        let instances = [
            row("each", &[], Lane::Pending, None),
            row("each", &[0], Lane::Active, None),
            row("each", &[1], Lane::Pending, None),
            row("each", &[2], Lane::Pending, None),
            row("side", &[], Lane::Pending, None),
        ];
        let instance = |row: &&InstanceRow| row.instance.clone();
        // One item is live, so the fan-out takes one more, and the flow's third place goes to
        // the next step.
        assert_eq!(
            claimable(&instances, &plan, &RUNS)
                .iter()
                .map(instance)
                .collect::<Vec<_>>(),
            [
                Instance::new(FLOW, "each", &[1]),
                Instance::new(FLOW, "side", &[])
            ]
        );
        let one_at_a_time = Plan {
            max_parallel: 1,
            ..plan.clone()
        };
        assert!(claimable(&instances, &one_at_a_time, &RUNS).is_empty());
    }

    #[test]
    fn a_condition_reads_the_latest_run_of_a_step_that_ran() {
        let outputs: Map<String, Value> =
            serde_json::from_value(serde_json::json!({"names": ["a"]})).unwrap();
        let ran = |step: &str| {
            (step == "list").then(|| RunRead {
                state: Some("succeeded".to_owned()),
                task_status: Some("incomplete".to_owned()),
                outputs: Some(outputs.clone()),
            })
        };
        let none = |_: &str| None;
        let process = |step: &str, state: &str| Condition::Process {
            step: step.to_owned(),
            states: vec![state.to_owned()],
        };
        let count = |max: u64| Condition::Assert {
            step: "list".to_owned(),
            assertion: Assertion {
                check: AssertionCheck::Count,
                path: "/names".to_owned(),
                artifact: None,
                value: None,
                min: None,
                max: Some(max),
                pattern: None,
            },
        };
        assert!(holds(&process("list", "succeeded"), &ran, &none));
        assert!(!holds(&process("list", "failed"), &ran, &none));
        assert!(!holds(&process("skipped", "succeeded"), &ran, &none));
        assert!(holds(
            &Condition::Not(Box::new(process("skipped", "succeeded"))),
            &ran,
            &none
        ));
        assert!(holds(
            &Condition::Task {
                step: "list".to_owned(),
                statuses: vec!["incomplete".to_owned()]
            },
            &ran,
            &none
        ));
        assert!(holds(&count(1), &ran, &none));
        assert!(!holds(&count(0), &ran, &none));
        assert!(holds(
            &Condition::Any(vec![count(0), count(1)]),
            &ran,
            &none
        ));
        assert!(!holds(
            &Condition::All(vec![count(0), count(1)]),
            &ran,
            &none
        ));
    }

    #[test]
    fn an_input_condition_reads_the_flows_parameter_and_fails_without_its_value() {
        let ran = |_: &str| None;
        let inputs = |name: &str| (name == "dry_run").then_some(Value::Bool(true));
        let dry_run = |input: &str| Condition::Input {
            input: input.to_owned(),
            assertion: Assertion {
                check: AssertionCheck::Equals,
                path: String::new(),
                artifact: None,
                value: Some(Value::Bool(true)),
                min: None,
                max: None,
                pattern: None,
            },
        };
        assert!(holds(&dry_run("dry_run"), &ran, &inputs));
        assert!(!holds(
            &Condition::Not(Box::new(dry_run("dry_run"))),
            &ran,
            &inputs
        ));
        assert!(!holds(&dry_run("lost"), &ran, &inputs));
        let acting = |name: &str| (name == "dry_run").then_some(Value::Bool(false));
        assert!(holds(
            &Condition::Not(Box::new(dry_run("dry_run"))),
            &ran,
            &acting
        ));
    }

    /// A scope, its service and an inner step, under the top-level steps `before` and `after`.
    fn scoped(leases: bool) -> Plan {
        let member = |name: &str, kind: PlanKind| PlanStep {
            kind,
            scope: Some("site".to_owned()),
            ..step(name, &[])
        };
        let site = PlanStep {
            kind: PlanKind::Scope,
            leases: if leases {
                vec![overcoil_store::flows::LeaseRange {
                    name: "port".to_owned(),
                    low: 1,
                    high: 2,
                }]
            } else {
                Vec::new()
            },
            ..step("site", &["before"])
        };
        plan(
            vec![
                step("before", &[]),
                site,
                member("server", PlanKind::Service),
                member("check", PlanKind::Call),
                step("after", &["site"]),
            ],
            1,
        )
    }

    /// The rows an instance first leaving `pending` gives `began_at`: a top-level step none, a
    /// fan-out's item its row as a whole, a service and an inner step their scope's row, and an
    /// item of a fan-out inner step both its row as a whole and its scope's.
    #[test]
    fn an_instance_sits_in_its_fan_outs_row_and_its_scopes() {
        let mut plan = scoped(false);
        let mut each = fan("each", 2);
        each.scope = Some("site".to_owned());
        plan.steps.push(each);
        plan.steps.push(fan("top", 2));
        let at = |step: &str, items: &[u16]| Instance::new(FLOW, step, items);
        assert!(enclosing_rows(&plan, &at("before", &[])).is_empty());
        assert_eq!(enclosing_rows(&plan, &at("top", &[1])), [at("top", &[])]);
        assert_eq!(enclosing_rows(&plan, &at("server", &[])), [at("site", &[])]);
        assert_eq!(enclosing_rows(&plan, &at("check", &[])), [at("site", &[])]);
        assert_eq!(
            enclosing_rows(&plan, &at("each", &[0])),
            [at("each", &[]), at("site", &[])]
        );
    }

    /// A scope opens once it holds its leases; its inner steps wait for every service to report
    /// ready, and one that settled without reporting ready keeps them from starting.
    #[test]
    fn a_scope_opens_on_its_leases_and_its_inner_steps_on_readiness() {
        let plan = scoped(true);
        let site = plan.step("site").unwrap();
        let ready = |_: &str| true;
        let mut waiting = row("site", &[], Lane::Pending, None);
        waiting.lease_wait_at = Some(1);
        assert_eq!(stage(&[], &plan, site, &[], false, &ready), Stage::Closed);
        assert_eq!(
            stage(&[waiting], &plan, site, &[], false, &ready),
            Stage::Closed,
            "a scope waiting for its leases opens nothing"
        );
        let open = [row("site", &[], Lane::Pending, None)];
        assert_eq!(
            stage(&open, &plan, site, &[], true, &ready),
            Stage::Services
        );
        let serving = [
            row("site", &[], Lane::Pending, None),
            row("server", &[], Lane::Active, None),
        ];
        assert_eq!(
            stage(&serving, &plan, site, &[], true, &|_| false),
            Stage::Services
        );
        assert_eq!(
            stage(&serving, &plan, site, &[], true, &ready),
            Stage::Ready
        );
        let gone = [
            row("site", &[], Lane::Pending, None),
            row("server", &[], Lane::Settled, ran(false)),
        ];
        assert_eq!(
            stage(&gone, &plan, site, &[], true, &|_| false),
            Stage::NotReady
        );
        assert_eq!(
            stage(&gone, &plan, site, &[], true, &ready),
            Stage::Ready,
            "a service that exits after it reported ready leaves its inner steps to go on"
        );
        let bare = scoped(false);
        let bare = Plan {
            steps: bare
                .steps
                .into_iter()
                .filter(|step| step.kind != PlanKind::Service)
                .collect(),
            ..bare
        };
        assert_eq!(
            stage(&open, &bare, bare.step("site").unwrap(), &[], true, &|_| {
                false
            }),
            Stage::Ready,
            "a scope with no service reaches its inner steps at once"
        );
    }

    /// A started scope settles once its service and inner steps did, failed when its service
    /// never reported ready; a scope whose inner steps settled ends, so its services stop; a
    /// pending service of a scope that can't become ready is skipped; and a failure inside the
    /// scope stops its own list, never the top-level one.
    #[test]
    fn a_scope_settles_from_what_it_holds() {
        let plan = scoped(false);
        let settled = [
            row("before", &[], Lane::Settled, ran(false)),
            row("site", &[], Lane::Pending, None),
            row("server", &[], Lane::Active, None),
            row("check", &[], Lane::Settled, ran(true)),
        ];
        assert_eq!(ended_scopes(&settled, &plan), [("site", vec![])]);
        assert!(list_failed(&settled, &plan, Some("site"), &[]));
        assert!(!list_failed(&settled, &plan, None, &[]));
        let (settle, _) = settlements(&settled, &plan, None, &RUNS, &FRESH, &CLOSED, &NOT_READY);
        assert!(settle.is_empty(), "the service still runs: {settle:?}");
        let mut done = settled.clone();
        done[2] = row("server", &[], Lane::Settled, ran(false));
        let ready = |_: &str, _: &[u16]| true;
        for (ready, failed) in [
            (&ready as &dyn Fn(&str, &[u16]) -> bool, true),
            (&NOT_READY, true),
        ] {
            let (settle, _) = settlements(&done, &plan, None, &RUNS, &FRESH, &CLOSED, ready);
            assert_eq!(
                settle,
                [(Instance::new(FLOW, "site", &[]), Settlement::Ran { failed })]
            );
        }
        let mut passed = done.clone();
        passed[3] = row("check", &[], Lane::Settled, ran(false));
        let (settle, _) = settlements(&passed, &plan, None, &RUNS, &FRESH, &CLOSED, &ready);
        assert_eq!(settle[0].1, Settlement::Ran { failed: false });
        let (settle, _) = settlements(&passed, &plan, None, &RUNS, &FRESH, &CLOSED, &NOT_READY);
        assert_eq!(
            settle[0].1,
            Settlement::Ran { failed: true },
            "a service that never reported ready fails its scope"
        );
        let pending = [
            row("site", &[], Lane::Pending, None),
            row("server", &[], Lane::Pending, None),
        ];
        let not_ready = |_: &PlanStep, _: &[u16]| Stage::NotReady;
        let (settle, enclosing) =
            settlements(&pending, &plan, None, &RUNS, &FRESH, &not_ready, &NOT_READY);
        assert_eq!(
            settle,
            [(
                Instance::new(FLOW, "server", &[]),
                Settlement::Skipped(SkipReason::ServiceNotReady)
            )]
        );
        assert_eq!(enclosing, [Instance::new(FLOW, "site", &[])]);
        // A scope that hasn't started is skipped for a stop as a step is.
        let waiting = [row("site", &[], Lane::Pending, None)];
        let stopped = |_: &PlanStep| Some(StoppedBy::Cancellation);
        let (settle, _) = settlements(
            &waiting,
            &plan,
            Some(StoppedBy::Cancellation),
            &stopped,
            &FRESH,
            &CLOSED,
            &NOT_READY,
        );
        assert_eq!(
            settle,
            [(
                Instance::new(FLOW, "site", &[]),
                Settlement::Skipped(SkipReason::FlowStopped)
            )]
        );
    }

    /// A fan-out scope `splits` over items, one at a time unless `max_parallel` says more, with
    /// its service `server`, its inner fan-out `check` two items at a time, and its inner step
    /// `sum` after it; then the top-level step `after`.
    fn fanned_scope(on_failure: OnFailure, max_parallel: u32) -> Plan {
        let member = |name: &str, kind: PlanKind, follows: &[&str]| PlanStep {
            kind,
            scope: Some("splits".to_owned()),
            ..step(name, follows)
        };
        let mut splits = fan("splits", max_parallel);
        splits.kind = PlanKind::Scope;
        splits.on_failure = on_failure;
        let mut check = fan("check", 2);
        check.scope = Some("splits".to_owned());
        plan(
            vec![
                splits,
                member("server", PlanKind::Service, &[]),
                check,
                member("sum", PlanKind::Call, &["check"]),
                step("after", &["splits"]),
            ],
            8,
        )
    }

    /// A fan-out scope's items take places under its `max_parallel` in item order: an item has
    /// one while it is among that many of the items that haven't settled, and nothing of an item
    /// without one opens, whatever it holds.
    #[test]
    fn a_fan_out_scopes_items_take_places_in_item_order() {
        let plan = fanned_scope(OnFailure::Continue, 1);
        let splits = plan.step("splits").unwrap();
        let waiting = [
            row("splits", &[], Lane::Pending, None),
            row("splits", &[0], Lane::Pending, None),
            row("splits", &[1], Lane::Pending, None),
        ];
        assert!(admitted(&waiting, splits, &[0]));
        assert!(!admitted(&waiting, splits, &[1]));
        let ready = |_: &str| true;
        assert_eq!(
            stage(&waiting, &plan, splits, &[1], true, &ready),
            Stage::Closed,
            "an item with no place opens nothing"
        );
        assert_eq!(
            stage(&waiting, &plan, splits, &[0], true, &ready),
            Stage::Services
        );
        let first_done = [
            row("splits", &[], Lane::Pending, None),
            row("splits", &[0], Lane::Settled, ran(false)),
            row("splits", &[1], Lane::Pending, None),
        ];
        assert!(admitted(&first_done, splits, &[1]));
        let two = fanned_scope(OnFailure::Continue, 2);
        assert!(admitted(&waiting, two.step("splits").unwrap(), &[1]));
        assert_eq!(
            scope_items(&waiting, splits),
            [vec![0], vec![1]],
            "each item of a fan-out scope is one of its items"
        );
    }

    /// Each item of a fan-out scope runs its members at its own items path: their turn, their
    /// list's failure and the item's settlement read that item alone; the scope's row as a whole
    /// settles once its items did; an item that hasn't started is kept from starting by another
    /// item's failure under `on_failure: stop`.
    #[test]
    fn a_fan_out_scopes_items_settle_from_what_each_holds() {
        let plan = fanned_scope(OnFailure::Stop, 2);
        let sum = plan.step("sum").unwrap();
        let rows = [
            row("splits", &[], Lane::Pending, None),
            row("splits", &[0], Lane::Pending, None),
            row("splits", &[1], Lane::Pending, None),
            row("splits", &[2], Lane::Pending, None),
            row("server", &[0], Lane::Settled, ran(false)),
            row("check", &[0], Lane::Settled, ran(true)),
            row("check", &[0, 0], Lane::Settled, ran(true)),
            row("sum", &[0], Lane::Settled, ran(false)),
            row("server", &[1], Lane::Active, None),
            row("check", &[1], Lane::Pending, None),
            row("check", &[1, 0], Lane::Active, None),
        ];
        assert!(turn_has_come(&rows, &plan, sum, &[0]));
        assert!(!turn_has_come(&rows, &plan, sum, &[1]));
        assert!(list_failed(&rows, &plan, Some("splits"), &[0]));
        assert!(!list_failed(&rows, &plan, Some("splits"), &[1]));
        assert_eq!(ended_scopes(&rows, &plan), [("splits", vec![0])]);
        let ready = |_: &str, at: &[u16]| at == [0];
        let (settle, enclosing) = settlements(&rows, &plan, None, &RUNS, &FRESH, &CLOSED, &ready);
        assert_eq!(
            settle,
            [(
                Instance::new(FLOW, "splits", &[0]),
                Settlement::Ran { failed: true }
            )],
            "the item whose members settled settles, failed with its inner fan-out; the item \
             still running doesn't, and the one that hasn't started waits for the failure to \
             settle"
        );
        assert!(enclosing.is_empty());
        let mut failed = rows.clone();
        failed[1] = row("splits", &[0], Lane::Settled, ran(true));
        let (settle, enclosing) = settlements(&failed, &plan, None, &RUNS, &FRESH, &CLOSED, &ready);
        assert_eq!(
            settle,
            [(
                Instance::new(FLOW, "splits", &[2]),
                Settlement::Skipped(SkipReason::StoppedByFailure)
            )],
            "an item that hasn't started doesn't start once another failed under stop; one that \
             started goes on"
        );
        assert_eq!(enclosing, [Instance::new(FLOW, "splits", &[])]);
        let done = [
            row("splits", &[], Lane::Pending, None),
            row("splits", &[0], Lane::Settled, ran(true)),
            row("splits", &[1], Lane::Settled, ran(false)),
        ];
        assert_eq!(
            settlements(&done, &plan, None, &RUNS, &FRESH, &CLOSED, &NOT_READY).0,
            [(
                Instance::new(FLOW, "splits", &[]),
                Settlement::Ran { failed: true }
            )]
        );
    }

    /// A member of a fan-out scope sits in its scope's item and the scope's row as a whole; an
    /// item of its own fan-out in its row as a whole there too.
    #[test]
    fn a_fan_out_scopes_members_sit_in_its_item() {
        let plan = fanned_scope(OnFailure::Stop, 1);
        let at = |step: &str, items: &[u16]| Instance::new(FLOW, step, items);
        assert_eq!(
            enclosing_rows(&plan, &at("sum", &[1])),
            [at("splits", &[1]), at("splits", &[])]
        );
        assert_eq!(
            enclosing_rows(&plan, &at("check", &[1, 2])),
            [at("check", &[1]), at("splits", &[1]), at("splits", &[])]
        );
        assert_eq!(
            enclosing_rows(&plan, &at("splits", &[1])),
            [at("splits", &[])]
        );
    }

    /// An inner fan-out's `max_parallel` bounds its items within each scope item, and the flow's
    /// bounds all of them.
    #[test]
    fn an_inner_fan_out_keeps_its_bound_in_each_scope_item() {
        let plan = fanned_scope(OnFailure::Stop, 2);
        let rows = [
            row("check", &[0, 0], Lane::Active, None),
            row("check", &[0, 1], Lane::Active, None),
            row("check", &[0, 2], Lane::Pending, None),
            row("check", &[1, 0], Lane::Pending, None),
            row("check", &[1, 1], Lane::Pending, None),
            row("check", &[1, 2], Lane::Pending, None),
        ];
        let instance = |row: &&InstanceRow| row.instance.clone();
        assert_eq!(
            claimable(&rows, &plan, &RUNS)
                .iter()
                .map(instance)
                .collect::<Vec<_>>(),
            [
                Instance::new(FLOW, "check", &[1, 0]),
                Instance::new(FLOW, "check", &[1, 1])
            ]
        );
        let three = Plan {
            max_parallel: 3,
            ..plan.clone()
        };
        assert_eq!(
            claimable(&rows, &three, &RUNS)
                .iter()
                .map(instance)
                .collect::<Vec<_>>(),
            [Instance::new(FLOW, "check", &[1, 0])]
        );
    }

    /// Services are claimed whatever the flow's `max_parallel` holds, and leave it to the call
    /// steps.
    #[test]
    fn services_neither_wait_for_nor_take_a_place_under_max_parallel() {
        let plan = scoped(false);
        let instances = [
            row("site", &[], Lane::Pending, None),
            row("server", &[], Lane::Pending, None),
            row("check", &[], Lane::Pending, None),
        ];
        let instance = |row: &&InstanceRow| row.instance.clone();
        assert_eq!(
            claimable(&instances, &plan, &RUNS)
                .iter()
                .map(instance)
                .collect::<Vec<_>>(),
            [
                Instance::new(FLOW, "server", &[]),
                Instance::new(FLOW, "check", &[])
            ]
        );
        let busy = [
            row("before", &[], Lane::Active, None),
            row("server", &[], Lane::Pending, None),
            row("check", &[], Lane::Pending, None),
        ];
        assert_eq!(
            claimable(&busy, &plan, &RUNS)
                .iter()
                .map(instance)
                .collect::<Vec<_>>(),
            [Instance::new(FLOW, "server", &[])]
        );
    }
}
