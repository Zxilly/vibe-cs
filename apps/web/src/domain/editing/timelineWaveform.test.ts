import { describe, expect, it, vi } from 'vitest';

import type { TimelineClip } from '../../shared/desktop/dto';
import {
  drawTimelineWaveformCanvas,
  loudnessToOpacity,
  timelineWaveformSamples,
} from './timelineWaveform';

const CLIP: TimelineClip = {
  id: 'clip-audio',
  name: 'Audio',
  capture_intent: null,
  material: { kind: 'asset', asset_id: 'asset-a', media_duration_seconds: 4 },
  placement: {
    start: 0,
    duration: 4,
    source_in: 0,
    source_out: 4,
    speed: 1,
    reverse: false,
    frame_hold_source_time: null,
    volume: 1,
    pan: 0,
    enabled: true,
  },
  transform: { x: 0, y: 0, scale_x: 1, scale_y: 1, rotation: 0, opacity: 1 },
  effects: [],
  transitions: {
    video_in: null,
    video_out: null,
    audio_in: { kind: 'fade', duration_seconds: 1 },
    audio_out: { kind: 'fade', duration_seconds: 1 },
  },
  text: null,
  metadata: {},
  group_id: null,
  link_group_id: null,
  keyframes: [],
  speed_segments: [],
};

describe('Canvas 2D timeline waveform', () => {
  it('computes per-bar fade envelope gains and peak clipping flags', () => {
    const peaks = [0.6, 0.99, 0.99, 0.6];
    const samples = timelineWaveformSamples(CLIP, peaks, 10);
    expect(samples).toHaveLength(4);
    // First and last bars sit inside the 1s fade-in / fade-out windows.
    expect(samples[0]!.fadeGain).toBeLessThan(1);
    expect(samples[3]!.fadeGain).toBeLessThan(1);
    // Middle bars are at full fade gain and raw peak 0.99 >= 0.98 -> clipped!
    expect(samples[1]!.fadeGain).toBe(1);
    expect(samples[1]!.clipped).toBe(true);
    expect(loudnessToOpacity(0)).toBeCloseTo(0.64, 4);
    expect(loudnessToOpacity(1)).toBeCloseTo(1, 4);
  });

  it('paints DPR-scaled bars, fade-envelope ghosts, and clipping caps on Canvas 2D', () => {
    const fillRect = vi.fn();
    const clearRect = vi.fn();
    const setTransform = vi.fn();
    const save = vi.fn();
    const restore = vi.fn();
    const fillStyles: string[] = [];
    const alphas: number[] = [];
    let currentFill = '';
    let currentAlpha = 1;
    const ctx = {
      fillRect: (...args: number[]) => {
        fillStyles.push(currentFill);
        alphas.push(currentAlpha);
        fillRect(...args);
      },
      clearRect,
      setTransform,
      save,
      restore,
      get fillStyle() { return currentFill; },
      set fillStyle(value: string) { currentFill = value; },
      get globalAlpha() { return currentAlpha; },
      set globalAlpha(value: number) { currentAlpha = value; },
    } as unknown as CanvasRenderingContext2D;

    const canvas = {
      width: 0,
      height: 0,
      clientWidth: 100,
      clientHeight: 40,
      getContext: vi.fn(() => ctx),
    } as unknown as HTMLCanvasElement;

    const originalDpr = globalThis.devicePixelRatio;
    const originalGetComputedStyle = globalThis.getComputedStyle;
    Object.defineProperty(globalThis, 'devicePixelRatio', { configurable: true, value: 2 });
    globalThis.getComputedStyle = vi.fn(() => ({
      getPropertyValue: (token: string) => ({
        '--color-on-accent': '#ffffff',
        '--color-ok': '#4d7a5a',
        '--color-fail': '#a3453c',
      })[token] ?? '',
    }) as unknown as CSSStyleDeclaration);

    try {
      const samples = timelineWaveformSamples(CLIP, [0.5, 1.0, 0.8, 0.5], 10);
      drawTimelineWaveformCanvas(canvas, samples, { widthPx: 100, heightPx: 40 });
      expect(canvas.width).toBe(200);
      expect(canvas.height).toBe(80);
      expect(setTransform).toHaveBeenCalledWith(2, 0, 0, 2, 0, 0);
      expect(clearRect).toHaveBeenCalledWith(0, 0, 100, 40);
      // Should paint baseline + ghost bars (low alpha) + active bars + clipping cap (#a3453c).
      expect(fillStyles).toContain('#a3453c');
      expect(alphas.some((alpha) => alpha > 0 && alpha < 0.35)).toBe(true);
    } finally {
      Object.defineProperty(globalThis, 'devicePixelRatio', { configurable: true, value: originalDpr });
      globalThis.getComputedStyle = originalGetComputedStyle;
    }
  });
});
