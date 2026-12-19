import { describe, expect, it, vi } from 'vitest';

import type { DemoTimelineEvents, Project, TimelineClip, TimelineTrack } from '../../shared/desktop/dto';
import {
  collectUnrecordedDemoAudioCues,
  DemoEventAudioEngine,
  type DemoAudioContextLike,
} from './demoEventAudio';
import { demoEventWaveformSamples } from './timelineWaveform';

function demoClip(overrides: Partial<TimelineClip> = {}): TimelineClip {
  return {
    id: 'clip-demo-1',
    name: 'NiKo R9',
    capture_intent: {
      demo_id: 'demo-1',
      highlight_id: null,
      player_id: 'player-niko',
      start_tick: 1024,
      end_tick: 1664,
      pre_roll_seconds: 2,
      post_roll_seconds: 1,
      victim_pov: false,
      camera_style: 'pov',
      camera_keys: [],
      presentation: null,
    },
    material: { kind: 'planned' },
    placement: {
      start: 2,
      duration: 10,
      source_in: 0,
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

function projectWithClips(clips: TimelineClip[], trackOverrides: Partial<TimelineTrack> = {}): Project {
  const storyId = '00000000-0000-4000-8000-000000000001';
  return {
    id: '00000000-0000-4000-8000-000000000002',
    name: 'Demo Audio Test',
    revision: 1,
    document: {
      width: 1920,
      height: 1080,
      fps: 60,
      duration_seconds: 20,
      story_track_id: storyId,
      tracks: [{
        id: storyId,
        name: 'Story',
        kind: 'video',
        order: 0,
        muted: false,
        solo: false,
        volume: 1,
        pan: 0,
        keyframes: [],
        locked: false,
        hidden: false,
        clips,
        ...trackOverrides,
      }],
      markers: [],
      settings: { source_demo_ids: ['demo-1'], ripple_sequence_markers: false, use_media_proxies: false },
    },
    created_at: '2026-12-18T00:00:00Z',
    updated_at: '2026-12-18T00:00:00Z',
  };
}

function createFakeAudioContext() {
  let currentTime = 10;
  let state: AudioContextState = 'suspended';
  const startedSources: Array<{
    kind: 'oscillator' | 'buffer';
    startedAt: number | null;
    stoppedAt: number | null;
    disconnected: boolean;
    triggerEnded: () => void;
  }> = [];
  const gainNodes: Array<{ value: number; disconnected: boolean }> = [];
  const panners: Array<{ pan: number; disconnected: boolean }> = [];

  const makeParam = (initial = 0) => {
    const param = {
      value: initial,
      setValueAtTime: vi.fn((value: number) => {
        param.value = value;
        return param;
      }),
      linearRampToValueAtTime: vi.fn((value: number) => {
        param.value = value;
        return param;
      }),
      exponentialRampToValueAtTime: vi.fn((value: number) => {
        param.value = value;
        return param;
      }),
      cancelScheduledValues: vi.fn(() => param),
    };
    return param;
  };

  const resume = vi.fn(async () => {
    state = 'running';
  });
  const close = vi.fn(async () => {
    state = 'closed';
  });

  const context: DemoAudioContextLike = {
    get currentTime() {
      return currentTime;
    },
    sampleRate: 48_000,
    get state() {
      return state;
    },
    destination: {} as AudioNode,
    resume,
    close,
    createGain: () => {
      const param = makeParam(1);
      const record = { value: 1, disconnected: false };
      gainNodes.push(record);
      return {
        gain: new Proxy(param, {
          set(target, prop, value) {
            if (prop === 'value') record.value = Number(value);
            return Reflect.set(target, prop, value);
          },
          get(target, prop) {
            if (prop === 'setValueAtTime') {
              return (value: number) => {
                record.value = value;
                return target.setValueAtTime(value);
              };
            }
            return Reflect.get(target, prop);
          },
        }),
        connect: vi.fn((node: AudioNode) => node),
        disconnect: vi.fn(() => {
          record.disconnected = true;
        }),
      } as unknown as GainNode;
    },
    createOscillator: () => {
      const listeners: Array<() => void> = [];
      const record = {
        kind: 'oscillator' as const,
        startedAt: null as number | null,
        stoppedAt: null as number | null,
        disconnected: false,
        triggerEnded: () => {
          for (const listener of listeners) listener();
        },
      };
      startedSources.push(record);
      const node = {
        type: 'sine',
        frequency: makeParam(440),
        connect: vi.fn((dest: AudioNode) => dest),
        disconnect: vi.fn(() => {
          record.disconnected = true;
        }),
        start: vi.fn((when = currentTime) => {
          record.startedAt = when;
        }),
        stop: vi.fn((when = currentTime) => {
          record.stoppedAt = when;
        }),
        addEventListener: vi.fn((event: string, listener: () => void) => {
          if (event === 'ended') listeners.push(listener);
        }),
      };
      return node as unknown as OscillatorNode;
    },
    createBiquadFilter: () => ({
      type: 'bandpass',
      frequency: makeParam(1000),
      Q: makeParam(1),
      connect: vi.fn((dest: AudioNode) => dest),
      disconnect: vi.fn(),
    }) as unknown as BiquadFilterNode,
    createBuffer: (_channels, length) => {
      const data = new Float32Array(length);
      return {
        getChannelData: () => data,
      } as unknown as AudioBuffer;
    },
    createBufferSource: () => {
      const listeners: Array<() => void> = [];
      const record = {
        kind: 'buffer' as const,
        startedAt: null as number | null,
        stoppedAt: null as number | null,
        disconnected: false,
        triggerEnded: () => {
          for (const listener of listeners) listener();
        },
      };
      startedSources.push(record);
      return {
        buffer: null,
        connect: vi.fn((dest: AudioNode) => dest),
        disconnect: vi.fn(() => {
          record.disconnected = true;
        }),
        start: vi.fn((when = currentTime) => {
          record.startedAt = when;
        }),
        stop: vi.fn((when = currentTime) => {
          record.stoppedAt = when;
        }),
        addEventListener: vi.fn((event: string, listener: () => void) => {
          if (event === 'ended') listeners.push(listener);
        }),
      } as unknown as AudioBufferSourceNode;
    },
    createStereoPanner: () => {
      const panRecord = { pan: 0, disconnected: false };
      panners.push(panRecord);
      return {
        pan: {
          set value(next: number) {
            panRecord.pan = next;
          },
          get value() {
            return panRecord.pan;
          },
        },
        connect: vi.fn((dest: AudioNode) => dest),
        disconnect: vi.fn(() => {
          panRecord.disconnected = true;
        }),
      } as unknown as StereoPannerNode;
    },
  };

  return {
    context,
    advanceTime: (delta: number) => {
      currentTime += delta;
    },
    startedSources,
    gainNodes,
    panners,
    resume,
    close,
  };
}

describe('collectUnrecordedDemoAudioCues', () => {
  it('projects shot, kill, headshot, and death cues only for audible unrecorded Demo clips', () => {
    // origin = 1024 - 2*64 = 896. sourceTime = (tick - 896) / 64. placement.start = 2.
    const events: Record<string, DemoTimelineEvents> = {
      'demo-1': {
        tick_rate: 64,
        players: {
          'player-niko': {
            shots: [896 + 64, 896 + 700], // 1s (in range -> t=3), 10.9s (out of range)
            kills: [896 + 128, 896 + 192], // 2s -> t=4, 3s -> t=5
            deaths: [896 + 320], // 5s -> t=7
            // Extended optional headshots field supported by scheduler:
            headshots: [896 + 192],
          } as DemoTimelineEvents['players'][string],
        },
      },
    };

    const recordedClip = demoClip({
      id: 'clip-recorded',
      material: {
        kind: 'take',
        take_id: 'take-1',
        asset_id: 'asset-1',
        capture_fingerprint: 'fp-1',
        media_duration_seconds: 10,
      },
    });
    const unrecordedClip = demoClip({
      id: 'clip-unrecorded',
      placement: { ...demoClip().placement, pan: 0.25 },
    });
    const cues = collectUnrecordedDemoAudioCues(projectWithClips([recordedClip, unrecordedClip]), events);

    expect(cues.map((cue) => [cue.clipId, cue.kind, cue.timeSeconds])).toEqual([
      ['clip-unrecorded', 'shot', 3],
      ['clip-unrecorded', 'kill', 4],
      ['clip-unrecorded', 'headshot', 5],
      ['clip-unrecorded', 'death', 7],
    ]);
    expect(cues[0]?.pan).toBeCloseTo(0.25);

    // Muted track yields zero cues.
    expect(collectUnrecordedDemoAudioCues(projectWithClips([unrecordedClip], { muted: true }), events)).toEqual([]);
  });
});

describe('DemoEventAudioEngine', () => {
  it('schedules cues synchronized to transport, respects rate/gain/mute, and stops cleanly with zero stuck oscillators', () => {
    const fake = createFakeAudioContext();
    const engine = new DemoEventAudioEngine(() => fake.context);
    const cues = [
      { id: 'c1', kind: 'shot' as const, timeSeconds: 3.01, tick: 960, trackId: 't1', clipId: 'clip-1', gain: 1, pan: 0.2 },
      { id: 'c2', kind: 'kill' as const, timeSeconds: 4.01, tick: 1024, trackId: 't1', clipId: 'clip-1', gain: 1, pan: 0 },
      { id: 'c3', kind: 'headshot' as const, timeSeconds: 5.01, tick: 1088, trackId: 't1', clipId: 'clip-1', gain: 1, pan: 0 },
      { id: 'c4', kind: 'death' as const, timeSeconds: 6.01, tick: 1152, trackId: 't1', clipId: 'clip-1', gain: 1, pan: 0 },
    ];

    // Paused -> nothing fires.
    engine.sync({ timelineTimeSeconds: 3.0, playing: false, playbackRate: 1, masterGain: 1, masterMuted: false, cues });
    expect(fake.startedSources).toHaveLength(0);

    // Play at t=3.00 -> schedules c1 (shot: 1 buffer + 1 oscillator) and resumes suspended context.
    engine.sync({ timelineTimeSeconds: 3.0, playing: true, playbackRate: 1, masterGain: 0.8, masterMuted: false, cues });
    expect(fake.resume).toHaveBeenCalledTimes(1);
    expect(fake.startedSources).toHaveLength(2);
    expect(fake.panners[0]?.pan).toBeCloseTo(0.2);
    expect(engine.activeVoiceCount).toBe(1);

    // Re-syncing near the same time does not double-fire c1.
    engine.sync({ timelineTimeSeconds: 3.02, playing: true, playbackRate: 1, masterGain: 0.8, masterMuted: false, cues });
    expect(fake.startedSources).toHaveLength(2);

    // Pause immediately stops and disconnects all active voices + panners (zero stuck oscillators).
    engine.sync({ timelineTimeSeconds: 3.05, playing: false, playbackRate: 1, masterGain: 0.8, masterMuted: false, cues });
    expect(engine.activeVoiceCount).toBe(0);
    expect(fake.startedSources.every((source) => source.stoppedAt !== null && source.disconnected)).toBe(true);
    expect(fake.panners[0]?.disconnected).toBe(true);

    // Play at 2x speed near c3 (headshot -> 2 oscillators); offset scales by 1/playbackRate.
    fake.advanceTime(1);
    engine.sync({ timelineTimeSeconds: 4.98, playing: true, playbackRate: 2, masterGain: 1, masterMuted: false, cues });
    expect(fake.startedSources).toHaveLength(4);
    expect(fake.startedSources[2]?.startedAt).toBeCloseTo(11 + (5.01 - 4.98) / 2, 4);
    expect(engine.activeVoiceCount).toBe(1);

    // Seeking across c4 does not burst skipped cues and stops previous voices.
    engine.sync({ timelineTimeSeconds: 7.5, playing: true, playbackRate: 1, masterGain: 1, masterMuted: false, cues });
    expect(engine.activeVoiceCount).toBe(0);
    expect(fake.startedSources).toHaveLength(4);

    // Muting stops active voices and suppresses new triggers.
    engine.sync({ timelineTimeSeconds: 6.0, playing: true, playbackRate: 1, masterGain: 1, masterMuted: true, cues });
    expect(fake.startedSources).toHaveLength(4);
    expect(fake.gainNodes[0]?.value).toBe(0);

    // Natural ended event releases voice tracking cleanly.
    engine.sync({ timelineTimeSeconds: 6.0, playing: true, playbackRate: 1, masterGain: 1, masterMuted: false, cues });
    expect(engine.activeVoiceCount).toBe(1);
    const deathSource = fake.startedSources.at(-1)!;
    deathSource.triggerEnded();
    expect(engine.activeVoiceCount).toBe(0);
    expect(deathSource.disconnected).toBe(true);

    engine.dispose();
    expect(engine.activeVoiceCount).toBe(0);
    expect(fake.close).toHaveBeenCalledTimes(1);
  });
});

describe('demoEventWaveformSamples', () => {
  it('builds synthetic event-pulse peaks honoring fade envelopes and trim bounds', () => {
    const clip = demoClip({
      transitions: {
        video_in: null,
        video_out: null,
        audio_in: { kind: 'constant_power', duration_seconds: 2 },
        audio_out: null,
      },
    });
    const events: DemoTimelineEvents = {
      tick_rate: 64,
      players: {
        'player-niko': {
          shots: [896 + 64 * 2], // local 2s
          kills: [896 + 64 * 5], // local 5s
          deaths: [896 + 64 * 8], // local 8s
        },
      },
    };
    const samples = demoEventWaveformSamples(clip, events, 250);
    expect(samples.length).toBe(100);
    // Fade-in starts near 0 and ramps to 1 past 2s.
    expect(samples[0]!.fadeGain).toBeLessThan(0.2);
    expect(samples[50]!.fadeGain).toBe(1);
    // Kill pulse at 5s (bar 50) exceeds shot pulse at 2s (bar 20) and baseline floor.
    expect(samples[50]!.amplitude).toBeGreaterThan(samples[20]!.amplitude);
    expect(samples[20]!.amplitude).toBeGreaterThan(samples[5]!.amplitude);
    expect(samples[80]!.amplitude).toBeGreaterThan(samples[20]!.amplitude);
  });
});
