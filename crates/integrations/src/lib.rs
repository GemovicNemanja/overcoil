//! Overcoil's integrations with other programs: the MCP adapter's tool surface (`spec/mcp/`) and
//! the Raycast export (`spec/export/`).
//!
//! The `overcoil mcp` subcommand in the `cli` crate runs [`mcp::server::Server`] over stdio with
//! a backend holding the protocol session. Nothing in `mcp` performs I/O beyond what the backend
//! does, the export reads and writes only the paths its caller hands it, and nothing here
//! reaches the approval endpoint.
#![forbid(unsafe_code)]

pub mod export;
pub mod mcp;
