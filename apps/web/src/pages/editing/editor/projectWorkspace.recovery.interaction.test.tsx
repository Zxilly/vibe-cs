import { act, fireEvent, screen, waitFor, within } from '@testing-library/react';
import { describe, expect, it, vi } from 'vitest';

import type { AgentSession, Project, ProjectChangeGroup } from '../../../shared/desktop/dto';
import type { ActivityItem } from '../../../shared/desktop/viewModels';
import { unavailableNativeShell, type NativeShell } from '../../../data/nativeShell';
import { stubMatchMedia } from '../../../design/layout/collapse.testing';
import { CLIP_A, PROJECT, RECORDED_PROJECT, STORY_ID } from './test/workspaceFixtures';
import { registerWorkspaceTestHooks, openTimelineCommands, renderWorkspace, runProjectCommand, runWorkspaceLayoutCommand, showWorkspacePanel } from './test/workspaceTestHarness';

vi.mock('flexlayout-react', async (importOriginal) => (await import('./test/flexlayoutMock')).createFlexLayoutMock(importOriginal));

registerWorkspaceTestHooks();

describe('timeline review recovery regressions', () => {
  it('retries a failed Project read without claiming that the Project was deleted', async () => {
    const getProject = vi.fn()
      .mockRejectedValueOnce(new Error('transport timed out'))
      .mockResolvedValue(PROJECT);
    renderWorkspace({ getProject });

    expect(await screen.findByRole('heading', { name: '无法打开作品' })).toBeTruthy();
    expect(screen.queryByText('找不到这份作品')).toBeNull();
    expect(screen.queryByText(PROJECT.id)).toBeNull();
    fireEvent.click(screen.getByRole('button', { name: '重新加载' }));
    expect(await screen.findByRole('heading', { name: PROJECT.name })).toBeTruthy();
    expect(getProject).toHaveBeenCalledTimes(2);
  });

  it('explains a failed delivery check on the export control', async () => {
    renderWorkspace({ getProjectDeliveryGate: vi.fn().mockRejectedValue(new Error('delivery unavailable')) });
    await screen.findByText('素材状态暂时不可用');
    for (const label of ['导出成片']) {
      const button = screen.getByRole('button', { name: label });
      expect(button).toHaveProperty('disabled', true);
      expect(document.getElementById(button.getAttribute('aria-describedby')!)?.textContent).toContain('没能检查交付状态');
    }
  });

  it('stops automatic creation after a failure and creates one Project when retried', async () => {
    const createProject = vi.fn()
      .mockRejectedValueOnce(new Error('磁盘空间不足'))
      .mockResolvedValueOnce(PROJECT);
    renderWorkspace({ route: '/projects/new', createProject, strictMode: true });

    expect(await screen.findByRole('heading', { name: '没有创建作品' })).toBeTruthy();
    expect(screen.getByText('磁盘空间不足')).toBeTruthy();
    expect(screen.getByRole('link', { name: '返回作品列表' }).getAttribute('href')).toBe('/projects');
    expect(createProject).toHaveBeenCalledTimes(1);

    fireEvent.click(screen.getByRole('button', { name: '重试' }));
    await screen.findByRole('heading', { name: PROJECT.name });
    expect(createProject).toHaveBeenCalledTimes(2);
    expect(createProject).toHaveBeenLastCalledWith({ name: '新作品', width: 1920, height: 1080, fps: 60, source_demo_ids: [] });
    expect(screen.queryByRole('heading', { name: '没有创建作品' })).toBeNull();
  });

  it('restores a read-only Agent conversation from a plain Project link and honors explicit session links', async () => {
    const session = (id: string, content: string): AgentSession => ({
      id, title: content, created_at: PROJECT.created_at, updated_at: PROJECT.updated_at,
      entries: [{ kind: 'assistant', id: `${id}-entry`, at: PROJECT.updated_at,
        content, status: 'completed', request_id: 'request', retry_of: null, error: null,
        metadata: null, tool_calls: [] }],
    });
    const first = session('read-only-session', '这条只读对话没有修改时间线');
    const second = session('explicit-session', '这是显式链接选择的对话');
    const plainRoute = `/projects/${PROJECT.id}`;
    const opened = renderWorkspace({ session: first });
    expect(await screen.findByText(first.entries[0]!.content)).toBeTruthy();
    opened.unmount();

    const reopened = renderWorkspace({ session: first, route: plainRoute });
    expect(await screen.findByText(first.entries[0]!.content)).toBeTruthy();
    reopened.unmount();

    const switched = renderWorkspace({ session: second });
    expect(await screen.findByText(second.entries[0]!.content)).toBeTruthy();
    expect(screen.queryByText(first.entries[0]!.content)).toBeNull();
    switched.unmount();

    renderWorkspace({ session: second, route: plainRoute });
    expect(await screen.findByText(second.entries[0]!.content)).toBeTruthy();
  });

  it('inline revert targets displayed Agent group after a newer human edit', async () => {
    const currentClips = PROJECT.document.tracks[0]!.clips;
    const previousClips = currentClips.map((item, index) => index === 0 ? {...item, name: 'Before Agent'} : item);
    const agent: ProjectChangeGroup = {
      id: '00000000-0000-4000-8000-000000000070', project_id: PROJECT.id,
      from_revision: 1, to_revision: 2, author: {kind: 'agent', session_id: 'session', turn_id: 'turn'},
      status: 'completed', summary: 'Agent renames A', reverts_change_group_id: null,
      operations: [{op: 'replace_track_clips', track_id: STORY_ID, clips: currentClips}],
      inverse_operations: [{op: 'replace_track_clips', track_id: STORY_ID, clips: previousClips}],
      created_at: PROJECT.updated_at, completed_at: PROJECT.updated_at,
    };
    const human: ProjectChangeGroup = {
      ...agent, id: '00000000-0000-4000-8000-000000000071', from_revision: 2, to_revision: 3,
      author: {kind: 'human'}, summary: 'Human marker edit',
      operations: [{op:'replace_markers', markers:[]}], inverse_operations:[{op:'replace_markers', markers:[]}],
    };
    const revertProjectChangeGroup = vi.fn();
    renderWorkspace({project:{...PROJECT, revision:3}, groups: [human, agent], revertProjectChangeGroup});
    const note = await screen.findByLabelText('时间轴修改 1');
    fireEvent.click(within(note).getByRole('button', {name: '撤销这组修改'}));
    await waitFor(() => expect(revertProjectChangeGroup).toHaveBeenCalledWith(PROJECT.id, agent.id, 3));
  });
  it('undo targets latest interrupted Agent edits before older human edits', async () => {
    const earlier: ProjectChangeGroup = {
      id: '00000000-0000-4000-8000-000000000024', project_id: PROJECT.id,
      from_revision: 0, to_revision: 1, author: {kind: 'human'}, status: 'completed',
      summary: 'Earlier human edit', reverts_change_group_id: null,
      operations: [{op: 'replace_markers', markers: []}], inverse_operations: [{op: 'replace_markers', markers: []}],
      created_at: PROJECT.updated_at, completed_at: PROJECT.updated_at,
    };
    const interrupted: ProjectChangeGroup = {
      ...earlier, id: '00000000-0000-4000-8000-000000000025',
      from_revision: 1, to_revision: 2, status: 'interrupted',
      author: {kind: 'agent', session_id: '00000000-0000-4000-8000-000000000026', turn_id: '00000000-0000-4000-8000-000000000027'},
      summary: 'Stopped after valid Agent edits',
    };
    const revertProjectChangeGroup = vi.fn();
    renderWorkspace({project: {...PROJECT, revision: 2}, groups: [interrupted, earlier], revertProjectChangeGroup});
    const timeline = await screen.findByRole('region', {name: '时间轴'});
    fireEvent.keyDown(timeline, {key: 'z', ctrlKey: true});
    await waitFor(() => expect(revertProjectChangeGroup).toHaveBeenCalledWith(PROJECT.id, interrupted.id, 2));
  });
  it('disabled Story selection cannot offer nesting', async () => {
    const project: Project = {
      ...PROJECT, document: {...PROJECT.document, tracks: PROJECT.document.tracks.map(track => ({
        ...track, clips: track.clips.map(item => item.id === CLIP_A
          ? {...item, placement: {...item.placement, enabled: false}} : item),
      }))},
    };
    renderWorkspace({project});
    await screen.findByRole('region', {name: '时间轴'});
    fireEvent.click(screen.getByRole('button', {name: /A 5\.0s · 未录制/u}));
    fireEvent.click(screen.getByRole('button', {name: /B 5\.0s · 已录制/u}), {ctrlKey: true});
    openTimelineCommands();
    expect(screen.getByRole('menuitem', {name: '从所选片段创建嵌套序列…'}).getAttribute('aria-disabled')).toBe('true');
  });

  it('Edit Lease blocks group and nest menus on unlocked tracks', async () => {
    renderWorkspace({lease: {
      id:'00000000-0000-4000-8000-000000000040', project_id:PROJECT.id,
      session_id:'00000000-0000-4000-8000-000000000041',
      turn_id:'00000000-0000-4000-8000-000000000042', base_revision:1,
      acquired_at:'2026-08-28T10:00:00Z', heartbeat_at:'2026-08-28T10:00:01Z',
    }});
    await screen.findByText('Agent 正在编辑 · 你暂时只能查看');
    fireEvent.click(screen.getByRole('button', {name: /A 5\.0s · 未录制/u}));
    fireEvent.click(screen.getByRole('button', {name: /B 5\.0s · 已录制/u}), {ctrlKey: true});
    openTimelineCommands();
    expect(screen.getByRole('menuitem', {name: '组合所选片段'}).getAttribute('aria-disabled')).toBe('true');
    expect(screen.getByRole('menuitem', {name: '从所选片段创建嵌套序列…'}).getAttribute('aria-disabled')).toBe('true');
  });

  it('enabled selection permits nesting as the positive control', async () => {
    renderWorkspace();
    await screen.findByRole('region', {name: '时间轴'});
    fireEvent.click(screen.getByRole('button', {name: /A 5\.0s · 未录制/u}));
    fireEvent.click(screen.getByRole('button', {name: /B 5\.0s · 已录制/u}), {ctrlKey: true});
    openTimelineCommands();
    expect(screen.getByRole('menuitem', {name: '从所选片段创建嵌套序列…'}).getAttribute('aria-disabled')).not.toBe('true');
  });
});


describe('unified project workspace — layout, interchange and mixer', () => {
  it('keeps an unsent Agent draft across Dock panel hiding and viewport changes', async () => {
    const viewport = stubMatchMedia(1100);
    try {
      renderWorkspace({});
      fireEvent.click(await screen.findByRole('button', { name: 'Agent' }));
      const input = await screen.findByPlaceholderText('告诉 Agent 要调整什么…');
      fireEvent.change(input, { target: { value: '保留尚未发送的想法' } });
      fireEvent.click(screen.getByRole('button', {name: '隐藏面板 Agent'}));
      await waitFor(() => expect(screen.queryByRole('complementary', {name: 'Agent 面板'})).toBeNull());
      fireEvent.click(screen.getByRole('button', { name: 'Agent' }));
      expect((await screen.findByPlaceholderText<HTMLInputElement>('告诉 Agent 要调整什么…')).value).toBe('保留尚未发送的想法');
      act(() => viewport.setWidth(1440));
      await waitFor(() => expect(screen.getByPlaceholderText<HTMLInputElement>('告诉 Agent 要调整什么…').value).toBe('保留尚未发送的想法'));
    } finally {
      viewport.restore();
    }
  });
  it('restores a project task outside the Agent without starting work or automatically resuming an old conversation', async () => {
    const task: ActivityItem = {
      id: 'export:restored-export', kind: 'export', subtype: 'project', job_id: 'restored-export',
      context_id: PROJECT.id, project_id: null, subject: 'Existing export', status: 'completed', stage: null,
      progress_percent: null, completed_units: null, total_units: null, unit: null,
      error: null, failure: null, created_at: PROJECT.created_at, updated_at: PROJECT.updated_at,
      available_actions: ['open_outputs'],
    };
    const listActivities = vi.fn(() => Promise.resolve({ items: [task], total: 1, page: 1, page_size: 20,
      summary: { total: 1, active: 0, completed: 1, failed: 0, cancelled: 0 } }));
    const getActivity = vi.fn(() => Promise.resolve(task));
    const streamAgentChat = vi.fn();
    const exportProject = vi.fn();
    renderWorkspace({ listActivities, getActivity, streamAgentChat, exportProject,
      route: `/projects/${PROJECT.id}?session=restored-session`,
      session: { id: 'restored-session', title: 'Existing conversation', created_at: PROJECT.created_at, updated_at: PROJECT.updated_at, entries: [] },
    });
    await waitFor(() => expect(getActivity).toHaveBeenCalledWith('export', 'restored-export', expect.any(AbortSignal)));
    runProjectCommand('作品任务');
    expect(await screen.findByRole('dialog', { name: '作品任务' })).toBeTruthy();
    expect(within(screen.getByRole('dialog', { name: '作品任务' })).getByText('导出完成')).toBeTruthy();
    expect(listActivities).toHaveBeenCalledWith(expect.objectContaining({ project_id: PROJECT.id }), expect.any(AbortSignal));
    expect(streamAgentChat).not.toHaveBeenCalled();
    expect(exportProject).not.toHaveBeenCalled();
  });

  it('keeps source selection while switching between Source and Program tabs', async () => {
    renderWorkspace({ project: RECORDED_PROJECT });
    const sourceTab = await screen.findByRole('tab', {name: '源预览'});
    expect(sourceTab.getAttribute('aria-selected')).toBe('false');
    expect(screen.queryByRole('slider', { name: '源素材播放头' })).toBeNull();
    fireEvent.click(screen.getByRole('option', { name: '选择素材 B' }));
    fireEvent.click(screen.getByRole('button', {name: '检查源片段'}));
    expect(sourceTab.getAttribute('aria-selected')).toBe('true');
    expect(screen.getByRole('slider', { name: '源素材播放头' })).toBeTruthy();
    fireEvent.click(screen.getByRole('tab', {name: '成片预览'}));
    expect(screen.getByRole('option', { name: '选择素材 B' }).getAttribute('aria-selected')).toBe('true');
    expect(screen.queryByRole('slider', { name: '源素材播放头' })).toBeNull();
  });
  it('hosts Project, monitors, Timeline and Agent in one dockable workspace', async () => {
    renderWorkspace();

    expect(await screen.findByRole('heading', { name: '统一作品' })).toBeTruthy();
    expect(screen.queryByRole('heading', { name: 'NiKo 3 分钟集锦' })).toBeNull();
    expect(screen.queryByText('创建于 2 小时前')).toBeNull();
    expect(screen.getByText('1 个素材未就绪')).toBeTruthy();
    expect(screen.queryByText('Agent 修改待审阅')).toBeNull();
    expect(await screen.findByRole('region', { name: '视频预览' })).toBeTruthy();
    expect(screen.getByRole('region', { name: '战术示意' })).toBeTruthy();
    expect(screen.getByRole('region', { name: '时间轴' })).toBeTruthy();
    // Studio preset: Agent is a left-column tab next to Project media.
    expect(screen.queryByRole('complementary', {name: 'Agent 面板'})).not.toBeNull();
    expect(screen.getByRole('tab', { name: '项目素材' })).toBeTruthy();
    expect(screen.getByRole('tab', { name: '成片预览' })).toBeTruthy();
    expect(screen.getByRole('tab', { name: '战术示意' })).toBeTruthy();
    expect(screen.getByRole('tab', { name: '片段属性' })).toBeTruthy();
    expect(screen.getByRole('tab', { name: '时间轴' })).toBeTruthy();
    expect(screen.queryByText('修改注释')).toBeNull();
    expect(screen.getByRole('tab', { name: '源预览' })).toBeTruthy();
    expect(screen.getByRole('tab', { name: 'Agent' })).toBeTruthy();
    expect(screen.getByRole('tab', { name: '音轨混音器' })).toBeTruthy();
    expect(document.querySelector('[data-dock-panel="project"]')).toBeTruthy();
    expect(document.querySelector('[data-dock-panel="inspector"]')).toBeTruthy();
    runWorkspaceLayoutCommand('显示与隐藏面板…');
    const panels = screen.getByRole('dialog', {name: '工作区面板'});
    expect(within(panels).getByRole('button', {name: '隐藏 Agent'})).toBeTruthy();
    expect(within(panels).getByRole('button', {name: '隐藏 音轨混音器'})).toBeTruthy();
    expect(within(panels).getByRole('button', {name: '隐藏 项目素材'})).toBeTruthy();
    expect(within(panels).getByRole('button', {name: '隐藏 片段属性'})).toBeTruthy();
  });

  it('exports the canonical timeline as an OTIO document through the native save seam', async () => {
    const saveBytes = vi.fn<NativeShell['saveBytes']>(() => Promise.resolve('C:\\Temp\\timeline.otio'));
    renderWorkspace({ shell: { ...unavailableNativeShell, available: true, saveBytes } });

    fireEvent.pointerDown(await screen.findByRole('button', { name: '更多作品操作' }), { button: 0, ctrlKey: false });
    fireEvent.click(screen.getByRole('menuitem', { name: '导出 OpenTimelineIO…' }));

    await waitFor(() => expect(saveBytes).toHaveBeenCalledTimes(1));
    const options = saveBytes.mock.calls[0]![0];
    expect(options.defaultFileName).toBe('统一作品.otio');
    const document = JSON.parse(new TextDecoder().decode(options.bytes));
    expect(document).toMatchObject({ OTIO_SCHEMA: 'Timeline.1', name: '统一作品' });
    expect(document.tracks.children[0].metadata.vibe_cs.track_kind).toBe('video');
  });

  it('imports an OTIO document as one canonical Project patch', async () => {
    const imported = {
      OTIO_SCHEMA: 'Timeline.1',
      name: 'Imported',
      metadata: {},
      global_start_time: null,
      tracks: {
        OTIO_SCHEMA: 'Stack.1', name: 'tracks', source_range: null, effects: [], markers: [], metadata: {}, enabled: true,
        children: [{
          OTIO_SCHEMA: 'Track.1', name: 'Imported Story', kind: 'Video', source_range: null, effects: [], markers: [], metadata: {}, enabled: true,
          children: [{
            OTIO_SCHEMA: 'Clip.2', name: 'Imported Clip', enabled: true, effects: [], markers: [], metadata: {},
            source_range: {
              OTIO_SCHEMA: 'TimeRange.1',
              start_time: { OTIO_SCHEMA: 'RationalTime.1', value: 60, rate: 60 },
              duration: { OTIO_SCHEMA: 'RationalTime.1', value: 120, rate: 60 },
            },
            media_reference: { OTIO_SCHEMA: 'MissingReference.1', name: 'Imported Clip', metadata: {} },
          }],
        }],
      },
    };
    const applyProjectPatch = vi.fn();
    renderWorkspace({
      applyProjectPatch,
      shell: {
        ...unavailableNativeShell,
        available: true,
        chooseFile: () => Promise.resolve('C:\\Temp\\import.otio'),
        readBytes: () => Promise.resolve(new TextEncoder().encode(JSON.stringify(imported))),
      },
    });

    fireEvent.pointerDown(await screen.findByRole('button', { name: '更多作品操作' }), { button: 0, ctrlKey: false });
    fireEvent.click(screen.getByRole('menuitem', { name: '导入 OTIO / XML / EDL…' }));
    await waitFor(() => expect(applyProjectPatch).toHaveBeenCalledWith(expect.objectContaining({
      project_id: PROJECT.id,
      base_revision: PROJECT.revision,
      scope: { kind: 'project' },
      operations: [
        expect.objectContaining({
          op: 'replace_track',
          track_id: STORY_ID,
          track: expect.objectContaining({ name: 'Imported Story', kind: 'video', clips: [expect.objectContaining({
            name: 'Imported Clip',
            material: { kind: 'planned' },
            placement: expect.objectContaining({ start: 0, duration: 2, source_in: 1, source_out: 3 }),
          })] }),
        }),
        { op: 'remove_track', track_id: '00000000-0000-4000-8000-000000000013' },
        { op: 'replace_markers', markers: [] },
      ],
    })));
  });

  it('writes Track Mixer automation through one canonical track replacement', async () => {
    const applyProjectPatch = vi.fn();
    renderWorkspace({ applyProjectPatch });

    await screen.findByRole('region', {name: '时间轴'});
    showWorkspacePanel('音轨混音器');
    const mixer = await screen.findByRole('region', { name: '音轨混音器' });
    const story = within(mixer).getByLabelText('混音轨 Story');
    // Tracks without keyframes default to Off so volume/pan are immediately editable.
    expect(within(story).getByRole<HTMLInputElement>('slider', { name: '轨道音量 Story' }).disabled).toBe(false);
    fireEvent.change(within(story).getByRole('combobox', { name: '自动化模式 Story' }), { target: { value: 'read' } });
    expect(within(story).getByRole<HTMLInputElement>('slider', { name: '轨道音量 Story' }).disabled).toBe(true);
    fireEvent.change(within(story).getByRole('combobox', { name: '自动化模式 Story' }), { target: { value: 'touch' } });
    const volume = within(story).getByRole<HTMLInputElement>('slider', { name: '轨道音量 Story' });
    expect(volume.disabled).toBe(false);
    fireEvent.change(volume, { target: { value: '1.5' } });
    fireEvent.change(volume, { target: { value: '2' } });
    expect(applyProjectPatch).not.toHaveBeenCalled();
    fireEvent.pointerUp(volume);

    await waitFor(() => expect(applyProjectPatch).toHaveBeenCalledWith(expect.objectContaining({
      operations: [{
        op: 'replace_track',
        track_id: STORY_ID,
        track: expect.objectContaining({
          id: STORY_ID,
          keyframes: [expect.objectContaining({ time: 0, property: 'volume', value: 2 })],
        }),
      }],
    })));
    expect(applyProjectPatch).toHaveBeenCalledTimes(1);
  });

});
