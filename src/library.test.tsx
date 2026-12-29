import { EditorView } from "@codemirror/view";
import { act, fireEvent, render, screen, waitFor, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { beforeEach, expect, test } from "vitest";
import type { Variable } from "./api";
import { App } from "./App";
import { useApp } from "./state/app";
import { useLibrary } from "./state/library";
import { useNotice } from "./state/notice";
import { useResponses } from "./state/responses";
import { content, libraryBackend, node, response } from "./test-backend";

const initial = [
  useApp.getState(),
  useLibrary.getState(),
  useNotice.getState(),
  useResponses.getState(),
] as const;
beforeEach(() => {
  useApp.setState(initial[0], true);
  useLibrary.setState(initial[1], true);
  useNotice.setState(initial[2], true);
  useResponses.setState(initial[3], true);
});

const nodes = () => [
  node("shop", "project", null),
  node("orders", "collection", "shop"),
  node("list", "request", "orders", { created_at: 2 }),
  node("create", "request", "orders", { created_at: 1 }),
];
const open = { get_open_tabs: () => ({ items: ["list", "create"], active: "list" }) };

const url = () => screen.getByRole<HTMLInputElement>("textbox", { name: "URL" });
const tabNames = () =>
  within(screen.getByRole("tablist", { name: "Open items" }))
    .getAllByRole("tab")
    .map((tab) => tab.title);
const activeTab = () => screen.getAllByRole("tab", { selected: true })[0]?.title;

/**
 * Without layout every element is at 0,0, where the panel library takes a
 * click for a drag of its divider and prevents the focus.
 */
async function type(input: HTMLElement, text: string) {
  act(() => input.focus());
  await userEvent.keyboard(text);
}

/** The text in a code editor, which only renders what is visible. */
const code = (label: string) => EditorView.findFromDOM(screen.getByLabelText(label))?.state.doc.toString();

async function start(more = {}) {
  const library = libraryBackend(nodes(), more);
  render(<App />);
  await screen.findByRole("tree");
  return library;
}

test("edits become a draft and are committed only by saving", async () => {
  const library = await start(open);
  await type(url(), "/x");
  await waitFor(() => expect(library.drafts.get("list")?.url).toBe("https://list.test/x"));
  expect(library.saved.size).toBe(0);
  expect(await screen.findByText(/not saved yet/, { selector: "p" })).toBeTruthy();

  await userEvent.keyboard("{Control>}s{/Control}");
  await waitFor(() => expect(library.saved.get("list")?.url).toBe("https://list.test/x"));
  expect(await screen.findByText("Saved")).toBeTruthy();
});

test("saving right after typing includes the last character", async () => {
  const library = await start(open);
  await type(url(), "!{Control>}s{/Control}");
  await waitFor(() => expect(library.saved.get("list")?.url).toBe("https://list.test!"));
});

test("a draft that cannot be written is reported and keeps its tab open", async () => {
  await start({
    ...open,
    save_draft: () => {
      throw { code: "database", message: "The disk is full." };
    },
  });
  await type(url(), "/x");
  await userEvent.keyboard("{Control>}w{/Control}");
  expect((await screen.findByRole("alert")).textContent).toContain("The disk is full.");
  expect(tabNames()).toEqual(["list", "create"]);
  expect(url().value).toBe("https://list.test/x");
});

test.each([
  ["Save", { saved: true, draft: false, closed: true }],
  ["Keep draft", { saved: false, draft: true, closed: true }],
  ["Discard", { saved: false, draft: false, closed: true }],
  ["Cancel", { saved: false, draft: true, closed: false }],
])("closing a modified tab: %s", async (choice, expected) => {
  const library = await start(open);
  await type(url(), "/x");
  await userEvent.keyboard("{Control>}w{/Control}");
  const dialog = await screen.findByRole("dialog");
  await userEvent.click(within(dialog).getByRole("button", { name: choice }));
  await waitFor(() => {
    expect(screen.queryByRole("dialog")).toBeNull();
    expect(tabNames()).toEqual(expected.closed ? ["create"] : ["list", "create"]);
  });
  expect(library.saved.has("list")).toBe(expected.saved);
  expect(library.drafts.has("list")).toBe(expected.draft);
});

test("discarding can be undone", async () => {
  const library = await start(open);
  await type(url(), "/x");
  await userEvent.click(await screen.findByRole("button", { name: "Discard changes" }));
  await waitFor(() => expect(url().value).toBe("https://list.test"));
  await userEvent.click(screen.getByRole("button", { name: "Undo" }));
  await waitFor(() => expect(url().value).toBe("https://list.test/x"));
  expect(library.drafts.get("list")?.url).toBe("https://list.test/x");
});

test("undo in a request takes back typing as one step", async () => {
  await start(open);
  await type(url(), "/abc");
  await userEvent.keyboard("{Control>}z{/Control}");
  expect(url().value).toBe("https://list.test");
  await userEvent.keyboard("{Control>}y{/Control}");
  expect(url().value).toBe("https://list.test/abc");
});

test("query parameters and URL show the same thing", async () => {
  await start(open);
  await type(url(), "?a=1");
  expect(screen.getByRole<HTMLInputElement>("textbox", { name: "value 1" }).value).toBe("1");
  await type(screen.getByRole("textbox", { name: "name 2" }), "b");
  expect(url().value).toBe("https://list.test?a=1&b=");
  await userEvent.click(screen.getByRole("checkbox", { name: "Use a" }));
  expect(url().value).toBe("https://list.test?b=");
  await userEvent.click(screen.getByRole("button", { name: "Remove a" }));
  expect(url().value).toBe("https://list.test?b=");
});

test("tabs are switched, closed and reopened with the keyboard", async () => {
  await start(open);
  await userEvent.keyboard("{Control>}{Tab}{/Control}");
  await waitFor(() => expect(activeTab()).toBe("create"));
  await userEvent.keyboard("{Control>}w{/Control}");
  await waitFor(() => expect(tabNames()).toEqual(["list"]));
  await userEvent.keyboard("{Control>}{Shift>}t{/Shift}{/Control}");
  await waitFor(() => expect(tabNames()).toEqual(["list", "create"]));
});

test("the tree is used with the keyboard", async () => {
  const library = await start();
  const tree = screen.getByRole("tree");
  tree.focus();
  await userEvent.keyboard("{Home}{ArrowRight}{ArrowRight}{ArrowRight}{ArrowRight}{Enter}");
  await waitFor(() => expect(activeTab()).toBe("list"));
  tree.focus();
  await userEvent.keyboard("{F2}{Control>}a{/Control}all orders{Enter}");
  await waitFor(() => expect(library.actions).toEqual([{ type: "rename", id: "list", name: "all orders" }]));
  await waitFor(() => expect(document.activeElement).toBe(tree));
  await userEvent.keyboard("{Control>}z{/Control}");
  await waitFor(() => expect(library.actions.at(-1)).toMatchObject({ name: "list" }));
});

test("deleting closes the tab, and undo brings the request back", async () => {
  await start({ get_open_tabs: () => ({ items: ["list"], active: "list" }) });
  await waitFor(() => expect(screen.getAllByRole("treeitem")).toHaveLength(4));
  screen.getByRole("tree").focus();
  await userEvent.keyboard("{Delete}");
  await waitFor(() => expect(screen.queryByRole("tablist", { name: "Open items" })).toBeNull());
  expect(screen.getAllByRole("treeitem")).toHaveLength(3);
  await userEvent.click(screen.getByRole("button", { name: "Undo" }));
  await waitFor(() => expect(screen.getAllByRole("treeitem")).toHaveLength(4));
});

test("a click leaves the keyboard in the tree", async () => {
  await start();
  const tree = screen.getByRole("tree");
  await userEvent.click(within(tree).getByText("shop"));
  const row = within(tree).getByRole("treeitem", { name: /shop/ });
  // The nearest element that takes the focus on a click.
  expect(row.closest("[tabindex]")).toBe(tree);
});

test("a new request goes into the current collection, opens and is named", async () => {
  const library = await start(open);
  await userEvent.keyboard("{Control>}n{/Control}");
  const name = await screen.findByRole("textbox", { name: "Name" });
  expect(library.actions).toEqual([
    { type: "create", kind: "request", parent: "orders", name: "New request" },
  ]);
  await type(name, "Login{Enter}");
  await waitFor(() => expect(library.actions.at(-1)).toMatchObject({ type: "rename", name: "Login" }));
  await waitFor(() => expect(activeTab()).toBe("Login"));
});

test("a copy is made from the context menu and can be renamed at once", async () => {
  const library = await start(open);
  await userEvent.pointer({ keys: "[MouseRight]", target: screen.getByRole("treeitem", { name: /list/ }) });
  await userEvent.click(await screen.findByRole("menuitem", { name: "Make a copy" }));
  const name = await screen.findByRole<HTMLInputElement>("textbox", { name: "Name" });
  expect(name.value).toBe("list - copy");
  await type(name, "{Control>}a{/Control}other token{Enter}");
  await waitFor(() => expect(library.actions.at(-1)).toMatchObject({ type: "rename", name: "other token" }));
  await waitFor(() => expect(activeTab()).toBe("other token"));
});

test("quitting asks only about requests edited since the start", async () => {
  let destroyed = 0;
  const library = await start({ ...open, "plugin:window|destroy": () => void destroyed++ });
  await useLibrary.getState().requestWindowClose();
  expect(destroyed).toBe(1);
  await type(url(), "/x");
  await useLibrary.getState().requestWindowClose();
  await userEvent.click(await screen.findByRole("button", { name: "Keep draft" }));
  await waitFor(() => expect(destroyed).toBe(2));
  expect(library.drafts.has("list")).toBe(true);
});

test("a shortcut can be changed, and a double use is pointed out", async () => {
  await start(open);
  await userEvent.click(screen.getByRole("button", { name: "Settings" }));
  await userEvent.click(await screen.findByRole("button", { name: /^Change shortcut for Save,/ }));
  await userEvent.keyboard("{Control>}w{/Control}");
  expect(await screen.findAllByText("Used more than once")).toHaveLength(2);
  expect(tabNames()).toContain("Settings");
  expect(useApp.getState().preferences.shortcuts).toEqual({ save: "Ctrl+W" });
});

test("sending uses the unsaved edits and shows the response", async () => {
  let sentUrl: string | undefined;
  const library = await start({
    ...open,
    send_request: () => {
      sentUrl = library.drafts.get("list")?.url;
      return response("r1");
    },
  });
  await type(url(), "/x{Control>}{Enter}{/Control}");
  const panel = await screen.findByRole("region", { name: "Response" });
  expect(await within(panel).findByText("200 OK")).toBeTruthy();
  expect(sentUrl).toBe("https://list.test/x");
  expect(library.saved.size).toBe(0);
  await within(panel).findByLabelText("Response body");
  expect(code("Response body")).toBe('{\n  "a": 1\n}');
  await userEvent.click(within(panel).getByRole("button", { name: "Raw" }));
  await waitFor(() => expect(code("Response body")).toBe('{"a":1}'));
});

test("a running request can be cancelled", async () => {
  let finish: (value: unknown) => void;
  await start({
    ...open,
    send_request: () => new Promise((resolve) => (finish = resolve)),
    cancel_request: () =>
      finish(response("r1", { outcome: "cancelled", status: null, error: "Cancelled.", body_size: 0 })),
  });
  await userEvent.click(screen.getByRole("button", { name: "Send" }));
  await userEvent.click(await screen.findByRole("button", { name: "Cancel" }));
  expect(await screen.findByRole("button", { name: "Send" })).toBeTruthy();
  expect((await screen.findByRole("alert")).textContent).toBe("Cancelled.");
});

test("the history shows older responses and continues with the next page", async () => {
  await start({
    ...open,
    response_history: ({ after }: Record<string, unknown>) =>
      after
        ? { responses: [response("old", { status: 500 })], more: false }
        : { responses: [response("new")], more: true },
  });
  const history = await screen.findByRole("region", { name: "Response history" });
  await userEvent.click(await within(history).findByRole("button", { name: "Show older" }));
  await userEvent.click(await within(history).findByRole("button", { name: /^500/ }));
  expect(await screen.findByText("500 Internal Server Error")).toBeTruthy();
});

test("a default header can be switched off or replaced", async () => {
  const library = await start(open);
  await userEvent.click(screen.getByRole("tab", { name: "Headers" }));
  await userEvent.click(await screen.findByRole("checkbox", { name: "Send User-Agent" }));
  await waitFor(() =>
    expect(library.drafts.get("list")?.settings.removed_default_headers).toEqual(["User-Agent"]),
  );
  expect(screen.getByRole<HTMLInputElement>("checkbox", { name: "Send Host" }).disabled).toBe(true);
  await userEvent.click(screen.getByRole("button", { name: "Replace Host" }));
  expect(screen.getByRole<HTMLInputElement>("textbox", { name: "value 1" }).value).toBe("a.test");
});

test("the text of a body stays when its type changes", async () => {
  const library = await start(open);
  await userEvent.click(screen.getByRole("tab", { name: /^Body/ }));
  await userEvent.click(screen.getByRole("radio", { name: "JSON" }));
  await type(screen.getByRole("textbox", { name: "Body" }), "a{Enter}b");
  await userEvent.click(screen.getByRole("radio", { name: "Text" }));
  await waitFor(() =>
    expect(library.drafts.get("list")?.body).toMatchObject({
      type: "text",
      syntax: "text",
      text: ["a", "b"],
    }),
  );
});

const container = (variables: Variable[]) => ({
  kind: "collection",
  description: "",
  variables,
  settings: { sort: "newest" },
});

test("variables are marked and can be created where they are used", async () => {
  const saved: unknown[] = [];
  await start({
    ...open,
    scope: () => ({ collection: [], project: [{ name: "base", value: "https://x.test" }], headers: [] }),
    get_content: ({ id }: Record<string, unknown>) =>
      id === "list" ? content("{{base}}/{{nope}}") : container([]),
    save_draft: ({ id, content: draft }: Record<string, unknown>) => {
      saved.push([id, draft]);
      return node("orders", "collection", "shop", { states: ["modified"] });
    },
    commit_item: ({ id }: Record<string, unknown>) => {
      saved.push(id);
      return node("orders", "collection", "shop");
    },
  });
  await waitFor(() => {
    const marks = [...document.querySelectorAll("mark")];
    expect(marks.map((mark) => [mark.textContent, mark.dataset["known"]])).toEqual([
      ["{{base}}", "true"],
      ["{{nope}}", "false"],
    ]);
  });
  act(() => url().focus());
  url().setSelectionRange(12, 12);
  fireEvent.click(url());
  const popup = await screen.findByRole("region", { name: "Variable nope" });
  await type(within(popup).getByRole("textbox", { name: "Value" }), "7");
  await userEvent.click(within(popup).getByRole("button", { name: "Add to “orders”" }));
  await waitFor(() => expect(saved.length).toBe(2));
  expect(saved).toMatchObject([["orders", { variables: [{ name: "nope", value: "7" }] }], "orders"]);
});

test("a typed token is encrypted before it is stored or sent", async () => {
  const order: string[] = [];
  const library = await start({
    ...open,
    protect_secret: ({ text }: Record<string, unknown>) => {
      order.push(`protect ${String(text)}`);
      return { value: { secret_ref: "s1" }, permanent: true };
    },
    reveal_secret: () => "canary",
    send_request: () => {
      order.push(JSON.stringify(library.drafts.get("list")?.auth));
      return response("r1");
    },
  });
  await userEvent.click(screen.getByRole("tab", { name: /^Authentication/ }));
  await userEvent.selectOptions(screen.getByRole("combobox", { name: "Type" }), "bearer");
  await type(screen.getByLabelText("Token"), "canary{Control>}{Enter}{/Control}");
  await waitFor(() => expect(order.length).toBe(2));
  expect(order).toEqual(["protect canary", '{"type":"bearer","token":{"secret_ref":"s1"}}']);
});

test("a collection has its own tab with variables", async () => {
  const drafts: Record<string, unknown>[] = [];
  await start({
    get_content: () => container([{ name: "a", value: "1" }]),
    save_draft: ({ content: draft }: Record<string, unknown>) => {
      drafts.push(draft as Record<string, unknown>);
      return node("orders", "collection", "shop", { states: ["modified"] });
    },
    protect_secret: () => ({ value: { secret_ref: "s1" }, permanent: true }),
    reveal_secret: () => "1",
  });
  await act(() => useLibrary.getState().openTab("orders"));
  const table = await screen.findByRole("table", { name: "Variables" });
  await userEvent.click(within(table).getByRole("checkbox", { name: "Keep a secret" }));
  await type(within(table).getByLabelText("name 2"), "a");
  expect(within(table).getByText(/This name is used above/)).toBeTruthy();
  await waitFor(() =>
    expect(drafts.at(-1)?.["variables"]).toEqual([
      { name: "a", value: { secret_ref: "s1" } },
      { name: "a", value: "" },
    ]),
  );
});

test("a file is chosen for the body and can be edited as HEX", async () => {
  const added: unknown[] = [];
  const file = { asset_id: "f1", file_name: "a.bin", media_type: null, content: null };
  const library = await start({
    ...open,
    "plugin:dialog|open": () => "C:\\a.bin",
    add_file: (args: Record<string, unknown>) => {
      added.push(args);
      return file;
    },
    file_info: () => ({ size: 2, path: null }),
    read_file: () => new Uint8Array([1, 255]).buffer,
    add_file_bytes: (args: Record<string, unknown>) => {
      added.push(args["data"]);
      return { ...file, asset_id: "f2" };
    },
  });
  await userEvent.click(screen.getByRole("tab", { name: /^Body/ }));
  await userEvent.click(screen.getByRole("radio", { name: "File" }));
  await userEvent.click(screen.getByRole("button", { name: "Choose file…" }));
  await screen.findByText("a.bin");
  expect(added[0]).toEqual({ request: "list", path: "C:\\a.bin", copy: null });
  await userEvent.click(await screen.findByRole("button", { name: "Edit as HEX…" }));
  const bytes = await screen.findByRole<HTMLTextAreaElement>("textbox", { name: "Bytes as HEX" });
  expect(bytes.value).toBe("01 ff");
  await userEvent.clear(bytes);
  await type(bytes, "01 ff 0");
  const use = screen.getByRole<HTMLButtonElement>("button", { name: "Use these bytes" });
  expect(use.disabled).toBe(true);
  await type(bytes, "a");
  await userEvent.click(use);
  await waitFor(() => expect(library.drafts.get("list")?.body).toMatchObject({ file: { asset_id: "f2" } }));
  expect(added[1]).toEqual([1, 255, 10]);
});

test("a response can be kept under a name", async () => {
  let saved = false;
  const kept = response("r1", { name: "Example" });
  await start({
    ...open,
    response_history: () => ({ responses: saved ? [] : [response("r1")], more: false }),
    saved_responses: () => (saved ? [kept] : []),
    name_response: () => {
      saved = true;
      return kept;
    },
  });
  await userEvent.click(await screen.findByRole("button", { name: "Keep…" }));
  await type(screen.getByRole("textbox", { name: "Name" }), "Example{Enter}");
  expect(await screen.findByRole("button", { name: "Return to history" })).toBeTruthy();
  expect(screen.getByRole("button", { name: /Example/, current: true })).toBeTruthy();
});

test("an import is shown first, and different items are the user's decision", async () => {
  const items = [
    { id: "p", kind: "project", parent: null, name: "Shop", method: null, status: "same", partial: true },
    {
      id: "c",
      kind: "collection",
      parent: "p",
      name: "Old",
      method: null,
      status: "deleted",
      partial: false,
    },
    {
      id: "r1",
      kind: "request",
      parent: "c",
      name: "Inside",
      method: "GET",
      status: "deleted",
      partial: false,
    },
    {
      id: "r2",
      kind: "request",
      parent: "p",
      name: "Changed",
      method: "PUT",
      status: "different",
      partial: false,
    },
  ];
  let imported: unknown;
  await start({
    ...open,
    "plugin:dialog|open": () => "C:\\a.zip",
    inspect_import: () => ({
      items,
      responses: 0,
      missing_files: [],
      missing_secrets: ["Changed"],
      notes: ["A note."],
    }),
    import_items: (args: Record<string, unknown>) => {
      imported = args;
      return { added: 0, replaced: 1, copied: 2, responses: 0, first: null };
    },
  });
  await userEvent.click(screen.getByRole("button", { name: /^New/ }));
  await userEvent.click(await screen.findByRole("menuitem", { name: "Import…" }));
  await userEvent.click(screen.getByRole("button", { name: "Choose file…" }));
  const run = await screen.findByRole<HTMLButtonElement>("button", { name: "Import" });
  expect(run.disabled).toBe(true);
  expect(screen.getByText("Skipped with “Old”")).toBeTruthy();
  await userEvent.selectOptions(screen.getByLabelText("What to do with Old"), "Import as copy");
  expect(screen.getByText("Copied with “Old”")).toBeTruthy();
  await userEvent.selectOptions(screen.getByLabelText("What to do with Changed"), "Replace mine");
  await userEvent.click(run);
  expect(await screen.findByText("Import finished: 1 replaced, 2 added as copies.")).toBeTruthy();
  expect(imported).toEqual({
    source: { type: "file", path: "C:\\a.zip" },
    choices: { c: "copy", r2: "take" },
  });
});

test("readable credentials are encrypted before an export", async () => {
  let found = [{ item: "list", kind: "request", item_name: "List", place: "Header “X-Api-Key”" }];
  let exported: unknown;
  await start({
    ...open,
    check_export: () => ({
      credentials: found,
      missing_files: [],
      unsaved: 1,
      kept_responses: 0,
      history: 3,
    }),
    protect_credential: () => {
      found = [];
    },
    "plugin:dialog|save": () => "C:\\b.zip",
    export_items: (args: Record<string, unknown>) => {
      exported = args["options"];
      return { path: "C:\\b.zip", items: 1, responses: 0 };
    },
  });
  fireEvent.contextMenu(screen.getAllByRole("treeitem")[0]!);
  await userEvent.click(await screen.findByRole("menuitem", { name: "Export…" }));
  await userEvent.click(await screen.findByRole("button", { name: "Encrypt all" }));
  await waitFor(() => expect(screen.queryByText(/would be readable/)).toBeNull());
  await userEvent.click(await screen.findByRole("button", { name: "Export to file…" }));
  expect(await screen.findByText("1 item exported to C:\\b.zip")).toBeTruthy();
  expect(exported).toEqual({ zip: true, unsaved: true, responses: "none" });
});
