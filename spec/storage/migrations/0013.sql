-- Store schema, version 13: the step from version 12. It records when lockdown stopped a flow's
-- run (spec/protocol/operations.md, a flow's first stop), since nothing else the store holds
-- outlives the lockdown that the runtime observed.
--
-- flow_runs.lockdown_stopped_at is the instant the runtime observed the lockdown, written once,
-- when the coordinator or a recovery first finds the flow's run running in lockdown
-- (spec/storage/transactions.md, flow.lockdown). No runtime before this version records it, so
-- every row recorded before this version holds null.

PRAGMA application_id = 1331053906;
PRAGMA user_version = 13;

ALTER TABLE flow_runs ADD COLUMN lockdown_stopped_at INTEGER;
