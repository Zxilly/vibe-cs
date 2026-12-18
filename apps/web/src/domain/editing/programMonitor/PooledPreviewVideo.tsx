import { t } from '@lingui/core/macro';
import { memo, useEffect, useLayoutEffect, useRef, useState } from 'react';

import type { TimelineClip } from '../../../shared/desktop/dto';
import { evaluateClipKeyframeProperty } from '../keyframeEditing';
import { resumeMediaAudioOutput, useMediaAudioOutput } from '../mediaAudioOutput';
import { evaluatePreviewFilter, evaluatePreviewTransform, evaluatePreviewTransition } from '../programVisual';
import {
  clipAudioFadeFactor,
  clipPlaybackSpeedAtLocalTime,
  clipSourceTimeAtLocalTime,
  MAX_TIMELINE_CLIP_SPEED,
  MIN_TIMELINE_CLIP_SPEED,
} from '../timelineInteraction';
import { usePreviewVideoSeek } from '../usePreviewVideoSeek';
import { previewSlotGeometry } from './programMonitorHelpers';
import { ProgramTransformOverlay, type EvaluatedPreviewTransform } from './ProgramTransformOverlay';
import type { PreviewPoolRole, PreviewSlot } from './types';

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

export const PooledPreviewVideo = memo(function PooledPreviewVideo({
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
  const [draftTransform, setDraftTransform] = useState<EvaluatedPreviewTransform | null>(null);
  const draftTransformRef = useRef(draftTransform);
  // oxlint-disable-next-line react/refs -- latest-value ref: gesture and keyboard handlers write the in-flight transform synchronously and read it before React re-renders
  draftTransformRef.current = draftTransform;
  const transform = draftTransform ?? evaluatedTransform;
  const previewFilter = evaluatePreviewFilter(clip, projectWidth);
  const previewTransition = evaluatePreviewTransition(clip, offsetSeconds, projectWidth);
  const playbackSpeed = clipPlaybackSpeedAtLocalTime(clip, offsetSeconds);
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
      Math.max(MIN_TIMELINE_CLIP_SPEED, playbackSpeed * (transportRate > 0 ? transportRate : 1)),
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
        <ProgramTransformOverlay
          clip={clip}
          fps={fps}
          offsetSeconds={offsetSeconds}
          projectWidth={projectWidth}
          projectHeight={projectHeight}
          transform={transform}
          draftTransformRef={draftTransformRef}
          setDraftTransform={setDraftTransform}
          onReplaceClip={onReplaceClip}
        />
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
