-- ApiOTeam: proposed initial schema (becomes migration 1 in Phase 1).
-- Explained in 02-database.md.
--
-- Conventions
--   UUIDs       TEXT, lowercase, hyphenated, version 7
--   Timestamps  INTEGER, milliseconds since the Unix epoch, UTC
--   Hashes      TEXT, 'blake3:<hex>'
--
-- Connection settings, applied on every open and not part of the migration:
--   PRAGMA journal_mode = WAL;
--   PRAGMA synchronous  = FULL;
--   PRAGMA foreign_keys = ON;
--   PRAGMA busy_timeout = 5000;

------------------------------------------------------------------ application

CREATE TABLE setting (
    key   TEXT PRIMARY KEY,
    value TEXT NOT NULL CHECK (json_valid(value))
) STRICT;

-- Values are encrypted; the key lives in the OS credential store.
CREATE TABLE secret (
    id         TEXT PRIMARY KEY CHECK (length(id) = 36),
    nonce      BLOB NOT NULL,
    ciphertext BLOB NOT NULL,
    updated_at INTEGER NOT NULL
) STRICT;

-------------------------------------------------------------- synchronization

-- A configured synchronization or backup destination.
CREATE TABLE repository (
    id                   TEXT PRIMARY KEY CHECK (length(id) = 36),
    name                 TEXT NOT NULL,
    provider             TEXT NOT NULL,
    config               TEXT NOT NULL CHECK (json_valid(config)),
    credential_id        TEXT REFERENCES secret(id) ON DELETE SET NULL,
    purpose              TEXT NOT NULL CHECK (purpose IN ('sync', 'backup')),
    remote_id            TEXT,              -- repository_id in repository.json
    last_global_revision INTEGER NOT NULL DEFAULT 0,
    last_commit_id       TEXT,
    last_synced_at       INTEGER
) STRICT;

--------------------------------------------------------------------- objects
-- revision = 0 means "created, never committed"; such objects are not synchronized.
-- definition holds the committed JSON content; NULL until the first commit.

CREATE TABLE project (
    id            TEXT PRIMARY KEY CHECK (length(id) = 36),
    revision      INTEGER NOT NULL DEFAULT 0 CHECK (revision >= 0),
    created_at    INTEGER NOT NULL,
    updated_at    INTEGER NOT NULL,
    updated_by    TEXT NOT NULL,
    deleted       INTEGER NOT NULL DEFAULT 0 CHECK (deleted IN (0, 1)),
    name          TEXT NOT NULL,
    sort_key      TEXT NOT NULL DEFAULT '',
    definition    TEXT CHECK (definition IS NULL OR json_valid(definition)),
    content_hash  TEXT,
    repository_id TEXT REFERENCES repository(id) ON DELETE SET NULL,
    CHECK (revision = 0 OR (definition IS NOT NULL AND content_hash IS NOT NULL))
) STRICT;

CREATE TABLE collection (
    id           TEXT PRIMARY KEY CHECK (length(id) = 36),
    project_id   TEXT NOT NULL REFERENCES project(id) ON DELETE CASCADE,
    revision     INTEGER NOT NULL DEFAULT 0 CHECK (revision >= 0),
    created_at   INTEGER NOT NULL,
    updated_at   INTEGER NOT NULL,
    updated_by   TEXT NOT NULL,
    deleted      INTEGER NOT NULL DEFAULT 0 CHECK (deleted IN (0, 1)),
    name         TEXT NOT NULL,
    sort_key     TEXT NOT NULL DEFAULT '',
    definition   TEXT CHECK (definition IS NULL OR json_valid(definition)),
    content_hash TEXT,
    CHECK (revision = 0 OR (definition IS NOT NULL AND content_hash IS NOT NULL))
) STRICT;

CREATE INDEX collection_by_project ON collection (project_id, deleted, created_at DESC);

CREATE TABLE request (
    id            TEXT PRIMARY KEY CHECK (length(id) = 36),
    collection_id TEXT NOT NULL REFERENCES collection(id) ON DELETE CASCADE,
    revision      INTEGER NOT NULL DEFAULT 0 CHECK (revision >= 0),
    created_at    INTEGER NOT NULL,
    updated_at    INTEGER NOT NULL,
    updated_by    TEXT NOT NULL,
    deleted       INTEGER NOT NULL DEFAULT 0 CHECK (deleted IN (0, 1)),
    name          TEXT NOT NULL,
    method        TEXT NOT NULL DEFAULT 'GET',   -- copy for the tree view
    sort_key      TEXT NOT NULL DEFAULT '',
    definition    TEXT CHECK (definition IS NULL OR json_valid(definition)),
    content_hash  TEXT,
    CHECK (revision = 0 OR (definition IS NOT NULL AND content_hash IS NOT NULL))
) STRICT;

CREATE INDEX request_by_collection ON request (collection_id, deleted, created_at DESC);

-- Autosaved, uncommitted edits. At most one per object. Never synchronized.
CREATE TABLE draft (
    object_id     TEXT PRIMARY KEY,
    kind          TEXT NOT NULL CHECK (kind IN ('project', 'collection', 'request')),
    base_revision INTEGER NOT NULL,
    definition    TEXT NOT NULL CHECK (json_valid(definition)),
    updated_at    INTEGER NOT NULL
) STRICT;

---------------------------------------------------------------------- bodies
-- Request and response bodies, split into chunks so that size is not limited
-- by SQLite's maximum BLOB length and any range can be read on its own.

CREATE TABLE body (
    id         INTEGER PRIMARY KEY,
    state      TEXT NOT NULL CHECK (state IN ('writing', 'complete', 'partial')),
    chunk_size INTEGER NOT NULL CHECK (chunk_size > 0),
    size       INTEGER NOT NULL DEFAULT 0,
    hash       TEXT,
    CHECK (state <> 'complete' OR hash IS NOT NULL)
) STRICT;

CREATE TABLE body_chunk (
    body_id INTEGER NOT NULL REFERENCES body(id) ON DELETE CASCADE,
    seq     INTEGER NOT NULL CHECK (seq >= 0),
    codec   INTEGER NOT NULL CHECK (codec IN (0, 1)),   -- 0 = stored, 1 = zstd
    data    BLOB NOT NULL,
    PRIMARY KEY (body_id, seq)
) STRICT;

-- Files that belong to a request (binary body, multipart file).
CREATE TABLE request_asset (
    id         TEXT PRIMARY KEY CHECK (length(id) = 36),
    request_id TEXT NOT NULL REFERENCES request(id) ON DELETE CASCADE,
    file_name  TEXT NOT NULL,
    body_id    INTEGER REFERENCES body(id),
    link_path  TEXT,                                     -- local only, never exported
    CHECK ((body_id IS NULL) <> (link_path IS NULL))
) STRICT;

CREATE INDEX request_asset_by_request ON request_asset (request_id);
CREATE INDEX request_asset_by_body ON request_asset (body_id);

------------------------------------------------------------------- responses

CREATE TABLE response (
    id            TEXT PRIMARY KEY CHECK (length(id) = 36),
    request_id    TEXT NOT NULL REFERENCES request(id) ON DELETE CASCADE,
    kind          TEXT NOT NULL CHECK (kind IN ('history', 'saved')),
    name          TEXT,                                  -- saved responses only
    sync_enabled  INTEGER NOT NULL DEFAULT 0 CHECK (sync_enabled IN (0, 1)),
    outcome       TEXT NOT NULL CHECK (outcome IN ('completed', 'partial', 'cancelled', 'failed')),
    error         TEXT,
    status        INTEGER,
    http_version  TEXT,
    sent          TEXT NOT NULL CHECK (json_valid(sent)),      -- resolved request, secrets redacted
    headers       TEXT NOT NULL CHECK (json_valid(headers)),   -- ordered list, duplicates kept
    content_type  TEXT,
    wire_size     INTEGER NOT NULL DEFAULT 0,
    body_size     INTEGER NOT NULL DEFAULT 0,
    body_hash     TEXT,
    body_id       INTEGER REFERENCES body(id),
    duration_us   INTEGER NOT NULL,
    timing        TEXT NOT NULL CHECK (json_valid(timing)),
    received_at   INTEGER NOT NULL,
    CHECK (outcome <> 'completed' OR status IS NOT NULL),
    CHECK (kind <> 'saved' OR name IS NOT NULL)
) STRICT;

-- History pages: WHERE request_id = ? AND (received_at, id) < (?, ?) ORDER BY ... LIMIT 10
CREATE INDEX response_history ON response (request_id, received_at DESC, id DESC);
CREATE INDEX response_by_body ON response (body_id);

-- A body disappears with its last user.
CREATE TRIGGER response_body_cleanup AFTER DELETE ON response WHEN OLD.body_id IS NOT NULL
BEGIN
    DELETE FROM body WHERE id = OLD.body_id
        AND NOT EXISTS (SELECT 1 FROM response WHERE body_id = OLD.body_id)
        AND NOT EXISTS (SELECT 1 FROM request_asset WHERE body_id = OLD.body_id);
END;

CREATE TRIGGER request_asset_body_cleanup AFTER DELETE ON request_asset WHEN OLD.body_id IS NOT NULL
BEGIN
    DELETE FROM body WHERE id = OLD.body_id
        AND NOT EXISTS (SELECT 1 FROM response WHERE body_id = OLD.body_id)
        AND NOT EXISTS (SELECT 1 FROM request_asset WHERE body_id = OLD.body_id);
END;

------------------------------------------------------------------ tombstones

CREATE TABLE tombstone (
    object_id       TEXT PRIMARY KEY CHECK (length(object_id) = 36),
    kind            TEXT NOT NULL CHECK (kind IN ('project', 'collection', 'request', 'response')),
    project_id      TEXT NOT NULL,
    revision        INTEGER NOT NULL,
    deleted_at      INTEGER NOT NULL,
    deleted_by      TEXT NOT NULL,
    global_revision INTEGER                               -- NULL until synchronized
) STRICT;

-- Deleted UUIDs are never reused.
CREATE TRIGGER project_no_reuse BEFORE INSERT ON project
WHEN EXISTS (SELECT 1 FROM tombstone WHERE object_id = NEW.id)
BEGIN SELECT RAISE(ABORT, 'UUID belongs to a deleted object'); END;

CREATE TRIGGER collection_no_reuse BEFORE INSERT ON collection
WHEN EXISTS (SELECT 1 FROM tombstone WHERE object_id = NEW.id)
BEGIN SELECT RAISE(ABORT, 'UUID belongs to a deleted object'); END;

CREATE TRIGGER request_no_reuse BEFORE INSERT ON request
WHEN EXISTS (SELECT 1 FROM tombstone WHERE object_id = NEW.id)
BEGIN SELECT RAISE(ABORT, 'UUID belongs to a deleted object'); END;

CREATE TRIGGER response_no_reuse BEFORE INSERT ON response
WHEN EXISTS (SELECT 1 FROM tombstone WHERE object_id = NEW.id)
BEGIN SELECT RAISE(ABORT, 'UUID belongs to a deleted object'); END;

----------------------------------------------------------- synchronized state

-- The version of each object that this client and the remote last agreed on.
CREATE TABLE sync_base (
    repository_id TEXT NOT NULL REFERENCES repository(id) ON DELETE CASCADE,
    object_id     TEXT NOT NULL,
    kind          TEXT NOT NULL CHECK (kind IN ('project', 'collection', 'request', 'response')),
    revision      INTEGER NOT NULL,
    content_hash  TEXT NOT NULL,
    definition    TEXT CHECK (definition IS NULL OR json_valid(definition)),
    -- Set when this client pushed the object: lets it notice a lost push.
    pushed_commit_id    TEXT,
    previous_hash       TEXT,
    previous_definition TEXT CHECK (previous_definition IS NULL OR json_valid(previous_definition)),
    PRIMARY KEY (repository_id, object_id)
) STRICT, WITHOUT ROWID;

-- Remote file versions already seen; avoids downloading unchanged files.
CREATE TABLE remote_file (
    repository_id TEXT NOT NULL REFERENCES repository(id) ON DELETE CASCADE,
    path          TEXT NOT NULL,
    version       TEXT NOT NULL,                          -- ETag, rev, blob SHA, ...
    PRIMARY KEY (repository_id, path)
) STRICT, WITHOUT ROWID;

CREATE TABLE conflict (
    id              TEXT PRIMARY KEY CHECK (length(id) = 36),
    repository_id   TEXT NOT NULL REFERENCES repository(id) ON DELETE CASCADE,
    object_id       TEXT NOT NULL,
    kind            TEXT NOT NULL CHECK (kind IN ('project', 'collection', 'request')),
    reason          TEXT NOT NULL CHECK (reason IN
                        ('both_modified', 'deleted_remotely', 'deleted_locally', 'missing_remotely')),
    base            TEXT CHECK (base IS NULL OR json_valid(base)),
    local           TEXT CHECK (local IS NULL OR json_valid(local)),
    remote          TEXT CHECK (remote IS NULL OR json_valid(remote)),
    remote_revision INTEGER,
    detected_at     INTEGER NOT NULL,
    resolved_at     INTEGER,
    resolution      TEXT
) STRICT;

CREATE UNIQUE INDEX conflict_open ON conflict (repository_id, object_id) WHERE resolved_at IS NULL;

--------------------------------------------------------------- session state

CREATE TABLE open_tab (
    request_id TEXT PRIMARY KEY REFERENCES request(id) ON DELETE CASCADE,
    position   INTEGER NOT NULL,
    active     INTEGER NOT NULL DEFAULT 0 CHECK (active IN (0, 1))
) STRICT;
