//! A store with a flow's run past its boundary, and the moves a flow's coordinator makes through
//! the flow transactions, for the tests of `spec/storage/transactions.md`'s flows section.

use overcoil_fixtures::Manifest;
use overcoil_protocol::ops::ClientKind;
use overcoil_store::catalogue::{NewRevision, RevisionOrigin};
use overcoil_store::chain::StoreError;
use overcoil_store::flows::{
    Begin, ClaimOutcome, ComposedFlow, FlowClock, FlowDispatch, FlowDispatchDecision, FlowRecovery,
    Instance, InstanceRow, NewInstance, NewStepRun, StepClaim, StepDispatchDecision, never,
};
use overcoil_store::migrations::Migrations;
use overcoil_store::open::Store;
use overcoil_store::policy::{Payload, RootRegistration};
use overcoil_store::runs::{
    Dispatch, DispatchOutcome, Finish, NewRun, PrincipalRow, Recovered, Request, RequestDecision,
    RequestOutcome, ResultRecord, RunChange, Started,
};
use overcoil_store::verifications::{NewVerification, VerificationOutcome, VerificationRun};
use serde_json::json;

use super::{NOW_MS, OPTIONS, TempSupport};

pub const PRINCIPAL: &str = "prn_01j8x3n1b3c5d7e9f1g3h5j7k9";
pub const ROOT: &str = "root_01j8x3n1b3c5d7e9f1g3h5j7k9";
pub const FLOW_COMMAND: &str = "4b3a2c1d-0e9f-4a8b-9c7d-6e5f4a3b2c1d";
pub const CHILD_COMMAND: &str = "7c6b5a4d-3e2f-4a1b-8c9d-0e1f2a3b4c5d";
pub const CHILD_REVISION: &str = "cccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccc";
pub const FLOW: &str = "run_flow";
pub const BOOT: &str = "boot-1";
/// The continuous clock's reading at `NOW_MS`.
pub const CONTINUOUS: i64 = 5_000_000;
/// A flow's timeout in the tests that need one: an hour.
pub const TIMEOUT_MS: i64 = 3_600_000;

/// The flow's clock `offset_ms` after `NOW_MS`, in the first boot session.
pub fn clock(offset_ms: i64) -> FlowClock {
    FlowClock {
        boot: BOOT.to_owned(),
        continuous_ms: CONTINUOUS + offset_ms,
        wall_ms: NOW_MS + offset_ms,
    }
}

pub fn open(temp: &TempSupport) -> Store {
    Store::open(&temp.path, &Migrations::builtin(), &OPTIONS, temp.keys()).unwrap()
}

/// A store with the principal's row, one policy record a dispatch record names as the chain
/// head, and a revision of the child, which a flow's boundary captures.
pub fn prepared(name: &str) -> (TempSupport, Store) {
    let temp = TempSupport::new(name);
    let mut store = open(&temp);
    store
        .ensure_principal(&PrincipalRow {
            principal_id: PRINCIPAL.to_owned(),
            name: "local".to_owned(),
            kind: ClientKind::Cli,
            display_name: "Local".to_owned(),
            client_version: "test".to_owned(),
            claimed_info_json: "{}".to_owned(),
            key: [7; 32],
            created_at: NOW_MS,
        })
        .unwrap();
    store
        .append(
            Payload::RootRegistration(RootRegistration {
                name: "fixtures".to_owned(),
                path: "/tmp/fixtures".to_owned(),
                root_id: ROOT.to_owned(),
            }),
            NOW_MS,
        )
        .unwrap();
    store
        .observe_root(
            ROOT,
            &[],
            &[],
            &[NewRevision {
                command_id: CHILD_COMMAND.to_owned(),
                full_file_revision: CHILD_REVISION.to_owned(),
                origin: RevisionOrigin::External,
                written_by: None,
                first_observed_at: NOW_MS,
                source: b"child".to_vec(),
            }],
        )
        .unwrap();
    (temp, store)
}

/// A principal's request of a run of `command_id`, queued by its scope.
pub fn request_run(store: &mut Store, run_id: &str, command_id: &str) {
    request_run_at(store, run_id, command_id, NOW_MS);
}

/// [`request_run`], requested at `requested_at`.
pub fn request_run_at(store: &mut Store, run_id: &str, command_id: &str, requested_at: i64) {
    let outcome = store
        .request_run(
            &Request {
                principal_id: PRINCIPAL.to_owned(),
                request_id: format!("req-{run_id}"),
                op: "run.request".to_owned(),
                params_digest: "0".repeat(64),
                submitted_at: NOW_MS,
            },
            &NewRun {
                run_id: run_id.to_owned(),
                command_id: command_id.to_owned(),
                root_id: ROOT.to_owned(),
                path: format!("{command_id}.md"),
                name: "command".to_owned(),
                title: None,
                principal_id: PRINCIPAL.to_owned(),
                request_id: format!("req-{run_id}"),
                requested_at,
                full_file_revision: "1".repeat(64),
                executable_digest: "2".repeat(64),
                schema_digest: "3".repeat(64),
                inputs_json: "{}".to_owned(),
                flow: command_id == FLOW_COMMAND,
            },
            |_| RequestDecision::Queued,
            &mut overcoil_store::runs::never,
        )
        .unwrap();
    assert_eq!(
        outcome,
        RequestOutcome::Created {
            state: "queued".to_owned()
        }
    );
}

/// The dispatch record a scope lets through, over the prepared invocation of
/// `spec/policy/fixtures/invocations.json`.
pub fn scope_dispatch(at: i64) -> Dispatch {
    let manifest = Manifest::load("policy", "invocations").unwrap();
    let invocation = &manifest.document["invocations"]["report"];
    Dispatch {
        fingerprint: "f".repeat(64),
        decided_at: at,
        basis_json: invocation["basis"].to_string(),
        confirmation_id: None,
        invocation_json: invocation.to_string(),
    }
}

/// The flow's boundary dispatching it, with its capture of the child and its timeout.
pub fn flow_dispatch(at: i64) -> FlowDispatchDecision {
    FlowDispatchDecision::Dispatch(FlowDispatch {
        dispatch: scope_dispatch(at),
        captures: vec![overcoil_store::flows::Capture {
            command_id: CHILD_COMMAND.to_owned(),
            full_file_revision: CHILD_REVISION.to_owned(),
        }],
        sources: Vec::new(),
        timeout_ms: TIMEOUT_MS,
    })
}

/// A store whose flow's run `FLOW` is past its boundary and `running`.
pub fn running_flow(name: &str) -> (TempSupport, Store) {
    let (temp, mut store) = prepared(name);
    request_run(&mut store, FLOW, FLOW_COMMAND);
    assert_eq!(
        store
            .dispatch_flow(FLOW, &clock(0), |_| flow_dispatch(NOW_MS), &mut never)
            .unwrap(),
        DispatchOutcome::Dispatched
    );
    (temp, store)
}

/// A store whose flow's run `FLOW` is a flow case's: requested by a verification of the flow,
/// past its boundary and `running`.
pub fn running_flow_case(name: &str) -> (TempSupport, Store) {
    let (temp, mut store) = prepared(name);
    let outcome = store
        .request_verification(
            &Request {
                principal_id: PRINCIPAL.to_owned(),
                request_id: "req-verify".to_owned(),
                op: "verify.request".to_owned(),
                params_digest: "0".repeat(64),
                submitted_at: NOW_MS,
            },
            &NewVerification {
                verification_id: "ver_flow".to_owned(),
                command_id: FLOW_COMMAND.to_owned(),
                principal_id: PRINCIPAL.to_owned(),
                request_id: "req-verify".to_owned(),
                started_at: NOW_MS,
                full_file_revision: "1".repeat(64),
                executable_digest: "2".repeat(64),
                examples_revision: "6".repeat(64),
                proposal: false,
            },
            &[VerificationRun {
                run_id: FLOW.to_owned(),
                command_id: FLOW_COMMAND.to_owned(),
                root_id: ROOT.to_owned(),
                path: format!("{FLOW_COMMAND}.md"),
                name: "command".to_owned(),
                title: None,
                case: "case".to_owned(),
                repetition: 1,
                full_file_revision: "1".repeat(64),
                executable_digest: "2".repeat(64),
                schema_digest: "3".repeat(64),
                inputs_json: "{}".to_owned(),
                flow: true,
            }],
            |_, _| RequestDecision::Queued,
        )
        .unwrap();
    assert_eq!(
        outcome,
        VerificationOutcome::Created {
            states: vec!["queued".to_owned()],
            rejection_json: None,
        }
    );
    assert_eq!(
        store
            .dispatch_flow(FLOW, &clock(0), |_| flow_dispatch(NOW_MS), &mut never)
            .unwrap(),
        DispatchOutcome::Dispatched
    );
    (temp, store)
}

pub fn instance(step: &str) -> Instance {
    Instance::new(FLOW, step, &[])
}

/// Begins one instance of `step` of the flow `FLOW` as `begin` says.
pub fn begin(store: &mut Store, step: &str, items: &[u16], begin: Begin) {
    assert!(
        store
            .begin_step(
                FLOW,
                &[NewInstance {
                    step: step.to_owned(),
                    items: items.to_vec(),
                    begin,
                }],
                &[],
                &clock(0),
                &mut never,
            )
            .unwrap()
    );
}

/// The step run `run_id` of the child, requested at `NOW_MS`.
pub fn step_run(run_id: &str) -> NewStepRun {
    NewStepRun {
        run_id: run_id.to_owned(),
        command_id: CHILD_COMMAND.to_owned(),
        root_id: ROOT.to_owned(),
        path: "child.md".to_owned(),
        name: "child".to_owned(),
        title: None,
        requested_at: NOW_MS,
        full_file_revision: CHILD_REVISION.to_owned(),
        executable_digest: "4".repeat(64),
        schema_digest: "5".repeat(64),
        inputs_json: r#"{"token":"[sensitive]"}"#.to_owned(),
        flow: false,
    }
}

pub fn claim_of(instance: &Instance, run_id: &str) -> StepClaim {
    StepClaim {
        instance: instance.clone(),
        run: step_run(run_id),
        retry: false,
        poll: false,
        enclosing: vec![],
    }
}

/// Claims a step run of `instance`, which the gates queue, stopping where `crash` says.
pub fn claim(
    store: &mut Store,
    instance: &Instance,
    run_id: &str,
    crash: &mut dyn FnMut(overcoil_store::flows::FlowPoint) -> bool,
) -> Result<ClaimOutcome, StoreError> {
    store.claim_step(
        &claim_of(instance, run_id),
        |_| RequestDecision::Queued,
        crash,
    )
}

/// Dispatches the queued step run, or the poll's queued attempt, under its scope.
pub fn dispatch_step(store: &mut Store, run_id: &str) -> DispatchOutcome {
    store
        .dispatch_step(
            run_id,
            NOW_MS + 1_000,
            |_| StepDispatchDecision::Dispatch(scope_dispatch(NOW_MS + 1_000)),
            &mut never,
        )
        .unwrap()
}

/// The started transaction for the run's process.
pub fn start(store: &mut Store, run_id: &str, process_id: i64) {
    assert!(
        store
            .run_started(
                run_id,
                &Started {
                    started_at: NOW_MS + 1_500,
                    process_id,
                    process_started_at: NOW_MS + 1_400,
                    bash_version: None,
                    state_started_empty: None,
                    accepted_exit_codes: &[0],
                    flow_clock: None,
                },
                &mut overcoil_store::runs::never,
            )
            .unwrap()
    );
}

/// Takes `instance`'s first step run to `running`.
pub fn running_step(store: &mut Store, instance: &Instance, run_id: &str) {
    claim(store, instance, run_id, &mut never).unwrap();
    assert_eq!(dispatch_step(store, run_id), DispatchOutcome::Dispatched);
    start(store, run_id, 4242);
}

/// The finish of a process that exited 0 with a valid result.
pub fn succeeded(ended_at: i64) -> Finish {
    Finish {
        state: "succeeded".to_owned(),
        ended_at,
        exit_code: Some(0),
        signal: None,
        spawn_error: None,
        duration_ms: Some(1_000),
        stdout: None,
        stderr: None,
        result_file: Some("valid".to_owned()),
        result_status: Some("complete".to_owned()),
        result: Some(ResultRecord {
            result_json: r#"{"overcoil_result":1,"status":"complete"}"#.to_owned(),
            diagnostics_json: "[]".to_owned(),
            read_at: ended_at,
        }),
        rejection_json: None,
        artifacts: Vec::new(),
        metadata_only: false,
        outputs_accepted: None,
        reported: None,
    }
}

/// The flow result the tests compose, with the state it is composed for.
pub fn composed(state: &str) -> ComposedFlow {
    ComposedFlow {
        result_json: json!({"overcoil_flow_result": 1, "state": state}).to_string(),
        result_status: None,
        outputs_accepted: None,
        continued_past_failure: false,
        kept: Vec::new(),
        kept_flows: Vec::new(),
    }
}

/// The rows an instance sits in when its flow has no scope: a fan-out's row as a whole, one
/// index above an item.
pub fn no_scopes(instance: &Instance) -> Vec<Instance> {
    instance
        .items
        .split_last()
        .map(|(_, whole)| Instance::new(&instance.flow_run_id, &instance.step, whole))
        .into_iter()
        .collect()
}

/// Whether an instance is a service's when its flow has no scope: never.
pub fn no_services(_: &Instance) -> bool {
    false
}

/// The recover transaction with the flow's clock `offset_ms` after `NOW_MS` in `boot`, composing
/// each flow it ends with [`composed`], for flows with no scope.
pub fn recover_in(store: &mut Store, boot: &str, offset_ms: i64) -> Recovered {
    let mut compose = |ending: &overcoil_store::flows::EndingFlow| composed(&ending.state);
    let mut recovery = FlowRecovery {
        clock: FlowClock {
            boot: boot.to_owned(),
            ..clock(offset_ms)
        },
        enclosing: &mut no_scopes,
        service: &mut no_services,
        compose: &mut compose,
    };
    store
        .recover_with(NOW_MS + offset_ms, Some(&mut recovery), &mut |_| false)
        .unwrap()
}

/// The recover transaction in the same boot session, `offset_ms` after `NOW_MS`.
pub fn recover(store: &mut Store, offset_ms: i64) -> Recovered {
    recover_in(store, BOOT, offset_ms)
}

pub fn state(store: &Store, run_id: &str) -> String {
    store.run(run_id).unwrap().unwrap().state
}

pub fn row(store: &Store, instance: &Instance) -> InstanceRow {
    store.flow_instance(instance).unwrap().unwrap()
}

/// The `stopped_by` a step run's parentage records.
pub fn stopped_by(store: &Store, run_id: &str) -> Option<String> {
    store
        .step_parent(run_id)
        .unwrap()
        .unwrap()
        .stopped_by
        .map(|by| by.as_str().to_owned())
}

/// Whether a transaction stopped at exactly `point`.
pub fn stopped_at<T: std::fmt::Debug>(
    result: Result<T, StoreError>,
    point: overcoil_store::flows::FlowPoint,
) {
    match result {
        Err(StoreError::FlowCrashed(at)) => assert_eq!(at, point),
        other => panic!("expected a stop at {}, got {other:?}", point.as_str()),
    }
}

/// The flows' runs whose step changes lead `changes`, in order, asserting that none follows
/// another kind of change.
pub fn steps_noted(changes: &[RunChange]) -> Vec<&str> {
    let noted: Vec<&str> = changes
        .iter()
        .map_while(|change| match change {
            RunChange::Steps { flow_run_id } => Some(flow_run_id.as_str()),
            _ => None,
        })
        .collect();
    assert!(
        !changes[noted.len()..]
            .iter()
            .any(|change| matches!(change, RunChange::Steps { .. })),
        "{changes:?}"
    );
    noted
}

/// Runs the flow transaction `transaction` and answers what it returned, asserting that what it
/// committed recorded the step changes of the flows' runs `flows`, each once, in that order and
/// before any other change.
pub fn noting<T>(
    store: &mut Store,
    flows: &[&str],
    transaction: impl FnOnce(&mut Store) -> T,
) -> T {
    store.take_run_changes();
    let value = transaction(store);
    let changes = store.take_run_changes();
    assert_eq!(steps_noted(&changes), flows, "{changes:?}");
    value
}
