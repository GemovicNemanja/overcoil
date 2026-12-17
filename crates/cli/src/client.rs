//! The protocol client: reaching the runtime's endpoint, the session handshake and the
//! request/response plumbing of `spec/protocol/transport.md` and `principals.md`.
//!
//! Nothing here knows about a command line. The `app` core's protocol client needs exactly this
//! module: open a session as a principal, call operations, read the responses.

use std::fmt;
use std::io;
use std::io::Write;
use std::os::unix::fs::{DirBuilderExt, FileTypeExt, MetadataExt, OpenOptionsExt};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use serde::de::DeserializeOwned;
use serde_json::{Map, Value, json};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::UnixStream;

use overcoil_protocol::credential::{CREDENTIAL_VERSION, Credential};
use overcoil_protocol::envelope::{Envelope, Event, ProtocolError, Request, RequestTag, Response};
use overcoil_protocol::frame::{self, FrameError};
use overcoil_protocol::ops::{
    Caller, ClientKind, HelloClient, OperationName, Principal, SessionAuthenticateParams,
    SessionAuthenticateResult, SessionHelloParams, SessionHelloResult,
};
use overcoil_protocol::starting::{RUNTIME_STARTING, StartingRetry};
use overcoil_protocol::{PROTOCOL_VERSION, RequestId};
use overcoil_runtime::enrollment::is_principal_name;
use overcoil_runtime::support::{MAX_SOCKET_PATH_BYTES, Paths};
use overcoil_runtime::{auth, base64, platform};

use crate::registry;

/// The [`ClientError::Protocol`] detail when the runtime closed the connection before it
/// answered a request.
pub const CONNECTION_CLOSED: &str = "the runtime closed the connection";

/// How long the client waits for the `session.hello` response.
pub const HANDSHAKE_TIMEOUT: Duration = Duration::from_secs(5);

/// The `details.reason` values of `runtime_unavailable`.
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

/// Why a credential file wasn't used: the `details.reason` values of `client_not_enrolled` a
/// client reports on its own.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CredentialProblem {
    NoCredential,
    Untrusted,
}

impl CredentialProblem {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::NoCredential => "no_credential",
            Self::Untrusted => "credential_untrusted",
        }
    }
}

/// Why the client couldn't do what it was asked. [`ClientError::into_error`] turns each variant
/// into the error object the CLI reports.
#[derive(Debug)]
pub enum ClientError {
    /// `runtime_unavailable`.
    Unavailable(UnavailableReason),
    /// `client_not_enrolled` from the client's own check of the credential file.
    Credential {
        name: String,
        problem: CredentialProblem,
    },
    /// The runtime answered with an error.
    Refused(Box<ProtocolError>),
    /// A frame or envelope the client can't read: `internal_error`.
    Protocol(String),
    /// The support directory couldn't be resolved: `internal_error`.
    Support(String),
    /// The socket failed after the handshake: `internal_error`.
    Io(io::Error),
}

impl fmt::Display for ClientError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Unavailable(reason) => write!(f, "runtime unavailable: {}", reason.as_str()),
            Self::Credential { name, problem } => {
                write!(f, "credential {name}: {}", problem.as_str())
            }
            Self::Refused(error) => write!(f, "{}: {}", error.code, error.message),
            Self::Protocol(detail) => write!(f, "protocol: {detail}"),
            Self::Support(detail) => write!(f, "support directory: {detail}"),
            Self::Io(error) => write!(f, "socket: {error}"),
        }
    }
}

impl std::error::Error for ClientError {}

impl From<FrameError> for ClientError {
    fn from(error: FrameError) -> Self {
        Self::Protocol(error.to_string())
    }
}

impl From<io::Error> for ClientError {
    fn from(error: io::Error) -> Self {
        Self::Io(error)
    }
}

impl ClientError {
    /// The error object the CLI reports for this failure.
    pub fn into_error(self) -> Box<ProtocolError> {
        match self {
            Self::Unavailable(reason) => registry::error(
                "runtime_unavailable",
                "Overcoil isn't running.",
                None,
                json!({"reason": reason.as_str()}),
            ),
            Self::Credential { name, problem } => registry::error(
                "client_not_enrolled",
                match problem {
                    CredentialProblem::NoCredential => {
                        format!("No credential is stored for the client {name}.")
                    }
                    CredentialProblem::Untrusted => {
                        format!("The credential file for the client {name} isn't trusted.")
                    }
                },
                None,
                json!({"reason": problem.as_str()}),
            ),
            Self::Refused(error) => error,
            Self::Protocol(detail) => registry::error(
                "internal_error",
                format!("The runtime sent something the client can't read: {detail}."),
                None,
                json!({"incident": "protocol"}),
            ),
            Self::Support(detail) => registry::error(
                "internal_error",
                format!("The support directory couldn't be resolved: {detail}."),
                None,
                json!({"incident": "support_directory"}),
            ),
            Self::Io(error) => registry::error(
                "internal_error",
                format!("The connection to the runtime failed: {error}."),
                None,
                json!({"incident": "socket"}),
            ),
        }
    }
}

/// The client-side check before connecting: the path fits the socket address, and it is a
/// socket owned by the client's user, not a symbolic link.
pub fn check_endpoint(socket: &Path, uid: u32) -> Result<(), UnavailableReason> {
    if socket.as_os_str().len() > MAX_SOCKET_PATH_BYTES {
        return Err(UnavailableReason::SocketPathTooLong);
    }
    let metadata = match std::fs::symlink_metadata(socket) {
        Ok(metadata) => metadata,
        Err(error) if error.kind() == io::ErrorKind::NotFound => {
            return Err(UnavailableReason::SocketMissing);
        }
        Err(_) => return Err(UnavailableReason::SocketUntrusted),
    };
    if metadata.file_type().is_symlink()
        || !metadata.file_type().is_socket()
        || metadata.uid() != uid
    {
        return Err(UnavailableReason::SocketUntrusted);
    }
    Ok(())
}

/// Reads `<clients>/<name>.json`, refusing a file that is a symbolic link, isn't a regular file
/// owned by this user, or grants anything to group or others. The key is never logged.
pub fn read_credential(clients: &Path, name: &str, uid: u32) -> Result<Credential, ClientError> {
    let path = clients.join(format!("{name}.json"));
    let untrusted = || ClientError::Credential {
        name: name.to_owned(),
        problem: CredentialProblem::Untrusted,
    };
    let metadata = match std::fs::symlink_metadata(&path) {
        Ok(metadata) => metadata,
        Err(error) if error.kind() == io::ErrorKind::NotFound => {
            return Err(ClientError::Credential {
                name: name.to_owned(),
                problem: CredentialProblem::NoCredential,
            });
        }
        Err(_) => return Err(untrusted()),
    };
    if !metadata.file_type().is_file() || metadata.uid() != uid || metadata.mode() & 0o077 != 0 {
        return Err(untrusted());
    }
    let bytes = std::fs::read(&path).map_err(|_| untrusted())?;
    let credential: Credential = serde_json::from_slice(&bytes).map_err(|_| untrusted())?;
    if credential.overcoil_credential != CREDENTIAL_VERSION || credential.name != name {
        return Err(untrusted());
    }
    Ok(credential)
}

/// Writes `<clients>/<name>.json` as `spec/protocol/principals.md` requires: the directory with
/// mode 0700 when it is created, the file with mode 0600, through a temporary file in the same
/// directory renamed into place, replacing a file of that name. A name that is not a principal
/// name, which could reach outside the directory, and a directory that is a symbolic link or not
/// a directory are refused with nothing written, and a temporary file a failed write left is
/// removed. The key is never logged, and an error never carries it.
pub fn write_credential(clients: &Path, credential: &Credential) -> io::Result<()> {
    if !is_principal_name(&credential.name) {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "a credential is named by a principal name",
        ));
    }
    match std::fs::symlink_metadata(clients) {
        Ok(metadata) if metadata.file_type().is_dir() => {}
        Ok(_) => {
            return Err(io::Error::other(format!(
                "{} is not a directory",
                clients.display()
            )));
        }
        Err(error) if error.kind() == io::ErrorKind::NotFound => {
            std::fs::DirBuilder::new().mode(0o700).create(clients)?;
        }
        Err(error) => return Err(error),
    }
    let file = clients.join(format!("{}.json", credential.name));
    let temporary = clients.join(format!(".{}.json.tmp", credential.name));
    let _ = std::fs::remove_file(&temporary);
    let bytes = serde_json::to_vec_pretty(credential)
        .map_err(|_| io::Error::other("the credential does not serialize"))?;
    let written = (|| {
        let mut handle = std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o600)
            .open(&temporary)?;
        handle.write_all(&bytes)?;
        handle.sync_all()?;
        std::fs::rename(&temporary, &file)
    })();
    if written.is_err() {
        let _ = std::fs::remove_file(&temporary);
    }
    written
}

/// Deletes `<clients>/<name>.json` when it is the credential of `principal_id`, as a client does
/// once its enrollment was rejected or expired. A file naming another principal, a name that is
/// not a principal name, and a file [`read_credential`] refuses stay.
pub fn remove_credential(clients: &Path, name: &str, principal_id: &str, uid: u32) {
    if !is_principal_name(name) {
        return;
    }
    if let Ok(credential) = read_credential(clients, name, uid)
        && credential.principal_id == principal_id
    {
        let _ = std::fs::remove_file(clients.join(format!("{name}.json")));
    }
}

/// How the client introduces itself in `session.hello`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ClientIdentity {
    /// What kind of client this claims to be in `session.hello`: `cli`, or `mcp` for the
    /// adapter. A claim, never identity.
    pub kind: ClientKind,
    /// The principal's name, which selects the credential.
    pub name: String,
    pub version: String,
    /// `OC_RUN_ID` from the client's environment, unchanged.
    pub run_context: Option<String>,
}

/// One connection to the protocol endpoint.
pub struct Connection {
    stream: UnixStream,
    buffer: Vec<u8>,
    next_id: u64,
    /// How requests the runtime answers with `runtime_starting` are sent again.
    starting_retry: StartingRetry,
    /// Events received while waiting for a response, in order.
    pub events: Vec<Event>,
}

impl fmt::Debug for Connection {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Connection")
            .field("next_id", &self.next_id)
            .field("events", &self.events.len())
            .finish()
    }
}

impl Connection {
    /// Checks the endpoint and connects. Nothing is sent.
    pub async fn open(socket: &Path, uid: u32) -> Result<Self, ClientError> {
        check_endpoint(socket, uid).map_err(ClientError::Unavailable)?;
        let stream = match UnixStream::connect(socket).await {
            Ok(stream) => stream,
            Err(error) => {
                return Err(ClientError::Unavailable(match error.kind() {
                    io::ErrorKind::NotFound => UnavailableReason::SocketMissing,
                    io::ErrorKind::PermissionDenied => UnavailableReason::SocketUntrusted,
                    _ => UnavailableReason::ConnectionRefused,
                }));
            }
        };
        Ok(Self {
            stream,
            buffer: Vec::new(),
            next_id: 1,
            starting_retry: StartingRetry::SPECIFIED,
            events: Vec::new(),
        })
    }

    /// Replaces the specified interval and bound for requests the runtime answers with
    /// `runtime_starting`, so a test need not wait the whole bound.
    pub fn set_starting_retry(&mut self, retry: StartingRetry) {
        self.starting_retry = retry;
    }

    /// Sends a request and returns its ID.
    async fn send(
        &mut self,
        op: &str,
        params: Map<String, Value>,
        request_id: Option<&RequestId>,
    ) -> Result<String, ClientError> {
        let id = self.next_id.to_string();
        self.next_id += 1;
        let request = Request {
            protocol: PROTOCOL_VERSION,
            tag: RequestTag::Request,
            id: id.clone(),
            op: op.to_owned(),
            params,
            request_id: request_id.cloned(),
        };
        let payload = serde_json::to_vec(&request)
            .map_err(|error| ClientError::Protocol(error.to_string()))?;
        let bytes = frame::encode(&payload)?;
        self.stream.write_all(&bytes).await?;
        Ok(id)
    }

    /// The next frame's payload, or none when the runtime closed the connection.
    async fn next_object(&mut self) -> Result<Option<Map<String, Value>>, ClientError> {
        loop {
            if let Some(found) = frame::decode(&self.buffer)? {
                let consumed = found.consumed;
                let object = frame::payload_object(found.payload)?;
                self.buffer.drain(..consumed);
                return Ok(Some(object));
            }
            let mut chunk = vec![0u8; 65_536];
            let n = self.stream.read(&mut chunk).await?;
            if n == 0 {
                return Ok(None);
            }
            self.buffer.extend_from_slice(&chunk[..n]);
        }
    }

    /// Reads envelopes until the response to `id` arrives, keeping the events in between.
    async fn response(&mut self, id: &str) -> Result<Option<Response>, ClientError> {
        loop {
            let Some(object) = self.next_object().await? else {
                return Ok(None);
            };
            let envelope: Envelope = serde_json::from_value(Value::Object(object))
                .map_err(|error| ClientError::Protocol(format!("envelope: {error}")))?;
            match envelope {
                Envelope::Response(response) if response.id.as_deref() == Some(id) => {
                    return Ok(Some(*response));
                }
                Envelope::Response(response) if response.id.is_none() => {
                    // The runtime couldn't read a frame: it reports once and closes.
                    return Ok(Some(*response));
                }
                Envelope::Response(response) => {
                    return Err(ClientError::Protocol(format!(
                        "a response to {:?} while waiting for {id}",
                        response.id
                    )));
                }
                Envelope::Event(event) => self.events.push(event),
                Envelope::Request(_) => {
                    return Err(ClientError::Protocol(
                        "a request from the runtime".to_owned(),
                    ));
                }
            }
        }
    }

    /// The next event: first those received while waiting for a response, in order, then the
    /// next one the runtime sends. None when the runtime closed the connection. A response here
    /// answers no request in flight, so it is a protocol error. Cancelling the future loses no
    /// frame: bytes join the buffer only once a read returns.
    pub async fn next_event(&mut self) -> Result<Option<Event>, ClientError> {
        if !self.events.is_empty() {
            return Ok(Some(self.events.remove(0)));
        }
        let Some(object) = self.next_object().await? else {
            return Ok(None);
        };
        match serde_json::from_value(Value::Object(object))
            .map_err(|error| ClientError::Protocol(format!("envelope: {error}")))?
        {
            Envelope::Event(event) => Ok(Some(event)),
            Envelope::Response(_) => Err(ClientError::Protocol(
                "a response while no request was in flight".to_owned(),
            )),
            Envelope::Request(_) => Err(ClientError::Protocol(
                "a request from the runtime".to_owned(),
            )),
        }
    }

    /// Sends a request and waits for its response, whether it reports a result or an error.
    /// While the runtime answers `runtime_starting`, the request is sent again within the
    /// bound ([`StartingRetry`]); after it, that answer is the response. The refusal consumes no
    /// request ID, so the same `request_id` travels each time.
    pub async fn call_raw(
        &mut self,
        op: &str,
        params: Map<String, Value>,
        request_id: Option<&RequestId>,
    ) -> Result<Response, ClientError> {
        let mut first_refusal: Option<Instant> = None;
        loop {
            let id = self.send(op, params.clone(), request_id).await?;
            let response = self
                .response(&id)
                .await?
                .ok_or_else(|| ClientError::Protocol(CONNECTION_CLOSED.to_owned()))?;
            let starting = response.id.is_some()
                && response
                    .error
                    .as_ref()
                    .is_some_and(|error| error.code == RUNTIME_STARTING);
            if !starting {
                return Ok(response);
            }
            let since = *first_refusal.get_or_insert_with(Instant::now);
            if !self.starting_retry.allows(since.elapsed()) {
                return Ok(response);
            }
            tokio::time::sleep(self.starting_retry.interval).await;
        }
    }

    /// Sends a request and waits for its response. A response that reports an error is
    /// returned as [`ClientError::Refused`].
    pub async fn call(
        &mut self,
        op: &str,
        params: Map<String, Value>,
        request_id: Option<&RequestId>,
    ) -> Result<Response, ClientError> {
        let response = self.call_raw(op, params, request_id).await?;
        if response.ok {
            Ok(response)
        } else {
            Err(ClientError::Refused(Box::new(
                response.error.unwrap_or_else(|| {
                    *registry::simple("internal_error", "The runtime refused without an error.")
                }),
            )))
        }
    }

    /// `session.hello`, with the handshake timeout and its own failure reasons.
    pub async fn hello(
        &mut self,
        identity: &ClientIdentity,
    ) -> Result<SessionHelloResult, ClientError> {
        let params = SessionHelloParams {
            versions: vec![u64::from(PROTOCOL_VERSION)],
            client: HelloClient {
                kind: identity.kind,
                name: Some(identity.name.clone()),
                version: identity.version.clone(),
            },
            caller: Caller {
                run_context: identity.run_context.clone(),
            },
        };
        let id = self
            .send(OperationName::SessionHello.as_str(), to_map(&params)?, None)
            .await?;
        let response = tokio::time::timeout(HANDSHAKE_TIMEOUT, self.response(&id))
            .await
            .map_err(|_| ClientError::Unavailable(UnavailableReason::HandshakeTimeout))??;
        match response {
            Some(response) if response.ok => typed(response.result.unwrap_or_default()),
            Some(response) => Err(ClientError::Refused(Box::new(
                response.error.unwrap_or_else(|| {
                    *registry::simple("internal_error", "The runtime refused without an error.")
                }),
            ))),
            None => Err(ClientError::Unavailable(
                UnavailableReason::ConnectionClosed,
            )),
        }
    }

    /// `session.authenticate` with the proof for this session's challenge.
    pub async fn authenticate(
        &mut self,
        credential: &Credential,
        hello: &SessionHelloResult,
    ) -> Result<SessionAuthenticateResult, ClientError> {
        let challenge = hello
            .challenge
            .as_deref()
            .and_then(base64::decode_url)
            .ok_or_else(|| ClientError::Protocol("hello carried no challenge".to_owned()))?;
        let key: [u8; 32] = base64::decode_url(&credential.key)
            .and_then(|key| key.try_into().ok())
            .ok_or_else(|| ClientError::Credential {
                name: credential.name.clone(),
                problem: CredentialProblem::Untrusted,
            })?;
        let params = SessionAuthenticateParams {
            principal_id: credential.principal_id.clone(),
            proof: auth::proof(
                &key,
                &hello.session_id,
                &credential.principal_id,
                &challenge,
            ),
        };
        let response = self
            .call(
                OperationName::SessionAuthenticate.as_str(),
                to_map(&params)?,
                None,
            )
            .await?;
        typed(response.result.unwrap_or_default())
    }
}

/// An authenticated session.
#[derive(Debug)]
pub struct Session {
    pub connection: Connection,
    pub hello: SessionHelloResult,
    pub principal: Principal,
    /// The operations the principal may call.
    pub operations: Vec<String>,
}

/// Connects, greets and authenticates as the named principal, in that order: a runtime that
/// can't be reached is reported before a credential that is missing.
pub async fn open_session(
    support: &Path,
    identity: &ClientIdentity,
) -> Result<Session, ClientError> {
    let paths = Paths::under(support);
    let uid = platform::current_uid();
    let mut connection = Connection::open(&paths.protocol_socket, uid).await?;
    let hello = connection.hello(identity).await?;
    let credential = read_credential(&paths.clients, &identity.name, uid)?;
    let authenticated = match connection.authenticate(&credential, &hello).await {
        Ok(authenticated) => authenticated,
        Err(ClientError::Refused(error))
            if matches!(
                error.code.as_str(),
                "enrollment_rejected" | "enrollment_expired"
            ) =>
        {
            // The enrollment ended without the person's approval, so the key authenticates
            // nothing ever again.
            remove_credential(
                &paths.clients,
                &identity.name,
                &credential.principal_id,
                uid,
            );
            return Err(ClientError::Refused(error));
        }
        Err(error) => return Err(error),
    };
    Ok(Session {
        connection,
        hello,
        principal: authenticated.principal,
        operations: authenticated.operations,
    })
}

/// The support directory's protocol socket.
pub fn protocol_socket(support: &Path) -> PathBuf {
    Paths::under(support).protocol_socket
}

/// Serializes parameters to the object a request carries.
pub fn to_map<T: serde::Serialize>(value: &T) -> Result<Map<String, Value>, ClientError> {
    match serde_json::to_value(value) {
        Ok(Value::Object(map)) => Ok(map),
        Ok(_) => Err(ClientError::Protocol(
            "parameters aren't an object".to_owned(),
        )),
        Err(error) => Err(ClientError::Protocol(error.to_string())),
    }
}

/// Reads a result as its typed shape. Results are open, so unknown members are ignored.
pub fn typed<T: DeserializeOwned>(result: Map<String, Value>) -> Result<T, ClientError> {
    serde_json::from_value(Value::Object(result))
        .map_err(|error| ClientError::Protocol(format!("result: {error}")))
}

/// Helpers the crate's tests share: a fake protocol endpoint and what it answers with.
#[cfg(test)]
pub(crate) mod testing {
    use super::*;

    pub(crate) fn temp_dir(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("oc-cli-{}-{name}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    pub(crate) fn fake_credential(name: &str) -> String {
        serde_json::to_string(&json!({
            "overcoil_credential": 1,
            "principal_id": "prn_01j8x3m0a2b4c6d8e0f2g4h6j8",
            "name": name,
            "key": "AAECAwQFBgcICQoLDA0ODxAREhMUFRYXGBkaGxwdHh8",
            "enrollment_id": "enr_01j8x3m0a2b4c6d8e0f2g4h6j8",
            "created_at": "2026-01-01T00:00:00Z"
        }))
        .unwrap()
    }

    /// A fake protocol endpoint that answers each request on one connection with the frames
    /// `answer` gives for the request's position and envelope, in order, and returns the requests
    /// it read.
    pub(crate) async fn fake_endpoint(
        socket: &Path,
        answer: impl Fn(usize, &Map<String, Value>) -> Vec<Value> + Send + 'static,
    ) -> tokio::task::JoinHandle<Vec<Map<String, Value>>> {
        let listener = tokio::net::UnixListener::bind(socket).unwrap();
        tokio::spawn(async move {
            let (mut stream, _) = listener.accept().await.unwrap();
            let mut buffer = Vec::new();
            let mut received = Vec::new();
            loop {
                let request = loop {
                    if let Some(found) = frame::decode(&buffer).unwrap() {
                        let consumed = found.consumed;
                        let object = frame::payload_object(found.payload).unwrap();
                        buffer.drain(..consumed);
                        break Some(object);
                    }
                    let mut chunk = vec![0u8; 4096];
                    let n = stream.read(&mut chunk).await.unwrap();
                    if n == 0 {
                        break None;
                    }
                    buffer.extend_from_slice(&chunk[..n]);
                };
                let Some(request) = request else {
                    return received;
                };
                let frames = answer(received.len(), &request);
                received.push(request);
                for reply in frames {
                    let bytes = frame::encode(reply.to_string().as_bytes()).unwrap();
                    stream.write_all(&bytes).await.unwrap();
                }
            }
        })
    }

    /// What the protocol example `name` expects: its response, and the events after it.
    pub(crate) fn expected(name: &str) -> Value {
        let examples = overcoil_fixtures::Manifest::load("protocol", "examples").unwrap();
        let case = examples
            .cases
            .iter()
            .find(|case| case.name == name)
            .unwrap();
        case.expected().unwrap().clone()
    }

    /// The response of the protocol example `name`, answering `request`.
    pub(crate) fn example(name: &str, request: &Map<String, Value>) -> Value {
        let mut response = expected(name)["response"].clone();
        response["id"] = request["id"].clone();
        response
    }
}

#[cfg(test)]
mod tests {
    use std::os::unix::fs::PermissionsExt;

    use super::testing::{example, fake_credential, fake_endpoint, temp_dir};
    use super::*;

    fn refusal(request: &Map<String, Value>, code: &str) -> Value {
        json!({"protocol": 1, "type": "response", "id": request["id"], "ok": false,
            "error": {"code": code, "message": "Refused.", "field": null, "spans": [],
                "diagnostics": [], "retryable": true, "next_step": null, "details": {}}})
    }

    fn empty_result(request: &Map<String, Value>) -> Value {
        json!({"protocol": 1, "type": "response", "id": request["id"], "ok": true, "result": {}})
    }

    /// A bound no test reaches, so a count of attempts never races the clock.
    const WITHIN_BOUND: StartingRetry = StartingRetry {
        interval: Duration::from_millis(1),
        bound: Duration::from_secs(60),
    };

    /// A bound the first refusal already passes, since no wait fits in it. What the bound allows
    /// in between is `StartingRetry::allows`, tested without a clock in the protocol crate.
    const PAST_BOUND: StartingRetry = StartingRetry {
        interval: Duration::from_millis(1),
        bound: Duration::ZERO,
    };

    #[tokio::test]
    async fn a_request_is_sent_again_while_the_runtime_is_starting() {
        let dir = temp_dir("starting-retried");
        let socket = dir.join("p.sock");
        let endpoint = fake_endpoint(&socket, |n, request| {
            vec![match n {
                0 | 1 => refusal(request, "runtime_starting"),
                _ => empty_result(request),
            }]
        })
        .await;
        let mut connection = Connection::open(&socket, platform::current_uid())
            .await
            .unwrap();
        connection.set_starting_retry(WITHIN_BOUND);
        let request_id: RequestId = "req-1".to_owned();
        let response = connection
            .call_raw("run.request", Map::new(), Some(&request_id))
            .await
            .unwrap();
        assert!(response.ok, "{response:?}");
        drop(connection);
        let received = endpoint.await.unwrap();
        let ids: Vec<&Value> = received.iter().map(|request| &request["id"]).collect();
        assert_eq!(ids, [&json!("1"), &json!("2"), &json!("3")]);
        for request in &received {
            assert_eq!(request["op"], "run.request");
            assert_eq!(
                request["request_id"], "req-1",
                "the refusal consumed no request ID"
            );
        }
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Opening a session, as every CLI command and the MCP adapter do: the hello is served while
    /// the runtime starts, and `session.authenticate` is sent again until it is served too.
    #[tokio::test]
    async fn authentication_waits_for_the_runtime_to_finish_starting() {
        let dir = temp_dir("starting-session");
        let socket = dir.join("p.sock");
        let endpoint = fake_endpoint(&socket, |n, request| {
            vec![match n {
                0 => example("session-hello", request),
                1 | 2 => refusal(request, "runtime_starting"),
                _ => example("session-authenticate", request),
            }]
        })
        .await;
        let mut connection = Connection::open(&socket, platform::current_uid())
            .await
            .unwrap();
        connection.set_starting_retry(WITHIN_BOUND);
        let identity = ClientIdentity {
            kind: ClientKind::Mcp,
            name: "local".to_owned(),
            version: "0.1.0".to_owned(),
            run_context: None,
        };
        let hello = connection.hello(&identity).await.unwrap();
        let credential: Credential = serde_json::from_str(&fake_credential("local")).unwrap();
        let authenticated = connection.authenticate(&credential, &hello).await.unwrap();
        assert!(!authenticated.operations.is_empty());
        drop(connection);
        let ops: Vec<Value> = endpoint
            .await
            .unwrap()
            .into_iter()
            .map(|request| request["op"].clone())
            .collect();
        assert_eq!(
            ops,
            [
                "session.hello",
                "session.authenticate",
                "session.authenticate",
                "session.authenticate"
            ]
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn after_the_bound_the_runtime_starting_answer_is_the_response() {
        let dir = temp_dir("starting-bounded");
        let socket = dir.join("p.sock");
        let endpoint = fake_endpoint(&socket, |_, request| {
            vec![refusal(request, "runtime_starting")]
        })
        .await;
        let mut connection = Connection::open(&socket, platform::current_uid())
            .await
            .unwrap();
        connection.set_starting_retry(PAST_BOUND);
        let response = connection
            .call_raw("command.list", Map::new(), None)
            .await
            .unwrap();
        assert_eq!(response.error.unwrap().code, "runtime_starting");
        drop(connection);
        // No wait fits in the bound, so the first refusal is the response.
        let attempts = endpoint.await.unwrap().len();
        assert_eq!(attempts, 1, "{attempts} attempts");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn another_refusal_is_the_response_at_once() {
        let dir = temp_dir("starting-other");
        let socket = dir.join("p.sock");
        // Another retryable code: only `runtime_starting` is sent again.
        let endpoint = fake_endpoint(&socket, |_, request| {
            vec![refusal(request, "shutting_down")]
        })
        .await;
        let mut connection = Connection::open(&socket, platform::current_uid())
            .await
            .unwrap();
        let response = connection
            .call_raw("command.list", Map::new(), None)
            .await
            .unwrap();
        assert_eq!(response.error.unwrap().code, "shutting_down");
        drop(connection);
        assert_eq!(endpoint.await.unwrap().len(), 1);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn the_endpoint_check_names_each_reason() {
        let dir = temp_dir("endpoint");
        let uid = platform::current_uid();
        let long = dir.join("x".repeat(MAX_SOCKET_PATH_BYTES));
        assert_eq!(
            check_endpoint(&long, uid),
            Err(UnavailableReason::SocketPathTooLong)
        );
        assert_eq!(
            check_endpoint(&dir.join("missing.sock"), uid),
            Err(UnavailableReason::SocketMissing)
        );
        let file = dir.join("file.sock");
        std::fs::write(&file, b"").unwrap();
        assert_eq!(
            check_endpoint(&file, uid),
            Err(UnavailableReason::SocketUntrusted)
        );
        let link = dir.join("link.sock");
        std::os::unix::fs::symlink(&file, &link).unwrap();
        assert_eq!(
            check_endpoint(&link, uid),
            Err(UnavailableReason::SocketUntrusted)
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_credential_is_refused_unless_it_is_a_private_regular_file_of_this_user() {
        let dir = temp_dir("credential");
        let uid = platform::current_uid();
        let missing = read_credential(&dir, "cli", uid).unwrap_err();
        assert!(matches!(
            missing,
            ClientError::Credential {
                problem: CredentialProblem::NoCredential,
                ..
            }
        ));
        let path = dir.join("cli.json");
        std::fs::write(&path, fake_credential("cli")).unwrap();
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o640)).unwrap();
        assert!(matches!(
            read_credential(&dir, "cli", uid).unwrap_err(),
            ClientError::Credential {
                problem: CredentialProblem::Untrusted,
                ..
            }
        ));
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o600)).unwrap();
        let credential = read_credential(&dir, "cli", uid).unwrap();
        assert_eq!(credential.name, "cli");
        let link = dir.join("linked.json");
        std::os::unix::fs::symlink(&path, &link).unwrap();
        assert!(matches!(
            read_credential(&dir, "linked", uid).unwrap_err(),
            ClientError::Credential {
                problem: CredentialProblem::Untrusted,
                ..
            }
        ));
        let other = dir.join("other.json");
        std::fs::write(&other, fake_credential("cli")).unwrap();
        std::fs::set_permissions(&other, std::fs::Permissions::from_mode(0o600)).unwrap();
        assert!(
            matches!(
                read_credential(&dir, "other", uid).unwrap_err(),
                ClientError::Credential {
                    problem: CredentialProblem::Untrusted,
                    ..
                }
            ),
            "a file whose name member differs from the file name"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    fn typed_credential(name: &str, principal_id: &str) -> Credential {
        let mut credential: Credential = serde_json::from_str(&fake_credential(name)).unwrap();
        credential.principal_id = principal_id.to_owned();
        credential
    }

    #[test]
    fn a_credential_is_written_private_and_replaces_one_of_its_name() {
        let dir = temp_dir("write");
        let uid = platform::current_uid();
        let clients = dir.join("clients");
        write_credential(&clients, &typed_credential("cli", "prn_a")).unwrap();
        let mode = |path: &Path| std::fs::metadata(path).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode(&clients), 0o700);
        assert_eq!(mode(&clients.join("cli.json")), 0o600);
        // A temporary file an interrupted write left is replaced, and none stays behind.
        std::fs::write(clients.join(".cli.json.tmp"), b"left").unwrap();
        write_credential(&clients, &typed_credential("cli", "prn_b")).unwrap();
        assert_eq!(
            read_credential(&clients, "cli", uid).unwrap().principal_id,
            "prn_b"
        );
        let names: Vec<_> = std::fs::read_dir(&clients)
            .unwrap()
            .map(|entry| entry.unwrap().file_name())
            .collect();
        assert_eq!(names, ["cli.json"]);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_credential_is_not_written_under_a_name_or_into_a_directory_it_could_escape_by() {
        let dir = temp_dir("write-refused");
        let clients = dir.join("clients");
        std::fs::create_dir(&clients).unwrap();
        for name in ["../outside", "a/b", "", "Upper", "x.json"] {
            let error = write_credential(&clients, &typed_credential(name, "prn_a")).unwrap_err();
            assert_eq!(error.kind(), io::ErrorKind::InvalidInput, "{name:?}");
        }
        assert_eq!(std::fs::read_dir(&clients).unwrap().count(), 0);
        assert!(!dir.join("outside.json").exists());

        // A directory that is a symbolic link to another, or a file, is refused.
        let elsewhere = dir.join("elsewhere");
        std::fs::create_dir(&elsewhere).unwrap();
        let linked = dir.join("linked");
        std::os::unix::fs::symlink(&elsewhere, &linked).unwrap();
        assert!(write_credential(&linked, &typed_credential("cli", "prn_a")).is_err());
        assert_eq!(std::fs::read_dir(&elsewhere).unwrap().count(), 0);
        let file = dir.join("file");
        std::fs::write(&file, b"").unwrap();
        assert!(write_credential(&file, &typed_credential("cli", "prn_a")).is_err());
        assert_eq!(std::fs::read(&file).unwrap(), b"");

        // A failed write leaves no temporary file: here the name is taken by a directory.
        std::fs::create_dir(clients.join("cli.json")).unwrap();
        assert!(write_credential(&clients, &typed_credential("cli", "prn_a")).is_err());
        assert!(!clients.join(".cli.json.tmp").exists());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_credential_is_removed_only_when_it_names_the_principal() {
        let dir = temp_dir("remove");
        let uid = platform::current_uid();
        let clients = dir.join("clients");
        write_credential(&clients, &typed_credential("cli", "prn_a")).unwrap();
        remove_credential(&clients, "cli", "prn_b", uid);
        assert!(
            clients.join("cli.json").exists(),
            "another principal's file stays"
        );
        remove_credential(&clients, "cli", "prn_a", uid);
        assert!(!clients.join("cli.json").exists());

        // A name that is not a principal name reaches nothing outside the directory, even a
        // file that would match.
        let outside = dir.join("outside.json");
        std::fs::write(&outside, fake_credential("../outside")).unwrap();
        std::fs::set_permissions(&outside, std::fs::Permissions::from_mode(0o600)).unwrap();
        remove_credential(
            &clients,
            "../outside",
            "prn_01j8x3m0a2b4c6d8e0f2g4h6j8",
            uid,
        );
        assert!(outside.exists());

        // A symbolic link stays, and so does the file it points at.
        write_credential(&clients, &typed_credential("cli", "prn_a")).unwrap();
        std::os::unix::fs::symlink(clients.join("cli.json"), clients.join("linked.json")).unwrap();
        remove_credential(&clients, "linked", "prn_a", uid);
        assert!(clients.join("linked.json").exists());
        assert!(clients.join("cli.json").exists());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn client_errors_become_registry_errors_and_never_show_a_key() {
        let error = ClientError::Unavailable(UnavailableReason::ConnectionRefused).into_error();
        assert_eq!(error.code, "runtime_unavailable");
        assert_eq!(error.details["reason"], "connection_refused");
        assert_eq!(error.next_step.as_ref().unwrap().action, "open_app");
        let error = ClientError::Credential {
            name: "cli".to_owned(),
            problem: CredentialProblem::NoCredential,
        }
        .into_error();
        assert_eq!(error.code, "client_not_enrolled");
        assert_eq!(error.details["reason"], "no_credential");
        let shown = format!("{:?}", ClientError::Protocol("x".to_owned()));
        assert!(shown.contains("Protocol"));
    }
}
