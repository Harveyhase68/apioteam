import {
  useCallback,
  useEffect,
  useMemo,
  useRef,
  useState,
  type KeyboardEvent,
  type PointerEvent,
} from "react";
import type { SortMode, TreeNode } from "../../api";
import { Menu, type MenuItem } from "../../components/Menu";
import { Method } from "../../components/Method";
import type { Point } from "../../components/Popup";
import { StateMark } from "../../components/StateMark";
import { useApp } from "../../state/app";
import { useLibrary } from "../../state/library";
import { comboFor } from "../../state/shortcuts";
import { useTransfer } from "../../state/transfer";
import { dropTarget, groupChildren, pathTo, visibleRows, type Drop, type Row } from "../../state/tree";

const ROW_HEIGHT = 26;
const OVERSCAN = 10;
const DRAG_THRESHOLD = 5;

const sortLabels: Record<SortMode, string> = { newest: "Newest first", name: "Name", manual: "Manual order" };

/** Only the rows in view are rendered, so that the size of the library does not matter. */
export function ProjectTree() {
  const { nodes, selected, renaming, select, setRenaming, openTab, run, deleteItem } = useLibrary();
  const expandedList = useApp((state) => state.preferences.expanded);
  const setExpanded = useApp((state) => state.setExpanded);
  const [filter, setFilter] = useState("");
  const [menu, setMenu] = useState<{ at: Point; node: TreeNode } | null>(null);
  const scroller = useRef<HTMLDivElement>(null);
  const [view, setView] = useState({ top: 0, height: 600 });

  const children = useMemo(() => groupChildren(nodes), [nodes]);
  const expanded = useMemo(() => new Set(expandedList), [expandedList]);
  const rows = useMemo(() => visibleRows(children, expanded, filter), [children, expanded, filter]);
  const selectedIndex = rows.findIndex((row) => row.node.id === selected);

  // Show an item that was selected elsewhere or was just created.
  useEffect(() => {
    const path = pathTo(useLibrary.getState().nodes, selected).slice(0, -1);
    const open = new Set(useApp.getState().preferences.expanded);
    for (const node of path) if (!open.has(node.id)) void setExpanded(node.id, true);
  }, [selected, setExpanded]);
  useEffect(() => {
    const element = scroller.current;
    if (!element || selectedIndex < 0) return;
    const top = selectedIndex * ROW_HEIGHT;
    if (top < element.scrollTop) element.scrollTop = top;
    else if (top + ROW_HEIGHT > element.scrollTop + element.clientHeight) {
      element.scrollTop = top + ROW_HEIGHT - element.clientHeight;
    }
  }, [selectedIndex]);

  useEffect(() => {
    const element = scroller.current;
    if (!element) return;
    const observer = new ResizeObserver(() =>
      setView({ top: element.scrollTop, height: element.clientHeight }),
    );
    observer.observe(element);
    return () => observer.disconnect();
  }, []);

  const { drag, startDrag } = useTreeDrag(rows, children, scroller, (node, drop) => {
    void run({ type: "move", id: node.id, parent: drop.parent, position: drop.position });
  });

  const activate = (row: Row) => {
    select(row.node.id);
    if (row.expanded === null) void openTab(row.node.id);
    else void setExpanded(row.node.id, !row.expanded);
  };

  const onKeyDown = (event: KeyboardEvent) => {
    if (event.target !== event.currentTarget || event.ctrlKey || event.metaKey || event.altKey) return;
    const row = rows[selectedIndex];
    const go = (index: number) => {
      const target = rows[Math.max(0, Math.min(index, rows.length - 1))];
      if (target) select(target.node.id);
    };
    const page = Math.max(1, Math.floor(view.height / ROW_HEIGHT) - 1);
    const actions: Record<string, () => void> = {
      ArrowDown: () => go(selectedIndex + 1),
      ArrowUp: () => go(selectedIndex < 0 ? 0 : selectedIndex - 1),
      PageDown: () => go(selectedIndex + page),
      PageUp: () => go(selectedIndex - page),
      Home: () => go(0),
      End: () => go(rows.length - 1),
      ArrowRight: () => {
        if (row?.expanded === false) void setExpanded(row.node.id, true);
        else if (row?.expanded) go(selectedIndex + 1);
      },
      ArrowLeft: () => {
        if (row?.expanded && filter.trim() === "") void setExpanded(row.node.id, false);
        else if (row?.node.parent) select(row.node.parent);
      },
      Enter: () => row && activate(row),
      F2: () => row && setRenaming(row.node.id),
      Delete: () => row && void deleteItem(row.node.id),
      ContextMenu: () => {
        const box = scroller.current?.getBoundingClientRect();
        if (row && box) {
          const y = box.top + (selectedIndex + 1) * ROW_HEIGHT - (scroller.current?.scrollTop ?? 0);
          setMenu({ at: { x: box.left + 24, y }, node: row.node });
        }
      },
    };
    const action = actions[event.key === "F10" && event.shiftKey ? "ContextMenu" : event.key];
    if (!action) return;
    event.preventDefault();
    action();
  };

  const first = Math.max(0, Math.floor(view.top / ROW_HEIGHT) - OVERSCAN);
  const last = Math.min(rows.length, Math.ceil((view.top + view.height) / ROW_HEIGHT) + OVERSCAN);
  const visible = rows.slice(first, last);
  const closeMenu = useCallback(() => setMenu(null), []);

  return (
    <>
      <div className="p-2">
        <input
          type="search"
          aria-label="Filter projects"
          placeholder="Filter"
          value={filter}
          onChange={(event) => setFilter(event.target.value)}
          className="w-full rounded border border-line bg-panel px-2 py-1"
        />
      </div>
      <div
        ref={scroller}
        role="tree"
        aria-label="Projects"
        tabIndex={0}
        aria-activedescendant={
          selectedIndex >= first && selectedIndex < last ? `tree-${selected}` : undefined
        }
        className="min-h-0 flex-1 overflow-auto -outline-offset-2"
        onKeyDown={onKeyDown}
        onScroll={(event) =>
          setView({ top: event.currentTarget.scrollTop, height: event.currentTarget.clientHeight })
        }
      >
        <div className="relative" style={{ height: rows.length * ROW_HEIGHT }}>
          {visible.map((row, offset) => {
            const { node } = row;
            const index = first + offset;
            const drop = drag?.drop?.row === index ? drag.drop.edge : null;
            return (
              // A click must focus the tree, which handles the keys; rows come and go while scrolling.
              // oxlint-disable-next-line jsx-a11y/interactive-supports-focus -- see aria-activedescendant
              <div
                key={node.id}
                id={`tree-${node.id}`}
                role="treeitem"
                aria-level={row.level}
                aria-selected={node.id === selected}
                aria-expanded={row.expanded ?? undefined}
                style={{ top: index * ROW_HEIGHT, height: ROW_HEIGHT, paddingLeft: row.level * 14 - 4 }}
                className={`absolute inset-x-0 flex items-center gap-1.5 pr-2 hover:bg-hover aria-selected:bg-selected ${drag?.node.id === node.id ? "opacity-50" : ""} ${drop === "inside" ? "ring-2 ring-accent ring-inset" : ""}`}
                onPointerDown={(event) => startDrag(event, node)}
                onClick={() => {
                  if (renaming !== node.id) activate(row);
                }}
                onKeyDown={() => {}}
                onContextMenu={(event) => {
                  event.preventDefault();
                  select(node.id);
                  setMenu({ at: { x: event.clientX, y: event.clientY }, node });
                }}
              >
                {drop === "before" && <div className="absolute inset-x-1 -top-px h-0.5 bg-accent" />}
                {drop === "after" && <div className="absolute inset-x-1 -bottom-px h-0.5 bg-accent" />}
                {row.expanded === null ? (
                  <span className="w-10 text-right">
                    <Method method={node.method ?? ""} />
                  </span>
                ) : (
                  <span aria-hidden="true" className="w-3 text-center text-muted">
                    {row.expanded ? "▾" : "▸"}
                  </span>
                )}
                {renaming === node.id ? (
                  <NameField
                    name={node.name}
                    onDone={(name) => {
                      setRenaming(null);
                      if (name !== null && name.trim() !== node.name) {
                        void run({ type: "rename", id: node.id, name });
                      }
                      scroller.current?.focus();
                    }}
                  />
                ) : (
                  <span
                    className={`min-w-0 flex-1 truncate ${node.kind === "project" ? "font-semibold" : ""}`}
                    title={node.name}
                  >
                    {node.name}
                  </span>
                )}
                <StateMark states={node.states} />
              </div>
            );
          })}
        </div>
        {rows.length === 0 && filter.trim() !== "" && <p className="px-3 text-muted">Nothing found.</p>}
      </div>
      {menu && <Menu at={menu.at} label={menu.node.name} onClose={closeMenu} items={menuItems(menu.node)} />}
    </>
  );
}

function menuItems(node: TreeNode): (MenuItem | "separator")[] {
  const library = useLibrary.getState();
  const { shortcuts } = useApp.getState().preferences;
  const items: (MenuItem | "separator")[] = [];
  if (node.kind === "project") {
    const run = () => void library.createItem("collection");
    items.push({ label: "New collection", hint: comboFor("new_collection", shortcuts), run });
  }
  if (node.kind === "collection") {
    const run = () => void library.createItem("request");
    items.push({ label: "New request", hint: comboFor("new_request", shortcuts), run });
  }
  if (node.kind === "request")
    items.push({ label: "Open", hint: "Enter", run: () => void library.openTab(node.id) });
  else items.push({ label: "Variables and settings", run: () => void library.openTab(node.id) });
  items.push({ label: "Rename", hint: "F2", run: () => library.setRenaming(node.id) });
  items.push({ label: "Make a copy", run: () => void library.copyItem(node.id) });
  items.push({ label: "Export…", run: () => void useTransfer.getState().openExport(node.id) });
  if (node.sort) {
    items.push("separator");
    for (const sort of ["newest", "name", "manual"] as const) {
      items.push({
        label: sortLabels[sort],
        checked: node.sort === sort,
        run: () => {
          if (node.sort !== sort) void library.run({ type: "set_sort", id: node.id, sort });
        },
      });
    }
  }
  items.push("separator", {
    label: "Move to trash",
    hint: "Delete",
    run: () => void library.deleteItem(node.id),
  });
  return items;
}

/** Calls `onDone` once, with `null` if the user cancelled. */
function NameField({ name, onDone }: { name: string; onDone: (name: string | null) => void }) {
  const [value, setValue] = useState(name);
  const done = useRef(false);
  const finish = (result: string | null) => {
    if (done.current) return;
    done.current = true;
    onDone(result?.trim() ? result : null);
  };
  return (
    <input
      ref={(input) => {
        if (input && document.activeElement !== input && !done.current) {
          input.focus();
          input.select();
        }
      }}
      aria-label="Name"
      value={value}
      className="min-w-0 flex-1 rounded border border-accent bg-panel px-1 outline-none"
      onChange={(event) => setValue(event.target.value)}
      onBlur={() => finish(value)}
      onClick={(event) => event.stopPropagation()}
      onPointerDown={(event) => event.stopPropagation()}
      onKeyDown={(event) => {
        if (event.key === "Enter") finish(value);
        if (event.key === "Escape") finish(null);
      }}
    />
  );
}

interface Drag {
  node: TreeNode;
  drop: Drop | null;
}

/** Pointer events instead of HTML drag and drop, which web views handle differently. */
function useTreeDrag(
  rows: Row[],
  children: ReturnType<typeof groupChildren>,
  scroller: React.RefObject<HTMLDivElement | null>,
  onDrop: (node: TreeNode, drop: Drop) => void,
) {
  const [drag, setDrag] = useState<Drag | null>(null);
  const latest = useRef({ rows, children, onDrop });
  useEffect(() => {
    latest.current = { rows, children, onDrop };
  });

  const startDrag = (event: PointerEvent, node: TreeNode) => {
    if (event.button !== 0 || node.kind === "project") return;
    const start = { x: event.clientX, y: event.clientY };
    let current: Drag | null = null;

    const move = (moved: globalThis.PointerEvent) => {
      const element = scroller.current;
      if (!element) return;
      if (!current && Math.hypot(moved.clientX - start.x, moved.clientY - start.y) < DRAG_THRESHOLD) return;
      const box = element.getBoundingClientRect();
      if (moved.clientY < box.top + ROW_HEIGHT) element.scrollTop -= ROW_HEIGHT / 2;
      if (moved.clientY > box.bottom - ROW_HEIGHT) element.scrollTop += ROW_HEIGHT / 2;
      const inside =
        moved.clientX >= box.left &&
        moved.clientX <= box.right &&
        moved.clientY >= box.top &&
        moved.clientY <= box.bottom;
      const position = (moved.clientY - box.top + element.scrollTop) / ROW_HEIGHT;
      const index = Math.floor(position);
      const now = latest.current;
      const drop = inside ? dropTarget(now.rows, now.children, node, index, position - index < 0.5) : null;
      current = { node, drop };
      setDrag(current);
    };
    const end = (dropped: boolean) => {
      window.removeEventListener("pointermove", move);
      window.removeEventListener("pointerup", up);
      window.removeEventListener("pointercancel", cancel);
      window.removeEventListener("keydown", escape, true);
      if (current) {
        // The click that follows would open the item.
        window.addEventListener("click", suppress, { capture: true, once: true });
        setTimeout(() => window.removeEventListener("click", suppress, true), 0);
        if (dropped && current.drop) latest.current.onDrop(node, current.drop);
      }
      setDrag(null);
    };
    const suppress = (click: MouseEvent) => click.stopPropagation();
    const up = () => end(true);
    const cancel = () => end(false);
    const escape = (key: globalThis.KeyboardEvent) => {
      if (key.key === "Escape") end(false);
    };
    window.addEventListener("pointermove", move);
    window.addEventListener("pointerup", up);
    window.addEventListener("pointercancel", cancel);
    window.addEventListener("keydown", escape, true);
  };
  return { drag, startDrag };
}
