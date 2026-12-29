//! The executor: takes queued runs through the dispatch boundary, spawns the ones that pass,
//! records what the process does, stops its process group when the run is cancelled or times
//! out, and settles the run.

use std::fs;
use std::io;
use std::os::unix::fs::DirBuilderExt;
use std::sync::atomic::Ordering;
use std::sync::{Arc, PoisonError};
use std::time::Duration;

use serde_json::json;
use tokio::sync::{mpsc, watch};

use std::collections::{BTreeSet, HashMap};

use overcoil_catalogue::Catalogue;
use overcoil_engine::artifacts::Entry;
use overcoil_engine::bash;
use overcoil_engine::bind::{Bound, Value as InputValue};
use overcoil_engine::capture::{Piece, Stream};
use overcoil_engine::environment::{
    self, Baseline, Granted, Grants, INVOCATION_LIMIT, Placement, RunBindings, Version2Bindings,
};
use overcoil_engine::inputs;
use overcoil_engine::process::{self, Event, Invocation, Stopped, Supervision};
use overcoil_engine::redact::Redaction;
use overcoil_engine::result::Reading;
use overcoil_engine::scratch;
use overcoil_format::Runner;
use overcoil_protocol::envelope::ProtocolError;
use overcoil_protocol::ops::WhenARunFinishes;
use overcoil_store::chain::{ChainRecord, Integrity};
use overcoil_store::flows::StoppedBy;
use overcoil_store::invocation::{ConfirmationState, EligibilityBasis, Responsibility};
use overcoil_store::open::Store;
use overcoil_store::profiles::ProfileRow;
use overcoil_store::runs::{
    self, Dispatch, DispatchDecision, DispatchFacts, DispatchOutcome, Finish, OutputRow, QueuedRun,
    RunRow, StreamCapture,
};

use crate::artifacts;
use crate::confirmations;
use crate::error;
use crate::flows;
use crate::gates::{self, Facts, Prepared};
use crate::notifications;
use crate::platform;
use crate::restart::RunPoint;
use crate::results;
use crate::retention;
use crate::runtime_log::{DispatchWork, Failure, Housekeeping, RunPart};
use crate::scheduler;
use crate::secrets;
use crate::server::Shared;
use crate::state;

/// Waits for work and attempts the queued runs in the order they were recorded, outside flows and
/// flows' step runs alike, so the running limit's places go oldest first (`Places`). Once a
/// second it also ends the confirmations that can no longer be used, so an unanswered one expires
/// on the runtime's own clock (`spec/policy/decisions.md`).
pub async fn run_loop(shared: Arc<Shared>, mut stop: watch::Receiver<bool>) {
    loop {
        attempt_queued(&shared).await;
        if !shared.is_draining() {
            crate::verification::sweep(&shared).await;
        }
        tokio::select! {
            _ = shared.executor.notified() => {}
            _ = tokio::time::sleep(confirmations::SETTLE_INTERVAL) => {
                if let Err(error) = confirmations::settle_now(&shared).await {
                    eprintln!("overcoil-runtime: ending unusable confirmations failed: {error}");
                    shared
                        .log
                        .failed(Failure::Housekeeping(Housekeeping::UnusableConfirmations));
                }
                crate::typed::prune_now(&shared).await;
            }
            _ = stop.changed() => return,
        }
        let now = shared.now_ms();
        let last = shared.retention_ran_at.load(Ordering::SeqCst);
        if now.saturating_sub(last) >= retention::INTERVAL_MS {
            let held = Arc::clone(&shared);
            if let Err(error) = shared
                .with_store(move |store| sweep(&held, store, now))
                .await
            {
                eprintln!("overcoil-runtime: the retention job failed: {error}");
                shared
                    .log
                    .failed(Failure::Housekeeping(Housekeeping::Retention));
            }
        }
    }
}

/// Runs the retention job with the store held, and records when it ran.
fn sweep(shared: &Shared, store: &mut Store, now: i64) {
    shared.retention_ran_at.store(now, Ordering::SeqCst);
    retention::sweep_now(
        store,
        &shared.paths,
        now,
        shared.settings.problems_keep_days(),
        &shared.log,
    );
}

async fn attempt_queued(shared: &Arc<Shared>) {
    // A drained runtime starts nothing; what is queued is settled at the next start. A drain
    // answered while a pass is under way is met at each run's boundary instead (`decide`).
    if shared.is_draining() {
        return;
    }
    // Held while the queue is attempted, so no dispatch falls between the claims of one
    // evaluation: every occurrence due at one instant meets the queue as the evaluation left it
    // (`spec/scheduling/occurrences.md`).
    let _scheduler = shared.scheduler.lock().await;
    let Ok(Ok(queued)) = shared.with_store(|store| store.queued_runs()).await else {
        return;
    };
    // Runs outside flows and flows' step runs meet the running limit in the order they were
    // recorded, and a poll's later attempt by when it was claimed, so a place a run frees goes to
    // the oldest run waiting for one, whichever path takes it to its boundary
    // (`spec/storage/transactions.md`, dispatch). A flow's run and a
    // service's take no place, so they are still attempted after a run ahead of them waits for
    // one, and a run that waits behind a run of its command or for an `exclusive` name held ahead
    // of it holds up no other run, whether or not a place is free.
    let mut places = Places::in_order(&queued);
    let mut views = crate::flows::Views::default();
    for run in queued {
        // A step run passes its flow's own boundary, which reads its flow's rows.
        if let Some(step_run) = &run.step_run {
            crate::flows::dispatch_in_order(shared, step_run, &mut views, &mut places).await;
            continue;
        }
        let run_id = run.run_id;
        // A flow's run passes its own boundary, which captures what its steps run.
        if crate::flows::is_requested_flow(shared, &run_id) {
            if let Err(error) = crate::flows::dispatch_flow(shared, &run_id).await {
                eprintln!("overcoil-runtime: dispatching flow {run_id} failed: {error}");
                shared.log.failed(Failure::Dispatch(DispatchWork::Flow));
            }
            continue;
        }
        if places.yields(&run_id) {
            continue;
        }
        match dispatch(shared, run_id.clone()).await {
            Ok((DispatchOutcome::Dispatched, _, Some((stop_grace, prepared, bound)))) => {
                tokio::spawn(execute(
                    Arc::clone(shared),
                    run_id,
                    prepared,
                    bound,
                    stop_grace,
                ));
            }
            Ok((DispatchOutcome::Waiting, Some(Waited::GlobalSlot), _)) => places.waits(&run_id),
            _ => {}
        }
    }
    // Each running flow's coordinator moves on from what its rows now say, in the same hold, so
    // its steps meet the queue as this attempt left it; a step run it claims now was recorded
    // after every run this attempt read.
    crate::flows::evaluate(shared, &mut places).await;
}

/// One attempt's order over the running limit's places: the queued runs in the order they were
/// recorded, a poll's later attempt by when it was claimed (`Store::queued_runs`), so once a run
/// waits for a place, no run recorded after it takes one in that attempt,
/// even when a run ends while the attempt goes on. A run that takes no place, a flow's or a
/// service's, never yields.
#[derive(Debug, Default)]
pub(crate) struct Places {
    /// Each run the attempt read in `queued`, by run ID, at its place in the order.
    positions: HashMap<String, usize>,
    /// The place in the order of the earliest run that waited for a place.
    waiting: Option<usize>,
}

impl Places {
    /// The order of `queued`, as `Store::queued_runs` lists it.
    pub(crate) fn in_order(queued: &[QueuedRun]) -> Self {
        Self {
            positions: queued
                .iter()
                .enumerate()
                .map(|(position, run)| (run.run_id.clone(), position))
                .collect(),
            waiting: None,
        }
    }

    /// Whether the run must leave a place to a run recorded before it that waits for one. A run
    /// the attempt didn't read in `queued`, or a poll's attempt it didn't, was recorded after
    /// every one it did.
    pub(crate) fn yields(&self, run_id: &str) -> bool {
        self.waiting.is_some_and(|waiting| {
            self.positions
                .get(run_id)
                .is_none_or(|&position| position > waiting)
        })
    }

    /// The run waited for a place.
    pub(crate) fn waits(&mut self, run_id: &str) {
        let position = self.positions.get(run_id).copied().unwrap_or(usize::MAX);
        self.waiting = Some(
            self.waiting
                .map_or(position, |waiting| waiting.min(position)),
        );
    }
}

/// The notices a run's end calls for (`ARCHITECTURE.md` §9.5). Any run whose result flags findings is
/// its command's findings item, and one whose valid result doesn't clears it. For a scheduled
/// run: one that failed, timed out, ended unknown or was refused, or whose routine reported a
/// failed or unfinished task, is its command's failure item; an occurrence blocked for review is
/// its command's blocked item. Any later run of the command that succeeded with its task neither
/// failed nor unfinished clears the failure item, whoever started it, but a verification's run,
/// which only the examples sheet reports; a scheduled run that reached its boundary clears the
/// blocked item. Last, a run posts the finish notification when it passed its boundary and
/// reached an end that `notifications.when_a_run_finishes`, in force for its command, folder,
/// client and schedule, asks to hear about, unless this end posted the findings or failure
/// notice, which says more. A run cancelled
/// before it started, an occurrence blocked at its boundary included, posts no finish
/// notification, as a rejected run doesn't, and neither does a verification's run, whose verdict
/// the examples sheet reports (`spec/design/core-screens.md`, Notifications). Nothing else posts.
///
/// Called in the hold on the store whose commit ended the run, and for the runs recovery found
/// interrupted at startup before anything is served, so a client that sees the run end finds its
/// notices posted, and the finish setting is read as it stood when the run ended.
pub(crate) fn notify_ended(shared: &Shared, store: &Store, run_id: &str) {
    let read = || {
        let Some(run) = store.run(run_id)? else {
            return Ok(None);
        };
        let stored = store.run_result(run_id)?;
        let step = store.step_parent(run_id)?.is_some();
        Ok::<_, overcoil_store::chain::StoreError>(Some((run, stored, step)))
    };
    let Ok(Some((run, stored, step))) = read() else {
        return;
    };
    // The client's name comes from the chain, read only when a client requested the run.
    let records = if run.principal_id.is_some() {
        store.records().unwrap_or_default()
    } else {
        Vec::new()
    };
    let scope = crate::settings_file::RunScope::of(&run, &shared.roots(), &records);
    let finishes = shared.settings.when_a_run_finishes_for(&scope);
    let catalogue = shared.catalogue();
    let title = catalogue
        .by_id(&run.command_id)
        .first()
        .and_then(|entry| entry.title.clone().or_else(|| entry.name.clone()))
        .unwrap_or_else(|| run.name.clone());
    let label = crate::flows::person::run_label(store, &run).unwrap_or_default();
    // Findings are any run's, scheduled or not: a run whose result was read flags them or
    // clears them (`spec/results/result-file.md`, Flagged findings).
    let mut said_more = false;
    if let Some(row) = &stored {
        let item = notifications::findings_item(&run.command_id);
        match results::stored(row).0 {
            Some(result) if result.flags_findings() => {
                said_more |= shared.notified.post_once(
                    shared.notifier.as_ref(),
                    &notifications::findings(
                        &run.command_id,
                        &run.run_id,
                        &title,
                        label.as_deref(),
                    ),
                );
            }
            Some(_) => shared.notified.clear(shared.notifier.as_ref(), &item),
            None => {}
        }
    }
    if run.schedule_id.is_some() {
        said_more |= notify_scheduled(shared, store, &run, &title, finishes);
    } else if run.verification_id.is_none()
        && run.state == "succeeded"
        && notifications::failure_reason(&run.state, run.result_status.as_deref(), None).is_none()
    {
        // A run started by anyone that succeeds shows the command works again, so a scheduled
        // failure stops standing (`spec/design/core-screens.md`, Notifications).
        shared.notified.clear(
            shared.notifier.as_ref(),
            &notifications::failures_item(&run.command_id),
        );
    }
    // A flow posts once, for its own run, never for a step's (`spec/design/core-screens.md`,
    // Notifications).
    let started = run.cancel_before_dispatch != Some(true);
    if started && !step && run.verification_id.is_none() && !said_more {
        let posts = match finishes {
            WhenARunFinishes::All => true,
            WhenARunFinishes::Failures => !ended_well(&run, stored.as_ref()),
            WhenARunFinishes::Never => false,
        };
        let words = notifications::finish_words(
            &run.state,
            run.result_file.as_deref(),
            run.result_status.as_deref(),
        );
        if let Some(words) = words.filter(|_| posts) {
            // A run that ended well carries the routine's summary; one that didn't is the
            // failure's notification, which says how it ended and no more.
            let summary = stored
                .as_ref()
                .filter(|_| ended_well(&run, stored.as_ref()))
                .and_then(|row| results::stored(row).0)
                .map(|result| result.summary);
            // No attention item: each finish notification replaces the last one for its command.
            shared.notifier.post(&notifications::finished(
                &run.command_id,
                &run.run_id,
                &title,
                label.as_deref(),
                &words,
                summary.as_deref(),
            ));
        }
    }
}

/// Whether a run that reached an end ended well (`spec/storage/settings-file.md`,
/// `notifications.when_a_run_finishes`): its process succeeded, its routine reported its task
/// neither incomplete nor failed, and its result file is neither unreadable nor missing where
/// one is required, which the stored result's error diagnostics say.
fn ended_well(run: &RunRow, stored: Option<&overcoil_store::runs::StoredResult>) -> bool {
    let result_failed = stored.is_some_and(|row| {
        results::stored(row)
            .1
            .iter()
            .any(|diagnostic| diagnostic.severity == overcoil_format::Severity::Error)
    });
    run.state == "succeeded"
        && !matches!(run.result_status.as_deref(), Some("incomplete" | "failed"))
        && run.result_file.as_deref() != Some("invalid")
        && !result_failed
}

/// The schedule items a scheduled run's end opens or clears; true when the end is the failure
/// notice's, posted now or already open, so no finish notification repeats it. The failure
/// notice posts as `notifications.when_a_run_finishes` lets a failure post, and the notice of an
/// occurrence blocked for review as `notifications.when_something_needs_you` says; either item
/// opens whatever the file says.
fn notify_scheduled(
    shared: &Shared,
    store: &Store,
    run: &RunRow,
    title: &str,
    finishes: WhenARunFinishes,
) -> bool {
    if run.state != "cancelled" {
        shared.notified.clear(
            shared.notifier.as_ref(),
            &notifications::blocked_item(&run.command_id),
        );
    }
    if run.state == "cancelled" {
        let needs_review = store
            .occurrence_reason_of(&run.run_id)
            .ok()
            .flatten()
            .is_some_and(|reason| reason == "needs_review");
        if needs_review {
            shared.notified.open_once(
                shared.notifier.as_ref(),
                &notifications::blocked_schedule(&run.command_id, title),
                shared.settings.when_something_needs_you(),
            );
        }
        return false;
    }
    let rejection_code = run
        .rejection_json
        .as_deref()
        .and_then(|json| serde_json::from_str::<serde_json::Value>(json).ok())
        .and_then(|error| {
            error
                .get("code")
                .and_then(|code| code.as_str())
                .map(str::to_owned)
        });
    match notifications::failure_reason(
        &run.state,
        run.result_status.as_deref(),
        rejection_code.as_deref(),
    ) {
        Some(reason) => {
            shared.notified.open_once(
                shared.notifier.as_ref(),
                &notifications::scheduled_failure(&run.command_id, &run.run_id, title, &reason),
                finishes != WhenARunFinishes::Never,
            );
            true
        }
        None => {
            if run.state == "succeeded" {
                shared.notified.clear(
                    shared.notifier.as_ref(),
                    &notifications::failures_item(&run.command_id),
                );
            }
            false
        }
    }
}

/// Both limits are read under the same store hold as a settings reload. The
/// outer request's identity only affects queueing. No step acquires its grants.
pub(crate) fn client_places(shared: &Shared, facts: &DispatchFacts) -> Option<(u64, u64)> {
    let (principal, count) = facts.client_slots.as_ref()?;
    let enrollment = crate::chain::ChainView::new(&facts.records).enrollment(principal)?;
    let limit = shared
        .settings
        .client_running_limit(&enrollment.payload.name)?;
    Some((*count, limit))
}

/// What a run that stays `queued` waits for: an `exclusive` name another run ahead of it holds,
/// whether or not a place is free, or else a place under the running limit, or else a place
/// under its client's own limit.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Waited {
    GlobalSlot,
    Exclusive,
    ClientSlot,
}

/// What a run that passed every gate waits for, if anything: an `exclusive` name another run
/// ahead of it holds comes first, as a step run's wait does (`flows::decide_step`), so a run that
/// waits for one holds up no run recorded after it; then a place under the running limit; then,
/// for a run a client requested whose entry in the settings file sets its own
/// `runs.at_the_same_time`, a place under that limit, as `(running, limit)` of the client's runs.
/// A run that waits for its client's place holds up no run of another client.
fn wait_of(
    name_held: bool,
    running: u64,
    limit: u64,
    client: Option<(u64, u64)>,
) -> Option<Waited> {
    if name_held {
        Some(Waited::Exclusive)
    } else if running >= limit {
        Some(Waited::GlobalSlot)
    } else if client.is_some_and(|(running, limit)| running >= limit) {
        Some(Waited::ClientSlot)
    } else {
        None
    }
}

/// What a decision hands back beside it: the preparation a dispatched run spawns with, so the
/// spawn uses exactly what the boundary authorized, or what a run that waits waits for.
enum Decided {
    Prepared(Box<(Prepared, Bound)>),
    Waits(Waited),
    Nothing,
}

/// The transaction's outcome, what a waiting run waits for, and the stop grace and preparation a
/// dispatched run spawns with.
type Dispatched = (
    DispatchOutcome,
    Option<Waited>,
    Option<(Duration, Prepared, Bound)>,
);

/// The dispatch transaction with the runtime's decision inside it.
async fn dispatch(shared: &Arc<Shared>, run_id: String) -> Result<Dispatched, String> {
    let decide_with = Arc::clone(shared);
    let id = run_id.clone();
    let at = shared.now_ms();
    shared
        .with_store(move |store| {
            let mut prepared = None;
            let mut waited = None;
            let outcome = store.dispatch_run(
                &id,
                at,
                |facts| {
                    let (decision, decided) = decide(&decide_with, facts, at);
                    match decided {
                        Decided::Prepared(boxed) => prepared = Some(*boxed),
                        Decided::Waits(wait) => waited = Some(wait),
                        Decided::Nothing => {}
                    }
                    decision
                },
                &mut runs::never,
            );
            // A run the boundary refused or blocked ended in that commit: its notices go in the
            // same hold, before any client can see it end.
            if matches!(
                outcome,
                Ok(DispatchOutcome::Refused | DispatchOutcome::Blocked)
            ) {
                notify_ended(&decide_with, store, &id);
            }
            if matches!(outcome, Ok(DispatchOutcome::Dispatched)) {
                // Registered inside the same hold on the store as the dispatch commit, so a
                // cancellation that finds the run past the boundary also finds its request.
                decide_with
                    .stops
                    .lock()
                    .unwrap_or_else(PoisonError::into_inner)
                    .insert(id.clone(), watch::channel(false).0);
            }
            let prepared = prepared
                .map(|(prepared, bound)| (stop_grace(&decide_with, &prepared), prepared, bound));
            outcome
                .map(|outcome| (outcome, waited, prepared))
                .map_err(|e| e.to_string())
        })
        .await?
}

/// How long a run prepared as `prepared` has between the request to end and the forced end: a
/// service's own `stop_grace_seconds`, and `runs.stop_grace_seconds` in force for its command for
/// every other run (`spec/environment/baseline.md`, Stopping a run). Read in the hold on the store
/// its dispatch commits in, so a later edit of the settings file changes only later runs.
pub(crate) fn stop_grace(shared: &Shared, prepared: &Prepared) -> Duration {
    prepared
        .version_2
        .as_ref()
        .and_then(|version_2| version_2.service.as_ref())
        .map_or_else(
            || shared.settings.stop_grace(&prepared.command.frontmatter.id),
            |service| Duration::from_secs(u64::from(service.stop_grace_seconds)),
        )
}

pub(crate) fn held_bound(shared: &Shared, run_id: &str) -> Option<Bound> {
    shared
        .preparations
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .get(run_id)
        .cloned()
}

/// Records what a run just decided was requested on, for its boundary: nothing between the two
/// moves it from its approval to running without one, or back. What is held for a run whose
/// inputs are gone goes with this.
pub(crate) fn hold_basis(shared: &Shared, run_id: &str, without_approval: bool) {
    let waits = |run_id: &String| {
        shared
            .preparations
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .contains_key(run_id)
            || shared
                .flow_inputs
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .contains_key(run_id)
    };
    let mut held = shared
        .queued_on
        .lock()
        .unwrap_or_else(PoisonError::into_inner);
    held.retain(|run_id, _| waits(run_id));
    held.insert(
        run_id.to_owned(),
        if without_approval {
            EligibilityBasis::Ordinary
        } else {
            EligibilityBasis::Admitted
        },
    );
}

/// What a run was requested on ([`hold_basis`]); none for one no request decided.
pub(crate) fn held_basis(shared: &Shared, run_id: &str) -> Option<EligibilityBasis> {
    shared
        .queued_on
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .get(run_id)
        .copied()
}

/// Why the boundary did not authorize the run: a refusal with the state the run's pending
/// confirmation ends in, or a cancellation.
pub(crate) enum Refused {
    Reject(Box<ProtocolError>, ConfirmationState),
    Cancel,
}

fn reject(error: Box<ProtocolError>) -> Refused {
    Refused::Reject(error, ConfirmationState::Invalidated)
}

/// The facts one run's preparation reads besides the run itself.
pub(crate) struct RunFacts<'a> {
    pub records: &'a [ChainRecord],
    pub integrity: Integrity,
    pub profiles: &'a [ProfileRow],
    pub active_runs: &'a [String],
    pub queued: u64,
    /// Every command the Raycast export manifest has a row for.
    pub exported: &'a std::collections::BTreeSet<String>,
    /// Every command a Stream Deck key record names.
    pub keyed: &'a std::collections::BTreeSet<String>,
    /// Every command and full-file revision a rejection note is on.
    pub declined: &'a std::collections::BTreeSet<(String, String)>,
}

/// Prepares a run again from current state, as its boundary does: its held inputs against the
/// catalogue's entry, and every gate in the registry's order up to the invocation gate. A
/// refusal by the caller gate for an enrollment that is no longer current is a cancellation.
pub(crate) fn evaluate_run(
    shared: &Shared,
    catalogue: &Catalogue,
    run: &RunRow,
    facts: &RunFacts<'_>,
    then: impl FnOnce(&Facts<'_>, &Prepared) -> Result<(), Refused>,
) -> Result<(Prepared, Bound), Refused> {
    let bound = held_bound(shared, &run.run_id).ok_or_else(|| {
        reject(error::simple(
            "confirmation_expired",
            "The preparation did not survive; request the run again.",
        ))
    })?;
    let entries = catalogue.by_id(&run.command_id);
    let Some(entry) = entries.first() else {
        return Err(reject(error::error(
            "command_unavailable",
            "The command is not in the catalogue.",
            None,
            json!({"reason": "missing"}),
        )));
    };
    let refs: Vec<&overcoil_catalogue::Entry> = entries.clone();
    let principal_id = run.requester().unwrap_or_default();
    let run_dir = shared.paths.run_dir_of(&run.run_id);
    let gate_facts = Facts {
        entry,
        conflict: &refs,
        records: facts.records,
        integrity: facts.integrity,
        principal_id,
        schedule_id: run.schedule_id.as_deref(),
        bound: &bound,
        active_runs: facts.active_runs,
        queued: facts.queued,
        commitment_key: &shared.commitment_key(),
        user: &shared.user,
        bash_dir: shared.bash_dir.as_deref(),
        profiles: facts.profiles,
        session: &shared.session,
        captured_digest: Some(&run.executable_digest),
        // Checked inside the transaction whose facts these are, so a grant switched off since
        // the request refuses the run here, before anything is read or spawned.
        full_disk_access: shared.access.check(),
        queue_limit: shared.limits.queued(),
        basis: held_basis(shared, &run.run_id),
        proposal: run.verification_proposal,
        step: None,
        run_dir: Some(&run_dir),
        unapproved: unapproved(shared, facts.exported, facts.keyed, facts.declined),
    };
    let prepared = gates::evaluate(&gate_facts).map_err(|error| {
        if gates::cancels_at_boundary(&error, facts.records, principal_id) {
            Refused::Cancel
        } else {
            reject(error)
        }
    })?;
    then(&gate_facts, &prepared)?;
    Ok((prepared, bound))
}

/// What a run without approval reads, when this runtime can start one.
pub(crate) fn unapproved<'a>(
    shared: &'a Shared,
    exported: &'a std::collections::BTreeSet<String>,
    keyed: &'a std::collections::BTreeSet<String>,
    declined: &'a std::collections::BTreeSet<(String, String)>,
) -> Option<crate::unapproved::Unapproved<'a>> {
    shared
        .unapproved
        .as_deref()
        .map(|starter| crate::unapproved::Unapproved {
            starter,
            exported,
            keyed,
            declined,
            settled: shared.settings.settled(),
        })
}

/// Every gate in the registry's order and then the boundary checks, from the transaction's facts.
fn prepare(
    shared: &Shared,
    catalogue: &Catalogue,
    facts: &DispatchFacts,
    now: i64,
) -> Result<(Prepared, Bound), Refused> {
    let run = &facts.run;
    evaluate_run(
        shared,
        catalogue,
        run,
        &RunFacts {
            records: &facts.records,
            integrity: facts.integrity,
            profiles: &facts.profiles,
            active_runs: &facts.active_runs,
            queued: facts.queued,
            exported: &facts.exported,
            keyed: &facts.keyed,
            declined: &facts.declined,
        },
        |gate_facts, prepared| {
            // The invocation gate: a covering scope, or a confirmation used in this transaction.
            if !prepared.covered {
                gates::confirmation(
                    facts.confirmation.as_ref(),
                    &run.run_id,
                    &prepared.fingerprint,
                    now,
                )
                .map_err(|refusal| Refused::Reject(refusal.error, refusal.end))?;
            }
            gates::boundary(gate_facts, &prepared.command.frontmatter.name).map_err(reject)?;
            gates::full_disk_access(prepared).map_err(reject)?;
            gates::volume(prepared).map_err(reject)
        },
    )
}

/// Re-evaluates every gate from the transaction's facts and decides.
fn decide(shared: &Shared, facts: &DispatchFacts, now: i64) -> (DispatchDecision, Decided) {
    // Read with the store held, as `decision.drain` sets it, so no run starts once the drain is
    // answered, whenever its pass began (`spec/policy/decisions.md`, draining), and as a stopping
    // runtime sets `shutting_down` before it stops the runs it dispatched.
    if shared.is_draining() || shared.shutting_down.load(Ordering::SeqCst) {
        return (DispatchDecision::Wait, Decided::Nothing);
    }
    // Read before the scheduled run's own facts, which read it again: an edit served between the
    // two blocks the occurrence for review there, and never leaves the gates to refuse the run.
    let catalogue = shared.catalogue();
    // A scheduled run's own facts come before every gate (`spec/scheduling/occurrences.md`).
    if let Some(occurrence) = &facts.occurrence
        && let Some((reason, cause)) = scheduler::boundary_block(
            shared,
            occurrence,
            facts,
            !facts.active_runs.is_empty()
                && !crate::chain::ChainView::new(&facts.records)
                    .parallel_runs(&facts.run.command_id),
            now,
        )
    {
        return (DispatchDecision::Block { reason, cause }, Decided::Nothing);
    }
    let (prepared, bound) = match prepare(shared, &catalogue, facts, now) {
        Ok(prepared) => prepared,
        // The caller gate cancels a scheduled run whose enablement no longer names the current
        // generation, and its occurrence needs review.
        Err(Refused::Cancel) if facts.occurrence.is_some() => {
            return (
                DispatchDecision::Block {
                    reason: "needs_review".to_owned(),
                    cause: Some("admission_superseded".to_owned()),
                },
                Decided::Nothing,
            );
        }
        Err(Refused::Cancel) => return (DispatchDecision::Cancel, Decided::Nothing),
        Err(Refused::Reject(error, confirmation)) => {
            if facts.occurrence.is_some()
                && let Some((reason, cause)) =
                    scheduler::changed_file_block(shared, &facts.run.run_id, &error)
            {
                return (DispatchDecision::Block { reason, cause }, Decided::Nothing);
            }
            return (
                DispatchDecision::Refuse {
                    error_json: serde_json::to_string(&error).unwrap_or_default(),
                    confirmation,
                },
                Decided::Nothing,
            );
        }
    };
    // A run waits behind any other run holding one of the `exclusive` names its command
    // declares, from any surface, a flow's step runs included (`spec/policy/flows.md`, conflicts
    // and `exclusive`), and for a place under the running limit.
    let exclusive = prepared
        .version_2
        .as_ref()
        .map(|version_2| version_2.exclusive.clone())
        .unwrap_or_default();
    let name_held = !crate::flows::exclusive::holders(&exclusive, &facts.others_ahead).is_empty();
    let client = client_places(shared, facts);
    if let Some(wait) = wait_of(name_held, facts.running, shared.run_places(), client) {
        return (DispatchDecision::Wait, Decided::Waits(wait));
    }
    let confirmation_id = if prepared.covered {
        None
    } else {
        facts
            .confirmation
            .as_ref()
            .map(|confirmation| confirmation.confirmation_id.clone())
    };
    let dispatch = Dispatch {
        fingerprint: prepared.fingerprint.clone(),
        decided_at: now,
        basis_json: serde_json::to_string(&prepared.invocation.basis).unwrap_or_default(),
        confirmation_id,
        invocation_json: serde_json::to_string(&prepared.invocation).unwrap_or_default(),
    };
    (
        DispatchDecision::Dispatch(dispatch),
        Decided::Prepared(Box::new((prepared, bound))),
    )
}

fn private_dir(path: &std::path::Path) -> io::Result<()> {
    match fs::DirBuilder::new()
        .recursive(true)
        .mode(0o700)
        .create(path)
    {
        Ok(()) => Ok(()),
        Err(source) if source.kind() == io::ErrorKind::AlreadyExists => Ok(()),
        Err(source) => Err(source),
    }
}

fn capture(summary: overcoil_engine::capture::Summary) -> StreamCapture {
    StreamCapture {
        captured_bytes: summary.captured_bytes,
        total_bytes: summary.total_bytes,
        truncated: summary.truncated,
    }
}

/// After the boundary: the run directory, the environment, the spawn, the output, the finish. Its
/// process group has `stop_grace`, captured at the dispatch, to end once asked.
pub(crate) async fn execute(
    shared: Arc<Shared>,
    run_id: String,
    prepared: Prepared,
    bound: Bound,
    stop_grace: Duration,
) {
    // Whether the command keeps metadata only is read once, as the run starts, so its output and
    // its finish follow the same setting (`spec/storage/retention.md`).
    let command_id = prepared.command.frontmatter.id.clone();
    let lookup = command_id.clone();
    let metadata_only = match shared
        .with_store(move |store| store.artifact_limits(&lookup))
        .await
    {
        Ok(Ok(limits)) => limits.metadata_only,
        // Unreadable settings keep nothing rather than more than the person allowed.
        _ => true,
    };
    let outcome = execute_inner(
        &shared,
        &run_id,
        &prepared,
        &bound,
        metadata_only,
        stop_grace,
    )
    .await;
    // A run the stopping runtime stopped records nothing more: it stays as the store last
    // recorded it, and the next start settles it as `interrupted_unknown`, as it settles a run
    // whose runtime was killed (`spec/environment/baseline.md`, Stopping a run). A process that
    // ended before the stop began keeps the outcome it had.
    if matches!(&outcome, Ok((outcome, ..)) if outcome.stopped == Some(Stopped::Shutdown)) {
        forget(&shared, &run_id);
        return;
    }
    // Whether the process ended on a signal a stopping system sends, with no stop of the run's
    // own begun: decided in the hold the finish commits in, against the runtime's stop.
    let ended_on_a_stop_signal =
        matches!(&outcome, Ok((outcome, ..)) if ended_from_outside(outcome));
    let ended_at = shared.now_ms();
    let mut finishing: Option<(Option<Reading>, i64, Vec<Entry>)> = None;
    // Whether a service's readiness timeout began the stop of its process, which then ends it
    // as a timeout does (`spec/results/flows.md`, readiness).
    let mut readiness_timed_out = false;
    let mut finish = match outcome {
        Ok((outcome, redaction, watched)) => {
            readiness_timed_out = watched.as_ref().is_some_and(|watched| watched.timed_out)
                && outcome.stopped == Some(Stopped::Cancelled);
            let succeeded = outcome.exit_code.is_some_and(|code| {
                prepared
                    .success_exit_codes
                    .iter()
                    .any(|ok| i64::from(*ok) == code)
            });
            // A stop that began before the process ended decides the state; a process that ended
            // first keeps the state its exit gives (`spec/environment/baseline.md`).
            let state = match outcome.stopped {
                Some(Stopped::Cancelled) if readiness_timed_out => "timed_out",
                Some(Stopped::Cancelled) => "cancelled",
                Some(Stopped::TimedOut) => "timed_out",
                // Returned above: the next start settles the run.
                Some(Stopped::Shutdown) => "interrupted_unknown",
                None if succeeded => "succeeded",
                None => "failed",
            };
            // The result file is read once, now that the process group is reaped, and never for
            // a process that did not start, which could have written nothing.
            let mut reading = if outcome.spawn_error.is_none() {
                Some(read_result(&shared, &run_id, &prepared, &redaction).await)
            } else {
                None
            };
            // A service that never became ready carries what its last check found.
            if let (Some(reading), Some(diagnostic)) = (
                reading.as_mut(),
                watched.and_then(|watched| watched.diagnostic),
            ) {
                reading.diagnostics.push(diagnostic);
            }
            let read_at = shared.now_ms();
            // The artifact directory is walked once, after the result file is read.
            let entries = if reading.is_some() {
                artifacts::walk(&shared.paths.run_dir_of(&run_id))
            } else {
                Vec::new()
            };
            finishing = Some((reading.clone(), read_at, entries));
            Finish {
                state: state.to_owned(),
                ended_at,
                exit_code: outcome.exit_code,
                signal: outcome.signal,
                spawn_error: outcome.spawn_error,
                duration_ms: Some(outcome.duration_ms),
                stdout: Some(capture(outcome.stdout)),
                stderr: Some(capture(outcome.stderr)),
                result_file: reading
                    .as_ref()
                    .map(|reading| reading.state.as_str().to_owned()),
                // The task outcome's status: for a command that declares outputs, `failed`
                // whenever none were accepted (`spec/results/result-file.md`).
                result_status: reading
                    .as_ref()
                    .and_then(Reading::task_status)
                    .map(|status| status.as_str().to_owned()),
                outputs_accepted: reading.as_ref().and_then(Reading::outputs_accepted),
                result: reading
                    .as_ref()
                    .map(|reading| results::record(reading, read_at)),
                reported: reading.as_ref().map(results::reported),
                rejection_json: None,
                artifacts: Vec::new(),
                metadata_only,
            }
        }
        Err(NoProcess::Rejected(error)) => Finish {
            state: "rejected".to_owned(),
            ended_at,
            exit_code: None,
            signal: None,
            spawn_error: None,
            duration_ms: None,
            stdout: None,
            stderr: None,
            result_file: None,
            result_status: None,
            outputs_accepted: None,
            result: None,
            reported: None,
            rejection_json: Some(serde_json::to_string(&error).unwrap_or_default()),
            artifacts: Vec::new(),
            metadata_only,
        },
        Err(NoProcess::Failed(detail)) => Finish {
            state: "failed".to_owned(),
            ended_at,
            exit_code: None,
            signal: None,
            spawn_error: Some(detail),
            duration_ms: Some(0),
            stdout: None,
            stderr: None,
            result_file: None,
            result_status: None,
            outputs_accepted: None,
            result: None,
            reported: None,
            rejection_json: None,
            artifacts: Vec::new(),
            metadata_only,
        },
    };
    let id = run_id.clone();
    let runs_dir = shared.paths.runs.clone();
    let run_dir = shared.paths.run_dir_of(&run_id);
    let now = shared.now_ms();
    // The command's state directory is measured once the process group is reaped, bounded, and
    // recorded before the run turns terminal; nothing in it is read.
    let measured = state::measure(&shared.paths.state_dir_of(&command_id), now);
    let held = Arc::clone(&shared);
    // One hold on the store from the finish commit to the retention job after it: the run's
    // change reaches watches only as the hold ends, and `run.status` reads the store, so a client
    // that sees the run end finds its directory trimmed, its notices posted and the job run.
    let ended = shared
        .with_store(move |store| {
            // Dropped in the hold the finish commits in, before a poll's next attempt can be
            // claimed and dispatched under the same run ID with a preparation and a stop of its
            // own.
            forget(&held, &id);
            // At a restart or a shutdown macOS signals every process as it asks the runtime to
            // stop, so a run's process can end on its own `SIGTERM` just before the runtime's
            // stop reaches it. A run that ended on such a signal, and whose end the runtime
            // hadn't recorded when its stop began, is left as a run the stop stopped: the next
            // start settles it `interrupted_unknown` (`spec/environment/baseline.md`, Stopping
            // a run). `Server::stop` sets the flag before it holds the store, so a finish that
            // reads it unset committed before the stop began.
            if ended_on_a_stop_signal && held.shutting_down.load(Ordering::SeqCst) {
                return;
            }
            let clock = held.clock.flow_clock();
            // Only the run's own timeout, or a service's readiness timeout, ends its process
            // `timed_out`; a step run gets it as `stopped_by` unless something stopped it first.
            let stopped = if readiness_timed_out {
                Some(StoppedBy::ReadinessTimeout)
            } else {
                (finish.state == "timed_out").then_some(StoppedBy::Timeout)
            };
            let mut next = match flows::attempts::step_end(store, &id, &mut finish, &clock) {
                Ok(next) => next,
                Err(error) => {
                    eprintln!("overcoil-runtime: reading the step of run {id} failed: {error}");
                    held.log.failed(Failure::Dispatch(DispatchWork::StepEnd));
                    return;
                }
            };
            // A poll's attempt its poll follows with another ends no run: nothing is admitted or
            // measured, and the attempt's result file and artifacts make way for the next one's
            // before the commit that parks it, so no next attempt finds them. A directory that
            // can't be cleared ends the poll instead, and nothing of it is admitted.
            if let Some(goes_on) =
                next.take_if(|next| matches!(next, flows::attempts::Next::PollGoesOn { .. }))
            {
                let cleared = match flows::attempts::clear_attempt(&run_dir) {
                    Ok(()) => true,
                    Err(error) => {
                        eprintln!(
                            "overcoil-runtime: removing {} before the next attempt failed: {error}",
                            run_dir.display()
                        );
                        finishing = None;
                        false
                    }
                };
                let decided = goes_on.once_cleared(cleared);
                if matches!(decided, flows::attempts::Next::PollGoesOn { .. }) {
                    match finish_step(store, &id, &finish, &decided, stopped, &clock) {
                        Ok(_) => held.waiter.nudge(),
                        Err(error) => {
                            eprintln!(
                                "overcoil-runtime: recording the end of run {id} failed: {error}"
                            );
                            held.log.failed(Failure::RunRecord(RunPart::End));
                        }
                    }
                    return;
                }
                next = Some(decided);
            }
            if let Err(error) = store.record_routine_state(&command_id, &measured) {
                eprintln!("overcoil-runtime: recording the state of {command_id} failed: {error}");
                held.log.failed(Failure::RunRecord(RunPart::State));
            }
            // Reclaim, then admit, with the store held so no other finish spends the same budget
            // (`spec/results/run-directories.md`, Admitting artifacts).
            if let Err(error) = artifacts::reclaim(store, &runs_dir, now, &mut |_| false) {
                eprintln!("overcoil-runtime: removing expired artifacts failed: {error}");
                held.log
                    .failed(Failure::Housekeeping(Housekeeping::ExpiredArtifacts));
            }
            let record = || {
                let mut kept = BTreeSet::new();
                if let Some((reading, read_at, entries)) = finishing {
                    let admitted =
                        artifacts::admit(store, &command_id, metadata_only, entries, now)?;
                    if let Some(mut reading) = reading {
                        // The directory's diagnostics travel with the result file's.
                        reading.diagnostics.extend(admitted.diagnostics);
                        finish.result = Some(results::record(&reading, read_at));
                    }
                    finish.artifacts = admitted.rows;
                    kept = admitted.kept;
                }
                let recorded = match &next {
                    Some(next) => finish_step(store, &id, &finish, next, stopped, &clock)?,
                    None => store.finish_run(&id, &finish, &mut runs::never)?,
                };
                Ok::<_, overcoil_store::chain::StoreError>((recorded, kept))
            };
            let kept = match record() {
                Ok((true, kept)) => kept,
                // A run no longer starting or running was settled elsewhere; nothing more to
                // record.
                Ok((false, _)) => BTreeSet::new(),
                // The run stays as the store last recorded it, and the next start settles it as
                // `interrupted_unknown`; nothing of its directory is kept.
                Err(error) => {
                    eprintln!("overcoil-runtime: recording the end of run {id} failed: {error}");
                    held.log.failed(Failure::RunRecord(RunPart::End));
                    BTreeSet::new()
                }
            };
            artifacts::settle_run_dir(&run_dir, &kept);
            // A retry's delay is a new wake on the flow's clock.
            if next.as_ref().is_some_and(flows::attempts::Next::parks) {
                held.waiter.nudge();
            }
            notify_ended(&held, store, &id);
            // The finished run may push an earlier one past a limit (`spec/storage/retention.md`).
            sweep(&held, store, held.now_ms());
        })
        .await;
    if let Err(error) = ended {
        eprintln!("overcoil-runtime: recording the end of run {run_id} failed: {error}");
        shared.log.failed(Failure::RunRecord(RunPart::End));
    }
    shared.executor.notify_one();
}

/// The signals a stopping system ends processes with: `SIGTERM`, then `SIGKILL` for what is left.
const STOP_SIGNALS: [&str; 2] = ["SIGTERM", "SIGKILL"];

/// Whether a process ended on one of [`STOP_SIGNALS`] that no stop of the run's sent: it exited
/// with no cancellation, timeout or runtime stop begun. A process that exited with a code, or on
/// any other signal, ended by itself.
fn ended_from_outside(outcome: &process::Outcome) -> bool {
    outcome.stopped.is_none()
        && outcome
            .signal
            .as_deref()
            .is_some_and(|signal| STOP_SIGNALS.contains(&signal))
}

/// What a cancellation did, by the transaction that decided it.
pub(crate) enum Cancelled {
    /// A flow's run past its boundary or a step run, through its flow.
    Routed(Box<flows::RoutedCancel>),
    /// Any other run.
    Run(runs::CancelOutcome),
}

/// Cancels a run as `run.cancel` does, with the store held, so no dispatch moves it past the
/// boundary in between: a flow's run past its boundary and a step run through their flow, which
/// stops what of it is in flight in the same commit, and any other run by its own transaction. A
/// run past its boundary is then asked to stop, and one before it frees what the runtime held.
pub(crate) fn cancel(
    shared: &Shared,
    store: &mut Store,
    run_id: &str,
    principal_id: &str,
    at: i64,
) -> Result<Cancelled, overcoil_store::chain::StoreError> {
    if let Some(routed) = flows::cancel(shared, store, run_id, principal_id, at)? {
        return Ok(Cancelled::Routed(Box::new(routed)));
    }
    let outcome = store.cancel_run(run_id, Some(principal_id), at, &mut runs::never)?;
    match &outcome {
        runs::CancelOutcome::Cancelled(row) => {
            shared
                .preparations
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .remove(&row.run_id);
            shared
                .flow_inputs
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .remove(&row.run_id);
            // The command's active slot is free again.
            shared.executor.notify_one();
        }
        // The dispatch registered the run's request inside its own commit; a job that has
        // already ended has none left, and its finish settled the run.
        runs::CancelOutcome::Recorded(row) => {
            flows::stop_runs(shared, std::slice::from_ref(&row.run_id));
        }
        _ => {}
    }
    Ok(Cancelled::Run(outcome))
}

/// Drops the preparation and the stop request the runtime held for a run whose process ended.
fn forget(shared: &Shared, run_id: &str) {
    shared
        .preparations
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .remove(run_id);
    shared
        .stops
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .remove(run_id);
}

/// The `step.finish` transaction for a step run that isn't detached, which gives its instance its
/// next state in the same commit (`spec/storage/transactions.md`, flows): a poll's attempt ends
/// its poll or parks it, and any other step run settles its instance or leaves it for its retry.
/// A run that ends is recorded with what `stopped` it.
fn finish_step(
    store: &mut Store,
    run_id: &str,
    finish: &Finish,
    next: &flows::attempts::Next,
    stopped: Option<StoppedBy>,
    clock: &overcoil_store::flows::FlowClock,
) -> Result<bool, overcoil_store::chain::StoreError> {
    use flows::attempts::Next;
    use overcoil_store::flows::{PollNext, never};
    match next {
        Next::Step(next) => store.finish_step(run_id, finish, stopped, *next, clock, &mut never),
        Next::PollEnds { end, failed } => store.finish_poll_attempt(
            run_id,
            end,
            &PollNext::End {
                finish: Box::new(finish.clone()),
                failed: *failed,
                stopped,
            },
            clock,
            &mut never,
        ),
        Next::PollGoesOn { end, interval_ms } => store.finish_poll_attempt(
            run_id,
            end,
            &PollNext::Park {
                interval_ms: *interval_ms,
            },
            clock,
            &mut never,
        ),
    }
}

/// Reads the run's result file against its artifact directory, redacting it of the values its
/// output was redacted of.
async fn read_result(
    shared: &Arc<Shared>,
    run_id: &str,
    prepared: &Prepared,
    redaction: &Redaction,
) -> Reading {
    let run_dir = shared.paths.run_dir_of(run_id);
    let requirement = results::requirement(
        shared,
        &prepared.command.frontmatter.id,
        held_verification(shared, run_id).await,
    );
    results::read(
        &run_dir.join("result.json"),
        requirement,
        redaction,
        &run_dir.join("artifacts"),
        // An absolute deliverable needs a registered folder whose identity this reading has
        // checked. It checks none, so it names none, and the diagnostic says so.
        &[],
        // Checked when the result is read: a deliverable in a protected location is not looked
        // at without the grant.
        &shared.reach(),
        prepared
            .version_2
            .as_ref()
            .and_then(|version_2| version_2.outputs.as_ref()),
    )
}

/// Whether the run was requested by a verification.
async fn held_verification(shared: &Arc<Shared>, run_id: &str) -> bool {
    held_run(shared, run_id)
        .await
        .is_some_and(|row| row.requested_by == "verification")
}

/// The run's row as the store holds it.
async fn held_run(shared: &Arc<Shared>, run_id: &str) -> Option<RunRow> {
    let id = run_id.to_owned();
    match shared.with_store(move |store| store.run(&id)).await {
        Ok(Ok(row)) => row,
        _ => None,
    }
}

/// Who answers for a `bash` run's version probe: the run's own Bash, asked under the
/// responsibility the run gets. A run that starts disclaimed starts the copy of the bundled Bash,
/// which any process of the person's can replace between its check and the probe, so its probe is
/// disclaimed as the run is; any other's is the bundle's own Bash, under the runtime's.
fn version_probe_responsibility(run: Responsibility) -> platform::Responsibility {
    match run {
        Responsibility::Disclaimed => platform::Responsibility::Disclaimed,
        Responsibility::Overcoil => platform::Responsibility::Runtime,
    }
}

/// The values a run's output is redacted of before it is stored or sent
/// (`spec/protocol/envelopes.md`): the string form of every sensitive input, whatever its type,
/// and every secret value the run received.
fn known_values(bound: &Bound, secrets: &secrets::Resolved) -> Redaction {
    Redaction::new(
        bound
            .values()
            .filter(|input| input.sensitive)
            .map(|input| input.value.string_form())
            .chain(secrets.iter().map(|(_, value)| value.expose().to_owned())),
    )
}

/// The command's `env` as the run receives it: its literals, and each granted variable with the
/// value its slot resolved to.
fn with_secrets(
    literals: &std::collections::BTreeMap<String, String>,
    secrets: &secrets::Resolved,
) -> std::collections::BTreeMap<String, String> {
    let mut env = literals.clone();
    env.extend(
        secrets
            .iter()
            .map(|(variable, value)| (variable.clone(), value.expose().to_owned())),
    );
    env
}

enum NoProcess {
    Rejected(Box<ProtocolError>),
    Failed(String),
}

/// What a run's process did, the values its output was redacted of, and, for a service, what
/// became of its readiness.
type Executed = (
    process::Outcome,
    Redaction,
    Option<flows::services::Watched>,
);

async fn execute_inner(
    shared: &Arc<Shared>,
    run_id: &str,
    prepared: &Prepared,
    bound: &Bound,
    metadata_only: bool,
    stop_grace: Duration,
) -> Result<Executed, NoProcess> {
    // Resolved once, after the dispatch commit and before anything else, only into the granted
    // variables; a slot that doesn't resolve ends the run without a process.
    let secrets = secrets::resolve(shared, &prepared.secret_slots)
        .await
        .map_err(NoProcess::Rejected)?;
    let run_dir = shared.paths.run_dir_of(run_id);
    let artifact_dir = run_dir.join("artifacts");
    let tmpdir = run_dir.join("tmp");
    // A verification or verifier run gets an empty state directory of its own, so it can
    // neither read nor spoil the command's live state (`spec/results/run-directories.md`).
    let requested = held_run(shared, run_id).await;
    let verification = requested
        .as_ref()
        .is_some_and(|row| row.requested_by == "verification");
    let state_dir = if verification {
        run_dir.join("state")
    } else {
        shared.paths.state_dir_of(&prepared.command.frontmatter.id)
    };
    // Missing state is visible, never reconstructed: an ordinary run records that it started
    // from an empty directory the runtime created (`spec/results/run-directories.md`); a
    // verification or verifier run's own directory is always new, so it records nothing.
    let state_started_empty =
        (!verification).then(|| !fs::symlink_metadata(&state_dir).is_ok_and(|meta| meta.is_dir()));
    for dir in [&artifact_dir, &tmpdir, &state_dir] {
        private_dir(dir).map_err(|e| NoProcess::Failed(format!("{}: {e}", dir.display())))?;
    }
    // A verifier run receives copies of what it checks, made before it starts.
    let verify = match requested.as_ref() {
        Some(row) if verification && crate::verification::is_verifier_run(shared, row) => Some(
            crate::verification::copy_verifier_inputs(shared, row, &run_dir)
                .map_err(NoProcess::Failed)?,
        ),
        _ => None,
    };
    let bindings = RunBindings {
        run_id: run_id.to_owned(),
        result: run_dir.join("result.json"),
        artifact_dir,
        state_dir,
        verify,
        version_2: version_2_bindings(shared, run_id, prepared, bound)
            .await
            .map_err(NoProcess::Failed)?,
    };
    let granted: Vec<Granted<'_>> = prepared
        .profiles
        .iter()
        .map(|(name, profile)| Granted { name, profile })
        .collect();
    let env = environment::build(
        &Baseline {
            user: &shared.user,
            tmpdir: &tmpdir,
            bash_dir: shared.bash_dir.as_deref(),
            bindings: &bindings,
        },
        &Grants {
            session: &shared.session,
            profiles: &granted,
        },
        &with_secrets(&prepared.env_literals, &secrets),
        bound,
    )
    .map_err(|e| NoProcess::Failed(e.to_string()))?;
    // A `bash` run records the version of the Bash it starts, asked of that executable, and runs
    // the Run block's bytes from a private file (`spec/environment/bash.md`).
    let (args, bash_version) = match prepared.command.run.runner {
        Runner::Argv => (prepared.args.clone(), None),
        Runner::Bash => {
            let version = bash::version(
                &prepared.executable,
                platform::groups(version_probe_responsibility(prepared.responsibility)),
            )
            .await
            .map_err(|e| NoProcess::Failed(e.to_string()))?;
            let script = shared.paths.script_of(run_id);
            bash::write_script(&script, &prepared.command.run.source)
                .map_err(|e| NoProcess::Failed(format!("{}: {e}", script.display())))?;
            let args = bash::arguments(&script).map_err(|e| NoProcess::Failed(e.to_string()))?;
            (args, Some(version))
        }
    };
    // The whole invocation is measured here, after every variable is known and before the spawn.
    let mut argv = vec![prepared.executable.to_string_lossy().into_owned()];
    argv.extend(args.iter().cloned());
    let size = environment::invocation_size(&argv, &env);
    if size > INVOCATION_LIMIT {
        return Err(NoProcess::Rejected(gates::too_large(size)));
    }
    let invocation = Invocation {
        executable: prepared.executable.clone(),
        args,
        cwd: prepared.cwd.clone(),
        env,
    };
    let cancel = shared
        .stops
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .get(run_id)
        .map_or_else(|| watch::channel(false).1, watch::Sender::subscribe);
    let supervision = Supervision {
        groups: Arc::new(platform::ProcessGroups),
        timeout: Duration::from_secs(u64::from(prepared.invocation.timeout_seconds)),
        kill_after: stop_grace,
        grace: process::STOP_GRACE,
        cancel,
        shutdown: shared.shutdown.subscribe(),
        // A run whose file calls for none of Overcoil's Full Disk Access is started disclaimed,
        // so it reaches none of it (decision 0025).
        disclaimed: match (&shared.unapproved, prepared.responsibility) {
            (Some(starter), Responsibility::Disclaimed) => Some(starter.spawner()),
            (None, Responsibility::Disclaimed) => {
                return Err(NoProcess::Failed(
                    "this runtime can\u{2019}t start a run without approval".to_owned(),
                ));
            }
            (_, Responsibility::Overcoil) => None,
        },
    };
    let (events, mut receiver) = mpsc::channel::<Event>(16);
    pause(shared, RunPoint::SpawnBefore);
    let redaction = known_values(bound, &secrets);
    let runner = tokio::spawn(process::run(
        invocation,
        events,
        supervision,
        redaction.clone(),
    ));
    // A poll's later attempt counts its output on from the run's last sequence number.
    let mut next_seq = requested.as_ref().map_or(0, |row| row.last_output_seq) + 1;
    // A store that refuses output refuses every chunk; the log says so once a run.
    let mut output_logged = false;
    // A service's step run is watched for its readiness from its start until its process ends.
    let service = prepared
        .version_2
        .as_ref()
        .and_then(|version_2| version_2.service.as_ref())
        .filter(|_| {
            requested
                .as_ref()
                .is_some_and(|row| row.requested_by == "flow")
        });
    let (exited, exits) = watch::channel(false);
    let mut watcher = None;
    while let Some(event) = receiver.recv().await {
        match event {
            Event::Started { pid } => {
                let started = tokio::time::Instant::now();
                let now = shared.now_ms();
                pause(shared, RunPoint::SpawnAfter);
                let process_started_at = started_at(pid).unwrap_or(now);
                let id = run_id.to_owned();
                let version = bash_version.clone();
                let accepted = prepared.success_exit_codes.clone();
                let step_run = requested
                    .as_ref()
                    .is_some_and(|row| row.requested_by == "flow");
                let held = Arc::clone(shared);
                let recorded = shared
                    .with_store(move |store| {
                        // A poll's attempt starts on its flow's clock too, which its
                        // `max_seconds` is measured on (`spec/storage/transactions.md`, started).
                        let clock = if step_run && !store.poll_attempts(&id)?.is_empty() {
                            Some(held.clock.flow_clock())
                        } else {
                            None
                        };
                        store.run_started(
                            &id,
                            &runs::Started {
                                started_at: clock.as_ref().map_or(now, |clock| clock.wall_ms),
                                process_id: i64::from(pid),
                                process_started_at,
                                bash_version: version.as_deref(),
                                state_started_empty,
                                accepted_exit_codes: &accepted,
                                flow_clock: clock
                                    .as_ref()
                                    .map(|clock| (clock.boot.as_str(), clock.continuous_ms)),
                            },
                            &mut runs::never,
                        )
                    })
                    .await;
                if let Err(error) = recorded
                    .map_err(|e| e.to_string())
                    .and_then(|r| r.map_err(|e| e.to_string()))
                {
                    eprintln!(
                        "overcoil-runtime: recording the start of run {run_id} failed: {error}"
                    );
                    shared.log.failed(Failure::RunRecord(RunPart::Start));
                }
                if let Some(service) = service {
                    watcher = Some(tokio::spawn(flows::services::watch(
                        Arc::clone(shared),
                        flows::services::Watching {
                            run_id: run_id.to_owned(),
                            path: run_dir.join(overcoil_engine::ready::READY_FILE),
                            ready: service.ready.clone(),
                            timeout: Duration::from_secs(u64::from(service.ready_timeout_seconds)),
                            redaction: redaction.clone(),
                        },
                        started,
                        exits.clone(),
                    )));
                }
            }
            // A service's readiness checks end with its process, not with what its process left
            // in its group (`spec/results/flows.md`, readiness).
            Event::Exited => {
                exited.send_replace(true);
            }
            // A command that keeps metadata only stores no output chunk, so none is ever sent;
            // the finish keeps the byte counts.
            Event::Output(_) if metadata_only => {}
            Event::Output(pieces) => {
                let rows: Vec<OutputRow> = pieces
                    .into_iter()
                    .map(|(stream, piece)| {
                        let seq = next_seq;
                        next_seq += 1;
                        let stream = match stream {
                            Stream::Stdout => "stdout",
                            Stream::Stderr => "stderr",
                        }
                        .to_owned();
                        match piece {
                            Piece::Data {
                                offset,
                                bytes,
                                redacted,
                            } => OutputRow {
                                seq,
                                stream,
                                kind: "data".to_owned(),
                                offset,
                                length: bytes.len() as u64,
                                data: Some(bytes),
                                redacted: Some(redacted),
                            },
                            Piece::Gap { offset, length } => OutputRow {
                                seq,
                                stream,
                                kind: "gap".to_owned(),
                                offset,
                                length,
                                data: None,
                                redacted: None,
                            },
                        }
                    })
                    .collect();
                let now = shared.now_ms();
                let id = run_id.to_owned();
                let stored = shared
                    .with_store(move |store| store.append_output(&id, &rows, now, &mut runs::never))
                    .await;
                if let Err(error) = stored
                    .map_err(|e| e.to_string())
                    .and_then(|r| r.map_err(|e| e.to_string()))
                {
                    eprintln!("overcoil-runtime: storing output of run {run_id} failed: {error}");
                    if !output_logged {
                        output_logged = true;
                        shared.log.failed(Failure::RunRecord(RunPart::Output));
                    }
                }
            }
        }
    }
    exited.send_replace(true);
    let watched = match watcher {
        Some(watcher) => watcher.await.ok(),
        None => None,
    };
    let outcome = runner
        .await
        .map_err(|e| NoProcess::Failed(format!("runner: {e}")))?;
    pause(shared, RunPoint::ExitObserved);
    Ok((outcome, redaction, watched))
}

/// The version 2 bindings of a run, after its dispatch commit and before its spawn
/// (`spec/results/run-directories.md`): a run of a version 1 command receives none; a version 2
/// command's run receives its input directory with one file per `json` parameter, written now,
/// and a step run also its flow's run ID and, unless it is detached, its flow's scratch folder,
/// which its prepared invocation names. A run whose invocation names them but whose flow the
/// store doesn't name as its parent, as a step run or as a detached run as the invocation says,
/// or whose flow has no scratch folder, ends without a process rather than run without them.
async fn version_2_bindings(
    shared: &Arc<Shared>,
    run_id: &str,
    prepared: &Prepared,
    bound: &Bound,
) -> Result<Version2Bindings, String> {
    let Some(version_2) = &prepared.version_2 else {
        return Ok(Version2Bindings::default());
    };
    let run_dir = shared.paths.run_dir_of(run_id);
    let values = bound
        .iter()
        .filter_map(|(name, input)| match &input.value {
            InputValue::Json(value) => Some((name.clone(), value.clone())),
            _ => None,
        })
        .collect();
    // Decided from what the boundary authorized: a step run's invocation names its flow's
    // bindings, a detached run's its flow's run ID alone, and no other run's does.
    let names = |name: &str| {
        prepared
            .invocation
            .env
            .iter()
            .flatten()
            .any(|entry| entry.name == name)
    };
    let (in_flow, detached) = (names("OC_FLOW_DIR"), names("OC_PARENT_RUN_ID"));
    if !in_flow && !detached {
        let files =
            inputs::write(&run_dir, &version_2.params, &values).map_err(|e| e.to_string())?;
        return Ok(Version2Bindings::of(&run_dir, Placement::Alone, files));
    }
    let id = run_id.to_owned();
    let (parent, owner) = shared
        .with_store(move |store| {
            let parent = store
                .step_parent(&id)?
                .filter(|step| step.detached() != in_flow)
                .map(|step| step.instance.flow_run_id);
            // A detached run uses no scratch folder; a sub-flow owns none, so its steps use the
            // one of the flow that started it.
            let owner = match &parent {
                Some(parent) if in_flow => Some(crate::flows::scratch_owner(store, parent)?),
                _ => None,
            };
            Ok::<_, overcoil_store::chain::StoreError>(parent.map(|parent| (parent, owner)))
        })
        .await?
        .map_err(|e| e.to_string())?
        .ok_or("the run is no step of a flow\u{2019}s run")?;
    let Some(owner) = owner else {
        let files =
            inputs::write(&run_dir, &version_2.params, &values).map_err(|e| e.to_string())?;
        let placement = Placement::Detached { parent: &parent };
        return Ok(Version2Bindings::of(&run_dir, placement, files));
    };
    let flow_dir = scratch::folder(&shared.paths.support, &owner)
        .ok_or("the flow\u{2019}s run has no scratch folder")?;
    let files = inputs::write(&run_dir, &version_2.params, &values).map_err(|e| e.to_string())?;
    // A service also receives its readiness file, `OC_READY`, which its boundary authorized.
    let placement = if version_2.service.is_some() {
        Placement::Service {
            parent: &parent,
            flow_dir: &flow_dir,
        }
    } else {
        Placement::Step {
            parent: &parent,
            flow_dir: &flow_dir,
        }
    };
    Ok(Version2Bindings::of(&run_dir, placement, files))
}

/// Calls the test's pause at `point`, when the runtime was started with one.
fn pause(shared: &Shared, point: RunPoint) {
    if let Some(pause) = &shared.pause {
        pause(point);
    }
}

/// The kernel's start time of the process the runner just spawned, which the started transaction
/// stores beside its ID so a later runtime can recognize it. Taken only while the process is
/// still this runtime's child leading its own group, so a reused ID is never recorded; when it
/// is not, the caller records the runtime's own clock, which recognizes nothing.
fn started_at(pid: u32) -> Option<i64> {
    platform::process_info(pid)
        .filter(|info| info.parent == std::process::id() && info.group == pid)
        .map(|info| info.started_at_ms)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn queued(run_ids: &[&str]) -> Vec<QueuedRun> {
        run_ids
            .iter()
            .map(|run_id| QueuedRun {
                run_id: (*run_id).to_owned(),
                step_run: None,
            })
            .collect()
    }

    fn ended(
        exit_code: Option<i64>,
        signal: Option<&str>,
        stopped: Option<Stopped>,
    ) -> process::Outcome {
        process::Outcome {
            exit_code,
            signal: signal.map(str::to_owned),
            spawn_error: None,
            duration_ms: 1,
            stdout: overcoil_engine::capture::Summary::default(),
            stderr: overcoil_engine::capture::Summary::default(),
            stopped,
        }
    }

    /// Only a process ended on a stopping system's signal, with no stop of the run's own begun,
    /// may be left for the next start; an exit code and a crash are the command's own.
    #[test]
    fn only_a_stop_signal_no_stop_of_the_run_sent_ends_a_process_from_outside() {
        assert!(ended_from_outside(&ended(None, Some("SIGTERM"), None)));
        assert!(ended_from_outside(&ended(None, Some("SIGKILL"), None)));
        assert!(!ended_from_outside(&ended(Some(1), None, None)));
        assert!(!ended_from_outside(&ended(Some(143), None, None)));
        assert!(!ended_from_outside(&ended(None, Some("SIGSEGV"), None)));
        assert!(!ended_from_outside(&ended(None, Some("SIGABRT"), None)));
        for stopped in [Stopped::Cancelled, Stopped::TimedOut, Stopped::Shutdown] {
            assert!(!ended_from_outside(&ended(
                None,
                Some("SIGTERM"),
                Some(stopped)
            )));
        }
    }

    #[test]
    fn only_a_run_without_approval_has_its_bash_version_asked_disclaimed() {
        assert_eq!(
            version_probe_responsibility(Responsibility::Disclaimed),
            platform::Responsibility::Disclaimed
        );
        assert_eq!(
            version_probe_responsibility(Responsibility::Overcoil),
            platform::Responsibility::Runtime
        );
    }

    #[test]
    fn no_run_yields_while_none_waits_for_a_place() {
        let places = Places::in_order(&queued(&["run_a", "run_b"]));
        for run_id in ["run_a", "run_b", "run_claimed_later"] {
            assert!(!places.yields(run_id), "{run_id}");
        }
    }

    #[test]
    fn only_the_runs_recorded_after_one_that_waits_yield() {
        let mut places = Places::in_order(&queued(&["run_a", "run_b", "run_c"]));
        places.waits("run_b");
        assert!(!places.yields("run_a"));
        // The run that waited is attempted again in the same attempt, for the place it waits for.
        assert!(!places.yields("run_b"));
        assert!(places.yields("run_c"));
        // A run the attempt didn't read in `queued` was recorded after every one it did.
        assert!(places.yields("run_claimed_later"));
        // An earlier run that waits moves the line forward; a later one leaves it.
        places.waits("run_c");
        assert!(places.yields("run_c"));
        places.waits("run_a");
        assert!(!places.yields("run_a"));
        assert!(places.yields("run_b"));
    }

    #[test]
    fn a_run_waits_for_a_name_held_ahead_of_it_before_a_place() {
        // Only a run that waits for a place holds back the runs recorded after it.
        assert_eq!(wait_of(true, 1, 1, None), Some(Waited::Exclusive));
        assert_eq!(wait_of(true, 0, 1, None), Some(Waited::Exclusive));
        assert_eq!(wait_of(false, 1, 1, None), Some(Waited::GlobalSlot));
        assert_eq!(wait_of(false, 2, 1, None), Some(Waited::GlobalSlot));
        assert_eq!(wait_of(false, 0, 1, None), None);
    }

    #[test]
    fn a_run_waits_for_its_clients_place_after_the_running_limit() {
        // The client's limit applies only while the running limit leaves a place.
        assert_eq!(wait_of(false, 1, 4, Some((1, 1))), Some(Waited::ClientSlot));
        assert_eq!(wait_of(false, 4, 4, Some((1, 1))), Some(Waited::GlobalSlot));
        assert_eq!(wait_of(true, 1, 4, Some((1, 1))), Some(Waited::Exclusive));
        assert_eq!(wait_of(false, 1, 4, Some((0, 1))), None);
        assert_eq!(wait_of(false, 1, 4, Some((1, 2))), None);
    }

    #[test]
    fn a_run_claimed_during_the_attempt_that_waits_holds_back_every_later_claim() {
        let mut places = Places::in_order(&queued(&["run_a"]));
        places.waits("run_claimed_later");
        assert!(!places.yields("run_a"));
        // The attempt can't tell its own claims apart, so the one that waited yields too.
        assert!(places.yields("run_claimed_later"));
        assert!(places.yields("run_claimed_after_it"));
    }
}
