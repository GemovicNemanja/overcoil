//! Schedules: `spec/scheduling/schedule.schema.json`.
//!
//! The operations schema references these shapes directly, so they live with the protocol and the
//! runtime's scheduler consumes them. A timing, a missed-run policy, an overlap choice and saved
//! inputs are also what a command file's `schedule` entry holds, so they are the format's
//! (`overcoil_format::schedule`), read here. States, reasons and causes come from the area's
//! registries, `states.json` and `reasons.json`; a reason may also be a run's rejection code, so
//! `reason` and `cause` stay strings.

use serde::{Deserialize, Serialize};

use overcoil_format::string_enum;

use crate::{CommandId, RunId, ScheduleId};

pub use overcoil_format::schedule::{Missed, Overlap, SavedInputs, SavedValue, Timing, Weekday};

/// The one schedule format version this crate reads, carried in `overcoil_schedule`.
pub const SCHEDULE_VERSION: u32 = 1;

/// What a proposer states. The runtime supplies everything else in the schedule object.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Proposal {
    pub overcoil_schedule: u32,
    pub timing: Timing,
    pub inputs: SavedInputs,
    /// Defaults to `skip` when absent.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub missed: Option<Missed>,
    /// Defaults to `block` when absent.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub overlap: Option<Overlap>,
}

impl Proposal {
    /// The overlap choice in force: the one stated, or `block`.
    pub fn overlap_in_force(&self) -> Overlap {
        self.overlap.unwrap_or_default()
    }
}

string_enum! {
    /// A schedule's state, from `spec/scheduling/states.json`.
    pub enum ScheduleState {
        Enabled = "enabled",
        Paused = "paused",
        NeedsReview = "needs_review",
    }
}

/// The schedule object the runtime holds and `schedule.show` carries.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Schedule {
    pub overcoil_schedule: u32,
    pub schedule_id: ScheduleId,
    pub command_id: CommandId,
    pub revision: u64,
    pub state: ScheduleState,
    /// Why the schedule is in its state, from `states.json`; null for enabled.
    pub cause: Option<String>,
    /// The admission generation the current enablement names; null until first enabled.
    pub generation: Option<u64>,
    pub timing: Timing,
    pub inputs: SavedInputs,
    pub missed: Missed,
    /// Written only for `skip_quietly`; absent reads as `block`.
    #[serde(default, skip_serializing_if = "Overlap::is_block")]
    pub overlap: Overlap,
}

string_enum! {
    /// What became of an occurrence, from `spec/scheduling/reasons.json`.
    pub enum OccurrenceOutcome {
        Dispatched = "dispatched",
        Skipped = "skipped",
        Blocked = "blocked",
    }
}

/// One settled occurrence, or one group of consecutive skipped occurrences of the same revision
/// with the same reason and cause.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Occurrence {
    pub schedule_id: ScheduleId,
    pub revision: u64,
    /// The due instant, or the first due instant of a group.
    pub due_at: String,
    /// The last due instant of a group; null for a single occurrence.
    pub through_at: Option<String>,
    pub count: u64,
    pub outcome: OccurrenceOutcome,
    /// A reason from `reasons.json`, or the run's rejection code; null when dispatched.
    pub reason: Option<String>,
    /// A cause the reason lists; null when the reason has none.
    pub cause: Option<String>,
    /// The run the claim created; null when the occurrence never had one.
    pub run_id: Option<RunId>,
}

string_enum! {
    /// What one step of a flow does when the flow's schedule requests it
    /// (`spec/scheduling/schedules.md`, flows).
    pub enum StepForecastKind {
        Unattended = "unattended",
        Offered = "offered",
        Skipped = "skipped",
        Waits = "waits",
        Blocked = "blocked",
    }
}

/// One call step's or service's forecast on a flow's schedule: the schema's `step_forecast`.
/// `reason` is the unattended verdict's reason for a `blocked` step, none otherwise.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct StepForecast {
    pub step: String,
    pub forecast: StepForecastKind,
    pub reason: Option<String>,
}
