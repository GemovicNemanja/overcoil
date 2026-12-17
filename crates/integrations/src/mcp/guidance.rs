//! The guidance document `guidance_get` returns (`spec/mcp/guidance.md`): the orientation, the
//! session's own standing, the contents listing every section `surface.json` registers, in its
//! order, and the sections the call asked for.
//!
//! Each section's prose lives in the area that owns it, as `spec/<owner>/guidance/<id>.md`: a
//! title line, then the text. The `agent_cli_recipes` section carries the `environment` area's
//! recipe registry as its data, unchanged. Producing the document reads nothing at run time:
//! everything is embedded when the adapter is built.

use serde_json::{Map, Value, json};

use super::surface::{TOOL_SURFACE, surface};

/// The guidance document version.
pub const OVERCOIL_GUIDANCE: u64 = 2;

const ORIENTATION: &str = include_str!("../../../../spec/mcp/orientation.md");

/// Each section's prose, by `(owner, id)`.
const SECTIONS: &[(&str, &str, &str)] = &[
    (
        "protocol",
        "states",
        include_str!("../../../../spec/protocol/guidance/states.md"),
    ),
    (
        "policy",
        "approval",
        include_str!("../../../../spec/policy/guidance/approval.md"),
    ),
    (
        "format",
        "command_file",
        include_str!("../../../../spec/format/guidance/command_file.md"),
    ),
    (
        "format",
        "adopting",
        include_str!("../../../../spec/format/guidance/adopting.md"),
    ),
    (
        "environment",
        "runners",
        include_str!("../../../../spec/environment/guidance/runners.md"),
    ),
    (
        "environment",
        "agent_cli_recipes",
        include_str!("../../../../spec/environment/guidance/agent_cli_recipes.md"),
    ),
    (
        "results",
        "results",
        include_str!("../../../../spec/results/guidance/results.md"),
    ),
    (
        "scheduling",
        "scheduling",
        include_str!("../../../../spec/scheduling/guidance/scheduling.md"),
    ),
    (
        "mcp",
        "workflow",
        include_str!("../../../../spec/mcp/guidance/workflow.md"),
    ),
    (
        "format",
        "version_2",
        include_str!("../../../../spec/format/guidance/version_2.md"),
    ),
    (
        "format",
        "flows",
        include_str!("../../../../spec/format/guidance/flows.md"),
    ),
    (
        "policy",
        "flow_approval",
        include_str!("../../../../spec/policy/guidance/flow_approval.md"),
    ),
    (
        "format",
        "flow_patterns",
        include_str!("../../../../spec/format/guidance/flow_patterns.md"),
    ),
    (
        "mcp",
        "flow_workflow",
        include_str!("../../../../spec/mcp/guidance/flow_workflow.md"),
    ),
    (
        "protocol",
        "problems",
        include_str!("../../../../spec/protocol/guidance/problems.md"),
    ),
    (
        "mcp",
        "limits",
        include_str!("../../../../spec/mcp/guidance/limits.md"),
    ),
];

/// Each section's data, by id: the owning area's payload. A section not listed here is prose
/// alone.
const SECTION_DATA: &[(&str, &str)] = &[(
    "agent_cli_recipes",
    include_str!("../../../../spec/environment/recipes.json"),
)];

/// A prose file split into its title line and its text.
fn split_prose(file: &str) -> (&str, &str) {
    let (first, rest) = file.split_once('\n').unwrap_or((file, ""));
    (first.trim_start_matches('#').trim(), rest.trim())
}

/// The orientation: the server's MCP `instructions` and the document's `orientation`.
pub fn orientation() -> &'static str {
    split_prose(ORIENTATION).1
}

/// A pending enrollment's pairing code and expiry, which the person matches in the app.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PendingEnrollment {
    pub pairing_code: String,
    pub expires_at: String,
}

/// What the session stands on when the document is produced.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Standing {
    /// The principal the runtime authenticated, or none before this client is enrolled.
    pub principal: Option<Value>,
    /// The operation list the session result carried.
    pub operations: Vec<String>,
    /// The enrollment waiting for the person, when there is one.
    pub enrollment: Option<PendingEnrollment>,
}

/// Which sections a call asks for: `guidance_get`'s `sections` argument.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Selection {
    /// No argument: the contents alone.
    Contents,
    /// `all`: every section.
    All,
    /// The sections with these ids.
    Named(Vec<String>),
}

impl Selection {
    /// The selection an argument names. The input schema admits only `all` or a list of ids.
    pub fn from_argument(argument: Option<&Value>) -> Self {
        match argument {
            Some(Value::String(all)) if all == "all" => Self::All,
            Some(Value::Array(ids)) => Self::Named(
                ids.iter()
                    .filter_map(Value::as_str)
                    .map(str::to_owned)
                    .collect(),
            ),
            _ => Self::Contents,
        }
    }

    fn includes(&self, id: &str) -> bool {
        match self {
            Self::Contents => false,
            Self::All => true,
            Self::Named(ids) => ids.iter().any(|named| named == id),
        }
    }
}

/// Every registered section's object, in the registry's order.
fn sections() -> Vec<(String, Value)> {
    surface()
        .guidance_sections
        .iter()
        .map(|section| {
            let prose = SECTIONS
                .iter()
                .find(|(owner, id, _)| *owner == section.owner && *id == section.id)
                .map(|(_, _, file)| split_prose(file));
            let (title, text) = prose.unwrap_or((section.id.as_str(), section.states.as_str()));
            let data = SECTION_DATA
                .iter()
                .find(|(id, _)| *id == section.id)
                .and_then(|(_, payload)| serde_json::from_str::<Value>(payload).ok())
                .filter(Value::is_object)
                .unwrap_or(Value::Null);
            (
                section.id.clone(),
                json!({"id": section.id, "title": title, "text": text, "data": data}),
            )
        })
        .collect()
}

/// The ids a selection names that the registry doesn't hold, in the order it names them.
pub fn unknown_sections(selection: &Selection) -> Vec<String> {
    let Selection::Named(ids) = selection else {
        return Vec::new();
    };
    ids.iter()
        .filter(|id| {
            !surface()
                .guidance_sections
                .iter()
                .any(|section| section.id == **id)
        })
        .cloned()
        .collect()
}

/// The guidance document for a session, offering `tools`, carrying the sections `selection`
/// asks for. Ids the registry doesn't hold are left out; the server refuses them first with
/// [`unknown_sections`].
pub fn document(
    standing: &Standing,
    tools: &[String],
    selection: &Selection,
) -> Map<String, Value> {
    let every = sections();
    let contents: Vec<Value> = every
        .iter()
        .map(|(id, section)| {
            let bytes = serde_json::to_string(section).map_or(0, |text| text.len());
            json!({"id": id, "title": section["title"], "bytes": bytes})
        })
        .collect();
    let sections: Vec<Value> = every
        .into_iter()
        .filter(|(id, _)| selection.includes(id))
        .map(|(_, section)| section)
        .collect();
    let enrollment = standing.enrollment.as_ref().map_or(
        Value::Null,
        |pending| json!({"pairing_code": pending.pairing_code, "expires_at": pending.expires_at}),
    );
    let document = json!({
        "overcoil_guidance": OVERCOIL_GUIDANCE,
        "tool_surface": TOOL_SURFACE,
        "orientation": orientation(),
        "session": {
            "principal": standing.principal.clone().unwrap_or(Value::Null),
            "operations": standing.operations,
            "tools": tools,
            "enrollment": enrollment,
        },
        "contents": contents,
        "sections": sections,
    });
    match document {
        Value::Object(map) => map,
        _ => Map::new(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_prose_file_is_a_title_line_and_its_text() {
        assert_eq!(split_prose("# Title\n\nText.\n"), ("Title", "Text."));
        assert!(!orientation().is_empty());
        assert!(!orientation().starts_with('#'));
    }

    #[test]
    fn every_registered_section_has_prose_in_its_owning_area() {
        for section in &surface().guidance_sections {
            let found = SECTIONS
                .iter()
                .find(|(owner, id, _)| *owner == section.owner && *id == section.id);
            let (_, _, file) = found.unwrap_or_else(|| panic!("no prose for {}", section.id));
            let (title, text) = split_prose(file);
            assert!(
                file.starts_with("# "),
                "{} opens with its title",
                section.id
            );
            assert!(!title.is_empty() && title.chars().count() <= 80, "{title}");
            assert!(!text.is_empty(), "{} has text", section.id);
        }
        assert_eq!(SECTIONS.len(), surface().guidance_sections.len());
    }

    /// The bounds `spec/mcp/guidance.md` sets on the document, serialized: the contents alone,
    /// with any one section, and with every section.
    const MAX_CONTENTS_BYTES: usize = 16_384;
    const MAX_ONE_SECTION_BYTES: usize = 32_768;
    const MAX_DOCUMENT_BYTES: usize = 90_112;

    /// Every operation `spec/protocol/operations.md` defines, from its headings.
    fn every_operation() -> Vec<String> {
        let text =
            std::fs::read_to_string(overcoil_fixtures::spec_dir().join("protocol/operations.md"))
                .unwrap();
        let operations: Vec<String> = text
            .lines()
            .filter_map(|line| line.strip_prefix("### "))
            .flat_map(|heading| heading.split('`').skip(1).step_by(2))
            .filter(|name| name.contains('.'))
            .map(str::to_owned)
            .collect();
        assert!(operations.len() > 40, "{} operations", operations.len());
        operations
    }

    #[test]
    fn a_selection_returns_its_sections_in_the_registry_order() {
        let standing = Standing::default();
        let registered: Vec<&str> = surface()
            .guidance_sections
            .iter()
            .map(|section| section.id.as_str())
            .collect();
        let ids = |selection: &Selection| -> Vec<String> {
            document(&standing, &[], selection)["sections"]
                .as_array()
                .unwrap()
                .iter()
                .map(|section| section["id"].as_str().unwrap().to_owned())
                .collect()
        };
        assert!(ids(&Selection::Contents).is_empty());
        assert_eq!(ids(&Selection::All), registered);
        let asked = Selection::Named(vec!["limits".to_owned(), "states".to_owned()]);
        assert_eq!(ids(&asked), ["states", "limits"]);
        assert!(unknown_sections(&asked).is_empty());
        let unknown = Selection::Named(vec!["states".to_owned(), "nonsense".to_owned()]);
        assert_eq!(unknown_sections(&unknown), ["nonsense"]);
        assert!(unknown_sections(&Selection::All).is_empty());
        // The contents name every section, however few a call returns, with the size the
        // section has where it is carried.
        let whole = document(&standing, &[], &Selection::All);
        for selection in [Selection::Contents, Selection::All, asked] {
            let contents = document(&standing, &[], &selection)["contents"].clone();
            let listed: Vec<&str> = contents
                .as_array()
                .unwrap()
                .iter()
                .map(|entry| entry["id"].as_str().unwrap())
                .collect();
            assert_eq!(listed, registered);
            for (entry, section) in contents
                .as_array()
                .unwrap()
                .iter()
                .zip(whole["sections"].as_array().unwrap())
            {
                assert_eq!(entry["title"], section["title"]);
                assert_eq!(
                    entry["bytes"],
                    serde_json::to_string(section).unwrap().len()
                );
            }
        }
    }

    #[test]
    fn the_document_stays_within_its_bounds() {
        let tools: Vec<String> = surface().tools.iter().map(|t| t.tool.clone()).collect();
        // The largest session the bound covers: an enrolled client holding every operation and
        // every capability, with the longest names and 16 writable roots.
        let roots: Vec<String> = (0..16).map(|n| format!("root_{n:0>26}")).collect();
        let standing = Standing {
            principal: Some(json!({
                "principal_id": format!("prn_{}", "0".repeat(26)),
                "name": format!("m{}", "c".repeat(31)),
                "kind": "mcp",
                "display_name": "d".repeat(80),
                "capabilities": [
                    "catalogue.read", "proposals.write", "runs.request", "runs.observe_own",
                    "runs.observe_scheduled", "runs.observe_all", "runs.cancel_own",
                    "runs.cancel_all", "schedules.propose", "repair.build", "repair.read_shared",
                    "repair.read_all", "app.open", "diagnostics.read", "diagnostics.probe",
                    "exports.write", "keys.record",
                ],
                "writable_roots": roots,
            })),
            operations: every_operation(),
            enrollment: None,
        };
        let size = |selection: &Selection| {
            serde_json::to_string(&document(&standing, &tools, selection))
                .unwrap()
                .len()
        };
        let contents = size(&Selection::Contents);
        println!("guidance contents: {contents} bytes");
        assert!(contents <= MAX_CONTENTS_BYTES, "{contents} bytes");
        for section in &surface().guidance_sections {
            let one = size(&Selection::Named(vec![section.id.clone()]));
            println!("guidance with {}: {one} bytes", section.id);
            assert!(one <= MAX_ONE_SECTION_BYTES, "{}: {one} bytes", section.id);
        }
        let whole = size(&Selection::All);
        println!("guidance document: {whole} bytes");
        assert!(whole <= MAX_DOCUMENT_BYTES, "{whole} bytes");
    }
}
