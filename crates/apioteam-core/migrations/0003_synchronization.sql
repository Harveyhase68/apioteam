-- What synchronization needs beyond the first design.

-- A push that was started and may have arrived although no answer did.
ALTER TABLE repository ADD COLUMN pending TEXT CHECK (pending IS NULL OR json_valid(pending));
-- The state of the whole remote at the last synchronization, to skip needless work.
ALTER TABLE repository ADD COLUMN last_version TEXT;
-- How this computer is named for others.
ALTER TABLE repository ADD COLUMN client_name TEXT NOT NULL DEFAULT '';
-- Synchronize by itself, not only on request.
ALTER TABLE repository ADD COLUMN automatic INTEGER NOT NULL DEFAULT 1 CHECK (automatic IN (0, 1));

-- Whether kept responses are shared.
ALTER TABLE project ADD COLUMN sync_responses INTEGER NOT NULL DEFAULT 0 CHECK (sync_responses IN (0, 1));

ALTER TABLE sync_base ADD COLUMN pushed_at INTEGER;
ALTER TABLE remote_file ADD COLUMN content_hash TEXT;
-- Since when nothing refers to an asset.
ALTER TABLE remote_file ADD COLUMN unused_since INTEGER;

-- Items inside of a container that changed on the other side: UUID -> hash.
ALTER TABLE conflict ADD COLUMN inside TEXT CHECK (inside IS NULL OR json_valid(inside));

-- The remote version that the user agreed to delete although it was changed there.
-- Taking the deletion back also takes this back.
ALTER TABLE tombstone ADD COLUMN accepted_hash TEXT;

-- What a draft was based on, if the saved version was replaced meanwhile.
ALTER TABLE draft ADD COLUMN base_definition TEXT CHECK (base_definition IS NULL OR json_valid(base_definition));

-- Projects of a repository that the user does not want here.
CREATE TABLE excluded_project (
    repository_id TEXT NOT NULL REFERENCES repository(id) ON DELETE CASCADE,
    project_id    TEXT NOT NULL,
    PRIMARY KEY (repository_id, project_id)
) STRICT, WITHOUT ROWID;

CREATE INDEX project_by_repository ON project (repository_id);
