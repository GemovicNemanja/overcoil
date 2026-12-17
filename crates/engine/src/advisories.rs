//! The review's static advisories (`spec/format/advisories.md`): the remote hosts a command's
//! text names, the files it moves or deletes, the literals in it that look like credentials,
//! and the secret variables it hands to a program that writes its arguments out, found by
//! patterns over a valid file's bytes and the embedded registry.
//!
//! This reads the author's text and nothing else. It misses what the text reaches indirectly and
//! flags harmless text that looks the part, so an advisory is a note about where to read, never a
//! statement that a command is or isn't safe. A credential-looking literal is reported by where
//! it is and which pattern matched, never by its value.

use std::sync::OnceLock;

use overcoil_format::{ArgvElement, ByteSpan, Command, Runner};
use serde::Deserialize;

use crate::shell::{self, Invocation, Token};

const ADVISORIES_JSON: &str = include_str!("../../../spec/format/advisories.json");

pub const REMOTE_HOST: &str = "remote_host";
pub const FILE_MOVE: &str = "file_move";
pub const FILE_DELETE: &str = "file_delete";
pub const CREDENTIAL_LITERAL: &str = "credential_literal";
pub const SECRET_PRINT: &str = "secret_print";

/// One advisory. `subject` is null for every credential-looking literal.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Advisory {
    pub kind: String,
    pub detail: String,
    pub subject: Option<String>,
    pub span: ByteSpan,
}

/// The registry could not be read, so no advisory can be trusted to be complete.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RegistryError(pub String);

impl std::fmt::Display for RegistryError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "the advisories registry is unreadable: {}", self.0)
    }
}

impl std::error::Error for RegistryError {}

/// `spec/format/advisories.json`.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Registry {
    pub advisories: u32,
    pub kinds: Vec<String>,
    pub wrappers: Vec<String>,
    pub remote_host: RemoteHostRules,
    pub file_move: FileRules,
    pub file_delete: FileRules,
    pub credential_literal: CredentialRules,
    pub secret_print: SecretPrintRules,
}

/// The programs that write their arguments out, so a secret variable among them is printed, and
/// the programs that read what a pipe feeds them without writing it out.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SecretPrintRules {
    pub programs: Vec<String>,
    pub pipe_readers: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RemoteHostRules {
    pub url_schemes_excluded: Vec<String>,
    pub loopback: Vec<String>,
    pub first_operand: Vec<FirstOperand>,
    pub host_path_operands: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct FirstOperand {
    pub program: String,
    pub options_with_value: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct FileRules {
    pub programs: Vec<String>,
    pub flags: Vec<FlagRule>,
    #[serde(default)]
    pub subcommands: Vec<SubcommandRule>,
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct FlagRule {
    pub program: String,
    pub flag: String,
    pub prefix: bool,
    pub subject: SubjectRule,
}

/// Which operands a flag rule names as its subject.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SubjectRule {
    Operands,
    LeadingOperands,
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SubcommandRule {
    pub program: String,
    pub subcommand: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CredentialRules {
    pub details: Vec<String>,
    pub prefixed_tokens: Vec<PrefixedToken>,
    pub jwt_min_part_length: usize,
    pub bearer_min_length: usize,
    pub assignment_names: Vec<String>,
    pub assignment_min_length: usize,
    pub assignment_ignored_values: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PrefixedToken {
    pub detail: String,
    pub prefixes: Vec<String>,
    pub alphabet: Alphabet,
    pub min_length: usize,
    pub max_length: Option<usize>,
}

/// The characters a prefixed token's body may hold.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Alphabet {
    UpperDigit,
    Alnum,
    AlnumUnderscore,
    AlnumDash,
    AlnumDashUnderscore,
}

impl Alphabet {
    fn holds(self, byte: u8) -> bool {
        match self {
            Self::UpperDigit => byte.is_ascii_uppercase() || byte.is_ascii_digit(),
            Self::Alnum => byte.is_ascii_alphanumeric(),
            Self::AlnumUnderscore => byte.is_ascii_alphanumeric() || byte == b'_',
            Self::AlnumDash => byte.is_ascii_alphanumeric() || byte == b'-',
            Self::AlnumDashUnderscore => {
                byte.is_ascii_alphanumeric() || byte == b'-' || byte == b'_'
            }
        }
    }
}

/// The embedded registry.
pub fn registry() -> Result<&'static Registry, RegistryError> {
    static REGISTRY: OnceLock<Result<Registry, RegistryError>> = OnceLock::new();
    REGISTRY
        .get_or_init(|| {
            serde_json::from_str::<Registry>(ADVISORIES_JSON)
                .map_err(|error| RegistryError(format!("advisories.json: {error}")))
        })
        .as_ref()
        .map_err(Clone::clone)
}

/// The advisories for a file the `format` area reports as valid, in the contract's order.
/// `bytes` are the file's original bytes, which every span points into.
pub fn analyze(bytes: &[u8], command: &Command) -> Result<Vec<Advisory>, RegistryError> {
    let registry = registry()?;
    let mut found = Vec::new();

    // The text regions: where URLs and credential-looking literals are looked for.
    let mut regions: Vec<Region> = Vec::new();
    match command.run.runner {
        Runner::Bash => regions.push(Region::file(command.run.span)),
        Runner::Argv => {
            for (element, span) in command.run.argv.iter().zip(&command.run.argv_spans) {
                if let ArgvElement::Literal(text) = element {
                    regions.push(Region::element(text.as_bytes().to_vec(), *span));
                }
            }
        }
    }
    if let Some(env) = command.members.iter().find(|member| member.key == "env") {
        regions.push(Region::env(env.value_span));
    }
    for region in &regions {
        let text = region.text(bytes);
        for url in urls(text) {
            remote_url(registry, region, text, &url, &mut found);
        }
        credentials(registry, region, text, &mut found);
    }

    // Only a shell expands `$NAME`, so an `argv` element holding one is text, not a reference.
    let secrets: Vec<&str> = match command.run.runner {
        Runner::Bash => shell::secret_names(command),
        Runner::Argv => Vec::new(),
    };

    for (invocation, reader) in invocations(bytes, command) {
        let Some(mut command) = unwrapped(registry, &invocation) else {
            continue;
        };
        command.pipe_reader = reader.and_then(|words| {
            let words: Vec<Option<&str>> = words.iter().map(|word| Some(word.as_str())).collect();
            let index = shell::command_word(&words, &registry.wrappers)?;
            Some(program_of((*words.get(index)?)?))
        });
        remote_operands(registry, &command, &mut found);
        file_rules(&command, FILE_MOVE, &registry.file_move, &mut found);
        file_rules(&command, FILE_DELETE, &registry.file_delete, &mut found);
        secret_print(&command, &secrets, &registry.secret_print, &mut found);
    }

    let kind_index = |kind: &str| registry.kinds.iter().position(|known| known == kind);
    found.sort_by(|a, b| {
        (a.span.start, kind_index(&a.kind), a.span.end, &a.detail).cmp(&(
            b.span.start,
            kind_index(&b.kind),
            b.span.end,
            &b.detail,
        ))
    });
    found.dedup_by(|a, b| a.kind == b.kind && a.detail == b.detail && a.span == b.span);
    Ok(found)
}

/// A stretch of text an advisory can point into: the file's own bytes, or an `argv` element's
/// decoded text, whose matches all carry the element's span.
struct Region {
    text: Option<Vec<u8>>,
    span: ByteSpan,
    /// The `env` text, where `secret:` names a keychain slot rather than giving a value.
    env: bool,
}

impl Region {
    fn file(span: ByteSpan) -> Self {
        Self {
            text: None,
            span,
            env: false,
        }
    }

    fn env(span: ByteSpan) -> Self {
        Self {
            text: None,
            span,
            env: true,
        }
    }

    fn element(text: Vec<u8>, span: ByteSpan) -> Self {
        Self {
            text: Some(text),
            span,
            env: false,
        }
    }

    fn text<'a>(&'a self, bytes: &'a [u8]) -> &'a [u8] {
        match &self.text {
            Some(text) => text,
            None => {
                let start = usize::try_from(self.span.start).unwrap_or(usize::MAX);
                let end = usize::try_from(self.span.end)
                    .unwrap_or(usize::MAX)
                    .min(bytes.len());
                bytes.get(start..end).unwrap_or_default()
            }
        }
    }

    /// The span in the file of `start..end` within this region's text.
    fn locate(&self, start: usize, end: usize) -> ByteSpan {
        match self.text {
            Some(_) => self.span,
            None => ByteSpan {
                start: self.span.start + start as u64,
                end: self.span.start + end as u64,
            },
        }
    }
}

/// A command as the program rules read it: its program, the span from its command word to its
/// last token, and its operands.
struct Found {
    program: String,
    span: ByteSpan,
    /// Every token after the command word, with whether it is an option.
    tokens: Vec<Operand>,
    /// The program of the command a pipe after it feeds, past its wrappers, when its standard
    /// output still goes into that pipe once its own redirections apply.
    pipe_reader: Option<String>,
}

struct Operand {
    /// As written; a parameter reference as `<name>`.
    text: String,
    span: ByteSpan,
    parameter: bool,
    option: bool,
    redirection: bool,
}

impl Found {
    fn operands(&self) -> impl Iterator<Item = &Operand> {
        self.tokens
            .iter()
            .filter(|token| !token.option && !token.redirection)
    }

    fn leading_operands(&self) -> impl Iterator<Item = &Operand> {
        self.tokens
            .iter()
            .filter(|token| !token.redirection)
            .take_while(|token| !token.option)
    }
}

/// Every command of the Run block the scan reads, up to its bound in a `bash` block
/// ([`shell::MAX_DEPTH`]), with each token after the command word kept, and the words of the
/// command a pipe after it feeds its standard output to.
fn invocations(bytes: &[u8], command: &Command) -> Vec<(Vec<Operand>, Option<Vec<String>>)> {
    match command.run.runner {
        Runner::Bash => shell::bash_invocations(bytes, command.run.span)
            .invocations
            .into_iter()
            .map(|invocation| (from_shell(&invocation), invocation.pipe_reader))
            .collect(),
        Runner::Argv => vec![(
            command
                .run
                .argv
                .iter()
                .zip(&command.run.argv_spans)
                .map(|(element, span)| match element {
                    ArgvElement::Literal(text) => operand(text, *span, false),
                    ArgvElement::Param(name) => operand(&format!("<{name}>"), *span, true),
                })
                .collect(),
            None,
        )],
    }
}

fn from_shell(invocation: &Invocation) -> Vec<Operand> {
    let mut tokens = vec![token_operand(&invocation.word)];
    tokens.extend(invocation.tokens.iter().flatten().map(token_operand));
    tokens
}

fn token_operand(token: &Token) -> Operand {
    operand(&token.text, token.span, false)
}

fn operand(text: &str, span: ByteSpan, parameter: bool) -> Operand {
    Operand {
        text: text.to_owned(),
        span,
        parameter,
        option: !parameter && shell::is_option(text),
        redirection: !parameter && is_redirection(text),
    }
}

fn is_redirection(text: &str) -> bool {
    shell::is_redirection(text)
}

fn is_bare_redirection(text: &str) -> bool {
    shell::is_bare_redirection(text)
}

/// The command after its wrappers, or none when it runs none.
fn unwrapped(registry: &Registry, tokens: &[Operand]) -> Option<Found> {
    let words: Vec<Option<&str>> = tokens
        .iter()
        .map(|token| (!token.parameter).then_some(token.text.as_str()))
        .collect();
    let index = shell::command_word(&words, &registry.wrappers)?;
    let word = tokens.get(index)?;
    let program = program_of(&word.text);
    let last = tokens.last().map_or(word.span.end, |token| token.span.end);
    let mut rest: Vec<Operand> = Vec::new();
    let mut after_redirection = false;
    for token in tokens.iter().skip(index + 1) {
        let redirection = token.redirection || after_redirection;
        after_redirection = token.redirection && is_bare_redirection(&token.text);
        rest.push(Operand {
            text: token.text.clone(),
            span: token.span,
            parameter: token.parameter,
            option: token.option,
            redirection,
        });
    }
    Some(Found {
        program,
        span: ByteSpan {
            start: word.span.start,
            end: last,
        },
        tokens: rest,
        pipe_reader: None,
    })
}

fn program_of(word: &str) -> String {
    shell::program_of(word)
}

fn unquote(text: &str) -> &str {
    shell::unquote(text)
}

fn joined<'a>(operands: impl Iterator<Item = &'a Operand>) -> Option<String> {
    let texts: Vec<&str> = operands.map(|operand| operand.text.as_str()).collect();
    (!texts.is_empty()).then(|| texts.join(" "))
}

fn file_rules(found: &Found, kind: &str, rules: &FileRules, out: &mut Vec<Advisory>) {
    let push = |out: &mut Vec<Advisory>, detail: String, subject: Option<String>| {
        out.push(Advisory {
            kind: kind.to_owned(),
            detail,
            subject,
            span: found.span,
        });
    };
    if rules.programs.contains(&found.program) {
        push(out, found.program.clone(), joined(found.operands()));
    }
    for rule in rules
        .flags
        .iter()
        .filter(|rule| rule.program == found.program)
    {
        let present = found.tokens.iter().any(|token| {
            let text = unquote(&token.text);
            !token.parameter
                && if rule.prefix {
                    text.starts_with(rule.flag.as_str())
                } else {
                    text == rule.flag
                }
        });
        if present {
            let subject = match rule.subject {
                SubjectRule::Operands => joined(found.operands()),
                SubjectRule::LeadingOperands => joined(found.leading_operands()),
            };
            push(out, format!("{} {}", rule.program, rule.flag), subject);
        }
    }
    for rule in rules
        .subcommands
        .iter()
        .filter(|rule| rule.program == found.program)
    {
        let first = found.operands().next();
        if first.is_some_and(|first| !first.parameter && unquote(&first.text) == rule.subcommand) {
            push(out, format!("{} {}", rule.program, rule.subcommand), None);
        }
    }
}

/// A printing program handed a reference to a secret variable: `detail` is the program and
/// `subject` the names referred to, each once, in the order of their first reference. A command
/// whose standard output goes into a pipe to one of `pipe_readers` hands the value to that
/// program's standard input rather than printing it; any other pipe or redirection is the
/// reader's to see beside the note.
fn secret_print(
    found: &Found,
    secrets: &[&str],
    rules: &SecretPrintRules,
    out: &mut Vec<Advisory>,
) {
    if secrets.is_empty() || !rules.programs.contains(&found.program) {
        return;
    }
    if found
        .pipe_reader
        .as_ref()
        .is_some_and(|reader| rules.pipe_readers.contains(reader))
    {
        return;
    }
    let mut names: Vec<&str> = Vec::new();
    for token in found.tokens.iter().filter(|token| !token.parameter) {
        for name in shell::references(token.text.as_bytes(), secrets, shell::Quotes::Shell) {
            if !names.contains(&name) {
                names.push(name);
            }
        }
    }
    if names.is_empty() {
        return;
    }
    out.push(Advisory {
        kind: SECRET_PRINT.to_owned(),
        detail: found.program.clone(),
        subject: Some(names.join(" ")),
        span: found.span,
    });
}

fn is_loopback(registry: &Registry, host: &str) -> bool {
    registry
        .remote_host
        .loopback
        .iter()
        .any(|loopback| loopback.eq_ignore_ascii_case(host))
}

fn remote(registry: &Registry, detail: &str, host: &str, span: ByteSpan, out: &mut Vec<Advisory>) {
    if host.is_empty() || is_loopback(registry, host) {
        return;
    }
    out.push(Advisory {
        kind: REMOTE_HOST.to_owned(),
        detail: detail.to_owned(),
        subject: Some(host.to_owned()),
        span,
    });
}

/// The host after the last `@` of `text`, up to its first `:`, keeping a bracketed address
/// whole.
fn host_of(text: &str) -> &str {
    let host = text.rsplit('@').next().unwrap_or(text);
    if host.starts_with('[') {
        return match host.find(']') {
            Some(end) => host.get(..=end).unwrap_or(host),
            None => host,
        };
    }
    host.split(':').next().unwrap_or(host)
}

fn remote_operands(registry: &Registry, found: &Found, out: &mut Vec<Advisory>) {
    if let Some(rule) = registry
        .remote_host
        .first_operand
        .iter()
        .find(|rule| rule.program == found.program)
    {
        let mut skip_next = false;
        for token in found.tokens.iter().filter(|token| !token.redirection) {
            if skip_next {
                skip_next = false;
                continue;
            }
            if token.option {
                skip_next = rule
                    .options_with_value
                    .iter()
                    .any(|option| option == unquote(&token.text));
                continue;
            }
            let text = unquote(&token.text);
            if !text.contains("://") {
                remote(registry, &found.program, host_of(text), token.span, out);
            }
            break;
        }
    }
    if registry
        .remote_host
        .host_path_operands
        .contains(&found.program)
    {
        for token in found.operands().filter(|token| !token.parameter) {
            let text = unquote(&token.text);
            if text.contains("://") {
                continue;
            }
            let Some(colon) = text.find(':') else {
                continue;
            };
            let head = text.get(..colon).unwrap_or_default();
            if head.contains('/') {
                continue;
            }
            let host = head.rsplit('@').next().unwrap_or(head);
            remote(registry, &found.program, host, token.span, out);
        }
    }
}

/// A URL in a region's text: where it starts and ends, and the offsets of its authority.
struct Url {
    start: usize,
    end: usize,
    scheme: String,
    authority_start: usize,
    authority_end: usize,
}

fn scheme_byte(byte: u8) -> bool {
    byte.is_ascii_alphanumeric() || matches!(byte, b'+' | b'.' | b'-')
}

fn url_end_byte(byte: u8) -> bool {
    byte.is_ascii_whitespace()
        || matches!(
            byte,
            b'"' | b'\'' | b'`' | b'<' | b'>' | b'|' | b';' | b'(' | b')' | b'{' | b'}' | b'\\'
        )
}

fn urls(text: &[u8]) -> Vec<Url> {
    let mut found = Vec::new();
    let mut from = 0;
    while let Some(offset) = find(text, b"://", from) {
        from = offset + 3;
        // The scheme: the run of scheme characters before `://`, beginning with a letter.
        let mut start = offset;
        while start > 0 && text.get(start - 1).is_some_and(|b| scheme_byte(*b)) {
            start -= 1;
        }
        while start < offset && !text.get(start).is_some_and(u8::is_ascii_alphabetic) {
            start += 1;
        }
        if start == offset {
            continue;
        }
        let scheme = String::from_utf8_lossy(text.get(start..offset).unwrap_or_default())
            .to_ascii_lowercase();
        let authority_start = offset + 3;
        let mut end = authority_start;
        while text.get(end).is_some_and(|b| !url_end_byte(*b)) {
            end += 1;
        }
        let authority_end = (authority_start..end)
            .find(|&i| matches!(text.get(i), Some(b'/' | b'?' | b'#')))
            .unwrap_or(end);
        found.push(Url {
            start,
            end,
            scheme,
            authority_start,
            authority_end,
        });
        from = end.max(from);
    }
    found
}

fn remote_url(
    registry: &Registry,
    region: &Region,
    text: &[u8],
    url: &Url,
    out: &mut Vec<Advisory>,
) {
    let excluded = registry
        .remote_host
        .url_schemes_excluded
        .iter()
        .any(|scheme| scheme.eq_ignore_ascii_case(&url.scheme));
    if excluded {
        return;
    }
    let authority = String::from_utf8_lossy(
        text.get(url.authority_start..url.authority_end)
            .unwrap_or_default(),
    );
    remote(
        registry,
        "url",
        host_of(&authority),
        region.locate(url.start, url.end),
        out,
    );
}

fn find(text: &[u8], needle: &[u8], from: usize) -> Option<usize> {
    if needle.is_empty() || text.len() < needle.len() {
        return None;
    }
    (from..=text.len() - needle.len()).find(|&i| text.get(i..i + needle.len()) == Some(needle))
}

/// A credential-looking literal: its detail and where it is in the region's text.
struct Match {
    detail: String,
    start: usize,
    end: usize,
}

fn credentials(registry: &Registry, region: &Region, text: &[u8], out: &mut Vec<Advisory>) {
    let rules = &registry.credential_literal;
    let mut matches: Vec<Match> = Vec::new();
    private_keys(text, &mut matches);
    url_passwords(text, &mut matches);
    for token in &rules.prefixed_tokens {
        prefixed(token, text, &mut matches);
    }
    jwts(rules.jwt_min_part_length, text, &mut matches);
    bearers(rules.bearer_min_length, text, &mut matches);
    assignments(rules, text, region.env, &mut matches);

    let rank = |detail: &str| {
        rules
            .details
            .iter()
            .position(|known| known == detail)
            .unwrap_or(usize::MAX)
    };
    matches.sort_by_key(|found| (rank(&found.detail), found.start, found.end));
    let mut kept: Vec<Match> = Vec::new();
    for candidate in matches {
        let overlaps = kept
            .iter()
            .any(|kept| candidate.start < kept.end && kept.start < candidate.end);
        if !overlaps {
            kept.push(candidate);
        }
    }
    for found in kept {
        out.push(Advisory {
            kind: CREDENTIAL_LITERAL.to_owned(),
            detail: found.detail,
            subject: None,
            span: region.locate(found.start, found.end),
        });
    }
}

fn word_byte(byte: u8) -> bool {
    byte.is_ascii_alphanumeric() || byte == b'_' || byte == b'-'
}

/// Whether the byte before `at` can't continue a word.
fn at_boundary(text: &[u8], at: usize) -> bool {
    at == 0 || !text.get(at - 1).is_some_and(|b| word_byte(*b))
}

fn private_keys(text: &[u8], out: &mut Vec<Match>) {
    const BEGIN: &[u8] = b"-----BEGIN ";
    const END: &[u8] = b"PRIVATE KEY-----";
    let mut from = 0;
    while let Some(start) = find(text, BEGIN, from) {
        from = start + BEGIN.len();
        let mut i = from;
        while text
            .get(i)
            .is_some_and(|b| b.is_ascii_uppercase() || b.is_ascii_digit() || *b == b' ')
            && text.get(i..i + END.len()) != Some(END)
        {
            i += 1;
        }
        if text.get(i..i + END.len()) == Some(END) {
            out.push(Match {
                detail: "private_key".to_owned(),
                start,
                end: i + END.len(),
            });
            from = i + END.len();
        }
    }
}

fn url_passwords(text: &[u8], out: &mut Vec<Match>) {
    for url in urls(text) {
        let authority = text
            .get(url.authority_start..url.authority_end)
            .unwrap_or_default();
        let Some(at) = authority.iter().rposition(|b| *b == b'@') else {
            continue;
        };
        let userinfo = authority.get(..at).unwrap_or_default();
        let Some(colon) = userinfo.iter().position(|b| *b == b':') else {
            continue;
        };
        let password = userinfo.get(colon + 1..).unwrap_or_default();
        if password.is_empty() || password.starts_with(b"$") {
            continue;
        }
        let start = url.authority_start + colon + 1;
        out.push(Match {
            detail: "url_password".to_owned(),
            start,
            end: start + password.len(),
        });
    }
}

fn prefixed(token: &PrefixedToken, text: &[u8], out: &mut Vec<Match>) {
    for prefix in &token.prefixes {
        let prefix = prefix.as_bytes();
        let mut from = 0;
        while let Some(start) = find(text, prefix, from) {
            from = start + 1;
            if !at_boundary(text, start) {
                continue;
            }
            let body = start + prefix.len();
            let mut end = body;
            while text.get(end).is_some_and(|b| token.alphabet.holds(*b)) {
                end += 1;
            }
            let length = end - body;
            let long_enough = length >= token.min_length;
            let short_enough = token.max_length.is_none_or(|max| length <= max);
            if long_enough && short_enough {
                out.push(Match {
                    detail: token.detail.clone(),
                    start,
                    end,
                });
                from = end;
            }
        }
    }
}

fn jwts(min_part: usize, text: &[u8], out: &mut Vec<Match>) {
    let mut from = 0;
    while let Some(start) = find(text, b"eyJ", from) {
        from = start + 1;
        if !at_boundary(text, start) {
            continue;
        }
        let mut end = start;
        let mut parts = 0;
        loop {
            let part_start = end;
            while text.get(end).is_some_and(|b| word_byte(*b)) {
                end += 1;
            }
            if end - part_start < min_part {
                break;
            }
            parts += 1;
            if parts == 3 || text.get(end) != Some(&b'.') {
                break;
            }
            end += 1;
        }
        if parts == 3 {
            out.push(Match {
                detail: "jwt".to_owned(),
                start,
                end,
            });
            from = end;
        }
    }
}

fn bearer_byte(byte: u8) -> bool {
    byte.is_ascii_alphanumeric() || matches!(byte, b'.' | b'_' | b'~' | b'+' | b'/' | b'=' | b'-')
}

fn bearers(min_length: usize, text: &[u8], out: &mut Vec<Match>) {
    let lower = text.to_ascii_lowercase();
    let mut from = 0;
    while let Some(start) = find(&lower, b"bearer", from) {
        from = start + 1;
        if start > 0 && lower.get(start - 1).is_some_and(u8::is_ascii_alphanumeric) {
            continue;
        }
        let mut value = start + b"bearer".len();
        if text.get(value) != Some(&b' ') {
            continue;
        }
        while text.get(value) == Some(&b' ') {
            value += 1;
        }
        let mut end = value;
        while text.get(end).is_some_and(|b| bearer_byte(*b)) {
            end += 1;
        }
        if end - value >= min_length && text.get(value) != Some(&b'$') {
            out.push(Match {
                detail: "bearer_token".to_owned(),
                start: value,
                end,
            });
            from = end;
        }
    }
}

fn assignment_value_end(byte: u8) -> bool {
    byte.is_ascii_whitespace()
        || matches!(
            byte,
            b';' | b'&' | b'|' | b')' | b'}' | b']' | b',' | b'"' | b'\''
        )
}

/// The name a secret reference gives a slot's name to, which is no value.
const SLOT_REFERENCE: &str = "secret";

fn assignments(rules: &CredentialRules, text: &[u8], env: bool, out: &mut Vec<Match>) {
    let mut i = 0;
    while i < text.len() {
        if !text.get(i).is_some_and(|b| word_byte(*b)) || !at_boundary(text, i) {
            i += 1;
            continue;
        }
        let start = i;
        while text.get(i).is_some_and(|b| word_byte(*b)) {
            i += 1;
        }
        let name: String = String::from_utf8_lossy(text.get(start..i).unwrap_or_default())
            .to_ascii_lowercase()
            .replace('-', "_");
        let named = rules.assignment_names.iter().any(|known| {
            name == *known
                || name
                    .strip_suffix(known.as_str())
                    .is_some_and(|head| head.ends_with('_'))
        });
        if !named || (env && name == SLOT_REFERENCE) {
            continue;
        }
        if let Some(found) = assigned_value(rules, text, i) {
            i = found.end;
            out.push(found);
        }
    }
}

/// The value given to a name that ends at `after`, when it is a literal worth reporting.
fn assigned_value(rules: &CredentialRules, text: &[u8], after: usize) -> Option<Match> {
    let mut i = after;
    if matches!(text.get(i), Some(b'"' | b'\'')) {
        i += 1;
    }
    while text.get(i) == Some(&b' ') {
        i += 1;
    }
    match text.get(i) {
        Some(b'=') => i += 1,
        Some(b':') if text.get(i + 1) != Some(&b':') => i += 1,
        _ => return None,
    }
    while text.get(i) == Some(&b' ') {
        i += 1;
    }
    let (start, end) = match text.get(i) {
        Some(quote @ (b'"' | b'\'')) => {
            let start = i + 1;
            let mut end = start;
            while text.get(end).is_some_and(|b| b != quote && *b != b'\n') {
                end += 1;
            }
            if text.get(end) != Some(quote) {
                return None;
            }
            (start, end)
        }
        _ => {
            let mut end = i;
            while text.get(end).is_some_and(|b| !assignment_value_end(*b)) {
                end += 1;
            }
            (i, end)
        }
    };
    let value = text.get(start..end)?;
    let reported = value.len() >= rules.assignment_min_length
        && !matches!(value.first(), Some(b'$' | b'<' | b'{' | b'%'))
        && !value.iter().all(u8::is_ascii_digit)
        && !rules
            .assignment_ignored_values
            .iter()
            .any(|ignored| ignored.as_bytes().eq_ignore_ascii_case(value));
    reported.then(|| Match {
        detail: "named_assignment".to_owned(),
        start,
        end,
    })
}
