import { useEffect, useRef, useState } from 'react';
import { AlertTriangle, FilePlus, FileText, FolderPlus, Trash2, X } from 'lucide-react';
import type { ProjectManifest, TreeEntry } from '../lib/coreClient';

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
      kind: 'trash_confirm';
      entry: TreeEntry;
      affectedSpaces: ProjectManifest[];
    };

interface FileActionDialogProps {
  dialog: FileActionDialogState | null;
  busy: boolean;
  error: string | null;
  onClose: () => void;
  onSubmitCreate: (
    kind: 'new_note' | 'new_folder' | 'new_file',
    parentDir: string,
    rawName: string,
  ) => void;
  onConfirmTrash: (entry: TreeEntry) => void;
}

export function FileActionDialog({
  dialog,
  busy,
  error,
  onClose,
  onSubmitCreate,
  onConfirmTrash,
}: FileActionDialogProps) {
  const [name, setName] = useState('');
  const inputRef = useRef<HTMLInputElement | null>(null);

  useEffect(() => {
    if (!dialog) return;
    if (dialog.kind === 'new_note') {
      setName('未命名笔记.md');
    } else if (dialog.kind === 'new_folder') {
      setName('新建文件夹');
    } else if (dialog.kind === 'new_file') {
      setName('');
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
          onSubmitCreate(dialog.kind, dialog.parentDir, name.trim());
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

        <div className="knote-file-dialog-path">
          位置：{dialog.parentDir ? `${dialog.parentDir}/` : 'Vault 根目录 /'}
        </div>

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
