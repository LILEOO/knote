import { useEffect, useMemo, useRef, useState } from 'react';
import {
  AlertTriangle,
  Check,
  ChevronDown,
  ChevronRight,
  FileAudio,
  FileCode2,
  FilePlus,
  FileText,
  FileType,
  Folder,
  FolderCode,
  FolderOpen,
  FolderPlus,
  Image as ImageIcon,
  Inbox,
  Lock,
  Moon,
  PanelLeftClose,
  Plus,
  RefreshCw,
  Settings,
  Star,
  Sun,
  Tag,
} from 'lucide-react';
import {
  isTauriRuntime,
  type ProjectManifest,
  type RecentVaultEntry,
  type TreeEntry,
} from '../lib/coreClient';
import { FileContextMenu, VaultBlankContextMenu } from './FileContextMenu';

type SidebarFilter = 'all' | 'spaces';

interface SidebarProps {
  vaultName: string;
  vaultId: string;
  vaultRoot: string;
  recentVaults: RecentVaultEntry[];
  inboxDir: string | null;
  protectedPaths: string[];
  recordingActive: boolean;
  entries: TreeEntry[];
  projects: ProjectManifest[];
  activePath: string | null;
  activeProjectId: string | null;
  glossaryOpen: boolean;
  dirtyPaths: Set<string>;
  connected: boolean;
  loading: boolean;
  collapsed: boolean;
  theme: 'light' | 'dark';
  revealedDir: { path: string; seq: number } | null;
  onToggleTheme: () => void;
  onOpenSettings: () => void;
  onSwitchVault: (vaultRoot: string) => Promise<void>;
  onPickOtherVault: () => Promise<void>;
  onSelectNote: (path: string, opts?: { split?: boolean }) => void;
  onSelectProject: (projectId: string) => void;
  onToggleSpace: (entry: TreeEntry, currentSpace: ProjectManifest | null) => void;
  onRemoveSpaceById: (spaceId: string) => void;
  onOpenProjectSettings: (project: ProjectManifest | null) => void;
  onBindRepo: (entry: TreeEntry, currentSpace: ProjectManifest | null) => void;
  onBackfillSleep: (space: ProjectManifest) => void;
  onToggleEmbeddedCodeDir: (
    space: ProjectManifest,
    entry: TreeEntry,
    enabled: boolean,
  ) => void;
  onToggleInbox: (entry: TreeEntry, enabled: boolean) => void;
  onToggleProtected: (entry: TreeEntry, enabled: boolean) => void;
  onOpenGlossary: () => void;
  onRefresh: () => void;
  onCollapse: () => void;
  onNewNote: (parentDir: string) => void;
  onNewFolder: (parentDir: string) => void;
  onNewFile: (parentDir: string) => void;
  onRenameEntry: (fromPath: string, toPath: string) => void;
  onMoveEntry: (sourcePath: string, targetDir: string) => void;
  onCopyPath: (path: string) => void;
  onCopyWikilink: (entry: TreeEntry) => void;
  onRevealInFinder: (path: string) => void;
  onOpenExternal: (path: string) => void;
  onRequestTrash: (entry: TreeEntry) => void;
}

function isBuiltinProtectedDir(relPath: string): boolean {
  const key = normRelKey(relPath);
  return key === 'notes' || key === 'private';
}

function isCustomProtectedDir(relPath: string, protectedPaths: string[]): boolean {
  const key = normRelKey(relPath);
  return protectedPaths.some((p) => !p.startsWith('/') && normRelKey(p) === key);
}

function normRelKey(s: string): string {
  return s
    .replace(/\\/g, '/')
    .split('/')
    .filter((seg) => seg.length > 0 && seg !== '.')
    .map((seg) => seg.normalize('NFC').toLowerCase())
    .join('/');
}

function parentDirOf(relPath: string): string {
  const idx = relPath.lastIndexOf('/');
  return idx === -1 ? '' : relPath.slice(0, idx);
}

function canDropIntoDir(sourcePath: string | null, targetDir: string): boolean {
  if (!sourcePath) return false;
  const normSrc = normRelKey(sourcePath);
  const normTarget = normRelKey(targetDir);
  const normSrcParent = normRelKey(parentDirOf(sourcePath));
  if (!normSrc) return false;
  if (normTarget === normSrc) return false;
  if (normTarget && normTarget.startsWith(`${normSrc}/`)) return false;
  if (normTarget === normSrcParent) return false;
  return true;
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
  if (/\.(json|ya?ml|toml|ts|tsx|js|jsx|py|rs|go|sh|sql|css|html|xml)$/i.test(name)) {
    return (
      <FileCode2
        size={13.5}
        strokeWidth={1.7}
        style={{
          flexShrink: 0,
          color: isActive ? 'var(--accent)' : 'var(--text-secondary)',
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
  return space.repos.some((r) => r.repo_status === 'missing');
}

function findAncestorSpace(
  relPath: string,
  projects: ProjectManifest[],
): ProjectManifest | null {
  const targetKey = normRelKey(relPath);
  let best: { len: number; space: ProjectManifest } | null = null;
  for (const p of projects) {
    const dirKey = normRelKey(p.vault_dir);
    if (!dirKey || targetKey === dirKey) continue;
    if (targetKey.startsWith(`${dirKey}/`)) {
      if (!best || dirKey.length > best.len) {
        best = { len: dirKey.length, space: p };
      }
    }
  }
  return best?.space ?? null;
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

function InlineRenameInput({
  entry,
  onCommit,
  onCancel,
}: {
  entry: TreeEntry;
  onCommit: (nextName: string) => void;
  onCancel: () => void;
}) {
  const [value, setValue] = useState(entry.name);
  const inputRef = useRef<HTMLInputElement | null>(null);
  const doneRef = useRef(false);

  useEffect(() => {
    const raf = requestAnimationFrame(() => {
      const el = inputRef.current;
      if (!el) return;
      el.focus();
      if (entry.kind === 'file') {
        const dot = el.value.lastIndexOf('.');
        el.setSelectionRange(0, dot > 0 ? dot : el.value.length);
      } else {
        el.select();
      }
    });
    return () => cancelAnimationFrame(raf);
  }, [entry.kind, entry.name]);

  const finishCommit = () => {
    if (doneRef.current) return;
    doneRef.current = true;
    const trimmed = value.trim();
    if (!trimmed || trimmed === entry.name || /[\\/]/.test(trimmed)) {
      onCancel();
      return;
    }
    onCommit(trimmed);
  };

  return (
    <input
      ref={inputRef}
      type="text"
      className="knote-tree-rename-input"
      data-testid="tree-rename-input"
      value={value}
      onClick={(e) => e.stopPropagation()}
      onChange={(e) => setValue(e.target.value)}
      onKeyDown={(e) => {
        if (e.nativeEvent.isComposing) return;
        if (e.key === 'Enter') {
          e.preventDefault();
          e.stopPropagation();
          finishCommit();
        } else if (e.key === 'Escape') {
          e.preventDefault();
          e.stopPropagation();
          doneRef.current = true;
          onCancel();
        }
      }}
      onBlur={() => finishCommit()}
    />
  );
}

function TreeNode({
  entry,
  depth,
  activePath,
  dirtyPaths,
  expandedDirs,
  revealedPath,
  projects,
  spaceByDirKey,
  embeddedDirKeys,
  inboxDirKey,
  protectedPaths,
  renamingPath,
  dragSourceRef,
  dropTargetDir,
  setDropTargetDir,
  onToggleDir,
  onSelectNote,
  onToggleSpace,
  onBindRepo,
  onBackfillSleep,
  onToggleEmbeddedCodeDir,
  onToggleInbox,
  onToggleProtected,
  onNewNote,
  onNewFolder,
  onNewFile,
  onStartRename,
  onCommitRename,
  onCancelRename,
  onMoveEntry,
  onCopyPath,
  onCopyWikilink,
  onRevealInFinder,
  onOpenExternal,
  onRequestTrash,
}: {
  entry: TreeEntry;
  depth: number;
  activePath: string | null;
  dirtyPaths: Set<string>;
  expandedDirs: Set<string>;
  revealedPath: string | null;
  projects: ProjectManifest[];
  spaceByDirKey: Map<string, ProjectManifest>;
  embeddedDirKeys: Set<string>;
  inboxDirKey: string | null;
  protectedPaths: string[];
  renamingPath: string | null;
  dragSourceRef: React.MutableRefObject<string | null>;
  dropTargetDir: string | null;
  setDropTargetDir: (dir: string | null) => void;
  onToggleDir: (path: string) => void;
  onSelectNote: (path: string, opts?: { split?: boolean }) => void;
  onToggleSpace: (entry: TreeEntry, currentSpace: ProjectManifest | null) => void;
  onBindRepo: (entry: TreeEntry, currentSpace: ProjectManifest | null) => void;
  onBackfillSleep: (space: ProjectManifest) => void;
  onToggleEmbeddedCodeDir: (
    space: ProjectManifest,
    entry: TreeEntry,
    enabled: boolean,
  ) => void;
  onToggleInbox: (entry: TreeEntry, enabled: boolean) => void;
  onToggleProtected: (entry: TreeEntry, enabled: boolean) => void;
  onNewNote: (parentDir: string) => void;
  onNewFolder: (parentDir: string) => void;
  onNewFile: (parentDir: string) => void;
  onStartRename: (entry: TreeEntry) => void;
  onCommitRename: (entry: TreeEntry, nextName: string) => void;
  onCancelRename: () => void;
  onMoveEntry: (sourcePath: string, targetDir: string) => void;
  onCopyPath: (path: string) => void;
  onCopyWikilink: (entry: TreeEntry) => void;
  onRevealInFinder: (path: string) => void;
  onOpenExternal: (path: string) => void;
  onRequestTrash: (entry: TreeEntry) => void;
}) {
  const isDir = entry.kind === 'dir';
  const isExpanded = expandedDirs.has(entry.path);
  const isActive = activePath === entry.path;
  const isDirty = dirtyPaths.has(entry.path);
  const isRenaming = renamingPath === entry.path;
  const entryKey = normRelKey(entry.path);
  const directSpace = isDir ? (spaceByDirKey.get(entryKey) ?? null) : null;
  const parentSpace = isDir && !directSpace ? findAncestorSpace(entry.path, projects) : null;
  const isEmbeddedCodeDir = isDir && embeddedDirKeys.has(entryKey);
  const isInboxDir = isDir && inboxDirKey !== null && entryKey === inboxDirKey;
  const isBuiltinProtected = isDir && isBuiltinProtectedDir(entry.path);
  const isCustomProtected = isDir && isCustomProtectedDir(entry.path, protectedPaths);
  const repoCount = directSpace?.repos.length ?? 0;
  const warn = directSpace ? hasSpaceWarning(directSpace) : false;
  const isDropTarget = isDir && dropTargetDir === entry.path;

  const displayName =
    entry.kind === 'file' ? entry.name.replace(/\.md$/i, '') : entry.name;

  return (
    <div>
      <FileContextMenu
        entry={entry}
        space={directSpace}
        parentSpace={parentSpace}
        isEmbeddedCodeDir={isEmbeddedCodeDir}
        isInboxDir={isInboxDir}
        isCustomProtected={isCustomProtected}
        isBuiltinProtected={isBuiltinProtected}
        onToggleSpace={onToggleSpace}
        onBindRepo={onBindRepo}
        onBackfillSleep={onBackfillSleep}
        onToggleEmbeddedCodeDir={onToggleEmbeddedCodeDir}
        onToggleInbox={onToggleInbox}
        onToggleProtected={onToggleProtected}
        onOpenNote={onSelectNote}
        onNewNote={onNewNote}
        onNewFolder={onNewFolder}
        onNewFile={onNewFile}
        onRename={onStartRename}
        onCopyPath={onCopyPath}
        onCopyWikilink={onCopyWikilink}
        onRevealInFinder={onRevealInFinder}
        onOpenExternal={onOpenExternal}
        onTrash={onRequestTrash}
      >
        <div
          role="button"
          tabIndex={0}
          draggable={!isRenaming}
          className="knote-tree-row"
          data-active={isActive}
          data-space={directSpace ? 'true' : undefined}
          data-revealed={revealedPath === entry.path ? 'true' : undefined}
          data-drop-target={isDropTarget ? 'true' : undefined}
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
            if (isRenaming) return;
            if (isDir) {
              onToggleDir(entry.path);
            } else {
              onSelectNote(entry.path);
            }
          }}
          onKeyDown={(e) => {
            if (isRenaming) return;
            if (e.key === 'Enter' && e.target === e.currentTarget) {
              e.preventDefault();
              onStartRename(entry);
            } else if (e.key === ' ' && e.target === e.currentTarget) {
              e.preventDefault();
              if (isDir) onToggleDir(entry.path);
              else onSelectNote(entry.path);
            }
          }}
          onDragStart={(e) => {
            dragSourceRef.current = entry.path;
            e.dataTransfer.setData('text/plain', entry.path);
            e.dataTransfer.effectAllowed = 'move';
          }}
          onDragEnd={() => {
            dragSourceRef.current = null;
            setDropTargetDir(null);
          }}
          onDragOver={(e) => {
            if (!isDir) return;
            const src = dragSourceRef.current;
            if (!canDropIntoDir(src, entry.path)) return;
            e.preventDefault();
            e.stopPropagation();
            e.dataTransfer.dropEffect = 'move';
            if (dropTargetDir !== entry.path) {
              setDropTargetDir(entry.path);
            }
          }}
          onDragLeave={(e) => {
            if (!isDir) return;
            if (e.currentTarget.contains(e.relatedTarget as Node | null)) return;
            if (dropTargetDir === entry.path) {
              setDropTargetDir(null);
            }
          }}
          onDrop={(e) => {
            if (!isDir) return;
            const src = dragSourceRef.current || e.dataTransfer.getData('text/plain');
            setDropTargetDir(null);
            dragSourceRef.current = null;
            if (!canDropIntoDir(src, entry.path)) return;
            e.preventDefault();
            e.stopPropagation();
            onMoveEntry(src, entry.path);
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
              {isEmbeddedCodeDir ? (
                <FolderCode
                  size={14}
                  strokeWidth={1.8}
                  style={{ flexShrink: 0, color: 'var(--text-secondary)' }}
                />
              ) : isExpanded ? (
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
          {isRenaming ? (
            <InlineRenameInput
              entry={entry}
              onCommit={(nextName) => onCommitRename(entry, nextName)}
              onCancel={onCancelRename}
            />
          ) : (
            <span className="knote-ellipsis" style={{ flex: 1 }}>
              {displayName}
            </span>
          )}
          {directSpace && !isRenaming && (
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
          {isInboxDir && !isRenaming && (
            <Inbox
              size={11.5}
              strokeWidth={1.9}
              data-testid={`inbox-badge-${entry.path}`}
              aria-label="收件箱"
              style={{ flexShrink: 0, color: 'var(--accent)', opacity: 0.9 }}
            />
          )}
          {entry.readonly_protected && !isRenaming && (
            <Lock
              size={11}
              strokeWidth={1.9}
              data-testid={`lock-icon-${entry.path}`}
              aria-label="只读保护区"
              style={{ flexShrink: 0, color: 'var(--semantic-orange)', opacity: 0.9 }}
            />
          )}
          {isDirty && !isRenaming && (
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
        </div>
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
              revealedPath={revealedPath}
              projects={projects}
              spaceByDirKey={spaceByDirKey}
              embeddedDirKeys={embeddedDirKeys}
              inboxDirKey={inboxDirKey}
              protectedPaths={protectedPaths}
              renamingPath={renamingPath}
              dragSourceRef={dragSourceRef}
              dropTargetDir={dropTargetDir}
              setDropTargetDir={setDropTargetDir}
              onToggleDir={onToggleDir}
              onSelectNote={onSelectNote}
              onToggleSpace={onToggleSpace}
              onBindRepo={onBindRepo}
              onBackfillSleep={onBackfillSleep}
              onToggleEmbeddedCodeDir={onToggleEmbeddedCodeDir}
              onToggleInbox={onToggleInbox}
              onToggleProtected={onToggleProtected}
              onNewNote={onNewNote}
              onNewFolder={onNewFolder}
              onNewFile={onNewFile}
              onStartRename={onStartRename}
              onCommitRename={onCommitRename}
              onCancelRename={onCancelRename}
              onMoveEntry={onMoveEntry}
              onCopyPath={onCopyPath}
              onCopyWikilink={onCopyWikilink}
              onRevealInFinder={onRevealInFinder}
              onOpenExternal={onOpenExternal}
              onRequestTrash={onRequestTrash}
            />
          ))}
        </div>
      )}
    </div>
  );
}

export function Sidebar({
  vaultName,
  vaultId,
  vaultRoot,
  recentVaults,
  inboxDir,
  protectedPaths,
  recordingActive,
  entries,
  projects,
  activePath,
  activeProjectId,
  glossaryOpen,
  dirtyPaths,
  connected,
  loading,
  collapsed,
  theme,
  revealedDir,
  onToggleTheme,
  onOpenSettings,
  onSwitchVault,
  onPickOtherVault,
  onSelectNote,
  onSelectProject,
  onToggleSpace,
  onRemoveSpaceById,
  onOpenProjectSettings,
  onBindRepo,
  onBackfillSleep,
  onToggleEmbeddedCodeDir,
  onToggleInbox,
  onToggleProtected,
  onOpenGlossary,
  onRefresh,
  onCollapse,
  onNewNote,
  onNewFolder,
  onNewFile,
  onRenameEntry,
  onMoveEntry,
  onCopyPath,
  onCopyWikilink,
  onRevealInFinder,
  onOpenExternal,
  onRequestTrash,
}: SidebarProps) {
  const [filter, setFilter] = useState<SidebarFilter>('all');
  const [collapsedDirs, setCollapsedDirs] = useState<Set<string>>(new Set());
  const [collapsedSpaces, setCollapsedSpaces] = useState<Set<string>>(new Set());
  const [renamingPath, setRenamingPath] = useState<string | null>(null);
  const [dropTargetDir, setDropTargetDir] = useState<string | null>(null);
  const [revealedPath, setRevealedPath] = useState<string | null>(null);
  const [vaultMenuOpen, setVaultMenuOpen] = useState(false);
  const [manualVaultPathOpen, setManualVaultPathOpen] = useState(false);
  const [manualVaultPath, setManualVaultPath] = useState('');
  const dragSourceRef = useRef<string | null>(null);
  const vaultMenuRef = useRef<HTMLDivElement | null>(null);

  useEffect(() => {
    if (!vaultMenuOpen) return;
    const onDocDown = (e: MouseEvent) => {
      if (vaultMenuRef.current && !vaultMenuRef.current.contains(e.target as Node)) {
        setVaultMenuOpen(false);
        setManualVaultPathOpen(false);
      }
    };
    const onEsc = (e: KeyboardEvent) => {
      if (e.key === 'Escape') {
        setVaultMenuOpen(false);
        setManualVaultPathOpen(false);
      }
    };
    window.addEventListener('mousedown', onDocDown);
    window.addEventListener('keydown', onEsc);
    return () => {
      window.removeEventListener('mousedown', onDocDown);
      window.removeEventListener('keydown', onEsc);
    };
  }, [vaultMenuOpen]);

  useEffect(() => {
    if (!revealedDir?.path) return;
    setFilter('all');
    const parts = revealedDir.path.split('/').filter(Boolean);
    const ancestors = new Set<string>();
    for (let i = 0; i < parts.length; i += 1) {
      ancestors.add(parts.slice(0, i + 1).join('/'));
    }
    setCollapsedDirs((prev) => {
      let changed = false;
      const next = new Set(prev);
      for (const a of ancestors) {
        if (next.delete(a)) changed = true;
      }
      return changed ? next : prev;
    });
    setRevealedPath(revealedDir.path);
    const raf = requestAnimationFrame(() => {
      const target = document.querySelector<HTMLElement>(
        `[data-testid="tree-item-${CSS.escape(revealedDir.path)}"]`,
      );
      target?.scrollIntoView({ block: 'nearest', behavior: 'smooth' });
    });
    const timer = window.setTimeout(() => {
      setRevealedPath((curr) => (curr === revealedDir.path ? null : curr));
    }, 1400);
    return () => {
      cancelAnimationFrame(raf);
      window.clearTimeout(timer);
    };
  }, [revealedDir]);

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

  const inboxDirKey = inboxDir ? normRelKey(inboxDir) : null;

  const embeddedDirKeys = useMemo(() => {
    const set = new Set<string>();
    for (const p of projects) {
      for (const r of p.repos) {
        if (r.kind === 'embedded' && r.repo_status !== 'missing') {
          set.add(normRelKey(r.path));
        }
      }
    }
    return set;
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

  const handleCommitRename = (entry: TreeEntry, nextName: string) => {
    setRenamingPath(null);
    const parent = parentDirOf(entry.path);
    const nextPath = parent ? `${parent}/${nextName}` : nextName;
    if (nextPath !== entry.path) {
      onRenameEntry(entry.path, nextPath);
    }
  };

  const targetCreateDir = activePath ? parentDirOf(activePath) : '';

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

        <div style={{ display: 'flex', alignItems: 'center', gap: 1 }}>
          <button
            type="button"
            className="knote-btn knote-btn-icon"
            title="新建笔记 (⌘N)"
            aria-label="新建笔记"
            data-testid="new-note-btn"
            onClick={() => onNewNote(targetCreateDir)}
          >
            <FilePlus size={14} strokeWidth={1.85} />
          </button>
          <button
            type="button"
            className="knote-btn knote-btn-icon"
            title="新建文件夹 (⌘⇧N)"
            aria-label="新建文件夹"
            data-testid="new-folder-btn"
            onClick={() => onNewFolder(targetCreateDir)}
          >
            <FolderPlus size={14} strokeWidth={1.85} />
          </button>
          <button
            type="button"
            className="knote-btn knote-btn-icon"
            title="刷新目录"
            aria-label="刷新目录"
            onClick={onRefresh}
          >
            <RefreshCw size={13.5} strokeWidth={1.8} />
          </button>
          <button
            type="button"
            className="knote-btn knote-btn-icon"
            title="收起侧栏 (⌘B)"
            aria-label="收起侧栏"
            onClick={onCollapse}
          >
            <PanelLeftClose size={14.5} strokeWidth={1.75} />
          </button>
        </div>
      </div>

      {/* Vault Switcher Dropdown Row */}
      <div className="knote-sidebar-vault-row" ref={vaultMenuRef} style={{ position: 'relative' }}>
        <button
          type="button"
          className="knote-vault-switcher-btn"
          data-testid="vault-switcher-trigger"
          aria-haspopup="menu"
          aria-expanded={vaultMenuOpen}
          title={vaultRoot || vaultName}
          onClick={() => {
            setVaultMenuOpen((prev) => !prev);
            setManualVaultPathOpen(false);
          }}
        >
          <span className="knote-ellipsis" style={{ flex: 1, textAlign: 'left' }}>
            {vaultName || 'Vault'}
          </span>
          <ChevronDown size={12} strokeWidth={2} style={{ flexShrink: 0, opacity: 0.65 }} />
        </button>
        <button
          type="button"
          className="knote-btn knote-btn-icon knote-sidebar-bind-btn"
          title="绑定代码仓 / 管理空间"
          aria-label="绑定项目"
          data-testid="add-project-binding-btn"
          onClick={() => onOpenProjectSettings(null)}
        >
          <Plus size={12.5} strokeWidth={2.1} />
        </button>

        {vaultMenuOpen && (
          <div
            className="knote-vault-popover"
            role="menu"
            data-testid="vault-switcher-menu"
          >
            <div className="knote-vault-popover-label">最近打开的 Vault</div>
            {recentVaults.length === 0 ? (
              <div className="knote-vault-popover-empty">
                {vaultName}
              </div>
            ) : (
              recentVaults.map((v) => {
                const isCurrent =
                  (vaultId && v.vault_id === vaultId) ||
                  (vaultRoot && v.path === vaultRoot);
                return (
                  <button
                    key={v.vault_id || v.path}
                    type="button"
                    role="menuitem"
                    disabled={recordingActive && !isCurrent}
                    className="knote-vault-popover-item"
                    data-active={isCurrent}
                    data-testid={`vault-switcher-item-${v.vault_id}`}
                    title={v.path}
                    onClick={() => {
                      setVaultMenuOpen(false);
                      if (!isCurrent) {
                        void onSwitchVault(v.path).catch(() => {
                          // Error banner is surfaced by AppShell.handleSwitchVault.
                        });
                      }
                    }}
                  >
                    <div className="knote-vault-popover-item-main">
                      <span className="knote-ellipsis" style={{ fontWeight: isCurrent ? 600 : 500 }}>
                        {v.name}
                      </span>
                      <span className="knote-vault-popover-path knote-ellipsis">
                        {v.path}
                      </span>
                    </div>
                    {isCurrent && <Check size={13} strokeWidth={2.4} style={{ color: 'var(--accent)', flexShrink: 0 }} />}
                  </button>
                );
              })
            )}
            <div className="knote-context-menu-sep" style={{ margin: '5px 4px' }} />
            {!manualVaultPathOpen ? (
              <button
                type="button"
                role="menuitem"
                disabled={recordingActive}
                className="knote-vault-popover-item"
                data-testid="vault-switcher-open-other"
                onClick={() => {
                  if (isTauriRuntime()) {
                    setVaultMenuOpen(false);
                    void onPickOtherVault();
                  } else {
                    setManualVaultPathOpen(true);
                    setManualVaultPath('');
                  }
                }}
              >
                <FolderOpen size={13} strokeWidth={1.85} style={{ color: 'var(--accent)', flexShrink: 0 }} />
                <span>打开其他 Vault…</span>
              </button>
            ) : (
              <div className="knote-vault-popover-form">
                <input
                  type="text"
                  className="knote-input"
                  data-testid="vault-switcher-path-input"
                  style={{ fontSize: 12, padding: '5px 8px', fontFamily: 'var(--font-mono)' }}
                  placeholder="/path/to/another/vault"
                  value={manualVaultPath}
                  autoFocus
                  onChange={(e) => setManualVaultPath(e.target.value)}
                  onKeyDown={(e) => {
                    if (e.key === 'Enter' && manualVaultPath.trim()) {
                      e.preventDefault();
                      const next = manualVaultPath.trim();
                      setVaultMenuOpen(false);
                      setManualVaultPathOpen(false);
                      void onSwitchVault(next).catch(() => {
                        // Error banner is surfaced by AppShell.handleSwitchVault.
                      });
                    }
                  }}
                />
                <button
                  type="button"
                  className="knote-btn knote-btn-primary"
                  data-testid="vault-switcher-open-submit"
                  disabled={!manualVaultPath.trim() || recordingActive}
                  style={{ padding: '4px 10px', fontSize: 12 }}
                  onClick={() => {
                    const next = manualVaultPath.trim();
                    setVaultMenuOpen(false);
                    setManualVaultPathOpen(false);
                    void onSwitchVault(next).catch(() => {
                      // Error banner is surfaced by AppShell.handleSwitchVault.
                    });
                  }}
                >
                  切换
                </button>
              </div>
            )}
            {recordingActive && (
              <div className="knote-vault-popover-warn">
                录音进行中，请先停止后再切换 Vault
              </div>
            )}
          </div>
        )}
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
            onClick={() => {
              setRenamingPath(null);
              setFilter('all');
            }}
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
            onClick={() => {
              setRenamingPath(null);
              setFilter('spaces');
            }}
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

      {/* Single Obsidian-style Real File Tree with blank-area context menu & root drop zone */}
      <VaultBlankContextMenu
        onNewNote={onNewNote}
        onNewFolder={onNewFolder}
        onNewFile={onNewFile}
        onRevealVault={() => onRevealInFinder('')}
      >
        <nav
          data-testid="vault-tree"
          className="knote-sidebar-nav"
          data-drop-target={dropTargetDir === '' ? 'true' : undefined}
          onDragOver={(e) => {
            const src = dragSourceRef.current;
            if (!canDropIntoDir(src, '')) return;
            e.preventDefault();
            e.dataTransfer.dropEffect = 'move';
            if (dropTargetDir !== '') {
              setDropTargetDir('');
            }
          }}
          onDragLeave={(e) => {
            if (e.currentTarget.contains(e.relatedTarget as Node | null)) return;
            if (dropTargetDir === '') {
              setDropTargetDir(null);
            }
          }}
          onDrop={(e) => {
            const src = dragSourceRef.current || e.dataTransfer.getData('text/plain');
            setDropTargetDir(null);
            dragSourceRef.current = null;
            if (!canDropIntoDir(src, '')) return;
            e.preventDefault();
            onMoveEntry(src, '');
          }}
        >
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
                    revealedPath={revealedPath}
                    projects={projects}
                    spaceByDirKey={spaceByDirKey}
                    embeddedDirKeys={embeddedDirKeys}
                    inboxDirKey={inboxDirKey}
                    protectedPaths={protectedPaths}
                    renamingPath={renamingPath}
                    dragSourceRef={dragSourceRef}
                    dropTargetDir={dropTargetDir}
                    setDropTargetDir={setDropTargetDir}
                    onToggleDir={handleToggleDir}
                    onSelectNote={onSelectNote}
                    onToggleSpace={onToggleSpace}
                    onBindRepo={onBindRepo}
                    onBackfillSleep={onBackfillSleep}
                    onToggleEmbeddedCodeDir={onToggleEmbeddedCodeDir}
                    onToggleInbox={onToggleInbox}
                    onToggleProtected={onToggleProtected}
                    onNewNote={onNewNote}
                    onNewFolder={onNewFolder}
                    onNewFile={onNewFile}
                    onStartRename={(e) => setRenamingPath(e.path)}
                    onCommitRename={handleCommitRename}
                    onCancelRename={() => setRenamingPath(null)}
                    onMoveEntry={onMoveEntry}
                    onCopyPath={onCopyPath}
                    onCopyWikilink={onCopyWikilink}
                    onRevealInFinder={onRevealInFinder}
                    onOpenExternal={onOpenExternal}
                    onRequestTrash={onRequestTrash}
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
                const canRename = !isMissing && dirEntry !== null;
                const isRenaming = canRename && renamingPath === space.vault_dir;

                return (
                  <div key={space.id} className="knote-space-group">
                    <FileContextMenu
                      entry={syntheticEntry}
                      space={space}
                      onToggleSpace={(_e, cur) => {
                        if (cur) onRemoveSpaceById(cur.id);
                      }}
                      onBindRepo={onBindRepo}
                      onBackfillSleep={onBackfillSleep}
                      onOpenNote={onSelectNote}
                      onNewNote={onNewNote}
                      onNewFolder={onNewFolder}
                      onNewFile={onNewFile}
                      onRename={canRename ? (e) => setRenamingPath(e.path) : undefined}
                      onCopyPath={onCopyPath}
                      onRevealInFinder={onRevealInFinder}
                      onTrash={onRequestTrash}
                    >
                      <div
                        role="button"
                        tabIndex={0}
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
                          if (isRenaming) return;
                          onSelectProject(space.id);
                          handleToggleSpaceExpand(space.id);
                        }}
                        onKeyDown={(e) => {
                          if (isRenaming) return;
                          if (e.key === 'Enter' && e.target === e.currentTarget && canRename) {
                            e.preventDefault();
                            setRenamingPath(syntheticEntry.path);
                          } else if (e.key === ' ' && e.target === e.currentTarget) {
                            e.preventDefault();
                            onSelectProject(space.id);
                            handleToggleSpaceExpand(space.id);
                          }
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
                        {isRenaming ? (
                          <InlineRenameInput
                            entry={syntheticEntry}
                            onCommit={(nextName) => handleCommitRename(syntheticEntry, nextName)}
                            onCancel={() => setRenamingPath(null)}
                          />
                        ) : (
                          <>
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
                          </>
                        )}
                      </div>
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
                            revealedPath={revealedPath}
                            projects={projects}
                            spaceByDirKey={spaceByDirKey}
                            embeddedDirKeys={embeddedDirKeys}
                            inboxDirKey={inboxDirKey}
                            protectedPaths={protectedPaths}
                            renamingPath={renamingPath}
                            dragSourceRef={dragSourceRef}
                            dropTargetDir={dropTargetDir}
                            setDropTargetDir={setDropTargetDir}
                            onToggleDir={handleToggleDir}
                            onSelectNote={onSelectNote}
                            onToggleSpace={onToggleSpace}
                            onBindRepo={onBindRepo}
                            onBackfillSleep={onBackfillSleep}
                            onToggleEmbeddedCodeDir={onToggleEmbeddedCodeDir}
                            onToggleInbox={onToggleInbox}
                            onToggleProtected={onToggleProtected}
                            onNewNote={onNewNote}
                            onNewFolder={onNewFolder}
                            onNewFile={onNewFile}
                            onStartRename={(e) => setRenamingPath(e.path)}
                            onCommitRename={handleCommitRename}
                            onCancelRename={() => setRenamingPath(null)}
                            onMoveEntry={onMoveEntry}
                            onCopyPath={onCopyPath}
                            onCopyWikilink={onCopyWikilink}
                            onRevealInFinder={onRevealInFinder}
                            onOpenExternal={onOpenExternal}
                            onRequestTrash={onRequestTrash}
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
      </VaultBlankContextMenu>

      {/* Bottom Status & Utility Footer (Theme + Settings moved here to declutter topbar) */}
      <div className="knote-sidebar-footer">
        <div className="knote-sidebar-status" title={connected ? 'Local-First · 已连接 Core' : '未连接 Core'}>
          <span
            aria-hidden="true"
            style={{
              width: 7,
              height: 7,
              borderRadius: '9999px',
              background: connected ? 'var(--semantic-green)' : 'var(--semantic-red)',
              flexShrink: 0,
            }}
          />
          <span className="knote-ellipsis">
            {connected ? 'Local-First' : '未连接 Core'}
          </span>
        </div>

        <div className="knote-sidebar-footer-actions">
          <button
            type="button"
            className="knote-btn knote-btn-icon"
            data-testid="theme-toggle"
            title={theme === 'light' ? '切换深色外观' : '切换浅色外观'}
            aria-label={theme === 'light' ? '切换深色外观' : '切换浅色外观'}
            onClick={onToggleTheme}
          >
            {theme === 'light' ? (
              <Moon size={14} strokeWidth={1.75} />
            ) : (
              <Sun size={14} strokeWidth={1.75} />
            )}
          </button>
          <button
            type="button"
            className="knote-btn knote-btn-icon"
            data-testid="settings-trigger"
            title="设置 (⌘,)"
            aria-label="打开设置"
            onClick={onOpenSettings}
          >
            <Settings size={14} strokeWidth={1.75} />
          </button>
        </div>
      </div>
    </aside>
  );
}
