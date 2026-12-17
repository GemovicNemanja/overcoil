//! The agent CLI recipes of `spec/environment/recipes.json` and the findings and `doctor` checks
//! of `spec/environment/checks.json`, read from the registries themselves.
//!
//! Both files are embedded, never copied into constants, so a recipe or a flag added there is
//! known here without a code change. A registry that doesn't parse is an error on every lookup,
//! and callers report it rather than scanning or probing with nothing. A variant, an entry with
//! `variant_of`, is resolved here against the entry it names, so every caller sees whole recipes.
//!
//! A recipe is knowledge about another program's command line. Nothing here runs a model or
//! wraps, intercepts or rewrites what an agent CLI does.

use std::sync::OnceLock;

use serde::Deserialize;
use serde_json::{Map, Value};

const RECIPES_JSON: &str = include_str!("../../../spec/environment/recipes.json");
const CHECKS_JSON: &str = include_str!("../../../spec/environment/checks.json");

/// One recipe.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Recipe {
    pub name: String,
    pub title: String,
    /// The recipe this one is a variant of, which shares its program.
    #[serde(default)]
    pub variant_of: Option<String>,
    /// The name a script calls the program by.
    pub executable: String,
    /// The subcommand that makes the CLI non-interactive, when it has one.
    pub subcommand: Option<String>,
    /// The profile a command must name to find the program.
    pub profile: String,
    pub tested_versions: Vec<String>,
    pub version: VersionProbe,
    pub sign_in: SignIn,
    pub required_flags: Vec<FlagGroup>,
    pub prompting_flags: Vec<NotedFlag>,
    /// Flags that turn off the permission checks or the sandbox the agent's tools run under.
    pub unrestricted_flags: Vec<NotedFlag>,
    /// Flags that name a file, a directory or a URL the CLI loads instructions or configuration
    /// from when the run starts.
    pub external_file_flags: Vec<NotedFlag>,
    /// Whether a prompt that starts with a slash command reads its instructions from a file.
    pub slash_commands: Option<SlashCommands>,
    /// The instruction files the CLI finds by itself, and the flags that stop it reading them.
    pub instruction_files: InstructionFiles,
    /// The variable that names the shell the CLI runs the agent's commands in, when an
    /// invocation of this recipe must set it.
    pub agent_shell: Option<AgentShell>,
    pub output: Output,
    pub limits: Limits,
}

/// Which output stream a probe or a result reads.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Stream {
    Stdout,
    File,
}

/// How the installed version is asked for and read.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct VersionProbe {
    pub argv: Vec<String>,
    /// Matched against one line of the stream; its `version` group is the version.
    pub pattern: String,
    pub stream: Stream,
}

/// How sign-in is arranged beforehand, and the probe that reports whether it was.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SignIn {
    pub methods: Vec<String>,
    pub subscription: String,
    pub api_key: String,
    pub probe: SignInProbe,
}

/// The sign-in probe: either JSON pointers into the stream's one JSON object, or patterns over
/// its lines.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SignInProbe {
    pub argv: Vec<String>,
    pub stream: Stream,
    #[serde(default)]
    pub signed_in_pointer: Option<String>,
    #[serde(default)]
    pub method_pointer: Option<String>,
    #[serde(default)]
    pub signed_in_pattern: Option<String>,
    #[serde(default)]
    pub method_pattern: Option<String>,
}

/// A required group: satisfied when any one alternative is present.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct FlagGroup {
    /// The group's id, which names the finding an unsatisfied group produces in `checks.json`.
    pub id: String,
    pub why: String,
    pub any_of: Vec<Alternative>,
}

/// One alternative of a required group: a flag, with the values it must carry when `values` is
/// a list, or a subcommand.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Alternative {
    #[serde(default)]
    pub flag: Option<String>,
    #[serde(default)]
    pub values: Option<Vec<String>>,
    #[serde(default)]
    pub subcommand: Option<String>,
}

/// A flag whose presence is a finding, with the values that make it so when `values` is a
/// list: a prompting, an unrestricted or an external-file flag.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct NotedFlag {
    pub flag: String,
    pub values: Option<Vec<String>>,
    pub why: String,
}

/// A CLI that reads a slash command's instructions from a file when a prompt starts with one.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SlashCommands {
    pub why: String,
}

/// The instruction files a CLI finds by itself when the run starts.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct InstructionFiles {
    /// The file name, such as `CLAUDE.md`.
    pub name: String,
    /// Where the CLI looks, as the words that follow "the files" in a sentence about it.
    pub r#where: String,
    /// The flags, any one of which stops the CLI reading them.
    pub off: Vec<Alternative>,
    pub why: String,
}

/// The variable an invocation sets to name the shell the agent's commands run in.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AgentShell {
    pub variable: String,
    pub why: String,
}

/// Where the result goes.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Output {
    pub stream: Stream,
    /// The flag that names the result file, for a recipe whose result is a file.
    pub flag: Option<String>,
    pub shape: String,
    pub routine_json_pointer: Option<String>,
    pub routine_json_is_string: bool,
    pub process_outcome_pointer: Option<String>,
}

/// The bounds a recipe states.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Limits {
    pub turns: Limit,
    pub time: Limit,
}

/// One bound: the flag the CLI offers, if any, and what kind of bound it is.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Limit {
    pub flag: Option<String>,
    pub kind: String,
    pub note: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RecipeRegistry {
    #[serde(rename = "description")]
    _description: String,
    recipes: Vec<Map<String, Value>>,
}

/// The members of a variant's base with the variant's own over them: each member it states
/// replaces the base's, except `required_flags`, each of whose groups replaces, in order, the
/// base's groups with the same `id`, leaving the base's others where they are.
fn resolve(
    variant: &Map<String, Value>,
    base: &Map<String, Value>,
) -> Result<Map<String, Value>, String> {
    let mut resolved = base.clone();
    for (key, value) in variant {
        if key != "required_flags" {
            resolved.insert(key.clone(), value.clone());
            continue;
        }
        let Some(Value::Array(groups)) = resolved.get_mut("required_flags") else {
            return Err("its base has no required_flags".to_owned());
        };
        let own = value
            .as_array()
            .ok_or_else(|| "its required_flags is not a list".to_owned())?;
        let mut replaced: Vec<&str> = Vec::new();
        for group in own {
            let id = group
                .get("id")
                .and_then(Value::as_str)
                .ok_or_else(|| "a group of its required_flags has no id".to_owned())?;
            let seen = replaced.iter().filter(|earlier| **earlier == id).count();
            let slot = groups
                .iter()
                .enumerate()
                .filter(|(_, base)| base.get("id").and_then(Value::as_str) == Some(id))
                .map(|(index, _)| index)
                .nth(seen)
                .ok_or_else(|| format!("its base has no group {id} for it to replace"))?;
            if let Some(target) = groups.get_mut(slot) {
                *target = group.clone();
            }
            replaced.push(id);
        }
    }
    Ok(resolved)
}

/// The registry's entries as whole recipes, each variant resolved against its base, which is an
/// entry of its own and no variant.
fn read_registry(text: &str) -> Result<Vec<Recipe>, RegistryError> {
    let error = |message: String| RegistryError(format!("recipes.json: {message}"));
    let registry: RecipeRegistry = serde_json::from_str(text).map_err(|e| error(e.to_string()))?;
    let name_of = |entry: &Map<String, Value>| {
        entry
            .get("name")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_owned()
    };
    let mut recipes = Vec::new();
    for entry in &registry.recipes {
        let resolved = match entry.get("variant_of") {
            None | Some(Value::Null) => entry.clone(),
            Some(base) => {
                let base = base.as_str().unwrap_or_default();
                let found = registry
                    .recipes
                    .iter()
                    .find(|other| name_of(other) == base && other.get("variant_of").is_none())
                    .ok_or_else(|| {
                        error(format!(
                            "{} is a variant of {base}, which is no recipe of its own",
                            name_of(entry)
                        ))
                    })?;
                resolve(entry, found)
                    .map_err(|message| error(format!("{}: {message}", name_of(entry))))?
            }
        };
        let recipe: Recipe = serde_json::from_value(Value::Object(resolved))
            .map_err(|e| error(format!("{}: {e}", name_of(entry))))?;
        recipes.push(recipe);
    }
    Ok(recipes)
}

/// One finding `check` may report.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct FindingEntry {
    pub code: String,
    pub severity: String,
    /// The JSON Pointer every such finding carries, or null when it varies or there is none.
    pub field: Option<String>,
    /// The required group whose absence produces this finding.
    #[serde(default)]
    pub group: Option<String>,
    pub reports: String,
}

/// Whether a `doctor` check starts a process.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CheckKind {
    Passive,
    Probe,
}

/// One `doctor` check this area names.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DoctorEntry {
    pub check: String,
    pub kind: CheckKind,
    #[serde(default)]
    pub runs: Option<String>,
    pub reports: String,
}

/// `checks.json`.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Checks {
    #[serde(rename = "description")]
    _description: String,
    pub findings: Vec<FindingEntry>,
    pub doctor: Vec<DoctorEntry>,
}

impl Checks {
    /// The finding with this code.
    pub fn finding(&self, code: &str) -> Option<&FindingEntry> {
        self.findings.iter().find(|entry| entry.code == code)
    }

    /// The finding a required group of this id produces.
    pub fn for_group(&self, group: &str) -> Option<&FindingEntry> {
        self.findings
            .iter()
            .find(|entry| entry.group.as_deref() == Some(group))
    }

    /// The `doctor` check with this name.
    pub fn doctor_check(&self, check: &str) -> Option<&DoctorEntry> {
        self.doctor.iter().find(|entry| entry.check == check)
    }
}

/// An embedded registry didn't parse, so nothing can be scanned or probed against it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RegistryError(pub String);

impl std::fmt::Display for RegistryError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "an environment registry is unreadable: {}", self.0)
    }
}

impl std::error::Error for RegistryError {}

/// Every recipe, in the registry's order.
pub fn recipes() -> Result<&'static [Recipe], RegistryError> {
    static REGISTRY: OnceLock<Result<Vec<Recipe>, RegistryError>> = OnceLock::new();
    REGISTRY
        .get_or_init(|| read_registry(RECIPES_JSON))
        .as_ref()
        .map(Vec::as_slice)
        .map_err(Clone::clone)
}

/// The recipe with this name.
pub fn recipe(name: &str) -> Result<Option<&'static Recipe>, RegistryError> {
    Ok(recipes()?.iter().find(|recipe| recipe.name == name))
}

impl Recipe {
    /// Whether `argv`, the words after the program, is one of the recipe's own probes: its
    /// `version.argv` or its `sign_in.probe.argv`.
    pub fn is_probe(&self, argv: &[&str]) -> bool {
        [&self.version.argv, &self.sign_in.probe.argv]
            .iter()
            .any(|probe| probe.iter().map(String::as_str).eq(argv.iter().copied()))
    }
}

/// The findings and `doctor` checks of `checks.json`.
pub fn checks() -> Result<&'static Checks, RegistryError> {
    static REGISTRY: OnceLock<Result<Checks, RegistryError>> = OnceLock::new();
    REGISTRY
        .get_or_init(|| {
            serde_json::from_str::<Checks>(CHECKS_JSON)
                .map_err(|error| RegistryError(format!("checks.json: {error}")))
        })
        .as_ref()
        .map_err(Clone::clone)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_variant_takes_its_base_s_members_and_replaces_its_groups_by_id_in_order() {
        let text = r#"{"description": "d", "recipes": [
            {"name": "base", "title": "Base", "executable": "x", "subcommand": null,
             "profile": "base", "tested_versions": ["1.0.0"],
             "version": {"argv": ["--version"], "pattern": "^(?<version>.+)$", "stream": "stdout"},
             "sign_in": {"methods": [], "subscription": "s", "api_key": "a",
                         "probe": {"argv": ["status"], "stream": "stdout", "signed_in_pattern": "^in"}},
             "required_flags": [
                {"id": "own_configuration", "why": "first", "any_of": [{"flag": "-a"}]},
                {"id": "read_only", "why": "mode", "any_of": [{"flag": "-r"}]},
                {"id": "own_configuration", "why": "second", "any_of": [{"flag": "-b"}]}],
             "prompting_flags": [], "unrestricted_flags": [], "external_file_flags": [],
             "slash_commands": null,
             "instruction_files": {"name": "X.md", "where": "here", "off": [], "why": "w"},
             "agent_shell": null,
             "output": {"stream": "stdout", "flag": null, "shape": "s", "routine_json_pointer": null,
                        "routine_json_is_string": false, "process_outcome_pointer": null},
             "limits": {"turns": {"flag": null, "kind": "none", "note": "n"},
                        "time": {"flag": null, "kind": "external", "note": "n"}}},
            {"name": "variant", "title": "Variant", "variant_of": "base", "profile": "variant",
             "required_flags": [{"id": "own_configuration", "why": "replaced", "any_of": [{"flag": "-c"}]}],
             "agent_shell": {"variable": "SHELL_VAR", "why": "w"}}]}"#;
        let recipes = read_registry(text).unwrap();
        let (base, variant) = (&recipes[0], &recipes[1]);
        assert_eq!(variant.executable, base.executable);
        assert_eq!(variant.tested_versions, base.tested_versions);
        assert_eq!(variant.variant_of.as_deref(), Some("base"));
        assert_eq!(variant.profile, "variant");
        let whys: Vec<&str> = variant
            .required_flags
            .iter()
            .map(|group| group.why.as_str())
            .collect();
        assert_eq!(whys, ["replaced", "mode", "second"]);
        assert_eq!(variant.agent_shell.as_ref().unwrap().variable, "SHELL_VAR");
        assert!(base.is_probe(&["--version"]) && variant.is_probe(&["status"]));
        assert!(!base.is_probe(&["--version", "x"]) && !base.is_probe(&[]));
        // A variant of nothing, or with a group its base lacks, is an unreadable registry.
        let orphan = text.replace(r#""variant_of": "base""#, r#""variant_of": "none""#);
        assert!(read_registry(&orphan).is_err());
        let extra = text.replace(
            r#"{"id": "own_configuration", "why": "replaced""#,
            r#"{"id": "never_waits", "why": "replaced""#,
        );
        assert!(read_registry(&extra).is_err());
    }

    #[test]
    fn the_embedded_registries_parse() {
        let recipes = recipes().unwrap();
        assert!(!recipes.is_empty());
        assert_eq!(recipe("codex").unwrap().unwrap().executable, "codex");
        assert_eq!(recipe("no-such-recipe").unwrap(), None);
        let checks = checks().unwrap();
        assert!(checks.finding("agent_cli_profile_missing").is_some());
        assert_eq!(
            checks.for_group("never_waits").unwrap().code,
            "agent_cli_never_waits"
        );
        assert_eq!(
            checks
                .doctor_check("environment.agent_cli_sign_in")
                .unwrap()
                .kind,
            CheckKind::Probe
        );
    }
}
