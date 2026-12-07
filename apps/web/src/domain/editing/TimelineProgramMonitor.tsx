import { t } from '@lingui/core/macro';
import { Trans } from '@lingui/react/macro';
import { ChevronLeft, ChevronRight, ChevronsLeft, ChevronsRight, LoaderCircle, Pause, Play } from 'lucide-react';
import { memo, useCallback, useEffect, useLayoutEffect, useMemo, useRef, useState } from 'react';

import { mediaAssetProxyStreamPath, mediaAssetStreamPath } from '../../data/mediaAssets';
import { useNativeShell } from '../../data/nativeShell';
import { Button, cn } from '../../design/primitives';
import { formatTimelinePosition, type TimelineTimeDisplayMode } from '../../design/timeline';
import type { ExportJobRecord, MediaAsset, NestedSequenceMedia, Project, TimelineClip, TimelineClipMaterializationState, TimelineTrack } from '../../shared/desktop/dto';
import { evaluateClipKeyframeProperty, setClipTransformAtTime } from './keyframeEditing';
import {
  clipAudioFadeFactor,
  clipLocalTimeAtSourceTime,
  clipPlaybackSpeedAtLocalTime,
  clipSourceTimeAtLocalTime,
  MAX_TIMELINE_CLIP_SPEED,
  MIN_TIMELINE_CLIP_SPEED,
} from './timelineInteraction';
import type { TimelineRollingPreview, TimelineSlidePreview } from './timelineInteraction';
import { evaluatePreviewTransform, evaluatePreviewTransition, evaluatePreviewFilter } from './programVisual';
import { resolveTimelineMaterial } from './timelineMaterial';
import { TimelineAudioMonitor } from './TimelineAudioMonitor';
import { resumeMediaAudioOutput, useMediaAudioOutput } from './mediaAudioOutput';
import { evaluateTimelineAudioMix, timelineTrackAudible } from './timelineAudioMix';
import { activeProjectRenderPreview, projectRenderPreviewStreamPath } from './renderPreview';
import { multicamAnglesAtTime } from './multicamEditing';
import { PooledCameraPreview, type CameraPreviewEntry } from './PooledCameraPreview';
import { usePreviewVideoSeek } from './usePreviewVideoSeek';

interface PreviewMedia {
  readonly clip: TimelineClip;
  readonly src: string;
}

interface StoryPreviewMedia extends PreviewMedia {
  readonly mediaKey: string;
  readonly desired: boolean;
}

interface OverlayPreviewMedia extends PreviewMedia {
  readonly track: TimelineTrack;
}

interface ImagePreviewMedia extends PreviewMedia {
  readonly trackId: string;
  readonly layer: number;
}

interface PreviewReadiness {
  readonly previewKey: string;
  readonly readyKeys: ReadonlySet<string>;
}

interface ProgramTextOverlay {
  readonly clip: TimelineClip;
  readonly text: NonNullable<TimelineClip['text']>;
  readonly x: number;
  readonly y: number;
  readonly opacity: number;
  readonly layer: number;
}

type PreviewPoolRole = 'program' | 'trim';
type PreviewSlot = 'left' | 'right' | 'slide-previous' | 'slide-in' | 'slide-out' | 'slide-next';
const EMPTY_DELIVERY_STATES = new Map<string, TimelineClipMaterializationState>();
const EMPTY_MEDIA_ASSETS = new Map<string, MediaAsset>();
const EMPTY_NESTED_SEQUENCE_MEDIA = new Map<string, NestedSequenceMedia>();
const EMPTY_RENDER_PREVIEWS: readonly ExportJobRecord[] = [];
const EMPTY_CLIPS: readonly TimelineClip[] = [];

export interface TimelineProgramMonitorProps {
  readonly showHeader?: boolean;
  readonly project: Project;
  readonly deliveryStateByClipId?: ReadonlyMap<string, TimelineClipMaterializationState>;
  readonly mediaAssetsById?: ReadonlyMap<string, MediaAsset>;
  readonly useMediaProxies?: boolean;
  readonly renderPreviews?: readonly ExportJobRecord[];
  readonly nestedSequenceMediaByClipId?: ReadonlyMap<string, NestedSequenceMedia>;
  readonly timelineTimeSeconds: number;
  readonly seekRevision?: number;
  /** The Timeline footer's TC / frames choice; the transport readout prints the same form. */
  readonly timeDisplayMode: TimelineTimeDisplayMode;
  readonly selectedClipId: string | null;
  readonly readOnly: boolean;
  readonly playing: boolean;
  readonly playbackRate: number;
  readonly rollingPreview: TimelineRollingPreview | null;
  readonly slidePreview: TimelineSlidePreview | null;
  readonly playbackRange: { readonly start: number; readonly end: number } | null;
  readonly onTogglePlayback: () => void;
  readonly onShuttle: (direction: -1 | 0 | 1) => void;
  readonly onStepFrame: (direction: -1 | 1) => void;
  readonly onTimelineTimeChange: (seconds: number, source?: 'playback') => void;
  readonly onPlaybackEnd: () => void;
  readonly onReplaceClip: (clip: TimelineClip) => void;
  readonly multicamSwitchPending?: boolean;
  readonly onSwitchMulticamAngle?: ((groupId: string, angle: number, time: number) => void) | undefined;
}

/**
 * Timeline-owned Program Monitor.
 *
 * The timeline is the only transport. This Module keeps the previous/current/
 * next media elements mounted by Timeline Clip identity, seeks the selected
 * source imperatively, and swaps the presented element only after the target
 * has decoded a frame. Clip changes therefore do not blank the visible monitor.
 */
export function TimelineProgramMonitor({
  showHeader = true,
  project,
  deliveryStateByClipId = EMPTY_DELIVERY_STATES,
  mediaAssetsById = EMPTY_MEDIA_ASSETS,
  useMediaProxies = false,
  renderPreviews = EMPTY_RENDER_PREVIEWS,
  nestedSequenceMediaByClipId = EMPTY_NESTED_SEQUENCE_MEDIA,
  timelineTimeSeconds,
  timeDisplayMode,
  selectedClipId,
  readOnly,
  playing,
  playbackRate,
  rollingPreview,
  slidePreview,
  playbackRange,
  onTogglePlayback,
  onShuttle,
  onStepFrame,
  onTimelineTimeChange,
  seekRevision = 0,
  onPlaybackEnd,
  onReplaceClip,
  multicamSwitchPending = false,
  onSwitchMulticamAngle,
}: TimelineProgramMonitorProps) {
  const shell = useNativeShell();
  const story = project.document.tracks.find((track) => track.id === project.document.story_track_id) ?? null;
  const clips = story?.clips ?? EMPTY_CLIPS;
  const storyOutputEnabled = story !== null && !story.hidden;
  const targetTimelineTime = Math.min(
    project.document.duration_seconds,
    Math.max(0, timelineTimeSeconds),
  );
  const transportStart = Math.max(0, playbackRange?.start ?? 0);
  const transportEnd = Math.min(project.document.duration_seconds, playbackRange?.end ?? project.document.duration_seconds);
  const selectedIndex = clipIndexAtTimelineTime(
    clips,
    targetTimelineTime,
    project.document.duration_seconds,
    project.document.fps,
  );
  const selected = selectedIndex < 0 ? null : clips[selectedIndex] ?? null;
  const activeRenderPreview = rollingPreview !== null || slidePreview !== null || playbackRate < 0
    ? null
    : activeProjectRenderPreview(renderPreviews, project.revision, targetTimelineTime);
  const activeRenderPreviewSrc = activeRenderPreview === null
    ? null
    : shell.mediaSrc(projectRenderPreviewStreamPath(activeRenderPreview.job.id));
  const [presentedRenderPreviewId, setPresentedRenderPreviewId] = useState<string | null>(null);
  const activeRenderPreviewId = activeRenderPreview?.job.id ?? null;
  useLayoutEffect(() => {
    // A decoded frame belongs to the mounted video, even when the same job is revisited.
    // oxlint-disable-next-line react/set-state-in-effect -- the presented flag belongs to the mounted video element, so a job change must clear it before the next decoded frame reports
    setPresentedRenderPreviewId(null);
  }, [activeRenderPreviewId]);
  const renderPreviewPresented = activeRenderPreview !== null
    && activeRenderPreviewSrc !== null
    && presentedRenderPreviewId === activeRenderPreview.job.id;
  const selectedDeliveryState = selected === null ? undefined : deliveryStateByClipId.get(selected.id);
  const selectedMaterial = selected === null ? null : resolveTimelineMaterial(selected.material);
  const selectedNestedMedia = selected === null ? null : nestedSequenceMediaByClipId.get(selected.id) ?? null;
  const targetId = !storyOutputEnabled
    || selected?.placement.enabled !== true
    || (selectedMaterial?.streamAssetId === null && selectedNestedMedia?.status !== 'ready')
    || (selected !== null && isStillImageTimelineClip(selected))
    ? null
    : selected?.id ?? null;
  const previewOffsetSeconds = selected === null
    ? 0
    : targetTimelineTime - selected.placement.start;
  const rollingLeft = rollingPreview === null ? null : clips.find((clip) => clip.id === rollingPreview.leftClipId) ?? null;
  const rollingRight = rollingPreview === null ? null : clips.find((clip) => clip.id === rollingPreview.rightClipId) ?? null;
  const rollingActive = storyOutputEnabled
    && rollingLeft !== null
    && rollingRight !== null
    && resolveTimelineMaterial(rollingLeft.material).streamAssetId !== null
    && resolveTimelineMaterial(rollingRight.material).streamAssetId !== null;
  const slidePrevious = slidePreview === null ? null : clips.find((clip) => clip.id === slidePreview.previousClipId) ?? null;
  const slideClip = slidePreview === null ? null : clips.find((clip) => clip.id === slidePreview.clipId) ?? null;
  const slideNext = slidePreview === null ? null : clips.find((clip) => clip.id === slidePreview.nextClipId) ?? null;
  const slideActive = storyOutputEnabled
    && slidePrevious !== null
    && slideClip !== null
    && slideNext !== null
    && [slidePrevious, slideClip, slideNext].every((clip) => resolveTimelineMaterial(clip.material).streamAssetId !== null);
  const desiredMedia = useMemo(() => {
    const result: PreviewMedia[] = [];
    for (const clip of clips) {
      if (isStillImageTimelineClip(clip)) continue;
      if (clip.material.kind === 'sequence') {
        const nested = nestedSequenceMediaByClipId.get(clip.id);
        if (nested?.status !== 'ready' || nested.preview_job_id === null) continue;
        const src = shell.mediaSrc(projectRenderPreviewStreamPath(nested.preview_job_id));
        if (src !== null) result.push({ clip, src });
        continue;
      }
      const assetId = resolveTimelineMaterial(clip.material).streamAssetId;
      if (assetId === null) continue;
      const src = shell.mediaSrc(programPreviewStreamPath(assetId, mediaAssetsById, useMediaProxies));
      if (src !== null) result.push({ clip, src });
    }
    return result;
  }, [clips, mediaAssetsById, nestedSequenceMediaByClipId, shell, useMediaProxies]);
  const [retainedVideo, setRetainedVideo] = useState<StoryPreviewMedia | null>(null);
  const [mountedStorySources, setMountedStorySources] = useState<ReadonlyMap<string, readonly string[]>>(new Map());
  const media = useMemo<StoryPreviewMedia[]>(() => {
    const result = desiredMedia.flatMap((item) => {
      const mounted = mountedStorySources.get(item.clip.id) ?? [item.src];
      const sources = mounted.includes(item.src) ? mounted : [...mounted.slice(-1), item.src];
      return sources.map((src) => ({
        clip: item.clip,
        src,
        mediaKey: `${item.clip.id}:${src}`,
        desired: src === item.src,
      }));
    });
    if (retainedVideo !== null && !result.some((item) => item.mediaKey === retainedVideo.mediaKey)) {
      result.push({ ...retainedVideo, desired: false });
    }
    return result;
  }, [desiredMedia, mountedStorySources, retainedVideo]);
  const targetMediaKey = targetId === null
    ? null
    : media.find((item) => item.clip.id === targetId && item.desired)?.mediaKey ?? null;
  const [presentedMediaKey, setPresentedMediaKey] = useState<string | null>(targetMediaKey);
  const [presentedCamera, setPresentedCamera] = useState<CameraPreviewEntry | null>(null);
  const cameraMedia = useMemo(() => {
    const result: CameraPreviewEntry[] = [];
    if (storyOutputEnabled) for (const index of [selectedIndex - 1, selectedIndex, selectedIndex + 1]) {
      const clip = clips[index];
      if (clip?.placement.enabled === true && clip.capture_intent !== null && clip.material.kind === 'planned') {
        result.push({ key: JSON.stringify([project.id, project.revision, clip.id]), projectId: project.id, clip, revision: project.revision });
      }
    }
    if (presentedCamera !== null && !result.some((entry) => entry.key === presentedCamera.key)) result.push(presentedCamera);
    return result;
  }, [clips, selectedIndex, project.id, project.revision, presentedCamera, storyOutputEnabled]);
  const targetCameraKey = storyOutputEnabled && selected?.placement.enabled === true
    && selected.material.kind === 'planned' && selected.capture_intent !== null
    ? JSON.stringify([project.id, project.revision, selected.id]) : null;
  const activeCameraKey = renderPreviewPresented || rollingActive || slideActive ? null : targetCameraKey;
  const targetCameraKeyRef = useRef(activeCameraKey);
  useLayoutEffect(() => {
    targetCameraKeyRef.current = activeCameraKey;
    return () => { targetCameraKeyRef.current = null; };
  }, [activeCameraKey]);
  useEffect(() => {
    // oxlint-disable-next-line react/set-state-in-effect -- keeps the previous source of each clip mounted beside its new source so the last presented frame survives until the replacement decodes
    setMountedStorySources((current) => {
      let changed = false;
      const next = new Map<string, readonly string[]>();
      for (const item of desiredMedia) {
        const sources = current.get(item.clip.id) ?? [];
        const replacement = sources.includes(item.src) ? sources : [...sources.slice(-1), item.src];
        if (replacement !== sources) changed = true;
        next.set(item.clip.id, replacement);
      }
      if (next.size !== current.size) changed = true;
      return changed ? next : current;
    });
  }, [desiredMedia]);
  const [overlayReadyIds, setOverlayReadyIds] = useState<ReadonlySet<string>>(new Set());
  const [imageReadyIds, setImageReadyIds] = useState<ReadonlySet<string>>(new Set());
  const rollingPreviewKey = rollingPreview === null ? '' : `${rollingPreview.leftClipId}:${rollingPreview.rightClipId}`;
  const slidePreviewKey = slidePreview === null ? '' : `${slidePreview.previousClipId}:${slidePreview.clipId}:${slidePreview.nextClipId}`;
  const [rollingReadiness, setRollingReadiness] = useState<PreviewReadiness>({ previewKey: '', readyKeys: new Set() });
  const [slideReadiness, setSlideReadiness] = useState<PreviewReadiness>({ previewKey: '', readyKeys: new Set() });
  const rollingReadyIds = rollingReadiness.previewKey === rollingPreviewKey ? rollingReadiness.readyKeys : new Set<string>();
  const slideReadyKeys = slideReadiness.previewKey === slidePreviewKey ? slideReadiness.readyKeys : new Set<string>();
  const rollingReady = rollingActive
    && rollingReadyIds.has(rollingLeft.id)
    && rollingReadyIds.has(rollingRight.id);
  const desiredMediaKeyForClip = (clip: TimelineClip) => media.find((item) => item.clip.id === clip.id && item.desired)?.mediaKey ?? '';
  const slideClipMediaKey = slideClip === null ? '' : desiredMediaKeyForClip(slideClip);
  const slidePreviousMediaKey = slidePrevious === null ? '' : desiredMediaKeyForClip(slidePrevious);
  const slideNextMediaKey = slideNext === null ? '' : desiredMediaKeyForClip(slideNext);
  const slideReady = slideActive
    && slideClipMediaKey !== ''
    && ['program', 'trim'].every((role) => slideReadyKeys.has(`${slideClipMediaKey}:${role}`))
    && slideReadyKeys.has(`${slidePreviousMediaKey}:program`)
    && slideReadyKeys.has(`${slideNextMediaKey}:program`);
  const timelineTimeRef = useRef(targetTimelineTime);
  const onTimelineTimeChangeRef = useRef(onTimelineTimeChange);
  const onPlaybackEndRef = useRef(onPlaybackEnd);
  // oxlint-disable-next-line react/refs -- the transport time is published during render so readTimelineTime and the playback loop see it before any child effect runs
  timelineTimeRef.current = targetTimelineTime;
  const readTimelineTime = useCallback(() => timelineTimeRef.current, []);
  // oxlint-disable-next-line react/refs -- latest-callback ref read by the playback frame loop, which must not restart when the parent callback changes
  onTimelineTimeChangeRef.current = onTimelineTimeChange;
  // oxlint-disable-next-line react/refs -- latest-callback ref read by the playback frame loop, which must not restart when the parent callback changes
  onPlaybackEndRef.current = onPlaybackEnd;

  const pooledMedia = useMemo(() => media.flatMap((item) => [
    { ...item, role: 'program' as const },
    { ...item, role: 'trim' as const },
  ]), [media]);
  const overlayMedia = useMemo(() => {
    const result: OverlayPreviewMedia[] = [];
    for (const track of project.document.tracks) {
      if (track.id === project.document.story_track_id
        || track.hidden
        || (track.kind !== 'video' && track.kind !== 'overlay')) continue;
      for (const clip of track.clips) {
        if (!clip.placement.enabled || isStillImageTimelineClip(clip)) continue;
        if (clip.material.kind === 'sequence') {
          const nested = nestedSequenceMediaByClipId.get(clip.id);
          if (nested?.status !== 'ready' || nested.preview_job_id === null) continue;
          const src = shell.mediaSrc(projectRenderPreviewStreamPath(nested.preview_job_id));
          if (src !== null) result.push({ track, clip, src });
          continue;
        }
        const assetId = resolveTimelineMaterial(clip.material).streamAssetId;
        if (assetId === null) continue;
        const src = shell.mediaSrc(programPreviewStreamPath(assetId, mediaAssetsById, useMediaProxies));
        if (src !== null) result.push({
          track,
          clip,
          src,
        });
      }
    }
    return result;
  }, [mediaAssetsById, nestedSequenceMediaByClipId, project.document.story_track_id, project.document.tracks, shell, useMediaProxies]);
  const imageMedia = useMemo(() => {
    const result: ImagePreviewMedia[] = [];
    for (const track of project.document.tracks) {
      if (track.hidden) continue;
      for (const clip of track.clips) {
        if (!clip.placement.enabled || !isStillImageTimelineClip(clip)) continue;
        const assetId = resolveTimelineMaterial(clip.material).streamAssetId;
        if (assetId === null) continue;
        const src = shell.mediaSrc(programPreviewStreamPath(assetId, mediaAssetsById, useMediaProxies));
        if (src !== null) result.push({
          trackId: track.id,
          layer: track.id === project.document.story_track_id ? 0 : 1 + track.order,
          clip,
          src,
        });
      }
    }
    return result;
  }, [mediaAssetsById, project.document.story_track_id, project.document.tracks, shell, useMediaProxies]);
  const textOverlays = programTextOverlays(project, targetTimelineTime);
  const multicamAngles = multicamAnglesAtTime(project, targetTimelineTime);
  const multicamMedia = useMemo(() => multicamAngles.flatMap((angle) => {
    if (angle.clip.material.kind !== 'asset' && angle.clip.material.kind !== 'take') return [];
    const src = shell.mediaSrc(programPreviewStreamPath(angle.clip.material.asset_id, mediaAssetsById, useMediaProxies));
    return src === null ? [] : [{ ...angle, src }];
  }), [mediaAssetsById, multicamAngles, shell, useMediaProxies]);
  const hasProgramStage = activeRenderPreviewSrc !== null
    || cameraMedia.length > 0
    || media.length > 0
    || overlayMedia.length > 0
    || imageMedia.length > 0
    || textOverlays.length > 0;

  useEffect(() => {
    if (targetMediaKey === null && targetCameraKey === null) {
      // oxlint-disable-next-line react/set-state-in-effect -- releases the retained media, camera and presentation once the transport has nothing left to present
      setPresentedMediaKey(null);
      setRetainedVideo(null);
      setPresentedCamera(null);
    }
  }, [targetMediaKey, targetCameraKey]);

  useEffect(() => {
    const renderPreviewDrivesForward = renderPreviewPresented
      && activeRenderPreview !== null
      && playbackRate > 0;
    const videoDrivesForward = renderPreviewDrivesForward || (playbackRange === null
      && playbackRate > 0
      && targetMediaKey !== null
      && presentedMediaKey === targetMediaKey
      && selected?.placement.reverse !== true
      && selected?.placement.frame_hold_source_time === null);
    if (!playing || videoDrivesForward) return undefined;
    let frame = 0;
    let previous = performance.now();
    const tick = (now: number) => {
      const elapsed = Math.max(0, now - previous) / 1_000;
      previous = now;
      const next = advanceTimelineTransport(
        timelineTimeRef.current,
        elapsed,
        playbackRate,
        transportEnd,
        transportStart,
      );
      timelineTimeRef.current = next;
      onTimelineTimeChangeRef.current(next, 'playback');
      if (transportReachedBoundary(next, playbackRate, transportEnd, transportStart)) {
        if (playbackRange !== null) {
          const restart = playbackRate < 0 ? transportEnd : transportStart;
          timelineTimeRef.current = restart;
          onTimelineTimeChangeRef.current(restart);
          frame = requestAnimationFrame(tick);
          return;
        }
        onPlaybackEndRef.current();
        return;
      }
      frame = requestAnimationFrame(tick);
    };
    frame = requestAnimationFrame(tick);
    return () => cancelAnimationFrame(frame);
  }, [activeRenderPreview, playbackRange, playbackRate, playing, presentedMediaKey, renderPreviewPresented, selected?.placement.frame_hold_source_time, selected?.placement.reverse, targetMediaKey, transportEnd, transportStart]);

  return (
    <section
      className="@container/program flex min-h-0 min-w-0 flex-col overflow-hidden border-r border-divider bg-bg"
      aria-label={t`视频预览`}
      data-monitor-selected-clip-id={selectedClipId ?? ''}
      data-monitor-target-clip-id={targetId ?? (targetCameraKey === null ? '' : selected?.id ?? '')}
      data-monitor-read-only={readOnly}
      data-monitor-playing={playing}
      data-monitor-duration={project.document.duration_seconds}
      data-monitor-playback-range={playbackRange === null ? '' : `${transportStart}:${transportEnd}`}
      data-monitor-mode={slideActive ? 'slide' : rollingActive ? 'rolling' : 'program'}
      data-monitor-rolling-left-clip-id={rollingPreview?.leftClipId ?? ''}
      data-monitor-rolling-right-clip-id={rollingPreview?.rightClipId ?? ''}
      data-monitor-slide-previous-clip-id={slidePreview?.previousClipId ?? ''}
      data-monitor-slide-clip-id={slidePreview?.clipId ?? ''}
      data-monitor-slide-next-clip-id={slidePreview?.nextClipId ?? ''}
      data-monitor-pool-size={pooledMedia.length}
      data-monitor-camera-pool-size={cameraMedia.length}
    >
      <TimelineAudioMonitor
        project={project}
        timelineTimeSeconds={targetTimelineTime}
        playing={playing}
        playbackRate={playbackRate}
      />
      {showHeader ? <header className="flex h-[var(--h-ctl-md)] flex-none items-center border-b border-divider bg-bg px-4 text-xs font-semibold text-text">
        {slideActive ? <Trans>滑动编辑预览</Trans> : rollingActive ? <Trans>滚动编辑预览</Trans> : <Trans>视频预览</Trans>}
      </header> : null}
      {!hasProgramStage ? (
        <div className="flex min-h-0 flex-1 flex-col bg-media">
          <div className="flex min-h-0 flex-1 flex-col items-center justify-center p-5 text-center text-on-media">
            <h2 className="font-heading text-2xl">{selected?.name ?? project.name}</h2>
            <p className="mt-2 text-base text-on-media-muted">
              {selected === null ? <Trans>从时间轴选择一个片段</Trans> : materialLabel(selected, selectedDeliveryState)}
            </p>
          </div>
          <ProgramTransportBar
            title={selected?.name}
            sourceStatus={programSourceStatus(selected, selectedDeliveryState, targetCameraKey !== null, renderPreviewPresented)}
            playing={playing}
            playbackRate={playbackRate}
            fps={project.document.fps}
            timeDisplayMode={timeDisplayMode}
            timeSeconds={targetTimelineTime}
            onTogglePlayback={onTogglePlayback}
            onShuttle={onShuttle}
            onStepFrame={onStepFrame}
          />
        </div>
      ) : (
        <div className="flex min-h-0 flex-1 flex-col bg-media">
          <div className="relative flex min-h-0 flex-1 items-center justify-center overflow-hidden" style={{ containerType: 'size' }}>
            <div
              className="relative max-h-full max-w-full overflow-hidden bg-media"
              style={{
                containerType: 'size',
                aspectRatio: `${project.document.width} / ${project.document.height}`,
                width: `min(100cqw, ${project.document.width / project.document.height * 100}cqh)`,
                height: `min(100cqh, ${project.document.height / project.document.width * 100}cqw)`,
              }}
              aria-label={t`节目画布`}
              role="group"
              data-program-stage
            >
              {pooledMedia.map(({ clip, src, mediaKey, desired, role }) => {
                const rollingSide: PreviewSlot | null = !rollingActive || role !== 'program'
                  ? null
                  : clip.id === rollingLeft.id
                    ? 'left'
                    : clip.id === rollingRight.id
                      ? 'right'
                      : null;
                const slideSlot: PreviewSlot | null = !slideActive
                  ? null
                  : clip.id === slidePrevious.id && role === 'program'
                    ? 'slide-previous'
                    : clip.id === slideClip.id && role === 'program'
                      ? 'slide-in'
                      : clip.id === slideClip.id && role === 'trim'
                        ? 'slide-out'
                        : clip.id === slideNext.id && role === 'program'
                          ? 'slide-next'
                          : null;
                const previewSlot = slideSlot ?? rollingSide;
                const isTarget = slideActive
                  ? slideSlot !== null
                  : rollingActive
                    ? rollingSide !== null
                    : role === 'program' && clip.id === targetId && desired;
                const isPresented = renderPreviewPresented || !storyOutputEnabled
                  ? false
                  : slideActive
                    ? slideReady ? slideSlot !== null && desired : role === 'program' && mediaKey === presentedMediaKey
                    : rollingActive
                      ? rollingReady ? rollingSide !== null && desired : role === 'program' && mediaKey === presentedMediaKey
                      : role === 'program' && mediaKey === presentedMediaKey;
                const rollingDelta = rollingPreview === null ? 0 : targetTimelineTime - rollingPreview.editTime;
                const offset = previewSlot === 'left' && playbackRange !== null
                  ? Math.min(clip.placement.duration, Math.max(0, clip.placement.duration - 1 / project.document.fps + rollingDelta))
                  : previewSlot === 'right' && playbackRange !== null
                    ? Math.min(clip.placement.duration, Math.max(0, rollingDelta))
                    : previewSlot === 'left'
                  || previewSlot === 'slide-previous'
                  || previewSlot === 'slide-out'
                  ? Math.max(0, clip.placement.duration - 1 / project.document.fps)
                  : previewSlot === 'right'
                    || previewSlot === 'slide-in'
                    || previewSlot === 'slide-next'
                    ? 0
                    : isTarget ? previewOffsetSeconds : 0;
                const poolKey = `${mediaKey}:${role}`;
                const audioMix = story === null
                  ? { outputVolume: 0, clipPan: 0, trackPan: 0 }
                  : evaluateTimelineAudioMix(story, clip, clip.placement.start + offset);
                return (
                  <PooledPreviewVideo
                    key={poolKey}
                    clip={clip}
                    src={src}
                    poolRole={role}
                    fps={project.document.fps}
                    projectWidth={project.document.width}
                    projectHeight={project.document.height}
                    offsetSeconds={offset}
                    target={isTarget}
                    presented={isPresented}
                    previewSlot={(slideActive ? slideReady : rollingActive ? rollingReady : false) ? previewSlot : null}
                    playing={!slideActive && !rollingActive && playing && isTarget && isPresented}
                    editable={!slideActive && !rollingActive && role === 'program' && !playing && !readOnly && isTarget && isPresented && selectedClipId === clip.id}
                    transportRate={playbackRate}
                    readinessKey={slideSlot !== null
                      ? `slide:${slidePreviewKey}:${poolKey}`
                      : rollingSide !== null
                        ? `rolling:${rollingPreviewKey}:${poolKey}`
                        : `program:${targetId ?? ''}:${poolKey}`}
                    forceMuted={story === null || !timelineTrackAudible(project, story)}
                    audioGain={audioMix.outputVolume}
                    clipPan={audioMix.clipPan}
                    trackPan={audioMix.trackPan}
                    onTimelineTimeChange={(sourceSeconds) => {
                      if (previewSlot !== null || role !== 'program') return;
                      const timelineSeconds = clip.placement.start + clipLocalTimeAtSourceTime(clip, sourceSeconds);
                      onTimelineTimeChange(Math.min(
                        clip.placement.start + clip.placement.duration,
                        Math.max(clip.placement.start, timelineSeconds),
                      ), 'playback');
                    }}
                    onEnded={() => {
                      const end = clip.placement.start + clip.placement.duration;
                      onTimelineTimeChange(end, 'playback');
                      if (end >= project.document.duration_seconds - 1 / project.document.fps) onPlaybackEnd();
                    }}
                    onReady={() => {
                      if (slideSlot !== null) {
                        setSlideReadiness((current) => {
                          const readyKeys = current.previewKey === slidePreviewKey ? current.readyKeys : new Set<string>();
                          return readyKeys.has(poolKey)
                            ? current
                            : { previewKey: slidePreviewKey, readyKeys: new Set([...readyKeys, poolKey]) };
                        });
                      } else if (rollingSide !== null) {
                        setRollingReadiness((current) => {
                          const readyKeys = current.previewKey === rollingPreviewKey ? current.readyKeys : new Set<string>();
                          return readyKeys.has(clip.id)
                            ? current
                            : { previewKey: rollingPreviewKey, readyKeys: new Set([...readyKeys, clip.id]) };
                        });
                      } else if (role === 'program' && clip.id === targetId && desired) {
                        setPresentedMediaKey(mediaKey);
                        setPresentedCamera(null);
                        setRetainedVideo((current) => current?.mediaKey === mediaKey && current.clip === clip
                          ? current : { clip, src, mediaKey, desired: false });
                      }
                    }}
                    onReplaceClip={onReplaceClip}
                  />
                );
              })}
              {cameraMedia.map((entry) => <PooledCameraPreview key={entry.key} entry={entry}
                target={entry.key === activeCameraKey}
                presented={storyOutputEnabled && entry.key === presentedCamera?.key}
                timelineTimeSeconds={targetTimelineTime} readTimelineTime={readTimelineTime}
                playing={playing} seekRevision={seekRevision}
                projectWidth={project.document.width} projectHeight={project.document.height}
                onReady={() => {
                  if (targetCameraKeyRef.current !== entry.key) return;
                  setPresentedCamera((current) => current?.key === entry.key ? current : entry);
                  setPresentedMediaKey(null);
                  setRetainedVideo(null);
                }} />)}
              {overlayMedia.map(({ track, clip, src }) => {
                const active = timelineClipActiveAt(clip, targetTimelineTime);
                const poolKey = `${track.id}:${clip.id}`;
                const presented = !renderPreviewPresented && active && overlayReadyIds.has(poolKey);
                const audioMix = evaluateTimelineAudioMix(track, clip, targetTimelineTime);
                return (
                  <PooledPreviewVideo
                    key={poolKey}
                    clip={clip}
                    src={src}
                    poolRole="program"
                    fps={project.document.fps}
                    projectWidth={project.document.width}
                    projectHeight={project.document.height}
                    offsetSeconds={active ? targetTimelineTime - clip.placement.start : 0}
                    target={active}
                    presented={presented}
                    previewSlot={null}
                    playing={playing && presented}
                    editable={!playing && !readOnly && presented && selectedClipId === clip.id}
                    transportRate={playbackRate}
                    readinessKey={`overlay:${poolKey}`}
                    drivesTimeline={false}
                    forceMuted={!timelineTrackAudible(project, track)}
                    audioGain={audioMix.outputVolume}
                    clipPan={audioMix.clipPan}
                    trackPan={audioMix.trackPan}
                    layer={1 + track.order}
                    trackId={track.id}
                    onTimelineTimeChange={() => {}}
                    onEnded={() => {}}
                    onReady={() => setOverlayReadyIds((current) => current.has(poolKey)
                      ? current
                      : new Set([...current, poolKey]))}
                    onReplaceClip={onReplaceClip}
                  />
                );
              })}
              {imageMedia.map(({ trackId, layer, clip, src }) => {
                const active = timelineClipActiveAt(clip, targetTimelineTime);
                const poolKey = `${trackId}:${clip.id}`;
                return (
                  <PooledPreviewImage
                    key={poolKey}
                    clip={clip}
                    src={src}
                    localTime={active ? targetTimelineTime - clip.placement.start : 0}
                    active={active}
                    presented={!renderPreviewPresented && active && imageReadyIds.has(poolKey)}
                    projectWidth={project.document.width}
                    projectHeight={project.document.height}
                    layer={layer}
                    trackId={trackId}
                    onReady={() => setImageReadyIds((current) => current.has(poolKey)
                      ? current
                      : new Set([...current, poolKey]))}
                  />
                );
              })}
              {renderPreviewPresented ? null : textOverlays.map((overlay) => (
                <ProgramTextOverlayView
                  key={overlay.clip.id}
                  overlay={overlay}
                  projectWidth={project.document.width}
                  projectHeight={project.document.height}
                />
              ))}
              {activeRenderPreview === null || activeRenderPreviewSrc === null ? null : (
                <RenderPreviewVideo
                  key={activeRenderPreview.job.id}
                  src={activeRenderPreviewSrc}
                  timelineTime={targetTimelineTime}
                  rangeStart={activeRenderPreview.job.range_start_seconds}
                  rangeEnd={activeRenderPreview.job.range_end_seconds}
                  fps={project.document.fps}
                  playing={playing}
                  playbackRate={playbackRate}
                  presented={renderPreviewPresented}
                  onReady={() => setPresentedRenderPreviewId(activeRenderPreview.job.id)}
                  onTimelineTimeChange={(seconds) => onTimelineTimeChange(seconds, 'playback')}
                />
              )}
              {multicamMedia.length < 2 ? null : (
                <aside className="absolute inset-y-2 right-2 z-[80] grid w-[38%] auto-rows-fr grid-cols-2 gap-1 rounded-sm bg-media/85 p-1 shadow-lg" aria-label={t`多机位视图`}>
                  {multicamMedia.map((angle) => (
                    <MulticamAnglePreviewVideo
                      key={`${angle.groupId}:${angle.angle}`}
                      src={angle.src}
                      sourceTime={clipSourceTimeAtLocalTime(angle.clip, targetTimelineTime - angle.clip.placement.start)}
                      fps={project.document.fps}
                      angle={angle.angle}
                      name={angle.name}
                      active={angle.active}
                      disabled={readOnly || multicamSwitchPending}
                      onSelect={() => onSwitchMulticamAngle?.(angle.groupId, angle.angle, targetTimelineTime)}
                    />
                  ))}
                </aside>
              )}
              {selectedDeliveryState !== 'stale' ? null : (
                <span className="pointer-events-none absolute left-3 top-3 z-[60] rounded-sm border border-warn-border bg-warn-surface/95 px-2 py-1 text-xs font-medium text-warn-text shadow-sm">
                  <Trans>素材未就绪 · 当前显示可用帧</Trans>
                </span>
              )}
              {!slideReady ? null : (
                <div className="pointer-events-none absolute inset-x-0 top-0 z-50 grid grid-cols-4 border-b border-media-divider bg-media/85 text-xs text-on-media">
                  <span className="truncate px-1.5 py-1"><Trans>前 Out</Trans> · {slidePrevious.name}</span>
                  <span className="truncate border-l border-media-divider px-1.5 py-1"><Trans>所选 In</Trans> · {slideClip.name}</span>
                  <span className="truncate border-l border-media-divider px-1.5 py-1"><Trans>所选 Out</Trans> · {slideClip.name}</span>
                  <span className="truncate border-l border-media-divider px-1.5 py-1"><Trans>后 In</Trans> · {slideNext.name}</span>
                </div>
              )}
              {slideActive || !rollingReady ? null : (
                <div className="pointer-events-none absolute inset-x-0 top-0 z-50 grid grid-cols-2 border-b border-media-divider bg-media/85 text-xs text-on-media">
                  <span className="truncate px-2 py-1"><Trans>出点</Trans> · {rollingLeft.name}</span>
                  <span className="truncate border-l border-media-divider px-2 py-1"><Trans>入点</Trans> · {rollingRight.name}</span>
                </div>
              )}
            </div>
            {(activeRenderPreview !== null
              ? renderPreviewPresented
              : slideActive ? slideReady : rollingActive ? rollingReady : targetCameraKey !== null
                ? true : presentedMediaKey === targetMediaKey) ? null : (
              <span
                role="status"
                className="pointer-events-none absolute right-3 top-3 inline-flex items-center gap-1.5 rounded-full border border-media-divider bg-media/85 px-2.5 py-1 text-xs text-on-media"
              >
                <LoaderCircle className="size-3 animate-spin" aria-hidden="true" />
                <Trans>正在定位帧</Trans>
              </span>
            )}
          </div>
          <ProgramTransportBar
            title={slideActive ? `${slidePrevious.name} ← ${slideClip.name} → ${slideNext.name}` : rollingActive ? `${rollingLeft.name} ↔ ${rollingRight.name}` : selected?.name}
            sourceStatus={slideActive || rollingActive ? null : programSourceStatus(selected, selectedDeliveryState, targetCameraKey !== null, renderPreviewPresented)}
            playing={playing}
            playbackRate={playbackRate}
            fps={project.document.fps}
            timeDisplayMode={timeDisplayMode}
            timeSeconds={playbackRange !== null && playing
              ? targetTimelineTime
              : slidePreview?.startTime ?? rollingPreview?.editTime ?? targetTimelineTime}
            onTogglePlayback={onTogglePlayback}
            onShuttle={onShuttle}
            onStepFrame={onStepFrame}
          />
        </div>
      )}
    </section>
  );
}

function programTextOverlays(project: Project, timelineTime: number): ProgramTextOverlay[] {
  const overlays: ProgramTextOverlay[] = [];
  for (const track of project.document.tracks) {
    if (track.hidden) continue;
    for (const clip of track.clips) {
      if (!clip.placement.enabled
        || clip.text === null
        || (!matchesTextTrack(track.kind) && resolveTimelineMaterial(clip.material).streamAssetId !== null)
        || timelineTime < clip.placement.start
        || timelineTime >= clip.placement.start + clip.placement.duration) continue;
      const localTime = timelineTime - clip.placement.start;
      overlays.push({
        clip,
        text: clip.text,
        x: evaluateClipKeyframeProperty(clip, 'x', localTime, clip.transform.x),
        y: evaluateClipKeyframeProperty(clip, 'y', localTime, clip.transform.y),
        opacity: evaluateClipKeyframeProperty(clip, 'opacity', localTime, clip.transform.opacity),
        layer: 1 + track.order,
      });
    }
  }
  return overlays;
}

function matchesTextTrack(kind: Project['document']['tracks'][number]['kind']): boolean {
  return kind === 'text' || kind === 'caption';
}

function timelineClipActiveAt(clip: TimelineClip, timelineTime: number): boolean {
  const epsilon = 1e-6;
  return timelineTime + epsilon >= clip.placement.start
    && timelineTime < clip.placement.start + clip.placement.duration - epsilon;
}

function isStillImageTimelineClip(clip: TimelineClip): boolean {
  if (typeof clip.metadata !== 'object' || clip.metadata === null || Array.isArray(clip.metadata)) return false;
  const kind = clip.metadata.media_kind;
  return typeof kind === 'string' && (kind.toLowerCase() === 'image' || kind.toLowerCase().startsWith('image/'));
}

const PooledPreviewImage = memo(function PooledPreviewImage({
  clip,
  src,
  localTime,
  active,
  presented,
  projectWidth,
  projectHeight,
  layer,
  trackId,
  onReady,
}: {
  readonly clip: TimelineClip;
  readonly src: string;
  readonly localTime: number;
  readonly active: boolean;
  readonly presented: boolean;
  readonly projectWidth: number;
  readonly projectHeight: number;
  readonly layer: number;
  readonly trackId: string;
  readonly onReady: () => void;
}) {
  const transform = evaluatePreviewTransform(clip, localTime);
  const previewFilter = evaluatePreviewFilter(clip, projectWidth);
  const transition = evaluatePreviewTransition(clip, localTime, projectWidth);
  return (
    <div
      className="pointer-events-none absolute inset-0 overflow-hidden"
      style={{ zIndex: layer }}
      data-preview-image-track-id={trackId}
    >
      <img
        className="absolute inset-0 size-full bg-media object-contain"
        src={src}
        alt=""
        draggable={false}
        aria-hidden={!active}
        style={{
          opacity: presented ? transform.opacity * transition.opacityFactor : 0,
          visibility: presented ? 'visible' : 'hidden',
          transform: `translate3d(${transform.x / Math.max(1, projectWidth) * 100}%, ${transform.y / Math.max(1, projectHeight) * 100}%, 0) rotate(${transform.rotation + transition.rotation}deg) scale(${transform.scaleX * transition.scale}, ${transform.scaleY * transition.scale})`,
          transformOrigin: 'center',
          filter: [previewFilter.filter === 'none' ? '' : previewFilter.filter, transition.filter].filter(Boolean).join(' ') || 'none',
          clipPath: transition.clipPath,
        }}
        data-preview-image-clip-id={clip.id}
        data-preview-image-active={presented}
        data-preview-transform-x={transform.x}
        data-preview-transform-y={transform.y}
        data-preview-scale-x={transform.scaleX}
        data-preview-scale-y={transform.scaleY}
        data-preview-rotation={transform.rotation}
        data-preview-opacity={transform.opacity}
        data-preview-transition={transition.kind}
        data-preview-transition-progress={transition.progress}
        onLoad={onReady}
      />
    </div>
  );
}, (previous, next) => previous.clip === next.clip
  && previous.src === next.src
  && previous.localTime === next.localTime
  && previous.active === next.active
  && previous.presented === next.presented
  && previous.projectWidth === next.projectWidth
  && previous.projectHeight === next.projectHeight
  && previous.layer === next.layer
  && previous.trackId === next.trackId);

function ProgramTextOverlayView({ overlay, projectWidth, projectHeight }: {
  readonly overlay: ProgramTextOverlay;
  readonly projectWidth: number;
  readonly projectHeight: number;
}) {
  const { clip, text, x, y, opacity, layer } = overlay;
  const align = text.align.toLowerCase();
  const horizontal = align === 'left'
    ? 20 + x
    : align === 'right'
      ? projectWidth - 20 + x
      : projectWidth / 2 + x;
  const translateX = align === 'left' ? '0' : align === 'right' ? '-100%' : '-50%';
  return (
    <span
      className="pointer-events-none absolute whitespace-pre leading-none"
      style={{
        zIndex: 10 + layer,
        left: projectPercent(horizontal, projectWidth),
        top: projectPercent(projectHeight / 2 + y, projectHeight),
        transform: `translate(${translateX}, -50%)`,
        opacity: Math.min(1, Math.max(0, opacity)),
        color: text.color,
        fontFamily: `${text.font_family}, sans-serif`,
        fontSize: `${text.font_size / Math.max(1, projectHeight) * 100}cqh`,
        padding: text.background === null ? undefined : `${12 / Math.max(1, projectHeight) * 100}cqh`,
        backgroundColor: text.background === null
          ? undefined
          : `color-mix(in srgb, ${text.background} 75%, transparent)`,
        textAlign: align === 'left' || align === 'right' ? align : 'center',
      }}
      data-program-text-clip-id={clip.id}
      data-program-text-x={x}
      data-program-text-y={y}
      data-program-text-opacity={opacity}
    >
      {text.content}
    </span>
  );
}

function projectPercent(value: number, extent: number): string {
  return `${Math.round(value / Math.max(1, extent) * 1_000_000) / 10_000}%`;
}

export function advanceTimelineTransport(
  currentTime: number,
  elapsedSeconds: number,
  playbackRate: number,
  durationSeconds: number,
  startSeconds = 0,
): number {
  return Math.min(
    durationSeconds,
    Math.max(startSeconds, currentTime + Math.max(0, elapsedSeconds) * playbackRate),
  );
}

export function transportReachedBoundary(
  timeSeconds: number,
  playbackRate: number,
  durationSeconds: number,
  startSeconds = 0,
): boolean {
  return playbackRate < 0 ? timeSeconds <= startSeconds : playbackRate > 0 && timeSeconds >= durationSeconds;
}

export function programPreviewStreamPath(
  assetId: string,
  mediaAssetsById: ReadonlyMap<string, MediaAsset>,
  useMediaProxies: boolean,
): string {
  const status = mediaAssetsById.get(assetId)?.proxy_status;
  return useMediaProxies && status?.status === 'ready'
    ? `${mediaAssetProxyStreamPath(assetId)}?v=${encodeURIComponent(status.generated_at)}`
    : mediaAssetStreamPath(assetId);
}

type ProgramSourceStatusKind = 'planned-preview' | 'planned' | 'stale' | 'rendered-preview' | 'recorded';

function programSourceStatus(
  clip: TimelineClip | null,
  deliveryState: TimelineClipMaterializationState | undefined,
  cameraPreviewActive: boolean,
  renderPreviewActive: boolean,
): ProgramSourceStatusKind | null {
  if (renderPreviewActive) return 'rendered-preview';
  if (clip === null) return null;
  if (deliveryState === 'stale') return 'stale';
  if (deliveryState === 'unbound' || deliveryState === 'unrecorded') {
    return cameraPreviewActive ? 'planned-preview' : 'planned';
  }
  const state = resolveTimelineMaterial(clip.material, clip.placement).state;
  if (state === 'stale') return 'stale';
  if (state === 'planned') return cameraPreviewActive ? 'planned-preview' : 'planned';
  return 'recorded';
}

function ProgramSourceStatusPill({ status }: { readonly status: ProgramSourceStatusKind }) {
  const toneClass = status === 'recorded'
    ? 'border-ok-border bg-ok-surface text-ok-text'
    : status === 'rendered-preview'
      ? 'border-accent-300 bg-accent-100 text-accent-700'
      : status === 'stale'
        ? 'border-fail-border bg-fail-surface text-fail-text'
        : status === 'planned-preview'
          ? 'border-warn-border bg-warn-surface text-warn-text'
          : 'border-divider bg-bg text-neutral-700';
  const dotClass = status === 'recorded'
    ? 'bg-ok'
    : status === 'rendered-preview'
      ? 'bg-accent'
      : status === 'stale'
        ? 'bg-fail'
        : status === 'planned-preview'
          ? 'bg-warn'
          : 'bg-neutral-400';
  return (
    <span
      data-program-source-status={status}
      className={cn(
        'inline-flex flex-none items-center gap-1.5 whitespace-nowrap rounded-sm border px-2 py-0.5 text-xs font-medium leading-4',
        toneClass,
      )}
    >
      <span className={cn('size-1.5 flex-none rounded-full', dotClass)} aria-hidden="true" />
      {status === 'planned-preview'
        ? <Trans>待录制 · 3D 预演</Trans>
        : status === 'planned'
          ? <Trans>待录制</Trans>
          : status === 'stale'
            ? <Trans>需要重录</Trans>
            : status === 'rendered-preview'
              ? <Trans>已渲染预览</Trans>
              : <Trans>已录制</Trans>}
    </span>
  );
}

function ProgramTransportBar({
  title,
  sourceStatus,
  playing,
  playbackRate,
  fps,
  timeDisplayMode,
  timeSeconds,
  onTogglePlayback,
  onShuttle,
  onStepFrame,
}: {
  readonly title: string | undefined;
  readonly sourceStatus: ProgramSourceStatusKind | null;
  readonly playing: boolean;
  readonly fps: number;
  readonly timeDisplayMode: TimelineTimeDisplayMode;
  readonly playbackRate: number;
  readonly timeSeconds: number;
  readonly onTogglePlayback: () => void;
  readonly onShuttle: (direction: -1 | 0 | 1) => void;
  readonly onStepFrame: (direction: -1 | 1) => void;
}) {
  return (
    <div
      data-program-transport
      className="flex min-h-[var(--h-bar)] flex-none flex-wrap items-center justify-between gap-x-2 gap-y-1 border-t border-divider bg-surface-chrome/60 px-3 py-1.5 text-xs text-text @min-[460px]/program:grid @min-[460px]/program:grid-cols-[minmax(0,1fr)_auto_minmax(0,1fr)] @min-[460px]/program:items-center @min-[460px]/program:gap-x-3 @min-[460px]/program:py-1"
    >
      <div className="flex min-w-0 items-center gap-2 @min-[460px]/program:justify-self-start">
        <span
          data-program-timecode
          className="flex-none whitespace-nowrap rounded-sm border border-divider/80 bg-bg px-2 py-0.5 font-mono text-xs font-medium tracking-tight tabular-nums text-text"
        >
          {formatTimelinePosition(timeSeconds, fps, timeDisplayMode)}
        </span>
        {title === undefined || title === '' ? null : (
          <span
            className="hidden min-w-0 truncate font-medium text-neutral-600 @min-[520px]/program:block"
            title={title}
          >
            {title}
          </span>
        )}
      </div>
      <div
        data-program-transport-controls
        className="flex flex-none items-center justify-center gap-0.5 @min-[460px]/program:justify-self-center"
      >
        <Button
          variant="ghost"
          size="xs"
          icon
          className="rounded-sm"
          aria-label={t`上一帧`}
          onClick={() => onStepFrame(-1)}
        >
          <ChevronLeft className="size-4" aria-hidden="true" />
        </Button>
        <Button
          variant="ghost"
          size="xs"
          icon
          className="hidden rounded-sm @min-[380px]/program:inline-flex"
          aria-label={t`J 反向播放`}
          onClick={() => onShuttle(-1)}
        >
          <ChevronsLeft className="size-4" aria-hidden="true" />
        </Button>
        <Button
          variant={playing ? 'primary' : 'secondary'}
          size="sm"
          icon
          className={cn(
            'mx-0.5 rounded-md shadow-[var(--shadow-sm)]',
            !playing && 'border-divider bg-bg text-text hover:not-disabled:bg-neutral-100',
          )}
          aria-label={playing ? t`K 暂停时间轴` : t`播放时间轴`}
          onClick={playing ? () => onShuttle(0) : onTogglePlayback}
        >
          {playing ? <Pause className="size-4" aria-hidden="true" /> : <Play className="size-4 translate-x-[0.5px]" aria-hidden="true" />}
        </Button>
        <Button
          variant="ghost"
          size="xs"
          icon
          className="hidden rounded-sm @min-[380px]/program:inline-flex"
          aria-label={t`L 正向播放`}
          onClick={() => onShuttle(1)}
        >
          <ChevronsRight className="size-4" aria-hidden="true" />
        </Button>
        <Button
          variant="ghost"
          size="xs"
          icon
          className="rounded-sm"
          aria-label={t`下一帧`}
          onClick={() => onStepFrame(1)}
        >
          <ChevronRight className="size-4" aria-hidden="true" />
        </Button>
      </div>
      <div className="flex min-w-0 items-center justify-end gap-2 @min-[460px]/program:justify-self-end">
        <span
          className={
            playing
              ? 'flex-none whitespace-nowrap font-mono font-medium tabular-nums text-accent-700'
              : 'hidden flex-none whitespace-nowrap tabular-nums text-neutral-500 @min-[540px]/program:inline'
          }
        >
          {playing ? `${playbackRate.toFixed(1)}x` : <Trans>暂停</Trans>}
        </span>
        {sourceStatus === null ? null : <ProgramSourceStatusPill status={sourceStatus} />}
      </div>
    </div>
  );
}

function previewSlotGeometry(slot: PreviewSlot | null): { readonly left: string | number; readonly width: string } {
  switch (slot) {
    case 'left': return { left: 0, width: '50%' };
    case 'right': return { left: '50%', width: '50%' };
    case 'slide-previous': return { left: 0, width: '25%' };
    case 'slide-in': return { left: '25%', width: '25%' };
    case 'slide-out': return { left: '50%', width: '25%' };
    case 'slide-next': return { left: '75%', width: '25%' };
    default: return { left: 0, width: '100%' };
  }
}

function clipIndexAtTimelineTime(
  clips: readonly TimelineClip[],
  time: number,
  duration: number,
  fps: number,
): number {
  if (time >= duration - 0.5 / Math.max(1, fps)) return clips.length - 1;
  const epsilon = 1e-6;
  let index = -1;
  for (let candidate = 0; candidate < clips.length; candidate += 1) {
    const clip = clips[candidate]!;
    if (time + epsilon >= clip.placement.start
      && time < clip.placement.start + clip.placement.duration + epsilon) index = candidate;
  }
  return index;
}

function previewVideoLabel(clip: TimelineClip, slot: PreviewSlot | null): string {
  switch (slot) {
    case 'left': return t`${clip.name} 出点预览`;
    case 'right': return t`${clip.name} 入点预览`;
    case 'slide-previous': return t`${clip.name} 前片段出点预览`;
    case 'slide-in': return t`${clip.name} 所选片段入点预览`;
    case 'slide-out': return t`${clip.name} 所选片段出点预览`;
    case 'slide-next': return t`${clip.name} 后片段入点预览`;
    default: return t`${clip.name} 视频预览`;
  }
}

const MulticamAnglePreviewVideo = memo(function MulticamAnglePreviewVideo({
  src,
  sourceTime,
  fps,
  angle,
  name,
  active,
  disabled,
  onSelect,
}: {
  readonly src: string;
  readonly sourceTime: number;
  readonly fps: number;
  readonly angle: number;
  readonly name: string;
  readonly active: boolean;
  readonly disabled: boolean;
  readonly onSelect: () => void;
}) {
  const videoRef = useRef<HTMLVideoElement>(null);
  usePreviewVideoSeek({ videoRef, sourceTime, fps, seekEnabled: true });
  return (
    <Button
      variant="media"
      size="xs"
      className={cn(
        'relative block h-auto min-h-0 overflow-hidden rounded-none p-0',
        active
          ? 'border-2 border-ok hover:not-disabled:border-ok'
          : 'border-neutral-600 opacity-80 hover:not-disabled:opacity-100',
      )}
      aria-label={t`切换到摄像机 ${angle} ${name}`}
      aria-pressed={active}
      disabled={disabled}
      onClick={onSelect}
    >
      <video
        ref={videoRef}
        className="size-full bg-media object-contain"
        src={src}
        preload="auto"
        muted
        playsInline
      />
      <span className="pointer-events-none absolute inset-x-0 bottom-0 flex items-center gap-1 bg-media/80 px-1 py-0.5 text-left text-xs text-on-media">
        <strong className="font-mono">{angle}</strong><span className="truncate">{name}</span>
      </span>
    </Button>
  );
});

const RenderPreviewVideo = memo(function RenderPreviewVideo({
  src,
  timelineTime,
  rangeStart,
  rangeEnd,
  fps,
  playing,
  playbackRate,
  presented,
  onReady,
  onTimelineTimeChange,
}: {
  readonly src: string;
  readonly timelineTime: number;
  readonly rangeStart: number;
  readonly rangeEnd: number;
  readonly fps: number;
  readonly playing: boolean;
  readonly playbackRate: number;
  readonly presented: boolean;
  readonly onReady: () => void;
  readonly onTimelineTimeChange: (seconds: number) => void;
}) {
  const videoRef = useRef<HTMLVideoElement>(null);
  const desiredTime = Math.min(rangeEnd - rangeStart, Math.max(0, timelineTime - rangeStart));
  const onTimelineTimeChangeRef = useRef(onTimelineTimeChange);
  // oxlint-disable-next-line react/refs -- latest-callback ref so the video timeupdate and ended handlers report through the current parent callback without rebinding
  onTimelineTimeChangeRef.current = onTimelineTimeChange;
  const playingForward = playing && playbackRate > 0 && presented;

  usePreviewVideoSeek({ videoRef, sourceTime: desiredTime, fps, seekEnabled: !playingForward, onReady });

  useEffect(() => {
    const video = videoRef.current;
    if (video === null) return;
    video.playbackRate = Math.min(MAX_TIMELINE_CLIP_SPEED, Math.max(0.1, playbackRate));
    if (!playingForward) {
      if (!video.paused) video.pause();
      return;
    }
    resumeMediaAudioOutput();
    void video.play().catch(() => undefined);
    return () => {
      if (!video.paused) video.pause();
    };
  }, [playbackRate, playingForward]);

  useEffect(() => {
    const video = videoRef.current;
    if (!playingForward || video === null || typeof video.requestVideoFrameCallback !== 'function') return undefined;
    let callbackId = 0;
    const reportFrame: VideoFrameRequestCallback = () => {
      onTimelineTimeChangeRef.current(Math.min(rangeEnd, rangeStart + video.currentTime));
      callbackId = video.requestVideoFrameCallback(reportFrame);
    };
    callbackId = video.requestVideoFrameCallback(reportFrame);
    return () => video.cancelVideoFrameCallback(callbackId);
  }, [playingForward, rangeEnd, rangeStart]);

  return (
    <video
      ref={videoRef}
      className="pointer-events-none absolute inset-0 z-[70] size-full bg-media object-contain"
      style={{ opacity: presented ? 1 : 0 }}
      src={src}
      preload="auto"
      playsInline
      muted={!presented}
      aria-label={t`已渲染时间轴预览`}
      data-render-preview-video
      onTimeUpdate={(event) => {
        if (playingForward && typeof event.currentTarget.requestVideoFrameCallback !== 'function') {
          onTimelineTimeChangeRef.current(Math.min(rangeEnd, rangeStart + event.currentTarget.currentTime));
        }
      }}
      onEnded={() => onTimelineTimeChangeRef.current(rangeEnd)}
    />
  );
});

const PooledPreviewVideo = memo(function PooledPreviewVideo({
  clip,
  src,
  poolRole,
  fps,
  projectWidth,
  projectHeight,
  offsetSeconds: requestedOffsetSeconds,
  target,
  presented,
  previewSlot,
  playing,
  editable,
  transportRate,
  readinessKey,
  drivesTimeline = true,
  forceMuted = false,
  audioGain = 1,
  clipPan = 0,
  trackPan = 0,
  layer,
  trackId,
  onTimelineTimeChange,
  onEnded,
  onReady,
  onReplaceClip,
}: {
  readonly clip: TimelineClip;
  readonly src: string;
  readonly poolRole: PreviewPoolRole;
  readonly fps: number;
  readonly projectWidth: number;
  readonly projectHeight: number;
  readonly offsetSeconds: number;
  readonly target: boolean;
  readonly presented: boolean;
  readonly previewSlot: PreviewSlot | null;
  readonly playing: boolean;
  readonly editable: boolean;
  readonly transportRate: number;
  readonly readinessKey: string;
  readonly drivesTimeline?: boolean;
  readonly forceMuted?: boolean;
  readonly audioGain?: number;
  readonly clipPan?: number;
  readonly trackPan?: number;
  readonly layer?: number;
  readonly trackId?: string;
  readonly onTimelineTimeChange: (sourceSeconds: number) => void;
  readonly onEnded: () => void;
  readonly onReady: () => void;
  readonly onReplaceClip: (clip: TimelineClip) => void;
}) {
  const lastPresentedOffset = useRef(requestedOffsetSeconds);
  useLayoutEffect(() => {
    if (target) lastPresentedOffset.current = requestedOffsetSeconds;
  }, [target, requestedOffsetSeconds]);
  // oxlint-disable-next-line react/refs -- a presented non-target slot keeps showing its last decoded offset until the replacement is ready; freezing it must not schedule a render
  const offsetSeconds = !target && presented ? lastPresentedOffset.current : requestedOffsetSeconds;
  const videoRef = useRef<HTMLVideoElement>(null);
  const outputMuted = forceMuted || poolRole === 'trim' || !presented;
  useMediaAudioOutput(videoRef, audioGain, clipPan, trackPan, outputMuted);
  const desiredSourceTime = clipSourceTimeAtLocalTime(clip, offsetSeconds);
  const onTimelineTimeChangeRef = useRef(onTimelineTimeChange);
  // oxlint-disable-next-line react/refs -- latest-callback ref so the video timeupdate handler reports through the current parent callback without rebinding
  onTimelineTimeChangeRef.current = onTimelineTimeChange;
  const evaluatedTransform = evaluatePreviewTransform(clip, offsetSeconds);
  const clipCanonicalVolume = evaluateClipKeyframeProperty(clip, 'volume', offsetSeconds, clip.placement.volume);
  const clipFadeFactor = clipAudioFadeFactor(clip, offsetSeconds);
  const [draftTransform, setDraftTransform] = useState<typeof evaluatedTransform | null>(null);
  const draftTransformRef = useRef(draftTransform);
  // oxlint-disable-next-line react/refs -- latest-value ref: gesture and keyboard handlers write the in-flight transform synchronously and read it before React re-renders
  draftTransformRef.current = draftTransform;
  const moveGesture = useRef<{
    readonly pointerId: number;
    readonly clientX: number;
    readonly clientY: number;
    readonly transform: typeof evaluatedTransform;
    readonly stageWidth: number;
    readonly stageHeight: number;
  } | null>(null);
  const scaleGesture = useRef<{
    readonly pointerId: number;
    readonly transform: typeof evaluatedTransform;
    readonly centerX: number;
    readonly centerY: number;
    readonly distance: number;
  } | null>(null);
  const rotationGesture = useRef<{
    readonly pointerId: number;
    readonly transform: typeof evaluatedTransform;
    readonly centerX: number;
    readonly centerY: number;
    readonly angle: number;
  } | null>(null);
  const windowMouseUpRef = useRef<(() => void) | null>(null);
  const transform = draftTransform ?? evaluatedTransform;
  const previewFilter = evaluatePreviewFilter(clip, projectWidth);
  const previewTransition = evaluatePreviewTransition(clip, offsetSeconds, projectWidth);
  const playbackSpeed = clipPlaybackSpeedAtLocalTime(clip, offsetSeconds);
  const hasScaleKeyframes = clip.keyframes.some((keyframe) => keyframe.property === 'scale_x' || keyframe.property === 'scale_y');
  const hasRotationKeyframes = clip.keyframes.some((keyframe) => keyframe.property === 'rotation');
  const canScaleDirectly = !hasScaleKeyframes || (Math.abs(clip.transform.rotation) <= 1e-6 && !hasRotationKeyframes);
  const canRotateDirectly = !hasScaleKeyframes;
  const videoPlaysForward = playing
    && transportRate > 0
    && !clip.placement.reverse
    && clip.placement.frame_hold_source_time === null;
  const videoDrivesTimeline = videoPlaysForward && drivesTimeline;

  usePreviewVideoSeek({
    videoRef,
    sourceTime: desiredSourceTime,
    fps,
    seekEnabled: !videoPlaysForward && (target || !presented),
    readinessKey,
    onReady: target ? onReady : undefined,
  });

  useEffect(() => {
    const video = videoRef.current;
    if (video === null) return;
    video.playbackRate = Math.min(
      MAX_TIMELINE_CLIP_SPEED,
      Math.max(MIN_TIMELINE_CLIP_SPEED, playbackSpeed * Math.max(1, transportRate)),
    );
    if (!videoPlaysForward) {
      if (!video.paused) video.pause();
      return;
    }
    resumeMediaAudioOutput();
    void video.play().catch(() => {
      // The next explicit transport action can retry if WebView2 rejected play.
    });
    return () => {
      if (!video.paused) video.pause();
    };
  }, [playbackSpeed, transportRate, videoPlaysForward]);

  useEffect(() => {
    const video = videoRef.current;
    if (!videoDrivesTimeline || video === null || typeof video.requestVideoFrameCallback !== 'function') return undefined;
    let callbackId = 0;
    const reportPresentedFrame: VideoFrameRequestCallback = () => {
      onTimelineTimeChangeRef.current(video.currentTime);
      callbackId = video.requestVideoFrameCallback(reportPresentedFrame);
    };
    callbackId = video.requestVideoFrameCallback(reportPresentedFrame);
    return () => video.cancelVideoFrameCallback(callbackId);
  }, [videoDrivesTimeline]);

  useEffect(() => () => {
    if (windowMouseUpRef.current !== null) window.removeEventListener('mouseup', windowMouseUpRef.current);
  }, []);

  const clearWindowMouseUp = () => {
    if (windowMouseUpRef.current === null) return;
    window.removeEventListener('mouseup', windowMouseUpRef.current);
    windowMouseUpRef.current = null;
  };

  const commitTransformMove = () => {
    const gesture = moveGesture.current;
    const draft = draftTransformRef.current;
    if (gesture === null || draft === null) return;
    moveGesture.current = null;
    clearWindowMouseUp();
    setDraftTransform(null);
    if (Math.abs(draft.x - gesture.transform.x) <= 1e-6 && Math.abs(draft.y - gesture.transform.y) <= 1e-6) return;
    onReplaceClip(setClipTransformAtTime(
      clip,
      offsetSeconds,
      { x: draft.x, y: draft.y },
      fps,
      () => globalThis.crypto.randomUUID(),
    ));
  };

  const commitTransformScale = () => {
    const gesture = scaleGesture.current;
    const draft = draftTransformRef.current;
    if (gesture === null || draft === null) return;
    scaleGesture.current = null;
    clearWindowMouseUp();
    setDraftTransform(null);
    if (Math.abs(draft.scaleX - gesture.transform.scaleX) <= 1e-6
      && Math.abs(draft.scaleY - gesture.transform.scaleY) <= 1e-6) return;
    onReplaceClip(setClipTransformAtTime(
      clip,
      offsetSeconds,
      { scale_x: draft.scaleX, scale_y: draft.scaleY },
      fps,
      () => globalThis.crypto.randomUUID(),
    ));
  };

  const commitTransformRotation = () => {
    const gesture = rotationGesture.current;
    const draft = draftTransformRef.current;
    if (gesture === null || draft === null) return;
    rotationGesture.current = null;
    clearWindowMouseUp();
    setDraftTransform(null);
    if (Math.abs(draft.rotation - gesture.transform.rotation) <= 1e-6) return;
    onReplaceClip(setClipTransformAtTime(
      clip,
      offsetSeconds,
      { rotation: draft.rotation },
      fps,
      () => globalThis.crypto.randomUUID(),
    ));
  };

  return (
    <div
      className="absolute inset-y-0 overflow-hidden"
      style={{
        ...previewSlotGeometry(previewSlot),
        ...(layer === undefined ? {} : { zIndex: layer }),
        pointerEvents: editable ? 'auto' : 'none',
      }}
      data-preview-slot={previewSlot ?? 'program'}
      data-preview-pool-role={poolRole}
      data-preview-proxy={src.includes('/proxy/stream')}
      data-preview-track-id={trackId ?? ''}
    >
    <video
      ref={videoRef}
      className="absolute inset-0 size-full bg-media object-contain transition-opacity duration-75"
      src={src}
      preload={target || presented ? 'auto' : 'metadata'}
      playsInline
      muted={outputMuted}
      data-preview-audio-gain={audioGain}
      data-preview-clip-pan={clipPan}
      data-preview-track-pan={trackPan}
      controls={false}
      data-preview-target={target}
      data-preview-active={presented}
      data-preview-side={previewSlot ?? ''}
      data-preview-pool-role={poolRole}
      data-preview-track-id={trackId ?? ''}
      data-preview-editable={editable}
      aria-label={target ? previewVideoLabel(clip, previewSlot) : undefined}
      aria-hidden={!target}
      style={{
        opacity: presented ? transform.opacity * previewTransition.opacityFactor : 0,
        visibility: presented ? 'visible' : 'hidden',
        pointerEvents: 'none',
        transform: `translate3d(${transform.x / Math.max(1, projectWidth) * 100}%, ${transform.y / Math.max(1, projectHeight) * 100}%, 0) rotate(${transform.rotation + previewTransition.rotation}deg) scale(${transform.scaleX * previewTransition.scale}, ${transform.scaleY * previewTransition.scale})`,
        transformOrigin: 'center',
        filter: [previewFilter.filter === 'none' ? '' : previewFilter.filter, previewTransition.filter].filter(Boolean).join(' ') || 'none',
        clipPath: previewTransition.clipPath,
      }}
      data-preview-transform-x={transform.x}
      data-preview-transform-y={transform.y}
      data-preview-scale-x={transform.scaleX}
      data-preview-scale-y={transform.scaleY}
      data-preview-rotation={transform.rotation}
      data-preview-opacity={transform.opacity}
      data-preview-canonical-volume={clipCanonicalVolume}
      data-preview-fade-factor={clipFadeFactor}
      data-preview-output-volume={audioGain}
      data-preview-source-time={desiredSourceTime}
      data-preview-clip-speed={clip.placement.speed}
      data-preview-effects={previewFilter.kinds.join(',')}
      data-preview-filter={previewFilter.filter}
      data-preview-transition={previewTransition.kind}
      data-preview-transition-progress={previewTransition.progress}
      onTimeUpdate={(event) => {
        if (!videoDrivesTimeline || typeof event.currentTarget.requestVideoFrameCallback === 'function') return;
        if (target
          && presented
          && !event.currentTarget.seeking) {
          onTimelineTimeChange(event.currentTarget.currentTime);
        }
      }}
      onEnded={onEnded}
    />
    {editable ? (
      <div
        role="button"
        tabIndex={0}
        className="absolute inset-0 z-30 touch-none cursor-move border border-accent-400 bg-transparent outline-none focus-visible:ring-2 focus-visible:ring-accent-500"
        style={{
          transform: `translate3d(${transform.x / Math.max(1, projectWidth) * 100}%, ${transform.y / Math.max(1, projectHeight) * 100}%, 0) rotate(${transform.rotation}deg) scale(${transform.scaleX}, ${transform.scaleY})`,
          transformOrigin: 'center',
        }}
        aria-label={t`在节目画布中移动 ${clip.name}`}
        onPointerDown={(event) => {
          if (event.button !== 0) return;
          event.preventDefault();
          event.stopPropagation();
          const stage = event.currentTarget.parentElement?.getBoundingClientRect();
          if (stage === undefined) return;
          event.currentTarget.setPointerCapture?.(event.pointerId);
          moveGesture.current = {
            pointerId: event.pointerId,
            clientX: event.clientX,
            clientY: event.clientY,
            transform,
            stageWidth: Math.max(1, stage.width),
            stageHeight: Math.max(1, stage.height),
          };
          setDraftTransform(transform);
          draftTransformRef.current = transform;
          const finishFromWindow = () => commitTransformMove();
          windowMouseUpRef.current = finishFromWindow;
          window.addEventListener('mouseup', finishFromWindow, { once: true });
        }}
        onPointerMove={(event) => {
          const gesture = moveGesture.current;
          if (gesture === null || gesture.pointerId !== event.pointerId) return;
          event.preventDefault();
          event.stopPropagation();
          const next = {
            ...gesture.transform,
            x: gesture.transform.x + (event.clientX - gesture.clientX) * projectWidth / gesture.stageWidth,
            y: gesture.transform.y + (event.clientY - gesture.clientY) * projectHeight / gesture.stageHeight,
          };
          draftTransformRef.current = next;
          setDraftTransform(next);
        }}
        onPointerUp={(event) => {
          if (moveGesture.current?.pointerId !== event.pointerId) return;
          event.preventDefault();
          event.stopPropagation();
          commitTransformMove();
          event.currentTarget.releasePointerCapture?.(event.pointerId);
        }}
        onPointerCancel={() => {
          moveGesture.current = null;
          clearWindowMouseUp();
          draftTransformRef.current = null;
          setDraftTransform(null);
        }}
        onKeyDown={(event) => {
          if (!['ArrowLeft', 'ArrowRight', 'ArrowUp', 'ArrowDown'].includes(event.key)) return;
          event.preventDefault();
          const step = event.shiftKey ? 10 : 1;
          const x = transform.x + (event.key === 'ArrowRight' ? step : event.key === 'ArrowLeft' ? -step : 0);
          const y = transform.y + (event.key === 'ArrowDown' ? step : event.key === 'ArrowUp' ? -step : 0);
          onReplaceClip(setClipTransformAtTime(
            clip,
            offsetSeconds,
            { x, y },
            fps,
            () => globalThis.crypto.randomUUID(),
          ));
        }}
      >
        {canRotateDirectly ? (
          <span
            role="slider"
            tabIndex={0}
            aria-label={t`旋转节目画面 ${clip.name}`}
            aria-valuemin={-360}
            aria-valuemax={360}
            aria-valuenow={transform.rotation}
            aria-valuetext={`${transform.rotation.toFixed(1)}°`}
            className="absolute left-1/2 top-2 z-40 size-4 -translate-x-1/2 rounded-full border border-accent-600 bg-bg cursor-crosshair outline-none focus-visible:ring-2 focus-visible:ring-accent-500 before:absolute before:left-1/2 before:top-full before:h-4 before:border-l before:border-accent-500"
            onPointerDown={(event) => {
              if (event.button !== 0) return;
              event.preventDefault();
              event.stopPropagation();
              const stage = event.currentTarget.closest<HTMLElement>('[data-program-stage]')?.getBoundingClientRect();
              if (stage === undefined) return;
              const centerX = stage.left + stage.width / 2 + transform.x / projectWidth * stage.width;
              const centerY = stage.top + stage.height / 2 + transform.y / projectHeight * stage.height;
              event.currentTarget.setPointerCapture?.(event.pointerId);
              rotationGesture.current = {
                pointerId: event.pointerId,
                transform,
                centerX,
                centerY,
                angle: Math.atan2(event.clientY - centerY, event.clientX - centerX),
              };
              draftTransformRef.current = transform;
              setDraftTransform(transform);
              const finishFromWindow = () => commitTransformRotation();
              windowMouseUpRef.current = finishFromWindow;
              window.addEventListener('mouseup', finishFromWindow, { once: true });
            }}
            onPointerMove={(event) => {
              const gesture = rotationGesture.current;
              if (gesture === null || gesture.pointerId !== event.pointerId) return;
              event.preventDefault();
              event.stopPropagation();
              const angle = Math.atan2(event.clientY - gesture.centerY, event.clientX - gesture.centerX);
              const next = { ...gesture.transform, rotation: gesture.transform.rotation + (angle - gesture.angle) * 180 / Math.PI };
              draftTransformRef.current = next;
              setDraftTransform(next);
            }}
            onPointerUp={(event) => {
              if (rotationGesture.current?.pointerId !== event.pointerId) return;
              event.preventDefault();
              event.stopPropagation();
              commitTransformRotation();
              event.currentTarget.releasePointerCapture?.(event.pointerId);
            }}
            onPointerCancel={() => {
              rotationGesture.current = null;
              clearWindowMouseUp();
              draftTransformRef.current = null;
              setDraftTransform(null);
            }}
            onKeyDown={(event) => {
              if (event.key !== 'ArrowLeft' && event.key !== 'ArrowRight') return;
              event.preventDefault();
              event.stopPropagation();
              const rotation = transform.rotation + (event.key === 'ArrowRight' ? 1 : -1) * (event.shiftKey ? 15 : 1);
              onReplaceClip(setClipTransformAtTime(clip, offsetSeconds, { rotation }, fps, () => globalThis.crypto.randomUUID()));
            }}
          />
        ) : null}
        {canScaleDirectly ? (
          <span
            role="slider"
            tabIndex={0}
            aria-label={t`缩放节目画面 ${clip.name}`}
            aria-valuemin={0.01}
            aria-valuemax={10}
            aria-valuenow={Math.max(transform.scaleX, transform.scaleY)}
            aria-valuetext={`${Math.max(transform.scaleX, transform.scaleY).toFixed(2)}×`}
            className="absolute bottom-1 right-1 z-40 size-4 rounded-sm border border-accent-600 bg-bg cursor-nwse-resize outline-none focus-visible:ring-2 focus-visible:ring-accent-500"
            onPointerDown={(event) => {
              if (event.button !== 0) return;
              event.preventDefault();
              event.stopPropagation();
              const stage = event.currentTarget.closest<HTMLElement>('[data-program-stage]')?.getBoundingClientRect();
              if (stage === undefined) return;
              const centerX = stage.left + stage.width / 2 + transform.x / projectWidth * stage.width;
              const centerY = stage.top + stage.height / 2 + transform.y / projectHeight * stage.height;
              event.currentTarget.setPointerCapture?.(event.pointerId);
              scaleGesture.current = {
                pointerId: event.pointerId,
                transform,
                centerX,
                centerY,
                distance: Math.max(1, Math.hypot(event.clientX - centerX, event.clientY - centerY)),
              };
              draftTransformRef.current = transform;
              setDraftTransform(transform);
              const finishFromWindow = () => commitTransformScale();
              windowMouseUpRef.current = finishFromWindow;
              window.addEventListener('mouseup', finishFromWindow, { once: true });
            }}
            onPointerMove={(event) => {
              const gesture = scaleGesture.current;
              if (gesture === null || gesture.pointerId !== event.pointerId) return;
              event.preventDefault();
              event.stopPropagation();
              const distance = Math.hypot(event.clientX - gesture.centerX, event.clientY - gesture.centerY);
              const factor = distance / gesture.distance;
              const next = {
                ...gesture.transform,
                scaleX: Math.min(10, Math.max(0.01, gesture.transform.scaleX * factor)),
                scaleY: Math.min(10, Math.max(0.01, gesture.transform.scaleY * factor)),
              };
              draftTransformRef.current = next;
              setDraftTransform(next);
            }}
            onPointerUp={(event) => {
              if (scaleGesture.current?.pointerId !== event.pointerId) return;
              event.preventDefault();
              event.stopPropagation();
              commitTransformScale();
              event.currentTarget.releasePointerCapture?.(event.pointerId);
            }}
            onPointerCancel={() => {
              scaleGesture.current = null;
              clearWindowMouseUp();
              draftTransformRef.current = null;
              setDraftTransform(null);
            }}
            onKeyDown={(event) => {
              if (!['ArrowUp', 'ArrowRight', 'ArrowDown', 'ArrowLeft'].includes(event.key)) return;
              event.preventDefault();
              event.stopPropagation();
              const direction = event.key === 'ArrowUp' || event.key === 'ArrowRight' ? 1 : -1;
              const delta = direction * (event.shiftKey ? 0.1 : 0.01);
              onReplaceClip(setClipTransformAtTime(
                clip,
                offsetSeconds,
                { scale_x: Math.min(10, Math.max(0.01, transform.scaleX + delta)), scale_y: Math.min(10, Math.max(0.01, transform.scaleY + delta)) },
                fps,
                () => globalThis.crypto.randomUUID(),
              ));
            }}
          />
        ) : null}
      </div>
    ) : null}
    </div>
  );
}, (previous, next) => previous.clip === next.clip
  && previous.src === next.src
  && previous.poolRole === next.poolRole
  && previous.fps === next.fps
  && previous.projectWidth === next.projectWidth
  && previous.projectHeight === next.projectHeight
  && previous.offsetSeconds === next.offsetSeconds
  && previous.target === next.target
  && previous.presented === next.presented
  && previous.previewSlot === next.previewSlot
  && previous.playing === next.playing
  && previous.editable === next.editable
  && previous.transportRate === next.transportRate
  && previous.readinessKey === next.readinessKey
  && previous.drivesTimeline === next.drivesTimeline
  && previous.forceMuted === next.forceMuted
  && previous.audioGain === next.audioGain
  && previous.clipPan === next.clipPan
  && previous.trackPan === next.trackPan
  && previous.layer === next.layer
  && previous.trackId === next.trackId
  && previous.onReplaceClip === next.onReplaceClip);

function materialLabel(clip: TimelineClip, deliveryState?: TimelineClipMaterializationState) {
  if (deliveryState === 'stale') return <Trans>需要重录</Trans>;
  if (deliveryState === 'unbound' || deliveryState === 'unrecorded') return <Trans>未录制</Trans>;
  const state = resolveTimelineMaterial(clip.material, clip.placement).state;
  if (state === 'stale') return <Trans>需要重录</Trans>;
  return state === 'planned' ? <Trans>未录制</Trans> : <Trans>已录制</Trans>;
}
