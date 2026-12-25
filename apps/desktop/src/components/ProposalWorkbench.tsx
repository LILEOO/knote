import { useEffect, useMemo, useState } from 'react';
import {
  AlertTriangle,
  ArrowRight,
  Check,
  FilePlus2,
  FolderGit2,
  BookOpen,
  Link2,
  Moon,
  Volume2,
  X,
} from 'lucide-react';
import {
  CoreApiError,
  type CallerRole,
  type Proposal,
  type ProposalOp,
  type ProposalStatus,
} from '../lib/coreClient';

interface ProposalWorkbenchProps {
  open: boolean;
  proposals: Proposal[];
  pendingCount: number;
  loading: boolean;
  initialSelectedId?: string | null;
  onClose: () => void;
  onApprove: (id: string) => Promise<void>;
  onReject: (id: string, reason?: string) => Promise<void>;
  onOpenNote: (path: string) => void;
}

function callerLabel(role: CallerRole): string {
  switch (role) {
    case 'sleep_agent':
      return '睡眠巩固';
    case 'interactive_agent':
      return 'Agent';
    case 'human_ui':
      return '人工';
  }
}

function statusLabel(status: ProposalStatus): string {
  switch (status) {
    case 'pending':
      return '待处理';
    case 'approved':
      return '已接受';
    case 'rejected':
      return '已拒绝';
  }
}

function formatTime(ms: number): string {
  if (!ms) return '';
  const date = new Date(ms);
  return date.toLocaleString('zh-CN', {
    month: '2-digit',
    day: '2-digit',
    hour: '2-digit',
    minute: '2-digit',
  });
}

function buildAddedUnifiedDiff(path: string, content: string): string {
  const lines = content.split(/\r?\n/);
  const body = lines.map((line) => `+${line}`).join('\n');
  return `--- /dev/null\n+++ b/${path}\n@@ -0,0 +1,${lines.length} @@\n${body}`;
}

function DiffBlock({ path, diffText, badge }: { path: string; diffText: string; badge?: string }) {
  const lines = useMemo(() => diffText.split(/\r?\n/), [diffText]);
  return (
    <div className="knote-proposal-diff-card" data-testid="proposal-diff-block">
      <div className="knote-proposal-diff-header">
        <span className="knote-proposal-diff-path knote-ellipsis" title={path}>
          {path}
        </span>
        {badge && <span className="knote-pill">{badge}</span>}
      </div>
      <div className="knote-proposal-diff-body" role="region" aria-label={`${path} 变更预览`}>
        {lines.length === 0 || (lines.length === 1 && lines[0] === '') ? (
          <div className="knote-diff-line knote-diff-ctx">（无文本行差异）</div>
        ) : (
          lines.map((line, idx) => {
            let cls = 'knote-diff-ctx';
            if (line.startsWith('+++') || line.startsWith('---')) {
              cls = 'knote-diff-meta';
            } else if (line.startsWith('@@')) {
              cls = 'knote-diff-hunk';
            } else if (line.startsWith('+')) {
              cls = 'knote-diff-add';
            } else if (line.startsWith('-')) {
              cls = 'knote-diff-del';
            }
            return (
              <div key={`${idx}-${line.length}`} className={`knote-diff-line ${cls}`}>
                {line || ' '}
              </div>
            );
          })
        )}
      </div>
    </div>
  );
}

function renderOp(op: ProposalOp, idx: number) {
  switch (op.kind) {
    case 'edit_file':
      return (
        <div key={`edit-${idx}-${op.path}`} className="knote-proposal-op">
          <DiffBlock path={op.path} diffText={op.unified_diff} badge="修改" />
        </div>
      );
    case 'create_file':
      return (
        <div key={`create-${idx}-${op.path}`} className="knote-proposal-op">
          <DiffBlock
            path={op.path}
            diffText={buildAddedUnifiedDiff(op.path, op.content)}
            badge="新建"
          />
        </div>
      );
    case 'move_and_relink':
      return (
        <div key={`move-${idx}-${op.from}`} className="knote-proposal-op knote-proposal-op-group">
          <div className="knote-proposal-move-card">
            <div className="knote-proposal-move-title">
              <FilePlus2 size={14} strokeWidth={1.85} />
              <span>文件迁移与双链重算</span>
            </div>
            <div className="knote-proposal-move-paths">
              <code className="knote-proposal-path-chip">{op.from}</code>
              <ArrowRight size={13} strokeWidth={2} style={{ color: 'var(--text-tertiary)', flexShrink: 0 }} />
              <code className="knote-proposal-path-chip knote-proposal-path-dest">{op.to}</code>
            </div>
            {op.companion_audio_moves.length > 0 && (
              <div className="knote-proposal-audio-list">
                {op.companion_audio_moves.map(([aFrom, aTo]) => (
                  <div key={`${aFrom}-${aTo}`} className="knote-proposal-audio-row">
                    <Volume2 size={13} strokeWidth={1.85} />
                    <span className="knote-ellipsis">{aFrom}</span>
                    <ArrowRight size={11} />
                    <span className="knote-ellipsis">{aTo}</span>
                  </div>
                ))}
              </div>
            )}
          </div>
          {op.relink_edits.map((edit) => (
            <DiffBlock
              key={edit.path}
              path={edit.path}
              diffText={edit.unified_diff}
              badge="反链更新"
            />
          ))}
        </div>
      );
    case 'glossary_merge':
      return (
        <div key={`glossary-${idx}`} className="knote-proposal-op">
          <div className="knote-proposal-meta-card">
            <div className="knote-proposal-move-title">
              <BookOpen size={14} strokeWidth={1.85} />
              <span>术语表合并 · .agent-kb/glossary.yaml</span>
            </div>
            <div className="knote-proposal-glossary-list">
              {op.entries.map((entry) => (
                <div key={entry.canonical} className="knote-proposal-glossary-row">
                  <div className="knote-proposal-glossary-head">
                    <strong>{entry.canonical}</strong>
                    {entry.aliases.map((alias) => (
                      <span key={alias} className="knote-pill">
                        {alias}
                      </span>
                    ))}
                  </div>
                  {entry.description && (
                    <div className="knote-proposal-glossary-desc">{entry.description}</div>
                  )}
                </div>
              ))}
            </div>
          </div>
        </div>
      );
    case 'project_bind':
      return (
        <div key={`bind-${idx}-${op.project_id}`} className="knote-proposal-op">
          <div className="knote-proposal-meta-card">
            <div className="knote-proposal-move-title">
              <FolderGit2 size={14} strokeWidth={1.85} />
              <span>外部代码仓绑定 · .agent-kb/projects.yaml</span>
            </div>
            <div className="knote-proposal-bind-grid">
              <span className="knote-proposal-bind-label">项目 ID</span>
              <code>{op.project_id}</code>
              <span className="knote-proposal-bind-label">仓库路径</span>
              <code className="knote-ellipsis" title={op.repo_path}>
                {op.repo_path}
              </code>
              <span className="knote-proposal-bind-label">源码出站</span>
              <span className={`knote-pill${op.allow_source_egress ? ' knote-pill-warn' : ' knote-pill-ok'}`}>
                {op.allow_source_egress ? '允许源码 Diff' : '仅元数据 (metadata_only)'}
              </span>
            </div>
          </div>
        </div>
      );
  }
}

export function ProposalWorkbench({
  open,
  proposals,
  pendingCount,
  loading,
  initialSelectedId,
  onClose,
  onApprove,
  onReject,
  onOpenNote,
}: ProposalWorkbenchProps) {
  const [statusFilter, setStatusFilter] = useState<ProposalStatus>('pending');
  const [selectedId, setSelectedId] = useState<string | null>(null);
  const [actionBusy, setActionBusy] = useState(false);
  const [conflictError, setConflictError] = useState<string | null>(null);
  const [rejectOpen, setRejectOpen] = useState(false);
  const [rejectReason, setRejectReason] = useState('');

  const filtered = useMemo(
    () => proposals.filter((p) => p.status === statusFilter),
    [proposals, statusFilter],
  );

  useEffect(() => {
    if (!open || !initialSelectedId) return;
    const match = proposals.find((p) => p.id === initialSelectedId);
    if (match) {
      setStatusFilter(match.status);
      setSelectedId(match.id);
    }
  }, [open, initialSelectedId, proposals]);

  useEffect(() => {
    if (!open) {
      setConflictError(null);
      setRejectOpen(false);
      setRejectReason('');
      return;
    }
    if (filtered.length > 0 && !filtered.some((p) => p.id === selectedId)) {
      setSelectedId(filtered[0].id);
    } else if (filtered.length === 0) {
      setSelectedId(null);
    }
  }, [open, filtered, selectedId]);

  const activeProposal = useMemo(
    () => filtered.find((p) => p.id === selectedId) ?? null,
    [filtered, selectedId],
  );

  const handleApprove = async () => {
    if (!activeProposal || actionBusy) return;
    setActionBusy(true);
    setConflictError(null);
    try {
      await onApprove(activeProposal.id);
      setRejectOpen(false);
      setRejectReason('');
    } catch (err) {
      if (err instanceof CoreApiError && err.status === 409) {
        setConflictError(`原子提交已中止（409 冲突，磁盘未做任何改动）：${err.message}`);
      } else {
        setConflictError(err instanceof Error ? err.message : '接受提案失败');
      }
    } finally {
      setActionBusy(false);
    }
  };

  const handleReject = async () => {
    if (!activeProposal || actionBusy) return;
    setActionBusy(true);
    setConflictError(null);
    try {
      await onReject(activeProposal.id, rejectReason.trim() || undefined);
      setRejectOpen(false);
      setRejectReason('');
    } catch (err) {
      setConflictError(err instanceof Error ? err.message : '拒绝提案失败');
    } finally {
      setActionBusy(false);
    }
  };

  return (
    <div
      className="knote-proposal-overlay"
      data-open={open ? 'true' : 'false'}
      aria-hidden={!open}
      inert={open ? undefined : true}
    >
      <div className="knote-proposal-backdrop" onClick={onClose} />
      <section
        className="knote-proposal-sheet"
        data-testid="proposal-workbench"
        role="dialog"
        aria-modal="true"
        aria-label="提案审批工作台"
      >
        <header className="knote-proposal-header">
          <div className="knote-proposal-header-left">
            <Moon size={16} strokeWidth={1.9} style={{ color: 'var(--accent)' }} />
            <h2 className="knote-proposal-title">提案队列</h2>
            <span className="knote-pill" data-testid="proposal-workbench-count">
              {pendingCount} 待审
            </span>
          </div>

          <div className="knote-proposal-header-right">
            <div className="knote-segmented" role="tablist" aria-label="提案状态筛选">
              {(['pending', 'approved', 'rejected'] as ProposalStatus[]).map((st) => (
                <button
                  key={st}
                  type="button"
                  role="tab"
                  aria-selected={statusFilter === st}
                  className="knote-segmented-btn"
                  data-active={statusFilter === st}
                  onClick={() => {
                    setStatusFilter(st);
                    setConflictError(null);
                  }}
                >
                  {statusLabel(st)}
                </button>
              ))}
            </div>

            <button
              type="button"
              className="knote-btn knote-btn-icon"
              data-testid="proposal-close-btn"
              title="关闭提案队列 (Esc)"
              aria-label="关闭提案队列"
              onClick={onClose}
            >
              <X size={16} strokeWidth={1.85} />
            </button>
          </div>
        </header>

        <div className="knote-proposal-body">
          <aside className="knote-proposal-list" aria-label="提案列表">
            {loading && filtered.length === 0 ? (
              <div className="knote-proposal-empty-sm">加载中…</div>
            ) : filtered.length === 0 ? (
              <div className="knote-proposal-empty-sm" data-testid="proposal-empty-state">
                当前没有{statusLabel(statusFilter)}提案
              </div>
            ) : (
              filtered.map((item) => {
                const isActive = item.id === activeProposal?.id;
                return (
                  <button
                    key={item.id}
                    type="button"
                    className="knote-proposal-list-item"
                    data-active={isActive}
                    data-testid={`proposal-list-item-${item.id}`}
                    onClick={() => {
                      setSelectedId(item.id);
                      setConflictError(null);
                      setRejectOpen(false);
                    }}
                  >
                    <div className="knote-proposal-list-top">
                      <span className="knote-proposal-list-title knote-ellipsis">{item.title}</span>
                      {item.warnings.length > 0 && (
                        <AlertTriangle
                          size={13}
                          strokeWidth={2}
                          style={{ color: 'var(--semantic-orange)', flexShrink: 0 }}
                          aria-label="包含保护区告警"
                        />
                      )}
                    </div>
                    <div className="knote-proposal-list-meta">
                      <span>{callerLabel(item.created_by)}</span>
                      <span>·</span>
                      <span>{item.ops.length} 项变更</span>
                      <span>·</span>
                      <span>{formatTime(item.created_at_ms)}</span>
                    </div>
                  </button>
                );
              })
            )}
          </aside>

          <div className="knote-proposal-detail">
            {!activeProposal ? (
              <div className="knote-proposal-empty">
                <Moon size={28} strokeWidth={1.4} style={{ color: 'var(--text-tertiary)' }} />
                <div>从左侧选择一条提案查看红绿 Diff 与引用依据</div>
              </div>
            ) : (
              <>
                <div className="knote-proposal-detail-scroll">
                  <div className="knote-proposal-summary">
                    <div className="knote-proposal-summary-top">
                      <h3 className="knote-proposal-summary-title">{activeProposal.title}</h3>
                      <span
                        className={`knote-pill${
                          activeProposal.status === 'approved'
                            ? ' knote-pill-ok'
                            : activeProposal.status === 'rejected'
                              ? ' knote-pill-warn'
                              : ''
                        }`}
                      >
                        {statusLabel(activeProposal.status)}
                      </span>
                    </div>
                    <p className="knote-proposal-rationale">{activeProposal.rationale}</p>
                    <div className="knote-proposal-meta-row">
                      <span className="knote-pill">{callerLabel(activeProposal.created_by)}</span>
                      <span className="knote-proposal-time">{formatTime(activeProposal.created_at_ms)}</span>
                      <span className="knote-proposal-id">{activeProposal.id}</span>
                    </div>

                    {activeProposal.source_refs.length > 0 && (
                      <div className="knote-proposal-refs">
                        <span className="knote-proposal-refs-label">来源依据</span>
                        <div className="knote-proposal-ref-chips">
                          {activeProposal.source_refs.map((ref, idx) => (
                            <button
                              key={`${ref.path}-${ref.line ?? 0}-${idx}`}
                              type="button"
                              className="knote-proposal-ref-chip"
                              data-testid={`source-ref-chip-${ref.path}`}
                              title={ref.excerpt || ref.path}
                              onClick={() => {
                                onClose();
                                onOpenNote(ref.path);
                              }}
                            >
                              <Link2 size={11} strokeWidth={2} />
                              <span>
                                {ref.path}
                                {ref.line ? `:${ref.line}` : ''}
                              </span>
                            </button>
                          ))}
                        </div>
                      </div>
                    )}
                  </div>

                  {activeProposal.warnings.map((w, idx) => (
                    <div
                      key={`${w.path}-${w.line}-${idx}`}
                      className="knote-proposal-warning"
                      role="alert"
                      data-testid="proposal-warning-banner"
                    >
                      <AlertTriangle size={15} strokeWidth={2} style={{ color: 'var(--semantic-orange)', flexShrink: 0 }} />
                      <div>
                        <div className="knote-proposal-warning-title">只读保护区反链已跳过</div>
                        <div className="knote-proposal-warning-text">{w.message}</div>
                      </div>
                    </div>
                  ))}

                  {conflictError && (
                    <div
                      className="knote-proposal-conflict"
                      role="alert"
                      data-testid="proposal-conflict-banner"
                    >
                      <AlertTriangle size={15} strokeWidth={2} style={{ color: 'var(--semantic-red)', flexShrink: 0 }} />
                      <span>{conflictError}</span>
                    </div>
                  )}

                  {activeProposal.resolution_reason && (
                    <div className="knote-proposal-resolution">
                      拒绝原因：{activeProposal.resolution_reason}
                    </div>
                  )}

                  <div className="knote-proposal-ops">
                    {activeProposal.ops.map((op, idx) => renderOp(op, idx))}
                  </div>
                </div>

                {activeProposal.status === 'pending' && (
                  <footer className="knote-proposal-footer">
                    {rejectOpen ? (
                      <div className="knote-proposal-reject-row">
                        <input
                          type="text"
                          className="knote-proposal-reject-input"
                          placeholder="可选：填写拒绝原因…"
                          value={rejectReason}
                          onChange={(e) => setRejectReason(e.target.value)}
                          onKeyDown={(e) => {
                            if (e.key === 'Enter') void handleReject();
                          }}
                        />
                        <button
                          type="button"
                          className="knote-btn knote-btn-surface"
                          disabled={actionBusy}
                          onClick={() => setRejectOpen(false)}
                        >
                          取消
                        </button>
                        <button
                          type="button"
                          className="knote-btn knote-btn-danger"
                          data-testid="proposal-confirm-reject-btn"
                          disabled={actionBusy}
                          onClick={() => void handleReject()}
                        >
                          确认拒绝
                        </button>
                      </div>
                    ) : (
                      <>
                        <span className="knote-proposal-footer-hint">
                          接受前将校验全部文件 SHA-256，任一冲突整批中止
                        </span>
                        <div className="knote-proposal-footer-actions">
                          <button
                            type="button"
                            className="knote-btn knote-btn-surface"
                            data-testid="proposal-reject-btn"
                            disabled={actionBusy}
                            onClick={() => setRejectOpen(true)}
                          >
                            拒绝
                          </button>
                          <button
                            type="button"
                            className="knote-btn knote-btn-primary"
                            data-testid="proposal-approve-btn"
                            disabled={actionBusy}
                            onClick={() => void handleApprove()}
                          >
                            <Check size={14} strokeWidth={2.2} />
                            <span>{actionBusy ? '提交中…' : '接受'}</span>
                          </button>
                        </div>
                      </>
                    )}
                  </footer>
                )}
              </>
            )}
          </div>
        </div>
      </section>
    </div>
  );
}
