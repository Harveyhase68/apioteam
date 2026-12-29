import { expect, test } from "vitest";
import { node } from "../test-backend";
import { dropTarget, groupChildren, pathTo, visibleRows } from "./tree";

const nodes = new Map(
  [
    node("shop", "project", null, { created_at: 1 }),
    node("blog", "project", null, { created_at: 2 }),
    node("orders", "collection", "shop", { created_at: 1, sort: "manual" }),
    node("users", "collection", "shop", { created_at: 2, sort: "name" }),
    node("b", "request", "orders", { sort_key: "1", created_at: 1 }),
    node("a", "request", "orders", { sort_key: "2", created_at: 2 }),
    node("d", "request", "users", { created_at: 9 }),
    node("c", "request", "users", { created_at: 1 }),
  ].map((item) => [item.id, item]),
);
const children = groupChildren(nodes);
const all = new Set(["shop", "blog", "orders", "users"]);
const ids = (rows: ReturnType<typeof visibleRows>) => rows.map((row) => row.node.id);

test("each level is sorted by the mode of its parent", () => {
  expect(ids(visibleRows(children, all, ""))).toEqual([
    "blog",
    "shop",
    "users",
    "c",
    "d",
    "orders",
    "b",
    "a",
  ]);
});

test("collapsed items hide what is inside", () => {
  expect(ids(visibleRows(children, new Set(["orders"]), ""))).toEqual(["blog", "shop"]);
});

test("a filter shows matches with their path, and everything inside a match", () => {
  expect(ids(visibleRows(children, new Set(), "D"))).toEqual(["shop", "users", "d", "orders", "b", "a"]);
  expect(ids(visibleRows(children, new Set(), "üsers"))).toEqual(["shop", "users", "c", "d"]);
  expect(ids(visibleRows(children, new Set(), "nothing"))).toEqual([]);
});

test("the path starts with the project", () => {
  expect(pathTo(nodes, "a").map((item) => item.id)).toEqual(["shop", "orders", "a"]);
  expect(pathTo(nodes, null)).toEqual([]);
});

test("dropping puts items between others or into a container", () => {
  const rows = visibleRows(children, all, "");
  const drop = (dragged: string, on: string, upper: boolean) =>
    dropTarget(rows, children, nodes.get(dragged)!, ids(rows).indexOf(on), upper);
  expect(drop("c", "b", true)).toMatchObject({ parent: "orders", position: { type: "before", id: "b" } });
  expect(drop("c", "b", false)).toMatchObject({ parent: "orders", position: { type: "before", id: "a" } });
  expect(drop("c", "a", false)).toMatchObject({ parent: "orders", position: { type: "last" } });
  expect(drop("b", "a", false)).toMatchObject({ position: { type: "last" } });
  expect(drop("c", "orders", true)).toMatchObject({ parent: "orders", edge: "inside" });
  expect(drop("orders", "blog", false)).toMatchObject({ parent: "blog", edge: "inside" });
  expect(drop("c", "users", true)).toBeNull();
  expect(drop("c", "shop", true)).toBeNull();
  expect(drop("orders", "a", true)).toBeNull();
  expect(drop("a", "a", true)).toBeNull();
});
