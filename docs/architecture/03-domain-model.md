# 3. Rust domain model

These types define both the JSON files and the `definition` columns. They contain data and validation only: no SQL, HTTP
or Tauri types.

## 3.1 Types

The types are in [`domain/model.rs`](../../crates/apioteam-core/src/domain/model.rs), and the TypeScript types are generated from
them. The rules behind them:

- `Project`, `Collection` and `Request` consist of the common metadata, name and order, and a content struct
  (`ProjectContent`, `CollectionContent`, `RequestContent`). Only the content is stored in `definition` and in drafts.
- `Extra` keeps the fields of a newer format, so that saving never drops them.
- Header, query and form fields are lists. Order and duplicates are preserved.
- The URL and the query are stored **exactly as typed**. The URL field is split at the first `?`; a fragment stays with
  the URL. Values from the table get `&` and `#` encoded (and `=` in names), because they would otherwise end the parameter.
  Everything else that is not allowed in a URL is encoded when sending.

## 3.2 Content hash

`content_hash` = BLAKE3 over the canonical JSON of an object (sorted keys, no insignificant whitespace), **without**
`revision`, `created_at`, `updated_at` and `updated_by`. Two clients that make the same edit independently therefore get
the same hash, and no conflict is reported.

## 3.3 Variable resolution

1. Look in the collection, then in the project. The first match wins.
2. Values may contain further variables. A cycle is an error that names the variables involved.
3. Resolution happens in memory when sending. The stored request is never changed.
4. Values are inserted **before** URL and form encoding, so special characters are encoded correctly. In text bodies they
   are inserted verbatim.
5. Binary bodies are never searched for variables.
6. The resolver records which outputs contained secrets. This drives redaction of the stored `sent` request and of logs.

## 3.4 Secrets

- A credential field accepts a pure variable reference (`{{token}}`) or a literal. A literal is encrypted at once and the
  definition keeps only its `secret_ref`.
- Variables have a "secret" switch with the same effect.
- Another client sees that a value is required, but not the value. The UI shows "needs a value on this device".
- Types that hold resolved values have no `Debug`, so they cannot reach a log by accident.
- A secret never changes: new text becomes a new `secret_ref`. Drafts, undo and copies therefore need no special treatment.
  Unused secrets are removed when a database is opened.
- They are encrypted with AES-256-GCM-SIV. The ID is authenticated, so entries cannot be exchanged. If the key exists but
  cannot be read, it is never replaced; secrets then last for the session, and the interface says so.
- Text typed into the interface must not be remembered by the web view. Its form autofill is switched off, because it stored
  tokens in plain text.
- Secrets typed in ordinary places, such as an `Authorization` header or a password in a URL, trigger a warning on commit
  and on export, with a one-click move into a secret.

## 3.5 HTTP execution

The engine takes a resolved request and emits events: `started`, `headers`, `progress`, `finished`.

- Redirects are followed by our engine, not by reqwest. Each hop can be shown, and credentials are dropped when the origin
  changes.
- Automatic decompression in reqwest is off, so the original headers survive. Our code decodes the stream.
- Cancelling keeps what has already arrived.
- OAuth callbacks use a listener on `127.0.0.1` with a random port, checked `state`, PKCE, a time limit, and the system browser.
- Switching off TLS verification is possible per request and always visibly marked.

**Default headers.** Host, User-Agent, Accept, Accept-Encoding, Connection, and with a body Content-Type and Content-Length are
added automatically and shown in the interface. All can be replaced. Host, Accept and Content-Length cannot be removed.

**Limits of reqwest**, checked at the start of phase 3: raw header bytes are available. `Accept` is always sent, header
names are normalized (`X-Api-Key`), and there is no timing of the connection phases. None of this justifies an HTTP client of our
own; if that changes, only the `http` module is affected.

**Headers** come from the request, then from the default headers of the project, then from the authentication, then from the
automatic ones. The first with a name wins.

**OAuth 2.0.** Tokens belong to the settings (flow, URLs, client, scopes), not to a request, so several requests share one sign-in.
They are stored as secrets and renewed 30 seconds before they expire. The client secret is sent in the `Authorization` header
and, if the server rejects that, in the body.

**History.** `sent` never contains credentials: known secrets and the values of headers and parameters whose names suggest one
are replaced by `[redacted]`. A server that repeats a secret in its answer is beyond this protection.
