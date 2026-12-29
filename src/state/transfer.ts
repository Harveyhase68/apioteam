import { create } from "zustand";
import * as api from "../api";
import type { Choice, ExportOptions, ImportPreview, ImportSource } from "../api";
import { parentForNew, useLibrary } from "./library";
import { inform, reportError } from "./notice";
import { enqueue } from "./queue";
import { useResponses } from "./responses";

interface TransferState {
  /** `root` is `null` for everything. */
  dialog: { type: "import" } | { type: "export"; root: string | null } | null;
  openImport: () => void;
  openExport: (root: string | null) => Promise<void>;
  close: () => void;
  /** Asks where to, and returns whether something was exported. */
  exportTo: (root: string | null, options: ExportOptions) => Promise<boolean>;
  importFrom: (source: ImportSource, choices: Record<string, Choice>) => Promise<boolean>;
}

export const count = (number: number, one: string, many = `${one}s`) =>
  `${number} ${number === 1 ? one : many}`;

export const useTransfer = create<TransferState>()((set) => ({
  dialog: null,
  openImport: () => set({ dialog: { type: "import" } }),
  openExport: async (root) => {
    try {
      // What was typed a moment ago is part of it.
      await useLibrary.getState().flushDrafts();
      set({ dialog: { type: "export", root } });
    } catch (error) {
      reportError(error);
    }
  },
  close: () => set({ dialog: null }),
  exportTo: async (root, options) => {
    const name = (root && useLibrary.getState().nodes.get(root)?.name) || "ApiOTeam";
    const file = `${name.replace(/[<>:"/\\|?*]/g, "_")}.zip`;
    const target = options.zip
      ? await api.chooseZipToSave(file)
      : await api.chooseFolder("Export into folder");
    if (!target) return false;
    try {
      const report = await api.exportItems(root, options, target);
      const responses = report.responses > 0 ? ` and ${count(report.responses, "response")}` : "";
      inform(`${count(report.items, "item")}${responses} exported to ${report.path}`);
      return true;
    } catch (error) {
      reportError(error);
      return false;
    }
  },
  importFrom: async (source, choices) => {
    const library = useLibrary.getState();
    try {
      await library.flushDrafts();
      const report = await enqueue(() => api.importItems(source, choices));
      await library.reload();
      useResponses.getState().reset();
      const parts = [
        report.added > 0 && `${count(report.added, "item")} added`,
        report.replaced > 0 && `${report.replaced} replaced`,
        report.copied > 0 && `${report.copied} added as copies`,
        report.responses > 0 && `${count(report.responses, "response")} added`,
      ].filter(Boolean);
      inform(parts.length > 0 ? `Import finished: ${parts.join(", ")}.` : "Nothing had to be imported.");
      if (report.first) await useLibrary.getState().openTab(report.first);
      return true;
    } catch (error) {
      reportError(error);
      return false;
    }
  },
}));

/** Whether anything would happen. */
export const hasEffect = (preview: ImportPreview, choices: Record<string, Choice>) =>
  preview.responses > 0 ||
  preview.items.some(({ id, status }) => (choices[id] ?? (status === "new" ? "take" : "skip")) !== "skip");

/** Where a pasted command goes, given what the user is looking at. */
export const collectionForCommand = () => parentForNew("request", useLibrary.getState());
