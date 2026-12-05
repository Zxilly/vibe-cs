import { act, cleanup, fireEvent, screen, waitFor } from '@testing-library/react';
import type * as ReactModule from 'react';
import { afterEach, beforeEach, expect, it, vi } from 'vitest';

import { PREVIEW_PROJECT } from '../../dev/projectFixtures';
import cameraFixture from '../../dev/fixtures/camera-preview';
import { DesktopClientProvider, type DesktopClient } from '../../data/desktopClient';
import type { ExportJobRecord, Project } from '../../shared/desktop/dto';
import type { CameraPreviewViewport } from '../scene3d/CameraPreviewViewport';
import { renderInteractive } from '../../test/render';
import { TimelineProgramMonitor } from './TimelineProgramMonitor';

vi.mock('../../data/nativeShell', () => ({ useNativeShell: () => ({ mediaSrc: (path: string) => `https://media.test${path}` }) }));
vi.mock('./TimelineAudioMonitor', () => ({ TimelineAudioMonitor: () => null }));
vi.mock('./mediaAudioOutput', () => ({ useMediaAudioOutput() {}, resumeMediaAudioOutput() {} }));
const sceneSeam = vi.hoisted(() => ({
  slots: new Map<string, Parameters<typeof CameraPreviewViewport>[0]>(), preview: vi.fn(), map: vi.fn(), replay: vi.fn(),
  mounts: 0, live: 0, peak: 0,
}));
vi.mock('../scene3d/CameraPreviewViewport', async () => {
  const { useEffect } = await vi.importActual<typeof ReactModule>('react');
  return { CameraPreviewViewport: (props: Parameters<typeof CameraPreviewViewport>[0]) => {
    // Each mount stands for one WebGL renderer and one map upload.
    useEffect(() => {
      sceneSeam.mounts += 1;
      sceneSeam.live += 1;
      sceneSeam.peak = Math.max(sceneSeam.peak, sceneSeam.live);
      return () => { sceneSeam.live -= 1; };
    }, []);
    sceneSeam.slots.set(props.preview.mapName, props);
    return <div data-testid={props.preview.mapName} data-presented={props.presented} data-active={props.active} />;
  } };
});

beforeEach(() => {
  vi.spyOn(HTMLMediaElement.prototype, 'pause').mockImplementation(() => {});
  sceneSeam.slots.clear();
  sceneSeam.mounts = 0;
  sceneSeam.live = 0;
  sceneSeam.peak = 0;
  sceneSeam.map.mockReset().mockReturnValue(new Promise(() => {}));
  sceneSeam.replay.mockReset().mockReturnValue(new Promise(() => {}));
  sceneSeam.preview.mockReset().mockImplementation(async (projectId: string, clipId: string, revision: number) => ({
    ...cameraFixture, projectId, clipId, revision,
    preview: { ...cameraFixture.preview, mapName: `${clipId}:${revision}`, playerId: clipId, startTick: revision * 1000, endTick: revision * 1000 + 384, plan: null },
  }));
});
afterEach(() => { cleanup(); vi.restoreAllMocks(); });

function project(): Project {
  const result = structuredClone(PREVIEW_PROJECT);
  result.document.duration_seconds = 12;
  result.document.tracks[0]!.clips = result.document.tracks[0]!.clips.slice(0, 2);
  result.document.tracks[0]!.clips.forEach((clip, index) => {
    clip.capture_intent = null;
    clip.material = { kind: 'asset', asset_id: `asset-${index}`, media_duration_seconds: 6 };
  });
  return result;
}

function tree(value: Project, time: number, renderPreviews: readonly ExportJobRecord[] = [], playbackRate = 1) {
  const client = { getProjectCameraPreview: sceneSeam.preview, getMapSceneBinary: sceneSeam.map, getAnalysisRunReplayBinary: sceneSeam.replay };
  return <DesktopClientProvider client={client as unknown as DesktopClient}><TimelineProgramMonitor project={value} timelineTimeSeconds={time} renderPreviews={renderPreviews} selectedClipId={null}
    timeDisplayMode="timecode" readOnly={false} playing={false} playbackRate={playbackRate} rollingPreview={null}
    slidePreview={null} playbackRange={null} onTogglePlayback={() => {}} onShuttle={() => {}}
    onStepFrame={() => {}} onTimelineTimeChange={() => {}} onPlaybackEnd={() => {}} onReplaceClip={() => {}} /></DesktopClientProvider>;
}

function renderPreview(value: Project): ExportJobRecord {
  return {
    kind: 'project_preview',
    job: {
      id: 'preview-range', project_id: value.id, project_revision: value.revision,
      range_start_seconds: 0, range_end_seconds: 6, status: 'completed', progress: 1,
      output_path: 'C:/preview.mp4', error: null, error_code: null,
      created_at: '2026-09-30T00:00:00Z', updated_at: '2026-09-30T00:00:00Z',
    },
  };
}

function planned(): Project {
  const value = project();
  value.document.tracks[0]!.clips.forEach((clip, index) => {
    clip.material = { kind: 'planned' };
    clip.capture_intent = PREVIEW_PROJECT.document.tracks[0]!.clips[index]!.capture_intent;
  });
  return value;
}

function key(value: Project, index: number) { return `${value.document.tracks[0]!.clips[index]!.id}:${value.revision}`; }
function presented(value: Project, index: number) { return screen.getByTestId(key(value, index)).dataset.presented === 'true'; }
function frame(value: Project, index: number, seconds: number) {
  act(() => sceneSeam.slots.get(key(value, index))!.onFramePresented!(seconds));
}
/** A neighbour's preview has resolved once it prefetches the map that preview names. */
async function prefetched(value: Project, index: number) {
  await waitFor(() => expect(sceneSeam.map).toHaveBeenCalledWith(key(value, index), expect.anything()));
}

it('freezes the last presented video frame while the next clip is seeking', () => {
  const value = project();
  value.document.tracks[0]!.clips[0]!.transitions.video_in = { kind: 'fade', duration_seconds: 1 };
  const view = renderInteractive(tree(value, 3));
  const monitor = screen.getByRole('region', { name: '视频预览' });
  const first = monitor.querySelector<HTMLVideoElement>('video[data-preview-pool-role="program"]')!;
  Object.defineProperty(first, 'readyState', { configurable: true, value: HTMLMediaElement.HAVE_CURRENT_DATA });
  fireEvent.loadedData(first);
  expect(first.currentTime).toBe(3);
  expect(first.style.opacity).toBe('1');
  expect(first.dataset.previewActive).toBe('true');
  view.rerender(tree(value, 7));
  fireEvent.seeked(first);
  fireEvent.canPlay(first);
  expect(first.dataset.previewActive).toBe('true');
  expect(first.currentTime).toBe(3);
  expect(first.style.opacity).toBe('1');
});

it.each(['program', 'multicam', 'render'] as const)('%s retries only the newest Timeline seek after an in-flight seek finishes', (kind) => {
  const value = project();
  const story = value.document.tracks[0]!;
  story.clips = story.clips.slice(0, 1);
  const first = story.clips[0]!;
  first.metadata = { multicam: { group_id: 'group', angle: 1, angle_name: 'First', switch_audio: true } };
  value.document.tracks.push({ ...story, id: 'second-angle', order: 1, clips: [{
    ...first, id: 'second-clip',
    material: { kind: 'asset', asset_id: 'second-asset', media_duration_seconds: 6 },
    placement: { ...first.placement, enabled: false },
    metadata: { multicam: { group_id: 'group', angle: 2, angle_name: 'Second', switch_audio: true } },
  }] });
  const previews = kind === 'render' ? [renderPreview(value)] : [];
  const view = renderInteractive(tree(value, 1, previews));
  const video = kind === 'program'
    ? document.querySelector<HTMLVideoElement>('video[data-preview-pool-role="program"]')!
    : kind === 'multicam'
      ? screen.getByRole('button', { name: '切换到摄像机 2 Second' }).querySelector('video')!
      : screen.getByLabelText<HTMLVideoElement>('已渲染时间轴预览');
  expect(video.currentTime).toBe(1);
  Object.defineProperty(video, 'seeking', { configurable: true, value: true });
  view.rerender(tree(value, 2, previews));
  view.rerender(tree(value, 3, previews));
  expect(video.currentTime).toBe(1);
  Object.defineProperty(video, 'seeking', { configurable: true, value: false });
  fireEvent.seeked(video);
  expect(video.currentTime).toBe(3);
});

it('waits for a newly mounted render preview when returning to a previously ready range', () => {
  const value = project();
  const record = renderPreview(value);
  const view = renderInteractive(tree(value, 1, [record]));
  const first = screen.getByLabelText<HTMLVideoElement>('已渲染时间轴预览');
  Object.defineProperty(first, 'readyState', { configurable: true, value: HTMLMediaElement.HAVE_CURRENT_DATA });
  fireEvent.loadedData(first);
  expect(first.style.opacity).toBe('1');
  view.rerender(tree(value, 7, [record]));
  expect(first.isConnected).toBe(false);
  view.rerender(tree(value, 2, [record]));
  const replacement = screen.getByLabelText<HTMLVideoElement>('已渲染时间轴预览');
  expect(replacement).not.toBe(first);
  expect(replacement.currentTime).toBe(2);
  expect(replacement.style.opacity).toBe('0');
  fireEvent.loadedData(first);
  expect(replacement.style.opacity).toBe('0');
  Object.defineProperty(replacement, 'readyState', { configurable: true, value: HTMLMediaElement.HAVE_CURRENT_DATA });
  fireEvent.loadedData(replacement);
  expect(replacement.style.opacity).toBe('1');
});

it('keeps clip-keyed scene instances and presents only the newest transport target', async () => {
  const value = planned();
  const view = renderInteractive(tree(value, 3));
  const first = await screen.findByTestId(key(value, 0));
  await prefetched(value, 1);
  // The neighbour holds its preview, replay and map, not a renderer.
  expect(sceneSeam.replay).toHaveBeenCalledWith(cameraFixture.preview.replay.producerRunId, expect.anything());
  expect(screen.queryByTestId(key(value, 1))).toBeNull();
  frame(value, 0, 3);
  expect(presented(value, 0)).toBe(true);
  view.rerender(tree(value, 7));
  expect(screen.getByTestId(key(value, 0))).toBe(first);
  expect(sceneSeam.slots.get(key(value, 0))!.readSourceTime!()).toBe(3);
  expect(presented(value, 0)).toBe(true);
  view.rerender(tree(value, 8));
  frame(value, 1, 1);
  expect(presented(value, 0)).toBe(true);
  expect(presented(value, 1)).toBe(false);
  frame(value, 1, 2);
  expect(first.isConnected).toBe(false);
  expect(presented(value, 1)).toBe(true);
  expect(sceneSeam.preview).toHaveBeenCalledTimes(2);
  expect([sceneSeam.mounts, sceneSeam.peak]).toEqual([2, 2]);
});

it('holds the old Head frame in the same scene while the new Head is loading', async () => {
  const value = planned();
  const view = renderInteractive(tree(value, 3));
  const scene = await screen.findByTestId(key(value, 0));
  frame(value, 0, 3);
  const next = { ...value, revision: value.revision + 1 };
  view.rerender(tree(next, 4));
  expect(scene.dataset).toMatchObject({ testid: key(value, 0), presented: 'true', active: 'false' });
  expect(screen.getByText('正在加载预演…')).toBeTruthy();
  await waitFor(() => expect(scene.dataset.testid).toBe(key(next, 0)));
  expect(scene.dataset).toMatchObject({ presented: 'true', active: 'true' });
  expect(screen.queryByText('正在加载预演…')).toBeNull();
  // One renderer for the clip across both revisions, besides the next clip's, warming.
  expect(sceneSeam.mounts).toBe(2);
});

it.each([
  ['moves', 1000],
  // The same replay tick then names a different picture: another map was drawn.
  ['keeps', 0],
])('rejects frames of the old Head revision, including a prefetched preview\'s, when it %s the start tick', async (_, startStep) => {
  sceneSeam.preview.mockImplementation(async (projectId: string, clipId: string, revision: number) => ({
    ...cameraFixture, projectId, clipId, revision,
    preview: { ...cameraFixture.preview, mapName: `${clipId}:${revision}`, playerId: clipId, startTick: 1000 + revision * startStep, endTick: 1384 + revision * startStep, plan: null },
  }));
  const value = planned();
  const view = renderInteractive(tree(value, 3));
  const first = await screen.findByTestId(key(value, 0));
  await prefetched(value, 1);
  frame(value, 0, 3);
  const next = { ...value, revision: value.revision + 1 };
  view.rerender(tree(next, 6.5));
  // The new target's renderer starts from the old Head's prefetched preview.
  const second = screen.getByTestId(key(value, 1));
  expect(second.dataset).toMatchObject({ presented: 'false', active: 'false' });
  frame(value, 1, 0.5);
  expect(first.dataset.presented).toBe('true');
  expect(second.dataset.presented).toBe('false');
  await waitFor(() => expect(second.dataset.testid).toBe(key(next, 1)));
  expect(second.dataset.active).toBe('true');
  frame(value, 1, 0.5);
  expect(first.dataset.presented).toBe('true');
  expect(second.dataset.presented).toBe('false');
  frame(next, 1, 0.5);
  expect(second.dataset.presented).toBe('true');
  expect([first.isConnected, second.isConnected, sceneSeam.mounts]).toEqual([false, true, 2]);
});

it('waits for a new renderer\'s frame when returning to a clip whose renderer was released', async () => {
  const value = planned();
  const view = renderInteractive(tree(value, 3));
  const first = await screen.findByTestId(key(value, 0));
  frame(value, 0, 3);
  view.rerender(tree(value, 6.5));
  const second = await screen.findByTestId(key(value, 1));
  frame(value, 1, 0.5);
  expect(first.isConnected).toBe(false);
  view.rerender(tree(value, 3));
  // The released renderer's frame is gone: the held one stays until a new one draws.
  const again = await screen.findByTestId(key(value, 0));
  expect(again).not.toBe(first);
  expect(again.dataset).toMatchObject({ presented: 'false', active: 'true' });
  expect(second.dataset).toMatchObject({ presented: 'true', active: 'false' });
  frame(value, 0, 3);
  expect(again.dataset.presented).toBe('true');
  // The presented target frees the other renderer, which keeps warming the next clip.
  expect(second.dataset).toMatchObject({ presented: 'false', active: 'false' });
  expect([sceneSeam.mounts, sceneSeam.peak, sceneSeam.live]).toEqual([3, 2, 2]);
});

it.each([
  ['runs forward', 1, 3, 6.5, 0, 1],
  ['runs backward', -1, 6.5, 3, 1, 0],
])('warms the next camera clip as it %s, so the cut presents it without a new renderer', async (_, rate, from, to, current, next) => {
  const value = planned();
  const at = (time: number) => tree(value, time, [], rate);
  const view = renderInteractive(at(from));
  await screen.findByTestId(key(value, current));
  // Until the target presents, its renderer is the only one.
  expect(sceneSeam.mounts).toBe(1);
  frame(value, current, from - 6 * current);
  const warm = await screen.findByTestId(key(value, next));
  expect(warm.dataset).toMatchObject({ presented: 'false', active: 'false' });
  view.rerender(at(to));
  expect(screen.getByTestId(key(value, next))).toBe(warm);
  expect(warm.dataset).toMatchObject({ presented: 'false', active: 'true' });
  frame(value, next, to - 6 * next);
  expect(warm.dataset.presented).toBe('true');
  expect([sceneSeam.mounts, sceneSeam.peak]).toEqual([2, 2]);
});

it('retains a video after its clip becomes planned until the 3D replacement is ready', async () => {
  const value = project();
  const view = renderInteractive(tree(value, 3));
  const video = document.querySelector<HTMLVideoElement>('video[data-preview-pool-role="program"]')!;
  Object.defineProperty(video, 'readyState', { configurable: true, value: HTMLMediaElement.HAVE_CURRENT_DATA });
  fireEvent.loadedData(video);
  const next = planned();
  next.revision += 1;
  view.rerender(tree(next, 3));
  expect(video.isConnected).toBe(true);
  expect(video.dataset.previewActive).toBe('true');
  expect(video.currentTime).toBe(3);
  await screen.findByTestId(key(next, 0));
  frame(next, 0, 3);
  expect(video.isConnected).toBe(false);
  expect(presented(next, 0)).toBe(true);
});

it('keeps the previous scene on a failed replacement and allows retry', async () => {
  const value = planned();
  const view = renderInteractive(tree(value, 3));
  await screen.findByTestId(key(value, 0));
  frame(value, 0, 3);
  sceneSeam.preview.mockRejectedValue(new Error('New Head unavailable'));
  const next = { ...value, revision: value.revision + 1 };
  view.rerender(tree(next, 3));
  expect((await screen.findByRole('alert')).textContent).toContain('New Head unavailable');
  expect(presented(value, 0)).toBe(true);
  expect(screen.getByTestId(key(value, 0)).dataset.active).toBe('false');
  fireEvent.click(screen.getByRole('button', { name: '重试' }));
  await waitFor(() => expect(sceneSeam.preview).toHaveBeenCalledTimes(5));
});

it('keeps the scene until a recorded replacement has decoded its requested frame', async () => {
  const value = planned();
  const view = renderInteractive(tree(value, 3));
  const scene = await screen.findByTestId(key(value, 0));
  frame(value, 0, 3);
  const next = project();
  next.revision += 1;
  view.rerender(tree(next, 3));
  expect(scene.isConnected).toBe(true);
  expect(presented(value, 0)).toBe(true);
  const video = document.querySelector<HTMLVideoElement>('video[data-preview-target="true"]')!;
  Object.defineProperty(video, 'readyState', { configurable: true, value: HTMLMediaElement.HAVE_CURRENT_DATA });
  fireEvent.loadedData(video);
  expect(video.dataset.previewActive).toBe('true');
  expect(scene.isConnected).toBe(false);
});

it('bounds the pool to the active neighbours and the presented clip, and renderers to two', async () => {
  const value = structuredClone(PREVIEW_PROJECT);
  value.document.tracks[0]!.clips = value.document.tracks[0]!.clips.slice(0, 6);
  value.document.duration_seconds = 36;
  const view = renderInteractive(tree(value, 1));
  const first = await screen.findByTestId(key(value, 0));
  await prefetched(value, 1);
  frame(value, 0, 1);
  // The presented target and the next clip, warming.
  expect(sceneSeam.live).toBe(2);
  view.rerender(tree(value, 19));
  await screen.findByTestId(key(value, 3));
  await Promise.all([prefetched(value, 2), prefetched(value, 4)]);
  expect(first.isConnected).toBe(true);
  expect(document.querySelectorAll('[data-camera-clip-id]')).toHaveLength(4);
  expect(sceneSeam.live).toBe(2);
  frame(value, 3, 1);
  expect(first.isConnected).toBe(false);
  expect(document.querySelectorAll('[data-camera-clip-id]')).toHaveLength(3);
  expect(screen.getByTestId(key(value, 4)).dataset.active).toBe('false');
  expect([sceneSeam.live, sceneSeam.peak, sceneSeam.mounts]).toEqual([2, 2, 4]);
});

it('uses the clip speed and the same visual transform, effects and transition while holding a scene', async () => {
  const value = planned();
  const clip = value.document.tracks[0]!.clips[0]!;
  clip.placement.speed = 2;
  clip.transform.x = 192;
  clip.transform.opacity = 0.5;
  clip.transitions.video_in = { kind: 'fade', duration_seconds: 1 };
  clip.effects = [{ id: 'gray', kind: 'grayscale', enabled: true, parameters: {} }];
  const view = renderInteractive(tree(value, 0.25));
  await screen.findByTestId(key(value, 0));
  const props = () => sceneSeam.slots.get(key(value, 0))!;
  expect(props().readSourceTime!()).toBe(0.5);
  expect(props().frameStyle).toMatchObject({ opacity: 0.125, filter: 'grayscale(1)' });
  expect(props().frameStyle?.transform).toContain('translate3d(10%, 0%, 0)');
  frame(value, 0, 0.5);
  view.rerender(tree(value, 7));
  expect(props().readSourceTime!()).toBe(0.5);
  expect(props().frameStyle?.opacity).toBe(0.125);
});

it('distinguishes planned 3D preview from recorded playback in the transport bar', () => {
  const plannedView = renderInteractive(tree(planned(), 1));
  const plannedPill = plannedView.container.querySelector('[data-program-source-status]')!;
  expect(plannedPill.getAttribute('data-program-source-status')).toBe('planned-preview');
  expect(plannedPill.textContent).toBe('待录制 · 3D 预演');

  plannedView.rerender(tree(project(), 1));
  const recordedPill = plannedView.container.querySelector('[data-program-source-status]')!;
  expect(recordedPill.getAttribute('data-program-source-status')).toBe('recorded');
  expect(recordedPill.textContent).toBe('已录制');
});

it('suppresses the competing frame-seeking pill while a planned 3D preview is booting', () => {
  sceneSeam.preview.mockImplementation(() => new Promise(() => {}));
  const view = renderInteractive(tree(planned(), 1));
  expect(screen.getByRole('region', { name: '视频预览' }).className).toContain('@container/program');
  expect(view.container.querySelector('[data-program-transport]')?.className).toContain('flex-wrap');
  expect(screen.getByText('正在加载预演…')).toBeTruthy();
  expect(screen.queryByText('正在定位帧')).toBeNull();
});
