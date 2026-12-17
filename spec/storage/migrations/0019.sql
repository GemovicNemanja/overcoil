-- Store schema, version 19: the step from version 18. It gives each schedule a command file holds
-- the position of its entry in the file's schedule member (spec/scheduling/schedules.md,
-- schedules in the command file).
--
-- schedules.position is the zero-based index of the entry in the schedule member of the version
-- the command's approval in force admits. The runtime sets it when an approval creates the
-- schedule and never changes it, since an entry keeps its schedule while an entry stays at its
-- position. It is null for a schedule schedule.propose stored apart from the file, and for every
-- row written before this version. Two schedules of one command that aren't removed never hold
-- the same position.

PRAGMA application_id = 1331053906;
PRAGMA user_version = 19;

ALTER TABLE schedules ADD COLUMN position INTEGER CHECK (position IS NULL OR position >= 0);

CREATE UNIQUE INDEX schedules_by_position ON schedules (command_id, position)
  WHERE position IS NOT NULL AND state <> 'removed';
