import { useEffect, useState } from 'react';
import { FolderGit2, FolderOpen, Shield, ShieldCheck, X } from 'lucide-react';
import {
  coreClient,
  isTauriRuntime,
  type ProjectManifest,
  type UpsertProjectBindingReq,
} from '../lib/coreClient';

interface ProjectSettingsSheetProps {
  open: boolean;
  project: ProjectManifest | null;
  onClose: () => void;
  onSave: (req: UpsertProjectBindingReq) => Promise<void>;
}

export function ProjectSettingsSheet({
  open,
  project,
  onClose,
  onSave,
}: ProjectSettingsSheetProps) {
  const [projectId, setProjectId] = useState('');
  const [displayName, setDisplayName] = useState('');
  const [vaultDir, setVaultDir] = useState('');
  const [vaultDirTouched, setVaultDirTouched] = useState(false);
  const [repoPath, setRepoPath] = useState('');
  const [wikiPage, setWikiPage] = useState('');
  const [allowSourceEgress, setAllowSourceEgress] = useState(false);
  const [saving, setSaving] = useState(false);
  const [picking, setPicking] = useState(false);
  const [error, setError] = useState<string | null>(null);

  useEffect(() => {
    if (!open) return;
    setProjectId(project?.id ?? '');
    setDisplayName(project?.display_name ?? '');
    setVaultDir(project?.vault_dir ?? '');
    setVaultDirTouched(Boolean(project));
    setRepoPath(project?.repo_path ?? '');
    setWikiPage(project?.wiki_page ?? '');
    setAllowSourceEgress(project?.allow_source_egress ?? false);
    setError(null);
  }, [open, project]);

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

  const handlePickFolder = async () => {
    setPicking(true);
    setError(null);
    try {
      const picked = await coreClient.pickRepoFolder();
      if (picked) setRepoPath(picked);
    } catch (err) {
      setError(err instanceof Error ? err.message : '打开系统文件夹选择器失败');
    } finally {
      setPicking(false);
    }
  };

  const handleSubmit = async (e: React.FormEvent) => {
    e.preventDefault();
    const cleanId = projectId.trim();
    const cleanRepo = repoPath.trim();
    if (!cleanId) {
      setError('请输入项目标识 / Vault 目录名称');
      return;
    }
    if (!cleanRepo) {
      setError('请输入外部只读代码仓的绝对路径');
      return;
    }
    setSaving(true);
    setError(null);
    try {
      await onSave({
        project_id: cleanId,
        repo_path: cleanRepo,
        allow_source_egress: allowSourceEgress,
        display_name: displayName.trim() || cleanId,
        vault_dir: vaultDir.trim() || cleanId,
        // Send empty string (not null) to explicitly clear wiki_page when the user empties the input.
        wiki_page: wikiPage.trim(),
      });
      onClose();
    } catch (err) {
      setError(err instanceof Error ? err.message : '保存项目绑定失败');
    } finally {
      setSaving(false);
    }
  };

  return (
    <div
      className="knote-modal-backdrop"
      data-testid="project-settings-sheet"
      role="dialog"
      aria-modal="true"
      aria-label="绑定外部只读代码仓"
      onMouseDown={(e) => {
        if (e.target === e.currentTarget) onClose();
      }}
    >
      <form className="knote-modal-card" onSubmit={(e) => void handleSubmit(e)}>
        <div className="knote-modal-header">
          <div style={{ display: 'flex', alignItems: 'center', gap: 8 }}>
            <FolderGit2 size={18} strokeWidth={1.9} style={{ color: 'var(--accent)' }} />
            <h2 className="knote-modal-title">
              {project ? `配置项目：${project.display_name}` : '绑定项目与只读代码仓'}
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

        <div className="knote-modal-body">
          <label className="knote-field">
            <span className="knote-field-label">项目 ID（写入 .agent-kb/projects.yaml）</span>
            <input
              type="text"
              className="knote-input"
              data-testid="project-id-input"
              placeholder="例如：acme-platform"
              value={projectId}
              disabled={Boolean(project)}
              onChange={(e) => {
                const nextId = e.target.value;
                setProjectId(nextId);
                if (!vaultDirTouched) setVaultDir(nextId);
              }}
            />
          </label>

          <div className="knote-field-row">
            <label className="knote-field">
              <span className="knote-field-label">显示名称</span>
              <input
                type="text"
                className="knote-input"
                data-testid="project-display-name-input"
                placeholder="例如：星辰平台"
                value={displayName}
                onChange={(e) => setDisplayName(e.target.value)}
              />
            </label>
            <label className="knote-field">
              <span className="knote-field-label">Vault 项目目录</span>
              <input
                type="text"
                className="knote-input"
                data-testid="project-vault-dir-input"
                placeholder="默认同项目 ID"
                value={vaultDir}
                onChange={(e) => {
                  setVaultDirTouched(true);
                  setVaultDir(e.target.value);
                }}
              />
            </label>
          </div>

          <label className="knote-field">
            <span className="knote-field-label">外部只读代码仓路径（绝对路径，严格只读）</span>
            <div style={{ display: 'flex', gap: 8 }}>
              <input
                type="text"
                className="knote-input"
                style={{ flex: 1, fontFamily: 'var(--font-mono)', fontSize: 12.5 }}
                data-testid="project-repo-path-input"
                placeholder="/Users/you/projects/my-repo"
                value={repoPath}
                onChange={(e) => setRepoPath(e.target.value)}
              />
              {isTauriRuntime() && (
                <button
                  type="button"
                  className="knote-btn knote-btn-surface"
                  data-testid="pick-repo-folder-btn"
                  disabled={picking}
                  onClick={() => void handlePickFolder()}
                >
                  <FolderOpen size={14} />
                  {picking ? '选择中…' : '选择文件夹'}
                </button>
              )}
            </div>
          </label>

          <label className="knote-field">
            <span className="knote-field-label">关联 Wiki 沉淀页（可选）</span>
            <input
              type="text"
              className="knote-input"
              style={{ fontFamily: 'var(--font-mono)', fontSize: 12.5 }}
              data-testid="project-wiki-page-input"
              placeholder="wiki/projects/acme-platform.md"
              value={wikiPage}
              onChange={(e) => setWikiPage(e.target.value)}
            />
          </label>

          <div className="knote-switch-card">
            <div style={{ minWidth: 0 }}>
              <div className="knote-switch-title">
                {allowSourceEgress ? (
                  <ShieldCheck size={14} style={{ color: 'var(--semantic-green)' }} />
                ) : (
                  <Shield size={14} style={{ color: 'var(--text-secondary)' }} />
                )}
                <span>允许源码正文与 Diff 出站至云端 LLM</span>
              </div>
              <div className="knote-switch-desc">
                默认关闭（metadata_only）：仅出站 Git 分支、提交摘要与目录结构。
              </div>
            </div>
            <button
              type="button"
              role="switch"
              aria-checked={allowSourceEgress}
              data-testid="sheet-egress-toggle"
              className={`knote-ios-switch${allowSourceEgress ? ' is-on' : ''}`}
              onClick={() => setAllowSourceEgress((prev) => !prev)}
            >
              <span className="knote-ios-switch-thumb" />
            </button>
          </div>

          {error && (
            <div className="knote-form-feedback is-err" role="alert" data-testid="project-settings-error">
              {error}
            </div>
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
          <button
            type="submit"
            className="knote-btn knote-btn-primary"
            data-testid="project-settings-save-btn"
            disabled={saving}
          >
            {saving ? '保存中…' : '保存绑定'}
          </button>
        </div>
      </form>
    </div>
  );
}
