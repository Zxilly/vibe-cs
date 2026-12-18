import { fireEvent, screen, within } from '@testing-library/react';
import { useState } from 'react';
import { afterEach, describe, expect, it, vi } from 'vitest';

import { toast } from '../../design/feedback';
import type { EditorTransitionKind, TimelineClip } from '../../shared/desktop/dto';
import { renderPage } from '../../test/renderPage';
import { PROJECT_MEDIA_DRAG_TYPE } from './mediaDrag';
import { ProjectTimeline, type ProjectTimelineProps } from './ProjectTimeline';

const CLIP: TimelineClip = {
  id: 'clip-a',
  name: 'Mirage R1 · selected moment',
  capture_intent: null,
  material: { kind: 'planned' },
  placement: { start: 0, duration: 6, source_in: 12, source_out: 18, speed: 1, reverse: false, frame_hold_source_time: null, volume: 1, pan: 0, enabled: true },
  transform: { x: 0, y: 0, scale_x: 1, scale_y: 1, rotation: 0, opacity: 1 },
  effects: [],
  transitions: { video_in: null, video_out: null, audio_in: null, audio_out: null },
  text: null,
  metadata: {},
  group_id: null,
  link_group_id: null,
  keyframes: [],
  speed_segments: [],
};

function timelineProps(readOnly = false): ProjectTimelineProps {
  return {
    docked: true,
    project: {
      id: 'project-a',
      revision: 1,
      readOnly,
      document: {
        width: 1920,
        height: 1080,
        fps: 60,
        duration_seconds: 180,
        story_track_id: 'story',
        tracks: [{
          id: 'story', name: 'Story', kind: 'video', order: 0,
          muted: false, solo: false, volume: 1, pan: 0, keyframes: [],
          locked: false, hidden: false, clips: [CLIP],
        }],
        markers: [],
        settings: { source_demo_ids: [], ripple_sequence_markers: true, use_media_proxies: false },
      },
    },
    evidence: { reviewGroup: null },
    selection: {
      selectedClipId: CLIP.id,
      selectedClipIds: [CLIP.id],
      targetTrackId: 'story',
      targetTrackIds: ['story'],
      syncLockedTrackIds: ['story'],
      linkedSelectionEnabled: true,
      onSelectClip: vi.fn(),
      onSelectClips: vi.fn(),
      onPromoteClip: vi.fn(),
      onTargetTrack: vi.fn(),
      onToggleSyncLock: vi.fn(),
      onToggleLinkedSelection: vi.fn(),
      onInspectClip: vi.fn(),
      onMatchFrame: vi.fn(),
    },
    transport: {
      timelineTimeSeconds: 2,
      timeDisplayMode: 'timecode',
      onTimeDisplayModeChange: vi.fn(),
      rangeInSeconds: null,
      rangeOutSeconds: null,
      playing: false,
      loopPlaybackEnabled: false,
      onSeek: vi.fn(),
      onRangeChange: vi.fn(),
      onTogglePlayback: vi.fn(),
      onToggleLoopPlayback: vi.fn(),
      onShuttle: vi.fn(),
    },
    editing: {
      onReplaceClip: vi.fn(),
      onReplaceTrack: vi.fn(),
      onReplaceTrackClips: vi.fn(),
      onReplaceTrackClipGroups: vi.fn(),
      onApplyCrossTrackMove: vi.fn(),
      onReplaceClips: vi.fn(),
      onPreviewClips: vi.fn(),
      onPreviewRollingEdit: vi.fn(),
      onPreviewSlideEdit: vi.fn(),
      onTrimPlaybackRangeChange: vi.fn(),
      onInsertTrack: vi.fn(),
      onRemoveTrack: vi.fn(),
      onReorderTracks: vi.fn(),
      onReplaceMarkers: vi.fn(),
      onReplaceSettings: vi.fn(),
      onDropMediaAsset: vi.fn(),
    },
    services: {},
    history: {
      canRevertReview: false,
      onRevertReview: vi.fn(),
      canUndo: true,
      onUndo: vi.fn(),
      canRedo: false,
      onRedo: vi.fn(),
    },
  };
}

const LATER_CLIP: TimelineClip = {
  ...CLIP,
  id: 'clip-b',
  name: 'Mirage R2 · later moment',
  placement: { ...CLIP.placement, start: 6, source_in: 30, source_out: 36 },
};

/** Two Story clips with only the first selected, and the playhead inside it. */
function twoClipProps(): ProjectTimelineProps {
  const props = timelineProps();
  const [story] = props.project.document.tracks;
  return {
    ...props,
    project: {
      ...props.project,
      document: { ...props.project.document, tracks: [{ ...story!, clips: [CLIP, LATER_CLIP] }] },
    },
  };
}

function clipButton(clip: TimelineClip): HTMLElement {
  return document.querySelector<HTMLElement>(`[data-timeline-clip-id="${clip.id}"]`)!;
}

function openMenu(name: string): void {
  fireEvent.pointerDown(screen.getByRole('button', { name }), { button: 0, ctrlKey: false });
}

afterEach(() => vi.restoreAllMocks());

describe('Project Timeline command hierarchy', () => {
  it('seeks to the exact Demo event and can step past a burst even in a read-only project', async () => {
    const props = timelineProps(true);
    const track = props.project.document.tracks[0]!;
    const clip = { ...CLIP, capture_intent: {
      demo_id: 'match', player_id: 'pov', start_tick: 100, end_tick: 2100,
      pre_roll_seconds: 0, post_roll_seconds: 0, highlight_id: null, victim_pov: false,
      camera_keys: [], camera_style: 'pov' as const, presentation: null,
    } };
    const project = { ...props.project, document: { ...props.project.document, tracks: [{ ...track, clips: [clip] }] } };
    const getTimelineEvents = vi.fn().mockResolvedValue({
      tick_rate: 100, players: { pov: { shots: [1450, 1500, 1525], kills: [1500], deaths: [] } },
    });
    renderPage({ element: <ProjectTimeline {...props} project={project} />, client: { getTimelineEvents } });
    const kill = await screen.findByRole('button', { name: /击杀 .*Tick 1500/u });
    fireEvent.pointerMove(kill, { clientX: 0, clientY: 0 });
    const cursor = document.querySelector<HTMLElement>('[data-timeline-cursor]');
    expect(cursor?.textContent).toContain('Tick 1500');
    expect(props.transport.onSeek).not.toHaveBeenCalled();
    fireEvent.pointerLeave(screen.getByRole('region', { name: '时间轴' }));
    expect(cursor?.hidden).toBe(true);
    fireEvent.click(kill);
    expect(props.transport.onSeek).toHaveBeenLastCalledWith(2);
    fireEvent.click(screen.getByRole('button', { name: '开火 · 下一个标记' }));
    expect(props.transport.onSeek).toHaveBeenLastCalledWith(2.25);
    fireEvent.click(screen.getByRole('button', { name: '开火 · 上一个标记' }));
    expect(props.transport.onSeek).toHaveBeenLastCalledWith(1.5);
    expect(getTimelineEvents).toHaveBeenCalledTimes(1);
  });

  it('runs common controls and their keyboard equivalents through the same editing and transport interfaces', () => {
    const props = timelineProps();
    renderPage({ element: <ProjectTimeline {...props} />, client: {} });
    const timeline = screen.getByRole('region', { name: '时间轴' });

    expect(screen.queryByRole('button', { name: '剪辑操作' })).toBeNull();
    // Playback lives on the program monitor's centered play button; the timeline keeps Space.
    expect(screen.queryByRole('button', { name: '播放序列' })).toBeNull();
    fireEvent.keyDown(timeline, { key: ' ' });
    expect(props.transport.onTogglePlayback).toHaveBeenCalledTimes(1);

    fireEvent.click(screen.getByRole('button', { name: '在播放头分割 (Ctrl/Cmd+K)' }));
    expect(props.editing.onReplaceTrackClipGroups).toHaveBeenCalledWith([
      expect.objectContaining({
        trackId: 'story',
        clips: [
          expect.objectContaining({ placement: expect.objectContaining({ start: 0, duration: 2 }) }),
          expect.objectContaining({ placement: expect.objectContaining({ start: 2, duration: 4 }) }),
        ],
      }),
    ]);
    fireEvent.keyDown(timeline, { key: 'k', ctrlKey: true });
    expect(props.editing.onReplaceTrackClipGroups).toHaveBeenCalledTimes(2);

    fireEvent.click(screen.getByRole('button', { name: '撤销上一次剪辑' }));
    fireEvent.keyDown(timeline, { key: 'z', ctrlKey: true });
    expect(props.history.onUndo).toHaveBeenCalledTimes(2);

    const snap = screen.getByRole('button', { name: '切换时间轴吸附' });
    fireEvent.click(snap);
    expect(snap.getAttribute('aria-pressed')).toBe('false');
    fireEvent.keyDown(timeline, { key: 's' });
    expect(snap.getAttribute('aria-pressed')).toBe('true');
  });

  it('discloses advanced command groups without losing marker, linked-selection, track or detail actions', () => {
    vi.spyOn(HTMLElement.prototype, 'clientWidth', 'get').mockReturnValue(600);
    const props = timelineProps();
    renderPage({ element: <ProjectTimeline {...props} />, client: {} });
    const disclosure = screen.getByRole('button', { name: '高级时间轴操作' });
    fireEvent.click(disclosure);
    expect(disclosure.getAttribute('aria-expanded')).toBe('true');

    openMenu('标记操作');
    fireEvent.click(screen.getByRole('menuitem', { name: '在播放头标记入点' }));
    expect(props.transport.onRangeChange).toHaveBeenCalledWith(2, null);
    openMenu('标记操作');
    fireEvent.click(screen.getByRole('menuitem', { name: '切换循环播放' }));
    expect(props.transport.onToggleLoopPlayback).toHaveBeenCalledTimes(1);

    openMenu('剪辑操作');
    fireEvent.click(screen.getByRole('menuitem', { name: '切换链接选择' }));
    expect(props.selection.onToggleLinkedSelection).toHaveBeenCalledTimes(1);
    openMenu('添加到时间轴');
    fireEvent.click(screen.getByRole('menuitem', { name: '添加音频轨道' }));
    expect(props.editing.onInsertTrack).toHaveBeenCalledWith(expect.objectContaining({ kind: 'audio' }), expect.any(Number));

    fireEvent.click(disclosure);
    expect(screen.queryByRole('button', { name: '标记操作' })).toBeNull();
    const context = screen.getByRole('status', { name: '所选片段信息' });
    expect(within(context).getByText(CLIP.name)).toBeTruthy();
    fireEvent.click(within(context).getByRole('button', { name: `查看片段详情 ${CLIP.name}` }));
    expect(props.selection.onInspectClip).toHaveBeenCalledWith(CLIP.id);

    fireEvent.click(within(context).getByRole('button', { name: '缩放至所选片段' }));
    const zoom = screen.getByRole<HTMLInputElement>('slider', { name: '时间轴缩放' });
    expect(Number(zoom.value)).toBeGreaterThan(0);
    fireEvent.click(screen.getByRole('button', { name: '适应' }));
    expect(Number(zoom.value)).toBe(0);
    expect(props.transport.onSeek).not.toHaveBeenCalled();
    expect(props.editing.onReplaceTrackClipGroups).not.toHaveBeenCalled();
  });

  it('explains the read-only edit boundary while keeping playback and inspection available', async () => {
    const props = timelineProps(true);
    renderPage({ element: <ProjectTimeline {...props} />, client: {} });
    const split = screen.getByRole<HTMLButtonElement>('button', { name: '在播放头分割 (Ctrl/Cmd+K)' });
    expect(split.disabled).toBe(true);
    fireEvent.focus(split.parentElement as HTMLElement);
    expect((await screen.findByRole('tooltip')).textContent).toBe('时间轴当前只读');
    fireEvent.blur(split.parentElement as HTMLElement);
    fireEvent.keyDown(screen.getByRole('region', { name: '时间轴' }), { key: 'k', ctrlKey: true });
    expect(props.editing.onReplaceTrackClipGroups).not.toHaveBeenCalled();
    expect(screen.getByRole<HTMLButtonElement>('button', { name: '撤销上一次剪辑' }).disabled).toBe(true);

    openMenu('高级工具');
    const razor = screen.getByRole('menuitem', { name: /剃刀工具 \(C\)/u });
    expect(razor.getAttribute('aria-disabled')).toBe('true');
    expect(razor.textContent).toContain('没有可分割的未锁定片段');
    fireEvent.keyDown(screen.getByRole('menu'), { key: 'Escape' });

    fireEvent.click(screen.getByRole('button', { name: '高级时间轴操作' }));
    openMenu('添加到时间轴');
    expect(screen.getByRole('menuitem', { name: '添加音频轨道' }).getAttribute('aria-disabled')).toBe('true');
    fireEvent.keyDown(screen.getByRole('menu'), { key: 'Escape' });
    fireEvent.keyDown(screen.getByRole('region', { name: '时间轴' }), { key: ' ' });
    expect(props.transport.onTogglePlayback).toHaveBeenCalledTimes(1);
    fireEvent.click(screen.getByRole('button', { name: `查看片段详情 ${CLIP.name}` }));
    expect(props.selection.onInspectClip).toHaveBeenCalledWith(CLIP.id);
  });

  it('moves the playhead into a plainly clicked clip through the transport seek, but not on a drag or modified click', () => {
    const props = twoClipProps();
    renderPage({ element: <ProjectTimeline {...props} />, client: {} });

    fireEvent.pointerDown(clipButton(CLIP), { clientX: 20, pointerId: 1, button: 0 });
    fireEvent.pointerUp(clipButton(CLIP), { clientX: 20, pointerId: 1 });
    // The playhead (2s) is already inside the first clip, so it stays.
    expect(props.transport.onSeek).not.toHaveBeenCalled();

    fireEvent.pointerDown(clipButton(LATER_CLIP), { clientX: 200, pointerId: 2, button: 0 });
    fireEvent.pointerUp(clipButton(LATER_CLIP), { clientX: 200, pointerId: 2 });
    expect(props.selection.onSelectClip).toHaveBeenLastCalledWith(LATER_CLIP.id, false, false);
    expect(props.transport.onSeek).toHaveBeenCalledTimes(1);
    expect(props.transport.onSeek).toHaveBeenCalledWith(6);

    fireEvent.pointerDown(clipButton(LATER_CLIP), { clientX: 200, pointerId: 3, button: 0, ctrlKey: true });
    fireEvent.pointerUp(clipButton(LATER_CLIP), { clientX: 200, pointerId: 3, ctrlKey: true });
    fireEvent.pointerDown(clipButton(LATER_CLIP), { clientX: 200, pointerId: 4, button: 0, shiftKey: true });
    fireEvent.pointerUp(clipButton(LATER_CLIP), { clientX: 200, pointerId: 4, shiftKey: true });
    expect(props.transport.onSeek).toHaveBeenCalledTimes(1);

    fireEvent.pointerDown(clipButton(LATER_CLIP), { clientX: 200, pointerId: 5, button: 0 });
    fireEvent.pointerMove(clipButton(LATER_CLIP), { clientX: 320, pointerId: 5 });
    fireEvent.pointerUp(clipButton(LATER_CLIP), { clientX: 320, pointerId: 5 });
    expect(props.transport.onSeek).toHaveBeenCalledTimes(1);
  });

  it('draws the selected clip with a solid accent outline', () => {
    renderPage({ element: <ProjectTimeline {...twoClipProps()} />, client: {} });
    expect(clipButton(CLIP).getAttribute('aria-pressed')).toBe('true');
    expect(clipButton(CLIP).className).toContain('after:border-accent');
    expect(clipButton(CLIP).className).not.toContain('border-dashed');
    expect(clipButton(LATER_CLIP).getAttribute('aria-pressed')).toBe('false');
  });

  it('explains an unavailable split or delete instead of ignoring the shortcut', async () => {
    const info = vi.spyOn(toast, 'info');
    const base = timelineProps();
    const props: ProjectTimelineProps = {
      ...base,
      selection: { ...base.selection, selectedClipId: null, selectedClipIds: [] },
      transport: { ...base.transport, timelineTimeSeconds: 120 },
    };
    renderPage({ element: <ProjectTimeline {...props} />, client: {} });
    const timeline = screen.getByRole('region', { name: '时间轴' });

    fireEvent.keyDown(timeline, { key: 'k', ctrlKey: true });
    expect(info).toHaveBeenLastCalledWith('把播放头移到未锁定的目标轨片段内再分割');
    fireEvent.keyDown(timeline, { key: 'k', ctrlKey: true, shiftKey: true });
    expect(info).toHaveBeenLastCalledWith('把播放头移到未锁定的片段内再分割');
    expect(props.editing.onReplaceTrackClipGroups).not.toHaveBeenCalled();

    const split = screen.getByRole<HTMLButtonElement>('button', { name: '在播放头分割 (Ctrl/Cmd+K)' });
    expect(split.disabled).toBe(true);
    fireEvent.focus(split.parentElement as HTMLElement);
    expect((await screen.findByRole('tooltip')).textContent).toBe('把播放头移到未锁定的目标轨片段内再分割');
    fireEvent.blur(split.parentElement as HTMLElement);

    fireEvent.keyDown(timeline, { key: 'Delete' });
    expect(info).toHaveBeenLastCalledWith('先选中要删除的片段');
    expect(info).toHaveBeenCalledTimes(3);
  });

  it('does not toast shortcuts typed into a field', () => {
    const info = vi.spyOn(toast, 'info');
    const base = timelineProps();
    const props: ProjectTimelineProps = { ...base, selection: { ...base.selection, selectedClipId: null, selectedClipIds: [] } };
    renderPage({ element: <ProjectTimeline {...props} />, client: {} });
    const field = document.createElement('input');
    screen.getByRole('region', { name: '时间轴' }).appendChild(field);
    fireEvent.keyDown(field, { key: 'Delete' });
    fireEvent.keyDown(field, { key: 'k', ctrlKey: true });
    expect(info).not.toHaveBeenCalled();
  });

  it('seeks to the clicked point inside the clip so a split can follow at once', () => {
    const props = twoClipProps();
    renderPage({ element: <ProjectTimeline {...props} />, client: {} });
    const later = clipButton(LATER_CLIP);
    vi.spyOn(later, 'getBoundingClientRect').mockReturnValue(
      { left: 100, right: 300, width: 200, top: 0, bottom: 40, height: 40, x: 100, y: 0, toJSON: () => ({}) },
    );

    fireEvent.pointerDown(later, { clientX: 250, pointerId: 1, button: 0 });
    fireEvent.pointerUp(later, { clientX: 250, pointerId: 1 });

    // Three quarters into a 6 s clip that starts at 6 s — inside it, not on its head.
    expect(props.transport.onSeek).toHaveBeenCalledWith(10.5);
  });

  it('redraws a transition handle when only its kind changes', () => {
    const props = timelineProps();
    function KindSwap() {
      const [kind, setKind] = useState<EditorTransitionKind>('fade');
      const clip: TimelineClip = { ...CLIP, transitions: { ...CLIP.transitions, video_out: { kind, duration_seconds: 0.5 } } };
      const [story] = props.project.document.tracks;
      return (
        <>
          <button type="button" onClick={() => setKind('wipe')}>wipe</button>
          <ProjectTimeline
            {...props}
            project={{ ...props.project, document: { ...props.project.document, tracks: [{ ...story!, clips: [clip] }] } }}
          />
        </>
      );
    }
    renderPage({ element: <KindSwap />, client: {} });
    const handle = screen.getByRole('slider', { name: `视频出场转场 ${CLIP.name}` });
    expect(handle.getAttribute('aria-valuetext')).toBe('fade 0.500s');

    fireEvent.click(screen.getByRole('button', { name: 'wipe' }));
    expect(screen.getByRole('slider', { name: `视频出场转场 ${CLIP.name}` }).getAttribute('aria-valuetext')).toBe('wipe 0.500s');
  });

  it('drags clip keyframe diamonds with live readout and commits one Human Edit on pointer-up, plus deletes via Delete key', () => {
    const props = timelineProps();
    const keyedClip: TimelineClip = {
      ...CLIP,
      keyframes: [
        { id: 'kf-x-1', time: 1, property: 'x', value: 10, interpolation: 'linear', in_tangent: 0, out_tangent: 0 },
        { id: 'kf-op-1', time: 1, property: 'opacity', value: 0.5, interpolation: 'linear', in_tangent: 0, out_tangent: 0 },
      ],
    };
    const [story] = props.project.document.tracks;
    renderPage({
      element: <ProjectTimeline
        {...props}
        project={{
          ...props.project,
          document: { ...props.project.document, duration_seconds: 10, tracks: [{ ...story!, clips: [keyedClip] }] },
        }}
      />,
      client: {},
    });

    const diamond = document.querySelector<HTMLElement>('[data-clip-keyframe-time="1"]')!;
    expect(diamond).not.toBeNull();
    fireEvent.pointerDown(diamond, { pointerId: 1, button: 0, clientX: 50 });
    fireEvent.pointerMove(diamond, { pointerId: 1, clientX: 110, shiftKey: true });
    // Live readout appears while dragging, and ZERO commits happen during pointer-move.
    expect(document.querySelector('[data-timeline-keyframe-drag-readout]')).not.toBeNull();
    expect(props.editing.onReplaceClip).not.toHaveBeenCalled();

    fireEvent.pointerUp(diamond, { pointerId: 1, clientX: 110, shiftKey: true });
    expect(document.querySelector('[data-timeline-keyframe-drag-readout]')).toBeNull();
    expect(props.editing.onReplaceClip).toHaveBeenCalledTimes(1);
    const committed = (props.editing.onReplaceClip as ReturnType<typeof vi.fn>).mock.calls[0]![0] as TimelineClip;
    expect(committed.keyframes).toHaveLength(2);
    expect(committed.keyframes[0]!.time).toBeGreaterThan(1);
    expect(committed.keyframes[1]!.time).toBe(committed.keyframes[0]!.time);

    // Pressing Delete on a focused diamond removes the keyframe group without deleting the clip.
    fireEvent.keyDown(diamond, { key: 'Delete' });
    expect(props.editing.onReplaceClip).toHaveBeenCalledTimes(2);
    const afterDelete = (props.editing.onReplaceClip as ReturnType<typeof vi.fn>).mock.calls[1]![0] as TimelineClip;
    expect(afterDelete.keyframes).toEqual([]);
    expect(props.editing.onReplaceTrackClipGroups).not.toHaveBeenCalled();
  });

  it('keeps real DOM focus on a dragged or arrow-nudged keyframe diamond, clears selection on clip body click, and obeys global snapEnabled=false', () => {
    vi.spyOn(HTMLElement.prototype, 'clientWidth', 'get').mockReturnValue(600);
    const baseProps = timelineProps();
    const initialClip: TimelineClip = {
      ...CLIP,
      keyframes: [
        { id: 'kf-a', time: 1, property: 'x', value: 10, interpolation: 'linear', in_tangent: 0, out_tangent: 0 },
        { id: 'kf-b', time: 2, property: 'y', value: 20, interpolation: 'linear', in_tangent: 0, out_tangent: 0 },
      ],
    };
    const onReplaceClipSpy = vi.fn();
    const onReplaceTrackClipGroupsSpy = vi.fn();
    function StatefulTimeline() {
      const [clip, setClip] = useState<TimelineClip>(initialClip);
      const [story] = baseProps.project.document.tracks;
      return (
        <ProjectTimeline
          {...baseProps}
          project={{
            ...baseProps.project,
            document: { ...baseProps.project.document, duration_seconds: 10, tracks: [{ ...story!, clips: [clip] }] },
          }}
          transport={{ ...baseProps.transport, snapEnabled: false }}
          editing={{
            ...baseProps.editing,
            onReplaceClip: (next) => {
              onReplaceClipSpy(next);
              setClip(next);
            },
            onReplaceTrackClipGroups: onReplaceTrackClipGroupsSpy,
          }}
        />
      );
    }
    renderPage({ element: <StatefulTimeline />, client: {} });

    const diamond = document.querySelector<HTMLElement>('[data-clip-keyframe-time="1"]')!;
    fireEvent.pointerDown(diamond, { pointerId: 2, button: 0, clientX: 50 });
    expect(document.activeElement).toBe(diamond);
    // 600px / 10s = 60 px/s -> +55px lands at ~1.917s (5px from kf-b at 2.0s, inside 10px snap threshold).
    // With snapEnabled=false and no Shift, it must NOT snap to 2.0s.
    fireEvent.pointerMove(diamond, { pointerId: 2, clientX: 105 });
    expect(document.querySelector('[data-timeline-keyframe-drag-readout]')?.textContent).not.toContain('吸附');
    fireEvent.pointerUp(diamond, { pointerId: 2, clientX: 105 });
    expect(onReplaceClipSpy).toHaveBeenCalledTimes(1);
    const afterDragTime = (onReplaceClipSpy.mock.calls[0]![0] as TimelineClip).keyframes.find((k) => k.id === 'kf-a')!.time;
    expect(afterDragTime).toBeGreaterThan(1.9);
    expect(afterDragTime).toBeLessThan(2);
    expect(document.activeElement).toBe(document.querySelector(`[data-clip-keyframe-time="${afterDragTime}"]`));

    // Repeated ArrowRight nudges on document.activeElement keep focus on the moved diamond.
    fireEvent.keyDown(document.activeElement!, { key: 'ArrowRight' });
    expect(onReplaceClipSpy).toHaveBeenCalledTimes(2);
    const afterFirstNudge = (onReplaceClipSpy.mock.calls[1]![0] as TimelineClip).keyframes.find((k) => k.id === 'kf-a')!.time;
    expect(afterFirstNudge).toBeCloseTo(afterDragTime + 1 / 60, 4);
    expect(document.activeElement).toBe(document.querySelector(`[data-clip-keyframe-time="${afterFirstNudge}"]`));

    fireEvent.keyDown(document.activeElement!, { key: 'ArrowRight' });
    expect(onReplaceClipSpy).toHaveBeenCalledTimes(3);
    const afterSecondNudge = (onReplaceClipSpy.mock.calls[2]![0] as TimelineClip).keyframes.find((k) => k.id === 'kf-a')!.time;
    expect(afterSecondNudge).toBeCloseTo(afterDragTime + 2 / 60, 4);
    expect(document.activeElement).toBe(document.querySelector(`[data-clip-keyframe-time="${afterSecondNudge}"]`));

    // Pressing Delete on document.activeElement deletes ONLY kf-a, NOT the clip!
    fireEvent.keyDown(document.activeElement!, { key: 'Delete' });
    expect(onReplaceClipSpy).toHaveBeenCalledTimes(4);
    expect((onReplaceClipSpy.mock.calls[3]![0] as TimelineClip).keyframes.map((k) => k.id)).toEqual(['kf-b']);
    expect(onReplaceTrackClipGroupsSpy).not.toHaveBeenCalled();

    // Clicking the clip body clears keyframe selection.
    const remainingDiamond = document.querySelector<HTMLElement>('[data-clip-keyframe-time="2"]')!;
    fireEvent.pointerDown(remainingDiamond, { pointerId: 3, button: 0, clientX: 80 });
    fireEvent.pointerUp(remainingDiamond, { pointerId: 3, clientX: 80 });
    expect(remainingDiamond.getAttribute('data-clip-keyframe-selected')).toBe('true');
    fireEvent.pointerDown(clipButton(CLIP), { pointerId: 4, button: 0, clientX: 20 });
    fireEvent.pointerUp(clipButton(CLIP), { pointerId: 4, clientX: 20 });
    expect(remainingDiamond.getAttribute('data-clip-keyframe-selected')).toBeNull();
  });

  it('auto-creates a matching track when media is dropped onto empty timeline space below existing tracks', () => {
    const props = timelineProps();
    renderPage({ element: <ProjectTimeline {...props} />, client: {} });
    const viewport = screen.getByRole('region', { name: '时间轴内容' });
    vi.spyOn(viewport, 'getBoundingClientRect').mockReturnValue({
      left: 0, right: 600, top: 0, bottom: 300, width: 600, height: 300, x: 0, y: 0, toJSON: () => ({}),
    });
    const emptyZone = document.querySelector<HTMLElement>('[data-timeline-empty-drop-zone]')!;
    expect(emptyZone).not.toBeNull();

    const payload = JSON.stringify({ assetId: 'asset-new', kind: 'audio', durationSeconds: 4 });
    const dataTransfer = {
      types: [PROJECT_MEDIA_DRAG_TYPE],
      dropEffect: 'none',
      getData: (format: string) => (format === PROJECT_MEDIA_DRAG_TYPE ? payload : ''),
    };
    const dragEvent = (type: 'dragover' | 'drop') => {
      const event = new MouseEvent(type, { bubbles: true, cancelable: true, clientX: 350 });
      Object.defineProperty(event, 'dataTransfer', { value: dataTransfer });
      return event;
    };
    fireEvent(emptyZone, dragEvent('dragover'));
    expect(emptyZone.getAttribute('data-timeline-empty-drop-active')).toBe('true');
    expect(screen.getByLabelText('新建音频轨道落点')).toBeTruthy();

    fireEvent(emptyZone, dragEvent('drop'));
    expect(emptyZone.getAttribute('data-timeline-empty-drop-active')).toBeNull();
    expect(props.editing.onDropMediaAsset).toHaveBeenCalledExactlyOnceWith(expect.objectContaining({
      assetId: 'asset-new',
      trackId: null,
      mode: 'overwrite',
    }));
  });

  it('renders headshot, multi-kill, weapon, and player matchup metadata on combat markers', async () => {
    const props = timelineProps(true);
    const track = props.project.document.tracks[0]!;
    const clip: TimelineClip = {
      ...CLIP,
      capture_intent: {
        demo_id: 'match-rich',
        player_id: 'p-niko',
        start_tick: 100,
        end_tick: 2100,
        pre_roll_seconds: 0,
        post_roll_seconds: 0,
        highlight_id: null,
        victim_pov: false,
        camera_keys: [],
        camera_style: 'pov',
        presentation: null,
      },
    };
    const project = {
      ...props.project,
      document: { ...props.project.document, duration_seconds: 10, tracks: [{ ...track, clips: [clip] }] },
    };
    const getTimelineEvents = vi.fn().mockResolvedValue({
      tick_rate: 100,
      players: { 'p-niko': { shots: [1400], kills: [1400, 1600], deaths: [] } },
    });
    const getAnalysis = vi.fn().mockResolvedValue({
      players: [
        { id: 'p-niko', name: 'NiKo' },
        { id: 'p-fallen', name: 'FalleN' },
        { id: 'p-yuurih', name: 'yuurih' },
      ],
      rounds: [{
        number: 1,
        start_tick: 100,
        end_tick: 2100,
        winner: 'CT',
        reason: 'elimination',
        team_a_score: 1,
        team_b_score: 0,
        events: [
          {
            id: 'k1', tick: 1400, seconds: 14, kind: 'kill',
            actor: 'p-niko', target: 'p-fallen', weapon: 'ak47',
            headshot: true, penetrated: false, position: null, detail: {},
          },
          {
            id: 'k2', tick: 1600, seconds: 16, kind: 'kill',
            actor: 'p-niko', target: 'p-yuurih', weapon: 'deagle',
            headshot: false, penetrated: true, position: null, detail: {},
          },
        ],
      }],
    });
    renderPage({
      element: <ProjectTimeline {...props} project={project} />,
      client: { getTimelineEvents, getAnalysis },
    });

    const firstKill = await screen.findByRole('button', { name: /击杀 · 1K · 爆头 · AK-47 · NiKo → FalleN .*Tick 1400/u });
    expect(firstKill.getAttribute('data-combat-headshot')).toBe('true');
    expect(firstKill.getAttribute('data-combat-weapon')).toBe('AK-47');

    const secondKill = await screen.findByRole('button', { name: /击杀 · 2K · 穿墙 · Desert Eagle · NiKo → yuurih .*Tick 1600/u });
    expect(secondKill.getAttribute('data-combat-multikill')).toBe('2K');
    expect(secondKill.getAttribute('data-combat-weapon')).toBe('Desert Eagle');
  });
});
