-- Store schema, version 15: the step from version 14. It records when each poll attempt started
-- on the flow's clock, so a poll's max_seconds is measured as its flow's deadline is (decision
-- 0017, point 5; spec/storage/transactions.md, step.finish).
--
-- poll_attempts.started_boot and started_continuous_ms are the boot session and the continuous
-- clock in milliseconds, read with started_at by the started transaction that moves the attempt
-- record to running. Both are null for an attempt that never started, and for every attempt
-- recorded before this version, whose start is then known only on the wall clock.

PRAGMA application_id = 1331053906;
PRAGMA user_version = 15;

ALTER TABLE poll_attempts ADD COLUMN started_boot TEXT;

ALTER TABLE poll_attempts ADD COLUMN started_continuous_ms INTEGER
  CHECK ((started_continuous_ms IS NULL) = (started_boot IS NULL));
