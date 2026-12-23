//! The settings file's safety values: the file asks, the signed chain decides
//! (`spec/storage/settings-file.md`, safety values; `spec/policy/decisions.md`, safety values the
//! settings file asks for).
//!
//! A safety key's value in force is its latest `setting_change` for the key and scope, or the
//! catalogue's default ([`recorded`]). Each read of the file judges its safety lines against
//! those values ([`judge`]): a stricter value that deletes nothing and cuts nothing off is
//! recorded at once with no presence, and every other change waits on a page of the decision
//! window, which `settings.pending` lists and `decision.settings` answers with presence. The
//! store's `setting_lines` rows remember each line's last value, so a line proposes only when it
//! changes and a restart asks nothing the person already answered.

use std::collections::{BTreeMap, BTreeSet};
use std::path::PathBuf;
use std::sync::Arc;

use serde_json::{Map, Value, json};

use overcoil_protocol::capabilities;
use overcoil_protocol::decisions::{
    DecisionChallengeResult, DecisionSettingsParams, DecisionSettingsResult, PendingSetting,
    RootDecision, SettingDirection, SettingScope, SettingsAnswer, SettingsDecided, SettingsPage,
    SettingsPendingParams, SettingsPendingResult,
};
use overcoil_protocol::envelope::ProtocolError;
use overcoil_protocol::ops::Capability;
use overcoil_protocol::presence::{PRESENCE_ASSERTION_VERSION, PresenceChallenge};
use overcoil_protocol::settings::{Class, Key, Scope, SettingValue, catalogue};
use overcoil_protocol::time::{parse_time, to_time};
use overcoil_store::chain::{ChainRecord, ChallengeRow, StoreError};
use overcoil_store::limits::Limit;
use overcoil_store::open::Store;
use overcoil_store::policy::{Payload, Revocation, RevocationSubject, SettingChange};
use overcoil_store::setting_lines::{Proposal, ProposalState, SettingLine};

use super::resolve::{
    Changeable, Context, Known, Read, Recorded, Target, decided_by_records, expand_home, looser,
    safety_in_force,
};
use super::upgrade;
use crate::chain::ChainView;
use crate::decisions::{checked_presence, internal, invalidate_after, store_error, to_map};
use crate::error;
use crate::ops::parse_params;
use crate::server::Shared;

/// What every settings page's ID starts with (`spec/policy/record.schema.json`,
/// `settings_page_id`).
pub const PAGE_PREFIX: &str = "set_";

/// The sections whose keys decide what needs approval or presence, so a looser value of one
/// reaches commands not yet written.
const REACHING: [&str; 2] = ["approval", "presence"];

/// Whether the chain decides `key` through `setting_change` records: a safety key the top level
/// takes. A folder's `path` and `registered` and a client's `connected` and `capabilities` are
/// decided by the records that register a folder, enroll a client and grant a capability.
pub fn chained(key: &Key) -> bool {
    key.class == Class::Safety && key.takes(Scope::Global)
}

/// Whether a read judges `key`'s lines: every safety key, whether `setting_change` records
/// decide it or the registrations, enrollments and grants do.
pub fn judged(key: &Key) -> bool {
    chained(key) || decided_by_records(key)
}

/// Where a settings page's records find what they name: Overcoil's support folder, which no root
/// may overlap, and the account's home folder, from which a folder's `path` reads `~`.
#[derive(Debug, Clone, Default)]
pub struct Places {
    pub support: PathBuf,
    pub home: Option<PathBuf>,
}

impl Places {
    pub fn of(shared: &Shared) -> Self {
        Self {
            support: shared.paths.support.clone(),
            home: shared.settings.path().and_then(super::home_of),
        }
    }
}

/// A capability as the settings file writes it.
fn capability_name(capability: Capability) -> String {
    capability.as_str().to_owned()
}

/// The values the registrations, enrollments and grants in force give the folders' and clients'
/// keys: each registered folder's `path` and `registered`, and each connected client's
/// `connected` and `capabilities`, sorted. A folder or client none names has none.
fn standing(records: &[ChainRecord], recorded: &mut Recorded) {
    let chain = ChainView::new(records);
    for root in chain.roots() {
        let folder = Target::Folder(root.payload.name);
        recorded.insert(
            ("path".to_owned(), folder.clone()),
            SettingValue::Text(root.payload.path),
        );
        recorded.insert(("registered".to_owned(), folder), SettingValue::Bool(true));
    }
    for enrollment in chain.enrolled() {
        let client = Target::Client(enrollment.payload.name.clone());
        let mut held: Vec<String> = chain
            .capabilities_in_force(&enrollment.payload.principal_id)
            .unwrap_or_default()
            .into_iter()
            .map(capability_name)
            .collect();
        held.sort();
        recorded.insert(
            ("connected".to_owned(), client.clone()),
            SettingValue::Bool(true),
        );
        recorded.insert(
            ("capabilities".to_owned(), client),
            SettingValue::List(held),
        );
    }
}

/// For each connected client, by the name the app shows, what the settings file may change of
/// its capabilities: grant one granted apart that its kind and enrollment qualify for and that a
/// client may ask for, or withdraw one granted apart that it holds.
pub fn changeable(records: &[ChainRecord]) -> BTreeMap<String, Changeable> {
    let chain = ChainView::new(records);
    let entries = capabilities::granted_by_decision().unwrap_or_default();
    chain
        .enrolled()
        .into_iter()
        .map(|enrollment| {
            let principal_id = &enrollment.payload.principal_id;
            let held = chain
                .capabilities_in_force(principal_id)
                .unwrap_or_default();
            let withdrawable = chain
                .grants_in_force(principal_id)
                .into_iter()
                .map(|grant| capability_name(grant.payload.capability))
                .collect();
            let grantable = entries
                .iter()
                .filter(|entry| {
                    entry.requestable
                        && entry.qualifies(
                            enrollment.payload.client_kind,
                            &enrollment.payload.capabilities,
                        )
                        && !held.contains(&entry.capability)
                })
                .map(|entry| capability_name(entry.capability))
                .collect();
            (
                enrollment.payload.name.clone(),
                Changeable {
                    grantable,
                    withdrawable,
                },
            )
        })
        .collect()
}

/// The line target a record's scope names.
pub fn target_of(scope: &SettingScope) -> Target {
    match scope {
        SettingScope::Global => Target::Global,
        SettingScope::Command { name } => Target::Command(name.clone()),
        SettingScope::Folder { name } => Target::Folder(name.clone()),
        SettingScope::Client { name } => Target::Client(name.clone()),
        SettingScope::Schedule { name } => Target::Schedule(name.clone()),
    }
}

/// The record's scope a line target names.
pub fn scope_of(target: &Target) -> SettingScope {
    match target {
        Target::Global => SettingScope::Global,
        Target::Command(name) => SettingScope::Command { name: name.clone() },
        Target::Folder(name) => SettingScope::Folder { name: name.clone() },
        Target::Client(name) => SettingScope::Client { name: name.clone() },
        Target::Schedule(name) => SettingScope::Schedule { name: name.clone() },
    }
}

/// The admission generation the chain holds for `command_id`, none when it holds none.
fn generation(store: &Store, command_id: &str) -> Result<Option<u64>, StoreError> {
    Ok(store
        .current_admission(command_id)?
        .and_then(|record| match record.payload {
            Payload::Admission(admission) => Some(admission.generation),
            _ => None,
        }))
}

/// Each safety value the chain holds in force, by key and scope ([`recorded_in`]), with what the
/// registrations, enrollments and grants in force give the folders' and clients' keys. The values
/// of the keys the store applies itself, the retention keys and `scheduling.pause_after_interrupted`,
/// are the store's ([`Store::limits`]), which reads the person's retention decisions in the app
/// beside the file's changes, so a line is judged against the value the store applies. A chain in
/// lockdown holds none.
pub fn recorded_checked(store: &Store) -> Result<Recorded, StoreError> {
    let mut recorded = recorded_in(&store.records()?, None);
    if store.integrity().lockdown().is_none() {
        recorded.retain(|(key, _), _| !Limit::ALL.iter().any(|limit| limit.key() == key));
        for (key, command, value) in store.limits()?.recorded() {
            let target = command.map_or(Target::Global, Target::Command);
            recorded.insert((key.to_owned(), target), value);
        }
    }
    Ok(recorded)
}

/// The latest `setting_change` for each key and scope that still holds, over chain records
/// already read, as the transaction that decides reads them: every key's values, or only
/// `only`'s. Every key's include what the registrations, enrollments and grants in force give the
/// folders' and clients' keys. A command's looser value holds only while the admission generation
/// it names is the command's current one; when it no longer does, the record before it decides. A
/// command's value recorded as stricter holds only while it is no looser than the global one,
/// since only an approved loosening applies to one command alone.
pub fn recorded_in(records: &[ChainRecord], only: Option<&str>) -> Recorded {
    let mut history: BTreeMap<(String, Target), Vec<&SettingChange>> = BTreeMap::new();
    for record in records {
        if let Payload::SettingChange(change) = &record.payload
            && only.is_none_or(|only| change.key == only)
        {
            history
                .entry((change.key.clone(), target_of(&change.scope)))
                .or_default()
                .push(change);
        }
    }
    let chain = ChainView::new(records);
    let mut recorded = Recorded::new();
    if only.is_none() {
        standing(records, &mut recorded);
    }
    let mut bound = std::collections::BTreeSet::new();
    for ((name, target), changes) in history {
        let Some(key) = catalogue().key(&name).filter(|key| chained(key)) else {
            continue;
        };
        for change in changes.iter().rev() {
            if let (Target::Command(command_id), Some(generation_bound)) =
                (&target, change.generation)
            {
                if chain
                    .admission(command_id)
                    .map(|current| current.payload.generation)
                    != generation_bound
                {
                    continue;
                }
                bound.insert((name.clone(), target.clone()));
            }
            if let Some(value) = key.kind.parse(&change.value) {
                recorded.insert((name.clone(), target.clone()), value);
            }
            break;
        }
    }
    let unbound_looser: Vec<(String, Target)> = recorded
        .iter()
        .filter(|((name, target), value)| {
            matches!(target, Target::Command(_))
                && !bound.contains(&(name.clone(), target.clone()))
                && catalogue().key(name).is_some_and(|key| {
                    safety_in_force(key, &Target::Global, &recorded)
                        .is_some_and(|global| looser(key, value, &global))
                })
        })
        .map(|(slot, _)| slot.clone())
        .collect();
    for slot in unbound_looser {
        recorded.remove(&slot);
    }
    recorded
}

/// The value of the safety key `key` in force for `context` on the chain `records`: the
/// strictest of the top level's and each applying scope's recorded value, or the default, with a
/// command's approved looser value standing in for the top level's (`settings-file.md`,
/// precedence). This is what a gate reads, from the records its transaction verified; the
/// settings file is never read here. None only for a key the catalogue doesn't name as a safety
/// key. The keys the store applies itself (`overcoil_store::limits::Limit`) are read through
/// `Store::limits`, which also reads the person's retention decisions; this reads `setting_change`
/// records alone.
pub fn in_force(records: &[ChainRecord], key: &str, context: &Context<'_>) -> Option<SettingValue> {
    if !catalogue().key(key).is_some_and(chained) {
        return None;
    }
    let known = Known {
        safety: recorded_in(records, Some(key)),
        ..Known::default()
    };
    Read::empty(&known).value(key, context)
}

/// [`in_force`] for a boolean key, which every boolean safety key's default answers.
pub fn in_force_bool(records: &[ChainRecord], key: &str, context: &Context<'_>) -> Option<bool> {
    in_force(records, key, context).and_then(|value| value.as_bool())
}

/// Whether the retired boolean key `key` is true in force for `context`: the latest value signed
/// for it at the top level or at a scope that applies, the strictest of them. Nothing new is
/// signed for a retired key, and a value signed before keeps its effect (`settings-file.md`,
/// eligibility upgrade).
pub fn retired_in_force(records: &[ChainRecord], key: &str, context: &Context<'_>) -> bool {
    let applies = |target: &Target| match target {
        Target::Global => true,
        Target::Folder(name) => context.folder == Some(name),
        Target::Client(name) => context.client == Some(name),
        Target::Command(name) => context.command == Some(name),
        Target::Schedule(name) => context.schedule == Some(name),
    };
    retired_values(records, key)
        .iter()
        .any(|(target, value)| *value && applies(target))
}

/// The latest value signed for the retired boolean key `key` at each scope it takes.
fn retired_values(records: &[ChainRecord], key: &str) -> BTreeMap<Target, bool> {
    let mut latest: BTreeMap<Target, bool> = BTreeMap::new();
    let Some(retired) = catalogue().retired(key) else {
        return latest;
    };
    for record in records {
        if let Payload::SettingChange(change) = &record.payload
            && change.key == key
            && retired.takes(target_of(&change.scope).scope())
        {
            latest.insert(
                target_of(&change.scope),
                change.value.as_bool().unwrap_or(true),
            );
        }
    }
    latest
}

/// Every scope at which the boolean key `key`, one the catalogue offers or has retired, is true
/// on the chain `records`: the top level by its value in force, and each folder, client, command
/// or schedule by the value recorded for it.
pub fn asked_at(records: &[ChainRecord], key: &str) -> BTreeSet<Target> {
    if catalogue().retired(key).is_some() {
        return retired_values(records, key)
            .into_iter()
            .filter_map(|(target, value)| value.then_some(target))
            .collect();
    }
    let mut asked: BTreeSet<Target> = recorded_in(records, Some(key))
        .into_iter()
        .filter(|(_, value)| value.as_bool() == Some(true))
        .map(|((_, target), _)| target)
        .collect();
    if in_force_bool(records, key, &Context::default()) == Some(true) {
        asked.insert(Target::Global);
    }
    asked
}

/// [`recorded_checked`] for reading the file's lines, where a chain the store can't read
/// records nothing.
pub fn recorded(store: &Store) -> Recorded {
    recorded_checked(store).unwrap_or_default()
}

/// What one judgement writes: the rows whose lines changed, and the stricter values it records.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Judgement {
    pub rows: Vec<SettingLine>,
    pub records: Vec<Payload>,
}

/// What one changed line causes.
enum Verdict {
    /// Nothing: the line asks for nothing the judgement can weigh.
    Keep,
    /// Nothing but the end of the change pending for its key and scope.
    Settle,
    /// A stricter value recorded at once, judged against the value in force.
    Record(Value),
    /// A change that waits for the person, judged against the value in force.
    Propose(Value),
}

/// A line of a key `setting_change` records decide, against its value in force.
fn by_chain(key: &Key, value: &SettingValue, in_force: Option<&SettingValue>) -> Verdict {
    let Some(in_force) = in_force else {
        return Verdict::Keep;
    };
    if value == in_force {
        Verdict::Settle
    } else if !looser(key, value, in_force) && !key.tighten_needs_presence {
        Verdict::Record(in_force.to_json())
    } else {
        Verdict::Propose(in_force.to_json())
    }
}

/// A folder's or client's line, against what the registrations, enrollments and grants in
/// force give it (`spec/storage/settings-file.md`, folders and clients). Every change waits for
/// the person: a `path` for a folder no root registers asks to add it, unless its entry says
/// `registered: false`; `registered: false` and `connected: false` ask to remove the folder or
/// disconnect the client; a `capabilities` list other than the client's asks to grant and
/// withdraw the difference, unless its entry also asks to disconnect it. Whatever else a line
/// says asks nothing: the reading has already set aside what only the app does.
fn by_records(
    target: &Target,
    name: &str,
    value: &SettingValue,
    in_force: Option<&SettingValue>,
    found: &BTreeMap<(String, Target), &SettingValue>,
) -> Verdict {
    let line = |key: &str| found.get(&(key.to_owned(), target.clone())).copied();
    let sorted = |list: &[String]| {
        let mut list = list.to_vec();
        list.sort();
        list
    };
    match (name, value, in_force) {
        ("path", _, None) if line("registered") != Some(&SettingValue::Bool(false)) => {
            Verdict::Propose(Value::Null)
        }
        ("registered" | "connected", SettingValue::Bool(false), Some(SettingValue::Bool(true))) => {
            Verdict::Propose(Value::Bool(true))
        }
        ("capabilities", SettingValue::List(asked), Some(held @ SettingValue::List(listed)))
            if line("connected") != Some(&SettingValue::Bool(false))
                && sorted(asked) != *listed =>
        {
            Verdict::Propose(held.to_json())
        }
        _ => Verdict::Settle,
    }
}

/// Judges a read's safety lines against the values in force (`spec/storage/transactions.md`,
/// setting lines). `existing` is every row the store holds; `page` draws this read's page ID the
/// first time a change waits. A line whose value equals its row's causes nothing, except one of a
/// key whose default this version changed ([`upgrade::judged_again`]): a stricter value an earlier
/// release saw nothing to record in is recorded, so is the stricter value the person kept by
/// declining a looser one, and a change that waited and is now the value in force ends. A line of
/// `generated` is an earlier release's own default and causes nothing either.
pub fn judge(
    lines: &Read,
    generated: &BTreeSet<String>,
    read_number: u64,
    read_at: i64,
    existing: &[SettingLine],
    recorded: &Recorded,
    page: &mut dyn FnMut() -> String,
) -> Judgement {
    let mut found: BTreeMap<(String, Target), &SettingValue> = BTreeMap::new();
    for (name, target, line) in lines.lines() {
        if *target == Target::Global && generated.contains(name) {
            continue;
        }
        if catalogue().key(name).is_some_and(judged) {
            found.insert((name.to_owned(), target.clone()), &line.value);
        }
    }
    let mut rows: BTreeMap<(String, Target), SettingLine> = existing
        .iter()
        .map(|row| ((row.key.clone(), target_of(&row.scope)), row.clone()))
        .collect();
    let slots: Vec<(String, Target)> = found.keys().chain(rows.keys()).cloned().collect();
    let mut judgement = Judgement::default();
    let mut seen = std::collections::BTreeSet::new();
    for slot in slots {
        if !seen.insert(slot.clone()) || (slot.1 == Target::Global && generated.contains(&slot.0)) {
            continue;
        }
        let (name, target) = &slot;
        let Some(key) = catalogue().key(name).filter(|key| judged(key)) else {
            continue;
        };
        let asked = found.get(&slot).map(|value| value.to_json());
        let mut row = rows.remove(&slot).unwrap_or_else(|| SettingLine {
            key: name.clone(),
            scope: scope_of(target),
            line: None,
            proposal: None,
        });
        let in_force = safety_in_force(key, target, recorded);
        // What an earlier release weighed against another default, weighed again: a stricter line
        // it saw nothing to record in, a looser value the person declined, and a change that
        // waited and now asks for nothing.
        let again = upgrade::judged_again(name);
        let refused_looser = again
            && row.line == asked
            && row.proposal.as_ref().is_some_and(|proposal| {
                proposal.state == ProposalState::Declined
                    && in_force.as_ref().map(SettingValue::to_json) == Some(proposal.asked.clone())
                    && key
                        .kind
                        .parse(&proposal.in_force)
                        .zip(in_force.as_ref())
                        .is_some_and(|(kept, now)| looser(key, now, &kept))
            });
        if refused_looser
            && let Some(kept) = row.proposal.as_ref().map(|p| p.in_force.clone())
            && let Some(now) = in_force.as_ref()
        {
            judgement
                .records
                .push(Payload::SettingChange(SettingChange {
                    generation: None,
                    key: name.clone(),
                    page_id: None,
                    previous: now.to_json(),
                    read: read_number,
                    scope: scope_of(target),
                    value: kept,
                }));
            judgement.rows.push(row);
            continue;
        }
        let stands_apart = again
            && found
                .get(&slot)
                .zip(in_force.as_ref())
                .is_some_and(|(value, now)| {
                    if *value == now {
                        row.proposal
                            .as_ref()
                            .is_some_and(|p| p.state == ProposalState::Pending)
                    } else {
                        !looser(key, value, now)
                    }
                });
        if row.line == asked && !stands_apart {
            continue;
        }
        row.line = asked;
        let supersede = |row: &mut SettingLine| {
            if let Some(proposal) = row.proposal.as_mut()
                && proposal.state == ProposalState::Pending
            {
                proposal.state = ProposalState::Superseded;
            }
        };
        let Some(value) = found.get(&slot).copied() else {
            judgement.rows.push(row);
            continue;
        };
        let verdict = if decided_by_records(key) {
            by_records(target, name, value, in_force.as_ref(), &found)
        } else {
            by_chain(key, value, in_force.as_ref())
        };
        match verdict {
            Verdict::Keep => {}
            Verdict::Settle => supersede(&mut row),
            Verdict::Record(previous) => {
                judgement
                    .records
                    .push(Payload::SettingChange(SettingChange {
                        generation: None,
                        key: name.clone(),
                        page_id: None,
                        previous,
                        read: read_number,
                        scope: scope_of(target),
                        value: value.to_json(),
                    }));
                supersede(&mut row);
            }
            Verdict::Propose(in_force) => {
                row.proposal = Some(Proposal {
                    state: ProposalState::Pending,
                    page_id: page(),
                    asked: value.to_json(),
                    in_force,
                    read_number,
                    read_at,
                    decided_at: None,
                    note: None,
                });
            }
        }
        judgement.rows.push(row);
    }
    judgement
}

/// Judges the read the runtime holds and writes what it causes, with the store held: nothing in
/// lockdown, for a read whose whole file is broken, or before any read. A stricter value recorded
/// ends the pending confirmations whose basis it changes. A failure is reported and writes
/// nothing; the next read judges again.
///
/// Once the read's stricter values are on the chain the file is settled ([`upgrade`]). A broken
/// file, one that is gone though an earlier release read lines in it, and one that still holds an
/// earlier release's defaults settle nothing by themselves; a store whose file this version
/// judged before is settled whatever the file is now.
pub fn judge_held(shared: &Shared, store: &mut Store) {
    if store.integrity().lockdown().is_some() {
        return;
    }
    let settings = shared.settings.current();
    let not_judged = |failure: &str| {
        eprintln!(
            "overcoil-runtime: the settings file\u{2019}s safety lines were not judged: {failure}"
        );
    };
    let (before, known) = match upgrade::judged_before(store)
        .and_then(|before| Ok((before, upgrade::lines_known(store)?)))
    {
        Ok(read) => read,
        Err(failure) => return not_judged(&failure.to_string()),
    };
    let read = match (settings.read.as_ref(), settings.broken.as_ref()) {
        (Some(read), None) if before || !settings.absent || !known => read,
        _ => {
            if before {
                shared.settings.settle(true);
            }
            return;
        }
    };
    match judge_read(shared, store, &settings, read) {
        Ok(()) if before || settings.generated.is_empty() => shared.settings.settle(true),
        Ok(()) => {}
        Err(failure) => not_judged(&failure),
    }
}

/// Judges the good read `read` of `settings` and writes what it causes.
fn judge_read(
    shared: &Shared,
    store: &mut Store,
    settings: &super::Settings,
    read: &overcoil_protocol::ops::SettingsRead,
) -> Result<(), String> {
    let now = shared.now_ms();
    let read_at = parse_time(&read.at).unwrap_or(now);
    let existing = store.setting_lines().map_err(|e| e.to_string())?;
    let recorded = recorded_checked(store).map_err(|e| e.to_string())?;
    // Drawn before the judgement, so a page is never left without an ID of its own; a read
    // that makes no page leaves it unused.
    let page_id = crate::ops::new_id(shared, PAGE_PREFIX).map_err(|e| e.message)?;
    let mut page = || page_id.clone();
    let judgement = judge(
        &settings.lines,
        &settings.generated,
        read.number,
        read_at,
        &existing,
        &recorded,
        &mut page,
    );
    if judgement.rows.is_empty() {
        return Ok(());
    }
    let recorded_any = !judgement.records.is_empty();
    let rescan = rescans(&judgement.records);
    store
        .judge_setting_lines(&judgement.rows, judgement.records, now)
        .map_err(|e| e.to_string())?;
    if recorded_any {
        invalidate_after(shared, store, now);
    }
    if rescan {
        shared.watching.mark(false);
    }
    shared.needs_you_changed();
    Ok(())
}

/// Whether recording `records` changes what the catalogue's walk reads, so every root is
/// reconciled again.
fn rescans(records: &[Payload]) -> bool {
    records.iter().any(|record| {
        matches!(record, Payload::SettingChange(change)
            if change.key == crate::catalogue::SKIP_DEPENDENCY_FOLDERS)
    })
}

/// Whether recording `records` changes a retention limit, so the retention job runs at once.
fn sweeps(records: &[Payload]) -> bool {
    records.iter().any(|record| {
        matches!(record, Payload::SettingChange(change)
            if change.key.starts_with("retention."))
    })
}

/// The direction of `asked` against `in_force` for `key`: adding a folder, whose `path` has no
/// value in force, is looser.
fn direction(key: &Key, asked: &Value, in_force: &Value) -> SettingDirection {
    match (key.kind.parse(asked), key.kind.parse(in_force)) {
        (Some(asked), Some(in_force)) if looser(key, &asked, &in_force) => SettingDirection::Looser,
        (Some(_), None) if in_force.is_null() => SettingDirection::Looser,
        _ => SettingDirection::Stricter,
    }
}

/// Each page with a pending change, oldest read first, then by page ID, its changes in the order
/// of their key, then their scope.
fn pages(store: &Store) -> Result<Vec<SettingsPage>, StoreError> {
    let mut pages: BTreeMap<(i64, String), SettingsPage> = BTreeMap::new();
    for row in store.setting_lines()? {
        let Some(proposal) = row.proposal.as_ref() else {
            continue;
        };
        if proposal.state != ProposalState::Pending {
            continue;
        }
        let Some(key) = catalogue().key(&row.key) else {
            continue;
        };
        let direction = direction(key, &proposal.asked, &proposal.in_force);
        let reaches_new_commands =
            direction == SettingDirection::Looser && REACHING.contains(&key.section());
        let page = pages
            .entry((proposal.read_at, proposal.page_id.clone()))
            .or_insert_with(|| SettingsPage {
                page_id: proposal.page_id.clone(),
                read: proposal.read_number,
                read_at: to_time(proposal.read_at),
                changes: Vec::new(),
            });
        page.changes.push(PendingSetting {
            key: row.key.clone(),
            scope: row.scope.clone(),
            in_force: proposal.in_force.clone(),
            asked: proposal.asked.clone(),
            direction,
            reaches_new_commands,
        });
    }
    Ok(pages.into_values().collect())
}

/// `settings.pending`.
pub async fn pending(
    shared: &Arc<Shared>,
    params: &Map<String, Value>,
) -> Result<Map<String, Value>, Box<ProtocolError>> {
    let _: SettingsPendingParams = parse_params(params)?;
    let pages = shared
        .with_store(|store| pages(store))
        .await
        .map_err(internal)?
        .map_err(store_error)?;
    to_map(&SettingsPendingResult { pages })
}

fn page_gone() -> Box<ProtocolError> {
    error::error(
        "not_found",
        "That settings page no longer waits for you.",
        Some("/params/page_id"),
        json!({"resource": "settings_change"}),
    )
}

/// The root ID a page's approval registers a folder under: drawn from the page and the folder's
/// name, so the challenge and the decision fingerprint the same record, and new for every page.
fn page_root_id(page_id: &str, folder: &str, read_at: i64) -> String {
    let digest = overcoil_store::crypto::hmac_sha256(page_id.as_bytes(), folder.as_bytes());
    let mut random = [0u8; 10];
    random.copy_from_slice(&digest[..10]);
    crate::ids::encode("root_", read_at, &random)
}

/// The records a folder's or client's change appends when its page is approved: the decisions
/// the app makes for them (`spec/policy/decisions.md`, roots and enrollment). A new folder's
/// `root_registration`, checked as `decision.register_root` checks one and never creating its
/// folder; the `revocation` of a removed folder's registration or of a disconnected client's
/// enrollment, which stops the flows it started as Disconnect does by default; and for a
/// capabilities list, the `revocation` of each grant it leaves out, then a `capability_grant`
/// for each capability it adds, each checked as `decision.withdraw_capability` and
/// `decision.grant_capability` check theirs.
fn records_change(
    store: &Store,
    records: &[ChainRecord],
    page_id: &str,
    row: &SettingLine,
    proposal: &Proposal,
    places: &Places,
) -> Result<Vec<Payload>, Box<ProtocolError>> {
    let chain = ChainView::new(records);
    let enrolled = |name: &str| {
        chain
            .enrolled()
            .into_iter()
            .find(|enrollment| enrollment.payload.name == name)
            .ok_or_else(page_gone)
    };
    let revocation = |subject, principal_id: Option<String>, root_id: Option<String>| {
        Payload::Revocation(Revocation {
            capability: None,
            command_id: None,
            generation: None,
            output_folder_id: None,
            principal_id,
            root_id,
            running_flows: None,
            schedule_id: None,
            subject,
        })
    };
    match (row.key.as_str(), target_of(&row.scope)) {
        ("path", Target::Folder(name)) => {
            let Value::String(path) = &proposal.asked else {
                return Err(page_gone());
            };
            let root_id = page_root_id(page_id, &name, proposal.read_at);
            let used = records.iter().any(|record| {
                matches!(&record.payload, Payload::RootRegistration(root) if root.root_id == root_id)
            });
            if used {
                return Err(page_gone());
            }
            let decision = RootDecision {
                name,
                path: expand_home(path, places.home.as_deref()),
                create: false,
            };
            let (registration, _) = crate::roots::build_registration(
                store,
                &places.support,
                &decision,
                "/params/page_id",
                &root_id,
            )?;
            Ok(vec![Payload::RootRegistration(registration)])
        }
        ("registered", Target::Folder(name)) => {
            let root = chain
                .roots()
                .into_iter()
                .find(|root| root.payload.name == name)
                .ok_or_else(page_gone)?;
            Ok(vec![revocation(
                RevocationSubject::RootRegistration,
                None,
                Some(root.payload.root_id),
            )])
        }
        ("connected", Target::Client(name)) => {
            let enrollment = enrolled(&name)?;
            Ok(vec![revocation(
                RevocationSubject::ClientEnrollment,
                Some(enrollment.payload.principal_id),
                None,
            )])
        }
        ("capabilities", Target::Client(name)) => {
            let enrollment = enrolled(&name)?;
            let principal_id = enrollment.payload.principal_id;
            let asked: Vec<Capability> =
                serde_json::from_value(proposal.asked.clone()).map_err(|_| page_gone())?;
            let held = chain
                .capabilities_in_force(&principal_id)
                .unwrap_or_default();
            let request = store.enrollment_of(&principal_id).map_err(store_error)?;
            let mut payloads = Vec::new();
            for removed in held.iter().filter(|held| !asked.contains(held)) {
                payloads.push(crate::grants::check(
                    crate::grants::Decision::Withdraw,
                    records,
                    request.as_ref(),
                    &principal_id,
                    *removed,
                )?);
            }
            for added in asked.iter().filter(|asked| !held.contains(asked)) {
                payloads.push(crate::grants::check(
                    crate::grants::Decision::Grant,
                    records,
                    request.as_ref(),
                    &principal_id,
                    *added,
                )?);
            }
            Ok(payloads)
        }
        _ => Err(page_gone()),
    }
}

/// The records approving `page_id` would append, in the page's order: for each pending change,
/// still judged against the value in force it shows, its `setting_change`, or for a folder's or
/// client's change the records [`records_change`] gives; otherwise the page is gone.
fn page_records(
    store: &Store,
    page_id: &str,
    places: &Places,
) -> Result<Vec<Payload>, Box<ProtocolError>> {
    let recorded = recorded_checked(store).map_err(store_error)?;
    let chain_records = store.records().map_err(store_error)?;
    let mut records = Vec::new();
    for row in store.setting_lines().map_err(store_error)? {
        let Some(proposal) = row.proposal.as_ref() else {
            continue;
        };
        if proposal.state != ProposalState::Pending || proposal.page_id != page_id {
            continue;
        }
        let key = catalogue()
            .key(&row.key)
            .filter(|key| judged(key))
            .ok_or_else(page_gone)?;
        let target = target_of(&row.scope);
        let in_force = safety_in_force(key, &target, &recorded).map(|value| value.to_json());
        if decided_by_records(key) {
            if in_force.unwrap_or(Value::Null) != proposal.in_force {
                return Err(page_gone());
            }
            records.extend(records_change(
                store,
                &chain_records,
                page_id,
                &row,
                proposal,
                places,
            )?);
            continue;
        }
        if in_force.as_ref() != Some(&proposal.in_force) {
            return Err(page_gone());
        }
        let generation = match &target {
            Target::Command(command_id)
                if direction(key, &proposal.asked, &proposal.in_force)
                    == SettingDirection::Looser =>
            {
                Some(generation(store, command_id).map_err(store_error)?)
            }
            _ => None,
        };
        records.push(Payload::SettingChange(SettingChange {
            generation,
            key: row.key.clone(),
            page_id: Some(page_id.to_owned()),
            previous: proposal.in_force.clone(),
            read: proposal.read_number,
            scope: row.scope.clone(),
            value: proposal.asked.clone(),
        }));
    }
    if records.is_empty() {
        return Err(page_gone());
    }
    Ok(records)
}

/// What an approval's records change beyond the values in force, which the runtime acts on once
/// they commit: the roots it serves, the sessions of each client it disconnected, and the
/// subscriptions a withdrawn grant read through.
#[derive(Debug, Default)]
struct Aftermath {
    roots: bool,
    disconnected: Vec<String>,
    withdrawn: bool,
}

impl Aftermath {
    fn of(records: &[Payload]) -> Self {
        let mut aftermath = Self::default();
        for record in records {
            match record {
                Payload::RootRegistration(_) => aftermath.roots = true,
                Payload::Revocation(revocation) => match revocation.subject {
                    RevocationSubject::RootRegistration => aftermath.roots = true,
                    RevocationSubject::ClientEnrollment => {
                        aftermath
                            .disconnected
                            .extend(revocation.principal_id.clone());
                    }
                    RevocationSubject::CapabilityGrant => aftermath.withdrawn = true,
                    _ => {}
                },
                _ => {}
            }
        }
        aftermath
    }

    async fn follow(self, shared: &Arc<Shared>) {
        if self.roots {
            crate::roots::serve_roots(shared).await;
        }
        for principal_id in &self.disconnected {
            shared.close_principal_sessions(principal_id).await;
        }
        if self.withdrawn {
            shared
                .grant_withdrawals
                .send_modify(|version| *version = version.wrapping_add(1));
        }
    }
}

fn payload_map(payload: &Payload) -> Result<Map<String, Value>, Box<ProtocolError>> {
    match serde_json::to_value(payload) {
        Ok(Value::Object(map)) => Ok(map),
        _ => Err(internal(
            "a setting_change that isn\u{2019}t an object".to_owned(),
        )),
    }
}

/// `decision.challenge` for a settings page: the records its approval would append now, and a
/// challenge bound to the fingerprint of their array.
pub async fn challenge(
    shared: &Arc<Shared>,
    page_id: String,
    value: String,
    now: i64,
) -> Result<Map<String, Value>, Box<ProtocolError>> {
    let places = Places::of(shared);
    shared
        .with_store(move |store| {
            let records = page_records(store, &page_id, &places)?;
            let fingerprint = crate::presence::decisions_fingerprint(&records);
            let expires_at = crate::presence_settings::challenge_expiry(store, now)?;
            store
                .issue_challenge(&ChallengeRow {
                    challenge: value.clone(),
                    decision_fingerprint: fingerprint.clone(),
                    issued_at: now,
                    expires_at,
                    consumed: false,
                    run_id: None,
                })
                .map_err(store_error)?;
            let changes = records
                .iter()
                .map(payload_map)
                .collect::<Result<Vec<_>, _>>()?;
            to_map(&DecisionChallengeResult {
                challenge: PresenceChallenge {
                    presence_assertion: PRESENCE_ASSERTION_VERSION,
                    challenge: value,
                    decision_fingerprint: fingerprint,
                    issued_at: to_time(now),
                    expires_at: to_time(expires_at),
                },
                payload: None,
                readmissions: None,
                child_admissions: None,
                reacknowledgments: None,
                setting_changes: Some(changes),
            })
        })
        .await
        .map_err(internal)?
}

/// `decision.settings`: approving appends the page's records with presence, consuming its
/// challenge, and moves its rows to `approved`; declining moves them to `declined` with the note.
pub async fn decide(
    shared: &Arc<Shared>,
    params: &Map<String, Value>,
) -> Result<Map<String, Value>, Box<ProtocolError>> {
    let params: DecisionSettingsParams = parse_params(params)?;
    if let Some(note) = &params.note
        && (note.is_empty() || note.len() > overcoil_protocol::decisions::MAX_NOTE_BYTES)
    {
        return Err(crate::decisions::invalid(
            "/params/note",
            "A note is between 1 and 16,384 bytes.",
        ));
    }
    if params.answer == SettingsAnswer::Approve && params.note.is_some() {
        return Err(crate::decisions::invalid(
            "/params/note",
            "Only a decline carries a note.",
        ));
    }
    let now = shared.now_ms();
    let owner = Arc::clone(shared);
    let places = Places::of(shared);
    let paths = shared.paths.clone();
    let problem_keep_days = shared.settings.problems_keep_days();
    let (result, aftermath) = shared
        .with_store(move |store| {
            let page_id = params.page_id.clone();
            match params.answer {
                SettingsAnswer::Decline => {
                    if params.presence.is_some() {
                        // An assertion carried anyway is checked and consumed with nothing else.
                        return Err(crate::decisions::invalid(
                            "/params/presence",
                            "Declining a settings page carries no presence.",
                        ));
                    }
                    if !store
                        .decline_settings(&page_id, params.note.as_deref(), now)
                        .map_err(store_error)?
                    {
                        return Err(page_gone());
                    }
                    Ok((
                        DecisionSettingsResult {
                            page_id,
                            state: SettingsDecided::Declined,
                            decided_at: to_time(now),
                            seqs: Vec::new(),
                        },
                        Aftermath::default(),
                    ))
                }
                SettingsAnswer::Approve => {
                    let records = page_records(store, &page_id, &places)?;
                    let aftermath = Aftermath::of(&records);
                    let challenge = checked_presence(
                        &owner,
                        store,
                        true,
                        params.presence.as_ref(),
                        &crate::presence::decisions_fingerprint(&records),
                        now,
                    )?;
                    let (rescan, sweep) = (rescans(&records), sweeps(&records));
                    let appended = store
                        .approve_settings(&page_id, records, challenge.as_deref(), now)
                        .map_err(|failure| match failure {
                            StoreError::SettingsPageNotPending { .. } => page_gone(),
                            other => store_error(other),
                        })?;
                    invalidate_after(&owner, store, now);
                    if rescan {
                        owner.watching.mark(false);
                    }
                    // What the recorded limits no longer cover goes now, and only now that their
                    // record exists, rather than at the next finish.
                    if sweep {
                        crate::retention::sweep_now(
                            store,
                            &paths,
                            now,
                            problem_keep_days,
                            &owner.log,
                        );
                    }
                    Ok((
                        DecisionSettingsResult {
                            page_id,
                            state: SettingsDecided::Approved,
                            decided_at: to_time(now),
                            seqs: appended.iter().map(|record| record.seq).collect(),
                        },
                        aftermath,
                    ))
                }
            }
        })
        .await
        .map_err(internal)??;
    aftermath.follow(shared).await;
    if result.state == SettingsDecided::Approved {
        // The values in force changed, so the file's lines are checked against them again.
        super::reload(shared).await;
    }
    to_map(&result)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::settings_file::resolve::resolve;

    /// The chain's standing for a test: the folder `Work` registered, the client `codex`
    /// connected holding two capabilities, one of them granted apart.
    fn known() -> Known {
        let mut safety = Recorded::new();
        let work = Target::Folder("Work".to_owned());
        let codex = Target::Client("codex".to_owned());
        safety.insert(
            ("path".to_owned(), work.clone()),
            SettingValue::Text("/Users/someone/Work".to_owned()),
        );
        safety.insert(("registered".to_owned(), work), SettingValue::Bool(true));
        safety.insert(
            ("connected".to_owned(), codex.clone()),
            SettingValue::Bool(true),
        );
        safety.insert(
            ("capabilities".to_owned(), codex),
            SettingValue::List(vec![
                "catalogue.read".to_owned(),
                "runs.without_approval".to_owned(),
            ]),
        );
        Known {
            folders: ["Work".to_owned()].into(),
            clients: ["codex".to_owned()].into(),
            safety,
            home: Some(PathBuf::from("/Users/someone")),
            changeable: [(
                "codex".to_owned(),
                Changeable {
                    grantable: ["runs.observe_scheduled".to_owned()].into(),
                    withdrawable: ["runs.without_approval".to_owned()].into(),
                },
            )]
            .into(),
            ..Known::default()
        }
    }

    /// The changes one read of `text` proposes, by key, with the value in force each is judged
    /// against, and how many records it appends at once.
    fn proposed(text: &str) -> (Vec<(String, Value)>, usize) {
        let known = known();
        let read = resolve(text.as_bytes(), &known, None).unwrap();
        assert_eq!(read.problems, Vec::new(), "{text}");
        let judgement = judge(
            &read,
            &BTreeSet::new(),
            1,
            0,
            &[],
            &known.safety,
            &mut || "set_01j8x3n1b3c5d7e9f1g3h5j7k9".to_owned(),
        );
        let proposals = judgement
            .rows
            .iter()
            .filter_map(|row| {
                let proposal = row.proposal.as_ref()?;
                Some((row.key.clone(), proposal.in_force.clone()))
            })
            .collect();
        (proposals, judgement.records.len())
    }

    /// Every change to a folder or a client waits for the person and records nothing at once; a
    /// line stating what is in force, a list in another order included, asks nothing.
    #[test]
    fn a_folder_or_client_change_always_waits() {
        assert_eq!(
            proposed(
                "folders:\n  Work:\n    path: \"~/Work\"\n    registered: true\n\
                 clients:\n  codex:\n    connected: true\n\
                 \x20   capabilities: [runs.without_approval, catalogue.read]\n"
            ),
            (Vec::new(), 0)
        );
        assert_eq!(
            proposed(
                "folders:\n  Work:\n    registered: false\n  New:\n    path: /opt/new\n\
                 clients:\n  codex:\n    capabilities: [catalogue.read]\n"
            ),
            (
                vec![
                    (
                        "capabilities".to_owned(),
                        json!(["catalogue.read", "runs.without_approval"])
                    ),
                    ("path".to_owned(), Value::Null),
                    ("registered".to_owned(), json!(true)),
                ],
                0
            )
        );
    }

    /// An entry that also removes its folder or disconnects its client asks for nothing else.
    #[test]
    fn removing_or_disconnecting_asks_for_nothing_else() {
        assert_eq!(
            proposed("folders:\n  New:\n    path: /opt/new\n    registered: false\n"),
            (Vec::new(), 0)
        );
        assert_eq!(
            proposed(
                "clients:\n  codex:\n    connected: false\n    capabilities: [catalogue.read]\n"
            ),
            (vec![("connected".to_owned(), json!(true))], 0)
        );
    }
}
