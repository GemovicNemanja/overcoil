//! `history.list` (`spec/protocol/operations.md`): the records a principal may read, one entry
//! per record, newest first. Runs, the revisions the principal wrote with their review outcome,
//! its verifications and, with `runs.observe_all`, every run and schedule occurrence.

use std::collections::BTreeSet;
use std::sync::Arc;

use serde_json::{Map, Value, json};

use overcoil_catalogue::Catalogue;
use overcoil_protocol::envelope::ProtocolError;
use overcoil_protocol::ops::{HistoryEntry, HistoryListParams, Listing, ReviewState, SubjectKind};
use overcoil_protocol::time::parse_time;
use overcoil_store::chain::ChainRecord;
use overcoil_store::history::{
    HistoryFilter, HistoryKey, HistoryPage, OccurrenceRow, VerificationRow, WrittenRevision,
    entry_id,
};
use overcoil_store::instant::to_time;
use overcoil_store::policy::Payload;
use overcoil_store::reviews::ReviewNote;
use overcoil_store::runs::RunRow;

use crate::chain::ChainView;
use crate::error;
use crate::observation;
use crate::ops::{
    self, Answer, Caller, KeyedPaging, answer, internal, not_this_listings_cursor, parse_params,
    resolve, review, to_map,
};
use crate::run_facts::{self, Names, Requester};
use crate::server::Shared;

/// An entry with the instant it sorts by.
struct Sorted {
    at: i64,
    entry: HistoryEntry,
}

impl Sorted {
    /// Where the entry sorts, which is where a page that ends with it resumes.
    fn key(&self) -> HistoryKey {
        HistoryKey {
            at: self.at,
            entry_id: self.entry.entry_id.clone(),
        }
    }
}

/// A cursor's place: the instant and the entry ID of the entry the page ended with.
fn place(key: &HistoryKey) -> String {
    format!("{}:{}", key.at, key.entry_id)
}

/// The entry a cursor's place names, or `invalid_cursor` for a place no page wrote.
fn read_place(place: &str) -> Result<HistoryKey, Box<ProtocolError>> {
    let (at, entry_id) = place.split_once(':').ok_or_else(not_this_listings_cursor)?;
    let at = at.parse().map_err(|_| not_this_listings_cursor())?;
    let digits = entry_id
        .strip_prefix("h_")
        .ok_or_else(not_this_listings_cursor)?;
    if digits.len() != 32 || !digits.bytes().all(|b| b.is_ascii_hexdigit()) {
        return Err(not_this_listings_cursor());
    }
    Ok(HistoryKey {
        at,
        entry_id: entry_id.to_owned(),
    })
}

/// The command's name as the catalogue knows it, or its ID when the catalogue has none.
pub(crate) fn command_name(catalogue: &Catalogue, command_id: &str) -> String {
    catalogue
        .by_id(command_id)
        .first()
        .and_then(|entry| entry.name.clone())
        .unwrap_or_else(|| command_id.to_owned())
}

/// The code of a stored rejection, or `unknown` when it cannot be read.
fn rejection_code(json: Option<&str>) -> String {
    json.and_then(|json| serde_json::from_str::<ProtocolError>(json).ok())
        .map_or_else(|| "unknown".to_owned(), |error| error.code)
}

/// Only a failed flow with a composed result establishes that a step stopped the flow
/// (`spec/results/flows.md`). A run record alone cannot identify which step failed.
fn failed_flow(name: &str, result_file: Option<&str>) -> String {
    if result_file == Some("composed") {
        format!("Run of {name} failed because a step failed.")
    } else {
        format!("Run of {name} failed.")
    }
}

/// Runs of one command that ended the same way read the same. A process that exited as its
/// file accepts "finished", never "succeeded": the task's outcome is the routine's to report.
pub(crate) fn run_summary(row: &RunRow) -> String {
    let name = &row.name;
    match row.state.as_str() {
        "requested" => format!("Run of {name} was requested."),
        "awaiting_confirmation" => format!("Run of {name} is waiting for confirmation."),
        "queued" => format!("Run of {name} is queued."),
        "starting" => format!("Run of {name} is starting."),
        "running" => format!("Run of {name} is running."),
        "succeeded" => format!("Run of {name} finished."),
        "failed" if row.flow => failed_flow(name, row.result_file.as_deref()),
        "failed" => match (&row.exit_code, &row.signal) {
            (Some(code), _) => format!("Run of {name} failed with exit code {code}."),
            (None, Some(signal)) => format!("Run of {name} failed on signal {signal}."),
            (None, None) => format!("Run of {name} failed before a process started."),
        },
        "rejected" => format!(
            "Run of {name} was rejected: {}.",
            rejection_code(row.rejection_json.as_deref())
        ),
        "cancelled" if row.cancel_before_dispatch == Some(true) => {
            format!("Run of {name} was cancelled before it started.")
        }
        "cancelled" => format!("Run of {name} was cancelled."),
        "timed_out" => format!("Run of {name} timed out."),
        "interrupted_unknown" => format!("Run of {name} was interrupted; its outcome is unknown."),
        other => format!("Run of {name} is {other}."),
    }
}

fn run_entry(row: RunRow, requester: Requester) -> Sorted {
    let summary = run_summary(&row);
    let task_outcome = ops::task_outcome(&row);
    let rejection_code = run_facts::rejection_code(&row);
    Sorted {
        at: row.requested_at,
        entry: HistoryEntry {
            entry_id: entry_id(SubjectKind::Run, &[&row.run_id]),
            kind: SubjectKind::Run,
            at: to_time(row.requested_at),
            command_id: Some(row.command_id),
            run_id: Some(row.run_id),
            verification_id: row.verification_id,
            schedule_id: row.schedule_id,
            principal_id: row.principal_id,
            principal_name: requester.name,
            principal_kind: requester.kind,
            state: row.state,
            summary,
            note: None,
            task_outcome,
            rejection_code,
        },
    }
}

/// Whether an admission in the current chain names this revision of the command.
fn admitted(records: &[ChainRecord], command_id: &str, revision: &str) -> bool {
    records.iter().any(|record| {
        matches!(&record.payload, Payload::Admission(admission)
            if admission.command_id == command_id && admission.full_file_revision == revision)
    })
}

/// What a proposal's state and summary are read from, besides the catalogue.
struct ReviewView<'a> {
    records: &'a [ChainRecord],
    notes: &'a [ReviewNote],
    archived: &'a [String],
    pins_changed: &'a BTreeSet<String>,
    /// Which versions need approval; none when it wasn't read.
    approval: Option<&'a ops::ApprovalFacts>,
}

fn proposal_entry(
    catalogue: &Catalogue,
    view: &ReviewView<'_>,
    revision: WrittenRevision,
    requester: Requester,
) -> Sorted {
    let ReviewView {
        records,
        notes,
        archived,
        pins_changed,
        approval,
    } = *view;
    let chain = ChainView::new(records);
    let note = notes
        .iter()
        .find(|note| {
            note.command_id == revision.command_id
                && note.full_file_revision == revision.full_file_revision
        })
        .map(|note| note.note.clone());
    let current = catalogue
        .by_id(&revision.command_id)
        .first()
        .copied()
        .filter(|entry| {
            entry.full_file_revision.as_deref() == Some(revision.full_file_revision.as_str())
        });
    let state = match current {
        Some(entry) => review(&chain, notes, archived, pins_changed, entry)
            .0
            .unwrap_or(ReviewState::Proposed)
            .as_str(),
        None if admitted(records, &revision.command_id, &revision.full_file_revision) => {
            ReviewState::Approved.as_str()
        }
        None if note.is_some() => ReviewState::Rejected.as_str(),
        None => "superseded",
    };
    let name = command_name(catalogue, &revision.command_id);
    // Such a version waits for no one, so its summary never says a review is due.
    let needs_none = current
        .is_some_and(|entry| approval.and_then(|facts| facts.needs_approval(entry)) == Some(false));
    let summary = match state {
        "proposed" | "needs_review" if needs_none => {
            format!("Proposal {name} needs no approval.")
        }
        "proposed" => format!("Proposal {name} is awaiting review."),
        "approved" => format!("Proposal {name} was approved."),
        "rejected" => format!("Proposal {name} was rejected."),
        "needs_review" => format!("Proposal {name} needs review."),
        "archived" => format!("Proposal {name} was archived."),
        _ => format!("Proposal {name} was replaced by a later revision before review."),
    };
    let identity = [
        revision.command_id.as_str(),
        revision.full_file_revision.as_str(),
    ];
    Sorted {
        at: revision.first_observed_at,
        entry: HistoryEntry {
            entry_id: entry_id(SubjectKind::Proposal, &identity),
            kind: SubjectKind::Proposal,
            at: to_time(revision.first_observed_at),
            command_id: Some(revision.command_id),
            run_id: None,
            verification_id: None,
            schedule_id: None,
            principal_id: Some(revision.written_by),
            principal_name: requester.name,
            principal_kind: requester.kind,
            state: state.to_owned(),
            summary,
            note,
            task_outcome: None,
            rejection_code: None,
        },
    }
}

fn verification_entry(catalogue: &Catalogue, row: VerificationRow, requester: Requester) -> Sorted {
    let name = command_name(catalogue, &row.command_id);
    let summary = match row.state.as_str() {
        "in_progress" => format!("Verification of {name} is in progress."),
        "passed" => format!("Verification of {name} passed."),
        "failed" => format!("Verification of {name} failed."),
        "incomplete" => format!("Verification of {name} is incomplete."),
        "rejected" => format!(
            "Verification of {name} was rejected: {}.",
            rejection_code(row.rejection_json.as_deref())
        ),
        other => format!("Verification of {name} is {other}."),
    };
    Sorted {
        at: row.started_at,
        entry: HistoryEntry {
            entry_id: entry_id(SubjectKind::Verification, &[&row.verification_id]),
            kind: SubjectKind::Verification,
            at: to_time(row.started_at),
            command_id: Some(row.command_id),
            run_id: None,
            verification_id: Some(row.verification_id),
            schedule_id: None,
            principal_id: Some(row.principal_id),
            principal_name: requester.name,
            principal_kind: requester.kind,
            state: row.state,
            summary,
            note: None,
            task_outcome: None,
            rejection_code: None,
        },
    }
}

/// An occurrence's summary: its command, its outcome and, for one blocked or skipped, why.
pub(crate) fn occurrence_summary(
    name: &str,
    outcome: &str,
    reason: Option<&str>,
    count: i64,
) -> String {
    let reason = reason.unwrap_or("unknown");
    match outcome {
        "queued" => format!("A scheduled run of {name} is queued."),
        "dispatched" => format!("A scheduled run of {name} was dispatched."),
        "blocked" => format!("A scheduled run of {name} was blocked: {reason}."),
        "skipped" if count == 1 => format!("A scheduled run of {name} was skipped: {reason}."),
        "skipped" => format!("{count} scheduled runs of {name} were skipped: {reason}."),
        other => format!("A scheduled run of {name} is {other}."),
    }
}

fn occurrence_entry(catalogue: &Catalogue, row: OccurrenceRow) -> Sorted {
    let name = command_name(catalogue, &row.command_id);
    let summary = occurrence_summary(&name, &row.outcome, row.reason.as_deref(), row.count);
    let (revision, due_at) = (row.revision.to_string(), row.due_at.to_string());
    let identity = [row.schedule_id.as_str(), revision.as_str(), due_at.as_str()];
    Sorted {
        at: row.due_at,
        entry: HistoryEntry {
            entry_id: entry_id(SubjectKind::ScheduleOccurrence, &identity),
            kind: SubjectKind::ScheduleOccurrence,
            at: to_time(row.due_at),
            command_id: Some(row.command_id),
            run_id: row.run_id,
            verification_id: None,
            schedule_id: Some(row.schedule_id),
            principal_id: None,
            principal_name: None,
            principal_kind: None,
            state: row.outcome,
            summary,
            note: None,
            task_outcome: None,
            rejection_code: None,
        },
    }
}

fn instant(value: Option<Option<String>>, member: &str) -> Result<Option<i64>, Box<ProtocolError>> {
    match value.flatten() {
        None => Ok(None),
        Some(text) => parse_time(&text).map(Some).ok_or_else(|| {
            error::error(
                "invalid_params",
                format!("{member} is a protocol time."),
                Some(&format!("/params/{member}")),
                json!({}),
            )
        }),
    }
}

pub async fn history_list(
    shared: &Arc<Shared>,
    caller: &Caller,
    params: &Map<String, Value>,
) -> Answer {
    answer(list(shared, caller, params).await)
}

async fn list(
    shared: &Arc<Shared>,
    caller: &Caller,
    params: &Map<String, Value>,
) -> Result<Map<String, Value>, Box<ProtocolError>> {
    let params: HistoryListParams = parse_params(params)?;
    let kinds = params
        .kinds
        .clone()
        .unwrap_or_else(|| SubjectKind::ALL.to_vec());
    let distinct = kinds
        .iter()
        .enumerate()
        .all(|(index, kind)| !kinds[..index].contains(kind));
    if kinds.is_empty() || !distinct {
        return Err(error::error(
            "invalid_params",
            "kinds lists at least one kind, each once.",
            Some("/params/kinds"),
            json!({}),
        ));
    }
    let since = instant(params.since.clone(), "since")?;
    let until = instant(params.until.clone(), "until")?;
    let paging = KeyedPaging::read(
        caller,
        "history.list",
        &HistoryListParams {
            page: None,
            ..params.clone()
        },
        params.page.as_ref(),
    )?;
    let catalogue = shared.catalogue();
    let command_id = match params.command.clone().flatten() {
        None => None,
        Some(reference) => {
            let (entry, _) = resolve(caller, &catalogue, &reference)?;
            // An entry without an ID has no records: nothing was ever run or written under it.
            match &entry.id {
                Some(id) => Some(id.clone()),
                None => {
                    return to_map(&Listing::<HistoryEntry> {
                        items: Vec::new(),
                        next_cursor: None,
                    });
                }
            }
        }
    };
    // A button client lists only the entries of the commands it sees
    // (`spec/protocol/principals.md`, capabilities).
    let visible = caller.is_on_button().then(|| {
        catalogue
            .entries
            .iter()
            .filter(|entry| caller.sees(entry))
            .filter_map(|entry| entry.id.clone())
            .collect()
    });
    let filter = HistoryFilter {
        command_id,
        since,
        until,
        visible,
    };
    // Each kind reads the page's rows and one more, which says whether any remain: the page is
    // the first of their union, since each read lists its rows in the page's order.
    let page = HistoryPage {
        after: paging.after.as_deref().map(read_place).transpose()?,
        limit: paging.limit + 1,
    };
    let own = caller.principal.principal_id.clone();
    let listed = observation::listed(&caller.principal.capabilities);
    let occurrences_listed = observation::lists_occurrences(&caller.principal.capabilities);
    let held = Arc::clone(shared);
    let read = shared
        .with_store(move |store| {
            let of = crate::ops::runs_of(listed, &own);
            let runs = if kinds.contains(&SubjectKind::Run) {
                store.history_runs(of, &filter, &page)?
            } else {
                Vec::new()
            };
            let revisions = if kinds.contains(&SubjectKind::Proposal) {
                store.written_revisions(&own, &filter, &page)?
            } else {
                Vec::new()
            };
            let verifications = if kinds.contains(&SubjectKind::Verification) {
                store.history_verifications(&own, &filter, &page)?
            } else {
                Vec::new()
            };
            let occurrences =
                if occurrences_listed && kinds.contains(&SubjectKind::ScheduleOccurrence) {
                    store.history_occurrences(&filter, &page)?
                } else {
                    Vec::new()
                };
            let (records, notes, archived, profiles, conditions) = if revisions.is_empty() {
                (Vec::new(), Vec::new(), Vec::new(), Vec::new(), None)
            } else {
                let records = store.records()?;
                let conditions = crate::unapproved::Read::of(&held, store, &records)?;
                (
                    records,
                    store.review_notes()?,
                    store.archived_commands()?,
                    store.profiles()?,
                    conditions,
                )
            };
            // Each principal is named once, by the enrollment record that names it.
            let mut names = Names::new(store);
            let runs = runs
                .into_iter()
                .map(|row| {
                    let requester = names.of(row.principal_id.as_deref())?;
                    Ok((row, requester))
                })
                .collect::<Result<Vec<_>, overcoil_store::chain::StoreError>>()?;
            let revisions = revisions
                .into_iter()
                .map(|revision| {
                    let requester = names.of(Some(&revision.written_by))?;
                    Ok((revision, requester))
                })
                .collect::<Result<Vec<_>, overcoil_store::chain::StoreError>>()?;
            let verifications = verifications
                .into_iter()
                .map(|row| {
                    let requester = names.of(Some(&row.principal_id))?;
                    Ok((row, requester))
                })
                .collect::<Result<Vec<_>, overcoil_store::chain::StoreError>>()?;
            Ok::<_, overcoil_store::chain::StoreError>((
                runs,
                revisions,
                verifications,
                occurrences,
                records,
                notes,
                archived,
                profiles,
                conditions,
            ))
        })
        .await
        .map_err(internal)?
        .map_err(|e| internal(e.to_string()))?;
    let (
        runs,
        revisions,
        verifications,
        occurrences,
        records,
        notes,
        archived,
        profiles,
        conditions,
    ) = read;
    let pins_changed = if revisions.is_empty() {
        BTreeSet::new()
    } else {
        crate::ops::pins_changed(
            shared,
            &records,
            &profiles,
            conditions.as_ref().map(crate::unapproved::Read::view),
        )
    };
    let approval = if revisions.is_empty() {
        None
    } else {
        Some(ops::ApprovalFacts::read(shared).await?)
    };
    #[cfg(debug_assertions)]
    shared.history_rows.fetch_add(
        u64::try_from(runs.len() + revisions.len() + verifications.len() + occurrences.len())
            .unwrap_or(u64::MAX),
        std::sync::atomic::Ordering::Relaxed,
    );
    let mut entries: Vec<Sorted> = Vec::new();
    entries.extend(
        runs.into_iter()
            .map(|(row, requester)| run_entry(row, requester)),
    );
    let view = ReviewView {
        records: &records,
        notes: &notes,
        archived: &archived,
        pins_changed: &pins_changed,
        approval: approval.as_ref(),
    };
    entries.extend(
        revisions
            .into_iter()
            .map(|(revision, requester)| proposal_entry(&catalogue, &view, revision, requester)),
    );
    entries.extend(
        verifications
            .into_iter()
            .map(|(row, requester)| verification_entry(&catalogue, row, requester)),
    );
    entries.extend(
        occurrences
            .into_iter()
            .map(|row| occurrence_entry(&catalogue, row)),
    );
    entries.sort_by(|a, b| {
        b.at.cmp(&a.at)
            .then_with(|| a.entry.entry_id.cmp(&b.entry.entry_id))
    });
    let more = entries.len() > paging.limit;
    entries.truncate(paging.limit);
    let next = more.then(|| entries.last().map(Sorted::key)).flatten();
    let page = paging.page(
        entries.into_iter().map(|sorted| sorted.entry).collect(),
        next.as_ref().map(place),
    );
    to_map(&page)
}

#[cfg(test)]
mod tests {
    #[test]
    fn failure_without_a_composed_result_does_not_blame_a_step_or_process() {
        assert_eq!(super::failed_flow("build", None), "Run of build failed.");
    }
}
