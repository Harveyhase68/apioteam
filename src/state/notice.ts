import { create } from "zustand";
import { toErrorInfo } from "../api";

export interface Notice {
  tone: "info" | "error";
  text: string;
  action?: { label: string; run: () => void };
}

interface NoticeState {
  notice: Notice | null;
  /** The dialog on top, which has to contain the message. */
  host: HTMLElement | null;
  show: (notice: Notice) => void;
  dismiss: () => void;
}

const INFO_MILLIS = 12_000;
let timer: ReturnType<typeof setTimeout> | undefined;

/** One message at a time. Errors stay until they are dismissed. */
export const useNotice = create<NoticeState>()((set) => ({
  notice: null,
  host: null,
  show: (notice) => {
    clearTimeout(timer);
    set({ notice });
    if (notice.tone === "info") timer = setTimeout(() => set({ notice: null }), INFO_MILLIS);
  },
  dismiss: () => {
    clearTimeout(timer);
    set({ notice: null });
  },
}));

export const inform = (text: string, action?: Notice["action"]) =>
  useNotice.getState().show({ tone: "info", text, action });

export const reportError = (error: unknown) =>
  useNotice.getState().show({ tone: "error", text: toErrorInfo(error).message });
