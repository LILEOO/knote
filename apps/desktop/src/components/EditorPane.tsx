import { useEffect, useMemo, useRef, useState } from 'react';
import { EditorState, Compartment } from '@codemirror/state';
import {
  EditorView,
  keymap,
  drawSelection,
  highlightSpecialChars,
  placeholder as cmPlaceholder,
} from '@codemirror/view';
import { defaultKeymap, history, historyKeymap, indentWithTab } from '@codemirror/commands';
import { markdown, markdownLanguage } from '@codemirror/lang-markdown';
import { HighlightStyle, syntaxHighlighting } from '@codemirror/language';
import { tags } from '@lezer/highlight';
import { AlertTriangle, Lock } from 'lucide-react';
import type { NoteDocument } from '../lib/coreClient';
import { editorFocusField, editorFocusTracker } from './cm6/focus';
import { livePreviewField } from './cm6/livePreview';
import { createWikilinkExtensions, type NoteIndexEntry } from './cm6/wikilinks';
import { createRichWidgetExtensions, insertAttachmentFromInput } from './cm6/richWidgets';
import { audioTimeField, createAudioSyncExtensions, setAudioTimeEffect } from './cm6/audioSync';
import { AudioTimelineBar } from './AudioTimelineBar';
import { FrontmatterCard } from './FrontmatterCard';
import { parseFrontmatterDraft } from '../lib/frontmatter';

interface EditorPaneProps {
  doc: NoteDocument | null;
  draft: string;
  eol: '\r\n' | '\n';
  theme: 'light' | 'dark';
  conflictMessage: string | null;
  notes: NoteIndexEntry[];
  readOnly?: boolean;
  onChangeDraft: (next: string) => void;
  onSave: () => void;
  onReloadFromDisk: () => void;
  onRenameTitle?: (nextTitle: string) => void;
  onOpenTarget: (rawTarget: string, opts: { split: boolean }) => void;
  onAttachmentError: (msg: string) => void;
  onRegisterAttachmentTrigger?: (fn: ((file: File) => void) | null) => void;
}

function buildEditorTheme(theme: 'light' | 'dark') {
  const isDark = theme === 'dark';
  return EditorView.theme(
    {
      '&': {
        backgroundColor: 'transparent',
        color: 'var(--text-primary)',
      },
      '.cm-content': {
        fontFamily: 'var(--font-sans)',
        caretColor: 'var(--accent)',
      },
      '.cm-cursor, .cm-dropCursor': {
        borderLeftColor: 'var(--accent)',
        borderLeftWidth: '2px',
      },
      '&.cm-focused > .cm-scroller > .cm-selectionLayer .cm-selectionBackground, .cm-selectionBackground, .cm-content ::selection':
        {
          backgroundColor: isDark ? 'rgba(10, 132, 255, 0.28)' : 'rgba(0, 122, 255, 0.16)',
        },
      '.cm-placeholder': {
        color: 'var(--text-tertiary)',
      },
    },
    { dark: isDark },
  );
}

function buildMarkdownHighlighting(theme: 'light' | 'dark') {
  const isDark = theme === 'dark';
  return HighlightStyle.define([
    {
      tag: tags.heading1,
      fontSize: '1.65em',
      fontWeight: '700',
      letterSpacing: '-0.025em',
      lineHeight: '1.25',
      color: 'var(--text-primary)',
    },
    {
      tag: tags.heading2,
      fontSize: '1.35em',
      fontWeight: '650',
      letterSpacing: '-0.02em',
      lineHeight: '1.3',
      color: 'var(--text-primary)',
    },
    {
      tag: tags.heading3,
      fontSize: '1.15em',
      fontWeight: '600',
      letterSpacing: '-0.015em',
      color: 'var(--text-primary)',
    },
    { tag: tags.strong, fontWeight: '650', color: 'var(--text-primary)' },
    { tag: tags.emphasis, fontStyle: 'italic' },
    {
      tag: [tags.link, tags.url],
      color: 'var(--accent)',
      textDecoration: 'none',
    },
    {
      tag: tags.monospace,
      fontFamily: 'var(--font-mono)',
      fontSize: '0.88em',
      color: isDark ? '#e5e5ea' : '#1d1d1f',
    },
    {
      tag: tags.quote,
      color: 'var(--text-secondary)',
      fontStyle: 'normal',
    },
    {
      tag: [tags.meta, tags.processingInstruction],
      color: 'var(--text-tertiary)',
      fontFamily: 'var(--font-mono)',
      fontSize: '0.9em',
    },
  ]);
}

function fileTitleFromPath(path: string): string {
  const base = path.split('/').pop() ?? path;
  return base.replace(/\.md$/i, '');
}

export function EditorPane({
  doc,
  draft,
  eol,
  theme,
  conflictMessage,
  notes,
  readOnly = false,
  onChangeDraft,
  onSave,
  onReloadFromDisk,
  onRenameTitle,
  onOpenTarget,
  onAttachmentError,
  onRegisterAttachmentTrigger,
}: EditorPaneProps) {
  const hostRef = useRef<HTMLDivElement | null>(null);
  const viewRef = useRef<EditorView | null>(null);
  const titleInputRef = useRef<HTMLInputElement | null>(null);
  const titleCommitDoneRef = useRef(false);
  const themeCompartmentRef = useRef(new Compartment());
  const richCompartmentRef = useRef(new Compartment());
  const audioSyncCompartmentRef = useRef(new Compartment());
  const seekSeqRef = useRef(0);
  const [seekRequest, setSeekRequest] = useState<{ sec: number; seq: number } | null>(null);
  const [editingTitle, setEditingTitle] = useState(false);
  const [titleDraft, setTitleDraft] = useState('');

  const parsedFrontmatter = useMemo(() => parseFrontmatterDraft(draft), [draft]);
  const audioRefPath = useMemo(() => {
    // Enable audio playback & click-to-seek in readOnly/split views too (read-only never mutates doc).
    if (!parsedFrontmatter.hasFrontmatter || !parsedFrontmatter.valid) return null;
    const raw = parsedFrontmatter.data.audio;
    if (typeof raw === 'string' && raw.trim().length > 0) return raw.trim();
    return null;
  }, [parsedFrontmatter]);

  const onSaveRef = useRef(onSave);
  const onChangeRef = useRef(onChangeDraft);
  const onOpenTargetRef = useRef(onOpenTarget);
  const onAttachmentErrorRef = useRef(onAttachmentError);
  const notesRef = useRef(notes);
  const themeRef = useRef(theme);
  const activePathRef = useRef<string | null>(doc?.path ?? null);
  const currentDocPathRef = useRef<string | null>(null);
  const suppressUpdateRef = useRef(false);

  onSaveRef.current = onSave;
  onChangeRef.current = onChangeDraft;
  onOpenTargetRef.current = onOpenTarget;
  onAttachmentErrorRef.current = onAttachmentError;
  notesRef.current = notes;
  themeRef.current = theme;
  activePathRef.current = doc?.path ?? null;

  const handleTimestampSeek = (sec: number) => {
    seekSeqRef.current += 1;
    setSeekRequest({ sec, seq: seekSeqRef.current });
  };

  useEffect(() => {
    setSeekRequest(null);
    setEditingTitle(false);
  }, [doc?.path]);

  useEffect(() => {
    if (!editingTitle) return;
    const raf = requestAnimationFrame(() => {
      const el = titleInputRef.current;
      if (!el) return;
      el.focus();
      el.select();
    });
    return () => cancelAnimationFrame(raf);
  }, [editingTitle]);

  const richOptions = () => ({
    getActivePath: () => activePathRef.current,
    getTheme: () => themeRef.current,
    readOnly,
    onAttachmentError: (msg: string) => onAttachmentErrorRef.current(msg),
    onOpenAsset: (rawTarget: string) => onOpenTargetRef.current(rawTarget, { split: false }),
  });

  // Create CodeMirror 6 instance once per mounted note container.
  useEffect(() => {
    const host = hostRef.current;
    if (!host || !doc) return;

    const initialNormalized = draft.replace(/\r\n/g, '\n');
    const fmParsed = parseFrontmatterDraft(initialNormalized);
    const initialAnchor =
      fmParsed.hasFrontmatter && fmParsed.valid
        ? Math.min(fmParsed.endOffset, initialNormalized.length)
        : 0;

    const state = EditorState.create({
      doc: initialNormalized,
      selection: { anchor: initialAnchor },
      extensions: [
        highlightSpecialChars(),
        drawSelection(),
        history(),
        EditorView.lineWrapping,
        EditorState.readOnly.of(readOnly),
        markdown({ base: markdownLanguage }),
        editorFocusField,
        editorFocusTracker,
        audioTimeField,
        livePreviewField,
        richCompartmentRef.current.of(createRichWidgetExtensions(richOptions())),
        audioSyncCompartmentRef.current.of(
          createAudioSyncExtensions({
            hasAudio: Boolean(audioRefPath),
            onSeek: handleTimestampSeek,
          }),
        ),
        ...createWikilinkExtensions({
          getNotes: () => notesRef.current,
          getActivePath: () => activePathRef.current,
          onOpenTarget: (rawTarget, opts) => onOpenTargetRef.current(rawTarget, opts),
        }),
        themeCompartmentRef.current.of([
          buildEditorTheme(theme),
          syntaxHighlighting(buildMarkdownHighlighting(theme)),
        ]),
        cmPlaceholder('开始书写 Markdown… 输入 [[ 插入双链'),
        keymap.of([
          {
            key: 'Mod-s',
            preventDefault: true,
            run: () => {
              if (!readOnly) onSaveRef.current();
              return true;
            },
          },
          indentWithTab,
          ...defaultKeymap,
          ...historyKeymap,
        ]),
        EditorView.updateListener.of((update) => {
          if (update.docChanged && !suppressUpdateRef.current && !readOnly) {
            onChangeRef.current(update.state.doc.toString());
          }
        }),
      ],
    });

    const view = new EditorView({ state, parent: host });
    viewRef.current = view;
    currentDocPathRef.current = doc.path;

    if (onRegisterAttachmentTrigger && !readOnly) {
      onRegisterAttachmentTrigger((file: File) => {
        void insertAttachmentFromInput(view, file, richOptions());
      });
    }

    return () => {
      if (onRegisterAttachmentTrigger && !readOnly) {
        onRegisterAttachmentTrigger(null);
      }
      view.destroy();
      viewRef.current = null;
      currentDocPathRef.current = null;
    };
    // Intentionally recreate editor cleanly on note path change for 0ms instant switch + isolated undo history.
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [doc?.path, readOnly]);

  // Reconfigure timestamp sync whenever audio binding appears or disappears.
  useEffect(() => {
    const view = viewRef.current;
    if (!view) return;
    view.dispatch({
      effects: [
        audioSyncCompartmentRef.current.reconfigure(
          createAudioSyncExtensions({
            hasAudio: Boolean(audioRefPath),
            onSeek: handleTimestampSeek,
          }),
        ),
        setAudioTimeEffect.of(null),
      ],
    });
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [Boolean(audioRefPath)]);

  // Keep theme + Mermaid diagrams in sync without losing cursor/undo history.
  useEffect(() => {
    const view = viewRef.current;
    if (!view) return;
    view.dispatch({
      effects: [
        themeCompartmentRef.current.reconfigure([
          buildEditorTheme(theme),
          syntaxHighlighting(buildMarkdownHighlighting(theme)),
        ]),
        richCompartmentRef.current.reconfigure(createRichWidgetExtensions(richOptions())),
      ],
    });
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [theme]);

  // Sync external reloads (e.g., after conflict reload or FrontmatterCard edits) without disrupting typing.
  useEffect(() => {
    const view = viewRef.current;
    if (!view || !doc || currentDocPathRef.current !== doc.path) return;
    const normalizedDraft = draft.replace(/\r\n/g, '\n');
    const currentText = view.state.doc.toString();
    if (currentText !== normalizedDraft) {
      suppressUpdateRef.current = true;
      view.dispatch({
        changes: { from: 0, to: currentText.length, insert: normalizedDraft },
      });
      suppressUpdateRef.current = false;
    }
  }, [draft, doc]);

  if (!doc) {
    return (
      <div
        style={{
          flex: 1,
          display: 'flex',
          alignItems: 'center',
          justifyContent: 'center',
          padding: 32,
        }}
      >
        <div
          className="knote-card"
          style={{
            padding: '28px 34px',
            maxWidth: 380,
            textAlign: 'center',
            display: 'flex',
            flexDirection: 'column',
            alignItems: 'center',
            gap: 12,
          }}
        >
          <span
            aria-hidden="true"
            style={{
              width: 44,
              height: 44,
              borderRadius: 12,
              background: 'linear-gradient(180deg, #1890ff 0%, #0066f5 100%)',
              display: 'inline-flex',
              alignItems: 'center',
              justifyContent: 'center',
              boxShadow: '0 6px 18px rgba(0, 122, 255, 0.24)',
            }}
          >
            <span
              style={{
                width: 19,
                height: 23,
                borderRadius: 4,
                background: '#ffffff',
                display: 'block',
              }}
            />
          </span>
          <h1
            style={{
              margin: '4px 0 0',
              fontFamily: 'var(--font-display)',
              fontSize: 18,
              fontWeight: 650,
              letterSpacing: '-0.02em',
              color: 'var(--text-primary)',
            }}
          >
            从左侧选择一条笔记
          </h1>
          <p style={{ margin: 0, fontSize: 13, color: 'var(--text-secondary)', lineHeight: 1.55 }}>
            直接读写纯 Markdown Vault，所有保存均经过 PathGuard 与 SHA-256 乐观锁原子落盘。
          </p>
          <div style={{ display: 'flex', gap: 8, marginTop: 4, flexWrap: 'wrap', justifyContent: 'center' }}>
            <span className="knote-pill">⌘K 全局检索</span>
            <span className="knote-pill">⌘S 原子保存</span>
            <span className="knote-pill">⌘B 切换侧栏</span>
          </div>
        </div>
      </div>
    );
  }

  const charCount = draft.replace(/\r\n/g, '\n').length;

  return (
    <div style={{ flex: 1, minHeight: 0, display: 'flex', flexDirection: 'column' }}>
      {conflictMessage && !readOnly && (
        <div className="knote-conflict-banner" role="alert" data-testid="conflict-banner">
          <div style={{ display: 'flex', alignItems: 'center', gap: 8, minWidth: 0 }}>
            <AlertTriangle size={16} style={{ color: 'var(--semantic-orange)', flexShrink: 0 }} />
            <span style={{ lineHeight: 1.4 }}>{conflictMessage}</span>
          </div>
          <button
            type="button"
            className="knote-btn knote-btn-surface"
            onClick={onReloadFromDisk}
          >
            重新加载磁盘版本
          </button>
        </div>
      )}

      {audioRefPath && (
        <AudioTimelineBar
          notePath={doc.path}
          audioRefPath={audioRefPath}
          seekRequest={seekRequest}
          onTimeUpdate={(sec) => {
            const view = viewRef.current;
            if (!view || !view.dom.isConnected) return;
            view.dispatch({ effects: setAudioTimeEffect.of(sec) });
          }}
        />
      )}

      <div className="knote-editor-scroll">
        <div className="knote-editor-column">
          {!readOnly && editingTitle ? (
            <input
              ref={titleInputRef}
              type="text"
              className="knote-note-title-input"
              data-testid="note-title-input"
              value={titleDraft}
              aria-label="重命名文件"
              onChange={(e) => setTitleDraft(e.target.value)}
              onKeyDown={(e) => {
                if (e.nativeEvent.isComposing) return;
                if (e.key === 'Enter') {
                  e.preventDefault();
                  if (titleCommitDoneRef.current) return;
                  titleCommitDoneRef.current = true;
                  const next = titleDraft.trim();
                  setEditingTitle(false);
                  if (next && next !== fileTitleFromPath(doc.path) && !/[\\/]/.test(next)) {
                    onRenameTitle?.(next);
                  }
                } else if (e.key === 'Escape') {
                  e.preventDefault();
                  titleCommitDoneRef.current = true;
                  setEditingTitle(false);
                }
              }}
              onBlur={() => {
                if (titleCommitDoneRef.current) return;
                titleCommitDoneRef.current = true;
                const next = titleDraft.trim();
                setEditingTitle(false);
                if (next && next !== fileTitleFromPath(doc.path) && !/[\\/]/.test(next)) {
                  onRenameTitle?.(next);
                }
              }}
            />
          ) : (
            <h1
              data-testid={readOnly ? 'split-note-title' : 'note-title'}
              className={!readOnly && onRenameTitle ? 'knote-note-title-editable' : undefined}
              title={!readOnly && onRenameTitle ? '点击重命名文件' : undefined}
              onClick={() => {
                if (readOnly || !onRenameTitle) return;
                titleCommitDoneRef.current = false;
                setTitleDraft(fileTitleFromPath(doc.path));
                setEditingTitle(true);
              }}
              style={{
                margin: '0 0 8px',
                fontFamily: 'var(--font-display)',
                fontSize: 21,
                fontWeight: 650,
                letterSpacing: '-0.02em',
                lineHeight: 1.3,
                color: 'var(--text-primary)',
                wordBreak: 'break-word',
              }}
            >
              {fileTitleFromPath(doc.path)}
            </h1>
          )}

          <div className="knote-note-meta">
            <span className="knote-pill" data-testid={readOnly ? undefined : 'note-sha'}>
              #{doc.sha256.slice(0, 8)}
            </span>
            <span className="knote-pill">{eol === '\r\n' ? 'CRLF' : 'LF'}</span>
            <span className="knote-pill">{charCount} 字符</span>
            {readOnly && <span className="knote-pill">分屏参考</span>}
            {doc.readonly_protected && (
              <span className="knote-pill knote-pill-warn">
                <Lock size={11} />
                只读保护区 · 仅人类保存
              </span>
            )}
          </div>

          {!readOnly && (
            <FrontmatterCard
              draft={draft}
              eol={eol}
              onUpdateDraft={onChangeDraft}
            />
          )}

          <div
            ref={hostRef}
            className="knote-cm-host"
            data-testid={readOnly ? 'split-cm-editor' : 'cm-editor'}
          />
        </div>
      </div>
    </div>
  );
}
