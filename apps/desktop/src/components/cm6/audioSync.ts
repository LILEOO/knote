import {
  RangeSetBuilder,
  StateEffect,
  StateField,
  type EditorState,
  type Extension,
} from '@codemirror/state';
import { Decoration, EditorView, type DecorationSet } from '@codemirror/view';

export const setAudioTimeEffect = StateEffect.define<number | null>();

// Module-scoped StateField so reconfiguring audioSync decorations never swaps field identity.
export const audioTimeField = StateField.define<number | null>({
  create() {
    return null;
  },
  update(value, tr) {
    for (const eff of tr.effects) {
      if (eff.is(setAudioTimeEffect)) {
        return eff.value;
      }
    }
    return value;
  },
});

const TIMESTAMP_RE = /\[(\d{1,3}):(\d{2})(?::(\d{2}))?\]/g;

export function parseTimestampMatchToSec(
  part1: string,
  part2: string,
  part3?: string,
): number | null {
  if (part3 !== undefined) {
    const h = Number(part1);
    const m = Number(part2);
    const s = Number(part3);
    if (!Number.isFinite(h) || !Number.isFinite(m) || !Number.isFinite(s)) return null;
    if (m >= 60 || s >= 60) return null;
    return h * 3600 + m * 60 + s;
  }
  const m = Number(part1);
  const s = Number(part2);
  if (!Number.isFinite(m) || !Number.isFinite(s)) return null;
  if (s >= 60) return null;
  return m * 60 + s;
}

interface LineTimestampEntry {
  lineNumber: number;
  sec: number;
}

function buildAudioSyncDecorations(
  state: EditorState,
  activeTimeSec: number | null,
  hasAudio: boolean,
): DecorationSet {
  const items: Array<{ from: number; to: number; deco: Decoration }> = [];
  const doc = state.doc;

  const lineTimestamps: LineTimestampEntry[] = [];

  for (let ln = 1; ln <= doc.lines; ln += 1) {
    const line = doc.line(ln);
    TIMESTAMP_RE.lastIndex = 0;
    let match: RegExpExecArray | null;
    let firstLineTs: number | null = null;

    while ((match = TIMESTAMP_RE.exec(line.text)) !== null) {
      const sec = parseTimestampMatchToSec(match[1], match[2], match[3]);
      if (sec === null) continue;
      if (firstLineTs === null) firstLineTs = sec;
      if (hasAudio) {
        const from = line.from + match.index;
        const to = from + match[0].length;
        items.push({
          from,
          to,
          deco: Decoration.mark({
            class: 'knote-ts-badge',
            attributes: {
              'data-ts-sec': String(sec),
              title: '点击跳转至此时间点播放音频',
            },
          }),
        });
      }
    }

    if (firstLineTs !== null) {
      lineTimestamps.push({ lineNumber: ln, sec: firstLineTs });
    }
  }

  // Highlight the active spoken paragraph when playback time is set.
  if (hasAudio && activeTimeSec !== null && activeTimeSec >= 0 && lineTimestamps.length > 0) {
    let activeEntry: LineTimestampEntry | null = null;
    for (const entry of lineTimestamps) {
      if (entry.sec <= activeTimeSec + 0.08) {
        activeEntry = entry;
      } else {
        break;
      }
    }

    if (activeEntry) {
      const startLn = activeEntry.lineNumber;
      let endLn = startLn;
      while (endLn + 1 <= doc.lines) {
        const nextLine = doc.line(endLn + 1);
        if (nextLine.text.trim() === '') break;
        TIMESTAMP_RE.lastIndex = 0;
        if (TIMESTAMP_RE.test(nextLine.text)) break;
        endLn += 1;
      }
      for (let ln = startLn; ln <= endLn; ln += 1) {
        const line = doc.line(ln);
        items.push({
          from: line.from,
          to: line.from,
          deco: Decoration.line({
            class:
              ln === startLn && ln === endLn
                ? 'knote-ts-active-line is-single'
                : ln === startLn
                  ? 'knote-ts-active-line is-start'
                  : ln === endLn
                    ? 'knote-ts-active-line is-end'
                    : 'knote-ts-active-line',
            attributes: { 'data-ts-active': 'true' },
          }),
        });
      }
    }
  }

  // Sort by start position, putting line decorations (empty range at line.from) before marks at same position.
  items.sort((a, b) => a.from - b.from || (a.to - a.from) - (b.to - b.from));
  const builder = new RangeSetBuilder<Decoration>();
  for (const item of items) {
    builder.add(item.from, item.to, item.deco);
  }
  return builder.finish();
}

export interface AudioSyncOptions {
  hasAudio: boolean;
  onSeek: (sec: number) => void;
}

export function createAudioSyncExtensions(options: AudioSyncOptions): Extension[] {
  const decoField = StateField.define<DecorationSet>({
    create(state) {
      return buildAudioSyncDecorations(
        state,
        state.field(audioTimeField, false) ?? null,
        options.hasAudio,
      );
    },
    update(decos, tr) {
      const prevTime = tr.startState.field(audioTimeField, false) ?? null;
      const nextTime = tr.state.field(audioTimeField, false) ?? null;
      if (tr.docChanged || prevTime !== nextTime) {
        return buildAudioSyncDecorations(tr.state, nextTime, options.hasAudio);
      }
      return decos;
    },
    provide: (f) => EditorView.decorations.from(f),
  });

  const clickHandler = EditorView.domEventHandlers({
    mousedown(event) {
      if (!options.hasAudio) return false;
      const target = event.target as HTMLElement | null;
      const badge = target?.closest('[data-ts-sec]') as HTMLElement | null;
      if (!badge) return false;
      const raw = badge.getAttribute('data-ts-sec');
      const sec = raw !== null ? Number(raw) : Number.NaN;
      if (!Number.isFinite(sec)) return false;
      event.preventDefault();
      event.stopPropagation();
      options.onSeek(sec);
      return true;
    },
  });

  return [decoField, clickHandler];
}
