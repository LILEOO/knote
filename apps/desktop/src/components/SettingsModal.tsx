import { useEffect, useMemo, useRef, useState } from 'react';
import {
  AlertTriangle,
  ArrowUpCircle,
  Check,
  Copy,
  Database,
  ExternalLink,
  FolderOpen,
  History,
  KeyRound,
  Lock,
  Moon,
  Palette,
  Plus,
  RefreshCw,
  Settings,
  Shield,
  Sparkles,
  StarOff,
  Terminal,
  X,
} from 'lucide-react';
import {
  coreClient,
  isTauriRuntime,
  type IndexStatus,
  type LlmProviderKind,
  type LlmStatus,
  type ProjectManifest,
  type RecentVaultEntry,
  type RecordingStatus,
  type SleepRunReport,
  type SleepState,
  type TreeEntry,
  type VaultSettings,
} from '../lib/coreClient';
import type { EditorPreferences, ThemePreference } from '../lib/preferences';
import {
  formatBytes,
  KNOTE_RELEASES_URL,
  type UpdateDownloadProgress,
  type UpdateMetadata,
  type UpdaterState,
} from '../lib/updater';

type SettingsSection =
  | 'general'
  | 'appearance'
  | 'security'
  | 'sleep'
  | 'llm'
  | 'asr'
  | 'index'
  | 'mcp';

interface SettingsModalProps {
  open: boolean;
  sectionRequest?: { section: SettingsSection; seq: number } | null;
  appVersion: string;
  vaultName: string;
  vaultRoot: string;
  vaultId: string;
  recentVaults: RecentVaultEntry[];
  entries: TreeEntry[];
  projects: ProjectManifest[];
  vaultSettings: VaultSettings;
  prefs: EditorPreferences;
  recordingStatus: RecordingStatus | null;
  updaterState: UpdaterState;
  pendingUpdate: UpdateMetadata | null;
  updateProgress: UpdateDownloadProgress | null;
  updateError: string | null;
  onCheckForUpdate: () => void;
  onInstallUpdate: () => void;
  onClose: () => void;
  onUpdatePrefs: (patch: Partial<EditorPreferences>) => void;
  onUpdateVaultSettings: (next: VaultSettings) => Promise<VaultSettings>;
  onSwitchVault: (vaultRoot: string) => Promise<void>;
  onPickOtherVault: () => Promise<void>;
  onRefreshProjects: () => Promise<void>;
  onRefreshCaptureState: () => Promise<void>;
  onSleepRan: () => void;
}

const BUILTIN_PROTECTED = ['notes/', 'private/'];
const BUILTIN_HARD_DENY = ['秘钥存储/', '.git/', '.vault-meta/', '.obsidian/'];

const KEYBOARD_SHORTCUTS: Array<{ keys: string; desc: string }> = [
  { keys: '⌘ N', desc: '在当前目录新建笔记' },
  { keys: '⌘ ⇧ N', desc: '在当前目录新建文件夹' },
  { keys: '⌘ W', desc: '关闭当前标签页' },
  { keys: '⌘ S', desc: '立即手动保存（本地代码仓必填）' },
  { keys: '⌘ F / ⌥ ⌘ F', desc: '文内查找 / 查找与替换' },
  { keys: '⌘ K / ⌘ P', desc: '快速搜索与命令跳转' },
  { keys: '⌘ B', desc: '折叠或展开左侧文件树' },
  { keys: '⌘ \\', desc: '折叠或展开右侧关联 / Agent 栏' },
  { keys: '⌘ ,', desc: '打开设置中心' },
];

const MCP_CONFIG_SNIPPET = JSON.stringify(
  {
    mcpServers: {
      knote: {
        command: 'knote',
        args: ['mcp', '--stdio'],
      },
    },
  },
  null,
  2,
);

function formatTime(ms?: number | null): string {
  if (!ms) return '尚未执行';
  return new Date(ms).toLocaleString('zh-CN', {
    month: '2-digit',
    day: '2-digit',
    hour: '2-digit',
    minute: '2-digit',
  });
}

function collectDirs(entries: TreeEntry[], out: string[] = []): string[] {
  for (const e of entries) {
    if (e.kind !== 'dir' || e.name === '.agent-kb') continue;
    out.push(e.path);
    if (e.children) collectDirs(e.children, out);
  }
  return out;
}

export function SettingsModal({
  open,
  sectionRequest = null,
  appVersion,
  vaultName,
  vaultRoot,
  vaultId,
  recentVaults,
  entries,
  projects,
  vaultSettings,
  prefs,
  recordingStatus,
  updaterState,
  pendingUpdate,
  updateProgress,
  updateError,
  onCheckForUpdate,
  onInstallUpdate,
  onClose,
  onUpdatePrefs,
  onUpdateVaultSettings,
  onSwitchVault,
  onPickOtherVault,
  onRefreshProjects,
  onRefreshCaptureState,
  onSleepRan,
}: SettingsModalProps) {
  const [section, setSection] = useState<SettingsSection>('general');

  useEffect(() => {
    if (sectionRequest) {
      setSection(sectionRequest.section);
    }
  }, [sectionRequest]);

  // General & Vault state
  const [targetVaultPath, setTargetVaultPath] = useState('');
  const [switchingVault, setSwitchingVault] = useState(false);
  const [attachmentsInput, setAttachmentsInput] = useState(vaultSettings.attachments_dir);
  const [inboxInput, setInboxInput] = useState(vaultSettings.inbox_dir ?? '');
  const [generalMsg, setGeneralMsg] = useState<string | null>(null);
  const [generalErr, setGeneralErr] = useState<string | null>(null);
  const [savingGeneral, setSavingGeneral] = useState(false);

  // Security & Protected paths state
  const [newProtectedPath, setNewProtectedPath] = useState('');
  const [newDenyPath, setNewDenyPath] = useState('');
  const [savingSecurity, setSavingSecurity] = useState(false);
  const [securityMsg, setSecurityMsg] = useState<string | null>(null);
  const [securityErr, setSecurityErr] = useState<string | null>(null);

  // Spaces management state
  const [relocatingSpaceId, setRelocatingSpaceId] = useState<string | null>(null);
  const [relocateTargetDir, setRelocateTargetDir] = useState('');
  const [spaceActionBusyId, setSpaceActionBusyId] = useState<string | null>(null);

  // LLM state
  const [llmStatus, setLlmStatus] = useState<LlmStatus | null>(null);
  const [providerKind, setProviderKind] = useState<LlmProviderKind>('open_ai_compatible');
  const [openaiBaseUrl, setOpenaiBaseUrl] = useState('https://api.openai.com/v1');
  const [openaiModel, setOpenaiModel] = useState('gpt-4o-mini');
  const [openaiApiKey, setOpenaiApiKey] = useState('');
  const [geminiModel, setGeminiModel] = useState('gemini-2.5-flash');
  const [geminiApiKey, setGeminiApiKey] = useState('');
  const [savingLlm, setSavingLlm] = useState(false);
  const [llmMsg, setLlmMsg] = useState<string | null>(null);
  const [llmErr, setLlmErr] = useState<string | null>(null);

  // ASR state
  const [asrProvider, setAsrProvider] = useState('gemini');
  const [asrApiKey, setAsrApiKey] = useState('');
  const [asrAppId, setAsrAppId] = useState('');
  const [asrBaseUrl, setAsrBaseUrl] = useState('');
  const [savingAsr, setSavingAsr] = useState(false);
  const [asrMsg, setAsrMsg] = useState<string | null>(null);
  const [asrErr, setAsrErr] = useState<string | null>(null);

  // Sleep state
  const [sleepState, setSleepState] = useState<SleepState | null>(null);
  const [sleepHour, setSleepHour] = useState(3);
  const [sleepMinute, setSleepMinute] = useState(0);
  const [sleepCooldown, setSleepCooldown] = useState(30);
  const [savingSleep, setSavingSleep] = useState(false);
  const [runningSleep, setRunningSleep] = useState(false);
  const [sleepReport, setSleepReport] = useState<SleepRunReport | null>(null);
  const [sleepErr, setSleepErr] = useState<string | null>(null);
  const [sleepMsg, setSleepMsg] = useState<string | null>(null);

  // Index / memsearch state
  const [indexStatus, setIndexStatus] = useState<IndexStatus | null>(null);
  const [memsearchPath, setMemsearchPath] = useState('');
  const [savingIndex, setSavingIndex] = useState(false);
  const [reindexing, setReindexing] = useState(false);
  const [indexMsg, setIndexMsg] = useState<string | null>(null);

  // MCP copy state
  const [copiedMcp, setCopiedMcp] = useState(false);

  const recordingActive = (recordingStatus?.state ?? 'idle') !== 'idle';
  const allDirs = useMemo(() => collectDirs(entries), [entries]);
  const prevOpenRef = useRef(false);
  const prevVaultIdRef = useRef(vaultId);
  const switchedFromModalRef = useRef(false);

  useEffect(() => {
    setAttachmentsInput(vaultSettings.attachments_dir);
    setInboxInput(vaultSettings.inbox_dir ?? '');
  }, [vaultSettings]);

  useEffect(() => {
    if (!open) {
      prevOpenRef.current = false;
      switchedFromModalRef.current = false;
      return;
    }

    const justOpened = !prevOpenRef.current;
    const vaultChanged = prevVaultIdRef.current !== vaultId;
    prevOpenRef.current = true;
    prevVaultIdRef.current = vaultId;

    if (!justOpened && !vaultChanged) return;

    let cancelled = false;

    if (justOpened) {
      setGeneralMsg(null);
      setGeneralErr(null);
      setLlmMsg(null);
      setLlmErr(null);
      setAsrMsg(null);
      setAsrErr(null);
      setCopiedMcp(false);

      void coreClient
        .getLlmSettings()
        .then((st) => {
          if (cancelled) return;
          setLlmStatus(st);
          setProviderKind(st.active_provider);
          setOpenaiBaseUrl(st.openai_base_url);
          setOpenaiModel(st.openai_model);
          setGeminiModel(st.gemini_model);
        })
        .catch(() => {});
    } else if (vaultChanged) {
      setGeneralErr(null);
      if (!switchedFromModalRef.current) {
        setGeneralMsg(null);
      }
      switchedFromModalRef.current = false;
    }

    // Reset per-vault transient UI state both on open and on live Vault switch while open.
    setSecurityMsg(null);
    setSecurityErr(null);
    setNewProtectedPath('');
    setNewDenyPath('');
    setSleepState(null);
    setSleepReport(null);
    setSleepErr(null);
    setSleepMsg(null);
    setIndexStatus(null);
    setIndexMsg(null);
    setMemsearchPath('');
    setRelocatingSpaceId(null);
    setRelocateTargetDir('');
    setSpaceActionBusyId(null);

    void coreClient
      .getSleepState()
      .then((st) => {
        if (cancelled) return;
        setSleepState(st);
        setSleepHour(st.schedule_hour);
        setSleepMinute(st.schedule_minute);
        setSleepCooldown(st.cooldown_minutes);
      })
      .catch(() => {});

    void coreClient
      .getIndexStatus()
      .then((st) => {
        if (cancelled) return;
        setIndexStatus(st);
        setMemsearchPath(st.binary_path ?? '');
      })
      .catch(() => {});

    void onRefreshProjects();
    void onRefreshCaptureState();

    return () => {
      cancelled = true;
    };
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [open, vaultId]);

  useEffect(() => {
    if (!open) return;
    const onKeyDown = (e: KeyboardEvent) => {
      if (e.key === 'Escape') {
        e.preventDefault();
        e.stopPropagation();
        onClose();
      }
    };
    window.addEventListener('keydown', onKeyDown, true);
    return () => window.removeEventListener('keydown', onKeyDown, true);
  }, [open, onClose]);

  const handleSaveGeneral = async (patch?: Partial<VaultSettings>) => {
    setSavingGeneral(true);
    setGeneralMsg(null);
    setGeneralErr(null);
    try {
      const next: VaultSettings = {
        ...vaultSettings,
        attachments_dir: (patch?.attachments_dir ?? attachmentsInput).trim() || 'Attachments',
        inbox_dir:
          patch && 'inbox_dir' in patch
            ? patch.inbox_dir ?? null
            : inboxInput.trim() || null,
        show_dotfiles:
          patch && 'show_dotfiles' in patch
            ? Boolean(patch.show_dotfiles)
            : vaultSettings.show_dotfiles,
      };
      await onUpdateVaultSettings(next);
      setGeneralMsg('已保存并实时应用至当前 Vault');
    } catch (err) {
      setGeneralErr(err instanceof Error ? err.message : '保存常规设置失败');
    } finally {
      setSavingGeneral(false);
    }
  };

  const handleSwitchVaultSubmit = async (pathToOpen: string) => {
    const trimmed = pathToOpen.trim();
    if (!trimmed) {
      setGeneralErr('请输入有效的 Vault 目录路径');
      return;
    }
    setSwitchingVault(true);
    setGeneralErr(null);
    setGeneralMsg(null);
    switchedFromModalRef.current = true;
    try {
      await onSwitchVault(trimmed);
      setTargetVaultPath('');
      setGeneralMsg('已安全切换至新 Vault');
    } catch (err) {
      switchedFromModalRef.current = false;
      setGeneralErr(err instanceof Error ? err.message : '切换 Vault 失败');
    } finally {
      setSwitchingVault(false);
    }
  };

  const handleAddSecurityPath = async (kind: 'protected' | 'deny') => {
    const raw = (kind === 'protected' ? newProtectedPath : newDenyPath).trim();
    if (!raw) return;
    setSavingSecurity(true);
    setSecurityMsg(null);
    setSecurityErr(null);
    try {
      const next: VaultSettings =
        kind === 'protected'
          ? {
              ...vaultSettings,
              protected_paths: Array.from(new Set([...vaultSettings.protected_paths, raw])),
            }
          : {
              ...vaultSettings,
              extra_deny_paths: Array.from(new Set([...vaultSettings.extra_deny_paths, raw])),
            };
      await onUpdateVaultSettings(next);
      if (kind === 'protected') setNewProtectedPath('');
      else setNewDenyPath('');
      setSecurityMsg('已写入 settings.yaml 并热刷新 PathGuard（无需重启）');
    } catch (err) {
      setSecurityErr(err instanceof Error ? err.message : '更新保护规则失败');
    } finally {
      setSavingSecurity(false);
    }
  };

  const handleRemoveSecurityPath = async (kind: 'protected' | 'deny', target: string) => {
    setSavingSecurity(true);
    setSecurityMsg(null);
    setSecurityErr(null);
    try {
      const next: VaultSettings =
        kind === 'protected'
          ? {
              ...vaultSettings,
              protected_paths: vaultSettings.protected_paths.filter((p) => p !== target),
            }
          : {
              ...vaultSettings,
              extra_deny_paths: vaultSettings.extra_deny_paths.filter((p) => p !== target),
            };
      await onUpdateVaultSettings(next);
      setSecurityMsg('已移除并热刷新 PathGuard');
    } catch (err) {
      setSecurityErr(err instanceof Error ? err.message : '移除规则失败');
    } finally {
      setSavingSecurity(false);
    }
  };

  const handleToggleSpaceSleep = async (space: ProjectManifest) => {
    setSpaceActionBusyId(space.id);
    setSleepErr(null);
    setSleepMsg(null);
    try {
      await coreClient.upsertSpace({
        space_id: space.id,
        vault_dir: space.vault_dir,
        display_name: space.display_name,
        sleep_enabled: !space.sleep_enabled,
        wiki_page: space.wiki_page ?? null,
      });
      await onRefreshProjects();
      setSleepMsg(
        `已${!space.sleep_enabled ? '启用' : '暂停'}「${space.display_name}」睡眠沉淀`,
      );
    } catch (err) {
      setSleepErr(err instanceof Error ? err.message : '更新空间睡眠开关失败');
    } finally {
      setSpaceActionBusyId(null);
    }
  };

  const handleBackfillSpace = async (space: ProjectManifest) => {
    setSpaceActionBusyId(space.id);
    setSleepErr(null);
    setSleepMsg(null);
    try {
      const report = await coreClient.backfillSpaceSleep(space.id, false);
      setSleepReport(report);
      setSleepState(report.state);
      if (report.created_proposals.length > 0) {
        onSleepRan();
      }
      setSleepMsg(`已回扫「${space.display_name}」（${report.scanned_files.length} 篇）`);
    } catch (err) {
      setSleepErr(err instanceof Error ? err.message : '回扫空间失败');
    } finally {
      setSpaceActionBusyId(null);
    }
  };

  const handleRelocateSpace = async (space: ProjectManifest) => {
    const nextDir = relocateTargetDir.trim().replace(/^\/+|\/+$/g, '');
    if (!nextDir) {
      setSleepErr('请输入或选择新的 Vault 目录');
      return;
    }
    setSpaceActionBusyId(space.id);
    setSleepErr(null);
    setSleepMsg(null);
    try {
      await coreClient.upsertSpace({
        space_id: space.id,
        vault_dir: nextDir,
        display_name: space.display_name,
        sleep_enabled: space.sleep_enabled,
        wiki_page: space.wiki_page ?? null,
      });
      setRelocatingSpaceId(null);
      setRelocateTargetDir('');
      await onRefreshProjects();
      setSleepMsg(`已将「${space.display_name}」重新定位至 ${nextDir}`);
    } catch (err) {
      setSleepErr(err instanceof Error ? err.message : '重新定位失败');
    } finally {
      setSpaceActionBusyId(null);
    }
  };

  const handleRemoveSpace = async (space: ProjectManifest) => {
    setSpaceActionBusyId(space.id);
    setSleepErr(null);
    setSleepMsg(null);
    try {
      await coreClient.removeSpace(space.id);
      await onRefreshProjects();
      setSleepMsg(`已取消「${space.display_name}」的特殊文件夹标记`);
    } catch (err) {
      setSleepErr(err instanceof Error ? err.message : '取消特殊标记失败');
    } finally {
      setSpaceActionBusyId(null);
    }
  };

  const handleSaveLlm = async () => {
    setSavingLlm(true);
    setLlmMsg(null);
    setLlmErr(null);
    try {
      const updated = await coreClient.updateLlmSettings({
        active_provider: providerKind,
        openai_base_url: openaiBaseUrl.trim(),
        openai_model: openaiModel.trim(),
        gemini_model: geminiModel.trim(),
        openai_api_key: openaiApiKey.trim() || undefined,
        gemini_api_key: geminiApiKey.trim() || undefined,
      });
      setLlmStatus(updated);
      setOpenaiApiKey('');
      setGeminiApiKey('');
      setLlmMsg('已保存 LLM 配置（API Key 仅存宿主 Keychain）');
    } catch (err) {
      setLlmErr(err instanceof Error ? err.message : '保存 LLM 配置失败');
    } finally {
      setSavingLlm(false);
    }
  };

  const handleSaveAsr = async () => {
    if (!asrApiKey.trim()) {
      setAsrErr('请填写 ASR API Key');
      return;
    }
    setSavingAsr(true);
    setAsrMsg(null);
    setAsrErr(null);
    try {
      await coreClient.setAsrSecret(
        asrProvider,
        asrApiKey.trim(),
        asrAppId.trim() || undefined,
        asrProvider === 'openai_whisper' ? asrBaseUrl.trim() || undefined : undefined,
      );
      setAsrApiKey('');
      setAsrAppId('');
      setAsrBaseUrl('');
      setAsrMsg('ASR API Key 已安全保存至宿主 Keychain');
      await onRefreshCaptureState();
    } catch (err) {
      setAsrErr(err instanceof Error ? err.message : '保存 ASR API Key 失败');
    } finally {
      setSavingAsr(false);
    }
  };

  const handleSaveSleepConfig = async (nextEnabled?: boolean) => {
    setSavingSleep(true);
    setSleepErr(null);
    try {
      const updated = await coreClient.updateSleepConfig({
        enabled: nextEnabled ?? sleepState?.enabled ?? false,
        schedule_hour: Math.max(0, Math.min(23, Number(sleepHour) || 0)),
        schedule_minute: Math.max(0, Math.min(59, Number(sleepMinute) || 0)),
        cooldown_minutes: Math.max(1, Math.min(1440, Number(sleepCooldown) || 30)),
      });
      setSleepState(updated);
    } catch (err) {
      setSleepErr(err instanceof Error ? err.message : '更新睡眠巩固设置失败');
    } finally {
      setSavingSleep(false);
    }
  };

  const handleRunSleep = async (dryRun: boolean) => {
    setRunningSleep(true);
    setSleepErr(null);
    setSleepReport(null);
    try {
      const report = await coreClient.runSleepConsolidation({ dry_run: dryRun });
      setSleepReport(report);
      setSleepState(report.state);
      if (!dryRun && report.created_proposals.length > 0) {
        onSleepRan();
      }
    } catch (err) {
      setSleepErr(err instanceof Error ? err.message : '睡眠巩固运行失败');
    } finally {
      setRunningSleep(false);
    }
  };

  const handleSaveMemsearch = async () => {
    setSavingIndex(true);
    setIndexMsg(null);
    try {
      const st = await coreClient.updateMemsearchBinary(memsearchPath.trim() || null);
      setIndexStatus(st);
      setIndexMsg(st.message);
    } catch (err) {
      setIndexMsg(err instanceof Error ? err.message : '保存 memsearch 路径失败');
    } finally {
      setSavingIndex(false);
    }
  };

  const handleReindex = async () => {
    setReindexing(true);
    setIndexMsg(null);
    try {
      const res = await coreClient.triggerReindex(true);
      setIndexMsg(res.message);
      const st = await coreClient.getIndexStatus();
      setIndexStatus(st);
    } catch (err) {
      setIndexMsg(err instanceof Error ? err.message : '重建索引失败');
    } finally {
      setReindexing(false);
    }
  };

  const handleCopyMcp = async () => {
    try {
      await navigator.clipboard.writeText(MCP_CONFIG_SNIPPET);
      setCopiedMcp(true);
      window.setTimeout(() => setCopiedMcp(false), 1800);
    } catch {
      setCopiedMcp(false);
    }
  };

  const navGroups: Array<{
    label: string;
    items: Array<{ id: SettingsSection; label: string; icon: typeof Settings }>;
  }> = [
    {
      label: '工作台',
      items: [
        { id: 'general', label: '常规与库', icon: FolderOpen },
        { id: 'appearance', label: '外观与编辑器', icon: Palette },
        { id: 'security', label: '文件与安全保护', icon: Shield },
        { id: 'sleep', label: '沉淀空间与睡眠', icon: Moon },
      ],
    },
    {
      label: 'AI 与集成',
      items: [
        { id: 'llm', label: 'LLM 模型', icon: Sparkles },
        { id: 'asr', label: 'ASR 语音', icon: KeyRound },
        { id: 'index', label: '索引外挂', icon: Database },
        { id: 'mcp', label: 'MCP 与快捷键', icon: Terminal },
      ],
    },
  ];

  return (
    <div
      className="knote-settings-overlay"
      data-open={open ? 'true' : 'false'}
      aria-hidden={!open}
      inert={open ? undefined : true}
    >
      <div className="knote-settings-backdrop" onClick={onClose} />
      <section
        className="knote-settings-card is-wide"
        data-testid="settings-modal"
        role="dialog"
        aria-modal="true"
        aria-label="Knote 设置中心"
      >
        <header className="knote-modal-header">
          <div style={{ display: 'flex', alignItems: 'center', gap: 8, minWidth: 0 }}>
            <Settings size={17} strokeWidth={1.9} style={{ color: 'var(--accent)', flexShrink: 0 }} />
            <h2 className="knote-modal-title">设置</h2>
            <span className="knote-pill" style={{ maxWidth: 220 }}>
              <span className="knote-ellipsis">{vaultName}</span>
            </span>
          </div>
          <button
            type="button"
            className="knote-btn knote-btn-icon"
            data-testid="settings-close-btn"
            aria-label="关闭设置"
            onClick={onClose}
          >
            <X size={15} />
          </button>
        </header>

        <div className="knote-settings-layout">
          <nav className="knote-settings-nav" aria-label="设置分组">
            {navGroups.map((group) => (
              <div key={group.label} className="knote-settings-nav-group">
                <div className="knote-settings-nav-label">{group.label}</div>
                {group.items.map((item) => {
                  const Icon = item.icon;
                  return (
                    <button
                      key={item.id}
                      type="button"
                      className="knote-settings-nav-item"
                      data-active={section === item.id}
                      data-testid={`settings-nav-${item.id}`}
                      onClick={() => setSection(item.id)}
                    >
                      <Icon size={14} strokeWidth={1.85} style={{ flexShrink: 0 }} />
                      <span className="knote-ellipsis">{item.label}</span>
                    </button>
                  );
                })}
              </div>
            ))}
          </nav>

          <div className="knote-settings-content">
            <datalist id="knote-vault-dirs-list">
              {allDirs.map((dir) => (
                <option key={dir} value={dir} />
              ))}
            </datalist>

            {section === 'general' && (
              <div className="knote-settings-section" data-testid="settings-section-general">
                <div className="knote-settings-group">
                  <div style={{ display: 'flex', alignItems: 'center', justifyContent: 'space-between', gap: 10 }}>
                    <div style={{ minWidth: 0 }}>
                      <div className="knote-switch-title">当前 Vault：{vaultName}</div>
                      <div
                        className="knote-settings-desc"
                        style={{ fontFamily: 'var(--font-mono)', fontSize: 11.5, overflowWrap: 'anywhere' }}
                      >
                        {vaultRoot || '—'}
                      </div>
                      {vaultId && (
                        <div style={{ fontSize: 11, color: 'var(--text-tertiary)', marginTop: 2 }}>
                          隔离运行时目录：<code>vaults/{vaultId}/</code>
                        </div>
                      )}
                    </div>
                    {isTauriRuntime() && (
                      <button
                        type="button"
                        className="knote-btn knote-btn-surface"
                        data-testid="settings-vault-pick-btn"
                        disabled={recordingActive || switchingVault}
                        onClick={() => void onPickOtherVault()}
                      >
                        <FolderOpen size={13} />
                        <span>选择其他 Vault…</span>
                      </button>
                    )}
                  </div>

                  <div style={{ display: 'flex', gap: 8, alignItems: 'center' }}>
                    <input
                      type="text"
                      className="knote-input"
                      data-testid="settings-vault-path-input"
                      style={{ flex: 1, fontFamily: 'var(--font-mono)', fontSize: 12 }}
                      placeholder="输入其他 Vault 文件夹绝对路径以切换…"
                      value={targetVaultPath}
                      disabled={recordingActive || switchingVault}
                      onChange={(e) => setTargetVaultPath(e.target.value)}
                      onKeyDown={(e) => {
                        if (e.key === 'Enter' && targetVaultPath.trim()) {
                          e.preventDefault();
                          void handleSwitchVaultSubmit(targetVaultPath);
                        }
                      }}
                    />
                    <button
                      type="button"
                      className="knote-btn knote-btn-primary"
                      data-testid="settings-vault-switch-btn"
                      disabled={recordingActive || switchingVault || !targetVaultPath.trim()}
                      onClick={() => void handleSwitchVaultSubmit(targetVaultPath)}
                    >
                      {switchingVault ? '切换中…' : '切换 Vault'}
                    </button>
                  </div>

                  {recordingActive && (
                    <div className="knote-form-feedback is-err">
                      当前正在录音，请停止录音后再切换 Vault。
                    </div>
                  )}

                  {recentVaults.length > 0 && (
                    <div className="knote-settings-recent-list">
                      <span className="knote-field-label">最近打开</span>
                      {recentVaults.map((rv) => {
                        const isCurrent = Boolean(
                          (vaultId && rv.vault_id === vaultId) ||
                            (vaultRoot && rv.path === vaultRoot),
                        );
                        return (
                          <button
                            key={rv.vault_id || rv.path}
                            type="button"
                            className="knote-settings-recent-row"
                            data-active={isCurrent}
                            disabled={recordingActive || switchingVault || isCurrent}
                            onClick={() => void handleSwitchVaultSubmit(rv.path)}
                          >
                            <div style={{ minWidth: 0, textAlign: 'left' }}>
                              <div style={{ fontSize: 12.5, fontWeight: isCurrent ? 600 : 500 }}>
                                {rv.name}
                              </div>
                              <div
                                className="knote-ellipsis"
                                style={{ fontSize: 11, color: 'var(--text-tertiary)', fontFamily: 'var(--font-mono)' }}
                              >
                                {rv.path}
                              </div>
                            </div>
                            <span className={`knote-mini-badge${isCurrent ? ' is-ok' : ''}`}>
                              {isCurrent ? '当前' : '切换'}
                            </span>
                          </button>
                        );
                      })}
                    </div>
                  )}
                </div>

                <div className="knote-settings-group">
                  <label className="knote-field">
                    <span className="knote-field-label">默认附件目录（相对 Vault）</span>
                    <input
                      type="text"
                      className="knote-input"
                      data-testid="settings-attachments-input"
                      list="knote-vault-dirs-list"
                      value={attachmentsInput}
                      onChange={(e) => setAttachmentsInput(e.target.value)}
                      placeholder="Attachments"
                    />
                  </label>
                  <label className="knote-field">
                    <span className="knote-field-label">收件箱目录（可选，用于录音兜底与睡眠轻量归类）</span>
                    <select
                      className="knote-input"
                      data-testid="settings-inbox-select"
                      value={inboxInput}
                      onChange={(e) => setInboxInput(e.target.value)}
                    >
                      <option value="">不启用收件箱</option>
                      {inboxInput && !allDirs.includes(inboxInput) && (
                        <option value={inboxInput}>{inboxInput}（当前配置）</option>
                      )}
                      {allDirs.map((d) => (
                        <option key={d} value={d}>
                          {d}
                        </option>
                      ))}
                    </select>
                  </label>
                  <div className="knote-switch-card is-compact">
                    <div style={{ minWidth: 0 }}>
                      <div className="knote-switch-title">显示隐藏点文件（如 .omx、.vscode）</div>
                      <div className="knote-switch-desc">
                        仅影响左侧文件树可见性，检索索引与睡眠巩固始终排除点文件。
                      </div>
                    </div>
                    <button
                      type="button"
                      role="switch"
                      aria-checked={vaultSettings.show_dotfiles}
                      data-testid="settings-show-dotfiles-toggle"
                      disabled={savingGeneral}
                      className={`knote-ios-switch${vaultSettings.show_dotfiles ? ' is-on' : ''}`}
                      onClick={() =>
                        void handleSaveGeneral({ show_dotfiles: !vaultSettings.show_dotfiles })
                      }
                    >
                      <span className="knote-ios-switch-thumb" />
                    </button>
                  </div>
                  <div style={{ display: 'flex', alignItems: 'center', gap: 10 }}>
                    <button
                      type="button"
                      className="knote-btn knote-btn-primary"
                      data-testid="settings-save-general-btn"
                      disabled={savingGeneral}
                      onClick={() => void handleSaveGeneral()}
                    >
                      {savingGeneral ? '保存中…' : '保存常规设置'}
                    </button>
                  </div>
                </div>

                {generalMsg && <div className="knote-form-feedback is-ok">{generalMsg}</div>}
                {generalErr && <div className="knote-form-feedback is-err">{generalErr}</div>}

                <div className="knote-settings-group" data-testid="settings-updater-card">
                  <div
                    style={{
                      display: 'flex',
                      alignItems: 'center',
                      justifyContent: 'space-between',
                      gap: 10,
                    }}
                  >
                    <div style={{ minWidth: 0 }}>
                      <div className="knote-switch-title" style={{ display: 'flex', alignItems: 'center', gap: 6 }}>
                        <ArrowUpCircle size={14} strokeWidth={2} style={{ color: 'var(--accent)', flexShrink: 0 }} />
                        <span>软件更新</span>
                        <span className="knote-mini-badge" data-testid="settings-app-version">
                          v{appVersion}
                        </span>
                      </div>
                      <div className="knote-settings-desc">
                        从 GitHub Releases 自动检查并验签安装最新版本（不会在写作或录音时强行重启）。
                      </div>
                    </div>
                    <button
                      type="button"
                      className="knote-btn knote-btn-surface"
                      data-testid="settings-check-update-btn"
                      disabled={
                        updaterState === 'checking' ||
                        updaterState === 'downloading' ||
                        updaterState === 'installing'
                      }
                      onClick={onCheckForUpdate}
                    >
                      <RefreshCw
                        size={13}
                        className={updaterState === 'checking' ? 'knote-spin' : undefined}
                      />
                      <span>{updaterState === 'checking' ? '检查中…' : '检查更新'}</span>
                    </button>
                  </div>

                  <div className="knote-switch-card is-compact">
                    <div style={{ minWidth: 0 }}>
                      <div className="knote-switch-title">启动时自动检查更新</div>
                      <div className="knote-switch-desc">
                        发现新版本时在顶部显示轻量提示条，由你决定何时下载并重启。
                      </div>
                    </div>
                    <button
                      type="button"
                      role="switch"
                      aria-checked={prefs.autoCheckUpdates}
                      data-testid="settings-auto-update-toggle"
                      className={`knote-ios-switch${prefs.autoCheckUpdates ? ' is-on' : ''}`}
                      onClick={() =>
                        onUpdatePrefs({ autoCheckUpdates: !prefs.autoCheckUpdates })
                      }
                    >
                      <span className="knote-ios-switch-thumb" />
                    </button>
                  </div>

                  {updaterState === 'up_to_date' && (
                    <div className="knote-form-feedback is-ok" data-testid="settings-update-status">
                      当前已是最新版本（v{appVersion}）。
                    </div>
                  )}

                  {updaterState === 'unsupported' && (
                    <div className="knote-settings-desc" data-testid="settings-update-status">
                      应用内自动更新仅在 macOS 桌面端可用，可前往{' '}
                      <a
                        href={KNOTE_RELEASES_URL}
                        target="_blank"
                        rel="noreferrer"
                        style={{ color: 'var(--accent)', display: 'inline-flex', alignItems: 'center', gap: 3 }}
                      >
                        GitHub Releases
                        <ExternalLink size={11} />
                      </a>{' '}
                      查看最新版。
                    </div>
                  )}

                  {pendingUpdate && (
                    <div className="knote-update-detail-box" data-testid="settings-update-available">
                      <div style={{ display: 'flex', alignItems: 'center', justifyContent: 'space-between', gap: 8 }}>
                        <strong style={{ fontSize: 13 }}>
                          发现新版本 v{pendingUpdate.version}
                        </strong>
                        {pendingUpdate.date && (
                          <span style={{ fontSize: 11.5, color: 'var(--text-tertiary)' }}>
                            {pendingUpdate.date.slice(0, 10)}
                          </span>
                        )}
                      </div>
                      {pendingUpdate.body && (
                        <pre className="knote-update-notes" data-testid="settings-update-notes">
                          {pendingUpdate.body}
                        </pre>
                      )}

                      {(updaterState === 'downloading' || updaterState === 'installing') && (
                        <div className="knote-update-progress-wrap" data-testid="settings-update-progress">
                          <div className="knote-update-progress-track">
                            <div
                              className="knote-update-progress-fill"
                              style={{
                                width: `${updateProgress?.percent ?? 15}%`,
                              }}
                            />
                          </div>
                          <div style={{ fontSize: 11.5, color: 'var(--text-secondary)' }}>
                            {updaterState === 'installing'
                              ? '正在安装并准备重启…'
                              : updateProgress?.totalBytes
                                ? `已下载 ${formatBytes(updateProgress.downloadedBytes)} / ${formatBytes(updateProgress.totalBytes)}（${updateProgress.percent ?? 0}%）`
                                : `已下载 ${formatBytes(updateProgress?.downloadedBytes ?? 0)}…`}
                          </div>
                        </div>
                      )}

                      <div style={{ display: 'flex', alignItems: 'center', gap: 10, marginTop: 4 }}>
                        <button
                          type="button"
                          className="knote-btn knote-btn-primary"
                          data-testid="settings-install-update-btn"
                          disabled={
                            recordingActive ||
                            updaterState === 'downloading' ||
                            updaterState === 'installing'
                          }
                          onClick={onInstallUpdate}
                        >
                          {updaterState === 'downloading'
                            ? '下载中…'
                            : updaterState === 'installing'
                              ? '安装并重启中…'
                              : '立即下载并重启'}
                        </button>
                        {recordingActive && (
                          <span style={{ fontSize: 12, color: 'var(--semantic-orange)' }}>
                            录音进行中，请停止录音后再更新
                          </span>
                        )}
                      </div>
                    </div>
                  )}

                  {updateError && (
                    <div className="knote-form-feedback is-err" data-testid="settings-update-error">
                      {updateError}
                    </div>
                  )}

                  <div className="knote-settings-desc" style={{ fontSize: 11.5 }}>
                    提示：当前开源版采用 ad-hoc 签名（无 Apple Developer ID 公证），更新重启后 macOS 可能会重新提示确认 Keychain 或录音权限。
                  </div>
                </div>
              </div>
            )}

            {section === 'appearance' && (
              <div className="knote-settings-section" data-testid="settings-section-appearance">
                <div className="knote-settings-group">
                  <div className="knote-field">
                    <span className="knote-field-label">外观主题</span>
                    <div className="knote-segmented is-full" role="radiogroup" aria-label="主题">
                      {([
                        ['light', '浅色'],
                        ['dark', '深色'],
                        ['system', '跟随系统'],
                      ] as Array<[ThemePreference, string]>).map(([val, label]) => (
                        <button
                          key={val}
                          type="button"
                          role="radio"
                          aria-checked={prefs.theme === val}
                          data-testid={`settings-theme-${val}`}
                          className={`knote-seg-btn${prefs.theme === val ? ' is-active' : ''}`}
                          onClick={() => onUpdatePrefs({ theme: val })}
                        >
                          {label}
                        </button>
                      ))}
                    </div>
                  </div>

                  <div className="knote-settings-inline-fields">
                    <label className="knote-field">
                      <span className="knote-field-label">正文字号 ({prefs.fontSize}px)</span>
                      <input
                        type="number"
                        min={13}
                        max={20}
                        step={0.5}
                        className="knote-input"
                        data-testid="settings-font-size-input"
                        value={prefs.fontSize}
                        onChange={(e) => {
                          const v = Number(e.target.value);
                          if (Number.isFinite(v)) {
                            onUpdatePrefs({ fontSize: Math.min(20, Math.max(13, v)) });
                          }
                        }}
                      />
                    </label>
                    <label className="knote-field">
                      <span className="knote-field-label">行高 ({prefs.lineHeight.toFixed(2)})</span>
                      <input
                        type="number"
                        min={1.4}
                        max={2.0}
                        step={0.05}
                        className="knote-input"
                        data-testid="settings-line-height-input"
                        value={prefs.lineHeight}
                        onChange={(e) => {
                          const v = Number(e.target.value);
                          if (Number.isFinite(v)) {
                            onUpdatePrefs({ lineHeight: Math.min(2.0, Math.max(1.4, v)) });
                          }
                        }}
                      />
                    </label>
                    <label className="knote-field">
                      <span className="knote-field-label">正文最大行宽</span>
                      <select
                        className="knote-input"
                        data-testid="settings-max-width-select"
                        value={String(prefs.maxWidthCh)}
                        onChange={(e) => onUpdatePrefs({ maxWidthCh: Number(e.target.value) })}
                      >
                        <option value="60">紧凑 (60ch)</option>
                        <option value="72">阅读 (72ch)</option>
                        <option value="76">标准 (76ch)</option>
                        <option value="88">宽松 (88ch)</option>
                        <option value="100">宽幅 (100ch)</option>
                        <option value="0">铺满窗口</option>
                      </select>
                    </label>
                  </div>
                </div>

                <div className="knote-settings-group">
                  <div className="knote-switch-card is-compact">
                    <div style={{ minWidth: 0 }}>
                      <div className="knote-switch-title">自动保存普通笔记</div>
                      <div className="knote-switch-desc">
                        内置本地代码仓始终强制仅手动 ⌘S 保存，防止误触改脏 Git 工作区。
                      </div>
                    </div>
                    <button
                      type="button"
                      role="switch"
                      aria-checked={prefs.autoSaveEnabled}
                      data-testid="settings-autosave-toggle"
                      className={`knote-ios-switch${prefs.autoSaveEnabled ? ' is-on' : ''}`}
                      onClick={() => onUpdatePrefs({ autoSaveEnabled: !prefs.autoSaveEnabled })}
                    >
                      <span className="knote-ios-switch-thumb" />
                    </button>
                  </div>

                  <label className="knote-field" style={{ maxWidth: 240 }}>
                    <span className="knote-field-label">自动保存防抖时长</span>
                    <select
                      className="knote-input"
                      data-testid="settings-autosave-delay-select"
                      disabled={!prefs.autoSaveEnabled}
                      value={String(prefs.autoSaveDelayMs)}
                      onChange={(e) =>
                        onUpdatePrefs({ autoSaveDelayMs: Number(e.target.value) })
                      }
                    >
                      <option value="500">0.5 秒</option>
                      <option value="1000">1.0 秒</option>
                      <option value="1500">1.5 秒（推荐）</option>
                      <option value="3000">3.0 秒</option>
                    </select>
                  </label>

                  <div className="knote-switch-card is-compact">
                    <div style={{ minWidth: 0 }}>
                      <div className="knote-switch-title">显示技术元信息（SHA-256 / LF）</div>
                      <div className="knote-switch-desc">
                        在正文顶部状态栏显示文件指纹与换行符类型，默认关闭保持界面清爽。
                      </div>
                    </div>
                    <button
                      type="button"
                      role="switch"
                      aria-checked={prefs.showTechMeta}
                      data-testid="settings-tech-meta-toggle"
                      className={`knote-ios-switch${prefs.showTechMeta ? ' is-on' : ''}`}
                      onClick={() => onUpdatePrefs({ showTechMeta: !prefs.showTechMeta })}
                    >
                      <span className="knote-ios-switch-thumb" />
                    </button>
                  </div>
                </div>
                <div className="knote-settings-desc" style={{ fontSize: 11.5 }}>
                  外观与编辑器偏好实时生效，并同步写入 <code>app-config.json</code> 与本地首屏缓存。
                </div>
              </div>
            )}

            {section === 'security' && (
              <div className="knote-settings-section" data-testid="settings-section-security">
                <div className="knote-settings-group">
                  <div className="knote-switch-title">
                    <Lock size={14} style={{ color: 'var(--semantic-orange)', flexShrink: 0 }} />
                    <span>只读保护区（explicit_only）</span>
                  </div>
                  <p className="knote-settings-desc">
                    允许检索与双链引用、仅允许人类在编辑器保存；严禁任何 Agent 或提案改写，睡眠巩固自动跳过，聊天绝不自动带入。
                  </p>
                  <div className="knote-policy-chip-list">
                    {BUILTIN_PROTECTED.map((p) => (
                      <span key={p} className="knote-policy-chip is-locked">
                        <Lock size={11} />
                        <code>{p}</code>
                        <span className="knote-policy-chip-note">系统默认</span>
                      </span>
                    ))}
                    {vaultSettings.protected_paths.map((p) => (
                      <span key={p} className="knote-policy-chip is-custom">
                        <Lock size={11} />
                        <code>{p}</code>
                        <button
                          type="button"
                          className="knote-policy-chip-del"
                          aria-label={`移除保护路径 ${p}`}
                          data-testid={`settings-protected-remove-${p}`}
                          disabled={savingSecurity}
                          onClick={() => void handleRemoveSecurityPath('protected', p)}
                        >
                          <X size={11} />
                        </button>
                      </span>
                    ))}
                  </div>
                  <div style={{ display: 'flex', gap: 8 }}>
                    <input
                      type="text"
                      className="knote-input"
                      data-testid="settings-protected-input"
                      list="knote-vault-dirs-list"
                      placeholder="输入或选择相对目录/文件，如 个人日记"
                      style={{ flex: 1, fontFamily: 'var(--font-mono)', fontSize: 12 }}
                      value={newProtectedPath}
                      onChange={(e) => setNewProtectedPath(e.target.value)}
                      onKeyDown={(e) => {
                        if (e.key === 'Enter' && newProtectedPath.trim()) {
                          e.preventDefault();
                          void handleAddSecurityPath('protected');
                        }
                      }}
                    />
                    <button
                      type="button"
                      className="knote-btn knote-btn-primary"
                      data-testid="settings-protected-add-btn"
                      disabled={savingSecurity || !newProtectedPath.trim()}
                      onClick={() => void handleAddSecurityPath('protected')}
                    >
                      <Plus size={12} />
                      <span>添加</span>
                    </button>
                  </div>
                </div>

                <div className="knote-settings-group">
                  <div className="knote-switch-title">
                    <Shield size={14} style={{ color: 'var(--semantic-red)', flexShrink: 0 }} />
                    <span>硬禁区（禁止读 / 写 / 索引 / 出站）</span>
                  </div>
                  <p className="knote-settings-desc">
                    PathGuard 底层硬屏蔽区域，优先级高于所有特殊标记与人类查看请求。
                  </p>
                  <div className="knote-policy-chip-list">
                    {BUILTIN_HARD_DENY.map((p) => (
                      <span key={p} className="knote-policy-chip is-deny-locked">
                        <Shield size={11} />
                        <code>{p}</code>
                        <span className="knote-policy-chip-note">系统默认</span>
                      </span>
                    ))}
                    {vaultSettings.extra_deny_paths.map((p) => (
                      <span key={p} className="knote-policy-chip is-custom">
                        <Shield size={11} />
                        <code>{p}</code>
                        <button
                          type="button"
                          className="knote-policy-chip-del"
                          aria-label={`移除硬禁区 ${p}`}
                          data-testid={`settings-deny-remove-${p}`}
                          disabled={savingSecurity}
                          onClick={() => void handleRemoveSecurityPath('deny', p)}
                        >
                          <X size={11} />
                        </button>
                      </span>
                    ))}
                  </div>
                  <div style={{ display: 'flex', gap: 8 }}>
                    <input
                      type="text"
                      className="knote-input"
                      data-testid="settings-deny-input"
                      list="knote-vault-dirs-list"
                      placeholder="追加硬禁区路径，如 银行账单"
                      style={{ flex: 1, fontFamily: 'var(--font-mono)', fontSize: 12 }}
                      value={newDenyPath}
                      onChange={(e) => setNewDenyPath(e.target.value)}
                      onKeyDown={(e) => {
                        if (e.key === 'Enter' && newDenyPath.trim()) {
                          e.preventDefault();
                          void handleAddSecurityPath('deny');
                        }
                      }}
                    />
                    <button
                      type="button"
                      className="knote-btn knote-btn-surface"
                      data-testid="settings-deny-add-btn"
                      disabled={savingSecurity || !newDenyPath.trim()}
                      onClick={() => void handleAddSecurityPath('deny')}
                    >
                      <Plus size={12} />
                      <span>添加</span>
                    </button>
                  </div>
                </div>

                {securityMsg && <div className="knote-form-feedback is-ok">{securityMsg}</div>}
                {securityErr && <div className="knote-form-feedback is-err">{securityErr}</div>}
              </div>
            )}

            {section === 'sleep' && (
              <div className="knote-settings-section" data-testid="settings-section-sleep">
                {/* Special Folders Overview */}
                <div className="knote-settings-group">
                  <div className="knote-switch-title">
                    <span>沉淀空间总览（{projects.length}）</span>
                  </div>
                  {projects.length === 0 ? (
                    <div className="knote-settings-desc">
                      尚未标记任何沉淀空间。在左侧文件树中右键任意文件夹选择「设为特殊文件夹」即可纳入白名单睡眠沉淀。
                    </div>
                  ) : (
                    <div className="knote-settings-spaces-list">
                      {projects.map((sp) => {
                        const isMissing = sp.dir_status === 'missing';
                        const isBusy = spaceActionBusyId === sp.id;
                        const isRelocating = relocatingSpaceId === sp.id;
                        return (
                          <div
                            key={sp.id}
                            className={`knote-settings-space-row${isMissing ? ' is-warn' : ''}`}
                            data-testid={`settings-space-row-${sp.id}`}
                          >
                            <div className="knote-settings-space-top">
                              <div style={{ minWidth: 0, flex: 1 }}>
                                <div style={{ display: 'flex', alignItems: 'center', gap: 6, flexWrap: 'wrap' }}>
                                  {isMissing && (
                                    <AlertTriangle size={13} style={{ color: 'var(--semantic-orange)', flexShrink: 0 }} />
                                  )}
                                  <span style={{ fontWeight: 600, fontSize: 13 }}>{sp.display_name}</span>
                                  <span className="knote-mini-badge">
                                    {sp.repos.length} 仓
                                  </span>
                                  {isMissing && (
                                    <span className="knote-mini-badge is-warn">目录失联</span>
                                  )}
                                </div>
                                <div
                                  className="knote-ellipsis"
                                  style={{ fontSize: 11, color: 'var(--text-tertiary)', fontFamily: 'var(--font-mono)' }}
                                >
                                  {sp.vault_dir}
                                </div>
                              </div>
                              <button
                                type="button"
                                role="switch"
                                aria-checked={sp.sleep_enabled}
                                aria-label={`${sp.display_name} 启用睡眠`}
                                data-testid={`settings-space-sleep-toggle-${sp.id}`}
                                disabled={isBusy}
                                className={`knote-ios-switch${sp.sleep_enabled ? ' is-on' : ''}`}
                                onClick={() => void handleToggleSpaceSleep(sp)}
                              >
                                <span className="knote-ios-switch-thumb" />
                              </button>
                            </div>

                            <div className="knote-settings-space-actions">
                              {isMissing && !isRelocating && (
                                <button
                                  type="button"
                                  className="knote-btn knote-btn-primary"
                                  data-testid={`settings-space-relocate-${sp.id}`}
                                  style={{ padding: '4px 10px', fontSize: 11.5 }}
                                  disabled={isBusy}
                                  onClick={() => {
                                    setRelocatingSpaceId(sp.id);
                                    setRelocateTargetDir('');
                                  }}
                                >
                                  <FolderOpen size={12} />
                                  <span>重新定位</span>
                                </button>
                              )}
                              <button
                                type="button"
                                className="knote-btn knote-btn-surface"
                                data-testid={`settings-space-backfill-${sp.id}`}
                                style={{ padding: '4px 10px', fontSize: 11.5 }}
                                disabled={isBusy || isMissing || !sp.sleep_enabled}
                                onClick={() => void handleBackfillSpace(sp)}
                              >
                                <History size={12} />
                                <span>全量沉淀（回扫历史）</span>
                              </button>
                              <button
                                type="button"
                                className="knote-btn knote-btn-surface"
                                data-testid={`settings-space-remove-${sp.id}`}
                                style={{ padding: '4px 10px', fontSize: 11.5 }}
                                disabled={isBusy}
                                onClick={() => void handleRemoveSpace(sp)}
                              >
                                <StarOff size={12} />
                                <span>取消特殊标记</span>
                              </button>
                            </div>

                            {isRelocating && (
                              <div style={{ display: 'flex', gap: 6, marginTop: 6 }}>
                                <input
                                  type="text"
                                  className="knote-input"
                                  data-testid={`settings-space-relocate-input-${sp.id}`}
                                  list="knote-vault-dirs-list"
                                  placeholder="选择或输入新的相对目录路径…"
                                  style={{ flex: 1, fontSize: 12, padding: '5px 8px', fontFamily: 'var(--font-mono)' }}
                                  value={relocateTargetDir}
                                  onChange={(e) => setRelocateTargetDir(e.target.value)}
                                />
                                <button
                                  type="button"
                                  className="knote-btn knote-btn-primary"
                                  data-testid={`settings-space-relocate-confirm-${sp.id}`}
                                  style={{ padding: '4px 10px', fontSize: 12 }}
                                  disabled={isBusy || !relocateTargetDir.trim()}
                                  onClick={() => void handleRelocateSpace(sp)}
                                >
                                  确认
                                </button>
                                <button
                                  type="button"
                                  className="knote-btn knote-btn-surface"
                                  style={{ padding: '4px 8px', fontSize: 12 }}
                                  onClick={() => setRelocatingSpaceId(null)}
                                >
                                  取消
                                </button>
                              </div>
                            )}
                          </div>
                        );
                      })}
                    </div>
                  )}
                </div>

                {/* Inbox Triage Status */}
                <div className="knote-settings-meta-card">
                  <div>
                    收件箱轻量分拣：
                    <strong>{vaultSettings.inbox_dir ? vaultSettings.inbox_dir : '未启用'}</strong>
                  </div>
                  <div>
                    收件箱游标：{formatTime(sleepState?.inbox_cursor?.last_consolidated_at_ms)}
                  </div>
                </div>

                <div className="knote-switch-card">
                  <div style={{ minWidth: 0 }}>
                    <div className="knote-switch-title">
                      <Moon size={14} style={{ color: 'var(--accent)', flexShrink: 0 }} />
                      <span>定时睡眠巩固（支持 Mac 唤醒自动补跑）</span>
                    </div>
                    <div className="knote-switch-desc">
                      默认关闭。仅扫描已启用睡眠的沉淀空间白名单（及可选收件箱），严格跳过保护区与内置代码仓；仅产出待审提案。
                    </div>
                  </div>
                  <button
                    type="button"
                    role="switch"
                    aria-checked={Boolean(sleepState?.enabled)}
                    data-testid="settings-sleep-toggle"
                    disabled={savingSleep}
                    className={`knote-ios-switch${sleepState?.enabled ? ' is-on' : ''}`}
                    onClick={() => void handleSaveSleepConfig(!(sleepState?.enabled ?? false))}
                  >
                    <span className="knote-ios-switch-thumb" />
                  </button>
                </div>

                <div className="knote-settings-inline-fields">
                  <label className="knote-field">
                    <span className="knote-field-label">计划小时 (0-23)</span>
                    <input
                      type="number"
                      min={0}
                      max={23}
                      className="knote-input"
                      value={sleepHour}
                      onChange={(e) => setSleepHour(Number(e.target.value))}
                    />
                  </label>
                  <label className="knote-field">
                    <span className="knote-field-label">分钟 (0-59)</span>
                    <input
                      type="number"
                      min={0}
                      max={59}
                      className="knote-input"
                      value={sleepMinute}
                      onChange={(e) => setSleepMinute(Number(e.target.value))}
                    />
                  </label>
                  <label className="knote-field">
                    <span className="knote-field-label">冷却间隔 (分钟)</span>
                    <input
                      type="number"
                      min={1}
                      max={1440}
                      className="knote-input"
                      value={sleepCooldown}
                      onChange={(e) => setSleepCooldown(Number(e.target.value))}
                    />
                  </label>
                </div>

                <div className="knote-settings-meta-card">
                  <div>上次游标：{formatTime(sleepState?.last_consolidated_at_ms)}</div>
                  <div>
                    上次状态：<code>{sleepState?.last_run_status ?? '无'}</code>
                  </div>
                </div>

                <div style={{ display: 'flex', flexWrap: 'wrap', gap: 8 }}>
                  <button
                    type="button"
                    className="knote-btn knote-btn-surface"
                    disabled={savingSleep}
                    onClick={() => void handleSaveSleepConfig()}
                  >
                    保存计划
                  </button>
                  <button
                    type="button"
                    className="knote-btn knote-btn-surface"
                    data-testid="settings-sleep-dryrun-btn"
                    disabled={runningSleep}
                    onClick={() => void handleRunSleep(true)}
                  >
                    试跑预览 (dry-run)
                  </button>
                  <button
                    type="button"
                    className="knote-btn knote-btn-primary"
                    data-testid="settings-sleep-run-btn"
                    disabled={runningSleep}
                    onClick={() => void handleRunSleep(false)}
                  >
                    {runningSleep ? '巩固中…' : '立即试跑睡眠巩固'}
                  </button>
                </div>

                {sleepReport && (
                  <div className="knote-form-feedback is-ok" data-testid="settings-sleep-report">
                    <div>{sleepReport.summary}</div>
                    <div style={{ marginTop: 4, fontSize: 11.5, opacity: 0.9 }}>
                      扫描 {sleepReport.scanned_files.length} 篇
                      {sleepReport.has_more && sleepReport.remaining_files
                        ? `（尚余 ${sleepReport.remaining_files} 篇待下一批）`
                        : ''}
                      {' · '}跳过受限/归档 {sleepReport.skipped_egress_count} 篇 · 新提案{' '}
                      {sleepReport.created_proposals.length} 条
                    </div>
                  </div>
                )}
                {sleepMsg && <div className="knote-form-feedback is-ok">{sleepMsg}</div>}
                {sleepErr && <div className="knote-form-feedback is-err">{sleepErr}</div>}
              </div>
            )}

            {section === 'llm' && (
              <div className="knote-settings-section" data-testid="settings-section-llm">
                <div className="knote-field">
                  <span className="knote-field-label">当前启用提供商</span>
                  <div className="knote-segmented is-full" role="radiogroup" aria-label="LLM 提供商">
                    <button
                      type="button"
                      role="radio"
                      aria-checked={providerKind === 'open_ai_compatible'}
                      className={`knote-seg-btn${providerKind === 'open_ai_compatible' ? ' is-active' : ''}`}
                      data-testid="settings-llm-provider-openai"
                      onClick={() => setProviderKind('open_ai_compatible')}
                    >
                      OpenAI 兼容 (DeepSeek/Ark/Ollama)
                    </button>
                    <button
                      type="button"
                      role="radio"
                      aria-checked={providerKind === 'gemini'}
                      className={`knote-seg-btn${providerKind === 'gemini' ? ' is-active' : ''}`}
                      data-testid="settings-llm-provider-gemini"
                      onClick={() => setProviderKind('gemini')}
                    >
                      Google Gemini
                    </button>
                  </div>
                </div>

                {providerKind === 'open_ai_compatible' ? (
                  <div className="knote-settings-group">
                    <label className="knote-field">
                      <span className="knote-field-label">Base URL（本地 Ollama 免 Key）</span>
                      <input
                        type="text"
                        className="knote-input"
                        data-testid="settings-openai-base-url"
                        style={{ fontFamily: 'var(--font-mono)', fontSize: 12.5 }}
                        value={openaiBaseUrl}
                        onChange={(e) => setOpenaiBaseUrl(e.target.value)}
                        placeholder="https://api.openai.com/v1"
                      />
                    </label>
                    <label className="knote-field">
                      <span className="knote-field-label">模型名称</span>
                      <input
                        type="text"
                        className="knote-input"
                        data-testid="settings-openai-model"
                        style={{ fontFamily: 'var(--font-mono)', fontSize: 12.5 }}
                        value={openaiModel}
                        onChange={(e) => setOpenaiModel(e.target.value)}
                        placeholder="gpt-4o-mini"
                      />
                    </label>
                    <label className="knote-field">
                      <div style={{ display: 'flex', alignItems: 'center', justifyContent: 'space-between' }}>
                        <span className="knote-field-label">API Key（留空保持不变）</span>
                        <span className={`knote-mini-badge${llmStatus?.openai_key_configured ? ' is-ok' : ''}`}>
                          {llmStatus?.openai_key_configured ? '已配置' : '未填 Key'}
                        </span>
                      </div>
                      <input
                        type="password"
                        className="knote-input"
                        data-testid="settings-openai-api-key"
                        value={openaiApiKey}
                        onChange={(e) => setOpenaiApiKey(e.target.value)}
                        placeholder="sk-..."
                      />
                    </label>
                  </div>
                ) : (
                  <div className="knote-settings-group">
                    <label className="knote-field">
                      <span className="knote-field-label">Gemini 模型</span>
                      <input
                        type="text"
                        className="knote-input"
                        data-testid="settings-gemini-model"
                        style={{ fontFamily: 'var(--font-mono)', fontSize: 12.5 }}
                        value={geminiModel}
                        onChange={(e) => setGeminiModel(e.target.value)}
                        placeholder="gemini-2.5-flash"
                      />
                    </label>
                    <label className="knote-field">
                      <div style={{ display: 'flex', alignItems: 'center', justifyContent: 'space-between' }}>
                        <span className="knote-field-label">Gemini API Key（x-goog-api-key）</span>
                        <span className={`knote-mini-badge${llmStatus?.gemini_key_configured ? ' is-ok' : ''}`}>
                          {llmStatus?.gemini_key_configured ? '已配置' : '未填 Key'}
                        </span>
                      </div>
                      <input
                        type="password"
                        className="knote-input"
                        data-testid="settings-gemini-api-key"
                        value={geminiApiKey}
                        onChange={(e) => setGeminiApiKey(e.target.value)}
                        placeholder="AIza..."
                      />
                    </label>
                  </div>
                )}

                <div style={{ display: 'flex', alignItems: 'center', gap: 10 }}>
                  <button
                    type="button"
                    className="knote-btn knote-btn-primary"
                    data-testid="settings-llm-save-btn"
                    disabled={savingLlm}
                    onClick={() => void handleSaveLlm()}
                  >
                    {savingLlm ? '保存中…' : '保存 LLM 配置'}
                  </button>
                  {llmStatus?.ready && (
                    <span className="knote-pill knote-pill-ok">已就绪</span>
                  )}
                </div>
                {llmMsg && <div className="knote-form-feedback is-ok">{llmMsg}</div>}
                {llmErr && <div className="knote-form-feedback is-err">{llmErr}</div>}
              </div>
            )}

            {section === 'asr' && (
              <div className="knote-settings-section" data-testid="settings-section-asr">
                <p className="knote-settings-desc">
                  纯 API Key 本地静音分片直传，无需火山 TOS 等对象存储；凭据统一存入 Knote.app macOS Keychain。
                </p>
                <div className="knote-asr-grid">
                  {(recordingStatus?.asr_providers ?? [
                    { id: 'gemini', label: 'Google Gemini 音频', configured: false },
                    { id: 'openai_whisper', label: 'OpenAI / Groq Whisper', configured: false },
                    { id: 'volcengine', label: '火山引擎 / 豆包直传', configured: false },
                  ]).map((p) => (
                    <button
                      key={p.id}
                      type="button"
                      className={`knote-asr-card${asrProvider === p.id ? ' is-selected' : ''}`}
                      onClick={() => setAsrProvider(p.id)}
                    >
                      <span className="knote-asr-name">{p.label}</span>
                      <span className={`knote-mini-badge${p.configured ? ' is-ok' : ''}`}>
                        {p.configured ? '已配置' : '未填 Key'}
                      </span>
                    </button>
                  ))}
                </div>
                <div className="knote-settings-group">
                  <input
                    type="password"
                    className="knote-input"
                    placeholder={`填写 ${asrProvider} API Key`}
                    value={asrApiKey}
                    onChange={(e) => setAsrApiKey(e.target.value)}
                  />
                  {asrProvider === 'openai_whisper' && (
                    <input
                      type="text"
                      className="knote-input"
                      placeholder="Base URL（可选，默认 api.openai.com/v1）"
                      value={asrBaseUrl}
                      onChange={(e) => setAsrBaseUrl(e.target.value)}
                    />
                  )}
                  {asrProvider === 'volcengine' && (
                    <input
                      type="text"
                      className="knote-input"
                      placeholder="火山引擎 App ID（可选）"
                      value={asrAppId}
                      onChange={(e) => setAsrAppId(e.target.value)}
                    />
                  )}
                </div>
                <button
                  type="button"
                  className="knote-btn knote-btn-primary"
                  disabled={savingAsr}
                  onClick={() => void handleSaveAsr()}
                >
                  {savingAsr ? '保存中…' : '保存 ASR Key'}
                </button>
                {asrMsg && <div className="knote-form-feedback is-ok">{asrMsg}</div>}
                {asrErr && <div className="knote-form-feedback is-err">{asrErr}</div>}
              </div>
            )}

            {section === 'index' && (
              <div className="knote-settings-section" data-testid="settings-section-index">
                <div className="knote-settings-meta-card">
                  <div style={{ display: 'flex', alignItems: 'center', justifyContent: 'space-between', gap: 8 }}>
                    <span>语义检索状态</span>
                    <span
                      className={`knote-pill${indexStatus?.degraded ? ' knote-pill-warn' : ' knote-pill-ok'}`}
                      data-testid="settings-memsearch-badge"
                    >
                      {indexStatus?.available && !indexStatus.degraded ? 'memsearch 就绪' : '降级至 FTS5'}
                    </span>
                  </div>
                  <div style={{ fontSize: 11.5, color: 'var(--text-secondary)', overflowWrap: 'anywhere' }}>
                    {indexStatus?.message ?? '正在检测…'}
                  </div>
                  <div style={{ fontSize: 11, color: 'var(--text-tertiary)', overflowWrap: 'anywhere' }}>
                    Milvus 路径：{indexStatus?.milvus_path ?? '—'}
                  </div>
                </div>

                <label className="knote-field">
                  <span className="knote-field-label">memsearch 可执行文件路径（可选，留空自动探测 PATH）</span>
                  <input
                    type="text"
                    className="knote-input"
                    data-testid="settings-memsearch-path"
                    style={{ fontFamily: 'var(--font-mono)', fontSize: 12 }}
                    placeholder="/opt/homebrew/bin/memsearch"
                    value={memsearchPath}
                    onChange={(e) => setMemsearchPath(e.target.value)}
                  />
                </label>

                <div style={{ display: 'flex', gap: 8, flexWrap: 'wrap' }}>
                  <button
                    type="button"
                    className="knote-btn knote-btn-surface"
                    disabled={savingIndex}
                    onClick={() => void handleSaveMemsearch()}
                  >
                    保存路径
                  </button>
                  <button
                    type="button"
                    className="knote-btn knote-btn-primary"
                    data-testid="settings-reindex-btn"
                    disabled={reindexing}
                    onClick={() => void handleReindex()}
                  >
                    <RefreshCw size={12} />
                    <span>{reindexing ? '重建中…' : '重建索引'}</span>
                  </button>
                </div>
                {indexMsg && <div className="knote-form-feedback is-ok">{indexMsg}</div>}
              </div>
            )}

            {section === 'mcp' && (
              <div className="knote-settings-section" data-testid="settings-section-mcp">
                <p className="knote-settings-desc">
                  在 Antigravity、Claude Code 或 Codex 的 MCP 配置中添加以下条目即可共享同一套原子原语与 ACL（始终以 <code>InteractiveAgent</code> 权限运行）。
                </p>
                <div className="knote-mcp-code-wrap">
                  <pre className="knote-mcp-code" data-testid="settings-mcp-snippet">
                    {MCP_CONFIG_SNIPPET}
                  </pre>
                  <button
                    type="button"
                    className="knote-btn knote-btn-surface knote-mcp-copy-btn"
                    data-testid="settings-copy-mcp-btn"
                    onClick={() => void handleCopyMcp()}
                  >
                    {copiedMcp ? <Check size={12} style={{ color: 'var(--semantic-green)' }} /> : <Copy size={12} />}
                    <span>{copiedMcp ? '已复制' : '一键复制'}</span>
                  </button>
                </div>

                <div className="knote-settings-group" data-testid="settings-shortcuts-table">
                  <div className="knote-switch-title">快捷键速查</div>
                  <div className="knote-shortcuts-grid">
                    {KEYBOARD_SHORTCUTS.map((sc) => (
                      <div key={sc.keys} className="knote-shortcut-row">
                        <span className="knote-shortcut-desc">{sc.desc}</span>
                        <kbd className="knote-kbd">{sc.keys}</kbd>
                      </div>
                    ))}
                  </div>
                </div>
              </div>
            )}
          </div>
        </div>
      </section>
    </div>
  );
}
