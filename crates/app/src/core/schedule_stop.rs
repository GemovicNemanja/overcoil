//! The flows a schedule started that are running, read when the menu pauses the schedules
//! (`spec/policy/flows.md`, a withdrawn requester; `spec/policy/decisions.md`,
//! `decision.schedule`): the walk starts from the runs of the schedule's latest occurrences, which
//! `schedule.show` names. When that walk can't have seen every run, because `schedule.show` listed
//! as many occurrences as it lists or a read was bounded or refused, the runs `history.list`
//! reports as not ended are read too, and a `schedule.show` that fails other than by a refusal
//! leaves every run unread, so the stop question asks.

use crate::client::{ClientError, ProtocolClient, ops};

use super::AppCore;
use super::channel::ApprovalChannel;
use super::model::RunningFlowModel;
use super::running_flows::{self, Came, Origin, Reading};

/// How many occurrences `schedule.show` lists at most (`recent_occurrences`), so a listing that
/// long may leave older ones out.
const MAX_RECENT_OCCURRENCES: usize = 20;

impl<C: ProtocolClient, A: ApprovalChannel> AppCore<C, A> {
    /// The flows the schedule started that are running now, read afresh, and whether some run
    /// that could be one went unread: none for a schedule of a command that is no flow.
    pub(super) fn running_flows_of(&mut self, schedule_id: &str) -> (Vec<RunningFlowModel>, bool) {
        let detail = match ops::schedule_show(&mut self.client, schedule_id) {
            Ok(detail) => detail,
            // The decision is judged by the runtime, which says why it refuses.
            Err(ClientError::Refused(_)) => return (Vec::new(), false),
            Err(_) => return (Vec::new(), true),
        };
        if detail.step_forecasts.is_none() {
            return (Vec::new(), false);
        }
        let mut reading = Reading::from(
            detail
                .recent_occurrences
                .iter()
                .filter_map(|occurrence| occurrence.run_id.clone())
                .map(|run_id| (run_id, Came::Origin))
                .collect(),
        );
        reading.short = detail.recent_occurrences.len() >= MAX_RECENT_OCCURRENCES;
        self.walk(&mut reading);
        if reading.short && !reading.failed {
            reading.short = false;
            reading.queue.clear();
            reading.left = running_flows::MAX_RUNS_READ;
            self.read_unended(Origin::Schedule(schedule_id), &mut reading);
            self.walk(&mut reading);
        }
        (reading.found, reading.short)
    }
}
