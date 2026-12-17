//! Profiles as the runtime serves and grants them (`spec/environment/profiles.md`): which
//! definition a profile name resolves to, the digest a `profile_definition` record carries, and
//! the `profile.list` and `profile.show` operations.
//!
//! A stored profile resolves to its current revision. A name the store doesn't hold resolves to
//! the preset of that name at revision 1, or at the revision after a deleted profile's, which is
//! what the first grant stores; composition reads only stored profiles once one exists, so a later
//! release that changes a preset changes nothing already stored. A name that is neither resolves
//! to nothing.

use std::sync::Arc;

use serde_json::{Map, Value, json};

use overcoil_engine::profile::{self, Profile};
use overcoil_protocol::envelope::ProtocolError;
use overcoil_protocol::ops::{PageParams, ProfileEntry, ProfileShowParams, ProfileShowResult};
use overcoil_store::chain::ProfileWrite;
use overcoil_store::policy::{Payload, ProfileDefinition};
use overcoil_store::profiles::ProfileRow;

use crate::chain::ChainView;
use crate::digests;
use crate::error;
use crate::ops::{Answer, Caller, Paging, answer, internal, parse_params, to_map};
use crate::server::Shared;

/// The digest a `profile_definition` record carries: the SHA-256 of the profile object's
/// canonical bytes (`spec/format/digests.md`), as 64 lowercase hexadecimal digits. Members sorted
/// by name, no whitespace, and strings escaped as that rule states, which for a profile object is
/// what `serde_json` writes.
pub fn definition_digest(profile: &Profile) -> String {
    let value = serde_json::to_value(profile).unwrap_or(Value::Null);
    digests::sha256_hex(value.to_string().as_bytes())
}

/// The profile object a stored revision holds, validated again as it is read, so a row that no
/// longer passes the contract is refused rather than composed.
pub fn stored_profile(row: &ProfileRow) -> Result<Profile, String> {
    let value: Value = serde_json::from_str(&row.definition_json)
        .map_err(|e| format!("profile {} revision {}: {e}", row.name, row.revision))?;
    profile::validate(&value)
        .map_err(|e| format!("profile {} revision {}: {e}", row.name, row.revision))
}

/// What a profile name resolves to for a review, a preview or a first grant.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Resolved {
    pub name: String,
    pub revision: u64,
    pub profile: Profile,
    /// The preset the profile came from, or none.
    pub preset: Option<String>,
    /// False for a preset no grant has stored yet.
    pub stored: bool,
}

impl Resolved {
    /// The record and rows the first grant of an unstored preset writes: revision 1 with the
    /// preset's content and its origin (`spec/environment/profiles.md`).
    pub fn first_grant(&self) -> Option<(Payload, ProfileWrite)> {
        if self.stored {
            return None;
        }
        let definition_json = serde_json::to_string(&self.profile).ok()?;
        Some((
            Payload::ProfileDefinition(ProfileDefinition {
                definition_digest: definition_digest(&self.profile),
                name: self.name.clone(),
                revision: self.revision,
            }),
            ProfileWrite {
                name: self.name.clone(),
                revision: self.revision,
                preset: self.preset.clone(),
                definition_json,
            },
        ))
    }
}

/// Resolves one name against the stored profiles, then the presets, with the chain the rows were
/// read with deciding a preset's revision. `Ok(None)` for a name that is neither; an error for a
/// stored row that no longer validates or an unreadable registry.
pub fn resolve(
    name: &str,
    rows: &[ProfileRow],
    chain: &ChainView<'_>,
) -> Result<Option<Resolved>, String> {
    if let Some(row) = rows.iter().find(|row| row.name == name) {
        return Ok(Some(Resolved {
            name: row.name.clone(),
            revision: row.revision,
            profile: stored_profile(row)?,
            preset: row.preset.clone(),
            stored: true,
        }));
    }
    let preset = profile::preset(name).map_err(|e| e.to_string())?;
    Ok(preset.map(|preset| Resolved {
        name: preset.name.clone(),
        revision: chain.last_profile_revision(name).map_or(1, |last| last + 1),
        profile: preset.profile.clone(),
        preset: Some(preset.name.clone()),
        stored: false,
    }))
}

async fn stored(
    shared: &Arc<Shared>,
) -> Result<(Vec<ProfileRow>, Vec<overcoil_store::chain::ChainRecord>), Box<ProtocolError>> {
    shared
        .with_store(|store| {
            Ok::<_, String>((
                store.profiles().map_err(|e| e.to_string())?,
                store.records().map_err(|e| e.to_string())?,
            ))
        })
        .await
        .map_err(internal)?
        .map_err(internal)
}

/// `profile.list`: every stored profile, with how many commands' current admissions name it,
/// and every shipped preset no stored profile of its name holds, not stored, at the revision its
/// first grant stores; ordered by name.
pub async fn profile_list(
    shared: &Arc<Shared>,
    caller: &Caller,
    params: &Map<String, Value>,
) -> Answer {
    let params: PageParams = match parse_params(params) {
        Ok(params) => params,
        Err(e) => return answer(Err(e)),
    };
    let paging = match Paging::read(caller, "profile.list", &json!({}), params.page.as_ref()) {
        Ok(paging) => paging,
        Err(e) => return answer(Err(e)),
    };
    let (rows, records) = match stored(shared).await {
        Ok(stored) => stored,
        Err(e) => return answer(Err(e)),
    };
    let chain = ChainView::new(&records);
    let presets = match profile::presets() {
        Ok(presets) => presets,
        Err(e) => return answer(Err(internal(e.to_string()))),
    };
    let shipped: Vec<ProfileEntry> = presets
        .iter()
        .filter(|preset| !rows.iter().any(|row| row.name == preset.name))
        .map(|preset| ProfileEntry {
            name: preset.name.clone(),
            revision: chain
                .last_profile_revision(&preset.name)
                .map_or(1, |last| last + 1),
            preset: Some(preset.name.clone()),
            stored: false,
            used_by: 0,
        })
        .collect();
    let mut items: Vec<ProfileEntry> = rows
        .into_iter()
        .map(|row| ProfileEntry {
            used_by: chain.admitted_users(&row.name).len() as u64,
            name: row.name,
            revision: row.revision,
            preset: row.preset,
            stored: true,
        })
        .chain(shipped)
        .collect();
    items.sort_by(|a, b| a.name.cmp(&b.name));
    answer(to_map(&paging.take(items)))
}

/// `profile.show`: one profile as [`resolve`] gives it, with the commands whose current
/// admissions name it. A stored profile is shown at its current revision; a shipped preset no
/// grant has stored is shown with its content, not stored, at the revision its first grant
/// stores. A name that is neither is `not_found`.
pub async fn profile_show(
    shared: &Arc<Shared>,
    _caller: &Caller,
    params: &Map<String, Value>,
) -> Answer {
    let params: ProfileShowParams = match parse_params(params) {
        Ok(params) => params,
        Err(e) => return answer(Err(e)),
    };
    let (rows, records) = match stored(shared).await {
        Ok(stored) => stored,
        Err(e) => return answer(Err(e)),
    };
    let chain = ChainView::new(&records);
    let resolved = match resolve(&params.name, &rows, &chain) {
        Ok(Some(resolved)) => resolved,
        Ok(None) => {
            return answer(Err(error::error(
                "not_found",
                format!("No profile is named {}.", params.name),
                Some("/params/name"),
                json!({"resource": "profile"}),
            )));
        }
        Err(e) => return answer(Err(internal(e))),
    };
    let profile = match serde_json::to_value(&resolved.profile) {
        Ok(Value::Object(map)) => map,
        _ => return answer(Err(internal("serialize".to_owned()))),
    };
    let used_by = chain.admitted_users(&resolved.name);
    answer(to_map(&ProfileShowResult {
        name: resolved.name,
        revision: resolved.revision,
        preset: resolved.preset,
        stored: resolved.stored,
        profile,
        used_by,
    }))
}

/// `profile.save`: an agent creates or edits a profile no approval in force names, with no
/// decision; one an approval names is refused with `profile_in_use` (`spec/policy/decisions.md`,
/// profiles the agent changes). Deduplicated by the envelope's `request_id`.
pub(crate) async fn profile_save(
    shared: &Arc<Shared>,
    caller: &Caller,
    request: &overcoil_protocol::envelope::Request,
) -> crate::ops::Answer {
    crate::examples::deduplicated(shared, caller, request, || {
        crate::decisions::agent_profile_change(shared, &request.params, false)
    })
    .await
}

/// `profile.delete`: an agent deletes a profile no approval in force names, as
/// [`profile_save`] saves one.
pub(crate) async fn profile_delete(
    shared: &Arc<Shared>,
    caller: &Caller,
    request: &overcoil_protocol::envelope::Request,
) -> crate::ops::Answer {
    crate::examples::deduplicated(shared, caller, request, || {
        crate::decisions::agent_profile_change(shared, &request.params, true)
    })
    .await
}

#[cfg(test)]
mod tests {
    use super::*;

    fn row(name: &str, revision: u64, json: &str) -> ProfileRow {
        ProfileRow {
            name: name.to_owned(),
            revision,
            preset: None,
            definition_json: json.to_owned(),
            recorded_at: 0,
        }
    }

    #[test]
    fn a_stored_profile_wins_over_the_preset_of_its_name() {
        let edited =
            r#"{"overcoil_profile":1,"pass":[],"path_prepend":["/opt/brew/bin"],"set":{}}"#;
        let rows = [row("homebrew", 3, edited)];
        let resolved = resolve("homebrew", &rows, &ChainView::new(&[]))
            .unwrap()
            .unwrap();
        assert!(resolved.stored);
        assert_eq!(resolved.revision, 3);
        assert_eq!(resolved.profile.path_prepend, ["/opt/brew/bin"]);
        assert_eq!(resolved.first_grant(), None);

        let preset = resolve("local-bin", &rows, &ChainView::new(&[]))
            .unwrap()
            .unwrap();
        assert!(!preset.stored);
        assert_eq!(preset.revision, 1);
        assert_eq!(preset.preset.as_deref(), Some("local-bin"));
        let (payload, write) = preset.first_grant().unwrap();
        assert_eq!(write.revision, 1);
        assert_eq!(write.preset.as_deref(), Some("local-bin"));
        match payload {
            Payload::ProfileDefinition(definition) => {
                assert_eq!(
                    definition.definition_digest,
                    definition_digest(&preset.profile)
                );
                assert_eq!(definition.revision, 1);
            }
            other => panic!("{other:?}"),
        }
        assert_eq!(
            resolve("no-such-profile", &rows, &ChainView::new(&[])).unwrap(),
            None
        );
    }

    #[test]
    fn a_stored_row_that_no_longer_validates_is_refused() {
        let rows = [row(
            "bad",
            1,
            r#"{"overcoil_profile":1,"pass":["HOME"],"path_prepend":[],"set":{}}"#,
        )];
        assert!(resolve("bad", &rows, &ChainView::new(&[])).is_err());
        let rows = [row("bad", 1, "not json")];
        assert!(resolve("bad", &rows, &ChainView::new(&[])).is_err());
    }

    #[test]
    fn the_definition_digest_is_the_sha256_of_the_canonical_object() {
        let empty = Profile::empty();
        assert_eq!(
            definition_digest(&empty),
            digests::sha256_hex(br#"{"overcoil_profile":1,"pass":[],"path_prepend":[],"set":{}}"#)
        );
    }
}
