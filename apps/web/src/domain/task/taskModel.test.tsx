import { describe, expect, it } from 'vitest';

import type { ActivityItem } from '../../shared/desktop/viewModels';
import {
  formatTaskProgress,
  taskProgressOfActivity,
  taskStagePositionOf,
  taskStatusOfActivity,
  toTaskSummary as buildTaskSummary,
  type TaskSummaryOptions,
} from './taskModel';

function toTaskSummary(item: ActivityItem, options: Partial<TaskSummaryOptions> = {}) {
  const { recovery = { label: '测试恢复', onAction: () => {} }, ...rest } = options;
  return buildTaskSummary(item, { ...rest, recovery });
}

const ITEM: ActivityItem = {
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
  updated_at: '2026-08-15T09:11:41.000Z',
  available_actions: ['cancel', 'open_outputs'],
};

describe('status', () => {
  it('folds pipeline sub-states into running/queued/succeeded', () => {
    expect(taskStatusOfActivity('downloading')).toBe('running');
    expect(taskStatusOfActivity('decompressing')).toBe('running');
    expect(taskStatusOfActivity('importing')).toBe('running');
    expect(taskStatusOfActivity('preparing')).toBe('queued');
    expect(taskStatusOfActivity('completed')).toBe('succeeded');
  });
});

describe('progress', () => {
  it('uses the counted form when the service sent a denominator and aligns recording stage total', () => {
    expect(taskProgressOfActivity(ITEM)).toEqual({ completed: 3, total: 6, unit: 'stages' });
    const bytes = { ...ITEM, kind: 'download' as const, completed_units: 64, total_units: 187, unit: 'bytes' as const };
    expect(taskProgressOfActivity(bytes)).toEqual({ completed: 64, total: 187, unit: 'bytes' });
  });

  it('falls back to a percentage only when the service computed one, and omits without denominator', () => {
    const percent = { ...ITEM, completed_units: null, total_units: null, unit: null, progress_percent: 62 };
    expect(taskProgressOfActivity(percent)).toEqual({ completed: 62, total: 100, unit: 'percent' });

    const none = { ...ITEM, completed_units: null, total_units: null, unit: null, progress_percent: null };
    expect(taskProgressOfActivity(none)).toBeUndefined();

    const empty = { ...ITEM, completed_units: 0, total_units: 0, progress_percent: null };
    expect(taskProgressOfActivity(empty)).toBeUndefined();
  });

  it('formats percentage, count, and decimal byte readouts', () => {
    expect(formatTaskProgress({ completed: 62, total: 100, unit: 'percent' })).toBe('62%');
    expect(formatTaskProgress({ completed: 2, total: 6, unit: 'clips' })).toBe('2/6');
    expect(formatTaskProgress({ completed: 63_963_136, total: 187_301_888, unit: 'bytes' })).toBe('64 MB / 187 MB');
  });
});

describe('stage', () => {
  it('translates recording and analysis stage positions', () => {
    expect(taskStagePositionOf(ITEM)?.id).toBe('capture');
    expect(taskStagePositionOf({ ...ITEM, stage: 'recording.stage.teleporting' })).toBeUndefined();
    expect(taskStagePositionOf({ ...ITEM, stage: null })).toBeUndefined();
    const analysis = { ...ITEM, kind: 'analysis' as const, stage: 'parser_running' };
    expect(taskStagePositionOf(analysis)).toMatchObject({ id: 'parser_running', index: 3, count: 4 });
  });
});

describe('toTaskSummary', () => {
  it('measures finished tasks between stamps, running tasks against now, and omits without now', () => {
    expect(toTaskSummary({ ...ITEM, status: 'completed' }).durationMs).toBe(401_000);
    expect(toTaskSummary(ITEM, { now: new Date('2026-08-15T09:07:00.000Z') }).durationMs).toBe(120_000);
    expect(toTaskSummary(ITEM).durationMs).toBeUndefined();
    expect(toTaskSummary({ ...ITEM, kind: 'export', subtype: 'editor' }).kind).toBe('export');
  });

  it('maps structured failure codes and strips verbatim Windows prefixes', () => {
    const failed = { ...ITEM, status: 'failed' as const, error: '写入失败' };
    expect(toTaskSummary({ ...ITEM, status: 'failed', error: '磁盘空间不足' }).failure?.reason).toBe('unknown');
    expect(toTaskSummary({ ...failed, failure: { code: 'disk_full', retryable: false } }).failure?.reason).toBe('disk-space');
    expect(toTaskSummary({ ...failed, failure: { code: 'input_missing', retryable: false } }).failure?.reason).toBe('source-missing');
    expect(toTaskSummary({ ...failed, failure: { code: 'timeout', retryable: true } }).failure?.reason).toBe('timeout');
    expect(toTaskSummary({ ...failed, failure: { code: 'dependency_missing', retryable: false } }).failure?.reason).toBe('game-unavailable');
    expect(toTaskSummary({ ...failed, kind: 'analysis', failure: { code: 'dependency_failed', retryable: true } }).failure?.reason).toBe('dependency-failed');
    expect(toTaskSummary({ ...failed, failure: { code: 'permission_denied', retryable: false } }).failure?.reason).toBe('unknown');

    const verbatim = toTaskSummary({
      ...failed,
      subject: '\\\\?\\C:\\Demos\\match.dem',
      error: '无法读取 \\\\?\\D:\\CS2\\demos\\match.dem',
    });
    expect(verbatim.subject).toBe('C:\\Demos\\match.dem');
    expect(verbatim.failure?.detail).toBe('无法读取 D:\\CS2\\demos\\match.dem');
  });
});
