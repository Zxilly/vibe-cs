import { act, fireEvent, screen, waitFor, within } from '@testing-library/react';
import { describe, expect, it, vi } from 'vitest';

import type { Project, ProjectChangeGroup } from '../../../shared/desktop/dto';
import { unavailableNativeShell } from '../../../data/nativeShell';
import { CLIP_B, PROJECT, RECORDABLE_PROJECT, RECORDED_PROJECT, STORY_ID, deliveryGateFor } from './test/workspaceFixtures';
import { registerWorkspaceTestHooks, renderWorkspace, runMarkerCommand, stepTimelineSeconds } from './test/workspaceTestHarness';

vi.mock('flexlayout-react', async (importOriginal) => (await import('./test/flexlayoutMock')).createFlexLayoutMock(importOriginal));

registerWorkspaceTestHooks();

describe('unified project workspace — delivery and export', () => {
  it('shows recorded and unrecorded state on the unified timeline', async () => {
    renderWorkspace();

    const unrecordedClip = await screen.findByRole('button', { name: /A 5\.0s · 未录制/u });
    expect(screen.getByRole('button', { name: /B 5\.0s · 已录制/u })).toBeTruthy();
    fireEvent.click(unrecordedClip, { ctrlKey: true });
    expect(await screen.findByText('已录制 1')).toBeTruthy();
    expect(within(screen.getByRole('region', { name: '时间轴' })).getByText('未录制 1')).toBeTruthy();
  });

  it('projects a recorded file that cannot cover source-out as needing another recording', async () => {
    const project: Project = {
      ...PROJECT,
      document: {
        ...PROJECT.document,
        tracks: PROJECT.document.tracks.map((track) => track.id !== STORY_ID ? track : {
          ...track,
          clips: track.clips.map((clip) => clip.id !== CLIP_B ? clip : {
            ...clip,
            material: { kind: 'asset', asset_id: 'asset-b', media_duration_seconds: 4.97 },
          }),
        }),
      },
    };
    renderWorkspace({
      project,
      shell: {
        ...unavailableNativeShell,
        available: true,
        mediaSrc: (path) => `vibe-cs-media://localhost${path.slice(4)}`,
      },
    });

    expect(await screen.findByRole('button', { name: /B 5\.0s · 需要重录/u })).toBeTruthy();
    expect(screen.getByText('2 个素材未就绪')).toBeTruthy();
    const exportButton = screen.getByRole<HTMLButtonElement>('button', { name: '导出成片' });
    expect(exportButton.disabled).toBe(true);
    expect(document.getElementById(exportButton.getAttribute('aria-describedby')!)?.textContent).toContain('2 个素材未就绪，点「定位未就绪片段」在时间线上找到它们');
    const record = screen.getByRole<HTMLButtonElement>('button', { name: '录制缺失片段' });
    expect(record.disabled).toBe(true);
    expect(document.getElementById(record.getAttribute('aria-describedby')!)?.textContent).toContain('这些片段不能录制，点「定位未就绪片段」逐个检查素材');
    fireEvent.click(screen.getByRole('button', { name: '定位 2 个未就绪片段' }));
    expect(screen.getByRole('button', { name: /A 5.0s · /u }).className).toContain('after:border-accent');
    expect(screen.getByRole('button', { name: /B 5.0s · 需要重录/u }).className).toContain('after:border-accent');
    fireEvent.click(screen.getByRole('button', { name: '事件 B 00:05.000' }));
    expect(await screen.findByText('素材未就绪 · 当前显示可用帧')).toBeTruthy();
    const panel = screen.getByRole('region', { name: '项目素材' });
    expect(within(panel).getByRole('button', { name: 'Demo 选材' })).toBeTruthy();
    expect(within(panel).getByRole('option', { name: '选择素材 B' }).textContent).toContain('需要重录');
    expect(within(panel).getByRole('group', {name: '未录制'}).querySelector('header')?.textContent).toBe('未录制2');
    expect(within(panel).queryByRole('region', {name: '已录制'})).toBeNull();
  });


  it('explains why the header actions are disabled and calls out an empty sequence', async () => {
    renderWorkspace({ project: RECORDED_PROJECT });
    const record = await screen.findByRole<HTMLButtonElement>('button', { name: '录制缺失片段' });
    expect(record.disabled).toBe(true);
    expect(document.getElementById(record.getAttribute('aria-describedby')!)?.textContent).toContain('没有需要录制的片段');
    const exportButton = screen.getByRole<HTMLButtonElement>('button', { name: '导出成片' });
    expect(exportButton.disabled).toBe(false);
    expect(exportButton.getAttribute('aria-describedby')).toBeNull();
    expect(screen.getByText('素材就绪')).toBeTruthy();
  });

  it('keeps export closed on an empty sequence instead of reporting the material ready', async () => {
    const empty: Project = {
      ...PROJECT,
      document: {
        ...PROJECT.document,
        duration_seconds: 0,
        tracks: PROJECT.document.tracks.map((track) => ({ ...track, clips: [] })),
      },
    };
    renderWorkspace({ project: empty });
    expect(await screen.findByText('时间线还没有片段')).toBeTruthy();
    expect(screen.queryByText('素材就绪')).toBeNull();
    const exportButton = screen.getByRole<HTMLButtonElement>('button', { name: '导出成片' });
    expect(exportButton.disabled).toBe(true);
    expect(document.getElementById(exportButton.getAttribute('aria-describedby')!)?.textContent).toContain('时间线还没有片段');
  });
  it('shows the recording preflight reason instead of a generic workspace failure', async () => {
    const createProjectRecordingPlan = vi.fn(() => Promise.reject(new Error(
      'external dependency is unavailable: this shot needs at least four spatial replay samples for camera movement',
    )));
    renderWorkspace({ project: RECORDABLE_PROJECT, createProjectRecordingPlan });

    fireEvent.click(await screen.findByRole('button', { name: '录制缺失片段' }));
    fireEvent.click(screen.getByRole('button', { name: '开始录制' }));

    const dialog = screen.getByRole('dialog', { name: '录制缺失片段' });
    expect(
      await within(dialog).findByText(/this shot needs at least four spatial replay samples for camera movement/u),
    ).toBeTruthy();
  });

  it('refreshes the Project Head and media library when a recording reaches a terminal state', async () => {
    const getProject = vi.fn(() => Promise.resolve(RECORDABLE_PROJECT));
    const listMediaAssets = vi.fn(() => Promise.resolve({ items: [] }));
    const createProjectRecordingPlan = vi.fn(() => Promise.resolve({ plan_id: 'plan-a' }));
    const executeRecordingPlan = vi.fn(() => Promise.resolve({ job_id: 'job-a', status: 'running' }));
    const getActivity = vi.fn(() => Promise.resolve({
      id: 'recording:job-a',
      kind: 'recording',
      subtype: null,
      job_id: 'job-a',
      context_id: PROJECT.id,
      project_id: null,
      subject: 'NiKo 3 分钟集锦',
      status: 'failed',
      stage: null,
      progress_percent: 80,
      completed_units: 8,
      total_units: 11,
      unit: 'stages',
      error: 'observer drifted',
      failure: null,
      created_at: PROJECT.created_at,
      updated_at: PROJECT.updated_at,
      available_actions: [],
    }));
    renderWorkspace({
      project: RECORDABLE_PROJECT,
      getProject,
      getActivity,
      listMediaAssets,
      createProjectRecordingPlan,
      executeRecordingPlan,
    });

    fireEvent.click(await screen.findByRole('button', { name: '录制缺失片段' }));
    fireEvent.click(screen.getByRole('button', { name: '开始录制' }));

    await waitFor(() => expect(getActivity).toHaveBeenCalled());
    await waitFor(() => expect(getProject.mock.calls.length).toBeGreaterThanOrEqual(3));
    expect(listMediaAssets.mock.calls.length).toBeGreaterThanOrEqual(2);
  });

  it('refreshes the delivery gate after a recording advances the Project Head revision', async () => {
    const before = { ...RECORDABLE_PROJECT, revision: 3 };
    const after = { ...RECORDED_PROJECT, revision: 4 };
    let completed = false;
    let headReadCompleted = false;
    let completeHeadRead!: () => void;
    const recordedHead = new Promise<Project>((resolve) => {
      completeHeadRead = () => { headReadCompleted = true; resolve(after); };
    });
    const exportProject = vi.fn(() => new Promise(() => undefined));
    const getProject = vi.fn(() => completed ? recordedHead : Promise.resolve(before));
    const getProjectDeliveryGate = vi.fn(() => Promise.resolve(deliveryGateFor(headReadCompleted ? after : before)));
    const listMediaAssets = vi.fn(() => Promise.resolve({ items: [] }));
    const getActivity = vi.fn(async () => {
      completed = true;
      return {
        id: 'recording:job-a', kind: 'recording', subtype: null, job_id: 'job-a',
        context_id: PROJECT.id, project_id: null, subject: 'Recorded clips', status: 'completed',
        stage: null, progress_percent: 100, completed_units: 1, total_units: 1, unit: 'clips',
        error: null, failure: null, created_at: PROJECT.created_at, updated_at: PROJECT.updated_at,
        available_actions: [],
      };
    });
    renderWorkspace({
      project: before, getProject, getProjectDeliveryGate, getActivity, listMediaAssets, exportProject,
      createProjectRecordingPlan: vi.fn(() => Promise.resolve({ plan_id: 'plan-a' })),
      executeRecordingPlan: vi.fn(() => Promise.resolve({ job_id: 'job-a', status: 'running' })),
    });
    fireEvent.click(await screen.findByRole('button', { name: '录制缺失片段' }));
    fireEvent.click(screen.getByRole('button', { name: '开始录制' }));
    await waitFor(() => expect(getProject.mock.calls.length).toBeGreaterThanOrEqual(3));
    const gateReadsBeforeHead = getProjectDeliveryGate.mock.calls.length;
    expect(screen.getByRole<HTMLButtonElement>('button', { name: '导出成片' }).disabled).toBe(true);
    await act(async () => completeHeadRead());
    await screen.findByRole('button', { name: /A 5\.0s · 已录制/u });
    await waitFor(() => expect(screen.getByRole<HTMLButtonElement>('button', { name: '导出成片' }).disabled).toBe(false));
    expect(getProjectDeliveryGate.mock.calls.length).toBeGreaterThan(gateReadsBeforeHead);
    expect(screen.queryByText('检查素材')).toBeNull();
    expect(listMediaAssets.mock.calls.length).toBeGreaterThanOrEqual(2);
    fireEvent.click(screen.getByRole('button', { name: '导出成片' }));
    fireEvent.click(screen.getByRole('button', { name: '开始导出' }));
    await waitFor(() => expect(exportProject).toHaveBeenCalledWith(PROJECT.id, {
      expected_revision: 4, encoder: 'auto', quality: 80,
    }));
  });

  it('offers the backend export actions in the Agent execution card', async () => {
    const jobId = '00000000-0000-4000-8000-000000000100';
    const exportProject = vi.fn(() => Promise.resolve({ job_id: jobId, status: 'running' }));
    const cancelExportJob = vi.fn(() => Promise.resolve({
      kind: 'project',
      job: {
        id: jobId,
        project_id: PROJECT.id,
        status: 'cancelling',
        progress: 0.25,
        output_path: 'C:\\exports\\project.mp4',
        error: null,
        error_code: null,
        created_at: PROJECT.created_at,
        updated_at: PROJECT.updated_at,
      },
    }));
    const getActivity = vi.fn(() => Promise.resolve({
      id: `export:${jobId}`,
      kind: 'export',
      subtype: 'project',
      job_id: jobId,
      context_id: PROJECT.id,
      project_id: null,
      subject: 'C:\\exports\\project.mp4',
      status: 'running',
      stage: null,
      progress_percent: 25,
      completed_units: null,
      total_units: null,
      unit: null,
      error: null,
      failure: null,
      created_at: PROJECT.created_at,
      updated_at: PROJECT.updated_at,
      available_actions: ['cancel', 'open_outputs'],
    }));
    renderWorkspace({ project: RECORDED_PROJECT, exportProject, cancelExportJob, getActivity });

    fireEvent.click(await screen.findByRole('button', { name: '导出成片' }));
    fireEvent.click(screen.getByRole('button', { name: '开始导出' }));
    await waitFor(() => expect(exportProject).toHaveBeenCalledWith(PROJECT.id, {
      expected_revision: RECORDED_PROJECT.revision,
      encoder: 'auto',
      quality: 80,
    }));

    fireEvent.click(screen.getByRole('button', {name: 'Agent'}));
    expect(await screen.findByRole('button', { name: '取消导出任务' })).toBeTruthy();
    expect(screen.getByRole('button', { name: '查看成品' })).toBeTruthy();
    fireEvent.click(screen.getByRole('button', { name: '取消导出任务' }));
    const confirmDialog = await screen.findByRole('dialog', { name: '停止这次导出？' });
    fireEvent.click(within(confirmDialog).getByRole('button', { name: '停止导出' }));
    await waitFor(() => expect(cancelExportJob).toHaveBeenCalledWith(jobId));
  });

  it('exports the shared Timeline In/Out range with explicit encoder and quality settings', async () => {
    const jobId = '00000000-0000-4000-8000-000000000101';
    const exportProject = vi.fn(() => Promise.resolve({ job_id: jobId, status: 'running' }));
    const getActivity = vi.fn(() => Promise.resolve({
      id: `export:${jobId}`, kind: 'export', subtype: 'project', job_id: jobId,
      context_id: PROJECT.id, project_id: null, subject: 'C:\\exports\\range.mp4', status: 'running', stage: null,
      progress_percent: 0, completed_units: null, total_units: null, unit: null,
      error: null, failure: null, created_at: PROJECT.created_at, updated_at: PROJECT.updated_at,
      available_actions: ['cancel'],
    }));
    renderWorkspace({ project: RECORDED_PROJECT, exportProject, getActivity });

    const playhead = await screen.findByRole('slider', { name: '时间轴播放头' });
    stepTimelineSeconds(playhead, 2);
    runMarkerCommand('在播放头标记入点');
    stepTimelineSeconds(playhead, 4);
    runMarkerCommand('在播放头标记出点');

    fireEvent.click(screen.getByRole('button', { name: '导出成片' }));
    expect(screen.getByRole<HTMLSelectElement>('combobox', { name: '导出源范围' }).value).toBe('in_out');
    fireEvent.change(screen.getByRole('combobox', { name: '编码性能' }), { target: { value: 'libopenh264' } });
    fireEvent.change(screen.getByRole('slider', { name: '导出质量' }), { target: { value: '65' } });
    fireEvent.click(screen.getByRole('button', { name: '开始导出' }));

    await waitFor(() => expect(exportProject).toHaveBeenCalledWith(PROJECT.id, {
      expected_revision: RECORDED_PROJECT.revision,
      encoder: 'libopenh264',
      quality: 65,
      range_start_seconds: 2,
      range_end_seconds: 6,
    }));
  }, 30_000);

  it('navigates, clears and loops the shared Timeline In/Out range', async () => {
    renderWorkspace({ project: RECORDED_PROJECT });
    const timeline = await screen.findByRole('region', { name: '时间轴' });
    const playhead = screen.getByRole('slider', { name: '时间轴播放头' });
    const monitor = screen.getByRole('region', { name: '视频预览' });

    stepTimelineSeconds(playhead, 2);
    fireEvent.keyDown(timeline, { key: 'i' });
    stepTimelineSeconds(playhead, 2);
    fireEvent.keyDown(timeline, { key: 'o' });
    stepTimelineSeconds(playhead, 1);
    fireEvent.keyDown(timeline, { key: 'I', shiftKey: true });
    expect(Number(playhead.getAttribute('aria-valuenow'))).toBe(2);
    fireEvent.keyDown(timeline, { key: 'O', shiftKey: true });
    expect(Number(playhead.getAttribute('aria-valuenow'))).toBe(4);

    runMarkerCommand('切换循环播放');
    expect(screen.getByRole('button', { name: '关闭循环播放' }).getAttribute('aria-pressed')).toBe('true');
    expect(monitor.getAttribute('data-monitor-playback-range')).toBe('2:4');

    fireEvent.keyDown(timeline, { key: 'O', ctrlKey: true, shiftKey: true });
    expect(monitor.getAttribute('data-monitor-playback-range')).toBe('0:10');
    fireEvent.keyDown(timeline, { key: 'o' });
    fireEvent.keyDown(timeline, { key: 'i', altKey: true });
    fireEvent.keyDown(timeline, { key: 'X', ctrlKey: true, shiftKey: true });
    expect(screen.queryByRole('button', { name: '清除入出点' })).toBeNull();

    fireEvent.pointerDown(screen.getByRole('button', { name: '标记操作' }), { button: 0, ctrlKey: false });
    expect(screen.getByRole('menuitem', { name: '跳转到入点' }).getAttribute('aria-disabled')).toBe('true');
    expect(screen.getByRole('menuitem', { name: '跳转到出点' }).getAttribute('aria-disabled')).toBe('true');
  }, 20_000);

  it('renders a non-equal Agent replacement inline on the canonical timeline', async () => {
    const previousClips = PROJECT.document.tracks[0]!.clips;
    const replacement = {
      ...previousClips[0]!,
      name: 'A Hold 重构',
      placement: { ...previousClips[0]!.placement, duration: 7, source_out: 7 },
    };
    const currentClips = [
      replacement,
      { ...previousClips[1]!, placement: { ...previousClips[1]!.placement, start: 7 } },
    ];
    const project: Project = {
      ...PROJECT,
      revision: 2,
      document: {
        ...PROJECT.document,
        duration_seconds: 12,
        tracks: PROJECT.document.tracks.map((track) => track.id === STORY_ID ? { ...track, clips: currentClips } : track),
      },
    };
    const group: ProjectChangeGroup = {
      id: '00000000-0000-4000-8000-000000000070',
      project_id: PROJECT.id,
      from_revision: 1,
      to_revision: 2,
      author: { kind: 'agent', session_id: 'session', turn_id: 'turn' },
      status: 'completed',
      summary: '替换片段并波纹调整',
      reverts_change_group_id: null,
      operations: [{ op: 'replace_track_clips', track_id: STORY_ID, clips: currentClips }],
      inverse_operations: [{ op: 'replace_track_clips', track_id: STORY_ID, clips: previousClips }],
      created_at: PROJECT.updated_at,
      completed_at: PROJECT.updated_at,
    };

    renderWorkspace({ project, groups: [group] });

    expect(await screen.findByRole('tab', { name: '时间轴' })).toBeTruthy();
    expect(screen.queryByRole('region', { name: '修改摘要' })).toBeNull();
    expect(screen.getByText('1 处修改')).toBeTruthy();
    expect(screen.getByText('修改注释')).toBeTruthy();
    expect(screen.getByLabelText('时间轴修改 1').textContent).toContain('5.000s');
    expect(screen.getByLabelText('时间轴修改 1').textContent).toContain('7.000s');
    expect(screen.getByLabelText('时间轴修改 1').textContent).toContain('波纹 +2.000s');
    expect(screen.getByLabelText('后续片段移动 +2.000s')).toBeTruthy();
    expect(screen.getAllByText('00:12.000')[0]).toBeTruthy();
    expect(screen.getByText('00:10.000')).toBeTruthy();
  });

});
