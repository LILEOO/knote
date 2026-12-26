import { useEffect, useMemo, useRef, useState } from 'react';
import {
  AlertTriangle,
  FilePlus,
  FileText,
  FolderInput,
  FolderPlus,
  Trash2,
  X,
} from 'lucide-react';
import type { ProjectManifest, TreeEntry } from '../lib/coreClient';
import {
  collectCreateTargetDirs,
  collectMoveTargetDirs,
} from '../lib/treeTargets';

export type FileActionDialogState =
  | {
      kind: 'new_note';
      parentDir: string;
    }
  | {
      kind: 'new_folder';
      parentDir: string;
    }
  | {
      kind: 'new_file';
      parentDir: string;
    }
  | {
      kind: 'move_entry';
      entry: TreeEntry;
    }
  | {
      kind: 'trash_confirm';
      entry: TreeEntry;
      affectedSpaces: ProjectManifest[];
    };

interface FileActionDialogProps {
  dialog: FileActionDialogState | null;
  vaultName: string;
  entries: TreeEntry[];
  busy: boolean;
  error: string | null;
  onClose: () => void;
  onSubmitCreate: (
    kind: 'new_note' | 'new_folder' | 'new_file',
    parentDir: string,
    rawName: string,
  ) => void;
  onSubmitMove: (entry: TreeEntry, targetDir: string) => void;
  onConfirmTrash: (entry: TreeEntry) => void;
}

export function FileActionDialog({
  dialog,
  vaultName,
  entries,
  busy,
  error,
  onClose,
  onSubmitCreate,
  onSubmitMove,
  onConfirmTrash,
}: FileActionDialogProps) {
  const [name, setName] = useState('');
  const [selectedParentDir, setSelectedParentDir] = useState('');
  const [selectedMoveDir, setSelectedMoveDir] = useState('');
  const inputRef = useRef<HTMLInputElement | null>(null);
  const moveSelectRef = useRef<HTMLSelectElement | null>(null);
  const entriesRef = useRef(entries);
  entriesRef.current = entries;

  const rootLabel = `${vaultName || 'Vault'}（根目录）`;

  const createDirs = useMemo(() => {
    const dirs = collectCreateTargetDirs(entries);
    if (
      dialog &&
      (dialog.kind === 'new_note' ||
        dialog.kind === 'new_folder' ||
        dialog.kind === 'new_file') &&
      dialog.parentDir &&
      !dirs.includes(dialog.parentDir)
    ) {
      return [...dirs, dialog.parentDir];
    }
    return dirs;
  }, [entries, dialog]);

  const moveTargets = useMemo(() => {
    if (!dialog || dialog.kind !== 'move_entry') return [];
    return collectMoveTargetDirs(entries, dialog.entry.path);
  }, [entries, dialog]);

  useEffect(() => {
    if (!dialog) return;
    if (dialog.kind === 'new_note') {
      setName('未命名笔记.md');
      setSelectedParentDir(dialog.parentDir);
    } else if (dialog.kind === 'new_folder') {
      setName('新建文件夹');
      setSelectedParentDir(dialog.parentDir);
    } else if (dialog.kind === 'new_file') {
      setName('');
      setSelectedParentDir(dialog.parentDir);
    } else if (dialog.kind === 'move_entry') {
      const targets = collectMoveTargetDirs(entriesRef.current, dialog.entry.path);
      setSelectedMoveDir(targets.includes('') ? '' : (targets[0] ?? ''));
      requestAnimationFrame(() => {
        moveSelectRef.current?.focus();
      });
      return;
    }

    if (dialog.kind !== 'trash_confirm') {
      requestAnimationFrame(() => {
        const el = inputRef.current;
        if (!el) return;
        el.focus();
        if (dialog.kind === 'new_note') {
          const dot = el.value.lastIndexOf('.');
          el.setSelectionRange(0, dot > 0 ? dot : el.value.length);
        } else {
          el.select();
        }
      });
    }
  }, [dialog]);

  useEffect(() => {
    if (dialog?.kind !== 'move_entry') return;
    setSelectedMoveDir((prev) => {
      if (moveTargets.includes(prev)) return prev;
      return moveTargets.includes('') ? '' : (moveTargets[0] ?? '');
    });
  }, [dialog?.kind, moveTargets]);

  if (!dialog) return null;

  if (dialog.kind === 'trash_confirm') {
    const isDir = dialog.entry.kind === 'dir';
    const hasSpaces = dialog.affectedSpaces.length > 0;
    return (
      <div
        className="knote-modal-backdrop"
        onMouseDown={(e) => {
          if (e.target === e.currentTarget && !busy) onClose();
        }}
      >
        <div
          className="knote-file-dialog"
          role="alertdialog"
          aria-modal="true"
          data-testid="trash-confirm-dialog"
        >
          <div className="knote-file-dialog-header">
            <div className="knote-file-dialog-title">
              <Trash2 size={15} strokeWidth={2} style={{ color: 'var(--semantic-red)' }} />
              <span>移入废纸篓</span>
            </div>
            <button
              type="button"
              className="knote-btn knote-btn-icon"
              aria-label="取消"
              disabled={busy}
              onClick={onClose}
            >
              <X size={14} />
            </button>
          </div>

          <p className="knote-file-dialog-desc">
            确定将{isDir ? '文件夹' : '文件'}{' '}
            <strong>{dialog.entry.name}</strong> 移入 macOS 废纸篓吗？
          </p>
          <div className="knote-file-dialog-path">{dialog.entry.path}</div>

          {hasSpaces && (
            <div className="knote-file-dialog-warn" data-testid="trash-space-warning">
              <AlertTriangle size={14} strokeWidth={2} style={{ flexShrink: 0, marginTop: 1 }} />
              <span>
                此操作将同步清理{' '}
                <strong>{dialog.affectedSpaces.length} 个沉淀空间</strong>（
                {dialog.affectedSpaces.map((s) => s.display_name).join('、')}
                ）的配置与外部代码仓绑定记录。文件仍可在废纸篓中找回。
              </span>
            </div>
          )}

          {error && <div className="knote-file-dialog-error">{error}</div>}

          <div className="knote-file-dialog-footer">
            <button
              type="button"
              className="knote-btn knote-btn-surface"
              disabled={busy}
              onClick={onClose}
            >
              取消
            </button>
            <button
              type="button"
              className="knote-btn knote-btn-danger"
              data-testid="trash-confirm-btn"
              disabled={busy}
              onClick={() => onConfirmTrash(dialog.entry)}
            >
              <Trash2 size={13} strokeWidth={2} />
              <span>{busy ? '正在移入…' : '移入废纸篓'}</span>
            </button>
          </div>
        </div>
      </div>
    );
  }

  if (dialog.kind === 'move_entry') {
    const isDir = dialog.entry.kind === 'dir';
    const hasTargets = moveTargets.length > 0;
    return (
      <div
        className="knote-modal-backdrop"
        onMouseDown={(e) => {
          if (e.target === e.currentTarget && !busy) onClose();
        }}
      >
        <form
          className="knote-file-dialog"
          role="dialog"
          aria-modal="true"
          data-testid="file-dialog-move_entry"
          onSubmit={(e) => {
            e.preventDefault();
            if (!hasTargets || busy) return;
            onSubmitMove(dialog.entry, selectedMoveDir);
          }}
          onKeyDown={(e) => {
            if (e.key === 'Escape' && !busy) {
              e.preventDefault();
              onClose();
            }
          }}
        >
          <div className="knote-file-dialog-header">
            <div className="knote-file-dialog-title">
              <FolderInput size={15} strokeWidth={1.95} style={{ color: 'var(--accent)' }} />
              <span>移动{isDir ? '文件夹' : '文件'}</span>
            </div>
            <button
              type="button"
              className="knote-btn knote-btn-icon"
              aria-label="取消"
              disabled={busy}
              onClick={onClose}
            >
              <X size={14} />
            </button>
          </div>

          <div className="knote-file-dialog-path">当前：{dialog.entry.path}</div>

          {hasTargets ? (
            <label className="knote-file-dialog-field">
              <span className="knote-file-dialog-field-label">移动到</span>
              <select
                ref={moveSelectRef}
                className="knote-input knote-file-dialog-select"
                data-testid="file-dialog-move-select"
                value={selectedMoveDir}
                disabled={busy}
                onChange={(e) => setSelectedMoveDir(e.target.value)}
              >
                {moveTargets.map((dir) => (
                  <option key={dir || '__root__'} value={dir}>
                    {dir ? `${dir}/` : rootLabel}
                  </option>
                ))}
              </select>
            </label>
          ) : (
            <div className="knote-file-dialog-desc" style={{ color: 'var(--text-secondary)' }}>
              当前没有其他可移动的目标目录。
            </div>
          )}

          {error && <div className="knote-file-dialog-error">{error}</div>}

          <div className="knote-file-dialog-footer">
            <button
              type="button"
              className="knote-btn knote-btn-surface"
              disabled={busy}
              onClick={onClose}
            >
              取消
            </button>
            <button
              type="submit"
              className="knote-btn knote-btn-primary"
              data-testid="file-dialog-submit"
              disabled={!hasTargets || busy}
            >
              {busy ? '移动中…' : '移动'}
            </button>
          </div>
        </form>
      </div>
    );
  }

  const titleMap = {
    new_note: '新建笔记',
    new_folder: '新建文件夹',
    new_file: '新建文件',
  } as const;
  const placeholderMap = {
    new_note: '输入笔记名称（默认 .md）',
    new_folder: '输入文件夹名称',
    new_file: '例如 config.json、script.py、notes.txt',
  } as const;
  const Icon =
    dialog.kind === 'new_folder'
      ? FolderPlus
      : dialog.kind === 'new_note'
        ? FilePlus
        : FileText;

  return (
    <div
      className="knote-modal-backdrop"
      onMouseDown={(e) => {
        if (e.target === e.currentTarget && !busy) onClose();
      }}
    >
      <form
        className="knote-file-dialog"
        role="dialog"
        aria-modal="true"
        data-testid={`file-dialog-${dialog.kind}`}
        onSubmit={(e) => {
          e.preventDefault();
          if (!name.trim() || busy) return;
          onSubmitCreate(dialog.kind, selectedParentDir, name.trim());
        }}
        onKeyDown={(e) => {
          if (e.key === 'Escape' && !busy) {
            e.preventDefault();
            onClose();
          }
        }}
      >
        <div className="knote-file-dialog-header">
          <div className="knote-file-dialog-title">
            <Icon size={15} strokeWidth={1.95} style={{ color: 'var(--accent)' }} />
            <span>{titleMap[dialog.kind]}</span>
          </div>
          <button
            type="button"
            className="knote-btn knote-btn-icon"
            aria-label="取消"
            disabled={busy}
            onClick={onClose}
          >
            <X size={14} />
          </button>
        </div>

        <label className="knote-file-dialog-field">
          <span className="knote-file-dialog-field-label">位置</span>
          <select
            className="knote-input knote-file-dialog-select"
            data-testid="file-dialog-parent-select"
            value={selectedParentDir}
            disabled={busy}
            onChange={(e) => setSelectedParentDir(e.target.value)}
          >
            {createDirs.map((dir) => (
              <option key={dir || '__root__'} value={dir}>
                {dir ? `${dir}/` : rootLabel}
              </option>
            ))}
          </select>
        </label>

        <input
          ref={inputRef}
          type="text"
          className="knote-input"
          data-testid="file-dialog-input"
          value={name}
          placeholder={placeholderMap[dialog.kind]}
          disabled={busy}
          onChange={(e) => setName(e.target.value)}
        />

        {error && <div className="knote-file-dialog-error">{error}</div>}

        <div className="knote-file-dialog-footer">
          <button
            type="button"
            className="knote-btn knote-btn-surface"
            disabled={busy}
            onClick={onClose}
          >
            取消
          </button>
          <button
            type="submit"
            className="knote-btn knote-btn-primary"
            data-testid="file-dialog-submit"
            disabled={!name.trim() || busy}
          >
            {busy ? '创建中…' : '创建'}
          </button>
        </div>
      </form>
    </div>
  );
}
