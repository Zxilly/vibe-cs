import { fireEvent, screen, waitFor, within } from '@testing-library/react';
import { describe, expect, it, vi } from 'vitest';

import type { AgentSession, ProjectChangeGroup } from '../../../shared/desktop/dto';
import { CLIP_A, CLIP_B, PROJECT, RECORDABLE_PROJECT, STORY_ID } from './test/workspaceFixtures';
import {
  openAddCommands,
  openMarkerCommands,
  registerWorkspaceTestHooks,
  renderWorkspace,
  runMarkerCommand,
  stepTimelineSeconds,
} from './test/workspaceTestHarness';

vi.mock('flexlayout-react', async (importOriginal) => (await import('./test/flexlayoutMock')).createFlexLayoutMock(importOriginal));

registerWorkspaceTestHooks();

describe('unified project workspace — zero-ceremony Agent edits and non-blocking streaming', () => {
  it('applies Agent edits without mandatory accept/return ceremony and supports one-click undo', async () => {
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
      operations: [{ op: 'replace_markers', markers: [] }],
      inverse_operations: [{ op: 'replace_markers', markers: [] }],
      created_at: '2026-08-28T10:01:30Z',
      completed_at: '2026-08-28T10:01:31Z',
    };
    const revertProjectChangeGroup = vi.fn(async () => ({
      project: PROJECT,
      change_group: { ...currentGroup, id: 'revert-1', reverts_change_group_id: currentGroup.id },
    }));
    const appendAgentSessionEntry = vi.fn();

    renderWorkspace({
      session,
      groups: [currentGroup],
      revertProjectChangeGroup,
      appendAgentSessionEntry,
    });

    expect(await screen.findByText('已经完成。', undefined, { timeout: 5_000 })).toBeTruthy();
    expect(screen.queryByRole('button', { name: '接受修改' })).toBeNull();
    expect(screen.queryByRole('button', { name: '退回修改' })).toBeNull();
    expect(screen.queryByRole('button', { name: '直接修改' })).toBeNull();

    fireEvent.click(screen.getByRole('button', { name: '撤销修改' }));
    await waitFor(() =>
      expect(revertProjectChangeGroup).toHaveBeenCalledWith(PROJECT.id, currentGroup.id, PROJECT.revision),
    );
    expect(appendAgentSessionEntry).not.toHaveBeenCalled();
  });

  it('sends visible timeline context and keeps human timeline controls interactive while Agent streams', async () => {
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
          kind: 'assistant' as const,
          id: 'stream-assistant',
          at: PROJECT.updated_at,
          request_id: requestId,
          retry_of: null,
          content: '已完成。',
          status: 'completed' as const,
          tool_calls: [],
          error: null,
          metadata: null,
        },
      };
    });
    const appendAgentSessionEntry = vi.fn();
    renderWorkspace({
      session,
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
          selectedClipId: CLIP_B,
          selectedClipIds: [CLIP_A, CLIP_B],
          playheadSeconds: expect.closeTo(4, 6),
          rangeInSeconds: 2,
          rangeOutSeconds: 4,
          targetTrackIds: expect.arrayContaining([STORY_ID]),
        }),
      }),
      expect.any(Function),
    );

    expect(screen.getByText('Agent 运行中')).toBeTruthy();
    openAddCommands();
    expect(screen.getByRole('menuitem', { name: '在播放头添加文字' }).getAttribute('aria-disabled')).not.toBe('true');
    fireEvent.keyDown(screen.getByRole('menu', { name: '添加到时间轴' }), { key: 'Escape' });
    openMarkerCommands();
    expect(screen.getByRole('menuitem', { name: '在播放头添加标记' }).getAttribute('aria-disabled')).not.toBe('true');
    fireEvent.keyDown(screen.getByRole('menu', { name: '标记操作' }), { key: 'Escape' });

    finishStream();
    await waitFor(() => expect(screen.queryByText('Agent 运行中')).toBeNull());
    expect(appendAgentSessionEntry).not.toHaveBeenCalled();
  }, 30_000);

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
    const startProjectRecording = vi.fn(() => Promise.resolve({ job_id: 'job-manual', status: 'running' }));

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
      startProjectRecording,
      getActivity,
    });

    fireEvent.click(await screen.findByRole('button', { name: '导出成片' }));
    fireEvent.click(screen.getByRole('button', { name: '录制并导出' }));
    await waitFor(() => expect(startProjectRecording).toHaveBeenCalled());
    await waitFor(() => expect(getActivity).toHaveBeenCalled());
    expect(streamAgentChat).not.toHaveBeenCalled();
  });
});
