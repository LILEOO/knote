import {
  ExternalLink,
  File,
  FileArchive,
  FileAudio,
  FileSpreadsheet,
  FileVideo,
  FolderOpen,
} from 'lucide-react';

interface BinaryFileViewProps {
  path: string;
  sizeBytes?: number;
  modifiedMs?: number;
  notice?: string | null;
  onOpenExternal: (path: string) => void;
  onRevealInFinder: (path: string) => void;
}

function formatFileSize(bytes?: number): string {
  if (bytes === undefined || !Number.isFinite(bytes)) return '未知大小';
  if (bytes < 1024) return `${bytes} B`;
  if (bytes < 1024 * 1024) return `${(bytes / 1024).toFixed(1)} KB`;
  if (bytes < 1024 * 1024 * 1024) return `${(bytes / (1024 * 1024)).toFixed(2)} MB`;
  return `${(bytes / (1024 * 1024 * 1024)).toFixed(2)} GB`;
}

function formatModifiedTime(ms?: number): string | null {
  if (!ms) return null;
  const d = new Date(ms);
  const pad = (n: number) => String(n).padStart(2, '0');
  return `${d.getFullYear()}-${pad(d.getMonth() + 1)}-${pad(d.getDate())} ${pad(d.getHours())}:${pad(d.getMinutes())}`;
}

function getFileExtension(name: string): string {
  const idx = name.lastIndexOf('.');
  if (idx <= 0 || idx === name.length - 1) return 'FILE';
  return name.slice(idx + 1).toUpperCase();
}

function renderKindIcon(name: string) {
  const lower = name.toLowerCase();
  if (/\.(zip|tar|gz|7z|rar|dmg)$/.test(lower)) {
    return <FileArchive size={28} strokeWidth={1.6} />;
  }
  if (/\.(m4a|wav|mp3|ogg|flac|aac)$/.test(lower)) {
    return <FileAudio size={28} strokeWidth={1.6} />;
  }
  if (/\.(mp4|mov|webm|mkv|avi)$/.test(lower)) {
    return <FileVideo size={28} strokeWidth={1.6} />;
  }
  if (/\.(xlsx|xls|csv|numbers)$/.test(lower)) {
    return <FileSpreadsheet size={28} strokeWidth={1.6} />;
  }
  return <File size={28} strokeWidth={1.6} />;
}

export function BinaryFileView({
  path,
  sizeBytes,
  modifiedMs,
  notice,
  onOpenExternal,
  onRevealInFinder,
}: BinaryFileViewProps) {
  const name = path.split('/').pop() ?? path;
  const ext = getFileExtension(name);
  const modifiedLabel = formatModifiedTime(modifiedMs);

  return (
    <div className="knote-binary-view" data-testid="binary-file-view">
      <div className="knote-binary-card">
        <div className="knote-binary-icon" aria-hidden="true">
          {renderKindIcon(name)}
        </div>

        <h1 className="knote-binary-title" data-testid="binary-file-title">
          {name}
        </h1>

        <div className="knote-binary-meta">
          <span className="knote-pill">{ext}</span>
          <span className="knote-pill">{formatFileSize(sizeBytes)}</span>
          {modifiedLabel && <span className="knote-pill">{modifiedLabel}</span>}
        </div>

        <div className="knote-binary-path" title={path}>
          {path}
        </div>

        <p className="knote-binary-hint">
          Knote 不内置此二进制格式编辑器，可直接调用系统默认应用打开或在 Finder 中定位。
        </p>

        <div className="knote-binary-actions">
          <button
            type="button"
            className="knote-btn knote-btn-primary"
            data-testid="binary-open-external-btn"
            onClick={() => onOpenExternal(path)}
          >
            <ExternalLink size={14} strokeWidth={1.9} />
            <span>用系统默认应用打开</span>
          </button>
          <button
            type="button"
            className="knote-btn knote-btn-surface"
            data-testid="binary-reveal-finder-btn"
            onClick={() => onRevealInFinder(path)}
          >
            <FolderOpen size={14} strokeWidth={1.85} />
            <span>在 Finder 中显示</span>
          </button>
        </div>

        {notice && (
          <div className="knote-binary-notice" role="status" data-testid="binary-file-notice">
            {notice}
          </div>
        )}
      </div>
    </div>
  );
}
