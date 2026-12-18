import { fireEvent, screen, waitFor, within } from '@testing-library/react';
import { describe, expect, it, vi } from 'vitest';

import type { AgentSession, AgentSessionEntryDraft, ProjectChangeGroup } from '../../../shared/desktop/dto';
import { CLIP_A, CLIP_B, PROJECT, RECORDABLE_PROJECT, STORY_ID } from './test/workspaceFixtures';
import { registerWorkspaceTestHooks, openAddCommands, openMarkerCommands, renderWorkspace, runMarkerCommand, stepTimelineSeconds } from './test/workspaceTestHarness';

vi.mock('flexlayout-react', async (importOriginal) => (await import('./test/flexlayoutMock')).createFlexLayoutMock(importOriginal));

registerWorkspaceTestHooks();

describe('unified project workspace — agent delivery review and edit lease', () => {
  it('offers delivery only for a change made by the current session after its latest instruction', async () => {
    const session: AgentSession = {
      id: '00000000-0000-4000-8000-000000000050',
      title: 'Agent · 统一作品',
      created_at: '2026-08-28T10:00:00Z',
      updated_at: '2026-08-28T10:02:00Z',
      entries: [
        { kind: 'user', id: 'u-2', at: '2026-08-28T10:01:00Z', content: '只读取，不要修改' },
        {
          kind: 'assistant',
          id: 'a-2',
          at: '2026-08-28T10:02:00Z',
          content: '已读取，没有修改。',
          tool_calls: [{ id: 'request-2:tool:1', name: 'read_workspace', input: {}, output: { revision: 1 }, status: 'completed' }],
          status: 'completed',
          request_id: 'request-2',
          retry_of: null,
          error: null,
          metadata: null,
        },
      ],
    };
    const oldGroup: ProjectChangeGroup = {
      id: '00000000-0000-4000-8000-000000000051',
      project_id: PROJECT.id,
      from_revision: 1,
      to_revision: 2,
      author: { kind: 'agent', session_id: session.id, turn_id: 'old-turn' },
      status: 'completed',
      summary: '更早的修改',
      reverts_change_group_id: null,
      operations: [],
      inverse_operations: [],
      created_at: '2026-08-28T09:00:00Z',
      completed_at: '2026-08-28T09:00:01Z',
    };

    renderWorkspace({ session, groups: [oldGroup] });
    expect(await screen.findByText('已读取，没有修改。', undefined, { timeout: 5_000 })).toBeTruthy();
    expect(screen.queryByRole('button', { name: '接受修改' })).toBeNull();
  });

  it('offers delivery actions for the current session change', async () => {
    const session: AgentSession = {
      id: '00000000-0000-4000-8000-000000000060',
      title: 'Agent · 统一作品',
      created_at: '2026-08-28T10:00:00Z',
      updated_at: '2026-08-28T10:02:00Z',
      entries: [
        { kind: 'user', id: 'u-3', at: '2026-08-28T10:01:00Z', content: '重排时间线' },
        {
          kind: 'assistant',
          id: 'a-3',
          at: '2026-08-28T10:02:00Z',
          content: '已经完成。',
          tool_calls: [{ id: 'request-3:tool:1', name: 'replace_story_timeline', input: {}, output: { revision: 2 }, status: 'completed' }],
          status: 'completed',
          request_id: 'request-3',
          retry_of: null,
          error: null,
          metadata: null,
        },
      ],
    };
    const currentGroup: ProjectChangeGroup = {
      id: '00000000-0000-4000-8000-000000000061',
      project_id: PROJECT.id,
      from_revision: 1,
      to_revision: 2,
      author: { kind: 'agent', session_id: session.id, turn_id: 'request-3' },
      status: 'completed',
      summary: '重排时间线',
      reverts_change_group_id: null,
      operations: [],
      inverse_operations: [],
      created_at: '2026-08-28T10:01:30Z',
      completed_at: '2026-08-28T10:01:31Z',
    };

    const appendAgentSessionEntry = vi.fn(async (_sessionId: string, draft: AgentSessionEntryDraft) => {
      if (draft.kind !== 'tool_decision') throw new Error('expected delivery decision');
      return {
        kind: 'tool_decision' as const,
        id: 'delivery-review',
        at: '2026-08-28T10:03:00Z',
        tool_call_id: draft.tool_call_id,
        decision: draft.decision,
        content: draft.content,
      };
    });
    renderWorkspace({ session, groups: [currentGroup], appendAgentSessionEntry });
    expect(await screen.findByRole('button', { name: '接受修改' })).toBeTruthy();
    expect(screen.getByRole('button', { name: '退回修改' })).toBeTruthy();
    expect(screen.getByRole('button', { name: '直接修改' })).toBeTruthy();
    fireEvent.click(screen.getByRole('button', { name: '接受修改' }));
    await waitFor(() => expect(appendAgentSessionEntry).toHaveBeenCalledWith(session.id, {
      kind: 'tool_decision',
      tool_call_id: `delivery:${currentGroup.id}`,
      decision: 'approved',
      content: '已接受这组 Agent 修改。',
    }));
  });

  it('collects return feedback in the existing Agent input before starting a revision turn', async () => {
    const session: AgentSession = {
      id: '00000000-0000-4000-8000-000000000064',
      title: 'Agent · return feedback',
      created_at: '2026-08-28T10:00:00Z',
      updated_at: '2026-08-28T10:02:00Z',
      entries: [
        { kind: 'user', id: 'u-return', at: '2026-08-28T10:01:00Z', content: '新增标记' },
        {
          kind: 'assistant', id: 'a-return', at: '2026-08-28T10:02:00Z', content: '已经完成。',
          tool_calls: [], status: 'completed', request_id: 'request-return', retry_of: null, error: null, metadata: null,
        },
      ],
    };
    const group: ProjectChangeGroup = {
      id: '00000000-0000-4000-8000-000000000065',
      project_id: PROJECT.id,
      from_revision: 1,
      to_revision: 2,
      author: { kind: 'agent', session_id: session.id, turn_id: 'request-return' },
      status: 'completed',
      summary: '新增标记',
      reverts_change_group_id: null,
      operations: [],
      inverse_operations: [],
      created_at: '2026-08-28T10:01:30Z',
      completed_at: '2026-08-28T10:01:31Z',
    };
    let sequence = 0;
    const appendAgentSessionEntry = vi.fn(async (_sessionId: string, draft: AgentSessionEntryDraft) => {
      sequence += 1;
      if (draft.kind !== 'tool_decision') throw new Error('only human decisions may be appended');
      return {
        kind: 'tool_decision' as const, id: `decision-${sequence}`, at: '2026-08-28T10:03:00Z',
        tool_call_id: draft.tool_call_id, decision: draft.decision, content: draft.content,
      };
    });
    const streamAgentChat = vi.fn(async ({ requestId }: { readonly requestId: string }) => ({
      sessionId: session.id,
      turn: {
        kind: 'assistant' as const, id: 'returned-feedback-turn', at: '2026-08-28T10:03:01Z',
        request_id: requestId, retry_of: null, content: '已按意见修改。',
        status: 'completed' as const, tool_calls: [], error: null, metadata: null,
      },
    }));
    renderWorkspace({
      session,
      groups: [group],
      appendAgentSessionEntry,
      streamAgentChat,
    });

    fireEvent.click(await screen.findByRole('button', { name: '退回修改' }));
    expect(appendAgentSessionEntry).not.toHaveBeenCalled();
    expect(screen.getByText('说明需要 Agent 修改什么')).toBeTruthy();
    const feedback = screen.getByPlaceholderText('告诉 Agent 要调整什么…');
    await waitFor(() => expect(document.activeElement).toBe(feedback));
    fireEvent.change(feedback, { target: { value: '删除第二个标记，保留第一个标记。' } });
    fireEvent.click(screen.getByRole('button', { name: '发送修改意见' }));

    await waitFor(() => expect(appendAgentSessionEntry).toHaveBeenCalledWith(session.id, {
      kind: 'tool_decision',
      tool_call_id: `delivery:${group.id}`,
      decision: 'rejected',
      content: '已退回这组 Agent 修改。修改意见：删除第二个标记，保留第一个标记。',
    }));
    await waitFor(() => expect(streamAgentChat).toHaveBeenCalledWith(
      expect.objectContaining({ message: '退回修改意见：删除第二个标记，保留第一个标记。' }),
      expect.any(Function),
    ));
  });

  it('restores an accepted delivery review against its exact Agent Change Group', async () => {
    const groupId = '00000000-0000-4000-8000-000000000063';
    const session: AgentSession = {
      id: '00000000-0000-4000-8000-000000000062',
      title: 'Agent · accepted review',
      created_at: '2026-08-28T10:00:00Z',
      updated_at: '2026-08-28T10:03:00Z',
      entries: [
        { kind: 'user', id: 'u-review', at: '2026-08-28T10:01:00Z', content: '重排时间线' },
        {
          kind: 'assistant', id: 'a-review', at: '2026-08-28T10:02:00Z', content: '已经完成。',
          tool_calls: [], status: 'completed', request_id: 'request-review', retry_of: null, error: null, metadata: null,
        },
        {
          kind: 'tool_decision', id: 'delivery-review', at: '2026-08-28T10:03:00Z',
          tool_call_id: `delivery:${groupId}`, decision: 'approved', content: '已接受这组 Agent 修改。',
        },
      ],
    };
    const group: ProjectChangeGroup = {
      id: groupId,
      project_id: PROJECT.id,
      from_revision: 1,
      to_revision: 2,
      author: { kind: 'agent', session_id: session.id, turn_id: 'request-review' },
      status: 'completed',
      summary: '重排时间线',
      reverts_change_group_id: null,
      operations: [],
      inverse_operations: [],
      created_at: '2026-08-28T10:01:30Z',
      completed_at: '2026-08-28T10:01:31Z',
    };

    renderWorkspace({ session, groups: [group] });
    expect(await screen.findByText('已接受 Agent 修改')).toBeTruthy();
    expect(screen.getByText(groupId)).toBeTruthy();
    expect(screen.queryByRole('button', { name: '接受修改' })).toBeNull();
    expect(screen.queryByText('Agent 修改待审阅')).toBeNull();
  });

  it('sends the visible timeline context and locks human controls before Lease polling', async () => {
    const session: AgentSession = {
      id: '00000000-0000-4000-8000-000000000070',
      title: 'Agent · 统一作品',
      created_at: '2026-08-28T10:00:00Z',
      updated_at: '2026-08-28T10:00:00Z',
      entries: [],
    };
    let finishStream!: () => void;
    const pendingStream = new Promise<void>((resolve) => { finishStream = resolve; });
    const streamAgentChat = vi.fn(async ({ requestId }: { readonly requestId: string }) => {
      await pendingStream;
      return {
        sessionId: session.id,
        turn: {
          kind: 'assistant' as const, id: 'stream-assistant', at: PROJECT.updated_at,
          request_id: requestId, retry_of: null, content: '已完成。',
          status: 'completed' as const, tool_calls: [], error: null, metadata: null,
        },
      };
    });
    const appendAgentSessionEntry = vi.fn();
    renderWorkspace({
      session,
      lease: null,
      streamAgentChat,
      appendAgentSessionEntry,
      cancelAgentChat: vi.fn(async () => true),
    });

    fireEvent.click(await screen.findByRole('button', { name: /A 5\.0s/u }));
    fireEvent.click(screen.getByRole('button', { name: /B 5\.0s/u }), { ctrlKey: true });
    const playhead = screen.getByRole('slider', { name: '时间轴播放头' });
    fireEvent.keyDown(playhead, { key: 'Home' });
    stepTimelineSeconds(playhead, 2);
    runMarkerCommand('在播放头标记入点');
    stepTimelineSeconds(playhead, 2);
    runMarkerCommand('在播放头标记出点');
    const input = await screen.findByPlaceholderText('告诉 Agent 要调整什么…');
    fireEvent.change(input, { target: { value: '只添加一个标记' } });
    fireEvent.click(screen.getByRole('button', { name: '发送给 Agent' }));
    await waitFor(() => expect(streamAgentChat).toHaveBeenCalledTimes(1));
    expect(streamAgentChat).toHaveBeenCalledWith(
      expect.objectContaining({
        workspaceContext: expect.objectContaining({
          selectedClipId: CLIP_B, selectedClipIds: [CLIP_A, CLIP_B],
          playheadSeconds: expect.closeTo(4, 6), rangeInSeconds: 2, rangeOutSeconds: 4,
          targetTrackIds: expect.arrayContaining([STORY_ID]),
        }),
      }),
      expect.any(Function),
    );

    expect(screen.getByText('Agent 正在编辑 · 你暂时只能查看')).toBeTruthy();
    openAddCommands();
    expect(screen.getByRole('menuitem', { name: '在播放头添加文字' }).getAttribute('aria-disabled')).toBe('true');
    fireEvent.keyDown(screen.getByRole('menu', { name: '添加到时间轴' }), { key: 'Escape' });
    openMarkerCommands();
    expect(screen.getByRole('menuitem', { name: '在播放头添加标记' }).getAttribute('aria-disabled')).toBe('true');
    fireEvent.keyDown(screen.getByRole('menu', { name: '标记操作' }), { key: 'Escape' });

    finishStream();
    await waitFor(() => expect(screen.queryByText('Agent 正在编辑 · 你暂时只能查看')).toBeNull());
    expect(appendAgentSessionEntry).not.toHaveBeenCalled();
    await waitFor(() => expect(screen.getByRole('button', { name: '添加到时间轴' })).toBeTruthy());
    openAddCommands();
    expect(screen.getByRole('menuitem', { name: '在播放头添加文字' }).getAttribute('aria-disabled')).not.toBe('true');
    fireEvent.keyDown(screen.getByRole('menu', { name: '添加到时间轴' }), { key: 'Escape' });
    openMarkerCommands();
    expect(screen.getByRole('menuitem', { name: '在播放头添加标记' }).getAttribute('aria-disabled')).not.toBe('true');
  }, 30_000);

  it('shows the Agent lease inside the conversation and makes human controls read-only', async () => {
    renderWorkspace({
      project: {
        ...PROJECT,
        document: {
          ...PROJECT.document,
          tracks: PROJECT.document.tracks.map((track) => track.id === STORY_ID
            ? { ...track, locked: true }
            : track),
        },
      },
      lease: {
        id: '00000000-0000-4000-8000-000000000040',
        project_id: PROJECT.id,
        session_id: '00000000-0000-4000-8000-000000000041',
        turn_id: '00000000-0000-4000-8000-000000000042',
        base_revision: 1,
        acquired_at: '2026-08-28T10:00:00Z',
        heartbeat_at: '2026-08-28T10:00:01Z',
      },
    });

    expect(await screen.findByText('Agent 正在编辑 · 你暂时只能查看')).toBeTruthy();
    expect(screen.getByPlaceholderText<HTMLInputElement>('告诉 Agent 要调整什么…').disabled).toBe(true);
    expect(within(screen.getByRole('group', { name: 'Story' })).getByRole<HTMLButtonElement>('button', { name: '切换轨道锁定' }).disabled).toBe(true);
    fireEvent.doubleClick(screen.getByRole('button', { name: /A 5\.0s · 未录制/u }));
    expect((await screen.findByRole<HTMLInputElement>('textbox', { name: '名称' })).disabled).toBe(true);
  });

  it('lets query alerts be dismissed and opens a right-click clip context menu', async () => {
    renderWorkspace({
      getProjectDeliveryGate: vi.fn(() => Promise.reject(new Error('gate unavailable'))),
    });

    expect(await screen.findByText(/gate unavailable/u)).toBeTruthy();
    fireEvent.click(screen.getByRole('button', { name: '关闭提示' }));
    await waitFor(() => expect(screen.queryByText(/gate unavailable/u)).toBeNull());

    const clipButton = screen.getByRole('button', { name: /A 5\.0s · 未录制/u });
    fireEvent.contextMenu(clipButton, { clientX: 120, clientY: 160 });
    const menu = await screen.findByRole('menu', { name: '片段右键菜单' });
    expect(within(menu).getByRole('menuitem', { name: '删除所选片段' })).toBeTruthy();
  });

  it('does not trigger an unsolicited agent message when a user-confirmed export recording finishes', async () => {
    const streamAgentChat = vi.fn();
    const getActivity = vi.fn(() => Promise.resolve({
      id: 'recording:job-manual',
      kind: 'recording',
      subtype: null,
      job_id: 'job-manual',
      context_id: PROJECT.id,
      project_id: PROJECT.id,
      subject: PROJECT.name,
      status: 'completed',
      stage: null,
      progress_percent: 100,
      completed_units: 1,
      total_units: 1,
      unit: 'clips',
      error: null,
      failure: null,
      created_at: PROJECT.created_at,
      updated_at: PROJECT.updated_at,
      available_actions: [],
    }));
    const createProjectRecordingPlan = vi.fn(() => Promise.resolve({ plan_id: 'plan-manual' }));
    const executeRecordingPlan = vi.fn(() => Promise.resolve({ job_id: 'job-manual', status: 'running' }));

    renderWorkspace({
      project: RECORDABLE_PROJECT,
      session: {
        id: 'session-saved-1',
        title: '历史对话',
        entries: [],
        created_at: '2026-08-28T09:00:00Z',
        updated_at: '2026-08-28T09:00:00Z',
      },
      streamAgentChat,
      createProjectRecordingPlan,
      executeRecordingPlan,
      getActivity,
    });

    fireEvent.click(await screen.findByRole('button', { name: '导出成片' }));
    fireEvent.click(screen.getByRole('button', { name: '录制并导出' }));
    await waitFor(() => expect(executeRecordingPlan).toHaveBeenCalled());
    await waitFor(() => expect(getActivity).toHaveBeenCalled());
    expect(streamAgentChat).not.toHaveBeenCalled();
  });
});
