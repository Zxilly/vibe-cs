import { fireEvent, screen, waitFor, within } from '@testing-library/react';
import { describe, expect, it, vi } from 'vitest';

import type { AgentSession, AgentSessionEntryDraft, Project } from '../../../shared/desktop/dto';
import { unavailableNativeShell } from '../../../data/nativeShell';
import { CLIP_A, PROJECT, RECORDED_PROJECT, STORY_ID } from './test/workspaceFixtures';
import { registerWorkspaceTestHooks, renderWorkspace, runTrackCommand } from './test/workspaceTestHarness';

vi.mock('flexlayout-react', async (importOriginal) => (await import('./test/flexlayoutMock')).createFlexLayoutMock(importOriginal));

registerWorkspaceTestHooks();

describe('unified project workspace — track controls, keyframes and agent HITL', () => {
  it('toggles video output through track.hidden instead of muting its audio', async () => {
    const applyProjectPatch = vi.fn();
    renderWorkspace({ applyProjectPatch });

    fireEvent.click(await screen.findByRole('button', { name: '切换视频轨道显示' }));
    await waitFor(() => expect(applyProjectPatch).toHaveBeenCalledWith(expect.objectContaining({
      operations: [{
        op: 'replace_track',
        track_id: STORY_ID,
        track: expect.objectContaining({ hidden: true, muted: false }),
      }],
    })));
  });

  it('Soloes an audio track through the canonical replace-track operation', async () => {
    const applyProjectPatch = vi.fn();
    renderWorkspace({ applyProjectPatch });

    const music = await screen.findByRole('group', { name: 'Music' });
    fireEvent.click(within(music).getByRole('button', { name: '切换 Solo Music' }));

    await waitFor(() => expect(applyProjectPatch).toHaveBeenCalledWith(expect.objectContaining({
      operations: [{
        op: 'replace_track',
        track_id: '00000000-0000-4000-8000-000000000013',
        track: expect.objectContaining({ solo: true }),
      }],
    })));
  });

  it('keeps output-disabled video and text tracks visible while removing them from Program', async () => {
    const textTrackId = '00000000-0000-4000-8000-000000000095';
    const hiddenProject: Project = {
      ...RECORDED_PROJECT,
      document: {
        ...RECORDED_PROJECT.document,
        tracks: [
          ...RECORDED_PROJECT.document.tracks.map((track) => track.id === STORY_ID ? { ...track, hidden: true } : track),
          {
            id: textTrackId,
            name: 'Hidden titles',
            kind: 'text',
            order: RECORDED_PROJECT.document.tracks.length,
            muted: false,
            solo: false,
            volume: 1,
            pan: 0,
            keyframes: [],
            locked: false,
            hidden: true,
            clips: [],
          },
        ],
      },
    };
    renderWorkspace({
      project: hiddenProject,
      shell: {
        ...unavailableNativeShell,
        available: true,
        mediaSrc: (path) => `vibe-cs-media://localhost${path.slice(4)}`,
      },
    });

    expect(await screen.findByRole('group', { name: 'Story' })).toBeTruthy();
    expect(screen.getByRole('group', { name: 'Hidden titles' })).toBeTruthy();
    expect(screen.getAllByRole('button', { name: '切换视频轨道显示' })).toHaveLength(2);
    expect(screen.getByRole('region', { name: '视频预览' }).querySelectorAll('video[data-preview-active="true"]')).toHaveLength(0);
  });

  it('reorders non-Story tracks through the canonical reorder operation', async () => {
    const textTrackId = '00000000-0000-4000-8000-000000000017';
    const reorderPatch = vi.fn();
    renderWorkspace({
      applyProjectPatch: reorderPatch,
      project: {
        ...PROJECT,
        document: {
          ...PROJECT.document,
          tracks: [...PROJECT.document.tracks, {
            id: textTrackId,
            name: 'Notes',
            kind: 'text',
            order: 2,
            muted: false,
            solo: false,
            volume: 1,
            pan: 0,
            keyframes: [],
            locked: false,
            hidden: false,
            clips: [],
          }],
        },
      },
    });

    await screen.findByRole('button', { name: '轨道操作 Music' });
    runTrackCommand('Music', '下移轨道');
    await waitFor(() => expect(reorderPatch).toHaveBeenCalledWith(expect.objectContaining({
      operations: [{
        op: 'reorder_tracks',
        track_ids: [STORY_ID, textTrackId, '00000000-0000-4000-8000-000000000013'],
      }],
    })));
  });

  it('opens clip properties on demand and writes against the same revision', async () => {
    const applyProjectPatch = vi.fn(() => Promise.resolve({
      project: { ...PROJECT, revision: 2 },
      change_group: {
        id: '00000000-0000-4000-8000-000000000020',
        project_id: PROJECT.id,
        from_revision: 1,
        to_revision: 2,
        author: { kind: 'human' },
        status: 'completed',
        summary: '修改 A',
        reverts_change_group_id: null,
        operations: [],
        inverse_operations: [],
        created_at: PROJECT.updated_at,
        completed_at: PROJECT.updated_at,
      },
    }));
    renderWorkspace({ applyProjectPatch });
    const clipButton = await screen.findByRole('button', { name: /A 5\.0s · 未录制/u });
    fireEvent.doubleClick(clipButton);
    const name = await screen.findByRole('textbox', { name: '名称' });
    fireEvent.change(name, { target: { value: 'A revised' } });
    fireEvent.keyDown(name, { key: 'Enter' });
    await waitFor(() => {
      expect(applyProjectPatch).toHaveBeenCalledWith(expect.objectContaining({
        project_id: PROJECT.id,
        base_revision: 1,
        operations: [expect.objectContaining({
          op: 'replace_track_clips',
          track_id: STORY_ID,
          clips: expect.arrayContaining([expect.objectContaining({
            id: CLIP_A,
            name: 'A revised',
          })]),
        })],
      }));
    });
  });

  it('projects grouped keyframe diamonds onto the canonical clip and seeks them', async () => {
    const project: Project = {
      ...PROJECT,
      document: {
        ...PROJECT.document,
        tracks: PROJECT.document.tracks.map((track) => track.id !== STORY_ID ? track : {
          ...track,
          clips: track.clips.map((candidate) => candidate.id !== CLIP_A ? candidate : {
            ...candidate,
            keyframes: [
              { id: 'x-1', time: 1, property: 'x', value: 100, interpolation: 'linear' as const, in_tangent: 0, out_tangent: 0  },
              { id: 'opacity-1', time: 1, property: 'opacity', value: 0.5, interpolation: 'linear' as const, in_tangent: 0, out_tangent: 0  },
              { id: 'x-3', time: 3, property: 'x', value: 200, interpolation: 'linear' as const, in_tangent: 0, out_tangent: 0  },
            ],
          }),
        }),
      },
    };
    renderWorkspace({ project });

    fireEvent.click(await screen.findByRole('button', { name: '关键帧 00:01.000 2 个属性' }));
    expect(Number(screen.getByRole('slider', { name: '时间轴播放头' }).getAttribute('aria-valuenow'))).toBe(1);
    expect(screen.getByRole('button', { name: '关键帧 00:03.000 1 个属性' })).toBeTruthy();
  });

  it('renders Agent text, tool output and HITL in one conversation flow', async () => {
    const session: AgentSession = {
      id: '00000000-0000-4000-8000-000000000030',
      title: 'Agent · 统一作品',
      created_at: '2026-08-28T10:00:00Z',
      updated_at: '2026-08-28T10:01:00Z',
      entries: [
        { kind: 'user', id: 'u-1', at: '2026-08-28T10:00:00Z', content: '剪成三分钟集锦' },
        {
          kind: 'assistant',
          id: 'a-1',
          at: '2026-08-28T10:01:00Z',
          content: '时间线已经重排，接下来需要录制缺失片段。',
          tool_calls: [
            { id: 'request-1:tool:1', name: 'read_workspace', input: {}, output: { revision: 1 }, status: 'completed' },
            {
              id: 'request-1:tool:2',
              name: 'request_confirmation',
              input: { action: 'recording', projectId: PROJECT.id, baseRevision: 1, clipIds: [CLIP_A], summary: '录制缺失片段' },
              output: {
                status: 'requires_human_confirmation',
                action: 'recording',
                projectId: PROJECT.id,
                baseRevision: 1,
                request: {},
              },
              status: 'awaiting_confirmation',
            },
          ],
          status: 'completed',
          request_id: 'request-1',
          retry_of: null,
          error: null,
          metadata: null,
        },
      ],
    };
    renderWorkspace({ session });

    expect(await screen.findByText('剪成三分钟集锦')).toBeTruthy();
    expect(screen.getByText('时间线已经重排，接下来需要录制缺失片段。')).toBeTruthy();
    expect(screen.getByText('读取作品摘要')).toBeTruthy();
    expect(screen.getByText('请求录制片段')).toBeTruthy();
    expect(screen.getByText('需要你的确认')).toBeTruthy();
    expect(screen.getByRole('button', { name: '允许录制' })).toBeTruthy();
    expect(screen.getByRole('button', { name: '拒绝' })).toBeTruthy();
  });

  it('keeps Agent export HITL inside the tool result and disabled until Delivery Gate passes', async () => {
    const session: AgentSession = {
      id: '00000000-0000-4000-8000-000000000034',
      title: 'Agent · blocked export',
      created_at: '2026-08-28T10:00:00Z',
      updated_at: '2026-08-28T10:01:00Z',
      entries: [{
        kind: 'assistant', id: 'a-blocked-export', at: '2026-08-28T10:01:00Z', content: '',
        tool_calls: [{
          id: 'request-blocked:tool:1',
          name: 'request_confirmation',
          input: { action: 'export', projectId: PROJECT.id, baseRevision: PROJECT.revision, summary: '导出成片' },
          output: { status: 'requires_human_confirmation', action: 'export', projectId: PROJECT.id, baseRevision: PROJECT.revision },
          status: 'awaiting_confirmation',
        }],
        status: 'completed', request_id: 'request-blocked', retry_of: null, error: null, metadata: null,
      }],
    };
    renderWorkspace({ session });

    const allow = await screen.findByRole<HTMLButtonElement>('button', { name: '允许导出' });
    expect(allow.disabled).toBe(true);
    expect(screen.getByText('时间线仍有未就绪素材；先录制、重录或重新链接后才能允许导出。')).toBeTruthy();
    expect(screen.queryByText('你 · 确认')).toBeNull();
  });

  it('expires Agent external execution confirmation when the Project revision changes', async () => {
    const session: AgentSession = {
      id: '00000000-0000-4000-8000-000000000035',
      title: 'Agent · stale export',
      created_at: '2026-08-28T10:00:00Z',
      updated_at: '2026-08-28T10:01:00Z',
      entries: [{
        kind: 'assistant', id: 'a-stale-export', at: '2026-08-28T10:01:00Z', content: '',
        tool_calls: [{
          id: 'request-stale:tool:1',
          name: 'request_confirmation',
          input: { action: 'export', projectId: RECORDED_PROJECT.id, baseRevision: RECORDED_PROJECT.revision + 1, summary: '导出成片' },
          output: {
            status: 'requires_human_confirmation', action: 'export',
            projectId: RECORDED_PROJECT.id, baseRevision: RECORDED_PROJECT.revision + 1,
          },
          status: 'awaiting_confirmation',
        }],
        status: 'completed', request_id: 'request-stale', retry_of: null, error: null, metadata: null,
      }],
    };
    renderWorkspace({ project: RECORDED_PROJECT, session });

    expect(await screen.findByText('作品版本已变化，这次请求已经过期。请拒绝后让 Agent 重新请求。')).toBeTruthy();
    expect(screen.getByRole<HTMLButtonElement>('button', { name: '允许导出' }).disabled).toBe(true);
  });

  it('shows an Agent tool error instead of claiming that the edit was committed', async () => {
    const session: AgentSession = {
      id: '00000000-0000-4000-8000-000000000032',
      title: 'Agent · failed patch',
      created_at: '2026-08-28T10:00:00Z',
      updated_at: '2026-08-28T10:01:00Z',
      entries: [{
        kind: 'assistant',
        id: 'a-failed-patch',
        at: '2026-08-28T10:01:00Z',
        content: '',
        tool_calls: [{
          id: 'request-failed:tool:1',
          name: 'edit_project',
          input: { projectId: PROJECT.id, baseRevision: 1 },
          output: { error: 'invalid Project Patch: missing field id' },
          status: 'failed',
        }],
        status: 'completed',
        request_id: 'request-failed',
        retry_of: null,
        error: null,
        metadata: null,
      }],
    };

    renderWorkspace({ session });

    expect(await screen.findByText('执行失败')).toBeTruthy();
    expect(screen.getByText(/invalid Project Patch: missing field id/u)).toBeTruthy();
    expect(screen.queryByText('增量修改已提交到统一时间线。')).toBeNull();
  });

  it('renders Agent GitHub-flavored Markdown tables as accessible tables', async () => {
    const openExternalUrl = vi.fn(() => Promise.resolve(true));
    const session: AgentSession = {
      id: '00000000-0000-4000-8000-000000000030',
      title: 'Agent · Markdown',
      created_at: '2026-08-28T10:00:00Z',
      updated_at: '2026-08-28T10:01:00Z',
      entries: [{
        kind: 'assistant', id: 'a-markdown', at: '2026-08-28T10:01:00Z',
        content: '| 交付项 | 说明 |\n| --- | --- |\n| 时间线微调 | 换片段、改顺序 |\n\n[打开参考](https://example.com/reference)',
        tool_calls: [], status: 'completed', request_id: 'request-markdown',
        retry_of: null, error: null, metadata: null,
      }],
    };
    renderWorkspace({
      session,
      shell: { ...unavailableNativeShell, available: true, openExternalUrl },
    });

    const table = await screen.findByRole('table');
    expect(within(table).getByRole('columnheader', { name: '交付项' })).toBeTruthy();
    expect(within(table).getByRole('cell', { name: '换片段、改顺序' })).toBeTruthy();
    fireEvent.click(screen.getByRole('link', { name: '打开参考' }));
    expect(openExternalUrl).toHaveBeenCalledWith('https://example.com/reference');
  });

  it('binds a persisted HITL decision to one tool call instead of clearing it with arbitrary text', async () => {
    const session: AgentSession = {
      id: '00000000-0000-4000-8000-000000000031',
      title: 'Agent · HITL',
      created_at: '2026-08-28T10:00:00Z',
      updated_at: '2026-08-28T10:02:00Z',
      entries: [
        {
          kind: 'assistant', id: 'a-hitl', at: '2026-08-28T10:01:00Z', content: '',
          tool_calls: [{
            id: 'request-hitl:tool:1',
            name: 'request_confirmation',
            input: { action: 'export', projectId: PROJECT.id, baseRevision: PROJECT.revision, summary: '导出成片' },
            output: { status: 'requires_human_confirmation', action: 'export', projectId: PROJECT.id, baseRevision: PROJECT.revision },
            status: 'awaiting_confirmation',
          }],
          status: 'completed', request_id: 'request-hitl', retry_of: null, error: null, metadata: null,
        },
        { kind: 'user', id: 'unrelated', at: '2026-08-28T10:01:30Z', content: '这是一条无关文本。' },
        {
          kind: 'tool_decision', id: 'decision-1', at: '2026-08-28T10:02:00Z',
          tool_call_id: 'request-hitl:tool:1', decision: 'approved', content: '允许导出。',
        },
      ],
    };
    renderWorkspace({ session });

    const tool = await screen.findByText('请求导出');
    const toolCard = tool.closest('[data-tool-call-id="request-hitl:tool:1"]');
    expect(toolCard?.getAttribute('data-tool-call-decision')).toBe('approved');
    expect(within(toolCard as HTMLElement).getByText('已允许')).toBeTruthy();
    expect(within(toolCard as HTMLElement).getByText('允许导出。')).toBeTruthy();
    expect(screen.queryByText('你 · 确认')).toBeNull();
    expect(screen.queryByRole('button', { name: '允许导出' })).toBeNull();
    expect(screen.queryByRole('button', { name: '拒绝' })).toBeNull();
  });

  it('records a rejected HITL decision without creating another user and Agent turn', async () => {
    const session: AgentSession = {
      id: '00000000-0000-4000-8000-000000000033',
      title: 'Agent · reject export',
      created_at: '2026-08-28T10:00:00Z',
      updated_at: '2026-08-28T10:01:00Z',
      entries: [{
        kind: 'assistant', id: 'a-reject', at: '2026-08-28T10:01:00Z', content: '',
        tool_calls: [{
          id: 'request-reject:tool:1', name: 'request_confirmation',
          input: { action: 'export', projectId: PROJECT.id, baseRevision: PROJECT.revision, summary: '导出成片' },
          output: { status: 'requires_human_confirmation', action: 'export', projectId: PROJECT.id, baseRevision: PROJECT.revision },
          status: 'awaiting_confirmation',
        }],
        status: 'completed', request_id: 'request-reject', retry_of: null, error: null, metadata: null,
      }],
    };
    let sequence = 0;
    const appendAgentSessionEntry = vi.fn(async (_sessionId: string, draft: AgentSessionEntryDraft) => {
      sequence += 1;
      if (draft.kind !== 'tool_decision') throw new Error('only human decisions may be appended');
      return {
        kind: 'tool_decision' as const, id: `decision-${sequence}`, at: '2026-08-28T10:02:00Z',
        tool_call_id: draft.tool_call_id, decision: draft.decision, content: draft.content,
      };
    });
    const streamAgentChat = vi.fn();
    renderWorkspace({ session, appendAgentSessionEntry, streamAgentChat });

    fireEvent.click(await screen.findByRole('button', { name: '拒绝' }));
    await waitFor(() => expect(appendAgentSessionEntry).toHaveBeenCalledWith(
      session.id,
      expect.objectContaining({
        kind: 'tool_decision', tool_call_id: 'request-reject:tool:1', decision: 'rejected',
      }),
    ));
    expect(streamAgentChat).not.toHaveBeenCalled();
  });

  it('blocks sending and points to model settings when Agent configuration is missing', async () => {
    renderWorkspace({ agentConfigured: false });

    fireEvent.click(await screen.findByRole('button', {name: 'Agent'}));
    expect(await screen.findByText('还没配置 Agent 模型')).toBeTruthy();
    expect(screen.getByRole('button', { name: '打开模型设置' })).toBeTruthy();
    expect(screen.getByPlaceholderText<HTMLInputElement>('先配置 Agent 模型').disabled).toBe(true);
  });

});
