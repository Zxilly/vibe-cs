import type { TimelineClip, TimelineTrack } from '../../../shared/desktop/dto';
import {
  moveFreeClipGroup,
  moveRippleClip,
  moveRippleClipGroup,
  rippleTrimTrackClip,
  trimFreeClipGroup,
  trimRippleClip,
  trimRippleClipGroup,
} from '../timelineEditing';
import {
  constrainClipGroupSlipDelta,
  constrainClipGroupTrimDelta,
  slideTimelineClip,
  slipTimelineClip,
} from '../timelineInteraction';
import type { SlideEditTriple, TimelineClipReplaceMode } from './types';

export interface ResolveTrackClipReplaceArgs {
  readonly track: TimelineTrack;
  readonly storyTrackId: string;
  readonly fps: number;
  readonly replacement: TimelineClip;
  readonly mode: TimelineClipReplaceMode;
  readonly selectedClipIds: ReadonlySet<string>;
  readonly selectedTrackGroups: readonly { readonly track: TimelineTrack; readonly clips: readonly TimelineClip[] }[];
  readonly slidePoints: readonly SlideEditTriple[];
  readonly onSeek: (seconds: number) => void;
  readonly onReplaceClip: (clip: TimelineClip) => void;
  readonly commitTrackClips: (clips: readonly TimelineClip[]) => boolean;
  readonly commitTrackClipGroups: (
    groups: readonly { readonly trackId: string; readonly clips: readonly TimelineClip[] }[],
  ) => boolean;
}

export function resolveTrackClipReplace({
  track,
  storyTrackId,
  fps,
  replacement,
  mode,
  selectedClipIds,
  selectedTrackGroups,
  slidePoints,
  onSeek,
  onReplaceClip,
  commitTrackClips,
  commitTrackClipGroups,
}: ResolveTrackClipReplaceArgs): boolean {
  if (mode === 'slip') {
    const original = track.clips.find((candidate) => candidate.id === replacement.id);
    if (original === undefined) return false;
    const selected = selectedClipIds.has(replacement.id)
      ? selectedTrackGroups.flatMap((group) => group.clips)
      : [original];
    const delta = constrainClipGroupSlipDelta(
      selected,
      replacement.placement.source_in - original.placement.source_in,
      fps,
    );
    if (Math.abs(delta) <= 1e-9) return false;
    if (selected.length === 1) {
      onReplaceClip(slipTimelineClip(original, delta, fps));
      return true;
    }
    return commitTrackClipGroups(selectedTrackGroups.map((group) => {
      const ids = new Set(group.clips.map((candidate) => candidate.id));
      return {
        trackId: group.track.id,
        clips: group.track.clips.map((candidate) => ids.has(candidate.id)
          ? slipTimelineClip(candidate, delta, fps)
          : candidate),
      };
    }));
  }
  if (mode === 'slide') {
    const point = slidePoints.find((candidate) => candidate.clip.id === replacement.id);
    if (point === undefined) return false;
    const edit = slideTimelineClip(point.previous, point.clip, point.next, replacement.placement.start, fps);
    if (edit === null || Math.abs(edit.delta) <= 1e-9) return false;
    onSeek(edit.clip.placement.start);
    return commitTrackClips(track.clips.map((candidate) => {
      if (candidate.id === edit.previous.id) return edit.previous;
      if (candidate.id === edit.clip.id) return edit.clip;
      if (candidate.id === edit.next.id) return edit.next;
      return candidate;
    }));
  }
  if (mode === 'rate_start' || mode === 'rate_end' || mode === 'speed_remap') {
    if (track.id === storyTrackId) {
      return commitTrackClips(trimRippleClip(track.clips, replacement));
    }
    onReplaceClip(replacement);
    return true;
  }
  if (mode === 'ripple_start' || mode === 'ripple_end') {
    const edge = mode === 'ripple_start' ? 'start' : 'end';
    return commitTrackClips(track.id === storyTrackId
      ? trimRippleClip(track.clips, replacement)
      : rippleTrimTrackClip(track.clips, replacement, edge));
  }
  if ((mode === 'start' || mode === 'end')
    && selectedClipIds.has(replacement.id)
    && selectedTrackGroups.reduce((total, group) => total + group.clips.length, 0) > 1) {
    const original = track.clips.find((candidate) => candidate.id === replacement.id);
    if (original === undefined) return false;
    const requestedDelta = mode === 'start'
      ? replacement.placement.start - original.placement.start
      : replacement.placement.duration - original.placement.duration;
    const allSelected = selectedTrackGroups.flatMap((group) => group.clips);
    const delta = constrainClipGroupTrimDelta(allSelected, mode, requestedDelta, fps);
    return commitTrackClipGroups(selectedTrackGroups.map((group) => {
      const ids = new Set(group.clips.map((candidate) => candidate.id));
      return {
        trackId: group.track.id,
        clips: group.track.id === storyTrackId
          ? trimRippleClipGroup(group.track.clips, ids, mode, delta, fps)
          : trimFreeClipGroup(group.track.clips, ids, mode, delta, fps),
      };
    }));
  }
  if (mode === 'move'
    && selectedClipIds.has(replacement.id)
    && selectedTrackGroups.length > 1) {
    const original = track.clips.find((candidate) => candidate.id === replacement.id);
    if (original === undefined) return false;
    const requestedDelta = replacement.placement.start - original.placement.start;
    const minimumSelectedStart = Math.min(...selectedTrackGroups.flatMap((group) => group.clips.map((candidate) => candidate.placement.start)));
    const delta = Math.max(requestedDelta, -minimumSelectedStart);
    return commitTrackClipGroups(selectedTrackGroups.map((group) => {
      const ids = new Set(group.clips.map((candidate) => candidate.id));
      const anchor = group.clips[0]!;
      return {
        trackId: group.track.id,
        clips: group.track.id === storyTrackId
          ? moveRippleClipGroup(group.track.clips, ids, anchor.id, anchor.placement.start + delta)
          : moveFreeClipGroup(group.track.clips, ids, anchor.id, anchor.placement.start + delta, fps),
      };
    }));
  }
  if (mode === 'volume' || mode === 'transition' || mode === 'keyframes') {
    onReplaceClip(replacement);
    return true;
  }
  const selectedOnTrack = new Set(track.clips
    .filter((candidate) => selectedClipIds.has(candidate.id))
    .map((candidate) => candidate.id));
  if (mode === 'move' && selectedOnTrack.has(replacement.id) && selectedOnTrack.size > 1) {
    return commitTrackClips(
      track.id === storyTrackId
        ? moveRippleClipGroup(track.clips, selectedOnTrack, replacement.id, replacement.placement.start)
        : moveFreeClipGroup(track.clips, selectedOnTrack, replacement.id, replacement.placement.start, fps),
    );
  }
  if (track.id !== storyTrackId) {
    onReplaceClip(replacement);
    return true;
  }
  const clips = mode === 'move'
    ? moveRippleClip(track.clips, replacement.id, replacement.placement.start)
    : trimRippleClip(track.clips, replacement);
  return commitTrackClips(clips);
}
