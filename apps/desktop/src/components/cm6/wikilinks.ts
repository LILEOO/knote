import {
  autocompletion,
  type Completion,
  type CompletionContext,
  type CompletionResult,
} from '@codemirror/autocomplete';
import { RangeSetBuilder } from '@codemirror/state';
import {
  Decoration,
  EditorView,
  ViewPlugin,
  WidgetType,
  type DecorationSet,
  type ViewUpdate,
} from '@codemirror/view';
import { coreClient } from '../../lib/coreClient';
import { activeSelectionTouches, focusChangedInTr } from './focus';

export interface NoteIndexEntry {
  path: string;
  title: string;
  stem: string;
}

export interface WikilinkOptions {
  getNotes: () => NoteIndexEntry[];
  getActivePath: () => string | null;
  onOpenTarget: (rawTarget: string, opts: { split: boolean }) => void;
}

const selectionTouches = activeSelectionTouches;

class WikilinkWidget extends WidgetType {
  constructor(
    readonly rawTarget: string,
    readonly label: string,
    readonly from: number,
    readonly onOpen: (rawTarget: string, opts: { split: boolean }) => void,
  ) {
    super();
  }

  eq(other: WikilinkWidget): boolean {
    return (
      other.rawTarget === this.rawTarget &&
      other.label === this.label &&
      other.from === this.from
    );
  }

  toDOM(view: EditorView): HTMLElement {
    const span = document.createElement('span');
    span.className = 'knote-wikilink';
    span.dataset.wikilinkTarget = this.rawTarget;
    span.textContent = this.label;
    span.title = `⌘ 点击打开「${this.rawTarget}」（⌘⌥ 点击分屏打开）`;

    span.addEventListener('mousedown', (e) => {
      if (e.metaKey || e.ctrlKey) {
        e.preventDefault();
        e.stopPropagation();
        this.onOpen(this.rawTarget, { split: e.altKey });
        return;
      }
      // Normal click places caret inside raw wikilink so the user can edit it seamlessly.
      e.preventDefault();
      view.dispatch({ selection: { anchor: this.from + 2 } });
      view.focus();
    });
    return span;
  }

  ignoreEvent(): boolean {
    return true;
  }
}

function computeWikilinkDecorations(
  view: EditorView,
  onOpen: (rawTarget: string, opts: { split: boolean }) => void,
): DecorationSet {
  const builder = new RangeSetBuilder<Decoration>();
  const doc = view.state.doc;
  let inFence: { ch: string; len: number } | null = null;

  for (let ln = 1; ln <= doc.lines; ln += 1) {
    const line = doc.line(ln);
    const text = line.text;
    const trimmed = text.trimStart();

    if (inFence) {
      let run = 0;
      while (run < trimmed.length && trimmed[run] === inFence.ch) run += 1;
      if (run >= inFence.len && trimmed.slice(run).trim().length === 0) {
        inFence = null;
      }
      continue;
    }

    const leadSpaces = text.length - trimmed.length;
    if (leadSpaces <= 3 && (trimmed.startsWith('```') || trimmed.startsWith('~~~'))) {
      const ch = trimmed[0];
      let run = 0;
      while (run < trimmed.length && trimmed[run] === ch) run += 1;
      if (run >= 3) {
        inFence = { ch, len: run };
        continue;
      }
    }

    let i = 0;
    let inlineTickLen = 0;
    while (i < text.length) {
      if (text[i] === '`') {
        const start = i;
        while (i < text.length && text[i] === '`') i += 1;
        const run = i - start;
        if (inlineTickLen === 0) inlineTickLen = run;
        else if (run === inlineTickLen) inlineTickLen = 0;
        continue;
      }
      if (inlineTickLen > 0) {
        i += 1;
        continue;
      }
      if (text[i] === '\\' && i + 1 < text.length) {
        i += 2;
        continue;
      }
      // Skip embeds ![[...]] (owned by richWidgets.ts)
      if (text[i] === '!' && text[i + 1] === '[' && text[i + 2] === '[') {
        const close = text.indexOf(']]', i + 3);
        i = close === -1 ? i + 3 : close + 2;
        continue;
      }
      if (text[i] === '[' && text[i + 1] === '[') {
        const close = text.indexOf(']]', i + 2);
        if (close !== -1) {
          const inner = text.slice(i + 2, close).trim();
          if (inner.length > 0) {
            const pipeIdx = inner.indexOf('|');
            const rawTarget = (pipeIdx === -1 ? inner : inner.slice(0, pipeIdx)).trim();
            const alias = pipeIdx === -1 ? '' : inner.slice(pipeIdx + 1).trim();
            const label = alias || rawTarget.split('/').pop() || rawTarget;
            const from = line.from + i;
            const to = line.from + close + 2;
            if (!selectionTouches(view.state, from, to)) {
              builder.add(
                from,
                to,
                Decoration.replace({
                  widget: new WikilinkWidget(rawTarget, label, from, onOpen),
                }),
              );
            }
          }
          i = close + 2;
          continue;
        }
      }
      i += 1;
    }
  }

  return builder.finish();
}

function createWikilinkCompletionSource(getNotes: () => NoteIndexEntry[]) {
  return (context: CompletionContext): CompletionResult | null => {
    const match = context.matchBefore(/\[\[([^\[\]\n]*)$/);
    if (!match) return null;

    const query = match.text.slice(2).trim().toLowerCase();
    const notes = getNotes();

    const stemCounts = new Map<string, number>();
    for (const note of notes) {
      const k = note.stem.toLowerCase();
      stemCounts.set(k, (stemCounts.get(k) ?? 0) + 1);
    }

    const afterCursor = context.state.doc.sliceString(context.pos, context.pos + 2);
    const hasClosingBrackets = afterCursor === ']]';

    const options: Completion[] = [];
    for (const note of notes) {
      const hay = `${note.title} ${note.stem} ${note.path}`.toLowerCase();
      if (query && !hay.includes(query)) continue;
      const isUniqueStem = (stemCounts.get(note.stem.toLowerCase()) ?? 0) === 1;
      const target = isUniqueStem ? note.stem : note.path.replace(/\.md$/i, '');
      options.push({
        label: note.stem,
        detail: note.path.includes('/') ? note.path.split('/').slice(0, -1).join('/') : '根目录',
        apply: (view, _completion, from, to) => {
          const insert = hasClosingBrackets ? target : `${target}]]`;
          const cursorPos = hasClosingBrackets ? from + insert.length + 2 : from + insert.length;
          view.dispatch({
            changes: { from, to, insert },
            selection: { anchor: cursorPos },
          });
        },
        boost: note.stem.toLowerCase().startsWith(query) ? 10 : 0,
      });
    }

    return {
      from: match.from + 2,
      options: options.slice(0, 40),
      filter: false,
    };
  };
}

class WikilinkHoverPreview {
  private popover: HTMLDivElement | null = null;
  private timer: number | null = null;
  private activeTarget: string | null = null;
  private requestId = 0;

  constructor(
    private readonly getActivePath: () => string | null,
    private readonly onOpenTarget: (rawTarget: string, opts: { split: boolean }) => void,
  ) {}

  scheduleShow(el: HTMLElement, rawTarget: string): void {
    if (this.activeTarget === rawTarget && this.popover) return;
    this.cancelTimer();
    this.timer = window.setTimeout(() => {
      void this.show(el, rawTarget);
    }, 180);
  }

  hideSoon(): void {
    this.cancelTimer();
    this.timer = window.setTimeout(() => {
      this.destroy();
    }, 140);
  }

  cancelTimer(): void {
    if (this.timer !== null) {
      window.clearTimeout(this.timer);
      this.timer = null;
    }
  }

  destroy(): void {
    this.cancelTimer();
    this.requestId += 1;
    this.activeTarget = null;
    if (this.popover) {
      this.popover.remove();
      this.popover = null;
    }
  }

  private async show(anchor: HTMLElement, rawTarget: string): Promise<void> {
    const reqId = ++this.requestId;
    this.activeTarget = rawTarget;

    let resolved: string | null = null;
    let previewText = '';
    try {
      resolved = await coreClient.resolveLink(rawTarget, this.getActivePath());
      if (reqId !== this.requestId) return;
      if (resolved && /\.md$/i.test(resolved)) {
        const doc = await coreClient.readNote(resolved);
        if (reqId !== this.requestId) return;
        previewText = doc.content
          .replace(/^---\r?\n[\s\S]*?\r?\n---\r?\n?/, '')
          .trim()
          .slice(0, 260);
      }
    } catch {
      if (reqId !== this.requestId) return;
    }

    if (this.popover) {
      this.popover.remove();
    }
    const card = document.createElement('div');
    card.className = 'knote-hover-card';
    card.setAttribute('data-testid', 'wikilink-hover-card');

    const header = document.createElement('div');
    header.className = 'knote-hover-card-header';

    const title = document.createElement('div');
    title.className = 'knote-hover-card-title';
    title.textContent = resolved ? (resolved.split('/').pop()?.replace(/\.md$/i, '') ?? rawTarget) : rawTarget;
    header.appendChild(title);

    if (resolved) {
      const openBtn = document.createElement('button');
      openBtn.type = 'button';
      openBtn.className = 'knote-btn knote-btn-surface';
      openBtn.style.padding = '3px 9px';
      openBtn.style.fontSize = '11.5px';
      openBtn.textContent = '打开';
      openBtn.addEventListener('click', (e) => {
        e.preventDefault();
        e.stopPropagation();
        this.destroy();
        this.onOpenTarget(rawTarget, { split: e.altKey });
      });
      header.appendChild(openBtn);
    }

    card.appendChild(header);

    const pathEl = document.createElement('div');
    pathEl.className = 'knote-hover-card-path';
    pathEl.textContent = resolved ?? '未找到对应笔记（点击可创建或修正链接）';
    card.appendChild(pathEl);

    if (previewText) {
      const body = document.createElement('div');
      body.className = 'knote-hover-card-body';
      body.textContent = previewText;
      card.appendChild(body);
    }

    const hint = document.createElement('div');
    hint.className = 'knote-hover-card-hint';
    hint.textContent = resolved ? '⌘ 点击跳转 · ⌘⌥ 点击分屏打开' : '未解析双链';
    card.appendChild(hint);

    card.addEventListener('mouseenter', () => this.cancelTimer());
    card.addEventListener('mouseleave', () => this.hideSoon());

    document.body.appendChild(card);
    this.popover = card;

    const rect = anchor.getBoundingClientRect();
    const cardRect = card.getBoundingClientRect();
    const top =
      rect.bottom + 8 + cardRect.height > window.innerHeight
        ? Math.max(8, rect.top - cardRect.height - 8)
        : rect.bottom + 8;
    const left = Math.min(
      Math.max(8, rect.left),
      Math.max(8, window.innerWidth - cardRect.width - 12),
    );
    card.style.top = `${top}px`;
    card.style.left = `${left}px`;
  }
}

export function createWikilinkExtensions(options: WikilinkOptions) {
  const hoverPreview = new WikilinkHoverPreview(options.getActivePath, options.onOpenTarget);

  const plugin = ViewPlugin.fromClass(
    class {
      decorations: DecorationSet;
      constructor(view: EditorView) {
        this.decorations = computeWikilinkDecorations(view, options.onOpenTarget);
      }
      update(update: ViewUpdate) {
        if (
          update.docChanged ||
          update.selectionSet ||
          update.viewportChanged ||
          update.focusChanged ||
          focusChangedInTr(update.startState, update.state)
        ) {
          this.decorations = computeWikilinkDecorations(update.view, options.onOpenTarget);
        }
      }
      destroy() {
        hoverPreview.destroy();
      }
    },
    {
      decorations: (v) => v.decorations,
    },
  );

  const domHandlers = EditorView.domEventHandlers({
    mouseover(event) {
      const target = (event.target as HTMLElement | null)?.closest<HTMLElement>('[data-wikilink-target]');
      if (!target) return false;
      const rawTarget = target.dataset.wikilinkTarget;
      if (rawTarget) {
        hoverPreview.scheduleShow(target, rawTarget);
      }
      return false;
    },
    mouseout(event) {
      const target = (event.target as HTMLElement | null)?.closest<HTMLElement>('[data-wikilink-target]');
      if (target) {
        hoverPreview.hideSoon();
      }
      return false;
    },
    keydown(event) {
      if (event.key === 'Escape') {
        hoverPreview.destroy();
      }
      return false;
    },
    scroll() {
      hoverPreview.destroy();
      return false;
    },
  });

  const autocomplete = autocompletion({
    override: [createWikilinkCompletionSource(options.getNotes)],
    activateOnTyping: true,
    interactionDelay: 0,
    closeOnBlur: true,
    icons: false,
  });

  return [plugin, domHandlers, autocomplete];
}
