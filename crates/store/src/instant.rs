//! Instants: the store keeps them as integer Unix milliseconds, and a record carries the
//! protocol's RFC 3339 string. The conversions are the `protocol` crate's, re-exported so every
//! write here names them the same way.

pub use overcoil_protocol::time::{parse_time, to_time};
