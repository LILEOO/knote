import { useMemo, useState } from 'react';
import { ChevronDown, ChevronRight, AlertCircle, Tag, X, Plus } from 'lucide-react';
import { stringify } from 'yaml';
import { parseFrontmatterDraft } from '../lib/frontmatter';

interface FrontmatterCardProps {
  draft: string;
  eol: '\r\n' | '\n';
  onUpdateDraft: (next: string) => void;
}

export function FrontmatterCard({ draft, onUpdateDraft }: FrontmatterCardProps) {
  const [expanded, setExpanded] = useState(true);
  const [newTag, setNewTag] = useState('');

  const parsed = useMemo(() => parseFrontmatterDraft(draft), [draft]);
  if (!parsed.hasFrontmatter) return null;

  const commitData = (nextData: Record<string, unknown>) => {
    const yamlText = stringify(nextData).trimEnd();
    const nextDraft = `---\n${yamlText}\n---\n${parsed.body}`;
    onUpdateDraft(nextDraft);
  };

  if (!parsed.valid) {
    return (
      <div className="knote-fm-card knote-fm-card-warn" data-testid="frontmatter-card">
        <div className="knote-fm-header">
          <AlertCircle size={14} style={{ color: 'var(--semantic-orange)', flexShrink: 0 }} />
          <span style={{ fontWeight: 550 }}>YAML Frontmatter 解析失败（已回退纯文本编辑）</span>
        </div>
        <div style={{ fontSize: 12, color: 'var(--text-secondary)', marginTop: 4 }}>
          {parsed.error}
        </div>
      </div>
    );
  }

  const entries = Object.entries(parsed.data);

  return (
    <section className="knote-fm-card" data-testid="frontmatter-card" aria-label="文档属性">
      <button
        type="button"
        className="knote-fm-toggle"
        onClick={() => setExpanded((prev) => !prev)}
      >
        {expanded ? <ChevronDown size={14} /> : <ChevronRight size={14} />}
        <span>属性</span>
        <span className="knote-fm-count">{entries.length}</span>
      </button>

      {expanded && (
        <div className="knote-fm-grid">
          {entries.map(([key, value]) => {
            if (Array.isArray(value) && key.toLowerCase() === 'tags') {
              const tags = value.map((v) => String(v));
              return (
                <div key={key} className="knote-fm-row">
                  <span className="knote-fm-key">
                    <Tag size={12} style={{ opacity: 0.7 }} />
                    {key}
                  </span>
                  <div className="knote-fm-tags">
                    {tags.map((tag, idx) => (
                      <span key={`${tag}-${idx}`} className="knote-fm-tag">
                        {tag}
                        <button
                          type="button"
                          className="knote-fm-tag-remove"
                          aria-label={`移除标签 ${tag}`}
                          onClick={() => {
                            const nextTags = tags.filter((_, i) => i !== idx);
                            commitData({ ...parsed.data, [key]: nextTags });
                          }}
                        >
                          <X size={10} />
                        </button>
                      </span>
                    ))}
                    <span className="knote-fm-tag-add">
                      <input
                        type="text"
                        placeholder="添加标签"
                        value={newTag}
                        onChange={(e) => setNewTag(e.target.value)}
                        onKeyDown={(e) => {
                          if (e.key === 'Enter' && newTag.trim()) {
                            e.preventDefault();
                            commitData({ ...parsed.data, [key]: [...tags, newTag.trim()] });
                            setNewTag('');
                          }
                        }}
                      />
                      <button
                        type="button"
                        aria-label="添加标签"
                        onClick={() => {
                          if (!newTag.trim()) return;
                          commitData({ ...parsed.data, [key]: [...tags, newTag.trim()] });
                          setNewTag('');
                        }}
                      >
                        <Plus size={11} />
                      </button>
                    </span>
                  </div>
                </div>
              );
            }

            if (typeof value === 'boolean') {
              return (
                <div key={key} className="knote-fm-row">
                  <span className="knote-fm-key">{key}</span>
                  <label className="knote-fm-bool">
                    <input
                      type="checkbox"
                      checked={value}
                      onChange={(e) =>
                        commitData({ ...parsed.data, [key]: e.target.checked })
                      }
                    />
                    <span>{value ? '是' : '否'}</span>
                  </label>
                </div>
              );
            }

            const display = Array.isArray(value)
              ? value.map((v) => String(v)).join(', ')
              : value === null || value === undefined
                ? ''
                : typeof value === 'object'
                  ? JSON.stringify(value)
                  : String(value);

            return (
              <div key={key} className="knote-fm-row">
                <span className="knote-fm-key">{key}</span>
                {typeof value === 'object' && value !== null ? (
                  <span className="knote-fm-readonly">{display}</span>
                ) : (
                  <input
                    type="text"
                    className="knote-fm-input"
                    value={display}
                    onChange={(e) =>
                      commitData({ ...parsed.data, [key]: e.target.value })
                    }
                  />
                )}
              </div>
            );
          })}
        </div>
      )}
    </section>
  );
}
