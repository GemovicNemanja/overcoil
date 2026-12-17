-- Store schema, version 26: the step from version 25. It keeps the problem log: each refused human
-- decision, and each run or schedule occurrence that went wrong, for the agents that help the
-- person fix them (spec/protocol/operations.md, problems;
-- spec/decisions/0037-keep-a-problem-log-that-points-at-what-went-wrong.md).
--
-- problems holds one row per problem. A row points at what it is about and copies nothing that
-- has a home of its own: a run's problem names the run, whose rejection, state and process
-- outcome stay in runs, and an occurrence's names the occurrence, whose reason and run stay in
-- occurrences. Only a refused decision, which writes nothing else, keeps its refusal here:
-- error_json is the error object the approval endpoint answered, decision the decision's own
-- operation, and stage whether its challenge or the decision itself was refused. command_id is
-- the command the problem is about, written once from what it points at, as an index for
-- filtering and resolution, and null for a refused decision that names no command. resolved_at
-- and resolved_by are set together, once. A row is deleted problems.keep_days days after
-- recorded_at, resolved or not.

PRAGMA application_id = 1331053906;
PRAGMA user_version = 26;

CREATE TABLE problems (
  problem_id  TEXT PRIMARY KEY,
  kind        TEXT NOT NULL
    CHECK (kind IN ('decision_refused', 'run_rejected', 'run_failed', 'occurrence_blocked')),
  recorded_at INTEGER NOT NULL,
  command_id  TEXT,
  run_id      TEXT REFERENCES runs (run_id),
  schedule_id TEXT,
  revision    INTEGER,
  due_at      INTEGER,
  decision    TEXT,
  stage       TEXT CHECK (stage IS NULL OR stage IN ('challenge', 'decision')),
  error_json  TEXT CHECK (error_json IS NULL OR json_valid(error_json)),
  resolved_at INTEGER CHECK (resolved_at IS NULL OR resolved_at >= recorded_at),
  resolved_by TEXT
    CHECK (resolved_by IS NULL OR resolved_by IN ('later_success', 'approved', 'archived', 'decided')),
  FOREIGN KEY (schedule_id, revision, due_at) REFERENCES occurrences (schedule_id, revision, due_at),
  CHECK ((resolved_at IS NULL) = (resolved_by IS NULL)),
  CHECK ((kind IN ('run_rejected', 'run_failed')) = (run_id IS NOT NULL)),
  CHECK ((kind = 'occurrence_blocked')
    = (schedule_id IS NOT NULL AND revision IS NOT NULL AND due_at IS NOT NULL)),
  CHECK ((schedule_id IS NULL) = (revision IS NULL) AND (schedule_id IS NULL) = (due_at IS NULL)),
  CHECK ((kind = 'decision_refused')
    = (decision IS NOT NULL AND stage IS NOT NULL AND error_json IS NOT NULL)),
  CHECK ((decision IS NULL) = (stage IS NULL) AND (decision IS NULL) = (error_json IS NULL)),
  CHECK (kind = 'decision_refused' OR command_id IS NOT NULL),
  CHECK (resolved_by IS NULL
    OR (kind = 'decision_refused' AND resolved_by <> 'later_success')
    OR (kind <> 'decision_refused' AND resolved_by <> 'decided'))
) STRICT;

CREATE UNIQUE INDEX problems_run ON problems (run_id) WHERE run_id IS NOT NULL;
CREATE UNIQUE INDEX problems_occurrence ON problems (schedule_id, revision, due_at)
  WHERE schedule_id IS NOT NULL;
CREATE INDEX problems_by_time ON problems (recorded_at, problem_id);
CREATE INDEX problems_open_by_command ON problems (command_id, resolved_at);
