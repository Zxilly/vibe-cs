import { fireEvent, screen, waitFor, within } from '@testing-library/react';
import { describe, expect, it, vi } from 'vitest';

import type { AgentSession, AgentSessionEntryDraft, Project, ProjectChangeGroup } from '../../../shared/desktop/dto';
import { CLIP_A, CLIP_B, PROJECT, RECORDED_PROJECT, STORY_ID } from './test/workspaceFixtures';
import { registerWorkspaceTestHooks, renderWorkspace, stepTimelineSeconds } from './test/workspaceTestHarness';

vi.mock('flexlayout-react', async (importOriginal) => (await import('./test/flexlayoutMock')).createFlexLayoutMock(importOriginal));

registerWorkspaceTestHooks();

describe('unified project workspace — inspector, speed and time remapping', () => {
  it('reverts an Inspector field on Escape without writing a Project revision', async () => {
    const applyProjectPatch = vi.fn();
    renderWorkspace({ project: RECORDED_PROJECT, applyProjectPatch });
    fireEvent.doubleClick(await screen.findByRole('button', { name: /A 5\.0s · 已录制/u }));
    const name = await screen.findByRole('textbox', { name: '名称' });
    fireEvent.change(name, { target: { value: 'Uncommitted name' } });
    fireEvent.keyDown(name, { key: 'Escape' });
    fireEvent.blur(name);
    expect((name as HTMLInputElement).value).toBe('A');
    expect(applyProjectPatch).not.toHaveBeenCalled();
  });

  it('commits Inspector speed as one Rate Stretch that ripples Story', async () => {
    const applyProjectPatch = vi.fn();
    renderWorkspace({ project: RECORDED_PROJECT, applyProjectPatch });

    fireEvent.doubleClick(await screen.findByRole('button', { name: /A 5\.0s · 已录制/u }));
    const speed = await screen.findByRole('spinbutton', { name: '播放速度（倍）' });
    fireEvent.change(speed, { target: { value: '2' } });
    expect(applyProjectPatch).not.toHaveBeenCalled();
    fireEvent.blur(speed);

    await waitFor(() => expect(applyProjectPatch).toHaveBeenCalledWith(expect.objectContaining({
      operations: [expect.objectContaining({
        op: 'replace_track_clips',
        clips: [
          expect.objectContaining({ id: CLIP_A, placement: expect.objectContaining({ duration: 2.5, source_in: 0, source_out: 5, speed: 2 }) }),
          expect.objectContaining({ id: CLIP_B, placement: expect.objectContaining({ start: 2.5 }) }),
        ],
      })],
    })));
    expect(applyProjectPatch).toHaveBeenCalledTimes(1);
  });

  it('commits an Inspector source In through the Timeline trim and ripples Story', async () => {
    const applyProjectPatch = vi.fn();
    renderWorkspace({ project: RECORDED_PROJECT, applyProjectPatch });

    fireEvent.doubleClick(await screen.findByRole('button', { name: /B 5\.0s · 已录制/u }));
    const sourceIn = await screen.findByRole('textbox', { name: '源入点' });
    expect((sourceIn as HTMLInputElement).value).toBe('00:00:01:00');
    fireEvent.change(sourceIn, { target: { value: '00:00:02:30' } });
    fireEvent.keyDown(sourceIn, { key: 'Enter' });

    await waitFor(() => expect(applyProjectPatch).toHaveBeenCalledWith(expect.objectContaining({
      operations: [expect.objectContaining({
        op: 'replace_track_clips',
        clips: [
          expect.objectContaining({ id: CLIP_A, placement: expect.objectContaining({ start: 0, duration: 5 }) }),
          expect.objectContaining({ id: CLIP_B, placement: expect.objectContaining({ start: 5, duration: 3.5, source_in: 2.5, source_out: 6 }) }),
        ],
      })],
    })));
    expect(applyProjectPatch).toHaveBeenCalledTimes(1);
  });

  it('authors reverse playback as signed speed while storing a positive speed magnitude', async () => {
    const applyProjectPatch = vi.fn();
    renderWorkspace({ project: RECORDED_PROJECT, applyProjectPatch });

    fireEvent.doubleClick(await screen.findByRole('button', { name: /A 5\.0s · 已录制/u }));
    const speed = await screen.findByRole('spinbutton', { name: '播放速度（倍）' });
    fireEvent.change(speed, { target: { value: '-2' } });
    fireEvent.keyDown(speed, { key: 'Enter' });

    await waitFor(() => expect(applyProjectPatch).toHaveBeenCalledWith(expect.objectContaining({
      operations: [expect.objectContaining({
        op: 'replace_track_clips',
        clips: [
          expect.objectContaining({
            id: CLIP_A,
            placement: expect.objectContaining({ duration: 2.5, speed: 2, reverse: true, frame_hold_source_time: null }),
          }),
          expect.objectContaining({ id: CLIP_B, placement: expect.objectContaining({ start: 2.5 }) }),
        ],
      })],
    })));
  });

  it('holds the source frame under the shared Timeline playhead', async () => {
    const applyProjectPatch = vi.fn();
    renderWorkspace({ project: RECORDED_PROJECT, applyProjectPatch });

    const playhead = await screen.findByRole('slider', { name: '时间轴播放头' });
    stepTimelineSeconds(playhead, 2);
    fireEvent.doubleClick(screen.getByRole('button', { name: /A 5\.0s · 已录制/u }));
    fireEvent.click(await screen.findByRole('button', { name: '定格当前帧' }));

    await waitFor(() => expect(applyProjectPatch).toHaveBeenCalledWith(expect.objectContaining({
      operations: [expect.objectContaining({
        op: 'replace_track_clips',
        clips: [
          expect.objectContaining({
            id: CLIP_A,
            placement: expect.objectContaining({
              duration: 5,
              reverse: false,
              frame_hold_source_time: 2,
            }),
          }),
          expect.objectContaining({ id: CLIP_B, placement: expect.objectContaining({ start: 5 }) }),
        ],
      })],
    })));
  });

  it('commits one Time Remapping section speed and ripples Story once', async () => {
    const applyProjectPatch = vi.fn();
    const project: Project = {
      ...RECORDED_PROJECT,
      document: {
        ...RECORDED_PROJECT.document,
        tracks: RECORDED_PROJECT.document.tracks.map((track) => track.id !== STORY_ID ? track : {
          ...track,
          clips: track.clips.map((candidate) => candidate.id !== CLIP_A ? candidate : {
            ...candidate,
            speed_segments: [
              { id: 'speed-left', start: 0, end: 2, speed: 1 },
              { id: 'speed-right', start: 2, end: 5, speed: 1 },
            ],
          }),
        }),
      },
    };
    renderWorkspace({ project, applyProjectPatch });

    fireEvent.doubleClick(await screen.findByRole('button', { name: /A 5\.0s · 已录制/u }));
    const sectionSpeed = await screen.findByRole('spinbutton', { name: '区间 2 速度百分比' });
    fireEvent.change(sectionSpeed, { target: { value: '200' } });
    fireEvent.blur(sectionSpeed);

    await waitFor(() => expect(applyProjectPatch).toHaveBeenCalledWith(expect.objectContaining({
      operations: [expect.objectContaining({
        op: 'replace_track_clips',
        track_id: STORY_ID,
        clips: [
          expect.objectContaining({
            id: CLIP_A,
            placement: expect.objectContaining({ duration: 3.5, source_in: 0, source_out: 5, speed: 10 / 7 }),
            speed_segments: [
              expect.objectContaining({ start: 0, end: 2, speed: 1 }),
              expect.objectContaining({ start: 2, end: 3.5, speed: 2 }),
            ],
          }),
          expect.objectContaining({ id: CLIP_B, placement: expect.objectContaining({ start: 3.5 }) }),
        ],
      })],
    })));
    expect(applyProjectPatch).toHaveBeenCalledTimes(1);
  });

  it('drags the Premiere-style speed band and commits one Story ripple edit', async () => {
    const applyProjectPatch = vi.fn();
    const project: Project = {
      ...RECORDED_PROJECT,
      document: {
        ...RECORDED_PROJECT.document,
        tracks: RECORDED_PROJECT.document.tracks.map((track) => track.id !== STORY_ID ? track : {
          ...track,
          clips: track.clips.map((candidate) => candidate.id !== CLIP_A ? candidate : {
            ...candidate,
            speed_segments: [
              { id: 'speed-left', start: 0, end: 2, speed: 1 },
              { id: 'speed-right', start: 2, end: 5, speed: 1 },
            ],
          }),
        }),
      },
    };
    renderWorkspace({ project, applyProjectPatch });

    const clipA = await screen.findByRole('button', { name: /A 5\.0s · 已录制/u });
    fireEvent.click(clipA);
    const band = screen.getByRole('group', { name: '时间重映射 2 个区间' });
    const second = within(band).getByLabelText('区间 2 100.0%');
    fireEvent.pointerDown(second, { pointerId: 141, button: 0, clientY: 100 });
    fireEvent.pointerMove(second, { pointerId: 141, clientY: 40 });
    expect(within(band).getByText('200.0%')).toBeTruthy();
    expect(applyProjectPatch).not.toHaveBeenCalled();
    fireEvent.pointerUp(second, { pointerId: 141, clientY: 40 });

    await waitFor(() => expect(applyProjectPatch).toHaveBeenCalledWith(expect.objectContaining({
      operations: [expect.objectContaining({
        op: 'replace_track_clips',
        track_id: STORY_ID,
        clips: [
          expect.objectContaining({
            id: CLIP_A,
            placement: expect.objectContaining({ duration: 3.5, source_out: 5 }),
            speed_segments: [
              expect.objectContaining({ start: 0, end: 2, speed: 1 }),
              expect.objectContaining({ start: 2, end: 3.5, speed: 2 }),
            ],
          }),
          expect.objectContaining({ id: CLIP_B, placement: expect.objectContaining({ start: 3.5 }) }),
        ],
      })],
    })));
    expect(applyProjectPatch).toHaveBeenCalledTimes(1);
  });

  it('opens a locked clip in Inspector as read-only through direct review', async () => {
    const lockedProject: Project = {
      ...PROJECT,
      document: {
        ...PROJECT.document,
        tracks: PROJECT.document.tracks.map((track) => track.id === STORY_ID
          ? { ...track, locked: true }
          : track),
      },
    };
    const session: AgentSession = {
      id: '00000000-0000-4000-8000-000000000098',
      title: 'Agent · locked review',
      created_at: '2026-08-28T10:00:00Z',
      updated_at: '2026-08-28T10:02:00Z',
      entries: [
        { kind: 'user', id: 'locked-user', at: '2026-08-28T10:01:00Z', content: '审阅锁定片段' },
        {
          kind: 'assistant', id: 'locked-assistant', at: '2026-08-28T10:02:00Z', content: '已准备审阅。',
          tool_calls: [], status: 'completed', request_id: 'locked-request', retry_of: null, error: null, metadata: null,
        },
      ],
    };
    const group: ProjectChangeGroup = {
      id: '00000000-0000-4000-8000-000000000099',
      project_id: PROJECT.id,
      from_revision: 0,
      to_revision: 1,
      author: { kind: 'agent', session_id: session.id, turn_id: 'locked-request' },
      status: 'completed',
      summary: '准备锁定片段',
      reverts_change_group_id: null,
      operations: [],
      inverse_operations: [],
      created_at: '2026-08-28T10:01:30Z',
      completed_at: '2026-08-28T10:01:31Z',
    };
    const appendAgentSessionEntry = vi.fn(async (_sessionId: string, draft: AgentSessionEntryDraft) => {
      if (draft.kind !== 'tool_decision') throw new Error('expected direct-edit decision');
      return {
        kind: 'tool_decision' as const,
        id: 'direct-edit',
        at: '2026-08-28T10:03:00Z',
        tool_call_id: draft.tool_call_id,
        decision: draft.decision,
        content: draft.content,
      };
    });
    renderWorkspace({ project: lockedProject, session, groups: [group], appendAgentSessionEntry });

    fireEvent.click(await screen.findByRole('button', { name: '直接修改' }));
    await waitFor(() => expect(appendAgentSessionEntry).toHaveBeenCalledWith(session.id, expect.objectContaining({
      kind: 'tool_decision', tool_call_id: `delivery:${group.id}`, decision: 'rejected',
    })));
    const inspector = await screen.findByRole('region', { name: '片段属性' });
    expect(within(inspector).getByLabelText<HTMLInputElement>('名称').disabled).toBe(true);
    expect(within(inspector).getByText('当前片段只读，请先结束 Agent 编辑或解锁轨道。')).toBeTruthy();
  });

  it('edits a planned clip recording camera through the canonical Project Patch', async () => {
    const applyProjectPatch = vi.fn();
    const project: Project = {
      ...PROJECT,
      document: {
        ...PROJECT.document,
        tracks: PROJECT.document.tracks.map((track) => track.id !== STORY_ID ? track : {
          ...track,
          clips: track.clips.map((candidate) => candidate.id !== CLIP_A ? candidate : {
            ...candidate,
            capture_intent: {
              demo_id: 'demo-a',
              highlight_id: 'highlight-a',
              player_id: 'player-a',
              start_tick: 100,
              end_tick: 200,
              pre_roll_seconds: 1,
              post_roll_seconds: 1,
              victim_pov: false,
              camera_keys: [], camera_style: 'dolly',
              presentation: null,
            },
          }),
        }),
      },
    };
    renderWorkspace({ project, applyProjectPatch });

    fireEvent.doubleClick(await screen.findByRole('button', { name: /A 5\.0s · 未录制/u }));
    fireEvent.click(await screen.findByText('镜头与运镜'));
    fireEvent.change(await screen.findByRole('combobox', { name: '运镜方式' }), { target: { value: 'pov' } });
    await waitFor(() => expect(applyProjectPatch).toHaveBeenCalledWith(expect.objectContaining({
      operations: [expect.objectContaining({
        op: 'replace_track_clips',
        clips: expect.arrayContaining([
          expect.objectContaining({ id: CLIP_A, capture_intent: expect.objectContaining({ camera_keys: [], camera_style: 'pov' }) }),
        ]),
      })],
    })));

    const endTick = screen.getByRole('spinbutton', { name: '结束 tick' });
    fireEvent.change(endTick, { target: { value: '180' } });
    fireEvent.keyDown(endTick, { key: 'Enter' });
    await waitFor(() => expect(applyProjectPatch).toHaveBeenLastCalledWith(expect.objectContaining({
      operations: [expect.objectContaining({
        op: 'replace_track_clips',
        clips: expect.arrayContaining([
          expect.objectContaining({ id: CLIP_A, capture_intent: expect.objectContaining({ end_tick: 180 }) }),
        ]),
      })],
    })));
    expect(applyProjectPatch).toHaveBeenCalledTimes(2);
  });

  it('returns an attached clip to Planned through the Inspector without deleting its file', async () => {
    const applyProjectPatch = vi.fn();
    const project: Project = {
      ...PROJECT,
      document: {
        ...PROJECT.document,
        tracks: PROJECT.document.tracks.map((track) => track.id !== STORY_ID ? track : {
          ...track,
          clips: track.clips.map((candidate) => candidate.id !== CLIP_B ? candidate : {
            ...candidate,
            capture_intent: {
              demo_id: 'demo-b',
              highlight_id: 'highlight-b',
              player_id: 'player-b',
              start_tick: 100,
              end_tick: 200,
              pre_roll_seconds: 1,
              post_roll_seconds: 1,
              victim_pov: false,
              camera_keys: [], camera_style: 'pov',
              presentation: null,
            },
          }),
        }),
      },
    };
    renderWorkspace({ project, applyProjectPatch });

    fireEvent.doubleClick(await screen.findByRole('button', { name: /B 5\.0s · 已录制/u }));
    fireEvent.click(await screen.findByText('镜头与运镜'));
    fireEvent.click(await screen.findByRole('button', { name: '下次导出时重新录制' }));

    await waitFor(() => expect(applyProjectPatch).toHaveBeenCalledWith(expect.objectContaining({
      operations: [expect.objectContaining({
        op: 'replace_track_clips',
        clips: expect.arrayContaining([
          expect.objectContaining({ id: CLIP_B, material: { kind: 'planned' } }),
        ]),
      })],
    })));
  });

});
