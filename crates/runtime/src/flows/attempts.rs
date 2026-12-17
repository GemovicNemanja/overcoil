//! Polls and retries (`spec/format/flows.md`, polls and retries; `spec/storage/transactions.md`,
//! step.claim, step.finish and park.end): what a step run's end does when its step polls or
//! retries, and how the coordinator takes the next attempt up.
//!
//! A poll is one step run with an attempt record per attempt. Each attempt's end either ends the
//! poll, when the attempt failed, its `until` held over its accepted outputs or its next attempt
//! would be due once `max_seconds` has passed since its first attempt started, or parks the
//! instance on `next_attempt` with the run still `running` and no process, once the attempt's
//! result file and artifacts are removed. A retried step's run that ended in a state its `retry`
//! lists, within its `attempts`, parks its instance for `delay_seconds`, or leaves it pending
//! when there is none, and its next attempt is a run of its own; a run anything but its own
//! timeout stopped, such as its flow's deadline, a cancellation or a restart, is never retried.
//! Between attempts nothing runs, so nothing holds a process, a running slot or a confirmation,
//! and a stop of the flow settles the instance `ran`, failed (`step.settle`, `flow.deadline`), a
//! clean-up step's included.

use std::path::Path;
use std::sync::Arc;

use serde_json::{Map, Value};

use overcoil_engine::result::ResultStatus;
use overcoil_engine::verify;
use overcoil_store::chain::StoreError;
use overcoil_store::flows::{
    AttemptEnd, AttemptRow, ClaimOutcome, FlowClock, Instance, InstanceRow, Lane, StepNext,
    StepRunRow, StoppedBy, never,
};
use overcoil_store::open::Store;
use overcoil_store::runs::{Finish, RunRow};

use super::plan::{Plan, Poll, Retry};
use super::{Claimed, View};
use crate::server::Shared;

/// What a step run's end does to its instance.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Next {
    /// A step run that is no poll's: its instance settles, or waits for its retry.
    Step(StepNext),
    /// A poll's attempt that ends the poll: its run ends with this attempt's outcome and result,
    /// and its instance settles `ran`, failed or not.
    PollEnds { end: AttemptEnd, failed: bool },
    /// A poll's attempt the poll follows with another: the instance parks on `next_attempt` for
    /// the interval, and the run stays `running` with no process.
    PollGoesOn { end: AttemptEnd, interval_ms: i64 },
}

impl Next {
    /// Whether the instance parks on `next_attempt`, a new wake the scheduler's waiter waits for.
    pub(crate) const fn parks(&self) -> bool {
        match self {
            Self::Step(StepNext::Retry { delay_ms }) => *delay_ms > 0,
            Self::PollGoesOn { .. } => true,
            Self::Step(StepNext::Settle { .. }) | Self::PollEnds { .. } => false,
        }
    }
}

/// The plan of a flow's run, read from the revision its boundary captured; none when that can't
/// be read back.
pub(crate) fn plan_of(store: &Store, flow_run_id: &str) -> Result<Option<Plan>, StoreError> {
    let (Some(run), Some(recorded)) =
        (store.run(flow_run_id)?, store.dispatch_record(flow_run_id)?)
    else {
        return Ok(None);
    };
    Ok(store
        .revision_source(
            &run.command_id,
            &recorded.invocation.command.full_file_revision,
        )?
        .flatten()
        .and_then(|bytes| super::parse_plan(&bytes))
        .map(|(plan, _)| plan))
}

/// Whether a run's end fails its step: it ended in another state than `succeeded`, or its task
/// outcome is `failed` (`spec/format/flows.md`, failure).
pub(crate) fn failed(finish: &Finish) -> bool {
    finish.state != "succeeded"
        || finish.result_status.as_deref() == Some(ResultStatus::Failed.as_str())
}

/// What the end of `run_id`, a step run that isn't detached, does to its instance, read in the
/// hold on the store its finish then commits in; none for any other run. A step run its flow's
/// deadline stopped ends `timed_out`, as its flow does (`spec/results/flows.md`), and a service
/// its scope's end stopped after it reported ready ends `succeeded`, which `finish` is changed to
/// here.
pub(crate) fn step_end(
    store: &Store,
    run_id: &str,
    finish: &mut Finish,
    clock: &FlowClock,
) -> Result<Option<Next>, StoreError> {
    let Some(step_run) = store.step_parent(run_id)?.filter(|step| !step.detached()) else {
        return Ok(None);
    };
    // A stop that isn't a cancellation ends the run as its cause does
    // (`spec/environment/baseline.md`, stopping a run): the flow's deadline as a timeout, and a
    // scope's end a service that had reported ready as one that served until it was no longer
    // needed.
    if finish.state == "cancelled" {
        match step_run.stopped_by {
            Some(StoppedBy::FlowDeadline) => "timed_out".clone_into(&mut finish.state),
            Some(StoppedBy::ScopeEnd) if step_run.ready_at.is_some() => {
                "succeeded".clone_into(&mut finish.state);
            }
            _ => {}
        }
    }
    let plan = plan_of(store, &step_run.instance.flow_run_id)?;
    let step = plan
        .as_ref()
        .and_then(|plan| plan.step(&step_run.instance.step));
    let failed = failed(finish);
    let attempts = store.poll_attempts(run_id)?;
    if !attempts.is_empty() {
        return Ok(Some(match step.and_then(|step| step.poll.as_ref()) {
            Some(poll) => poll_end(poll, &attempts, finish, failed, clock),
            // A poll whose captured source can't be read back has no next attempt.
            None => Next::PollEnds {
                end: attempt_end(finish, None),
                failed: true,
            },
        }));
    }
    Ok(Some(Next::Step(
        match step.and_then(|step| step.retry.as_ref()) {
            Some(retry) if retries(retry, &step_run, &finish.state) => StepNext::Retry {
                delay_ms: retry.delay_ms,
            },
            _ => StepNext::Settle { failed },
        },
    )))
}

/// Whether a step run's end is followed by its retry: it ended in a state `retry` lists, as
/// attempt `attempts` or earlier, so another may follow, and nothing but its own timeout stopped
/// it, which a retry follows when its states list `timed_out`.
fn retries(retry: &Retry, step_run: &StepRunRow, state: &str) -> bool {
    step_run
        .stopped_by
        .is_none_or(|by| by == StoppedBy::Timeout)
        && retry.states.iter().any(|listed| listed == state)
        && step_run.attempt <= retry.attempts
}

fn attempt_end(finish: &Finish, until_held: Option<bool>) -> AttemptEnd {
    AttemptEnd {
        state: finish.state.clone(),
        ended_at: finish.ended_at,
        until_held,
        rejection_json: finish.rejection_json.clone(),
    }
}

/// A poll's attempt's end: whether its `until` held over its accepted outputs, none for an
/// attempt that ended without accepted outputs, and whether the poll ends or goes on. It ends
/// when the attempt failed, its `until` held, or its next attempt would be due once `max_seconds`
/// has passed since its first attempt started, so no attempt starts past the bound.
fn poll_end(
    poll: &Poll,
    attempts: &[AttemptRow],
    finish: &Finish,
    failed: bool,
    clock: &FlowClock,
) -> Next {
    let until_held = finish
        .reported
        .as_ref()
        .and_then(|reported| reported.outputs_json.as_deref())
        .and_then(|json| serde_json::from_str::<Map<String, Value>>(json).ok())
        .map(|outputs| verify::evaluate(&poll.until, Some(&Value::Object(outputs))).passed);
    let end = attempt_end(finish, until_held);
    let held = until_held == Some(true);
    let next_past_bound = bound_passed(attempts, clock, poll.max_ms.saturating_sub(poll.every_ms));
    if failed || held || next_past_bound {
        Next::PollEnds {
            end,
            failed: failed || !held,
        }
    } else {
        Next::PollGoesOn {
            end,
            interval_ms: poll.every_ms,
        }
    }
}

/// Whether `max_ms` has passed on the flow's clock since the earliest attempt that started: its
/// continuous reading decides within its boot session, and its wall-clock start in a later one,
/// or when it has none, as a re-anchored reading would (decision 0017, point 5).
pub(crate) fn bound_passed(attempts: &[AttemptRow], clock: &FlowClock, max_ms: i64) -> bool {
    let Some(first) = attempts.iter().find(|attempt| attempt.started_at.is_some()) else {
        return false;
    };
    match (&first.started_boot, first.started_continuous_ms) {
        (Some(boot), Some(started)) if *boot == clock.boot => {
            clock.continuous_ms.saturating_sub(started) >= max_ms
        }
        _ => first
            .started_at
            .is_some_and(|started| clock.wall_ms.saturating_sub(started) >= max_ms),
    }
}

/// Before a poll's next attempt: removes what the attempt left in the run's directory, its result
/// file and everything in its artifact directory among it, so the run keeps only its last
/// attempt's (`spec/results/flows.md`, polls and retries). The next attempt creates the directory
/// again and writes its own input files and script; a link in the directory's place is removed
/// as a link. An absent directory is already clear.
pub(crate) fn clear_attempt(run_dir: &Path) -> std::io::Result<()> {
    match std::fs::symlink_metadata(run_dir) {
        Ok(meta) if meta.is_dir() => std::fs::remove_dir_all(run_dir),
        Ok(_) => std::fs::remove_file(run_dir),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(error) => Err(error),
    }
}

impl Next {
    /// What a poll's attempt the poll would follow with another does once its run's directory
    /// was cleared or not: a next attempt over what this one left could read its result file or
    /// admit its artifacts, so a directory that couldn't be cleared ends the poll, failed.
    pub(crate) fn once_cleared(self, cleared: bool) -> Self {
        match self {
            Self::PollGoesOn { end, .. } if !cleared => Self::PollEnds { end, failed: true },
            next => next,
        }
    }
}

/// Whether a run crossed its boundary: it reached `starting`, or was cancelled after it.
pub(crate) fn crossed(run: &RunRow) -> bool {
    match run.state.as_str() {
        "requested" | "awaiting_confirmation" | "queued" | "rejected" => false,
        "cancelled" => run.cancel_before_dispatch == Some(false),
        _ => true,
    }
}

impl View {
    /// Whether a pending instance is between a poll's or a retry's attempts: a run of it that
    /// isn't detached crossed its boundary, so it has started, and a failure elsewhere never
    /// keeps it from its next attempt.
    pub(super) fn between_attempts(&self, instance: &Instance) -> bool {
        self.runs_of(instance)
            .iter()
            .filter_map(|step_run| self.runs.get(&step_run.run_id))
            .any(crossed)
    }

    /// The latest run of an instance, as its row reads.
    pub(super) fn latest_row(&self, instance: &Instance) -> Option<&RunRow> {
        self.runs.get(&self.latest_run(instance)?.run_id)
    }

    /// Whether the instance is a poll's whose run is between its attempts: its latest run is
    /// still `running` while the instance is pending for its next attempt.
    pub(super) fn poll_between(&self, row: &InstanceRow) -> Option<&RunRow> {
        self.latest_row(&row.instance)
            .filter(|run| row.lane == Lane::Pending && run.state == "running")
    }
}

/// Whether a parked instance's end is due on the flow's clock, a park on `next_attempt`'s or one
/// on the person's, whichever ends there or just after.
pub(super) fn parks_due(instances: &[InstanceRow], clock: &FlowClock) -> bool {
    instances.iter().any(|row| {
        row.lane == Lane::Parked && row.until.as_ref().is_some_and(|until| clock.is_due(until))
    })
}

/// The `park.end` transaction for the flow's parks due on its clock: one parked on
/// `next_attempt` becomes pending for its next attempt, and a waiting step parked on the person
/// whose end has passed settles skipped with `wait_expired`. Answers whether any park ended.
pub(super) async fn end_parks(
    shared: &Arc<Shared>,
    flow_run_id: &str,
    clock: FlowClock,
) -> Result<bool, String> {
    let id = flow_run_id.to_owned();
    let ended = shared
        .with_store(move |store| store.end_parks(&id, &clock, &mut never))
        .await?
        .map_err(|e| e.to_string())?;
    Ok(!ended.is_empty())
}

/// The `step.claim` transaction for a poll's next attempt: its record queued under the poll's
/// run, which stays `running`, with the inputs bound again held for its boundary. While the
/// runtime drains it writes nothing, as every claim (`super::claim`).
pub(super) async fn claim_next_attempt(
    shared: &Arc<Shared>,
    instance: &Instance,
    run_id: &str,
    state: &str,
    bound: overcoil_engine::bind::Bound,
    at: i64,
) -> Result<Claimed, String> {
    shared
        .preparations
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .insert(run_id.to_owned(), bound);
    let claimed = instance.clone();
    let decide_with = Arc::clone(shared);
    let outcome = shared
        .with_store(move |store| {
            // Read in this hold on the store, which `decision.drain` sets its flag in.
            if decide_with.is_draining() {
                return Ok(None);
            }
            store.claim_poll_attempt(&claimed, at, &mut never).map(Some)
        })
        .await?
        .map_err(|e| e.to_string())?;
    let unclaimed = match outcome {
        Some(ClaimOutcome::Claimed { .. }) => {
            return Ok(Claimed::Run {
                run_id: run_id.to_owned(),
                state: state.to_owned(),
            });
        }
        Some(ClaimOutcome::NotClaimable) => Claimed::Nothing,
        None => Claimed::Drained,
    };
    shared
        .preparations
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .remove(run_id);
    Ok(unclaimed)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn clock(boot: &str, continuous_ms: i64, wall_ms: i64) -> FlowClock {
        FlowClock {
            boot: boot.to_owned(),
            continuous_ms,
            wall_ms,
        }
    }

    fn attempt(started: Option<(i64, Option<(&str, i64)>)>) -> AttemptRow {
        AttemptRow {
            run_id: "run_p".to_owned(),
            attempt: 1,
            claim: 1,
            dispatch: started.map(|_| 1),
            state: if started.is_some() {
                "succeeded"
            } else {
                "cancelled"
            }
            .to_owned(),
            rejection_json: None,
            claimed_at: 0,
            started_at: started.map(|(at, _)| at),
            started_boot: started.and_then(|(_, on)| on.map(|(boot, _)| boot.to_owned())),
            started_continuous_ms: started.and_then(|(_, on)| on.map(|(_, at)| at)),
            ended_at: None,
            until_held: None,
        }
    }

    /// Within the boot session of the first start the continuous clock alone decides, so a wall
    /// clock set back or forward moves nothing; in a later session, or for a start with no
    /// continuous reading, the wall clock does. An attempt that never started counts for nothing.
    #[test]
    fn a_polls_bound_is_measured_on_the_flows_clock() {
        let attempts = [
            attempt(None),
            attempt(Some((1_000_000, Some(("boot", 5_000))))),
            attempt(Some((1_009_000, Some(("boot", 14_000))))),
        ];
        assert!(!bound_passed(
            &attempts,
            &clock("boot", 14_999, 1_000_000),
            10_000
        ));
        assert!(bound_passed(
            &attempts,
            &clock("boot", 15_000, 1_000_000),
            10_000
        ));
        assert!(
            !bound_passed(&attempts, &clock("boot", 6_000, 9_000_000), 10_000),
            "a wall clock set forward moves nothing within the session"
        );
        assert!(!bound_passed(
            &attempts,
            &clock("later", 0, 1_009_999),
            10_000
        ));
        assert!(bound_passed(
            &attempts,
            &clock("later", 0, 1_010_000),
            10_000
        ));
        let unread = [attempt(Some((1_000_000, None)))];
        assert!(bound_passed(&unread, &clock("boot", 0, 1_010_000), 10_000));
        assert!(!bound_passed(
            &[attempt(None)],
            &clock("boot", i64::MAX, 0),
            1
        ));
    }

    fn finish(state: &str, status: Option<&str>, outputs: Option<&str>) -> Finish {
        Finish {
            state: state.to_owned(),
            ended_at: 7,
            exit_code: None,
            signal: None,
            spawn_error: None,
            duration_ms: None,
            stdout: None,
            stderr: None,
            result_file: None,
            result_status: status.map(str::to_owned),
            outputs_accepted: None,
            result: None,
            reported: outputs.map(|json| overcoil_store::runs::Reported {
                outputs_json: (!json.is_empty()).then(|| json.to_owned()),
                deliverables_json: "[]".to_owned(),
            }),
            rejection_json: None,
            artifacts: Vec::new(),
            metadata_only: false,
        }
    }

    fn poll() -> Poll {
        Poll {
            every_ms: 10_000,
            max_ms: 60_000,
            until: overcoil_engine::example::Assertion {
                check: overcoil_engine::example::AssertionCheck::Equals,
                path: "/done".to_owned(),
                artifact: None,
                value: Some(Value::Bool(true)),
                min: None,
                max: None,
                pattern: None,
            },
        }
    }

    /// An attempt whose `until` holds ends the poll, one that fails ends it failed at once, one
    /// whose next attempt would be due once the bound has passed ends it failed, and any other
    /// parks it for the interval. An attempt with no accepted outputs is one whose `until` didn't
    /// hold, and records no `until_held`.
    #[test]
    fn a_polls_attempt_ends_it_or_parks_it() {
        let started = [attempt(Some((0, Some(("boot", 0)))))];
        let now = clock("boot", 30_000, 30_000);
        let decide = |finish: &Finish| poll_end(&poll(), &started, finish, failed(finish), &now);
        let held = finish("succeeded", Some("complete"), Some(r#"{"done": true}"#));
        assert_eq!(
            decide(&held),
            Next::PollEnds {
                end: attempt_end(&held, Some(true)),
                failed: false
            }
        );
        let waiting = finish("succeeded", Some("complete"), Some(r#"{"done": false}"#));
        assert_eq!(
            decide(&waiting),
            Next::PollGoesOn {
                end: attempt_end(&waiting, Some(false)),
                interval_ms: 10_000
            }
        );
        let refused = finish("succeeded", Some("failed"), Some(""));
        assert_eq!(
            decide(&refused),
            Next::PollEnds {
                end: attempt_end(&refused, None),
                failed: true
            }
        );
        let exited = finish("failed", None, Some(""));
        assert_eq!(
            decide(&exited),
            Next::PollEnds {
                end: attempt_end(&exited, None),
                failed: true
            }
        );
        let unstarted = finish("failed", None, None);
        assert_eq!(
            decide(&unstarted),
            Next::PollEnds {
                end: attempt_end(&unstarted, None),
                failed: true
            }
        );
        // Every 10 s for at most 60 s: an attempt ending at 49.999 s is followed by one due
        // before the bound, and one ending at 50 s by none.
        let before = clock("boot", 49_999, 49_999);
        assert_eq!(
            poll_end(&poll(), &started, &waiting, false, &before),
            Next::PollGoesOn {
                end: attempt_end(&waiting, Some(false)),
                interval_ms: 10_000
            }
        );
        for at in [50_000, 60_000] {
            let late = clock("boot", at, at);
            assert_eq!(
                poll_end(&poll(), &started, &waiting, false, &late),
                Next::PollEnds {
                    end: attempt_end(&waiting, Some(false)),
                    failed: true
                },
                "{at}"
            );
        }
    }

    /// A poll whose run's directory couldn't be cleared ends failed instead of going on; every
    /// other end is kept.
    #[test]
    fn a_directory_that_wont_clear_ends_the_poll() {
        let end = attempt_end(&finish("succeeded", None, Some("")), None);
        let goes_on = Next::PollGoesOn {
            end: end.clone(),
            interval_ms: 1,
        };
        assert_eq!(goes_on.clone().once_cleared(true), goes_on);
        assert_eq!(
            goes_on.once_cleared(false),
            Next::PollEnds {
                end: end.clone(),
                failed: true
            }
        );
        let ends = Next::PollEnds { end, failed: false };
        assert_eq!(ends.clone().once_cleared(false), ends);
    }

    fn step_run(attempt: u32, stopped_by: Option<StoppedBy>) -> StepRunRow {
        StepRunRow {
            run_id: "run_r".to_owned(),
            instance: Instance::new("run_f", "build", &[]),
            attempt,
            claim: 1,
            dedupe_key: None,
            stopped_by,
            ready_at: None,
            ready_json: None,
            outputs_json: None,
            deliverables_json: None,
        }
    }

    /// A retry follows a run that ended in a listed state, up to `attempts` more times, never one
    /// something stopped, and never a state it doesn't list.
    #[test]
    fn a_retry_follows_a_listed_state_within_its_attempts() {
        let retry = Retry {
            attempts: 2,
            states: vec!["failed".to_owned()],
            delay_ms: 0,
        };
        assert!(retries(&retry, &step_run(1, None), "failed"));
        assert!(retries(&retry, &step_run(2, None), "failed"));
        assert!(!retries(&retry, &step_run(3, None), "failed"));
        assert!(!retries(&retry, &step_run(1, None), "timed_out"));
        assert!(!retries(&retry, &step_run(1, None), "interrupted_unknown"));
        for by in [
            StoppedBy::FlowDeadline,
            StoppedBy::Cancellation,
            StoppedBy::FlowStopped,
            StoppedBy::Restart,
            StoppedBy::ScopeEnd,
            StoppedBy::ReadinessTimeout,
        ] {
            assert!(!retries(&retry, &step_run(1, Some(by)), "failed"), "{by:?}");
        }
        let timed_out = Retry {
            states: vec!["timed_out".to_owned()],
            ..retry
        };
        assert!(
            retries(
                &timed_out,
                &step_run(1, Some(StoppedBy::Timeout)),
                "timed_out"
            ),
            "a run its own timeout stopped is retried on `timed_out`"
        );
        assert!(!retries(
            &timed_out,
            &step_run(1, Some(StoppedBy::FlowDeadline)),
            "timed_out"
        ));
    }

    /// What an attempt left is gone before the next one, the files it wrote among it, and a link
    /// in the directory's place goes as a link, its target untouched.
    #[test]
    fn an_attempts_files_make_way_for_the_next() {
        let base = std::env::temp_dir().join(format!("oc-attempt-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        let run_dir = base.join("run_p");
        for dir in ["artifacts", "inputs", "tmp"] {
            std::fs::create_dir_all(run_dir.join(dir)).unwrap();
        }
        for file in [
            "result.json",
            "script.bash",
            "artifacts/a.txt",
            "inputs/shape.json",
        ] {
            std::fs::write(run_dir.join(file), b"x").unwrap();
        }
        clear_attempt(&run_dir).unwrap();
        assert!(!run_dir.exists());
        let target = base.join("elsewhere");
        std::fs::create_dir_all(&target).unwrap();
        std::fs::write(target.join("kept.txt"), b"x").unwrap();
        std::os::unix::fs::symlink(&target, &run_dir).unwrap();
        clear_attempt(&run_dir).unwrap();
        assert!(std::fs::symlink_metadata(&run_dir).is_err());
        assert!(target.join("kept.txt").exists());
        clear_attempt(&run_dir).unwrap();
        std::fs::remove_dir_all(&base).unwrap();
    }

    /// Only a park on `next_attempt` with a delay is a new wake.
    #[test]
    fn a_park_is_a_new_wake() {
        assert!(Next::Step(StepNext::Retry { delay_ms: 1 }).parks());
        assert!(!Next::Step(StepNext::Retry { delay_ms: 0 }).parks());
        assert!(!Next::Step(StepNext::Settle { failed: true }).parks());
    }
}
