import { fileURLToPath, URL } from 'node:url';
import react from '@vitejs/plugin-react';
import { defineConfig } from 'vitest/config';

export default defineConfig({
  base: '/admin/',
  plugins: [react()],
  build: {
    outDir: fileURLToPath(new URL('../src/Tong.Bot/wwwroot', import.meta.url)),
    // This directory is shared with the backend: never recursively erase it.
    emptyOutDir: false,
    assetsDir: 'assets',
    sourcemap: false,
  },
  server: {
    proxy: { '/admin/api': { target: process.env.TONG_API_PROXY ?? 'http://127.0.0.1:5080', changeOrigin: false } },
  },
  test: { environment: 'jsdom', setupFiles: ['./tests/setup.ts'], restoreMocks: true },
});
