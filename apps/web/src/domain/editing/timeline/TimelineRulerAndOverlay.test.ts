import { describe, expect, it } from 'vitest';

import { BASE_PIXELS_PER_SECOND, rulerTicks, type TimeScale } from '../../../design/timeline/timeScale';
import { visibleRulerMajorLabels } from './TimelineRulerAndOverlay';

const scaleAt = (zoom: number): TimeScale => ({ zoom, pixelsPerSecond: zoom * BASE_PIXELS_PER_SECOND });

describe('TimelineRulerBar right-edge label collision prevention', () => {
  it('omits the rightmost major tick label when shifting it left would collide with the preceding major tick', () => {
    const scale = scaleAt(15);
    const ticks = rulerTicks(scale, { toSeconds: 6, fps: 60 });
    const labels = visibleRulerMajorLabels(ticks, 1080, 0, 'timecode', 60);

    expect(labels.get(5.5)?.text).toBe('00:05.500');
    expect(labels.get(5.5)?.alignRight).toBe(false);
    expect(labels.has(6)).toBe(false);
  });

  it('keeps the rightmost major tick label right-aligned when there is sufficient gap from the preceding label', () => {
    const scale = scaleAt(14);
    const ticks = rulerTicks(scale, { toSeconds: 6, fps: 60 });
    const labels = visibleRulerMajorLabels(ticks, 1008, 0, 'timecode', 60);

    expect(labels.get(5)?.text).toBe('00:05');
    expect(labels.get(6)?.text).toBe('00:06');
    expect(labels.get(6)?.alignRight).toBe(true);
  });

  it('prevents frame-mode right-edge label overlap when long frame counts would collide', () => {
    const scale = scaleAt(15);
    const ticks = rulerTicks(scale, { fromSeconds: 999, toSeconds: 1000, fps: 60 });
    const labels = visibleRulerMajorLabels(ticks, 1000 * 180, 999 * 180, 'frames', 60);

    expect(labels.has(999.5)).toBe(true);
    expect(labels.has(1000)).toBe(false);
  });
});
