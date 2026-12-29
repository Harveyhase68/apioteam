import { expect, test } from "vitest";
import { comboOf, duplicates, isUsable } from "./shortcuts";

const press = (key: string, more: KeyboardEventInit = {}) =>
  comboOf(new KeyboardEvent("keydown", { key, ...more }));

test("names combinations in a fixed order", () => {
  expect(press("n", { ctrlKey: true })).toBe("Ctrl+N");
  expect(press("Tab", { ctrlKey: true, shiftKey: true })).toBe("Ctrl+Shift+Tab");
  expect(press("~", { ctrlKey: true, altKey: true, code: "KeyN" })).toBe("Ctrl+Alt+N");
  expect(press("Control", { ctrlKey: true })).toBeNull();
});

test("keys for typing and editing are refused", () => {
  for (const combo of ["A", "Shift+A", "Enter", "Ctrl+C", "Ctrl+Z", "Ctrl+Shift+Z"])
    expect(isUsable(combo)).toBe(false);
  for (const combo of ["Ctrl+K", "F5", "Shift+F5", "Alt+1"]) expect(isUsable(combo)).toBe(true);
});

test("finds commands with the same combination", () => {
  expect([...duplicates({})]).toEqual([]);
  expect([...duplicates({ save: "Ctrl+W" })]).toEqual(["save", "close_tab"]);
});
