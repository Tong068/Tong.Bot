import tailwindcss from '@tailwindcss/vite';
import { fileURLToPath, URL } from 'node:url';
import react from '@vitejs/plugin-react';
import { defineConfig } from 'vitest/config';
import { brotliCompressSync, constants, gzipSync } from 'node:zlib';
import { readdir, readFile, writeFile } from 'node:fs/promises';
import { resolve } from 'node:path';

let buildDirectory: string;

export default defineConfig({
  base: '/admin/',
  plugins: [tailwindcss(), react(), {
    name: 'precompressed-static-assets',
    apply: 'build',
    enforce: 'post',
    configResolved(config) { buildDirectory = resolve(config.root, config.build.outDir); },
    async closeBundle() {
      // Read final files: Vite rewrites preload dependencies after generateBundle.
      for (const fileName of await readdir(buildDirectory, { recursive: true })) {
        if (!/\.(?:js|css|html|svg)$/.test(fileName)) continue;
        const file = resolve(buildDirectory, fileName);
        const source = await readFile(file);
        await writeFile(`${file}.gz`, gzipSync(source, { level: 9 }));
        await writeFile(`${file}.br`, brotliCompressSync(source, { params: { [constants.BROTLI_PARAM_QUALITY]: 9 } }));
      }
    },
  }],
  resolve: { alias: { '@': fileURLToPath(new URL('./src', import.meta.url)) } },
  build: {
    outDir: 'dist',
    emptyOutDir: true,
    assetsDir: 'assets',
    sourcemap: false,
    // 发布插件已生成 gzip 文件，无需再压缩一次来显示体积。
    reportCompressedSize: false,
  },
  server: {
    proxy: { '/admin/api': { target: process.env.TONG_API_PROXY ?? 'http://127.0.0.1:5080', changeOrigin: false } },
  },
  test: { environment: 'jsdom', setupFiles: ['./tests/setup.ts'], restoreMocks: true },
});
