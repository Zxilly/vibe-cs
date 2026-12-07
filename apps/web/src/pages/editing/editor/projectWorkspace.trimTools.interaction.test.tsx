import { fireEvent, screen, waitFor } from '@testing-library/react';
import { describe, expect, it, vi } from 'vitest';

import type { Project, TimelineClip } from '../../../shared/desktop/dto';
import { unavailableNativeShell } from '../../../data/nativeShell';
import { CLIP_A, CLIP_B, CLIP_C, LINKED_AUDIO_CLIP_ID, RECORDED_PROJECT, STORY_ID, linkedProject, slideProject, syncLockProject } from './test/workspaceFixtures';
import { registerWorkspaceTestHooks, renderWorkspace, selectTimelineTool } from './test/workspaceTestHarness';

vi.mock('flexlayout-react', async (importOriginal) => (await import('./test/flexlayoutMock')).createFlexLayoutMock(importOriginal));

registerWorkspaceTestHooks();

describe('unified project workspace — slip, roll, trim mode and ripple tools', () => {
  it('previews a Slip edit without moving the clip and commits once on release', async () => {
    const clientWidth = vi.spyOn(HTMLElement.prototype, 'clientWidth', 'get').mockReturnValue(1_000);
    const applyProjectPatch = vi.fn();
    renderWorkspace({
      project: RECORDED_PROJECT,
      applyProjectPatch,
      shell: {
        ...unavailableNativeShell,
        available: true,
        mediaSrc: (path) => `vibe-cs-media://localhost${path.slice(4)}`,
      },
    });

    const clipB = await screen.findByRole('button', { name: /B 5\.0s · 已录制/u });
    fireEvent.click(clipB);
    fireEvent.keyDown(screen.getByRole('slider', { name: '时间轴播放头' }), { key: 'ArrowDown' });
    selectTimelineTool('滑移工具 (Y)');
    expect(screen.getByRole('button', { name: '滑移工具 (Y)' }).getAttribute('aria-pressed')).toBe('true');
    expect(screen.queryByRole('separator', { name: '裁切片段起点' })).toBeNull();

    const preview = await screen.findByLabelText<HTMLVideoElement>('B 视频预览');
    expect(Number(preview.dataset.previewSourceTime)).toBeCloseTo(1);
    fireEvent.pointerDown(clipB, { pointerId: 111, button: 0, clientX: 400 });
    fireEvent.pointerMove(clipB, { pointerId: 111, clientX: 500 });

    await waitFor(() => {
      expect(Number(clipB.dataset.sourceIn)).toBeCloseTo(0);
      expect(Number(clipB.dataset.sourceOut)).toBeCloseTo(5);
      expect(Number(preview.dataset.previewSourceTime)).toBeCloseTo(0);
    });
    expect(clipB.style.left).toBe('500px');
    expect(clipB.style.width).toBe('500px');
    expect(applyProjectPatch).not.toHaveBeenCalled();
    expect(screen.getByRole('region', { name: '视频预览' }).querySelectorAll('video')).toHaveLength(4);

    fireEvent.pointerUp(clipB, { pointerId: 111, clientX: 500 });
    await waitFor(() => expect(applyProjectPatch).toHaveBeenCalledWith(expect.objectContaining({
      operations: [expect.objectContaining({
        op: 'replace_clip',
        clip_id: CLIP_B,
        clip: expect.objectContaining({
          placement: expect.objectContaining({ start: 5, duration: 5, source_in: 0, source_out: 5 }),
        }),
      })],
    })));
    expect(applyProjectPatch).toHaveBeenCalledTimes(1);
    clientWidth.mockRestore();
  });

  it('slips a linked cross-track selection by one shared constrained delta', async () => {
    const clientWidth = vi.spyOn(HTMLElement.prototype, 'clientWidth', 'get').mockReturnValue(1_000);
    const applyProjectPatch = vi.fn();
    const base = linkedProject();
    const project: Project = {
      ...base,
      document: {
        ...base.document,
        tracks: base.document.tracks.map((track) => ({
          ...track,
          clips: track.clips.map((candidate) => candidate.id === CLIP_A
            ? {
                ...candidate,
                material: { kind: 'asset', asset_id: 'story-source', media_duration_seconds: 10 },
                placement: { ...candidate.placement, source_in: 1, source_out: 6 },
              }
            : candidate.id === LINKED_AUDIO_CLIP_ID
              ? { ...candidate, placement: { ...candidate.placement, source_in: 0.5, source_out: 5.5 } }
              : candidate),
        })),
      },
    };
    renderWorkspace({ project, applyProjectPatch });

    const story = await screen.findByRole('button', { name: /A 5\.0s · 已录制/u });
    await waitFor(() => expect(screen.getByRole('button', { name: /Bed 5\.0s · 已录制/u }).className).toContain('after:border-accent'));
    fireEvent.keyDown(screen.getByRole('region', { name: '时间轴' }), { key: 'y' });
    fireEvent.pointerDown(story, { pointerId: 112, button: 0, clientX: 400 });
    fireEvent.pointerMove(story, { pointerId: 112, clientX: 700 });
    expect(applyProjectPatch).not.toHaveBeenCalled();
    fireEvent.pointerUp(story, { pointerId: 112, clientX: 700 });

    await waitFor(() => expect(applyProjectPatch).toHaveBeenCalledTimes(1));
    const operations = applyProjectPatch.mock.calls[0]?.[0]?.operations;
    expect(operations).toHaveLength(2);
    const storyOperation = operations?.find((operation: { track_id?: string }) => operation.track_id === STORY_ID);
    const audioOperation = operations?.find((operation: { track_id?: string }) => operation.track_id === '00000000-0000-4000-8000-000000000013');
    if (storyOperation?.op !== 'replace_track_clips' || audioOperation?.op !== 'replace_track_clips') {
      throw new Error('expected linked Slip track replacements');
    }
    expect(storyOperation.clips.find((candidate: TimelineClip) => candidate.id === CLIP_A)?.placement).toEqual(expect.objectContaining({
      start: 0,
      duration: 5,
      source_in: 0.5,
      source_out: 5.5,
    }));
    expect(audioOperation.clips[0]?.placement).toEqual(expect.objectContaining({
      start: 12,
      duration: 5,
      source_in: 0,
      source_out: 5,
    }));
    clientWidth.mockRestore();
  });

  it('previews and commits one atomic rolling edit at an adjacent cut', async () => {
    const clientWidth = vi.spyOn(HTMLElement.prototype, 'clientWidth', 'get').mockReturnValue(1_000);
    const applyProjectPatch = vi.fn();
    renderWorkspace({
      project: RECORDED_PROJECT,
      applyProjectPatch,
      shell: {
        ...unavailableNativeShell,
        available: true,
        mediaSrc: (path) => `vibe-cs-media://localhost${path.slice(4)}`,
      },
    });

    const timeline = await screen.findByRole('region', { name: '时间轴' });
    fireEvent.keyDown(timeline, { key: 'n' });
    expect(screen.getByRole('button', { name: '滚动编辑工具 (N)' }).getAttribute('aria-pressed')).toBe('true');
    const handle = screen.getByRole('separator', { name: '滚动编辑 A / B' });
    fireEvent.pointerDown(handle, { pointerId: 113, button: 0, clientX: 500 });
    fireEvent.pointerMove(handle, { pointerId: 113, clientX: 450 });

    const clipA = screen.getByRole('button', { name: /A 4\.5s · 已录制/u });
    const clipB = screen.getByRole('button', { name: /B 5\.5s · 已录制/u });
    expect(clipA.style.left).toBe('0px');
    expect(clipA.style.width).toBe('450px');
    expect(clipB.style.left).toBe('450px');
    expect(clipB.style.width).toBe('550px');
    expect(Number(clipA.dataset.sourceOut)).toBeCloseTo(4.5);
    expect(Number(clipB.dataset.sourceIn)).toBeCloseTo(0.5);
    expect(Number(screen.getByRole('slider', { name: '时间轴播放头' }).getAttribute('aria-valuenow'))).toBeCloseTo(4.5);
    expect(screen.getByRole<HTMLInputElement>('textbox', { name: '播放头时间码' }).value).toBe('00:00:04:30');
    expect(applyProjectPatch).not.toHaveBeenCalled();

    const monitor = screen.getByRole('region', { name: '视频预览' });
    expect(monitor.dataset.monitorMode).toBe('rolling');
    const targetVideos = [...monitor.querySelectorAll<HTMLVideoElement>('video[data-preview-target="true"]')];
    expect(targetVideos).toHaveLength(2);
    targetVideos.forEach((video) => {
      Object.defineProperty(video, 'readyState', { configurable: true, value: HTMLMediaElement.HAVE_ENOUGH_DATA });
      fireEvent.loadedData(video);
      video.currentTime = Number(video.dataset.previewSourceTime);
      fireEvent.seeked(video);
    });
    await waitFor(() => expect(targetVideos.map((video) => video.dataset.previewSide ?? '').toSorted()).toEqual(['left', 'right']));
    expect(targetVideos.map((video) => video.closest<HTMLElement>('[data-preview-slot]')?.dataset.previewSlot ?? '').toSorted()).toEqual(['left', 'right']);
    expect(targetVideos.every((video) => video.closest('[data-preview-slot]')?.className.includes('overflow-hidden'))).toBe(true);
    expect(monitor.querySelectorAll('video')).toHaveLength(4);

    fireEvent.pointerUp(handle, { pointerId: 113, clientX: 450 });
    await waitFor(() => expect(applyProjectPatch).toHaveBeenCalledWith(expect.objectContaining({
      operations: [expect.objectContaining({
        op: 'replace_track_clips',
        track_id: STORY_ID,
        clips: [
          expect.objectContaining({ id: CLIP_A, placement: expect.objectContaining({ start: 0, duration: 4.5, source_in: 0, source_out: 4.5 }) }),
          expect.objectContaining({ id: CLIP_B, placement: expect.objectContaining({ start: 4.5, duration: 5.5, source_in: 0.5, source_out: 6 }) }),
        ],
      })],
    })));
    expect(applyProjectPatch).toHaveBeenCalledTimes(1);
    expect(Number(screen.getByRole('slider', { name: '时间轴播放头' }).getAttribute('aria-valuenow'))).toBeCloseTo(4.5);
    clientWidth.mockRestore();
  });

  it('enters Trim Mode with Shift+T and rolls the selected cut by frames', async () => {
    const applyProjectPatch = vi.fn();
    renderWorkspace({ project: RECORDED_PROJECT, applyProjectPatch });

    const timeline = await screen.findByRole('region', { name: '时间轴' });
    fireEvent.keyDown(timeline, { key: 'T', shiftKey: true });
    expect(screen.getByRole('status', { name: '修剪模式' }).textContent).toContain('修剪模式');
    expect(screen.getByRole('status', { name: '修剪模式' }).textContent).toContain('00:05.000');
    const monitor = screen.getByRole('region', { name: '视频预览' });
    expect(monitor.dataset.monitorMode).toBe('rolling');
    expect(monitor.dataset.monitorPlaybackRange).toBe('3.5:6.5');
    expect(monitor.dataset.monitorRollingLeftClipId).toBe(CLIP_A);
    expect(monitor.dataset.monitorRollingRightClipId).toBe(CLIP_B);

    fireEvent.keyDown(timeline, { key: ' ' });
    expect(monitor.dataset.monitorPlaying).toBe('true');
    fireEvent.keyDown(timeline, { key: 'k' });
    expect(monitor.dataset.monitorPlaying).toBe('false');

    fireEvent.keyDown(timeline, { key: 'ArrowLeft' });
    await waitFor(() => expect(applyProjectPatch).toHaveBeenCalledWith(expect.objectContaining({
      operations: [expect.objectContaining({
        op: 'replace_track_clips',
        track_id: STORY_ID,
        clips: [
          expect.objectContaining({ id: CLIP_A, placement: expect.objectContaining({ duration: 4 + 59 / 60 }) }),
          expect.objectContaining({ id: CLIP_B, placement: expect.objectContaining({ start: 4 + 59 / 60, duration: 5 + 1 / 60 }) }),
        ],
      })],
    })));
    fireEvent.keyDown(timeline, { key: 'Escape' });
    expect(screen.queryByText('修剪模式')).toBeNull();
  });

  it('selects adjacent Trim Mode edit points and adjusts them atomically', async () => {
    const applyProjectPatch = vi.fn();
    renderWorkspace({ project: slideProject(), applyProjectPatch });

    const timeline = await screen.findByRole('region', { name: '时间轴' });
    fireEvent.keyDown(timeline, { key: 'T', shiftKey: true });
    const secondCut = screen.getByRole('separator', { name: '滚动编辑 B / C' });
    fireEvent.pointerDown(secondCut, { pointerId: 207, button: 0, clientX: 600, ctrlKey: true });
    expect(screen.getByRole('status', { name: '修剪模式' }).textContent).toContain('修剪模式 · 2');
    expect(secondCut.getAttribute('aria-current')).toBe('true');

    fireEvent.keyDown(timeline, { key: 'ArrowRight' });
    await waitFor(() => expect(applyProjectPatch).toHaveBeenCalledWith(expect.objectContaining({
      operations: [expect.objectContaining({
        op: 'replace_track_clips',
        track_id: STORY_ID,
        clips: [
          expect.objectContaining({ id: CLIP_A, placement: expect.objectContaining({ start: 0, duration: 4 + 1 / 60, source_out: 4 + 1 / 60 }) }),
          expect.objectContaining({ id: CLIP_B, placement: expect.objectContaining({ start: 4 + 1 / 60, duration: 2, source_in: 1 + 1 / 60, source_out: 3 + 1 / 60 }) }),
          expect.objectContaining({ id: CLIP_C, placement: expect.objectContaining({ start: 6 + 1 / 60, duration: 4 - 1 / 60, source_in: 2 + 1 / 60 }) }),
        ],
      })],
    })));
    expect(applyProjectPatch).toHaveBeenCalledTimes(1);
  });

  it('rate-stretches one Story clip with live ripple and one commit', async () => {
    const clientWidth = vi.spyOn(HTMLElement.prototype, 'clientWidth', 'get').mockReturnValue(1_000);
    const applyProjectPatch = vi.fn();
    renderWorkspace({
      project: RECORDED_PROJECT,
      applyProjectPatch,
      shell: {
        ...unavailableNativeShell,
        available: true,
        mediaSrc: (path) => `vibe-cs-media://localhost${path.slice(4)}`,
      },
    });

    const timeline = await screen.findByRole('region', { name: '时间轴' });
    fireEvent.keyDown(timeline, { key: 'r' });
    expect(screen.getByRole('button', { name: '比率伸缩工具 (R)' }).getAttribute('aria-pressed')).toBe('true');
    expect(screen.queryByRole('separator', { name: '从起点比率伸缩 A' })).toBeNull();
    const handle = screen.getByRole('separator', { name: '从终点比率伸缩 A' });
    fireEvent.pointerDown(handle, { pointerId: 114, button: 0, clientX: 500 });
    fireEvent.pointerMove(handle, { pointerId: 114, clientX: 400 });

    const clipA = screen.getByRole('button', { name: /A 4\.0s · 已录制/u });
    const clipB = screen.getByRole('button', { name: /B 5\.0s · 已录制/u });
    expect(clipA.style.width).toBe('400px');
    expect(clipA.dataset.sourceIn).toBe('0');
    expect(clipA.dataset.sourceOut).toBe('5');
    expect(Number(clipA.dataset.clipSpeed)).toBeCloseTo(1.25);
    expect(screen.getByLabelText('比率伸缩 125.0%')).toBeTruthy();
    expect(clipB.style.left).toBe('400px');
    expect(screen.getByText('00:09.000')).toBeTruthy();
    expect(Number(screen.getByLabelText<HTMLVideoElement>('A 视频预览').dataset.previewClipSpeed)).toBeCloseTo(1.25);
    const monitor = screen.getByRole('region', { name: '视频预览' });
    expect(Number(monitor.dataset.monitorDuration)).toBe(9);
    expect(monitor.querySelectorAll('video')).toHaveLength(4);
    expect(applyProjectPatch).not.toHaveBeenCalled();

    fireEvent.pointerUp(handle, { pointerId: 114, clientX: 400 });
    await waitFor(() => expect(applyProjectPatch).toHaveBeenCalledWith(expect.objectContaining({
      operations: [expect.objectContaining({
        op: 'replace_track_clips',
        track_id: STORY_ID,
        clips: [
          expect.objectContaining({ id: CLIP_A, placement: expect.objectContaining({ start: 0, duration: 4, source_in: 0, source_out: 5, speed: 1.25 }) }),
          expect.objectContaining({ id: CLIP_B, placement: expect.objectContaining({ start: 4, duration: 5 }) }),
        ],
      })],
    })));
    expect(applyProjectPatch).toHaveBeenCalledTimes(1);
    clientWidth.mockRestore();
  });

  it('uses Ripple Edit Tool B for live Story ripple and one Sync Lock commit', async () => {
    const clientWidth = vi.spyOn(HTMLElement.prototype, 'clientWidth', 'get').mockReturnValue(1_000);
    const base = syncLockProject();
    const project: Project = {
      ...base,
      document: {
        ...base.document,
        duration_seconds: 10,
        markers: [{
          id: '00000000-0000-4000-8000-000000000109',
          time: 8,
          duration: 0,
          label: 'Downstream',
          color: '#2F6FED',
          kind: 'comment',
          comment: '',
        }],
        settings: { ...base.document.settings, ripple_sequence_markers: true },
      },
    };
    const applyProjectPatch = vi.fn();
    renderWorkspace({ project, applyProjectPatch });

    const timeline = await screen.findByRole('region', { name: '时间轴' });
    fireEvent.keyDown(timeline, { key: 'b' });
    expect(screen.getByRole('button', { name: '波纹编辑工具 (B)' }).getAttribute('aria-pressed')).toBe('true');
    const clipA = screen.getByRole('button', { name: /A 5\.0s · 未录制/u });
    vi.spyOn(clipA, 'getBoundingClientRect').mockReturnValue({
      x: 0, y: 0, top: 0, right: 500, bottom: 84, left: 0, width: 500, height: 84, toJSON: () => ({}),
    });
    fireEvent.pointerDown(clipA, { pointerId: 206, button: 0, clientX: 499 });
    fireEvent.pointerMove(clipA, { pointerId: 206, clientX: 399 });

    expect(screen.getByRole('button', { name: /B 5\.0s · 已录制/u }).style.left).toBe('400px');
    expect(applyProjectPatch).not.toHaveBeenCalled();
    fireEvent.pointerUp(clipA, { pointerId: 206, clientX: 399 });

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
        {
          op: 'replace_markers',
          markers: [expect.objectContaining({ id: '00000000-0000-4000-8000-000000000109', time: 7 })],
        },
      ],
    })));
    expect(applyProjectPatch).toHaveBeenCalledTimes(1);
    clientWidth.mockRestore();
  }, 15_000);

});
