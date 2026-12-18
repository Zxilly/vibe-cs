import { fireEvent, screen, waitFor } from '@testing-library/react';
import { describe, expect, it, vi } from 'vitest';

import type { Project, ProjectChangeGroup, TimelineClip } from '../../../shared/desktop/dto';
import { unavailableNativeShell } from '../../../data/nativeShell';
import { CLIP_B, PROJECT, RECORDED_PROJECT, STORY_ID, clip } from './test/workspaceFixtures';
import { registerWorkspaceTestHooks, openTimelineCommands, renderWorkspace, runMarkerCommand, runTimelineCommand, showAdvancedTimeline, stepTimelineSeconds } from './test/workspaceTestHarness';

vi.mock('flexlayout-react', async (importOriginal) => (await import('./test/flexlayoutMock')).createFlexLayoutMock(importOriginal));

registerWorkspaceTestHooks();

describe('unified project workspace — targeting, history and playback clock', () => {
  it('recovers Timeline selection, transport marks and clipboard after remount', async () => {
    const first = renderWorkspace();
    const timeline = await screen.findByRole('region', { name: '时间轴' });
    const clipB = screen.getByRole('button', { name: /B 5\.0s · 已录制/u });
    fireEvent.pointerDown(clipB, { pointerId: 311, button: 0, clientX: 500 });
    const playhead = screen.getByRole('slider', { name: '时间轴播放头' });
    stepTimelineSeconds(playhead, 3);
    fireEvent.keyDown(timeline, { key: 'i' });
    stepTimelineSeconds(playhead, 2);
    fireEvent.keyDown(timeline, { key: 'o' });
    runMarkerCommand('切换循环播放');
    fireEvent.keyDown(timeline, { key: 'c', ctrlKey: true });

    await waitFor(() => {
      expect(globalThis.localStorage.getItem(`vibe-cs:timeline-session:${PROJECT.id}`)).not.toBeNull();
      expect(globalThis.localStorage.getItem(`vibe-cs:timeline-clipboard:${PROJECT.id}`)).not.toBeNull();
    }, { timeout: 2_000 });
    first.unmount();

    const applyProjectPatch = vi.fn();
    renderWorkspace({ applyProjectPatch });
    const restoredPlayhead = await screen.findByRole('slider', { name: '时间轴播放头' });
    await waitFor(() => expect(Number(restoredPlayhead.getAttribute('aria-valuenow'))).toBeCloseTo(5));
    expect(screen.getByRole('button', { name: /B 5\.0s · 已录制/u }).getAttribute('aria-pressed')).toBe('true');
    expect(screen.getByLabelText('入出点范围 00:03.000 到 00:05.000')).toBeTruthy();
    expect(screen.getByRole('button', { name: '关闭循环播放' }).getAttribute('aria-pressed')).toBe('true');

    fireEvent.keyDown(screen.getByRole('region', { name: '时间轴' }), { key: 'v', ctrlKey: true });
    await waitFor(() => expect(applyProjectPatch).toHaveBeenCalledWith(expect.objectContaining({
      operations: [expect.objectContaining({ op: 'replace_track_clips', track_id: STORY_ID })],
    })));
  }, 30_000);

  it('cuts the selected Story clip into the Timeline clipboard with Ctrl+X', async () => {
    const applyProjectPatch = vi.fn();
    renderWorkspace({ applyProjectPatch });

    const timeline = await screen.findByRole('region', { name: '时间轴' });
    fireEvent.keyDown(timeline, { key: 'x', ctrlKey: true });

    await waitFor(() => expect(applyProjectPatch).toHaveBeenCalledWith(expect.objectContaining({
      operations: [{
        op: 'replace_track_clips',
        track_id: STORY_ID,
        clips: [expect.objectContaining({ id: CLIP_B, placement: expect.objectContaining({ start: 0 }) })],
      }],
    })));
    openTimelineCommands();
    expect(screen.getByRole('menuitem', { name: '在播放头粘贴覆盖' }).getAttribute('aria-disabled')).not.toBe('true');
  });

  it('pastes a single clipboard group to the explicitly targeted track', async () => {
    const bRollTrackId = '00000000-0000-4000-8000-000000000095';
    const project: Project = {
      ...PROJECT,
      document: {
        ...PROJECT.document,
        tracks: [...PROJECT.document.tracks, {
          id: bRollTrackId,
          name: 'B-Roll',
          kind: 'video',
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
    };
    const applyProjectPatch = vi.fn();
    renderWorkspace({ project, applyProjectPatch });

    await screen.findByRole('region', {name: '时间轴'});
    showAdvancedTimeline();
    runTimelineCommand('复制所选片段');
    fireEvent.click(screen.getByRole('button', { name: '设为目标轨道 Story' }));
    const bRollTarget = screen.getByRole('button', { name: '设为目标轨道 B-Roll' });
    fireEvent.click(bRollTarget);
    expect(bRollTarget.getAttribute('aria-pressed')).toBe('true');
    expect(screen.getByText('目标：B-Roll')).toBeTruthy();
    runTimelineCommand('在播放头粘贴覆盖');

    await waitFor(() => expect(applyProjectPatch).toHaveBeenCalledWith(expect.objectContaining({
      operations: [{
        op: 'replace_track_clips',
        track_id: bRollTrackId,
        clips: [expect.objectContaining({ name: 'A', placement: expect.objectContaining({ start: 0, duration: 5 }) })],
      }],
    })));
  });

  it('does not initialize Track Targeting onto a locked Story track', async () => {
    const lockedProject: Project = {
      ...PROJECT,
      document: {
        ...PROJECT.document,
        tracks: PROJECT.document.tracks.map((track) => track.id === STORY_ID
          ? { ...track, locked: true }
          : track),
      },
    };
    renderWorkspace({ project: lockedProject });

    const storyTarget = await screen.findByRole<HTMLButtonElement>('button', { name: '设为目标轨道 Story' });
    expect(storyTarget.disabled).toBe(true);
    expect(storyTarget.getAttribute('aria-pressed')).toBe('false');
    expect(screen.getByText('目标：—')).toBeTruthy();
  });

  it('toggles the current target track off instead of immediately restoring Story', async () => {
    renderWorkspace();

    const storyTarget = await screen.findByRole('button', { name: '设为目标轨道 Story' });
    expect(storyTarget.getAttribute('aria-pressed')).toBe('true');
    fireEvent.click(storyTarget);

    expect(storyTarget.getAttribute('aria-pressed')).toBe('false');
    expect(screen.getByText('目标：—')).toBeTruthy();
  });


  it('undoes the latest completed human Change Group', async () => {
    const revertProjectChangeGroup = vi.fn(() => Promise.resolve({
      project: { ...PROJECT, revision: 3 },
      change_group: {
        id: '00000000-0000-4000-8000-000000000025', project_id: PROJECT.id,
        from_revision: 2, to_revision: 3, author: { kind: 'human' as const }, status: 'completed' as const,
        summary: '撤销移动 A', reverts_change_group_id: '00000000-0000-4000-8000-000000000024',
        operations: [], inverse_operations: [], created_at: PROJECT.updated_at, completed_at: PROJECT.updated_at,
      },
    }));
    const group: ProjectChangeGroup = {
      id: '00000000-0000-4000-8000-000000000024',
      project_id: PROJECT.id,
      from_revision: 1,
      to_revision: 2,
      author: { kind: 'human' },
      status: 'completed',
      summary: '移动 A',
      reverts_change_group_id: null,
      operations: [{ op: 'replace_track_clips', track_id: STORY_ID, clips: PROJECT.document.tracks[0]!.clips }],
      inverse_operations: [],
      created_at: PROJECT.updated_at,
      completed_at: PROJECT.updated_at,
    };
    renderWorkspace({ groups: [group], revertProjectChangeGroup });

    await screen.findByRole('region', {name: '时间轴'});
    showAdvancedTimeline();
    runTimelineCommand('撤销上一次剪辑');

    await waitFor(() => expect(revertProjectChangeGroup).toHaveBeenCalledWith(
      PROJECT.id,
      group.id,
      PROJECT.revision,
    ));
  });

  it('redoes the latest undone Change Group with Ctrl+Shift+Z', async () => {
    const original: ProjectChangeGroup = {
      id: '00000000-0000-4000-8000-000000000026',
      project_id: PROJECT.id,
      from_revision: 0,
      to_revision: 1,
      author: { kind: 'human' },
      status: 'completed',
      summary: '移动 A',
      reverts_change_group_id: null,
      operations: [{ op: 'replace_track_clips', track_id: STORY_ID, clips: PROJECT.document.tracks[0]!.clips }],
      inverse_operations: [],
      created_at: PROJECT.updated_at,
      completed_at: PROJECT.updated_at,
    };
    const undone: ProjectChangeGroup = {
      ...original,
      id: '00000000-0000-4000-8000-000000000027',
      from_revision: 1,
      to_revision: 2,
      summary: '撤销移动 A',
      reverts_change_group_id: original.id,
    };
    const revertProjectChangeGroup = vi.fn();
    renderWorkspace({ groups: [undone, original], revertProjectChangeGroup });

    const timeline = await screen.findByRole('region', { name: '时间轴' });
    fireEvent.keyDown(timeline, { key: 'z', ctrlKey: true, shiftKey: true });

    await waitFor(() => expect(revertProjectChangeGroup).toHaveBeenCalledWith(
      PROJECT.id,
      undone.id,
      PROJECT.revision,
    ));
  });


  it('plays the recorded asset at the transport time through the desktop media bridge', async () => {
    renderWorkspace({
      shell: {
        ...unavailableNativeShell,
        available: true,
        mediaSrc: (path) => `vibe-cs-media://localhost${path.slice(4)}`,
      },
    });

    await screen.findByRole('button', { name: /B 5\.0s · 已录制/u });
    stepTimelineSeconds(screen.getByRole('slider', { name: '时间轴播放头' }), 5);
    const preview = await screen.findByLabelText<HTMLVideoElement>('B 视频预览');
    expect(preview.getAttribute('src')).toBe('vibe-cs-media://localhost/media/assets/asset-b/stream');
  });

  it('renders timeline filmstrips from static thumbnails instead of clip video decoders', async () => {
    renderWorkspace({
      project: RECORDED_PROJECT,
      shell: {
        ...unavailableNativeShell,
        available: true,
        mediaSrc: (path) => `vibe-cs-media://localhost${path.slice(4)}`,
      },
    });

    const timeline = await screen.findByRole('region', { name: '时间轴内容' });
    expect(timeline.querySelectorAll('[data-timeline-clip-id] video')).toHaveLength(0);
    expect(timeline.querySelectorAll('[data-timeline-clip-id] img')).toHaveLength(0);
    const filmstrips = timeline.querySelectorAll<HTMLCanvasElement>('[data-timeline-clip-id] canvas[data-filmstrip-canvas]');
    expect(filmstrips).toHaveLength(2);
    expect(filmstrips[0]?.getAttribute('data-filmstrip-first-src')).toContain('/media/assets/asset-a/thumbnail?time=0');
    expect(filmstrips[1]?.getAttribute('data-filmstrip-first-src')).toContain('/media/assets/asset-b/thumbnail?time=1');
  });

  it('uses a warm timeline-driven preview without native media transport', async () => {
    renderWorkspace({
      project: RECORDED_PROJECT,
      shell: {
        ...unavailableNativeShell,
        available: true,
        mediaSrc: (path) => `vibe-cs-media://localhost${path.slice(4)}`,
      },
    });

    const monitor = await screen.findByRole('region', { name: '视频预览' });
    const videos = monitor.querySelectorAll('video');
    expect(videos).toHaveLength(2);
    expect([...videos].every((video) => !video.controls)).toBe(true);
    expect([...videos].every((video) => video.classList.contains('object-contain') && !video.classList.contains('object-cover'))).toBe(true);
    const first = screen.getByLabelText<HTMLVideoElement>('A 视频预览');
    const play = vi.fn(() => Promise.resolve());
    const pause = vi.fn();
    Object.defineProperties(first, {
      readyState: { configurable: true, value: HTMLMediaElement.HAVE_ENOUGH_DATA },
      play: { configurable: true, value: play },
      pause: { configurable: true, value: pause },
    });
    fireEvent.loadedData(first);
    fireEvent.click(screen.getByRole('button', { name: '播放时间轴' }));
    await waitFor(() => expect(play).toHaveBeenCalled());
    fireEvent.click(screen.getByRole('button', { name: 'K 暂停时间轴' }));

    stepTimelineSeconds(screen.getByRole('slider', { name: '时间轴播放头' }), 5);
    const target = await screen.findByLabelText<HTMLVideoElement>('B 视频预览');
    Object.defineProperty(target, 'readyState', { configurable: true, value: HTMLMediaElement.HAVE_ENOUGH_DATA });
    fireEvent.loadedData(target);
    await waitFor(() => {
      const active = monitor.querySelector<HTMLVideoElement>('[data-preview-active="true"]');
      expect(active?.getAttribute('src')).toBe('vibe-cs-media://localhost/media/assets/asset-b/stream');
      expect(active?.currentTime).toBe(1);
    });
  });

  it('lets forward Program playback drive Timeline without feedback seeks', async () => {
    renderWorkspace({
      project: RECORDED_PROJECT,
      shell: {
        ...unavailableNativeShell,
        available: true,
        mediaSrc: (path) => `vibe-cs-media://localhost${path.slice(4)}`,
      },
    });

    const preview = await screen.findByLabelText<HTMLVideoElement>('A 视频预览');
    let simulatedTime = 0;
    const seekWrites: number[] = [];
    const play = vi.fn(() => Promise.resolve());
    Object.defineProperties(preview, {
      currentTime: {
        configurable: true,
        get: () => {
          const current = simulatedTime;
          simulatedTime += 0.02;
          return current;
        },
        set: (value: number) => {
          seekWrites.push(value);
          simulatedTime = value;
        },
      },
      readyState: { configurable: true, value: HTMLMediaElement.HAVE_ENOUGH_DATA },
      play: { configurable: true, value: play },
      pause: { configurable: true, value: vi.fn() },
    });
    fireEvent.loadedData(preview);
    seekWrites.length = 0;
    fireEvent.click(screen.getByRole('button', { name: '播放时间轴' }));
    await waitFor(() => expect(play).toHaveBeenCalled());

    simulatedTime = 1;
    fireEvent.timeUpdate(preview);
    await waitFor(() => expect(Number(
      screen.getByRole('slider', { name: '时间轴播放头' }).getAttribute('aria-valuenow'),
    )).toBe(1));
    expect(seekWrites).toEqual([]);
  });

  it('advances the Timeline from presented Program video frames', async () => {
    renderWorkspace({
      project: RECORDED_PROJECT,
      shell: {
        ...unavailableNativeShell,
        available: true,
        mediaSrc: (path) => `vibe-cs-media://localhost${path.slice(4)}`,
      },
    });

    const preview = await screen.findByLabelText<HTMLVideoElement>('A 视频预览');
    const requestVideoFrameCallback = vi.fn((_callback: VideoFrameRequestCallback) => (
      requestVideoFrameCallback.mock.calls.length
    ));
    const cancelVideoFrameCallback = vi.fn();
    Object.defineProperties(preview, {
      currentTime: { configurable: true, writable: true, value: 0 },
      readyState: { configurable: true, value: HTMLMediaElement.HAVE_ENOUGH_DATA },
      requestVideoFrameCallback: { configurable: true, value: requestVideoFrameCallback },
      cancelVideoFrameCallback: { configurable: true, value: cancelVideoFrameCallback },
      play: { configurable: true, value: vi.fn(() => Promise.resolve()) },
      pause: { configurable: true, value: vi.fn() },
    });
    fireEvent.loadedData(preview);
    fireEvent.click(screen.getByRole('button', { name: '播放时间轴' }));
    await waitFor(() => expect(requestVideoFrameCallback).toHaveBeenCalledTimes(1));

    preview.currentTime = 1.25;
    const frameCallback = requestVideoFrameCallback.mock.calls[0]?.[0];
    if (frameCallback === undefined) throw new Error('expected a Program video frame callback');
    frameCallback(performance.now(), {} as VideoFrameCallbackMetadata);
    await waitFor(() => expect(Number(
      screen.getByRole('slider', { name: '时间轴播放头' }).getAttribute('aria-valuenow'),
    )).toBe(1.25));
    expect(requestVideoFrameCallback).toHaveBeenCalledTimes(2);

    fireEvent.click(screen.getByRole('button', { name: 'K 暂停时间轴' }));
    expect(cancelVideoFrameCallback).toHaveBeenCalled();
  });

  it('plays an independent A track under the shared transport when Story has no video clock', async () => {
    const audioClip: TimelineClip = {
      ...clip('00000000-0000-4000-8000-000000000088', 'Audio only'),
      material: { kind: 'asset', asset_id: 'asset-audio-only', media_duration_seconds: 8 },
      placement: { start: 0, duration: 8, source_in: 0, source_out: 8, speed: 1, reverse: false, frame_hold_source_time: null, volume: 0.5, pan: 0, enabled: true },
    };
    const project: Project = {
      ...PROJECT,
      document: {
        ...PROJECT.document,
        duration_seconds: 8,
        tracks: PROJECT.document.tracks.map((track) => track.id === STORY_ID
          ? { ...track, clips: [] }
          : { ...track, clips: [audioClip] }),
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

    await screen.findByRole('region', { name: '视频预览' });
    const audio = document.querySelector<HTMLAudioElement>('[data-timeline-audio-clip-id="00000000-0000-4000-8000-000000000088"]');
    expect(audio).not.toBeNull();
    const play = vi.fn(() => Promise.resolve());
    const pause = vi.fn();
    Object.defineProperties(audio!, {
      currentTime: { configurable: true, writable: true, value: 0 },
      play: { configurable: true, value: play },
      pause: { configurable: true, value: pause },
    });
    fireEvent.loadedData(audio!);
    expect(audio?.getAttribute('src')).toBe('vibe-cs-media://localhost/media/assets/asset-audio-only/stream');
    expect(audio?.dataset.timelineAudioActive).toBe('true');
    expect(audio?.dataset.timelineAudioMuted).toBe('false');
    expect(audio?.dataset.timelineAudioOutputVolume).toBe('0.5');

    fireEvent.click(screen.getByRole('button', { name: '播放时间轴' }));
    await waitFor(() => expect(play).toHaveBeenCalled());
    expect(screen.getByRole('button', { name: 'K 暂停时间轴' })).toBeTruthy();
    fireEvent.click(screen.getByRole('button', { name: 'K 暂停时间轴' }));
  });

});
