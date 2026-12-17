//! The engine crate's types against the fixtures and schemas under `spec/environment/` and
//! `spec/results/`.

use overcoil_engine::diagnostic::{ResultsDiagnostic, ResultsDiagnosticCode};
use overcoil_engine::example::{
    AssertionCheck, EXAMPLE_VERSION, EXAMPLE_VERSION_2, Example, MAX_PARAM_TEXT_2, MAX_STUB_ITEMS,
    MAX_STUBS, Stub, StubRunState,
};
use overcoil_engine::profile::{PROFILE_VERSION, Profile};
use overcoil_engine::result::{
    LINKS_VERSION, MAX_LINK_LABEL, MAX_LINK_URL, MAX_LINKS, OUTPUTS_VERSION, RESULT_VERSIONS,
    ResultFile, ResultStatus,
};
use overcoil_fixtures::{
    Manifest, check_cases, enum_matches, member_names, normalizes_to, pointer, round_trip,
    spec_json, variant_strings,
};
use serde_json::Value;

fn parse_input(manifest: &Manifest, case: &overcoil_fixtures::Case) -> Result<Value, String> {
    let input = case.input().ok_or("no input")?;
    let bytes = manifest
        .input_bytes(input)
        .map_err(|error| error.to_string())?;
    serde_json::from_slice(&bytes).map_err(|error| format!("input isn't JSON: {error}"))
}

#[test]
fn accepted_profiles_round_trip() {
    let manifest = Manifest::load("environment", "profiles").unwrap();
    let mut accepted = 0;
    check_cases(&manifest, |case| {
        if case.member("accepted") != Some(&Value::Bool(true)) {
            return Ok(());
        }
        accepted += 1;
        let input = case
            .input()
            .and_then(|i| i.get("json"))
            .ok_or("no json input")?;
        let profile = round_trip::<Profile>(input)?;
        if profile.overcoil_profile == PROFILE_VERSION {
            Ok(())
        } else {
            Err(format!("version {} isn't 1", profile.overcoil_profile))
        }
    })
    .unwrap();
    assert!(accepted > 0, "profiles.json has accepted cases");
}

#[test]
fn shipped_presets_and_composed_profiles_round_trip() {
    let presets = spec_json("environment/presets.json").unwrap();
    for preset in presets["presets"].as_array().unwrap() {
        round_trip::<Profile>(&preset["profile"])
            .unwrap_or_else(|error| panic!("preset {}: {error}", preset["name"]));
    }
    let manifest = Manifest::load("environment", "composition").unwrap();
    check_cases(&manifest, |case| {
        let profiles = case
            .input()
            .and_then(|i| i.pointer("/json/profiles"))
            .and_then(Value::as_array)
            .ok_or("no profiles")?;
        for granted in profiles {
            round_trip::<Profile>(&granted["profile"])?;
        }
        Ok(())
    })
    .unwrap();
}

#[test]
fn profile_schema_pins_the_version_and_members() {
    let schema = spec_json("environment/profile.schema.json").unwrap();
    assert_eq!(
        pointer(&schema, "/properties/overcoil_profile/const").unwrap(),
        &Value::from(PROFILE_VERSION)
    );
    let profile = Profile {
        overcoil_profile: PROFILE_VERSION,
        path_prepend: vec![],
        pass: vec![],
        set: Default::default(),
    };
    enum_matches(
        &member_names(&profile).unwrap(),
        pointer(&schema, "/required").unwrap(),
    )
    .unwrap();
}

/// Whether a normalized result holds exactly the members its version defines: `links` from
/// version 2 and `outputs` from version 3.
fn members_follow_the_version(result: &ResultFile) -> Result<(), String> {
    if !RESULT_VERSIONS.contains(&result.overcoil_result) {
        return Err(format!("version {} isn't read", result.overcoil_result));
    }
    if result.links.is_some() != (result.overcoil_result >= LINKS_VERSION) {
        return Err("links are present exactly from version 2".to_owned());
    }
    if result.outputs.is_some() != (result.overcoil_result >= OUTPUTS_VERSION) {
        return Err("outputs are present exactly from version 3".to_owned());
    }
    Ok(())
}

/// Every valid case's expected result is the normalized result of the file's version, which
/// `ResultFile` holds exactly: version 1 with no `links` member, version 2 with them. A version 1
/// file without `links` also normalizes through the type's own defaults; one with them, and every
/// version 2 file, needs the reader's version rules and Links stage, which `tests/it/results.rs`
/// runs.
#[test]
fn valid_result_files_normalize_to_the_expected_result() {
    let manifest = Manifest::load("results", "result-valid").unwrap();
    check_cases(&manifest, |case| {
        let input = parse_input(&manifest, case)?;
        let expected = case.expected().ok_or("no expected member")?;
        let result = round_trip::<ResultFile>(&expected["result"])?;
        members_follow_the_version(&result)?;
        if result.overcoil_result != LINKS_VERSION && input.get("links").is_none() {
            normalizes_to::<ResultFile>(&input, &expected["result"])?;
        }
        round_trip::<Vec<ResultsDiagnostic>>(&expected["diagnostics"]).map(drop)
    })
    .unwrap();
}

/// Every normalized result of `outputs.json`, in versions 2 and 3, round-trips through
/// `ResultFile` with exactly its version's members, null outputs included.
#[test]
fn results_with_outputs_round_trip() {
    let manifest = Manifest::load("results", "outputs").unwrap();
    check_cases(&manifest, |case| {
        let expected = case.expected().ok_or("no expected member")?;
        if !expected["result"].is_null() {
            members_follow_the_version(&round_trip::<ResultFile>(&expected["result"])?)?;
        }
        round_trip::<Vec<ResultsDiagnostic>>(&expected["diagnostics"]).map(drop)
    })
    .unwrap();
}

#[test]
fn normalized_results_in_assertion_documents_round_trip() {
    let manifest = Manifest::load("results", "assertions").unwrap();
    let documents = manifest.document["documents"].as_object().unwrap();
    // A null result is one a reader couldn't use, so it has no shape to round-trip.
    let mut seen = 0;
    for (name, set) in documents {
        if set["result"].is_null() {
            continue;
        }
        seen += 1;
        round_trip::<ResultFile>(&set["result"]).unwrap_or_else(|error| panic!("{name}: {error}"));
    }
    assert!(seen > 0, "assertions.json has readable results");
}

#[test]
fn valid_example_cases_normalize_to_the_expected_case() {
    let manifest = Manifest::load("results", "example-valid").unwrap();
    check_cases(&manifest, |case| {
        let input = parse_input(&manifest, case)?;
        let expected = case.expected().ok_or("no expected member")?;
        let example = normalizes_to::<Example>(&input, &expected["case"])?;
        if example.overcoil_example == EXAMPLE_VERSION {
            Ok(())
        } else {
            Err(format!("version {} isn't 1", example.overcoil_example))
        }
    })
    .unwrap();
}

#[test]
fn every_expected_results_diagnostic_round_trips() {
    for group in [
        "result-invalid",
        "example-invalid",
        "presence",
        "artifacts",
        "outputs",
        "readiness",
    ] {
        let manifest = Manifest::load("results", group).unwrap();
        check_cases(&manifest, |case| {
            let diagnostics = case
                .expected()
                .and_then(|e| e.get("diagnostics"))
                .ok_or("no expected diagnostics")?;
            let typed = round_trip::<Vec<ResultsDiagnostic>>(diagnostics)?;
            if group.ends_with("invalid") && typed.is_empty() {
                return Err("an invalid document has at least one diagnostic".to_owned());
            }
            Ok(())
        })
        .unwrap_or_else(|failures| panic!("{group}: {failures}"));
    }
}

#[test]
fn results_enums_match_the_schemas() {
    // The codes of both diagnostic schemas, the second adding to the first.
    let mut codes = pointer(
        &spec_json("results/diagnostic.schema.json").unwrap(),
        "/properties/code/enum",
    )
    .unwrap()
    .as_array()
    .unwrap()
    .clone();
    codes.extend(
        pointer(
            &spec_json("results/diagnostic-2.schema.json").unwrap(),
            "/oneOf/1/properties/code/enum",
        )
        .unwrap()
        .as_array()
        .unwrap()
        .iter()
        .cloned(),
    );
    enum_matches(
        &variant_strings(ResultsDiagnosticCode::ALL).unwrap(),
        &Value::Array(codes),
    )
    .unwrap();
    let result = spec_json("results/result.schema.json").unwrap();
    enum_matches(
        &variant_strings(ResultStatus::ALL).unwrap(),
        pointer(&result, "/$defs/status/enum").unwrap(),
    )
    .unwrap();
    // Each version's schema names its own number, and the reader reads exactly those.
    let versions: Vec<Value> = ["result", "result-2", "result-3"]
        .into_iter()
        .map(|name| {
            pointer(
                &spec_json(&format!("results/{name}.schema.json")).unwrap(),
                "/$defs/file/properties/overcoil_result/const",
            )
            .unwrap()
            .clone()
        })
        .collect();
    assert_eq!(
        versions,
        RESULT_VERSIONS.map(Value::from).to_vec(),
        "the versions read"
    );
    let second = spec_json("results/result-2.schema.json").unwrap();
    for (pointer_to, bound) in [
        ("/$defs/links/maxItems", MAX_LINKS),
        (
            "/$defs/links/items/properties/label/maxLength",
            MAX_LINK_LABEL,
        ),
        ("/$defs/links/items/properties/url/maxLength", MAX_LINK_URL),
    ] {
        assert_eq!(
            pointer(&second, pointer_to).unwrap(),
            &Value::from(bound),
            "{pointer_to}"
        );
    }
    let example = spec_json("results/example.schema.json").unwrap();
    enum_matches(
        &variant_strings(AssertionCheck::ALL).unwrap(),
        pointer(&example, "/$defs/assertion/properties/check/enum").unwrap(),
    )
    .unwrap();
    assert_eq!(
        pointer(&example, "/properties/overcoil_example/const").unwrap(),
        &Value::from(EXAMPLE_VERSION)
    );
    assert_eq!(
        pointer(&example, "/properties/repeat/default").unwrap(),
        &serde_json::to_value(
            serde_json::from_value::<Example>(serde_json::json!({"overcoil_example": 1}))
                .unwrap()
                .repeat
        )
        .unwrap()
    );
    let second = spec_json("results/example-2.schema.json").unwrap();
    assert_eq!(
        pointer(&second, "/properties/overcoil_example/const").unwrap(),
        &Value::from(EXAMPLE_VERSION_2)
    );
    enum_matches(
        &variant_strings(StubRunState::ALL).unwrap(),
        pointer(&second, "/$defs/stub/properties/run_state/enum").unwrap(),
    )
    .unwrap();
    for (pointer_to, bound) in [
        ("/$defs/param_value/oneOf/0/maxLength", MAX_PARAM_TEXT_2),
        ("/properties/steps/maxProperties", MAX_STUBS),
        (
            "/$defs/step_stub/oneOf/1/properties/items/maxItems",
            MAX_STUB_ITEMS,
        ),
    ] {
        assert_eq!(
            pointer(&second, pointer_to).unwrap(),
            &Value::from(bound),
            "{pointer_to}"
        );
    }
    // An empty stub takes every default the schema gives.
    let stub = serde_json::to_value(serde_json::from_value::<Stub>(serde_json::json!({})).unwrap())
        .unwrap();
    for member in ["run_state", "task_status", "ready"] {
        assert_eq!(
            &stub[member],
            pointer(&second, &format!("/$defs/stub/properties/{member}/default")).unwrap(),
            "{member}"
        );
    }
}
