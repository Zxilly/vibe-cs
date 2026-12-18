import { t } from '@lingui/core/macro';
import { memo, useEffect, useRef } from 'react';

import { Button, cn } from '../../../design/primitives';
import type { TimelineClip } from '../../../shared/desktop/dto';
import { resumeMediaAudioOutput, useMediaAudioOutput } from '../mediaAudioOutput';
import { evaluatePreviewFilter, evaluatePreviewTransform, evaluatePreviewTransition } from '../programVisual';
import { MAX_TIMELINE_CLIP_SPEED } from '../timelineInteraction';
import { usePreviewVideoSeek } from '../usePreviewVideoSeek';
import { projectPercent } from './programMonitorHelpers';
import type { ProgramTextOverlay } from './types';

export const PooledPreviewImage = memo(function PooledPreviewImage({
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

export function ProgramTextOverlayView({ overlay, projectWidth, projectHeight }: {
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

export const MulticamAnglePreviewVideo = memo(function MulticamAnglePreviewVideo({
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

export const RenderPreviewVideo = memo(function RenderPreviewVideo({
  src,
  timelineTime,
  rangeStart,
  rangeEnd,
  fps,
  playing,
  playbackRate,
  presented,
  audioGain = 1,
  forceMuted = false,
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
  readonly audioGain?: number;
  readonly forceMuted?: boolean;
  readonly onReady: () => void;
  readonly onTimelineTimeChange: (seconds: number) => void;
}) {
  const videoRef = useRef<HTMLVideoElement>(null);
  const desiredTime = Math.min(rangeEnd - rangeStart, Math.max(0, timelineTime - rangeStart));
  const onTimelineTimeChangeRef = useRef(onTimelineTimeChange);
  // oxlint-disable-next-line react/refs -- latest-callback ref so the video timeupdate and ended handlers report through the current parent callback without rebinding
  onTimelineTimeChangeRef.current = onTimelineTimeChange;
  const playingForward = playing && playbackRate > 0 && presented;
  const outputMuted = forceMuted || !presented;
  useMediaAudioOutput(videoRef, audioGain, 0, 0, outputMuted);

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
      muted={outputMuted}
      data-render-preview-audio-gain={audioGain}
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
