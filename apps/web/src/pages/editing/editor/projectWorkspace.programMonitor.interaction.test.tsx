import { fireEvent, screen, waitFor, within } from '@testing-library/react';
import { describe, expect, it, vi } from 'vitest';

import type { Project, TimelineClip } from '../../../shared/desktop/dto';
import { unavailableNativeShell } from '../../../data/nativeShell';
import { CLIP_A, RECORDED_PROJECT, STORY_ID, clip } from './test/workspaceFixtures';
import { registerWorkspaceTestHooks, renderWorkspace, stepTimelineSeconds } from './test/workspaceTestHarness';

vi.mock('flexlayout-react', async (importOriginal) => (await import('./test/flexlayoutMock')).createFlexLayoutMock(importOriginal));

registerWorkspaceTestHooks();

describe('unified project workspace — program monitor compositing', () => {
  it('rejects stale Program media time updates until the desired source frame is presented', async () => {
    renderWorkspace({
      project: RECORDED_PROJECT,
      shell: {
        ...unavailableNativeShell,
        available: true,
        mediaSrc: (path) => `vibe-cs-media://localhost${path.slice(4)}`,
      },
    });

    const preview = await screen.findByLabelText<HTMLVideoElement>('A 视频预览');
    Object.defineProperties(preview, {
      currentTime: { configurable: true, writable: true, value: 2 },
      seeking: { configurable: true, value: false },
    });
    fireEvent.timeUpdate(preview);
    expect(Number(screen.getByRole('slider', { name: '时间轴播放头' }).getAttribute('aria-valuenow'))).toBe(0);
  });

  it('keeps a paused frame-snapped playhead authoritative after Program seek completion', async () => {
    renderWorkspace({
      project: RECORDED_PROJECT,
      shell: {
        ...unavailableNativeShell,
        available: true,
        mediaSrc: (path) => `vibe-cs-media://localhost${path.slice(4)}`,
      },
    });

    const playhead = await screen.findByRole('slider', { name: '时间轴播放头' });
    stepTimelineSeconds(playhead, 1);
    expect(Number(playhead.getAttribute('aria-valuenow'))).toBe(1);
    const preview = screen.getByLabelText<HTMLVideoElement>('A 视频预览');
    Object.defineProperties(preview, {
      currentTime: { configurable: true, writable: true, value: 1.000_001 },
      seeking: { configurable: true, value: false },
    });
    fireEvent.timeUpdate(preview);
    expect(Number(playhead.getAttribute('aria-valuenow'))).toBe(1);
  });

  it('previews canonical static and animated transforms on the stable Program Monitor pool', async () => {
    const project: Project = {
      ...RECORDED_PROJECT,
      document: {
        ...RECORDED_PROJECT.document,
        tracks: RECORDED_PROJECT.document.tracks.map((track) => track.id !== STORY_ID ? track : {
          ...track,
          clips: track.clips.map((candidate) => candidate.id !== CLIP_A ? candidate : {
            ...candidate,
            transform: { ...candidate.transform, y: 54, scale_x: 1.2, scale_y: 0.8, rotation: 15, opacity: 0.5 },
            keyframes: [
              { id: 'x-0', time: 0, property: 'x', value: 96, interpolation: 'linear' as const, in_tangent: 0, out_tangent: 0  },
              { id: 'x-1', time: 1, property: 'x', value: 192, interpolation: 'linear' as const, in_tangent: 0, out_tangent: 0  },
            ],
          }),
        }),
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

    const preview = await screen.findByLabelText<HTMLVideoElement>('A 视频预览');
    expect(preview.dataset.previewTransformX).toBe('96');
    expect(preview.dataset.previewTransformY).toBe('54');
    expect(preview.dataset.previewScaleX).toBe('1.2');
    expect(preview.dataset.previewScaleY).toBe('0.8');
    expect(preview.dataset.previewRotation).toBe('15');
    expect(preview.dataset.previewOpacity).toBe('0.5');
    expect(preview.style.transform).toContain('translate3d(5%');
    expect(preview.style.opacity).toBe('0.5');

    stepTimelineSeconds(screen.getByRole('slider', { name: '时间轴播放头' }), 1);
    await waitFor(() => expect(screen.getByLabelText<HTMLVideoElement>('A 视频预览').dataset.previewTransformX).toBe('192'));
    expect(screen.getByRole('region', { name: '视频预览' }).querySelectorAll('video')).toHaveLength(4);
  });

  it('previews canonical text tracks and omits unsupported text transitions', async () => {
    const textClipId = '00000000-0000-4000-8000-000000000099';
    const textClip: TimelineClip = {
      ...clip(textClipId, 'Title'),
      placement: { ...clip(textClipId, 'Title').placement, duration: 5, source_out: 5 },
      transform: { ...clip(textClipId, 'Title').transform, x: 96, y: 54, opacity: 0.5 },
      keyframes: [
        { id: 'title-x-0', time: 0, property: 'x', value: 96, interpolation: 'linear' as const, in_tangent: 0, out_tangent: 0  },
        { id: 'title-x-1', time: 1, property: 'x', value: 192, interpolation: 'linear' as const, in_tangent: 0, out_tangent: 0  },
      ],
      text: {
        content: 'NiKo',
        font_family: 'Arial',
        font_asset_id: null,
        font_size: 72,
        color: '#FFFFFF',
        background: '#000000',
        align: 'center',
      },
    };
    const project: Project = {
      ...RECORDED_PROJECT,
      document: {
        ...RECORDED_PROJECT.document,
        tracks: [...RECORDED_PROJECT.document.tracks, {
          id: '00000000-0000-4000-8000-000000000098',
          name: 'Titles',
          kind: 'text',
          order: RECORDED_PROJECT.document.tracks.length,
          muted: false,
          solo: false,
          volume: 1,
          pan: 0,
          keyframes: [],
          locked: false,
          hidden: false,
          clips: [textClip],
        }],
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

    const overlay = await screen.findByText('NiKo', { selector: `[data-program-text-clip-id="${textClipId}"]` });
    expect(overlay.dataset.programTextX).toBe('96');
    expect(overlay.dataset.programTextY).toBe('54');
    expect(overlay.dataset.programTextOpacity).toBe('0.5');
    expect(overlay.style.left).toBe('55%');
    expect(overlay.style.top).toBe('55%');

    stepTimelineSeconds(screen.getByRole('slider', { name: '时间轴播放头' }), 1);
    await waitFor(() => expect(overlay.dataset.programTextX).toBe('192'));
    expect(overlay.style.left).toBe('60%');

    fireEvent.doubleClick(screen.getByRole('button', { name: /Title 5\.0s · 已生成/u }));
    expect(await screen.findByRole('region', { name: '片段属性' })).toBeTruthy();
    const textStyle = screen.getByRole('region', { name: '文字样式' });
    expect(within(textStyle).getByLabelText<HTMLTextAreaElement>('文字内容').value).toBe('NiKo');
    expect(within(textStyle).getByLabelText<HTMLInputElement>('字体').value).toBe('Arial');
    expect(within(textStyle).getByLabelText<HTMLInputElement>('字号').value).toBe('72');
    expect(within(textStyle).getByLabelText<HTMLSelectElement>('对齐').value).toBe('center');
    expect(within(textStyle).getByRole('checkbox', { name: '启用文字背景' }).getAttribute('aria-checked')).toBe('true');
    expect(screen.queryByLabelText('入场转场')).toBeNull();
    expect(screen.queryByLabelText('出场转场')).toBeNull();
  });

  it('composites non-Story video tracks without giving them Transport authority', async () => {
    const overlayTrackId = '00000000-0000-4000-8000-000000000097';
    const overlayClipId = '00000000-0000-4000-8000-000000000096';
    const source = RECORDED_PROJECT.document.tracks.find((track) => track.id === STORY_ID)!.clips[1]!;
    const overlayClip: TimelineClip = {
      ...source,
      id: overlayClipId,
      name: 'Reaction overlay',
      placement: { ...source.placement, start: 0, duration: 5, source_in: 1, source_out: 6 },
      transform: { ...source.transform, x: 96, y: 54, scale_x: 0.5, scale_y: 0.5, opacity: 0.8 },
    };
    const project: Project = {
      ...RECORDED_PROJECT,
      document: {
        ...RECORDED_PROJECT.document,
        tracks: [...RECORDED_PROJECT.document.tracks, {
          id: overlayTrackId,
          name: 'Overlay',
          kind: 'overlay',
          order: RECORDED_PROJECT.document.tracks.length,
          muted: true,
          solo: false,
          volume: 1,
          pan: 0,
          keyframes: [],
          locked: false,
          hidden: false,
          clips: [overlayClip],
        }],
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

    const monitor = await screen.findByRole('region', { name: '视频预览' });
    const layer = monitor.querySelector<HTMLElement>(`[data-preview-track-id="${overlayTrackId}"]`);
    expect(layer).not.toBeNull();
    const preview = layer?.querySelector('video') as HTMLVideoElement;
    const play = vi.fn(() => Promise.resolve());
    Object.defineProperties(preview, {
      readyState: { configurable: true, value: HTMLMediaElement.HAVE_ENOUGH_DATA },
      play: { configurable: true, value: play },
      pause: { configurable: true, value: vi.fn() },
    });
    fireEvent.loadedData(preview);
    await waitFor(() => expect(preview.dataset.previewActive).toBe('true'));
    expect(preview.dataset.previewTransformX).toBe('96');
    expect(preview.dataset.previewScaleX).toBe('0.5');
    expect(preview.dataset.previewOpacity).toBe('0.8');
    expect(preview.muted).toBe(true);
    expect(layer?.style.zIndex).toBe(String(1 + project.document.tracks.length - 1));

    const basePreview = monitor.querySelector<HTMLVideoElement>('video[data-preview-track-id=""][data-preview-active="true"]');
    if (basePreview === null) throw new Error('expected the Story Program video');
    Object.defineProperties(basePreview, {
      play: { configurable: true, value: vi.fn(() => Promise.resolve()) },
      pause: { configurable: true, value: vi.fn() },
    });
    fireEvent.click(screen.getByRole('button', { name: '播放时间轴' }));
    await waitFor(() => expect(play).toHaveBeenCalled());
    preview.currentTime = 2;
    fireEvent.timeUpdate(preview);
    expect(Number(screen.getByRole('slider', { name: '时间轴播放头' }).getAttribute('aria-valuenow'))).not.toBe(1);
    fireEvent.click(screen.getByRole('button', { name: 'K 暂停时间轴' }));
  });

  it('previews still-image Story clips without creating a video clock', async () => {
    const imageClip: TimelineClip = {
      ...clip(CLIP_A, 'Title card'),
      material: { kind: 'asset', asset_id: 'asset-image', media_duration_seconds: 5 },
      placement: { ...clip(CLIP_A, 'Title card').placement, duration: 5, source_out: 5 },
      transform: { ...clip(CLIP_A, 'Title card').transform, x: 96, y: 54, opacity: 0.8 },
      metadata: { media_asset_id: 'asset-image', media_kind: 'image/png' },
    };
    const project: Project = {
      ...RECORDED_PROJECT,
      document: {
        ...RECORDED_PROJECT.document,
        duration_seconds: 5,
        tracks: RECORDED_PROJECT.document.tracks.map((track) => track.id === STORY_ID
          ? { ...track, clips: [imageClip] }
          : track),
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

    const monitor = await screen.findByRole('region', { name: '视频预览' });
    const image = monitor.querySelector<HTMLImageElement>(`img[data-preview-image-clip-id="${CLIP_A}"]`);
    expect(image).not.toBeNull();
    expect(image?.getAttribute('src')).toBe('vibe-cs-media://localhost/media/assets/asset-image/stream');
    expect(image?.dataset.previewTransformX).toBe('96');
    expect(image?.dataset.previewOpacity).toBe('0.8');
    expect(monitor.dataset.monitorTargetClipId).toBe('');
    expect(monitor.querySelectorAll('video[data-preview-active="true"]')).toHaveLength(0);
  });

  it('previews Volume keyframes and the canonical fade envelope on Program audio', async () => {
    const project: Project = {
      ...RECORDED_PROJECT,
      document: {
        ...RECORDED_PROJECT.document,
        tracks: RECORDED_PROJECT.document.tracks.map((track) => track.id !== STORY_ID ? track : {
          ...track,
          clips: track.clips.map((candidate) => candidate.id !== CLIP_A ? candidate : {
            ...candidate,
            transitions: {
              ...candidate.transitions,
              audio_in: { kind: 'constant_power', duration_seconds: 1 },
            },
            keyframes: [
              { id: 'volume-0', time: 0, property: 'volume', value: 0.5, interpolation: 'linear' as const, in_tangent: 0, out_tangent: 0  },
              { id: 'volume-1', time: 1, property: 'volume', value: 1, interpolation: 'linear' as const, in_tangent: 0, out_tangent: 0  },
            ],
          }),
        }),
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

    const preview = await screen.findByLabelText<HTMLVideoElement>('A 视频预览');
    await waitFor(() => expect(preview.dataset.previewCanonicalVolume).toBe('0.5'));
    expect(preview.dataset.previewFadeFactor).toBe('0');
    expect(preview.dataset.previewOutputVolume).toBe('0');
    expect(preview.volume).toBe(0);

    stepTimelineSeconds(screen.getByRole('slider', { name: '时间轴播放头' }), 1);
    await waitFor(() => expect(screen.getByLabelText<HTMLVideoElement>('A 视频预览').dataset.previewCanonicalVolume).toBe('1'));
    expect(preview.dataset.previewFadeFactor).toBe('1');
    expect(preview.dataset.previewOutputVolume).toBe('1');
    expect(preview.volume).toBe(1);
  });

  it('previews enabled renderer-backed effects in canonical order', async () => {
    const project: Project = {
      ...RECORDED_PROJECT,
      document: {
        ...RECORDED_PROJECT.document,
        tracks: RECORDED_PROJECT.document.tracks.map((track) => track.id !== STORY_ID ? track : {
          ...track,
          clips: track.clips.map((candidate) => candidate.id !== CLIP_A ? candidate : {
            ...candidate,
            effects: [
              { id: 'color', kind: 'color_adjust', enabled: true, parameters: { brightness: 0.2, contrast: 1.5, saturation: 0.8 } },
              { id: 'gray', kind: 'grayscale', enabled: true, parameters: {} },
              { id: 'blur', kind: 'blur', enabled: true, parameters: { radius: 4 } },
            ],
          }),
        }),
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

    const preview = await screen.findByLabelText<HTMLVideoElement>('A 视频预览');
    expect(preview.dataset.previewEffects).toBe('color_adjust,grayscale,blur');
    expect(preview.style.filter).toContain('brightness(1.2) contrast(1.5) saturate(0.8) grayscale(1) blur(');
    expect(screen.getByLabelText('已启用 3 个效果')).toBeTruthy();
    expect(screen.getByRole('region', { name: '视频预览' }).querySelectorAll('video')).toHaveLength(4);
  });

  it('previews renderer-backed visual transition progress in Program', async () => {
    const project: Project = {
      ...RECORDED_PROJECT,
      document: {
        ...RECORDED_PROJECT.document,
        tracks: RECORDED_PROJECT.document.tracks.map((track) => track.id !== STORY_ID ? track : {
          ...track,
          clips: track.clips.map((candidate) => candidate.id !== CLIP_A ? candidate : {
            ...candidate,
            transitions: {
              ...candidate.transitions,
              video_in: { kind: 'zoom', duration_seconds: 2 },
            },
          }),
        }),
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

    const preview = await screen.findByLabelText<HTMLVideoElement>('A 视频预览');
    expect(preview.dataset.previewTransition).toBe('zoom');
    expect(preview.dataset.previewTransitionProgress).toBe('0');
    expect(preview.style.transform).toContain('scale(1.18, 1.18)');

    stepTimelineSeconds(screen.getByRole('slider', { name: '时间轴播放头' }), 1);
    await waitFor(() => expect(preview.dataset.previewTransitionProgress).toBe('0.5'));
    expect(preview.style.transform).toContain('scale(1.09, 1.09)');
  });

});
