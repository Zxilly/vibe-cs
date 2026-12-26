import { defineConfig } from '@lingui/cli';

const config: ReturnType<typeof defineConfig> = defineConfig({
  sourceLocale: 'zh-CN',
  locales: ['zh-CN', 'en-US'],
  catalogs: [
    { path: '<rootDir>/src/locales/{locale}/app', include: ['src'], exclude: ['src/locales/**'] },
    // The userscript loads on ordinary browsing pages. Keep the React UI's
    // catalog out of it, just like the renderer and its dependencies.
    { path: '<rootDir>/src/locales/{locale}/panel', include: ['userscript'] },
  ],
});

export default config;
