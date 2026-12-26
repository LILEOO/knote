import assert from 'node:assert/strict';
import { test } from 'node:test';
import {
  checkForAppUpdate,
  computeDownloadPercent,
  formatBytes,
  installAppUpdate,
  isUpdaterSupported,
  type UpdateInstallHandle,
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

test('installAppUpdate separates download from install, aborts before install on guard failure, and skips re-download on retry', async () => {
  let downloadCalls = 0;
  let installCalls = 0;
  let relaunchCalls = 0;
  const handle: UpdateInstallHandle = {
    meta: { version: '0.2.9', currentVersion: '0.2.0' },
    download: async (onProgress) => {
      downloadCalls += 1;
      onProgress({ downloadedBytes: 100, totalBytes: 100, percent: 100 });
    },
    install: async () => {
      installCalls += 1;
    },
    relaunch: async () => {
      relaunchCalls += 1;
    },
  };

  // Pre-download passes, post-download guard blocks (e.g. recording started during download)
  let guardCall = 0;
  await assert.rejects(
    () =>
      installAppUpdate(handle, () => {}, async () => {
        guardCall += 1;
        return guardCall === 1 ? null : '录音进行中，请先停止录音后再更新';
      }),
    /录音进行中/,
  );
  assert.equal(downloadCalls, 1);
  assert.equal(installCalls, 0, 'must NOT overwrite .app on disk when post-download guard blocks');
  assert.equal(relaunchCalls, 0);

  // Retry after recording stops: skips duplicate download and proceeds to install + relaunch
  await installAppUpdate(handle, () => {}, async () => null);
  assert.equal(downloadCalls, 1, 'should reuse already-downloaded update on retry');
  assert.equal(installCalls, 1);
  assert.equal(relaunchCalls, 1);
});

test('installAppUpdate surfaces explicit manual-reopen recovery message if relaunch fails after install', async () => {
  const handle: UpdateInstallHandle = {
    meta: { version: '0.2.9', currentVersion: '0.2.0' },
    download: async () => {},
    install: async () => {},
    relaunch: async () => {
      throw new Error('spawn failed');
    },
  };
  await assert.rejects(
    () => installAppUpdate(handle, () => {}, async () => null),
    /请手动退出并重新打开 Knote/,
  );
});
