import { useMutation } from '@tanstack/react-query';
import { QueryClientProvider } from '@tanstack/react-query';
import { act, renderHook, waitFor } from '@testing-library/react';
import type { ReactNode } from 'react';
import { afterEach, describe, expect, it, vi } from 'vitest';

import { toast, Toaster } from '../design/feedback';
import { renderInteractive } from '../test/render';
import { createQueryClient } from './queryClient';

afterEach(() => {
  toast.clear();
});

describe('createQueryClient MutationCache fallback', () => {
  it('raises an error toast when a mutation fails without an onError handler', async () => {
    const client = createQueryClient();
    const { findByText } = renderInteractive(<Toaster />);
    const { result } = renderHook(
      () =>
        useMutation({
          mutationFn: async () => {
            throw new Error('磁盘写入失败');
          },
        }),
      {
        wrapper: ({ children }: { children: ReactNode }) => (
          <QueryClientProvider client={client}>{children}</QueryClientProvider>
        ),
      },
    );

    act(() => {
      result.current.mutate();
    });

    expect(await findByText('磁盘写入失败')).toBeTruthy();
  });

  it('skips the fallback toast when the mutation supplies its own onError handler', async () => {
    const client = createQueryClient();
    const onError = vi.fn();
    const { queryByText } = renderInteractive(<Toaster />);
    const { result } = renderHook(
      () =>
        useMutation({
          mutationFn: async () => {
            throw new Error('自定义处理');
          },
          onError,
        }),
      {
        wrapper: ({ children }: { children: ReactNode }) => (
          <QueryClientProvider client={client}>{children}</QueryClientProvider>
        ),
      },
    );

    act(() => {
      result.current.mutate();
    });

    await waitFor(() => expect(onError).toHaveBeenCalledTimes(1));
    expect(queryByText('自定义处理')).toBeNull();
  });

  it('skips the fallback toast when meta.suppressErrorToast is true', async () => {
    const client = createQueryClient();
    const { queryByText } = renderInteractive(<Toaster />);
    const { result } = renderHook(
      () =>
        useMutation({
          mutationFn: async () => {
            throw new Error('静默错误');
          },
          meta: { suppressErrorToast: true },
        }),
      {
        wrapper: ({ children }: { children: ReactNode }) => (
          <QueryClientProvider client={client}>{children}</QueryClientProvider>
        ),
      },
    );

    act(() => {
      result.current.mutate();
    });

    await waitFor(() => expect(result.current.isError).toBe(true));
    expect(queryByText('静默错误')).toBeNull();
  });
});
