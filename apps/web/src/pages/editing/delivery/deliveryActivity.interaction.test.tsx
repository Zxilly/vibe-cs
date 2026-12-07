/*
 * `interaction` project — 交付后台任务与密度 (§10.3).
 */

import { fireEvent, screen, waitFor } from '@testing-library/react';
import { describe, expect, it } from 'vitest';

import type { ActivityItem } from '../../../shared/desktop/viewModels';
import { deliveryStubs, FEED, OUTPUTS, renderActivity, RUNNING } from './test/deliveryTestHarness';

describe('成品 › 后台任务', () => {
  it('groups records by state and opens the existing detail body', async () => {
    const { client } = deliveryStubs();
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
    const { client, cancelled, feedCalls } = deliveryStubs();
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
    const { client } = deliveryStubs();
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
