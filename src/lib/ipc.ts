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
  dataDir: string;
  priceTableSource: string;
  priceTableModels: number;
}

/** Mirrors src-tauri/src/store/settings.rs::UiSettings. */
export interface UiSettings {
  railCollapsed: boolean;
  panelOpen: boolean;
  panelTab: string;
  railWidth: number;
  panelWidth: number;
  canvasOpen: boolean;
  canvasWidth: number;
  /** `system`, `dark`, or `light`. Mirrors `constants.rs::THEMES`. */
  theme: string;
}

/** Mirrors src-tauri/src/store/settings.rs::Settings, which serialises camelCase. */
/** Mirrors `store/settings.rs::GuardSettings` — section 14, read by the Runner. */
export interface GuardSettings {
  maxRepairAttempts: number;
  confirmEachRepair: boolean;
  stopOnRepeatedError: boolean;
  buildTimeoutSeconds: number;
  startTimeoutSeconds: number;
  testTimeoutSeconds: number;
  readinessTimeoutSeconds: number;
  maxExcerptChars: number;
  maxContextFiles: number;
  maxContextTokens: number;
  maxMapTokens: number;
  maxSearchResults: number;
  discoveryTimeoutSeconds: number;
  runBudgetUsd: number;
  dailyBudgetUsd: number;
  logRetentionDays: number;
  maxAgentRounds: number;
  maxLocalToolCalls: number;
  maxWebSearchCalls: number;
  maxAgentToolTokens: number;
  maxFilesPerToolCall: number;
}

export interface Settings {
  provider: ProviderId;
  providerBaseUrl: string;
  model: string;
  /** Mechanical steps only. Blank means "use the main model". */
  utilityModel: string;
  providerTransport: "auto" | "responses" | "chat_completions";
  agenticRetrievalEnabled: boolean;
  webSearchEnabled: boolean;
  activeProjectId: number | null;
  ui: UiSettings;
  guards: GuardSettings;
}

export type ProviderId = "openai" | "anthropic";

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
  return invoke<AppInfo>("get_app_info");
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
export async function getLogs(level: LogLevelFilter, limit: number): Promise<LogRow[]> {
  return queryLogs({ level }, limit);
}

/**
 * Opens an address in the default browser. The scheme is validated in Rust
 * (section 22) — the frontend never reaches the shell itself, which is why the
 * window's capability set stays `core:default` + `opener:default`.
 */
/** §18 filters (Phase 7 G8). `level` "all" or absent means every level. */
export interface LogFilter {
  level?: LogLevelFilter;
  projectId?: number | null;
  runId?: number | null;
  /** Rows strictly older than this id — keyset pagination, newest first. */
  beforeId?: number | null;
}

export async function queryLogs(filter: LogFilter, limit: number): Promise<LogRow[]> {
  return invoke<LogRow[]>("get_logs", {
    filter: {
      level: filter.level && filter.level !== "all" ? filter.level : null,
      projectId: filter.projectId ?? null,
      runId: filter.runId ?? null,
      beforeId: filter.beforeId ?? null,
    },
    limit,
  });
}

/** Writes the current filter to a `.jsonl` the user chooses; null if cancelled. */
export async function exportLogs(filter: LogFilter): Promise<string | null> {
  return invoke<string | null>("export_logs", {
    filter: {
      level: filter.level && filter.level !== "all" ? filter.level : null,
      projectId: filter.projectId ?? null,
      runId: filter.runId ?? null,
      beforeId: null,
    },
  });
}

export async function openAppUrl(url: string): Promise<void> {
  await invoke("open_app_url", { url });
}

/**
 * Whether the project's app URL answers right now. A cross-origin iframe
 * cannot report this — it fires `load` even for a 404 — so the check is made
 * in Rust and the canvas reads the result.
 */
export async function checkAppUrl(url: string): Promise<boolean> {
  return await invoke<boolean>("check_app_url", { url });
}

/** Mirrors src-tauri/src/ipc/open.rs::Framing. */
export interface Framing {
  allowed: boolean;
  /** The header that refused, so the pane can say why it shows no page. */
  refusedBy: string | null;
}

/**
 * Whether the server allows the preview to frame it. A page that refuses
 * renders as a blank rectangle with no error the app can see, so the headers
 * are read before the frame is mounted.
 */
export async function checkAppFraming(url: string): Promise<Framing> {
  return await invoke<Framing>("check_app_framing", { url });
}

/** Mirrors src-tauri/src/ipc/preview.rs::StaticPreview. */
export interface StaticPreview {
  url: string | null;
  reason: string | null;
}

/**
 * Serve a project that has no dev server of its own — a hand-written HTML and
 * CSS project has no start command and never announces an address.
 */
export async function startPreviewServer(projectId: number): Promise<StaticPreview> {
  return await invoke<StaticPreview>("start_preview_server", { projectId });
}

/** Stop serving it, so its files are not reachable after the pane closes. */
export async function stopPreviewServer(projectId: number): Promise<void> {
  await invoke("stop_preview_server", { projectId });
}

// Secrets: the key value crosses this boundary once, inbound, and never returns.
// There is no getApiKey, by design (section 21).
export async function setApiKey(provider: ProviderId, key: string): Promise<void> {
  await invoke("set_api_key", { provider, key });
}

export async function hasApiKey(provider: ProviderId): Promise<boolean> {
  return invoke<boolean>("has_api_key", { provider });
}

export async function clearApiKey(provider: ProviderId): Promise<void> {
  await invoke("clear_api_key", { provider });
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
  /** The address this stack serves on by default; null when unrecognised. */
  appUrl: string | null;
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

export async function listArchivedProjects(): Promise<Project[]> {
  return invoke<Project[]>("list_archived_projects");
}

export async function restoreProject(id: number): Promise<Project> {
  return invoke<Project>("restore_project", { id });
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

/** §7's `git init` with consent, after a one-click import (UX change U3). */
export async function initProjectGit(id: number): Promise<Project> {
  return invoke<Project>("init_project_git", { id });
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
export type MessageDeliveryStatus = "streaming" | "completed" | "failed" | "cancelled";

/** Mirrors `src-tauri/src/store/messages.rs::Message`. */
export interface ChatMessage {
  id: number;
  conversationId: number;
  role: MessageRole;
  content: string;
  changesetId: number | null;
  annotationsJson: string;
  deliveryStatus: MessageDeliveryStatus;
  createdAt: string;
  /** Not part of the stored row — filled in lazily via `listMessageAttachments`. */
  attachments?: AttachmentMeta[];
  /**
   * Not part of the stored row either. Set only right after this message
   * was sent in this session, when the composer already holds the picked
   * images as data URLs — lets the bubble show a thumbnail immediately
   * without round-tripping through `listMessageAttachments` for a message
   * we just sent ourselves.
   */
  localPreviewUrls?: string[];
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
  "agent_search",
  "agent_read",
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
  /** Served from a cache read, billed at a discount. A subset of `promptTokens`. */
  cachedTokens: number;
  /** Written to a cache, billed at a premium. Also a subset of `promptTokens`. */
  cacheWriteTokens: number;
  reasoningTokens: number;
}

/** A cost figure plus the calls it could not price (§17: label, never sum silently). */
export interface CostTotal {
  usd: number;
  unpricedCalls: number;
  calls: number;
}

/** Mirrors `src-tauri/src/store/usage.rs::UsageSummary`. */
export interface UsageSummary {
  promptTokens: number;
  completionTokens: number;
  cachedTokens: number;
  reasoningTokens: number;
  callCount: number;
  conversation: CostTotal;
  today: CostTotal;
  project: CostTotal;
}

/** Mirrors `src-tauri/src/store/usage.rs::ProjectUsage` — the Usage screen's totals. */
export interface ProjectUsage {
  /** Today, every project — the figure the daily budget guard checks. */
  today: CostTotal;
  /**
   * All time, every project — what this app has spent. Not the account
   * balance: calls made with the same key elsewhere are not counted, and no
   * provider exposes remaining credit to read instead.
   */
  account: CostTotal;
  /** All time, this project — its share of the account total. */
  project: CostTotal;
}

/** Mirrors `src-tauri/src/store/usage.rs::ModelCost` — one row of the Usage screen's breakdown. */
export interface ModelCost {
  model: string;
  usd: number;
  unpricedCalls: number;
  calls: number;
  promptTokens: number;
  completionTokens: number;
}

/** Phase 7 G4: 80 % of the daily budget spent — once per local day. */
export interface BudgetWarningEvent {
  spentUsd: number;
  limitUsd: number;
}

export function onBudgetWarning(
  handler: (event: BudgetWarningEvent) => void,
): Promise<UnlistenFn> {
  return listen<BudgetWarningEvent>("budget:warning", (e) => handler(e.payload));
}

/** §19 `log:appended`: a row was written; the Logs tab can live-tail. */
export interface LogAppendedEvent {
  id: number;
  level: LogLevel;
}

export function onLogAppended(handler: (event: LogAppendedEvent) => void): Promise<UnlistenFn> {
  return listen<LogAppendedEvent>("log:appended", (e) => handler(e.payload));
}

/** Mirrors `src-tauri/src/context/assemble.rs::ContextRow` (Phase 6). */
export interface ContextRow {
  path: string;
  source: SelectionSource;
  rankScore: number | null;
  tokenCount: number;
  included: boolean;
  excludedReason: ExcludedReason | null;
  denylistPattern: string | null;
  lines: [number, number] | null;
}

export interface WithheldFile {
  path: string;
  pattern: string;
}

/** Mirrors the serialised half of `assemble.rs::ResolvedContext`. */
export interface ContextPreview {
  rows: ContextRow[];
  symbolMapTokens: number;
  symbolMapIncluded: boolean;
  totalTokens: number;
  withheld: WithheldFile[];
  /** Set when discovery could not run; pins only were resolved (§15). */
  unavailable: string | null;
  droppedTracePaths: number;
}

/** The symbol map's row path in `ContextRow.path`. */
export const SYMBOL_MAP_PATH = "(symbol map)";

export async function listConversations(projectId: number): Promise<Conversation[]> {
  return invoke<Conversation[]>("list_conversations", { projectId });
}

export async function listArchivedConversations(projectId: number): Promise<Conversation[]> {
  return invoke<Conversation[]>("list_archived_conversations", { projectId });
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

/** A genuine, permanent delete — unlike `archiveConversation`, cannot be undone. */
export async function deleteConversation(id: number): Promise<void> {
  await invoke("delete_conversation", { id });
}

export async function restoreConversation(id: number, projectId: number): Promise<Conversation> {
  return invoke<Conversation>("restore_conversation", { id, projectId });
}

export async function renameConversation(id: number, title: string): Promise<void> {
  await invoke("rename_conversation", { id, title });
}

/**
 * Full discovery on a draft message, returned but not recorded (Phase 6
 * F11). `conversationId` null previews as a first message (symbol map due).
 */
export async function previewContext(
  projectId: number,
  conversationId: number | null,
  draft: string,
  contextPaths: string[] = [],
): Promise<ContextPreview> {
  return invoke<ContextPreview>("preview_context", {
    projectId,
    conversationId,
    draft,
    contextPaths,
  });
}

export interface SendMessageResult {
  userMessage: ChatMessage;
  assistantMessageId: number;
}

/** One image attached to an outgoing message — mirrors `ipc::chat::AttachmentInput`. */
export interface AttachmentInput {
  mimeType: string;
  dataBase64: string;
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
  /** Project files selected as context for this message only. */
  contextPaths: string[];
  /** Images sent with this message only — never replayed into later turns. */
  attachments: AttachmentInput[];
}): Promise<SendMessageResult> {
  return invoke<SendMessageResult>("send_message", { input });
}

/** Mirrors `ipc::attachments::PickedImage`. */
export interface PickedImage {
  fileName: string;
  mimeType: string;
  dataBase64: string;
  byteSize: number;
}

/** Opens the OS file picker filtered to images; `null` if the user cancels. */
export async function pickImageFile(): Promise<PickedImage | null> {
  return invoke<PickedImage | null>("pick_image_file");
}

/**
 * Reads a local image file given its absolute path — used when a paste is
 * plain text that looks like a path a screenshot tool wrote to the
 * clipboard instead of the image bytes themselves. `null` for anything
 * that isn't a real, readable, supported image at that exact path, so the
 * caller can fall back to treating the paste as ordinary text.
 */
export async function readImageFileByPath(path: string): Promise<PickedImage | null> {
  return invoke<PickedImage | null>("read_image_file_by_path", { path });
}

/** Mirrors `store::attachments::AttachmentMeta`. */
export interface AttachmentMeta {
  id: number;
  messageId: number;
  mimeType: string;
  byteSize: number;
  createdAt: string;
}

export async function listMessageAttachments(messageId: number): Promise<AttachmentMeta[]> {
  return invoke<AttachmentMeta[]>("list_message_attachments", { messageId });
}

/** Mirrors `ipc::attachments::AttachmentData`. */
export interface AttachmentData {
  mimeType: string;
  dataBase64: string;
}

export async function getAttachmentData(attachmentId: number): Promise<AttachmentData | null> {
  return invoke<AttachmentData | null>("get_attachment_data", { attachmentId });
}

export async function cancelMessage(messageId: number): Promise<void> {
  await invoke("cancel_message", { messageId });
}

/** Provider model discovery; the caller preserves bundled or cached dropdown choices on failure. */
export async function listModels(provider: ProviderId, baseUrl: string): Promise<string[]> {
  return invoke<string[]>("list_models", { provider, baseUrl });
}

export async function getUsageSummary(conversationId: number): Promise<UsageSummary> {
  return invoke<UsageSummary>("get_usage_summary", { conversationId });
}

export async function getProjectUsage(projectId: number): Promise<ProjectUsage> {
  return invoke<ProjectUsage>("get_project_usage", { projectId });
}

/** Account-wide: one API key pays for every project, so this takes none. */
export async function getUsageByModel(): Promise<ModelCost[]> {
  return invoke<ModelCost[]>("get_usage_by_model");
}

export interface AgentToolCall {
  id: number; conversationId: number; messageId: number; runId: number | null;
  attempt: number; roundIndex: number; callIndex: number; providerCallId: string;
  toolName: "list_project_files" | "search_project" | "inspect_symbols" |
    "read_project_files" | "get_git_context" | "get_run_diagnostics" |
    "web_search" | (string & {});
  status: "requested" | "running" | "completed" | "failed" | "blocked" | "cancelled";
  argumentsJson: string; resultMetaJson: string | null; errorCode: string | null;
  errorMessage: string | null; durationMs: number | null; createdAt: string; completedAt: string | null;
}

export interface AgentPlanStep {
  step: string;
  status: "pending" | "in_progress" | "completed";
}

export interface AgentPlanEvent {
  messageId: number;
  explanation: string | null;
  steps: AgentPlanStep[];
}

export interface AgentInputOption { label: string; description: string; }
export interface AgentInputRequestEvent {
  requestId: string; conversationId: number; messageId: number;
  question: string; options: AgentInputOption[];
}

export async function getAgentToolCalls(messageId: number): Promise<AgentToolCall[]> {
  return invoke<AgentToolCall[]>("get_agent_tool_calls", { messageId });
}

export interface AgentToolEvent { conversationId: number; messageId: number; toolCallId: number; toolName: string; status?: string; durationMs?: number; }
export function onAgentToolStarted(handler: (event: AgentToolEvent) => void): Promise<UnlistenFn> {
  return listen<AgentToolEvent>("agent:tool_started", (e) => handler(e.payload));
}
export function onAgentToolCompleted(handler: (event: AgentToolEvent) => void): Promise<UnlistenFn> {
  return listen<AgentToolEvent>("agent:tool_completed", (e) => handler(e.payload));
}
export interface AgentFallbackEvent { conversationId: number; message: string; }
export function onAgentFallback(handler: (event: AgentFallbackEvent) => void): Promise<UnlistenFn> {
  return listen<AgentFallbackEvent>("agent:fallback", (e) => handler(e.payload));
}
/** Live narration from the model while a turn is still running. Ephemeral: it
 *  is never persisted, and it is replaced when the durable message arrives. */
export interface AgentThinkingEvent {
  conversationId: number;
  messageId: number;
  round: number;
  text: string;
}
export function onAgentThinking(handler: (event: AgentThinkingEvent) => void): Promise<UnlistenFn> {
  return listen<AgentThinkingEvent>("agent:thinking", (e) => handler(e.payload));
}

/**
 * Something the turn is doing that is not model output — waiting out a network
 * outage, for one.
 *
 * Distinct from `agent:thinking`, which streams and appends. This replaces:
 * it is a state, and twenty-four appended retry notices would be a wall of
 * near-identical text.
 */
export interface AgentStatusEvent {
  conversationId: number;
  messageId: number;
  round: number;
  text: string;
}
export function onAgentStatus(handler: (event: AgentStatusEvent) => void): Promise<UnlistenFn> {
  return listen<AgentStatusEvent>("agent:status", (e) => handler(e.payload));
}
export interface AgentRoundEvent {
  conversationId: number;
  messageId: number;
  round: number;
  maxRounds: number;
}
export function onAgentRoundStarted(handler: (event: AgentRoundEvent) => void): Promise<UnlistenFn> {
  return listen<AgentRoundEvent>("agent:round_started", (e) => handler(e.payload));
}
export function onAgentPlanUpdated(handler: (event: AgentPlanEvent) => void): Promise<UnlistenFn> {
  return listen<AgentPlanEvent>("agent:plan_updated", (e) => handler(e.payload));
}
export function onAgentInputRequested(handler: (event: AgentInputRequestEvent) => void): Promise<UnlistenFn> {
  return listen<AgentInputRequestEvent>("agent:user_input_requested", (e) => handler(e.payload));
}
export function onAgentInputResolved(handler: (event: { requestId: string; messageId: number }) => void): Promise<UnlistenFn> {
  return listen("agent:user_input_resolved", (e) => handler(e.payload as { requestId: string; messageId: number }));
}
export async function respondToAgentInput(messageId: number, requestId: string, answer: string): Promise<void> {
  await invoke("respond_to_agent_input", { messageId, requestId, answer });
}
export async function cancelAgentInput(messageId: number, requestId: string): Promise<void> {
  await invoke("cancel_agent_input", { messageId, requestId });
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
  tokens?: number;
  withheld?: WithheldFile[];
}

export function onContextResolved(
  handler: (event: ContextResolvedEvent) => void,
): Promise<UnlistenFn> {
  return listen<ContextResolvedEvent>("context:resolved", (e) => handler(e.payload));
}

/** §15 failure behaviour: discovery could not run; the message went out with pins only. */
export interface ContextUnavailableEvent {
  conversationId: number;
  reason: string;
}

export function onContextUnavailable(
  handler: (event: ContextUnavailableEvent) => void,
): Promise<UnlistenFn> {
  return listen<ContextUnavailableEvent>("context:unavailable", (e) => handler(e.payload));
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

// --- Phase 3: changesets, the Apply gate, and runs (AGENTS.md §6, §9, §10, §19)

export const CHANGESET_STATUSES = [
  "proposed",
  "applied",
  "rejected",
  "superseded",
  "invalid",
  "reverted",
  "reapplied",
] as const;
export type ChangesetStatus = (typeof CHANGESET_STATUSES)[number];

/** Section 6's list plus `file_exists` (phase-3 decision C8). */
export const VALIDATION_STATUSES = [
  "valid",
  "ambiguous_match",
  "no_match",
  "path_escape",
  "file_missing",
  "file_exists",
] as const;
export type ValidationStatus = (typeof VALIDATION_STATUSES)[number];

/** Mirrors `src-tauri/src/store/changesets.rs::Changeset`. */
export interface Changeset {
  id: number;
  conversationId: number;
  projectId: number;
  status: ChangesetStatus;
  summary: string;
  origin: "user_request" | "repair";
  repairAttempt: number;
  createdAt: string;
  appliedAt: string | null;
  /** The run a repair proposal belongs to (Phase 5 E6); null for an initial proposal. */
  runId: number | null;
}

/** Mirrors `src-tauri/src/changeset/diff.rs::FileSummary`. */
export interface ChangesetFile {
  path: string;
  op: EditOp;
  additions: number;
  deletions: number;
  validationStatus: ValidationStatus;
  reason: string | null;
}

export const RUN_STATUSES = [
  "running",
  "succeeded",
  "failed",
  "cancelled",
  "budget_exceeded",
  "attempts_exhausted",
] as const;
export type RunStatus = (typeof RUN_STATUSES)[number];

export const RUN_STAGES = ["checkpoint", "apply", "build", "start", "test", "repair"] as const;
export type RunStage = (typeof RUN_STAGES)[number];

export const STEP_STATUSES = ["pending", "running", "passed", "failed", "skipped"] as const;
export type StepStatus = (typeof STEP_STATUSES)[number];

/** Mirrors `src-tauri/src/store/runs.rs::Run`. */
export interface Run {
  id: number;
  projectId: number;
  changesetId: number;
  status: RunStatus;
  checkpointSha: string | null;
  attemptsUsed: number;
  attemptsLimit: number;
  costUsdTotal: number;
  startedAt: string;
  endedAt: string | null;
  /** Set when Revert was used (Phase 4 D3); a run is reverted at most once. */
  revertedAt: string | null;
}

/** `Run` plus whether its checkpoint step passed — the Revert precondition. */
export type RunSummary = Run & { checkpointPassed: boolean };

/** One Runs-tab row. Mirrors `src-tauri/src/store/runs.rs::RunListItem`. */
export interface RunListItem {
  run: Run;
  changesetSummary: string;
  checkpointPassed: boolean;
  steps: RunStep[];
}

/** Mirrors `src-tauri/src/store/runs.rs::RunStep`. */
export interface RunStep {
  id: number;
  runId: number;
  attempt: number;
  stage: RunStage;
  status: StepStatus;
  command: string | null;
  exitCode: number | null;
  durationMs: number | null;
  outputPath: string | null;
  outputExcerpt: string | null;
}

/** Mirrors `src-tauri/src/ipc/changesets.rs::ChangesetView`. */
export interface ChangesetView {
  changeset: Changeset;
  files: ChangesetFile[];
  run: RunSummary | null;
  reasons: string[];
  parseFailed: boolean;
}

/** Mirrors `src-tauri/src/ipc/changesets.rs::RunView`. */
export interface RunView {
  run: Run;
  steps: RunStep[];
}

export async function getMessage(id: number): Promise<ChatMessage> {
  return invoke<ChatMessage>("get_message", { id });
}

export async function getChangeset(id: number): Promise<ChangesetView> {
  return invoke<ChangesetView>("get_changeset", { id });
}

export async function getChangesetDiff(id: number): Promise<ChangesetDiff> {
  return invoke<ChangesetDiff>("get_changeset_diff", { id });
}

/** A dependency a proposal adds that the npm registry does not have. */
export interface MissingDependency {
  /** The manifest the name was written into. */
  path: string;
  /** The name exactly as written, so a typo is visible. */
  name: string;
  /** A published name worth suggesting instead, when there is one. */
  suggestion: string | null;
}

/**
 * Dependencies in this proposal that npm cannot install.
 *
 * Reaches the network, so it is asked for after the proposal is on screen
 * rather than as part of rendering it. An empty array means nothing to warn
 * about — which also covers being offline, since a name that cannot be
 * resolved is never reported as missing.
 */
export async function changesetMissingDependencies(
  id: number,
): Promise<MissingDependency[]> {
  return invoke<MissingDependency[]>("changeset_missing_dependencies", { id });
}

/** Mirrors `runner/timeline.rs::TimelineEntry`. */
export interface TimelineEntry {
  changesetId: number;
  /** Position on the project's timeline, counting applied changes from 1. */
  position: number;
  summary: string;
  appliedAt: string | null;
  /** Whether this change is part of the project's current state. */
  active: boolean;
  /** Whether this is the one change that may be re-applied next. */
  canReapply: boolean;
  /** Whether this change can be undone, returning to the position before it. */
  canUndoThis: boolean;
  /** Whether this change can be kept while everything after it is undone. */
  canRevertTo: boolean;
  /** Why re-apply is unavailable, when the reason is worth showing. */
  blockedReason: string | null;
}

/** Every applied change for this project, oldest position first. */
export async function projectTimeline(projectId: number): Promise<TimelineEntry[]> {
  return invoke<TimelineEntry[]>("project_timeline", { projectId });
}

/**
 * Undo every change after `position`. Reverting may jump to any position.
 * Returns the timeline as it now stands.
 */
export async function revertToPosition(
  projectId: number,
  position: number,
): Promise<TimelineEntry[]> {
  return invoke<TimelineEntry[]>("revert_to_position", { projectId, position });
}

/**
 * Write the next reverted change back. Only the next one is accepted; the
 * backend refuses a skip rather than relying on the interface to prevent it.
 */
export async function reapplyChangeset(
  projectId: number,
  changesetId: number,
): Promise<TimelineEntry[]> {
  return invoke<TimelineEntry[]>("reapply_changeset", { projectId, changesetId });
}

/** The project's timeline moved, so anything showing it should re-read. */
export interface TimelineEvent {
  projectId: number;
}

export function onTimelineMoved(
  handler: (event: TimelineEvent) => void,
): Promise<UnlistenFn> {
  return listen<TimelineEvent>("project:timeline", (e) => handler(e.payload));
}

export async function rejectChangeset(id: number): Promise<void> {
  await invoke("reject_changeset", { id });
}

/**
 * The Apply gate (section 10). The only call that leads to a write, and it
 * is made only from the Apply button. Returns the run as soon as its row
 * exists; progress arrives as `run:state` / `run:complete` events.
 */
export async function applyChangeset(id: number): Promise<Run> {
  return invoke<Run>("apply_changeset", { id });
}

export async function getRun(id: number): Promise<RunView> {
  return invoke<RunView>("get_run", { id });
}

/**
 * Section 11's revert. Called only from `RevertDialog`'s confirm button —
 * never automatically (section 8).
 */
export async function revertRun(id: number): Promise<Run> {
  return invoke<Run>("revert_run", { id });
}

export async function listRuns(projectId: number): Promise<RunListItem[]> {
  return invoke<RunListItem[]>("list_runs", { projectId });
}

/** Section 8: Cancel — kills the current process; the run ends `cancelled`. */
export async function cancelRun(id: number): Promise<void> {
  await invoke("cancel_run", { id });
}

/** Reveal a stage log (or a project file) in the OS file manager. */
export async function openPath(path: string): Promise<void> {
  await invoke("open_path", { path });
}

export async function openLogFile(): Promise<void> {
  await invoke("open_log_file");
}

// --- Phase 5: run events (AGENTS.md §19 `run:step`, `run:output`) ----------

export type OutputSource = "out" | "err";

export interface OutputLine {
  source: OutputSource;
  text: string;
}

export interface RunStepEvent {
  runId: number;
  step: RunStep;
}

export function onRunStep(handler: (event: RunStepEvent) => void): Promise<UnlistenFn> {
  return listen<RunStepEvent>("run:step", (e) => handler(e.payload));
}

export interface RunOutputEvent {
  runId: number;
  stepId: number;
  stage: RunStage;
  lines: OutputLine[];
}

export function onRunOutput(handler: (event: RunOutputEvent) => void): Promise<UnlistenFn> {
  return listen<RunOutputEvent>("run:output", (e) => handler(e.payload));
}

/** A row the backend created on its own (decision C6; Phase 5 repairs). */
export interface MessageCreatedEvent {
  message: ChatMessage;
}

export function onMessageCreated(
  handler: (event: MessageCreatedEvent) => void,
): Promise<UnlistenFn> {
  return listen<MessageCreatedEvent>("message:created", (e) => handler(e.payload));
}

export interface ChangesetProposedEvent {
  changesetId: number;
  messageId: number;
  summary: string;
  fileCount: number;
}

export function onChangesetProposed(
  handler: (event: ChangesetProposedEvent) => void,
): Promise<UnlistenFn> {
  return listen<ChangesetProposedEvent>("changeset:proposed", (e) => handler(e.payload));
}

export interface ChangesetInvalidEvent {
  changesetId: number;
  messageId: number;
  reasons: string[];
  /** True when a reformat attempt follows this rejection (section 9). */
  reformatting: boolean;
}

export function onChangesetInvalid(
  handler: (event: ChangesetInvalidEvent) => void,
): Promise<UnlistenFn> {
  return listen<ChangesetInvalidEvent>("changeset:invalid", (e) => handler(e.payload));
}

export interface RunStateEvent {
  runId: number;
  changesetId: number;
  state: string;
}

export function onRunState(handler: (event: RunStateEvent) => void): Promise<UnlistenFn> {
  return listen<RunStateEvent>("run:state", (e) => handler(e.payload));
}

export interface RunCompleteEvent {
  runId: number;
  changesetId: number;
  status: RunStatus;
  message: string;
}

export function onRunComplete(
  handler: (event: RunCompleteEvent) => void,
): Promise<UnlistenFn> {
  return listen<RunCompleteEvent>("run:complete", (e) => handler(e.payload));
}

/** What the project's saved start command is, before running it. */
export interface StartPlan {
  /** The command as saved, or null when the project has none. */
  command: string | null;
  /** Whether a start process for this project is already running. */
  running: boolean;
  /**
   * Whether the address is answering, whoever started it. `running` is only
   * true for a server this app can stop; a server left from before a restart
   * serves the preview but is not ours to kill.
   */
  serving: boolean;
}

/** What a start attempt came to. */
export interface StartOutcome {
  /** The address the server reported, when it announced one in time. */
  url: string | null;
  command: string;
  /**
   * Why the command is not serving, when it exited instead of staying up —
   * most often a scaffolded project whose dependencies are not installed yet.
   * Null when the command is still running.
   */
  failure: string | null;
  /** The tail of a failed command's output, for causes the reason misses. */
  output: string | null;
}

/**
 * The project's own saved start command — whatever stack it is for. Nothing is
 * guessed and no model is involved, so starting a project costs nothing.
 */
export async function projectStartPlan(projectId: number): Promise<StartPlan> {
  return invoke<StartPlan>("project_start_plan", { projectId });
}

export async function startProject(projectId: number): Promise<StartOutcome> {
  return invoke<StartOutcome>("start_project", { projectId });
}

/** Stops the project's running start process. False when none was running. */
export async function stopProject(projectId: number): Promise<boolean> {
  return invoke<boolean>("stop_project", { projectId });
}

/** A start command announced the address it bound to, and it was saved. */
export interface AppUrlEvent {
  projectId: number;
  appUrl: string;
}

export function onAppUrlDetected(
  handler: (event: AppUrlEvent) => void,
): Promise<UnlistenFn> {
  return listen<AppUrlEvent>("project:app-url", (e) => handler(e.payload));
}

/**
 * A project's stage commands were detected and saved by the backend.
 *
 * Emitted after an apply that revealed a stack the project did not have
 * before — the agent scaffolding a project into an empty folder, typically.
 * The payload carries only the id: the commands themselves are re-read, so
 * there is one source of truth for what is stored.
 */
export interface ProjectCommandsEvent {
  projectId: number;
}

export function onProjectCommandsDetected(
  handler: (event: ProjectCommandsEvent) => void,
): Promise<UnlistenFn> {
  return listen<ProjectCommandsEvent>("project:commands", (e) => handler(e.payload));
}
