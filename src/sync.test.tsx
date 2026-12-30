import { act, render, screen, waitFor, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { beforeEach, expect, test } from "vitest";
import type { Comparison, Conflict, Repository, Resolution } from "./api";
import { App } from "./App";
import { useApp } from "./state/app";
import { useLibrary } from "./state/library";
import { useNotice } from "./state/notice";
import { useSync } from "./state/sync";
import { content, libraryBackend, node } from "./test-backend";

const initial = [useApp.getState(), useLibrary.getState(), useNotice.getState(), useSync.getState()] as const;
beforeEach(() => {
  useApp.setState(initial[0], true);
  useLibrary.setState(initial[1], true);
  useNotice.setState(initial[2], true);
  useSync.setState(initial[3], true);
});

const nodes = () => [
  node("shop", "project", null),
  node("private", "project", null),
  node("orders", "collection", "shop"),
  node("list", "request", "orders"),
];
const repository = (more: Partial<Repository> = {}): Repository => ({
  id: "team",
  name: "Team",
  place: { type: "github", repository: "me/apis", branch: "main" },
  client_name: "Laptop",
  automatic: false,
  last_synced_at: null,
  waiting: 0,
  projects: [{ id: "shop", share_responses: false }],
  ...more,
});
const report = { received: 0, deleted: 0, sent: 0, conflicts: 0, waiting: 0, notes: [] };

async function start(more = {}) {
  const library = libraryBackend(nodes(), more);
  render(<App />);
  await screen.findByRole("tree");
  return library;
}
/** See `library.test.tsx`: without layout, a click does not set the focus. */
async function type(input: HTMLElement, text: string) {
  act(() => input.focus());
  await userEvent.keyboard(text);
}
const click = async (name: string | RegExp) => userEvent.click(await screen.findByRole("button", { name }));

test("connecting asks for a token and shows what is there", async () => {
  let connected: unknown;
  await start({
    repositories: () => (connected ? [repository({ projects: [] })] : []),
    computer_name: () => "LAPTOP",
    connect_repository: (args: Record<string, unknown>) => {
      connected = args["new"];
      return { id: "team", public: false };
    },
    synchronize: () => report,
  });
  await click("On this computer");
  await click("Connect a repository…");
  const dialog = within(screen.getByRole("dialog"));
  const connect = dialog.getByRole<HTMLButtonElement>("button", { name: "Connect" });
  await type(dialog.getByLabelText(/^Repository/), "me/apis");
  expect(connect.disabled).toBe(true);
  await type(dialog.getByLabelText(/^Access token/), "abc");
  await userEvent.click(connect);
  await screen.findByRole("region", { name: "Team" });
  expect(connected).toEqual({
    name: "apis",
    place: { type: "github", repository: "me/apis", branch: "main" },
    token: "abc",
    client_name: "LAPTOP",
  });
});

test("Dropbox is connected by signing in", async () => {
  let connected: unknown;
  let finish: (value: unknown) => void = () => undefined;
  const library = await start({
    repositories: () => [],
    computer_name: () => "LAPTOP",
    connect_repository: (args: Record<string, unknown>) => {
      connected = args["new"];
      (args["steps"] as { onmessage: (step: unknown) => void }).onmessage({
        url: "https://x.test",
        code: null,
      });
      return new Promise((resolve) => (finish = resolve));
    },
    cancel_repository_sign_in: () => finish({ id: "team", public: false }),
    synchronize: () => report,
  });
  await click("On this computer");
  await click("Connect a repository…");
  const dialog = within(screen.getByRole("dialog"));
  await userEvent.click(dialog.getByRole("radio", { name: "Dropbox" }));
  expect(dialog.queryByLabelText(/^Access token/)).toBeNull();
  await click("Sign in and connect");
  await dialog.findByText(/Waiting for the browser/);
  expect(connected).toEqual({
    name: "Dropbox",
    place: { type: "dropbox", account: "" },
    token: null,
    client_name: "LAPTOP",
  });
  // Closing the dialog also stops waiting.
  await userEvent.click(dialog.getByRole("button", { name: "Cancel" }));
  await waitFor(() => expect(library.calls).toContain("cancel_repository_sign_in"));
});

test("received changes appear, but nothing that was typed is replaced", async () => {
  const open = { get_open_tabs: () => ({ items: ["list"], active: "list" }) };
  let received = false;
  const library = await start({
    ...open,
    repositories: () => [repository({ automatic: true })],
    get_content: (args: Record<string, unknown>) =>
      content(received ? "https://theirs.test" : `https://${String(args["id"])}.test`),
    synchronize: () => ({ ...report, received: 1 }),
  });
  await waitFor(() => expect(library.calls).toContain("synchronize"));
  const url = () => screen.getByRole<HTMLInputElement>("textbox", { name: "URL" }).value;
  received = true;
  // A draft that is not written yet stays.
  act(() => useLibrary.getState().edit("list", "url", { url: "https://typed.test" }));
  await act(() => useLibrary.getState().refresh());
  expect(url()).toBe("https://typed.test");
  await act(() => useLibrary.getState().flushDrafts());
  await act(() => useLibrary.getState().refresh());
  expect(url()).toBe("https://theirs.test");
});

test("both versions are compared field by field", async () => {
  let open: Conflict[] = [
    { id: "list", repository: "team", kind: "request", name: "List", reason: "both_modified", inside: 0 },
  ];
  const comparison: Comparison = {
    id: "list",
    kind: "request",
    name: "List",
    reason: "both_modified",
    fields: [
      { field: "name", base: "List", mine: "List", theirs: "All", changed_by: "theirs" },
      { field: "url", base: "a", mine: "b", theirs: "a", changed_by: "mine" },
    ],
  };
  const decisions: Resolution[] = [];
  await start({
    repositories: () => [repository()],
    conflicts: () => open,
    compare_versions: () => comparison,
    resolve_conflict: (args: Record<string, unknown>) => {
      decisions.push(args["resolution"] as Resolution);
      open = [];
      return null;
    },
  });
  await click("1 conflict");
  await click("Decide about List");
  const dialog = within(await screen.findByRole("dialog"));
  // What only one side changed is preselected.
  expect(dialog.getByRole<HTMLInputElement>("radio", { name: "Name: Theirs" }).checked).toBe(true);
  expect(dialog.getByRole<HTMLInputElement>("radio", { name: "URL: Mine" }).checked).toBe(true);
  await userEvent.click(dialog.getByRole("button", { name: "Use selected" }));
  await waitFor(() => expect(screen.queryByRole("dialog")).toBeNull());
  expect(decisions).toEqual([{ type: "merge", theirs: ["name"] }]);
  expect(screen.queryByRole("region", { name: "Conflicts" })).toBeNull();
});

test("readable credentials are pointed out before sharing", async () => {
  const assigned: unknown[] = [];
  const check = {
    credentials: [{ item: "private", item_name: "private", place: "Variable token" }],
    missing_files: [],
    unsaved: 0,
    kept_responses: 0,
    history: 0,
  };
  const library = await start({
    repositories: () => [repository()],
    check_export: () => check,
    protect_credential: () => null,
    assign_project: (args: Record<string, unknown>) => {
      assigned.push(args);
      return null;
    },
  });
  await click("Synchronized");
  await userEvent.selectOptions(screen.getByLabelText("Share a project through Team"), "private");
  await screen.findByText(/looks like credentials/);
  expect(assigned).toEqual([]);
  await click("Encrypt and share");
  await waitFor(() => expect(assigned).toEqual([{ project: "private", repository: "team" }]));
  expect(library.calls).toContain("protect_credential");
});

test("a failed synchronization is explained", async () => {
  await start({
    repositories: () => [repository({ automatic: true })],
    synchronize: () => {
      throw { code: "repository_changed", message: "The repository is older than before." };
    },
  });
  await click("Not synchronized");
  expect((await screen.findByRole("alert")).textContent).toContain("older than before");
  expect(screen.getByRole("button", { name: "Compare with it again" })).toBeTruthy();
});

test("a folder that another program copies is recognized", async () => {
  let connected: unknown;
  await start({
    computer_name: () => "LAPTOP",
    synced_by: (args: Record<string, unknown>) =>
      String(args["path"]).includes("OneDrive") ? "OneDrive" : null,
    connect_repository: (args: Record<string, unknown>) => {
      connected = args["new"];
      return { id: "team", public: false };
    },
    synchronize: () => report,
  });
  await click("On this computer");
  await click("Connect a repository…");
  const dialog = within(screen.getByRole("dialog"));
  await userEvent.click(dialog.getByRole("radio", { name: "Folder or network drive" }));
  await type(dialog.getByLabelText("Folder"), "C:/OneDrive/apis");
  await dialog.findByText(/^OneDrive copies/);
  await userEvent.click(dialog.getByRole("button", { name: "Connect" }));
  await waitFor(() =>
    expect(connected).toMatchObject({
      name: "apis",
      place: { type: "folder", path: "C:/OneDrive/apis", copied: true },
    }),
  );
});

test("a failure inside of a dialog is shown there, and the focus returns afterwards", async () => {
  await start({
    computer_name: () => "LAPTOP",
    connect_repository: () => {
      throw { code: "sync", message: "The access token is wrong." };
    },
  });
  await click("On this computer");
  const open = await screen.findByRole("button", { name: "Connect a repository…" });
  act(() => open.focus());
  await userEvent.keyboard("{Enter}");
  const dialog = within(await screen.findByRole("dialog"));
  await type(dialog.getByLabelText(/^Repository/), "me/apis");
  await type(dialog.getByLabelText(/^Access token/), "abc");
  await userEvent.click(dialog.getByRole("button", { name: "Connect" }));
  expect((await dialog.findByRole("alert")).textContent).toContain("token is wrong");
  await userEvent.click(dialog.getByRole("button", { name: "Cancel" }));
  expect(document.activeElement).toBe(open);
  expect(screen.getByRole("alert")).toBeTruthy();
});
