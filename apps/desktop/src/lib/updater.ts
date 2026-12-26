export type UpdaterState =
  | 'idle'
  | 'checking'
  | 'up_to_date'
  | 'available'
  | 'downloading'
  | 'installing'
  | 'error'
  | 'unsupported';

export interface UpdateMetadata {
  version: string;
  currentVersion: string;
  date?: string;
  body?: string;
}

export interface UpdateDownloadProgress {
  downloadedBytes: number;
  totalBytes: number | null;
  percent: number | null;
}

export interface UpdateInstallHandle {
  meta: UpdateMetadata;
  downloadAndInstall: (
    onProgress: (progress: UpdateDownloadProgress) => void,
  ) => Promise<void>;
  relaunch: () => Promise<void>;
  close?: () => Promise<void>;
}

export type UpdaterCheckResult =
  | { status: 'unsupported' }
  | { status: 'up_to_date' }
  | { status: 'available'; handle: UpdateInstallHandle };

export interface MockUpdaterBridge {
  check: () => Promise<
    | null
    | {
        version: string;
        currentVersion?: string;
        date?: string;
        body?: string;
        downloadAndInstall?: (
          onProgress: (progress: UpdateDownloadProgress) => void,
        ) => Promise<void>;
        relaunch?: () => Promise<void>;
      }
  >;
}

declare global {
  interface Window {
    __KNOTE_UPDATER_MOCK__?: MockUpdaterBridge;
  }
}

export const KNOTE_RELEASES_URL = 'https://github.com/LILEOO/knote/releases/latest';

export function computeDownloadPercent(
  downloaded: number,
  total: number | null,
): number | null {
  if (total === null || !Number.isFinite(total) || total <= 0) return null;
  if (!Number.isFinite(downloaded) || downloaded <= 0) return 0;
  return Math.min(100, Math.round((downloaded / total) * 100));
}

export function formatBytes(bytes: number): string {
  if (!Number.isFinite(bytes) || bytes <= 0) return '0 B';
  if (bytes < 1024) return `${Math.round(bytes)} B`;
  if (bytes < 1024 * 1024) return `${(bytes / 1024).toFixed(1)} KB`;
  return `${(bytes / (1024 * 1024)).toFixed(1)} MB`;
}

function hasTauriInternals(): boolean {
  return (
    typeof window !== 'undefined' &&
    '__TAURI_INTERNALS__' in window &&
    Boolean((window as unknown as { __TAURI_INTERNALS__?: unknown }).__TAURI_INTERNALS__)
  );
}

function getMockBridge(): MockUpdaterBridge | null {
  if (typeof window === 'undefined') return null;
  return window.__KNOTE_UPDATER_MOCK__ ?? null;
}

export function isUpdaterSupported(): boolean {
  return hasTauriInternals() || getMockBridge() !== null;
}

export async function checkForAppUpdate(): Promise<UpdaterCheckResult> {
  const mock = getMockBridge();
  if (mock) {
    const found = await mock.check();
    if (!found) return { status: 'up_to_date' };
    const meta: UpdateMetadata = {
      version: found.version,
      currentVersion: found.currentVersion ?? '0.2.0',
      date: found.date,
      body: found.body,
    };
    return {
      status: 'available',
      handle: {
        meta,
        downloadAndInstall: async (onProgress) => {
          if (found.downloadAndInstall) {
            await found.downloadAndInstall(onProgress);
          } else {
            onProgress({ downloadedBytes: 1024 * 1024, totalBytes: 1024 * 1024, percent: 100 });
          }
        },
        relaunch: async () => {
          if (found.relaunch) {
            await found.relaunch();
          }
        },
      },
    };
  }

  if (!hasTauriInternals()) {
    return { status: 'unsupported' };
  }

  const [{ check }, { relaunch }, { invoke }] = await Promise.all([
    import('@tauri-apps/plugin-updater'),
    import('@tauri-apps/plugin-process'),
    import('@tauri-apps/api/core'),
  ]);

  const update = await check();
  if (!update) {
    return { status: 'up_to_date' };
  }

  const meta: UpdateMetadata = {
    version: update.version,
    currentVersion: update.currentVersion,
    date: update.date,
    body: update.body,
  };

  return {
    status: 'available',
    handle: {
      meta,
      downloadAndInstall: async (onProgress) => {
        let downloaded = 0;
        let total: number | null = null;
        await update.downloadAndInstall((event) => {
          if (event.event === 'Started') {
            total =
              typeof event.data.contentLength === 'number' && event.data.contentLength > 0
                ? event.data.contentLength
                : null;
            onProgress({
              downloadedBytes: 0,
              totalBytes: total,
              percent: computeDownloadPercent(0, total),
            });
          } else if (event.event === 'Progress') {
            downloaded += event.data.chunkLength;
            onProgress({
              downloadedBytes: downloaded,
              totalBytes: total,
              percent: computeDownloadPercent(downloaded, total),
            });
          } else if (event.event === 'Finished') {
            const finalTotal = total ?? downloaded;
            onProgress({
              downloadedBytes: finalTotal,
              totalBytes: finalTotal > 0 ? finalTotal : null,
              percent: 100,
            });
          }
        });
      },
      relaunch: async () => {
        await invoke('app_prepare_relaunch');
        await relaunch();
      },
      close: async () => {
        await update.close();
      },
    },
  };
}

export async function installAppUpdate(
  handle: UpdateInstallHandle,
  onProgress: (progress: UpdateDownloadProgress) => void,
  beforeRelaunch: () => Promise<boolean>,
): Promise<void> {
  const readyToInstall = await beforeRelaunch();
  if (!readyToInstall) {
    throw new Error('当前文档尚未保存或录音进行中，已取消更新');
  }
  await handle.downloadAndInstall(onProgress);
  const readyToRelaunch = await beforeRelaunch();
  if (!readyToRelaunch) {
    throw new Error('更新已下载，但当前状态不允许立即重启，请保存并停止录音后重试');
  }
  await handle.relaunch();
}
