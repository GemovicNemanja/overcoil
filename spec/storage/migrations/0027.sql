-- Store schema, version 27: the step from version 26. It keeps what the runtime last read of each
-- safety line of the settings file and the change proposed from it (spec/storage/settings-file.md,
-- safety values; spec/policy/decisions.md, safety values the settings file asks for).
--
-- setting_lines holds one row per safety key and scope the file has named since the store was
-- created or a recovery reset its chain: scope_kind and scope_name name the scope as a
-- setting_change record does, scope_name empty for the global scope. line_json is the valid value
-- the latest read found on that line, as canonical JSON, and null while that read found none.
-- The proposal columns hold the latest change proposed from the line: state pending, waiting for
-- the person on page_id's page of the decision window, approved, declined with an optional note,
-- or superseded by a later read; asked_json the value asked for and in_force_json the value in
-- force it was judged against, read_number and read_at the read that proposed it. A stricter value
-- recorded on read proposes nothing here: its setting_change record is its whole account.
--
-- The rows decide nothing: a safety value is in force only through its setting_change record in
-- the chain. They keep a restart from asking again what the person answered, and a page that
-- waited before it waiting after it.

PRAGMA application_id = 1331053906;
PRAGMA user_version = 27;

CREATE TABLE setting_lines (
  key           TEXT NOT NULL CHECK (length(key) BETWEEN 1 AND 128),
  scope_kind    TEXT NOT NULL CHECK (scope_kind IN ('global', 'command', 'folder', 'client', 'schedule')),
  scope_name    TEXT NOT NULL CHECK (length(scope_name) <= 256),
  line_json     TEXT CHECK (line_json IS NULL OR json_valid(line_json)),
  state         TEXT CHECK (state IN ('pending', 'approved', 'declined', 'superseded')),
  page_id       TEXT CHECK (page_id IS NULL OR page_id GLOB 'set_[0-9a-hjkmnp-tv-z]*'),
  asked_json    TEXT CHECK (asked_json IS NULL OR json_valid(asked_json)),
  in_force_json TEXT CHECK (in_force_json IS NULL OR json_valid(in_force_json)),
  read_number   INTEGER CHECK (read_number IS NULL OR read_number >= 1),
  read_at       INTEGER,
  decided_at    INTEGER,
  note          TEXT CHECK (note IS NULL OR length(CAST(note AS BLOB)) BETWEEN 1 AND 16384),
  PRIMARY KEY (key, scope_kind, scope_name),
  CHECK ((scope_kind = 'global') = (scope_name = '')),
  CHECK ((state IS NULL) = (page_id IS NULL)),
  CHECK ((state IS NULL) = (asked_json IS NULL)),
  CHECK ((state IS NULL) = (in_force_json IS NULL)),
  CHECK ((state IS NULL) = (read_number IS NULL)),
  CHECK ((state IS NULL) = (read_at IS NULL)),
  CHECK ((state IN ('approved', 'declined')) = (decided_at IS NOT NULL)),
  CHECK (note IS NULL OR state = 'declined')
) STRICT;

CREATE INDEX setting_lines_pending ON setting_lines (page_id) WHERE state = 'pending';
