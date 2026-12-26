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
