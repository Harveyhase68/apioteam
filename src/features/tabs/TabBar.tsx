import { useEffect, useRef, useState, type KeyboardEvent, type PointerEvent } from "react";
import type { ObjectKind } from "../../api";
import { Method } from "../../components/Method";
import { StateMark } from "../../components/StateMark";
import { isSpecial, useLibrary } from "../../state/library";

const specialNames = { settings: "Settings", sync: "Synchronization", trash: "Trash" };
const kindNames: Partial<Record<ObjectKind, string>> = { project: "Project", collection: "Collection" };
const DRAG_THRESHOLD = 5;

export function TabBar() {
  const { nodes, tabs, active, openTab, closeTab, moveTab, stepTab } = useLibrary();
  const bar = useRef<HTMLDivElement>(null);
  const [dragging, setDragging] = useState<string | null>(null);
  // Arrow keys move the focus along with the active tab.
  useEffect(() => {
    if (bar.current?.contains(document.activeElement)) {
      bar.current.querySelector<HTMLElement>("[aria-selected=true]")?.focus();
    }
    // oxlint-disable-next-line react/exhaustive-effect-dependencies -- runs when another tab is shown
  }, [active]);
  if (tabs.length === 0) return null;

  const startDrag = (event: PointerEvent, tab: string) => {
    if (event.button !== 0) return;
    const startX = event.clientX;
    let moving = false;
    const move = (moved: globalThis.PointerEvent) => {
      if (!moving && Math.abs(moved.clientX - startX) < DRAG_THRESHOLD) return;
      moving = true;
      setDragging(tab);
      const boxes = [...(bar.current?.children ?? [])].map((child) => child.getBoundingClientRect());
      const from = useLibrary.getState().tabs.indexOf(tab);
      // Swap once the pointer has passed the middle of a neighbour.
      let to = from;
      boxes.forEach((box, index) => {
        const middle = box.left + box.width / 2;
        if (index < to && moved.clientX < middle) to = index;
        if (index > to && moved.clientX > middle) to = index;
      });
      if (to !== from) moveTab(tab, to);
    };
    const end = () => {
      window.removeEventListener("pointermove", move);
      window.removeEventListener("pointerup", end);
      window.removeEventListener("pointercancel", end);
      setDragging(null);
    };
    window.addEventListener("pointermove", move);
    window.addEventListener("pointerup", end);
    window.addEventListener("pointercancel", end);
  };

  const onKeyDown = (event: KeyboardEvent, tab: string) => {
    if (event.ctrlKey || event.metaKey || event.altKey) return;
    if (event.key === "ArrowRight") void stepTab(1);
    else if (event.key === "ArrowLeft") void stepTab(-1);
    else if (event.key === "Delete") void closeTab(tab);
    else if (event.key === "Enter" || event.key === " ") void openTab(tab);
    else return;
    event.preventDefault();
  };

  return (
    <div
      ref={bar}
      role="tablist"
      aria-label="Open items"
      className="flex shrink-0 overflow-x-auto border-b border-line bg-base"
    >
      {tabs.map((tab) => {
        const node = nodes.get(tab);
        const name = isSpecial(tab) ? specialNames[tab] : (node?.name ?? "");
        const isActive = tab === active;
        return (
          <div
            key={tab}
            ref={
              isActive
                ? (element) => element?.scrollIntoView?.({ block: "nearest", inline: "nearest" })
                : undefined
            }
            className={`flex max-w-56 min-w-28 shrink-0 items-center gap-1.5 border-r border-line pr-1 ${isActive ? "bg-panel shadow-[inset_0_2px_var(--accent)]" : "hover:bg-hover"} ${dragging === tab ? "opacity-60" : ""}`}
          >
            <div
              role="tab"
              tabIndex={isActive ? 0 : -1}
              aria-selected={isActive}
              aria-keyshortcuts="Delete"
              title={name}
              className="flex min-w-0 flex-1 items-center gap-1.5 py-1.5 pl-3 -outline-offset-2"
              onPointerDown={(event) => startDrag(event, tab)}
              onClick={() => void openTab(tab)}
              onAuxClick={(event) => {
                if (event.button === 1) void closeTab(tab);
              }}
              onKeyDown={(event) => onKeyDown(event, tab)}
            >
              {node?.method && <Method method={node.method} />}
              {node && node.kind !== "request" && <span className="text-muted">{kindNames[node.kind]}</span>}
              <span className="truncate">{name}</span>
              {node && <StateMark states={node.states} />}
            </div>
            <button
              type="button"
              tabIndex={-1}
              // For the mouse only: a tab list may only contain tabs, and they close with Delete.
              aria-hidden="true"
              title="Close"
              className="rounded px-1.5 text-muted hover:bg-selected hover:text-ink"
              onClick={() => void closeTab(tab)}
            >
              ×
            </button>
          </div>
        );
      })}
    </div>
  );
}
