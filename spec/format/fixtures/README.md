# Format fixtures

Conformance cases for the command file format, versions 1 and 2. The manifests and input forms follow [spec/README.md](../../README.md#fixtures), and every case has a `name`, a `covers` naming the rule or code it proves, and an `input`.

## Manifests

**`valid.json`:** files with no errors. A test parses the input and expects no error. It compares the warnings and notes, serializes the canonical form and compares it byte for byte with `canonical`, and compares the three hashes.

| Member | Expected |
|---|---|
| `revision` | The full-file revision of the input |
| `canonical` | The canonical form, as a JSON string holding its exact text |
| `executable_digest` | The SHA-256 of `canonical`'s UTF-8 bytes |
| `schema_digest` | The SHA-256 of the schema form drawn from `canonical` ([digests.md](../digests.md#parameter-schema-digest)) |
| `diagnostics` | The file's warnings and notes, in order |

**`invalid.json`:** files with at least one error. `revision` is the input's full-file revision, and `diagnostics` lists every diagnostic in order, shaped by [diagnostic.schema.json](../diagnostic.schema.json) without `message`. A test compares them member by member.

**`revisions.json`:** edits that do or don't change the executable digest and the parameter-schema digest. `bases` maps a name to a base file's `input`, `revision`, `canonical`, `executable_digest` and `schema_digest`. Each case names its base in `before`, edits that base in `input`, and gives `revision`, `executable_digest`, `schema_digest`, `executable_digest_changed` and `schema_digest_changed`, plus `canonical` when the executable digest changed. Every base and case input is a valid file.

**`examples-folder.json`:** `input` is a command file name as `text`, and `folder` is its saved examples folder name, or null when it has none.

**`timing-edits.json`:** one schedule entry's `timing` rewritten as `decision.set_schedule_timing` writes it ([decisions.md](../../policy/decisions.md#decisionset_schedule_timing)). Each case has a valid `input`, `position`, the entry's place in the file's `schedule` from 0, `timing`, the new timing in [schedule.schema.json](../../scheduling/schedule.schema.json)'s shape, and `output`, the written file in an input form. A test writes the timing into the input and compares the bytes with `output`'s, then checks that the output is valid and its entry at `position` holds `timing`.

**`advisories.json`:** each `input` is a valid command file as `text`, and `advisories` is every static advisory it gives, in order, with `kind`, `detail`, `subject` and `span` as byte offsets into the input ([advisories.md](../advisories.md#fixtures)). Every credential-looking literal in it is a fake.

**Version 2.** Version 2's cases are in manifests of their own, named with `-2`, so an implementation of version 1 alone checks itself against the version 1 manifests, in which no version 2 file is valid. An implementation of version 2 loads both sets.

- **`valid-2.json`, `invalid-2.json` and `revisions-2.json`** have the members of `valid.json`, `invalid.json` and `revisions.json`, judged by version 2's rules: the canonical form is version 2's, written by RFC 8785 ([digests.md](../digests.md#canonical-form-version-2)), and diagnostics are shaped by [diagnostic-2.schema.json](../diagnostic-2.schema.json).
- **`composition-2.json`:** flows checked against the commands they name ([composition.md](../composition.md)). A case has `files`, a list of inputs in place of `input`, every one a valid file: the first is the flow under check and the rest are the commands the catalogue holds, of either version. `diagnostics` lists every composition diagnostic of the first file, in order, with spans into it. A test runs the first six stages over every file, expects no error, and compares the composition diagnostics only.

**`adoption.json`:** commands that wrap an existing script, each `input` creation content that adoption gives an `id`, and `inputs` the parameter values a run binds. A case with `command_line` calls the script where it stands: its `argv` block, bound with `inputs`, expands to exactly that command line. A case with `original` embeds that script: the Run block ends with it after its `#!` line, byte for byte, and run as a `bash` block runs, with no positional arguments and `inputs` only as `OC_` variables, it prints `stdout`, as the original does run with `arguments` after its path and `environment` set.


## Stored files

| Kind | Files in `files/` |
|---|---|
| Bases for edits | `base.md`, `weekly-report.md`, `database-reset.md` |
| Worked examples | `plan-example-argv.md`, `plan-example-bash.md`, `every-parameter-type.md`, `agent-cli.md`, `database-reset.md` |
| Adopted scripts | `adopt-backup-name.sh`, the script as the person has it, with `adopt-backup-name.md`, which embeds it; `adopt-disk-report.md`, which calls a script it does not hold |
| Version 2 bases for edits | `base-2.md`, a work command with outputs, and `base-flow.md`, a two-step flow over it and `base.md` |
| Version 2 worked examples | `typed-command.md`, `service-command.md`, `flow-tidy.md`, `flow-scope.md`, and `flow-at-limit.md` with 64 steps and services |
| Byte-level cases | `crlf.md`, `mixed-line-endings.md`, `crlf-unknown-field.md`, `bom.md`, `nul.md`, `bare-cr.md`, `bare-cr-before-nul.md`, `invalid-utf8.md`, `invalid-utf8-surrogate.md` |

`.gitattributes` marks every file `-text`. Never let an editor or tool rewrite their line endings, trailing whitespace, final newlines or encodings.

The fixtures are harmless. Format tests never run a command. Programs are harmless or deliberately missing, secret slots are fake, and `database-reset.md` pins a disposable database at `127.0.0.1:55432`, so any test that runs it must supply that database. `adopt-backup-name.sh` only prints a name, and the script `adopt-disk-report.md` calls does not exist. Missing programs, profiles, workspaces and slots aren't format errors; `check` and preflight decide them.

## Reproducing the hashes

Every expected hash is `shasum -a 256` of bytes the manifests define, so it can be checked without Overcoil code. From `spec/format/fixtures/`, this Python 3 script writes each input and canonical form to a temporary directory with a checksum list, and `shasum` checks every line, printing only mismatches:

```sh
out="$(mktemp -d)"
python3 - . "$out" <<'EOF'
import json, os, sys

fixtures, out = sys.argv[1], sys.argv[2]
LF = chr(10)
lines = []


def read(path):
    with open(os.path.join(fixtures, path), "rb") as f:
        return f.read()


def build(i):
    if "text" in i:
        return i["text"].encode()
    if "file" in i:
        return read(i["file"])
    if "base" in i:
        text = read(i["base"]).decode()
        for e in i["edits"]:
            assert text.count(e["replace"]) == 1, e["replace"]
            text = text.replace(e["replace"], e["with"])
        return text.encode()
    g = i["generate"]
    prefix, suffix, repeat = build(g["prefix"]), build(g["suffix"]), g["repeat"].encode()
    n = g["length"] - len(prefix) - len(suffix)
    data = prefix + (repeat * (n // len(repeat) + 1))[:n] + suffix
    emit("generated-" + str(len(lines)), data, g["sha256"])
    return data


def emit(name, data, digest):
    path = os.path.join(out, name)
    with open(path, "wb") as f:
        f.write(data)
    lines.append(digest + "  " + path)


def schema_form(canonical):
    form = json.loads(canonical)
    kept = {k: form[k] for k in ("canonicalization", "format", "params")}
    return json.dumps(kept, sort_keys=True, separators=(",", ":"), ensure_ascii=False).encode()


def cases(name):
    with open(os.path.join(fixtures, name + ".json"), encoding="utf-8") as f:
        return json.load(f)


for v in ("", "-2"):
    for c in cases("valid" + v)["cases"]:
        emit(c["name"] + v + ".md", build(c["input"]), c["revision"])
        emit(c["name"] + v + ".canonical.json", c["canonical"].encode(), c["executable_digest"])
        emit(c["name"] + v + ".schema.json", schema_form(c["canonical"]), c["schema_digest"])
    for c in cases("invalid" + v)["cases"]:
        emit(c["name"] + v + ".md", build(c["input"]), c["revision"])
    revisions = cases("revisions" + v)
    for key, base in revisions["bases"].items():
        emit("base-" + key + v + ".md", build(base["input"]), base["revision"])
        emit("base-" + key + v + ".canonical.json", base["canonical"].encode(), base["executable_digest"])
        emit("base-" + key + v + ".schema.json", schema_form(base["canonical"]), base["schema_digest"])
    for c in revisions["cases"]:
        emit("revision-" + c["name"] + v + ".md", build(c["input"]), c["revision"])
        canonical = c.get("canonical", revisions["bases"][c["before"]]["canonical"])
        emit("revision-" + c["name"] + v + ".canonical.json", canonical.encode(), c["executable_digest"])
        emit("revision-" + c["name"] + v + ".schema.json", schema_form(canonical), c["schema_digest"])
with open(os.path.join(out, "expected.sha256"), "w") as f:
    f.write(LF.join(lines) + LF)
EOF
shasum -a 256 --quiet -c "$out/expected.sha256"
```

The script only builds bytes; `shasum` does all the hashing. It hashes each recorded canonical form as written and rebuilds only the schema form. Python's `json.dumps` with sorted keys, compact separators and `ensure_ascii=False` writes a schema form exactly as [digests.md](../digests.md#serialization) does for version 1 and RFC 8785 does for version 2, since every member name in these schema forms is ASCII and every number an integer. The script relies on that: `sort_keys` orders names by code point, which agrees with RFC 8785's UTF-16 order only while no name holds a character above U+FFFF, so a version 2 case whose `json` parameter default or schema has such a member name needs an RFC 8785 writer instead. `sha256sum --quiet -c` works the same way on Linux.
