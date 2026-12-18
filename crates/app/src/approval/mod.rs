//! The approval-channel client: the one connection through which a human decision reaches the
//! runtime (`spec/protocol/transport.md`, `spec/policy/`). It connects to the approval
//! endpoint after the client-side checks, says hello, sends decisions and reads their results.
//!
//! Nothing here authenticates: the runtime identifies this process by its code signature
//! before it reads the first frame, and refuses the connection with `approval_channel_rejected`
//! otherwise. The client reports that refusal as [`ClientError::Rejected`] and makes no other
//! attempt.

use std::fmt;
use std::io::{self, Read, Write};
use std::os::unix::fs::{FileTypeExt, MetadataExt};
use std::os::unix::net::UnixStream;
use std::path::Path;
use std::time::{Duration, Instant};

use serde_json::{Map, Value, json};

pub mod connection;
pub use connection::{Connection, SharedConnection};

use crate::client::transport::peer_closed;
use overcoil_protocol::PROTOCOL_VERSION;
use overcoil_protocol::decisions::{
    ADMISSION_FORECAST, AdmissionDecision, AdmissionForecastParams, AdmissionForecastResult,
    CLIENT_PENDING, CapabilityDecision, ClientPendingParams, ClientPendingResult, DECISION_ADMIT,
    DECISION_ANSWER_WAIT, DECISION_ARCHIVE_COMMAND, DECISION_ARTIFACT, DECISION_CHALLENGE,
    DECISION_COMMAND_SETTINGS, DECISION_CONFIRM_RUN, DECISION_DECLINE_REQUEST,
    DECISION_DISABLE_COMMAND, DECISION_DISMISS_OFFER, DECISION_DRAIN, DECISION_ENROLL_CLIENT,
    DECISION_GRANT_CAPABILITY, DECISION_PROFILE_DELETE, DECISION_PROFILE_SAVE, DECISION_RECOVER,
    DECISION_REGISTER_ROOT, DECISION_REJECT, DECISION_REJECT_CLIENT, DECISION_REMOVE_ROOT,
    DECISION_REQUEST_NOTIFICATIONS, DECISION_RESTORE_COMMAND, DECISION_RETENTION,
    DECISION_REVOKE_ADMISSION, DECISION_REVOKE_CLIENT, DECISION_SCHEDULE, DECISION_SECRET_ADD,
    DECISION_SECRET_IMPORT, DECISION_SECRET_REMOVE, DECISION_SECRET_SET,
    DECISION_SHARE_REPAIR_PACKAGE, DECISION_SKIP_CLEANUP, DECISION_STATE_RESET,
    DECISION_TAKE_OFFER, DECISION_UNDRAIN, DECISION_VERIFY_PROPOSAL, DECISION_WITHDRAW_CAPABILITY,
    DecisionAdmitParams, DecisionAdmitResult, DecisionAnswerWaitParams, DecisionAnswerWaitResult,
    DecisionArchiveCommandParams, DecisionArchiveCommandResult, DecisionArtifactParams,
    DecisionArtifactResult, DecisionChallengeParams, DecisionChallengeResult,
    DecisionCommandSettingsParams, DecisionCommandSettingsResult, DecisionConfirmRunParams,
    DecisionConfirmRunResult, DecisionDeclineRequestParams, DecisionDeclineRequestResult,
    DecisionDisableCommandParams, DecisionDisableCommandResult, DecisionDismissOfferParams,
    DecisionDismissOfferResult, DecisionDrainParams, DecisionDrainResult,
    DecisionEnrollClientParams, DecisionEnrollClientResult, DecisionGrantCapabilityParams,
    DecisionGrantCapabilityResult, DecisionProfileDeleteParams, DecisionProfileResult,
    DecisionProfileSaveParams, DecisionRecoverParams, DecisionRecoverResult,
    DecisionRegisterRootParams, DecisionRegisterRootResult, DecisionRejectClientParams,
    DecisionRejectClientResult, DecisionRejectParams, DecisionRejectResult,
    DecisionRemoveRootParams, DecisionRemoveRootResult, DecisionRequestNotificationsParams,
    DecisionRequestNotificationsResult, DecisionRestoreCommandParams, DecisionRestoreCommandResult,
    DecisionRetentionResult, DecisionRevokeAdmissionParams, DecisionRevokeAdmissionResult,
    DecisionRevokeClientParams, DecisionRevokeClientResult, DecisionScheduleParams,
    DecisionScheduleResult, DecisionSecretAddParams, DecisionSecretAddResult,
    DecisionSecretImportParams, DecisionSecretImportResult, DecisionSecretRemoveParams,
    DecisionSecretRemoveResult, DecisionSecretSetParams, DecisionSecretSetResult,
    DecisionShareRepairPackageParams, DecisionShareRepairPackageResult, DecisionSkipCleanupParams,
    DecisionSkipCleanupResult, DecisionStateResetParams, DecisionStateResetResult,
    DecisionTakeOfferParams, DecisionTakeOfferResult, DecisionUndrainParams, DecisionUndrainResult,
    DecisionVerifyProposalParams, DecisionWithdrawCapabilityParams,
    DecisionWithdrawCapabilityResult, EnrollmentDecision, ProfileDeleteDecision,
    ProfileSaveDecision, REQUEST_PENDING, RUN_PENDING, RecoveryDecision, RequestPendingParams,
    RequestPendingResult, RetentionChoice, RootDecision, RunPendingParams, RunPendingResult,
    RunningFlows, SETTINGS_SET, ScheduleChoice, SecretDecision, SecretImportDecision,
    SettingChange, UPDATE_STATUS, UpdateStatusParams, UpdateStatusResult,
};
use overcoil_protocol::decisions::{
    DECISION_SET_BUTTONS, DECISION_SET_SCHEDULE_TIMING, DECISION_WRITE_REPAIR_FILE,
    DecisionSetButtonsParams, DecisionSetButtonsResult, DecisionSetScheduleTimingParams,
    DecisionSetScheduleTimingResult, DecisionWriteRepairFileParams, DecisionWriteRepairFileResult,
    SetButtonsDecision, SetScheduleTimingDecision,
};
use overcoil_protocol::decisions::{
    DECISION_SETTINGS, DecisionSettingsParams, DecisionSettingsResult, SETTINGS_PENDING,
    SettingsPendingParams, SettingsPendingResult,
};
use overcoil_protocol::envelope::{Event, ProtocolError, Response};
use overcoil_protocol::frame::{self, MAX_FRAME_BYTES};
use overcoil_protocol::ops::{
    Capability, ClientEnrollBeginParams, ClientEnrollBeginResult, EventName, OperationName,
    Principal, RuntimeStatusResult, SessionHelloResult, VerifyRequestResult,
};
use overcoil_protocol::presence::PresenceAssertion;
use overcoil_protocol::starting::{RUNTIME_STARTING, StartingRetry};

/// The longest endpoint path, in bytes: the socket address limit less its terminating NUL.
pub const MAX_SOCKET_PATH_BYTES: usize = 103;

/// How long the client waits for the `session.hello` response, and for any later response.
pub const RESPONSE_TIMEOUT: Duration = Duration::from_secs(5);

/// The `runtime_unavailable` reasons of `spec/protocol/transport.md`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum UnavailableReason {
    SocketPathTooLong,
    SocketMissing,
    SocketUntrusted,
    ConnectionRefused,
    HandshakeTimeout,
    ConnectionClosed,
}

impl UnavailableReason {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::SocketPathTooLong => "socket_path_too_long",
            Self::SocketMissing => "socket_missing",
            Self::SocketUntrusted => "socket_untrusted",
            Self::ConnectionRefused => "connection_refused",
            Self::HandshakeTimeout => "handshake_timeout",
            Self::ConnectionClosed => "connection_closed",
        }
    }
}

/// Why the client could not reach the runtime, could not be served, or got an error.
#[derive(Debug)]
pub enum ClientError {
    /// `runtime_unavailable` with its reason.
    Unavailable(UnavailableReason),
    /// The runtime refused this process on the approval endpoint.
    Rejected,
    /// The runtime answered a request with an error.
    Protocol(Box<ProtocolError>),
    /// A frame or envelope from the runtime broke the protocol's rules.
    Malformed(String),
    Io(io::Error),
    /// The session had ended before the request reached the runtime: the runtime closed it, or
    /// said it would with `session.closing`, before the request was written, or the write
    /// failed and nothing of a response followed. The runtime never read the request, so sending
    /// it again on a new session is not a second submission.
    Unsent,
}

impl fmt::Display for ClientError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Unavailable(reason) => write!(f, "runtime_unavailable: {}", reason.as_str()),
            Self::Rejected => f.write_str(
                "approval_channel_rejected: the runtime could not verify this process\u{2019}s code signature",
            ),
            Self::Protocol(error) => write!(f, "{}: {}", error.code, error.message),
            Self::Malformed(detail) => write!(f, "the runtime broke the protocol: {detail}"),
            Self::Io(error) => write!(f, "{error}"),
            Self::Unsent => {
                f.write_str("the runtime closed the connection before the request reached it")
            }
        }
    }
}

impl std::error::Error for ClientError {}

impl From<io::Error> for ClientError {
    fn from(error: io::Error) -> Self {
        Self::Io(error)
    }
}

/// The client-side check before connecting: the path fits, exists, is a socket the given user
/// owns and is not a symbolic link.
pub fn check_endpoint(path: &Path, own_uid: u32) -> Result<(), UnavailableReason> {
    if path.as_os_str().len() > MAX_SOCKET_PATH_BYTES {
        return Err(UnavailableReason::SocketPathTooLong);
    }
    let meta = match std::fs::symlink_metadata(path) {
        Ok(meta) => meta,
        Err(error) if error.kind() == io::ErrorKind::NotFound => {
            return Err(UnavailableReason::SocketMissing);
        }
        Err(_) => return Err(UnavailableReason::SocketUntrusted),
    };
    if meta.file_type().is_symlink() || !meta.file_type().is_socket() || meta.uid() != own_uid {
        return Err(UnavailableReason::SocketUntrusted);
    }
    Ok(())
}

/// Passes over the operating system's refusal of a socket timeout on a connection the peer has
/// closed ([`peer_closed`]): a closed connection can't block a read or a write, and its buffered
/// frames are read as they would be with the timeout.
fn set_timeout(result: io::Result<()>) -> io::Result<()> {
    match result {
        Err(error) if !peer_closed(&error) => Err(error),
        _ => Ok(()),
    }
}

/// Whether a write failed because the runtime had closed the connection.
fn closed(error: &io::Error) -> bool {
    matches!(
        error.kind(),
        io::ErrorKind::BrokenPipe | io::ErrorKind::ConnectionReset
    )
}

/// Whether a read ended because the runtime had closed the connection: the end of the stream,
/// or a reset, which Linux reports when the runtime closed with a request it never read.
fn ended(error: &io::Error) -> bool {
    error.kind() == io::ErrorKind::UnexpectedEof || closed(error)
}

/// A session on the approval endpoint, from a successful hello until it is dropped.
pub struct ApprovalClient {
    stream: UnixStream,
    buffer: Vec<u8>,
    next_id: u64,
    principal: Principal,
    operations: Vec<String>,
    runtime_version: String,
    /// How requests the runtime answers with `runtime_starting` are sent again.
    starting_retry: StartingRetry,
    /// The events a subscription delivered while a response was awaited, oldest first.
    events: Vec<Event>,
    /// How many requests were written in full, each one the runtime may have read.
    written: u64,
    /// Whether the runtime sent `session.closing`, after which it reads nothing more.
    closing: bool,
}

impl fmt::Debug for ApprovalClient {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ApprovalClient")
            .field("principal", &self.principal.name)
            .finish()
    }
}

impl ApprovalClient {
    /// Checks the endpoint, connects and says hello. `own_uid` is the calling process's user
    /// ID, which the socket's owner must equal.
    pub fn connect(path: &Path, own_uid: u32, client_version: &str) -> Result<Self, ClientError> {
        check_endpoint(path, own_uid).map_err(ClientError::Unavailable)?;
        let stream = match UnixStream::connect(path) {
            Ok(stream) => stream,
            Err(error) if error.kind() == io::ErrorKind::ConnectionRefused => {
                return Err(ClientError::Unavailable(
                    UnavailableReason::ConnectionRefused,
                ));
            }
            Err(error) if error.kind() == io::ErrorKind::NotFound => {
                return Err(ClientError::Unavailable(UnavailableReason::SocketMissing));
            }
            Err(error) => return Err(ClientError::Io(error)),
        };
        Self::handshake(stream, client_version)
    }

    /// Says hello on a stream already connected to the approval endpoint: the second half of
    /// [`connect`](Self::connect), for a caller that made the client-side checks itself.
    pub fn handshake(stream: UnixStream, client_version: &str) -> Result<Self, ClientError> {
        set_timeout(stream.set_read_timeout(Some(RESPONSE_TIMEOUT)))?;
        set_timeout(stream.set_write_timeout(Some(RESPONSE_TIMEOUT)))?;
        let mut client = Self {
            stream,
            buffer: Vec::new(),
            next_id: 1,
            events: Vec::new(),
            principal: Principal {
                principal_id: String::new(),
                name: String::new(),
                kind: overcoil_protocol::ops::ClientKind::App,
                display_name: String::new(),
                capabilities: Vec::new(),
                writable_roots: Vec::new(),
            },
            operations: Vec::new(),
            runtime_version: String::new(),
            starting_retry: StartingRetry::SPECIFIED,
            written: 0,
            closing: false,
        };
        let hello = client.call_hello(client_version)?;
        let Some(principal) = hello.principal else {
            return Err(ClientError::Malformed(
                "the approval endpoint\u{2019}s hello carries no principal".to_owned(),
            ));
        };
        client.principal = principal;
        client.operations = hello.operations;
        client.runtime_version = hello.runtime_version;
        Ok(client)
    }

    /// The app principal the runtime identified this session as.
    pub fn principal(&self) -> &Principal {
        &self.principal
    }

    /// How many requests this session wrote in full. A request counted here may have reached
    /// the runtime, so it is never sent again on another session.
    pub fn requests_written(&self) -> u64 {
        self.written
    }

    /// The operations the hello listed.
    pub fn operations(&self) -> &[String] {
        &self.operations
    }

    /// The runtime's product version, as the hello reported it; informational only
    /// (`spec/protocol/transport.md`, version negotiation).
    pub fn runtime_version(&self) -> &str {
        &self.runtime_version
    }

    /// Replaces the specified interval and bound for requests the runtime answers with
    /// `runtime_starting`, so a test need not wait the whole bound.
    pub fn set_starting_retry(&mut self, retry: StartingRetry) {
        self.starting_retry = retry;
    }

    fn call_hello(&mut self, client_version: &str) -> Result<SessionHelloResult, ClientError> {
        let params = json!({
            "versions": [PROTOCOL_VERSION],
            "client": {"kind": "app", "name": "app", "version": client_version},
            "caller": {"run_context": null}
        });
        let response = match self.call_raw("session.hello", params, None) {
            Ok(response) => response,
            Err(ClientError::Io(error)) if error.kind() == io::ErrorKind::WouldBlock => {
                return Err(ClientError::Unavailable(
                    UnavailableReason::HandshakeTimeout,
                ));
            }
            Err(ClientError::Io(error)) if error.kind() == io::ErrorKind::UnexpectedEof => {
                return Err(ClientError::Unavailable(
                    UnavailableReason::ConnectionClosed,
                ));
            }
            Err(ClientError::Unsent) => {
                return Err(ClientError::Unavailable(
                    UnavailableReason::ConnectionClosed,
                ));
            }
            Err(other) => return Err(other),
        };
        // A refused hello, such as `incompatible_runtime` from a runtime that shares no
        // protocol version with this app, reaches the person as the runtime worded it.
        if let Some(error) = response.error {
            return Err(ClientError::Protocol(Box::new(error)));
        }
        let result = response.result.ok_or_else(|| {
            ClientError::Malformed("the hello response carries no result".to_owned())
        })?;
        serde_json::from_value(Value::Object(result))
            .map_err(|e| ClientError::Malformed(format!("hello result: {e}")))
    }

    /// Sends one request and waits for its response; an error response is
    /// [`ClientError::Protocol`], and the runtime's rejection of this process is
    /// [`ClientError::Rejected`].
    pub fn call(&mut self, op: &str, params: Value) -> Result<Map<String, Value>, ClientError> {
        self.call_with_request_id(op, params, None)
    }

    /// [`call`](Self::call) with the `request_id` the deduplicated operations carry. While the
    /// runtime answers `runtime_starting`, the request is sent again within the bound
    /// ([`StartingRetry`]), blocking this thread, which is never the shell's main thread; after
    /// it, that refusal is the answer.
    pub fn call_with_request_id(
        &mut self,
        op: &str,
        params: Value,
        request_id: Option<String>,
    ) -> Result<Map<String, Value>, ClientError> {
        let mut first_refusal: Option<Instant> = None;
        let response = loop {
            let response = self.call_raw(op, params.clone(), request_id.clone())?;
            let starting = response
                .error
                .as_ref()
                .is_some_and(|error| error.code == RUNTIME_STARTING);
            if !starting {
                break response;
            }
            let since = *first_refusal.get_or_insert_with(Instant::now);
            if !self.starting_retry.allows(since.elapsed()) {
                break response;
            }
            std::thread::sleep(self.starting_retry.interval);
        };
        match (response.ok, response.result, response.error) {
            (true, Some(result), _) => Ok(result),
            (false, _, Some(error)) => Err(ClientError::Protocol(Box::new(error))),
            _ => Err(ClientError::Malformed(
                "a response is neither a result nor an error".to_owned(),
            )),
        }
    }

    fn call_raw(
        &mut self,
        op: &str,
        params: Value,
        request_id: Option<String>,
    ) -> Result<Response, ClientError> {
        let id = self.next_id.to_string();
        self.next_id += 1;
        let mut envelope = json!({
            "protocol": PROTOCOL_VERSION,
            "type": "request",
            "id": id,
            "op": op,
            "params": params,
        });
        if let (Some(request_id), Some(object)) = (request_id, envelope.as_object_mut()) {
            object.insert("request_id".to_owned(), Value::String(request_id));
        }
        let payload = envelope.to_string();
        let bytes =
            frame::encode(payload.as_bytes()).map_err(|e| ClientError::Malformed(e.to_string()))?;
        if self.ended_before_writing()? {
            return Err(ClientError::Unsent);
        }
        let written = match self.stream.write_all(&bytes) {
            Ok(()) => {
                self.written += 1;
                true
            }
            // A runtime that refuses this process writes its rejection and closes without
            // reading, so the request may meet a closed connection. The frame it buffered is
            // still there to read, and a close with nothing buffered reads as the close.
            Err(error) if closed(&error) => false,
            Err(error) => return Err(ClientError::Io(error)),
        };
        let response = match self.next_response() {
            // The frame never reached the runtime in full, and nothing of a response came:
            // the runtime never read this request.
            Err(ClientError::Io(error)) if !written && self.buffer.is_empty() && ended(&error) => {
                return Err(ClientError::Unsent);
            }
            other => other?,
        };
        match &response.id {
            Some(got) if *got == id => Ok(response),
            None => match response.error {
                Some(error) if error.code == "approval_channel_rejected" => {
                    Err(ClientError::Rejected)
                }
                Some(error) => Err(ClientError::Protocol(Box::new(error))),
                None => Err(ClientError::Malformed(
                    "a response with a null ID carries no error".to_owned(),
                )),
            },
            Some(other) => Err(ClientError::Malformed(format!(
                "response {other} answers a request this client did not send"
            ))),
        }
    }

    /// Whether the session ended before a request is written: the runtime closed it, or sent
    /// `session.closing`, which it sends only once it reads nothing more from the session
    /// (`spec/protocol/transport.md`), whether an earlier wait for a response read it or it
    /// arrived since. Reads, without waiting, what arrived since the last response, and leaves
    /// it in the buffer for [`next_response`](Self::next_response). A response waiting there,
    /// such as the runtime's rejection of this process, or a part of a frame, is read as before.
    fn ended_before_writing(&mut self) -> Result<bool, ClientError> {
        // A socket that refuses to stop blocking leaves the write to find out.
        if self.stream.set_nonblocking(true).is_err() {
            return Ok(false);
        }
        let mut closed_now = false;
        let mut chunk = vec![0u8; 65_536];
        while self.buffer.len() <= frame::LENGTH_PREFIX_BYTES + MAX_FRAME_BYTES as usize {
            match self.stream.read(&mut chunk) {
                Ok(0) => {
                    closed_now = true;
                    break;
                }
                Ok(n) => self.buffer.extend_from_slice(&chunk[..n]),
                Err(error) if error.kind() == io::ErrorKind::Interrupted => {}
                Err(error) => {
                    closed_now = ended(&error);
                    break;
                }
            }
        }
        self.stream.set_nonblocking(false)?;
        let mut closing = self.closing;
        let mut rest = self.buffer.as_slice();
        while !rest.is_empty() {
            let Ok(Some(found)) = frame::decode(rest) else {
                return Ok(false);
            };
            let Ok(object) = frame::payload_object(found.payload) else {
                return Ok(false);
            };
            if object.get("type").and_then(Value::as_str) != Some("event") {
                return Ok(false);
            }
            closing |= object.get("event").and_then(Value::as_str)
                == Some(EventName::SessionClosing.as_str());
            rest = &rest[found.consumed..];
        }
        Ok(closed_now || closing)
    }

    fn next_response(&mut self) -> Result<Response, ClientError> {
        loop {
            match frame::decode(&self.buffer) {
                Ok(Some(found)) => {
                    let payload = found.payload.to_vec();
                    let consumed = found.consumed;
                    self.buffer.drain(..consumed);
                    let object = frame::payload_object(&payload)
                        .map_err(|e| ClientError::Malformed(e.to_string()))?;
                    // A subscription's event is kept for the caller and the wait goes on.
                    if object.get("type").and_then(Value::as_str) == Some("event") {
                        let event: Event = serde_json::from_value(Value::Object(object))
                            .map_err(|e| ClientError::Malformed(format!("event envelope: {e}")))?;
                        self.closing |= event.event == EventName::SessionClosing.as_str();
                        self.events.push(event);
                        continue;
                    }
                    return serde_json::from_value(Value::Object(object))
                        .map_err(|e| ClientError::Malformed(format!("response envelope: {e}")));
                }
                Ok(None) => {}
                Err(e) => return Err(ClientError::Malformed(e.to_string())),
            }
            if self.buffer.len() > frame::LENGTH_PREFIX_BYTES + MAX_FRAME_BYTES as usize {
                return Err(ClientError::Malformed("a frame is too long".to_owned()));
            }
            let mut chunk = vec![0u8; 65_536];
            let n = self.stream.read(&mut chunk)?;
            if n == 0 {
                return Err(ClientError::Io(io::Error::new(
                    io::ErrorKind::UnexpectedEof,
                    "the runtime closed the connection",
                )));
            }
            self.buffer.extend_from_slice(&chunk[..n]);
        }
    }

    /// Takes the events subscriptions delivered so far, oldest first.
    pub fn take_events(&mut self) -> Vec<Event> {
        std::mem::take(&mut self.events)
    }

    fn typed<T: serde::de::DeserializeOwned>(
        &mut self,
        op: &str,
        params: &impl serde::Serialize,
    ) -> Result<T, ClientError> {
        let params = serde_json::to_value(params)
            .map_err(|e| ClientError::Malformed(format!("params: {e}")))?;
        let result = self.call(op, params)?;
        serde_json::from_value(Value::Object(result))
            .map_err(|e| ClientError::Malformed(format!("{op} result: {e}")))
    }

    /// `decision.challenge`: the presence challenge for an admission, and the payload the
    /// runtime would append.
    pub fn challenge(
        &mut self,
        decision: &AdmissionDecision,
    ) -> Result<DecisionChallengeResult, ClientError> {
        self.challenge_for(&DecisionChallengeParams::admission(decision.clone()))
    }

    /// `decision.challenge` for any decision, named in the one member the parameters carry.
    pub fn challenge_for(
        &mut self,
        params: &DecisionChallengeParams,
    ) -> Result<DecisionChallengeResult, ClientError> {
        self.typed(DECISION_CHALLENGE, params)
    }

    /// `decision.admit`: the admission, with its assertion when the decision needs one.
    pub fn admit(
        &mut self,
        decision: &AdmissionDecision,
        presence: Option<PresenceAssertion>,
    ) -> Result<DecisionAdmitResult, ClientError> {
        let params = DecisionAdmitParams {
            decision: decision.clone(),
            readmit: Vec::new(),
            presence,
        };
        self.typed(DECISION_ADMIT, &params)
    }

    /// `decision.admit` with `readmit`: several unchanged commands approved again together after
    /// a re-trust, with the one assertion that binds them all.
    pub fn readmit(
        &mut self,
        decision: &AdmissionDecision,
        readmit: Vec<AdmissionDecision>,
        presence: Option<PresenceAssertion>,
    ) -> Result<DecisionAdmitResult, ClientError> {
        let params = DecisionAdmitParams {
            decision: decision.clone(),
            readmit,
            presence,
        };
        self.typed(DECISION_ADMIT, &params)
    }

    /// `admission.forecast`: what a `decision.admit` with these choices would derive, and the
    /// flows it could re-acknowledge. It decides nothing.
    pub fn forecast(
        &mut self,
        params: &AdmissionForecastParams,
    ) -> Result<AdmissionForecastResult, ClientError> {
        self.typed(ADMISSION_FORECAST, params)
    }

    /// `decision.reject`: the person's note on the proposal.
    pub fn reject(
        &mut self,
        command_id: &str,
        note: &str,
    ) -> Result<DecisionRejectResult, ClientError> {
        let params = DecisionRejectParams {
            command_id: command_id.to_owned(),
            note: note.to_owned(),
        };
        self.typed(DECISION_REJECT, &params)
    }

    /// `decision.profile_save`: a profile created or edited, with its assertion when an
    /// admitted command names it.
    pub fn save_profile(
        &mut self,
        decision: &ProfileSaveDecision,
        presence: Option<PresenceAssertion>,
    ) -> Result<DecisionProfileResult, ClientError> {
        let params = DecisionProfileSaveParams {
            request_id: None,
            decision: decision.clone(),
            presence,
        };
        self.typed(DECISION_PROFILE_SAVE, &params)
    }

    /// `decision.profile_delete`: a profile deleted, with its assertion when an admitted
    /// command names it.
    pub fn delete_profile(
        &mut self,
        decision: &ProfileDeleteDecision,
        presence: Option<PresenceAssertion>,
    ) -> Result<DecisionProfileResult, ClientError> {
        let params = DecisionProfileDeleteParams {
            request_id: None,
            decision: decision.clone(),
            presence,
        };
        self.typed(DECISION_PROFILE_DELETE, &params)
    }

    /// `client.enroll.begin` on this endpoint: Raycast's enrollment, which the app begins on
    /// Raycast's behalf (`spec/protocol/principals.md`, connecting Raycast in the app). The
    /// parameters carry the key, and nothing here keeps or prints them.
    pub fn begin_enrollment(
        &mut self,
        params: &ClientEnrollBeginParams,
    ) -> Result<ClientEnrollBeginResult, ClientError> {
        self.typed(OperationName::ClientEnrollBegin.as_str(), params)
    }

    /// `client.pending`: the enrollments waiting for the person, each with its pairing code.
    pub fn pending_enrollments(&mut self) -> Result<ClientPendingResult, ClientError> {
        self.typed(CLIENT_PENDING, &ClientPendingParams::default())
    }

    /// `decision.enroll_client`: the enrollment, with the assertion its challenge was answered
    /// with; enrolling a client always needs one.
    pub fn enroll_client(
        &mut self,
        decision: &EnrollmentDecision,
        presence: Option<PresenceAssertion>,
    ) -> Result<DecisionEnrollClientResult, ClientError> {
        let params = DecisionEnrollClientParams {
            decision: decision.clone(),
            presence,
        };
        self.typed(DECISION_ENROLL_CLIENT, &params)
    }

    /// `decision.reject_client`: a pending enrollment rejected, with the note the person left
    /// for the client when they left one.
    pub fn reject_client(
        &mut self,
        enrollment_id: &str,
        note: Option<&str>,
    ) -> Result<DecisionRejectClientResult, ClientError> {
        let params = DecisionRejectClientParams {
            enrollment_id: enrollment_id.to_owned(),
            note: note.map(str::to_owned),
        };
        self.typed(DECISION_REJECT_CLIENT, &params)
    }

    /// `decision.revoke_client`: an enrolled principal withdrawn, with the person's choice for
    /// the flows it started that are running when one was asked, and the assertion when the
    /// settings file asks presence for a disconnection.
    pub fn revoke_client(
        &mut self,
        principal_id: &str,
        running_flows: Option<RunningFlows>,
        presence: Option<PresenceAssertion>,
    ) -> Result<DecisionRevokeClientResult, ClientError> {
        let params = DecisionRevokeClientParams {
            principal_id: principal_id.to_owned(),
            running_flows,
            presence,
        };
        self.typed(DECISION_REVOKE_CLIENT, &params)
    }

    /// `decision.grant_capability`: an enrolled principal granted a capability no enrollment
    /// grants, with the assertion it always needs.
    pub fn grant_capability(
        &mut self,
        decision: &CapabilityDecision,
        presence: Option<PresenceAssertion>,
    ) -> Result<DecisionGrantCapabilityResult, ClientError> {
        let params = DecisionGrantCapabilityParams {
            request_id: None,
            decision: decision.clone(),
            presence,
        };
        self.typed(DECISION_GRANT_CAPABILITY, &params)
    }

    /// `decision.withdraw_capability`: such a grant withdrawn, with the assertion when the
    /// settings file asks presence for a withdrawal.
    pub fn withdraw_capability(
        &mut self,
        principal_id: &str,
        capability: Capability,
        presence: Option<PresenceAssertion>,
    ) -> Result<DecisionWithdrawCapabilityResult, ClientError> {
        let params = DecisionWithdrawCapabilityParams {
            principal_id: principal_id.to_owned(),
            capability,
            presence,
        };
        self.typed(DECISION_WITHDRAW_CAPABILITY, &params)
    }

    /// `decision.disable_command`: a command disabled, or enabled again.
    /// Enabling carries the assertion of a `disable_command` challenge; disabling carries none.
    pub fn disable_command(
        &mut self,
        command_id: &str,
        disabled: bool,
        presence: Option<PresenceAssertion>,
    ) -> Result<DecisionDisableCommandResult, ClientError> {
        let params = DecisionDisableCommandParams {
            command_id: command_id.to_owned(),
            disabled,
            presence,
        };
        self.typed(DECISION_DISABLE_COMMAND, &params)
    }

    /// `decision.command_settings`: a command allowed parallel runs, or returned to one run at
    /// a time.
    pub fn command_settings(
        &mut self,
        command_id: &str,
        allow_parallel_runs: bool,
    ) -> Result<DecisionCommandSettingsResult, ClientError> {
        let params = DecisionCommandSettingsParams {
            command_id: command_id.to_owned(),
            allow_parallel_runs,
        };
        self.typed(DECISION_COMMAND_SETTINGS, &params)
    }

    /// `decision.revoke_admission`: a command's approval in force withdrawn.
    pub fn revoke_admission(
        &mut self,
        command_id: &str,
    ) -> Result<DecisionRevokeAdmissionResult, ClientError> {
        let params = DecisionRevokeAdmissionParams {
            command_id: command_id.to_owned(),
        };
        self.typed(DECISION_REVOKE_ADMISSION, &params)
    }

    /// `decision.archive_command`: the file at the revision the person saw archived, with the
    /// assertion when the settings file asks presence for an archive.
    pub fn archive_command(
        &mut self,
        command_id: &str,
        full_file_revision: &str,
        presence: Option<PresenceAssertion>,
    ) -> Result<DecisionArchiveCommandResult, ClientError> {
        let params = DecisionArchiveCommandParams {
            command_id: command_id.to_owned(),
            full_file_revision: full_file_revision.to_owned(),
            presence,
        };
        self.typed(DECISION_ARCHIVE_COMMAND, &params)
    }

    /// `decision.restore_command`: an archived command's file put back where it was.
    /// Every restore carries the assertion of a `restore_command` challenge.
    pub fn restore_command(
        &mut self,
        command_id: &str,
        presence: Option<PresenceAssertion>,
    ) -> Result<DecisionRestoreCommandResult, ClientError> {
        let params = DecisionRestoreCommandParams {
            command_id: command_id.to_owned(),
            presence,
        };
        self.typed(DECISION_RESTORE_COMMAND, &params)
    }

    /// `decision.set_buttons`: the buttons a command's file lists, with the assertion turning
    /// one on over an approval that covers the file carries.
    pub fn set_buttons(
        &mut self,
        decision: &SetButtonsDecision,
        presence: Option<PresenceAssertion>,
    ) -> Result<DecisionSetButtonsResult, ClientError> {
        let params = DecisionSetButtonsParams {
            command_id: decision.command_id.clone(),
            buttons: decision.buttons.clone(),
            expected_revision: decision.expected_revision.clone(),
            reacknowledge: decision.reacknowledge.clone(),
            presence,
        };
        self.typed(DECISION_SET_BUTTONS, &params)
    }

    /// `decision.set_schedule_timing`: a schedule's new timing written into its command's file,
    /// with the assertion that approves the version the runtime writes.
    pub fn set_schedule_timing(
        &mut self,
        decision: &SetScheduleTimingDecision,
        presence: Option<PresenceAssertion>,
    ) -> Result<DecisionSetScheduleTimingResult, ClientError> {
        let params = DecisionSetScheduleTimingParams {
            command_id: decision.command_id.clone(),
            schedule_id: decision.schedule_id.clone(),
            timing: decision.timing.clone(),
            expected_revision: decision.expected_revision.clone(),
            reacknowledge: decision.reacknowledge.clone(),
            presence,
        };
        self.typed(DECISION_SET_SCHEDULE_TIMING, &params)
    }

    /// `decision.secret_set`: a secret slot created with the value the person entered, or its
    /// value replaced. The value goes into the frame and nowhere else.
    pub fn set_secret(
        &mut self,
        slot: &str,
        value: &str,
        presence: Option<PresenceAssertion>,
    ) -> Result<DecisionSecretSetResult, ClientError> {
        let params = DecisionSecretSetParams {
            slot: slot.to_owned(),
            value: value.to_owned(),
            presence,
        };
        self.typed(DECISION_SECRET_SET, &params)
    }

    /// `decision.secret_import`: the values a client's request names in a file saved as secret
    /// slots, with the assertion that binds the request and every entry. No value crosses the
    /// channel.
    pub fn import_secrets(
        &mut self,
        request_id: &str,
        decision: &SecretImportDecision,
        presence: Option<PresenceAssertion>,
    ) -> Result<DecisionSecretImportResult, ClientError> {
        let params = DecisionSecretImportParams {
            request_id: request_id.to_owned(),
            decision: decision.clone(),
            presence,
        };
        self.typed(DECISION_SECRET_IMPORT, &params)
    }

    /// `decision.secret_add`: the value a client's request typed into the command line saved
    /// under the slot it names, with the assertion that binds the request and the slot. The
    /// value never crosses the channel: the runtime holds it.
    pub fn save_typed_secret(
        &mut self,
        request_id: &str,
        slot: &str,
        presence: Option<PresenceAssertion>,
    ) -> Result<DecisionSecretAddResult, ClientError> {
        let params = DecisionSecretAddParams {
            request_id: request_id.to_owned(),
            decision: SecretDecision {
                slot: slot.to_owned(),
            },
            presence,
        };
        self.typed(DECISION_SECRET_ADD, &params)
    }

    /// `decision.share_repair_package`: a repair package shared with one enrolled client.
    pub fn share_repair_package(
        &mut self,
        repair_package_id: &str,
        principal_id: &str,
    ) -> Result<DecisionShareRepairPackageResult, ClientError> {
        let params = DecisionShareRepairPackageParams {
            repair_package_id: repair_package_id.to_owned(),
            principal_id: principal_id.to_owned(),
        };
        self.typed(DECISION_SHARE_REPAIR_PACKAGE, &params)
    }

    /// `decision.schedule`: a decision about a schedule, with its assertion when it enables the
    /// schedule.
    pub fn decide_schedule(
        &mut self,
        choice: &ScheduleChoice,
        presence: Option<PresenceAssertion>,
    ) -> Result<DecisionScheduleResult, ClientError> {
        let params = DecisionScheduleParams {
            schedule_id: choice.schedule_id.clone(),
            decision: choice.decision.clone(),
            presence,
        };
        self.typed(DECISION_SCHEDULE, &params)
    }

    /// `decision.retention`: retention reduced globally or for one command.
    pub fn reduce_retention(
        &mut self,
        choice: &RetentionChoice,
    ) -> Result<DecisionRetentionResult, ClientError> {
        self.typed(DECISION_RETENTION, choice)
    }

    /// `decision.artifact`: one artifact of a run deleted or protected.
    pub fn decide_artifact(
        &mut self,
        params: &DecisionArtifactParams,
    ) -> Result<DecisionArtifactResult, ClientError> {
        self.typed(DECISION_ARTIFACT, params)
    }

    /// `decision.verify_proposal`: the saved examples verified on the command's current content
    /// before it is approved, each run waiting for the person.
    pub fn verify_proposal(
        &mut self,
        params: &DecisionVerifyProposalParams,
    ) -> Result<VerifyRequestResult, ClientError> {
        self.typed(DECISION_VERIFY_PROPOSAL, params)
    }

    /// `decision.state_reset`: a command's routine state emptied, one backup kept.
    pub fn reset_state(
        &mut self,
        command_id: &str,
    ) -> Result<DecisionStateResetResult, ClientError> {
        let params = DecisionStateResetParams {
            request_id: None,
            command_id: command_id.to_owned(),
        };
        self.typed(DECISION_STATE_RESET, &params)
    }

    /// `decision.drain`: the runtime stops taking runs, before an uninstall or update.
    pub fn drain(&mut self) -> Result<DecisionDrainResult, ClientError> {
        self.typed(DECISION_DRAIN, &DecisionDrainParams {})
    }

    /// `decision.undrain`: a drain an update made and lost ended, so the runtime takes runs
    /// again; answers whether it was draining.
    pub fn undrain(&mut self) -> Result<DecisionUndrainResult, ClientError> {
        self.typed(DECISION_UNDRAIN, &DecisionUndrainParams {})
    }

    /// `decision.check_for_update`: the updater checks now, or says why it doesn't; `opened`
    /// when the app asks as it opens rather than for the person's `--check-for-update`.
    pub fn check_for_update(
        &mut self,
        opened: bool,
    ) -> Result<overcoil_protocol::decisions::DecisionCheckForUpdateResult, ClientError> {
        self.typed(
            overcoil_protocol::decisions::DECISION_CHECK_FOR_UPDATE,
            &overcoil_protocol::decisions::DecisionCheckForUpdateParams { opened },
        )
    }

    /// `update.status`: what the updater left for the app (`spec/scheduling/auto-update.md`).
    pub fn update_status(&mut self) -> Result<UpdateStatusResult, ClientError> {
        self.typed(UPDATE_STATUS, &UpdateStatusParams {})
    }

    /// `decision.register_root`: a folder registered as a root under the ID the challenge's
    /// payload named, created when asked, with the shipped example written into it when asked
    /// and the settings file written when there is none; registering a root always needs
    /// presence.
    pub fn register_root(
        &mut self,
        root_id: &str,
        decision: &RootDecision,
        example: bool,
        presence: Option<PresenceAssertion>,
    ) -> Result<DecisionRegisterRootResult, ClientError> {
        let params = DecisionRegisterRootParams {
            root_id: root_id.to_owned(),
            decision: decision.clone(),
            example,
            // Setup's folder step writes the settings file when there is none
            // (`spec/policy/decisions.md`, `decision.register_root`).
            settings_file: true,
            presence,
            request_id: None,
        };
        self.typed(DECISION_REGISTER_ROOT, &params)
    }

    /// `decision.setup`: first-run setup's folder and the connections the person chose, under
    /// one presence assertion, with the shipped example written into the folder when asked and
    /// the settings file written when there is none (`spec/policy/decisions.md`,
    /// `decision.setup`).
    pub fn setup(
        &mut self,
        decision: &overcoil_protocol::decisions::SetupDecision,
        example: bool,
        presence: Option<PresenceAssertion>,
    ) -> Result<overcoil_protocol::decisions::DecisionSetupResult, ClientError> {
        let params = overcoil_protocol::decisions::DecisionSetupParams {
            decision: decision.clone(),
            example,
            settings_file: true,
            presence,
        };
        self.typed(overcoil_protocol::decisions::DECISION_SETUP, &params)
    }

    /// `decision.remove_root`: the runtime stops reading a root; its files stay. It carries the
    /// assertion when the settings file asks presence for a folder's removal.
    pub fn remove_root(
        &mut self,
        root_id: &str,
        presence: Option<PresenceAssertion>,
    ) -> Result<DecisionRemoveRootResult, ClientError> {
        let params = DecisionRemoveRootParams {
            root_id: root_id.to_owned(),
            presence,
        };
        self.typed(DECISION_REMOVE_ROOT, &params)
    }

    /// `decision.request_notifications`: the one request for the helper's notifications started
    /// when nobody has answered it, and where the settings stand now.
    pub fn request_notifications(
        &mut self,
    ) -> Result<DecisionRequestNotificationsResult, ClientError> {
        self.typed(
            DECISION_REQUEST_NOTIFICATIONS,
            &DecisionRequestNotificationsParams {},
        )
    }

    /// `runtime.status`, which the app principal may read on this endpoint.
    pub fn runtime_status(&mut self) -> Result<RuntimeStatusResult, ClientError> {
        self.typed(OperationName::RuntimeStatus.as_str(), &json!({}))
    }

    /// `decision.secret_remove`: a secret slot and its value removed.
    pub fn remove_secret(
        &mut self,
        slot: &str,
        presence: Option<PresenceAssertion>,
    ) -> Result<DecisionSecretRemoveResult, ClientError> {
        let params = DecisionSecretRemoveParams {
            slot: slot.to_owned(),
            presence,
        };
        self.typed(DECISION_SECRET_REMOVE, &params)
    }

    /// `request.pending`: the clients' requests waiting for the person, oldest first.
    pub fn pending_requests(&mut self) -> Result<RequestPendingResult, ClientError> {
        self.typed(REQUEST_PENDING, &RequestPendingParams::default())
    }

    /// `settings.pending`: the pages of safety values the settings file asks for that wait for
    /// the person, oldest read first.
    pub fn pending_settings(&mut self) -> Result<SettingsPendingResult, ClientError> {
        self.typed(SETTINGS_PENDING, &SettingsPendingParams::default())
    }

    /// `decision.settings`: a settings page approved, with the assertion bound to its records,
    /// or declined.
    pub fn settings(
        &mut self,
        params: &DecisionSettingsParams,
    ) -> Result<DecisionSettingsResult, ClientError> {
        self.typed(DECISION_SETTINGS, params)
    }

    /// `decision.decline_request`: a client's request declined, with the person's note.
    pub fn decline_request(
        &mut self,
        params: &DecisionDeclineRequestParams,
    ) -> Result<DecisionDeclineRequestResult, ClientError> {
        self.typed(DECISION_DECLINE_REQUEST, params)
    }

    /// `decision.recover`: the recovery from integrity lockdown with the resolution the person
    /// chose, and the assertion bound to its payload.
    pub fn recover(
        &mut self,
        decision: RecoveryDecision,
        presence: Option<PresenceAssertion>,
    ) -> Result<DecisionRecoverResult, ClientError> {
        let params = DecisionRecoverParams { decision, presence };
        self.typed(DECISION_RECOVER, &params)
    }

    /// `run.pending`: the runs waiting for the person, each with the invocation prepared from
    /// current state.
    pub fn pending(&mut self) -> Result<RunPendingResult, ClientError> {
        self.typed(RUN_PENDING, &RunPendingParams::default())
    }

    /// `decision.confirm_run`: the person's answer to one waiting run, with the fingerprint of
    /// the invocation they saw and, for a `touch_id` run's confirmation, the presence assertion
    /// they gave for it, sent as the caller built them.
    pub fn confirm_run(
        &mut self,
        params: &DecisionConfirmRunParams,
    ) -> Result<DecisionConfirmRunResult, ClientError> {
        self.typed(DECISION_CONFIRM_RUN, params)
    }

    /// `decision.answer_wait`: a flow's waiting step opened, which requests its run and raises
    /// that run's confirmation, or skipped.
    pub fn answer_wait(
        &mut self,
        params: &DecisionAnswerWaitParams,
    ) -> Result<DecisionAnswerWaitResult, ClientError> {
        self.typed(DECISION_ANSWER_WAIT, params)
    }

    /// `decision.take_offer`: an offer taken, with the string form of each sensitive input it
    /// holds entered again. The values go into the frame and nowhere else. It carries the
    /// assertion when the settings file asks presence for taking an offer.
    pub fn take_offer(
        &mut self,
        offer_id: &str,
        sensitive_inputs: std::collections::BTreeMap<String, String>,
        presence: Option<PresenceAssertion>,
    ) -> Result<DecisionTakeOfferResult, ClientError> {
        let params = DecisionTakeOfferParams {
            offer_id: offer_id.to_owned(),
            sensitive_inputs,
            presence,
        };
        self.typed(DECISION_TAKE_OFFER, &params)
    }

    /// `decision.dismiss_offer`: an offer dismissed, so nothing runs from it.
    pub fn dismiss_offer(
        &mut self,
        offer_id: &str,
    ) -> Result<DecisionDismissOfferResult, ClientError> {
        let params = DecisionDismissOfferParams {
            offer_id: offer_id.to_owned(),
        };
        self.typed(DECISION_DISMISS_OFFER, &params)
    }

    /// `decision.skip_cleanup`: a flow stopped and its clean-up steps skipped in one decision,
    /// with the assertion when the settings file asks presence for skipping them.
    pub fn skip_cleanup(
        &mut self,
        run_id: &str,
        presence: Option<PresenceAssertion>,
    ) -> Result<DecisionSkipCleanupResult, ClientError> {
        let params = DecisionSkipCleanupParams {
            run_id: run_id.to_owned(),
            presence,
        };
        self.typed(DECISION_SKIP_CLEANUP, &params)
    }

    /// `settings.set`: one line of the settings file changed from the app's own controls.
    pub fn set_setting(&mut self, change: SettingChange) -> Result<SettingChange, ClientError> {
        self.typed(SETTINGS_SET, &change)
    }

    /// `decision.write_repair_file`: a repair package written to its owner-only file for Fix
    /// with, answering the file's path.
    pub fn write_repair_file(
        &mut self,
        repair_package_id: &str,
    ) -> Result<DecisionWriteRepairFileResult, ClientError> {
        let params = DecisionWriteRepairFileParams {
            repair_package_id: repair_package_id.to_owned(),
        };
        self.typed(DECISION_WRITE_REPAIR_FILE, &params)
    }
}
