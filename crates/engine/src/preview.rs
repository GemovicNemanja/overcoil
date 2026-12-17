//! The preview: what a run would be, described from known state without starting a process,
//! opening a network connection, running a probe or reading a secret (`ARCHITECTURE.md` §5.2 and the
//! `run.preview` operation of `spec/protocol/operations.md`).
//!
//! The description carries the same facts preparation captures, computed by the same modules:
//! the working directory and path inputs from [`crate::paths`], the arguments and the executable
//! from [`crate::argv`], and the variables from the composition of [`crate::environment`]: the
//! baseline, the granted profiles and the command's `env`, with the `PATH` they compose. A fact
//! the preview can't establish is reported as unresolved, never guessed. A sensitive value
//! appears as a mask, and a secret value never appears at all.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use std::collections::BTreeSet;

use overcoil_format::{ArgvElement, Command, PathKind, Runner, v2};

use crate::argv::{self, ArgvError};
use crate::bash;
use crate::bind::{Bound, binding_name};
use crate::environment::{self, Grants, LANG, Layers, LoginUser, Origin};
use crate::locations::{self, Reach};
use crate::paths;

/// The facts the description reads: everything the baseline needs that exists before a run
/// does.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Facts<'a> {
    pub user: &'a LoginUser,
    /// The bundled Bash directory, when one is configured.
    pub bash_dir: Option<&'a Path>,
    /// The command's state directory, when the caller knows where it will be.
    pub state_dir: Option<&'a Path>,
    /// The login-session snapshot and the profiles the command lists, as they would be granted.
    pub grants: Grants<'a>,
    /// Where the description may read, from the runtime's latest Full Disk Access check.
    pub reach: &'a Reach,
}

/// One argument of the previewed argv.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Argument {
    Text(String),
    /// A sensitive input's string form, shown by its parameter's name.
    Masked {
        param: String,
    },
}

/// Where a previewed variable comes from.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Source {
    Baseline,
    Profile,
    Literal,
    Secret,
    Param,
}

/// A variable the run receives. A parameter's value and a secret's value never appear; a
/// baseline value appears when it exists before the run does.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Variable {
    pub name: String,
    pub source: Source,
    /// The profile a profile variable comes from.
    pub profile: Option<String>,
    /// The keychain slot a secret variable is filled from.
    pub slot: Option<String>,
    pub value: Option<String>,
}

/// A fact the preview couldn't establish without executing anything.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Fact {
    Cwd,
    Executable,
    PathInput,
    Secret,
    /// The file a version 2 command's `json` parameter reaches it through, which exists only
    /// once a run does.
    InputFile,
}

/// Why a fact stayed unresolved. `param` names the input at fault for a path input and for an
/// input file.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Unresolved {
    pub fact: Fact,
    pub param: Option<String>,
    pub reason: String,
}

/// The invocation as far as known state describes it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Description {
    pub runner: Runner,
    pub cwd: Option<PathBuf>,
    pub executable: Option<PathBuf>,
    pub argv: Vec<Argument>,
    /// Every variable the run receives, in name order.
    pub environment: Vec<Variable>,
    pub timeout_seconds: u32,
    pub unresolved: Vec<Unresolved>,
    /// The bytes the known arguments and variables take, counted as
    /// [`environment::invocation_size`] counts them. Secret values and the run's own bindings
    /// aren't known yet, so the spawn's own check can only find more.
    pub known_size: u64,
}

/// Why a preview couldn't describe the invocation at all.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PreviewError {
    /// The `argv` block references a parameter the bound inputs don't hold.
    Argv(ArgvError),
    /// Composition refused the environment: a protected name offered by a profile or by `env`,
    /// or an unreadable protected-name registry.
    Environment(environment::EnvError),
}

impl std::fmt::Display for PreviewError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Argv(error) => error.fmt(f),
            Self::Environment(error) => error.fmt(f),
        }
    }
}

impl std::error::Error for PreviewError {}

/// The reason every secret slot is unresolved in a preview.
pub const SECRET_REASON: &str = "A preview reads no secret slot.";

/// The reason a `json` parameter's file is unresolved in a preview.
pub const INPUT_FILE_REASON: &str = "The value reaches the command as a file in the run\u{2019}s input directory, which exists only once a run does.";

/// Describes the run the bound inputs would give. An `argv` block whose reference names no
/// bound parameter, which validation refuses before a file is valid, and an environment that
/// composition refuses are the failures.
pub fn describe(
    command: &Command,
    bound: &Bound,
    facts: &Facts<'_>,
) -> Result<Description, PreviewError> {
    describe_any(command, None, bound, facts)
}

/// Describes the run of a version 2 work command, read as version 1 writes its members
/// (`command`), with its declarations as written (`declarations`): a `json` parameter's value
/// reaches the command as a file that exists only once a run does, so each `argv` reference to
/// one is shown by its parameter's name, the file is an unresolved `InputFile` fact, the run's
/// `OC_INPUT_DIR` is named without a value, and the value is no part of the known size; a path
/// input outside its `within` is an unresolved `PathInput` fact.
pub fn describe_work(
    command: &Command,
    declarations: &[v2::Parameter],
    bound: &Bound,
    facts: &Facts<'_>,
) -> Result<Description, PreviewError> {
    describe_any(command, Some(declarations), bound, facts)
}

#[expect(
    clippy::too_many_lines,
    reason = "one description, fact by fact, in the order a preparation establishes them"
)]
fn describe_any(
    command: &Command,
    declarations: Option<&[v2::Parameter]>,
    bound: &Bound,
    facts: &Facts<'_>,
) -> Result<Description, PreviewError> {
    let frontmatter = &command.frontmatter;
    let mut unresolved = Vec::new();
    // The `json` parameters a version 2 command declares, whose values reach it as files.
    let files: BTreeSet<&str> = declarations
        .unwrap_or_default()
        .iter()
        .filter(|param| matches!(param, v2::Parameter::Json { .. }))
        .map(v2::Parameter::name)
        .collect();

    let cwd = match paths::resolve_cwd(&frontmatter.cwd, facts.user, facts.reach) {
        Ok(path) if !facts.reach.may_read(&path) => {
            unresolved.push(Unresolved {
                fact: Fact::Cwd,
                param: None,
                reason: protected_reason(&path, facts.reach),
            });
            None
        }
        Ok(path) if path.is_dir() => Some(path),
        Ok(path) => {
            unresolved.push(Unresolved {
                fact: Fact::Cwd,
                param: None,
                reason: format!("{} isn\u{2019}t a directory.", path.display()),
            });
            None
        }
        Err(error) => {
            unresolved.push(Unresolved {
                fact: Fact::Cwd,
                param: None,
                reason: format!("{error}."),
            });
            None
        }
    };

    let home = facts.user.home.to_string_lossy().into_owned();
    let path = environment::composed_path(facts.bash_dir, facts.grants.profiles, &home)
        .unwrap_or_default();
    let (executable, argv, strings) = match command.run.runner {
        Runner::Argv => {
            let arguments =
                argv::arguments(&command.run.argv, bound).map_err(PreviewError::Argv)?;
            let program_is_sensitive = matches!(
                command.run.argv.first(),
                Some(ArgvElement::Param(name)) if bound.get(name).is_some_and(|input| input.sensitive)
            );
            let executable = if program_is_sensitive {
                unresolved.push(Unresolved {
                    fact: Fact::Executable,
                    param: None,
                    reason: "The executable is a sensitive input, which a preview never shows."
                        .to_owned(),
                });
                None
            } else {
                match argv::find_executable(&arguments.program, &path, facts.reach) {
                    Ok(Some(found)) => Some(found),
                    Err(argv::Protected::Location(location)) => {
                        unresolved.push(Unresolved {
                            fact: Fact::Executable,
                            param: None,
                            reason: format!(
                                "Finding {} would look inside {}, which Overcoil reads only with Full Disk Access.",
                                arguments.program, location.location
                            ),
                        });
                        None
                    }
                    Err(argv::Protected::Unreadable(error)) => {
                        unresolved.push(Unresolved {
                            fact: Fact::Executable,
                            param: None,
                            reason: format!("{}.", capitalized(&error.to_string())),
                        });
                        None
                    }
                    Ok(None) => {
                        unresolved.push(Unresolved {
                            fact: Fact::Executable,
                            param: None,
                            reason: format!(
                                "{} isn\u{2019}t an executable file on the run\u{2019}s PATH.",
                                arguments.program
                            ),
                        });
                        None
                    }
                }
            };
            let argv: Vec<Argument> = command
                .run
                .argv
                .iter()
                .map(|element| match element {
                    ArgvElement::Literal(text) => Argument::Text(text.clone()),
                    ArgvElement::Param(name) if files.contains(name.as_str()) => Argument::Masked {
                        param: name.clone(),
                    },
                    ArgvElement::Param(name) => match bound.get(name) {
                        Some(input) if input.sensitive => Argument::Masked {
                            param: name.clone(),
                        },
                        Some(input) => Argument::Text(input.value.string_form()),
                        None => Argument::Masked {
                            param: name.clone(),
                        },
                    },
                })
                .collect();
            // A file's path is known only once a run is, so it counts for nothing here.
            let strings = command
                .run
                .argv
                .iter()
                .zip(std::iter::once(arguments.program).chain(arguments.args))
                .filter(|(element, _)| {
                    !matches!(element, ArgvElement::Param(name) if files.contains(name.as_str()))
                })
                .map(|(_, text)| text)
                .collect();
            (executable, argv, strings)
        }
        Runner::Bash => {
            // The invocation is `<bundled bash> --noprofile --norc <script file>`. The script file
            // exists only once a run does, like TMPDIR, so the description stops before it.
            let executable = match bash::executable(facts.bash_dir) {
                Ok(found) => Some(found),
                Err(error) => {
                    unresolved.push(Unresolved {
                        fact: Fact::Executable,
                        param: None,
                        reason: format!("{}.", capitalized(&error.to_string())),
                    });
                    None
                }
            };
            let mut strings: Vec<String> = Vec::new();
            if let Some(dir) = facts.bash_dir {
                strings.push(
                    dir.join(bash::EXECUTABLE_NAME)
                        .to_string_lossy()
                        .into_owned(),
                );
                strings.extend(bash::FLAGS.iter().map(|flag| (*flag).to_owned()));
            }
            let argv = strings.iter().cloned().map(Argument::Text).collect();
            (executable, argv, strings)
        }
    };

    let params = frontmatter.params.clone().unwrap_or_default();
    for param in params
        .iter()
        .filter(|param| paths::checks_file_system(param))
    {
        let Some(input) = bound.get(param.name()) else {
            continue;
        };
        let value = input.value.string_form();
        let resolved = match &cwd {
            Some(cwd) => paths::resolve_input(cwd, &value),
            None if Path::new(&value).is_absolute() => PathBuf::from(&value),
            None => {
                unresolved.push(Unresolved {
                    fact: Fact::PathInput,
                    param: Some(param.name().to_owned()),
                    reason: "A relative path can\u{2019}t be checked while cwd is unresolved."
                        .to_owned(),
                });
                continue;
            }
        };
        if !facts.reach.may_read(&resolved) {
            unresolved.push(Unresolved {
                fact: Fact::PathInput,
                param: Some(param.name().to_owned()),
                reason: "The path is in a protected location, which Overcoil reads only with Full Disk Access."
                    .to_owned(),
            });
            continue;
        }
        if let Err(constraint) = paths::check_input(param, &resolved, facts.reach) {
            let kind = match param {
                overcoil_format::Parameter::Path { kind, .. } => kind.unwrap_or(PathKind::Any),
                _ => PathKind::Any,
            };
            let reason = match constraint {
                "must_exist" => "The path doesn\u{2019}t exist.".to_owned(),
                _ => format!("The path isn\u{2019}t a {}.", kind.as_str()),
            };
            unresolved.push(Unresolved {
                fact: Fact::PathInput,
                param: Some(param.name().to_owned()),
                reason,
            });
        }
    }

    for name in &files {
        unresolved.push(Unresolved {
            fact: Fact::InputFile,
            param: Some((*name).to_owned()),
            reason: INPUT_FILE_REASON.to_owned(),
        });
    }
    if let Some(cwd) = &cwd {
        for param in declarations.unwrap_or_default() {
            if paths::check_within(
                std::slice::from_ref(param),
                bound,
                cwd,
                facts.user,
                facts.reach,
            )
            .is_err()
            {
                unresolved.push(Unresolved {
                    fact: Fact::PathInput,
                    param: Some(param.name().to_owned()),
                    reason: "The path lies under none of the folders its within names.".to_owned(),
                });
            }
        }
    }

    // The variables that exist before the run does carry their values; TMPDIR and the run's
    // own bindings are named without one.
    let mut baseline: BTreeMap<String, Option<String>> = BTreeMap::new();
    baseline.insert("HOME".to_owned(), Some(home.clone()));
    baseline.insert("USER".to_owned(), Some(facts.user.name.clone()));
    baseline.insert("LOGNAME".to_owned(), Some(facts.user.name.clone()));
    baseline.insert("TMPDIR".to_owned(), None);
    baseline.insert("LANG".to_owned(), Some(LANG.to_owned()));
    baseline.insert("OC_RUN_ID".to_owned(), None);
    baseline.insert("OC_RESULT".to_owned(), None);
    baseline.insert("OC_ARTIFACT_DIR".to_owned(), None);
    baseline.insert(
        "OC_STATE_DIR".to_owned(),
        facts
            .state_dir
            .map(|dir| dir.to_string_lossy().into_owned()),
    );
    if !files.is_empty() {
        baseline.insert("OC_INPUT_DIR".to_owned(), None);
    }
    let env = frontmatter.env.clone().unwrap_or_default();
    let composed = environment::compose(&Layers {
        baseline: &baseline,
        bash_dir: facts.bash_dir,
        home: &home,
        grants: facts.grants,
        env: &env,
    })
    .map_err(PreviewError::Environment)?;
    let mut environment = Vec::new();
    let mut known: BTreeMap<String, String> = BTreeMap::new();
    for (name, composed) in composed {
        if let Some(value) = &composed.value {
            known.insert(name.clone(), value.clone());
        }
        let (source, profile, slot) = match composed.origin {
            Origin::Baseline => (Source::Baseline, None, None),
            Origin::Profile(profile) => (Source::Profile, Some(profile), None),
            Origin::Literal => (Source::Literal, None, None),
            Origin::Secret(slot) => {
                unresolved.push(Unresolved {
                    fact: Fact::Secret,
                    param: None,
                    reason: SECRET_REASON.to_owned(),
                });
                (Source::Secret, None, Some(slot))
            }
        };
        environment.push(Variable {
            name,
            source,
            profile,
            slot,
            value: composed.value,
        });
    }
    for (name, input) in bound {
        let variable = binding_name(name);
        if !files.contains(name.as_str()) {
            known.insert(variable.clone(), input.value.string_form());
        }
        environment.push(Variable {
            name: variable,
            source: Source::Param,
            profile: None,
            slot: None,
            value: None,
        });
    }
    environment.sort_by(|a, b| a.name.cmp(&b.name));

    Ok(Description {
        runner: command.run.runner,
        cwd,
        executable,
        argv,
        environment,
        timeout_seconds: frontmatter.timeout_seconds.unwrap_or(60),
        unresolved,
        known_size: environment::invocation_size(&strings, &known),
    })
}

/// The sentence form of an error message, whose first letter is lowercase.
/// Why a working directory `reach` may not read stays unresolved: the location it is in, or the
/// registry that couldn't place it.
fn protected_reason(path: &Path, reach: &Reach) -> String {
    let Reach::Unprotected(protection) = reach else {
        return String::new();
    };
    match locations::place(path, protection) {
        Ok(placed) => format!(
            "{} is in {}, which Overcoil reads only with Full Disk Access.",
            path.display(),
            placed.location.map_or_else(
                || "a protected location".to_owned(),
                |location| location.location
            )
        ),
        Err(error) => format!("{}.", capitalized(&error.to_string())),
    }
}

fn capitalized(text: &str) -> String {
    let mut chars = text.chars();
    match chars.next() {
        Some(first) => first.to_uppercase().chain(chars).collect(),
        None => String::new(),
    }
}

#[cfg(test)]
mod tests {
    use std::fs;
    use std::os::unix::fs::PermissionsExt;

    use overcoil_format::parse;

    use super::*;
    use crate::bind::{self, Value};

    fn scratch(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "overcoil-engine-preview-{name}-{}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        fs::canonicalize(dir).unwrap()
    }

    fn parse_command(text: &str) -> Command {
        let parsed = parse(text.as_bytes());
        assert!(parsed.diagnostics.is_empty(), "{:?}", parsed.diagnostics);
        parsed.command.unwrap()
    }

    fn user(home: &Path) -> LoginUser {
        LoginUser {
            home: home.to_path_buf(),
            name: "example".to_owned(),
        }
    }

    fn names(description: &Description) -> Vec<&str> {
        description
            .environment
            .iter()
            .map(|v| v.name.as_str())
            .collect()
    }

    /// A work command's `json` input reaches it as a file that exists only once a run does: its
    /// `argv` reference is masked by its parameter, the file is unresolved, `OC_INPUT_DIR` is
    /// named with no value and the value counts for nothing; a path outside `within` is an
    /// unresolved path input.
    #[test]
    fn a_work_commands_json_input_is_a_file_no_preview_has() {
        let home = scratch("work");
        let inside = home.join("inside");
        fs::create_dir_all(&inside).unwrap();
        let viewed = format!(
            "---\novercoil: 1\nid: \"4b3a2c1d-0e9f-4a8b-9c7d-6e5f4a3b2c1e\"\nname: work\ntitle: Work\nrisk: low\ncwd: {}\nparams:\n  - {{name: shape, type: text}}\n  - {{name: place, type: path}}\n---\n\n# Work\n\n## Run\n\n```argv\n[\"/usr/bin/env\", {{\"param\": \"shape\"}}, {{\"param\": \"place\"}}]\n```\n",
            home.display()
        );
        let command = parse_command(&viewed);
        let written = format!(
            "---\novercoil: 2\nid: \"4b3a2c1d-0e9f-4a8b-9c7d-6e5f4a3b2c1e\"\nname: work\ntitle: Work\nrisk: low\ncwd: {}\nparams:\n  - {{name: shape, type: json, schema: {{type: object}}}}\n  - {{name: place, type: path, within: ['{}']}}\n---\n\n# Work\n\n## Run\n\n```argv\n[\"/usr/bin/env\", {{\"param\": \"shape\"}}, {{\"param\": \"place\"}}]\n```\n",
            home.display(),
            inside.display()
        );
        let Some(overcoil_format::Document::V2(version_2)) =
            overcoil_format::parse_document(written.as_bytes()).document
        else {
            panic!("the work command is valid");
        };
        let declarations = version_2.frontmatter.params.clone().unwrap();
        let large = serde_json::json!({"pad": "x".repeat(100_000)});
        let mut bound = Bound::new();
        bound.insert(
            "shape".to_owned(),
            bind::BoundInput {
                value: Value::Json(large),
                sensitive: false,
                defaulted: false,
            },
        );
        bound.insert(
            "place".to_owned(),
            bind::BoundInput {
                value: Value::Text(home.to_string_lossy().into_owned()),
                sensitive: false,
                defaulted: false,
            },
        );
        let user = user(&home);
        let description = describe_work(
            &command,
            &declarations,
            &bound,
            &Facts {
                user: &user,
                bash_dir: None,
                state_dir: None,
                grants: Grants::none(),
                reach: &Reach::Everywhere,
            },
        )
        .unwrap();
        assert_eq!(
            description.argv,
            vec![
                Argument::Text("/usr/bin/env".to_owned()),
                Argument::Masked {
                    param: "shape".to_owned()
                },
                Argument::Text(home.to_string_lossy().into_owned()),
            ]
        );
        let facts: Vec<(Fact, Option<&str>)> = description
            .unresolved
            .iter()
            .map(|fact| (fact.fact, fact.param.as_deref()))
            .collect();
        assert_eq!(
            facts,
            [
                (Fact::InputFile, Some("shape")),
                (Fact::PathInput, Some("place"))
            ]
        );
        let input_dir = description
            .environment
            .iter()
            .find(|variable| variable.name == "OC_INPUT_DIR")
            .unwrap();
        assert_eq!(
            (input_dir.source, &input_dir.value),
            (Source::Baseline, &None)
        );
        assert!(names(&description).contains(&"OC_SHAPE"));
        assert!(
            description.known_size < 100_000,
            "{}",
            description.known_size
        );
        // The same command described as version 1 writes it names no input directory.
        let plain = describe(
            &command,
            &bound,
            &Facts {
                user: &user,
                bash_dir: None,
                state_dir: None,
                grants: Grants::none(),
                reach: &Reach::Everywhere,
            },
        )
        .unwrap();
        assert!(!names(&plain).contains(&"OC_INPUT_DIR"));
    }

    #[test]
    fn an_argv_command_is_described_with_its_sensitive_input_masked() {
        let home = scratch("argv");
        let text = format!(
            "---\novercoil: 1\nid: \"4b3a2c1d-0e9f-4a8b-9c7d-6e5f4a3b2c1d\"\nname: masked\ntitle: Masked\nrisk: low\ncwd: {}\nenv:\n  MODE: quiet\n  TOKEN: {{secret: fake_slot}}\nparams:\n  - name: word\n    type: text\n    default: hello\n  - name: token\n    type: text\n    sensitive: true\n---\n\n# Masked\n\n## Run\n\n```argv\n[\"/usr/bin/env\", \"-i\", {{\"param\": \"word\"}}, {{\"param\": \"token\"}}]\n```\n",
            home.display()
        );
        let command = parse_command(&text);
        let mut supplied = BTreeMap::new();
        supplied.insert(
            "token".to_owned(),
            Value::Text("fake-token-value".to_owned()),
        );
        let bound = bind::bind(
            &command.frontmatter.params.clone().unwrap_or_default(),
            &supplied,
        )
        .unwrap();
        let user = user(&home);
        let state = home.join("state");
        let description = describe(
            &command,
            &bound,
            &Facts {
                user: &user,
                bash_dir: None,
                state_dir: Some(&state),
                grants: Grants::none(),
                reach: &Reach::Everywhere,
            },
        )
        .unwrap();
        assert_eq!(description.runner, Runner::Argv);
        assert_eq!(description.cwd.as_deref(), Some(home.as_path()));
        assert_eq!(
            description.executable.as_deref(),
            Some(Path::new("/usr/bin/env"))
        );
        assert_eq!(
            description.argv,
            vec![
                Argument::Text("/usr/bin/env".to_owned()),
                Argument::Text("-i".to_owned()),
                Argument::Text("hello".to_owned()),
                Argument::Masked {
                    param: "token".to_owned()
                },
            ]
        );
        assert_eq!(
            names(&description),
            [
                "HOME",
                "LANG",
                "LOGNAME",
                "MODE",
                "OC_ARTIFACT_DIR",
                "OC_RESULT",
                "OC_RUN_ID",
                "OC_STATE_DIR",
                "OC_TOKEN",
                "OC_WORD",
                "PATH",
                "TMPDIR",
                "TOKEN",
                "USER"
            ]
        );
        let by_name = |name: &str| {
            description
                .environment
                .iter()
                .find(|v| v.name == name)
                .unwrap()
        };
        assert_eq!(
            by_name("HOME").value.as_deref(),
            Some(home.to_str().unwrap())
        );
        assert_eq!(
            by_name("PATH").value.as_deref(),
            Some("/usr/bin:/bin:/usr/sbin:/sbin")
        );
        assert_eq!(by_name("TMPDIR").value, None);
        assert_eq!(
            by_name("OC_STATE_DIR").value.as_deref(),
            Some(state.to_str().unwrap())
        );
        assert_eq!(by_name("MODE").source, Source::Literal);
        assert_eq!(by_name("MODE").value.as_deref(), Some("quiet"));
        assert_eq!(by_name("TOKEN").source, Source::Secret);
        assert_eq!(by_name("TOKEN").slot.as_deref(), Some("fake_slot"));
        assert_eq!(by_name("TOKEN").value, None);
        assert_eq!(by_name("OC_TOKEN").source, Source::Param);
        assert_eq!(by_name("OC_TOKEN").value, None);
        assert_eq!(
            description.unresolved,
            vec![Unresolved {
                fact: Fact::Secret,
                param: None,
                reason: SECRET_REASON.to_owned()
            }]
        );
        assert_eq!(description.timeout_seconds, 60);
        let rendered = format!("{description:?}");
        assert!(
            !rendered.contains("fake-token-value"),
            "the sensitive value is in no part of the description"
        );
        assert!(description.known_size > 0);
        fs::remove_dir_all(&home).unwrap();
    }

    #[test]
    fn granted_profiles_extend_the_path_the_executable_is_found_on_and_name_their_variables() {
        let home = scratch("profiles");
        let tools = home.join("tools");
        fs::create_dir_all(&tools).unwrap();
        fs::write(tools.join("greet"), "#!/bin/sh\n").unwrap();
        fs::set_permissions(tools.join("greet"), fs::Permissions::from_mode(0o755)).unwrap();
        let text = format!(
            "---\novercoil: 1\nid: \"4b3a2c1d-0e9f-4a8b-9c7d-6e5f4a3b2c1e\"\nname: greet\ntitle: Greet\nrisk: low\ncwd: {}\nprofiles:\n  - mine\nenv:\n  MODE: quiet\n---\n\n# Greet\n\n## Run\n\n```argv\n[\"greet\"]\n```\n",
            home.display()
        );
        let command = parse_command(&text);
        let mut mine = crate::profile::Profile::empty();
        mine.path_prepend = vec!["~/tools".to_owned()];
        mine.pass = vec!["SESSION_ONLY".to_owned(), "NOT_IN_SESSION".to_owned()];
        mine.set.insert("MODE".to_owned(), "loud".to_owned());
        mine.set.insert("GREETING".to_owned(), "hi".to_owned());
        let mut session = BTreeMap::new();
        session.insert("SESSION_ONLY".to_owned(), "from-session".to_owned());
        session.insert("UNDECLARED".to_owned(), "never-shown".to_owned());
        let granted = [environment::Granted {
            name: "mine",
            profile: &mine,
        }];
        let user = user(&home);
        let description = describe(
            &command,
            &Bound::new(),
            &Facts {
                user: &user,
                bash_dir: None,
                state_dir: None,
                grants: Grants {
                    session: &session,
                    profiles: &granted,
                },
                reach: &Reach::Everywhere,
            },
        )
        .unwrap();
        assert_eq!(description.executable, Some(tools.join("greet")));
        let find = |name: &str| {
            description
                .environment
                .iter()
                .find(|v| v.name == name)
                .cloned()
                .unwrap()
        };
        assert_eq!(
            find("PATH").value,
            Some(format!("{}:/usr/bin:/bin:/usr/sbin:/sbin", tools.display()))
        );
        assert_eq!(find("PATH").source, Source::Baseline);
        let greeting = find("GREETING");
        assert_eq!(greeting.source, Source::Profile);
        assert_eq!(greeting.profile.as_deref(), Some("mine"));
        assert_eq!(greeting.value.as_deref(), Some("hi"));
        assert_eq!(find("SESSION_ONLY").value.as_deref(), Some("from-session"));
        let mode = find("MODE");
        assert_eq!(
            mode.source,
            Source::Literal,
            "the command's env beats a profile"
        );
        assert_eq!(mode.value.as_deref(), Some("quiet"));
        assert!(!names(&description).contains(&"NOT_IN_SESSION"));
        assert!(!names(&description).contains(&"UNDECLARED"));
    }

    #[test]
    fn unresolved_facts_are_reported_instead_of_guessed() {
        let home = scratch("unresolved");
        let text = "---\novercoil: 1\nid: \"4b3a2c1d-0e9f-4a8b-9c7d-6e5f4a3b2c1d\"\nname: facts\ntitle: Facts\nrisk: low\ncwd:\n  workspace: home\n  path: missing\nparams:\n  - name: report\n    type: path\n    kind: file\n  - name: out\n    type: path\n    must_exist: true\n  - name: free\n    type: path\n---\n\n# Facts\n\n## Run\n\n```argv\n[\"no-such-tool-anywhere\", {\"param\": \"report\"}]\n```\n";
        let command = parse_command(text);
        let file = home.join("file");
        fs::write(&file, "x").unwrap();
        let mut supplied = BTreeMap::new();
        supplied.insert("report".to_owned(), Value::Text("rel/report".to_owned()));
        supplied.insert(
            "out".to_owned(),
            Value::Text(home.join("nowhere").to_string_lossy().into_owned()),
        );
        supplied.insert("free".to_owned(), Value::Text("anything".to_owned()));
        let bound = bind::bind(
            &command.frontmatter.params.clone().unwrap_or_default(),
            &supplied,
        )
        .unwrap();
        let user = user(&home);
        let description = describe(
            &command,
            &bound,
            &Facts {
                user: &user,
                bash_dir: None,
                state_dir: None,
                grants: Grants::none(),
                reach: &Reach::Everywhere,
            },
        )
        .unwrap();
        assert_eq!(description.cwd, None);
        assert_eq!(description.executable, None);
        let facts: Vec<(Fact, Option<&str>)> = description
            .unresolved
            .iter()
            .map(|u| (u.fact, u.param.as_deref()))
            .collect();
        assert_eq!(
            facts,
            [
                (Fact::Cwd, None),
                (Fact::Executable, None),
                (Fact::PathInput, Some("report")),
                (Fact::PathInput, Some("out")),
            ]
        );
        assert!(
            description.unresolved[0]
                .reason
                .ends_with("isn\u{2019}t a directory.")
        );
        assert_eq!(
            description.unresolved[3].reason,
            "The path doesn\u{2019}t exist."
        );

        // With a directory that exists, a relative input is checked against it.
        let text = text.replace("  path: missing\n", "  path: \".\"\n");
        let command = parse_command(&text);
        supplied.insert("report".to_owned(), Value::Text("file".to_owned()));
        supplied.insert("out".to_owned(), Value::Text(".".to_owned()));
        let bound = bind::bind(
            &command.frontmatter.params.clone().unwrap_or_default(),
            &supplied,
        )
        .unwrap();
        let description = describe(
            &command,
            &bound,
            &Facts {
                user: &user,
                bash_dir: None,
                state_dir: None,
                grants: Grants::none(),
                reach: &Reach::Everywhere,
            },
        )
        .unwrap();
        assert_eq!(description.cwd.as_deref(), Some(home.as_path()));
        assert_eq!(
            description
                .unresolved
                .iter()
                .map(|u| u.fact)
                .collect::<Vec<_>>(),
            [Fact::Executable]
        );
        // A relative path input is checked against the working directory, and its argument is
        // the value as given, never resolved, as the run's `OC_REPORT` is.
        assert_eq!(description.argv[1..], [Argument::Text("file".to_owned())]);
        let report = description
            .environment
            .iter()
            .find(|variable| variable.name == "OC_REPORT")
            .unwrap();
        assert_eq!(report.source, Source::Param);
        supplied.insert("report".to_owned(), Value::Text(".".to_owned()));
        let bound = bind::bind(
            &command.frontmatter.params.clone().unwrap_or_default(),
            &supplied,
        )
        .unwrap();
        let description = describe(
            &command,
            &bound,
            &Facts {
                user: &user,
                bash_dir: None,
                state_dir: None,
                grants: Grants::none(),
                reach: &Reach::Everywhere,
            },
        )
        .unwrap();
        assert_eq!(
            description.unresolved[1].reason,
            "The path isn\u{2019}t a file."
        );
        fs::remove_dir_all(&home).unwrap();
    }

    #[test]
    fn a_bash_command_names_the_bundled_bash_or_its_absence() {
        let home = scratch("bash");
        let text = format!(
            "---\novercoil: 1\nid: \"4b3a2c1d-0e9f-4a8b-9c7d-6e5f4a3b2c1d\"\nname: script\ntitle: Script\nrisk: low\ncwd: {}\ntimeout_seconds: 5\n---\n\n# Script\n\n## Run\n\n```bash\nprintf 'hi\\n'\n```\n",
            home.display()
        );
        let command = parse_command(&text);
        let user = user(&home);
        let bound = Bound::new();
        let absent = describe(
            &command,
            &bound,
            &Facts {
                user: &user,
                bash_dir: None,
                state_dir: None,
                grants: Grants::none(),
                reach: &Reach::Everywhere,
            },
        )
        .unwrap();
        assert_eq!(absent.runner, Runner::Bash);
        assert_eq!(absent.executable, None);
        assert!(absent.argv.is_empty());
        assert_eq!(absent.timeout_seconds, 5);
        assert_eq!(absent.unresolved[0].fact, Fact::Executable);
        assert_eq!(
            absent.unresolved[0].reason,
            "No bundled Bash directory is configured."
        );

        let bash_dir = home.join("bashdir");
        fs::create_dir_all(&bash_dir).unwrap();
        let bash = bash_dir.join("bash");
        let missing = describe(
            &command,
            &bound,
            &Facts {
                user: &user,
                bash_dir: Some(&bash_dir),
                state_dir: None,
                grants: Grants::none(),
                reach: &Reach::Everywhere,
            },
        )
        .unwrap();
        assert_eq!(missing.executable, None);
        assert_eq!(
            missing.unresolved[0].reason,
            format!("{} isn\u{2019}t an executable file.", bash.display())
        );

        fs::write(&bash, "#!/bin/sh\n").unwrap();
        fs::set_permissions(&bash, fs::Permissions::from_mode(0o700)).unwrap();
        let present = describe(
            &command,
            &bound,
            &Facts {
                user: &user,
                bash_dir: Some(&bash_dir),
                state_dir: None,
                grants: Grants::none(),
                reach: &Reach::Everywhere,
            },
        )
        .unwrap();
        assert_eq!(present.executable.as_deref(), Some(bash.as_path()));
        assert_eq!(
            present.argv,
            [bash.to_str().unwrap(), "--noprofile", "--norc"]
                .map(|text| Argument::Text(text.to_owned()))
                .to_vec()
        );
        assert!(present.unresolved.is_empty());
        assert!(
            present
                .environment
                .iter()
                .find(|v| v.name == "PATH")
                .unwrap()
                .value
                .as_deref()
                .unwrap()
                .starts_with(bash_dir.to_str().unwrap())
        );
        fs::remove_dir_all(&home).unwrap();
    }

    #[test]
    fn without_the_grant_nothing_inside_a_protected_location_is_read() {
        let home = scratch("protected");
        fs::create_dir_all(home.join("Documents/reports")).unwrap();
        fs::write(home.join("Documents/tool"), "#!/bin/sh\n").unwrap();
        fs::set_permissions(
            home.join("Documents/tool"),
            fs::Permissions::from_mode(0o700),
        )
        .unwrap();
        // Nobody may look inside, so a fact established there would have failed to read.
        fs::set_permissions(home.join("Documents"), fs::Permissions::from_mode(0o000)).unwrap();
        let text = format!(
            "---\novercoil: 1\nid: \"4b3a2c1d-0e9f-4a8b-9c7d-6e5f4a3b2c1d\"\nname: protected\ntitle: Protected\nrisk: low\ncwd:\n  workspace: home\n  path: Documents/reports\nparams:\n  - name: notes\n    type: path\n    must_exist: true\n---\n\n# Protected\n\n## Run\n\n```argv\n[\"{}\", {{\"param\": \"notes\"}}]\n```\n",
            home.join("Documents/tool").display()
        );
        let command = parse_command(&text);
        let mut supplied = BTreeMap::new();
        supplied.insert(
            "notes".to_owned(),
            Value::Text(
                home.join("Documents/notes.txt")
                    .to_string_lossy()
                    .into_owned(),
            ),
        );
        let bound = bind::bind(
            &command.frontmatter.params.clone().unwrap_or_default(),
            &supplied,
        )
        .unwrap();
        let user = user(&home);
        let reach = Reach::unprotected(&home);
        let description = describe(
            &command,
            &bound,
            &Facts {
                user: &user,
                bash_dir: None,
                state_dir: None,
                grants: Grants::none(),
                reach: &reach,
            },
        )
        .unwrap();
        fs::set_permissions(home.join("Documents"), fs::Permissions::from_mode(0o700)).unwrap();
        let facts: Vec<(Fact, Option<&str>)> = description
            .unresolved
            .iter()
            .map(|unresolved| (unresolved.fact, unresolved.param.as_deref()))
            .collect();
        assert_eq!(
            facts,
            [
                (Fact::Cwd, None),
                (Fact::Executable, None),
                (Fact::PathInput, Some("notes")),
            ]
        );
        assert!(description.unresolved[0].reason.contains("documents"));
        assert!(description.unresolved[1].reason.contains("documents"));
        assert!(
            !description.unresolved[2].reason.contains("notes.txt"),
            "a reason never echoes a value"
        );
        assert_eq!(description.cwd, None);
        assert_eq!(description.executable, None);
        fs::remove_dir_all(&home).unwrap();
    }

    #[test]
    fn without_the_grant_nothing_inside_an_added_folder_is_read() {
        let home = scratch("added");
        let clients = home.join("work/clients");
        fs::create_dir_all(clients.join("reports")).unwrap();
        fs::write(clients.join("tool"), "#!/bin/sh\n").unwrap();
        fs::set_permissions(clients.join("tool"), fs::Permissions::from_mode(0o700)).unwrap();
        fs::set_permissions(&clients, fs::Permissions::from_mode(0o000)).unwrap();
        let text = format!(
            "---\novercoil: 1\nid: \"4b3a2c1d-0e9f-4a8b-9c7d-6e5f4a3b2c1d\"\nname: added\ntitle: Added\nrisk: low\ncwd:\n  workspace: home\n  path: work/clients/reports\nparams:\n  - name: notes\n    type: path\n    must_exist: true\n---\n\n# Added\n\n## Run\n\n```argv\n[\"{}\", {{\"param\": \"notes\"}}]\n```\n",
            clients.join("tool").display()
        );
        let command = parse_command(&text);
        let mut supplied = BTreeMap::new();
        supplied.insert(
            "notes".to_owned(),
            Value::Text(clients.join("notes.txt").to_string_lossy().into_owned()),
        );
        let bound = bind::bind(
            &command.frontmatter.params.clone().unwrap_or_default(),
            &supplied,
        )
        .unwrap();
        let user = user(&home);
        let reach = Reach::Unprotected(locations::Protection::with_added(
            &home,
            &["~/work/clients".to_owned()],
        ));
        let description = describe(
            &command,
            &bound,
            &Facts {
                user: &user,
                bash_dir: None,
                state_dir: None,
                grants: Grants::none(),
                reach: &reach,
            },
        )
        .unwrap();
        fs::set_permissions(&clients, fs::Permissions::from_mode(0o700)).unwrap();
        let facts: Vec<(Fact, Option<&str>)> = description
            .unresolved
            .iter()
            .map(|unresolved| (unresolved.fact, unresolved.param.as_deref()))
            .collect();
        assert_eq!(
            facts,
            [
                (Fact::Cwd, None),
                (Fact::Executable, None),
                (Fact::PathInput, Some("notes")),
            ]
        );
        assert!(description.unresolved[0].reason.contains("~/work/clients"));
        assert!(description.unresolved[1].reason.contains("~/work/clients"));
        fs::remove_dir_all(&home).unwrap();
    }
}
