# 6. Storage providers

## 6.1 Interface

GitHub and GitLab can publish many files in one atomic commit; other providers write one file at a time. The interface
therefore works with whole change sets. The sync engine never needs to know which provider it is using.

```rust
pub struct Guarantees {
    /// All files of a change appear at once, or none.
    pub atomic: bool,
    /// Never two clients write at the same time.
    pub exclusive: bool,
    /// Another program copies the files between computers, one by one and in any order.
    pub copied: bool,
    pub max_file_size: Option<u64>,
}

#[async_trait]
pub trait StorageProvider: Send + Sync {
    fn guarantees(&self) -> Guarantees;
    /// A quick look for changes. `None` if there is no repository yet.
    async fn version(&self) -> Result<Option<Version>>;
    /// An incomplete listing must be an error.
    async fn list(&self) -> Result<Listing>;
    async fn read(&self, entry: &RemoteEntry, target: Target<'_>) -> Result<()>;
    /// `Stale` if something changed since the listing that the change was made for.
    async fn commit(&self, changes: ChangeSet) -> Result<CommitOutcome>;
}
```

Locks are an internal matter of `commit`, because Git providers need none. Providers that store single files implement the smaller
`FileStore` (list, read, conditional write, delete); `FileProvider` adds the lock, its renewal and the order of uploads.
The full definitions are in `crates/apioteam-core/src/sync/provider.rs` and `files.rs`.

All providers must pass the **same contract test suite**, against simulated servers in CI and against real test accounts before a release.

## 6.2 Guarantees by provider

| Provider | Publishing | Lock | Basis |
|---|---|---|---|
| Local folder | Temporary file, then atomic rename | Exclusive: file created with "create new" | OS |
| NAS / share | As local | Exclusive on SMB; depends on the server for NFS | Test on real devices |
| GitHub | Atomic: blobs, tree and commit, then non-forced ref update | Not needed | Documented |
| GitLab | Atomic: one commit with many actions; every push replaces the manifest, whose `last_commit_id` must match | Not needed | Documented; test the behaviour for *newly created* files |
| OneDrive | `If-Match`; mismatch returns 412 | Exclusive: create, fail if present | `If-Match` documented; test creation |
| Dropbox | `update(rev)` with `strict_conflict` fails on mismatch | Exclusive: `add` with `strict_conflict` | Documented; tested against a simulated server, and by hand with a real account |
| Google Drive | Best effort | Best effort | No conditional write found in the v3 documentation |
| iCloud Drive | Best effort | Best effort | Folder synced by Apple's software; no public API found |

"Test" means that the contract suite must prove the behaviour before the provider ships. If it fails, the provider is
downgraded to best effort and labelled accordingly.

## 6.3 Provider notes

**GitHub and GitLab.** Uses the REST API, so Git need not be installed. One sync is one commit. The user picks the branch.
Self-hosted GitLab works through a configurable address. Files larger than 100 MB are skipped with a visible notice. More than 100 changed
files are fetched as one ZIP archive, whose files are verified by their Git hash. Git history keeps old content, so **a deleted object remains
retrievable there**, and the UI says so. The app does not create repositories, and warns when
connecting to a public one.

**Dropbox.** Every file is written with the revision that was read, so that the lock is not the only protection. The application has access
to its own folder only, which Dropbox does not let users share; it therefore connects the computers of one account. The refresh token is
stored as a secret, and access tokens stay in memory. The lock uses the time that Dropbox sends with every answer, because the clocks of the
computers can differ. Requests that Dropbox did not accept because it is busy are repeated; anything else is left to the next
synchronization. The browser returns to `http://localhost:47813/callback`, which is registered at Dropbox. The app key is in the source code:
it names the application and gives no access. Files are limited to 150 MB.

**Google Drive.** File names are not unique in a folder, so files are tracked by ID. For a lock, the client writes its own lock file, waits,
lists all lock files, and continues only if its own is the oldest. This narrows the race but cannot exclude it. The scope is
`drive.file`; see the team limitation in [01](01-analysis-and-decisions.md).

**Folders synced by another program** (iCloud, or OneDrive, Dropbox and Google Drive used as folders). This works without any sign-in and is
the way these services are supported today. Files arrive one by one and in any order, so:

- Every client has a lock file of its own; a shared one would arrive too late and only cause conflicts of its own.
- The version of the remote covers all files, not only the manifest, because the manifest can arrive before the files it describes.
- Conflict copies such as `<UUID> 2.json`, `<UUID>-COMPUTER.json` or `<UUID> (conflicted copy).json` are recognised. Their version goes to
  the trash, unless it is known anyway, and the file is removed. Copies of index files, tombstones and the manifest are removed.
- An item that was changed on one computer and moved to another project on another one has two files at different places. The one that is
  not used is treated like a conflict copy.
- Files are only deleted in the version that was read, because a newer one can arrive in between.
- If the program kept an older manifest, the client compares everything again instead of asking the user.
- Files that iCloud has not downloaded yet stop the sync. OneDrive and others download them when they are read.

The simulator covers this with a folder per client and a program that copies single files at random times.

**What best effort means for the user.** If two people sync within the same few seconds, one upload can replace the other
on the remote. The client whose upload was replaced still has its version and detects the loss on its next sync, see "Lost
pushes" in [05](05-synchronization.md). Until then, the edit is missing for everyone else. The UI recommends GitHub, GitLab,
OneDrive or a NAS for teams.

## 6.4 Backup

The destination is a folder, which can be on a network drive or in the folder of a cloud service. Once a day, if something changed, a ZIP
export with drafts and kept responses is written there, named by computer and time, with a configurable number kept. Only files that this
computer wrote are ever deleted. Backups never read from or merge with a sync repository. Restoring uses the normal import with its preview.

## 6.5 Credentials

- Tokens are stored as secrets (D5) and requested with the smallest usable scope.
- Sign-in uses the system browser with PKCE, or a device code where supported.
- Provider requests share the application's proxy and certificate settings.
- Disconnecting deletes the local tokens and revokes them where the provider allows it.
