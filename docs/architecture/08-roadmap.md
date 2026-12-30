# 8. Implementation plan

Each phase ends with something usable, and its exit criteria are checked in CI where possible. A phase does not begin
while the previous one has open data-loss bugs. No unfinished feature is shown in the UI as if it worked.

## Phase 1 – Foundation (implemented)

- Workspace with `apioteam-core` and `src-tauri`, React app, version pinning
- CI for Windows, Linux and macOS: format, lint, test, build
- Database opening, migration 1, writer thread and readers, location handling, single-instance guard
- Domain models, UUIDv7, canonical hash, generated TypeScript types
- Design tokens, both themes, empty window with resizable panels

**Exit:** the app starts on all three systems. Killing it during writes loses no completed transaction. Moving the database keeps
every row. Models survive a JSON round trip, including unknown fields.

## Phase 2 – Project management (implemented)

- Create, rename, move, delete and restore projects, collections and requests
- Copy projects, collections and requests with everything in them
- Tree, tabs, path selection, state markers, keyboard shortcuts
- Drafts, commit, close dialogs, undo and redo, trash
- Request editor for method, URL, query and headers, without sending

**Exit:** after a forced exit, all edits are back. Every state in 7.3 is reachable and tested. The tree stays responsive with 10,000 requests.

## Phase 3 – HTTP engine (implemented)

*D7 is settled as recommended: assertions come after 1.0.*

- ✔ Spike on reqwest limits, with a written result in [03](03-domain-model.md)
- ✔ Execution with streaming, cancellation, redirects, system proxy and TLS settings
- ✔ Default headers, text and form bodies, a basic response view
- ✔ Already from phase 4: chunked body storage and history with paging
- ✔ Variables with highlighting and popover
- ✔ Secrets and OS credential store **before** any authentication type
- ✔ Binary and multipart bodies, streamed from the database or from disk; HEX editor for files up to 64 KB
- ✔ Authentication: API key, Basic, Bearer, JWT, OAuth 2.0, OAuth 1.0
- ✔ Tabs for projects and collections: variables, default headers, description

**Exit:** tested against a local server for every method, body type and authentication type, with the official OAuth 1.0 and PKCE test vectors.
Canary secrets appear in no log, export or plain database column. A 5 GB upload runs with constant memory.

## Phase 4 – Response processing (implemented)

- Chunked body storage, history with paging, deletion, saved responses
- Viewers: text, JSON, XML, YAML, JavaScript, Markdown, HTML, images, HEX
- Type detection, header and timing views, storage overview with cleanup

**Exit:** a 5 GB response is received, stored, scrolled and exported with bounded memory. Malicious HTML samples cannot run scripts or
reach the application.

Measured with `examples/measure.rs` on a desktop computer: 5 GB received and stored in 61 s, saved to a file in 11 s and sent from disk in
6 s, with a peak of 23 MB of memory. Every part of the body is shown in less than 5 ms, and the 2.6 GB database opens in 35 ms.

## Phase 5 – Repository format (implemented)

- Read and write the format in [04](04-repository-format.md), including ZIP
- Export and import for projects, collections, requests and responses, with preview and duplicate handling
- Revisions in files; secret check on export. Tombstones are written by synchronization in phase 6
- cURL and Postman import

**Exit:** export, import and export again produce identical files. Damaged and hostile files are rejected without changing the database.

## Phase 6 – Synchronization (implemented, not yet tried with real accounts)

*Needs D9 for GitHub and GitLab sign-in; tokens work without it.*

1. Merge engine and in-memory provider with the simulator
2. Local folder and NAS, lock, conflict view; restoring an item whose deletion was synchronized, as a copy with new UUIDs
3. GitHub, then GitLab

**Exit:** the four guarantees in [05](05-synchronization.md) hold over at least 100,000 simulated runs. Two real computers sync through a NAS and
through GitHub, including interruption during upload.

100,000 simulated runs passed on 2026-12-29 (seeds 7000000 to 7099999, all four kinds of storage). Earlier long runs found rare cases in which
a saved change was lost, all of them after an item moved to another project or in folders that another program copies; each is fixed and has a
test. The runs with two real computers, a real NAS and real accounts are still to be done.

## Phase 7 – Cloud providers (folders done, Dropbox works)

*Needs D6, and registered OAuth apps.*

1. Folders that OneDrive, Dropbox, Google Drive or iCloud copy – done, see [06](06-storage-providers.md)
2. Backups into a folder – done
3. Dropbox through its API – done: contract suite against a simulated server, and tried by hand with a real account. Dropbox has to
   approve the application before everybody can sign in
4. OneDrive through its API, once an app is registered
5. Google Drive through its API, after the two-account spike

**Exit:** each provider passes the contract suite against a real account, and its guarantees match the table in [06](06-storage-providers.md).

## Phase 8 – Quality and release

- Performance measurements, dependency and license audit (`cargo deny` in CI), [user guide](../user-guide.md), [security](../../SECURITY.md)
- Accessibility: checked with axe in both themes; a test with real screen readers is still to be done
- Windows installer and portable build, Linux and macOS packages – built by `release.yml`. The Linux and macOS packages have not been
  tried by hand
- Release automation with GitHub Actions and checksums; a tag creates a draft release. Code signing if decided

**Exit:** a clean Windows machine can install, use and remove the app. The portable build writes nothing outside its folder, except for
secrets in the OS credential store.

`scripts/check-windows-packages.ps1` checks this on a clean CI machine for the installer, and for the application data folders of the portable
build.

## Working rules

- Small pull requests with tests; `main` always builds.
- A change to the schema or the file format needs a version step, a migration and a fixture.
- Deviations from these documents are corrected here in the same pull request.
- The first public preview is sensible after Phase 4: fully usable locally, with no sync yet.
