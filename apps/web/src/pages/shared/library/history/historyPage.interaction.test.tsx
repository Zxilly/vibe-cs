/*
 * `interaction` project — /history, wired.
 *
 * The page's job is to turn the two reads into rows and the three writes into
 * buttons, so what is asserted is exactly that seam: which command a click
 * reaches, with which argument, and whether the list re-ran afterwards. No real
 * IPC — the client is a plain object handed to `DesktopClientProvider`.
 */

import { fireEvent, screen, waitFor, within } from '@testing-library/react';
import { describe, expect, it, vi } from 'vitest';

import type { MatchDownloadJob, MatchHistoryItem, Paginated } from '../../../../shared/desktop/dto';
import { HistoryWorkspace } from './HistoryPage';
import { renderPage } from '../../../../test/renderPage';
import { matchHistoryItem } from './test/fixtures';

function page(items: MatchHistoryItem[]): Paginated<MatchHistoryItem> {
  return { items, total: items.length, page: 1, page_size: 50 };
}

const DOWNLOADING_JOB: MatchDownloadJob = {
  id: 'dl-7',
  match_record_id: 'mh-3',
  status: 'downloading',
  downloaded_bytes: 1_024,
  total_bytes: null,
  progress: 0.2,
  demo_id: null,
  error: null,
  error_code: null,
  created_at: '2026-08-15T08:41:00.000Z',
  updated_at: '2026-08-15T08:41:00.000Z',
};

/** One available row and one already downloading, which is every button. */
function rows(): MatchHistoryItem[] {
  return [
    matchHistoryItem({
      id: 'mh-2',
      match_id: 'CSGO-available',
      map_name: 'de_ancient',
      played_at: new Date().toISOString(),
      demo_status: 'available',
      demo_id: null,
    }),
    matchHistoryItem({
      id: 'mh-3',
      match_id: 'CSGO-inflight',
      map_name: 'de_nuke',
      played_at: new Date().toISOString(),
      demo_status: 'downloading',
      demo_id: null,
    }),
  ];
}

function client(overrides: Record<string, unknown> = {}) {
  return {
    listMatchHistory: vi.fn(() => Promise.resolve(page(rows()))),
    listActiveMatchDownloadJobs: vi.fn(() => Promise.resolve([DOWNLOADING_JOB])),
    syncMatchHistory: vi.fn(() =>
      Promise.resolve({ synced: 3, created: 1, total: 42, cursor_advanced: true }),
    ),
    downloadMatchDemo: vi.fn(() => Promise.resolve(DOWNLOADING_JOB)),
    cancelMatchDownload: vi.fn(() =>
      Promise.resolve({ ...DOWNLOADING_JOB, status: 'cancelled' as const }),
    ),
    ...overrides,
  };
}

function render(stub: Record<string, unknown>) {
  return renderPage({
    element: <HistoryWorkspace />,
    client: stub,
    route: '/history',
    pattern: '/history',
  });
}

describe('the read', () => {
  it('shows the rows the service sent, with their derived state', async () => {
    render(client());

    expect(await screen.findByText('Ancient')).toBeTruthy();
    expect(screen.getByText('未下载')).toBeTruthy();
    expect(screen.getByText('下载中')).toBeTruthy();
    // The corpus total, not the number of rows drawn.
    expect(screen.getByRole('navigation', { name: '分页' }).textContent).toContain('共 2 场对局');
  });

  it('prints 上次同步 from the rows rather than from a local clock', async () => {
    render(client());

    await screen.findByText('Ancient');
    expect(screen.getByText(/上次同步/u)).toBeTruthy();
  });

  it('turns a missing Steam connection into a local recovery message', async () => {
    const error = Object.assign(
      new Error('external dependency is unavailable: Steam match history is not configured; open Settings to connect an account'),
      { code: 'dependency_unavailable', status: 503 },
    );
    render(client({ listMatchHistory: vi.fn(() => Promise.reject(error)) }));

    const notice = await screen.findByRole('alert');
    expect(notice.textContent).toContain('还没有配置 Steam 比赛历史');
    expect(notice.textContent).not.toContain('external dependency');
    expect(within(notice).getByRole('button', { name: '打开 Steam 设置' })).toBeTruthy();
    expect(screen.queryByText('还没有可显示的对局')).toBeNull();
    expect(screen.queryByText('全部 0')).toBeNull();
  });
});

describe('下载', () => {
  it('selects only downloadable matches and clears them with the same select-all control', async () => {
    const items = [...rows(),
      matchHistoryItem({ id: 'imported', map_name: 'de_mirage', demo_status: 'downloaded', demo_id: 'demo-1' }),
      matchHistoryItem({ id: 'expired', map_name: 'de_anubis', demo_status: 'available', demo_id: null, played_at: '2020-01-01T00:00:00Z' }),
    ];
    const stub = client({ listMatchHistory: vi.fn(() => Promise.resolve(page(items))) });
    render(stub);
    await screen.findByText('Ancient');
    for (const map of ['Nuke', 'Mirage', 'Anubis']) {
      const checkbox = screen.getByRole('checkbox', { name: new RegExp(map, 'u') });
      expect(checkbox).toHaveProperty('disabled', true);
      fireEvent.click(checkbox);
    }
    expect(screen.queryByText(/已选 \d+ 场/u)).toBeNull();
    const selectAll = screen.getByRole('checkbox', { name: '全选本页' });
    fireEvent.click(selectAll);
    expect(selectAll.getAttribute('aria-checked')).toBe('true');
    expect(screen.getByText('已选 1 场')).toBeTruthy();
    fireEvent.click(selectAll);
    expect(selectAll.getAttribute('aria-checked')).toBe('false');
    expect(screen.queryByText('已选 1 场')).toBeNull();
    fireEvent.click(selectAll);
    fireEvent.click(screen.getByRole('button', { name: '下载选中的 1 场' }));
    await waitFor(() => expect(stub.downloadMatchDemo).toHaveBeenCalledExactlyOnceWith('CSGO-available'));
  });

  it('drops a selected match from the batch when refreshed data makes it unavailable', async () => {
    let items = [rows()[0]!];
    const stub = client({ listMatchHistory: vi.fn(() => Promise.resolve(page(items))) });
    render(stub);
    await screen.findByText('Ancient');
    fireEvent.click(screen.getByRole('checkbox', { name: /Ancient/u }));
    expect(screen.getByText('已选 1 场')).toBeTruthy();
    items = [{ ...items[0]!, demo_status: 'downloaded', demo_id: 'demo-new' }];
    fireEvent.click(screen.getByRole('button', { name: '同步最近比赛' }));
    await waitFor(() => expect(screen.queryByText('已选 1 场')).toBeNull());
    expect(screen.getByRole('checkbox', { name: '全选本页' })).toHaveProperty('disabled', true);
    expect(stub.downloadMatchDemo).not.toHaveBeenCalled();
  });

  it('swaps pagination with the selection bar and clears selection when navigating pages', async () => {
    const stub = client({ listMatchHistory: vi.fn((pageNumber: number) => Promise.resolve({
      items: pageNumber === 1 ? [rows()[0]] : [matchHistoryItem({
        id: 'mh-second', match_id: 'second', map_name: 'de_mirage',
        played_at: new Date().toISOString(), demo_status: 'available', demo_id: null,
      })],
      total: 51, page: pageNumber, page_size: 50,
    })) });
    render(stub);
    fireEvent.click(await screen.findByRole('checkbox', { name: /Ancient/u }));
    expect(screen.getByText('已选 1 场')).toBeTruthy();
    expect(screen.queryByRole('button', { name: '下一页' })).toBeNull();
    fireEvent.click(screen.getByRole('button', { name: '取消选择' }));
    expect(screen.queryByText('已选 1 场')).toBeNull();
    fireEvent.click(screen.getByRole('button', { name: '下一页' }));
    await screen.findByText('Mirage');
    expect(screen.queryByText('已选 1 场')).toBeNull();
    expect(stub.downloadMatchDemo).not.toHaveBeenCalled();
  });

  it('sends the match id and re-reads the list afterwards', async () => {
    const stub = client();
    render(stub);

    await screen.findByText('Ancient');
    const before = stub.listMatchHistory.mock.calls.length;

    fireEvent.click(screen.getByRole('button', { name: '下载' }));

    await waitFor(() => {
      expect(stub.downloadMatchDemo).toHaveBeenCalledWith('CSGO-available');
    });
    // The row moves to 下载中 only because the list was invalidated.
    await waitFor(() => {
      expect(stub.listMatchHistory.mock.calls.length).toBeGreaterThan(before);
    });
  });

  it('leaves a batch the user is still assembling alone', async () => {
    const stub = client();
    render(stub);

    await screen.findByText('Ancient');
    fireEvent.click(screen.getByRole('checkbox', { name: /Ancient/u }));
    expect(await screen.findByText('已选 1 场')).toBeTruthy();

    fireEvent.click(screen.getByRole('button', { name: '下载' }));

    await waitFor(() => {
      expect(stub.downloadMatchDemo).toHaveBeenCalled();
    });
    // The selection bar is still there: one row's action is not the batch.
    expect(screen.getByText('已选 1 场')).toBeTruthy();
  });

  it('cancels with the job id belonging to the row, not with the row id', async () => {
    const stub = client();
    render(stub);

    await screen.findByText('Nuke');
    fireEvent.click(screen.getByRole('button', { name: '取消' }));

    await waitFor(() => {
      expect(stub.cancelMatchDownload).toHaveBeenCalledWith('dl-7');
    });
  });

  it('keeps cancellation unavailable until its download job is known', async () => {
    let resolveJobs!: (jobs: MatchDownloadJob[]) => void;
    const pendingJobs = new Promise<MatchDownloadJob[]>((resolve) => { resolveJobs = resolve; });
    const stub = client({ listActiveMatchDownloadJobs: vi.fn(() => pendingJobs) });
    render(stub);

    await screen.findByText('Nuke');
    const cancel = screen.getByRole('button', { name: '取消' });
    expect(cancel).toHaveProperty('disabled', true);
    expect(document.body.textContent).toContain('正在读取下载任务');
    fireEvent.click(cancel);
    expect(stub.cancelMatchDownload).not.toHaveBeenCalled();

    resolveJobs([DOWNLOADING_JOB]);
    await waitFor(() => expect(screen.getByRole('button', { name: '取消' })).toHaveProperty('disabled', false));
    fireEvent.click(screen.getByRole('button', { name: '取消' }));
    await waitFor(() => expect(stub.cancelMatchDownload).toHaveBeenCalledExactlyOnceWith('dl-7'));
  });
});

describe('同步最近比赛', () => {
  it('calls the sync command and re-reads the list', async () => {
    const stub = client();
    render(stub);

    await screen.findByText('Ancient');
    const before = stub.listMatchHistory.mock.calls.length;

    fireEvent.click(screen.getByRole('button', { name: /同步最近比赛/u }));

    await waitFor(() => {
      expect(stub.syncMatchHistory).toHaveBeenCalled();
    });
    await waitFor(() => {
      expect(stub.listMatchHistory.mock.calls.length).toBeGreaterThan(before);
    });
  });

  it('reports a failure in place, with a way to check the credentials', async () => {
    const stub = client({
      syncMatchHistory: vi.fn(() => Promise.reject(new Error('Steam 凭据已过期'))),
    });
    render(stub);

    await screen.findByText('Ancient');
    fireEvent.click(screen.getByRole('button', { name: /同步最近比赛/u }));

    const notice = await screen.findByRole('alert');
    expect(within(notice).getByText(/Steam 凭据已过期/u)).toBeTruthy();
    expect(within(notice).getByRole('button', { name: '去设置检查 Steam 连接' })).toBeTruthy();
  });

  it('aggregates partial batch download failures without swallowing earlier errors and lets the user retry failed rows', async () => {
    const downloadMatchDemo = vi.fn()
      .mockRejectedValueOnce(new Error('回放节点超时'))
      .mockResolvedValueOnce({ id: 'job-2' })
      .mockResolvedValueOnce({ id: 'job-1-retry' });
    const stub = client({
      listMatchHistory: vi.fn(() => Promise.resolve(page([
        matchHistoryItem({
          id: 'mh-a',
          match_id: 'CSGO-a',
          map_name: 'de_ancient',
          played_at: new Date().toISOString(),
          demo_status: 'available',
          demo_id: null,
        }),
        matchHistoryItem({
          id: 'mh-b',
          match_id: 'CSGO-b',
          map_name: 'de_mirage',
          played_at: new Date().toISOString(),
          demo_status: 'available',
          demo_id: null,
        }),
      ]))),
      downloadMatchDemo,
    });
    render(stub);

    await screen.findByText('Ancient');
    fireEvent.click(screen.getByRole('checkbox', { name: /Ancient/u }));
    fireEvent.click(screen.getByRole('checkbox', { name: /Mirage/u }));
    fireEvent.click(screen.getByRole('button', { name: '下载选中的 2 场' }));

    const alert = await screen.findByRole('alert');
    expect(within(alert).getByText(/回放节点超时/u)).toBeTruthy();
    fireEvent.click(within(alert).getByRole('button', { name: '重试失败项' }));
    await waitFor(() => expect(downloadMatchDemo).toHaveBeenCalledTimes(3));
  });
});
