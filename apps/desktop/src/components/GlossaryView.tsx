import { useEffect, useMemo, useState } from 'react';
import { ArrowRight, Plus, Search, Tag, X } from 'lucide-react';
import {
  coreClient,
  type GlossaryEntry,
  type ProjectManifest,
} from '../lib/coreClient';

interface GlossaryViewProps {
  entries: GlossaryEntry[];
  glossarySha: string | null;
  projects: ProjectManifest[];
  onRefresh: () => void;
  onProposed: () => void;
  onClose: () => void;
}

export function GlossaryView({
  entries,
  glossarySha,
  projects,
  onRefresh,
  onProposed,
  onClose,
}: GlossaryViewProps) {
  const [query, setQuery] = useState('');
  const [scopeProject, setScopeProject] = useState<string>('all');
  const [matchedCanonicals, setMatchedCanonicals] = useState<Set<string>>(new Set());
  const [canonical, setCanonical] = useState('');
  const [aliasesRaw, setAliasesRaw] = useState('');
  const [description, setDescription] = useState('');
  const [submitting, setSubmitting] = useState(false);
  const [feedback, setFeedback] = useState<string | null>(null);
  const [error, setError] = useState<string | null>(null);

  useEffect(() => {
    const trimmed = query.trim();
    if (!trimmed) {
      setMatchedCanonicals(new Set());
      return;
    }
    let cancelled = false;
    void coreClient
      .lookupGlossary(trimmed)
      .then((matches) => {
        if (!cancelled) {
          setMatchedCanonicals(new Set(matches.map((m) => m.canonical.toLowerCase())));
        }
      })
      .catch(() => {
        if (!cancelled) setMatchedCanonicals(new Set());
      });
    return () => {
      cancelled = true;
    };
  }, [query]);

  const filtered = useMemo(() => {
    const q = query.trim().toLowerCase();
    return entries.filter((entry) => {
      if (scopeProject !== 'all') {
        const pid = entry.project_id?.trim() ?? '';
        if (pid && pid.toLowerCase() !== scopeProject.toLowerCase()) {
          return false;
        }
      }
      if (!q) return true;
      return (
        matchedCanonicals.has(entry.canonical.toLowerCase()) ||
        entry.canonical.toLowerCase().includes(q) ||
        entry.aliases.some((a) => a.toLowerCase().includes(q)) ||
        (entry.description ?? '').toLowerCase().includes(q)
      );
    });
  }, [entries, query, scopeProject, matchedCanonicals]);

  const handleProposeTerm = async (e: React.FormEvent) => {
    e.preventDefault();
    const cleanCanon = canonical.trim();
    const aliases = aliasesRaw
      .split(/[，,]/)
      .map((s) => s.trim())
      .filter(Boolean);
    if (!cleanCanon) {
      setError('请填写标准术语名称');
      return;
    }
    setSubmitting(true);
    setError(null);
    setFeedback(null);
    try {
      await coreClient.createProposal({
        title: `术语纠偏：${cleanCanon}`,
        rationale:
          aliases.length > 0
            ? `合并别名/误听词 ${aliases.join('、')} → ${cleanCanon}`
            : `更新术语说明：${cleanCanon}`,
        ops: [
          {
            kind: 'glossary_merge',
            base_sha256: glossarySha ?? '',
            entries: [
              {
                canonical: cleanCanon,
                aliases,
                description: description.trim() || undefined,
              },
            ],
          },
        ],
        source_refs: [],
      });
      setCanonical('');
      setAliasesRaw('');
      setDescription('');
      setFeedback('已提交至待审提案队列，批准后原子写入 .agent-kb/glossary.yaml。');
      onProposed();
      onRefresh();
    } catch (err) {
      setError(err instanceof Error ? err.message : '提交术语提案失败');
    } finally {
      setSubmitting(false);
    }
  };

  return (
    <div className="knote-glossary-view" data-testid="glossary-view">
      <div className="knote-glossary-inner">
        <div className="knote-glossary-header">
          <div>
            <h1 className="knote-glossary-title">
              <Tag size={20} strokeWidth={2} style={{ color: 'var(--accent)' }} />
              <span>术语纠偏表</span>
            </h1>
            <p className="knote-glossary-subtitle">
              维护 <code>.agent-kb/glossary.yaml</code> 中的专有名词、ASR 误听词与说话人别名；检索（⌘K）会自动双向扩展同义词。
            </p>
          </div>
          <button
            type="button"
            className="knote-btn knote-btn-surface"
            onClick={onClose}
          >
            <X size={13} />
            返回文档
          </button>
        </div>

        <div className="knote-glossary-toolbar">
          <div className="knote-glossary-search-wrap">
            <Search size={14} style={{ color: 'var(--text-tertiary)', flexShrink: 0 }} />
            <input
              type="text"
              className="knote-glossary-search"
              data-testid="glossary-lookup-input"
              placeholder="输入错词、标准词或一句话测试术语匹配（如：星尘、java）…"
              value={query}
              onChange={(e) => setQuery(e.target.value)}
            />
          </div>
          {projects.length > 0 && (
            <div className="knote-segmented" role="tablist" aria-label="按项目筛选">
              <button
                type="button"
                className="knote-segmented-btn"
                data-active={scopeProject === 'all'}
                onClick={() => setScopeProject('all')}
              >
                全部
              </button>
              {projects.slice(0, 4).map((p) => (
                <button
                  key={p.id}
                  type="button"
                  className="knote-segmented-btn"
                  data-active={scopeProject === p.id}
                  onClick={() => setScopeProject(p.id)}
                >
                  {p.display_name}
                </button>
              ))}
            </div>
          )}
        </div>

        {/* Propose new glossary merge (proposal-only governance) */}
        <form className="knote-card knote-glossary-form" onSubmit={(e) => void handleProposeTerm(e)}>
          <div className="knote-glossary-form-title">
            <Plus size={14} strokeWidth={2.2} style={{ color: 'var(--accent)' }} />
            <span>提议新增 / 合并术语（经提案队列审批后落盘）</span>
          </div>
          <div className="knote-glossary-form-grid">
            <input
              type="text"
              className="knote-input"
              placeholder="标准词（如：星辰）"
              value={canonical}
              onChange={(e) => setCanonical(e.target.value)}
            />
            <input
              type="text"
              className="knote-input"
              placeholder="别名/错词（逗号分隔）"
              value={aliasesRaw}
              onChange={(e) => setAliasesRaw(e.target.value)}
            />
            <input
              type="text"
              className="knote-input"
              placeholder="备注（可选）"
              value={description}
              onChange={(e) => setDescription(e.target.value)}
            />
            <button
              type="submit"
              className="knote-btn knote-btn-primary"
              disabled={submitting}
            >
              {submitting ? '提交中…' : '提交提案'}
            </button>
          </div>
          {feedback && <div className="knote-form-feedback is-ok">{feedback}</div>}
          {error && <div className="knote-form-feedback is-err">{error}</div>}
        </form>

        <div className="knote-glossary-list" data-testid="glossary-list">
          {filtered.length === 0 ? (
            <div className="knote-card knote-glossary-empty">
              {entries.length === 0
                ? '暂未配置任何术语纠偏项，可通过上方表单提交首条术语映射。'
                : '未找到匹配的术语条目。'}
            </div>
          ) : (
            filtered.map((entry) => (
              <article
                key={`${entry.canonical}-${entry.project_id ?? 'global'}`}
                className="knote-card knote-glossary-item"
                data-testid={`glossary-item-${entry.canonical}`}
              >
                <div className="knote-glossary-item-head">
                  <div className="knote-glossary-mapping">
                    {entry.aliases.length > 0 && (
                      <>
                        <div className="knote-glossary-aliases">
                          {entry.aliases.map((alias) => (
                            <span key={alias} className="knote-pill">
                              {alias}
                            </span>
                          ))}
                        </div>
                        <ArrowRight size={13} style={{ color: 'var(--text-tertiary)', flexShrink: 0 }} />
                      </>
                    )}
                    <strong className="knote-glossary-canonical">{entry.canonical}</strong>
                  </div>
                  <div style={{ display: 'flex', gap: 6, flexShrink: 0 }}>
                    {entry.kind === 'speaker' && (
                      <span className="knote-pill">说话人</span>
                    )}
                    <span className="knote-pill">
                      {entry.project_id || '全局'}
                    </span>
                  </div>
                </div>
                {entry.description && (
                  <p className="knote-glossary-desc">{entry.description}</p>
                )}
              </article>
            ))
          )}
        </div>
      </div>
    </div>
  );
}
