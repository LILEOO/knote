import { useCallback, useEffect, useRef, useState } from 'react';
import {
  AlertTriangle,
  CheckCircle2,
  ExternalLink,
  FileText,
  KeyRound,
  Mic,
  RefreshCw,
  ShieldCheck,
  Sparkles,
  Square,
  Upload,
  X,
} from 'lucide-react';
import {
  coreClient,
  isTauriRuntime,
  type CaptureJob,
  type CaptureMode,
  type GitignoreStatus,
  type ImportResult,
  type PermissionStatus,
  type ProjectManifest,
  type RecordingState,
  type RecordingStatus,
  type TranscriptPreview,
} from '../lib/coreClient';

type CaptureTab = 'doubao' | 'record';

const CUSTOM_DIR_SENTINEL = '__knote_custom_dir__';

function normDirKey(raw: string): string {
  return raw
    .replace(/\\/g, '/')
    .replace(/^\/+|\/+$/g, '')
    .normalize('NFC')
    .toLowerCase();
}

interface CaptureModalProps {
  open: boolean;
  initialTab?: CaptureTab;
  projects: ProjectManifest[];
  defaultProjectId: string | null;
  currentDir?: string | null;
  inboxDir?: string | null;
  vaultDirs?: string[];
  recordingState: RecordingState;
  recordingStatus: RecordingStatus | null;
  jobs: CaptureJob[];
  onClose: () => void;
  onImported: (result: ImportResult) => void;
  onRecordingStarted: (session: { session_id: string; project_id: string; mode: CaptureMode; audio_rel_path: string; started_at_ms: number }) => void;
  onStopRecording: (provider?: string) => Promise<void>;
  onRefreshCaptureState: () => Promise<void>;
  onOpenNote: (path: string) => void;
}

export function CaptureModal({
  open,
  initialTab = 'doubao',
  projects,
  defaultProjectId,
  currentDir = null,
  inboxDir = null,
  vaultDirs = [],
  recordingState,
  recordingStatus,
  jobs,
  onClose,
  onImported,
  onRecordingStarted,
  onStopRecording,
  onRefreshCaptureState,
  onOpenNote,
}: CaptureModalProps) {
  const [tab, setTab] = useState<CaptureTab>('doubao');
  const [projectId, setProjectId] = useState('');
  const [useCustomDir, setUseCustomDir] = useState(false);
  const [customDir, setCustomDir] = useState('');
  const [title, setTitle] = useState('');
  const [rawText, setRawText] = useState('');
  const [applyGlossary, setApplyGlossary] = useState(true);
  const [dragOver, setDragOver] = useState(false);

  const [preview, setPreview] = useState<TranscriptPreview | null>(null);
  const [previewing, setPreviewing] = useState(false);
  const [importing, setImporting] = useState(false);
  const [doubaoError, setDoubaoError] = useState<string | null>(null);

  // Recording tab state
  const [mode, setMode] = useState<CaptureMode>('both');
  const [provider, setProvider] = useState<string>('gemini');
  const [gitignoreStatus, setGitignoreStatus] = useState<GitignoreStatus | null>(null);
  const [gitignoreCheckError, setGitignoreCheckError] = useState<string | null>(null);
  const [checkingGitignore, setCheckingGitignore] = useState(false);
  const [updatingGitignore, setUpdatingGitignore] = useState(false);
  const [permissions, setPermissions] = useState<PermissionStatus | null>(null);
  const [checkingPerms, setCheckingPerms] = useState(false);
  const [permCheckError, setPermCheckError] = useState<string | null>(null);
  const [startingRec, setStartingRec] = useState(false);
  const [retryingJobId, setRetryingJobId] = useState<string | null>(null);
  const [recordError, setRecordError] = useState<string | null>(null);

  // Keychain API key inline editor
  const [showKeyForm, setShowKeyForm] = useState(false);
  const [apiKeyInput, setApiKeyInput] = useState('');
  const [appIdInput, setAppIdInput] = useState('');
  const [baseUrlInput, setBaseUrlInput] = useState('');
  const [savingKey, setSavingKey] = useState(false);
  const [keySavedMsg, setKeySavedMsg] = useState<string | null>(null);

  const fileInputRef = useRef<HTMLInputElement | null>(null);
  const permCheckAttemptedRef = useRef(false);
  const providerTouchedRef = useRef(false);

  const effectiveInboxDir = (inboxDir?.trim() || 'inbox').replace(/^\/+|\/+$/g, '') || 'inbox';
  const seenKeys = new Set<string>();
  const spaceOptions = projects
    .filter((p) => p.dir_status !== 'missing')
    .map((p) => {
      const value = (p.vault_dir || p.id).replace(/^\/+|\/+$/g, '');
      seenKeys.add(normDirKey(value));
      return { id: value, label: `★ ${p.display_name || p.id}` };
    });
  const inboxOption = seenKeys.has(normDirKey(effectiveInboxDir))
    ? null
    : { id: effectiveInboxDir, label: `${effectiveInboxDir}（收件箱）` };
  if (inboxOption) {
    seenKeys.add(normDirKey(effectiveInboxDir));
  }
  const cleanCurrentDir = currentDir?.trim().replace(/^\/+|\/+$/g, '') ?? '';
  const folderOptions: Array<{ id: string; label: string }> = [];
  if (cleanCurrentDir && !seenKeys.has(normDirKey(cleanCurrentDir))) {
    seenKeys.add(normDirKey(cleanCurrentDir));
    folderOptions.push({ id: cleanCurrentDir, label: `${cleanCurrentDir}（当前目录）` });
  }
  for (const rawDir of vaultDirs) {
    const clean = rawDir.trim().replace(/^\/+|\/+$/g, '');
    if (!clean || seenKeys.has(normDirKey(clean))) continue;
    seenKeys.add(normDirKey(clean));
    folderOptions.push({ id: clean, label: clean });
  }
  const effectiveTargetDir = (useCustomDir ? customDir : projectId).trim();

  const checkGitignore = useCallback(() => {
    setCheckingGitignore(true);
    setGitignoreCheckError(null);
    setGitignoreStatus(null);
    void coreClient
      .getGitignoreStatus()
      .then((res) => {
        setGitignoreStatus(res);
      })
      .catch((err) => {
        setGitignoreStatus(null);
        setGitignoreCheckError(err instanceof Error ? err.message : '读取 .gitignore 状态失败');
      })
      .finally(() => setCheckingGitignore(false));
  }, []);

  useEffect(() => {
    if (!open) return;
    setTab(initialTab);
    const allOptions = [
      ...spaceOptions,
      ...(inboxOption ? [inboxOption] : []),
      ...folderOptions,
    ];
    const candidate = defaultProjectId?.trim().replace(/^\/+|\/+$/g, '') ?? '';
    const candidateKey = candidate ? normDirKey(candidate) : '';
    const matched = candidateKey
      ? allOptions.find((opt) => normDirKey(opt.id) === candidateKey)
      : undefined;
    const fallback = matched?.id ?? inboxOption?.id ?? allOptions[0]?.id ?? effectiveInboxDir;
    setUseCustomDir(false);
    setCustomDir('');
    setProjectId(fallback);
    setDoubaoError(null);
    setRecordError(null);
    setPermCheckError(null);
    setPermissions(null);
    setKeySavedMsg(null);
    permCheckAttemptedRef.current = false;
    providerTouchedRef.current = false;
    void onRefreshCaptureState();
    checkGitignore();
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [open, initialTab, defaultProjectId, effectiveInboxDir]);

  const runPermissionCheck = useCallback(() => {
    permCheckAttemptedRef.current = true;
    setCheckingPerms(true);
    setPermCheckError(null);
    void coreClient
      .checkCapturePermissions()
      .then((res) => {
        setPermissions(res);
      })
      .catch((err) => {
        setPermissions(null);
        setPermCheckError(err instanceof Error ? err.message : '权限检测失败');
      })
      .finally(() => setCheckingPerms(false));
  }, []);

  useEffect(() => {
    if (!open || tab !== 'record') return;
    if (!providerTouchedRef.current && recordingStatus?.asr_providers?.length) {
      const configured = recordingStatus.asr_providers.find((p) => p.configured);
      if (configured && configured.id !== provider) {
        setProvider(configured.id);
      }
    }
    if (!permCheckAttemptedRef.current && recordingStatus?.helper_available) {
      runPermissionCheck();
    }
  }, [open, tab, recordingStatus, provider, runPermissionCheck]);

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

  // Debounced live preview for Doubao / transcript cleaning (zero disk writes).
  useEffect(() => {
    if (!open || tab !== 'doubao') return;
    const target = effectiveTargetDir;
    if (!rawText.trim() || !target) {
      setPreview(null);
      setPreviewing(false);
      return;
    }

    let cancelled = false;
    setPreviewing(true);
    setDoubaoError(null);
    const timer = window.setTimeout(() => {
      void coreClient
        .previewTranscript({
          project_id: target,
          raw_text: rawText,
          title: title.trim() || null,
          apply_glossary: applyGlossary,
        })
        .then((res) => {
          if (!cancelled) setPreview(res);
        })
        .catch((err) => {
          if (!cancelled) {
            setPreview(null);
            setDoubaoError(err instanceof Error ? err.message : '预览清洗失败');
          }
        })
        .finally(() => {
          if (!cancelled) setPreviewing(false);
        });
    }, 180);

    return () => {
      cancelled = true;
      window.clearTimeout(timer);
    };
  }, [open, tab, effectiveTargetDir, rawText, title, applyGlossary]);

  const loadDroppedFile = useCallback(async (file: File) => {
    if (!/\.(txt|md|markdown)$/i.test(file.name)) {
      setDoubaoError('仅支持拖入 .txt 或 .md 转写稿文件');
      return;
    }
    try {
      const content = await file.text();
      setRawText(content);
      setDoubaoError(null);
      setTitle((cur) => cur || file.name.replace(/\.(txt|md|markdown)$/i, ''));
    } catch {
      setDoubaoError('读取文件失败');
    }
  }, []);

  const handleImportCommit = async () => {
    const target = effectiveTargetDir;
    if (!target) {
      setDoubaoError('请选择或输入目标 Vault 目录');
      return;
    }
    if (!rawText.trim()) {
      setDoubaoError('请粘贴或拖入转写文本');
      return;
    }
    setImporting(true);
    setDoubaoError(null);
    try {
      const res = await coreClient.importTranscript({
        project_id: target,
        raw_text: rawText,
        title: title.trim() || null,
        apply_glossary: applyGlossary,
      });
      setRawText('');
      setTitle('');
      setPreview(null);
      onImported(res);
      onClose();
    } catch (err) {
      setDoubaoError(err instanceof Error ? err.message : '导入失败');
    } finally {
      setImporting(false);
    }
  };

  const handleConfirmGitignore = async () => {
    setUpdatingGitignore(true);
    setRecordError(null);
    try {
      const next = await coreClient.ensureAudioGitignore(true);
      setGitignoreStatus(next);
      setGitignoreCheckError(null);
    } catch (err) {
      setRecordError(err instanceof Error ? err.message : '写入 .gitignore 失败');
    } finally {
      setUpdatingGitignore(false);
    }
  };

  const handleStartRecording = async () => {
    const target = effectiveTargetDir;
    if (!target) {
      setRecordError('请选择录音保存目录');
      return;
    }
    if (gitignoreStatus === null || gitignoreStatus.status === 'needs_confirmation') {
      setRecordError(
        gitignoreCheckError
          ? `无法确认 Vault .gitignore 状态：${gitignoreCheckError}`
          : gitignoreStatus === null
            ? '正在确认 Vault .gitignore 状态，请稍候或重试检测'
            : '请先点击上方「确认写入」将 *.m4a / *.wav 加入 Vault .gitignore，再开始录音',
      );
      return;
    }
    setStartingRec(true);
    setRecordError(null);
    try {
      let latestGitignore: GitignoreStatus;
      try {
        latestGitignore = await coreClient.getGitignoreStatus();
        setGitignoreStatus(latestGitignore);
        setGitignoreCheckError(null);
      } catch (err) {
        const msg = err instanceof Error ? err.message : '读取 .gitignore 状态失败';
        setGitignoreStatus(null);
        setGitignoreCheckError(msg);
        setRecordError(`无法确认 Vault .gitignore 状态：${msg}`);
        return;
      }
      if (latestGitignore.status === 'needs_confirmation') {
        setRecordError('请先点击上方「确认写入」将 *.m4a / *.wav 加入 Vault .gitignore，再开始录音');
        return;
      }
      const session = await coreClient.startRecording(target, mode);
      onRecordingStarted(session);
      await onRefreshCaptureState();
      onClose();
    } catch (err) {
      setRecordError(err instanceof Error ? err.message : '启动录音失败');
    } finally {
      setStartingRec(false);
    }
  };

  const handleRetryJob = async (jobId: string) => {
    setRetryingJobId(jobId);
    setRecordError(null);
    try {
      await coreClient.retryCaptureJob(jobId, provider);
      await onRefreshCaptureState();
    } catch (err) {
      setRecordError(err instanceof Error ? err.message : '重试转写失败');
    } finally {
      setRetryingJobId(null);
    }
  };

  const handleSaveApiKey = async () => {
    if (!apiKeyInput.trim()) {
      setRecordError('请填写 API Key');
      return;
    }
    setSavingKey(true);
    setRecordError(null);
    setKeySavedMsg(null);
    try {
      await coreClient.setAsrSecret(
        provider,
        apiKeyInput.trim(),
        appIdInput.trim() || undefined,
        provider === 'openai_whisper' ? baseUrlInput.trim() || undefined : undefined,
      );
      setApiKeyInput('');
      setAppIdInput('');
      setBaseUrlInput('');
      setShowKeyForm(false);
      setKeySavedMsg('已安全保存至宿主凭据存储（不写入 Vault）');
      await onRefreshCaptureState();
    } catch (err) {
      setRecordError(err instanceof Error ? err.message : '保存 API Key 失败');
    } finally {
      setSavingKey(false);
    }
  };

  if (!open) return null;

  const micDenied = permissions?.mic === 'denied';
  const sysDenied = permissions?.system_audio === 'denied';
  const hasPermissionWarning = micDenied || sysDenied;
  const activeProviders = recordingStatus?.asr_providers ?? [
    { id: 'gemini', label: 'Google Gemini 音频', configured: false },
    { id: 'openai_whisper', label: 'OpenAI / Groq Whisper', configured: false },
    { id: 'volcengine', label: '火山引擎 / 豆包直传', configured: false },
  ];

  return (
    <div
      className="knote-modal-backdrop"
      data-testid="capture-modal"
      role="dialog"
      aria-modal="true"
      aria-label="录音与豆包转写导入"
      onMouseDown={(e) => {
        if (e.target === e.currentTarget) onClose();
      }}
    >
      <div className="knote-modal-card knote-capture-card">
        <div className="knote-modal-header">
          <div className="knote-segmented" role="tablist" aria-label="采集模式">
            <button
              type="button"
              role="tab"
              aria-selected={tab === 'doubao'}
              data-testid="capture-tab-doubao"
              className={`knote-seg-btn${tab === 'doubao' ? ' is-active' : ''}`}
              onClick={() => setTab('doubao')}
            >
              <Sparkles size={13} />
              <span>导入豆包/转写稿</span>
            </button>
            <button
              type="button"
              role="tab"
              aria-selected={tab === 'record'}
              data-testid="capture-tab-record"
              className={`knote-seg-btn${tab === 'record' ? ' is-active' : ''}`}
              onClick={() => setTab('record')}
            >
              <Mic size={13} />
              <span>一键录音</span>
            </button>
          </div>
          <button
            type="button"
            className="knote-btn knote-btn-icon"
            aria-label="关闭采集面板"
            onClick={onClose}
          >
            <X size={15} />
          </button>
        </div>

        <div className="knote-modal-body knote-capture-body">
          {/* Shared Target Directory Row (★ Special Folders → Inbox fallback → Current/Any Vault dir) */}
          <div className="knote-field-row">
            <label className="knote-field">
              <span className="knote-field-label">保存目标目录</span>
              <select
                className="knote-input"
                data-testid="capture-project-select"
                value={useCustomDir ? CUSTOM_DIR_SENTINEL : projectId}
                onChange={(e) => {
                  const next = e.target.value;
                  if (next === CUSTOM_DIR_SENTINEL) {
                    setUseCustomDir(true);
                  } else {
                    setUseCustomDir(false);
                    setProjectId(next);
                  }
                }}
              >
                {spaceOptions.length > 0 && (
                  <optgroup label="★ 沉淀空间">
                    {spaceOptions.map((opt) => (
                      <option key={opt.id} value={opt.id}>
                        {opt.label}
                      </option>
                    ))}
                  </optgroup>
                )}
                {inboxOption && (
                  <optgroup label="收件箱（默认兜底）">
                    <option value={inboxOption.id}>{inboxOption.label}</option>
                  </optgroup>
                )}
                <optgroup label="当前目录 / 其他 Vault 目录">
                  {folderOptions.map((opt) => (
                    <option key={opt.id} value={opt.id}>
                      {opt.label}
                    </option>
                  ))}
                  <option value={CUSTOM_DIR_SENTINEL}>手动输入其他 Vault 目录…</option>
                </optgroup>
              </select>
              {useCustomDir && (
                <input
                  type="text"
                  className="knote-input"
                  data-testid="capture-project-input"
                  placeholder="例如：会议记录/2026"
                  value={customDir}
                  style={{ marginTop: 6 }}
                  onChange={(e) => setCustomDir(e.target.value)}
                />
              )}
            </label>

            {tab === 'doubao' && (
              <label className="knote-field">
                <span className="knote-field-label">笔记标题（可选，默认自动提取）</span>
                <input
                  type="text"
                  className="knote-input"
                  data-testid="capture-title-input"
                  placeholder="例如：架构评审与发布同步"
                  value={title}
                  onChange={(e) => setTitle(e.target.value)}
                />
              </label>
            )}
          </div>

          {tab === 'doubao' ? (
            <>
              {/* Drop zone + raw paste textarea */}
              <div
                className={`knote-capture-dropzone${dragOver ? ' is-drag' : ''}`}
                onDragOver={(e) => {
                  e.preventDefault();
                  setDragOver(true);
                }}
                onDragLeave={() => setDragOver(false)}
                onDrop={(e) => {
                  e.preventDefault();
                  setDragOver(false);
                  const file = e.dataTransfer.files?.[0];
                  if (file) void loadDroppedFile(file);
                }}
              >
                <div className="knote-capture-drop-head">
                  <span className="knote-field-label" style={{ display: 'inline-flex', alignItems: 'center', gap: 6 }}>
                    <FileText size={13} />
                    粘贴豆包 / 元宝转写稿，或拖入 .txt / .md
                  </span>
                  <div style={{ display: 'flex', alignItems: 'center', gap: 8 }}>
                    <input
                      ref={fileInputRef}
                      type="file"
                      accept=".txt,.md,.markdown,text/plain,text/markdown"
                      data-testid="capture-file-input"
                      style={{ display: 'none' }}
                      onChange={(e) => {
                        const file = e.target.files?.[0];
                        if (file) void loadDroppedFile(file);
                        e.target.value = '';
                      }}
                    />
                    <button
                      type="button"
                      className="knote-btn knote-btn-surface"
                      style={{ padding: '4px 9px', fontSize: 11.5 }}
                      onClick={() => fileInputRef.current?.click()}
                    >
                      <Upload size={12} />
                      选择文件
                    </button>
                  </div>
                </div>
                <textarea
                  className="knote-capture-textarea"
                  data-testid="capture-raw-textarea"
                  placeholder={'00:00\n今天我们核对星辰平台的网关域名切换方案。\n\n项目负责人  00:12\n今天我们核对星辰平台的网关域名切换方案。'}
                  value={rawText}
                  onChange={(e) => setRawText(e.target.value)}
                />
              </div>

              <div className="knote-capture-options-row">
                <label className="knote-capture-check">
                  <input
                    type="checkbox"
                    checked={applyGlossary}
                    onChange={(e) => setApplyGlossary(e.target.checked)}
                  />
                  <span>自动应用项目术语纠偏表（.agent-kb/glossary.yaml）</span>
                </label>
                <span className="knote-capture-cache-note">
                  原始粘贴仅本地缓存 7 天，Vault 内只存 1 份干净 Markdown
                </span>
              </div>

              {/* Live before/after cleaned preview */}
              {(previewing || preview) && (
                <div className="knote-capture-preview" data-testid="capture-preview">
                  <div className="knote-capture-preview-head">
                    <div className="knote-capture-preview-top">
                      <span className="knote-capture-preview-title">
                        {previewing ? '正在清洗预览…' : '清洗结果预览'}
                      </span>
                      {preview && (
                        <span
                          className="knote-pill"
                          data-testid="capture-target-path"
                          style={{ maxWidth: 320, overflow: 'hidden', textOverflow: 'ellipsis' }}
                        >
                          {preview.target_rel_path}
                        </span>
                      )}
                    </div>
                    {preview && (preview.removed_duplicates > 0 || preview.glossary_hints.length > 0) && (
                      <div className="knote-capture-preview-pills">
                        {preview.removed_duplicates > 0 && (
                          <span className="knote-pill knote-pill-ok" data-testid="capture-dedup-badge">
                            已去重 {preview.removed_duplicates} 段
                          </span>
                        )}
                        {preview.glossary_hints.map((h) => (
                          <span
                            key={`${h.canonical}-${h.matched_alias}`}
                            className="knote-pill knote-capture-hint-pill"
                            data-testid={`capture-hint-${h.matched_alias}`}
                          >
                            {h.matched_alias} → {h.canonical} (×{h.occurrences})
                          </span>
                        ))}
                      </div>
                    )}
                  </div>
                  {preview && (
                    <pre className="knote-capture-preview-pre" data-testid="capture-preview-body">
                      {preview.cleaned_markdown}
                    </pre>
                  )}
                </div>
              )}

              {doubaoError && (
                <div className="knote-form-feedback is-err" role="alert" data-testid="capture-doubao-error">
                  {doubaoError}
                </div>
              )}
            </>
          ) : (
            <>
              {/* .gitignore Guard Card */}
              {gitignoreCheckError && (
                <div className="knote-capture-perm-card" data-testid="gitignore-check-error">
                  <div style={{ display: 'flex', alignItems: 'center', justifyContent: 'space-between', gap: 8 }}>
                    <span style={{ display: 'inline-flex', alignItems: 'center', gap: 6, fontSize: 12.5, fontWeight: 600 }}>
                      <AlertTriangle size={14} style={{ color: 'var(--semantic-orange)' }} />
                      <span>无法确认 .gitignore 状态：{gitignoreCheckError}</span>
                    </span>
                    <button
                      type="button"
                      className="knote-btn knote-btn-surface"
                      data-testid="recheck-gitignore-btn"
                      disabled={checkingGitignore}
                      onClick={checkGitignore}
                    >
                      <RefreshCw size={12} />
                      {checkingGitignore ? '检测中…' : '重试检测'}
                    </button>
                  </div>
                </div>
              )}
              {gitignoreStatus?.status === 'needs_confirmation' && (
                <div className="knote-capture-guard-card" data-testid="gitignore-confirm-banner">
                  <div style={{ display: 'flex', alignItems: 'flex-start', gap: 8, minWidth: 0 }}>
                    <AlertTriangle size={15} style={{ color: 'var(--semantic-orange)', flexShrink: 0, marginTop: 2 }} />
                    <div style={{ minWidth: 0 }}>
                      <div style={{ fontSize: 12.5, fontWeight: 600, color: 'var(--text-primary)' }}>
                        保护 Git 仓库：忽略本地录音大文件
                      </div>
                      <div style={{ fontSize: 11.5, color: 'var(--text-secondary)', marginTop: 2 }}>
                        当前 <code>.gitignore</code> 缺少 {gitignoreStatus.missing_patterns.join('、')}。音频保留在项目目录联动播放，但不推送到 GitHub。
                      </div>
                    </div>
                  </div>
                  <button
                    type="button"
                    className="knote-btn knote-btn-surface"
                    data-testid="gitignore-confirm-btn"
                    disabled={updatingGitignore}
                    onClick={() => void handleConfirmGitignore()}
                  >
                    {updatingGitignore ? '写入中…' : '确认写入'}
                  </button>
                </div>
              )}
              {(gitignoreStatus?.status === 'already_ignored' || gitignoreStatus?.status === 'updated') && (
                <div className="knote-capture-status-line">
                  <ShieldCheck size={13} style={{ color: 'var(--semantic-green)' }} />
                  <span>音频文件（*.m4a / *.wav）已受 Vault .gitignore 保护，不会推入 Git 远端。</span>
                </div>
              )}

              {/* Permission check error (no auto-retry loop) */}
              {permCheckError && (
                <div className="knote-capture-perm-card" data-testid="permission-check-error">
                  <div style={{ display: 'flex', alignItems: 'center', justifyContent: 'space-between', gap: 8 }}>
                    <span style={{ display: 'inline-flex', alignItems: 'center', gap: 6, fontSize: 12.5, fontWeight: 600 }}>
                      <AlertTriangle size={14} style={{ color: 'var(--semantic-orange)' }} />
                      <span>无法完成权限检测：{permCheckError}</span>
                    </span>
                    <button
                      type="button"
                      className="knote-btn knote-btn-surface"
                      data-testid="recheck-permissions-btn"
                      disabled={checkingPerms}
                      onClick={runPermissionCheck}
                    >
                      <RefreshCw size={12} />
                      重新检查权限
                    </button>
                  </div>
                </div>
              )}

              {/* TCC Permission Guidance Card */}
              {hasPermissionWarning && (
                <div className="knote-capture-perm-card" data-testid="permission-guidance-card">
                  <div style={{ display: 'flex', alignItems: 'center', gap: 7, fontWeight: 600, fontSize: 12.5 }}>
                    <AlertTriangle size={14} style={{ color: 'var(--semantic-red)' }} />
                    <span>需要授予 macOS 录音权限</span>
                  </div>
                  <div style={{ fontSize: 12, color: 'var(--text-secondary)', lineHeight: 1.5 }}>
                    {micDenied && <div>• 麦克风权限被拒绝（mic_denied），无法录制左轨「我」。</div>}
                    {sysDenied && <div>• 系统音频采集权限被拒绝（system_audio_denied），无法录制右轨「对方」。</div>}
                  </div>
                  <div style={{ display: 'flex', gap: 8, flexWrap: 'wrap' }}>
                    {micDenied && isTauriRuntime() && (
                      <button
                        type="button"
                        className="knote-btn knote-btn-surface"
                        onClick={() => void coreClient.openPrivacySettings('mic')}
                      >
                        <ExternalLink size={12} />
                        打开麦克风设置
                      </button>
                    )}
                    {sysDenied && isTauriRuntime() && (
                      <button
                        type="button"
                        className="knote-btn knote-btn-surface"
                        onClick={() => void coreClient.openPrivacySettings('system_audio')}
                      >
                        <ExternalLink size={12} />
                        打开系统音频设置
                      </button>
                    )}
                    <button
                      type="button"
                      className="knote-btn knote-btn-surface"
                      disabled={checkingPerms}
                      onClick={runPermissionCheck}
                    >
                      <RefreshCw size={12} />
                      重新检查
                    </button>
                  </div>
                </div>
              )}

              {/* Recording Mode Segmented Picker */}
              <div className="knote-field">
                <span className="knote-field-label">采集轨道（左声道 L = 我，右声道 R = 对方）</span>
                <div className="knote-segmented is-full" role="radiogroup" aria-label="录音模式">
                  {([
                    { id: 'both', label: '双轨 (我 + 对方)' },
                    { id: 'mic', label: '仅麦克风' },
                    { id: 'system', label: '仅系统会议音' },
                  ] as const).map((item) => (
                    <button
                      key={item.id}
                      type="button"
                      role="radio"
                      aria-checked={mode === item.id}
                      data-testid={`capture-mode-${item.id}`}
                      className={`knote-seg-btn${mode === item.id ? ' is-active' : ''}`}
                      onClick={() => setMode(item.id)}
                    >
                      {item.label}
                    </button>
                  ))}
                </div>
              </div>

              {/* BYOK ASR Provider Selector */}
              <div className="knote-field">
                <div style={{ display: 'flex', alignItems: 'center', justifyContent: 'space-between' }}>
                  <span className="knote-field-label">转写引擎（纯 API Key 直传，无需 TOS 对象存储）</span>
                  <button
                    type="button"
                    className="knote-btn knote-btn-surface"
                    data-testid="asr-config-key-btn"
                    style={{ padding: '3px 9px', fontSize: 11.5 }}
                    onClick={() => setShowKeyForm((prev) => !prev)}
                  >
                    <KeyRound size={11.5} />
                    {showKeyForm ? '收起配置' : '配置 Key'}
                  </button>
                </div>

                <div className="knote-asr-grid">
                  {activeProviders.map((p) => (
                    <button
                      key={p.id}
                      type="button"
                      data-testid={`asr-provider-${p.id}`}
                      className={`knote-asr-card${provider === p.id ? ' is-selected' : ''}`}
                      onClick={() => {
                        providerTouchedRef.current = true;
                        setProvider(p.id);
                      }}
                    >
                      <span className="knote-asr-name">{p.label}</span>
                      <span className={`knote-mini-badge${p.configured ? ' is-ok' : ''}`}>
                        {p.configured ? '已配置' : '未填 Key'}
                      </span>
                    </button>
                  ))}
                </div>

                {showKeyForm && (
                  <div className="knote-asr-key-form">
                    <input
                      type="password"
                      className="knote-input"
                      data-testid="asr-api-key-input"
                      placeholder={`填写 ${provider} API Key（仅存宿主 Keychain）`}
                      value={apiKeyInput}
                      onChange={(e) => setApiKeyInput(e.target.value)}
                    />
                    {provider === 'openai_whisper' && (
                      <input
                        type="text"
                        className="knote-input"
                        data-testid="asr-base-url-input"
                        placeholder="Base URL（可选，默认 api.openai.com/v1）"
                        value={baseUrlInput}
                        onChange={(e) => setBaseUrlInput(e.target.value)}
                      />
                    )}
                    {provider === 'volcengine' && (
                      <input
                        type="text"
                        className="knote-input"
                        data-testid="asr-app-id-input"
                        placeholder="火山引擎 App ID（可选）"
                        value={appIdInput}
                        onChange={(e) => setAppIdInput(e.target.value)}
                      />
                    )}
                    <button
                      type="button"
                      className="knote-btn knote-btn-primary"
                      data-testid="asr-save-key-btn"
                      disabled={savingKey}
                      onClick={() => void handleSaveApiKey()}
                    >
                      {savingKey ? '保存中…' : '保存'}
                    </button>
                  </div>
                )}

                {keySavedMsg && (
                  <div className="knote-form-feedback is-ok" style={{ marginTop: 4 }}>
                    {keySavedMsg}
                  </div>
                )}
              </div>

              {/* Recent Capture Jobs */}
              {jobs.length > 0 && (
                <div className="knote-field">
                  <span className="knote-field-label">近期转写任务</span>
                  <div className="knote-jobs-list">
                    {jobs.slice(0, 4).map((job) => (
                      <div key={job.id} className="knote-job-row">
                        <div style={{ minWidth: 0, flex: 1 }}>
                          <div className="knote-ellipsis" style={{ fontSize: 12.5, fontWeight: 550 }}>
                            {job.audio_rel_path.split('/').pop()}
                          </div>
                          {job.last_error && (
                            <div className="knote-ellipsis" style={{ fontSize: 11, color: 'var(--semantic-red)' }}>
                              {job.last_error}
                            </div>
                          )}
                        </div>
                        {job.status === 'completed' && job.transcript_path && (
                          <button
                            type="button"
                            className="knote-btn knote-btn-surface"
                            data-testid={`capture-job-open-${job.id}`}
                            style={{ padding: '4px 9px', fontSize: 11.5 }}
                            onClick={() => {
                              onOpenNote(job.transcript_path!);
                              onClose();
                            }}
                          >
                            <CheckCircle2 size={12} style={{ color: 'var(--semantic-green)' }} />
                            打开稿件
                          </button>
                        )}
                        {job.status === 'failed' && (
                          <button
                            type="button"
                            className="knote-btn knote-btn-surface"
                            data-testid={`capture-job-retry-${job.id}`}
                            style={{ padding: '4px 9px', fontSize: 11.5 }}
                            disabled={retryingJobId === job.id}
                            onClick={() => void handleRetryJob(job.id)}
                          >
                            <RefreshCw size={12} />
                            {retryingJobId === job.id ? '重试中…' : '重试转写'}
                          </button>
                        )}
                        {(job.status === 'pending' || job.status === 'running') && (
                          <span className="knote-pill">转写中…</span>
                        )}
                      </div>
                    ))}
                  </div>
                </div>
              )}

              {recordError && (
                <div className="knote-form-feedback is-err" role="alert" data-testid="capture-record-error">
                  {recordError}
                </div>
              )}
            </>
          )}
        </div>

        <div className="knote-modal-footer">
          <button
            type="button"
            className="knote-btn knote-btn-surface"
            onClick={onClose}
          >
            取消
          </button>
          {tab === 'doubao' ? (
            <button
              type="button"
              className="knote-btn knote-btn-primary"
              data-testid="capture-import-confirm-btn"
              disabled={importing || !rawText.trim() || !effectiveTargetDir}
              onClick={() => void handleImportCommit()}
            >
              {importing ? '导入中…' : '确认保存干净 Markdown'}
            </button>
          ) : recordingState === 'recording' ? (
            <button
              type="button"
              className="knote-btn knote-rec-stop-action"
              data-testid="capture-stop-recording-btn"
              onClick={() => {
                void onStopRecording(provider);
                onClose();
              }}
            >
              <Square size={12} fill="currentColor" />
              <span>停止并转写</span>
            </button>
          ) : (
            <button
              type="button"
              className="knote-btn knote-rec-start-action"
              data-testid="capture-start-recording-btn"
              disabled={
                startingRec ||
                !recordingStatus?.helper_available ||
                !effectiveTargetDir ||
                gitignoreStatus === null ||
                gitignoreStatus.status === 'needs_confirmation'
              }
              onClick={() => void handleStartRecording()}
            >
              <Mic size={13} />
              <span>
                {startingRec
                  ? '启动中…'
                  : recordingStatus?.helper_available === false
                    ? '未检测到采集侧车'
                    : gitignoreCheckError
                      ? '请先重试 .gitignore 检测'
                      : gitignoreStatus === null
                        ? '检测 .gitignore 中…'
                        : gitignoreStatus.status === 'needs_confirmation'
                          ? '请先确认 .gitignore'
                          : '开始双轨录音'}
              </span>
            </button>
          )}
        </div>
      </div>
    </div>
  );
}
