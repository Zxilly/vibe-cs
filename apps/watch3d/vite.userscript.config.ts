import { defineConfig } from 'vite';
import { lingui } from '@lingui/vite-plugin';
import monkey from 'vite-plugin-monkey';
import { platformHosts } from './src/player/platform.ts';
import { BRIDGE_LATEST_VERSION } from './src/types/bridge.ts';

export default defineConfig({
  publicDir: false,
  build: { outDir: 'public', emptyOutDir: false, target: 'es2022' },
  plugins: [lingui({ macroTransform: true }), monkey({
    entry: 'userscript/index.ts',
    userscript: {
      name: 'Watch3D Bridge', namespace: 'https://cs-watch.zxilly.com/', version: BRIDGE_LATEST_VERSION,
      match: [
        'https://cs-watch.zxilly.com/*', 'http://localhost:*/*', 'http://127.0.0.1:*/*',
        ...platformHosts.map(host => 'https://' + host + '/*'),
        'https://player.twitch.tv/?*', 'https://player.bilibili.com/player.html?*',
      ],
      'run-at': 'document-end',
      grant: ['GM_xmlhttpRequest', 'unsafeWindow'],
      // Tampermonkey @connect matches a bare domain AND all of its subdomains without prompting
      // (leading `*.` is NOT valid @connect syntax and causes fallback to `@connect *` prompts).
      connect: [
        'douyu.com', 'douyucdn.cn', 'douyucdn2.cn', 'douyucdn.com', 'douyutv.com', 'api.live.bilibili.com',
        'akamaized.net', 'fragnet.net', 'alicdn.com', 'myqcloud.com', 'qcloudcdn.com',
        'volcvideo.com', 'bytefcdn.com', 'byteoversea.com', 'wswebcdn.com', 'cdn20.com', '*',
      ],
    },
    build: { fileName: 'watch3d-bridge.user.js' },
  })],
});
