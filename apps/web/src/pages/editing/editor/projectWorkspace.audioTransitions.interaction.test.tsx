import { fireEvent, screen, waitFor } from '@testing-library/react';
import { describe, expect, it, vi } from 'vitest';

import type { Project, TimelineClip } from '../../../shared/desktop/dto';
import { unavailableNativeShell } from '../../../data/nativeShell';
import { CLIP_A, CLIP_B, PROJECT, RECORDED_PROJECT, STORY_ID, clip } from './test/workspaceFixtures';
import { registerWorkspaceTestHooks, renderWorkspace, stepTimelineSeconds } from './test/workspaceTestHarness';

vi.mock('flexlayout-react', async (importOriginal) => (await import('./test/flexlayoutMock')).createFlexLayoutMock(importOriginal));

registerWorkspaceTestHooks();

describe('unified project workspace — playhead, audio and transitions', () => {
  it('seeks by dragging the timeline playhead', async () => {
    renderWorkspace({
      shell: {
        ...unavailableNativeShell,
        available: true,
        mediaSrc: (path) => `vibe-cs-media://localhost${path.slice(4)}`,
      },
    });

    const playhead = await screen.findByRole('slider', { name: '时间轴播放头' });
    const clipA = screen.getByRole('button', { name: /A 5\.0s · 未录制/u });
    const timeline = screen.getByRole('region', { name: '时间轴内容' });
    timeline.style.setProperty('--w-track-head', '0px');
    vi.spyOn(timeline, 'getBoundingClientRect').mockReturnValue({
      x: 190,
      y: 0,
      top: 0,
      right: 910,
      bottom: 300,
      left: 190,
      width: 720,
      height: 300,
      toJSON: () => ({}),
    });

    expect(clipA.className).toContain('after:border-accent');
    expect(fireEvent.pointerDown(playhead, { clientX: 199, pointerId: 7, button: 0 })).toBe(false);
    fireEvent.pointerMove(playhead, { clientX: 199.2, pointerId: 7 });
    fireEvent.pointerUp(playhead, { clientX: 199.2, pointerId: 7 });

    await waitFor(() => expect(Number(screen.getByRole('slider', { name: '时间轴播放头' }).getAttribute('aria-valuenow'))).toBeGreaterThan(5));
    expect(screen.getByRole('button', { name: /A 5\.0s · 未录制/u }).className).toContain('after:border-accent');
    expect(screen.getByRole('button', { name: /B 5\.0s · 已录制/u }).className).not.toContain('after:border-accent');
    expect(screen.getByLabelText('B 视频预览')).toBeTruthy();
    expect(screen.getByRole('region', { name: '时间轴' }).classList.contains('select-none')).toBe(true);
  });

  it('snaps the playhead to clip edges while Shift-dragging like Premiere', async () => {
    renderWorkspace();

    const viewport = await screen.findByRole('region', { name: '时间轴内容' });
    viewport.style.setProperty('--w-track-head', '0px');
    vi.spyOn(viewport, 'getBoundingClientRect').mockReturnValue({
      x: 0,
      y: 0,
      top: 0,
      right: 1_000,
      bottom: 300,
      left: 0,
      width: 1_000,
      height: 300,
      toJSON: () => ({}),
    });
    const playhead = screen.getByRole('slider', { name: '时间轴播放头' });
    const zoom = screen.getByRole('slider', { name: '时间轴缩放' });
    const pixelsPerSecond = Number(zoom.dataset.timelinePixelsPerSecond);
    expect(pixelsPerSecond).toBeGreaterThan(0);
    const nearFiveSeconds = 4.9;

    fireEvent.pointerDown(playhead, {
      pointerId: 8,
      button: 0,
      clientX: nearFiveSeconds * pixelsPerSecond,
      shiftKey: true,
    });
    fireEvent.pointerUp(playhead, {
      pointerId: 8,
      button: 0,
      clientX: nearFiveSeconds * pixelsPerSecond,
      shiftKey: true,
    });

    expect(Number(screen.getByRole('slider', { name: '时间轴播放头' }).getAttribute('aria-valuenow'))).toBe(5);
  });

  it('uses unmodified arrows on a focused Story clip for playhead navigation without moving the clip', async () => {
    const applyProjectPatch = vi.fn();
    renderWorkspace({ applyProjectPatch });

    const clipButton = await screen.findByRole('button', { name: /A 5\.0s · 未录制/u });
    fireEvent.keyDown(clipButton, { key: 'ArrowRight' });

    await new Promise((resolve) => setTimeout(resolve, 0));
    expect(applyProjectPatch).not.toHaveBeenCalled();
  });

  it('edits an independent audio-track clip while keeping Story audio derived', async () => {
    const audioClipId = '00000000-0000-4000-8000-000000000015';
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

    const audioButton = await screen.findByRole('button', { name: /Bed 5\.0s · 已录制/u });
    fireEvent.click(audioButton);
    fireEvent.keyDown(audioButton, { key: 'ArrowRight', altKey: true, shiftKey: true });

    await waitFor(() => expect(applyProjectPatch).toHaveBeenCalledWith(expect.objectContaining({
      operations: [expect.objectContaining({
        op: 'replace_clip',
        clip_id: audioClipId,
        clip: expect.objectContaining({ placement: expect.objectContaining({ start: expect.closeTo(12 + 5 / 60, 6) }) }),
      })],
    })));
    expect(screen.getAllByRole('button', { name: /A 5\.0s · 未录制/u })).toHaveLength(1);
  });

  it('edits Story clip gain directly from its derived audio rubber band', async () => {
    const keyboardPatch = vi.fn();
    const keyboardRender = renderWorkspace({ applyProjectPatch: keyboardPatch });

    const gain = await screen.findByRole('slider', { name: '调整片段增益 A' });
    expect(gain.getAttribute('aria-disabled')).toBe('false');
    expect(gain.getAttribute('aria-valuetext')).toBe('+0.0 dB');
    fireEvent.keyDown(gain, { key: 'ArrowUp' });
    await waitFor(() => expect(keyboardPatch).toHaveBeenCalledWith(expect.objectContaining({
      operations: [expect.objectContaining({
        op: 'replace_clip',
        clip_id: CLIP_A,
        clip: expect.objectContaining({ placement: expect.objectContaining({ volume: expect.closeTo(1.122_018, 5) }) }),
      })],
    })));

    keyboardRender.unmount();
    const pointerPatch = vi.fn();
    renderWorkspace({ applyProjectPatch: pointerPatch });
    const pointerGain = await screen.findByRole('slider', { name: '调整片段增益 A' });
    fireEvent.pointerDown(pointerGain, { pointerId: 71, button: 0, clientY: 100 });
    fireEvent.pointerMove(pointerGain, { pointerId: 71, clientY: 94.65 });
    await waitFor(() => expect(pointerGain.getAttribute('aria-valuetext')).toBe('+6.0 dB'));
    fireEvent.pointerUp(pointerGain, { pointerId: 71, clientY: 94.65 });
    await waitFor(() => expect(pointerPatch).toHaveBeenCalledTimes(1));
    expect(pointerPatch).toHaveBeenCalledWith(expect.objectContaining({
      operations: [expect.objectContaining({
        op: 'replace_clip',
        clip_id: CLIP_A,
        clip: expect.objectContaining({ placement: expect.objectContaining({ volume: expect.closeTo(2, 1) }) }),
      })],
    }));
  });

  it('edits the current Volume keyframe from the derived audio rubber band', async () => {
    const project: Project = {
      ...RECORDED_PROJECT,
      document: {
        ...RECORDED_PROJECT.document,
        tracks: RECORDED_PROJECT.document.tracks.map((track) => track.id !== STORY_ID ? track : {
          ...track,
          clips: track.clips.map((candidate) => candidate.id !== CLIP_A ? candidate : {
            ...candidate,
            keyframes: [
              { id: 'volume-0', time: 0, property: 'volume', value: 1, interpolation: 'linear' as const, in_tangent: 0, out_tangent: 0  },
              { id: 'volume-1', time: 1, property: 'volume', value: 2, interpolation: 'linear' as const, in_tangent: 0, out_tangent: 0  },
            ],
          }),
        }),
      },
    };
    const applyProjectPatch = vi.fn();
    renderWorkspace({ project, applyProjectPatch });
    stepTimelineSeconds(await screen.findByRole('slider', { name: '时间轴播放头' }), 1);

    const gain = await screen.findByRole('slider', { name: '调整片段增益 A' });
    expect(Number(gain.getAttribute('aria-valuenow'))).toBeCloseTo(20 * Math.log10(2));
    fireEvent.keyDown(gain, { key: 'ArrowDown' });

    await waitFor(() => expect(applyProjectPatch).toHaveBeenCalledWith(expect.objectContaining({
      operations: [expect.objectContaining({
        op: 'replace_clip',
        clip_id: CLIP_A,
        clip: expect.objectContaining({
          placement: expect.objectContaining({ volume: 1 }),
          keyframes: [
            expect.objectContaining({ id: 'volume-0', time: 0, value: 1 }),
            expect.objectContaining({ id: 'volume-1', time: 1, property: 'volume', value: expect.closeTo(1.782_502, 5), interpolation: 'linear' as const, in_tangent: 0, out_tangent: 0  }),
          ],
        }),
      })],
    })));
  });

  it('edits renderer-backed audio transitions from Story derived audio blocks', async () => {
    const keyboardPatch = vi.fn();
    const keyboardRender = renderWorkspace({ applyProjectPatch: keyboardPatch });

    const fadeIn = await screen.findByRole('slider', { name: '音频入场转场 A' });
    const storyAudio = screen.getByRole('group', { name: 'Story 音频' });
    expect(storyAudio.querySelector('[role="img"]')?.classList.contains('pointer-events-none')).toBe(true);
    expect(fadeIn.parentElement?.classList.contains('z-10')).toBe(false);
    expect(fadeIn.getAttribute('aria-valuetext')).toBe('未应用');
    fireEvent.keyDown(fadeIn, { key: 'ArrowRight' });
    await waitFor(() => expect(keyboardPatch).toHaveBeenCalledWith(expect.objectContaining({
      operations: [expect.objectContaining({
        op: 'replace_clip',
        clip_id: CLIP_A,
        clip: expect.objectContaining({ transitions: expect.objectContaining({ audio_in: { kind: 'constant_power', duration_seconds: 0.05 } }) }),
      })],
    })));

    keyboardRender.unmount();
    const pointerPatch = vi.fn();
    renderWorkspace({ applyProjectPatch: pointerPatch });
    const fadeOut = await screen.findByRole('slider', { name: '音频出场转场 A' });
    fireEvent.pointerDown(fadeOut, { pointerId: 72, button: 0, clientX: 400 });
    fireEvent.pointerMove(fadeOut, { pointerId: 72, clientX: 390 });
    await waitFor(() => expect(Number(fadeOut.getAttribute('aria-valuenow'))).toBeGreaterThan(0.5));
    fireEvent.pointerUp(fadeOut, { pointerId: 72, clientX: 390 });
    await waitFor(() => expect(pointerPatch).toHaveBeenCalledTimes(1));
    expect(pointerPatch).toHaveBeenCalledWith(expect.objectContaining({
      operations: [expect.objectContaining({
        op: 'replace_clip',
        clip_id: CLIP_A,
        clip: expect.objectContaining({ transitions: expect.objectContaining({ audio_out: { kind: 'constant_power', duration_seconds: expect.any(Number) } }) }),
      })],
    }));
  });

  it('previews and commits one video transition duration patch per drag gesture', async () => {
    const project: Project = {
      ...PROJECT,
      document: {
        ...PROJECT.document,
        tracks: PROJECT.document.tracks.map((track) => track.id !== STORY_ID ? track : {
          ...track,
          clips: track.clips.map((candidate) => candidate.id !== CLIP_A ? candidate : {
            ...candidate,
            transitions: {
              ...candidate.transitions,
              video_out: { kind: 'fade', duration_seconds: 0.5 },
            },
          }),
        }),
      },
    };
    const applyProjectPatch = vi.fn();
    renderWorkspace({ project, applyProjectPatch });

    const transition = await screen.findByRole('slider', { name: '视频出场转场 A' });
    const playhead = screen.getByRole('slider', { name: '时间轴播放头' });
    const playheadBeforeDrag = playhead.getAttribute('aria-valuenow');
    fireEvent.pointerDown(transition, { pointerId: 73, button: 0, clientX: 400 });
    fireEvent.pointerMove(transition, { pointerId: 73, clientX: 390 });
    expect(Number(transition.getAttribute('aria-valuenow'))).toBeGreaterThan(0.5);
    expect(playhead.getAttribute('aria-valuenow')).toBe(playheadBeforeDrag);
    expect(applyProjectPatch).not.toHaveBeenCalled();

    fireEvent.pointerUp(transition, { pointerId: 73, clientX: 390 });
    await waitFor(() => expect(applyProjectPatch).toHaveBeenCalledTimes(1));
    expect(applyProjectPatch).toHaveBeenCalledWith(expect.objectContaining({
      operations: [expect.objectContaining({
        op: 'replace_clip',
        clip_id: CLIP_A,
        clip: expect.objectContaining({
          transitions: expect.objectContaining({
            video_out: { kind: 'fade', duration_seconds: expect.any(Number) },
          }),
        }),
      })],
    }));

    fireEvent.doubleClick(transition);
    expect(await screen.findByRole('region', { name: '片段属性' })).toBeTruthy();
  });

  it('aligns and copies a transition between canonical cut points', async () => {
    const clipC = { ...clip('00000000-0000-4000-8000-000000000190', 'C'), placement: { ...clip('00000000-0000-4000-8000-000000000190', 'C').placement, start: 10 } };
    const project: Project = {
      ...PROJECT,
      document: {
        ...PROJECT.document,
        duration_seconds: 15,
        tracks: PROJECT.document.tracks.map((track) => track.id !== STORY_ID ? track : {
          ...track,
          clips: [
            { ...track.clips[0]!, transitions: { ...track.clips[0]!.transitions, video_out: { kind: 'fade', duration_seconds: 0.5 } } },
            { ...track.clips[1]!, transitions: { ...track.clips[1]!.transitions, video_in: { kind: 'fade', duration_seconds: 0.5 } } },
            clipC,
          ],
        }),
      },
    };
    const applyProjectPatch = vi.fn();
    renderWorkspace({ project, applyProjectPatch });
    const timeline = await screen.findByRole('region', { name: '时间轴' });

    fireEvent.click(screen.getByRole('slider', { name: '视频出场转场 A' }));
    expect(screen.getByRole('button', { name: '以剪辑点为中心' }).getAttribute('aria-pressed')).toBe('true');
    fireEvent.click(screen.getByRole('button', { name: '从剪辑点开始' }));
    await waitFor(() => expect(applyProjectPatch).toHaveBeenCalledWith(expect.objectContaining({
      operations: [{
        op: 'replace_track_clips',
        track_id: STORY_ID,
        clips: [
          expect.objectContaining({ id: CLIP_A, transitions: expect.objectContaining({ video_out: null }) }),
          expect.objectContaining({ id: CLIP_B, transitions: expect.objectContaining({ video_in: { kind: 'fade', duration_seconds: 1 } }) }),
          expect.objectContaining({ id: clipC.id }),
        ],
      }],
    })));

    fireEvent.keyDown(timeline, { key: 'c', ctrlKey: true });
    fireEvent.click(screen.getByRole('button', { name: /B 5\.0s · 已录制/u }));
    fireEvent.click(screen.getByRole('slider', { name: '视频出场转场 B' }));
    fireEvent.keyDown(timeline, { key: 'v', ctrlKey: true });
    await waitFor(() => expect(applyProjectPatch).toHaveBeenCalledTimes(2));
    expect(applyProjectPatch).toHaveBeenLastCalledWith(expect.objectContaining({
      operations: [{
        op: 'replace_track_clips',
        track_id: STORY_ID,
        clips: [
          expect.objectContaining({ id: CLIP_A }),
          expect.objectContaining({ id: CLIP_B, transitions: expect.objectContaining({ video_out: { kind: 'fade', duration_seconds: 0.5 } }) }),
          expect.objectContaining({ id: clipC.id, transitions: expect.objectContaining({ video_in: { kind: 'fade', duration_seconds: 0.5 } }) }),
        ],
      }],
    }));
  });

});
