# Static advisories

What the review shows about a command's executable text beside the text itself: the remote hosts it names, the files it moves or deletes, literals that look like credentials, and the secret variables it prints. [advisories.json](advisories.json) is the registry every rule below reads its programs, flags, patterns and bounds from; this document states what the registry can't.

## What an advisory is, and isn't

An advisory is an observation about the author's text, read without running it. It is found by patterns over that text, so it is wrong in both directions:

- **It misses things.** A host, a deletion or a credential reached through a variable, a function, an alias, a program the registry doesn't name, a script the command calls, or text the command builds or downloads at run time is not found. An empty list says nothing about what the command does.
- **It flags harmless text.** A URL in a comment or a message, a word like `rm` quoted as data, or a value shaped like a token is still reported.

So an advisory is never a verdict. It grants and denies nothing, changes no state, gate, policy floor or approval, and the review presents the list as notes on the author's text, never as a finding that the command is or isn't safe (`ARCHITECTURE.md` §4.8, [core-screens.md](../design/core-screens.md#review)). A person approves a command by reading it, and the notes point at places worth reading.

## Input

The analysis takes a file the [parser](parsing.md) accepts as valid and reads its bytes and nothing else: no process, file system, catalogue, profile or keychain. Two parts of the file are read:

- **The Run text.** For a `bash` block, the block's content lines, comments and here-document bodies included. For an `argv` block, each literal element's text; a parameter reference holds no text.
- **The `env` text.** The frontmatter bytes of the `env` member's value, when the file has one.

The same bytes give the same advisories, in the same order, on every Mac.

## Commands

The rules about programs read the Run block's commands as `check` finds agent CLI invocations: an `argv` block is one command, and a `bash` block is split into commands by steps 1 to 5 of [checks.md](../environment/checks.md#detecting-an-agent-cli-invocation), with the tokens of each command after its command word. The split reads a block up to [the scan's bound](../environment/checks.md#the-scans-bound): where it stops, the rules about programs read no command after that point, and the `nesting_too_deep` warning the review shows among the file's warnings says where. The URLs and credential-looking literals in the Run text are still found there, since they are read from the text, not from commands.

- **Wrappers.** While a command's program is in `wrappers`, the next token that is not an option (it begins with `-`), an assignment (`NAME=value`) or a redirection with its target, as **Operands** below defines one, becomes the command word, so `sudo rm`, `xargs -n1 rm`, `xargs < list rm` and `exec rm` are `rm`. `time` is a wrapper where Bash reads it as a program, after an assignment or a redirection, as in `X=1 time rm`; at the start of a command it is the reserved word the split skips. `command` with an option that holds `v` or `V`, such as `command -v rm`, describes a command and runs none, so it has no command word. An option's value after a wrapper is not recognized, so `nice -n 10 rm` is missed.
- **Program.** A command word's program is the part after its last `/`, with a pair of quotes that wraps it whole removed.
- **Operands.** A command's operands are its tokens after the command word that are not options, and not a redirection: a token that begins with `>` or `<`, or contains `>` or `<` after only digits, `&`, or a `{NAME}` or `{NAME[subscript]}` with a subscript that isn't empty, which receives a new descriptor, and the token after one that is only its operator, with any descriptor number, `{NAME}` or `{NAME[subscript]}` before it, such as `>`, `2>`, `{fd}>`, `<<<` or `<<-`. A redirection that names its own target, such as `2>&1` or `>&-`, takes no token after it. Each is written as it stands in the file, and an `argv` parameter reference is written as its name in angle brackets, `<name>`.
- **Leading operands** are the operands before the command's first option.

## Kinds

Every advisory has a `kind` from the registry's `kinds`, a `detail` that says which rule found it, a `subject` and a span in the file.

### `remote_host`

A host the text names for a connection. Its `subject` is the host as written, and a host in `loopback` is never reported.

- **A URL.** In the Run text and the `env` text, a scheme (a letter, then letters, digits, `+`, `.` or `-`) followed by `://`, when the scheme, compared without case, isn't in `url_schemes_excluded`, and the character before the scheme isn't one a scheme could hold. The URL runs until whitespace or one of ``"'`<>|;(){}\``. Its authority is the part after `//` up to the first `/`, `?` or `#`; the host is the authority after its last `@`, without a `:port`, and a host in brackets keeps them. `detail` is `url`, and the span is the whole URL. A URL whose host is empty is not reported.
- **The first operand of a remote shell.** For a program in `first_operand`, its first operand, skipping the token after each option in that entry's `options_with_value`. The host is the operand after its last `@`, up to its first `:`. `detail` is the program, and the span is the operand's token. An operand that holds `://` is a URL and reported once, as one.
- **A `host:path` operand.** For a program in `host_path_operands`, each operand, with a pair of wrapping quotes removed, that holds a `:` with no `/` before it and no `://`. The host is the part before that `:`, after its last `@`. `detail` is the program, and the span is the operand's token.

### `file_move` and `file_delete`

A command that moves or deletes files. The span runs from its command word to the end of its last token, and `subject` joins the operands the rule names with one space, or is null when there are none.

- **A program** in the kind's `programs`: `detail` is the program, and `subject` is the command's operands.
- **A flag** in the kind's `flags`: the program matches and a token equals `flag`, or begins with it when `prefix` is true. `detail` is the program and the flag, joined by one space, such as `rsync --delete`, and `subject` is the command's `operands` or `leading_operands`, as the entry says.
- **A subcommand** in the kind's `subcommands`: the program matches and its first operand equals `subcommand`. `detail` is the program and the subcommand joined by one space, and `subject` is null.

### `credential_literal`

A literal in the Run text or the `env` text that looks like a credential. **Its `subject` is always null**: an advisory reports where a credential-looking literal is and which pattern matched it, never its value, and nothing that carries an advisory, such as a response, a view or a log line, may carry the matched text instead. Its span covers the literal itself. The details, in the registry's `details` order:

| `detail` | What matches |
|---|---|
| `private_key` | `-----BEGIN `, then capital letters, digits and spaces, then `PRIVATE KEY-----`, on one line |
| `url_password` | The password in a URL's authority, `scheme://user:password@host`: the part of the userinfo after its first `:`, when it is not empty and doesn't begin with `$`. The scheme may be any, `url_schemes_excluded` included |
| a `prefixed_tokens` entry's `detail` | One of its `prefixes`, not preceded by a letter, digit, `_` or `-`, then a run of its `alphabet` whose length is at least `min_length` and at most `max_length` when that isn't null, not followed by another character of the alphabet |
| `jwt` | Three runs of letters, digits, `_` and `-`, joined by `.`, the first beginning `eyJ` and each at least `jwt_min_part_length` long, not preceded by a letter, digit, `_` or `-` |
| `bearer_token` | `bearer`, compared without case and not preceded by a letter or digit, then spaces, then at least `bearer_min_length` characters from letters, digits and `._~+/=-`, not beginning with `$`; the span is the token |
| `named_assignment` | A value given to a name that ends in one of `assignment_names` (below); the span is the value without its quotes |

The alphabets are `upper_digit` (`A` to `Z`, `0` to `9`), `alnum` (letters and digits), `alnum_underscore`, `alnum_dash` and `alnum_dash_underscore` (letters and digits with `_`, `-` or both).

**A named assignment.** A name is a run of letters, digits, `_` and `-`, not preceded by one of those. Compared without case and with each `-` read as `_`, it matches when it equals one of `assignment_names` or ends with `_` and one of them, so `DB_PASSWORD`, `--api-token` and `password` match and `mypassword` and `max_tokens` don't. After the name, and a quote that closes it when one does, come optional spaces, `=` or a single `:`, and optional spaces. The value is then either the text inside a pair of quotes on the same line, or the text up to whitespace or one of `;&|)}],"'`. It is reported when it is at least `assignment_min_length` characters long, doesn't begin with `$`, `<`, `{` or `%`, isn't only digits, and isn't one of `assignment_ignored_values` compared without case. A value read from a variable, such as `TOKEN="$OC_TOKEN"`, is not a literal and is not reported, and neither is the slot a secret reference names in the `env` text, `NAME: {secret: slot}`: the name `secret` there gives a slot's name, never a value.

Where two credential matches overlap, the one whose `detail` comes first in `details` is kept and the other dropped, and between two with the same `detail` the earlier one is kept. So `TOKEN=ghp_…` is one `github_token`.

### `secret_print`

A `bash` Run block command that hands a secret variable to a program that writes its arguments out, so the value reaches the run's output. The file's `env` binds a name to a secret slot, `NAME: {secret: slot}`, and a command whose program is in `secret_print.programs` has a token that refers to that name: `$NAME`, or `${NAME` followed by any character. A name is read whole, so `$NAME_2` doesn't refer to `NAME`, and `${#NAME}` refers to nothing. A token's quoting is read this way: a reference inside a single-quoted or `$'...'` stretch, each ending where [checks.md](../environment/checks.md#detecting-an-agent-cli-invocation) says, or after a backslash is no reference; a double-quoted stretch refers as unquoted text does, a command substitution inside it included, so `"$(printf %s '$NAME')"` is reported though Bash expands nothing there; and `$$` is the shell's process ID, so `$$NAME` refers to nothing. `detail` is the program, `subject` joins the names the command refers to, each once in the order of their first reference, with one space, and the span runs from the command word to the end of its last token, as for `file_delete`. The value is never in the file, so an advisory carries the variable's name and nothing more.

**A pipe into a program that reads it.** A command whose standard output goes into the pipe after it hands the value to the next command's standard input instead of writing it out, when that command's program, past the wrappers above, is in `secret_print.pipe_readers`: such a command is not reported, so `printf 'Authorization: Bearer %s\n' "$KEY" | curl -H @- …` and `printf 'header = "Authorization: Bearer %s"\n' "$KEY" | curl --config - …` give no note. The next command is the one Bash runs on the other end of that pipe, as the split of [checks.md](../environment/checks.md#detecting-an-agent-cli-invocation) reads commands, a newline or a comment after the `|` included; a command inside a substitution among its words is not it. The pipe takes standard output first and the command's own redirections then apply in order, as in [checks.md](../environment/checks.md#captured-output), so `printf '%s' "$KEY" >&2 | curl …` and `printf '%s' "$KEY" > file | curl …` write the value elsewhere and are reported.

Otherwise the rule reads the text, not where the bytes go: `printf '%s' "$KEY" | tool` for a `tool` outside `pipe_readers`, `printf '%s' "$KEY" | cat`, which writes it out, and `echo "$KEY" > file` are reported as `echo "$KEY"` is, and the reader sees the pipe or the redirection beside the note. A command inside a group or a compound command whose output is piped, `{ printf '%s' "$KEY"; } | curl -H @- …`, and one piped into a group, `printf '%s' "$KEY" | { curl -H @- …; }`, are reported too, though each hands the value on as the bare pipe does. It doesn't see:

- a name handed rather than a value, such as `-pass env:NAME`, which is how a program reads a secret without printing it;
- `$NAME` in an `argv` block, where no shell expands it, or in a here-document body outside the commands of its substitutions, since the body is a command's standard input, not its arguments;
- a copy through another variable, `copy="$NAME"; echo "$copy"`, a value the command transforms before writing it, a program not in `programs`, such as `curl` sending the value in a header, and the tracing `set -x` writes;
- what a program in `pipe_readers` does with what it reads, such as `curl --verbose` writing the request's headers to standard error, or a server that echoes them back;
- a variable a profile or the baseline sets, since only the file's `env` says which names are secrets.

The runtime replaces a known secret value in captured output with a marker, and that changes nothing here: redaction recognizes the value as it is, not a value the command changed first (`ARCHITECTURE.md` §8.5), and the note is about what the author's text writes.

## Order

Advisories are ordered by the start of their span, then by `kinds` order, then by the end of their span, then by `detail`. Two advisories with the same kind, detail and span are one. An `argv` element's advisories carry the element's span, whatever part of its text matched.

## How the protocol carries them

`command.show` returns them as `advisories`, each with its span located in the command's source, up to the review's bound on how many of each kind it carries and how long a subject, saying what the bound left out ([operations.md](../protocol/operations.md#commandshow)). A file that isn't valid has none.

## Fixtures

`fixtures/advisories.json` holds one case for each rule, the boundaries the rules draw (a loopback host, a value read from a variable, a slot a secret reference names, a quoted command word, a command after a here-string or a shift, after a reserved word, a redirection or an assignment, a subscript in those positions, a coprocess's name and a brace inside a word after `coproc`, a wrapper that describes a command, the commands of a `${ command; }` substitution, the commands of substitutions inside double quotes and of backticks, the command around an unquoted substitution, which is handed what the substitution prints, the commands of the substitutions in an unquoted here-document body and the text of a quoted one, the commands after a `$'...'` inside a double-quoted `${...}` and after a backtick that ends a here-document body, the words of an array assignment's list, the commands past the scan's bound, quoting around a reference, overlapping matches, a secret handed by name, a secret piped into a program in `pipe_readers` and into others, a name that only contains a secret's), and cases that show a false positive and a false negative, so both directions are part of the contract. `input` is a whole command file as `text`, and `advisories` lists what it gives, in order, each with `kind`, `detail`, `subject` and `span` as byte offsets `start` and `end` into the input. Every credential in them is a fake made for the case.
