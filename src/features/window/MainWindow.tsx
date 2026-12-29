import type { DatabaseInfo } from "../../api";
import { Notice } from "../../components/Notice";
import { Panels } from "../../components/Panels";
import { useApp } from "../../state/app";
import { SettingsTab } from "../settings/SettingsTab";

export function MainWindow({ database }: { database: DatabaseInfo }) {
  const { notice, dismissNotice, settingsOpen, showSettings } = useApp();
  return (
    <div className="flex h-full flex-col">
      <header className="flex h-11 shrink-0 items-center gap-3 border-b border-line px-3">
        <p className="min-w-0 flex-1 truncate text-[15px] font-semibold">No project open</p>
        <p className="text-muted" title={database.path}>
          Saved on this computer
        </p>
        <button
          type="button"
          aria-pressed={settingsOpen}
          onClick={() => showSettings(!settingsOpen)}
          className="rounded px-2 py-1 hover:bg-selected aria-pressed:bg-selected"
        >
          Settings
        </button>
      </header>
      {notice && <Notice notice={notice} onDismiss={dismissNotice} />}
      <main className="min-h-0 flex-1">
        <Panels
          id="window"
          direction="horizontal"
          panels={[
            { id: "projects", size: 22, minSize: 180, collapsible: true, content: <Projects /> },
            { id: "work", size: 78, minSize: 380, content: <WorkArea database={database} /> },
          ]}
        />
      </main>
    </div>
  );
}

function Projects() {
  return (
    <nav aria-label="Projects" className="h-full overflow-auto p-3">
      <h2 className="font-semibold">Projects</h2>
      <p className="mt-1 text-muted">None yet.</p>
    </nav>
  );
}

function WorkArea({ database }: { database: DatabaseInfo }) {
  const settingsOpen = useApp((state) => state.settingsOpen);
  return (
    <Panels
      id="work"
      direction="vertical"
      panels={[
        {
          id: "editor",
          size: 72,
          minSize: 160,
          content: settingsOpen ? <SettingsTab database={database} /> : <EmptyEditor />,
        },
        { id: "history", size: 28, minSize: 72, collapsible: true, content: <History /> },
      ]}
    />
  );
}

function EmptyEditor() {
  return (
    <section className="flex h-full flex-col justify-center bg-panel px-10">
      <h1 className="text-xl font-semibold">Ready to go</h1>
      <p className="mt-2 max-w-[60ch] text-muted">
        This early version sets up the database and the window. Projects, collections and requests follow in
        the next version.
      </p>
    </section>
  );
}

function History() {
  return (
    <section aria-label="Response history" className="h-full overflow-auto p-3">
      <h2 className="font-semibold">History</h2>
      <p className="mt-1 text-muted">Responses appear here once you send a request.</p>
    </section>
  );
}
