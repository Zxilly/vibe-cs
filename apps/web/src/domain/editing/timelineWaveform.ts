import type { TimelineClip } from '../../shared/desktop/dto';
import { clipSourceTimeAtLocalTime } from './timelineInteraction';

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
