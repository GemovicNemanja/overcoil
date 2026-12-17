//! The protocol client: the app's side of `spec/protocol/transport.md` and `principals.md`.
//!
//! The core speaks to the runtime through [`ProtocolClient`], one method that sends an operation
//! and returns its result or the runtime's refusal. [`Session`] implements it over a
//! [`Transport`], with the hello exchange, version negotiation and the session proof; tests
//! implement it with a fake fed from the protocol's examples. [`ops`] adds the typed calls the
//! core makes.

pub mod base64;
pub mod credential;
pub mod ops;
pub mod paths;
pub mod proof;
pub mod session;
pub mod transport;

use std::fmt;

use overcoil_protocol::envelope::{Event, ProtocolError};
use overcoil_protocol::ops::OperationName;
use serde_json::{Map, Value};

pub use credential::{
    ClientKey, CredentialError, load_credential, remove_credential, write_credential,
};
pub use paths::Paths;
pub use session::{Greeted, Session};
pub use transport::{HANDSHAKE_TIMEOUT, SocketTransport, Transport, TransportError};

/// What the core needs from the runtime: one request, one answer.
pub trait ProtocolClient {
    /// Sends `op` with `params` and waits for its response. `request_id` is sent for the
    /// deduplicated operations and nothing else. A refusal is [`ClientError::Refused`].
    fn call(
        &mut self,
        op: OperationName,
        params: Map<String, Value>,
        request_id: Option<String>,
    ) -> Result<Map<String, Value>, ClientError>;

    /// Takes the events the client's subscriptions delivered since the last call, oldest
    /// first. A client that opens no subscription has none.
    fn take_events(&mut self) -> Vec<Event> {
        Vec::new()
    }

    /// How many sessions the client has opened. A subscription lives only in the session that
    /// opened it, so one opened when this answered another number is gone. A client of one
    /// session answers 0.
    fn sessions(&self) -> u64 {
        0
    }
}

impl<T: ProtocolClient + ?Sized> ProtocolClient for Box<T> {
    fn call(
        &mut self,
        op: OperationName,
        params: Map<String, Value>,
        request_id: Option<String>,
    ) -> Result<Map<String, Value>, ClientError> {
        (**self).call(op, params, request_id)
    }

    fn take_events(&mut self) -> Vec<Event> {
        (**self).take_events()
    }

    fn sessions(&self) -> u64 {
        (**self).sessions()
    }
}

/// Why a call produced no result.
#[derive(Debug, Clone, PartialEq)]
pub enum ClientError {
    /// The runtime answered with an error object.
    Refused(Box<ProtocolError>),
    /// The connection failed or the runtime broke the framing. Reported as `runtime_unavailable`
    /// or `internal_error` as `spec/protocol/transport.md` states.
    Transport(TransportError),
    /// The response doesn't have the shape the operation's schema gives it.
    Malformed { op: String, reason: String },
    /// The credential file can't be used, with the reason `spec/protocol/principals.md` names.
    Credential(CredentialError),
    /// The runtime's hello reply doesn't allow the next step.
    Handshake(String),
}

impl ClientError {
    /// The error code a surface reports for this failure.
    pub fn code(&self) -> &str {
        match self {
            Self::Refused(error) => &error.code,
            Self::Transport(error) => error.code(),
            Self::Malformed { .. } | Self::Handshake(_) => "internal_error",
            Self::Credential(_) => "client_not_enrolled",
        }
    }

    /// Whether the runtime refused with this code.
    pub fn is_refusal(&self, code: &str) -> bool {
        matches!(self, Self::Refused(error) if error.code == code)
    }
}

impl fmt::Display for ClientError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Refused(error) => write!(f, "{}: {}", error.code, error.message),
            Self::Transport(error) => write!(f, "{error}"),
            Self::Malformed { op, reason } => write!(f, "{op} answered out of shape: {reason}"),
            Self::Credential(error) => write!(f, "{error}"),
            Self::Handshake(reason) => write!(f, "handshake failed: {reason}"),
        }
    }
}

impl std::error::Error for ClientError {}

impl From<TransportError> for ClientError {
    fn from(error: TransportError) -> Self {
        Self::Transport(error)
    }
}

impl From<CredentialError> for ClientError {
    fn from(error: CredentialError) -> Self {
        Self::Credential(error)
    }
}
