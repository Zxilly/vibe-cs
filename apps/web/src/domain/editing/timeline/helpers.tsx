import { t } from '@lingui/core/macro';
import { Camera, Captions, Type, Volume2 } from 'lucide-react';
import type { PointerEvent as ReactPointerEvent } from 'react';

import { formatMillisecondTimecode, type rulerTicks } from '../../../design/timeline/timeScale';
import type {
  EditingDocument,
  EditorMarker,
  TimelineClip,
  TimelineClipMaterializationState,
  TimelineTrack,
} from '../../../shared/desktop/dto';
import { resolveTimelineMaterial } from '../timelineMaterial';
import type { TimelineClipboard } from '../timelinePaste';
import { timelineTrackLayout } from '../timelineTrackLayout';
import { canRollTimelineEdit, canSlideTimelineClip, MIN_CLIP_GAIN_DB } from '../timelineInteraction';
import type { RenderedTrack, RollingEditPoint, SlideEditTriple } from './types';

export function defaultTrackHeight(track: RenderedTrack): number {
  if (track.kind === 'video') return 84;
  if (track.kind === 'audio') return 64;
  return 52;
}

export function timelineClipMaterialState(
  clip: TimelineClip,
  deliveryState: TimelineClipMaterializationState | undefined,
): 'planned' | 'recorded' | 'stale' {
  if (deliveryState === 'stale') return 'stale';
  if (deliveryState === 'unbound' || deliveryState === 'unrecorded') return 'planned';
  return resolveTimelineMaterial(clip.material, clip.placement).state;
}

export function buildRenderedTracks(document: EditingDocument): RenderedTrack[] {
  return timelineTrackLayout(document).map((row) => ({
    ...row,
    label: row.derivedAudio ? t`${row.track.name} 音频` : row.track.name,
    ariaLabel: row.derivedAudio ? t`${row.track.name} 音频` : row.track.name,
    clips: row.track.clips,
    controls: row.kind,
    icon: row.kind === 'audio'
      ? <Volume2 className="size-4" />
      : row.kind === 'caption'
        ? <Captions className="size-4" />
        : row.kind === 'text'
          ? <Type className="size-4" />
          : <Camera className="size-4" />,
  }));
}

export function timelineDurationWithTrack(
  document: EditingDocument,
  trackId: string,
  replacementClips: readonly TimelineClip[],
): number {
  return document.tracks.flatMap((track) => track.id === trackId ? replacementClips : track.clips)
    .filter((clip) => clip.placement.enabled)
    .reduce((duration, clip) => Math.max(duration, clip.placement.start + clip.placement.duration), 0);
}

export function timelineClipsEqual(
  current: readonly TimelineClip[],
  replacement: readonly TimelineClip[],
): boolean {
  return current.length === replacement.length
    && current.every((clip, index) => JSON.stringify(clip) === JSON.stringify(replacement[index]));
}

export function timelineClipboardFromSelection(
  groups: readonly { readonly track: TimelineTrack; readonly clips: readonly TimelineClip[] }[],
): TimelineClipboard | null {
  const clips = groups.flatMap((group) => group.clips);
  if (clips.length === 0) return null;
  const originTime = Math.min(...clips.map((clip) => clip.placement.start));
  return {
    originTime,
    duration: Math.max(...clips.map((clip) => clip.placement.start + clip.placement.duration)) - originTime,
    groups: groups.map(({ track, clips: selected }) => ({
      trackId: track.id,
      trackKind: track.kind,
      clips: selected,
    })),
  };
}

export function rollingEditPoints(clips: readonly TimelineClip[], fps: number): RollingEditPoint[] {
  const ordered = clips.toSorted((left, right) => left.placement.start - right.placement.start);
  const points: RollingEditPoint[] = [];
  for (let index = 0; index < ordered.length - 1; index += 1) {
    const left = ordered[index]!;
    const right = ordered[index + 1]!;
    if (canRollTimelineEdit(left, right, fps)) points.push({ left, right });
  }
  return points;
}

export function slideEditTriples(clips: readonly TimelineClip[], fps: number): SlideEditTriple[] {
  const ordered = clips.toSorted((left, right) => left.placement.start - right.placement.start);
  const triples: SlideEditTriple[] = [];
  for (let index = 1; index < ordered.length - 1; index += 1) {
    const previous = ordered[index - 1]!;
    const clip = ordered[index]!;
    const next = ordered[index + 1]!;
    if (canSlideTimelineClip(previous, clip, next, fps)) triples.push({ previous, clip, next });
  }
  return triples;
}

export function formatGainDb(db: number): string {
  if (db <= MIN_CLIP_GAIN_DB + 1e-6) return '−∞ dB';
  return `${db >= 0 ? '+' : ''}${db.toFixed(1)} dB`;
}

export function formatSignedTimelineDelta(seconds: number): string {
  return `${seconds >= 0 ? '+' : '−'}${formatMillisecondTimecode(Math.abs(seconds))}`;
}

export function formatSeconds(seconds: number): string {
  return `${seconds.toFixed(3)}s`;
}

export function formatSignedSeconds(seconds: number): string {
  return `${seconds >= 0 ? '+' : ''}${seconds.toFixed(3)}s`;
}

export function formatPan(value: number): string {
  if (Math.abs(value) < 0.005) return 'C';
  return `${value < 0 ? 'L' : 'R'}${Math.round(Math.abs(value) * 100)}`;
}

export function markerKindLabel(kind: EditorMarker['kind']): string {
  if (kind === 'chapter') return t`章节`;
  if (kind === 'segmentation') return t`分段`;
  return t`评论`;
}

export function TimelineGrid({ ticks }: { readonly ticks: ReturnType<typeof rulerTicks> }) {
  return <>{ticks.filter((tick) => tick.major).map((tick) => <span key={`grid:${tick.time}`} className="pointer-events-none absolute inset-y-0 border-l border-divider" style={{ left: tick.px }} aria-hidden="true" />)}</>;
}

/** Where a press landed along the pressed clip, 0–1; 0 when it has no width. */
export function pressFraction(event: ReactPointerEvent<HTMLElement>): number {
  const bounds = event.currentTarget.getBoundingClientRect();
  if (bounds.width <= 0) return 0;
  return Math.min(1, Math.max(0, (event.clientX - bounds.left) / bounds.width));
}

export function clampContextMenuPosition(
  x: number,
  y: number,
  width: number,
  height: number,
): { readonly left: number; readonly top: number } {
  const margin = 8;
  const viewportWidth = globalThis.innerWidth || 1024;
  const viewportHeight = globalThis.innerHeight || 768;
  const left = Math.max(margin, Math.min(x, viewportWidth - width - margin));
  const fitsBelow = y + height + margin <= viewportHeight;
  const top = fitsBelow
    ? Math.max(margin, y)
    : Math.max(margin, Math.min(y - height, viewportHeight - height - margin));
  return { left, top };
}
