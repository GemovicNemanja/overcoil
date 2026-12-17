-- Store schema, version 16: the step from version 15. It keeps the person's "Keep this Mac awake
-- while something runs" (spec/policy/decisions.md, decision.keep_awake).
--
-- settings.keep_awake is 1 while the person has it on and 0 otherwise, the default, so a store
-- with no settings row, and every row written before this version, keeps the Mac awake for
-- nothing. A row a retention decision or the running cap inserts takes the default.

PRAGMA application_id = 1331053906;
PRAGMA user_version = 16;

ALTER TABLE settings ADD COLUMN keep_awake INTEGER NOT NULL DEFAULT 0
  CHECK (keep_awake IN (0, 1));
