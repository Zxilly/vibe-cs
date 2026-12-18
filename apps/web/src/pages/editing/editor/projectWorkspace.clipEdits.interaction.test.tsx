import { fireEvent, screen, waitFor, within } from '@testing-library/react';
import { describe, expect, it, vi } from 'vitest';

import type { Project, ProjectPatch, TimelineClip } from '../../../shared/desktop/dto';
import { CLIP_A, CLIP_B, PROJECT, RECORDED_PROJECT, STORY_ID, clip, syncLockProject, targetedRangeProject } from './test/workspaceFixtures';
import { registerWorkspaceTestHooks, openTimelineCommands, renderWorkspace, runTimelineCommand, stepTimelineSeconds } from './test/workspaceTestHarness';

vi.mock('flexlayout-react', async (importOriginal) => (await import('./test/flexlayoutMock')).createFlexLayoutMock(importOriginal));

registerWorkspaceTestHooks();

describe('unified project workspace — clip edits and shortcuts', () => {
  it('deletes a cross-track selection in one Project revision', async () => {
    const audioClipId = '00000000-0000-4000-8000-000000000016';
    const audioClip: TimelineClip = {
      ...clip(audioClipId, 'Bed'),
      material: { kind: 'asset', asset_id: 'asset-audio', media_duration_seconds: 30 },
      placement: { start: 12, duration: 5, source_in: 0, source_out: 5, speed: 1, reverse: false, frame_hold_source_time: null, volume: 1, pan: 0, enabled: true },
    };
    const project: Project = {
      ...PROJECT,
      document: {
        ...PROJECT.document,
        tracks: PROJECT.document.tracks.map((track) => track.kind === 'audio'
          ? { ...track, clips: [audioClip] }
          : track),
      },
    };
    const applyProjectPatch = vi.fn();
    renderWorkspace({ project, applyProjectPatch });

    const storyClip = await screen.findByRole('button', { name: /A 5\.0s · 未录制/u });
    const audioButton = screen.getByRole('button', { name: /Bed 5\.0s · 已录制/u });
    fireEvent.pointerDown(audioButton, { pointerId: 41, button: 0, ctrlKey: true, clientX: 400 });
    await waitFor(() => {
      expect(storyClip.getAttribute('aria-pressed')).toBe('true');
      expect(audioButton.getAttribute('aria-pressed')).toBe('true');
    });
    runTimelineCommand('删除所选片段并闭合间隙');

    await waitFor(() => expect(applyProjectPatch).toHaveBeenCalledWith(expect.objectContaining({
      scope: { kind: 'project' },
      operations: [
        {
          op: 'replace_track_clips',
          track_id: STORY_ID,
          clips: [expect.objectContaining({ id: CLIP_B, placement: expect.objectContaining({ start: 0 }) })],
        },
        {
          op: 'replace_track_clips',
          track_id: '00000000-0000-4000-8000-000000000013',
          clips: [],
        },
      ],
    })));
    expect(applyProjectPatch).toHaveBeenCalledTimes(1);
  });

  it('keeps an existing locked Story selection inspectable but disables every destructive Story command', async () => {
    const lockedProject: Project = {
      ...PROJECT,
      document: {
        ...PROJECT.document,
        tracks: PROJECT.document.tracks.map((track) => track.id === STORY_ID
          ? { ...track, locked: true }
          : track),
      },
    };
    const applyProjectPatch = vi.fn();
    renderWorkspace({ project: lockedProject, applyProjectPatch });

    const playhead = await screen.findByRole('slider', { name: '时间轴播放头' });
    stepTimelineSeconds(playhead, 1);
    openTimelineCommands();
    expect(screen.getByRole('menuitem', { name: '在播放头添加剪辑点' }).getAttribute('aria-disabled')).toBe('true');
    expect(screen.getByRole('menuitem', { name: '删除所选片段并闭合间隙' }).getAttribute('aria-disabled')).toBe('true');
    expect(screen.getByRole('menuitem', { name: '波纹裁切片段起点到播放头' }).getAttribute('aria-disabled')).toBe('true');
    expect(screen.getByRole('menuitem', { name: '波纹裁切播放头到片段终点' }).getAttribute('aria-disabled')).toBe('true');
    fireEvent.keyDown(screen.getByRole('menu', { name: '剪辑操作' }), { key: 'Escape' });
    expect(within(screen.getByRole('group', { name: 'Story' })).getByRole<HTMLButtonElement>('button', { name: '切换轨道锁定' }).disabled).toBe(false);

    const timeline = screen.getByRole('region', { name: '时间轴' });
    fireEvent.keyDown(timeline, { key: 's' });
    fireEvent.keyDown(timeline, { key: 'q' });
    fireEvent.keyDown(timeline, { key: 'w' });
    fireEvent.keyDown(timeline, { key: 'Delete' });
    expect(applyProjectPatch).not.toHaveBeenCalled();
  });

  it('deletes only unlocked clips from a mixed locked and unlocked selection', async () => {
    const audioClipId = '00000000-0000-4000-8000-000000000096';
    const audioClip: TimelineClip = {
      ...clip(audioClipId, 'Unlocked bed'),
      material: { kind: 'asset', asset_id: 'asset-audio', media_duration_seconds: 30 },
      placement: { start: 12, duration: 5, source_in: 0, source_out: 5, speed: 1, reverse: false, frame_hold_source_time: null, volume: 1, pan: 0, enabled: true },
    };
    const project: Project = {
      ...PROJECT,
      document: {
        ...PROJECT.document,
        tracks: PROJECT.document.tracks.map((track) => track.id === STORY_ID
          ? { ...track, locked: true }
          : track.kind === 'audio' ? { ...track, clips: [audioClip] } : track),
      },
    };
    const applyProjectPatch = vi.fn();
    renderWorkspace({ project, applyProjectPatch });

    fireEvent.pointerDown(await screen.findByRole('button', { name: /Unlocked bed 5\.0s · 已录制/u }), {
      pointerId: 97, button: 0, ctrlKey: true, clientX: 400,
    });
    runTimelineCommand('删除所选片段并闭合间隙');

    await waitFor(() => expect(applyProjectPatch).toHaveBeenCalledWith(expect.objectContaining({
      operations: [{
        op: 'replace_track_clips',
        track_id: '00000000-0000-4000-8000-000000000013',
        clips: [],
      }],
    })));
    const operations = applyProjectPatch.mock.calls[0]?.[0]?.operations ?? [];
    expect(operations.some((operation: ProjectPatch['operations'][number]) => (
      operation.op === 'replace_track_clips' && operation.track_id === STORY_ID
    ))).toBe(false);
  });

  it.each(['Escape', 'blur'])('cancels a pending Story insertion on %s without committing a pointer-up', async (reason) => {
    const applyProjectPatch = vi.fn();
    renderWorkspace({ applyProjectPatch });
    const clipButton = await screen.findByRole('button', { name: /A 5\.0s · 未录制/u });
    fireEvent.pointerDown(clipButton, { clientX: 200, pointerId: 8, button: 0 });
    fireEvent.pointerMove(clipButton, { clientX: 320, pointerId: 8 });
    expect(document.querySelector('[data-timeline-drag-readout="move"]')).not.toBeNull();
    expect(document.querySelector('[data-timeline-drop-target]')).not.toBeNull();
    if (reason === 'Escape') fireEvent.keyDown(window, { key: 'Escape' });
    else fireEvent.blur(window);
    expect(document.querySelector('[data-timeline-drag-readout]')).toBeNull();
    fireEvent.pointerUp(clipButton, { clientX: 320, pointerId: 8 });
    fireEvent.mouseUp(window);
    expect(applyProjectPatch).not.toHaveBeenCalled();
  });

  it('commits one clip replacement after a pointer drag and exposes trim handles on selection', async () => {
    const applyProjectPatch = vi.fn(() => Promise.resolve({
      project: { ...PROJECT, revision: 2 },
      change_group: {
        id: '00000000-0000-4000-8000-000000000021', project_id: PROJECT.id,
        from_revision: 1, to_revision: 2, author: { kind: 'human' as const }, status: 'completed' as const,
        summary: '调整 A', reverts_change_group_id: null, operations: [], inverse_operations: [],
        created_at: PROJECT.updated_at, completed_at: PROJECT.updated_at,
      },
    }));
    renderWorkspace({ applyProjectPatch });

    const clipButton = await screen.findByRole('button', { name: /A 5\.0s · 未录制/u });
    fireEvent.click(clipButton);
    expect(screen.getByRole('separator', { name: '裁切片段起点' })).toBeTruthy();
    expect(screen.getByRole('separator', { name: '裁切片段终点' })).toBeTruthy();

    fireEvent.pointerDown(clipButton, { clientX: 200, pointerId: 9, button: 0 });
    fireEvent.pointerMove(clipButton, { clientX: 320, pointerId: 9 });
    fireEvent.pointerUp(clipButton, { clientX: 320, pointerId: 9 });

    await waitFor(() => expect(applyProjectPatch).toHaveBeenCalledTimes(1));
    expect(applyProjectPatch).toHaveBeenCalledWith(expect.objectContaining({
      operations: [expect.objectContaining({
        op: 'replace_track_clips',
        track_id: STORY_ID,
        clips: expect.arrayContaining([
          expect.objectContaining({ id: CLIP_A }),
          expect.objectContaining({ id: CLIP_B }),
        ]),
      })],
    }));
  });

  it('extends a focused edit point to the playhead with E and preserves Sync Lock', async () => {
    const applyProjectPatch = vi.fn();
    renderWorkspace({ project: syncLockProject(), applyProjectPatch });

    const playhead = await screen.findByRole('slider', { name: '时间轴播放头' });
    const endHandle = screen.getByRole('separator', { name: '裁切片段终点' });
    endHandle.focus();
    expect(endHandle.className).toContain('ring-accent');
    stepTimelineSeconds(playhead, 4);
    fireEvent.keyDown(endHandle, { key: 'e' });

    await waitFor(() => expect(applyProjectPatch).toHaveBeenCalledWith(expect.objectContaining({
      operations: [
        expect.objectContaining({
          op: 'replace_track_clips',
          track_id: STORY_ID,
          clips: [
            expect.objectContaining({ id: CLIP_A, placement: expect.objectContaining({ duration: 4 }) }),
            expect.objectContaining({ id: CLIP_B, placement: expect.objectContaining({ start: 4 }) }),
          ],
        }),
        expect.objectContaining({
          op: 'replace_track_clips',
          track_id: '00000000-0000-4000-8000-000000000097',
          clips: [expect.objectContaining({ placement: expect.objectContaining({ start: 5 }) })],
        }),
      ],
    })));
  }, 15_000);

  it('auto-scrolls at the viewport edge and includes scroll delta in a trim gesture', async () => {
    const clientWidth = vi.spyOn(HTMLElement.prototype, 'clientWidth', 'get').mockReturnValue(1_000);
    const applyProjectPatch = vi.fn();
    renderWorkspace({ project: RECORDED_PROJECT, applyProjectPatch });

    const viewport = await screen.findByRole('region', { name: '时间轴内容' });
    viewport.style.setProperty('--w-track-head', '200px');
    vi.spyOn(viewport, 'getBoundingClientRect').mockReturnValue({
      x: 0, y: 0, top: 0, right: 1_000, bottom: 400, left: 0, width: 1_000, height: 400, toJSON: () => ({}),
    });
    const timelineZoom = screen.getByRole<HTMLInputElement>('slider', { name: '时间轴缩放' });
    fireEvent.change(timelineZoom, { target: { value: timelineZoom.max } });
    const startHandle = screen.getByRole('separator', { name: '裁切片段起点' });
    fireEvent.pointerDown(startHandle, { pointerId: 81, button: 0, clientX: 900 });
    fireEvent.pointerMove(startHandle, { pointerId: 81, clientX: 990 });
    await waitFor(() => expect(viewport.scrollLeft).toBeGreaterThan(0));
    fireEvent.pointerUp(startHandle, { pointerId: 81, clientX: 990 });

    await waitFor(() => expect(applyProjectPatch).toHaveBeenCalledTimes(1));
    const operation = applyProjectPatch.mock.calls[0]?.[0]?.operations[0];
    expect(operation).toMatchObject({ op: 'replace_track_clips', track_id: STORY_ID });
    if (operation?.op !== 'replace_track_clips') throw new Error('expected Story replacement');
    expect(operation.clips[0]?.placement.source_in).toBeGreaterThan(0);
    const stoppedAt = viewport.scrollLeft;
    await new Promise((resolve) => setTimeout(resolve, 50));
    expect(viewport.scrollLeft).toBe(stoppedAt);
    clientWidth.mockRestore();
  });

  it('adds an edit to the targeted Story track at the global playhead', async () => {
    const applyProjectPatch = vi.fn(() => Promise.resolve({
      project: { ...PROJECT, revision: 2 },
      change_group: {
        id: '00000000-0000-4000-8000-000000000022', project_id: PROJECT.id,
        from_revision: 1, to_revision: 2, author: { kind: 'human' as const }, status: 'completed' as const,
        summary: '切分 A', reverts_change_group_id: null, operations: [], inverse_operations: [],
        created_at: PROJECT.updated_at, completed_at: PROJECT.updated_at,
      },
    }));
    renderWorkspace({ applyProjectPatch });

    const playhead = await screen.findByRole('slider', { name: '时间轴播放头' });
    stepTimelineSeconds(playhead, 1);
    runTimelineCommand('在播放头添加剪辑点');

    await waitFor(() => expect(applyProjectPatch).toHaveBeenCalledWith(expect.objectContaining({
      operations: [expect.objectContaining({
        op: 'replace_track_clips',
        track_id: STORY_ID,
        clips: [
          expect.objectContaining({ id: CLIP_A, placement: expect.objectContaining({ duration: 1 }) }),
          expect.objectContaining({ placement: expect.objectContaining({ start: 1, duration: 4 }) }),
          expect.objectContaining({ id: CLIP_B, placement: expect.objectContaining({ start: 5 }) }),
        ],
      })],
    })));
  });

  it('focuses the Timeline after pointer interaction so Ctrl+K uses the visible Add Edit path', async () => {
    const applyProjectPatch = vi.fn();
    renderWorkspace({ applyProjectPatch });

    const playhead = await screen.findByRole('slider', { name: '时间轴播放头' });
    stepTimelineSeconds(playhead, 1);
    const timeline = screen.getByRole('region', { name: '时间轴' });
    fireEvent.pointerDown(timeline, { pointerId: 99, button: 0 });
    expect(document.activeElement).toBe(timeline);
    fireEvent.keyDown(document.activeElement!, { key: 'k', ctrlKey: true });

    await waitFor(() => expect(applyProjectPatch).toHaveBeenCalledWith(expect.objectContaining({
      operations: [expect.objectContaining({
        op: 'replace_track_clips',
        track_id: STORY_ID,
        clips: expect.arrayContaining([
          expect.objectContaining({ id: CLIP_A, placement: expect.objectContaining({ duration: 1 }) }),
          expect.objectContaining({ placement: expect.objectContaining({ start: 1, duration: 4 }) }),
        ]),
      })],
    })));
  });

  it('uses Adobe S for Timeline snapping without creating an edit', async () => {
    const applyProjectPatch = vi.fn();
    renderWorkspace({ applyProjectPatch });

    const timeline = await screen.findByRole('region', { name: '时间轴' });
    const snap = screen.getByRole('button', { name: '切换时间轴吸附' });
    expect(snap.getAttribute('aria-pressed')).toBe('true');
    fireEvent.keyDown(timeline, { key: 's' });
    expect(snap.getAttribute('aria-pressed')).toBe('false');
    fireEvent.keyDown(timeline, { key: 's' });
    expect(snap.getAttribute('aria-pressed')).toBe('true');
    expect(applyProjectPatch).not.toHaveBeenCalled();
  });

  it('uses Adobe Timeline arrows for one frame and Shift arrows for five frames', async () => {
    renderWorkspace();

    const timeline = await screen.findByRole('region', { name: '时间轴' });
    const playhead = screen.getByRole('slider', { name: '时间轴播放头' });
    fireEvent.keyDown(timeline, { key: 'ArrowRight' });
    expect(Number(playhead.getAttribute('aria-valuenow'))).toBeCloseTo(1 / 60);
    fireEvent.keyDown(timeline, { key: 'ArrowRight', shiftKey: true });
    expect(Number(playhead.getAttribute('aria-valuenow'))).toBeCloseTo(6 / 60);
  });

  it('adds one edit across every targeted track with Ctrl+K', async () => {
    const applyProjectPatch = vi.fn();
    renderWorkspace({ project: targetedRangeProject(), applyProjectPatch });

    const timeline = await screen.findByRole('region', { name: '时间轴' });
    fireEvent.click(screen.getByRole('button', { name: '设为目标轨道 Music' }));
    stepTimelineSeconds(screen.getByRole('slider', { name: '时间轴播放头' }), 1);
    fireEvent.keyDown(timeline, { key: 'k', ctrlKey: true });

    await waitFor(() => expect(applyProjectPatch).toHaveBeenCalledWith(expect.objectContaining({
      scope: { kind: 'project' },
      operations: [
        expect.objectContaining({ op: 'replace_track_clips', track_id: STORY_ID, clips: expect.arrayContaining([
          expect.objectContaining({ id: CLIP_A, placement: expect.objectContaining({ duration: 1 }) }),
          expect.objectContaining({ placement: expect.objectContaining({ start: 1, duration: 4 }) }),
        ]) }),
        expect.objectContaining({
          op: 'replace_track_clips',
          track_id: '00000000-0000-4000-8000-000000000013',
          clips: [
            expect.objectContaining({ placement: expect.objectContaining({ duration: 1 }) }),
            expect.objectContaining({ placement: expect.objectContaining({ start: 1, duration: 9 }) }),
          ],
        }),
      ],
    })));
  });

  it('adds edits to all unlocked tracks with Ctrl+Shift+K regardless of targeting', async () => {
    const applyProjectPatch = vi.fn();
    renderWorkspace({ project: targetedRangeProject(), applyProjectPatch });

    const timeline = await screen.findByRole('region', { name: '时间轴' });
    stepTimelineSeconds(screen.getByRole('slider', { name: '时间轴播放头' }), 1);
    fireEvent.keyDown(timeline, { key: 'k', ctrlKey: true, shiftKey: true });

    await waitFor(() => expect(applyProjectPatch).toHaveBeenCalled());
    expect(applyProjectPatch.mock.calls[0]?.[0].operations.map((operation: ProjectPatch['operations'][number]) => (
      operation.op === 'replace_track_clips' ? operation.track_id : null
    ))).toEqual([STORY_ID, '00000000-0000-4000-8000-000000000013']);
  });

  it('applies independent default video and audio transitions at a targeted cut', async () => {
    const videoPatch = vi.fn();
    const videoRender = renderWorkspace({ applyProjectPatch: videoPatch });
    const videoTimeline = await screen.findByRole('region', { name: '时间轴' });
    fireEvent.keyDown(screen.getByRole('slider', { name: '时间轴播放头' }), { key: 'ArrowDown' });
    fireEvent.keyDown(videoTimeline, { key: 'd', ctrlKey: true });
    await waitFor(() => expect(videoPatch).toHaveBeenCalledWith(expect.objectContaining({
      operations: [expect.objectContaining({
        op: 'replace_track_clips',
        track_id: STORY_ID,
        clips: [
          expect.objectContaining({ transitions: expect.objectContaining({ video_out: { kind: 'fade', duration_seconds: 0.5 }, audio_out: null }) }),
          expect.objectContaining({ transitions: expect.objectContaining({ video_in: { kind: 'fade', duration_seconds: 0.5 }, audio_in: null }) }),
        ],
      })],
    })));

    videoRender.unmount();
    globalThis.localStorage.clear();
    const audioPatch = vi.fn();
    renderWorkspace({ applyProjectPatch: audioPatch });
    const audioTimeline = await screen.findByRole('region', { name: '时间轴' });
    fireEvent.keyDown(screen.getByRole('slider', { name: '时间轴播放头' }), { key: 'ArrowDown' });
    fireEvent.keyDown(audioTimeline, { key: 'd', ctrlKey: true, shiftKey: true });
    await waitFor(() => expect(audioPatch).toHaveBeenCalledWith(expect.objectContaining({
      operations: [expect.objectContaining({
        op: 'replace_track_clips',
        track_id: STORY_ID,
        clips: [
          expect.objectContaining({ transitions: expect.objectContaining({ audio_out: { kind: 'constant_power', duration_seconds: 0.5 }, video_out: null }) }),
          expect.objectContaining({ transitions: expect.objectContaining({ audio_in: { kind: 'constant_power', duration_seconds: 0.5 }, video_in: null }) }),
        ],
      })],
    })));
  });

  it('applies both default channels to every adjacent selected pair with Shift+D', async () => {
    const applyProjectPatch = vi.fn();
    renderWorkspace({ applyProjectPatch });
    const timeline = await screen.findByRole('region', { name: '时间轴' });
    fireEvent.pointerDown(screen.getByRole('button', { name: /B 5\.0s · 已录制/u }), {
      pointerId: 125, button: 0, shiftKey: true, clientX: 400,
    });
    fireEvent.keyDown(timeline, { key: 'D', shiftKey: true });

    await waitFor(() => expect(applyProjectPatch).toHaveBeenCalledWith(expect.objectContaining({
      operations: [expect.objectContaining({
        op: 'replace_track_clips',
        track_id: STORY_ID,
        clips: [
          expect.objectContaining({ transitions: {
            video_in: null,
            video_out: { kind: 'fade', duration_seconds: 0.5 },
            audio_in: null,
            audio_out: { kind: 'constant_power', duration_seconds: 0.5 },
          } }),
          expect.objectContaining({ transitions: {
            video_in: { kind: 'fade', duration_seconds: 0.5 },
            video_out: null,
            audio_in: { kind: 'constant_power', duration_seconds: 0.5 },
            audio_out: null,
          } }),
        ],
      })],
    })));
  });

  it('wires global S (snap toggle) and Ctrl+K (split) outside timeline focus while ignoring editable controls', async () => {
    const splitPatch = vi.fn();
    renderWorkspace({ applyProjectPatch: splitPatch });
    await screen.findByRole('region', { name: '时间轴' });
    fireEvent.change(screen.getByRole('slider', { name: '节目进度' }), { target: { value: '2' } });
    const search = screen.getByRole('searchbox', { name: '搜索项目素材' });
    const snap = screen.getByRole('button', { name: '切换时间轴吸附' });
    expect(snap.getAttribute('aria-pressed')).toBe('true');

    // Editable controls must ignore global shortcuts.
    fireEvent.keyDown(search, { key: 's' });
    fireEvent.keyDown(search, { key: 'k', ctrlKey: true });
    fireEvent.keyDown(search, { key: 'Delete' });
    expect(snap.getAttribute('aria-pressed')).toBe('true');
    expect(splitPatch).not.toHaveBeenCalled();

    // Global S toggles Snap (matching Timeline S) without creating an edit.
    fireEvent.keyDown(window, { key: 's' });
    expect(snap.getAttribute('aria-pressed')).toBe('false');
    fireEvent.keyDown(window, { key: 's' });
    expect(snap.getAttribute('aria-pressed')).toBe('true');
    expect(splitPatch).not.toHaveBeenCalled();

    // Global Ctrl+K splits at the playhead (matching the visible Split control).
    fireEvent.keyDown(window, { key: 'k', ctrlKey: true });
    await waitFor(() => expect(splitPatch).toHaveBeenCalledWith(expect.objectContaining({
      operations: [expect.objectContaining({
        op: 'replace_track_clips',
        track_id: STORY_ID,
        clips: expect.arrayContaining([
          expect.objectContaining({ id: CLIP_A, placement: expect.objectContaining({ duration: 2 }) }),
          expect.objectContaining({ placement: expect.objectContaining({ start: 2, duration: 3 }) }),
        ]),
      })],
    })));
  });

  it('wires global Delete outside timeline focus through the same ripple-delete path', async () => {
    const deletePatch = vi.fn();
    renderWorkspace({ applyProjectPatch: deletePatch });
    await screen.findByRole('region', { name: '时间轴' });
    fireEvent.keyDown(window, { key: 'Delete' });
    await waitFor(() => expect(deletePatch).toHaveBeenCalledWith(expect.objectContaining({
      operations: [expect.objectContaining({
        op: 'replace_track_clips',
        track_id: STORY_ID,
        clips: [expect.objectContaining({ id: CLIP_B, placement: expect.objectContaining({ start: 0 }) })],
      })],
    })));
  });

});
