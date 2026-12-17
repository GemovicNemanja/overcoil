# 0014 — Add links in a second result file version

**Status:** Proposed
**Date:** 2026-10-14
**Supersedes:** —
**Superseded by:** —

## Context

A routine that opens a pull request, files an issue or starts a build has a page to point the
person at, and the result file has nowhere to put it. A URL in `summary` or `findings` is text: no
surface can offer it as something to open, and nothing checks what kind of address it is.
`ARCHITECTURE.md` §7.1 adds `links` to the result file in a new version: at most 16 labelled `https`
links, routine-reported, shown as buttons and opened through the operating system.

Version 1 of the result file drops a member it doesn't define with a warning, so a reader of
version 1 would silently lose links written into a version 1 file. Adding them to version 1 would
change what a conforming version 1 file means, which `spec/README.md` counts as an incompatible
change, so they take version 2. Three questions had live alternatives:

- **What a version 1 file reads as.** Converting every result to the newest version on read
  would give clients one shape, but it rewrites results already stored in version 1 and makes
  the stored row disagree with the file the routine wrote. Reading each file under its own
  version keeps every stored result and every version 1 rule exactly as they are.
- **What a bad URL costs.** A URL outside the accepted form could make the whole file invalid,
  as a label over its length bound does, or be refused on its own. The first discards the
  routine's status and summary over one address; the second is how a deliverable path that
  doesn't resolve already behaves.
- **How much of a URL to accept.** Full RFC 3986 with internationalized hosts, credentials and
  every scheme a browser opens, or a strict `https` subset that a person can read and that
  can't name one site while opening another.

## Decision

**The result file has two versions, read side by side.** Version 2 is version 1 plus `links`,
in `spec/results/result-2.schema.json`, which references version 1 for every other member. A
command may write either version. Each file is read and normalized under its own version, so a
version 1 file normalizes to version 1 with no `links`, and nothing converts one into the other.
`links` in a version 1 file is dropped with `result_field_unknown`, the existing warning.

**Bounds are shape; the URL's form is checked per link.** The count (16), the label (1 to 100
characters) and the URL's length (2,048 characters) are schema bounds, and breaking one makes
the file invalid like any other bound. A URL outside the form `spec/results/result-file.md`
gives is refused on its own with `link_url_invalid`, in a Links stage after Deliverables: the
file stays valid, and the link is removed from the normalized result, so every surface can show
what the result holds without checking it again.

**The form is a strict `https` subset.** Lowercase `https`, a host of ASCII labels or a dotted
IPv4 address, an optional port, and RFC 3986 path, query and fragment characters with percent
escapes. No credentials before the host, no bracketed address, no character outside printable
ASCII. The redaction marker's brackets fall outside it, so a link that carried a known secret
value is refused rather than shown masked.

**Opening is the person's and the operating system's.** A surface shows the label as inert
routine-reported text with the URL's host beside it, opens a link only on the person's action,
checks the form again, and hands the exact string to the operating system. Overcoil never
fetches, follows or previews a link, and a notification never carries one.

## Consequences

- **A routine can point the person at its work,** and the person sees which site a link opens
  before opening it.
- **Nothing stored changes.** Version 1 results keep their shape, the storage column holds
  either version's normalized form, and no migration runs. The cost is that clients handle two
  result shapes and tell them apart by `overcoil_result`.
- **A routine that writes `links` with version 1 loses them,** with a warning it may not read.
  The authoring guidance has to teach version 2 when the runtime reads it.
- **Some real addresses are refused:** `http` pages, IPv6 literals, hosts written outside ASCII
  and addresses with credentials. A routine writes the ASCII form of an internationalized host,
  and a page that isn't on `https` stays text in `summary`.
- **A refused link is invisible except as a diagnostic.** The person sees the diagnostic, not
  the address, which is the point for an address that carried a secret, and a nuisance for a
  typo.
- **"Links passed the check" says nothing about the page.** The engine checks the address's
  form only; the page behind it is the routine's claim.
- **A later result version builds on this one,** referencing version 2 the way version 2
  references version 1.
- **Spec changes in the same pull request:** `spec/results/result-file.md`, the results
  `README.md`, `result-2.schema.json`, `diagnostic.schema.json`, the repair package schema and
  `spec/storage/tables.json` accept either version; the result fixtures gain version 2 cases.
