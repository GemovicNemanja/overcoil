-- Store schema, version 17: the step from version 16. It lets a decision that appends no policy
-- record consume its presence challenge, and binds a per-run confirmation's challenge to its run
-- (spec/policy/presence.md, spec/policy/decisions.md).
--
-- presence_challenges.consumed_at is the Unix millisecond at which a decision that appends no
-- record consumed the challenge: decision.secret_set, decision.secret_remove, and
-- decision.confirm_run for a run whose run setting in force is touch_id. A challenge a record
-- consumed keeps consumed_by_chain_id and consumed_by_seq and leaves consumed_at null, so a row
-- is consumed one way or the other, never both, and it is consumed when either is set. Every
-- row written before this version has it null.
--
-- presence_challenges.run_id names the run a decision.confirm_run challenge was issued for. It
-- is set only for such a challenge and null for every other, and such a challenge is never
-- consumed by a record.

PRAGMA application_id = 1331053906;
PRAGMA user_version = 17;

ALTER TABLE presence_challenges ADD COLUMN consumed_at INTEGER
  CHECK (consumed_at IS NULL OR consumed_by_seq IS NULL);

ALTER TABLE presence_challenges ADD COLUMN run_id TEXT
  CHECK (run_id IS NULL OR consumed_by_seq IS NULL);
