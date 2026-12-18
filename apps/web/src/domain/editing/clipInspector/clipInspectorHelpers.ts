import { t } from '@lingui/core/macro';

import {
  DEFAULT_EDITOR_TEXT_COLOR,
  parseTimelinePosition,
  TIME_EPSILON,
} from '../../../design/timeline';
import type { EditorKeyframeProperty, TimelineClip } from '../../../shared/desktop/dto';
import {
  clipMediaDuration,
  MAX_TIMELINE_CLIP_SPEED,
  MIN_TIMELINE_CLIP_SPEED,
  rateStretchTimelineClip,
  trimTimelineClip,
} from '../timelineInteraction';

export function updateCaptureIntent(
  clip: TimelineClip,
  update: Partial<NonNullable<TimelineClip['capture_intent']>>,
): TimelineClip {
  if (clip.capture_intent === null) return clip;
  return { ...clip, capture_intent: { ...clip.capture_intent, ...update } };
}

export function htmlColorInputValue(color: string, fallback: string): string {
  if (/^#[0-9A-F]{6}$/iu.test(color)) return color.toUpperCase();
  const named = color.trim().toLowerCase();
  const digit = (named === 'white' || (named !== 'black' && fallback === DEFAULT_EDITOR_TEXT_COLOR)) ? 'F' : '0';
  return `#${digit.repeat(6)}`;
}

export function parseInspectorNumber(text: string): number | null {
  const value = Number(text.trim());
  return text.trim() === '' || !Number.isFinite(value) ? null : value;
}

/**
 * Moves one source point through the Timeline trim of the edge it owns — the
 * head for In (Out when reversed) — so the Inspector and a dragged trim share
 * clamps and frame snapping. Returns the reason when the point cannot land.
 */
export function trimClipSourcePoint(
  clip: TimelineClip,
  field: 'source_in' | 'source_out',
  text: string,
  fps: number,
): TimelineClip | string {
  const seconds = parseTimelinePosition(text, fps, 'timecode');
  if (seconds === null) return t`请输入 时:分:秒:帧 时间码`;
  const placement = clip.placement;
  if (field === 'source_in' && seconds >= placement.source_out) return t`入点须早于出点`;
  if (field === 'source_out' && seconds <= placement.source_in) return t`出点须晚于入点`;
  const mediaDuration = clipMediaDuration(clip);
  if (mediaDuration !== null && seconds > mediaDuration + TIME_EPSILON) return t`超出源素材时长`;
  const edge = (field === 'source_in') === !placement.reverse ? 'start' : 'end';
  const timelineDelta = (placement.reverse ? -1 : 1) * (seconds - placement[field]) / placement.speed;
  const edgeTime = edge === 'start' ? placement.start : placement.start + placement.duration;
  const next = trimTimelineClip(clip, edge, edgeTime + timelineDelta, fps, mediaDuration);
  const tolerance = placement.speed / Math.max(1, fps) / 2 + TIME_EPSILON;
  return Math.abs(next.placement[field] - seconds) > tolerance ? t`超出可调整范围` : next;
}

/** Signed speed: a negative value plays the clip in reverse at that magnitude. */
export function stretchClipSpeed(clip: TimelineClip, text: string, fps: number): TimelineClip | string {
  const value = parseInspectorNumber(text);
  if (value === null) return t`请输入数字`;
  const speed = Math.abs(value);
  if (speed < MIN_TIMELINE_CLIP_SPEED || speed > MAX_TIMELINE_CLIP_SPEED) {
    return t`速度须在 ${MIN_TIMELINE_CLIP_SPEED}–${MAX_TIMELINE_CLIP_SPEED} 倍之间`;
  }
  const placement = clip.placement;
  const sourceDuration = placement.source_out - placement.source_in;
  const stretched = rateStretchTimelineClip(clip, 'end', placement.start + sourceDuration / speed, fps);
  return { ...stretched, placement: { ...stretched.placement, reverse: value < 0 } };
}

export function effectLabel(kind: string): string {
  switch (kind) {
    case 'color_adjust': return t`颜色调整`;
    case 'grayscale': return t`黑白`;
    case 'blur': return t`模糊`;
    default: return kind;
  }
}

export function keyframePropertyLabel(property: EditorKeyframeProperty): string {
  switch (property) {
    case 'x': return t`位置 X`;
    case 'y': return t`位置 Y`;
    case 'scale_x': return t`水平缩放`;
    case 'scale_y': return t`垂直缩放`;
    case 'rotation': return t`旋转`;
    case 'opacity': return t`透明度`;
    case 'volume': return t`音量`;
    case 'pan': return t`声像`;
  }
}

export function effectParameterLabel(key: string): string {
  switch (key) {
    case 'brightness': return t`亮度`;
    case 'contrast': return t`对比度`;
    case 'saturation': return t`饱和度`;
    case 'radius': return t`半径`;
    default: return key;
  }
}

type CapturePresentation = NonNullable<NonNullable<TimelineClip['capture_intent']>['presentation']>;

/** Mirrors `RecordingPresentation::default()` in the domain crate. */
export const DEFAULT_CAPTURE_PRESENTATION: CapturePresentation = {
  camera_fov: 90,
  viewmodel_fov: 68,
  flash_alpha: 255,
  show_hud: true,
  show_radar: true,
  voice: 'all_players',
};
/** `RECORDING_CAMERA_FOV_MIN..=MAX`; POV shots only. */
export const CAPTURE_CAMERA_FOV_RANGE = { min: 60, max: 140 } as const;
/** `RECORDING_VIEWMODEL_FOV_MIN..=MAX`; POV shots only. */
export const CAPTURE_VIEWMODEL_FOV_RANGE = { min: 54, max: 68 } as const;

/** Overrides per-shot presentation; a `null` presentation expands from the neutral defaults first. */
export function updateCapturePresentation(clip: TimelineClip, update: Partial<CapturePresentation>): TimelineClip {
  if (clip.capture_intent === null) return clip;
  return updateCaptureIntent(clip, {
    presentation: { ...(clip.capture_intent.presentation ?? DEFAULT_CAPTURE_PRESENTATION), ...update },
  });
}

export interface CaptureTargetOption {
  readonly id: string;
  readonly name: string;
}

/** Demo roster (analysis player ids are SteamID64s) as POV targets; the current SteamID64 stays selectable when the analysis is missing or lacks it. */
export function captureTargetOptions(
  currentId: string,
  players: readonly CaptureTargetOption[] | undefined,
): readonly CaptureTargetOption[] {
  const options = (players ?? []).map(({ id, name }) => ({ id, name }));
  return options.some((option) => option.id === currentId) ? options : [{ id: currentId, name: '' }, ...options];
}
