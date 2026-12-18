import { fireEvent, screen, waitFor, within } from '@testing-library/react';
import { describe, expect, it, vi } from 'vitest';

import type { MediaAsset, Project, TimelineClip, TimelineTrack } from '../../../shared/desktop/dto';
import { unavailableNativeShell } from '../../../data/nativeShell';
import { CLIP_A, CLIP_B, PROJECT, RECORDED_PROJECT, STORY_ID, clip, syncLockProject } from './test/workspaceFixtures';
import { registerWorkspaceTestHooks, openDisplayCommands, openSourcePreview, renderWorkspace, runMarkerCommand, stepTimelineSeconds } from './test/workspaceTestHarness';

vi.mock('flexlayout-react', async (importOriginal) => (await import('./test/flexlayoutMock')).createFlexLayoutMock(importOriginal));

registerWorkspaceTestHooks();

describe('unified project workspace — multicam, assets and fit to fill', () => {
  it('creates a marker-synchronized multicam source from selected Project media', async () => {
    const source = (id: string, name: string, markerTime: number): MediaAsset => ({
      id, project_id: PROJECT.id, path: `D:\\media\\${id}.mp4`, name, kind: 'video', duration_seconds: 10,
      width: 1920, height: 1080, file_size: 1_024, has_audio: true, proxy_path: null,
      proxy_status: { status: 'not_requested' }, waveform: null, metadata_status: { status: 'ready' },
      markers: [{ id: `${id}-marker`, time: markerTime, duration: 0, label: 'Clap', color: '#00AAFF', kind: 'comment', comment: '' }],
      created_at: PROJECT.updated_at,
    });
    const first = source('angle-1', 'Camera One', 2);
    const second = source('angle-2', 'Camera Two', 3);
    const createMulticam = vi.fn(() => new Promise(() => undefined));
    renderWorkspace({ assets: [first, second], createMulticam });
    const panel = await screen.findByRole('region', { name: '项目素材' });
    fireEvent.pointerDown(within(panel).getByRole('button', { name: '更多素材操作' }), { button: 0, ctrlKey: false });
    fireEvent.click(screen.getByRole('menuitem', { name: '创建多机位序列' }));
    const dialog = screen.getByRole('dialog', { name: '创建多机位源序列' });
    fireEvent.change(within(dialog).getByRole('combobox', { name: '同步点' }), { target: { value: 'marker' } });
    fireEvent.change(within(dialog).getByLabelText('标记名称'), { target: { value: 'Clap' } });
    fireEvent.click(within(dialog).getByRole('checkbox', { name: '音频随摄像机切换；关闭时固定使用角度 1 音频' }));
    fireEvent.click(within(dialog).getByRole('button', { name: '同步并创建' }));

    await waitFor(() => expect(createMulticam).toHaveBeenCalledWith(PROJECT.id, {
      base_revision: PROJECT.revision,
      asset_ids: ['angle-1', 'angle-2'],
      sync_method: 'marker',
      marker_label: 'Clap',
      switch_audio: true,
    }));
  });

  it('shows all multicam angles in Program and switches at the Timeline playhead', async () => {
    const groupId = '00000000-0000-4000-8000-000000000700';
    const source = (id: string, name: string): MediaAsset => ({
      id, project_id: PROJECT.id, path: `D:\\media\\${id}.mp4`, name, kind: 'video', duration_seconds: 10,
      width: 1920, height: 1080, file_size: 1_024, has_audio: true, proxy_path: null,
      proxy_status: { status: 'not_requested' }, waveform: null, metadata_status: { status: 'ready' }, markers: [],
      created_at: PROJECT.updated_at,
    });
    const angleClip = (id: string, assetId: string, angle: number, enabled: boolean): TimelineClip => ({
      ...clip(id, `Angle ${angle}`),
      material: { kind: 'asset', asset_id: assetId, media_duration_seconds: 10 },
      placement: { ...clip(id, `Angle ${angle}`).placement, duration: 10, source_out: 10, enabled },
      metadata: { multicam: { group_id: groupId, angle, angle_name: `Camera ${angle}`, sync_method: 'audio', switch_audio: true } },
    });
    const firstTrack = { ...PROJECT.document.tracks[0]!, clips: [angleClip(CLIP_A, 'angle-1', 1, true)] };
    const secondTrack: TimelineTrack = {
      ...firstTrack,
      id: '00000000-0000-4000-8000-000000000701',
      name: 'Angle 2',
      order: 1,
      clips: [angleClip(CLIP_B, 'angle-2', 2, false)],
    };
    const project: Project = {
      ...PROJECT,
      document: { ...PROJECT.document, duration_seconds: 10, tracks: [firstTrack, secondTrack] },
    };
    const switchMulticamAngle = vi.fn(() => new Promise(() => undefined));
    renderWorkspace({
      project,
      assets: [source('angle-1', 'Camera One'), source('angle-2', 'Camera Two')],
      switchMulticamAngle,
      shell: { ...unavailableNativeShell, available: true, mediaSrc: (path) => `vibe-cs-media://localhost${path.slice(4)}` },
    });

    const view = await screen.findByRole('complementary', { name: '多机位视图' });
    expect(within(view).getAllByRole('button')).toHaveLength(2);
    expect(within(view).getByRole('button', { name: '切换到摄像机 1 Camera 1' }).getAttribute('aria-pressed')).toBe('true');
    fireEvent.click(within(view).getByRole('button', { name: '切换到摄像机 2 Camera 2' }));
    await waitFor(() => expect(switchMulticamAngle).toHaveBeenCalledWith(PROJECT.id, {
      base_revision: PROJECT.revision,
      group_id: groupId,
      angle: 2,
      timeline_time: 0,
    }));
  });

  it('switches the docked Project panel between Adobe-style List and Icon views', async () => {
    renderWorkspace({
      project: RECORDED_PROJECT,
      shell: {
        ...unavailableNativeShell,
        available: true,
        mediaSrc: (path) => `vibe-cs-media://localhost${path.slice(4)}`,
      },
    });

    const panel = await screen.findByRole('region', { name: '项目素材' });
    expect(within(panel).getByRole('radio', { name: '列表视图' }).getAttribute('data-state')).toBe('checked');
    fireEvent.click(within(panel).getByRole('radio', { name: '图标视图' }));

    expect(panel.querySelector('[data-project-media-view="icon"]')).toBeTruthy();
    const recorded = within(panel).getByRole('option', { name: '选择素材 B' });
    expect(recorded.querySelector('img')?.getAttribute('src')).toContain('/media/assets/asset-b/thumbnail?time=1');
    fireEvent.click(recorded);
    expect(Number(screen.getByRole('slider', { name: '时间轴播放头' }).getAttribute('aria-valuenow'))).toBe(5);

    fireEvent.click(within(panel).getByRole('radio', { name: '列表视图' }));
    expect(panel.querySelector('[data-project-media-view="list"]')).toBeTruthy();
  });

  it('toggles clip display layers and derives repeated-frame and Through Edit markers', async () => {
    const source = (id: string, name: string, start: number, sourceIn: number, sourceOut: number): TimelineClip => ({
      ...clip(id, name),
      material: { kind: 'asset', asset_id: 'shared-source', media_duration_seconds: 20 },
      placement: { ...clip(id, name).placement, start, duration: 5, source_in: sourceIn, source_out: sourceOut },
      keyframes: name === 'A'
        ? [{ id: 'x', time: 1, property: 'x', value: 10, interpolation: 'linear', in_tangent: 0, out_tangent: 0 }]
        : [],
    });
    const project: Project = {
      ...PROJECT,
      document: {
        ...PROJECT.document,
        duration_seconds: 15,
        tracks: PROJECT.document.tracks.map((track) => track.id === STORY_ID ? {
          ...track,
          clips: [
            source(CLIP_A, 'A', 0, 0, 5),
            source(CLIP_B, 'B', 5, 5, 10),
            source('00000000-0000-4000-8000-000000000220', 'C', 10, 4, 9),
          ],
        } : track),
      },
    };
    renderWorkspace({ project, shell: { ...unavailableNativeShell, mediaSrc: (path) => path } });
    const clipA = await screen.findByRole('button', { name: /A 5\.0s · 已录制/u });
    expect(screen.getAllByRole('img', { name: 'Through Edit 00:05.000' })).toHaveLength(2);
    expect(screen.getAllByRole('img', { name: '重复帧 B' })).toHaveLength(1);
    expect(screen.getAllByRole('img', { name: '重复帧 C' })).toHaveLength(1);
    expect(clipA.querySelector('canvas[data-filmstrip-canvas]')).toBeTruthy();
    expect(screen.getByRole('button', { name: '关键帧 00:01.000 1 个属性' })).toBeTruthy();

    const toggle = (name: string) => {
      openDisplayCommands();
      fireEvent.click(screen.getByRole('menuitem', { name: new RegExp(name, 'u') }));
    };
    toggle('片段名称');
    toggle('视频缩略图：不显示');
    toggle('关键帧');
    toggle('重复帧标记');
    toggle('Through Edit 标记');
    expect(clipA.querySelector('canvas[data-filmstrip-canvas]')).toBeNull();
    expect(clipA.querySelector('.bottom-0')).toBeNull();
    expect(screen.queryByRole('button', { name: '关键帧 00:01.000 1 个属性' })).toBeNull();
    expect(screen.queryByRole('img', { name: '重复帧 B' })).toBeNull();
    expect(screen.queryByRole('img', { name: 'Through Edit 00:05.000' })).toBeNull();
  });

  it('keeps the last recorded source frame mounted until the next selected source is ready', async () => {
    renderWorkspace({
      project: RECORDED_PROJECT,
      shell: {
        ...unavailableNativeShell,
        available: true,
        mediaSrc: (path) => `vibe-cs-media://localhost${path.slice(4)}`,
      },
    });

    const panel = await screen.findByRole('region', { name: '项目素材' });
    fireEvent.click(within(panel).getByRole('option', { name: '选择素材 A' }));
    await openSourcePreview();
    const source = screen.getByRole('region', {name: '源预览'});
    const sourceA = source.querySelector<HTMLVideoElement>('video[data-source-preview-asset-id="asset-a"]');
    expect(sourceA?.getAttribute('src')).toBe('vibe-cs-media://localhost/media/assets/asset-a/stream');
    expect(sourceA?.hasAttribute('controls')).toBe(false);
    expect(sourceA?.className).toContain('object-contain');
    fireEvent.loadedData(sourceA!);
    expect(sourceA?.dataset.sourcePreviewVisible).toBe('true');

    fireEvent.click(within(panel).getByRole('option', { name: '选择素材 B' }));
    const sourceB = source.querySelector<HTMLVideoElement>('video[data-source-preview-asset-id="asset-b"]');
    expect(sourceA?.dataset.sourcePreviewVisible).toBe('true');
    expect(sourceB?.dataset.sourcePreviewVisible).toBe('false');
    fireEvent.loadedData(sourceB!);
    expect(sourceA?.dataset.sourcePreviewVisible).toBe('false');
    expect(sourceB?.dataset.sourcePreviewVisible).toBe('true');
  });

  it('treats imported images as five-second visual media with an image source preview', async () => {
    const image: MediaAsset = {
      id: 'asset-image',
      project_id: PROJECT.id,
      path: 'D:\\media\\title.png',
      name: 'Title card',
      kind: 'image',
      duration_seconds: 0.04,
      width: 1920,
      height: 1080,
      file_size: 4_096,
      has_audio: false,
      proxy_path: null,
      proxy_status: { status: 'not_requested' },
      waveform: null,
      metadata_status: { status: 'ready' },
      markers: [],
      created_at: PROJECT.updated_at,
    };
    renderWorkspace({
      assets: [image],
      shell: {
        ...unavailableNativeShell,
        available: true,
        mediaSrc: (path) => `vibe-cs-media://localhost${path.slice(4)}`,
      },
    });

    await openSourcePreview();
    const option = await screen.findByRole('option', { name: '选择素材 Title card' });
    expect(option.textContent).toContain('5s');
    expect(option.querySelector('[title="00:05.000"]')).not.toBeNull();
    fireEvent.click(option);
    const preview = await waitFor(() => {
      const element = document.querySelector<HTMLImageElement>('img[data-source-preview-asset-id="asset-image"]');
      expect(element).not.toBeNull();
      return element!;
    });
    expect(preview.getAttribute('src')).toBe('vibe-cs-media://localhost/media/assets/asset-image/stream');
    fireEvent.load(preview);
    expect(preview.dataset.sourcePreviewVisible).toBe('true');
    expect(screen.getByRole('button', { name: '在播放头插入 Title card' })).toBeTruthy();
  });

  it('relinks and removes only an unreferenced imported asset while preserving its source file', async () => {
    const asset: MediaAsset = {
      id: 'asset-manage',
      project_id: PROJECT.id,
      path: 'D:\\media\\manage.wav',
      name: 'Manage me',
      kind: 'audio',
      duration_seconds: 6,
      width: null,
      height: null,
      file_size: 4_096,
      has_audio: true,
      proxy_path: null,
      proxy_status: { status: 'not_requested' },
      waveform: [0.2],
      metadata_status: { status: 'ready' },
      markers: [],
      created_at: PROJECT.updated_at,
    };
    const relinkMediaAsset = vi.fn(async () => ({ ...asset, path: 'E:\\moved\\manage.wav' }));
    const deleteMediaAsset = vi.fn(async () => undefined);
    const chooseFiles = vi.fn(async () => ['E:\\moved\\manage.wav']);
    renderWorkspace({
      assets: [asset],
      relinkMediaAsset,
      deleteMediaAsset,
      shell: { ...unavailableNativeShell, available: true, chooseFiles },
    });

    await openSourcePreview();
    fireEvent.click(await screen.findByRole('option', { name: '选择素材 Manage me' }));
    fireEvent.click(screen.getByRole('button', { name: '重新定位素材 Manage me' }));
    await waitFor(() => expect(relinkMediaAsset).toHaveBeenCalledWith('asset-manage', 'E:\\moved\\manage.wav'));

    fireEvent.click(await screen.findByRole('option', { name: '选择素材 Manage me' }));
    fireEvent.click(screen.getByRole('button', { name: '从项目移除素材 Manage me' }));
    const dialog = screen.getByRole('dialog', { name: '从项目移除素材？' });
    expect(dialog.textContent).toContain('仅移除项目中的素材记录，保留源文件。');
    fireEvent.click(within(dialog).getByRole('button', { name: '移除素材' }));
    await waitFor(() => expect(deleteMediaAsset).toHaveBeenCalledWith('asset-manage'));
  });

  it('allows a missing referenced Timeline asset to relink but never to delete or place again', async () => {
    const referencedAsset: MediaAsset = {
      id: 'asset-a',
      project_id: PROJECT.id,
      path: 'D:\\media\\a.mp4',
      name: 'A source',
      kind: 'video',
      duration_seconds: 5,
      width: 1920,
      height: 1080,
      file_size: 8_192,
      has_audio: true,
      proxy_path: null,
      proxy_status: { status: 'not_requested' },
      waveform: null,
      metadata_status: { status: 'unavailable', message: 'source media file is missing' },
      markers: [],
      created_at: PROJECT.updated_at,
    };
    renderWorkspace({ project: RECORDED_PROJECT, assets: [referencedAsset] });

    await openSourcePreview();
    const option = await screen.findByRole('option', { name: '选择素材 A' });
    expect(option.textContent).toContain('不可用');
    fireEvent.click(option);
    expect(screen.getByRole('button', { name: '重新定位素材 A source' })).toBeTruthy();
    expect(screen.queryByRole('button', { name: '从项目移除素材 A source' })).toBeNull();
    expect(screen.queryByRole('button', { name: '在播放头插入 A source' })).toBeNull();
    expect(screen.getByText('源文件不可用')).toBeTruthy();
  });

  it.each([false, true])('inserts Source with Sync Lock and marker ripple=%s in one Human Edit', async (rippleMarkers) => {
    const asset: MediaAsset = {
      id: 'asset-new',
      project_id: PROJECT.id,
      path: 'D:\\media\\new.mp4',
      name: 'New angle',
      kind: 'video',
      duration_seconds: 6,
      width: 1920,
      height: 1080,
      file_size: 1_024,
      has_audio: true,
      proxy_path: null,
      proxy_status: { status: 'not_requested' },
      waveform: null,
      metadata_status: { status: 'ready' },
      markers: [],
      created_at: PROJECT.updated_at,
    };
    const applyProjectPatch = vi.fn();
    const base = syncLockProject();
    const project: Project = {
      ...base,
      document: {
        ...base.document,
        markers: [{ id: 'downstream', time: 8, duration: 0, label: 'Downstream', color: '#2F6FED', kind: 'comment', comment: '' }],
        settings: { ...base.document.settings, ripple_sequence_markers: rippleMarkers },
      },
    };
    renderWorkspace({ project, assets: [asset], applyProjectPatch });

    await openSourcePreview();
    fireEvent.click(await screen.findByRole('option', { name: '选择素材 New angle' }));
    const sourcePlayhead = screen.getByRole('slider', { name: '源素材播放头' });
    fireEvent.change(sourcePlayhead, { target: { value: 1 } });
    fireEvent.click(screen.getByRole('button', { name: '标记源入点' }));
    fireEvent.change(sourcePlayhead, { target: { value: 4 - 1 / PROJECT.document.fps } });
    fireEvent.click(screen.getByRole('button', { name: '标记源出点' }));
    fireEvent.keyDown(window, { key: ',' });

    await waitFor(() => expect(applyProjectPatch).toHaveBeenCalledWith(expect.objectContaining({
      base_revision: project.revision,
      scope: { kind: 'project' },
      operations: [expect.objectContaining({
        op: 'replace_track_clips',
        track_id: STORY_ID,
        clips: [
          expect.objectContaining({
            name: 'New angle',
            material: { kind: 'asset', asset_id: 'asset-new', media_duration_seconds: 6 },
            placement: expect.objectContaining({ start: 0, duration: 3, source_in: 1, source_out: 4 }),
          }),
          expect.objectContaining({ id: CLIP_A, placement: expect.objectContaining({ start: 3 }) }),
          expect.objectContaining({ id: CLIP_B, placement: expect.objectContaining({ start: 8 }) }),
        ],
      }), expect.objectContaining({
        op: 'replace_track_clips',
        track_id: '00000000-0000-4000-8000-000000000097',
        clips: [expect.objectContaining({ placement: expect.objectContaining({ start: 9 }) })],
      }), ...(rippleMarkers ? [{
        op: 'replace_markers',
        // oxlint-disable-next-line vitest/no-conditional-expect -- the case parameter selects the expected operation list
        markers: [expect.objectContaining({ id: 'downstream', time: 11 })],
      }] : [])],
    })));
    expect(applyProjectPatch).toHaveBeenCalledTimes(1);
  });

  it('resolves a four-point duration mismatch through Fit to Fill', async () => {
    const asset: MediaAsset = {
      id: 'asset-fit', project_id: PROJECT.id, path: 'D:\\media\\fit.mp4', name: 'Fit source', kind: 'video',
      duration_seconds: 6, width: 1920, height: 1080, file_size: 4_096, has_audio: true,
      proxy_path: null, proxy_status: { status: 'not_requested' }, waveform: null,
      metadata_status: { status: 'ready' }, markers: [], created_at: PROJECT.updated_at,
    };
    const applyProjectPatch = vi.fn();
    renderWorkspace({ project: RECORDED_PROJECT, assets: [asset], applyProjectPatch });
    await openSourcePreview();
    const playhead = await screen.findByRole('slider', { name: '时间轴播放头' });
    stepTimelineSeconds(playhead, 2);
    runMarkerCommand('在播放头标记入点');
    stepTimelineSeconds(playhead, 4);
    runMarkerCommand('在播放头标记出点');
    fireEvent.click(screen.getByRole('option', { name: '选择素材 Fit source' }));
    fireEvent.click(screen.getByRole('button', { name: '在播放头插入 Fit source' }));

    const dialog = screen.getByRole('dialog', { name: '两个选段时长不同' });
    expect(within(dialog).getByRole<HTMLInputElement>('radio', { name: '更改片段速度（Fit to Fill）' }).checked).toBe(true);
    fireEvent.click(within(dialog).getByRole('button', { name: '应用四点编辑' }));
    await waitFor(() => expect(applyProjectPatch).toHaveBeenCalledWith(expect.objectContaining({
      operations: expect.arrayContaining([expect.objectContaining({
        op: 'replace_track_clips',
        track_id: STORY_ID,
        clips: expect.arrayContaining([expect.objectContaining({
          name: 'Fit source',
          placement: expect.objectContaining({ start: 2, duration: 4, source_in: 0, source_out: 6, speed: 1.5 }),
        })]),
      })]),
    })));
  }, 30_000);

});
