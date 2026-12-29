import { create } from "zustand";
import * as api from "../api";
import type {
  Action,
  Applied,
  CollectionContent,
  Content,
  ObjectKind,
  ProjectContent,
  RequestContent,
  SecretOrText,
  TreeNode,
} from "../api";
import { inform, reportError } from "./notice";
import { enqueue, queueIdle } from "./queue";
import { secretsEntered } from "./secrets";
import { groupChildren, pathTo, type Nodes } from "./tree";

const specialTabs = ["settings", "sync", "trash"] as const;
export type SpecialTab = (typeof specialTabs)[number];
export const isSpecial = (tab: string): tab is SpecialTab => specialTabs.some((special) => special === tab);

/** An open item. History belongs to the session and is not stored. */
interface Editing {
  content: Content;
  past: Content[];
  future: Content[];
  /** Consecutive edits of the same field are undone together. */
  last: { field: string; time: number } | null;
}

/** Asks what to do with modified requests before their tabs or the window close. */
export interface ClosePrompt {
  reason: "tab" | "window";
  ids: string[];
}
export type CloseChoice = "save" | "keep" | "discard" | "cancel";

type ContentChange = Partial<RequestContent> | Partial<ProjectContent> | Partial<CollectionContent>;

interface LibraryState {
  nodes: Nodes;
  selected: string | null;
  /** Item whose name is being edited in the tree. */
  renaming: string | null;
  tabs: string[];
  active: string | null;
  closed: string[];
  editing: Record<string, Editing>;
  undoStack: Action[];
  redoStack: Action[];
  closePrompt: ClosePrompt | null;
  /** Item with two versions that the user has to decide about. */
  comparing: string | null;
  compare: (id: string | null) => void;

  /** Writes all pending drafts. */
  flushDrafts: () => Promise<void>;
  /** Writes the pending draft of one request. */
  flushDraft: (id: string) => Promise<void>;
  load: () => Promise<void>;
  /** After changes that did not come from here. Tabs stay open; undo steps do not. */
  reload: () => Promise<void>;
  /** After a synchronization, while the user goes on working. Nothing that was typed is replaced. */
  refresh: () => Promise<void>;
  select: (id: string | null) => void;
  setRenaming: (id: string | null) => void;
  run: (action: Action) => Promise<Applied | null>;
  undoAction: () => Promise<void>;
  redoAction: () => Promise<void>;
  createItem: (kind: ObjectKind) => Promise<void>;
  copyItem: (id: string) => Promise<void>;
  deleteItem: (id: string) => Promise<void>;
  forgetActions: () => void;

  openTab: (tab: string, select?: boolean) => Promise<void>;
  /** Keeps all tabs but shows none of them. */
  showNothing: () => void;
  closeTab: (tab: string) => Promise<void>;
  reopenTab: () => Promise<void>;
  stepTab: (step: 1 | -1) => Promise<void>;
  moveTab: (tab: string, index: number) => void;

  edit: (id: string, field: string, change: ContentChange) => void;
  /** Changes, adds or (without a value) deletes a variable of a project or collection. */
  setVariable: (container: string, name: string, value: SecretOrText | null) => Promise<void>;
  undoEdit: (id: string) => void;
  redoEdit: (id: string) => void;
  commit: (id: string) => Promise<boolean>;
  discard: (id: string) => Promise<void>;
  requestWindowClose: () => Promise<void>;
  answerClosePrompt: (choice: CloseChoice) => Promise<void>;
}

const AUTOSAVE_MILLIS = 300;
const MERGE_EDITS_MILLIS = 1000;
const MAX_HISTORY = 200;

const newNames: Partial<Record<ObjectKind, string>> = {
  project: "New project",
  collection: "New collection",
  request: "New request",
};

/** Requests edited since the start; only these are asked about when quitting. */
let touched = new Set<string>();
const unsaved = new Map<string, ReturnType<typeof setTimeout>>();
/** Where a new item goes, given what the user is looking at. */
export function parentForNew(kind: ObjectKind, state: Pick<LibraryState, "nodes" | "selected" | "active">) {
  const find = (id: string | null) => {
    const path = pathTo(state.nodes, id);
    if (kind === "collection") return path[0];
    // A request in a selected project goes into its first collection.
    return path[1] ?? (path[0] && groupChildren(state.nodes).get(path[0].id)?.[0]);
  };
  return find(state.selected) ?? find(state.active) ?? null;
}

export const useLibrary = create<LibraryState>()((set, get) => {
  const putNodes = (updated: TreeNode[], removed: string[] = []) => {
    const nodes = new Map(get().nodes);
    for (const node of updated) nodes.set(node.id, node);
    for (const id of removed) nodes.delete(id);
    set({ nodes });
  };
  /** Updates a row unless it was deleted in the meantime. */
  const refresh = (node: TreeNode) => {
    if (get().nodes.has(node.id)) putNodes([node]);
  };

  const rememberTabs = () => {
    const { tabs, active } = get();
    const items = tabs.filter((tab) => !isSpecial(tab));
    const current = active && !isSpecial(active) ? active : null;
    void enqueue(() => api.setOpenTabs({ items, active: current })).catch(reportError);
  };

  /** Writes a pending draft now. */
  const flush = async (id: string) => {
    await secretsEntered();
    if (unsaved.has(id)) {
      clearTimeout(unsaved.get(id));
      unsaved.delete(id);
      const content = get().editing[id]?.content;
      if (content) {
        try {
          refresh(await enqueue(() => api.saveDraft(id, content)));
        } catch (error) {
          // Stays marked, so that the next flush tries again.
          if (get().nodes.has(id) && !unsaved.has(id))
            unsaved.set(
              id,
              setTimeout(() => {}, 0),
            );
          throw error;
        }
      }
    }
    await queueIdle();
  };
  const flushAll = async () => {
    await secretsEntered();
    for (const id of unsaved.keys()) await flush(id);
    await queueIdle();
  };

  const setContent = (id: string, editing: Editing) => {
    touched.add(id);
    set({ editing: { ...get().editing, [id]: editing } });
    clearTimeout(unsaved.get(id));
    unsaved.set(
      id,
      setTimeout(() => void flush(id).catch(reportError), AUTOSAVE_MILLIS),
    );
  };

  const loadContent = async (id: string) => {
    const content = await api.getContent(id);
    set({ editing: { ...get().editing, [id]: { content, past: [], future: [], last: null } } });
  };

  const removeTabs = (ids: string[]) => {
    const { tabs, active, closed, editing } = get();
    const gone = new Set(ids);
    if (!tabs.some((tab) => gone.has(tab))) return;
    const remaining = tabs.filter((tab) => !gone.has(tab));
    let next = active;
    if (active && gone.has(active)) {
      const index = tabs.indexOf(active);
      next = tabs.slice(index).find((t) => !gone.has(t)) ?? remaining.at(-1) ?? null;
    }
    set({
      tabs: remaining,
      active: next,
      closed: [...closed.filter((id) => !gone.has(id)), ...tabs.filter((tab) => gone.has(tab))],
      editing: Object.fromEntries(Object.entries(editing).filter(([id]) => !gone.has(id))),
    });
    rememberTabs();
    // Its content may not be loaded yet. The selection in the tree stays.
    if (next && next !== active) void get().openTab(next, false);
  };

  /** Applies an action and returns what reverses it. */
  const perform = async (action: Action) => {
    // Pending edits belong before the change, for example before a deletion.
    await flushAll();
    const applied = await enqueue(() => api.applyAction(action));
    putNodes(applied.updated, applied.removed);
    removeTabs(applied.removed);
    if (applied.removed.includes(get().selected ?? "")) set({ selected: null });
    return applied;
  };

  const isModified = (id: string) => get().nodes.get(id)?.states.includes("modified") ?? false;

  const commit = async (id: string) => {
    await flush(id);
    refresh(await enqueue(() => api.commitItem(id)));
    // Typing may have continued while the item was being saved.
    if (!unsaved.has(id)) touched.delete(id);
  };

  const discard = async (id: string) => {
    await flush(id);
    const content = await api.getContent(id);
    refresh(await enqueue(() => api.discardDraft(id)));
    touched.delete(id);
    if (get().editing[id]) await loadContent(id);
    return content;
  };

  return {
    nodes: new Map(),
    selected: null,
    renaming: null,
    tabs: [],
    active: null,
    closed: [],
    editing: {},
    undoStack: [],
    redoStack: [],
    closePrompt: null,
    comparing: null,
    compare: (comparing) => set({ comparing }),

    flushDrafts: flushAll,
    flushDraft: flush,
    load: async () => {
      const [nodes, open] = await Promise.all([api.loadTree(), api.getOpenTabs()]);
      touched = new Set();
      set({
        nodes: new Map(nodes.map((node) => [node.id, node])),
        tabs: open.items,
        active: null,
        selected: null,
        renaming: null,
        closed: [],
        editing: {},
        undoStack: [],
        redoStack: [],
        closePrompt: null,
        comparing: null,
      });
      const active = open.active ?? open.items[0];
      if (active) await get().openTab(active);
    },

    reload: async () => {
      await flushAll();
      const nodes = new Map((await api.loadTree()).map((node) => [node.id, node]));
      const { tabs, editing } = get();
      set({ nodes, undoStack: [], redoStack: [] });
      removeTabs(tabs.filter((tab) => !isSpecial(tab) && !nodes.has(tab)));
      for (const id of Object.keys(editing).filter((item) => nodes.has(item))) await loadContent(id);
    },

    refresh: async () => {
      const nodes = new Map((await enqueue(api.loadTree)).map((node) => [node.id, node]));
      set({ nodes });
      removeTabs(get().tabs.filter((tab) => !isSpecial(tab) && !nodes.has(tab)));
      for (const id of Object.keys(get().editing)) {
        if (unsaved.has(id)) continue;
        const before = get().editing[id];
        const content = await enqueue(() => api.getContent(id));
        const editing = get().editing[id];
        // Typing may have started meanwhile.
        if (!editing || editing !== before || unsaved.has(id)) continue;
        if (JSON.stringify(content) === JSON.stringify(editing.content)) continue;
        set({ editing: { ...get().editing, [id]: { content, past: [], future: [], last: null } } });
      }
    },
    select: (selected) => set({ selected }),
    setRenaming: (renaming) => set({ renaming }),

    run: async (action) => {
      try {
        const applied = await perform(action);
        set({ undoStack: [...get().undoStack, applied.undo], redoStack: [] });
        return applied;
      } catch (error) {
        reportError(error);
        return null;
      }
    },
    undoAction: async () => {
      const action = get().undoStack.at(-1);
      if (!action) return;
      set({ undoStack: get().undoStack.slice(0, -1) });
      try {
        const applied = await perform(action);
        set({ redoStack: [...get().redoStack, applied.undo] });
      } catch (error) {
        reportError(error);
      }
    },
    redoAction: async () => {
      const action = get().redoStack.at(-1);
      if (!action) return;
      set({ redoStack: get().redoStack.slice(0, -1) });
      try {
        const applied = await perform(action);
        set({ undoStack: [...get().undoStack, applied.undo] });
      } catch (error) {
        reportError(error);
      }
    },

    createItem: async (kind) => {
      const parent = kind === "project" ? null : parentForNew(kind, get());
      if (kind !== "project" && !parent) {
        inform(kind === "collection" ? "Create a project first." : "Create a collection first.");
        return;
      }
      const name = newNames[kind] ?? "";
      const applied = await get().run({ type: "create", kind, parent: parent?.id ?? null, name });
      if (!applied) return;
      if (kind === "request") await get().openTab(applied.id);
      set({ selected: applied.id, renaming: applied.id });
    },
    copyItem: async (id) => {
      const applied = await get().run({ type: "copy", id });
      if (!applied) return;
      if (get().nodes.get(applied.id)?.kind === "request") await get().openTab(applied.id);
      // The name can be typed over right away.
      set({ selected: applied.id, renaming: applied.id });
    },
    deleteItem: async (id) => {
      const name = get().nodes.get(id)?.name;
      const applied = await get().run({ type: "delete", id });
      if (!applied) return;
      const inside = applied.removed.length - 1;
      const text = `“${name}” ${inside > 0 ? `and ${inside} ${inside === 1 ? "item" : "items"} inside ` : ""}moved to the trash.`;
      const undo = () => {
        // Only if nothing else happened since.
        if (get().undoStack.at(-1) === applied.undo) void get().undoAction();
        else void get().run(applied.undo);
      };
      inform(text, { label: "Undo", run: undo });
    },
    forgetActions: () => set({ undoStack: [], redoStack: [] }),

    openTab: async (tab, select = true) => {
      const { tabs, active, closed } = get();
      try {
        if (!isSpecial(tab) && !get().editing[tab]) await loadContent(tab);
      } catch (error) {
        reportError(error);
        return;
      }
      if (active && active !== tab && !isSpecial(active)) void flush(active).catch(reportError);
      set({
        tabs: tabs.includes(tab) ? get().tabs : [...get().tabs, tab],
        active: tab,
        closed: closed.filter((id) => id !== tab),
        ...(select && !isSpecial(tab) ? { selected: tab } : {}),
      });
      rememberTabs();
    },
    showNothing: () => {
      const { active } = get();
      if (active && !isSpecial(active)) void flush(active).catch(reportError);
      set({ active: null });
      rememberTabs();
    },
    closeTab: async (tab) => {
      try {
        if (!isSpecial(tab)) await flush(tab);
      } catch (error) {
        // The draft could not be written; closing would lose it.
        reportError(error);
        return;
      }
      if (isModified(tab)) set({ closePrompt: { reason: "tab", ids: [tab] } });
      else removeTabs([tab]);
    },
    reopenTab: async () => {
      const tab = get().closed.findLast((id) => isSpecial(id) || get().nodes.has(id));
      if (tab) await get().openTab(tab);
    },
    stepTab: async (step) => {
      const { tabs, active } = get();
      const index = active ? tabs.indexOf(active) : step > 0 ? -1 : 0;
      const next = tabs[(index + step + tabs.length) % tabs.length];
      if (next && next !== active) await get().openTab(next);
    },
    moveTab: (tab, index) => {
      const tabs = get().tabs.filter((other) => other !== tab);
      tabs.splice(index, 0, tab);
      set({ tabs });
      rememberTabs();
    },

    edit: (id, field, change) => {
      const editing = get().editing[id];
      if (!editing) return;
      const now = Date.now();
      const merge = editing.last?.field === field && now - editing.last.time < MERGE_EDITS_MILLIS;
      setContent(id, {
        content: { ...editing.content, ...change } as Content,
        past: merge ? editing.past : [...editing.past, editing.content].slice(-MAX_HISTORY),
        future: [],
        last: { field, time: now },
      });
    },
    setVariable: async (container, name, value) => {
      try {
        await flush(container);
        const content = await api.getContent(container);
        if (content.kind === "request") return;
        const others = content.variables.filter((variable) => variable.name.trim() !== name);
        const index = content.variables.findIndex((variable) => variable.name.trim() === name);
        if (value !== null) others.splice(index < 0 ? others.length : index, 0, { name, value });
        if (get().editing[container]) {
          get().edit(container, `variable.${name}`, { variables: others });
          await flush(container);
        } else {
          // Complete in itself, so it is saved, unless other edits are waiting.
          const pending = isModified(container);
          const draft = { ...content, variables: others };
          refresh(await enqueue(() => api.saveDraft(container, draft)));
          if (!pending) await commit(container);
        }
      } catch (error) {
        reportError(error);
      }
    },
    undoEdit: (id) => {
      const editing = get().editing[id];
      const content = editing?.past.at(-1);
      if (!editing || !content) return;
      const future = [...editing.future, editing.content];
      setContent(id, { content, past: editing.past.slice(0, -1), future, last: null });
    },
    redoEdit: (id) => {
      const editing = get().editing[id];
      const content = editing?.future.at(-1);
      if (!editing || !content) return;
      const past = [...editing.past, editing.content];
      setContent(id, { content, past, future: editing.future.slice(0, -1), last: null });
    },

    commit: async (id) => {
      try {
        await commit(id);
        await api.flushDatabase();
        return true;
      } catch (error) {
        if (api.toErrorInfo(error).code === "draft_outdated") set({ comparing: id });
        else reportError(error);
        return false;
      }
    },
    discard: async (id) => {
      try {
        const content = await discard(id);
        const undo = async () => {
          refresh(await enqueue(() => api.saveDraft(id, content)));
          touched.add(id);
          if (get().editing[id]) await loadContent(id);
        };
        inform(`Changes to “${get().nodes.get(id)?.name}” discarded.`, {
          label: "Undo",
          run: () => void undo().catch(reportError),
        });
      } catch (error) {
        reportError(error);
      }
    },

    requestWindowClose: async () => {
      try {
        await flushAll();
      } catch (error) {
        reportError(error);
        return;
      }
      const ids = [...touched].filter(isModified);
      if (ids.length > 0) set({ closePrompt: { reason: "window", ids } });
      else await api.closeWindow();
    },
    answerClosePrompt: async (choice) => {
      const prompt = get().closePrompt;
      set({ closePrompt: null });
      if (!prompt || choice === "cancel") return;
      try {
        for (const id of prompt.ids) {
          if (choice === "save") await commit(id);
          else if (choice === "discard" && prompt.reason === "window") await discard(id);
          else if (choice === "discard") await get().discard(id);
        }
        if (prompt.reason === "window") await api.closeWindow();
        else removeTabs(prompt.ids);
      } catch (error) {
        reportError(error);
      }
    },
  };
});
