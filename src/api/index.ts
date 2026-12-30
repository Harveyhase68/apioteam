/** The only module that talks to the backend. */
import { Channel, convertFileSrc, invoke } from "@tauri-apps/api/core";
import { getCurrentWindow } from "@tauri-apps/api/window";
import { open, save } from "@tauri-apps/plugin-dialog";
import type { DatabaseInfo, ErrorInfo, MovedDatabase, Preferences, Storage } from "./generated/app";
import type { Backup, BackupSettings } from "./generated/backup";
import type { Content, FileRef, RequestContent } from "./generated/domain";
import type {
  BodyView,
  DefaultHeader,
  FileInfo,
  HistoryPage,
  HistoryPosition,
  Progress,
  Protected,
  ResponseInfo,
  Scope,
  SignInStep,
  TokenStatus,
} from "./generated/http";
import type { Action, Applied, OpenTabs, TrashItem, TreeNode } from "./generated/library";
import type {
  Choice,
  ExportCheck,
  ExportOptions,
  ExportReport,
  ImportPreview,
  ImportReport,
  ImportSource,
} from "./generated/repository";

import type {
  Comparison,
  Conflict,
  ConnectRepository,
  Connected,
  Repository,
  RepositorySettings,
  Resolution,
  SyncReport,
} from "./generated/sync";

export type * from "./generated/backup";
export type * from "./generated/sync";
export type { DatabaseInfo, ErrorInfo, MovedDatabase, Preferences, Storage, Theme } from "./generated/app";

export type { Field, ObjectKind, Request, RequestContent, SortMode } from "./generated/domain";
export type {
  Auth,
  Body,
  CollectionContent,
  Content,
  FileRef,
  HeaderEntry,
  ProjectContent,
  SecretOrText,
  TextSyntax,
  Variable,
} from "./generated/domain";
export type {
  BodyKind,
  BodyView,
  DefaultHeader,
  FileInfo,
  HistoryPage,
  HistoryPosition,
  Progress,
  Protected,
  ResponseInfo,
  Scope,
  SignInStep,
  TokenStatus,
} from "./generated/http";
export type {
  Choice,
  Credential,
  ExportCheck,
  ExportOptions,
  ExportReport,
  ImportItem,
  ImportPreview,
  ImportReport,
  ImportSource,
  ItemStatus,
  ResponseChoice,
} from "./generated/repository";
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
export const getContent = (id: string) => invoke<Content>("get_content", { id });
export const saveDraft = (id: string, content: Content) => invoke<TreeNode>("save_draft", { id, content });
export const commitItem = (id: string) => invoke<TreeNode>("commit_item", { id });
export const discardDraft = (id: string) => invoke<TreeNode>("discard_draft", { id });
export const listTrash = () => invoke<TrashItem[]>("list_trash");
export const emptyTrash = () => invoke<void>("empty_trash");
export const getOpenTabs = () => invoke<OpenTabs>("get_open_tabs");
export const setOpenTabs = (tabs: OpenTabs) => invoke<void>("set_open_tabs", { tabs });

export const defaultHeaders = (id: string, content: RequestContent) =>
  invoke<DefaultHeader[]>("default_headers", { id, content });
export const scope = (id: string) => invoke<Scope>("scope", { id });
export const protectSecret = (text: string) => invoke<Protected>("protect_secret", { text });
export const revealSecret = (id: string) => invoke<string | null>("reveal_secret", { id });
export const tokenStatus = (id: string) => invoke<TokenStatus>("token_status", { id });
export const forgetToken = (id: string) => invoke<void>("forget_token", { id });
type OnStep = (step: SignInStep) => void;
const stepChannel = (onStep: OnStep) => {
  const steps = new Channel<SignInStep>();
  steps.onmessage = onStep;
  return steps;
};
export const signIn = (id: string, onStep: OnStep) =>
  invoke<void>("sign_in", { id, steps: stepChannel(onStep) });
export const sendRequest = (id: string, onProgress: (progress: Progress) => void) => {
  const progress = new Channel<Progress>();
  progress.onmessage = onProgress;
  return invoke<ResponseInfo>("send_request", { id, progress });
};
export const cancelRequest = (id: string) => invoke<void>("cancel_request", { id });
export const responseHistory = (request: string, after: HistoryPosition | null) =>
  invoke<HistoryPage>("response_history", { request, after });
export const viewResponse = (id: string, offset: number, whole: boolean) =>
  invoke<BodyView>("view_response", { id, offset, whole });
export const readResponse = (id: string, offset: number, length: number) =>
  invoke<ArrayBuffer>("read_response", { id, offset, length });
/** Address of a received page or image, for a frame or picture. */
export const contentUrl = (kind: "page" | "image", id: string) =>
  `${convertFileSrc("", "content")}${kind}/${id}`;
export const savedResponses = (request: string) => invoke<ResponseInfo[]>("saved_responses", { request });
export const nameResponse = (id: string, name: string | null) =>
  invoke<ResponseInfo>("name_response", { id, name });
export const storage = () => invoke<Storage>("storage");
export const deleteHistory = (before: number) => invoke<void>("delete_history", { before });
export const compactDatabase = () => invoke<void>("compact_database");
/** `copy` decides whether the database gets a copy; `null` leaves it to the size. */
export const addFile = (request: string, path: string, copy: boolean | null) =>
  invoke<FileRef>("add_file", { request, path, copy });
export const addFileBytes = (request: string, name: string, mediaType: string | null, data: number[]) =>
  invoke<FileRef>("add_file_bytes", { request, name, mediaType, data });
export const fileInfo = (id: string) => invoke<FileInfo | null>("file_info", { id });
export const readFile = (id: string, offset: number, length: number) =>
  invoke<ArrayBuffer>("read_file", { id, offset, length });
export const chooseFile = () => open({ multiple: false, directory: false });
export const saveResponseBody = (id: string, path: string) =>
  invoke<void>("save_response_body", { id, path });
export const deleteResponse = (id: string) => invoke<void>("delete_response", { id });
export const clearHistory = (request: string) => invoke<void>("clear_history", { request });
export const chooseFileToSave = (defaultPath: string) => save({ defaultPath });

export const checkExport = (root: string | null) => invoke<ExportCheck>("check_export", { root });
/** Encrypts a readable credential that `checkExport` found. */
export const protectCredential = (item: string, place: string) =>
  invoke<void>("protect_credential", { item, place });
export const exportItems = (root: string | null, options: ExportOptions, target: string) =>
  invoke<ExportReport>("export_items", { root, options, target });
export const inspectImport = (source: ImportSource) => invoke<ImportPreview>("inspect_import", { source });
export const importItems = (source: ImportSource, choices: Record<string, Choice>) =>
  invoke<ImportReport>("import_items", { source, choices });
export const chooseFolder = (title: string) => open({ title, directory: true, multiple: false });
export const chooseImportFile = () =>
  open({ title: "Import", filters: [{ name: "Exports", extensions: ["zip", "json"] }] });
export const chooseZipToSave = (defaultPath: string) =>
  save({ title: "Export", defaultPath, filters: [{ name: "ZIP file", extensions: ["zip"] }] });

export const repositories = () => invoke<Repository[]>("repositories");
export const backup = () => invoke<Backup | null>("backup");
/** `null` turns backups off. */
export const setBackup = (settings: BackupSettings | null) => invoke<void>("set_backup", { settings });
/** Unless `requested`, only if one is due. Returns the path of a new backup. */
export const runBackup = (requested: boolean) => invoke<string | null>("run_backup", { requested });
/** The program that copies this folder to other computers. */
export const syncedBy = (path: string) => invoke<string | null>("synced_by", { path });

export const computerName = () => invoke<string>("computer_name");
/** Some services are signed in to in the browser. */
export const connectRepository = (repository: ConnectRepository, onStep: OnStep) =>
  invoke<Connected>("connect_repository", { new: repository, steps: stepChannel(onStep) });
export const signInRepository = (id: string, onStep: OnStep) =>
  invoke<void>("sign_in_repository", { id, steps: stepChannel(onStep) });
export const cancelRepositorySignIn = () => invoke<void>("cancel_repository_sign_in");
export const updateRepository = (id: string, settings: RepositorySettings) =>
  invoke<void>("update_repository", { id, settings });
export const disconnectRepository = (id: string) => invoke<void>("disconnect_repository", { id });
/** `thorough` also finds what was changed without this application. */
export const synchronize = (id: string, thorough: boolean) =>
  invoke<SyncReport>("synchronize", { id, thorough });
export const acceptRepository = (id: string) => invoke<void>("accept_repository", { id });
export const assignProject = (project: string, repository: string | null) =>
  invoke<void>("assign_project", { project, repository });
export const shareResponses = (project: string, share: boolean) =>
  invoke<void>("share_responses", { project, share });
export const conflicts = () => invoke<Conflict[]>("conflicts");
export const compareVersions = (id: string) => invoke<Comparison>("compare_versions", { id });
export const resolveConflict = (id: string, resolution: Resolution) =>
  invoke<void>("resolve_conflict", { id, resolution });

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
