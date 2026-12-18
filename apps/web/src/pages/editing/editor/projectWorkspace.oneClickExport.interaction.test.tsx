import { fireEvent, screen, waitFor, within } from '@testing-library/react';
import { describe, expect, it, vi } from 'vitest';

import type { PendingExportChain, Project } from '../../../shared/desktop/dto';
import { PROJECT, RECORDABLE_PROJECT, RECORDED_PROJECT, deliveryGateFor } from './test/workspaceFixtures';
import { registerWorkspaceTestHooks, renderWorkspace } from './test/workspaceTestHarness';

vi.mock('flexlayout-react', async (importOriginal) => (await import('./test/flexlayoutMock')).createFlexLayoutMock(importOriginal));

registerWorkspaceTestHooks();

function recordingActivity(status: 'running' | 'completed' | 'failed', error: string | null = null) {
  return {
    id: 'recording:job-a', kind: 'recording', subtype: null, job_id: 'job-a',
    context_id: PROJECT.id, project_id: PROJECT.id, subject: 'Recorded clips', status,
    stage: null, progress_percent: status === 'completed' ? 100 : 40, completed_units: 0, total_units: 1, unit: 'clips',
    error, failure: null, created_at: PROJECT.created_at, updated_at: PROJECT.updated_at,
    available_actions: [],
  };
}

function exportChain(overrides: Partial<PendingExportChain> = {}): PendingExportChain {
  return {
    recording_job_id: 'job-a',
    project_id: PROJECT.id,
    base_revision: 3,
    encoder: 'auto',
    quality: 80,
    range_start_seconds: null,
    range_end_seconds: null,
    status: 'waiting_for_recording',
    export_job_id: null,
    error: null,
    created_at: PROJECT.created_at,
    updated_at: PROJECT.updated_at,
    ...overrides,
  };
}

async function confirmOneClickExport() {
  const exportButton = await screen.findByRole<HTMLButtonElement>('button', { name: '导出成片' });
  await waitFor(() => expect(exportButton.disabled).toBe(false));
  fireEvent.click(exportButton);
  const dialog = screen.getByRole('dialog', { name: '导出设置' });
  expect(within(dialog).getByText(/导出前会先录制 \d+ 个缺失或过期的片段/u)).toBeTruthy();
  fireEvent.click(within(dialog).getByRole('button', { name: '录制并导出' }));
}

describe('unified project workspace — persistent one-click export chains', () => {
  it('passes auto_export to executeRecordingPlan and never double-triggers client exportProject on settlement', async () => {
    const before: Project = { ...RECORDABLE_PROJECT, revision: 3 };
    const after: Project = { ...RECORDED_PROJECT, revision: 4 };
    let phase: 'idle' | 'waiting' | 'settled' = 'idle';
    const head = () => (phase === 'settled' ? after : before);

    const createProjectRecordingPlan = vi.fn(() => Promise.resolve({ plan_id: 'plan-a' }));
    const executeRecordingPlan = vi.fn(() => {
      phase = 'waiting';
      return Promise.resolve({ job_id: 'job-a', status: 'running' });
    });
    const listProjectExportChains = vi.fn(() => Promise.resolve(
      phase === 'idle'
        ? []
        : phase === 'waiting'
          ? [exportChain({ status: 'waiting_for_recording' })]
          : [exportChain({ status: 'export_started', export_job_id: 'export-a' })],
    ));
    const exportProject = vi.fn(() => Promise.resolve({ job_id: 'client-dup', status: 'running' }));
    const getActivity = vi.fn((kind: string) => Promise.resolve(
      kind === 'export'
        ? { ...recordingActivity('running'), id: 'export:export-a', kind: 'export', job_id: 'export-a' }
        : recordingActivity(phase === 'settled' ? 'completed' : 'running'),
    ));

    renderWorkspace({
      project: before,
      getProject: vi.fn(() => Promise.resolve(head())),
      getProjectDeliveryGate: vi.fn(() => Promise.resolve(deliveryGateFor(head()))),
      getActivity,
      listMediaAssets: vi.fn(() => Promise.resolve({ items: [] })),
      createProjectRecordingPlan,
      executeRecordingPlan,
      listProjectExportChains,
      exportProject,
    });

    await confirmOneClickExport();

    const missing = deliveryGateFor(before).blockers.map((blocker) => blocker.clip_id);
    await waitFor(() => expect(createProjectRecordingPlan).toHaveBeenCalledWith(PROJECT.id, 3, missing));
    expect(executeRecordingPlan).toHaveBeenCalledWith(PROJECT.id, 'plan-a', {
      auto_export: {
        expected_revision: 3,
        encoder: 'auto',
        quality: 80,
      },
    });
    await waitFor(() => expect(screen.getByRole<HTMLButtonElement>('button', { name: '导出成片' }).disabled).toBe(true));

    // Backend finishes recording and settles the persisted chain to export_started.
    phase = 'settled';
    await waitFor(() => expect(screen.getByRole<HTMLButtonElement>('button', { name: '导出成片' }).disabled).toBe(false), { timeout: 5000 });
    // Critical invariant: client must NEVER call exportProject itself (no double export).
    expect(exportProject).not.toHaveBeenCalled();
    expect(createProjectRecordingPlan).toHaveBeenCalledTimes(1);
    expect(executeRecordingPlan).toHaveBeenCalledTimes(1);
  });

  it('recovers a persisted waiting_for_recording chain after restart and lets the user cancel it via DELETE export-chains', async () => {
    const before: Project = { ...RECORDABLE_PROJECT, revision: 3 };
    let chains: PendingExportChain[] = [exportChain({ status: 'waiting_for_recording' })];

    const listProjectExportChains = vi.fn(() => Promise.resolve(chains));
    const cancelProjectExportChain = vi.fn((_projectId: string, recordingJobId: string) => {
      const cancelled = exportChain({
        recording_job_id: recordingJobId,
        status: 'cancelled',
        error: 'Chained export was cancelled by user',
      });
      chains = [cancelled];
      return Promise.resolve(cancelled);
    });
    const exportProject = vi.fn(() => Promise.resolve({ job_id: 'should-not-run', status: 'running' }));
    const getActivity = vi.fn(() => Promise.resolve(recordingActivity('running')));
    const listActivities = vi.fn(() => Promise.resolve({
      items: [recordingActivity('running')],
      total: 1,
      page: 1,
      page_size: 20,
      summary: { total: 1, active: 1, failed: 0, completed: 0, cancelled: 0 },
    }));

    renderWorkspace({
      project: before,
      getProject: vi.fn(() => Promise.resolve(before)),
      getProjectDeliveryGate: vi.fn(() => Promise.resolve(deliveryGateFor(before))),
      getActivity,
      listActivities,
      listMediaAssets: vi.fn(() => Promise.resolve({ items: [] })),
      listProjectExportChains,
      cancelProjectExportChain,
      exportProject,
    });

    // Even with zero clicks in this session, the recovered chain locks the export button.
    const exportButton = await screen.findByRole<HTMLButtonElement>('button', { name: '导出成片' });
    await waitFor(() => expect(exportButton.disabled).toBe(true));

    // Open the tasks drawer and cancel the persisted auto-export chain.
    const tasksButton = await screen.findByRole('button', { name: /作品任务|等待自动导出/u });
    fireEvent.click(tasksButton);

    const cancelChainButton = await screen.findByRole('button', { name: '取消自动导出' });
    expect(screen.getByText('录制完成后将自动导出')).toBeTruthy();
    fireEvent.click(cancelChainButton);

    await waitFor(() => expect(cancelProjectExportChain).toHaveBeenCalledWith(PROJECT.id, 'job-a'));
    await waitFor(() => expect(screen.getByText('自动导出已取消')).toBeTruthy());
    expect(exportProject).not.toHaveBeenCalled();
  });

  it('never exports when a persisted chain settles to failed', async () => {
    const before: Project = { ...RECORDABLE_PROJECT, revision: 3 };
    let failed = false;

    const listProjectExportChains = vi.fn(() => Promise.resolve([
      failed
        ? exportChain({ status: 'failed', error: 'observer drifted' })
        : exportChain({ status: 'waiting_for_recording' }),
    ]));
    const getActivity = vi.fn(() => Promise.resolve(recordingActivity(failed ? 'failed' : 'running', failed ? 'observer drifted' : null)));
    const exportProject = vi.fn(() => Promise.resolve({ job_id: 'should-not-run', status: 'running' }));

    renderWorkspace({
      project: before,
      getProject: vi.fn(() => Promise.resolve(before)),
      getProjectDeliveryGate: vi.fn(() => Promise.resolve(deliveryGateFor(before))),
      getActivity,
      listMediaAssets: vi.fn(() => Promise.resolve({ items: [] })),
      listProjectExportChains,
      exportProject,
    });

    const exportButton = await screen.findByRole<HTMLButtonElement>('button', { name: '导出成片' });
    await waitFor(() => expect(exportButton.disabled).toBe(true));

    failed = true;
    await waitFor(() => expect(exportButton.disabled).toBe(false), { timeout: 5000 });
    expect(exportProject).not.toHaveBeenCalled();
  });

  it('does not let stale terminal export chains shadow newer recording or export tasks', async () => {
    const ready: Project = { ...RECORDED_PROJECT, revision: 5 };
    const newerRecording = { ...recordingActivity('running'), id: 'recording:job-newer', job_id: 'job-newer' };
    const newerExport = {
      ...recordingActivity('running'),
      id: 'export:export-newer',
      kind: 'export' as const,
      job_id: 'export-newer',
      subject: 'newer.mp4',
    };
    const getActivity = vi.fn((kind: string, id: string) => Promise.resolve(
      kind === 'export'
        ? { ...newerExport, id: `export:${id}`, job_id: id }
        : { ...newerRecording, id: `recording:${id}`, job_id: id },
    ));
    const listActivities = vi.fn(() => Promise.resolve({
      items: [newerRecording, newerExport],
      total: 2,
      page: 1,
      page_size: 20,
      summary: { total: 2, active: 2, failed: 0, completed: 0, cancelled: 0 },
    }));
    const listProjectExportChains = vi.fn(() => Promise.resolve([
      exportChain({ recording_job_id: 'job-old', status: 'export_started', export_job_id: 'export-old' }),
    ]));

    renderWorkspace({
      project: ready,
      getProject: vi.fn(() => Promise.resolve(ready)),
      getProjectDeliveryGate: vi.fn(() => Promise.resolve(deliveryGateFor(ready))),
      getActivity,
      listActivities,
      listProjectExportChains,
    });

    await waitFor(() => {
      expect(getActivity).toHaveBeenCalledWith('recording', 'job-newer', expect.anything());
      expect(getActivity).toHaveBeenCalledWith('export', 'export-newer', expect.anything());
    });
    expect(getActivity).not.toHaveBeenCalledWith('recording', 'job-old', expect.anything());
    expect(getActivity).not.toHaveBeenCalledWith('export', 'export-old', expect.anything());
  });
});
