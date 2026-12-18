import { describe, expect, it } from 'vitest';

import { activityIsActive } from '../../../../data/tasks';
import type { ActivityItem } from '../../../../shared/desktop/viewModels';
import { RECORDABLE_PROJECT, RECORDED_PROJECT, deliveryGateFor } from '../test/workspaceFixtures';
import {
  continuationDecision,
  deliveryForRange,
  exportReadiness,
  pendingRecordingOutcome,
  type PendingOneClickExport,
} from './oneClickExport';

const PENDING: PendingOneClickExport = {
  projectId: RECORDABLE_PROJECT.id,
  baseRevision: 3,
  recordingJobId: 'job-a',
  draft: { encoder: 'auto', quality: 80, sourceRange: 'sequence' },
  range: null,
};

function recording(jobId: string, status: ActivityItem['status'], error: string | null = null): ActivityItem {
  return {
    id: `recording:${jobId}`, kind: 'recording', subtype: null, job_id: jobId,
    context_id: RECORDABLE_PROJECT.id, project_id: null, subject: 'clips', status,
    stage: null, progress_percent: 0, completed_units: 0, total_units: 1, unit: 'stages',
    error, failure: null, created_at: RECORDABLE_PROJECT.created_at, updated_at: RECORDABLE_PROJECT.updated_at,
    available_actions: [],
  };
}

describe('one-click export', () => {
  it('records only the missing or stale clips when every blocker is recordable', () => {
    const gate = deliveryGateFor(RECORDABLE_PROJECT);
    const ids = gate.blockers.map((blocker) => blocker.clip_id);
    expect(ids.length).toBeGreaterThan(0);
    expect(exportReadiness(gate, ids)).toEqual({ kind: 'record_first', clipIds: ids });
    expect(exportReadiness(deliveryGateFor(RECORDED_PROJECT), [])).toEqual({ kind: 'ready' });
  });

  it('excludes a missing shot ending exactly at the export In point', () => {
    const gate = deliveryGateFor(RECORDABLE_PROJECT);
    expect(deliveryForRange(RECORDABLE_PROJECT, gate, { start: 5, end: 10 })?.ready).toBe(true);
    expect(deliveryForRange(RECORDABLE_PROJECT, gate, { start: 4, end: 5 })?.ready).toBe(false);
  });

  it('refuses one-click when a blocker cannot be recorded or the gate is unknown', () => {
    const gate = deliveryGateFor(RECORDABLE_PROJECT);
    expect(exportReadiness(gate, gate.blockers.slice(1).map((blocker) => blocker.clip_id))).toEqual({ kind: 'blocked' });
    expect(exportReadiness(null, [])).toEqual({ kind: 'blocked' });
    expect(exportReadiness({ ...gate, blockers: [] }, [])).toEqual({ kind: 'blocked' });
  });

  it('follows only the recording job the confirmation started', () => {
    expect(pendingRecordingOutcome(PENDING, [recording('job-old', 'completed')])).toEqual({ kind: 'waiting' });
    expect(pendingRecordingOutcome(PENDING, [recording('job-a', 'running')])).toEqual({ kind: 'waiting' });
    const attaching = { ...recording('job-a', 'completed'), attaching_takes: true };
    expect(activityIsActive(attaching)).toBe(true);
    expect(pendingRecordingOutcome(PENDING, [attaching])).toEqual({ kind: 'waiting' });
    expect(pendingRecordingOutcome(PENDING, [{ ...attaching, attaching_takes: false }])).toEqual({ kind: 'completed' });
    expect(pendingRecordingOutcome(PENDING, [recording('job-a', 'completed')])).toEqual({ kind: 'completed' });
    expect(pendingRecordingOutcome(PENDING, [recording('job-a', 'failed', 'observer drifted')]))
      .toEqual({ kind: 'stopped', status: 'failed', error: 'observer drifted' });
    expect(pendingRecordingOutcome(PENDING, [recording('job-a', 'cancelled')]))
      .toEqual({ kind: 'stopped', status: 'cancelled', error: null });
  });

  it('continues at the refreshed revision only when its gate is ready', () => {
    const after = { ...RECORDED_PROJECT, revision: 4 };
    expect(continuationDecision(PENDING, after, deliveryGateFor(after))).toEqual({ kind: 'export', expectedRevision: 4 });
    expect(continuationDecision(PENDING, after, { ...deliveryGateFor(after), revision: 3 }).kind).toBe('not_ready');
    const stillBlocked = { ...RECORDABLE_PROJECT, revision: 4 };
    expect(continuationDecision(PENDING, stillBlocked, deliveryGateFor(stillBlocked)))
      .toEqual({ kind: 'not_ready', blockerCount: deliveryGateFor(stillBlocked).blockers.length });
    expect(continuationDecision({ ...PENDING, projectId: 'other' }, after, deliveryGateFor(after))).toEqual({ kind: 'project_changed' });
    const range = { start: 0, end: after.document.duration_seconds + 5 };
    expect(continuationDecision({ ...PENDING, range }, after, deliveryGateFor(after))).toEqual({ kind: 'range_outside' });
  });
});
