CREATE TABLE setting (key TEXT PRIMARY KEY, value TEXT NOT NULL) STRICT;

CREATE TABLE source (
  id INTEGER PRIMARY KEY,
  provider TEXT NOT NULL,
  root TEXT NOT NULL UNIQUE,
  state TEXT NOT NULL DEFAULT 'enabled',      -- enabled | revoked | unavailable
  consent_at TEXT NOT NULL,
  last_scan TEXT
) STRICT;

CREATE TABLE import_batch (
  id INTEGER PRIMARY KEY,
  source_id INTEGER NOT NULL REFERENCES source(id) ON DELETE CASCADE,
  started_at TEXT NOT NULL,
  finished_at TEXT,
  events INTEGER NOT NULL DEFAULT 0
) STRICT;

-- One cursor per file. It only moves in the transaction that stores its events.
CREATE TABLE source_file (
  id INTEGER PRIMARY KEY,
  source_id INTEGER NOT NULL REFERENCES source(id) ON DELETE CASCADE,
  path TEXT NOT NULL UNIQUE,
  offset INTEGER NOT NULL DEFAULT 0,
  size INTEGER NOT NULL DEFAULT 0,
  mtime INTEGER NOT NULL DEFAULT 0,
  tail_hash TEXT NOT NULL DEFAULT '',          -- hash of the bytes just before offset
  parser_version INTEGER NOT NULL,
  pending_bytes INTEGER NOT NULL DEFAULT 0,    -- incomplete last record
  missing INTEGER NOT NULL DEFAULT 0
) STRICT;

CREATE TABLE quarantine (
  file_id INTEGER NOT NULL REFERENCES source_file(id) ON DELETE CASCADE,
  offset INTEGER NOT NULL,
  reason TEXT NOT NULL,
  PRIMARY KEY (file_id, offset)
) STRICT;

CREATE TABLE repo (
  id INTEGER PRIMARY KEY,
  common_dir TEXT NOT NULL UNIQUE,             -- canonical Git common directory
  root TEXT NOT NULL,
  remote TEXT,
  observed_at TEXT NOT NULL
) STRICT;

CREATE TABLE project (
  id INTEGER PRIMARY KEY,
  name TEXT NOT NULL,
  auto_key TEXT UNIQUE,                        -- what automatic grouping matched; NULL for user collections
  renamed INTEGER NOT NULL DEFAULT 0,
  merged_into INTEGER REFERENCES project(id) ON DELETE SET NULL
) STRICT;

CREATE TABLE conversation (
  id INTEGER PRIMARY KEY,
  source_id INTEGER NOT NULL REFERENCES source(id) ON DELETE CASCADE,
  file_id INTEGER REFERENCES source_file(id) ON DELETE SET NULL,
  provider TEXT NOT NULL,
  external_id TEXT NOT NULL,
  parent_external_id TEXT,
  title TEXT,
  user_title TEXT,
  start_cwd TEXT,
  last_cwd TEXT,
  branch TEXT,
  revision TEXT,
  tool_version TEXT,
  url TEXT,
  started_at TEXT,
  last_at TEXT,
  project_id INTEGER REFERENCES project(id) ON DELETE SET NULL,
  project_by_user INTEGER NOT NULL DEFAULT 0,
  category TEXT,
  category_by_user INTEGER NOT NULL DEFAULT 0,
  summary TEXT,
  pinned INTEGER NOT NULL DEFAULT 0,
  archived INTEGER NOT NULL DEFAULT 0,
  deleted_at TEXT,
  UNIQUE (source_id, external_id)
) STRICT;
CREATE INDEX conversation_recent ON conversation(last_at DESC);
CREATE INDEX conversation_project ON conversation(project_id, last_at DESC);

CREATE TABLE event (
  id INTEGER PRIMARY KEY,
  conversation_id INTEGER NOT NULL REFERENCES conversation(id) ON DELETE CASCADE,
  batch_id INTEGER REFERENCES import_batch(id) ON DELETE SET NULL,
  key TEXT NOT NULL,                           -- stable identity from the source
  parent_key TEXT,
  role TEXT NOT NULL,                          -- user | assistant | tool | system | unknown
  kind TEXT NOT NULL,                          -- text | thinking | tool_use | tool_result | meta | attachment | unknown
  tool TEXT,
  text TEXT NOT NULL,
  at TEXT,                                     -- NULL when the source has no time
  source_offset INTEGER NOT NULL,
  UNIQUE (conversation_id, key)
) STRICT;

CREATE VIRTUAL TABLE event_fts USING fts5(text, content='event', content_rowid='id', tokenize='porter unicode61');
CREATE TRIGGER event_ai AFTER INSERT ON event WHEN new.kind <> 'meta' BEGIN
  INSERT INTO event_fts(rowid, text) VALUES (new.id, new.text);
END;
CREATE TRIGGER event_ad AFTER DELETE ON event WHEN old.kind <> 'meta' BEGIN
  INSERT INTO event_fts(event_fts, rowid, text) VALUES ('delete', old.id, old.text);
END;

CREATE TRIGGER event_au AFTER UPDATE OF text, kind ON event BEGIN
  INSERT INTO event_fts(event_fts, rowid, text) SELECT 'delete', old.id, old.text WHERE old.kind <> 'meta';
  INSERT INTO event_fts(rowid, text) SELECT new.id, new.text WHERE new.kind <> 'meta';
END;

CREATE TABLE conversation_path (
  conversation_id INTEGER NOT NULL REFERENCES conversation(id) ON DELETE CASCADE,
  path TEXT NOT NULL,
  repo_id INTEGER REFERENCES repo(id) ON DELETE SET NULL,
  PRIMARY KEY (conversation_id, path)
) STRICT;

CREATE TABLE tag (
  conversation_id INTEGER NOT NULL REFERENCES conversation(id) ON DELETE CASCADE,
  name TEXT NOT NULL,
  by_user INTEGER NOT NULL DEFAULT 0,
  PRIMARY KEY (conversation_id, name)
) STRICT;

-- One row per usage report. Values are observed, never estimated.
CREATE TABLE usage (
  conversation_id INTEGER NOT NULL REFERENCES conversation(id) ON DELETE CASCADE,
  key TEXT NOT NULL,
  at TEXT,
  model TEXT,
  input INTEGER NOT NULL,
  cached INTEGER NOT NULL,
  output INTEGER NOT NULL,
  PRIMARY KEY (conversation_id, key)
) STRICT;

CREATE TABLE memory (
  id INTEGER PRIMARY KEY,
  project_id INTEGER REFERENCES project(id) ON DELETE CASCADE,
  kind TEXT NOT NULL,                          -- decision | solution | preference | context | failed_attempt | open_task
  statement TEXT NOT NULL,
  status TEXT NOT NULL DEFAULT 'candidate',    -- candidate | confirmed | rejected | stale | conflict
  extractor TEXT NOT NULL,                     -- 'rules/1', 'user', or a model id
  created_at TEXT NOT NULL,
  reviewed_at TEXT,
  UNIQUE (project_id, kind, statement)
) STRICT;
CREATE TABLE memory_evidence (
  memory_id INTEGER NOT NULL REFERENCES memory(id) ON DELETE CASCADE,
  event_id INTEGER NOT NULL REFERENCES event(id) ON DELETE CASCADE,
  quote TEXT NOT NULL,
  PRIMARY KEY (memory_id, event_id)
) STRICT;

CREATE TABLE embedding (
  event_id INTEGER PRIMARY KEY REFERENCES event(id) ON DELETE CASCADE,
  model TEXT NOT NULL,
  vector BLOB NOT NULL
) STRICT;

-- Reverse operations for organization changes, newest last.
CREATE TABLE undo (id INTEGER PRIMARY KEY, label TEXT NOT NULL, sql_json TEXT NOT NULL) STRICT;

CREATE TABLE audit (
  seq INTEGER PRIMARY KEY,
  at TEXT NOT NULL,
  actor TEXT NOT NULL,
  action TEXT NOT NULL,
  object TEXT NOT NULL,
  prev_hash TEXT NOT NULL,
  hash TEXT NOT NULL
) STRICT;
