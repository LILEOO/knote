import { useEffect, useState } from 'react';
import {
  Check,
  Copy,
  Database,
  KeyRound,
  Moon,
  RefreshCw,
  Settings,
  Sparkles,
  Terminal,
  X,
} from 'lucide-react';
import {
  coreClient,
  type IndexStatus,
  type LlmProviderKind,
  type LlmStatus,
  type RecordingStatus,
  type SleepRunReport,
  type SleepState,
} from '../lib/coreClient';

type SettingsSection = 'llm' | 'asr' | 'sleep' | 'index' | 'mcp';

interface SettingsModalProps {
  open: boolean;
  vaultName: string;
  recordingStatus: RecordingStatus | null;
  onClose: () => void;
  onRefreshCaptureState: () => Promise<void>;
  onSleepRan: () => void;
}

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

export function SettingsModal({
  open,
  vaultName,
  recordingStatus,
  onClose,
  onRefreshCaptureState,
  onSleepRan,
}: SettingsModalProps) {
  const [section, setSection] = useState<SettingsSection>('llm');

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

  // Index / memsearch state
  const [indexStatus, setIndexStatus] = useState<IndexStatus | null>(null);
  const [memsearchPath, setMemsearchPath] = useState('');
  const [savingIndex, setSavingIndex] = useState(false);
  const [reindexing, setReindexing] = useState(false);
  const [indexMsg, setIndexMsg] = useState<string | null>(null);

  // MCP copy state
  const [copiedMcp, setCopiedMcp] = useState(false);

  useEffect(() => {
    if (!open) return;
    setLlmMsg(null);
    setLlmErr(null);
    setAsrMsg(null);
    setAsrErr(null);
    setSleepErr(null);
    setIndexMsg(null);
    setCopiedMcp(false);

    void coreClient
      .getLlmSettings()
      .then((st) => {
        setLlmStatus(st);
        setProviderKind(st.active_provider);
        setOpenaiBaseUrl(st.openai_base_url);
        setOpenaiModel(st.openai_model);
        setGeminiModel(st.gemini_model);
      })
      .catch(() => {});

    void coreClient
      .getSleepState()
      .then((st) => {
        setSleepState(st);
        setSleepHour(st.schedule_hour);
        setSleepMinute(st.schedule_minute);
        setSleepCooldown(st.cooldown_minutes);
      })
      .catch(() => {});

    void coreClient
      .getIndexStatus()
      .then((st) => {
        setIndexStatus(st);
        setMemsearchPath(st.binary_path ?? '');
      })
      .catch(() => {});

    void onRefreshCaptureState();
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [open]);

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

  const navItems: Array<{ id: SettingsSection; label: string; icon: typeof Settings }> = [
    { id: 'llm', label: 'LLM 模型', icon: Sparkles },
    { id: 'asr', label: 'ASR 语音', icon: KeyRound },
    { id: 'sleep', label: '睡眠巩固', icon: Moon },
    { id: 'index', label: '索引外挂', icon: Database },
    { id: 'mcp', label: 'MCP 接入', icon: Terminal },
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
        className="knote-settings-card"
        data-testid="settings-modal"
        role="dialog"
        aria-modal="true"
        aria-label="Knote 设置"
      >
        <header className="knote-modal-header">
          <div style={{ display: 'flex', alignItems: 'center', gap: 8 }}>
            <Settings size={17} strokeWidth={1.9} style={{ color: 'var(--accent)' }} />
            <h2 className="knote-modal-title">设置</h2>
            <span className="knote-pill" style={{ maxWidth: 200 }}>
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
            {navItems.map((item) => {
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
                  <span>{item.label}</span>
                </button>
              );
            })}
          </nav>

          <div className="knote-settings-content">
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

            {section === 'sleep' && (
              <div className="knote-settings-section" data-testid="settings-section-sleep">
                <div className="knote-switch-card">
                  <div style={{ minWidth: 0 }}>
                    <div className="knote-switch-title">
                      <Moon size={14} style={{ color: 'var(--accent)', flexShrink: 0 }} />
                      <span>定时睡眠巩固（支持 Mac 唤醒自动补跑）</span>
                    </div>
                    <div className="knote-switch-desc">
                      默认关闭。仅扫描增量变化并严格跳过秘钥存储、归档、notes/ 与 private/ 等只读保护区；仅产出待审提案。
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
                {sleepErr && <div className="knote-form-feedback is-err">{sleepErr}</div>}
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
              </div>
            )}
          </div>
        </div>
      </section>
    </div>
  );
}
