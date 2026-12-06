/*
 * `interaction` project — `AnalysisFailure`, the way out of an analysis that
 * will not open.
 *
 * The case this guards: a stored result the running version cannot read. The
 * record says 「已就绪」, the read fails the same way on every 「重试」, and the
 * only fix is a new run. The state has to name that action, and once the run
 * is on it has to notice 「已就绪」 by itself and re-read.
 */

import { fireEvent, screen } from '@testing-library/react';
import { MemoryRouter } from 'react-router-dom';
import { beforeEach, describe, expect, it, vi } from 'vitest';

import type * as DemoData from '../../../../data/demos';
import { useDemo, useStartDemoAnalysis } from '../../../../data/demos';
import type * as TaskData from '../../../../data/tasks';
import { useAnalysisRun } from '../../../../data/tasks';
import { Toaster, toast } from '../../../../design/feedback';
import { DEMO_ID } from '../../../../test/fixtures/matchAnalysis';
import { AnalysisFailure, NotAnalysedState } from './viewChrome';
import { mutationResult, queryResult, renderView } from './test/renderView';

vi.mock('../../../../data/demos', async (importOriginal) => {
  const actual = await importOriginal<typeof DemoData>();
  return { ...actual, useDemo: vi.fn(), useStartDemoAnalysis: vi.fn() };
});

vi.mock('../../../../data/tasks', async (importOriginal) => {
  const actual = await importOriginal<typeof TaskData>();
  return { ...actual, useAnalysisRun: vi.fn() };
});

const READ_ERROR = { status: 500, code: 'storage_error', message: 'The local database operation failed' };

function demo(lifecycle: 'ready' | 'analyzing' | 'failed' | 'missing') {
  return queryResult({ id: DEMO_ID, lifecycle_status: lifecycle });
}

beforeEach(() => {
  toast.clear();
  vi.mocked(useDemo).mockReturnValue(demo('ready') as never);
  vi.mocked(useStartDemoAnalysis).mockReturnValue(mutationResult({ isSuccess: false }) as never);
  vi.mocked(useAnalysisRun).mockReturnValue(queryResult(undefined) as never);
});

describe('starting analysis from an empty workspace', () => {
  it('prevents duplicate submissions and reports accepted work', () => {
    const mutate = vi.fn();
    vi.mocked(useStartDemoAnalysis).mockReturnValue(mutationResult({ mutate, isPending: true }) as never);
    const view = renderView(<NotAnalysedState demoId={DEMO_ID} />);
    expect(screen.getByRole('button', { name: '正在提交…' })).toHaveProperty('disabled', true);
    fireEvent.click(screen.getByRole('button', { name: '正在提交…' }));
    expect(mutate).not.toHaveBeenCalled();

    vi.mocked(useStartDemoAnalysis).mockReturnValue(mutationResult({ mutate, isSuccess: true }) as never);
    view.rerender(<MemoryRouter><NotAnalysedState demoId={DEMO_ID} /></MemoryRouter>);
    expect(screen.getByRole('button', { name: '分析已提交' })).toHaveProperty('disabled', true);
    expect(screen.getByRole('link', { name: '查看分析进度' }).getAttribute('href')).toBe(`/tasks?demo=${DEMO_ID}`);
    expect(screen.getByRole('status').textContent).toContain('分析任务已提交');
  });

  it('shows a rejected submission and retries the same Demo', () => {
    const mutate = vi.fn();
    vi.mocked(useStartDemoAnalysis).mockReturnValue(mutationResult({ mutate, error: new Error('analysis queue unavailable') }) as never);
    renderView(<NotAnalysedState demoId={DEMO_ID} />);
    expect(screen.getByRole('alert').textContent).toContain('analysis queue unavailable');
    fireEvent.click(screen.getByRole('button', { name: '重试' }));
    expect(mutate).toHaveBeenCalledWith([DEMO_ID]);
  });
});

describe('AnalysisFailure', () => {
  it('says which step failed in its own words, and keeps the service line as a diagnostic', () => {
    renderView(<AnalysisFailure view="rounds" title="回合" demoId={DEMO_ID} error={READ_ERROR} onRetry={vi.fn()} />);

    expect(screen.getByRole('heading', { name: '这场比赛的分析结果没能打开' })).toBeTruthy();
    expect(document.body.textContent).toContain('Demo 文件和资料库记录没有改动');
    expect(document.body.textContent).toContain('The local database operation failed');
    expect(screen.getByRole('link', { name: '回到资料库' })).toBeTruthy();
    expect(screen.getByRole('link', { name: '设置与诊断' })).toBeTruthy();
    expect(document.querySelector('[data-match-panel="analysis-failure"]')).not.toBeNull();
  });

  it('starts a new run for this demo, and retries in place', () => {
    const mutate = vi.fn();
    const onRetry = vi.fn();
    vi.mocked(useStartDemoAnalysis).mockReturnValue(mutationResult({ mutate }) as never);
    renderView(<AnalysisFailure view="rounds" title="回合" demoId={DEMO_ID} error={READ_ERROR} onRetry={onRetry} />);

    fireEvent.click(screen.getByRole('button', { name: '重新分析' }));
    expect(mutate).toHaveBeenCalledWith([DEMO_ID]);

    fireEvent.click(screen.getByRole('button', { name: '重试' }));
    expect(onRetry).toHaveBeenCalledTimes(1);
  });

  it('holds 重新分析 with its reason while the run is on, then re-reads at 已就绪', () => {
    const onRetry = vi.fn();
    vi.mocked(useStartDemoAnalysis).mockReturnValue(mutationResult({ isSuccess: true }) as never);
    vi.mocked(useDemo).mockReturnValue(demo('analyzing') as never);
    const view = renderView(
      <AnalysisFailure view="rounds" title="回合" demoId={DEMO_ID} error={READ_ERROR} onRetry={onRetry} />,
    );

    const again = screen.getByRole<HTMLButtonElement>('button', { name: '重新分析' });
    expect(again.disabled).toBe(true);
    expect(document.body.textContent).toContain('正在重新分析，完成后这里会自动刷新');
    expect(screen.getByRole('link', { name: '查看分析进度' }).getAttribute('href')).toBe(`/tasks?demo=${DEMO_ID}`);
    expect(onRetry).not.toHaveBeenCalled();
    // The record is polled only while a run started here is on.
    expect(vi.mocked(useDemo)).toHaveBeenLastCalledWith(DEMO_ID, { pollMs: 2_000 });

    vi.mocked(useDemo).mockReturnValue(demo('ready') as never);
    view.rerender(
      <MemoryRouter>
        <AnalysisFailure view="rounds" title="回合" demoId={DEMO_ID} error={READ_ERROR} onRetry={onRetry} />
      </MemoryRouter>,
    );
    expect(onRetry).toHaveBeenCalledTimes(1);

    // A re-render at the same state is not a second arrival.
    view.rerender(
      <MemoryRouter>
        <AnalysisFailure view="rounds" title="回合" demoId={DEMO_ID} error={READ_ERROR} onRetry={onRetry} />
      </MemoryRouter>,
    );
    expect(onRetry).toHaveBeenCalledTimes(1);
  });

  it('surfaces an input_missing re-analysis failure immediately via toast and alert', async () => {
    const onRetry = vi.fn();
    vi.mocked(useStartDemoAnalysis).mockReturnValue(
      mutationResult({ isSuccess: true, data: [{ id: 'run-missing' }] }) as never,
    );
    vi.mocked(useDemo).mockReturnValue(demo('failed') as never);
    vi.mocked(useAnalysisRun).mockReturnValue(
      queryResult({
        run: {
          id: 'run-missing',
          status: 'failed',
          error_code: 'input_missing',
          error: 'demo path does not exist: C:\\missing.dem was not found',
        },
        events: [],
      }) as never,
    );

    renderView(
      <>
        <AnalysisFailure view="rounds" title="回合" demoId={DEMO_ID} error={READ_ERROR} onRetry={onRetry} />
        <Toaster />
      </>,
    );

    const alert = screen.getByRole('alert');
    expect(alert.textContent).toContain('Demo 源文件不存在或已被移动');
    expect(alert.textContent).toContain('C:\\missing.dem');
    expect(await screen.findByText('重新分析失败：Demo 源文件不存在或已被移动')).toBeTruthy();
    expect(vi.mocked(useDemo)).toHaveBeenLastCalledWith(DEMO_ID, { pollMs: false });
    expect(onRetry).not.toHaveBeenCalled();
  });

  it('shows inline stage progress immediately while submitting and running', () => {
    vi.mocked(useStartDemoAnalysis).mockReturnValue(mutationResult({ isPending: true }) as never);
    const view = renderView(
      <AnalysisFailure view="rounds" title="回合" demoId={DEMO_ID} error={READ_ERROR} onRetry={vi.fn()} />,
    );

    expect(document.querySelector('[data-reanalysis-progress]')).not.toBeNull();
    expect(screen.getByRole('status').textContent).toContain('正在提交重新分析');
    expect(screen.getByRole('list', { name: '分析阶段' })).toBeTruthy();

    vi.mocked(useStartDemoAnalysis).mockReturnValue(
      mutationResult({
        isSuccess: true,
        data: [{ id: 'run-live', status: 'queued', stage: 'validating_input' }],
      }) as never,
    );
    vi.mocked(useAnalysisRun).mockReturnValue(
      queryResult({
        run: { id: 'run-live', status: 'running', stage: 'parser_running', error_code: null, error: null },
        events: [],
      }) as never,
    );
    view.rerender(
      <MemoryRouter>
        <AnalysisFailure view="rounds" title="回合" demoId={DEMO_ID} error={READ_ERROR} onRetry={vi.fn()} />
      </MemoryRouter>,
    );

    expect(screen.getByRole('status').textContent).toContain('正在重新分析');
    expect(document.querySelector('[data-stage="parser_running"]')?.getAttribute('data-state')).toBe('active');
  });

  it('waits for the started run to complete rather than re-reading a stale ready demo', () => {
    const onRetry = vi.fn();
    vi.mocked(useStartDemoAnalysis).mockReturnValue(
      mutationResult({ isSuccess: true, data: [{ id: 'run-2' }] }) as never,
    );
    vi.mocked(useDemo).mockReturnValue(demo('ready') as never);
    vi.mocked(useAnalysisRun).mockReturnValue(
      queryResult({
        run: { id: 'run-2', status: 'running', error_code: null, error: null },
        events: [],
      }) as never,
    );

    const view = renderView(
      <AnalysisFailure view="rounds" title="回合" demoId={DEMO_ID} error={READ_ERROR} onRetry={onRetry} />,
    );
    expect(onRetry).not.toHaveBeenCalled();

    vi.mocked(useAnalysisRun).mockReturnValue(
      queryResult({
        run: { id: 'run-2', status: 'completed', error_code: null, error: null },
        events: [],
      }) as never,
    );
    view.rerender(
      <MemoryRouter>
        <AnalysisFailure view="rounds" title="回合" demoId={DEMO_ID} error={READ_ERROR} onRetry={onRetry} />
      </MemoryRouter>,
    );
    expect(onRetry).toHaveBeenCalledTimes(1);
  });

  it('surfaces a prior failed re-analysis when returning to the workspace', () => {
    vi.mocked(useDemo).mockReturnValue(demo('failed') as never);

    renderView(
      <AnalysisFailure view="rounds" title="回合" demoId={DEMO_ID} error={READ_ERROR} onRetry={vi.fn()} />,
    );

    expect(screen.getByRole('alert').textContent).toContain('上次重新分析未能完成');
  });
});
