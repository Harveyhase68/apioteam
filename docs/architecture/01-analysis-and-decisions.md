# 1. Analysis, risks and decisions

References such as "§6" point to sections of the ApiOTeam master specification.

## 1.1 Overall shape

```text
React UI  ──typed IPC──►  src-tauri (thin commands)  ──►  apioteam-core
                                                            ├── domain     models, validation, variable resolution
                                                            ├── db         SQLite, migrations, bodies
                                                            ├── http       execution, authentication, redirects, timing
                                                            ├── response   type detection, decoding, formatting
                                                            ├── secrets    encryption, OS credential store, redaction
                                                            ├── format     JSON repository files, import/export
                                                            ├── sync       merge engine, conflicts, tombstones
                                                            └── providers  one module per storage provider
```

- Two Cargo crates only: `apioteam-core` (no Tauri dependency, fully testable) and `src-tauri`
  (commands, windows, app lifecycle). Further separation is by module, not by crate.
- All business rules live in `apioteam-core`. The frontend holds view state and calls commands.
- TypeScript types are generated from the Rust types, so the models exist once.
- One database writer connection on its own thread, plus a small pool of readers. HTTP and sync run on
  Tokio and never block the UI.

### Version baseline (checked 2026-12-29)

| Library | Stable version | Note |
|---|---|---|
| tauri | 2.13.1 | 3.0 is in alpha; we stay on 2.x as specified |
| reqwest | 0.13.6 | |
| rusqlite | 0.44.0 | bundled SQLite, so every platform runs the same version |
| tokio / serde / uuid | 1.55.1 / 1.0.230 / 1.30.0 | |
| zstd / blake3 / sha2 | 0.14.6 / 1.8.9 / 0.11.3 | |
| keyring | 4.2.0 | 5.0 is in alpha |
| oxlint | see `package.json` | Used instead of ESLint: typescript-eslint does not support TypeScript 7 yet |
| React / Tailwind CSS | 19.3.1 / 4.3.5 | |
| TypeScript / Vite / Vitest | 7.1.2 / 8.4.6 / 5.1.2 | |

These versions build and run together; exact versions are pinned in the lock files. Migrations use a few lines of
our own code, because `rusqlite_migration` does not support the current rusqlite.

**Hash usage:** BLAKE3 for all of our own content hashes. SHA-256 only where a protocol demands it
(PKCE, request signing). There is one hash format on disk.

## 1.2 Contradictions and gaps in the specification

| # | Finding | Resolution |
|---|---|---|
| C1 | "All changes are persisted automatically" (§4) and "distinguish persisted from committed" (§11), while every change raises the revision (§6). Taken literally, each keystroke would create a revision. | Two layers: an autosaved **draft** and a **committed** definition. Only a commit raises the revision. → D1 |
| C2 | The lock is `{project_name}.lock` (§7), but names can change, repeat, or contain characters that are illegal in file names. A project lock also cannot protect the repository-wide `global_revision`. | One lock per repository, with a fixed name. → D2 |
| C3 | Deletion must remove the content (§6), yet user work must never be silently lost and undo is required (§11). | Remote content is removed at once; the local copy stays in a trash. → D3 |
| C4 | Bodies must be SQLite BLOBs with no size limit (§4, §8), but SQLite caps a BLOB, and a whole row, at 2³¹−1 bytes. | Bodies are split into many BLOB chunks. → D4 |
| C5 | Credentials belong in the OS credential store (§9), but Windows limits an entry to 2,560 bytes. JWTs, refresh tokens and private keys can be larger. | Only an encryption key is kept in the OS store; it encrypts secrets held in SQLite. → D5 |
| C6 | iCloud Drive is a required provider (§6), but we found no public API for a general desktop app. | Supported through the locally synced iCloud folder on macOS and Windows; not available on Linux. → D6 |
| C7 | Object revisions are counters. Two offline clients both go from 5 to 6 with different content. | Revisions are informative. Conflicts are detected by comparing **content hashes against the last synchronized base**. |
| C8 | Clients are registered in the manifest with their last synchronized revision (§6). If every pull wrote that value, reading would cause write contention. | A client updates its own entry only when it is pushing anyway. A stale entry is harmless. |
| C9 | "Newest first" (§11) and drag-and-drop ordering exclude each other. | Sort mode per project and collection: newest (default), name, manual. Dragging to reorder switches to manual. |
| C10 | "Allow deleting default headers" (§9), but `Host` is mandatory in HTTP/1.1 and framing headers are set by the HTTP library. | Shown as "managed by transport": can be overridden where the library allows it, not removed. |
| C11 | Raw response headers (§10): reqwest exposes parsed headers and does not keep the original bytes. | Shown as a reconstructed view and labelled as such. A Phase 3 spike checks whether true raw bytes are feasible. |
| C12 | CONNECT opens a tunnel and is not an ordinary request. | Offered as a diagnostic: send CONNECT, show the proxy's answer, open no tunnel. |
| C13 | "JWT Bearer" is listed next to "Bearer Token" (§9) without a distinction. | Bearer sends a token you already have. JWT Bearer signs a token from claims and a key. |

### Not covered by the specification

These need a yes or no, because they change what users can expect:

- **Tests and scripts.** The product is called a testing application, but assertions, scripts and
  collection runs are not specified. → D7
- **Import from Postman, Bruno, OpenAPI and cURL.** Not specified, but it decides how easily people can switch. → D8
- **Cookies.** No cookie jar is specified. Version 1 shows `Set-Cookie` but does not send cookies
  automatically.
- **WebSocket, gRPC, GraphQL, server-sent events.** Treated as out of scope. A streaming HTTP response is still
  recorded as it arrives.

## 1.3 Main risks

| Risk | Impact | Mitigation |
|---|---|---|
| **Sync loses or overwrites data** | Critical | Three-way comparison, no automatic overwrite, conflict table, property tests that simulate several clients with random failures |
| **Providers without conditional writes** (Google Drive, synced folders) | High | Best-effort lock, verification after commit, limits documented in the UI and in [06](06-storage-providers.md) |
| **SQLite on a network share.** WAL needs shared memory on one host. | High (corruption) | Network paths are refused for the database. NAS remains fully supported as a *repository* location. |
| **Database inside a cloud-synced folder** | High (corruption) | Warn on known OneDrive, Dropbox, Google Drive and iCloud folders |
| **Secrets leaking through exports, logs or history** | High | Typed secret fields, central redaction, export check, tests with canary secrets |
| **Large responses** fill the WAL or the UI's memory | Medium | Batched chunk commits; the UI only requests visible ranges |
| **OAuth app registration** per cloud vendor, owned by a maintainer | Medium, can block Phase 7 | Decide early (D9) |
| **Google `drive.file` scope** sees only files the user created or opened with the app, so a team repository may be partly invisible. Full Drive access is a restricted scope that requires a security assessment. | High for team use | Two-account spike before building the provider; GitHub/GitLab recommended for teams |
| **Untrusted HTML in the response preview** | High | Sandboxed frame, no scripts, no access to IPC, remote loading off by default |
| **Unsigned Windows installer** triggers SmartScreen | Low | Decide on code signing before Phase 8 |

## 1.4 Decisions

**D1–D5 and D10 were accepted as recommended on 2026-12-29.** The others are still open.

| ID | Decision | Recommendation | Alternative and its cost | Needed by |
|---|---|---|---|---|
| **D1** | How do autosave and "Save" relate? | Edits autosave to a draft. `CTRL+S` commits it, raises the revision and makes it eligible for sync. Sending uses the draft. Closing asks: Save, Keep draft, Discard, Cancel. | Autosave commits directly: simpler, but half-finished edits reach the team | Phase 1 |
| **D2** | Lock scope and name | One `locks/repository.lock` per repository. GitHub and GitLab need none, because a commit there is atomic. | A lock per project: allows parallel syncs, but does not protect the shared manifest | Phase 1 (format) |
| **D3** | What happens to deleted items? | 30-day local trash. Undo restores the same UUID until the deletion is synchronized; after that, restoring creates a copy with new UUIDs. | Immediate destruction: literal reading of §6, no way back | Phase 1 |
| **D4** | Large bodies | 256 KiB chunks, individually Zstandard-compressed, all in SQLite | A single BLOB: simpler, with a hard limit just under 2 GiB | Phase 1 |
| **D5** | Secret storage | Random key in the OS credential store, secrets encrypted in SQLite. Without a credential store, secrets last for the session only and are never written in plain text. | One OS entry per secret: fails for long tokens on Windows | Phase 1 |
| **D6** | iCloud Drive | Folder-based, macOS and Windows, labelled "no exclusive locking" | Drop iCloud | Phase 7 |
| **D7** | Assertions, scripts, collection runner | Not in 1.0. Afterwards, declarative assertions first (status, header, JSON path), with no script engine | Include in 1.0: adds roughly one phase | Phase 3 |
| **D8** | Foreign imports | Add cURL and Postman v2.1 import to Phase 5; folders become collections. Bruno and OpenAPI later | None in 1.0: slower adoption | Phase 5 |
| **D9** | OAuth client registrations | You register the apps and ship the client IDs; users may enter their own. GitHub and GitLab also accept a personal access token | Users always bring their own: no maintenance for you, hard for beginners | Phase 6 |
| **D10** | Platforms | CI builds Windows, Linux and macOS from Phase 1; Windows is released first | Windows only: platform problems surface late | Phase 1 |

### Settled without asking

These follow from the specification or are conventional, and can be changed cheaply:

- Three levels only; collections cannot be nested.
- Variables may refer to other variables. Cycles are reported as errors.
- An unresolved variable stops the send and names the missing variable.
- Response history has no automatic deletion. Settings show the database size and offer a cleanup.
- Tombstones are never purged in version 1. Each is a few hundred bytes.
- `updated_by` is a random client UUID with an optional display name. Host and user names are not recorded.
- The code editor is CodeMirror 6.

## 1.5 Sources

- SQLite: [limits](https://sqlite.org/limits.html), [WAL](https://www.sqlite.org/wal.html), [use over a network](https://sqlite.org/useovernet.html)
- Windows: [CREDENTIALW](https://learn.microsoft.com/windows/win32/api/wincred/ns-wincred-credentialw)
- Google: [Drive scopes](https://developers.google.com/workspace/drive/api/guides/api-specific-auth), [OAuth for desktop apps](https://developers.google.com/accounts/docs/OAuth2InstalledApp)
- Provider-specific sources are listed in [06](06-storage-providers.md).
