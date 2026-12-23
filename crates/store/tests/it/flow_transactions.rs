//! The flow transactions through a real store, past their crash points: how a claim is numbered,
//! what follows when a step run's confirmation or gates end it, a poll's attempts under its one
//! run, a hand-off's deduplication and caps read from the detached runs and offers, the running
//! limit a flow's run, a poll between attempts and a service's run take no place in, the stops of a flow and of
//! its sub-flows, a flow's end with `keep`, the recover transaction's flow rows, the reads the
//! protocol serves a flow's steps, offers and parentage from, and the rows of a flow's step runs
//! its coordinator reads in one read.

use crate::support;

use overcoil_store::catalogue::{NewRevision, RevisionOrigin};
use overcoil_store::chain::StoreError;
use overcoil_store::flows::{
    AttemptEnd, Begin, CancelledStep, ClaimOutcome, CleanupSkipOutcome, ComposedFlow,
    DeadlineOutcome, FlowCancelOutcome, FlowClock, FlowDispatchDecision, FlowEnd, FlowRecovery,
    FlowSettleOutcome, HandOff, HandOffOutcome, Instance, KEY_HOLD_MS, KeptArtifact, KeyHolder,
    Lane, LeaseOutcome, LeaseRange, LockdownOutcome, NewInstance, NewOffer, OfferReason,
    OfferState, ParkedOn, PollNext, Reading, RunAhead, Settlement, SkipReason, StepClaim,
    StepDispatchDecision, StepNext, StoppedBy, never,
};
use overcoil_store::invocation::{ConfirmationPolicy, ConfirmationState};
use overcoil_store::keys::KeyItem;
use overcoil_store::runs::{
    CancelOutcome, DispatchDecision, DispatchOutcome, ExpireDecision, NewConfirmation, NewRun,
    OutputRow, Request, RequestDecision, RunChange,
};
use support::NOW_MS;
use support::flows::{
    BOOT, CHILD_COMMAND, FLOW, FLOW_COMMAND, PRINCIPAL, ROOT, TIMEOUT_MS, begin, claim, claim_of,
    clock, composed, dispatch_step, instance, no_scopes, no_services, noting, open, prepared,
    recover, request_run, request_run_at, row, running_flow, running_flow_case, running_step,
    scope_dispatch, start, state, step_run, steps_noted, stopped_by, succeeded,
};

/// The lifetime the helpers' offers are made with: 24 hours, a step's default.
const OFFER_LIFETIME_MS: i64 = 86_400_000;

#[cfg(test)]
mod helpers {
    use super::*;

    pub fn offer(offer_id: &str) -> NewOffer {
        NewOffer {
            offer_id: offer_id.to_owned(),
            command_id: CHILD_COMMAND.to_owned(),
            generation: Some(1),
            inputs_json: "{}".to_owned(),
            lifetime_ms: OFFER_LIFETIME_MS,
        }
    }

    pub fn awaiting(confirmation_id: &str) -> RequestDecision {
        RequestDecision::AwaitingConfirmation(NewConfirmation {
            confirmation_id: confirmation_id.to_owned(),
            fingerprint: "f".repeat(64),
            policy: ConfirmationPolicy::Confirm,
            target_json: "null".to_owned(),
            created_at: NOW_MS,
            expires_at: NOW_MS + 300_000,
        })
    }

    pub fn error(code: &str) -> String {
        format!(r#"{{"code":"{code}"}}"#)
    }

    /// A hand-off of `item` of the step `fix` with the key `key`, at `offset_ms`.
    pub fn hand_off(
        flow_run_id: &str,
        item: u16,
        key: &str,
        offset_ms: i64,
        caps: (Option<u64>, Option<u64>),
    ) -> HandOff {
        let instance = Instance::new(flow_run_id, "fix", &[item]);
        let mut claim = claim_of(&instance, &format!("run_{flow_run_id}_{item}"));
        claim.run.requested_at = NOW_MS + offset_ms;
        HandOff {
            claim,
            dedupe_key: key.to_owned(),
            max_live: caps.0,
            max_per_day: caps.1,
            day_started_at: NOW_MS - 1_000,
            person_offer: false,
            offer: offer(&format!("off_{flow_run_id}_{item}")),
            now: clock(offset_ms),
        }
    }

    pub fn begin_in(
        store: &mut overcoil_store::open::Store,
        flow: &str,
        step: &str,
        items: &[u16],
    ) {
        assert!(
            store
                .begin_step(
                    flow,
                    &[NewInstance {
                        step: step.to_owned(),
                        items: items.to_vec(),
                        begin: Begin::Pending,
                    }],
                    &[],
                    &clock(0),
                    &mut never,
                )
                .unwrap()
        );
    }

    /// Dispatches the queued run of a sub-flow, claimed in its parent.
    pub fn dispatch_sub(store: &mut overcoil_store::open::Store, run_id: &str) {
        assert_eq!(
            store
                .dispatch_flow(
                    run_id,
                    &clock(500),
                    |_| support::flows::flow_dispatch(NOW_MS + 500),
                    &mut never
                )
                .unwrap(),
            DispatchOutcome::Dispatched
        );
    }

    /// Claims the next attempt of a poll, dispatches it and starts its process.
    pub fn poll_attempt(store: &mut overcoil_store::open::Store, poll: &Instance, pid: i64) {
        assert!(matches!(
            store
                .claim_poll_attempt(poll, NOW_MS + 5_000, &mut never)
                .unwrap(),
            ClaimOutcome::Claimed { .. }
        ));
        assert_eq!(dispatch_step(store, "run_p"), DispatchOutcome::Dispatched);
        start(store, "run_p", pid);
    }

    /// Takes the poll `poll` through its first attempt to `pending` again between its attempts,
    /// its run `running` with no attempt record in flight.
    pub fn poll_between(store: &mut overcoil_store::open::Store, poll: &Instance) {
        begin(store, &poll.step, &poll.items, Begin::Pending);
        let mut first = claim_of(poll, "run_p");
        first.poll = true;
        store
            .claim_step(&first, |_| RequestDecision::Queued, &mut never)
            .unwrap();
        assert_eq!(dispatch_step(store, "run_p"), DispatchOutcome::Dispatched);
        start(store, "run_p", 101);
        store
            .finish_poll_attempt(
                "run_p",
                &attempt_end("succeeded", false),
                &PollNext::Park { interval_ms: 0 },
                &clock(3_000),
                &mut never,
            )
            .unwrap();
        assert_eq!(
            store.end_parks(FLOW, &clock(3_000), &mut never).unwrap(),
            [(poll.clone(), ParkedOn::NextAttempt)]
        );
        assert_eq!(state(store, "run_p"), "running");
    }

    /// Takes `step` through a run that failed past its boundary to the retry its step allows:
    /// pending again when `delay_ms` is 0, otherwise parked on `next_attempt` for it.
    pub fn retry_after_failure(
        store: &mut overcoil_store::open::Store,
        step: &Instance,
        run_id: &str,
        delay_ms: i64,
    ) {
        begin(store, &step.step, &step.items, Begin::Pending);
        running_step(store, step, run_id);
        let mut failed = succeeded(NOW_MS + 3_000);
        failed.state = "failed".to_owned();
        assert!(
            store
                .finish_step(
                    run_id,
                    &failed,
                    None,
                    StepNext::Retry { delay_ms },
                    &clock(3_000),
                    &mut never,
                )
                .unwrap()
        );
    }

    pub fn attempt_end(state: &str, until_held: bool) -> AttemptEnd {
        AttemptEnd {
            state: state.to_owned(),
            ended_at: NOW_MS + 3_000,
            until_held: Some(until_held),
            rejection_json: None,
        }
    }
}

use helpers::*;

/// A claim is numbered from the instance's rows: its first run, a run claimed again after a
/// restart, and a retry; a fifth attempt is past what a parentage row holds.
#[test]
fn a_claim_is_numbered_from_the_instances_rows() {
    let (_temp, mut store) = running_flow("claim-numbers");
    let build = instance("build");
    begin(&mut store, "build", &[], Begin::Pending);
    let claimed = |attempt, claim| ClaimOutcome::Claimed {
        attempt,
        claim,
        state: "queued".to_owned(),
    };
    assert_eq!(
        claim(&mut store, &build, "run_1", &mut never).unwrap(),
        claimed(1, 1)
    );
    assert_eq!(
        claim(&mut store, &build, "run_x", &mut never).unwrap(),
        ClaimOutcome::NotClaimable,
        "an active instance takes no second claim"
    );
    recover(&mut store, 1_000);
    assert_eq!(
        claim(&mut store, &build, "run_2", &mut never).unwrap(),
        claimed(1, 2)
    );
    assert_eq!(
        dispatch_step(&mut store, "run_2"),
        DispatchOutcome::Dispatched
    );
    start(&mut store, "run_2", 10);
    let mut failed = succeeded(NOW_MS + 3_000);
    failed.state = "failed".to_owned();
    noting(&mut store, &[FLOW], |store| {
        store.finish_step(
            "run_2",
            &failed,
            None,
            StepNext::Retry { delay_ms: 0 },
            &clock(3_000),
            &mut never,
        )
    })
    .unwrap();
    assert_eq!(
        row(&store, &build).lane,
        Lane::Pending,
        "a retry with no delay"
    );
    let mut attempt = 2;
    while attempt <= 4 {
        let run_id = format!("run_retry_{attempt}");
        let mut retry = claim_of(&build, &run_id);
        retry.retry = true;
        assert_eq!(
            noting(&mut store, &[FLOW], |store| store.claim_step(
                &retry,
                |_| RequestDecision::Queued,
                &mut never
            ))
            .unwrap(),
            claimed(attempt, 1)
        );
        recover(&mut store, 10_000 + i64::from(attempt));
        attempt += 1;
    }
    let mut fifth = claim_of(&build, "run_retry_5");
    fifth.retry = true;
    assert!(matches!(
        store.claim_step(&fifth, |_| RequestDecision::Queued, &mut never),
        Err(StoreError::Sqlite(_))
    ));
    let parent = store.step_parent("run_retry_4").unwrap().unwrap();
    assert_eq!((parent.attempt, parent.claim), (4, 1));
    assert_eq!(parent.instance, build);
    assert!(!parent.detached());
    let step_runs: Vec<String> = store
        .flow_step_runs(FLOW)
        .unwrap()
        .into_iter()
        .map(|run| run.run_id)
        .collect();
    assert_eq!(
        step_runs,
        [
            "run_1",
            "run_2",
            "run_retry_2",
            "run_retry_3",
            "run_retry_4"
        ]
    );
    let run = store.run("run_1").unwrap().unwrap();
    assert_eq!(run.requested_by, "flow");
    assert_eq!((run.principal_id, run.request_id), (None, None));
    assert_eq!(run.inputs_json, r#"{"token":"[sensitive]"}"#);
}

/// A flow's step runs' `runs` rows are read in one read: the row of each run its parentage rows
/// name, as reading each one gives it, whatever its state, and no run outside the flow.
#[test]
fn a_flows_step_run_rows_are_read_at_once() {
    let (_temp, mut store) = running_flow("step-run-rows");
    request_run(&mut store, "run_outside", CHILD_COMMAND);
    assert!(store.flow_step_run_rows(FLOW).unwrap().is_empty());
    for (step, run_id) in [("build", "run_1"), ("test", "run_2")] {
        begin(&mut store, step, &[], Begin::Pending);
        claim(&mut store, &instance(step), run_id, &mut never).unwrap();
    }
    assert_eq!(
        dispatch_step(&mut store, "run_2"),
        DispatchOutcome::Dispatched
    );
    let named: Vec<_> = store
        .flow_step_runs(FLOW)
        .unwrap()
        .iter()
        .map(|step_run| store.run(&step_run.run_id).unwrap().unwrap())
        .collect();
    assert_eq!(
        named
            .iter()
            .map(|run| (run.run_id.as_str(), run.state.as_str()))
            .collect::<Vec<_>>(),
        [("run_1", "queued"), ("run_2", "starting")]
    );
    assert_eq!(store.flow_step_run_rows(FLOW).unwrap(), named);
}

/// A refusal at the claim, a declined confirmation, and a confirmation that ends without a
/// dispatch each end the step run; the instance settles `ran`, failed, except a waiting step the
/// person opened, which parks on the person again with its park.
#[test]
fn a_step_run_that_ends_before_its_boundary_settles_or_parks_its_instance() {
    let (_temp, mut store) = running_flow("before-boundary");
    let failed = Some(Settlement::Ran { failed: true });

    let refused = instance("refused");
    begin(&mut store, "refused", &[], Begin::Pending);
    let outcome = store
        .claim_step(
            &claim_of(&refused, "run_r"),
            |_| RequestDecision::Rejected {
                error_json: error("not_approved"),
            },
            &mut never,
        )
        .unwrap();
    assert!(matches!(outcome, ClaimOutcome::Claimed { ref state, .. } if state == "rejected"));
    assert_eq!(row(&store, &refused).settlement, failed);

    let declined = instance("declined");
    begin(&mut store, "declined", &[], Begin::Pending);
    store
        .claim_step(
            &claim_of(&declined, "run_d"),
            |_| awaiting("cfm_d"),
            &mut never,
        )
        .unwrap();
    store
        .decline_run("run_d", &error("confirmation_declined"), NOW_MS + 1_000)
        .unwrap();
    assert_eq!(row(&store, &declined).settlement, failed);

    let expired = instance("expired");
    begin(&mut store, "expired", &[], Begin::Pending);
    store
        .claim_step(
            &claim_of(&expired, "run_e"),
            |_| awaiting("cfm_e"),
            &mut never,
        )
        .unwrap();
    let opened = instance("opened");
    begin(
        &mut store,
        "opened",
        &[],
        Begin::ParkedOnPerson { wait_ms: 600_000 },
    );
    let park = row(&store, &opened);
    noting(&mut store, &[FLOW], |store| {
        store.open_waiting_step(
            &claim_of(&opened, "run_o"),
            |_| awaiting("cfm_o"),
            &mut never,
        )
    })
    .unwrap();
    assert!(
        store
            .flow_instances(FLOW)
            .unwrap()
            .iter()
            .all(|row| row.parked_on != Some(ParkedOn::Person)),
        "an opened step waits on its confirmation, not on the person"
    );
    let ended = store
        .expire_confirmations(
            NOW_MS + 400_000,
            |_, _, _| ExpireDecision::End {
                state: ConfirmationState::Expired,
                error_json: error("confirmation_expired"),
            },
            &mut overcoil_store::runs::never,
        )
        .unwrap();
    assert_eq!(ended.len(), 2);
    assert_eq!(row(&store, &expired).settlement, failed);
    assert_eq!(
        row(&store, &opened),
        park,
        "parked again within its lifetime"
    );
    assert_eq!(
        store
            .open_waiting_step(
                &claim_of(&opened, "run_o2"),
                |_| awaiting("cfm_o2"),
                &mut never
            )
            .unwrap(),
        ClaimOutcome::Claimed {
            attempt: 1,
            claim: 2,
            state: "awaiting_confirmation".to_owned()
        }
    );
    store
        .decline_run("run_o2", &error("confirmation_declined"), NOW_MS + 500_000)
        .unwrap();
    assert_eq!(
        row(&store, &opened).settlement,
        failed,
        "a decline fails it"
    );
}

/// The expire transaction cancels a step run waiting for its confirmation once its flow stopped:
/// the run `cancelled` before its boundary with the stop it names on its parentage row, the
/// confirmation invalidated and the instance settled `ran`, failed. Only while a step run's
/// confirmation is pending does the store say one waits, whatever other run waits beside it.
#[test]
fn an_expire_cancel_records_what_stopped_the_step_runs_flow() {
    let (_temp, mut store) = running_flow("expire-cancel");
    store
        .request_run(
            &Request {
                principal_id: PRINCIPAL.to_owned(),
                request_id: "req-plain".to_owned(),
                op: "run.request".to_owned(),
                params_digest: "0".repeat(64),
                submitted_at: NOW_MS,
            },
            &NewRun {
                run_id: "run_plain".to_owned(),
                command_id: CHILD_COMMAND.to_owned(),
                root_id: ROOT.to_owned(),
                path: "child.md".to_owned(),
                name: "child".to_owned(),
                title: None,
                principal_id: PRINCIPAL.to_owned(),
                request_id: "req-plain".to_owned(),
                requested_at: NOW_MS,
                full_file_revision: "1".repeat(64),
                executable_digest: "2".repeat(64),
                schema_digest: "3".repeat(64),
                inputs_json: "{}".to_owned(),
                flow: false,
            },
            |_| awaiting("cfm_plain"),
            &mut overcoil_store::runs::never,
        )
        .unwrap();
    assert!(!store.step_run_awaits_confirmation().unwrap());
    let waiting = instance("waiting");
    begin(&mut store, "waiting", &[], Begin::Pending);
    store
        .claim_step(
            &claim_of(&waiting, "run_w"),
            |_| awaiting("cfm_w"),
            &mut never,
        )
        .unwrap();
    assert!(store.step_run_awaits_confirmation().unwrap());
    let ended = store
        .expire_confirmations(
            NOW_MS + 1_000,
            |_, run, _| {
                if run.requested_by == "flow" {
                    ExpireDecision::Cancel {
                        stopped_by: Some(StoppedBy::FlowStopped),
                    }
                } else {
                    ExpireDecision::Keep
                }
            },
            &mut overcoil_store::runs::never,
        )
        .unwrap();
    assert_eq!(ended.len(), 1);
    assert!(!store.step_run_awaits_confirmation().unwrap());
    assert_eq!(store.run("run_w").unwrap().unwrap().state, "cancelled");
    assert_eq!(
        store.confirmation("run_w").unwrap().unwrap().state,
        "invalidated"
    );
    assert_eq!(stopped_by(&store, "run_w").as_deref(), Some("flow_stopped"));
    assert_eq!(
        row(&store, &waiting).settlement,
        Some(Settlement::Ran { failed: true })
    );
}

/// A cancellation of a step run before its boundary by its own run ID settles its instance and
/// records `stopped_by` `cancellation`; a detached run's instance stays handed off.
#[test]
fn a_cancel_of_a_step_run_settles_its_instance() {
    let (_temp, mut store) = running_flow("cancel-step");
    let build = instance("build");
    begin(&mut store, "build", &[], Begin::Pending);
    claim(&mut store, &build, "run_b", &mut never).unwrap();
    store
        .cancel_run(
            "run_b",
            Some(PRINCIPAL),
            NOW_MS + 1_000,
            &mut overcoil_store::runs::never,
        )
        .unwrap();
    assert_eq!(
        row(&store, &build).settlement,
        Some(Settlement::Ran { failed: true })
    );
    assert_eq!(stopped_by(&store, "run_b").as_deref(), Some("cancellation"));

    begin(&mut store, "fix", &[0], Begin::Pending);
    store
        .hand_off(
            &hand_off(FLOW, 0, "k", 0, (None, None)),
            |_| Some(RequestDecision::Queued),
            &mut never,
        )
        .unwrap();
    store
        .cancel_run(
            "run_run_flow_0",
            Some(PRINCIPAL),
            NOW_MS + 1_000,
            &mut overcoil_store::runs::never,
        )
        .unwrap();
    assert_eq!(
        row(&store, &Instance::new(FLOW, "fix", &[0])).settlement,
        Some(Settlement::HandedOff)
    );
}

/// A poll is one step run with an attempt record per attempt: each dispatch has its own record,
/// a later attempt keeps only its own output, the run between attempts holds no place in the
/// running limit and no process the nested-run check reads, a restart leaves it running and
/// cancels a queued attempt record, which the next claim repeats under its next claim, and the
/// poll ends with its last attempt.
#[test]
fn a_poll_runs_its_attempts_under_one_run() {
    let (temp, mut store) = running_flow("poll");
    let poll = instance("watch");
    begin(&mut store, "watch", &[], Begin::Pending);
    let mut first = claim_of(&poll, "run_p");
    first.poll = true;
    store
        .claim_step(&first, |_| RequestDecision::Queued, &mut never)
        .unwrap();
    assert_eq!(store.poll_attempts("run_p").unwrap()[0].state, "queued");
    assert_eq!(
        dispatch_step(&mut store, "run_p"),
        DispatchOutcome::Dispatched
    );
    start(&mut store, "run_p", 101);
    assert_eq!(
        store.run_counts().unwrap().0,
        1,
        "an attempt in flight takes a place"
    );
    store
        .append_output(
            "run_p",
            &[OutputRow {
                seq: 1,
                stream: "stdout".to_owned(),
                kind: "data".to_owned(),
                offset: 0,
                length: 3,
                data: Some(b"one".to_vec()),
                redacted: Some(false),
            }],
            NOW_MS + 2_000,
            &mut overcoil_store::runs::never,
        )
        .unwrap();
    assert!(
        noting(&mut store, &[FLOW], |store| store.finish_poll_attempt(
            "run_p",
            &attempt_end("succeeded", false),
            &PollNext::Park { interval_ms: 1_000 },
            &clock(3_000),
            &mut never,
        ))
        .unwrap()
    );
    assert_eq!(state(&store, "run_p"), "running");
    assert_eq!(row(&store, &poll).parked_on, Some(ParkedOn::NextAttempt));
    assert_eq!(
        store.run_counts().unwrap().0,
        0,
        "between attempts it takes none"
    );
    assert!(store.active_run_processes().unwrap().is_empty());

    // A restart leaves the poll running between its attempts.
    drop(store);
    let mut store = open(&temp);
    recover(&mut store, 3_500);
    assert_eq!(state(&store, "run_p"), "running");
    assert_eq!(row(&store, &poll).lane, Lane::Parked);
    assert_eq!(
        noting(&mut store, &[FLOW], |store| store.end_parks(
            FLOW,
            &clock(4_000),
            &mut never
        ))
        .unwrap()
        .len(),
        1
    );
    assert_eq!(
        noting(&mut store, &[FLOW], |store| store.claim_poll_attempt(
            &poll,
            NOW_MS + 4_000,
            &mut never
        ))
        .unwrap(),
        ClaimOutcome::Claimed {
            attempt: 2,
            claim: 1,
            state: "running".to_owned()
        }
    );
    assert_eq!(store.queued_poll_attempts().unwrap(), ["run_p"]);
    // A restart cancels the queued record; the run stays running and the next claim repeats it.
    recover(&mut store, 4_500);
    assert_eq!(state(&store, "run_p"), "running");
    assert_eq!(row(&store, &poll).lane, Lane::Pending);
    assert!(store.queued_poll_attempts().unwrap().is_empty());
    poll_attempt(&mut store, &poll, 102);
    let attempts = store.poll_attempts("run_p").unwrap();
    let identities: Vec<(u32, u64, Option<u32>, &str)> = attempts
        .iter()
        .map(|a| (a.attempt, a.claim, a.dispatch, a.state.as_str()))
        .collect();
    assert_eq!(
        identities,
        [
            (1, 1, Some(1), "succeeded"),
            (2, 1, None, "cancelled"),
            (2, 2, Some(2), "running")
        ]
    );
    assert_eq!(attempts[0].until_held, Some(false));
    let run = store.run("run_p").unwrap().unwrap();
    assert_eq!(run.last_output_seq, 1, "the sequence counts on");
    assert!(
        store
            .output("run_p", 0, 10, None, 1_000)
            .unwrap()
            .0
            .is_empty(),
        "a later attempt keeps only its own output"
    );
    assert_eq!(
        store.active_run_processes().unwrap(),
        [(102, NOW_MS + 1_400)]
    );
    assert!(
        store
            .finish_poll_attempt(
                "run_p",
                &attempt_end("succeeded", true),
                &PollNext::End {
                    finish: Box::new(succeeded(NOW_MS + 6_000)),
                    failed: false,
                    stopped: None,
                },
                &clock(6_000),
                &mut never,
            )
            .unwrap()
    );
    assert_eq!(state(&store, "run_p"), "succeeded");
    assert_eq!(
        row(&store, &poll).settlement,
        Some(Settlement::Ran { failed: false })
    );
    assert!(
        !store
            .finish_poll_attempt(
                "run_p",
                &attempt_end("succeeded", true),
                &PollNext::Park { interval_ms: 1 },
                &clock(7_000),
                &mut never,
            )
            .unwrap(),
        "no attempt is in flight"
    );
}

/// A poll's attempt its own timeout stopped ends the poll's run with `stopped_by` `timeout`.
#[test]
fn a_poll_attempt_its_timeout_stopped_records_the_stop() {
    let (_temp, mut store) = running_flow("poll-timed-out");
    let poll = instance("watch");
    begin(&mut store, "watch", &[], Begin::Pending);
    let mut first = claim_of(&poll, "run_p");
    first.poll = true;
    store
        .claim_step(&first, |_| RequestDecision::Queued, &mut never)
        .unwrap();
    dispatch_step(&mut store, "run_p");
    start(&mut store, "run_p", 101);
    let mut finish = succeeded(NOW_MS + 3_000);
    "timed_out".clone_into(&mut finish.state);
    let mut end = attempt_end("timed_out", false);
    end.until_held = None;
    assert!(
        store
            .finish_poll_attempt(
                "run_p",
                &end,
                &PollNext::End {
                    finish: Box::new(finish),
                    failed: true,
                    stopped: Some(StoppedBy::Timeout),
                },
                &clock(3_000),
                &mut never,
            )
            .unwrap()
    );
    assert_eq!(state(&store, "run_p"), "timed_out");
    assert_eq!(
        store.step_parent("run_p").unwrap().unwrap().stopped_by,
        Some(StoppedBy::Timeout)
    );
    assert_eq!(
        row(&store, &poll).settlement,
        Some(Settlement::Ran { failed: true })
    );
}

/// A restart that interrupts a poll's attempt ends the attempt record, its run and its flow.
#[test]
fn an_interrupted_poll_attempt_ends_its_run_and_flow() {
    let (_temp, mut store) = running_flow("poll-interrupted");
    let poll = instance("watch");
    begin(&mut store, "watch", &[], Begin::Pending);
    let mut first = claim_of(&poll, "run_p");
    first.poll = true;
    store
        .claim_step(&first, |_| RequestDecision::Queued, &mut never)
        .unwrap();
    dispatch_step(&mut store, "run_p");
    start(&mut store, "run_p", 101);
    store
        .finish_poll_attempt(
            "run_p",
            &attempt_end("succeeded", false),
            &PollNext::Park { interval_ms: 0 },
            &clock(3_000),
            &mut never,
        )
        .unwrap();
    store.end_parks(FLOW, &clock(3_000), &mut never).unwrap();
    poll_attempt(&mut store, &poll, 102);
    let recovered = recover(&mut store, 10_000);
    assert_eq!(recovered.interrupted, 1);
    assert_eq!(recovered.flows_ended, 1);
    assert_eq!(
        store.poll_attempts("run_p").unwrap()[1].state,
        "interrupted_unknown"
    );
    assert_eq!(state(&store, "run_p"), "interrupted_unknown");
    assert_eq!(state(&store, FLOW), "interrupted_unknown");
    assert_eq!(store.left_processes().unwrap()[0].process_id, 102);
}

/// A step's dispatch facts name only the runs of its child ahead of it outside its flow run; a
/// wait writes nothing; a caller gate refusal for a stop of the flow cancels the run with its
/// `stopped_by` and fails the instance.
#[test]
fn a_step_dispatch_reads_the_runs_ahead_outside_its_flow() {
    let (_temp, mut store) = running_flow("step-dispatch");
    request_run(&mut store, "run_outside", CHILD_COMMAND);
    begin(&mut store, "one", &[], Begin::Pending);
    begin(&mut store, "two", &[], Begin::Pending);
    claim(&mut store, &instance("one"), "run_one", &mut never).unwrap();
    claim(&mut store, &instance("two"), "run_two", &mut never).unwrap();
    let outcome = noting(&mut store, &[], |store| {
        store.dispatch_step(
            "run_two",
            NOW_MS + 1_000,
            |facts| {
                assert_eq!(facts.boundary.active_runs, ["run_outside"]);
                assert_eq!(facts.caller.parent.instance, instance("two"));
                assert_eq!(facts.caller.flow_run.run_id, FLOW);
                assert_eq!(
                    facts.caller.flow.as_ref().map(|flow| flow.deadline.at),
                    Some(NOW_MS + TIMEOUT_MS)
                );
                assert!(facts.attempt.is_none());
                StepDispatchDecision::Wait
            },
            &mut never,
        )
    })
    .unwrap();
    assert_eq!(outcome, DispatchOutcome::Waiting);
    assert_eq!(state(&store, "run_two"), "queued");
    let outcome = noting(&mut store, &[FLOW], |store| {
        store.dispatch_step(
            "run_two",
            NOW_MS + 2_000,
            |_| StepDispatchDecision::Cancel {
                stopped_by: Some(StoppedBy::FlowStopped),
            },
            &mut never,
        )
    })
    .unwrap();
    assert_eq!(outcome, DispatchOutcome::Cancelled);
    assert_eq!(state(&store, "run_two"), "cancelled");
    assert_eq!(
        stopped_by(&store, "run_two").as_deref(),
        Some("flow_stopped")
    );
    assert_eq!(
        row(&store, &instance("two")).settlement,
        Some(Settlement::Ran { failed: true })
    );
    assert_eq!(
        dispatch_step(&mut store, "run_outside"),
        DispatchOutcome::NotQueued
    );
}

/// A step's dispatch facts list every other run ahead of it, with the bytes of the revision it
/// runs: one past its boundary and one waiting that was requested before it, of another command
/// or of its own, whose revision the store doesn't hold here. A run requested after it and the
/// flow's own run are left out, and the read `run.steps` takes lists the same runs. A run outside
/// any flow reads them at its boundary too.
#[test]
fn a_step_dispatch_reads_the_other_runs_ahead() {
    const OTHER: &str = "9d8c7b6a-5f4e-4d3c-8b2a-1f0e9d8c7b6a";
    let (_temp, mut store) = running_flow("others-ahead");
    store
        .observe_root(
            ROOT,
            &[],
            &[],
            &[NewRevision {
                command_id: OTHER.to_owned(),
                full_file_revision: "1".repeat(64),
                origin: RevisionOrigin::External,
                written_by: None,
                first_observed_at: NOW_MS,
                source: b"other".to_vec(),
            }],
        )
        .unwrap();
    request_run(&mut store, "run_past", OTHER);
    let outcome = store
        .dispatch_run(
            "run_past",
            NOW_MS + 500,
            |_| DispatchDecision::Dispatch(scope_dispatch(NOW_MS + 500)),
            &mut overcoil_store::runs::never,
        )
        .unwrap();
    assert_eq!(outcome, DispatchOutcome::Dispatched);
    request_run(&mut store, "run_waiting", OTHER);
    request_run(&mut store, "run_same", CHILD_COMMAND);
    begin(&mut store, "one", &[], Begin::Pending);
    claim(&mut store, &instance("one"), "run_one", &mut never).unwrap();
    request_run(&mut store, "run_later", OTHER);
    let mut seen = Vec::new();
    let outcome = store
        .dispatch_step(
            "run_one",
            NOW_MS + 1_000,
            |facts| {
                seen.clone_from(&facts.boundary.others_ahead);
                StepDispatchDecision::Wait
            },
            &mut never,
        )
        .unwrap();
    assert_eq!(outcome, DispatchOutcome::Waiting);
    let ahead = |run_id: &str| RunAhead {
        run_id: run_id.to_owned(),
        command_id: OTHER.to_owned(),
        source: Some(b"other".to_vec()),
    };
    let same = RunAhead {
        run_id: "run_same".to_owned(),
        command_id: CHILD_COMMAND.to_owned(),
        source: None,
    };
    assert_eq!(seen, [ahead("run_past"), ahead("run_waiting"), same]);
    assert_eq!(store.other_runs_ahead("run_one").unwrap(), seen);
    assert!(store.other_runs_ahead("run_missing").unwrap().is_empty());

    // A run outside any flow reads them the same way at its own boundary, the step run waiting
    // ahead of it included.
    let mut seen = Vec::new();
    let outcome = store
        .dispatch_run(
            "run_later",
            NOW_MS + 1_000,
            |facts| {
                seen.clone_from(&facts.others_ahead);
                DispatchDecision::Wait
            },
            &mut overcoil_store::runs::never,
        )
        .unwrap();
    assert_eq!(outcome, DispatchOutcome::Waiting);
    let ids: Vec<&str> = seen.iter().map(|run| run.run_id.as_str()).collect();
    assert_eq!(
        ids,
        ["run_past", "run_waiting", "run_same", "run_one"],
        "{seen:?}"
    );
    assert_eq!(store.other_runs_ahead("run_later").unwrap(), seen);
}

/// A poll's run counts among the runs ahead by its attempts. Between them, with no attempt
/// record in flight, it is left out. While its next attempt waits `queued` at its boundary, it is
/// a waiting run requested when the poll was, so it is ahead of a run requested after the poll
/// and not of one requested before it. Once the attempt is past its boundary, it is ahead of
/// every run.
#[test]
fn a_polls_queued_attempt_waits_ahead_from_the_polls_request() {
    let (_temp, mut store) = running_flow("poll-ahead");
    request_run(&mut store, "run_before", CHILD_COMMAND);
    let poll = instance("watch");
    poll_between(&mut store, &poll);
    request_run(&mut store, "run_after", CHILD_COMMAND);
    let ahead = |store: &overcoil_store::open::Store, run_id: &str| -> Vec<String> {
        store
            .other_runs_ahead(run_id)
            .unwrap()
            .into_iter()
            .map(|run| run.run_id)
            .collect()
    };
    assert_eq!(
        ahead(&store, "run_after"),
        ["run_before"],
        "between its attempts the poll is left out"
    );

    assert!(matches!(
        store
            .claim_poll_attempt(&poll, NOW_MS + 5_000, &mut never)
            .unwrap(),
        ClaimOutcome::Claimed { .. }
    ));
    assert_eq!(ahead(&store, "run_after"), ["run_before", "run_p"]);
    assert!(
        ahead(&store, "run_before").is_empty(),
        "the poll was requested after it"
    );

    assert_eq!(
        dispatch_step(&mut store, "run_p"),
        DispatchOutcome::Dispatched
    );
    start(&mut store, "run_p", 102);
    assert_eq!(ahead(&store, "run_before"), ["run_p"]);
}

/// A flow's run takes no place in the running limit; its step runs past their boundaries do.
#[test]
fn a_flows_run_takes_no_place_in_the_running_limit() {
    let (_temp, mut store) = running_flow("running-limit");
    assert_eq!(store.run_counts().unwrap(), (0, 0));
    begin(&mut store, "build", &[], Begin::Pending);
    running_step(&mut store, &instance("build"), "run_b");
    assert_eq!(store.run_counts().unwrap(), (1, 0));
    assert_eq!(store.running_flows().unwrap(), [FLOW]);
}

/// A service's run takes no place in the running limit and is counted apart, while a work step's
/// run beside it takes one. Both counts come from the rows and the bytes of the revision each run
/// runs, so a store opened again counts the same before its recovery, which ends both runs.
#[test]
fn a_services_run_takes_no_place_in_the_running_limit_across_a_reopen() {
    const SERVICE: &str = "6a5b4c3d-2e1f-4a0b-9c8d-7e6f5a4b3c2d";
    let service_revision = "d".repeat(64);
    let (temp, mut store) = running_flow("service-places");
    store
        .observe_root(
            ROOT,
            &[],
            &[],
            &[NewRevision {
                command_id: SERVICE.to_owned(),
                full_file_revision: service_revision.clone(),
                origin: RevisionOrigin::External,
                written_by: None,
                first_observed_at: NOW_MS,
                source: format!(
                    "---\novercoil: 2\nid: \"{SERVICE}\"\nname: server\ntitle: A service\n\
                     risk: low\ncwd: /tmp\nlifetime: service\ntimeout_seconds: 30\nready:\n  \
                     type: object\n---\n\n# A service\n\nServes.\n\n## Run\n\n```argv\n\
                     [\"/bin/sleep\", \"60\"]\n```\n"
                )
                .into_bytes(),
            }],
        )
        .unwrap();
    begin(&mut store, "server", &[], Begin::Pending);
    let mut serving = claim_of(&instance("server"), "run_svc");
    serving.run.command_id = SERVICE.to_owned();
    serving.run.full_file_revision = service_revision;
    store
        .claim_step(&serving, |_| RequestDecision::Queued, &mut never)
        .unwrap();
    assert_eq!(
        dispatch_step(&mut store, "run_svc"),
        DispatchOutcome::Dispatched
    );
    start(&mut store, "run_svc", 4241);
    assert_eq!(
        store.run_counts().unwrap(),
        (0, 0),
        "the service takes none"
    );
    assert_eq!(store.serving_count().unwrap(), 1);

    begin(&mut store, "check", &[], Begin::Pending);
    running_step(&mut store, &instance("check"), "run_check");
    begin(&mut store, "later", &[], Begin::Pending);
    claim(&mut store, &instance("later"), "run_later", &mut never).unwrap();
    let mut places = None;
    let outcome = store
        .dispatch_step(
            "run_later",
            NOW_MS + 1_000,
            |facts| {
                places = Some((
                    facts.boundary.running,
                    facts.boundary.client_slots.as_ref().map(|(_, held)| *held),
                ));
                StepDispatchDecision::Wait
            },
            &mut never,
        )
        .unwrap();
    assert_eq!(outcome, DispatchOutcome::Waiting);
    assert_eq!(
        places,
        Some((1, Some(1))),
        "the running limit and the requester's own count the work step and not the service"
    );
    assert_eq!(store.run_counts().unwrap(), (1, 1));
    assert_eq!(store.serving_count().unwrap(), 1);

    drop(store);
    let mut store = open(&temp);
    assert_eq!(store.run_counts().unwrap(), (1, 1));
    assert_eq!(store.serving_count().unwrap(), 1);
    recover(&mut store, 2_000);
    assert_eq!(state(&store, "run_svc"), "interrupted_unknown");
    assert_eq!(state(&store, "run_check"), "interrupted_unknown");
    assert_eq!(store.run_counts().unwrap().0, 0);
    assert_eq!(store.serving_count().unwrap(), 0);
}

/// A hand-off decides in order from the rows: a key held by a detached run of the step under any
/// run of the flow's command, by an open offer of it, or by an offer taken within 7 days, is
/// deduplicated; then the live cap and the daily cap offer the item, the offer holding the key;
/// a key held more than 7 days ago, another step's key and another flow's key are free.
#[test]
fn a_hand_off_decides_from_the_detached_runs_and_offers() {
    let (_temp, mut store) = running_flow("hand-off");
    let queued = |_: &_| RequestDecision::Queued;
    for item in 0..8 {
        begin(&mut store, "fix", &[item], Begin::Pending);
    }
    let go = |store: &mut overcoil_store::open::Store, item, key: &str, offset, caps| {
        store
            .hand_off(
                &hand_off(FLOW, item, key, offset, caps),
                |facts| Some(queued(facts)),
                &mut never,
            )
            .unwrap()
    };
    assert_eq!(
        go(&mut store, 0, "a", 0, (None, None)),
        HandOffOutcome::HandedOff {
            state: "queued".to_owned()
        }
    );
    let detached = store.step_parent("run_run_flow_0").unwrap().unwrap();
    assert_eq!(detached.dedupe_key.as_deref(), Some("a"));
    assert!(detached.detached());
    assert_eq!(
        row(&store, &Instance::new(FLOW, "fix", &[0])).active_run_id,
        None,
        "a hand-off leaves no run in flight"
    );
    assert_eq!(
        go(&mut store, 1, "a", 1_000, (None, None)),
        HandOffOutcome::Deduplicated(KeyHolder::Run("run_run_flow_0".to_owned()))
    );
    let dedup = row(&store, &Instance::new(FLOW, "fix", &[1]));
    assert_eq!(
        dedup.settlement,
        Some(Settlement::Skipped(SkipReason::Deduplicated))
    );
    assert_eq!(dedup.duplicate_of_run_id.as_deref(), Some("run_run_flow_0"));
    // One live hand-off is the cap: the next is offered, and its offer holds its key.
    assert_eq!(
        go(&mut store, 2, "b", 2_000, (Some(1), None)),
        HandOffOutcome::Offered(OfferReason::LiveCap)
    );
    assert_eq!(
        go(&mut store, 3, "b", 3_000, (None, None)),
        HandOffOutcome::Deduplicated(KeyHolder::Offer("off_run_flow_2".to_owned()))
    );
    assert_eq!(
        go(&mut store, 4, "c", 4_000, (None, Some(1))),
        HandOffOutcome::Offered(OfferReason::DailyCap)
    );
    let facts = store
        .hand_off_facts(FLOW_COMMAND, "fix", "c", NOW_MS + 4_000, NOW_MS - 1_000)
        .unwrap();
    assert_eq!((facts.live, facts.today), (1, 1));
    assert_eq!(
        store
            .hand_off_facts(FLOW_COMMAND, "fix", "c", NOW_MS + 4_000, NOW_MS + 1)
            .unwrap()
            .today,
        0,
        "a run requested before the day started counts for no day"
    );
    // A taken offer holds its key for 7 days from the taking.
    noting(&mut store, &[FLOW], |store| {
        store.take_offer(
            "off_run_flow_4",
            &Request {
                principal_id: PRINCIPAL.to_owned(),
                request_id: "req-take".to_owned(),
                op: "decision.take_offer".to_owned(),
                params_digest: "0".repeat(64),
                submitted_at: NOW_MS + 5_000,
            },
            &NewRun {
                run_id: "run_taken".to_owned(),
                command_id: CHILD_COMMAND.to_owned(),
                root_id: ROOT.to_owned(),
                path: "child.md".to_owned(),
                name: "child".to_owned(),
                title: None,
                principal_id: PRINCIPAL.to_owned(),
                request_id: "req-take".to_owned(),
                requested_at: NOW_MS + 5_000,
                full_file_revision: "1".repeat(64),
                executable_digest: "2".repeat(64),
                schema_digest: "3".repeat(64),
                inputs_json: "{}".to_owned(),
                flow: false,
            },
            queued,
            &mut never,
        )
    })
    .unwrap();
    assert_eq!(
        go(&mut store, 5, "c", 6_000, (None, None)),
        HandOffOutcome::Deduplicated(KeyHolder::Offer("off_run_flow_4".to_owned()))
    );
    // Seven days after the request, the run's key is free.
    assert_eq!(
        go(&mut store, 6, "a", KEY_HOLD_MS, (None, None)),
        HandOffOutcome::HandedOff {
            state: "queued".to_owned()
        }
    );
    let other = store
        .hand_off_facts(FLOW_COMMAND, "other", "a", NOW_MS, NOW_MS - 1_000)
        .unwrap();
    assert_eq!((other.holder, other.live, other.today), (None, 0, 0));
    let other_flow = store
        .hand_off_facts(CHILD_COMMAND, "fix", "a", NOW_MS, NOW_MS - 1_000)
        .unwrap();
    assert_eq!(other_flow.holder, None);
    assert_eq!(
        go(&mut store, 6, "z", 0, (None, None)),
        HandOffOutcome::NotPending
    );
}

/// The key of a hand-off is held across the flow's command's runs, whatever revision of the
/// flow: a later run of the same flow deduplicates against the earlier run's hand-off.
#[test]
fn a_hand_offs_key_is_held_across_the_flows_runs() {
    let (_temp, mut store) = running_flow("hand-off-runs");
    begin(&mut store, "fix", &[0], Begin::Pending);
    store
        .hand_off(
            &hand_off(FLOW, 0, "issue-1", 0, (None, None)),
            |_| Some(RequestDecision::Queued),
            &mut never,
        )
        .unwrap();
    request_run(&mut store, "run_flow2", FLOW_COMMAND);
    dispatch_sub(&mut store, "run_flow2");
    begin_in(&mut store, "run_flow2", "fix", &[0]);
    assert_eq!(
        store
            .hand_off(
                &hand_off("run_flow2", 0, "issue-1", 1_000, (None, None)),
                |_| Some(RequestDecision::Queued),
                &mut never,
            )
            .unwrap(),
        HandOffOutcome::Deduplicated(KeyHolder::Run("run_run_flow_0".to_owned()))
    );
}

/// The detached runs in `queued` are read whatever their flow's state, in request order, and
/// `history.list`'s runs follow their origin: the flow's requester lists the flow's run and the
/// run it handed off, never the flow's own step run, under every selection.
#[test]
fn detached_runs_are_read_queued_and_listed_by_their_origin() {
    use overcoil_store::history::{HistoryFilter, HistoryPage};
    use overcoil_store::runs::RunsOf;

    let (_temp, mut store) = running_flow("detached-reads");
    let queued = |_: &_| Some(RequestDecision::Queued);
    for item in 0..2 {
        begin(&mut store, "fix", &[item], Begin::Pending);
        store
            .hand_off(
                &hand_off(
                    FLOW,
                    item,
                    &format!("k{item}"),
                    i64::from(item),
                    (None, None),
                ),
                queued,
                &mut never,
            )
            .unwrap();
    }
    begin(&mut store, "plain", &[], Begin::Pending);
    claim(&mut store, &instance("plain"), "run_plain", &mut never).unwrap();
    let read = |store: &overcoil_store::open::Store| -> Vec<String> {
        store
            .queued_detached_runs()
            .unwrap()
            .into_iter()
            .map(|run| run.run_id)
            .collect()
    };
    assert_eq!(read(&store), ["run_run_flow_0", "run_run_flow_1"]);
    // One past its boundary is no longer waiting; the other waits after its flow is cancelled.
    assert_eq!(
        dispatch_step(&mut store, "run_run_flow_0"),
        DispatchOutcome::Dispatched
    );
    store
        .cancel_flow(FLOW, None, Some(PRINCIPAL), NOW_MS + 2_000, &mut never)
        .unwrap();
    assert_eq!(read(&store), ["run_run_flow_1"]);
    assert_eq!(state(&store, "run_plain"), "cancelled");

    request_run(&mut store, "run_other", CHILD_COMMAND);
    let listed = |of: RunsOf<'_>| -> Vec<String> {
        let mut ids: Vec<String> = store
            .history_runs(
                of,
                &HistoryFilter::default(),
                &HistoryPage {
                    after: None,
                    limit: usize::MAX,
                },
            )
            .unwrap()
            .into_iter()
            .map(|run| run.run_id)
            .collect();
        ids.sort();
        ids
    };
    let expected = ["run_flow", "run_other", "run_run_flow_0", "run_run_flow_1"];
    assert_eq!(listed(RunsOf::Principal(PRINCIPAL)), expected);
    assert_eq!(listed(RunsOf::PrincipalAndScheduled(PRINCIPAL)), expected);
    assert_eq!(listed(RunsOf::All), expected);
    assert!(listed(RunsOf::Principal("prn_someone_else")).is_empty());
}

/// Leases: each name takes the lowest free integer of its range; an item waits, holding none,
/// when any name has none free, and keeps the instant it began to wait; the waiters are read in
/// that order; and a flow's end releases what its items hold.
#[test]
fn leases_take_the_lowest_free_integer_of_every_name() {
    let (_temp, mut store) = running_flow("leases");
    let ranges = vec![
        LeaseRange {
            name: "port".to_owned(),
            low: 10,
            high: 12,
        },
        LeaseRange {
            name: "slot".to_owned(),
            low: 0,
            high: 0,
        },
    ];
    let items: Vec<Instance> = (0..3).map(|i| Instance::new(FLOW, "scope", &[i])).collect();
    for item in 0..3 {
        begin(&mut store, "scope", &[item], Begin::Pending);
    }
    assert_eq!(
        noting(&mut store, &[FLOW], |store| store.take_leases(
            &items[0],
            &ranges,
            &[],
            NOW_MS,
            &mut never
        ))
        .unwrap(),
        LeaseOutcome::Taken(vec![("port".to_owned(), 10), ("slot".to_owned(), 0)])
    );
    assert_eq!(
        noting(&mut store, &[FLOW], |store| store.take_leases(
            &items[1],
            &ranges,
            &[],
            NOW_MS + 1,
            &mut never
        ))
        .unwrap(),
        LeaseOutcome::Waiting { since: NOW_MS + 1 }
    );
    assert_eq!(
        noting(&mut store, &[], |store| store.take_leases(
            &items[1],
            &ranges,
            &[],
            NOW_MS + 5,
            &mut never
        ))
        .unwrap(),
        LeaseOutcome::Waiting { since: NOW_MS + 1 },
        "an item keeps when it began to wait"
    );
    store
        .take_leases(&items[2], &ranges, &[], NOW_MS + 2, &mut never)
        .unwrap();
    let waiting: Vec<Instance> = store
        .lease_waiters()
        .unwrap()
        .into_iter()
        .map(|row| row.instance)
        .collect();
    assert_eq!(waiting, [items[1].clone(), items[2].clone()]);
    assert_eq!(
        store
            .take_leases(&items[0], &ranges, &[], NOW_MS + 6, &mut never)
            .unwrap(),
        LeaseOutcome::Taken(vec![("port".to_owned(), 10), ("slot".to_owned(), 0)]),
        "an item that holds its leases answers them"
    );
    assert!(
        store
            .flow_leases(FLOW)
            .unwrap()
            .iter()
            .all(|lease| lease.item == items[0])
    );
    noting(&mut store, &[FLOW], |store| {
        store.settle_steps(
            FLOW,
            &items
                .iter()
                .map(|item| (item.clone(), Settlement::Skipped(SkipReason::FlowStopped)))
                .collect::<Vec<_>>(),
            &[],
            &[],
            NOW_MS + 7,
            &mut never,
        )
    })
    .unwrap();
    assert!(store.flow_leases(FLOW).unwrap().is_empty());
    assert!(store.lease_waiters().unwrap().is_empty());
    assert_eq!(
        store
            .take_leases(&items[0], &ranges, &[], NOW_MS + 8, &mut never)
            .unwrap(),
        LeaseOutcome::NotPending
    );
}

/// Items waiting for the same name take them in the order they began to wait: an earlier waiter
/// that could take every lease now takes first, so a later item takes only what it leaves, and
/// waits when that is nothing; an earlier waiter short of a name takes nothing, so an item that
/// needs none of what it lacks takes a free integer of a name they share.
#[test]
fn an_item_takes_only_what_the_earlier_waiters_leave() {
    let (_temp, mut store) = running_flow("lease-queue");
    let port = LeaseRange {
        name: "port".to_owned(),
        low: 10,
        high: 11,
    };
    let slot = LeaseRange {
        name: "slot".to_owned(),
        low: 0,
        high: 0,
    };
    let both = vec![port.clone(), slot.clone()];
    let items: Vec<Instance> = (0..5).map(|i| Instance::new(FLOW, "scope", &[i])).collect();
    for item in 0..5 {
        begin(&mut store, "scope", &[item], Begin::Pending);
    }
    let (holder, waiter, port_only, slot_only, late) =
        (&items[0], &items[1], &items[2], &items[3], &items[4]);
    store
        .take_leases(holder, std::slice::from_ref(&slot), &[], NOW_MS, &mut never)
        .unwrap();
    assert_eq!(
        store
            .take_leases(waiter, &both, &[], NOW_MS + 1, &mut never)
            .unwrap(),
        LeaseOutcome::Waiting { since: NOW_MS + 1 }
    );
    assert_eq!(
        store
            .take_leases(
                port_only,
                std::slice::from_ref(&port),
                std::slice::from_ref(&both),
                NOW_MS + 2,
                &mut never
            )
            .unwrap(),
        LeaseOutcome::Taken(vec![("port".to_owned(), 10)]),
        "a waiter short of a slot holds back no item that needs only a port"
    );
    assert_eq!(
        store
            .take_leases(
                slot_only,
                std::slice::from_ref(&slot),
                std::slice::from_ref(&both),
                NOW_MS + 3,
                &mut never
            )
            .unwrap(),
        LeaseOutcome::Waiting { since: NOW_MS + 3 }
    );

    // The holder's slot is released: the waiter could take both, so the item behind it takes
    // nothing, and nor does one that needs the port the waiter would take.
    store
        .settle_steps(
            FLOW,
            &[(holder.clone(), Settlement::Skipped(SkipReason::FlowStopped))],
            &[],
            &[],
            NOW_MS + 4,
            &mut never,
        )
        .unwrap();
    let ahead_of_slot_only = vec![both.clone()];
    assert_eq!(
        store
            .take_leases(
                slot_only,
                std::slice::from_ref(&slot),
                &ahead_of_slot_only,
                NOW_MS + 5,
                &mut never
            )
            .unwrap(),
        LeaseOutcome::Waiting { since: NOW_MS + 3 },
        "the slot is the earlier waiter's"
    );
    assert_eq!(
        store
            .take_leases(
                late,
                std::slice::from_ref(&port),
                &[both.clone(), vec![slot.clone()]],
                NOW_MS + 6,
                &mut never,
            )
            .unwrap(),
        LeaseOutcome::Waiting { since: NOW_MS + 6 },
        "the last free port is the earlier waiter's"
    );
    assert_eq!(
        store.flow_leases(FLOW).unwrap().len(),
        1,
        "only the item that took a port holds one"
    );
    assert_eq!(
        store
            .take_leases(waiter, &both, &[], NOW_MS + 7, &mut never)
            .unwrap(),
        LeaseOutcome::Taken(vec![("port".to_owned(), 11), ("slot".to_owned(), 0)])
    );
    let waiting: Vec<Instance> = store
        .lease_waiters()
        .unwrap()
        .into_iter()
        .map(|row| row.instance)
        .collect();
    assert_eq!(waiting, [slot_only.clone(), late.clone()]);
}

/// A timeout the run's process saw begin before any other stop names what stopped a service
/// even when its scope's end was recorded meanwhile, since the run's state follows it; a scope's
/// end that began first stays, and so does a cancellation, whatever the finish names.
#[test]
fn a_timeout_that_began_first_replaces_a_scope_end_recorded_after_it() {
    for (case, cancelled, by, kept) in [
        (
            "readiness",
            false,
            Some(StoppedBy::ReadinessTimeout),
            "readiness_timeout",
        ),
        ("own", false, Some(StoppedBy::Timeout), "timeout"),
        ("scope-end-first", false, None, "scope_end"),
        ("cancelled", true, Some(StoppedBy::Timeout), "cancellation"),
    ] {
        let (_temp, mut store) = running_flow(&format!("finished-by-{case}"));
        let svc = instance("svc");
        begin(&mut store, "svc", &[], Begin::Pending);
        running_step(&mut store, &svc, "run_svc");
        if cancelled {
            store
                .cancel_flow(FLOW, None, Some(PRINCIPAL), NOW_MS + 2_000, &mut never)
                .unwrap();
        } else {
            store
                .settle_steps(
                    FLOW,
                    &[],
                    &[],
                    &["run_svc".to_owned()],
                    NOW_MS + 2_000,
                    &mut never,
                )
                .unwrap();
            assert_eq!(stopped_by(&store, "run_svc").as_deref(), Some("scope_end"));
        }
        let mut ended = succeeded(NOW_MS + 3_000);
        if by.is_some() {
            "timed_out".clone_into(&mut ended.state);
        }
        assert!(
            store
                .finish_step(
                    "run_svc",
                    &ended,
                    by,
                    StepNext::Settle {
                        failed: by.is_some()
                    },
                    &clock(3_000),
                    &mut never,
                )
                .unwrap(),
            "{case}"
        );
        assert_eq!(
            stopped_by(&store, "run_svc").as_deref(),
            Some(kept),
            "{case}"
        );
    }
}

/// A flow case's offering step settles `offered` in its `step.begin` commit and makes no offer
/// (`spec/results/verification.md`, a flow case); in any other flow's run the store refuses it
/// and writes nothing, so an `offered` instance there always has its offer.
#[test]
fn a_played_offering_step_settles_offered_with_no_offer_only_in_a_flow_case() {
    let (_temp, mut store) = running_flow_case("played");
    begin(&mut store, "delete", &[], Begin::PlayedOffer);
    let delete = store.flow_instance(&instance("delete")).unwrap().unwrap();
    assert_eq!(
        (delete.lane, delete.settlement),
        (
            Lane::Settled,
            Some(Settlement::Offered(OfferReason::PersonOffer))
        )
    );
    assert!(delete.began_at.is_some());
    assert!(store.flow_offers(FLOW).unwrap().is_empty());

    let (_temp, mut store) = running_flow("played-outside");
    let refused = store.begin_step(
        FLOW,
        &[NewInstance {
            step: "delete".to_owned(),
            items: Vec::new(),
            begin: Begin::PlayedOffer,
        }],
        &[],
        &clock(0),
        &mut never,
    );
    assert!(matches!(refused, Err(StoreError::Invalid { .. })));
    assert_eq!(store.flow_instance(&instance("delete")).unwrap(), None);
}

/// A flow case's detached step settles `handed_off` in a `step.settle` commit, with no step run
/// and so no key (`spec/results/verification.md`, a flow case); in any other flow's run the store
/// refuses it and writes nothing, so a `handed_off` instance there always has its run.
#[test]
fn a_played_detached_step_settles_handed_off_with_no_run_only_in_a_flow_case() {
    let (_temp, mut store) = running_flow_case("played-hand-off");
    let hand = instance("hand");
    begin(&mut store, "hand", &[], Begin::Pending);
    let settled = store
        .settle_steps(
            FLOW,
            &[(hand.clone(), Settlement::HandedOff)],
            &[],
            &[],
            NOW_MS + 1_000,
            &mut never,
        )
        .unwrap();
    assert_eq!(settled, 1);
    let row = store.flow_instance(&hand).unwrap().unwrap();
    assert_eq!(
        (row.lane, row.settlement),
        (Lane::Settled, Some(Settlement::HandedOff))
    );
    assert!(store.flow_step_runs(FLOW).unwrap().is_empty());

    let (_temp, mut store) = running_flow("played-hand-off-outside");
    begin(&mut store, "hand", &[], Begin::Pending);
    let refused = store.settle_steps(
        FLOW,
        &[(hand.clone(), Settlement::HandedOff)],
        &[],
        &[],
        NOW_MS + 1_000,
        &mut never,
    );
    assert!(matches!(refused, Err(StoreError::Invalid { .. })));
    let row = store.flow_instance(&hand).unwrap().unwrap();
    assert_eq!((row.lane, row.settlement), (Lane::Pending, None));
}

/// A park ends on the flow's clock alone: setting the wall clock moves neither a park's end nor
/// an offer's, and the next wake is the earliest of a deadline, the first instant past a wait on
/// the person and the first instant past an offer's end. A wait on the person and an offer each
/// last through the instant their end names (`spec/policy/flows.md`, person steps).
#[test]
fn parks_and_offers_end_on_the_continuous_clock() {
    let (_temp, mut store) = running_flow("continuous");
    begin(
        &mut store,
        "wait",
        &[],
        Begin::ParkedOnPerson { wait_ms: 60_000 },
    );
    begin(&mut store, "delete", &[], Begin::Offered(offer("off_1")));
    assert_eq!(
        store.next_flow_wake(BOOT, clock(0).continuous_ms).unwrap(),
        Some(clock(60_001).continuous_ms)
    );
    assert_eq!(
        store
            .next_flow_wake(BOOT, clock(60_001).continuous_ms)
            .unwrap(),
        Some(clock(TIMEOUT_MS).continuous_ms),
        "a wake due already is left out"
    );
    assert_eq!(
        store
            .next_flow_wake("boot-2", clock(0).continuous_ms)
            .unwrap(),
        None
    );
    let set_forward = FlowClock {
        wall_ms: NOW_MS + 10 * TIMEOUT_MS,
        ..clock(59_999)
    };
    assert!(
        store
            .end_parks(FLOW, &set_forward, &mut never)
            .unwrap()
            .is_empty()
    );
    assert!(
        store
            .close_offers(&set_forward, |_| false, &mut never)
            .unwrap()
            .is_empty()
    );
    let set_back = |at: i64| FlowClock {
        wall_ms: NOW_MS - TIMEOUT_MS,
        ..clock(at)
    };
    assert!(
        store
            .end_parks(FLOW, &set_back(60_000), &mut never)
            .unwrap()
            .is_empty(),
        "parked through the instant its wait ends"
    );
    assert_eq!(
        store
            .end_parks(FLOW, &set_back(60_001), &mut never)
            .unwrap(),
        [(instance("wait"), ParkedOn::Person)]
    );
    let waiting = store.waiting_steps().unwrap();
    assert!(waiting.is_empty());
    assert!(
        store
            .close_offers(&clock(OFFER_LIFETIME_MS), |_| false, &mut never)
            .unwrap()
            .is_empty(),
        "open through the instant its 24 hours end"
    );
    assert_eq!(
        store
            .close_offers(&clock(OFFER_LIFETIME_MS + 1), |_| false, &mut never)
            .unwrap(),
        [("off_1".to_owned(), OfferState::Expired)]
    );
    assert_eq!(store.open_offers().unwrap(), []);
}

/// An offer ends at its own lifetime, the one its step declares: one made to last 2 days is
/// open past 24 hours, through the instant its 2 days end, its end recorded as clock readings and
/// the flow's next wake the first instant past them, and expires once that instant has passed.
#[test]
fn an_offer_ends_at_the_lifetime_it_was_made_with() {
    const TWO_DAYS_MS: i64 = 2 * OFFER_LIFETIME_MS;
    let (_temp, mut store) = running_flow("own-lifetime");
    let longer = NewOffer {
        lifetime_ms: TWO_DAYS_MS,
        ..offer("off_long")
    };
    begin(&mut store, "delete", &[], Begin::Offered(longer));
    let made = store.offer("off_long").unwrap().unwrap();
    assert_eq!(made.expires.continuous_ms, clock(TWO_DAYS_MS).continuous_ms);
    assert_eq!(made.expires.at, clock(TWO_DAYS_MS).wall_ms);
    assert_eq!(
        store
            .next_flow_wake(BOOT, clock(OFFER_LIFETIME_MS).continuous_ms)
            .unwrap(),
        Some(clock(TWO_DAYS_MS + 1).continuous_ms),
        "past the flow's deadline, the offer's end is the next wake"
    );
    for at in [OFFER_LIFETIME_MS + 1, TWO_DAYS_MS] {
        assert!(
            store
                .close_offers(&clock(at), |_| false, &mut never)
                .unwrap()
                .is_empty(),
            "open at {at} ms"
        );
    }
    assert_eq!(
        store
            .close_offers(&clock(TWO_DAYS_MS + 1), |_| false, &mut never)
            .unwrap(),
        [("off_long".to_owned(), OfferState::Expired)]
    );
}

/// Each flow transaction that changes what a flow's step rows read records the flow's step
/// change once its commit returns, whether or not any run's state changed with it, so a watch
/// of the flow's run reads its rows again; one that writes nothing records nothing.
#[test]
fn a_flow_transaction_records_the_step_change_it_commits() {
    let (_temp, mut store) = running_flow("step-changes");
    store.take_run_changes();
    let steps = || {
        vec![RunChange::Steps {
            flow_run_id: FLOW.to_owned(),
        }]
    };
    begin(
        &mut store,
        "wait",
        &[],
        Begin::ParkedOnPerson { wait_ms: 60_000 },
    );
    assert_eq!(store.take_run_changes(), steps(), "a step began");
    begin(&mut store, "delete", &[], Begin::Offered(offer("off_1")));
    assert_eq!(store.take_run_changes(), steps(), "an offer was made");
    assert!(
        store
            .end_parks(FLOW, &clock(0), &mut never)
            .unwrap()
            .is_empty()
    );
    assert!(
        store
            .close_offers(&clock(0), |_| false, &mut never)
            .unwrap()
            .is_empty()
    );
    assert_eq!(store.take_run_changes(), [], "nothing was due");
    assert!(
        store
            .skip_waiting_step(&instance("wait"), NOW_MS, &mut never)
            .unwrap()
    );
    assert_eq!(
        store.take_run_changes(),
        steps(),
        "the person skipped a step"
    );
    assert!(store.dismiss_offer("off_1", NOW_MS, &mut never).unwrap());
    assert_eq!(
        store.take_run_changes(),
        steps(),
        "the person dismissed an offer"
    );
    assert!(!store.dismiss_offer("off_1", NOW_MS, &mut never).unwrap());
    assert!(!store.dismiss_offer("off_none", NOW_MS, &mut never).unwrap());
    assert_eq!(store.take_run_changes(), [], "no open offer to dismiss");
    begin(&mut store, "later", &[], Begin::Offered(offer("off_2")));
    store.take_run_changes();
    assert_eq!(
        store
            .close_offers(&clock(OFFER_LIFETIME_MS + 1), |_| false, &mut never)
            .unwrap(),
        [("off_2".to_owned(), OfferState::Expired)]
    );
    assert_eq!(store.take_run_changes(), steps(), "an offer expired");
}

/// What waits for the person, as the attention count reads it: a step run waiting for its
/// confirmation names its flow run, once however many of its step runs wait, and is left out of
/// the count of waiting runs, since the item of its flow's origin covers it.
#[test]
fn a_step_run_waiting_for_the_person_counts_under_its_flow() {
    let (_temp, mut store) = running_flow("awaiting");
    assert_eq!(
        store.flows_awaiting_confirmation().unwrap(),
        Vec::<String>::new()
    );
    for step in ["first", "second"] {
        begin(&mut store, step, &[], Begin::Pending);
        store
            .claim_step(
                &claim_of(&instance(step), &format!("run_{step}")),
                |_| awaiting(&format!("cfm_{step}")),
                &mut never,
            )
            .unwrap();
        assert_eq!(
            state(&store, &format!("run_{step}")),
            "awaiting_confirmation"
        );
    }
    assert_eq!(store.flows_awaiting_confirmation().unwrap(), [FLOW]);
    assert_eq!(store.awaiting_confirmation_count().unwrap(), 0);
}

/// The reads `offer.list` is served from: open offers newest first, with the reason their
/// instance records, and waiting steps newest park first.
#[test]
fn open_offers_and_waiting_steps_are_read_newest_first() {
    let (_temp, mut store) = running_flow("offer-list");
    begin(&mut store, "first", &[], Begin::Offered(offer("off_1")));
    let later = clock(5_000);
    store
        .begin_step(
            FLOW,
            &[
                NewInstance {
                    step: "second".to_owned(),
                    items: vec![],
                    begin: Begin::Offered(offer("off_2")),
                },
                NewInstance {
                    step: "approve".to_owned(),
                    items: vec![],
                    begin: Begin::ParkedOnPerson { wait_ms: 1_000 },
                },
            ],
            &[],
            &later,
            &mut never,
        )
        .unwrap();
    begin(
        &mut store,
        "confirm",
        &[],
        Begin::ParkedOnPerson { wait_ms: 1_000 },
    );
    let open: Vec<(String, OfferReason, i64)> = store
        .open_offers()
        .unwrap()
        .into_iter()
        .map(|offer| (offer.offer_id, offer.reason, offer.made_at))
        .collect();
    assert_eq!(
        open,
        [
            ("off_2".to_owned(), OfferReason::PersonOffer, NOW_MS + 5_000),
            ("off_1".to_owned(), OfferReason::PersonOffer, NOW_MS)
        ]
    );
    let offer = store.offer("off_2").unwrap().unwrap();
    assert_eq!(
        offer.expires,
        Reading {
            boot: BOOT.to_owned(),
            continuous_ms: later.continuous_ms + OFFER_LIFETIME_MS,
            at: later.wall_ms + OFFER_LIFETIME_MS
        }
    );
    let waiting: Vec<String> = store
        .waiting_steps()
        .unwrap()
        .into_iter()
        .map(|row| row.instance.step)
        .collect();
    assert_eq!(waiting, ["approve", "confirm"]);
}

/// `step.begin` writes nothing for a flow that isn't running past its boundary, and refuses a
/// settlement that needs an offer or a run of its own.
#[test]
fn a_step_begins_only_in_a_running_flow() {
    let (_temp, mut store) = prepared("begin-refused");
    request_run(&mut store, FLOW, FLOW_COMMAND);
    let pending = [NewInstance {
        step: "scan".to_owned(),
        items: vec![],
        begin: Begin::Pending,
    }];
    assert!(
        !store
            .begin_step(FLOW, &pending, &[], &clock(0), &mut never)
            .unwrap()
    );
    let (_temp, mut store) = running_flow("begin-invalid");
    let handed = [NewInstance {
        step: "scan".to_owned(),
        items: vec![],
        begin: Begin::Settled(Settlement::HandedOff),
    }];
    assert!(matches!(
        store.begin_step(FLOW, &handed, &[], &clock(0), &mut never),
        Err(StoreError::Invalid { .. })
    ));
    assert!(store.flow_instances(FLOW).unwrap().is_empty());
}

/// A sub-flow refused at its own boundary settles its instance in its parent `ran`, failed.
#[test]
fn a_refused_sub_flow_fails_its_step() {
    let (_temp, mut store) = running_flow("sub-refused");
    let sub = instance("sub");
    begin(&mut store, "sub", &[], Begin::Pending);
    claim(&mut store, &sub, "run_sub", &mut never).unwrap();
    let outcome = noting(&mut store, &[FLOW], |store| {
        store.dispatch_flow(
            "run_sub",
            &clock(1_000),
            |_| FlowDispatchDecision::Refuse {
                error_json: error("not_approved"),
                confirmation: ConfirmationState::Invalidated,
                stopped_by: None,
            },
            &mut never,
        )
    })
    .unwrap();
    assert_eq!(outcome, DispatchOutcome::Refused);
    assert_eq!(state(&store, "run_sub"), "rejected");
    assert_eq!(
        row(&store, &sub).settlement,
        Some(Settlement::Ran { failed: true })
    );
    assert!(store.flow_run("run_sub").unwrap().is_none());
}

/// A cancellation of one step cancels only that instance's runs in flight, ends a poll's run
/// between its attempts, and leaves a parked retry as it is; a cancellation of the flow reaches
/// the step runs of a sub-flow under it.
#[test]
fn a_cancellation_reaches_the_runs_it_names() {
    let (_temp, mut store) = running_flow("cancel-steps");
    let poll = instance("watch");
    begin(&mut store, "watch", &[], Begin::Pending);
    let mut first = claim_of(&poll, "run_p");
    first.poll = true;
    store
        .claim_step(&first, |_| RequestDecision::Queued, &mut never)
        .unwrap();
    dispatch_step(&mut store, "run_p");
    start(&mut store, "run_p", 1);
    store
        .finish_poll_attempt(
            "run_p",
            &attempt_end("succeeded", false),
            &PollNext::Park {
                interval_ms: 60_000,
            },
            &clock(3_000),
            &mut never,
        )
        .unwrap();
    begin(&mut store, "other", &[], Begin::Pending);
    claim(&mut store, &instance("other"), "run_o", &mut never).unwrap();
    let outcome = noting(&mut store, &[FLOW], |store| {
        store.cancel_flow(
            FLOW,
            Some(std::slice::from_ref(&poll)),
            Some(PRINCIPAL),
            NOW_MS + 4_000,
            &mut never,
        )
    })
    .unwrap();
    assert_eq!(
        outcome,
        FlowCancelOutcome::Cancelled {
            flow_already_requested: None,
            step_runs: vec![overcoil_store::flows::CancelledStep {
                run_id: "run_p".to_owned(),
                ended: true
            }],
            already_requested: vec![],
        }
    );
    assert_eq!(state(&store, "run_p"), "cancelled");
    assert_eq!(
        row(&store, &poll).settlement,
        Some(Settlement::Ran { failed: true })
    );
    assert_eq!(
        state(&store, "run_o"),
        "queued",
        "another step is left alone"
    );
    assert_eq!(store.run(FLOW).unwrap().unwrap().cancel_requested_at, None);

    // A sub-flow's own step runs are reached through it.
    let sub = instance("sub");
    begin(&mut store, "sub", &[], Begin::Pending);
    claim(&mut store, &sub, "run_sub", &mut never).unwrap();
    dispatch_sub(&mut store, "run_sub");
    begin_in(&mut store, "run_sub", "inner", &[]);
    claim(
        &mut store,
        &Instance::new("run_sub", "inner", &[]),
        "run_inner",
        &mut never,
    )
    .unwrap();
    let FlowCancelOutcome::Cancelled { step_runs, .. } =
        noting(&mut store, &[FLOW, "run_sub"], |store| {
            store.cancel_flow(FLOW, None, Some(PRINCIPAL), NOW_MS + 5_000, &mut never)
        })
        .unwrap()
    else {
        panic!("the flow is running");
    };
    let reached: Vec<(&str, bool)> = step_runs
        .iter()
        .map(|step| (step.run_id.as_str(), step.ended))
        .collect();
    assert_eq!(
        reached,
        [("run_o", true), ("run_sub", false), ("run_inner", true)]
    );
    assert!(
        store
            .run("run_sub")
            .unwrap()
            .unwrap()
            .cancel_requested_at
            .is_some()
    );
    assert!(matches!(
        store
            .cancel_flow(FLOW, None, Some(PRINCIPAL), NOW_MS + 6_000, &mut never)
            .unwrap(),
        FlowCancelOutcome::Cancelled {
            flow_already_requested: Some(true),
            ..
        }
    ));
    assert_eq!(
        store
            .cancel_flow("run_none", None, None, NOW_MS, &mut never)
            .unwrap(),
        FlowCancelOutcome::NotRunning
    );
}

/// Skipping clean-up steps stops the flow in the same commit: the flow's cancellation is
/// recorded with the person, every step run in flight is cancelled as `flow.cancel` cancels it, a
/// clean-up step already claimed included, and each clean-up step with no run claimed, of the
/// flow or of a sub-flow under it, settles skipped, so none can be claimed between the stop and
/// the skip. Once the cancellation was requested, the decision cancels nothing more and a
/// clean-up step claimed since is left to its run. An instance of another flow is refused with
/// nothing written, and a flow's run that isn't running writes nothing.
#[test]
fn skipping_clean_up_steps_stops_the_flow_in_the_same_commit() {
    let (_temp, mut store) = running_flow("skip-cleanup");
    let build = instance("build");
    let tidy = instance("tidy");
    let sweep = instance("sweep");
    let close = instance("close");
    begin(&mut store, "build", &[], Begin::Pending);
    running_step(&mut store, &build, "run_b");
    begin(&mut store, "tidy", &[], Begin::Pending);
    claim(&mut store, &tidy, "run_t", &mut never).unwrap();
    begin(&mut store, "sweep", &[], Begin::Pending);
    begin(&mut store, "sub", &[], Begin::Pending);
    claim(&mut store, &instance("sub"), "run_sub", &mut never).unwrap();
    dispatch_sub(&mut store, "run_sub");
    let inner = Instance::new("run_sub", "close", &[]);

    assert!(matches!(
        store.skip_cleanup(
            FLOW,
            Some(PRINCIPAL),
            &[sweep.clone(), Instance::new("run_elsewhere", "close", &[])],
            &[],
            NOW_MS + 4_000,
            &mut never,
        ),
        Err(StoreError::Invalid { .. })
    ));
    assert_eq!(store.run(FLOW).unwrap().unwrap().cancel_requested_at, None);
    assert_eq!(row(&store, &sweep).lane, Lane::Pending);

    store.take_run_changes();
    let outcome = store
        .skip_cleanup(
            FLOW,
            Some(PRINCIPAL),
            &[tidy.clone(), sweep.clone(), close.clone(), inner.clone()],
            &[],
            NOW_MS + 5_000,
            &mut never,
        )
        .unwrap();
    let step = |run_id: &str, ended| CancelledStep {
        run_id: run_id.to_owned(),
        ended,
    };
    assert_eq!(
        outcome,
        CleanupSkipOutcome::Skipped {
            flow_already_requested: false,
            step_runs: vec![
                step("run_b", false),
                step("run_t", true),
                step("run_sub", false)
            ],
            already_requested: vec![],
            skipped: vec![sweep.clone(), close.clone(), inner.clone()],
        }
    );
    let flow = store.run(FLOW).unwrap().unwrap();
    assert_eq!(flow.cancel_requested_at, Some(NOW_MS + 5_000));
    assert_eq!(flow.cancel_principal_id.as_deref(), Some(PRINCIPAL));
    assert_eq!(state(&store, "run_t"), "cancelled");
    assert_eq!(stopped_by(&store, "run_t").as_deref(), Some("cancellation"));
    assert_eq!(
        row(&store, &tidy).settlement,
        Some(Settlement::Ran { failed: true })
    );
    let skipped = Some(Settlement::Skipped(SkipReason::PersonSkipped));
    for instance in [&sweep, &close, &inner] {
        assert_eq!(
            row(&store, instance).settlement,
            skipped,
            "{}",
            instance.step
        );
    }
    assert!(
        store
            .run("run_b")
            .unwrap()
            .unwrap()
            .cancel_requested_at
            .is_some()
    );
    let changes = store.take_run_changes();
    assert_eq!(
        steps_noted(&changes),
        [FLOW, "run_sub"],
        "a clean-up step of the sub-flow was skipped"
    );
    assert!(changes.iter().any(|change| matches!(
        change,
        RunChange::State { run_id, state, .. } if run_id == "run_t" && state == "cancelled"
    )));
    assert_eq!(
        claim(&mut store, &sweep, "run_s", &mut never).unwrap(),
        ClaimOutcome::NotClaimable
    );

    let wrap = instance("wrap");
    begin(&mut store, "wrap", &[], Begin::Pending);
    claim(&mut store, &wrap, "run_w", &mut never).unwrap();
    assert_eq!(
        store
            .skip_cleanup(
                FLOW,
                Some(PRINCIPAL),
                std::slice::from_ref(&wrap),
                &[],
                NOW_MS + 6_000,
                &mut never,
            )
            .unwrap(),
        CleanupSkipOutcome::Skipped {
            flow_already_requested: true,
            step_runs: vec![],
            already_requested: vec![],
            skipped: vec![],
        }
    );
    assert_eq!(state(&store, "run_w"), "queued");
    assert_eq!(
        store.run(FLOW).unwrap().unwrap().cancel_requested_at,
        Some(NOW_MS + 5_000)
    );
    assert_eq!(
        store
            .skip_cleanup("run_none", None, &[], &[], NOW_MS, &mut never)
            .unwrap(),
        CleanupSkipOutcome::NotRunning
    );
}

/// The deadline stop reaches a poll between its attempts, which ends `timed_out`, and a sub-flow
/// running under the flow, which records its own stop; a second stop changes nothing.
#[test]
fn a_deadline_stop_reaches_polls_and_sub_flows() {
    let (_temp, mut store) = running_flow("deadline-reach");
    let poll = instance("watch");
    begin(&mut store, "watch", &[], Begin::Pending);
    let mut first = claim_of(&poll, "run_p");
    first.poll = true;
    store
        .claim_step(&first, |_| RequestDecision::Queued, &mut never)
        .unwrap();
    dispatch_step(&mut store, "run_p");
    start(&mut store, "run_p", 1);
    store
        .finish_poll_attempt(
            "run_p",
            &attempt_end("succeeded", false),
            &PollNext::Park {
                interval_ms: 60_000,
            },
            &clock(3_000),
            &mut never,
        )
        .unwrap();
    let sub = instance("sub");
    begin(&mut store, "sub", &[], Begin::Pending);
    claim(&mut store, &sub, "run_sub", &mut never).unwrap();
    dispatch_sub(&mut store, "run_sub");
    begin_in(&mut store, "run_sub", "inner", &[]);
    let inner = Instance::new("run_sub", "inner", &[]);
    running_step(&mut store, &inner, "run_inner");
    let outcome = noting(&mut store, &[FLOW, "run_sub"], |store| {
        store.stop_flow_at_deadline(
            FLOW,
            &clock(TIMEOUT_MS),
            &mut no_scopes,
            &mut no_services,
            &mut never,
        )
    })
    .unwrap();
    assert_eq!(
        outcome,
        DeadlineOutcome::Stopped {
            stopping: vec!["run_inner".to_owned()]
        }
    );
    assert_eq!(state(&store, "run_p"), "timed_out");
    assert_eq!(
        stopped_by(&store, "run_p").as_deref(),
        Some("flow_deadline")
    );
    assert_eq!(
        row(&store, &poll).settlement,
        Some(Settlement::Ran { failed: true })
    );
    assert!(
        store
            .flow_run("run_sub")
            .unwrap()
            .unwrap()
            .deadline_stopped_at
            .is_some()
    );
    assert_eq!(
        stopped_by(&store, "run_sub").as_deref(),
        Some("flow_deadline")
    );
    assert_eq!(
        stopped_by(&store, "run_inner").as_deref(),
        Some("flow_deadline")
    );
    assert_eq!(
        store
            .stop_flow_at_deadline(
                FLOW,
                &clock(TIMEOUT_MS + 1),
                &mut no_scopes,
                &mut no_services,
                &mut never,
            )
            .unwrap(),
        DeadlineOutcome::AlreadyStopped
    );
    // The sub-flow ends `timed_out` whatever its coordinator composed, and its step fails in the
    // parent as the parent's decision says.
    let mut finish = succeeded(NOW_MS + TIMEOUT_MS + 2_000);
    finish.state = "timed_out".to_owned();
    store
        .finish_step(
            "run_inner",
            &finish,
            Some(StoppedBy::FlowDeadline),
            StepNext::Settle { failed: true },
            &clock(TIMEOUT_MS + 2_000),
            &mut never,
        )
        .unwrap();
    let end = FlowEnd {
        state: "failed".to_owned(),
        composed: composed("timed_out"),
        parent: StepNext::Settle { failed: true },
    };
    assert_eq!(
        noting(&mut store, &[FLOW], |store| store.settle_flow(
            "run_sub",
            &end,
            &clock(TIMEOUT_MS + 3_000),
            &mut never
        ))
        .unwrap(),
        FlowSettleOutcome::Ended {
            state: "timed_out".to_owned(),
            removed: vec![]
        }
    );
    assert_eq!(
        row(&store, &sub).settlement,
        Some(Settlement::Ran { failed: true })
    );
}

/// A flow settles only once every instance it began settled, its sub-flows' included; each
/// sub-flow's own end marks what its `keep` doesn't keep and settles its step in the parent; and
/// a detached run's artifacts are left alone, with the flow result written at the end.
#[test]
fn a_flows_end_decides_its_steps_artifacts() {
    let (_temp, mut store) = running_flow("keep");
    let artifact = |path: &str| overcoil_store::runs::AdmittedArtifact {
        path: path.to_owned(),
        size_bytes: 1,
        media_type: None,
        admitted_at: NOW_MS,
        expires_at: None,
    };
    // Two sub-flows, each with one step run that admitted one artifact.
    for sub in ["kept", "dropped"] {
        let step = instance(sub);
        begin(&mut store, sub, &[], Begin::Pending);
        let run_id = format!("run_{sub}");
        claim(&mut store, &step, &run_id, &mut never).unwrap();
        dispatch_sub(&mut store, &run_id);
        begin_in(&mut store, &run_id, "inner", &[]);
        let inner_run = format!("run_{sub}_inner");
        running_step(
            &mut store,
            &Instance::new(&run_id, "inner", &[]),
            &inner_run,
        );
        let mut finish = succeeded(NOW_MS + 3_000);
        finish.artifacts = vec![artifact("a.txt")];
        store
            .finish_step(
                &inner_run,
                &finish,
                None,
                StepNext::Settle { failed: false },
                &clock(3_000),
                &mut never,
            )
            .unwrap();
    }
    // A detached run's artifacts follow its own command.
    begin(&mut store, "fix", &[0], Begin::Pending);
    store
        .hand_off(
            &hand_off(FLOW, 0, "k", 0, (None, None)),
            |_| Some(RequestDecision::Queued),
            &mut never,
        )
        .unwrap();
    dispatch_step(&mut store, "run_run_flow_0");
    start(&mut store, "run_run_flow_0", 9);
    let mut finish = succeeded(NOW_MS + 3_000);
    finish.artifacts = vec![artifact("d.txt")];
    store
        .finish_step(
            "run_run_flow_0",
            &finish,
            None,
            StepNext::Settle { failed: false },
            &clock(3_000),
            &mut never,
        )
        .unwrap();
    let end = |state: &str, kept_flows: Vec<String>| FlowEnd {
        state: state.to_owned(),
        composed: ComposedFlow {
            kept_flows,
            ..composed(state)
        },
        parent: StepNext::Settle { failed: false },
    };
    assert_eq!(
        store
            .settle_flow(FLOW, &end("succeeded", vec![]), &clock(4_000), &mut never)
            .unwrap(),
        FlowSettleOutcome::Unsettled,
        "the sub-flows are still running"
    );
    for sub in ["run_kept", "run_dropped"] {
        store
            .settle_flow(sub, &end("succeeded", vec![]), &clock(4_000), &mut never)
            .unwrap();
    }
    // A sub-flow's own end with no keep marked its step's artifact.
    assert_eq!(
        store.artifacts("run_kept_inner").unwrap()[0]
            .removal_reason
            .as_deref(),
        Some("flow_ended")
    );
    assert_eq!(
        row(&store, &instance("kept")).settlement,
        Some(Settlement::Ran { failed: false })
    );
    let ended = store
        .settle_flow(
            FLOW,
            &end("succeeded", vec!["run_kept".to_owned()]),
            &clock(5_000),
            &mut never,
        )
        .unwrap();
    assert_eq!(
        ended,
        FlowSettleOutcome::Ended {
            state: "succeeded".to_owned(),
            removed: vec![]
        },
        "everything left was already marked by the sub-flows' own ends"
    );
    assert_eq!(
        store.artifacts("run_run_flow_0").unwrap()[0].removal_reason,
        None
    );
    let result = store.run_result(FLOW).unwrap().unwrap();
    assert_eq!(result.diagnostics_json, "[]");
    assert_eq!(result.read_at, NOW_MS + 5_000);
}

/// What a step run reported for its flow is written by its finish whatever its command's
/// retention, so a run that keeps metadata only still passes its outputs on; the flow's end
/// clears it, and records whether the flow's own outputs were accepted beside the step run's.
#[test]
fn what_a_step_run_reported_lasts_as_long_as_its_flow() {
    let (_temp, mut store) = running_flow("reported");
    begin(&mut store, "read", &[], Begin::Pending);
    running_step(&mut store, &instance("read"), "run_read");
    let mut finish = succeeded(NOW_MS + 3_000);
    finish.metadata_only = true;
    finish.outputs_accepted = Some(true);
    finish.reported = Some(overcoil_store::runs::Reported {
        outputs_json: Some(r#"{"n":1}"#.to_owned()),
        deliverables_json: r#"[{"path":"a.txt","label":"report"}]"#.to_owned(),
    });
    store
        .finish_step(
            "run_read",
            &finish,
            None,
            StepNext::Settle { failed: false },
            &clock(3_000),
            &mut never,
        )
        .unwrap();
    let reported = |store: &overcoil_store::open::Store| {
        let [step_run] = store.flow_step_runs(FLOW).unwrap().try_into().unwrap();
        (step_run.outputs_json, step_run.deliverables_json)
    };
    assert_eq!(
        reported(&store),
        (
            Some(r#"{"n":1}"#.to_owned()),
            Some(r#"[{"path":"a.txt","label":"report"}]"#.to_owned())
        )
    );
    assert!(
        store
            .run_result("run_read")
            .unwrap()
            .unwrap()
            .result_json
            .is_none(),
        "the run itself keeps metadata only"
    );
    assert_eq!(
        store.run("run_read").unwrap().unwrap().outputs_accepted,
        Some(true)
    );
    let end = FlowEnd {
        state: "succeeded".to_owned(),
        composed: ComposedFlow {
            outputs_accepted: Some(false),
            ..composed("succeeded")
        },
        parent: StepNext::Settle { failed: false },
    };
    store
        .settle_flow(FLOW, &end, &clock(4_000), &mut never)
        .unwrap();
    assert_eq!(reported(&store), (None, None));
    assert_eq!(
        store.run(FLOW).unwrap().unwrap().outputs_accepted,
        Some(false)
    );
    assert_eq!(
        store.run("run_read").unwrap().unwrap().outputs_accepted,
        Some(true)
    );
}

/// `keep` decides only what a flow's own end marks: an artifact a kept sub-flow left stays, one
/// under a sub-flow `keep` doesn't name is marked at the parent's end.
#[test]
fn keep_names_the_steps_whose_artifacts_outlive_the_flow() {
    let (_temp, mut store) = running_flow("keep-depth");
    for sub in ["kept", "dropped"] {
        let step = instance(sub);
        begin(&mut store, sub, &[], Begin::Pending);
        let run_id = format!("run_{sub}");
        claim(&mut store, &step, &run_id, &mut never).unwrap();
        dispatch_sub(&mut store, &run_id);
        begin_in(&mut store, &run_id, "inner", &[]);
        let inner_run = format!("run_{sub}_inner");
        running_step(
            &mut store,
            &Instance::new(&run_id, "inner", &[]),
            &inner_run,
        );
        let mut finish = succeeded(NOW_MS + 3_000);
        finish.artifacts = vec![overcoil_store::runs::AdmittedArtifact {
            path: "a.txt".to_owned(),
            size_bytes: 1,
            media_type: None,
            admitted_at: NOW_MS,
            expires_at: None,
        }];
        store
            .finish_step(
                &inner_run,
                &finish,
                None,
                StepNext::Settle { failed: false },
                &clock(3_000),
                &mut never,
            )
            .unwrap();
        // Each sub-flow keeps its inner step.
        let keep_inner = FlowEnd {
            state: "succeeded".to_owned(),
            composed: ComposedFlow {
                kept: vec![KeptArtifact {
                    run_id: inner_run.clone(),
                    path: "a.txt".to_owned(),
                }],
                ..composed("succeeded")
            },
            parent: StepNext::Settle { failed: false },
        };
        store
            .settle_flow(&run_id, &keep_inner, &clock(4_000), &mut never)
            .unwrap();
    }
    let end = FlowEnd {
        state: "succeeded".to_owned(),
        composed: ComposedFlow {
            kept_flows: vec!["run_kept".to_owned()],
            ..composed("succeeded")
        },
        parent: StepNext::Settle { failed: false },
    };
    assert_eq!(
        store
            .settle_flow(FLOW, &end, &clock(5_000), &mut never)
            .unwrap(),
        FlowSettleOutcome::Ended {
            state: "succeeded".to_owned(),
            removed: vec![KeptArtifact {
                run_id: "run_dropped_inner".to_owned(),
                path: "a.txt".to_owned()
            }]
        }
    );
    assert_eq!(
        store.artifacts("run_kept_inner").unwrap()[0].removal_reason,
        None
    );
}

/// Recovery ends a flow whose sub-flow's step run it interrupted: the sub-flow ends
/// `interrupted_unknown`, its step in the parent fails, and the parent ends too, each with its
/// composed flow result; a schedule that requested the parent is paused.
#[test]
fn recovery_ends_a_flow_through_its_sub_flows() {
    let (temp, mut store) = running_flow("sub-recovery");
    crate::support::pause_after_interrupted(&mut store, 1);
    let raw = temp.raw();
    raw.execute(
        "INSERT INTO schedules (schedule_id, command_id, revision, definition_json, state,
            pause_reason, proposed_by, active_from_at, cursor_due_at, created_at, updated_at)
         VALUES ('sch_1', ?1, 1, '{}', 'enabled', NULL, NULL, ?2, ?2, ?2, ?2)",
        rusqlite::params![FLOW_COMMAND, NOW_MS],
    )
    .unwrap();
    raw.execute(
        "INSERT INTO occurrences (schedule_id, revision, due_at, outcome, reason, run_id,
            claimed_at)
         VALUES ('sch_1', 1, ?1, 'dispatched', NULL, ?2, ?1)",
        rusqlite::params![NOW_MS, FLOW],
    )
    .unwrap();
    let sub = instance("sub");
    begin(&mut store, "sub", &[], Begin::Pending);
    begin(&mut store, "after", &[], Begin::Pending);
    claim(&mut store, &sub, "run_sub", &mut never).unwrap();
    dispatch_sub(&mut store, "run_sub");
    begin_in(&mut store, "run_sub", "inner", &[]);
    begin_in(&mut store, "run_sub", "later", &[]);
    running_step(
        &mut store,
        &Instance::new("run_sub", "inner", &[]),
        "run_inner",
    );
    drop(store);
    let mut store = open(&temp);
    let mut composed_for = Vec::new();
    let mut compose = |ending: &overcoil_store::flows::EndingFlow| {
        assert!(ending.instances.iter().all(|row| row.lane == Lane::Settled));
        // The composer reads each step run as this recovery left it.
        assert_eq!(
            ending
                .runs
                .iter()
                .map(|run| (run.run_id.as_str(), run.state.as_str()))
                .collect::<Vec<_>>(),
            ending
                .step_runs
                .iter()
                .map(|step| (step.run_id.as_str(), "interrupted_unknown"))
                .collect::<Vec<_>>()
        );
        composed_for.push((ending.run.run_id.clone(), ending.state.clone()));
        composed(&ending.state)
    };
    let mut recovery = FlowRecovery {
        clock: clock(10_000),
        enclosing: &mut no_scopes,
        service: &mut no_services,
        compose: &mut compose,
    };
    let recovered = store
        .recover_with(NOW_MS + 10_000, Some(&mut recovery), &mut |_| false)
        .unwrap();
    assert_eq!(recovered.flows_ended, 2);
    assert_eq!(recovered.schedules_paused, 1);
    assert_eq!(
        composed_for,
        [
            ("run_sub".to_owned(), "interrupted_unknown".to_owned()),
            (FLOW.to_owned(), "interrupted_unknown".to_owned())
        ]
    );
    assert_eq!(state(&store, "run_inner"), "interrupted_unknown");
    assert_eq!(state(&store, "run_sub"), "interrupted_unknown");
    assert_eq!(state(&store, FLOW), "interrupted_unknown");
    assert_eq!(
        row(&store, &sub).settlement,
        Some(Settlement::Ran { failed: true })
    );
    assert_eq!(
        row(&store, &Instance::new("run_sub", "later", &[])).settlement,
        Some(Settlement::Skipped(SkipReason::FlowInterrupted))
    );
    assert_eq!(
        row(&store, &instance("after")).settlement,
        Some(Settlement::Skipped(SkipReason::FlowInterrupted))
    );
    let (schedule_state, cause): (String, String) = raw
        .query_row(
            "SELECT state, pause_reason FROM schedules WHERE schedule_id = 'sch_1'",
            [],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .unwrap();
    assert_eq!(
        (schedule_state.as_str(), cause.as_str()),
        ("paused", "interrupted_run")
    );
    assert_eq!(
        recover(&mut store, 20_000),
        Default::default(),
        "nothing is left"
    );
}

/// Recovery in a new boot session re-anchors each reading once from the wall clock, a reading
/// already past becoming now; within the same session nothing moves. Without a flow recovery, a
/// store holding a running flow is refused and nothing is written.
#[test]
fn recovery_re_anchors_the_readings_of_an_earlier_boot_session() {
    let (temp, mut store) = running_flow("re-anchor");
    begin(
        &mut store,
        "wait",
        &[],
        Begin::ParkedOnPerson { wait_ms: 60_000 },
    );
    begin(&mut store, "delete", &[], Begin::Offered(offer("off_1")));
    assert!(matches!(
        store.recover(NOW_MS + 1_000),
        Err(StoreError::FlowRecoveryNeeded)
    ));
    assert_eq!(recover(&mut store, 1_000).readings_reanchored, 0);
    drop(store);
    let mut store = open(&temp);
    // The Mac restarted: the continuous clock starts again near zero, 30 s of wall clock later.
    let recovered = {
        let mut compose = |ending: &overcoil_store::flows::EndingFlow| composed(&ending.state);
        let mut recovery = FlowRecovery {
            clock: FlowClock {
                boot: "boot-2".to_owned(),
                continuous_ms: 100,
                wall_ms: NOW_MS + 30_000,
            },
            enclosing: &mut no_scopes,
            service: &mut no_services,
            compose: &mut compose,
        };
        store
            .recover_with(NOW_MS + 30_000, Some(&mut recovery), &mut |_| false)
            .unwrap()
    };
    assert_eq!(recovered.readings_reanchored, 3);
    let deadline = store.flow_run(FLOW).unwrap().unwrap().deadline;
    assert_eq!(
        deadline,
        Reading {
            boot: "boot-2".to_owned(),
            continuous_ms: 100 + TIMEOUT_MS - 30_000,
            at: NOW_MS + TIMEOUT_MS
        }
    );
    assert_eq!(
        row(&store, &instance("wait")).until.unwrap().continuous_ms,
        100 + 30_000
    );
    assert_eq!(
        store.offer("off_1").unwrap().unwrap().expires.continuous_ms,
        100 + OFFER_LIFETIME_MS - 30_000
    );
    // A reading already past is due at once in the new session.
    let mut compose = |ending: &overcoil_store::flows::EndingFlow| composed(&ending.state);
    let mut recovery = FlowRecovery {
        clock: FlowClock {
            boot: "boot-3".to_owned(),
            continuous_ms: 50,
            wall_ms: NOW_MS + 100_000,
        },
        enclosing: &mut no_scopes,
        service: &mut no_services,
        compose: &mut compose,
    };
    store
        .recover_with(NOW_MS + 100_000, Some(&mut recovery), &mut |_| false)
        .unwrap();
    assert_eq!(
        row(&store, &instance("wait")).until.unwrap().continuous_ms,
        50
    );
    // A wait on the person lasts through its end, so it ends at the first instant past it.
    assert_eq!(
        store
            .end_parks(
                FLOW,
                &FlowClock {
                    boot: "boot-3".to_owned(),
                    continuous_ms: 51,
                    wall_ms: NOW_MS + 100_000
                },
                &mut never
            )
            .unwrap()
            .len(),
        1
    );
}

/// The recover transaction's points with flows: a stop before its commit leaves the store as it
/// was, and the next recovery settles the same; a stop after it leaves nothing more to settle.
#[test]
fn every_recover_point_with_flows_is_idempotent() {
    for point in overcoil_store::runs::RecoverPoint::ALL {
        let (temp, mut store) = running_flow(&format!("recover-{}", point.as_str()));
        begin(&mut store, "build", &[], Begin::Pending);
        claim(&mut store, &instance("build"), "run_b", &mut never).unwrap();
        begin(&mut store, "busy", &[], Begin::Pending);
        running_step(&mut store, &instance("busy"), "run_busy");
        let mut compose = |ending: &overcoil_store::flows::EndingFlow| composed(&ending.state);
        let mut recovery = FlowRecovery {
            clock: clock(10_000),
            enclosing: &mut no_scopes,
            service: &mut no_services,
            compose: &mut compose,
        };
        let stopped =
            store.recover_with(NOW_MS + 10_000, Some(&mut recovery), &mut |at| at == point);
        assert!(matches!(stopped, Err(StoreError::RecoverCrashed(at)) if at == point));
        drop(store);
        let mut store = open(&temp);
        let committed = point == overcoil_store::runs::RecoverPoint::AfterCommit;
        assert_eq!(
            state(&store, FLOW),
            if committed {
                "interrupted_unknown"
            } else {
                "running"
            },
            "{}",
            point.as_str()
        );
        let again = recover(&mut store, 20_000);
        assert_eq!(
            again.flows_ended,
            u64::from(!committed),
            "{}",
            point.as_str()
        );
        assert_eq!(state(&store, FLOW), "interrupted_unknown");
        assert_eq!(recover(&mut store, 30_000), Default::default());
    }
}

#[cfg(test)]
mod block {
    use super::*;

    /// The rows an instance sits in, by the block the recovery tests run: the fan-outs `each`,
    /// `asks`, `later` and `watch`; the fan-out scope `sites` holding the service `server` and the
    /// inner fan-out `check`; the fan-out scope `pages`, with no services, holding the inner
    /// fan-out `scan` and the inner step `ping`; and the scopes without `for_each` `review`,
    /// holding `approve` and `notes`, `idle`, holding `stay`, and `bare`, with no services,
    /// holding the inner fan-out `inner`.
    pub fn enclosing_in_block(instance: &Instance) -> Vec<Instance> {
        let at = |step: &str, items: &[u16]| Instance::new(&instance.flow_run_id, step, items);
        let items = instance.items.as_slice();
        match (instance.step.as_str(), items) {
            ("server" | "check", [scope_item]) => {
                vec![at("sites", &[*scope_item]), at("sites", &[])]
            }
            ("check", [scope_item, _]) => vec![
                at("check", &[*scope_item]),
                at("sites", &[*scope_item]),
                at("sites", &[]),
            ],
            ("scan" | "ping", [scope_item]) => {
                vec![at("pages", &[*scope_item]), at("pages", &[])]
            }
            ("scan", [scope_item, _]) => vec![
                at("scan", &[*scope_item]),
                at("pages", &[*scope_item]),
                at("pages", &[]),
            ],
            ("approve" | "notes", []) => vec![at("review", &[])],
            ("stay", []) => vec![at("idle", &[])],
            ("inner", []) => vec![at("bare", &[])],
            ("inner", [_]) => vec![at("inner", &[]), at("bare", &[])],
            _ => no_scopes(instance),
        }
    }

    /// Whether an instance is a service's in the recovery tests' block: `server`'s.
    pub fn service_in_block(instance: &Instance) -> bool {
        instance.step == "server"
    }

    /// Begins pending rows of the flow `FLOW`, each named by its step and items path.
    pub fn begin_pending(store: &mut overcoil_store::open::Store, rows: &[(&str, &[u16])]) {
        let rows: Vec<NewInstance> = rows
            .iter()
            .map(|(step, items)| NewInstance {
                step: (*step).to_owned(),
                items: items.to_vec(),
                begin: Begin::Pending,
            })
            .collect();
        assert!(
            store
                .begin_step(FLOW, &rows, &[], &clock(0), &mut never)
                .unwrap()
        );
    }

    /// Parks a pending row of the flow `FLOW` on the person, as a waiting step's begin does, which
    /// moves it out of `pending`.
    pub fn park_on_person(store: &mut overcoil_store::open::Store, step: &str, items: &[u16]) {
        let parked = Instance::new(FLOW, step, items);
        assert!(
            store
                .begin_step(
                    FLOW,
                    &[NewInstance {
                        step: step.to_owned(),
                        items: items.to_vec(),
                        begin: Begin::ParkedOnPerson { wait_ms: 60_000 },
                    }],
                    &enclosing_in_block(&parked),
                    &clock(0),
                    &mut never,
                )
                .unwrap()
        );
    }

    /// Takes a pending row's first step run to `running`, a poll's when `poll` says so.
    pub fn run_in_block(
        store: &mut overcoil_store::open::Store,
        instance: &Instance,
        run_id: &str,
        poll: bool,
        process_id: i64,
    ) {
        let mut first = claim_of(instance, run_id);
        first.poll = poll;
        first.enclosing = enclosing_in_block(instance);
        store
            .claim_step(&first, |_| RequestDecision::Queued, &mut never)
            .unwrap();
        assert_eq!(dispatch_step(store, run_id), DispatchOutcome::Dispatched);
        start(store, run_id, process_id);
    }

    /// The recover transaction over the recovery tests' block, `offset_ms` after `NOW_MS`, with the
    /// rows each flow it ends is composed from.
    pub fn recover_block(
        store: &mut overcoil_store::open::Store,
        offset_ms: i64,
    ) -> Vec<overcoil_store::flows::InstanceRow> {
        let mut ended = Vec::new();
        let mut compose = |ending: &overcoil_store::flows::EndingFlow| {
            ended.extend(ending.instances.iter().cloned());
            composed(&ending.state)
        };
        let mut enclosing = enclosing_in_block;
        let mut service = service_in_block;
        let mut recovery = FlowRecovery {
            clock: clock(offset_ms),
            enclosing: &mut enclosing,
            service: &mut service,
            compose: &mut compose,
        };
        let recovered = store
            .recover_with(NOW_MS + offset_ms, Some(&mut recovery), &mut |_| false)
            .unwrap();
        assert_eq!(recovered.flows_ended, 1);
        ended
    }

    /// A row named by its step and items path.
    pub type Named<'a> = (&'a str, &'a [u16]);

    /// How each row named settled, by its step and items path.
    pub fn settled_rows(
        store: &overcoil_store::open::Store,
        rows: &[(&str, &[u16])],
    ) -> Vec<Option<Settlement>> {
        rows.iter()
            .map(|(step, items)| row(store, &Instance::new(FLOW, step, items)).settlement)
            .collect()
    }
}

use block::*;

/// Recovery settles a fan-out's row as a whole from its items once they settled, as `step.settle`
/// settles a stopped flow's: an item running at the restart ran and failed, so the row ran and
/// failed; an item parked on its poll's next attempt fails with its poll's run `cancelled`, so its
/// row fails; and a fan-out whose list was read ran, though its items were pending or parked on
/// the person and settle skipped with `flow_interrupted`, failing with none of them. The composer
/// reads the rows as they settled, so `run.steps` and the flow result read the same.
#[test]
fn recovery_settles_a_fan_outs_row_from_its_items() {
    let (temp, mut store) = running_flow("recover-fan-outs");
    begin_pending(
        &mut store,
        &[
            ("each", &[]),
            ("each", &[0]),
            ("each", &[2]),
            ("asks", &[]),
            ("later", &[]),
            ("later", &[0]),
            ("later", &[1]),
            ("watch", &[]),
            ("watch", &[0]),
            ("watch", &[1]),
            ("report", &[]),
        ],
    );
    run_in_block(
        &mut store,
        &Instance::new(FLOW, "each", &[0]),
        "run_e0",
        false,
        201,
    );
    park_on_person(&mut store, "each", &[1]);
    park_on_person(&mut store, "asks", &[0]);
    park_on_person(&mut store, "asks", &[1]);
    let watch = Instance::new(FLOW, "watch", &[0]);
    run_in_block(&mut store, &watch, "run_w0", true, 202);
    store
        .finish_poll_attempt(
            "run_w0",
            &attempt_end("succeeded", false),
            &PollNext::Park {
                interval_ms: 60_000,
            },
            &clock(3_000),
            &mut never,
        )
        .unwrap();
    assert_eq!(row(&store, &watch).parked_on, Some(ParkedOn::NextAttempt));
    drop(store);

    let mut store = open(&temp);
    let ended = recover_block(&mut store, 10_000);
    assert!(ended.iter().all(|row| row.lane == Lane::Settled));
    let ran = |failed| Some(Settlement::Ran { failed });
    let interrupted = Some(Settlement::Skipped(SkipReason::FlowInterrupted));
    let rows: [(&str, &[u16]); 12] = [
        ("each", &[]),
        ("each", &[0]),
        ("each", &[1]),
        ("each", &[2]),
        ("asks", &[]),
        ("asks", &[0]),
        ("later", &[]),
        ("later", &[0]),
        ("watch", &[]),
        ("watch", &[0]),
        ("watch", &[1]),
        ("report", &[]),
    ];
    assert_eq!(
        settled_rows(&store, &rows),
        [
            ran(true),
            ran(true),
            interrupted,
            interrupted,
            ran(false),
            interrupted,
            ran(false),
            interrupted,
            ran(true),
            ran(true),
            interrupted,
            interrupted,
        ]
    );
    assert_eq!(state(&store, "run_e0"), "interrupted_unknown");
    assert_eq!(state(&store, "run_w0"), "cancelled");
    let composed_rows: Vec<Option<Settlement>> = rows
        .iter()
        .map(|(step, items)| {
            ended
                .iter()
                .find(|row| row.instance == Instance::new(FLOW, step, items))
                .and_then(|row| row.settlement)
        })
        .collect();
    assert_eq!(composed_rows, settled_rows(&store, &rows));
    // The row as a whole began when the recovery settled it, unless an item began it earlier.
    let began = |step: &str| row(&store, &Instance::new(FLOW, step, &[])).began_at;
    assert_eq!(began("each"), Some(NOW_MS));
    assert_eq!(began("later"), Some(NOW_MS + 10_000));
}

/// Recovery settles a scope's item once what it holds settled. In the fan-out scope `sites`, the
/// item whose service and inner fan-out's item were running ran and failed, with the inner
/// fan-out's row as a whole, and so did the scope's row as a whole; an item that holds no row is
/// skipped with `flow_interrupted`; an item whose service never reported ready ran and failed, its
/// service's row only pending, its run still queued at the restart, which cancels it, or ended
/// `succeeded` before reporting ready, though no row it holds failed; and one whose service
/// reported ready and then succeeded ran and didn't fail. In the fan-out scope `pages`, with no
/// services, the item whose inner fan-out's list was read but none of whose items began ran, as
/// that fan-out did, and didn't fail; the item whose inner step was parked on its poll's next
/// attempt ran and failed, its poll's run `cancelled`; and the item whose inner step waited for the
/// person ran and didn't fail. A scope without `for_each` whose inner step was parked on the person
/// ran and didn't fail, as no row it holds failed; one with no services whose inner fan-out's list
/// was read ran, as that fan-out did; and one whose inner step was reached and never left `pending`
/// ran and didn't fail, its inner step skipped.
#[test]
fn recovery_settles_a_scopes_item_once_what_it_holds_settled() {
    let (temp, mut store) = running_flow("recover-scopes");
    begin_pending(
        &mut store,
        &[
            ("sites", &[]),
            ("sites", &[0]),
            ("sites", &[1]),
            ("sites", &[2]),
            ("sites", &[3]),
            ("sites", &[4]),
            ("sites", &[5]),
            ("server", &[0]),
            ("server", &[2]),
            ("server", &[3]),
            ("server", &[4]),
            ("server", &[5]),
            ("pages", &[]),
            ("pages", &[0]),
            ("pages", &[1]),
            ("pages", &[2]),
            ("scan", &[0]),
            ("scan", &[0, 0]),
            ("scan", &[0, 1]),
            ("ping", &[1]),
            ("review", &[]),
            ("notes", &[]),
            ("idle", &[]),
            ("stay", &[]),
            ("bare", &[]),
            ("inner", &[]),
            ("inner", &[0]),
            ("inner", &[1]),
        ],
    );
    run_in_block(
        &mut store,
        &Instance::new(FLOW, "server", &[0]),
        "run_s0",
        false,
        301,
    );
    begin_pending(
        &mut store,
        &[("check", &[0]), ("check", &[0, 0]), ("check", &[0, 1])],
    );
    run_in_block(
        &mut store,
        &Instance::new(FLOW, "check", &[0, 0]),
        "run_c00",
        false,
        302,
    );
    let mut queued = claim_of(&Instance::new(FLOW, "server", &[3]), "run_s3");
    queued.enclosing = enclosing_in_block(&queued.instance);
    store
        .claim_step(&queued, |_| RequestDecision::Queued, &mut never)
        .unwrap();
    for (item, run_id, process_id, ready) in [(4, "run_s4", 303, false), (5, "run_s5", 304, true)] {
        run_in_block(
            &mut store,
            &Instance::new(FLOW, "server", &[item]),
            run_id,
            false,
            process_id,
        );
        if ready {
            assert!(
                noting(&mut store, &[FLOW], |store| store.record_ready(
                    run_id,
                    NOW_MS + 2_000,
                    r#"{"port":8000}"#,
                    &mut never
                ))
                .unwrap()
            );
        }
        store
            .finish_step(
                run_id,
                &succeeded(NOW_MS + 3_000),
                None,
                StepNext::Settle { failed: false },
                &clock(3_000),
                &mut never,
            )
            .unwrap();
    }
    let ping = Instance::new(FLOW, "ping", &[1]);
    run_in_block(&mut store, &ping, "run_p1", true, 305);
    store
        .finish_poll_attempt(
            "run_p1",
            &attempt_end("succeeded", false),
            &PollNext::Park {
                interval_ms: 60_000,
            },
            &clock(3_000),
            &mut never,
        )
        .unwrap();
    assert_eq!(row(&store, &ping).parked_on, Some(ParkedOn::NextAttempt));
    park_on_person(&mut store, "ping", &[2]);
    park_on_person(&mut store, "approve", &[]);
    drop(store);

    let mut store = open(&temp);
    let ended = recover_block(&mut store, 10_000);
    assert!(ended.iter().all(|row| row.lane == Lane::Settled));
    let ran = |failed| Some(Settlement::Ran { failed });
    let interrupted = Some(Settlement::Skipped(SkipReason::FlowInterrupted));
    let expected: [(Named, Option<Settlement>); 33] = [
        (("sites", &[]), ran(true)),
        (("sites", &[0]), ran(true)),
        (("server", &[0]), ran(true)),
        (("check", &[0]), ran(true)),
        (("check", &[0, 0]), ran(true)),
        (("check", &[0, 1]), interrupted),
        (("sites", &[1]), interrupted),
        (("sites", &[2]), ran(true)),
        (("server", &[2]), interrupted),
        (("sites", &[3]), ran(true)),
        (("server", &[3]), interrupted),
        (("sites", &[4]), ran(true)),
        (("server", &[4]), ran(false)),
        (("sites", &[5]), ran(false)),
        (("server", &[5]), ran(false)),
        (("pages", &[]), ran(true)),
        (("pages", &[0]), ran(false)),
        (("scan", &[0]), ran(false)),
        (("scan", &[0, 0]), interrupted),
        (("scan", &[0, 1]), interrupted),
        (("pages", &[1]), ran(true)),
        (("ping", &[1]), ran(true)),
        (("pages", &[2]), ran(false)),
        (("ping", &[2]), interrupted),
        (("review", &[]), ran(false)),
        (("approve", &[]), interrupted),
        (("notes", &[]), interrupted),
        (("idle", &[]), ran(false)),
        (("stay", &[]), interrupted),
        (("bare", &[]), ran(false)),
        (("inner", &[]), ran(false)),
        (("inner", &[0]), interrupted),
        (("inner", &[1]), interrupted),
    ];
    let rows: Vec<Named> = expected.iter().map(|(row, _)| *row).collect();
    let settled: Vec<(Named, Option<Settlement>)> = rows
        .iter()
        .copied()
        .zip(settled_rows(&store, &rows))
        .collect();
    assert_eq!(settled, expected);
    assert_eq!(state(&store, "run_s0"), "interrupted_unknown");
    assert_eq!(state(&store, "run_c00"), "interrupted_unknown");
    assert_eq!(state(&store, "run_s3"), "cancelled");
    assert_eq!(state(&store, "run_p1"), "cancelled");
    assert_eq!(
        recover(&mut store, 20_000),
        Default::default(),
        "nothing is left"
    );
}

/// The deadline stop settles a row that holds others from what it holds, as recovery does, once
/// each has settled, and leaves it `pending` while one still runs. The fan-out `each`, whose item
/// 0 runs and item 1 succeeded, stays pending, its waiting item 2 skipped with `flow_deadline`;
/// the fan-out `later`, whose list was read and none of whose items began, ran. In the fan-out
/// scope `sites`, the item whose service and inner fan-out's item run stays pending with that
/// fan-out's row and the scope's row as a whole; an item that holds no row is skipped with
/// `flow_deadline`; an item whose service's row was only pending, or whose service ended without
/// reporting ready, ran and failed; and one whose service reported ready and succeeded ran. The
/// scope `review`, whose inner step was parked on the person, ran; `idle`, whose inner step was
/// reached and never left `pending`, ran, its inner step skipped with `flow_deadline`; and
/// `bare`, whose inner fan-out's list was read, ran with it.
#[test]
fn a_deadline_stop_settles_a_row_from_what_it_holds() {
    let (_temp, mut store) = running_flow("deadline-holding");
    begin_pending(
        &mut store,
        &[
            ("each", &[]),
            ("each", &[0]),
            ("each", &[1]),
            ("each", &[2]),
            ("later", &[]),
            ("later", &[0]),
            ("later", &[1]),
            ("sites", &[]),
            ("sites", &[0]),
            ("sites", &[1]),
            ("sites", &[2]),
            ("sites", &[4]),
            ("sites", &[5]),
            ("server", &[0]),
            ("server", &[2]),
            ("server", &[4]),
            ("server", &[5]),
            ("review", &[]),
            ("notes", &[]),
            ("idle", &[]),
            ("stay", &[]),
            ("bare", &[]),
            ("inner", &[]),
            ("inner", &[0]),
            ("inner", &[1]),
        ],
    );
    run_in_block(
        &mut store,
        &Instance::new(FLOW, "each", &[0]),
        "run_e0",
        false,
        401,
    );
    run_in_block(
        &mut store,
        &Instance::new(FLOW, "each", &[1]),
        "run_e1",
        false,
        402,
    );
    run_in_block(
        &mut store,
        &Instance::new(FLOW, "server", &[0]),
        "run_s0",
        false,
        403,
    );
    begin_pending(
        &mut store,
        &[("check", &[0]), ("check", &[0, 0]), ("check", &[0, 1])],
    );
    run_in_block(
        &mut store,
        &Instance::new(FLOW, "check", &[0, 0]),
        "run_c00",
        false,
        404,
    );
    for (run_id, process_id, instance, ready) in [
        ("run_s4", 405, Instance::new(FLOW, "server", &[4]), false),
        ("run_s5", 406, Instance::new(FLOW, "server", &[5]), true),
    ] {
        run_in_block(&mut store, &instance, run_id, false, process_id);
        if ready {
            assert!(
                store
                    .record_ready(run_id, NOW_MS + 2_000, r#"{"port":8000}"#, &mut never)
                    .unwrap()
            );
        }
    }
    for run_id in ["run_e1", "run_s4", "run_s5"] {
        store
            .finish_step(
                run_id,
                &succeeded(NOW_MS + 3_000),
                None,
                StepNext::Settle { failed: false },
                &clock(3_000),
                &mut never,
            )
            .unwrap();
    }
    park_on_person(&mut store, "approve", &[]);

    let mut enclosing = enclosing_in_block;
    let mut service = service_in_block;
    let outcome = store
        .stop_flow_at_deadline(
            FLOW,
            &clock(TIMEOUT_MS),
            &mut enclosing,
            &mut service,
            &mut never,
        )
        .unwrap();
    let DeadlineOutcome::Stopped { mut stopping } = outcome else {
        panic!("the deadline stop committed: {outcome:?}");
    };
    stopping.sort();
    assert_eq!(stopping, ["run_c00", "run_e0", "run_s0"]);
    let ran = |failed| Some(Settlement::Ran { failed });
    let deadline = Some(Settlement::Skipped(SkipReason::FlowDeadline));
    let expected: [(Named, Option<Settlement>); 28] = [
        (("each", &[]), None),
        (("each", &[0]), None),
        (("each", &[1]), ran(false)),
        (("each", &[2]), deadline),
        (("later", &[]), ran(false)),
        (("later", &[0]), deadline),
        (("later", &[1]), deadline),
        (("sites", &[]), None),
        (("sites", &[0]), None),
        (("server", &[0]), None),
        (("check", &[0]), None),
        (("check", &[0, 0]), None),
        (("check", &[0, 1]), deadline),
        (("sites", &[1]), deadline),
        (("sites", &[2]), ran(true)),
        (("server", &[2]), deadline),
        (("sites", &[4]), ran(true)),
        (("server", &[4]), ran(false)),
        (("sites", &[5]), ran(false)),
        (("server", &[5]), ran(false)),
        (("review", &[]), ran(false)),
        (("approve", &[]), deadline),
        (("notes", &[]), deadline),
        (("idle", &[]), ran(false)),
        (("stay", &[]), deadline),
        (("bare", &[]), ran(false)),
        (("inner", &[]), ran(false)),
        (("inner", &[0]), deadline),
    ];
    let rows: Vec<Named> = expected.iter().map(|(row, _)| *row).collect();
    let settled: Vec<(Named, Option<Settlement>)> = rows
        .iter()
        .copied()
        .zip(settled_rows(&store, &rows))
        .collect();
    assert_eq!(settled, expected);
    for pending in [
        ("each", &[][..]),
        ("sites", &[]),
        ("sites", &[0]),
        ("check", &[0]),
    ] {
        assert_eq!(
            row(&store, &Instance::new(FLOW, pending.0, pending.1)).lane,
            Lane::Pending,
            "{pending:?} waits for what it holds"
        );
    }
}

/// The step claim reads `active_runs` outside its own flow run; a waiting step can only be opened
/// or skipped while it is parked on the person.
#[test]
fn a_waiting_step_is_answered_only_while_parked() {
    let (_temp, mut store) = running_flow("wait-answer");
    let wait = instance("wait");
    begin(
        &mut store,
        "wait",
        &[],
        Begin::ParkedOnPerson { wait_ms: 60_000 },
    );
    assert_eq!(
        claim(&mut store, &wait, "run_x", &mut never).unwrap(),
        ClaimOutcome::NotClaimable,
        "a claim doesn't open a parked step"
    );
    request_run(&mut store, "run_outside", CHILD_COMMAND);
    store
        .open_waiting_step(
            &StepClaim {
                instance: wait.clone(),
                run: step_run("run_w"),
                retry: false,
                poll: false,
                enclosing: vec![],
            },
            |facts| {
                assert_eq!(facts.active_runs, ["run_outside"]);
                awaiting("cfm_w")
            },
            &mut never,
        )
        .unwrap();
    assert!(!store.skip_waiting_step(&wait, NOW_MS, &mut never).unwrap());
    store
        .decline_run("run_w", &error("confirmation_declined"), NOW_MS + 1_000)
        .unwrap();
    assert!(
        !store
            .skip_waiting_step(&wait, NOW_MS + 2_000, &mut never)
            .unwrap()
    );
}

/// A step run, a poll's first attempt included, never crosses its boundary by the plain dispatch
/// transaction: the queue lists it among the other runs in the order they were recorded, with its
/// parentage row, and a plain dispatch of it writes nothing, so it crosses only by
/// `step.dispatch`.
#[test]
fn the_plain_dispatch_path_takes_no_step_run() {
    let (_temp, mut store) = running_flow("plain-dispatch");
    request_run(&mut store, "run_plain", CHILD_COMMAND);
    begin(&mut store, "one", &[], Begin::Pending);
    claim(&mut store, &instance("one"), "run_one", &mut never).unwrap();
    begin(&mut store, "watch", &[], Begin::Pending);
    let mut poll = claim_of(&instance("watch"), "run_p");
    poll.poll = true;
    store
        .claim_step(&poll, |_| RequestDecision::Queued, &mut never)
        .unwrap();
    let queued: Vec<(String, Option<String>)> = store
        .queued_runs()
        .unwrap()
        .into_iter()
        .map(|run| (run.run_id, run.step_run.map(|row| row.instance.step)))
        .collect();
    assert_eq!(
        queued,
        [
            ("run_plain".to_owned(), None),
            ("run_one".to_owned(), Some("one".to_owned())),
            ("run_p".to_owned(), Some("watch".to_owned())),
        ]
    );
    for run_id in ["run_one", "run_p"] {
        let outcome = store
            .dispatch_run(
                run_id,
                NOW_MS + 1_000,
                |_| DispatchDecision::Dispatch(scope_dispatch(NOW_MS + 1_000)),
                &mut overcoil_store::runs::never,
            )
            .unwrap();
        assert_eq!(outcome, DispatchOutcome::NotQueued, "{run_id}");
        assert_eq!(state(&store, run_id), "queued", "{run_id}");
        assert!(store.dispatch_record(run_id).unwrap().is_none(), "{run_id}");
    }
    assert_eq!(store.poll_attempts("run_p").unwrap()[0].state, "queued");
    assert_eq!(
        dispatch_step(&mut store, "run_one"),
        DispatchOutcome::Dispatched
    );
}

/// A poll's run between its attempts, whose next attempt record is `queued`, takes its turn in
/// the queue by when that record was claimed: after the runs requested before it and at the same
/// instant, before those requested after it, and only once, while the run itself is `running`.
#[test]
fn a_polls_queued_attempt_takes_its_turn_by_its_claim() {
    let (_temp, mut store) = running_flow("poll-turn");
    let poll = instance("watch");
    poll_between(&mut store, &poll);
    request_run_at(&mut store, "run_before", CHILD_COMMAND, NOW_MS + 4_000);
    request_run_at(&mut store, "run_same", CHILD_COMMAND, NOW_MS + 5_000);
    assert!(matches!(
        store
            .claim_poll_attempt(&poll, NOW_MS + 5_000, &mut never)
            .unwrap(),
        ClaimOutcome::Claimed { attempt: 2, .. }
    ));
    request_run_at(&mut store, "run_after", CHILD_COMMAND, NOW_MS + 6_000);
    let queued: Vec<(String, Option<String>)> = store
        .queued_runs()
        .unwrap()
        .into_iter()
        .map(|run| (run.run_id, run.step_run.map(|row| row.instance.step)))
        .collect();
    assert_eq!(
        queued,
        [
            ("run_before".to_owned(), None),
            ("run_same".to_owned(), None),
            ("run_p".to_owned(), Some("watch".to_owned())),
            ("run_after".to_owned(), None),
        ]
    );
    assert_eq!(state(&store, "run_p"), "running");

    // Once the attempt passed its boundary, the poll's run is no longer in the queue.
    assert_eq!(
        dispatch_step(&mut store, "run_p"),
        DispatchOutcome::Dispatched
    );
    let queued: Vec<String> = store
        .queued_runs()
        .unwrap()
        .into_iter()
        .map(|run| run.run_id)
        .collect();
    assert_eq!(queued, ["run_before", "run_same", "run_after"]);
}

/// A cancel by run ID of a poll's run before its first boundary cancels its queued attempt
/// record in the same commit, and fails its instance.
#[test]
fn a_cancel_before_a_polls_first_boundary_cancels_its_attempt_record() {
    let (_temp, mut store) = running_flow("poll-cancel");
    let watch = instance("watch");
    begin(&mut store, "watch", &[], Begin::Pending);
    let mut poll = claim_of(&watch, "run_p");
    poll.poll = true;
    store
        .claim_step(&poll, |_| RequestDecision::Queued, &mut never)
        .unwrap();
    let outcome = store
        .cancel_run(
            "run_p",
            Some(PRINCIPAL),
            NOW_MS + 1_000,
            &mut overcoil_store::runs::never,
        )
        .unwrap();
    assert!(matches!(outcome, CancelOutcome::Cancelled(_)));
    let attempts = store.poll_attempts("run_p").unwrap();
    assert_eq!(
        (attempts[0].state.as_str(), attempts[0].ended_at),
        ("cancelled", Some(NOW_MS + 1_000))
    );
    assert!(store.queued_poll_attempts().unwrap().is_empty());
    assert_eq!(stopped_by(&store, "run_p").as_deref(), Some("cancellation"));
    assert_eq!(
        row(&store, &watch).settlement,
        Some(Settlement::Ran { failed: true })
    );
}

/// A sub-flow's boundary reads its parent as a step run's does: the runs of its command ahead of
/// it outside the parent's flow run, a fanned-out sibling left out, and the parent's run and row
/// for the caller gate. A stop of the parent the gate cancels it for is recorded on it and fails
/// its step. A flow with no parent has no caller facts, counts every run of its command ahead of
/// it, and has no stop of a parent to record.
#[test]
fn a_sub_flows_boundary_reads_its_parent() {
    let (_temp, mut store) = running_flow("sub-dispatch");
    request_run(&mut store, "run_outside", CHILD_COMMAND);
    let first = Instance::new(FLOW, "sub", &[0]);
    let second = Instance::new(FLOW, "sub", &[1]);
    begin(&mut store, "sub", &[0], Begin::Pending);
    begin(&mut store, "sub", &[1], Begin::Pending);
    claim(&mut store, &first, "run_sub0", &mut never).unwrap();
    claim(&mut store, &second, "run_sub1", &mut never).unwrap();
    let outcome = store
        .dispatch_flow(
            "run_sub1",
            &clock(500),
            |facts| {
                assert_eq!(facts.boundary.active_runs, ["run_outside"]);
                let caller = facts.caller.as_ref().unwrap();
                assert_eq!(caller.parent.instance, second);
                assert_eq!(caller.flow_run.run_id, FLOW);
                assert_eq!(
                    caller.flow.as_ref().map(|flow| flow.deadline.at),
                    Some(NOW_MS + TIMEOUT_MS)
                );
                support::flows::flow_dispatch(NOW_MS + 500)
            },
            &mut never,
        )
        .unwrap();
    assert_eq!(outcome, DispatchOutcome::Dispatched);

    let late = clock(TIMEOUT_MS);
    let outcome = store
        .dispatch_flow(
            "run_sub0",
            &late,
            |facts| {
                let flow = facts
                    .caller
                    .as_ref()
                    .and_then(|caller| caller.flow.as_ref())
                    .unwrap();
                assert!(late.is_due(&flow.deadline));
                FlowDispatchDecision::Cancel {
                    stopped_by: Some(StoppedBy::FlowDeadline),
                }
            },
            &mut never,
        )
        .unwrap();
    assert_eq!(outcome, DispatchOutcome::Cancelled);
    assert_eq!(state(&store, "run_sub0"), "cancelled");
    assert_eq!(
        stopped_by(&store, "run_sub0").as_deref(),
        Some("flow_deadline")
    );
    assert_eq!(
        row(&store, &first).settlement,
        Some(Settlement::Ran { failed: true })
    );
    assert!(store.flow_run("run_sub0").unwrap().is_none());

    request_run(&mut store, "run_flow2", FLOW_COMMAND);
    let refused = store.dispatch_flow(
        "run_flow2",
        &clock(1_000),
        |facts| {
            assert!(facts.caller.is_none());
            assert_eq!(facts.boundary.active_runs, [FLOW]);
            FlowDispatchDecision::Cancel {
                stopped_by: Some(StoppedBy::FlowStopped),
            }
        },
        &mut never,
    );
    assert!(matches!(refused, Err(StoreError::Invalid { .. })));
    assert_eq!(state(&store, "run_flow2"), "queued");
}

/// A hand-off is made only while its flow's run is running and not stopped: after a
/// cancellation of the flow, or its deadline stop, or when its decision finds any other stop in
/// the facts it reads, it writes nothing.
#[test]
fn a_hand_off_needs_its_flow_running_and_not_stopped() {
    let item = Instance::new(FLOW, "fix", &[0]);
    let (_temp, mut store) = running_flow("hand-off-cancelled");
    begin(&mut store, "fix", &[0], Begin::Pending);
    store
        .cancel_flow(FLOW, None, Some(PRINCIPAL), NOW_MS + 500, &mut never)
        .unwrap();
    assert_eq!(
        store
            .hand_off(
                &hand_off(FLOW, 0, "k", 1_000, (None, None)),
                |_| Some(RequestDecision::Queued),
                &mut never,
            )
            .unwrap(),
        HandOffOutcome::FlowStopped
    );
    assert_eq!(row(&store, &item).lane, Lane::Pending);
    assert!(store.flow_step_runs(FLOW).unwrap().is_empty());
    assert!(store.flow_offers(FLOW).unwrap().is_empty());

    let (_temp, mut store) = running_flow("hand-off-deadline");
    begin(&mut store, "fix", &[0], Begin::Pending);
    store
        .stop_flow_at_deadline(
            FLOW,
            &clock(TIMEOUT_MS),
            &mut no_scopes,
            &mut no_services,
            &mut never,
        )
        .unwrap();
    assert_eq!(
        store
            .hand_off(
                &hand_off(FLOW, 0, "k", TIMEOUT_MS, (None, None)),
                |_| Some(RequestDecision::Queued),
                &mut never,
            )
            .unwrap(),
        HandOffOutcome::FlowStopped
    );
    assert!(store.flow_step_runs(FLOW).unwrap().is_empty());

    // A stop only the chain shows, such as a disable or a lockdown, is the decision's to find.
    let (_temp, mut store) = running_flow("hand-off-chain-stop");
    begin(&mut store, "fix", &[0], Begin::Pending);
    assert_eq!(
        store
            .hand_off(
                &hand_off(FLOW, 0, "k", 1_000, (None, None)),
                |_| None,
                &mut never,
            )
            .unwrap(),
        HandOffOutcome::FlowStopped
    );
    assert_eq!(row(&store, &item).lane, Lane::Pending);
    assert!(store.flow_step_runs(FLOW).unwrap().is_empty());
    assert!(store.run("run_run_flow_0").unwrap().is_none());
}

/// A detached step with `person: offer` offers in place of the run whatever its caps, its offer
/// holding the key, and never asks its decision; a key held is still deduplicated first.
#[test]
fn a_detached_step_that_offers_offers_each_key_once() {
    let (_temp, mut store) = running_flow("hand-off-person-offer");
    for item in 0..2 {
        begin(&mut store, "fix", &[item], Begin::Pending);
    }
    let offers = |store: &mut overcoil_store::open::Store, item| {
        let mut offering = hand_off(FLOW, item, "k", i64::from(item), (None, None));
        offering.person_offer = true;
        store
            .hand_off(
                &offering,
                |_| panic!("an offering hand-off requests no run"),
                &mut never,
            )
            .unwrap()
    };
    assert_eq!(
        offers(&mut store, 0),
        HandOffOutcome::Offered(OfferReason::PersonOffer)
    );
    assert_eq!(
        row(&store, &Instance::new(FLOW, "fix", &[0])).settlement,
        Some(Settlement::Offered(OfferReason::PersonOffer))
    );
    let made = store.flow_offers(FLOW).unwrap();
    assert_eq!(made.len(), 1);
    assert_eq!(made[0].dedupe_key.as_deref(), Some("k"));
    assert_eq!(
        offers(&mut store, 1),
        HandOffOutcome::Deduplicated(KeyHolder::Offer("off_run_flow_0".to_owned()))
    );
    assert!(store.flow_step_runs(FLOW).unwrap().is_empty());
}

/// The flows the expire transaction reads are those of every step run with a pending
/// confirmation: one waiting for the person, and one the person confirmed that waits in
/// `queued`, after its flow ended too; the flows the attention item counts are only the first.
#[test]
fn a_confirmed_detached_run_keeps_its_flow_read_for_the_expire_transaction() {
    let (_temp, mut store) = running_flow("pending-confirmations");
    assert!(store.flows_with_pending_confirmation().unwrap().is_empty());
    begin(&mut store, "fix", &[0], Begin::Pending);
    store
        .hand_off(
            &hand_off(FLOW, 0, "k", 0, (None, None)),
            |_| Some(awaiting("cfm_d")),
            &mut never,
        )
        .unwrap();
    assert_eq!(state(&store, "run_run_flow_0"), "awaiting_confirmation");
    assert_eq!(store.flows_awaiting_confirmation().unwrap(), [FLOW]);
    assert_eq!(store.flows_with_pending_confirmation().unwrap(), [FLOW]);
    store
        .confirm_run(
            "run_run_flow_0",
            NOW_MS + 1_000,
            &mut overcoil_store::runs::never,
        )
        .unwrap();
    store
        .cancel_flow(FLOW, None, Some(PRINCIPAL), NOW_MS + 2_000, &mut never)
        .unwrap();
    assert_eq!(state(&store, "run_run_flow_0"), "queued");
    assert!(store.flows_awaiting_confirmation().unwrap().is_empty());
    assert_eq!(store.flows_with_pending_confirmation().unwrap(), [FLOW]);
}

/// A scope's row and a `for_each` step's row as a whole stay `pending` while their items and
/// inner steps go on, and take `began_at` from the commit that first moves one of them out of
/// `pending`: a claim, a begin that parks one, a settlement or a skipped clean-up step. A later
/// commit keeps it, a begin that leaves every instance pending gives none, and a row named that
/// doesn't exist is refused with nothing written.
#[test]
fn an_enclosing_row_begins_with_its_first_item() {
    let (_temp, mut store) = running_flow("enclosing");
    let each = instance("each");
    let item = |index: u16| Instance::new(FLOW, "each", &[index]);
    let pending = |items: &[u16]| NewInstance {
        step: "each".to_owned(),
        items: items.to_vec(),
        begin: Begin::Pending,
    };
    assert!(
        store
            .begin_step(
                FLOW,
                &[pending(&[]), pending(&[0]), pending(&[1])],
                std::slice::from_ref(&each),
                &clock(0),
                &mut never,
            )
            .unwrap()
    );
    assert_eq!(row(&store, &each).began_at, None);
    for (index, offset) in [(0, 100), (1, 200)] {
        let mut claim = claim_of(&item(index), &format!("run_e{index}"));
        claim.run.requested_at = NOW_MS + offset;
        claim.enclosing = vec![each.clone()];
        store
            .claim_step(&claim, |_| RequestDecision::Queued, &mut never)
            .unwrap();
        let whole = row(&store, &each);
        assert_eq!(
            (whole.lane, whole.began_at),
            (Lane::Pending, Some(NOW_MS + 100))
        );
    }

    let group = Instance::new(FLOW, "group", &[0]);
    begin(&mut store, "group", &[0], Begin::Pending);
    store
        .begin_step(
            FLOW,
            &[NewInstance {
                step: "approve".to_owned(),
                items: vec![0],
                begin: Begin::ParkedOnPerson { wait_ms: 1_000 },
            }],
            std::slice::from_ref(&group),
            &clock(300),
            &mut never,
        )
        .unwrap();
    let scope = row(&store, &group);
    assert_eq!(
        (scope.lane, scope.began_at),
        (Lane::Pending, Some(NOW_MS + 300))
    );

    begin(&mut store, "tidy", &[], Begin::Pending);
    begin(&mut store, "sweep", &[], Begin::Pending);
    store
        .settle_steps(
            FLOW,
            &[(
                instance("sweep"),
                Settlement::Skipped(SkipReason::FlowStopped),
            )],
            &[instance("tidy")],
            &[],
            NOW_MS + 400,
            &mut never,
        )
        .unwrap();
    assert_eq!(row(&store, &instance("tidy")).began_at, Some(NOW_MS + 400));
    store
        .settle_steps(
            FLOW,
            &[(instance("tidy"), Settlement::Ran { failed: false })],
            &[],
            &[],
            NOW_MS + 500,
            &mut never,
        )
        .unwrap();
    let tidy = row(&store, &instance("tidy"));
    assert_eq!(
        (tidy.began_at, tidy.settled_at),
        (Some(NOW_MS + 400), Some(NOW_MS + 500))
    );

    begin(&mut store, "wrap", &[], Begin::Pending);
    assert!(matches!(
        store
            .skip_cleanup(
                FLOW,
                Some(PRINCIPAL),
                &[instance("close")],
                &[instance("wrap")],
                NOW_MS + 600,
                &mut never
            )
            .unwrap(),
        CleanupSkipOutcome::Skipped { skipped, .. } if skipped == [instance("close")]
    ));
    assert_eq!(row(&store, &instance("wrap")).began_at, Some(NOW_MS + 600));

    let late = NewInstance {
        step: "late".to_owned(),
        items: vec![],
        begin: Begin::Settled(Settlement::Skipped(SkipReason::Condition)),
    };
    assert!(matches!(
        store.begin_step(
            FLOW,
            &[late],
            &[instance("nowhere")],
            &clock(700),
            &mut never
        ),
        Err(StoreError::Invalid { .. })
    ));
    assert!(store.flow_instance(&instance("late")).unwrap().is_none());
}

/// A poll's run between its attempts ends with its flow, its instance pending again: at
/// recovery, its next attempt only `queued` and another step past its boundary, it ends
/// `cancelled` with `stopped_by` `restart`, so no later run of its command finds it ahead; at the
/// deadline it ends `timed_out` with `flow_deadline`; and under `step.settle` it ends `cancelled`
/// with `flow_stopped`, whatever settlement it was given. Each time its instance fails.
#[test]
fn a_pending_poll_between_its_attempts_ends_with_its_flow() {
    let poll = instance("watch");
    let (temp, mut store) = running_flow("poll-pending-recovery");
    poll_between(&mut store, &poll);
    assert!(matches!(
        store
            .claim_poll_attempt(&poll, NOW_MS + 4_000, &mut never)
            .unwrap(),
        ClaimOutcome::Claimed { .. }
    ));
    begin(&mut store, "build", &[], Begin::Pending);
    running_step(&mut store, &instance("build"), "run_b");
    drop(store);
    let mut store = open(&temp);
    let recovered = recover(&mut store, 10_000);
    assert_eq!(recovered.flows_ended, 1);
    assert_eq!(state(&store, FLOW), "interrupted_unknown");
    assert_eq!(state(&store, "run_p"), "cancelled");
    assert_eq!(stopped_by(&store, "run_p").as_deref(), Some("restart"));
    let attempts: Vec<String> = store
        .poll_attempts("run_p")
        .unwrap()
        .into_iter()
        .map(|attempt| attempt.state)
        .collect();
    assert_eq!(attempts, ["succeeded", "cancelled"]);
    assert_eq!(
        row(&store, &poll).settlement,
        Some(Settlement::Ran { failed: true })
    );
    assert_eq!(
        recover(&mut store, 20_000),
        Default::default(),
        "nothing is left running"
    );
    request_run(&mut store, "run_next", CHILD_COMMAND);
    store
        .dispatch_run(
            "run_next",
            NOW_MS + 21_000,
            |facts| {
                assert!(facts.active_runs.is_empty());
                DispatchDecision::Wait
            },
            &mut overcoil_store::runs::never,
        )
        .unwrap();

    let (_temp, mut store) = running_flow("poll-pending-deadline");
    poll_between(&mut store, &poll);
    assert_eq!(
        store
            .stop_flow_at_deadline(
                FLOW,
                &clock(TIMEOUT_MS),
                &mut no_scopes,
                &mut no_services,
                &mut never,
            )
            .unwrap(),
        DeadlineOutcome::Stopped { stopping: vec![] }
    );
    assert_eq!(state(&store, "run_p"), "timed_out");
    assert_eq!(
        stopped_by(&store, "run_p").as_deref(),
        Some("flow_deadline")
    );
    assert_eq!(
        row(&store, &poll).settlement,
        Some(Settlement::Ran { failed: true })
    );

    let (_temp, mut store) = running_flow("poll-pending-settle");
    poll_between(&mut store, &poll);
    store.take_run_changes();
    assert_eq!(
        store
            .settle_steps(
                FLOW,
                &[(poll.clone(), Settlement::Skipped(SkipReason::FlowStopped))],
                &[],
                &[],
                NOW_MS + 5_000,
                &mut never,
            )
            .unwrap(),
        1
    );
    assert_eq!(state(&store, "run_p"), "cancelled");
    assert_eq!(stopped_by(&store, "run_p").as_deref(), Some("flow_stopped"));
    assert_eq!(
        row(&store, &poll).settlement,
        Some(Settlement::Ran { failed: true })
    );
    let changes = store.take_run_changes();
    assert_eq!(steps_noted(&changes), [FLOW]);
    assert!(changes.iter().any(|change| matches!(
        change,
        RunChange::State { run_id, state, .. } if run_id == "run_p" && state == "cancelled"
    )));
}

/// A retry pending again between its attempts, with no delay or once its park on `next_attempt`
/// ended, fails when its flow stops, reaches its deadline or ends at recovery, as a parked retry
/// does, whatever settlement `step.settle` was given; an instance pending with no run past its
/// boundary, one a restart reopened included, is skipped with the stop's reason.
#[test]
fn a_retry_pending_again_fails_with_its_flow() {
    let retry = instance("build");
    let parked = instance("lint");
    let fresh = instance("report");
    let failed = Some(Settlement::Ran { failed: true });

    let (_temp, mut store) = running_flow("retry-pending-settle");
    retry_after_failure(&mut store, &retry, "run_b", 0);
    assert_eq!(row(&store, &retry).lane, Lane::Pending);
    retry_after_failure(&mut store, &parked, "run_l", 60_000);
    assert_eq!(row(&store, &parked).parked_on, Some(ParkedOn::NextAttempt));
    begin(&mut store, "report", &[], Begin::Pending);
    let stopped = Settlement::Skipped(SkipReason::FlowStopped);
    assert_eq!(
        store
            .settle_steps(
                FLOW,
                &[
                    (retry.clone(), stopped),
                    (parked.clone(), stopped),
                    (fresh.clone(), stopped),
                ],
                &[],
                &[],
                NOW_MS + 5_000,
                &mut never,
            )
            .unwrap(),
        3
    );
    assert_eq!(row(&store, &retry).settlement, failed);
    assert_eq!(row(&store, &parked).settlement, failed);
    assert_eq!(row(&store, &fresh).settlement, Some(stopped));

    let (_temp, mut store) = running_flow("retry-pending-deadline");
    retry_after_failure(&mut store, &retry, "run_b", 1_000);
    assert_eq!(
        store.end_parks(FLOW, &clock(4_000), &mut never).unwrap(),
        [(retry.clone(), ParkedOn::NextAttempt)]
    );
    assert_eq!(row(&store, &retry).lane, Lane::Pending);
    begin(&mut store, "report", &[], Begin::Pending);
    assert_eq!(
        store
            .stop_flow_at_deadline(
                FLOW,
                &clock(TIMEOUT_MS),
                &mut no_scopes,
                &mut no_services,
                &mut never,
            )
            .unwrap(),
        DeadlineOutcome::Stopped { stopping: vec![] }
    );
    assert_eq!(row(&store, &retry).settlement, failed);
    assert_eq!(
        row(&store, &fresh).settlement,
        Some(Settlement::Skipped(SkipReason::FlowDeadline))
    );

    let (temp, mut store) = running_flow("retry-pending-recovery");
    retry_after_failure(&mut store, &retry, "run_b", 0);
    let mut next = claim_of(&retry, "run_b2");
    next.retry = true;
    store
        .claim_step(&next, |_| RequestDecision::Queued, &mut never)
        .unwrap();
    begin(&mut store, "report", &[], Begin::Pending);
    claim(&mut store, &fresh, "run_r", &mut never).unwrap();
    begin(&mut store, "other", &[], Begin::Pending);
    running_step(&mut store, &instance("other"), "run_o");
    drop(store);
    let mut store = open(&temp);
    assert_eq!(recover(&mut store, 10_000).flows_ended, 1);
    assert_eq!(state(&store, "run_b2"), "cancelled");
    assert_eq!(state(&store, "run_r"), "cancelled");
    assert_eq!(row(&store, &retry).settlement, failed);
    assert_eq!(
        row(&store, &fresh).settlement,
        Some(Settlement::Skipped(SkipReason::FlowInterrupted))
    );
}

/// An instance whose next attempt can't bind a sensitive input a restart lost ends its poll's run
/// between its attempts `cancelled` with `stopped_by` `restart`, and fails, in one commit.
#[test]
fn a_lost_input_ends_a_poll_between_its_attempts() {
    let (_temp, mut store) = running_flow("poll-lost");
    let poll = instance("watch");
    poll_between(&mut store, &poll);
    store.take_run_changes();
    assert!(
        store
            .end_lost_step(&poll, NOW_MS + 5_000, &mut never)
            .unwrap()
    );
    assert_eq!(state(&store, "run_p"), "cancelled");
    assert_eq!(stopped_by(&store, "run_p").as_deref(), Some("restart"));
    assert_eq!(
        store.run("run_p").unwrap().unwrap().ended_at,
        Some(NOW_MS + 5_000)
    );
    assert_eq!(store.poll_attempts("run_p").unwrap().len(), 1);
    assert_eq!(
        row(&store, &poll).settlement,
        Some(Settlement::Ran { failed: true })
    );
    let changes = store.take_run_changes();
    assert_eq!(steps_noted(&changes), [FLOW]);
    assert!(changes.iter().any(|change| matches!(
        change,
        RunChange::State { run_id, state, .. } if run_id == "run_p" && state == "cancelled"
    )));
    assert_eq!(
        store
            .claim_poll_attempt(&poll, NOW_MS + 6_000, &mut never)
            .unwrap(),
        ClaimOutcome::NotClaimable
    );
}

/// A flow's boundary keeps the sources it captured in its own commit: a revision the store never
/// held is kept with its bytes, and one it holds keeps them; and a step run's boundary reads the
/// chain head the flow's dispatch record names, as `Store::dispatch_head` does.
#[test]
fn a_flows_boundary_keeps_the_sources_it_captured() {
    use overcoil_store::catalogue::{NewRevision, RevisionOrigin};
    use overcoil_store::flows::{Capture, FlowDispatch};

    let (_temp, mut store) = prepared("flow-sources");
    request_run(&mut store, FLOW, FLOW_COMMAND);
    let flow_revision = "1".repeat(64);
    assert_eq!(
        store.revision_source(FLOW_COMMAND, &flow_revision).unwrap(),
        None
    );
    let source = |command_id: &str, revision: &str, bytes: &[u8]| NewRevision {
        command_id: command_id.to_owned(),
        full_file_revision: revision.to_owned(),
        origin: RevisionOrigin::External,
        written_by: None,
        first_observed_at: NOW_MS,
        source: bytes.to_vec(),
    };
    let outcome = store
        .dispatch_flow(
            FLOW,
            &clock(0),
            |_| {
                FlowDispatchDecision::Dispatch(FlowDispatch {
                    dispatch: scope_dispatch(NOW_MS),
                    captures: vec![Capture {
                        command_id: CHILD_COMMAND.to_owned(),
                        full_file_revision: support::flows::CHILD_REVISION.to_owned(),
                    }],
                    sources: vec![
                        source(FLOW_COMMAND, &flow_revision, b"flow"),
                        source(CHILD_COMMAND, support::flows::CHILD_REVISION, b"other"),
                    ],
                    timeout_ms: TIMEOUT_MS,
                })
            },
            &mut never,
        )
        .unwrap();
    assert_eq!(outcome, DispatchOutcome::Dispatched);
    assert_eq!(
        store.revision_source(FLOW_COMMAND, &flow_revision).unwrap(),
        Some(Some(b"flow".to_vec()))
    );
    assert_eq!(
        store
            .revision_source(CHILD_COMMAND, support::flows::CHILD_REVISION)
            .unwrap(),
        Some(Some(b"child".to_vec())),
        "a revision the store holds keeps the bytes it has"
    );
    let head = store.dispatch_head(FLOW).unwrap().unwrap();
    assert_eq!(head.1, store.records().unwrap().last().unwrap().seq);
    assert_eq!(store.dispatch_head("run_unknown").unwrap(), None);

    begin(&mut store, "fetch", &[], Begin::Pending);
    claim(&mut store, &instance("fetch"), "run_fetch", &mut never).unwrap();
    let outcome = store
        .dispatch_step(
            "run_fetch",
            NOW_MS,
            |facts| {
                assert_eq!(facts.caller.flow_chain_head, Some(head));
                StepDispatchDecision::Wait
            },
            &mut never,
        )
        .unwrap();
    assert_eq!(outcome, DispatchOutcome::Waiting);
}

/// `flow.lockdown` writes only for a flow's run that is still `running` in a store that observed
/// a lockdown: a verified store, a run that is no flow's and a flow that ended record nothing,
/// and the column is written once.
#[test]
fn a_lockdown_is_recorded_once_on_a_running_flow_in_lockdown() {
    let (temp, mut store) = running_flow("lockdown-recorded");
    assert_eq!(
        store
            .record_flow_lockdown(FLOW, NOW_MS + 1_000, &mut never)
            .unwrap(),
        LockdownOutcome::NotInLockdown
    );
    temp.memory.remove(KeyItem::Key);
    assert!(store.verify().unwrap().lockdown().is_some());
    request_run(&mut store, "run_plain", CHILD_COMMAND);
    assert_eq!(
        store
            .record_flow_lockdown("run_plain", NOW_MS + 1_000, &mut never)
            .unwrap(),
        LockdownOutcome::NotRunning
    );
    assert_eq!(
        store
            .record_flow_lockdown(FLOW, NOW_MS + 2_000, &mut never)
            .unwrap(),
        LockdownOutcome::Recorded
    );
    assert_eq!(
        store
            .record_flow_lockdown(FLOW, NOW_MS + 3_000, &mut never)
            .unwrap(),
        LockdownOutcome::AlreadyRecorded
    );
    let flow = store.flow_run(FLOW).unwrap().unwrap();
    assert_eq!(flow.lockdown_stopped_at, Some(NOW_MS + 2_000));
    assert_eq!(flow.deadline_stopped_at, None);

    let (temp, mut store) = running_flow("lockdown-after-the-end");
    let end = FlowEnd {
        state: "cancelled".to_owned(),
        composed: composed("cancelled"),
        parent: StepNext::Settle { failed: true },
    };
    assert!(matches!(
        store
            .settle_flow(FLOW, &end, &clock(500), &mut never)
            .unwrap(),
        FlowSettleOutcome::Ended { .. }
    ));
    temp.memory.remove(KeyItem::Key);
    assert!(store.verify().unwrap().lockdown().is_some());
    assert_eq!(
        store
            .record_flow_lockdown(FLOW, NOW_MS + 1_000, &mut never)
            .unwrap(),
        LockdownOutcome::NotRunning
    );
    assert_eq!(
        store.flow_run(FLOW).unwrap().unwrap().lockdown_stopped_at,
        None
    );
}

/// A poll's attempt record keeps its start on the flow's clock beside its wall-clock start, which
/// the poll's `max_seconds` is measured on; a step run that isn't a poll has no attempt record
/// for it, and its run is started as before.
#[test]
fn a_poll_attempt_keeps_its_start_on_the_flows_clock() {
    let (_temp, mut store) = running_flow("poll-start");
    let poll = instance("watch");
    begin(&mut store, "watch", &[], Begin::Pending);
    let mut first = claim_of(&poll, "run_p");
    first.poll = true;
    store
        .claim_step(&first, |_| RequestDecision::Queued, &mut never)
        .unwrap();
    assert_eq!(
        dispatch_step(&mut store, "run_p"),
        DispatchOutcome::Dispatched
    );
    let started = |store: &mut overcoil_store::open::Store, run_id: &str, pid: i64| {
        store
            .run_started(
                run_id,
                &overcoil_store::runs::Started {
                    started_at: NOW_MS + 1_500,
                    process_id: pid,
                    process_started_at: NOW_MS + 1_400,
                    bash_version: None,
                    state_started_empty: None,
                    accepted_exit_codes: &[0],
                    flow_clock: Some((BOOT, 61_500)),
                },
                &mut overcoil_store::runs::never,
            )
            .unwrap()
    };
    assert!(started(&mut store, "run_p", 101));
    let [attempt] = store.poll_attempts("run_p").unwrap().try_into().unwrap();
    assert_eq!(
        (
            attempt.started_at,
            attempt.started_boot.as_deref(),
            attempt.started_continuous_ms
        ),
        (Some(NOW_MS + 1_500), Some(BOOT), Some(61_500))
    );

    let other = instance("other");
    begin(&mut store, "other", &[], Begin::Pending);
    claim(&mut store, &other, "run_o", &mut never).unwrap();
    assert_eq!(
        dispatch_step(&mut store, "run_o"),
        DispatchOutcome::Dispatched
    );
    assert!(started(&mut store, "run_o", 102));
    assert!(store.poll_attempts("run_o").unwrap().is_empty());
    assert_eq!(state(&store, "run_o"), "running");
}

/// A sub-flow's step run is recorded as a flow's own run from its claim, and its end writes the
/// outputs its flow result reports on its parentage row, as a step run's finish writes its
/// accepted outputs, so its parent's later steps read them; outputs that are null write none.
#[test]
fn a_sub_flows_end_reports_its_outputs_to_its_parent() {
    let (_temp, mut store) = running_flow("sub-outputs");
    for (sub, outputs) in [
        ("reports", serde_json::json!({"count": 2})),
        ("lacks", serde_json::Value::Null),
    ] {
        let step = instance(sub);
        begin(&mut store, sub, &[], Begin::Pending);
        let run_id = format!("run_{sub}");
        let mut claimed = claim_of(&step, &run_id);
        claimed.run.flow = true;
        assert!(matches!(
            store
                .claim_step(&claimed, |_| RequestDecision::Queued, &mut never)
                .unwrap(),
            ClaimOutcome::Claimed { .. }
        ));
        assert!(store.run(&run_id).unwrap().unwrap().flow);
        dispatch_sub(&mut store, &run_id);
        let end = FlowEnd {
            state: "succeeded".to_owned(),
            composed: ComposedFlow {
                result_json: serde_json::json!({
                    "overcoil_flow_result": 1,
                    "state": "succeeded",
                    "outputs": outputs,
                })
                .to_string(),
                ..composed("succeeded")
            },
            parent: StepNext::Settle { failed: false },
        };
        assert!(matches!(
            store
                .settle_flow(&run_id, &end, &clock(4_000), &mut never)
                .unwrap(),
            FlowSettleOutcome::Ended { .. }
        ));
        let parentage = store
            .flow_step_runs(FLOW)
            .unwrap()
            .into_iter()
            .find(|row| row.run_id == run_id)
            .unwrap();
        assert_eq!(
            parentage
                .outputs_json
                .map(|json| serde_json::from_str::<serde_json::Value>(&json).unwrap()),
            outputs.is_object().then_some(outputs),
            "{sub}"
        );
    }
}
