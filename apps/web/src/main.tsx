// Establish Tailwind's cascade order before routes load component styles.
import './design/theme.css';
import { i18n } from '@lingui/core';
import { I18nProvider } from '@lingui/react';
import { QueryClientProvider } from '@tanstack/react-query';
import { StrictMode } from 'react';
import { createRoot } from 'react-dom/client';
import { RouterProvider } from 'react-router-dom';

import { activateBootPreferences, missingRootError } from './app/boot';
import { queryClient } from './data/queryClient';
import { createAppRouter } from './routes';
import { commands } from './shared/desktop/client';

// Activate the source locale as the boot fallback. Once the desktop bridge is
// ready, the persisted locale is loaded below before React produces its first
// paint, so the window never flashes the wrong language.
i18n.loadAndActivate({ locale: 'zh-CN', messages: {} });

// Running in a plain browser, `invoke()` has no host and every screen renders
// its 「无法连接到本地服务」 card. Tauri's own `mockIPC` answers those calls from
// `dev/mockBackend.ts` instead, so `pnpm dev` is a usable place to look at the
// UI. It is a no-op under `pnpm desktop:dev` (the real bridge is already
// installed) and `import.meta.env.DEV` keeps the module out of `vite build`.
if (import.meta.env.DEV) {
  const { installMockBridge } = await import('./dev/mockBridge');
  await installMockBridge();
}

await activateBootPreferences(() => commands.getConfig(AbortSignal.timeout(2_000)));

const root = document.getElementById('root');

if (!root) {
  throw missingRootError();
}

createRoot(root).render(
  <StrictMode>
    <I18nProvider i18n={i18n}>
      <QueryClientProvider client={queryClient}>
        <RouterProvider router={createAppRouter()} />
      </QueryClientProvider>
    </I18nProvider>
  </StrictMode>,
);
