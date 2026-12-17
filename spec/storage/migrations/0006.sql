-- Store schema, version 6: the step from version 5. It records routine state as a run found it
-- and as the runtime last measured it (spec/results/run-directories.md, Routine state).
--
-- runs.state_started_empty says whether an ordinary run found its command's state directory
-- absent and started from an empty one the runtime created; it is null for a run that never
-- reached its spawn and for a verification or verifier run, whose state directory is its own.
-- routine_state holds the last measurement of each command's state directory, which a command's
-- object reports; it is rebuilt by the next measurement and says nothing about approval.

PRAGMA application_id = 1331053906;
PRAGMA user_version = 6;

ALTER TABLE runs ADD COLUMN state_started_empty INTEGER
  CHECK (state_started_empty IS NULL OR state_started_empty IN (0, 1));

CREATE TABLE routine_state (
  command_id  TEXT PRIMARY KEY,
  size_bytes  INTEGER NOT NULL CHECK (size_bytes >= 0),
  files       INTEGER NOT NULL CHECK (files >= 0),
  over_limit  INTEGER NOT NULL CHECK (over_limit IN (0, 1)),
  measured_at INTEGER NOT NULL
) STRICT;
