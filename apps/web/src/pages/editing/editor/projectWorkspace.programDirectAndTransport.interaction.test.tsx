import { fireEvent, screen, waitFor } from '@testing-library/react';
import { describe, expect, it, vi } from 'vitest';

import type { Project } from '../../../shared/desktop/dto';
import { unavailableNativeShell } from '../../../data/nativeShell';
import { CLIP_A, RECORDED_PROJECT, STORY_ID, navigationProject } from './test/workspaceFixtures';
import { registerWorkspaceTestHooks, openDisplayCommands, renderWorkspace, runTimelineCommand, selectTimelineTool, stepTimelineSeconds } from './test/workspaceTestHarness';

vi.mock('flexlayout-react', async (importOriginal) => (await import('./test/flexlayoutMock')).createFlexLayoutMock(importOriginal));

registerWorkspaceTestHooks();

describe('unified project workspace — direct manipulation and transport', () => {
  it('directly moves the selected Program clip and commits the latest transform once', async () => {
    const project: Project = {
      ...RECORDED_PROJECT,
      document: {
        ...RECORDED_PROJECT.document,
        tracks: RECORDED_PROJECT.document.tracks.map((track) => track.id !== STORY_ID ? track : {
          ...track,
          clips: track.clips.map((candidate) => candidate.id !== CLIP_A ? candidate : {
            ...candidate,
            transform: { ...candidate.transform, y: 54 },
            keyframes: [{ id: 'x-0', time: 0, property: 'x', value: 96, interpolation: 'linear' as const, in_tangent: 0, out_tangent: 0  }],
          }),
        }),
      },
    };
    const applyProjectPatch = vi.fn();
    renderWorkspace({
      project,
      applyProjectPatch,
      shell: {
        ...unavailableNativeShell,
        available: true,
        mediaSrc: (path) => `vibe-cs-media://localhost${path.slice(4)}`,
      },
    });

    const overlay = await screen.findByRole('button', { name: '在节目画布中移动 A' });
    vi.spyOn(overlay.parentElement!, 'getBoundingClientRect').mockReturnValue({
      x: 0, y: 0, top: 0, right: 960, bottom: 540, left: 0, width: 960, height: 540, toJSON: () => ({}),
    });
    fireEvent.pointerDown(overlay, { pointerId: 101, button: 0, clientX: 100, clientY: 100 });
    fireEvent.pointerMove(overlay, { pointerId: 101, clientX: 196, clientY: 154 });
    await waitFor(() => expect(screen.getByLabelText<HTMLVideoElement>('A 视频预览').dataset.previewTransformX).toBe('288'));
    expect(applyProjectPatch).not.toHaveBeenCalled();
    fireEvent.pointerUp(overlay, { pointerId: 101, clientX: 196, clientY: 154 });

    await waitFor(() => expect(applyProjectPatch).toHaveBeenCalledTimes(1));
    expect(applyProjectPatch).toHaveBeenCalledWith(expect.objectContaining({
      operations: [expect.objectContaining({
        op: 'replace_clip',
        clip_id: CLIP_A,
        clip: expect.objectContaining({
          transform: expect.objectContaining({ x: 0, y: 162 }),
          keyframes: [expect.objectContaining({ id: 'x-0', time: 0, property: 'x', value: 288, interpolation: 'linear' as const, in_tangent: 0, out_tangent: 0  })],
        }),
      })],
    }));
  });

  it('scales and rotates the selected Program clip with dedicated handles', async () => {
    const scalePatch = vi.fn();
    const scaleRender = renderWorkspace({
      project: RECORDED_PROJECT,
      applyProjectPatch: scalePatch,
      shell: {
        ...unavailableNativeShell,
        available: true,
        mediaSrc: (path) => `vibe-cs-media://localhost${path.slice(4)}`,
      },
    });
    const stage = await screen.findByLabelText('节目画布');
    vi.spyOn(stage, 'getBoundingClientRect').mockReturnValue({
      x: 0, y: 0, top: 0, right: 960, bottom: 540, left: 0, width: 960, height: 540, toJSON: () => ({}),
    });
    const scale = screen.getByRole('slider', { name: '缩放节目画面 A' });
    fireEvent.pointerDown(scale, { pointerId: 102, button: 0, clientX: 900, clientY: 500 });
    fireEvent.pointerMove(scale, { pointerId: 102, clientX: 942, clientY: 526 });
    await waitFor(() => expect(Number(screen.getByLabelText<HTMLVideoElement>('A 视频预览').dataset.previewScaleX)).toBeGreaterThan(1.09));
    expect(scalePatch).not.toHaveBeenCalled();
    fireEvent.pointerUp(scale, { pointerId: 102, clientX: 942, clientY: 526 });
    await waitFor(() => expect(scalePatch).toHaveBeenCalledTimes(1));

    scaleRender.unmount();
    const rotationPatch = vi.fn();
    renderWorkspace({
      project: RECORDED_PROJECT,
      applyProjectPatch: rotationPatch,
      shell: {
        ...unavailableNativeShell,
        available: true,
        mediaSrc: (path) => `vibe-cs-media://localhost${path.slice(4)}`,
      },
    });
    const rotationStage = await screen.findByLabelText('节目画布');
    vi.spyOn(rotationStage, 'getBoundingClientRect').mockReturnValue({
      x: 0, y: 0, top: 0, right: 960, bottom: 540, left: 0, width: 960, height: 540, toJSON: () => ({}),
    });
    const rotation = screen.getByRole('slider', { name: '旋转节目画面 A' });
    fireEvent.pointerDown(rotation, { pointerId: 103, button: 0, clientX: 800, clientY: 270 });
    fireEvent.pointerMove(rotation, { pointerId: 103, clientX: 480, clientY: 500 });
    await waitFor(() => expect(Number(screen.getByLabelText<HTMLVideoElement>('A 视频预览').dataset.previewRotation)).toBeCloseTo(90));
    expect(rotationPatch).not.toHaveBeenCalled();
    fireEvent.pointerUp(rotation, { pointerId: 103, clientX: 480, clientY: 500 });
    await waitFor(() => expect(rotationPatch).toHaveBeenCalledTimes(1));
    expect(rotationPatch).toHaveBeenCalledWith(expect.objectContaining({
      operations: [expect.objectContaining({
        op: 'replace_clip',
        clip: expect.objectContaining({ transform: expect.objectContaining({ rotation: expect.closeTo(90, 5) }) }),
      })],
    }));
  });

  it('keeps a locked selected clip visible in Program without direct-manipulation controls', async () => {
    const lockedProject: Project = {
      ...RECORDED_PROJECT,
      document: {
        ...RECORDED_PROJECT.document,
        tracks: RECORDED_PROJECT.document.tracks.map((track) => track.id === STORY_ID
          ? { ...track, locked: true }
          : track),
      },
    };
    renderWorkspace({
      project: lockedProject,
      shell: {
        ...unavailableNativeShell,
        available: true,
        mediaSrc: (path) => `vibe-cs-media://localhost${path.slice(4)}`,
      },
    });

    expect(await screen.findByLabelText('A 视频预览')).toBeTruthy();
    expect(screen.queryByRole('button', { name: '在节目画布中移动 A' })).toBeNull();
    expect(screen.queryByRole('slider', { name: '缩放节目画面 A' })).toBeNull();
    expect(screen.queryByRole('slider', { name: '旋转节目画面 A' })).toBeNull();
  });

  it('uses one J/K/L transport with frame and edit-point navigation', async () => {
    renderWorkspace({
      project: RECORDED_PROJECT,
      shell: {
        ...unavailableNativeShell,
        available: true,
        mediaSrc: (path) => `vibe-cs-media://localhost${path.slice(4)}`,
      },
    });

    const preview = await screen.findByLabelText<HTMLVideoElement>('A 视频预览');
    const play = vi.fn(() => Promise.resolve());
    const pause = vi.fn();
    Object.defineProperties(preview, {
      readyState: { configurable: true, value: HTMLMediaElement.HAVE_ENOUGH_DATA },
      play: { configurable: true, value: play },
      pause: { configurable: true, value: pause },
    });
    fireEvent.loadedData(preview);

    const timeline = screen.getByRole('region', { name: '时间轴' });
    fireEvent.keyDown(timeline, { key: 'l' });
    fireEvent.keyDown(timeline, { key: 'l' });
    await waitFor(() => expect(screen.getByText('2.0x')).toBeTruthy());
    expect(preview.playbackRate).toBe(2);

    fireEvent.keyDown(timeline, { key: 'k' });
    expect(screen.getByText('暂停')).toBeTruthy();

    const playhead = screen.getByRole('slider', { name: '时间轴播放头' });
    fireEvent.keyDown(playhead, { key: 'ArrowDown' });
    expect(Number(playhead.getAttribute('aria-valuenow'))).toBe(5);
    fireEvent.keyDown(playhead, { key: 'ArrowDown' });
    expect(Number(playhead.getAttribute('aria-valuenow'))).toBe(10);
    expect(screen.getByRole('button', { name: 'J 反向播放' })).toBeTruthy();
    fireEvent.keyDown(playhead, { key: 'ArrowUp' });
    expect(Number(playhead.getAttribute('aria-valuenow'))).toBe(5);
    fireEvent.keyDown(playhead, { key: 'ArrowUp' });
    expect(Number(playhead.getAttribute('aria-valuenow'))).toBe(0);

    fireEvent.click(screen.getByRole('button', { name: '下一帧' }));
    expect(Number(playhead.getAttribute('aria-valuenow'))).toBeCloseTo(1 / 60);
    fireEvent.click(screen.getByRole('button', { name: '上一帧' }));
    expect(Number(playhead.getAttribute('aria-valuenow'))).toBe(0);

    stepTimelineSeconds(playhead, 1);
    fireEvent.keyDown(timeline, { key: 'j' });
    await waitFor(() => expect(screen.getByText('-1.0x')).toBeTruthy());
    fireEvent.keyDown(timeline, { key: 'k' });
  });

  it('pans and zooms with H/Z tools and exposes smooth-scroll mode', async () => {
    const clientWidth = vi.spyOn(HTMLElement.prototype, 'clientWidth', 'get').mockReturnValue(1_000);
    renderWorkspace({ project: RECORDED_PROJECT });
    const viewport = await screen.findByRole('region', { name: '时间轴内容' });
    Object.defineProperties(viewport, {
      clientHeight: { configurable: true, value: 300 },
      scrollHeight: { configurable: true, value: 600 },
    });
    vi.spyOn(viewport, 'getBoundingClientRect').mockReturnValue({
      x: 0, y: 0, top: 0, right: 1_000, bottom: 300, left: 0, width: 1_000, height: 300, toJSON: () => ({}),
    });
    const zoom = screen.getByRole<HTMLInputElement>('slider', { name: '时间轴缩放' });
    fireEvent.change(zoom, { target: { value: '2' } });
    const grid = screen.getByRole('group', { name: '时间轴轨道网格' });

    fireEvent.click(screen.getByRole('button', { name: '手形工具 (H)' }));
    viewport.scrollLeft = 100;
    fireEvent.pointerDown(grid, { pointerId: 501, button: 0, clientX: 600, clientY: 150 });
    fireEvent.pointerMove(grid, { pointerId: 501, clientX: 500, clientY: 120 });
    fireEvent.pointerUp(grid, { pointerId: 501, clientX: 500, clientY: 120 });
    expect(viewport.scrollLeft).toBeGreaterThan(100);

    fireEvent.click(screen.getByRole('button', { name: '缩放工具 (Z)' }));
    const before = Number(zoom.value);
    fireEvent.pointerDown(grid, { pointerId: 502, button: 0, clientX: 600, clientY: 150 });
    expect(Number(zoom.value)).toBeGreaterThan(before);

    openDisplayCommands();
    fireEvent.click(screen.getByRole('menuitem', { name: '播放头居中连续滚动' }));
    openDisplayCommands();
    expect(screen.getByRole('menuitem', { name: /播放头居中连续滚动/u }).textContent).toContain('✓');
    clientWidth.mockRestore();
  });

  it('shares one playhead between the Program seek bar and Timeline frame controls', async () => {
    const applyProjectPatch = vi.fn();
    renderWorkspace({ project: RECORDED_PROJECT, applyProjectPatch });
    const playhead = await screen.findByRole('slider', { name: '时间轴播放头' });
    const progress = screen.getByRole<HTMLInputElement>('slider', { name: '节目进度' });
    fireEvent.change(progress, { target: { value: '4.5' } });
    expect(Number(playhead.getAttribute('aria-valuenow'))).toBe(4.5);
    fireEvent.click(screen.getByRole('button', { name: '下一帧' }));
    expect(progress.valueAsNumber).toBeCloseTo(4.5 + 1 / RECORDED_PROJECT.document.fps);
    expect(applyProjectPatch).not.toHaveBeenCalled();
  });

  it('edits, switches and scrubs the playhead timecode', async () => {
    renderWorkspace({ project: RECORDED_PROJECT });
    const playhead = await screen.findByRole('slider', { name: '时间轴播放头' });
    const timecode = screen.getByRole('textbox', { name: '播放头时间码' });
    fireEvent.focus(timecode);
    fireEvent.change(timecode, { target: { value: '00:00:04:30' } });
    fireEvent.keyDown(timecode, { key: 'Enter' });
    expect(Number(playhead.getAttribute('aria-valuenow'))).toBe(4.5);

    fireEvent.click(screen.getByRole('button', { name: '切换时间显示模式' }));
    const frames = screen.getByRole('textbox', { name: '播放头帧计数' });
    expect((frames as HTMLInputElement).value).toBe('270');
    fireEvent.focus(frames);
    fireEvent.change(frames, { target: { value: '120' } });
    fireEvent.keyDown(frames, { key: 'Enter' });
    expect(Number(playhead.getAttribute('aria-valuenow'))).toBe(2);

    const scrub = screen.getByRole('slider', { name: '拖动播放头时间码' });
    fireEvent.pointerDown(scrub, { pointerId: 401, button: 0, clientX: 100 });
    fireEvent.pointerMove(scrub, { pointerId: 401, clientX: 140 });
    fireEvent.pointerUp(scrub, { pointerId: 401, clientX: 140 });
    expect(Number(playhead.getAttribute('aria-valuenow'))).toBeCloseTo(2 + 10 / 60);
  });


  it('keeps the Program readout in the Timeline time display mode', async () => {
    renderWorkspace({ project: RECORDED_PROJECT });
    const playhead = await screen.findByRole('slider', { name: '时间轴播放头' });
    const timecode = screen.getByRole('textbox', { name: '播放头时间码' });
    fireEvent.focus(timecode);
    fireEvent.change(timecode, { target: { value: '00:00:04:30' } });
    fireEvent.keyDown(timecode, { key: 'Enter' });
    expect(Number(playhead.getAttribute('aria-valuenow'))).toBe(4.5);

    const monitor = screen.getByRole('region', { name: '视频预览' });
    expect(monitor.textContent).toContain('00:00:04:30');
    expect(monitor.textContent).not.toContain('00:04.500');
    expect((timecode as HTMLInputElement).value).toBe('00:00:04:30');

    fireEvent.click(screen.getByRole('button', { name: '切换时间显示模式' }));
    expect(screen.getByRole<HTMLInputElement>('textbox', { name: '播放头帧计数' }).value).toBe('270');
    expect(monitor.textContent).toContain('270');
    expect(monitor.textContent).not.toContain('00:00:04:30');
  });
  it('navigates target-track edits by default and every track with Shift', async () => {
    renderWorkspace({ project: navigationProject() });

    const timeline = await screen.findByRole('region', { name: '时间轴' });
    const playhead = screen.getByRole('slider', { name: '时间轴播放头' });
    runTimelineCommand('下一个目标轨编辑点');
    expect(Number(playhead.getAttribute('aria-valuenow'))).toBe(5);
    runTimelineCommand('上一个目标轨编辑点');
    expect(Number(playhead.getAttribute('aria-valuenow'))).toBe(0);
    fireEvent.keyDown(playhead, { key: 'ArrowDown', shiftKey: true });
    expect(Number(playhead.getAttribute('aria-valuenow'))).toBe(2);
    fireEvent.keyDown(timeline, { key: ';', shiftKey: true });
    expect(Number(playhead.getAttribute('aria-valuenow'))).toBe(5);
    fireEvent.keyDown(timeline, { key: ';', shiftKey: true, ctrlKey: true });
    expect(Number(playhead.getAttribute('aria-valuenow'))).toBe(0);
  });

  it('matches the highest targeted Timeline frame to its source clip with F', async () => {
    renderWorkspace({ project: RECORDED_PROJECT });

    const timeline = await screen.findByRole('region', { name: '时间轴' });
    const playhead = screen.getByRole('slider', { name: '时间轴播放头' });
    const clipB = screen.getByRole('button', { name: /B 5\.0s · 已录制/u });
    stepTimelineSeconds(playhead, 6);
    fireEvent.keyDown(timeline, { key: 'f' });

    await waitFor(() => expect(clipB.getAttribute('aria-pressed')).toBe('true'));
    expect(screen.getByRole<HTMLInputElement>('slider', { name: '源素材播放头' }).value).toBe('2');
  }, 30_000);

  it('lets Space activate a focused Timeline button without also toggling transport', async () => {
    renderWorkspace();

    await screen.findByRole('region', {name: '时间轴'});
    selectTimelineTool('向前选择轨道工具 (A)');
    const trackSelect = screen.getByRole('button', { name: '向前选择轨道工具 (A)' });
    trackSelect.focus();
    fireEvent.keyDown(trackSelect, { key: ' ' });

    expect(screen.getByRole('button', { name: '播放时间轴' })).toBeTruthy();
    expect(screen.queryByRole('button', { name: 'K 暂停时间轴' })).toBeNull();
  });

  it('explains enabled and unavailable Timeline tools on hover or keyboard focus', async () => {
    renderWorkspace();

    const selection = await screen.findByRole('button', { name: '选择工具 (V)' });
    fireEvent.focus(selection);
    expect((await screen.findByRole('tooltip')).textContent).toContain('选择、移动和裁切时间轴片段');
    fireEvent.blur(selection);
    await waitFor(() => expect(screen.queryByRole('tooltip')).toBeNull());

    fireEvent.pointerDown(screen.getByRole('button', {name: '高级工具'}), {button: 0, ctrlKey: false});
    const slip = screen.getByRole('menuitem', {name: /滑移工具 \(Y\)/u});
    expect(slip.getAttribute('aria-disabled')).toBe('true');
    expect(slip.textContent).toContain('没有可滑移的未锁定媒体片段');
  });

  it('reveals paused navigation and page-scrolls playback while track heads stay sticky', async () => {
    const clientWidth = vi.spyOn(HTMLElement.prototype, 'clientWidth', 'get').mockReturnValue(1_000);
    renderWorkspace({
      project: RECORDED_PROJECT,
      shell: {
        ...unavailableNativeShell,
        available: true,
        mediaSrc: (path) => `vibe-cs-media://localhost${path.slice(4)}`,
      },
    });

    await screen.findByLabelText('A 视频预览');
    const viewport = screen.getByRole('region', { name: '时间轴内容' });
    viewport.style.setProperty('--w-track-head', '200px');
    const timelineZoom = screen.getByRole<HTMLInputElement>('slider', { name: '时间轴缩放' });
    fireEvent.change(timelineZoom, { target: { value: timelineZoom.max } });
    const playhead = screen.getByRole('slider', { name: '时间轴播放头' });
    fireEvent.keyDown(playhead, { key: 'ArrowDown' });
    fireEvent.keyDown(playhead, { key: 'ArrowDown' });
    expect(Number(playhead.getAttribute('aria-valuenow'))).toBe(10);
    await waitFor(() => expect(viewport.scrollLeft).toBeGreaterThan(0));

    viewport.scrollLeft = 0;
    fireEvent.scroll(viewport);
    expect(viewport.scrollLeft).toBe(0);

    fireEvent.click(screen.getByRole('button', { name: '播放时间轴' }));
    await waitFor(() => expect(viewport.scrollLeft).toBeGreaterThan(0));
    expect((screen.getByRole('group', { name: 'Story' }).firstElementChild as HTMLElement).className).toContain('sticky');
    const pause = screen.queryByRole('button', { name: 'K 暂停时间轴' });
    if (pause !== null) fireEvent.click(pause);
    clientWidth.mockRestore();
  });

  it('keeps the visible playhead anchored while zooming the Timeline', async () => {
    const clientWidth = vi.spyOn(HTMLElement.prototype, 'clientWidth', 'get').mockReturnValue(1_000);
    const applyProjectPatch = vi.fn();
    renderWorkspace({ project: RECORDED_PROJECT, applyProjectPatch });

    const viewport = await screen.findByRole('region', { name: '时间轴内容' });
    viewport.style.setProperty('--w-track-head', '200px');
    const playhead = screen.getByRole('slider', { name: '时间轴播放头' });
    fireEvent.keyDown(playhead, { key: 'ArrowDown' });
    expect(Number(playhead.getAttribute('aria-valuenow'))).toBe(5);
    expect(viewport.scrollLeft).toBe(0);

    const timelineZoom = screen.getByRole<HTMLInputElement>('slider', { name: '时间轴缩放' });
    fireEvent.change(timelineZoom, { target: { value: timelineZoom.max } });
    await waitFor(() => expect(viewport.scrollLeft).toBeGreaterThan(0));
    expect(playhead.parentElement?.style.left).toBe('500px');
    expect(applyProjectPatch).not.toHaveBeenCalled();
    clientWidth.mockRestore();
  });

});
