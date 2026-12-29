# Security

## Report a problem

Please do not open a public issue. Contact the owner of this repository privately through GitHub.

## What ApiOTeam protects

- **Credentials** are encrypted with AES-256-GCM-SIV. The key is in the credential store of the operating system. They are neither
  exported nor synchronized, and there are no log files.
- **Received pages** are shown in an isolated frame without scripts, forms or access to the application. External contents load only on
  request.
- **Repositories and imports** are treated as untrusted: paths, sizes, IDs and formats are checked.
- **The interface** can only call the commands listed in `src-tauri/capabilities/default.json`.

## What it does not protect

- Values typed into normal fields, and responses, are stored readable in the database.
- A program that runs as your user can read the credential store.
- People with write access to a shared repository can change requests, including the address your credentials are sent to.
