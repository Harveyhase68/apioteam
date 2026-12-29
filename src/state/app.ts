import { create } from "zustand";
import * as api from "../api";
import type { DatabaseInfo, ErrorInfo, Preferences, Theme } from "../api";

type Status =
  { name: "opening" } | { name: "ready"; database: DatabaseInfo } | { name: "failed"; error: ErrorInfo };

export interface Notice {
  tone: "info" | "error";
  text: string;
}

interface AppState {
  status: Status;
  preferences: Preferences;
  notice: Notice | null;
  settingsOpen: boolean;
  moving: boolean;

  start: () => Promise<void>;
  openOther: () => Promise<void>;
  createNew: () => Promise<void>;
  move: () => Promise<void>;
  check: () => Promise<void>;
  setTheme: (theme: Theme) => Promise<void>;
  setLayout: (group: string, layout: Record<string, number>) => Promise<void>;
  showSettings: (open: boolean) => void;
  dismissNotice: () => void;
}

export const useApp = create<AppState>()((set, get) => {
  const fail = (error: unknown) => set({ notice: { tone: "error", text: api.toErrorInfo(error).message } });

  /** Opens a database and loads what is stored in it. */
  const load = async (open: () => Promise<DatabaseInfo>) => {
    const database = await open();
    const preferences = await api.getPreferences();
    set({ status: { name: "ready", database }, preferences });
    if (database.recovered) {
      const damage = await api.checkDatabase();
      if (damage) {
        set({ notice: { tone: "error", text: `The database was damaged by the last crash: ${damage}` } });
      }
    }
  };

  /** Shows the error full screen, unless a database is open and stays in use. */
  const attempt = async (open: () => Promise<DatabaseInfo>) => {
    try {
      await load(open);
    } catch (error) {
      if (get().status.name === "ready") fail(error);
      else set({ status: { name: "failed", error: api.toErrorInfo(error) } });
    }
  };

  const save = async (change: Partial<Preferences>) => {
    const preferences = { ...get().preferences, ...change };
    set({ preferences });
    try {
      await api.setPreferences(preferences);
    } catch (error) {
      fail(error);
    }
  };

  return {
    status: { name: "opening" },
    preferences: { theme: "system", layouts: {} },
    notice: null,
    settingsOpen: false,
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
      set({ moving: true, notice: null });
      try {
        const { database, old_path } = await api.moveDatabase(path);
        const text = `Database moved. The previous file is no longer used and can be deleted: ${old_path}`;
        set({ status: { name: "ready", database }, notice: { tone: "info", text } });
      } catch (error) {
        fail(error);
      } finally {
        set({ moving: false });
      }
    },
    check: async () => {
      try {
        const damage = await api.checkDatabase();
        set({
          notice: damage
            ? { tone: "error", text: `The database is damaged: ${damage}` }
            : { tone: "info", text: "No damage found in the database." },
        });
      } catch (error) {
        fail(error);
      }
    },
    setTheme: (theme) => save({ theme }),
    setLayout: (group, layout) => save({ layouts: { ...get().preferences.layouts, [group]: layout } }),
    showSettings: (settingsOpen) => set({ settingsOpen }),
    dismissNotice: () => set({ notice: null }),
  };
});
