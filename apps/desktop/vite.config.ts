import { defineConfig } from 'vite';
import react from '@vitejs/plugin-react';
import tailwindcss from '@tailwindcss/vite';

const host = process.env.TAURI_DEV_HOST || '127.0.0.1';

export default defineConfig({
  plugins: [react(), tailwindcss()],
  clearScreen: false,
  server: {
    host,
    port: Number(process.env.KNOTE_VITE_PORT || 1420),
    strictPort: true,
    hmr: {
      protocol: 'ws',
      host,
      port: Number(process.env.KNOTE_VITE_PORT || 1420),
    },
    watch: {
      ignored: ['**/src-tauri/**'],
    },
  },
  build: {
    target: 'safari15',
    outDir: 'dist',
    emptyOutDir: true,
  },
});
