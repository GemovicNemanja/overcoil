//! The scheduler: evaluates every schedule at a wall-clock reading, settles each due occurrence
//! exactly once, waits for the next due instant without polling, and applies a person's
//! schedule decisions (`spec/scheduling/occurrences.md`, `missed-runs.md`, decision 0001).
//!
//! An evaluation first compares the schedules with the present files of the commands that run
//! without approval (`crate::unapproved_schedules`), settles what is due under what each
//! schedule rested on until now, and then turns on, revises, removes or holds what the files say.
//!
//! An evaluation reads the clocks once and, for each schedule the registry marks evaluated,
//! settles the due instants of its current revision after its cursor: all but the latest are
//! skipped as one group, and the latest is claimed when it is on time or the missed-run policy
//! allows its lateness. A claim records the occurrence and its queued run before any effect; the
//! executor then takes the run through the dispatch boundary like any other, where the
//! scheduler's own facts are checked before every gate ([`boundary_block`]). An evaluation with
//! nothing due writes nothing, so a timer that fires twice, a restart or a clock set back never
//! settles an identity twice: the store re-reads the cursor inside every claim and skip.

use std::sync::{Arc, PoisonError};

use serde_json::{Map, Value, json};
use tokio::sync::watch;

use overcoil_format::RunSetting;
use overcoil_protocol::decisions::{
    DecisionScheduleParams, DecisionScheduleResult, ScheduleChoice, ScheduleDecision,
};
use overcoil_protocol::envelope::ProtocolError;
use overcoil_protocol::scheduling::{Missed, Overlap, Schedule};
use overcoil_store::chain::{ChainRecord, StoreError};
use overcoil_store::invocation::EligibilityBasis;
use overcoil_store::open::Store;
use overcoil_store::policy::{Payload, RunningFlowsFinish, ScheduleEnablement};
use overcoil_store::profiles::ProfileRow;
use overcoil_store::runs::DispatchFacts;
use overcoil_store::schedules::{
    self as stored, Claim, ClaimOutcome, Group, OccurrenceFacts, ScheduleChange, ScheduleRow,
    ScheduleWrite, ScheduledRun, row_state,
};

use crate::chain::ChainView;
use crate::clock::{Power, Readings, Waiter};
use crate::decisions;
use crate::error;
use crate::gates;
use crate::occurrences::{self, GRACE_MS, Recurrence, WAIT_CAP_MS};
use crate::ops::{self, internal, parse_params};
use crate::presence;
use crate::runtime_log::HeldFor;
use crate::schedules::{self, Decided, Decision, Record};
use crate::server::Shared;
use crate::unapproved::{Read, WithoutApproval};
use crate::unapproved_schedules::{self, Resting, Settlement};

/// How soon the scheduler looks again when it evaluated in a dark wake, or while the system read
/// as asleep: within the grace period, so a full wake the power state notification doesn't
/// announce is still noticed in time to run an occurrence due at that wake (decisions 0041 and
/// 0042). The Mac sleeps again within seconds of a dark wake, and the timer counts on but
/// doesn't fire until the next wake.
pub const DARK_WAKE_RECHECK_MS: i64 = GRACE_MS;

/// How long, in awake time, evaluations in a row may read the system as asleep before the
/// scheduler evaluates as on a full wake (decision 0042). powerd records sleep only from the start
/// of a sleep until it has handled the next wake, which takes seconds of awake time, so a reading
/// that outlasts this is stuck, and a stuck reading must never stop schedules for good.
pub const ASLEEP_HOLD_MAX_MS: i64 = 120_000;

/// A row of evaluations that read the system as asleep: the boot session, the awake time of the
/// first, and whether the bound has released it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AsleepRun {
    boot: String,
    since_uptime_ms: i64,
    released: bool,
}

/// Whether an evaluation reading `power` at `readings` is held, and for what. An asleep reading
/// holds until the row of asleep readings it ends has lasted [`ASLEEP_HOLD_MAX_MS`] of awake
/// time in one boot session; the first evaluation past the bound answers `Released` and the
/// rest of the row none. Any other reading ends the row.
pub fn hold_for(power: Power, readings: &Readings, run: &mut Option<AsleepRun>) -> Hold {
    match power {
        Power::FullyAwake => {
            *run = None;
            Hold::None
        }
        Power::DarkWake => {
            *run = None;
            Hold::Held(HeldFor::DarkWake)
        }
        Power::Asleep => match run {
            Some(row) if row.boot == readings.boot => {
                if readings.uptime_ms.saturating_sub(row.since_uptime_ms) < ASLEEP_HOLD_MAX_MS {
                    Hold::Held(HeldFor::Asleep)
                } else if row.released {
                    Hold::None
                } else {
                    row.released = true;
                    Hold::Released
                }
            }
            _ => {
                *run = Some(AsleepRun {
                    boot: readings.boot.clone(),
                    since_uptime_ms: readings.uptime_ms,
                    released: false,
                });
                Hold::Held(HeldFor::Asleep)
            }
        },
    }
}

/// What [`hold_for`] answers.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Hold {
    /// The evaluation settles as on a full wake.
    None,
    /// The evaluation settles nothing.
    Held(HeldFor),
    /// The evaluation settles as on a full wake, the first past the bound of a stuck reading.
    Released,
}

/// How far the wall clock may move beyond elapsed time, or the Mac sleep, before a reading
/// labels it (`spec/scheduling/missed-runs.md`, causes).
pub const STEP_TOLERANCE_MS: i64 = 2_000;

/// Why the scheduler saw an occurrence due at `due` late, from this reading and the previous one
/// in the same process: the first rule of `spec/scheduling/missed-runs.md` that applies. The
/// cause is information for the person; it never changes what is settled.
pub fn cause(previous: Option<&Readings>, now: &Readings, due: i64) -> &'static str {
    let Some(previous) = previous else {
        return "runtime_not_running";
    };
    if previous.boot != now.boot {
        return "runtime_not_running";
    }
    let asleep =
        (now.continuous_ms - now.uptime_ms) - (previous.continuous_ms - previous.uptime_ms);
    let step = (now.wall_ms - now.continuous_ms) - (previous.wall_ms - previous.continuous_ms);
    if step > STEP_TOLERANCE_MS && due > now.wall_ms - step {
        "clock_moved_forward"
    } else if asleep > STEP_TOLERANCE_MS {
        "asleep"
    } else {
        "late"
    }
}

/// Evaluates, lets the executor take what was claimed, and waits until the next due instant,
/// capped at an hour, or until a clock change, a time zone change, a schedule decision or the
/// runtime stopping ends the wait.
pub(crate) async fn run_loop(shared: Arc<Shared>, mut stop: watch::Receiver<bool>) {
    loop {
        let next = evaluate(&shared).await;
        shared.executor.notify_one();
        let now = shared.now_ms();
        let deadline = next.clamp(now, now.saturating_add(WAIT_CAP_MS));
        let waiter = Arc::clone(&shared.waiter);
        let wait = tokio::task::spawn_blocking(move || waiter.wait_until(deadline, now));
        let under_way = UnderWay(Some(Arc::clone(&shared.waiter)));
        tokio::select! {
            _ = wait => under_way.ended(),
            _ = stop.changed() => return,
        }
    }
}

/// A wait the loop started and has not seen end. Dropped before [`UnderWay::ended`], as when the
/// loop returns on the stop signal or its task is dropped with the tokio runtime, it nudges the
/// waiter, which ends the wait. A tokio runtime shut down waits for every blocking task it still
/// runs, and this wait's deadline can be the cap, an hour away.
struct UnderWay(Option<Arc<dyn Waiter>>);

impl UnderWay {
    /// The wait returned of itself, so there is nothing to end.
    fn ended(mut self) {
        self.0 = None;
    }
}

impl Drop for UnderWay {
    fn drop(&mut self) {
        if let Some(waiter) = self.0.take() {
            waiter.nudge();
        }
    }
}

/// One evaluation, holding the scheduler: answers the instant the scheduler next needs to wake.
pub(crate) async fn evaluate(shared: &Arc<Shared>) -> i64 {
    let _held = shared.scheduler.lock().await;
    // A drained runtime claims no occurrence: what comes due is settled at the next start as
    // missed while the runtime was not running.
    if shared.is_draining() {
        return shared.now_ms().saturating_add(WAIT_CAP_MS);
    }
    match evaluate_held(shared).await {
        Ok(next) => next,
        Err(error) => {
            eprintln!("overcoil-runtime: evaluating schedules failed: {error}");
            shared
                .log
                .record(&crate::runtime_log::Event::SchedulerFailed);
            shared.now_ms().saturating_add(WAIT_CAP_MS)
        }
    }
}

pub(crate) async fn evaluate_held(shared: &Arc<Shared>) -> Result<i64, String> {
    let readings = shared.clock.readings();
    let now = readings.wall_ms;
    let hold = {
        let mut run = shared
            .asleep_since
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        hold_for(shared.waiter.power(), &readings, &mut run)
    };
    if hold == Hold::Released {
        shared
            .log
            .record(&crate::runtime_log::Event::PowerStateStuck);
    }
    if let Hold::Held(held_for) = hold {
        // Only the person's wake is awake to the scheduler (`spec/scheduling/missed-runs.md`,
        // events): a dark wake, and a reading of sleep, which is what the system still reports
        // as the timer fires at the wake, settle nothing and keep the previous reading, so the
        // evaluation at the full wake settles what came due meanwhile under the missed-run
        // policy, with cause `asleep`. The power state notification ends the wait once the
        // system has recorded the wake.
        let rows = shared
            .with_store(|store| store.schedules())
            .await?
            .map_err(|e| e.to_string())?;
        let due = held_due(&rows, now);
        if due > 0 {
            shared
                .log
                .record(&crate::runtime_log::Event::SchedulesHeld { held_for, due });
        }
        let next = next_wake_over(shared, &rows, now).await?;
        shared.schedules_changed();
        return Ok(next.min(now.saturating_add(DARK_WAKE_RECHECK_MS)));
    }
    let previous = shared
        .scheduler_readings
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .clone();
    let rows = shared
        .with_store(|store| store.schedules())
        .await?
        .map_err(|e| e.to_string())?;
    if shared.lockdown().is_some() {
        // Nothing dispatches in lockdown, and every enabled schedule pauses until a person
        // recovers (`spec/policy/chain.md`).
        shared
            .with_store(move |store| store.pause_enabled_schedules("lockdown", now))
            .await?
            .map_err(|e| e.to_string())?;
    } else {
        let settlement = compare_files(shared, rows.clone(), now).await?;
        for row in rows.iter().filter(|row| row.state == row_state::ENABLED) {
            let resting = settlement
                .resting
                .get(&row.schedule_id)
                .copied()
                .unwrap_or(Resting::Approval);
            settle(shared, row, &readings, previous.as_ref(), resting).await?;
        }
        apply(shared, settlement.writes).await?;
    }
    *shared
        .scheduler_readings
        .lock()
        .unwrap_or_else(PoisonError::into_inner) = Some(readings);
    let next = next_wake(shared, now).await;
    shared.schedules_changed();
    next
}

/// What the present files of the commands that run without approval do to `rows`, read in one
/// hold on the store.
async fn compare_files(
    shared: &Arc<Shared>,
    rows: Vec<ScheduleRow>,
    now: i64,
) -> Result<Settlement, String> {
    let held = Arc::clone(shared);
    shared
        .with_store(move |store| {
            let facts = unapproved_schedules::Facts::of(&held, store).map_err(|e| e.to_string())?;
            unapproved_schedules::settle(&held, facts.as_ref(), &rows, now)
        })
        .await?
}

/// Makes the changes the files ask for, each its own transaction. One whose schedule changed
/// since it was read, as when the runtime paused it, is left for the next evaluation, which this
/// asks for.
async fn apply(shared: &Arc<Shared>, writes: Vec<ScheduleWrite>) -> Result<(), String> {
    for write in writes {
        let written = shared
            .with_store(move |store| store.change_schedule(&write))
            .await?;
        match written {
            Ok(()) => {}
            Err(StoreError::ScheduleChanged { .. }) => shared.waiter.nudge(),
            Err(error) => return Err(error.to_string()),
        }
    }
    Ok(())
}

/// How many schedules the scheduler evaluates have an occurrence due by `now` after their cursor:
/// the ones an evaluation held for the power state leaves unsettled.
fn held_due(rows: &[ScheduleRow], now: i64) -> u64 {
    u64::try_from(due_by(rows, now).count()).unwrap_or(u64::MAX)
}

/// Whether any enabled schedule has an occurrence not settled yet that is due by `instant`.
pub(crate) fn any_due(rows: &[ScheduleRow], instant: i64) -> bool {
    due_by(rows, instant).next().is_some()
}

/// The enabled schedules with an occurrence past their cursor that is due by `instant`.
fn due_by(rows: &[ScheduleRow], instant: i64) -> impl Iterator<Item = &ScheduleRow> {
    rows.iter()
        .filter(|row| row.state == row_state::ENABLED)
        .filter(move |row| {
            Recurrence::new(&row.definition.timing)
                .ok()
                .and_then(|recurrence| recurrence.next_after(row.cursor_due_at))
                .is_some_and(|next| next <= instant)
        })
}

/// The earliest of the next due instant of a schedule the scheduler evaluates and the next flow
/// wake (decision 0017, point 5), capped at an hour.
async fn next_wake(shared: &Arc<Shared>, now: i64) -> Result<i64, String> {
    let rows = shared
        .with_store(|store| store.schedules())
        .await?
        .map_err(|e| e.to_string())?;
    next_wake_over(shared, &rows, now).await
}

/// [`next_wake`] over schedule rows already read.
async fn next_wake_over(
    shared: &Arc<Shared>,
    rows: &[ScheduleRow],
    now: i64,
) -> Result<i64, String> {
    let flow_wake = crate::flows::next_wake(shared).await?;
    Ok(rows
        .iter()
        .filter(|row| row.state == row_state::ENABLED)
        .filter_map(|row| {
            Recurrence::new(&row.definition.timing)
                .ok()?
                .next_after(row.cursor_due_at.max(now))
        })
        .chain(flow_wake)
        .fold(now.saturating_add(WAIT_CAP_MS), i64::min))
}

fn missed_policy(row: &ScheduleRow) -> Missed {
    row.definition.missed.clone().unwrap_or(Missed::Skip)
}

/// Settles the due instants of one schedule in `(cursor, now]`, which rests on `resting`: the
/// latest of what came due while it rested on nothing is blocked for review, never claimed as a
/// run.
async fn settle(
    shared: &Arc<Shared>,
    row: &ScheduleRow,
    readings: &Readings,
    previous: Option<&Readings>,
    resting: Resting,
) -> Result<(), String> {
    let now = readings.wall_ms;
    let recurrence = match Recurrence::new(&row.definition.timing) {
        Ok(recurrence) => recurrence,
        Err(error) => {
            eprintln!(
                "overcoil-runtime: schedule {} can\u{2019}t be evaluated: {error}",
                row.schedule_id
            );
            shared
                .log
                .record(&crate::runtime_log::Event::ScheduleUnreadable {
                    schedule_id: row.schedule_id.clone(),
                });
            return Ok(());
        }
    };
    let Some(due) = recurrence.summary(row.cursor_due_at, now) else {
        return Ok(());
    };
    if schedules::file_gone(&shared.catalogue(), &row.command_id) {
        // Nothing to run and nothing for the person to look at: what comes due while the file is
        // gone is one quiet group, never made up for if the file comes back.
        let group = Group {
            first: due.first,
            last: due.last,
            count: due.count,
        };
        return skip_gone(shared, row, group).await;
    }
    let lateness = now - due.last;
    let runnable =
        lateness <= GRACE_MS || lateness <= occurrences::allowed_lateness(&missed_policy(row));
    if !runnable {
        let group = Group {
            first: due.first,
            last: due.last,
            count: due.count,
        };
        return skip(shared, row, group, cause(previous, readings, due.last)).await;
    }
    if let Some(before) = due.previous {
        let group = Group {
            first: due.first,
            last: before,
            count: due.count - 1,
        };
        skip(shared, row, group, cause(previous, readings, before)).await?;
    }
    claim(shared, row, due.last, now, resting).await
}

async fn skip(
    shared: &Arc<Shared>,
    row: &ScheduleRow,
    group: Group,
    cause: &'static str,
) -> Result<(), String> {
    let (id, revision) = (row.schedule_id.clone(), row.revision);
    let at = shared.now_ms();
    let missed = crate::runtime_log::Event::ScheduleMissed {
        schedule_id: row.schedule_id.clone(),
        cause,
        count: group.count,
        first_ms: group.first,
        last_ms: group.last,
    };
    shared
        .with_store(move |store| {
            store.skip_occurrences(
                &id,
                revision,
                &group,
                "missed",
                Some(cause),
                at,
                &mut stored::never,
            )
        })
        .await?
        .map(drop)
        .map_err(|e| e.to_string())?;
    shared.log.record(&missed);
    Ok(())
}

/// Records the due instants of a schedule whose command's file is gone, with no attention item.
async fn skip_gone(shared: &Arc<Shared>, row: &ScheduleRow, group: Group) -> Result<(), String> {
    let (id, revision) = (row.schedule_id.clone(), row.revision);
    let at = shared.now_ms();
    shared
        .with_store(move |store| {
            store.skip_occurrences(
                &id,
                revision,
                &group,
                "command_unavailable",
                None,
                at,
                &mut stored::never,
            )
        })
        .await?
        .map(drop)
        .map_err(|e| e.to_string())
}

/// Claims the occurrence due at `due`: the invocation prepared from the saved inputs and the
/// command's current source, as a request prepares one, then the claim transaction. Availability
/// is checked first, then the service, then the inputs (`spec/scheduling/occurrences.md`). A
/// flow's schedule claims the flow's own run, whose inputs are held for its life as a flow's
/// request holds them.
async fn claim(
    shared: &Arc<Shared>,
    row: &ScheduleRow,
    due: i64,
    now: i64,
    resting: Resting,
) -> Result<(), String> {
    // A file that changed since this evaluation compared it is no longer the version the schedule
    // ran on when the occurrence came due.
    let catalogue = shared.catalogue();
    let changed = resting == Resting::WithoutApproval
        && schedules::present_digest(&catalogue, &row.command_id) != row.eligible_digest.as_deref();
    if resting == Resting::Nothing || changed {
        let (id, revision) = (row.schedule_id.clone(), row.revision);
        let blocked = Claim::Blocked {
            reason: "needs_review".to_owned(),
            cause: Some("eligibility_changed".to_owned()),
        };
        return shared
            .with_store(move |store| {
                store.claim_occurrence(&id, revision, due, &blocked, now, &mut stored::never)
            })
            .await?
            .map(drop)
            .map_err(|e| e.to_string());
    }
    if resting == Resting::WithoutApproval {
        // The runtime stores each shipped preset the run needs before preparing it, as a
        // request without approval has it (`spec/environment/profiles.md`, presets).
        let held = Arc::clone(shared);
        let id = row.command_id.clone();
        let catalogue = Arc::clone(&catalogue);
        shared
            .with_store(
                move |store| match schedules::present_entry(&catalogue, &id) {
                    Some(entry) => {
                        crate::unapproved::store_presets(&held, store, &catalogue, entry, now)
                    }
                    None => Ok(()),
                },
            )
            .await?
            .map_err(|e| e.to_string())?;
    }
    let records = shared
        .with_store(|store| store.records())
        .await?
        .map_err(|e| e.to_string())?;
    let protection = shared.protection(&records);
    let bind = |entry| schedules::bind_saved(shared, entry, &row.definition.inputs, &protection);
    let entry = schedules::present_entry(&catalogue, &row.command_id);
    let run_id = ops::new_id(shared, "run_").map_err(|e| e.message)?;
    let blocked = |reason: &str| {
        (
            Claim::Blocked {
                reason: reason.to_owned(),
                cause: None,
            },
            None,
        )
    };
    let (claim, saved) = match entry {
        None => blocked("command_unavailable"),
        Some(entry) if schedules::is_service(entry) => blocked("service_only"),
        Some(entry) => match bind(entry) {
            Err(refusal) => blocked(&refusal.code),
            Ok(saved) => {
                (
                    Claim::Run {
                        run: Box::new(ScheduledRun {
                            run_id: run_id.clone(),
                            command_id: row.command_id.clone(),
                            root_id: entry.root.root_id.clone(),
                            path: entry.path.clone(),
                            name: entry.name.clone().unwrap_or_default(),
                            title: entry.title.clone(),
                            requested_at: now,
                            full_file_revision: entry
                                .full_file_revision
                                .clone()
                                .unwrap_or_default(),
                            executable_digest: entry.executable_digest.clone().unwrap_or_default(),
                            schema_digest: entry.schema_digest.clone().unwrap_or_default(),
                            inputs_json: serde_json::to_string(&gates::masked_inputs(
                                &saved.as_bound(),
                            ))
                            .unwrap_or_default(),
                            flow: matches!(saved, schedules::Saved::Flow(_)),
                        }),
                        // Decided with the store held, below.
                        max_queued: 0,
                        queue_full_json: String::new(),
                        skip_when_ahead: false,
                    },
                    Some(saved),
                )
            }
        },
    };
    // The preparation is held before the claim commits, so an executor that reaches the run
    // right after the commit finds it.
    if let Some(saved) = saved {
        schedules::hold(shared, &run_id, saved);
        // What the occurrence rests on is settled here, and its boundary never switches it.
        crate::executor::hold_basis(shared, &run_id, resting == Resting::WithoutApproval);
    }
    let (id, revision) = (row.schedule_id.clone(), row.revision);
    let quietly = row.definition.overlap_in_force() == Overlap::SkipQuietly;
    let command_id = row.command_id.clone();
    let mut claim = claim;
    let held = Arc::clone(shared);
    let outcome = shared
        .with_store(move |store| {
            // The queue's limit and whether the command allows parallel runs are read with the
            // store held, so the claim meets the settings and the chain of one moment.
            if let Claim::Run {
                run,
                max_queued,
                queue_full_json,
                skip_when_ahead,
            } = &mut claim
            {
                *max_queued = held.limits.queued();
                *queue_full_json = queue_full(*max_queued, &run.run_id);
                if quietly {
                    *skip_when_ahead =
                        !ChainView::new(&store.records()?).parallel_runs(&command_id);
                }
            }
            store.claim_occurrence(&id, revision, due, &claim, now, &mut stored::never)
        })
        .await?
        .map_err(|e| e.to_string());
    if !matches!(outcome, Ok(ClaimOutcome::Queued)) {
        schedules::release(shared, &run_id);
    }
    outcome.map(drop)
}

/// The refusal recorded on an occurrence's run when the queue has no room under `limit`.
fn queue_full(limit: u64, run_id: &str) -> String {
    let mut refusal = error::error(
        "queue_full",
        "The run queue is full.",
        None,
        json!({"limit": limit}),
    );
    refusal
        .details
        .insert("run_id".to_owned(), Value::String(run_id.to_owned()));
    serde_json::to_string(&refusal).unwrap_or_default()
}

/// The scheduler's own facts at a scheduled run's dispatch boundary, checked before every gate
/// (`spec/scheduling/occurrences.md`): the schedule still exists, the run's revision is current,
/// the schedule is not paused, it doesn't need review (`superseded`, `file_changed`, and for a
/// flow `child_changed`; `eligibility_changed` for a version that ran without approval and no
/// longer does), the run is not later than its missed-run policy allows, and, for a
/// schedule that skips overlaps quietly, no run of the command is ahead of it. `overlapping`
/// says whether one is ahead while the command doesn't allow parallel runs, as the conflict
/// check reads it; `facts` are the boundary's own, read in its transaction. A failure is the
/// reason, and the cause, its occurrence is blocked with.
pub(crate) fn boundary_block(
    shared: &Shared,
    occurrence: &OccurrenceFacts,
    facts: &DispatchFacts,
    overlapping: bool,
    now: i64,
) -> Option<(String, Option<String>)> {
    let (records, profiles) = (&facts.records, &facts.profiles);
    let schedule = &occurrence.schedule;
    if schedule.state == row_state::REMOVED {
        return Some(("removed".to_owned(), None));
    }
    if occurrence.revision != schedule.revision {
        return Some(("revised".to_owned(), None));
    }
    if schedule.state == row_state::PAUSED {
        return Some(("paused".to_owned(), schedule.pause_reason.clone()));
    }
    if crate::executor::held_basis(shared, &facts.run.run_id) == Some(EligibilityBasis::Ordinary) {
        // The run rests on its version running without approval, so nothing an approval of the
        // command says bears on it.
        if !still_without_approval(shared, facts) {
            return Some((
                "needs_review".to_owned(),
                Some("eligibility_changed".to_owned()),
            ));
        }
    } else if let Some(cause) = review_cause(shared, schedule, records, profiles, facts) {
        return Some(("needs_review".to_owned(), Some(cause.to_owned())));
    }
    if now - occurrence.due_at > occurrences::allowed_lateness(&missed_policy(schedule)) {
        let previous = shared
            .scheduler_readings
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone();
        let cause = cause(
            previous.as_ref(),
            &shared.clock.readings(),
            occurrence.due_at,
        );
        return Some(("missed".to_owned(), Some(cause.to_owned())));
    }
    if overlapping && schedule.definition.overlap_in_force() == Overlap::SkipQuietly {
        return Some(("overlap".to_owned(), None));
    }
    None
}

/// The block of a scheduled run held on no approval, whose gates refused it because its file
/// changed: they read the file from disk, which can hold an edit the catalogue [`boundary_block`]
/// reads doesn't yet. The basis it was claimed on no longer holds, so its occurrence needs review
/// and the run is cancelled, as when the catalogue serves the edit first
/// (`spec/scheduling/occurrences.md`, from occurrence to run). None for any other refusal, and for
/// a run that rests on an approval, whose admission gate's refusal stands.
pub(crate) fn changed_file_block(
    shared: &Shared,
    run_id: &str,
    refusal: &ProtocolError,
) -> Option<(String, Option<String>)> {
    let without_approval =
        crate::executor::held_basis(shared, run_id) == Some(EligibilityBasis::Ordinary);
    (without_approval && refused_for_a_changed_file(refusal)).then(|| {
        (
            "needs_review".to_owned(),
            Some("eligibility_changed".to_owned()),
        )
    })
}

/// Whether a gate refused because the version it read isn't the one the run was requested for.
fn refused_for_a_changed_file(refusal: &ProtocolError) -> bool {
    refusal.code == "not_approved"
        && refusal
            .details
            .get("reason")
            .and_then(|reason| reason.as_str())
            == Some("changed_since_approval")
}

/// Why a schedule that rests on its command's approval needs review now, if it does. Any other
/// failure of the approval is the admission gate's to refuse.
fn review_cause(
    shared: &Shared,
    schedule: &ScheduleRow,
    records: &[ChainRecord],
    profiles: &[ProfileRow],
    facts: &DispatchFacts,
) -> Option<&'static str> {
    if superseded(shared, schedule, records) {
        return Some("admission_superseded");
    }
    if file_changed(shared, schedule, records) {
        return Some("file_changed");
    }
    // A flow whose pin no longer holds is back to review: its run is cancelled here rather than
    // refused by its admission gate, so a schedule under review never leaves a refused run. A
    // changed child that needs no approval holds its pin.
    let protection = crate::access::protection(records, facts.integrity, &shared.user.home);
    let without_approval =
        crate::executor::unapproved(shared, &facts.exported, &facts.keyed, &facts.declined).map(
            |unapproved| WithoutApproval {
                unapproved,
                protection: &protection,
            },
        );
    if crate::ops::pin_changed(
        shared,
        records,
        profiles,
        without_approval,
        &schedule.command_id,
    ) {
        return Some("child_changed");
    }
    // Nothing ever approved the command, so the schedule ran without approval until its version
    // stopped qualifying. No approval was there to change.
    let approved = records.iter().any(|record| {
        matches!(&record.payload, Payload::Admission(admission)
            if admission.command_id == schedule.command_id)
    });
    (schedule.position.is_some() && !approved && shared.unapproved.is_some())
        .then_some("eligibility_changed")
}

/// Whether the version a scheduled run was claimed for is still the present one and still runs
/// without approval with nobody there, as the boundary's transaction reads it. Its inputs, its
/// prepared invocation and a flow's children are the gates' to judge.
fn still_without_approval(shared: &Shared, facts: &DispatchFacts) -> bool {
    let Some(unapproved) =
        crate::executor::unapproved(shared, &facts.exported, &facts.keyed, &facts.declined)
    else {
        return false;
    };
    let protection = crate::access::protection(&facts.records, facts.integrity, &shared.user.home);
    let catalogue = shared.catalogue();
    schedules::present_entry(&catalogue, &facts.run.command_id).is_some_and(|entry| {
        entry.executable_digest.as_deref() == Some(facts.run.executable_digest.as_str())
            && unapproved_schedules::run_setting(entry) == Some(RunSetting::Automatic)
            && crate::unapproved::runs_without_approval(
                entry,
                &ChainView::new(&facts.records),
                &WithoutApproval {
                    unapproved,
                    protection: &protection,
                },
            )
    })
}

/// Whether a schedule enabled apart from its command's file names a superseded generation while
/// the current one still admits the command's present file, so its occurrence needs review
/// (`spec/scheduling/reasons.json`, `needs_review`). A schedule of the file never is: the
/// approval in force is its enablement. A revoked generation, a replaced chain or a changed
/// file fail the admission gate instead.
fn superseded(shared: &Shared, schedule: &ScheduleRow, records: &[ChainRecord]) -> bool {
    if schedule.position.is_some() {
        return false;
    }
    let chain = ChainView::new(records);
    let (Some(enablement), Some(current)) = (
        chain.schedule_enablement(&schedule.schedule_id),
        chain.admission(&schedule.command_id),
    ) else {
        return false;
    };
    let catalogue = shared.catalogue();
    enablement.payload.generation != Some(current.payload.generation)
        && !chain.admission_revoked(&schedule.command_id, current.payload.generation)
        && schedules::present_digest(&catalogue, &schedule.command_id)
            == Some(current.payload.executable_digest.as_str())
}

/// Whether a schedule of its command's file finds the file changed while the approval in force
/// still stands, so nothing runs from the changed file until a person approves its version
/// (`spec/scheduling/reasons.json`, `needs_review`). A revoked generation or a replaced chain
/// fail the admission gate instead.
fn file_changed(shared: &Shared, schedule: &ScheduleRow, records: &[ChainRecord]) -> bool {
    if schedule.position.is_none() {
        return false;
    }
    let chain = ChainView::new(records);
    let Some(current) = chain.admission(&schedule.command_id) else {
        return false;
    };
    let catalogue = shared.catalogue();
    !chain.admission_revoked(&schedule.command_id, current.payload.generation)
        && schedules::present_digest(&catalogue, &schedule.command_id)
            .is_some_and(|present| present != current.payload.executable_digest)
}

/// The group of due instants a paused schedule's decision records: those after its cursor.
pub(crate) fn paused_group(row: &ScheduleRow, now: i64) -> Option<Group> {
    if row.state != row_state::PAUSED {
        return None;
    }
    let due = Recurrence::new(&row.definition.timing)
        .ok()?
        .summary(row.cursor_due_at, now)?;
    Some(Group {
        first: due.first,
        last: due.last,
        count: due.count,
    })
}

fn schedule_not_found() -> Box<ProtocolError> {
    error::error(
        "not_found",
        "No schedule has that ID.",
        Some("/params/schedule_id"),
        json!({"resource": "schedule"}),
    )
}

/// A decision checked against the rules, before anything is written: what it appends and the
/// change it makes to the schedule's row.
struct Prepared {
    decided: Decided,
    payload: Option<Payload>,
    write: ScheduleWrite,
}

impl Prepared {
    /// Whether the record the decision appends needs a presence assertion: neither a pause's
    /// nor a resume's does (`spec/policy/records.json`).
    fn requires_presence(&self) -> bool {
        schedules::requires_presence(self.decided.record)
    }
}

/// Checks a person's decision about a schedule against the rules of
/// `spec/scheduling/schedules.md`, with the scheduler held: the schedule is evaluated first, so
/// what came due before the decision is settled under the rules in force until then. Nothing is
/// written here.
async fn prepare(
    shared: &Arc<Shared>,
    schedule_id: &str,
    decision: &Decision,
) -> Result<Prepared, Box<ProtocolError>> {
    if let Some((lockdown, _)) = shared.lockdown() {
        return Err(gates::lockdown_refusal(lockdown));
    }
    evaluate_held(shared).await.map_err(internal)?;
    let id = schedule_id.to_owned();
    let held = Arc::clone(shared);
    let (row, records, last_generation, profiles, admitted, conditions, without_approval) = shared
        .with_store(move |store| {
            let row = store.schedule(&id)?;
            let records = store.records()?;
            let admitted = match &row {
                Some(row) => {
                    schedules::admitted_source(store, &ChainView::new(&records), &row.command_id)?
                }
                None => None,
            };
            let last_generation = match &row {
                Some(row) => schedules::last_generation(store, row)?,
                None => None,
            };
            let conditions = unapproved_schedules::Facts::of(&held, store)?;
            let without_approval = runs_without_approval(&held, store, row.as_ref())?;
            Ok::<_, StoreError>((
                row,
                records,
                last_generation,
                store.profiles()?,
                admitted,
                conditions,
                without_approval,
            ))
        })
        .await
        .map_err(internal)?
        .map_err(|e| internal(e.to_string()))?;
    let row = row.ok_or_else(schedule_not_found)?;
    let chain = ChainView::new(&records);
    let catalogue = shared.catalogue();
    let standing = schedules::standing(
        &row,
        &chain,
        last_generation,
        schedules::present_digest(&catalogue, &row.command_id),
        &schedules::pins_changed_of(
            shared,
            &records,
            &profiles,
            conditions.as_ref().map(unapproved_schedules::Facts::view),
            &row.command_id,
        ),
        without_approval,
    )
    .ok_or_else(schedule_not_found)?;
    let entry = schedules::present_entry(&catalogue, &row.command_id);
    let (facts, unattended) = schedules::judged_facts(
        shared,
        &catalogue,
        &records,
        &profiles,
        &row.command_id,
        admitted.as_deref(),
        conditions.as_ref(),
        conditions
            .as_ref()
            .map(crate::unapproved_schedules::Facts::view),
    );
    let covering = conditions.as_ref().filter(|_| facts.without_approval);
    let decided = schedules::decide(
        &standing,
        row.revision,
        &row.definition.inputs,
        &facts,
        decision,
        &|inputs| {
            schedules::inputs_covered(shared, &chain, entry, &row.command_id, inputs, covering)
        },
    )
    .map_err(|refusal| {
        refusal.error_of(
            row.position.map(|position| position + 1),
            unattended.as_ref(),
        )
    })?;

    let now = shared.now_ms();
    let group = paused_group(&row, now);
    // Only a pause and a resume are accepted: the rules refuse every other kind.
    let change = match decision {
        Decision::Pause { .. } => ScheduleChange::Pause {
            cause: "person".to_owned(),
        },
        Decision::Resume { .. } if decided.record.is_some() => ScheduleChange::Enable { group },
        Decision::Resume { .. } => ScheduleChange::Resume { group },
    };
    // Only a pause appends an enablement that isn't enabled, and only it carries the choice for
    // the schedule's running flows.
    let running_flows = RunningFlowsFinish::recorded(decision.running_flows());
    let payload = match decided.record {
        Some(Record::Enablement {
            enabled,
            generation,
        }) => Some(Payload::ScheduleEnablement(ScheduleEnablement {
            command_id: row.command_id.clone(),
            enabled,
            generation,
            running_flows: running_flows.filter(|_| !enabled),
            schedule_id: row.schedule_id.clone(),
        })),
        None => None,
    };
    let write = ScheduleWrite {
        schedule_id: row.schedule_id.clone(),
        expect_state: row.state.clone(),
        expect_revision: row.revision,
        change,
        at: now,
    };
    Ok(Prepared {
        decided,
        payload,
        write,
    })
}

/// Whether the schedule runs without approval now (`unapproved_schedules::enabled`).
fn runs_without_approval(
    shared: &Shared,
    store: &Store,
    row: Option<&ScheduleRow>,
) -> Result<bool, StoreError> {
    Ok(
        !unapproved_schedules::enabled(shared, store, row.map_or(&[], std::slice::from_ref))?
            .is_empty(),
    )
}

/// A decision that appends no record carries no presence: no challenge could be consumed by it.
fn no_record(field: &str) -> Box<ProtocolError> {
    decisions::invalid(
        field,
        "This decision about a schedule appends no record, so no presence assertion binds it.",
    )
}

/// The payload a decision about a schedule would append now, for `decision.challenge`: its
/// record. A decision that appends none has nothing to bind a challenge to.
pub(crate) async fn challenge_payload(
    shared: &Arc<Shared>,
    choice: &ScheduleChoice,
) -> Result<Payload, Box<ProtocolError>> {
    let held = shared.scheduler.lock().await;
    let prepared = prepare(shared, &choice.schedule_id, &choice.decision).await;
    drop(held);
    // The challenge names the decision under its `schedule` member.
    let payload = prepared
        .map_err(|mut error| {
            if let Some(field) = error.field.as_mut()
                && let Some(rest) = field.strip_prefix("/params/decision")
            {
                *field = format!("/params/schedule/decision{rest}");
            }
            error
        })?
        .payload
        .ok_or_else(|| no_record("/params/schedule/decision"))?;
    Ok(payload)
}

/// `decision.schedule`: a person's decision about a schedule, made through the approval
/// channel. The rules are checked first, then the presence an enabling record needs; the record
/// is appended with the schedule's row, consuming the challenge in the same transaction, or the
/// row changed alone; and the schedule is evaluated again. A refusal appends and changes
/// nothing.
pub(crate) async fn decide(
    shared: &Arc<Shared>,
    params: &Map<String, Value>,
) -> Result<Map<String, Value>, Box<ProtocolError>> {
    schedules::decided_kind(params.get("decision"), "/params/decision")?;
    let params: DecisionScheduleParams = parse_params(params)?;
    let held = shared.scheduler.lock().await;
    let prepared = prepare(shared, &params.schedule_id, &params.decision).await?;
    if prepared.payload.is_none() && params.presence.is_some() {
        return Err(no_record("/params/presence"));
    }
    let required = prepared.requires_presence();
    let pausing = matches!(params.decision, ScheduleDecision::Pause { .. });
    let now = prepared.write.at;
    let owner = Arc::clone(shared);
    let Prepared {
        decided,
        payload,
        write,
    } = prepared;
    let presence = params.presence;
    let written = shared
        .with_store(move |store| {
            let Some(payload) = payload else {
                return match store.change_schedule(&write) {
                    Ok(()) => Ok(None),
                    Err(error) => Err(written_error(error)),
                };
            };
            let fingerprint = presence::decision_fingerprint(&payload);
            let required = required
                || (pausing
                    && crate::presence_settings::asked(
                        store,
                        overcoil_protocol::presence::PresenceDecision::PauseSchedules,
                    )?);
            let challenge = decisions::checked_presence(
                &owner,
                store,
                required,
                presence.as_ref(),
                &fingerprint,
                now,
            )?;
            let record = store
                .append_schedule_decision(vec![payload], &write, challenge.as_deref(), now)
                .map_err(written_error)?
                .pop()
                .ok_or_else(|| internal("the append wrote no record".to_owned()))?;
            Ok(Some((record, fingerprint)))
        })
        .await
        .map_err(internal)??;
    evaluate_held(shared).await.map_err(internal)?;
    drop(held);
    shared.waiter.nudge();
    shared.executor.notify_one();
    let schedule = match decided.standing {
        Some(_) => schedule_now(shared, &params.schedule_id).await?,
        None => None,
    };
    let (seq, recorded_at, decision_fingerprint) = match written {
        Some((record, fingerprint)) => (
            Some(record.seq),
            Some(record.recorded_at),
            Some(fingerprint),
        ),
        None => (None, None, None),
    };
    decisions::to_map(&DecisionScheduleResult {
        schedule_id: params.schedule_id,
        seq,
        recorded_at,
        decision_fingerprint,
        schedule,
    })
}

/// What a store refusal of a decision's write means to the person: the schedule changed since
/// the rules were checked, the chain went into lockdown, or a presence challenge was spent.
fn written_error(error: StoreError) -> Box<ProtocolError> {
    match error {
        StoreError::ScheduleChanged { .. } => {
            schedules::Refusal::Schedule("state_mismatch").error()
        }
        other => decisions::store_error(other),
    }
}

/// The schedule object as it stands now, or none for a schedule no longer listed.
pub(crate) async fn schedule_now(
    shared: &Arc<Shared>,
    schedule_id: &str,
) -> Result<Option<Schedule>, Box<ProtocolError>> {
    let id = schedule_id.to_owned();
    let held = Arc::clone(shared);
    let (row, records, last_generation, profiles, without_approval, conditions) = shared
        .with_store(move |store| {
            let row = store.schedule(&id)?;
            let last_generation = match &row {
                Some(row) => schedules::last_generation(store, row)?,
                None => None,
            };
            let without_approval = runs_without_approval(&held, store, row.as_ref())?;
            let records = store.records()?;
            let conditions = Read::of(&held, store, &records)?;
            Ok::<_, StoreError>((
                row,
                records,
                last_generation,
                store.profiles()?,
                without_approval,
                conditions,
            ))
        })
        .await
        .map_err(internal)?
        .map_err(|e| internal(e.to_string()))?;
    let chain = ChainView::new(&records);
    let catalogue = shared.catalogue();
    Ok(row.and_then(|row| {
        schedules::standing(
            &row,
            &chain,
            last_generation,
            schedules::present_digest(&catalogue, &row.command_id),
            &schedules::pins_changed_of(
                shared,
                &records,
                &profiles,
                conditions.as_ref().map(Read::view),
                &row.command_id,
            ),
            without_approval,
        )
        .map(|standing| schedules::schedule_object(&row, &standing))
    }))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn reading(wall_ms: i64, continuous_ms: i64, uptime_ms: i64) -> Readings {
        Readings {
            wall_ms,
            continuous_ms,
            uptime_ms,
            boot: "boot".to_owned(),
        }
    }

    /// Only a changed file sends a refused scheduled run to review; every other refusal keeps its
    /// code.
    #[test]
    fn only_a_changed_file_is_a_refusal_for_a_changed_file() {
        let refused = |code: &str, reason: &str| {
            super::refused_for_a_changed_file(&crate::error::error(
                code,
                "Refused.",
                None,
                serde_json::json!({"reason": reason}),
            ))
        };
        assert!(refused("not_approved", "changed_since_approval"));
        for reason in [
            "child_changed",
            "revoked",
            "never_approved",
            "secret_not_granted",
        ] {
            assert!(!refused("not_approved", reason), "{reason}");
        }
        assert!(!refused("command_unavailable", "changed_since_approval"));
    }

    /// An asleep reading holds for at most the bound of awake time in a row, measured on the clock
    /// that stops while the Mac sleeps, so a real sleep between two readings never counts; the
    /// first evaluation past it is released once and the rest of the row isn't held. Another
    /// reading or a new boot session starts the row again, and a dark wake holds with no bound.
    #[test]
    fn an_asleep_reading_holds_only_within_its_bound_of_awake_time() {
        let mut run = None;
        let at = |uptime_ms| reading(0, uptime_ms, uptime_ms);
        let asleep = Hold::Held(HeldFor::Asleep);
        assert_eq!(hold_for(Power::Asleep, &at(1_000), &mut run), asleep);
        // A night asleep between two readings adds nothing to the awake time.
        let after_sleep = reading(36_000_000, 36_001_000, 2_000);
        assert_eq!(hold_for(Power::Asleep, &after_sleep, &mut run), asleep);
        assert_eq!(
            hold_for(Power::Asleep, &at(1_000 + ASLEEP_HOLD_MAX_MS - 1), &mut run),
            asleep
        );
        assert_eq!(
            hold_for(Power::Asleep, &at(1_000 + ASLEEP_HOLD_MAX_MS), &mut run),
            Hold::Released
        );
        assert_eq!(
            hold_for(Power::Asleep, &at(1_000 + 3 * ASLEEP_HOLD_MAX_MS), &mut run),
            Hold::None
        );
        // A full wake ends the row; the next asleep reading starts a new one.
        assert_eq!(
            hold_for(Power::FullyAwake, &at(500_000), &mut run),
            Hold::None
        );
        assert_eq!(hold_for(Power::Asleep, &at(500_001), &mut run), asleep);
        // A dark wake holds however long it lasts, and ends the row too.
        for uptime in [600_000, 600_000 + 10 * ASLEEP_HOLD_MAX_MS] {
            assert_eq!(
                hold_for(Power::DarkWake, &at(uptime), &mut run),
                Hold::Held(HeldFor::DarkWake)
            );
        }
        assert_eq!(run, None);
        // A new boot session's uptime starts again, and so does the row.
        assert_eq!(hold_for(Power::Asleep, &at(900_000), &mut run), asleep);
        let rebooted = Readings {
            boot: "another".to_owned(),
            ..at(1_000)
        };
        assert_eq!(hold_for(Power::Asleep, &rebooted, &mut run), asleep);
        assert_eq!(
            hold_for(Power::Asleep, &at(1_000 + ASLEEP_HOLD_MAX_MS - 1), &mut run),
            Hold::Held(HeldFor::Asleep),
            "a reading from another session starts the row again"
        );
    }

    /// Uptime can read ahead of the clock that counts sleep: on a machine that hasn't slept,
    /// the two are read one after the other and the rate adjustments of the time service apply
    /// to one only. The cause reads how their difference changed, so an offset of either sign
    /// labels neither a sleep nor a clock set, and a real sleep still shows.
    #[test]
    fn uptime_ahead_of_the_continuous_clock_labels_nothing() {
        let previous = reading(1_000_000, 50_000, 50_003);
        let now = reading(1_060_000, 110_000, 110_004);
        assert_eq!(cause(Some(&previous), &now, 1_059_000), "late");

        // The offset drifts by up to the tolerance between readings and still labels nothing.
        let drifted = reading(1_060_000, 110_000, 110_000 + 3 + STEP_TOLERANCE_MS);
        assert_eq!(cause(Some(&previous), &drifted, 1_059_000), "late");

        // Five seconds asleep between the readings, with uptime ahead in both.
        let woke = reading(1_065_000, 115_000, 110_004);
        assert_eq!(cause(Some(&previous), &woke, 1_059_000), "asleep");
    }
}
