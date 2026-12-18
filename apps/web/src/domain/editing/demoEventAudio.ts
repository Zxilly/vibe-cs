import type { DemoTimelineEvents, Project, TimelineClip, TimelineTrack } from '../../shared/desktop/dto';
import { evaluateTimelineAudioMix, timelineTrackAudible } from './timelineAudioMix';
import { captureStartTick } from './timeline/interactionSpeed';
import { clipLocalTimeAtSourceTime } from './timelineInteraction';
import { resolveTimelineMaterial } from './timelineMaterial';
export { demoEventWaveformSamples } from './timelineWaveform';

export type DemoAudioCueKind = 'shot' | 'kill' | 'headshot' | 'death';

export interface DemoAudioCue {
  readonly id: string;
  readonly kind: DemoAudioCueKind;
  readonly timeSeconds: number;
  readonly tick: number;
  readonly trackId: string;
  readonly clipId: string;
  readonly gain: number;
  readonly pan: number;
}

export interface DemoAudioSyncState {
  readonly timelineTimeSeconds: number;
  readonly playing: boolean;
  readonly playbackRate: number;
  readonly masterGain: number;
  readonly masterMuted: boolean;
  readonly cues: readonly DemoAudioCue[];
}

export interface DemoAudioContextLike {
  readonly currentTime: number;
  readonly sampleRate: number;
  readonly state: AudioContextState;
  readonly destination: AudioNode;
  resume(): Promise<void>;
  close?: () => Promise<void>;
  createGain(): GainNode;
  createOscillator(): OscillatorNode;
  createBiquadFilter(): BiquadFilterNode;
  createBuffer(numberOfChannels: number, length: number, sampleRate: number): AudioBuffer;
  createBufferSource(): AudioBufferSourceNode;
  createStereoPanner?: () => StereoPannerNode;
}

type PlayerEventsWithOptionalHeadshots = DemoTimelineEvents['players'][string] & {
  readonly headshots?: readonly number[] | undefined;
};

interface ActiveVoice {
  stop(now: number): void;
}

const LOOKAHEAD_SECONDS = 0.045;
const MIN_SHOT_INTERVAL_SECONDS = 0.035;
const MAX_CONCURRENT_VOICES = 16;

/**
 * Collects sorted demo-event audio cues for every audible, unrecorded Demo clip
 * in the Project. Recorded clips keep their own MP4/WAV audio transport.
 */
export function collectUnrecordedDemoAudioCues(
  project: Project,
  eventsByDemoId: Readonly<Record<string, DemoTimelineEvents | undefined>>,
): DemoAudioCue[] {
  const cues: DemoAudioCue[] = [];
  for (const track of project.document.tracks) {
    if (track.hidden || track.kind === 'audio' || !timelineTrackAudible(project, track)) continue;
    for (const clip of track.clips) {
      if (!isUnrecordedDemoAudioCandidate(clip)) continue;
      collectClipCues(track, clip, eventsByDemoId, cues);
    }
  }
  return cues.toSorted((left, right) => left.timeSeconds - right.timeSeconds || left.tick - right.tick);
}

/** True when a clip is an active, unrecorded Demo clip that should play event cues. */
export function isUnrecordedDemoAudioCandidate(clip: TimelineClip): boolean {
  return clip.capture_intent !== null
    && clip.placement.enabled
    && clip.placement.frame_hold_source_time === null
    && resolveTimelineMaterial(clip.material, clip.placement).streamAssetId === null;
}

/** Unique Demo IDs referenced by unrecorded Demo clips in the Project. */
export function unrecordedDemoIdsInProject(project: Project): string[] {
  const ids = new Set<string>();
  for (const track of project.document.tracks) {
    if (track.hidden || track.kind === 'audio') continue;
    for (const clip of track.clips) {
      if (isUnrecordedDemoAudioCandidate(clip) && clip.capture_intent !== null) {
        ids.add(clip.capture_intent.demo_id);
      }
    }
  }
  return [...ids];
}

function collectClipCues(
  track: TimelineTrack,
  clip: TimelineClip,
  eventsByDemoId: Readonly<Record<string, DemoTimelineEvents | undefined>>,
  target: DemoAudioCue[],
): void {
  const intent = clip.capture_intent;
  if (intent === null) return;
  const demo = eventsByDemoId[intent.demo_id];
  const player: PlayerEventsWithOptionalHeadshots | undefined = demo?.players[intent.player_id];
  if (demo === undefined || player === undefined || demo.tick_rate <= 0) return;

  const origin = captureStartTick(intent, demo.tick_rate);
  const headshots = new Set(player.headshots ?? []);
  const { placement } = clip;

  const pushEvent = (kind: DemoAudioCueKind, tick: number, index: number) => {
    const sourceTime = (tick - origin) / demo.tick_rate;
    const outOfRange = placement.reverse
      ? sourceTime <= placement.source_in || sourceTime > placement.source_out
      : sourceTime < placement.source_in || sourceTime >= placement.source_out;
    if (outOfRange) return;
    const localTime = clipLocalTimeAtSourceTime(clip, sourceTime);
    const timeSeconds = placement.start + localTime;
    const mix = evaluateTimelineAudioMix(track, clip, timeSeconds);
    const pan = Math.min(1, Math.max(-1, mix.clipPan + mix.trackPan));
    target.push({
      id: `${clip.id}:${kind}:${tick}:${index}`,
      kind,
      timeSeconds,
      tick,
      trackId: track.id,
      clipId: clip.id,
      gain: Math.max(0, mix.outputVolume),
      pan,
    });
  };

  for (let index = 0; index < player.shots.length; index += 1) {
    pushEvent('shot', player.shots[index]!, index);
  }
  for (let index = 0; index < player.kills.length; index += 1) {
    const tick = player.kills[index]!;
    pushEvent(headshots.has(tick) ? 'headshot' : 'kill', tick, index);
  }
  for (let index = 0; index < player.deaths.length; index += 1) {
    pushEvent('death', player.deaths[index]!, index);
  }
}

function defaultAudioContextFactory(): DemoAudioContextLike | null {
  const Ctor = globalThis.AudioContext;
  if (Ctor === undefined) return null;
  return new Ctor();
}

/**
 * Low-latency Web Audio API synthesizer & transport-synchronized scheduler for
 * unrecorded Demo clip preview cues (weapon shots, kills, headshot chimes,
 * deaths). Guarantees zero stuck oscillators on pause, seek, mute, or unmount.
 */
export class DemoEventAudioEngine {
  private readonly createContext: () => DemoAudioContextLike | null;
  private context: DemoAudioContextLike | null = null;
  private masterGainNode: GainNode | null = null;
  private noiseBuffer: AudioBuffer | null = null;
  private readonly activeVoices = new Set<ActiveVoice>();
  private readonly firedCueIds = new Set<string>();
  private lastTimelineTime: number | null = null;
  private lastShotAudioTime = -Infinity;
  private wasPlaying = false;
  private disposed = false;

  constructor(createContext: () => DemoAudioContextLike | null = defaultAudioContextFactory) {
    this.createContext = createContext;
  }

  get activeVoiceCount(): number {
    return this.activeVoices.size;
  }

  sync(state: DemoAudioSyncState): void {
    if (this.disposed) return;

    const effectiveMasterGain = state.masterMuted ? 0 : Math.max(0, state.masterGain);
    this.applyMasterGain(effectiveMasterGain);

    if (!state.playing || state.playbackRate <= 0) {
      if (this.wasPlaying || this.activeVoices.size > 0) {
        this.stopAll();
      }
      this.firedCueIds.clear();
      this.lastTimelineTime = state.timelineTimeSeconds;
      this.wasPlaying = false;
      return;
    }

    const previousTime = this.lastTimelineTime;
    const maxContinuousStep = Math.max(0.35, 0.25 * state.playbackRate);
    const jumped = previousTime === null
      || state.timelineTimeSeconds < previousTime - 0.02
      || state.timelineTimeSeconds - previousTime > maxContinuousStep;

    if (!this.wasPlaying || jumped) {
      if (jumped && this.activeVoices.size > 0) {
        this.stopAll();
      }
      this.firedCueIds.clear();
      this.lastTimelineTime = state.timelineTimeSeconds;
    }

    this.wasPlaying = true;
    const windowStart = (this.lastTimelineTime ?? state.timelineTimeSeconds) - 0.001;
    const windowEnd = state.timelineTimeSeconds + LOOKAHEAD_SECONDS * state.playbackRate;
    this.lastTimelineTime = state.timelineTimeSeconds;

    if (effectiveMasterGain <= 0 || state.cues.length === 0) return;

    let pendingCues: DemoAudioCue[] | null = null;
    for (const cue of state.cues) {
      if (cue.timeSeconds < windowStart) continue;
      if (cue.timeSeconds > windowEnd) break;
      if (cue.gain <= 0 || this.firedCueIds.has(cue.id)) continue;
      pendingCues ??= [];
      pendingCues.push(cue);
    }

    if (pendingCues === null) return;
    const context = this.ensureContext(effectiveMasterGain);
    if (context === null) return;
    if (context.state === 'suspended') {
      void context.resume();
    }

    const now = context.currentTime;
    for (const cue of pendingCues) {
      const offsetSeconds = Math.max(0, (cue.timeSeconds - state.timelineTimeSeconds) / state.playbackRate);
      const startTime = now + offsetSeconds;
      if (cue.kind === 'shot' && startTime - this.lastShotAudioTime < MIN_SHOT_INTERVAL_SECONDS) {
        this.firedCueIds.add(cue.id);
        continue;
      }
      this.firedCueIds.add(cue.id);
      if (cue.kind === 'shot') this.lastShotAudioTime = startTime;
      this.triggerCue(context, cue, startTime, state.playbackRate);
    }
  }

  stopAll(): void {
    const now = this.context?.currentTime ?? 0;
    for (const voice of Array.from(this.activeVoices)) {
      voice.stop(now);
    }
    this.activeVoices.clear();
    this.lastShotAudioTime = -Infinity;
  }

  dispose(): void {
    this.disposed = true;
    this.stopAll();
    this.firedCueIds.clear();
    this.masterGainNode?.disconnect();
    this.masterGainNode = null;
    this.noiseBuffer = null;
    const context = this.context;
    this.context = null;
    if (context !== null && typeof context.close === 'function') {
      void context.close().catch(() => {
        // Ignore close errors on already-closed contexts.
      });
    }
  }

  private ensureContext(initialMasterGain: number): DemoAudioContextLike | null {
    if (this.context !== null) return this.context;
    const created = this.createContext();
    if (created === null) return null;
    const masterGain = created.createGain();
    masterGain.gain.value = initialMasterGain;
    masterGain.connect(created.destination);
    this.context = created;
    this.masterGainNode = masterGain;
    return created;
  }

  private applyMasterGain(gainValue: number): void {
    if (this.masterGainNode === null || this.context === null) return;
    const param = this.masterGainNode.gain;
    if (typeof param.setValueAtTime === 'function') {
      param.setValueAtTime(gainValue, this.context.currentTime);
    } else {
      param.value = gainValue;
    }
    if (gainValue <= 0 && this.activeVoices.size > 0) {
      this.stopAll();
    }
  }

  private ensureNoiseBuffer(context: DemoAudioContextLike): AudioBuffer {
    if (this.noiseBuffer !== null) return this.noiseBuffer;
    const length = Math.max(1, Math.floor(context.sampleRate * 0.12));
    const buffer = context.createBuffer(1, length, context.sampleRate);
    const channel = buffer.getChannelData(0);
    // Deterministic PRNG so synthesized transients are crisp and repeatable.
    let seed = 0x517cc1b7;
    for (let index = 0; index < length; index += 1) {
      seed = (Math.imul(seed, 1664525) + 1013904223) >>> 0;
      const white = (seed / 0xffffffff) * 2 - 1;
      const envelope = Math.pow(1 - index / length, 2.2);
      channel[index] = white * envelope;
    }
    this.noiseBuffer = buffer;
    return buffer;
  }

  private createCueBus(
    context: DemoAudioContextLike,
    cue: DemoAudioCue,
  ): { readonly input: GainNode; readonly nodes: readonly AudioNode[] } {
    const master = this.masterGainNode ?? context.destination;
    const cueGain = context.createGain();
    cueGain.gain.value = Math.min(2, Math.max(0, cue.gain));
    if (typeof context.createStereoPanner === 'function' && Math.abs(cue.pan) > 1e-4) {
      const panner = context.createStereoPanner();
      panner.pan.value = Math.min(1, Math.max(-1, cue.pan));
      cueGain.connect(panner);
      panner.connect(master);
      return { input: cueGain, nodes: [cueGain, panner] };
    }
    cueGain.connect(master);
    return { input: cueGain, nodes: [cueGain] };
  }

  private triggerCue(
    context: DemoAudioContextLike,
    cue: DemoAudioCue,
    startTime: number,
    playbackRate: number,
  ): void {
    // Evict oldest voice if voice ceiling is reached during rapid scrubbing/fire.
    while (this.activeVoices.size >= MAX_CONCURRENT_VOICES) {
      const oldest = this.activeVoices.values().next().value;
      if (oldest === undefined) break;
      oldest.stop(context.currentTime);
    }

    const timeScale = 1 / Math.min(2, Math.max(0.5, playbackRate));
    const bus = this.createCueBus(context, cue);

    if (cue.kind === 'shot') {
      this.spawnShotVoice(context, bus.input, bus.nodes, startTime, timeScale);
    } else if (cue.kind === 'headshot') {
      this.spawnHeadshotVoice(context, bus.input, bus.nodes, startTime, timeScale);
    } else if (cue.kind === 'kill') {
      this.spawnKillVoice(context, bus.input, bus.nodes, startTime, timeScale);
    } else {
      this.spawnDeathVoice(context, bus.input, bus.nodes, startTime, timeScale);
    }
  }

  private registerVoice(
    sources: readonly (OscillatorNode | AudioBufferSourceNode)[],
    nodesToDisconnect: readonly AudioNode[],
    gainNodes: readonly GainNode[],
  ): void {
    let cleaned = false;
    const cleanup = () => {
      if (cleaned) return;
      cleaned = true;
      this.activeVoices.delete(voice);
      for (const node of nodesToDisconnect) {
        try {
          node.disconnect();
        } catch {
          // Node already disconnected.
        }
      }
    };

    const voice: ActiveVoice = {
      stop: (now: number) => {
        for (const gain of gainNodes) {
          try {
            gain.gain.cancelScheduledValues?.(now);
            gain.gain.setValueAtTime?.(0, now);
            gain.gain.value = 0;
          } catch {
            // Ignore AudioParam state errors during forced stop.
          }
        }
        for (const source of sources) {
          try {
            source.stop(now);
          } catch {
            // Already stopped or not started.
          }
        }
        cleanup();
      },
    };

    this.activeVoices.add(voice);
    let remaining = sources.length;
    for (const source of sources) {
      source.addEventListener('ended', () => {
        remaining -= 1;
        if (remaining <= 0) cleanup();
      }, { once: true });
    }
  }

  private spawnShotVoice(
    context: DemoAudioContextLike,
    busInput: AudioNode,
    busNodes: readonly AudioNode[],
    startTime: number,
    timeScale: number,
  ): void {
    const duration = 0.075 * timeScale;
    const stopTime = startTime + duration;

    // Crisp transient crack (band-passed noise burst).
    const noise = context.createBufferSource();
    noise.buffer = this.ensureNoiseBuffer(context);
    const filter = context.createBiquadFilter();
    filter.type = 'bandpass';
    filter.frequency.value = 1_650;
    filter.Q.value = 1.1;
    const noiseGain = context.createGain();
    noiseGain.gain.setValueAtTime(0.28, startTime);
    noiseGain.gain.exponentialRampToValueAtTime(0.001, stopTime);
    noise.connect(filter);
    filter.connect(noiseGain);
    noiseGain.connect(busInput);

    // Subtle low-end punch transient.
    const body = context.createOscillator();
    body.type = 'triangle';
    body.frequency.setValueAtTime(160, startTime);
    body.frequency.exponentialRampToValueAtTime(48, stopTime);
    const bodyGain = context.createGain();
    bodyGain.gain.setValueAtTime(0.22, startTime);
    bodyGain.gain.exponentialRampToValueAtTime(0.001, stopTime);
    body.connect(bodyGain);
    bodyGain.connect(busInput);

    this.registerVoice(
      [noise, body],
      [noise, filter, noiseGain, body, bodyGain, ...busNodes],
      [noiseGain, bodyGain],
    );
    noise.start(startTime);
    noise.stop(stopTime);
    body.start(startTime);
    body.stop(stopTime);
  }

  private spawnKillVoice(
    context: DemoAudioContextLike,
    busInput: AudioNode,
    busNodes: readonly AudioNode[],
    startTime: number,
    timeScale: number,
  ): void {
    const duration = 0.145 * timeScale;
    const midTime = startTime + 0.032 * timeScale;
    const stopTime = startTime + duration;

    const chime = context.createOscillator();
    chime.type = 'triangle';
    chime.frequency.setValueAtTime(880, startTime);
    chime.frequency.setValueAtTime(1_320, midTime);
    const chimeGain = context.createGain();
    chimeGain.gain.setValueAtTime(0.001, startTime);
    chimeGain.gain.linearRampToValueAtTime(0.32, startTime + 0.008 * timeScale);
    chimeGain.gain.exponentialRampToValueAtTime(0.001, stopTime);
    chime.connect(chimeGain);
    chimeGain.connect(busInput);

    this.registerVoice([chime], [chime, chimeGain, ...busNodes], [chimeGain]);
    chime.start(startTime);
    chime.stop(stopTime);
  }

  private spawnHeadshotVoice(
    context: DemoAudioContextLike,
    busInput: AudioNode,
    busNodes: readonly AudioNode[],
    startTime: number,
    timeScale: number,
  ): void {
    const duration = 0.185 * timeScale;
    const stopTime = startTime + duration;

    // Dual-harmonic crisp metallic "dink" chime.
    const primary = context.createOscillator();
    primary.type = 'sine';
    primary.frequency.setValueAtTime(1_760, startTime);
    primary.frequency.exponentialRampToValueAtTime(1_480, stopTime);
    const primaryGain = context.createGain();
    primaryGain.gain.setValueAtTime(0.34, startTime);
    primaryGain.gain.exponentialRampToValueAtTime(0.001, stopTime);
    primary.connect(primaryGain);
    primaryGain.connect(busInput);

    const overtone = context.createOscillator();
    overtone.type = 'triangle';
    overtone.frequency.setValueAtTime(3_120, startTime);
    const overtoneGain = context.createGain();
    overtoneGain.gain.setValueAtTime(0.20, startTime);
    overtoneGain.gain.exponentialRampToValueAtTime(0.001, startTime + 0.095 * timeScale);
    overtone.connect(overtoneGain);
    overtoneGain.connect(busInput);

    this.registerVoice(
      [primary, overtone],
      [primary, primaryGain, overtone, overtoneGain, ...busNodes],
      [primaryGain, overtoneGain],
    );
    primary.start(startTime);
    primary.stop(stopTime);
    overtone.start(startTime);
    overtone.stop(stopTime);
  }

  private spawnDeathVoice(
    context: DemoAudioContextLike,
    busInput: AudioNode,
    busNodes: readonly AudioNode[],
    startTime: number,
    timeScale: number,
  ): void {
    const duration = 0.22 * timeScale;
    const stopTime = startTime + duration;

    const thud = context.createOscillator();
    thud.type = 'sine';
    thud.frequency.setValueAtTime(185, startTime);
    thud.frequency.exponentialRampToValueAtTime(58, stopTime);
    const filter = context.createBiquadFilter();
    filter.type = 'lowpass';
    filter.frequency.value = 420;
    const thudGain = context.createGain();
    thudGain.gain.setValueAtTime(0.30, startTime);
    thudGain.gain.exponentialRampToValueAtTime(0.001, stopTime);
    thud.connect(filter);
    filter.connect(thudGain);
    thudGain.connect(busInput);

    this.registerVoice([thud], [thud, filter, thudGain, ...busNodes], [thudGain]);
    thud.start(startTime);
    thud.stop(stopTime);
  }
}
