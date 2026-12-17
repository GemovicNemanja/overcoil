//! `app.open` (`spec/protocol/operations.md`): asks the app to show a view, launching it when
//! needed. It changes nothing; the person acts in the app.
//!
//! The runtime reaches the app the way a click on a notification does, through the item URL
//! the app accepts (`spec/design/core-screens.md`, opening an item from a link), so the views
//! it can open are the ones that link names: a run, whose waiting confirmation the app raises
//! and whose result it shows otherwise. The link names no other view, so for every other view
//! the runtime opens nothing and answers `app_unavailable`.

use std::sync::Arc;

use serde::Deserialize;
use serde_json::{Map, Value, json};

use overcoil_protocol::RunId;
use overcoil_protocol::envelope::ProtocolError;
use overcoil_protocol::ops::{AppOpenParams, AppOpenResult, AppView};

use crate::error;
use crate::ops::{Answer, Caller, answer, internal, to_map, visible_run};
use crate::server::Shared;

/// The `run` view's target.
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct RunTarget {
    run_id: RunId,
}

pub async fn app_open(
    shared: &Arc<Shared>,
    caller: &Caller,
    params: &Map<String, Value>,
) -> Answer {
    answer(open(shared, caller, params).await)
}

async fn open(
    shared: &Arc<Shared>,
    caller: &Caller,
    params: &Map<String, Value>,
) -> Result<Map<String, Value>, Box<ProtocolError>> {
    let params: AppOpenParams = crate::ops::parse_params(params)?;
    if params.view != AppView::Run {
        return Err(error::simple(
            "app_unavailable",
            format!(
                "The runtime opens the app only at a run; open Overcoil to see the {} view.",
                params.view.as_str()
            ),
        ));
    }
    let target = run_target(params.target)?;
    // The URL carries the stored run's ID, never the caller's text.
    let run = visible_run(shared, caller, target.run_id).await?;
    let notifier = Arc::clone(&shared.notifier);
    let opened = tokio::task::spawn_blocking(move || notifier.open(&run.run_id))
        .await
        .map_err(|e| internal(e.to_string()))?;
    if !opened {
        return Err(error::simple(
            "app_unavailable",
            "The runtime couldn\u{2019}t open the app.",
        ));
    }
    to_map(&AppOpenResult {
        view: AppView::Run,
        opened: true,
    })
}

/// The `run` view's target, or `invalid_params` naming the member at fault.
fn run_target(target: Map<String, Value>) -> Result<RunTarget, Box<ProtocolError>> {
    serde_json::from_value(Value::Object(target)).map_err(|e| {
        let text = e.to_string();
        let member = text
            .strip_prefix("unknown field `")
            .or_else(|| text.strip_prefix("missing field `"))
            .and_then(|rest| rest.split('`').next())
            .unwrap_or("run_id");
        error::error(
            "invalid_params",
            "The run view\u{2019}s target is a run ID.",
            Some(&format!("/params/target/{member}")),
            json!({}),
        )
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn target(value: Value) -> Map<String, Value> {
        match value {
            Value::Object(map) => map,
            _ => panic!("an object"),
        }
    }

    #[test]
    fn the_run_target_is_exactly_a_run_id() {
        let ok = run_target(target(json!({"run_id": "run_01j8x4a0b2c4d6e8f0g2h4j6k8"}))).unwrap();
        assert_eq!(ok.run_id, "run_01j8x4a0b2c4d6e8f0g2h4j6k8");
        for (value, field) in [
            (json!({}), "/params/target/run_id"),
            (json!({"run_id": 3}), "/params/target/run_id"),
            (
                json!({"run_id": "run_01j8x4a0b2c4d6e8f0g2h4j6k8", "extra": 1}),
                "/params/target/extra",
            ),
        ] {
            let error = run_target(target(value)).unwrap_err();
            assert_eq!(error.code, "invalid_params");
            assert_eq!(error.field.as_deref(), Some(field));
        }
    }
}
