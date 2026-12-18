//! The one connection the app holds: a session on the approval endpoint that serves both roles
//! the core needs, the [`ProtocolClient`] every screen reads through and the [`ApprovalChannel`]
//! human decisions leave through (`spec/protocol/transport.md`: the app connects only to the
//! approval endpoint, which serves it every operation plus the human decisions).
//!
//! The connection is made on the first call and again after it breaks, so a runtime that is
//! off at startup shows the repair banner and a runtime that comes back is used without a
//! restart. A refusal keeps the session; a transport failure or the runtime's rejection of this
//! process drops it, and the next call tries afresh.

use std::collections::BTreeMap;
use std::sync::{Arc, Mutex};

use serde_json::{Map, Value};

use overcoil_protocol::decisions::{
    AdmissionDecision, AdmissionForecastParams, AdmissionForecastResult, CapabilityDecision,
    DECISION_ARTIFACT, DECISION_GRANT_CAPABILITY, DECISION_PROFILE_DELETE, DECISION_PROFILE_SAVE,
    DECISION_REGISTER_ROOT, DECISION_RETENTION, DECISION_SECRET_ADD, DECISION_SECRET_IMPORT,
    DECISION_STATE_RESET, DecisionAnswerWaitParams, DecisionAnswerWaitResult,
    DecisionChallengeParams, DecisionChallengeResult, DecisionConfirmRunParams,
    DecisionConfirmRunResult, DecisionDeclineRequestParams, DecisionDismissOfferResult,
    DecisionRecoverResult, DecisionRegisterRootResult, DecisionTakeOfferResult, EnrollmentDecision,
    PendingEnrollment, PendingRequest, RecoveryDecision, RootDecision, RunPendingResult,
    SecretAddChallenge, SecretDecision, SettingChange,
};
use overcoil_protocol::decisions::{
    ArchiveCommandDecision, DecisionSkipCleanupResult, DecisionWriteRepairFileResult,
    DisableCommandDecision, RemoveRootDecision, RestoreCommandDecision, RevokeClientDecision,
};
use overcoil_protocol::envelope::{Event, ProtocolError};

/// The operation that opens a subscription to change events.
const EVENTS_WATCH: &str = "events.watch";
use overcoil_protocol::ops::{
    ClientEnrollBeginParams, ClientEnrollBeginResult, ClientRequestKind, Notifications,
    OperationName,
};
use overcoil_protocol::presence::PresenceAssertion;

use crate::client::session::CLIENT_VERSION;
use crate::client::{self, Paths, ProtocolClient, TransportError};
use crate::core::{
    Admission, ApprovalChannel, CapabilityChoice, ChannelError, Decision, DecisionOutcome,
    EnrollClient, LifecycleDecision, Reapproval, Rejection, RequestAnswer, RootChallenge,
    SecretInput, SettingsDecision,
};
use overcoil_protocol::decisions::{
    DecisionSettingsParams, SettingsAnswer, SettingsPage, SettingsPageChoice,
};

use super::{ApprovalClient, ClientError, UnavailableReason};

/// A lazily connected session on the approval endpoint.
#[derive(Debug)]
pub struct Connection {
    paths: Paths,
    uid: u32,
    client: Option<ApprovalClient>,
    /// The last `events.watch` the runtime accepted, which a new session subscribes to again:
    /// a subscription ends with the session that opened it.
    watching: Option<Value>,
    /// How many sessions the connection has opened.
    sessions: u64,
}

impl Connection {
    /// A connection that will reach `<support>/run/approval.sock` as the given user.
    pub fn new(paths: Paths, uid: u32) -> Self {
        Self {
            paths,
            uid,
            client: None,
            watching: None,
            sessions: 0,
        }
    }

    /// Whether a session is open right now.
    pub fn is_connected(&self) -> bool {
        self.client.is_some()
    }

    /// Drops the session, so the next call connects afresh. The subscription it held is asked
    /// for again on the new one.
    pub fn disconnect(&mut self) {
        self.client = None;
    }

    fn client(&mut self) -> Result<&mut ApprovalClient, ClientError> {
        if self.client.is_none() {
            let socket = self.paths.approval_socket();
            let mut client = ApprovalClient::connect(&socket, self.uid, CLIENT_VERSION)?;
            self.sessions += 1;
            if let Some(params) = self.watching.clone() {
                // A refusal leaves the new session without the subscription; the next
                // `events.watch` the core sends tries again.
                if client.call(EVENTS_WATCH, params).is_err() {
                    self.watching = None;
                }
            }
            self.client = Some(client);
        }
        match self.client.as_mut() {
            Some(client) => Ok(client),
            None => Err(ClientError::Unavailable(
                UnavailableReason::ConnectionClosed,
            )),
        }
    }

    /// Sends one operation over the session, connecting first when there is none.
    pub fn call(
        &mut self,
        op: &str,
        params: Value,
        request_id: Option<String>,
    ) -> Result<Map<String, Value>, ClientError> {
        let watch = (op == EVENTS_WATCH).then(|| params.clone());
        let outcome = self
            .exchange(|client| client.call_with_request_id(op, params.clone(), request_id.clone()));
        if outcome.is_ok() && watch.is_some() {
            self.watching = watch;
        }
        outcome
    }

    /// How many sessions the connection has opened, each a session's subscriptions ended with.
    pub fn sessions(&self) -> u64 {
        self.sessions
    }

    /// Takes the events the session's subscriptions delivered so far, oldest first.
    pub fn take_events(&mut self) -> Vec<Event> {
        self.client
            .as_mut()
            .map(ApprovalClient::take_events)
            .unwrap_or_default()
    }

    /// `decision.challenge` over the session, for the decision the parameters name.
    pub fn challenge(
        &mut self,
        params: &DecisionChallengeParams,
    ) -> Result<DecisionChallengeResult, ClientError> {
        self.exchange(|client| client.challenge_for(params))
    }

    /// `decision.admit` over the session, returning the record's sequence number.
    pub fn admit(
        &mut self,
        decision: &AdmissionDecision,
        presence: Option<PresenceAssertion>,
    ) -> Result<u64, ClientError> {
        self.exchange(|client| client.admit(decision, presence.clone()))
            .map(|result| result.seq)
    }

    /// `decision.reject` over the session.
    pub fn reject(&mut self, command_id: &str, note: &str) -> Result<(), ClientError> {
        self.exchange(|client| client.reject(command_id, note))
            .map(|_| ())
    }

    /// Runs one exchange of the approval client over the session, connecting first when there
    /// is none, and drops the session when the exchange leaves it unusable.
    ///
    /// A session the runtime ended while it was idle, as a restart does, is found only by the
    /// next exchange. When that exchange wrote no request in full and the client reports
    /// [`ClientError::Unsent`], the runtime never read anything of it, so the exchange runs once
    /// more, unchanged, on a new session, and the new runtime's answer is the answer: a presence
    /// challenge the earlier runtime issued is `unknown_challenge` there. Nothing is sent again
    /// once a request was written, once any of a response was read, or after a wait for an
    /// answer ran out.
    pub fn exchange<T>(
        &mut self,
        mut f: impl FnMut(&mut ApprovalClient) -> Result<T, ClientError>,
    ) -> Result<T, ClientError> {
        let (mut outcome, unsent) = self.attempt(&mut f);
        if unsent {
            self.client = None;
            (outcome, _) = self.attempt(&mut f);
        }
        self.forget_if_broken(&outcome);
        outcome
    }

    /// One attempt at an exchange, and whether it ended [`ClientError::Unsent`] with no request
    /// of it written in full.
    fn attempt<T>(
        &mut self,
        f: &mut impl FnMut(&mut ApprovalClient) -> Result<T, ClientError>,
    ) -> (Result<T, ClientError>, bool) {
        let client = match self.client() {
            Ok(client) => client,
            Err(error) => return (Err(error), false),
        };
        let before = client.requests_written();
        let outcome = f(client);
        let unsent =
            matches!(outcome, Err(ClientError::Unsent)) && client.requests_written() == before;
        (outcome, unsent)
    }

    /// `decision.recover` over the session.
    pub fn recover(
        &mut self,
        decision: RecoveryDecision,
        presence: Option<PresenceAssertion>,
    ) -> Result<DecisionRecoverResult, ClientError> {
        self.exchange(|client| client.recover(decision, presence.clone()))
    }

    /// `run.pending` over the session.
    pub fn pending(&mut self) -> Result<RunPendingResult, ClientError> {
        self.exchange(ApprovalClient::pending)
    }

    /// `decision.confirm_run` over the session.
    pub fn confirm_run(
        &mut self,
        answer: &DecisionConfirmRunParams,
    ) -> Result<DecisionConfirmRunResult, ClientError> {
        self.exchange(|client| client.confirm_run(answer))
    }

    /// Drops the session after an error that leaves it unusable, so the next call reconnects.
    fn forget_if_broken<T>(&mut self, outcome: &Result<T, ClientError>) {
        if matches!(
            outcome,
            Err(ClientError::Unavailable(_)
                | ClientError::Rejected
                | ClientError::Malformed(_)
                | ClientError::Io(_)
                | ClientError::Unsent)
        ) {
            self.client = None;
        }
    }
}

/// The error object the core shows when the runtime refused this process on the approval
/// endpoint.
fn rejection_error(error: &ClientError) -> ProtocolError {
    ProtocolError {
        code: "approval_channel_rejected".to_owned(),
        message: error.to_string(),
        field: None,
        spans: Vec::new(),
        diagnostics: Vec::new(),
        retryable: false,
        next_step: None,
        details: Map::new(),
    }
}

/// The protocol client's error for an approval-channel failure, with the reasons the
/// transport contract lists kept intact.
fn client_error(op: &str, error: ClientError) -> client::ClientError {
    match error {
        ClientError::Unavailable(reason) => client::ClientError::Transport(match reason {
            UnavailableReason::SocketPathTooLong => TransportError::SocketPathTooLong,
            UnavailableReason::SocketMissing => TransportError::SocketMissing,
            UnavailableReason::SocketUntrusted => TransportError::SocketUntrusted,
            UnavailableReason::ConnectionRefused => TransportError::ConnectionRefused,
            UnavailableReason::HandshakeTimeout => TransportError::HandshakeTimeout,
            UnavailableReason::ConnectionClosed => TransportError::ConnectionClosed,
        }),
        ClientError::Rejected => {
            client::ClientError::Refused(Box::new(rejection_error(&ClientError::Rejected)))
        }
        ClientError::Protocol(error) => client::ClientError::Refused(error),
        ClientError::Malformed(reason) => client::ClientError::Malformed {
            op: op.to_owned(),
            reason,
        },
        ClientError::Io(error) => {
            client::ClientError::Transport(TransportError::Io(error.to_string()))
        }
        ClientError::Unsent => {
            client::ClientError::Transport(TransportError::Io(ClientError::Unsent.to_string()))
        }
    }
}

/// The channel's error for an approval-channel failure.
fn channel_error(error: ClientError) -> ChannelError {
    match error {
        ClientError::Protocol(error) => ChannelError::Refused(error),
        other => ChannelError::Unavailable(other.to_string()),
    }
}

fn object<T: serde::Serialize>(value: &T) -> Result<Map<String, Value>, ChannelError> {
    match serde_json::to_value(value) {
        Ok(Value::Object(object)) => Ok(object),
        Ok(other) => Err(ChannelError::Encoding(format!("{other} is not an object"))),
        Err(error) => Err(ChannelError::Encoding(error.to_string())),
    }
}

/// The wire form of an admission, with the members the runtime fills left to it.
pub fn admission_decision(admission: &Admission) -> Result<AdmissionDecision, ChannelError> {
    let scope = admission.scope.as_ref().map(object).transpose()?;
    Ok(AdmissionDecision {
        command_id: admission.command_id.clone(),
        executable_digest: admission.executable_digest.clone(),
        schema_digest: admission.schema_digest.clone(),
        policy: admission.policy,
        scope,
        target: None,
        profiles: admission
            .profiles
            .iter()
            .map(object)
            .collect::<Result<_, _>>()?,
        secret_grants: admission
            .secret_grants
            .iter()
            .map(object)
            .collect::<Result<_, _>>()?,
        examples_override: admission.examples_override,
        children: admission
            .flow
            .as_ref()
            .map(|flow| flow.children.iter().map(object).collect::<Result<_, _>>())
            .transpose()?,
        step_grants: admission.flow.as_ref().map(|flow| flow.step_grants.clone()),
        approve_children: admission
            .flow
            .as_ref()
            .map(|flow| flow.approve_children.clone())
            .unwrap_or_default(),
        reacknowledge: admission.reacknowledge.clone(),
    })
}

/// A re-approval's first command, which goes as `decision`, and the rest, which go as `readmit`.
fn split_step(
    reapproval: &Reapproval,
) -> Result<(AdmissionDecision, Vec<AdmissionDecision>), ChannelError> {
    let mut commands = reapproval.commands.iter().cloned();
    let first = commands
        .next()
        .ok_or_else(|| ChannelError::Encoding("a re-approval names no command".to_owned()))?;
    Ok((first, commands.collect()))
}

/// The wire form of a client's enrollment.
pub fn enrollment_decision(enroll: &EnrollClient) -> EnrollmentDecision {
    EnrollmentDecision {
        enrollment_id: enroll.enrollment_id.clone(),
        name: enroll.name.clone(),
        capabilities: enroll.capabilities.clone(),
        writable_roots: enroll.writable_roots.clone(),
        grants: enroll.grants.clone(),
    }
}

/// The wire form of a capability granted apart, as the decision and its challenge carry it.
pub fn capability_decision(choice: &CapabilityChoice) -> CapabilityDecision {
    CapabilityDecision {
        principal_id: choice.principal_id.clone(),
        capability: choice.capability,
    }
}

/// The outcome of a decision that appends no record.
fn no_record() -> DecisionOutcome {
    DecisionOutcome {
        seq: None,
        needs_acknowledgment: Vec::new(),
        carried: None,
        verification_id: None,
        failures: Vec::new(),
    }
}

/// The challenge for a client's request: its decision named in the member its kind's operation
/// takes it as. An artifact's and a state reset's need none.
fn request_challenge(answer: &RequestAnswer) -> Result<DecisionChallengeParams, ChannelError> {
    let decision = Value::Object(answer.decision.clone());
    let wire = |error: serde_json::Error| ChannelError::Encoding(error.to_string());
    Ok(match answer.kind {
        ClientRequestKind::ProfileSave => {
            DecisionChallengeParams::profile_save(serde_json::from_value(decision).map_err(wire)?)
        }
        ClientRequestKind::ProfileDelete => {
            DecisionChallengeParams::profile_delete(serde_json::from_value(decision).map_err(wire)?)
        }
        ClientRequestKind::GrantCapability => DecisionChallengeParams::grant_capability(
            serde_json::from_value(decision).map_err(wire)?,
        ),
        ClientRequestKind::RegisterRoot => DecisionChallengeParams {
            register_root: Some(serde_json::from_value(decision).map_err(wire)?),
            ..DecisionChallengeParams::default()
        },
        ClientRequestKind::Retention => DecisionChallengeParams {
            retention: Some(serde_json::from_value(decision).map_err(wire)?),
            ..DecisionChallengeParams::default()
        },
        ClientRequestKind::SecretImport => DecisionChallengeParams::secret_import(
            answer.request_id.clone(),
            serde_json::from_value(decision).map_err(wire)?,
        ),
        ClientRequestKind::SecretAdd => DecisionChallengeParams {
            secret_add: Some(SecretAddChallenge {
                request_id: answer.request_id.clone(),
                decision: serde_json::from_value(decision).map_err(wire)?,
            }),
            ..DecisionChallengeParams::default()
        },
        ClientRequestKind::Artifact | ClientRequestKind::StateReset => {
            return Err(ChannelError::Encoding(
                "this decision needs no presence challenge".to_owned(),
            ));
        }
    })
}

/// The operation that answers a client's request and its parameters: the decision the request
/// holds, unchanged, with the request's ID and the assertion.
fn request_params(
    answer: &RequestAnswer,
    assertion: Option<&PresenceAssertion>,
) -> Result<(&'static str, Map<String, Value>), ChannelError> {
    let presence = match assertion {
        Some(assertion) => serde_json::to_value(assertion)
            .map_err(|error| ChannelError::Encoding(error.to_string()))?,
        None => Value::Null,
    };
    let mut params = Map::new();
    let op = match answer.kind {
        ClientRequestKind::ProfileSave => DECISION_PROFILE_SAVE,
        ClientRequestKind::ProfileDelete => DECISION_PROFILE_DELETE,
        ClientRequestKind::GrantCapability => DECISION_GRANT_CAPABILITY,
        ClientRequestKind::Artifact => DECISION_ARTIFACT,
        ClientRequestKind::StateReset => DECISION_STATE_RESET,
        ClientRequestKind::RegisterRoot => DECISION_REGISTER_ROOT,
        ClientRequestKind::Retention => DECISION_RETENTION,
        ClientRequestKind::SecretImport => DECISION_SECRET_IMPORT,
        ClientRequestKind::SecretAdd => DECISION_SECRET_ADD,
    };
    match answer.kind {
        // These take the decision as their own parameters.
        ClientRequestKind::Artifact | ClientRequestKind::StateReset => {
            params.extend(answer.decision.clone());
        }
        // A folder's registration names the root ID its challenge drew, and writes neither the
        // example nor the settings file, which only setup asks for.
        ClientRequestKind::RegisterRoot => {
            let root_id = answer.root_id.clone().ok_or_else(|| {
                ChannelError::Encoding("the folder's registration has no root ID".to_owned())
            })?;
            params.insert("root_id".to_owned(), Value::String(root_id));
            params.insert(
                "decision".to_owned(),
                Value::Object(answer.decision.clone()),
            );
            params.insert("example".to_owned(), Value::Bool(false));
            params.insert("presence".to_owned(), presence);
        }
        _ => {
            params.insert(
                "decision".to_owned(),
                Value::Object(answer.decision.clone()),
            );
            params.insert("presence".to_owned(), presence);
        }
    }
    params.insert(
        "request_id".to_owned(),
        Value::String(answer.request_id.clone()),
    );
    Ok((op, params))
}

/// One [`Connection`] shared by the two roles the core holds. Cloning shares the session.
#[derive(Debug, Clone)]
pub struct SharedConnection(Arc<Mutex<Connection>>);

impl SharedConnection {
    pub fn new(paths: Paths, uid: u32) -> Self {
        Self(Arc::new(Mutex::new(Connection::new(paths, uid))))
    }

    /// Runs `f` on the connection. After a panic elsewhere poisoned the lock, the connection is
    /// taken without its session, which the next call opens again.
    pub fn with<T>(&self, f: impl FnOnce(&mut Connection) -> T) -> T {
        // A panic during an exchange may have left half a frame unread, so the session the
        // poisoned lock holds is dropped and the next call connects afresh.
        let mut guard = crate::core::waits::lock_recovering(&self.0, Connection::disconnect);
        f(&mut guard)
    }
}

impl ProtocolClient for SharedConnection {
    fn call(
        &mut self,
        op: OperationName,
        params: Map<String, Value>,
        request_id: Option<String>,
    ) -> Result<Map<String, Value>, client::ClientError> {
        self.with(|connection| connection.call(op.as_str(), Value::Object(params), request_id))
            .map_err(|error| client_error(op.as_str(), error))
    }

    fn take_events(&mut self) -> Vec<Event> {
        self.with(Connection::take_events)
    }

    fn sessions(&self) -> u64 {
        self.with(|connection| connection.sessions())
    }
}

impl ApprovalChannel for SharedConnection {
    fn challenge(&mut self, decision: &Decision) -> Result<DecisionChallengeResult, ChannelError> {
        let params = match decision {
            Decision::Admission(admission) => {
                DecisionChallengeParams::admission(admission_decision(admission)?)
            }
            Decision::EnrollClient(enroll) => {
                DecisionChallengeParams::enroll_client(enrollment_decision(enroll))
            }
            Decision::Recovery(recovery) => DecisionChallengeParams::recover(RecoveryDecision {
                resolution: recovery.resolution,
            }),
            Decision::Schedule(choice) => DecisionChallengeParams::schedule(choice.clone()),
            Decision::Reapproval(reapproval) => {
                let (first, rest) = split_step(reapproval)?;
                DecisionChallengeParams::readmission(first, rest)
            }
            Decision::GrantCapability(choice) => {
                DecisionChallengeParams::grant_capability(capability_decision(choice))
            }
            Decision::SecretSet(secret) => DecisionChallengeParams {
                secret_set: Some(SecretDecision {
                    slot: secret.slot.clone(),
                }),
                ..DecisionChallengeParams::default()
            },
            Decision::SecretRemove(secret) => DecisionChallengeParams {
                secret_remove: Some(SecretDecision {
                    slot: secret.slot.clone(),
                }),
                ..DecisionChallengeParams::default()
            },
            Decision::ConfirmRun(choice) => DecisionChallengeParams {
                confirm_run: Some(choice.clone()),
                ..DecisionChallengeParams::default()
            },
            Decision::AnswerRequest(answer) => request_challenge(answer)?,
            Decision::SetButtons(decision) => DecisionChallengeParams {
                set_buttons: Some(decision.clone()),
                ..DecisionChallengeParams::default()
            },
            Decision::SetScheduleTiming(decision) => {
                DecisionChallengeParams::set_schedule_timing(decision.clone())
            }
            Decision::Settings(SettingsDecision {
                page_id,
                answer: SettingsAnswer::Approve,
            }) => DecisionChallengeParams {
                settings: Some(SettingsPageChoice {
                    page_id: page_id.clone(),
                }),
                ..DecisionChallengeParams::default()
            },
            // Enabling a command and restoring one carry presence by default; disabling and
            // archiving when the settings file asks it; the other lifecycle changes never.
            Decision::Lifecycle(LifecycleDecision::Disable {
                command_id,
                disabled,
            }) => DecisionChallengeParams {
                disable_command: Some(DisableCommandDecision {
                    command_id: command_id.clone(),
                    disabled: *disabled,
                }),
                ..DecisionChallengeParams::default()
            },
            Decision::Lifecycle(LifecycleDecision::Archive {
                command_id,
                full_file_revision,
            }) => DecisionChallengeParams {
                archive_command: Some(ArchiveCommandDecision {
                    command_id: command_id.clone(),
                    full_file_revision: full_file_revision.clone(),
                }),
                ..DecisionChallengeParams::default()
            },
            Decision::RevokeClient(revoke) => DecisionChallengeParams {
                revoke_client: Some(RevokeClientDecision {
                    principal_id: revoke.principal_id.clone(),
                    running_flows: revoke.running_flows,
                }),
                ..DecisionChallengeParams::default()
            },
            Decision::WithdrawCapability(choice) => DecisionChallengeParams {
                withdraw_capability: Some(capability_decision(choice)),
                ..DecisionChallengeParams::default()
            },
            Decision::RemoveRoot(root) => DecisionChallengeParams {
                remove_root: Some(RemoveRootDecision {
                    root_id: root.root_id.clone(),
                }),
                ..DecisionChallengeParams::default()
            },
            Decision::AnswerWait(answer) => DecisionChallengeParams {
                answer_wait: Some(answer.clone()),
                ..DecisionChallengeParams::default()
            },
            Decision::TakeOffer(offer) => DecisionChallengeParams {
                take_offer: Some(offer.clone()),
                ..DecisionChallengeParams::default()
            },
            Decision::SkipCleanup(cleanup) => DecisionChallengeParams {
                skip_cleanup: Some(cleanup.clone()),
                ..DecisionChallengeParams::default()
            },
            Decision::Lifecycle(LifecycleDecision::Restore { command_id }) => {
                DecisionChallengeParams {
                    restore_command: Some(RestoreCommandDecision {
                        command_id: command_id.clone(),
                    }),
                    ..DecisionChallengeParams::default()
                }
            }
            Decision::Rejection(_)
            | Decision::DeclineRequest(_)
            | Decision::Settings(_)
            | Decision::RejectClient(_)
            | Decision::Lifecycle(_) => {
                return Err(ChannelError::Encoding(
                    "this decision needs no presence challenge".to_owned(),
                ));
            }
        };
        self.with(|connection| connection.challenge(&params))
            .map_err(channel_error)
    }

    fn send(
        &mut self,
        decision: &Decision,
        assertion: Option<&PresenceAssertion>,
    ) -> Result<DecisionOutcome, ChannelError> {
        match decision {
            Decision::Admission(admission) => {
                let wire = admission_decision(admission)?;
                let seq = self
                    .with(|connection| connection.admit(&wire, assertion.cloned()))
                    .map_err(channel_error)?;
                Ok(DecisionOutcome {
                    seq: Some(seq),
                    needs_acknowledgment: Vec::new(),
                    carried: None,
                    verification_id: None,
                    failures: Vec::new(),
                })
            }
            Decision::Rejection(Rejection {
                command_id, note, ..
            }) => {
                self.with(|connection| connection.reject(command_id, note))
                    .map_err(channel_error)?;
                Ok(DecisionOutcome {
                    seq: None,
                    needs_acknowledgment: Vec::new(),
                    carried: None,
                    verification_id: None,
                    failures: Vec::new(),
                })
            }
            Decision::EnrollClient(enroll) => {
                let wire = enrollment_decision(enroll);
                let result = self
                    .with(|connection| {
                        connection
                            .exchange(|client| client.enroll_client(&wire, assertion.cloned()))
                    })
                    .map_err(channel_error)?;
                Ok(DecisionOutcome {
                    seq: Some(result.seq),
                    needs_acknowledgment: Vec::new(),
                    carried: None,
                    verification_id: None,
                    failures: Vec::new(),
                })
            }
            Decision::RejectClient(reject) => {
                self.with(|connection| {
                    connection.exchange(|client| {
                        client.reject_client(&reject.enrollment_id, reject.note.as_deref())
                    })
                })
                .map_err(channel_error)?;
                Ok(DecisionOutcome {
                    seq: None,
                    needs_acknowledgment: Vec::new(),
                    carried: None,
                    verification_id: None,
                    failures: Vec::new(),
                })
            }
            Decision::RevokeClient(revoke) => {
                let result = self
                    .with(|connection| {
                        connection.exchange(|client| {
                            client.revoke_client(
                                &revoke.principal_id,
                                revoke.running_flows,
                                assertion.cloned(),
                            )
                        })
                    })
                    .map_err(channel_error)?;
                Ok(DecisionOutcome {
                    seq: Some(result.seq),
                    needs_acknowledgment: Vec::new(),
                    carried: None,
                    verification_id: None,
                    failures: Vec::new(),
                })
            }
            Decision::GrantCapability(choice) => {
                let wire = capability_decision(choice);
                let result = self
                    .with(|connection| {
                        connection
                            .exchange(|client| client.grant_capability(&wire, assertion.cloned()))
                    })
                    .map_err(channel_error)?;
                Ok(DecisionOutcome {
                    seq: Some(result.seq),
                    needs_acknowledgment: Vec::new(),
                    carried: None,
                    verification_id: None,
                    failures: Vec::new(),
                })
            }
            Decision::WithdrawCapability(choice) => {
                let result = self
                    .with(|connection| {
                        connection.exchange(|client| {
                            client.withdraw_capability(
                                &choice.principal_id,
                                choice.capability,
                                assertion.cloned(),
                            )
                        })
                    })
                    .map_err(channel_error)?;
                Ok(DecisionOutcome {
                    seq: Some(result.seq),
                    needs_acknowledgment: Vec::new(),
                    carried: None,
                    verification_id: None,
                    failures: Vec::new(),
                })
            }
            Decision::Lifecycle(change) => {
                let seq = self
                    .with(|connection| {
                        connection.exchange(|client| match change {
                            LifecycleDecision::Disable {
                                command_id,
                                disabled,
                            } => client
                                .disable_command(command_id, *disabled, assertion.cloned())
                                .map(|result| Some(result.seq)),
                            LifecycleDecision::Settings {
                                command_id,
                                allow_parallel_runs,
                            } => client
                                .command_settings(command_id, *allow_parallel_runs)
                                .map(|result| Some(result.seq)),
                            LifecycleDecision::RevokeApproval { command_id } => client
                                .revoke_admission(command_id)
                                .map(|result| Some(result.seq)),
                            LifecycleDecision::Archive {
                                command_id,
                                full_file_revision,
                            } => client
                                .archive_command(command_id, full_file_revision, assertion.cloned())
                                .map(|result| result.seq),
                            LifecycleDecision::Restore { command_id } => client
                                .restore_command(command_id, assertion.cloned())
                                .map(|_| None),
                        })
                    })
                    .map_err(channel_error)?;
                Ok(DecisionOutcome {
                    seq,
                    needs_acknowledgment: Vec::new(),
                    carried: None,
                    verification_id: None,
                    failures: Vec::new(),
                })
            }
            Decision::SecretSet(_)
            | Decision::ConfirmRun(_)
            | Decision::AnswerWait(_)
            | Decision::TakeOffer(_)
            | Decision::SkipCleanup(_) => Err(ChannelError::Encoding(
                "this decision travels with its own operation, not as a decision".to_owned(),
            )),
            Decision::SetButtons(decision) => {
                let result = self
                    .with(|connection| {
                        connection
                            .exchange(|client| client.set_buttons(decision, assertion.cloned()))
                    })
                    .map_err(channel_error)?;
                Ok(DecisionOutcome {
                    seq: result.seq,
                    needs_acknowledgment: Vec::new(),
                    carried: None,
                    verification_id: None,
                    failures: Vec::new(),
                })
            }
            Decision::SetScheduleTiming(decision) => {
                let result = self
                    .with(|connection| {
                        connection.exchange(|client| {
                            client.set_schedule_timing(decision, assertion.cloned())
                        })
                    })
                    .map_err(channel_error)?;
                Ok(DecisionOutcome {
                    seq: Some(result.seq),
                    needs_acknowledgment: Vec::new(),
                    carried: None,
                    verification_id: None,
                    failures: Vec::new(),
                })
            }
            Decision::SecretRemove(secret) => {
                self.with(|connection| {
                    connection
                        .exchange(|client| client.remove_secret(&secret.slot, assertion.cloned()))
                })
                .map_err(channel_error)?;
                Ok(no_record())
            }
            Decision::AnswerRequest(answer) => {
                let (op, params) = request_params(answer, assertion)?;
                let result = self
                    .with(|connection| {
                        connection.exchange(|client| client.call(op, Value::Object(params.clone())))
                    })
                    .map_err(channel_error)?;
                // An import that saved some entries names each it couldn't.
                let failures = match result.get("failures") {
                    Some(failures) => serde_json::from_value(failures.clone())
                        .map_err(|error| ChannelError::Encoding(error.to_string()))?,
                    None => Vec::new(),
                };
                Ok(DecisionOutcome {
                    seq: result.get("seq").and_then(Value::as_u64),
                    needs_acknowledgment: Vec::new(),
                    carried: None,
                    verification_id: None,
                    failures,
                })
            }
            Decision::RemoveRoot(root) => {
                let result = self
                    .with(|connection| {
                        connection.exchange(|client| {
                            client.remove_root(&root.root_id, assertion.cloned())
                        })
                    })
                    .map_err(channel_error)?;
                Ok(DecisionOutcome {
                    seq: Some(result.seq),
                    needs_acknowledgment: Vec::new(),
                    carried: None,
                    verification_id: None,
                    failures: Vec::new(),
                })
            }
            Decision::Settings(settings) => {
                let params = DecisionSettingsParams {
                    page_id: settings.page_id.clone(),
                    answer: settings.answer,
                    note: None,
                    presence: assertion.cloned(),
                };
                let result = self
                    .with(|connection| connection.exchange(|client| client.settings(&params)))
                    .map_err(channel_error)?;
                Ok(DecisionOutcome {
                    seq: result.seqs.last().copied(),
                    needs_acknowledgment: Vec::new(),
                    carried: None,
                    verification_id: None,
                    failures: Vec::new(),
                })
            }
            Decision::DeclineRequest(decline) => {
                let params = DecisionDeclineRequestParams {
                    request_id: decline.request_id.clone(),
                    note: decline.note.clone(),
                };
                self.with(|connection| {
                    connection.exchange(|client| client.decline_request(&params))
                })
                .map_err(channel_error)?;
                Ok(no_record())
            }
            Decision::Reapproval(reapproval) => {
                let (first, rest) = split_step(reapproval)?;
                let result = self
                    .with(|connection| {
                        connection.exchange(|client| {
                            client.readmit(&first, rest.clone(), assertion.cloned())
                        })
                    })
                    .map_err(channel_error)?;
                Ok(DecisionOutcome {
                    seq: Some(result.seq),
                    needs_acknowledgment: Vec::new(),
                    carried: None,
                    verification_id: None,
                    failures: Vec::new(),
                })
            }
            Decision::Schedule(choice) => {
                let result = self
                    .with(|connection| {
                        connection
                            .exchange(|client| client.decide_schedule(choice, assertion.cloned()))
                    })
                    .map_err(channel_error)?;
                Ok(DecisionOutcome {
                    seq: result.seq,
                    needs_acknowledgment: Vec::new(),
                    carried: None,
                    verification_id: None,
                    failures: Vec::new(),
                })
            }
            Decision::Recovery(recovery) => {
                let wire = RecoveryDecision {
                    resolution: recovery.resolution,
                };
                self.with(|connection| connection.recover(wire, assertion.cloned()))
                    .map(|result| DecisionOutcome {
                        seq: Some(result.seq),
                        needs_acknowledgment: Vec::new(),
                        carried: Some(result.carried),
                        verification_id: None,
                        failures: Vec::new(),
                    })
                    .map_err(channel_error)
            }
        }
    }

    fn pending_enrollments(&mut self) -> Result<Vec<PendingEnrollment>, ChannelError> {
        self.with(|connection| connection.exchange(|client| client.pending_enrollments()))
            .map(|result| result.enrollments)
            .map_err(channel_error)
    }

    fn begin_enrollment(
        &mut self,
        params: &ClientEnrollBeginParams,
    ) -> Result<ClientEnrollBeginResult, ChannelError> {
        self.with(|connection| connection.exchange(|client| client.begin_enrollment(params)))
            .map_err(channel_error)
    }

    fn pending(&mut self) -> Result<RunPendingResult, ChannelError> {
        self.with(Connection::pending).map_err(channel_error)
    }

    fn answer_run(
        &mut self,
        answer: &DecisionConfirmRunParams,
    ) -> Result<DecisionConfirmRunResult, ChannelError> {
        self.with(|connection| connection.confirm_run(answer))
            .map_err(channel_error)
    }

    fn set_secret(
        &mut self,
        slot: &str,
        value: &SecretInput,
        assertion: Option<&PresenceAssertion>,
    ) -> Result<(), ChannelError> {
        self.with(|connection| {
            connection
                .exchange(|client| client.set_secret(slot, value.expose(), assertion.cloned()))
        })
        .map(drop)
        .map_err(channel_error)
    }

    fn pending_requests(&mut self) -> Result<Vec<PendingRequest>, ChannelError> {
        self.with(|connection| connection.exchange(|client| client.pending_requests()))
            .map(|result| result.requests)
            .map_err(channel_error)
    }

    fn update_status(
        &mut self,
    ) -> Result<overcoil_protocol::decisions::UpdateStatusResult, ChannelError> {
        self.with(|connection| connection.exchange(|client| client.update_status()))
            .map_err(channel_error)
    }

    fn check_on_open(
        &mut self,
    ) -> Result<overcoil_protocol::decisions::DecisionCheckForUpdateResult, ChannelError> {
        self.with(|connection| connection.exchange(|client| client.check_for_update(true)))
            .map_err(channel_error)
    }

    fn pending_settings(&mut self) -> Result<Vec<SettingsPage>, ChannelError> {
        self.with(|connection| connection.exchange(|client| client.pending_settings()))
            .map(|result| result.pages)
            .map_err(channel_error)
    }

    fn challenge_root(&mut self, root: &RootDecision) -> Result<RootChallenge, ChannelError> {
        let params = DecisionChallengeParams::register_root(root.clone());
        let issued = self
            .with(|connection| connection.exchange(|client| client.challenge_for(&params)))
            .map_err(channel_error)?;
        let root_id = issued
            .payload
            .as_ref()
            .and_then(|payload| payload.get("root_id"))
            .and_then(|id| id.as_str())
            .ok_or_else(|| {
                ChannelError::Encoding("the challenge\u{2019}s payload names no root ID".to_owned())
            })?
            .to_owned();
        Ok(RootChallenge {
            challenge: issued.challenge,
            root_id,
        })
    }

    fn register_root(
        &mut self,
        root_id: &str,
        root: &RootDecision,
        example: bool,
        assertion: Option<&PresenceAssertion>,
    ) -> Result<DecisionRegisterRootResult, ChannelError> {
        self.with(|connection| {
            connection
                .exchange(|client| client.register_root(root_id, root, example, assertion.cloned()))
        })
        .map_err(channel_error)
    }

    fn challenge_setup(
        &mut self,
        decision: &overcoil_protocol::decisions::SetupDecision,
    ) -> Result<overcoil_protocol::presence::PresenceChallenge, ChannelError> {
        let params = DecisionChallengeParams::setup(decision.clone());
        self.with(|connection| connection.exchange(|client| client.challenge_for(&params)))
            .map(|issued| issued.challenge)
            .map_err(channel_error)
    }

    fn setup(
        &mut self,
        decision: &overcoil_protocol::decisions::SetupDecision,
        example: bool,
        assertion: Option<&PresenceAssertion>,
    ) -> Result<overcoil_protocol::decisions::DecisionSetupResult, ChannelError> {
        self.with(|connection| {
            connection.exchange(|client| client.setup(decision, example, assertion.cloned()))
        })
        .map_err(channel_error)
    }

    fn request_notifications(&mut self) -> Result<Notifications, ChannelError> {
        self.with(|connection| connection.exchange(ApprovalClient::request_notifications))
            .map(|result| result.notifications)
            .map_err(channel_error)
    }

    fn forecast(
        &mut self,
        params: &AdmissionForecastParams,
    ) -> Result<AdmissionForecastResult, ChannelError> {
        self.with(|connection| connection.exchange(|client| client.forecast(params)))
            .map_err(channel_error)
    }

    fn answer_wait(
        &mut self,
        answer: &DecisionAnswerWaitParams,
    ) -> Result<DecisionAnswerWaitResult, ChannelError> {
        self.with(|connection| connection.exchange(|client| client.answer_wait(answer)))
            .map_err(channel_error)
    }

    fn take_offer(
        &mut self,
        offer_id: &str,
        sensitive_inputs: &BTreeMap<String, SecretInput>,
        assertion: Option<&PresenceAssertion>,
    ) -> Result<DecisionTakeOfferResult, ChannelError> {
        self.with(|connection| {
            connection.exchange(|client| {
                let values = sensitive_inputs
                    .iter()
                    .map(|(name, value)| (name.clone(), value.expose().to_owned()))
                    .collect();
                client.take_offer(offer_id, values, assertion.cloned())
            })
        })
        .map_err(channel_error)
    }

    fn dismiss_offer(
        &mut self,
        offer_id: &str,
    ) -> Result<DecisionDismissOfferResult, ChannelError> {
        self.with(|connection| connection.exchange(|client| client.dismiss_offer(offer_id)))
            .map_err(channel_error)
    }

    fn skip_cleanup(
        &mut self,
        run_id: &str,
        assertion: Option<&PresenceAssertion>,
    ) -> Result<DecisionSkipCleanupResult, ChannelError> {
        self.with(|connection| {
            connection.exchange(|client| client.skip_cleanup(run_id, assertion.cloned()))
        })
        .map_err(channel_error)
    }

    fn set_setting(&mut self, change: SettingChange) -> Result<SettingChange, ChannelError> {
        self.with(|connection| connection.exchange(|client| client.set_setting(change)))
            .map_err(channel_error)
    }

    fn write_repair_file(
        &mut self,
        repair_package_id: &str,
    ) -> Result<DecisionWriteRepairFileResult, ChannelError> {
        self.with(|connection| {
            connection.exchange(|client| client.write_repair_file(repair_package_id))
        })
        .map_err(channel_error)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// An import's answer names the request and its decision in the challenge, and sends
    /// `decision.secret_import` with the decision unchanged, the request's ID and the assertion.
    #[test]
    fn an_import_is_answered_with_its_request_and_decision() {
        let decision = serde_json::json!({
            "file": "~/fake/keys.env",
            "entries": [{"slot": "fake_slot", "key": "FAKE"}],
        });
        let answer = RequestAnswer {
            request_id: "req_01j8x3n1b3c5d7e9f1g3h5j7k9".to_owned(),
            kind: ClientRequestKind::SecretImport,
            decision: decision.as_object().cloned().unwrap(),
            root_id: None,
        };
        let challenge = request_challenge(&answer).unwrap();
        let named = challenge.secret_import.unwrap();
        assert_eq!(named.request_id, answer.request_id);
        assert_eq!(serde_json::to_value(&named.decision).unwrap(), decision);
        let (op, params) = request_params(&answer, None).unwrap();
        assert_eq!(op, DECISION_SECRET_IMPORT);
        assert_eq!(
            Value::Object(params),
            serde_json::json!({
                "decision": decision,
                "presence": null,
                "request_id": answer.request_id,
            })
        );
    }

    /// A typed value's answer names the request and its slot in the challenge, and sends
    /// `decision.secret_add` with the slot, the request's ID and the assertion, never a value.
    #[test]
    fn a_typed_value_is_answered_with_its_request_and_slot() {
        let decision = serde_json::json!({"slot": "fake_slot"});
        let answer = RequestAnswer {
            request_id: "req_01j8x3n1b3c5d7e9f1g3h5j7k9".to_owned(),
            kind: ClientRequestKind::SecretAdd,
            decision: decision.as_object().cloned().unwrap(),
            root_id: None,
        };
        let named = request_challenge(&answer).unwrap().secret_add.unwrap();
        assert_eq!(named.request_id, answer.request_id);
        assert_eq!(named.decision.slot, "fake_slot");
        let (op, params) = request_params(&answer, None).unwrap();
        assert_eq!(op, DECISION_SECRET_ADD);
        assert_eq!(
            Value::Object(params),
            serde_json::json!({
                "decision": decision,
                "presence": null,
                "request_id": answer.request_id,
            })
        );
    }
}
