//! The flows a requester started that are running, read for the stop question that asks whether
//! they stop or finish when the person withdraws that requester (`spec/policy/flows.md`, a
//! withdrawn requester): the schedules paused from the menu (`schedule_stop`), or a client
//! disconnected in the Connections window. Neither needs presence, and either way the requester
//! starts nothing new.
//!
//! The flows are read when the person asks, through the operations that exist. `run.status` says
//! whether a run is a flow and how it stands; `run.steps` names the runs each flow handed off and
//! the step runs it made, which are read the same way, so a sub-flow's hand-offs are found
//! whatever the flow's current graph says. A schedule's read starts from the runs of its latest
//! occurrences, which `schedule.show` names; a client's, and a schedule's whose occurrences don't
//! cover every run, read every run `history.list` reports as not ended, and the flows among them
//! whose origin is the requester join the walk. A flow the requester asked for is listed while it
//! is past its boundary and nothing has stopped it; a flow handed off below one is listed while
//! it hasn't ended and nothing has stopped it, since the choice reaches it before its boundary
//! too. A sub-flow is its parent's and isn't listed on its own. When the read can't have seen
//! every run that could be one, because a read was bounded or refused, it is short, and the
//! dialog asks even with no flow listed. A read that fails another way, with the connection lost
//! or an answer the app can't parse, ends the read there, short, with the flows found so far: the
//! read only feeds the dialog, and the decision needs nothing but the approval channel.

use std::collections::{BTreeMap, BTreeSet, VecDeque};

use overcoil_protocol::decisions::RunningFlows;
use overcoil_protocol::ops::{
    HistoryEntry, HistoryListParams, Page, RequestedBy, RequesterKind, Run, RunState, StepLane,
    SubjectKind,
};

use crate::client::{ClientError, ProtocolClient, ops};

use super::channel::ApprovalChannel;
use super::model::RunningFlowModel;
use super::{AppCore, person, result};

/// How many runs each part of the read reads before it stops looking: the walk from the
/// requester's runs, and the read of the runs the history reports as not ended.
pub(super) const MAX_RUNS_READ: usize = 256;

/// How many `history.list` pages of runs the read pages through, and how long each is.
const MAX_HISTORY_PAGES: usize = 25;
const HISTORY_PAGE: u64 = 200;

/// The requester whose running flows the read finds: a schedule, or an enrolled principal.
#[derive(Debug, Clone, Copy)]
pub(super) enum Origin<'a> {
    Schedule(&'a str),
    Principal(&'a str),
}

impl Origin<'_> {
    /// Whether this requester asked for a run no flow requested.
    fn requested(self, by: &RequestedBy) -> bool {
        match self {
            Self::Schedule(schedule_id) => {
                by.kind == RequesterKind::Schedule && by.schedule_id.as_deref() == Some(schedule_id)
            }
            Self::Principal(principal_id) => {
                by.kind == RequesterKind::Principal
                    && by.principal_id.as_deref() == Some(principal_id)
            }
        }
    }

    /// Whether a history entry's run could have come from this requester: an entry names the
    /// principal or the schedule that requested its run, and neither for a run a flow handed off
    /// (`spec/protocol/operations.md`, `history.list`), so one naming another requester didn't.
    fn could_have_requested(self, entry: &HistoryEntry) -> bool {
        match self {
            Self::Schedule(schedule_id) => {
                entry.principal_id.is_none()
                    && entry
                        .schedule_id
                        .as_deref()
                        .is_none_or(|named| named == schedule_id)
            }
            Self::Principal(principal_id) => {
                entry.schedule_id.is_none()
                    && entry
                        .principal_id
                        .as_deref()
                        .is_none_or(|named| named == principal_id)
            }
        }
    }
}

/// Where a run the walk reads came from.
#[derive(Debug, Clone)]
pub(super) enum Came {
    /// The requester asked for it.
    Origin,
    /// A flow handed it off: the title of that flow.
    HandedOff(String),
    /// A flow runs it as a step, a sub-flow when it is a flow, which is that flow's and isn't
    /// listed on its own.
    Within,
}

/// One read of the flows a requester started: the runs still to read, those read, each run's
/// record as read, the reads left before the read stops looking, whether some run that could
/// matter went unread, whether a read failed other than by a refusal, which ends the read, and
/// the flows found.
pub(super) struct Reading {
    pub queue: VecDeque<(String, Came)>,
    pub seen: BTreeSet<String>,
    pub runs: BTreeMap<String, Option<Run>>,
    pub left: usize,
    pub short: bool,
    pub failed: bool,
    pub found: Vec<RunningFlowModel>,
}

impl Reading {
    /// A read that starts from `queue`, with every read left.
    pub(super) fn from(queue: VecDeque<(String, Came)>) -> Self {
        Self {
            queue,
            seen: BTreeSet::new(),
            runs: BTreeMap::new(),
            left: MAX_RUNS_READ,
            short: false,
            failed: false,
            found: Vec::new(),
        }
    }

    /// Ends the read short, keeping the flows found, after a read failed other than by a
    /// refusal: nothing more is read.
    fn fail(&mut self) {
        self.short = true;
        self.failed = true;
        self.queue.clear();
    }
}

/// Whether a history entry's run has ended. A state this app doesn't know is read as not ended,
/// so the run is read.
fn entry_ended(state: &str) -> bool {
    serde_json::from_value::<RunState>(serde_json::Value::String(state.to_owned()))
        .is_ok_and(result::ended)
}

impl<C: ProtocolClient, A: ApprovalChannel> AppCore<C, A> {
    /// The flows the principal asked for that are running now, read afresh, with their
    /// hand-offs, and whether some run that could be one went unread.
    pub(super) fn running_flows_requested_by(
        &mut self,
        principal_id: &str,
    ) -> (Vec<RunningFlowModel>, bool) {
        let mut reading = Reading::from(VecDeque::new());
        self.read_unended(Origin::Principal(principal_id), &mut reading);
        self.walk(&mut reading);
        (reading.found, reading.short)
    }

    /// A run's record, read once per dialog and counted against the reads left; none for a run
    /// the runtime refuses to report, and none, marking the read short, once no read is left,
    /// once a read failed, or when this one fails.
    fn read_once(&mut self, reading: &mut Reading, run_id: &str) -> Option<Run> {
        if let Some(run) = reading.runs.get(run_id) {
            return run.clone();
        }
        if reading.failed || reading.left == 0 {
            reading.short = true;
            return None;
        }
        reading.left -= 1;
        let run = match ops::run_status(&mut self.client, run_id) {
            Ok(status) => Some(status.run),
            // A run the runtime doesn't report runs nothing it would stop.
            Err(ClientError::Refused(_)) => None,
            Err(_) => {
                reading.fail();
                return None;
            }
        };
        reading.runs.insert(run_id.to_owned(), run.clone());
        run
    }

    /// Reads each queued run, lists the flows the choice reaches, and queues every run each flow
    /// handed off or made a step of, until the queue is empty or no read is left.
    pub(super) fn walk(&mut self, reading: &mut Reading) {
        while let Some((run_id, came)) = reading.queue.pop_front() {
            if reading.seen.contains(&run_id) {
                continue;
            }
            if reading.left == 0 && !reading.runs.contains_key(&run_id) {
                reading.short = true;
                break;
            }
            reading.seen.insert(run_id.clone());
            let Some(run) = self.read_once(reading, &run_id) else {
                continue;
            };
            let Some(facts) = &run.flow else {
                continue;
            };
            let unstopped = !result::ended(run.state) && facts.stop.is_none();
            let listed = unstopped
                && match came {
                    Came::Origin => run.state == RunState::Running,
                    Came::HandedOff(_) => true,
                    Came::Within => false,
                };
            let rows = match ops::served(ops::run_steps(&mut self.client, &run_id)) {
                Ok(Some(rows)) => rows,
                // Rows unread may name runs that matter, which the history then finds.
                Ok(None) | Err(ClientError::Refused(_)) => {
                    reading.short = true;
                    Vec::new()
                }
                Err(_) => {
                    reading.fail();
                    Vec::new()
                }
            };
            let title = self.model.summary_title(&run.command);
            for row in &rows {
                if let Some(handed) = &row.handed_off_run_id {
                    reading
                        .queue
                        .push_back((handed.clone(), Came::HandedOff(title.clone())));
                } else if let Some(step_run) = &row.run_id {
                    // Whether the step's run is a sub-flow is its record's to say.
                    reading.queue.push_back((step_run.clone(), Came::Within));
                }
            }
            if listed {
                // Without the graph, a step is listed by its name.
                if !reading.failed && self.know_graph(&run.command.id).is_err() {
                    reading.fail();
                }
                let shape = person::shape_of(&self.model, &run.command.id);
                let mut steps: Vec<String> = Vec::new();
                for row in rows
                    .iter()
                    .filter(|row| row.lane == StepLane::Active && row.run_id.is_some())
                {
                    let step = shape.title(&row.step);
                    if !steps.contains(&step) {
                        steps.push(step);
                    }
                }
                reading.found.push(RunningFlowModel {
                    run_id: run.run_id.clone(),
                    title,
                    handed_off_by: match came {
                        Came::HandedOff(by) => Some(by),
                        Came::Origin | Came::Within => None,
                    },
                    started: run.state == RunState::Running,
                    steps,
                });
            }
        }
    }

    /// Queues every flow `history.list` reports as not ended, the walk hasn't read and whose
    /// origin is the requester, with where it came from: those the requester asked for first,
    /// then the hand-offs. The read stays short when the history doesn't end within the pages
    /// read, isn't served or fails.
    pub(super) fn read_unended(&mut self, origin: Origin<'_>, reading: &mut Reading) {
        let mut unended: Vec<String> = Vec::new();
        let mut cursor: Option<String> = None;
        let mut whole = false;
        for _ in 0..MAX_HISTORY_PAGES {
            let params = HistoryListParams {
                kinds: Some(vec![SubjectKind::Run]),
                page: Some(Page {
                    limit: Some(HISTORY_PAGE),
                    cursor: cursor.take().map(Some),
                }),
                ..HistoryListParams::default()
            };
            let listing = match ops::served(ops::history_list(&mut self.client, &params)) {
                Ok(Some(listing)) => listing,
                Ok(None) | Err(ClientError::Refused(_)) => break,
                Err(_) => {
                    reading.fail();
                    break;
                }
            };
            unended.extend(
                listing
                    .items
                    .into_iter()
                    .filter(|entry| !entry_ended(&entry.state))
                    .filter(|entry| origin.could_have_requested(entry))
                    .filter_map(|entry| entry.run_id)
                    .filter(|run_id| !reading.seen.contains(run_id)),
            );
            match listing.next_cursor {
                Some(next) => cursor = Some(next),
                None => {
                    whole = true;
                    break;
                }
            }
        }
        if !whole {
            reading.short = true;
        }
        let mut handed: Vec<(String, Came)> = Vec::new();
        for run_id in unended {
            match self.came_from(origin, reading, &run_id) {
                Some(Came::Origin) => reading.queue.push_back((run_id, Came::Origin)),
                Some(came) => handed.push((run_id, came)),
                None => {}
            }
        }
        reading.queue.extend(handed);
    }

    /// Where a flow came from when its origin, the run up its chain no flow requested, is a run
    /// the requester asked for; none for a run that is no flow, one of another origin, and one
    /// whose chain wasn't read to its origin.
    fn came_from(
        &mut self,
        origin: Origin<'_>,
        reading: &mut Reading,
        run_id: &str,
    ) -> Option<Came> {
        let run = self.read_once(reading, run_id)?;
        run.flow.as_ref()?;
        let mut came = Came::Origin;
        let mut current = run;
        for depth in 0..=person::MAX_DEPTH {
            if current.requested_by.kind != RequesterKind::Flow {
                return origin.requested(&current.requested_by).then_some(came);
            }
            let parent = current.parent.clone()?;
            let above = self.read_once(reading, &parent.run_id)?;
            if depth == 0 {
                came = if parent.detached {
                    Came::HandedOff(self.model.summary_title(&above.command))
                } else {
                    Came::Within
                };
            }
            current = above;
        }
        reading.short = true;
        None
    }
}

/// Whether the dialog asks about the running flows: it lists some, or the read was short.
pub(super) fn asks(flows: &[RunningFlowModel], unread: bool) -> bool {
    !flows.is_empty() || unread
}

/// The choice the decision carries as `running_flows`: the one chosen while the dialog asks, and
/// none otherwise.
pub(super) fn choice(asking: bool, finish: bool) -> Option<RunningFlows> {
    asking.then_some(if finish {
        RunningFlows::Finish
    } else {
        RunningFlows::Stop
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn entry(principal_id: Option<&str>, schedule_id: Option<&str>) -> HistoryEntry {
        HistoryEntry {
            entry_id: "h_1".to_owned(),
            kind: SubjectKind::Run,
            at: "2026-10-16T05:00:00.000Z".to_owned(),
            command_id: None,
            run_id: Some("run_1".to_owned()),
            verification_id: None,
            schedule_id: schedule_id.map(str::to_owned),
            principal_id: principal_id.map(str::to_owned),
            principal_name: None,
            principal_kind: None,
            state: "running".to_owned(),
            summary: "A run.".to_owned(),
            note: None,
            task_outcome: None,
            rejection_code: None,
        }
    }

    /// A history entry that names another requester is no run of this one's; one that names
    /// none, as a hand-off's doesn't, may be.
    #[test]
    fn an_entry_naming_another_requester_is_left_unread() {
        let principal = Origin::Principal("prn_1");
        let schedule = Origin::Schedule("sch_1");
        for (entry, by_principal, by_schedule) in [
            (entry(None, None), true, true),
            (entry(Some("prn_1"), None), true, false),
            (entry(Some("prn_2"), None), false, false),
            (entry(None, Some("sch_1")), false, true),
            (entry(None, Some("sch_2")), false, false),
        ] {
            assert_eq!(
                principal.could_have_requested(&entry),
                by_principal,
                "{entry:?}"
            );
            assert_eq!(
                schedule.could_have_requested(&entry),
                by_schedule,
                "{entry:?}"
            );
        }
    }
}
