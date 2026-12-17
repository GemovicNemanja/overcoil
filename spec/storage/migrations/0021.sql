-- Store schema, version 21: the step from version 20. It moves the Raycast exports into the
-- command files once (spec/policy/approval.md, buttons; spec/export/manifest.md, following the
-- files).
--
-- raycast_moves holds one row for each command the export manifest had a row for when this step
-- ran, which is the first opening by a runtime that reads buttons. The runtime writes raycast
-- into each one's buttons at its next start and settles the row: written when it wrote the
-- value, listed when the file already listed it, not_written with the reason when it couldn't.
-- A row stays pending only until then. Nothing inserts a row after this step, so the move
-- happens once. revision is the full-file revision the move is about to write, recorded before
-- it writes the file, so a start after a crash in between knows the file it finds is the move's;
-- it is null until then.
--
-- The rows decide nothing: a written file's approval carries over through the file_move record
-- the move appends to the chain (spec/policy/records.json). They are the record of what the move
-- did, for its attention item and for a start after a crash.

PRAGMA application_id = 1331053906;
PRAGMA user_version = 21;

CREATE TABLE raycast_moves (
  command_id TEXT PRIMARY KEY,
  state      TEXT NOT NULL CHECK (state IN ('pending', 'written', 'listed', 'not_written')),
  reason     TEXT CHECK (reason IN ('missing', 'identity_conflict', 'unavailable', 'invalid', 'refused')),
  revision   TEXT CHECK (revision IS NULL OR length(revision) = 64),
  settled_at INTEGER,
  CHECK ((state = 'not_written') = (reason IS NOT NULL)),
  CHECK ((state = 'pending') = (settled_at IS NULL)),
  CHECK (state <> 'written' OR revision IS NOT NULL)
) STRICT;

INSERT INTO raycast_moves (command_id, state)
SELECT DISTINCT command_id, 'pending' FROM raycast_exports WHERE target = 'raycast';
