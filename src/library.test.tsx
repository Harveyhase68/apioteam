import { act, render, screen, waitFor, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { beforeEach, expect, test } from "vitest";
import { App } from "./App";
import { useApp } from "./state/app";
import { useLibrary } from "./state/library";
import { useNotice } from "./state/notice";
import { libraryBackend, node } from "./test-backend";

const initial = [useApp.getState(), useLibrary.getState(), useNotice.getState()] as const;
beforeEach(() => {
  useApp.setState(initial[0], true);
  useLibrary.setState(initial[1], true);
  useNotice.setState(initial[2], true);
});

const nodes = () => [
  node("shop", "project", null),
  node("orders", "collection", "shop"),
  node("list", "request", "orders", { created_at: 2 }),
  node("create", "request", "orders", { created_at: 1 }),
];
const open = { get_open_tabs: () => ({ requests: ["list", "create"], active: "list" }) };

const url = () => screen.getByRole<HTMLInputElement>("textbox", { name: "URL" });
const tabNames = () =>
  within(screen.getByRole("tablist", { name: "Open requests" }))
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
  await start({ get_open_tabs: () => ({ requests: ["list"], active: "list" }) });
  await waitFor(() => expect(screen.getAllByRole("treeitem")).toHaveLength(4));
  screen.getByRole("tree").focus();
  await userEvent.keyboard("{Delete}");
  await waitFor(() => expect(screen.queryByRole("tablist", { name: "Open requests" })).toBeNull());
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
  await userEvent.click(await screen.findByRole("button", { name: "Change shortcut for Save" }));
  await userEvent.keyboard("{Control>}w{/Control}");
  expect(await screen.findAllByText("Used more than once")).toHaveLength(2);
  expect(tabNames()).toContain("Settings");
  expect(useApp.getState().preferences.shortcuts).toEqual({ save: "Ctrl+W" });
});
