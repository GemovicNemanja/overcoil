//! The run environment, built from nothing: `spec/environment/baseline.md`, the composition of
//! granted profiles and a command's `env` in `spec/environment/profiles.md`, the `OC_` bindings
//! of `spec/results/run-directories.md` and the parameter bindings of
//! `spec/format/parameters.md`.
//!
//! Nothing here reads the process environment. The caller supplies every fact the baseline needs,
//! including the login-session snapshot a profile's `pass` copies from, and the result is exactly
//! the variables the run receives.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use overcoil_format::EnvValue;

use crate::bind::{Bound, binding_name};
use crate::inputs::InputFiles;
use crate::profile::{self, Profile};
use crate::protected::{self, Owner};

/// The `LANG` every run receives.
pub const LANG: &str = "en_US.UTF-8";

/// The system directories after the bundled Bash directory, in `PATH` order.
pub const SYSTEM_PATH: [&str; 4] = ["/usr/bin", "/bin", "/usr/sbin", "/sbin"];

/// The most bytes the arguments and the environment may take together: 256 KiB
/// (`ARCHITECTURE.md` §5.7), a quarter of the platform's own limit, which also applies at the spawn.
pub const INVOCATION_LIMIT: u64 = 256 * 1024;

/// The bytes the arguments and the environment take as process strings: each argument and each
/// `NAME=value` pair with its terminating NUL, the way the kernel counts them against its limit.
pub fn invocation_size(argv: &[String], env: &BTreeMap<String, String>) -> u64 {
    let arguments: u64 = argv.iter().map(|arg| arg.len() as u64 + 1).sum();
    let variables: u64 = env
        .iter()
        .map(|(name, value)| name.len() as u64 + value.len() as u64 + 2)
        .sum();
    arguments + variables
}

/// The login user, as the operating system reports it for the user the runtime runs as.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LoginUser {
    pub home: PathBuf,
    pub name: String,
}

/// The run's own bindings: the `OC_` variables the `results` area fixes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RunBindings {
    pub run_id: String,
    pub result: PathBuf,
    pub artifact_dir: PathBuf,
    pub state_dir: PathBuf,
    /// A verifier run's copies of what it checks, bound as `OC_VERIFY_RESULT`,
    /// `OC_VERIFY_ARTIFACT_DIR` and `OC_VERIFY_CASE_DIR`; none for every other run.
    pub verify: Option<VerifyBindings>,
    /// The bindings only a run of a version 2 command receives; all absent for every other run.
    pub version_2: Version2Bindings,
}

/// The four bindings a run of a version 2 command may receive, and each `json` parameter's own
/// (`spec/results/run-directories.md`, Bindings). Each is absent on a run it doesn't apply to,
/// and [`Version2Bindings::default`] is a run that receives none of them.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Version2Bindings {
    /// The input directory, `OC_INPUT_DIR`, and each `json` parameter's file, which binds
    /// `OC_` and the parameter's name in uppercase.
    pub inputs: Option<InputFiles>,
    /// The scratch folder of the flow the run is a step of, `OC_FLOW_DIR`.
    pub flow_dir: Option<PathBuf>,
    /// A service's readiness file, `OC_READY`.
    pub ready: Option<PathBuf>,
    /// The run ID of the flow run the run is a step of or that handed it off,
    /// `OC_PARENT_RUN_ID`. Informational only: nothing reads it back.
    pub parent_run_id: Option<String>,
}

/// What a run is to a flow, which decides the flow bindings it receives.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Placement<'a> {
    /// A run outside any flow, including a run taken from an offer, which is no step run.
    Alone,
    /// A step run of a flow other than a service, a step of a sub-flow included: `parent` is
    /// the flow run it is a step of, and `flow_dir` the scratch folder of the flow that owns
    /// one, which a sub-flow that isn't detached shares with the flow that started it.
    Step { parent: &'a str, flow_dir: &'a Path },
    /// A service's run, which is a step run with a readiness file.
    Service { parent: &'a str, flow_dir: &'a Path },
    /// A command a `detach` step handed off: it names the flow run that handed it off and never
    /// receives that flow's scratch folder.
    Detached { parent: &'a str },
}

impl Version2Bindings {
    /// The bindings of a run whose directory is `run_dir`, placed as `placement` says, with the
    /// input files [`inputs::write`](crate::inputs::write) wrote for it, if any.
    pub fn of(run_dir: &Path, placement: Placement<'_>, inputs: Option<InputFiles>) -> Self {
        let (parent, flow_dir, ready) = match placement {
            Placement::Alone => (None, None, None),
            Placement::Step { parent, flow_dir } => (Some(parent), Some(flow_dir), None),
            Placement::Service { parent, flow_dir } => (
                Some(parent),
                Some(flow_dir),
                Some(run_dir.join(crate::ready::READY_FILE)),
            ),
            Placement::Detached { parent } => (Some(parent), None, None),
        };
        Self {
            inputs,
            flow_dir: flow_dir.map(Path::to_path_buf),
            ready,
            parent_run_id: parent.map(str::to_owned),
        }
    }
}

/// The three bindings only a verifier run receives (`spec/results/run-directories.md`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct VerifyBindings {
    pub result: PathBuf,
    pub artifact_dir: PathBuf,
    pub case_dir: PathBuf,
}

/// What the baseline is built from.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Baseline<'a> {
    pub user: &'a LoginUser,
    /// The private per-run directory; its value in the environment ends in `/`.
    pub tmpdir: &'a Path,
    /// The bundled Bash directory, first on `PATH`. None when no Bash is bundled, in which case
    /// `PATH` holds only the system directories.
    pub bash_dir: Option<&'a Path>,
    pub bindings: &'a RunBindings,
}

/// Why the environment couldn't be built.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum EnvError {
    /// A name `spec/environment/protected-names.json` protects was offered, or, in a composed
    /// environment, a name nothing may set is present.
    Protected { name: String },
    /// The protected-name registry couldn't be read, so no name can be shown to be allowed.
    Registry(String),
    /// A value or name holds U+0000, which no process string may.
    Nul { name: String },
    /// A path the baseline needs isn't UTF-8, so it can't be a process string.
    PathNotUtf8 { name: String },
}

impl std::fmt::Display for EnvError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Protected { name } => write!(f, "{name} is a protected variable"),
            Self::Registry(reason) => f.write_str(reason),
            Self::Nul { name } => write!(f, "{name} holds a NUL byte"),
            Self::PathNotUtf8 { name } => write!(f, "the path for {name} isn\u{2019}t UTF-8"),
        }
    }
}

impl std::error::Error for EnvError {}

/// The `PATH` value for a bundled Bash directory, or none, with no profile granted.
pub fn path_value(bash_dir: Option<&Path>) -> Result<String, EnvError> {
    composed_path(bash_dir, &[], "")
}

/// The composed `PATH` (`spec/environment/profiles.md`): the bundled Bash directory, then each
/// granted profile's `path_prepend` entries in profile order and then entry order, with a leading
/// `~/` expanded against `home`, then the system directories. A directory that appears again is
/// dropped after its first position, so nothing moves the bundled Bash directory off the front.
pub fn composed_path(
    bash_dir: Option<&Path>,
    profiles: &[Granted<'_>],
    home: &str,
) -> Result<String, EnvError> {
    let mut entries: Vec<String> = Vec::with_capacity(SYSTEM_PATH.len() + 1);
    if let Some(dir) = bash_dir {
        entries.push(utf8(dir, "PATH")?);
    }
    for granted in profiles {
        entries.extend(
            granted
                .profile
                .path_prepend
                .iter()
                .map(|entry| profile::expand(entry, home)),
        );
    }
    entries.extend(SYSTEM_PATH.iter().map(|dir| (*dir).to_owned()));
    let mut seen: Vec<&str> = Vec::with_capacity(entries.len());
    for entry in &entries {
        if !seen.contains(&entry.as_str()) {
            seen.push(entry);
        }
    }
    let path = seen.join(":");
    if path.contains('\0') {
        return Err(EnvError::Nul {
            name: "PATH".to_owned(),
        });
    }
    Ok(path)
}

/// A profile the command lists and its admission grants, by the name the command wrote.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Granted<'a> {
    pub name: &'a str,
    pub profile: &'a Profile,
}

/// What extends the baseline: the login-session snapshot a `pass` copies from, taken once when the
/// runtime starts, and the granted profiles in the order the command lists them.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Grants<'a> {
    pub session: &'a BTreeMap<String, String>,
    pub profiles: &'a [Granted<'a>],
}

static NO_SESSION: BTreeMap<String, String> = BTreeMap::new();

impl Grants<'static> {
    /// No profile granted and an empty snapshot: the baseline and the command's own `env` only.
    pub fn none() -> Self {
        Self {
            session: &NO_SESSION,
            profiles: &[],
        }
    }
}

/// Where a composed variable comes from.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Origin {
    Baseline,
    /// A granted profile's `set` or `pass`, by the profile's name.
    Profile(String),
    /// A literal in the command's `env`.
    Literal,
    /// A secret reference in the command's `env`, by slot. Its value is never composed here.
    Secret(String),
}

/// One composed variable. A secret's value is `None`: a slot resolves only after the dispatch
/// boundary, and composition never reads one. A baseline value is `None` when the caller doesn't
/// have it yet, as a preview doesn't for `TMPDIR`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Composed {
    pub value: Option<String>,
    pub origin: Origin,
}

/// What composition reads: the baseline variables with their values when known (a `PATH` among
/// them is replaced by the composed one), the bundled Bash directory, the login user's home
/// directory for `~/` entries, the grants, and the command's `env`.
#[derive(Debug, Clone, Copy)]
pub struct Layers<'a> {
    pub baseline: &'a BTreeMap<String, Option<String>>,
    pub bash_dir: Option<&'a Path>,
    pub home: &'a str,
    pub grants: Grants<'a>,
    pub env: &'a BTreeMap<String, EnvValue>,
}

fn refuse_if_protected(name: &str) -> Result<(), EnvError> {
    if protected::protecting(name)
        .map_err(|error| EnvError::Registry(error.to_string()))?
        .is_some()
    {
        return Err(EnvError::Protected {
            name: name.to_owned(),
        });
    }
    Ok(())
}

/// Composes the environment in the order `spec/environment/profiles.md` fixes, up to the
/// parameter and run bindings, which the caller adds last: the baseline, then each granted
/// profile in order (within one, `set` beats `pass`), then the command's `env`. Later steps
/// overwrite earlier ones for the same name, and `PATH` is composed rather than overwritten. A
/// protected name offered by a profile or by `env` is refused, and a passed name the snapshot
/// doesn't hold contributes nothing.
pub fn compose(layers: &Layers<'_>) -> Result<BTreeMap<String, Composed>, EnvError> {
    let mut env: BTreeMap<String, Composed> = layers
        .baseline
        .iter()
        .map(|(name, value)| {
            (
                name.clone(),
                Composed {
                    value: value.clone(),
                    origin: Origin::Baseline,
                },
            )
        })
        .collect();
    env.insert(
        "PATH".to_owned(),
        Composed {
            value: Some(composed_path(
                layers.bash_dir,
                layers.grants.profiles,
                layers.home,
            )?),
            origin: Origin::Baseline,
        },
    );
    for granted in layers.grants.profiles {
        let origin = Origin::Profile(granted.name.to_owned());
        for name in &granted.profile.pass {
            refuse_if_protected(name)?;
            if granted.profile.set.contains_key(name) {
                continue;
            }
            if let Some(value) = layers.grants.session.get(name) {
                env.insert(
                    name.clone(),
                    Composed {
                        value: Some(value.clone()),
                        origin: origin.clone(),
                    },
                );
            }
        }
        for (name, value) in &granted.profile.set {
            refuse_if_protected(name)?;
            env.insert(
                name.clone(),
                Composed {
                    value: Some(value.clone()),
                    origin: origin.clone(),
                },
            );
        }
    }
    for (name, value) in layers.env {
        refuse_if_protected(name)?;
        let composed = match value {
            EnvValue::Literal(text) => Composed {
                value: Some(text.clone()),
                origin: Origin::Literal,
            },
            EnvValue::Secret(reference) => Composed {
                value: None,
                origin: Origin::Secret(reference.secret.clone()),
            },
        };
        env.insert(name.clone(), composed);
    }
    for (name, composed) in &env {
        if name.contains('\0') || composed.value.as_ref().is_some_and(|v| v.contains('\0')) {
            return Err(EnvError::Nul { name: name.clone() });
        }
    }
    Ok(env)
}

/// Builds the environment: the baseline, then the granted profiles, then the command's literal
/// `env`, then the parameter bindings, each `json` parameter's naming its file, and the run's own
/// bindings last, the version 2 ones among them, so nothing earlier can displace them. A literal or a profile name the registry protects is refused; one that names an
/// unprotected baseline variable, which is `LANG`, replaces it (`spec/environment/profiles.md`).
pub fn build(
    baseline: &Baseline<'_>,
    grants: &Grants<'_>,
    literals: &BTreeMap<String, String>,
    bound: &Bound,
) -> Result<BTreeMap<String, String>, EnvError> {
    let tmpdir = utf8(baseline.tmpdir, "TMPDIR")?;
    let tmpdir = if tmpdir.ends_with('/') {
        tmpdir
    } else {
        format!("{tmpdir}/")
    };
    let home = utf8(&baseline.user.home, "HOME")?;
    let mut base: BTreeMap<String, Option<String>> = BTreeMap::new();
    base.insert("HOME".to_owned(), Some(home.clone()));
    base.insert("USER".to_owned(), Some(baseline.user.name.clone()));
    base.insert("LOGNAME".to_owned(), Some(baseline.user.name.clone()));
    base.insert("TMPDIR".to_owned(), Some(tmpdir));
    base.insert("LANG".to_owned(), Some(LANG.to_owned()));
    let env_values: BTreeMap<String, EnvValue> = literals
        .iter()
        .map(|(name, value)| (name.clone(), EnvValue::Literal(value.clone())))
        .collect();
    let composed = compose(&Layers {
        baseline: &base,
        bash_dir: baseline.bash_dir,
        home: &home,
        grants: *grants,
        env: &env_values,
    })?;
    let mut env: BTreeMap<String, String> = composed
        .into_iter()
        .filter_map(|(name, composed)| composed.value.map(|value| (name, value)))
        .collect();
    for (name, input) in bound {
        let value = input.value.string_form();
        if value.contains('\0') {
            return Err(EnvError::Nul {
                name: binding_name(name),
            });
        }
        env.insert(binding_name(name), value);
    }
    let bindings = baseline.bindings;
    let version_2 = &bindings.version_2;
    if let Some(inputs) = &version_2.inputs {
        for (name, path) in &inputs.files {
            let variable = binding_name(name);
            let value = utf8(path, &variable)?;
            env.insert(variable, value);
        }
    }
    env.insert("OC_RUN_ID".to_owned(), bindings.run_id.clone());
    env.insert("OC_RESULT".to_owned(), utf8(&bindings.result, "OC_RESULT")?);
    env.insert(
        "OC_ARTIFACT_DIR".to_owned(),
        utf8(&bindings.artifact_dir, "OC_ARTIFACT_DIR")?,
    );
    env.insert(
        "OC_STATE_DIR".to_owned(),
        utf8(&bindings.state_dir, "OC_STATE_DIR")?,
    );
    if let Some(verify) = &bindings.verify {
        for (name, path) in [
            ("OC_VERIFY_RESULT", &verify.result),
            ("OC_VERIFY_ARTIFACT_DIR", &verify.artifact_dir),
            ("OC_VERIFY_CASE_DIR", &verify.case_dir),
        ] {
            env.insert(name.to_owned(), utf8(path, name)?);
        }
    }
    for (name, path) in [
        (
            "OC_INPUT_DIR",
            version_2.inputs.as_ref().map(|inputs| &inputs.dir),
        ),
        ("OC_FLOW_DIR", version_2.flow_dir.as_ref()),
        ("OC_READY", version_2.ready.as_ref()),
    ] {
        if let Some(path) = path {
            env.insert(name.to_owned(), utf8(path, name)?);
        }
    }
    if let Some(parent) = &version_2.parent_run_id {
        env.insert("OC_PARENT_RUN_ID".to_owned(), parent.clone());
    }
    for (name, value) in &env {
        if name.contains('\0') || value.contains('\0') {
            return Err(EnvError::Nul { name: name.clone() });
        }
    }
    Ok(env)
}

/// The check a composed environment passes immediately before the process starts
/// (`spec/environment/profiles.md`): no name the registry says nothing may set is present. It can
/// only fire on a defect upstream, and it is there so a defect stops the run rather than starting
/// a process with an injected startup control.
pub fn check_composed(env: &BTreeMap<String, String>) -> Result<(), EnvError> {
    for name in env.keys() {
        let entry =
            protected::protecting(name).map_err(|error| EnvError::Registry(error.to_string()))?;
        if entry.is_some_and(|entry| entry.owner == Owner::None) {
            return Err(EnvError::Protected { name: name.clone() });
        }
    }
    Ok(())
}

fn utf8(path: &Path, name: &str) -> Result<String, EnvError> {
    path.to_str()
        .map(str::to_owned)
        .ok_or_else(|| EnvError::PathNotUtf8 {
            name: name.to_owned(),
        })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::bind::{BoundInput, Value};

    fn fixture() -> (LoginUser, RunBindings) {
        (
            LoginUser {
                home: PathBuf::from("/Users/example"),
                name: "example".to_owned(),
            },
            RunBindings {
                run_id: "run_00000000000000000000000000".to_owned(),
                result: PathBuf::from("/support/runs/r/result.json"),
                artifact_dir: PathBuf::from("/support/runs/r/artifacts"),
                state_dir: PathBuf::from("/support/state/c"),
                verify: None,
                version_2: Version2Bindings::default(),
            },
        )
    }

    #[test]
    fn the_baseline_is_exactly_the_documented_variables() {
        let (user, bindings) = fixture();
        let baseline = Baseline {
            user: &user,
            tmpdir: Path::new("/support/runs/r/tmp"),
            bash_dir: Some(Path::new("/opt/overcoil/bash")),
            bindings: &bindings,
        };
        let mut bound = Bound::new();
        bound.insert(
            "word".to_owned(),
            BoundInput {
                value: Value::Text("hi".to_owned()),
                sensitive: false,
                defaulted: false,
            },
        );
        let env = build(&baseline, &Grants::none(), &BTreeMap::new(), &bound).unwrap();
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
                "OC_WORD",
                "PATH",
                "TMPDIR",
                "USER"
            ]
        );
        assert_eq!(env["TMPDIR"], "/support/runs/r/tmp/");
        assert_eq!(
            env["PATH"],
            "/opt/overcoil/bash:/usr/bin:/bin:/usr/sbin:/sbin"
        );
        assert_eq!(env["LANG"], LANG);
        assert_eq!(env["OC_WORD"], "hi");
    }

    /// A `path` input reaches the run as the value given, as the preview shows it: never expanded,
    /// made absolute or resolved, so a relative one is read against the working directory.
    #[test]
    fn a_path_input_binds_the_value_as_given() {
        let (user, bindings) = fixture();
        let baseline = Baseline {
            user: &user,
            tmpdir: Path::new("/support/runs/r/tmp"),
            bash_dir: None,
            bindings: &bindings,
        };
        let params = [overcoil_format::Parameter::Path {
            name: "notes".to_owned(),
            description: None,
            sensitive: None,
            default: None,
            must_exist: None,
            kind: None,
        }];
        for given in ["~/notes/../today.md", "reports/today.md", "$HOME/*.md"] {
            let supplied = BTreeMap::from([("notes".to_owned(), Value::Text(given.to_owned()))]);
            let bound = crate::bind::bind(&params, &supplied).unwrap();
            let env = build(&baseline, &Grants::none(), &BTreeMap::new(), &bound).unwrap();
            assert_eq!(env["OC_NOTES"], given);
        }
    }

    #[test]
    fn only_a_verifier_run_gets_the_verify_bindings_and_they_come_last() {
        let (user, mut bindings) = fixture();
        bindings.verify = Some(VerifyBindings {
            result: PathBuf::from("/support/runs/r/verify/result.json"),
            artifact_dir: PathBuf::from("/support/runs/r/verify/artifacts"),
            case_dir: PathBuf::from("/support/runs/r/verify/case"),
        });
        let baseline = Baseline {
            user: &user,
            tmpdir: Path::new("/support/runs/r/tmp"),
            bash_dir: None,
            bindings: &bindings,
        };
        // A parameter named like the binding can't displace it: the runtime sets it last.
        let mut bound = Bound::new();
        bound.insert(
            "verify_result".to_owned(),
            BoundInput {
                value: Value::Text("/elsewhere".to_owned()),
                sensitive: false,
                defaulted: false,
            },
        );
        let env = build(&baseline, &Grants::none(), &BTreeMap::new(), &bound).unwrap();
        assert_eq!(
            env["OC_VERIFY_RESULT"],
            "/support/runs/r/verify/result.json"
        );
        assert_eq!(
            env["OC_VERIFY_ARTIFACT_DIR"],
            "/support/runs/r/verify/artifacts"
        );
        assert_eq!(env["OC_VERIFY_CASE_DIR"], "/support/runs/r/verify/case");
        let (_, plain) = fixture();
        let baseline = Baseline {
            bindings: &plain,
            ..baseline
        };
        let env = build(&baseline, &Grants::none(), &BTreeMap::new(), &Bound::new()).unwrap();
        assert!(!env.keys().any(|name| name.starts_with("OC_VERIFY_")));
    }

    #[test]
    fn the_invocation_size_counts_every_process_string_with_its_terminator() {
        let mut env = BTreeMap::new();
        env.insert("A".to_owned(), "xy".to_owned());
        env.insert("LONGER".to_owned(), String::new());
        let argv = ["prog".to_owned(), String::new(), "-x".to_owned()];
        assert_eq!(invocation_size(&argv, &env), 5 + 1 + 3 + 5 + 8);
        assert_eq!(invocation_size(&[], &BTreeMap::new()), 0);
        assert_eq!(INVOCATION_LIMIT, 262_144);
    }

    #[test]
    fn literals_come_after_the_baseline_and_never_touch_it() {
        let (user, bindings) = fixture();
        let baseline = Baseline {
            user: &user,
            tmpdir: Path::new("/tmp/x/"),
            bash_dir: None,
            bindings: &bindings,
        };
        let mut literals = BTreeMap::new();
        literals.insert("TOKEN_KIND".to_owned(), "fake".to_owned());
        let env = build(&baseline, &Grants::none(), &literals, &Bound::new()).unwrap();
        assert_eq!(env["TOKEN_KIND"], "fake");
        assert_eq!(env["PATH"], "/usr/bin:/bin:/usr/sbin:/sbin");
        for protected in ["HOME", "PATH", "OC_RUN_ID", "OC_X", "BASH_ENV", "DYLD_X"] {
            let mut literals = BTreeMap::new();
            literals.insert(protected.to_owned(), "x".to_owned());
            assert_eq!(
                build(&baseline, &Grants::none(), &literals, &Bound::new()).unwrap_err(),
                EnvError::Protected {
                    name: protected.to_owned()
                }
            );
        }
        let mut literals = BTreeMap::new();
        literals.insert("LANG".to_owned(), "de_DE.UTF-8".to_owned());
        let env = build(&baseline, &Grants::none(), &literals, &Bound::new()).unwrap();
        assert_eq!(env["LANG"], "de_DE.UTF-8", "LANG is not protected");
        let mut literals = BTreeMap::new();
        literals.insert("A".to_owned(), "x\0y".to_owned());
        assert_eq!(
            build(&baseline, &Grants::none(), &literals, &Bound::new()).unwrap_err(),
            EnvError::Nul {
                name: "A".to_owned()
            }
        );
    }

    #[test]
    fn a_composed_environment_holding_a_name_nothing_may_set_is_refused() {
        let (user, bindings) = fixture();
        let baseline = Baseline {
            user: &user,
            tmpdir: Path::new("/tmp/x/"),
            bash_dir: Some(Path::new("/opt/overcoil/bash")),
            bindings: &bindings,
        };
        let mut env = build(&baseline, &Grants::none(), &BTreeMap::new(), &Bound::new()).unwrap();
        assert_eq!(
            check_composed(&env),
            Ok(()),
            "baseline-owned names are expected"
        );
        for name in [
            "BASH_ENV",
            "BASH_FUNC_ls%%",
            "SHELLOPTS",
            "DYLD_INSERT_LIBRARIES",
        ] {
            let mut hostile = env.clone();
            hostile.insert(name.to_owned(), "x".to_owned());
            assert_eq!(
                check_composed(&hostile),
                Err(EnvError::Protected {
                    name: name.to_owned()
                })
            );
        }
        env.insert("BASH_ENVIRONMENT".to_owned(), "x".to_owned());
        assert_eq!(check_composed(&env), Ok(()));
    }
}
