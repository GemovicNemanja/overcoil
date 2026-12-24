//! The schedules of commands and flows that run without approval
//! (`spec/scheduling/schedules.md`, schedules in the command file;
//! `spec/policy/eligibility.md`, schedules, buttons and flows): which versions may run on a
//! schedule with no approval, and what the present files do to the schedules the store holds.
//!
//! [`settle`] runs inside every evaluation, with the scheduler held. A version that qualifies
//! turns on the schedules its file holds from that instant, revises the changed ones and removes
//! those its file no longer holds; one that stops qualifying puts them on hold. Nothing due
//! before the instant a schedule starts or starts again ever runs: it is recorded as blocked. A
//! schedule keeps its cursor, and with it its missed-run policy, only while the row's
//! `eligible_digest` still names the present version, so what can't be shown to have continued,
//! a restart included, catches nothing up.
//!
//! Nothing here grants a run. Every occurrence is judged again at its dispatch boundary, and a
//! version with an approval in force that covers it is left to that approval
//! ([`crate::schedules::approved_schedules`]).

use std::collections::{BTreeMap, BTreeSet};

use overcoil_catalogue::{Catalogue, Composition, Entry};
use overcoil_format::RunSetting;
use overcoil_format::v2::Kind;
use overcoil_protocol::ops::CatalogueState;
use overcoil_protocol::scheduling::SavedInputs;
use overcoil_store::chain::{ChainRecord, StoreError};
use overcoil_store::open::Store;
use overcoil_store::profiles::ProfileRow;
use overcoil_store::schedules::{ScheduleChange, ScheduleRow, ScheduleWrite, row_state};

use crate::composite::facts::World;
use crate::gates;
use crate::occurrences;
use crate::schedules::{self, FlowFacts};
use crate::server::Shared;
use crate::unapproved::{self, Read};
use crate::unattended::{self, Unattended};

/// A command whose present version runs without approval and rests on none.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct Independent {
    /// The version's executable digest.
    pub digest: String,
    /// Whether its run setting is `automatic`.
    pub automatic: bool,
    pub service: bool,
    /// A flow's reading now, each step judged as its child runs.
    pub unattended: Option<Unattended>,
}

impl Independent {
    /// Whether the version can run on a schedule at all, whatever its entries' saved inputs.
    pub fn schedulable(&self) -> bool {
        self.automatic
            && !self.service
            && self
                .unattended
                .as_ref()
                .is_none_or(|unattended| FlowFacts::of(unattended).eligible)
    }
}

/// What the conditions read, taken in one hold on the store.
pub(crate) struct Facts {
    records: Vec<ChainRecord>,
    profiles: Vec<ProfileRow>,
    read: Read,
}

impl Facts {
    /// None for a runtime that can't start a run disclaimed, where every command needs approval,
    /// and in lockdown.
    pub fn of(shared: &Shared, store: &Store) -> Result<Option<Self>, StoreError> {
        if shared.unapproved.is_none() || store.integrity().lockdown().is_some() {
            return Ok(None);
        }
        let records = store.records()?;
        let Some(read) = Read::of(shared, store, &records)? else {
            return Ok(None);
        };
        Ok(Some(Self {
            profiles: store.profiles()?,
            records,
            read,
        }))
    }

    pub fn view(&self) -> unapproved::WithoutApproval<'_> {
        self.read.view()
    }

    /// The command's reading, when its one present file is valid, runs without approval and has
    /// no approval in force that covers it.
    pub fn independent(
        &self,
        shared: &Shared,
        catalogue: &Catalogue,
        command_id: &str,
    ) -> Option<Independent> {
        let entry = only_entry(catalogue, command_id)?;
        let digest = entry.executable_digest.clone()?;
        let key = shared.commitment_key();
        let chain = crate::chain::ChainView::new(&self.records);
        if !unapproved::runs_without_approval(entry, &chain, &self.read.view()) {
            return None;
        }
        let flow = entry
            .version_2
            .as_deref()
            .filter(|command| command.kind == Kind::Flow);
        let unattended = match flow {
            Some(flow) => {
                let composition = Composition::from_catalogue(catalogue);
                let world = World {
                    catalogue,
                    composition: &composition,
                    records: &self.records,
                    profiles: &self.profiles,
                    key: &key,
                    without_approval: Some(self.read.view()),
                };
                let facts = world.flow_facts(flow);
                let children = world.children_facts(&facts, 1);
                if world.flow_admits(flow, entry, &children, &[]).is_ok() {
                    return None;
                }
                Some(unattended::judged(&world, flow))
            }
            None => {
                let approved = gates::definition_of(entry, command_id, &entry.bytes, None)
                    .and_then(|definition| {
                        gates::admission(&chain, entry, &definition, &self.profiles)
                    })
                    .is_ok_and(|admitted| admitted.admission.is_some());
                if approved {
                    return None;
                }
                None
            }
        };
        Some(Independent {
            digest,
            automatic: run_setting(entry) == Some(RunSetting::Automatic),
            service: schedules::is_service(entry),
            unattended,
        })
    }

    /// Whether a schedule's saved inputs bind, and name no protected location the file doesn't
    /// fix, which only the file may add (`spec/policy/eligibility.md`, what a run without
    /// approval gets).
    pub fn inputs_run(&self, shared: &Shared, entry: &Entry, inputs: &SavedInputs) -> bool {
        let view = self.read.view();
        schedules::bind_saved(shared, entry, inputs, view.protection).is_ok_and(|saved| {
            gates::inputs_stay_outside(
                entry,
                &saved.as_bound(),
                view.protection,
                view.unapproved.starter,
            )
        })
    }
}

/// The present file of a command no other present file claims, when it is valid.
fn only_entry<'a>(catalogue: &'a Catalogue, command_id: &str) -> Option<&'a Entry> {
    let present: Vec<&Entry> = catalogue
        .by_id(command_id)
        .into_iter()
        .filter(|entry| entry.is_present())
        .collect();
    match present.as_slice() {
        [entry] if entry.state == CatalogueState::Valid => Some(entry),
        _ => None,
    }
}

/// The run setting of a valid entry's file.
pub(crate) fn run_setting(entry: &Entry) -> Option<RunSetting> {
    match (&entry.command, entry.version_2.as_deref()) {
        (_, Some(command)) => Some(command.frontmatter.run_setting()),
        (Some(command), None) => Some(command.frontmatter.run_setting()),
        (None, None) => None,
    }
}

/// The schedules enabled now without an approval: each whose row was turned on for the present
/// version, which still qualifies. The rows an evaluation has yet to turn on aren't among them.
pub(crate) fn enabled(
    shared: &Shared,
    store: &Store,
    rows: &[ScheduleRow],
) -> Result<BTreeSet<String>, StoreError> {
    let catalogue = shared.catalogue();
    let marked: Vec<&ScheduleRow> = rows
        .iter()
        .filter(|row| row.eligible_digest.is_some() && row.state != row_state::REMOVED)
        .collect();
    if marked.is_empty() {
        return Ok(BTreeSet::new());
    }
    let Some(facts) = Facts::of(shared, store)? else {
        return Ok(BTreeSet::new());
    };
    let mut read: BTreeMap<&str, Option<Independent>> = BTreeMap::new();
    Ok(marked
        .into_iter()
        .filter(|row| {
            read.entry(&row.command_id)
                .or_insert_with(|| facts.independent(shared, &catalogue, &row.command_id))
                .as_ref()
                .is_some_and(|found| {
                    found.schedulable()
                        && Some(found.digest.as_str()) == row.eligible_digest.as_deref()
                })
        })
        .map(|row| row.schedule_id.clone())
        .collect())
}

/// What an occurrence that came due by now rests on, for a schedule the scheduler evaluates.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Resting {
    /// The version runs without approval, and the schedule has run on it since before.
    WithoutApproval,
    /// The version's approval, whose gates say whether it holds.
    Approval,
    /// Nothing: the version, or what lets it run, changed since the schedule last ran on it, and
    /// what came due by now is recorded as blocked and never caught up.
    Nothing,
}

/// What an evaluation settles and writes for the schedules of the present files.
#[derive(Debug, Default)]
pub(crate) struct Settlement {
    /// What each schedule rests on, by ID; [`Resting::Approval`] for one not named.
    pub resting: BTreeMap<String, Resting>,
    /// The changes to make once what is due is settled, from the evaluation's instant.
    pub writes: Vec<ScheduleWrite>,
}

/// Compares every command's present file with the schedules the store holds for it, writing
/// nothing. A schedule enabled apart from its file is left as it is.
pub(crate) fn settle(
    shared: &Shared,
    facts: Option<&Facts>,
    rows: &[ScheduleRow],
    now: i64,
) -> Result<Settlement, String> {
    let mut held: BTreeMap<&str, Vec<&ScheduleRow>> = BTreeMap::new();
    for row in rows
        .iter()
        .filter(|row| row.position.is_some() && row.state != row_state::REMOVED)
    {
        held.entry(&row.command_id).or_default().push(row);
    }
    let catalogue = shared.catalogue();
    let mut commands: BTreeSet<&str> = held.keys().copied().collect();
    if facts.is_some() {
        commands.extend(
            catalogue
                .entries
                .iter()
                .filter(|entry| !schedules::file_entries(entry).is_empty())
                .filter_map(|entry| entry.id.as_deref()),
        );
    }
    let mut settlement = Settlement::default();
    for command_id in commands {
        let rows = held.remove(command_id).unwrap_or_default();
        let found = facts.and_then(|facts| {
            let found = facts.independent(shared, &catalogue, command_id)?;
            Some((facts, found, only_entry(&catalogue, command_id)?))
        });
        match found {
            Some((facts, found, entry)) => {
                command(
                    shared,
                    facts,
                    &found,
                    entry,
                    command_id,
                    &rows,
                    now,
                    &mut settlement,
                )?;
            }
            None => {
                for row in rows {
                    settlement.hold(row, now);
                }
            }
        }
    }
    Ok(settlement)
}

impl Settlement {
    /// Puts a schedule that ran without approval on hold; one that didn't is left to its
    /// approval.
    fn hold(&mut self, row: &ScheduleRow, now: i64) {
        if row.eligible_digest.is_some() {
            self.change(row, ScheduleChange::Hold, now);
        }
    }

    /// Changes a schedule from now on, with what came due by now recorded and never run.
    fn change(&mut self, row: &ScheduleRow, change: ScheduleChange, now: i64) {
        self.resting
            .insert(row.schedule_id.clone(), Resting::Nothing);
        self.writes.push(ScheduleWrite {
            schedule_id: row.schedule_id.clone(),
            expect_state: row.state.clone(),
            expect_revision: row.revision,
            change,
            at: now,
        });
    }
}

/// One command that runs without approval: its schedules turned on, revised, removed or put on
/// hold, by position.
#[expect(
    clippy::too_many_arguments,
    reason = "one command's reading, its file, its rows and the instant, beside what they add to"
)]
fn command(
    shared: &Shared,
    facts: &Facts,
    found: &Independent,
    entry: &Entry,
    command_id: &str,
    rows: &[&ScheduleRow],
    now: i64,
    settlement: &mut Settlement,
) -> Result<(), String> {
    let entries = schedules::file_entries(entry);
    // A version whose entries can't run with nobody there holds them all, the ones its file no
    // longer holds included, as its approval would be refused as a whole.
    if !entries.is_empty() && !found.schedulable() {
        for row in rows {
            settlement.hold(row, now);
        }
        return Ok(());
    }
    for (position, scheduled) in (0_u64..).zip(&entries) {
        let definition = schedules::definition_of(scheduled);
        let row = rows.iter().find(|row| row.position == Some(position));
        let same = row.is_some_and(|row| schedules::same_definition(&row.definition, &definition));
        if let Some(row) = row
            && same
            && row.eligible_digest.as_deref() == Some(found.digest.as_str())
        {
            settlement
                .resting
                .insert(row.schedule_id.clone(), Resting::WithoutApproval);
            continue;
        }
        let runs = occurrences::check_parts(
            &definition.timing,
            &definition.inputs,
            &scheduled.missed_in_force(),
        )
        .is_ok()
            && facts.inputs_run(shared, entry, &definition.inputs);
        match row {
            Some(row) if !runs => settlement.hold(row, now),
            Some(row) => {
                let eligible_digest = found.digest.clone();
                let change = if same {
                    ScheduleChange::Restart { eligible_digest }
                } else {
                    ScheduleChange::Edit {
                        definition,
                        group: crate::scheduler::paused_group(row, now),
                        eligible_digest: Some(eligible_digest),
                    }
                };
                settlement.change(row, change, now);
            }
            None if !runs => {}
            None => settlement.writes.push(ScheduleWrite {
                schedule_id: crate::ops::new_id(shared, "sch_").map_err(|error| error.message)?,
                expect_state: row_state::ENABLED.to_owned(),
                expect_revision: 1,
                change: ScheduleChange::Create {
                    command_id: command_id.to_owned(),
                    position,
                    definition,
                    eligible_digest: Some(found.digest.clone()),
                },
                at: now,
            }),
        }
    }
    let count = entries.len() as u64;
    for row in rows {
        if row.position.is_some_and(|position| position >= count) {
            settlement.change(
                row,
                ScheduleChange::Remove {
                    group: crate::scheduler::paused_group(row, now),
                },
                now,
            );
        }
    }
    Ok(())
}
