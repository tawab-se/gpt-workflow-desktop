import { invoke } from "@tauri-apps/api/core";
import { listen, type UnlistenFn } from "@tauri-apps/api/event";

/**
 * The only bridge between UI and backend (AGENTS.md section 19).
 *
 * The frontend issues no SQL, touches no files, and never sees the API key.
 */

// Mirrors src-tauri/src/ipc/app_info.rs::AppInfo — kept in sync by hand.
export interface AppInfo {
  name: string;
  version: string;
  tauriVersion: string;
}

interface RawAppInfo {
  name: string;
  version: string;
  tauri_version: string;
}

/** Mirrors src-tauri/src/store/settings.rs::UiSettings. */
export interface UiSettings {
  railCollapsed: boolean;
  panelOpen: boolean;
  panelTab: string;
  railWidth: number;
  panelWidth: number;
}

/** Mirrors src-tauri/src/store/settings.rs::Settings, which serialises camelCase. */
export interface Settings {
  providerBaseUrl: string;
  model: string;
  activeProjectId: number | null;
  ui: UiSettings;
}

/** Mirrors src-tauri/src/store/logs.rs::LogRow. */
export interface LogRow {
  id: number;
  level: string;
  scope: string;
  message: string;
  projectId: number | null;
  runId: number | null;
  dataJson: string | null;
  createdAt: string;
}

/** The four levels of section 18, plus the Logs tab's "no filter" option. */
export const LOG_LEVELS = ["debug", "info", "warn", "error"] as const;
export type LogLevel = (typeof LOG_LEVELS)[number];
export type LogLevelFilter = LogLevel | "all";

/** Section 19: every error carries a code and a message. */
export interface IpcError {
  code: string;
  message: string;
}

export function isIpcError(value: unknown): value is IpcError {
  return (
    typeof value === "object" &&
    value !== null &&
    typeof (value as IpcError).code === "string" &&
    typeof (value as IpcError).message === "string"
  );
}

/**
 * The message is for the user, the code is for the log. An error that is
 * neither shape still has to say something, so it falls back to its own text.
 */
export function describeError(value: unknown): string {
  if (isIpcError(value)) {
    console.error(`[ipc] ${value.code}`, value.message);
    return value.message;
  }
  console.error("[ipc] unknown error", value);
  return value instanceof Error ? value.message : "Something went wrong.";
}

export async function getAppInfo(): Promise<AppInfo> {
  const raw = await invoke<RawAppInfo>("get_app_info");
  return {
    name: raw.name,
    version: raw.version,
    tauriVersion: raw.tauri_version,
  };
}

export async function getSettings(): Promise<Settings> {
  return invoke<Settings>("get_settings");
}

export async function updateSettings(settings: Settings): Promise<Settings> {
  return invoke<Settings>("update_settings", { settings });
}

export async function getLaunchCount(): Promise<number> {
  return invoke<number>("get_launch_count");
}

/**
 * Newest first. "all" is expressed as an absent level rather than a magic
 * string, because the backend treats an unrecognised level as an error.
 */
export async function getLogs(
  level: LogLevelFilter,
  limit: number,
): Promise<LogRow[]> {
  return invoke<LogRow[]>("get_logs", {
    level: level === "all" ? null : level,
    limit,
  });
}

/**
 * Opens an address in the default browser. The scheme is validated in Rust
 * (section 22) — the frontend never reaches the shell itself, which is why the
 * window's capability set stays `core:default` + `opener:default`.
 */
export async function openAppUrl(url: string): Promise<void> {
  await invoke("open_app_url", { url });
}

// Secrets: the key value crosses this boundary once, inbound, and never returns.
// There is no getApiKey, by design (section 21).
export async function setApiKey(key: string): Promise<void> {
  await invoke("set_api_key", { key });
}

export async function hasApiKey(): Promise<boolean> {
  return invoke<boolean>("has_api_key");
}

export async function clearApiKey(): Promise<void> {
  await invoke("clear_api_key");
}

// Phase 1 — projects and configuration (AGENTS.md section 6/7/19).

/** The three stages of `project_commands`, in the fixed order the spec uses. */
export const STAGES = ["build", "start", "test"] as const;
export type ProjectStage = (typeof STAGES)[number];

export const SHELLS = ["powershell", "cmd", "sh"] as const;
export type ProjectShell = (typeof SHELLS)[number];

/** Mirrors `src-tauri/src/store/projects.rs::Project`. */
export interface Project {
  id: number;
  name: string;
  rootPath: string;
  appUrl: string | null;
  instructions: string;
  isGit: boolean;
  discoveryEnabled: boolean;
  archived: boolean;
  createdAt: string;
  updatedAt: string;
  lastOpenedAt: string | null;
}

/** Mirrors `src-tauri/src/store/projects.rs::ProjectCommand`. */
export interface ProjectCommand {
  projectId: number;
  stage: ProjectStage;
  command: string | null;
  workingDir: string;
  shell: ProjectShell;
  timeoutSeconds: number;
  readinessUrl: string | null;
  readinessTimeoutSeconds: number | null;
  envJson: string;
  enabled: boolean;
}

/** Mirrors `src-tauri/src/projects/detect.rs::SuggestedCommand`. */
export interface SuggestedCommand {
  stage: ProjectStage;
  command: string;
  source: string;
}

/**
 * P1: the picker runs in Rust via `tauri-plugin-dialog`, so this call opens a
 * native dialog and resolves once the user picks a folder or cancels.
 * `null` means cancelled, not an error.
 */
export async function pickProjectFolder(): Promise<string | null> {
  return invoke<string | null>("pick_project_folder");
}

/** Mirrors `src-tauri/src/ipc/projects.rs::FolderInspection`. */
export interface FolderInspection {
  isGit: boolean;
  commands: SuggestedCommand[];
}

/**
 * Git status and command suggestions for a path that is not a registered
 * project yet — what the Add Project dialog shows between "choose folder"
 * and "add project". Suggestion only; never executes or writes anything.
 */
export async function inspectProjectFolder(rootPath: string): Promise<FolderInspection> {
  return invoke<FolderInspection>("inspect_project_folder", { rootPath });
}

export async function listProjects(): Promise<Project[]> {
  return invoke<Project[]>("list_projects");
}

export async function getProject(id: number): Promise<Project> {
  return invoke<Project>("get_project", { id });
}

export async function createProject(input: {
  rootPath: string;
  name: string;
  initGit: boolean;
}): Promise<Project> {
  return invoke<Project>("create_project", { input });
}

export async function updateProject(input: {
  id: number;
  name: string;
  appUrl: string | null;
  instructions: string;
  discoveryEnabled: boolean;
}): Promise<Project> {
  return invoke<Project>("update_project", { input });
}

export async function archiveProject(id: number): Promise<void> {
  await invoke("archive_project", { id });
}

/** Suggestion only — never executes anything (section 19). */
export async function detectProjectCommands(id: number): Promise<SuggestedCommand[]> {
  return invoke<SuggestedCommand[]>("detect_project_commands", { id });
}

export async function getProjectCommands(id: number): Promise<ProjectCommand[]> {
  return invoke<ProjectCommand[]>("get_project_commands", { id });
}

export async function updateProjectCommands(
  id: number,
  commands: ProjectCommand[],
): Promise<ProjectCommand[]> {
  return invoke<ProjectCommand[]>("update_project_commands", { id, commands });
}

export async function openProjectFolder(id: number): Promise<void> {
  await invoke("open_project_folder", { id });
}

// Phase 2 — chat, manual context, diff viewer (AGENTS.md §6/§15/§16/§17/§19/§20).

/** Mirrors `src-tauri/src/store/conversations.rs::Conversation`. */
export interface Conversation {
  id: number;
  projectId: number;
  title: string;
  createdAt: string;
  archived: boolean;
}

export const MESSAGE_ROLES = ["system", "user", "assistant", "tool_result"] as const;
export type MessageRole = (typeof MESSAGE_ROLES)[number];

/** Mirrors `src-tauri/src/store/messages.rs::Message`. */
export interface ChatMessage {
  id: number;
  conversationId: number;
  role: MessageRole;
  content: string;
  changesetId: number | null;
  createdAt: string;
}

export const RULE_KINDS = ["pin", "exclude", "deny"] as const;
export type RuleKind = (typeof RULE_KINDS)[number];

/** Mirrors `src-tauri/src/store/context.rs::ContextRule`. */
export interface ContextRule {
  id: number;
  projectId: number;
  kind: RuleKind;
  pattern: string;
  builtin: boolean;
  createdAt: string;
}

export const SELECTION_SOURCES = [
  "pinned",
  "error_trace",
  "changeset",
  "search",
  "symbol_map",
] as const;
export type SelectionSource = (typeof SELECTION_SOURCES)[number];

export const EXCLUDED_REASONS = [
  "user_excluded",
  "denylisted",
  "over_file_limit",
  "over_token_limit",
  "unreadable",
] as const;
export type ExcludedReason = (typeof EXCLUDED_REASONS)[number];

/** Mirrors `src-tauri/src/store/context.rs::ContextSelection`. */
export interface ContextSelection {
  id: number;
  conversationId: number;
  messageId: number;
  runId: number | null;
  attempt: number;
  path: string;
  source: SelectionSource;
  rankScore: number | null;
  tokenCount: number;
  included: boolean;
  excludedReason: ExcludedReason | null;
  denylistPattern: string | null;
  createdAt: string;
}

/** Mirrors `src-tauri/src/context/pins.rs::ProjectFile`. */
export interface ProjectFileEntry {
  path: string;
  denylisted: boolean;
  denylistPattern: string | null;
}

/** Mirrors `src-tauri/src/store/usage.rs::Usage`. */
export interface MessageUsage {
  promptTokens: number;
  completionTokens: number;
  cachedTokens: number;
  reasoningTokens: number;
}

/** Mirrors `src-tauri/src/store/usage.rs::UsageSummary`. */
export interface UsageSummary {
  promptTokens: number;
  completionTokens: number;
  cachedTokens: number;
  reasoningTokens: number;
  callCount: number;
}

/** Mirrors `src-tauri/src/ipc/chat.rs::ContextPreviewEntry`. */
export interface ContextPreviewEntry {
  path: string;
  included: boolean;
  tokenCount: number;
  excludedReason: ExcludedReason | null;
}

export async function listConversations(projectId: number): Promise<Conversation[]> {
  return invoke<Conversation[]>("list_conversations", { projectId });
}

export async function getConversation(
  id: number,
): Promise<[Conversation, ChatMessage[]]> {
  return invoke<[Conversation, ChatMessage[]]>("get_conversation", { id });
}

export async function createConversation(projectId: number): Promise<Conversation> {
  return invoke<Conversation>("create_conversation", { projectId });
}

export async function archiveConversation(id: number): Promise<void> {
  await invoke("archive_conversation", { id });
}

export async function renameConversation(id: number, title: string): Promise<void> {
  await invoke("rename_conversation", { id, title });
}

export async function previewContext(projectId: number): Promise<ContextPreviewEntry[]> {
  return invoke<ContextPreviewEntry[]>("preview_context", { projectId });
}

export interface SendMessageResult {
  userMessage: ChatMessage;
  assistantMessageId: number;
}

/**
 * Persists the user message and returns immediately with the assistant
 * message id. Streamed text and completion arrive as events — see
 * `onMessageDelta` / `onMessageComplete` / `onMessageError` below.
 */
export async function sendMessage(input: {
  conversationId: number;
  projectId: number;
  content: string;
}): Promise<SendMessageResult> {
  return invoke<SendMessageResult>("send_message", { input });
}

export async function cancelMessage(messageId: number): Promise<void> {
  await invoke("cancel_message", { messageId });
}

/** Failure degrades to free text in the caller — never thrown to the user unhandled. */
export async function listModels(baseUrl: string): Promise<string[]> {
  return invoke<string[]>("list_models", { baseUrl });
}

export async function getUsageSummary(conversationId: number): Promise<UsageSummary> {
  return invoke<UsageSummary>("get_usage_summary", { conversationId });
}

export async function listProjectFiles(
  projectId: number,
  query: string,
): Promise<ProjectFileEntry[]> {
  return invoke<ProjectFileEntry[]>("list_project_files", { projectId, query });
}

export async function listContextRules(projectId: number): Promise<ContextRule[]> {
  return invoke<ContextRule[]>("list_context_rules", { projectId });
}

export async function addContextRule(
  projectId: number,
  kind: RuleKind,
  pattern: string,
): Promise<ContextRule> {
  return invoke<ContextRule>("add_context_rule", { projectId, kind, pattern });
}

export async function removeContextRule(id: number): Promise<void> {
  await invoke("remove_context_rule", { id });
}

export async function getContextSelection(messageId: number): Promise<ContextSelection[]> {
  return invoke<ContextSelection[]>("get_context_selection", { messageId });
}

// --- Streaming events (AGENTS.md §19) -------------------------------------

export interface MessageDeltaEvent {
  messageId: number;
  text: string;
}

export function onMessageDelta(
  handler: (event: MessageDeltaEvent) => void,
): Promise<UnlistenFn> {
  return listen<MessageDeltaEvent>("message:delta", (e) => handler(e.payload));
}

export interface MessageCompleteEvent {
  messageId: number;
  usage: MessageUsage | null;
  stopped: boolean;
}

export function onMessageComplete(
  handler: (event: MessageCompleteEvent) => void,
): Promise<UnlistenFn> {
  return listen<MessageCompleteEvent>("message:complete", (e) => handler(e.payload));
}

export interface MessageErrorEvent {
  messageId: number;
  code: string;
  message: string;
}

export function onMessageError(
  handler: (event: MessageErrorEvent) => void,
): Promise<UnlistenFn> {
  return listen<MessageErrorEvent>("message:error", (e) => handler(e.payload));
}

export interface ContextResolvedEvent {
  messageId: number;
  fileCount: number;
}

export function onContextResolved(
  handler: (event: ContextResolvedEvent) => void,
): Promise<UnlistenFn> {
  return listen<ContextResolvedEvent>("context:resolved", (e) => handler(e.payload));
}

export function onUsageUpdated(
  handler: (conversationId: number) => void,
): Promise<UnlistenFn> {
  return listen<number>("usage:updated", (e) => handler(e.payload));
}

// --- Phase 3 diff contract, pulled forward (decision C5 / W7) -------------

export const EDIT_OPS = ["create", "replace", "patch", "delete"] as const;
export type EditOp = (typeof EDIT_OPS)[number];

export interface FileDiff {
  path: string;
  op: EditOp;
  language: string;
  oldText: string;
  newText: string;
  additions: number;
  deletions: number;
}

export interface ChangesetDiff {
  changesetId: number;
  summary: string;
  files: FileDiff[];
}
