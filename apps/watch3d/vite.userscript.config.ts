import { defineConfig } from 'vite';
import monkey from 'vite-plugin-monkey';

export default defineConfig({
  publicDir: false,
  build: { outDir: 'public', emptyOutDir: false, target: 'es2022' },
  plugins: [monkey({
    entry: 'userscript/index.ts',
    userscript: {
      name: 'Watch3D Bridge', namespace: 'https://cs-watch.zxilly.com/', version: '0.1.1',
      match: ['https://cs-watch.zxilly.com/*', 'http://localhost:*/*', 'http://127.0.0.1:*/*'],
      grant: ['GM_xmlhttpRequest', 'unsafeWindow'],
      connect: ['www.douyu.com', 'm.douyu.com', '*.douyucdn.cn', '*.douyucdn2.cn',
        '*.douyucdn.com', '*.douyutv.com', '*.akamaized.net', 'cstv.fragnet.net', '*'],
      noframes: true,
    },
    build: { fileName: 'watch3d-bridge.user.js' },
  })],
});
