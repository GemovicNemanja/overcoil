//! The protected names of `spec/environment/protected-names.json`, read from the registry itself
//! and matched as `spec/environment/profiles.md` states: an `exact` entry equals the name, a
//! `prefix` entry begins it, byte for byte and case-sensitive.
//!
//! The registry is embedded, never copied into constants, so a name added there is protected
//! here without a code change. A registry that doesn't parse protects everything: every lookup
//! reports it as an error, and callers refuse the run.

use std::sync::OnceLock;

use serde::Deserialize;

const REGISTRY_JSON: &str = include_str!("../../../spec/environment/protected-names.json");

/// How an entry matches a name.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Match {
    Exact,
    Prefix,
}

/// Who may set a name an entry protects.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Owner {
    /// The baseline sets it, and nothing else may replace it.
    Baseline,
    /// Nothing sets it: it is absent from every environment a run receives.
    None,
}

/// One registry entry.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct Entry {
    pub name: String,
    #[serde(rename = "match")]
    pub matching: Match,
    pub owner: Owner,
    pub controls: String,
}

impl Entry {
    /// Whether this entry protects `name`.
    pub fn matches(&self, name: &str) -> bool {
        match self.matching {
            Match::Exact => name == self.name,
            Match::Prefix => name.starts_with(&self.name),
        }
    }
}

#[derive(Deserialize)]
struct Registry {
    names: Vec<Entry>,
}

/// The embedded registry didn't parse, so no name can be shown to be unprotected.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RegistryError(pub String);

impl std::fmt::Display for RegistryError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "the protected-name registry is unreadable: {}", self.0)
    }
}

impl std::error::Error for RegistryError {}

/// Every entry, in the registry's order.
pub fn entries() -> Result<&'static [Entry], RegistryError> {
    static REGISTRY: OnceLock<Result<Vec<Entry>, RegistryError>> = OnceLock::new();
    REGISTRY
        .get_or_init(|| {
            serde_json::from_str::<Registry>(REGISTRY_JSON)
                .map(|registry| registry.names)
                .map_err(|error| RegistryError(error.to_string()))
        })
        .as_ref()
        .map(Vec::as_slice)
        .map_err(Clone::clone)
}

/// The entry that protects `name`, or none.
pub fn protecting(name: &str) -> Result<Option<&'static Entry>, RegistryError> {
    Ok(entries()?.iter().find(|entry| entry.matches(name)))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_embedded_registry_parses_and_names_the_startup_controls() {
        let entries = entries().unwrap();
        assert!(!entries.is_empty());
        let entry = protecting("BASH_FUNC_ls%%").unwrap().unwrap();
        assert_eq!(entry.name, "BASH_FUNC_");
        assert_eq!(entry.owner, Owner::None);
        assert_eq!(protecting("LANG").unwrap(), None);
    }
}
