//! Frames over a connection: the client side of `spec/protocol/transport.md`.
//!
//! [`Transport`] moves one frame's payload at a time. [`SocketTransport`] is the Unix domain
//! socket connection with the client-side checks the contract requires before connecting; a test
//! implements the trait over a buffer.

use std::fmt;
use std::io::{Read, Write};
use std::os::unix::fs::{FileTypeExt, MetadataExt};
use std::os::unix::net::UnixStream;
use std::path::Path;
use std::time::Duration;

use overcoil_protocol::frame::{self, FrameError, LENGTH_PREFIX_BYTES, MAX_FRAME_BYTES};

/// The `session.hello` answer must arrive within this long of connecting.
pub const HANDSHAKE_TIMEOUT: Duration = Duration::from_secs(5);

/// The longest an endpoint's absolute path may be: the macOS socket address limit less its NUL.
pub const MAX_SOCKET_PATH_BYTES: usize = 103;

/// Why bytes couldn't be moved. Each variant maps to a registry code and, for
/// `runtime_unavailable`, the reason the transport contract lists.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TransportError {
    /// The endpoint path exceeds [`MAX_SOCKET_PATH_BYTES`].
    SocketPathTooLong,
    /// The endpoint path doesn't exist.
    SocketMissing,
    /// The path isn't a socket owned by the client's user, or it's a symbolic link.
    SocketUntrusted,
    /// Nothing accepts connections on the socket.
    ConnectionRefused,
    /// No `session.hello` response arrived in time.
    HandshakeTimeout,
    /// The runtime closed the connection before answering `session.hello`.
    ConnectionClosed,
    /// The connection failed after the handshake, or a write failed.
    Io(String),
    /// The runtime broke the framing. The client closes the connection and reports
    /// `internal_error`.
    InvalidFrame(FrameError),
}

impl TransportError {
    /// The registry code a surface reports.
    pub fn code(&self) -> &'static str {
        match self {
            Self::SocketPathTooLong
            | Self::SocketMissing
            | Self::SocketUntrusted
            | Self::ConnectionRefused
            | Self::HandshakeTimeout
            | Self::ConnectionClosed => "runtime_unavailable",
            Self::Io(_) | Self::InvalidFrame(_) => "internal_error",
        }
    }

    /// The `details.reason` of a `runtime_unavailable`, when this is one.
    pub fn reason(&self) -> Option<&'static str> {
        match self {
            Self::SocketPathTooLong => Some("socket_path_too_long"),
            Self::SocketMissing => Some("socket_missing"),
            Self::SocketUntrusted => Some("socket_untrusted"),
            Self::ConnectionRefused => Some("connection_refused"),
            Self::HandshakeTimeout => Some("handshake_timeout"),
            Self::ConnectionClosed => Some("connection_closed"),
            Self::Io(_) | Self::InvalidFrame(_) => None,
        }
    }
}

impl fmt::Display for TransportError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Io(reason) => write!(f, "connection failed: {reason}"),
            Self::InvalidFrame(error) => write!(f, "the runtime sent an invalid frame: {error}"),
            other => match other.reason() {
                Some(reason) => write!(f, "runtime unavailable: {reason}"),
                None => f.write_str("runtime unavailable"),
            },
        }
    }
}

impl std::error::Error for TransportError {}

impl From<FrameError> for TransportError {
    fn from(error: FrameError) -> Self {
        Self::InvalidFrame(error)
    }
}

/// One frame each way. Payloads are the bytes inside the length prefix.
pub trait Transport {
    /// Sends one payload as a frame.
    fn send(&mut self, payload: &[u8]) -> Result<(), TransportError>;
    /// Receives the next frame's payload. `timeout` bounds the wait when the transport can
    /// honour one; a transport that can't waits as it must.
    fn receive(&mut self, timeout: Option<Duration>) -> Result<Vec<u8>, TransportError>;
}

/// A Unix domain socket connection to an endpoint.
#[derive(Debug)]
pub struct SocketTransport {
    stream: UnixStream,
    /// The read timeout in force, so the socket option is set only when it changes: setting it
    /// again on a connection the peer has closed fails on macOS before the buffered bytes are read.
    timeout: Option<Duration>,
    /// Whether a frame has arrived, so a wait that runs out after it is no longer the
    /// handshake's.
    answered: bool,
}

impl SocketTransport {
    /// Checks the endpoint path as the contract requires and connects. `uid` is the client's own
    /// user ID, which the platform adapter supplies.
    pub fn connect(path: &Path, uid: u32) -> Result<Self, TransportError> {
        if path.as_os_str().len() > MAX_SOCKET_PATH_BYTES {
            return Err(TransportError::SocketPathTooLong);
        }
        let metadata = match std::fs::symlink_metadata(path) {
            Ok(metadata) => metadata,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                return Err(TransportError::SocketMissing);
            }
            Err(error) => return Err(TransportError::Io(error.to_string())),
        };
        if !metadata.file_type().is_socket() || metadata.uid() != uid {
            return Err(TransportError::SocketUntrusted);
        }
        let stream = match UnixStream::connect(path) {
            Ok(stream) => stream,
            Err(error) if error.kind() == std::io::ErrorKind::ConnectionRefused => {
                return Err(TransportError::ConnectionRefused);
            }
            Err(error) => return Err(TransportError::Io(error.to_string())),
        };
        Ok(Self {
            stream,
            timeout: None,
            answered: false,
        })
    }
}

impl Transport for SocketTransport {
    fn send(&mut self, payload: &[u8]) -> Result<(), TransportError> {
        let bytes = frame::encode(payload)?;
        self.stream
            .write_all(&bytes)
            .map_err(|error| TransportError::Io(error.to_string()))
    }

    fn receive(&mut self, timeout: Option<Duration>) -> Result<Vec<u8>, TransportError> {
        if self.timeout != timeout {
            match self.stream.set_read_timeout(timeout) {
                Ok(()) => self.timeout = timeout,
                // macOS refuses every socket option with EINVAL once the peer has closed the
                // connection, even while its last frames are still buffered. A read then can't
                // block, so it goes ahead without the timeout and returns those frames, then
                // the close.
                Err(error) if peer_closed(&error) => {}
                Err(error) => return Err(TransportError::Io(error.to_string())),
            }
        }
        let wait = Wait {
            bounded: timeout.is_some(),
            handshake: !self.answered,
        };
        let mut prefix = [0u8; LENGTH_PREFIX_BYTES];
        read_exact(&mut self.stream, &mut prefix, wait)?;
        // The prefix alone decides whether the payload is read at all.
        let length = u32::from_be_bytes(prefix);
        if length == 0 || length > MAX_FRAME_BYTES {
            return Err(FrameError::LengthOutOfBounds { length }.into());
        }
        let mut payload = vec![0u8; length as usize];
        read_exact(&mut self.stream, &mut payload, wait)?;
        self.answered = true;
        Ok(payload)
    }
}

/// Whether setting a socket option failed because the peer closed the connection: EINVAL from
/// the operating system. The standard library's own refusal of a zero timeout is also
/// `InvalidInput` but carries no OS error, so it stays an error. The approval client passes over
/// the same refusal.
pub(crate) fn peer_closed(error: &std::io::Error) -> bool {
    error.kind() == std::io::ErrorKind::InvalidInput && error.raw_os_error().is_some()
}

/// How a read waits: whether a timeout bounds it, and whether it waits for the first frame,
/// the hello's response.
#[derive(Debug, Clone, Copy)]
struct Wait {
    bounded: bool,
    handshake: bool,
}

/// Reads `buffer` in full. Under a timeout, a close is `ConnectionClosed`, and a wait that runs
/// out is `HandshakeTimeout` before the first frame and an I/O error after it.
fn read_exact(
    stream: &mut UnixStream,
    buffer: &mut [u8],
    wait: Wait,
) -> Result<(), TransportError> {
    stream
        .read_exact(buffer)
        .map_err(|error| match error.kind() {
            std::io::ErrorKind::UnexpectedEof if wait.bounded => TransportError::ConnectionClosed,
            std::io::ErrorKind::WouldBlock | std::io::ErrorKind::TimedOut
                if wait.bounded && wait.handshake =>
            {
                TransportError::HandshakeTimeout
            }
            std::io::ErrorKind::WouldBlock | std::io::ErrorKind::TimedOut if wait.bounded => {
                TransportError::Io("no response within the read timeout".to_owned())
            }
            _ => TransportError::Io(error.to_string()),
        })
}

/// Splits a payload into the object the envelope rules require, or the framing error.
pub fn payload_object(
    payload: &[u8],
) -> Result<serde_json::Map<String, serde_json::Value>, TransportError> {
    Ok(frame::payload_object(payload)?)
}
