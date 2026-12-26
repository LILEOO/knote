import assert from 'node:assert/strict';
import { test } from 'node:test';
import {
  DEFAULT_EDITOR_PREFERENCES,
  applyPreferencesToDom,
  collapseBreadcrumbSegments,
  collectAllowedCaptureDirs,
  findEmbeddedRepoForPath,
  loadPreferences,
  parseMarkdownHeadings,
  resolveCaptureCurrentDir,
  resolveEffectiveTheme,
  savePreferences,
  shouldAutoAttachAgentContext,
  shouldSuppressAutoSave,
  type StorageLike,
} from './preferences.ts';
import type { ProjectManifest, TreeEntry } from './coreClient.ts';

function makeStorage(initial: Record<string, string> = {}): StorageLike & { data: Record<string, string> } {
  const data: Record<string, string> = { ...initial };
  return {
    data,
    getItem(key: string) {
      return Object.prototype.hasOwnProperty.call(data, key) ? data[key] : null;
    },
    setItem(key: string, value: string) {
      data[key] = value;
    },
  };
}

function makeSpace(overrides: Partial<ProjectManifest> = {}): ProjectManifest {
  return {
    id: 'space-1',
    display_name: '星辰平台',
    vault_dir: '星辰平台',
    dir_status: 'ok',
    sleep_enabled: true,
    repos: [],
    allow_source_egress: false,
    repo_status: 'unbound',
    wiki_exists: false,
    doc_count: 1,
    audio_count: 0,
    docs: ['星辰平台/方案.md'],
    audio_files: [],
    ...overrides,
  };
}

test('loadPreferences returns defaults and migrates legacy knote.theme', () => {
  const empty = makeStorage();
  assert.deepEqual(loadPreferences(empty), DEFAULT_EDITOR_PREFERENCES);
  assert.equal(DEFAULT_EDITOR_PREFERENCES.autoSaveEnabled, true);
  assert.equal(DEFAULT_EDITOR_PREFERENCES.autoSaveDelayMs, 1500);
  assert.equal(DEFAULT_EDITOR_PREFERENCES.showTechMeta, false);
  assert.equal(DEFAULT_EDITOR_PREFERENCES.autoCheckUpdates, true);

  const legacyDark = makeStorage({ 'knote.theme': 'dark' });
  assert.equal(loadPreferences(legacyDark).theme, 'dark');
});

test('loadPreferences clamps invalid values and recovers from corrupt JSON', () => {
  const corrupt = makeStorage({ 'knote.editor_preferences': '{broken' });
  assert.deepEqual(loadPreferences(corrupt), DEFAULT_EDITOR_PREFERENCES);

  const outOfRange = makeStorage({
    'knote.editor_preferences': JSON.stringify({
      theme: 'sepia',
      fontSize: 42,
      lineHeight: 0.8,
      maxWidthCh: 20,
      autoSaveEnabled: 'yes',
      autoSaveDelayMs: 10,
      showTechMeta: true,
      autoCheckUpdates: 'nope',
    }),
  });
  const loaded = loadPreferences(outOfRange);
  assert.equal(loaded.theme, 'system');
  assert.equal(loaded.fontSize, 20);
  assert.equal(loaded.lineHeight, 1.4);
  assert.equal(loaded.maxWidthCh, 60);
  assert.equal(loaded.autoSaveEnabled, true);
  assert.equal(loaded.autoSaveDelayMs, 300);
  assert.equal(loaded.showTechMeta, true);
  assert.equal(loaded.autoCheckUpdates, true);

  const fullWidth = makeStorage();
  savePreferences(
    { ...DEFAULT_EDITOR_PREFERENCES, maxWidthCh: 0, fontSize: 16, autoCheckUpdates: false },
    fullWidth,
  );
  assert.equal(loadPreferences(fullWidth).maxWidthCh, 0);
  assert.equal(loadPreferences(fullWidth).fontSize, 16);
  assert.equal(loadPreferences(fullWidth).autoCheckUpdates, false);
});

test('resolveEffectiveTheme and applyPreferencesToDom apply CSS vars and theme dataset', () => {
  assert.equal(resolveEffectiveTheme('light', true), 'light');
  assert.equal(resolveEffectiveTheme('dark', false), 'dark');
  assert.equal(resolveEffectiveTheme('system', true), 'dark');
  assert.equal(resolveEffectiveTheme('system', false), 'light');

  const vars: Record<string, string> = {};
  const fakeRoot = {
    dataset: {} as Record<string, string>,
    style: {
      setProperty(k: string, v: string) {
        vars[k] = v;
      },
    },
  };
  applyPreferencesToDom(
    {
      ...DEFAULT_EDITOR_PREFERENCES,
      theme: 'system',
      fontSize: 17,
      lineHeight: 1.8,
      maxWidthCh: 84,
    },
    fakeRoot,
    true,
  );
  assert.equal(fakeRoot.dataset.theme, 'dark');
  assert.equal(vars['--editor-font-size'], '17px');
  assert.equal(vars['--editor-line-height'], '1.8');
  assert.equal(vars['--editor-max-width'], '84ch');

  applyPreferencesToDom({ ...DEFAULT_EDITOR_PREFERENCES, maxWidthCh: 0 }, fakeRoot, false);
  assert.equal(vars['--editor-max-width'], 'none');
});

test('shouldSuppressAutoSave enforces embedded repo, conflict pause, and preference gates', () => {
  assert.equal(
    shouldSuppressAutoSave({
      hasDoc: true,
      isDirty: true,
      inEmbeddedRepo: false,
      saveBadge: 'idle',
      autoSaveEnabled: true,
    }),
    false,
  );
  // Embedded repo MUST suppress auto-save
  assert.equal(
    shouldSuppressAutoSave({
      hasDoc: true,
      isDirty: true,
      inEmbeddedRepo: true,
      saveBadge: 'idle',
      autoSaveEnabled: true,
    }),
    true,
  );
  // Conflict MUST pause auto-save
  assert.equal(
    shouldSuppressAutoSave({
      hasDoc: true,
      isDirty: true,
      inEmbeddedRepo: false,
      saveBadge: 'conflict',
      autoSaveEnabled: true,
    }),
    true,
  );
  // Disabled auto-save preference MUST suppress
  assert.equal(
    shouldSuppressAutoSave({
      hasDoc: true,
      isDirty: true,
      inEmbeddedRepo: false,
      saveBadge: 'idle',
      autoSaveEnabled: false,
    }),
    true,
  );
  // Read-only or clean buffer MUST suppress
  assert.equal(
    shouldSuppressAutoSave({
      hasDoc: true,
      isDirty: false,
      inEmbeddedRepo: false,
      saveBadge: 'idle',
      autoSaveEnabled: true,
    }),
    true,
  );
  assert.equal(
    shouldSuppressAutoSave({
      hasDoc: true,
      isDirty: true,
      inEmbeddedRepo: false,
      saveBadge: 'idle',
      autoSaveEnabled: true,
      readOnly: true,
    }),
    true,
  );
});

test('shouldAutoAttachAgentContext suppresses protected notes and non-egress embedded repos', () => {
  const projects = [
    makeSpace({
      repos: [
        {
          id: 'mini-app',
          kind: 'embedded',
          path: '星辰平台/mini-app',
          label: '小程序源码',
          allow_source_egress: false,
          auto_detected: true,
          repo_status: 'connected',
        },
        {
          id: 'docs-site',
          kind: 'embedded',
          path: '星辰平台/docs-site',
          label: '文档站',
          allow_source_egress: true,
          auto_detected: false,
          repo_status: 'connected',
        },
      ],
    }),
  ];

  assert.deepEqual(
    shouldAutoAttachAgentContext({
      activeNotePath: '星辰平台/方案.md',
      activeNoteProtected: false,
      activeNoteInEmbeddedRepo: false,
      projects,
    }),
    { attach: true },
  );

  assert.deepEqual(
    shouldAutoAttachAgentContext({
      activeNotePath: 'notes/private.md',
      activeNoteProtected: true,
      activeNoteInEmbeddedRepo: false,
      projects,
    }),
    { attach: false, reason: 'protected' },
  );

  assert.deepEqual(
    shouldAutoAttachAgentContext({
      activeNotePath: '星辰平台/mini-app/README.md',
      activeNoteProtected: false,
      activeNoteInEmbeddedRepo: true,
      projects,
    }),
    { attach: false, reason: 'embedded_no_egress', repoLabel: '小程序源码' },
  );

  // Even if flag was true but repo lookup missed (safety fail-closed!)
  assert.equal(
    shouldAutoAttachAgentContext({
      activeNotePath: '星辰平台/unknown-embedded/index.ts',
      activeNoteProtected: false,
      activeNoteInEmbeddedRepo: true,
      projects,
    }).attach,
    false,
  );

  // Embedded repo with explicit allow_source_egress: true is allowed
  assert.deepEqual(
    shouldAutoAttachAgentContext({
      activeNotePath: '星辰平台/docs-site/README.md',
      activeNoteProtected: false,
      activeNoteInEmbeddedRepo: true,
      projects,
    }),
    { attach: true },
  );

  // Case-insensitive NFC lookup matches embedded repo reliably
  assert.equal(findEmbeddedRepoForPath('星辰平台/MINI-APP/src/a.ts', projects)?.id, 'mini-app');

  // PDFs MUST NEVER auto-attach (protected, embedded, or regular binary PDF)
  assert.deepEqual(
    shouldAutoAttachAgentContext({
      activeNotePath: 'notes/secret.pdf',
      activeNoteProtected: true,
      activeNoteInEmbeddedRepo: false,
      projects,
    }),
    { attach: false, reason: 'protected' },
  );
  assert.deepEqual(
    shouldAutoAttachAgentContext({
      activeNotePath: '星辰平台/mini-app/spec.pdf',
      activeNoteProtected: false,
      activeNoteInEmbeddedRepo: true,
      projects,
    }),
    { attach: false, reason: 'embedded_no_egress', repoLabel: '小程序源码' },
  );
  assert.deepEqual(
    shouldAutoAttachAgentContext({
      activeNotePath: 'docs/guide.pdf',
      activeNoteProtected: false,
      activeNoteInEmbeddedRepo: false,
      projects,
    }),
    { attach: false, reason: 'none' },
  );
});

test('parseMarkdownHeadings extracts H1-H6 lines while skipping frontmatter and fenced code', () => {
  const md = [
    '---',
    '# frontmatter comment not a heading',
    'title: Test',
    '---',
    '# 一级标题',
    '',
    '```bash',
    '# shell comment not a heading',
    '```',
    '## 二级 **加粗**',
    '~~~md',
    '### tilde code comment',
    '~~~',
    '### 三级标题 ###',
  ].join('\n');

  const headings = parseMarkdownHeadings(md);
  assert.deepEqual(
    headings.map((h) => ({ level: h.level, text: h.text, line: h.line })),
    [
      { level: 1, text: '一级标题', line: 5 },
      { level: 2, text: '二级 加粗', line: 10 },
      { level: 3, text: '三级标题', line: 14 },
    ],
  );
});

test('collapseBreadcrumbSegments keeps up to 3 segments and collapses middle when depth > 3', () => {
  const short = collapseBreadcrumbSegments(['a', 'b', 'c']);
  assert.equal(short.length, 3);
  assert.equal(short[0].kind, 'segment');
  assert.equal(short[2].kind, 'segment');
  if (short[1].kind === 'segment') {
    assert.equal(short[1].fullPath, 'a/b');
    assert.equal(short[1].isDir, true);
  }

  const deep = collapseBreadcrumbSegments(['根目录', '二级', '三级', '四级', '方案.md']);
  assert.equal(deep.length, 4);
  assert.equal(deep[0].kind, 'segment');
  assert.equal(deep[1].kind, 'ellipsis');
  assert.equal(deep[2].kind, 'segment');
  assert.equal(deep[3].kind, 'segment');
  if (deep[1].kind === 'ellipsis') {
    assert.deepEqual(deep[1].hiddenPaths, ['根目录/二级', '根目录/二级/三级']);
  }
  if (deep[2].kind === 'segment') {
    assert.equal(deep[2].fullPath, '根目录/二级/三级/四级');
    assert.equal(deep[2].isDir, true);
  }
  if (deep[3].kind === 'segment') {
    assert.equal(deep[3].fullPath, '根目录/二级/三级/四级/方案.md');
    assert.equal(deep[3].isLast, true);
  }
});

test('collectAllowedCaptureDirs and resolveCaptureCurrentDir filter protected, archive, wiki, .agent-kb, and embedded repos', () => {
  const entries: TreeEntry[] = [
    {
      name: '星辰平台',
      path: '星辰平台',
      kind: 'dir',
      children: [
        { name: '会议记录', path: '星辰平台/会议记录', kind: 'dir', children: [] },
        {
          name: 'app-repo',
          path: '星辰平台/app-repo',
          kind: 'dir',
          children: [{ name: 'src', path: '星辰平台/app-repo/src', kind: 'dir', children: [] }],
        },
      ],
    },
    {
      name: '机密草稿',
      path: '机密草稿',
      kind: 'dir',
      readonly_protected: true,
      children: [{ name: 'sub', path: '机密草稿/sub', kind: 'dir', children: [] }],
    },
    {
      name: '归档',
      path: '归档',
      kind: 'dir',
      children: [{ name: '2025', path: '归档/2025', kind: 'dir', children: [] }],
    },
    { name: 'wiki', path: 'wiki', kind: 'dir', children: [] },
    { name: '.agent-kb', path: '.agent-kb', kind: 'dir', children: [] },
    { name: 'notes', path: 'notes', kind: 'dir', children: [] },
    { name: 'private', path: 'private', kind: 'dir', children: [] },
  ];
  const projects = [
    makeSpace({
      repos: [
        {
          id: 'app-repo',
          kind: 'embedded',
          path: '星辰平台/app-repo',
          label: 'App Repo',
          allow_source_egress: false,
          auto_detected: true,
          repo_status: 'connected',
        },
      ],
    }),
  ];

  const allowed = collectAllowedCaptureDirs(entries, projects);
  assert.deepEqual(allowed, ['星辰平台', '星辰平台/会议记录']);

  assert.equal(
    resolveCaptureCurrentDir(
      { path: '星辰平台/会议记录/day1.md', readonly_protected: false, in_embedded_repo: false },
      allowed,
    ),
    '星辰平台/会议记录',
  );
  assert.equal(
    resolveCaptureCurrentDir(
      { path: '机密草稿/sub/secret.md', readonly_protected: false, in_embedded_repo: false },
      allowed,
    ),
    null,
  );
  assert.equal(
    resolveCaptureCurrentDir(
      { path: '归档/2025/old.md', readonly_protected: false, in_embedded_repo: false },
      allowed,
    ),
    null,
  );
  assert.equal(
    resolveCaptureCurrentDir(
      { path: '星辰平台/app-repo/src/index.ts', readonly_protected: false, in_embedded_repo: false },
      allowed,
    ),
    null,
  );
  assert.equal(
    resolveCaptureCurrentDir(
      { path: 'wiki/index.md', readonly_protected: false, in_embedded_repo: false },
      allowed,
    ),
    null,
  );
  assert.equal(
    resolveCaptureCurrentDir(
      { path: '.agent-kb/glossary.yaml', readonly_protected: false, in_embedded_repo: false },
      allowed,
    ),
    null,
  );
  assert.equal(
    resolveCaptureCurrentDir(
      { path: '星辰平台/doc.md', readonly_protected: true, in_embedded_repo: false },
      allowed,
    ),
    null,
  );
  assert.equal(
    resolveCaptureCurrentDir(
      { path: '星辰平台/doc.md', readonly_protected: false, in_embedded_repo: true },
      allowed,
    ),
    null,
  );
});
