import { useEffect, useMemo, useRef } from 'react';

import { useTimelineEvents } from '../../data/match';
import { mediaAssetStreamPath } from '../../data/mediaAssets';
import { useNativeShell } from '../../data/nativeShell';
import type { DemoTimelineEvents, Project, TimelineClip, TimelineTrack } from '../../shared/desktop/dto';
import type { DemoAudioCue, DemoEventAudioEngine } from './demoEventAudio';
import { evaluateClipKeyframeProperty } from './keyframeEditing';
import {
  clipAudioFadeFactor,
  clipPlaybackSpeedAtLocalTime,
  clipSourceTimeAtLocalTime,
  MAX_TIMELINE_CLIP_SPEED,
  MIN_TIMELINE_CLIP_SPEED,
} from './timelineInteraction';
import { resolveTimelineMaterial } from './timelineMaterial';
import { resumeMediaAudioOutput, useMediaAudioOutput } from './mediaAudioOutput';
import { evaluateTimelineAudioMix, timelineTrackAudible } from './timelineAudioMix';

const MAX_POOLED_AUDIO_CLIPS = 32;

export interface TimelineAudioMonitorProps {
  readonly project: Project;
  readonly timelineTimeSeconds: number;
  readonly playing: boolean;
  readonly playbackRate: number;
  readonly masterGain?: number;
  readonly masterMuted?: boolean;
}

interface AudioPoolCandidate {
  readonly track: TimelineTrack;
  readonly clip: TimelineClip;
  readonly active: boolean;
}

/**
 * Downstream audio renderer for the shared Timeline Transport.
 *
 * Audio elements never publish transport time. The Program video or the
 * Timeline fallback clock remains authoritative; this bounded pool only seeks,
 * plays, pauses, mutes and evaluates gain against that clock.
 */
export function TimelineAudioMonitor({
  project,
  timelineTimeSeconds,
  playing,
  playbackRate,
  masterGain = 1,
  masterMuted = false,
}: TimelineAudioMonitorProps) {
  const shell = useNativeShell();
  const timelineTime = Math.min(project.document.duration_seconds, Math.max(0, timelineTimeSeconds));
  const candidates = useMemo(
    () => timelineAudioPool(project, timelineTime),
    [project, timelineTime],
  );
  const media = candidates.flatMap((candidate) => {
    const assetId = resolveTimelineMaterial(candidate.clip.material).streamAssetId;
    if (assetId === null) return [];
    const src = shell.mediaSrc(mediaAssetStreamPath(assetId));
    return src === null ? [] : [{ ...candidate, src }];
  });
  const unrecordedDemoIds = useMemo(() => timelineUnrecordedDemoIds(project), [project]);
  const { data: demoEvents } = useTimelineEvents(unrecordedDemoIds);

  useDemoEventPreviewAudio({
    project,
    demoEvents,
    enabled: unrecordedDemoIds.length > 0,
    timelineTimeSeconds: timelineTime,
    playing,
    playbackRate,
    masterGain,
    masterMuted,
  });

  return (
    <div
      className="hidden"
      aria-hidden="true"
      data-audio-pool-size={media.length}
      data-demo-event-audio-demos={unrecordedDemoIds.length}
    >
      {media.map(({ track, clip, active, src }) => (
        <PooledTimelineAudio
          key={`${track.id}:${clip.id}`}
          track={track}
          clip={clip}
          src={src}
          timelineTimeSeconds={timelineTime}
          active={active}
          audible={timelineTrackAudible(project, track)}
          playing={playing}
          transportRate={playbackRate}
          masterGain={masterGain}
          masterMuted={masterMuted}
          fps={project.document.fps}
        />
      ))}
    </div>
  );
}

export function timelineAudioPool(project: Project, timelineTimeSeconds: number): AudioPoolCandidate[] {
  const active: AudioPoolCandidate[] = [];
  const warm: AudioPoolCandidate[] = [];
  const seen = new Set<string>();
  const add = (target: AudioPoolCandidate[], track: TimelineTrack, clip: TimelineClip, isActive: boolean) => {
    const key = `${track.id}:${clip.id}`;
    if (seen.has(key)) return;
    seen.add(key);
    target.push({ track, clip, active: isActive });
  };

  for (const track of project.document.tracks.filter((candidate) => candidate.kind === 'audio' && !candidate.hidden)) {
    const clips = [...track.clips]
      .filter((clip) => clip.placement.enabled && resolveTimelineMaterial(clip.material).streamAssetId !== null)
      .toSorted((left, right) => left.placement.start - right.placement.start);
    const activeClips = clips.filter((clip) => isClipActive(clip, timelineTimeSeconds));
    for (const clip of activeClips) add(active, track, clip, true);
    const previous = clips.toReversed().find((clip) => (
      clip.placement.start + clip.placement.duration <= timelineTimeSeconds
    ));
    const next = clips.find((clip) => clip.placement.start > timelineTimeSeconds);
    if (previous !== undefined) add(warm, track, previous, false);
    if (next !== undefined) add(warm, track, next, false);
  }
  return [...active, ...warm].slice(0, MAX_POOLED_AUDIO_CLIPS);
}

function PooledTimelineAudio({
  track,
  clip,
  src,
  timelineTimeSeconds,
  active,
  audible,
  playing,
  transportRate,
  masterGain,
  masterMuted,
  fps,
}: {
  readonly track: TimelineTrack;
  readonly clip: TimelineClip;
  readonly src: string;
  readonly timelineTimeSeconds: number;
  readonly active: boolean;
  readonly audible: boolean;
  readonly playing: boolean;
  readonly transportRate: number;
  readonly masterGain: number;
  readonly masterMuted: boolean;
  readonly fps: number;
}) {
  const audioRef = useRef<HTMLAudioElement>(null);
  const localTime = Math.min(
    clip.placement.duration,
    Math.max(0, timelineTimeSeconds - clip.placement.start),
  );
  const desiredSourceTime = clipSourceTimeAtLocalTime(clip, localTime);
  const playbackSpeed = clipPlaybackSpeedAtLocalTime(clip, localTime);
  const desiredTimeRef = useRef(desiredSourceTime);
  // oxlint-disable-next-line react/refs -- latest-value ref for handlers and effects; render does not read it
  desiredTimeRef.current = desiredSourceTime;
  const output = evaluateTimelineAudioMix(track, clip, timelineTimeSeconds);
  const canPlay = active
    && audible
    && !clip.placement.reverse
    && clip.placement.frame_hold_source_time === null;
  const muted = !canPlay || masterMuted || masterGain <= 0;
  useMediaAudioOutput(audioRef, output.outputVolume * masterGain, output.clipPan, output.trackPan, muted);

  const seekLatest = () => {
    const audio = audioRef.current;
    if (audio === null || audio.seeking) return;
    const tolerance = playing ? 0.2 : 0.5 / Math.max(1, fps);
    if (Math.abs(audio.currentTime - desiredTimeRef.current) <= tolerance) return;
    try {
      audio.currentTime = desiredTimeRef.current;
    } catch {
      // Metadata has not arrived. loadedmetadata/loadeddata retries below.
    }
  };

  useEffect(seekLatest, [active, clip, desiredSourceTime, fps, playing]);

  useEffect(() => {
    const audio = audioRef.current;
    if (audio === null) return;
    audio.playbackRate = Math.min(
      MAX_TIMELINE_CLIP_SPEED,
      Math.max(MIN_TIMELINE_CLIP_SPEED, playbackSpeed * (transportRate > 0 ? transportRate : 1)),
    );
    if (!canPlay || !playing || transportRate <= 0) {
      if (!audio.paused) audio.pause();
      return;
    }
    resumeMediaAudioOutput();
    void audio.play().catch(() => {
      // A later explicit transport action can retry a WebView2 media refusal.
    });
    return () => {
      if (!audio.paused) audio.pause();
    };
  }, [canPlay, playbackSpeed, playing, transportRate]);

  return (
    <audio
      ref={audioRef}
      src={src}
      preload={active ? 'auto' : 'metadata'}
      muted={muted}
      controls={false}
      data-timeline-audio-clip-id={clip.id}
      data-timeline-audio-track-id={track.id}
      data-timeline-audio-active={active}
      data-timeline-audio-muted={muted}
      data-timeline-audio-source-time={desiredSourceTime}
      data-timeline-audio-canonical-volume={output.clipVolume}
      data-timeline-audio-track-volume={output.trackVolume}
      data-timeline-audio-clip-pan={output.clipPan}
      data-timeline-audio-track-pan={output.trackPan}
      data-timeline-audio-fade-factor={output.fadeFactor}
      data-timeline-audio-output-volume={output.outputVolume}
      onLoadedMetadata={seekLatest}
      onLoadedData={seekLatest}
      onSeeked={seekLatest}
    />
  );
}

function isClipActive(clip: TimelineClip, timelineTimeSeconds: number): boolean {
  const epsilon = 1e-6;
  return timelineTimeSeconds + epsilon >= clip.placement.start
    && timelineTimeSeconds < clip.placement.start + clip.placement.duration - epsilon;
}

export function evaluateTimelineAudio(clip: TimelineClip, localTime: number) {
  const canonicalVolume = evaluateClipKeyframeProperty(clip, 'volume', localTime, clip.placement.volume);
  const fadeFactor = clipAudioFadeFactor(clip, localTime);
  return { canonicalVolume, fadeFactor, outputVolume: canonicalVolume * fadeFactor };
}

/** Unique Demo IDs belonging to enabled, unrecorded Demo clips on visible tracks. */
export function timelineUnrecordedDemoIds(project: Project): string[] {
  const ids = new Set<string>();
  for (const track of project.document.tracks) {
    if (track.hidden || track.kind === 'audio') continue;
    for (const clip of track.clips) {
      if (
        clip.capture_intent !== null
        && clip.placement.enabled
        && clip.placement.frame_hold_source_time === null
        && resolveTimelineMaterial(clip.material, clip.placement).streamAssetId === null
      ) {
        ids.add(clip.capture_intent.demo_id);
      }
    }
  }
  return [...ids];
}

interface LoadedDemoAudioModule {
  readonly engine: DemoEventAudioEngine;
  readonly collectCues: (
    project: Project,
    eventsByDemoId: Readonly<Record<string, DemoTimelineEvents | undefined>>,
  ) => DemoAudioCue[];
}

function useDemoEventPreviewAudio({
  project,
  demoEvents,
  enabled,
  timelineTimeSeconds,
  playing,
  playbackRate,
  masterGain,
  masterMuted,
}: {
  readonly project: Project;
  readonly demoEvents: Readonly<Record<string, DemoTimelineEvents | undefined>>;
  readonly enabled: boolean;
  readonly timelineTimeSeconds: number;
  readonly playing: boolean;
  readonly playbackRate: number;
  readonly masterGain: number;
  readonly masterMuted: boolean;
}) {
  const loadedRef = useRef<LoadedDemoAudioModule | null>(null);
  const loadingRef = useRef(false);
  const unmountedRef = useRef(false);
  const cuesRef = useRef<{
    project: Project;
    demoEvents: Readonly<Record<string, DemoTimelineEvents | undefined>>;
    cues: DemoAudioCue[];
  } | null>(null);
  const latestStateRef = useRef({
    project,
    demoEvents,
    timelineTimeSeconds,
    playing,
    playbackRate,
    masterGain,
    masterMuted,
  });
  // oxlint-disable-next-line react/refs -- latest-value ref for async module hydration; render does not read it
  latestStateRef.current = {
    project,
    demoEvents,
    timelineTimeSeconds,
    playing,
    playbackRate,
    masterGain,
    masterMuted,
  };

  useEffect(() => {
    if (!enabled) {
      loadedRef.current?.engine.stopAll();
      return;
    }

    const syncLoaded = (loaded: LoadedDemoAudioModule) => {
      const current = latestStateRef.current;
      let cached = cuesRef.current;
      if (cached === null || cached.project !== current.project || cached.demoEvents !== current.demoEvents) {
        cached = {
          project: current.project,
          demoEvents: current.demoEvents,
          cues: loaded.collectCues(current.project, current.demoEvents),
        };
        cuesRef.current = cached;
      }
      loaded.engine.sync({
        timelineTimeSeconds: current.timelineTimeSeconds,
        playing: current.playing,
        playbackRate: current.playbackRate,
        masterGain: current.masterGain,
        masterMuted: current.masterMuted,
        cues: cached.cues,
      });
    };

    if (loadedRef.current !== null) {
      syncLoaded(loadedRef.current);
      return;
    }
    if (!playing || loadingRef.current) return;

    loadingRef.current = true;
    void import('./demoEventAudio').then((module) => {
      loadingRef.current = false;
      if (unmountedRef.current) return;
      const loaded: LoadedDemoAudioModule = {
        engine: new module.DemoEventAudioEngine(),
        collectCues: module.collectUnrecordedDemoAudioCues,
      };
      loadedRef.current = loaded;
      syncLoaded(loaded);
    }).catch(() => {
      loadingRef.current = false;
    });
  }, [demoEvents, enabled, masterGain, masterMuted, playbackRate, playing, project, timelineTimeSeconds]);

  useEffect(() => {
    unmountedRef.current = false;
    return () => {
      unmountedRef.current = true;
      loadedRef.current?.engine.dispose();
      loadedRef.current = null;
      cuesRef.current = null;
    };
  }, []);
}
