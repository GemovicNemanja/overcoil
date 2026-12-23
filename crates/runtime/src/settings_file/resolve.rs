//! One read of the settings file against the catalogue (`spec/storage/settings-file.md`, keys and
//! sections, scopes, precedence and validation), with no I/O: the bytes, the commands, folders,
//! clients and schedules the runtime knows, and the read before, in; each valid line by key and
//! scope and every problem with its line out.
//!
//! A safety line is read and checked like any other, but nothing here applies it: a safety key's
//! value in force is the signed chain's, its latest `setting_change` for the key and scope, which
//! [`Known::safety`] carries in, or the key's default (`settings-file.md`, safety values).

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

use overcoil_format::subset::{self, Entry, Value};
use overcoil_protocol::ops::{SettingsProblem, SettingsProblemReason};
use overcoil_protocol::settings::{
    Catalogue, Class, Combine, Key, Kind, MAX_SCOPE_ENTRIES, Scope, SettingValue, Strict, catalogue,
};
use serde_json::Value as Json;

/// Where a line is set: the file's top level, or one entry of a scope's section, named as the
/// file names it.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Target {
    Global,
    Command(String),
    Folder(String),
    Client(String),
    Schedule(String),
}

impl Target {
    fn new(scope: Scope, name: &str) -> Self {
        let name = name.to_owned();
        match scope {
            Scope::Global => Self::Global,
            Scope::Command => Self::Command(name),
            Scope::Folder => Self::Folder(name),
            Scope::Client => Self::Client(name),
            Scope::Schedule => Self::Schedule(name),
        }
    }

    pub fn scope(&self) -> Scope {
        match self {
            Self::Global => Scope::Global,
            Self::Command(_) => Scope::Command,
            Self::Folder(_) => Scope::Folder,
            Self::Client(_) => Scope::Client,
            Self::Schedule(_) => Scope::Schedule,
        }
    }

    /// What the file writes before a key of this target: nothing at the top level,
    /// `commands.<ID>.` in a command's entry.
    pub fn prefix(&self) -> String {
        match self {
            Self::Global => String::new(),
            Self::Command(name)
            | Self::Folder(name)
            | Self::Client(name)
            | Self::Schedule(name) => {
                format!("{}.{name}.", self.scope().section().unwrap_or_default())
            }
        }
    }
}

/// What a run, a command or a client is, for the values that apply to it: each scope it belongs
/// to, by the name the file uses.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Context<'a> {
    pub command: Option<&'a str>,
    pub folder: Option<&'a str>,
    pub client: Option<&'a str>,
    pub schedule: Option<&'a str>,
}

impl Context<'_> {
    /// The scope entries that apply, most specific first, in the catalogue's order of scopes.
    fn targets(&self) -> Vec<Target> {
        [
            self.command.map(|name| Target::Command(name.to_owned())),
            self.folder.map(|name| Target::Folder(name.to_owned())),
            self.client.map(|name| Target::Client(name.to_owned())),
            self.schedule.map(|name| Target::Schedule(name.to_owned())),
        ]
        .into_iter()
        .flatten()
        .collect()
    }

    fn of(target: &Target) -> Context<'_> {
        match target {
            Target::Global => Context::default(),
            Target::Command(name) => Context {
                command: Some(name),
                ..Context::default()
            },
            Target::Folder(name) => Context {
                folder: Some(name),
                ..Context::default()
            },
            Target::Client(name) => Context {
                client: Some(name),
                ..Context::default()
            },
            Target::Schedule(name) => Context {
                schedule: Some(name),
                ..Context::default()
            },
        }
    }
}

/// One valid line: its value and the line it is on, from 1.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Line {
    pub value: SettingValue,
    pub line: u64,
}

/// The commands, folders, clients and schedules the runtime knows, which a scope's entry must
/// name: commands and schedules by ID, folders and clients by the names the app shows; each
/// safety value the chain records for a key and scope; the account's home folder, which a
/// folder's `path` may start with as `~/`; and, for each connected client, the capabilities a
/// decision of its own may grant it or withdraw from it.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Known {
    pub commands: BTreeSet<String>,
    pub folders: BTreeSet<String>,
    pub clients: BTreeSet<String>,
    pub schedules: BTreeSet<String>,
    pub safety: Recorded,
    pub home: Option<PathBuf>,
    pub changeable: BTreeMap<String, Changeable>,
}

/// What the file may change of one connected client's capabilities: those granted apart that it
/// may be granted, by its kind and enrollment, and that a client may ask for; and those granted
/// apart that it holds. The capabilities its enrollment granted change only with a new
/// connection (`spec/policy/decisions.md`, capabilities granted apart).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Changeable {
    pub grantable: BTreeSet<String>,
    pub withdrawable: BTreeSet<String>,
}

/// The keys the records that register a folder, enroll a client and grant a capability decide:
/// the safety keys whose scopes hold no `global` (`spec/storage/settings-file.md`, folders and
/// clients).
pub fn decided_by_records(key: &Key) -> bool {
    key.class == Class::Safety && !key.takes(Scope::Global)
}

/// A folder's `path` as the runtime reads it: `~` and a path starting `~/` from the account's
/// home folder, and any other text as written.
pub fn expand_home(path: &str, home: Option<&Path>) -> String {
    let rest = match path.strip_prefix('~') {
        Some("") => Some(""),
        Some(rest) if rest.starts_with('/') => Some(rest),
        _ => None,
    };
    match (rest, home) {
        (Some(rest), Some(home)) => format!("{}{rest}", home.to_string_lossy()),
        _ => path.to_owned(),
    }
}

/// The safety value the chain records for each key and scope it has a `setting_change` in force
/// for; a key and scope it holds none for take the default.
pub type Recorded = BTreeMap<(String, Target), SettingValue>;

impl Known {
    fn names(&self, target: &Target) -> bool {
        match target {
            Target::Global => true,
            Target::Command(name) => self.commands.contains(name),
            Target::Folder(name) => self.folders.contains(name),
            Target::Client(name) => self.clients.contains(name),
            Target::Schedule(name) => self.schedules.contains(name),
        }
    }
}

/// What one read of a file that is YAML in the subset found: each valid line by key and target,
/// and every problem, in the file's order.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Read {
    lines: BTreeMap<(String, Target), Line>,
    pub problems: Vec<SettingsProblem>,
    /// The safety values the chain recorded when the file was read.
    safety: Recorded,
}

impl Read {
    /// A read that found no line, with the safety values `known` carries.
    pub fn empty(known: &Known) -> Self {
        Self {
            safety: known.safety.clone(),
            ..Self::default()
        }
    }

    /// The valid line for `key` at `target`, if the file has one.
    pub fn line(&self, key: &str, target: &Target) -> Option<&Line> {
        self.lines.get(&(key.to_owned(), target.clone()))
    }

    /// A power assertion can be needed between two changes of a run's state.
    /// Look only at this preference's contiguous range on the hot path.
    pub(super) fn awake_requested(&self) -> bool {
        let key = super::keys::KEEP_MAC_AWAKE;
        self.lines
            .range((key.to_owned(), Target::Global)..)
            .take_while(|((name, _), _)| name == key)
            .any(|(_, line)| line.value.as_bool() == Some(true))
    }

    /// Every valid line, by key and target.
    pub fn lines(&self) -> impl Iterator<Item = (&str, &Target, &Line)> {
        self.lines
            .iter()
            .map(|((key, target), line)| (key.as_str(), target, line))
    }

    /// The value of `key` in force for `context` (`settings-file.md`, precedence): for a
    /// preference that combines `most_specific`, the first line of the command's, folder's,
    /// client's and schedule's entries, then the top level's, then the default; for one that
    /// combines `smallest`, the smallest of those lines and the top level's value; for a safety
    /// key, the strictest value in force of the top level and each scope that applies, a
    /// command's approved looser value standing in for the top level's, which no line changes.
    /// None for a key the catalogue doesn't name, or one with no default and no line.
    pub fn value(&self, key: &str, context: &Context) -> Option<SettingValue> {
        let entry = catalogue().key(key)?;
        if entry.class == Class::Safety {
            let targets = context.targets();
            let (commands, others): (Vec<Target>, Vec<Target>) = targets
                .into_iter()
                .filter(|target| entry.takes(target.scope()))
                .partition(|target| matches!(target, Target::Command(_)));
            let base = commands.first().map_or(Target::Global, Clone::clone);
            return others.iter().fold(
                safety_in_force(entry, &base, &self.safety),
                |value, target| {
                    let scoped = safety_in_force(entry, target, &self.safety);
                    match (value, scoped) {
                        (Some(value), Some(scoped)) if looser(entry, &value, &scoped) => {
                            Some(scoped)
                        }
                        (value, scoped) => value.or(scoped),
                    }
                },
            );
        }
        let global = self
            .line(key, &Target::Global)
            .map(|line| line.value.clone())
            .or_else(|| entry.default_in_force());
        let scoped = context
            .targets()
            .into_iter()
            .filter(|target| entry.takes(target.scope()))
            .filter_map(|target| self.line(key, &target).map(|line| line.value.clone()));
        match entry.combine {
            Combine::Smallest => {
                scoped
                    .chain(global)
                    .reduce(|smallest, value| match value.compare(&smallest) {
                        Some(std::cmp::Ordering::Less) => value,
                        _ => smallest,
                    })
            }
            Combine::MostSpecific | Combine::Strictest => scoped.chain(global).next(),
        }
    }
}

/// A safety key's value in force at `target` (`settings-file.md`, precedence): the top level's
/// recorded value or the default; at a scope's entry, the stricter of that and the entry's own
/// recorded value, except that a command's approved looser value applies to that command alone.
pub fn safety_in_force(key: &Key, target: &Target, recorded: &Recorded) -> Option<SettingValue> {
    let at = |target: &Target| recorded.get(&(key.key.clone(), target.clone())).cloned();
    if decided_by_records(key) {
        // What the registrations, enrollments and grants in force give the entry: a folder
        // registered under no current root, and a client not connected, are not.
        return at(target)
            .or_else(|| matches!(key.kind, Kind::Boolean).then_some(SettingValue::Bool(false)));
    }
    let global = at(&Target::Global).or_else(|| key.default_in_force());
    if *target == Target::Global {
        return global;
    }
    let Some(own) = at(target) else {
        return global;
    };
    match global {
        Some(global) if looser(key, &own, &global) && !matches!(target, Target::Command(_)) => {
            Some(global)
        }
        _ => Some(own),
    }
}

/// Whether `value` is looser than `reference` in the key's strict direction.
pub fn looser(key: &Key, value: &SettingValue, reference: &SettingValue) -> bool {
    use std::cmp::Ordering::{Greater, Less};
    let Some(strict) = key.strict else {
        return false;
    };
    match strict {
        Strict::Lower => value.compare(reference) == Some(Greater),
        Strict::Higher => match (&key.kind, value, reference) {
            (Kind::Enum { values }, SettingValue::Text(value), SettingValue::Text(reference)) => {
                let at = |word: &String| values.iter().position(|known| known == word);
                at(value) < at(reference)
            }
            _ => value.compare(reference) == Some(Less),
        },
        Strict::True => {
            *reference == SettingValue::Bool(true) && *value == SettingValue::Bool(false)
        }
        Strict::False => {
            *reference == SettingValue::Bool(false) && *value == SettingValue::Bool(true)
        }
        Strict::Add | Strict::Remove => match (value, reference) {
            (SettingValue::List(value), SettingValue::List(reference)) => {
                let (fewer, more) = if strict == Strict::Add {
                    (value, reference)
                } else {
                    (reference, value)
                };
                more.iter().any(|item| !fewer.contains(item))
            }
            _ => value != reference,
        },
        Strict::Unchanged => value != reference,
    }
}

/// A rule between two keys (`settings-file.md`, validation): `lesser`'s value and `greater`'s
/// must satisfy `holds`.
struct Rule {
    lesser: &'static str,
    greater: &'static str,
    holds: fn(&SettingValue, &SettingValue) -> bool,
}

/// The rules between keys, so a Touch ID answer is never too late for its dialog or its
/// confirmation (`spec/policy/presence.md`), and one stream can't use up the output budget.
const RULES: [Rule; 3] = [
    Rule {
        lesser: "presence.dialog_seconds",
        greater: "presence.challenge_seconds",
        holds: |dialog, challenge| match (dialog, challenge) {
            (SettingValue::Integer(dialog), SettingValue::Integer(challenge)) => {
                dialog.saturating_add(10) <= *challenge
            }
            _ => true,
        },
    },
    Rule {
        lesser: "presence.challenge_seconds",
        greater: "confirmations.lifetime_seconds",
        holds: |challenge, lifetime| match (challenge, lifetime) {
            (SettingValue::Integer(challenge), SettingValue::Integer(lifetime)) => {
                challenge <= lifetime
            }
            _ => true,
        },
    },
    Rule {
        lesser: "runs.capture_per_stream",
        greater: "retention.output_budget",
        holds: |capture, budget| match (capture, budget) {
            (SettingValue::Size(capture), SettingValue::Size(budget)) => {
                capture.saturating_mul(8) <= *budget
            }
            _ => true,
        },
    },
];

/// The keys every rule names, for the catalogue's tests.
pub fn rule_keys() -> impl Iterator<Item = &'static str> {
    RULES.iter().flat_map(|rule| [rule.lesser, rule.greater])
}

/// The 1-based line of the byte at `offset`.
pub(super) fn line_of(bytes: &[u8], offset: u64) -> u64 {
    let end = usize::try_from(offset)
        .unwrap_or(usize::MAX)
        .min(bytes.len());
    let newlines = bytes
        .get(..end)
        .map_or(0, |before| before.iter().filter(|&&b| b == b'\n').count());
    u64::try_from(newlines)
        .unwrap_or(u64::MAX)
        .saturating_add(1)
}

/// A problem of the whole file at `line`.
pub(super) fn whole_file(line: Option<u64>, reason: SettingsProblemReason) -> SettingsProblem {
    SettingsProblem {
        member: None,
        line,
        reason,
        nearest: None,
        other: None,
    }
}

/// Reads `bytes` as the settings file. An empty file, or one of comments alone, has no line and
/// no problem. Bytes that aren't YAML in the format's subset, or whose top level isn't a mapping,
/// are a problem of the whole file, the error. Otherwise every line is checked against the
/// catalogue, `known` and the rules between keys; a line that breaks a rule keeps the value
/// `previous` had for it.
pub fn resolve(
    bytes: &[u8],
    known: &Known,
    previous: Option<&Read>,
) -> Result<Read, SettingsProblem> {
    let root = subset::parse(bytes).map_err(|problem| {
        whole_file(
            Some(line_of(bytes, problem.span.start)),
            SettingsProblemReason::NotYaml,
        )
    })?;
    let entries = match &root.value {
        Value::Null => return Ok(Read::empty(known)),
        Value::Mapping(entries) => entries,
        _ => {
            return Err(whole_file(
                Some(line_of(bytes, root.span.start)),
                SettingsProblemReason::NotAMapping,
            ));
        }
    };
    let mut walker = Walker {
        bytes,
        catalogue: catalogue(),
        known,
        read: Read::empty(known),
    };
    for entry in entries {
        match Scope::of_section(&entry.key) {
            Some(scope) => walker.scope_section(scope, entry),
            None => walker.member(&Target::Global, "", entry),
        }
    }
    walker.scoped_lines();
    walker.records_lines();
    walker.rules(previous);
    let mut read = walker.read;
    // Each pass found its problems in the file's order; together they are put back in it.
    read.problems.sort_by_key(|problem| problem.line);
    Ok(read)
}

/// Walks the file's mappings into lines, noting each problem.
struct Walker<'a> {
    bytes: &'a [u8],
    catalogue: &'a Catalogue,
    known: &'a Known,
    read: Read,
}

impl Walker<'_> {
    fn problem(&mut self, member: String, at: u64, reason: SettingsProblemReason) {
        self.problem_with(member, at, reason, None, None);
    }

    fn problem_with(
        &mut self,
        member: String,
        at: u64,
        reason: SettingsProblemReason,
        nearest: Option<String>,
        other: Option<String>,
    ) {
        self.read.problems.push(SettingsProblem {
            member: Some(member),
            line: Some(line_of(self.bytes, at)),
            reason,
            nearest,
            other,
        });
    }

    /// One entry of a mapping at `prefix` within `target`: a key's line, a group of keys, or
    /// something the catalogue doesn't name there.
    fn member(&mut self, target: &Target, prefix: &str, entry: &Entry) {
        let path = if prefix.is_empty() {
            entry.key.clone()
        } else {
            format!("{prefix}.{}", entry.key)
        };
        let shown = format!("{}{path}", target.prefix());
        if let Some(key) = self.catalogue.key(&path) {
            if !key.takes(target.scope()) {
                self.problem(
                    shown,
                    entry.key_span.start,
                    SettingsProblemReason::OutOfScope,
                );
                return;
            }
            match key.kind.parse(&to_json(&entry.value.value)) {
                Some(value) => {
                    let line = line_of(self.bytes, entry.key_span.start);
                    self.read
                        .lines
                        .insert((path, target.clone()), Line { value, line });
                }
                None => self.problem(
                    shown,
                    entry.value.span.start,
                    SettingsProblemReason::InvalidValue,
                ),
            }
            return;
        }
        if self.catalogue.is_group(&path) {
            match &entry.value.value {
                // A section with nothing under it holds no line.
                Value::Null => {}
                Value::Mapping(entries) => {
                    for inner in entries {
                        self.member(target, &path, inner);
                    }
                }
                _ => self.problem(
                    shown,
                    entry.value.span.start,
                    SettingsProblemReason::NotAMapping,
                ),
            }
            return;
        }
        // A retired key is no misspelling of another.
        let nearest = match self.catalogue.retired(&path) {
            Some(_) => None,
            None => nearest(self.catalogue, &path, target.scope()),
        };
        self.problem_with(
            shown,
            entry.key_span.start,
            SettingsProblemReason::UnknownMember,
            nearest,
            None,
        );
    }

    /// A scope's section: each entry names a command, folder, client or schedule the runtime
    /// knows, at most [`MAX_SCOPE_ENTRIES`] of them. A folder the runtime doesn't know is read
    /// when its entry gives a `path`, which asks to add it.
    fn scope_section(&mut self, scope: Scope, section: &Entry) {
        let entries = match &section.value.value {
            Value::Null => return,
            Value::Mapping(entries) => entries,
            _ => {
                self.problem(
                    section.key.clone(),
                    section.value.span.start,
                    SettingsProblemReason::NotAMapping,
                );
                return;
            }
        };
        for (index, entry) in entries.iter().enumerate() {
            let shown = format!("{}.{}", section.key, entry.key);
            if index >= MAX_SCOPE_ENTRIES {
                // One problem for the section, at its first entry past the bound.
                if index == MAX_SCOPE_ENTRIES {
                    self.problem(
                        shown,
                        entry.key_span.start,
                        SettingsProblemReason::TooManyEntries,
                    );
                }
                continue;
            }
            let target = Target::new(scope, &entry.key);
            let asks_for_a_folder = scope == Scope::Folder
                && matches!(&entry.value.value, Value::Mapping(inner)
                    if inner.iter().any(|member| member.key == "path"));
            if !self.known.names(&target) && !asks_for_a_folder {
                self.problem(
                    shown,
                    entry.key_span.start,
                    SettingsProblemReason::UnknownEntry,
                );
                continue;
            }
            match &entry.value.value {
                Value::Null => {}
                Value::Mapping(inner) => {
                    for member in inner {
                        self.member(&target, "", member);
                    }
                }
                _ => self.problem(
                    shown,
                    entry.value.span.start,
                    SettingsProblemReason::NotAMapping,
                ),
            }
        }
    }

    /// The scope entries' lines against the top level: a cap above the top level's value has no
    /// effect, and a safety line looser than the global value in force in a folder's, client's
    /// or schedule's entry is not applied. Neither is kept.
    fn scoped_lines(&mut self) {
        let mut dropped = Vec::new();
        for ((name, target), line) in &self.read.lines {
            let Some(key) = self.catalogue.key(name) else {
                continue;
            };
            if *target == Target::Global || !key.takes(Scope::Global) {
                continue;
            }
            let reason = match key.combine {
                Combine::Smallest => {
                    let global = self
                        .read
                        .line(name, &Target::Global)
                        .map(|line| line.value.clone())
                        .or_else(|| key.default_in_force());
                    global
                        .filter(|global| {
                            line.value.compare(global) == Some(std::cmp::Ordering::Greater)
                        })
                        .map(|_| SettingsProblemReason::NoEffect)
                }
                Combine::Strictest
                    if matches!(
                        target,
                        Target::Folder(_) | Target::Client(_) | Target::Schedule(_)
                    ) =>
                {
                    safety_in_force(key, &Target::Global, &self.known.safety)
                        .filter(|global| looser(key, &line.value, global))
                        .map(|_| SettingsProblemReason::LooserThanGlobal)
                }
                _ => None,
            };
            if let Some(reason) = reason {
                dropped.push((name.clone(), target.clone(), line.line, reason));
            }
        }
        for (name, target, line, reason) in dropped {
            self.read.lines.remove(&(name.clone(), target.clone()));
            self.read.problems.push(SettingsProblem {
                member: Some(format!("{}{name}", target.prefix())),
                line: Some(line),
                reason,
                nearest: None,
                other: None,
            });
        }
    }

    /// The folders' and clients' lines against the registrations, enrollments and grants in
    /// force (`spec/storage/settings-file.md`, folders and clients): a line asking for what only
    /// the app does is not applied, with the problem `needs_the_app`. That is a registered
    /// folder's `path` other than its own, a client not connected marked `connected`, and a
    /// `capabilities` list of a client not connected, or one that adds or removes a capability no
    /// decision of its own grants or withdraws, which the problem names as `other`. A `path` that
    /// isn't absolute once `~` is read is `invalid_value`.
    fn records_lines(&mut self) {
        let mut dropped = Vec::new();
        for ((name, target), line) in &self.read.lines {
            let Some(key) = self
                .catalogue
                .key(name)
                .filter(|key| decided_by_records(key))
            else {
                continue;
            };
            let in_force = safety_in_force(key, target, &self.known.safety);
            // For a client's `capabilities`, the first capability the line adds that no decision
            // of its own grants, else the first it removes that none withdraws: the one only the
            // app can change, which the problem names as `other`.
            let mut only_the_app = None;
            let reason = match (name.as_str(), &line.value, in_force) {
                ("path", SettingValue::Text(path), in_force) => {
                    let expanded = expand_home(path, self.known.home.as_deref());
                    let trimmed = match expanded.trim_end_matches('/') {
                        "" => "/",
                        trimmed => trimmed,
                    };
                    match in_force {
                        Some(SettingValue::Text(registered)) if registered != trimmed => {
                            Some(SettingsProblemReason::NeedsTheApp)
                        }
                        _ if !Path::new(&expanded).is_absolute() => {
                            Some(SettingsProblemReason::InvalidValue)
                        }
                        _ => None,
                    }
                }
                ("connected", SettingValue::Bool(true), Some(SettingValue::Bool(false))) => {
                    Some(SettingsProblemReason::NeedsTheApp)
                }
                ("capabilities", SettingValue::List(asked), Some(SettingValue::List(held))) => {
                    let changeable = match target {
                        Target::Client(client) => self.known.changeable.get(client),
                        _ => None,
                    };
                    match changeable {
                        Some(changeable) => {
                            only_the_app = asked
                                .iter()
                                .filter(|capability| !held.contains(capability))
                                .find(|added| !changeable.grantable.contains(*added))
                                .or_else(|| {
                                    held.iter()
                                        .filter(|capability| !asked.contains(capability))
                                        .find(|removed| !changeable.withdrawable.contains(*removed))
                                })
                                .cloned();
                            only_the_app
                                .is_some()
                                .then_some(SettingsProblemReason::NeedsTheApp)
                        }
                        None => Some(SettingsProblemReason::NeedsTheApp),
                    }
                }
                ("capabilities", _, _) => Some(SettingsProblemReason::NeedsTheApp),
                _ => None,
            };
            if let Some(reason) = reason {
                dropped.push((
                    name.clone(),
                    target.clone(),
                    line.line,
                    reason,
                    only_the_app,
                ));
            }
        }
        for (name, target, line, reason, other) in dropped {
            self.read.lines.remove(&(name.clone(), target.clone()));
            self.read.problems.push(SettingsProblem {
                member: Some(format!("{}{name}", target.prefix())),
                line: Some(line),
                reason,
                nearest: None,
                other,
            });
        }
    }

    /// The value in force of `name` at `target` while the rules are checked: a safety key's
    /// value in force, a preference's from this read.
    fn in_force(&self, name: &str, target: &Target) -> Option<SettingValue> {
        let key = self.catalogue.key(name)?;
        match key.class {
            Class::Safety => safety_in_force(key, target, &self.known.safety),
            Class::Preference => self.read.value(name, &Context::of(target)),
        }
    }

    /// Each rule between keys, checked for each line of either key against the other's value
    /// in force at the line's target. A line that breaks one keeps the value it had: `previous`'s
    /// line, or none.
    fn rules(&mut self, previous: Option<&Read>) {
        for rule in &RULES {
            for (own, other, own_is_lesser) in [
                (rule.lesser, rule.greater, true),
                (rule.greater, rule.lesser, false),
            ] {
                let lines: Vec<(Target, Line)> = self
                    .read
                    .lines
                    .iter()
                    .filter(|((name, _), _)| name == own)
                    .map(|((_, target), line)| (target.clone(), line.clone()))
                    .collect();
                for (target, line) in lines {
                    let Some(against) = self.in_force(other, &target) else {
                        continue;
                    };
                    let holds = if own_is_lesser {
                        (rule.holds)(&line.value, &against)
                    } else {
                        (rule.holds)(&against, &line.value)
                    };
                    if holds {
                        continue;
                    }
                    let slot = (own.to_owned(), target.clone());
                    match previous.and_then(|previous| previous.lines.get(&slot)) {
                        Some(had) => {
                            self.read.lines.insert(slot, had.clone());
                        }
                        None => {
                            self.read.lines.remove(&slot);
                        }
                    }
                    self.read.problems.push(SettingsProblem {
                        member: Some(format!("{}{own}", target.prefix())),
                        line: Some(line.line),
                        reason: SettingsProblemReason::BreaksRule,
                        nearest: None,
                        other: Some(other.to_owned()),
                    });
                }
            }
        }
    }
}

/// A node as the JSON value its type is checked against.
pub(crate) fn to_json(value: &Value) -> Json {
    match value {
        Value::Null => Json::Null,
        Value::Bool(value) => Json::Bool(*value),
        Value::Integer(value) => Json::from(*value),
        Value::Number(value) => {
            serde_json::Number::from_f64(*value).map_or(Json::Null, Json::Number)
        }
        Value::String(text) => Json::String(text.clone()),
        Value::Sequence(items) => {
            Json::Array(items.iter().map(|item| to_json(&item.value)).collect())
        }
        Value::Mapping(entries) => Json::Object(
            entries
                .iter()
                .map(|entry: &Entry| (entry.key.clone(), to_json(&entry.value.value)))
                .collect(),
        ),
    }
}

/// The catalogue's name nearest `path` that may be written where it was, a key or a group of
/// keys at a scope, or a scope's section at the top level, other than a group `path` is in: none
/// when even the nearest differs in more than a third of `path`'s characters.
fn nearest(catalogue: &Catalogue, path: &str, scope: Scope) -> Option<String> {
    let mut names: BTreeSet<String> = BTreeSet::new();
    for key in catalogue.keys.iter().filter(|key| key.takes(scope)) {
        let mut prefix = String::new();
        for part in key.key.split('.') {
            if !prefix.is_empty() {
                prefix.push('.');
            }
            prefix.push_str(part);
            names.insert(prefix.clone());
        }
    }
    if scope == Scope::Global {
        names.extend(
            Scope::ALL
                .iter()
                .filter_map(|scope| scope.section())
                .map(str::to_owned),
        );
    }
    let limit = (path.chars().count() / 3).max(1);
    names
        .into_iter()
        // The group the name was written in is where it was looked for, never a suggestion.
        .filter(|name| {
            !path
                .strip_prefix(name.as_str())
                .is_some_and(|rest| rest.starts_with('.'))
        })
        .map(|name| (distance(path, &name), name))
        .filter(|(distance, _)| *distance <= limit)
        .min()
        .map(|(_, name)| name)
}

/// The edit distance between two names: the fewest characters inserted, deleted or replaced.
fn distance(a: &str, b: &str) -> usize {
    let b: Vec<char> = b.chars().collect();
    let mut row: Vec<usize> = (0..=b.len()).collect();
    for (i, ca) in a.chars().enumerate() {
        let mut diagonal = row[0];
        row[0] = i + 1;
        for (j, cb) in b.iter().enumerate() {
            let above = row[j + 1];
            row[j + 1] = if ca == *cb {
                diagonal
            } else {
                1 + diagonal.min(above).min(row[j])
            };
            diagonal = above;
        }
    }
    row[b.len()]
}

#[cfg(test)]
mod tests {
    use super::*;

    const COMMAND: &str = "3f1d8c2e-6b0a-4c5e-9d21-7a4b8e0f1c35";

    fn known() -> Known {
        Known {
            commands: [COMMAND.to_owned()].into(),
            folders: ["Work".to_owned()].into(),
            clients: ["claude-code".to_owned()].into(),
            schedules: ["sched-1".to_owned()].into(),
            safety: Recorded::new(),
            home: Some(PathBuf::from("/Users/someone")),
            ..Known::default()
        }
    }

    fn read(text: &str) -> Read {
        resolve(text.as_bytes(), &known(), None).unwrap()
    }

    fn problem(member: &str, line: u64, reason: SettingsProblemReason) -> SettingsProblem {
        SettingsProblem {
            member: Some(member.to_owned()),
            line: Some(line),
            reason,
            nearest: None,
            other: None,
        }
    }

    fn word(text: &str) -> Option<SettingValue> {
        Some(SettingValue::Text(text.to_owned()))
    }

    /// An unknown name is ignored with the nearest name that may stand there, none when nothing
    /// is near, and never the group it was written in.
    #[test]
    fn an_unknown_key_names_the_nearest_one() {
        let found = read(
            "runs:\n  at_the_same_tme: 3\nnotifcations:\n  sound: none\nroots:\n  - /x\n\
             agent:\n  with: codex\n",
        );
        assert_eq!(
            found.problems,
            vec![
                SettingsProblem {
                    nearest: Some("runs.at_the_same_time".to_owned()),
                    ..problem(
                        "runs.at_the_same_tme",
                        2,
                        SettingsProblemReason::UnknownMember
                    )
                },
                SettingsProblem {
                    nearest: Some("notifications".to_owned()),
                    ..problem("notifcations", 3, SettingsProblemReason::UnknownMember)
                },
                problem("roots", 5, SettingsProblemReason::UnknownMember),
                problem("agent.with", 8, SettingsProblemReason::UnknownMember),
            ]
        );
        assert_eq!(found.lines().count(), 0);
    }

    /// `~` reads from the home folder only as the whole path or before a `/`.
    #[test]
    fn a_path_reads_tilde_from_the_home_folder() {
        let home = Some(Path::new("/Users/someone"));
        assert_eq!(expand_home("~/Work", home), "/Users/someone/Work");
        assert_eq!(expand_home("~", home), "/Users/someone");
        assert_eq!(expand_home("~other/Work", home), "~other/Work");
        assert_eq!(expand_home("/opt/Work", home), "/opt/Work");
        assert_eq!(expand_home("~/Work", None), "~/Work");
    }

    /// A folder's or client's line asking for what only the app does is not applied: another
    /// path for a registered folder, a path that isn't absolute, connecting a client that isn't
    /// connected, and a capabilities list changing anything but what the client may be granted
    /// or withdrawn on its own. The folder's own path, `~` read, a new folder's path and a list
    /// changing only that are read.
    #[test]
    fn a_line_asking_for_what_only_the_app_does_is_not_applied() {
        let work = Target::Folder("Work".to_owned());
        let client = Target::Client("claude-code".to_owned());
        let mut known = known();
        known.clients.insert("gone".to_owned());
        for (key, target, value) in [
            (
                "path",
                &work,
                SettingValue::Text("/Users/someone/Work".to_owned()),
            ),
            ("registered", &work, SettingValue::Bool(true)),
            ("connected", &client, SettingValue::Bool(true)),
            (
                "capabilities",
                &client,
                SettingValue::List(vec![
                    "catalogue.read".to_owned(),
                    "runs.without_approval".to_owned(),
                ]),
            ),
        ] {
            known.safety.insert((key.to_owned(), target.clone()), value);
        }
        known.changeable.insert(
            "claude-code".to_owned(),
            Changeable {
                grantable: ["runs.observe_scheduled".to_owned()].into(),
                withdrawable: ["runs.without_approval".to_owned()].into(),
            },
        );
        let lines = |text: &str| resolve(text.as_bytes(), &known, None).unwrap();
        let read = lines(
            "folders:\n  Work:\n    path: \"~/Work/\"\n  New:\n    path: \"~/new\"\n\
             clients:\n  claude-code:\n    connected: true\n\
             \x20   capabilities: [catalogue.read, runs.observe_scheduled]\n",
        );
        assert_eq!(read.problems, Vec::new());
        assert_eq!(read.lines().count(), 4);
        let read = lines(
            "folders:\n  Work:\n    path: /Users/someone/Other\n  New:\n    path: new\n\
             clients:\n  gone:\n    connected: true\n\
             \x20 claude-code:\n    capabilities: [runs.without_approval]\n",
        );
        assert_eq!(
            read.problems,
            vec![
                problem("folders.Work.path", 3, SettingsProblemReason::NeedsTheApp),
                problem("folders.New.path", 5, SettingsProblemReason::InvalidValue),
                problem(
                    "clients.gone.connected",
                    8,
                    SettingsProblemReason::NeedsTheApp
                ),
                SettingsProblem {
                    other: Some("catalogue.read".to_owned()),
                    ..problem(
                        "clients.claude-code.capabilities",
                        10,
                        SettingsProblemReason::NeedsTheApp
                    )
                },
            ]
        );
        assert_eq!(read.lines().count(), 0);
        let granting_what_no_one_asks = lines(
            "clients:\n  claude-code:\n    capabilities: [catalogue.read, runs.without_approval, runs.cancel_own]\n",
        );
        assert_eq!(granting_what_no_one_asks.problems.len(), 1);
        assert_eq!(
            granting_what_no_one_asks.problems[0].other.as_deref(),
            Some("runs.cancel_own")
        );
        let mut asking = known.clone();
        asking.safety.insert(
            ("capabilities".to_owned(), client.clone()),
            SettingValue::List(vec!["catalogue.read".to_owned()]),
        );
        let asked = resolve(
            b"clients:\n  claude-code:\n    capabilities: [catalogue.read, runs.without_approval]\n",
            &asking,
            None,
        )
        .unwrap();
        assert_eq!(
            asked.problems,
            vec![SettingsProblem {
                other: Some("runs.without_approval".to_owned()),
                ..problem(
                    "clients.claude-code.capabilities",
                    3,
                    SettingsProblemReason::NeedsTheApp
                )
            }]
        );
    }

    /// A key in a scope its catalogue entry doesn't name, and an entry naming what the runtime
    /// doesn't know, are problems and their lines aren't applied; a folder entry that gives a
    /// `path` asks to add that folder and is read.
    #[test]
    fn a_key_out_of_its_scope_or_an_unknown_entry_is_not_applied() {
        let found = read(&format!(
            "path: /tmp/x\n\
             commands:\n  \"{COMMAND}\":\n    appearance: dark\n    path: /tmp/y\n    agent:\n      use: codex\n\
             \x20 \"00000000-0000-4000-8000-000000000000\":\n    agent:\n      use: codex\n\
             folders:\n  Elsewhere:\n    agent:\n      use: codex\n\
             \x20 New:\n    path: ~/Work/new\n    registered: true\n\
             clients:\n  someone:\n    connected: false\n\
             schedules:\n  sched-2: {{}}\n"
        ));
        assert_eq!(
            found.problems,
            vec![
                problem("path", 1, SettingsProblemReason::OutOfScope),
                problem(
                    &format!("commands.{COMMAND}.appearance"),
                    4,
                    SettingsProblemReason::OutOfScope
                ),
                problem(
                    &format!("commands.{COMMAND}.path"),
                    5,
                    SettingsProblemReason::OutOfScope
                ),
                problem(
                    "commands.00000000-0000-4000-8000-000000000000",
                    8,
                    SettingsProblemReason::UnknownEntry
                ),
                problem("folders.Elsewhere", 12, SettingsProblemReason::UnknownEntry),
                problem("clients.someone", 19, SettingsProblemReason::UnknownEntry),
                problem("schedules.sched-2", 22, SettingsProblemReason::UnknownEntry),
            ]
        );
        let command = Target::Command(COMMAND.to_owned());
        assert_eq!(
            found
                .line("agent.use", &command)
                .map(|line| (&line.value, line.line)),
            Some((&SettingValue::Text("codex".to_owned()), 7))
        );
        let new = Target::Folder("New".to_owned());
        assert_eq!(
            found.line("path", &new).map(|line| line.value.clone()),
            word("~/Work/new")
        );
        assert_eq!(
            found
                .line("registered", &new)
                .map(|line| line.value.clone()),
            Some(SettingValue::Bool(true))
        );
    }

    /// A scope section holds at most 256 entries: one problem at the first past the bound, and
    /// none of the rest applied.
    #[test]
    fn a_scope_section_holds_at_most_256_entries() {
        let mut known = known();
        let mut text = "commands:\n".to_owned();
        for index in 0..300 {
            let id = format!("00000000-0000-4000-8000-{index:012}");
            known.commands.insert(id.clone());
            text.push_str(&format!("  \"{id}\":\n    agent:\n      use: codex\n"));
        }
        let found = resolve(text.as_bytes(), &known, None).unwrap();
        assert_eq!(
            found.problems,
            vec![problem(
                "commands.00000000-0000-4000-8000-000000000256",
                2 + 256 * 3,
                SettingsProblemReason::TooManyEntries
            )]
        );
        assert_eq!(found.lines().count(), MAX_SCOPE_ENTRIES);
    }

    /// Preferences take the most specific value, caps the smallest, and a safety key keeps its
    /// value in force whatever its lines say.
    #[test]
    fn values_combine_as_each_key_says() {
        let found = read(&format!(
            "notifications:\n  when_a_run_finishes: all\n\
             runs:\n  at_the_same_time: 3\n\
             confirmations:\n  lifetime_seconds: 120\n\
             commands:\n  \"{COMMAND}\":\n    notifications:\n      when_a_run_finishes: failures\n\
             folders:\n  Work:\n    notifications:\n      when_a_run_finishes: none\n\
             clients:\n  claude-code:\n    runs:\n      at_the_same_time: 2\n"
        ));
        assert_eq!(found.problems, vec![]);
        let key = "notifications.when_a_run_finishes";
        let both = Context {
            command: Some(COMMAND),
            folder: Some("Work"),
            ..Context::default()
        };
        assert_eq!(found.value(key, &both), word("failures"));
        let folder = Context {
            folder: Some("Work"),
            client: Some("claude-code"),
            ..Context::default()
        };
        assert_eq!(found.value(key, &folder), word("none"));
        let client = Context {
            client: Some("claude-code"),
            ..Context::default()
        };
        assert_eq!(found.value(key, &client), word("all"));
        assert_eq!(found.value(key, &Context::default()), word("all"));
        assert_eq!(
            read("").value(key, &Context::default()),
            word("failures"),
            "the default"
        );
        assert_eq!(
            found.value("runs.at_the_same_time", &client),
            Some(SettingValue::Integer(2))
        );
        assert_eq!(
            found.value("runs.at_the_same_time", &Context::default()),
            Some(SettingValue::Integer(3))
        );
        // The line is read, and the value in force is the chain's.
        assert!(
            found
                .line("confirmations.lifetime_seconds", &Target::Global)
                .is_some()
        );
        assert_eq!(
            found.value("confirmations.lifetime_seconds", &Context::default()),
            Some(SettingValue::Integer(300))
        );
        assert_eq!(found.value("agent.use", &Context::default()), None);
        assert_eq!(found.value("no.such.key", &Context::default()), None);
    }

    /// A cap above the top level's value in a scope's entry has no effect, and a safety line
    /// looser than the global value in a folder's, client's or schedule's entry isn't applied;
    /// a command's may loosen.
    #[test]
    fn a_scope_line_that_cant_apply_is_reported() {
        let found = read(&format!(
            "clients:\n  claude-code:\n    runs:\n      at_the_same_time: 6\n\
             \x20   confirmations:\n      lifetime_seconds: 600\n\
             \x20   connections:\n      agents_write_new_folders: false\n\
             folders:\n  Work:\n    approval:\n      needed_when:\n        always: true\n\
             \x20   catalogue:\n      skip_dependency_folders: false\n\
             commands:\n  \"{COMMAND}\":\n    confirmations:\n      lifetime_seconds: 600\n"
        ));
        assert_eq!(
            found.problems,
            vec![
                problem(
                    "clients.claude-code.runs.at_the_same_time",
                    4,
                    SettingsProblemReason::NoEffect
                ),
                problem(
                    "clients.claude-code.confirmations.lifetime_seconds",
                    6,
                    SettingsProblemReason::LooserThanGlobal
                ),
                problem(
                    "folders.Work.catalogue.skip_dependency_folders",
                    15,
                    SettingsProblemReason::LooserThanGlobal
                ),
            ]
        );
        let client = Target::Client("claude-code".to_owned());
        assert!(found.line("runs.at_the_same_time", &client).is_none());
        assert!(
            found
                .line("confirmations.lifetime_seconds", &client)
                .is_none()
        );
        assert!(
            found
                .line("connections.agents_write_new_folders", &client)
                .is_some()
        );
        let work = Target::Folder("Work".to_owned());
        assert!(found.line("approval.needed_when.always", &work).is_some());
        assert!(
            found
                .line(
                    "confirmations.lifetime_seconds",
                    &Target::Command(COMMAND.to_owned())
                )
                .is_some()
        );
    }

    /// A line that breaks a rule between keys keeps the value it had, naming the rule's other
    /// key; either key's line is checked against the other's value in force.
    #[test]
    fn a_line_that_breaks_a_rule_keeps_the_value_it_had() {
        let before = read("presence:\n  dialog_seconds: 100\n");
        let found = resolve(
            b"presence:\n  dialog_seconds: 115\nconfirmations:\n  lifetime_seconds: 100\n",
            &known(),
            Some(&before),
        )
        .unwrap();
        assert_eq!(
            found.problems,
            vec![
                SettingsProblem {
                    other: Some("presence.challenge_seconds".to_owned()),
                    ..problem(
                        "presence.dialog_seconds",
                        2,
                        SettingsProblemReason::BreaksRule
                    )
                },
                SettingsProblem {
                    other: Some("presence.challenge_seconds".to_owned()),
                    ..problem(
                        "confirmations.lifetime_seconds",
                        4,
                        SettingsProblemReason::BreaksRule
                    )
                },
            ]
        );
        assert_eq!(
            found.value("presence.dialog_seconds", &Context::default()),
            Some(SettingValue::Integer(100))
        );
        assert!(
            found
                .line("confirmations.lifetime_seconds", &Target::Global)
                .is_none()
        );
        // A command's output budget too small for the capture in force for it.
        let squeezed = read(&format!(
            "runs:\n  capture_per_stream: \"4 MiB\"\n\
             commands:\n  \"{COMMAND}\":\n    retention:\n      output_budget: \"16 MiB\"\n"
        ));
        assert_eq!(
            squeezed.problems,
            vec![SettingsProblem {
                other: Some("runs.capture_per_stream".to_owned()),
                ..problem(
                    &format!("commands.{COMMAND}.retention.output_budget"),
                    6,
                    SettingsProblemReason::BreaksRule
                )
            }]
        );
        assert!(
            read("presence:\n  dialog_seconds: 100\n")
                .problems
                .is_empty()
        );
    }

    #[test]
    fn edit_distance_counts_each_change() {
        assert_eq!(distance("runs", "runs"), 0);
        assert_eq!(distance("run", "runs"), 1);
        assert_eq!(distance("notifcations", "notifications"), 1);
        assert_eq!(distance("", "abc"), 3);
        assert_eq!(distance("kitten", "sitting"), 3);
    }

    #[test]
    fn every_rule_names_two_catalogue_keys_of_one_type() {
        for rule in &RULES {
            let lesser = catalogue().key(rule.lesser).unwrap();
            let greater = catalogue().key(rule.greater).unwrap();
            assert_eq!(
                std::mem::discriminant(&lesser.kind),
                std::mem::discriminant(&greater.kind),
                "{}",
                rule.lesser
            );
        }
    }

    /// A safety key's value in force is the global record or the default, a scope's entry only
    /// tightens it, and a command's approved looser value stands for that command alone; a run
    /// in the command and a folder takes the folder's tightening over the command's loosening.
    #[test]
    fn a_safety_value_in_force_is_the_strictest_but_a_commands_loosening() {
        let key = catalogue().key("confirmations.lifetime_seconds").unwrap();
        let mut recorded = Recorded::new();
        let at = |target: Target| (key.key.clone(), target);
        assert_eq!(
            safety_in_force(key, &Target::Global, &recorded),
            Some(SettingValue::Integer(300))
        );
        recorded.insert(at(Target::Global), SettingValue::Integer(200));
        recorded.insert(
            at(Target::Folder("Work".to_owned())),
            SettingValue::Integer(400),
        );
        recorded.insert(
            at(Target::Client("claude-code".to_owned())),
            SettingValue::Integer(150),
        );
        recorded.insert(
            at(Target::Command(COMMAND.to_owned())),
            SettingValue::Integer(600),
        );
        let value = |target: Target| safety_in_force(key, &target, &recorded);
        assert_eq!(value(Target::Global), Some(SettingValue::Integer(200)));
        assert_eq!(
            value(Target::Folder("Work".to_owned())),
            Some(SettingValue::Integer(200))
        );
        assert_eq!(
            value(Target::Client("claude-code".to_owned())),
            Some(SettingValue::Integer(150))
        );
        assert_eq!(
            value(Target::Command(COMMAND.to_owned())),
            Some(SettingValue::Integer(600))
        );
        let read = Read {
            safety: recorded.clone(),
            ..Read::default()
        };
        let context = Context {
            command: Some(COMMAND),
            client: Some("claude-code"),
            ..Context::default()
        };
        assert_eq!(
            read.value(&key.key, &context),
            Some(SettingValue::Integer(150))
        );
        let alone = Context {
            command: Some(COMMAND),
            ..Context::default()
        };
        assert_eq!(
            read.value(&key.key, &alone),
            Some(SettingValue::Integer(600))
        );
    }
}
