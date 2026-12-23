//! The one-time move of the schedules stored apart from the command files into them
//! (`spec/scheduling/schedules.md`, moving existing schedules into the files;
//! `spec/storage/transactions.md`, schedule move).
//!
//! The first start over a store the version 20 step migrated writes each command's schedules in
//! force into its file as its `schedule` member, as a managed edit that changes no other byte.
//! Before the edited file is renamed into place, the runtime appends a `file_move` record to the
//! signed chain, and only that record carries the approval over: the store reads the admission
//! it moved as naming the written digest (`overcoil_store::schedule_moves::carry_moves`). The
//! schedules it can't write are removed and listed in one attention item.
//!
//! Nothing here approves anything the person didn't: the record names the admission in force,
//! and its reading covers only the file with that admission's executable content and exactly the
//! entries written.

use std::sync::{Arc, PoisonError};

use serde_json::Value;

use overcoil_catalogue::{Catalogue, Entry};
use overcoil_format::schedule::{CanonicalScheduleEntry, Missed, ScheduleEntry, Timing};
use overcoil_format::{Document, parse_document};
use overcoil_protocol::ops::CatalogueState;
use overcoil_protocol::scheduling::{Proposal, ScheduleState};
use overcoil_store::catalogue::{NewRevision, RevisionOrigin};
use overcoil_store::chain::ChainRecord;
use overcoil_store::policy::{FileMove, Moved, Payload};
use overcoil_store::schedule_moves::{
    ScheduleMoveOutcome, ScheduleMoveReason, ScheduleMoveSettlement,
};
use overcoil_store::schedules::{ScheduleRow, row_state};

use crate::chain::ChainView;
use crate::notifications;
use crate::server::Shared;
use crate::writes::{self, Expect, Refusal, Target};

/// What the start does for the move, holding the writer before the scheduler starts: each
/// pending command settled, the roots scanned again when a file was written, and the attention
/// item opened or cleared.
pub(crate) async fn at_start(shared: &Arc<Shared>, now: i64) {
    {
        let _writer = shared.writer.lock().await;
        if let Err(error) = move_into_files(shared, now).await {
            eprintln!("overcoil-runtime: moving the schedules into their files failed: {error}");
            shared.log.failed(crate::runtime_log::Failure::FileMove(
                crate::runtime_log::MoveIntoFiles::Schedules,
            ));
        }
    }
    settle_item(shared).await;
}

/// Settles each pending `schedule_moves` row, then scans the roots again when it wrote a file,
/// so the served catalogue holds the written files before the scheduler reads them. A command
/// whose facts can't be read stays pending for the next start.
async fn move_into_files(shared: &Arc<Shared>, now: i64) -> Result<(), String> {
    let pending: Vec<String> = shared
        .with_store(|store| store.schedule_moves())
        .await?
        .map_err(|error| error.to_string())?
        .into_iter()
        .filter(|row| row.outcome.is_none())
        .map(|row| row.command_id)
        .collect();
    if pending.is_empty() {
        return Ok(());
    }
    let catalogue = shared.catalogue();
    let mut wrote = false;
    for command_id in pending {
        let held = Arc::clone(shared);
        let served = Arc::clone(&catalogue);
        let id = command_id.clone();
        let settlement = tokio::task::spawn_blocking(move || move_one(&held, &served, &id, now))
            .await
            .map_err(|error| error.to_string())??;
        wrote |= settlement.outcome == ScheduleMoveOutcome::Written;
        shared
            .with_store(move |store| store.settle_schedule_move(&command_id, &settlement, now))
            .await?
            .map_err(|error| error.to_string())?;
    }
    if wrote {
        crate::catalogue::refresh(shared, now).await;
    }
    Ok(())
}

/// The schedules of `command_id` stored apart from its file that aren't removed, in ascending
/// schedule ID order: those the move writes or removes.
fn stored_apart(rows: Vec<ScheduleRow>, command_id: &str) -> Vec<ScheduleRow> {
    let mut apart: Vec<ScheduleRow> = rows
        .into_iter()
        .filter(|row| {
            row.command_id == command_id
                && row.position.is_none()
                && row.state != row_state::REMOVED
        })
        .collect();
    apart.sort_by(|a, b| a.schedule_id.cmp(&b.schedule_id));
    apart
}

/// The schedules the admission in force enabled, of those stored apart: each whose current
/// enablement names the command and that admission's generation and that isn't under review,
/// enabled or paused.
fn in_force<'a>(
    chain: &ChainView<'_>,
    apart: &'a [ScheduleRow],
    command_id: &str,
    generation: u64,
) -> Vec<&'a ScheduleRow> {
    apart
        .iter()
        .filter(|row| {
            chain
                .schedule_enablement(&row.schedule_id)
                .is_some_and(|enablement| {
                    enablement.payload.command_id == command_id
                        && enablement.payload.generation == Some(generation)
                })
                // The chain alone judges a moved schedule's pins: the move reads no catalogue.
                && crate::schedules::standing(
                    row,
                    chain,
                    None,
                    None,
                    &std::collections::BTreeSet::new(),
                    false,
                )
                    .is_some_and(|standing| standing.state != ScheduleState::NeedsReview)
        })
        .collect()
}

/// The entry the move writes for a schedule: its timing, and its saved inputs, missed-run policy
/// and overlap choice only when they aren't the default.
fn entry_of(definition: &Proposal) -> ScheduleEntry {
    let missed = definition.missed.clone().unwrap_or(Missed::Skip);
    let overlap = definition.overlap_in_force();
    ScheduleEntry {
        timing: definition.timing.clone(),
        inputs: (!definition.inputs.is_empty()).then(|| definition.inputs.clone()),
        missed: (missed != Missed::Skip).then_some(missed),
        overlap: (!overlap.is_block()).then_some(overlap),
    }
}

/// The entries of a parsed file's `schedule`, as the canonical form holds them.
fn canonical_entries(document: &Document) -> Option<Vec<CanonicalScheduleEntry>> {
    let entries = match document {
        Document::V1(command) => command.frontmatter.schedule.as_ref(),
        Document::V2(command) => command.frontmatter.schedule.as_ref(),
    }?;
    Some(entries.iter().map(ScheduleEntry::canonical).collect())
}

/// The command's one present file, or why the move can't write one.
fn present_file<'a>(
    catalogue: &'a Catalogue,
    command_id: &str,
) -> Result<&'a Entry, ScheduleMoveReason> {
    let entries = catalogue.by_id(command_id);
    let present: Vec<&&Entry> = entries.iter().filter(|entry| entry.is_present()).collect();
    match present.as_slice() {
        [] if entries
            .iter()
            .any(|entry| entry.state == CatalogueState::Unavailable) =>
        {
            Err(ScheduleMoveReason::Unavailable)
        }
        [] => Err(ScheduleMoveReason::Missing),
        [entry] if entry.state != CatalogueState::IdentityConflict => Ok(**entry),
        _ => Err(ScheduleMoveReason::IdentityConflict),
    }
}

/// Moves one command's schedules into its file: the settlement step 4 of the transaction
/// commits. An error leaves the row pending, since nothing could be judged.
fn move_one(
    shared: &Shared,
    catalogue: &Catalogue,
    command_id: &str,
    now: i64,
) -> Result<ScheduleMoveSettlement, String> {
    let (records, rows) = {
        let store = shared.store.lock().unwrap_or_else(PoisonError::into_inner);
        (
            store.records().map_err(|error| error.to_string())?,
            store.schedules().map_err(|error| error.to_string())?,
        )
    };
    let apart = stored_apart(rows, command_id);
    let ids = |rows: &[&ScheduleRow]| -> Vec<String> {
        rows.iter().map(|row| row.schedule_id.clone()).collect()
    };
    let all: Vec<&ScheduleRow> = apart.iter().collect();
    let not_written = |reason| ScheduleMoveSettlement {
        outcome: ScheduleMoveOutcome::NotWritten(reason),
        moved: Vec::new(),
        left: ids(&all),
        written: None,
    };
    let chain = ChainView::new(&records);
    let Some(admission) = chain.admission_in_force(command_id) else {
        return Ok(not_written(ScheduleMoveReason::NoneInForce));
    };
    let generation = admission.payload.generation;
    let moving = in_force(&chain, &apart, command_id, generation);
    if moving.is_empty() {
        return Ok(not_written(ScheduleMoveReason::NoneInForce));
    }
    let entry = match present_file(catalogue, command_id) {
        Ok(entry) => entry,
        Err(reason) => return Ok(not_written(reason)),
    };
    let Some(revision) = entry.full_file_revision.clone() else {
        return Ok(not_written(ScheduleMoveReason::Missing));
    };
    // A record an earlier start appended names the digest the admission admitted; the chain
    // read carries that admission over to the written digest, so the admitted one is the
    // record's.
    let earlier = earlier_move(&records, command_id, generation);
    let admitted = earlier
        .as_ref()
        .map_or(admission.payload.executable_digest.clone(), |moved| {
            moved.executable_digest.clone()
        });
    let target = Target {
        root: entry.root.clone(),
        path: entry.path.clone(),
        reach: shared.reach(),
    };
    let refused = |refusal: Refusal| match refusal {
        Refusal::RootUnavailable(_) => not_written(ScheduleMoveReason::Unavailable),
        _ => not_written(ScheduleMoveReason::Refused),
    };
    let bytes = match writes::inspect(&target, &Expect::Revision(revision.clone())) {
        Ok(Some(bytes)) => bytes,
        Ok(None) => return Ok(not_written(ScheduleMoveReason::Missing)),
        Err(refusal) => return Ok(refused(refusal)),
    };
    let left = |moved: &[String]| -> Vec<String> {
        apart
            .iter()
            .filter(|row| !moved.contains(&row.schedule_id))
            .map(|row| row.schedule_id.clone())
            .collect()
    };
    let settled = |moved: Vec<String>, source: Vec<u8>| ScheduleMoveSettlement {
        outcome: ScheduleMoveOutcome::Written,
        left: left(&moved),
        moved,
        written: Some(NewRevision {
            command_id: command_id.to_owned(),
            full_file_revision: overcoil_format::full_file_revision(&source),
            origin: RevisionOrigin::Managed,
            written_by: None,
            first_observed_at: now,
            source,
        }),
    };
    // A start after a crash between the rename and the settlement finds the move's own file.
    if let Some(moved) = &earlier
        && moved.full_file_revision == revision
        && let Some(schedule_ids) = moved.schedule_ids.clone()
    {
        return Ok(settled(schedule_ids, bytes));
    }
    if entry.executable_digest.as_deref() != Some(admitted.as_str()) {
        return Ok(not_written(ScheduleMoveReason::Changed));
    }
    let Some(before) = parse_document(&bytes).document else {
        return Ok(not_written(ScheduleMoveReason::Invalid));
    };
    if canonical_entries(&before).is_some() {
        return Ok(not_written(ScheduleMoveReason::Scheduled));
    }
    let entries: Vec<ScheduleEntry> = moving.iter().map(|row| entry_of(&row.definition)).collect();
    let Ok(value) = serde_json::to_value(&entries) else {
        return Ok(not_written(ScheduleMoveReason::Invalid));
    };
    let Some((edited, written_digest)) = edited(&bytes, &value, &before, &admitted, &entries)
    else {
        return Ok(not_written(ScheduleMoveReason::Invalid));
    };
    let moved_ids = ids(&moving);
    let record = FileMove {
        command_id: command_id.to_owned(),
        executable_digest: admitted,
        full_file_revision: overcoil_format::full_file_revision(&edited),
        generation,
        moved: Moved::Schedule,
        schedule_ids: Some(moved_ids.clone()),
        written_executable_digest: Some(written_digest),
    };
    let held = records
        .iter()
        .any(|existing| existing.payload == Payload::FileMove(record.clone()));
    if !held {
        let appended = shared
            .store
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .append(Payload::FileMove(record), now);
        if appended.is_err() {
            return Ok(not_written(ScheduleMoveReason::Refused));
        }
    }
    match writes::place(
        &shared.store,
        &target,
        &Expect::Revision(revision),
        &edited,
        command_id,
        now,
        &mut |_| false,
    ) {
        Ok(_) => Ok(settled(moved_ids, edited)),
        Err(refusal) => Ok(refused(refusal)),
    }
}

/// The schedule move of the command's admission at `generation` a chain already holds.
fn earlier_move(records: &[ChainRecord], command_id: &str, generation: u64) -> Option<FileMove> {
    records
        .iter()
        .rev()
        .find_map(|record| match &record.payload {
            Payload::FileMove(moved)
                if moved.moved == Moved::Schedule
                    && moved.command_id == command_id
                    && moved.generation == generation =>
            {
                Some(moved.clone())
            }
            _ => None,
        })
}

/// The file with `schedule` set to `value` and the executable digest it has then, when the edit
/// is the move's: a valid file with the same parameter schema digest, exactly `entries` as its
/// schedule, and, with `schedule` taken out again, the admitted executable digest.
fn edited(
    bytes: &[u8],
    value: &Value,
    before: &Document,
    admitted: &str,
    entries: &[ScheduleEntry],
) -> Option<(Vec<u8>, String)> {
    let edited = overcoil_format::set_member(bytes, "schedule", value).ok()?;
    let after = parse_document(&edited).document?;
    let stripped = overcoil_format::remove_member(&edited, "schedule").ok()?;
    let without = parse_document(&stripped).document?;
    let written: Vec<CanonicalScheduleEntry> =
        entries.iter().map(ScheduleEntry::canonical).collect();
    (after.schema_digest() == before.schema_digest()
        && canonical_entries(&after).as_ref() == Some(&written)
        && without.executable_digest() == admitted)
        .then(|| {
            let digest = after.executable_digest();
            (edited, digest)
        })
}

/// Opens the move's attention item while a schedule it removed belongs to a command whose file
/// is there or can't be reached and holds no `schedule`, naming each with its command and
/// timing, and clears it once none is left.
pub(crate) async fn settle_item(shared: &Arc<Shared>) {
    let left = match shared
        .with_store(|store| store.schedules_left_by_move())
        .await
    {
        Ok(Ok(left)) => left,
        _ => return,
    };
    let catalogue = shared.catalogue();
    let lines: Vec<String> = left
        .iter()
        .filter_map(|row| {
            let entries = catalogue.by_id(&row.command_id);
            let there = entries
                .iter()
                .find(|entry| entry.state != CatalogueState::Missing)?;
            let scheduled = entries
                .iter()
                .any(|entry| !crate::schedules::file_entries(entry).is_empty());
            let name = there.name.clone().unwrap_or_else(|| row.command_id.clone());
            (!scheduled).then(|| format!("{name} ({})", timing_words(&row.definition.timing)))
        })
        .collect();
    if lines.is_empty() {
        shared
            .notified
            .clear(shared.notifier.as_ref(), notifications::SCHEDULE_MOVE_ITEM);
    } else {
        shared.notified.open_once(
            shared.notifier.as_ref(),
            &notifications::schedule_move(&lines),
            shared.settings.when_something_needs_you(),
        );
    }
}

/// A schedule's timing in a few words, with its zone: what the attention item names it by.
fn timing_words(timing: &Timing) -> String {
    match timing {
        Timing::Once { local, time_zone } => format!("once at {local}, {time_zone}"),
        Timing::Interval {
            anchor,
            every_seconds,
        } => format!("every {every_seconds} seconds from {anchor}"),
        Timing::Daily { times, time_zone } => {
            format!("daily at {}, {time_zone}", times.join(", "))
        }
        Timing::Weekly {
            days,
            times,
            time_zone,
        } => format!(
            "{} at {}, {time_zone}",
            days.iter()
                .map(|day| day.as_str())
                .collect::<Vec<_>>()
                .join(", "),
            times.join(", ")
        ),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    use overcoil_format::schedule::{Overlap, SavedValue, Weekday};
    use overcoil_protocol::scheduling::SCHEDULE_VERSION;

    fn proposal(missed: Option<Missed>, overlap: Option<Overlap>, inputs: bool) -> Proposal {
        Proposal {
            overcoil_schedule: SCHEDULE_VERSION,
            timing: Timing::Daily {
                times: vec!["09:00".to_owned()],
                time_zone: "Europe/Belgrade".to_owned(),
            },
            inputs: if inputs {
                [("name".to_owned(), SavedValue::Text("ada".to_owned()))].into()
            } else {
                Default::default()
            },
            missed,
            overlap,
        }
    }

    #[test]
    fn an_entry_writes_only_what_isnt_the_default() {
        let bare = entry_of(&proposal(Some(Missed::Skip), Some(Overlap::Block), false));
        assert_eq!(
            serde_json::to_value(&bare).unwrap(),
            serde_json::json!({"timing": {"kind": "daily", "times": ["09:00"], "time_zone": "Europe/Belgrade"}})
        );
        let full = entry_of(&proposal(
            Some(Missed::RunLatest {
                max_lateness_seconds: 3600,
            }),
            Some(Overlap::SkipQuietly),
            true,
        ));
        assert_eq!(full.inputs.as_ref().map(|inputs| inputs.len()), Some(1));
        assert_eq!(
            full.missed,
            Some(Missed::RunLatest {
                max_lateness_seconds: 3600
            })
        );
        assert_eq!(full.overlap, Some(Overlap::SkipQuietly));
        // Either way the entry schedules what the row did.
        let row = proposal(None, None, false);
        assert_eq!(
            entry_of(&row).canonical(),
            ScheduleEntry {
                timing: row.timing.clone(),
                inputs: Some(Default::default()),
                missed: Some(Missed::Skip),
                overlap: Some(Overlap::Block),
            }
            .canonical()
        );
    }

    #[test]
    fn a_timing_is_named_with_its_zone() {
        assert_eq!(
            timing_words(&Timing::Weekly {
                days: vec![Weekday::Monday, Weekday::Friday],
                times: vec!["09:00".to_owned(), "17:30".to_owned()],
                time_zone: "Europe/Belgrade".to_owned(),
            }),
            "monday, friday at 09:00, 17:30, Europe/Belgrade"
        );
        assert_eq!(
            timing_words(&Timing::Interval {
                anchor: "2026-11-25T09:00:00Z".to_owned(),
                every_seconds: 3600,
            }),
            "every 3600 seconds from 2026-11-25T09:00:00Z"
        );
    }
}
