/// <reference types="vite/client" />

interface KnoteRuntimeConfig {
  apiUrl?: string;
  token?: string;
}

declare global {
  interface Window {
    __KNOTE_CONFIG__?: KnoteRuntimeConfig;
    __TAURI_INTERNALS__?: unknown;
  }
}

export {};
