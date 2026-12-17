//! The textual reading of a command's Run block that the `check` findings and the review's
//! advisories share (`spec/environment/checks.md`, Detecting an agent CLI invocation): an
//! `argv` block is one invocation, and a `bash` block is split into the commands its logical
//! lines hold, with quoted separators and comments skipped and the commands inside substitutions,
//! double-quoted ones, backticks and those in an unquoted here-document body included, read as
//! their own. Both read a command through the wrappers `spec/format/advisories.json` lists. It
//! reads a shell script without being a shell, so a command reached through a variable, an alias,
//! a function or a wrapper the list doesn't name is not found. Both also look for the variables the
//! file binds to a secret, read here the same way.

use std::cell::Cell;
use std::collections::BTreeMap;

use overcoil_format::{ArgvElement, ByteSpan, Command, EnvValue};

/// How many constructs and quoted stretches the scan of a `bash` block keeps open at once:
/// substitutions, groups, array assignments' lists, here-document bodies, quotes and the
/// parameter expansions inside double quotes or a body. A block that opens one more there stops
/// the scan (`spec/environment/checks.md`, The scan's bound), so the words of each command,
/// which hold the substitutions inside them, are read at most this many times over.
pub(crate) const MAX_DEPTH: usize = 32;

/// How many steps a byte of a `bash` block the flat readings that read text again may take in
/// all. Bash reads the text after a `((` or `$((` flat to decide what it opens, and reads it again
/// where it then parses a subshell; the scan reads such text again only where a flat reading
/// passed a parenthesis without opening it, and within this budget, past which it reads the
/// parenthesis as arithmetic, so its work stays in proportion to the block.
const REREAD_STEPS: usize = 8;

/// One token of an invocation: its text as written and where it is.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Token {
    pub(crate) text: String,
    pub(crate) span: ByteSpan,
}

/// One detected command: its command word and the tokens after it, and whether its standard
/// output reaches somewhere a check can read it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Invocation {
    pub(crate) word: Token,
    /// The command word with a wrapping pair of quotes removed and the part up to its last `/`.
    pub(crate) program: String,
    /// The tokens after the command word; `None` for an `argv` parameter reference.
    pub(crate) tokens: Vec<Option<Token>>,
    pub(crate) stdout_captured: bool,
    /// The bodies of the here-documents the command opens, which are its standard input.
    pub(crate) heredocs: Vec<ByteSpan>,
    /// The redirections written before the command word, each with its target when that stands
    /// apart, which Bash applies to the command as it does the ones after it.
    pub(crate) redirections: Vec<Token>,
    /// The command word and the tokens, as written, of the command a pipe after this one feeds,
    /// when this command's standard output still goes into that pipe once its own redirections
    /// apply; `None` otherwise, and when no command reads the pipe.
    pub(crate) pipe_reader: Option<Vec<String>>,
}

impl Invocation {
    pub(crate) fn names(&self, executable: &str) -> bool {
        self.program == executable
    }

    /// The command this one runs through the wrappers in `wrappers` ([`command_word`]), with the
    /// redirections written between them, and their targets, added to its own. `None` when it
    /// runs no command.
    pub(crate) fn unwrapped(self, wrappers: &[String]) -> Option<Invocation> {
        let words: Vec<Option<&str>> = std::iter::once(Some(self.word.text.as_str()))
            .chain(
                self.tokens
                    .iter()
                    .map(|token| token.as_ref().map(|token| token.text.as_str())),
            )
            .collect();
        let index = command_word(&words, wrappers)?;
        if index == 0 {
            return Some(self);
        }
        let mut redirections = self.redirections;
        let mut tokens = self.tokens.into_iter();
        let mut target = false;
        for token in tokens.by_ref().take(index - 1).flatten() {
            let redirection = is_redirection(&token.text);
            let kept = redirection || target;
            target = redirection && is_bare_redirection(&token.text);
            if kept {
                redirections.push(token);
            }
        }
        let word = tokens.next().flatten()?;
        Some(Invocation {
            program: program_of(&word.text),
            word,
            tokens: tokens.collect(),
            stdout_captured: self.stdout_captured,
            heredocs: self.heredocs,
            redirections,
            pipe_reader: self.pipe_reader,
        })
    }

    pub(crate) fn normalized(&self) -> Vec<Option<String>> {
        self.tokens
            .iter()
            .map(|token| token.as_ref().map(|token| normalize(&token.text)))
            .collect()
    }
}

/// A token as compared with a flag: a pair of quotes wrapping it whole removed, then a pair
/// wrapping the part after its first `=` removed.
pub(crate) fn normalize(text: &str) -> String {
    let text = unquote(text);
    match text.split_once('=') {
        Some((name, value)) => format!("{name}={}", unquote(value)),
        None => text.to_owned(),
    }
}

pub(crate) fn unquote(text: &str) -> &str {
    for quote in ['"', '\''] {
        if text.len() >= 2
            && let Some(inner) = text
                .strip_prefix(quote)
                .and_then(|rest| rest.strip_suffix(quote))
        {
            return inner;
        }
    }
    text
}

/// The program a command word names: quotes wrapping it whole removed, then the part after its
/// last `/`.
pub(crate) fn program_of(word: &str) -> String {
    let word = unquote(word);
    word.rsplit('/').next().unwrap_or(word).to_owned()
}

/// Whether a token is an option: it begins with `-` and holds more, with a pair of wrapping quotes
/// removed.
pub(crate) fn is_option(text: &str) -> bool {
    let bare = unquote(text);
    bare.starts_with('-') && bare.len() > 1
}

/// The index among `words`, a command's command word and the tokens after it, of the word that
/// names what it runs (`spec/format/advisories.md`, Commands): while that word's program is in
/// `wrappers`, the next word that is not an option, an assignment or a redirection with its
/// target. `None` when a parameter reference, given as `None`, stands there, when `command` has
/// an option holding `v` or `V`, which describes a command without running it, and when only
/// wrappers remain.
pub(crate) fn command_word(words: &[Option<&str>], wrappers: &[String]) -> Option<usize> {
    let mut index = 0;
    loop {
        let program = program_of((*words.get(index)?)?);
        if !wrappers.contains(&program) {
            return Some(index);
        }
        index += 1;
        // Bash takes a redirection out of the words wherever it stands, so the wrapper runs the
        // word after it, as in `xargs < list rm`.
        while let Some(Some(next)) = words.get(index) {
            let redirection = is_redirection(next);
            if !(is_option(next) || redirection || is_assignment(next)) {
                break;
            }
            let describes = program == "command"
                && is_option(next)
                && !unquote(next).starts_with("--")
                && unquote(next).contains(['v', 'V']);
            if describes {
                return None;
            }
            index += 1;
            if redirection && is_bare_redirection(next) {
                // The redirection's target is the next word.
                index += 1;
            }
        }
    }
}

pub(crate) fn argv_invocation(command: &Command) -> Option<Invocation> {
    let (program, arguments) = command.run.argv.split_first()?;
    let ArgvElement::Literal(program) = program else {
        return None;
    };
    let word_span = *command.run.argv_spans.first()?;
    let tokens = arguments
        .iter()
        .zip(command.run.argv_spans.iter().skip(1))
        .map(|(element, span)| match element {
            ArgvElement::Literal(text) => Some(Token {
                text: text.clone(),
                span: *span,
            }),
            ArgvElement::Param(_) => None,
        })
        .collect();
    Some(Invocation {
        word: Token {
            text: program.clone(),
            span: word_span,
        },
        program: program_of(program),
        tokens,
        // The runtime captures an `argv` process's standard output itself.
        stdout_captured: true,
        heredocs: Vec::new(),
        redirections: Vec::new(),
        pipe_reader: None,
    })
}

/// A segment of a logical line, as the scan splits it.
#[derive(Debug, Default)]
struct Segment {
    tokens: Vec<Token>,
    piped: bool,
    /// Whether the pipe after it is `|&`, which also sends standard error into the pipe after the
    /// segment's own redirections apply.
    pipes_errors: bool,
    heredocs: Vec<ByteSpan>,
    /// Where each `<<` that opens a here-document stands, so a token holding one is read as the
    /// word Bash reads before it, never as an assignment.
    heredoc_openers: Vec<usize>,
    /// Whether a `{`, `(` or `((` that opens a group or an arithmetic command ends the segment.
    opens_group: bool,
    /// How many tokens the segment held when the `]]` that ends a `[[` conditional was read.
    conditional_end: Option<usize>,
    /// How many tokens the segment held when a `fi`, `done` or `esac` that ends a compound
    /// command was read, after which Bash reads another such word as reserved.
    compound_end: Option<usize>,
    /// What its tokens so far say about the command they begin, kept as they arrive.
    reading: Reading,
    /// The innermost group, subshell, compound command or substitution that takes output it
    /// stands in, as an index among [`Splitter::groups`].
    group: Option<usize>,
    /// The group, subshell or compound command whose end it begins at or holds, while every
    /// token after that end is one [`applies_to_group`] keeps: its redirections and its pipe are
    /// then those Bash applies to that group's output.
    ends_group: Option<usize>,
    /// What the redirections of its own command do to the descriptors the scan follows, in
    /// order.
    own: Descriptors,
    /// What the redirections after the end `ends_group` names do to the descriptors the scan
    /// follows, in order, and not those before it, as a `>` inside the `[[ ... ]]` before a
    /// `done` is.
    after_end: Descriptors,
    /// A redirection of a descriptor the scan follows whose target the scan has not read.
    waiting: Option<Waiting>,
    /// Whether its command's standard output ends up somewhere other than the script's own,
    /// which [`Splitter::run`] works out once every group has ended.
    captured: bool,
    /// The index among the segments of the one the pipe after it feeds, when it is piped.
    reader: Option<usize>,
}

/// A redirection of a descriptor the scan follows, or of both 1 and 2, waiting for its target.
#[derive(Debug, Clone, Copy)]
struct Waiting {
    /// The index of its operator's token among the segment's tokens.
    token: usize,
    /// Whether it stands after the end of the group the segment's `ends_group` names.
    group: bool,
}

/// How many descriptors the scan follows: 0 to 9, those a redirection names with one digit.
/// Bash gives a `{NAME}` redirection, and the copies it keeps of the descriptors a group's or a
/// builtin's redirections replace, numbers from 10 up, so the scan reads a descriptor from 10 up
/// as possibly the script's standard output.
const TRACKED: usize = 10;

/// Where a descriptor points after a list of redirections, in terms of where the descriptors
/// pointed before it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Source {
    /// Where the descriptor with this number pointed.
    Fd(u8),
    /// A descriptor numbered 10 or more, which the scan doesn't follow, and which may hold a
    /// copy of the script's standard output.
    Unfollowed,
    /// A file, a pipe or a closed descriptor.
    Elsewhere,
}

/// What a list of redirections, applied in order, does to the descriptors the scan follows
/// ([`TRACKED`]): a descriptor another number names is somewhere other than any of them.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Descriptors([Source; TRACKED]);

impl Default for Descriptors {
    fn default() -> Descriptors {
        Descriptors(std::array::from_fn(|fd| {
            u8::try_from(fd).map_or(Source::Elsewhere, Source::Fd)
        }))
    }
}

/// Whether each descriptor the scan follows points at the script's own standard output.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Streams([bool; TRACKED]);

impl Streams {
    /// Whether descriptor 1 points at the script's own standard output.
    fn out(self) -> bool {
        self.0[1]
    }
}

/// Where a script's own commands write: descriptor 1 is its standard output, and no other
/// descriptor is, standard input being the null device.
const SCRIPT: Streams = Streams([
    false, true, false, false, false, false, false, false, false, false,
]);

/// Where the commands of a function's body begin, outside any substitution: the scan doesn't know
/// where the function is called, so any descriptor may be the script's standard output.
const CALLED: Streams = Streams([true; TRACKED]);

/// The descriptor `word`, a word of digits, names: `None` when it is too large to read, which
/// the scan reads as any descriptor from 10 up.
fn number(word: &str) -> Option<u32> {
    word.parse().ok()
}

impl Descriptors {
    /// Where the descriptor numbered `fd` points: `None` is a number too large to read.
    fn source(self, fd: Option<u32>) -> Source {
        fd.and_then(|fd| self.0.get(fd as usize).copied())
            .unwrap_or(Source::Unfollowed)
    }

    fn set(&mut self, fd: Option<u32>, source: Source) {
        if let Some(slot) = fd.and_then(|fd| self.0.get_mut(fd as usize)) {
            *slot = source;
        }
    }

    /// Applies `redirection`, with `target` its word, or `None` when it has none.
    fn apply(&mut self, redirection: &Redirection<'_>, target: Option<&str>) {
        let fd = redirection.fd;
        let target = target.map(unquote);
        // A file that names a descriptor points where that descriptor does.
        let file = |descriptors: Descriptors| match target {
            Some("/dev/stdin") => descriptors.source(Some(0)),
            Some("/dev/stdout") => descriptors.source(Some(1)),
            Some("/dev/stderr") => descriptors.source(Some(2)),
            Some(path) => match path.strip_prefix("/dev/fd/") {
                Some(digits)
                    if !digits.is_empty() && digits.bytes().all(|b| b.is_ascii_digit()) =>
                {
                    descriptors.source(number(digits))
                }
                _ => Source::Elsewhere,
            },
            None => Source::Elsewhere,
        };
        match redirection.operator {
            _ if redirection.both => self.both(file(*self)),
            Operator::Here => self.set(fd, Source::Elsewhere),
            Operator::Open => self.set(fd, file(*self)),
            Operator::Duplicate => match target {
                Some(word) if !word.is_empty() && word.bytes().all(|b| b.is_ascii_digit()) => {
                    self.set(fd, self.source(number(word)));
                }
                // `N-` moves descriptor `N`: it duplicates it and then closes it, unless it is the
                // descriptor the redirection opens.
                Some(word)
                    if word.len() > 1
                        && word
                            .strip_suffix('-')
                            .is_some_and(|digits| digits.bytes().all(|b| b.is_ascii_digit())) =>
                {
                    let moved = word.strip_suffix('-').and_then(number);
                    self.set(fd, self.source(moved));
                    if moved != fd {
                        self.set(moved, Source::Elsewhere);
                    }
                }
                // `>&word` and `1>&word` send both to a file, as `&>word` does, an expansion
                // included, which the scan doesn't follow; Bash refuses `2>&word`.
                Some(word) if word != "-" && redirection.written == ">&" && fd == Some(1) => {
                    self.both(file(*self));
                }
                _ => self.set(fd, Source::Elsewhere),
            },
        }
    }

    /// Points descriptor 1 at `source` and descriptor 2 where descriptor 1 then points, as
    /// `&>word` and `>word 2>&1` do.
    fn both(&mut self, source: Source) {
        self.set(Some(1), source);
        self.set(Some(2), source);
    }

    /// Where the descriptors point once these redirections apply to `streams`.
    fn resolve(self, streams: Streams) -> Streams {
        Streams(self.0.map(|source| match source {
            Source::Fd(fd) => streams.0.get(usize::from(fd)).copied().unwrap_or(false),
            Source::Unfollowed => true,
            Source::Elsewhere => false,
        }))
    }

    /// Where the descriptors of a command, or of the commands inside a group, point: a pipe
    /// after it takes descriptor 1 first, its redirections apply in order, and then `|&` sends
    /// descriptor 2 where descriptor 1 points.
    fn ends(self, mut streams: Streams, piped: bool, pipes_errors: bool) -> Streams {
        if piped {
            streams.0[1] = false;
        }
        let mut streams = self.resolve(streams);
        if pipes_errors {
            streams.0[2] = streams.0[1];
        }
        streams
    }
}

/// How a redirection operator opens its descriptor.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Operator {
    /// `>`, `>>`, `>|`, `<` and `<>`, which open their target as a file.
    Open,
    /// `>&` and `<&`, which duplicate the descriptor their target names, close one with `-`, or,
    /// as `>&word` and `1>&word`, send both standard output and standard error to a file.
    Duplicate,
    /// `<<`, `<<-` and `<<<`, whose descriptor reads a here-document or a here-string.
    Here,
}

/// A redirection operator's token, read: the descriptor it opens, the operator and the rest of
/// the token, its target when it isn't empty.
#[derive(Debug)]
struct Redirection<'a> {
    /// The descriptor, `None` for a number too large for the scan to follow.
    fd: Option<u32>,
    /// The operator as written, without the number before it.
    written: &'static str,
    /// Whether it is `&>` or `&>>`, which send standard output and standard error to a file.
    both: bool,
    operator: Operator,
    rest: &'a str,
}

/// The operators Bash reads, the longest first, with the descriptor each opens by default.
const OPERATORS: [(&str, Operator, u32); 10] = [
    (">>", Operator::Open, 1),
    (">|", Operator::Open, 1),
    (">&", Operator::Duplicate, 1),
    ("<<<", Operator::Here, 0),
    ("<<-", Operator::Here, 0),
    ("<<", Operator::Here, 0),
    ("<&", Operator::Duplicate, 0),
    ("<>", Operator::Open, 0),
    (">", Operator::Open, 1),
    ("<", Operator::Open, 0),
];

/// Reads `text`, a token that begins with a redirection operator, a descriptor number before
/// one, or the `&` of `&>` or `&>>`.
fn redirection(text: &str) -> Option<Redirection<'_>> {
    let operator_at = text.bytes().take_while(u8::is_ascii_digit).count();
    let number = text.get(..operator_at)?;
    let rest = text.get(operator_at..)?;
    if operator_at == 0
        && let Some(after) = rest.strip_prefix("&>")
    {
        let (written, rest) = match after.strip_prefix('>') {
            Some(rest) => ("&>>", rest),
            None => ("&>", after),
        };
        return Some(Redirection {
            fd: Some(1),
            written,
            both: true,
            operator: Operator::Open,
            rest,
        });
    }
    let (written, operator, default) = OPERATORS
        .iter()
        .copied()
        .find(|(written, _, _)| rest.starts_with(written))?;
    let fd = if number.is_empty() {
        Some(default)
    } else {
        number.parse().ok()
    };
    Some(Redirection {
        fd,
        written,
        both: false,
        operator,
        rest: rest.strip_prefix(written)?,
    })
}

/// How the bytes of a token so far begin a redirection, read one byte at a time, so a `>` or a
/// `<` after them is known to go on with it, begin one, or end the word before it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Lead {
    Empty,
    /// Digits, which Bash reads as the descriptor of a redirection right after them.
    Digits(u32),
    /// A `{`, then a name, then an optional subscript, then the `}` after it: a `{NAME}` or a
    /// `{NAME[subscript]}` right before a redirection names a variable that receives a new
    /// descriptor.
    Brace,
    Name,
    /// The `[` after the name, with nothing after it yet: Bash refuses an empty subscript.
    Bracket,
    /// Inside the subscript, with this many brackets open.
    Subscript(u32),
    /// The `]` that ends the subscript.
    Indexed,
    Named,
    /// A redirection operator so far.
    Operator(&'static str),
    /// Anything else: a word, or an operator's target.
    Word,
}

impl Lead {
    fn after(self, byte: u8) -> Lead {
        let operator = |written: &str| {
            OPERATORS
                .iter()
                .map(|(operator, _, _)| *operator)
                .chain(["&", "&>", "&>>"])
                .find(|operator| {
                    operator.len() == written.len() + 1
                        && operator.starts_with(written)
                        && operator.as_bytes().last() == Some(&byte)
                })
                .map_or(Lead::Word, Lead::Operator)
        };
        match (self, byte) {
            (Lead::Empty, b'0'..=b'9') => Lead::Digits(u32::from(byte - b'0')),
            (Lead::Digits(value), b'0'..=b'9') => Lead::Digits(
                value
                    .saturating_mul(10)
                    .saturating_add(u32::from(byte - b'0')),
            ),
            (Lead::Empty, b'{') => Lead::Brace,
            (Lead::Brace, b'_' | b'a'..=b'z' | b'A'..=b'Z') => Lead::Name,
            (Lead::Name | Lead::Indexed, b'}') => Lead::Named,
            (Lead::Name, b'[') => Lead::Bracket,
            (Lead::Name, _) if name_byte(byte) => Lead::Name,
            (Lead::Bracket, b']') => Lead::Word,
            (Lead::Bracket, b'[') => Lead::Subscript(2),
            (Lead::Bracket, _) => Lead::Subscript(1),
            (Lead::Subscript(1), b']') => Lead::Indexed,
            (Lead::Subscript(open), b']') => Lead::Subscript(open.saturating_sub(1)),
            (Lead::Subscript(open), b'[') => Lead::Subscript(open.saturating_add(1)),
            // A `>` or `<` inside the subscript goes on with it: the scan reads it as part of the
            // word, as Bash reads one inside a substitution there.
            (Lead::Subscript(open), _) => Lead::Subscript(open),
            (Lead::Empty | Lead::Digits(_) | Lead::Named, b'>' | b'<') => operator(""),
            (Lead::Empty, b'&') => Lead::Operator("&"),
            (Lead::Operator(written), _) => operator(written),
            _ => Lead::Word,
        }
    }

    /// Whether a `>` or `<` after it ends the word it is: it goes on with no operator and begins
    /// none.
    fn ends_before(self, byte: u8) -> bool {
        matches!(self.after(byte), Lead::Word)
    }

    /// Whether a redirection the `>` or `<` after it begins opens a descriptor the scan follows
    /// ([`TRACKED`]): no number, `&` before a `>`, or a number below it. A byte that goes on with
    /// an operator begins none.
    fn opens_tracked(self, byte: u8) -> bool {
        match (self, byte) {
            (Lead::Empty | Lead::Operator("&"), b'>') => true,
            (Lead::Empty, b'<') => true,
            (Lead::Digits(fd), _) => fd < TRACKED as u32,
            _ => false,
        }
    }
}

/// The reading of the token the scan stands in as the start of a redirection, from its first
/// byte up to `next`.
#[derive(Debug, Clone, Copy)]
struct LeadReading {
    start: usize,
    next: usize,
    lead: Lead,
}

/// What a segment's tokens so far say about the command they begin, read as each token arrives
/// so that no token makes the scan read the ones before it again.
#[derive(Debug, Default)]
struct Reading {
    /// Where [`command_start_from`] may go on reading the reserved words before the command.
    start_from: usize,
    /// The assignments and redirections where Bash reads an assignment
    /// ([`Splitter::reads_assignment`]).
    assignment: Option<Prefix>,
    /// The assignments and redirections before a declaration builtin ([`Splitter::declares`]).
    declaration: Option<Prefix>,
}

/// The assignments and redirections, with their targets, from a place in a segment, read as the
/// tokens arrive: the first other token, the command word, and the redirections around it.
#[derive(Debug, Clone, Copy)]
struct Prefix {
    /// The index it reads from, and whether an assignment, or the word after `coproc`, came
    /// before that.
    base: usize,
    words_before: bool,
    /// The index of the next token to read.
    next: usize,
    /// Whether an assignment has been read, which a redirection after it ends the place of.
    words: bool,
    /// Whether the next word stands where Bash reads an assignment.
    position: bool,
    /// Whether the token just read is a redirection operator whose target is the next token.
    target: bool,
    /// The first token that is neither an assignment, a redirection nor a redirection's target.
    word: Option<usize>,
    /// Whether any token read is a redirection.
    redirected: bool,
    /// Whether a token after `word` is a redirection.
    redirected_after_word: bool,
}

impl Prefix {
    fn new(base: usize, words: bool) -> Prefix {
        Prefix {
            base,
            words_before: words,
            next: base,
            words,
            position: true,
            target: false,
            word: None,
            redirected: false,
            redirected_after_word: false,
        }
    }

    /// Reads the tokens it hasn't read, returning how many that was.
    fn read(&mut self, tokens: &[Token]) -> usize {
        let from = self.next;
        for token in tokens.get(from..).unwrap_or_default() {
            let redirection = is_redirection(&token.text);
            self.redirected |= redirection;
            if self.word.is_some() {
                self.redirected_after_word |= redirection;
            } else if self.target {
                self.target = false;
            } else if redirection {
                self.position = !self.words;
                self.target = is_bare_redirection(&token.text);
            } else if assigns(&token.text) {
                self.words = true;
            } else {
                self.word = Some(self.next);
            }
            self.next += 1;
        }
        self.next - from
    }

    /// Whether the next word stands where Bash reads an assignment: every token from `base` is an
    /// assignment or a redirection with its target, and no redirection came after an assignment.
    fn reads_assignment(&self) -> bool {
        self.word.is_none() && !self.target && self.position
    }

    /// Whether the command word is a declaration builtin with no redirection after it.
    fn declares(&self, tokens: &[Token]) -> bool {
        self.word
            .and_then(|word| tokens.get(word))
            .is_some_and(|word| DECLARATIONS.contains(&word.text.as_str()))
            && !self.redirected_after_word
    }
}

/// How the bytes of a token so far begin an assignment, read one byte at a time.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum WordState {
    Empty,
    /// A name: a letter or `_`, then letters, digits and `_`.
    Name,
    /// A name and a `[`, up to the first `]`.
    Subscript,
    /// A name and its subscript.
    Subscripted,
    /// A name, with any subscript, and a `+`.
    Plus,
    /// `NAME=`, `NAME+=` or either with a subscript, and whatever follows: [`assigns`] holds.
    Assigns,
    /// Anything else, whatever follows.
    Other,
}

impl WordState {
    fn after(self, byte: u8) -> WordState {
        match (self, byte) {
            (WordState::Empty, b'_' | b'a'..=b'z' | b'A'..=b'Z') => WordState::Name,
            (WordState::Name, b'[') => WordState::Subscript,
            (WordState::Name, _) if name_byte(byte) => WordState::Name,
            (WordState::Subscript, b']') => WordState::Subscripted,
            (WordState::Subscript, _) => WordState::Subscript,
            (WordState::Name | WordState::Subscripted | WordState::Plus, b'=')
            | (WordState::Assigns, _) => WordState::Assigns,
            (WordState::Name | WordState::Subscripted, b'+') => WordState::Plus,
            _ => WordState::Other,
        }
    }
}

/// The reading of the token the scan stands in, from its first byte up to `next`.
#[derive(Debug, Clone, Copy)]
struct Word {
    start: usize,
    next: usize,
    state: WordState,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Quote {
    None,
    Single,
    Double,
    /// `$'...'`, in which a backslash escapes the next character, `\'` included.
    AnsiC,
    /// A `${...}` parameter expansion inside double quotes or a here-document body, which runs to
    /// its `}` as one word and in which quotes begin stretches of their own. Only the splitter reads
    /// one.
    Expansion,
    /// An apostrophe inside such an expansion, up to the next one, a backslash before it or not:
    /// its `}` ends nothing, and the substitutions in it open as inside double quotes, since Bash
    /// keeps the apostrophes and expands what they hold. Only the splitter reads one.
    Apostrophe,
    /// A `$'...'` inside such an expansion in double quotes, which Bash decodes as it does
    /// unquoted: a backslash escapes the next character, `\'` included, and the substitutions in
    /// it open as inside double quotes. Only the splitter reads one.
    ExpansionAnsiC,
    /// The body of a here-document whose delimiter has no quoting, in which a substitution opens
    /// as inside double quotes and a quote is a plain character. Only the splitter reads one.
    Body,
}

/// What an open parenthesis or brace began.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Paren {
    /// A subshell, or a parenthesis inside an arithmetic expression.
    Group,
    /// `$(`, a command substitution.
    Substitution,
    /// The first parenthesis of a `((` where a token begins that Bash reads as an arithmetic
    /// command, or of one inside arithmetic.
    Arithmetic,
    /// The first parenthesis of a `$((` Bash reads as an arithmetic expansion, which takes the
    /// output of no command: those of the substitutions inside it are theirs, and a `${| ...; }`
    /// writes where the command around it does.
    ArithmeticExpansion,
    /// A `{` that stands as a word and opens a group.
    Brace,
    /// `${ ` or `${` and a tab or a newline: a command substitution run in the shell itself.
    BraceSubstitution,
    /// `${|`: commands run in the shell itself, substituting `REPLY`, whose output is not captured.
    ValueSubstitution,
    /// The parenthesis of an array assignment's list, whose words are no commands.
    List,
    /// `<(`, a process substitution whose output the command around it reads, which ends inside
    /// a word.
    ProcessInput,
    /// `>(`, a process substitution that reads what the command around it writes there, and
    /// writes where that command writes before its own redirections apply. It ends inside a word.
    ProcessOutput,
    /// A backtick, a command substitution that ends at the next backtick no backslash escapes,
    /// whatever is open inside it.
    Backtick,
    /// The body of a here-document whose delimiter has no quoting, read for the substitutions in
    /// it, with the segment the body began after set aside.
    Body,
}

/// The text after a `$((` command substitution, a `<((` or a `>((` that ended with its commands
/// before the `)` that closes its first parenthesis read flat: Bash reads it as part of the word
/// the substitution stands in.
struct WordText {
    /// Where that `)` stands, the last byte of the text.
    until: usize,
    /// How many constructs were open around the word.
    depth: usize,
    /// Where the text the scan read ended before the substitution.
    outer: usize,
    /// The quoted stretches open around the word, which go on after the text whatever it opened
    /// or closed: the flat reading that ended the word read its quotes otherwise.
    quotes: Vec<Quote>,
}

/// What the scan keeps for each open construct, to restore when it closes.
struct Frame {
    /// How many `${` parameter expansions were open around it.
    expansions: usize,
    /// How many quoted stretches were open around it: inside it quoting starts afresh.
    quotes: usize,
    /// The command it opened inside, when it opened inside double quotes and so leaves the word
    /// around it whole.
    resume: Option<Resume>,
    /// The group or subshell open around it, and how many `${ command; }` and `${| command; }`
    /// substitutions were.
    group: Option<usize>,
    brace_substitutions: usize,
    /// Whether the innermost open command substitution or arithmetic expression is arithmetic,
    /// where `<<` is a shift, inside it.
    arithmetic: bool,
    /// Where the parenthesis or brace that opened it stands.
    opened: usize,
    /// Whether it opened one of [`Splitter::groups`] whose pipe and redirections after its end
    /// apply to the commands inside it: a group, a subshell or an arithmetic command, outside
    /// arithmetic.
    grouped: bool,
    /// For a `$((` Bash reads as a command substitution, the end of the text around it, which
    /// the `)` that closes it in the flat reading stands in for while it is open: Bash finds its
    /// end as it finds an arithmetic expansion's, before it reads the commands inside.
    bound: Option<usize>,
}

/// A segment set aside while a substitution inside one of its words is read, and where the scan
/// stood in it.
struct Resume {
    /// The segment's index among `segments`, where it waits.
    index: usize,
    token_start: Option<usize>,
    /// How far the scan had read the word it stood in, so the reading goes on from there.
    word: Word,
    lead: LeadReading,
    pattern_from: usize,
    brackets: usize,
    list_blank: bool,
}

/// A here-document whose `<<` the scan has read and whose body it has not.
struct Pending {
    delimiter: Vec<u8>,
    /// Whether it is `<<-`, which strips leading tabs from the body's lines.
    strip_tabs: bool,
    /// Whether any part of the delimiter word is quoted, which leaves the body text Bash doesn't
    /// expand and joins no line of it to the next.
    quoted: bool,
    /// The index the segment that opened it takes among `segments`.
    segment: usize,
    /// The character that closes the substitution Bash parses the `<<` in, when it parses one
    /// as it reads the line: `)` for a command or process substitution, `}` for a
    /// `${ command; }` or `${| command; }`. A body line that begins with the delimiter and holds
    /// that character after it ends the body there.
    closer: Option<u8>,
    /// How many constructs that hold lines were open where it opened.
    depth: usize,
    /// Whether the substitution its closing character closes ended where the here-document
    /// stands, so that character, where a body line holds it, closes nothing more
    /// ([`Splitter::ends_where_it_waits`]).
    closed: bool,
}

/// An unquoted here-document body the scan is reading for the substitutions in it.
struct UnquotedBody {
    /// Where the scan goes on once the body is read: after its delimiter line, or at the backtick
    /// that ends the substitution it stands in.
    after: usize,
    /// The end of the text around the body, which the body's end stands in for while it is read.
    outer_end: usize,
    /// The bodies that begin after it, in the order Bash reads them.
    rest: std::vec::IntoIter<Pending>,
}

/// An open `case` command and what the scan reads next in it.
#[derive(Clone, Copy, PartialEq, Eq)]
struct Case {
    /// How many parentheses and braces were open where it began.
    depth: usize,
    state: CaseState,
}

/// An open `if`, `while`, `until`, `for`, `select` or `case` command: a group, for what a
/// redirection or a pipe after its end sends, that ends at the matching reserved word.
#[derive(Clone, Copy)]
struct Compound {
    /// How many parentheses and braces were open where it began.
    depth: usize,
    /// The reserved word that ends it: `fi`, `done` or `esac`.
    end: &'static str,
    /// Its index among [`Splitter::groups`].
    group: usize,
    /// Whether it is a `for` or `select` command whose `do` has not been read, so a `{ ...; }`
    /// may be its body instead, ending it at the `}`.
    header: bool,
}

/// What one of [`Splitter::groups`] is, for where the commands inside it write.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum GroupKind {
    /// A group, a subshell or a compound command, whose pipe and redirections after its end apply
    /// to every command inside it.
    Group,
    /// The body of a function a definition names, which takes no redirection or pipe of a group
    /// around the definition: Bash applies those only while that group runs, and the function
    /// runs when it is called, inside the substitution around the definition when one is.
    Definition,
    /// A command substitution, `${ command; }`, a backtick or a `<( )`, which takes the output of
    /// the commands inside it.
    Capture,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum CaseState {
    /// The word it tests, up to `in`.
    Subject,
    /// A pattern list, up to the `)` that ends it.
    Patterns,
    /// The commands after a pattern list, up to `;;`, `;&`, `;;&` or `esac`.
    Body,
}

impl Paren {
    /// Whether Bash reads what this opens as a unit before it goes on with the line around it, so
    /// a newline inside it starts no here-document body the line opened before it: a command,
    /// process or arithmetic substitution, an arithmetic command or a backtick substitution, but
    /// not a group, a brace group or an array assignment's list.
    fn holds_lines(self) -> bool {
        !matches!(self, Paren::Group | Paren::Brace | Paren::List)
    }

    /// Whether it takes the output of the commands inside it: a command substitution, or a
    /// `<( )` the command around it reads.
    fn captures(self) -> bool {
        matches!(
            self,
            Paren::Substitution | Paren::BraceSubstitution | Paren::Backtick | Paren::ProcessInput
        )
    }

    fn is_brace(self) -> bool {
        matches!(
            self,
            Paren::Brace | Paren::BraceSubstitution | Paren::ValueSubstitution
        )
    }
}

/// The splitter: segments of the logical lines of a `bash` block, with here-document bodies,
/// comments and quoted separators skipped.
struct Splitter<'a> {
    bytes: &'a [u8],
    end: usize,
    /// The end of the block, which `end` stands in for while a here-document body is read.
    block_end: usize,
    /// Where the scan stopped because one more construct would have passed [`MAX_DEPTH`].
    stopped: Option<usize>,
    /// How many steps the scan has taken: bytes read, tokens and here-documents looked at.
    steps: Cell<usize>,
    segments: Vec<Segment>,
    segment: Segment,
    token_start: Option<usize>,
    /// What each open parenthesis began.
    parens: Vec<Paren>,
    /// What each open parenthesis restores when it closes.
    frames: Vec<Frame>,
    /// The quoted stretches open, innermost last; those an open construct's frame counts belong
    /// outside it.
    quotes: Vec<Quote>,
    /// The index among `segments` the current segment takes when it ends, when it was set aside
    /// there while a substitution inside it was read.
    slot: Option<usize>,
    /// The open `case` commands, innermost last.
    cases: Vec<Case>,
    /// The open compound commands but for groups and subshells, innermost last.
    compounds: Vec<Compound>,
    /// How many of the segment's tokens come before the pattern list the scan is reading.
    pattern_from: usize,
    /// For each open `[[` conditional, how many parentheses and braces were open where it began.
    conditionals: Vec<usize>,
    /// Where the byte after the last unquoted `$` read that the `$` before it doesn't pair with
    /// as `$$` stands, past any line continuation, so a quote there begins a `$'...'` stretch.
    dollar: Option<usize>,
    /// How many `${` parameter expansions are open, whose braces are part of the token.
    expansions: usize,
    /// How many brackets are open that Bash reads to their match as part of the word: a
    /// `$[...]` arithmetic expansion, or the subscript of an assignment where a command begins.
    brackets: usize,
    /// The here-documents whose bodies have not begun, in the order they were opened, by how many
    /// of the open constructs where their `<<` stands [hold lines](Paren::holds_lines).
    heredocs: BTreeMap<usize, Vec<Pending>>,
    /// How many of the open constructs [hold lines](Paren::holds_lines) and are backticks.
    line_holders: usize,
    backticks: usize,
    /// How many unquoted here-document bodies are open.
    open_bodies: usize,
    /// Where the open backtick substitution ends, once a here-document body inside it asked.
    backtick_close: Option<usize>,
    /// How far the token the scan stands in begins an assignment.
    word: Word,
    /// The unquoted here-document bodies being read, innermost last.
    bodies: Vec<UnquotedBody>,
    /// Whether the next byte begins a word of the array assignment's list the scan is inside.
    list_blank: bool,
    /// Where each line continuation the scan joined stands, the backslash's offset, in order:
    /// Bash removes a backslash and the newline after it before it reads a line, outside single
    /// quotes and the other places `spec/environment/checks.md` names, so the words around one
    /// go on and a token's text leaves it out.
    joins: Vec<usize>,
    /// Each group, subshell and compound command the scan opened, and each substitution that
    /// takes the output of the commands inside it, in order, by the one open around it, so a
    /// group's place is before every group inside it.
    groups: Vec<Option<usize>>,
    /// What each of `groups` is.
    kinds: Vec<GroupKind>,
    /// Whether the next group, subshell or compound command the scan opens is a function's
    /// body: it follows the `()` of `NAME ()` or `function NAME ()`, or `function NAME`. A token
    /// that opens none of them ends the expectation.
    defining: bool,
    /// The innermost open group, subshell, compound command or substitution that takes output.
    group: Option<usize>,
    /// How far the token the scan stands in begins a redirection.
    lead: LeadReading,
    /// How many `${ command; }` and `${| command; }` substitutions are open, but for those
    /// outside the innermost backtick substitution or here-document body, which Bash reads
    /// afresh.
    brace_substitutions: usize,
    /// Where each parenthesis a [flat reading](Splitter::read_flat) opened closes, by where it
    /// stands, and how far those readings went: Bash decides between arithmetic and a subshell or
    /// command substitution after `((` or `$((` by where the second parenthesis closes.
    closes: BTreeMap<usize, usize>,
    flat_until: usize,
    /// In a flat reading, how many constructs open around the one it reads must stay open: the
    /// reading ends where the parenthesis it began after closes, at `closed`. `None` in the scan
    /// itself.
    watch: Option<usize>,
    closed: Option<usize>,
    /// How many constructs were open around a flat reading where it began, which count toward
    /// [`MAX_DEPTH`] as the scan's own do.
    base: usize,
    /// How many steps the flat readings that read text a flat reading already read may still
    /// take ([`REREAD_STEPS`] a byte of the block), and how many a flat reading may take.
    reread: usize,
    limit: usize,
    /// Where the second parenthesis closes of each `((` read as a subshell whose text the scan
    /// stands in, innermost last, and the here-documents whose bodies wait for the line after
    /// that `)`.
    set_aside: Vec<usize>,
    deferred: Vec<(usize, Vec<Pending>)>,
    /// For each such `)`, where the next body that waits for it would begin, as far as a reading
    /// ahead found ([`Splitter::waits_for_a_closing_line`]).
    waits_from: Vec<(usize, usize)>,
    /// The text after each `$((` command substitution, `<((` or `>((` that ended with its
    /// commands before its bound, which is part of the word around it, innermost last.
    word_text: Vec<WordText>,
    /// How many of the open constructs are a `$((`, `<((` or `>((` the flat reading bounds
    /// ([`Frame::bound`]), inside which no here-document opens: Bash finds where such a
    /// substitution ends without reading here-documents, and takes a body only from its text.
    bounds: usize,
    /// Each segment that ended in a pipe, by its index, with how many parentheses were open
    /// where it ended, while no segment that holds a command has ended there since: the next
    /// such one is the command the pipe feeds. Those of a pipe inside a substitution in the
    /// reader's words come after the pipe the reader waits for.
    pipes: Vec<(usize, usize)>,
}

impl<'a> Splitter<'a> {
    /// A splitter that reads `bytes` from `start` up to `end`, with nothing open.
    fn new(bytes: &'a [u8], start: usize, end: usize) -> Splitter<'a> {
        Splitter {
            bytes,
            end,
            block_end: end,
            stopped: None,
            steps: Cell::new(0),
            segments: Vec::new(),
            segment: Segment::default(),
            token_start: None,
            parens: Vec::new(),
            frames: Vec::new(),
            quotes: Vec::new(),
            slot: None,
            cases: Vec::new(),
            compounds: Vec::new(),
            pattern_from: 0,
            conditionals: Vec::new(),
            dollar: None,
            expansions: 0,
            brackets: 0,
            heredocs: BTreeMap::new(),
            line_holders: 0,
            backticks: 0,
            open_bodies: 0,
            backtick_close: None,
            word: Word {
                start,
                next: start,
                state: WordState::Empty,
            },
            bodies: Vec::new(),
            list_blank: false,
            joins: Vec::new(),
            groups: Vec::new(),
            kinds: Vec::new(),
            defining: false,
            group: None,
            brace_substitutions: 0,
            lead: LeadReading {
                start,
                next: start,
                lead: Lead::Empty,
            },
            closes: BTreeMap::new(),
            flat_until: start,
            watch: None,
            closed: None,
            base: 0,
            reread: end.saturating_sub(start).saturating_mul(REREAD_STEPS),
            limit: usize::MAX,
            set_aside: Vec::new(),
            deferred: Vec::new(),
            waits_from: Vec::new(),
            word_text: Vec::new(),
            bounds: 0,
            pipes: Vec::new(),
        }
    }

    fn byte(&self, at: usize) -> Option<u8> {
        self.tally(1);
        if at < self.end && !self.spent() {
            self.bytes.get(at).copied()
        } else {
            None
        }
    }

    /// Counts `steps` more steps of the scan.
    fn tally(&self, steps: usize) {
        self.steps.set(self.steps.get().saturating_add(steps));
    }

    /// Whether the byte at `at` is a backslash and the next a newline: a line continuation where
    /// Bash joins lines.
    fn continues_line(&self, at: usize) -> bool {
        self.byte(at) == Some(b'\\') && self.byte(at + 1) == Some(b'\n')
    }

    /// Where the byte after the one at `at` stands, past the line continuations after it.
    fn after(&self, at: usize) -> usize {
        let mut next = at + 1;
        while self.continues_line(next) {
            next += 2;
        }
        next
    }

    /// The byte after the one at `at`, past the line continuations after it.
    fn peek(&self, at: usize) -> Option<u8> {
        self.byte(self.after(at))
    }

    /// Moves from the byte at `at` to the next, joining the line continuations between them.
    fn advance(&mut self, at: usize) -> usize {
        let mut next = at + 1;
        while self.continues_line(next) {
            self.join(next);
            next += 2;
        }
        next
    }

    /// Joins the line continuation at `at`.
    fn join(&mut self, at: usize) {
        if self.joins.last().is_none_or(|last| *last < at) {
            self.joins.push(at);
        }
    }

    /// The bytes from `start` to `end` with the line continuations the scan joined left out.
    fn joined(&self, start: usize, end: usize) -> Vec<u8> {
        let first = self.joins.partition_point(|join| *join < start);
        let mut text = Vec::with_capacity(end.saturating_sub(start));
        let mut from = start;
        for join in self
            .joins
            .get(first..)
            .unwrap_or_default()
            .iter()
            .take_while(|join| **join < end)
        {
            text.extend_from_slice(self.bytes.get(from..*join).unwrap_or_default());
            from = join + 2;
        }
        text.extend_from_slice(self.bytes.get(from..end).unwrap_or_default());
        text
    }

    /// The last byte of the token the scan stands in before `at`, past the line continuations
    /// the scan joined, with its offset; `None` when no token has begun.
    fn token_last(&self, at: usize) -> Option<(usize, u8)> {
        let start = self.token_start?;
        let mut end = at;
        let joins = self
            .joins
            .get(..self.joins.partition_point(|join| *join < end))
            .unwrap_or_default();
        for join in joins.iter().rev() {
            if *join + 2 != end || *join < start {
                break;
            }
            self.tally(1);
            end = *join;
        }
        let last = end.checked_sub(1).filter(|last| *last >= start)?;
        self.bytes.get(last).map(|byte| (last, *byte))
    }

    fn end_token(&mut self, at: usize) {
        // A flat reading looks only for where parentheses close, so it keeps no word of
        // arithmetic, which holds no command.
        if self.watch.is_some() && self.in_arithmetic() {
            self.token_start = None;
            self.defining = false;
            return;
        }
        if let Some(start) = self.token_start.take()
            && at > start
        {
            self.tally(at - start);
            let text = String::from_utf8_lossy(&self.joined(start, at)).into_owned();
            self.segment.tokens.push(Token {
                text,
                span: ByteSpan {
                    start: start as u64,
                    end: at as u64,
                },
            });
            self.read_target();
            if self.segment.ends_group.is_some() && !applies_to_group(&self.segment.tokens) {
                self.segment.ends_group = None;
            }
            self.read_compound();
            self.defining = false;
        }
    }

    /// Reads the token that just ended as the target of the segment's waiting redirection of a
    /// descriptor the scan follows, when it holds one: in the operator's own token, as in `>out`
    /// and `2>&1`, or the token after it.
    fn read_target(&mut self) {
        let Some(waiting) = self.segment.waiting else {
            return;
        };
        let tokens = &self.segment.tokens;
        let (Some(operator), Some(last)) = (tokens.get(waiting.token), tokens.last()) else {
            return;
        };
        if tokens.len() == waiting.token + 1
            && redirection(&operator.text).is_some_and(|read| read.rest.is_empty())
        {
            return;
        }
        let target = (tokens.len() > waiting.token + 1).then(|| last.text.clone());
        self.redirect(waiting, target.as_deref());
    }

    /// Applies `waiting`, with `target` its word when it stands apart from the operator, to the
    /// descriptors of the segment's command or of the group whose end it follows, and ends the
    /// wait. A redirection with no target is no command Bash runs; the scan counts it as sending
    /// its descriptor elsewhere.
    fn redirect(&mut self, waiting: Waiting, target: Option<&str>) {
        self.segment.waiting = None;
        let Some(operator) = self.segment.tokens.get(waiting.token) else {
            return;
        };
        let Some(read) = redirection(&operator.text) else {
            return;
        };
        let target = target.or((!read.rest.is_empty()).then_some(read.rest));
        let descriptors = if waiting.group {
            &mut self.segment.after_end
        } else {
            &mut self.segment.own
        };
        descriptors.apply(&read, target);
    }

    /// Follows the compound commands and `[[` conditionals the token just ended opens, goes on
    /// with or ends.
    fn read_compound(&mut self) {
        let start = self.segment_start();
        let tokens = &self.segment.tokens;
        let Some(last) = tokens.last() else {
            return;
        };
        // Bash reads a carriage return as part of a word, so `if` before one, or `fi` after
        // one, is no reserved word but a command's name or its argument.
        let carriage = usize::try_from(last.span.end)
            .ok()
            .and_then(|end| self.bytes.get(end))
            == Some(&b'\r')
            || usize::try_from(last.span.start).is_ok_and(|start| self.after_carriage(start));
        let word = COMPOUND_WORDS
            .iter()
            .copied()
            .find(|word| *word == last.text && !carriage)
            .unwrap_or_default();
        let length = tokens.len();
        // The command word, or a reserved word Bash reads before one.
        let command_word = start + 1 == length;
        let reserved = start + 1 >= length;
        // Bash also reads a `fi`, `done` or `esac` as reserved right after the `]]` that ends a
        // conditional or the word that ends another compound command, as in `done done`, a word
        // that begins a compound command right after `function NAME`, and `do` right after
        // `for NAME`.
        let after_end =
            [self.segment.conditional_end, self.segment.compound_end].contains(&Some(length - 1));
        let after_name = |words: &[&str]| {
            start + 3 == length
                && tokens
                    .get(start)
                    .is_some_and(|token| words.contains(&token.text.as_str()))
        };
        let function_body = after_name(&["function"]);
        let for_name = after_name(&["for", "select"]);
        let depth = self.parens.len();
        let pattern_word = length == self.pattern_from + 1;
        if self.conditionals.last() == Some(&depth) {
            if word == "]]" {
                self.conditionals.pop();
                self.segment.conditional_end = Some(length);
            }
            return;
        }
        // In arithmetic every word is part of an expression.
        if self.in_arithmetic() {
            return;
        }
        let case = self
            .cases
            .last()
            .copied()
            .filter(|case| case.depth == depth);
        let opens = reserved || function_body;
        if function_body {
            self.defining = true;
        }
        match (case.map(|case| case.state), word) {
            (Some(CaseState::Subject), "in") => {
                self.pattern_from = length;
                self.set_case(CaseState::Patterns);
            }
            // `esac` ends the command where a pattern or a command word could stand.
            (Some(CaseState::Patterns), "esac") if pattern_word => {
                self.cases.pop();
                self.end_compound(word);
            }
            (Some(CaseState::Body), "esac") if command_word || after_end => {
                self.cases.pop();
                self.end_compound(word);
            }
            (Some(CaseState::Subject | CaseState::Patterns), _) => {}
            (_, "fi" | "done") if reserved || after_end => self.end_compound(word),
            (_, "do") if reserved || for_name => {
                if let Some(compound) = self.compounds.last_mut()
                    && compound.depth == depth
                {
                    compound.header = false;
                }
            }
            (_, "case") if opens => {
                self.cases.push(Case {
                    depth,
                    state: CaseState::Subject,
                });
                self.begin_compound("esac", false);
            }
            (_, "if") if opens => self.begin_compound("fi", false),
            (_, "while" | "until") if opens => self.begin_compound("done", false),
            (_, "for" | "select") if opens => self.begin_compound("done", true),
            (_, "[[") if command_word => self.conditionals.push(depth),
            _ => {}
        }
    }

    /// Whether a carriage return stands among the blanks and line continuations right before
    /// `at`: Bash reads it as part of a word, the one that begins at `at` or one of its own
    /// before it, so a word at `at` is no reserved word.
    fn after_carriage(&self, mut at: usize) -> bool {
        loop {
            self.tally(1);
            if at >= 2 && self.joins.binary_search(&(at - 2)).is_ok() {
                at -= 2;
                continue;
            }
            match at.checked_sub(1).and_then(|before| self.bytes.get(before)) {
                Some(b'\r') => return true,
                Some(b' ' | b'\t') => at -= 1,
                _ => return false,
            }
        }
    }

    /// Records a group, a subshell or a compound command opening inside the innermost open one,
    /// as a function's body when [`Splitter::defining`] says it is one, and returns its index
    /// among [`Splitter::groups`].
    fn open_group(&mut self) -> usize {
        let kind = if std::mem::take(&mut self.defining) {
            GroupKind::Definition
        } else {
            GroupKind::Group
        };
        self.open_kind(kind)
    }

    /// Records a group of `kind` opening inside the innermost open one, and returns its index
    /// among [`Splitter::groups`].
    fn open_kind(&mut self, kind: GroupKind) -> usize {
        self.tally(1);
        self.groups.push(self.group);
        self.kinds.push(kind);
        let group = self.groups.len() - 1;
        self.group = Some(group);
        group
    }

    /// Whether the `)` at `at` ends the `()` of a function definition: the innermost open
    /// construct is a subshell, outside arithmetic, opened with only blanks and line
    /// continuations after it, which Bash reads as a definition, since it allows no empty
    /// subshell.
    fn closes_definition(&self, at: usize) -> bool {
        if self.parens.last() != Some(&Paren::Group) || self.in_arithmetic() {
            return false;
        }
        let Some(mut i) = self.frames.last().map(|frame| frame.opened + 1) else {
            return false;
        };
        while i < at {
            self.tally(1);
            match self.bytes.get(i) {
                Some(b' ' | b'\t') => i += 1,
                Some(b'\\') if self.bytes.get(i + 1) == Some(&b'\n') => i += 2,
                _ => return false,
            }
        }
        true
    }

    /// Opens a compound command that `end` ends, in the segment its word stands in, whose
    /// commands are its own.
    fn begin_compound(&mut self, end: &'static str, header: bool) {
        let group = self.open_group();
        self.segment.group = self.group;
        self.compounds.push(Compound {
            depth: self.parens.len(),
            end,
            group,
            header,
        });
    }

    /// Reads `end`, a `fi`, `done` or `esac` where Bash reads it as reserved: it ends the
    /// innermost compound command when that one is open where the scan stands and `end` is its
    /// word, and the rest of the segment stands outside it, its redirections and pipe applying
    /// to it as [`applies_to_group`] keeps them.
    fn end_compound(&mut self, end: &str) {
        let length = self.segment.tokens.len();
        self.segment.compound_end = Some(length);
        let depth = self.parens.len();
        let Some(compound) = self
            .compounds
            .last()
            .copied()
            .filter(|compound| compound.depth == depth && compound.end == end)
        else {
            return;
        };
        self.compounds.pop();
        self.group = self.groups.get(compound.group).copied().flatten();
        self.segment.group = self.group;
        self.segment.ends_group = Some(compound.group);
        self.segment.after_end = Descriptors::default();
    }

    /// Reads a `{` that opens a group where a `for` or `select` command's `do` could stand as
    /// that command's body, which ends at the matching `}`: the command ends here, and the
    /// group's redirections apply to the body as they do to any group.
    fn take_brace_body(&mut self) {
        let depth = self.parens.len();
        if let Some(compound) = self
            .compounds
            .last()
            .copied()
            .filter(|compound| compound.depth == depth && compound.header)
        {
            self.compounds.pop();
            self.group = self.groups.get(compound.group).copied().flatten();
            // The group is the body of a function the command was the body of.
            self.defining = self.kinds.get(compound.group) == Some(&GroupKind::Definition);
        }
    }

    /// Whether a `>` or a `<` the scan reads ends the word before it: outside arithmetic, a
    /// conditional, a list, a bracket or a parameter expansion, Bash reads a redirection operator
    /// as a metacharacter, so `x>out` is the word `x` and the redirection `>out`, and `done>out`
    /// the word `done`.
    fn splits_words(&self) -> bool {
        !(self.in_arithmetic()
            || self.in_conditional()
            || self.in_list()
            || self.brackets > 0
            || self.expansions > 0)
    }

    /// Whether the current token, ending at the operator at `at`, is the `]]` that ends the
    /// conditional the scan stands in. Only a short token can be, so the reading takes a bounded
    /// number of steps however long the token is.
    fn ends_conditional_at(&self, at: usize) -> bool {
        const LONGEST: usize = 8;
        self.expansions == 0
            && self.token_start.is_some_and(|start| {
                at.saturating_sub(start) <= LONGEST && self.joined(start, at) == b"]]"
            })
    }

    /// Whether the unquoted byte `c` at `at` is plain text of a [`WordText`]: Bash expands that
    /// text as part of the word, so a blank, a newline, an operator, a `#` or a parenthesis there
    /// splits, redirects and comments nothing, while a quote, a backslash and the substitutions,
    /// process substitutions included, open as anywhere in a word.
    fn in_word_text(&self, at: usize, c: u8) -> bool {
        let Some(text) = self.word_text.last() else {
            return false;
        };
        if at > text.until || self.parens.len() != text.depth {
            return false;
        }
        let opens = match c {
            b'\'' | b'"' | b'`' | b'$' | b'\\' => true,
            b'<' | b'>' => self.peek(at) == Some(b'('),
            b'(' => {
                self.expands(at)
                    || matches!(self.token_last(at).map(|(_, byte)| byte), Some(b'<' | b'>'))
            }
            b'{' => self.expands(at),
            b'}' => self.expansions > 0,
            _ => false,
        };
        !opens
    }

    /// Whether the scan stands in a `$[...]` or a subscript whose parentheses are part of the
    /// word: one outside arithmetic, which Bash reads flat, parentheses included.
    fn whole_bracket(&self) -> bool {
        self.brackets > 0 && !self.in_arithmetic()
    }

    /// How the current token's bytes up to `at` begin a redirection ([`Lead`]), read on from
    /// where the last reading of the same token stopped.
    fn lead_so_far(&mut self, at: usize) -> Lead {
        let Some(start) = self.token_start else {
            return Lead::Empty;
        };
        if self.lead.start != start || self.lead.next > at {
            self.lead = LeadReading {
                start,
                next: start,
                lead: Lead::Empty,
            };
        }
        if self.lead.lead != Lead::Word {
            let bytes = self.joined(self.lead.next, at);
            self.tally(bytes.len());
            for byte in bytes {
                self.lead.lead = self.lead.lead.after(byte);
                if self.lead.lead == Lead::Word {
                    break;
                }
            }
        }
        self.lead.next = at;
        self.lead.lead
    }

    /// Reads the `>` or `<` at `at`, `operator`: it ends the word before it where Bash does
    /// ([`Splitter::splits_words`]), unless it begins a process substitution, which keeps its
    /// place in the word, and the segment waits for the target of a redirection it begins that
    /// opens a descriptor the scan follows. Inside a parameter expansion it is part of the word.
    ///
    /// Digits right after a `>&` or `<&` written apart from it are its target, as Bash reads
    /// them after that operator, so a `>` or `<` after them ends them and begins a redirection of
    /// its own: `3>& 1<in` is `3>&1` and `<in`.
    fn read_operator(&mut self, operator: u8, at: usize) {
        if self.expansions == 0 && self.peek(at) != Some(b'(') {
            let mut lead = self.lead_so_far(at);
            if self.splits_words()
                && (lead.ends_before(operator)
                    || matches!(lead, Lead::Digits(_)) && self.after_bare_duplication())
            {
                self.end_token(at);
                lead = Lead::Empty;
            }
            if lead.opens_tracked(operator) {
                if let Some(waiting) = self.segment.waiting {
                    self.redirect(waiting, None);
                }
                self.segment.waiting = Some(Waiting {
                    token: self.segment.tokens.len(),
                    group: self.segment.ends_group.is_some(),
                });
            }
        }
        self.start_token(at);
    }

    /// Whether the segment's last token is a `>&` or `<&`, with any descriptor number or `{NAME}`
    /// before it, whose target is the token the scan stands in or begins.
    fn after_bare_duplication(&self) -> bool {
        self.segment.tokens.last().is_some_and(|token| {
            redirection(after_named_descriptor(&token.text))
                .is_some_and(|read| read.operator == Operator::Duplicate && read.rest.is_empty())
        })
    }

    /// Whether the `-` at `at` closes a descriptor on its own: Bash reads a `-` right after a
    /// `>&` or `<&`, joined to it or after blanks, as a token of its own, so what comes after it
    /// begins another word, as in `2>&-2>out`, which is `2>&-` and `2>out`.
    fn closes_descriptor(&mut self, at: usize) -> bool {
        if !self.splits_words() {
            return false;
        }
        if self.token_start.is_some() {
            matches!(self.lead_so_far(at), Lead::Operator(">&" | "<&"))
        } else {
            self.after_bare_duplication()
        }
    }

    /// The state of the `case` command open where the scan stands, when one is.
    fn case_state(&self) -> Option<CaseState> {
        self.cases
            .last()
            .filter(|case| case.depth == self.parens.len())
            .map(|case| case.state)
    }

    fn set_case(&mut self, state: CaseState) {
        if let Some(case) = self.cases.last_mut() {
            case.state = state;
        }
    }

    /// Whether the scan stands inside a `[[` conditional, outside any parenthesis opened in it.
    fn in_conditional(&self) -> bool {
        self.conditionals.last() == Some(&self.parens.len())
    }

    /// Opens `paren` at `at`, keeping the count of parameter expansions and quoted stretches
    /// around it for its close.
    fn open(&mut self, paren: Paren, at: usize) {
        self.open_frame(paren, None, at);
    }

    fn open_frame(&mut self, paren: Paren, resume: Option<Resume>, at: usize) {
        self.make_room(at);
        let grouped = matches!(paren, Paren::Group | Paren::Brace | Paren::Arithmetic)
            && !self.in_arithmetic();
        let arithmetic = match paren {
            Paren::Group | Paren::Brace => self.in_arithmetic(),
            _ => matches!(paren, Paren::Arithmetic | Paren::ArithmeticExpansion),
        };
        self.count(paren, true);
        if paren == Paren::Backtick {
            self.backtick_close = None;
        }
        self.parens.push(paren);
        self.frames.push(Frame {
            expansions: self.expansions,
            quotes: self.quotes.len(),
            resume,
            arithmetic,
            group: self.group,
            brace_substitutions: self.brace_substitutions,
            opened: at,
            grouped,
            bound: None,
        });
        if grouped {
            self.open_group();
        }
        match paren {
            Paren::BraceSubstitution | Paren::ValueSubstitution => {
                self.brace_substitutions += 1;
            }
            Paren::Backtick | Paren::Body => self.brace_substitutions = 0,
            _ => {}
        }
        if paren.captures() {
            self.open_kind(GroupKind::Capture);
        }
    }

    /// Keeps the counts of the open constructs that hold lines or are backticks, and the open
    /// here-document bodies, as `paren` opens or closes.
    fn count(&mut self, paren: Paren, opens: bool) {
        let change = |count: &mut usize| {
            *count = if opens {
                count.saturating_add(1)
            } else {
                count.saturating_sub(1)
            };
        };
        if paren.holds_lines() {
            change(&mut self.line_holders);
        }
        if paren == Paren::Backtick {
            change(&mut self.backticks);
        }
        if paren == Paren::Body {
            change(&mut self.open_bodies);
        }
    }

    /// Opens the quoted stretch `quote` at `at`.
    fn push_quote(&mut self, quote: Quote, at: usize) {
        self.make_room(at);
        self.quotes.push(quote);
    }

    /// Stops the scan at `at` when one more construct or quoted stretch opened there would pass
    /// [`MAX_DEPTH`]: nothing from `at` on is read, and what is open ends there. An unquoted
    /// here-document body is one construct, though the scan keeps it both as a parenthesis and
    /// as a quoted stretch.
    fn make_room(&mut self, at: usize) {
        let open = self.base + self.parens.len() + self.quotes.len();
        if open.saturating_sub(self.open_bodies) < MAX_DEPTH {
            return;
        }
        if self.stopped.is_none() {
            self.stopped = Some(at);
        }
        self.end = self.end.min(at);
        self.bodies.clear();
    }

    /// Opens `paren`, a substitution or a here-document body read for its substitutions, and
    /// sets the segment it stands in aside: Bash reads a substitution as part of the word around
    /// it, so the segment goes on with that word when the substitution ends, its redirections
    /// and pipes included, and the commands inside it are segments of their own.
    fn suspend(&mut self, paren: Paren, at: usize) {
        let segment = std::mem::take(&mut self.segment);
        let index = self.place(segment);
        let resume = Resume {
            index,
            token_start: self.token_start.take(),
            word: self.word,
            lead: self.lead,
            pattern_from: std::mem::take(&mut self.pattern_from),
            brackets: std::mem::take(&mut self.brackets),
            list_blank: std::mem::take(&mut self.list_blank),
        };
        self.open_frame(paren, Some(resume), at);
        self.expansions = 0;
        self.segment.group = self.group;
    }

    /// Takes the set-aside segment back as the current one, where the scan stood in it.
    fn resume(&mut self, resume: Resume) {
        if let Some(segment) = self.segments.get_mut(resume.index) {
            self.segment = std::mem::take(segment);
        }
        self.slot = Some(resume.index);
        self.token_start = resume.token_start;
        self.word = resume.word;
        self.lead = resume.lead;
        self.pattern_from = resume.pattern_from;
        self.brackets = resume.brackets;
        self.list_blank = resume.list_blank;
    }

    /// Puts an ended segment in its place among `segments`, returning its index: where it was set
    /// aside, or after the others.
    fn place(&mut self, segment: Segment) -> usize {
        match self.slot.take() {
            Some(index) => {
                if let Some(waiting) = self.segments.get_mut(index) {
                    *waiting = segment;
                }
                index
            }
            None => {
                self.segments.push(segment);
                self.segments.len() - 1
            }
        }
    }

    /// The index the current segment takes among `segments` when it ends.
    fn segment_index(&self) -> usize {
        self.slot.unwrap_or(self.segments.len())
    }

    /// The quoted stretch the scan stands in, inside the innermost open construct.
    fn quote(&self) -> Quote {
        let base = self.frames.last().map_or(0, |frame| frame.quotes);
        self.quotes
            .get(base..)
            .and_then(<[Quote]>::last)
            .copied()
            .unwrap_or(Quote::None)
    }

    /// Whether the innermost of the double quotes and the unquoted here-document body the scan
    /// stands in, inside the innermost open construct, is double quotes.
    fn in_double_quotes(&self) -> bool {
        let base = self.frames.last().map_or(0, |frame| frame.quotes);
        let open = self.quotes.get(base..).unwrap_or_default();
        self.tally(open.len());
        open.iter()
            .rev()
            .find(|quote| matches!(quote, Quote::Double | Quote::Body))
            == Some(&Quote::Double)
    }

    /// Whether a backtick substitution is open, which the next backtick no backslash escapes
    /// ends, whatever stands between, a here-document body included.
    fn in_backtick(&self) -> bool {
        self.backticks > 0
    }

    /// Where the backtick substitution the scan stands in ends, reading from `at`: at the next
    /// backtick no backslash escapes, or at the end of the text. The answer is read once for each
    /// substitution: `at` is where a here-document body begins, the start of a line or that
    /// backtick, and a backslash pairs with the byte after it whether the reading starts there or
    /// at an earlier line, since no newline begins a pair.
    fn backtick_end(&mut self, mut at: usize) -> usize {
        let close = match self.backtick_close {
            Some(close) => close,
            None => {
                let close = loop {
                    let Some(c) = self.bytes.get(at).filter(|_| at < self.block_end) else {
                        break self.block_end;
                    };
                    self.tally(1);
                    match c {
                        b'`' => break at,
                        b'\\' => at += 2,
                        _ => at += 1,
                    }
                };
                self.backtick_close = Some(close);
                close
            }
        };
        close.min(self.end)
    }

    /// Closes the innermost open construct, with the `case` commands, conditionals and quoted
    /// stretches inside it, and restores the count of parameter expansions around it. It returns
    /// the segment the construct set aside, when it did.
    fn pop(&mut self) -> Option<(Paren, Option<Resume>)> {
        let paren = self.parens.pop()?;
        self.count(paren, false);
        if paren == Paren::Backtick {
            self.backtick_close = None;
        }
        let mut resume = None;
        if let Some(frame) = self.frames.pop() {
            if frame.bound.is_some() {
                self.bounds = self.bounds.saturating_sub(1);
            }
            self.expansions = frame.expansions;
            self.quotes.truncate(frame.quotes);
            resume = frame.resume;
            self.group = frame.group;
            self.brace_substitutions = frame.brace_substitutions;
            if let Some(outer) = frame.bound {
                self.end = outer.min(self.stopped.unwrap_or(outer));
            }
        }
        // Each is opened where as many constructs are open as the scan stands in, so those
        // opened inside this one are the last.
        let depth = self.parens.len();
        while self.cases.last().is_some_and(|case| case.depth > depth) {
            self.cases.pop();
        }
        while self.conditionals.last().is_some_and(|at| *at > depth) {
            self.conditionals.pop();
        }
        while self
            .compounds
            .last()
            .is_some_and(|compound| compound.depth > depth)
        {
            self.compounds.pop();
        }
        // Bash parses a backtick substitution and a substitution in a body from their own text
        // alone, so a here-document left open inside one when it closes gets no body.
        if paren == Paren::Backtick || self.parens.last() == Some(&Paren::Body) {
            self.heredocs.split_off(&(self.line_depth() + 1));
        }
        Some((paren, resume))
    }

    /// Ends the open backtick substitution at the backtick at `at`, with everything opened
    /// inside it, each segment there ending at `at`.
    fn close_backtick(&mut self, at: usize) {
        loop {
            self.end_segment(at, false);
            let Some((paren, resume)) = self.pop() else {
                return;
            };
            if let Some(resume) = resume {
                self.resume(resume);
            }
            if paren == Paren::Backtick {
                return;
            }
        }
    }

    /// Ends the token at `at` and drops the words of the pattern list the scan is reading, which
    /// are no commands.
    fn end_words(&mut self, at: usize) {
        self.end_token(at);
        if self.case_state() == Some(CaseState::Patterns) {
            self.segment.tokens.truncate(self.pattern_from);
            self.segment.reading = Reading::default();
        }
    }

    fn end_segment(&mut self, at: usize, piped: bool) {
        self.end_words(at);
        if let Some(waiting) = self.segment.waiting {
            self.redirect(waiting, None);
        }
        self.pattern_from = 0;
        let mut segment = std::mem::take(&mut self.segment);
        segment.piped = piped;
        let holds_command = !segment.tokens.is_empty() || segment.opens_group;
        let index = self.place(segment);
        self.link_pipe(index, holds_command, piped);
        self.segment.group = self.group;
        self.expansions = 0;
        self.brackets = 0;
    }

    /// Records which segment a pipe feeds: the first that holds a command and ends where as many
    /// parentheses are open as where the piped one ended. A segment inside a substitution in the
    /// reader's words ends with more open, and a newline or a comment after the `|` ends one that
    /// holds nothing. A pipe whose construct closed before a command came fed nothing the scan
    /// read.
    fn link_pipe(&mut self, index: usize, holds_command: bool, piped: bool) {
        let depth = self.parens.len();
        while self.pipes.last().is_some_and(|&(_, at)| at > depth) {
            self.pipes.pop();
        }
        if holds_command
            && let Some(&(from, at)) = self.pipes.last()
            && at == depth
        {
            if let Some(writer) = self.segments.get_mut(from) {
                writer.reader = Some(index);
            }
            self.pipes.pop();
        }
        if piped {
            self.pipes.push((index, depth));
        }
    }

    /// Whether the scan is directly inside an array assignment's list.
    fn in_list(&self) -> bool {
        self.parens.last() == Some(&Paren::List)
    }

    /// Pops what `closes` names when it is the innermost open construct. A substitution takes
    /// back the segment it set aside, whose word goes on after it; after a group or an arithmetic
    /// command the segment that begins stands outside it, and after a group or a subshell its
    /// redirections and pipe are the group's.
    fn close(&mut self, closes: impl Fn(Paren) -> bool) {
        if let Some(paren) = self.parens.last().copied()
            && closes(paren)
        {
            let inner = self.group;
            // A parenthesis in arithmetic groups an expression, whose end no redirection follows,
            // while an arithmetic command's redirections apply to the substitutions in its
            // expression, which Bash expands after it makes them.
            let grouped = self.frames.last().is_some_and(|frame| frame.grouped);
            match self.pop() {
                Some((_, Some(resume))) => self.resume(resume),
                Some((Paren::Group | Paren::Brace | Paren::Arithmetic, None)) => {
                    if grouped {
                        self.segment.ends_group = inner;
                    }
                    self.segment.group = self.group;
                }
                _ => {}
            }
        }
    }

    /// Whether the brace at `at` stands as a word on its right: the text Bash reads it in ends
    /// after it, at the end of the block or of a here-document body's text, or at the backtick
    /// that ends the backtick substitution it stands in, or a metacharacter comes next.
    fn brace_ends_word(&self, at: usize) -> bool {
        match self.peek(at) {
            None => true,
            Some(b'`') => self.in_backtick(),
            Some(next) => matches!(
                next,
                b' ' | b'\t' | b'\n' | b';' | b'&' | b'|' | b'(' | b')' | b'<' | b'>'
            ),
        }
    }

    /// Where the simple command of the segment so far begins ([`command_start`]), read on from
    /// where the last reading could stop.
    fn segment_start(&mut self) -> usize {
        let reading = &mut self.segment.reading;
        let from = reading.start_from;
        let (start, resume) = command_start_from(&self.segment.tokens, from, false);
        reading.start_from = resume;
        self.tally(start.saturating_sub(from) + 1);
        start
    }

    /// The segment's assignments and redirections from `base` ([`Prefix`]), `words` saying an
    /// assignment or the word after `coproc` came before them, read on from where the last
    /// reading from the same place stopped. `declaration` keeps the reading for
    /// [`Splitter::declares`] apart from the one for [`Splitter::reads_assignment`].
    fn prefix(&mut self, declaration: bool, base: usize, words: bool) -> Prefix {
        let reading = &mut self.segment.reading;
        let slot = if declaration {
            &mut reading.declaration
        } else {
            &mut reading.assignment
        };
        if !slot
            .as_ref()
            .is_some_and(|prefix| prefix.base == base && prefix.words_before == words)
        {
            *slot = Some(Prefix::new(base, words));
        }
        let prefix = slot.get_or_insert_with(|| Prefix::new(base, words));
        let read = prefix.read(&self.segment.tokens);
        let prefix = *prefix;
        self.tally(read + 1);
        prefix
    }

    /// Whether Bash reads the next word of the segment where an assignment may stand, so a
    /// subscript in it is read to its match: right after the reserved words before a command
    /// word or after `coproc WORD`, after an assignment read so, and after a redirection with its
    /// target when nothing but redirections comes before it. After an assignment or the word after
    /// `coproc` and then a redirection, Bash reads the word as an argument even when it runs it as
    /// an assignment.
    fn reads_assignment(&mut self) -> bool {
        let start = self.segment_start();
        let tokens = &self.segment.tokens;
        // Bash counts the word after `coproc` as it counts an assignment: an assignment may follow
        // it, and a redirection after it ends the position.
        let words = start > 0
            && tokens.get(start - 1).is_some_and(|t| t.text == "coproc")
            && tokens
                .get(start)
                .is_some_and(|t| !is_redirection(&t.text) && !assigns(&t.text));
        self.prefix(false, start + usize::from(words), words)
            .reads_assignment()
    }

    /// Whether the segment so far is a declaration builtin's command word, after assignments and
    /// redirections with their targets, with arguments and no redirection after it: Bash reads an
    /// array assignment's list there, as an argument.
    fn declares(&mut self) -> bool {
        let start = self.segment_start();
        let prefix = self.prefix(true, start, false);
        prefix.declares(&self.segment.tokens)
    }

    /// Whether a `(` at `at` opens an array assignment's list: the token so far is `NAME=`,
    /// `NAME+=` or either with a subscript, where Bash reads an assignment or as an argument of a
    /// declaration builtin, and never in arithmetic, where it groups an expression.
    fn opens_list(&mut self, at: usize) -> bool {
        let assignment = self.token_last(at).map(|(_, byte)| byte) == Some(b'=')
            && self.word_so_far(at) == WordState::Assigns;
        assignment && !self.in_arithmetic() && (self.reads_assignment() || self.declares())
    }

    /// Whether the byte at `at` follows a `$` that begins an expansion: unquoted, unescaped and
    /// not the second `$` of `$$`, with nothing but line continuations between them.
    fn expands(&self, at: usize) -> bool {
        self.dollar == Some(at)
    }

    /// Reads the `$` at `at`: it begins an expansion unless it is the second `$` of `$$`.
    fn read_dollar(&mut self, at: usize) {
        self.dollar = if self.expands(at) {
            None
        } else {
            Some(self.after(at))
        };
    }

    fn start_token(&mut self, at: usize) {
        if self.token_start.is_none() {
            self.token_start = Some(at);
        }
    }

    /// Whether the innermost open command substitution or arithmetic expression is
    /// arithmetic, where `<<` is a shift.
    fn in_arithmetic(&self) -> bool {
        self.frames.last().is_some_and(|frame| frame.arithmetic)
    }

    /// Whether Bash reads the `((` whose first parenthesis stands at `first`, or the `$((` when
    /// `dollar` says so, as arithmetic: when the parenthesis that closes the second one, read as
    /// Bash reads arithmetic, is followed right away by the `)` that closes the first. Otherwise
    /// it reads a subshell, or a command substitution, that begins with a subshell. Bash removes
    /// a line continuation before that `)` in a `$((` but not in a `((`. The answer comes
    /// from a flat reading of the text after the parenthesis ([`Splitter::read_flat`]), which a
    /// later parenthesis the reading opened reuses. One the reading passed without opening is
    /// read flat afresh within the [`REREAD_STEPS`] budget, and one no reading closes, at the end
    /// of the text, at the bound or past the budget, is read as arithmetic, as is every one inside
    /// a flat reading itself.
    fn reads_arithmetic(&mut self, first: usize, dollar: bool) -> bool {
        if self.watch.is_some() {
            return true;
        }
        let second = self.after(first);
        // Bash reads a `((` flat to where its second parenthesis closes, and a `$((` to where
        // its first one does.
        let from = if dollar { first } else { second };
        self.tally(1);
        if from >= self.flat_until {
            self.read_flat(from, dollar, usize::MAX);
        } else if !self.closes.contains_key(&second) && self.reread > 0 {
            // A flat reading passed the parenthesis without opening it, as when it read an
            // apostrophe in a comment Bash reads in a subshell as a quote. Bash reads it afresh
            // where it parses the subshell, and so does the scan, within its budget.
            let used = self.read_flat(from, dollar, self.reread);
            self.reread = self.reread.saturating_sub(used);
        }
        let Some(&close) = self.closes.get(&second) else {
            return true;
        };
        let next = if dollar { self.after(close) } else { close + 1 };
        self.byte(next) == Some(b')')
    }

    /// Reads the text after the parenthesis at `from` the way Bash reads arithmetic, to the
    /// parenthesis that closes it, the end of the text the scan stands in, or the bound, keeping
    /// where each parenthesis it opens closes. Bash reads the substitutions inside arithmetic as
    /// it does anywhere, and nothing else: a `<<` is a shift, a `#` begins no comment and no
    /// reserved word begins a compound command.
    fn read_flat(&mut self, from: usize, dollar: bool, limit: usize) -> usize {
        let end = if self.in_backtick() {
            self.backtick_end(from)
        } else {
            self.end
        };
        let mut flat = Splitter::new(self.bytes, from, end);
        // The scan has opened neither parenthesis yet: the reading opens the first of a `$((`,
        // and the second of a `((` inside the first.
        flat.base = (self.base + self.parens.len() + self.quotes.len())
            .saturating_sub(self.open_bodies)
            + usize::from(!dollar);
        flat.watch = Some(1);
        flat.limit = limit;
        flat.open(Paren::Arithmetic, from);
        let mut i = from + 1;
        loop {
            flat.read_text(i);
            if flat.closed.is_some() || flat.spent() {
                break;
            }
            match flat.bodies.pop() {
                Some(body) => i = flat.end_body(body),
                None => break,
            }
        }
        let steps = flat.steps.get();
        self.tally(steps);
        let until = match flat.closed {
            Some(close) => close + 1,
            None if flat.spent() => from,
            None => flat.end,
        };
        self.flat_until = self.flat_until.max(until);
        self.closes.append(&mut flat.closes);
        steps
    }

    /// Whether a flat reading took the steps its budget allows, and reads no further.
    fn spent(&self) -> bool {
        self.steps.get() > self.limit
    }

    /// Keeps where the parenthesis that stood at `opened` closed, at `at`, in a flat reading,
    /// which ends there when it closes the one the reading began after.
    fn closed_at(&mut self, opened: Option<usize>, at: usize) {
        let Some(watch) = self.watch else {
            return;
        };
        if let Some(opened) = opened {
            self.closes.insert(opened, at);
        }
        if self.parens.len() < watch {
            self.closed = Some(at);
            self.end = self.end.min(at + 1);
        }
    }

    /// Bounds the substitution a `$((`, `<((` or `>((` whose first parenthesis stands at `first`
    /// just opened by where that parenthesis closes in the flat reading, when it does.
    fn bound(&mut self, first: usize) {
        self.tally(1);
        let Some(&close) = self.closes.get(&first) else {
            return;
        };
        if let Some(frame) = self.frames.last_mut() {
            frame.bound = Some(self.end);
            self.bounds += 1;
        }
        self.end = self.end.min(close);
    }

    /// Ends what the scan reached the end of when the text it read ended: the innermost unquoted
    /// here-document body, bounded substitution or word text that bounds it, returning where the
    /// scan goes on, or `None` at the end of the block or where the scan stopped.
    fn ended(&mut self) -> Option<usize> {
        if self.stopped.is_some() {
            return None;
        }
        let innermost = self
            .frames
            .iter()
            .zip(&self.parens)
            .enumerate()
            .rev()
            .find(|(_, (frame, paren))| frame.bound.is_some() || **paren == Paren::Body)
            .map(|(index, (frame, _))| (index, frame.bound.is_some()));
        self.tally(self.frames.len() + 1);
        // The word text after a substitution that ended with its commands bounds what was
        // opened in it.
        if let Some(depth) = self.word_text.last().map(|text| text.depth)
            && innermost.is_none_or(|(index, _)| index < depth)
        {
            return Some(self.end_word_text());
        }
        match innermost.map(|(_, bounded)| bounded) {
            Some(false) => {
                let body = self.bodies.pop()?;
                Some(self.end_body(body))
            }
            Some(true) => Some(self.end_bound()),
            None => None,
        }
    }

    /// Ends the word text whose end the scan reached, after the `)` that ends the word, with
    /// everything still open that was opened in it, each segment there ending there, and goes
    /// on after it with the word and the quoted stretches open around it.
    fn end_word_text(&mut self) -> usize {
        let Some(WordText {
            until,
            depth,
            outer,
            quotes,
        }) = self.word_text.pop()
        else {
            return self.end;
        };
        let at = until + 1;
        self.tally(quotes.len());
        while self.parens.len() > depth {
            self.end_segment(at, false);
            let Some((_, resume)) = self.pop() else {
                break;
            };
            if let Some(resume) = resume {
                self.resume(resume);
            }
        }
        self.end = outer.min(self.stopped.unwrap_or(outer));
        self.quotes = quotes;
        at
    }

    /// Ends the bounded substitution whose bound the scan reached, at the `)` that closes
    /// it in the flat reading, with everything still open inside it, each segment there ending
    /// at that `)`, and goes on after it with the word around the substitution.
    fn end_bound(&mut self) -> usize {
        let at = self.end;
        self.end_segment(at, false);
        while let Some(bounded) = self.frames.last().map(|frame| frame.bound.is_some()) {
            let Some((_, resume)) = self.pop() else {
                break;
            };
            if let Some(resume) = resume {
                self.resume(resume);
                if !bounded {
                    self.end_segment(at, false);
                }
            }
            if bounded {
                break;
            }
        }
        at + 1
    }

    /// Whether a `[` at `at` begins a subscript Bash reads to its match: the token so far is a
    /// name, in a position where Bash reads an assignment.
    fn subscript_at(&mut self, at: usize) -> bool {
        self.word_so_far(at) == WordState::Name && self.reads_assignment()
    }

    /// How the current token's bytes up to `at` begin an assignment ([`WordState`]), read on from
    /// where the last reading of the same token stopped.
    fn word_so_far(&mut self, at: usize) -> WordState {
        let Some(start) = self.token_start else {
            return WordState::Empty;
        };
        if self.word.start != start || self.word.next > at {
            self.word = Word {
                start,
                next: start,
                state: WordState::Empty,
            };
        }
        if !matches!(self.word.state, WordState::Assigns | WordState::Other) {
            let bytes = self.joined(self.word.next, at);
            self.tally(bytes.len());
            for byte in bytes {
                self.word.state = self.word.state.after(byte);
            }
        }
        self.word.next = at;
        self.word.state
    }

    /// Reads the here-document delimiter after the `<<` or `<<-` whose second `<` is at `second`,
    /// with line continuations, quotes, the `$` that begins a `$'...'` or `$"..."` stretch and
    /// backslashes removed.
    fn heredoc_at(&mut self, second: usize) {
        let mut i = self.after(second);
        let strip_tabs = self.byte(i) == Some(b'-');
        if strip_tabs {
            i = self.after(i);
        }
        while matches!(self.byte(i), Some(b' ' | b'\t')) {
            i = self.after(i);
        }
        let mut delimiter = Vec::new();
        let mut quote = Quote::None;
        let mut quoted = false;
        while let Some(c) = self.byte(i) {
            if matches!(quote, Quote::None | Quote::Double) && self.continues_line(i) {
                i += 2;
                continue;
            }
            match (quote, c) {
                (Quote::None, b'$') if self.peek(i) == Some(b'\'') => {
                    quote = Quote::AnsiC;
                    quoted = true;
                    i = self.after(i);
                }
                (Quote::None, b'$') if self.peek(i) == Some(b'"') => {
                    quote = Quote::Double;
                    quoted = true;
                    i = self.after(i);
                }
                (Quote::None, b'\'') => {
                    quote = Quote::Single;
                    quoted = true;
                }
                (Quote::None, b'"') => {
                    quote = Quote::Double;
                    quoted = true;
                }
                (Quote::Single | Quote::AnsiC, b'\'') | (Quote::Double, b'"') => {
                    quote = Quote::None;
                }
                (Quote::None | Quote::AnsiC, b'\\') => {
                    quoted = true;
                    i += 1;
                    if let Some(next) = self.byte(i) {
                        delimiter.push(next);
                    }
                }
                // Inside double quotes a backslash escapes only these, and is kept otherwise.
                (Quote::Double, b'\\')
                    if matches!(self.byte(i + 1), Some(b'"' | b'\\' | b'$' | b'`')) =>
                {
                    i += 1;
                    if let Some(next) = self.byte(i) {
                        delimiter.push(next);
                    }
                }
                // A carriage return is no metacharacter to Bash, so it is part of the word, and
                // a delimiter line matches it only when it ends in one too.
                (
                    Quote::None,
                    b' ' | b'\t' | b'\n' | b';' | b'&' | b'|' | b'(' | b')' | b'<' | b'>',
                ) => break,
                (Quote::Single | Quote::Double | Quote::AnsiC, b'\n') => break,
                _ => delimiter.push(c),
            }
            i += 1;
        }
        if !delimiter.is_empty() {
            let pending = Pending {
                delimiter,
                strip_tabs,
                quoted,
                segment: self.segment_index(),
                closer: self.closer(),
                depth: self.line_depth(),
                closed: false,
            };
            self.heredocs
                .entry(self.line_depth())
                .or_default()
                .push(pending);
        }
    }

    /// The character that closes the innermost substitution around the scan that Bash parses
    /// with the line it stands in, through the groups between them: a command or process
    /// substitution, a `${ command; }` or a `${| command; }`. `None` when a backtick
    /// substitution, which Bash parses when it runs it, arithmetic or nothing comes first. No
    /// here-document opens inside a `$((`, `<((` or `>((` the flat reading bounds
    /// ([`Splitter::bounds`]), so none of those comes first.
    fn closer(&self) -> Option<u8> {
        for paren in self.parens.iter().rev() {
            self.tally(1);
            match paren {
                Paren::Group | Paren::Brace | Paren::List => {}
                Paren::Substitution | Paren::ProcessInput | Paren::ProcessOutput => {
                    return Some(b')');
                }
                Paren::BraceSubstitution | Paren::ValueSubstitution => return Some(b'}'),
                _ => return None,
            }
        }
        None
    }

    /// How many of the open constructs [hold lines](Paren::holds_lines).
    fn line_depth(&self) -> usize {
        self.line_holders
    }

    /// Reads the bodies that begin after the newline just read, returning where the scan goes on.
    /// They are those of the here-documents opened where the newline stands or deeper: one opened
    /// before a construct that holds lines waits for a newline after that construct closes. As
    /// Bash reads them, those left open inside a construct that has closed come first.
    fn read_heredocs(&mut self, at: usize) -> usize {
        let mut ready: Vec<Pending> = self
            .heredocs
            .split_off(&self.line_depth())
            .into_values()
            .rev()
            .flatten()
            .collect();
        self.tally(ready.len() + 1);
        // Bash reads the text of a `((` it reads as a subshell, up to where the second
        // parenthesis closes, again from a copy, and a body that would begin inside that text
        // begins at the line after the one that `)` stands on: the lines between are read as
        // commands. The bodies that waited for that line come first.
        while self.set_aside.last().is_some_and(|close| *close < at) {
            self.set_aside.pop();
        }
        self.waits_from.retain(|(close, _)| *close >= at);
        // The `)` they wait for stand in the open subshells, so there are no more of them than
        // the bound allows.
        self.tally(self.deferred.len());
        if self.deferred.iter().any(|(close, _)| *close < at) {
            let (waited, waiting): (Vec<_>, Vec<_>) = std::mem::take(&mut self.deferred)
                .into_iter()
                .partition(|(close, _)| *close < at);
            self.deferred = waiting;
            let mut bodies: Vec<Pending> = waited.into_iter().flat_map(|(_, b)| b).collect();
            bodies.append(&mut ready);
            ready = bodies;
        }
        // Bash parses a backtick substitution, a `$((` command substitution, a `<((` or `>((`
        // and a body's substitutions from their own text, later, and a here-document anywhere
        // in one takes its body as anywhere else.
        if let Some(&close) = self.set_aside.last()
            && !ready.is_empty()
            && !self.parens.iter().zip(&self.frames).any(|(paren, frame)| {
                matches!(paren, Paren::Backtick | Paren::Body) || frame.bound.is_some()
            })
        {
            if self.ends_where_it_waits(close, &mut ready) {
                self.close_substitution(at);
            }
            match self.deferred.iter_mut().find(|(waits, _)| *waits == close) {
                Some((_, bodies)) => bodies.append(&mut ready),
                None => self.deferred.push((close, ready)),
            }
            return at;
        }
        self.read_bodies(at, ready.into_iter())
    }

    /// Whether the bodies of `ready`, read from the line after the one the `)` at `close` stands
    /// on, come to one that a line holding its substitution's closing character ends, for a
    /// here-document that opened inside that substitution where the scan stands. Bash reads
    /// such a body as soon as it reads the subshell's text again, and the rest of that line
    /// right after: its closing character ends the substitution where the here-document stands,
    /// and the lines of the text after it are read outside the substitution. That body is
    /// marked `closed`. Each body that waits is read ahead once, from where the last one read
    /// ahead for the same `)` ended.
    fn ends_where_it_waits(&mut self, close: usize, ready: &mut [Pending]) -> bool {
        self.tally(self.waits_from.len() + 1);
        let known = self
            .waits_from
            .iter()
            .position(|(waits, _)| *waits == close);
        let mut start = match known.and_then(|index| self.waits_from.get(index)) {
            Some(&(_, from)) => from,
            None => {
                let Some(newline) =
                    (close..self.end).find(|&at| self.bytes.get(at) == Some(&b'\n'))
                else {
                    return false;
                };
                self.tally(newline - close + 1);
                newline + 1
            }
        };
        let depth = self.line_depth();
        let closer = self.closer();
        for pending in ready.iter_mut() {
            let (_, after) = self.body_end(start, self.end, pending);
            if pending.closer.is_some()
                && after < self.end
                && after > start
                && self.bytes.get(after - 1) != Some(&b'\n')
            {
                if pending.depth != depth || pending.closer != closer {
                    return false;
                }
                pending.closed = true;
                return true;
            }
            start = after;
        }
        match known.and_then(|index| self.waits_from.get_mut(index)) {
            Some(entry) => entry.1 = start,
            None => self.waits_from.push((close, start)),
        }
        false
    }

    /// Ends the innermost substitution around the scan that a here-document's closing character
    /// closes ([`Splitter::closer`]), with whatever is open inside it, at `at`.
    fn close_substitution(&mut self, at: usize) {
        loop {
            self.end_segment(at, false);
            let Some((paren, resume)) = self.pop() else {
                return;
            };
            if let Some(resume) = resume {
                self.resume(resume);
            }
            if matches!(
                paren,
                Paren::Substitution
                    | Paren::ProcessInput
                    | Paren::ProcessOutput
                    | Paren::BraceSubstitution
                    | Paren::ValueSubstitution
            ) {
                return;
            }
        }
    }

    /// Reads, from `at`, the bodies that waited for the line after the one a `)` that closed the
    /// second parenthesis of a `((` subshell stands on, when the scan reaches that line inside a
    /// quoted stretch, past a line continuation or anywhere else no newline calls for them. Bash
    /// reads them from that line as soon as it reads the subshell's text again, so they begin
    /// there all the same, and the stretch or the joined line goes on after them. Returns where
    /// the scan goes on, or `None` when no body waits for the line.
    fn read_waited(&mut self, at: usize) -> Option<usize> {
        let newline = at.checked_sub(1)?;
        self.tally(self.deferred.len());
        if self.open_bodies > 0
            || self.in_backtick()
            || !self.deferred.iter().any(|(close, _)| *close < newline)
        {
            return None;
        }
        while self.set_aside.last().is_some_and(|close| *close < newline) {
            self.set_aside.pop();
        }
        let (waited, waiting): (Vec<_>, Vec<_>) = std::mem::take(&mut self.deferred)
            .into_iter()
            .partition(|(close, _)| *close < newline);
        self.deferred = waiting;
        let bodies: Vec<Pending> = waited.into_iter().flat_map(|(_, b)| b).collect();
        Some(self.read_bodies(at, bodies.into_iter()))
    }

    /// Reads the bodies of `ready` in turn from `at`, giving each opener its body's span. A quoted
    /// delimiter's body is text and is skipped. At the first unquoted one the scan reads the body
    /// for the substitutions in it, up to its delimiter line, and the bodies after it wait for
    /// that ([`Splitter::end_body`]); the scan goes on at the body's start. Otherwise it goes on
    /// after the last delimiter line. Inside a backtick substitution each body ends at the latest
    /// at the backtick that ends it.
    fn read_bodies(&mut self, mut at: usize, mut ready: std::vec::IntoIter<Pending>) -> usize {
        while let Some(pending) = ready.next() {
            let body = at;
            // Bash reads a backtick substitution to its backtick before the here-documents in it,
            // so a body inside one ends there at the latest, and the scan goes on at that backtick.
            let end = if self.in_backtick() {
                self.backtick_end(at)
            } else {
                self.end
            };
            let (body_end, mut after) = self.body_end(at, end, &pending);
            // The closing character the line holds ended its substitution where the
            // here-document stands.
            if pending.closed
                && let Some(closer) = pending.closer
                && let Some(offset) = self
                    .bytes
                    .get(after..end)
                    .and_then(|rest| rest.iter().position(|byte| *byte == closer))
            {
                self.tally(offset + 1);
                after += offset + 1;
            }
            if let Some(opener) = self.segments.get_mut(pending.segment) {
                opener.heredocs.push(ByteSpan {
                    start: body as u64,
                    end: body_end as u64,
                });
            }
            at = after;
            if !pending.quoted {
                self.bodies.push(UnquotedBody {
                    after,
                    outer_end: self.end,
                    rest: ready,
                });
                self.end = body_end;
                self.dollar = None;
                self.suspend(Paren::Body, body);
                self.quotes.push(Quote::Body);
                return body;
            }
        }
        at
    }

    /// Where the body of `pending` that begins at `at` ends, at the start of the line that equals
    /// its delimiter, and where the scan goes on after that line; both are `end` when no line
    /// before it does. For `<<-` leading tabs are removed before the comparison. When the
    /// delimiter is unquoted, Bash joins a line that ends in an odd number of backslashes with the
    /// next before it compares them, so `EO\` and then `F` end a body delimited by `EOF`.
    fn body_end(&self, mut at: usize, end: usize, pending: &Pending) -> (usize, usize) {
        while at < end {
            let line_start = at;
            let mut line = Vec::new();
            // Where in the line each line continuation Bash joined stood.
            let mut breaks = Vec::new();
            loop {
                let line_end = (at..end)
                    .find(|&i| self.bytes.get(i) == Some(&b'\n'))
                    .unwrap_or(end);
                self.tally(2 * (line_end + 1 - at));
                let physical = self.bytes.get(at..line_end).unwrap_or_default();
                at = (line_end + 1).min(end);
                let backslashes = physical.iter().rev().take_while(|b| **b == b'\\').count();
                if !pending.quoted
                    && backslashes % 2 == 1
                    && line_end < end
                    && let Some((_, joined_line)) = physical.split_last()
                {
                    line.extend_from_slice(joined_line);
                    breaks.push(line.len());
                    continue;
                }
                line.extend_from_slice(physical);
                break;
            }
            let mut compared = line.as_slice();
            if pending.strip_tabs {
                while let Some(rest) = compared.strip_prefix(b"\t") {
                    compared = rest;
                }
            }
            if compared == pending.delimiter.as_slice() {
                return (line_start, at);
            }
            // Inside a substitution Bash parses with the line, a line that begins with the
            // delimiter and holds the substitution's closing character after it ends the body,
            // and the rest of the line is read as commands, from where it stands in the text.
            if let (Some(closer), Some(rest)) = (
                pending.closer,
                compared.strip_prefix(pending.delimiter.as_slice()),
            ) && rest.contains(&closer)
            {
                let prefix = line.len() - rest.len();
                let joined = breaks.iter().filter(|at| **at < prefix).count();
                return (line_start, line_start + prefix + 2 * joined);
            }
        }
        (end, end)
    }

    /// Ends the unquoted here-document body just read, with the substitutions it leaves open,
    /// takes back the segment it began after, and reads the bodies that wait for it, returning
    /// where the scan goes on.
    fn end_body(&mut self, body: UnquotedBody) -> usize {
        let at = self.end;
        self.end_segment(at, false);
        while let Some((paren, resume)) = self.pop() {
            let done = paren == Paren::Body;
            if let Some(resume) = resume {
                self.resume(resume);
                if !done {
                    self.end_segment(at, false);
                }
            }
            if done {
                break;
            }
        }
        if self.segment.tokens.is_empty() && self.token_start.is_none() {
            // The segment the body began after holds nothing yet, so it goes on after the
            // body's commands rather than in its place before them.
            self.slot = None;
        }
        self.end = body.outer_end;
        self.dollar = None;
        self.read_bodies(body.after, body.rest)
    }

    /// Reads the byte `c` at `at` inside a quoted stretch, `quote`, returning where the scan goes
    /// on. Inside double quotes and an unquoted here-document body, and inside a parameter
    /// expansion and an apostrophe there, a `$(`, a `$((`, a `${ command; }`, a `${| command; }`
    /// and a backtick open their substitution, inside which quoting starts afresh; inside a
    /// parameter expansion there quotes begin stretches of their own.
    fn quoted(&mut self, quote: Quote, c: u8, at: usize) -> usize {
        // Bash joins lines but inside single quotes and a `$'...'` stretch outside double quotes,
        // and it joins every one inside a backtick substitution, which it reads to its end first.
        let joins = self.in_backtick() || !matches!(quote, Quote::Single | Quote::AnsiC);
        if joins && c == b'\\' && self.byte(at + 1) == Some(b'\n') {
            self.join(at);
            return at + 2;
        }
        // A backslash escapes the byte after it, whatever that is.
        let next = if joins && c != b'\\' {
            self.peek(at)
        } else {
            self.byte(at + 1)
        };
        // Bash reads a backtick substitution to the next backtick no backslash escapes before it
        // reads anything inside it, each backslash there escaping the byte after it, inside
        // single quotes too.
        if self.in_backtick() {
            match c {
                b'`' => {
                    self.close_backtick(at);
                    return at + 1;
                }
                b'\\' => return at + 2,
                _ => {}
            }
        }
        match (quote, c) {
            (Quote::Single | Quote::AnsiC | Quote::Apostrophe | Quote::ExpansionAnsiC, b'\'')
            | (Quote::Double, b'"')
            | (Quote::Expansion, b'}') => {
                self.quotes.pop();
            }
            (Quote::Single, _) => {}
            (Quote::Apostrophe, b'\\') if next == Some(b'\'') => {}
            (_, b'\\') => return at + 2,
            (Quote::AnsiC, _) => {}
            (_, b'`') => self.suspend(Paren::Backtick, at),
            // `$$` is one expansion, so a parenthesis or a brace after it opens nothing.
            (_, b'$') => self.read_dollar(at),
            (_, b'(') if self.expands(at) => {
                if next == Some(b'(') && self.reads_arithmetic(at, true) {
                    self.suspend(Paren::ArithmeticExpansion, at);
                } else {
                    self.suspend(Paren::Substitution, at);
                    if next == Some(b'(') {
                        self.bound(at);
                    }
                }
            }
            (_, b'{') if self.expands(at) => match next {
                Some(b' ' | b'\t' | b'\n') => self.suspend(Paren::BraceSubstitution, at),
                Some(b'|') => {
                    self.suspend(Paren::ValueSubstitution, at);
                    return self.advance(at) + 1;
                }
                _ => self.push_quote(Quote::Expansion, at),
            },
            (Quote::Expansion, b'"') => self.push_quote(Quote::Double, at),
            (Quote::Expansion, b'\'') => {
                // With `extquote`, on by default, Bash decodes a `$'...'` inside an expansion in
                // double quotes, but not in a here-document body.
                let ansi = self.expands(at) && self.in_double_quotes();
                let quote = if ansi {
                    Quote::ExpansionAnsiC
                } else {
                    Quote::Apostrophe
                };
                self.push_quote(quote, at);
            }
            _ => {}
        }
        at + 1
    }

    /// Skips the comment that begins at `at`, to the end of its line or, inside a backtick
    /// substitution, to the backtick that ends it, returning where the scan goes on. Inside a
    /// backtick substitution a backslash escapes the byte after it, a backtick or a newline
    /// included.
    fn skip_comment(&self, mut at: usize) -> usize {
        let backtick = self.in_backtick();
        while let Some(c) = self.byte(at) {
            match c {
                b'\n' => break,
                b'`' if backtick => break,
                b'\\' if backtick => at += 1,
                _ => {}
            }
            at += 1;
        }
        at
    }

    /// The segments of the text from `start`, where the scan stopped when it stopped at
    /// [`MAX_DEPTH`], and how many steps it took.
    fn run(mut self, start: usize) -> (Vec<Segment>, Option<usize>, usize) {
        let mut i = start;
        loop {
            self.read_text(i);
            match self.ended() {
                Some(at) => i = at,
                None => break,
            }
        }
        self.end_segment(self.end, false);
        // A substitution the block leaves open ends with it, and so does the word around it.
        while let Some((_, resume)) = self.pop() {
            if let Some(resume) = resume {
                self.resume(resume);
                self.end_segment(self.end, false);
            }
        }
        self.credit_groups();
        (self.segments, self.stopped, self.steps.get())
    }

    /// Works out where each segment's command writes its standard output. A group's pipe and the
    /// redirections after its end apply to every command inside it, through the groups between
    /// them, but for a function's body, which takes only what follows its own end and the
    /// substitution around its definition, where it is called, and otherwise begins from
    /// [`CALLED`]; a substitution that takes output takes descriptor 1 of the commands inside
    /// it. The command's own pipe and redirections apply last. A group
    /// comes before the groups inside it, so one pass in order reaches each through the one
    /// around it.
    fn credit_groups(&mut self) {
        let mut ends = vec![(Descriptors::default(), false, false); self.groups.len()];
        for segment in &self.segments {
            if let Some(group) = segment.ends_group
                && let Some(end) = ends.get_mut(group)
            {
                *end = (segment.after_end, segment.piped, segment.pipes_errors);
            }
        }
        // Where the commands inside each group write, and where those inside a function defined
        // in it begin.
        let mut streams: Vec<(Streams, Streams)> = Vec::with_capacity(self.groups.len());
        for (group, around) in self.groups.iter().enumerate() {
            let (outer, defined) = around
                .and_then(|around| streams.get(around).copied())
                .unwrap_or((SCRIPT, CALLED));
            let (descriptors, piped, pipes_errors) = ends.get(group).copied().unwrap_or_default();
            let here = match self.kinds.get(group) {
                Some(GroupKind::Capture) => {
                    let mut captured = outer;
                    captured.0[1] = false;
                    (captured, captured)
                }
                Some(GroupKind::Definition) => {
                    (descriptors.ends(defined, piped, pipes_errors), defined)
                }
                _ => (descriptors.ends(outer, piped, pipes_errors), defined),
            };
            streams.push(here);
        }
        for segment in &mut self.segments {
            let outer = segment
                .group
                .and_then(|group| streams.get(group))
                .map_or(SCRIPT, |(outer, _)| *outer);
            segment.captured = !segment
                .own
                .ends(outer, segment.piped, segment.pipes_errors)
                .out();
        }
        self.tally(2 * self.segments.len() + self.groups.len());
    }

    /// Reads the text from `i` to the end of the block, or of the here-document body the scan is
    /// reading.
    fn read_text(&mut self, mut i: usize) {
        while let Some(c) = self.byte(i) {
            if !self.deferred.is_empty()
                && i > 0
                && self.bytes.get(i - 1) == Some(&b'\n')
                && let Some(next) = self.read_waited(i)
            {
                i = next;
                continue;
            }
            let quote = self.quote();
            if quote != Quote::None {
                i = self.quoted(quote, c, i);
                continue;
            }
            if c == b'\\' && self.byte(i + 1) == Some(b'\n') {
                // Bash joins the next line to this one before it reads either, so whatever stands
                // around a line continuation goes on, a word or a list's word included.
                self.join(i);
                i += 2;
                continue;
            }
            if self.in_word_text(i, c) {
                self.start_token(i);
                i += 1;
                continue;
            }
            if self.in_list() {
                // A list runs to its matching parenthesis within one word, whitespace, braces
                // and newlines included, and a `#` that begins a word of it starts a comment.
                // Inside a `${...}` parameter expansion a `#` begins no comment.
                let begins = std::mem::replace(&mut self.list_blank, false);
                match c {
                    b' ' | b'\t' | b'\r' | b'\n' => {
                        self.list_blank = true;
                        i += 1;
                        continue;
                    }
                    b'#' if begins && self.expansions == 0 => {
                        i = self.skip_comment(i);
                        continue;
                    }
                    b'{' if !self.expands(i) => {
                        self.start_token(i);
                        i += 1;
                        continue;
                    }
                    b'}' if self.expansions == 0 => {
                        self.start_token(i);
                        i += 1;
                        continue;
                    }
                    b')' if self.expansions == 0 => {
                        self.pop();
                        self.start_token(i);
                        i += 1;
                        continue;
                    }
                    _ => {}
                }
            }
            if self.in_conditional() {
                // Inside `[[ ... ]]` parentheses group, `|` and `&` are operators and braces are
                // words, so none of them ends the conditional's segment, and a newline goes on
                // with it. A newline that ends its `]]` ends the segment.
                let word = match c {
                    b'(' | b'{' => !self.expands(i),
                    b'}' => self.expansions == 0,
                    // Bash ends a word at each of these, so a `]]` right before one ends the
                    // conditional, and the operator is read outside it, as in `([[ -f x ]])` or
                    // `[[ -f x ]]>/dev/null`. Any other word goes on.
                    b')' | b'|' | b'&' | b'<' | b'>' => {
                        if self.ends_conditional_at(i) {
                            self.end_token(i);
                        }
                        self.in_conditional() && matches!(c, b')' | b'|' | b'&')
                    }
                    b'\n' => {
                        self.end_token(i);
                        if self.in_conditional() {
                            i = self.read_heredocs(i + 1);
                            continue;
                        }
                        false
                    }
                    _ => false,
                };
                if word {
                    self.start_token(i);
                    i += 1;
                    continue;
                }
            }
            match c {
                b'\\' => {
                    self.start_token(i);
                    i += 2;
                    continue;
                }
                b'\'' => {
                    self.start_token(i);
                    let quote = if self.expands(i) {
                        Quote::AnsiC
                    } else {
                        Quote::Single
                    };
                    self.push_quote(quote, i);
                }
                b'"' => {
                    self.start_token(i);
                    self.push_quote(Quote::Double, i);
                }
                b'`' => {
                    if self.in_backtick() {
                        self.close_backtick(i);
                    } else {
                        self.start_token(i);
                        self.suspend(Paren::Backtick, i);
                    }
                }
                // Bash reads arithmetic to its closing parenthesis before it reads anything
                // inside, so a `#` there begins no comment.
                b'#' if self.token_start.is_none()
                    && self.expansions == 0
                    && !self.in_arithmetic() =>
                {
                    i = self.skip_comment(i);
                    continue;
                }
                // Bash reads a `${...}` parameter expansion to its brace as part of the word, so
                // a blank, a newline, `;`, `|` or `&` inside it separates no command, and a `#`
                // after a blank there begins no comment.
                b' ' | b'\t' | b'\r' | b'\n' | b';' | b'|' | b'&' if self.expansions > 0 => {
                    self.start_token(i);
                }
                b'\n' => {
                    self.end_segment(i, false);
                    i = self.read_heredocs(i + 1);
                    continue;
                }
                // Bash reads a bracket it matches whole, whitespace included.
                b' ' | b'\t' | b'\r' if self.brackets > 0 => {}
                b' ' | b'\t' | b'\r' => self.end_token(i),
                // `>|` is a redirection operator, whose `|` pipes nothing.
                b'|' if self.lead_so_far(i) == Lead::Operator(">") => self.start_token(i),
                b'|' => {
                    if self.peek(i) == Some(b'|') {
                        self.end_segment(i, false);
                        i = self.advance(i);
                    } else {
                        // `|&` also sends standard error into the pipe.
                        let errors = self.peek(i) == Some(b'&');
                        self.segment.pipes_errors = errors;
                        self.end_segment(i, true);
                        if errors {
                            i = self.advance(i);
                        }
                    }
                }
                b'&' => {
                    // `>&2` and `2>&1` duplicate a descriptor; the `&` is the redirection's.
                    let last = self.token_last(i).map(|(_, byte)| byte);
                    if matches!(last, Some(b'>' | b'<')) {
                        self.start_token(i);
                    } else if self.peek(i) == Some(b'>') && self.splits_words() {
                        // `&>` and `&>>` send standard output and standard error to a file, and
                        // the `&` ends the word before it.
                        self.end_token(i);
                        self.start_token(i);
                    } else {
                        self.end_segment(i, false);
                        if self.peek(i) == Some(b'&') {
                            i = self.advance(i);
                        }
                    }
                }
                b';' => {
                    self.end_segment(i, false);
                    // `;;`, `;&` and `;;&` end a `case` body, and a pattern list follows.
                    let next = self.peek(i);
                    if self.case_state() == Some(CaseState::Body)
                        && matches!(next, Some(b';' | b'&'))
                    {
                        i = self.advance(i);
                        if next == Some(b';') && self.peek(i) == Some(b'&') {
                            i = self.advance(i);
                        }
                        self.set_case(CaseState::Patterns);
                    }
                }
                b'{' => {
                    // `${NAME}` is a parameter expansion, not a group, and `${ ` or `${|`
                    // begins commands run in the shell itself.
                    if self.expands(i) {
                        match self.peek(i) {
                            Some(b' ' | b'\t' | b'\n') => self.suspend(Paren::BraceSubstitution, i),
                            Some(b'|') => {
                                self.suspend(Paren::ValueSubstitution, i);
                                i = self.advance(i);
                            }
                            // Bash reads arithmetic flat before it reads any parameter
                            // expansion inside it, so it counts every parenthesis there, as in
                            // `$(( ${x//(/} ))`: the expansion is plain text of the expression.
                            _ if self.in_arithmetic() => self.start_token(i),
                            _ => {
                                self.expansions += 1;
                                self.start_token(i);
                            }
                        }
                    } else {
                        // Only a `{` that stands as a word is the reserved word that opens a
                        // group; `{a,b}` and `{x}` are words of the command. In arithmetic, which
                        // Bash reads flat, a brace is part of the expression.
                        let group = self.token_start.is_none()
                            && !self.in_arithmetic()
                            && self.brace_ends_word(i);
                        // After a command word, as in `echo { a }`, Bash reads it as an argument,
                        // and its `}` ends nothing.
                        if group && begins_group(&self.segment.tokens) {
                            let named = names_function(&self.segment.tokens);
                            self.segment.opens_group = true;
                            self.end_segment(i, false);
                            self.take_brace_body();
                            self.defining |= named;
                            self.open(Paren::Brace, i);
                            self.segment.group = self.group;
                        } else {
                            self.start_token(i);
                        }
                    }
                }
                b'}' => {
                    if self.expansions > 0 {
                        self.expansions -= 1;
                        self.start_token(i);
                    } else {
                        // Only a `}` where a command word could stand ends a group or a
                        // substitution: first in its segment, or after the word that ends a
                        // compound command or the `]]` that ends a conditional. Bash reads it as
                        // a word of its own there only when it stands as one, as in `}; rm a`,
                        // but for inside a `${ command; }` or `${| command; }`, where it ends
                        // whatever comes after it, as in `${ echo a; }b`. Anywhere else it is
                        // part of a word, as in `}rm a`, and so is a `}` after a carriage
                        // return.
                        let carriage = self.after_carriage(i);
                        let tokens = &self.segment.tokens;
                        let closes = self.token_start.is_none()
                            && !carriage
                            && (self.segment.conditional_end == Some(tokens.len())
                                || self.segment.compound_end == Some(tokens.len())
                                || ends_compound(tokens))
                            && (self.brace_substitutions > 0 || self.brace_ends_word(i));
                        if closes {
                            self.end_segment(i, false);
                            self.close(Paren::is_brace);
                        } else {
                            self.start_token(i);
                        }
                    }
                }
                b'[' => {
                    if self.brackets > 0 || self.expands(i) || self.subscript_at(i) {
                        self.brackets += 1;
                    }
                    self.start_token(i);
                }
                b']' => {
                    self.brackets = self.brackets.saturating_sub(1);
                    self.start_token(i);
                }
                // Inside a `${...}` parameter expansion, a `$[...]` or a subscript Bash reads whole,
                // a parenthesis is part of the word, but for a `$(` or `$((` and the parenthesis
                // that ends it. Bash's flat reading of arithmetic counts every parenthesis in a
                // `$[...]` or a subscript, as in `$(( a[1 ))`, so there they group as anywhere in
                // arithmetic.
                b'(' if (self.expansions > 0 || self.whole_bracket()) && !self.expands(i) => {
                    self.start_token(i);
                }
                b')' if self.expansions > 0 || self.whole_bracket() => self.start_token(i),
                // The optional `(` before a pattern list opens nothing.
                b'(' if self.case_state() == Some(CaseState::Patterns)
                    && self.token_start.is_none()
                    && self.segment.tokens.len() == self.pattern_from => {}
                b'(' => {
                    if self.opens_list(i) {
                        self.open(Paren::List, i);
                        self.list_blank = true;
                        self.start_token(i);
                        i += 1;
                        continue;
                    }
                    let last = self.token_last(i).map(|(_, byte)| byte);
                    // In an array assignment's list Bash reads a `(` that opens no substitution
                    // as a syntax error, drops the rest of the line and reads the next one as a
                    // new command, so the list ends here and nothing more of the line is read.
                    if self.in_list() && !matches!(last, Some(b'$' | b'<' | b'>')) {
                        self.close(|paren| paren == Paren::List);
                        i = self.skip_comment(i);
                        continue;
                    }
                    let double = self.peek(i) == Some(b'(');
                    // `$((`, and a `((` where a token begins, open an arithmetic expression when
                    // Bash reads one there, and otherwise a command substitution or a subshell
                    // that begins with a subshell. Inside arithmetic a `((` groups twice, and a
                    // `<(` or `>(` groups too: Bash runs no process substitution there, and its
                    // flat reading counts their parentheses as any other.
                    let arithmetic = self.in_arithmetic();
                    let paren = match last {
                        Some(b'$') if double && self.reads_arithmetic(i, true) => {
                            Paren::ArithmeticExpansion
                        }
                        None if double && (arithmetic || self.reads_arithmetic(i, false)) => {
                            Paren::Arithmetic
                        }
                        Some(b'$') => Paren::Substitution,
                        Some(b'<') if !arithmetic => Paren::ProcessInput,
                        Some(b'>') if !arithmetic => Paren::ProcessOutput,
                        _ => Paren::Group,
                    };
                    if double && last.is_none() && paren == Paren::Group {
                        let second = self.after(i);
                        if let Some(&close) = self.closes.get(&second) {
                            self.set_aside.push(close);
                        }
                    }
                    if matches!(paren, Paren::Group | Paren::Arithmetic) {
                        // The segment it ends stands outside it.
                        self.end_words(i);
                        self.open(paren, i);
                        self.segment.opens_group = true;
                        self.end_segment(i, false);
                    } else {
                        // A substitution is part of the word it stands in. Bash finds the end of
                        // a `<((` or `>((` as it finds a `$((`'s, by a flat reading, though it
                        // never reads one as arithmetic, and parses its commands later.
                        let process = matches!(paren, Paren::ProcessInput | Paren::ProcessOutput);
                        if double && process {
                            self.reads_arithmetic(i, true);
                        }
                        self.suspend(paren, i);
                        if double && (paren == Paren::Substitution || process) {
                            self.bound(i);
                        }
                    }
                }
                b')' => {
                    // The word before it may be the `esac` that ends the `case` command.
                    self.end_token(i);
                    let pattern = self.case_state() == Some(CaseState::Patterns);
                    self.end_segment(i, false);
                    // The `)` that ends a pattern list closes nothing.
                    if pattern {
                        self.set_case(CaseState::Body);
                    } else if self
                        .frames
                        .last()
                        .is_some_and(|frame| frame.bound.is_some())
                    {
                        // The word a `$((` Bash reads as a command substitution, or a `<((` or
                        // `>((`, stands in ends only where the parenthesis closes in the flat
                        // reading, at its bound. When Bash expands it, the substitution ends
                        // where its commands do, here, and the text after it up to that bound is
                        // part of the word.
                        let until = self.end;
                        self.close(|_| true);
                        self.tally(self.quotes.len());
                        self.word_text.push(WordText {
                            until,
                            depth: self.parens.len(),
                            outer: self.end,
                            quotes: self.quotes.clone(),
                        });
                        self.end = self.end.min(until + 1);
                    } else {
                        let defines = self.closes_definition(i);
                        let open = self.parens.len();
                        let opened = self.frames.last().map(|frame| frame.opened);
                        self.close(|paren| !paren.is_brace() && paren != Paren::Backtick);
                        self.defining = defines;
                        if self.parens.len() < open {
                            self.closed_at(opened, i);
                        }
                    }
                }
                // Its target decides where the descriptor it opens points
                // ([`Splitter::read_target`]).
                b'>' => self.read_operator(c, i),
                b'<' => {
                    self.read_operator(c, i);
                    if self.peek(i) == Some(b'<') {
                        let second = self.advance(i);
                        if self.peek(second) == Some(b'<') {
                            // A here-string: its word is a token on this line, and no body
                            // follows.
                            i = self.advance(second) + 1;
                            continue;
                        }
                        // In arithmetic, a `${...}` expansion, a bracket Bash reads whole or an
                        // array assignment's list, `<<` is no here-document.
                        if !self.in_arithmetic()
                            && self.expansions == 0
                            && self.brackets == 0
                            && !self.in_list()
                        {
                            self.segment.heredoc_openers.push(i);
                            if self.bounds == 0 && self.word_text.is_empty() {
                                self.heredoc_at(second);
                            }
                        }
                        i = second + 1;
                        continue;
                    }
                }
                b'-' if self.closes_descriptor(i) => {
                    self.start_token(i);
                    self.end_token(i + 1);
                }
                b'$' => {
                    self.start_token(i);
                    // `$$` is one expansion, so a quote after it begins no `$'...'`.
                    self.read_dollar(i);
                }
                _ => self.start_token(i),
            }
            i += 1;
        }
    }
}

/// A token that begins with `>` or `<`, or holds `>` or `<` after only digits or `&`, or after
/// a `{NAME}` that receives a new descriptor.
pub(crate) fn is_redirection(text: &str) -> bool {
    let text = after_named_descriptor(text);
    if text.starts_with('>') || text.starts_with('<') {
        return true;
    }
    match text.find(['>', '<']) {
        Some(at) => text
            .get(..at)
            .is_some_and(|head| head.bytes().all(|b| b.is_ascii_digit() || b == b'&')),
        None => false,
    }
}

/// Each file a command's redirections open for writing from its start, so whatever was there
/// before is gone: `>`, `>|`, `&>`, each with any descriptor number or `{NAME}` before it, but
/// not `>>`, `&>>` or `<>`, which keep what the file held. Each comes with where its operator
/// stands and its target as written, from the same token or the next.
pub(crate) fn truncating_writes(invocation: &Invocation) -> Vec<(ByteSpan, String)> {
    let tokens: Vec<&Token> = invocation
        .redirections
        .iter()
        .chain(invocation.tokens.iter().flatten())
        .collect();
    let mut found = Vec::new();
    for (index, token) in tokens.iter().enumerate() {
        let Some(read) = redirection(after_named_descriptor(&token.text)) else {
            continue;
        };
        let truncates = if read.both {
            read.written == "&>"
        } else {
            read.operator == Operator::Open && matches!(read.written, ">" | ">|")
        };
        if !truncates {
            continue;
        }
        let target = if read.rest.is_empty() {
            match tokens.get(index + 1) {
                Some(next) => next.text.as_str(),
                None => continue,
            }
        } else {
            read.rest
        };
        if !unquote(target).is_empty() {
            found.push((token.span, target.to_owned()));
        }
    }
    found
}

/// A redirection operator standing alone, with any descriptor number or `{NAME}` before it,
/// whose target is the next token: `>`, `2>`, `{fd}>`, `<<<` or `<<-`, but not `2>&1` or `>&-`,
/// which name their own.
pub(crate) fn is_bare_redirection(text: &str) -> bool {
    let text = after_named_descriptor(text);
    is_redirection(text)
        && (text.ends_with(['>', '<', '&', '|']) || text.ends_with("<<-"))
        && text
            .bytes()
            .all(|b| matches!(b, b'>' | b'<' | b'&' | b'|' | b'-') || b.is_ascii_digit())
}

/// `text` from the redirection operator after a `{NAME}` or `{NAME[subscript]}` it begins with,
/// which names a variable that receives a new descriptor, or `text` itself.
fn after_named_descriptor(text: &str) -> &str {
    let mut lead = Lead::Empty;
    for (at, byte) in text.bytes().enumerate() {
        if lead == Lead::Named && matches!(byte, b'>' | b'<') {
            return text.get(at..).unwrap_or(text);
        }
        lead = lead.after(byte);
        if !matches!(
            lead,
            Lead::Brace
                | Lead::Name
                | Lead::Bracket
                | Lead::Subscript(_)
                | Lead::Indexed
                | Lead::Named
        ) {
            return text;
        }
    }
    text
}

/// The `env` names the file binds to a secret slot, in the frontmatter's order.
pub(crate) fn secret_names(command: &Command) -> Vec<&str> {
    command
        .frontmatter
        .env
        .iter()
        .flatten()
        .filter(|(_, value)| matches!(value, EnvValue::Secret(_)))
        .map(|(name, _)| name.as_str())
        .collect()
}

/// A byte of a variable name.
pub(crate) fn name_byte(byte: u8) -> bool {
    byte.is_ascii_alphanumeric() || byte == b'_'
}

/// How [`references`] treats quotes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Quotes {
    /// As a shell expands: nothing inside single quotes, inside `$'...'` or after a backslash
    /// refers, a double-quoted stretch refers as unquoted text does, and `$$` is one expansion.
    Shell,
    /// Not at all, for text a program other than the shell may expand.
    Ignored,
}

/// The names in `secrets` that `text` refers to as `$NAME` or `${NAME`, in the order they appear.
/// The name run is read whole, so `$NAME_2` doesn't refer to `NAME`, and `${#NAME}` refers to
/// nothing.
pub(crate) fn references<'a>(text: &[u8], secrets: &[&'a str], quotes: Quotes) -> Vec<&'a str> {
    let shell = quotes == Quotes::Shell;
    let mut found = Vec::new();
    let mut quote = Quote::None;
    let mut i = 0;
    while let Some(byte) = text.get(i).copied() {
        match (quote, byte) {
            (Quote::Single, b'\'') | (Quote::AnsiC, b'\'') | (Quote::Double, b'"') => {
                quote = Quote::None;
            }
            (Quote::Single, _) => {}
            (Quote::AnsiC | Quote::Double, b'\\') => i += 1,
            (Quote::AnsiC, _) => {}
            (Quote::None, b'\'') if shell => quote = Quote::Single,
            (Quote::None, b'"') if shell => quote = Quote::Double,
            (Quote::None, b'\\') if shell => i += 1,
            (Quote::None | Quote::Double, b'$') => {
                // `$$` is the shell's process ID, so neither a name nor a quote after it is
                // read as this `$`'s.
                if shell && text.get(i + 1) == Some(&b'$') {
                    i += 2;
                    continue;
                }
                if shell && quote == Quote::None && text.get(i + 1) == Some(&b'\'') {
                    quote = Quote::AnsiC;
                    i += 2;
                    continue;
                }
                let mut start = i + 1;
                if text.get(start) == Some(&b'{') {
                    start += 1;
                }
                let mut end = start;
                while text.get(end).is_some_and(|b| name_byte(*b)) {
                    end += 1;
                }
                let name = text.get(start..end).unwrap_or_default();
                if let Some(secret) = secrets.iter().find(|secret| secret.as_bytes() == name) {
                    found.push(*secret);
                }
                i = end.max(i + 1);
                continue;
            }
            _ => {}
        }
        i += 1;
    }
    found
}

/// Whether `text` is an assignment Bash accepts where a command begins: `NAME=`, `NAME+=`, or
/// either with a subscript after the name.
fn assigns(text: &str) -> bool {
    let name_end = text
        .bytes()
        .position(|b| !name_byte(b))
        .unwrap_or(text.len());
    let (name, rest) = text.split_at(name_end);
    if !name.starts_with(|c: char| c == '_' || c.is_ascii_alphabetic()) {
        return false;
    }
    let rest = match rest.strip_prefix('[') {
        Some(subscript) => match subscript.find(']') {
            Some(at) => subscript.get(at + 1..).unwrap_or_default(),
            None => return false,
        },
        None => rest,
    };
    rest.starts_with('=') || rest.starts_with("+=")
}

pub(crate) fn is_assignment(text: &str) -> bool {
    let Some((name, _)) = text.split_once('=') else {
        return false;
    };
    let mut chars = name.chars();
    chars
        .next()
        .is_some_and(|c| c == '_' || c.is_ascii_alphabetic())
        && chars.all(|c| c == '_' || c.is_ascii_alphanumeric())
}

/// The builtins whose arguments Bash reads as assignments, so an array assignment's list among
/// them is words.
const DECLARATIONS: [&str; 8] = [
    "alias", "declare", "eval", "export", "let", "local", "readonly", "typeset",
];

/// The reserved words after which Bash reads a command word in the same segment.
const BEFORE_COMMAND: [&str; 8] = ["!", "if", "then", "else", "elif", "while", "until", "do"];

/// The reserved words that begin a compound command other than a group, which `coproc` may
/// take with a name before it.
const COMPOUND: [&str; 7] = ["if", "while", "until", "for", "select", "case", "[["];

/// The words [`Splitter::read_compound`] follows: those that begin, go on with or end a
/// compound command or a conditional.
const COMPOUND_WORDS: [&str; 13] = [
    "if", "while", "until", "for", "select", "case", "[[", "]]", "in", "do", "fi", "done", "esac",
];

/// Where the simple command of a segment begins: after the reserved words Bash reads before a
/// command word, and after the name a `coproc` gives a compound command. A reserved word counts
/// only unquoted and written exactly so, which comparing the token's text as written ensures.
fn command_start(tokens: &[Token], opens_group: bool) -> usize {
    command_start_from(tokens, 0, opens_group).0
}

/// [`command_start`], reading the reserved words from `from`, a place an earlier reading of the
/// same segment stood. With it comes the place a reading of the segment with more tokens may
/// start from: the last place before a reserved word whose reading looked past the last token.
fn command_start_from(tokens: &[Token], from: usize, opens_group: bool) -> (usize, usize) {
    let text = |at: usize| tokens.get(at).map(|token| token.text.as_str());
    let mut at = from;
    let mut resume = from;
    let mut settled = true;
    loop {
        let here = at;
        match text(at) {
            Some(word) if BEFORE_COMMAND.contains(&word) => at += 1,
            Some("time") => {
                at += 1;
                if text(at) == Some("-p") {
                    at += 1;
                }
                if text(at) == Some("--") {
                    at += 1;
                }
                // A `-p` or a `--` may still come.
                settled &= at < tokens.len();
            }
            Some("coproc") => {
                at += 1;
                // `coproc NAME while ...` and `coproc NAME { ...; }` name the coprocess; in
                // `coproc NAME args` the word is the command.
                let named = match text(at + 1) {
                    Some(next) => COMPOUND.contains(&next),
                    None => opens_group,
                };
                if named && text(at).is_some_and(|word| !COMPOUND.contains(&word)) {
                    at += 1;
                }
                settled &= here + 2 < tokens.len();
            }
            _ => return (at, if settled { at } else { resume }),
        }
        if settled {
            resume = at;
        }
    }
}

/// Whether `tokens`, a segment so far, leave Bash reading a reserved word next: they are empty,
/// or they are the `fi`, `done` or `esac` that ends a compound command. The splitter follows the
/// `]]` that ends a conditional itself.
fn ends_compound(tokens: &[Token]) -> bool {
    match tokens
        .get(command_start(tokens, false)..)
        .unwrap_or_default()
    {
        [] => tokens.is_empty(),
        [word] => ["fi", "done", "esac"].contains(&word.text.as_str()),
        _ => false,
    }
}

/// Whether the last of `tokens`, a segment that begins at a group's or a subshell's end, leaves
/// what follows applying to that group: it is a redirection or a redirection's target, or a `fi`,
/// `done` or `esac` right after the end or after another, which ends a compound command around
/// the group. Bash reads `then`, `do`, `else` or `elif` there with no separator before it, and
/// anything after one of those, or after any other word, belongs to another command.
fn applies_to_group(tokens: &[Token]) -> bool {
    let compound_end = |token: &Token| ["fi", "done", "esac"].contains(&token.text.as_str());
    match tokens {
        [.., before, _] if is_bare_redirection(&before.text) => true,
        [.., last] if is_redirection(&last.text) => true,
        [last] => compound_end(last),
        [.., before, last] => compound_end(before) && compound_end(last),
        [] => true,
    }
}

/// Whether a `{` after `tokens`, the start of a segment, stands where Bash reads a reserved word:
/// after the reserved words before a command word, `coproc` and its name, or `function NAME`
/// after those reserved words.
fn begins_group(tokens: &[Token]) -> bool {
    command_start(tokens, true) == tokens.len() || names_function(tokens)
}

/// Whether `tokens`, the start of a segment, end with `function NAME` where a command word could
/// stand, after the reserved words before one, so a `{` or a compound command after them is the
/// function's body.
fn names_function(tokens: &[Token]) -> bool {
    matches!(
        tokens.get(command_start(tokens, true)..),
        Some([function, _]) if function.text == "function"
    )
}

/// What a scan of a `bash` block found.
#[derive(Debug)]
pub(crate) struct Scanned {
    /// Every command the scan read.
    pub(crate) invocations: Vec<Invocation>,
    /// The part of the block the scan didn't read, when it stopped at [`MAX_DEPTH`]: from the
    /// byte that would have opened one construct more to the end of the block.
    pub(crate) unread: Option<ByteSpan>,
}

/// Every command in a `bash` block's content lines, `file[span]`.
pub(crate) fn bash_invocations(bytes: &[u8], span: ByteSpan) -> Scanned {
    split(bytes, span).0
}

/// [`bash_invocations`], with how many steps the scan took: bytes read and copied, and tokens,
/// here-documents and quoted stretches looked at.
fn split(bytes: &[u8], span: ByteSpan) -> (Scanned, usize) {
    let start = usize::try_from(span.start).unwrap_or(usize::MAX);
    let end = usize::try_from(span.end)
        .unwrap_or(usize::MAX)
        .min(bytes.len());
    if start >= end {
        let scanned = Scanned {
            invocations: Vec::new(),
            unread: None,
        };
        return (scanned, 0);
    }
    let splitter = Splitter::new(bytes, start, end);
    let (segments, stopped, mut steps) = splitter.run(start);
    // A command's standard output goes into the pipe after it unless its own redirections point
    // descriptor 1 elsewhere first.
    let readers: Vec<Option<usize>> = segments
        .iter()
        .map(|segment| {
            (segment.piped && segment.own.0[1] == Source::Fd(1))
                .then_some(segment.reader)
                .flatten()
        })
        .collect();
    let mut found: Vec<Option<Invocation>> = segments
        .into_iter()
        .map(|segment| {
            steps += segment.tokens.len() + segment.heredoc_openers.len() + 1;
            let start = command_start(&segment.tokens, segment.opens_group);
            let mut openers = segment.heredoc_openers;
            openers.sort_unstable();
            // A here-document that opens inside a token ends the word Bash reads, so a token
            // such as `a[1<<2]=3` whose subscript the splitter did not read whole assigns nothing.
            let assignment = |token: &Token| {
                let after_start = openers.partition_point(|&at| at as u64 <= token.span.start);
                assigns(&token.text)
                    && openers
                        .get(after_start)
                        .is_none_or(|&at| at as u64 >= token.span.end)
            };
            let mut tokens = segment.tokens.into_iter().skip(start).peekable();
            // Assignments and redirections may come before the command word in any order.
            let mut redirections = Vec::new();
            while let Some(token) =
                tokens.next_if(|token| assignment(token) || is_redirection(&token.text))
            {
                if assignment(&token) {
                    continue;
                }
                let bare = is_bare_redirection(&token.text);
                redirections.push(token);
                if bare && let Some(target) = tokens.next() {
                    redirections.push(target);
                }
            }
            let word = tokens.next()?;
            // A body's span is recorded before the scan reads the body, so a body that begins
            // where the scan stopped, or runs past that place, would hold bytes it didn't read:
            // the first is dropped and the second ends there.
            let mut heredocs = segment.heredocs;
            if let Some(at) = stopped {
                let at = at as u64;
                heredocs.retain(|body| body.start < at);
                for body in &mut heredocs {
                    body.end = body.end.min(at);
                }
            }
            Some(Invocation {
                program: program_of(&word.text),
                word,
                tokens: tokens.map(Some).collect(),
                stdout_captured: segment.captured,
                heredocs,
                redirections,
                pipe_reader: None,
            })
        })
        .collect();
    for (index, reader) in readers.into_iter().enumerate() {
        let words = reader
            .and_then(|reader| found.get(reader))
            .and_then(Option::as_ref)
            .map(|reader| {
                std::iter::once(reader.word.text.clone())
                    .chain(
                        reader
                            .tokens
                            .iter()
                            .flatten()
                            .map(|token| token.text.clone()),
                    )
                    .collect::<Vec<_>>()
            });
        if let Some(Some(invocation)) = found.get_mut(index) {
            invocation.pipe_reader = words;
        }
    }
    let invocations = found.into_iter().flatten().collect();
    let scanned = Scanned {
        invocations,
        unread: stopped.map(|at| ByteSpan {
            start: at as u64,
            end: end as u64,
        }),
    };
    (scanned, steps)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The invocations of `block`, scanned whole.
    fn scan(block: &str) -> Vec<Invocation> {
        let span = ByteSpan {
            start: 0,
            end: block.len() as u64,
        };
        bash_invocations(block.as_bytes(), span).invocations
    }

    /// Each invocation's program and tokens, as written.
    fn commands(block: &str) -> Vec<String> {
        scan(block)
            .into_iter()
            .map(|invocation| {
                let mut words = vec![invocation.word.text];
                words.extend(invocation.tokens.into_iter().flatten().map(|t| t.text));
                words.join(" ")
            })
            .collect()
    }

    /// The text of each here-document body the invocations open.
    fn bodies(block: &str) -> Vec<String> {
        scan(block)
            .into_iter()
            .flat_map(|invocation| invocation.heredocs)
            .map(|body| block[body.start as usize..body.end as usize].to_owned())
            .collect()
    }

    /// Each invocation's program.
    fn programs(block: &str) -> Vec<String> {
        scan(block).into_iter().map(|i| i.program).collect()
    }

    #[test]
    fn a_reserved_word_before_a_command_word_is_skipped() {
        let block = "if ! printf '%s' \"$TOKEN\" | curl -H @- x; then rm a; fi\n\
                     while ! test -e b; do mv b c; done\n\
                     until ssh h true; do :; done\n\
                     if false; then :; elif unlink d; then :; else rmdir e; fi\n\
                     ! ! echo f\n";
        assert_eq!(
            commands(block),
            [
                "printf '%s' \"$TOKEN\"",
                "curl -H @- x",
                "rm a",
                "fi",
                "test -e b",
                "mv b c",
                "done",
                "ssh h true",
                ":",
                "done",
                "false",
                ":",
                "unlink d",
                ":",
                "rmdir e",
                "fi",
                "echo f"
            ]
        );
    }

    #[test]
    fn time_is_skipped_with_its_option_and_its_end_of_options() {
        assert_eq!(
            commands("time rm a\ntime -p rm b\ntime -p -- rm c\ntime -- rm d\n! time -p ! rm e\n"),
            ["rm a", "rm b", "rm c", "rm d", "rm e"]
        );
        // `-p` comes only right after `time`, so after `--` it is the command word.
        assert_eq!(commands("time -- -p x\n"), ["-p x"]);
    }

    #[test]
    fn a_coprocess_name_is_no_command_word() {
        assert_eq!(
            programs(
                "coproc printf '%s' x\ncoproc rm { cat; }\ncoproc rm (cat)\n\
                 coproc rm while read -r l; do :; done\ncoproc if true; then :; fi\n\
                 coproc { shred -u k; }\ncoproc unlink f\ncoproc rm {\tcat; }\ncoproc rm {(cat)}\n"
            ),
            [
                "printf", "cat", "cat", "read", ":", "done", "true", ":", "fi", "shred", "unlink",
                "cat", "cat"
            ]
        );
    }

    #[test]
    fn a_brace_inside_a_word_names_no_coprocess() {
        // Bash runs `rm a b` and `rm {x}`: only a `{` that stands as a word opens a group, and
        // one inside a word is part of it.
        assert_eq!(
            commands("coproc rm {a,b}\ncoproc rm {x}\n"),
            ["rm {a,b}", "rm {x}"]
        );
    }

    #[test]
    fn a_subscript_after_a_reserved_word_or_a_redirection_opens_no_here_document() {
        let block = "! a[1<<2]=3 cat\nrm i\nif a[1<<2]=3 true; then :; fi\nrm j\n\
                     2>/dev/null a[1<<2]=3 cat\nrm k\ntime -p > out b[1]=2 a[1<<2]=3 cat\nrm l\n\
                     coproc a[1<<2]=3 cat\nrm m\ncoproc n a[1<<2]=3\nrm o\n";
        assert_eq!(bodies(block), Vec::<String>::new());
        assert_eq!(
            programs(block),
            [
                "cat", "rm", "true", ":", "fi", "rm", "cat", "rm", "cat", "rm", "cat", "rm", "n",
                "rm"
            ]
        );
    }

    #[test]
    fn a_subscript_bash_reads_as_an_argument_opens_a_here_document() {
        // After an assignment and then a redirection, and as a redirection's target, Bash reads
        // `a[1` as a word that is no assignment and `<<` after it as a here-document, which ends
        // the word. So it runs `a[1` after `X=1 >out`, and `cat` after `2>`, whose target is
        // `a[1`.
        let block = "X=1 >out a[1<<2]=3 rm -rf x\nrm i\n2]=3\n2> a[1<<2]=3 cat\nrm j\n2]=3\n";
        assert_eq!(bodies(block), ["rm i\n", "rm j\n"]);
        assert_eq!(programs(block), ["a[1", "cat"]);
    }

    #[test]
    fn after_a_coprocess_word_assignments_keep_the_position_and_a_redirection_ends_it() {
        // Bash counts the word after `coproc` as it counts an assignment: assignments after it
        // keep reading subscripts whole, and a redirection after it ends that, while one right
        // after `coproc` doesn't.
        let block = "coproc n Y=1 a[1<<2]=3\nrm a\ncoproc 2> x a[1<<2]=3 cat\nrm b\n\
                     coproc n >out a[1<<2]=3 cat\nrm c\n2]=3\ncoproc 2> a[1<<2]=3 cat\nrm d\n2]=3\n";
        assert_eq!(bodies(block), ["rm c\n", "rm d\n"]);
        assert_eq!(programs(block), ["n", "rm", "cat", "rm", "n", "cat"]);
    }

    #[test]
    fn a_quoted_reserved_word_or_one_after_an_assignment_is_a_command_word() {
        assert_eq!(
            commands("'if' rm a\n\\! rm b\nX=1 time rm c\niff rm d\n"),
            ["'if' rm a", "\\! rm b", "time rm c", "iff rm d"]
        );
    }

    #[test]
    fn redirections_and_assignments_before_the_command_word_are_skipped_in_any_order() {
        let found = scan(
            "> out.txt A=1 echo \"$TOKEN\"\n2>/dev/null rm -rf a\n2> err.txt B+=x c[1]=y d[i]+=z rm b\n\
             0< prompt.txt <<< '/x' 2>&1 unlink e\n< in.txt\n",
        );
        let words: Vec<_> = found.iter().map(|i| i.program.as_str()).collect();
        assert_eq!(words, ["echo", "rm", "rm", "unlink"]);
        let redirections: Vec<Vec<&str>> = found
            .iter()
            .map(|i| i.redirections.iter().map(|t| t.text.as_str()).collect())
            .collect();
        assert_eq!(
            redirections,
            [
                vec![">", "out.txt"],
                vec!["2>/dev/null"],
                vec!["2>", "err.txt"],
                vec!["0<", "prompt.txt", "<<<", "'/x'", "2>&1"]
            ]
        );
        assert!(found[0].stdout_captured);
        assert!(!found[1].stdout_captured);
    }

    #[test]
    fn a_bare_redirection_is_only_its_operator_and_descriptor() {
        for bare in [
            ">", "2>", ">>", "&>", ">&", ">|", "<", "0<", "<<", "<<-", "<<<", "<>",
        ] {
            assert!(is_bare_redirection(bare), "{bare}");
        }
        for whole in [
            "2>&1",
            ">&2",
            ">&-",
            "<&0",
            ">out",
            "2>/dev/null",
            "<<EOF",
            "x",
        ] {
            assert!(!is_bare_redirection(whole), "{whole}");
        }
    }

    #[test]
    fn a_here_string_has_a_word_and_no_body() {
        let block = "jq -r .name <<< \"$payload\" > name.txt\nrm -rf build\n";
        assert_eq!(
            commands(block),
            ["jq -r .name <<< \"$payload\" > name.txt", "rm -rf build"]
        );
        assert_eq!(bodies(block), Vec::<String>::new());
    }

    #[test]
    fn a_here_string_word_may_be_unquoted_quoted_or_ansi_c_quoted() {
        assert_eq!(
            commands("cat <<<word; rm a\ncat <<< 'q; x'; rm b\ncat <<< $'it\\'s; x'; rm c\n"),
            [
                "cat <<<word",
                "rm a",
                "cat <<< 'q; x'",
                "rm b",
                "cat <<< $'it\\'s; x'",
                "rm c"
            ]
        );
    }

    #[test]
    fn a_here_string_inside_a_command_substitution_ends_with_it() {
        let found = scan("name=$(jq -r .name <<< \"$payload\")\nrm -rf build\n");
        let programs: Vec<_> = found.iter().map(|i| i.program.as_str()).collect();
        assert_eq!(programs, ["jq", "rm"]);
        assert!(found[0].stdout_captured);
        assert!(!found[1].stdout_captured);
    }

    #[test]
    fn a_here_document_after_a_here_string_is_read() {
        let block = "cat <<< x <<EOF\nrm inside\nEOF\nrm after\n";
        assert_eq!(commands(block), ["cat <<< x <<EOF", "rm after"]);
        assert_eq!(bodies(block), ["rm inside\n"]);
    }

    #[test]
    fn a_here_string_in_a_comment_or_a_string_is_text() {
        assert_eq!(
            commands("# cat <<< x\necho \"a <<< b\" 'c <<< d'\nrm z\n"),
            ["echo \"a <<< b\" 'c <<< d'", "rm z"]
        );
    }

    #[test]
    fn here_documents_keep_their_bodies() {
        let block = "cat <<EOF\nrm a\nEOF\ncat <<-'EOF'\n\trm b\n\tEOF\nrm c\n";
        assert_eq!(commands(block), ["cat <<EOF", "cat <<-'EOF'", "rm c"]);
        assert_eq!(bodies(block), ["rm a\n", "\trm b\n"]);
    }

    #[test]
    fn a_dollar_quoted_delimiter_loses_its_dollar_and_quotes() {
        let block = "cat <<$'EOF'\nrm a\nEOF\ncat <<$\"END\"\nrm b\nEND\nrm c\n";
        assert_eq!(commands(block), ["cat <<$'EOF'", "cat <<$\"END\"", "rm c"]);
        assert_eq!(bodies(block), ["rm a\n", "rm b\n"]);
    }

    #[test]
    fn a_shift_in_arithmetic_opens_no_here_document() {
        let block = "mask=$((1 << 4))\n((n <<= 1))\nrm z\n";
        assert_eq!(bodies(block), Vec::<String>::new());
        assert_eq!(commands(block).last().map(String::as_str), Some("rm z"));
    }

    #[test]
    fn a_command_substitution_inside_arithmetic_reads_its_here_document() {
        let block = "x=$(( $(cat <<EOF\n41\nEOF\n) + 1 ))\nrm z\n";
        assert_eq!(bodies(block), ["41\n"]);
        assert_eq!(commands(block).last().map(String::as_str), Some("rm z"));
    }

    #[test]
    fn a_backslash_escapes_a_quote_only_in_an_ansi_c_stretch() {
        assert_eq!(
            commands("printf '%s' $'it\\'s; rm x'; rm y\n"),
            ["printf '%s' $'it\\'s; rm x'", "rm y"]
        );
        // `$$` is the shell's process ID, so the quote after it is a plain single quote, which
        // a backslash doesn't end early; `\$` is a literal dollar sign.
        assert_eq!(
            commands("echo $$'a\\'; rm b\necho \\$'c'; rm d\n"),
            ["echo $$'a\\'", "rm b", "echo \\$'c'", "rm d"]
        );
    }

    #[test]
    fn a_shift_in_a_parameter_expansion_opens_no_here_document() {
        let block = "echo ${x/<</y}\nrm g\necho ${x:-<<EOF}\nrm h\necho ${a[1<<2]}\nrm n\n";
        assert_eq!(bodies(block), Vec::<String>::new());
        assert_eq!(
            commands(block),
            [
                "echo ${x/<</y}",
                "rm g",
                "echo ${x:-<<EOF}",
                "rm h",
                "echo ${a[1<<2]}",
                "rm n"
            ]
        );
    }

    #[test]
    fn a_shift_in_an_assignment_subscript_or_dollar_bracket_opens_no_here_document() {
        // A segment of assignments alone runs no command, and an assignment read whole is
        // skipped before the command word.
        let block = "a[1<<2]=3\nrm i\na[1 << 2]=3 b[1<<2]=4 rm j\necho $[1<<2]\nrm k\n";
        assert_eq!(bodies(block), Vec::<String>::new());
        assert_eq!(commands(block), ["rm i", "rm j", "echo $[1<<2]", "rm k"]);
    }

    #[test]
    fn a_subscript_where_a_command_begins_is_read_whole_without_an_assignment() {
        // Bash matches the bracket of a `NAME[` where a command begins whether or not `=`
        // follows it, so `x[1<<EOF]` is a word and the lines after it are commands.
        let block = "x[1<<EOF] && rm a\nrm b\nEOF\n";
        assert_eq!(bodies(block), Vec::<String>::new());
        assert_eq!(commands(block), ["x[1<<EOF]", "rm a", "rm b", "EOF"]);
    }

    #[test]
    fn a_subscript_outside_an_assignment_reads_its_here_document() {
        // Bash matches the bracket only where a command begins, so after a command word `<<`
        // opens a here-document.
        let block = "echo a[1<<EOF\nrm inside\nEOF\ndeclare b[1<<END\nrm too\nEND\nrm after\n";
        assert_eq!(bodies(block), ["rm inside\n", "rm too\n"]);
        assert_eq!(commands(block).last().map(String::as_str), Some("rm after"));
    }

    #[test]
    fn a_double_quoted_delimiter_drops_only_the_backslashes_bash_removes() {
        let block = "cat <<\"E\\\"F\"\nrm a\nE\"F\ncat <<\"E\\aF\"\nrm b\nE\\aF\nrm c\n";
        assert_eq!(bodies(block), ["rm a\n", "rm b\n"]);
        assert_eq!(commands(block).last().map(String::as_str), Some("rm c"));
    }

    #[test]
    fn a_single_quoted_delimiter_keeps_its_backslash() {
        let block = "cat <<'E\\F'\nrm a\nE\\F\nrm b\n";
        assert_eq!(bodies(block), ["rm a\n"]);
        assert_eq!(commands(block), ["cat <<'E\\F'", "rm b"]);
    }

    #[test]
    fn a_carriage_return_is_part_of_the_delimiter_and_its_line() {
        let crlf = "cat <<EOF\r\nrm a\r\nEOF\r\nrm b\r\n";
        assert_eq!(bodies(crlf), ["rm a\r\n"]);
        assert_eq!(commands(crlf), ["cat <<EOF", "rm b"]);
        // A delimiter line with a carriage return a plain delimiter lacks doesn't end the body.
        let mixed = "cat <<EOF\nrm a\nEOF\r\nrm b\n";
        assert_eq!(bodies(mixed), ["rm a\nEOF\r\nrm b\n"]);
        assert_eq!(commands(mixed), ["cat <<EOF"]);
    }

    #[test]
    fn a_double_parenthesis_is_arithmetic_only_where_its_second_parenthesis_closes_last() {
        // Bash reads `((` and `$((` as arithmetic only when the parenthesis that closes the
        // second one is followed by the `)` that closes the first; otherwise the first opens a
        // subshell or a command substitution that begins with a subshell.
        let block = "((rm a) )\n((rm b); rm c) > out\n((rm d) | rm e) > out\n\
                     x=$((rm f) )\nx=$((rm g); rm h)\nx=$((rm i) | rm j)\n\
                     ((rm k)\\\n)\nx=$((rm l)\\\n) > out\n\
                     for ((i = 0; i < 1; i++)); do rm m; done > out\n";
        // Bash removes a line continuation before the last `)` of a `$((` but not of a `((`, so
        // `rm k` is in a subshell and `rm l` in arithmetic, whose words run nothing and take no
        // redirection.
        assert_eq!(
            removals(block),
            [
                false, true, true, true, true, true, true, true, true, true, false, false, true
            ]
        );
        // A here-document in such a subshell is one, whose quoted body is text, while `<<` in
        // arithmetic is a shift.
        let block = "((true) ; cat <<'E'\nit's\nE\n)\nrm n\n";
        assert_eq!(bodies(block), ["it's\n"]);
        assert_eq!(commands(block).last().map(String::as_str), Some("rm n"));
        let block = "((cat <<'E')\\\n)\nrm o\nE\nx=$((cat <<'E')\\\n)\nrm p\nE\n";
        assert_eq!(bodies(block), ["rm o\n"]);
    }

    #[test]
    fn a_here_document_in_a_double_parenthesis_subshell_takes_its_body_after_it() {
        // Bash reads the text of a `((` it reads as a subshell, up to where its second
        // parenthesis closes, again from a copy, and a body that would begin inside it comes
        // from the input after that `)`: the lines between are commands.
        let block = "((cat <<'E'\nline\nrm a\nE\n) )\nrm b\nE\nrm c\n";
        assert_eq!(bodies(block), ["rm b\n"]);
        assert_eq!(removals(block), [false, false]);
        // A body that begins after that `)` is read as anywhere else.
        let block = "((cat <<'E') ; rm d\nline\nE\n)\nrm e\n";
        assert_eq!(bodies(block), ["line\n"]);
        assert_eq!(removals(block), [false, false]);
        // A body in a substitution there waits as well, and the rest of the line the `)` stands
        // on is read as commands before it.
        let block = "((x=$(cat <<'E'\n$(rm f)\nE\n)); rm g)\nrm h\nE\n";
        assert_eq!(bodies(block), ["rm h\n"]);
        assert_eq!(removals(block), [true, false]);
        // Bash reads such a body as soon as it reads the text again, so it begins at the line
        // after the `)` even when that line ends inside a quoted stretch or in a line
        // continuation, which go on after the body.
        let block = "((cat <<'E'\nrm k\n) ; echo \"a\nline\nE\nb\" )\nrm l\n\
                     ((cat <<'E'\nrm m\n) ; echo a \\\nlune\nE\necho b )\nrm n\n";
        assert_eq!(bodies(block), ["line\n", "lune\n"]);
        assert_eq!(removals(block), [false; 4]);
        // When a line holding the closing character of the substitution the here-document
        // stands in ends that body, Bash reads the rest of that line right after the
        // here-document, so the substitution ends there, and the lines of the subshell's text
        // after it run outside it.
        let block = "((x=$(cat <<'E'\n(\nrm a\nE\n); rm b) )\nx=$(cat <<'E'\nrm c\nE); rm d\n";
        assert_eq!(bodies(block), ["x=$(cat <<'E'\nrm c\n"]);
        assert_eq!(removals(block), [false, false, false]);
        // Bash parses a backtick substitution from its own text, later, and a body there is read
        // as anywhere else. It finds where a `$((` command substitution ends without reading
        // here-documents, so the lines a body would hold there are read as commands.
        let block = "x=$(((cat <<'E'\nline\nE\n) ) )\nrm i\nx=`((cat <<'E'\nlone\nE\n) )`\nrm j\n";
        assert_eq!(bodies(block), ["lone\n"]);
        assert_eq!(removals(block), [false, false]);
    }

    #[test]
    fn a_dollar_double_parenthesis_command_substitution_ends_where_arithmetic_would() {
        // Bash finds the end of the word a `$((` it reads as a command substitution stands in as
        // it finds an arithmetic expansion's, where no `#` begins a comment, so the apostrophe in
        // the first line's comment quotes up to the fourth line, and the word ends at the `)`
        // after it: `rm c` runs in the script itself.
        let block = "x=$((true) # it's )\nrm a\n)\nx=$((rm b) # it's )\nrm c\n";
        assert_eq!(
            captures(block),
            read(&[("true", true), ("rm", true), ("rm", true), ("rm", false)])
        );
        // When it expands the word, the substitution ends where its commands do, at the third
        // line's `)`, and the rest of the word up to the `)` that ends it is plain text but for
        // the substitutions in it: `rm d` is no command, and `rm e` writes where the assignment
        // does.
        let block = "x=$((rm a) # it's )\nrm b\n)\nrm d\necho ${| rm e; }\n'\n)\nrm f\n";
        assert_eq!(
            captures(block),
            read(&[("rm", true), ("rm", true), ("rm", false), ("rm", false)])
        );
        assert_eq!(commands(block)[2], "rm e");
        // The double quotes the word began in go on after that text, whatever quotes it holds,
        // so the last `"` of each assignment ends its word, and `rm d` runs in the script.
        let block = "y=\"$((true) # '\nrm a | cat\n)\"\ny=\"$((rm b) # '\n`rm c`\n)\"\nrm d\n";
        assert_eq!(removals(block).last(), Some(&false));
        assert_eq!(commands(block).last().map(String::as_str), Some("rm d"));
        // One whose commands end at that `)` leaves no such text.
        let block = "x=$((rm a) | rm b) > out\nrm c\n";
        assert_eq!(
            captures(block),
            read(&[("rm", true), ("rm", true), ("rm", false)])
        );
    }

    #[test]
    fn a_double_parenthesis_a_flat_reading_passed_is_read_afresh() {
        // The flat reading of the first `((` reads the apostrophes in the comments as quotes and
        // passes the `$(((` on the second line without opening it. Bash reads that one afresh
        // in the subshell, as a command substitution whose `${| ...; }` it takes the output of.
        let block = "(( (true) # it's\nx=$(((rm a) ); ${| rm b; })\n# it's\n) ; rm c )\n";
        assert_eq!(removals(block), [true, true, false]);
    }

    #[test]
    fn a_double_parenthesis_past_the_budget_for_reading_again_is_arithmetic() {
        // With no budget left, or too little to finish, the `$(((` the first flat reading passed
        // is read as arithmetic, which takes no output, rather than afresh.
        let block = "(( (true) # it's\nx=$(((rm a) ); ${| rm b; })\n# it's\n) ; rm c )\n";
        for budget in [0, 1] {
            let mut splitter = Splitter::new(block.as_bytes(), 0, block.len());
            splitter.reread = budget;
            let (segments, stopped, _) = splitter.run(0);
            assert_eq!(stopped, None);
            let removed: Vec<(&str, bool)> = segments
                .iter()
                .filter(|segment| segment.tokens.first().is_some_and(|t| t.text == "rm"))
                .filter_map(|segment| {
                    Some((segment.tokens.get(1)?.text.as_str(), segment.captured))
                })
                .collect();
            assert_eq!(
                removed,
                [("a", false), ("b", false), ("c", false)],
                "{budget}"
            );
        }
    }

    #[test]
    fn a_flat_reading_inside_a_backtick_substitution_ends_with_it() {
        // Bash reads a backtick substitution to its backtick before anything inside it, so the
        // flat reading of a `$((` left open there ends at that backtick.
        let block = "x=`echo $((1`\nrm a\n";
        let mut splitter = Splitter::new(block.as_bytes(), 0, block.len());
        splitter.read_text(0);
        assert_eq!(splitter.flat_until, block.find("`\n").unwrap_or_default());
    }

    #[test]
    fn substitutions_inside_arithmetic_write_where_bash_runs_them() {
        // An arithmetic expansion takes no output: the commands of `${| ...; }` inside it write
        // where the command around it does, before that command's redirections, while those of
        // a command substitution are captured. An arithmetic command, like a compound command,
        // makes its redirections before it expands its expression.
        let block = "x=$(( ${| rm a; REPLY=1; } ))\necho $(( 1 + ${| rm b; } )) > out\n\
                     echo \"$(( ${| rm c; } ))\" > out\nx=$[ ${| rm d; } ]\n(( ${| rm e; } ))\n\
                     (( ${| rm f; } )) > out\nx=$(( $(rm g) + `rm h` + ${ rm i; } ))\n\
                     for (( i = ${| rm j; }; i < 1; i++ )); do :; done > out\n\
                     (( `rm k >&2` )) 2>&1\n(( $(rm l >&2) )) 2>/dev/null\n";
        assert_eq!(
            removals(block),
            [
                false, false, false, false, false, true, true, true, true, true, false, true
            ]
        );
    }

    #[test]
    fn a_parenthesis_in_a_dollar_bracket_or_a_subscript_is_part_of_its_word() {
        // Bash reads `$[...]` and a subscript to their `]` whole, so a parenthesis there opens
        // nothing and the `<<` inside it is a shift.
        let block = "x=$[ (1 << 2) ]\na[(1 << 2)]=3\nx=$[ (${| rm a; }) ]\nrm z\n";
        assert_eq!(bodies(block), Vec::<String>::new());
        assert_eq!(removals(block), [false, false]);
    }

    #[test]
    fn arithmetic_counts_the_parentheses_in_its_brackets_and_expansions() {
        // Bash reads arithmetic flat, counting every parenthesis in a subscript, a `$[...]` or a
        // `${...}` there, so each `$((` below ends at its `))`, and the commands after it run in
        // the script itself.
        let block = "echo \"$(( a[1 ))\"\nrm a\necho $(( $[1 ))\nrm b\n\
                     n=$(( ${x//(/} ) + (1 <<2) ))\nrm c\n";
        assert_eq!(bodies(block), Vec::<String>::new());
        assert_eq!(removals(block), [false, false, false]);
        // So the `$((` is arithmetic, which takes no output, though the `)` after the expansion
        // would close the second parenthesis were its `(` part of the word.
        let block = "x=$(( ${y:-(} ) + ${| rm d; } ))\n";
        assert_eq!(removals(block), [false]);
        // A brace there is part of the expression and opens no group, so the first `$((` ends at
        // its `))` inside the group, whose redirection captures `rm e`, and the second ends at
        // its first `)`, with `rm f` outside it.
        let block = "{ x=$(( { )); rm e; } > out\necho $((x {) ); rm f\n}) )\n\
                     { echo $(( ${x:-\n} )); rm g; } > out\nrm h\n";
        assert_eq!(removals(block), [true, false, true, false]);
    }

    #[test]
    fn a_here_document_left_open_where_bash_parses_later_takes_no_body() {
        // Bash parses a `$((` command substitution, a backtick substitution and a `<((` or `>((`
        // process substitution from their own text, so a here-document left open in one when it
        // closes takes no body from the lines after it.
        let block = "x=$((cat <<E) | tr a b)\nrm a\nE\nrm b\nx=`cat <<E`\nrm c\nE\n\
                     cat <((cat <<E) )\nrm d\nE\necho >((cat <<E) )\nrm e\nE\n";
        assert_eq!(bodies(block), Vec::<String>::new());
        assert_eq!(removals(block), [false; 5]);
        // Bash finds where a `$((` command substitution, a `<((` or a `>((` ends without reading
        // here-documents, and takes a body only from its text, so the lines a body would hold
        // there are read as commands, without waiting for the line after a subshell inside it:
        // the second line's `)` ends the `<((`, and `rm f` is plain text of `cat`'s argument.
        let block = "cat <(((cat <<E\nnotes\nE\n) )\n)\nrm e\ncat <((true) # it's\ncat <<E\n)\nE\n\
                     rm f\n' )\nrm g\n";
        assert_eq!(bodies(block), Vec::<String>::new());
        assert_eq!(removals(block), [false, false]);
        // Bash finds the end of a `<((` by a flat reading, where `#` begins no comment.
        let block = "cat <((true) # )\nrm h\n)\n";
        assert_eq!(removals(block), [false]);
        // In arithmetic Bash runs no process substitution, and its flat reading counts the
        // parentheses of a `<(` there as any other, where a `#` begins no comment either: the
        // `$((` is a command substitution that ends at the line's last `)`.
        let block = "x=$(( 1 <( # ) ) )\nrm j\n";
        assert_eq!(removals(block), [false]);
    }

    #[test]
    fn a_double_parenthesis_process_substitution_ends_where_its_commands_do() {
        // The flat reading reads the apostrophe in the comment as a quote, so the word ends at
        // the third line's `)`. Bash expands the process substitution to where its commands
        // end, at the second line's `)`, and the rest of the word as part of `cat`'s argument:
        // the `>( )` there writes where `cat` does, a quote there is plain text, and `rm c`
        // runs in the script itself.
        let block = "cat <((true) # '\n) >(rm a) $(rm b) '\n)\nrm c\n";
        assert_eq!(
            captures(block),
            read(&[
                ("cat", false),
                ("true", true),
                ("rm", false),
                ("rm", true),
                ("rm", false)
            ])
        );
    }

    #[test]
    fn a_here_document_in_a_substitution_ends_at_a_line_with_its_closing_character() {
        // Inside a substitution Bash parses with its line, a body line that begins with the
        // delimiter and holds the closing `)` or `}` after it ends the body, and the rest of the
        // line is read as commands. Elsewhere such a line is the body's.
        let block = "x=$(cat <<E\nhi\nE) rm a\nx=$(cat <<'E'\nit's\nE)\nx=$(cat <<-E\nho\n\tE )\n\
                     x=${ cat <<E\nhu\nE; }\nrm b\ncat <<E\nha\nE)\nE\nx=`cat <<E\nhe\nE)\nE\n`\nrm c\n";
        assert_eq!(
            bodies(block),
            ["hi\n", "it's\n", "ho\n", "hu\n", "ha\nE)\n", "he\nE)\n"]
        );
        assert_eq!(removals(block), [false, false, false]);
        // Bash joins a line continuation in a body whose delimiter is unquoted before it looks
        // for the delimiter and the closing character.
        let block = "x=$(cat <<E\nhi\nE ); x=1\\\n2\nrm d\nx=$(cat <<EOF\nho\nE\\\nOF) rm e\n";
        assert_eq!(bodies(block), ["hi\n", "ho\n"]);
        assert_eq!(removals(block), [false, false]);
        assert_eq!(commands(block), ["cat <<E", "rm d", "rm e", "cat <<EOF"]);
    }

    /// Each invocation's program, read through `wrappers`.
    fn unwrapped(block: &str, wrappers: &[&str]) -> Vec<String> {
        let wrappers: Vec<String> = wrappers.iter().map(|w| (*w).to_owned()).collect();
        scan(block)
            .into_iter()
            .filter_map(|invocation| invocation.unwrapped(&wrappers))
            .map(|invocation| {
                let mut words = vec![invocation.word.text];
                words.extend(invocation.tokens.into_iter().flatten().map(|t| t.text));
                words.join(" ")
            })
            .collect()
    }

    #[test]
    fn a_wrapper_runs_the_command_after_its_options_assignments_and_redirections() {
        // After an assignment or a redirection `time` is no reserved word but a program, which
        // runs the command after it, as `exec` does.
        let block = "X=1 time claude -p a\n>log time -p claude b\nexec claude c\n\
                     env -i A=1 2> err claude d\nnice\n";
        assert_eq!(
            unwrapped(block, &["exec", "time", "env", "nice"]),
            ["claude -p a", "claude b", "claude c", "claude d"]
        );
        // A program no list names is the command, and a wrapper alone runs none.
        assert_eq!(unwrapped(block, &[]).len(), 5);
    }

    #[test]
    fn the_redirections_between_a_wrapper_and_its_command_are_the_command_s() {
        let found: Vec<Invocation> = scan(">out exec 0< prompt.txt -l 2>&1 claude\n")
            .into_iter()
            .filter_map(|invocation| invocation.unwrapped(&["exec".to_owned()]))
            .collect();
        let redirections: Vec<&str> = found[0]
            .redirections
            .iter()
            .map(|token| token.text.as_str())
            .collect();
        assert_eq!(redirections, [">out", "0<", "prompt.txt", "2>&1"]);
        assert_eq!(found[0].program, "claude");
        assert!(found[0].stdout_captured);
    }

    #[test]
    fn command_describing_a_command_runs_none() {
        let wrappers = ["command".to_owned()];
        let word = |words: &[&str]| {
            let words: Vec<Option<&str>> = words.iter().map(|w| Some(*w)).collect();
            command_word(&words, &wrappers)
        };
        assert_eq!(word(&["command", "-v", "claude"]), None);
        assert_eq!(word(&["command", "-pV", "claude"]), None);
        assert_eq!(word(&["command", "'-v'", "claude"]), None);
        assert_eq!(word(&["command", "-p", "claude"]), Some(2));
        assert_eq!(word(&["command", "--", "claude"]), Some(2));
        // A parameter reference where the command word stands runs nothing the text names.
        assert_eq!(command_word(&[Some("command"), None], &wrappers), None);
    }

    #[test]
    fn a_brace_command_substitution_is_read_as_a_dollar_parenthesis_is() {
        // As a `$( )` is, the substitution is part of the word it stands in, and its commands
        // are segments of their own.
        let block = "echo ${ rm a; } ${\trm b\n}\nprintf %s ${| rm c; }\nrm d\n";
        assert_eq!(
            commands(block),
            [
                "echo ${ rm a; } ${\trm b\n}",
                "rm a",
                "rm b",
                "printf %s ${| rm c; }",
                "rm c",
                "rm d"
            ]
        );
        let captured: Vec<bool> = scan(block).iter().map(|i| i.stdout_captured).collect();
        // `${| ...; }` substitutes `REPLY`, so its commands' output is the script's own.
        assert_eq!(captured, [false, true, true, false, false, false]);
    }

    #[test]
    fn a_brace_substitution_ends_at_a_brace_where_a_command_word_could_stand() {
        // A group inside it ends first, a `}` after a word is that word's argument, and one
        // after the word that ends a compound command ends the substitution.
        let block = "x=${ { rm a; }; echo }; }\nrm b\ny=${ if true; then rm c; fi }\nrm d\n\
                     z=${ rm e;}\nx=${ for i in 1; do rm f; done }\nrm g\n\
                     x=${ case a in a) rm h;; esac }\nrm i\n\
                     x=$( { case a in a) echo;; esac; } ; rm j )\nrm k\n";
        let found = scan(block);
        let read: Vec<(&str, bool)> = found
            .iter()
            .map(|i| (i.program.as_str(), i.stdout_captured))
            .collect();
        assert_eq!(
            read,
            [
                ("rm", true),
                ("echo", true),
                ("rm", false),
                ("true", true),
                ("rm", true),
                ("fi", true),
                ("rm", false),
                ("rm", true),
                ("for", true),
                ("rm", true),
                ("done", true),
                ("rm", false),
                ("case", true),
                ("rm", true),
                ("esac", true),
                ("rm", false),
                ("case", true),
                ("echo", true),
                ("esac", true),
                ("rm", true),
                ("rm", false)
            ]
        );
    }

    #[test]
    fn a_brace_after_the_end_of_a_substitution_is_an_argument() {
        // The `)` that ends `$( )` or `$(( ))`, the `}` that ends a `${ }` inside a parameter
        // expansion and a brace that is an argument leave the rest of the command going on, so
        // the `}` after them is its argument and ends nothing.
        let block = "x=${ echo $(date) }; rm a; }\nrm b\ny=${ echo $((1+2)) }; rm c; }\nrm d\n\
                     z=${ echo ${x:-${ rm e; }}; rm f; }\nrm g\nw=${ echo { }; rm h; }\nrm i\n";
        let found = scan(block);
        let read: Vec<(&str, bool)> = found
            .iter()
            .map(|i| (i.program.as_str(), i.stdout_captured))
            .collect();
        assert_eq!(
            read,
            [
                ("echo", true),
                ("date", true),
                ("rm", true),
                ("rm", false),
                ("echo", true),
                ("1+2", true),
                ("rm", true),
                ("rm", false),
                ("echo", true),
                ("rm", true),
                ("rm", true),
                ("rm", false),
                ("echo", true),
                ("rm", true),
                ("rm", false)
            ]
        );
    }

    #[test]
    fn an_escaped_or_doubled_dollar_opens_no_brace_substitution() {
        // Bash opens `${ ` only after a `$` that begins an expansion, so after `\$` or `$$` the
        // brace is a word and the commands after it run uncaptured.
        let block = "echo \\${ x }\nrm a\necho $${ x } >/dev/null\nrm b\n\
                     echo $$ ${ rm c; } \\\\${ rm d; }\nrm e\n";
        let removals: Vec<bool> = scan(block)
            .iter()
            .filter(|i| i.program == "rm")
            .map(|i| i.stdout_captured)
            .collect();
        assert_eq!(removals, [false, false, true, true, false]);
    }

    #[test]
    fn a_brace_after_a_conditional_or_arithmetic_command_ends_a_substitution() {
        // Bash reads a reserved word after the `]]` that ends a conditional and after a
        // subshell's `)`, as after `fi`, but not after a word that only looks like one.
        let block = "x=${ [[ -f a ]] }\nrm b\ny=${ (rm c) }\nrm d\nz=${ echo ]] }; }\nrm e\n";
        let found = scan(block);
        let read: Vec<(&str, bool)> = found
            .iter()
            .map(|i| (i.program.as_str(), i.stdout_captured))
            .collect();
        assert_eq!(
            read,
            [
                ("[[", true),
                ("rm", false),
                ("rm", true),
                ("rm", false),
                ("echo", true),
                ("rm", false)
            ]
        );
    }

    #[test]
    fn a_brace_that_is_an_argument_opens_no_group() {
        // Bash reads `{` as an argument after a command word, so its `}` closes nothing and the
        // `)` or `}` after it ends the substitution, and both braces are words of the command;
        // `function NAME {` opens a group.
        let block = "x=$(echo { a })\nrm b\ny=${ echo { a }; rm c; }\nrm d\n\
                     z=${ function f { rm e; }; f; }\nrm g\n";
        let found = scan(block);
        let read: Vec<(&str, bool)> = found
            .iter()
            .map(|i| (i.program.as_str(), i.stdout_captured))
            .collect();
        assert_eq!(
            read,
            [
                ("echo", true),
                ("rm", false),
                ("echo", true),
                ("rm", true),
                ("rm", false),
                ("function", true),
                ("rm", true),
                ("f", true),
                ("rm", false)
            ]
        );
    }

    #[test]
    fn a_brace_ends_a_group_only_where_it_stands_as_a_word() {
        // Bash reads `}` joined to the word after it, a line continuation between them or not,
        // as part of that word, so the group goes on; at a metacharacter, the end of the text or
        // the backtick that ends a backtick substitution, it ends the group.
        let block = "{ echo a; }rm b; }\nrm c\n{ echo d; }}\n}\nrm e\n\
                     { echo h; }\\\nrm i; }\n{ echo l; }#m\n}; rm n\n\
                     y=`{ echo j; }`; rm k\n{ echo o;}&&rm p\n{ echo q; }||rm r\n";
        assert_eq!(
            captures(block),
            read(&[
                ("echo", false),
                ("}rm", false),
                ("rm", false),
                ("echo", false),
                ("}}", false),
                ("rm", false),
                ("echo", false),
                ("}rm", false),
                ("echo", false),
                ("}#m", false),
                ("rm", false),
                ("echo", true),
                ("rm", false),
                ("echo", false),
                ("rm", false),
                ("echo", false),
                ("rm", false)
            ])
        );
    }

    #[test]
    fn a_brace_substitution_ends_at_its_brace_whatever_follows() {
        // Inside `${ command; }` or `${| command; }`, and inside a group or a substitution in
        // one, Bash ends a word at a `}` where a command word could stand, so the substitution
        // ends there and the word around it goes on. A backtick substitution and a here-document
        // body inside it are read afresh, where a `}` joined to a word is part of it.
        let block = "x=${ echo a; }rm; rm b\nw=\"${ echo c;}\"; rm d\n\
                     v=${ echo `{ echo e; }rm f; }`; }; rm g\n\
                     u=${ cat <<EOF\n$( { echo h; }rm i; } )\nEOF\n}\nrm j\n\
                     t=${| REPLY=k; }rm; rm l\n";
        assert_eq!(
            captures(block),
            read(&[
                ("echo", true),
                ("rm", false),
                ("echo", true),
                ("rm", false),
                ("echo", true),
                ("echo", true),
                ("}rm", true),
                ("rm", false),
                ("cat", true),
                ("echo", true),
                ("}rm", true),
                ("rm", false),
                ("rm", false)
            ])
        );
    }

    #[test]
    fn a_group_s_redirection_and_pipe_send_the_output_of_the_commands_inside_it() {
        // Bash applies a redirection written after a group's or a subshell's end, and a pipe
        // after it, to every command inside it, through the groups between them, the commands
        // of a `>( )` there included. One of another descriptor, of standard input, or of a
        // command after the group, and a pipe into the group, send nothing of the group's.
        let block = "{ rm a; } > out\n( rm b ) | cat\n{ rm c; ( rm d; ); } >> out\n\
                     { rm e; } 2> err\n{ rm f; }; rm g > out\ncat h | { rm i; }\n\
                     { rm j; } < in\nf() { rm k; } > out\n{ tee >(rm l); } > out\n\
                     ( rm m ) >&2\n{ { rm n; } 2>&1; } | cat\n{ rm p; } |& cat\n\
                     { rm q; } > $(rm r)\n{ rm s; }>out\n(rm t)>out\n";
        assert_eq!(
            captures(block),
            read(&[
                ("rm", true),
                ("rm", true),
                ("cat", false),
                ("rm", true),
                ("rm", true),
                ("rm", false),
                ("rm", false),
                ("rm", true),
                ("cat", true),
                ("rm", false),
                ("rm", false),
                ("f", false),
                ("rm", true),
                ("tee", true),
                ("rm", true),
                ("rm", true),
                ("rm", true),
                ("cat", false),
                ("rm", true),
                ("cat", false),
                ("rm", true),
                ("rm", true),
                ("rm", true),
                ("rm", true)
            ])
        );
    }

    #[test]
    fn a_command_after_a_group_s_end_takes_none_of_its_redirections() {
        // Bash reads `then`, `do`, `else` or `elif` right after a group's or a subshell's end,
        // with no separator, and what comes after it is another command, whose redirection or
        // pipe sends nothing of the group's. A `fi`, `done` or `esac` there ends a compound
        // command around the group, whose redirection does send the group's output.
        let block = "if { rm a; } then echo > out; fi\nwhile { rm b; } do echo > out; done\n\
                     until ( rm c ) do sleep 1 | cat; done\n\
                     if true; then { rm d; } else echo > out; fi\n\
                     if false; then :; elif { rm e; } then echo > out; fi\n\
                     if ! { rm f; } then echo > out; fi\n\
                     if true; then { rm g; } fi > out\n\
                     if true; then if true; then ( rm h ) fi fi | cat\n";
        let captured: Vec<(String, bool)> = captures(block)
            .into_iter()
            .filter(|(program, _)| program == "rm")
            .collect();
        assert_eq!(
            captured,
            read(&[
                ("rm", false),
                ("rm", false),
                ("rm", false),
                ("rm", false),
                ("rm", false),
                ("rm", false),
                ("rm", true),
                ("rm", true)
            ])
        );
    }

    /// Whether each `rm` in `block` has its output captured.
    fn removals(block: &str) -> Vec<bool> {
        captures(block)
            .into_iter()
            .filter(|(program, _)| program == "rm")
            .map(|(_, captured)| captured)
            .collect()
    }

    #[test]
    fn a_compound_command_s_redirection_and_pipe_send_the_output_of_the_commands_inside_it() {
        // Bash applies a redirection of standard output after the `done`, `fi` or `esac` that
        // ends a loop, an `if` or a `case`, and a pipe after it, to every command inside it, its
        // conditions included, through the compound commands and groups between them: after
        // `]]` or another such word, after a here-document's `<<`, written against the word as
        // in `done>out`, and for a `for` whose body is a group or which follows `function NAME`.
        let block = "while read -r f; do rm a; done < list > out\n\
                     for x in b; do rm b; done | tee log\n\
                     if rm c; then rm d; fi > out\n\
                     if false; then :; elif rm e; then :; else rm f; fi > out\n\
                     case $a in b) rm g;; esac 2>&1 | cat\n\
                     until rm h; do :; done >> out\n\
                     select x in a; do rm i; break; done > out\n\
                     while true; do for x in a; do rm j; done 2> err; break; done > out\n\
                     for x in a; do rm k; done>out\n\
                     case x in x) case y in y) rm l;; esac esac > out\n\
                     for x in a; do for y in b; do rm m; done done | cat\n\
                     if rm n; then [[ a ]] fi > out\n\
                     for x in a; { rm o; } > out\n\
                     for ((i=0; i<1; i++)) do rm p; done | cat\n\
                     function f until false; do rm q; done > out\n\
                     { until rm r; do :; done; } > out\n\
                     for x in a; do rm s; done <<E > out\nE\n";
        assert_eq!(removals(block), vec![true; 19]);
    }

    #[test]
    fn a_compound_command_s_end_credits_only_what_bash_sends_through_it() {
        // A redirection of a command after the end, one of another descriptor or of standard
        // input, a pipe into the loop, one after a `then` read right after the end, an inner
        // loop's redirection, a `>` inside a conditional and a `done` that is no reserved word
        // send nothing of the commands inside. A `;`, a newline or a `>` inside a `${...}`
        // parameter expansion ends no command and redirects nothing.
        let block = "for x in a; do rm a; done; echo > out\n\
                     for x in a; do rm b; done 2> err\n\
                     if until rm c; do :; done then echo > out; fi\n\
                     for x in a; do for y in b; do rm d; done > out; rm e; done\n\
                     if rm f; then [[ a > b ]] fi\n\
                     cat h | while read -r l; do rm g; done\n\
                     for x in a; do rm h; done < in\n\
                     while true; do rm i; echo done > out; break; done\n\
                     case done in done) rm j;; esac\n\
                     if true; then rm k; echo ${v:-a; fi > out}; fi\n\
                     { rm l; echo ${v:-a; } > out}; }\n\
                     rm m ${x:- >y}\n\
                     rm n ${x:-a | cat}\n";
        assert_eq!(
            removals(block),
            [vec![false; 3], vec![true, false], vec![false; 9]].concat()
        );
    }

    #[test]
    fn a_compound_command_ends_where_bash_ends_it() {
        // Bash runs each command as it reads it, so one before a line it can't parse runs. A
        // `fi` against a `>`, a `for` whose body is a group, a loop that is a function's body,
        // after `!` or `time` too, and a `for NAME do` end where Bash ends them, and an `if`
        // before a carriage return is a command's name, so a later `fi` or `done` ends nothing
        // the command before it stands in.
        for block in [
            "if true; then :; fi>log\nrm a\nfi > out\n",
            "for x in a; { :; }\nrm b\ndone > out\n",
            "for x in a; do\nrm c\nfunction f while false; do :; done > out\ndone\n",
            "for x in a; do\nrm d\n! function f while false; do :; done > out\ndone\n",
            "for x in a; do\nrm e\ntime function f while false; do :; done > out\ndone\n",
            "for x in a; do\nrm f\n! for y do :; done > out\ndone\n",
            "if\r\nrm g\nfi > out\n",
        ] {
            assert_eq!(removals(block), [false], "{block:?}");
        }
    }

    #[test]
    fn a_blank_inside_a_parameter_expansion_is_part_of_its_word() {
        // Bash reads an unquoted `${...}` to its brace as one word, blanks included, so a `#`
        // after a blank there begins no comment, in a list or after a here-document's `<<` too,
        // and the next line's command is one of its own.
        for block in [
            "echo ${x:- #}\nrm a\n",
            "echo ${x:-\t#}\nrm a\n",
            "echo ${x:-\r#}\nrm a\n",
            "echo ${x:-a\n #}\nrm a\n",
            "a=(${x:- #})\nrm a\n",
            "cat <<E ${x:- #}\nbody\nE\nrm a\n",
            "for x in a; do echo ${x:- #}; rm a; done\n",
            "[[ ${x:- #} ]]; rm a\n",
            "[[ ${x:-a\n#} ]]; rm a\n",
        ] {
            assert_eq!(removals(block), [false], "{block:?}");
        }
        let words = |block: &str| {
            scan(block)
                .into_iter()
                .map(|i| i.normalized())
                .collect::<Vec<_>>()
        };
        assert_eq!(
            words("rm ${x:- a\tb} c; unlink d\n"),
            [
                vec![Some("${x:- a\tb}".to_owned()), Some("c".to_owned())],
                vec![Some("d".to_owned())]
            ]
        );
    }

    #[test]
    fn a_word_beside_a_carriage_return_is_no_reserved_word() {
        // Bash reads a carriage return as part of a word, so a `fi`, `done`, `esac` or `}` after
        // one, joined to it or after blanks, is a command or its argument and ends nothing: the
        // command goes on to the next line's word, and the redirection after that one is the
        // only one around it.
        for block in [
            "if true; then\nrm a\n\rfi > out\nfi\n",
            "if true; then\nrm a\n\r fi > out\nfi\n",
            "if true; then\nrm a\n\r\\\nfi > out\nfi\n",
            "for x in a; do\nrm a\n\rdone > out\ndone\n",
            "case a in a)\nrm a\n\resac > out\n;; esac\n",
            "{ rm a\n\r} > out\n}\n",
            "{ rm a\n\r } > out\n}\n",
        ] {
            assert_eq!(removals(block), [false], "{block:?}");
        }
    }

    #[test]
    fn a_function_s_body_takes_no_redirection_of_a_group_around_its_definition() {
        // Bash applies a redirection after a group or a compound command only while it runs,
        // and a function defined inside one runs when it is called, so none of a function's
        // body takes it, whatever the body is and however the definition is written.
        for block in [
            "if true; then f() { rm a; }; fi > out\nf\n",
            "for x in a; do f() { rm a; }; done > out\nf\n",
            "case a in a) f() { rm a; };; esac > out\nf\n",
            "{ f() { rm a; }; } > out\nf\n",
            "{ function f { rm a; }; } > out\nf\n",
            "{ function f() { rm a; }; } > out\nf\n",
            "{ f ( ) ( rm a ); } > out\nf\n",
            "{ f (\\\n) { rm a; }; } > out\nf\n",
            "{ f() if true; then rm a; fi; } > out\nf\n",
            "{ function f while true; do rm a; break; done; } > out\nf\n",
            "{ function f for x in a; { rm a; }; } > out\nf\n",
            "{ f()\n{ rm a; }; } > out\nf\n",
        ] {
            assert_eq!(removals(block), [false], "{block:?}");
        }
    }

    #[test]
    fn a_function_s_body_takes_the_redirection_after_its_own_end() {
        // A redirection after the body is part of the definition, applied at every call, and
        // groups inside the body take the body's. A subshell with commands is no definition,
        // and a definition's body leaves the groups after it as they were.
        let block = "f() { rm a; } > a\nf\n\
                     { g() { { rm b; }; } > b; }\ng\n\
                     { ( rm c ); } > c\n\
                     h() { :; }; { rm d; } > d\n\
                     function i { :; }\n( rm e ) > e\n";
        assert_eq!(removals(block), vec![true; 5]);
    }

    #[test]
    fn a_redirection_to_standard_output_itself_captures_nothing() {
        // `>&1`, `1>&1`, `>& 1`, `> /dev/stdout` and `> /dev/fd/1`, quoted or not and appended
        // or not, leave standard output where it was, after a command, a group or a compound
        // command alike. Another redirection of standard output or a pipe still sends it.
        let block = "rm a >&1\n\
                     rm b 1>&1\n\
                     rm c >& 1\n\
                     rm d > /dev/stdout\n\
                     rm e >>/dev/fd/1\n\
                     rm f > '/dev/stdout'\n\
                     rm g 2>&1 >&1\n\
                     { rm h; } >&1\n\
                     for x in a; do rm i; done > /dev/stdout\n\
                     if true; then rm j; fi 1>&1\n\
                     rm k >&1 > k\n\
                     rm l > /dev/stdout | cat\n\
                     rm m >&2\n\
                     rm n > stdout\n\
                     { rm o; } > /dev/stdout > o\n";
        assert_eq!(removals(block), [vec![false; 10], vec![true; 5]].concat());
    }

    #[test]
    fn a_redirection_of_both_descriptors_sends_standard_output() {
        // `&>`, `&>>`, `>&word` and `1>&word` send standard output and standard error to a file,
        // after a command, a group or a compound command alike, and the `&` of `&>` ends the
        // word before it. `&` followed by a blank runs the command in the background, and
        // `&> /dev/stdout` leaves standard output where it was.
        let block = "rm a &> out\nrm b &>> out\nrm c >& out\nrm d 1>&out\nrm e2&>out\n\
                     { rm f; } &> out\nfor x in a; do rm g; done &>out\n(rm h) &>> out\n\
                     if true; then rm i; fi >& out\n\
                     rm j &> /dev/stdout\nrm k & > out\n{ rm l; } & > out\n";
        assert_eq!(removals(block), [vec![true; 9], vec![false; 3]].concat());
        assert_eq!(commands("rm e2&>out\n"), ["rm e2 &>out"]);
    }

    #[test]
    fn a_redirection_joined_to_a_word_ends_it() {
        // An unquoted `>` or `<` ends the word before it, a quoted string's or a substitution's
        // included, with only digits that make up the whole word read as its descriptor and a
        // `{NAME}` as a variable that receives a new one, and the `|` of `>|` pipes nothing. An
        // escaped or quoted one, one inside a `${...}` expansion or a `[[ ... ]]` conditional,
        // and the `>` of a `>( )`, end nothing.
        let block = "rm a>out\nrm b>>out\nrm \"c\">out\nrm 'd'>out\nrm e2>out\nrm $(f)>out\n\
                     rm `g`>out\nrm h<in>out\nrm i 2>err>out\ndone>out; rm j>&1>out\n\
                     rm k2>&1\nrm 2>out\nrm l\\>out\nrm \"m>out\"\nrm ${n:->out}\nrm {fd}>out\n\
                     tee o>(rm p)\n[[ q>r ]] && rm s\nrm t>&1\nrm u2>|out\nrm v 2>| err\n";
        assert_eq!(
            captures(block),
            read(&[
                ("rm", true),
                ("rm", true),
                ("rm", true),
                ("rm", true),
                ("rm", true),
                ("rm", true),
                ("f", true),
                ("rm", true),
                ("g", true),
                ("rm", true),
                ("rm", true),
                ("done", true),
                ("rm", true),
                ("rm", false),
                ("rm", false),
                ("rm", false),
                ("rm", false),
                ("rm", false),
                ("rm", false),
                ("tee", false),
                ("rm", false),
                ("[[", false),
                ("rm", false),
                ("rm", false),
                ("rm", true),
                ("rm", false)
            ])
        );
        assert_eq!(
            commands("rm a>out\nrm \"c\">>out\nrm e2>out\nrm h<in>out\nrm k2>&1\nrm {fd}>out\n"),
            [
                "rm a >out",
                "rm \"c\" >>out",
                "rm e2 >out",
                "rm h <in >out",
                "rm k2 >&1",
                "rm {fd}>out"
            ]
        );
    }

    #[test]
    fn descriptors_follow_the_redirections_around_a_command_in_order() {
        // Bash applies a group's pipe and then its redirections, in order, before those of each
        // group inside it and then the command's own, and `|&` sends standard error into the pipe
        // after them. Standard output written to `>&2` reaches the script's own when descriptor 2
        // points there, as after an outer `2>&1 >/dev/null`, and a command substitution takes
        // descriptor 1 alone. A `{NAME}>` between a group's end and its redirection is one of
        // them. A function's body takes only its own end's redirections, and since the scan
        // doesn't know where it is called, any descriptor may be the script's standard output
        // there.
        let block = "{ rm a >&2; } 2>&1 >/dev/null\n{ { rm b >&2; }; } 2>&1 >/dev/null\n\
                     if true; then rm c >&2; fi 2>&1 >out\n\
                     for x in a; do rm d 1>&2; done 2>&1 > out\n\
                     { rm e >&2 | cat; } 2>&1\n{ x=$(rm f >&2); } 2>&1\nrm g 2>&1 >&2\n\
                     { rm h > /dev/stderr; } 2>&1 >/dev/null\n{ rm i >&2; } 2>&1 >&-\n\
                     f() { rm j >&2; } 2>&1 >/dev/null\n{ rm k >&2 |& cat; } 2>&1\n\
                     { f() { rm l >&2; }; } >/dev/null 2>&1\n\
                     { rm m >&2; } >/dev/null 2>&1\n{ rm n >&2; } 2>&1 | cat\n\
                     { rm o >&2; } |& cat\n{ rm p 2>&1 >&2; } > out\nx=$(rm q >&2)\n\
                     { rm r >&2; } 2>&-\n{ rm s >&2; } &>/dev/null\n{ rm t; } {fd}>fd >out\n\
                     f() { rm u >&2; } 2>/dev/null\nx=$(f() { rm v >&2; })\n";
        assert_eq!(removals(block), [vec![false; 12], vec![true; 10]].concat());
    }

    #[test]
    fn a_named_descriptor_may_take_a_subscript() {
        // `{NAME[subscript]}` right before an operator names an array element that receives a new
        // descriptor, as `{NAME}` does, so standard output stays where it was. An empty
        // subscript, anything between the `]` and the `}`, or a blank before the operator makes
        // it a word, and the redirection after it is standard output's.
        let block = "rm a {a[1]}>out\nrm b {a[$i]}>out\nrm c {a[1+1]}>&2\nrm d {a[1]}>&2-\n\
                     rm e {a[${i}]}>out\n\
                     rm f {a[]}>out\nrm g {a[1]x}>out\nrm h {a[1]} >out\n";
        assert_eq!(removals(block), [vec![false; 5], vec![true; 3]].concat());
        assert_eq!(commands("rm {a[$i]}>out\n"), ["rm {a[$i]}>out"]);
        for token in ["{a[1]}>out", "{a[$i]}>&2", "{a[${i}]}<in", "{fd}>out"] {
            assert!(is_redirection(token), "{token:?}");
        }
        assert!(is_bare_redirection("{a[1]}>"));
        assert!(!is_redirection("{a[]}x"));
    }

    #[test]
    fn a_move_duplicates_a_descriptor_and_closes_it() {
        // `N>&M-` points descriptor N where M points and then closes M, unless M is N, written
        // joined to a word or not, so `>&1-` leaves standard output where it was and `>&2-`
        // points it where standard error points.
        let block = "rm a x>&1-\nrm b \"x\">&1-\n{ rm c x>&2-; } 2>&1\nrm d >&1-\n\
                     { rm e >&2; } 2>&1-\n{ rm f >&2-; } 2>&1\nrm g 3>&1 >&3-\n\
                     rm h 2>&1- >&2\nrm i 2>&1 >&1-\n\
                     rm j >&2-\nrm k >&3-\n";
        assert_eq!(removals(block), [vec![false; 9], vec![true; 2]].concat());
    }

    #[test]
    fn a_dash_after_a_duplication_is_a_word_of_its_own() {
        // Bash reads a `-` right after `>&` or `<&`, joined to it or after blanks, as a token of
        // its own, so the digits, `{NAME}` or word after it begin another one.
        let block = "rm a 2>&-2>out\nrm b 2>& -2>out\nrm c 3<&-{fd}>out\n{ rm d; } 2>&-3>out\n\
                     rm e >&-1>out\nrm f 2>&-x>out\nrm g 2>&- >out\nrm h >& -1>out\n";
        assert_eq!(removals(block), [vec![false; 4], vec![true; 4]].concat());
        assert_eq!(
            commands("rm a 2>&-2>out\nrm b 2>& -2>out\nrm f 2>&-x>out\n"),
            ["rm a 2>&- 2>out", "rm b 2>& - 2>out", "rm f 2>&- x >out"]
        );
    }

    #[test]
    fn digits_after_a_duplication_written_apart_are_its_target() {
        // Digits after a `>&` or `<&` that stands apart from them are its target, as Bash reads
        // them, even when a `<` or `>` follows them, which begins a redirection of its own.
        let block = "rm a 3>& 1<in\nrm b 0>& 01< in\n{ rm c >&2; } 2>& 1<in\nrm d >& 1<in\n\
                     rm e >& 2>out\nrm f 2>& 1 >out\nrm g {fd}>& 1>out\nrm h 4>& 1>out\n";
        assert_eq!(removals(block), [vec![false; 4], vec![true; 4]].concat());
        assert_eq!(
            commands("rm a 3>& 1<in\nrm h 4>& 1>out\n"),
            ["rm a 3>& 1 <in", "rm h 4>& 1 >out"]
        );
    }

    #[test]
    fn descriptors_up_to_nine_are_followed() {
        // Descriptors 0 to 9 are followed, so a descriptor duplicated from standard output and
        // then duplicated back, by number or by its `/dev` name, reaches it. Any descriptor of a
        // function's body may be the script's standard output where it is called.
        let block = "{ rm a x>&3; } 3>&1\n{ rm b x>&2; } 3>&1 2>&3\n\
                     { rm c &>/dev/fd/2; } 3>&1 2>&3\n{ rm d x>/dev/stderr; } 3>&1 2>&3\n\
                     { rm e x>&0; } 0>&1\nrm f 3>&1 1>&- >&3\nrm g <&1 >&0\n\
                     { rm h >&9; } 9>&1 >/dev/null\n{ rm i >&3; } 3>&1 >/dev/null\n\
                     rm j 3>&1 >/dev/null >&3\nrm k 3>&1 >/dev/fd/3\nrm l 0>&1 >/dev/stdin\n\
                     f() { rm m >&3; }\n\
                     { rm n >&3; } 3>/dev/null\nrm o 3>&1 3>/dev/null >&3\nrm p >&4\n\
                     rm q >/dev/fd/3 3>&1\nrm r 3>&1 >/dev/stdin\nf() { rm s >&3; } 3>/dev/null\n";
        assert_eq!(removals(block), [vec![false; 13], vec![true; 6]].concat());
    }

    #[test]
    fn a_descriptor_from_ten_up_may_be_standard_output() {
        // The scan follows no descriptor from 10 up, where Bash keeps its copies of the
        // descriptors a group's redirections replace, so a duplication of one, by number or by
        // its `/dev/fd` name, may reach the script's standard output. A later redirection of
        // standard output still sends it.
        let block = "{ rm a >&12; } 12>&1\nfor x in a; do rm b >&10; done 1<in\n\
                     rm c 12>&1 >&12\nrm d 12>&1 >/dev/fd/12\n{ rm e >&10; } 1<in\n\
                     rm f 12>&1 >&12 >out\nrm g >&12- >out\n";
        assert_eq!(removals(block), [vec![false; 5], vec![true; 2]].concat());
    }

    #[test]
    fn function_name_opens_its_body_wherever_a_command_word_could_stand() {
        // `function NAME {` opens the function's body after the reserved words Bash reads before
        // a command word and after a separator, so the commands inside it are read, uncaptured
        // unless a redirection follows the body.
        let block = "if true; then function f { rm a; }; f; fi\n\
                     for x in a; do function f { rm b; }; f; done\n\
                     true && function f { rm c; }; f\n\
                     false || function f { rm d; }; f\n\
                     ! function f { rm e; }; f\n\
                     if false; then :; else function f { rm f; }; f; fi\n\
                     time function f { rm g; }; f\n\
                     if true; then function f { rm h; } > out; f; fi\n";
        assert_eq!(removals(block), [vec![false; 7], vec![true]].concat());
    }

    #[test]
    fn a_newline_after_a_conditional_s_brackets_ends_its_command() {
        // The `]]` that ends a conditional ends its command as Bash reads it, so the next line is
        // a command of its own.
        let block = "[[ a == fi ]]\nrm a\nif true; then [[ a ]]\nrm b; fi > out\n";
        assert_eq!(removals(block), [false, true]);
    }

    #[test]
    fn a_parenthesis_in_arithmetic_is_no_group() {
        // `(` in `(( ))` groups an expression, so a `>` or `|` after its `)` compares or ors
        // numbers and sends nothing of a substitution inside it.
        let block = "(( (${| rm a; REPLY=1; }) > 0 ))\n(( (${| rm b; REPLY=1; }) | 0 ))\n";
        let captured: Vec<(String, bool)> = captures(block)
            .into_iter()
            .filter(|(program, _)| program == "rm")
            .collect();
        assert_eq!(captured, read(&[("rm", false), ("rm", false)]));
    }

    #[test]
    fn the_words_of_an_array_assignment_s_list_are_no_commands() {
        let block = "files=(rm a.txt)\nmore+=(\n  rm b # rm c ( it's\n  'd e' {f,g} \\\n  h\n)\n\
                     X=1 a[1]=(rm i) rm j\nif args=(unlink k); then :; fi\n\
                     declare -a l=(rm m) n=(rm o)\nrm p\n";
        assert_eq!(
            commands(block),
            ["rm j", ":", "fi", "declare -a l=(rm m) n=(rm o)", "rm p"]
        );
    }

    #[test]
    fn a_list_needs_a_place_bash_reads_an_assignment_or_a_declaration() {
        // Bash refuses these lines, so the scan reads them as before: the parenthesis splits.
        let block = "echo f=(rm a)\nX=1 >out g=(rm b)\ndeclare >out h=(rm c)\n'declare' i=(rm d)\n";
        assert_eq!(
            commands(block),
            [
                "echo f=",
                "rm a",
                "rm b",
                "declare >out h=",
                "rm c",
                "'declare' i=",
                "rm d"
            ]
        );
    }

    #[test]
    fn an_assignment_in_arithmetic_opens_no_list() {
        let block = "((n=(1<<2)))\nx=$(( y=(1<<3) ))\nrm z\n";
        assert_eq!(bodies(block), Vec::<String>::new());
        assert_eq!(commands(block).last().map(String::as_str), Some("rm z"));
    }

    #[test]
    fn a_command_substitution_inside_a_list_runs_and_the_list_s_words_go_on() {
        let block = "f=(a $(rm b) c ${ rm d; } e) rm f\ndeclare g=($(rm h) i) j\n\
                     k=($(echo $(rm l))\nrm m)\nrm n\n";
        let found = scan(block);
        let read: Vec<(&str, bool)> = found
            .iter()
            .map(|i| (i.program.as_str(), i.stdout_captured))
            .collect();
        assert_eq!(
            read,
            [
                ("rm", false),
                ("rm", true),
                ("rm", true),
                ("declare", false),
                ("rm", true),
                ("echo", true),
                ("rm", true),
                ("rm", false)
            ]
        );
    }

    #[test]
    fn the_rest_of_a_list_s_word_keeps_the_place_of_the_assignment() {
        // After a command substitution inside a list, the assignment that follows is still read
        // where Bash reads one: its subscript whole and its list as words, and among a
        // declaration builtin's arguments its list as words too.
        let block = "f=($(echo b)) a[1<<2]=3\nclaude x\nf=($(echo b) c) g=(claude y)\n\
                     declare f=($(echo b)) g=(claude z)\nf=($(echo b)) declare g=(claude w)\n\
                     f=($(echo b)) >out a[1<<E]=3\nrm u\nE]=3\nrm v\n";
        assert_eq!(
            commands(block),
            [
                "echo b",
                "claude x",
                "echo b",
                "declare f=($(echo b)) g=(claude z)",
                "echo b",
                "declare g=(claude w)",
                "echo b",
                "a[1 <<E]=3",
                "echo b",
                "rm v"
            ]
        );
        assert_eq!(bodies(block), ["rm u\n"]);
    }

    /// Each invocation's program and whether its output is captured.
    fn captures(block: &str) -> Vec<(String, bool)> {
        scan(block)
            .into_iter()
            .map(|i| (i.program, i.stdout_captured))
            .collect()
    }

    /// `captures`'s expectation, written with string slices.
    fn read(expected: &[(&str, bool)]) -> Vec<(String, bool)> {
        expected
            .iter()
            .map(|(program, captured)| ((*program).to_owned(), *captured))
            .collect()
    }

    #[test]
    fn a_parenthesis_inside_a_parameter_expansion_is_part_of_its_word() {
        // Bash reads `${line%%(*}` whole, so its `(` opens nothing: the list ends at its own `)`
        // and the substitution at its `}`. A `$( )` inside the expansion still runs, and the
        // `(` after it is the expansion's again.
        let block = "parts=(${line%%(*} b)\nrm a\ny=${ echo ${line%%(*}; }\nrm b\n\
                     x=$(echo ${y:-$(rm c)(}); rm d\n";
        assert_eq!(
            captures(block),
            read(&[
                ("rm", false),
                ("echo", true),
                ("rm", false),
                ("echo", true),
                ("rm", true),
                ("rm", false)
            ])
        );
    }

    #[test]
    fn the_parenthesis_that_ends_a_case_pattern_closes_nothing() {
        // A pattern's `)`, and the `(` Bash allows before it, leave the substitution and the
        // list around the `case` command open, and the pattern's words are no commands.
        let block = "f=($(case a in a) echo hi; rm c;; esac))\nrm d\n\
                     x=$(case a in (a) rm e;; (b|rm) :;& *) :;;& esac)\nrm f\n\
                     case a in\n  rm)\n    y=${ rm g; }\n    ;;\nesac\nrm h\n";
        assert_eq!(
            captures(block),
            read(&[
                ("case", true),
                ("echo", true),
                ("rm", true),
                ("esac", true),
                ("rm", false),
                ("case", true),
                ("rm", true),
                (":", true),
                (":", true),
                ("esac", true),
                ("rm", false),
                ("case", false),
                ("rm", true),
                ("esac", false),
                ("rm", false)
            ])
        );
    }

    #[test]
    fn a_conditional_ends_at_its_brackets_right_before_an_operator() {
        // Bash ends the word `]]` at a `)`, `|`, `&`, `<` or `>` joined to it, which ends the
        // conditional, and reads the operator outside it.
        let block = "(([[ -f a ]]) || rm a)\nrm b\nif ([[ -f c ]]); then rm c; fi\n\
                     ok=$([[ -f d ]])\nrm d\n[[ -f e ]]|| rm e\n[[ -f f ]]>/dev/null\nrm f\n\
                     [[ -f g ]]&& rm g\n[[ -f h ]]<in\nrm h\n";
        assert_eq!(
            captures(block),
            read(&[
                ("[[", false),
                ("rm", false),
                ("rm", false),
                ("[[", false),
                ("rm", false),
                ("fi", false),
                ("[[", true),
                ("rm", false),
                ("[[", false),
                ("rm", false),
                ("[[", true),
                ("rm", false),
                ("[[", false),
                ("rm", false),
                ("[[", false),
                ("rm", false)
            ])
        );
        // Any other word before one goes on: the conditional ends at the last `]]`.
        let block = "[[ a =~ ]]a|b ]]\nrm i\n";
        assert_eq!(removals(block), [false]);
    }

    #[test]
    fn a_conditional_is_one_segment_up_to_its_brackets() {
        // Inside `[[ ... ]]`, parentheses, `|`, `&&` and a newline stay in its segment, a
        // substitution inside it included, and the `}` after its `]]` ends the substitution.
        let block = "x=${ [[ a =~ ^(a|b)$ ]] }\nrm a\ny=${ [[ ( a == a ) ]] }\nrm b\n\
                     z=${ [[ a == a &&\n b == b ]] }\nrm c\nw=${ [[ -n $(rm d) ]] && rm e; }\nrm f\n\
                     v=${ [[ -n $(rm g) ]] }\nrm h\n";
        assert_eq!(
            captures(block),
            read(&[
                ("[[", true),
                ("rm", false),
                ("[[", true),
                ("rm", false),
                ("[[", true),
                ("rm", false),
                ("[[", true),
                ("rm", true),
                ("rm", true),
                ("rm", false),
                ("[[", true),
                ("rm", true),
                ("rm", false)
            ])
        );
    }

    #[test]
    fn a_command_goes_on_after_an_unquoted_substitution() {
        // Bash reads a substitution as part of the word it stands in, quoted or not, so its
        // command goes on after it: the words, the redirection and the pipe after it are that
        // command's, and none of the words is a command word.
        let block = "claude -p $(cat p) --model x > out\nclaude -p `cat p` --model x | tee out\n\
                     claude -p ${ cat p; } --model x >out\nclaude -p <(cat p) --model x |& tee out\n\
                     echo $(date) rm a\nx=$(date) rm b > out\n";
        assert_eq!(
            commands(block),
            [
                "claude -p $(cat p) --model x > out",
                "cat p",
                "claude -p `cat p` --model x",
                "cat p",
                "tee out",
                "claude -p ${ cat p; } --model x >out",
                "cat p",
                "claude -p <(cat p) --model x",
                "cat p",
                "tee out",
                "echo $(date) rm a",
                "date",
                "rm b > out",
                "date"
            ]
        );
        assert_eq!(
            captures(block),
            read(&[
                ("claude", true),
                ("cat", true),
                ("claude", true),
                ("cat", true),
                ("tee", false),
                ("claude", true),
                ("cat", true),
                ("claude", true),
                ("cat", true),
                ("tee", false),
                ("echo", false),
                ("date", true),
                ("rm", true),
                ("date", true)
            ])
        );
        // The here-document a command opens after a substitution is its own.
        let heredoc = "cat $(echo a) <<EOF | claude -p x\nrm c\nEOF\n";
        assert_eq!(bodies(heredoc), ["rm c\n"]);
        assert_eq!(programs(heredoc), ["cat", "echo", "claude"]);
    }

    #[test]
    fn a_brace_that_is_no_group_is_part_of_a_word() {
        // A brace that opens no group and ends nothing is a word or part of one, so the command
        // goes on after it.
        let block = "xargs -I{} claude -p {} > out\nfind . -exec rm {} +\necho {a,b} c}d } >out\n";
        assert_eq!(
            commands(block),
            [
                "xargs -I{} claude -p {} > out",
                "find . -exec rm {} +",
                "echo {a,b} c}d } >out"
            ]
        );
        assert_eq!(
            captures(block),
            read(&[("xargs", true), ("find", false), ("echo", true)])
        );
    }

    #[test]
    fn a_line_continuation_is_joined_where_bash_joins_it() {
        // Bash removes a backslash and the newline after it before it reads the line, so a
        // program name or a flag split there is read whole, an unquoted one and one inside double
        // quotes or a backtick substitution, but not inside single quotes or a `$'...'` stretch.
        let block = "cl\\\naude -p x --dangerously-\\\nskip-permissions \"a\\\nb\" 'c\\\nd' $'e\\\nf'\n\
                     \"cl\\\naude\" -p y\nx=`cl\\\naude -p 'z\\\nw'`\n";
        assert_eq!(
            commands(block),
            [
                "claude -p x --dangerously-skip-permissions \"ab\" 'c\\\nd' $'e\\\nf'",
                "\"claude\" -p y",
                "claude -p 'zw'"
            ]
        );
        assert_eq!(programs(block), ["claude", "claude", "claude"]);
        // A token's span still covers what is written.
        let word = &scan(block)[0].word;
        assert_eq!((word.span.start, word.span.end), (0, 8));
        // A comment ends at its line whatever ends it, and a `\` before a carriage return
        // escapes it, so neither continues the line.
        assert_eq!(
            programs("# a \\\nclaude\nrm \\\r\nunlink a\n"),
            ["claude", "rm", "unlink"]
        );
    }

    #[test]
    fn operators_and_constructs_split_by_a_line_continuation_are_read_whole() {
        // `|\` and `|` on the next line are `||`, so nothing is piped; `$\` then `(` opens a
        // substitution; `<\` then `<` opens a here-document, whose delimiter is joined as well;
        // an assignment split there is still one, and so is the list after it, and a `>` split
        // from its target still redirects.
        let block = "claude -p a |\\\n| true\necho $\\\n(claude -p b)\ncat <\\\n<E\\\nOF\nrm c\nEOF\n\
                     X\\\n=1 claude -p d\nx\\\n=(rm e)\nclaude -p f >\\\nout\n";
        assert_eq!(
            captures(block),
            read(&[
                ("claude", false),
                ("true", false),
                ("echo", false),
                ("claude", true),
                ("cat", false),
                ("claude", false),
                ("claude", true)
            ])
        );
        assert_eq!(bodies(block), ["rm c\n"]);
        // `;\` and `;` are `;;` in a `case` body, `&\` and `&` are `&&`, and `${\` and `|` open a
        // `${| command; }`.
        let more = "case a in a) rm g;\\\n; b) rm h;; esac\nrm i &\\\n& rm j\nx=${\\\n| rm k; }\n";
        assert_eq!(
            captures(more),
            read(&[
                ("case", false),
                ("rm", false),
                ("rm", false),
                ("esac", false),
                ("rm", false),
                ("rm", false),
                ("rm", false)
            ])
        );
    }

    #[test]
    fn a_process_substitution_ends_inside_a_word() {
        // After the `)` of `<( )` or `>( )` the command goes on, so a brace there is an argument,
        // and `>(` redirects nothing. Output inside one is captured as the command around it
        // is: inside a substitution, or not at all.
        let block = "x=${ diff <(echo a) <(echo b) }; rm a; }\nrm b\n\
                     y=${ cat <(echo a) {; rm c; }\nrm d\ntee >(rm e)\n";
        assert_eq!(
            captures(block),
            read(&[
                ("diff", true),
                ("echo", true),
                ("echo", true),
                ("rm", true),
                ("rm", false),
                ("cat", true),
                ("echo", true),
                ("rm", true),
                ("rm", false),
                ("tee", false),
                ("rm", false)
            ])
        );
    }

    #[test]
    fn a_list_opens_no_here_document() {
        // Bash reads `[1<<2]` at the start of a list's word whole.
        let block = "x=([1<<2]=a)\nrm a\n";
        assert_eq!(bodies(block), Vec::<String>::new());
        assert_eq!(commands(block), ["rm a"]);
    }

    #[test]
    fn a_parenthesis_in_a_list_drops_the_rest_of_its_line() {
        // Bash reads a `(` that opens no substitution in a list as a syntax error, drops the
        // rest of the line and reads the next one as a new command, so no here-document opens
        // there, inside a `((` subshell's text too.
        let block =
            "x=( (cat <<E\nrm a\nE\n) )\n((x=((cat <<E >/dev/null\nE }\n) )\nrm b) )\nrm c\n";
        assert_eq!(bodies(block), Vec::<String>::new());
        assert_eq!(removals(block), [false, false, false]);
        // A substitution's or a process substitution's opens as anywhere in a list.
        let block = "x=($(rm d) <(rm e))\nrm f\n";
        assert_eq!(removals(block), [true, true, false]);
    }

    #[test]
    fn the_rest_of_a_declaration_s_list_reads_as_its_arguments() {
        // Among a declaration builtin's arguments a subscript is no assignment's, so `<<` opens a
        // here-document that holds `rm i`; a redirection there ends where a list may stand, so
        // the `(` after it splits as Bash refuses it; and the `}` of an expansion inside a list
        // is the expansion's, so the here-document after the list opens.
        let block = "declare f=($(echo b)) a[1<<2]=3\nrm i\n2]=3\n\
                     declare f=($(echo b)) >/dev/null g=(rm z)\nx=(${y} a) cat <<EOF\nrm j\nEOF\n";
        assert_eq!(bodies(block), ["rm i\n", "rm j\n"]);
        assert_eq!(
            programs(block),
            ["declare", "echo", "declare", "echo", "rm", "cat"]
        );
    }

    #[test]
    fn references_read_quotes_as_bash_expands_them() {
        let secrets = ["TOKEN"];
        let shell = |text: &str| references(text.as_bytes(), &secrets, Quotes::Shell);
        assert_eq!(shell("$'a\\''\"$TOKEN\""), ["TOKEN"]);
        assert_eq!(shell("\"it's $TOKEN\""), ["TOKEN"]);
        assert_eq!(shell("\"\\\\$TOKEN\""), ["TOKEN"]);
        assert_eq!(shell("$\"$TOKEN\""), ["TOKEN"]);
        // A double-quoted stretch is read as unquoted text, a command substitution inside it
        // included, so its single quotes protect nothing.
        assert_eq!(shell("\"$(printf %s '$TOKEN')\""), ["TOKEN"]);
        for none in [
            "$'$TOKEN'",
            "$'a\\'$TOKEN'",
            "'$TOKEN'",
            "\"\\$TOKEN\"",
            "$$TOKEN",
            "$$'$TOKEN'",
        ] {
            assert_eq!(shell(none), Vec::<&str>::new(), "{none}");
        }
        assert_eq!(
            references(b"'$TOKEN' $$TOKEN", &secrets, Quotes::Ignored),
            ["TOKEN", "TOKEN"]
        );
    }

    #[test]
    fn a_substitution_inside_double_quotes_runs_and_leaves_the_word_whole() {
        // Bash runs the commands of a `$( )`, a backtick, a `${ command; }` and a
        // `${| command; }` inside double quotes, and the word around them goes on after them.
        let block = "out=\"$(claude -p hi)\"\necho \"result: $(rm -rf x) done\"\n\
                     echo \"`unlink a`\"\nx=\"${ shred b; }\" y=\"${| rm c; }\"\nrm d\n";
        assert_eq!(
            commands(block),
            [
                "claude -p hi",
                "echo \"result: $(rm -rf x) done\"",
                "rm -rf x",
                "echo \"`unlink a`\"",
                "unlink a",
                "shred b",
                "rm c",
                "rm d"
            ]
        );
        let captured: Vec<bool> = scan(block).iter().map(|i| i.stdout_captured).collect();
        // `${| ...; }` substitutes `REPLY`, so its commands' output is the script's own.
        assert_eq!(
            captured,
            [true, false, true, false, true, true, false, false]
        );
    }

    #[test]
    fn quoting_starts_afresh_inside_a_double_quoted_substitution() {
        // A quote inside the substitution begins a stretch of its own, so the `)` in `")"` and
        // the `"` in `'a"b'` end nothing, and a double-quoted substitution inside it runs too.
        let block = "echo \"$(echo \")\" ; rm a)\"; rm b\n\
                     echo \"$(printf '%s' 'a\"b'; rm c)\"\necho \"$(echo \"$(rm d)\")\"\nrm e\n";
        assert_eq!(
            captures(block),
            read(&[
                ("echo", false),
                ("echo", true),
                ("rm", true),
                ("rm", false),
                ("echo", false),
                ("printf", true),
                ("rm", true),
                ("echo", false),
                ("echo", true),
                ("rm", true),
                ("rm", false)
            ])
        );
    }

    #[test]
    fn an_escaped_or_doubled_dollar_in_double_quotes_opens_nothing() {
        // `\$(` is text and `$$(` is the shell's process ID before a parenthesis, so only the
        // substitution after `\"` runs.
        let block = "echo \"\\$(rm a) \\\"$(rm b)\\\" $$(rm c) \\`rm d\\`\"\n";
        assert_eq!(
            commands(block),
            [
                "echo \"\\$(rm a) \\\"$(rm b)\\\" $$(rm c) \\`rm d\\`\"",
                "rm b"
            ]
        );
    }

    #[test]
    fn a_parameter_expansion_inside_double_quotes_runs_to_its_brace() {
        // Quotes inside it begin stretches of their own, so the braces inside `"a }"` and
        // `'}'` end nothing, and the substitutions inside it run.
        let block = "echo \"${x:-\"a }\"} ${y:-'}'} ${z:-$(rm a)} ${w:-${ rm b; }}\"; rm c\n";
        assert_eq!(
            captures(block),
            read(&[("echo", false), ("rm", true), ("rm", true), ("rm", false)])
        );
    }

    #[test]
    fn a_backtick_substitution_is_read_as_a_dollar_parenthesis_is() {
        // Unquoted, as quoted, it is part of the word it stands in, as a `$( )` is.
        let block = "x=`claude -p hi`; echo `rm a` b\ny=$(echo \"`rm c`\")\nrm d\n";
        assert_eq!(
            commands(block),
            [
                "claude -p hi",
                "echo `rm a` b",
                "rm a",
                "echo \"`rm c`\"",
                "rm c",
                "rm d"
            ]
        );
        let captured: Vec<bool> = scan(block).iter().map(|i| i.stdout_captured).collect();
        assert_eq!(captured, [true, false, true, true, true, false]);
    }

    #[test]
    fn a_backtick_ends_whatever_is_open_inside_it() {
        // Bash reads a backtick substitution to the next backtick no backslash escapes before
        // it reads the text inside: a quote or a comment there ends with it. Each backslash
        // there escapes the byte after it, so after `\\` a backtick ends the substitution, and
        // after `\` a newline goes on with the comment.
        let block = "echo `echo 'a` ; rm b\necho `echo hi # c` ; rm c\n\
                     echo `echo 'q\\`'` ; rm d\necho \"`echo \"a b\"`\"; rm e\n\
                     echo `echo '\\\\`; rm f\necho `echo # \\\\`; rm g\n\
                     echo `echo # a \\\nrm h`; rm i\n";
        let mut expected = Vec::new();
        for _ in 0..7 {
            expected.extend([("echo", false), ("echo", true), ("rm", false)]);
        }
        assert_eq!(captures(block), read(&expected));
    }

    #[test]
    fn a_double_quoted_substitution_keeps_here_documents_in_place() {
        // A here-document the command opens before the substitution is still its own, and one
        // inside the substitution is the inner command's.
        let block = "cat <<EOF \"$(rm a)\"\nrm body\nEOF\necho \"$(cat <<END\nrm inside\nEND\n)\"\n\
                     rm after\n";
        assert_eq!(
            commands(block),
            [
                "cat <<EOF \"$(rm a)\"",
                "rm a",
                "echo \"$(cat <<END\nrm inside\nEND\n)\"",
                "cat <<END",
                "rm after"
            ]
        );
        let found = scan(block);
        let bodies: Vec<(&str, Vec<&str>)> = found
            .iter()
            .map(|i| {
                let bodies = i
                    .heredocs
                    .iter()
                    .map(|body| &block[body.start as usize..body.end as usize])
                    .collect();
                (i.program.as_str(), bodies)
            })
            .collect();
        assert_eq!(
            bodies,
            [
                ("cat", vec!["rm body\n"]),
                ("rm", vec![]),
                ("echo", vec![]),
                ("cat", vec!["rm inside\n"]),
                ("rm", vec![])
            ]
        );
    }

    #[test]
    fn a_here_document_waits_for_the_line_a_substitution_after_it_closes_on() {
        // A newline inside a substitution opened after the `<<` begins no body, so the commands
        // on the substitution's later lines run, and the command after the body stands outside
        // the substitution.
        let block = "cat <<EOF \"$(rm a\nrm b)\"\nbody\nEOF\nclaude -p c\n\
                     cat <<EOF \"$(cat <<IN\ninner\nIN\nrm mid)\"\nouter\nEOF\nrm after\n";
        assert_eq!(
            captures(block),
            read(&[
                ("cat", false),
                ("rm", true),
                ("rm", true),
                ("claude", false),
                ("cat", false),
                ("cat", true),
                ("rm", true),
                ("rm", false)
            ])
        );
        assert_eq!(bodies(block), ["body\n", "outer\n", "inner\n"]);
        // So it is unquoted, for a backtick, a `${ command; }` and a process substitution too.
        let block = "cat <<A $(rm a\nrm b)\nrm one\nA\ncat <<B `rm c\nrm d`\nrm two\nB\n\
                     cat <<C ${ rm e\nrm f; }\nrm three\nC\ncat <<D <(rm g\nrm h)\nrm four\nD\n";
        assert_eq!(
            programs(block),
            [
                "cat", "rm", "rm", "cat", "rm", "rm", "cat", "rm", "rm", "cat", "rm", "rm"
            ]
        );
        assert_eq!(
            bodies(block),
            ["rm one\n", "rm two\n", "rm three\n", "rm four\n"]
        );
    }

    #[test]
    fn a_newline_in_a_group_still_begins_a_here_document_body() {
        // Bash reads a subshell's and a brace group's lines as lines of the script.
        let block = "cat <<A; (\nrm one\nA\nrm a)\ncat <<B; {\nrm two\nB\nrm b; }\n";
        assert_eq!(programs(block), ["cat", "rm", "cat", "rm"]);
        assert_eq!(bodies(block), ["rm one\n", "rm two\n"]);
    }

    #[test]
    fn a_here_document_a_closed_substitution_left_open_comes_first() {
        // `cat <<B` ends with its substitution before its body begins, so Bash reads that body
        // after the line, ahead of the body of the `cat <<A` around it.
        let block = "cat <<A \"$(cat <<B)\" x\nb\nB\nrm mid\na\nA\nrm after\n";
        assert_eq!(
            captures(block),
            read(&[("cat", false), ("cat", true), ("rm", false)])
        );
        assert_eq!(bodies(block), ["rm mid\na\n", "b\n"]);
    }

    #[test]
    fn a_quote_in_a_double_quoted_parameter_expansion_is_read_as_bash_reads_it_by_default() {
        // In POSIX mode Bash reads this `'` as a plain character and runs `rm hidden`; the scan
        // reads Bash's default mode, where the `'` begins a stretch to the end of the line.
        let block = "set -o posix\necho \"${x:-'}\"; rm hidden; #'}\"\n";
        assert_eq!(
            commands(block),
            ["set -o posix", "echo \"${x:-'}\"; rm hidden; #'}\""]
        );
    }

    #[test]
    fn a_double_quoted_substitution_in_a_compound_command_or_a_list_keeps_its_place() {
        // The conditional, the `case` subject and the array assignment's list around the
        // substitution go on after it as before, and one the block leaves open ends with it.
        let block = "[[ -n \"$(rm a)\" ]] && rm b\ncase \"$(rm c)\" in x) rm d;; esac\n\
                     f=(\"$(rm e)\" g) rm h\necho \"$(rm i\n";
        assert_eq!(
            commands(block),
            [
                "[[ -n \"$(rm a)\" ]]",
                "rm a",
                "rm b",
                "case \"$(rm c)\" in",
                "rm c",
                "rm d",
                "esac",
                "rm h",
                "rm e",
                "echo \"$(rm i\n",
                "rm i"
            ]
        );
    }

    #[test]
    fn an_unquoted_here_document_body_runs_its_substitutions() {
        // Bash expands an unquoted body as it would a double-quoted word in which a quote is a
        // plain character, so the commands of its substitutions run and their output is the
        // body's text; an escaped `$` or backtick and a process substitution are text.
        let block = "cat <<EOF\n\
                     a $(rm a) `rm b` ${ rm c; } ${| rm d; } $((rm e) ) $[1+1]\n\
                     '$(rm f)' \"$(rm g)\" \\$(rm h) \\\\$(rm i) \\`rm j\\` <(rm k)\n\
                     EOF\nrm after\n";
        assert_eq!(
            captures(block),
            read(&[
                ("cat", false),
                ("rm", true),
                ("rm", true),
                ("rm", true),
                // `${| ...; }` substitutes `REPLY`, so its commands' output is the script's own.
                ("rm", false),
                ("rm", true),
                ("rm", true),
                ("rm", true),
                ("rm", true),
                ("rm", false)
            ])
        );
        let words: Vec<String> = commands(block);
        assert_eq!(
            words,
            [
                "cat <<EOF",
                "rm a",
                "rm b",
                "rm c",
                "rm d",
                "rm e",
                "rm f",
                "rm g",
                "rm i",
                "rm after"
            ]
        );
        // The opener keeps its whole body.
        assert_eq!(bodies(block).len(), 1);
    }

    #[test]
    fn a_quoted_delimiter_leaves_its_body_text() {
        // Any quoting in the delimiter word, a backslash included, keeps Bash from expanding the
        // body.
        let block = "cat <<'A'\n$(rm a)\nA\ncat <<\"B\"\n$(rm b)\nB\ncat <<\\C\n$(rm c)\nC\n\
                     cat <<D\"\"\n$(rm d)\nD\ncat <<$'E'\n`rm e`\nE\ncat <<F\\G\n${ rm f; }\nFG\nrm after\n";
        assert_eq!(
            programs(block),
            ["cat", "cat", "cat", "cat", "cat", "cat", "rm"]
        );
        assert_eq!(
            bodies(block),
            [
                "$(rm a)\n",
                "$(rm b)\n",
                "$(rm c)\n",
                "$(rm d)\n",
                "`rm e`\n",
                "${ rm f; }\n"
            ]
        );
    }

    #[test]
    fn a_parameter_expansion_in_a_body_runs_to_its_brace() {
        // As inside double quotes, a quote inside `${...}` begins a stretch its `}` doesn't end,
        // and Bash runs the substitutions in an apostrophe there, which it keeps as text.
        let block = "cat <<EOF\n${x:-$(rm a)} ${y:-'$(rm b)'} ${y:-\"$(rm c)\"} ${y:-\\$(rm d)}\n\
                     ${y:-'}'} $(rm e) ${y:-\"}\"} $(rm f) ${y:-$'$(rm g)'}\nEOF\n";
        assert_eq!(
            commands(block),
            ["cat <<EOF", "rm a", "rm b", "rm c", "rm e", "rm f", "rm g"]
        );
    }

    #[test]
    fn an_apostrophe_in_a_double_quoted_expansion_holds_substitutions() {
        // After `:-`, `:+` and the other operators that substitute a word, Bash keeps the
        // apostrophes and runs what they hold, and a backslash doesn't keep the next apostrophe
        // from ending one. After a pattern operator such as `#` Bash reads the apostrophe as a
        // quote and runs nothing, and the scan reports the command anyway.
        let block = "z=abc\necho \"${y:-'$(rm a)'}|${z:+'$(rm b)'}|${z:+$'$(rm c)'}|${z#'$(rm d)'}\"\n\
                     echo \"${y:-'a\\'} $(rm e)\" \"${y:-'}' $(rm f)}\"\nrm g\n";
        assert_eq!(
            captures(block),
            read(&[
                ("echo", false),
                ("rm", true),
                ("rm", true),
                ("rm", true),
                ("rm", true),
                ("echo", false),
                ("rm", true),
                ("rm", true),
                ("rm", false)
            ])
        );
    }

    #[test]
    fn an_unquoted_delimiter_line_may_be_joined_from_two() {
        // Bash joins a body line that ends in an odd number of backslashes with the next before it
        // compares it with an unquoted delimiter, after `<<-` removes the tabs at its start.
        let joined = "cat <<EOF\nbody\nEO\\\nF\nrm after\nEOF\n";
        assert_eq!(programs(joined), ["cat", "rm", "EOF"]);
        assert_eq!(bodies(joined), ["body\n"]);
        let apart = "cat <<EOF\nx\\\nEOF\n$(rm inside)\nEOF\nrm after\n";
        assert_eq!(
            captures(apart),
            read(&[("cat", false), ("rm", true), ("rm", false)])
        );
        let even = "cat <<EOF\nx\\\\\nEOF\nrm after\n";
        assert_eq!(programs(even), ["cat", "rm"]);
        let quoted = "cat <<'EOF'\nEO\\\nF\nrm text\nEOF\nrm after\n";
        assert_eq!(programs(quoted), ["cat", "rm"]);
        let tabs = "cat <<-EOF\n\t\t$(rm a)\n\tEO\\\n\tF\n\tEOF\nrm after\n";
        assert_eq!(
            captures(tabs),
            read(&[("cat", false), ("rm", true), ("rm", false)])
        );
    }

    #[test]
    fn a_body_ends_at_its_delimiter_line_inside_a_substitution() {
        // Bash reads the body's lines before it expands them, so the line after the delimiter
        // line is the script's even when a substitution is open there. Bash then refuses to
        // expand the body and runs neither the command nor `rm a`, which the scan reads to the
        // body's end.
        let block = "cat <<EOF\n$(rm a\nEOF\nrm b\n";
        assert_eq!(
            captures(block),
            read(&[("cat", false), ("rm", true), ("rm", false)])
        );
        assert_eq!(bodies(block), ["$(rm a\n"]);
    }

    #[test]
    fn a_substitution_in_a_body_reads_its_own_here_documents_and_comments() {
        // A here-document inside a body's substitution takes its body from the lines after it,
        // unquoted or quoted, and a comment there runs to the end of its line.
        let block = "cat <<EOF\n$(cat in <<IN\ninner $(rm a)\nIN\nrm b)\n$(cat q <<'Q'\n$(rm text)\nQ\n)\n\
                     $(echo c # ) rm comment\nrm d)\nEOF\nrm after\n";
        assert_eq!(
            captures(block),
            read(&[
                ("cat", false),
                ("cat", true),
                ("rm", true),
                ("rm", true),
                ("cat", true),
                ("echo", true),
                ("rm", true),
                ("rm", false)
            ])
        );
        let found = scan(block);
        let bodies: Vec<(&str, Vec<&str>)> = found
            .iter()
            .map(|i| {
                let bodies = i
                    .heredocs
                    .iter()
                    .map(|body| &block[body.start as usize..body.end as usize])
                    .collect();
                (i.word.text.as_str(), bodies)
            })
            .filter(|(_, bodies): &(&str, Vec<&str>)| !bodies.is_empty())
            .collect();
        assert_eq!(
            bodies,
            [
                (
                    "cat",
                    vec![
                        "$(cat in <<IN\ninner $(rm a)\nIN\nrm b)\n$(cat q <<'Q'\n$(rm text)\nQ\n)\n\
                         $(echo c # ) rm comment\nrm d)\n"
                    ]
                ),
                ("cat", vec!["inner $(rm a)\n"]),
                ("cat", vec!["$(rm text)\n"])
            ]
        );
    }

    #[test]
    fn a_here_document_left_open_in_a_body_s_substitution_takes_no_line_of_it() {
        // Bash reads a body's substitution from the body's text alone and refuses one that closes
        // with a here-document still open, so it runs no command of the body. The scan gives that
        // here-document no body and reads the lines after it as the body's own.
        let block = "cat <<EOF\n$(cat <<LEFT)\n$(rm a\nrm b)\nLEFT\nEOF\nrm after\n";
        assert_eq!(
            captures(block),
            read(&[
                ("cat", false),
                ("cat", true),
                ("rm", true),
                ("rm", true),
                ("rm", false)
            ])
        );
        assert_eq!(bodies(block), ["$(cat <<LEFT)\n$(rm a\nrm b)\nLEFT\n"]);
    }

    #[test]
    fn each_unquoted_body_of_a_line_is_read_in_turn() {
        // Bash expands every body a command opens, in order, and those of a later command after
        // them, whatever construct the opener stands in.
        let block = "cat a <<A <<'B' <<C; cat d <<D\n$(rm a)\nA\n$(rm b)\nB\n$(rm c)\nC\n`rm d`\nD\n\
                     x=$(cat e <<E\n$(rm e)\nE\n)\n{ cat f <<F; }\n$(rm f)\nF\n\
                     y=`cat g <<G\n$(rm g)\nG\n`\nrm after\n";
        assert_eq!(
            captures(block),
            read(&[
                ("cat", false),
                ("cat", false),
                ("rm", true),
                ("rm", true),
                ("rm", true),
                ("cat", true),
                ("rm", true),
                ("cat", false),
                ("rm", true),
                ("cat", true),
                ("rm", true),
                ("rm", false)
            ])
        );
    }

    #[test]
    fn output_inside_a_process_substitution_goes_where_bash_sends_it() {
        // The command that reads `<( )` takes the output of the commands inside it. A `>( )`
        // writes where the command around it writes before its own redirections apply, so its
        // output is captured only when a substitution holds that command.
        let block = "diff <(rm a) <(rm b)\ntee c > /dev/null >(rm c)\nx=$(tee d >(rm d))\n\
                     cat e <(tee e >(rm e))\ntee f >(cat f <(rm f))\n";
        assert_eq!(
            captures(block),
            read(&[
                ("diff", false),
                ("rm", true),
                ("rm", true),
                ("tee", true),
                ("rm", false),
                ("tee", true),
                ("rm", true),
                ("cat", false),
                ("tee", true),
                ("rm", true),
                ("tee", false),
                ("cat", false),
                ("rm", true)
            ])
        );
    }

    #[test]
    fn a_dollar_apostrophe_in_a_double_quoted_expansion_is_decoded() {
        // With `extquote`, on by default, Bash decodes a `$'...'` inside a double-quoted `${...}`,
        // so `\'` keeps it open and the commands on the lines after it run. The substitutions in
        // it still run, and an escaped `$` opens none.
        let block = "echo \"${x:-$'\\'\\''}\"\nrm hidden\necho \"it's\"\n\
                     z=1; echo \"${z:+$'$(rm c)\\$(rm d)'}\"\n";
        assert_eq!(
            captures(block),
            read(&[
                ("echo", false),
                ("rm", false),
                ("echo", false),
                ("echo", false),
                ("rm", true)
            ])
        );
        assert_eq!(
            commands(block),
            [
                "echo \"${x:-$'\\'\\''}\"",
                "rm hidden",
                "echo \"it's\"",
                "echo \"${z:+$'$(rm c)\\$(rm d)'}\"",
                "rm c"
            ]
        );
    }

    #[test]
    fn a_backtick_ends_a_here_document_body_inside_its_substitution() {
        // Bash reads a backtick substitution to the next backtick no backslash escapes before it
        // reads the here-documents in it, so a body there ends at that backtick, quoted or not,
        // and the script goes on after it: in the first block `rm b` runs on its own and the
        // substitution after it, the command word of a command of its own, runs `c` and `EOF`,
        // and in the next two `rm hidden` runs inside the second one.
        let ended = "echo `cat <<EOF\na `; rm b; ` c\nEOF\n`\nrm after\n";
        assert_eq!(
            captures(ended),
            read(&[
                ("echo", false),
                ("cat", true),
                ("rm", false),
                ("` c\nEOF\n`", false),
                ("c", true),
                ("EOF", true),
                ("rm", false)
            ])
        );
        assert_eq!(bodies(ended), ["a "]);
        for block in [
            "echo `cat <<EOF\n` ` rm hidden\nEOF\n`\nrm after\n",
            "echo `cat <<'EOF'\n` ` rm hidden\nEOF\n`\nrm after\n",
        ] {
            assert_eq!(
                commands(block)[2..],
                ["rm hidden", "EOF", "rm after"],
                "{block:?}"
            );
            assert_eq!(bodies(block), [""], "{block:?}");
        }
        // An escaped backtick ends nothing, and every body still open ends at the backtick.
        let escaped = "echo `cat <<EOF\na \\` b\nEOF\n`\nrm after\n";
        assert_eq!(bodies(escaped), ["a \\` b\n"]);
        let several = "echo `cat <<EOF <<'Q'\na\n`; rm after\n";
        assert_eq!(bodies(several), ["a\n", ""]);
        assert_eq!(programs(several), ["echo", "cat", "rm"]);
    }

    /// `opening` written `levels` times, `payload` words, then `closing` written `levels` times.
    fn nested(opening: &str, closing: &str, levels: usize, payload: usize) -> String {
        format!(
            "{}{}{}\n",
            opening.repeat(levels),
            "x ".repeat(payload),
            closing.repeat(levels)
        )
    }

    /// Here-documents nested `levels` deep, each body's substitution opening the next, around
    /// `payload` lines.
    fn nested_bodies(levels: usize, payload: usize) -> String {
        let mut block = String::from("cat <<E1\n");
        for level in 2..=levels {
            block.push_str(&format!("$(cat <<E{level}\n"));
        }
        block.push_str(&"x $(y)\n".repeat(payload));
        for level in (2..=levels).rev() {
            block.push_str(&format!("E{level}\n)\n"));
        }
        block.push_str("E1\n");
        block
    }

    /// Blocks shaped so that a scan which reads the same bytes again for each token, each
    /// here-document or each construct open around them takes time that grows with the square of
    /// their length, each given as how to build it from a count of repetitions.
    #[expect(
        clippy::type_complexity,
        reason = "a list of named builders reads plainest"
    )]
    fn costly_shapes() -> Vec<(&'static str, Box<dyn Fn(usize) -> String>)> {
        vec![
            (
                "reserved words",
                Box::new(|k| format!("{}x\n", "! ".repeat(k))),
            ),
            (
                "timed",
                Box::new(|k| format!("{}x\n", "time -p -- ".repeat(k))),
            ),
            (
                "coprocesses",
                Box::new(|k| format!("{}x\n", "coproc ".repeat(k))),
            ),
            (
                "conditionals after reserved words",
                Box::new(|k| format!("{}x {}\n", "! ".repeat(k), "[[ ]] ".repeat(k))),
            ),
            (
                "subscripts",
                Box::new(|k| format!("{}\n", "a[0]=1 ".repeat(k))),
            ),
            ("lists", Box::new(|k| format!("{}\n", "a=() ".repeat(k)))),
            (
                "declared lists",
                Box::new(|k| format!("declare {}\n", "a=() ".repeat(k))),
            ),
            (
                "lists in a list",
                Box::new(|k| format!("x=({})\n", "a=() ".repeat(k))),
            ),
            (
                "lists after a substitution in a declared list",
                Box::new(|k| format!("declare x=($(a) {})\n", "b=() ".repeat(k))),
            ),
            (
                "words that go on after substitutions with subscripts",
                Box::new(|k| format!("x=({})\n", "$(a[0]=1) b=() ".repeat(k))),
            ),
            (
                "line continuations in a word",
                Box::new(|k| format!("echo {}x\n", "a\\\n".repeat(k))),
            ),
            (
                "line continuations before operators",
                Box::new(|k| format!("echo {}\n", "a\\\n>\\\n&\\\n2 $\\\n(b) |\\\n| ".repeat(k))),
            ),
            (
                "redirected groups around many commands at the bound",
                Box::new(|k| {
                    format!(
                        "{}{}{}\n",
                        "{ ( ".repeat(MAX_DEPTH / 2 - 1),
                        "a; ".repeat(k),
                        ") > b; } | c\n".repeat(MAX_DEPTH / 2 - 1)
                    )
                }),
            ),
            (
                "redirected groups one after another",
                Box::new(|k| "{ a; } > b; ( c ) | d\n".repeat(k)),
            ),
            (
                "redirected compound commands around many commands",
                Box::new(|k| {
                    format!(
                        "{}{}{}\n",
                        "while a; do for b in c; do ".repeat(k),
                        "d; ".repeat(k),
                        "done > e; done | f\n".repeat(k)
                    )
                }),
            ),
            (
                "compound commands ended one after another",
                Box::new(|k| format!("{}{}| b\n", "if a; then ".repeat(k), "fi ".repeat(k))),
            ),
            (
                "loops with group bodies",
                Box::new(|k| "for a in b; { c; } > d; for e; do f; done>g\n".repeat(k)),
            ),
            (
                "redirections inside a word",
                Box::new(|k| format!("echo {}\n", "fi>".repeat(k))),
            ),
            (
                "redirections joined to words",
                Box::new(|k| {
                    format!(
                        "echo {}\n",
                        "a>b \"c\">>d e2>f 2>&1>g {x}>h i>|j ".repeat(k)
                    )
                }),
            ),
            (
                "digits and substitutions before redirections",
                Box::new(|k| {
                    format!(
                        "echo {}{}\n",
                        "1".repeat(k),
                        "$(a 2>b)>c 1$(d)>e ".repeat(k)
                    )
                }),
            ),
            (
                "digits before operators that end no word",
                Box::new(|k| {
                    format!(
                        "[[ {}{}{} ]]\n",
                        "1".repeat(k),
                        ">".repeat(k),
                        "$(a>b)>".repeat(k)
                    )
                }),
            ),
            (
                "redirections of both descriptors",
                Box::new(|k| "rm a &> b; { c; } &>> d; e>& f; g&>h\n".repeat(k)),
            ),
            (
                "descriptors through redirected groups at the bound",
                Box::new(|k| {
                    format!(
                        "{}{}{}\n",
                        "{ ( ".repeat(MAX_DEPTH / 2 - 1),
                        "a >&2; b 2>&1 >&2 | c; ".repeat(k),
                        ") 2>&1 >/dev/null; } |& d\n".repeat(MAX_DEPTH / 2 - 1)
                    )
                }),
            ),
            (
                "named descriptors with subscripts",
                Box::new(|k| {
                    format!(
                        "echo {}{{a[{}{}\n",
                        "{a[1]}>b {a[$i]}>&2 {a[${i}]}<c {a[]}>d ".repeat(k),
                        "[".repeat(k),
                        "x>y]".repeat(k)
                    )
                }),
            ),
            (
                "moves and closes before joined words",
                Box::new(|k| "rm x>&1- 2>&-2>o 2>& -2>o 3<&-{fd}>o >&- -- -\n".repeat(k)),
            ),
            (
                "digits after duplications written apart",
                Box::new(|k| {
                    format!(
                        "echo {}>& {}<i {}\n",
                        "3>& 1<i >& 2>o 2>& 1 {fd}>& 1>o ".repeat(k),
                        "1".repeat(k),
                        "1".repeat(k)
                    )
                }),
            ),
            (
                "descriptors up to nine through redirected groups at the bound",
                Box::new(|k| {
                    format!(
                        "{}{}{}\n",
                        "{ ( ".repeat(MAX_DEPTH / 2 - 1),
                        "a >&3; b 9>&1 >&9- 0<&2 >&0 | c; ".repeat(k),
                        ") 3>&1 4>&2 2>&4- >/dev/fd/3; } |& d\n".repeat(MAX_DEPTH / 2 - 1)
                    )
                }),
            ),
            (
                "function definitions inside redirected groups",
                Box::new(|k| "{ f ( ) { a; }; function g { b; }; h() ( c ); } >&1 > d\n".repeat(k)),
            ),
            (
                "blanks and carriage returns before reserved words",
                Box::new(|k| {
                    format!(
                        "{}{}\n",
                        "if a; then b \t \r fi; \r} ".repeat(k),
                        "fi ".repeat(k)
                    )
                }),
            ),
            (
                "blanks and comment signs inside parameter expansions",
                Box::new(|k| format!("echo {}\n", "${x:- # ; > } \t".repeat(k))),
            ),
            (
                "braces joined to words",
                Box::new(|k| format!("{}\n", "{ a; }b; }; ${ c; }d; ".repeat(k))),
            ),
            (
                "brackets after a long word",
                Box::new(|k| format!("echo {}{}\n", "a".repeat(k), "[a".repeat(k))),
            ),
            (
                "here-documents after assignments",
                Box::new(|k| {
                    format!(
                        "{}cat {}\n{}",
                        "a=1 ".repeat(k),
                        "<<A ".repeat(k),
                        "A\n".repeat(k)
                    )
                }),
            ),
            (
                "quoted here-documents",
                Box::new(|k| format!("cat {}\n{}", "<<'A' ".repeat(k), "A\n".repeat(k))),
            ),
            (
                "unquoted here-documents",
                Box::new(|k| format!("cat {}\n{}", "<<A ".repeat(k), "A\n$(b)\n".repeat(k))),
            ),
            (
                "here-documents waiting for a substitution",
                Box::new(|k| format!("cat {}\"$({})\"\nA\n", "<<A ".repeat(k), "\n".repeat(4 * k))),
            ),
            (
                "here-documents in a backtick",
                Box::new(|k| format!("`cat {}\n{}`\n", "<<A ".repeat(k), "A\n".repeat(k))),
            ),
            (
                "cases",
                Box::new(|k| format!("{}{}\n", "case x in a) ".repeat(k), "$(b) ".repeat(k))),
            ),
            (
                "groups at the bound",
                Box::new(|k| nested("(rm ", ")", MAX_DEPTH, k)),
            ),
            (
                "substitutions in double quotes at the bound",
                Box::new(|k| nested("rm \"$(rm ", ")\"", MAX_DEPTH / 2, k)),
            ),
            (
                "substitutions in expansions at the bound",
                Box::new(|k| nested("\"${x:-$(rm ", ")}\"", MAX_DEPTH / 3, k)),
            ),
            (
                "apostrophes in expansions at the bound",
                Box::new(|k| {
                    format!(
                        "\"{}\"\n",
                        nested("${x:-'", "'}", MAX_DEPTH / 2 - 1, 1).repeat(k)
                    )
                }),
            ),
            (
                "a quoted payload at the bound",
                Box::new(|k| {
                    format!(
                        "{}'{}'{}\n",
                        "$(".repeat(MAX_DEPTH - 1),
                        "x".repeat(k),
                        ")".repeat(MAX_DEPTH - 1)
                    )
                }),
            ),
            (
                "here-document bodies at the bound",
                Box::new(|k| nested_bodies(MAX_DEPTH / 2, k)),
            ),
            (
                "arithmetic expansions at the bound",
                Box::new(|k| nested("x=$(( ", " ))", MAX_DEPTH / 2, k)),
            ),
            (
                "redirected arithmetic commands around substitutions",
                Box::new(|k| format!("{}\n", "(( $(a) + ${| b; } + `c` )) > d; ".repeat(k))),
            ),
            (
                "command substitutions that begin with a subshell at the bound",
                Box::new(|k| nested("$((a) ", ")", MAX_DEPTH - 1, k)),
            ),
            (
                "subshells that begin with a subshell at the bound",
                Box::new(|k| nested("((a) ", ")", MAX_DEPTH - 1, k)),
            ),
            (
                "double parentheses a flat reading passed",
                Box::new(|k| format!("(( (a) # '\n{}# '\n) )\n", "x=$(((b) ); c)\n".repeat(k))),
            ),
            (
                "double parentheses after apostrophes in comments",
                Box::new(|k| "((a) # '\n) ; x=$(((b) ); c) # '\n".repeat(k)),
            ),
            (
                "here-documents ended by a closing parenthesis",
                Box::new(|k| "x=$(cat <<E\nE) y\n".repeat(k)),
            ),
            (
                "here-documents in subshells that begin with a subshell",
                Box::new(|k| "((cat <<E\nx $(y)\n)\nE\n) ; ".repeat(k)),
            ),
            (
                "parentheses in brackets",
                Box::new(|k| format!("x=$[ {} ]\n", "(1 << 2) ".repeat(k))),
            ),
            (
                "conditionals that end right before an operator",
                Box::new(|k| "([[ a ]])|| [[ b ]]>c; [[ d ]]&& [[ e ]]<f; ".repeat(k)),
            ),
            (
                "a long word of operators in a conditional",
                Box::new(|k| format!("[[ a =~ {} ]]\n", "]|b&]<".repeat(k))),
            ),
            (
                "here-documents left open in substitutions parsed later",
                Box::new(|k| "x=`cat <<E`; y=$((cat <<E) ); cat <((cat <<E) )\n".repeat(k)),
            ),
            (
                "process substitutions that begin with a subshell at the bound",
                Box::new(|k| nested("cat <((a) ", ")", MAX_DEPTH - 1, k)),
            ),
            (
                "here-documents waiting for a line their closing character ends",
                Box::new(|k| "((x=$(cat <<E\n(\na\nE\n); b) )\ny=$(cat <<E\nc\nE); d\n".repeat(k)),
            ),
            (
                "here-documents waiting past a quoted stretch or a line continuation",
                Box::new(|k| {
                    "((cat <<E\nx\n) ; echo \"a\nb\nE\nc\" ; echo d \\\ne\nE\nf )\n".repeat(k)
                }),
            ),
            (
                "words after double-parenthesis process substitutions",
                Box::new(|k| "cat <((a) # '\n) b >(c) $(d) ' e\n) ; ".repeat(k)),
            ),
            (
                "words after command substitutions inside such words at the bound",
                Box::new(|k| {
                    let levels = MAX_DEPTH / 2 - 2;
                    format!(
                        "x={}y\n{}\n",
                        "$((a) # '\n".repeat(levels),
                        "' )".repeat(levels)
                    )
                    .repeat(k)
                }),
            ),
            (
                "parentheses in lists",
                Box::new(|k| "x=(a (b c\n".repeat(k)),
            ),
            (
                "expansions, brackets and braces in arithmetic",
                Box::new(|k| format!("x=$(( {} ))\n", "${a:-(} ) a[(1)] $[(1)] { } ".repeat(k))),
            ),
        ]
    }

    /// The most steps per byte a block of any shape above may take. The costliest read the same
    /// bytes once for each level the bound lets them nest: a word holds the substitutions inside
    /// it, and a here-document body's search for its delimiter line reads the bodies inside it.
    const STEPS_PER_BYTE: usize = 2 * MAX_DEPTH;

    #[test]
    fn the_scan_s_steps_grow_with_the_block_and_not_its_square() {
        for (name, shape) in costly_shapes() {
            for size in [1 << 14, 1 << 16] {
                let mut count = 1;
                let block = loop {
                    let block = shape(count);
                    if block.len() >= size {
                        break block;
                    }
                    count *= 2;
                };
                let span = ByteSpan {
                    start: 0,
                    end: block.len() as u64,
                };
                let (scanned, steps) = split(block.as_bytes(), span);
                assert_eq!(scanned.unread, None, "{name}");
                assert!(
                    steps <= STEPS_PER_BYTE * block.len(),
                    "{name}: {steps} steps for {} bytes",
                    block.len()
                );
            }
        }
    }

    /// The part of the block the scan didn't read, and the programs it found, but for those a
    /// substitution names, whose command word is the substitution itself.
    fn scanned(block: &str) -> (Option<ByteSpan>, Vec<String>) {
        let span = ByteSpan {
            start: 0,
            end: block.len() as u64,
        };
        let scanned = bash_invocations(block.as_bytes(), span);
        let programs = scanned
            .invocations
            .into_iter()
            .map(|invocation| invocation.program)
            .filter(|program| !program.starts_with('$'))
            .collect();
        (scanned.unread, programs)
    }

    #[test]
    fn a_block_nested_past_the_bound_is_read_up_to_where_it_passes_it() {
        let within = format!(
            "rm a\n{}rm b{}\nrm c\n",
            "$(".repeat(MAX_DEPTH),
            ")".repeat(MAX_DEPTH)
        );
        assert_eq!(scanned(&within), (None, vec!["rm".to_owned(); 3]));
        // One more stops the scan at the parenthesis that would open it: nothing from there on
        // is read.
        let past = format!(
            "rm a\n{}rm b{}\nrm c\n",
            "$(".repeat(MAX_DEPTH + 1),
            ")".repeat(MAX_DEPTH + 1)
        );
        let opening = "rm a\n".len() + 2 * MAX_DEPTH + 1;
        let unread = ByteSpan {
            start: opening as u64,
            end: past.len() as u64,
        };
        assert_eq!(scanned(&past), (Some(unread), vec!["rm".to_owned()]));
        // Inside double quotes, each level a quote and a substitution, the commands the words
        // before it began are still read, up to there.
        let quoted = format!("rm \"x{}", "$(rm \"".repeat(MAX_DEPTH / 2));
        let (unread, programs) = scanned(&quoted);
        assert_eq!(
            unread.map(|span| span.start as usize),
            Some(quoted.len() - 1)
        );
        assert_eq!(programs.len(), MAX_DEPTH / 2 + 1);
        // Inside an unquoted here-document body, the scan stops where its substitution opens one
        // more.
        let body = format!("cat <<EOF\n{}rm b\nEOF\nrm c\n", "$(".repeat(MAX_DEPTH));
        let (unread, programs) = scanned(&body);
        assert_eq!(
            unread.map(|span| span.start as usize),
            Some("cat <<EOF\n".len() + 2 * MAX_DEPTH - 1)
        );
        assert_eq!(programs, ["cat"]);
        // Inside a `$((` read as a command substitution, which a flat reading bounds, the scan
        // stops there too, here in a group, which the flat reading, where a brace is part of
        // the expression, doesn't count, and no word it began runs past where it stopped.
        let prefix = "echo x$((true) ; { ";
        let bounded = format!(
            "{prefix}{}rm b{} ; }}\n)\nrm c\n",
            "$(".repeat(MAX_DEPTH - 1),
            ")".repeat(MAX_DEPTH - 1)
        );
        let opening = (prefix.len() + 2 * MAX_DEPTH - 3) as u64;
        assert_eq!(scanned(&bounded).0.map(|span| span.start), Some(opening));
        let tokens: Vec<Token> = scan(&bounded)
            .into_iter()
            .flat_map(|invocation| {
                std::iter::once(invocation.word).chain(invocation.tokens.into_iter().flatten())
            })
            .collect();
        assert!(tokens.iter().any(|token| token.text.starts_with("x$((")));
        assert!(
            tokens.iter().all(|token| token.span.end <= opening),
            "{tokens:?}"
        );
        // The flat reading that decides a `$((` counts the constructs open around it, so it
        // reaches the bound where the scan does: here exactly at it, inside the second
        // parenthesis, and the `$((` is a command substitution whose output is captured.
        let deepest = format!(
            "x=$(( {}rm a{} ) )\n",
            "( ".repeat(MAX_DEPTH - 2),
            " )".repeat(MAX_DEPTH - 2)
        );
        assert_eq!(scanned(&deepest).0, None);
        assert_eq!(removals(&deepest), [true]);
    }

    #[test]
    fn no_body_holds_bytes_past_where_the_scan_stopped() {
        let bodies_and_stop = |block: &str| {
            let span = ByteSpan {
                start: 0,
                end: block.len() as u64,
            };
            let scanned = bash_invocations(block.as_bytes(), span);
            let bodies: Vec<(u64, u64)> = scanned
                .invocations
                .into_iter()
                .flat_map(|invocation| invocation.heredocs)
                .map(|body| (body.start, body.end))
                .collect();
            (bodies, scanned.unread.map(|span| span.start))
        };
        // The body is the construct past the bound: the scan stops at its first byte, and the
        // command that opens it holds no body.
        let opener = format!(
            "{}cat <<E\n/review the repo\nE\n{}\n",
            "$(".repeat(MAX_DEPTH),
            ")".repeat(MAX_DEPTH)
        );
        let at = (2 * MAX_DEPTH + "cat <<E\n".len()) as u64;
        assert_eq!(bodies_and_stop(&opener), (Vec::new(), Some(at)));
        // The scan stops inside the body: the body ends there.
        let inside = format!("cat <<EOF\n{}rm b\nEOF\nrm c\n", "$(".repeat(MAX_DEPTH));
        let at = ("cat <<EOF\n".len() + 2 * MAX_DEPTH - 1) as u64;
        assert_eq!(
            bodies_and_stop(&inside),
            (vec![("cat <<EOF\n".len() as u64, at)], Some(at))
        );
    }

    /// The deepest `$(` nesting around `inner` the scan reads whole.
    fn deepest(inner: &str) -> usize {
        (0..=MAX_DEPTH)
            .rev()
            .find(|&levels| {
                let block = format!("{}{inner}{}\n", "$(".repeat(levels), ")".repeat(levels));
                scanned(&block).0.is_none()
            })
            .unwrap_or(0)
    }

    #[test]
    fn each_construct_and_quoted_stretch_counts_toward_the_bound() {
        for (inner, counts) in [
            ("rm a", 0),
            ("${a}", 0),
            ("[[ (a) ]]", 0),
            ("case a in (b) c;; esac", 0),
            ("while a; do b; done", 0),
            ("if a; then b; fi > c", 0),
            ("for a in b; { c; }", 1),
            ("cat <<\\E\n$(a)\nE\n", 0),
            ("'a'", 1),
            ("\"a\"", 1),
            ("$'a'", 1),
            ("`a`", 1),
            ("(a)", 1),
            ("{ a; }", 1),
            ("${ a; }", 1),
            ("${| a; }", 1),
            ("<(a)", 1),
            ("x=(a)", 1),
            ("cat <<E\na\nE\n", 1),
            ("\"${a}\"", 2),
            ("\"$(a)\"", 2),
            ("$((1))", 2),
            ("((1))", 2),
            ("cat <<E\n$(a)\nE\n", 2),
            ("\"${a:-'$(b)'}\"", 4),
        ] {
            assert_eq!(MAX_DEPTH - deepest(inner), counts, "{inner:?}");
        }
    }

    /// Every sequence of up to `length` tokens drawn from `words`.
    fn sequences(words: &[&str], length: usize) -> Vec<Vec<Token>> {
        let mut all: Vec<Vec<Token>> = vec![Vec::new()];
        let mut last = all.clone();
        for _ in 0..length {
            last = last
                .iter()
                .flat_map(|sequence| {
                    words.iter().map(move |word| {
                        let mut longer = sequence.clone();
                        longer.push(Token {
                            text: (*word).to_owned(),
                            span: ByteSpan { start: 0, end: 0 },
                        });
                        longer
                    })
                })
                .collect();
            all.extend(last.iter().cloned());
        }
        all
    }

    #[test]
    fn a_command_s_start_read_as_its_tokens_arrive_is_its_start_read_whole() {
        let words = [
            "!", "time", "-p", "--", "coproc", "NAME", "while", "{", "case", "x",
        ];
        for tokens in sequences(&words, 5) {
            let mut from = 0;
            for length in 1..=tokens.len() {
                let so_far = &tokens[..length];
                let (start, resume) = command_start_from(so_far, from, false);
                let whole = command_start_from(so_far, 0, false).0;
                let texts: Vec<&str> = so_far.iter().map(|t| t.text.as_str()).collect();
                assert_eq!(start, whole, "{texts:?} from {from}");
                assert!(resume >= from && resume <= start, "{texts:?}");
                from = resume;
            }
        }
    }

    /// What [`Prefix`] reads, read whole: whether the next word stands where Bash reads an
    /// assignment, whether the command word is a declaration builtin with no redirection after
    /// it, and whether any token is a redirection.
    fn read_whole(tokens: &[Token], mut words: bool) -> (bool, bool, bool) {
        let redirected = tokens.iter().any(|token| is_redirection(&token.text));
        let mut rest = tokens.iter();
        let mut position = true;
        let mut assignment = None;
        let mut declaration = false;
        while let Some(token) = rest.next() {
            if is_redirection(&token.text) {
                if is_bare_redirection(&token.text) && rest.next().is_none() {
                    assignment.get_or_insert(false);
                }
                position = !words;
            } else if assigns(&token.text) {
                words = true;
            } else {
                assignment.get_or_insert(false);
                declaration = DECLARATIONS.contains(&token.text.as_str())
                    && rest.all(|token| !is_redirection(&token.text));
                break;
            }
        }
        (assignment.unwrap_or(position), declaration, redirected)
    }

    #[test]
    fn assignments_and_redirections_read_as_tokens_arrive_are_those_read_whole() {
        let words = ["a=1", "b[0]=2", ">", "2>&1", "<<<", "out", "declare", "x"];
        for tokens in sequences(&words, 5) {
            for words in [false, true] {
                let mut prefix = Prefix::new(0, words);
                for length in 1..=tokens.len() {
                    let so_far = &tokens[..length];
                    prefix.read(so_far);
                    let texts: Vec<&str> = so_far.iter().map(|t| t.text.as_str()).collect();
                    assert_eq!(
                        (
                            prefix.reads_assignment(),
                            prefix.declares(so_far),
                            prefix.redirected
                        ),
                        read_whole(so_far, words),
                        "{texts:?} after {words}"
                    );
                }
            }
        }
    }

    #[test]
    fn a_word_read_a_byte_at_a_time_assigns_as_it_does_read_whole() {
        for word in [
            "", "a", "_a1", "1a", "a=", "a+=", "a+", "a++=", "a[", "a[1", "a[1]", "a[1]=",
            "a[1]+=", "a[1][2]=", "a[]]=", "a-b=", "=a", "a=b=c",
        ] {
            let state = word
                .bytes()
                .fold(WordState::Empty, |state, byte| state.after(byte));
            assert_eq!(state == WordState::Assigns, assigns(word), "{word:?}");
            let name = word.starts_with(|c: char| c == '_' || c.is_ascii_alphabetic())
                && word.bytes().all(name_byte);
            assert_eq!(state == WordState::Name, name, "{word:?}");
        }
    }

    #[test]
    fn a_redirection_read_a_byte_at_a_time_is_the_one_read_whole() {
        // Each operator after each descriptor, read a byte at a time, goes on with the operator to
        // its end, and its first byte opens a descriptor the scan follows exactly when the token
        // read whole redirects one of them.
        for prefix in [
            "", "1", "2", "3", "01", "12", "{fd}", "{a[1]}", "{a[$i]}", "&",
        ] {
            for (written, _, _) in OPERATORS {
                // `&` begins `&>`, whose `>>` the next byte reads.
                if prefix == "&" && written != ">" {
                    continue;
                }
                let token = format!("{prefix}{written}");
                let before = prefix.bytes().fold(Lead::Empty, Lead::after);
                let lead = token.bytes().fold(Lead::Empty, Lead::after);
                let expected = if prefix == "&" { "&>" } else { written };
                assert_eq!(lead, Lead::Operator(expected), "{token:?}");
                assert!(is_bare_redirection(&token), "{token:?}");
                let first = written.as_bytes()[0];
                let read = redirection(&token);
                let named = prefix.starts_with('{');
                let operator = if named { written } else { token.as_str() };
                assert_eq!(after_named_descriptor(&token), operator, "{token:?}");
                let opens = !named
                    && read.is_some_and(|read| {
                        read.both || read.fd.is_some_and(|fd| fd < TRACKED as u32)
                    });
                assert_eq!(before.opens_tracked(first), opens, "{token:?}");
                assert!(!before.ends_before(first), "{token:?}");
            }
        }
        for word in [
            "a", "x2", "{", "{1}", "{a[]}", "{a[1]", "{a[1]x}", "\"a\"", "$(a)", ">a", "2>&1",
            ">>>",
        ] {
            let lead = word.bytes().fold(Lead::Empty, Lead::after);
            assert!(lead.ends_before(b'>'), "{word:?}");
        }
    }

    /// Each command's program with the program of the command its pipe feeds, as written.
    fn readers(block: &str) -> Vec<(String, Option<String>)> {
        scan(block)
            .into_iter()
            .map(|invocation| {
                let reader = invocation
                    .pipe_reader
                    .as_ref()
                    .and_then(|words| words.first().cloned());
                (invocation.program, reader)
            })
            .collect()
    }

    #[test]
    fn a_pipe_feeds_the_next_command_at_its_own_level() {
        let found = readers(
            "printf a | curl -H @- \"$(printf b | tr a b)\" u\n\
             printf c |\n  # the header\n  command curl -K -\n\
             printf d | { curl -K -; }\n\
             ( printf e | curl -K - )\n\
             printf f || curl x\n",
        );
        assert_eq!(
            found,
            [
                ("printf".to_owned(), Some("curl".to_owned())),
                ("curl".to_owned(), None),
                ("printf".to_owned(), Some("tr".to_owned())),
                ("tr".to_owned(), None),
                ("printf".to_owned(), Some("command".to_owned())),
                ("command".to_owned(), None),
                ("printf".to_owned(), None),
                ("curl".to_owned(), None),
                ("printf".to_owned(), Some("curl".to_owned())),
                ("curl".to_owned(), None),
                ("printf".to_owned(), None),
                ("curl".to_owned(), None),
            ]
        );
    }

    #[test]
    fn a_command_that_sends_its_output_elsewhere_first_feeds_no_pipe() {
        let found = readers(
            "printf a >&2 | curl -K -\nprintf b > f | curl -K -\nprintf c 2>&1 | curl -K -\nprintf d >/dev/stdout | curl -K -\n",
        );
        let readers: Vec<Option<&str>> = found
            .iter()
            .filter(|(program, _)| program == "printf")
            .map(|(_, reader)| reader.as_deref())
            .collect();
        assert_eq!(readers, [None, None, Some("curl"), Some("curl")]);
    }

    #[test]
    fn a_truncating_write_names_its_target_and_an_append_does_not() {
        let found: Vec<Vec<String>> = scan(
            "cat > \"$TMPDIR/p\" <<'E'\nx\nE\nprintf a >>q 2>r &>s &>>t {fd}>u >|v <>w 1>&2\n>x printf b\n",
        )
        .iter()
        .map(|invocation| {
            truncating_writes(invocation)
                .into_iter()
                .map(|(_, target)| target)
                .collect()
        })
        .collect();
        assert_eq!(
            found,
            [
                vec!["\"$TMPDIR/p\"".to_owned()],
                ["r", "s", "u", "v"].map(str::to_owned).to_vec(),
                vec!["x".to_owned()],
            ]
        );
    }
}
