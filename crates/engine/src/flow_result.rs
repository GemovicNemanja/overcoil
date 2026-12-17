//! What a flow's run reports once it ends: `spec/results/flows.md` and
//! `spec/results/flow-result.schema.json`.
//!
//! A flow runs no process and writes no result file, so the engine composes its report from how
//! each step settled. [`state`] gives the run state the flow's run ends in from the stops that
//! committed and how its top-level steps settled, and [`compose`] puts the flow result together.
//! The state, each settlement and the inputs a step bound are engine-observed; the task status,
//! summary, links and outputs are what the steps' routines reported, and a surface labels them so.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};

use overcoil_format::string_enum;
use overcoil_format::v2::OnFailure;

use crate::result::{Link, MAX_SUMMARY, ResultStatus};

/// The flow result version this module writes, carried in `overcoil_flow_result`.
pub const FLOW_RESULT_VERSION: u32 = 1;

string_enum! {
    /// The run state a flow's run ends in (`spec/results/flows.md`, the flow's state).
    pub enum FlowState {
        Succeeded = "succeeded",
        Failed = "failed",
        Cancelled = "cancelled",
        TimedOut = "timed_out",
        InterruptedUnknown = "interrupted_unknown",
    }
}

string_enum! {
    /// How a step settled (`spec/results/flows.md`, how a step settles).
    pub enum Settled {
        Ran = "ran",
        Skipped = "skipped",
        Offered = "offered",
        HandedOff = "handed_off",
        Refused = "refused",
    }
}

/// A stop that committed while the flow's run was running.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Stop {
    /// The flow reached its deadline, and its deadline stop committed.
    Deadline,
    /// A step run settled `interrupted_unknown` at a restart.
    UnknownOutcome,
    /// Any other stop: a cancellation, a withdrawn requester, a new admission generation, a
    /// revocation or a disable of the flow or a child it pins, or lockdown.
    Other,
}

/// How one step of the flow's top-level list settled, as the flow's state reads it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TopLevel {
    pub failed: bool,
    pub on_failure: OnFailure,
}

/// The state the flow's run ends in, by the first row of `spec/results/flows.md`'s table that
/// applies, and whether a top-level step failed under `on_failure: continue`.
pub fn state(stops: &[Stop], top_level: &[TopLevel]) -> (FlowState, bool) {
    let continued = top_level
        .iter()
        .any(|step| step.failed && step.on_failure == OnFailure::Continue);
    let state = if stops.contains(&Stop::Deadline) {
        FlowState::TimedOut
    } else if stops.contains(&Stop::UnknownOutcome) {
        FlowState::InterruptedUnknown
    } else if stops.contains(&Stop::Other) {
        FlowState::Cancelled
    } else if top_level
        .iter()
        .any(|step| step.failed && step.on_failure == OnFailure::Stop)
    {
        FlowState::Failed
    } else {
        FlowState::Succeeded
    };
    (state, continued)
}

/// How one step settled, or one item of a step that fans out.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Settlement {
    pub settled: Settled,
    pub failed: bool,
    /// The state its run ended in, for a call step or service that ran; null otherwise.
    pub run_state: Option<String>,
    /// Its run's task outcome status, for a call step or service that ran; null otherwise.
    pub task_status: Option<ResultStatus>,
    /// Every parameter the child declares, as the step bound it, each sensitive value masked;
    /// null for a step that never bound its child's inputs.
    pub inputs: Option<Value>,
    pub items: Option<Vec<Settlement>>,
}

/// A flow result, version 1.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct FlowResult {
    pub overcoil_flow_result: u32,
    pub state: FlowState,
    pub continued_past_failure: bool,
    pub result_step: Option<String>,
    pub task_status: Option<ResultStatus>,
    pub summary: String,
    pub links: Vec<Link>,
    pub outputs: Option<Map<String, Value>>,
    pub steps: BTreeMap<String, Settlement>,
}

/// What the result step's run reported, read from its run's normalized result, with the
/// summary of every result step that ran.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Reported {
    /// The step's name.
    pub step: String,
    /// The task outcome's status, null only when the outcome has none.
    pub task_status: Option<ResultStatus>,
    /// The summaries of the result steps that ran, [`join_summaries`] put together; empty when
    /// none of their runs left a valid result with a summary.
    pub summary: String,
    /// The result's links, none when the run left no valid result.
    pub links: Vec<Link>,
}

/// What separates the summaries of the result steps that ran in a flow's summary.
pub const SUMMARY_SEPARATOR: &str = " \u{b7} ";

/// A flow's summary from the summaries of the result steps that ran, in `result`'s order: the
/// ones that aren't empty, joined by [`SUMMARY_SEPARATOR`], and cut to [`MAX_SUMMARY`] Unicode
/// scalar values, the last of them an ellipsis, when they are longer
/// (`spec/results/flows.md`, the flow's task outcome).
pub fn join_summaries<'a>(summaries: impl IntoIterator<Item = &'a str>) -> String {
    let joined = summaries
        .into_iter()
        .filter(|summary| !summary.is_empty())
        .collect::<Vec<_>>()
        .join(SUMMARY_SEPARATOR);
    if joined.chars().count() <= MAX_SUMMARY {
        return joined;
    }
    let mut cut: String = joined.chars().take(MAX_SUMMARY - 1).collect();
    cut.push('\u{2026}');
    cut
}

/// What a flow's run reports: its state and flag, the result step's report, its outputs, and a
/// settlement for every step. A flow that declares outputs has the task status `failed` whenever
/// its outputs are null, whatever its result step reported.
pub fn compose(
    (state, continued_past_failure): (FlowState, bool),
    result: Option<Reported>,
    declares_outputs: bool,
    outputs: Option<Map<String, Value>>,
    steps: BTreeMap<String, Settlement>,
) -> FlowResult {
    let (result_step, task_status, summary, links) = match result {
        Some(reported) => (
            Some(reported.step),
            reported.task_status,
            reported.summary,
            reported.links,
        ),
        None => (None, None, String::new(), Vec::new()),
    };
    let task_status = if declares_outputs && outputs.is_none() {
        Some(ResultStatus::Failed)
    } else {
        task_status
    };
    FlowResult {
        overcoil_flow_result: FLOW_RESULT_VERSION,
        state,
        continued_past_failure,
        result_step,
        task_status,
        summary,
        links,
        outputs: if declares_outputs { outputs } else { None },
        steps,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ran(failed: bool) -> TopLevel {
        TopLevel {
            failed,
            on_failure: OnFailure::Stop,
        }
    }

    #[test]
    fn a_stop_decides_before_the_steps_and_the_flag_stays_beside_it() {
        let continued = TopLevel {
            failed: true,
            on_failure: OnFailure::Continue,
        };
        assert_eq!(
            state(&[Stop::Other, Stop::Deadline], &[ran(false)]),
            (FlowState::TimedOut, false)
        );
        assert_eq!(
            state(&[Stop::UnknownOutcome, Stop::Other], &[continued]),
            (FlowState::InterruptedUnknown, true)
        );
        assert_eq!(state(&[], &[continued]), (FlowState::Succeeded, true));
        assert_eq!(
            state(&[], &[continued, ran(true)]),
            (FlowState::Failed, true)
        );
    }

    #[test]
    fn summaries_join_in_order_leaving_out_empty_ones_and_stay_within_the_limit() {
        assert_eq!(join_summaries([]), "");
        assert_eq!(join_summaries(["", ""]), "");
        assert_eq!(
            join_summaries(["Removed 3 caches", "", "Pruned 2 worktrees"]),
            "Removed 3 caches \u{b7} Pruned 2 worktrees"
        );
        let whole = "a".repeat(MAX_SUMMARY);
        assert_eq!(join_summaries([whole.as_str()]), whole);
        let long = "\u{e9}".repeat(MAX_SUMMARY);
        let cut = join_summaries([long.as_str(), "more"]);
        assert_eq!(cut.chars().count(), MAX_SUMMARY);
        assert!(cut.ends_with("\u{e9}\u{2026}"));
    }

    #[test]
    fn outputs_not_available_fail_the_task() {
        let reported = Reported {
            step: "report".to_owned(),
            task_status: Some(ResultStatus::Complete),
            summary: "done".to_owned(),
            links: Vec::new(),
        };
        let result = compose(
            (FlowState::Succeeded, false),
            Some(reported.clone()),
            true,
            None,
            BTreeMap::new(),
        );
        assert_eq!(result.task_status, Some(ResultStatus::Failed));
        assert_eq!(result.summary, "done");
        let result = compose(
            (FlowState::Succeeded, false),
            Some(reported),
            false,
            Some(Map::new()),
            BTreeMap::new(),
        );
        assert_eq!(result.task_status, Some(ResultStatus::Complete));
        assert_eq!(result.outputs, None);
        let result = compose(
            (FlowState::Failed, false),
            None,
            false,
            None,
            BTreeMap::new(),
        );
        assert_eq!(
            (result.result_step, result.task_status, result.summary),
            (None, None, String::new())
        );
    }
}
