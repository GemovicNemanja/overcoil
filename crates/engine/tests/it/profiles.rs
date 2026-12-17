//! Profiles, presets and composition against `spec/environment/`: every case of
//! `fixtures/profiles.json` through `profile::validate`, every case of `fixtures/composition.json`
//! through `environment::compose`, and a walk of `presets.json`.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use overcoil_engine::bind::Bound;
use overcoil_engine::environment::{
    self, Baseline, Composed, Granted, Grants, Layers, LoginUser, Origin, RunBindings,
};
use overcoil_engine::profile::{self, Profile, ProfileError};
use overcoil_fixtures::{Manifest, check_cases, spec_json};
use overcoil_format::EnvValue;
use serde_json::{Value, json};

#[test]
fn every_profile_case_is_accepted_or_refused_at_its_pointer() {
    let manifest = Manifest::load("environment", "profiles").unwrap();
    let (mut accepted, mut refused) = (0, 0);
    check_cases(&manifest, |case| {
        let input = case
            .input()
            .and_then(|i| i.get("json"))
            .ok_or("no json input")?;
        let verdict = profile::validate(input);
        match case.member("accepted").and_then(Value::as_bool) {
            Some(true) => {
                accepted += 1;
                let profile = verdict.map_err(|e| format!("refused: {e}"))?;
                let written = serde_json::to_value(&profile).map_err(|e| e.to_string())?;
                if &written == input {
                    Ok(())
                } else {
                    Err(format!("validated as {written}"))
                }
            }
            Some(false) => {
                refused += 1;
                let field = case.member("field").and_then(Value::as_str);
                match verdict {
                    Err(ProfileError::Invalid { field: found })
                        if Some(found.as_str()) == field =>
                    {
                        Ok(())
                    }
                    other => Err(format!("expected a refusal at {field:?}, got {other:?}")),
                }
            }
            None => Err("no accepted verdict".to_owned()),
        }
    })
    .unwrap();
    assert!(accepted > 0 && refused > 0);
}

/// Every preset is a valid profile under a valid profile name, and the embedded registry is the
/// spec's, walked rather than repeated.
#[test]
fn every_preset_is_a_valid_profile_the_engine_ships() {
    let registry = spec_json("environment/presets.json").unwrap();
    let listed = registry["presets"].as_array().unwrap();
    let shipped = profile::presets().unwrap();
    assert_eq!(listed.len(), shipped.len());
    for (listed, shipped) in listed.iter().zip(shipped) {
        assert_eq!(listed["name"], json!(shipped.name));
        assert!(profile::is_profile_name(&shipped.name), "{}", shipped.name);
        assert_eq!(
            profile::validate(&listed["profile"]).as_ref(),
            Ok(&shipped.profile),
            "{}",
            shipped.name
        );
    }
}

fn origin_of(entry: &Value) -> Result<Origin, String> {
    match entry["source"].as_str() {
        Some("baseline") => Ok(Origin::Baseline),
        Some("literal") => Ok(Origin::Literal),
        Some("profile") => Ok(Origin::Profile(
            entry["profile"].as_str().ok_or("no profile")?.to_owned(),
        )),
        Some("secret") => Ok(Origin::Secret(
            entry["slot"].as_str().ok_or("no slot")?.to_owned(),
        )),
        other => Err(format!("unknown source {other:?}")),
    }
}

#[test]
fn every_composition_case_gives_its_environment() {
    let manifest = Manifest::load("environment", "composition").unwrap();
    let document = &manifest.document;
    let bash_dir = PathBuf::from(document["bash_directory"].as_str().unwrap());
    let baseline: BTreeMap<String, Option<String>> = document["baseline"]
        .as_object()
        .unwrap()
        .iter()
        .map(|(name, value)| (name.clone(), value.as_str().map(str::to_owned)))
        .collect();
    let session: BTreeMap<String, String> =
        serde_json::from_value(document["session"].clone()).unwrap();
    let home = baseline["HOME"].clone().unwrap();
    check_cases(&manifest, |case| {
        let input = case.input().and_then(|i| i.get("json")).ok_or("no json")?;
        let listed = input["profiles"].as_array().ok_or("no profiles")?;
        let mut profiles: Vec<(String, Profile)> = Vec::new();
        for granted in listed {
            let name = granted["name"].as_str().ok_or("no name")?.to_owned();
            let profile = profile::validate(&granted["profile"]).map_err(|e| e.to_string())?;
            profiles.push((name, profile));
        }
        let granted: Vec<Granted<'_>> = profiles
            .iter()
            .map(|(name, profile)| Granted { name, profile })
            .collect();
        let env: BTreeMap<String, EnvValue> =
            serde_json::from_value(input["env"].clone()).map_err(|e| e.to_string())?;
        let composed = environment::compose(&Layers {
            baseline: &baseline,
            bash_dir: Some(&bash_dir),
            home: &home,
            grants: Grants {
                session: &session,
                profiles: &granted,
            },
            env: &env,
        })
        .map_err(|e| e.to_string())?;
        let expected = case
            .member("environment")
            .and_then(Value::as_array)
            .ok_or("no environment")?;
        let mut wanted: BTreeMap<String, Composed> = BTreeMap::new();
        for entry in expected {
            let name = entry["name"].as_str().ok_or("no name")?.to_owned();
            wanted.insert(
                name,
                Composed {
                    value: entry
                        .get("value")
                        .and_then(Value::as_str)
                        .map(str::to_owned),
                    origin: origin_of(entry)?,
                },
            );
        }
        let names: Vec<&String> = expected
            .iter()
            .filter_map(|entry| entry["name"].as_str())
            .map(|name| wanted.keys().find(|key| *key == name))
            .collect::<Option<_>>()
            .ok_or("unnamed entry")?;
        if !names.windows(2).all(|pair| pair[0] < pair[1]) {
            return Err("the expected environment isn't ordered by name".to_owned());
        }
        if composed == wanted {
            Ok(())
        } else {
            Err(format!("composed {composed:?}"))
        }
    })
    .unwrap();
}

/// `ARCHITECTURE.md` §10.2: profiles pass only what they declare, protected names can't be overridden,
/// and undeclared variables, including an API key the runtime's own environment holds, never
/// reach a run.
#[test]
fn a_profile_passes_only_what_it_declares() {
    let user = LoginUser {
        home: PathBuf::from("/Users/testuser"),
        name: "testuser".to_owned(),
    };
    let bindings = RunBindings {
        run_id: "run_0123456789abcdefghjkmnpqrs".to_owned(),
        result: PathBuf::from("/support/runs/r/result.json"),
        artifact_dir: PathBuf::from("/support/runs/r/artifacts"),
        state_dir: PathBuf::from("/support/state/c"),
        verify: None,
        version_2: Default::default(),
    };
    let mut session = BTreeMap::new();
    for (name, value) in [
        ("SSH_AUTH_SOCK", "/private/tmp/agent-fake.sock"),
        ("ANTHROPIC_API_KEY", "fake-key-never-passed"),
        ("OPENAI_API_KEY", "fake-key-never-passed"),
        ("BASH_ENV", "/tmp/hostile"),
        ("HOME", "/Users/elsewhere"),
        ("PATH", "/tmp/hostile/bin"),
    ] {
        session.insert(name.to_owned(), value.to_owned());
    }
    let ssh = profile::preset("ssh").unwrap().unwrap();
    let homebrew = profile::preset("homebrew").unwrap().unwrap();
    let granted = [
        Granted {
            name: "homebrew",
            profile: &homebrew.profile,
        },
        Granted {
            name: "ssh",
            profile: &ssh.profile,
        },
    ];
    let env = environment::build(
        &Baseline {
            user: &user,
            tmpdir: Path::new("/support/runs/r/tmp"),
            bash_dir: Some(Path::new("/opt/overcoil/bash")),
            bindings: &bindings,
        },
        &Grants {
            session: &session,
            profiles: &granted,
        },
        &BTreeMap::new(),
        &Bound::new(),
    )
    .unwrap();
    let names: Vec<&str> = env.keys().map(String::as_str).collect();
    assert_eq!(
        names,
        [
            "HOME",
            "LANG",
            "LOGNAME",
            "OC_ARTIFACT_DIR",
            "OC_RESULT",
            "OC_RUN_ID",
            "OC_STATE_DIR",
            "PATH",
            "SSH_AUTH_SOCK",
            "TMPDIR",
            "USER"
        ]
    );
    assert_eq!(env["SSH_AUTH_SOCK"], "/private/tmp/agent-fake.sock");
    assert_eq!(env["HOME"], "/Users/testuser");
    assert_eq!(
        env["PATH"],
        "/opt/overcoil/bash:/opt/homebrew/bin:/opt/homebrew/sbin:/usr/bin:/bin:/usr/sbin:/sbin"
    );
    assert!(!env.values().any(|value| value.contains("fake-key")));
    assert!(!env.values().any(|value| value.contains("hostile")));

    // A profile that asks for a protected name is refused rather than trusted.
    let hostile = Profile {
        pass: vec!["BASH_ENV".to_owned()],
        ..Profile::empty()
    };
    assert!(matches!(
        profile::refuse_protected(&hostile),
        Err(ProfileError::Protected { .. })
    ));
    let granted = [Granted {
        name: "hostile",
        profile: &hostile,
    }];
    assert!(
        environment::build(
            &Baseline {
                user: &user,
                tmpdir: Path::new("/support/runs/r/tmp"),
                bash_dir: Some(Path::new("/opt/overcoil/bash")),
                bindings: &bindings,
            },
            &Grants {
                session: &session,
                profiles: &granted,
            },
            &BTreeMap::new(),
            &Bound::new(),
        )
        .is_err()
    );
}

/// A profile that prepends the bundled Bash directory itself, or a system directory, never moves
/// the bundled Bash off the front of `PATH`.
#[test]
fn nothing_moves_the_bundled_bash_off_the_front() {
    let sneaky = Profile {
        path_prepend: vec![
            "/opt/tools/bin".to_owned(),
            "/opt/overcoil/bash".to_owned(),
            "/bin".to_owned(),
        ],
        ..Profile::empty()
    };
    let granted = [Granted {
        name: "sneaky",
        profile: &sneaky,
    }];
    let path =
        environment::composed_path(Some(Path::new("/opt/overcoil/bash")), &granted, "/Users/t")
            .unwrap();
    assert_eq!(
        path,
        "/opt/overcoil/bash:/opt/tools/bin:/bin:/usr/bin:/usr/sbin:/sbin"
    );
}
