import { useEffect, useRef, useState } from 'react';
import {
  FolderGit2,
  FolderOpen,
  HardDrive,
  Plus,
  Shield,
  ShieldCheck,
  Sparkles,
  Trash2,
  X,
} from 'lucide-react';
import {
  coreClient,
  isTauriRuntime,
  type BindRepoReq,
  type ProjectManifest,
  type RepoManifest,
  type UpsertSpaceReq,
} from '../lib/coreClient';

interface SpaceSettingsSheetProps {
  open: boolean;
  space: ProjectManifest | null;
  targetFolder: { path: string; name: string } | null;
  onClose: () => void;
  onSaveSpaceMeta: (req: UpsertSpaceReq) => Promise<ProjectManifest>;
  onBindRepo: (req: BindRepoReq) => Promise<ProjectManifest>;
  onUnbindRepo: (spaceId: string, repoId: string) => Promise<ProjectManifest>;
  onSetEmbeddedCodeDir: (
    spaceId: string,
    relDir: string,
    enabled: boolean,
  ) => Promise<ProjectManifest>;
}

function repoBaseName(repoPath: string): string {
  const parts = repoPath.replace(/\/+$/, '').split('/');
  return parts[parts.length - 1] || repoPath;
}

function parseFocusPaths(raw: string): string[] {
  return raw
    .split(',')
    .map((s) => s.trim())
    .filter(Boolean);
}

function RepoRow({
  spaceId,
  repo,
  busy,
  onToggleEgress,
  onSaveDetails,
  onRemove,
}: {
  spaceId: string;
  repo: RepoManifest;
  busy: boolean;
  onToggleEgress: (nextAllow: boolean) => Promise<void>;
  onSaveDetails: (label: string, focusPaths: string[]) => Promise<void>;
  onRemove: () => Promise<void>;
}) {
  const [label, setLabel] = useState(repo.label ?? '');
  const [focusRaw, setFocusRaw] = useState((repo.focus_paths ?? []).join(', '));
  const [editing, setEditing] = useState(false);

  useEffect(() => {
    setLabel(repo.label ?? '');
    setFocusRaw((repo.focus_paths ?? []).join(', '));
  }, [repo.label, repo.focus_paths]);

  const isEmbedded = repo.kind === 'embedded';
  const typeLabel =
    repo.repo_status === 'connected'
      ? 'Git'
      : repo.repo_status === 'directory_connected'
        ? '目录'
        : '失效';

  return (
    <div
      className="knote-space-repo-row"
      data-testid={`sheet-repo-row-${repo.id}`}
      data-space-id={spaceId}
    >
      <div className="knote-space-repo-head">
        <div className="knote-space-repo-title-wrap">
          {isEmbedded ? (
            <HardDrive size={14} strokeWidth={1.85} style={{ color: 'var(--accent)', flexShrink: 0 }} />
          ) : (
            <FolderGit2 size={14} strokeWidth={1.85} style={{ color: 'var(--accent)', flexShrink: 0 }} />
          )}
          <span className="knote-ellipsis" style={{ fontWeight: 560, fontSize: 13 }}>
            {repo.label || repoBaseName(repo.path)}
          </span>
          <span className={`knote-repo-tag ${isEmbedded ? 'is-embedded' : 'is-external'}`}>
            {isEmbedded ? '本地内置' : '外部只读'}
          </span>
          <span
            className={`knote-repo-tag ${
              repo.repo_status === 'missing' ? 'is-warn' : 'is-muted'
            }`}
          >
            {typeLabel}
          </span>
          {repo.auto_detected && (
            <span className="knote-repo-tag is-subtle" title="自动发现的内置 .git 子仓">
              自动识别
            </span>
          )}
        </div>

        <div style={{ display: 'flex', alignItems: 'center', gap: 6, flexShrink: 0 }}>
          <button
            type="button"
            className="knote-btn knote-btn-surface"
            style={{ padding: '2px 8px', fontSize: 11.5 }}
            onClick={() => setEditing((prev) => !prev)}
          >
            {editing ? '收起' : '编辑'}
          </button>
          <button
            type="button"
            className="knote-btn knote-btn-icon"
            title={isEmbedded && repo.auto_detected ? '忽略该内置代码仓' : '移除关联'}
            aria-label={isEmbedded && repo.auto_detected ? '忽略该内置代码仓' : '移除关联'}
            data-testid={`sheet-repo-remove-${repo.id}`}
            disabled={busy}
            onClick={() => void onRemove()}
          >
            <Trash2 size={13.5} style={{ color: 'var(--semantic-red)' }} />
          </button>
        </div>
      </div>

      <div className="knote-rail-path-muted knote-ellipsis" title={repo.path}>
        {repo.path}
      </div>

      <div className="knote-space-repo-egress">
        <div style={{ display: 'inline-flex', alignItems: 'center', gap: 6, fontSize: 12, color: 'var(--text-secondary)' }}>
          {repo.allow_source_egress ? (
            <ShieldCheck size={13} style={{ color: 'var(--semantic-green)' }} />
          ) : (
            <Shield size={13} style={{ color: 'var(--text-tertiary)' }} />
          )}
          <span>源码出站（{repo.allow_source_egress ? '允许源码与 Diff' : '仅元数据 metadata_only'}）</span>
        </div>
        <button
          type="button"
          role="switch"
          aria-checked={repo.allow_source_egress}
          data-testid={`sheet-repo-egress-${repo.id}`}
          disabled={busy}
          className={`knote-ios-switch${repo.allow_source_egress ? ' is-on' : ''}`}
          onClick={() => void onToggleEgress(!repo.allow_source_egress)}
        >
          <span className="knote-ios-switch-thumb" />
        </button>
      </div>

      {editing && (
        <div className="knote-space-repo-edit">
          <div className="knote-field-row">
            <label className="knote-field">
              <span className="knote-field-label">显示标签</span>
              <input
                type="text"
                className="knote-input"
                placeholder="默认取目录名"
                value={label}
                onChange={(e) => setLabel(e.target.value)}
              />
            </label>
            <label className="knote-field">
              <span className="knote-field-label">重点路径 focus_paths（逗号分隔，引导元数据）</span>
              <input
                type="text"
                className="knote-input"
                style={{ fontFamily: 'var(--font-mono)', fontSize: 12 }}
                placeholder="src/pages, README.md"
                value={focusRaw}
                onChange={(e) => setFocusRaw(e.target.value)}
              />
            </label>
          </div>
          <div style={{ display: 'flex', justifyContent: 'flex-end', marginTop: 6 }}>
            <button
              type="button"
              className="knote-btn knote-btn-primary"
              style={{ padding: '4px 12px', fontSize: 12 }}
              disabled={busy}
              onClick={() => {
                void onSaveDetails(label.trim(), parseFocusPaths(focusRaw)).then(() => {
                  setEditing(false);
                });
              }}
            >
              保存仓配置
            </button>
          </div>
        </div>
      )}
    </div>
  );
}

export function SpaceSettingsSheet({
  open,
  space,
  targetFolder,
  onClose,
  onSaveSpaceMeta,
  onBindRepo,
  onUnbindRepo,
  onSetEmbeddedCodeDir,
}: SpaceSettingsSheetProps) {
  const [liveSpace, setLiveSpace] = useState<ProjectManifest | null>(space);
  const [displayName, setDisplayName] = useState('');
  const [wikiPage, setWikiPage] = useState('');
  const [sleepEnabled, setSleepEnabled] = useState(true);

  const [newRepoPath, setNewRepoPath] = useState('');
  const [newRepoLabel, setNewRepoLabel] = useState('');
  const [newRepoFocus, setNewRepoFocus] = useState('');
  const [newRepoEgress, setNewRepoEgress] = useState(false);

  const [busy, setBusy] = useState(false);
  const [picking, setPicking] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const [feedback, setFeedback] = useState<string | null>(null);

  const prevOpenDirRef = useRef<{ open: boolean; dir: string }>({ open: false, dir: '' });
  const currentTargetDir = space?.vault_dir ?? targetFolder?.path ?? '';

  useEffect(() => {
    if (!open) {
      prevOpenDirRef.current = { open: false, dir: '' };
      return;
    }
    setLiveSpace(space);
    const prev = prevOpenDirRef.current;
    const isNewSession = !prev.open || (currentTargetDir !== '' && prev.dir !== currentTargetDir);
    if (isNewSession) {
      setDisplayName(space?.display_name ?? targetFolder?.name ?? '');
      setWikiPage(space?.wiki_page ?? '');
      setSleepEnabled(space?.sleep_enabled ?? true);
      setNewRepoPath('');
      setNewRepoLabel('');
      setNewRepoFocus('');
      setNewRepoEgress(false);
      setError(null);
      setFeedback(null);
      prevOpenDirRef.current = { open: true, dir: currentTargetDir };
    }
  }, [open, space, targetFolder, currentTargetDir]);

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

  if (!open) return null;

  const vaultDir = liveSpace?.vault_dir ?? targetFolder?.path ?? '';
  const canConfigure = Boolean(vaultDir);

  const ensureSpace = async (): Promise<ProjectManifest> => {
    if (liveSpace) return liveSpace;
    if (!vaultDir) {
      throw new Error('请先在左侧文件树右键一个文件夹选择「关联代码仓…」');
    }
    const created = await onSaveSpaceMeta({
      vault_dir: vaultDir,
      display_name: displayName.trim() || targetFolder?.name || vaultDir,
      sleep_enabled: sleepEnabled,
      wiki_page: wikiPage.trim(),
    });
    setLiveSpace(created);
    return created;
  };

  const handleSaveMeta = async () => {
    if (!vaultDir) return;
    setBusy(true);
    setError(null);
    setFeedback(null);
    try {
      const saved = await onSaveSpaceMeta({
        space_id: liveSpace?.id ?? null,
        vault_dir: vaultDir,
        display_name: displayName.trim() || targetFolder?.name || vaultDir,
        sleep_enabled: sleepEnabled,
        wiki_page: wikiPage.trim(),
      });
      setLiveSpace(saved);
      setFeedback('空间设置已保存');
    } catch (err) {
      setError(err instanceof Error ? err.message : '保存空间设置失败');
    } finally {
      setBusy(false);
    }
  };

  const handlePickFolder = async () => {
    setPicking(true);
    setError(null);
    try {
      const picked = await coreClient.pickRepoFolder();
      if (picked) setNewRepoPath(picked);
    } catch (err) {
      setError(err instanceof Error ? err.message : '打开系统文件夹选择器失败');
    } finally {
      setPicking(false);
    }
  };

  const handleAddExternalRepo = async () => {
    const cleanPath = newRepoPath.trim();
    if (!cleanPath) {
      setError('请输入外部代码仓或代码目录的绝对路径');
      return;
    }
    setBusy(true);
    setError(null);
    setFeedback(null);
    try {
      const ensured = await ensureSpace();
      const updated = await onBindRepo({
        space_id: ensured.id,
        kind: 'external',
        path: cleanPath,
        label: newRepoLabel.trim() || null,
        allow_source_egress: newRepoEgress,
        focus_paths: parseFocusPaths(newRepoFocus),
      });
      setLiveSpace(updated);
      setNewRepoPath('');
      setNewRepoLabel('');
      setNewRepoFocus('');
      setNewRepoEgress(false);
      setFeedback('已关联代码仓');
    } catch (err) {
      setError(err instanceof Error ? err.message : '关联代码仓失败');
    } finally {
      setBusy(false);
    }
  };

  return (
    <div
      className="knote-modal-backdrop"
      data-testid="space-settings-sheet"
      role="dialog"
      aria-modal="true"
      aria-label="沉淀空间与代码仓设置"
      onMouseDown={(e) => {
        if (e.target === e.currentTarget) onClose();
      }}
    >
      <div className="knote-modal-card knote-space-sheet-card">
        <div className="knote-modal-header">
          <div style={{ display: 'flex', alignItems: 'center', gap: 8, minWidth: 0 }}>
            <Sparkles size={17} strokeWidth={1.9} style={{ color: 'var(--accent)', flexShrink: 0 }} />
            <h2 className="knote-modal-title knote-ellipsis">
              {liveSpace ? `沉淀空间：${liveSpace.display_name}` : `关联代码仓：${targetFolder?.name ?? ''}`}
            </h2>
          </div>
          <button
            type="button"
            className="knote-btn knote-btn-icon"
            aria-label="关闭"
            onClick={onClose}
          >
            <X size={15} />
          </button>
        </div>

        <div className="knote-modal-body" style={{ gap: 11, padding: '14px 18px' }}>
          {!canConfigure ? (
            <div className="knote-rail-empty">
              请在左侧文件树中右键任意文件夹，选择「关联代码仓…」直接绑定到该文件夹。
            </div>
          ) : (
            <>
              <div className="knote-space-dir-pill" data-testid="sheet-bound-dir">
                <span style={{ color: 'var(--text-tertiary)', fontSize: 11.5 }}>绑定目录</span>
                <code className="knote-ellipsis" style={{ fontSize: 12 }}>
                  {vaultDir}
                </code>
              </div>

              {/* Space metadata */}
              <div className="knote-field-row">
                <label className="knote-field">
                  <span className="knote-field-label">显示名称</span>
                  <input
                    type="text"
                    className="knote-input"
                    data-testid="space-display-name-input"
                    value={displayName}
                    onChange={(e) => setDisplayName(e.target.value)}
                  />
                </label>
                <label className="knote-field">
                  <span className="knote-field-label">关联 Wiki 沉淀页（可选）</span>
                  <input
                    type="text"
                    className="knote-input"
                    style={{ fontFamily: 'var(--font-mono)', fontSize: 12 }}
                    data-testid="space-wiki-page-input"
                    placeholder="wiki/projects/..."
                    value={wikiPage}
                    onChange={(e) => setWikiPage(e.target.value)}
                  />
                </label>
              </div>

              <div className="knote-switch-card" style={{ padding: '8px 12px' }}>
                <div>
                  <div className="knote-switch-title" style={{ fontSize: 12.5 }}>
                    参与夜间睡眠巩固
                  </div>
                  <div className="knote-switch-desc">
                    关闭后保留沉淀空间与代码仓关联，但睡眠任务跳过该目录。
                  </div>
                </div>
                <div style={{ display: 'flex', alignItems: 'center', gap: 10 }}>
                  <button
                    type="button"
                    role="switch"
                    aria-checked={sleepEnabled}
                    data-testid="sheet-sleep-toggle"
                    className={`knote-ios-switch${sleepEnabled ? ' is-on' : ''}`}
                    onClick={() => setSleepEnabled((prev) => !prev)}
                  >
                    <span className="knote-ios-switch-thumb" />
                  </button>
                  <button
                    type="button"
                    className="knote-btn knote-btn-surface"
                    data-testid="space-meta-save-btn"
                    style={{ fontSize: 12, padding: '4px 10px' }}
                    disabled={busy}
                    onClick={() => void handleSaveMeta()}
                  >
                    保存元数据
                  </button>
                </div>
              </div>

              {/* 0..N bound external + auto-detected embedded repos */}
              <div className="knote-space-section">
                <div className="knote-space-section-head">
                  <span>已关联代码仓（{liveSpace?.repos.length ?? 0}）</span>
                  <span style={{ fontSize: 11, color: 'var(--text-tertiary)' }}>
                    支持 0..N 个外部仓/目录与自动发现的内置 .git 子仓
                  </span>
                </div>

                {!liveSpace || liveSpace.repos.length === 0 ? (
                  <div className="knote-space-empty-repos" data-testid="sheet-repos-empty">
                    当前暂无关联代码仓（纯文档沉淀空间同样有效）
                  </div>
                ) : (
                  <div className="knote-space-repo-list">
                    {liveSpace.repos.map((repo) => (
                      <RepoRow
                        key={`${repo.kind}-${repo.id}`}
                        spaceId={liveSpace.id}
                        repo={repo}
                        busy={busy}
                        onToggleEgress={async (nextAllow) => {
                          setBusy(true);
                          setError(null);
                          try {
                            const updated = await onBindRepo({
                              space_id: liveSpace.id,
                              repo_id: repo.id,
                              kind: repo.kind,
                              path: repo.path,
                              label: repo.label ?? null,
                              allow_source_egress: nextAllow,
                              focus_paths: repo.focus_paths ?? [],
                            });
                            setLiveSpace(updated);
                          } catch (err) {
                            setError(err instanceof Error ? err.message : '更新出站开关失败');
                          } finally {
                            setBusy(false);
                          }
                        }}
                        onSaveDetails={async (nextLabel, nextFocus) => {
                          setBusy(true);
                          setError(null);
                          try {
                            const updated = await onBindRepo({
                              space_id: liveSpace.id,
                              repo_id: repo.id,
                              kind: repo.kind,
                              path: repo.path,
                              label: nextLabel,
                              allow_source_egress: repo.allow_source_egress,
                              focus_paths: nextFocus,
                            });
                            setLiveSpace(updated);
                            setFeedback('已更新仓配置');
                          } catch (err) {
                            setError(err instanceof Error ? err.message : '更新仓配置失败');
                          } finally {
                            setBusy(false);
                          }
                        }}
                        onRemove={async () => {
                          setBusy(true);
                          setError(null);
                          try {
                            const updated =
                              repo.kind === 'embedded'
                                ? await onSetEmbeddedCodeDir(liveSpace.id, repo.path, false)
                                : await onUnbindRepo(liveSpace.id, repo.id);
                            setLiveSpace(updated);
                          } catch (err) {
                            setError(err instanceof Error ? err.message : '移除代码仓失败');
                          } finally {
                            setBusy(false);
                          }
                        }}
                      />
                    ))}
                  </div>
                )}
              </div>

              {/* Add new external repo or plain directory */}
              <div className="knote-space-add-box">
                <div className="knote-space-section-head">
                  <span>添加外部代码仓 / 代码目录（严格只读）</span>
                </div>
                <div style={{ display: 'flex', gap: 8 }}>
                  <input
                    type="text"
                    className="knote-input"
                    style={{ flex: 1, fontFamily: 'var(--font-mono)', fontSize: 12 }}
                    data-testid="sheet-new-repo-path-input"
                    placeholder="/Users/you/code/my-repo"
                    value={newRepoPath}
                    onChange={(e) => setNewRepoPath(e.target.value)}
                  />
                  {isTauriRuntime() && (
                    <button
                      type="button"
                      className="knote-btn knote-btn-surface"
                      data-testid="pick-repo-folder-btn"
                      disabled={picking || busy}
                      onClick={() => void handlePickFolder()}
                    >
                      <FolderOpen size={14} />
                      {picking ? '选择中…' : '选择文件夹'}
                    </button>
                  )}
                </div>
                <div className="knote-field-row" style={{ marginTop: 8 }}>
                  <input
                    type="text"
                    className="knote-input"
                    data-testid="sheet-new-repo-label-input"
                    placeholder="显示标签（可选）"
                    value={newRepoLabel}
                    onChange={(e) => setNewRepoLabel(e.target.value)}
                  />
                  <input
                    type="text"
                    className="knote-input"
                    style={{ fontFamily: 'var(--font-mono)', fontSize: 12 }}
                    data-testid="sheet-new-repo-focus-input"
                    placeholder="focus_paths 逗号分隔（可选）"
                    value={newRepoFocus}
                    onChange={(e) => setNewRepoFocus(e.target.value)}
                  />
                </div>
                <div
                  style={{
                    display: 'flex',
                    alignItems: 'center',
                    justifyContent: 'space-between',
                    marginTop: 10,
                    gap: 12,
                  }}
                >
                  <label
                    style={{
                      display: 'inline-flex',
                      alignItems: 'center',
                      gap: 8,
                      fontSize: 12,
                      color: 'var(--text-secondary)',
                    }}
                  >
                    <button
                      type="button"
                      role="switch"
                      aria-checked={newRepoEgress}
                      data-testid="sheet-new-repo-egress-toggle"
                      className={`knote-ios-switch${newRepoEgress ? ' is-on' : ''}`}
                      onClick={() => setNewRepoEgress((prev) => !prev)}
                    >
                      <span className="knote-ios-switch-thumb" />
                    </button>
                    <span>允许源码正文与 Diff 出站（默认关）</span>
                  </label>
                  <button
                    type="button"
                    className="knote-btn knote-btn-primary"
                    data-testid="sheet-add-repo-btn"
                    disabled={busy}
                    onClick={() => void handleAddExternalRepo()}
                  >
                    <Plus size={13.5} />
                    <span>添加关联</span>
                  </button>
                </div>
              </div>
            </>
          )}

          {error && (
            <div className="knote-form-feedback is-err" role="alert" data-testid="space-settings-error">
              {error}
            </div>
          )}
          {feedback && !error && (
            <div className="knote-form-feedback is-ok" role="status">
              {feedback}
            </div>
          )}
        </div>

        <div className="knote-modal-footer">
          <button type="button" className="knote-btn knote-btn-surface" onClick={onClose}>
            完成
          </button>
        </div>
      </div>
    </div>
  );
}
