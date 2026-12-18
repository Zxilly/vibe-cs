import { describe, expect, it } from 'vitest';

import { createTimeScale, rulerTicks } from '../../../design/timeline/timeScale';
import { visibleRulerMajorLabels } from './TimelineRulerAndOverlay';

describe('TimelineRulerBar right-edge label collision prevention', () => {
  it('omits the rightmost major tick label when shifting it left would collide with the preceding major tick', () => {
    // 6.0s timeline at 180 px/s -> contentWidth = 1080px, major ticks every 0.5s (90px apart).
    // `00:05.500` sits at 990px (~80px wide -> right edge 1070px).
    // `00:06.000` sits at 1080px; shifting it left puts its left edge at 1000px < 1070px -> omitted!
    const scale = createTimeScale(15); // 15 * 12 = 180 px/s
    const ticks = rulerTicks(scale, { toSeconds: 6, fps: 60 });
    const labels = visibleRulerMajorLabels(ticks, 1080, 0, 'timecode', 60);

    expect(labels.get(5.5)?.text).toBe('00:05.500');
    expect(labels.get(5.5)?.alignRight).toBe(false);
    expect(labels.has(6)).toBe(false);
  });

  it('keeps the rightmost major tick label right-aligned when there is sufficient gap from the preceding label', () => {
    // 6.0s timeline at 168 px/s (14x) -> contentWidth = 1008px, major ticks every 1.0s (168px apart).
    // `00:05` (~50px) sits at 840px (right edge 890px); `00:06` (~50px) right-aligned starts at 958px > 890px -> fits!
    const scale = createTimeScale(14);
    const ticks = rulerTicks(scale, { toSeconds: 6, fps: 60 });
    const labels = visibleRulerMajorLabels(ticks, 1008, 0, 'timecode', 60);

    expect(labels.get(5)?.text).toBe('00:05');
    expect(labels.get(6)?.text).toBe('00:06');
    expect(labels.get(6)?.alignRight).toBe(true);
  });

  it('prevents frame-mode right-edge label overlap when long frame counts would collide', () => {
    // At 180 px/s (0.5s = 90px gap), 60fps around 1000s produces 6-char labels (`60000f`, ~57px wide);
    // shifting the rightmost label left by 57px leaves 33px < 57px -> omitted to avoid overlap.
    const scale = createTimeScale(15);
    const ticks = rulerTicks(scale, { fromSeconds: 999, toSeconds: 1000, fps: 60 });
    const labels = visibleRulerMajorLabels(ticks, 1000 * 180, 999 * 180, 'frames', 60);

    expect(labels.has(999.5)).toBe(true);
    expect(labels.has(1000)).toBe(false);
  });
});
