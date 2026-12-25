import { RangeSetBuilder, StateField, type EditorState } from '@codemirror/state';
import { Decoration, EditorView, WidgetType, type DecorationSet } from '@codemirror/view';
import katex from 'katex';
import mermaid from 'mermaid';
import { coreClient } from '../../lib/coreClient';
import { activeSelectionTouches, focusChangedInTr } from './focus';

export interface RichWidgetOptions {
  getActivePath: () => string | null;
  getTheme: () => 'light' | 'dark';
  readOnly?: boolean;
  onAttachmentError?: (msg: string) => void;
  onOpenAsset?: (rawTarget: string) => void;
}

const IMAGE_EXT_RE = /\.(png|jpe?g|gif|webp|svg|bmp|ico)$/i;
const PDF_EXT_RE = /\.pdf$/i;

let mermaidInitializedTheme: 'light' | 'dark' | null = null;
let mermaidSeq = 0;
const mermaidSvgCache = new Map<string, string>();

function ensureMermaid(theme: 'light' | 'dark') {
  if (mermaidInitializedTheme === theme) return;
  mermaid.initialize({
    startOnLoad: false,
    securityLevel: 'strict',
    theme: theme === 'dark' ? 'dark' : 'default',
    fontFamily: '-apple-system, BlinkMacSystemFont, "SF Pro Text", "PingFang SC", sans-serif',
  });
  mermaidInitializedTheme = theme;
}

const selectionTouches = activeSelectionTouches;

function isRemoteUrl(src: string): boolean {
  return /^(https?:|data:|blob:)/i.test(src.trim());
}

class KatexWidget extends WidgetType {
  constructor(
    readonly expr: string,
    readonly displayMode: boolean,
    readonly from: number,
  ) {
    super();
  }

  eq(other: KatexWidget): boolean {
    return (
      other.expr === this.expr &&
      other.displayMode === this.displayMode &&
      other.from === this.from
    );
  }

  toDOM(view: EditorView): HTMLElement {
    const el = document.createElement(this.displayMode ? 'div' : 'span');
    el.className = this.displayMode ? 'knote-math-block' : 'knote-math-inline';
    el.dataset.katex = 'true';
    try {
      el.innerHTML = katex.renderToString(this.expr, {
        displayMode: this.displayMode,
        throwOnError: false,
        strict: false,
      });
    } catch {
      el.textContent = this.expr;
    }
    el.addEventListener('mousedown', (e) => {
      e.preventDefault();
      view.dispatch({ selection: { anchor: this.from + (this.displayMode ? 2 : 1) } });
      view.focus();
    });
    return el;
  }

  ignoreEvent(): boolean {
    return false;
  }
}

class MermaidWidget extends WidgetType {
  constructor(
    readonly code: string,
    readonly theme: 'light' | 'dark',
    readonly from: number,
  ) {
    super();
  }

  eq(other: MermaidWidget): boolean {
    return (
      other.code === this.code &&
      other.theme === this.theme &&
      other.from === this.from
    );
  }

  toDOM(view: EditorView): HTMLElement {
    const card = document.createElement('div');
    card.className = 'knote-mermaid-card';
    card.dataset.mermaid = 'true';
    card.addEventListener('mousedown', (e) => {
      e.preventDefault();
      view.dispatch({ selection: { anchor: this.from } });
      view.focus();
    });

    const cacheKey = `${this.theme}::${this.code}`;
    const cached = mermaidSvgCache.get(cacheKey);
    if (cached) {
      card.innerHTML = cached;
      return card;
    }

    const placeholder = document.createElement('div');
    placeholder.className = 'knote-mermaid-loading';
    placeholder.textContent = '正在渲染 Mermaid 图表…';
    card.appendChild(placeholder);

    ensureMermaid(this.theme);
    const id = `knote-mermaid-${++mermaidSeq}`;
    void mermaid
      .render(id, this.code)
      .then(({ svg }) => {
        mermaidSvgCache.set(cacheKey, svg);
        if (card.isConnected) {
          card.innerHTML = svg;
        }
      })
      .catch((err) => {
        if (!card.isConnected) return;
        card.innerHTML = '';
        const errBox = document.createElement('div');
        errBox.className = 'knote-mermaid-error';
        errBox.textContent = `Mermaid 语法错误：${err instanceof Error ? err.message : String(err)}`;
        card.appendChild(errBox);
        const pre = document.createElement('pre');
        pre.textContent = this.code;
        card.appendChild(pre);
      });

    return card;
  }

  ignoreEvent(): boolean {
    return false;
  }
}

class ImageEmbedWidget extends WidgetType {
  constructor(
    readonly rawTarget: string,
    readonly alt: string,
    readonly width: number | null,
    readonly activePath: string | null,
    readonly from: number,
  ) {
    super();
  }

  eq(other: ImageEmbedWidget): boolean {
    return (
      other.rawTarget === this.rawTarget &&
      other.alt === this.alt &&
      other.width === this.width &&
      other.activePath === this.activePath &&
      other.from === this.from
    );
  }

  toDOM(view: EditorView): HTMLElement {
    const figure = document.createElement('div');
    figure.className = 'knote-embed-image-wrap';
    figure.dataset.embedTarget = this.rawTarget;

    const status = document.createElement('div');
    status.className = 'knote-embed-placeholder';
    status.textContent = `正在加载图片：${this.rawTarget}`;
    figure.appendChild(status);

    figure.addEventListener('mousedown', (e) => {
      if (e.metaKey || e.ctrlKey) {
        return;
      }
      e.preventDefault();
      view.dispatch({ selection: { anchor: this.from } });
      view.focus();
    });

    const load = async () => {
      try {
        const resolved = await coreClient.resolveLink(this.rawTarget, this.activePath);
        if (!resolved) {
          throw new Error('asset not found');
        }
        const blobInfo = await coreClient.getAssetBlobUrl(resolved);
        if (!figure.isConnected) return;

        const img = document.createElement('img');
        img.className = 'knote-embed-image';
        img.src = blobInfo.url;
        img.alt = this.alt || this.rawTarget;
        if (this.width && this.width > 0) {
          img.style.width = `${this.width}px`;
        }
        figure.innerHTML = '';
        figure.appendChild(img);
      } catch {
        if (!figure.isConnected) return;
        status.className = 'knote-embed-missing';
        status.textContent = `找不到本地图片：${this.rawTarget}`;
      }
    };

    void load();
    return figure;
  }

  ignoreEvent(): boolean {
    return false;
  }
}

class PdfChipWidget extends WidgetType {
  constructor(
    readonly rawTarget: string,
    readonly label: string,
    readonly onOpen?: (rawTarget: string) => void,
  ) {
    super();
  }

  eq(other: PdfChipWidget): boolean {
    return other.rawTarget === this.rawTarget && other.label === this.label;
  }

  toDOM(): HTMLElement {
    const btn = document.createElement('button');
    btn.type = 'button';
    btn.className = 'knote-embed-pdf-chip';
    btn.textContent = `PDF · ${this.label}`;
    btn.title = `点击预览 ${this.rawTarget}`;
    btn.addEventListener('mousedown', (e) => {
      e.preventDefault();
      e.stopPropagation();
      this.onOpen?.(this.rawTarget);
    });
    return btn;
  }

  ignoreEvent(): boolean {
    return true;
  }
}

interface RichRange {
  from: number;
  to: number;
  deco: Decoration;
  block: boolean;
}

function buildRichDecorations(state: EditorState, options: RichWidgetOptions): DecorationSet {
  const ranges: RichRange[] = [];
  const doc = state.doc;
  const activePath = options.getActivePath();
  const theme = options.getTheme();

  let ln = 1;
  while (ln <= doc.lines) {
    const line = doc.line(ln);
    const trimmed = line.text.trimStart();

    // 1. Fenced code blocks: render Mermaid, skip all other fenced blocks.
    const leadSpaces = line.text.length - trimmed.length;
    if (leadSpaces <= 3 && (trimmed.startsWith('```') || trimmed.startsWith('~~~'))) {
      const ch = trimmed[0];
      let run = 0;
      while (run < trimmed.length && trimmed[run] === ch) run += 1;
      if (run >= 3) {
        const info = trimmed.slice(run).trim().toLowerCase();
        const blockStart = line.from;
        let endLn = ln + 1;
        while (endLn <= doc.lines) {
          const cur = doc.line(endLn).text.trimStart();
          let cRun = 0;
          while (cRun < cur.length && cur[cRun] === ch) cRun += 1;
          if (cRun >= run && cur.slice(cRun).trim().length === 0) {
            break;
          }
          endLn += 1;
        }
        const blockEnd = endLn <= doc.lines ? doc.line(endLn).to : doc.length;
        if (info.startsWith('mermaid') && endLn <= doc.lines && !selectionTouches(state, blockStart, blockEnd)) {
          const code = doc.sliceString(
            line.to + (line.to < doc.length ? 1 : 0),
            doc.line(endLn).from,
          );
          if (code.trim().length > 0) {
            ranges.push({
              from: blockStart,
              to: blockEnd,
              block: true,
              deco: Decoration.replace({
                widget: new MermaidWidget(code.trimEnd(), theme, blockStart),
                block: true,
              }),
            });
          }
        }
        ln = endLn + 1;
        continue;
      }
    }

    // 2. Multi-line display math $$ ... $$
    if (trimmed === '$$' || (trimmed.startsWith('$$') && !trimmed.slice(2).includes('$$'))) {
      const blockStart = line.from;
      let endLn = ln + 1;
      while (endLn <= doc.lines) {
        if (doc.line(endLn).text.trim() === '$$') break;
        endLn += 1;
      }
      if (endLn <= doc.lines) {
        const blockEnd = doc.line(endLn).to;
        if (!selectionTouches(state, blockStart, blockEnd)) {
          const expr = doc
            .sliceString(line.to + (line.to < doc.length ? 1 : 0), doc.line(endLn).from)
            .trim();
          if (expr.length > 0) {
            ranges.push({
              from: blockStart,
              to: blockEnd,
              block: true,
              deco: Decoration.replace({
                widget: new KatexWidget(expr, true, blockStart),
                block: true,
              }),
            });
          }
        }
        ln = endLn + 1;
        continue;
      }
    }

    // 3. Single-line tokens: inline code skip, single-line $$...$$, $...$, ![[...]], ![alt](src).
    const text = line.text;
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

      // Single-line display math $$expr$$
      if (text[i] === '$' && text[i + 1] === '$') {
        const close = text.indexOf('$$', i + 2);
        if (close !== -1) {
          const expr = text.slice(i + 2, close).trim();
          const from = line.from + i;
          const to = line.from + close + 2;
          if (expr.length > 0 && !selectionTouches(state, from, to)) {
            ranges.push({
              from,
              to,
              block: false,
              deco: Decoration.replace({ widget: new KatexWidget(expr, true, from) }),
            });
          }
          i = close + 2;
          continue;
        }
      }

      // Inline math $expr$ (skip currency like "$100" when followed by space/punctuation without closing $)
      if (text[i] === '$' && text[i + 1] !== undefined && text[i + 1] !== ' ' && text[i + 1] !== '$') {
        let close = -1;
        for (let j = i + 1; j < text.length; j += 1) {
          if (text[j] === '\\') {
            j += 1;
            continue;
          }
          if (text[j] === '$') {
            if (text[j - 1] !== ' ') close = j;
            break;
          }
        }
        if (close > i + 1) {
          const expr = text.slice(i + 1, close);
          const from = line.from + i;
          const to = line.from + close + 1;
          if (!selectionTouches(state, from, to)) {
            ranges.push({
              from,
              to,
              block: false,
              deco: Decoration.replace({ widget: new KatexWidget(expr, false, from) }),
            });
          }
          i = close + 1;
          continue;
        }
      }

      // Obsidian embed ![[target|aliasOrWidth]]
      if (text[i] === '!' && text[i + 1] === '[' && text[i + 2] === '[') {
        const close = text.indexOf(']]', i + 3);
        if (close !== -1) {
          const inner = text.slice(i + 3, close).trim();
          const pipeIdx = inner.indexOf('|');
          const rawTarget = (pipeIdx === -1 ? inner : inner.slice(0, pipeIdx)).trim();
          const modifier = pipeIdx === -1 ? '' : inner.slice(pipeIdx + 1).trim();
          const from = line.from + i;
          const to = line.from + close + 2;
          if (rawTarget && !selectionTouches(state, from, to)) {
            if (IMAGE_EXT_RE.test(rawTarget)) {
              const width = /^\d+$/.test(modifier) ? Number(modifier) : null;
              ranges.push({
                from,
                to,
                block: false,
                deco: Decoration.replace({
                  widget: new ImageEmbedWidget(rawTarget, modifier || rawTarget, width, activePath, from),
                }),
              });
            } else if (PDF_EXT_RE.test(rawTarget)) {
              ranges.push({
                from,
                to,
                block: false,
                deco: Decoration.replace({
                  widget: new PdfChipWidget(rawTarget, modifier || rawTarget.split('/').pop() || rawTarget, options.onOpenAsset),
                }),
              });
            }
          }
          i = close + 2;
          continue;
        }
      }

      // Standard Markdown image ![alt](src)
      if (text[i] === '!' && text[i + 1] === '[') {
        const altEnd = text.indexOf('](', i + 2);
        if (altEnd !== -1) {
          const urlEnd = text.indexOf(')', altEnd + 2);
          if (urlEnd !== -1) {
            const alt = text.slice(i + 2, altEnd);
            const rawSrc = text.slice(altEnd + 2, urlEnd).trim().replace(/^<|>$/g, '');
            const from = line.from + i;
            const to = line.from + urlEnd + 1;
            if (rawSrc && !isRemoteUrl(rawSrc) && !selectionTouches(state, from, to)) {
              const decoded = (() => {
                try {
                  return decodeURIComponent(rawSrc);
                } catch {
                  return rawSrc;
                }
              })();
              ranges.push({
                from,
                to,
                block: false,
                deco: Decoration.replace({
                  widget: new ImageEmbedWidget(decoded, alt, null, activePath, from),
                }),
              });
            }
            i = urlEnd + 1;
            continue;
          }
        }
      }

      i += 1;
    }

    ln += 1;
  }

  ranges.sort((a, b) => a.from - b.from || a.to - b.to);
  const builder = new RangeSetBuilder<Decoration>();
  let cursor = -1;
  for (const r of ranges) {
    if (r.from < cursor) continue;
    builder.add(r.from, r.to, r.deco);
    if (r.to > cursor) cursor = r.to;
  }
  return builder.finish();
}

function defaultFilenameForFile(file: File): string {
  const name = file.name?.trim();
  if (name && name !== 'image.png') return name;
  const ext = file.type === 'image/jpeg'
    ? 'jpg'
    : file.type === 'image/webp'
      ? 'webp'
      : file.type === 'image/gif'
        ? 'gif'
        : file.type === 'application/pdf'
          ? 'pdf'
          : 'png';
  const stamp = new Date().toISOString().replace(/[:.]/g, '-');
  return `pasted-${stamp}.${ext}`;
}

async function uploadAndInsertFiles(
  view: EditorView,
  files: File[],
  pos: number,
  options: RichWidgetOptions,
): Promise<void> {
  if (options.readOnly || view.state.readOnly) return;
  const activePath = options.getActivePath() ?? '';
  const embeds: string[] = [];
  for (const file of files) {
    try {
      const buffer = await file.arrayBuffer();
      const res = await coreClient.saveAttachment(
        activePath,
        defaultFilenameForFile(file),
        new Uint8Array(buffer),
      );
      embeds.push(res.embed);
    } catch (err) {
      const message = err instanceof Error ? err.message : '附件保存失败';
      options.onAttachmentError?.(message);
    }
  }
  if (embeds.length === 0) return;
  // Bail out if the editor was destroyed or switched to another note while uploading.
  if (!view.dom.isConnected || (options.getActivePath() ?? '') !== activePath) return;
  const safePos = Math.max(0, Math.min(pos, view.state.doc.length));
  const insertText = `${embeds.join('\n')}\n`;
  view.dispatch({
    changes: { from: safePos, to: safePos, insert: insertText },
    selection: { anchor: safePos + insertText.length },
  });
}

export function createRichWidgetExtensions(options: RichWidgetOptions) {
  const field = StateField.define<DecorationSet>({
    create(state) {
      return buildRichDecorations(state, options);
    },
    update(decorations, tr) {
      if (
        tr.docChanged ||
        tr.selection ||
        focusChangedInTr(tr.startState, tr.state)
      ) {
        return buildRichDecorations(tr.state, options);
      }
      return decorations;
    },
    provide: (f) => EditorView.decorations.from(f),
  });

  const mediaHandlers = EditorView.domEventHandlers({
    paste(event, view) {
      if (options.readOnly || view.state.readOnly) return false;
      const items = event.clipboardData?.items;
      if (!items) return false;
      const files: File[] = [];
      for (const item of Array.from(items)) {
        if (item.kind === 'file' && (item.type.startsWith('image/') || item.type === 'application/pdf')) {
          const f = item.getAsFile();
          if (f) files.push(f);
        }
      }
      if (files.length === 0) return false;
      event.preventDefault();
      const pos = view.state.selection.main.head;
      void uploadAndInsertFiles(view, files, pos, options);
      return true;
    },
    drop(event, view) {
      if (options.readOnly || view.state.readOnly) return false;
      const rawFiles = event.dataTransfer?.files;
      if (!rawFiles || rawFiles.length === 0) return false;
      const files = Array.from(rawFiles).filter(
        (f) => f.type.startsWith('image/') || f.type === 'application/pdf' || IMAGE_EXT_RE.test(f.name) || PDF_EXT_RE.test(f.name),
      );
      if (files.length === 0) return false;
      event.preventDefault();
      const dropPos = view.posAtCoords({ x: event.clientX, y: event.clientY }) ?? view.state.selection.main.head;
      void uploadAndInsertFiles(view, files, dropPos, options);
      return true;
    },
  });

  return [field, mediaHandlers];
}

export async function insertAttachmentFromInput(
  view: EditorView,
  file: File,
  options: RichWidgetOptions,
): Promise<void> {
  if (options.readOnly || view.state.readOnly) return;
  const pos = view.state.selection.main.head;
  await uploadAndInsertFiles(view, [file], pos, options);
}
