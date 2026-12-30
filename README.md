# ApiOTeam

A local-first desktop application for developing and testing HTTP APIs. No account, no mandatory cloud, no proprietary
data format.

**[Download](https://github.com/Harveyhase68/apioteam/releases)** for Windows, Linux and macOS, and see the
[user guide](docs/user-guide.md).

> **Status: first version.** It is used on Windows. The Linux and macOS packages are built and the tests pass there, but nobody has
> tried them by hand yet. Synchronization is tested with folders, simulated GitHub, GitLab and Dropbox servers and 100,000 simulated runs; keep a
> backup while it is new. The packages are not signed, so Windows and macOS show a warning.

## Available

- Projects, collections and requests in a local SQLite database
- Editing of method, URL, query and headers; drafts survive a crash and become permanent only when you save
- Tree with search, sorting and drag and drop; tabs; undo and redo; trash
- Sending over HTTP/1.1 and HTTP/2 with redirects, decompression, cancellation and visible default headers
- Variables for projects and collections
- API key, Basic, Bearer, JWT, OAuth 1.0 and OAuth 2.0, with credentials encrypted on this computer
- Text, form, multipart and file bodies; large files are streamed from disk
- Views for JSON, XML, YAML, JavaScript, HTML, Markdown, images and bytes; received pages are shown without scripts
- Response history without a size limit, kept responses, and an overview of used storage
- Export to a documented JSON format, as a folder or ZIP file; import with a preview, also of cURL commands and Postman
  collections
- Synchronization through GitHub, GitLab, Dropbox (for now only for accounts that the maintainer enables) or a folder, for example on a NAS or one that OneDrive, Dropbox, Google Drive or
  iCloud Drive copies. Nothing is overwritten silently: if two people change the same item, you compare both versions and
  choose
- Daily backups as ZIP files
- Configurable keyboard shortcuts, light and dark theme

## Planned

- Direct access to OneDrive and Google Drive without their desktop programs

Built with Rust, Tauri 2, React 19, TypeScript and SQLite.

## Documentation

- [User guide](docs/user-guide.md)
- [Security](SECURITY.md)

## Architecture

1. [Analysis, risks and decisions](docs/architecture/01-analysis-and-decisions.md) – start here
2. [Database](docs/architecture/02-database.md) and [schema](crates/apioteam-core/migrations/0001_initial.sql)
3. [Domain model](docs/architecture/03-domain-model.md)
4. [JSON repository format](docs/architecture/04-repository-format.md)
5. [Synchronization](docs/architecture/05-synchronization.md)
6. [Storage providers](docs/architecture/06-storage-providers.md)
7. [User interface](docs/architecture/07-user-interface.md)
8. [Implementation plan](docs/architecture/08-roadmap.md)

## Development

Requires [Rust](https://rustup.rs), Node.js 24 and the
[Tauri prerequisites](https://v2.tauri.app/start/prerequisites/) for your system.

```sh
npm install
npm run tauri dev      # run the application
cargo test --workspace # backend tests; also regenerates src/api/generated, so do not filter them
npm test               # interface tests
npm run lint
```

If a file named `portable.flag` is next to the executable, all data is kept in a `data` folder beside it.

| Folder | Content |
|---|---|
| `crates/apioteam-core` | All application logic, independent of the interface |
| `src-tauri` | Window and commands |
| `src` | React interface |

## License

[AGPL-3.0](LICENSE)
