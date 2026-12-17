//! Detached hand-offs (`spec/protocol/operations.md`, detached runs; `spec/policy/flows.md`): a
//! step with `detach` hands each instance's child off as a run of its own, which the flow doesn't
//! wait for and which reports nothing back to it.
//!
//! **The hand-off.** Once an instance's inputs and `dedupe_key` bind, the `step.hand_off`
//! transaction decides from the rows read inside it, in order: a key a hand-off of the step holds
//! settles the instance skipped with `deduplicated`; a step with `person: offer`, then a
//! hand-off over `max_live`, then over `max_per_day`, makes an offer holding the key in place of
//! the run; otherwise the flow-run caller requests the child's run under the step's grant and
//! the instance settles `handed_off` in the same commit, unless the transaction finds its flow
//! stopped, when it writes nothing. The key is the string form of the `dedupe_key` value, and the day starts
//! at midnight in the time zone the runtime's clock is set to when the hand-off is made.
//!
//! **After it.** A detached run is a step run of its flow until it passes its boundary: it passes
//! every gate of a step run, under the step's grant and the generation the flow pinned, from the
//! source the flow's boundary captured, and waits in `queued` behind a conflicting run or an
//! `exclusive` name. Its caller gate needs nothing of its flow once the hand-off was made, so
//! neither the flow's end nor any stop of it reaches the run; [`dispatch_queued`] takes it to its
//! boundary whether or not its flow still runs. It never receives its flow's scratch folder: a
//! detached command gets none, and a detached flow owns its own ([`super::sub_flows`]).

use std::sync::Arc;

use overcoil_store::chain::{ChainRecord, Integrity};
use overcoil_store::flows::{
    FlowRunRow, RefusalReason, Settlement, SkipReason, StepRunRow, StoppedBy,
};
use overcoil_store::runs::RunRow;

use super::inputs::{self, FlowInputs, Products};
use super::plan::Detach;
use super::stops::FlowBasis;
use super::{StopReading, View, Views, dispatch_in_order, dispatch_step, refuse_at_boundary};
use crate::clock::Clock;
use crate::executor::Places;
use crate::gates;
use crate::server::Shared;

/// The hand-off's key: the string form of its `dedupe_key` value, or how the instance settles
/// when the value isn't one a key can be. An unavailable value skips it with
/// `input_unavailable`, and a value that is neither a string nor an integer, which composition
/// keeps any flow from binding, refuses it as an invalid binding.
pub(super) fn key_of(
    detach: &Detach,
    flow_inputs: &FlowInputs,
    products: &Products,
    items: &inputs::Items,
) -> Result<String, Settlement> {
    let value = inputs::resolve(&detach.dedupe_key, flow_inputs, products, items)
        .ok_or(Settlement::Skipped(SkipReason::InputUnavailable))?;
    let invalid = Settlement::Refused(RefusalReason::InvalidBinding);
    if !(value.is_string() || value.is_i64() || value.is_u64()) {
        return Err(invalid);
    }
    overcoil_format::json_string_form(&value)
        .and_then(|bytes| String::from_utf8(bytes).ok())
        .ok_or(invalid)
}

/// The start of the day a hand-off made at `wall_ms` counts against `max_per_day` in.
pub(super) fn day_started_at(clock: &dyn Clock, wall_ms: i64) -> i64 {
    crate::clock::day_started_at(&clock.time_zone(), wall_ms)
}

/// The caller gate of a detached run at its boundary, and when its confirmation is judged again:
/// it holds once the hand-off was made while its flow ran unstopped, which the hand-off's own
/// claim checked, and reads nothing of the flow afterwards (`spec/policy/flows.md`, the flow-run
/// caller).
pub(super) fn handed_off(
    _: &FlowBasis,
    _: &RunRow,
    _: Option<&FlowRunRow>,
    _: &[ChainRecord],
    _: Integrity,
    _: &overcoil_store::flows::FlowClock,
) -> Option<StoppedBy> {
    None
}

/// How a step's run reads its flow's stops at its boundary: a detached run's never does, and a
/// clean-up step's as [`super::stop_reading`] says.
pub(super) fn at_boundary(step: &super::plan::PlanStep, cleanup: bool) -> StopReading {
    if step.detach.is_some() {
        handed_off
    } else {
        super::stop_reading(cleanup)
    }
}

/// Takes each detached run waiting in `queued` to its boundary, whether or not the flow that
/// handed it off still runs, in the order the runs were requested. The executor's loop calls it
/// after it evaluated the running flows, with the scheduler held and its attempt's `places`.
pub(crate) async fn dispatch_queued(shared: &Arc<Shared>, places: &mut Places) {
    let queued = match shared
        .with_store(|store| store.queued_detached_runs())
        .await
    {
        Ok(Ok(queued)) => queued,
        Ok(Err(error)) => {
            crate::needs_you::read_failed(
                shared,
                crate::runtime_log::BackgroundRead::DetachedRuns,
                &format!("reading the detached runs waiting failed: {error}"),
            );
            return;
        }
        Err(error) => {
            crate::needs_you::read_failed(
                shared,
                crate::runtime_log::BackgroundRead::DetachedRuns,
                &format!("reading the detached runs waiting failed: {error}"),
            );
            return;
        }
    };
    let mut views = Views::default();
    for step_run in queued {
        dispatch_in_order(shared, &step_run, &mut views, places).await;
    }
}

/// Takes one detached run waiting in `queued` to its boundary from `view`, the flow that handed
/// it off as one evaluation reads it, answering whether the run moved.
pub(super) async fn dispatch_one(
    shared: &Arc<Shared>,
    view: Option<&View>,
    step_run: &StepRunRow,
    places: &mut Places,
) -> Result<bool, String> {
    let step = view.and_then(|view| {
        view.plan
            .as_ref()
            .and_then(|plan| plan.step(&step_run.instance.step))
            .filter(|step| step.detach.is_some())
            .map(|step| (view, step.clone()))
    });
    match step {
        Some((view, step)) if step.sub_flow => {
            super::sub_flows::dispatch(shared, view, &step, &step_run.run_id).await
        }
        Some((view, step)) => dispatch_step(shared, view, &step, &step_run.run_id, places).await,
        // What the run was handed off from can't be read back, its flow's captured source
        // included, so no gate can be applied to it: it is refused at its boundary rather than
        // left holding its place in the queue and under `max_live`.
        None => {
            super::forget_inputs(shared, &[step_run.run_id.as_str()]);
            refuse_at_boundary(shared, &step_run.run_id, gates::child_changed()).await
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::flows::plan::Binding;
    use serde_json::{Value, json};

    fn detach(key: Binding) -> Detach {
        Detach {
            dedupe_key: key,
            max_live: 1,
            max_per_day: 1,
        }
    }

    #[test]
    fn a_key_is_the_string_form_of_its_value() {
        let key = |value: Value| {
            key_of(
                &detach(Binding::Literal(value)),
                &FlowInputs::default(),
                &Products::default(),
                &[],
            )
        };
        // The integer 412 and the string "412" are two keys.
        assert_eq!(key(json!(412)), Ok("412".to_owned()));
        assert_eq!(key(json!("412")), Ok("\"412\"".to_owned()));
        assert_eq!(key(json!(-3)), Ok("-3".to_owned()));
        assert_eq!(key(json!("a\u{e9}")), Ok("\"a\u{e9}\"".to_owned()));
        for value in [
            json!(1.5),
            json!(true),
            json!(null),
            json!(["a"]),
            json!({}),
        ] {
            assert_eq!(
                key(value.clone()),
                Err(Settlement::Refused(RefusalReason::InvalidBinding)),
                "{value}"
            );
        }
        // An integer past the range a string form holds has none.
        assert_eq!(
            key(json!(9_007_199_254_740_992_i64)),
            Err(Settlement::Refused(RefusalReason::InvalidBinding))
        );
    }

    #[test]
    fn a_key_that_isnt_available_skips_the_hand_off() {
        let each = detach(Binding::Each {
            item: "issue".to_owned(),
            pointer: "/id".to_owned(),
        });
        let key = |items: &inputs::Items| {
            key_of(&each, &FlowInputs::default(), &Products::default(), items)
        };
        assert_eq!(
            key(&[]),
            Err(Settlement::Skipped(SkipReason::InputUnavailable))
        );
        assert_eq!(
            key(&[("issue".to_owned(), json!({"id": "issue-7"}))]),
            Ok("\"issue-7\"".to_owned())
        );
        assert_eq!(
            key(&[("issue".to_owned(), json!({"other": 1}))]),
            Err(Settlement::Skipped(SkipReason::InputUnavailable))
        );
        // Inside a fan-out scope, the key reads the item it names: the scope's, or the step's
        // own after it.
        let scoped = [
            ("site".to_owned(), json!({"id": "site-1"})),
            ("issue".to_owned(), json!({"id": "issue-7"})),
        ];
        assert_eq!(key(&scoped), Ok("\"issue-7\"".to_owned()));
        let by_site = detach(Binding::Each {
            item: "site".to_owned(),
            pointer: "/id".to_owned(),
        });
        assert_eq!(
            key_of(
                &by_site,
                &FlowInputs::default(),
                &Products::default(),
                &scoped
            ),
            Ok("\"site-1\"".to_owned())
        );
    }
}
