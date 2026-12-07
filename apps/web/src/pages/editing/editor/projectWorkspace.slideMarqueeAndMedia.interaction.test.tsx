import { fireEvent, screen, waitFor, within } from '@testing-library/react';
import { describe, expect, it, vi } from 'vitest';

import type { MediaAsset, Project } from '../../../shared/desktop/dto';
import { unavailableNativeShell } from '../../../data/nativeShell';
import { CLIP_A, CLIP_B, CLIP_C, PROJECT, RECORDABLE_PROJECT, STORY_ID, clip, slideProject } from './test/workspaceFixtures';
import { registerWorkspaceTestHooks, openSourcePreview, renderWorkspace } from './test/workspaceTestHarness';

vi.mock('flexlayout-react', async (importOriginal) => (await import('./test/flexlayoutMock')).createFlexLayoutMock(importOriginal));

registerWorkspaceTestHooks();

describe('unified project workspace — slide, marquee and project media', () => {
  it('slides a middle Story clip with four stable Trim Monitor frames and one commit', async () => {
    const clientWidth = vi.spyOn(HTMLElement.prototype, 'clientWidth', 'get').mockReturnValue(1_000);
    const applyProjectPatch = vi.fn();
    renderWorkspace({
      project: slideProject(),
      applyProjectPatch,
      shell: {
        ...unavailableNativeShell,
        available: true,
        mediaSrc: (path) => `vibe-cs-media://localhost${path.slice(4)}`,
      },
    });

    const timeline = await screen.findByRole('region', { name: '时间轴' });
    fireEvent.keyDown(timeline, { key: 'u' });
    expect(screen.getByRole('button', { name: '滑动工具 (U)' }).getAttribute('aria-pressed')).toBe('true');
    const monitor = screen.getByRole('region', { name: '视频预览' });
    for (const video of monitor.querySelectorAll<HTMLVideoElement>('video')) {
      Object.defineProperty(video, 'readyState', { configurable: true, value: HTMLMediaElement.HAVE_ENOUGH_DATA });
    }
    const middle = screen.getByRole('button', { name: /B 2\.0s · 已录制/u });
    fireEvent.pointerDown(middle, { pointerId: 115, button: 0, clientX: 500 });
    fireEvent.pointerMove(middle, { pointerId: 115, clientX: 550 });

    const previous = screen.getByRole('button', { name: /A 4\.5s · 已录制/u });
    const selected = screen.getByRole('button', { name: /B 2\.0s · 已录制/u });
    const next = screen.getByRole('button', { name: /C 3\.5s · 已录制/u });
    expect(previous.style.width).toBe('450px');
    expect(Number(previous.dataset.sourceOut)).toBeCloseTo(4.5);
    expect(selected.style.left).toBe('450px');
    expect(selected.style.width).toBe('200px');
    expect(selected.dataset.sourceIn).toBe('1');
    expect(selected.dataset.sourceOut).toBe('3');
    expect(next.style.left).toBe('650px');
    expect(next.style.width).toBe('350px');
    expect(Number(next.dataset.sourceIn)).toBeCloseTo(2.5);
    expect(screen.getByLabelText('滑动 +00:00.500')).toBeTruthy();
    expect(applyProjectPatch).not.toHaveBeenCalled();

    expect(monitor.dataset.monitorMode).toBe('slide');
    expect(Number(monitor.dataset.monitorPoolSize)).toBe(6);
    const targets = [...monitor.querySelectorAll<HTMLVideoElement>('video[data-preview-target="true"]')];
    expect(targets).toHaveLength(4);
    targets.forEach((video) => {
      Object.defineProperty(video, 'readyState', { configurable: true, value: HTMLMediaElement.HAVE_ENOUGH_DATA });
      fireEvent.loadedData(video);
      video.currentTime = Number(video.dataset.previewSourceTime);
      fireEvent.seeked(video);
    });
    await waitFor(() => expect(targets.map((video) => video.dataset.previewSide ?? '').toSorted()).toEqual([
      'slide-in',
      'slide-next',
      'slide-out',
      'slide-previous',
    ]));
    expect(monitor.querySelectorAll('video')).toHaveLength(6);
    expect(targets.map((video) => video.getAttribute('src'))).toEqual(expect.arrayContaining([
      'vibe-cs-media://localhost/media/assets/asset-a/stream',
      'vibe-cs-media://localhost/media/assets/asset-b/stream',
      'vibe-cs-media://localhost/media/assets/asset-c/stream',
    ]));

    fireEvent.pointerUp(middle, { pointerId: 115, clientX: 550 });
    await waitFor(() => expect(applyProjectPatch).toHaveBeenCalledWith(expect.objectContaining({
      operations: [expect.objectContaining({
        op: 'replace_track_clips',
        track_id: STORY_ID,
        clips: [
          expect.objectContaining({ id: CLIP_A, placement: expect.objectContaining({ start: 0, duration: 4.5, source_in: 0, source_out: 4.5 }) }),
          expect.objectContaining({ id: CLIP_B, placement: expect.objectContaining({ start: 4.5, duration: 2, source_in: 1, source_out: 3 }) }),
          expect.objectContaining({ id: CLIP_C, placement: expect.objectContaining({ start: 6.5, duration: 3.5, source_in: 2.5, source_out: 6 }) }),
        ],
      })],
    })));
    expect(applyProjectPatch).toHaveBeenCalledTimes(1);
    expect(Number(screen.getByRole('slider', { name: '时间轴播放头' }).getAttribute('aria-valuenow'))).toBeCloseTo(4.5);
    clientWidth.mockRestore();
  });

  it('drags selected Story clips as one ordered ripple group', async () => {
    const project: Project = {
      ...PROJECT,
      document: {
        ...PROJECT.document,
        tracks: PROJECT.document.tracks.map((track) => track.id !== STORY_ID ? track : {
          ...track,
          clips: [
            track.clips[0]!,
            track.clips[1]!,
            { ...clip(CLIP_C, 'C'), placement: { ...clip(CLIP_C, 'C').placement, start: 10 } },
          ],
        }),
      },
    };
    const applyProjectPatch = vi.fn();
    renderWorkspace({ project, applyProjectPatch });

    const clipB = await screen.findByRole('button', { name: /B 5\.0s · 已录制/u });
    fireEvent.pointerDown(clipB, { pointerId: 61, button: 0, shiftKey: true, clientX: 300 });
    fireEvent.pointerDown(clipB, { pointerId: 62, button: 0, clientX: 300 });
    fireEvent.pointerMove(clipB, { pointerId: 62, clientX: 700 });
    fireEvent.pointerUp(clipB, { pointerId: 62, clientX: 700 });

    await waitFor(() => expect(applyProjectPatch).toHaveBeenCalledWith(expect.objectContaining({
      operations: [expect.objectContaining({
        op: 'replace_track_clips',
        track_id: STORY_ID,
        clips: [
          expect.objectContaining({ id: CLIP_C, placement: expect.objectContaining({ start: 0 }) }),
          expect.objectContaining({ id: CLIP_A, placement: expect.objectContaining({ start: 5 }) }),
          expect.objectContaining({ id: CLIP_B, placement: expect.objectContaining({ start: 10 }) }),
        ],
      })],
    })));
    expect(applyProjectPatch).toHaveBeenCalledTimes(1);
  });

  it('does not create a Change Group when a Story drag stays in the same insertion slot', async () => {
    const clientWidth = vi.spyOn(HTMLElement.prototype, 'clientWidth', 'get').mockReturnValue(1_000);
    const applyProjectPatch = vi.fn();
    renderWorkspace({ applyProjectPatch });

    const clipB = await screen.findByRole('button', { name: /B 5\.0s · 已录制/u });
    const originalLeft = clipB.style.left;
    fireEvent.pointerDown(clipB, { pointerId: 116, button: 0, clientX: 300 });
    fireEvent.pointerMove(clipB, { pointerId: 116, clientX: 310 });
    fireEvent.pointerUp(clipB, { pointerId: 116, clientX: 310 });

    await new Promise((resolve) => setTimeout(resolve, 0));
    expect(applyProjectPatch).not.toHaveBeenCalled();
    expect(clipB.style.left).toBe(originalLeft);
    clientWidth.mockRestore();
  });

  it('marquee-selects intersecting clips after the drag threshold', async () => {
    renderWorkspace();

    const viewport = await screen.findByRole('region', { name: '时间轴内容' });
    const grid = screen.getByRole('group', { name: '时间轴轨道网格' });
    const clipA = screen.getByRole('button', { name: /A 5\.0s · 未录制/u });
    const clipB = screen.getByRole('button', { name: /B 5\.0s · 已录制/u });
    viewport.style.setProperty('--w-track-head', '0px');
    vi.spyOn(viewport, 'getBoundingClientRect').mockReturnValue({
      x: 0, y: 0, top: 0, right: 900, bottom: 400, left: 0, width: 900, height: 400, toJSON: () => ({}),
    });
    vi.spyOn(clipA, 'getBoundingClientRect').mockReturnValue({
      x: 150, y: 100, top: 100, right: 250, bottom: 180, left: 150, width: 100, height: 80, toJSON: () => ({}),
    });
    vi.spyOn(clipB, 'getBoundingClientRect').mockReturnValue({
      x: 300, y: 100, top: 100, right: 400, bottom: 180, left: 300, width: 100, height: 80, toJSON: () => ({}),
    });

    fireEvent.pointerDown(grid, { pointerId: 63, button: 0, clientX: 100, clientY: 80 });
    expect(screen.queryByLabelText('框选范围')).toBeNull();
    fireEvent.pointerMove(grid, { pointerId: 63, clientX: 420, clientY: 200 });
    expect(screen.getByLabelText('框选范围')).toBeTruthy();
    await waitFor(() => {
      expect(clipA.className).toContain('after:border-accent');
      expect(clipB.className).toContain('after:border-accent');
    });
    fireEvent.pointerUp(grid, { pointerId: 63, clientX: 420, clientY: 200 });
    expect(screen.queryByLabelText('框选范围')).toBeNull();
  });

  it('auto-scrolls marquee selection horizontally and vertically in content coordinates', async () => {
    const clientWidth = vi.spyOn(HTMLElement.prototype, 'clientWidth', 'get').mockReturnValue(1_000);
    renderWorkspace();

    const viewport = await screen.findByRole('region', { name: '时间轴内容' });
    const grid = screen.getByRole('group', { name: '时间轴轨道网格' });
    viewport.style.setProperty('--w-track-head', '200px');
    Object.defineProperties(viewport, {
      clientHeight: { configurable: true, value: 300 },
      scrollHeight: { configurable: true, value: 600 },
    });
    vi.spyOn(viewport, 'getBoundingClientRect').mockReturnValue({
      x: 0, y: 0, top: 0, right: 1_000, bottom: 300, left: 0, width: 1_000, height: 300, toJSON: () => ({}),
    });
    const timelineZoom = screen.getByRole<HTMLInputElement>('slider', { name: '时间轴缩放' });
    fireEvent.change(timelineZoom, { target: { value: timelineZoom.max } });
    fireEvent.pointerDown(grid, { pointerId: 64, button: 0, clientX: 500, clientY: 100 });
    fireEvent.pointerMove(grid, { pointerId: 64, clientX: 990, clientY: 295 });

    await waitFor(() => {
      expect(viewport.scrollLeft).toBeGreaterThan(0);
      expect(viewport.scrollTop).toBeGreaterThan(0);
    });
    const marquee = screen.getByLabelText('框选范围');
    expect(Number.parseFloat(marquee.style.width)).toBeGreaterThan(490);
    expect(Number.parseFloat(marquee.style.height)).toBeGreaterThan(195);
    fireEvent.pointerUp(grid, { pointerId: 64, clientX: 990, clientY: 295 });
    const stoppedAt = { left: viewport.scrollLeft, top: viewport.scrollTop };
    await new Promise((resolve) => setTimeout(resolve, 50));
    expect({ left: viewport.scrollLeft, top: viewport.scrollTop }).toEqual(stoppedAt);
    clientWidth.mockRestore();
  });

  it('projects planned, recorded and imported media in the docked project panel', async () => {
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
    renderWorkspace({ project: RECORDABLE_PROJECT, assets: [asset] });

    await openSourcePreview();
    const panel = await screen.findByRole('region', { name: '项目素材' });
    expect(within(panel).getByRole('option', { name: '选择素材 A' }).getAttribute('aria-description')).toBe('未录制');
    expect(within(panel).getByRole('option', { name: '选择素材 B' }).getAttribute('aria-description')).toBe('已录制');
    expect(within(panel).getByRole('option', { name: '选择素材 New angle' }).getAttribute('aria-description')).toBe('导入');
    expect(within(panel).getByRole('group', { name: '未录制' })).toBeTruthy();
    expect(within(panel).getByRole('group', { name: '已录制' })).toBeTruthy();
    expect(within(panel).getByRole('group', { name: '导入素材' })).toBeTruthy();

    fireEvent.change(within(panel).getByRole('combobox', { name: '筛选素材状态' }), { target: { value: 'planned' } });
    expect(within(panel).getByRole('option', { name: '选择素材 A' })).toBeTruthy();
    expect(within(panel).queryByRole('option', { name: '选择素材 B' })).toBeNull();
    expect(within(panel).queryByRole('option', { name: '选择素材 New angle' })).toBeNull();

    fireEvent.click(within(panel).getByRole('option', { name: '选择素材 A' }));
    fireEvent.click(within(screen.getByRole('region', {name: '源预览'})).getByRole('button', { name: '录制片段 A' }));
    expect(screen.getByRole('dialog', { name: '录制缺失片段' }).textContent).toContain('本次录制 1 个片段');
  });

  it('edits one source-time Clip Marker and projects it onto every matching Timeline clip', async () => {
    const sourceMarker = {
      id: '00000000-0000-4000-8000-000000000120',
      time: 2,
      duration: 1,
      label: 'Source beat',
      color: '#F59E0B',
      kind: 'comment' as const,
      comment: 'Original source note',
    };
    const asset: MediaAsset = {
      id: 'asset-b',
      project_id: PROJECT.id,
      path: 'D:\\media\\source-b.mp4',
      name: 'Source B',
      kind: 'video',
      duration_seconds: 5,
      width: 1920,
      height: 1080,
      file_size: 1_024,
      has_audio: true,
      proxy_path: null,
      proxy_status: { status: 'not_requested' },
      waveform: null,
      metadata_status: { status: 'ready' },
      markers: [sourceMarker],
      created_at: PROJECT.updated_at,
    };
    const replaceMediaAssetMarkers = vi.fn((_id: string, markers: readonly typeof sourceMarker[]) => Promise.resolve({ ...asset, markers }));
    renderWorkspace({ assets: [asset], replaceMediaAssetMarkers });

    await openSourcePreview();
    const panel = await screen.findByRole('region', { name: '项目素材' });
    fireEvent.click(within(panel).getByRole('option', { name: '选择素材 B' }));
    const sourceMarkerButton = within(screen.getByRole('region', {name: '源预览'})).getByRole('button', { name: '片段标记 Source beat 00:02.000' });
    expect(sourceMarkerButton.title).toContain('Original source note');
    expect(screen.getAllByRole('button', { name: '片段标记 Source beat 00:02.000' })).toHaveLength(2);

    fireEvent.doubleClick(sourceMarkerButton);
    fireEvent.change(screen.getByRole('textbox', { name: '注释' }), { target: { value: 'Shared master-source note' } });
    fireEvent.click(screen.getByRole('button', { name: '保存片段标记' }));

    await waitFor(() => expect(replaceMediaAssetMarkers).toHaveBeenCalledWith('asset-b', [{
      ...sourceMarker,
      comment: 'Shared master-source note',
    }]));
  });

  it('generates, selects and cleans managed proxy media from the unified Project panel', async () => {
    const asset: MediaAsset = {
      id: 'asset-b',
      project_id: PROJECT.id,
      path: 'D:\\media\\source-b.mp4',
      name: 'Source B',
      kind: 'video',
      duration_seconds: 5,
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
    const generateMediaProxy = vi.fn(() => Promise.resolve({
      ...asset,
      proxy_path: 'D:\\proxies\\source-b.mp4',
      proxy_status: { status: 'ready' as const, generated_at: PROJECT.updated_at },
    }));
    const cleanupMediaProxies = vi.fn(() => Promise.resolve({
      removed_files: 1,
      freed_bytes: 1_024,
      failed_files: [],
      skipped_generating: 0,
    }));
    const applyProjectPatch = vi.fn();
    renderWorkspace({ assets: [asset], generateMediaProxy, cleanupMediaProxies, applyProjectPatch });

    await openSourcePreview();
    const panel = await screen.findByRole('region', { name: '项目素材' });
    fireEvent.click(within(panel).getByRole('option', { name: '选择素材 B' }));
    fireEvent.click(within(screen.getByRole('region', {name: '源预览'})).getByRole('button', { name: '生成代理 Source B' }));
    await waitFor(() => expect(generateMediaProxy).toHaveBeenCalledWith('asset-b'));

    fireEvent.pointerDown(within(panel).getByRole('button', {name: '更多素材操作'}), {button: 0, ctrlKey: false});
    fireEvent.click(screen.getByRole('menuitem', {name: '启用代理预览'}));
    await waitFor(() => expect(applyProjectPatch).toHaveBeenCalledWith(expect.objectContaining({
      operations: [{
        op: 'replace_settings',
        settings: { source_demo_ids: [], ripple_sequence_markers: false, use_media_proxies: true },
      }],
    })));

    fireEvent.pointerDown(within(panel).getByRole('button', { name: '更多素材操作' }), { button: 0, ctrlKey: false });
    fireEvent.click(screen.getByRole('menuitem', { name: '清理代理媒体' }));
    await waitFor(() => expect(cleanupMediaProxies).toHaveBeenCalledTimes(1));
  });

  it('automates selected Project media to Story in selection order with default transitions', async () => {
    const source = (id: string, name: string): MediaAsset => ({
      id,
      project_id: PROJECT.id,
      path: `D:\\media\\${id}.mp4`,
      name,
      kind: 'video',
      duration_seconds: 4,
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
    });
    const project: Project = {
      ...PROJECT,
      document: {
        ...PROJECT.document,
        duration_seconds: 0,
        tracks: PROJECT.document.tracks.map((track) => ({ ...track, clips: [] })),
      },
    };
    const applyProjectPatch = vi.fn();
    renderWorkspace({ project, assets: [source('first', 'First'), source('second', 'Second')], applyProjectPatch });

    const panel = await screen.findByRole('region', { name: '项目素材' });
    fireEvent.pointerDown(within(panel).getByRole('button', { name: '更多素材操作' }), { button: 0, ctrlKey: false });
    fireEvent.click(screen.getByRole('menuitem', { name: '批量组接到序列' }));
    const dialog = screen.getByRole('dialog', { name: '批量组接到序列' });
    fireEvent.click(within(dialog).getByRole('checkbox', { name: /First/u }));
    fireEvent.click(within(dialog).getByRole('checkbox', { name: /First/u }));
    fireEvent.change(within(dialog).getByRole('combobox', { name: '排序' }), { target: { value: 'selection' } });
    fireEvent.click(within(dialog).getByRole('checkbox', { name: '应用默认视频转场（重叠 0.5 秒）' }));
    fireEvent.click(within(dialog).getByRole('button', { name: '组接' }));

    await waitFor(() => expect(applyProjectPatch).toHaveBeenCalledWith(expect.objectContaining({
      operations: [expect.objectContaining({
        op: 'replace_track_clips',
        track_id: STORY_ID,
        clips: [
          expect.objectContaining({
            name: 'Second',
            placement: expect.objectContaining({ start: 0, duration: 3.5, source_in: 0.25, source_out: 3.75 }),
            transitions: expect.objectContaining({ video_out: expect.objectContaining({ duration_seconds: 0.25 }) }),
          }),
          expect.objectContaining({
            name: 'First',
            placement: expect.objectContaining({ start: 3.5, duration: 3.5, source_in: 0.25, source_out: 3.75 }),
            transitions: expect.objectContaining({ video_in: expect.objectContaining({ duration_seconds: 0.25 }) }),
          }),
        ],
      })],
    })));
    expect(applyProjectPatch).toHaveBeenCalledTimes(1);
  });

});
