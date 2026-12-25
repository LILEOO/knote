import { useEffect, useState } from 'react';
import {
  AlertTriangle,
  BookOpen,
  FileAudio,
  FileText,
  FolderGit2,
  GitBranch,
  GitCommitHorizontal,
  Settings2,
  Shield,
  ShieldCheck,
  Sparkles,
} from 'lucide-react';
import {
  coreClient,
  type GitSummary,
  type ProjectManifest,
  type RelatedNoteHit,
  type TreeEntry,
} from '../lib/coreClient';
import { BacklinksPanel } from './BacklinksPanel';
import { AgentChatPanel } from './AgentChatPanel';

type RailTab = 'context' | 'agent';

interface RightContextRailProps {
  open: boolean;
  entries: TreeEntry[];
  activePath: string | null;
  activeSha256: string | null;
  refreshLinksTick: number;
  project: ProjectManifest | null;
  gitSummary: GitSummary | null;
  loadingGit: boolean;
  togglingEgress: boolean;
  onOpenNote: (path: string, opts?: { split?: boolean }) => void;
  onOpenProjectSettings: (project: ProjectManifest | null) => void;
  onToggleSourceEgress: (project: ProjectManifest, nextAllow: boolean) => void;
  onOpenProposal: (proposalId: string) => void;
  onOpenSettings: () => void;
  onProposalCreated: () => void;
}

function fileTitle(path: string): string {
  const base = path.split('/').pop() ?? path;
  return base.replace(/\.(md|markdown)$/i, '');
}

function repoBaseName(repoPath: string): string {
  const parts = repoPath.replace(/\/+$/, '').split('/');
  return parts[parts.length - 1] || repoPath;
}

export function RightContextRail({
  open,
  entries,
  activePath,
  activeSha256,
  refreshLinksTick,
  project,
  gitSummary,
  loadingGit,
  togglingEgress,
  onOpenNote,
  onOpenProjectSettings,
  onToggleSourceEgress,
  onOpenProposal,
  onOpenSettings,
  onProposalCreated,
}: RightContextRailProps) {
  const [tab, setTab] = useState<RailTab>('context');
  const [relatedHits, setRelatedHits] = useState<RelatedNoteHit[]>([]);
  const [relatedDegraded, setRelatedDegraded] = useState(false);

  useEffect(() => {
    if (!activePath || !open || tab !== 'context') return;
    let cancelled = false;
    void coreClient
      .getRelatedNotes(activePath, 5)
      .then((res) => {
        if (cancelled) return;
        setRelatedHits(res.hits);
        setRelatedDegraded(res.degraded);
      })
      .catch(() => {
        if (!cancelled) setRelatedHits([]);
      });
    return () => {
      cancelled = true;
    };
  }, [activePath, refreshLinksTick, open, tab]);

  const siblingDocs = project
    ? project.docs.filter((docPath) => docPath !== activePath).slice(0, 8)
    : [];

  return (
    <aside
      className="knote-context-rail"
      data-open={open}
      data-testid="right-context-rail"
      aria-label="右侧关联上下文栏"
      aria-hidden={!open}
      inert={open ? undefined : true}
    >
      <div className="knote-context-header">
        <div className="knote-segmented" role="tablist" aria-label="右侧栏视图">
          <button
            type="button"
            role="tab"
            aria-selected={tab === 'context'}
            className="knote-segmented-btn"
            data-active={tab === 'context'}
            data-testid="context-tab-relations"
            onClick={() => setTab('context')}
          >
            关联
          </button>
          <button
            type="button"
            role="tab"
            aria-selected={tab === 'agent'}
            className="knote-segmented-btn"
            data-active={tab === 'agent'}
            data-testid="context-tab-agent"
            onClick={() => setTab('agent')}
          >
            Agent
          </button>
        </div>
        {project && (
          <button
            type="button"
            className="knote-btn knote-btn-icon"
            title={`配置 ${project.display_name} 项目绑定`}
            aria-label="项目设置"
            data-testid="context-project-settings-btn"
            onClick={() => onOpenProjectSettings(project)}
          >
            <Settings2 size={14} strokeWidth={1.75} />
          </button>
        )}
      </div>

      <div className="knote-context-scroll" data-tab={tab}>
        {tab === 'agent' ? (
          <AgentChatPanel
            entries={entries}
            onOpenNote={(p) => onOpenNote(p)}
            onOpenProposal={onOpenProposal}
            onOpenSettings={onOpenSettings}
            onProposalCreated={onProposalCreated}
          />
        ) : (
          <>
            {/* 1. Same-project siblings */}
            {project && (
              <section className="knote-rail-section" aria-label="同项目原件">
                <div className="knote-rail-section-header">
                  <span>同项目原件</span>
                  <span className="knote-rail-count">
                    {project.doc_count + project.audio_count}
                  </span>
                </div>
                <div className="knote-rail-card">
                  <div className="knote-rail-project-tag">
                    <span className="knote-ellipsis" style={{ fontWeight: 600 }}>
                      {project.display_name}
                    </span>
                    <span className="knote-rail-count">{project.doc_count} 篇</span>
                  </div>
                  {siblingDocs.length === 0 && project.audio_files.length === 0 ? (
                    <div className="knote-rail-empty">当前项目暂无其他关联原件</div>
                  ) : (
                    <div className="knote-rail-list">
                      {siblingDocs.map((docPath) => (
                        <button
                          key={docPath}
                          type="button"
                          className="knote-rail-item"
                          onClick={(e) => onOpenNote(docPath, { split: e.metaKey || e.altKey })}
                          title={docPath}
                        >
                          <FileText size={13} strokeWidth={1.75} style={{ flexShrink: 0, color: 'var(--text-secondary)' }} />
                          <span className="knote-ellipsis">{fileTitle(docPath)}</span>
                        </button>
                      ))}
                      {project.audio_files.slice(0, 4).map((audioPath) => (
                        <div
                          key={audioPath}
                          className="knote-rail-item is-static"
                          title={audioPath}
                        >
                          <FileAudio size={13} strokeWidth={1.75} style={{ flexShrink: 0, color: 'var(--semantic-red)' }} />
                          <span className="knote-ellipsis">{audioPath.split('/').pop()}</span>
                        </div>
                      ))}
                    </div>
                  )}
                </div>
              </section>
            )}

            {/* 2. Bound Read-Only External Code Repo */}
            <section className="knote-rail-section" aria-label="关联外部代码仓">
              <div className="knote-rail-section-header">
                <span>代码仓（只读）</span>
                {project?.repo_status === 'connected' && (
                  <span className="knote-rail-meta-pill">只读</span>
                )}
              </div>

              {!project ? (
                <div className="knote-rail-card">
                  <div className="knote-rail-empty">
                    当前在普通文件夹，右键文件夹可设为 ★沉淀空间
                  </div>
                </div>
              ) : project.dir_status === 'missing' ? (
                <div className="knote-rail-card knote-rail-card-warn" data-testid="context-space-missing">
                  <div className="knote-rail-warn-head">
                    <AlertTriangle size={14} style={{ color: 'var(--semantic-orange)', flexShrink: 0 }} />
                    <span>原目录已移动或不存在</span>
                  </div>
                  <div className="knote-rail-path-muted knote-ellipsis" title={project.vault_dir}>
                    {project.vault_dir}
                  </div>
                </div>
              ) : project.repo_status === 'connected' && project.repo_path ? (
                <div className="knote-rail-card" data-testid="context-repo-card">
                  <div className="knote-rail-repo-top">
                    <div className="knote-rail-repo-name">
                      <FolderGit2 size={14} strokeWidth={1.85} style={{ color: 'var(--accent)', flexShrink: 0 }} />
                      <span className="knote-ellipsis" title={project.repo_path}>
                        {repoBaseName(project.repo_path)}
                      </span>
                    </div>
                    {gitSummary?.branch && (
                      <span className="knote-pill" data-testid="context-repo-branch">
                        <GitBranch size={10} />
                        {gitSummary.branch}
                      </span>
                    )}
                  </div>

                  {/* Explicit Apple Pill Toggle for Source Egress */}
                  <div className="knote-rail-egress-row">
                    <button
                      type="button"
                      className={`knote-egress-pill${project.allow_source_egress ? ' is-on' : ''}`}
                      data-testid="egress-toggle-btn"
                      role="switch"
                      aria-checked={project.allow_source_egress}
                      disabled={togglingEgress}
                      onClick={() => onToggleSourceEgress(project, !project.allow_source_egress)}
                    >
                      {project.allow_source_egress ? (
                        <ShieldCheck size={12} strokeWidth={2.1} />
                      ) : (
                        <Shield size={12} strokeWidth={2.1} />
                      )}
                      <span>
                        源码出站: {project.allow_source_egress ? '开' : '关'}
                      </span>
                      <span className="knote-egress-dot" aria-hidden="true" />
                    </button>
                  </div>
                  <div className="knote-rail-egress-hint">
                    {project.allow_source_egress
                      ? '已按项目授权向云端 Agent 提供源码与 Diff'
                      : '默认 metadata_only：仅允许分支、提交摘要与目录结构'}
                  </div>

                  <div className="knote-rail-commits" data-testid="context-repo-commits">
                    {loadingGit ? (
                      <div className="knote-rail-empty">正在读取提交记录…</div>
                    ) : !gitSummary || gitSummary.commits.length === 0 ? (
                      <div className="knote-rail-empty">暂无 Git 提交记录</div>
                    ) : (
                      gitSummary.commits.slice(0, 6).map((c) => (
                        <div key={c.hash} className="knote-rail-commit-row">
                          <div className="knote-rail-commit-title">
                            <GitCommitHorizontal
                              size={12}
                              strokeWidth={2}
                              style={{ flexShrink: 0, color: 'var(--text-tertiary)', marginTop: 2 }}
                            />
                            <span className="knote-rail-commit-subject">{c.subject}</span>
                          </div>
                          <div className="knote-rail-commit-meta">
                            <code>{c.short_hash}</code>
                            <span>{c.date}</span>
                          </div>
                        </div>
                      ))
                    )}
                  </div>
                </div>
              ) : project.repo_status === 'missing' ? (
                <div className="knote-rail-card knote-rail-card-warn" data-testid="context-repo-missing">
                  <div className="knote-rail-warn-head">
                    <AlertTriangle size={14} style={{ color: 'var(--semantic-orange)', flexShrink: 0 }} />
                    <span>代码仓路径已失效</span>
                  </div>
                  <div className="knote-rail-path-muted knote-ellipsis" title={project.repo_path ?? ''}>
                    {project.repo_path}
                  </div>
                  <p className="knote-rail-muted" style={{ margin: '4px 0 8px' }}>
                    Vault 文档与录音读写完全正常，可随时重新绑定新目录。
                  </p>
                  <button
                    type="button"
                    className="knote-btn knote-btn-surface"
                    onClick={() => onOpenProjectSettings(project)}
                  >
                    重新绑定
                  </button>
                </div>
              ) : project.repo_status === 'not_git_repo' ? (
                <div className="knote-rail-card" data-testid="context-repo-not-git">
                  <div className="knote-rail-empty">已绑定目录不是有效的 Git 仓库</div>
                  <button
                    type="button"
                    className="knote-btn knote-btn-surface"
                    style={{ marginTop: 6 }}
                    onClick={() => onOpenProjectSettings(project)}
                  >
                    重新选择
                  </button>
                </div>
              ) : (
                <div className="knote-rail-card" data-testid="context-repo-unbound">
                  <div className="knote-rail-empty">尚未绑定外部代码仓（不把源码迁入 Vault）</div>
                  <button
                    type="button"
                    className="knote-btn knote-btn-surface"
                    style={{ marginTop: 8 }}
                    onClick={() => onOpenProjectSettings(project)}
                  >
                    + 绑定只读代码仓
                  </button>
                </div>
              )}
            </section>

            {/* 3. Wiki Link Status */}
            {project && (
              <section className="knote-rail-section" aria-label="Wiki 沉淀状态">
                <div className="knote-rail-section-header">
                  <span>Wiki 沉淀</span>
                  <span
                    className={`knote-pill ${
                      project.wiki_exists ? 'knote-pill-ok' : 'knote-pill-muted'
                    }`}
                  >
                    {project.wiki_exists ? '已关联' : project.wiki_page ? '待创建' : '未配置'}
                  </span>
                </div>
                <div className="knote-rail-card">
                  {project.wiki_page ? (
                    <button
                      type="button"
                      className="knote-rail-item"
                      disabled={!project.wiki_exists}
                      onClick={() => project.wiki_page && onOpenNote(project.wiki_page)}
                    >
                      <BookOpen size={13} strokeWidth={1.8} style={{ color: 'var(--accent)', flexShrink: 0 }} />
                      <span className="knote-ellipsis">{project.wiki_page}</span>
                    </button>
                  ) : (
                    <div className="knote-rail-empty">未指定项目 Wiki 汇总页</div>
                  )}
                </div>
              </section>
            )}

            {/* 4. Semantic / Related Notes */}
            {activePath && relatedHits.length > 0 && (
              <section className="knote-rail-section" aria-label="语义相关笔记" data-testid="context-related-section">
                <div className="knote-rail-section-header">
                  <span style={{ display: 'inline-flex', alignItems: 'center', gap: 5 }}>
                    <Sparkles size={11} style={{ color: 'var(--accent)' }} />
                    <span>相关推荐</span>
                  </span>
                  <span className="knote-rail-meta-pill">
                    {relatedDegraded ? 'FTS5' : '语义'}
                  </span>
                </div>
                <div className="knote-rail-card">
                  <div className="knote-rail-list">
                    {relatedHits.map((hit) => (
                      <button
                        key={hit.path}
                        type="button"
                        className="knote-rail-item"
                        title={hit.snippet || hit.path}
                        onClick={(e) => onOpenNote(hit.path, { split: e.metaKey || e.altKey })}
                      >
                        <FileText
                          size={13}
                          strokeWidth={1.75}
                          style={{ flexShrink: 0, color: 'var(--accent)' }}
                        />
                        <span className="knote-ellipsis">{hit.title || fileTitle(hit.path)}</span>
                      </button>
                    ))}
                  </div>
                </div>
              </section>
            )}

            {/* 5. Backlinks & Outgoing Links */}
            {activePath && activeSha256 && (
              <section className="knote-rail-section" aria-label="双向链接">
                <BacklinksPanel
                  path={activePath}
                  sha256={activeSha256}
                  refreshTick={refreshLinksTick}
                  onOpenNote={onOpenNote}
                />
              </section>
            )}
          </>
        )}
      </div>
    </aside>
  );
}
