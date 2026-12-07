import { useEffect, useState } from 'react';

import type { TimelineClip, TimelineTrack } from '../../../shared/desktop/dto';
import { rippleTrimTrackClip, trimRippleClip } from '../timelineEditing';
import {
  clipMediaDuration,
  constrainClipGroupSlipDelta,
  rateStretchTimelineClip,
  type rollTimelineEdit,
  slideTimelineClip,
  slipTimelineClip,
  trimTimelineClip,
  type TimelineRollingPreview,
  type TimelineSlidePreview,
} from '../timelineInteraction';
import type { TimelineEditTool } from '../TimelineToolStrip';
import type { SlideEditTriple } from './types';

export function useTrackRowPreviews({
  track,
  storyTrackId,
  fps,
  editTool,
  selectedClipIds,
  selectedTrackGroups,
  slidePoints,
  onSeek,
  onPreviewClips,
  onPreviewRollingEdit,
  onPreviewSlideEdit,
  onPreviewDuration,
  commitTrackClips,
}: {
  readonly track: TimelineTrack;
  readonly storyTrackId: string;
  readonly fps: number;
  readonly editTool: TimelineEditTool;
  readonly selectedClipIds: ReadonlySet<string>;
  readonly selectedTrackGroups: readonly { readonly track: TimelineTrack; readonly clips: readonly TimelineClip[] }[];
  readonly slidePoints: readonly SlideEditTriple[];
  readonly onSeek: (seconds: number) => void;
  readonly onPreviewClips: (clips: readonly TimelineClip[]) => void;
  readonly onPreviewRollingEdit: (preview: TimelineRollingPreview | null) => void;
  readonly onPreviewSlideEdit: (preview: TimelineSlidePreview | null) => void;
  readonly onPreviewDuration: (clips: readonly TimelineClip[] | null) => void;
  readonly commitTrackClips: (clips: readonly TimelineClip[]) => boolean;
}) {
  const [rollingDrafts, setRollingDrafts] = useState<ReadonlyMap<string, TimelineClip>>(new Map());
  const [rippleDrafts, setRippleDrafts] = useState<ReadonlyMap<string, TimelineClip>>(new Map());
  const [rateDrafts, setRateDrafts] = useState<ReadonlyMap<string, TimelineClip>>(new Map());
  const [slideDrafts, setSlideDrafts] = useState<ReadonlyMap<string, TimelineClip>>(new Map());

  useEffect(() => {
    // oxlint-disable-next-line react/set-state-in-effect -- discards the ripple drafts when another edit tool is chosen
    if (editTool !== 'ripple' && rippleDrafts.size > 0) setRippleDrafts(new Map());
  }, [editTool, rippleDrafts.size]);
  useEffect(() => {
    // oxlint-disable-next-line react/set-state-in-effect -- discards the rolling drafts when another edit tool is chosen
    if (editTool !== 'rolling' && rollingDrafts.size > 0) setRollingDrafts(new Map());
  }, [editTool, rollingDrafts.size]);
  useEffect(() => {
    // oxlint-disable-next-line react/set-state-in-effect -- discards the rate drafts when another edit tool is chosen
    if (editTool !== 'rate' && rateDrafts.size > 0) setRateDrafts(new Map());
  }, [editTool, rateDrafts.size]);
  useEffect(() => {
    // oxlint-disable-next-line react/set-state-in-effect -- discards the slide drafts when another edit tool is chosen
    if (editTool !== 'slide' && slideDrafts.size > 0) setSlideDrafts(new Map());
  }, [editTool, slideDrafts.size]);

  const previewSlip = (clip: TimelineClip, requestedSourceDelta: number) => {
    const selected = selectedClipIds.has(clip.id)
      ? selectedTrackGroups.flatMap((group) => group.clips)
      : [clip];
    const delta = constrainClipGroupSlipDelta(selected, requestedSourceDelta, fps);
    const previews = selected.map((candidate) => slipTimelineClip(candidate, delta, fps));
    onPreviewClips(previews);
    return previews.find((candidate) => candidate.id === clip.id) ?? clip;
  };
  const previewRolling = (edit: NonNullable<ReturnType<typeof rollTimelineEdit>>) => {
    setRollingDrafts(new Map([[edit.left.id, edit.left], [edit.right.id, edit.right]]));
    onPreviewClips([edit.left, edit.right]);
    onPreviewRollingEdit({ leftClipId: edit.left.id, rightClipId: edit.right.id, editTime: edit.editTime });
  };
  const previewRateStretch = (clip: TimelineClip, edge: 'start' | 'end', timelineTime: number) => {
    const replacement = rateStretchTimelineClip(clip, edge, timelineTime, fps);
    const clips = track.id === storyTrackId
      ? trimRippleClip(track.clips, replacement)
      : track.clips.map((candidate) => candidate.id === replacement.id ? replacement : candidate);
    setRateDrafts(new Map(clips.map((candidate) => [candidate.id, candidate])));
    onPreviewClips(track.id === storyTrackId ? clips : [replacement]);
    onPreviewDuration(clips);
    return replacement;
  };
  const previewRipple = (clip: TimelineClip, edge: 'start' | 'end', timelineTime: number) => {
    const replacement = trimTimelineClip(clip, edge, timelineTime, fps, clipMediaDuration(clip));
    const clips = track.id === storyTrackId
      ? trimRippleClip(track.clips, replacement)
      : rippleTrimTrackClip(track.clips, replacement, edge);
    setRippleDrafts(new Map(clips.map((candidate) => [candidate.id, candidate])));
    onPreviewClips(clips);
    onPreviewDuration(clips);
    return replacement;
  };
  const clearRipplePreview = () => {
    setRippleDrafts(new Map());
    onPreviewClips([]);
    onPreviewDuration(null);
  };
  const clearRatePreview = () => {
    setRateDrafts(new Map());
    onPreviewClips([]);
    onPreviewDuration(null);
  };
  const previewSlide = (clip: TimelineClip, requestedStart: number) => {
    const point = slidePoints.find((candidate) => candidate.clip.id === clip.id);
    if (point === undefined) return clip;
    const edit = slideTimelineClip(point.previous, point.clip, point.next, requestedStart, fps);
    if (edit === null) return clip;
    const drafts = new Map([
      [edit.previous.id, edit.previous],
      [edit.clip.id, edit.clip],
      [edit.next.id, edit.next],
    ]);
    setSlideDrafts(drafts);
    onPreviewClips([edit.previous, edit.clip, edit.next]);
    onPreviewSlideEdit({
      previousClipId: edit.previous.id,
      clipId: edit.clip.id,
      nextClipId: edit.next.id,
      startTime: edit.clip.placement.start,
    });
    return edit.clip;
  };
  const clearSlidePreview = () => {
    setSlideDrafts(new Map());
    onPreviewClips([]);
    onPreviewSlideEdit(null);
  };
  const clearRollingPreview = () => {
    setRollingDrafts(new Map());
    onPreviewClips([]);
    onPreviewRollingEdit(null);
  };
  const commitRolling = (edit: NonNullable<ReturnType<typeof rollTimelineEdit>>) => {
    onSeek(edit.editTime);
    clearRollingPreview();
    if (Math.abs(edit.delta) <= 1e-9) return;
    commitTrackClips(track.clips.map((clip) => {
      if (clip.id === edit.left.id) return edit.left;
      if (clip.id === edit.right.id) return edit.right;
      return clip;
    }));
  };
  const clearAllPreviews = () => {
    clearRipplePreview();
    clearRatePreview();
    onPreviewRollingEdit(null);
    clearSlidePreview();
  };

  return {
    rollingDrafts,
    rippleDrafts,
    rateDrafts,
    slideDrafts,
    previewSlip,
    previewRolling,
    previewRateStretch,
    previewRipple,
    previewSlide,
    clearRollingPreview,
    commitRolling,
    clearAllPreviews,
  };
}
