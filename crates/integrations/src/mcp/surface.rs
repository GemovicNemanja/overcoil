//! The tool surface registry, `spec/mcp/surface.json`, embedded at compile time.
//!
//! The registry names every tool with the operation behind it, the operations the adapter keeps
//! to itself and the guidance sections. Nothing here lists a tool: the adapter reads the file.

use std::sync::OnceLock;

use serde::Deserialize;

const SURFACE_JSON: &str = include_str!("../../../../spec/mcp/surface.json");

/// The version of the tool surface this adapter serves.
pub const TOOL_SURFACE: u64 = 1;

/// Which schema defines a tool's operation.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SchemaKind {
    /// `spec/protocol/operations.schema.json`: the runtime serves the operation.
    Protocol,
    /// `spec/mcp/adapter.schema.json`: the adapter does the work in its own process.
    Adapter,
}

/// One tool.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Tool {
    pub tool: String,
    pub schema: SchemaKind,
    pub op: String,
    pub title: String,
    pub description: String,
    /// Parameter members the adapter fills from what it holds.
    #[serde(default)]
    pub adapter_supplies: Vec<String>,
}

/// An operation no tool reaches, with the reason.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct InternalOperation {
    pub op: String,
    pub reason: String,
}

/// One section of the guidance document.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct GuidanceSection {
    pub id: String,
    pub owner: String,
    pub states: String,
}

/// `surface.json`.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Surface {
    pub tool_surface: u64,
    pub tools: Vec<Tool>,
    pub internal_operations: Vec<InternalOperation>,
    pub guidance_sections: Vec<GuidanceSection>,
}

/// The embedded registry. A registry that doesn't parse is a build defect: the adapter then
/// offers no tool, which every surface test catches.
pub fn surface() -> &'static Surface {
    static SURFACE: OnceLock<Surface> = OnceLock::new();
    SURFACE.get_or_init(|| {
        serde_json::from_str(SURFACE_JSON).unwrap_or(Surface {
            tool_surface: 0,
            tools: Vec::new(),
            internal_operations: Vec::new(),
            guidance_sections: Vec::new(),
        })
    })
}

/// A tool's name for an operation: each `.` replaced by `_`.
pub fn tool_name(op: &str) -> String {
    op.replace('.', "_")
}

impl Surface {
    /// The tool with this name.
    pub fn tool(&self, name: &str) -> Option<&Tool> {
        self.tools.iter().find(|tool| tool.tool == name)
    }

    /// The tools a session offers when it may call `operations`: every protocol tool whose
    /// operation is listed, and every adapter tool, in the registry's order. An operation the
    /// registry doesn't know adds nothing.
    pub fn offered<'a>(&'a self, operations: &[String]) -> Vec<&'a Tool> {
        self.tools
            .iter()
            .filter(|tool| match tool.schema {
                SchemaKind::Adapter => true,
                SchemaKind::Protocol => operations.contains(&tool.op),
            })
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_embedded_registry_parses() {
        let surface = surface();
        assert_eq!(surface.tool_surface, TOOL_SURFACE);
        assert!(!surface.tools.is_empty());
        assert!(!surface.guidance_sections.is_empty());
    }

    #[test]
    fn a_tool_name_replaces_every_dot() {
        assert_eq!(tool_name("client.enroll.status"), "client_enroll_status");
        assert_eq!(tool_name("command.list"), "command_list");
    }
}
