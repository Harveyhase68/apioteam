import { create } from "zustand";
import * as api from "../api";
import type { Progress, ResponseInfo } from "../api";
import { useLibrary } from "./library";
import { reportError } from "./notice";

interface History {
  /** Kept under a name. */
  saved: ResponseInfo[];
  entries: ResponseInfo[];
  more: boolean;
}

interface ResponsesState {
  /** By request. Missing until loaded. */
  histories: Record<string, History | undefined>;
  /** The entry shown for a request; without one, the newest. */
  shown: Record<string, string | undefined>;
  running: Record<string, { since: number; progress: Progress } | undefined>;

  reset: () => void;
  loadHistory: (request: string) => Promise<void>;
  loadMore: (request: string) => Promise<void>;
  show: (request: string, response: string) => void;
  send: (request: string) => Promise<void>;
  cancel: (request: string) => void;
  remove: (request: string, response: string) => Promise<void>;
  clear: (request: string) => Promise<void>;
  /** Keeps a response under a name; `null` returns it to the history. */
  rename: (request: string, response: string, name: string | null) => Promise<void>;
}

export const useResponses = create<ResponsesState>()((set, get) => {
  const setHistory = (request: string, history: History) =>
    set({ histories: { ...get().histories, [request]: history } });
  const setRunning = (request: string, state: ResponsesState["running"][string]) =>
    set({ running: { ...get().running, [request]: state } });

  return {
    histories: {},
    shown: {},
    running: {},

    reset: () => set({ histories: {}, shown: {} }),
    loadHistory: async (request) => {
      if (get().histories[request]) return;
      try {
        const [page, saved] = await Promise.all([
          api.responseHistory(request, null),
          api.savedResponses(request),
        ]);
        // A response may have arrived while the page was being read.
        const known = get().histories[request]?.entries ?? [];
        const older = page.responses.filter(({ id }) => !known.some((entry) => entry.id === id));
        setHistory(request, { saved, entries: [...known, ...older], more: page.more });
      } catch (error) {
        reportError(error);
      }
    },
    loadMore: async (request) => {
      const last = get().histories[request]?.entries.at(-1);
      if (!last) return;
      try {
        const page = await api.responseHistory(request, { received_at: last.received_at, id: last.id });
        const history = get().histories[request];
        if (history?.entries.at(-1)?.id === last.id) {
          const entries = [...history.entries, ...page.responses];
          setHistory(request, { ...history, entries, more: page.more });
        }
      } catch (error) {
        reportError(error);
      }
    },
    show: (request, response) => set({ shown: { ...get().shown, [request]: response } }),

    send: async (request) => {
      if (get().running[request]) return;
      const since = Date.now();
      setRunning(request, { since, progress: { sent: 0, received: 0 } });
      try {
        // What is on the screen is sent, saved or not.
        await useLibrary.getState().flushDraft(request);
        await get().loadHistory(request);
        const response = await api.sendRequest(request, (progress) => {
          if (get().running[request]?.since === since) setRunning(request, { since, progress });
        });
        const history = get().histories[request] ?? { saved: [], entries: [], more: false };
        const others = history.entries.filter(({ id }) => id !== response.id);
        setHistory(request, { ...history, entries: [response, ...others] });
        get().show(request, response.id);
      } catch (error) {
        reportError(error);
      } finally {
        setRunning(request, undefined);
      }
    },
    cancel: (request) => void api.cancelRequest(request).catch(reportError),

    remove: async (request, response) => {
      try {
        await api.deleteResponse(response);
        const history = get().histories[request];
        if (history) {
          const others = (list: ResponseInfo[]) => list.filter(({ id }) => id !== response);
          setHistory(request, {
            ...history,
            saved: others(history.saved),
            entries: others(history.entries),
          });
        }
      } catch (error) {
        reportError(error);
      }
    },
    rename: async (request, response, name) => {
      try {
        await api.nameResponse(response, name);
        // Its place in the lists changes.
        const { [request]: _, ...histories } = get().histories;
        set({ histories });
        await get().loadHistory(request);
        get().show(request, response);
      } catch (error) {
        reportError(error);
      }
    },
    clear: async (request) => {
      try {
        await api.clearHistory(request);
        setHistory(request, { saved: get().histories[request]?.saved ?? [], entries: [], more: false });
      } catch (error) {
        reportError(error);
      }
    },
  };
});

/** The response to display for a request. */
export function shownResponse(state: ResponsesState, request: string): ResponseInfo | undefined {
  const history = state.histories[request];
  if (!history) return undefined;
  const shown = [...history.entries, ...history.saved].find(({ id }) => id === state.shown[request]);
  return shown ?? history.entries[0] ?? history.saved[0];
}
