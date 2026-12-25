import { StateEffect, StateField, type EditorState } from '@codemirror/state';
import { EditorView, ViewPlugin, type ViewUpdate } from '@codemirror/view';

const setEditorFocus = StateEffect.define<boolean>();

export const editorFocusField = StateField.define<boolean>({
  create() {
    return false;
  },
  update(value, tr) {
    for (const effect of tr.effects) {
      if (effect.is(setEditorFocus)) {
        return effect.value;
      }
    }
    return value;
  },
});

export const editorFocusTracker = ViewPlugin.fromClass(
  class {
    constructor(view: EditorView) {
      const initial = view.hasFocus;
      if (initial !== view.state.field(editorFocusField, false)) {
        queueMicrotask(() => {
          if (view.dom.isConnected) {
            view.dispatch({ effects: setEditorFocus.of(view.hasFocus) });
          }
        });
      }
    }

    update(update: ViewUpdate) {
      if (update.focusChanged) {
        const focused = update.view.hasFocus;
        queueMicrotask(() => {
          if (update.view.dom.isConnected) {
            update.view.dispatch({ effects: setEditorFocus.of(focused) });
          }
        });
      }
    }
  },
);

export function focusChangedInTr(
  startState: EditorState,
  nextState: EditorState,
): boolean {
  return (
    startState.field(editorFocusField, false) !==
    nextState.field(editorFocusField, false)
  );
}

/**
 * Only reveals raw Markdown syntax while the editor has focus AND a selection
 * range overlaps `[from, to]`. Unfocused notes render cleanly as pure Live Preview.
 */
export function activeSelectionTouches(
  state: EditorState,
  from: number,
  to: number,
): boolean {
  if (!state.field(editorFocusField, false)) {
    return false;
  }
  for (const range of state.selection.ranges) {
    if (range.from <= to && range.to >= from) {
      return true;
    }
  }
  return false;
}

export function activeLineSelectionTouches(
  state: EditorState,
  from: number,
  to: number,
): boolean {
  if (!state.field(editorFocusField, false)) {
    return false;
  }
  const startLine = state.doc.lineAt(from).from;
  const endLine = state.doc.lineAt(to).to;
  return activeSelectionTouches(state, startLine, endLine);
}
