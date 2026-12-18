import { describe, expect, it, vi } from 'vitest';

import type { CaptureIntent, TimelineClip } from '../../shared/desktop/dto';
import {
  drawTimelineFilmstripCanvas,
  FilmstripBitmapCache,
  type FilmstripFrameSurface,
} from './timelineFilmstripCache';
import {
  demoFilmstripCameraFingerprint,
  demoFilmstripTickForSourceTime,
  timelineFilmstripTiles,
  timelineFilmstripViewportSpan,
} from './timelineFilmstripGeometry';

function clip(overrides: Partial<TimelineClip> = {}): TimelineClip {
  return {
    id: 'clip',
    name: 'Clip',
    capture_intent: null,
    material: { kind: 'asset', asset_id: 'asset', media_duration_seconds: 40 },
    placement: {
      start: 10,
      duration: 8,
      source_in: 2,
      source_out: 10,
      speed: 1,
      reverse: false,
      frame_hold_source_time: null,
      volume: 1,
      pan: 0,
      enabled: true,
    },
    transform: { x: 0, y: 0, scale_x: 1, scale_y: 1, rotation: 0, opacity: 1 },
    effects: [],
    transitions: { video_in: null, video_out: null, audio_in: null, audio_out: null },
    text: null,
    metadata: {},
    group_id: null,
    link_group_id: null,
    keyframes: [],
    speed_segments: [],
    ...overrides,
  };
}

describe('timelineFilmstripTiles', () => {
  it('uses distinct source frames across an expanded clip instead of stretching one poster frame', () => {
    const tiles = timelineFilmstripTiles({
      clip: clip(),
      clipLeftPx: 400,
      clipWidthPx: 640,
      bodyTop: 18,
      trackHeightPx: 80,
      viewportStartPx: 0,
      viewportEndPx: 1_200,
      fps: 30,
      mode: 'frames',
    });

    expect(tiles.length).toBeGreaterThan(4);
    expect(tiles[0]?.sourceTime).toBe(2);
    expect(new Set(tiles.map((tile) => tile.sourceTime)).size).toBe(tiles.length);
    expect(tiles.at(-1)?.sourceTime).toBeLessThan(10);
  });

  it('returns only the padded tiles intersecting the visible timeline window', () => {
    const tiles = timelineFilmstripTiles({
      clip: clip(),
      clipLeftPx: 0,
      clipWidthPx: 4_000,
      bodyTop: 18,
      trackHeightPx: 80,
      viewportStartPx: 1_600,
      viewportEndPx: 2_400,
      fps: 30,
      mode: 'frames',
    });

    expect(tiles.length).toBeLessThan(20);
    expect(tiles[0]!.leftPx).toBeLessThanOrEqual(1_600);
    expect(tiles.at(-1)!.leftPx + tiles.at(-1)!.widthPx).toBeGreaterThanOrEqual(2_400);
  });

  it('suppresses thumbnails for compact tracks and respects reverse playback', () => {
    expect(timelineFilmstripTiles({
      clip: clip(),
      clipLeftPx: 0,
      clipWidthPx: 640,
      bodyTop: 18,
      trackHeightPx: 36,
      viewportStartPx: 0,
      viewportEndPx: 640,
      fps: 30,
      mode: 'frames',
    })).toEqual([]);

    const reverseClip = clip();
    const reverse = timelineFilmstripTiles({
      clip: { ...reverseClip, placement: { ...reverseClip.placement, reverse: true } },
      clipLeftPx: 0,
      clipWidthPx: 640,
      bodyTop: 18,
      trackHeightPx: 80,
      viewportStartPx: 0,
      viewportEndPx: 640,
      fps: 30,
      mode: 'frames',
    });
    expect(reverse[0]?.sourceTime).toBe(10);
    expect(reverse.at(-1)!.sourceTime).toBeGreaterThan(2);
  });

  it('supports Premiere head, head-and-tail, and name-only display modes', () => {
    const base = {
      clip: clip(),
      clipLeftPx: 0,
      clipWidthPx: 640,
      bodyTop: 18,
      trackHeightPx: 80,
      viewportStartPx: 0,
      viewportEndPx: 640,
      fps: 30,
    } as const;

    expect(timelineFilmstripTiles({ ...base, mode: 'none' })).toEqual([]);
    expect(timelineFilmstripTiles({ ...base, mode: 'head' }).map((tile) => tile.sourceTime)).toEqual([2]);
    expect(timelineFilmstripTiles({ ...base, mode: 'head_tail' }).map((tile) => tile.sourceTime)).toEqual([2, expect.closeTo(10, 1)]);
  });
});

function fakeBitmap(width = 192, height = 108) {
  const close = vi.fn();
  const bitmap = { width, height, close } as unknown as ImageBitmap;
  return { bitmap, close };
}

function captureIntent(overrides: Partial<CaptureIntent> = {}): CaptureIntent {
  return {
    demo_id: 'demo-1',
    highlight_id: null,
    player_id: 'player-1',
    start_tick: 1024,
    end_tick: 1664,
    pre_roll_seconds: 2,
    post_roll_seconds: 1,
    victim_pov: false,
    camera_style: 'pov',
    camera_keys: [],
    presentation: null,
    ...overrides,
  };
}

describe('FilmstripBitmapCache & Canvas 2D renderer', () => {
  it('evicts least-recently-used entries, closes evicted ImageBitmaps, and deduplicates in-flight loads', async () => {
    const cache = new FilmstripBitmapCache(2);
    const b1 = fakeBitmap();
    const b2 = fakeBitmap();
    const b3 = fakeBitmap();

    // Mock ImageBitmap instanceof for close() verification in jsdom.
    const originalImageBitmap = globalThis.ImageBitmap;
    function MockImageBitmap() {}
    Object.defineProperty(globalThis, 'ImageBitmap', {
      configurable: true,
      value: MockImageBitmap,
    });
    Object.setPrototypeOf(b1.bitmap, globalThis.ImageBitmap.prototype);
    Object.setPrototypeOf(b2.bitmap, globalThis.ImageBitmap.prototype);
    Object.setPrototypeOf(b3.bitmap, globalThis.ImageBitmap.prototype);

    try {
      cache.set('k1', 'g1', b1.bitmap);
      cache.set('k2', 'g1', b2.bitmap);
      // Touch k1 so k2 becomes LRU.
      expect(cache.get('k1')).toBe(b1.bitmap);
      cache.set('k3', 'g1', b3.bitmap);

      expect(cache.size).toBe(2);
      expect(cache.get('k2')).toBeNull();
      expect(b2.close).toHaveBeenCalledTimes(1);
      expect(b1.close).not.toHaveBeenCalled();

      // Deduplicates concurrent subscribers and aborts only when last subscriber leaves.
      let aborted = false;
      const load = vi.fn((signal: AbortSignal) => new Promise<FilmstripFrameSurface>((_resolve, reject) => {
        signal.addEventListener('abort', () => {
          aborted = true;
          reject(new DOMException('Aborted', 'AbortError'));
        });
      }));
      const unsubA = cache.request({ key: 'pending', groupKey: 'g2', load }, () => {});
      const unsubB = cache.request({ key: 'pending', groupKey: 'g2', load }, () => {});
      expect(load).toHaveBeenCalledTimes(1);
      unsubA();
      expect(aborted).toBe(false);
      unsubB();
      expect(aborted).toBe(true);

      cache.clear();
      expect(b1.close).toHaveBeenCalledTimes(1);
      expect(b3.close).toHaveBeenCalledTimes(1);
    } finally {
      Object.defineProperty(globalThis, 'ImageBitmap', {
        configurable: true,
        value: originalImageBitmap,
      });
    }
  });

  it('draws DPR-scaled center-cropped tiles onto Canvas 2D and degrades cleanly without 2D context', () => {
    const drawImage = vi.fn();
    const fillRect = vi.fn();
    const clearRect = vi.fn();
    const setTransform = vi.fn();
    const save = vi.fn();
    const restore = vi.fn();
    const canvas = {
      width: 0,
      height: 0,
      clientWidth: 240,
      clientHeight: 62,
      getContext: vi.fn(() => ({
        drawImage,
        fillRect,
        clearRect,
        setTransform,
        save,
        restore,
        globalAlpha: 1,
        fillStyle: '',
      })),
    } as unknown as HTMLCanvasElement;

    const surface = fakeBitmap(320, 180).bitmap;
    const tiles = timelineFilmstripTiles({
      clip: clip(),
      clipLeftPx: 0,
      clipWidthPx: 240,
      bodyTop: 18,
      trackHeightPx: 80,
      viewportStartPx: 0,
      viewportEndPx: 240,
      fps: 30,
      mode: 'frames',
    });
    const span = timelineFilmstripViewportSpan(tiles, 240)!;
    const drawn = drawTimelineFilmstripCanvas(
      canvas,
      tiles.map((tile) => ({ tile, surface })),
      { originLeftPx: span.leftPx, widthPx: span.widthPx, heightPx: 62 },
    );

    expect(drawn).toBe(tiles.length);
    expect(drawImage).toHaveBeenCalledTimes(tiles.length);
    expect(setTransform).toHaveBeenCalled();

    // Null context (jsdom default) returns 0 without throwing.
    const fallbackCanvas = {
      width: 0,
      height: 0,
      clientWidth: 240,
      clientHeight: 62,
      getContext: vi.fn(() => null),
    } as unknown as HTMLCanvasElement;
    expect(drawTimelineFilmstripCanvas(
      fallbackCanvas,
      tiles.map((tile) => ({ tile, surface })),
      { originLeftPx: 0, widthPx: 240, heightPx: 62 },
    )).toBe(0);
  });

  it('computes quantized Demo ticks and deterministic camera fingerprints', () => {
    const intent = captureIntent();
    expect(demoFilmstripTickForSourceTime(intent, 2, 64)).toBe(1024);
    expect(demoFilmstripTickForSourceTime(intent, 2.1, 64)).toBe(1024); // quantized to 16-tick bucket

    const fp1 = demoFilmstripCameraFingerprint(intent);
    const fp2 = demoFilmstripCameraFingerprint(captureIntent({ camera_style: 'free' }));
    expect(fp1).not.toBe(fp2);
  });

  it('does not let a late-settling aborted load evict or drop a newer re-request for the same key', async () => {
    const cache = new FilmstripBitmapCache(4);
    let rejectFirst!: (reason?: unknown) => void;
    let resolveSecond!: (surface: FilmstripFrameSurface) => void;
    let secondSignal: AbortSignal | undefined;

    const firstUnsub = cache.request({
      key: 'race-key',
      groupKey: 'g1',
      load: () => new Promise<FilmstripFrameSurface>((_resolve, reject) => {
        rejectFirst = reject;
      }),
    }, () => {});

    // Unsubscribe and abort flight1 before its promise settles.
    firstUnsub();

    const onReadySecond = vi.fn();
    const secondSurface = fakeBitmap().bitmap;
    const secondUnsub = cache.request({
      key: 'race-key',
      groupKey: 'g1',
      load: (signal) => {
        secondSignal = signal;
        return new Promise<FilmstripFrameSurface>((resolve) => {
          resolveSecond = resolve;
        });
      },
    }, onReadySecond);

    // Late rejection of flight1 must not evict flight2 or record a failure cooldown.
    rejectFirst(new DOMException('Aborted', 'AbortError'));
    await Promise.resolve();
    await Promise.resolve();

    // flight2 must still complete, cache its surface, and invoke onReadySecond.
    resolveSecond(secondSurface);
    await Promise.resolve();
    await Promise.resolve();

    expect(onReadySecond).toHaveBeenCalledTimes(1);
    expect(cache.get('race-key')).toBe(secondSurface);
    expect(secondSignal?.aborted).toBe(false);
    secondUnsub();
  });
});
