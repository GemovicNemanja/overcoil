//! Cross-check the decision examples against the published contracts before dispatch consumes them.

use overcoil_fixtures::{Manifest, spec_json};
use serde_json::json;
use std::collections::BTreeSet;

#[test]
fn eligibility_cases_cover_the_command_report_and_never_invent_authority() {
    let schema = spec_json("protocol/operations.schema.json").unwrap();
    let report = &schema["$defs"]["command_core"]["properties"]["eligibility"]["properties"];
    let invocation = spec_json("policy/invocation.schema.json").unwrap();
    let dispatched =
        &invocation["$defs"]["basis"]["properties"]["eligibility"]["items"]["properties"];
    let examples = Manifest::load("policy", "eligibility").unwrap();
    let mut names = BTreeSet::new();
    let mut starts = BTreeSet::new();
    for case in &examples.cases {
        let name = &case.name;
        assert!(names.insert(name), "{name}");
        let input = &case.input().unwrap()["json"];
        let expected = case.expected().unwrap();
        let basis = expected["basis"].as_str().unwrap();
        let script = expected["script_review"].as_str().unwrap();
        let spawn = expected.get("spawn").map(|value| value.as_str().unwrap());
        let risk = input["risk"].as_str().unwrap_or("low");
        let detected = input["external"]
            .as_str()
            .is_some_and(|external| external.starts_with("high"));
        // `destructive` and `confirm` are the earlier words: the first reads as high, the second
        // as low (`spec/format/parsing.md`, the risk).
        let high = matches!(risk, "high" | "destructive") || detected;
        let dispatchable = dispatched["basis"]["enum"]
            .as_array()
            .unwrap()
            .contains(&expected["basis"]);
        assert_eq!(spawn.is_some(), dispatchable, "{name}");
        if let Some(spawn) = spawn {
            starts.insert(spawn);
            assert_ne!(input["paused"], true, "{name}");
            assert!(input.get("queued").is_none(), "{name}");
            if input["schedule"] == true {
                assert_eq!(expected["backfill"], false, "{name}");
                assert_ne!(input["run"], "touch_id", "{name}");
            }
            if basis == "admitted" {
                assert_eq!(input["admission"], "current", "{name}");
                assert_eq!(spawn, "overcoil", "{name}");
            } else {
                assert!(!high, "{name}");
                // Only what the file fixes gives a run Overcoil's Full Disk Access, and an input
                // never does.
                let fixed = input["protected"] == "file" || input["program"] == "overcoil_bundle";
                assert_eq!(spawn == "overcoil", fixed, "{name}");
                assert_ne!(input["protected"], "input", "{name}");
                if input["strict"] == "access" {
                    for access in ["secret", "profile", "protected"] {
                        assert!(input.get(access).is_none(), "{name}: {access}");
                    }
                }
            }
        }
        // A low-risk version asks only where the person chose something stricter.
        if basis == "review" && !high {
            let stricter = input.get("strict").is_some()
                || input.get("upgrade").is_some()
                || input["child"] == "stricter_client";
            assert!(stricter, "{name}");
        }
        // A hold exists only while the folder's reviewer can end it without the person.
        if basis == "held" {
            assert!(matches!(script, "pending" | "unavailable"), "{name}");
            assert!(input.get("grant").is_none(), "{name}");
        }
        if matches!(script, "off" | "withdrawn" | "unresolved") {
            assert_ne!(basis, "held", "{name}");
        }
        if input.get("grant").is_some() {
            assert_eq!(expected["send"], 0, "{name}");
        }
        if let Some(retry) = expected.get("retry") {
            assert_eq!(expected["accepted"], 0, "{name}");
            assert_eq!(basis == "held", retry != "never", "{name}");
        }
        if let Some(step) = expected.get("step") {
            assert!(input.get("child").is_some(), "{name}");
            assert!(
                report["basis"]["enum"].as_array().unwrap().contains(step),
                "{name}"
            );
        }
    }
    let responsibilities: BTreeSet<_> = dispatched["responsibility"]["enum"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|value| value.as_str())
        .collect();
    assert_eq!(starts, responsibilities);
    for key in ["basis", "script_review"] {
        let observed: BTreeSet<_> = examples
            .cases
            .iter()
            .map(|case| case.expected().unwrap()[key].as_str().unwrap())
            .collect();
        let listed: BTreeSet<_> = report[key]["enum"]
            .as_array()
            .unwrap()
            .iter()
            .map(|value| value.as_str().unwrap())
            .collect();
        assert_eq!(observed, listed, "{key}");
    }
}

#[test]
fn only_the_two_scoped_grants_can_be_decided_and_the_reviewer_cannot_grant() {
    let schema = spec_json("policy/record.schema.json").unwrap();
    let defs = &schema["$defs"];
    let registry = spec_json("policy/records.json").unwrap();
    let records = registry["kinds"].as_array().unwrap();
    let decisions = defs["eligibility_decision"]["oneOf"].as_array().unwrap();
    assert_eq!(decisions.len(), 2);
    for kind in ["signer_trust", "folder_reviewer"] {
        let entry = records.iter().find(|entry| entry["kind"] == kind).unwrap();
        assert_eq!(entry["presence"], "conditional");
        assert_eq!(entry["condition"], "granting_eligibility");
        assert!(decisions.contains(&json!({"$ref": format!("#/$defs/{kind}")})));
        for key in ["active", "previous"] {
            assert!(
                defs[kind]["required"]
                    .as_array()
                    .unwrap()
                    .contains(&json!(key))
            );
        }
    }
    assert_eq!(
        defs["signer_trust"]["properties"]["scope"]["const"],
        "all_registered_folders"
    );
    assert_eq!(
        defs["reviewer_binding"]["properties"]["send_source"]["const"],
        true
    );
    for kind in [
        "folder_reviewer",
        "reviewer_binding",
        "script_review",
        "review_answer",
    ] {
        let definition = &defs[kind];
        assert_eq!(definition["additionalProperties"], false);
        let fields = definition["properties"].as_object().unwrap();
        let required = definition["required"].as_array().unwrap();
        assert_eq!(fields.len(), required.len());
        for key in fields.keys() {
            assert!(required.contains(&json!(key)), "{kind}.{key}");
        }
    }
    assert_eq!(
        defs["review_answer"]["required"],
        json!(["request", "risk"])
    );
    for key in [
        "grant",
        "registration",
        "command_id",
        "request",
        "content_revision",
        "dependency_revision",
        "risk",
    ] {
        assert!(
            defs["script_review"]["properties"].get(key).is_some(),
            "{key}"
        );
    }
}

/// The rule itself: each thing a low-risk command may use, alone and all at once, is covered by an
/// example that runs without asking, and asks once the person turns the one setting on.
#[test]
fn low_risk_work_never_asks_for_what_it_uses() {
    let examples = Manifest::load("policy", "eligibility").unwrap();
    let basis_of = |name: &str| {
        let case = examples
            .cases
            .iter()
            .find(|case| case.name == name)
            .unwrap_or_else(|| panic!("{name}"));
        case.expected().unwrap()["basis"]
            .as_str()
            .unwrap()
            .to_owned()
    };
    for name in [
        "new-schedule",
        "two-buttons",
        "low-secret",
        "low-profile",
        "protected",
        "low-everything",
        "child-offer",
        "child-detach",
        "child-pinned",
        "child-high",
        "access-plain",
        "old-confirm",
        "generated-upgrade",
    ] {
        assert_eq!(basis_of(name), "ordinary", "{name}");
    }
    for name in [
        "high",
        "high-trusted",
        "false-low",
        "old-destructive",
        "access-secret",
        "access-profile",
        "access-protected",
        "secret-strict",
        "always-strict",
    ] {
        assert_eq!(basis_of(name), "review", "{name}");
    }
}

#[test]
fn eligibility_settings_preserve_stricter_scopes_and_loosen_only_the_three_defaults() {
    let delta = spec_json("storage/eligibility-settings.json").unwrap();
    let earlier = spec_json("storage/settings.json").unwrap();
    let keys = delta["keys"].as_array().unwrap();
    assert_eq!(keys.len(), 5);
    assert_eq!(delta["settings_catalogue"], 2);
    let scoped = json!(["global", "folder", "client"]);
    for (name, scopes) in [
        ("access", scoped.clone()),
        ("secret", scoped.clone()),
        ("schedule", json!(["global"])),
        ("button", scoped.clone()),
        ("always", scoped),
    ] {
        let named = format!("approval.needed_when.{name}");
        let key = keys.iter().find(|entry| entry["key"] == named).unwrap();
        assert_eq!(key["scopes"], scopes);
        assert_eq!(key["default"], false);
        assert_eq!(key["class"], "safety");
        assert_eq!(key["combine"], "strictest");
        assert_eq!(key["strict"], "true");
        assert_eq!(key["tighten_needs_presence"], false);
        assert_eq!(key["type"]["type"], "boolean");
        let before = earlier["keys"]
            .as_array()
            .unwrap()
            .iter()
            .find(|entry| entry["key"] == named);
        // The schedule rule was fixed before, and the one choice is new, so neither had a key.
        let was = before.map(|entry| entry["default"].clone());
        let expected = match name {
            "schedule" | "access" => None,
            "always" => Some(json!(false)),
            _ => Some(json!(true)),
        };
        assert_eq!(was, expected, "{name}");
    }
    let names = |list: &serde_json::Value| -> BTreeSet<String> {
        list.as_array()
            .unwrap()
            .iter()
            .map(|entry| entry["name"].as_str().unwrap().to_owned())
            .collect()
    };
    let mut fixed = names(&earlier["fixed"]);
    for removed in delta["fixed_removed"].as_array().unwrap() {
        assert!(fixed.remove(removed.as_str().unwrap()), "{removed}");
    }
    for added in names(&delta["fixed"]) {
        assert!(fixed.insert(added.clone()), "{added}");
    }
    assert!(fixed.contains("approval.needed_when.high_risk"));
    // A retired key was offered before and is replaced by nothing of its name.
    for retired in delta["retired"].as_array().unwrap() {
        let offered = |keys: &serde_json::Value| {
            keys.as_array()
                .unwrap()
                .iter()
                .any(|entry| entry["key"] == retired["key"])
        };
        assert!(offered(&earlier["keys"]), "{retired}");
        assert!(!offered(&delta["keys"]), "{retired}");
    }
}
