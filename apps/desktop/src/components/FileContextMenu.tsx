import type { ReactNode } from 'react';
import * as ContextMenu from '@radix-ui/react-context-menu';
import { Columns2, FileText, Star, StarOff } from 'lucide-react';
import type { ProjectManifest, TreeEntry } from '../lib/coreClient';

interface FileContextMenuProps {
  entry: TreeEntry;
  space?: ProjectManifest | null;
  children: ReactNode;
  onToggleSpace: (entry: TreeEntry, currentSpace: ProjectManifest | null) => void;
  onOpenNote?: (path: string, opts?: { split?: boolean }) => void;
}

export function FileContextMenu({
  entry,
  space = null,
  children,
  onToggleSpace,
  onOpenNote,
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
            </>
          )}
        </ContextMenu.Content>
      </ContextMenu.Portal>
    </ContextMenu.Root>
  );
}
