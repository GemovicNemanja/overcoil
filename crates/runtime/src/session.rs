//! One connection on either endpoint: framing, the envelope rules, the session state machine
//! and the operations a session may call (`spec/protocol/transport.md`,
//! `spec/protocol/principals.md`, `spec/protocol/envelopes.md`).
//!
//! On the approval endpoint the peer was verified before this module reads anything, so a
//! successful hello makes the session the app principal, which may call every served
//! operation and the human decisions. The protocol endpoint answers every human decision with
//! `approval_channel_required`, whatever the principal.

use std::collections::{HashMap, HashSet};
use std::os::fd::{AsFd, OwnedFd};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use serde_json::{Map, Value, json};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::UnixStream;
use tokio::sync::{mpsc, oneshot, watch};

use overcoil_protocol::PROTOCOL_VERSION;
use overcoil_protocol::decisions::APPROVAL_ONLY;
use overcoil_protocol::envelope::{Event, EventTag, ProtocolError, Request, Response, ResponseTag};
use overcoil_protocol::frame::{self, MAX_FRAME_BYTES};
use overcoil_protocol::ops::{
    Capability, ClientKind, ClosingReason, EndedReason, EventsWatchParams, EventsWatchResult,
    Limits, OperationName, Principal, RunWatchParams, RunWatchResult, SessionAuthenticateParams,
    SessionAuthenticateResult, SessionClosing, SessionHelloParams, SessionHelloResult,
    SubscriptionCancelParams, SubscriptionCancelResult, Topic,
};

use crate::artifacts;
use crate::auth;
use crate::base64;
use crate::chain::ChainView;
use crate::decisions;
use crate::doctor;
use crate::enrollment;
use crate::envelope::{self, Validated};
use crate::error;
use crate::examples;
use crate::exports;
use crate::gates;
use crate::grants;
use crate::history;
use crate::ids;
use crate::keeping;
use crate::negotiation::{self, Negotiation, RUNTIME_VERSIONS};
use crate::nested;
use crate::observation;
use crate::opening;
use crate::ops::{self, Answer, Caller};
use crate::platform::{self, PeerIdentity};
use crate::profiles;
use crate::proposals;
use crate::repair;
use crate::results;
use crate::runtime_log::{EndpointName, OsError};
use crate::schedules;
use crate::secrets;
use crate::server::{SessionHandle, Shared};
use crate::strict_json;
use crate::subscriptions::{self, AttentionWatch, Emitter, RunWatch, ScheduleWatch, Stop, Through};
use crate::verification;

pub use crate::subscriptions::Outbound;

/// The app principal's ID. The app is identified by its code signature, never by a credential
/// (`spec/protocol/principals.md`), so it has no enrollment record and one fixed ID.
pub const APP_PRINCIPAL_ID: &str = "prn_00000000000000000000000000";

/// Which endpoint a connection arrived on, with what the approval endpoint established about
/// its peer before any frame was read.
pub enum Endpoint {
    Protocol,
    Approval {
        identity: PeerIdentity,
        /// A duplicate of the connection's descriptor, so the peer can be checked again
        /// before each decision while the reader owns the stream.
        socket: OwnedFd,
    },
}

/// The limits a session runs under.
pub const MAX_IN_FLIGHT: u64 = 32;
pub const MAX_SUBSCRIPTIONS: u64 = 16;
pub const MAX_PAGE_LIMIT: u64 = 200;
/// A connection that sends no frame within this time is closed.
pub const FIRST_FRAME_TIMEOUT: Duration = Duration::from_secs(5);
/// Failed authentication attempts a session gets before it is closed.
pub const MAX_AUTHENTICATION_FAILURES: u32 = 3;

/// The operations this runtime serves to an authenticated session, and the capability each
/// needs (any one of the listed suffices).
const SERVED: &[(OperationName, &[Capability])] = &[
    (OperationName::RuntimeStatus, &[]),
    (OperationName::ClientEnrollStatus, &[]),
    (OperationName::ClientList, &[Capability::CatalogueRead]),
    (OperationName::RequestCreate, &[]),
    (OperationName::RequestStatus, &[]),
    (OperationName::CommandList, &[Capability::CatalogueRead]),
    (OperationName::CommandShow, &[Capability::CatalogueRead]),
    (OperationName::CommandSource, &[Capability::CatalogueRead]),
    (
        OperationName::CommandRevisions,
        &[Capability::CatalogueRead],
    ),
    (OperationName::CommandGraph, &[Capability::CatalogueRead]),
    (
        OperationName::CommandDependents,
        &[Capability::CatalogueRead],
    ),
    (OperationName::RootList, &[Capability::CatalogueRead]),
    (OperationName::ProfileList, &[Capability::CatalogueRead]),
    (OperationName::ProfileShow, &[Capability::CatalogueRead]),
    (OperationName::ProfileSave, &[Capability::ProposalsWrite]),
    (OperationName::ProfileDelete, &[Capability::ProposalsWrite]),
    (OperationName::SecretList, &[Capability::CatalogueRead]),
    (OperationName::SecretImport, &[Capability::ProposalsWrite]),
    (OperationName::SecretAdd, &[Capability::ProposalsWrite]),
    (OperationName::RetentionShow, &[Capability::CatalogueRead]),
    (OperationName::ExportStatus, &[Capability::CatalogueRead]),
    (OperationName::ExportRaycast, &[Capability::ExportsWrite]),
    (OperationName::KeyRecord, &[Capability::KeysRecord]),
    (OperationName::ProposalCreate, &[Capability::ProposalsWrite]),
    (OperationName::ProposalUpdate, &[Capability::ProposalsWrite]),
    (OperationName::ProposalAdopt, &[Capability::ProposalsWrite]),
    (
        OperationName::ProposalArchive,
        &[Capability::ProposalsWrite],
    ),
    (OperationName::RunPreview, &[Capability::RunsRequest]),
    (OperationName::RunRequest, &[Capability::RunsRequest]),
    (
        OperationName::RunStatus,
        &[
            Capability::RunsObserveOwn,
            Capability::RunsObserveScheduled,
            Capability::RunsObserveAll,
        ],
    ),
    (
        OperationName::RunOutput,
        &[Capability::RunsObserveOwn, Capability::RunsObserveAll],
    ),
    (
        OperationName::RunWatch,
        &[
            Capability::RunsObserveOwn,
            Capability::RunsObserveScheduled,
            Capability::RunsObserveAll,
        ],
    ),
    (
        OperationName::RunCancel,
        &[Capability::RunsCancelOwn, Capability::RunsCancelAll],
    ),
    (
        OperationName::RunSteps,
        &[
            Capability::RunsObserveOwn,
            Capability::RunsObserveScheduled,
            Capability::RunsObserveAll,
        ],
    ),
    (
        OperationName::OfferList,
        &[
            Capability::RunsObserveOwn,
            Capability::RunsObserveScheduled,
            Capability::RunsObserveAll,
        ],
    ),
    (
        OperationName::ResultGet,
        &[
            Capability::RunsObserveOwn,
            Capability::RunsObserveScheduled,
            Capability::RunsObserveAll,
        ],
    ),
    (
        OperationName::ArtifactList,
        &[Capability::RunsObserveOwn, Capability::RunsObserveAll],
    ),
    (
        OperationName::ArtifactRead,
        &[Capability::RunsObserveOwn, Capability::RunsObserveAll],
    ),
    (
        OperationName::StateList,
        &[Capability::ProposalsWrite, Capability::RunsObserveAll],
    ),
    (
        OperationName::StateRead,
        &[Capability::ProposalsWrite, Capability::RunsObserveAll],
    ),
    (
        OperationName::HistoryList,
        &[
            Capability::RunsObserveOwn,
            Capability::RunsObserveScheduled,
            Capability::RunsObserveAll,
        ],
    ),
    (
        OperationName::ProblemList,
        &[
            Capability::RunsObserveOwn,
            Capability::RunsObserveScheduled,
            Capability::RunsObserveAll,
        ],
    ),
    (
        OperationName::ProblemShow,
        &[
            Capability::RunsObserveOwn,
            Capability::RunsObserveScheduled,
            Capability::RunsObserveAll,
        ],
    ),
    (OperationName::ExampleList, &[Capability::CatalogueRead]),
    (OperationName::ExamplePut, &[Capability::ProposalsWrite]),
    (OperationName::ExampleRemove, &[Capability::ProposalsWrite]),
    (OperationName::VerifyRequest, &[Capability::RunsRequest]),
    (
        OperationName::VerifyStatus,
        &[Capability::RunsObserveOwn, Capability::RunsObserveAll],
    ),
    (OperationName::ScheduleList, &[Capability::CatalogueRead]),
    (OperationName::ScheduleShow, &[Capability::CatalogueRead]),
    (OperationName::RepairBuild, &[Capability::RepairBuild]),
    (
        OperationName::RepairGet,
        &[
            Capability::RepairReadShared,
            Capability::RepairReadOwn,
            Capability::RepairReadAll,
        ],
    ),
    (OperationName::SubscriptionCancel, &[]),
    (OperationName::EventsWatch, &[]),
    (OperationName::DoctorReport, &[Capability::DiagnosticsRead]),
    (OperationName::LogRead, &[Capability::DiagnosticsRead]),
    (OperationName::DoctorProbe, &[Capability::DiagnosticsProbe]),
    (OperationName::AppOpen, &[Capability::AppOpen]),
];

enum Phase {
    Connected,
    Greeted { challenge: Vec<u8>, failures: u32 },
    Authenticated(Caller),
}

struct State {
    phase: Phase,
    negotiated: u64,
    in_flight: HashSet<String>,
    /// The challenge the protocol endpoint's hello gave, which `client.enroll.status` proves
    /// over whether or not the session has authenticated since.
    hello_challenge: Option<Vec<u8>>,
    /// The session's open subscriptions, by ID, each with what ends it.
    subscriptions: HashMap<String, Stop>,
    /// What starts a subscription's events once the response to the request that opened it is
    /// queued, by request ID.
    after_answer: HashMap<String, oneshot::Sender<()>>,
}

/// The operations a greeted session on the protocol endpoint may call.
const GREETED: [OperationName; 3] = [
    OperationName::SessionAuthenticate,
    OperationName::ClientEnrollBegin,
    OperationName::ClientEnrollStatus,
];

struct Session {
    shared: Arc<Shared>,
    session_id: String,
    endpoint: Endpoint,
    state: Mutex<State>,
    out: mpsc::Sender<Outbound>,
    /// The event bytes queued and not yet written, which the event budget bounds.
    pending_events: Arc<AtomicU64>,
    close: watch::Sender<bool>,
    /// The principal the session authenticated as, shared with its [`SessionHandle`] so a
    /// revocation finds it.
    principal: Arc<Mutex<Option<String>>>,
    /// The connecting process as the kernel named it when the connection was accepted, whose
    /// ancestry the nested-run check walks.
    peer: Option<u32>,
}

/// The app principal: every capability, and the human decisions besides.
pub(crate) fn app_principal() -> Principal {
    Principal {
        principal_id: APP_PRINCIPAL_ID.to_owned(),
        name: "app".to_owned(),
        kind: ClientKind::App,
        display_name: "Overcoil".to_owned(),
        capabilities: Capability::ALL.to_vec(),
        writable_roots: Vec::new(),
    }
}

/// Answers a refused peer with the one frame `spec/protocol/transport.md` allows it, then
/// closes the connection. Nothing the peer sent is read.
pub async fn reject_peer(mut stream: UnixStream) {
    let response = Response {
        protocol: PROTOCOL_VERSION,
        tag: ResponseTag::Response,
        id: None,
        ok: false,
        result: None,
        error: Some(*error::simple(
            "approval_channel_rejected",
            "The approval endpoint could not verify the connecting process.",
        )),
        request_id: None,
        deduplicated: None,
    };
    let bytes = encode(&serde_json::to_vec(&response).unwrap_or_default());
    let _ = tokio::time::timeout(Duration::from_secs(5), stream.write_all(&bytes)).await;
    let _ = stream.shutdown().await;
}

/// The `session.closing` event the runtime sends before it shuts a session.
pub fn closing_frame() -> Vec<u8> {
    closing_frame_for(ClosingReason::Shutdown)
}

/// The `session.closing` event with a reason.
pub fn closing_frame_for(reason: ClosingReason) -> Vec<u8> {
    let event = Event {
        protocol: PROTOCOL_VERSION,
        tag: EventTag::Event,
        subscription: None,
        seq: 1,
        event: "session.closing".to_owned(),
        data: serde_json::to_value(SessionClosing { reason })
            .ok()
            .and_then(|v| v.as_object().cloned())
            .unwrap_or_default(),
    };
    encode(&serde_json::to_vec(&event).unwrap_or_default())
}

fn encode(payload: &[u8]) -> Vec<u8> {
    frame::encode(payload).unwrap_or_default()
}

/// The frame that answers with `response`. A response whose payload no frame can carry is
/// answered with `too_large` in its place, for the same request, so no request is left
/// unanswered (`spec/protocol/transport.md`, framing).
fn response_frame(response: &Response) -> Vec<u8> {
    // Serializing a response's own types can't fail.
    if let Ok(bytes) = frame::encode(&serde_json::to_vec(response).unwrap_or_default()) {
        return bytes;
    }
    let error = error::error(
        "too_large",
        "The answer is larger than one frame carries.",
        None,
        json!({"limit": MAX_FRAME_BYTES, "unit": "bytes"}),
    );
    let refusal = Response {
        protocol: response.protocol,
        tag: ResponseTag::Response,
        id: response.id.clone(),
        ok: false,
        result: None,
        error: Some(*error),
        request_id: response.request_id.clone(),
        deduplicated: response.deduplicated,
    };
    encode(&serde_json::to_vec(&refusal).unwrap_or_default())
}

enum Flow {
    Continue,
    Close,
}

/// Serves one accepted connection until it ends.
pub async fn serve_connection(
    shared: Arc<Shared>,
    stream: UnixStream,
    endpoint: Endpoint,
    mut stop: watch::Receiver<bool>,
) {
    let peer = platform::peer_pid(&stream);
    let (mut reader, mut writer) = stream.into_split();
    let (out, mut out_rx) = mpsc::channel::<Outbound>(64);
    let (close, mut close_rx) = watch::channel(false);
    let mut writer_close = close_rx.clone();
    let pending_events = Arc::new(AtomicU64::new(0));
    let written = Arc::clone(&pending_events);
    let writer_task = tokio::spawn(async move {
        loop {
            let next = tokio::select! {
                next = out_rx.recv() => next,
                _ = writer_close.changed() => break,
            };
            let Some((bytes, event_bytes)) = next else {
                break;
            };
            if writer.write_all(&bytes).await.is_err() {
                break;
            }
            written.fetch_sub(event_bytes, Ordering::SeqCst);
        }
        // Whatever was answered before the close goes out before the socket shuts.
        while let Ok((bytes, _)) = out_rx.try_recv() {
            if writer.write_all(&bytes).await.is_err() {
                break;
            }
        }
        let _ = writer.shutdown().await;
    });
    let principal = Arc::new(Mutex::new(None));
    shared
        .sessions
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .push(SessionHandle {
            out: out.clone(),
            close: close.clone(),
            principal: Arc::clone(&principal),
        });
    let session_id = {
        let mut random = [0u8; 10];
        match platform::random_bytes(&mut random) {
            Ok(()) => ids::encode("ses_", shared.now_ms(), &random),
            Err(_) => return,
        }
    };
    let session = Arc::new(Session {
        shared: Arc::clone(&shared),
        session_id,
        endpoint,
        state: Mutex::new(State {
            phase: Phase::Connected,
            negotiated: u64::from(PROTOCOL_VERSION),
            in_flight: HashSet::new(),
            hello_challenge: None,
            subscriptions: HashMap::new(),
            after_answer: HashMap::new(),
        }),
        out: out.clone(),
        pending_events,
        close,
        principal,
        peer,
    });
    let mut buffer: Vec<u8> = Vec::new();
    let mut chunk = vec![0u8; 65_536];
    // The first whole frame must arrive by this instant. Bytes that are only part of one don't
    // move it, so a peer can't hold the connection open by trickling a frame it never finishes.
    let first_frame_by = tokio::time::Instant::now() + FIRST_FRAME_TIMEOUT;
    let mut first = true;
    let mut stopping = false;
    'read: loop {
        let read = async {
            if first {
                tokio::time::timeout_at(first_frame_by, reader.read(&mut chunk))
                    .await
                    .unwrap_or(Ok(0))
            } else {
                reader.read(&mut chunk).await
            }
        };
        let n = tokio::select! {
            n = read => n,
            _ = stop.changed() => {
                stopping = true;
                break;
            }
            _ = close_rx.changed() => break,
        };
        let n = match n {
            Ok(n) => n,
            Err(error) => {
                session.log_failure(Some(OsError::from(&error)));
                break;
            }
        };
        if n == 0 {
            break;
        }
        buffer.extend_from_slice(&chunk[..n]);
        loop {
            match frame::decode(&buffer) {
                Ok(None) => {
                    if buffer.len() > frame::LENGTH_PREFIX_BYTES + MAX_FRAME_BYTES as usize {
                        session.log_failure(None);
                        session
                            .send_error(
                                None,
                                error::simple("invalid_frame", "The frame is too long."),
                            )
                            .await;
                        break 'read;
                    }
                    break;
                }
                Err(_) => {
                    session.log_failure(None);
                    session
                        .send_error(
                            None,
                            error::simple(
                                "invalid_frame",
                                "The frame\u{2019}s length is out of bounds.",
                            ),
                        )
                        .await;
                    break 'read;
                }
                Ok(Some(found)) => {
                    first = false;
                    let payload = found.payload.to_vec();
                    let consumed = found.consumed;
                    buffer.drain(..consumed);
                    if let Flow::Close = session.handle_payload(payload).await {
                        break 'read;
                    }
                }
            }
        }
    }
    if stopping {
        // Every subscription's last event is its `subscription.ended`, queued before the session
        // closes (`spec/protocol/envelopes.md`).
        let open: Vec<Stop> = session
            .state
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .subscriptions
            .drain()
            .map(|(_, stop)| stop)
            .collect();
        for stop in open {
            subscriptions::end(stop, EndedReason::ShuttingDown).await;
        }
        let _ = session.out.send((closing_frame(), 0)).await;
    }
    let _ = session.close.send(true);
    shared
        .sessions
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .retain(|handle| !handle.out.same_channel(&out));
    drop(out);
    drop(session);
    let _ = writer_task.await;
}

impl Session {
    /// Logs that the session closes because a frame broke the framing, or, with an operating
    /// system error, because reading failed (`spec/storage/runtime-log.md`).
    fn log_failure(&self, os_error: Option<OsError>) {
        let endpoint = match self.endpoint {
            Endpoint::Protocol => EndpointName::Protocol,
            Endpoint::Approval { .. } => EndpointName::Approval,
        };
        self.shared
            .log
            .record(&crate::runtime_log::Event::SessionFailed { endpoint, os_error });
    }

    fn negotiated(&self) -> u64 {
        self.state
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .negotiated
    }

    async fn send(&self, response: &Response) {
        let _ = self.out.send((response_frame(response), 0)).await;
    }

    async fn send_error(&self, id: Option<String>, error: Box<ProtocolError>) {
        self.send(&Response {
            protocol: u32::try_from(self.negotiated()).unwrap_or(PROTOCOL_VERSION),
            tag: ResponseTag::Response,
            id,
            ok: false,
            result: None,
            error: Some(*error),
            request_id: None,
            deduplicated: None,
        })
        .await;
    }

    async fn send_answer(&self, id: String, answer: Answer) {
        let (ok, result, error) = match answer.result {
            Ok(result) => (true, Some(result), None),
            Err(error) => (false, None, Some(*error)),
        };
        self.send(&Response {
            protocol: u32::try_from(self.negotiated()).unwrap_or(PROTOCOL_VERSION),
            tag: ResponseTag::Response,
            id: Some(id),
            ok,
            result,
            error,
            request_id: answer.request_id,
            deduplicated: answer.deduplicated,
        })
        .await;
    }

    async fn handle_payload(self: &Arc<Self>, payload: Vec<u8>) -> Flow {
        let object = match strict_json::strict_object(&payload) {
            Ok(object) => object,
            Err(_) => {
                // Logged before the answer, so a client that reads the log after it finds it.
                self.log_failure(None);
                self.send_error(
                    None,
                    error::simple(
                        "invalid_frame",
                        "The frame isn\u{2019}t a single JSON object within the protocol\u{2019}s rules.",
                    ),
                )
                .await;
                return Flow::Close;
            }
        };
        if !self.still_verified() {
            self.send_error(envelope_id(&object), peer_replaced(&self.shared.log))
                .await;
            return Flow::Close;
        }
        let connected = matches!(
            self.state
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .phase,
            Phase::Connected
        );
        let request = match envelope::validate(&object, self.negotiated()) {
            Ok(Validated::Request(request)) => request,
            Ok(_) => {
                self.send_error(
                    envelope_id(&object),
                    error::error(
                        "invalid_envelope",
                        "The runtime accepts requests only.",
                        Some("/type"),
                        json!({}),
                    ),
                )
                .await;
                return if connected {
                    Flow::Close
                } else {
                    Flow::Continue
                };
            }
            Err(invalid) => {
                let id = if invalid.field == "/id" {
                    None
                } else {
                    envelope_id(&object)
                };
                self.send_error(
                    id,
                    error::error(
                        "invalid_envelope",
                        "The envelope breaks the protocol\u{2019}s rules.",
                        Some(&invalid.field),
                        json!({}),
                    ),
                )
                .await;
                return if connected {
                    Flow::Close
                } else {
                    Flow::Continue
                };
            }
        };
        if connected {
            if request.op != OperationName::SessionHello.as_str() {
                self.send_error(
                    Some(request.id.clone()),
                    error::error(
                        "session_not_ready",
                        "The first frame is session.hello.",
                        None,
                        json!({"state": "connected"}),
                    ),
                )
                .await;
                return Flow::Close;
            }
            return self.hello(request).await;
        }
        let admitted: Result<(), (Option<String>, Box<ProtocolError>)> = {
            let mut state = self.state.lock().unwrap_or_else(PoisonError::into_inner);
            if state.in_flight.contains(&request.id) {
                Err((
                    None,
                    error::error(
                        "invalid_envelope",
                        "A request ID is still in flight.",
                        Some("/id"),
                        json!({}),
                    ),
                ))
            } else if state.in_flight.len() as u64 >= MAX_IN_FLIGHT {
                Err((
                    Some(request.id.clone()),
                    error::error(
                        "session_busy",
                        "Too many requests are in flight.",
                        None,
                        json!({"limit": MAX_IN_FLIGHT}),
                    ),
                ))
            } else {
                state.in_flight.insert(request.id.clone());
                Ok(())
            }
        };
        if let Err((id, error)) = admitted {
            self.send_error(id, error).await;
            return Flow::Continue;
        }
        let session = Arc::clone(self);
        tokio::spawn(async move {
            let id = request.id.clone();
            let answer = session.dispatch(request).await;
            session
                .state
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .in_flight
                .remove(&id);
            session.send_answer(id.clone(), answer).await;
            let start = session
                .state
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .after_answer
                .remove(&id);
            if let Some(start) = start {
                let _ = start.send(());
            }
        });
        Flow::Continue
    }

    /// The signal that makes this session a nested one, or none (`spec/protocol/principals.md`,
    /// Nested runs). The ancestry is walked against the processes of the runs that have not
    /// ended; when those cannot be read, the session is refused as nested, since the check
    /// cannot be completed.
    async fn nested(&self, run_context: Option<&str>) -> Option<nested::Signal> {
        if let Some(signal) = nested::signal(run_context, None, &[], |_| None) {
            return Some(signal);
        }
        let peer = self.peer?;
        let runs = match self
            .shared
            .with_store(|store| store.active_run_processes())
            .await
        {
            Ok(Ok(rows)) => rows,
            _ => return Some(nested::Signal::Ancestry),
        };
        let runs: Vec<nested::ProcessIdentity> = runs
            .into_iter()
            .filter_map(|(pid, started_at_ms)| {
                Some(nested::ProcessIdentity {
                    pid: u32::try_from(pid).ok()?,
                    started_at_ms,
                })
            })
            .collect();
        nested::signal(None, Some(peer), &runs, |pid| {
            platform::process_info(pid).map(|info| nested::Ancestor {
                started_at_ms: info.started_at_ms,
                parent: info.parent,
            })
        })
    }

    async fn hello(&self, request: Request) -> Flow {
        let params: SessionHelloParams = match ops::parse_params(&request.params) {
            Ok(params) => params,
            Err(error) => {
                self.send_error(Some(request.id), error).await;
                return Flow::Close;
            }
        };
        if let Some(signal) = self.nested(params.caller.run_context.as_deref()).await {
            self.send_error(
                Some(request.id),
                error::error(
                    "nested_runs_unsupported",
                    "Commands calling other Overcoil commands are not supported.",
                    None,
                    json!({"signal": signal.as_str()}),
                ),
            )
            .await;
            return Flow::Close;
        }
        let selected = match negotiation::negotiate(&params.versions, &RUNTIME_VERSIONS) {
            Negotiation::Selected(version) => version,
            Negotiation::InvalidOffer => {
                self.send_error(
                    Some(request.id),
                    error::error(
                        "invalid_params",
                        "versions lists distinct versions in ascending order.",
                        Some(negotiation::VERSIONS_FIELD),
                        json!({"reason": "versions_not_ascending"}),
                    ),
                )
                .await;
                return Flow::Close;
            }
            Negotiation::Incompatible { next_step } => {
                let mut error = error::error(
                    "incompatible_runtime",
                    "The client and the runtime share no protocol version.",
                    None,
                    json!({
                        "client_versions": params.versions,
                        "runtime_versions": RUNTIME_VERSIONS,
                        "runtime_version": self.shared.product_version,
                    }),
                );
                if let Some(step) = &mut error.next_step {
                    step.action = next_step.to_owned();
                }
                self.send_error(Some(request.id), error).await;
                return Flow::Close;
            }
        };
        let limits = Limits {
            max_frame_bytes: u64::from(MAX_FRAME_BYTES),
            max_in_flight: MAX_IN_FLIGHT,
            max_subscriptions: MAX_SUBSCRIPTIONS,
            max_page_limit: MAX_PAGE_LIMIT,
        };
        let result = match self.endpoint {
            Endpoint::Protocol => {
                let mut challenge = vec![0u8; 32];
                if platform::random_bytes(&mut challenge).is_err() {
                    self.send_error(
                        Some(request.id),
                        error::error(
                            "internal_error",
                            "No randomness is available.",
                            None,
                            json!({"incident": "random"}),
                        ),
                    )
                    .await;
                    return Flow::Close;
                }
                let result = SessionHelloResult {
                    selected_version: selected,
                    session_id: self.session_id.clone(),
                    runtime_version: self.shared.product_version.clone(),
                    state: self.shared.hello_state(),
                    challenge: Some(base64::encode_url(&challenge)),
                    principal: None,
                    operations: GREETED.iter().map(|op| op.as_str().to_owned()).collect(),
                    limits,
                };
                let mut state = self.state.lock().unwrap_or_else(PoisonError::into_inner);
                state.hello_challenge = Some(challenge.clone());
                state.phase = Phase::Greeted {
                    challenge,
                    failures: 0,
                };
                state.negotiated = selected;
                result
            }
            Endpoint::Approval { .. } => {
                // The code-signature check replaced authentication before the first frame
                // was read, so the hello alone makes the session the app principal.
                let caller = Caller {
                    principal: app_principal(),
                };
                let mut operations = served_operations(&caller);
                operations.push(OperationName::ClientEnrollBegin.as_str().to_owned());
                operations.extend(APPROVAL_ONLY.iter().map(|op| (*op).to_owned()));
                let result = SessionHelloResult {
                    selected_version: selected,
                    session_id: self.session_id.clone(),
                    runtime_version: self.shared.product_version.clone(),
                    state: self.shared.hello_state(),
                    challenge: None,
                    principal: Some(caller.principal.clone()),
                    operations,
                    limits,
                };
                let mut state = self.state.lock().unwrap_or_else(PoisonError::into_inner);
                state.phase = Phase::Authenticated(caller);
                state.negotiated = selected;
                result
            }
        };
        let result = serde_json::to_value(&result)
            .ok()
            .and_then(|v| v.as_object().cloned())
            .unwrap_or_default();
        // The hello exchange is frozen at version 1 in both directions.
        self.send(&Response {
            protocol: PROTOCOL_VERSION,
            tag: ResponseTag::Response,
            id: Some(request.id),
            ok: true,
            result: Some(result),
            error: None,
            request_id: None,
            deduplicated: None,
        })
        .await;
        Flow::Continue
    }

    async fn dispatch(self: &Arc<Self>, request: Request) -> Answer {
        let simple = |result: Result<Map<String, Value>, Box<ProtocolError>>| Answer {
            result,
            request_id: None,
            deduplicated: None,
        };
        if self
            .shared
            .shutting_down
            .load(std::sync::atomic::Ordering::SeqCst)
        {
            return simple(Err(error::simple(
                "shutting_down",
                "The runtime is shutting down.",
            )));
        }
        // Until restart recovery has finished, `runtime.status` is the only operation served, on
        // both endpoints and whatever the session's state (`spec/protocol/transport.md`, step 7).
        let starting = self.shared.is_starting();
        if starting && request.op != OperationName::RuntimeStatus.as_str() {
            return simple(Err(error::simple(
                "runtime_starting",
                "The runtime is still starting.",
            )));
        }
        if APPROVAL_ONLY.contains(&request.op.as_str()) {
            return simple(self.human_decision(&request).await);
        }
        let op = OperationName::ALL
            .iter()
            .copied()
            .find(|op| op.as_str() == request.op);
        let Some(op) = op else {
            return simple(Err(error::error(
                "unknown_operation",
                format!("{} is not an operation this runtime knows.", request.op),
                Some("/op"),
                json!({"op": request.op}),
            )));
        };
        // In lockdown the protocol endpoint serves `runtime.status` alone, whatever the session's
        // state, so a client learns about the lockdown rather than its enrollment
        // (`spec/protocol/operations.md`). The app keeps reading what the store holds.
        let lockdown = match self.endpoint {
            Endpoint::Protocol => self.shared.lockdown(),
            Endpoint::Approval { .. } => None,
        };
        if let Some((lockdown, _)) = lockdown
            && op != OperationName::RuntimeStatus
        {
            return simple(Err(gates::lockdown_refusal(lockdown)));
        }
        // A drained runtime takes no new run, requested or verifying, from any principal
        // (`spec/policy/decisions.md`, draining); everything else is still served.
        if self.shared.is_draining()
            && matches!(op, OperationName::RunRequest | OperationName::VerifyRequest)
        {
            return Answer {
                result: Err(draining()),
                request_id: request.request_id.clone(),
                deduplicated: None,
            };
        }
        let phase = {
            let state = self.state.lock().unwrap_or_else(PoisonError::into_inner);
            match &state.phase {
                Phase::Connected => Err("connected"),
                Phase::Greeted { .. } => Err("greeted"),
                Phase::Authenticated(caller) => Ok(caller.clone()),
            }
        };
        let caller = match phase {
            Ok(caller) => {
                self.shared.saw(&caller.principal.principal_id);
                caller
            }
            Err("greeted") if op == OperationName::SessionAuthenticate => {
                return simple(self.authenticate(&request).await);
            }
            Err("greeted")
                if op == OperationName::RuntimeStatus && (lockdown.is_some() || starting) =>
            {
                return ops::runtime_status(&self.shared, &request.params).await;
            }
            Err("greeted") if op == OperationName::ClientEnrollBegin => {
                return simple(enrollment::begin(&self.shared, &request.params).await);
            }
            Err("greeted") if op == OperationName::ClientEnrollStatus => {
                return simple(self.enroll_status(&request).await);
            }
            Err(state) => {
                return simple(Err(error::error(
                    "session_not_ready",
                    "Say hello and authenticate first.",
                    None,
                    json!({"state": state}),
                )));
            }
        };
        // The app begins Raycast's and the agent hosts' enrollments on the approval endpoint, so
        // no client has to reach the runtime first (`spec/protocol/principals.md`, connecting a
        // client in the app). Beginning grants nothing; the person's decision still does.
        if op == OperationName::ClientEnrollBegin
            && matches!(self.endpoint, Endpoint::Approval { .. })
        {
            return simple(enrollment::begin_for_app(&self.shared, &request.params).await);
        }
        if matches!(
            op,
            OperationName::SessionHello
                | OperationName::SessionAuthenticate
                | OperationName::ClientEnrollBegin
        ) {
            return simple(Err(error::error(
                "session_not_ready",
                "The session is already authenticated.",
                None,
                json!({"state": "authenticated"}),
            )));
        }
        // A grant or a withdrawal applies to every request after it commits, in sessions already
        // open (`spec/policy/decisions.md`, capabilities granted apart).
        let caller = match grants::in_force(&self.shared, &caller).await {
            Ok(caller) => caller,
            Err(e) => return simple(Err(e)),
        };
        let Some((_, needed)) = SERVED.iter().find(|(served, _)| *served == op) else {
            return simple(Err(error::error(
                "unknown_operation",
                format!("{} is not served by this runtime yet.", request.op),
                Some("/op"),
                json!({"op": request.op}),
            )));
        };
        if !needed.is_empty() && !needed.iter().any(|capability| caller.has(*capability)) {
            return simple(Err(error::error(
                "capability_denied",
                "This client lacks the capability the operation needs.",
                None,
                json!({"capability": needed[0].as_str()}),
            )));
        }
        let shared = &self.shared;
        match op {
            OperationName::RuntimeStatus => ops::runtime_status(shared, &request.params).await,
            OperationName::ClientEnrollStatus => simple(self.enroll_status(&request).await),
            OperationName::ClientList => {
                enrollment::client_list(shared, &caller, &request.params).await
            }
            OperationName::CommandList => ops::command_list(shared, &caller, &request.params).await,
            OperationName::CommandShow => ops::command_show(shared, &caller, &request.params).await,
            OperationName::CommandSource => {
                ops::command_source(shared, &caller, &request.params).await
            }
            OperationName::CommandRevisions => {
                ops::command_revisions(shared, &caller, &request.params).await
            }
            OperationName::CommandGraph => {
                crate::flows::graph::command_graph(shared, &caller, &request.params).await
            }
            OperationName::CommandDependents => {
                crate::flows::graph::command_dependents(shared, &caller, &request.params).await
            }
            OperationName::RootList => ops::root_list(shared, &caller, &request.params).await,
            OperationName::ProfileList => {
                profiles::profile_list(shared, &caller, &request.params).await
            }
            OperationName::ProfileShow => {
                profiles::profile_show(shared, &caller, &request.params).await
            }
            OperationName::ProfileSave => profiles::profile_save(shared, &caller, &request).await,
            OperationName::ProfileDelete => {
                profiles::profile_delete(shared, &caller, &request).await
            }
            OperationName::RequestCreate => {
                crate::requests::request_create(shared, &caller, &request).await
            }
            OperationName::RequestStatus => {
                crate::requests::request_status(shared, &caller, &request.params).await
            }
            OperationName::StateList => keeping::state_list(shared, &caller, &request.params).await,
            OperationName::StateRead => keeping::state_read(shared, &caller, &request.params).await,
            OperationName::SecretList => {
                secrets::secret_list(shared, &caller, &request.params).await
            }
            OperationName::SecretImport => {
                crate::imports::secret_import(shared, &caller, &request).await
            }
            OperationName::SecretAdd => crate::typed::secret_add(shared, &caller, &request).await,
            OperationName::RetentionShow => {
                keeping::retention_show(shared, &caller, &request.params).await
            }
            OperationName::ExportStatus => {
                exports::export_status(shared, &caller, &request.params).await
            }
            OperationName::ExportRaycast => {
                exports::export_raycast(shared, &caller, &request).await
            }
            OperationName::KeyRecord => {
                crate::keys::key_record(shared, &caller, &request.params).await
            }
            OperationName::ProposalCreate => {
                proposals::serve(shared, &caller, &request, proposals::Kind::Create).await
            }
            OperationName::ProposalUpdate => {
                proposals::serve(shared, &caller, &request, proposals::Kind::Update).await
            }
            OperationName::ProposalAdopt => {
                proposals::serve(shared, &caller, &request, proposals::Kind::Adopt).await
            }
            OperationName::ProposalArchive => {
                proposals::serve(shared, &caller, &request, proposals::Kind::Archive).await
            }
            OperationName::RunPreview => ops::run_preview(shared, &caller, &request.params).await,
            OperationName::RunRequest => ops::run_request(shared, &caller, &request).await,
            OperationName::RunStatus => ops::run_status(shared, &caller, &request.params).await,
            OperationName::RunOutput => ops::run_output(shared, &caller, &request.params).await,
            OperationName::RunCancel => ops::run_cancel(shared, &caller, &request.params).await,
            OperationName::RunSteps => {
                crate::flows::steps::run_steps(shared, &caller, &request.params).await
            }
            OperationName::OfferList => {
                crate::flows::person::offer_list(shared, &caller, &request.params).await
            }
            OperationName::ResultGet => results::result_get(shared, &caller, &request.params).await,
            OperationName::ArtifactList => {
                artifacts::artifact_list(shared, &caller, &request.params).await
            }
            OperationName::ArtifactRead => {
                artifacts::artifact_read(shared, &caller, &request.params).await
            }
            OperationName::RunWatch => simple(self.run_watch(&caller, &request).await),
            OperationName::EventsWatch => simple(self.events_watch(&caller, &request).await),
            OperationName::SubscriptionCancel => simple(self.cancel_subscription(&request).await),
            OperationName::HistoryList => {
                history::history_list(shared, &caller, &request.params).await
            }
            OperationName::ProblemList => {
                crate::problems::problem_list(shared, &caller, &request.params).await
            }
            OperationName::ProblemShow => {
                crate::problems::problem_show(shared, &caller, &request.params).await
            }
            OperationName::ScheduleList => {
                schedules::schedule_list(shared, &caller, &request.params).await
            }
            OperationName::ScheduleShow => {
                schedules::schedule_show(shared, &caller, &request.params).await
            }
            OperationName::ExampleList => {
                examples::example_list(shared, &caller, &request.params).await
            }
            OperationName::ExamplePut => examples::example_put(shared, &caller, &request).await,
            OperationName::ExampleRemove => {
                examples::example_remove(shared, &caller, &request).await
            }
            OperationName::VerifyRequest => {
                verification::verify_request(shared, &caller, &request).await
            }
            OperationName::VerifyStatus => {
                verification::verify_status(shared, &caller, &request.params).await
            }
            OperationName::RepairBuild => repair::build(shared, &caller, &request).await,
            OperationName::RepairGet => simple(repair::get(shared, &caller, &request.params).await),
            OperationName::DoctorReport => doctor::report(shared, &caller, &request.params).await,
            OperationName::LogRead => ops::log_read(shared, &request.params).await,
            OperationName::DoctorProbe => doctor::probe(shared, &caller, &request.params).await,
            OperationName::AppOpen => opening::app_open(shared, &caller, &request.params).await,
            _ => simple(Err(error::error(
                "unknown_operation",
                format!("{} is not served by this runtime yet.", request.op),
                Some("/op"),
                json!({"op": request.op}),
            ))),
        }
    }

    /// `run.watch`: opens a subscription to a run the caller can observe. Its events start once
    /// the response is queued: the stored chunks after `after_seq`, then each change as its
    /// commit returns, `run.ended` and `subscription.ended` once the run has ended.
    async fn run_watch(
        self: &Arc<Self>,
        caller: &Caller,
        request: &Request,
    ) -> Result<Map<String, Value>, Box<ProtocolError>> {
        let params: RunWatchParams = ops::parse_params(&request.params)?;
        // Subscribed before the run is read, so no change after the read is missed, and before
        // the capabilities are read again, so no withdrawal after that read is missed.
        let changes = self.shared.run_changes.subscribe();
        let withdrawals = self.shared.grant_withdrawals.subscribe();
        let caller = grants::in_force(&self.shared, caller).await?;
        let (row, reach) = ops::reached_run(&self.shared, &caller, params.run_id.clone()).await?;
        // A flow's rows as the subscription opens, read after the subscription to its changes,
        // which `run.steps` reads; only a later change is sent.
        let steps = if row.flow {
            let (rows, file) =
                crate::flows::steps::rows_now(&self.shared, &row.run_id, Default::default()).await;
            Some(subscriptions::StepWatch {
                rows: subscriptions::step_rows(rows.unwrap_or_default()),
                file,
            })
        } else {
            None
        };
        let subscription_id = {
            let mut random = [0u8; 10];
            platform::random_bytes(&mut random).map_err(|e| ops::internal(e.to_string()))?;
            ids::encode("sub_", self.shared.now_ms(), &random)
        };
        let (stop, stop_rx) = oneshot::channel();
        let (start, start_rx) = oneshot::channel();
        {
            let mut state = self.state.lock().unwrap_or_else(PoisonError::into_inner);
            if state.subscriptions.len() as u64 >= MAX_SUBSCRIPTIONS {
                return Err(error::error(
                    "session_busy",
                    "The session holds as many subscriptions as it may.",
                    None,
                    json!({"limit": MAX_SUBSCRIPTIONS}),
                ));
            }
            state.subscriptions.insert(subscription_id.clone(), stop);
            state.after_answer.insert(request.id.clone(), start);
        }
        let session = Arc::downgrade(self);
        let ended_id = subscription_id.clone();
        let watch = RunWatch {
            shared: Arc::clone(&self.shared),
            emitter: Emitter::new(
                subscription_id.clone(),
                u32::try_from(self.negotiated()).unwrap_or(PROTOCOL_VERSION),
                self.out.clone(),
                Arc::clone(&self.pending_events),
            ),
            run_id: row.run_id.clone(),
            include_output: observation::sends_output(params.include_output.unwrap_or(true), reach),
            after_seq: params.after_seq.unwrap_or(0),
            state: row.state.clone(),
            changes,
            start: start_rx,
            stop: stop_rx,
            closed: self.close.subscribe(),
            on_end: Box::new(move || {
                if let Some(session) = session.upgrade() {
                    session
                        .state
                        .lock()
                        .unwrap_or_else(PoisonError::into_inner)
                        .subscriptions
                        .remove(&ended_id);
                }
            }),
            through: reach.granted_apart().map(|capability| Through {
                principal_id: caller.principal.principal_id.clone(),
                capability,
                withdrawals,
            }),
            steps,
        };
        tokio::spawn(watch.serve());
        ops::to_map(&RunWatchResult {
            subscription_id,
            state: ops::run_state(&row.state),
        })
    }

    /// `events.watch`: the `schedules` topic, which delivers `schedule.changed` whenever a listed
    /// schedule's state, revision or next due instant changes, or a schedule is proposed. It is
    /// the one topic this runtime serves; a request naming another subscribes to nothing.
    async fn events_watch(
        self: &Arc<Self>,
        caller: &Caller,
        request: &Request,
    ) -> Result<Map<String, Value>, Box<ProtocolError>> {
        let params: EventsWatchParams = ops::parse_params(&request.params)?;
        let topic = match params.topics.as_slice() {
            [topic @ (Topic::Schedules | Topic::Attention)] => *topic,
            _ => {
                return Err(error::error(
                    "invalid_params",
                    "This runtime serves the schedules or the attention topic, one per subscription.",
                    Some("/params/topics"),
                    json!({}),
                ));
            }
        };
        let needed = match topic {
            Topic::Attention => Capability::RunsObserveAll,
            _ => Capability::CatalogueRead,
        };
        if !caller.has(needed) {
            return Err(error::error(
                "capability_denied",
                format!("The {} topic needs {}.", topic.as_str(), needed.as_str()),
                None,
                json!({"capability": needed.as_str()}),
            ));
        }
        // Subscribed before what the topic reports is read, so no change after the read is
        // missed.
        let schedule_changes = self.shared.schedule_changes.subscribe();
        let attention_changes = self.shared.notified.changes();
        let run_changes = self.shared.run_changes.subscribe();
        let seen = match topic {
            Topic::Attention => {
                Seen::Attention(self.shared.attention_items().await.map_err(ops::internal)?)
            }
            _ => Seen::Schedules(subscriptions::seen(&schedules::cores(&self.shared).await?)),
        };
        let subscription_id = {
            let mut random = [0u8; 10];
            platform::random_bytes(&mut random).map_err(|e| ops::internal(e.to_string()))?;
            ids::encode("sub_", self.shared.now_ms(), &random)
        };
        let (stop, stop_rx) = oneshot::channel();
        let (start, start_rx) = oneshot::channel();
        {
            let mut state = self.state.lock().unwrap_or_else(PoisonError::into_inner);
            if state.subscriptions.len() as u64 >= MAX_SUBSCRIPTIONS {
                return Err(error::error(
                    "session_busy",
                    "The session holds as many subscriptions as it may.",
                    None,
                    json!({"limit": MAX_SUBSCRIPTIONS}),
                ));
            }
            state.subscriptions.insert(subscription_id.clone(), stop);
            state.after_answer.insert(request.id.clone(), start);
        }
        let session = Arc::downgrade(self);
        let ended_id = subscription_id.clone();
        let emitter = Emitter::new(
            subscription_id.clone(),
            u32::try_from(self.negotiated()).unwrap_or(PROTOCOL_VERSION),
            self.out.clone(),
            Arc::clone(&self.pending_events),
        );
        let on_end: Box<dyn FnOnce() + Send + Sync> = Box::new(move || {
            if let Some(session) = session.upgrade() {
                session
                    .state
                    .lock()
                    .unwrap_or_else(PoisonError::into_inner)
                    .subscriptions
                    .remove(&ended_id);
            }
        });
        match seen {
            Seen::Attention(seen) => {
                tokio::spawn(
                    AttentionWatch {
                        shared: Arc::clone(&self.shared),
                        emitter,
                        seen,
                        notified: attention_changes,
                        runs: run_changes,
                        start: start_rx,
                        stop: stop_rx,
                        closed: self.close.subscribe(),
                        on_end,
                    }
                    .serve(),
                );
            }
            Seen::Schedules(seen) => {
                tokio::spawn(
                    ScheduleWatch {
                        shared: Arc::clone(&self.shared),
                        emitter,
                        seen,
                        changes: schedule_changes,
                        start: start_rx,
                        stop: stop_rx,
                        closed: self.close.subscribe(),
                        on_end,
                    }
                    .serve(),
                );
            }
        }
        ops::to_map(&EventsWatchResult { subscription_id })
    }

    /// `subscription.cancel`: the subscription's `subscription.ended`, with reason `cancelled`,
    /// is queued before the response.
    async fn cancel_subscription(
        &self,
        request: &Request,
    ) -> Result<Map<String, Value>, Box<ProtocolError>> {
        let params: SubscriptionCancelParams = ops::parse_params(&request.params)?;
        let stop = self
            .state
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .subscriptions
            .remove(&params.subscription_id);
        let Some(stop) = stop else {
            return Err(error::error(
                "not_found",
                "No subscription of this session has that ID.",
                Some("/params/subscription_id"),
                json!({"resource": "subscription"}),
            ));
        };
        subscriptions::end(stop, EndedReason::Cancelled).await;
        ops::to_map(&SubscriptionCancelResult {
            subscription_id: params.subscription_id,
            ended: true,
        })
    }

    /// A human decision, or `run.pending`: refused on the protocol endpoint whatever the
    /// principal; on the approval endpoint, served after the session said hello and the process
    /// holding the connection is confirmed to be the one that was verified.
    async fn human_decision(
        self: &Arc<Self>,
        request: &Request,
    ) -> Result<Map<String, Value>, Box<ProtocolError>> {
        let Endpoint::Approval { identity, socket } = &self.endpoint else {
            return Err(error::simple(
                "approval_channel_required",
                "Human decisions are made in the app.",
            ));
        };
        let authenticated = matches!(
            self.state
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .phase,
            Phase::Authenticated(_)
        );
        if !authenticated {
            return Err(error::error(
                "session_not_ready",
                "Say hello first.",
                None,
                json!({"state": "connected"}),
            ));
        }
        // Checked again here, next to the decision: the frame was checked when it arrived, and
        // the process may have been replaced while the decision waited its turn.
        if !self
            .shared
            .peer_verifier
            .same_peer(socket.as_fd(), identity)
        {
            let close = self.close.clone();
            tokio::spawn(async move {
                tokio::time::sleep(Duration::from_millis(50)).await;
                let _ = close.send(true);
            });
            return Err(peer_replaced(&self.shared.log));
        }
        // The decision travels with every store hold it makes, so its own commit resolves the
        // refused decisions it makes again; a refusal records its problem before it is answered.
        let deciding = crate::problems::deciding(&request.op, &request.params);
        let answer = match deciding.clone() {
            Some(deciding) => {
                crate::problems::DECIDING
                    .scope(
                        deciding,
                        decisions::handle(&self.shared, &request.op, &request.params),
                    )
                    .await
            }
            None => decisions::handle(&self.shared, &request.op, &request.params).await,
        };
        match &answer {
            Ok(_) => {
                if let Some(deciding) = deciding {
                    crate::problems::resolve_decided(&self.shared, deciding).await;
                }
            }
            Err(error) => {
                crate::problems::record_refusal(&self.shared, &request.op, &request.params, error)
                    .await;
            }
        }
        answer
    }

    /// `client.enroll.status`, proven over this session's ID and the challenge its hello gave.
    async fn enroll_status(
        self: &Arc<Self>,
        request: &Request,
    ) -> Result<Map<String, Value>, Box<ProtocolError>> {
        let challenge = self
            .state
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .hello_challenge
            .clone();
        enrollment::status(&self.shared, &self.session_id, challenge, &request.params).await
    }

    /// Whether the process holding an approval-endpoint connection is still the one the verifier
    /// judged (`spec/decisions/0005-verify-approval-peers-from-the-audit-token.md`). Always true
    /// on the protocol endpoint, which verifies no process.
    fn still_verified(&self) -> bool {
        match &self.endpoint {
            Endpoint::Protocol => true,
            Endpoint::Approval { identity, socket } => self
                .shared
                .peer_verifier
                .same_peer(socket.as_fd(), identity),
        }
    }

    /// `session.authenticate`: the proof over this session's challenge, under the key the
    /// principal's row holds, checked against the chain's enrollment.
    async fn authenticate(
        self: &Arc<Self>,
        request: &Request,
    ) -> Result<Map<String, Value>, Box<ProtocolError>> {
        let params: SessionAuthenticateParams = ops::parse_params(&request.params)?;
        let challenge = {
            let state = self.state.lock().unwrap_or_else(PoisonError::into_inner);
            match &state.phase {
                Phase::Greeted { challenge, .. } => challenge.clone(),
                _ => {
                    return Err(error::error(
                        "session_not_ready",
                        "The session is already authenticated.",
                        None,
                        json!({"state": "authenticated"}),
                    ));
                }
            }
        };
        let principal_id = params.principal_id.clone();
        let lookup_id = principal_id.clone();
        // Named before the store is read, so a revocation committed after the read finds this
        // session and closes it; one committed before the read refuses it below.
        *self
            .principal
            .lock()
            .unwrap_or_else(PoisonError::into_inner) = Some(principal_id.clone());
        let now = self.shared.now_ms();
        let looked_up = self
            .shared
            .with_store(move |store| {
                store.settle_expired_enrollments(now)?;
                let records = store.records()?;
                let row = store.principal(&lookup_id)?;
                let request = store.enrollment_of(&lookup_id)?;
                Ok::<_, overcoil_store::chain::StoreError>((records, row, request))
            })
            .await
            .map_err(|e| {
                error::error(
                    "internal_error",
                    "The store could not be read.",
                    None,
                    json!({"incident": e}),
                )
            })
            .and_then(|read| {
                read.map_err(|e| {
                    error::error(
                        "internal_error",
                        "The store could not be read.",
                        None,
                        json!({"incident": e.to_string()}),
                    )
                })
            });
        let (records, row, request) = match looked_up {
            Ok(read) => read,
            Err(error) => {
                *self
                    .principal
                    .lock()
                    .unwrap_or_else(PoisonError::into_inner) = None;
                return Err(error);
            }
        };
        let chain = ChainView::new(&records);
        let verdict: Result<Principal, Box<ProtocolError>> =
            match (chain.enrollment(&principal_id), row) {
                (None, _) if chain.principal_revoked(&principal_id) => Err(error::simple(
                    "client_revoked",
                    "This client\u{2019}s enrollment was revoked.",
                )),
                (None, Some(_)) if request.is_some() => {
                    Err(enrollment::not_enrolled_yet(request.as_ref()))
                }
                (None, _) | (Some(_), None) => Err(error::error(
                    "client_not_enrolled",
                    "No enrolled client has that ID.",
                    None,
                    json!({"reason": "unknown_principal"}),
                )),
                (Some(enrollment), Some(row)) => {
                    if auth::verify_proof(
                        &row.key,
                        &self.session_id,
                        &principal_id,
                        &challenge,
                        &params.proof,
                    ) {
                        Ok(Principal {
                            principal_id: principal_id.clone(),
                            name: enrollment.payload.name.clone(),
                            kind: enrollment.payload.client_kind,
                            display_name: row.display_name.clone(),
                            // Its standing now: the enrollment's set and every grant in force.
                            capabilities: chain
                                .capabilities_in_force(&principal_id)
                                .unwrap_or_else(|| enrollment.payload.capabilities.clone()),
                            writable_roots: enrollment.payload.writable_roots.clone(),
                        })
                    } else {
                        Err(error::simple(
                            "authentication_failed",
                            "The proof doesn\u{2019}t verify.",
                        ))
                    }
                }
            };
        match verdict {
            Ok(principal) => {
                self.shared.saw(&principal.principal_id);
                let caller = Caller {
                    principal: principal.clone(),
                };
                let operations = served_operations(&caller);
                self.state
                    .lock()
                    .unwrap_or_else(PoisonError::into_inner)
                    .phase = Phase::Authenticated(caller);
                let result = SessionAuthenticateResult {
                    principal,
                    operations,
                };
                serde_json::to_value(&result)
                    .ok()
                    .and_then(|v| v.as_object().cloned())
                    .ok_or_else(|| {
                        error::simple("internal_error", "The result could not be serialized.")
                    })
            }
            Err(error) => {
                *self
                    .principal
                    .lock()
                    .unwrap_or_else(PoisonError::into_inner) = None;
                let failures = {
                    let mut state = self.state.lock().unwrap_or_else(PoisonError::into_inner);
                    match &mut state.phase {
                        Phase::Greeted { failures, .. } => {
                            *failures += 1;
                            *failures
                        }
                        _ => 0,
                    }
                };
                if failures >= MAX_AUTHENTICATION_FAILURES {
                    // The response goes out first; the reader then closes the connection.
                    let close = self.close.clone();
                    tokio::spawn(async move {
                        tokio::time::sleep(Duration::from_millis(50)).await;
                        let _ = close.send(true);
                    });
                }
                Err(error)
            }
        }
    }
}

/// The refusal of a frame from a process that is no longer the verified one, recorded on
/// standard error and in the log. The connection closes after it.
fn peer_replaced(log: &crate::runtime_log::RuntimeLog) -> Box<ProtocolError> {
    eprintln!(
        "overcoil-runtime: approval endpoint refused a frame: {}",
        platform::PeerRejection::PeerReplaced
    );
    log.record(&platform::PeerRejection::PeerReplaced.log_event());
    error::simple(
        "approval_channel_rejected",
        "The process holding the connection is not the one that was verified.",
    )
}

/// The served operations a caller's capabilities allow.
fn served_operations(caller: &Caller) -> Vec<String> {
    SERVED
        .iter()
        .filter(|(_, needed)| needed.is_empty() || needed.iter().any(|c| caller.has(*c)))
        .map(|(op, _)| op.as_str().to_owned())
        .collect()
}

fn envelope_id(object: &Map<String, Value>) -> Option<String> {
    object
        .get("id")
        .and_then(Value::as_str)
        .filter(|id| envelope::is_message_id(id))
        .map(str::to_owned)
}

/// What an `events.watch` subscription reports from: the count or the schedules when the
/// response was built.
enum Seen {
    Attention(u64),
    Schedules(subscriptions::Seen),
}

/// The refusal of a new run while the runtime drains: it takes none, requested or verifying,
/// from any principal (`spec/policy/decisions.md`, draining).
pub(crate) fn draining() -> Box<ProtocolError> {
    error::simple(
        "shutting_down",
        "The runtime is draining for an uninstall or update and takes no new runs.",
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn response(result: Map<String, Value>) -> Response {
        Response {
            protocol: PROTOCOL_VERSION,
            tag: ResponseTag::Response,
            id: Some("m1".to_owned()),
            ok: true,
            result: Some(result),
            error: None,
            request_id: None,
            deduplicated: None,
        }
    }

    fn decoded(bytes: &[u8]) -> (usize, Value) {
        let found = frame::decode(bytes).unwrap().unwrap();
        assert_eq!(found.consumed, bytes.len());
        (
            found.payload.len(),
            serde_json::from_slice(found.payload).unwrap(),
        )
    }

    /// A response a frame carries goes out as it is.
    #[test]
    fn a_response_within_the_frame_bound_is_sent_as_it_is() {
        let mut result = Map::new();
        result.insert("text".to_owned(), json!("x".repeat(1024)));
        let sent = response(result);
        let (_, payload) = decoded(&response_frame(&sent));
        assert_eq!(payload, serde_json::to_value(&sent).unwrap());
    }

    /// A response no frame carries is answered with `too_large` for the same request, never
    /// with nothing, and the refusal itself fits a frame.
    #[test]
    fn a_response_past_the_frame_bound_is_answered_with_too_large() {
        let mut result = Map::new();
        result.insert(
            "text".to_owned(),
            json!("x".repeat(MAX_FRAME_BYTES as usize)),
        );
        let (length, payload) = decoded(&response_frame(&response(result)));
        assert!(length < MAX_FRAME_BYTES as usize);
        assert_eq!(payload["id"], "m1");
        assert_eq!(payload["ok"], false);
        assert!(payload.get("result").is_none_or(Value::is_null));
        assert_eq!(payload["error"]["code"], "too_large");
        assert_eq!(payload["error"]["field"], Value::Null);
        assert_eq!(
            payload["error"]["details"],
            json!({"limit": MAX_FRAME_BYTES, "unit": "bytes"})
        );
    }
}
