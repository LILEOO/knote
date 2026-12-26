import assert from 'node:assert/strict';
import { test } from 'node:test';
import {
  checkForAppUpdate,
  computeDownloadPercent,
  formatBytes,
  isUpdaterSupported,
} from './updater.ts';

test('computeDownloadPercent handles unknown/zero total, partial progress, and clamping', () => {
  assert.equal(computeDownloadPercent(1024, null), null);
  assert.equal(computeDownloadPercent(1024, 0), null);
  assert.equal(computeDownloadPercent(-10, 100), 0);
  assert.equal(computeDownloadPercent(50, 200), 25);
  assert.equal(computeDownloadPercent(250, 200), 100);
});

test('formatBytes formats B, KB, and MB cleanly', () => {
  assert.equal(formatBytes(0), '0 B');
  assert.equal(formatBytes(512), '512 B');
  assert.equal(formatBytes(2048), '2.0 KB');
  assert.equal(formatBytes(12 * 1024 * 1024), '12.0 MB');
});

test('checkForAppUpdate returns unsupported when outside Tauri runtime with no mock', async () => {
  assert.equal(isUpdaterSupported(), false);
  const res = await checkForAppUpdate();
  assert.equal(res.status, 'unsupported');
});
