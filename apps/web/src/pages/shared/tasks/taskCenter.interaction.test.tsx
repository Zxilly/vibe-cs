import { fireEvent, screen, waitFor } from '@testing-library/react';
import { afterEach, describe, expect, it, vi } from 'vitest';

import { stubMatchMedia, type MatchMediaStub } from '../../../design/layout/collapse.testing';
import type { ActivityQuery } from '../../../shared/desktop/dto';
import type { ActivityFeed, ActivityItem } from '../../../shared/desktop/viewModels';
import { renderPage } from '../../../test/renderPage';
import { TaskCenterPage } from './TaskCenterPage';

function task(page = 1): ActivityItem {
  return {
    id: `recording:job-${page}`, kind: 'recording', subtype: null, job_id: `job-${page}`,
    context_id: 'project-1', project_id: null, subject: `录制片段 ${page}`, status: 'running', stage: 'recording.stage.capturing',
    progress_percent: null, completed_units: 3, total_units: 5, unit: 'stages', error: null, failure: null,
    created_at: '2026-09-12T08:00:00Z', updated_at: '2026-09-12T08:01:00Z', available_actions: [],
  };
}

const EXPORTED: ActivityItem = {
  id: 'export:job-9', kind: 'export', subtype: 'project', job_id: 'job-9',
  context_id: 'project-1', project_id: null, subject: '八月集锦 · r3', status: 'completed', stage: null,
  progress_percent: 100, completed_units: null, total_units: null, unit: null, error: null, failure: null,
  created_at: '2026-09-12T08:00:00Z', updated_at: '2026-09-12T08:17:00Z', available_actions: ['open_outputs'],
};

function feedOf(items: ActivityItem[]): ActivityFeed {
  return {
    items, total: items.length, page: 1, page_size: 20,
    summary: { total: items.length, active: 0, failed: 0, completed: items.length, cancelled: 0 },
  };
}

let media: MatchMediaStub | null = null;

afterEach(() => {
  media?.restore();
  media = null;
});

describe('shared task center', () => {
  it('opens on the state filter named in the address and writes changes back to it', async () => {
    const listActivities = vi.fn((_query: ActivityQuery): Promise<ActivityFeed> => Promise.resolve(feedOf([EXPORTED])));
    renderPage({ route: '/tasks?state=failed', element: <TaskCenterPage />, client: { listActivities } });

    await waitFor(() => {
      expect(listActivities.mock.calls.some(([query]) => query.state === 'failed')).toBe(true);
    });
    expect(screen.getByRole('radio', { name: '失败' }).getAttribute('aria-checked')).toBe('true');

    fireEvent.click(screen.getByRole('radio', { name: '全部' }));
    await waitFor(() => {
      expect(listActivities.mock.calls.at(-1)?.[0].state).toBeUndefined();
    });
    expect(screen.getByRole('radio', { name: '全部' }).getAttribute('aria-checked')).toBe('true');
  });

  it('re-runs a failed recording from the Project that owns it, not from the works list', async () => {
    const failedRecording: ActivityItem = {
      ...task(), id: 'recording:job-7', job_id: 'job-7', context_id: 'demo-1', project_id: 'project-7',
      subject: '录制失败的片段', status: 'failed', available_actions: ['retry_recording'],
    };
    const listActivities = vi.fn((_query: ActivityQuery): Promise<ActivityFeed> => Promise.resolve(feedOf([failedRecording])));
    renderPage({ route: '/tasks?state=failed', element: <TaskCenterPage />, client: { listActivities } });

    expect((await screen.findAllByRole('button', { name: '在作品中重新录制' })).length).toBeGreaterThan(0);
    const owner = screen.getAllByRole('link', { name: '打开作品' });
    expect(owner.length).toBeGreaterThan(0);
    expect(owner.every((link) => link.getAttribute('href') === '/projects/project-7')).toBe(true);
  });

  it('sends a recording no Project owns to its task detail page instead of an unrelated list or duplicate self-link', async () => {
    const unbound: ActivityItem = {
      ...task(), id: 'recording:job-8', job_id: 'job-8', context_id: 'demo-1', project_id: null,
      subject: '无归属的录制', status: 'failed', available_actions: ['retry_recording'],
    };
    const listActivities = vi.fn((_query: ActivityQuery): Promise<ActivityFeed> => Promise.resolve(feedOf([unbound])));
    renderPage({ route: '/tasks?state=failed', element: <TaskCenterPage />, client: { listActivities } });

    const detailLink = await screen.findByRole('link', { name: '打开任务页' });
    expect(detailLink.getAttribute('href')).toBe('/tasks/recording%3Ajob-8');
    expect(screen.queryByRole('button', { name: '查看阶段日志' })).toBeNull();
    expect(screen.queryByRole('button', { name: '在作品中重新录制' })).toBeNull();
    expect(screen.queryByRole('link', { name: '打开作品' })).toBeNull();
  });

  it('renders only one pagination summary footer and supports clearing and dismissing terminal tasks', async () => {
    const failedDownload: ActivityItem = {
      ...task(), id: 'download:job-9', kind: 'download', job_id: 'job-9', context_id: 'match-9',
      project_id: null, subject: 'Dust II', status: 'failed', available_actions: ['retry_download'],
    };
    const listActivities = vi.fn((_query: ActivityQuery): Promise<ActivityFeed> =>
      Promise.resolve(feedOf([failedDownload, EXPORTED])));
    const dismissActivity = vi.fn(() => Promise.resolve());
    const clearActivities = vi.fn(() => Promise.resolve({ cleared: 2 }));
    renderPage({
      route: '/tasks',
      element: <TaskCenterPage />,
      client: { listActivities, dismissActivity, clearActivities },
    });

    await screen.findByRole('heading', { name: '下载 · Dust II', level: 3 });
    expect(screen.getAllByText(/共 2 条 · 第 1–2 条/u)).toHaveLength(1);
    // Focused row already shown in side detail omits duplicate 查看详情.
    expect(screen.getAllByRole('button', { name: '查看详情' })).toHaveLength(1);

    fireEvent.click(screen.getByRole('button', { name: '清空记录' }));
    await waitFor(() => expect(clearActivities).toHaveBeenCalledWith(undefined));

    fireEvent.click(screen.getAllByRole('button', { name: '移除' })[0]!);
    await waitFor(() => expect(dismissActivity).toHaveBeenCalledWith('download', 'job-9'));
  });

  it('scopes a Demo link to the analysis runs of that Demo, says so, and leads back to every task', async () => {
    const failedAnalysis: ActivityItem = {
      id: 'analysis:run-3', kind: 'analysis', subtype: null, job_id: 'run-3', context_id: 'demo-x', project_id: null,
      subject: 'FACEIT 排位 · Nuke', status: 'failed', stage: 'failed', progress_percent: null, completed_units: null,
      total_units: null, unit: null, error: '解析器读到损坏的数据包', failure: null,
      created_at: '2026-09-12T08:00:00Z', updated_at: '2026-09-12T08:01:00Z', available_actions: ['retry_analysis', 'open_library'],
    };
    const listActivities = vi.fn((query: ActivityQuery): Promise<ActivityFeed> =>
      Promise.resolve(feedOf(query.search === 'demo-x' ? [failedAnalysis] : [EXPORTED, failedAnalysis])));
    const getDemo = vi.fn(() => Promise.resolve({ id: 'demo-x', display_name: 'FACEIT 排位 · Nuke' }));
    renderPage({ route: '/tasks?demo=demo-x', element: <TaskCenterPage />, client: { listActivities, getDemo } });

    expect(await screen.findByText('只显示「FACEIT 排位 · Nuke」的分析任务。')).toBeTruthy();
    expect(listActivities.mock.calls.every(([query]) => query.kind === 'analysis' && query.search === 'demo-x')).toBe(true);
    expect(screen.queryByRole('heading', { name: /八月集锦/u })).toBeNull();
    expect(screen.getAllByText('解析器读到损坏的数据包').length).toBeGreaterThan(0);

    fireEvent.click(screen.getByRole('button', { name: '查看全部任务' }));
    await screen.findByRole('heading', { name: /八月集锦/u });
    const last = listActivities.mock.calls.at(-1)?.[0];
    expect(last?.kind).toBeUndefined();
    expect(last?.search).toBeUndefined();
    expect(screen.queryByText(/只显示/u)).toBeNull();
  });

  it('says a Demo has no task record instead of falling back to unrelated failures', async () => {
    const listActivities = vi.fn((query: ActivityQuery): Promise<ActivityFeed> =>
      Promise.resolve(feedOf(query.search === undefined ? [EXPORTED] : [])));
    const getDemo = vi.fn(() => Promise.resolve({ id: 'demo-y', display_name: 'Premier · Dust II' }));
    renderPage({ route: '/tasks?demo=demo-y', element: <TaskCenterPage />, client: { listActivities, getDemo } });

    expect(await screen.findByText('这个 Demo 还没有分析任务')).toBeTruthy();
    expect(screen.queryByText('还没有后台任务')).toBeNull();
    expect(screen.queryByRole('heading', { name: /八月集锦/u })).toBeNull();
    expect(screen.getAllByRole('button', { name: '查看全部任务' }).length).toBe(2);
  });

  it('reads an unknown state filter as 全部', async () => {
    const listActivities = vi.fn((_query: ActivityQuery): Promise<ActivityFeed> => Promise.resolve(feedOf([EXPORTED])));
    renderPage({ route: '/tasks?state=bogus', element: <TaskCenterPage />, client: { listActivities } });

    await screen.findByRole('heading', { name: /八月集锦/u });
    expect(listActivities.mock.calls.every(([query]) => query.state === undefined)).toBe(true);
  });

  it('retries the current page after a read failure instead of treating it as an empty result', async () => {
    let fail = false;
    const listActivities = vi.fn((query: ActivityQuery): Promise<ActivityFeed> => fail
      ? Promise.reject(new Error('task feed unavailable'))
      : Promise.resolve({ ...feedOf([task(query.page)]), total: 21, page: query.page ?? 1 }));
    renderPage({ route: '/tasks', element: <TaskCenterPage />, client: { listActivities } });
    await screen.findByRole('heading', { name: /录制片段 1/u });
    fireEvent.click(screen.getByRole('button', { name: '下一页' }));
    await screen.findByRole('heading', { name: /录制片段 2/u });
    fail = true;
    fireEvent.click(screen.getByRole('button', { name: '刷新' }));
    expect(await screen.findByText('task feed unavailable')).toBeTruthy();
    fail = false;
    fireEvent.click(screen.getByRole('button', { name: '重新加载' }));
    await screen.findByRole('heading', { name: /录制片段 2/u });
    expect(listActivities.mock.calls.at(-1)?.[0]).toMatchObject({ page: 2 });
  });

  it('returns to a valid page when completion empties the last filtered page', async () => {
    let completed = false;
    const listActivities = vi.fn((query: ActivityQuery): Promise<ActivityFeed> => Promise.resolve({
      items: completed && query.page === 2 ? [] : [task(query.page)], total: completed ? 20 : 21,
      page: query.page ?? 1, page_size: 20,
      summary: { total: 21, active: completed ? 20 : 21, failed: 0, completed: completed ? 1 : 0, cancelled: 0 },
    }));
    renderPage({ route: '/tasks', element: <TaskCenterPage />, client: { listActivities } });
    fireEvent.click(screen.getByRole('radio', { name: '进行中' }));
    await screen.findByRole('heading', { name: /录制片段 1/u });
    fireEvent.click(screen.getByRole('button', { name: '下一页' }));
    await screen.findByRole('heading', { name: /录制片段 2/u });
    completed = true;
    fireEvent.click(screen.getByRole('button', { name: '刷新' }));
    await waitFor(() => expect(listActivities.mock.calls.at(-1)?.[0]).toMatchObject({ page: 1, state: 'active' }));
    expect(await screen.findByRole('heading', { name: /录制片段 1/u })).toBeTruthy();
    expect(screen.queryByText('没有进行中的任务')).toBeNull();
  });

  it('requests filtered pages from the task feed and resets pagination when the filter changes', async () => {
    const listActivities = vi.fn((query: ActivityQuery): Promise<ActivityFeed> => Promise.resolve({
      items: [task(query.page)], total: 41, page: query.page ?? 1, page_size: 20,
      summary: { total: 41, active: 40, failed: 1, completed: 0, cancelled: 0 },
    }));
    renderPage({ route: '/tasks', element: <TaskCenterPage />, client: { listActivities } });
    await screen.findByRole('heading', { name: /录制片段 1/ });
    fireEvent.click(screen.getByRole('button', { name: '下一页' }));
    await waitFor(() => expect(listActivities.mock.calls.at(-1)?.[0]).toMatchObject({ page: 2, page_size: 20 }));
    fireEvent.click(screen.getByRole('radio', { name: '失败' }));
    await waitFor(() => expect(listActivities.mock.calls.at(-1)?.[0]).toMatchObject({ page: 1, state: 'failed' }));
  });

  it('opens the selected task detail and does not invent unsupported task actions', async () => {
    renderPage({ route: '/tasks', element: <TaskCenterPage />, client: {
      listActivities: () => Promise.resolve({
        items: [task()], total: 1, page: 1, page_size: 20,
        summary: { total: 1, active: 1, failed: 0, completed: 0, cancelled: 0 },
      }),
    } });
    fireEvent.click(await screen.findByRole('button', { name: '查看详情' }));
    expect(await screen.findByRole('complementary', { name: '任务详情' })).toBeTruthy();
    expect(screen.queryByRole('button', { name: '取消任务' })).toBeNull();
  });

  it('names the filter in the empty state and offers the way back to 全部', async () => {
    const listActivities = vi.fn((query: ActivityQuery): Promise<ActivityFeed> =>
      Promise.resolve(query.state === 'cancelled' ? feedOf([]) : feedOf([task()])));
    renderPage({ route: '/tasks', element: <TaskCenterPage />, client: { listActivities } });
    await screen.findByRole('heading', { name: /录制片段 1/ });

    fireEvent.click(screen.getByRole('radio', { name: '已取消' }));
    expect(await screen.findByRole('heading', { name: '没有已取消的任务' })).toBeTruthy();
    expect(screen.queryByText('还没有后台任务')).toBeNull();

    fireEvent.click(screen.getByRole('button', { name: '查看全部' }));
    expect(await screen.findByRole('heading', { name: /录制片段 1/ })).toBeTruthy();
    expect(listActivities.mock.calls.at(-1)?.[0]).not.toHaveProperty('state');
  });

  it('opens the detail as an overlay below the fold, where there is no room beside the list', async () => {
    media = stubMatchMedia(true);
    renderPage({ route: '/tasks', element: <TaskCenterPage />, client: {
      listActivities: () => Promise.resolve(feedOf([task()])),
    } });
    await screen.findByRole('heading', { name: /录制片段 1/ });
    expect(screen.queryByRole('dialog')).toBeNull();
    expect(screen.queryByText('打开任务详情')).toBeNull();

    fireEvent.click(screen.getByRole('button', { name: '查看详情' }));
    const overlay = await screen.findByRole('dialog', { name: '任务详情' });
    expect(overlay.textContent).toContain('录制片段 1');
  });

  it('links a finished export to 成品文件, because the record offers open_outputs', async () => {
    renderPage({ route: '/tasks', element: <TaskCenterPage />, client: {
      listActivities: () => Promise.resolve(feedOf([EXPORTED])),
      getExportJob: () => Promise.resolve({
        kind: 'project',
        job: {
          id: 'job-9', project_id: 'project-1', project_revision: 3, range_start_seconds: 0, range_end_seconds: 10,
          status: 'completed', progress: 1, output_path: 'C:\\exports\\august.mp4', error: null, error_code: null,
          created_at: EXPORTED.created_at, updated_at: EXPORTED.updated_at,
        },
      }),
    } });
    const row = await screen.findByRole('heading', { name: /八月集锦 · r3/ });
    const link = screen.getByRole('link', { name: '查看成品' });
    expect(link.getAttribute('href')).toContain('/delivery?view=outputs&project=project-1');

    fireEvent.click(screen.getByRole('button', { name: '查看详情' }));
    const detail = await screen.findByRole('complementary', { name: '任务详情' });
    expect(detail.querySelector('a[href*="/delivery?view=outputs"]')).not.toBeNull();
    // The path is a detail, not the title: the row is named after its Project.
    expect(row.textContent).not.toContain('C:\\exports');
    expect(await screen.findByText('C:\\exports\\august.mp4')).toBeTruthy();
  });

  it('shows the failure alert only in the detail panel instead of duplicating it in the list row', async () => {
    const failed: ActivityItem = {
      id: 'download:job-fail', kind: 'download', subtype: null, job_id: 'job-fail',
      context_id: 'match-1', project_id: null, subject: 'Premier · Dust II', status: 'failed', stage: null,
      progress_percent: null, completed_units: 64, total_units: 187, unit: 'bytes',
      error: 'Valve 回放服务器超时（3 次重试后放弃）。', failure: null,
      created_at: '2026-09-12T08:00:00Z', updated_at: '2026-09-12T08:12:00Z',
      available_actions: ['retry_download'],
    };
    renderPage({ route: '/tasks', element: <TaskCenterPage />, client: {
      listActivities: () => Promise.resolve(feedOf([failed])),
    } });
    await screen.findByRole('complementary', { name: '任务详情' });
    expect(screen.getAllByRole('alert')).toHaveLength(1);
    expect(screen.getAllByRole('button', { name: '重试' })).toHaveLength(1);

    // Wide-screen detail panel can be dismissed via its close button.
    fireEvent.click(screen.getByRole('button', { name: '关闭任务详情' }));
    expect(screen.queryByRole('complementary', { name: '任务详情' })).toBeNull();
  });

  it('restores the requested page from the URL address', async () => {
    const listActivities = vi.fn((query: ActivityQuery): Promise<ActivityFeed> => Promise.resolve({
      items: [task()],
      total: 40,
      page: query.page ?? 1,
      page_size: 20,
      summary: { total: 40, active: 1, failed: 0, completed: 39, cancelled: 0 },
    }));
    renderPage({ route: '/tasks?page=2', element: <TaskCenterPage />, client: { listActivities } });
    await screen.findByRole('heading', { name: /录制片段 1/ });
    expect(listActivities.mock.calls[0]?.[0]).toMatchObject({ page: 2, page_size: 20 });
  });
});
