//! `decision.skip_cleanup` (`spec/policy/decisions.md`): the person stops a flow and skips its
//! clean-up steps in one decision, through the `cleanup.skip` transaction
//! (`spec/storage/transactions.md`), so no clean-up step can be claimed between the stop and the
//! skip. Only the approval endpoint serves it; `run.cancel` stops a flow and leaves its clean-up
//! steps to run (`spec/policy/flows.md`, clean-up steps after a stop).
//!
//! **What it skips.** Every clean-up step with no run claimed, in any list of the flow and of each
//! sub-flow running under it at any depth, and every service and inner step of a clean-up scope,
//! which run as clean-up steps do: a step not taken up, settled skipped whole, one taken up and
//! still pending or parked, and each pending or parked item of a clean-up fan-out already taken
//! up, under its row as a whole. A clean-up scope that started is left to settle once what it
//! holds has. In a fan-out scope this holds per scope item: a clean-up member is skipped in each
//! item of its scope that started and hasn't settled, and each item of a clean-up fan-out scope
//! that hasn't started is skipped under the scope's row as a whole; an item that hasn't started
//! of a scope that isn't one settles skipped for the stop, and its members with it. The result
//! names the steps of the flow's own block it skipped; a sub-flow's are in its own step rows.

use std::sync::{Arc, PoisonError};

use serde_json::{Map, Value};

use overcoil_catalogue::Catalogue;
use overcoil_protocol::decisions::{DecisionSkipCleanupParams, DecisionSkipCleanupResult};
use overcoil_protocol::envelope::ProtocolError;
use overcoil_protocol::ops::{CancelOutcome, StepKind};
use overcoil_store::chain::StoreError;
use overcoil_store::flows::{CleanupSkipOutcome, Instance, InstanceRow, Lane, never};
use overcoil_store::instant::to_time;
use overcoil_store::open::Store;

use super::steps::{Declared, Facts};
use crate::decisions::{internal, invalid, to_map};
use crate::error;
use crate::executor;
use crate::ops::parse_params;
use crate::server::Shared;
use crate::session::APP_PRINCIPAL_ID;

/// The clean-up instances the decision names and the rows enclosing them, from the block's
/// steps and the flow's recorded instances: for each clean-up step of the flow, and each service
/// and inner step of a clean-up scope, its whole instance when none was recorded, and otherwise
/// its instance or each item of a fan-out still pending or parked, a fan-out's under its row as a
/// whole; a clean-up scope only until one of its services or inner steps was taken up. The store
/// settles only those with no run claimed.
fn named(
    flow_run_id: &str,
    declared: &[Declared],
    instances: &[InstanceRow],
) -> (Vec<Instance>, Vec<Instance>) {
    let mut steps = Vec::new();
    let mut enclosing = Vec::new();
    // Whether a row of `name` sits in the scope item `at`, at any item for none.
    let taken_up = |name: &str, at: &[u16]| {
        instances
            .iter()
            .any(|row| row.instance.step == name && row.instance.items.starts_with(at))
    };
    let in_cleanup_scope = |step: &Declared| {
        step.scope
            .as_ref()
            .is_some_and(|scope| declared.iter().any(|s| s.name == *scope && s.always))
    };
    let started = |scope: &str, at: &[u16]| {
        declared
            .iter()
            .filter(|member| member.scope.as_deref() == Some(scope))
            .any(|member| taken_up(&member.name, at))
    };
    let scope_items = |scope: &str| -> Vec<&InstanceRow> {
        instances
            .iter()
            .filter(|row| row.instance.step == scope && row.instance.items.len() == 1)
            .collect()
    };
    let cleanup = declared.iter().filter(|step| {
        (step.always || in_cleanup_scope(step))
            && !(step.kind == StepKind::Scope && !step.fans_out && started(&step.name, &[]))
    });
    for step in cleanup {
        // A member of a fan-out scope, in each item of its scope that started and hasn't
        // settled.
        if step.in_fan_out {
            let Some(scope) = step.scope.as_deref() else {
                continue;
            };
            for item in scope_items(scope) {
                let at = item.instance.items.as_slice();
                if item.lane == Lane::Settled || !started(scope, at) {
                    continue;
                }
                let rows: Vec<&InstanceRow> = instances
                    .iter()
                    .filter(|row| {
                        row.instance.step == step.name && row.instance.items.starts_with(at)
                    })
                    .collect();
                if rows.is_empty() {
                    steps.push(Instance::new(flow_run_id, &step.name, at));
                    continue;
                }
                let waiting: Vec<Instance> = rows
                    .iter()
                    .filter(|row| {
                        waits(step, &row.instance)
                            && matches!(row.lane, Lane::Pending | Lane::Parked)
                    })
                    .map(|row| row.instance.clone())
                    .collect();
                if step.fans_out && !waiting.is_empty() {
                    enclosing.push(Instance::new(flow_run_id, &step.name, at));
                }
                steps.extend(waiting);
            }
            continue;
        }
        // A clean-up fan-out scope: its whole row before its list was read, and afterwards each
        // of its items that hasn't started.
        if step.kind == StepKind::Scope && step.fans_out {
            if !taken_up(&step.name, &[]) {
                steps.push(Instance::new(flow_run_id, &step.name, &[]));
                continue;
            }
            let waiting: Vec<Instance> = scope_items(&step.name)
                .into_iter()
                .filter(|item| {
                    matches!(item.lane, Lane::Pending | Lane::Parked)
                        && !started(&step.name, &item.instance.items)
                })
                .map(|item| item.instance.clone())
                .collect();
            if !waiting.is_empty() {
                enclosing.push(Instance::new(flow_run_id, &step.name, &[]));
            }
            steps.extend(waiting);
            continue;
        }
        let rows: Vec<_> = instances
            .iter()
            .filter(|row| row.instance.step == step.name)
            .collect();
        if rows.is_empty() {
            steps.push(Instance::new(flow_run_id, &step.name, &[]));
            continue;
        }
        let waiting: Vec<Instance> = rows
            .iter()
            .filter(|row| {
                waits(step, &row.instance) && matches!(row.lane, Lane::Pending | Lane::Parked)
            })
            .map(|row| row.instance.clone())
            .collect();
        if step.fans_out && !waiting.is_empty() {
            enclosing.push(Instance::new(flow_run_id, &step.name, &[]));
        }
        steps.extend(waiting);
    }
    (steps, enclosing)
}

/// Whether `instance` is one the step runs a run for: the one instance of a step that doesn't
/// fan out, or one item of a fan-out, never its row as a whole.
fn waits(step: &Declared, instance: &Instance) -> bool {
    !step.fans_out || instance.items.len() == step.depth()
}

/// The steps `skipped` names, each once, in the order the block writes them.
fn written_order(declared: &[Declared], skipped: &[Instance]) -> Vec<String> {
    declared
        .iter()
        .filter(|step| skipped.iter().any(|instance| instance.step == step.name))
        .map(|step| step.name.clone())
        .collect()
}

/// What the decision found and did, read and written in one hold on the store.
enum Skip {
    NotFound,
    NotRunning,
    Skipped {
        flow_already_requested: bool,
        skipped: Vec<String>,
    },
}

fn skip_in(
    shared: &Shared,
    store: &mut Store,
    catalogue: &Catalogue,
    run_id: &str,
    at: i64,
) -> Result<Skip, StoreError> {
    let Some(run) = store.run(run_id)? else {
        return Ok(Skip::NotFound);
    };
    if !run.flow || run.state != "running" || store.flow_run(run_id)?.is_none() {
        return Ok(Skip::NotRunning);
    }
    let facts = Facts::read(store, catalogue, run)?;
    let (mut steps, mut enclosing) = named(
        &facts.run.run_id,
        facts.declared.as_deref().unwrap_or_default(),
        &facts.instances,
    );
    // And those of every sub-flow running under it, at any depth composition admits.
    let mut flows = vec![facts.run.run_id.clone()];
    for _ in 0..super::PARENTS_MAX {
        let mut below = Vec::new();
        for flow_run_id in &flows {
            for step_run in store.flow_step_runs(flow_run_id)? {
                let Some(sub) = store.run(&step_run.run_id)? else {
                    continue;
                };
                if step_run.detached() || !sub.flow || sub.state != "running" {
                    continue;
                }
                let sub_facts = Facts::read(store, catalogue, sub)?;
                let (sub_steps, sub_enclosing) = named(
                    &sub_facts.run.run_id,
                    sub_facts.declared.as_deref().unwrap_or_default(),
                    &sub_facts.instances,
                );
                steps.extend(sub_steps);
                enclosing.extend(sub_enclosing);
                below.push(sub_facts.run.run_id);
            }
        }
        flows = below;
    }
    let outcome = store.skip_cleanup(
        run_id,
        Some(APP_PRINCIPAL_ID),
        &steps,
        &enclosing,
        at,
        &mut never,
    )?;
    let CleanupSkipOutcome::Skipped {
        flow_already_requested,
        step_runs,
        skipped,
        ..
    } = outcome
    else {
        return Ok(Skip::NotRunning);
    };
    // The step runs the cancellation reached stop as after `run.cancel` of the flow.
    let live: Vec<String> = step_runs
        .iter()
        .filter(|run| !run.ended)
        .map(|run| run.run_id.clone())
        .collect();
    super::stop_runs(shared, &live);
    for run in step_runs.iter().filter(|run| run.ended) {
        shared
            .preparations
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .remove(&run.run_id);
        executor::notify_ended(shared, store, &run.run_id);
    }
    shared.executor.notify_one();
    Ok(Skip::Skipped {
        flow_already_requested,
        skipped: written_order(
            facts.declared.as_deref().unwrap_or_default(),
            &skipped
                .into_iter()
                .filter(|instance| instance.flow_run_id == facts.run.run_id)
                .collect::<Vec<_>>(),
        ),
    })
}

/// `decision.skip_cleanup`: for a flow's run past its boundary that hasn't ended, requests its
/// cancellation unless one was requested already, and settles every clean-up step with no run
/// claimed skipped with `person_skipped`, in one commit. It carries presence only while the
/// settings file's `presence.also_ask_for` lists `skip_cleanup`.
pub async fn skip_cleanup(
    shared: &Arc<Shared>,
    params: &Map<String, Value>,
) -> Result<Map<String, Value>, Box<ProtocolError>> {
    let params = parse_params::<DecisionSkipCleanupParams>(params)?;
    let run_id = params.run_id;
    // The run is a reference, which is checked before presence.
    let id = run_id.clone();
    let known = shared
        .with_store(move |store| store.run(&id))
        .await
        .map_err(internal)?
        .map_err(|e| internal(e.to_string()))?;
    if known.is_none() {
        return Err(error::simple("run_not_found", "No run has that ID."));
    }
    crate::presence_settings::consume_when_asked(
        shared,
        overcoil_protocol::presence::PresenceDecision::SkipCleanup,
        params.presence,
        crate::presence::asked_fingerprint(
            "skip_cleanup",
            &overcoil_protocol::decisions::SkipCleanupDecision {
                run_id: run_id.clone(),
            },
        ),
    )
    .await?;
    let at = shared.now_ms();
    let catalogue = shared.catalogue();
    let held = Arc::clone(shared);
    let id = run_id.clone();
    let skip = shared
        .with_store(move |store| skip_in(&held, store, &catalogue, &id, at))
        .await
        .map_err(internal)?
        .map_err(|e| internal(e.to_string()))?;
    match skip {
        Skip::NotFound => Err(error::simple("run_not_found", "No run has that ID.")),
        Skip::NotRunning => Err(invalid(
            "/params/run_id",
            "Only a flow\u{2019}s run that started and hasn\u{2019}t ended has clean-up steps to skip.",
        )),
        Skip::Skipped {
            flow_already_requested,
            skipped,
        } => to_map(&DecisionSkipCleanupResult {
            run_id,
            cancel: if flow_already_requested {
                CancelOutcome::AlreadyRequested
            } else {
                CancelOutcome::Requested
            },
            skipped,
            decided_at: to_time(at),
        }),
    }
}

#[cfg(test)]
mod tests {
    use overcoil_store::flows::{Settlement, SkipReason};

    use super::*;

    fn step(name: &str, cleanup: bool, fans_out: bool) -> Declared {
        Declared {
            name: name.to_owned(),
            kind: StepKind::Call,
            fans_out,
            in_fan_out: false,
            follows: Vec::new(),
            scope: None,
            child: None,
            always: cleanup,
            detached: false,
            max_parallel: fans_out.then_some(2),
        }
    }

    fn row(step: &str, items: &[u16], lane: Lane) -> InstanceRow {
        InstanceRow {
            instance: Instance::new("run_f", step, items),
            lane,
            parked_on: None,
            parked_at: None,
            until: None,
            active_run_id: None,
            lease_wait_at: None,
            settlement: (lane == Lane::Settled)
                .then_some(Settlement::Skipped(SkipReason::Condition)),
            duplicate_of_run_id: None,
            duplicate_of_offer_id: None,
            began_at: Some(1),
            settled_at: None,
        }
    }

    #[test]
    fn the_clean_up_steps_and_a_fan_outs_items_with_no_run_are_named() {
        let declared = [
            step("work", false, false),
            step("each", true, true),
            step("tidy", true, false),
            step("done", true, false),
            step("next", true, false),
        ];
        let instances = [
            row("work", &[], Lane::Active),
            row("each", &[], Lane::Active),
            row("each", &[0], Lane::Active),
            row("each", &[1], Lane::Pending),
            row("each", &[2], Lane::Parked),
            row("each", &[3], Lane::Settled),
            row("done", &[], Lane::Active),
            row("next", &[], Lane::Pending),
        ];
        let (steps, enclosing) = named("run_f", &declared, &instances);
        assert_eq!(
            steps,
            [
                Instance::new("run_f", "each", &[1]),
                Instance::new("run_f", "each", &[2]),
                Instance::new("run_f", "tidy", &[]),
                Instance::new("run_f", "next", &[]),
            ]
        );
        assert_eq!(enclosing, [Instance::new("run_f", "each", &[])]);
        // `done`, taken up whole, is left to its run; a step that isn't a clean-up step names
        // nothing.
        let (steps, enclosing) = named("run_f", &declared[..1], &instances);
        assert!(steps.is_empty() && enclosing.is_empty());
    }

    /// Inside a scope, a clean-up inner step is named, and so is everything a clean-up scope
    /// holds; the clean-up scope itself only until something of it was taken up.
    #[test]
    fn a_scopes_clean_up_steps_and_a_clean_up_scopes_members_are_named() {
        let member = |name: &str, kind: StepKind, scope: &str, always: bool| Declared {
            kind,
            scope: Some(scope.to_owned()),
            always,
            ..step(name, false, false)
        };
        let scope = |name: &str, always: bool| Declared {
            kind: StepKind::Scope,
            ..step(name, always, false)
        };
        let declared = [
            scope("site", false),
            member("server", StepKind::Service, "site", false),
            member("check", StepKind::Call, "site", false),
            member("tidy", StepKind::Call, "site", true),
            scope("cleanup", true),
            member("db", StepKind::Service, "cleanup", false),
            member("reset", StepKind::Call, "cleanup", false),
            scope("later", true),
            member("wipe", StepKind::Call, "later", false),
        ];
        let instances = [
            row("site", &[], Lane::Pending),
            row("server", &[], Lane::Active),
            row("check", &[], Lane::Active),
            row("cleanup", &[], Lane::Pending),
            row("db", &[], Lane::Active),
        ];
        let (steps, _) = named("run_f", &declared, &instances);
        assert_eq!(
            steps,
            [
                Instance::new("run_f", "tidy", &[]),
                Instance::new("run_f", "reset", &[]),
                Instance::new("run_f", "later", &[]),
                Instance::new("run_f", "wipe", &[]),
            ]
        );
    }

    #[test]
    fn the_skipped_steps_are_named_once_in_written_order() {
        let declared = [
            step("a", true, false),
            step("b", true, true),
            step("c", true, false),
        ];
        let skipped = [
            Instance::new("run_f", "c", &[]),
            Instance::new("run_f", "b", &[1]),
            Instance::new("run_f", "b", &[2]),
        ];
        assert_eq!(written_order(&declared, &skipped), ["b", "c"]);
    }
}
