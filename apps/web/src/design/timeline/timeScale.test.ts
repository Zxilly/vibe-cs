import { describe, expect, it } from 'vitest';

import {
  BASE_PIXELS_PER_SECOND,
  createFittedTimeScale,
  formatMillisecondTimecode,
  rulerTicks,
  timelineFollowScroll,
  timeToPx,
  type TimeScale,
} from './timeScale';

const scaleAt = (zoom: number): TimeScale => ({ zoom, pixelsPerSecond: zoom * BASE_PIXELS_PER_SECOND });

describe('timeline time scale', () => {
  it('keeps ruler and content positions in the same pixel space', () => {
    const scale = scaleAt(0.5);
    const tick = rulerTicks(scale, { toSeconds: 180 }).find((value) => value.time === 30);
    expect(tick?.px).toBe(timeToPx(scale, 30));
  });

  it('keeps major labels on a 15 second grid with frame-aligned subdivisions', () => {
    const scale = createFittedTimeScale(1200, 180);
    const ticks = rulerTicks(scale, { toSeconds: 60, fps: 60 });
    expect(ticks.filter((tick) => tick.major).map((tick) => tick.time)).toEqual([0, 15, 30, 45, 60]);
    expect(ticks.some((tick) => !tick.major)).toBe(true);
    for (const tick of ticks) expect(tick.time * 60).toBeCloseTo(Math.round(tick.time * 60));
  });

  it('keeps subsecond labels distinct near the end of a long zoomed recording', () => {
    const scale = scaleAt(64);
    const ticks = rulerTicks(scale, { fromSeconds: 7198, toSeconds: 7200, fps: 60 });
    const labels = ticks.filter((tick) => tick.major).map((tick) => tick.label);
    expect(labels.length).toBeGreaterThan(2);
    expect(new Set(labels).size).toBe(labels.length);
    expect(ticks[0]?.time).toBeGreaterThanOrEqual(7198);
  });

  it('formats proposal and playhead milliseconds without rollover drift', () => {
    expect(formatMillisecondTimecode(183.4)).toBe('03:03.400');
    expect(formatMillisecondTimecode(59.9996)).toBe('01:00.000');
  });

  it('fits long sequences below 0.125x zoom', () => {
    const scale = createFittedTimeScale(900, 7_200);
    expect(timeToPx(scale, 7_200)).toBeCloseTo(900);
    expect(scale.zoom).toBeLessThan(0.125);
  });

  it('uses Premiere page-follow during playback and minimal reveal while paused', () => {
    expect(timelineFollowScroll({
      scrollPx: 0,
      playheadPx: 1_001,
      viewportPx: 1_000,
      mode: 'page',
    })).toBe(1_000);
    expect(timelineFollowScroll({
      scrollPx: 0,
      playheadPx: 1_001,
      viewportPx: 1_000,
      mode: 'reveal',
    })).toBe(21);
    expect(timelineFollowScroll({
      scrollPx: 0,
      playheadPx: 2_501,
      viewportPx: 1_000,
      mode: 'page',
    })).toBe(2_000);
  });
});
