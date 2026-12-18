import { describe, expect, it } from 'vitest';

import { parseActivityFeed, parseActivityItem } from './activityContract';

const jobId = '11111111-1111-4111-8111-111111111111';

const item = () => ({
  id: `export:${jobId}`,
  kind: 'export',
  subtype: 'editor',
  job_id: jobId,
  context_id: '22222222-2222-4222-8222-222222222222',
  project_id: null,
  subject: 'C:/exports/exact.mp4',
  status: 'running',
  stage: null,
  progress_percent: 42,
  completed_units: null,
  total_units: null,
  unit: null,
  error: null,
  failure: null,
  created_at: '2026-08-13T01:00:00Z',
  updated_at: '2026-08-13T01:01:00Z',
  available_actions: ['cancel', 'open_outputs'],
});

describe('activity wire contract', () => {
  it('accepts the attachment state only on completed project recordings', () => {
    const recording = {
      ...item(), kind: 'recording', id: `recording:${jobId}`, subtype: null, project_id: jobId,
      status: 'completed', progress_percent: null, available_actions: ['open_outputs'],
    };
    for (const attaching_takes of [true, false]) {
      const result = { ...recording, attaching_takes };
      expect(parseActivityItem(result)).toEqual(result);
    }
    expect(() => parseActivityItem(recording)).toThrow('current contract');
    expect(() => parseActivityItem({ ...recording, attaching_takes: 1 })).toThrow('current contract');
    expect(() => parseActivityItem({ ...recording, project_id: null, attaching_takes: true }))
      .toThrow('current contract');
    expect(() => parseActivityItem({ ...item(), attaching_takes: false })).toThrow('current contract');
  });

  it('accepts only the complete exact current item shape', () => {
    expect(parseActivityItem(item())).toEqual(item());
    const { stage: _missing, ...incomplete } = item();
    expect(() => parseActivityItem(incomplete)).toThrow('current contract');
    expect(() => parseActivityItem({ ...item(), retired_progress: 42 }))
      .toThrow('current contract');
  });

  it('binds the copyable activity locator to one canonical durable job identity', () => {
    for (const invalid of [
      { ...item(), id: `recording:${jobId}` },
      { ...item(), job_id: null },
      { ...item(), job_id: 'not-a-uuid', id: 'export:not-a-uuid' },
    ]) {
      expect(() => parseActivityItem(invalid)).toThrow('current contract');
    }
  });

  it('rejects fabricated progress and incomplete unit measurements', () => {
    for (const invalid of [
      { ...item(), progress_percent: 101 },
      { ...item(), progress_percent: 1.5 },
      { ...item(), completed_units: 4, unit: null },
      { ...item(), completed_units: null, total_units: 5, unit: 'stages' },
      { ...item(), completed_units: 6, total_units: 5, unit: 'stages' },
    ]) {
      expect(() => parseActivityItem(invalid)).toThrow('current contract');
    }
  });

  it('does not widen each activity kind into another projection progress model', () => {
    const recordingId = '44444444-4444-4444-8444-444444444444';
    const downloadId = '55555555-5555-4555-8555-555555555555';
    for (const invalid of [
      {
        ...item(), id: `recording:${recordingId}`, kind: 'recording', subtype: null,
        job_id: recordingId,
      },
      { ...item(), completed_units: 2, total_units: 5, unit: 'stages' },
      {
        ...item(), id: `download:${downloadId}`, kind: 'download', subtype: null,
        job_id: downloadId, completed_units: 2, total_units: 5, unit: 'stages',
        available_actions: ['cancel', 'open_match_history'],
      },
    ]) {
      expect(() => parseActivityItem(invalid)).toThrow('current contract');
    }
  });

  it('rejects action sets that contradict the persisted status projection', () => {
    for (const invalid of [
      { ...item(), status: 'completed', progress_percent: 100 },
      { ...item(), available_actions: ['open_outputs'] },
      { ...item(), status: 'failed', progress_percent: null, available_actions: ['cancel', 'open_outputs'] },
    ]) {
      expect(() => parseActivityItem(invalid)).toThrow('current contract');
    }
  });

  it('keeps analysis interruption as failed activity truth without a fake percentage', () => {
    const runId = '33333333-3333-4333-8333-333333333333';
    const interrupted = {
      ...item(),
      id: `analysis:${runId}`,
      kind: 'analysis',
      subtype: null,
      job_id: runId,
      status: 'failed',
      stage: 'interrupted',
      progress_percent: null,
      available_actions: ['retry_analysis', 'open_library'],
    };
    expect(parseActivityItem(interrupted)).toEqual(interrupted);
    expect(() => parseActivityItem({ ...interrupted, progress_percent: 50 }))
      .toThrow('current contract');
    expect(() => parseActivityItem({ ...interrupted, status: 'cancelled' }))
      .toThrow('current contract');
    expect(() => parseActivityItem({ ...interrupted, available_actions: ['retry_recording'] }))
      .toThrow('current contract');
  });

  it('keeps a cancelled analysis as a distinct retryable terminal outcome', () => {
    const runId = '66666666-6666-4666-8666-666666666666';
    const cancelled = {
      ...item(),
      id: `analysis:${runId}`,
      kind: 'analysis',
      subtype: null,
      job_id: runId,
      context_id: 'demo-1',
      project_id: null,
      status: 'cancelled',
      stage: 'cancelled',
      progress_percent: null,
      error: null,
      available_actions: ['retry_analysis', 'open_library'],
    };

    expect(parseActivityItem(cancelled)).toEqual(cancelled);
    expect(() => parseActivityItem({ ...cancelled, status: 'failed' }))
      .toThrow('current contract');
    expect(() => parseActivityItem({ ...cancelled, error: 'analysis cancelled' }))
      .toThrow('current contract');
  });

  it('exposes exact cancellation only for an active analysis run', () => {
    const runId = '77777777-7777-4777-8777-777777777777';
    const running = {
      ...item(),
      id: `analysis:${runId}`,
      kind: 'analysis',
      subtype: null,
      job_id: runId,
      context_id: 'demo-1',
      project_id: null,
      status: 'running',
      stage: 'parser_running',
      progress_percent: null,
      available_actions: ['cancel', 'open_library'],
    };

    expect(parseActivityItem(running)).toEqual(running);
    expect(() => parseActivityItem({ ...running, available_actions: ['open_library'] }))
      .toThrow('current contract');
  });

  /* The field the service has been sending since 「close the six backend
     gaps」 and this parser had never been told about — every real response was
     rejected, because `recordWithExactKeys` treats an unknown key as drift. */
  it('carries the classified failure the service sends beside the free-text error', () => {
    const failed = {
      ...item(),
      status: 'failed',
      progress_percent: null,
      error: '写入 D:\\ 时磁盘已满。',
      failure: { code: 'disk_full', retryable: false },
      available_actions: ['open_outputs'],
    };
    expect(parseActivityItem(failed)).toEqual(failed);

    for (const invalid of [
      { ...failed, failure: { code: 'out_of_cheese', retryable: false } },
      { ...failed, failure: { code: 'disk_full' } },
      { ...failed, failure: { code: 'disk_full', retryable: 'no' } },
      { ...failed, failure: { code: 'disk_full', retryable: false, hint: 'x' } },
    ]) {
      expect(() => parseActivityItem(invalid)).toThrow('current contract');
    }

    const { failure: _dropped, ...withoutFailure } = failed;
    expect(() => parseActivityItem(withoutFailure)).toThrow('current contract');
  });

  it('accepts only a bounded exact activity feed envelope', () => {
    const feed = {
      items: [item()],
      total: 1,
      page: 1,
      page_size: 50,
      summary: { total: 1, active: 1, failed: 0, completed: 0, cancelled: 0 },
    };
    expect(parseActivityFeed(feed)).toEqual(feed);
    expect(() => parseActivityFeed({ ...feed, cursor: null })).toThrow('current contract');
    expect(() => parseActivityFeed({ ...feed, page_size: 101 })).toThrow('current contract');
    expect(() => parseActivityFeed({ ...feed, items: [...feed.items, ...feed.items], total: 1 }))
      .toThrow('current contract');
    expect(() => parseActivityFeed({ ...feed, summary: { ...feed.summary, total: 0 } }))
      .toThrow('current contract');
    expect(() => parseActivityFeed({
      ...feed, summary: { total: 1, active: 1, failed: 1, completed: 0, cancelled: 0 },
    })).toThrow('current contract');
    expect(() => parseActivityFeed({
      ...feed, summary: { total: 2, active: 1, failed: 0, completed: 0, cancelled: 0 },
    })).toThrow('current contract');
  });
});
