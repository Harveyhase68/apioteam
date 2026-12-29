/** Pure functions over the rows of the project tree. */
import type { ItemState, ObjectKind, Position, SortMode, TreeNode } from "../api";

export type Nodes = ReadonlyMap<string, TreeNode>;
export type Children = ReadonlyMap<string | null, TreeNode[]>;

export interface Row {
  node: TreeNode;
  level: number;
  /** `null` for requests, which cannot be expanded. */
  expanded: boolean | null;
}

export const kindLabels: Record<ObjectKind, string> = {
  project: "project",
  collection: "collection",
  request: "request",
  response: "response",
};

const compare = (a: string | number, b: string | number) => (a < b ? -1 : a > b ? 1 : 0);

/** The backend sorts the same way when it switches to manual order. */
export function compareNodes(sort: SortMode) {
  return (a: TreeNode, b: TreeNode) => {
    if (sort === "name") return compare(a.sort_name, b.sort_name) || compare(a.id, b.id);
    if (sort === "manual") return compare(a.sort_key, b.sort_key) || compare(a.id, b.id);
    return compare(b.created_at, a.created_at) || compare(b.id, a.id);
  };
}

/** Sorted children by parent; projects are the children of `null`. */
export function groupChildren(nodes: Nodes): Children {
  const children = new Map<string | null, TreeNode[]>();
  for (const node of nodes.values()) {
    const siblings = children.get(node.parent);
    if (siblings) siblings.push(node);
    else children.set(node.parent, [node]);
  }
  for (const [parent, siblings] of children) {
    siblings.sort(compareNodes((parent && nodes.get(parent)?.sort) || "newest"));
  }
  return children;
}

/** Same folding as `sort_name` in the backend. */
export const fold = (text: string) => text.normalize("NFD").replace(/\p{M}/gu, "").toLowerCase();

/** The rows to display. A filter shows matches with everything above them. */
export function visibleRows(children: Children, expanded: ReadonlySet<string>, filter: string): Row[] {
  const wanted = fold(filter.trim());
  const rows: Row[] = [];
  const add = (parent: string | null, level: number, showAll: boolean): boolean => {
    let any = false;
    for (const node of children.get(parent) ?? []) {
      const matches = showAll || node.sort_name.includes(wanted);
      const isContainer = node.kind !== "request";
      const open = isContainer && (wanted !== "" || expanded.has(node.id));
      const index = rows.length;
      rows.push({ node, level, expanded: isContainer ? open : null });
      const below = open && add(node.id, level + 1, matches);
      if (matches || below) any = true;
      else rows.length = index;
    }
    return any;
  };
  add(null, 1, wanted === "");
  return rows;
}

/** The node and everything above it, starting with the project. */
export function pathTo(nodes: Nodes, id: string | null): TreeNode[] {
  const path: TreeNode[] = [];
  for (
    let node = id ? nodes.get(id) : undefined;
    node;
    node = node.parent ? nodes.get(node.parent) : undefined
  ) {
    path.unshift(node);
  }
  return path;
}

export interface Drop {
  parent: string;
  position: Position;
  /** Where to draw the marker. */
  row: number;
  edge: "before" | "after" | "inside";
}

/** What dropping `dragged` on a row means; `upper` is the upper half of the row. */
export function dropTarget(
  rows: Row[],
  children: Children,
  dragged: TreeNode,
  index: number,
  upper: boolean,
): Drop | null {
  const target = rows[index]?.node;
  if (!target || target.id === dragged.id) return null;
  const parentKind =
    dragged.kind === "request" ? "collection" : dragged.kind === "collection" ? "project" : null;
  if (target.kind === parentKind) {
    // Dropping on the current container would do nothing visible.
    if (target.id === dragged.parent) return null;
    return { parent: target.id, position: { type: "sorted" }, row: index, edge: "inside" };
  }
  if (target.kind !== dragged.kind || !target.parent) return null;
  if (upper) {
    return { parent: target.parent, position: { type: "before", id: target.id }, row: index, edge: "before" };
  }
  const siblings = (children.get(target.parent) ?? []).filter((node) => node.id !== dragged.id);
  const next = siblings[siblings.indexOf(target) + 1];
  const position: Position = next ? { type: "before", id: next.id } : { type: "last" };
  return { parent: target.parent, position, row: index, edge: "after" };
}

export const stateTexts: Record<ItemState, { mark: string; label: string; detail: string }> = {
  conflict: { mark: "!", label: "Conflict", detail: "Changed in two places; needs your decision" },
  new: { mark: "○", label: "New", detail: "Never saved" },
  modified: { mark: "●", label: "Modified", detail: "Draft kept on this computer, not saved yet" },
  waiting: { mark: "↑", label: "Waiting for sync", detail: "Saved on this computer, not synchronized yet" },
};
