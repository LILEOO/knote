import { useMemo } from 'react';
import { Clock, FileText, FileType, Mic, Search, Star } from 'lucide-react';
import type { TreeEntry } from '../lib/coreClient';

interface WelcomePaneProps {
  vaultName: string;
  entries: TreeEntry[];
  spaceCount: number;
  onOpenNote: (path: string) => void;
  onOpenSearch: () => void;
  onOpenCapture: () => void;
}

interface RecentFile {
  path: string;
  name: string;
  folder: string;
  modifiedMs: number;
}

function collectRecentFiles(entries: TreeEntry[], out: RecentFile[] = []): RecentFile[] {
  for (const entry of entries) {
    if (entry.name === '.agent-kb') continue;
    if (entry.kind === 'file') {
      if (/\.(md|markdown|pdf)$/i.test(entry.name)) {
        const parts = entry.path.split('/');
        parts.pop();
        out.push({
          path: entry.path,
          name: entry.name.replace(/\.(md|markdown)$/i, ''),
          folder: parts.join('/'),
          modifiedMs: entry.modified_ms ?? 0,
        });
      }
    } else if (entry.children) {
      collectRecentFiles(entry.children, out);
    }
  }
  return out;
}

function formatRelativeTime(ms: number): string {
  if (!ms) return '';
  const diffSec = Math.max(0, Math.floor((Date.now() - ms) / 1000));
  if (diffSec < 60) return '刚刚';
  const diffMin = Math.floor(diffSec / 60);
  if (diffMin < 60) return `${diffMin} 分钟前`;
  const diffHr = Math.floor(diffMin / 60);
  if (diffHr < 24) return `${diffHr} 小时前`;
  const diffDay = Math.floor(diffHr / 24);
  if (diffDay < 7) return `${diffDay} 天前`;
  const d = new Date(ms);
  return `${d.getMonth() + 1}/${d.getDate()}`;
}

export function WelcomePane({
  vaultName,
  entries,
  spaceCount,
  onOpenNote,
  onOpenSearch,
  onOpenCapture,
}: WelcomePaneProps) {
  const recentFiles = useMemo(() => {
    const all = collectRecentFiles(entries);
    all.sort((a, b) => b.modifiedMs - a.modifiedMs || a.path.localeCompare(b.path));
    return all.slice(0, 8);
  }, [entries]);

  return (
    <div className="knote-welcome" data-testid="welcome-pane">
      <div className="knote-welcome-inner">
        <div className="knote-welcome-hero">
          <div className="knote-welcome-mark" aria-hidden="true">
            <span className="knote-welcome-mark-page" />
          </div>
          <h1 className="knote-welcome-title">{vaultName || 'Knote Vault'}</h1>
          <p className="knote-welcome-subtitle">
            从左侧文件树选择笔记开始写作，或右键任意文件夹标为
            <span className="knote-welcome-inline-star">
              <Star size={12} fill="currentColor" strokeWidth={1.8} />
              沉淀空间
            </span>
            （当前 {spaceCount} 个）
          </p>

          <div className="knote-welcome-actions">
            <button
              type="button"
              className="knote-btn knote-btn-primary"
              onClick={onOpenSearch}
            >
              <Search size={13} strokeWidth={2} />
              <span>搜索笔记</span>
              <span style={{ opacity: 0.72, fontSize: 11, fontFamily: 'var(--font-mono)' }}>
                ⌘K
              </span>
            </button>
            <button
              type="button"
              className="knote-btn knote-btn-surface"
              onClick={onOpenCapture}
            >
              <Mic size={13} strokeWidth={1.9} />
              <span>录音 / 导豆包</span>
            </button>
          </div>
        </div>

        <section className="knote-welcome-recent" aria-label="最近修改">
          <div className="knote-welcome-section-title">
            <Clock size={12} strokeWidth={2} />
            <span>最近修改</span>
          </div>
          {recentFiles.length === 0 ? (
            <div className="knote-welcome-empty">
              当前知识库暂无 Markdown 文档
            </div>
          ) : (
            <div className="knote-welcome-list">
              {recentFiles.map((file) => {
                const isPdf = /\.pdf$/i.test(file.path);
                return (
                  <button
                    key={file.path}
                    type="button"
                    className="knote-welcome-item"
                    data-testid={`welcome-recent-${file.path}`}
                    onClick={() => onOpenNote(file.path)}
                  >
                    {isPdf ? (
                      <FileType
                        size={14}
                        strokeWidth={1.8}
                        style={{ color: 'var(--semantic-orange)', flexShrink: 0 }}
                      />
                    ) : (
                      <FileText
                        size={14}
                        strokeWidth={1.75}
                        style={{ color: 'var(--accent)', flexShrink: 0 }}
                      />
                    )}
                    <div className="knote-welcome-item-main">
                      <span className="knote-welcome-item-name knote-ellipsis">
                        {file.name}
                      </span>
                      {file.folder && (
                        <span className="knote-welcome-item-folder knote-ellipsis">
                          {file.folder}
                        </span>
                      )}
                    </div>
                    {file.modifiedMs > 0 && (
                      <span className="knote-welcome-item-time">
                        {formatRelativeTime(file.modifiedMs)}
                      </span>
                    )}
                  </button>
                );
              })}
            </div>
          )}
        </section>
      </div>
    </div>
  );
}
