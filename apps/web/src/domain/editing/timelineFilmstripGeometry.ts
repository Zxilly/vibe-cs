import type { CaptureIntent, TimelineClip } from '../../shared/desktop/dto';
import { captureStartTick } from './timeline/interactionSpeed';
import { clipSourceTimeAtLocalTime } from './timelineInteraction';

const MIN_FILMSTRIP_TRACK_HEIGHT = 48;
const MIN_TILE_WIDTH = 56;
const MAX_TILE_WIDTH = 128;
const TILE_ASPECT_RATIO = 16 / 9;
const FALLBACK_DEMO_TICK_RATE = 64;
const DEMO_THUMBNAIL_TICK_BUCKET = 16;

export interface TimelineFilmstripTile {
  readonly index: number;
  readonly leftPx: number;
  readonly widthPx: number;
  readonly sourceTime: number;
}

export type TimelineThumbnailMode = 'none' | 'head' | 'head_tail' | 'frames';

export interface TimelineFilmstripViewportSpan {
  readonly leftPx: number;
  readonly widthPx: number;
}

/** Quantized Demo tick corresponding to a clip source-time offset. */
export function demoFilmstripTickForSourceTime(
  intent: CaptureIntent,
  sourceTimeSeconds: number,
  tickRate: number = FALLBACK_DEMO_TICK_RATE,
): number {
  const rate = Number.isFinite(tickRate) && tickRate > 0 ? tickRate : FALLBACK_DEMO_TICK_RATE;
  const rawTick = Math.max(0, Math.round(captureStartTick(intent, rate) + sourceTimeSeconds * rate));
  return Math.floor(rawTick / DEMO_THUMBNAIL_TICK_BUCKET) * DEMO_THUMBNAIL_TICK_BUCKET;
}

/** Compact deterministic fingerprint for Demo clip camera settings/keys. */
export function demoFilmstripCameraFingerprint(intent: CaptureIntent): string {
  const parts = [
    intent.camera_style,
    intent.player_id,
    String(intent.start_tick),
    String(Math.round(intent.pre_roll_seconds * 10)),
  ];
  for (const key of intent.camera_keys) {
    parts.push(
      `${key.tick}:${Math.round(key.x)}:${Math.round(key.y)}:${Math.round(key.z)}:${Math.round(key.yaw)}:${Math.round(key.pitch)}:${Math.round(key.fov)}`,
    );
  }
  let hash = 2166136261;
  const serialized = parts.join('|');
  for (let index = 0; index < serialized.length; index += 1) {
    hash ^= serialized.charCodeAt(index);
    hash = Math.imul(hash, 16777619);
  }
  return `cam_${(hash >>> 0).toString(16)}`;
}

/**
 * Visible horizontal span of a clip within the viewport so a zoomed-in long
 * clip only allocates a viewport-sized Canvas 2D backing store.
 */
export function timelineFilmstripViewportSpan(
  tiles: readonly TimelineFilmstripTile[],
  clipWidthPx: number,
): TimelineFilmstripViewportSpan | null {
  if (tiles.length === 0 || clipWidthPx <= 0) return null;
  let minLeft = Number.POSITIVE_INFINITY;
  let maxRight = 0;
  for (const tile of tiles) {
    if (tile.leftPx < minLeft) minLeft = tile.leftPx;
    const right = tile.leftPx + tile.widthPx;
    if (right > maxRight) maxRight = right;
  }
  const leftPx = Math.max(0, Math.floor(minLeft));
  const rightPx = Math.min(Math.ceil(clipWidthPx), Math.ceil(maxRight));
  const widthPx = Math.max(0, rightPx - leftPx);
  return widthPx > 0 ? { leftPx, widthPx } : null;
}

interface TimelineFilmstripInput {
  readonly clip: TimelineClip;
  readonly clipLeftPx: number;
  readonly clipWidthPx: number;
  readonly trackHeightPx: number;
  readonly bodyTop: number;
  readonly viewportStartPx: number;
  readonly viewportEndPx: number;
  readonly fps: number;
  readonly mode: TimelineThumbnailMode;
}

/**
 * Premiere-style thumbnail geometry for one video clip. The caller supplies a
 * padded visible window, so long clips create only the image nodes that can be
 * seen while stable URLs let the browser cache decoded thumbnails by frame.
 */
export function timelineFilmstripTiles({
  clip,
  clipLeftPx,
  clipWidthPx,
  trackHeightPx,
  bodyTop,
  viewportStartPx,
  viewportEndPx,
  fps,
  mode,
}: TimelineFilmstripInput): TimelineFilmstripTile[] {
  if (mode === 'none' || trackHeightPx < MIN_FILMSTRIP_TRACK_HEIGHT || clipWidthPx <= 0) return [];

  const imageHeight = Math.max(1, trackHeightPx - bodyTop - 4);
  const tileWidth = Math.min(MAX_TILE_WIDTH, Math.max(MIN_TILE_WIDTH, imageHeight * TILE_ASPECT_RATIO));
  const tileCount = mode === 'frames' ? Math.max(1, Math.ceil(clipWidthPx / tileWidth)) : 1;
  const visibleStart = Math.max(0, viewportStartPx - clipLeftPx);
  const visibleEnd = Math.min(clipWidthPx, viewportEndPx - clipLeftPx);
  if (visibleEnd <= 0 || visibleStart >= clipWidthPx || visibleEnd <= visibleStart) return [];

  const frame = 1 / Math.max(1, fps);
  if (mode === 'head' || mode === 'head_tail') {
    const candidates = [{
      index: 0,
      leftPx: 0,
      widthPx: Math.min(tileWidth, clipWidthPx),
      sourceTime: Math.round(clipSourceTimeAtLocalTime(clip, 0) * fps) / fps,
    }];
    if (mode === 'head_tail' && clipWidthPx >= tileWidth * 1.5) {
      candidates.push({
        index: 1,
        leftPx: Math.max(0, clipWidthPx - tileWidth),
        widthPx: Math.min(tileWidth, clipWidthPx),
        sourceTime: Math.round(clipSourceTimeAtLocalTime(clip, Math.max(0, clip.placement.duration - frame)) * fps) / fps,
      });
    }
    return candidates.filter((tile) => tile.leftPx + tile.widthPx > visibleStart && tile.leftPx < visibleEnd);
  }

  const firstIndex = Math.max(0, Math.floor(visibleStart / tileWidth) - 1);
  const lastIndex = Math.min(tileCount - 1, Math.ceil(visibleEnd / tileWidth));
  const tiles: TimelineFilmstripTile[] = [];
  for (let index = firstIndex; index <= lastIndex; index += 1) {
    const leftPx = index * tileWidth;
    const localTime = Math.min(
      Math.max(0, clip.placement.duration - frame),
      index / tileCount * clip.placement.duration,
    );
    const sourceTime = Math.round(clipSourceTimeAtLocalTime(clip, localTime) * fps) / fps;
    tiles.push({
      index,
      leftPx,
      widthPx: Math.min(tileWidth, clipWidthPx - leftPx),
      sourceTime,
    });
  }
  return tiles;
}
