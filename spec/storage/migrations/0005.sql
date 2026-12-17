-- Store schema, version 5: the step from version 4. It keeps the cause of a blocked occurrence.
--
-- A blocked occurrence whose reason lists causes in spec/scheduling/reasons.json carries one: a
-- run still queued when its schedule was paused is blocked with reason paused and the pause's
-- cause, and a run that reached the dispatch boundary later than its missed-run policy allows is
-- blocked with reason missed and the cause of its lateness (spec/scheduling/occurrences.md). A
-- skipped group already keeps its cause in skipped_occurrences.cause; the occurrences table had
-- no column for it. Only a blocked occurrence has a reason, so only one may have a cause.

PRAGMA application_id = 1331053906;
PRAGMA user_version = 5;

ALTER TABLE occurrences ADD COLUMN cause TEXT CHECK (cause IS NULL OR reason IS NOT NULL);
