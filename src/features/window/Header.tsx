import { useCallback, useState, type MouseEvent } from "react";
import type { DatabaseInfo, TreeNode } from "../../api";
import { Menu } from "../../components/Menu";
import { Picker } from "../../components/Picker";
import type { Point } from "../../components/Popup";
import { useApp } from "../../state/app";
import { isSpecial, parentForNew, useLibrary } from "../../state/library";
import { comboFor } from "../../state/shortcuts";
import { useSync } from "../../state/sync";
import { count, useTransfer } from "../../state/transfer";
import { groupChildren, pathTo } from "../../state/tree";

const below = (event: MouseEvent<HTMLElement>): Point => {
  const box = event.currentTarget.getBoundingClientRect();
  return { x: box.left, y: box.bottom + 2 };
};

/** Where the user is, how to get elsewhere, and where the data lives. */
export function Header({ database }: { database: DatabaseInfo }) {
  const { active, tabs, openTab, closeTab } = useLibrary();
  const settingsActive = active === "settings";
  return (
    <header className="flex h-11 shrink-0 items-center gap-3 border-b border-line px-3">
      <Path />
      <NewMenu />
      <SyncStatus database={database} />
      <button
        type="button"
        aria-pressed={settingsActive}
        onClick={() => void (settingsActive && tabs.length > 0 ? closeTab("settings") : openTab("settings"))}
        className="rounded px-2 py-1 hover:bg-hover aria-pressed:bg-selected"
      >
        Settings
      </button>
    </header>
  );
}

/** Whether others have the same, and what stands in the way. */
function SyncStatus({ database }: { database: DatabaseInfo }) {
  const { repositories, conflicts, running, errors } = useSync();
  const openTab = useLibrary((state) => state.openTab);
  const waiting = repositories.reduce((sum, repository) => sum + repository.waiting, 0);
  const failed = repositories.find(({ id }) => errors[id]);
  const text =
    repositories.length === 0
      ? "On this computer"
      : running
        ? "Synchronizing…"
        : conflicts.length > 0
          ? count(conflicts.length, "conflict")
          : failed
            ? "Not synchronized"
            : waiting > 0
              ? `${waiting} waiting for sync`
              : "Synchronized";
  const problem = conflicts.length > 0 || failed;
  return (
    <button
      type="button"
      title={failed ? errors[failed.id]?.message : database.path}
      className={`rounded px-2 py-1 hover:bg-hover ${problem && !running ? "text-danger" : "text-muted"}`}
      onClick={() => void openTab("sync")}
    >
      {text}
    </button>
  );
}

const levels = ["project", "collection", "request"] as const;

/** Path of the active request, or of the selection while no request is open. */
function Path() {
  const { nodes, active, selected, select, openTab, showNothing } = useLibrary();
  const [open, setOpen] = useState<{ at: Point; level: number } | null>(null);
  const close = useCallback(() => setOpen(null), []);
  const path = pathTo(nodes, active && !isSpecial(active) ? active : selected);
  if (nodes.size === 0)
    return <p className="min-w-0 flex-1 truncate text-[15px] font-semibold">No projects yet</p>;

  const pick = (node: TreeNode) => {
    if (node.kind === "request") void openTab(node.id);
    else {
      select(node.id);
      void useApp.getState().setExpanded(node.id, true);
      // Leaves the open request, so that the path shows the choice.
      showNothing();
    }
  };

  return (
    <nav aria-label="Current location" className="flex min-w-0 flex-1 items-center text-[15px]">
      {levels.map((kind, level) => {
        const node = path[level];
        const parent = level === 0 ? null : path[level - 1]?.id;
        if (parent === undefined) return null;
        return (
          <div key={kind} className="flex min-w-0 items-center">
            {level > 0 && (
              <span aria-hidden="true" className="px-0.5 text-muted">
                ›
              </span>
            )}
            <button
              type="button"
              aria-haspopup="listbox"
              aria-label={`${kind}: ${node?.name ?? `Choose ${kind}`}`}
              className={`truncate rounded px-1.5 py-0.5 hover:bg-hover ${node ? "font-semibold" : "text-muted"}`}
              onClick={(event) => setOpen({ at: below(event), level })}
            >
              {node?.name ?? `Choose ${kind}`} <span className="text-[11px] text-muted">▾</span>
            </button>
            {open?.level === level && (
              <Picker
                at={open.at}
                label={`Find ${kind}`}
                items={groupChildren(nodes).get(parent) ?? []}
                current={node?.id}
                onPick={pick}
                onClose={close}
              />
            )}
          </div>
        );
      })}
    </nav>
  );
}

function NewMenu() {
  const library = useLibrary();
  const shortcuts = useApp((state) => state.preferences.shortcuts);
  const [at, setAt] = useState<Point | null>(null);
  const close = useCallback(() => setAt(null), []);
  const collection = parentForNew("request", library);
  const project = parentForNew("collection", library);
  return (
    <>
      <button
        type="button"
        aria-haspopup="menu"
        className="rounded border border-line bg-raised px-3 py-1 hover:border-muted"
        onClick={(event) => setAt(below(event))}
      >
        New <span className="text-[11px] text-muted">▾</span>
      </button>
      {at && (
        <Menu
          at={at}
          label="New"
          onClose={close}
          items={[
            {
              label: collection ? `Request in “${collection.name}”` : "Request (needs a collection)",
              hint: comboFor("new_request", shortcuts),
              disabled: !collection,
              run: () => void library.createItem("request"),
            },
            {
              label: project ? `Collection in “${project.name}”` : "Collection (needs a project)",
              hint: comboFor("new_collection", shortcuts),
              disabled: !project,
              run: () => void library.createItem("collection"),
            },
            {
              label: "Project",
              hint: comboFor("new_project", shortcuts),
              run: () => void library.createItem("project"),
            },
            "separator",
            { label: "Import…", run: () => useTransfer.getState().openImport() },
          ]}
        />
      )}
    </>
  );
}
