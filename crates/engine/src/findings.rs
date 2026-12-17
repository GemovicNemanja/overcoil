//! The findings the `environment` area adds to `check` (`spec/environment/checks.md`): agent
//! CLI invocations that would wait for a person, write prose, miss their profile or lose their
//! output, that let the agent change files or skip its permission checks, or that read
//! instructions from a file the approval doesn't pin, or that leave the agent's shell to the
//! login user's; `env` names the protected-name registry protects; and secret variables an MCP
//! server's `args` or a URL's user part would carry. An invocation that doesn't turn it off also
//! gets a note that the CLI reads the instruction files it finds itself. A recipe's own probe
//! calls, such as `claude --version`, get none of the findings about an invocation.
//!
//! The scan reads a valid command file's bytes and the embedded registries, and nothing else: no
//! process, catalogue, profile, workspace or keychain. It is textual. It reads a command through
//! the wrappers the advisories' registry lists, and a shell script without being a shell, so a
//! name reached through a variable, an alias, a function or another wrapper is not detected, and
//! a finding is advice about a command line, never a statement that the command is safe, correct,
//! non-interactive or captured.

use overcoil_format::{ArgvElement, ByteSpan, Command, Runner, string_enum};

use crate::advisories;
use crate::protected;
use crate::recipes::{
    self, AgentShell, Alternative, Checks, NotedFlag, Recipe, RegistryError, Stream,
};
use crate::shell::{
    Invocation, MAX_DEPTH, Quotes, Token, argv_invocation, bash_invocations, is_bare_redirection,
    is_redirection, name_byte, references, secret_names, truncating_writes, unquote,
};

/// The finding for a protected name in `env`.
pub const ENV_NAME_PROTECTED: &str = "env_name_protected";
/// The finding for a flag from a recipe's `prompting_flags`.
pub const PROMPTING_FLAG: &str = "agent_cli_prompting_flag";
/// The finding for a recipe whose profile the file doesn't list.
pub const PROFILE_MISSING: &str = "agent_cli_profile_missing";
/// The finding for an invocation whose result goes nowhere a check can read.
pub const OUTPUT_UNCAPTURED: &str = "agent_cli_output_uncaptured";
/// The finding for an invocation in a mode in which the agent can change files.
pub const WRITE_MODE: &str = "agent_write_mode";
/// The finding for a flag from a recipe's `unrestricted_flags`.
pub const UNRESTRICTED: &str = "agent_unrestricted";
/// The finding for an invocation that reads instructions or configuration the approval doesn't
/// pin.
pub const READS_EXTERNAL_FILE: &str = "reads_external_file";
/// The finding for an `args` list that refers to a secret variable.
pub const SECRET_IN_MCP_ARGS: &str = "secret_in_mcp_args";
/// The finding for a URL whose user part refers to a secret variable.
pub const SECRET_IN_URL: &str = "secret_in_url";
/// The finding for an invocation that leaves the variable naming the agent's shell unset.
pub const SHELL_UNPINNED: &str = "agent_shell_unpinned";
/// The note an invocation gets unless it turns the reading off: the CLI reads the instruction
/// files it finds itself.
pub const INSTRUCTION_FILES: &str = "agent_instruction_files";
/// The finding for a `bash` block the scan stopped reading because it nests deeper than the scan's
/// bound.
pub const NESTING_TOO_DEEP: &str = "nesting_too_deep";

/// What every finding about what an agent may do or read says about how it was found.
const NOT_TRACED: &str = "Found in the script\u{2019}s text, not traced: Overcoil doesn\u{2019}t follow what the run does.";

/// The id of the groups that keep configuration the script doesn't show out of the run, which
/// decide between recipes that share a program when the file lists none of their profiles.
const OWN_CONFIGURATION: &str = "own_configuration";

/// The standard input that holds nothing, which no prompt is read from.
const NULL_DEVICE: &str = "/dev/null";

/// The most bytes of the file's own text a message quotes (`spec/environment/checks.md`, external
/// files): a nested substitution can make one standard input's target nearly the whole file, and
/// each level around it quotes it again.
pub const QUOTED_BYTES: usize = 256;

/// `text` as a message quotes it: at most [`QUOTED_BYTES`] bytes, ending at the last character
/// boundary within them, with `…` after a cut.
fn quoted(text: &str) -> String {
    if text.len() <= QUOTED_BYTES {
        return text.to_owned();
    }
    let mut end = QUOTED_BYTES;
    while !text.is_char_boundary(end) {
        end -= 1;
    }
    format!("{}\u{2026}", text.get(..end).unwrap_or_default())
}

string_enum! {
    /// How a finding reads (`spec/environment/checks.json`): a warning asks for a look at
    /// something the script could do differently, and a note states something about the run
    /// that asks for no change. Neither makes a file invalid.
    pub enum Severity {
        Warning = "warning",
        Note = "note",
    }
}

/// One finding, in the shape of the `protocol` area's diagnostic with a byte span.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Finding {
    pub code: String,
    pub severity: Severity,
    pub field: Option<String>,
    pub span: ByteSpan,
    pub message: String,
}

/// The findings for a file the `format` area reports as valid, ordered by the start of their
/// span, then by the order the recipes appear in `recipes.json`, with a note after the warnings
/// that share both. `bytes` are the file's original bytes, which every span points into.
pub fn scan(bytes: &[u8], command: &Command) -> Result<Vec<Finding>, RegistryError> {
    let checks = recipes::checks()?;
    let recipes = recipes::recipes()?;
    // Each finding keeps the index of the recipe that produced it, for the order.
    let mut found: Vec<(usize, Finding)> = Vec::new();
    protected_names(command, checks, &mut found)?;
    secrets_in_mcp_args(bytes, command, checks, &mut found)?;
    secrets_in_urls(bytes, command, checks, &mut found)?;
    let bash = command.run.runner == Runner::Bash;
    let (invocations, unread) = invocations(bytes, command)?;
    if let Some(span) = unread {
        found.push((
            0,
            finding(
                checks,
                NESTING_TOO_DEEP,
                None,
                span,
                format!(
                    "The script opens more than {MAX_DEPTH} constructs inside each other here, counting substitutions, groups, quotes and here-document bodies among others, so Overcoil read its commands no further: the commands from here to the end of the Run block weren\u{2019}t read, and get no findings and no notes about the programs they run."
                ),
            )?,
        ));
    }
    let profiles = command.frontmatter.profiles.as_deref().unwrap_or_default();
    // The files the script writes from their start, wherever it does: a standard input read from
    // one after such a write holds what the script wrote, not a file from outside it.
    let written: Vec<(ByteSpan, String)> = invocations.iter().flat_map(truncating_writes).collect();
    let mut detected = vec![false; recipes.len()];
    for invocation in &invocations {
        let Some(index) = attributed(invocation, recipes, profiles) else {
            continue;
        };
        let (Some(recipe), Some(seen)) = (recipes.get(index), detected.get_mut(index)) else {
            continue;
        };
        *seen = true;
        if is_probe_call(recipe, invocation) {
            continue;
        }
        for finding in invocation_findings(bytes, bash, recipe, invocation, &written, checks)? {
            found.push((index, finding));
        }
        if let Some(shell) = &recipe.agent_shell
            && !shell_set(bytes, command, invocation, shell)
        {
            found.push((
                index,
                finding(
                    checks,
                    SHELL_UNPINNED,
                    None,
                    invocation.word.span,
                    format!(
                        "{} is called without {} set: {} {NOT_TRACED}",
                        recipe.title, shell.variable, shell.why
                    ),
                )?,
            ));
        }
        let files = &recipe.instruction_files;
        let tokens = invocation.normalized();
        if !files
            .off
            .iter()
            .any(|alternative| alternative_present(alternative, &tokens))
        {
            found.push((
                index,
                finding(
                    checks,
                    INSTRUCTION_FILES,
                    None,
                    invocation.word.span,
                    format!(
                        "{} also reads any {} files {}, which the approval doesn\u{2019}t cover. {NOT_TRACED}",
                        recipe.title, files.name, files.r#where
                    ),
                )?,
            ));
        }
    }
    // One missing profile per program, however many recipes share it: any of their profiles
    // puts it on the run's PATH.
    let mut reported: Vec<&str> = Vec::new();
    for (index, recipe) in recipes.iter().enumerate() {
        let program = recipe.executable.as_str();
        if !detected.get(index).copied().unwrap_or(false) || reported.contains(&program) {
            continue;
        }
        reported.push(program);
        let sharing: Vec<(usize, &Recipe)> = recipes
            .iter()
            .enumerate()
            .filter(|(_, other)| other.executable == program)
            .collect();
        if sharing
            .iter()
            .any(|(_, other)| profiles.contains(&other.profile))
        {
            continue;
        }
        let Some((first, first_recipe)) = sharing.first().copied() else {
            continue;
        };
        let names: Vec<&str> = sharing
            .iter()
            .map(|(_, other)| other.profile.as_str())
            .collect();
        let span = command
            .members
            .iter()
            .find(|member| member.key == "profiles")
            .map_or(ByteSpan { start: 0, end: 3 }, |member| member.value_span);
        found.push((
            first,
            finding(
                checks,
                PROFILE_MISSING,
                None,
                span,
                format!(
                    "{} is found only through the {} profile, which profiles doesn\u{2019}t list, so the program isn\u{2019}t on the run\u{2019}s PATH.",
                    first_recipe.title,
                    names.join(" or ")
                ),
            )?,
        ));
    }
    found.sort_by_key(|(index, finding)| {
        (
            finding.span.start,
            *index,
            finding.severity == Severity::Note,
        )
    });
    Ok(found.into_iter().map(|(_, finding)| finding).collect())
}

/// The recipe an invocation is read against, by its index (`spec/environment/checks.md`, Recipes
/// that share a program): of the recipes whose program it calls, the first whose profile the
/// file lists; when it lists none of them, the first of those that leaves the fewest of its
/// `own_configuration` groups unsatisfied. `None` when it calls no recipe's program.
fn attributed(invocation: &Invocation, recipes: &[Recipe], profiles: &[String]) -> Option<usize> {
    let candidates: Vec<usize> = recipes
        .iter()
        .enumerate()
        .filter(|(_, recipe)| invocation.names(&recipe.executable))
        .map(|(index, _)| index)
        .collect();
    let listed = candidates.iter().copied().find(|index| {
        recipes
            .get(*index)
            .is_some_and(|recipe| profiles.contains(&recipe.profile))
    });
    if listed.is_some() {
        return listed;
    }
    let tokens = invocation.normalized();
    candidates.into_iter().min_by_key(|index| {
        recipes.get(*index).map_or(usize::MAX, |recipe| {
            recipe
                .required_flags
                .iter()
                .filter(|group| group.id == OWN_CONFIGURATION)
                .filter(|group| {
                    !group
                        .any_of
                        .iter()
                        .any(|alternative| alternative_present(alternative, &tokens))
                })
                .count()
        })
    })
}

/// Whether the invocation is one of its recipe's own probes: its words after the program, the
/// redirections and their targets left out, are the recipe's `version.argv` or
/// `sign_in.probe.argv`, as `claude --version > out` is.
fn is_probe_call(recipe: &Recipe, invocation: &Invocation) -> bool {
    let mut words: Vec<&str> = Vec::new();
    let mut target = false;
    for token in &invocation.tokens {
        let Some(token) = token else {
            return false;
        };
        let redirection = is_redirection(&token.text);
        let skipped = redirection || target;
        target = redirection && is_bare_redirection(&token.text);
        if !skipped {
            words.push(unquote(&token.text));
        }
    }
    recipe.is_probe(&words)
}

/// Whether the variable naming the agent's shell is set for the invocation: the file's `env`
/// names it, or the Run block assigns it before the invocation's command word, as
/// `export NAME=...` on an earlier line or `NAME=... claude` in the same command does.
fn shell_set(bytes: &[u8], command: &Command, invocation: &Invocation, shell: &AgentShell) -> bool {
    if command
        .frontmatter
        .env
        .iter()
        .flatten()
        .any(|(name, _)| *name == shell.variable)
    {
        return true;
    }
    if command.run.runner != Runner::Bash {
        return false;
    }
    let start = usize::try_from(command.run.span.start).unwrap_or(usize::MAX);
    let end = usize::try_from(invocation.word.span.start)
        .unwrap_or(usize::MAX)
        .min(bytes.len());
    let Some(before) = bytes.get(start..end) else {
        return false;
    };
    let assignment = format!("{}=", shell.variable);
    let assignment = assignment.as_bytes();
    (0..before.len()).any(|at| {
        before
            .get(at..)
            .is_some_and(|rest| rest.starts_with(assignment))
            && !at
                .checked_sub(1)
                .and_then(|previous| before.get(previous))
                .is_some_and(|b| name_byte(*b) || matches!(b, b'$' | b'{'))
    })
}

/// Whether a command is an agent routine (`spec/environment/recipes.md`, Agent routines): it
/// lists a recipe's profile, or its Run block calls a recipe's program, as [`scan`] detects the
/// call, or the scan stopped short of the block's end, past which a call can't be ruled out.
/// `bytes` are the file's original bytes.
pub fn is_agent_routine(bytes: &[u8], command: &Command) -> Result<bool, RegistryError> {
    let recipes = recipes::recipes()?;
    let profiles = command.frontmatter.profiles.as_deref().unwrap_or_default();
    if recipes
        .iter()
        .any(|recipe| profiles.contains(&recipe.profile))
    {
        return Ok(true);
    }
    let (invocations, unread) = invocations(bytes, command)?;
    Ok(unread.is_some()
        || recipes.iter().any(|recipe| {
            invocations
                .iter()
                .any(|invocation| invocation.names(&recipe.executable))
        }))
}

/// The commands of the Run block, each read through the wrappers the advisories' registry lists,
/// so `check` and the review find the same programs, with the part of a `bash` block the scan
/// didn't read when it stopped at its bound.
fn invocations(
    bytes: &[u8],
    command: &Command,
) -> Result<(Vec<Invocation>, Option<ByteSpan>), RegistryError> {
    let wrappers = &advisories::registry()
        .map_err(|error| RegistryError(error.0.clone()))?
        .wrappers;
    let (found, unread) = match command.run.runner {
        Runner::Bash => {
            let scanned = bash_invocations(bytes, command.run.span);
            (scanned.invocations, scanned.unread)
        }
        Runner::Argv => (argv_invocation(command).into_iter().collect(), None),
    };
    let found = found
        .into_iter()
        .filter_map(|invocation| invocation.unwrapped(wrappers))
        .collect();
    Ok((found, unread))
}

fn finding(
    checks: &Checks,
    code: &str,
    field: Option<String>,
    span: ByteSpan,
    message: String,
) -> Result<Finding, RegistryError> {
    let entry = checks
        .finding(code)
        .ok_or_else(|| RegistryError(format!("checks.json has no finding {code}")))?;
    let severity = Severity::ALL
        .iter()
        .copied()
        .find(|severity| severity.as_str() == entry.severity)
        .ok_or_else(|| {
            RegistryError(format!(
                "checks.json gives {code} the severity {}",
                entry.severity
            ))
        })?;
    Ok(Finding {
        code: entry.code.clone(),
        severity,
        field: field.or_else(|| entry.field.clone()),
        span,
        message,
    })
}

fn protected_names(
    command: &Command,
    checks: &Checks,
    found: &mut Vec<(usize, Finding)>,
) -> Result<(), RegistryError> {
    let Some(env) = command.members.iter().find(|member| member.key == "env") else {
        return Ok(());
    };
    for (name, span) in &env.entries {
        let entry = protected::protecting(name).map_err(|error| RegistryError(error.0))?;
        if let Some(entry) = entry {
            found.push((
                0,
                finding(
                    checks,
                    ENV_NAME_PROTECTED,
                    Some(format!("/env/{}", pointer_token(name))),
                    *span,
                    format!(
                        "{name} is a protected name ({}); preparing a run refuses this file while env sets it.",
                        entry.controls
                    ),
                )?,
            ));
        }
    }
    Ok(())
}

/// A JSON Pointer reference token (RFC 6901).
fn pointer_token(name: &str) -> String {
    name.replace('~', "~0").replace('/', "~1")
}

/// Each token index at which one of `flags` is present, with the flag found there.
fn noted_at<'a>(tokens: &[Option<String>], flags: &'a [NotedFlag]) -> Vec<(usize, &'a NotedFlag)> {
    flags
        .iter()
        .flat_map(|noted| {
            (0..tokens.len())
                .filter(move |&index| flag_at(tokens, index, &noted.flag, noted.values.as_deref()))
                .map(move |index| (index, noted))
        })
        .collect()
}

/// Each token index at which one of `flags` names what the CLI loads: the flag alone, whose
/// value is the next token, or the flag, a `=` and the value in one token.
fn external_at<'a>(
    tokens: &[Option<String>],
    flags: &'a [NotedFlag],
) -> Vec<(usize, &'a NotedFlag)> {
    flags
        .iter()
        .flat_map(|noted| {
            (0..tokens.len())
                .filter(move |&index| {
                    tokens
                        .get(index)
                        .and_then(|token| token.as_deref())
                        .is_some_and(|token| {
                            token == noted.flag
                                || token
                                    .strip_prefix(noted.flag.as_str())
                                    .is_some_and(|rest| rest.starts_with('='))
                        })
                })
                .map(move |index| (index, noted))
        })
        .collect()
}

fn invocation_findings(
    bytes: &[u8],
    bash: bool,
    recipe: &Recipe,
    invocation: &Invocation,
    written: &[(ByteSpan, String)],
    checks: &Checks,
) -> Result<Vec<Finding>, RegistryError> {
    let tokens = invocation.normalized();
    let mut findings = Vec::new();
    let prompting = noted_at(&tokens, &recipe.prompting_flags);
    for group in &recipe.required_flags {
        let mut satisfied = group
            .any_of
            .iter()
            .any(|alternative| alternative_present(alternative, &tokens));
        if group.id == "non_interactive"
            && let Some(subcommand) = &recipe.subcommand
        {
            satisfied |= first_token(&tokens) == Some(subcommand.as_str());
        }
        // A prompting flag that is the group's own flag with the wrong value is the one finding
        // about it, pointing at the flag to fix (checks.md).
        let prompted = prompting.iter().any(|(_, prompting)| {
            group
                .any_of
                .iter()
                .any(|alternative| alternative.flag.as_deref() == Some(prompting.flag.as_str()))
        });
        if satisfied || prompted {
            continue;
        }
        let entry = checks.for_group(&group.id).ok_or_else(|| {
            RegistryError(format!(
                "checks.json has no finding for the {} group {}",
                recipe.name, group.id
            ))
        })?;
        let mut message = format!(
            "{} is called without {}: {}",
            recipe.title,
            describe(&group.any_of),
            group.why
        );
        if entry.code == WRITE_MODE || entry.code == READS_EXTERNAL_FILE {
            message = format!("{message} {NOT_TRACED}");
        }
        findings.push(finding(
            checks,
            &entry.code,
            None,
            invocation.word.span,
            message,
        )?);
    }
    for (index, prompting) in &prompting {
        let Some(Some(token)) = invocation.tokens.get(*index) else {
            continue;
        };
        findings.push(finding(
            checks,
            PROMPTING_FLAG,
            None,
            token.span,
            format!(
                "{} can wait for a person here: {}",
                recipe.title, prompting.why
            ),
        )?);
    }
    for (index, noted) in noted_at(&tokens, &recipe.unrestricted_flags) {
        let Some(Some(token)) = invocation.tokens.get(index) else {
            continue;
        };
        findings.push(finding(
            checks,
            UNRESTRICTED,
            None,
            token.span,
            format!(
                "{} runs with its permission checks or sandbox off here: {} {NOT_TRACED}",
                recipe.title, noted.why
            ),
        )?);
    }
    for (index, noted) in external_at(&tokens, &recipe.external_file_flags) {
        let Some(Some(token)) = invocation.tokens.get(index) else {
            continue;
        };
        findings.push(finding(
            checks,
            READS_EXTERNAL_FILE,
            None,
            token.span,
            format!(
                "{} loads instructions or configuration from outside the script here: {} The approval pins the script, not what this names. {NOT_TRACED}",
                recipe.title, noted.why
            ),
        )?);
    }
    if bash {
        for (span, target) in stdin_files(invocation) {
            if written_before(written, span, &target) {
                continue;
            }
            findings.push(finding(
                checks,
                READS_EXTERNAL_FILE,
                None,
                span,
                format!(
                    "{} reads its prompt from {}. The approval pins the script, not that file. {NOT_TRACED}",
                    recipe.title,
                    quoted(&target)
                ),
            )?);
        }
    }
    if let Some(slash) = &recipe.slash_commands {
        for (span, name) in slash_commands(bytes, invocation) {
            findings.push(finding(
                checks,
                READS_EXTERNAL_FILE,
                None,
                span,
                format!(
                    "{}\u{2019}s prompt starts with the slash command {}: {} The approval pins the script, not that file. {NOT_TRACED}",
                    recipe.title,
                    quoted(&name),
                    slash.why
                ),
            )?);
        }
    }
    let captured = match recipe.output.stream {
        Stream::Stdout => invocation.stdout_captured,
        Stream::File => recipe.output.flag.as_ref().is_some_and(|flag| {
            tokens
                .iter()
                .enumerate()
                .any(|(i, _)| flag_at(&tokens, i, flag, None))
        }),
    };
    if !captured {
        findings.push(finding(
            checks,
            OUTPUT_UNCAPTURED,
            None,
            invocation.word.span,
            match &recipe.output.flag {
                Some(flag) => format!(
                    "{}\u{2019}s result goes nowhere a check can read it: {flag} is absent.",
                    recipe.title
                ),
                None => format!(
                    "{}\u{2019}s standard output is neither redirected nor consumed, so no check can read the result.",
                    recipe.title
                ),
            },
        )?);
    }
    Ok(findings)
}

fn first_token(tokens: &[Option<String>]) -> Option<&str> {
    tokens.first().and_then(|token| token.as_deref())
}

fn alternative_present(alternative: &Alternative, tokens: &[Option<String>]) -> bool {
    if let Some(subcommand) = &alternative.subcommand {
        return first_token(tokens) == Some(subcommand.as_str());
    }
    let Some(flag) = &alternative.flag else {
        return false;
    };
    (0..tokens.len()).any(|index| flag_at(tokens, index, flag, alternative.values.as_deref()))
}

/// Whether the token at `index` is `flag`, with one of `values` when that is a list: as the next
/// token, or after a `=` in the same token.
fn flag_at(tokens: &[Option<String>], index: usize, flag: &str, values: Option<&[String]>) -> bool {
    let Some(Some(token)) = tokens.get(index) else {
        return false;
    };
    let Some(values) = values else {
        return token == flag;
    };
    if token == flag {
        return tokens
            .get(index + 1)
            .and_then(|next| next.as_deref())
            .is_some_and(|next| values.iter().any(|value| value == next));
    }
    token
        .strip_prefix(flag)
        .and_then(|rest| rest.strip_prefix('='))
        .is_some_and(|value| values.iter().any(|candidate| candidate == value))
}

fn describe(alternatives: &[Alternative]) -> String {
    let forms: Vec<String> = alternatives
        .iter()
        .filter_map(|alternative| {
            if let Some(subcommand) = &alternative.subcommand {
                return Some(format!("the {subcommand} subcommand"));
            }
            let flag = alternative.flag.as_ref()?;
            Some(match alternative.values.as_deref() {
                Some([value]) if value.is_empty() => format!("{flag} ''"),
                Some([value]) => format!("{flag} {value}"),
                Some(values) if !values.is_empty() => {
                    let written: Vec<&str> = values
                        .iter()
                        .map(|value| if value.is_empty() { "''" } else { value })
                        .collect();
                    format!("{flag} {}", written.join(" or "))
                }
                _ => flag.clone(),
            })
        })
        .collect();
    forms.join(" or ")
}

/// The redirections before the command word, then every token after it: where the standard
/// input and here-string rules look.
fn redirections_and_tokens(invocation: &Invocation) -> impl Iterator<Item = &Token> {
    invocation
        .redirections
        .iter()
        .chain(invocation.tokens.iter().flatten())
}

/// Each redirection of the invocation's standard input from a file, other than the null
/// device: its span, from the `<` or `0<` to the end of the target, and the target as written.
/// A here-document, a here-string, a descriptor duplication and a process substitution read no
/// file.
fn stdin_files(invocation: &Invocation) -> Vec<(ByteSpan, String)> {
    let tokens: Vec<_> = redirections_and_tokens(invocation).collect();
    let mut found = Vec::new();
    for (index, token) in tokens.iter().enumerate() {
        let Some(rest) = token
            .text
            .strip_prefix("0<")
            .or_else(|| token.text.strip_prefix('<'))
        else {
            continue;
        };
        if rest.starts_with(['<', '&', '(']) {
            continue;
        }
        let (target, end) = if rest.is_empty() {
            match tokens.get(index + 1) {
                Some(next) => (next.text.as_str(), next.span.end),
                None => continue,
            }
        } else {
            (rest, token.span.end)
        };
        let bare = unquote(target);
        // The splitter ends a segment at `(`, so `< <(...)` leaves `<` as the target.
        if bare.is_empty() || bare == NULL_DEVICE || bare.starts_with('<') {
            continue;
        }
        found.push((
            ByteSpan {
                start: token.span.start,
                end,
            },
            target.to_owned(),
        ));
    }
    found
}

/// Whether the script wrote `target` from its start before `span`, where its standard input is
/// read from it: a truncating redirection whose target is the same text, with a pair of
/// wrapping quotes removed from each.
fn written_before(written: &[(ByteSpan, String)], span: ByteSpan, target: &str) -> bool {
    let target = unquote(target);
    written
        .iter()
        .any(|(at, file)| at.end <= span.start && unquote(file) == target)
}

/// The slash command a prompt starts with: `/`, a letter, then letters, digits, `_`, `-` and
/// `:`, ending the text or followed by whitespace. Returns the command's length in bytes.
fn slash_command(text: &[u8]) -> Option<usize> {
    if text.first() != Some(&b'/') || !text.get(1).is_some_and(u8::is_ascii_alphabetic) {
        return None;
    }
    let mut end = 2;
    while text
        .get(end)
        .is_some_and(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-' | b':'))
    {
        end += 1;
    }
    match text.get(end) {
        None => Some(end),
        Some(b) if b.is_ascii_whitespace() => Some(end),
        Some(_) => None,
    }
}

/// A here-string's operator, whose word is the command's standard input.
const HERE_STRING: &str = "<<<";

/// Each place the invocation's prompt starts with a slash command, with the command: a token
/// that isn't a redirection or its target, the word of a here-string, or the first line of a
/// here-document the invocation opens, after its leading spaces and tabs.
fn slash_commands(bytes: &[u8], invocation: &Invocation) -> Vec<(ByteSpan, String)> {
    let mut found = Vec::new();
    let mut after_redirection = false;
    let mut after_here_string = false;
    for token in redirections_and_tokens(invocation) {
        let redirection = is_redirection(&token.text);
        let (target, here_word) = (after_redirection, after_here_string);
        after_redirection = redirection && is_bare_redirection(&token.text);
        after_here_string = token.text == HERE_STRING;
        let (word, span) = if here_word {
            (token.text.as_str(), token.span)
        } else if let Some(word) = token
            .text
            .strip_prefix(HERE_STRING)
            .filter(|word| !word.is_empty())
        {
            let start = token.span.start + HERE_STRING.len() as u64;
            (
                word,
                ByteSpan {
                    start,
                    ..token.span
                },
            )
        } else if redirection || target {
            continue;
        } else {
            (token.text.as_str(), token.span)
        };
        let text = unquote(word);
        if let Some(length) = slash_command(text.as_bytes()) {
            found.push((span, text.get(..length).unwrap_or(text).to_owned()));
        }
    }
    for body in &invocation.heredocs {
        let start = usize::try_from(body.start).unwrap_or(usize::MAX);
        let end = usize::try_from(body.end)
            .unwrap_or(usize::MAX)
            .min(bytes.len());
        let Some(mut text) = bytes.get(start..end) else {
            continue;
        };
        let mut offset = start;
        while let Some(rest) = text.strip_prefix(b" ").or_else(|| text.strip_prefix(b"\t")) {
            text = rest;
            offset += 1;
        }
        if let Some(length) = slash_command(text) {
            found.push((
                ByteSpan {
                    start: offset as u64,
                    end: (offset + length) as u64,
                },
                String::from_utf8_lossy(text.get(..length).unwrap_or_default()).into_owned(),
            ));
        }
    }
    found
}

/// The names in `secrets` that `text` mentions, each once, in the order of their first mention.
/// Quotes don't matter: a CLI that reads an MCP configuration may expand a variable itself,
/// where no shell would.
fn mentions<'a>(text: &[u8], secrets: &[&'a str]) -> Vec<&'a str> {
    let mut found: Vec<&str> = Vec::new();
    for name in references(text, secrets, Quotes::Ignored) {
        if !found.contains(&name) {
            found.push(name);
        }
    }
    found
}

/// Each `args` list in `text`: the word `args`, not part of a longer name, a variable or an
/// option, optionally closed by a quote, then `:` or `=` and `[`, up to the first `]` or the
/// end of the text. Returns its start and end within `text`.
fn args_lists(text: &[u8]) -> Vec<(usize, usize)> {
    let blank = |b: &u8| matches!(b, b' ' | b'\t' | b'\r' | b'\n');
    let mut lists = Vec::new();
    let mut i = 0;
    while let Some(at) = text
        .get(i..)
        .and_then(|rest| rest.windows(4).position(|window| window == b"args"))
        .map(|position| i + position)
    {
        i = at + 4;
        let before = at.checked_sub(1).and_then(|b| text.get(b));
        if before.is_some_and(|b| name_byte(*b) || matches!(b, b'-' | b'$')) {
            continue;
        }
        let mut j = at + 4;
        if text.get(j).is_some_and(|b| name_byte(*b) || *b == b'-') {
            continue;
        }
        if text.get(j) == Some(&b'\\') {
            j += 1;
        }
        if text.get(j).is_some_and(|b| matches!(b, b'"' | b'\'')) {
            j += 1;
        }
        while text.get(j).is_some_and(blank) {
            j += 1;
        }
        if !text.get(j).is_some_and(|b| matches!(b, b':' | b'=')) {
            continue;
        }
        j += 1;
        while text.get(j).is_some_and(blank) {
            j += 1;
        }
        if text.get(j) != Some(&b'[') {
            continue;
        }
        let end = text
            .get(j..)
            .and_then(|rest| rest.iter().position(|b| *b == b']'))
            .map_or(text.len(), |position| j + position + 1);
        lists.push((at, end));
        i = end;
    }
    lists
}

/// Every `args` list in the Run block that mentions a variable the file's `env` binds to a
/// secret: one finding per list, naming the variables and never a value.
fn secrets_in_mcp_args(
    bytes: &[u8],
    command: &Command,
    checks: &Checks,
    found: &mut Vec<(usize, Finding)>,
) -> Result<(), RegistryError> {
    let secrets = secret_names(command);
    if secrets.is_empty() {
        return Ok(());
    }
    for (text, span, own_bytes) in &run_regions(bytes, command) {
        for (start, end) in args_lists(text) {
            let names = mentions(text.get(start..end).unwrap_or_default(), &secrets);
            if names.is_empty() {
                continue;
            }
            let at = if *own_bytes {
                ByteSpan {
                    start: span.start + start as u64,
                    end: span.start + end as u64,
                }
            } else {
                *span
            };
            found.push((
                0,
                finding(
                    checks,
                    SECRET_IN_MCP_ARGS,
                    None,
                    at,
                    format!(
                        "This args list puts the secret in {} among a program\u{2019}s arguments, where other processes can read it while the program runs; an MCP server\u{2019}s env or headers keep it out of the arguments. {NOT_TRACED}",
                        names.join(", ")
                    ),
                )?,
            ));
        }
    }
    Ok(())
}

/// The Run text the secret rules search, each region with where it sits: a `bash` block's own
/// bytes, whose matches carry their own span (`true`), or each literal element of an `argv`
/// block, whose matches all carry the element's span (`false`).
fn run_regions(bytes: &[u8], command: &Command) -> Vec<(Vec<u8>, ByteSpan, bool)> {
    let mut regions = Vec::new();
    match command.run.runner {
        Runner::Bash => {
            let start = usize::try_from(command.run.span.start).unwrap_or(usize::MAX);
            let end = usize::try_from(command.run.span.end)
                .unwrap_or(usize::MAX)
                .min(bytes.len());
            let text = bytes.get(start..end).unwrap_or_default().to_vec();
            regions.push((text, command.run.span, true));
        }
        Runner::Argv => {
            for (element, span) in command.run.argv.iter().zip(&command.run.argv_spans) {
                if let ArgvElement::Literal(text) = element {
                    regions.push((text.as_bytes().to_vec(), *span, false));
                }
            }
        }
    }
    regions
}

/// Each URL in `text` with a user part: the scheme, letters, digits, `+`, `-` and `.` beginning
/// with a letter, then `://`, then text up to the last `@` before a blank, `/`, `?`, `#`, a quote,
/// a backtick, a parenthesis, `;`, `|`, `&`, `<`, `>` or the end. Returns the start of the scheme,
/// the start of the user part and the position of that `@`.
fn user_parts(text: &[u8]) -> Vec<(usize, usize, usize)> {
    let ends = |b: &u8| {
        b.is_ascii_whitespace()
            || matches!(
                b,
                b'/' | b'?'
                    | b'#'
                    | b'"'
                    | b'\''
                    | b'`'
                    | b'('
                    | b')'
                    | b';'
                    | b'|'
                    | b'&'
                    | b'<'
                    | b'>'
            )
    };
    let mut found = Vec::new();
    let mut i = 0;
    while let Some(at) = text
        .get(i..)
        .and_then(|rest| rest.windows(3).position(|window| window == b"://"))
        .map(|position| i + position)
    {
        i = at + 3;
        let mut scheme = at;
        while scheme > 0
            && text
                .get(scheme - 1)
                .is_some_and(|b| b.is_ascii_alphanumeric() || matches!(b, b'+' | b'-' | b'.'))
        {
            scheme -= 1;
        }
        // The scheme begins with a letter; skip anything before it that can't.
        while scheme < at && !text.get(scheme).is_some_and(u8::is_ascii_alphabetic) {
            scheme += 1;
        }
        if scheme == at {
            continue;
        }
        let user = at + 3;
        let mut end = user;
        while text.get(end).is_some_and(|b| !ends(b)) {
            end += 1;
        }
        let Some(stretch) = text.get(user..end) else {
            continue;
        };
        if let Some(sign) = stretch.iter().rposition(|b| *b == b'@') {
            found.push((scheme, user, user + sign));
        }
        i = end.max(i);
    }
    found
}

/// Every URL in a `bash` block whose user part mentions a variable the file's `env` binds to a
/// secret: one finding per URL, naming the variables and never a value. An `argv` block expands
/// no variable inside an element, and git expands none in a URL, so it is not searched.
fn secrets_in_urls(
    bytes: &[u8],
    command: &Command,
    checks: &Checks,
    found: &mut Vec<(usize, Finding)>,
) -> Result<(), RegistryError> {
    let secrets = secret_names(command);
    if secrets.is_empty() || command.run.runner != Runner::Bash {
        return Ok(());
    }
    for (text, span, own_bytes) in &run_regions(bytes, command) {
        for (scheme, user, sign) in user_parts(text) {
            let names = mentions(text.get(user..sign).unwrap_or_default(), &secrets);
            if names.is_empty() {
                continue;
            }
            let at = if *own_bytes {
                ByteSpan {
                    start: span.start + scheme as u64,
                    end: span.start + sign as u64 + 1,
                }
            } else {
                *span
            };
            found.push((
                0,
                finding(
                    checks,
                    SECRET_IN_URL,
                    None,
                    at,
                    format!(
                        "This URL puts the secret in {} in its user part, so the value is in the arguments of the program given the URL, where other processes can read it, and git keeps a cloned remote\u{2019}s URL in the repository\u{2019}s configuration; a credential helper that reads the variable keeps it out of both. {NOT_TRACED}",
                        names.join(", ")
                    ),
                )?,
            ));
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_url_s_user_part_runs_from_its_scheme_to_the_last_at_before_its_host_ends() {
        assert_eq!(user_parts(b"git clone https://a:b@h/x"), [(10, 18, 21)]);
        assert_eq!(user_parts(b"u=\"git+ssh://a@b@h\""), [(3, 13, 16)]);
        // An @ after the host's end, no @, and no scheme give no user part.
        for text in [&b"https://h/x@y"[..], b"https://h", b"://a@h", b"1://a@h"] {
            assert!(
                user_parts(text).is_empty(),
                "{}",
                String::from_utf8_lossy(text)
            );
        }
    }

    #[test]
    fn an_empty_value_among_several_is_written_as_two_quotes() {
        let alternative = Alternative {
            flag: Some("--setting-sources".to_owned()),
            values: Some(vec!["project".to_owned(), String::new()]),
            subcommand: None,
        };
        assert_eq!(describe(&[alternative]), "--setting-sources project or ''");
    }

    fn command_file(block: &str) -> Vec<u8> {
        format!(
            "---\novercoil: 1\nid: \"3f2a1b0c-9d8e-4f7a-8b6c-5d4e3f2a1b0c\"\nname: t\ntitle: T\nrisk: confirm\ncwd: /tmp\nprofiles: [claude-code, codex]\n---\n\n# T\n\n## Run\n\n```bash\n{block}```\n"
        )
        .into_bytes()
    }

    fn codes(block: &str) -> Vec<String> {
        let bytes = command_file(block);
        let parsed = overcoil_format::parse(&bytes);
        let command = parsed.command.expect("valid");
        scan(&bytes, &command)
            .unwrap()
            .into_iter()
            .map(|finding| finding.code)
            .collect()
    }

    const CLEAN: &str = "claude --print --output-format json --permission-prompts none --permission-mode plan --setting-sources '' --strict-mcp-config";

    fn routine(profiles: &str, block: &str) -> bool {
        let bytes = format!(
            "---\novercoil: 1\nid: \"3f2a1b0c-9d8e-4f7a-8b6c-5d4e3f2a1b0c\"\nname: t\ntitle: T\nrisk: confirm\ncwd: /tmp\n{profiles}---\n\n# T\n\n## Run\n\n```bash\n{block}```\n"
        )
        .into_bytes();
        let command = overcoil_format::parse(&bytes).command.expect("valid");
        is_agent_routine(&bytes, &command).unwrap()
    }

    #[test]
    fn an_agent_routine_names_a_recipe_profile_or_calls_its_program() {
        assert!(routine("profiles: [codex]\n", "echo hi\n"));
        assert!(routine("", "x=$(claude --print)\n"));
        assert!(!routine("", "echo claude\n"));
        assert!(!routine("", "printf '%s' 'codex'\n"));
        assert!(routine(
            "",
            "if ! claude --print > out.json; then exit 1; fi\n"
        ));
        assert!(routine("", "2> err.log claude --print > out.json\n"));
    }

    #[test]
    fn a_scan_stopped_at_its_bound_is_one_warning_and_an_agent_routine() {
        let within = format!("{}true{}\n", "$(".repeat(MAX_DEPTH), ")".repeat(MAX_DEPTH));
        assert!(codes(&within).is_empty());
        assert!(!routine("", &within));
        // Past the bound nothing is read, a call to Claude Code without a flag it needs
        // included, and the call can't be ruled out.
        let past = format!(
            "{}true{}\nclaude\n",
            "$(".repeat(MAX_DEPTH + 1),
            ")".repeat(MAX_DEPTH + 1)
        );
        assert_eq!(codes(&past), [NESTING_TOO_DEEP]);
        assert!(routine("", &past));
        let bytes = command_file(&past);
        let command = overcoil_format::parse(&bytes).command.expect("valid");
        let found = scan(&bytes, &command).unwrap();
        let opening = 2 * MAX_DEPTH + 1;
        assert_eq!(
            (found[0].span.start, found[0].span.end),
            (
                command.run.span.start + opening as u64,
                command.run.span.end
            )
        );
        assert_eq!(found[0].severity, Severity::Warning);
        // The message names the constructs that count beyond substitutions, and claims only
        // that the commands past the stop went unread: the advisories about URLs and
        // credential-looking text still read that part.
        assert_eq!(
            found[0].message,
            format!(
                "The script opens more than {MAX_DEPTH} constructs inside each other here, counting substitutions, groups, quotes and here-document bodies among others, so Overcoil read its commands no further: the commands from here to the end of the Run block weren\u{2019}t read, and get no findings and no notes about the programs they run."
            )
        );
        // Groups count as substitutions do.
        let groups = format!(
            "{}true{}\nclaude\n",
            "(".repeat(MAX_DEPTH + 1),
            ")".repeat(MAX_DEPTH + 1)
        );
        assert_eq!(codes(&groups), [NESTING_TOO_DEEP]);
    }

    #[test]
    fn an_agent_routine_calls_its_program_through_a_wrapper() {
        assert!(routine("", "X=1 time claude --print > out.json\n"));
        assert!(routine("", "exec claude --print\n"));
        assert!(!routine("", "command -v claude > /dev/null\n"));
        assert!(!routine("", "args=(claude --print)\n"));
    }

    #[test]
    fn an_agent_routine_is_read_from_the_commands_bash_runs() {
        // A word after a substitution or a brace word is that command's argument, and a name
        // split by a line continuation is read joined, as Bash reads both.
        assert!(!routine("", "echo $(date) claude --print\n"));
        assert!(!routine("", "echo `date` {} codex exec\n"));
        assert!(routine("", "cl\\\naude --print\n"));
        assert!(routine("", "x=$(co\\\ndex exec)\n"));
        assert!(!routine("", "echo 'cl\\\naude'\n"));
    }

    #[test]
    fn a_redirection_between_a_wrapper_and_its_invocation_is_the_invocation_s() {
        assert_eq!(
            codes(&format!("nohup 0< prompt.txt {CLEAN} > out.json\n")),
            [READS_EXTERNAL_FILE]
        );
        assert_eq!(
            codes(&format!("nohup 2> err.log {CLEAN}\n")),
            [OUTPUT_UNCAPTURED]
        );
    }

    #[test]
    fn a_line_continuation_joins_the_flags_of_one_invocation() {
        let block = "claude --print \\\n  --output-format json \\\n  --permission-prompts none \\\n  --permission-mode plan --setting-sources '' --strict-mcp-config > out.json\n";
        assert_eq!(codes(block), Vec::<String>::new());
    }

    #[test]
    fn a_command_substitution_captures_standard_output() {
        assert_eq!(codes(&format!("x=$({CLEAN})\n")), Vec::<String>::new());
        assert_eq!(codes(&format!("{CLEAN}\n")), [OUTPUT_UNCAPTURED]);
    }

    #[test]
    fn a_redirection_of_another_descriptor_captures_nothing() {
        assert_eq!(codes(&format!("{CLEAN} 2> err.log\n")), [OUTPUT_UNCAPTURED]);
        assert_eq!(
            codes(&format!("{CLEAN} 1> out.json\n")),
            Vec::<String>::new()
        );
        assert_eq!(
            codes(&format!("{CLEAN} >> out.json\n")),
            Vec::<String>::new()
        );
    }

    #[test]
    fn a_name_inside_quotes_or_a_here_document_is_not_a_command_word() {
        assert_eq!(
            codes("printf '%s' 'claude; claude'\n"),
            Vec::<String>::new()
        );
        assert_eq!(
            codes("cat <<'EOF' > notes.txt\nclaude --resume\nEOF\n"),
            Vec::<String>::new()
        );
        assert_eq!(
            codes("cat <<-EOF > notes.txt\n\tclaude\n\tEOF\nclaude\n").len(),
            8,
            "the scan resumes after the delimiter line"
        );
    }

    #[test]
    fn assignments_before_the_command_word_are_skipped_and_paths_are_reduced() {
        assert_eq!(
            codes(&format!(
                "FOO=1 BAR=\"a b\" /home/u/.local/bin/{CLEAN} > o\n"
            )),
            Vec::<String>::new()
        );
        assert_eq!(
            codes("\"claude\" > o\n"),
            [
                "agent_cli_non_interactive",
                "agent_cli_machine_output",
                "agent_cli_never_waits",
                WRITE_MODE,
                READS_EXTERNAL_FILE,
                READS_EXTERNAL_FILE,
                INSTRUCTION_FILES
            ]
        );
    }

    #[test]
    fn a_prompting_flag_without_values_is_reported_wherever_it_appears() {
        let bytes = command_file(&format!("{CLEAN} -r --resume > o\n"));
        let command = overcoil_format::parse(&bytes).command.unwrap();
        let found = scan(&bytes, &command).unwrap();
        assert_eq!(found.len(), 2);
        assert!(found.iter().all(|finding| finding.code == PROMPTING_FLAG));
        assert!(found[0].span.start < found[1].span.start);
        let text = |finding: &Finding| {
            String::from_utf8_lossy(&bytes[finding.span.start as usize..finding.span.end as usize])
                .into_owned()
        };
        assert_eq!(text(&found[0]), "-r");
        assert_eq!(text(&found[1]), "--resume");
    }

    #[test]
    fn each_group_of_one_id_is_its_own_finding_with_its_own_why() {
        let recipe = recipes::recipe("claude-code").unwrap().unwrap();
        let groups: Vec<_> = recipe
            .required_flags
            .iter()
            .filter(|group| group.id == "own_configuration")
            .collect();
        assert!(groups.len() > 1, "{groups:?}");
        let call =
            "claude --print --output-format json --permission-prompts none --permission-mode plan";
        let bytes = command_file(&format!("{call} > o\n"));
        let command = overcoil_format::parse(&bytes).command.unwrap();
        let found: Vec<Finding> = scan(&bytes, &command)
            .unwrap()
            .into_iter()
            .filter(|finding| finding.code == READS_EXTERNAL_FILE)
            .collect();
        assert_eq!(found.len(), groups.len(), "{found:?}");
        for (finding, group) in found.iter().zip(&groups) {
            assert!(finding.message.contains(&group.why), "{}", finding.message);
        }
        // Satisfying one group leaves the others' findings, and only them.
        for (satisfied, group) in groups.iter().enumerate() {
            let alternative = &group.any_of[0];
            let flag = alternative.flag.as_deref().unwrap();
            let words = match &alternative.values {
                Some(values) if values[0].is_empty() => format!("{flag} ''"),
                Some(values) => format!("{flag} {}", values[0]),
                None => flag.to_owned(),
            };
            let bytes = command_file(&format!("{call} {words} > o\n"));
            let command = overcoil_format::parse(&bytes).command.unwrap();
            let left: Vec<String> = scan(&bytes, &command)
                .unwrap()
                .into_iter()
                .filter(|finding| finding.code == READS_EXTERNAL_FILE)
                .map(|finding| finding.message)
                .collect();
            assert_eq!(left.len(), groups.len() - 1, "{words}: {left:?}");
            for (other, group) in groups.iter().enumerate() {
                let reported = left.iter().any(|message| message.contains(&group.why));
                assert_eq!(reported, other != satisfied, "{words}: {left:?}");
            }
        }
    }

    #[test]
    fn a_value_flag_needs_its_value() {
        assert_eq!(
            codes(&format!("{} > o\n", CLEAN.replace("json", "text"))),
            ["agent_cli_machine_output"]
        );
        assert_eq!(
            codes(&format!("{} > o\n", CLEAN.replace(" json", ""))),
            ["agent_cli_machine_output"]
        );
    }

    #[test]
    fn segments_split_at_every_separator() {
        let block = format!(
            "true && {CLEAN} > o || false; {{ codex exec --json -s read-only --ignore-user-config -c approval_policy=never --output-last-message o; }}\n"
        );
        assert_eq!(codes(&block), [INSTRUCTION_FILES]);
    }

    #[test]
    fn an_args_list_is_the_word_args_then_a_colon_or_equals_and_a_bracket() {
        let lists = |text: &str| -> Vec<String> {
            args_lists(text.as_bytes())
                .into_iter()
                .map(|(start, end)| text[start..end].to_owned())
                .collect()
        };
        assert_eq!(lists(r#"{"args": ["a", "b"]}"#), [r#"args": ["a", "b"]"#]);
        assert_eq!(lists("args = [\"a\"]"), ["args = [\"a\"]"]);
        assert_eq!(lists(r#"{\"args\":[\"a\"]}"#), [r#"args\":[\"a\"]"#]);
        assert_eq!(lists("{args: [$t]"), ["args: [$t]"]);
        assert_eq!(lists("args: [\"a\", "), ["args: [\"a\", "]);
        for text in [
            "--args: [a]",
            "$args: [a]",
            "xargs: [a]",
            "argsx: [a]",
            "args=(a)",
        ] {
            assert_eq!(lists(text), Vec::<String>::new(), "{text}");
        }
    }

    #[test]
    fn a_mention_reads_the_name_whole_and_ignores_quotes() {
        let secrets = ["TOKEN", "KEY"];
        assert_eq!(
            mentions(b"'$TOKEN' \"${KEY}\" $TOKEN", &secrets),
            ["TOKEN", "KEY"]
        );
        assert_eq!(
            mentions(b"$TOKEN_2 ${TOKENS} $$ $", &secrets),
            Vec::<&str>::new()
        );
    }

    #[test]
    fn a_slash_command_is_a_name_after_one_slash() {
        assert_eq!(slash_command(b"/ticket fix it"), Some(7));
        assert_eq!(slash_command(b"/prompts:review-2_x"), Some(19));
        for text in [&b"/tmp/notes"[..], b"/1x", b"/", b"ticket", b"//x", b"/x."] {
            assert_eq!(
                slash_command(text),
                None,
                "{}",
                String::from_utf8_lossy(text)
            );
        }
    }

    /// A message quotes at most the bound of the file's text, ending at a character boundary
    /// and marked as cut, and quotes text within the bound whole.
    #[test]
    fn a_message_quotes_long_file_text_cut_to_the_bound() {
        let messages = |block: &str| -> Vec<String> {
            let bytes = command_file(block);
            let command = overcoil_format::parse(&bytes).command.expect("valid");
            scan(&bytes, &command)
                .unwrap()
                .into_iter()
                .filter(|finding| finding.code == READS_EXTERNAL_FILE)
                .map(|finding| finding.message)
                .collect()
        };
        let whole = "p".repeat(QUOTED_BYTES);
        let found = messages(&format!("{CLEAN} > o < {whole}\n"));
        assert!(
            found
                .iter()
                .any(|message| message
                    .contains(&format!("reads its prompt from {whole}. The approval"))),
            "{found:?}"
        );
        // A three-byte character straddling the bound is left out whole.
        let long = format!("{}\u{20ac}tail", "p".repeat(QUOTED_BYTES - 1));
        let found = messages(&format!("{CLEAN} > o < {long}\n"));
        let cut = format!("{}\u{2026}", "p".repeat(QUOTED_BYTES - 1));
        assert!(
            found
                .iter()
                .any(|message| message
                    .contains(&format!("reads its prompt from {cut}. The approval"))),
            "{found:?}"
        );
        let name = format!("/{}", "s".repeat(QUOTED_BYTES));
        let found = messages(&format!("{CLEAN} > o \"{name} now\"\n"));
        let cut = format!("{}\u{2026}", &name[..QUOTED_BYTES]);
        assert!(
            found
                .iter()
                .any(|message| message.contains(&format!("slash command {cut}: "))),
            "{found:?}"
        );
    }

    #[test]
    fn standard_input_from_a_file_is_found_attached_or_apart() {
        let bytes = command_file(&format!(
            "{CLEAN} > o <prompt.md\n{CLEAN} > o < \"$PROMPT_FILE\"\n"
        ));
        let command = overcoil_format::parse(&bytes).command.unwrap();
        let found = scan(&bytes, &command).unwrap();
        let text = |finding: &Finding| {
            String::from_utf8_lossy(&bytes[finding.span.start as usize..finding.span.end as usize])
                .into_owned()
        };
        let spans: Vec<String> = found.iter().map(text).collect();
        assert_eq!(spans, ["<prompt.md", "< \"$PROMPT_FILE\""]);
        assert!(
            found
                .iter()
                .all(|finding| finding.code == READS_EXTERNAL_FILE)
        );
    }

    #[test]
    fn every_finding_about_what_an_agent_may_do_says_it_was_not_traced() {
        let bytes = "---\novercoil: 1\nid: \"3f2a1b0c-9d8e-4f7a-8b6c-5d4e3f2a1b0c\"\nname: t\ntitle: T\nrisk: confirm\ncwd: /tmp\nenv:\n  REPORT_TOKEN: {secret: fake_report_token}\nprofiles: [claude-code]\n---\n\n# T\n\n## Run\n\n```bash\necho '{\"args\": [\"$REPORT_TOKEN\"]}' > m.json\nclaude --print --output-format json --permission-prompts none --dangerously-skip-permissions --mcp-config m.json > o <<'P'\n/ticket go\nP\n```\n".as_bytes();
        let command = overcoil_format::parse(bytes).command.expect("valid");
        let found = scan(bytes, &command).unwrap();
        let codes: Vec<&str> = found.iter().map(|finding| finding.code.as_str()).collect();
        assert_eq!(
            codes,
            [
                SECRET_IN_MCP_ARGS,
                WRITE_MODE,
                READS_EXTERNAL_FILE,
                READS_EXTERNAL_FILE,
                INSTRUCTION_FILES,
                UNRESTRICTED,
                READS_EXTERNAL_FILE
            ]
        );
        for finding in &found {
            assert!(finding.message.ends_with(NOT_TRACED), "{}", finding.message);
        }
        assert!(found[0].message.contains("REPORT_TOKEN"));
    }

    #[test]
    fn an_invocation_gets_one_note_after_the_warnings_unless_it_turns_the_reading_off() {
        let bytes = command_file(&format!(
            "{CLEAN} > o\nclaude > o\nclaude --restricted > o\ncodex exec --json -s read-only --ignore-user-config -c approval_policy=never --output-last-message o\ncodex exec --json -s read-only --ignore-user-config -c approval_policy=never -c project_doc_max_bytes=0 --output-last-message o\n"
        ));
        let command = overcoil_format::parse(&bytes).command.expect("valid");
        let found = scan(&bytes, &command).unwrap();
        let notes: Vec<&Finding> = found
            .iter()
            .filter(|finding| finding.code == INSTRUCTION_FILES)
            .collect();
        let lines: Vec<usize> = notes
            .iter()
            .map(|note| {
                bytes[..note.span.start as usize]
                    .iter()
                    .filter(|&&byte| byte == b'\n')
                    .count()
            })
            .collect();
        let first = bytes
            .windows(CLEAN.len())
            .position(|window| window == CLEAN.as_bytes())
            .map(|start| bytes[..start].iter().filter(|&&byte| byte == b'\n').count())
            .unwrap();
        assert_eq!(lines, [first + 1, first + 3], "the second and fourth lines");
        for note in &notes {
            assert_eq!(note.severity, Severity::Note);
            assert!(note.message.ends_with(NOT_TRACED), "{}", note.message);
        }
        assert!(notes[0].message.contains("CLAUDE.md"));
        assert!(notes[1].message.contains("AGENTS.md"));
        for finding in found.iter().filter(|f| f.code != INSTRUCTION_FILES) {
            assert_eq!(finding.severity, Severity::Warning, "{}", finding.code);
        }
        // A note sorts after every warning that shares its start.
        for pair in found.windows(2) {
            if pair[0].span.start == pair[1].span.start {
                assert!(pair[1].severity == Severity::Note || pair[0].severity != Severity::Note);
            }
        }
        assert!(
            found.iter().any(|f| f.code != INSTRUCTION_FILES
                && Some(f.span.start) == notes.first().map(|n| n.span.start)),
            "the bare call has warnings at the same word, which the order puts first"
        );
    }

    #[test]
    fn a_protected_name_is_reported_with_its_escaped_pointer() {
        assert_eq!(pointer_token("A/B~C"), "A~1B~0C");
    }
}
