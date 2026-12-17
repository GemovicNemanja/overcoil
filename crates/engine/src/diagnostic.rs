//! A results diagnostic: `spec/results/diagnostic.schema.json`, with the codes
//! `spec/results/diagnostic-2.schema.json` adds in the same shape.

use serde::{Deserialize, Serialize};

use overcoil_format::{Severity, string_enum};

string_enum! {
    /// Every code the results contract defines, in both diagnostic schemas, each stated beside
    /// its rule in `spec/results/`.
    pub enum ResultsDiagnosticCode {
        ResultMissing = "result_missing",
        ResultTooLarge = "result_too_large",
        ResultEncodingInvalid = "result_encoding_invalid",
        ResultJsonInvalid = "result_json_invalid",
        ResultVersionMissing = "result_version_missing",
        ResultVersionUnsupported = "result_version_unsupported",
        ResultFieldMissing = "result_field_missing",
        ResultFieldUnknown = "result_field_unknown",
        ResultFieldType = "result_field_type",
        ResultValueNotAllowed = "result_value_not_allowed",
        ResultValueLength = "result_value_length",
        ResultItemCount = "result_item_count",
        ResultNumberUnsupported = "result_number_unsupported",
        ResultDepthExceeded = "result_depth_exceeded",
        DeliverablePathInvalid = "deliverable_path_invalid",
        DeliverableOutsideRun = "deliverable_outside_run",
        DeliverableUnresolved = "deliverable_unresolved",
        DeliverableProtected = "deliverable_protected",
        LinkUrlInvalid = "link_url_invalid",
        ArtifactBudgetExhausted = "artifact_budget_exhausted",
        ArtifactEntrySkipped = "artifact_entry_skipped",
        ArtifactCountExceeded = "artifact_count_exceeded",
        ExampleTooLarge = "example_too_large",
        ExampleEncodingInvalid = "example_encoding_invalid",
        ExampleJsonInvalid = "example_json_invalid",
        ExampleVersionMissing = "example_version_missing",
        ExampleVersionUnsupported = "example_version_unsupported",
        ExampleFieldMissing = "example_field_missing",
        ExampleFieldUnknown = "example_field_unknown",
        ExampleFieldType = "example_field_type",
        ExampleValueNotAllowed = "example_value_not_allowed",
        ExampleValueLength = "example_value_length",
        ExampleValueFormat = "example_value_format",
        ExampleValueRange = "example_value_range",
        ExampleItemCount = "example_item_count",
        ExampleNumberUnsupported = "example_number_unsupported",
        ExampleAssertionConflict = "example_assertion_conflict",
        ExamplePatternInvalid = "example_pattern_invalid",
        ExampleParamUnknown = "example_param_unknown",
        ExampleParamMissing = "example_param_missing",
        ExampleParamInvalid = "example_param_invalid",
        ExampleParamSensitive = "example_param_sensitive",
        ExamplePathOutsideCase = "example_path_outside_case",
        ExampleFileMissing = "example_file_missing",
        ExampleVerifierUnusable = "example_verifier_unusable",
        VerifyInputTooLarge = "verify_input_too_large",
        OutputsMissing = "outputs_missing",
        OutputsRedacted = "outputs_redacted",
        OutputsInvalid = "outputs_invalid",
        OutputsUndeclared = "outputs_undeclared",
        ReadyInvalid = "ready_invalid",
        ReadyRedacted = "ready_redacted",
        VerificationHasEffects = "verification_has_effects",
        ExampleKindMismatch = "example_kind_mismatch",
        ExampleStubUnknown = "example_stub_unknown",
        ExampleStubMissing = "example_stub_missing",
        ExampleStubInvalid = "example_stub_invalid",
    }
}

/// A fault found in a result file, an artifact directory or a saved example case.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ResultsDiagnostic {
    pub code: ResultsDiagnosticCode,
    pub severity: Severity,
    /// A JSON Pointer into the document the code names, or null when the fault is the document.
    pub field: Option<String>,
    /// Text for a person. Conformance fixtures leave it out, because tests never compare it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub message: Option<String>,
}

impl ResultsDiagnosticCode {
    /// A sentence for a person that names the rule and never echoes a value from the document.
    pub const fn message(self) -> &'static str {
        match self {
            Self::ResultMissing => {
                "The run wrote no result file at the path OC_RESULT names, and it had to: its command has saved examples or declares outputs, or the run is a verification\u{2019}s."
            }
            Self::ResultTooLarge => "The result file is larger than 1 MiB.",
            Self::ResultEncodingInvalid => {
                "The result file is not UTF-8 text without a byte-order mark."
            }
            Self::ResultJsonInvalid => {
                "The result file is not one JSON object with unique member names."
            }
            Self::ResultVersionMissing => "The result file has no overcoil_result member.",
            Self::ResultVersionUnsupported => {
                "The result file declares a version this runtime does not read."
            }
            Self::ResultFieldMissing => "A required member of the result file is missing.",
            Self::ResultFieldUnknown => {
                "The result file has a member its version does not define; it was dropped."
            }
            Self::ResultFieldType => "A member of the result file has the wrong type.",
            Self::ResultValueNotAllowed => {
                "A member of the result file has a value outside the ones allowed."
            }
            Self::ResultValueLength => "A string in the result file is outside its length bounds.",
            Self::ResultItemCount => "A list in the result file holds more items than allowed.",
            Self::ResultNumberUnsupported => {
                "A number in the result file is not an integer within 2^53 - 1."
            }
            Self::ResultDepthExceeded => "The result file nests deeper than 64 levels.",
            Self::DeliverablePathInvalid => {
                "A deliverable path is empty, holds U+0000 or ends in a slash."
            }
            Self::DeliverableOutsideRun => {
                "A deliverable path leads outside the run\u{2019}s artifact directory and every registered output folder."
            }
            Self::DeliverableUnresolved => {
                "No file is at a path the routine named as a deliverable."
            }
            Self::DeliverableProtected => {
                "A deliverable is in a protected location Overcoil reads only with Full Disk Access, so it was not looked at."
            }
            Self::LinkUrlInvalid => {
                "A link\u{2019}s URL is not an https address in the form Overcoil accepts, so the link was removed."
            }
            Self::ArtifactBudgetExhausted => {
                "The artifact budget is spent, so later artifacts were not kept."
            }
            Self::ArtifactEntrySkipped => "Entries that are not regular files were not kept.",
            Self::ArtifactCountExceeded => {
                "Entries past the artifact walk\u{2019}s bounds were not kept."
            }
            Self::VerifyInputTooLarge => {
                "The verifier\u{2019}s inputs are larger than the copy bound."
            }
            Self::ExampleTooLarge => "The example.json is larger than 1 MiB.",
            Self::ExampleEncodingInvalid => {
                "The example.json is not UTF-8 text without a byte-order mark."
            }
            Self::ExampleJsonInvalid => {
                "The example.json is not one JSON object with unique member names."
            }
            Self::ExampleVersionMissing => "The example.json has no overcoil_example member.",
            Self::ExampleVersionUnsupported => {
                "The example.json declares a version this runtime does not read."
            }
            Self::ExampleFieldMissing => "A required member of the case is missing.",
            Self::ExampleFieldUnknown => "The case has a member its version does not define.",
            Self::ExampleFieldType => "A member of the case has the wrong type.",
            Self::ExampleValueNotAllowed => {
                "A member of the case has a value outside the ones allowed."
            }
            Self::ExampleValueLength => "A string in the case is outside its length bounds.",
            Self::ExampleValueFormat => {
                "A string in the case does not have the form its member takes."
            }
            Self::ExampleValueRange => "A number in the case is outside its bounds.",
            Self::ExampleItemCount => "A list or object in the case holds more items than allowed.",
            Self::ExampleNumberUnsupported => {
                "A number in the case is not an integer within 2^53 - 1."
            }
            Self::ExampleAssertionConflict => {
                "The case states nothing: it needs an assertion or a verifier, and a count needs a bound."
            }
            Self::ExamplePatternInvalid => "A matches pattern does not follow the pattern syntax.",
            Self::ExampleParamUnknown => {
                "The case supplies a value for a parameter the command does not declare."
            }
            Self::ExampleParamMissing => "A parameter with no default has no value in the case.",
            Self::ExampleParamInvalid => {
                "A value in the case is one its parameter\u{2019}s declaration rejects."
            }
            Self::ExampleParamSensitive => {
                "The case supplies a sensitive parameter, which a person enters at each run."
            }
            Self::ExamplePathOutsideCase => {
                "A path value in the case is absolute or leaves the case folder."
            }
            Self::ExampleFileMissing => {
                "A path value in the case names a file or directory the case folder does not hold."
            }
            Self::ExampleVerifierUnusable => {
                "The command the case names as its verifier cannot be one."
            }
            Self::OutputsMissing => {
                "The command declares outputs, and the result file, which doesn\u{2019}t state the task failed, holds none: outputs are written as the outputs member of a version 3 result file."
            }
            Self::OutputsRedacted => {
                "The outputs held a known secret or sensitive value, so they were refused rather than passed on masked."
            }
            Self::OutputsInvalid => {
                "The outputs are not valid against the command\u{2019}s declaration."
            }
            Self::OutputsUndeclared => {
                "The result file holds outputs its command does not declare; they were dropped."
            }
            Self::ReadyInvalid => {
                "The readiness file did not hold a JSON object valid against the service\u{2019}s ready declaration."
            }
            Self::ReadyRedacted => {
                "The readiness value held a known secret or sensitive value, so it was refused rather than passed on masked."
            }
            Self::VerificationHasEffects => {
                "A verification binds dry_run to true: a command with external effects must declare a boolean dry_run, and a case may give it only true."
            }
            Self::ExampleKindMismatch => "The case does not suit its command\u{2019}s kind.",
            Self::ExampleStubUnknown => {
                "A stub names something that is not a step or service the flow can run."
            }
            Self::ExampleStubMissing => "A step or service the flow can run has no stub.",
            Self::ExampleStubInvalid => {
                "A stub says something the step\u{2019}s child does not declare."
            }
        }
    }
}
