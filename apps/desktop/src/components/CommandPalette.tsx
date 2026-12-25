import { useEffect, useMemo, useRef, useState } from 'react';
import { CornerDownLeft, FileText, FileType, Search, SplitSquareHorizontal, X } from 'lucide-react';
import { coreClient, type SearchHit } from '../lib/coreClient';
import type { NoteIndexEntry } from './cm6/wikilinks';

interface CommandPaletteProps {
  open: boolean;
  notes: NoteIndexEntry[];
  scopes: string[];
  onClose: () => void;
  onSelectPath: (path: string, opts: { split: boolean }) => void;
}

interface PaletteItem {
  key: string;
  path: string;
  title: string;
  snippet?: string;
  line?: number;
  isPdf: boolean;
}

export function CommandPalette({
  open,
  notes,
  scopes,
  onClose,
  onSelectPath,
}: CommandPaletteProps) {
  const [query, setQuery] = useState('');
  const [scope, setScope] = useState<string | null>(null);
  const [hits, setHits] = useState<SearchHit[]>([]);
  const [searching, setSearching] = useState(false);
  const [selectedIndex, setSelectedIndex] = useState(0);
  const inputRef = useRef<HTMLInputElement | null>(null);
  const reqSeqRef = useRef(0);

  useEffect(() => {
    if (!open) return;
    setQuery('');
    setHits([]);
    setSelectedIndex(0);
    // Focus synchronously with 0ms delay so keyboard input is never dropped.
    inputRef.current?.focus();
  }, [open]);

  useEffect(() => {
    if (!open) return;
    const trimmed = query.trim();
    if (!trimmed) {
      reqSeqRef.current += 1;
      setHits([]);
      setSearching(false);
      setSelectedIndex(0);
      return;
    }

    const seq = ++reqSeqRef.current;
    setSearching(true);
    void coreClient
      .search(trimmed, scope)
      .then((res) => {
        if (reqSeqRef.current !== seq) return;
        setHits(res);
        setSelectedIndex(0);
      })
      .catch(() => {
        if (reqSeqRef.current !== seq) return;
        setHits([]);
      })
      .finally(() => {
        if (reqSeqRef.current === seq) {
          setSearching(false);
        }
      });
  }, [open, query, scope]);

  const items: PaletteItem[] = useMemo(() => {
    const trimmed = query.trim();
    if (!trimmed) {
      const filtered = scope
        ? notes.filter((n) => n.path.startsWith(`${scope}/`) || n.path === scope)
        : notes;
      return filtered.slice(0, 40).map((n) => ({
        key: n.path,
        path: n.path,
        title: n.title || n.stem,
        isPdf: /\.pdf$/i.test(n.path),
      }));
    }

    const fromSearch: PaletteItem[] = hits.map((h) => ({
      key: h.path,
      path: h.path,
      title: h.title || h.path.split('/').pop() || h.path,
      snippet: h.snippet,
      line: h.line,
      isPdf: /\.pdf$/i.test(h.path),
    }));

    // Also include matching PDF/asset paths so Cmd+K can jump straight to PDFs.
    const seen = new Set(fromSearch.map((i) => i.path));
    const qLower = trimmed.toLowerCase();
    for (const n of notes) {
      if (seen.has(n.path)) continue;
      if (scope && !n.path.startsWith(`${scope}/`)) continue;
      if (
        n.path.toLowerCase().includes(qLower) ||
        n.stem.toLowerCase().includes(qLower)
      ) {
        fromSearch.push({
          key: n.path,
          path: n.path,
          title: n.title || n.stem,
          isPdf: /\.pdf$/i.test(n.path),
        });
      }
    }
    return fromSearch.slice(0, 40);
  }, [query, scope, notes, hits]);

  if (!open) return null;

  const commitSelection = (item: PaletteItem | undefined, split: boolean) => {
    if (!item) return;
    onSelectPath(item.path, { split });
    onClose();
  };

  const handleKeyDown = (e: React.KeyboardEvent) => {
    if (e.key === 'Escape') {
      e.preventDefault();
      e.stopPropagation();
      onClose();
    } else if (e.key === 'ArrowDown') {
      e.preventDefault();
      if (items.length > 0) {
        setSelectedIndex((prev) => (prev + 1) % items.length);
      }
    } else if (e.key === 'ArrowUp') {
      e.preventDefault();
      if (items.length > 0) {
        setSelectedIndex((prev) => (prev - 1 + items.length) % items.length);
      }
    } else if (e.key === 'Enter') {
      e.preventDefault();
      commitSelection(items[selectedIndex], e.metaKey || e.ctrlKey || e.altKey);
    }
  };

  return (
    <div
      className="knote-palette-backdrop"
      data-testid="command-palette"
      role="dialog"
      aria-modal="true"
      aria-label="快速跳转与全文搜索"
      onMouseDown={(e) => {
        if (e.target === e.currentTarget) {
          onClose();
        }
      }}
      onKeyDown={handleKeyDown}
    >
      <div className="knote-palette-panel">
        <div className="knote-palette-input-row">
          <Search size={16} strokeWidth={1.9} style={{ color: 'var(--text-tertiary)', flexShrink: 0 }} />
          <input
            ref={inputRef}
            data-testid="command-palette-input"
            type="text"
            className="knote-palette-input"
            placeholder="搜索笔记正文、标题或双链（支持中文全文检索）…"
            value={query}
            onChange={(e) => setQuery(e.target.value)}
            autoComplete="off"
            spellCheck={false}
          />
          {query && (
            <button
              type="button"
              className="knote-btn knote-btn-icon"
              aria-label="清空搜索"
              onClick={() => {
                setQuery('');
                inputRef.current?.focus();
              }}
            >
              <X size={14} />
            </button>
          )}
          <span className="knote-kbd">ESC</span>
        </div>

        {scopes.length > 0 && (
          <div className="knote-palette-scopes" role="tablist" aria-label="检索范围">
            <button
              type="button"
              className="knote-scope-chip"
              data-active={scope === null}
              onClick={() => setScope(null)}
            >
              全部
            </button>
            {scopes.slice(0, 6).map((s) => (
              <button
                key={s}
                type="button"
                className="knote-scope-chip"
                data-active={scope === s}
                onClick={() => setScope((prev) => (prev === s ? null : s))}
              >
                {s}
              </button>
            ))}
          </div>
        )}

        <div className="knote-palette-list" data-testid="command-palette-results">
          {items.length === 0 ? (
            <div className="knote-palette-empty">
              {searching ? '检索中…' : query.trim() ? '未找到匹配笔记' : '当前 Vault 暂无可打开文件'}
            </div>
          ) : (
            items.map((item, idx) => {
              const active = idx === selectedIndex;
              return (
                <button
                  key={item.key}
                  type="button"
                  className="knote-palette-item"
                  data-active={active}
                  data-testid={`palette-item-${item.path}`}
                  onMouseEnter={() => setSelectedIndex(idx)}
                  onClick={(e) => commitSelection(item, e.metaKey || e.ctrlKey || e.altKey)}
                >
                  <div className="knote-palette-item-top">
                    <span className="knote-palette-item-title">
                      {item.isPdf ? (
                        <FileType size={14} style={{ color: 'var(--semantic-orange)', flexShrink: 0 }} />
                      ) : (
                        <FileText size={14} style={{ color: active ? 'var(--accent)' : 'var(--text-secondary)', flexShrink: 0 }} />
                      )}
                      <span className="knote-ellipsis">{item.title}</span>
                    </span>
                    <span className="knote-palette-item-path">
                      {item.path}
                      {item.line ? `:${item.line}` : ''}
                    </span>
                  </div>
                  {item.snippet && (
                    <div className="knote-palette-item-snippet">{item.snippet}</div>
                  )}
                </button>
              );
            })
          )}
        </div>

        <div className="knote-palette-footer">
          <span>
            <CornerDownLeft size={12} /> 回车打开
          </span>
          <span>
            <SplitSquareHorizontal size={12} /> ⌘+回车分屏
          </span>
          <span>↑↓ 选择</span>
        </div>
      </div>
    </div>
  );
}
