import { fireEvent, screen, waitFor, within } from '@testing-library/react';
import { describe, expect, it, vi } from 'vitest';

import type { Project, TimelineClip } from '../../../shared/desktop/dto';
import { unavailableNativeShell } from '../../../data/nativeShell';
import { CLIP_A, CLIP_B, PROJECT, RECORDED_PROJECT, STORY_ID, clip, targetedRangeProject } from './test/workspaceFixtures';
import { registerWorkspaceTestHooks, renderWorkspace, runMarkerCommand } from './test/workspaceTestHarness';

vi.mock('flexlayout-react', async (importOriginal) => (await import('./test/flexlayoutMock')).createFlexLayoutMock(importOriginal));

registerWorkspaceTestHooks();

describe('unified project workspace — viewport zoom and selection', () => {
  it('scrubs anywhere on the ruler and keeps the released frame over a queued move', async () => {
    const width = vi.spyOn(HTMLElement.prototype, 'clientWidth', 'get').mockReturnValue(1_000);
    const applyProjectPatch = vi.fn();
    renderWorkspace({ project: RECORDED_PROJECT, applyProjectPatch });
    const ruler = await screen.findByRole('group', { name: '时间轴标尺' });
    const viewport = screen.getByRole('region', { name: '时间轴内容' });
    viewport.style.setProperty('--w-track-head', '200px');
    const playhead = screen.getByRole('slider', { name: '时间轴播放头' });
    const pps = Number(screen.getByRole('slider', { name: '时间轴缩放' }).dataset.timelinePixelsPerSecond);
    const at = (seconds: number) => ({ pointerId: 5, button: 0, clientX: 200 + seconds * pps });
    vi.spyOn(ruler, 'hasPointerCapture').mockReturnValue(true);
    fireEvent.pointerDown(ruler, at(1));
    expect(Number(playhead.getAttribute('aria-valuenow'))).toBe(1);
    fireEvent.pointerMove(ruler, at(2));
    await waitFor(() => expect(Number(playhead.getAttribute('aria-valuenow'))).toBe(2));
    fireEvent.pointerMove(ruler, at(3));
    fireEvent.pointerUp(ruler, at(4));
    await new Promise(requestAnimationFrame);
    expect(Number(playhead.getAttribute('aria-valuenow'))).toBe(4);
    expect(applyProjectPatch).not.toHaveBeenCalled();
    width.mockRestore();
  });

  it('zooms at the pointer, scrolls overflowing tracks vertically and pans with Shift', async () => {
    const clientWidth = vi.spyOn(HTMLElement.prototype, 'clientWidth', 'get').mockReturnValue(1_000);
    renderWorkspace({ project: RECORDED_PROJECT });

    const viewport = await screen.findByRole('region', { name: '时间轴内容' });
    viewport.style.setProperty('--w-track-head', '200px');
    Object.defineProperties(viewport, {
      clientHeight: { configurable: true, value: 300 },
      scrollHeight: { configurable: true, value: 700 },
    });
    vi.spyOn(viewport, 'getBoundingClientRect').mockReturnValue({
      x: 0, y: 0, top: 0, right: 1_000, bottom: 300, left: 0, width: 1_000, height: 300, toJSON: () => ({}),
    });
    const zoom = screen.getByRole<HTMLInputElement>('slider', { name: '时间轴缩放' });
    const beforePixelsPerSecond = Number(zoom.dataset.timelinePixelsPerSecond);
    const anchorViewportPx = 400;
    const anchorTime = anchorViewportPx / beforePixelsPerSecond;

    fireEvent.wheel(viewport, { ctrlKey: true, clientX: 600, deltaY: -120, deltaMode: WheelEvent.DOM_DELTA_PIXEL });

    await waitFor(() => expect(Number(zoom.dataset.timelinePixelsPerSecond)).toBeGreaterThan(beforePixelsPerSecond));
    const afterPixelsPerSecond = Number(zoom.dataset.timelinePixelsPerSecond);
    expect(anchorTime * afterPixelsPerSecond - viewport.scrollLeft).toBeCloseTo(anchorViewportPx, 4);

    const zoomedScrollLeft = viewport.scrollLeft;
    fireEvent.wheel(viewport, { shiftKey: true, deltaY: 120, deltaMode: WheelEvent.DOM_DELTA_PIXEL });
    expect(viewport.scrollLeft).toBeGreaterThan(zoomedScrollLeft);

    const horizontalPosition = viewport.scrollLeft;
    fireEvent.wheel(viewport, { deltaY: 80, deltaMode: WheelEvent.DOM_DELTA_PIXEL });
    expect(viewport.scrollLeft).toBe(horizontalPosition);
    expect(viewport.scrollTop).toBe(80);
    clientWidth.mockRestore();
  });

  it('consumes wheel at the vertical boundary without falling through to horizontal scrolling', async () => {
    const clientWidth = vi.spyOn(HTMLElement.prototype, 'clientWidth', 'get').mockReturnValue(1_000);
    renderWorkspace({ project: RECORDED_PROJECT });

    const viewport = await screen.findByRole('region', { name: '时间轴内容' });
    viewport.style.setProperty('--w-track-head', '200px');
    let verticalPosition = 400;
    Object.defineProperties(viewport, {
      clientHeight: { configurable: true, value: 300 },
      scrollHeight: { configurable: true, value: 700 },
      scrollTop: {
        configurable: true,
        get: () => verticalPosition,
        set: (value: number) => { verticalPosition = Math.min(400, Math.max(0, value)); },
      },
    });
    const zoom = screen.getByRole<HTMLInputElement>('slider', { name: '时间轴缩放' });
    fireEvent.change(zoom, { target: { value: zoom.max } });
    viewport.scrollLeft = 120;
    fireEvent.scroll(viewport);

    const wheel = new WheelEvent('wheel', {
      bubbles: true,
      cancelable: true,
      deltaY: 80,
      deltaMode: WheelEvent.DOM_DELTA_PIXEL,
    });
    const dispatched = screen.getByLabelText('时间轴标尺').dispatchEvent(wheel);

    expect(dispatched).toBe(false);
    expect(wheel.defaultPrevented).toBe(true);
    expect(viewport.scrollTop).toBe(400);
    expect(viewport.scrollLeft).toBe(120);
    clientWidth.mockRestore();
  });

  it('uses the Windows horizontal wheel mode while hovering the Timeline ruler', async () => {
    const clientWidth = vi.spyOn(HTMLElement.prototype, 'clientWidth', 'get').mockReturnValue(1_000);
    renderWorkspace({ project: RECORDED_PROJECT });

    const viewport = await screen.findByRole('region', { name: '时间轴内容' });
    viewport.style.setProperty('--w-track-head', '200px');
    const zoom = screen.getByRole<HTMLInputElement>('slider', { name: '时间轴缩放' });
    fireEvent.change(zoom, { target: { value: zoom.max } });
    const ruler = screen.getByLabelText('时间轴标尺');
    fireEvent.wheel(ruler, { deltaY: 120, deltaMode: WheelEvent.DOM_DELTA_PIXEL });

    expect(viewport.scrollLeft).toBe(120);
    clientWidth.mockRestore();
  });

  it('supports Premiere page navigation and fit shortcuts without editing the project', async () => {
    const clientWidth = vi.spyOn(HTMLElement.prototype, 'clientWidth', 'get').mockReturnValue(1_000);
    const applyProjectPatch = vi.fn();
    renderWorkspace({ project: RECORDED_PROJECT, applyProjectPatch });

    const timeline = await screen.findByRole('region', { name: '时间轴' });
    const viewport = screen.getByRole('region', { name: '时间轴内容' });
    viewport.style.setProperty('--w-track-head', '200px');
    const zoom = screen.getByRole<HTMLInputElement>('slider', { name: '时间轴缩放' });
    fireEvent.change(zoom, { target: { value: zoom.max } });
    await waitFor(() => expect(Number(zoom.value)).toBeCloseTo(Number(zoom.max)));

    fireEvent.keyDown(timeline, { key: 'PageDown' });
    expect(viewport.scrollLeft).toBe(800);
    fireEvent.keyDown(timeline, { key: 'PageUp' });
    expect(viewport.scrollLeft).toBe(0);
    fireEvent.keyDown(timeline, { key: '\\' });
    await waitFor(() => expect(Number(zoom.value)).toBe(0));
    expect(viewport.scrollLeft).toBe(0);
    expect(applyProjectPatch).not.toHaveBeenCalled();
    clientWidth.mockRestore();
  });

  it('pans and resizes the visible range from the Premiere-style zoom navigator', async () => {
    const clientWidth = vi.spyOn(HTMLElement.prototype, 'clientWidth', 'get').mockReturnValue(1_000);
    renderWorkspace({ project: RECORDED_PROJECT });

    const viewport = await screen.findByRole('region', { name: '时间轴内容' });
    viewport.style.setProperty('--w-track-head', '200px');
    const zoom = screen.getByRole<HTMLInputElement>('slider', { name: '时间轴缩放' });
    fireEvent.change(zoom, { target: { value: zoom.max } });
    const navigator = screen.getByRole('scrollbar', { name: '时间轴可视范围' });
    vi.spyOn(navigator, 'getBoundingClientRect').mockReturnValue({
      x: 0, y: 0, top: 0, right: 112, bottom: 12, left: 0, width: 112, height: 12, toJSON: () => ({}),
    });
    const thumb = navigator.firstElementChild as HTMLElement;
    fireEvent.pointerDown(thumb, { pointerId: 91, button: 0, clientX: 10 });
    fireEvent.pointerMove(navigator, { pointerId: 91, clientX: 45 });
    expect(viewport.scrollLeft).toBeGreaterThan(0);
    fireEvent.pointerUp(navigator, { pointerId: 91, clientX: 45 });

    const beforeResize = Number(zoom.value);
    const endHandle = screen.getByRole('separator', { name: '调整时间轴可视范围终点' });
    fireEvent.pointerDown(endHandle, { pointerId: 92, button: 0, clientX: 45 });
    fireEvent.pointerMove(navigator, { pointerId: 92, clientX: 75 });
    await waitFor(() => expect(Number(zoom.value)).toBeLessThan(beforeResize));
    fireEvent.pointerUp(navigator, { pointerId: 92, clientX: 75 });

    const beforeWheel = Number(zoom.value);
    fireEvent.wheel(navigator, { deltaY: -120, deltaMode: WheelEvent.DOM_DELTA_PIXEL });
    await waitFor(() => expect(Number(zoom.value)).toBeGreaterThan(beforeWheel));
    clientWidth.mockRestore();
  });

  it('keeps a short selected clip identifiable and focuses it without editing or seeking the Timeline', async () => {
    const clientWidth = vi.spyOn(HTMLElement.prototype, 'clientWidth', 'get').mockReturnValue(600);
    const applyProjectPatch = vi.fn();
    const shortClips = Array.from({ length: 30 }, (_, index): TimelineClip => ({
      ...clip(`80000000-0000-4000-8000-${String(index).padStart(12, '0')}`, `Moment ${index + 1}`),
      placement: {
        ...clip(CLIP_A, '').placement,
        start: index * 6,
        duration: 6,
        source_in: 12,
        source_out: 18,
      },
    }));
    renderWorkspace({
      applyProjectPatch,
      project: {
        ...PROJECT,
        document: {
          ...PROJECT.document,
          duration_seconds: 180,
          tracks: [{ ...PROJECT.document.tracks[0]!, clips: shortClips }],
        },
      },
    });

    const viewport = await screen.findByRole('region', { name: '时间轴内容' });
    const storyRow = screen.getByRole('group', { name: 'Story' });
    const zoom = screen.getByRole<HTMLInputElement>('slider', { name: '时间轴缩放' });
    const firstSelection = within(storyRow).getByRole('button', { name: 'Moment 15 6.0s · 未录制' });
    expect(Number.parseFloat(firstSelection.style.width)).toBeCloseTo(20);
    fireEvent.click(firstSelection);

    const context = screen.getByRole('status', { name: '所选片段信息' });
    expect(within(context).getByText('Moment 15')).toBeTruthy();
    expect(Number.parseFloat(firstSelection.style.left)).toBeCloseTo(280);
    fireEvent.click(within(context).getByRole('button', {name: '查看片段详情 Moment 15'}));
    const inspector = screen.getByRole('region', {name: '片段属性'});
    expect(within(inspector).getByRole<HTMLInputElement>('textbox', {name: '源入点'}).value).toBe('00:00:12:00');
    expect(within(inspector).getByRole<HTMLInputElement>('textbox', {name: '源出点'}).value).toBe('00:00:18:00');
    const playhead = screen.getByRole('slider', { name: '时间轴播放头' });
    const selectedTime = playhead.getAttribute('aria-valuenow');

    fireEvent.click(within(context).getByRole('button', { name: '缩放至所选片段' }));
    await waitFor(() => expect(Number(zoom.value)).toBeGreaterThan(0));
    expect(Number.parseFloat(firstSelection.style.left) - viewport.scrollLeft).toBeCloseTo(60);
    expect(Number.parseFloat(firstSelection.style.width)).toBeCloseTo(480);
    expect(playhead.getAttribute('aria-valuenow')).toBe(selectedTime);

    const nextSelection = within(storyRow).getByRole('button', { name: 'Moment 21 6.0s · 未录制' });
    fireEvent.click(nextSelection);
    const nextTime = playhead.getAttribute('aria-valuenow');
    const detailZoom = zoom.value;
    fireEvent.click(screen.getByRole('button', { name: '缩放至所选片段' }));
    expect(zoom.value).toBe(detailZoom);
    expect(Number.parseFloat(nextSelection.style.left) - viewport.scrollLeft).toBeCloseTo(60);
    expect(playhead.getAttribute('aria-valuenow')).toBe(nextTime);

    fireEvent.click(firstSelection, { ctrlKey: true });
    expect(context.textContent).toContain('已选 2 个');
    const multiSelectionTime = playhead.getAttribute('aria-valuenow');
    fireEvent.click(screen.getByRole('button', { name: '缩放至所选片段' }));
    expect(Number.parseFloat(firstSelection.style.left) - viewport.scrollLeft).toBeGreaterThanOrEqual(0);
    expect(Number.parseFloat(nextSelection.style.left) + Number.parseFloat(nextSelection.style.width) - viewport.scrollLeft).toBeLessThanOrEqual(600);
    expect(playhead.getAttribute('aria-valuenow')).toBe(multiSelectionTime);

    fireEvent.click(screen.getByRole('button', { name: '适应' }));
    expect(Number(zoom.value)).toBe(0);
    expect(viewport.scrollLeft).toBe(0);
    expect(Number.parseFloat(firstSelection.style.width)).toBeCloseTo(20);
    expect(context.textContent).toContain('Moment 15');
    expect(Number.parseFloat(firstSelection.style.left)).toBeCloseTo(280);
    expect(playhead.getAttribute('aria-valuenow')).toBe(multiSelectionTime);
    expect(applyProjectPatch).not.toHaveBeenCalled();
    clientWidth.mockRestore();
  });

  it('reaches the design-system frame-level zoom on a three-minute Timeline', async () => {
    const clientWidth = vi.spyOn(HTMLElement.prototype, 'clientWidth', 'get').mockReturnValue(1_000);
    const applyProjectPatch = vi.fn();
    const longClip = {
      ...clip(CLIP_A, 'Long take'),
      placement: {
        ...clip(CLIP_A, 'Long take').placement,
        duration: 180,
        source_out: 180,
      },
    };
    const longProject: Project = {
      ...PROJECT,
      document: {
        ...PROJECT.document,
        duration_seconds: 180,
        tracks: PROJECT.document.tracks.map((track) => track.id === STORY_ID
          ? { ...track, clips: [longClip] }
          : track),
      },
    };
    renderWorkspace({ project: longProject, applyProjectPatch });

    const zoom = await screen.findByRole<HTMLInputElement>('slider', { name: '时间轴缩放' });
    expect(zoom.step).toBe('any');
    fireEvent.change(zoom, { target: { value: zoom.max } });
    const timelineClip = document.querySelector<HTMLElement>(`[data-timeline-clip-id="${CLIP_A}"]`);
    await waitFor(() => expect(Number.parseFloat(timelineClip?.style.width ?? '0')).toBeCloseTo(138_240));
    expect(zoom.getAttribute('aria-valuetext')).toContain('12.80');
    expect(applyProjectPatch).not.toHaveBeenCalled();
    clientWidth.mockRestore();
  });

  it('frame-snaps edits made from a continuous playback position', async () => {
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

    const preview = await screen.findByLabelText<HTMLVideoElement>('A 视频预览');
    Object.defineProperties(preview, {
      readyState: { configurable: true, value: HTMLMediaElement.HAVE_ENOUGH_DATA },
      currentTime: { configurable: true, writable: true, value: 1.007 },
      play: { configurable: true, value: vi.fn(() => Promise.resolve()) },
      pause: { configurable: true, value: vi.fn() },
    });
    fireEvent.loadedData(preview);
    fireEvent.click(screen.getByRole('button', { name: '播放时间轴' }));
    preview.currentTime = 1.007;
    fireEvent.timeUpdate(preview);
    runMarkerCommand('在播放头添加标记');

    await waitFor(() => expect(applyProjectPatch).toHaveBeenCalledWith(expect.objectContaining({
      operations: [{
        op: 'replace_markers',
        markers: [expect.objectContaining({ time: 1 })],
      }],
    })));
  });

  it('shows the whole editing document without mode-switch chrome', async () => {
    const applyProjectPatch = vi.fn();
    renderWorkspace({ applyProjectPatch });

    expect(await screen.findByRole('group', { name: 'Story' })).toBeTruthy();
    expect(screen.getByRole('group', { name: 'Music' })).toBeTruthy();
    expect(screen.queryByRole('radio', { name: '快速剪辑' })).toBeNull();
    expect(screen.queryByRole('radio', { name: '多轨精剪' })).toBeNull();
    expect(screen.queryByRole('button', { name: '录制缺失片段' })).toBeNull();
    expect(screen.getByRole('button', { name: '导出成片' })).toBeTruthy();
    expect(screen.getByRole('button', { name: 'Agent' })).toBeTruthy();
    // Studio preset: Agent is a left-column tab next to Project media.
    expect(screen.queryByRole('complementary', {name: 'Agent 面板'})).not.toBeNull();
    expect(screen.queryByRole('button', { name: '阻塞显示' })).toBeNull();
    expect(screen.queryByRole('button', { name: '时间轴设置' })).toBeNull();
    expect(screen.queryByRole('button', { name: '网格视图' })).toBeNull();
    expect(screen.queryByRole('button', { name: '列表视图' })).toBeNull();
    const trackGrid = screen.getByRole('group', { name: '时间轴轨道网格' });
    expect(screen.queryByRole('group', { name: '标记' })).toBeNull();
    expect(trackGrid.style.gridTemplateRows).toBe('60px 48px 48px 28px');
    expect(screen.getByRole('region', { name: '时间轴内容' }).className).toContain('overflow-y-auto');
    expect(applyProjectPatch).not.toHaveBeenCalled();
  });

  it('collapses and pointer-resizes independent timeline rows', async () => {
    renderWorkspace();

    const grid = await screen.findByRole('group', { name: '时间轴轨道网格' });
    fireEvent.click(screen.getByRole('button', { name: '折叠轨道 Music' }));
    await waitFor(() => expect(grid.style.gridTemplateRows).toBe('60px 48px 32px 28px'));
    fireEvent.click(screen.getByRole('button', { name: '展开轨道 Music' }));

    const resize = screen.getByRole('separator', { name: '调整轨道高度 Music' });
    fireEvent.pointerDown(resize, { pointerId: 51, button: 0, clientY: 100 });
    fireEvent.pointerMove(resize, { pointerId: 51, clientY: 140 });
    fireEvent.pointerUp(resize, { pointerId: 51, clientY: 140 });
    await waitFor(() => {
      expect(resize.getAttribute('aria-valuenow')).toBe('88');
      expect(grid.style.gridTemplateRows).toBe('60px 48px 88px 28px');
    });
  });

  it('uses Shift range selection and target-track select-all without moving clips', async () => {
    renderWorkspace({ project: targetedRangeProject() });

    const clipA = await screen.findByRole('button', { name: /A 5\.0s · 未录制/u });
    const clipB = screen.getByRole('button', { name: /B 5\.0s · 已录制/u });
    fireEvent.pointerDown(clipB, { pointerId: 52, button: 0, shiftKey: true, clientX: 400 });
    await waitFor(() => {
      expect(clipA.getAttribute('aria-pressed')).toBe('true');
      expect(clipB.getAttribute('aria-pressed')).toBe('true');
    });
    expect(clipB.hasPointerCapture(52)).toBe(false);

    fireEvent.pointerDown(clipA, { pointerId: 53, button: 0, clientX: 200 });
    fireEvent.pointerUp(clipA, { pointerId: 53, clientX: 200 });
    fireEvent.click(screen.getByRole('button', { name: '设为目标轨道 Music' }));
    fireEvent.keyDown(screen.getByRole('region', { name: '时间轴' }), { key: 'a', ctrlKey: true });
    const audio = screen.getByRole('button', { name: /Range audio 10\.0s · 已录制/u });
    await waitFor(() => {
      expect(clipA.getAttribute('aria-pressed')).toBe('true');
      expect(clipB.getAttribute('aria-pressed')).toBe('true');
      expect(audio.getAttribute('aria-pressed')).toBe('true');
    });
  });

  it('clears the Timeline selection with the Premiere Ctrl+Shift+A shortcut', async () => {
    renderWorkspace();

    const timeline = await screen.findByRole('region', { name: '时间轴' });
    const clipA = screen.getByRole('button', { name: /A 5\.0s · 未录制/u });
    expect(clipA.getAttribute('aria-pressed')).toBe('true');
    fireEvent.keyDown(timeline, { key: 'a', ctrlKey: true, shiftKey: true });
    expect(clipA.getAttribute('aria-pressed')).toBe('false');
  });

  it('toggles selected clip output with the Premiere Shift+E shortcut', async () => {
    const applyProjectPatch = vi.fn();
    renderWorkspace({ applyProjectPatch });

    const timeline = await screen.findByRole('region', { name: '时间轴' });
    fireEvent.keyDown(timeline, { key: 'e', shiftKey: true });

    await waitFor(() => expect(applyProjectPatch).toHaveBeenCalledWith(expect.objectContaining({
      operations: [expect.objectContaining({
        op: 'replace_track_clips',
        track_id: STORY_ID,
        clips: [
          expect.objectContaining({ id: CLIP_A, placement: expect.objectContaining({ enabled: false }) }),
          expect.objectContaining({ id: CLIP_B, placement: expect.objectContaining({ enabled: true }) }),
        ],
      })],
    })));
  });

  it('uses Track Select Forward for one track and Shift-click for all tracks', async () => {
    const clientWidth = vi.spyOn(HTMLElement.prototype, 'clientWidth', 'get').mockReturnValue(1_000);
    renderWorkspace({ project: targetedRangeProject() });

    const timeline = await screen.findByRole('region', { name: '时间轴' });
    fireEvent.keyDown(timeline, { key: 'a' });
    expect(screen.getByRole('button', { name: '向前选择轨道工具 (A)' }).getAttribute('aria-pressed')).toBe('true');
    const clipA = screen.getByRole('button', { name: /A 5\.0s · 未录制/u });
    const clipB = screen.getByRole('button', { name: /B 5\.0s · 已录制/u });
    const audio = screen.getByRole('button', { name: /Range audio 10\.0s · 已录制/u });
    vi.spyOn(clipB, 'getBoundingClientRect').mockReturnValue({
      x: 0, y: 0, top: 0, right: 500, bottom: 84, left: 0, width: 500, height: 84, toJSON: () => ({}),
    });
    fireEvent.pointerDown(clipB, { pointerId: 122, button: 0, clientX: 200 });
    await waitFor(() => {
      expect(clipA.getAttribute('aria-pressed')).toBe('false');
      expect(clipB.getAttribute('aria-pressed')).toBe('true');
      expect(audio.getAttribute('aria-pressed')).toBe('false');
    });

    fireEvent.pointerDown(clipB, { pointerId: 123, button: 0, clientX: 200, shiftKey: true });
    await waitFor(() => {
      expect(clipB.getAttribute('aria-pressed')).toBe('true');
      expect(audio.getAttribute('aria-pressed')).toBe('true');
    });
    clientWidth.mockRestore();
  });

  it('uses Track Select Backward to select the clicked clip and earlier clips', async () => {
    const clientWidth = vi.spyOn(HTMLElement.prototype, 'clientWidth', 'get').mockReturnValue(1_000);
    renderWorkspace();

    const timeline = await screen.findByRole('region', { name: '时间轴' });
    fireEvent.keyDown(timeline, { key: 'A', shiftKey: true });
    expect(screen.getByRole('button', { name: '向后选择轨道工具 (Shift+A)' }).getAttribute('aria-pressed')).toBe('true');
    const clipA = screen.getByRole('button', { name: /A 5\.0s · 未录制/u });
    const clipB = screen.getByRole('button', { name: /B 5\.0s · 已录制/u });
    vi.spyOn(clipB, 'getBoundingClientRect').mockReturnValue({
      x: 0, y: 0, top: 0, right: 500, bottom: 84, left: 0, width: 500, height: 84, toJSON: () => ({}),
    });
    fireEvent.pointerDown(clipB, { pointerId: 124, button: 0, clientX: 200 });
    await waitFor(() => {
      expect(clipA.getAttribute('aria-pressed')).toBe('true');
      expect(clipB.getAttribute('aria-pressed')).toBe('true');
    });
    clientWidth.mockRestore();
  });

});
