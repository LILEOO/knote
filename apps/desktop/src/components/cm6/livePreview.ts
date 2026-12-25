import { RangeSetBuilder, StateField, type EditorState } from '@codemirror/state';
import { ensureSyntaxTree, syntaxTree } from '@codemirror/language';
import { Decoration, EditorView, WidgetType, type DecorationSet } from '@codemirror/view';
import {
  activeLineSelectionTouches,
  activeSelectionTouches,
  focusChangedInTr,
} from './focus';
import { parseFrontmatterDraft } from '../../lib/frontmatter';

class BulletWidget extends WidgetType {
  toDOM(): HTMLElement {
    const span = document.createElement('span');
    span.className = 'knote-lp-bullet';
    span.textContent = '•';
    span.setAttribute('aria-hidden', 'true');
    return span;
  }

  eq(): boolean {
    return true;
  }

  ignoreEvent(): boolean {
    return false;
  }
}

class HorizontalRuleWidget extends WidgetType {
  toDOM(): HTMLElement {
    const div = document.createElement('div');
    div.className = 'knote-lp-hr';
    div.setAttribute('aria-hidden', 'true');
    return div;
  }

  eq(): boolean {
    return true;
  }

  ignoreEvent(): boolean {
    return false;
  }
}

class CheckboxWidget extends WidgetType {
  constructor(
    readonly checked: boolean,
    readonly from: number,
    readonly to: number,
  ) {
    super();
  }

  eq(other: CheckboxWidget): boolean {
    return other.checked === this.checked && other.from === this.from && other.to === this.to;
  }

  toDOM(view: EditorView): HTMLElement {
    const wrap = document.createElement('span');
    wrap.className = 'knote-lp-checkbox-wrap';
    const input = document.createElement('input');
    input.type = 'checkbox';
    input.className = 'knote-lp-checkbox';
    input.checked = this.checked;
    input.setAttribute('aria-label', this.checked ? '已完成待办' : '未完成待办');
    input.addEventListener('mousedown', (e) => {
      e.preventDefault();
      e.stopPropagation();
      const next = this.checked ? '[ ]' : '[x]';
      view.dispatch({
        changes: { from: this.from, to: this.to, insert: next },
      });
    });
    wrap.appendChild(input);
    return wrap;
  }

  ignoreEvent(): boolean {
    return true;
  }
}

function appendInlineMarkdown(parent: HTMLElement, text: string): void {
  const tokenRe = /(\*\*[^*]+\*\*|`[^`]+`|\*[^*]+\*)/g;
  let lastIdx = 0;
  let match: RegExpExecArray | null;
  while ((match = tokenRe.exec(text)) !== null) {
    if (match.index > lastIdx) {
      parent.appendChild(document.createTextNode(text.slice(lastIdx, match.index)));
    }
    const token = match[0];
    if (token.startsWith('**') && token.endsWith('**')) {
      const strong = document.createElement('strong');
      strong.textContent = token.slice(2, -2);
      parent.appendChild(strong);
    } else if (token.startsWith('`') && token.endsWith('`')) {
      const code = document.createElement('code');
      code.className = 'knote-lp-inline-code';
      code.textContent = token.slice(1, -1);
      parent.appendChild(code);
    } else if (token.startsWith('*') && token.endsWith('*')) {
      const em = document.createElement('em');
      em.textContent = token.slice(1, -1);
      parent.appendChild(em);
    } else {
      parent.appendChild(document.createTextNode(token));
    }
    lastIdx = match.index + token.length;
  }
  if (lastIdx < text.length) {
    parent.appendChild(document.createTextNode(text.slice(lastIdx)));
  }
}

function splitTableRow(line: string): string[] {
  let trimmed = line.trim();
  if (trimmed.startsWith('|')) trimmed = trimmed.slice(1);
  if (trimmed.endsWith('|')) trimmed = trimmed.slice(0, -1);
  return trimmed.split(/(?<!\\)\|/).map((c) => c.trim().replace(/\\\|/g, '|'));
}

function parseAlignments(sepLine: string): Array<'left' | 'center' | 'right'> {
  return splitTableRow(sepLine).map((cell) => {
    const left = cell.startsWith(':');
    const right = cell.endsWith(':');
    if (left && right) return 'center';
    if (right) return 'right';
    return 'left';
  });
}

class TableWidget extends WidgetType {
  constructor(
    readonly source: string,
    readonly from: number,
  ) {
    super();
  }

  eq(other: TableWidget): boolean {
    return other.source === this.source && other.from === this.from;
  }

  toDOM(view: EditorView): HTMLElement {
    const wrapper = document.createElement('div');
    wrapper.className = 'knote-lp-table-wrap';
    wrapper.addEventListener('mousedown', (e) => {
      e.preventDefault();
      view.dispatch({ selection: { anchor: this.from } });
      view.focus();
    });

    const lines = this.source
      .split('\n')
      .map((l) => l.trimEnd())
      .filter((l) => l.trim().length > 0);
    if (lines.length < 2) {
      wrapper.textContent = this.source;
      return wrapper;
    }

    const headers = splitTableRow(lines[0]);
    const aligns = parseAlignments(lines[1]);
    const bodyRows = lines.slice(2).map(splitTableRow);

    const table = document.createElement('table');
    table.className = 'knote-lp-table';

    const thead = document.createElement('thead');
    const headTr = document.createElement('tr');
    headers.forEach((cell, idx) => {
      const th = document.createElement('th');
      th.style.textAlign = aligns[idx] ?? 'left';
      appendInlineMarkdown(th, cell);
      headTr.appendChild(th);
    });
    thead.appendChild(headTr);
    table.appendChild(thead);

    if (bodyRows.length > 0) {
      const tbody = document.createElement('tbody');
      for (const row of bodyRows) {
        const tr = document.createElement('tr');
        headers.forEach((_, idx) => {
          const td = document.createElement('td');
          td.style.textAlign = aligns[idx] ?? 'left';
          appendInlineMarkdown(td, row[idx] ?? '');
          tr.appendChild(td);
        });
        tbody.appendChild(tr);
      }
      table.appendChild(tbody);
    }

    wrapper.appendChild(table);
    return wrapper;
  }

  ignoreEvent(): boolean {
    return false;
  }
}

interface DecoItem {
  from: number;
  to: number;
  deco: Decoration;
}

const selectionTouches = activeSelectionTouches;
const lineSelectionTouches = activeLineSelectionTouches;

function isMermaidFence(state: EditorState, from: number): boolean {
  const firstLine = state.doc.lineAt(from).text.trimStart();
  return /^(`{3,}|~{3,})\s*mermaid(\s|$)/i.test(firstLine);
}

function buildLivePreviewDecorations(state: EditorState): DecorationSet {
  const items: DecoItem[] = [];
  const doc = state.doc;
  const tree = ensureSyntaxTree(state, doc.length, 50) ?? syntaxTree(state);

  // Hide leading YAML frontmatter only when it parses as valid YAML and caret is outside it.
  // Malformed YAML stays visible and editable in plain text alongside FrontmatterCard's warning.
  let hiddenFrontmatterEnd = 0;
  const headSample = doc.sliceString(0, Math.min(doc.length, 4096));
  const fmParsed = parseFrontmatterDraft(headSample);
  if (fmParsed.hasFrontmatter && fmParsed.valid) {
    const fmEnd = fmParsed.endOffset;
    if (!selectionTouches(state, 0, Math.max(0, fmEnd - 1))) {
      hiddenFrontmatterEnd = fmEnd;
      items.push({
        from: 0,
        to: fmEnd,
        deco: Decoration.replace({ block: true }),
      });
    }
  }

  tree.iterate({
    enter: (node) => {
      const name = node.name;
      const from = node.from;
      const to = node.to;

      if (hiddenFrontmatterEnd > 0 && name !== 'Document' && from < hiddenFrontmatterEnd) {
        return false;
      }

      // Skip fenced Mermaid blocks: richWidgets.ts renders them as diagrams.
      if (name === 'FencedCode') {
        if (isMermaidFence(state, from)) {
          return false;
        }
        const touchesBlock = selectionTouches(state, from, to);
        const startLine = doc.lineAt(from);
        const endLine = doc.lineAt(to);
        for (let ln = startLine.number; ln <= endLine.number; ln += 1) {
          const line = doc.line(ln);
          const classes = ['knote-lp-codeblock'];
          if (ln === startLine.number) classes.push('knote-lp-codeblock-start');
          if (ln === endLine.number) classes.push('knote-lp-codeblock-end');
          items.push({
            from: line.from,
            to: line.from,
            deco: Decoration.line({ class: classes.join(' ') }),
          });
          if (!touchesBlock && (ln === startLine.number || ln === endLine.number)) {
            items.push({
              from: line.from,
              to: line.from,
              deco: Decoration.line({ class: 'knote-lp-fence-hidden' }),
            });
          }
        }
        return false;
      }

      if (name === 'Table') {
        if (!selectionTouches(state, from, to)) {
          const source = doc.sliceString(from, to);
          items.push({
            from,
            to,
            deco: Decoration.replace({
              widget: new TableWidget(source, from),
              block: true,
            }),
          });
          return false;
        }
        return true;
      }

      if (name.startsWith('ATXHeading')) {
        const level = Number(name.slice('ATXHeading'.length));
        const line = doc.lineAt(from);
        items.push({
          from: line.from,
          to: line.from,
          deco: Decoration.line({ class: `knote-lp-heading knote-lp-h${level}` }),
        });
        if (!lineSelectionTouches(state, from, to)) {
          const markMatch = line.text.match(/^(#{1,6}[ \t]+)/);
          if (markMatch) {
            items.push({
              from: line.from,
              to: line.from + markMatch[1].length,
              deco: Decoration.replace({}),
            });
          }
        }
        return true;
      }

      if (name === 'Blockquote') {
        const startLine = doc.lineAt(from);
        const endLine = doc.lineAt(to);
        for (let ln = startLine.number; ln <= endLine.number; ln += 1) {
          const line = doc.line(ln);
          items.push({
            from: line.from,
            to: line.from,
            deco: Decoration.line({ class: 'knote-lp-quote' }),
          });
          if (!lineSelectionTouches(state, line.from, line.to)) {
            const qMatch = line.text.match(/^([ \t]*>[ \t]?)/);
            if (qMatch) {
              items.push({
                from: line.from,
                to: line.from + qMatch[1].length,
                deco: Decoration.replace({}),
              });
            }
          }
        }
        return true;
      }

      if (name === 'HorizontalRule') {
        const line = doc.lineAt(from);
        if (!lineSelectionTouches(state, line.from, line.to)) {
          items.push({
            from: line.from,
            to: line.to,
            deco: Decoration.replace({ widget: new HorizontalRuleWidget() }),
          });
          return false;
        }
        return true;
      }

      if (name === 'TaskMarker') {
        const markerText = doc.sliceString(from, to);
        const checked = /\[[xX]\]/.test(markerText);
        items.push({
          from,
          to,
          deco: Decoration.replace({ widget: new CheckboxWidget(checked, from, to) }),
        });
        return false;
      }

      if (name === 'ListMark') {
        const line = doc.lineAt(from);
        const raw = doc.sliceString(from, to);
        if ((raw === '-' || raw === '*' || raw === '+') && !lineSelectionTouches(state, line.from, line.to)) {
          // Only replace plain bullets; task items render checkbox right next to the marker.
          if (/^[\-*+]\s+\[[ xX]\]/.test(line.text.slice(from - line.from))) {
            items.push({
              from,
              to: Math.min(line.to, to + 1),
              deco: Decoration.replace({}),
            });
          } else {
            items.push({
              from,
              to,
              deco: Decoration.replace({ widget: new BulletWidget() }),
            });
          }
        }
        return false;
      }

      if (name === 'StrongEmphasis' || name === 'Emphasis' || name === 'Strikethrough' || name === 'InlineCode') {
        if (selectionTouches(state, from, to)) {
          return true;
        }
        const className =
          name === 'StrongEmphasis'
            ? 'knote-lp-strong'
            : name === 'Emphasis'
              ? 'knote-lp-em'
              : name === 'Strikethrough'
                ? 'knote-lp-strike'
                : 'knote-lp-inline-code';
        const delimLen = name === 'StrongEmphasis' || name === 'Strikethrough' ? 2 : 1;
        if (to - from > delimLen * 2) {
          items.push({ from, to: from + delimLen, deco: Decoration.replace({}) });
          items.push({
            from: from + delimLen,
            to: to - delimLen,
            deco: Decoration.mark({ class: className }),
          });
          items.push({ from: to - delimLen, to, deco: Decoration.replace({}) });
        } else {
          items.push({
            from,
            to,
            deco: Decoration.mark({ class: className }),
          });
        }
        return true;
      }

      return true;
    },
  });

  // Sort decorations by position; replace ranges must precede point/mark collisions safely.
  items.sort((a, b) => {
    if (a.from !== b.from) return a.from - b.from;
    if (a.deco.startSide !== b.deco.startSide) return a.deco.startSide - b.deco.startSide;
    return a.to - b.to;
  });

  const builder = new RangeSetBuilder<Decoration>();
  let lastBlockReplaceEnd = -1;
  for (const item of items) {
    const isLine = item.from === item.to && Boolean(item.deco.spec.attributes || item.deco.spec.class);
    const isBlockReplace = Boolean(item.deco.spec.block);
    if (item.from < lastBlockReplaceEnd) {
      continue;
    }
    builder.add(item.from, item.to, item.deco);
    if (isBlockReplace && !isLine && item.to > lastBlockReplaceEnd) {
      lastBlockReplaceEnd = item.to;
    }
  }
  return builder.finish();
}

export const livePreviewField = StateField.define<DecorationSet>({
  create(state) {
    return buildLivePreviewDecorations(state);
  },
  update(decorations, tr) {
    if (
      tr.docChanged ||
      tr.selection ||
      syntaxTree(tr.state) !== syntaxTree(tr.startState) ||
      focusChangedInTr(tr.startState, tr.state)
    ) {
      return buildLivePreviewDecorations(tr.state);
    }
    return decorations;
  },
  provide: (field) => EditorView.decorations.from(field),
});
