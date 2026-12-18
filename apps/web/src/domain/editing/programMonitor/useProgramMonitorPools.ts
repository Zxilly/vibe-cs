import { useCallback, useEffect, useLayoutEffect, useMemo, useRef, useState } from 'react';

import { useNativeShell } from '../../../data/nativeShell';
import type {
  ExportJobRecord,
  MediaAsset,
  NestedSequenceMedia,
  Project,
  TimelineClip,
  TimelineClipMaterializationState,
} from '../../../shared/desktop/dto';
import { multicamAnglesAtTime } from '../multicamEditing';
import type { CameraPreviewEntry } from '../PooledCameraPreview';
import { activeProjectRenderPreview, projectRenderPreviewStreamPath } from '../renderPreview';
import type { TimelineRollingPreview, TimelineSlidePreview } from '../timelineInteraction';
import { resolveTimelineMaterial } from '../timelineMaterial';
import {
  advanceTimelineTransport,
  clipIndexAtTimelineTime,
  isLiveCameraClip,
  isStillImageTimelineClip,
  programPreviewStreamPath,
  programTextOverlays,
  transportReachedBoundary,
} from './programMonitorHelpers';
import {
  EMPTY_CLIPS,
  type ImagePreviewMedia,
  type OverlayPreviewMedia,
  type PreviewMedia,
  type PreviewReadiness,
  type StoryPreviewMedia,
} from './types';

export function useProgramMonitorPools({
  project,
  deliveryStateByClipId,
  mediaAssetsById,
  useMediaProxies,
  renderPreviews,
  nestedSequenceMediaByClipId,
  timelineTimeSeconds,
  playing,
  playbackRate,
  rollingPreview,
  slidePreview,
  playbackRange,
  onTimelineTimeChange,
  onPlaybackEnd,
}: {
  readonly project: Project;
  readonly deliveryStateByClipId: ReadonlyMap<string, TimelineClipMaterializationState>;
  readonly mediaAssetsById: ReadonlyMap<string, MediaAsset>;
  readonly useMediaProxies: boolean;
  readonly renderPreviews: readonly ExportJobRecord[];
  readonly nestedSequenceMediaByClipId: ReadonlyMap<string, NestedSequenceMedia>;
  readonly timelineTimeSeconds: number;
  readonly playing: boolean;
  readonly playbackRate: number;
  readonly rollingPreview: TimelineRollingPreview | null;
  readonly slidePreview: TimelineSlidePreview | null;
  readonly playbackRange: { readonly start: number; readonly end: number } | null;
  readonly onTimelineTimeChange: (seconds: number, source?: 'playback') => void;
  readonly onPlaybackEnd: () => void;
}) {
  const shell = useNativeShell();
  const story = project.document.tracks.find((track) => track.id === project.document.story_track_id) ?? null;
  const clips = story?.clips ?? EMPTY_CLIPS;
  const storyOutputEnabled = story !== null && !story.hidden;
  const targetTimelineTime = Math.min(project.document.duration_seconds, Math.max(0, timelineTimeSeconds));
  const transportStart = Math.max(0, playbackRange?.start ?? 0);
  const transportEnd = Math.min(project.document.duration_seconds, playbackRange?.end ?? project.document.duration_seconds);
  const selectedIndex = clipIndexAtTimelineTime(clips, targetTimelineTime, project.document.duration_seconds, project.document.fps);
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
  const previewOffsetSeconds = selected === null ? 0 : targetTimelineTime - selected.placement.start;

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
    const candidates: TimelineClip[] = [];
    const seen = new Set<string>();
    const addCandidate = (clip: TimelineClip | null | undefined) => {
      if (clip === null || clip === undefined || seen.has(clip.id)) return;
      seen.add(clip.id);
      candidates.push(clip);
    };
    if (storyOutputEnabled) {
      for (const index of [selectedIndex - 1, selectedIndex, selectedIndex + 1]) {
        addCandidate(clips[index]);
      }
      if (rollingActive) {
        addCandidate(rollingLeft);
        addCandidate(rollingRight);
      }
      if (slideActive) {
        addCandidate(slidePrevious);
        addCandidate(slideClip);
        addCandidate(slideNext);
      }
    }
    const result: PreviewMedia[] = [];
    for (const clip of candidates) {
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
  }, [
    clips,
    mediaAssetsById,
    nestedSequenceMediaByClipId,
    rollingActive,
    rollingLeft,
    rollingRight,
    selectedIndex,
    shell,
    slideActive,
    slideClip,
    slideNext,
    slidePrevious,
    storyOutputEnabled,
    useMediaProxies,
  ]);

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
      if (clip !== undefined && isLiveCameraClip(clip)) {
        result.push({
          key: JSON.stringify([project.id, clip.capture_intent?.demo_id ?? '', clip.id]),
          projectId: project.id,
          clip,
          revision: project.revision,
        });
      }
    }
    if (presentedCamera !== null && !result.some((entry) => entry.key === presentedCamera.key)) result.push(presentedCamera);
    return result;
  }, [clips, selectedIndex, project.id, project.revision, presentedCamera, storyOutputEnabled]);

  // Demo clips always present the live scene, even when a recorded take exists:
  // the take stays mounted underneath as the audio and transport clock.
  const targetCameraKey = storyOutputEnabled && selected !== null && isLiveCameraClip(selected)
    ? JSON.stringify([project.id, selected.capture_intent?.demo_id ?? '', selected.id])
    : null;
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
  const rollingReady = rollingActive && rollingReadyIds.has(rollingLeft.id) && rollingReadyIds.has(rollingRight.id);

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

  const pooledMedia = useMemo(() => media.flatMap((item) => {
    const needsTrimSlot = slideActive && slideClip !== null && item.clip.id === slideClip.id && item.desired;
    return needsTrimSlot
      ? [{ ...item, role: 'program' as const }, { ...item, role: 'trim' as const }]
      : [{ ...item, role: 'program' as const }];
  }), [media, slideActive, slideClip]);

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
        if (src !== null) result.push({ track, clip, src });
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

  const rolling = rollingActive
    ? { left: rollingLeft, right: rollingRight, ready: rollingReady }
    : null;
  const slide = slideActive
    ? { previous: slidePrevious, clip: slideClip, next: slideNext, ready: slideReady }
    : null;

  return {
    story,
    storyOutputEnabled,
    targetTimelineTime,
    transportStart,
    transportEnd,
    selected,
    selectedDeliveryState,
    activeRenderPreview,
    activeRenderPreviewSrc,
    renderPreviewPresented,
    setPresentedRenderPreviewId,
    targetId,
    previewOffsetSeconds,
    rolling,
    rollingPreviewKey,
    setRollingReadiness,
    slide,
    slidePreviewKey,
    setSlideReadiness,
    pooledMedia,
    cameraMedia,
    activeCameraKey,
    targetCameraKey,
    targetCameraKeyRef,
    presentedCamera,
    setPresentedCamera,
    targetMediaKey,
    presentedMediaKey,
    setPresentedMediaKey,
    setRetainedVideo,
    overlayMedia,
    overlayReadyIds,
    setOverlayReadyIds,
    imageMedia,
    imageReadyIds,
    setImageReadyIds,
    textOverlays,
    multicamMedia,
    hasProgramStage,
    readTimelineTime,
  };
}
