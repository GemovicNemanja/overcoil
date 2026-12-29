//! Schedules as the protocol shows them and as a person decides about them
//! (`spec/scheduling/schedules.md`): a schedule's state derived from its row, the chain and its
//! command's present file, what approving a version does to the schedules its file holds, the
//! rules pausing and resuming satisfy, and `schedule.list` and `schedule.show`.
//!
//! None of these approves or enables anything. The person's approval of a version, on the
//! approval channel, turns on the schedules its file holds, a version that runs without approval
//! turns its own on (`crate::unapproved_schedules`), and only a person's decision there pauses or
//! resumes one (`AGENTS.md` section 4). A schedule proposed apart from its file before
//! schedules moved into the files stays `proposed`, which no decision turns on.

use std::collections::{BTreeMap, BTreeSet};
use std::sync::{Arc, PoisonError};

use serde_json::{Map, Value, json};

use overcoil_catalogue::{Catalogue, Entry};
use overcoil_engine::bind::{self, Bound, BoundVersion2, Value as InputValue};
use overcoil_format::schedule::ScheduleEntry;
use overcoil_format::v2::Kind;
use overcoil_format::{Document, parse_document};
use overcoil_protocol::envelope::ProtocolError;
use overcoil_protocol::ops::{
    EnableRefusal, ScheduleCore, ScheduleListParams, ScheduleShowParams, ScheduleShowResult,
};
use overcoil_protocol::scheduling::{
    Missed, Occurrence, OccurrenceOutcome, Proposal, SCHEDULE_VERSION, SavedInputs, SavedValue,
    Schedule, ScheduleState,
};
use overcoil_store::chain::ChainRecord;
use overcoil_store::instant::to_time;
use overcoil_store::policy::{Admission, Payload, PayloadKind, Policy, UnattendedReasonKind};
use overcoil_store::profiles::ProfileRow;
use overcoil_store::schedules::{
    OccurrenceRecord, ScheduleChange, ScheduleRow, ScheduleWrite, row_state,
};

use crate::chain::ChainView;
use crate::error;
use crate::gates::{self, bind_error};
use crate::occurrences::{self, Recurrence, TimingError};
use crate::ops::{self, Answer, Caller, Paging, answer, internal, parse_params, to_map};
use crate::presence;
use crate::server::Shared;
use crate::unapproved::WithoutApproval;

/// How many occurrences `schedule.show` returns (`spec/protocol/operations.md`).
pub const RECENT_OCCURRENCES: usize = 20;

/// A schedule's state, its cause and the generation its enablement names, derived from its row
/// and the chain (`spec/scheduling/states.json`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Standing {
    pub state: ScheduleState,
    pub cause: Option<String>,
    pub generation: Option<u64>,
}

/// The schedule's standing, or none for a removed one. `last_generation` is the generation a
/// schedule whose chain a recovery replaced still shows: for a schedule of its command's file,
/// the command's latest admission in any chain; for one enabled apart from its file, the
/// generation its latest enablement named. `present` is the executable digest of the command's
/// present file, none when it has no valid one. `pins_changed` holds the flows back to review
/// because a pin their approval records no longer holds (`ops::pins_changed`).
/// `without_approval` says whether the present version runs without approval and the schedule
/// runs on it (`crate::unapproved_schedules::enabled`); it then names no generation.
pub fn standing(
    row: &ScheduleRow,
    chain: &ChainView<'_>,
    last_generation: Option<u64>,
    present: Option<&str>,
    pins_changed: &BTreeSet<String>,
    without_approval: bool,
) -> Option<Standing> {
    let standing = |state, cause: Option<&str>, generation| Standing {
        state,
        cause: cause.map(str::to_owned),
        generation,
    };
    // A schedule only proposed apart from its file is one the move into the files removes
    // (`spec/scheduling/schedules.md`), so a row still in that state reads as removed too.
    match row.state.as_str() {
        row_state::REMOVED | row_state::PROPOSED => return None,
        _ => {}
    }
    if without_approval && row.position.is_some() {
        return Some(if row.state == row_state::PAUSED {
            standing(
                ScheduleState::Paused,
                row.pause_reason.as_deref().or(Some("person")),
                None,
            )
        } else {
            standing(ScheduleState::Enabled, None, None)
        });
    }
    if row.position.is_some() {
        return Some(file_standing(
            row,
            chain,
            last_generation,
            present,
            pins_changed,
        ));
    }
    let Some(enablement) = chain.schedule_enablement(&row.schedule_id) else {
        // Enabled once, and nothing in the current chain enables it: a recovery replaced the
        // chain that held its enablement.
        return Some(standing(
            ScheduleState::NeedsReview,
            Some("chain_replaced"),
            last_generation.or(Some(1)),
        ));
    };
    let generation = enablement.payload.generation;
    if row.state == row_state::PAUSED {
        return Some(standing(
            ScheduleState::Paused,
            row.pause_reason.as_deref().or(Some("person")),
            generation,
        ));
    }
    let current = chain.admission(&row.command_id);
    Some(match current {
        Some(current) if Some(current.payload.generation) == generation => {
            if chain.admission_revoked(&row.command_id, current.payload.generation) {
                standing(
                    ScheduleState::NeedsReview,
                    Some("admission_revoked"),
                    generation,
                )
            } else if (present.is_none() && pin_moved(chain, &current.payload))
                || pins_changed.contains(&row.command_id)
            {
                standing(
                    ScheduleState::NeedsReview,
                    Some("child_changed"),
                    generation,
                )
            } else {
                standing(ScheduleState::Enabled, None, generation)
            }
        }
        _ => standing(
            ScheduleState::NeedsReview,
            Some("admission_superseded"),
            generation,
        ),
    })
}

/// The standing of a schedule its command's file holds (`spec/scheduling/states.json`): the
/// approval in force is its enablement, so it is enabled while that approval admits the present
/// file and neither a person nor the runtime paused it, and for a flow while every pin it
/// records holds. With no admission in the current chain, a recovery replaced the chain that
/// held it, or no chain ever held one and the schedule ran without approval until its version
/// stopped qualifying.
fn file_standing(
    row: &ScheduleRow,
    chain: &ChainView<'_>,
    last_generation: Option<u64>,
    present: Option<&str>,
    pins_changed: &BTreeSet<String>,
) -> Standing {
    let standing = |state, cause: Option<&str>, generation| Standing {
        state,
        cause: cause.map(str::to_owned),
        generation,
    };
    let Some(current) = chain.admission(&row.command_id) else {
        return standing(
            ScheduleState::NeedsReview,
            Some(if last_generation.is_some() {
                "chain_replaced"
            } else {
                "eligibility_changed"
            }),
            last_generation,
        );
    };
    let generation = Some(current.payload.generation);
    if row.state == row_state::PAUSED {
        return standing(
            ScheduleState::Paused,
            row.pause_reason.as_deref().or(Some("person")),
            generation,
        );
    }
    if chain.admission_revoked(&row.command_id, current.payload.generation) {
        standing(
            ScheduleState::NeedsReview,
            Some("admission_revoked"),
            generation,
        )
    } else if present != Some(current.payload.executable_digest.as_str()) {
        // The flow's own file changed: its review needs the flow's tap whatever its pins say,
        // as its occurrences are blocked at the boundary (`scheduler::boundary_block`).
        standing(ScheduleState::NeedsReview, Some("file_changed"), generation)
    } else if pins_changed.contains(&row.command_id) {
        standing(
            ScheduleState::NeedsReview,
            Some("child_changed"),
            generation,
        )
    } else {
        standing(ScheduleState::Enabled, None, generation)
    }
}

/// Whether a flow's admission pins a child whose current generation is no longer the pinned one,
/// or whose pinned generation was revoked (`spec/scheduling/states.json`, `child_changed`), as
/// the chain alone says. An admission of any other command pins nothing. It speaks only for a flow
/// with no valid present file to judge its children by: any other flow's pins are read from the
/// catalogue, in `ops::pins_changed`, where a changed child that needs no approval still holds.
fn pin_moved(chain: &ChainView<'_>, admission: &Admission) -> bool {
    admission.flow.as_ref().is_some_and(|flow| {
        flow.children.iter().any(|pin| {
            chain
                .admission(&pin.command_id)
                .is_none_or(|current| current.payload.generation != pin.generation)
                || chain.admission_revoked(&pin.command_id, pin.generation)
        })
    })
}

/// The set `standing` reads for one schedule's command: the command alone when it is a flow back
/// to review because a pin its approval records no longer holds (`ops::pin_changed`), empty
/// otherwise.
pub(crate) fn pins_changed_of(
    shared: &Shared,
    records: &[overcoil_store::chain::ChainRecord],
    profiles: &[ProfileRow],
    without_approval: Option<WithoutApproval<'_>>,
    command_id: &str,
) -> BTreeSet<String> {
    if ops::pin_changed(shared, records, profiles, without_approval, command_id) {
        BTreeSet::from([command_id.to_owned()])
    } else {
        BTreeSet::new()
    }
}

/// The schedule object `schedule.show` carries.
pub fn schedule_object(row: &ScheduleRow, standing: &Standing) -> Schedule {
    Schedule {
        overcoil_schedule: SCHEDULE_VERSION,
        schedule_id: row.schedule_id.clone(),
        command_id: row.command_id.clone(),
        revision: row.revision,
        state: standing.state,
        cause: standing.cause.clone(),
        generation: standing.generation,
        timing: row.definition.timing.clone(),
        inputs: row.definition.inputs.clone(),
        missed: row.definition.missed.clone().unwrap_or(Missed::Skip),
        overlap: row.definition.overlap_in_force(),
    }
}

/// An occurrence record as the protocol shows it, or none for one still queued, which has no
/// outcome until its run reaches the boundary.
pub fn occurrence_of(record: &OccurrenceRecord) -> Option<Occurrence> {
    let outcome = match record.outcome.as_str() {
        "dispatched" => OccurrenceOutcome::Dispatched,
        "blocked" => OccurrenceOutcome::Blocked,
        "skipped" => OccurrenceOutcome::Skipped,
        _ => return None,
    };
    Some(Occurrence {
        schedule_id: record.schedule_id.clone(),
        revision: record.revision,
        due_at: to_time(record.due_at),
        through_at: record.through_at.map(to_time),
        count: record.count,
        outcome,
        reason: record.reason.clone(),
        cause: record.cause.clone(),
        run_id: record.run_id.clone(),
    })
}

/// What a person decides about a schedule: the approval endpoint's wire form.
pub use overcoil_protocol::decisions::ScheduleDecision as Decision;

/// The record a decision appends.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Record {
    /// A `schedule_enablement` with `enabled` and the generation it names, none for a command
    /// that runs without approval.
    Enablement {
        enabled: bool,
        generation: Option<u64>,
    },
}

impl Record {
    /// The payload kind the registry names.
    pub fn kind(self) -> &'static str {
        match self {
            Self::Enablement { .. } => "schedule_enablement",
        }
    }

    /// Whether the record sets `enabled` to true.
    pub fn enabled(self) -> bool {
        match self {
            Self::Enablement { enabled, .. } => enabled,
        }
    }
}

/// An accepted decision: what it appends, and the schedule's standing and revision afterwards,
/// none of them for a removed schedule.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Decided {
    pub record: Option<Record>,
    pub standing: Option<Standing>,
    pub revision: Option<u64>,
}

/// Why a decision was refused: `schedule_refused` with a reason of
/// `spec/scheduling/errors.json`, or `invalid_params` for a timing a proposal could not carry or a
/// kind of decision a schedule of a file isn't decided by.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Refusal {
    Schedule(&'static str),
    Params(TimingError),
    /// A kind of decision a schedule in its command's file isn't decided by: enabling,
    /// reconnecting, editing and removing are the version's approval, so only pausing and
    /// resuming remain (`spec/policy/decisions.md`, `decision.schedule`).
    Retired,
}

/// The kinds of decision a schedule is decided by, as [`Decision`] tags them.
const DECIDED_KINDS: [&str; 2] = ["pause", "resume"];

/// Refuses a decision of any kind but a pause or a resume before anything else of it is read,
/// at the kind (`spec/policy/decisions.md`, `decision.schedule`). `at` is the decision's pointer;
/// a decision with no kind is left for its parameters to refuse.
pub fn decided_kind(decision: Option<&Value>, at: &str) -> Result<(), Box<ProtocolError>> {
    match decision.and_then(|decision| decision.get("kind")) {
        Some(Value::String(kind)) if DECIDED_KINDS.contains(&kind.as_str()) => Ok(()),
        None => Ok(()),
        Some(_) => {
            let mut error = Refusal::Retired.error();
            error.field = Some(format!("{at}/kind"));
            Err(error)
        }
    }
}

impl Refusal {
    /// The error object the approval endpoint answers for a refusal of one schedule: the
    /// entry's place in its command's file, 1 for the first, and for a flow's reasons the first
    /// step its unattended verdict names for that reason with what it names it for
    /// (`spec/scheduling/errors.json`), so the decision window can say which entry and which
    /// step. Any other refusal is [`Refusal::error`]'s.
    pub fn error_of(
        &self,
        entry: Option<u64>,
        unattended: Option<&crate::unattended::Unattended>,
    ) -> Box<ProtocolError> {
        let mut error = self.error();
        let Self::Schedule(reason) = self else {
            return error;
        };
        if let Some(entry) = entry {
            error.details.insert("entry".to_owned(), json!(entry));
        }
        let waits = |kind: &UnattendedReasonKind| *kind == UnattendedReasonKind::WaitingStep;
        let named = unattended.and_then(|unattended| {
            unattended
                .verdict
                .reasons
                .iter()
                .find(|named| match *reason {
                    "flow_waits_for_person" => waits(&named.reason),
                    "flow_not_unattended" => !waits(&named.reason),
                    _ => false,
                })
        });
        if let Some(named) = named {
            error.details.insert("step".to_owned(), json!(named.step));
            error
                .details
                .insert("step_reason".to_owned(), json!(named.reason.as_str()));
        }
        error
    }

    /// The error object the approval endpoint answers.
    pub fn error(&self) -> Box<ProtocolError> {
        match self {
            Self::Schedule(reason) => error::error(
                "schedule_refused",
                "The schedule decision doesn\u{2019}t satisfy the rules for this schedule.",
                None,
                json!({"reason": reason}),
            ),
            Self::Params(refusal) => error::error(
                "invalid_params",
                refusal.message.clone(),
                Some(&format!("/params/decision{}", refusal.field)),
                json!({}),
            ),
            Self::Retired => error::error(
                "invalid_params",
                "A schedule is paused or resumed here; its command\u{2019}s file says what is scheduled, and approving the file turns it on.",
                Some("/params/decision/kind"),
                json!({}),
            ),
        }
    }
}

/// What a decision about a schedule reads of its command: the generation of its approval in
/// force, none when it was never approved or a revocation withdrew the current generation;
/// whether the run policy in force for it is `allow_scoped`; whether the command that generation
/// admits declares `lifetime: service`; and, for a flow, its unattended verdict now. For a command
/// whose present version runs without approval, and that no approval covers, no generation is in
/// force and the rest is read from that version.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CommandFacts {
    pub current_generation: Option<u64>,
    /// Whether the present version runs without approval, so a decision names no generation.
    pub without_approval: bool,
    /// The run policy in force is `allow_scoped`, which a version without approval has by its
    /// run setting `automatic`.
    pub allow_scoped: bool,
    pub service: bool,
    pub flow: Option<FlowFacts>,
    /// Whether the command's present file is the version its approval in force admits, so a
    /// schedule its file holds can be resumed.
    pub file_admitted: bool,
}

/// What enabling a flow's schedule reads of its unattended verdict, computed when the decision is
/// made (`spec/scheduling/schedules.md`, flows): whether the flow has a step with `person: wait`,
/// and whether the verdict holds.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct FlowFacts {
    pub waits: bool,
    pub eligible: bool,
}

impl FlowFacts {
    /// What a flow's reading gives the decision.
    pub fn of(unattended: &crate::unattended::Unattended) -> Self {
        Self {
            waits: unattended.waits(),
            eligible: unattended.verdict.eligible,
        }
    }
}

/// The first requirement other than the schedule's state that refuses an enabling decision naming
/// `generation`, none for a version that runs without approval, in the order
/// `spec/scheduling/schedules.md` lists them, or none when nothing refuses it. `covers` says
/// whether the schedule's saved inputs may run with nobody there ([`inputs_covered`]). `schedule.show` forecasts with
/// it and every enabling decision checks it again; it decides nothing by itself.
pub fn enabling_refusal(
    command: &CommandFacts,
    generation: Option<u64>,
    covers: impl FnOnce() -> bool,
) -> Option<EnableRefusal> {
    before_state(command, generation, covers).or_else(|| flow_refusal(command))
}

/// The requirements a decision checks before the schedule's state: the generation, the service,
/// the run policy and the scope, in that order.
fn before_state(
    command: &CommandFacts,
    generation: Option<u64>,
    covers: impl FnOnce() -> bool,
) -> Option<EnableRefusal> {
    if command.current_generation != generation
        || (generation.is_none() && !command.without_approval)
    {
        Some(EnableRefusal::GenerationNotCurrent)
    } else if command.service {
        Some(EnableRefusal::ServiceOnly)
    } else if !command.allow_scoped {
        Some(EnableRefusal::PolicyNotAllowScoped)
    } else if !covers() {
        Some(EnableRefusal::ScopeDoesNotCover)
    } else {
        None
    }
}

/// The two requirements only a flow has, checked once every other holds: a waiting step first,
/// since only a new revision of the flow changes it, then the rest of the verdict.
fn flow_refusal(command: &CommandFacts) -> Option<EnableRefusal> {
    match command.flow {
        Some(flow) if flow.waits => Some(EnableRefusal::FlowWaitsForPerson),
        Some(flow) if !flow.eligible => Some(EnableRefusal::FlowNotUnattended),
        _ => None,
    }
}

/// The rules of `spec/scheduling/schedules.md` for one decision, over the schedule as it stands
/// and its command. `covers` says whether the scope in force covers a set of saved inputs,
/// bound as a prepared invocation would bind them. Nothing is written here.
pub fn decide(
    standing: &Standing,
    revision: u64,
    inputs: &SavedInputs,
    command: &CommandFacts,
    decision: &Decision,
    covers: &dyn Fn(&SavedInputs) -> bool,
) -> Result<Decided, Refusal> {
    let enabling = |generation: Option<u64>, from: &[ScheduleState]| -> Result<Decided, Refusal> {
        if let Some(refusal) = before_state(command, generation, || covers(inputs)) {
            return Err(Refusal::Schedule(refusal.as_str()));
        }
        if !from.contains(&standing.state) {
            return Err(Refusal::Schedule("state_mismatch"));
        }
        if let Some(refusal) = flow_refusal(command) {
            return Err(Refusal::Schedule(refusal.as_str()));
        }
        Ok(Decided {
            record: Some(Record::Enablement {
                enabled: true,
                generation,
            }),
            standing: Some(Standing {
                state: ScheduleState::Enabled,
                cause: None,
                generation,
            }),
            revision: Some(revision),
        })
    };
    match decision {
        Decision::Pause { .. } => {
            if standing.state != ScheduleState::Enabled {
                return Err(Refusal::Schedule("state_mismatch"));
            }
            Ok(Decided {
                record: Some(Record::Enablement {
                    enabled: false,
                    generation: standing.generation,
                }),
                standing: Some(Standing {
                    state: ScheduleState::Paused,
                    cause: Some("person".to_owned()),
                    generation: standing.generation,
                }),
                revision: Some(revision),
            })
        }
        Decision::Resume { generation } => {
            // The requirements before the state come first, as for an approval, so a service's
            // schedule is refused as a service whatever its state.
            if let Some(refusal) = before_state(command, *generation, || covers(inputs)) {
                return Err(Refusal::Schedule(refusal.as_str()));
            }
            if standing.state != ScheduleState::Paused {
                return Err(Refusal::Schedule("state_mismatch"));
            }
            // A schedule is resumed only against the version its approval admits, or one that
            // runs without: what any other file says runs nothing until it is approved.
            if !command.file_admitted {
                return Err(Refusal::Schedule("file_changed"));
            }
            let still_holds =
                standing.cause.as_deref() != Some("person") && standing.generation == *generation;
            if still_holds {
                // The runtime paused it and its enablement still holds: nothing to append.
                return Ok(Decided {
                    record: None,
                    standing: Some(Standing {
                        state: ScheduleState::Enabled,
                        cause: None,
                        generation: standing.generation,
                    }),
                    revision: Some(revision),
                });
            }
            enabling(*generation, &[ScheduleState::Paused])
        }
    }
}

/// Whether the record an accepted decision appends needs a presence assertion
/// (`spec/policy/records.json`): none does, since a pause only narrows what runs and a resume
/// restores only what the version's approval approved (`spec/policy/presence.md`).
pub fn requires_presence(record: Option<Record>) -> bool {
    record.is_some_and(|record| {
        presence::requires_presence(PayloadKind::ScheduleEnablement, record.enabled())
    })
}

/// A schedule's saved inputs bound against its command's declarations.
#[derive(Debug, Clone, PartialEq)]
pub(crate) enum Saved {
    /// A command that runs a process, version 1 or a version 2 work command: its run's
    /// preparation, as a request's.
    Command(Bound),
    /// A flow: its own inputs, as a flow's request binds and holds them.
    Flow(BoundVersion2),
}

impl Saved {
    /// The bound inputs as a scope and a prepared invocation hold them.
    pub(crate) fn as_bound(&self) -> Bound {
        match self {
            Self::Command(bound) => bound.clone(),
            Self::Flow(bound) => crate::flows::inputs::as_bound(bound),
        }
    }
}

/// The present catalogue entry that holds a schedule's command: a flow before any other file,
/// since a flow's run is what its schedule requests, then the first present one.
pub(crate) fn present_entry<'a>(catalogue: &'a Catalogue, command_id: &str) -> Option<&'a Entry> {
    let entries = catalogue.by_id(command_id);
    let present = || entries.iter().copied().filter(|entry| entry.is_present());
    present()
        .find(|entry| entry.flow().is_some())
        .or_else(|| present().next())
}

/// Whether the command's file is gone: every entry the catalogue remembers of it is `missing`,
/// which a scan says only of a folder it read. A file in a folder that can't be read is not gone,
/// nor is a command the catalogue doesn't know.
pub(crate) fn file_gone(catalogue: &Catalogue, command_id: &str) -> bool {
    let entries = catalogue.by_id(command_id);
    !entries.is_empty()
        && entries
            .iter()
            .all(|entry| entry.state == overcoil_protocol::ops::CatalogueState::Missing)
}

/// The entries of the `schedule` member of a catalogue entry's file, in written order, none when
/// it has none or isn't valid.
pub(crate) fn file_entries(entry: &Entry) -> Vec<ScheduleEntry> {
    entry
        .command
        .as_ref()
        .and_then(|command| command.frontmatter.schedule.clone())
        .or_else(|| {
            entry
                .version_2
                .as_ref()
                .and_then(|command| command.frontmatter.schedule.clone())
        })
        .unwrap_or_default()
}

/// The definition a schedule of the file holds for an entry: its timing, saved inputs and
/// missed-run policy, and its overlap choice when it writes one.
pub(crate) fn definition_of(entry: &ScheduleEntry) -> Proposal {
    Proposal {
        overcoil_schedule: SCHEDULE_VERSION,
        timing: entry.timing.clone(),
        inputs: entry.inputs_in_force(),
        missed: Some(entry.missed_in_force()),
        overlap: entry.overlap,
    }
}

/// Whether two definitions schedule the same thing: every member in force alike.
pub(crate) fn same_definition(a: &Proposal, b: &Proposal) -> bool {
    a.timing == b.timing
        && a.inputs == b.inputs
        && a.missed.clone().unwrap_or(Missed::Skip) == b.missed.clone().unwrap_or(Missed::Skip)
        && a.overlap_in_force() == b.overlap_in_force()
}

/// What approving a version does to its command's schedules (`spec/scheduling/schedules.md`,
/// schedules in the command file), judged as if `admission` were already appended after
/// `records`: every entry of the version's file must meet the enabling requirements against it,
/// in written order, or the approval is refused; then each entry at a position no schedule holds
/// creates one, each that differs from the schedule at its position revises it, and each
/// schedule past the file's last entry is removed. A schedule enabled apart from the file is
/// left as it is. `at` is the decision's pointer. Nothing is written here.
#[expect(
    clippy::too_many_arguments,
    reason = "the approval's facts: the runtime, the catalogue, the store, the chain, the admission, the file and the instant"
)]
pub(crate) fn approved_schedules(
    at: &str,
    shared: &Shared,
    catalogue: &Catalogue,
    store: &overcoil_store::open::Store,
    records: &[ChainRecord],
    admission: &Admission,
    entry: &Entry,
    profiles: &[ProfileRow],
    now: i64,
) -> Result<Vec<ScheduleWrite>, Box<ProtocolError>> {
    let entries = file_entries(entry);
    let mut extended = records.to_vec();
    extended.push(ChainRecord {
        chain_id: records.last().map_or(0, |record| record.chain_id),
        seq: records.last().map_or(1, |record| record.seq + 1),
        recorded_at: to_time(now),
        payload: Payload::Admission(admission.clone()),
    });
    if !entries.is_empty() {
        let chain = ChainView::new(&extended);
        let read = crate::unapproved::Read::of(shared, store, &extended)
            .map_err(|e| internal(e.to_string()))?;
        let (facts, unattended) = judged_facts(
            shared,
            catalogue,
            &extended,
            profiles,
            &admission.command_id,
            None,
            None,
            read.as_ref().map(crate::unapproved::Read::view),
        );
        for (index, scheduled) in entries.iter().enumerate() {
            let definition = definition_of(scheduled);
            occurrences::check_parts(
                &definition.timing,
                &definition.inputs,
                &scheduled.missed_in_force(),
            )
            .map_err(|refusal| {
                error::error(
                    "invalid_params",
                    format!(
                        "Schedule {} of the file can\u{2019}t run: {}",
                        index + 1,
                        refusal.message
                    ),
                    Some(at),
                    json!({}),
                )
            })?;
            let covers = || {
                scope_covers(
                    shared,
                    &chain,
                    Some(entry),
                    &admission.command_id,
                    &definition.inputs,
                )
            };
            if let Some(refusal) = enabling_refusal(&facts, Some(admission.generation), covers) {
                return Err(Refusal::Schedule(refusal.as_str())
                    .error_of(Some(index as u64 + 1), unattended.as_ref()));
            }
        }
    }
    let mut held: Vec<ScheduleRow> = store
        .schedules()
        .map_err(|error| internal(error.to_string()))?
        .into_iter()
        .filter(|row| {
            row.command_id == admission.command_id
                && row.position.is_some()
                && row.state != row_state::REMOVED
        })
        .collect();
    held.sort_by_key(|row| row.position);
    let mut writes = Vec::new();
    for (index, scheduled) in entries.iter().enumerate() {
        let definition = definition_of(scheduled);
        let position = u64::try_from(index).unwrap_or(u64::MAX);
        match held.iter().find(|row| row.position == Some(position)) {
            Some(row) if same_definition(&row.definition, &definition) => {}
            Some(row) => writes.push(ScheduleWrite {
                schedule_id: row.schedule_id.clone(),
                expect_state: row.state.clone(),
                expect_revision: row.revision,
                change: ScheduleChange::Edit {
                    definition,
                    group: crate::scheduler::paused_group(row, now),
                    eligible_digest: None,
                },
                at: now,
            }),
            None => writes.push(ScheduleWrite {
                schedule_id: ops::new_id(shared, "sch_")?,
                expect_state: row_state::ENABLED.to_owned(),
                expect_revision: 1,
                change: ScheduleChange::Create {
                    command_id: admission.command_id.clone(),
                    position,
                    definition,
                    eligible_digest: None,
                },
                at: now,
            }),
        }
    }
    for row in held.iter().filter(|row| {
        row.position
            .is_some_and(|position| position >= entries.len() as u64)
    }) {
        writes.push(ScheduleWrite {
            schedule_id: row.schedule_id.clone(),
            expect_state: row.state.clone(),
            expect_revision: row.revision,
            change: ScheduleChange::Remove {
                group: crate::scheduler::paused_group(row, now),
            },
            at: now,
        });
    }
    Ok(writes)
}

/// The executable digest of the command's present file, none when it has no valid one: what a
/// schedule of its file is judged against (`file_changed`).
pub(crate) fn present_digest<'a>(catalogue: &'a Catalogue, command_id: &str) -> Option<&'a str> {
    present_entry(catalogue, command_id).and_then(|entry| entry.executable_digest.as_deref())
}

/// The generation a schedule whose chain a recovery replaced still shows, as [`standing`] takes
/// it: its command's latest admission for a schedule of the file, else its own latest
/// enablement's.
pub(crate) fn last_generation(
    store: &overcoil_store::open::Store,
    row: &ScheduleRow,
) -> Result<Option<u64>, overcoil_store::chain::StoreError> {
    if row.position.is_some() {
        store.last_admission_generation(&row.command_id)
    } else {
        store.last_enablement_generation(&row.schedule_id)
    }
}

/// Whether a file declares `lifetime: service`, so it runs only as a service of a flow's scope.
pub(crate) fn is_service(entry: &Entry) -> bool {
    entry
        .version_2
        .as_deref()
        .is_some_and(|command| command.kind == Kind::Service)
}

/// Binds a schedule's saved inputs against the command's declarations as a request binds them,
/// defaults included: a version 1 command's as version 1 binds them, a version 2 file's as
/// version 2 binds them, a `json` one as its value; and for a command that runs a process, checks
/// path inputs against the working directory and a version 2 work command's `within`, among the
/// locations `protection` holds in force. The refusal is the input code the claim blocks the
/// occurrence with.
pub(crate) fn bind_saved(
    shared: &Shared,
    entry: &Entry,
    inputs: &SavedInputs,
    protection: &overcoil_engine::locations::Protection,
) -> Result<Saved, Box<ProtocolError>> {
    if let Some(command) = entry.version_2.as_deref() {
        let declarations = command.frontmatter.params.clone().unwrap_or_default();
        let supplied: BTreeMap<String, Value> = inputs
            .iter()
            .map(|(name, value)| (name.clone(), value.to_json()))
            .collect();
        let bound = bind::bind_version_2(&declarations, &supplied).map_err(bind_error)?;
        if command.kind == Kind::Flow {
            return Ok(Saved::Flow(bound));
        }
        let bound = crate::flows::inputs::as_bound(&bound);
        ops::check_paths(shared, entry, &bound, protection)?;
        return Ok(Saved::Command(bound));
    }
    let declarations = entry
        .command
        .as_ref()
        .and_then(|command| command.frontmatter.params.clone())
        .unwrap_or_default();
    let supplied: BTreeMap<String, InputValue> = inputs
        .iter()
        .map(|(name, value)| {
            let value = match value {
                SavedValue::Text(text) => InputValue::Text(text.clone()),
                SavedValue::Integer(n) => InputValue::Integer(*n),
                SavedValue::Boolean(b) => InputValue::Boolean(*b),
                SavedValue::Json(value) => InputValue::Json(value.clone()),
            };
            (name.clone(), value)
        })
        .collect();
    let bound = bind::bind(&declarations, &supplied).map_err(bind_error)?;
    // Checked as a request checks them: nothing inside a protected location is read without
    // the grant, and the run's own boundary refuses it for the location.
    ops::check_paths(shared, entry, &bound, protection)?;
    Ok(Saved::Command(bound))
}

/// What `schedule.list` and `schedule.show` read, in one hold on the store.
struct Read {
    rows: Vec<ScheduleRow>,
    records: Vec<overcoil_store::chain::ChainRecord>,
    last_generations: BTreeMap<String, u64>,
    occurrences: BTreeMap<String, Vec<OccurrenceRecord>>,
    /// The flows back to review because a pin their approval records no longer holds.
    pins_changed: BTreeSet<String>,
    /// The schedules that run without approval.
    without_approval: BTreeSet<String>,
}

async fn read(shared: &Arc<Shared>, limit: usize) -> Result<Read, Box<ProtocolError>> {
    let held = Arc::clone(shared);
    shared
        .with_store(move |store| {
            let rows = store.schedules()?;
            let records = store.records()?;
            let mut last_generations = BTreeMap::new();
            let mut occurrences = BTreeMap::new();
            for row in rows.iter().filter(|row| row.state != row_state::REMOVED) {
                if let Some(generation) = last_generation(store, row)? {
                    last_generations.insert(row.schedule_id.clone(), generation);
                }
                occurrences.insert(
                    row.schedule_id.clone(),
                    store.schedule_occurrences(&row.schedule_id, limit)?,
                );
            }
            let profiles = store.profiles()?;
            let without_approval = crate::unapproved_schedules::enabled(&held, store, &rows)?;
            let conditions = crate::unapproved::Read::of(&held, store, &records)?;
            let pins_changed = ops::pins_changed(
                &held,
                &records,
                &profiles,
                conditions.as_ref().map(crate::unapproved::Read::view),
            );
            Ok::<_, overcoil_store::chain::StoreError>(Read {
                without_approval,
                rows,
                records,
                last_generations,
                occurrences,
                pins_changed,
            })
        })
        .await
        .map_err(internal)?
        .map_err(|e| internal(e.to_string()))
}

fn core(
    read: &Read,
    chain: &ChainView<'_>,
    row: &ScheduleRow,
    standing: &Standing,
    now: i64,
) -> ScheduleCore {
    let evaluated = matches!(
        standing.state,
        ScheduleState::Enabled | ScheduleState::NeedsReview
    );
    // The next due instant past the cursor and now: the one the scheduler waits for when it
    // evaluates the schedule, and the first one enabling or resuming it now would make due,
    // since that moves the cursor to now (`spec/scheduling/schedules.md`).
    let next_due = || {
        Recurrence::new(&row.definition.timing)
            .ok()
            .and_then(|recurrence| recurrence.next_after(row.cursor_due_at.max(now)))
            .map(to_time)
    };
    let next_due_at = evaluated.then(next_due).flatten();
    let due_if_enabled_at = (standing.state == ScheduleState::Paused)
        .then(next_due)
        .flatten();
    ScheduleCore {
        schedule_id: row.schedule_id.clone(),
        command_id: row.command_id.clone(),
        revision: row.revision,
        state: standing.state,
        enabled: standing.state == ScheduleState::Enabled,
        next_due_at,
        last_occurrence: read
            .occurrences
            .get(&row.schedule_id)
            .and_then(|records| records.iter().find_map(occurrence_of)),
        proposed_by: row.proposed_by.clone(),
        proposed_at: to_time(row.created_at),
        enablement_recorded_at: enablement_recorded_at(chain, row),
        due_if_enabled_at,
    }
}

/// When the chain recorded the schedule's turning on or its latest pause or resumption: for a
/// schedule of its file, the later of the approval in force, which is its enablement, and its
/// own latest record; for one enabled apart from its file, that record alone.
fn enablement_recorded_at(chain: &ChainView<'_>, row: &ScheduleRow) -> Option<String> {
    let own = chain.schedule_enablement(&row.schedule_id);
    let approval = row
        .position
        .and_then(|_| chain.admission_in_force(&row.command_id));
    match (own, approval) {
        (Some(own), Some(approval)) if approval.seq > own.seq => Some(approval.recorded_at),
        (Some(own), _) => Some(own.recorded_at),
        (None, Some(approval)) => Some(approval.recorded_at),
        (None, None) => None,
    }
}

pub async fn schedule_list(
    shared: &Arc<Shared>,
    caller: &Caller,
    params: &Map<String, Value>,
) -> Answer {
    answer(list_inner(shared, caller, params).await)
}

/// Every listed schedule's core as `schedule.list` reports it, ordered by command and then
/// schedule; the `schedules` topic compares one reading with the next.
pub(crate) async fn cores(shared: &Arc<Shared>) -> Result<Vec<ScheduleCore>, Box<ProtocolError>> {
    let read = read(shared, 1).await?;
    let chain = ChainView::new(&read.records);
    let now = shared.now_ms();
    let catalogue = shared.catalogue();
    let mut items: Vec<ScheduleCore> = read
        .rows
        .iter()
        .filter(|row| !file_gone(&catalogue, &row.command_id))
        .filter_map(|row| {
            let standing = standing(
                row,
                &chain,
                read.last_generations.get(&row.schedule_id).copied(),
                present_digest(&catalogue, &row.command_id),
                &read.pins_changed,
                read.without_approval.contains(&row.schedule_id),
            )?;
            Some(core(&read, &chain, row, &standing, now))
        })
        .collect();
    items.sort_by(|a, b| {
        (a.command_id.as_str(), a.schedule_id.as_str())
            .cmp(&(b.command_id.as_str(), b.schedule_id.as_str()))
    });
    Ok(items)
}

async fn list_inner(
    shared: &Arc<Shared>,
    caller: &Caller,
    params: &Map<String, Value>,
) -> Result<Map<String, Value>, Box<ProtocolError>> {
    let params: ScheduleListParams = parse_params(params)?;
    let without_page = ScheduleListParams {
        command: params.command.clone(),
        page: None,
    };
    let paging = Paging::read(caller, "schedule.list", &without_page, params.page.as_ref())?;
    let command_id = match params.command.clone().flatten() {
        Some(reference) => {
            let catalogue = shared.catalogue();
            let (entry, _) = ops::resolve_identified(caller, &catalogue, &reference)?;
            entry.id.clone()
        }
        None => None,
    };
    // A button client lists only the schedules of the commands it sees
    // (`spec/protocol/principals.md`, capabilities).
    let catalogue = shared.catalogue();
    let seen = |id: &str| {
        !caller.is_on_button()
            || catalogue
                .by_id(id)
                .into_iter()
                .any(|entry| caller.sees(entry))
    };
    let items: Vec<ScheduleCore> = cores(shared)
        .await?
        .into_iter()
        .filter(|core| command_id.as_ref().is_none_or(|id| *id == core.command_id))
        .filter(|core| seen(&core.command_id))
        .collect();
    to_map(&paging.take(items))
}

pub async fn schedule_show(
    shared: &Arc<Shared>,
    caller: &Caller,
    params: &Map<String, Value>,
) -> Answer {
    answer(show_inner(shared, caller, params).await)
}

async fn show_inner(
    shared: &Arc<Shared>,
    caller: &Caller,
    params: &Map<String, Value>,
) -> Result<Map<String, Value>, Box<ProtocolError>> {
    let params: ScheduleShowParams = parse_params(params)?;
    let not_found = || {
        error::error(
            "not_found",
            "No schedule has that ID.",
            Some("/params/schedule_id"),
            json!({"resource": "schedule"}),
        )
    };
    let read = read(shared, RECENT_OCCURRENCES + 1).await?;
    let chain = ChainView::new(&read.records);
    let row = read
        .rows
        .iter()
        .find(|row| row.schedule_id == params.schedule_id)
        .ok_or_else(not_found)?;
    // A schedule of a command a button client doesn't see doesn't exist to it.
    if caller.is_on_button()
        && !shared
            .catalogue()
            .by_id(&row.command_id)
            .into_iter()
            .any(|entry| caller.sees(entry))
    {
        return Err(not_found());
    }
    let catalogue = shared.catalogue();
    if file_gone(&catalogue, &row.command_id) {
        return Err(not_found());
    }
    let standing = standing(
        row,
        &chain,
        read.last_generations.get(&row.schedule_id).copied(),
        present_digest(&catalogue, &row.command_id),
        &read.pins_changed,
        read.without_approval.contains(&row.schedule_id),
    )
    .ok_or_else(not_found)?;
    let recent_occurrences: Vec<Occurrence> = read
        .occurrences
        .get(&row.schedule_id)
        .map(|records| records.iter().filter_map(occurrence_of).collect())
        .unwrap_or_default();
    let entry = present_entry(&catalogue, &row.command_id);
    let id = row.command_id.clone();
    let records = read.records.clone();
    let held = Arc::clone(shared);
    let (profiles, admitted, conditions) = shared
        .with_store(move |store| {
            Ok::<_, overcoil_store::chain::StoreError>((
                store.profiles()?,
                admitted_source(store, &ChainView::new(&records), &id)?,
                crate::unapproved_schedules::Facts::of(&held, store)?,
            ))
        })
        .await
        .map_err(internal)?
        .map_err(|e| internal(e.to_string()))?;
    let (command, unattended) = judged_facts(
        shared,
        &catalogue,
        &read.records,
        &profiles,
        &row.command_id,
        admitted.as_deref(),
        conditions.as_ref(),
        conditions
            .as_ref()
            .map(crate::unapproved_schedules::Facts::view),
    );
    // Forecast against the approval in force, or none, as the enabling decision the app would
    // send names it; the decision checks every requirement again.
    let enable_refusal = enabling_refusal(&command, command.current_generation, || {
        inputs_covered(
            shared,
            &chain,
            entry,
            &row.command_id,
            &row.definition.inputs,
            conditions.as_ref().filter(|_| command.without_approval),
        )
    });
    to_map(&ScheduleShowResult {
        core: core(&read, &chain, row, &standing, shared.now_ms()),
        schedule: schedule_object(row, &standing),
        recent_occurrences: recent_occurrences
            .into_iter()
            .take(RECENT_OCCURRENCES)
            .collect(),
        admission_generation: command.current_generation,
        enable_refusal,
        step_forecasts: unattended.map(|unattended| unattended.forecasts()),
    })
}

/// The source of the revision the command's approval in force admits, from the store, when its
/// present file isn't that revision, as `judged_facts` reads it.
pub(crate) fn admitted_source(
    store: &overcoil_store::open::Store,
    chain: &ChainView<'_>,
    command_id: &str,
) -> Result<Option<Vec<u8>>, overcoil_store::chain::StoreError> {
    let Some(admission) = chain.admission_in_force(command_id) else {
        return Ok(None);
    };
    Ok(store
        .revision_source(command_id, &admission.payload.full_file_revision)?
        .flatten())
}

/// [`command_facts`] with what the command its approval in force admits says, from one catalogue
/// snapshot: its present file when that file has the admitted executable digest, else `admitted`,
/// the admitted revision's source; or, with no approval in force, its present file. From that
/// command it reads whether it declares `lifetime: service`, and, when the admission is a flow's,
/// the flow's unattended verdict now, judged against `records`, which the flow's reading comes
/// back with. An admitted flow whose revision can't be read has no verdict that holds, so it
/// counts as one that fails, with no reading. A present version that `conditions` lets run without
/// approval, with no approval in force that covers it, is read instead, and names no generation.
/// `without_approval` says which changed children of the flow need no approval.
#[expect(
    clippy::too_many_arguments,
    reason = "the facts one hold on the store reads, and which command they are read for"
)]
pub(crate) fn judged_facts(
    shared: &Shared,
    catalogue: &Catalogue,
    records: &[ChainRecord],
    profiles: &[ProfileRow],
    command_id: &str,
    admitted: Option<&[u8]>,
    conditions: Option<&crate::unapproved_schedules::Facts>,
    without_approval: Option<WithoutApproval<'_>>,
) -> (CommandFacts, Option<crate::unattended::Unattended>) {
    if let Some(found) =
        conditions.and_then(|conditions| conditions.independent(shared, catalogue, command_id))
    {
        let facts = CommandFacts {
            current_generation: None,
            without_approval: true,
            allow_scoped: found.automatic,
            service: found.service,
            flow: found.unattended.as_ref().map(FlowFacts::of),
            file_admitted: true,
        };
        return (facts, found.unattended);
    }
    let chain = ChainView::new(records);
    let mut facts = command_facts(&chain, command_id);
    let entry = present_entry(catalogue, command_id);
    let admission = chain.admission_in_force(command_id);
    let parsed;
    let command: Option<&overcoil_format::v2::Command> = match (&admission, entry) {
        (Some(admission), Some(entry))
            if entry.executable_digest.as_deref() == Some(&admission.payload.executable_digest) =>
        {
            entry.version_2.as_deref()
        }
        (Some(_), _) => {
            parsed = admitted.and_then(|bytes| match parse_document(bytes).document {
                Some(Document::V2(command)) => Some(command),
                _ => None,
            });
            parsed.as_deref()
        }
        (None, entry) => entry.and_then(|entry| entry.version_2.as_deref()),
    };
    facts.service =
        admission.is_some() && command.is_some_and(|command| command.kind == Kind::Service);
    facts.file_admitted = match (&admission, entry) {
        (Some(admission), Some(entry)) => {
            entry.executable_digest.as_deref() == Some(&admission.payload.executable_digest)
        }
        _ => false,
    };
    let is_flow = match &admission {
        Some(admission) => admission.payload.flow.is_some(),
        None => command.is_some_and(|command| command.kind == Kind::Flow),
    };
    let unattended = command
        .filter(|command| is_flow && command.kind == Kind::Flow)
        .map(|flow| {
            crate::unattended::of(
                catalogue,
                records,
                profiles,
                &shared.commitment_key(),
                without_approval,
                flow,
            )
        });
    facts.flow = match &unattended {
        Some(unattended) => Some(FlowFacts::of(unattended)),
        None if is_flow => Some(FlowFacts {
            waits: false,
            eligible: false,
        }),
        None => None,
    };
    (facts, unattended)
}

/// The command's approval in force and the policy in force for it: the latest `run_policy`
/// record inside its generation, else the admission's (`spec/policy/admission.md`). A revoked
/// current generation is no approval, so nothing can be enabled against it
/// (`spec/scheduling/schedules.md`). What its files say is [`judged_facts`]'s.
pub(crate) fn command_facts(chain: &ChainView<'_>, command_id: &str) -> CommandFacts {
    let admission = chain.admission_in_force(command_id);
    let current_generation = admission.as_ref().map(|a| a.payload.generation);
    let policy = admission.map(|admission| {
        chain
            .run_policy(command_id, admission.payload.generation)
            .map_or(admission.payload.policy, |record| record.payload.policy)
    });
    CommandFacts {
        current_generation,
        without_approval: false,
        allow_scoped: policy == Some(Policy::AllowScoped),
        service: false,
        flow: None,
        file_admitted: false,
    }
}

/// Whether the scope in force for the command's current generation covers the saved inputs,
/// bound against the catalogue's entry as a prepared invocation would bind them.
pub(crate) fn scope_covers(
    shared: &Shared,
    chain: &ChainView<'_>,
    entry: Option<&Entry>,
    command_id: &str,
    inputs: &SavedInputs,
) -> bool {
    let (Some(entry), Some(admission)) = (entry, chain.admission(command_id)) else {
        return false;
    };
    let protection = shared.protection(chain.records());
    let Ok(bound) = bind_saved(shared, entry, inputs, &protection).map(|saved| saved.as_bound())
    else {
        return false;
    };
    let key = shared.commitment_key();
    let covered = |scope: &Option<overcoil_store::invocation::Scope>| {
        scope
            .as_ref()
            .is_some_and(|scope| gates::covers(scope, &bound, command_id, &key))
    };
    covered(&admission.payload.scope)
        && chain
            .run_policy(command_id, admission.payload.generation)
            .is_none_or(|record| covered(&record.payload.scope))
}

/// Whether a schedule's saved inputs may run with nobody there: the scope in force covers them,
/// or, with the `conditions` of a version that runs without approval, they bind and stay where
/// its file lets them ([`crate::unapproved_schedules::Facts::inputs_run`]).
pub(crate) fn inputs_covered(
    shared: &Shared,
    chain: &ChainView<'_>,
    entry: Option<&Entry>,
    command_id: &str,
    inputs: &SavedInputs,
    conditions: Option<&crate::unapproved_schedules::Facts>,
) -> bool {
    match (conditions, entry) {
        (Some(conditions), Some(entry)) => conditions.inputs_run(shared, entry, inputs),
        (Some(_), None) => false,
        (None, entry) => scope_covers(shared, chain, entry, command_id, inputs),
    }
}

/// What the scheduler bound for a run it claimed, kept like a request's until its boundary: a
/// command's preparation, or a flow's own inputs, which its run keeps for its life.
pub(crate) fn hold(shared: &Shared, run_id: &str, saved: Saved) {
    match saved {
        Saved::Command(bound) => {
            shared
                .preparations
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .insert(run_id.to_owned(), bound);
        }
        Saved::Flow(bound) => {
            shared
                .flow_inputs
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .insert(run_id.to_owned(), bound);
        }
    }
}

/// Drops what [`hold`] kept for a run that will use none of it.
pub(crate) fn release(shared: &Shared, run_id: &str) {
    shared
        .preparations
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .remove(run_id);
    shared
        .flow_inputs
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .remove(run_id);
}

#[cfg(test)]
mod tests {
    use super::*;
    use overcoil_protocol::scheduling::{Overlap, Timing};

    fn standing(state: ScheduleState, cause: Option<&str>, generation: Option<u64>) -> Standing {
        Standing {
            state,
            cause: cause.map(str::to_owned),
            generation,
        }
    }

    fn command(file_admitted: bool) -> CommandFacts {
        CommandFacts {
            current_generation: Some(2),
            without_approval: false,
            allow_scoped: true,
            service: false,
            flow: None,
            file_admitted,
        }
    }

    /// Enabling, reconnecting, editing and removing a schedule are the version's approval, so a
    /// decision of any kind but a pause or a resume is refused at its kind, before anything
    /// else of it is read.
    #[test]
    fn only_pausing_and_resuming_are_decided() {
        for kind in ["enable", "reconnect", "edit", "remove", "grant", ""] {
            let decision = json!({"kind": kind, "generation": 2});
            let error = decided_kind(Some(&decision), "/params/schedule/decision").unwrap_err();
            assert_eq!(
                (error.code.as_str(), error.field.as_deref()),
                ("invalid_params", Some("/params/schedule/decision/kind")),
                "{kind}"
            );
        }
        let error = decided_kind(Some(&json!({"kind": 1})), "/params/decision").unwrap_err();
        assert_eq!(error.field.as_deref(), Some("/params/decision/kind"));
        // The kinds decided here are the ones the decision's type tags.
        for decision in [
            Decision::Pause {
                running_flows: None,
            },
            Decision::Resume {
                generation: Some(2),
            },
        ] {
            let wire = serde_json::to_value(&decision).unwrap();
            assert!(DECIDED_KINDS.contains(&wire["kind"].as_str().unwrap()));
            assert!(decided_kind(Some(&wire), "/params/decision").is_ok());
        }
        assert!(decided_kind(Some(&json!({})), "/params/decision").is_ok());
        assert!(decided_kind(None, "/params/decision").is_ok());
    }

    /// A paused schedule resumes only against the version its approval admits: a changed file
    /// runs nothing until it is approved.
    #[test]
    fn a_schedule_resumes_only_against_its_approved_file() {
        let resume = Decision::Resume {
            generation: Some(2),
        };
        for cause in ["person", "interrupted_run"] {
            let paused = standing(ScheduleState::Paused, Some(cause), Some(2));
            assert_eq!(
                decide(
                    &paused,
                    1,
                    &SavedInputs::new(),
                    &command(false),
                    &resume,
                    &|_| true,
                ),
                Err(Refusal::Schedule("file_changed")),
                "{cause}"
            );
            let decided = decide(
                &paused,
                1,
                &SavedInputs::new(),
                &command(true),
                &resume,
                &|_| true,
            )
            .unwrap();
            assert_eq!(decided.standing.unwrap().state, ScheduleState::Enabled);
            assert_eq!(
                decided.record.is_some(),
                cause == "person",
                "only a person's pause appends its resumption"
            );
            assert!(!requires_presence(decided.record));
        }
    }

    /// An entry's definition compares by what it schedules: a member written at its default is
    /// the member left out.
    #[test]
    fn an_entry_compares_by_what_it_schedules() {
        let timing = Timing::Daily {
            times: vec!["09:00".to_owned()],
            time_zone: "UTC".to_owned(),
        };
        let written = ScheduleEntry {
            timing: timing.clone(),
            inputs: Some(SavedInputs::new()),
            missed: Some(Missed::Skip),
            overlap: Some(Overlap::Block),
        };
        let bare = ScheduleEntry {
            timing,
            inputs: None,
            missed: None,
            overlap: None,
        };
        assert!(same_definition(
            &definition_of(&written),
            &definition_of(&bare)
        ));
        let quiet = ScheduleEntry {
            overlap: Some(Overlap::SkipQuietly),
            ..bare.clone()
        };
        assert!(!same_definition(
            &definition_of(&quiet),
            &definition_of(&bare)
        ));
    }
}
