import { useEffect, useState } from 'react';
import { ArrowDownLeft, ArrowUpRight, ChevronDown, ChevronRight, Lock, Unlink2 } from 'lucide-react';
import { coreClient, type LinkGraph } from '../lib/coreClient';

interface BacklinksPanelProps {
  path: string;
  sha256: string;
  refreshTick: number;
  onOpenNote: (path: string, opts?: { split?: boolean }) => void;
}

function titleFromPath(path: string): string {
  const base = path.split('/').pop() ?? path;
  return base.replace(/\.md$/i, '');
}

export function BacklinksPanel({
  path,
  sha256,
  refreshTick,
  onOpenNote,
}: BacklinksPanelProps) {
  const [expanded, setExpanded] = useState(true);
  const [graph, setGraph] = useState<LinkGraph | null>(null);
  const [error, setError] = useState<string | null>(null);

  useEffect(() => {
    let cancelled = false;
    void coreClient
      .getLinks(path)
      .then((res) => {
        if (cancelled) return;
        setGraph(res);
        setError(null);
      })
      .catch((err) => {
        if (cancelled) return;
        setError(err instanceof Error ? err.message : '加载链接图谱失败');
      });
    return () => {
      cancelled = true;
    };
  }, [path, sha256, refreshTick]);

  const backlinkCount = graph?.backlinks.length ?? 0;
  const outgoingCount = graph?.outgoing.length ?? 0;
  const unresolvedCount = graph?.unresolved.length ?? 0;

  return (
    <section
      className="knote-links-panel"
      data-testid="backlinks-panel"
      aria-label="双向链接"
    >
      <button
        type="button"
        className="knote-links-header"
        onClick={() => setExpanded((prev) => !prev)}
      >
        {expanded ? <ChevronDown size={14} /> : <ChevronRight size={14} />}
        <span>双向链接</span>
        <span className="knote-pill" data-testid="backlinks-count">
          <ArrowDownLeft size={11} />
          反链 {backlinkCount}
        </span>
        <span className="knote-pill">
          <ArrowUpRight size={11} />
          出链 {outgoingCount}
        </span>
        {unresolvedCount > 0 && (
          <span className="knote-pill knote-pill-warn">
            <Unlink2 size={11} />
            未解析 {unresolvedCount}
          </span>
        )}
      </button>

      {expanded && (
        <div className="knote-links-body">
          {error ? (
            <div className="knote-links-empty">{error}</div>
          ) : !graph ? (
            <div className="knote-links-empty">正在读取链接索引…</div>
          ) : (
            <>
              <div className="knote-links-group">
                <div className="knote-links-group-title">反向链接</div>
                {graph.backlinks.length === 0 ? (
                  <div className="knote-links-empty">暂无其他笔记引用此文档</div>
                ) : (
                  <div className="knote-links-list">
                    {graph.backlinks.map((bl, idx) => (
                      <button
                        key={`${bl.src_path}-${bl.line}-${idx}`}
                        type="button"
                        className="knote-links-row"
                        data-testid={`backlink-item-${bl.src_path}`}
                        onClick={(e) => onOpenNote(bl.src_path, { split: e.metaKey || e.altKey })}
                      >
                        <div className="knote-links-row-main">
                          <span className="knote-ellipsis">{titleFromPath(bl.src_path)}</span>
                          {bl.readonly_protected && (
                            <span className="knote-pill knote-pill-warn" style={{ padding: '1px 6px', fontSize: 10.5 }}>
                              <Lock size={9} /> 保护区
                            </span>
                          )}
                        </div>
                        <span className="knote-links-row-meta">
                          {bl.src_path}:{bl.line}
                        </span>
                      </button>
                    ))}
                  </div>
                )}
              </div>

              {graph.outgoing.some((o) => o.resolved_path) && (
                <div className="knote-links-group">
                  <div className="knote-links-group-title">出站引用</div>
                  <div className="knote-links-chips">
                    {graph.outgoing
                      .filter((o): o is typeof o & { resolved_path: string } => Boolean(o.resolved_path))
                      .map((out, idx) => (
                        <button
                          key={`${out.resolved_path}-${out.line}-${idx}`}
                          type="button"
                          className="knote-link-chip"
                          onClick={(e) => onOpenNote(out.resolved_path, { split: e.metaKey || e.altKey })}
                        >
                          {out.alias || titleFromPath(out.resolved_path)}
                        </button>
                      ))}
                  </div>
                </div>
              )}

              {graph.unresolved.length > 0 && (
                <div className="knote-links-group">
                  <div className="knote-links-group-title">未解析目标</div>
                  <div className="knote-links-chips">
                    {graph.unresolved.map((target) => (
                      <span key={target} className="knote-link-chip knote-link-chip-missing">
                        [[{target}]]
                      </span>
                    ))}
                  </div>
                </div>
              )}
            </>
          )}
        </div>
      )}
    </section>
  );
}
