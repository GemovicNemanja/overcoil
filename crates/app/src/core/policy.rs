//! The run policy registry, `spec/policy/policies.json`, read as data: the policy and scope an
//! approval records for each run setting.

use std::sync::OnceLock;

use overcoil_protocol::ops::RunPolicy;
use serde::Deserialize;

/// The registry's bytes, embedded so the app carries the contract it was built against.
const REGISTRY_JSON: &str = include_str!("../../../../spec/policy/policies.json");

#[derive(Debug, Clone, Deserialize)]
struct Registry {
    run_settings: Vec<RunSettingRow>,
}

/// What an approval records for a run setting: its policy and scope kind.
#[derive(Debug, Clone, Deserialize)]
struct RunSettingRow {
    run: overcoil_format::RunSetting,
    policy: RunPolicy,
    scope: Option<String>,
}

fn registry() -> Result<&'static Registry, String> {
    static REGISTRY: OnceLock<Result<Registry, String>> = OnceLock::new();
    REGISTRY
        .get_or_init(|| serde_json::from_str(REGISTRY_JSON).map_err(|error| error.to_string()))
        .as_ref()
        .map_err(Clone::clone)
}

/// The policy `decision.admit` records for a run setting, and whether it carries an
/// `any_valid` scope (`spec/policy/policies.json`, `run_settings`).
pub fn run_setting_policy(
    setting: overcoil_format::RunSetting,
) -> Result<(RunPolicy, bool), String> {
    let row = registry()?
        .run_settings
        .iter()
        .find(|row| row.run == setting)
        .ok_or_else(|| format!("policies.json has no run_settings row for {setting}"))?;
    match row.scope.as_deref() {
        None => Ok((row.policy, false)),
        Some("any_valid") => Ok((row.policy, true)),
        Some(other) => Err(format!(
            "policies.json records the scope {other} for {setting}"
        )),
    }
}
