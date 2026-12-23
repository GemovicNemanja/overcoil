# 0059 — Keep only settings with working consumers

**Status:** Proposed
**Date:** 2026-12-19
**Supersedes:** 0032 in part, for unsupported preferences and scopes, agent guidance and settings operations, and queue priority
**Superseded by:** —

## Context

Decision 0032 put preferences and safety proposals in one file. Parsing a setting, recording
a problem about it and generating a comment all work without any code that acts on it.
The resulting file promised controls for behavior that was fixed, belonged to a different
decision, or did not exist. Removing every incomplete key would also remove working behavior.

## Decision

Trace each key from the [catalogue](../storage/settings.json) through resolution to the
operation that consumes the result. Count a rule that constrains another setting. Exclude
parsing, serialization, examples and tests as evidence of a working control.

Of 66 marked keys, ten have [run preference cases](../storage/fixtures/preferences.json)
and specified consumers. Keep the three partial uses identified by `limited_to`.
The remaining 53 have a `retire` reason each. A signed per-command decision continues to
control parallel runs. The superseded settings operations and generated agent guidance
supply no behavior. Agents edit the same commented file as the person.

- A client at its running limit cannot block the next eligible request. Keep oldest eligible
  first, without a separate priority class for scheduled and confirmed work. A confirmation
  still expires at its own deadline.
- Keep service stop grace in the command format, including its default. The approved digest
  treats an explicit default and its omission alike. A preference must never distinguish them.
- Use the [migration rules](../storage/settings-file.md#retiring-preferences) for inactive
  settings. Keep a historic spelling and reason separate from the active definitions after
  removal. A line the person might have written remains in place with a diagnostic.
- Retire `notify_when_finished` separately from its signed evidence. Deprecation preserves
  the required boolean and its meaning. Removal changes the writer, readers, schemas,
  fixtures and affected versions together under the [versioning rules](../README.md#versioning).
  Retain the update handshake and drain path with the installed runtime. Verify historical
  records through recovery without deriving notification policy from them.

## Consequences

No new permission, setting operation, store or command digest is needed. An older custom
line can require attention after migration. A file copied to another Mac carries preferences
and proposals, never the authority to apply a grant. Tests check the diagnostic and the
resolved value independently of whether a platform can perform an action.
