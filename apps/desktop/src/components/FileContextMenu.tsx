import type { ReactNode } from 'react';
import * as ContextMenu from '@radix-ui/react-context-menu';
import {
  Columns2,
  Copy,
  ExternalLink,
  FilePlus,
  FileText,
  FolderCode,
  FolderGit2,
  FolderInput,
  FolderOpen,
  FolderPlus,
  History,
  Inbox,
  Link2,
  Lock,
  LockOpen,
  Pencil,
  Star,
  StarOff,
  Trash2,
} from 'lucide-react';
import type { ProjectManifest, TreeEntry } from '../lib/coreClient';

interface FileContextMenuProps {
  entry: TreeEntry;
  space?: ProjectManifest | null;
  parentSpace?: ProjectManifest | null;
  isEmbeddedCodeDir?: boolean;
  isInboxDir?: boolean;
  isCustomProtected?: boolean;
  isBuiltinProtected?: boolean;
  children: ReactNode;
  onToggleSpace: (entry: TreeEntry, currentSpace: ProjectManifest | null) => void;
  onBindRepo?: (entry: TreeEntry, currentSpace: ProjectManifest | null) => void;
  onBackfillSleep?: (space: ProjectManifest) => void;
  onToggleEmbeddedCodeDir?: (
    space: ProjectManifest,
    entry: TreeEntry,
    enabled: boolean,
  ) => void;
  onToggleInbox?: (entry: TreeEntry, enabled: boolean) => void;
  onToggleProtected?: (entry: TreeEntry, enabled: boolean) => void;
  onOpenNote?: (path: string, opts?: { split?: boolean }) => void;
  onNewNote?: (parentDir: string) => void;
  onNewFolder?: (parentDir: string) => void;
  onNewFile?: (parentDir: string) => void;
  onRename?: (entry: TreeEntry) => void;
  onRequestMove?: (entry: TreeEntry) => void;
  onCopyPath?: (path: string) => void;
  onCopyWikilink?: (entry: TreeEntry) => void;
  onRevealInFinder?: (path: string) => void;
  onOpenExternal?: (path: string) => void;
  onTrash?: (entry: TreeEntry) => void;
}

export function FileContextMenu({
  entry,
  space = null,
  parentSpace = null,
  isEmbeddedCodeDir = false,
  isInboxDir = false,
  isCustomProtected = false,
  isBuiltinProtected = false,
  children,
  onToggleSpace,
  onBindRepo,
  onBackfillSleep,
  onToggleEmbeddedCodeDir,
  onToggleInbox,
  onToggleProtected,
  onOpenNote,
  onNewNote,
  onNewFolder,
  onNewFile,
  onRename,
  onRequestMove,
  onCopyPath,
  onCopyWikilink,
  onRevealInFinder,
  onOpenExternal,
  onTrash,
}: FileContextMenuProps) {
  const isDir = entry.kind === 'dir';

  return (
    <ContextMenu.Root>
      <ContextMenu.Trigger asChild>{children}</ContextMenu.Trigger>
      <ContextMenu.Portal>
        <ContextMenu.Content
          className="knote-context-menu"
          data-testid={`context-menu-${entry.path}`}
          onCloseAutoFocus={(e) => e.preventDefault()}
        >
          {isDir ? (
            <>
              <ContextMenu.Item
                className="knote-context-menu-item"
                data-testid="ctx-new-note"
                onSelect={() => onNewNote?.(entry.path)}
              >
                <FilePlus size={13.5} strokeWidth={1.85} style={{ color: 'var(--accent)' }} />
                <span>新建笔记 (.md)</span>
              </ContextMenu.Item>
              <ContextMenu.Item
                className="knote-context-menu-item"
                data-testid="ctx-new-folder"
                onSelect={() => onNewFolder?.(entry.path)}
              >
                <FolderPlus size={13.5} strokeWidth={1.85} style={{ color: 'var(--text-secondary)' }} />
                <span>新建文件夹</span>
              </ContextMenu.Item>
              <ContextMenu.Item
                className="knote-context-menu-item"
                data-testid="ctx-new-file"
                onSelect={() => onNewFile?.(entry.path)}
              >
                <FileText size={13.5} strokeWidth={1.85} style={{ color: 'var(--text-secondary)' }} />
                <span>新建文件…</span>
              </ContextMenu.Item>

              <ContextMenu.Separator className="knote-context-menu-sep" />

              <ContextMenu.Item
                className="knote-context-menu-item"
                data-testid={space ? 'ctx-unmark-space' : 'ctx-mark-space'}
                onSelect={() => onToggleSpace(entry, space)}
              >
                {space ? (
                  <>
                    <StarOff size={13.5} strokeWidth={1.85} style={{ color: 'var(--text-secondary)' }} />
                    <span>取消特殊文件夹</span>
                  </>
                ) : (
                  <>
                    <Star size={13.5} strokeWidth={1.9} style={{ color: 'var(--accent)' }} />
                    <span>设为特殊文件夹</span>
                  </>
                )}
              </ContextMenu.Item>

              {onBindRepo && (
                <ContextMenu.Item
                  className="knote-context-menu-item"
                  data-testid="ctx-bind-repo"
                  onSelect={() => onBindRepo(entry, space)}
                >
                  <FolderGit2 size={13.5} strokeWidth={1.85} style={{ color: 'var(--accent)' }} />
                  <span>关联代码仓…</span>
                </ContextMenu.Item>
              )}

              {space && onBackfillSleep && (
                <ContextMenu.Item
                  className="knote-context-menu-item"
                  data-testid="ctx-backfill-sleep"
                  disabled={space.dir_status === 'missing' || !space.sleep_enabled}
                  onSelect={() => onBackfillSleep(space)}
                >
                  <History size={13.5} strokeWidth={1.85} style={{ color: 'var(--accent)' }} />
                  <span>全量沉淀该空间（回扫历史）</span>
                </ContextMenu.Item>
              )}

              {parentSpace && !space && onToggleEmbeddedCodeDir && (
                <ContextMenu.Item
                  className="knote-context-menu-item"
                  data-testid={isEmbeddedCodeDir ? 'ctx-unmark-embedded-dir' : 'ctx-mark-embedded-dir'}
                  onSelect={() => onToggleEmbeddedCodeDir(parentSpace, entry, !isEmbeddedCodeDir)}
                >
                  <FolderCode size={13.5} strokeWidth={1.85} style={{ color: 'var(--text-secondary)' }} />
                  <span>{isEmbeddedCodeDir ? '取消本地代码目录' : '标为本地代码目录'}</span>
                </ContextMenu.Item>
              )}

              {onToggleInbox && (
                <ContextMenu.Item
                  className="knote-context-menu-item"
                  data-testid="ctx-toggle-inbox"
                  onSelect={() => onToggleInbox(entry, !isInboxDir)}
                >
                  <Inbox size={13.5} strokeWidth={1.85} style={{ color: isInboxDir ? 'var(--accent)' : 'var(--text-secondary)' }} />
                  <span>{isInboxDir ? '取消收件箱' : '设为收件箱'}</span>
                </ContextMenu.Item>
              )}

              {onToggleProtected && (
                <ContextMenu.Item
                  className="knote-context-menu-item"
                  data-testid="ctx-toggle-protected"
                  disabled={isBuiltinProtected}
                  onSelect={() => {
                    if (!isBuiltinProtected) {
                      onToggleProtected(entry, !isCustomProtected);
                    }
                  }}
                >
                  {isBuiltinProtected ? (
                    <>
                      <Lock size={13.5} strokeWidth={1.85} style={{ color: 'var(--semantic-orange)' }} />
                      <span>只读保护区（系统默认不可取消）</span>
                    </>
                  ) : isCustomProtected ? (
                    <>
                      <LockOpen size={13.5} strokeWidth={1.85} style={{ color: 'var(--text-secondary)' }} />
                      <span>取消只读保护区</span>
                    </>
                  ) : (
                    <>
                      <Lock size={13.5} strokeWidth={1.85} style={{ color: 'var(--semantic-orange)' }} />
                      <span>设为只读保护区</span>
                    </>
                  )}
                </ContextMenu.Item>
              )}

              <ContextMenu.Separator className="knote-context-menu-sep" />

              {onRename && (
                <ContextMenu.Item
                  className="knote-context-menu-item"
                  data-testid="ctx-rename"
                  onSelect={() => onRename(entry)}
                >
                  <Pencil size={13.5} strokeWidth={1.85} style={{ color: 'var(--text-secondary)' }} />
                  <span>重命名</span>
                </ContextMenu.Item>
              )}
              {onRequestMove && (
                <ContextMenu.Item
                  className="knote-context-menu-item"
                  data-testid="ctx-move-entry"
                  onSelect={() => onRequestMove(entry)}
                >
                  <FolderInput size={13.5} strokeWidth={1.85} style={{ color: 'var(--text-secondary)' }} />
                  <span>移动到…</span>
                </ContextMenu.Item>
              )}
              <ContextMenu.Item
                className="knote-context-menu-item"
                data-testid="ctx-copy-path"
                onSelect={() => onCopyPath?.(entry.path)}
              >
                <Copy size={13.5} strokeWidth={1.85} style={{ color: 'var(--text-secondary)' }} />
                <span>复制路径</span>
              </ContextMenu.Item>
              <ContextMenu.Item
                className="knote-context-menu-item"
                data-testid="ctx-reveal-finder"
                onSelect={() => onRevealInFinder?.(entry.path)}
              >
                <FolderOpen size={13.5} strokeWidth={1.85} style={{ color: 'var(--text-secondary)' }} />
                <span>在 Finder 中显示</span>
              </ContextMenu.Item>

              <ContextMenu.Separator className="knote-context-menu-sep" />

              <ContextMenu.Item
                className="knote-context-menu-item is-danger"
                data-testid="ctx-trash"
                onSelect={() => onTrash?.(entry)}
              >
                <Trash2 size={13.5} strokeWidth={1.9} />
                <span>移入废纸篓</span>
              </ContextMenu.Item>
            </>
          ) : (
            <>
              <ContextMenu.Item
                className="knote-context-menu-item"
                data-testid="ctx-open-file"
                onSelect={() => onOpenNote?.(entry.path)}
              >
                <FileText size={13.5} strokeWidth={1.85} style={{ color: 'var(--text-secondary)' }} />
                <span>打开</span>
              </ContextMenu.Item>
              <ContextMenu.Item
                className="knote-context-menu-item"
                data-testid="ctx-open-split"
                onSelect={() => onOpenNote?.(entry.path, { split: true })}
              >
                <Columns2 size={13.5} strokeWidth={1.85} style={{ color: 'var(--text-secondary)' }} />
                <span>在分屏中打开</span>
              </ContextMenu.Item>
              <ContextMenu.Item
                className="knote-context-menu-item"
                data-testid="ctx-open-external"
                onSelect={() => onOpenExternal?.(entry.path)}
              >
                <ExternalLink size={13.5} strokeWidth={1.85} style={{ color: 'var(--text-secondary)' }} />
                <span>用系统默认应用打开</span>
              </ContextMenu.Item>
              <ContextMenu.Item
                className="knote-context-menu-item"
                data-testid="ctx-reveal-finder"
                onSelect={() => onRevealInFinder?.(entry.path)}
              >
                <FolderOpen size={13.5} strokeWidth={1.85} style={{ color: 'var(--text-secondary)' }} />
                <span>在 Finder 中显示</span>
              </ContextMenu.Item>

              <ContextMenu.Separator className="knote-context-menu-sep" />

              {onRename && (
                <ContextMenu.Item
                  className="knote-context-menu-item"
                  data-testid="ctx-rename"
                  onSelect={() => onRename(entry)}
                >
                  <Pencil size={13.5} strokeWidth={1.85} style={{ color: 'var(--text-secondary)' }} />
                  <span>重命名</span>
                </ContextMenu.Item>
              )}
              {onRequestMove && (
                <ContextMenu.Item
                  className="knote-context-menu-item"
                  data-testid="ctx-move-entry"
                  onSelect={() => onRequestMove(entry)}
                >
                  <FolderInput size={13.5} strokeWidth={1.85} style={{ color: 'var(--text-secondary)' }} />
                  <span>移动到…</span>
                </ContextMenu.Item>
              )}
              <ContextMenu.Item
                className="knote-context-menu-item"
                data-testid="ctx-copy-path"
                onSelect={() => onCopyPath?.(entry.path)}
              >
                <Copy size={13.5} strokeWidth={1.85} style={{ color: 'var(--text-secondary)' }} />
                <span>复制路径</span>
              </ContextMenu.Item>
              <ContextMenu.Item
                className="knote-context-menu-item"
                data-testid="ctx-copy-wikilink"
                onSelect={() => onCopyWikilink?.(entry)}
              >
                <Link2 size={13.5} strokeWidth={1.85} style={{ color: 'var(--text-secondary)' }} />
                <span>复制 [[双链]]</span>
              </ContextMenu.Item>

              <ContextMenu.Separator className="knote-context-menu-sep" />

              <ContextMenu.Item
                className="knote-context-menu-item is-danger"
                data-testid="ctx-trash"
                onSelect={() => onTrash?.(entry)}
              >
                <Trash2 size={13.5} strokeWidth={1.9} />
                <span>移入废纸篓</span>
              </ContextMenu.Item>
            </>
          )}
        </ContextMenu.Content>
      </ContextMenu.Portal>
    </ContextMenu.Root>
  );
}

interface VaultBlankContextMenuProps {
  children: ReactNode;
  onNewNote: (parentDir: string) => void;
  onNewFolder: (parentDir: string) => void;
  onNewFile: (parentDir: string) => void;
  onRevealVault: () => void;
}

export function VaultBlankContextMenu({
  children,
  onNewNote,
  onNewFolder,
  onNewFile,
  onRevealVault,
}: VaultBlankContextMenuProps) {
  return (
    <ContextMenu.Root>
      <ContextMenu.Trigger asChild>{children}</ContextMenu.Trigger>
      <ContextMenu.Portal>
        <ContextMenu.Content
          className="knote-context-menu"
          data-testid="context-menu-root"
          onCloseAutoFocus={(e) => e.preventDefault()}
        >
          <ContextMenu.Item
            className="knote-context-menu-item"
            data-testid="ctx-root-new-note"
            onSelect={() => onNewNote('')}
          >
            <FilePlus size={13.5} strokeWidth={1.85} style={{ color: 'var(--accent)' }} />
            <span>新建笔记 (.md)</span>
          </ContextMenu.Item>
          <ContextMenu.Item
            className="knote-context-menu-item"
            data-testid="ctx-root-new-folder"
            onSelect={() => onNewFolder('')}
          >
            <FolderPlus size={13.5} strokeWidth={1.85} style={{ color: 'var(--text-secondary)' }} />
            <span>新建文件夹</span>
          </ContextMenu.Item>
          <ContextMenu.Item
            className="knote-context-menu-item"
            data-testid="ctx-root-new-file"
            onSelect={() => onNewFile('')}
          >
            <FileText size={13.5} strokeWidth={1.85} style={{ color: 'var(--text-secondary)' }} />
            <span>新建文件…</span>
          </ContextMenu.Item>
          <ContextMenu.Separator className="knote-context-menu-sep" />
          <ContextMenu.Item
            className="knote-context-menu-item"
            data-testid="ctx-root-reveal-vault"
            onSelect={onRevealVault}
          >
            <FolderOpen size={13.5} strokeWidth={1.85} style={{ color: 'var(--text-secondary)' }} />
            <span>在 Finder 中打开 Vault</span>
          </ContextMenu.Item>
        </ContextMenu.Content>
      </ContextMenu.Portal>
    </ContextMenu.Root>
  );
}
