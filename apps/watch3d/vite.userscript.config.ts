import { defineConfig } from 'vite';
import monkey from 'vite-plugin-monkey';

export default defineConfig({
  publicDir: false,
  build: { outDir: 'public', emptyOutDir: false, target: 'es2022' },
  plugins: [monkey({
    entry: 'userscript/index.ts',
    userscript: {
      name: 'Watch3D Bridge', namespace: 'https://cs-watch.zxilly.com/', version: '0.1.2',
      match: ['https://cs-watch.zxilly.com/*', 'http://localhost:*/*', 'http://127.0.0.1:*/*'],
      grant: ['GM_xmlhttpRequest', 'unsafeWindow'],
      // Tampermonkey @connect matches a bare domain AND all of its subdomains without prompting
      // (leading `*.` is NOT valid @connect syntax and causes fallback to `@connect *` prompts).
      connect: [
        'douyu.com', 'douyucdn.cn', 'douyucdn2.cn', 'douyucdn.com', 'douyutv.com',
        'akamaized.net', 'fragnet.net', 'alicdn.com', 'myqcloud.com', 'qcloudcdn.com',
        'volcvideo.com', 'bytefcdn.com', 'byteoversea.com', 'wswebcdn.com', 'cdn20.com', '*',
      ],
      noframes: true,
    },
    build: { fileName: 'watch3d-bridge.user.js' },
  })],
});
