import { fireEvent, screen, waitFor } from '@testing-library/react';
import { describe, expect, it, vi } from 'vitest';

import type { Project, ProjectPatch, TimelineClip } from '../../../shared/desktop/dto';
import { CLIP_A, CLIP_B, LINK_GROUP_ID, LINKED_AUDIO_CLIP_ID, STORY_ID, clip, crossTrackProject, groupedProject, linkedProject, outOfSyncProject } from './test/workspaceFixtures';
import { registerWorkspaceTestHooks, openTimelineCommands, renderWorkspace, runTimelineCommand, showAdvancedTimeline } from './test/workspaceTestHarness';

vi.mock('flexlayout-react', async (importOriginal) => (await import('./test/flexlayoutMock')).createFlexLayoutMock(importOriginal));

registerWorkspaceTestHooks();

describe('unified project workspace — linking, grouping and cross-track moves', () => {
  it('expands linked selection and atomically unlinks the selected clips', async () => {
    const applyProjectPatch = vi.fn();
    renderWorkspace({ project: linkedProject(), applyProjectPatch });

    const story = await screen.findByRole('button', { name: /A 5\.0s · 未录制/u });
    const audio = screen.getByRole('button', { name: /Bed 5\.0s · 已录制/u });
    await waitFor(() => {
      expect(story.className).toContain('after:border-accent');
      expect(audio.className).toContain('after:border-accent');
    });
    fireEvent.pointerDown(audio, { pointerId: 94, button: 0, clientX: 300 });
    fireEvent.pointerUp(audio, { pointerId: 94, clientX: 300 });
    fireEvent.click(audio, { detail: 1 });
    expect(screen.getByRole('separator', { name: '裁切片段起点' }).closest('button')).toBe(audio);
    fireEvent.pointerDown(story, { pointerId: 95, button: 0, clientX: 200 });
    fireEvent.pointerUp(story, { pointerId: 95, clientX: 200 });
    fireEvent.click(story, { detail: 1 });
    expect(screen.getByRole('separator', { name: '裁切片段起点' }).closest('button')).toBe(story);
    openTimelineCommands();
    expect(screen.getByRole('menuitem', { name: '切换链接选择' }).getAttribute('aria-current')).toBe('page');
    fireEvent.click(screen.getByRole('menuitem', { name: '取消链接所选片段' }));

    await waitFor(() => expect(applyProjectPatch).toHaveBeenCalledWith(expect.objectContaining({
      scope: { kind: 'project' },
      operations: [
        expect.objectContaining({ op: 'replace_clip', clip_id: CLIP_A, clip: expect.objectContaining({ link_group_id: null }) }),
        expect.objectContaining({ op: 'replace_clip', clip_id: LINKED_AUDIO_CLIP_ID, clip: expect.objectContaining({ link_group_id: null }) }),
      ],
    })));
    expect(applyProjectPatch).toHaveBeenCalledTimes(1);
  });

  it('groups selected clips independently from Linked Selection', async () => {
    const applyProjectPatch = vi.fn();
    renderWorkspace({ applyProjectPatch });

    const timeline = await screen.findByRole('region', { name: '时间轴' });
    const clipB = screen.getByRole('button', { name: /B 5\.0s · 已录制/u });
    fireEvent.pointerDown(clipB, { pointerId: 208, button: 0, ctrlKey: true, clientX: 400 });
    fireEvent.keyDown(timeline, { key: 'g', ctrlKey: true });

    await waitFor(() => expect(applyProjectPatch).toHaveBeenCalled());
    const operations = (applyProjectPatch.mock.calls[0]![0] as ProjectPatch).operations;
    expect(operations).toHaveLength(2);
    expect(operations.every((operation) => operation.op === 'replace_clip' && operation.clip.group_id !== null)).toBe(true);
    const groupIds = operations.flatMap((operation) => operation.op === 'replace_clip' ? [operation.clip.group_id] : []);
    expect(new Set(groupIds).size).toBe(1);
  });

  it('always expands Group selection and ungroups it with Ctrl+Shift+G', async () => {
    const applyProjectPatch = vi.fn();
    renderWorkspace({ project: groupedProject(), applyProjectPatch });

    const timeline = await screen.findByRole('region', { name: '时间轴' });
    const clipA = screen.getByRole('button', { name: /A 5\.0s · 未录制/u });
    const clipB = screen.getByRole('button', { name: /B 5\.0s · 已录制/u });
    expect(clipA.className).toContain('after:border-accent');
    expect(clipB.className).toContain('after:border-accent');
    runTimelineCommand('切换链接选择');
    fireEvent.click(clipA);
    expect(clipB.className).toContain('after:border-accent');
    fireEvent.keyDown(timeline, { key: 'g', ctrlKey: true, shiftKey: true });

    await waitFor(() => expect(applyProjectPatch).toHaveBeenCalledWith(expect.objectContaining({
      operations: [
        expect.objectContaining({ op: 'replace_clip', clip: expect.objectContaining({ group_id: null }) }),
        expect.objectContaining({ op: 'replace_clip', clip: expect.objectContaining({ group_id: null }) }),
      ],
    })));
  });

  it('shows unlinked AV drift in frames and restores the selected side', async () => {
    const applyProjectPatch = vi.fn();
    renderWorkspace({ project: outOfSyncProject(), applyProjectPatch });

    const restore = await screen.findByRole('button', { name: '恢复同步 Detached video +2 帧' });
    expect(screen.getByRole('button', { name: '恢复同步 Detached audio -2 帧' })).toBeTruthy();
    fireEvent.click(restore);

    await waitFor(() => expect(applyProjectPatch).toHaveBeenCalledWith(expect.objectContaining({
      operations: [expect.objectContaining({
        op: 'replace_clip',
        clip_id: '00000000-0000-4000-8000-000000000172',
        clip: expect.objectContaining({ placement: expect.objectContaining({ start: 2 }) }),
      })],
    })));
  });

  it('moves a linked cross-track selection in one Project Patch', async () => {
    const clientWidth = vi.spyOn(HTMLElement.prototype, 'clientWidth', 'get').mockReturnValue(1_000);
    const applyProjectPatch = vi.fn();
    renderWorkspace({ project: linkedProject(), applyProjectPatch });

    const story = await screen.findByRole('button', { name: /A 5\.0s · 未录制/u });
    await waitFor(() => expect(screen.getByRole('button', { name: /Bed 5\.0s · 已录制/u }).className).toContain('after:border-accent'));
    fireEvent.pointerDown(story, { pointerId: 91, button: 0, clientX: 200 });
    fireEvent.pointerMove(story, { pointerId: 91, clientX: 600 });
    fireEvent.pointerUp(story, { pointerId: 91, clientX: 600 });

    await waitFor(() => expect(applyProjectPatch).toHaveBeenCalledWith(expect.objectContaining({
      scope: { kind: 'project' },
      operations: [
        expect.objectContaining({
          op: 'replace_track_clips',
          track_id: STORY_ID,
          clips: [
            expect.objectContaining({ id: CLIP_B, placement: expect.objectContaining({ start: 0 }) }),
            expect.objectContaining({ id: CLIP_A, placement: expect.objectContaining({ start: 5 }) }),
          ],
        }),
        expect.objectContaining({
          op: 'replace_track_clips',
          track_id: '00000000-0000-4000-8000-000000000013',
          clips: [expect.objectContaining({ id: LINKED_AUDIO_CLIP_ID, placement: expect.objectContaining({ start: expect.any(Number) }) })],
        }),
      ],
    })));
    expect(applyProjectPatch).toHaveBeenCalledTimes(1);
    const audioOperation = applyProjectPatch.mock.calls[0]?.[0]?.operations[1];
    if (audioOperation?.op !== 'replace_track_clips') throw new Error('expected linked audio replacement');
    expect(audioOperation.clips[0]?.placement.start).toBeGreaterThan(12);
    clientWidth.mockRestore();
  });

  it('moves a free video clip vertically to a compatible track with overwrite', async () => {
    const applyProjectPatch = vi.fn();
    const elementFromPoint = vi.fn<() => Element | null>();
    Object.defineProperty(document, 'elementFromPoint', { configurable: true, value: elementFromPoint });
    renderWorkspace({ project: crossTrackProject(), applyProjectPatch });

    const moving = await screen.findByRole('button', { name: /Move me 2\.0s · 未录制/u });
    const viewport = screen.getByRole('region', { name: '时间轴内容' });
    vi.spyOn(viewport, 'getBoundingClientRect').mockReturnValue({
      x: 0, y: 0, top: 0, right: 1_000, bottom: 700, left: 0, width: 1_000, height: 700, toJSON: () => ({}),
    });
    Object.defineProperty(viewport, 'clientWidth', { configurable: true, value: 1_000 });
    fireEvent.click(moving);
    fireEvent.pointerDown(moving, { pointerId: 202, button: 0, clientX: 500, clientY: 300 });
    const targetRow = screen.getByRole('group', { name: 'Target V3' });
    elementFromPoint.mockReturnValue(targetRow);
    fireEvent.pointerMove(moving, { pointerId: 202, clientX: 500, clientY: 500, shiftKey: true });
    expect(targetRow.className).toContain('ring-accent');
    fireEvent.pointerUp(moving, { pointerId: 202, clientX: 500, clientY: 500, shiftKey: true });

    await waitFor(() => expect(applyProjectPatch).toHaveBeenCalledWith(expect.objectContaining({
      scope: { kind: 'project' },
      operations: [
        { op: 'replace_track_clips', track_id: '00000000-0000-4000-8000-000000000160', clips: [] },
        expect.objectContaining({
          op: 'replace_track_clips',
          track_id: '00000000-0000-4000-8000-000000000162',
          clips: [
            expect.objectContaining({ id: '00000000-0000-4000-8000-000000000163', placement: expect.objectContaining({ start: 0, duration: 2 }) }),
            expect.objectContaining({ id: '00000000-0000-4000-8000-000000000161', placement: expect.objectContaining({ start: 2, duration: 2 }) }),
            expect.objectContaining({ placement: expect.objectContaining({ start: 4, duration: 6 }) }),
          ],
        }),
      ],
    })));
    Reflect.deleteProperty(document, 'elementFromPoint');
  });

  it('rejects a vertical move onto a locked track without committing', async () => {
    const applyProjectPatch = vi.fn();
    const project = crossTrackProject();
    const lockedProject: Project = {
      ...project,
      document: {
        ...project.document,
        tracks: project.document.tracks.map((track) => track.name === 'Target V3' ? { ...track, locked: true } : track),
      },
    };
    const elementFromPoint = vi.fn<() => Element | null>();
    Object.defineProperty(document, 'elementFromPoint', { configurable: true, value: elementFromPoint });
    renderWorkspace({ project: lockedProject, applyProjectPatch });

    const moving = await screen.findByRole('button', { name: /Move me 2\.0s · 未录制/u });
    fireEvent.click(moving);
    fireEvent.pointerDown(moving, { pointerId: 203, button: 0, clientX: 500, clientY: 300 });
    const targetRow = screen.getByRole('group', { name: 'Target V3' });
    elementFromPoint.mockReturnValue(targetRow);
    fireEvent.pointerMove(moving, { pointerId: 203, clientX: 500, clientY: 500, shiftKey: true });
    expect(targetRow.className).not.toContain('after:border-accent');
    fireEvent.pointerUp(moving, { pointerId: 203, clientX: 500, clientY: 500, shiftKey: true });
    expect(applyProjectPatch).not.toHaveBeenCalled();
  });

  it('splits Story video and derived audio and ripples markers in the same cross-track Human Edit', async () => {
    const applyProjectPatch = vi.fn();
    const elementFromPoint = vi.fn<() => Element | null>();
    Object.defineProperty(document, 'elementFromPoint', { configurable: true, value: elementFromPoint });
    const base = crossTrackProject();
    renderWorkspace({ project: {
      ...base,
      document: {
        ...base.document,
        markers: [{ id: 'downstream', time: 8, duration: 0, label: 'Downstream', color: '#2F6FED', kind: 'comment', comment: '' }],
        settings: { ...base.document.settings, ripple_sequence_markers: true },
      },
    }, applyProjectPatch });

    const moving = await screen.findByRole('button', { name: /A 5\.0s · 未录制/u });
    fireEvent.pointerDown(moving, { pointerId: 204, button: 0, clientX: 500, clientY: 200 });
    const targetRow = screen.getByRole('group', { name: 'Target V3' });
    elementFromPoint.mockReturnValue(targetRow);
    fireEvent.pointerMove(moving, { pointerId: 204, clientX: 500, clientY: 500, shiftKey: true });
    expect(targetRow.className).toContain('ring-accent');
    fireEvent.pointerUp(moving, { pointerId: 204, clientX: 500, clientY: 500, shiftKey: true });

    await waitFor(() => expect(applyProjectPatch).toHaveBeenCalled());
    const patch = applyProjectPatch.mock.calls[0]?.[0] as ProjectPatch;
    const story = patch.operations.find((operation) => operation.op === 'replace_track_clips' && operation.track_id === STORY_ID);
    const video = patch.operations.find((operation) => operation.op === 'replace_track_clips' && operation.track_id === '00000000-0000-4000-8000-000000000162');
    const audio = patch.operations.find((operation) => operation.op === 'replace_track_clips' && operation.track_id === '00000000-0000-4000-8000-000000000013');
    expect(story).toEqual(expect.objectContaining({ clips: [expect.objectContaining({ id: CLIP_B, placement: expect.objectContaining({ start: 0 }) })] }));
    const movedVideo = video?.op === 'replace_track_clips' ? video.clips.find((clip) => clip.id === CLIP_A) : null;
    const movedAudio = audio?.op === 'replace_track_clips' ? audio.clips.find((clip) => clip.link_group_id === movedVideo?.link_group_id) : null;
    expect(movedVideo).toEqual(expect.objectContaining({ placement: expect.objectContaining({ start: 0, volume: 0 }) }));
    expect(movedAudio).toEqual(expect.objectContaining({ placement: expect.objectContaining({ start: 0, volume: 1 }) }));
    expect(movedVideo?.link_group_id).toBeTruthy();
    expect(patch.operations).toContainEqual({ op: 'replace_markers', markers: [expect.objectContaining({ id: 'downstream', time: 3 })] });
    expect(patch.scope).toEqual({ kind: 'project' });
    expect(patch.base_revision).toBe(base.revision);
    expect(applyProjectPatch).toHaveBeenCalledTimes(1);
  });

  it('recombines linked free video and audio when moving into Story', async () => {
    const applyProjectPatch = vi.fn();
    const base = crossTrackProject();
    const linkedProject: Project = {
      ...base,
      document: {
        ...base.document,
        tracks: base.document.tracks.map((track) => {
          if (track.name === 'Source V2') return {
            ...track,
            clips: track.clips.map((clip) => ({ ...clip, link_group_id: 'cross-link', placement: { ...clip.placement, volume: 0 } })),
          };
          if (track.kind === 'audio') return {
            ...track,
            clips: [{
              ...clip('00000000-0000-4000-8000-000000000164', 'Move me audio'),
              link_group_id: 'cross-link',
              placement: { start: 2, duration: 2, source_in: 0, source_out: 2, speed: 1, reverse: false, frame_hold_source_time: null, volume: 0.8, pan: 0, enabled: true },
            }],
          };
          return track;
        }),
      },
    };
    const elementFromPoint = vi.fn<() => Element | null>();
    Object.defineProperty(document, 'elementFromPoint', { configurable: true, value: elementFromPoint });
    renderWorkspace({ project: linkedProject, applyProjectPatch });

    const moving = await screen.findByRole('button', { name: /Move me 2\.0s · 未录制/u });
    fireEvent.click(moving);
    fireEvent.pointerDown(moving, { pointerId: 205, button: 0, clientX: 500, clientY: 400 });
    const storyRow = screen.getByRole('group', { name: 'Story' });
    elementFromPoint.mockReturnValue(storyRow);
    fireEvent.pointerMove(moving, { pointerId: 205, clientX: 500, clientY: 200, shiftKey: true });
    fireEvent.pointerUp(moving, { pointerId: 205, clientX: 500, clientY: 200, shiftKey: true });

    await waitFor(() => expect(applyProjectPatch).toHaveBeenCalled());
    const patch = applyProjectPatch.mock.calls[0]?.[0] as ProjectPatch;
    const story = patch.operations.find((operation) => operation.op === 'replace_track_clips' && operation.track_id === STORY_ID);
    const source = patch.operations.find((operation) => operation.op === 'replace_track_clips' && operation.track_id === '00000000-0000-4000-8000-000000000160');
    const audio = patch.operations.find((operation) => operation.op === 'replace_track_clips' && operation.track_id === '00000000-0000-4000-8000-000000000013');
    expect(source).toEqual(expect.objectContaining({ clips: [] }));
    expect(audio).toEqual(expect.objectContaining({ clips: [] }));
    expect(story?.op === 'replace_track_clips' ? story.clips.find((clip) => clip.id === '00000000-0000-4000-8000-000000000161') : null).toEqual(expect.objectContaining({
      link_group_id: null,
      placement: expect.objectContaining({ start: 2, volume: 0.8 }),
    }));
  });

  it('keeps a locked linked track visible in selection but out of a cross-track move', async () => {
    const clientWidth = vi.spyOn(HTMLElement.prototype, 'clientWidth', 'get').mockReturnValue(1_000);
    const project = linkedProject();
    const locked: Project = {
      ...project,
      document: {
        ...project.document,
        tracks: project.document.tracks.map((track) => track.kind === 'audio'
          ? { ...track, locked: true }
          : track),
      },
    };
    const applyProjectPatch = vi.fn();
    renderWorkspace({ project: locked, applyProjectPatch });

    const story = await screen.findByRole('button', { name: /A 5\.0s · 未录制/u });
    const audio = screen.getByRole('button', { name: /Bed 5\.0s · 已录制/u });
    await waitFor(() => expect(audio.className).toContain('after:border-accent'));
    fireEvent.pointerDown(story, { pointerId: 117, button: 0, clientX: 200 });
    fireEvent.pointerMove(story, { pointerId: 117, clientX: 600 });
    fireEvent.pointerUp(story, { pointerId: 117, clientX: 600 });

    await waitFor(() => expect(applyProjectPatch).toHaveBeenCalledWith(expect.objectContaining({
      scope: { kind: 'track', track_id: STORY_ID },
      operations: [expect.objectContaining({
        op: 'replace_track_clips',
        track_id: STORY_ID,
      })],
    })));
    const operations = applyProjectPatch.mock.calls[0]?.[0]?.operations ?? [];
    expect(operations.some((operation: ProjectPatch['operations'][number]) => (
      operation.op === 'replace_track_clips'
      && operation.track_id === '00000000-0000-4000-8000-000000000013'
    ))).toBe(false);
    clientWidth.mockRestore();
  });

  it('rebuilds a new cross-track link group when pasting linked clips', async () => {
    const applyProjectPatch = vi.fn();
    renderWorkspace({ project: linkedProject(), applyProjectPatch });

    await screen.findByRole('region', {name: '时间轴'});
    showAdvancedTimeline();
    runTimelineCommand('复制所选片段');
    fireEvent.click(screen.getByRole('button', { name: '设为目标轨道 Music' }));
    runTimelineCommand('在播放头粘贴覆盖');

    await waitFor(() => expect(applyProjectPatch).toHaveBeenCalledTimes(1));
    const operations = applyProjectPatch.mock.calls[0]?.[0]?.operations ?? [];
    const storyOperation = operations.find((operation: ProjectPatch['operations'][number]) => (
      operation.op === 'replace_track_clips' && operation.track_id === STORY_ID
    ));
    const audioOperation = operations.find((operation: ProjectPatch['operations'][number]) => (
      operation.op === 'replace_track_clips' && operation.track_id === '00000000-0000-4000-8000-000000000013'
    ));
    if (storyOperation?.op !== 'replace_track_clips' || audioOperation?.op !== 'replace_track_clips') {
      throw new Error('expected linked track replacements');
    }
    const storyCopy = storyOperation.clips.find((candidate: TimelineClip) => ![CLIP_A, CLIP_B].includes(candidate.id));
    const audioCopy = audioOperation.clips.find((candidate: TimelineClip) => candidate.id !== LINKED_AUDIO_CLIP_ID);
    expect(storyCopy?.link_group_id).not.toBeNull();
    expect(storyCopy?.link_group_id).not.toBe(LINK_GROUP_ID);
    expect(audioCopy?.link_group_id).toBe(storyCopy?.link_group_id);
    expect(storyCopy?.placement.start).toBe(0);
    expect(audioCopy?.placement.start).toBe(12);
  });

  it('trims linked clips across Story and free tracks with one constrained delta', async () => {
    const clientWidth = vi.spyOn(HTMLElement.prototype, 'clientWidth', 'get').mockReturnValue(1_000);
    const applyProjectPatch = vi.fn();
    renderWorkspace({ project: linkedProject(), applyProjectPatch });

    await waitFor(() => expect(screen.getByRole('button', { name: /Bed 5\.0s · 已录制/u }).className).toContain('after:border-accent'));
    const startHandle = screen.getByRole('separator', { name: '裁切片段起点' });
    fireEvent.pointerDown(startHandle, { pointerId: 93, button: 0, clientX: 200 });
    fireEvent.pointerMove(startHandle, { pointerId: 93, clientX: 250 });
    fireEvent.pointerUp(startHandle, { pointerId: 93, clientX: 250 });

    await waitFor(() => expect(applyProjectPatch).toHaveBeenCalledTimes(1));
    const operations = applyProjectPatch.mock.calls[0]?.[0]?.operations;
    expect(operations).toHaveLength(2);
    const storyOperation = operations?.[0];
    const audioOperation = operations?.[1];
    if (storyOperation?.op !== 'replace_track_clips' || audioOperation?.op !== 'replace_track_clips') {
      throw new Error('expected linked track replacements');
    }
    expect(storyOperation.track_id).toBe(STORY_ID);
    expect(storyOperation.clips[0]?.placement).toEqual(expect.objectContaining({ start: 0, source_in: expect.any(Number) }));
    expect(storyOperation.clips[0]?.placement.source_in).toBeGreaterThan(0);
    expect(storyOperation.clips[1]?.placement.start).toBeLessThan(5);
    expect(audioOperation.track_id).toBe('00000000-0000-4000-8000-000000000013');
    expect(audioOperation.clips[0]?.placement.start).toBeGreaterThan(12);
    expect(audioOperation.clips[0]?.placement.source_in).toBeGreaterThan(0);
    clientWidth.mockRestore();
  });

});
