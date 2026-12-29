import { mockIPC, mockWindows } from "@tauri-apps/api/mocks";
import type { Action, Applied, ItemState, RequestContent, ResponseInfo, TreeNode } from "./api";

type Handler = (args: Record<string, unknown>) => unknown;

const emptyLibrary: Record<string, Handler> = {
  repositories: () => [],
  conflicts: () => [],
  run_backup: () => null,
  backup: () => null,
  synced_by: () => null,
  storage: () => ({
    file_size: 1,
    free: 0,
    history_count: 0,
    history_size: 0,
    saved_count: 0,
    saved_size: 0,
    files_size: 0,
  }),
  load_tree: () => [],
  get_open_tabs: () => ({ items: [], active: null }),
  set_open_tabs: () => null,
};

/** Backend stand-in; a handler that is missing makes the call fail. */
export function backend(handlers: Record<string, Handler>) {
  const calls: string[] = [];
  const all = { ...emptyLibrary, ...handlers };
  mockWindows("main");
  mockIPC(
    (command, args) => {
      calls.push(command);
      const handler = all[command];
      if (!handler) throw new Error(`unexpected command ${command}`);
      return handler((args ?? {}) as Record<string, unknown>);
    },
    { shouldMockEvents: true },
  );
  return calls;
}

export const content = (url = ""): RequestContent & { kind: "request" } => ({
  kind: "request",
  method: "GET",
  url,
  query: [],
  headers: [],
  auth: { type: "none" } as unknown as RequestContent["auth"],
  body: { type: "none" } as unknown as RequestContent["body"],
  settings: {
    timeout_ms: null,
    follow_redirects: null,
    verify_tls: null,
    literal_body: false,
    removed_default_headers: [],
  },
});

export const node = (
  id: string,
  kind: TreeNode["kind"],
  parent: string | null,
  more: Partial<TreeNode> = {},
) =>
  ({
    id,
    kind,
    parent,
    name: id,
    sort_name: id.toLowerCase(),
    method: kind === "request" ? "GET" : null,
    sort: kind === "request" ? null : "newest",
    sort_key: id,
    created_at: 0,
    states: [],
    ...more,
  }) as TreeNode;

export const response = (id: string, more: Partial<ResponseInfo> = {}): ResponseInfo => ({
  id,
  request_id: "list",
  name: null,
  outcome: "completed",
  error: null,
  status: 200,
  http_version: "HTTP/1.1",
  sent: { method: "GET", url: "https://list.test/", headers: [{ name: "host", value: "list.test" }] },
  headers: [{ name: "content-type", value: "application/json" }],
  content_type: "application/json",
  wire_size: 7,
  body_size: 7,
  timing: { total_us: 84_000, first_byte_us: 80_000 },
  received_at: 1,
  ...more,
});

/**
 * A small library with drafts. The rules themselves are tested in the core;
 * this only gives the interface something to talk to.
 */
export function libraryBackend(nodes: TreeNode[], more: Record<string, Handler> = {}) {
  const tree = new Map(nodes.map((item) => [item.id, item]));
  const saved = new Map<string, RequestContent>();
  const drafts = new Map<string, RequestContent>();
  const actions: Action[] = [];
  const committed = (id: string) => saved.get(id) ?? content(`https://${id}.test`);
  const state = (id: string, states: ItemState[]) => {
    const next = { ...tree.get(id)!, states };
    tree.set(id, next);
    return next;
  };
  const text = (args: Record<string, unknown>) => String(args["id"]);

  const calls = backend({
    open_database: () => ({ path: "C:\\apioteam.db", recovered: false, synced_by: null }),
    get_preferences: () => ({ theme: "system", layouts: {}, expanded: [], shortcuts: {} }),
    set_preferences: () => null,
    flush_database: () => null,
    default_headers: () => [
      { name: "Host", value: "a.test", removable: false, state: "active" },
      { name: "User-Agent", value: "ApiOTeam", removable: true, state: "active" },
    ],
    response_history: () => ({ responses: [], more: false }),
    view_response: () => ({
      kind: "json",
      text: '{"a":1}',
      formatted: '{\n  "a": 1\n}',
      offset: 0,
      next: null,
      whole_possible: true,
    }),
    saved_responses: () => [],
    load_tree: () => [...tree.values()],
    get_content: (args) => drafts.get(text(args)) ?? committed(text(args)),
    scope: () => ({ collection: [], project: [], headers: [] }),
    save_draft: (args) => {
      drafts.set(text(args), args["content"] as RequestContent);
      return state(text(args), ["modified"]);
    },
    commit_item: (args) => {
      saved.set(text(args), drafts.get(text(args)) ?? committed(text(args)));
      drafts.delete(text(args));
      return state(text(args), []);
    },
    discard_draft: (args) => {
      drafts.delete(text(args));
      return state(text(args), []);
    },
    apply_action: ({ action }): Applied => {
      const change = action as Action;
      actions.push(change);
      if (change.type === "delete") {
        const item = tree.get(change.id)!;
        tree.delete(change.id);
        removed.set(change.id, item);
        return { id: change.id, updated: [], removed: [change.id], undo: { type: "restore", id: change.id } };
      }
      if (change.type === "restore") {
        const item = removed.get(change.id)!;
        tree.set(item.id, item);
        return { id: item.id, updated: [item], removed: [], undo: { type: "delete", id: item.id } };
      }
      if (change.type === "rename") {
        const old = tree.get(change.id)!;
        const item = { ...old, name: change.name, sort_name: change.name.toLowerCase() };
        tree.set(item.id, item);
        return { id: item.id, updated: [item], removed: [], undo: { ...change, name: old.name } };
      }
      if (change.type === "copy") {
        const source = tree.get(change.id)!;
        const item = { ...source, id: `created-${actions.length}`, name: `${source.name} - copy` };
        tree.set(item.id, item);
        return { id: item.id, updated: [item], removed: [], undo: { type: "delete", id: item.id } };
      }
      if (change.type === "create") {
        const item = node(`created-${actions.length}`, change.kind, change.parent, {
          name: change.name,
          states: ["new"],
        });
        tree.set(item.id, item);
        return { id: item.id, updated: [item], removed: [], undo: { type: "delete", id: item.id } };
      }
      throw new Error(`not simulated: ${change.type}`);
    },
    ...more,
  });
  const removed = new Map<string, TreeNode>();
  return { calls, saved, drafts, actions };
}
