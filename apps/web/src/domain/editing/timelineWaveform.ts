import type { TimelineClip } from '../../shared/desktop/dto';
import { evaluateClipKeyframeProperty } from './keyframeEditing';
import { clipAudioFadeFactor, clipSourceTimeAtLocalTime } from './timelineInteraction';

/** Quietest bar opacity that remains legible against the timeline audio clip surface. */
const LOUDNESS_OPACITY_FLOOR = 0.64;
const LOUDNESS_OPACITY_SPAN = 1 - LOUDNESS_OPACITY_FLOOR;
const FADE_GHOST_OPACITY = 0.27;
const PEAK_CLIP_THRESHOLD = 0.98;
const BAR_STEP_PX = 2.5;

export interface TimelineWaveformSample {
  /** Normalized peak in [0, 1] relative to the clip's source peak ceiling. */
  readonly amplitude: number;
  /** Audio fade envelope gain in [0, 1] at this bar's local timeline position. */
  readonly fadeGain: number;
  /** True when effective gain-adjusted peak meets or exceeds digital full scale. */
  readonly clipped: boolean;
}

/** Peak is 0–1 against the file's own maximum. Hotter peaks paint more opaque. */
export function loudnessToOpacity(peak: number): number {
  if (!Number.isFinite(peak)) return LOUDNESS_OPACITY_FLOOR;
  const clamped = Math.min(1, Math.max(0, peak));
  return LOUDNESS_OPACITY_FLOOR + LOUDNESS_OPACITY_SPAN * clamped;
}

/** Pool source peaks within each visible bar. Keep the scale stable across trims and splits. */
export function timelineWaveformBars(clip: TimelineClip, peaks: readonly number[], width: number): number[] {
  const { material, placement } = clip;
  if (material.kind !== 'asset' && material.kind !== 'take') return [];
  if (!peaks.length || !material.media_duration_seconds || placement.frame_hold_source_time !== null) return [];
  const bucketsPerSecond = peaks.length / material.media_duration_seconds;
  const count = Math.min(peaks.length, Math.max(1, Math.ceil(width / 2)));
  const ceiling = Math.max(0.05, ...peaks);
  const boundary = (index: number) => clipSourceTimeAtLocalTime(clip, placement.duration * index / count) * bucketsPerSecond;
  let previous = boundary(0);
  return Array.from({ length: count }, (_, i) => {
    const next = boundary(i + 1);
    const end = Math.min(peaks.length, Math.ceil(Math.max(previous, next)));
    let peak = 0;
    for (let j = Math.floor(Math.min(previous, next)); j < end; j++) {
      peak = Math.max(peak, peaks[j] ?? 0);
    }
    previous = next;
    return peak / ceiling;
  });
}

/**
 * Pool source peaks with per-bar fade envelope gain and peak clipping metadata
 * for DPR-aware Canvas 2D rendering.
 */
export function timelineWaveformSamples(
  clip: TimelineClip,
  peaks: readonly number[],
  widthPx: number,
): TimelineWaveformSample[] {
  const { material, placement } = clip;
  if (material.kind !== 'asset' && material.kind !== 'take') return [];
  if (!peaks.length || !material.media_duration_seconds || placement.frame_hold_source_time !== null) return [];
  const bucketsPerSecond = peaks.length / material.media_duration_seconds;
  const count = Math.min(peaks.length, Math.max(1, Math.ceil(Math.max(1, widthPx) / BAR_STEP_PX)));
  const ceiling = Math.max(0.05, ...peaks);
  const boundary = (index: number) => clipSourceTimeAtLocalTime(clip, placement.duration * index / count) * bucketsPerSecond;
  let previous = boundary(0);
  return Array.from({ length: count }, (_, index) => {
    const next = boundary(index + 1);
    const end = Math.min(peaks.length, Math.ceil(Math.max(previous, next)));
    let rawPeak = 0;
    for (let cursor = Math.floor(Math.min(previous, next)); cursor < end; cursor += 1) {
      rawPeak = Math.max(rawPeak, peaks[cursor] ?? 0);
    }
    previous = next;
    const localTime = placement.duration * ((index + 0.5) / count);
    const fadeGain = clipAudioFadeFactor(clip, localTime);
    const clipVolume = evaluateClipKeyframeProperty(clip, 'volume', localTime, placement.volume);
    return {
      amplitude: Math.min(1, Math.max(0, rawPeak / ceiling)),
      fadeGain,
      clipped: rawPeak * clipVolume * fadeGain >= PEAK_CLIP_THRESHOLD,
    };
  });
}

function resolveCssColor(style: CSSStyleDeclaration, token: string, fallback: string): string {
  const value = style.getPropertyValue(token).trim();
  return value === '' ? fallback : value;
}

/**
 * DPR-aware Canvas 2D waveform painter modeled on HyperFrames' AudioWaveform
 * while reading Vibe CS theme tokens directly from CSS custom properties.
 */
export function drawTimelineWaveformCanvas(
  canvas: HTMLCanvasElement,
  samples: readonly TimelineWaveformSample[],
  options: {
    readonly widthPx: number;
    readonly heightPx?: number;
    readonly added?: boolean;
  },
): void {
  const width = Math.max(1, Math.round(canvas.clientWidth || options.widthPx));
  const height = Math.max(1, Math.round(canvas.clientHeight || options.heightPx || 28));
  const dpr = globalThis.devicePixelRatio || 1;
  const pixelWidth = Math.ceil(width * dpr);
  const pixelHeight = Math.ceil(height * dpr);
  if (canvas.width !== pixelWidth) canvas.width = pixelWidth;
  if (canvas.height !== pixelHeight) canvas.height = pixelHeight;

  const context = canvas.getContext('2d');
  if (context === null) return;

  context.setTransform(dpr, 0, 0, dpr, 0, 0);
  context.clearRect(0, 0, width, height);

  const style = globalThis.getComputedStyle(canvas);
  const fallbackColor = style.color || 'currentColor';
  const barColor = options.added
    ? resolveCssColor(style, '--color-ok', fallbackColor)
    : resolveCssColor(style, '--color-on-accent', fallbackColor);
  const clipColor = resolveCssColor(style, '--color-fail', fallbackColor);

  // Baseline along the bottom edge.
  context.save();
  context.globalAlpha = 0.5;
  context.fillStyle = barColor;
  context.fillRect(0, height - 1, width, 1);
  context.restore();

  if (samples.length === 0) return;
  const usableHeight = Math.max(2, height - 2);
  const slotWidth = width / samples.length;
  const barWidth = Math.max(1, slotWidth * 0.82);

  for (let index = 0; index < samples.length; index += 1) {
    const sample = samples[index]!;
    const x = index * slotWidth;
    const fullHeight = Math.max(1.5, sample.amplitude * usableHeight);
    const fadedHeight = fullHeight * sample.fadeGain;
    const opacity = loudnessToOpacity(sample.amplitude);

    // Fade-envelope ghost shows the unattenuated source contour above the faded waveform.
    if (fadedHeight < fullHeight - 0.25) {
      context.globalAlpha = opacity * FADE_GHOST_OPACITY;
      context.fillStyle = barColor;
      context.fillRect(x, height - 1 - fullHeight, barWidth, fullHeight - fadedHeight);
    }

    if (fadedHeight > 0.25) {
      context.globalAlpha = opacity;
      context.fillStyle = barColor;
      context.fillRect(x, height - 1 - fadedHeight, barWidth, fadedHeight);
    }

    if (sample.clipped && fadedHeight > 1) {
      const capHeight = Math.min(2.5, fadedHeight);
      context.globalAlpha = 1;
      context.fillStyle = clipColor;
      context.fillRect(x, height - 1 - fadedHeight, barWidth, capHeight);
    }
  }
  context.globalAlpha = 1;
}
