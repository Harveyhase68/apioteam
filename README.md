# ApiOTeam

A local-first desktop application for developing and testing HTTP APIs. No account, no mandatory cloud, no proprietary
data format.

> **Status: architecture phase.** There is no application to download yet. The design is documented and open decisions
> are listed below.

## Planned

- Projects, collections and requests, stored locally in SQLite
- Variables at project and collection level, without environments
- Complete HTTP client with common authentication methods and large file support
- Response history with JSON, XML, HTML, image and HEX views
- A documented JSON format for export, backup and synchronization
- Optional sync through a folder, NAS, GitHub, GitLab, OneDrive, Dropbox, Google Drive or iCloud Drive

Built with Rust, Tauri 2, React 19, TypeScript and SQLite.

## Architecture

1. [Analysis, risks and decisions](docs/architecture/01-analysis-and-decisions.md) – start here
2. [Database](docs/architecture/02-database.md) and [schema](docs/architecture/schema.sql)
3. [Domain model](docs/architecture/03-domain-model.md)
4. [JSON repository format](docs/architecture/04-repository-format.md)
5. [Synchronization](docs/architecture/05-synchronization.md)
6. [Storage providers](docs/architecture/06-storage-providers.md)
7. [User interface](docs/architecture/07-user-interface.md)
8. [Implementation plan](docs/architecture/08-roadmap.md)

## License

[AGPL-3.0](LICENSE)
