import { clearMocks, mockIPC } from "@tauri-apps/api/mocks";
import { render, screen } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import { afterEach, beforeEach, expect, test } from "vitest";
import { App } from "./App";
import { useApp } from "./state/app";

type Handler = (args: Record<string, unknown>) => unknown;

/** Backend stand-in; a handler that is missing makes the call fail. */
function backend(handlers: Record<string, Handler>) {
  const calls: string[] = [];
  mockIPC((command, args) => {
    calls.push(command);
    const handler = handlers[command];
    if (!handler) throw new Error(`unexpected command ${command}`);
    return handler((args ?? {}) as Record<string, unknown>);
  });
  return calls;
}

const database = { path: "C:\\data\\apioteam.db", recovered: false, synced_by: null };
const initial = useApp.getState();

beforeEach(() => useApp.setState(initial, true));
afterEach(clearMocks);

test("applies and saves the theme", async () => {
  let saved: unknown;
  backend({
    open_database: () => database,
    get_preferences: () => ({ theme: "dark", layouts: {} }),
    set_preferences: ({ preferences }) => {
      saved = preferences;
    },
  });
  render(<App />);
  await userEvent.click(await screen.findByRole("button", { name: "Settings" }));
  expect(document.documentElement.dataset.theme).toBe("dark");
  await userEvent.click(screen.getByRole("radio", { name: "Light" }));
  expect(document.documentElement.dataset.theme).toBe("light");
  expect(saved).toEqual({ theme: "light", layouts: {} });
});

test("a missing database is explained and only replaced on request", async () => {
  const calls = backend({
    open_database: () => {
      throw { code: "database_missing", message: "No database file exists at E:\\a.db." };
    },
    create_database: () => database,
    get_preferences: () => ({ theme: "system", layouts: {} }),
  });
  render(<App />);
  expect((await screen.findByRole("alert")).textContent).toContain("E:\\a.db");
  expect(calls).not.toContain("create_database");
  await userEvent.click(screen.getByRole("button", { name: "Create new database" }));
  expect(await screen.findByText("No project open")).toBeTruthy();
});

test("a failed move is reported and the database stays open", async () => {
  backend({
    open_database: () => ({ ...database, synced_by: "OneDrive" }),
    get_preferences: () => ({ theme: "system", layouts: {} }),
    "plugin:dialog|save": () => "D:\\new.db",
    move_database: () => {
      throw { code: "target_exists", message: "D:\\new.db already exists." };
    },
  });
  render(<App />);
  await userEvent.click(await screen.findByRole("button", { name: "Settings" }));
  expect(screen.getByText(/synchronized by OneDrive/)).toBeTruthy();
  await userEvent.click(screen.getByRole("button", { name: "Move database…" }));
  expect((await screen.findByRole("alert")).textContent).toContain("already exists");
  expect(screen.getByText(database.path)).toBeTruthy();
});

test("the database is checked after a crash", async () => {
  backend({
    open_database: () => ({ ...database, recovered: true }),
    get_preferences: () => ({ theme: "system", layouts: {} }),
    check_database: () => "row missing from index",
  });
  render(<App />);
  expect((await screen.findByRole("alert")).textContent).toContain("row missing from index");
});
