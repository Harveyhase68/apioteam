/** The only module that talks to the backend. */
import { invoke } from "@tauri-apps/api/core";
import { open, save } from "@tauri-apps/plugin-dialog";
import type { DatabaseInfo, ErrorInfo, MovedDatabase, Preferences } from "./generated/app";

export type { DatabaseInfo, ErrorInfo, MovedDatabase, Preferences, Theme } from "./generated/app";

export const openDatabase = () => invoke<DatabaseInfo>("open_database");
export const openOtherDatabase = (path: string) => invoke<DatabaseInfo>("open_other_database", { path });
export const createDatabase = () => invoke<DatabaseInfo>("create_database");
export const moveDatabase = (path: string) => invoke<MovedDatabase>("move_database", { path });
/** Resolves to a description of the damage, or `null` if the database is intact. */
export const checkDatabase = () => invoke<string | null>("check_database");
export const getPreferences = () => invoke<Preferences>("get_preferences");
export const setPreferences = (preferences: Preferences) => invoke<void>("set_preferences", { preferences });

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
