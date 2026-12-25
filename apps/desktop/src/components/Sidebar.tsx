import { useMemo, useState } from 'react';
import {
  Archive,
  BookOpen,
  Brain,
  ChevronRight,
  FileAudio,
  FileText,
  FileType,
  Folder,
  FolderGit2,
  FolderKanban,
  FolderOpen,
  Image as ImageIcon,
  Lock,
  PanelLeftClose,
  Plus,
  RefreshCw,
  Tag,
} from 'lucide-react';
import type { ProjectManifest, TreeEntry } from '../lib/coreClient';

interface SidebarProps {
  vaultName: string;
  entries: TreeEntry[];
  projects: ProjectManifest[];
  activePath: string | null;
  activeProjectId: string | null;
  glossaryOpen: boolean;
  dirtyPaths: Set<string>;
  connected: boolean;
  loading: boolean;
  collapsed: boolean;
  onSelectNote: (path: string) => void;
  onSelectProject: (projectId: string) => void;
  onOpenProjectSettings: (project: ProjectManifest | null) => void;
  onOpenGlossary: () => void;
  onRefresh: () => void;
  onCollapse: () => void;
}

function normKey(s: string): string {
  return s.trim().normalize('NFC').toLowerCase();
}

function fileIcon(name: string, isActive: boolean) {
  if (/\.pdf$/i.test(name)) {
    return (
      <FileType
        size={13.5}
        strokeWidth={1.7}
        style={{
          flexShrink: 0,
          color: isActive ? 'var(--accent)' : 'var(--semantic-orange)',
        }}
      />
    );
  }
  if (/\.(png|jpe?g|gif|webp|svg|bmp)$/i.test(name)) {
    return (
      <ImageIcon
        size={13.5}
        strokeWidth={1.7}
        style={{
          flexShrink: 0,
          color: isActive ? 'var(--accent)' : 'var(--text-secondary)',
        }}
      />
    );
  }
  if (/\.(m4a|wav|mp3)$/i.test(name)) {
    return (
      <FileAudio
        size={13.5}
        strokeWidth={1.7}
        style={{
          flexShrink: 0,
          color: isActive ? 'var(--accent)' : 'var(--semantic-red)',
        }}
      />
    );
  }
  return (
    <FileText
      size={13.5}
      strokeWidth={1.7}
      style={{
        flexShrink: 0,
        color: isActive ? 'var(--accent)' : 'var(--text-secondary)',
      }}
    />
  );
}

function TreeNode({
  entry,
  depth,
  activePath,
  dirtyPaths,
  expandedDirs,
  onToggleDir,
  onSelectNote,
}: {
  entry: TreeEntry;
  depth: number;
  activePath: string | null;
  dirtyPaths: Set<string>;
  expandedDirs: Set<string>;
  onToggleDir: (path: string) => void;
  onSelectNote: (path: string) => void;
}) {
  const isDir = entry.kind === 'dir';
  const isExpanded = expandedDirs.has(entry.path);
  const isActive = activePath === entry.path;
  const isDirty = dirtyPaths.has(entry.path);

  const displayName =
    entry.kind === 'file' ? entry.name.replace(/\.md$/i, '') : entry.name;

  return (
    <div>
      <button
        type="button"
        className="knote-tree-row"
        data-active={isActive}
        data-testid={`tree-item-${entry.path}`}
        style={{ paddingLeft: `${8 + depth * 12}px` }}
        title={
          entry.readonly_protected
            ? `${entry.path}（只读保护区：仅人类编辑器保存）`
            : entry.path
        }
        onClick={() => {
          if (isDir) {
            onToggleDir(entry.path);
          } else {
            onSelectNote(entry.path);
          }
        }}
      >
        {isDir ? (
          <>
            <ChevronRight
              size={12}
              strokeWidth={2}
              style={{
                flexShrink: 0,
                color: 'var(--text-tertiary)',
                transform: isExpanded ? 'rotate(90deg)' : 'rotate(0deg)',
              }}
            />
            {isExpanded ? (
              <FolderOpen
                size={14}
                strokeWidth={1.75}
                style={{ flexShrink: 0, color: 'var(--accent)' }}
              />
            ) : (
              <Folder
                size={14}
                strokeWidth={1.75}
                style={{ flexShrink: 0, color: 'var(--accent)' }}
              />
            )}
          </>
        ) : (
          <>
            <span style={{ width: 12, flexShrink: 0 }} />
            {fileIcon(entry.name, isActive)}
          </>
        )}
        <span className="knote-ellipsis" style={{ flex: 1 }}>
          {displayName}
        </span>
        {entry.readonly_protected && (
          <Lock
            size={11}
            strokeWidth={1.9}
            aria-label="只读保护区"
            style={{ flexShrink: 0, color: 'var(--semantic-orange)', opacity: 0.9 }}
          />
        )}
        {isDirty && (
          <span
            aria-label="未保存更改"
            style={{
              width: 6,
              height: 6,
              borderRadius: '9999px',
              background: 'var(--accent)',
              flexShrink: 0,
            }}
          />
        )}
      </button>

      {isDir && isExpanded && entry.children && entry.children.length > 0 && (
        <div>
          {entry.children.map((child) => (
            <TreeNode
              key={child.path}
              entry={child}
              depth={depth + 1}
              activePath={activePath}
              dirtyPaths={dirtyPaths}
              expandedDirs={expandedDirs}
              onToggleDir={onToggleDir}
              onSelectNote={onSelectNote}
            />
          ))}
        </div>
      )}
    </div>
  );
}

function isAudioName(name: string): boolean {
  return /\.(m4a|wav|mp3)$/i.test(name);
}

function findNestedEntry(entries: TreeEntry[], relPath: string): TreeEntry | null {
  for (const e of entries) {
    if (e.path === relPath) return e;
    if (e.kind === 'dir' && e.children) {
      const found = findNestedEntry(e.children, relPath);
      if (found) return found;
    }
  }
  return null;
}

export function Sidebar({
  vaultName,
  entries,
  projects,
  activePath,
  activeProjectId,
  glossaryOpen,
  dirtyPaths,
  connected,
  loading,
  collapsed,
  onSelectNote,
  onSelectProject,
  onOpenProjectSettings,
  onOpenGlossary,
  onRefresh,
  onCollapse,
}: SidebarProps) {
  const [collapsedProjects, setCollapsedProjects] = useState<Set<string>>(new Set());
  const [collapsedDirs, setCollapsedDirs] = useState<Set<string>>(new Set());
  const [collapsedSections, setCollapsedSections] = useState<Set<string>>(new Set());

  const { learningDir, wikiDir, archiveDir, otherEntries } = useMemo(() => {
    const projectDirKeys = new Set(projects.map((p) => normKey(p.vault_dir)));
    let learn: TreeEntry | null = null;
    let wiki: TreeEntry | null = null;
    let archive: TreeEntry | null = null;
    const rest: TreeEntry[] = [];

    for (const e of entries) {
      const k = normKey(e.name);
      if (e.kind === 'dir' && k === normKey('学习')) {
        learn = e;
      } else if (e.kind === 'dir' && k === 'wiki') {
        wiki = e;
      } else if (e.kind === 'dir' && k === normKey('归档')) {
        archive = e;
      } else if (e.kind === 'dir' && projectDirKeys.has(k)) {
        // Rendered inside 项目空间 section so every file has one canonical home.
        continue;
      } else if (e.name === '.agent-kb') {
        // Manifest YAML lives under config/settings UI rather than cluttering daily notes.
        continue;
      } else {
        rest.push(e);
      }
    }
    return { learningDir: learn, wikiDir: wiki, archiveDir: archive, otherEntries: rest };
  }, [entries, projects]);

  const expandedDirs = useMemo(() => {
    const out = new Set<string>();
    const collect = (list: TreeEntry[]) => {
      for (const e of list) {
        if (e.kind === 'dir') {
          if (!collapsedDirs.has(e.path)) out.add(e.path);
          if (e.children) collect(e.children);
        }
      }
    };
    collect(entries);
    return out;
  }, [entries, collapsedDirs]);

  const handleToggleDir = (path: string) => {
    setCollapsedDirs((prev) => {
      const next = new Set(prev);
      if (next.has(path)) {
        next.delete(path);
      } else {
        next.add(path);
      }
      return next;
    });
  };

  const handleToggleProject = (id: string) => {
    setCollapsedProjects((prev) => {
      const next = new Set(prev);
      if (next.has(id)) {
        next.delete(id);
      } else {
        next.add(id);
      }
      return next;
    });
  };

  const handleToggleSection = (sec: string) => {
    setCollapsedSections((prev) => {
      const next = new Set(prev);
      if (next.has(sec)) {
        next.delete(sec);
      } else {
        next.add(sec);
      }
      return next;
    });
  };

  return (
    <aside
      className={`knote-sidebar${collapsed ? ' knote-sidebar-collapsed' : ''}`}
      aria-label="Vault 导航侧栏"
    >
      {/* Overlay Titlebar Safe Drag Area */}
      <div className="knote-titlebar-drag" data-tauri-drag-region>
        <div style={{ display: 'flex', alignItems: 'center', gap: 8, minWidth: 0 }}>
          <span
            aria-hidden="true"
            style={{
              width: 20,
              height: 20,
              borderRadius: 6,
              background: 'linear-gradient(180deg, #1890ff 0%, #0066f5 100%)',
              display: 'inline-flex',
              alignItems: 'center',
              justifyContent: 'center',
              flexShrink: 0,
              boxShadow: '0 1px 2px rgba(0, 122, 255, 0.25)',
            }}
          >
            <span
              style={{
                width: 9,
                height: 11,
                borderRadius: 2,
                background: '#ffffff',
                display: 'block',
              }}
            />
          </span>
          <span
            style={{
              fontFamily: 'var(--font-display)',
              fontSize: 13.5,
              fontWeight: 600,
              letterSpacing: '-0.01em',
              color: 'var(--text-primary)',
            }}
          >
            Knote
          </span>
        </div>

        <div style={{ display: 'flex', alignItems: 'center', gap: 2 }}>
          <button
            type="button"
            className="knote-btn knote-btn-icon"
            title="刷新目录"
            aria-label="刷新目录"
            onClick={onRefresh}
          >
            <RefreshCw size={14} strokeWidth={1.8} />
          </button>
          <button
            type="button"
            className="knote-btn knote-btn-icon"
            title="收起侧栏 (⌘B)"
            aria-label="收起侧栏"
            onClick={onCollapse}
          >
            <PanelLeftClose size={15} strokeWidth={1.75} />
          </button>
        </div>
      </div>

      {/* Vault Space Label */}
      <div className="knote-sidebar-vault-row">
        <span className="knote-ellipsis" title={vaultName}>
          {vaultName || 'Vault'}
        </span>
      </div>

      {/* 5-Section Project Space Navigation */}
      <nav data-testid="vault-tree" className="knote-sidebar-nav">
        {loading && entries.length === 0 ? (
          <div className="knote-sidebar-empty">正在读取 Vault…</div>
        ) : (
          <>
            {/* 1. 项目空间 */}
            <section className="knote-nav-section" data-testid="sidebar-section-projects">
              <div className="knote-nav-section-header">
                <button
                  type="button"
                  className="knote-nav-section-toggle"
                  onClick={() => handleToggleSection('projects')}
                >
                  <FolderKanban size={12.5} strokeWidth={2} />
                  <span>项目空间</span>
                </button>
                <button
                  type="button"
                  className="knote-sidebar-add-btn"
                  data-testid="add-project-binding-btn"
                  title="绑定新项目与只读代码仓"
                  aria-label="绑定项目"
                  onClick={() => onOpenProjectSettings(null)}
                >
                  <Plus size={13} strokeWidth={2.2} />
                </button>
              </div>

              {!collapsedSections.has('projects') && (
                <div className="knote-nav-section-body">
                  {projects.length === 0 ? (
                    <div className="knote-sidebar-empty">暂无项目目录</div>
                  ) : (
                    projects.map((proj) => {
                      const isExpanded = !collapsedProjects.has(proj.id);
                      const isSelected = activeProjectId === proj.id;
                      const projDirEntry = findNestedEntry(entries, proj.vault_dir);
                      const repoBadgeLabel =
                        proj.repo_status === 'connected'
                          ? '只读'
                          : proj.repo_status === 'missing'
                            ? '失效'
                            : proj.repo_status === 'not_git_repo'
                              ? '非Git'
                              : '未绑';
                      return (
                        <div key={proj.id} className="knote-project-group">
                          <button
                            type="button"
                            className="knote-tree-row knote-project-row"
                            data-active={isSelected && !activePath}
                            data-testid={`project-row-${proj.id}`}
                            onClick={() => {
                              onSelectProject(proj.id);
                              handleToggleProject(proj.id);
                            }}
                          >
                            <ChevronRight
                              size={12}
                              strokeWidth={2}
                              style={{
                                flexShrink: 0,
                                color: 'var(--text-tertiary)',
                                transform: isExpanded ? 'rotate(90deg)' : 'rotate(0deg)',
                              }}
                            />
                            <Folder
                              size={14}
                              strokeWidth={1.8}
                              style={{ flexShrink: 0, color: 'var(--accent)' }}
                            />
                            <span className="knote-ellipsis" style={{ flex: 1, fontWeight: 540 }}>
                              {proj.display_name}
                            </span>
                            {proj.repo_status === 'connected' && (
                              <span className="knote-sidebar-mini-dot is-ok" title="已绑定只读代码仓" />
                            )}
                            {(proj.repo_status === 'missing' ||
                              proj.repo_status === 'not_git_repo') && (
                              <span
                                className="knote-sidebar-mini-dot is-warn"
                                title={
                                  proj.repo_status === 'missing'
                                    ? '代码仓路径已失效'
                                    : '目标目录不是 Git 仓库'
                                }
                              />
                            )}
                          </button>

                          {isExpanded && (
                            <div className="knote-project-children">
                              {/* Docs */}
                              <div className="knote-project-sublabel">
                                <FileText size={11} />
                                <span>文档</span>
                                <span className="knote-rail-count">{proj.doc_count}</span>
                              </div>
                              {projDirEntry?.children
                                ? projDirEntry.children
                                    .filter((child) => child.kind === 'dir' || !isAudioName(child.name))
                                    .map((child) => (
                                      <TreeNode
                                        key={child.path}
                                        entry={child}
                                        depth={1}
                                        activePath={activePath}
                                        dirtyPaths={dirtyPaths}
                                        expandedDirs={expandedDirs}
                                        onToggleDir={handleToggleDir}
                                        onSelectNote={onSelectNote}
                                      />
                                    ))
                                : proj.docs.map((docPath) => (
                                    <button
                                      key={docPath}
                                      type="button"
                                      className="knote-tree-row"
                                      data-active={activePath === docPath}
                                      data-testid={`tree-item-${docPath}`}
                                      style={{ paddingLeft: 26 }}
                                      onClick={() => onSelectNote(docPath)}
                                    >
                                      <span style={{ width: 12, flexShrink: 0 }} />
                                      {fileIcon(docPath, activePath === docPath)}
                                      <span className="knote-ellipsis" style={{ flex: 1 }}>
                                        {(docPath.split('/').pop() ?? docPath).replace(/\.md$/i, '')}
                                      </span>
                                    </button>
                                  ))}

                              {/* Audio summary row (when present) */}
                              {proj.audio_count > 0 && (
                                <div className="knote-project-audio-group">
                                  <div
                                    className="knote-project-meta-row"
                                    title={`项目内共 ${proj.audio_count} 个录音文件（受 .gitignore 保护）`}
                                  >
                                    <FileAudio size={12} style={{ color: 'var(--semantic-red)', flexShrink: 0 }} />
                                    <span>录音</span>
                                    <span className="knote-rail-count">{proj.audio_count}</span>
                                  </div>
                                  {proj.audio_files.slice(0, 5).map((audioPath) => (
                                    <div
                                      key={audioPath}
                                      className="knote-project-meta-row"
                                      style={{ paddingLeft: 42, fontSize: 11.5, color: 'var(--text-tertiary)' }}
                                      title={`${audioPath}（受 .gitignore 保护）`}
                                    >
                                      <span className="knote-ellipsis">
                                        {audioPath.split('/').pop()}
                                      </span>
                                    </div>
                                  ))}
                                </div>
                              )}

                              {/* Repo status badge row */}
                              <button
                                type="button"
                                className="knote-project-meta-row is-clickable"
                                data-testid={`project-repo-btn-${proj.id}`}
                                onClick={() => {
                                  onSelectProject(proj.id);
                                  onOpenProjectSettings(proj);
                                }}
                                title={
                                  proj.repo_path
                                    ? `外部代码仓：${proj.repo_path}`
                                    : '点击绑定外部只读代码仓'
                                }
                              >
                                <FolderGit2
                                  size={12}
                                  style={{
                                    color:
                                      proj.repo_status === 'connected'
                                        ? 'var(--accent)'
                                        : proj.repo_status === 'missing'
                                          ? 'var(--semantic-orange)'
                                          : 'var(--text-tertiary)',
                                    flexShrink: 0,
                                  }}
                                />
                                <span>代码仓</span>
                                <span
                                  className={`knote-mini-badge${
                                    proj.repo_status === 'connected'
                                      ? ' is-ok'
                                      : proj.repo_status === 'missing' ||
                                          proj.repo_status === 'not_git_repo'
                                        ? ' is-warn'
                                        : ''
                                  }`}
                                >
                                  {repoBadgeLabel}
                                </span>
                              </button>

                              {/* Linked Wiki row */}
                              {proj.wiki_page && (
                                <button
                                  type="button"
                                  className="knote-project-meta-row is-clickable"
                                  disabled={!proj.wiki_exists}
                                  onClick={() => proj.wiki_page && onSelectNote(proj.wiki_page)}
                                  title={proj.wiki_page}
                                >
                                  <BookOpen size={12} style={{ color: 'var(--accent)', flexShrink: 0 }} />
                                  <span className="knote-ellipsis" style={{ flex: 1 }}>
                                    Wiki
                                  </span>
                                  <span className="knote-mini-badge">
                                    {proj.wiki_exists ? '↗' : '待建'}
                                  </span>
                                </button>
                              )}
                            </div>
                          )}
                        </div>
                      );
                    })
                  )}
                </div>
              )}
            </section>

            {/* 2. 学习区 */}
            <section className="knote-nav-section" data-testid="sidebar-section-learning">
              <button
                type="button"
                className="knote-nav-section-header knote-nav-section-toggle"
                onClick={() => handleToggleSection('learning')}
              >
                <BookOpen size={12.5} strokeWidth={2} />
                <span>学习区</span>
              </button>
              {!collapsedSections.has('learning') && (
                <div className="knote-nav-section-body">
                  {learningDir?.children && learningDir.children.length > 0 ? (
                    learningDir.children.map((child) => (
                      <TreeNode
                        key={child.path}
                        entry={child}
                        depth={0}
                        activePath={activePath}
                        dirtyPaths={dirtyPaths}
                        expandedDirs={expandedDirs}
                        onToggleDir={handleToggleDir}
                        onSelectNote={onSelectNote}
                      />
                    ))
                  ) : (
                    <div className="knote-sidebar-empty-inline">学习/ 暂无资料</div>
                  )}
                </div>
              )}
            </section>

            {/* 3. Wiki 沉淀 */}
            <section className="knote-nav-section" data-testid="sidebar-section-wiki">
              <button
                type="button"
                className="knote-nav-section-header knote-nav-section-toggle"
                onClick={() => handleToggleSection('wiki')}
              >
                <Brain size={12.5} strokeWidth={2} />
                <span>Wiki 沉淀</span>
              </button>
              {!collapsedSections.has('wiki') && (
                <div className="knote-nav-section-body">
                  {wikiDir?.children && wikiDir.children.length > 0 ? (
                    wikiDir.children.map((child) => (
                      <TreeNode
                        key={child.path}
                        entry={child}
                        depth={0}
                        activePath={activePath}
                        dirtyPaths={dirtyPaths}
                        expandedDirs={expandedDirs}
                        onToggleDir={handleToggleDir}
                        onSelectNote={onSelectNote}
                      />
                    ))
                  ) : (
                    <div className="knote-sidebar-empty-inline">wiki/ 暂无沉淀页</div>
                  )}
                </div>
              )}
            </section>

            {/* 4. 归档 */}
            <section className="knote-nav-section" data-testid="sidebar-section-archive">
              <button
                type="button"
                className="knote-nav-section-header knote-nav-section-toggle"
                onClick={() => handleToggleSection('archive')}
              >
                <Archive size={12.5} strokeWidth={2} />
                <span>归档</span>
              </button>
              {!collapsedSections.has('archive') && (
                <div className="knote-nav-section-body">
                  {archiveDir?.children && archiveDir.children.length > 0 ? (
                    archiveDir.children.map((child) => (
                      <TreeNode
                        key={child.path}
                        entry={child}
                        depth={0}
                        activePath={activePath}
                        dirtyPaths={dirtyPaths}
                        expandedDirs={expandedDirs}
                        onToggleDir={handleToggleDir}
                        onSelectNote={onSelectNote}
                      />
                    ))
                  ) : (
                    <div className="knote-sidebar-empty-inline">归档/ 为空</div>
                  )}
                </div>
              )}
            </section>

            {/* Remaining root entries (notes/, private/, Attachments/, root notes) */}
            {otherEntries.length > 0 && (
              <section className="knote-nav-section">
                <button
                  type="button"
                  className="knote-nav-section-header knote-nav-section-toggle"
                  onClick={() => handleToggleSection('other')}
                >
                  <Folder size={12.5} strokeWidth={2} />
                  <span>其他文档</span>
                </button>
                {!collapsedSections.has('other') && (
                  <div className="knote-nav-section-body">
                    {otherEntries.map((entry) => (
                      <TreeNode
                        key={entry.path}
                        entry={entry}
                        depth={0}
                        activePath={activePath}
                        dirtyPaths={dirtyPaths}
                        expandedDirs={expandedDirs}
                        onToggleDir={handleToggleDir}
                        onSelectNote={onSelectNote}
                      />
                    ))}
                  </div>
                )}
              </section>
            )}

            {/* 5. 术语纠偏表 */}
            <div className="knote-sidebar-divider" />
            <button
              type="button"
              className="knote-tree-row knote-glossary-nav-btn"
              data-active={glossaryOpen}
              data-testid="open-glossary-btn"
              onClick={onOpenGlossary}
            >
              <Tag size={14} strokeWidth={1.85} style={{ flexShrink: 0, color: 'var(--accent)' }} />
              <span className="knote-ellipsis" style={{ flex: 1, fontWeight: 520 }}>
                术语纠偏表
              </span>
            </button>
          </>
        )}
      </nav>

      {/* Bottom Status Footer */}
      <div
        style={{
          padding: '10px 16px',
          borderTop: '1px solid var(--hairline)',
          display: 'flex',
          alignItems: 'center',
          justifyContent: 'space-between',
          fontSize: 11.5,
          color: 'var(--text-secondary)',
        }}
      >
        <div style={{ display: 'flex', alignItems: 'center', gap: 6 }}>
          <span
            aria-hidden="true"
            style={{
              width: 7,
              height: 7,
              borderRadius: '9999px',
              background: connected ? 'var(--semantic-green)' : 'var(--semantic-red)',
            }}
          />
          <span>{connected ? 'Local-First · 已连接' : '未连接 Core'}</span>
        </div>
        <span style={{ fontFamily: 'var(--font-mono)', fontSize: 10.5, color: 'var(--text-tertiary)' }}>
          V0.1
        </span>
      </div>
    </aside>
  );
}
