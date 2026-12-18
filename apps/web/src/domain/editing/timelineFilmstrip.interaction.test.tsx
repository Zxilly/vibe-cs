import { render, waitFor } from '@testing-library/react';
import { describe, expect, it, vi } from 'vitest';

import type { CaptureIntent, TimelineClip } from '../../shared/desktop/dto';
import { TimelineFilmstrip } from './TimelineFilmstrip';
import { FilmstripBitmapCache } from './timelineFilmstripCache';

function demoClip(intent: CaptureIntent): TimelineClip {
  return {
    id: 'clip-demo',
    name: 'NiKo R9',
    capture_intent: intent,
    material: { kind: 'planned' },
    placement: {
      start: 0,
      duration: 8,
      source_in: 0,
      source_out: 8,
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
  };
}

describe('TimelineFilmstrip Canvas 2D interaction', () => {
  it('renders a single Canvas 2D filmstrip for unrecorded Demo clips and aborts fetches on unmount', async () => {
    const intent: CaptureIntent = {
      demo_id: 'demo-1',
      highlight_id: null,
      player_id: 'player-1',
      start_tick: 1024,
      end_tick: 1664,
      pre_roll_seconds: 2,
      post_roll_seconds: 1,
      victim_pov: false,
      camera_style: 'free',
      camera_keys: [],
      presentation: null,
    };
    const signals: AbortSignal[] = [];
    const fetchThumbnail = vi.fn((_params, signal?: AbortSignal) => {
      if (signal) signals.push(signal);
      return new Promise<ArrayBuffer>(() => {});
    });
    const cache = new FilmstripBitmapCache(16);

    const { container, unmount } = render(
      <TimelineFilmstrip
        clip={demoClip(intent)}
        demoPreview={{ captureIntent: intent, tickRate: 64, fetchThumbnail }}
        clipLeftPx={0}
        clipWidthPx={240}
        trackHeightPx={80}
        bodyTop={0}
        viewportStartPx={0}
        viewportEndPx={240}
        fps={60}
        mediaSrc={() => null}
        mode="frames"
        cache={cache}
      />,
    );

    const strip = container.querySelector('[data-timeline-filmstrip]');
    expect(strip?.getAttribute('data-filmstrip-source')).toBe('demo');
    const canvas = container.querySelector('canvas[data-filmstrip-canvas]');
    expect(canvas).not.toBeNull();
    expect(canvas?.getAttribute('data-filmstrip-first-src')).toContain('/api/demos/demo-1/preview-thumbnail?tick=');
    expect(container.querySelectorAll('img')).toHaveLength(0);
    await waitFor(() => expect(fetchThumbnail).toHaveBeenCalled());

    unmount();
    expect(signals.length).toBeGreaterThan(0);
    expect(signals.every((signal) => signal.aborted)).toBe(true);
  });
});
