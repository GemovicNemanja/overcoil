-- Store schema, version 20: the step from version 19. It moves the schedules stored apart from the
-- command files into the files once (spec/scheduling/schedules.md, moving existing schedules into
-- the files).
--
-- schedule_moves holds one row for each command that had a schedule stored apart from its file
-- when this step ran, one with no position that isn't removed, which is the first opening by a
-- runtime that reads schedule. The runtime settles each row at its next start: written when it
-- wrote the command's schedules in force into its file, not_written with the reason when it wrote
-- nothing. A row stays pending only until then. Nothing inserts a row after this step, so the move
-- happens once. schedule_moves_left holds one row for each schedule the move removed instead of
-- writing, inserted when its command's row is settled, which the attention item lists.
--
-- These tables decide nothing. The approval a written file carries over rests on the file_move
-- record the runtime appends to the signed chain before it renames the file into place
-- (spec/policy/record.schema.json), and a start after a crash reads that record and the file to
-- settle the row.

PRAGMA application_id = 1331053906;
PRAGMA user_version = 20;

CREATE TABLE schedule_moves (
  command_id TEXT PRIMARY KEY,
  state      TEXT NOT NULL CHECK (state IN ('pending', 'written', 'not_written')),
  reason     TEXT CHECK (reason IN ('none_in_force', 'missing', 'identity_conflict', 'unavailable',
                                    'changed', 'scheduled', 'invalid', 'refused')),
  settled_at INTEGER,
  CHECK ((state = 'not_written') = (reason IS NOT NULL)),
  CHECK ((state = 'pending') = (settled_at IS NULL))
) STRICT;

CREATE TABLE schedule_moves_left (
  schedule_id TEXT PRIMARY KEY REFERENCES schedules (schedule_id),
  command_id  TEXT NOT NULL REFERENCES schedule_moves (command_id)
) STRICT;

INSERT INTO schedule_moves (command_id, state)
SELECT DISTINCT command_id, 'pending'
FROM schedules
WHERE position IS NULL AND state <> 'removed';
