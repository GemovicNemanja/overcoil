//! A command file diagnostic: `spec/format/diagnostic.schema.json`, and for a version 2 file
//! `spec/format/diagnostic-2.schema.json`.

use serde::{Deserialize, Serialize};

use crate::string_enum;

string_enum! {
    /// Every diagnostic code the format contract defines, each stated beside its rule in
    /// `spec/format/`: version 1's codes, then the codes version 2 adds. The composition codes
    /// from `child_unresolved` on belong to the checks that read other files, which this crate
    /// doesn't run (`spec/format/composition.md`).
    pub enum DiagnosticCode {
        FileTooLarge = "file_too_large",
        EncodingInvalid = "encoding_invalid",
        FrontmatterInvalid = "frontmatter_invalid",
        FormatVersionUnsupported = "format_version_unsupported",
        YamlSyntax = "yaml_syntax",
        YamlUnsupported = "yaml_unsupported",
        YamlDuplicateKey = "yaml_duplicate_key",
        YamlAmbiguousScalar = "yaml_ambiguous_scalar",
        YamlNumberOutOfRange = "yaml_number_out_of_range",
        FieldMissing = "field_missing",
        FieldUnknown = "field_unknown",
        FieldIgnored = "field_ignored",
        FieldType = "field_type",
        ValueRange = "value_range",
        ValueLength = "value_length",
        ItemCount = "item_count",
        ListDuplicate = "list_duplicate",
        ValueNotAllowed = "value_not_allowed",
        ValueFormat = "value_format",
        ParamConflict = "param_conflict",
        ParamDefaultInvalid = "param_default_invalid",
        PatternInvalid = "pattern_invalid",
        LimitExceeded = "limit_exceeded",
        RunBlockMissing = "run_block_missing",
        RunSectionDuplicate = "run_section_duplicate",
        RunSectionContent = "run_section_content",
        RunFenceInvalid = "run_fence_invalid",
        RunRunnerUnsupported = "run_runner_unsupported",
        RunHeadingIgnored = "run_heading_ignored",
        ArgvJsonInvalid = "argv_json_invalid",
        ArgvShapeInvalid = "argv_shape_invalid",
        ArgvProgramInvalid = "argv_program_invalid",
        ArgvParamUndeclared = "argv_param_undeclared",
        MemberConflict = "member_conflict",
        SchemaConflict = "schema_conflict",
        FlowReferenceUnknown = "flow_reference_unknown",
        FlowReferenceUnordered = "flow_reference_unordered",
        FlowReferenceUnavailable = "flow_reference_unavailable",
        ChildUnresolved = "child_unresolved",
        ChildConflict = "child_conflict",
        ChildNameMismatch = "child_name_mismatch",
        FlowCycle = "flow_cycle",
        FlowDepthExceeded = "flow_depth_exceeded",
        BindingUnknown = "binding_unknown",
        BindingMissing = "binding_missing",
        BindingTypeMismatch = "binding_type_mismatch",
        AssertionTypeMismatch = "assertion_type_mismatch",
        PersonStepRequired = "person_step_required",
        FanOutTooLarge = "fan_out_too_large",
    }
}

string_enum! {
    /// An error makes a document invalid; a warning never does, and a note asks for no change.
    pub enum Severity {
        Error = "error",
        Warning = "warning",
        Note = "note",
    }
}

/// Half-open byte offsets into the original file bytes.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ByteSpan {
    pub start: u64,
    pub end: u64,
}

/// One finding about a command file's bytes.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Diagnostic {
    pub code: DiagnosticCode,
    pub severity: Severity,
    pub span: ByteSpan,
    /// A JSON Pointer into the frontmatter for a schema or parameter rule, or `/run` and a
    /// pointer into a flow block's value for a rule about the block; null otherwise.
    pub field: Option<String>,
    /// Text for a person. Conformance fixtures leave it out, because tests never compare it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub message: Option<String>,
}
