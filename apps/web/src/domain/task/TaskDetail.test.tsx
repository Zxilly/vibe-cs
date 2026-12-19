import { describe, expect, it } from 'vitest';

import type { AnalysisRunEvent } from '../../shared/desktop/dto';
import type { ActivityItem } from '../../shared/desktop/viewModels';
import { renderMarkup } from '../../test/render';
import {
  TaskDetail,
  analysisLogEntries,
  analysisStageEntries,
  parseTaskLocator,
  recordingStageEntries,
  recordingTaskStages,
} from './TaskDetailBody';
import type { TaskSummary } from './types';

const SECOND = 1000;
const MINUTE = 60 * SECOND;

const TASK: TaskSummary = {
  id: '#A-2481',
  kind: 'recording',
  status: 'succeeded',
  subject: 'Kael_Mirage_1v3',
  startedAt: '2026-08-15T09:05:00Z',
  durationMs: 6 * MINUTE + 41 * SECOND,
};

const FAILED: TaskSummary = {
  id: '#E-131',
  kind: 'export',
  status: 'failed',
  subject: 'Aurora 赛点集锦',
  startedAt: '2026-08-15T08:40:00Z',
  failure: {
    reason: 'disk-space',
    impact: '影响范围：仅这一次导出，工程与素材已保留。',
    recovery: { label: '重试导出', onAction: () => undefined },
  },
};

const STAGES = recordingTaskStages([
  { state: 'done', at: '2026-08-15T09:05:00Z' },
  { state: 'done', at: '2026-08-15T09:05:30Z' },
  { state: 'done', at: '2026-08-15T09:06:00Z' },
  { state: 'done', at: '2026-08-15T09:10:00Z' },
  { state: 'done', at: '2026-08-15T09:11:00Z' },
  { state: 'done', at: '2026-08-15T09:12:00Z' },
]);

const LOG = [
  { id: '1', at: '2026-08-15T09:05:00Z', message: '开始录制 4 个片段' },
  { id: '2', at: '2026-08-15T09:09:00Z', message: '片段 3 重试 1 次后成功 · 观察者视角短暂丢失', emphasis: true },
  { id: '3', at: '2026-08-15T09:12:00Z', message: '输出已发布 · Kael_Mirage_1v3.mp4' },
] as const;

const ACTIVITY_ITEM: ActivityItem = {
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
  available_actions: ['cancel'],
};

function event(sequence: number, stage: string, code: AnalysisRunEvent['message_code']): AnalysisRunEvent {
  return {
    run_id: 'run-1',
    sequence,
    stage: stage as AnalysisRunEvent['stage'],
    message_code: code,
    detail: null,
    created_at: `2026-08-15T09:0${String(sequence)}:00.000Z`,
  };
}

const UTC = { timeZone: 'UTC' } as const;

describe('parseTaskLocator & stage/log mapping', () => {
  it('parses valid kind:jobId locators and rejects invalid ones', () => {
    expect(parseTaskLocator('recording:job-1')).toEqual({ kind: 'recording', jobId: 'job-1' });
    expect(parseTaskLocator('export:a:b')).toEqual({ kind: 'export', jobId: 'a:b' });
    expect(parseTaskLocator('t-42')).toBeNull();
    expect(parseTaskLocator('nonsense:job-1')).toBeNull();
    expect(parseTaskLocator('recording:')).toBeNull();
  });

  it('derives recording and analysis stage states and emphasised log lines', () => {
    expect(recordingStageEntries(ACTIVITY_ITEM, 'running').map((s) => s.state)).toEqual([
      'done', 'done', 'active', 'pending', 'pending', 'pending',
    ]);
    expect(recordingStageEntries({ ...ACTIVITY_ITEM, status: 'completed' }, 'succeeded').map((s) => s.state)).toEqual(
      Array.from({ length: 6 }, () => 'done'),
    );

    const analysisStages = analysisStageEntries('parser_running', 'failed', [
      event(1, 'validating_input', 'input_validation_started'),
      event(2, 'parser_running', 'parser_started'),
    ]);
    expect(analysisStages.map((s) => s.state)).toEqual(['done', 'done', 'failed', 'pending']);
    expect(analysisStages[0]?.at).toBe('2026-08-15T09:01:00.000Z');

    const logEntries = analysisLogEntries([
      event(1, 'parser_running', 'parser_started'),
      event(2, 'failed', 'failed'),
    ]);
    expect(logEntries.map((e) => e.id)).toEqual(['run-1-1', 'run-1-2']);
    expect(logEntries[0]?.emphasis).toBeUndefined();
    expect(logEntries[1]?.emphasis).toBe(true);
  });
});

describe('TaskDetail', () => {
  it('renders header, links, artifacts, and custom title', () => {
    const markup = renderMarkup(
      <TaskDetail
        task={TASK}
        stages={STAGES}
        links={[{ id: 'project', label: '打开作品', href: '#/projects/118' }]}
        artifacts={[{ id: 'out', label: '打开结果', href: '#/delivery/outputs/1' }]}
        {...UTC}
      />,
    );
    expect(markup).toContain('录制');
    expect(markup).toContain('Kael_Mirage_1v3');
    expect(markup).toContain('#A-2481');
    expect(markup).toContain('已完成');
    expect(markup).toContain('打开作品');
    expect(markup).toContain('href="#/delivery/outputs/1"');

    const customTitle = renderMarkup(<TaskDetail task={FAILED} title="成片导出" {...UTC} />);
    expect(customTitle).toContain('成片导出');
  });

  it('renders stage sequence, log states, failure alert, facts, and technical details disclosure', () => {
    const ready = renderMarkup(
      <TaskDetail
        task={TASK}
        stages={STAGES}
        log={{ status: 'ready', entries: LOG }}
        facts={[{ id: 'clips', label: '片段', value: '4 / 4' }]}
        technicalDetails={[{ id: 'pid', label: '进程', value: '18422' }]}
        {...UTC}
      />,
    );
    for (const stage of ['启动', '跳转', '采集', '稳定', '编码', '发布']) {
      expect(ready).toContain(stage);
    }
    expect(ready).toContain('data-emphasis="true"');
    expect(ready).toContain('片段');
    expect(ready).toContain('用时');
    expect(ready).toContain('<details');
    expect(ready).not.toContain('<details open');

    const emptyLog = renderMarkup(<TaskDetail task={TASK} stages={STAGES} log={{ status: 'ready', entries: [] }} {...UTC} />);
    expect(emptyLog).toContain('还没有阶段日志');

    const loadingLog = renderMarkup(
      <TaskDetail task={TASK} stages={STAGES} log={{ status: 'loading', stage: '正在读取阶段记录' }} {...UTC} />,
    );
    expect(loadingLog).toContain('aria-busy="true"');
    expect(loadingLog).not.toContain('role="progressbar"');

    const failedMarkup = renderMarkup(
      <TaskDetail
        task={FAILED}
        technicalDetails={[{ id: 'path', label: '输出路径', value: 'D:\\exports\\result.mp4' }]}
        technicalDetailsExpanded
        {...UTC}
      />,
    );
    expect(failedMarkup).not.toContain('data-stage-meta=');
    expect(failedMarkup).toContain('磁盘空间不足');
    expect(failedMarkup).toContain('重试导出');
    expect(failedMarkup).toContain('<details open');
  });
});
