/*
 * `interaction` project — 交付 with a stubbed service behind it.
 *
 * What is worth holding down here, in order of how badly it would hurt to lose:
 *
 *   1. 取消 actually cancels *and* the list it was clicked in re-runs. That is
 *      the invalidation chain from the page's side; `data/taskWrites` proves it
 *      from the data side, and both are needed — the page could bind the wrong
 *      job id and the data test would still pass.
 *   2. The `?view=` switch is a real navigation, so the back button and a deep
 *      link both keep working.
 */

import { act, fireEvent, screen, waitFor, within } from '@testing-library/react';
import { describe, expect, it, vi } from 'vitest';

import type { OutputItem, OutputPage, OutputQuery } from '../../../shared/desktop/dto';
import type { ActivityFeed, ActivityItem } from '../../../shared/desktop/viewModels';
import { ActivityDrawer } from '../../../domain/task/ActivityDrawer';
import { DeliveryPage } from './DeliveryPage';
import { renderPage } from '../../../test/renderPage';
import { unavailableNativeShell } from '../../../data/nativeShell';

const RUNNING: ActivityItem = {
  id: 'recording:job-1',
  kind: 'recording',
  subtype: null,
  job_id: 'job-1',
  context_id: 'demo-1',
  project_id: null,
  subject: 'Kael_Mirage_1v3',
  status: 'running',
  stage: 'recording.stage.capturing',
  progress_percent: null,
  completed_units: 3,
  total_units: 5,
  unit: 'stages',
  error: null,
  failure: null,
  created_at: '2026-08-15T09:05:00.000Z',
  updated_at: '2026-08-15T09:09:00.000Z',
  available_actions: ['cancel', 'open_outputs'],
};

const OUTPUT: OutputItem = {
  id: 'out-1',
  output_kind: 'recording',
  media_kind: 'clip',
  title: 'Kael 1v3',
  path: 'D:\\vibe\\outputs\\Kael_Mirage_1v3.mp4',
  file_name: 'Kael_Mirage_1v3.mp4',
  status: 'completed',
  progress: 1,
  availability: 'present',
  managed: true,
  mutable: true,
  size_bytes: 186_000_000,
  media: {
    width: 1920,
    height: 1080,
    duration_seconds: 8.75,
    frame_rate: '60',
    video_codec: 'h264',
    audio_codec: 'aac',
  },
  project_id: null,
  project_revision: null,
  demo_id: 'demo-1',
  error: null,
  created_at: '2026-08-15T09:12:00.000Z',
  updated_at: '2026-08-15T09:12:00.000Z',
};

const FEED: ActivityFeed = {
  items: [RUNNING],
  total: 1,
  page: 1,
  page_size: 50,
  summary: { total: 1, active: 1, failed: 0, completed: 0, cancelled: 0 },
};

const OUTPUTS: OutputPage = {
  items: [OUTPUT],
  total: 34,
  page: 1,
  page_size: 12,
  scan_limited: false,
};

interface Stubs {
  readonly cancelled: string[];
  readonly feedCalls: () => number;
  readonly client: Record<string, unknown>;
}

function stubs(): Stubs {
  const cancelled: string[] = [];
  let feedCalls = 0;

  return {
    cancelled,
    feedCalls: () => feedCalls,
    client: {
      listActivities: () => {
        feedCalls += 1;
        return Promise.resolve(FEED);
      },
      listOutputs: () => Promise.resolve(OUTPUTS),
      storageStatus: () =>
        Promise.resolve({
          data_dir: 'D:\\vibe',
          directory_bytes: 1,
          filesystem_total_bytes: 500_000_000_000,
          filesystem_available_bytes: 218_000_000_000,
          file_count: 1,
          directory_count: 1,
          scan_complete: true,
          checked_at: '2026-08-15T09:00:00.000Z',
        }),
      cancelRecordingJob: (id: string) => {
        cancelled.push(id);
        return Promise.resolve(undefined);
      },
    },
  };
}

/** Radix opens its menu on pointer down, not on click. */
async function chooseRowAction(title: string, action: string): Promise<void> {
  fireEvent.pointerDown(await screen.findByRole('button', { name: `${title} 的更多操作` }), { button: 0, ctrlKey: false });
  fireEvent.click(await screen.findByRole('menuitem', { name: action }));
}

function renderActivity(client: Record<string, unknown>) {
  return renderPage({
    element: <ActivityDrawer open onClose={() => undefined} onUnreadChange={() => undefined} />,
    client,
  });
}

describe('成品 › 成品文件', () => {
  it('shows the latest update time for an unfinished output', async () => {
    const { client } = stubs();
    renderPage({
      element: <DeliveryPage />, route: '/delivery',
      client: { ...client, listOutputs: () => Promise.resolve({ ...OUTPUTS, items: [{
        ...OUTPUT, status: 'failed', created_at: '2026-08-15T09:12:00.000Z', updated_at: '2026-08-16T10:30:00.000Z',
      }] }) },
    });
    fireEvent.click(await screen.findByRole('button', { name: '查看 Kael 1v3 的完整路径' }));
    const drawer = await screen.findByRole('dialog', { name: 'Kael 1v3' });
    const timeLabel = within(drawer).getByText('更新时间');
    expect(timeLabel.nextElementSibling?.textContent).toContain('08-16');
    expect(timeLabel.nextElementSibling?.textContent).not.toContain('08-15');
  });

  it('keeps a pending file deletion open and preserves its failed target for retry', async () => {
    const { client } = stubs();
    let rejectDelete!: (error: Error) => void;
    const pending = new Promise<never>((_, reject) => { rejectDelete = reject; });
    const remove = vi.fn().mockReturnValueOnce(pending).mockResolvedValueOnce({
      id: OUTPUT.id, output_kind: OUTPUT.output_kind, record_deleted: true, file_deleted: true,
      file_action: 'managed_file_deleted', warning: null,
    });
    renderPage({ element: <DeliveryPage />, client: { ...client, deleteOutput: remove }, route: '/delivery' });
    await chooseRowAction('Kael 1v3', '删除文件');
    const panel = screen.getByRole('dialog', { name: '删除这个成品文件？' });
    fireEvent.click(within(panel).getByRole('button', { name: '删除文件' }));
    await waitFor(() => expect(within(panel).getByRole('button', { name: '删除文件' })).toHaveProperty('disabled', true));
    expect(within(panel).getByRole('button', { name: '取消' })).toHaveProperty('disabled', true);
    fireEvent.keyDown(panel, { key: 'Escape' });
    expect(panel.isConnected).toBe(true);
    await act(async () => rejectDelete(new Error('成品文件仍在使用')));
    expect(await within(panel).findByText('成品文件仍在使用')).toBeTruthy();
    expect(panel.textContent).toContain(OUTPUT.file_name);
    expect(within(panel).getByRole('button', { name: '取消' })).toHaveProperty('disabled', false);
    fireEvent.click(within(panel).getByRole('button', { name: '重试' }));
    await waitFor(() => expect(screen.queryByRole('dialog')).toBeNull());
    expect(remove).toHaveBeenNthCalledWith(1, 'recording', OUTPUT.id, true);
    expect(remove).toHaveBeenNthCalledWith(2, 'recording', OUTPUT.id, true);
  });

  it('returns to the preceding page after removing the last output on the final page', async () => {
    const { client } = stubs();
    let removed = false;
    const pages: number[] = [];
    const firstPage = Array.from({ length: 12 }, (_, index) => ({ ...OUTPUT, id: `first-${index}`, title: `Existing output ${index}` }));
    const lastOutput = { ...OUTPUT, id: 'last', title: 'Last output', managed: false };
    renderPage({
      element: <DeliveryPage />, route: '/delivery',
      client: {
        ...client,
        listOutputs: (query: OutputQuery) => {
          const page = query.page ?? 1;
          if (query.page_size === 12) pages.push(page);
          return Promise.resolve({ ...OUTPUTS, total: removed ? 12 : 13, page,
            items: page === 1 ? firstPage : removed ? [] : [lastOutput] });
        },
        deleteOutput: () => {
          removed = true;
          return Promise.resolve({ id: 'last', output_kind: 'recording', record_deleted: true,
            file_deleted: false, file_action: 'record_only', warning: null });
        },
      },
    });
    await screen.findByRole('heading', { name: 'Existing output 0' });
    fireEvent.click(screen.getByRole('button', { name: '下一页' }));
    await screen.findByRole('heading', { name: 'Last output' });
    await chooseRowAction('Last output', '移除记录');
    const dialog = await screen.findByRole('dialog', { name: '移除这条记录？' });
    fireEvent.click(within(dialog).getByRole('button', { name: '移除记录' }));
    await waitFor(() => expect(screen.queryByRole('dialog')).toBeNull());
    expect(await screen.findByRole('heading', { name: 'Existing output 0' })).toBeTruthy();
    expect(pages).toContain(2);
    expect(pages.at(-1)).toBe(1);
    expect(screen.queryByRole('navigation', { name: '分页' })).toBeNull();
    expect(screen.queryByText('还没有成片')).toBeNull();
  });

  it('shows failure state and error details for failed outputs instead of claiming the file was moved', async () => {
    const { client } = stubs();
    const failedOutput: OutputItem = {
      ...OUTPUT,
      id: 'out-failed',
      output_kind: 'export',
      title: 'Inferno 香蕉道推进',
      status: 'failed',
      availability: 'missing',
      size_bytes: null,
      error: '编码器在第 4 段返回 0xC0000005。',
    };
    renderPage({
      element: <DeliveryPage />, route: '/delivery',
      client: {
        ...client,
        listOutputs: () => Promise.resolve({ ...OUTPUTS, items: [failedOutput], total: 1 }),
      },
    });
    expect(await screen.findByRole('heading', { name: 'Inferno 香蕉道推进' })).toBeTruthy();
    expect(screen.getAllByText('导出失败').length).toBeGreaterThanOrEqual(1);
    expect(screen.getAllByText('编码器在第 4 段返回 0xC0000005。').length).toBeGreaterThanOrEqual(1);
    expect(screen.queryByText('文件不在原位')).toBeNull();
    fireEvent.click(screen.getByRole('button', { name: '查看详情' }));
    const drawer = await screen.findByRole('dialog', { name: 'Inferno 香蕉道推进' });
    expect(within(drawer).getByText('失败原因')).toBeTruthy();
    expect(within(drawer).getByText('编码器在第 4 段返回 0xC0000005。')).toBeTruthy();
    expect(within(drawer).queryByText('文件已不在原位，记录仍然保留。')).toBeNull();
  });

  it('offers a filter reset instead of creating a project when one output type is empty', async () => {
    const { client } = stubs();
    renderPage({
      element: <DeliveryPage />, route: '/delivery',
      client: { ...client, listOutputs: (query: OutputQuery) => Promise.resolve(
        query.availability === 'missing' ? { ...OUTPUTS, items: [], total: 0 } : OUTPUTS,
      ) },
    });
    await screen.findByRole('heading', { name: 'Kael 1v3' });
    fireEvent.click(screen.getByRole('radio', { name: '文件缺失' }));
    expect(await screen.findByText('没有缺失的文件')).toBeTruthy();
    expect(screen.queryByRole('link', { name: '新建作品' })).toBeNull();
    fireEvent.click(screen.getByRole('button', { name: '显示全部类型' }));
    expect(await screen.findByRole('heading', { name: 'Kael 1v3' })).toBeTruthy();
    expect(screen.getByRole('radio', { name: '全部' }).getAttribute('aria-checked')).toBe('true');
  });

  it('reports cleanup failure and the actual retried result', async () => {
    const { client } = stubs();
    let attempts = 0;
    renderPage({
      element: <DeliveryPage />, route: '/delivery',
      client: { ...client, cleanupMissingOutputs: () => {
        attempts += 1;
        return attempts === 1 ? Promise.reject(new Error('storage unavailable'))
          : Promise.resolve({ inspected: 8, deleted: 2, scan_limited: true });
      } },
    });
    await screen.findByRole('heading', { name: 'Kael 1v3' });
    fireEvent.click(screen.getByRole('button', { name: '清理无效记录' }));
    const alert = await screen.findByRole('alert');
    expect(alert.textContent).toContain('清理没有完成');
    fireEvent.click(within(alert).getByRole('button', { name: '重试' }));
    expect(await screen.findByText('已检查 8 条记录，移除 2 条无效记录。磁盘文件没有变化。')).toBeTruthy();
    expect(screen.getByText('本次只扫描了部分目录，仍可能有未检查的记录。')).toBeTruthy();
    expect(attempts).toBe(2);
  });

  it('prints the count and the free space the header promises', async () => {
    const { client } = stubs();
    renderPage({
      element: <DeliveryPage />, client, route: '/delivery',
      shell: {
        ...unavailableNativeShell,
        available: true,
        mediaSrc: (path) => `vibe-cs-media://localhost${path.slice(4)}`,
      },
    });

    expect(await screen.findByText(/34 个成品文件/u)).toBeTruthy();
    expect(screen.getByText(/218 GB/u)).toBeTruthy();
  });

  it('lists the produced files with their path and a way to find them', async () => {
    const { client } = stubs();
    renderPage({
      element: <DeliveryPage />, client, route: '/delivery',
      shell: {
        ...unavailableNativeShell,
        available: true,
        mediaSrc: (path) => `vibe-cs-media://localhost${path.slice(4)}`,
      },
    });

    expect(await screen.findByRole('heading', { name: 'Kael 1v3' })).toBeTruthy();
    expect(screen.getByRole('heading', { name: 'Kael 1v3' })).toBeTruthy();
    expect(screen.getByRole('button', { name: '预览 Kael 1v3' })).toBeTruthy();
    expect(screen.getByText('8.75 s · 1920×1080 · 60 fps · H264 / AAC')).toBeTruthy();
    expect(screen.getByRole('button', { name: '打开所在文件夹' })).toBeTruthy();
  });

  it('leads each row with play and its folder, keeping removal in the row menu', async () => {
    const { client } = stubs();
    const { container } = renderPage({
      element: <DeliveryPage />, client, route: '/delivery',
      shell: { ...unavailableNativeShell, available: true, mediaSrc: (path) => `vibe-cs-media://localhost${path.slice(4)}` },
    });

    await screen.findByRole('heading', { name: 'Kael 1v3' });
    const actions = container.querySelector<HTMLElement>('[data-output-actions]')!;
    expect(within(actions).queryByRole('button', { name: '删除文件' })).toBeNull();
    expect(within(actions).getByRole('button', { name: '打开所在文件夹' })).toBeTruthy();

    fireEvent.click(within(actions).getByRole('button', { name: '播放' }));
    const drawer = await screen.findByRole('dialog', { name: 'Kael 1v3' });
    expect(within(drawer).getByLabelText('成品播放 Kael 1v3').tagName).toBe('VIDEO');

    fireEvent.keyDown(drawer, { key: 'Escape' });
    await waitFor(() => expect(screen.queryByRole('dialog')).toBeNull());
    await chooseRowAction('Kael 1v3', '删除文件');
    expect(await screen.findByRole('dialog', { name: '删除这个成品文件？' })).toBeTruthy();
  });

  it('keeps 移除记录 visible and neutral on a row whose file is gone', async () => {
    const { client } = stubs();
    const { container } = renderPage({
      element: <DeliveryPage />, route: '/delivery',
      client: { ...client, listOutputs: () => Promise.resolve({ ...OUTPUTS, items: [{ ...OUTPUT, availability: 'missing' }] }) },
    });

    await screen.findByRole('heading', { name: 'Kael 1v3' });
    const actions = container.querySelector<HTMLElement>('[data-output-actions]')!;
    expect(within(actions).queryByRole('button', { name: '播放' })).toBeNull();
    expect(within(actions).queryByRole('button', { name: '打开所在文件夹' })).toBeNull();
    expect(screen.queryByRole('button', { name: 'Kael 1v3 的更多操作' })).toBeNull();
    const remove = within(actions).getByRole('button', { name: '移除记录' });
    expect(remove.className).not.toContain('text-fail');
    const row = container.querySelector<HTMLElement>('[data-output="out-1"]')!;
    expect(row.className).not.toContain('border-fail-border');
    fireEvent.click(remove);
    expect(await screen.findByRole('dialog', { name: '移除这条记录？' })).toBeTruthy();
  });

  it('exposes project link and delete inside output details and keeps details accessible for missing files', async () => {
    const { client } = stubs();
    renderPage({
      element: <DeliveryPage />, route: '/delivery',
      client: {
        ...client,
        listOutputs: () => Promise.resolve({
          ...OUTPUTS,
          items: [
            { ...OUTPUT, id: 'out-1', project_id: 'proj-42', title: 'Kael 1v3' },
            { ...OUTPUT, id: 'out-missing', title: 'Missing Clip', availability: 'missing' },
          ],
        }),
      },
    });

    await screen.findByRole('heading', { name: 'Kael 1v3' });
    fireEvent.click(screen.getByRole('button', { name: '播放' }));
    const drawer = await screen.findByRole('dialog', { name: 'Kael 1v3' });
    expect(within(drawer).getByRole('link', { name: '打开作品' }).getAttribute('href')).toContain('/projects/proj-42');
    fireEvent.click(within(drawer).getByRole('button', { name: '删除文件' }));
    expect(await screen.findByRole('dialog', { name: '删除这个成品文件？' })).toBeTruthy();
    fireEvent.click(screen.getByRole('button', { name: '取消' }));
    await waitFor(() => expect(screen.queryByRole('dialog', { name: '删除这个成品文件？' })).toBeNull());
    fireEvent.keyDown(drawer, { key: 'Escape' });
    await waitFor(() => expect(screen.queryByRole('dialog', { name: 'Kael 1v3' })).toBeNull());

    const missingRow = document.querySelector<HTMLElement>('[data-output="out-missing"]')!;
    fireEvent.click(within(missingRow).getByRole('button', { name: '查看详情' }));
    expect(await screen.findByRole('dialog', { name: 'Missing Clip' })).toBeTruthy();
  });

  it('collapses the empty media metadata column when no outputs on the page have probed metadata', async () => {
    const { client } = stubs();
    renderPage({
      element: <DeliveryPage />, route: '/delivery',
      client: {
        ...client,
        listOutputs: () => Promise.resolve({
          ...OUTPUTS,
          items: [
            { ...OUTPUT, id: 'out-unprobed', title: 'Unprobed export', media: null },
            { ...OUTPUT, id: 'out-missing', title: 'Missing output', availability: 'missing', media: null },
          ],
        }),
      },
    });

    await screen.findByRole('heading', { name: 'Unprobed export' });
    expect(screen.queryByText('时长 · 分辨率 · 帧率 · 编码')).toBeNull();
    expect(screen.getByText('记录仍在，文件已被移动或删除')).toBeTruthy();
  });

  it('uses one comparable file row and anchors the newest output', async () => {
    const { client } = stubs();
    const { container } = renderPage({
      element: <DeliveryPage />, client, route: '/delivery',
    });

    await screen.findByRole('heading', { name: 'Kael 1v3', level: 2 });
    expect(screen.getByText('文件大小')).toBeTruthy();
    expect(screen.getByText('时长 · 分辨率 · 帧率 · 编码')).toBeTruthy();
    expect(container.querySelector('[data-output-emphasized="true"]')?.getAttribute('data-output')).toBe('out-1');
  });

  it('keeps the file name in the row and opens the full path and storage details on demand', async () => {
    const { client } = stubs();
    renderPage({
      element: <DeliveryPage />,
      client: { ...client, listOutputs: () => Promise.resolve({ ...OUTPUTS, items: [{ ...OUTPUT, output_kind: 'export', path: '\\\\?\\D:\\vibe\\outputs\\Kael_Mirage_1v3.mp4' }] }) },
      route: '/delivery',
    });

    const path = await screen.findByRole('button', { name: '查看 Kael 1v3 的完整路径' });
    expect(path.getAttribute('title')).toBe('D:\\vibe\\outputs\\Kael_Mirage_1v3.mp4');
    expect(path.querySelector('[data-output-file-name]')?.textContent).toBe('Kael_Mirage_1v3.mp4');
    expect(screen.queryByText('受管文件')).toBeNull();
    expect(screen.queryByText('D:\\vibe\\outputs\\Kael_Mirage_1v3.mp4')).toBeNull();
    fireEvent.click(path);
    const details = await screen.findByRole('dialog', { name: 'Kael 1v3' });
    expect(within(details).getByText('受管文件')).toBeTruthy();
    expect(within(details).getByText('D:\\vibe\\outputs\\Kael_Mirage_1v3.mp4')).toBeTruthy();
    expect(within(details).getByRole('link', { name: '查看任务' }).getAttribute('href')).toBe('/tasks/export%3Aout-1');
  });

  it('asks before deleting a managed file, then reports what the service did', async () => {
    const { client } = stubs();
    const deleted: Array<[string, string, boolean]> = [];
    renderPage({
      element: <DeliveryPage />,
      client: {
        ...client,
        deleteOutput: (kind: string, id: string, deleteFile: boolean) => {
          deleted.push([kind, id, deleteFile]);
          return Promise.resolve({ id, output_kind: kind, record_deleted: true, file_deleted: true, file_action: 'managed_file_deleted', warning: null });
        },
      },
      route: '/delivery',
    });

    await chooseRowAction('Kael 1v3', '删除文件');
    expect(deleted).toEqual([]);
    const dialog = await screen.findByRole('dialog', { name: '删除这个成品文件？' });
    expect(dialog.textContent).toContain('不能恢复');
    expect(dialog.getAttribute('data-tone')).toBe('destructive');

    fireEvent.click(within(dialog).getByRole('button', { name: '删除文件' }));
    await waitFor(() => expect(deleted).toEqual([['recording', 'out-1', true]]));
    expect(await screen.findByText('文件已删除。')).toBeTruthy();
    await waitFor(() => expect(screen.queryByRole('dialog')).toBeNull());
  });

  it('only removes the record of an external file, and says so before and after', async () => {
    const { client } = stubs();
    const deleted: Array<[string, string, boolean]> = [];
    renderPage({
      element: <DeliveryPage />,
      client: {
        ...client,
        listOutputs: () => Promise.resolve({ ...OUTPUTS, items: [{ ...OUTPUT, managed: false }] }),
        deleteOutput: (kind: string, id: string, deleteFile: boolean) => {
          deleted.push([kind, id, deleteFile]);
          return Promise.resolve({ id, output_kind: kind, record_deleted: true, file_deleted: false, file_action: 'record_only', warning: null });
        },
      },
      route: '/delivery',
    });

    await chooseRowAction('Kael 1v3', '移除记录');
    const dialog = await screen.findByRole('dialog', { name: '移除这条记录？' });
    expect(dialog.textContent).toContain('磁盘上的文件不会被删除');
    expect(dialog.getAttribute('data-tone')).toBe('default');

    fireEvent.click(within(dialog).getByRole('button', { name: '移除记录' }));
    await waitFor(() => expect(deleted).toEqual([['recording', 'out-1', false]]));
    expect(await screen.findByText('记录已移除，磁盘上的文件没有变化。')).toBeTruthy();
  });

  it('shows which Project the list is scoped to, and lets that scope be cleared', async () => {
    const { client } = stubs();
    renderPage({
      element: <DeliveryPage />,
      client: {
        ...client,
        listProjects: () => Promise.resolve([{ id: 'p-1', name: 'Mirage 残局', revision: 3, document: { tracks: [] }, created_at: '', updated_at: '' }]),
        listOutputs: () => Promise.resolve({ ...OUTPUTS, items: [], total: 0 }),
      },
      route: '/delivery?project=p-1',
    });

    expect(await screen.findByRole('heading', { name: '「Mirage 残局」还没有成品文件' })).toBeTruthy();
    expect(screen.getByRole('link', { name: '查看全部成品文件' }).getAttribute('href')).toBe('/delivery');
    const chip = screen.getByRole('button', { name: '清除作品筛选：Mirage 残局' });
    expect(chip.textContent).toContain('作品：Mirage 残局');
    expect(screen.getByRole('link', { name: '回到作品' }).getAttribute('href')).toBe('/projects/p-1');

    fireEvent.click(chip);
    await waitFor(() => expect(screen.queryByRole('button', { name: /清除作品筛选/u })).toBeNull());
    expect(await screen.findByRole('heading', { name: '还没有成片' })).toBeTruthy();
  });
});

describe('成品 › 后台任务', () => {
  it('groups records by state and opens the existing detail body', async () => {
    const { client } = stubs();
    renderActivity(client);
    expect(await screen.findByRole('heading', { name: '进行中 · 1' })).toBeTruthy();
    fireEvent.click(screen.getByRole('button', { name: '查看详情' }));
    expect((await screen.findAllByText('recording:job-1')).length).toBeGreaterThan(0);
  });

  it('exposes all four task kinds through the unified feed contract', async () => {
    const items: ActivityItem[] = (['analysis', 'download', 'recording', 'export'] as const).map(
      (kind, index) => ({
        ...RUNNING,
        id: `${kind}:job-${String(index)}`,
        kind,
        job_id: `job-${String(index)}`,
        subject: `subject-${kind}`,
      }),
    );
    const client = {
      listActivities: () => Promise.resolve({ ...FEED, items, total: 4, summary: { ...FEED.summary, total: 4, active: 4 } }),
    };
    renderActivity(client);
    for (const label of ['分析', '下载', '录制', '导出']) {
      expect(await screen.findByText(new RegExp(`${label} · subject-`, 'u'))).toBeTruthy();
    }
  });

  it('retries a failed task from inside the drawer', async () => {
    const started: string[] = [];
    const failed: ActivityItem = {
      ...RUNNING,
      id: 'analysis:run-1',
      kind: 'analysis',
      job_id: 'run-1',
      context_id: 'demo-1',
      project_id: null,
      status: 'failed',
      error: 'parser failed',
      available_actions: ['retry_analysis'],
    };
    const client = {
      listActivities: () => Promise.resolve({
        ...FEED,
        items: [failed],
        summary: { total: 1, active: 0, failed: 1, completed: 0, cancelled: 0 },
      }),
      startAnalysisRun: (demoId: string) => {
        started.push(demoId);
        return Promise.resolve(undefined);
      },
    };
    renderActivity(client);

    expect((await screen.findByText('parser failed')).closest('[data-task-density]')?.getAttribute('data-task-density')).toBe('compact');
    expect(document.querySelector('[data-activity-focused="true"]')).toBeNull();
    fireEvent.click(await screen.findByRole('button', { name: '重试' }));
    await waitFor(() => expect(started).toEqual(['demo-1']));
  });

  it('cancels the job it was clicked in, and re-runs the list afterwards', async () => {
    const { client, cancelled, feedCalls } = stubs();
    renderActivity(client);

    const cancel = await screen.findByRole('button', { name: '取消' });
    const before = feedCalls();
    fireEvent.click(cancel);
    fireEvent.click(await screen.findByRole('button', { name: '停止录制' }));

    await waitFor(() => {
      expect(cancelled).toEqual(['job-1']);
    });
    await waitFor(() => {
      expect(feedCalls()).toBeGreaterThan(before);
    });
  });

  it('draws a progress bar only where the service sent a denominator', async () => {
    const { client } = stubs();
    renderActivity(client);

    // Recording backend reports 5 pre-publish ordinals while the drawn stage
    // bar has 6 stages including 发布; the bar aligns the denominator to 6.
    const bar = await screen.findByRole('progressbar');
    expect(bar.getAttribute('aria-valuemax')).toBe('6');
    expect(bar.getAttribute('aria-valuenow')).toBe('3');
  });
});

describe('密度 (§10.3)', () => {
  /**
   * `TASK_RECORD_COUNT` — the 「最近 50 条」 retention default — with more
   * records behind it than fit on the page. The rule being checked is
   * 「该分页的要分页且页脚印出总数（静默截断是 bug）」.
   */
  const MANY = Array.from({ length: 50 }, (_unused, index): ActivityItem => ({
    ...RUNNING,
    id: `recording:job-${String(index)}`,
    job_id: `job-${String(index)}`,
    // Only every fifth record carries a denominator; the rest have a stage and
    // no numbers, which is the artboard's other branch.
    ...(index % 5 === 0
      ? {}
      : { completed_units: null, total_units: null, unit: null, progress_percent: null }),
  }));

  const client = {
    listActivities: () =>
      Promise.resolve({
        items: MANY,
        total: 137,
        page: 1,
        page_size: 50,
        summary: { total: 137, active: 50, failed: 0, completed: 87, cancelled: 0 },
      }),
    listOutputs: () => Promise.resolve(OUTPUTS),
  };

  it('prints the real total under a paged list instead of stopping silently', async () => {
    renderActivity(client);

    expect(await screen.findByText(/共 137 条/u)).toBeTruthy();
    expect(screen.getByText(/第 1–50 条/u)).toBeTruthy();
  });

  it('draws a bar for exactly the records that have a denominator', async () => {
    renderActivity(client);

    await screen.findByRole('heading', { name: '进行中 · 50' });
    // 10 of the 50 carry `completed_units` / `total_units`; the other 40 show a
    // stage name and no graphic. This is §10.3's own count, one page larger.
    expect(screen.getAllByRole('progressbar')).toHaveLength(10);
  });

  it('scrolls the records inside their own column, never on the document', async () => {
    const { container } = renderActivity(client);

    await screen.findByRole('heading', { name: '进行中 · 50' });
    expect(document.querySelector('[data-overlay="drawer"] .overflow-y-auto')).not.toBeNull();
    expect(container.querySelector('[data-page-body]')).toBeNull();
  });
});
