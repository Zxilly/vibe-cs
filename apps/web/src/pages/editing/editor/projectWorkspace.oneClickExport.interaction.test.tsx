import { screen, waitFor, within, fireEvent } from '@testing-library/react';
import { describe, expect, it, vi } from 'vitest';

import type { Project, ProjectChangeGroup } from '../../../shared/desktop/dto';
import { PROJECT, RECORDABLE_PROJECT, RECORDED_PROJECT, deliveryGateFor } from './test/workspaceFixtures';
import { registerWorkspaceTestHooks, renderWorkspace } from './test/workspaceTestHarness';

vi.mock('flexlayout-react', async (importOriginal) => (await import('./test/flexlayoutMock')).createFlexLayoutMock(importOriginal));

registerWorkspaceTestHooks();

function recordingActivity(status: 'running' | 'completed' | 'failed', error: string | null = null) {
  return {
    id: 'recording:job-a', kind: 'recording', subtype: null, job_id: 'job-a',
    context_id: PROJECT.id, project_id: null, subject: 'Recorded clips', status,
    stage: null, progress_percent: status === 'completed' ? 100 : 40, completed_units: 0, total_units: 1, unit: 'clips',
    error, failure: null, created_at: PROJECT.created_at, updated_at: PROJECT.updated_at,
    available_actions: [],
  };
}

/** Head and gate advance to `after` once the recording job reports a terminal state. */
function recordingBackend(before: Project, after: Project, status: 'completed' | 'failed') {
  let finished = false;
  const head = () => (finished ? after : before);
  return {
    groups: [{
      id: 'attach', project_id: before.id, from_revision: before.revision, to_revision: after.revision,
      author: { kind: 'system', operation_id: 'job-a' }, status: 'completed', summary: 'Attach take',
      operations: [], inverse_operations: [], reverts_change_group_id: null,
      created_at: before.created_at, completed_at: after.updated_at,
    }] as ProjectChangeGroup[],
    getProject: vi.fn(() => Promise.resolve(head())),
    getProjectDeliveryGate: vi.fn(() => Promise.resolve(deliveryGateFor(head()))),
    getActivity: vi.fn(async () => {
      finished = true;
      return recordingActivity(status, status === 'failed' ? 'observer drifted' : null);
    }),
    listMediaAssets: vi.fn(() => Promise.resolve({ items: [] })),
    createProjectRecordingPlan: vi.fn(() => Promise.resolve({ plan_id: 'plan-a' })),
    executeRecordingPlan: vi.fn(() => Promise.resolve({ job_id: 'job-a', status: 'running' })),
    exportProject: vi.fn(() => Promise.resolve({ job_id: 'export-a', status: 'running' })),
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

describe('unified project workspace — one-click export', () => {
  it('records the missing clips after one confirmation and continues the export at the recorded revision', async () => {
    const before = { ...RECORDABLE_PROJECT, revision: 3 };
    const after = { ...RECORDED_PROJECT, revision: 4 };
    const backend = recordingBackend(before, after, 'completed');
    renderWorkspace({ project: before, ...backend });

    await confirmOneClickExport();

    const missing = deliveryGateFor(before).blockers.map((blocker) => blocker.clip_id);
    await waitFor(() => expect(backend.createProjectRecordingPlan).toHaveBeenCalledWith(PROJECT.id, 3, missing));
    await waitFor(() => expect(backend.exportProject).toHaveBeenCalledWith(PROJECT.id, {
      expected_revision: 4, encoder: 'auto', quality: 80,
    }));
    expect(backend.exportProject).toHaveBeenCalledTimes(1);
    expect(backend.createProjectRecordingPlan).toHaveBeenCalledTimes(1);
  });

  it('never exports when the recording fails', async () => {
    const before = { ...RECORDABLE_PROJECT, revision: 3 };
    const backend = recordingBackend(before, before, 'failed');
    renderWorkspace({ project: before, ...backend });

    await confirmOneClickExport();

    await waitFor(() => expect(backend.getActivity).toHaveBeenCalled());
    await waitFor(() => expect(screen.getByRole<HTMLButtonElement>('button', { name: '导出成片' }).disabled).toBe(false));
    expect(backend.exportProject).not.toHaveBeenCalled();
    expect(backend.createProjectRecordingPlan).toHaveBeenCalledTimes(1);
  });

  it('stops without exporting or recording again when the refreshed gate is still blocked', async () => {
    const before = { ...RECORDABLE_PROJECT, revision: 3 };
    const stillBlocked = { ...RECORDABLE_PROJECT, revision: 4 };
    const backend = recordingBackend(before, stillBlocked, 'completed');
    renderWorkspace({ project: before, ...backend });

    await confirmOneClickExport();

    await waitFor(() => expect(backend.getProject.mock.calls.length).toBeGreaterThanOrEqual(3));
    await waitFor(() => expect(backend.getProjectDeliveryGate.mock.calls.length).toBeGreaterThanOrEqual(3));
    await new Promise((resolve) => setTimeout(resolve, 50));
    expect(backend.exportProject).not.toHaveBeenCalled();
    expect(backend.createProjectRecordingPlan).toHaveBeenCalledTimes(1);
  });

  it('prevents a second export while its recording job runs', async () => {
    const before = { ...RECORDABLE_PROJECT, revision: 3 };
    const after = { ...RECORDED_PROJECT, revision: 4 };
    let finished = false;
    const head = () => (finished ? after : before);
    const getActivity = vi.fn(async () => recordingActivity(finished ? 'completed' : 'running'));
    const exportProject = vi.fn(() => Promise.resolve({ job_id: 'export-a', status: 'running' }));
    const createProjectRecordingPlan = vi.fn(() => Promise.resolve({ plan_id: 'plan-a' }));
    renderWorkspace({
      project: before,
      groups: [{
      id: 'attach', project_id: before.id, from_revision: before.revision, to_revision: after.revision,
      author: { kind: 'system', operation_id: 'job-a' }, status: 'completed', summary: 'Attach take',
      operations: [], inverse_operations: [], reverts_change_group_id: null,
      created_at: before.created_at, completed_at: after.updated_at,
    }] as ProjectChangeGroup[],
    getProject: vi.fn(() => Promise.resolve(head())),
      getProjectDeliveryGate: vi.fn(() => Promise.resolve(deliveryGateFor(head()))),
      getActivity,
      listMediaAssets: vi.fn(() => Promise.resolve({ items: [] })),
      createProjectRecordingPlan,
      executeRecordingPlan: vi.fn(() => Promise.resolve({ job_id: 'job-a', status: 'running' })),
      exportProject,
    });

    await confirmOneClickExport();
    await waitFor(() => expect(getActivity).toHaveBeenCalled());
    await waitFor(() => expect(screen.getByRole<HTMLButtonElement>('button', { name: '导出成片' }).disabled).toBe(true));
    expect(exportProject).not.toHaveBeenCalled();

    finished = true;
    await waitFor(() => expect(exportProject).toHaveBeenCalledWith(PROJECT.id, {
      expected_revision: 4, encoder: 'auto', quality: 80,
    }), { timeout: 5000 });
    expect(exportProject).toHaveBeenCalledTimes(1);
    expect(createProjectRecordingPlan).toHaveBeenCalledTimes(1);
  });
});
