//! The crash points of the flow transactions in `spec/storage/crash-points.json`, walked through
//! a real store: each transaction stops at each of its points as a killed process would stop,
//! the store is opened again, and the test checks what the registry says it finds, what the
//! recover transaction then settles, and what holds afterwards, such as the next evaluation
//! making the same move once.

use crate::support;

use overcoil_fixtures::spec_json;
use overcoil_store::flows::{
    Begin, ClaimOutcome, DeadlineOutcome, FlowCancelOutcome, FlowEnd, FlowPoint, FlowSettleOutcome,
    HandOff, HandOffOutcome, Instance, KeptArtifact, KeyHolder, Lane, LeaseOutcome, LeaseRange,
    LockdownOutcome, NewInstance, NewOffer, OfferReason, OfferState, ParkedOn, Settlement,
    SkipReason, StepDispatchDecision, StepNext, TakeOutcome, never,
};
use overcoil_store::invocation::ConfirmationPolicy;
use overcoil_store::keys::KeyItem;
use overcoil_store::open::Store;
use overcoil_store::runs::{
    AdmittedArtifact, DispatchOutcome, NewConfirmation, NewRun, Request, RequestDecision,
    RequestOutcome,
};
use support::flows::{
    CHILD_COMMAND, FLOW, PRINCIPAL, ROOT, TIMEOUT_MS, begin, claim, claim_of, clock, composed,
    dispatch_step, instance, no_scopes, no_services, open, recover, row, running_flow,
    running_step, state, stopped_at, stopped_by, succeeded,
};
use support::{NOW_MS, TempSupport};

/// The lifetime the helpers' offers are made with: 24 hours, a step's default.
const OFFER_LIFETIME_MS: i64 = 86_400_000;

#[cfg(test)]
mod helpers {
    use super::*;

    /// The points of the transaction `name`, in the registry's order.
    pub fn points(name: &str) -> Vec<FlowPoint> {
        let prefix = format!("{name}.");
        FlowPoint::ALL
            .into_iter()
            .filter(|point| point.as_str().starts_with(&prefix))
            .collect()
    }

    pub const fn committed(point: FlowPoint) -> bool {
        matches!(
            point,
            FlowPoint::FlowDispatchAfterCommit
                | FlowPoint::StepBeginAfterCommit
                | FlowPoint::LeaseTakeAfterCommit
                | FlowPoint::StepClaimAfterCommit
                | FlowPoint::StepDispatchAfterCommit
                | FlowPoint::StepDispatchBlockedAfterCommit
                | FlowPoint::StepReadyAfterCommit
                | FlowPoint::StepFinishAfterCommit
                | FlowPoint::StepSettleAfterCommit
                | FlowPoint::ParkEndAfterCommit
                | FlowPoint::StepHandOffAfterCommit
                | FlowPoint::WaitAnswerAfterCommit
                | FlowPoint::OfferCloseAfterCommit
                | FlowPoint::OfferTakeAfterCommit
                | FlowPoint::OfferDismissAfterCommit
                | FlowPoint::FlowCancelAfterCommit
                | FlowPoint::FlowDeadlineAfterCommit
                | FlowPoint::FlowLockdownAfterCommit
                | FlowPoint::CleanupSkipAfterCommit
                | FlowPoint::FlowSettleAfterCommit
        )
    }

    /// Stops the store as a killed process would and opens it again.
    pub fn reopen(temp: &TempSupport, store: Store) -> Store {
        drop(store);
        open(temp)
    }

    pub fn offer(offer_id: &str) -> NewOffer {
        NewOffer {
            offer_id: offer_id.to_owned(),
            command_id: CHILD_COMMAND.to_owned(),
            generation: Some(1),
            inputs_json: r#"{"token":{"commitment":"abc"}}"#.to_owned(),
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

    pub fn app_request(request_id: &str) -> Request {
        Request {
            principal_id: PRINCIPAL.to_owned(),
            request_id: request_id.to_owned(),
            op: "decision.take_offer".to_owned(),
            params_digest: "0".repeat(64),
            submitted_at: NOW_MS + 2_000,
        }
    }

    pub fn taken_run(run_id: &str, request_id: &str) -> NewRun {
        NewRun {
            run_id: run_id.to_owned(),
            command_id: CHILD_COMMAND.to_owned(),
            root_id: ROOT.to_owned(),
            path: "child.md".to_owned(),
            name: "child".to_owned(),
            title: None,
            principal_id: PRINCIPAL.to_owned(),
            request_id: request_id.to_owned(),
            requested_at: NOW_MS + 2_000,
            full_file_revision: "1".repeat(64),
            executable_digest: "2".repeat(64),
            schema_digest: "3".repeat(64),
            inputs_json: "{}".to_owned(),
            flow: false,
        }
    }

    pub fn hand_off(instance: &Instance, run_id: &str, offer_id: &str) -> HandOff {
        HandOff {
            claim: claim_of(instance, run_id),
            dedupe_key: "issue-7".to_owned(),
            max_live: None,
            max_per_day: None,
            day_started_at: NOW_MS - 1_000,
            person_offer: false,
            offer: offer(offer_id),
            now: clock(0),
        }
    }

    /// Asserts the flow ended `state` and none of its instances is left unsettled.
    pub fn flow_ended(store: &Store, state_name: &str) {
        assert_eq!(state(store, FLOW), state_name);
        let run = store.run(FLOW).unwrap().unwrap();
        assert_eq!(run.result_file.as_deref(), Some("composed"));
        assert!(store.run_result(FLOW).unwrap().is_some());
        assert!(
            store
                .flow_instances(FLOW)
                .unwrap()
                .iter()
                .all(|row| row.lane == Lane::Settled)
        );
        assert!(store.flow_leases(FLOW).unwrap().is_empty());
    }
}

use helpers::*;

/// The flow points this crate knows are the registry's, in its order.
#[test]
fn the_flow_points_are_the_registrys() {
    let registry = spec_json("storage/crash-points.json").unwrap();
    let listed: Vec<String> = registry["points"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|point| {
            point["transaction"]
                .as_str()
                .is_some_and(|name| name.contains('.'))
        })
        .map(|point| point["point"].as_str().unwrap().to_owned())
        .collect();
    let known: Vec<String> = FlowPoint::ALL
        .iter()
        .map(|point| point.as_str().to_owned())
        .collect();
    assert_eq!(listed, known);
}

/// `flow.dispatch`, for a sub-flow claimed by its parent: before the commit the sub-flow's run is
/// queued with nothing of its boundary, and recovery cancels it and puts its instance in its
/// parent back to pending; after it, the run is running with its capture, deadline and dispatch
/// record, and recovery leaves it running.
#[test]
fn every_flow_dispatch_point_leaves_what_the_registry_says() {
    for point in points("flow.dispatch") {
        let name = point.as_str();
        let (temp, mut store) = running_flow(&name.replace('.', "-"));
        let sub = instance("sub");
        begin(&mut store, "sub", &[], Begin::Pending);
        claim(&mut store, &sub, "run_sub", &mut never).unwrap();
        stopped_at(
            store.dispatch_flow(
                "run_sub",
                &clock(1_000),
                |_| support::flows::flow_dispatch(NOW_MS + 1_000),
                &mut |at| at == point,
            ),
            point,
        );
        let mut store = reopen(&temp, store);
        let boundary = store.flow_run("run_sub").unwrap();
        let captures = store.flow_captures("run_sub").unwrap();
        let record = store.dispatch_record("run_sub").unwrap();
        if committed(point) {
            assert_eq!(state(&store, "run_sub"), "running", "{name}");
            let boundary = boundary.unwrap();
            assert_eq!(boundary.deadline.at, NOW_MS + 1_000 + TIMEOUT_MS, "{name}");
            assert_eq!(captures.len(), 1, "{name}");
            assert!(record.is_some(), "{name}");
            assert!(
                store.flow_instances("run_sub").unwrap().is_empty(),
                "{name}"
            );
        } else {
            assert_eq!(state(&store, "run_sub"), "queued", "{name}");
            assert!(
                boundary.is_none() && captures.is_empty() && record.is_none(),
                "{name}"
            );
        }

        recover(&mut store, 10_000);
        if committed(point) {
            assert_eq!(state(&store, "run_sub"), "running", "{name}: left running");
            assert_eq!(row(&store, &sub).lane, Lane::Active, "{name}");
        } else {
            let run = store.run("run_sub").unwrap().unwrap();
            assert_eq!(run.state, "cancelled", "{name}");
            assert_eq!(run.cancel_before_dispatch, Some(true), "{name}");
            assert_eq!(stopped_by(&store, "run_sub").as_deref(), Some("restart"));
            assert_eq!(row(&store, &sub).lane, Lane::Pending, "{name}");
            // Nothing was captured and the next claim is a new run.
            assert!(store.flow_captures("run_sub").unwrap().is_empty());
            assert_eq!(
                claim(&mut store, &sub, "run_sub2", &mut never).unwrap(),
                ClaimOutcome::Claimed {
                    attempt: 1,
                    claim: 2,
                    state: "queued".to_owned()
                },
                "{name}"
            );
        }
        assert_eq!(state(&store, FLOW), "running", "{name}: the parent resumes");
    }
}

/// `step.begin`: before the commit no instance or offer exists, and beginning the step again
/// offers once; after it, the pending, parked and offered rows stay as they are through a
/// recovery, the park on its original end.
#[test]
fn every_step_begin_point_leaves_what_the_registry_says() {
    for point in points("step.begin") {
        let name = point.as_str();
        let (temp, mut store) = running_flow(&name.replace('.', "-"));
        let instances = vec![
            NewInstance {
                step: "scan".to_owned(),
                items: vec![],
                begin: Begin::Pending,
            },
            NewInstance {
                step: "approve".to_owned(),
                items: vec![],
                begin: Begin::ParkedOnPerson { wait_ms: 600_000 },
            },
            NewInstance {
                step: "delete".to_owned(),
                items: vec![],
                begin: Begin::Offered(offer("off_1")),
            },
        ];
        stopped_at(
            store.begin_step(FLOW, &instances, &[], &clock(0), &mut |at| at == point),
            point,
        );
        let mut store = reopen(&temp, store);
        let rows = store.flow_instances(FLOW).unwrap();
        if committed(point) {
            assert_eq!(rows.len(), 3, "{name}");
            assert_eq!(store.flow_offers(FLOW).unwrap().len(), 1, "{name}");
        } else {
            assert!(rows.is_empty(), "{name}");
            assert!(store.flow_offers(FLOW).unwrap().is_empty(), "{name}");
            assert!(
                store
                    .begin_step(FLOW, &instances, &[], &clock(0), &mut never)
                    .unwrap()
            );
        }
        let park = row(&store, &instance("approve"));
        recover(&mut store, 10_000);
        assert_eq!(
            row(&store, &instance("approve")),
            park,
            "{name}: the park is kept"
        );
        let offers = store.flow_offers(FLOW).unwrap();
        assert_eq!(offers.len(), 1, "{name}: offered once");
        assert_eq!(offers[0].state, OfferState::Open, "{name}");
        assert_eq!(offers[0].reason, OfferReason::PersonOffer, "{name}");
        assert_eq!(row(&store, &instance("scan")).lane, Lane::Pending, "{name}");
        assert_eq!(state(&store, FLOW), "running", "{name}");
    }
}

/// `lease.take`: before the commit the item holds nothing and takes the same integer again;
/// after it, the item holds the lowest free integer, no integer is held twice, and settling the
/// item releases it to the item waiting for it.
#[test]
fn every_lease_take_point_leaves_what_the_registry_says() {
    let port = || {
        vec![LeaseRange {
            name: "port".to_owned(),
            low: 8000,
            high: 8001,
        }]
    };
    for point in points("lease.take") {
        let name = point.as_str();
        let (temp, mut store) = running_flow(&name.replace('.', "-"));
        let items: Vec<Instance> = (0..3)
            .map(|item| Instance::new(FLOW, "serve", &[item]))
            .collect();
        for item in 0..3 {
            begin(&mut store, "serve", &[item], Begin::Pending);
        }
        stopped_at(
            store.take_leases(&items[0], &port(), &[], NOW_MS, &mut |at| at == point),
            point,
        );
        let mut store = reopen(&temp, store);
        recover(&mut store, 10_000);
        let held = store.flow_leases(FLOW).unwrap();
        if committed(point) {
            assert_eq!(held.len(), 1, "{name}");
            assert_eq!((held[0].value, &held[0].item), (8000, &items[0]), "{name}");
        } else {
            assert!(held.is_empty(), "{name}");
            assert_eq!(
                store
                    .take_leases(&items[0], &port(), &[], NOW_MS, &mut never)
                    .unwrap(),
                LeaseOutcome::Taken(vec![("port".to_owned(), 8000)]),
                "{name}"
            );
        }
        assert_eq!(
            store
                .take_leases(&items[1], &port(), &[], NOW_MS + 1, &mut never)
                .unwrap(),
            LeaseOutcome::Taken(vec![("port".to_owned(), 8001)])
        );
        assert_eq!(
            store
                .take_leases(&items[2], &port(), &[], NOW_MS + 2, &mut never)
                .unwrap(),
            LeaseOutcome::Waiting { since: NOW_MS + 2 }
        );
        store
            .settle_steps(
                FLOW,
                &[(items[0].clone(), Settlement::Ran { failed: false })],
                &[],
                &[],
                NOW_MS + 3,
                &mut never,
            )
            .unwrap();
        assert_eq!(
            store
                .take_leases(&items[2], &port(), &[], NOW_MS + 4, &mut never)
                .unwrap(),
            LeaseOutcome::Taken(vec![("port".to_owned(), 8000)]),
            "{name}: the release frees the integer"
        );
        assert_eq!(row(&store, &items[2]).lease_wait_at, None);
    }
}

/// `step.claim`: before the commit the instance is pending with no run and is claimed again
/// under the same identity; after it, recovery cancels the queued run with `stopped_by`
/// `restart`, the instance is pending again, and the next claim takes the next claim number while
/// the first run never dispatches. A claim that ends an instance whose sensitive input was lost
/// leaves it settled `ran`, failed.
#[test]
fn every_step_claim_point_leaves_what_the_registry_says() {
    for point in points("step.claim") {
        let name = point.as_str();
        let (temp, mut store) = running_flow(&name.replace('.', "-"));
        let build = instance("build");
        begin(&mut store, "build", &[], Begin::Pending);
        stopped_at(
            claim(&mut store, &build, "run_s1", &mut |at| at == point),
            point,
        );
        let mut store = reopen(&temp, store);
        if committed(point) {
            assert_eq!(state(&store, "run_s1"), "queued", "{name}");
            assert_eq!(row(&store, &build).active_run_id.as_deref(), Some("run_s1"));
        } else {
            assert!(store.run("run_s1").unwrap().is_none(), "{name}");
            assert_eq!(row(&store, &build).lane, Lane::Pending, "{name}");
        }
        recover(&mut store, 10_000);
        let expected = if committed(point) {
            let run = store.run("run_s1").unwrap().unwrap();
            assert_eq!(run.state, "cancelled", "{name}");
            assert_eq!(stopped_by(&store, "run_s1").as_deref(), Some("restart"));
            assert_eq!(
                dispatch_step(&mut store, "run_s1"),
                DispatchOutcome::NotQueued
            );
            2
        } else {
            1
        };
        assert_eq!(row(&store, &build).lane, Lane::Pending, "{name}");
        assert_eq!(
            claim(&mut store, &build, "run_s2", &mut never).unwrap(),
            ClaimOutcome::Claimed {
                attempt: 1,
                claim: expected,
                state: "queued".to_owned()
            },
            "{name}"
        );

        // An instance whose sensitive input a restart lost is claimed no more.
        let lost = instance("lost");
        begin(&mut store, "lost", &[], Begin::Pending);
        claim(&mut store, &lost, "run_l1", &mut never).unwrap();
        recover(&mut store, 20_000);
        stopped_at(
            store.end_lost_step(&lost, NOW_MS + 21_000, &mut |at| at == point),
            point,
        );
        let mut store = reopen(&temp, store);
        let settled = row(&store, &lost).settlement;
        if committed(point) {
            assert_eq!(settled, Some(Settlement::Ran { failed: true }), "{name}");
        } else {
            assert_eq!(settled, None, "{name}");
            assert!(
                store
                    .end_lost_step(&lost, NOW_MS + 22_000, &mut never)
                    .unwrap()
            );
        }
        assert_eq!(
            claim(&mut store, &lost, "run_l2", &mut never).unwrap(),
            ClaimOutcome::NotClaimable
        );
    }
}

/// `step.dispatch`: before a commit the step run is queued with no dispatch record and recovery
/// cancels it; after a refusal's commit the run is rejected and the instance failed, and recovery
/// changes nothing; after a dispatch's commit the run is starting with its record, and recovery
/// ends it `interrupted_unknown` and the flow with it, every unsettled instance settled
/// `flow_interrupted`, its leases released and its open offer left open.
#[test]
fn every_step_dispatch_point_leaves_what_the_registry_says() {
    for point in points("step.dispatch") {
        let name = point.as_str();
        let (temp, mut store) = running_flow(&name.replace('.', "-"));
        let build = instance("build");
        begin(&mut store, "build", &[], Begin::Pending);
        begin(&mut store, "later", &[], Begin::Pending);
        begin(&mut store, "delete", &[], Begin::Offered(offer("off_1")));
        store
            .take_leases(
                &instance("later"),
                &[LeaseRange {
                    name: "port".to_owned(),
                    low: 1,
                    high: 1,
                }],
                &[],
                NOW_MS,
                &mut never,
            )
            .unwrap();
        claim(&mut store, &build, "run_s1", &mut never).unwrap();
        let refuse = point == FlowPoint::StepDispatchBlockedAfterCommit;
        stopped_at(
            store.dispatch_step(
                "run_s1",
                NOW_MS + 1_000,
                |_| {
                    if refuse {
                        StepDispatchDecision::Refuse {
                            error_json: r#"{"code":"not_approved"}"#.to_owned(),
                            confirmation:
                                overcoil_store::invocation::ConfirmationState::Invalidated,
                            stopped_by: None,
                        }
                    } else {
                        StepDispatchDecision::Dispatch(support::flows::scope_dispatch(
                            NOW_MS + 1_000,
                        ))
                    }
                },
                &mut |at| at == point,
            ),
            point,
        );
        let mut store = reopen(&temp, store);
        let record = store.dispatch_record("run_s1").unwrap();
        match point {
            FlowPoint::StepDispatchAfterCommit => {
                assert_eq!(state(&store, "run_s1"), "starting", "{name}");
                assert!(record.is_some(), "{name}");
            }
            FlowPoint::StepDispatchBlockedAfterCommit => {
                assert_eq!(state(&store, "run_s1"), "rejected", "{name}");
                assert_eq!(
                    row(&store, &build).settlement,
                    Some(Settlement::Ran { failed: true })
                );
            }
            _ => {
                assert_eq!(state(&store, "run_s1"), "queued", "{name}");
                assert!(record.is_none(), "{name}");
            }
        }
        let recovered = recover(&mut store, 10_000);
        match point {
            FlowPoint::StepDispatchAfterCommit => {
                assert_eq!(state(&store, "run_s1"), "interrupted_unknown", "{name}");
                assert_eq!(stopped_by(&store, "run_s1").as_deref(), Some("restart"));
                assert_eq!(recovered.flows_ended, 1, "{name}");
                flow_ended(&store, "interrupted_unknown");
                assert_eq!(
                    row(&store, &instance("later")).settlement,
                    Some(Settlement::Skipped(SkipReason::FlowInterrupted))
                );
                let offers = store.flow_offers(FLOW).unwrap();
                assert_eq!(
                    offers[0].state,
                    OfferState::Open,
                    "{name}: offers stay open"
                );
            }
            FlowPoint::StepDispatchBlockedAfterCommit => {
                assert_eq!(state(&store, "run_s1"), "rejected", "{name}");
                assert_eq!(state(&store, FLOW), "running", "{name}");
                assert_eq!(recovered.flows_ended, 0, "{name}");
            }
            _ => {
                assert_eq!(state(&store, "run_s1"), "cancelled", "{name}");
                assert_eq!(stopped_by(&store, "run_s1").as_deref(), Some("restart"));
                assert_eq!(row(&store, &build).lane, Lane::Pending, "{name}");
                assert_eq!(state(&store, FLOW), "running", "{name}");
            }
        }
        // A committed dispatch is never dispatched again.
        assert_eq!(
            dispatch_step(&mut store, "run_s1"),
            DispatchOutcome::NotQueued
        );
    }
}

/// `step.ready` and `step.finish`: a service or step run past its boundary at either point ends
/// `interrupted_unknown` at recovery and its flow with it, except after the finish's commit,
/// which leaves the run ended and the flow running.
#[test]
fn every_step_ready_and_finish_point_leaves_what_the_registry_says() {
    for point in points("step.ready")
        .into_iter()
        .chain(points("step.finish"))
    {
        let name = point.as_str();
        let (temp, mut store) = running_flow(&name.replace('.', "-"));
        let svc = instance("svc");
        begin(&mut store, "svc", &[], Begin::Pending);
        running_step(&mut store, &svc, "run_s1");
        let ready = name.starts_with("step.ready");
        if ready {
            stopped_at(
                store.record_ready("run_s1", NOW_MS + 2_000, r#"{"port":8000}"#, &mut |at| {
                    at == point
                }),
                point,
            );
        } else {
            stopped_at(
                store.finish_step(
                    "run_s1",
                    &succeeded(NOW_MS + 3_000),
                    None,
                    StepNext::Settle { failed: false },
                    &clock(3_000),
                    &mut |at| at == point,
                ),
                point,
            );
        }
        let mut store = reopen(&temp, store);
        let parent = store.step_parent("run_s1").unwrap().unwrap();
        match (ready, committed(point)) {
            (true, true) => assert!(parent.ready_json.is_some(), "{name}"),
            (true, false) => assert!(parent.ready_at.is_none(), "{name}"),
            (false, true) => {
                assert_eq!(state(&store, "run_s1"), "succeeded", "{name}");
                assert_eq!(
                    row(&store, &svc).settlement,
                    Some(Settlement::Ran { failed: false })
                );
            }
            (false, false) => {
                assert_eq!(state(&store, "run_s1"), "running", "{name}");
                assert_eq!(row(&store, &svc).lane, Lane::Active, "{name}");
            }
        }
        recover(&mut store, 10_000);
        if !ready && committed(point) {
            assert_eq!(state(&store, "run_s1"), "succeeded", "{name}");
            assert_eq!(state(&store, FLOW), "running", "{name}: the flow resumes");
        } else {
            assert_eq!(state(&store, "run_s1"), "interrupted_unknown", "{name}");
            assert_eq!(
                row(&store, &svc).settlement,
                Some(Settlement::Ran { failed: true }),
                "{name}"
            );
            flow_ended(&store, "interrupted_unknown");
        }
    }
}

/// `step.settle`: before the commit the instances are as they were and settle the same way
/// again; after it they stay settled. A service run being stopped at its scope's end carries
/// `stopped_by` `scope_end` after the commit, and recovery ends it and its flow.
#[test]
fn every_step_settle_point_leaves_what_the_registry_says() {
    for point in points("step.settle") {
        let name = point.as_str();
        for with_service in [false, true] {
            let (temp, mut store) =
                running_flow(&format!("{}-{with_service}", name.replace('.', "-")));
            let item = Instance::new(FLOW, "each", &[0]);
            begin(&mut store, "each", &[0], Begin::Pending);
            let mut scope_ends = Vec::new();
            if with_service {
                begin(&mut store, "svc", &[], Begin::Pending);
                running_step(&mut store, &instance("svc"), "run_svc");
                scope_ends.push("run_svc".to_owned());
            }
            let settle = [(
                item.clone(),
                Settlement::Skipped(SkipReason::StoppedByFailure),
            )];
            stopped_at(
                store.settle_steps(FLOW, &settle, &[], &scope_ends, NOW_MS + 2_000, &mut |at| {
                    at == point
                }),
                point,
            );
            let mut store = reopen(&temp, store);
            if committed(point) {
                assert_eq!(row(&store, &item).settlement, Some(settle[0].1), "{name}");
                if with_service {
                    assert_eq!(stopped_by(&store, "run_svc").as_deref(), Some("scope_end"));
                }
            } else {
                assert_eq!(row(&store, &item).lane, Lane::Pending, "{name}");
                if with_service {
                    assert_eq!(stopped_by(&store, "run_svc"), None, "{name}");
                }
            }
            recover(&mut store, 10_000);
            if with_service {
                assert_eq!(state(&store, "run_svc"), "interrupted_unknown", "{name}");
                flow_ended(&store, "interrupted_unknown");
            } else {
                assert_eq!(state(&store, FLOW), "running", "{name}");
                assert_eq!(
                    store
                        .settle_steps(FLOW, &settle, &[], &[], NOW_MS + 20_000, &mut never)
                        .unwrap(),
                    u64::from(!committed(point)),
                    "{name}: settled once"
                );
                assert_eq!(row(&store, &item).settlement, Some(settle[0].1), "{name}");
            }
        }
    }
}

/// `park.end`: before the commit both parks are past their ends and the next evaluation ends
/// them at once, never before their end on the continuous clock; after it, the retry is pending
/// and the waiting step skipped with `wait_expired`.
#[test]
fn every_park_end_point_leaves_what_the_registry_says() {
    for point in points("park.end") {
        let name = point.as_str();
        let (temp, mut store) = running_flow(&name.replace('.', "-"));
        let wait = instance("wait");
        let retry = instance("retry");
        begin(
            &mut store,
            "wait",
            &[],
            Begin::ParkedOnPerson { wait_ms: 5_000 },
        );
        begin(&mut store, "retry", &[], Begin::Pending);
        running_step(&mut store, &retry, "run_r1");
        store
            .finish_step(
                "run_r1",
                &succeeded(NOW_MS + 2_000),
                None,
                StepNext::Retry { delay_ms: 3_000 },
                &clock(2_000),
                &mut never,
            )
            .unwrap();
        assert_eq!(row(&store, &retry).parked_on, Some(ParkedOn::NextAttempt));
        assert!(
            store
                .end_parks(FLOW, &clock(4_999), &mut never)
                .unwrap()
                .is_empty(),
            "{name}: neither is due yet"
        );
        stopped_at(
            store.end_parks(FLOW, &clock(5_001), &mut |at| at == point),
            point,
        );
        let mut store = reopen(&temp, store);
        recover(&mut store, 5_500);
        if committed(point) {
            assert_eq!(row(&store, &retry).lane, Lane::Pending, "{name}");
            assert_eq!(row(&store, &retry).until, None, "{name}");
            assert_eq!(
                row(&store, &wait).settlement,
                Some(Settlement::Skipped(SkipReason::WaitExpired))
            );
        } else {
            assert_eq!(row(&store, &retry).lane, Lane::Parked, "{name}");
            assert_eq!(row(&store, &wait).lane, Lane::Parked, "{name}");
            assert_eq!(
                store
                    .end_parks(FLOW, &clock(5_500), &mut never)
                    .unwrap()
                    .len(),
                2,
                "{name}: ended at once"
            );
        }
        assert_eq!(
            claim(&mut store, &retry, "run_r2", &mut never).unwrap(),
            ClaimOutcome::Claimed {
                attempt: 1,
                claim: 2,
                state: "queued".to_owned()
            },
            "{name}"
        );
    }
}

/// `step.hand_off`: before the commit nothing is handed off and the next evaluation decides the
/// same once; after it, the instance is `handed_off`, recovery cancels its queued detached run
/// with `stopped_by` `restart` while the instance stays handed off, and the key stays held.
#[test]
fn every_step_hand_off_point_leaves_what_the_registry_says() {
    for point in points("step.hand_off") {
        let name = point.as_str();
        let (temp, mut store) = running_flow(&name.replace('.', "-"));
        let first = Instance::new(FLOW, "fix", &[0]);
        begin(&mut store, "fix", &[0], Begin::Pending);
        stopped_at(
            store.hand_off(
                &hand_off(&first, "run_d1", "off_1"),
                |_| Some(RequestDecision::Queued),
                &mut |at| at == point,
            ),
            point,
        );
        let mut store = reopen(&temp, store);
        if committed(point) {
            assert_eq!(row(&store, &first).settlement, Some(Settlement::HandedOff));
            assert_eq!(state(&store, "run_d1"), "queued", "{name}");
        } else {
            assert_eq!(row(&store, &first).lane, Lane::Pending, "{name}");
            assert!(store.run("run_d1").unwrap().is_none(), "{name}");
            assert!(store.flow_offers(FLOW).unwrap().is_empty(), "{name}");
        }
        recover(&mut store, 10_000);
        if committed(point) {
            assert_eq!(state(&store, "run_d1"), "cancelled", "{name}");
            assert_eq!(stopped_by(&store, "run_d1").as_deref(), Some("restart"));
            assert_eq!(row(&store, &first).settlement, Some(Settlement::HandedOff));
        } else {
            assert_eq!(
                store
                    .hand_off(
                        &hand_off(&first, "run_d1", "off_1"),
                        |_| Some(RequestDecision::Queued),
                        &mut never
                    )
                    .unwrap(),
                HandOffOutcome::HandedOff {
                    state: "queued".to_owned()
                }
            );
        }
        // The same item handed off again is deduplicated against the held key.
        let again = Instance::new(FLOW, "fix", &[1]);
        begin(&mut store, "fix", &[1], Begin::Pending);
        assert_eq!(
            store
                .hand_off(
                    &hand_off(&again, "run_d2", "off_2"),
                    |_| Some(RequestDecision::Queued),
                    &mut never
                )
                .unwrap(),
            HandOffOutcome::Deduplicated(KeyHolder::Run("run_d1".to_owned())),
            "{name}"
        );
    }
}

/// `wait.answer`: before the commit the step is still parked on the person; after an opening's
/// commit its run awaits its confirmation, and recovery rejects it and parks the step on the
/// person again with its original end. A skip's commit settles it `person_skipped`.
#[test]
fn every_wait_answer_point_leaves_what_the_registry_says() {
    for point in points("wait.answer") {
        let name = point.as_str();
        for opening in [true, false] {
            let (temp, mut store) = running_flow(&format!("{}-{opening}", name.replace('.', "-")));
            let wait = instance("wait");
            begin(
                &mut store,
                "wait",
                &[],
                Begin::ParkedOnPerson { wait_ms: 600_000 },
            );
            let park = row(&store, &wait);
            if opening {
                stopped_at(
                    store.open_waiting_step(
                        &claim_of(&wait, "run_w1"),
                        |_| awaiting("cfm_1"),
                        &mut |at| at == point,
                    ),
                    point,
                );
            } else {
                stopped_at(
                    store.skip_waiting_step(&wait, NOW_MS + 1_000, &mut |at| at == point),
                    point,
                );
            }
            let mut store = reopen(&temp, store);
            match (opening, committed(point)) {
                (true, true) => {
                    assert_eq!(state(&store, "run_w1"), "awaiting_confirmation");
                    let active = row(&store, &wait);
                    assert_eq!(active.lane, Lane::Active, "{name}");
                    assert_eq!(
                        (active.parked_at, &active.until),
                        (park.parked_at, &park.until)
                    );
                }
                (false, true) => assert_eq!(
                    row(&store, &wait).settlement,
                    Some(Settlement::Skipped(SkipReason::PersonSkipped))
                ),
                (_, false) => assert_eq!(row(&store, &wait), park, "{name}"),
            }
            recover(&mut store, 10_000);
            if opening && committed(point) {
                assert_eq!(state(&store, "run_w1"), "rejected", "{name}");
                assert_eq!(stopped_by(&store, "run_w1").as_deref(), Some("restart"));
            }
            if !(!opening && committed(point)) {
                assert_eq!(
                    row(&store, &wait),
                    park,
                    "{name}: parked within its lifetime"
                );
            }
        }
    }
}

/// `offer.close`: before the commit both offers are open past their end or with their child
/// changed, and the next close ends them; after it, each is closed and can't be taken.
#[test]
fn every_offer_close_point_leaves_what_the_registry_says() {
    for point in points("offer.close") {
        let name = point.as_str();
        let (temp, mut store) = running_flow(&name.replace('.', "-"));
        begin(&mut store, "first", &[], Begin::Offered(offer("off_1")));
        store
            .begin_step(
                FLOW,
                &[NewInstance {
                    step: "second".to_owned(),
                    items: vec![],
                    begin: Begin::Offered(offer("off_2")),
                }],
                &[],
                &clock(10_000),
                &mut never,
            )
            .unwrap();
        let at = clock(OFFER_LIFETIME_MS + 1);
        let changed = |offer: &overcoil_store::flows::OfferRow| offer.offer_id == "off_2";
        stopped_at(
            store.close_offers(&at, changed, &mut |stop| stop == point),
            point,
        );
        let mut store = reopen(&temp, store);
        recover(&mut store, OFFER_LIFETIME_MS + 1);
        let states = || -> Vec<OfferState> {
            store
                .flow_offers(FLOW)
                .unwrap()
                .iter()
                .map(|offer| offer.state)
                .collect()
        };
        if committed(point) {
            assert_eq!(states(), [OfferState::Expired, OfferState::ChildChanged]);
        } else {
            assert_eq!(states(), [OfferState::Open, OfferState::Open], "{name}");
            assert_eq!(
                store.close_offers(&at, changed, &mut never).unwrap().len(),
                2,
                "{name}"
            );
        }
        assert_eq!(
            store
                .take_offer(
                    "off_1",
                    &app_request("req-take"),
                    &taken_run("run_t1", "req-take"),
                    |_| Some(RequestDecision::Queued),
                    &mut never
                )
                .unwrap(),
            TakeOutcome::NotOpen,
            "{name}"
        );
    }
}

/// `offer.take` whose decision leaves the offer open writes nothing: no run, no request ID, and
/// the offer can be taken after.
#[test]
fn a_taking_that_leaves_the_offer_open_writes_nothing() {
    let (_temp, mut store) = running_flow("offer-left-open");
    begin(&mut store, "delete", &[], Begin::Offered(offer("off_1")));
    let mut take = |decision: Option<RequestDecision>| {
        store
            .take_offer(
                "off_1",
                &app_request("req-take"),
                &taken_run("run_t1", "req-take"),
                |_| decision,
                &mut never,
            )
            .unwrap()
    };
    assert_eq!(take(None), TakeOutcome::LeftOpen);
    // The same run and request ID are free, so nothing of the first taking was kept.
    assert!(matches!(
        take(Some(RequestDecision::Queued)),
        TakeOutcome::Request(RequestOutcome::Created { state }) if state == "queued"
    ));
}

/// `offer.take` and `offer.dismiss`: before the commit the offer is open with no run; after a
/// taking it names its run, which recovery cancels as any queued run while the offer stays taken,
/// and the same request is replayed; after a dismissal nothing can take it.
#[test]
fn every_offer_take_and_dismiss_point_leaves_what_the_registry_says() {
    for point in points("offer.take")
        .into_iter()
        .chain(points("offer.dismiss"))
    {
        let name = point.as_str();
        let (temp, mut store) = running_flow(&name.replace('.', "-"));
        begin(&mut store, "delete", &[], Begin::Offered(offer("off_1")));
        let taking = name.starts_with("offer.take");
        let take = |store: &mut Store,
                    request_id: &str,
                    run_id: &str,
                    crash: &mut dyn FnMut(FlowPoint) -> bool| {
            store.take_offer(
                "off_1",
                &app_request(request_id),
                &taken_run(run_id, request_id),
                |_| Some(RequestDecision::Queued),
                crash,
            )
        };
        if taking {
            stopped_at(
                take(&mut store, "req-1", "run_t1", &mut |at| at == point),
                point,
            );
        } else {
            stopped_at(
                store.dismiss_offer("off_1", NOW_MS + 2_000, &mut |at| at == point),
                point,
            );
        }
        let mut store = reopen(&temp, store);
        let offer_row = store.offer("off_1").unwrap().unwrap();
        recover(&mut store, 10_000);
        match (taking, committed(point)) {
            (true, true) => {
                assert_eq!(offer_row.state, OfferState::Taken, "{name}");
                assert_eq!(offer_row.taken_run_id.as_deref(), Some("run_t1"));
                assert_eq!(state(&store, "run_t1"), "cancelled", "{name}");
                assert_eq!(
                    store.offer("off_1").unwrap().unwrap().state,
                    OfferState::Taken
                );
                assert_eq!(
                    store.offer_taken_by("run_t1").unwrap().map(|o| o.offer_id),
                    Some("off_1".to_owned())
                );
                assert!(matches!(
                    take(&mut store, "req-1", "run_t1", &mut never).unwrap(),
                    TakeOutcome::Request(RequestOutcome::Replayed(_))
                ));
                assert_eq!(
                    take(&mut store, "req-2", "run_t2", &mut never).unwrap(),
                    TakeOutcome::NotOpen
                );
            }
            (false, true) => {
                assert_eq!(offer_row.state, OfferState::Dismissed, "{name}");
                assert_eq!(offer_row.closed_at, Some(NOW_MS + 2_000));
                assert_eq!(
                    take(&mut store, "req-2", "run_t2", &mut never).unwrap(),
                    TakeOutcome::NotOpen
                );
            }
            (_, false) => {
                assert_eq!(offer_row.state, OfferState::Open, "{name}");
                assert!(store.run("run_t1").unwrap().is_none(), "{name}");
                assert_eq!(
                    take(&mut store, "req-3", "run_t3", &mut never).unwrap(),
                    TakeOutcome::Request(RequestOutcome::Created {
                        state: "queued".to_owned()
                    }),
                    "{name}: the offer can still be taken"
                );
            }
        }
    }
}

/// `flow.cancel`: before the commit nothing of the cancellation is recorded; after it, the
/// queued step run is cancelled with `stopped_by` `cancellation` and its instance failed, and
/// the running one carries the cancellation. Recovery then ends the running step run and the
/// flow; with no step run past its boundary, it leaves the flow running.
#[test]
fn every_flow_cancel_point_leaves_what_the_registry_says() {
    for point in points("flow.cancel") {
        let name = point.as_str();
        for with_running in [true, false] {
            let (temp, mut store) =
                running_flow(&format!("{}-{with_running}", name.replace('.', "-")));
            let queued = instance("queued");
            begin(&mut store, "queued", &[], Begin::Pending);
            claim(&mut store, &queued, "run_q", &mut never).unwrap();
            if with_running {
                begin(&mut store, "busy", &[], Begin::Pending);
                running_step(&mut store, &instance("busy"), "run_b");
            }
            stopped_at(
                store.cancel_flow(FLOW, None, Some(PRINCIPAL), NOW_MS + 2_000, &mut |at| {
                    at == point
                }),
                point,
            );
            let mut store = reopen(&temp, store);
            let flow_run = store.run(FLOW).unwrap().unwrap();
            if committed(point) {
                assert_eq!(flow_run.cancel_requested_at, Some(NOW_MS + 2_000), "{name}");
                assert_eq!(state(&store, "run_q"), "cancelled", "{name}");
                assert_eq!(stopped_by(&store, "run_q").as_deref(), Some("cancellation"));
                assert_eq!(
                    row(&store, &queued).settlement,
                    Some(Settlement::Ran { failed: true })
                );
                if with_running {
                    let busy = store.run("run_b").unwrap().unwrap();
                    assert_eq!(busy.cancel_before_dispatch, Some(false), "{name}");
                }
            } else {
                assert_eq!(flow_run.cancel_requested_at, None, "{name}");
                assert_eq!(state(&store, "run_q"), "queued", "{name}");
            }
            recover(&mut store, 10_000);
            if with_running {
                assert_eq!(state(&store, "run_b"), "interrupted_unknown", "{name}");
                flow_ended(&store, "interrupted_unknown");
            } else {
                assert_eq!(state(&store, FLOW), "running", "{name}: left running");
            }
        }
    }
}

/// `flow.deadline`: before the commit nothing of the stop is recorded, and recovery ends the
/// flow `interrupted_unknown` for its running step; after it, the waiting instances are skipped
/// with `flow_deadline`, the queued step run cancelled, the running one carries `flow_deadline`,
/// recovery ends the flow `timed_out`, and its open offer stays open.
#[test]
fn every_flow_deadline_point_leaves_what_the_registry_says() {
    for point in points("flow.deadline") {
        let name = point.as_str();
        let (temp, mut store) = running_flow(&name.replace('.', "-"));
        let queued = instance("queued");
        begin(&mut store, "queued", &[], Begin::Pending);
        claim(&mut store, &queued, "run_q", &mut never).unwrap();
        begin(&mut store, "busy", &[], Begin::Pending);
        running_step(&mut store, &instance("busy"), "run_b");
        begin(
            &mut store,
            "wait",
            &[],
            Begin::ParkedOnPerson {
                wait_ms: TIMEOUT_MS * 2,
            },
        );
        begin(&mut store, "later", &[], Begin::Pending);
        begin(&mut store, "delete", &[], Begin::Offered(offer("off_1")));
        assert_eq!(
            store
                .stop_flow_at_deadline(
                    FLOW,
                    &clock(TIMEOUT_MS - 1),
                    &mut no_scopes,
                    &mut no_services,
                    &mut never,
                )
                .unwrap(),
            DeadlineOutcome::NotDue
        );
        stopped_at(
            store.stop_flow_at_deadline(
                FLOW,
                &clock(TIMEOUT_MS),
                &mut no_scopes,
                &mut no_services,
                &mut |at| at == point,
            ),
            point,
        );
        let mut store = reopen(&temp, store);
        let boundary = store.flow_run(FLOW).unwrap().unwrap();
        if committed(point) {
            assert_eq!(boundary.deadline_stopped_at, Some(NOW_MS + TIMEOUT_MS));
            assert_eq!(state(&store, "run_q"), "cancelled", "{name}");
            assert_eq!(
                stopped_by(&store, "run_q").as_deref(),
                Some("flow_deadline")
            );
            assert_eq!(
                stopped_by(&store, "run_b").as_deref(),
                Some("flow_deadline")
            );
            for step in ["wait", "later"] {
                assert_eq!(
                    row(&store, &instance(step)).settlement,
                    Some(Settlement::Skipped(SkipReason::FlowDeadline)),
                    "{name}: {step}"
                );
            }
        } else {
            assert_eq!(boundary.deadline_stopped_at, None, "{name}");
            assert_eq!(state(&store, "run_q"), "queued", "{name}");
        }
        recover(&mut store, TIMEOUT_MS + 1_000);
        assert_eq!(state(&store, "run_b"), "interrupted_unknown", "{name}");
        flow_ended(
            &store,
            if committed(point) {
                "timed_out"
            } else {
                "interrupted_unknown"
            },
        );
        assert_eq!(
            store.offer("off_1").unwrap().unwrap().state,
            OfferState::Open,
            "{name}"
        );
    }
}

/// `flow.lockdown`: before the commit the flow's run has no lockdown recorded, and the next
/// evaluation that finds it in lockdown records it, from the instant that runtime observed; after
/// it, the instant is recorded and no later evaluation writes another.
#[test]
fn every_flow_lockdown_point_leaves_what_the_registry_says() {
    for point in points("flow.lockdown") {
        let name = point.as_str();
        let (temp, mut store) = running_flow(&name.replace('.', "-"));
        temp.memory.remove(KeyItem::Key);
        assert!(store.verify().unwrap().lockdown().is_some(), "{name}");
        stopped_at(
            store.record_flow_lockdown(FLOW, NOW_MS + 5_000, &mut |at| at == point),
            point,
        );
        let mut store = reopen(&temp, store);
        assert!(store.integrity().lockdown().is_some(), "{name}");
        assert_eq!(state(&store, FLOW), "running", "{name}");
        let recorded = if committed(point) {
            NOW_MS + 5_000
        } else {
            let boundary = store.flow_run(FLOW).unwrap().unwrap();
            assert_eq!(boundary.lockdown_stopped_at, None, "{name}");
            assert_eq!(
                store
                    .record_flow_lockdown(FLOW, NOW_MS + 9_000, &mut never)
                    .unwrap(),
                LockdownOutcome::Recorded
            );
            NOW_MS + 9_000
        };
        assert_eq!(
            store
                .record_flow_lockdown(FLOW, NOW_MS + 12_000, &mut never)
                .unwrap(),
            LockdownOutcome::AlreadyRecorded
        );
        let boundary = store.flow_run(FLOW).unwrap().unwrap();
        assert_eq!(boundary.lockdown_stopped_at, Some(recorded), "{name}");
    }
}

/// `cleanup.skip`: before the commit the flow isn't cancelled and its clean-up steps are as they
/// were and still run; after it, the flow's cancellation is recorded, a step run before its
/// boundary is cancelled with its instance failed, and each clean-up step with no run claimed is
/// skipped with `person_skipped`, its row inserted when it had none, and is never claimed.
#[test]
fn every_cleanup_skip_point_leaves_what_the_registry_says() {
    for point in points("cleanup.skip") {
        let name = point.as_str();
        let (temp, mut store) = running_flow(&name.replace('.', "-"));
        let begun = instance("tidy");
        let unbegun = instance("sweep");
        let build = instance("build");
        begin(&mut store, "build", &[], Begin::Pending);
        claim(&mut store, &build, "run_b", &mut never).unwrap();
        begin(&mut store, "tidy", &[], Begin::Pending);
        stopped_at(
            store.skip_cleanup(
                FLOW,
                Some(PRINCIPAL),
                &[begun.clone(), unbegun.clone()],
                &[],
                NOW_MS + 1_000,
                &mut |at| at == point,
            ),
            point,
        );
        let mut store = reopen(&temp, store);
        recover(&mut store, 10_000);
        let skipped = Some(Settlement::Skipped(SkipReason::PersonSkipped));
        let cancelled = store.run(FLOW).unwrap().unwrap().cancel_requested_at;
        assert_eq!(state(&store, "run_b"), "cancelled", "{name}");
        if committed(point) {
            assert_eq!(cancelled, Some(NOW_MS + 1_000), "{name}");
            assert_eq!(stopped_by(&store, "run_b").as_deref(), Some("cancellation"));
            assert_eq!(
                row(&store, &build).settlement,
                Some(Settlement::Ran { failed: true }),
                "{name}"
            );
            assert_eq!(row(&store, &begun).settlement, skipped, "{name}");
            assert_eq!(row(&store, &unbegun).settlement, skipped, "{name}");
            assert_eq!(
                claim(&mut store, &begun, "run_c1", &mut never).unwrap(),
                ClaimOutcome::NotClaimable
            );
        } else {
            assert_eq!(cancelled, None, "{name}");
            assert_eq!(stopped_by(&store, "run_b").as_deref(), Some("restart"));
            assert_eq!(row(&store, &build).lane, Lane::Pending, "{name}");
            assert_eq!(row(&store, &begun).lane, Lane::Pending, "{name}");
            assert!(store.flow_instance(&unbegun).unwrap().is_none(), "{name}");
            assert!(matches!(
                claim(&mut store, &begun, "run_c1", &mut never).unwrap(),
                ClaimOutcome::Claimed { .. }
            ));
        }
    }
}

/// `cleanup.skip` with a step run past its boundary: after the commit that run carries the
/// cancellation, and recovery ends it `interrupted_unknown` and the flow with it, as at
/// `flow.cancel.after_commit`; before the commit nothing is recorded on it, and recovery ends both
/// the same way, with the clean-up step never skipped.
#[test]
fn every_cleanup_skip_point_ends_a_step_past_its_boundary_and_the_flow() {
    for point in points("cleanup.skip") {
        let name = point.as_str();
        let (temp, mut store) = running_flow(&format!("{}-running", name.replace('.', "-")));
        let busy = instance("busy");
        let sweep = instance("sweep");
        begin(&mut store, "busy", &[], Begin::Pending);
        running_step(&mut store, &busy, "run_x");
        stopped_at(
            store.skip_cleanup(
                FLOW,
                Some(PRINCIPAL),
                std::slice::from_ref(&sweep),
                &[],
                NOW_MS + 1_000,
                &mut |at| at == point,
            ),
            point,
        );
        let mut store = reopen(&temp, store);
        let cancelled = store.run(FLOW).unwrap().unwrap().cancel_requested_at;
        let busy_run = store.run("run_x").unwrap().unwrap();
        if committed(point) {
            assert_eq!(cancelled, Some(NOW_MS + 1_000), "{name}");
            assert_eq!(busy_run.cancel_before_dispatch, Some(false), "{name}");
            assert_eq!(stopped_by(&store, "run_x").as_deref(), Some("cancellation"));
            assert_eq!(
                row(&store, &sweep).settlement,
                Some(Settlement::Skipped(SkipReason::PersonSkipped)),
                "{name}"
            );
        } else {
            assert_eq!(cancelled, None, "{name}");
            assert_eq!(busy_run.cancel_before_dispatch, None, "{name}");
            assert_eq!(stopped_by(&store, "run_x"), None, "{name}");
            assert!(store.flow_instance(&sweep).unwrap().is_none(), "{name}");
        }
        recover(&mut store, 10_000);
        assert_eq!(state(&store, "run_x"), "interrupted_unknown", "{name}");
        flow_ended(&store, "interrupted_unknown");
    }
}

/// `cleanup.skip` of a flow whose cancellation was requested already: at either point the earlier
/// cancellation stands and a clean-up step claimed since is left to its run, uncancelled; after
/// the commit the clean-up step with no run claimed is skipped.
#[test]
fn every_cleanup_skip_point_after_a_cancellation_cancels_nothing_more() {
    for point in points("cleanup.skip") {
        let name = point.as_str();
        let (temp, mut store) = running_flow(&format!("{}-cancelled", name.replace('.', "-")));
        let tidy = instance("tidy");
        let sweep = instance("sweep");
        store
            .cancel_flow(FLOW, None, Some(PRINCIPAL), NOW_MS + 500, &mut never)
            .unwrap();
        begin(&mut store, "tidy", &[], Begin::Pending);
        claim(&mut store, &tidy, "run_t", &mut never).unwrap();
        stopped_at(
            store.skip_cleanup(
                FLOW,
                Some(PRINCIPAL),
                &[tidy.clone(), sweep.clone()],
                &[],
                NOW_MS + 1_000,
                &mut |at| at == point,
            ),
            point,
        );
        let store = reopen(&temp, store);
        let cancelled = store.run(FLOW).unwrap().unwrap().cancel_requested_at;
        assert_eq!(cancelled, Some(NOW_MS + 500), "{name}");
        assert_eq!(state(&store, "run_t"), "queued", "{name}");
        assert_eq!(stopped_by(&store, "run_t"), None, "{name}");
        assert_eq!(row(&store, &tidy).lane, Lane::Active, "{name}");
        if committed(point) {
            assert_eq!(
                row(&store, &sweep).settlement,
                Some(Settlement::Skipped(SkipReason::PersonSkipped)),
                "{name}"
            );
        } else {
            assert!(store.flow_instance(&sweep).unwrap().is_none(), "{name}");
        }
    }
}

/// `flow.settle`: before the commit every instance is settled and the flow running, and the next
/// evaluation writes the same end; after it, the flow ended with its flow result, the artifact
/// `keep` doesn't keep removed with `flow_ended` and no lease left.
#[test]
fn every_flow_settle_point_leaves_what_the_registry_says() {
    for point in points("flow.settle") {
        let name = point.as_str();
        let (temp, mut store) = running_flow(&name.replace('.', "-"));
        let report = instance("report");
        begin(&mut store, "report", &[], Begin::Pending);
        running_step(&mut store, &report, "run_r");
        let mut finish = succeeded(NOW_MS + 3_000);
        finish.artifacts = ["out/report.md", "scratch.log"]
            .iter()
            .map(|path| AdmittedArtifact {
                path: (*path).to_owned(),
                size_bytes: 10,
                media_type: None,
                admitted_at: NOW_MS + 3_000,
                expires_at: Some(NOW_MS + 10_000_000),
            })
            .collect();
        store
            .finish_step(
                "run_r",
                &finish,
                None,
                StepNext::Settle { failed: false },
                &clock(3_000),
                &mut never,
            )
            .unwrap();
        begin(
            &mut store,
            "skip",
            &[],
            Begin::Settled(Settlement::Skipped(SkipReason::Condition)),
        );
        let end = FlowEnd {
            state: "succeeded".to_owned(),
            composed: overcoil_store::flows::ComposedFlow {
                kept: vec![KeptArtifact {
                    run_id: "run_r".to_owned(),
                    path: "out/report.md".to_owned(),
                }],
                ..composed("succeeded")
            },
            parent: StepNext::Settle { failed: false },
        };
        stopped_at(
            store.settle_flow(FLOW, &end, &clock(4_000), &mut |at| at == point),
            point,
        );
        let mut store = reopen(&temp, store);
        recover(&mut store, 10_000);
        if committed(point) {
            flow_ended(&store, "succeeded");
        } else {
            assert_eq!(state(&store, FLOW), "running", "{name}");
            assert_eq!(
                store
                    .settle_flow(FLOW, &end, &clock(11_000), &mut never)
                    .unwrap(),
                FlowSettleOutcome::Ended {
                    state: "succeeded".to_owned(),
                    removed: vec![KeptArtifact {
                        run_id: "run_r".to_owned(),
                        path: "scratch.log".to_owned()
                    }]
                }
            );
        }
        let artifacts = store.artifacts("run_r").unwrap();
        let removed: Vec<(&str, Option<&str>)> = artifacts
            .iter()
            .map(|artifact| (artifact.path.as_str(), artifact.removal_reason.as_deref()))
            .collect();
        assert_eq!(
            removed,
            [("out/report.md", None), ("scratch.log", Some("flow_ended"))],
            "{name}"
        );
        assert_eq!(
            store
                .flow_run(FLOW)
                .unwrap()
                .unwrap()
                .continued_past_failure,
            Some(false)
        );
        assert!(matches!(
            store
                .settle_flow(FLOW, &end, &clock(12_000), &mut never)
                .unwrap(),
            FlowSettleOutcome::NotRunning
        ));
    }
}

/// A flow cancelled with nothing past its boundary is left running by recovery, and its
/// cancellation stays recorded.
#[test]
fn a_cancelled_flow_with_nothing_in_flight_is_left_running() {
    let (temp, mut store) = running_flow("cancelled-idle");
    begin(&mut store, "next", &[], Begin::Pending);
    assert!(matches!(
        store
            .cancel_flow(FLOW, None, Some(PRINCIPAL), NOW_MS + 1_000, &mut never)
            .unwrap(),
        FlowCancelOutcome::Cancelled {
            flow_already_requested: Some(false),
            ..
        }
    ));
    let mut store = reopen(&temp, store);
    recover(&mut store, 10_000);
    assert_eq!(state(&store, FLOW), "running");
    assert!(
        store
            .run(FLOW)
            .unwrap()
            .unwrap()
            .cancel_requested_at
            .is_some()
    );
    assert_eq!(row(&store, &instance("next")).lane, Lane::Pending);
}
