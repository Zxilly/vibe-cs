import { act, waitFor } from '@testing-library/react';
import { describe, expect, it } from 'vitest';

import type { OutputItem, OutputPage } from '../shared/desktop/dto';
import { dataErrorMessage } from './errors';
import { invalidateOutputs, useOutputList, useRecoveryScan } from './outputs';
import { countingStub, renderDataHook } from './test/renderDataHook';

const OUTPUT: OutputItem = {
  id: 'out-1',
  output_kind: 'export',
  media_kind: 'video',
  title: 'Kael 的 1v3',
  status: 'completed',
  progress: 1,
  path: 'C:/outputs/kael-1v3.mp4',
  file_name: 'kael-1v3.mp4',
  availability: 'present',
  managed: true,
  mutable: true,
  size_bytes: 84_000_000,
  media: null,
  project_id: 'proj-1',
  project_revision: 12,
  demo_id: 'demo-a',
  error: null,
  created_at: '2026-08-15T09:00:00Z',
  updated_at: '2026-08-15T09:20:00Z',
};

const PAGE: OutputPage = {
  items: [OUTPUT],
  total: 1,
  page: 1,
  page_size: 20,
  scan_limited: false,
};

describe('useOutputList', () => {
  it('returns the page and the scan_limited flag', async () => {
    const list = countingStub(PAGE);
    const { result } = renderDataHook(() => useOutputList({ kind: 'export' }), {
      client: { listOutputs: list.call },
    });

    await waitFor(() => {
      expect(result.current.isSuccess).toBe(true);
    });
    expect(result.current.data?.scan_limited).toBe(false);
    expect(list.lastArgs()[0]).toEqual({ kind: 'export' });
  });

  it('keeps a failure readable', async () => {
    const list = countingStub(PAGE);
    list.fail(new Error('输出目录不可访问'));

    const { result } = renderDataHook(() => useOutputList({}), {
      client: { listOutputs: list.call },
    });

    await waitFor(() => {
      expect(result.current.isError).toBe(true);
    });
    expect(dataErrorMessage(result.current.error)).toBe('输出目录不可访问');
  });
});

describe('invalidateOutputs', () => {
  it('refreshes the output list and recovery scan together', async () => {
    const list = countingStub(PAGE);
    const scan = countingStub({
      staged: { files: 0, bytes: 0, scan_limited: false },
      missing: { records: 0, scan_limited: false },
    });

    const { result, queryClient } = renderDataHook(
      () => ({ outputs: useOutputList({}), scan: useRecoveryScan() }),
      { client: { listOutputs: list.call, scanRecoveryOutputs: scan.call } },
    );

    await waitFor(() => {
      expect(result.current.outputs.isSuccess).toBe(true);
      expect(result.current.scan.isSuccess).toBe(true);
    });

    await act(async () => {
      await invalidateOutputs(queryClient);
    });

    await waitFor(() => {
      expect(list.calls()).toBe(2);
      expect(scan.calls()).toBe(2);
    });
  });
});
