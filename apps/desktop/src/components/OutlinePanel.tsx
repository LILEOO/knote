import { useMemo, useState } from 'react';
import { ChevronDown, ChevronRight, ListTree } from 'lucide-react';
import { parseMarkdownHeadings } from '../lib/preferences';

interface OutlinePanelProps {
  content: string;
  onJumpToLine: (line: number) => void;
}

export function OutlinePanel({ content, onJumpToLine }: OutlinePanelProps) {
  const [expanded, setExpanded] = useState(true);
  const headings = useMemo(() => parseMarkdownHeadings(content), [content]);

  if (headings.length === 0) {
    return null;
  }

  const minLevel = headings.reduce(
    (min, h) => (h.level < min ? h.level : min),
    headings[0].level,
  );

  return (
    <section
      className="knote-rail-section knote-outline-section"
      data-testid="outline-panel"
      aria-label="文档大纲"
    >
      <button
        type="button"
        className="knote-rail-section-header knote-outline-toggle"
        aria-expanded={expanded}
        onClick={() => setExpanded((prev) => !prev)}
      >
        <span style={{ display: 'inline-flex', alignItems: 'center', gap: 5 }}>
          {expanded ? <ChevronDown size={12} /> : <ChevronRight size={12} />}
          <ListTree size={12} style={{ color: 'var(--accent)' }} />
          <span>大纲</span>
        </span>
        <span className="knote-rail-count">{headings.length}</span>
      </button>

      {expanded && (
        <div className="knote-rail-card knote-outline-card">
          <nav className="knote-outline-list" aria-label="标题导航">
            {headings.map((heading) => {
              const indent = Math.max(0, Math.min(4, heading.level - minLevel)) * 11;
              return (
                <button
                  key={heading.id}
                  type="button"
                  className={`knote-outline-item is-h${heading.level}`}
                  data-testid={`outline-item-${heading.line}`}
                  style={{ paddingLeft: `${8 + indent}px` }}
                  title={`${heading.text}（第 ${heading.line} 行）`}
                  onClick={() => onJumpToLine(heading.line)}
                >
                  <span className="knote-outline-marker" aria-hidden="true">
                    H{heading.level}
                  </span>
                  <span className="knote-ellipsis">{heading.text}</span>
                </button>
              );
            })}
          </nav>
        </div>
      )}
    </section>
  );
}
