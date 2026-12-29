/** The only module that talks to the backend. */
import { invoke } from "@tauri-apps/api/core";
import { getCurrentWindow } from "@tauri-apps/api/window";
import { open, save } from "@tauri-apps/plugin-dialog";
import type { DatabaseInfo, ErrorInfo, MovedDatabase, Preferences } from "./generated/app";
import type { Request, RequestContent } from "./generated/domain";
import type { Action, Applied, OpenTabs, TrashItem, TreeNode } from "./generated/library";

export type { DatabaseInfo, ErrorInfo, MovedDatabase, Preferences, Theme } from "./generated/app";

export type { Field, ObjectKind, Request, RequestContent, SortMode } from "./generated/domain";
export type {
  Action,
  Applied,
  ItemState,
  OpenTabs,
  Position,
  TrashItem,
  TreeNode,
} from "./generated/library";

export const openDatabase = () => invoke<DatabaseInfo>("open_database");
export const openOtherDatabase = (path: string) => invoke<DatabaseInfo>("open_other_database", { path });
export const createDatabase = () => invoke<DatabaseInfo>("create_database");
export const moveDatabase = (path: string) => invoke<MovedDatabase>("move_database", { path });
/** Resolves to a description of the damage, or `null` if the database is intact. */
export const checkDatabase = () => invoke<string | null>("check_database");
export const getPreferences = () => invoke<Preferences>("get_preferences");
export const setPreferences = (preferences: Preferences) => invoke<void>("set_preferences", { preferences });

export const flushDatabase = () => invoke<void>("flush_database");

export const loadTree = () => invoke<TreeNode[]>("load_tree");
export const applyAction = (action: Action) => invoke<Applied>("apply_action", { action });
export const getRequest = (id: string) => invoke<Request>("get_request", { id });
export const saveDraft = (id: string, content: RequestContent) =>
  invoke<TreeNode>("save_draft", { id, content });
export const commitRequest = (id: string) => invoke<TreeNode>("commit_request", { id });
export const discardDraft = (id: string) => invoke<TreeNode>("discard_draft", { id });
export const listTrash = () => invoke<TrashItem[]>("list_trash");
export const emptyTrash = () => invoke<void>("empty_trash");
export const getOpenTabs = () => invoke<OpenTabs>("get_open_tabs");
export const setOpenTabs = (tabs: OpenTabs) => invoke<void>("set_open_tabs", { tabs });

/** Calls `handler` instead of closing the window. */
export const onCloseRequested = (handler: () => void) =>
  getCurrentWindow().onCloseRequested((event) => {
    event.preventDefault();
    handler();
  });
export const closeWindow = () => getCurrentWindow().destroy();

const filters = [{ name: "ApiOTeam database", extensions: ["db"] }];
export const chooseExistingDatabase = () => open({ title: "Open database", filters });
export const chooseNewLocation = () => save({ title: "Move database", defaultPath: "apioteam.db", filters });

/** Backend errors arrive as `ErrorInfo`; anything else is unexpected. */
export function toErrorInfo(error: unknown): ErrorInfo {
  if (typeof error === "object" && error !== null && "code" in error && "message" in error) {
    return { code: String(error.code), message: String(error.message) };
  }
  return { code: "unexpected", message: String(error) };
}
