//! A session on the protocol endpoint: `session.hello`, `session.authenticate` with the
//! credential's proof, then requests answered by ID (`spec/protocol/transport.md`).
//!
//! Requests are sent one at a time and answered in order here, so `id` is a counter. Events the
//! runtime sends between responses are kept aside for the core to read.

use std::time::{Duration, Instant};

use overcoil_protocol::credential::Credential;
use overcoil_protocol::envelope::{Envelope, Event, ProtocolError, Request, RequestTag};
use overcoil_protocol::ops::{
    Caller, ClientKind, HelloClient, OperationName, Principal, SessionAuthenticateParams,
    SessionAuthenticateResult, SessionHelloParams, SessionHelloResult,
};
use overcoil_protocol::starting::{RUNTIME_STARTING, StartingRetry};
use overcoil_protocol::{PROTOCOL_VERSION, SessionId};
use serde::de::DeserializeOwned;
use serde_json::{Map, Value};

use super::transport::{HANDSHAKE_TIMEOUT, Transport, payload_object};
use super::{ClientError, ProtocolClient, base64, proof};

/// The product version the hello exchange shows the runtime. Informational: it never decides
/// compatibility.
pub const CLIENT_VERSION: &str = env!("CARGO_PKG_VERSION");

/// A connection after a successful hello, before authentication.
pub struct Greeted<T: Transport> {
    transport: T,
    next_id: u64,
    session_id: SessionId,
    challenge: Vec<u8>,
    hello: SessionHelloResult,
    events: Vec<Event>,
    starting_retry: StartingRetry,
}

/// An authenticated session, the core's [`ProtocolClient`].
pub struct Session<T: Transport> {
    transport: T,
    next_id: u64,
    session_id: SessionId,
    principal: Principal,
    operations: Vec<String>,
    events: Vec<Event>,
    starting_retry: StartingRetry,
}

/// The one-way exchange of a request and its response over a transport.
fn exchange<T: Transport>(
    transport: &mut T,
    next_id: &mut u64,
    events: &mut Vec<Event>,
    op: OperationName,
    params: Map<String, Value>,
    request_id: Option<String>,
    timeout: Option<Duration>,
) -> Result<Map<String, Value>, ClientError> {
    *next_id += 1;
    let id = next_id.to_string();
    let request = Request {
        protocol: PROTOCOL_VERSION,
        tag: RequestTag::Request,
        id: id.clone(),
        op: op.as_str().to_owned(),
        params,
        request_id,
    };
    let payload = serde_json::to_vec(&request).map_err(|error| ClientError::Malformed {
        op: op.as_str().to_owned(),
        reason: error.to_string(),
    })?;
    transport.send(&payload)?;
    loop {
        let bytes = transport.receive(timeout)?;
        let object = payload_object(&bytes)?;
        let envelope: Envelope =
            serde_json::from_value(Value::Object(object)).map_err(|error| {
                ClientError::Malformed {
                    op: op.as_str().to_owned(),
                    reason: format!("not an envelope: {error}"),
                }
            })?;
        match envelope {
            Envelope::Event(event) => events.push(event),
            Envelope::Request(_) => {
                return Err(ClientError::Malformed {
                    op: op.as_str().to_owned(),
                    reason: "the runtime sent a request".to_owned(),
                });
            }
            Envelope::Response(response) => {
                if response.id.as_deref() != Some(id.as_str()) && response.id.is_some() {
                    // Requests go out one at a time, so an answer to another ID is a defect.
                    return Err(ClientError::Malformed {
                        op: op.as_str().to_owned(),
                        reason: format!("answered request {:?}, not {id}", response.id),
                    });
                }
                return match (response.ok, response.result, response.error) {
                    (true, Some(result), _) => Ok(result),
                    (false, _, Some(error)) => Err(ClientError::Refused(Box::new(error))),
                    _ => Err(ClientError::Malformed {
                        op: op.as_str().to_owned(),
                        reason: "ok without result, or a refusal without error".to_owned(),
                    }),
                };
            }
        }
    }
}

/// [`exchange`], sent again while the runtime answers `runtime_starting` and the bound allows
/// ([`StartingRetry`]); after it, that refusal is the answer. The refusal consumes no request ID,
/// so the same one travels each time. Each response is waited for at most
/// [`RESPONSE_TIMEOUT`](crate::approval::RESPONSE_TIMEOUT), the approval channel's bound, so a
/// runtime that stops answering is a transport error, which the core reports as the runtime
/// being unavailable, rather than a read that never ends.
fn exchange_retrying<T: Transport>(
    transport: &mut T,
    next_id: &mut u64,
    events: &mut Vec<Event>,
    op: OperationName,
    params: Map<String, Value>,
    request_id: Option<String>,
    retry: StartingRetry,
) -> Result<Map<String, Value>, ClientError> {
    let mut first_refusal: Option<Instant> = None;
    loop {
        let outcome = exchange(
            transport,
            next_id,
            events,
            op,
            params.clone(),
            request_id.clone(),
            Some(crate::approval::RESPONSE_TIMEOUT),
        );
        match outcome {
            Err(error) if error.is_refusal(RUNTIME_STARTING) => {
                let since = *first_refusal.get_or_insert_with(Instant::now);
                if !retry.allows(since.elapsed()) {
                    return Err(error);
                }
                std::thread::sleep(retry.interval);
            }
            other => return other,
        }
    }
}

fn typed<R: DeserializeOwned>(
    op: OperationName,
    result: Map<String, Value>,
) -> Result<R, ClientError> {
    serde_json::from_value(Value::Object(result)).map_err(|error| ClientError::Malformed {
        op: op.as_str().to_owned(),
        reason: error.to_string(),
    })
}

impl<T: Transport> Greeted<T> {
    /// Sends `session.hello` as the app and reads the reply. `name` is the credential's name.
    pub fn hello(mut transport: T, name: &str) -> Result<Self, ClientError> {
        let params = SessionHelloParams {
            versions: vec![u64::from(PROTOCOL_VERSION)],
            client: HelloClient {
                kind: ClientKind::App,
                name: Some(name.to_owned()),
                version: CLIENT_VERSION.to_owned(),
            },
            caller: Caller { run_context: None },
        };
        let params = to_params(OperationName::SessionHello, &params)?;
        let mut next_id = 0;
        let mut events = Vec::new();
        let result = exchange(
            &mut transport,
            &mut next_id,
            &mut events,
            OperationName::SessionHello,
            params,
            None,
            Some(HANDSHAKE_TIMEOUT),
        )?;
        let hello: SessionHelloResult = typed(OperationName::SessionHello, result)?;
        if hello.selected_version != u64::from(PROTOCOL_VERSION) {
            return Err(ClientError::Handshake(format!(
                "the runtime selected protocol version {}",
                hello.selected_version
            )));
        }
        let challenge = hello
            .challenge
            .as_deref()
            .and_then(base64::decode_url)
            .ok_or_else(|| ClientError::Handshake("no challenge in the hello".to_owned()))?;
        Ok(Self {
            transport,
            next_id,
            session_id: hello.session_id.clone(),
            challenge,
            hello,
            events,
            starting_retry: StartingRetry::SPECIFIED,
        })
    }

    /// Replaces the specified interval and bound for requests the runtime answers with
    /// `runtime_starting`, for this session and the one it becomes, so a test need not wait the
    /// whole bound.
    pub fn with_starting_retry(mut self, retry: StartingRetry) -> Self {
        self.starting_retry = retry;
        self
    }

    /// What the runtime said in its hello.
    pub fn hello_result(&self) -> &SessionHelloResult {
        &self.hello
    }

    /// Proves the credential's key and becomes an authenticated session.
    pub fn authenticate(mut self, credential: &Credential) -> Result<Session<T>, ClientError> {
        let key = base64::decode_url(&credential.key).ok_or_else(|| {
            ClientError::Handshake("the credential\u{2019}s key is not base64url".to_owned())
        })?;
        let proof = proof::proof(
            &key,
            &self.session_id,
            &credential.principal_id,
            &self.challenge,
        );
        let params = SessionAuthenticateParams {
            principal_id: credential.principal_id.clone(),
            proof,
        };
        let params = to_params(OperationName::SessionAuthenticate, &params)?;
        let result = exchange_retrying(
            &mut self.transport,
            &mut self.next_id,
            &mut self.events,
            OperationName::SessionAuthenticate,
            params,
            None,
            self.starting_retry,
        )?;
        let authenticated: SessionAuthenticateResult =
            typed(OperationName::SessionAuthenticate, result)?;
        Ok(Session {
            transport: self.transport,
            next_id: self.next_id,
            session_id: self.session_id,
            principal: authenticated.principal,
            operations: authenticated.operations,
            events: self.events,
            starting_retry: self.starting_retry,
        })
    }
}

impl<T: Transport> Session<T> {
    /// The transport underneath, for a test that inspects what was sent.
    pub fn transport(&self) -> &T {
        &self.transport
    }

    /// The runtime's ID for this session.
    pub fn session_id(&self) -> &str {
        &self.session_id
    }

    /// The principal the session acts as.
    pub fn principal(&self) -> &Principal {
        &self.principal
    }

    /// The operations the runtime listed for this principal.
    pub fn operations(&self) -> &[String] {
        &self.operations
    }

    /// Whether the runtime listed an operation for this session.
    pub fn serves(&self, op: OperationName) -> bool {
        self.operations.iter().any(|name| name == op.as_str())
    }

    /// Takes the events received so far.
    pub fn take_events(&mut self) -> Vec<Event> {
        std::mem::take(&mut self.events)
    }
}

impl<T: Transport> ProtocolClient for Session<T> {
    fn call(
        &mut self,
        op: OperationName,
        params: Map<String, Value>,
        request_id: Option<String>,
    ) -> Result<Map<String, Value>, ClientError> {
        exchange_retrying(
            &mut self.transport,
            &mut self.next_id,
            &mut self.events,
            op,
            params,
            request_id,
            self.starting_retry,
        )
    }

    fn take_events(&mut self) -> Vec<Event> {
        Session::take_events(self)
    }
}

/// Serializes typed parameters into the object a request carries.
pub fn to_params<P: serde::Serialize>(
    op: OperationName,
    params: &P,
) -> Result<Map<String, Value>, ClientError> {
    match serde_json::to_value(params) {
        Ok(Value::Object(object)) => Ok(object),
        Ok(other) => Err(ClientError::Malformed {
            op: op.as_str().to_owned(),
            reason: format!("parameters serialize to {other}, not an object"),
        }),
        Err(error) => Err(ClientError::Malformed {
            op: op.as_str().to_owned(),
            reason: error.to_string(),
        }),
    }
}

/// A refusal the runtime returns for a request, for callers that build one by hand.
pub fn refusal(error: ProtocolError) -> ClientError {
    ClientError::Refused(Box::new(error))
}
