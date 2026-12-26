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
  downloaded?: boolean;
  download: (
    onProgress: (progress: UpdateDownloadProgress) => void,
  ) => Promise<void>;
  install: () => Promise<void>;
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
        download?: (
          onProgress: (progress: UpdateDownloadProgress) => void,
        ) => Promise<void>;
        install?: () => Promise<void>;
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
        downloaded: false,
        download: async (onProgress) => {
          if (found.download) {
            await found.download(onProgress);
          } else {
            onProgress({ downloadedBytes: 1024 * 1024, totalBytes: 1024 * 1024, percent: 100 });
          }
        },
        install: async () => {
          if (found.install) {
            await found.install();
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
      downloaded: false,
      download: async (onProgress) => {
        let downloaded = 0;
        let total: number | null = null;
        await update.download((event) => {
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
      install: async () => {
        await invoke('app_prepare_relaunch');
        await update.install();
      },
      relaunch: async () => {
        await relaunch();
      },
      close: async () => {
        await update.close();
      },
    },
  };
}

/**
 * Separates download from on-disk installation so that if recording starts or a
 * dirty-save conflict occurs mid-download, the `.app` bundle on disk is NOT
 * overwritten and a subsequent retry skips re-downloading.
 * `beforeInstall` returns `null` when safe to proceed, or a human-readable error reason.
 */
export async function installAppUpdate(
  handle: UpdateInstallHandle,
  onProgress: (progress: UpdateDownloadProgress) => void,
  beforeInstall: () => Promise<string | null>,
): Promise<void> {
  const preReason = await beforeInstall();
  if (preReason) {
    throw new Error(preReason);
  }
  if (!handle.downloaded) {
    await handle.download(onProgress);
    handle.downloaded = true;
  }
  const postReason = await beforeInstall();
  if (postReason) {
    throw new Error(postReason);
  }
  await handle.install();
  try {
    await handle.relaunch();
  } catch (err) {
    const detail = err instanceof Error ? err.message : String(err);
    throw new Error(
      `更新已安装完成，但自动重启失败（${detail}），请手动退出并重新打开 Knote。`,
    );
  }
}
