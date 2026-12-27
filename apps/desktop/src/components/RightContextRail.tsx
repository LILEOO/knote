import { useEffect, useState } from 'react';
import {
  AlertTriangle,
  BookOpen,
  FileAudio,
  FileText,
  FolderGit2,
  GitBranch,
  GitCommitHorizontal,
  HardDrive,
  Plus,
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
  type RepoManifest,
  type TreeEntry,
} from '../lib/coreClient';
import { BacklinksPanel } from './BacklinksPanel';
import { AgentChatPanel } from './AgentChatPanel';
import { OutlinePanel } from './OutlinePanel';

type RailTab = 'context' | 'agent';

interface RightContextRailProps {
  open: boolean;
  vaultName: string;
  vaultId?: string;
  entries: TreeEntry[];
  projects: ProjectManifest[];
  activePath: string | null;
  activeSha256: string | null;
  activeContent: string;
  activeNoteProtected: boolean;
  activeNoteInEmbeddedRepo: boolean;
  refreshLinksTick: number;
  project: ProjectManifest | null;
  gitSummaries: Record<string, GitSummary>;
  loadingGit: boolean;
  togglingRepoId: string | null;
  onOpenNote: (path: string, opts?: { split?: boolean }) => void;
  onJumpToLine: (line: number) => void;
  onOpenProjectSettings: (project: ProjectManifest | null) => void;
  onToggleRepoEgress: (
    project: ProjectManifest,
    repo: RepoManifest,
    nextAllow: boolean,
  ) => void;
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
  vaultName,
  vaultId,
  entries,
  projects,
  activePath,
  activeSha256,
  activeContent,
  activeNoteProtected,
  activeNoteInEmbeddedRepo,
  refreshLinksTick,
  project,
  gitSummaries,
  loadingGit,
  togglingRepoId,
  onOpenNote,
  onJumpToLine,
  onOpenProjectSettings,
  onToggleRepoEgress,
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
      <div className="knote-context-header" data-tauri-drag-region>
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
            title={`配置 ${project.display_name} 沉淀空间与代码仓`}
            aria-label="空间设置"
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
            key={vaultId || vaultName}
            vaultName={vaultName}
            vaultId={vaultId}
            entries={entries}
            projects={projects}
            activeNotePath={activePath}
            activeNoteProtected={activeNoteProtected}
            activeNoteInEmbeddedRepo={activeNoteInEmbeddedRepo}
            activeSpace={project}
            onOpenNote={(p) => onOpenNote(p)}
            onOpenProposal={onOpenProposal}
            onOpenSettings={onOpenSettings}
            onProposalCreated={onProposalCreated}
          />
        ) : (
          <>
            {/* 0. Markdown Outline */}
            {activePath && /\.(md|markdown)$/i.test(activePath) && (
              <OutlinePanel content={activeContent} onJumpToLine={onJumpToLine} />
            )}

            {/* 1. Same-space siblings */}
            {project && (
              <section className="knote-rail-section" aria-label="同空间原件">
                <div className="knote-rail-section-header">
                  <span>同空间原件</span>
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
                    <div className="knote-rail-empty">当前空间暂无其他关联原件</div>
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
                          <FileText
                            size={13}
                            strokeWidth={1.75}
                            style={{ flexShrink: 0, color: 'var(--text-secondary)' }}
                          />
                          <span className="knote-ellipsis">{fileTitle(docPath)}</span>
                        </button>
                      ))}
                      {project.audio_files.slice(0, 4).map((audioPath) => (
                        <div
                          key={audioPath}
                          className="knote-rail-item is-static"
                          title={audioPath}
                        >
                          <FileAudio
                            size={13}
                            strokeWidth={1.75}
                            style={{ flexShrink: 0, color: 'var(--semantic-red)' }}
                          />
                          <span className="knote-ellipsis">{audioPath.split('/').pop()}</span>
                        </div>
                      ))}
                    </div>
                  )}
                </div>
              </section>
            )}

            {/* 2. Unified 0..N External & Embedded Code Repos */}
            {!project ? (
              <div className="knote-rail-plain-hint" data-testid="context-normal-hint">
                当前在普通文件夹，右键文件夹可设为 ★沉淀空间
              </div>
            ) : project.dir_status === 'missing' ? (
              <section className="knote-rail-section" aria-label="沉淀空间状态">
                <div className="knote-rail-card knote-rail-card-warn" data-testid="context-space-missing">
                  <div className="knote-rail-warn-head">
                    <AlertTriangle size={14} style={{ color: 'var(--semantic-orange)', flexShrink: 0 }} />
                    <span>原目录已移动或不存在</span>
                  </div>
                  <div className="knote-rail-path-muted knote-ellipsis" title={project.vault_dir}>
                    {project.vault_dir}
                  </div>
                </div>
              </section>
            ) : (
              <section className="knote-rail-section" aria-label="关联代码仓">
                <div className="knote-rail-section-header">
                  <span>
                    代码仓{project.repos.length > 0 ? `（${project.repos.length}）` : ''}
                  </span>
                  <button
                    type="button"
                    className="knote-rail-inline-add"
                    data-testid="context-add-repo-btn"
                    onClick={() => onOpenProjectSettings(project)}
                  >
                    <Plus size={11} strokeWidth={2.2} />
                    <span>关联代码仓</span>
                  </button>
                </div>

                {project.repos.length === 0 ? (
                  <div className="knote-rail-plain-hint" data-testid="context-repo-empty">
                    尚未关联代码仓（纯文档空间）
                  </div>
                ) : (
                  <div className="knote-rail-repo-stack" data-testid="context-repo-list">
                    {project.repos.map((repo) => {
                      const summary = gitSummaries[repo.id];
                      const isEmbedded = repo.kind === 'embedded';
                      const isMissing = repo.repo_status === 'missing';
                      const isDirOnly = repo.repo_status === 'directory_connected';
                      const isToggling = togglingRepoId === repo.id;
                      const displayLabel = repo.label || repoBaseName(repo.path);
                      const typeBadge = isMissing ? '失效' : isDirOnly ? '目录' : 'Git';

                      return (
                        <div
                          key={`${repo.kind}-${repo.id}`}
                          className={`knote-rail-card${isMissing ? ' knote-rail-card-warn' : ''}`}
                          data-testid={`context-repo-card-${repo.id}`}
                        >
                          <div className="knote-rail-repo-top">
                            <div className="knote-rail-repo-name">
                              {isMissing ? (
                                <AlertTriangle
                                  size={14}
                                  style={{ color: 'var(--semantic-orange)', flexShrink: 0 }}
                                />
                              ) : isEmbedded ? (
                                <HardDrive
                                  size={13.5}
                                  strokeWidth={1.85}
                                  style={{ color: 'var(--accent)', flexShrink: 0 }}
                                />
                              ) : (
                                <FolderGit2
                                  size={14}
                                  strokeWidth={1.85}
                                  style={{ color: 'var(--accent)', flexShrink: 0 }}
                                />
                              )}
                              <span className="knote-ellipsis" title={repo.path}>
                                {displayLabel}
                              </span>
                            </div>
                            {!isMissing && summary?.branch && (
                              <span className="knote-pill" data-testid={`context-repo-branch-${repo.id}`}>
                                <GitBranch size={10} />
                                {summary.branch}
                              </span>
                            )}
                          </div>

                          <div className="knote-rail-tag-row">
                            <span className={`knote-repo-tag ${isEmbedded ? 'is-embedded' : 'is-external'}`}>
                              {isEmbedded ? '本地内置' : '外部只读'}
                            </span>
                            <span className={`knote-repo-tag ${isMissing ? 'is-warn' : 'is-muted'}`}>
                              {typeBadge}
                            </span>
                            {repo.auto_detected && (
                              <span className="knote-repo-tag is-subtle">自动识别</span>
                            )}
                          </div>

                          {isMissing ? (
                            <div data-testid="context-repo-missing" style={{ marginTop: 6 }}>
                              <div className="knote-rail-path-muted knote-ellipsis" title={repo.path}>
                                {repo.path}
                              </div>
                              <p className="knote-rail-muted" style={{ margin: '4px 0 8px' }}>
                                代码仓路径已失效，Vault 文档读写不受影响。
                              </p>
                              <button
                                type="button"
                                className="knote-btn knote-btn-surface"
                                onClick={() => onOpenProjectSettings(project)}
                              >
                                管理关联
                              </button>
                            </div>
                          ) : (
                            <>
                              <div className="knote-rail-egress-row">
                                <button
                                  type="button"
                                  className={`knote-egress-pill${repo.allow_source_egress ? ' is-on' : ''}`}
                                  data-testid={`egress-toggle-btn-${repo.id}`}
                                  role="switch"
                                  aria-checked={repo.allow_source_egress}
                                  aria-label={`${displayLabel} 源码出站`}
                                  disabled={isToggling}
                                  onClick={() =>
                                    onToggleRepoEgress(project, repo, !repo.allow_source_egress)
                                  }
                                >
                                  {repo.allow_source_egress ? (
                                    <ShieldCheck size={12} strokeWidth={2.1} />
                                  ) : (
                                    <Shield size={12} strokeWidth={2.1} />
                                  )}
                                  <span>源码出站: {repo.allow_source_egress ? '开' : '关'}</span>
                                  <span className="knote-egress-dot" aria-hidden="true" />
                                </button>
                              </div>

                              {repo.focus_paths && repo.focus_paths.length > 0 && (
                                <div className="knote-rail-focus-row">
                                  {repo.focus_paths.slice(0, 3).map((fp) => (
                                    <code key={fp} className="knote-rail-focus-chip" title={fp}>
                                      {fp}
                                    </code>
                                  ))}
                                </div>
                              )}

                              {isDirOnly ? (
                                <div className="knote-rail-egress-hint">
                                  非 Git 代码目录（按 .gitignore 与构建产物规则过滤）
                                </div>
                              ) : (
                                <div
                                  className="knote-rail-commits"
                                  data-testid={`context-repo-commits-${repo.id}`}
                                >
                                  {loadingGit && !summary ? (
                                    <div className="knote-rail-empty">正在读取提交记录…</div>
                                  ) : !summary || summary.commits.length === 0 ? (
                                    <div className="knote-rail-empty">暂无 Git 提交记录</div>
                                  ) : (
                                    summary.commits.slice(0, 4).map((c) => (
                                      <div key={c.hash} className="knote-rail-commit-row">
                                        <div className="knote-rail-commit-title">
                                          <GitCommitHorizontal
                                            size={12}
                                            strokeWidth={2}
                                            style={{
                                              flexShrink: 0,
                                              color: 'var(--text-tertiary)',
                                              marginTop: 2,
                                            }}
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
                              )}
                            </>
                          )}
                        </div>
                      );
                    })}
                  </div>
                )}
              </section>
            )}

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
                      <BookOpen
                        size={13}
                        strokeWidth={1.8}
                        style={{ color: 'var(--accent)', flexShrink: 0 }}
                      />
                      <span className="knote-ellipsis">{project.wiki_page}</span>
                    </button>
                  ) : (
                    <div className="knote-rail-empty">未指定空间 Wiki 汇总页</div>
                  )}
                </div>
              </section>
            )}

            {/* 4. Semantic / Related Notes */}
            {activePath && relatedHits.length > 0 && (
              <section
                className="knote-rail-section"
                aria-label="语义相关笔记"
                data-testid="context-related-section"
              >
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
