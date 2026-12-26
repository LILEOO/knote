# Knote 侧栏顶栏防重叠、新建目录归属与指针拖拽 Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** Eliminate macOS overlay titlebar overlap in the left sidebar, default top-bar/shortcut creation to Vault root with a switchable directory picker, and replace broken macOS WKWebView HTML5 tree drag-and-drop with Pointer-Event drag-and-drop (including an explicit `LEO_NOTE` root dropzone and a context-menu "移动到…" dialog).

**Architecture:** Extract pure directory-target and drop-validation rules into a unit-tested `apps/desktop/src/lib/treeTargets.ts` module shared by `FileActionDialog` and `Sidebar`. Rearrange `Sidebar` header rows so macOS traffic lights + `Knote` brand + collapse button sit cleanly on the 46px titlebar while file-tree actions live on the Vault row, and drive tree drag-and-drop with window-level Pointer Events + `document.elementFromPoint` `[data-drop-dir]` hit-testing so both macOS Tauri WKWebView and Playwright `dragTo` work identically without disabling Tauri's native `dragDropEnabled`.

**Tech Stack:** React 19, TypeScript 5.8, Lucide React, Radix Context Menu, Node built-in test runner (`node --test --experimental-strip-types`), Playwright E2E.

**Spec:** `docs/superpowers/specs/2026-12-26-sidebar-ux-and-pointer-dnd-design.md`

## Global Constraints

- Pure frontend fix: zero Rust/backend API or `.agent-kb` schema changes; reuse existing `coreClient.renameOrMove` / `handleMoveEntry(sourcePath, targetDir)`.
- Do NOT disable `dragDropEnabled` in `apps/desktop/src-tauri/tauri.conf.json`.
- Do NOT introduce third-party drag-and-drop libraries.
- Preserve existing `data-testid` contracts (`new-note-btn`, `new-folder-btn`, `tree-item-*`, `file-dialog-new_note`, `file-dialog-new_folder`, `file-dialog-new_file`, `file-dialog-input`, `file-dialog-submit`, `trash-confirm-dialog`).
- Follow `/apple-design` and `/emil-design-eng`: 0ms click switching on tree rows, `scale(0.97)` button press feedback, interruptible drag (`Esc` / `pointercancel`), zero layout shift.
- Playwright verification must enforce hard assertions: 0 unexpected 4xx/5xx responses, Console 0 errors, and visible `<img>` `complete && naturalWidth > 0`.

## Review Focus

1. **Click vs drag threshold & synthetic click suppression:** Small pointer jitter (`< 5px`) on a tree row must fire `onClick` with 0ms delay, while finishing a real drag (`>= 5px`) must NOT accidentally open or toggle the hovered item.
2. **Invalid drop targets & Unicode/case edge cases:** Dragging a top-level item must NOT activate the `LEO_NOTE` root dropzone; dragging a folder into itself, its descendant, or its current parent (including CJK NFC/NFD or case variants) must be rejected in both pointer drag and the "移动到…" dialog.
3. **Interference guards:** Pointer-down inside inline rename `<input>`, non-primary buttons (right-click `button !== 0`), or interactive buttons must never start a drag; pressing `Escape` or triggering `pointercancel` mid-drag must abort cleanly without moving anything.
4. **Both sidebar filter tabs (`全部文件` and `沉淀空间`):** Pointer drag and context-menu `移动到…` must work identically for `TreeNode` items rendered inside either filter tab.
5. **Narrow macOS `is-tauri` titlebar (`220px`–`260px`) + long Vault names:** With `html.is-tauri` adding `80px` left padding, `Knote` brand and `[收起侧栏]` must never overlap, and long Vault names must ellipsis cleanly without clipping `[+笔记]` `[+文件夹]` `[↻]`.

---

### Task 1: Pure Tree Target Helpers, Topbar/Vault Row Layout, and Create/Move Dialogs

**Files:**
- Create: `apps/desktop/src/lib/treeTargets.ts`
- Create: `apps/desktop/src/lib/treeTargets.test.ts`
- Modify: `apps/desktop/src/components/FileActionDialog.tsx`
- Modify: `apps/desktop/src/components/FileContextMenu.tsx`
- Modify: `apps/desktop/src/components/Sidebar.tsx`
- Modify: `apps/desktop/src/components/AppShell.tsx`
- Modify: `apps/desktop/src/styles/apple.css`

**Interfaces:**
- Produces in `apps/desktop/src/lib/treeTargets.ts`:
  - `normRelKey(s: string): string`
  - `parentDirOf(relPath: string): string`
  - `hasParentDir(relPath: string): boolean`
  - `canDropIntoDir(sourcePath: string | null, targetDir: string): boolean`
  - `collectVisibleDirs(entries: TreeEntry[]): string[]`
  - `collectCreateTargetDirs(entries: TreeEntry[]): string[]` (returns `['', ...visibleDirs]`)
  - `collectMoveTargetDirs(entries: TreeEntry[], sourcePath: string): string[]` (returns valid target dirs passing `canDropIntoDir(sourcePath, dir)`)
- Produces in `apps/desktop/src/components/FileActionDialog.tsx`:
  - `FileActionDialogState` union extended with `{ kind: 'move_entry'; entry: TreeEntry }`
  - `FileActionDialogProps` extended with `vaultName: string`, `entries: TreeEntry[]`, `onSubmitMove: (entry: TreeEntry, targetDir: string) => void`
- Produces in `apps/desktop/src/components/FileContextMenu.tsx`:
  - `FileContextMenuProps` extended with `onRequestMove?: (entry: TreeEntry) => void`
  - Menu item `data-testid="ctx-move-entry"` labeled `"移动到…"` on both directory and file menus
- Produces in `apps/desktop/src/components/Sidebar.tsx`:
  - `SidebarProps` extended with `onRequestMove: (entry: TreeEntry) => void`
  - Removes `onOpenProjectSettings` usage on `.knote-sidebar-vault-row` orphan `+` button (keep prop optional or unused only if still used in space header; verify callers in `Sidebar.tsx` before dropping)

- [ ] **Step 1: Write failing unit tests for `treeTargets.ts`**

Create `apps/desktop/src/lib/treeTargets.test.ts` testing:
```ts
import assert from 'node:assert/strict';
import { test } from 'node:test';
import {
  canDropIntoDir,
  collectCreateTargetDirs,
  collectMoveTargetDirs,
  hasParentDir,
  parentDirOf,
} from './treeTargets.ts';

test('parentDirOf and hasParentDir distinguish root vs nested paths', () => {
  assert.equal(parentDirOf('notes'), '');
  assert.equal(hasParentDir('notes'), false);
  assert.equal(parentDirOf('2026网站复刻交接/戴文相关研究'), '2026网站复刻交接');
  assert.equal(hasParentDir('2026网站复刻交接/戴文相关研究'), true);
});

test('canDropIntoDir allows moving nested entry to Vault root and other folders, rejects self/descendant/current parent and NFD/case duplicates', () => {
  assert.equal(canDropIntoDir('2026网站复刻交接/戴文相关研究', ''), true);
  assert.equal(canDropIntoDir('2026网站复刻交接/戴文相关研究', 'Cinetic'), true);
  assert.equal(canDropIntoDir('Cinetic', ''), false);
  assert.equal(canDropIntoDir('2026网站复刻交接/戴文相关研究', '2026网站复刻交接'), false);
  assert.equal(canDropIntoDir('2026网站复刻交接', '2026网站复刻交接'), false);
  assert.equal(canDropIntoDir('2026网站复刻交接', '2026网站复刻交接/戴文相关研究'), false);
  assert.equal(canDropIntoDir('Cafe\u0301/note.md', 'caf\u00e9'), false);
  assert.equal(canDropIntoDir(null, ''), false);
});

test('collectCreateTargetDirs excludes .agent-kb and includes root first', () => {
  const tree = [
    { path: '.agent-kb', name: '.agent-kb', kind: 'dir' as const, readonly_protected: false, children: [] },
    {
      path: '2026网站复刻交接',
      name: '2026网站复刻交接',
      kind: 'dir' as const,
      readonly_protected: false,
      children: [
        { path: '2026网站复刻交接/戴文相关研究', name: '戴文相关研究', kind: 'dir' as const, readonly_protected: false, children: [] },
        { path: '2026网站复刻交接/笔记.md', name: '笔记.md', kind: 'file' as const, readonly_protected: false },
      ],
    },
    { path: 'Cinetic', name: 'Cinetic', kind: 'dir' as const, readonly_protected: false, children: [] },
  ];
  assert.deepEqual(collectCreateTargetDirs(tree), [
    '',
    '2026网站复刻交接',
    '2026网站复刻交接/戴文相关研究',
    'Cinetic',
  ]);
  assert.deepEqual(collectMoveTargetDirs(tree, '2026网站复刻交接/戴文相关研究'), [
    '',
    'Cinetic',
  ]);
  assert.deepEqual(collectMoveTargetDirs(tree, '2026网站复刻交接'), ['Cinetic']);
});
```

- [ ] **Step 2: Run unit test to verify it fails**

Run: `cd /Users/leo/files/个人知识项目 && node --test --experimental-strip-types apps/desktop/src/lib/treeTargets.test.ts`
Expected: FAIL (`Cannot find module './treeTargets.ts'`).

- [ ] **Step 3: Implement `apps/desktop/src/lib/treeTargets.ts`**

Implement `normRelKey`, `parentDirOf`, `hasParentDir`, `canDropIntoDir`, `collectVisibleDirs`, `collectCreateTargetDirs`, and `collectMoveTargetDirs` using minimal type-only `TreeEntry` shape `{ path: string; name: string; kind: 'dir' | 'file'; children?: TreeEntry[] }` so Node tests run without bundling Vite/Tauri imports.

- [ ] **Step 4: Run unit test to verify it passes**

Run: `cd /Users/leo/files/个人知识项目 && node --test --experimental-strip-types apps/desktop/src/lib/treeTargets.test.ts`
Expected: PASS (3/3 tests passing).

- [ ] **Step 5: Rearrange Sidebar titlebar & Vault row, default creation to Vault root, and wire `FileActionDialog` + `FileContextMenu` + `AppShell`**

1. **`apps/desktop/src/components/Sidebar.tsx`:**
   - Import `normRelKey`, `parentDirOf`, `canDropIntoDir` from `../lib/treeTargets`.
   - Remove `targetCreateDir = activePath ? parentDirOf(activePath) : ''`.
   - In `.knote-titlebar-drag`: keep ONLY left logo + `Knote` (`data-testid="sidebar-brand"`) and right `[收起侧栏]` (`PanelLeftClose`, `data-testid="sidebar-collapse-btn"`).
   - In `.knote-sidebar-vault-row`: keep left `vault-switcher-trigger` (`LEO_NOTE ▾`), remove the orphan `add-project-binding-btn` (`+`), and place a right-aligned `.knote-sidebar-vault-actions` group with `[+笔记]` (`data-testid="new-note-btn"`, `onClick={() => onNewNote('')}`), `[+文件夹]` (`data-testid="new-folder-btn"`, `onClick={() => onNewFolder('')}`), and `[刷新]` (`onClick={onRefresh}`).
   - Add `onRequestMove: (entry: TreeEntry) => void` to `SidebarProps` and pass through to `TreeNode` (in both `全部文件` and `沉淀空间` tabs) -> `FileContextMenu`.
2. **`apps/desktop/src/components/AppShell.tsx`:**
   - Update `⌘N` / `⌘⇧N` handler (`AppShell.tsx:1571-1576`) to pass `parentDir: ''` (Vault root).
   - Add `handleRequestMove(entry: TreeEntry)` opening `setFileDialog({ kind: 'move_entry', entry })` and `handleSubmitMove(entry: TreeEntry, targetDir: string)` calling `handleRenameOrMove(entry.path, targetDir ? `${targetDir}/${entry.name}` : entry.name)` with `fileDialogBusy` / `fileDialogError` handling and closing dialog on success.
   - Pass `onRequestMove={handleRequestMove}` to `Sidebar` and `vaultName`, `entries={tree}`, `onSubmitMove` to `FileActionDialog`.
3. **`apps/desktop/src/components/FileContextMenu.tsx`:**
   - Add `FolderInput` icon item `"移动到…"` (`data-testid="ctx-move-entry"`) right next to `"重命名"` in both directory and file context menus when `onRequestMove` is provided.
4. **`apps/desktop/src/components/FileActionDialog.tsx`:**
   - Support interactive target directory `<select>` (`data-testid="file-dialog-parent-select"`) in `new_note` / `new_folder` / `new_file` modes, initialized to `dialog.parentDir` on open, listing `<vaultName || 'Vault'>（根目录）` for `""` plus all `collectCreateTargetDirs(entries)` dirs (and preserving `dialog.parentDir` if not yet in list).
   - Add `kind: 'move_entry'` mode (`data-testid="file-dialog-move_entry"`): displays item name + current path, `<select data-testid="file-dialog-move-select">` populated from `collectMoveTargetDirs(entries, dialog.entry.path)` (defaulting to `""` Vault root when available, else first valid target), empty-state hint if no valid target exists, and submits via `onSubmitMove(dialog.entry, selectedTargetDir)`.
5. **`apps/desktop/src/styles/apple.css`:**
   - Tighten `.knote-titlebar-drag` (`gap: 8px`, brand container `min-width: 0; overflow: hidden`) and add `.knote-sidebar-vault-actions` (`display: inline-flex; align-items: center; gap: 1px; flex-shrink: 0;`) plus `.knote-file-dialog-field` / `.knote-file-dialog-select` styled to match `.knote-input` in both light and dark modes.

- [ ] **Step 6: Run typecheck, build, and all desktop unit tests**

Run: `cd /Users/leo/files/个人知识项目 && node --test --experimental-strip-types apps/desktop/src/lib/*.test.ts && pnpm --filter @knote/desktop build`
Expected: All unit tests PASS and `tsc --noEmit && vite build` exits 0 with zero errors.

- [ ] **Step 7: Commit Task 1**

```bash
git add apps/desktop/src/lib/treeTargets.ts apps/desktop/src/lib/treeTargets.test.ts apps/desktop/src/components/FileActionDialog.tsx apps/desktop/src/components/FileContextMenu.tsx apps/desktop/src/components/Sidebar.tsx apps/desktop/src/components/AppShell.tsx apps/desktop/src/styles/apple.css
git commit -m "fix(sidebar): prevent titlebar overlap, default create to root, and add move dialog"
```

---

### Task 2: Pointer-Event Tree Drag-and-Drop, `LEO_NOTE` Root Dropzone, CSS Polish & Playwright Regression

**Files:**
- Modify: `apps/desktop/src/components/Sidebar.tsx`
- Modify: `apps/desktop/src/styles/apple.css`
- Modify: `apps/desktop/e2e/obsidian-workbench.spec.ts`

**Interfaces:**
- Consumes: `canDropIntoDir`, `hasParentDir` from `apps/desktop/src/lib/treeTargets.ts`, `onMoveEntry(sourcePath: string, targetDir: string)` prop in `Sidebar.tsx`.
- Produces in DOM (for E2E & visual feedback):
  - `data-drop-dir=""` and `data-testid="vault-root-dropzone"` on `.knote-sidebar-vault-row` (highlighted with `data-drop-ready="true"` when dragging a nested entry and `data-drop-target="true"` when hovered)
  - `data-drop-dir={entry.path}` on directory tree rows, `data-drop-dir=""` on `<nav data-testid="vault-tree">`
  - `data-dragging="true"` on the currently dragged tree row
  - Floating drag pill `data-testid="tree-drag-ghost"` (`position: fixed; pointer-events: none; z-index: 900`) rendered while dragging

- [ ] **Step 1: Add failing Playwright E2E regression tests in `apps/desktop/e2e/obsidian-workbench.spec.ts`**

Add a dedicated `test.describe` / test case in `apps/desktop/e2e/obsidian-workbench.spec.ts` verifying all 3 reported bugs + Review Focus edge cases (with standard 0 unexpected 4xx/5xx & 0 console error assertions):
1. **macOS `is-tauri` titlebar non-overlap**: add class `is-tauri` to `document.documentElement`, verify `sidebar-brand` bounding box does NOT intersect `sidebar-collapse-btn`, and `new-note-btn` / `new-folder-btn` sit inside `.knote-sidebar-vault-row` without overlapping `sidebar-brand` (including after narrowing sidebar).
2. **Create folder defaults to Vault root even when a nested note is active**: open a note inside `2026网站复刻交接/`, click `new-folder-btn`, assert `file-dialog-parent-select` has value `""`, create `戴文相关研究` -> assert `tree-item-戴文相关研究` is at root (NOT under `2026网站复刻交接/`); open `new-folder-btn` again, switch `file-dialog-parent-select` to `2026网站复刻交接`, create `子调研` -> assert `tree-item-2026网站复刻交接/子调研` exists.
3. **Pointer drag nested folder out to `LEO_NOTE` root dropzone & persist**: drag `tree-item-2026网站复刻交接/子调研` to `vault-root-dropzone` (via Playwright pointer drag / `dragTo`), assert `tree-item-子调研` appears at root and persists after `page.reload()`; also verify pressing `Escape` mid-drag cancels without moving, and dragging a root folder over `vault-root-dropzone` does NOT highlight or trigger a move.
4. **Context menu `移动到…` works for moving back to subfolder & back to root**: right-click `tree-item-戴文相关研究` -> click `ctx-move-entry` -> select `2026网站复刻交接` -> submit -> verify `tree-item-2026网站复刻交接/戴文相关研究` exists and persists after `page.reload()`.

- [ ] **Step 2: Run the new Playwright E2E test to verify it fails**

Run: `cd /Users/leo/files/个人知识项目/apps/desktop && pnpm exec playwright test e2e/obsidian-workbench.spec.ts -g "titlebar|根目录|指针拖拽"`
Expected: FAIL (missing `sidebar-brand` / `vault-root-dropzone` / `file-dialog-parent-select` / pointer drag behavior).

- [ ] **Step 3: Implement Pointer-Event drag-and-drop & root dropzone in `Sidebar.tsx` and `apple.css`**

1. **`apps/desktop/src/components/Sidebar.tsx`:**
   - Remove HTML5 `draggable`, `onDragStart`, `onDragEnd`, `onDragOver`, `onDragLeave`, `onDrop` from `TreeNode` and `<nav>`.
   - Add `pointerDrag` state (`{ entry: TreeEntry; startX: number; startY: number; x: number; y: number; active: boolean } | null`) and `suppressClickRef` (suppresses the synthetic `click` immediately after a real drag ends, cleared on next tick / pointerdown).
   - On `TreeNode` `onPointerDown`: ignore if `e.button !== 0`, `isRenaming`, `vaultMenuOpen`, or target is inside `input, button, select, textarea`. Record pending drag `{ entry, startX: e.clientX, startY: e.clientY, ... }` and attach window listeners for `pointermove`, `pointerup`, `pointercancel`, and `keydown` (`Escape` cancels).
   - On `pointermove`: once `Math.hypot(dx, dy) >= 5`, activate drag (`active: true`), set `document.body.style.userSelect = 'none'`, resolve drop target via `document.elementFromPoint(e.clientX, e.clientY)?.closest<HTMLElement>('[data-drop-dir]')`, read `el.dataset.dropDir ?? null`, validate via `canDropIntoDir(entry.path, candidateDir)` -> update `dropTargetDir`. Also run lightweight edge auto-scroll when pointer is within `32px` of `<nav>` top/bottom while active.
   - On `pointerup`: if `active` and `dropTargetDir !== null` and `canDropIntoDir(entry.path, dropTargetDir)`, call `onMoveEntry(entry.path, dropTargetDir)`. Always clean up listeners, `document.body.style.userSelect`, `pointerDrag`, and `dropTargetDir`.
   - On `.knote-sidebar-vault-row`: add `data-testid="vault-root-dropzone"`, `data-drop-dir=""`, `data-drop-ready={isDraggingNested ? 'true' : undefined}`, `data-drop-target={dropTargetDir === '' && isDraggingNested ? 'true' : undefined}`; when `isDraggingNested` is true, render a crisp inline badge `"放回根目录"` in the Vault row.
   - On directory `TreeNode` rows: add `data-drop-dir={isDir ? entry.path : undefined}` and `data-dragging={activeDragPath === entry.path ? 'true' : undefined}`.
   - On `<nav data-testid="vault-tree">`: add `data-drop-dir=""` and `data-drop-target={dropTargetDir === '' ? 'true' : undefined}`.
   - Render floating drag pill (`data-testid="tree-drag-ghost"`) fixed at `(x + 12, y + 12)` while `pointerDrag?.active` showing folder/file icon + name + optional `"→ 根目录"` / `"→ 目标目录"` cue.
2. **`apps/desktop/src/styles/apple.css`:**
   - Add styles for `.knote-sidebar-vault-row[data-drop-ready="true"]`, `.knote-sidebar-vault-row[data-drop-target="true"]`, `.knote-root-drop-hint`, `.knote-tree-row[data-dragging="true"]`, and `.knote-tree-drag-ghost` (translucent Apple pill with `backdrop-filter: blur(14px)`, subtle border, shadow, `pointer-events: none`, dark-mode safe).

- [ ] **Step 4: Live visual inspection ("边看边改") + Full automated verification**

1. Verify visually in the running preview (`http://127.0.0.1:1420` via browser subagent or Playwright screenshot with `is-tauri` toggled on) that macOS titlebar, Vault row buttons, Create dialog selector, and drag-to-root visual state look crisp with zero overlap/truncation.
2. Run build + unit tests + full `obsidian-workbench.spec.ts` Playwright E2E suite:
   ```bash
   cd /Users/leo/files/个人知识项目 && node --test --experimental-strip-types apps/desktop/src/lib/*.test.ts && pnpm --filter @knote/desktop build
   cd /Users/leo/files/个人知识项目/apps/desktop && pnpm exec playwright test e2e/obsidian-workbench.spec.ts
   ```
   Expected: 100% PASS, 0 unexpected 4xx/5xx, Console 0 errors.

- [ ] **Step 5: Commit Task 2**

```bash
git add apps/desktop/src/components/Sidebar.tsx apps/desktop/src/styles/apple.css apps/desktop/e2e/obsidian-workbench.spec.ts
git commit -m "feat(sidebar): pointer-event tree drag-and-drop with vault root dropzone"
```
