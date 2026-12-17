//! The time rules and proposal rules of the `scheduling` area as data: every case of
//! `spec/scheduling/fixtures/occurrences.json` through `occurrences::Recurrence`, and every case
//! of `proposals.json` through `occurrences::check_proposal`.

use overcoil_fixtures::{Manifest, check_cases};
use overcoil_protocol::scheduling::Timing;
use overcoil_protocol::time::to_time;
use overcoil_runtime::occurrences::{
    Recurrence, Resolution, check_proposal, local_text, parse_instant,
};
use serde_json::{Value, json};

#[test]
fn every_occurrence_sequence_matches_the_manifest() {
    let manifest = Manifest::load("scheduling", "occurrences").unwrap();
    check_cases(&manifest, |case| {
        let input = &case.input().ok_or("no input")?["json"];
        let expected = case.expected().ok_or("no expected")?;
        let timing: Timing =
            serde_json::from_value(input["timing"].clone()).map_err(|e| e.to_string())?;
        let recurrence = Recurrence::new(&timing).map_err(|e| e.to_string())?;
        let after = parse_instant(input["after"].as_str().ok_or("after")?).ok_or("after")?;
        let until = parse_instant(input["until"].as_str().ok_or("until")?).ok_or("until")?;
        let slots = recurrence.slots(after, until);
        let local = |at: i64| match recurrence.zone() {
            Some(zone) => local_text(at, zone).map(Value::from).unwrap_or(Value::Null),
            None => Value::Null,
        };
        let due: Vec<Value> = slots
            .iter()
            .filter_map(|slot| slot.resolution.due())
            .map(|at| {
                let mut entry = json!({"due_at": to_time(at)});
                if recurrence.zone().is_some() {
                    entry["local"] = local(at);
                }
                entry
            })
            .collect();
        let nonexistent: Vec<Value> = slots
            .iter()
            .filter(|slot| matches!(slot.resolution, Resolution::Nonexistent { .. }))
            .map(|slot| Value::from(slot.local.strftime("%Y-%m-%dT%H:%M:%S").to_string()))
            .collect();
        let folds: Vec<Value> = slots
            .iter()
            .filter_map(|slot| match slot.resolution {
                Resolution::Fold { chosen, not_chosen } => Some(json!({
                    "local": slot.local.strftime("%Y-%m-%dT%H:%M:%S").to_string(),
                    "chosen": to_time(chosen),
                    "not_chosen": to_time(not_chosen),
                })),
                _ => None,
            })
            .collect();
        let expected_due: Vec<Value> = expected["due"]
            .as_array()
            .ok_or("due")?
            .iter()
            .map(|entry| {
                let mut entry = entry.clone();
                if recurrence.zone().is_none()
                    && let Some(object) = entry.as_object_mut()
                {
                    object.remove("local");
                }
                entry
            })
            .collect();
        if due != expected_due {
            return Err(format!("due {due:?}, expected {expected_due:?}"));
        }
        if Value::from(nonexistent.clone()) != expected["nonexistent"] {
            return Err(format!("nonexistent {nonexistent:?}"));
        }
        if Value::from(folds.clone()) != expected["folds"] {
            return Err(format!("folds {folds:?}, expected {}", expected["folds"]));
        }
        // The summary the scheduler settles from agrees with the listed instants.
        let summary = recurrence.summary(after, until);
        if summary.map_or(0, |s| s.count) != due.len() as u64 {
            return Err(format!(
                "summary {summary:?} for {} due instants",
                due.len()
            ));
        }
        Ok(())
    })
    .unwrap();
}

#[test]
fn every_proposal_gets_the_manifest_verdict() {
    let manifest = Manifest::load("scheduling", "proposals").unwrap();
    check_cases(&manifest, |case| {
        let input = &case.input().ok_or("no input")?["json"];
        let expected = case.expected().ok_or("no expected")?;
        let outcome = match check_proposal(input) {
            Ok(proposal) => json!({
                "verdict": "accepted",
                "code": null,
                "field": null,
                "missed": serde_json::to_value(proposal.missed).map_err(|e| e.to_string())?,
            }),
            Err(refusal) => json!({
                "verdict": "refused",
                "code": "invalid_params",
                "field": refusal.field,
                "missed": null,
            }),
        };
        if &outcome == expected {
            Ok(())
        } else {
            Err(format!("got {outcome}, expected {expected}"))
        }
    })
    .unwrap();
}
