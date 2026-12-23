# The result file

A command reports what it did by writing one JSON document to the path in `OC_RESULT`. Three versions are accepted: [result.schema.json](result.schema.json) is the shape of version 1, [result-2.schema.json](result-2.schema.json) the shape of version 2, which adds `links`, and [result-3.schema.json](result-3.schema.json) the shape of version 3, which adds `outputs`. This document states where the path is, how the bytes are read, what each kind of fault reports, how a deliverable path resolves, how a link is checked, shown and opened, and how outputs are checked. Every rule here applies to every version unless it names one.

Nothing in the file is a fact Overcoil observed. Every member is the routine's own statement ([README.md](README.md#claims)).

## Where it is written

- `OC_RESULT` is `<support>/runs/<run id>/result.json`, inside the run's private directory ([run-directories.md](run-directories.md)). `<support>` is Overcoil's application-support directory, resolved as the `protocol` area's [transport.md](../protocol/transport.md#endpoints) defines.
- The runtime creates the run directory and puts no file at the result path, so a file that was never written and an empty file are different things.
- Writing is the command's business: it may write the path once, rewrite it as often as it likes, or never write it at all.

## Reading it

The runtime reads the path exactly once per run, after the process has exited and its process group has been reaped, and never while the command is running.

- **Only the bytes present at that read count.** A rewrite before the read replaces what came before; a write after it, by a process that escaped supervision, is never read.
- **No regular file, no result.** The runtime opens the path without following symbolic links and requires a regular file. A symbolic link, a directory or anything else at the path is read as absent, so a command can't point the runtime at another file.
- **Redaction.** Known secret and sensitive values are redacted from the file's strings, member names included, before any stage below reads them, so neither the stored result nor a diagnostic's `field` can carry one. It is the same best-effort redaction output gets (`ARCHITECTURE.md` §8.5), with one marker for each covered run. Redaction changes characters inside strings, so a redacted result still has its shape.

## Stages and diagnostics

Reading runs in stages. A stage that reports an error stops the rest, so a file never reports a fault a failed stage made unknowable. [diagnostic.schema.json](diagnostic.schema.json) is the diagnostic shape, and [diagnostic-2.schema.json](diagnostic-2.schema.json) adds the Outputs stage's codes; `field` is a JSON Pointer into the document, and null when the fault is the file itself. The Deliverables, Links and Outputs stages refuse members on their own, so each of them runs whatever the one before it reported.

| Stage | Rule | Code |
|---|---|---|
| Presence | A required result is absent. Absent is normal for a command with no saved examples: `result_file` is `missing`, with no diagnostic. It is an error for a command that has at least one saved example case, for a command that declares `outputs`, and for any verification or verifier run. | `result_missing` |
| Size | The file is at most 1,048,576 bytes. The runtime reads at most one byte past the limit to decide. | `result_too_large` |
| Encoding | The bytes are UTF-8 with no byte-order mark. | `result_encoding_invalid` |
| Document | The text is RFC 8259 JSON holding a single object, with no duplicate member name at any depth and no unpaired surrogate escape. | `result_json_invalid` |
| Document | Nesting is at most 64 levels, counting the top-level object as one. The diagnostic's `field` is the top-level member that holds the too-deep container. | `result_depth_exceeded` |
| Document | Every number is an integer from -9,007,199,254,740,991 to 9,007,199,254,740,991. `1.0` and `1e2` are not integers. The rule covers unknown members too, because a client receives version 1 documents over a transport that carries no fractional numbers. Each such number is one diagnostic at its own pointer. | `result_number_unsupported` |
| Version | `overcoil_result` is present, and its value is 1, 2 or 3. | `result_version_missing`, `result_version_unsupported` |
| Shape | The document satisfies the schema of its version: [result.schema.json](result.schema.json) for 1, [result-2.schema.json](result-2.schema.json) for 2, [result-3.schema.json](result-3.schema.json) for 3. Each kind of schema failure maps to one code: a required member absent, a member of the wrong type, a string or array outside its bounds, and a `status` outside its values. | `result_field_missing`, `result_field_type`, `result_value_length`, `result_item_count`, `result_value_not_allowed` |
| Shape | A member the file's version doesn't define, at any depth, is dropped before the schema applies, and the file stays valid. So `links` in a version 1 file, and `outputs` in a version 1 or 2 file, are dropped with this warning. | `result_field_unknown`, a warning |
| Deliverables | Each `path` resolves as [below](#deliverable-paths), with the diagnostic at `/deliverables/<index>/path`. A deliverable that doesn't resolve is unusable on its own; the file stays valid. A path holding U+0000 reaches this stage rather than failing the Shape stage. | `deliverable_path_invalid`, `deliverable_outside_run`, `deliverable_protected`, `deliverable_unresolved` |
| Links | Versions 2 and 3. Each link's `url` has the form [below](#links), with the diagnostic at `/links/<index>/url`, the link's index in the file as written. A link that fails is refused on its own: it is removed from the normalized result, and the file stays valid. | `link_url_invalid` |
| Outputs | The outputs the command declares are present and pass the rules [below](#outputs), or the command declares none. Outputs that fail are refused on their own: the normalized result holds `outputs` null, and the file stays valid. | `outputs_missing`, `outputs_redacted`, `outputs_invalid`, `outputs_undeclared` |

Within a stage, diagnostics come in the order of the members they name, as the file writes them, and a missing member is ordered as though it came last in the object that should hold it.

A file that passes every stage is **valid**, and a reader returns the `$defs/normalized` of the file's version: absent members replaced by their schema defaults, unknown members dropped, in versions 2 and 3 refused links removed, and in version 3 `outputs` null unless the Outputs stage accepted them. A version 1 file normalizes to version 1, with no `links` member, and a version 2 file to version 2, with no `outputs` member; nothing converts one version into another. A file that reports an error in any stage before Deliverables is **invalid**, and there is no result to return.

## Deliverable paths

A deliverable names a file the routine says it produced. Resolution is the engine's, and it never trusts the string.

1. A path holding U+0000, or ending in `/`, is `deliverable_path_invalid`. Nothing is expanded: `~`, `$HOME` and `*` are literal characters.
2. A path that doesn't begin with `/` is relative to the run's artifact directory. Any other path is absolute.
3. The path is normalized lexically: `.` segments and empty segments are dropped, and each `..` removes the segment before it. A leading `..` that has nothing to remove is `deliverable_outside_run`.
4. A relative path must stay inside the artifact directory after normalization. An absolute path must lie strictly inside one [registered output folder](../storage/output-folders.md#deliverables) at result admission. A path outside that set is `deliverable_outside_run`. Use the same rule on verification and flow results. A later addition cannot repair an earlier refusal. A later removal preserves accepted results and their links subject to the original identity and live checks below.
5. When the runtime's Full Disk Access check for the reading did not find the grant, a path, or the directory it must stay in, that the `environment` area places in a protected location is `deliverable_protected`, a warning, and nothing at it or inside the location is read ([baseline.md](../environment/baseline.md#protected-locations)). Placing follows links only up to a protected location, so a link in the artifact directory that leads into one is caught here.
6. The runtime then resolves the real path, following symbolic links, and checks by file identity that the file is still inside the same directory. A link, mount or rename that leads out is `deliverable_outside_run`. The check runs when the deliverable is resolved and again each time a surface opens it, because the file system can change in between: a deliverable in the artifact directory is opened as the admitted artifact of its path, which `artifact.read` re-checks before any byte is read ([run-directories.md](run-directories.md#what-an-artifact-carries)), and one that admission did not keep is not opened.
7. A resolved path with no file at it is `deliverable_unresolved`, a warning: the routine claimed a deliverable the engine can't find.

Resolving a deliverable neither copies nor protects the file. A path inside a registered output folder points at the person's own file, which anything on the Mac can change or delete.

## Links

A link names a web page the routine points the person at, such as a pull request it opened. Its `label` and `url` are the routine's statements, like everything else in the file: the engine checks that the URL has the form below and nothing more. It never fetches the page, resolves the host or learns what is behind it, and a link that passes is not a safe, verified or working page.

**The form.** A `url` passes when the whole string matches `url` in this grammar, written in RFC 5234 ABNF, whose literal strings are case-insensitive unless written `%s"..."`. Every character is ASCII, so the string's length in characters is its length in bytes.

```text
url         = %s"https://" host [ ":" port ] [ path ] [ "?" query ] [ "#" fragment ]
host        = label *( "." label )
label       = alphanum [ *61( alphanum / "-" ) alphanum ]
alphanum    = ALPHA / DIGIT
port        = %x31-39 *4DIGIT
path        = "/" *( pchar / "/" )
query       = *( pchar / "/" / "?" )
fragment    = *( pchar / "/" / "?" )
pchar       = unreserved / pct-encoded / sub-delims / ":" / "@"
unreserved  = ALPHA / DIGIT / "-" / "." / "_" / "~"
pct-encoded = "%" HEXDIG HEXDIG
sub-delims  = "!" / "$" / "&" / "'" / "(" / ")" / "*" / "+" / "," / ";" / "="
```

Two rules the grammar can't state: `host` is at most 253 characters, and `port`, when present, is at most 65535. Everything else is refused with `link_url_invalid`. What that refuses, on purpose:

- **Every scheme but `https`**, written in lowercase: `http`, `file`, `javascript`, `data`, a custom application scheme, `HTTPS://` and a URL with no scheme at all.
- **Credentials before the host,** such as `https://github.com@example.org/`, which reads as one site and opens another.
- **Anything outside printable ASCII:** spaces, control characters, and letters outside ASCII in the host or anywhere else. An internationalized host is written in its ASCII form (`xn--...`), and other characters are percent-encoded.
- **A host that isn't a plain name:** an empty host, an empty label such as a trailing dot, a label starting or ending with `-`, and a bracketed IPv6 address. A dotted IPv4 address matches the grammar and passes.
- **A malformed percent sign** not followed by two hexadecimal digits.

The URL is stored and returned exactly as written. Nothing is decoded, lowercased or otherwise rewritten.

**Redaction reaches links too.** A URL that held a known secret or sensitive value reads with the marker `[redacted]` in its place ([envelopes.md](../protocol/envelopes.md#output-data)), whose brackets the grammar refuses, so a link that carried such a value is refused rather than offered with the value masked. A label is redacted the same way and shown with the marker. Redaction is best effort, as everywhere: a value the routine encoded first isn't recognized.

**The order.** Links keep the order the file writes them, and a duplicate is kept.

### Showing and opening links

Every surface that shows a link shows one the normalized result holds, and holds to these rules. How a link looks and the words around it belong to the design area: the run result and the menu bar extra show them ([core-screens.md](../design/core-screens.md#run-result)), as link buttons ([visual-system.md](../design/visual-system.md#link-buttons)).

- **The routine's, never Overcoil's.** A link is shown as something the routine reported, beside its other routine-reported members and apart from the engine's facts ([README.md](README.md#claims)). Nothing calls it checked, verified or safe.
- **The label is inert text.** It is shown as plain text, never as markup, with no image, icon or preview drawn from the page.
- **The host is visible.** The host of the URL, as written, is shown with the label, so a label can't pass for another site; the whole URL is available to the person, and to assistive technologies, without opening it.
- **Only the person opens a link.** Opening is an explicit action of the person on that one link. No surface opens a link on its own: not when a run ends, not from a notification, and not when a result is shown. A notification never carries a link the routine reported, and clicking one opens a view in Overcoil, never the link.
- **The operating system opens it.** The app checks the URL against the form above once more, refuses it if it fails, and otherwise hands the exact string to the operating system, which chooses the application that opens it. Overcoil never fetches, follows or previews a link itself, and passes it no credential, cookie or header.
- **The CLI and MCP carry links as data.** They return them inside the result, as the protocol's `result.get` does, and open nothing.

## Outputs

A version 2 command may declare `outputs`, a value schema for the typed values its result file reports ([runners.md](../format/runners.md#what-the-members-mean)). A flow reads them, and nothing else in a result file, through its bindings, conditions and polls ([flows.md](../format/flows.md#bindings)), so the engine checks them before anything can read them. Version 3 is the version that carries them: a command that declares `outputs` writes version 3, since a version 1 or 2 file drops an `outputs` member as unknown.

The Outputs stage reads the file after redaction, as every stage does, and applies these rules in order. The first that fails is the only one reported.

| Rule | Code | `field` |
|---|---|---|
| The command declares `outputs`, and the file holds them: a version 3 file whose `outputs` is present and not null. A file whose `status` is `failed` owes none, so it gets no diagnostic for holding none, and its task outcome is `failed` as the routine stated | `outputs_missing` | `/outputs` |
| Redaction changed nothing inside `outputs`: no string and no member name in it held a known secret or sensitive value | `outputs_redacted` | The first string redaction changed, or the member whose name it changed, in the order the file writes them |
| The value is valid against the declared schema ([value-schemas.md](../format/value-schemas.md#validating-a-value)) | `outputs_invalid` | The first value that breaks the schema, in the order the file writes members, with a required member that is absent at the pointer it would have, after every member present in its object |
| The command declares no `outputs`, and the file's `outputs` is absent or null | `outputs_undeclared`, a warning | `/outputs` |

- **A refusal keeps the rest.** The first three are errors that refuse the outputs alone: the normalized result holds `outputs` null, the routine's `status`, `summary`, `deliverables`, `checks`, `findings` and `links` stand as written, and the run's task outcome is `failed` ([below](#what-a-client-sees)). Undeclared outputs are dropped the same way, with a warning, and change no outcome.
- **Why redaction refuses.** A masked value would bind into a later step as the marker's text, so outputs that carried a known value are refused rather than passed on masked. Redaction is best effort: a value the routine encoded first isn't recognized, and outputs that pass make no claim that they hold no secret.
- **Accepted outputs** are the normalized result's `outputs` of a valid file whose Outputs stage reported no error. Members the schema doesn't declare are kept, as [value-schemas.md](../format/value-schemas.md#keywords) allows. Accepted outputs are the only outputs a flow can read, whatever state the run ended in, once its result was read: a run that failed can still report outputs a later step reads under `on_failure: continue`. A run whose result was never read, because its process never started or its outcome is unknown, has none.

## Flagged findings

A valid result **flags findings** when its normalized `findings` is anything but null, an empty array or an empty object: a string, a number, a boolean, or an array or object with at least one member. Flagging is what makes a run's findings an attention item and, when [enabled](../policy/decisions.md#notifications), a notification (`ARCHITECTURE.md` §9.5, [core-screens.md](../design/core-screens.md#notifications)); what the findings say is the routine's claim, which Overcoil repeats and never interprets. An invalid or missing result file flags nothing, and neither does a result whose stored copy retention has removed.

## What a client sees

The `protocol` area's `result.get` and its `run.ended` event carry both outcomes of every run.

- `process_outcome` is engine-observed: exit code, signal, spawn failure, duration and the truncation of each stream.
- `task_outcome.result_file` is `valid`, `invalid` or `missing`, and `task_outcome.status` is the valid file's `status`, or null when there is none. The two together let a surface say "process succeeded, task incomplete" without inventing either half.
- **Outputs not accepted fail the task.** For a run of a command that declares `outputs`, `task_outcome.status` is `failed` whenever the run has no accepted outputs: the file was missing or invalid, or the Outputs stage refused them (`ARCHITECTURE.md` §7.1). The normalized result keeps the routine's own `status`, so a surface shows both what the routine reported and that the engine refused its outputs, which `task_outcome.outputs_accepted` states ([operations.md](../protocol/operations.md#resultget)), and the diagnostic says why.
- `result` is the normalized result of the file's version, or null. A client tells the versions apart by `overcoil_result`: versions 2 and 3 have `links`, and only version 3 has `outputs`.
- `result_diagnostics` carries every diagnostic this area produced for the run: the result file's, and the artifact directory's ([run-directories.md](run-directories.md#admitting-artifacts)).

A run whose process never started has no task outcome at all: `task_outcome` is null and nothing is read at the path. Its `process_outcome` is null too, unless the runtime tried to spawn it and the spawn failed, when the process outcome carries `spawn_error`.
