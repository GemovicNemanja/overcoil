# 0064 — Register output folders for result links

**Status:** Proposed
**Date:** 2026-12-22
**Supersedes:** —
**Superseded by:** —

## Context

A command can save a file somewhere the person works. A result can refer to that file long after the run ends. An ordinary command root also holds Markdown, so a generated report in a nested output folder could otherwise turn into a command. A path alone cannot establish which directory the person chose.

## Decision

Use the existing authenticated policy chain for [output registrations and removals](../storage/output-folders.md). Keep the first folder optional within the setup assertion. Require a fresh presence check for every other addition. Keep client requests and settings edits as proposals. Never infer permission from a preference, an old row or a directory created before an interruption.

Use the same physical boundary for discovering commands, managed edits and absolute deliverables. A registered subtree is excluded even if its location becomes unavailable. The exclusion can narrow discovery. It cannot grant process privileges, constrain what a program writes, copy or retain a deliverable, or establish its provenance.

The additional records, request kind and approval operations use the [closed set rule](../README.md#versioning). Every writer and reader ships in the same bundle. The operations are outside update drain. Old records keep their exact bytes, earlier setup inputs without an output keep their meaning, and outside clients ignore unknown response fields. A reader unable to verify a record cannot authorize a link.

## Consequences

Revocation ends new links. Past links stay attached to their results and can fail a fresh containment check. Removal never cleans up user files. Moving, replacing or losing a directory can require removal and a fresh registration. Legacy data survives the [migration](../storage/migrations.md) without becoming a grant.
