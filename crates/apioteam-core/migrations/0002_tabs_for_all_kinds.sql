-- Projects and collections can be opened in tabs, not only requests.
CREATE TABLE open_item (
    object_id TEXT PRIMARY KEY,
    position  INTEGER NOT NULL,
    active    INTEGER NOT NULL DEFAULT 0 CHECK (active IN (0, 1))
) STRICT;

INSERT INTO open_item SELECT request_id, position, active FROM open_tab;

DROP TABLE open_tab;
