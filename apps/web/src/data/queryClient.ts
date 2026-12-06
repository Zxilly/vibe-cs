import { t } from '@lingui/core/macro';
import { MutationCache, QueryClient } from '@tanstack/react-query';

import { toast } from '../design/feedback';
import { dataErrorMessage } from './errors';

/**
 * Desktop defaults differ from the browser defaults TanStack ships with:
 *
 * - `refetchOnWindowFocus: false` — a desktop window is focused and blurred
 *   constantly; the default would fire IPC round-trips the user never asked for.
 * - `retry: false` — Tauri IPC failures are deterministic (service not started,
 *   path missing). Retrying only delays showing the error. Individual queries
 *   may opt back in.
 * - `staleTime: 30_000` — local data changes through explicit user actions, so
 *   aggressive freshness buys nothing.
 * - `throwOnError: false` — errors render in place as a Notice; we do not want
 *   an ErrorBoundary to swallow the whole route.
 * - `MutationCache.onError` — safety net against silent mutation failures when
 *   neither a mutation-level `onError` nor `meta.suppressErrorToast` is set.
 */
export function createQueryClient(): QueryClient {
  return new QueryClient({
    mutationCache: new MutationCache({
      onError: (error, _variables, _onMutateResult, mutation) => {
        if (mutation.options.onError !== undefined) return;
        if (mutation.meta?.['suppressErrorToast'] === true) return;
        toast.error(dataErrorMessage(error) ?? t`操作未能完成`);
      },
    }),
    defaultOptions: {
      queries: {
        refetchOnWindowFocus: false,
        retry: false,
        staleTime: 30_000,
        throwOnError: false,
      },
    },
  });
}

export const queryClient = createQueryClient();
