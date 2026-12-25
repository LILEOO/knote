import { useCallback, useEffect, useMemo, useRef, useState } from 'react';
import {
  ArrowRight,
  AtSign,
  Bot,
  CheckCircle2,
  ChevronDown,
  FilePlus2,
  FileText,
  History,
  Lock,
  Plus,
  Send,
  Settings,
  ShieldAlert,
  Star,
  Wrench,
  X,
} from 'lucide-react';
import {
  coreClient,
  type AgentProposalBadge,
  type AgentSessionSummary,
  type AgentStreamEvent,
  type AgentToolBadge,
  type LlmStatus,
  type ProjectManifest,
  type TreeEntry,
} from '../lib/coreClient';
import {
  findEmbeddedRepoForPath,
  shouldAutoAttachAgentContext,
} from '../lib/preferences';

interface AgentMessage {
  id: string;
  role: 'user' | 'assistant';
  content: string;
  explicitRefs: string[];
  toolCalls: AgentToolBadge[];
  proposals: AgentProposalBadge[];
}

interface RefOption {
  path: string;
  name: string;
  protected: boolean;
  egressBlocked: boolean;
  blockedRepoLabel?: string;
}

interface AgentChatPanelProps {
  vaultName: string;
  vaultId?: string;
  entries: TreeEntry[];
  projects: ProjectManifest[];
  activeNotePath: string | null;
  activeNoteProtected: boolean;
  activeNoteInEmbeddedRepo: boolean;
  activeSpace: ProjectManifest | null;
  onOpenNote: (path: string) => void;
  onOpenProposal: (proposalId: string) => void;
  onOpenSettings: () => void;
  onProposalCreated: () => void;
}

function flattenMarkdownNotes(
  entries: TreeEntry[],
  projects: ProjectManifest[],
  out: RefOption[] = [],
): RefOption[] {
  for (const e of entries) {
    if (e.name === '.agent-kb') continue;
    if (e.kind === 'file' && /\.(md|markdown)$/i.test(e.path)) {
      const embedded = findEmbeddedRepoForPath(e.path, projects);
      const egressBlocked = Boolean(embedded && !embedded.allow_source_egress);
      out.push({
        path: e.path,
        name: e.name.replace(/\.(md|markdown)$/i, ''),
        protected: Boolean(e.readonly_protected),
        egressBlocked,
        blockedRepoLabel: embedded?.label?.trim() || embedded?.path.split('/').pop() || embedded?.id,
      });
    } else if (e.kind === 'dir' && e.children) {
      flattenMarkdownNotes(e.children, projects, out);
    }
  }
  return out;
}

function renderInlineCode(text: string, keyPrefix: string) {
  const segments = text.split(/(`[^`]+`)/g);
  return segments.map((seg, idx) => {
    if (seg.startsWith('`') && seg.endsWith('`') && seg.length > 2) {
      return (
        <code key={`${keyPrefix}-c-${idx}`} className="knote-agent-code">
          {seg.slice(1, -1)}
        </code>
      );
    }
    return <span key={`${keyPrefix}-t-${idx}`}>{seg}</span>;
  });
}

function renderTextWithCitations(
  text: string,
  onOpenNote: (path: string) => void,
) {
  const parts: Array<string | { link: string; label: string }> = [];
  const regex = /\[\[([^\]|]+)(?:\|([^\]]+))?\]\]/g;
  let lastIndex = 0;
  let match: RegExpExecArray | null = null;
  while ((match = regex.exec(text)) !== null) {
    if (match.index > lastIndex) {
      parts.push(text.slice(lastIndex, match.index));
    }
    const target = match[1].trim();
    const label = (match[2] ?? target.split('/').pop() ?? target).trim();
    parts.push({ link: target, label });
    lastIndex = match.index + match[0].length;
  }
  if (lastIndex < text.length) {
    parts.push(text.slice(lastIndex));
  }

  return parts.map((part, idx) => {
    if (typeof part === 'string') {
      return <span key={idx}>{renderInlineCode(part, `p${idx}`)}</span>;
    }
    return (
      <button
        key={`${part.link}-${idx}`}
        type="button"
        className="knote-agent-citation"
        onClick={() => {
          void coreClient
            .resolveLink(part.link)
            .then((resolved) => onOpenNote(resolved ?? part.link))
            .catch(() => onOpenNote(part.link));
        }}
        title={`打开 [[${part.link}]]`}
      >
        {part.label}
      </button>
    );
  });
}

function makeSessionId(): string {
  return `ui-${Date.now().toString(36)}-${Math.random().toString(36).slice(2, 6)}`;
}

function sessionStorageKey(vaultName: string): string {
  return `knote.agent_session.${vaultName || 'default'}`;
}

function readSavedSessionId(vaultName: string): string {
  try {
    const saved = window.localStorage.getItem(sessionStorageKey(vaultName));
    if (saved && saved.trim()) return saved;
  } catch {
    // Ignore storage failures.
  }
  return makeSessionId();
}

function saveSessionId(vaultName: string, id: string): void {
  try {
    window.localStorage.setItem(sessionStorageKey(vaultName), id);
  } catch {
    // Ignore storage failures.
  }
}

function formatSessionTime(ms: number): string {
  if (!ms) return '';
  return new Date(ms).toLocaleString('zh-CN', {
    month: '2-digit',
    day: '2-digit',
    hour: '2-digit',
    minute: '2-digit',
  });
}

export function AgentChatPanel({
  vaultName,
  vaultId,
  entries,
  projects,
  activeNotePath,
  activeNoteProtected,
  activeNoteInEmbeddedRepo,
  activeSpace,
  onOpenNote,
  onOpenProposal,
  onOpenSettings,
  onProposalCreated,
}: AgentChatPanelProps) {
  const vaultKey = vaultId || vaultName;
  const [sessionId, setSessionId] = useState<string>(() => readSavedSessionId(vaultKey));
  const [sessions, setSessions] = useState<AgentSessionSummary[]>([]);
  const [sessionsOpen, setSessionsOpen] = useState(false);
  const [messages, setMessages] = useState<AgentMessage[]>([]);
  const [input, setInput] = useState('');
  const [explicitRefs, setExplicitRefs] = useState<string[]>([]);
  const [dismissedContextPath, setDismissedContextPath] = useState<string | null>(null);
  const [egressHint, setEgressHint] = useState<string | null>(null);
  const [pickerOpen, setPickerOpen] = useState(false);
  const [pickerQuery, setPickerQuery] = useState('');
  const [sending, setSending] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const [llmStatus, setLlmStatus] = useState<LlmStatus | null>(null);

  const scrollRef = useRef<HTMLDivElement | null>(null);
  const sessionsMenuRef = useRef<HTMLDivElement | null>(null);
  const prevVaultRef = useRef(vaultKey);
  const turnSeqRef = useRef(0);
  const abortRef = useRef<AbortController | null>(null);

  const refOptions = useMemo(
    () => flattenMarkdownNotes(entries, projects),
    [entries, projects],
  );

  const autoContextDecision = useMemo(
    () =>
      shouldAutoAttachAgentContext({
        activeNotePath,
        activeNoteProtected,
        activeNoteInEmbeddedRepo,
        projects,
      }),
    [activeNotePath, activeNoteProtected, activeNoteInEmbeddedRepo, projects],
  );

  const autoContextActive =
    autoContextDecision.attach &&
    Boolean(activeNotePath) &&
    dismissedContextPath !== activeNotePath &&
    !explicitRefs.includes(activeNotePath!);

  const filteredRefs = useMemo(() => {
    const q = pickerQuery.trim().toLowerCase();
    return refOptions
      .filter((opt) => !explicitRefs.includes(opt.path))
      .filter(
        (opt) =>
          !q ||
          opt.path.toLowerCase().includes(q) ||
          opt.name.toLowerCase().includes(q),
      )
      .slice(0, 12);
  }, [refOptions, pickerQuery, explicitRefs]);

  const refreshSessions = useCallback(async () => {
    try {
      const list = await coreClient.listAgentSessions();
      setSessions(list);
    } catch {
      // Non-fatal if session index is temporarily unavailable.
    }
  }, []);

  // Re-scope persisted session ID cleanly if vault changes.
  useEffect(() => {
    if (prevVaultRef.current === vaultKey) return;
    prevVaultRef.current = vaultKey;
    turnSeqRef.current += 1;
    abortRef.current?.abort();
    abortRef.current = null;
    setSending(false);
    setMessages([]);
    setExplicitRefs([]);
    setEgressHint(null);
    setDismissedContextPath(null);
    setError(null);
    setSessionId(readSavedSessionId(vaultKey));
    void refreshSessions();
  }, [vaultKey, refreshSessions]);

  // Reset dismissed context / stale hint when active note switches.
  useEffect(() => {
    setDismissedContextPath(null);
    setEgressHint(null);
  }, [activeNotePath]);

  useEffect(() => {
    return () => {
      turnSeqRef.current += 1;
      abortRef.current?.abort();
      abortRef.current = null;
    };
  }, []);

  useEffect(() => {
    if (prevVaultRef.current !== vaultKey) return;
    saveSessionId(vaultKey, sessionId);
    let cancelled = false;
    void coreClient
      .getAgentSession(sessionId)
      .then((sess) => {
        if (cancelled) return;
        setMessages(
          sess.records.map((rec) => ({
            id: rec.id,
            role: rec.role === 'user' ? 'user' : 'assistant',
            content: rec.content,
            explicitRefs: rec.explicit_refs ?? [],
            toolCalls: rec.tool_calls ?? [],
            proposals: rec.proposals ?? [],
          })),
        );
      })
      .catch(() => {
        if (!cancelled) setMessages([]);
      });
    return () => {
      cancelled = true;
    };
  }, [sessionId, vaultKey]);

  useEffect(() => {
    void refreshSessions();
  }, [refreshSessions]);

  useEffect(() => {
    void coreClient
      .getLlmSettings()
      .then(setLlmStatus)
      .catch(() => {});
  }, [messages.length]);

  useEffect(() => {
    if (!sessionsOpen) return;
    const onDocDown = (e: MouseEvent) => {
      if (
        sessionsMenuRef.current &&
        !sessionsMenuRef.current.contains(e.target as Node)
      ) {
        setSessionsOpen(false);
      }
    };
    window.addEventListener('mousedown', onDocDown);
    return () => window.removeEventListener('mousedown', onDocDown);
  }, [sessionsOpen]);

  useEffect(() => {
    if (scrollRef.current) {
      scrollRef.current.scrollTop = scrollRef.current.scrollHeight;
    }
  }, [messages, sending]);

  useEffect(() => {
    return () => {
      turnSeqRef.current += 1;
      abortRef.current?.abort();
      abortRef.current = null;
    };
  }, []);

  const handleSelectSession = (nextId: string) => {
    setSessionsOpen(false);
    if (nextId === sessionId) return;
    turnSeqRef.current += 1;
    abortRef.current?.abort();
    abortRef.current = null;
    setSending(false);
    setError(null);
    setExplicitRefs([]);
    setEgressHint(null);
    setSessionId(nextId);
  };

  const handleNewSession = () => {
    turnSeqRef.current += 1;
    abortRef.current?.abort();
    abortRef.current = null;
    setSending(false);
    setSessionsOpen(false);
    const next = makeSessionId();
    setSessionId(next);
    setMessages([]);
    setExplicitRefs([]);
    setDismissedContextPath(null);
    setEgressHint(null);
    setError(null);
  };

  const handleAddRef = (opt: RefOption) => {
    if (opt.egressBlocked) {
      const label = opt.blockedRepoLabel ? `「${opt.blockedRepoLabel}」` : '';
      setEgressHint(
        `「${opt.path}」位于未开启源码出站的本地代码仓${label}，已拦截引用；请先在右侧「代码仓」开启源码出站开关。`,
      );
      setPickerOpen(false);
      setPickerQuery('');
      return;
    }
    setEgressHint(null);
    setExplicitRefs((prev) => (prev.includes(opt.path) ? prev : [...prev, opt.path]));
    setPickerOpen(false);
    setPickerQuery('');
  };

  const handleSend = async () => {
    const prompt = input.trim();
    if (!prompt || sending) return;

    const seq = ++turnSeqRef.current;
    abortRef.current?.abort();
    const controller = new AbortController();
    abortRef.current = controller;

    const refsSnapshot = [...explicitRefs];
    // Re-evaluate safety invariant immediately before sending so protected / non-egress embedded notes never slip in.
    if (
      autoContextActive &&
      activeNotePath &&
      shouldAutoAttachAgentContext({
        activeNotePath,
        activeNoteProtected,
        activeNoteInEmbeddedRepo,
        projects,
      }).attach &&
      !refsSnapshot.includes(activeNotePath)
    ) {
      refsSnapshot.push(activeNotePath);
    }

    // Per-turn explicit opt-in: clear manual `@引用` immediately so protected notes never stick to future turns.
    setExplicitRefs([]);
    setInput('');
    setError(null);
    setEgressHint(null);
    setSending(true);
    setPickerOpen(false);

    const userMsg: AgentMessage = {
      id: `u-${Date.now()}`,
      role: 'user',
      content: prompt,
      explicitRefs: refsSnapshot,
      toolCalls: [],
      proposals: [],
    };
    const assistantId = `a-${Date.now()}`;
    const assistantMsg: AgentMessage = {
      id: assistantId,
      role: 'assistant',
      content: '',
      explicitRefs: [],
      toolCalls: [],
      proposals: [],
    };
    setMessages((prev) => [...prev, userMsg, assistantMsg]);

    const applyEvent = (evt: AgentStreamEvent) => {
      if (turnSeqRef.current !== seq) return;
      if (evt.type === 'text_delta') {
        setMessages((prev) =>
          prev.map((m) =>
            m.id === assistantId
              ? { ...m, content: m.content ? `${m.content}${evt.delta}` : evt.delta }
              : m,
          ),
        );
      } else if (evt.type === 'tool_call_start') {
        setMessages((prev) =>
          prev.map((m) =>
            m.id === assistantId
              ? {
                  ...m,
                  toolCalls: [
                    ...m.toolCalls,
                    {
                      call_id: evt.call_id,
                      tool: evt.tool,
                      ok: true,
                      summary: '执行中…',
                      egress_filtered: false,
                    },
                  ],
                }
              : m,
          ),
        );
      } else if (evt.type === 'tool_call_result') {
        setMessages((prev) =>
          prev.map((m) => {
            if (m.id !== assistantId) return m;
            const exists = m.toolCalls.some((tc) => tc.call_id === evt.call_id);
            const nextBadge: AgentToolBadge = {
              call_id: evt.call_id,
              tool: evt.tool,
              ok: evt.ok,
              summary: evt.summary,
              egress_filtered: evt.egress_filtered,
            };
            return {
              ...m,
              toolCalls: exists
                ? m.toolCalls.map((tc) => (tc.call_id === evt.call_id ? nextBadge : tc))
                : [...m.toolCalls, nextBadge],
            };
          }),
        );
      } else if (evt.type === 'proposal_created') {
        onProposalCreated();
        setMessages((prev) =>
          prev.map((m) =>
            m.id === assistantId
              ? {
                  ...m,
                  proposals: [
                    ...m.proposals,
                    { proposal_id: evt.proposal_id, title: evt.title },
                  ],
                }
              : m,
          ),
        );
      } else if (evt.type === 'error') {
        setError(evt.message);
      }
    };

    try {
      await coreClient.streamAgentChat(
        sessionId,
        prompt,
        refsSnapshot,
        applyEvent,
        controller.signal,
      );
      void refreshSessions();
    } catch (err) {
      if (turnSeqRef.current !== seq) return;
      if (err instanceof DOMException && err.name === 'AbortError') return;
      setError(err instanceof Error ? err.message : 'Agent 调用失败');
    } finally {
      if (turnSeqRef.current === seq) {
        abortRef.current = null;
        setSending(false);
      }
    }
  };

  const activeSessionSummary = sessions.find((s) => s.id === sessionId);
  const currentSessionLabel = activeSessionSummary?.title || (messages.length > 0 ? '当前对话' : '新对话');

  return (
    <div className="knote-agent-panel" data-testid="agent-chat-panel">
      <div className="knote-agent-topbar">
        <div className="knote-agent-session-wrap" ref={sessionsMenuRef}>
          <button
            type="button"
            className="knote-agent-session-btn"
            data-testid="agent-sessions-trigger"
            aria-expanded={sessionsOpen}
            aria-label="切换历史会话"
            title="切换历史会话"
            onClick={() => {
              const next = !sessionsOpen;
              setSessionsOpen(next);
              if (next) void refreshSessions();
            }}
          >
            <History size={12} strokeWidth={1.9} style={{ color: 'var(--text-tertiary)', flexShrink: 0 }} />
            <span className="knote-ellipsis">{currentSessionLabel}</span>
            <ChevronDown size={11} style={{ color: 'var(--text-tertiary)', flexShrink: 0 }} />
          </button>

          {sessionsOpen && (
            <div className="knote-agent-session-menu" data-testid="agent-sessions-menu" role="menu">
              <div className="knote-agent-session-menu-head">
                <span>历史会话</span>
                <span className="knote-rail-count">{sessions.length}</span>
              </div>
              {sessions.length === 0 ? (
                <div className="knote-rail-empty" style={{ padding: '10px 8px' }}>
                  暂无已保存的历史会话
                </div>
              ) : (
                <div className="knote-agent-session-list">
                  {sessions.map((s) => (
                    <button
                      key={s.id}
                      type="button"
                      role="menuitem"
                      className={`knote-agent-session-item${s.id === sessionId ? ' is-active' : ''}`}
                      data-testid={`agent-session-item-${s.id}`}
                      onClick={() => handleSelectSession(s.id)}
                    >
                      <span className="knote-ellipsis knote-agent-session-title">
                        {s.title || '未命名会话'}
                      </span>
                      <span className="knote-agent-session-meta">
                        {s.message_count} 条 · {formatSessionTime(s.updated_at_ms)}
                      </span>
                    </button>
                  ))}
                </div>
              )}
            </div>
          )}
        </div>

        <div style={{ display: 'flex', alignItems: 'center', gap: 4, flexShrink: 0 }}>
          <span
            className={`knote-agent-dot${llmStatus?.ready ? ' is-ready' : ''}`}
            title={
              llmStatus?.ready
                ? llmStatus.active_provider === 'gemini'
                  ? `LLM 就绪: ${llmStatus.gemini_model}`
                  : `LLM 就绪: ${llmStatus.openai_model}`
                : '未配置 LLM'
            }
          />
          <button
            type="button"
            className="knote-btn knote-btn-icon"
            title="配置 BYOK LLM"
            aria-label="打开设置"
            onClick={onOpenSettings}
          >
            <Settings size={13} strokeWidth={1.85} />
          </button>
          <button
            type="button"
            className="knote-btn knote-btn-icon"
            data-testid="agent-new-session-btn"
            title="新建对话"
            aria-label="新建对话"
            onClick={handleNewSession}
          >
            <Plus size={14} strokeWidth={1.9} />
          </button>
        </div>
      </div>

      <div className="knote-agent-messages" ref={scrollRef} data-testid="agent-messages">
        {messages.length === 0 ? (
          <div className="knote-agent-empty">
            <div className="knote-rail-agent-icon" aria-hidden="true">
              <Bot size={20} strokeWidth={1.75} />
            </div>
            <div className="knote-rail-agent-title">Knote 内置 Agent</div>
            <p className="knote-rail-muted">
              与外部 MCP 共享同一套原子原语。改写 <code>wiki/</code>、术语表或跨文件移动会生成红绿 Diff 提案。
            </p>
            <p className="knote-rail-muted">
              只读保护区与未开启源码出站的本地代码仓不会自动带入上下文。
            </p>
            {!llmStatus?.ready && (
              <button
                type="button"
                className="knote-btn knote-btn-surface"
                style={{ marginTop: 8 }}
                onClick={onOpenSettings}
              >
                前往设置配置 LLM
              </button>
            )}
          </div>
        ) : (
          messages.map((msg) => (
            <div
              key={msg.id}
              className={`knote-agent-msg ${msg.role === 'user' ? 'is-user' : 'is-assistant'}`}
              data-testid={`agent-msg-${msg.role}`}
            >
              {msg.explicitRefs.length > 0 && (
                <div className="knote-agent-msg-refs">
                  {msg.explicitRefs.map((refPath) => (
                    <span key={refPath} className="knote-agent-ref-badge" title={refPath}>
                      <AtSign size={10} />
                      <span className="knote-ellipsis">{refPath.split('/').pop()}</span>
                    </span>
                  ))}
                </div>
              )}

              {msg.toolCalls.length > 0 && (
                <div className="knote-agent-tools" data-testid="agent-tool-calls">
                  {msg.toolCalls.map((tc) => (
                    <div
                      key={tc.call_id}
                      className={`knote-agent-tool-pill${
                        tc.egress_filtered ? ' is-warn' : tc.ok ? '' : ' is-err'
                      }`}
                      data-testid={`agent-tool-pill-${tc.tool}`}
                      title={tc.summary}
                    >
                      {tc.egress_filtered ? (
                        <ShieldAlert size={11} style={{ flexShrink: 0 }} />
                      ) : tc.ok ? (
                        <CheckCircle2 size={11} style={{ flexShrink: 0 }} />
                      ) : (
                        <Wrench size={11} style={{ flexShrink: 0 }} />
                      )}
                      <span className="knote-agent-tool-name">{tc.tool}</span>
                      <span className="knote-ellipsis knote-agent-tool-summary">{tc.summary}</span>
                    </div>
                  ))}
                </div>
              )}

              {(msg.content || (sending && msg.role === 'assistant')) && (
                <div className="knote-agent-bubble">
                  {msg.content ? (
                    msg.content.split(/\n{2,}/).map((para, idx) => (
                      <p key={idx} className="knote-agent-para">
                        {renderTextWithCitations(para, onOpenNote)}
                      </p>
                    ))
                  ) : (
                    <span className="knote-agent-thinking">思考与调用工具中…</span>
                  )}
                </div>
              )}

              {msg.proposals.length > 0 && (
                <div className="knote-agent-proposals">
                  {msg.proposals.map((prop) => (
                    <button
                      key={prop.proposal_id}
                      type="button"
                      className="knote-agent-proposal-card"
                      data-testid={`agent-proposal-card-${prop.proposal_id}`}
                      onClick={() => onOpenProposal(prop.proposal_id)}
                    >
                      <FilePlus2
                        size={14}
                        strokeWidth={1.9}
                        style={{ color: 'var(--accent)', flexShrink: 0 }}
                      />
                      <div style={{ minWidth: 0, flex: 1, textAlign: 'left' }}>
                        <div className="knote-agent-proposal-label">已生成待审提案</div>
                        <div className="knote-agent-proposal-title knote-ellipsis" title={prop.title}>
                          {prop.title}
                        </div>
                      </div>
                      <ArrowRight size={13} style={{ color: 'var(--accent)', flexShrink: 0 }} />
                    </button>
                  ))}
                </div>
              )}
            </div>
          ))
        )}
      </div>

      {error && (
        <div className="knote-agent-error" role="alert" data-testid="agent-error-banner">
          <span style={{ minWidth: 0, overflowWrap: 'anywhere' }}>{error}</span>
          <button
            type="button"
            className="knote-btn knote-btn-icon"
            aria-label="关闭错误"
            onClick={() => setError(null)}
          >
            <X size={12} />
          </button>
        </div>
      )}

      {egressHint && (
        <div className="knote-agent-egress-hint" role="alert" data-testid="agent-egress-blocked-hint">
          <ShieldAlert size={13} style={{ flexShrink: 0, marginTop: 1 }} />
          <span style={{ minWidth: 0, overflowWrap: 'anywhere', flex: 1 }}>{egressHint}</span>
          <button
            type="button"
            className="knote-btn knote-btn-icon"
            aria-label="关闭提示"
            onClick={() => setEgressHint(null)}
          >
            <X size={11} />
          </button>
        </div>
      )}

      <div className="knote-agent-composer">
        {autoContextActive && activeNotePath && (
          <div className="knote-agent-context-row">
            <span
              className="knote-agent-context-pill"
              data-testid="agent-auto-context-pill"
              title={`将自动随本轮消息带入当前笔记：${activeNotePath}`}
            >
              <FileText size={10} style={{ flexShrink: 0 }} />
              <span className="knote-ellipsis">{activeNotePath.split('/').pop()}</span>
              {activeSpace && (
                <span className="knote-agent-context-space">
                  <Star size={9} fill="currentColor" />
                  <span className="knote-ellipsis">{activeSpace.display_name}</span>
                </span>
              )}
              <button
                type="button"
                aria-label="移除当前上下文"
                data-testid="agent-auto-context-dismiss"
                onClick={() => setDismissedContextPath(activeNotePath)}
              >
                <X size={10} />
              </button>
            </span>
          </div>
        )}

        {!autoContextDecision.attach &&
          activeNotePath &&
          (autoContextDecision.reason === 'protected' ||
            autoContextDecision.reason === 'embedded_no_egress') && (
            <div
              className="knote-agent-context-suppressed"
              data-testid="agent-context-suppressed"
            >
              <Lock size={10} style={{ flexShrink: 0 }} />
              <span className="knote-ellipsis">
                {autoContextDecision.reason === 'protected'
                  ? '保护区笔记不自动带入（需手动 @引用）'
                  : '本地代码仓未开启源码出站，不自动带入'}
              </span>
            </div>
          )}

        {explicitRefs.length > 0 && (
          <div className="knote-agent-ref-chips" data-testid="agent-explicit-refs">
            {explicitRefs.map((refPath) => (
              <span key={refPath} className="knote-agent-ref-chip" title={refPath}>
                <AtSign size={10} style={{ flexShrink: 0 }} />
                <span className="knote-ellipsis">{refPath.split('/').pop()}</span>
                <button
                  type="button"
                  aria-label={`移除引用 ${refPath}`}
                  onClick={() =>
                    setExplicitRefs((prev) => prev.filter((item) => item !== refPath))
                  }
                >
                  <X size={10} />
                </button>
              </span>
            ))}
          </div>
        )}

        {pickerOpen && (
          <div className="knote-agent-ref-popover" data-testid="agent-ref-picker">
            <input
              type="text"
              className="knote-input"
              placeholder="搜索要显式 @引用的笔记…"
              value={pickerQuery}
              onChange={(e) => setPickerQuery(e.target.value)}
              autoFocus
            />
            <div className="knote-agent-ref-list">
              {filteredRefs.length === 0 ? (
                <div className="knote-rail-empty">无匹配笔记</div>
              ) : (
                filteredRefs.map((opt) => (
                  <button
                    key={opt.path}
                    type="button"
                    className={`knote-agent-ref-option${opt.egressBlocked ? ' is-blocked' : ''}`}
                    data-egress-blocked={opt.egressBlocked ? 'true' : undefined}
                    data-testid={`agent-ref-option-${opt.path}`}
                    onClick={() => handleAddRef(opt)}
                    title={opt.path}
                  >
                    <span className="knote-ellipsis">{opt.path}</span>
                    {opt.egressBlocked ? (
                      <span className="knote-pill knote-pill-warn" style={{ padding: '1px 5px', fontSize: 10, flexShrink: 0 }}>
                        <ShieldAlert size={9} /> 出站已关
                      </span>
                    ) : (
                      opt.protected && (
                        <span className="knote-pill knote-pill-warn" style={{ padding: '1px 5px', fontSize: 10, flexShrink: 0 }}>
                          <Lock size={9} /> 保护区
                        </span>
                      )
                    )}
                  </button>
                ))
              )}
            </div>
          </div>
        )}

        <div className="knote-agent-input-wrap">
          <textarea
            className="knote-agent-textarea"
            data-testid="agent-input"
            rows={2}
            placeholder="提问或让 Agent 提议 Wiki 更新…"
            value={input}
            onChange={(e) => setInput(e.target.value)}
            onKeyDown={(e) => {
              if (e.key === 'Enter' && !e.shiftKey && !e.nativeEvent.isComposing) {
                e.preventDefault();
                void handleSend();
              }
            }}
          />
          <div className="knote-agent-actions">
            <button
              type="button"
              className={`knote-btn knote-btn-surface${pickerOpen ? ' knote-btn-icon-active' : ''}`}
              data-testid="agent-ref-picker-btn"
              style={{ padding: '4px 8px', fontSize: 11.5 }}
              onClick={() => setPickerOpen((prev) => !prev)}
            >
              <AtSign size={12} />
              引用
            </button>
            <button
              type="button"
              className="knote-btn knote-btn-primary"
              data-testid="agent-send-btn"
              style={{ padding: '5px 10px', fontSize: 12 }}
              disabled={sending || !input.trim()}
              onClick={() => void handleSend()}
            >
              <Send size={12} />
              <span>{sending ? '运行中…' : '发送'}</span>
            </button>
          </div>
        </div>
      </div>
    </div>
  );
}
