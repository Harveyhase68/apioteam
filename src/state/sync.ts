import { useEffect } from "react";
import { create } from "zustand";
import * as api from "../api";
import type { Conflict, ErrorInfo, Repository, Resolution, SyncReport } from "../api";
import { useLibrary } from "./library";
import { inform, reportError } from "./notice";
import { enqueue } from "./queue";
import { useResponses } from "./responses";
import { count } from "./transfer";

interface SyncState {
  repositories: Repository[];
  conflicts: Conflict[];
  /** The repository that is being synchronized. */
  running: string | null;
  /** Why the last attempt failed. */
  errors: Record<string, ErrorInfo | undefined>;

  load: () => Promise<void>;
  /** On request: looks at everything and says what happened. */
  synchronize: (id: string) => Promise<void>;
  /** In the background: only what is set to automatic, and without messages. */
  synchronizeAll: (onlyWaiting: boolean) => Promise<void>;
  resolve: (id: string, resolution: Resolution) => Promise<boolean>;
  /** Changes something about repositories and shows the result. */
  change: (work: () => Promise<unknown>) => Promise<boolean>;
}

function describe(report: SyncReport) {
  const parts = [
    report.received > 0 && `${report.received} received`,
    report.sent > 0 && `${report.sent} sent`,
    report.deleted > 0 && `${report.deleted} deleted here`,
    report.conflicts > 0 && count(report.conflicts, "conflict"),
  ].filter(Boolean);
  const text = parts.length > 0 ? `Synchronized: ${parts.join(", ")}.` : "Everything is up to date.";
  return [text, ...report.notes].join(" ");
}

export const useSync = create<SyncState>()((set, get) => {
  /** What was already said, so that it is not repeated every few minutes. */
  const shown: Record<string, string> = {};
  const run = async (id: string, thorough: boolean) => {
    set({ running: id });
    try {
      const report = await api.synchronize(id, thorough);
      set({ errors: { ...get().errors, [id]: undefined } });
      if (report.received + report.sent + report.deleted + report.conflicts > 0) {
        await useLibrary.getState().refresh();
        if (report.received + report.deleted > 0) useResponses.getState().reset();
      }
      return report;
    } catch (error) {
      set({ errors: { ...get().errors, [id]: api.toErrorInfo(error) } });
      throw error;
    } finally {
      set({ running: null });
      await get().load();
    }
  };

  return {
    repositories: [],
    conflicts: [],
    running: null,
    errors: {},

    load: async () => {
      try {
        const [repositories, conflicts] = await Promise.all([api.repositories(), api.conflicts()]);
        set({ repositories, conflicts });
      } catch (error) {
        reportError(error);
      }
    },
    synchronize: async (id) => {
      if (get().running) return;
      try {
        await useLibrary.getState().flushDrafts();
        inform(describe(await run(id, true)));
      } catch (error) {
        reportError(error);
      }
    },
    synchronizeAll: async (onlyWaiting) => {
      for (const { id, automatic, waiting } of get().repositories) {
        if (!automatic || (onlyWaiting && waiting === 0) || get().running) continue;
        // The header shows what failed.
        const report = await run(id, false).catch(() => null);
        const notes = report?.notes.join(" ") ?? "";
        if (notes && notes !== shown[id]) inform(notes);
        shown[id] = notes;
      }
    },
    resolve: async (id, resolution) => {
      try {
        await useLibrary.getState().flushDrafts();
        await enqueue(() => api.resolveConflict(id, resolution));
        await useLibrary.getState().refresh();
        await get().load();
        return true;
      } catch (error) {
        reportError(error);
        return false;
      }
    },
    change: async (work) => {
      try {
        await work();
        await get().load();
        await useLibrary.getState().refresh();
        return true;
      } catch (error) {
        reportError(error);
        return false;
      }
    },
  };
});

const CHECK_MILLIS = 5 * 60 * 1000;
const AFTER_CHANGE_MILLIS = 3000;

/** A folder that is missing is reported once, not every few minutes. */
let backupFailed = false;
async function backUp() {
  try {
    await api.runBackup(false);
    backupFailed = false;
  } catch (error) {
    if (!backupFailed) reportError(error);
    backupFailed = true;
  }
}

/** Synchronizes at the start, shortly after each change and every few minutes. Also writes backups. */
export function useAutomaticSync(database: string) {
  useEffect(() => {
    const { load, synchronizeAll } = useSync.getState();
    useSync.setState({ errors: {} });
    void load().then(() => synchronizeAll(false));
    void backUp();
    const interval = setInterval(() => {
      void synchronizeAll(false);
      void backUp();
    }, CHECK_MILLIS);
    let timer: ReturnType<typeof setTimeout> | undefined;
    const stop = useLibrary.subscribe((state, previous) => {
      if (state.nodes === previous.nodes || useSync.getState().repositories.length === 0) return;
      clearTimeout(timer);
      timer = setTimeout(() => {
        if (!useSync.getState().running) void load().then(() => synchronizeAll(true));
      }, AFTER_CHANGE_MILLIS);
    });
    return () => {
      clearInterval(interval);
      clearTimeout(timer);
      stop();
    };
    // oxlint-disable-next-line react/exhaustive-effect-dependencies -- another database has other repositories
  }, [database]);
}
