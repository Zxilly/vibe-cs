import { describe, expect, it } from 'vitest';

import type { PendingExportChain } from '../../../../shared/desktop/dto';
import { RECORDABLE_PROJECT, RECORDED_PROJECT, deliveryGateFor } from '../test/workspaceFixtures';
import {
  activeExportChain,
  deliveryForRange,
  exportChainsByRecordingJobId,
  exportDraftFromChain,
  exportReadiness,
} from './oneClickExport';

function chain(overrides: Partial<PendingExportChain> = {}): PendingExportChain {
  return {
    recording_job_id: 'job-a',
    project_id: RECORDABLE_PROJECT.id,
    base_revision: 3,
    encoder: 'auto',
    quality: 80,
    range_start_seconds: null,
    range_end_seconds: null,
    status: 'waiting_for_recording',
    export_job_id: null,
    error: null,
    created_at: RECORDABLE_PROJECT.created_at,
    updated_at: RECORDABLE_PROJECT.updated_at,
    ...overrides,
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

  it('selects only an active waiting_for_recording chain belonging to the current project', () => {
    const otherProject = chain({ recording_job_id: 'job-other', project_id: 'other-project' });
    const started = chain({ recording_job_id: 'job-done', status: 'export_started', export_job_id: 'export-1' });
    const waiting = chain({ recording_job_id: 'job-waiting', status: 'waiting_for_recording' });

    expect(activeExportChain([otherProject, started], RECORDABLE_PROJECT.id)).toBeNull();
    expect(activeExportChain([otherProject, started, waiting], RECORDABLE_PROJECT.id)).toEqual(waiting);
    expect(activeExportChain([waiting], null)).toBeNull();

    const byJob = exportChainsByRecordingJobId([started, waiting]);
    expect(byJob.get('job-waiting')).toEqual(waiting);
    expect(byJob.get('job-done')).toEqual(started);
  });

  it('reconstructs export drafts from persisted chains', () => {
    expect(exportDraftFromChain(chain({ encoder: 'auto', quality: 80 }))).toEqual({
      encoder: 'auto',
      quality: 80,
      sourceRange: 'sequence',
    });
    expect(exportDraftFromChain(chain({
      encoder: 'libopenh264',
      quality: 92,
      range_start_seconds: 1,
      range_end_seconds: 4,
    }))).toEqual({
      encoder: 'libopenh264',
      quality: 92,
      sourceRange: 'in_out',
    });
  });
});
