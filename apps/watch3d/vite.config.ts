import { defineConfig } from 'vite';
import { lingui } from '@lingui/vite-plugin';
import react from '@vitejs/plugin-react';
import tailwindcss from '@tailwindcss/vite';
import { localRigs } from './scripts/local-rigs.ts';

export default defineConfig({
  plugins: [react(), lingui({ macroTransform: true }), tailwindcss(), localRigs()],
  resolve: {
    // Unify all `three` imports (including addons like GLTFLoader/OrbitControls) onto `three/webgpu`
    // so there is only one Three.js instance and no duplicate bundle.
    alias: [{ find: /^three$/, replacement: 'three/webgpu' }],
  },
  server: {
    port: 5178,
    strictPort: false,
  },
  build: {
    outDir: 'dist',
    sourcemap: false,
    target: 'es2022',
    chunkSizeWarningLimit: 1100,
    rolldownOptions: {
      output: {
        codeSplitting: {
          groups: [
            { name: 'three-engine', test: /node_modules[\\/]three[\\/]/, priority: 20 },
            { name: 'media-mpegts', test: /node_modules[\\/]mpegts\.js[\\/]/, priority: 15 },
            { name: 'media-hls', test: /node_modules[\\/]hls\.js[\\/]/, priority: 15 },
            { name: 'react-vendor', test: /node_modules[\\/](react|react-dom|scheduler|zustand|lucide-react)[\\/]/, priority: 10 },
          ],
        },
      },
    },
  },
});
