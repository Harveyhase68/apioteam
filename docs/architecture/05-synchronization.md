# 5. Synchronization protocol

## 5.1 Terms

| Term | Meaning |
|---|---|
| **Object revision** | Counter of one object, raised by each commit. Informative; two clients can produce the same number. |
| **Global revision** | Counter of the repository, raised by each successful push. |
| **Commit ID** | New UUID for each push. Detects two different states that have the same global revision. |
| **Base** | The version of an object that this client and the remote last agreed on (`sync_base`). |

Conflicts are decided by comparing **content hashes** of base (B), local (L) and remote (R), never by timestamps or
revision numbers.

## 5.2 Sequence

```text
 1  Read repository.json.
 2  Manifest unchanged and nothing to push?            → done
 3  Fetch changed index files, then changed objects.
 4  Compare base, local and remote for every object    (table 5.3)
 5  Apply remote changes and record conflicts          one SQLite transaction
 6  Nothing to push?                                   → step 11
 7  Acquire the lock.
 8  Read repository.json again. Changed since step 1?  → release, restart at 1
 9  Upload assets, objects, tombstones, index files; then repository.json.
10  Release the lock.
11  Store the new base versions                        one SQLite transaction
```

- Step 9 raises `global_revision` by one and sets a new `commit_id`. The manifest is written last and only if it is still
  the version read in step 8 (where the provider can check this). Objects are uploaded parents first.
- Restarts are limited and use a growing random delay.
- Pulling alone takes no lock and does not change the remote.
- If the global revision is **lower** than last time, the repository was probably restored from a backup. Sync stops and asks.

### Interruptions

| Stops during | Result |
|---|---|
| Steps 1–4 | Nothing has changed |
| Step 5 | SQLite rolls back |
| Step 9, before the manifest | Some object files are newer than the index. Each is complete by itself. Treated as an external edit, see 5.6 |
| Between 9 and 11 | Next time local and remote have the same hash: rule 2 applies, and only the base is updated |

Every step can be repeated safely.

## 5.3 Decision table

"–" means the object does not exist; "†" means a tombstone.

| # | Base | Local | Remote | Action |
|---|---|---|---|---|
| 1 | B | B | B | Nothing |
| 2 | any | X | X | Same content: update base only |
| 3 | B | L | B | Push local |
| 4 | B | B | R | Apply remote |
| 5 | B | L | R | **Conflict** `both_modified` |
| 6 | – | L | – | Push new object |
| 7 | – | – | R | Add locally |
| 8 | – | L | R | **Conflict** `both_modified` |
| 9 | B | † | B | Push tombstone |
| 10 | B | † | R | **Conflict** `deleted_locally` |
| 11 | B | B | † | Delete locally |
| 12 | B | L | † | **Conflict** `deleted_remotely` |
| 13 | any | † | † | Nothing |
| 14 | – | – | † | Store the tombstone |
| 15 | B | any | – | **Conflict** `missing_remotely`: file vanished without a tombstone |

- Rule 15 protects against incomplete listings and accidental remote deletion. Missing never means deleted. If many
  objects are missing, the user gets one question for the whole repository.
- A deleted project or collection counts as modified (rule 12) if any object inside it has unsynchronized local changes.
- Objects are looked up by UUID across the whole repository, so moving one between projects is a modification, not a deletion.
- Drafts do not take part. A draft on an object changed by rule 4 is kept.
- Applying a remote change takes over its revision. Resolving a conflict with local or merged content sets
  `max(local, remote) + 1`.

### Lost pushes

Without conditional writes, another client can replace our manifest and objects within a short window. Rule 4 would then
accept its version and hide our edit. To prevent this, the manifest lists up to 100 earlier commit IDs:

- If our last commit is neither the current one nor in that list, our push was lost.
- For every object pushed in that commit, the comparison uses the **previous** base (`sync_base.previous_hash`). The edit
  is then pushed again (rule 3) or becomes a conflict (rule 5).
- If the global revision has advanced by more than 100, the list cannot answer the question. Objects from our last
  best-effort push that now differ are then shown as conflicts.

## 5.4 Conflicts

Conflicted objects are not pushed, and their base stays as it was. Everything else synchronizes normally. The local version
remains usable; base, local and remote are stored in `conflict`.

| Choice | Effect |
|---|---|
| Keep mine | Local content is pushed with a higher revision |
| Take theirs | Remote content replaces local content; the local version moves to the trash as a copy |
| Keep both | Remote keeps the UUID; local becomes a copy with a new UUID |
| Merge manually | The user picks per field in a three-way view |

For deleted objects the choices are "delete" and "keep as a new object", because a deleted UUID is never reused. Nothing is
merged automatically within one object in version 1.

## 5.5 Lock

`locks/repository.lock`

```json
{
  "format_version": 1,
  "type": "lock",
  "id": "019b6a55-0000-7000-8000-000000000001",
  "client_id": "3f0d5b7e-6c1a-4e2b-9d8f-7a6b5c4d3e04",
  "operation": "synchronization",
  "started_at": "2026-12-29T11:30:00Z",
  "renewed_at": "2026-12-29T11:31:00Z",
  "expires_at": "2026-12-29T11:35:00Z"
}
```

- Valid for five minutes, renewed every minute. If renewal fails, the owner stops before writing the manifest.
- **Release:** only if the stored `id` is still our own.
- **Takeover:** `expires_at` must have passed, using the provider's clock where available, *and* the lock must have stayed
  unchanged while we observed it for more than one renewal interval. This tolerates wrong clocks. The remote state is then read again.
- An expired owner may still be running. Conditional writes stop it at the manifest. Without them, a small race remains,
  as described in [06](06-storage-providers.md).

## 5.6 External edits

People may edit repository files by hand or merge them in Git. If a file's hash differs from the index and no lock is
active, its content is validated and treated as a remote change. Invalid files are reported and never overwritten.
File versions are listed on every manual sync, and unchanged ones are not downloaded.

## 5.7 Responses

- Local only by default. Can be enabled per project for saved responses, or for individually selected history entries.
- Responses never change after they are created, so they cannot conflict: they are only added or deleted.
- Bodies are downloaded when opened, not during sync.
- An asset without references is removed by a client that holds the lock, 30 days at the earliest after it was uploaded.

## 5.8 Tombstones

Never purged in version 1. The data needed for a later policy is already recorded: a tombstone may go once all active clients
have synchronized past its global revision **and** 180 days have passed. Rule 15 would still protect clients returning
after longer than that.

## 5.9 Tests

A simulator runs several clients against an in-memory provider with random edits, interruptions, delays, wrong clocks and
lost responses. After every run:

1. All clients converge once their conflicts are resolved.
2. Every committed edit exists in an object, a conflict or the trash.
3. No deleted object returns under its old UUID.
4. Running sync again without changes does nothing.

The simulator is written **before** the first cloud provider.
