import { invoke } from '@tauri-apps/api/core';
import { listen } from '@tauri-apps/api/event';
import { CoreApiError, toCoreApiError } from './errors';

export { CoreApiError, toCoreApiError };

export type TreeEntryKind = 'dir' | 'file';

export interface TreeEntry {
  name: string;
  path: string;
  kind: TreeEntryKind;
  readonly_protected?: boolean;
  size_bytes?: number;
  modified_ms?: number;
  children?: TreeEntry[];
}

export interface NoteDocument {
  path: string;
  content: string;
  sha256: string;
  readonly_protected: boolean;
  in_embedded_repo?: boolean;
}

export interface MoveOpResult {
  from: string;
  to: string;
  relinked_files: string[];
  warnings: ProposalWarning[];
  updated_spaces: string[];
}

export interface TrashOpResult {
  path: string;
  removed_spaces: string[];
}

export interface HealthInfo {
  ok: boolean;
  pid: number;
  version: string;
  vault_name: string;
  vault_root?: string;
  vault_id?: string;
}

export interface VaultSettings {
  protected_paths: string[];
  extra_deny_paths: string[];
  inbox_dir: string | null;
  attachments_dir: string;
  show_dotfiles: boolean;
}

export interface RecentVaultEntry {
  path: string;
  name: string;
  vault_id: string;
  last_opened_ms: number;
}

export interface AppConfig {
  active_vault_root: string | null;
  recent_vaults: RecentVaultEntry[];
  ui_preferences: Record<string, unknown>;
}

export interface VaultSwitchResult {
  vault_root: string;
  vault_name: string;
  vault_id: string;
  recent_vaults: RecentVaultEntry[];
}

export interface SearchHit {
  path: string;
  title: string;
  snippet: string;
  score: number;
  line?: number;
}

export type SearchMode = 'lexical' | 'semantic' | 'hybrid';

export interface SearchResponse {
  hits: SearchHit[];
  mode_used: string;
  degraded: boolean;
  message?: string | null;
}

export interface RelatedNoteHit {
  path: string;
  title: string;
  snippet: string;
  score: number;
  source: string;
}

export interface RelatedNotesResponse {
  hits: RelatedNoteHit[];
  degraded: boolean;
  message?: string | null;
}

export interface IndexStatus {
  available: boolean;
  binary_path?: string | null;
  milvus_path: string;
  last_indexed_at_ms?: number | null;
  last_indexed_files: number;
  degraded: boolean;
  message: string;
}

export interface ReindexResult {
  fts_stats: {
    indexed_files: number;
    skipped_invalid_utf8: number;
    skipped_denied: number;
    total_links: number;
    duration_ms: number;
  };
  memsearch_indexed: boolean;
  whitelisted_files: number;
  degraded: boolean;
  message: string;
}

export type LlmProviderKind = 'open_ai_compatible' | 'gemini';

export interface LlmStatus {
  active_provider: LlmProviderKind;
  openai_base_url: string;
  openai_model: string;
  openai_key_configured: boolean;
  gemini_base_url: string;
  gemini_model: string;
  gemini_key_configured: boolean;
  ready: boolean;
}

export interface UpdateLlmSettingsReq {
  active_provider?: LlmProviderKind;
  openai_base_url?: string;
  openai_model?: string;
  gemini_base_url?: string;
  gemini_model?: string;
  openai_api_key?: string;
  gemini_api_key?: string;
}

export interface SleepCursor {
  last_consolidated_at_ms: number;
  last_consolidated_path?: string | null;
}

export interface SleepState {
  enabled: boolean;
  schedule_hour: number;
  schedule_minute: number;
  interval_hours: number;
  cooldown_minutes: number;
  last_consolidated_at_ms?: number | null;
  last_consolidated_path?: string | null;
  space_cursors?: Record<string, SleepCursor>;
  inbox_cursor?: SleepCursor | null;
  last_run_at_ms?: number | null;
  last_run_status?: string | null;
  last_proposal_count: number;
}

export interface UpdateSleepConfigReq {
  enabled?: boolean;
  schedule_hour?: number;
  schedule_minute?: number;
  interval_hours?: number;
  cooldown_minutes?: number;
}

export interface AgentToolBadge {
  call_id: string;
  tool: string;
  ok: boolean;
  summary: string;
  egress_filtered: boolean;
}

export interface AgentProposalBadge {
  proposal_id: string;
  title: string;
}

export interface SleepRunReport {
  trigger: 'manual' | 'scheduled' | 'wake_catch_up';
  dry_run: boolean;
  skipped_cooldown: boolean;
  scanned_files: string[];
  scanned_inbox_files?: string[];
  scanned_spaces?: string[];
  skipped_egress_count: number;
  repo_summaries_count: number;
  has_more?: boolean;
  remaining_files?: number;
  created_proposals: AgentProposalBadge[];
  summary: string;
  state: SleepState;
}

export interface AgentTurnRecord {
  id: string;
  role: 'user' | 'assistant' | string;
  content: string;
  explicit_refs?: string[];
  tool_calls?: AgentToolBadge[];
  proposals?: AgentProposalBadge[];
  timestamp_ms: number;
}

export interface AgentSession {
  id: string;
  title: string;
  updated_at_ms: number;
  records: AgentTurnRecord[];
}

export interface AgentSessionSummary {
  id: string;
  title: string;
  updated_at_ms: number;
  message_count: number;
}

export type AgentStreamEvent =
  | { type: 'text_delta'; session_id: string; delta: string }
  | {
      type: 'tool_call_start';
      session_id: string;
      call_id: string;
      tool: string;
      args: Record<string, unknown>;
    }
  | {
      type: 'tool_call_result';
      session_id: string;
      call_id: string;
      tool: string;
      ok: boolean;
      summary: string;
      egress_filtered: boolean;
    }
  | { type: 'proposal_created'; session_id: string; proposal_id: string; title: string }
  | { type: 'done'; session_id: string; final_text: string }
  | { type: 'error'; session_id: string; message: string };

export interface LinkRef {
  src_path: string;
  raw_target: string;
  resolved_path: string | null;
  alias?: string;
  embed: boolean;
  line: number;
  readonly_protected: boolean;
}

export interface LinkGraph {
  outgoing: LinkRef[];
  backlinks: LinkRef[];
  unresolved: string[];
}

export interface AttachmentResult {
  path: string;
  embed: string;
}

export interface AssetBytesResult {
  path: string;
  mimeType: string;
  bytes: Uint8Array;
}

export type CallerRole = 'human_ui' | 'interactive_agent' | 'sleep_agent';
export type ProposalStatus = 'pending' | 'approved' | 'rejected';

export interface EditFileOp {
  path: string;
  base_sha256: string;
  new_content: string;
  unified_diff: string;
}

export interface GlossaryPatch {
  canonical: string;
  aliases: string[];
  description?: string;
}

export type ProposalOp =
  | {
      kind: 'edit_file';
      path: string;
      base_sha256: string;
      new_content: string;
      unified_diff: string;
    }
  | {
      kind: 'create_file';
      path: string;
      content: string;
    }
  | {
      kind: 'move_and_relink';
      from: string;
      to: string;
      companion_audio_moves: [string, string][];
      relink_edits: EditFileOp[];
    }
  | {
      kind: 'glossary_merge';
      base_sha256: string;
      entries: GlossaryPatch[];
    }
  | {
      kind: 'project_bind';
      base_sha256?: string | null;
      project_id: string;
      repo_id?: string | null;
      vault_dir?: string | null;
      repo_path: string;
      allow_source_egress: boolean;
    };

export type ProposalWarning = {
  kind: 'protected_backlink_warning';
  path: string;
  line: number;
  raw_target: string;
  message: string;
};

export interface SourceRef {
  path: string;
  line?: number;
  excerpt?: string;
}

export interface Proposal {
  id: string;
  title: string;
  rationale: string;
  created_by: CallerRole;
  status: ProposalStatus;
  ops: ProposalOp[];
  source_refs: SourceRef[];
  warnings: ProposalWarning[];
  created_at_ms: number;
  updated_at_ms: number;
  resolution_reason?: string;
  applied_paths: string[];
}

export interface ProposalListResult {
  proposals: Proposal[];
  pending_count: number;
}

export interface ApproveResult {
  proposal: Proposal;
  applied_paths: string[];
}

export interface CreateProposalReq {
  title: string;
  rationale: string;
  ops: ProposalOp[];
  source_refs?: SourceRef[];
}

export type RepoStatus = 'connected' | 'directory_connected' | 'missing' | 'unbound';
export type RepoKind = 'external' | 'embedded';
export type SpaceDirStatus = 'ok' | 'missing';

export interface BindRepoReq {
  space_id: string;
  repo_id?: string | null;
  kind?: RepoKind | null;
  path: string;
  label?: string | null;
  allow_source_egress: boolean;
  focus_paths?: string[] | null;
}

export interface RepoManifest {
  id: string;
  kind: RepoKind;
  path: string;
  label?: string | null;
  allow_source_egress: boolean;
  focus_paths?: string[];
  auto_detected: boolean;
  repo_status: RepoStatus;
}

export interface ProjectManifest {
  id: string;
  display_name: string;
  vault_dir: string;
  dir_status: SpaceDirStatus;
  sleep_enabled: boolean;
  repos: RepoManifest[];
  repo_path?: string | null;
  allow_source_egress: boolean;
  repo_status: RepoStatus;
  wiki_page?: string | null;
  wiki_exists: boolean;
  doc_count: number;
  audio_count: number;
  docs: string[];
  audio_files: string[];
}

export interface UpsertSpaceReq {
  space_id?: string | null;
  vault_dir: string;
  display_name?: string | null;
  sleep_enabled?: boolean | null;
  wiki_page?: string | null;
}

export interface GitCommitSummary {
  hash: string;
  short_hash: string;
  author: string;
  date: string;
  subject: string;
  stat_summary?: string | null;
}

export interface GitSummary {
  project_id: string;
  repo_id?: string | null;
  repo_status: RepoStatus;
  branch?: string | null;
  commits: GitCommitSummary[];
  raw_stat: string;
}

export interface RepoTreeEntry {
  name: string;
  path: string;
  kind: TreeEntryKind;
  size_bytes?: number;
}

export interface RepoFileContent {
  project_id: string;
  repo_id?: string | null;
  path: string;
  content: string;
  sha256: string;
  size_bytes: number;
}

export interface UpsertProjectBindingReq {
  project_id: string;
  repo_path: string;
  allow_source_egress: boolean;
  display_name?: string | null;
  vault_dir?: string | null;
  wiki_page?: string | null;
  base_sha256?: string | null;
}

export interface GlossaryEntry {
  canonical: string;
  aliases: string[];
  description?: string | null;
  project_id?: string | null;
  kind?: string | null;
}

export interface GlossaryListResult {
  entries: GlossaryEntry[];
  sha256?: string | null;
}

export type CaptureMode = 'both' | 'mic' | 'system';
export type PermissionState = 'granted' | 'denied' | 'not_determined';
export type RecordingState = 'idle' | 'recording' | 'stopping';
export type CaptureJobStatus = 'pending' | 'running' | 'failed' | 'completed';

export type GitignoreStatus =
  | { status: 'already_ignored'; path: string }
  | { status: 'needs_confirmation'; path: string; missing_patterns: string[] }
  | { status: 'updated'; path: string; added_patterns: string[] };

export interface GlossaryHint {
  canonical: string;
  matched_alias: string;
  occurrences: number;
  kind?: string | null;
  description?: string | null;
  applied: boolean;
}

export interface ImportTranscriptReq {
  project_id: string;
  raw_text: string;
  title?: string | null;
  apply_glossary?: boolean | null;
}

export interface TranscriptPreview {
  suggested_title: string;
  target_rel_path: string;
  placement_in_subfolder: boolean;
  cleaned_markdown: string;
  removed_duplicates: number;
  block_count: number;
  glossary_hints: GlossaryHint[];
}

export interface ImportResult {
  path: string;
  cache_id: string;
  suggested_title: string;
  placement_in_subfolder: boolean;
  removed_duplicates: number;
  block_count: number;
  glossary_hints: GlossaryHint[];
  content: string;
  sha256: string;
}

export interface RecordingSession {
  session_id: string;
  project_id: string;
  mode: CaptureMode;
  audio_rel_path: string;
  started_at_ms: number;
}

export interface AsrProviderStatus {
  id: string;
  label: string;
  configured: boolean;
}

export interface RecordingStatus {
  state: RecordingState;
  session?: RecordingSession | null;
  active_job_count: number;
  helper_available: boolean;
  asr_providers: AsrProviderStatus[];
}

export interface PermissionStatus {
  mic: PermissionState;
  system_audio: PermissionState;
  helper_available: boolean;
  error?: string | null;
}

export interface CaptureJob {
  id: string;
  audio_path: string;
  audio_rel_path: string;
  audio_sha256: string;
  status: CaptureJobStatus;
  last_error?: string | null;
  markdown?: string | null;
  transcript_path?: string | null;
  provider?: string | null;
  gitignore_status?: GitignoreStatus | null;
  updated_at_ms: number;
}

export type CoreEvent =
  | { type: 'ready'; version: string }
  | { type: 'note_updated'; path: string; sha256: string }
  | { type: 'vault_changed' }
  | {
      type: 'proposal_updated';
      proposal_id: string;
      status: ProposalStatus;
      pending_count: number;
    }
  | {
      type: 'recording_level';
      session_id: string;
      mic_db: number;
      sys_db: number;
      elapsed_sec: number;
    }
  | {
      type: 'recording_state_changed';
      state: RecordingState;
      session?: RecordingSession | null;
    }
  | {
      type: 'capture_job_updated';
      job_id: string;
      status: CaptureJobStatus;
      transcript_path?: string | null;
      last_error?: string | null;
    }
  | { type: 'agent_event'; event: AgentStreamEvent }
  | { type: 'sleep_status_changed'; state: SleepState }
  | { type: 'vault_switched'; vault_root: string; vault_name: string; vault_id: string };

interface HttpConfig {
  apiUrl: string;
  token: string;
}

const SESSION_KEY = 'knote.dev.http_config';

export function isTauriRuntime(): boolean {
  return typeof window !== 'undefined' && '__TAURI_INTERNALS__' in window;
}

async function invokeCore<T>(cmd: string, args?: Record<string, unknown>): Promise<T> {
  try {
    return await invoke<T>(cmd, args);
  } catch (err) {
    throw toCoreApiError(err);
  }
}

function resolveHttpConfig(): HttpConfig | null {
  if (typeof window === 'undefined') return null;

  const injected = window.__KNOTE_CONFIG__;
  if (injected?.apiUrl && injected?.token) {
    return { apiUrl: injected.apiUrl.replace(/\/+$/, ''), token: injected.token };
  }

  const params = new URLSearchParams(window.location.search);
  const queryApi = params.get('api');
  const queryToken = params.get('token');
  if (queryApi && queryToken) {
    const cfg = { apiUrl: queryApi.replace(/\/+$/, ''), token: queryToken };
    try {
      window.sessionStorage.setItem(SESSION_KEY, JSON.stringify(cfg));
    } catch {
      // Ignore storage failures in restricted contexts.
    }
    return cfg;
  }

  const envApi = import.meta.env.VITE_KNOTE_API_URL as string | undefined;
  const envToken = import.meta.env.VITE_KNOTE_BEARER_TOKEN as string | undefined;
  if (envApi && envToken) {
    return { apiUrl: envApi.replace(/\/+$/, ''), token: envToken };
  }

  try {
    const cached = window.sessionStorage.getItem(SESSION_KEY);
    if (cached) {
      const parsed = JSON.parse(cached) as Partial<HttpConfig>;
      if (parsed.apiUrl && parsed.token) {
        return { apiUrl: parsed.apiUrl.replace(/\/+$/, ''), token: parsed.token };
      }
    }
  } catch {
    // Ignore storage parse failures.
  }

  return null;
}

function uint8ToBase64(bytes: Uint8Array): string {
  const chunkSize = 0x8000;
  let binary = '';
  for (let i = 0; i < bytes.length; i += chunkSize) {
    const slice = bytes.subarray(i, i + chunkSize);
    binary += String.fromCharCode(...slice);
  }
  return btoa(binary);
}

function base64ToUint8(b64: string): Uint8Array {
  const binary = atob(b64);
  const bytes = new Uint8Array(binary.length);
  for (let i = 0; i < binary.length; i += 1) {
    bytes[i] = binary.charCodeAt(i);
  }
  return bytes;
}

async function httpRequest<T>(path: string, init: RequestInit = {}): Promise<T> {
  const cfg = resolveHttpConfig();
  if (!cfg) {
    throw new CoreApiError(
      '未连接到 Knote Core（请在 Knote.app 内运行，或传入 ?api=...&token=... 连接本地 Core）',
      0,
      'disconnected',
    );
  }

  const headers = new Headers(init.headers);
  headers.set('Authorization', `Bearer ${cfg.token}`);
  if (init.body && !headers.has('Content-Type')) {
    headers.set('Content-Type', 'application/json');
  }

  const res = await fetch(`${cfg.apiUrl}${path}`, { ...init, headers });
  const text = await res.text();
  let json: Record<string, unknown> = {};
  if (text) {
    try {
      json = JSON.parse(text) as Record<string, unknown>;
    } catch {
      json = {};
    }
  }

  if (!res.ok) {
    const message =
      typeof json.message === 'string' ? json.message : `请求失败 (HTTP ${res.status})`;
    const code =
      typeof json.code === 'string'
        ? json.code
        : typeof json.error === 'string'
          ? json.error
          : 'request_failed';
    throw new CoreApiError(message, res.status, code);
  }

  return json as unknown as T;
}

// Cache resolved asset ObjectURLs so editor decorations never re-fetch on keystrokes.
const assetBlobCache = new Map<string, { url: string; mimeType: string }>();

export function clearAssetBlobCache(): void {
  for (const entry of assetBlobCache.values()) {
    URL.revokeObjectURL(entry.url);
  }
  assetBlobCache.clear();
}

export const coreClient = {
  async health(): Promise<HealthInfo> {
    if (isTauriRuntime()) {
      return invokeCore<HealthInfo>('core_health');
    }
    return httpRequest<HealthInfo>('/api/v1/health');
  },

  async listTree(dir?: string): Promise<TreeEntry[]> {
    if (isTauriRuntime()) {
      return invokeCore<TreeEntry[]>('vault_list_tree', { dir: dir ?? null });
    }
    const qs = dir ? `?dir=${encodeURIComponent(dir)}` : '';
    const res = await httpRequest<{ entries: TreeEntry[] }>(`/api/v1/vault/tree${qs}`);
    return res.entries;
  },

  async readNote(path: string): Promise<NoteDocument> {
    if (isTauriRuntime()) {
      return invokeCore<NoteDocument>('vault_read_note', { path });
    }
    return httpRequest<NoteDocument>(`/api/v1/vault/note?path=${encodeURIComponent(path)}`);
  },

  async writeNoteHuman(
    path: string,
    content: string,
    expectedSha256: string | null,
  ): Promise<NoteDocument> {
    if (isTauriRuntime()) {
      return invokeCore<NoteDocument>('vault_write_note_human', {
        path,
        content,
        expectedSha256,
      });
    }
    return httpRequest<NoteDocument>('/api/v1/vault/note', {
      method: 'PUT',
      body: JSON.stringify({
        path,
        content,
        expected_sha256: expectedSha256,
      }),
    });
  },

  async createFolder(path: string): Promise<string> {
    if (isTauriRuntime()) {
      return invokeCore<string>('vault_create_folder', { path });
    }
    const res = await httpRequest<{ path: string }>('/api/v1/vault/folder', {
      method: 'POST',
      headers: { 'X-Knote-Caller': 'human' },
      body: JSON.stringify({ path }),
    });
    return res.path;
  },

  async createFileHuman(path: string, content = ''): Promise<NoteDocument> {
    if (isTauriRuntime()) {
      return invokeCore<NoteDocument>('vault_create_file_human', { path, content });
    }
    return httpRequest<NoteDocument>('/api/v1/vault/file', {
      method: 'POST',
      headers: { 'X-Knote-Caller': 'human' },
      body: JSON.stringify({ path, content }),
    });
  },

  async renameOrMove(from: string, to: string): Promise<MoveOpResult> {
    if (isTauriRuntime()) {
      return invokeCore<MoveOpResult>('vault_rename_or_move', { from, to });
    }
    return httpRequest<MoveOpResult>('/api/v1/vault/move', {
      method: 'POST',
      headers: { 'X-Knote-Caller': 'human' },
      body: JSON.stringify({ from, to }),
    });
  },

  async trashItem(path: string): Promise<TrashOpResult> {
    if (isTauriRuntime()) {
      return invokeCore<TrashOpResult>('vault_trash_item', { path });
    }
    return httpRequest<TrashOpResult>('/api/v1/vault/trash', {
      method: 'POST',
      headers: { 'X-Knote-Caller': 'human' },
      body: JSON.stringify({ path }),
    });
  },

  async revealInFinder(path: string): Promise<void> {
    if (!isTauriRuntime()) {
      throw new CoreApiError(
        '「在 Finder 中显示」仅在 Knote 桌面端（Tauri）可用。',
        0,
        'desktop_only',
      );
    }
    await invokeCore<void>('vault_reveal_in_finder', { path });
  },

  async openExternal(path: string): Promise<void> {
    if (!isTauriRuntime()) {
      throw new CoreApiError(
        '「用系统默认应用打开」仅在 Knote 桌面端（Tauri）可用。',
        0,
        'desktop_only',
      );
    }
    await invokeCore<void>('vault_open_external', { path });
  },

  async search(
    query: string,
    scope?: string | null,
    synonyms?: string[],
    mode: SearchMode = 'lexical',
  ): Promise<SearchHit[]> {
    const trimmed = query.trim();
    if (!trimmed) return [];
    if (isTauriRuntime()) {
      const res = await invokeCore<SearchResponse>('vault_search', {
        query: trimmed,
        scope: scope ?? null,
        synonyms: synonyms ?? null,
        mode,
      });
      return res.hits;
    }
    const params = new URLSearchParams({ q: trimmed, mode });
    if (scope && scope.trim()) params.set('scope', scope.trim());
    if (synonyms && synonyms.length > 0) params.set('synonyms', synonyms.join(','));
    const res = await httpRequest<SearchResponse>(`/api/v1/vault/search?${params.toString()}`);
    return res.hits;
  },

  async getRelatedNotes(path: string, limit = 6): Promise<RelatedNotesResponse> {
    if (isTauriRuntime()) {
      return invokeCore<RelatedNotesResponse>('memory_related_notes', { path, limit });
    }
    return httpRequest<RelatedNotesResponse>(
      `/api/v1/memory/related?path=${encodeURIComponent(path)}&limit=${limit}`,
    );
  },

  async getIndexStatus(): Promise<IndexStatus> {
    if (isTauriRuntime()) {
      return invokeCore<IndexStatus>('memory_index_status');
    }
    return httpRequest<IndexStatus>('/api/v1/memory/index-status');
  },

  async triggerReindex(force = false): Promise<ReindexResult> {
    if (isTauriRuntime()) {
      return invokeCore<ReindexResult>('memory_reindex', { force });
    }
    return httpRequest<ReindexResult>('/api/v1/memory/reindex', {
      method: 'POST',
      headers: { 'X-Knote-Caller': 'human' },
      body: JSON.stringify({ force }),
    });
  },

  async getLlmSettings(): Promise<LlmStatus> {
    if (isTauriRuntime()) {
      return invokeCore<LlmStatus>('settings_llm_get');
    }
    return httpRequest<LlmStatus>('/api/v1/settings/llm');
  },

  async updateLlmSettings(req: UpdateLlmSettingsReq): Promise<LlmStatus> {
    if (isTauriRuntime()) {
      return invokeCore<LlmStatus>('settings_llm_update', {
        activeProvider: req.active_provider ?? null,
        openaiBaseUrl: req.openai_base_url ?? null,
        openaiModel: req.openai_model ?? null,
        geminiBaseUrl: req.gemini_base_url ?? null,
        geminiModel: req.gemini_model ?? null,
        openaiApiKey: req.openai_api_key ?? null,
        geminiApiKey: req.gemini_api_key ?? null,
      });
    }
    return httpRequest<LlmStatus>('/api/v1/settings/llm', {
      method: 'PUT',
      headers: { 'X-Knote-Caller': 'human' },
      body: JSON.stringify(req),
    });
  },

  async updateMemsearchBinary(binaryPath: string | null): Promise<IndexStatus> {
    if (isTauriRuntime()) {
      return invokeCore<IndexStatus>('settings_memsearch_update', {
        binaryPath: binaryPath ?? null,
      });
    }
    return httpRequest<IndexStatus>('/api/v1/settings/memsearch', {
      method: 'PUT',
      headers: { 'X-Knote-Caller': 'human' },
      body: JSON.stringify({ binary_path: binaryPath || null }),
    });
  },

  async getVaultSettings(): Promise<VaultSettings> {
    if (isTauriRuntime()) {
      return invokeCore<VaultSettings>('settings_vault_get');
    }
    return httpRequest<VaultSettings>('/api/v1/settings/vault', {
      headers: { 'X-Knote-Caller': 'human' },
    });
  },

  async updateVaultSettings(settings: VaultSettings): Promise<VaultSettings> {
    if (isTauriRuntime()) {
      return invokeCore<VaultSettings>('settings_vault_update', { settings });
    }
    return httpRequest<VaultSettings>('/api/v1/settings/vault', {
      method: 'PUT',
      headers: { 'X-Knote-Caller': 'human' },
      body: JSON.stringify(settings),
    });
  },

  async getAppSettings(): Promise<AppConfig> {
    if (isTauriRuntime()) {
      return invokeCore<AppConfig>('settings_app_get');
    }
    return httpRequest<AppConfig>('/api/v1/settings/app', {
      headers: { 'X-Knote-Caller': 'human' },
    });
  },

  async updateAppSettings(uiPreferences: Record<string, unknown>): Promise<AppConfig> {
    if (isTauriRuntime()) {
      return invokeCore<AppConfig>('settings_app_update', { uiPreferences });
    }
    return httpRequest<AppConfig>('/api/v1/settings/app', {
      method: 'PUT',
      headers: { 'X-Knote-Caller': 'human' },
      body: JSON.stringify({ ui_preferences: uiPreferences }),
    });
  },

  async switchVault(vaultRoot: string): Promise<VaultSwitchResult> {
    if (isTauriRuntime()) {
      return invokeCore<VaultSwitchResult>('app_switch_vault', { vaultRoot });
    }
    return httpRequest<VaultSwitchResult>('/api/v1/app/switch-vault', {
      method: 'POST',
      headers: { 'X-Knote-Caller': 'human' },
      body: JSON.stringify({ vault_root: vaultRoot }),
    });
  },

  async pickVaultFolder(): Promise<string | null> {
    if (!isTauriRuntime()) {
      return null;
    }
    return invokeCore<string | null>('app_pick_vault_folder');
  },

  async getSleepState(): Promise<SleepState> {
    if (isTauriRuntime()) {
      return invokeCore<SleepState>('memory_sleep_get');
    }
    return httpRequest<SleepState>('/api/v1/memory/sleep');
  },

  async updateSleepConfig(req: UpdateSleepConfigReq): Promise<SleepState> {
    if (isTauriRuntime()) {
      return invokeCore<SleepState>('memory_sleep_update', { req });
    }
    return httpRequest<SleepState>('/api/v1/memory/sleep', {
      method: 'PUT',
      headers: { 'X-Knote-Caller': 'human' },
      body: JSON.stringify(req),
    });
  },

  async runSleepConsolidation(opts?: {
    scope?: string | null;
    dry_run?: boolean;
  }): Promise<SleepRunReport> {
    if (isTauriRuntime()) {
      return invokeCore<SleepRunReport>('memory_sleep_run', {
        scope: opts?.scope ?? null,
        dryRun: opts?.dry_run ?? false,
      });
    }
    return httpRequest<SleepRunReport>('/api/v1/memory/sleep/run', {
      method: 'POST',
      headers: { 'X-Knote-Caller': 'human' },
      body: JSON.stringify({
        scope: opts?.scope ?? null,
        dry_run: opts?.dry_run ?? false,
      }),
    });
  },

  async listAgentSessions(): Promise<AgentSessionSummary[]> {
    if (isTauriRuntime()) {
      return invokeCore<AgentSessionSummary[]>('agent_list_sessions');
    }
    const res = await httpRequest<{ sessions: AgentSessionSummary[] }>('/api/v1/agent/sessions');
    return res.sessions;
  },

  async getAgentSession(sessionId: string): Promise<AgentSession> {
    if (isTauriRuntime()) {
      return invokeCore<AgentSession>('agent_get_session', { sessionId });
    }
    return httpRequest<AgentSession>(
      `/api/v1/agent/sessions/${encodeURIComponent(sessionId)}`,
    );
  },

  async streamAgentChat(
    sessionId: string,
    prompt: string,
    explicitRefs: string[],
    onEvent: (event: AgentStreamEvent) => void,
    signal?: AbortSignal,
  ): Promise<void> {
    if (isTauriRuntime()) {
      let unlisten: (() => void) | null = null;
      let disposed = false;
      const onAbort = () => {
        disposed = true;
        unlisten?.();
        unlisten = null;
      };
      signal?.addEventListener('abort', onAbort, { once: true });
      try {
        unlisten = await listen<AgentStreamEvent>('knote-agent-event', (e) => {
          if (!disposed && !signal?.aborted && e.payload && e.payload.session_id === sessionId) {
            onEvent(e.payload);
          }
        });
        if (signal?.aborted) return;
        await invokeCore<{ final_text: string; proposals: AgentProposalBadge[] }>(
          'agent_chat_turn',
          {
            sessionId,
            prompt,
            explicitRefs,
          },
        );
      } finally {
        disposed = true;
        signal?.removeEventListener('abort', onAbort);
        unlisten?.();
      }
      return;
    }

    const cfg = resolveHttpConfig();
    if (!cfg) {
      throw new CoreApiError('未连接到 Knote Core', 0, 'disconnected');
    }
    const res = await fetch(`${cfg.apiUrl}/api/v1/agent/chat`, {
      method: 'POST',
      signal,
      headers: {
        Authorization: `Bearer ${cfg.token}`,
        'Content-Type': 'application/json',
        'X-Knote-Caller': 'agent',
      },
      body: JSON.stringify({
        session_id: sessionId,
        prompt,
        explicit_refs: explicitRefs,
      }),
    });
    if (!res.ok || !res.body) {
      let msg = `Agent 请求失败 (HTTP ${res.status})`;
      try {
        const j = (await res.json()) as Record<string, unknown>;
        if (typeof j.message === 'string') msg = j.message;
      } catch {
        // Ignore parse failure.
      }
      throw new CoreApiError(msg, res.status, 'agent_error');
    }

    const reader = res.body.getReader();
    const decoder = new TextDecoder();
    let buffer = '';
    const emitBlock = (block: string) => {
      const dataLines = block
        .split('\n')
        .filter((line) => line.startsWith('data:'))
        .map((line) => line.slice(5).trim());
      if (dataLines.length === 0) return;
      const raw = dataLines.join('\n');
      try {
        onEvent(JSON.parse(raw) as AgentStreamEvent);
      } catch {
        // Ignore malformed chunk.
      }
    };
    while (!signal?.aborted) {
      const { value, done } = await reader.read();
      if (signal?.aborted) break;
      if (done) {
        buffer += decoder.decode();
        if (buffer.trim().length > 0) {
          for (const block of buffer.split('\n\n')) {
            emitBlock(block);
          }
        }
        break;
      }
      buffer += decoder.decode(value, { stream: true });
      const blocks = buffer.split('\n\n');
      buffer = blocks.pop() ?? '';
      for (const block of blocks) {
        emitBlock(block);
      }
    }
  },

  async getLinks(path: string): Promise<LinkGraph> {
    if (isTauriRuntime()) {
      return invokeCore<LinkGraph>('vault_get_links', { path });
    }
    return httpRequest<LinkGraph>(`/api/v1/vault/links?path=${encodeURIComponent(path)}`);
  },

  async resolveLink(target: string, from?: string | null): Promise<string | null> {
    if (isTauriRuntime()) {
      return invokeCore<string | null>('vault_resolve_link', {
        target,
        from: from ?? null,
      });
    }
    const params = new URLSearchParams({ target });
    if (from) params.set('from', from);
    const res = await httpRequest<{ resolved_path: string | null }>(
      `/api/v1/vault/resolve?${params.toString()}`,
    );
    return res.resolved_path;
  },

  async saveAttachment(
    notePath: string,
    filename: string,
    bytes: Uint8Array,
  ): Promise<AttachmentResult> {
    const contentBase64 = uint8ToBase64(bytes);
    if (isTauriRuntime()) {
      return invokeCore<AttachmentResult>('vault_save_attachment', {
        notePath,
        filename,
        contentBase64,
      });
    }
    return httpRequest<AttachmentResult>('/api/v1/vault/attachment', {
      method: 'POST',
      body: JSON.stringify({
        note_path: notePath,
        filename,
        content_base64: contentBase64,
      }),
    });
  },

  async readAssetBytes(path: string): Promise<AssetBytesResult> {
    if (isTauriRuntime()) {
      const res = await invokeCore<{
        path: string;
        mime_type: string;
        content_base64: string;
      }>('vault_read_asset', { path });
      return {
        path: res.path,
        mimeType: res.mime_type,
        bytes: base64ToUint8(res.content_base64),
      };
    }

    const cfg = resolveHttpConfig();
    if (!cfg) {
      throw new CoreApiError('未连接到 Knote Core', 0, 'disconnected');
    }
    const res = await fetch(
      `${cfg.apiUrl}/api/v1/vault/asset?path=${encodeURIComponent(path)}`,
      { headers: { Authorization: `Bearer ${cfg.token}` } },
    );
    if (!res.ok) {
      let message = `资源读取失败 (HTTP ${res.status})`;
      let code = 'request_failed';
      try {
        const json = (await res.json()) as Record<string, unknown>;
        if (typeof json.message === 'string') message = json.message;
        if (typeof json.code === 'string') code = json.code;
      } catch {
        // Ignore JSON parse failure.
      }
      throw new CoreApiError(message, res.status, code);
    }
    const mimeType = res.headers.get('Content-Type') || 'application/octet-stream';
    const buf = await res.arrayBuffer();
    return { path, mimeType, bytes: new Uint8Array(buf) };
  },

  async getAssetBlobUrl(path: string): Promise<{ url: string; mimeType: string }> {
    const cached = assetBlobCache.get(path);
    if (cached) return cached;
    const asset = await this.readAssetBytes(path);
    const copy = new Uint8Array(asset.bytes.byteLength);
    copy.set(asset.bytes);
    const blob = new Blob([copy], { type: asset.mimeType });
    const url = URL.createObjectURL(blob);
    const entry = { url, mimeType: asset.mimeType };
    assetBlobCache.set(path, entry);
    return entry;
  },

  async listProposals(status?: ProposalStatus): Promise<ProposalListResult> {
    if (isTauriRuntime()) {
      return invokeCore<ProposalListResult>('proposal_list', { status: status ?? null });
    }
    const qs = status ? `?status=${encodeURIComponent(status)}` : '';
    return httpRequest<ProposalListResult>(`/api/v1/proposals${qs}`);
  },

  async createProposal(req: CreateProposalReq): Promise<Proposal> {
    if (isTauriRuntime()) {
      return invokeCore<Proposal>('proposal_create', { req });
    }
    return httpRequest<Proposal>('/api/v1/proposals', {
      method: 'POST',
      headers: { 'X-Knote-Caller': 'human' },
      body: JSON.stringify(req),
    });
  },

  async approveProposal(id: string): Promise<ApproveResult> {
    if (isTauriRuntime()) {
      return invokeCore<ApproveResult>('proposal_approve', { id });
    }
    return httpRequest<ApproveResult>(`/api/v1/proposals/${encodeURIComponent(id)}/approve`, {
      method: 'POST',
      headers: { 'X-Knote-Caller': 'human' },
      body: '{}',
    });
  },

  async rejectProposal(id: string, reason?: string): Promise<Proposal> {
    if (isTauriRuntime()) {
      return invokeCore<Proposal>('proposal_reject', { id, reason: reason ?? null });
    }
    return httpRequest<Proposal>(`/api/v1/proposals/${encodeURIComponent(id)}/reject`, {
      method: 'POST',
      headers: { 'X-Knote-Caller': 'human' },
      body: JSON.stringify({ reason: reason ?? null }),
    });
  },

  async listProjects(): Promise<ProjectManifest[]> {
    if (isTauriRuntime()) {
      return invokeCore<ProjectManifest[]>('project_list');
    }
    const res = await httpRequest<{ projects: ProjectManifest[] }>('/api/v1/projects');
    return res.projects;
  },

  async getProject(id: string): Promise<ProjectManifest> {
    if (isTauriRuntime()) {
      return invokeCore<ProjectManifest>('project_get', { id });
    }
    return httpRequest<ProjectManifest>(`/api/v1/projects/${encodeURIComponent(id)}`);
  },

  async upsertSpace(req: UpsertSpaceReq): Promise<ProjectManifest> {
    if (isTauriRuntime()) {
      return invokeCore<ProjectManifest>('space_upsert', { req });
    }
    return httpRequest<ProjectManifest>('/api/v1/spaces/upsert', {
      method: 'POST',
      headers: { 'X-Knote-Caller': 'human' },
      body: JSON.stringify(req),
    });
  },

  async removeSpace(spaceId: string): Promise<void> {
    if (isTauriRuntime()) {
      await invokeCore<void>('space_remove', { spaceId });
      return;
    }
    await httpRequest<{ ok: boolean }>('/api/v1/spaces/remove', {
      method: 'POST',
      headers: { 'X-Knote-Caller': 'human' },
      body: JSON.stringify({ space_id: spaceId }),
    });
  },

  async bindRepo(req: BindRepoReq): Promise<ProjectManifest> {
    if (isTauriRuntime()) {
      return invokeCore<ProjectManifest>('space_bind_repo', { req });
    }
    return httpRequest<ProjectManifest>('/api/v1/spaces/repos/bind', {
      method: 'POST',
      headers: { 'X-Knote-Caller': 'human' },
      body: JSON.stringify(req),
    });
  },

  async unbindRepo(spaceId: string, repoId: string): Promise<ProjectManifest> {
    if (isTauriRuntime()) {
      return invokeCore<ProjectManifest>('space_unbind_repo', { spaceId, repoId });
    }
    return httpRequest<ProjectManifest>('/api/v1/spaces/repos/unbind', {
      method: 'POST',
      headers: { 'X-Knote-Caller': 'human' },
      body: JSON.stringify({ space_id: spaceId, repo_id: repoId }),
    });
  },

  async setEmbeddedCodeDir(
    spaceId: string,
    relDir: string,
    enabled: boolean,
  ): Promise<ProjectManifest> {
    if (isTauriRuntime()) {
      return invokeCore<ProjectManifest>('space_set_embedded_code_dir', {
        spaceId,
        relDir,
        enabled,
      });
    }
    return httpRequest<ProjectManifest>('/api/v1/spaces/embedded-code-dir', {
      method: 'POST',
      headers: { 'X-Knote-Caller': 'human' },
      body: JSON.stringify({ space_id: spaceId, rel_dir: relDir, enabled }),
    });
  },

  async backfillSpaceSleep(spaceId: string, dryRun = false): Promise<SleepRunReport> {
    if (isTauriRuntime()) {
      return invokeCore<SleepRunReport>('space_backfill_sleep', {
        id: spaceId,
        dryRun,
      });
    }
    return httpRequest<SleepRunReport>(
      `/api/v1/spaces/${encodeURIComponent(spaceId)}/backfill-sleep`,
      {
        method: 'POST',
        headers: { 'X-Knote-Caller': 'human' },
        body: JSON.stringify({ dry_run: dryRun }),
      },
    );
  },

  async upsertProjectBinding(req: UpsertProjectBindingReq): Promise<ProjectManifest> {
    if (isTauriRuntime()) {
      return invokeCore<ProjectManifest>('project_upsert_binding', { req });
    }
    return httpRequest<ProjectManifest>(
      `/api/v1/projects/${encodeURIComponent(req.project_id)}/binding`,
      {
        method: 'PUT',
        headers: { 'X-Knote-Caller': 'human' },
        body: JSON.stringify({
          repo_path: req.repo_path,
          allow_source_egress: req.allow_source_egress,
          display_name: req.display_name ?? null,
          vault_dir: req.vault_dir ?? null,
          wiki_page: req.wiki_page === undefined ? null : req.wiki_page,
          base_sha256: req.base_sha256 ?? null,
        }),
      },
    );
  },

  async getProjectGitSummary(id: string, since?: string, repoId?: string): Promise<GitSummary> {
    if (isTauriRuntime()) {
      return invokeCore<GitSummary>('project_git_summary', {
        id,
        repoId: repoId ?? null,
        since: since ?? null,
      });
    }
    const params = new URLSearchParams();
    if (repoId) params.set('repo_id', repoId);
    if (since) params.set('since', since);
    const qs = params.toString() ? `?${params.toString()}` : '';
    return httpRequest<GitSummary>(
      `/api/v1/projects/${encodeURIComponent(id)}/git-summary${qs}`,
    );
  },

  async listRepoTree(id: string, dir?: string, repoId?: string): Promise<RepoTreeEntry[]> {
    if (isTauriRuntime()) {
      return invokeCore<RepoTreeEntry[]>('project_list_repo_tree', {
        id,
        repoId: repoId ?? null,
        dir: dir ?? null,
      });
    }
    const params = new URLSearchParams();
    if (repoId) params.set('repo_id', repoId);
    if (dir) params.set('dir', dir);
    const qs = params.toString() ? `?${params.toString()}` : '';
    const res = await httpRequest<{ entries: RepoTreeEntry[] }>(
      `/api/v1/projects/${encodeURIComponent(id)}/repo-tree${qs}`,
    );
    return res.entries;
  },

  async readRepoFile(id: string, path: string, repoId?: string): Promise<RepoFileContent> {
    if (isTauriRuntime()) {
      return invokeCore<RepoFileContent>('project_read_repo_file', {
        id,
        repoId: repoId ?? null,
        path,
      });
    }
    const params = new URLSearchParams({ path });
    if (repoId) params.set('repo_id', repoId);
    return httpRequest<RepoFileContent>(
      `/api/v1/projects/${encodeURIComponent(id)}/repo-file?${params.toString()}`,
    );
  },

  async pickRepoFolder(): Promise<string | null> {
    if (!isTauriRuntime()) {
      return null;
    }
    return invokeCore<string | null>('project_pick_repo_folder');
  },

  async listGlossary(projectId?: string): Promise<GlossaryListResult> {
    if (isTauriRuntime()) {
      return invokeCore<GlossaryListResult>('glossary_list', {
        projectId: projectId ?? null,
      });
    }
    const qs = projectId ? `?project_id=${encodeURIComponent(projectId)}` : '';
    return httpRequest<GlossaryListResult>(`/api/v1/glossary${qs}`);
  },

  async lookupGlossary(text: string): Promise<GlossaryEntry[]> {
    if (!text.trim()) return [];
    if (isTauriRuntime()) {
      return invokeCore<GlossaryEntry[]>('glossary_lookup', { text });
    }
    const res = await httpRequest<{ matches: GlossaryEntry[] }>(
      `/api/v1/glossary/lookup?text=${encodeURIComponent(text)}`,
    );
    return res.matches;
  },

  async getGitignoreStatus(): Promise<GitignoreStatus> {
    if (isTauriRuntime()) {
      return invokeCore<GitignoreStatus>('capture_gitignore_status');
    }
    return httpRequest<GitignoreStatus>('/api/v1/capture/gitignore');
  },

  async ensureAudioGitignore(confirm: boolean): Promise<GitignoreStatus> {
    if (isTauriRuntime()) {
      return invokeCore<GitignoreStatus>('capture_ensure_gitignore', { confirm });
    }
    return httpRequest<GitignoreStatus>('/api/v1/capture/gitignore', {
      method: 'POST',
      headers: { 'X-Knote-Caller': 'human' },
      body: JSON.stringify({ confirm }),
    });
  },

  async previewTranscript(req: ImportTranscriptReq): Promise<TranscriptPreview> {
    if (isTauriRuntime()) {
      return invokeCore<TranscriptPreview>('capture_preview_transcript', { req });
    }
    return httpRequest<TranscriptPreview>('/api/v1/capture/transcript/preview', {
      method: 'POST',
      body: JSON.stringify(req),
    });
  },

  async importTranscript(req: ImportTranscriptReq): Promise<ImportResult> {
    if (isTauriRuntime()) {
      return invokeCore<ImportResult>('capture_import_transcript', { req });
    }
    return httpRequest<ImportResult>('/api/v1/capture/transcript/import', {
      method: 'POST',
      headers: { 'X-Knote-Caller': 'human' },
      body: JSON.stringify(req),
    });
  },

  async getRecordingStatus(): Promise<RecordingStatus> {
    if (isTauriRuntime()) {
      return invokeCore<RecordingStatus>('capture_recording_status');
    }
    return httpRequest<RecordingStatus>('/api/v1/capture/recording/status');
  },

  async checkCapturePermissions(): Promise<PermissionStatus> {
    if (isTauriRuntime()) {
      return invokeCore<PermissionStatus>('capture_check_permissions');
    }
    return httpRequest<PermissionStatus>('/api/v1/capture/permissions');
  },

  async startRecording(projectId: string, mode: CaptureMode): Promise<RecordingSession> {
    if (isTauriRuntime()) {
      return invokeCore<RecordingSession>('capture_recording_start', {
        projectId,
        mode,
      });
    }
    return httpRequest<RecordingSession>('/api/v1/capture/recording/start', {
      method: 'POST',
      headers: { 'X-Knote-Caller': 'human' },
      body: JSON.stringify({ project_id: projectId, mode }),
    });
  },

  async stopRecording(sessionId: string, provider?: string | null): Promise<CaptureJob> {
    if (isTauriRuntime()) {
      return invokeCore<CaptureJob>('capture_recording_stop', {
        sessionId,
        provider: provider ?? null,
      });
    }
    return httpRequest<CaptureJob>('/api/v1/capture/recording/stop', {
      method: 'POST',
      headers: { 'X-Knote-Caller': 'human' },
      body: JSON.stringify({ session_id: sessionId, provider: provider ?? null }),
    });
  },

  async listCaptureJobs(): Promise<CaptureJob[]> {
    if (isTauriRuntime()) {
      return invokeCore<CaptureJob[]>('capture_list_jobs');
    }
    const res = await httpRequest<{ jobs: CaptureJob[] }>('/api/v1/capture/jobs');
    return res.jobs;
  },

  async retryCaptureJob(jobId: string, provider?: string | null): Promise<CaptureJob> {
    if (isTauriRuntime()) {
      return invokeCore<CaptureJob>('capture_retry_job', {
        jobId,
        provider: provider ?? null,
      });
    }
    return httpRequest<CaptureJob>(`/api/v1/capture/jobs/${encodeURIComponent(jobId)}/retry`, {
      method: 'POST',
      headers: { 'X-Knote-Caller': 'human' },
      body: JSON.stringify({ provider: provider ?? null }),
    });
  },

  async setAsrSecret(
    provider: string,
    apiKey: string,
    appId?: string,
    baseUrl?: string,
  ): Promise<void> {
    if (isTauriRuntime()) {
      await invokeCore<void>('capture_set_asr_secret', {
        provider,
        apiKey,
        appId: appId ?? null,
        baseUrl: baseUrl ?? null,
      });
      return;
    }
    await httpRequest<{ ok: boolean }>('/api/v1/capture/secrets', {
      method: 'POST',
      headers: { 'X-Knote-Caller': 'human' },
      body: JSON.stringify({
        provider,
        api_key: apiKey,
        app_id: appId ?? null,
        base_url: baseUrl ?? null,
      }),
    });
  },

  async openPrivacySettings(target: 'mic' | 'system_audio'): Promise<void> {
    if (!isTauriRuntime()) return;
    await invokeCore<void>('capture_open_privacy_settings', { target });
  },

  subscribeEvents(onEvent: (event: CoreEvent) => void): () => void {
    if (isTauriRuntime()) {
      let unlisten: (() => void) | null = null;
      let disposed = false;
      void listen<CoreEvent>('knote-core-event', (event) => {
        if (!disposed && event.payload) {
          onEvent(event.payload);
        }
      }).then((fn) => {
        if (disposed) {
          fn();
        } else {
          unlisten = fn;
        }
      });
      return () => {
        disposed = true;
        unlisten?.();
      };
    }
    const cfg = resolveHttpConfig();
    if (!cfg) {
      return () => {};
    }
    const wsBase = cfg.apiUrl.replace(/^http/i, 'ws');
    const url = `${wsBase}/api/v1/events?token=${encodeURIComponent(cfg.token)}`;
    const ws = new WebSocket(url);

    ws.onmessage = (msg) => {
      if (typeof msg.data !== 'string') return;
      try {
        const parsed = JSON.parse(msg.data) as CoreEvent;
        onEvent(parsed);
      } catch {
        // Ignore malformed event payloads.
      }
    };

    return () => {
      if (ws.readyState === WebSocket.OPEN || ws.readyState === WebSocket.CONNECTING) {
        ws.close();
      }
    };
  },
};
