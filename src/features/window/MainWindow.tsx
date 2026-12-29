import { useCallback, useEffect, useState } from "react";
import { onCloseRequested, type DatabaseInfo } from "../../api";
import { Button } from "../../components/Button";
import { Panels } from "../../components/Panels";
import { Picker } from "../../components/Picker";
import { useApp } from "../../state/app";
import { isSpecial, parentForNew, useLibrary } from "../../state/library";
import { useResponses } from "../../state/responses";
import { useShortcuts, type Command } from "../../state/shortcuts";
import { useTransfer } from "../../state/transfer";
import { useAutomaticSync } from "../../state/sync";
import { pathTo } from "../../state/tree";
import { ContainerEditor } from "../container/ContainerEditor";
import { RequestEditor } from "../request/RequestEditor";
import { HistoryPanel } from "../response/HistoryPanel";
import { SettingsTab } from "../settings/SettingsTab";
import { CompareDialog } from "../sync/CompareDialog";
import { SyncTab } from "../sync/SyncTab";
import { TabBar } from "../tabs/TabBar";
import { ExportDialog } from "../transfer/ExportDialog";
import { ImportDialog } from "../transfer/ImportDialog";
import { TrashTab } from "../trash/TrashTab";
import { ProjectTree } from "../tree/ProjectTree";
import { ClosePrompt } from "./ClosePrompt";
import { Header } from "./Header";

export function MainWindow({ database }: { database: DatabaseInfo }) {
  const shortcuts = useApp((state) => state.preferences.shortcuts);
  const closePrompt = useLibrary((state) => state.closePrompt);
  const [quickOpen, setQuickOpen] = useState(false);
  const closeQuickOpen = useCallback(() => setQuickOpen(false), []);

  const runCommand = useCallback((command: Command) => {
    const library = useLibrary.getState();
    const { active } = library;
    const commands: Record<Command, () => unknown> = {
      new_project: () => library.createItem("project"),
      new_collection: () => library.createItem("collection"),
      new_request: () => library.createItem("request"),
      send: () =>
        active && library.nodes.get(active)?.kind === "request" && useResponses.getState().send(active),
      save: () => active && !isSpecial(active) && library.commit(active),
      next_tab: () => library.stepTab(1),
      previous_tab: () => library.stepTab(-1),
      close_tab: () => active && library.closeTab(active),
      reopen_tab: () => library.reopenTab(),
      quick_open: () => setQuickOpen(true),
    };
    void commands[command]();
  }, []);
  const transfer = useTransfer((state) => state.dialog);
  const comparing = useLibrary((state) => state.comparing);
  const free = closePrompt === null && transfer === null && comparing === null;
  useAutomaticSync(database.path);
  useShortcuts(shortcuts, runCommand, free);
  useUndoKeys(free);

  useEffect(() => {
    const listening = onCloseRequested(() => void useLibrary.getState().requestWindowClose());
    return () => void listening.then((stop) => stop());
  }, []);

  return (
    <div className="flex h-full flex-col">
      <Header database={database} />
      <main className="min-h-0 flex-1">
        <h1 className="sr-only">ApiOTeam</h1>
        <Panels
          id="window"
          direction="horizontal"
          panels={[
            { id: "projects", size: 22, minSize: 180, collapsible: true, content: <Sidebar /> },
            { id: "work", size: 78, minSize: 380, content: <WorkArea database={database} /> },
          ]}
        />
      </main>
      {quickOpen && <QuickOpen onClose={closeQuickOpen} />}
      {closePrompt && <ClosePrompt prompt={closePrompt} />}
      {comparing && <CompareDialog key={comparing} id={comparing} />}
      {transfer?.type === "import" && <ImportDialog />}
      {transfer?.type === "export" && <ExportDialog root={transfer.root} />}
    </div>
  );
}

/** CTRL+Z in a request undoes edits there, elsewhere changes to the tree. */
function useUndoKeys(enabled: boolean) {
  useEffect(() => {
    const listener = (event: KeyboardEvent) => {
      if (!enabled || !(event.ctrlKey || event.metaKey) || event.altKey) return;
      const key = event.key.toLowerCase();
      const redo = key === "y" || (key === "z" && event.shiftKey);
      if (!redo && key !== "z") return;
      const target = event.target instanceof Element ? event.target : null;
      const library = useLibrary.getState();
      const editor = target?.closest("[data-item]")?.getAttribute("data-item");
      if (editor) {
        event.preventDefault();
        if (redo) library.redoEdit(editor);
        else library.undoEdit(editor);
      } else if (!target?.matches("input, textarea")) {
        event.preventDefault();
        void (redo ? library.redoAction() : library.undoAction());
      }
    };
    window.addEventListener("keydown", listener);
    return () => window.removeEventListener("keydown", listener);
  }, [enabled]);
}

function Sidebar() {
  const empty = useLibrary((state) => state.nodes.size === 0);
  const { active, openTab } = useLibrary();
  return (
    <div className="flex h-full flex-col">
      {empty ? <p className="flex-1 p-3 text-muted">Your projects appear here.</p> : <ProjectTree />}
      <button
        type="button"
        aria-pressed={active === "trash"}
        className="border-t border-line px-3 py-1.5 text-left -outline-offset-2 hover:bg-hover aria-pressed:bg-selected"
        onClick={() => void openTab("trash")}
      >
        Trash
      </button>
    </div>
  );
}

function WorkArea({ database }: { database: DatabaseInfo }) {
  const active = useLibrary((state) => state.active);
  const kind = useLibrary((state) => (state.active ? state.nodes.get(state.active)?.kind : undefined));
  const tabs = <Tabs database={database} />;
  if (active === null || kind !== "request") return tabs;
  return (
    <Panels
      id="work"
      direction="vertical"
      panels={[
        { id: "editor", size: 72, minSize: 200, content: tabs },
        {
          id: "history",
          size: 28,
          minSize: 72,
          collapsible: true,
          content: <HistoryPanel request={active} />,
        },
      ]}
    />
  );
}

function Tabs({ database }: { database: DatabaseInfo }) {
  const active = useLibrary((state) => state.active);
  const kind = useLibrary((state) => (state.active ? state.nodes.get(state.active)?.kind : undefined));
  return (
    <div className="flex h-full flex-col bg-panel">
      <TabBar />
      <div className="min-h-0 flex-1">
        {active === null ? (
          <NothingOpen />
        ) : active === "settings" ? (
          <SettingsTab database={database} />
        ) : active === "sync" ? (
          <SyncTab />
        ) : active === "trash" ? (
          <TrashTab />
        ) : kind === "request" ? (
          <RequestEditor key={active} id={active} />
        ) : (
          <ContainerEditor key={active} id={active} />
        )}
      </div>
    </div>
  );
}

/** Offers the next sensible step. */
function NothingOpen() {
  const library = useLibrary();
  const [project, collection] = pathTo(library.nodes, library.selected);
  const target = parentForNew("request", library);
  let title = "Choose a request in the tree";
  let text = "Or create a new one.";
  let kind: "project" | "collection" | "request" = "request";
  if (library.nodes.size === 0) {
    title = "Create your first project";
    text = "A project holds collections, and a collection holds the requests to one API or one part of it.";
    kind = "project";
  } else if (!target || (project && !collection && target.parent !== project.id)) {
    title = project ? `“${project.name}” has no collections yet` : "Choose a project in the tree";
    text = "Requests are kept in collections.";
    kind = project ? "collection" : "project";
  } else if (collection) {
    title = collection.name;
    text = "Choose a request in the tree, or create a new one here.";
  }
  return (
    <section className="flex h-full flex-col items-start justify-center px-10">
      <h1 className="text-xl font-semibold">{title}</h1>
      <p className="mt-2 mb-4 max-w-[60ch] text-muted">{text}</p>
      <div className="flex gap-2">
        <Button look="primary" onClick={() => void library.createItem(kind)}>
          New {kind}
        </Button>
        <Button onClick={() => useTransfer.getState().openImport()}>Import…</Button>
      </div>
    </section>
  );
}

function QuickOpen({ onClose }: { onClose: () => void }) {
  const { nodes, active, openTab } = useLibrary();
  const requests = [...nodes.values()].filter((node) => node.kind === "request").reverse();
  return (
    <Picker
      at={{ x: window.innerWidth / 2 - 160, y: 60 }}
      label="Go to request"
      items={requests}
      current={active ?? undefined}
      detail={(node) =>
        pathTo(nodes, node.parent)
          .map((parent) => parent.name)
          .join(" › ")
      }
      onPick={(node) => void openTab(node.id)}
      onClose={onClose}
    />
  );
}
