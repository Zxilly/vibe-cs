import { fireEvent, screen, waitFor, within } from '@testing-library/react';
import { describe, expect, it, vi } from 'vitest';

import type { Project, ProjectPatch, TimelineClip } from '../../../shared/desktop/dto';
import { CLIP_A, CLIP_B, CLIP_C, PROJECT, STORY_ID, clip, syncLockProject, targetedRangeProject } from './test/workspaceFixtures';
import { registerWorkspaceTestHooks, openTimelineCommands, renderWorkspace, runTimelineCommand, stepTimelineSeconds } from './test/workspaceTestHarness';

vi.mock('flexlayout-react', async (importOriginal) => (await import('./test/flexlayoutMock')).createFlexLayoutMock(importOriginal));

registerWorkspaceTestHooks();

describe('unified project workspace — ripple, sync lock and clipboard', () => {
  it('lifts an In/Out range from every targeted track without closing the gap', async () => {
    const applyProjectPatch = vi.fn();
    renderWorkspace({ project: targetedRangeProject(), applyProjectPatch });

    const timeline = await screen.findByRole('region', { name: '时间轴' });
    fireEvent.click(screen.getByRole('button', { name: '设为目标轨道 Music' }));
    expect(screen.getByText('目标：Story、Music')).toBeTruthy();
    fireEvent.keyDown(timeline, { key: 'i' });
    stepTimelineSeconds(screen.getByRole('slider', { name: '时间轴播放头' }), 1);
    fireEvent.keyDown(timeline, { key: 'o' });
    fireEvent.keyDown(timeline, { key: ';' });

    await waitFor(() => expect(applyProjectPatch).toHaveBeenCalledWith(expect.objectContaining({
      scope: { kind: 'project' },
      operations: [
        {
          op: 'replace_track_clips',
          track_id: STORY_ID,
          clips: [
            expect.objectContaining({ id: CLIP_A, placement: expect.objectContaining({ start: 1, duration: 4, source_in: 1 }) }),
            expect.objectContaining({ id: CLIP_B, placement: expect.objectContaining({ start: 5 }) }),
          ],
        },
        {
          op: 'replace_track_clips',
          track_id: '00000000-0000-4000-8000-000000000013',
          clips: [expect.objectContaining({ placement: expect.objectContaining({ start: 1, duration: 9, source_in: 1 }) })],
        },
      ],
    })));
    expect(screen.queryByLabelText('入出点范围 00:00.000 到 00:01.000')).toBeNull();
    openTimelineCommands();
    expect(screen.getByRole('menuitem', { name: '在播放头粘贴覆盖' }).getAttribute('aria-disabled')).not.toBe('true');
    expect(screen.getByRole('menuitem', { name: '在播放头插入粘贴' }).getAttribute('aria-disabled')).not.toBe('true');
    fireEvent.keyDown(screen.getByRole('menu', { name: '剪辑操作' }), { key: 'Escape' });
  });

  it('extracts an In/Out range from every targeted track and preserves external gaps', async () => {
    const applyProjectPatch = vi.fn();
    const base = targetedRangeProject();
    const outside = {
      id: '00000000-0000-4000-8000-000000000111',
      time: 3,
      duration: 0,
      label: 'Outside',
      color: '#2F6FED',
      kind: 'comment' as const,
      comment: '',
    };
    renderWorkspace({
      project: {
        ...base,
        document: {
          ...base.document,
          markers: [
            { ...outside, id: '00000000-0000-4000-8000-000000000110', time: 0.5, label: 'Inside' },
            outside,
          ],
        },
      },
      applyProjectPatch,
    });

    const timeline = await screen.findByRole('region', { name: '时间轴' });
    fireEvent.click(screen.getByRole('button', { name: '设为目标轨道 Music' }));
    fireEvent.keyDown(timeline, { key: 'i' });
    stepTimelineSeconds(screen.getByRole('slider', { name: '时间轴播放头' }), 1);
    fireEvent.keyDown(timeline, { key: 'o' });
    expect(screen.getByLabelText('入出点范围 00:00.000 到 00:01.000')).toBeTruthy();
    fireEvent.keyDown(timeline, { key: "'" });

    await waitFor(() => expect(applyProjectPatch).toHaveBeenCalledWith(expect.objectContaining({
      scope: { kind: 'project' },
      operations: [
        {
          op: 'replace_track_clips',
          track_id: STORY_ID,
          clips: [
            expect.objectContaining({ id: CLIP_A, placement: expect.objectContaining({ start: 0, duration: 4, source_in: 1 }) }),
            expect.objectContaining({ id: CLIP_B, placement: expect.objectContaining({ start: 4 }) }),
          ],
        },
        {
          op: 'replace_track_clips',
          track_id: '00000000-0000-4000-8000-000000000013',
          clips: [expect.objectContaining({ placement: expect.objectContaining({ start: 0, duration: 9, source_in: 1 }) })],
        },
        { op: 'replace_markers', markers: [outside] },
      ],
    })));
    expect(screen.queryByLabelText('入出点范围 00:00.000 到 00:01.000')).toBeNull();
  });

  it('supports Premiere Q and W ripple trims through the shared Story edit path', async () => {
    const qPatch = vi.fn();
    const qRender = renderWorkspace({ applyProjectPatch: qPatch });
    const qTimeline = await screen.findByRole('region', { name: '时间轴' });
    stepTimelineSeconds(screen.getByRole('slider', { name: '时间轴播放头' }), 1);
    fireEvent.keyDown(qTimeline, { key: 'q' });
    await waitFor(() => expect(qPatch).toHaveBeenCalledWith(expect.objectContaining({
      operations: [expect.objectContaining({
        op: 'replace_track_clips',
        clips: [
          expect.objectContaining({ id: CLIP_A, placement: expect.objectContaining({ start: 0, duration: 4, source_in: 1 }) }),
          expect.objectContaining({ id: CLIP_B, placement: expect.objectContaining({ start: 4 }) }),
        ],
      })],
    })));

    qRender.unmount();
    globalThis.localStorage.clear();
    const wPatch = vi.fn();
    renderWorkspace({ applyProjectPatch: wPatch });
    const wTimeline = await screen.findByRole('region', { name: '时间轴' });
    stepTimelineSeconds(screen.getByRole('slider', { name: '时间轴播放头' }), 1);
    fireEvent.keyDown(wTimeline, { key: 'w' });
    await waitFor(() => expect(wPatch).toHaveBeenCalledWith(expect.objectContaining({
      operations: [expect.objectContaining({
        op: 'replace_track_clips',
        clips: [
          expect.objectContaining({ id: CLIP_A, placement: expect.objectContaining({ start: 0, duration: 1, source_out: 1 }) }),
          expect.objectContaining({ id: CLIP_B, placement: expect.objectContaining({ start: 1 }) }),
        ],
      })],
    })));
  });

  it('deletes a Story clip and closes the gap', async () => {
    const applyProjectPatch = vi.fn(() => Promise.resolve({
      project: { ...PROJECT, revision: 2 },
      change_group: {
        id: '00000000-0000-4000-8000-000000000023', project_id: PROJECT.id,
        from_revision: 1, to_revision: 2, author: { kind: 'human' as const }, status: 'completed' as const,
        summary: '删除 B', reverts_change_group_id: null, operations: [], inverse_operations: [],
        created_at: PROJECT.updated_at, completed_at: PROJECT.updated_at,
      },
    }));
    renderWorkspace({ applyProjectPatch });

    fireEvent.click(await screen.findByRole('button', { name: /B 5\.0s · 已录制/u }));
    runTimelineCommand('删除所选片段并闭合间隙');

    await waitFor(() => expect(applyProjectPatch).toHaveBeenCalledWith(expect.objectContaining({
      operations: [{
        op: 'replace_track_clips',
        track_id: STORY_ID,
        clips: [expect.objectContaining({ id: CLIP_A, placement: expect.objectContaining({ start: 0 }) })],
      }],
    })));
  });

  it('moves Sync-Locked free tracks in the same Story ripple patch', async () => {
    const applyProjectPatch = vi.fn();
    renderWorkspace({ project: syncLockProject(), applyProjectPatch });

    const syncLock = await screen.findByRole('button', { name: '切换同步锁定 B-Roll' });
    await waitFor(() => expect(syncLock.getAttribute('aria-pressed')).toBe('true'));
    runTimelineCommand('删除所选片段并闭合间隙');

    await waitFor(() => expect(applyProjectPatch).toHaveBeenCalledWith(expect.objectContaining({
      scope: { kind: 'project' },
      operations: [
        expect.objectContaining({
          op: 'replace_track_clips',
          track_id: STORY_ID,
          clips: [expect.objectContaining({ id: CLIP_B, placement: expect.objectContaining({ start: 0 }) })],
        }),
        expect.objectContaining({
          op: 'replace_track_clips',
          track_id: '00000000-0000-4000-8000-000000000097',
          clips: [expect.objectContaining({ placement: expect.objectContaining({ start: 1 }) })],
        }),
      ],
    })));
  });

  it('leaves a free track fixed after its Sync Lock is disabled', async () => {
    const applyProjectPatch = vi.fn();
    renderWorkspace({ project: syncLockProject(), applyProjectPatch });

    const syncLock = await screen.findByRole('button', { name: '切换同步锁定 B-Roll' });
    await waitFor(() => expect(syncLock.getAttribute('aria-pressed')).toBe('true'));
    fireEvent.click(syncLock);
    expect(syncLock.getAttribute('aria-pressed')).toBe('false');
    runTimelineCommand('删除所选片段并闭合间隙');

    await waitFor(() => expect(applyProjectPatch).toHaveBeenCalledWith(expect.objectContaining({
      scope: { kind: 'track', track_id: STORY_ID },
      operations: [expect.objectContaining({ op: 'replace_track_clips', track_id: STORY_ID })],
    })));
  });

  it('Shift-clicks Sync Lock across every track of the same type', async () => {
    renderWorkspace({ project: syncLockProject() });

    const storySync = await screen.findByRole('button', { name: '切换同步锁定 Story' });
    const overlaySync = screen.getByRole('button', { name: '切换同步锁定 B-Roll' });
    await waitFor(() => {
      expect(storySync.getAttribute('aria-pressed')).toBe('true');
      expect(overlaySync.getAttribute('aria-pressed')).toBe('true');
    });
    fireEvent.click(overlaySync, { shiftKey: true });
    expect(storySync.getAttribute('aria-pressed')).toBe('false');
    expect(overlaySync.getAttribute('aria-pressed')).toBe('false');
  });

  it('adds to the same-track selection without dragging and deletes the batch in one ripple edit', async () => {
    const applyProjectPatch = vi.fn();
    renderWorkspace({ applyProjectPatch });

    const clipA = await screen.findByRole('button', { name: /A 5\.0s · 未录制/u });
    const clipB = screen.getByRole('button', { name: /B 5\.0s · 已录制/u });
    fireEvent.pointerDown(clipB, { pointerId: 31, button: 0, ctrlKey: true, clientX: 400 });

    await waitFor(() => {
      expect(clipA.className).toContain('after:border-accent');
      expect(clipB.className).toContain('after:border-accent');
    });
    expect(clipB.hasPointerCapture(31)).toBe(false);

    runTimelineCommand('删除所选片段并闭合间隙');

    await waitFor(() => expect(applyProjectPatch).toHaveBeenCalledWith(expect.objectContaining({
      operations: [{ op: 'replace_track_clips', track_id: STORY_ID, clips: [] }],
    })));
    expect(applyProjectPatch).toHaveBeenCalledTimes(1);
  });

  it('deletes nonadjacent Story clips and moves sequence markers in the same Human Edit', async () => {
    const applyProjectPatch = vi.fn();
    const fourthId = '00000000-0000-4000-8000-000000000199';
    const storyClips = [clip(CLIP_A, 'A'), clip(CLIP_B, 'B'), clip(CLIP_C, 'C'), clip(fourthId, 'D')]
      .map((item, index) => ({ ...item, placement: { ...item.placement, start: index * 5 } }));
    renderWorkspace({ project: {
      ...PROJECT,
      document: {
        ...PROJECT.document,
        duration_seconds: 20,
        tracks: PROJECT.document.tracks.map((track) => track.id === STORY_ID ? { ...track, clips: storyClips } : track),
        markers: [{ id: 'downstream', time: 18, duration: 0, label: 'Downstream', color: '#2F6FED', kind: 'comment', comment: '' }],
        settings: { ...PROJECT.document.settings, ripple_sequence_markers: true },
      },
    }, applyProjectPatch });
    const clipC = await screen.findByRole('button', { name: /C 5\.0s · 未录制/u });
    fireEvent.pointerDown(clipC, { pointerId: 331, button: 0, ctrlKey: true, clientX: 800 });
    runTimelineCommand('删除所选片段并闭合间隙');
    await waitFor(() => expect(applyProjectPatch).toHaveBeenCalledTimes(1));
    const patch = applyProjectPatch.mock.calls[0]?.[0] as ProjectPatch;
    expect(patch.scope).toEqual({ kind: 'project' });
    expect(patch.operations).toContainEqual({
      op: 'replace_track_clips', track_id: STORY_ID,
      clips: [
        expect.objectContaining({ id: CLIP_B, placement: expect.objectContaining({ start: 0 }) }),
        expect.objectContaining({ id: fourthId, placement: expect.objectContaining({ start: 5 }) }),
      ],
    });
    expect(patch.operations).toContainEqual({
      op: 'replace_markers', markers: [expect.objectContaining({ id: 'downstream', time: 8 })],
    });
  });

  it('copies the selection and pastes it at the playhead through one Story ripple edit', async () => {
    const applyProjectPatch = vi.fn();
    renderWorkspace({ applyProjectPatch });

    const timeline = await screen.findByRole('region', { name: '时间轴' });
    fireEvent.keyDown(timeline, { key: 'c', ctrlKey: true });
    stepTimelineSeconds(screen.getByRole('slider', { name: '时间轴播放头' }), 1);
    fireEvent.keyDown(timeline, { key: 'v', ctrlKey: true, shiftKey: true });

    await waitFor(() => expect(applyProjectPatch).toHaveBeenCalledWith(expect.objectContaining({
      operations: [expect.objectContaining({
        op: 'replace_track_clips',
        track_id: STORY_ID,
        clips: [
          expect.objectContaining({ id: CLIP_A, placement: expect.objectContaining({ start: 0, duration: 1 }) }),
          expect.objectContaining({ placement: expect.objectContaining({ start: 1, duration: 5 }) }),
          expect.objectContaining({ placement: expect.objectContaining({ start: 6, duration: 4 }) }),
          expect.objectContaining({ id: CLIP_B, placement: expect.objectContaining({ start: 10 }) }),
        ],
      })],
    })));
    expect(applyProjectPatch).toHaveBeenCalledTimes(1);
  });

  it('duplicates the selection at the playhead without changing the original', async () => {
    const applyProjectPatch = vi.fn();
    renderWorkspace({ applyProjectPatch });
    const timeline = await screen.findByRole('region', { name: '时间轴' });
    stepTimelineSeconds(screen.getByRole('slider', { name: '时间轴播放头' }), 5);
    fireEvent.keyDown(timeline, { key: '/', ctrlKey: true, shiftKey: true });

    await waitFor(() => expect(applyProjectPatch).toHaveBeenCalledWith(expect.objectContaining({
      operations: [{
        op: 'replace_track_clips',
        track_id: STORY_ID,
        clips: [
          expect.objectContaining({ id: CLIP_A, placement: expect.objectContaining({ start: 0, duration: 5 }) }),
          expect.objectContaining({ name: 'A', placement: expect.objectContaining({ start: 5, duration: 5 }) }),
        ],
      }],
    })));
    const clips = applyProjectPatch.mock.calls[0]?.[0].operations[0].clips as TimelineClip[];
    expect(clips[1]?.id).not.toBe(CLIP_A);
  });

  it('selectively pastes copied clip attributes without replacing the target edit', async () => {
    const project: Project = {
      ...PROJECT,
      document: {
        ...PROJECT.document,
        tracks: PROJECT.document.tracks.map((track) => track.id !== STORY_ID ? track : {
          ...track,
          clips: track.clips.map((candidate) => candidate.id !== CLIP_A ? candidate : {
            ...candidate,
            transform: { ...candidate.transform, x: 50 },
            effects: [{ id: 'blur-source', kind: 'blur', enabled: true, parameters: { radius: 4 } }],
            keyframes: [{ id: 'opacity-source', time: 1, property: 'opacity', value: 0.5, interpolation: 'linear' as const, in_tangent: 0, out_tangent: 0  }],
          }),
        }),
      },
    };
    const applyProjectPatch = vi.fn();
    renderWorkspace({ project, applyProjectPatch });
    const timeline = await screen.findByRole('region', { name: '时间轴' });
    fireEvent.keyDown(timeline, { key: 'c', ctrlKey: true });
    fireEvent.click(screen.getByRole('button', { name: /B 5\.0s · 已录制/u }));
    fireEvent.keyDown(timeline, { key: 'v', ctrlKey: true, altKey: true });
    const dialog = screen.getByRole('dialog', { name: '选择性粘贴属性' });
    fireEvent.click(within(dialog).getByRole('checkbox', { name: '转场' }));
    fireEvent.click(within(dialog).getByRole('button', { name: '粘贴属性' }));

    await waitFor(() => expect(applyProjectPatch).toHaveBeenCalledWith(expect.objectContaining({
      operations: [expect.objectContaining({
        op: 'replace_track_clips',
        track_id: STORY_ID,
        clips: expect.arrayContaining([expect.objectContaining({
          id: CLIP_B,
          name: 'B',
          placement: expect.objectContaining({ start: 5, duration: 5 }),
          transform: expect.objectContaining({ x: 50 }),
          effects: [expect.objectContaining({ kind: 'blur', parameters: { radius: 4 } })],
          keyframes: [expect.objectContaining({ property: 'opacity', time: 1, value: 0.5 })],
        })]),
      })],
    })));
  });

  it('selects and closes one or every free-track gap', async () => {
    const bRollId = '00000000-0000-4000-8000-000000000210';
    const freeProject: Project = {
      ...PROJECT,
      document: {
        ...PROJECT.document,
        tracks: [...PROJECT.document.tracks, {
          id: bRollId, name: 'B-Roll', kind: 'video', order: 2,
          muted: false, solo: false, volume: 1, pan: 0, keyframes: [], locked: false, hidden: false,
          clips: [
            { ...clip('00000000-0000-4000-8000-000000000211', 'X'), placement: { ...clip('00000000-0000-4000-8000-000000000211', 'X').placement, start: 2, duration: 2, source_out: 2 } },
            { ...clip('00000000-0000-4000-8000-000000000212', 'Y'), placement: { ...clip('00000000-0000-4000-8000-000000000212', 'Y').placement, start: 7, duration: 1, source_out: 1 } },
          ],
        }],
      },
    };
    const oneGapPatch = vi.fn();
    const first = renderWorkspace({ project: freeProject, applyProjectPatch: oneGapPatch });
    const timeline = await screen.findByRole('region', { name: '时间轴' });
    const gap = screen.getByRole('button', { name: '间隙 B-Roll 00:04.000 到 00:07.000' });
    fireEvent.click(gap);
    expect(gap.getAttribute('aria-pressed')).toBe('true');
    fireEvent.keyDown(timeline, { key: 'Delete' });
    await waitFor(() => expect(oneGapPatch).toHaveBeenCalledWith(expect.objectContaining({
      operations: [{
        op: 'replace_track_clips', track_id: bRollId,
        clips: [
          expect.objectContaining({ name: 'X', placement: expect.objectContaining({ start: 2 }) }),
          expect.objectContaining({ name: 'Y', placement: expect.objectContaining({ start: 4 }) }),
        ],
      }],
    })));
    first.unmount();

    const allGapsPatch = vi.fn();
    renderWorkspace({ project: freeProject, applyProjectPatch: allGapsPatch });
    await screen.findByRole('button', { name: '设为目标轨道 B-Roll' });
    fireEvent.click(screen.getByRole('button', { name: '设为目标轨道 Story' }));
    fireEvent.click(screen.getByRole('button', { name: '设为目标轨道 B-Roll' }));
    openTimelineCommands();
    fireEvent.click(screen.getByRole('menuitem', { name: '关闭目标轨全部间隙' }));
    await waitFor(() => expect(allGapsPatch).toHaveBeenCalledWith(expect.objectContaining({
      operations: [{
        op: 'replace_track_clips', track_id: bRollId,
        clips: [
          expect.objectContaining({ name: 'X', placement: expect.objectContaining({ start: 0 }) }),
          expect.objectContaining({ name: 'Y', placement: expect.objectContaining({ start: 2 }) }),
        ],
      }],
    })));
  });

});
