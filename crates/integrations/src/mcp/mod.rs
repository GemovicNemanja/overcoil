//! The MCP adapter's tool surface (`spec/mcp/`): the registry, each tool's schemas derived from
//! its operation, the argument check, the guidance document and the JSON-RPC server.
//!
//! Everything here sits on the local protocol through a [`server::Backend`], which the `cli`
//! crate implements over its protocol client. The adapter executes nothing, stores nothing and
//! reaches no human decision: every tool is a protocol-endpoint operation or work the adapter
//! does offline, and the approval endpoint is not something a backend can name.

pub mod errors;
pub mod guidance;
pub mod schemas;
pub mod server;
pub mod surface;
pub mod validate;
