import { readFileSync } from 'node:fs';
import path from 'node:path';
import { fileURLToPath } from 'node:url';
import react from '@vitejs/plugin-react';
import { defineConfig, type Plugin } from 'vite';

const appRoot = fileURLToPath(new URL('.', import.meta.url));

function micyouNotices(): Plugin {
  return {
    name: 'micyou-notices',
    apply: 'build',
    generateBundle() {
      for (const notice of [
        'LICENSE',
        'LICENSE-RNNoise.txt',
        'LICENSE-PureVox.txt',
        'LICENSE-AEC7.txt',
        'UPSTREAM.md',
      ]) {
        this.emitFile({
          type: 'asset',
          fileName: `licenses/micyou/${notice}`,
          source: readFileSync(path.join(appRoot, 'crates/micyou-dsp', notice)),
        });
      }
    },
  };
}

const host = process.env.TAURI_DEV_HOST;

export default defineConfig(async () => ({
  plugins: [react(), micyouNotices()],
  clearScreen: false,
  server: {
    port: 1420,
    strictPort: true,
    host: host || false,
    hmr: host ? { protocol: 'ws', host, port: 1421 } : undefined,
    watch: { ignored: ['**/src-tauri/**', '**/target/**'] },
    proxy: {
      // Browser-only preview parity: the native app calls OrcaRouter directly,
      // while Vite needs a same-origin bridge because /models does not advertise CORS.
      '/__openless_dev/orcarouter/models': {
        target: 'https://api.orcarouter.ai',
        changeOrigin: true,
        rewrite: () => '/v1/models',
      },
    },
  },
  envPrefix: ['VITE_', 'TAURI_'],
  build: {
    target: 'safari13',
    minify: !process.env.TAURI_DEBUG ? 'esbuild' : false,
    sourcemap: !!process.env.TAURI_DEBUG,
  },
}));
