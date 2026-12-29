# 7. User interface

## 7.1 Principles

1. **Always show where you are.** The path Project › Collection › Request is always visible for the active tab.
2. **Always show the state.** Every item has the same state marker in the tree, on its tab and in the header.
3. **Always show where data goes.** The storage location is named, not hidden behind a cloud icon.
4. **One place per task.** Settings of a project or collection open as a tab. Dialogs are for decisions only.

## 7.2 Main window

```text
┌──────────────────────────────────────────────────────────────────────────────────┐
│ Shop API ▾ › Orders ▾ › Create order ▾      [+ New ▾]      ⟳ GitHub · 2 waiting ⚙│
├───────────────────┬──────────────────────────────────────────────────────────────┤
│ Filter…           │ POST Create order ●  │ GET List orders  │ ⚙ Orders  │        │
│                   ├──────────────────────────────────────────────────────────────┤
│ ▾ Shop API        │ [POST ▾] [{{base_url}}/orders                     ] [ Send ] │
│   ▾ Orders        │ Query 1 · Headers 3 · Auth Bearer · Body JSON · Settings     │
│     POST Create ● ├──────────────────────────────┬───────────────────────────────┤
│     GET  List     │ {                            │ 201 Created · 84 ms · 311 B   │
│   ▸ Customers     │   "sku": "A-100",            │ Body · Headers · Timing       │
│ ▸ Billing API     │   "quantity": 2              │ [JSON ▾] [Pretty] [Save]      │
│                   │ }                            │ { "id": 981, … }              │
│                   │                              │                               │
│                   ├──────────────────────────────┴───────────────────────────────┤
│                   │ ▾ History                                                    │
│                   │ 201  84 ms   311 B  11:21:07                                 │
│ Trash             │ 500  1.2 s   2 KB   11:19:40                                 │
└───────────────────┴──────────────────────────────────────────────────────────────┘
```

- **Toolbar.** The path doubles as project, collection and request selection. "New" creates a project, collection or request. The sync area
  names the provider and the number of waiting items; clicking it opens details and conflicts.
- **Tree.** Virtualized. Context menu, inline rename, drag and drop, full keyboard operation.
- **Request and response** sit side by side, or stacked if the window is narrow or the user prefers it.
- **History.** Ten entries, more on scrolling. Resizable and collapsible. Selecting an entry shows it in the response area.
- Panel sizes and open tabs are restored at start.

## 7.3 State markers

Every state has a shape, a text label and a colour, so it never depends on colour alone.

| State | Marker | Meaning in the tooltip |
|---|---|---|
| New | `○` | Never saved |
| Modified | `●` | Draft kept on this computer, not saved yet |
| Saved | none | Saved on this computer |
| Waiting for sync | `↑` | Saved here, not yet on *GitHub* |
| Conflict | `!` | Changed in two places; needs your decision |

If several states apply, the marker shows the first of: conflict, new, modified, waiting. The tooltip names all of them.

## 7.4 Key flows

**Closing a modified tab.** *Save*, *Keep draft*, *Discard*, *Cancel*. Closing the application shows one list instead of
one dialog each. It names only requests edited since the start, because older drafts were kept on purpose. Discarding offers
*Undo* in a notification; when the application closes, it is final.

**Variables.** `{{name}}` is highlighted in every field: found in the collection, found in the project, or missing. Hovering shows value
and origin; secrets stay hidden. Clicking opens a popover to edit, create, delete or override in the collection.

**Large responses.** The viewer loads visible ranges only. Automatic formatting is skipped for very large bodies, and a button offers it. HEX and
raw text always work.

**HTML preview.** Sandboxed frame without scripts or access to the application. External resources load only after a click.

**Conflict.** Mine and theirs side by side for every field that differs, with the previous value where both sides changed it. The four choices of [05](05-synchronization.md) are buttons
with a sentence describing the result.

**First start.** The empty window offers the next step: create a project, then a collection, then a request. No sign-up, no tour, no sample
data to delete.

## 7.5 Undo

- Text fields: normal editor undo.
- Request changes: undo history per tab for the session, including changes to lists such as headers.
- Tree actions (delete, move, rename): undone in the backend, also offered in a notification after deletion.

## 7.6 Keyboard

| Action | Default | | Action | Default |
|---|---|---|---|---|
| Send | `CTRL+Enter` | | New request | `CTRL+N` |
| Save | `CTRL+S` | | New collection | `CTRL+SHIFT+N` |
| Close tab | `CTRL+W` | | New project | `CTRL+ALT+N` |
| Next tab | `CTRL+Tab` | | Quick open | `CTRL+P` |
| Previous tab | `CTRL+SHIFT+Tab` | | Reopen closed tab | `CTRL+SHIFT+T` |

All configurable, with a warning on duplicates. Combinations for typing and editing, such as `CTRL+C`, are refused. macOS uses
`CMD`, except for switching tabs. *Send* follows in phase 3.

## 7.7 Visual direction

- Quiet, neutral surfaces and one accent colour. Strong colours are reserved for HTTP methods, status and item state.
- A system sans-serif for the interface and a bundled open-licensed monospace font for technical content.
- Compact rows, separation by spacing and thin lines, no cards inside cards.
- Light, dark and system theme from one set of design tokens defined in Tailwind CSS 4.
- Target: WCAG 2.2 AA contrast, visible focus, screen reader names, respect for reduced motion.

## 7.8 Frontend structure

```text
src/
├── api/          generated types and typed command wrappers; the only place that calls Tauri
├── state/        stores: tree, tabs, drafts, sync status, preferences
├── features/     tree, request, response, history, variables, sync, settings
├── components/   buttons, fields, dialogs, split panes, virtual list
└── styles/       design tokens
```

- Components render state and call actions. Validation, variable resolution, merging and formatting of large bodies happen in Rust.
- Backend changes arrive as events that name the changed IDs; stores then reload only those.
- Bodies travel as raw bytes by range, never as one large JSON message.
- Tauri permissions are limited to the commands needed, with a strict content security policy.
