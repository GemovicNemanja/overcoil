//! What a flow's run reports, against `spec/results/`: every case of `flow-outcomes.json` through
//! [`flow_result::state`], and the flow result's shape against `flow-result.schema.json`.

use overcoil_engine::flow_result::{
    self, FLOW_RESULT_VERSION, FlowResult, FlowState, Settled, Stop, TopLevel,
};
use overcoil_fixtures::{Manifest, check_cases, enum_matches, pointer, spec_json, variant_strings};
use overcoil_format::v2::OnFailure;
use serde_json::{Value, json};

/// Every case: the stops that committed and the top-level steps' settlements give the state and
/// the flag. The manifest's `cancellation` and `withdrawn_requester` are both a stop of the third
/// row; a clean-up step counts as any top-level step under its `on_failure`.
#[test]
fn every_flow_outcome_case_composes_its_state() {
    let manifest = Manifest::load("results", "flow-outcomes").unwrap();
    check_cases(&manifest, |case| {
        let input = case
            .input()
            .and_then(|input| input.get("json"))
            .ok_or("no input")?;
        let stops = input["stops"]
            .as_array()
            .ok_or("no stops")?
            .iter()
            .map(|stop| match stop.as_str() {
                Some("deadline") => Ok(Stop::Deadline),
                Some("unknown_outcome") => Ok(Stop::UnknownOutcome),
                Some("cancellation" | "withdrawn_requester") => Ok(Stop::Other),
                _ => Err(format!("{stop} isn't a stop")),
            })
            .collect::<Result<Vec<_>, _>>()?;
        let steps = input["steps"]
            .as_array()
            .ok_or("no steps")?
            .iter()
            .map(|step| {
                Ok(TopLevel {
                    failed: step["failed"].as_bool().ok_or("no failed")?,
                    on_failure: match step["on_failure"].as_str() {
                        Some("stop") => OnFailure::Stop,
                        Some("continue") => OnFailure::Continue,
                        _ => return Err(format!("{} isn't on_failure", step["on_failure"])),
                    },
                })
            })
            .collect::<Result<Vec<_>, String>>()?;
        let (state, continued) = flow_result::state(&stops, &steps);
        let expected = case.expected().ok_or("no expected")?;
        let got = json!({"state": state.as_str(), "continued_past_failure": continued});
        if got == *expected {
            Ok(())
        } else {
            Err(format!("{got} where {expected} was expected"))
        }
    })
    .unwrap();
}

/// The version, the states and the settlements are the schema's, and a composed result keeps
/// every member the schema requires.
#[test]
fn a_flow_result_has_the_schema_shape() {
    let schema = spec_json("results/flow-result.schema.json").unwrap();
    assert_eq!(
        pointer(&schema, "/properties/overcoil_flow_result/const").unwrap(),
        &Value::from(FLOW_RESULT_VERSION)
    );
    enum_matches(
        &variant_strings(FlowState::ALL).unwrap(),
        pointer(&schema, "/properties/state/enum").unwrap(),
    )
    .unwrap();
    enum_matches(
        &variant_strings(Settled::ALL).unwrap(),
        pointer(&schema, "/$defs/settled/enum").unwrap(),
    )
    .unwrap();
    let composed = flow_result::compose(
        (FlowState::Succeeded, false),
        None,
        false,
        None,
        [(
            "fetch".to_owned(),
            flow_result::Settlement {
                settled: Settled::Ran,
                failed: false,
                run_state: Some("succeeded".to_owned()),
                task_status: None,
                inputs: Some(json!({"word": "hi"})),
                items: None,
            },
        )]
        .into_iter()
        .collect(),
    );
    let value = serde_json::to_value(&composed).unwrap();
    let required = pointer(&schema, "/required").unwrap().as_array().unwrap();
    for member in required {
        let name = member.as_str().unwrap();
        assert!(value.get(name).is_some(), "{name}");
    }
    let again: FlowResult = serde_json::from_value(value).unwrap();
    assert_eq!(again, composed);
}
