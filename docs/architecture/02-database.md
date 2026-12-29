# 2. Local database

The schema is in [migration 1](../../crates/apioteam-core/migrations/0001_initial.sql). This page explains the choices behind it.

## 2.1 Committed state and drafts

| Table | Holds | Synchronized |
|---|---|---|
| `project`, `collection`, `request` | Last committed definition, revision and content hash | Yes |
| `draft` | Autosaved edits not yet committed | Never |

- Edits are written to `draft` about 300 ms after the last keystroke, and on blur, tab change and exit.
- **Commit** copies the draft into the object, raises `revision`, updates the hash and deletes the draft, in one
  transaction. If the content is unchanged, no revision is created.
- Creating projects and collections, and renaming, moving, sorting and deleting anything in the tree, is committed
  immediately. These are single deliberate actions and can be undone.
- A new request stays "New" (`revision = 0`) until it is saved for the first time, so an empty request is never
  synchronized.
- If sync changes an object that has a draft, `draft.base_revision` no longer matches. The draft is kept and
  committing it opens the conflict view. `draft.base_definition` keeps what the draft was based on.

The state shown to the user is derived, never stored:

| State | Condition |
|---|---|
| New | `revision = 0` |
| Modified | a draft exists |
| Conflict | an open row in `conflict` |
| Waiting for sync | the project has a repository, and the content hash differs from `sync_base` |
| Saved | none of the above |

"Waiting for sync" needs no queue table, so a queue can never disagree with the data.

## 2.2 Definitions as JSON

Fields used for lookups (name, parent, method, order) are columns. The rest of an object is one JSON document. It is
always loaded and saved as a whole, matches the repository format, and new fields do not require a migration.

## 2.3 Bodies

- Chunks of 256 KiB, each compressed on its own. If Zstandard does not shrink a chunk, it is stored as is.
- A byte range maps directly to chunks, so the HEX viewer can jump anywhere in a multi-gigabyte body.
- While receiving, chunks are committed in batches of about 16 MiB. This keeps the WAL small; SQLite warns that WAL
  transactions above a gigabyte may fail.
- After a crash, bodies still marked `writing` become `partial` and stay visible.
- Bodies are stored **decoded** (after gzip, br and so on). The original headers are kept, and both the transferred and the
  decoded size are recorded.
- There is no size limit. Receiving stops with a clear error when free disk space falls below a reserve.

Every execution creates a `response` row, including failed and cancelled ones.

## 2.4 Deletion

1. The object and its descendants get `deleted = 1` and a row each in `tombstone`.
2. Until that tombstone has been synchronized, undo simply reverts step 1.
3. After synchronization, "Restore" creates copies with new UUIDs.
4. After 30 days in the trash, or when the trash is emptied, the rows and their responses are removed. Tombstones stay.

Triggers reject any insert that reuses a deleted UUID.

## 2.5 Durability and `CTRL+S`

- WAL mode with `synchronous = FULL`: a completed transaction survives an application crash and a power failure.
- `CTRL+S` commits the draft, runs `wal_checkpoint(TRUNCATE)` and then starts synchronization if "sync on save" is on.
- SQLite recovers the WAL by itself on the next start. Our recovery step only handles unfinished bodies.
- `PRAGMA quick_check` runs after an unclean shutdown.

## 2.6 Location

The path cannot be stored in the database itself. It is kept in a small `bootstrap.json` in the user's
configuration folder, or next to the executable in the portable build.

Moving the database:

1. Check that the target is a local drive with enough space.
2. Pause writers and create a consistent copy with SQLite's backup API.
3. Run `integrity_check` and compare row counts on the copy.
4. Open the copy, then switch `bootstrap.json` using an atomic rename.
5. Leave the old file in place and tell the user where it is.

If any step fails, the old database remains active. A single-instance guard keeps two processes from running the
application on the same database.

## 2.7 Migrations

Migrations are numbered, embedded in the binary, forward-only, and each runs in a transaction. A backup copy (`<name>.before-v<n>`) is taken first.
A database from a newer application version is refused with a clear message instead of being modified. Files of other applications are
recognised by their `application_id` and left untouched. Every released
schema is kept as a test fixture and migrated in CI.
