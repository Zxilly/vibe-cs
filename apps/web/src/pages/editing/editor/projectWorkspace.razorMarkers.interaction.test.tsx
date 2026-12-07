import { fireEvent, screen, waitFor, within } from '@testing-library/react';
import { describe, expect, it, vi } from 'vitest';

import type { Project, ProjectPatch } from '../../../shared/desktop/dto';
import { CLIP_B, PROJECT, RECORDED_PROJECT, STORY_ID, razorLinkedProject } from './test/workspaceFixtures';
import { registerWorkspaceTestHooks, renderWorkspace, runMarkerCommand, selectTimelineTool, showAdvancedTimeline } from './test/workspaceTestHarness';

vi.mock('flexlayout-react', async (importOriginal) => (await import('./test/flexlayoutMock')).createFlexLayoutMock(importOriginal));

registerWorkspaceTestHooks();

describe('unified project workspace — razor and markers', () => {
  it('uses the Razor tool to cut linked AV into independent left and right groups', async () => {
    const clientWidth = vi.spyOn(HTMLElement.prototype, 'clientWidth', 'get').mockReturnValue(1_000);
    const applyProjectPatch = vi.fn();
    renderWorkspace({ project: razorLinkedProject(), applyProjectPatch });

    fireEvent.keyDown(await screen.findByRole('region', { name: '时间轴' }), { key: 'c' });
    expect(screen.getByRole('button', { name: '剃刀工具 (C)' }).getAttribute('aria-pressed')).toBe('true');
    const storyClip = screen.getByRole('button', { name: /A 5\.0s · 未录制/u });
    vi.spyOn(storyClip, 'getBoundingClientRect').mockReturnValue({
      x: 0, y: 0, top: 0, right: 500, bottom: 84, left: 0, width: 500, height: 84, toJSON: () => ({}),
    });
    expect(storyClip.className).toContain('cursor-crosshair');
    expect(storyClip.getAttribute('aria-disabled')).toBe('false');
    fireEvent.pointerDown(storyClip, { pointerId: 120, button: 0, clientX: 200 });

    await waitFor(() => expect(applyProjectPatch).toHaveBeenCalledTimes(1));
    const operations = applyProjectPatch.mock.calls[0]?.[0].operations as ProjectPatch['operations'];
    expect(operations).toHaveLength(2);
    const storyOperation = operations.find((operation) => operation.op === 'replace_track_clips' && operation.track_id === STORY_ID);
    const audioOperation = operations.find((operation) => operation.op === 'replace_track_clips' && operation.track_id === '00000000-0000-4000-8000-000000000013');
    if (storyOperation?.op !== 'replace_track_clips' || audioOperation?.op !== 'replace_track_clips') {
      throw new Error('expected linked Razor track replacements');
    }
    expect(storyOperation.clips[0]?.link_group_id).toBe('00000000-0000-4000-8000-000000000093');
    expect(audioOperation.clips[0]?.link_group_id).toBe('00000000-0000-4000-8000-000000000093');
    expect(storyOperation.clips[1]?.link_group_id).toBeTruthy();
    expect(audioOperation.clips[1]?.link_group_id).toBe(storyOperation.clips[1]?.link_group_id);
    expect(storyOperation.clips[1]?.link_group_id).not.toBe(storyOperation.clips[0]?.link_group_id);
    clientWidth.mockRestore();
  });

  it('Alt-Razor cuts only the clicked channel of a linked pair', async () => {
    const clientWidth = vi.spyOn(HTMLElement.prototype, 'clientWidth', 'get').mockReturnValue(1_000);
    const applyProjectPatch = vi.fn();
    renderWorkspace({ project: razorLinkedProject(), applyProjectPatch });

    await screen.findByRole('region', {name: '时间轴'});
    selectTimelineTool('剃刀工具 (C)');
    const storyClip = screen.getByRole('button', { name: /A 5\.0s · 未录制/u });
    vi.spyOn(storyClip, 'getBoundingClientRect').mockReturnValue({
      x: 0, y: 0, top: 0, right: 500, bottom: 84, left: 0, width: 500, height: 84, toJSON: () => ({}),
    });
    expect(storyClip.className).toContain('cursor-crosshair');
    expect(storyClip.getAttribute('aria-disabled')).toBe('false');
    fireEvent.pointerDown(storyClip, { pointerId: 121, button: 0, clientX: 300, altKey: true });

    await waitFor(() => expect(applyProjectPatch).toHaveBeenCalledTimes(1));
    expect(applyProjectPatch.mock.calls[0]?.[0].operations).toEqual([
      expect.objectContaining({
        op: 'replace_track_clips',
        track_id: STORY_ID,
        clips: [
          expect.objectContaining({ link_group_id: '00000000-0000-4000-8000-000000000093' }),
          expect.objectContaining({ link_group_id: null }),
          expect.objectContaining({ id: CLIP_B }),
        ],
      }),
    ]);
    clientWidth.mockRestore();
  });

  it('adds a canonical marker at the playhead', async () => {
    const applyProjectPatch = vi.fn();
    renderWorkspace({ applyProjectPatch });

    await screen.findByRole('region', {name: '时间轴'});
    showAdvancedTimeline();
    runMarkerCommand('在播放头添加标记');

    await waitFor(() => expect(applyProjectPatch).toHaveBeenCalledWith(expect.objectContaining({
      operations: [{
        op: 'replace_markers',
        markers: [expect.objectContaining({
          time: 0,
          duration: 0,
          label: '标记 1',
          color: '#2F6FED',
          kind: 'comment',
          comment: '',
        })],
      }],
    })));
  });

  it('edits and deletes an existing timeline marker', async () => {
    const marker = { id: '00000000-0000-4000-8000-000000000018', time: 8, duration: 0, label: 'ACE', color: '#2F6FED', kind: 'comment' as const, comment: '' };
    const project: Project = {
      ...PROJECT,
      document: { ...PROJECT.document, markers: [marker] },
    };
    const editPatch = vi.fn();
    const rendered = renderWorkspace({ project, applyProjectPatch: editPatch });

    const markerButton = await screen.findByRole('button', { name: '标记 ACE 00:08.000' });
    fireEvent.doubleClick(markerButton);
    const markerDrawer = screen.getByRole('dialog', { name: '编辑标记' });
    fireEvent.change(within(markerDrawer).getByRole('textbox', { name: '名称' }), { target: { value: 'ACE revised' } });
    fireEvent.change(within(markerDrawer).getByRole('spinbutton', { name: '时间' }), { target: { value: '7' } });
    fireEvent.change(within(markerDrawer).getByRole('combobox', { name: '类型' }), { target: { value: 'segmentation' } });
    fireEvent.change(within(markerDrawer).getByRole('spinbutton', { name: '持续时间' }), { target: { value: '2' } });
    fireEvent.change(within(markerDrawer).getByRole('textbox', { name: '注释' }), { target: { value: 'Round-deciding retake' } });
    fireEvent.click(within(markerDrawer).getByRole('button', { name: '保存标记' }));

    await waitFor(() => expect(editPatch).toHaveBeenCalledWith(expect.objectContaining({
      operations: [{
        op: 'replace_markers',
        markers: [{
          ...marker,
          time: 7,
          duration: 2,
          label: 'ACE revised',
          kind: 'segmentation',
          comment: 'Round-deciding retake',
        }],
      }],
    })));

    rendered.unmount();
    const deletePatch = vi.fn();
    renderWorkspace({ project, applyProjectPatch: deletePatch });
    fireEvent.doubleClick(await screen.findByRole('button', { name: '标记 ACE 00:08.000' }));
    fireEvent.click(screen.getByRole('button', { name: '删除标记' }));
    await waitFor(() => expect(deletePatch).toHaveBeenCalledWith(expect.objectContaining({
      operations: [{ op: 'replace_markers', markers: [] }],
    })));
  });

  it('renders duration markers as ranges and exposes their typed comment on hover', async () => {
    const marker = {
      id: '00000000-0000-4000-8000-000000000108',
      time: 2,
      duration: 3,
      label: 'Retake window',
      color: '#10B981',
      kind: 'segmentation' as const,
      comment: 'Preserve the setup and payoff.',
    };
    renderWorkspace({ project: { ...PROJECT, document: { ...PROJECT.document, markers: [marker] } } });

    const range = await screen.findByRole('button', { name: '标记 Retake window 00:02.000' });
    expect(range.style.width).not.toBe('');
    expect(range.title).toContain('分段 · Retake window · 00:02.000 · 持续 00:03.000');
    expect(range.title).toContain('Preserve the setup and payoff.');
  });

  it('drags a sequence marker with one frame-snapped Human Edit', async () => {
    const marker = { id: '00000000-0000-4000-8000-000000000018', time: 8, duration: 0, label: 'ACE', color: '#2F6FED', kind: 'comment' as const, comment: '' };
    const project: Project = {
      ...PROJECT,
      document: { ...PROJECT.document, markers: [marker] },
    };
    const applyProjectPatch = vi.fn();
    renderWorkspace({ project, applyProjectPatch });

    const markerButton = await screen.findByRole('button', { name: '标记 ACE 00:08.000' });
    fireEvent.pointerDown(markerButton, { pointerId: 71, button: 0, clientX: 100 });
    fireEvent.pointerMove(markerButton, { pointerId: 71, clientX: 124 });
    fireEvent.pointerUp(markerButton, { pointerId: 71, clientX: 124 });

    await waitFor(() => expect(applyProjectPatch).toHaveBeenCalledTimes(1));
    const operation = applyProjectPatch.mock.calls[0]?.[0]?.operations[0];
    expect(operation).toMatchObject({ op: 'replace_markers' });
    if (operation?.op !== 'replace_markers') throw new Error('expected marker replacement');
    expect(operation.markers[0]?.time).toBeGreaterThan(marker.time);
    expect(operation.markers[0]?.time * project.document.fps).toBeCloseTo(
      Math.round((operation.markers[0]?.time ?? 0) * project.document.fps),
    );
  });

  it('toggles magnetic snapping for marker drags while preserving frame alignment', async () => {
    const clientWidth = vi.spyOn(HTMLElement.prototype, 'clientWidth', 'get').mockReturnValue(1_000);
    const marker = { id: '00000000-0000-4000-8000-000000000101', time: 8, duration: 0, label: 'Snap probe', color: '#2F6FED', kind: 'comment' as const, comment: '' };
    const project: Project = {
      ...RECORDED_PROJECT,
      document: { ...RECORDED_PROJECT.document, markers: [marker] },
    };
    const snappedPatch = vi.fn();
    const snappedRender = renderWorkspace({ project, applyProjectPatch: snappedPatch });

    const toggle = await screen.findByRole('button', { name: '切换时间轴吸附' });
    expect(toggle.getAttribute('aria-pressed')).toBe('true');
    const snappedMarker = screen.getByRole('button', { name: '标记 Snap probe 00:08.000' });
    fireEvent.pointerDown(snappedMarker, { pointerId: 102, button: 0, clientX: 100 });
    fireEvent.pointerMove(snappedMarker, { pointerId: 102, clientX: 296 });
    fireEvent.pointerUp(snappedMarker, { pointerId: 102, clientX: 296 });
    await waitFor(() => expect(snappedPatch).toHaveBeenCalledWith(expect.objectContaining({
      operations: [{
        op: 'replace_markers',
        markers: [expect.objectContaining({ id: marker.id, time: 10 })],
      }],
    })));

    snappedRender.unmount();
    const freePatch = vi.fn();
    renderWorkspace({ project, applyProjectPatch: freePatch });
    const freeToggle = await screen.findByRole('button', { name: '切换时间轴吸附' });
    fireEvent.click(freeToggle);
    expect(freeToggle.getAttribute('aria-pressed')).toBe('false');
    const freeMarker = screen.getByRole('button', { name: '标记 Snap probe 00:08.000' });
    fireEvent.pointerDown(freeMarker, { pointerId: 103, button: 0, clientX: 100 });
    fireEvent.pointerMove(freeMarker, { pointerId: 103, clientX: 296 });
    fireEvent.pointerUp(freeMarker, { pointerId: 103, clientX: 296 });
    await waitFor(() => expect(freePatch).toHaveBeenCalled());
    const operation = freePatch.mock.calls[0]?.[0]?.operations[0];
    expect(operation).toMatchObject({ op: 'replace_markers' });
    if (operation?.op !== 'replace_markers') throw new Error('expected marker replacement');
    expect(operation.markers[0]?.time).toBeCloseTo(598 / 60);
    clientWidth.mockRestore();
  });

  it('selects and navigates sequence markers, then clears the selected marker by shortcut', async () => {
    const markers = [
      { id: '00000000-0000-4000-8000-000000000101', time: 1, duration: 0, label: 'First', color: '#2F6FED', kind: 'comment' as const, comment: '' },
      { id: '00000000-0000-4000-8000-000000000102', time: 4, duration: 0, label: 'Second', color: '#F59E0B', kind: 'comment' as const, comment: '' },
    ];
    const project: Project = { ...PROJECT, document: { ...PROJECT.document, markers } };
    const applyProjectPatch = vi.fn();
    renderWorkspace({ project, applyProjectPatch });

    const timeline = await screen.findByRole('region', { name: '时间轴' });
    const first = screen.getByRole('button', { name: '标记 First 00:01.000' });
    fireEvent.click(first);
    expect(first.className).toContain('ring-accent');
    fireEvent.keyDown(timeline, { key: 'M', shiftKey: true });
    expect(Number(screen.getByRole('slider', { name: '时间轴播放头' }).getAttribute('aria-valuenow'))).toBe(4);
    expect(screen.getByRole('button', { name: '标记 Second 00:04.000' }).className).toContain('ring-accent');
    fireEvent.keyDown(timeline, { key: 'M', shiftKey: true, ctrlKey: true });
    expect(Number(screen.getByRole('slider', { name: '时间轴播放头' }).getAttribute('aria-valuenow'))).toBe(1);
    fireEvent.keyDown(timeline, { key: 'm', altKey: true });
    expect(applyProjectPatch).not.toHaveBeenCalled();
    fireEvent.keyDown(timeline, { key: 'm', altKey: true, ctrlKey: true });

    await waitFor(() => expect(applyProjectPatch).toHaveBeenCalledWith(expect.objectContaining({
      operations: [{ op: 'replace_markers', markers: [markers[1]] }],
    })));
  });

  it('opens the existing marker editor instead of creating a duplicate at the same frame', async () => {
    const marker = { id: '00000000-0000-4000-8000-000000000103', time: 0, duration: 0, label: 'Existing', color: '#2F6FED', kind: 'comment' as const, comment: '' };
    const applyProjectPatch = vi.fn();
    renderWorkspace({ project: { ...PROJECT, document: { ...PROJECT.document, markers: [marker] } }, applyProjectPatch });

    fireEvent.keyDown(await screen.findByRole('region', { name: '时间轴' }), { key: 'm' });
    expect(screen.getByDisplayValue('Existing')).toBeTruthy();
    expect(applyProjectPatch).not.toHaveBeenCalled();
  });

  it('clears all sequence markers through the explicit marker command', async () => {
    const marker = { id: '00000000-0000-4000-8000-000000000104', time: 2, duration: 0, label: 'Clear me', color: '#2F6FED', kind: 'comment' as const, comment: '' };
    const applyProjectPatch = vi.fn();
    renderWorkspace({ project: { ...PROJECT, document: { ...PROJECT.document, markers: [marker] } }, applyProjectPatch });

    await screen.findByRole('region', {name: '时间轴'});
    showAdvancedTimeline();
    runMarkerCommand('清除全部标记');
    await waitFor(() => expect(applyProjectPatch).toHaveBeenCalledWith(expect.objectContaining({
      operations: [{ op: 'replace_markers', markers: [] }],
    })));
  });

  it('toggles Adobe-style sequence marker ripple behavior through the marker menu', async () => {
    const applyProjectPatch = vi.fn();
    renderWorkspace({ applyProjectPatch });

    await screen.findByRole('region', {name: '时间轴'});
    showAdvancedTimeline();
    runMarkerCommand('波纹移动序列标记');
    await waitFor(() => expect(applyProjectPatch).toHaveBeenCalledWith(expect.objectContaining({
      operations: [{
        op: 'replace_settings',
        settings: { source_demo_ids: [], ripple_sequence_markers: true, use_media_proxies: false },
      }],
    })));
  });

  it('bounds event labels to their clip spans and uses them as timeline navigation', async () => {
    renderWorkspace();

    const event = await screen.findByRole('button', { name: '事件 B 00:05.000' });
    expect(event.style.width).not.toBe('');
    expect(event.className).toContain('overflow-hidden');
    fireEvent.click(event);

    expect(Number(screen.getByRole('slider', { name: '时间轴播放头' }).getAttribute('aria-valuenow'))).toBe(5);
  });

});
