# 4. JSON repository format, version 1

The same format is used for synchronization, backup, and import/export.

## 4.1 Layout

```text
repository/
├── repository.json                      manifest; always written last
├── locks/
│   └── repository.lock                  only while a client is synchronizing
├── projects/
│   └── <project-id>/
│       ├── project.json
│       ├── index.json                   object list with revisions and hashes
│       ├── collections/<collection-id>.json
│       ├── requests/<request-id>.json
│       ├── responses/<response-id>.json only if response sync is enabled
│       └── assets/<blake3-hex>.bin      request files and response bodies
└── tombstones/<object-id>.json
```

- File names are UUIDs or hashes, so renaming an object never moves a file, and every name is valid on every system.
- Assets are immutable and named by their hash. Identical content within a project is stored once.
- `index.json` lets a client find changed objects without downloading every file. `repository.json` contains the hash of
  each index. Replacing the manifest therefore publishes the whole new state in one step.

## 4.2 Rules for all files

- UTF-8, no BOM, LF line endings, two-space indentation, fixed field order, final newline.
- Every file starts with `format_version` and `type`.
- Timestamps are RFC 3339 in UTC. Hashes are written `blake3:<hex>`.
- Unknown fields are preserved when a file is rewritten.
- A **higher** `format_version` than supported makes the repository read-only for that client, with a request to update.
- Absolute local paths and secret values are never written.

## 4.3 Examples

`repository.json`

```json
{
  "format_version": 1,
  "type": "repository",
  "repository_id": "019b6a10-3c00-7a11-8b22-5f0c3d9e1a01",
  "global_revision": 42,
  "commit_id": "019b6a55-9d10-7c3e-9f41-2b7a6c8d0e02",
  "recent_commits": ["019b6a40-8c00-7b2d-8e30-1a695b7c9d10"],
  "updated_at": "2026-12-29T11:30:00Z",
  "projects": {
    "019b6a11-1a00-7b21-8c33-6a1d4e0f2b03": "blake3:5a1e0c7d"
  },
  "clients": {
    "3f0d5b7e-6c1a-4e2b-9d8f-7a6b5c4d3e04": {
      "name": "Office PC",
      "last_synced_revision": 42,
      "last_seen_at": "2026-12-29T11:30:00Z"
    }
  }
}
```

`projects/<id>/index.json`

```json
{
  "format_version": 1,
  "type": "index",
  "project_id": "019b6a11-1a00-7b21-8c33-6a1d4e0f2b03",
  "objects": {
    "019b6a11-1a00-7b21-8c33-6a1d4e0f2b03": { "kind": "project", "revision": 3, "hash": "blake3:77ab01c2" },
    "019b6a12-2b00-7c31-8d44-7b2e5f1a3c05": { "kind": "collection", "revision": 1, "hash": "blake3:0c9d4e5f" },
    "019b6a13-3c00-7d41-8e55-8c3f6a2b4d06": { "kind": "request", "revision": 7, "hash": "blake3:e41b6a70" },
    "019b6a14-4d00-7e51-8f66-9d4a7b3c5e07": { "kind": "request", "revision": 5, "hash": null }
  }
}
```

`projects/<id>/project.json`

```json
{
  "format_version": 1,
  "type": "project",
  "id": "019b6a11-1a00-7b21-8c33-6a1d4e0f2b03",
  "revision": 3,
  "created_at": "2026-12-29T09:00:00Z",
  "updated_at": "2026-12-29T10:15:00Z",
  "updated_by": "3f0d5b7e-6c1a-4e2b-9d8f-7a6b5c4d3e04",
  "deleted": false,
  "name": "Shop API",
  "description": "",
  "sort_key": "",
  "variables": [
    { "name": "base_url", "value": "https://api.example.com" },
    { "name": "token", "value": { "secret_ref": "019b6a20-5e00-7f61-9a77-0e5b8c4d6f08" } }
  ],
  "settings": { "sort": "newest", "default_headers": [] }
}
```

`projects/<id>/requests/<id>.json`

```json
{
  "format_version": 1,
  "type": "request",
  "id": "019b6a13-3c00-7d41-8e55-8c3f6a2b4d06",
  "revision": 7,
  "created_at": "2026-12-29T09:05:00Z",
  "updated_at": "2026-12-29T11:20:00Z",
  "updated_by": "3f0d5b7e-6c1a-4e2b-9d8f-7a6b5c4d3e04",
  "deleted": false,
  "collection_id": "019b6a12-2b00-7c31-8d44-7b2e5f1a3c05",
  "name": "Create order",
  "sort_key": "",
  "method": "POST",
  "url": "{{base_url}}/orders",
  "query": [
    { "name": "dry_run", "value": "true", "enabled": false }
  ],
  "headers": [
    { "name": "Accept", "value": "application/json", "enabled": true }
  ],
  "auth": { "type": "bearer", "token": "{{token}}" },
  "body": {
    "type": "text",
    "syntax": "json",
    "media_type": "application/json",
    "text": [
      "{",
      "  \"sku\": \"A-100\",",
      "  \"quantity\": 2",
      "}"
    ]
  },
  "settings": {
    "timeout_ms": null,
    "follow_redirects": null,
    "verify_tls": null,
    "literal_body": false,
    "removed_default_headers": []
  }
}
```

`projects/<id>/responses/<id>.json`

```json
{
  "format_version": 1,
  "type": "response",
  "id": "019b6a30-6f00-7a71-8b88-1f6c9d5e7a09",
  "request_id": "019b6a13-3c00-7d41-8e55-8c3f6a2b4d06",
  "name": "Created",
  "outcome": "completed",
  "error": null,
  "status": 201,
  "http_version": "HTTP/2",
  "sent": {
    "method": "POST",
    "url": "https://api.example.com/orders",
    "headers": [ { "name": "authorization", "value": "[redacted]" } ]
  },
  "headers": [ { "name": "content-type", "value": "application/json" } ],
  "content_type": "application/json",
  "wire_size": 128,
  "timing": { "total_us": 84210, "first_byte_us": 83900 },
  "received_at": "2026-12-29T11:21:07Z",
  "body": { "hash": "blake3:91fe22d0", "size": 311 }
}
```

`tombstones/<id>.json`

```json
{
  "format_version": 1,
  "type": "tombstone",
  "id": "019b6a14-4d00-7e51-8f66-9d4a7b3c5e07",
  "kind": "request",
  "project_id": "019b6a11-1a00-7b21-8c33-6a1d4e0f2b03",
  "revision": 5,
  "deleted": true,
  "deleted_at": "2026-12-29T11:00:00Z",
  "deleted_by": "3f0d5b7e-6c1a-4e2b-9d8f-7a6b5c4d3e04"
}
```

Hashes are shortened here. Text bodies are arrays of lines, because one long string with `\n` would be unreadable in the
file and in Git diffs.

## 4.4 Export and import

An export is a folder or a ZIP file in the layout above. Exporting one collection or request includes the project and
collection files above it, reduced to id and name and marked with `"partial": true`, so that an import knows where it belongs.
An existing container is not touched by such a file. By default an export contains what the user sees, including drafts.
Exports get a new `repository_id`; every other file is identical for identical content.

Before anything is written, an import shows a preview and validates every file.

| Situation | Offered actions |
|---|---|
| UUID unknown | Import |
| Same UUID, same content hash | Nothing to do |
| Same UUID, different content | Keep mine, take imported, or import as a copy (new UUID) |
| UUID belongs to a deleted object | Import as a copy, or skip |

Copying a container copies everything in it. Replaced versions go to the trash. Local objects are never deleted by an import.

An import runs in one transaction: it succeeds completely or changes nothing. ZIP entries that would leave the target
folder are rejected, as are links, missing or damaged assets, and references to objects that are not included.

**Other formats.** cURL commands and Postman collections (v2.0, v2.1) use the same preview. A Postman collection becomes a project, each folder with
requests a collection. Inherited authentication is written into the requests, credentials are encrypted at once, and the preview lists what is lost:
scripts, example responses and dynamic variables.

**Secret check.** Before an export, readable text in fields with names such as `Authorization` or `api_key` is listed. One click moves it into the
encrypted store. Free text and bodies are not searched.

Response history is off by default for exports. If it is included, `Set-Cookie` and authentication headers are redacted
unless the user decides otherwise, and a note explains that **bodies** may contain sensitive data that cannot be detected.
