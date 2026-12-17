//! The protected names of `spec/environment/`: the `rejected-names.json` cases, and a walk of
//! `protected-names.json` itself through profile validation, the environment builder and the
//! check a composed environment passes before the spawn.
//!
//! A case offered to a profile's `set` or `pass` is offered to `profile::validate` in that member
//! and, for a name the registry leaves alone, composed into a run; a case offered to a command's
//! `env` is offered to the builder as a literal.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use overcoil_engine::bind::Bound;
use overcoil_engine::environment::{
    self, Baseline, EnvError, Granted, Grants, LoginUser, RunBindings, check_composed,
};
use overcoil_engine::profile::{self, Profile, ProfileError};
use overcoil_engine::protected::{self, Match, Owner};
use overcoil_fixtures::{Manifest, check_cases, spec_json};
use serde_json::Value;

fn user() -> LoginUser {
    LoginUser {
        home: PathBuf::from("/Users/testuser"),
        name: "testuser".to_owned(),
    }
}

fn bindings() -> RunBindings {
    RunBindings {
        run_id: "run_0123456789abcdefghjkmnpqrs".to_owned(),
        result: PathBuf::from("/support/runs/r/result.json"),
        artifact_dir: PathBuf::from("/support/runs/r/artifacts"),
        state_dir: PathBuf::from("/support/state/c"),
        verify: None,
        version_2: Default::default(),
    }
}

fn build_granting(
    grants: &Grants<'_>,
    literals: &BTreeMap<String, String>,
) -> Result<BTreeMap<String, String>, EnvError> {
    let user = user();
    let bindings = bindings();
    environment::build(
        &Baseline {
            user: &user,
            tmpdir: Path::new("/support/runs/r/tmp"),
            bash_dir: Some(Path::new("/opt/overcoil/bash")),
            bindings: &bindings,
        },
        grants,
        literals,
        &Bound::new(),
    )
}

fn build_with(name: &str) -> Result<BTreeMap<String, String>, EnvError> {
    let mut literals = BTreeMap::new();
    literals.insert(name.to_owned(), "x".to_owned());
    build_granting(&Grants::none(), &literals)
}

/// A profile offering `name` in `set` or `pass`, as a JSON object for `profile::validate`.
fn offering(offered_in: &str, name: &str) -> Value {
    let (pass, set) = match offered_in {
        "profile_pass" => (serde_json::json!([name]), serde_json::json!({})),
        _ => (serde_json::json!([]), serde_json::json!({ name: "x" })),
    };
    serde_json::json!({"overcoil_profile": 1, "path_prepend": [], "pass": pass, "set": set})
}

#[test]
fn rejected_names_match_the_registry_entry_the_case_names() {
    let manifest = Manifest::load("environment", "rejected-names").unwrap();
    let mut through_profile = Vec::new();
    check_cases(&manifest, |case| {
        let input = case.input().and_then(|i| i.get("json")).ok_or("no json")?;
        let name = input["name"].as_str().ok_or("no name")?;
        let offered_in = input["offered_in"].as_str().ok_or("no offered_in")?;
        let expected_protected = case.member("protected").and_then(Value::as_bool);
        let expected_entry = case.member("entry").and_then(Value::as_str);
        let entry = protected::protecting(name).map_err(|e| e.to_string())?;
        if Some(entry.is_some()) != expected_protected {
            return Err(format!("{name}: protected is {}", entry.is_some()));
        }
        if entry.map(|entry| entry.name.as_str()) != expected_entry {
            return Err(format!("{name}: matched {entry:?}"));
        }
        match offered_in {
            "command_env" => match (expected_protected, build_with(name)) {
                (Some(true), Err(EnvError::Protected { name: refused })) if refused == name => {
                    Ok(())
                }
                (Some(false), Ok(env)) if env.get(name).map(String::as_str) == Some("x") => Ok(()),
                (_, other) => Err(format!("{name}: the builder gave {other:?}")),
            },
            "profile_set" | "profile_pass" => {
                through_profile.push(case.name.clone());
                let verdict = profile::validate(&offering(offered_in, name));
                match (expected_protected, verdict) {
                    (
                        Some(true),
                        Err(ProfileError::Protected {
                            name: refused,
                            entry,
                            ..
                        }),
                    ) if refused == name && Some(entry.as_str()) == expected_entry => Ok(()),
                    (Some(false), Ok(profile)) => {
                        // A name the registry leaves alone reaches the run from the profile.
                        let mut session = BTreeMap::new();
                        session.insert(name.to_owned(), "x".to_owned());
                        let granted = [Granted {
                            name: "offered",
                            profile: &profile,
                        }];
                        let grants = Grants {
                            session: &session,
                            profiles: &granted,
                        };
                        match build_granting(&grants, &BTreeMap::new()) {
                            Ok(env) if env.get(name).map(String::as_str) == Some("x") => Ok(()),
                            other => Err(format!("{name}: the builder gave {other:?}")),
                        }
                    }
                    (_, other) => Err(format!("{name}: validation gave {other:?}")),
                }
            }
            other => Err(format!("unknown offered_in {other}")),
        }
    })
    .unwrap();
    assert!(!through_profile.is_empty());
}

/// Every entry of the registry, walked rather than repeated as cases: the builder refuses it as a
/// command's literal, and the pre-spawn check refuses it in a composed environment exactly when
/// nothing may set it.
#[test]
fn every_protected_name_is_refused_where_it_is_offered() {
    let registry = spec_json("environment/protected-names.json").unwrap();
    let listed = registry["names"].as_array().unwrap();
    let entries = protected::entries().unwrap();
    assert_eq!(
        listed.len(),
        entries.len(),
        "the embedded registry is the spec's"
    );
    let baseline = build_with("UNPROTECTED_NAME").unwrap();
    assert_eq!(check_composed(&baseline), Ok(()));
    for entry in entries {
        let name = match entry.matching {
            Match::Exact => entry.name.clone(),
            Match::Prefix => format!("{}EXAMPLE", entry.name),
        };
        assert_eq!(
            build_with(&name),
            Err(EnvError::Protected { name: name.clone() }),
            "{name} offered in a command's env"
        );
        for offered_in in ["profile_set", "profile_pass"] {
            match profile::validate(&offering(offered_in, &name)) {
                Err(ProfileError::Protected { entry: matched, .. }) => {
                    assert_eq!(matched, entry.name, "{name} offered in {offered_in}")
                }
                other => panic!("{name} offered in {offered_in}: {other:?}"),
            }
        }
        // A profile that reached composition without validation is refused there too.
        let mut set = BTreeMap::new();
        set.insert(name.clone(), "x".to_owned());
        let unchecked = Profile {
            set,
            ..Profile::empty()
        };
        let granted = [Granted {
            name: "unchecked",
            profile: &unchecked,
        }];
        assert_eq!(
            build_granting(
                &Grants {
                    session: &BTreeMap::new(),
                    profiles: &granted
                },
                &BTreeMap::new()
            ),
            Err(EnvError::Protected { name: name.clone() }),
            "{name} set by a profile that skipped validation"
        );
        let mut composed = baseline.clone();
        composed.insert(name.clone(), "x".to_owned());
        let verdict = check_composed(&composed);
        match entry.owner {
            Owner::None => assert_eq!(
                verdict,
                Err(EnvError::Protected { name: name.clone() }),
                "{name} in a composed environment"
            ),
            Owner::Baseline => assert_eq!(verdict, Ok(()), "{name} is the baseline's own"),
        }
    }
    // Every name the baseline sets is one the registry gives to the baseline.
    for name in baseline.keys().filter(|name| *name != "UNPROTECTED_NAME") {
        let owner = protected::protecting(name)
            .unwrap()
            .map(|entry| entry.owner);
        if name == "LANG" {
            assert_eq!(
                owner, None,
                "LANG is the one baseline value a literal may replace"
            );
        } else {
            assert_eq!(owner, Some(Owner::Baseline), "{name}");
        }
    }
}
