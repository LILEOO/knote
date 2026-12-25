import { useMemo, useState } from 'react';
import {
  AlertTriangle,
  ChevronRight,
  FileAudio,
  FileText,
  FileType,
  Folder,
  FolderOpen,
  Image as ImageIcon,
  Lock,
  PanelLeftClose,
  Plus,
  RefreshCw,
  Star,
  Tag,
} from 'lucide-react';
import type { ProjectManifest, TreeEntry } from '../lib/coreClient';
import { FileContextMenu } from './FileContextMenu';

type SidebarFilter = 'all' | 'spaces';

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
  onSelectNote: (path: string, opts?: { split?: boolean }) => void;
  onSelectProject: (projectId: string) => void;
  onToggleSpace: (entry: TreeEntry, currentSpace: ProjectManifest | null) => void;
  onRemoveSpaceById: (spaceId: string) => void;
  onOpenProjectSettings: (project: ProjectManifest | null) => void;
  onOpenGlossary: () => void;
  onRefresh: () => void;
  onCollapse: () => void;
}

function normRelKey(s: string): string {
  return s
    .replace(/\\/g, '/')
    .split('/')
    .filter((seg) => seg.length > 0 && seg !== '.')
    .map((seg) => seg.normalize('NFC').toLowerCase())
    .join('/');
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

function hasSpaceWarning(space: ProjectManifest): boolean {
  if (space.dir_status === 'missing') return true;
  return space.repos.some(
    (r) => r.repo_status === 'missing' || r.repo_status === 'not_git_repo',
  );
}

function findNestedEntry(entries: TreeEntry[], relPath: string): TreeEntry | null {
  const target = normRelKey(relPath);
  for (const e of entries) {
    if (normRelKey(e.path) === target) return e;
    if (e.kind === 'dir' && e.children) {
      const found = findNestedEntry(e.children, relPath);
      if (found) return found;
    }
  }
  return null;
}

function TreeNode({
  entry,
  depth,
  activePath,
  dirtyPaths,
  expandedDirs,
  spaceByDirKey,
  onToggleDir,
  onSelectNote,
  onToggleSpace,
}: {
  entry: TreeEntry;
  depth: number;
  activePath: string | null;
  dirtyPaths: Set<string>;
  expandedDirs: Set<string>;
  spaceByDirKey: Map<string, ProjectManifest>;
  onToggleDir: (path: string) => void;
  onSelectNote: (path: string, opts?: { split?: boolean }) => void;
  onToggleSpace: (entry: TreeEntry, currentSpace: ProjectManifest | null) => void;
}) {
  const isDir = entry.kind === 'dir';
  const isExpanded = expandedDirs.has(entry.path);
  const isActive = activePath === entry.path;
  const isDirty = dirtyPaths.has(entry.path);
  const directSpace = isDir ? (spaceByDirKey.get(normRelKey(entry.path)) ?? null) : null;
  const repoCount = directSpace?.repos.length ?? 0;
  const warn = directSpace ? hasSpaceWarning(directSpace) : false;

  const displayName =
    entry.kind === 'file' ? entry.name.replace(/\.md$/i, '') : entry.name;

  return (
    <div>
      <FileContextMenu
        entry={entry}
        space={directSpace}
        onToggleSpace={onToggleSpace}
        onOpenNote={onSelectNote}
      >
        <button
          type="button"
          className="knote-tree-row"
          data-active={isActive}
          data-space={directSpace ? 'true' : undefined}
          data-testid={`tree-item-${entry.path}`}
          style={{ paddingLeft: `${8 + depth * 12}px` }}
          title={
            directSpace
              ? `${entry.path}（沉淀空间${repoCount > 0 ? ` · ${repoCount} 个代码仓` : ''}）`
              : entry.readonly_protected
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
          {directSpace && (
            <span className="knote-space-indicators">
              {repoCount > 0 && (
                <span className="knote-space-repo-count" title={`关联 ${repoCount} 个代码仓`}>
                  {repoCount}仓
                </span>
              )}
              {warn && (
                <span
                  className="knote-sidebar-mini-dot is-warn"
                  title={
                    directSpace.dir_status === 'missing'
                      ? '原目录已失联'
                      : '关联代码仓状态异常'
                  }
                />
              )}
              <Star
                size={11}
                strokeWidth={2}
                fill="currentColor"
                className="knote-space-star"
                data-testid={`space-star-${entry.path}`}
                aria-label="沉淀空间"
              />
            </span>
          )}
          {entry.readonly_protected && !directSpace && (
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
      </FileContextMenu>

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
              spaceByDirKey={spaceByDirKey}
              onToggleDir={onToggleDir}
              onSelectNote={onSelectNote}
              onToggleSpace={onToggleSpace}
            />
          ))}
        </div>
      )}
    </div>
  );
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
  onToggleSpace,
  onRemoveSpaceById,
  onOpenProjectSettings,
  onOpenGlossary,
  onRefresh,
  onCollapse,
}: SidebarProps) {
  const [filter, setFilter] = useState<SidebarFilter>('all');
  const [collapsedDirs, setCollapsedDirs] = useState<Set<string>>(new Set());
  const [collapsedSpaces, setCollapsedSpaces] = useState<Set<string>>(new Set());

  const visibleEntries = useMemo(
    () => entries.filter((e) => e.name !== '.agent-kb'),
    [entries],
  );

  const spaceByDirKey = useMemo(() => {
    const map = new Map<string, ProjectManifest>();
    for (const p of projects) {
      map.set(normRelKey(p.vault_dir), p);
    }
    return map;
  }, [projects]);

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
    collect(visibleEntries);
    return out;
  }, [visibleEntries, collapsedDirs]);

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

  const handleToggleSpaceExpand = (id: string) => {
    setCollapsedSpaces((prev) => {
      const next = new Set(prev);
      if (next.has(id)) {
        next.delete(id);
      } else {
        next.add(id);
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
            title="绑定代码仓 / 管理空间"
            aria-label="绑定项目"
            data-testid="add-project-binding-btn"
            onClick={() => onOpenProjectSettings(null)}
          >
            <Plus size={14} strokeWidth={2} />
          </button>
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

      {/* 0ms Instant Filter Capsule: 全部文件 / ★沉淀空间 (N) */}
      <div className="knote-sidebar-filter-wrap">
        <div
          className="knote-sidebar-filter"
          role="tablist"
          aria-label="文件树筛选"
        >
          <button
            type="button"
            role="tab"
            aria-selected={filter === 'all'}
            className="knote-sidebar-filter-btn"
            data-active={filter === 'all'}
            data-testid="sidebar-filter-all"
            onClick={() => setFilter('all')}
          >
            全部文件
          </button>
          <button
            type="button"
            role="tab"
            aria-selected={filter === 'spaces'}
            className="knote-sidebar-filter-btn"
            data-active={filter === 'spaces'}
            data-testid="sidebar-filter-spaces"
            onClick={() => setFilter('spaces')}
          >
            <Star
              size={11}
              strokeWidth={2}
              fill={filter === 'spaces' ? 'currentColor' : 'none'}
              style={{
                color: filter === 'spaces' ? 'var(--accent)' : 'var(--text-tertiary)',
                flexShrink: 0,
              }}
            />
            <span>沉淀空间 ({projects.length})</span>
          </button>
        </div>
      </div>

      {/* Single Obsidian-style Real File Tree */}
      <nav data-testid="vault-tree" className="knote-sidebar-nav">
        {loading && visibleEntries.length === 0 ? (
          <div className="knote-sidebar-empty">正在读取 Vault…</div>
        ) : filter === 'all' ? (
          visibleEntries.length === 0 ? (
            <div className="knote-sidebar-empty">当前 Vault 为空</div>
          ) : (
            <div className="knote-nav-section-body">
              {visibleEntries.map((entry) => (
                <TreeNode
                  key={entry.path}
                  entry={entry}
                  depth={0}
                  activePath={activePath}
                  dirtyPaths={dirtyPaths}
                  expandedDirs={expandedDirs}
                  spaceByDirKey={spaceByDirKey}
                  onToggleDir={handleToggleDir}
                  onSelectNote={onSelectNote}
                  onToggleSpace={onToggleSpace}
                />
              ))}
            </div>
          )
        ) : projects.length === 0 ? (
          <div className="knote-sidebar-empty" data-testid="sidebar-spaces-empty">
            暂无已标记的沉淀空间。
            <br />
            在「全部文件」中右键任意文件夹即可设为特殊文件夹。
          </div>
        ) : (
          <div className="knote-nav-section-body" data-testid="sidebar-spaces-list">
            {projects.map((space) => {
              const isExpanded = !collapsedSpaces.has(space.id);
              const isSelected = activeProjectId === space.id;
              const isMissing = space.dir_status === 'missing';
              const dirEntry = isMissing
                ? null
                : findNestedEntry(visibleEntries, space.vault_dir);
              const repoCount = space.repos.length;
              const warn = hasSpaceWarning(space);
              const syntheticEntry: TreeEntry = dirEntry ?? {
                name: space.display_name,
                path: space.vault_dir,
                kind: 'dir',
              };
              const parentHint = space.vault_dir.includes('/')
                ? space.vault_dir
                : null;

              return (
                <div key={space.id} className="knote-space-group">
                  <FileContextMenu
                    entry={syntheticEntry}
                    space={space}
                    onToggleSpace={(_e, cur) => {
                      if (cur) onRemoveSpaceById(cur.id);
                    }}
                    onOpenNote={onSelectNote}
                  >
                    <button
                      type="button"
                      className="knote-tree-row"
                      data-active={isSelected && !activePath}
                      data-space="true"
                      data-testid={`space-item-${space.vault_dir}`}
                      title={
                        isMissing
                          ? `${space.vault_dir}（原目录已失联）`
                          : space.vault_dir
                      }
                      onClick={() => {
                        onSelectProject(space.id);
                        handleToggleSpaceExpand(space.id);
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
                      {isMissing ? (
                        <AlertTriangle
                          size={13.5}
                          strokeWidth={1.9}
                          style={{ flexShrink: 0, color: 'var(--semantic-orange)' }}
                        />
                      ) : (
                        <Folder
                          size={14}
                          strokeWidth={1.8}
                          style={{ flexShrink: 0, color: 'var(--accent)' }}
                        />
                      )}
                      <div className="knote-space-row-label">
                        <span className="knote-ellipsis" style={{ fontWeight: 540 }}>
                          {space.display_name}
                        </span>
                        {parentHint && (
                          <span className="knote-space-path-hint knote-ellipsis">
                            {parentHint}
                          </span>
                        )}
                      </div>
                      <span className="knote-space-indicators">
                        {repoCount > 0 && (
                          <span className="knote-space-repo-count">{repoCount}仓</span>
                        )}
                        {warn && (
                          <span
                            className="knote-sidebar-mini-dot is-warn"
                            title={isMissing ? '原目录已失联' : '关联代码仓状态异常'}
                          />
                        )}
                        <Star
                          size={11}
                          strokeWidth={2}
                          fill="currentColor"
                          className="knote-space-star"
                          aria-label="沉淀空间"
                        />
                      </span>
                    </button>
                  </FileContextMenu>

                  {isExpanded && !isMissing && dirEntry?.children && (
                    <div className="knote-space-children">
                      {dirEntry.children.map((child) => (
                        <TreeNode
                          key={child.path}
                          entry={child}
                          depth={1}
                          activePath={activePath}
                          dirtyPaths={dirtyPaths}
                          expandedDirs={expandedDirs}
                          spaceByDirKey={spaceByDirKey}
                          onToggleDir={handleToggleDir}
                          onSelectNote={onSelectNote}
                          onToggleSpace={onToggleSpace}
                        />
                      ))}
                    </div>
                  )}
                </div>
              );
            })}
          </div>
        )}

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
      </div>
    </aside>
  );
}
