import { create } from "zustand";
import * as api from "../api";
import type { DatabaseInfo, ErrorInfo, Preferences, Theme } from "../api";
import { useLibrary } from "./library";
import { inform, reportError } from "./notice";
import { enqueue } from "./queue";
import { useResponses } from "./responses";

export type Status =
  { name: "opening" } | { name: "ready"; database: DatabaseInfo } | { name: "failed"; error: ErrorInfo };

interface AppState {
  status: Status;
  preferences: Preferences;
  moving: boolean;

  start: () => Promise<void>;
  openOther: () => Promise<void>;
  createNew: () => Promise<void>;
  move: () => Promise<void>;
  check: () => Promise<void>;
  setTheme: (theme: Theme) => Promise<void>;
  setLayout: (group: string, layout: Record<string, number>) => Promise<void>;
  setExpanded: (id: string, expanded: boolean) => Promise<void>;
  setShortcuts: (shortcuts: Preferences["shortcuts"]) => Promise<void>;
}

export const useApp = create<AppState>()((set, get) => {
  /** Opens a database and loads what is stored in it. */
  const load = async (open: () => Promise<DatabaseInfo>) => {
    const database = await open();
    const preferences = await api.getPreferences();
    useResponses.getState().reset();
    await useLibrary.getState().load();
    set({ status: { name: "ready", database }, preferences });
    if (database.recovered) {
      const damage = await api.checkDatabase();
      if (damage)
        reportError({ code: "damaged", message: `The database was damaged by the last crash: ${damage}` });
    }
  };

  /** Shows the error full screen, unless a database is open and stays in use. */
  const attempt = async (open: () => Promise<DatabaseInfo>) => {
    try {
      // Pending drafts belong to the current database.
      if (get().status.name === "ready") await useLibrary.getState().flushDrafts();
      await load(open);
    } catch (error) {
      if (get().status.name === "ready") reportError(error);
      else set({ status: { name: "failed", error: api.toErrorInfo(error) } });
    }
  };

  const save = async (change: Partial<Preferences>) => {
    const preferences = { ...get().preferences, ...change };
    set({ preferences });
    try {
      await enqueue(() => api.setPreferences(preferences));
    } catch (error) {
      reportError(error);
    }
  };

  return {
    status: { name: "opening" },
    preferences: { theme: "system", layouts: {}, expanded: [], shortcuts: {} },
    moving: false,

    start: () => attempt(api.openDatabase),
    openOther: async () => {
      const path = await api.chooseExistingDatabase();
      if (path) await attempt(() => api.openOtherDatabase(path));
    },
    createNew: () => attempt(api.createDatabase),
    move: async () => {
      const path = await api.chooseNewLocation();
      if (!path) return;
      set({ moving: true });
      try {
        await useLibrary.getState().flushDrafts();
        const { database, old_path } = await api.moveDatabase(path);
        set({ status: { name: "ready", database } });
        inform(`Database moved. The previous file is no longer used and can be deleted: ${old_path}`);
      } catch (error) {
        reportError(error);
      } finally {
        set({ moving: false });
      }
    },
    check: async () => {
      try {
        const damage = await api.checkDatabase();
        if (damage) reportError({ code: "damaged", message: `The database is damaged: ${damage}` });
        else inform("No damage found in the database.");
      } catch (error) {
        reportError(error);
      }
    },
    setTheme: (theme) => save({ theme }),
    setLayout: (group, layout) => save({ layouts: { ...get().preferences.layouts, [group]: layout } }),
    setExpanded: (id, expanded) => {
      const others = get().preferences.expanded.filter((other) => other !== id);
      return save({ expanded: expanded ? [...others, id] : others });
    },
    setShortcuts: (shortcuts) => save({ shortcuts }),
  };
});
