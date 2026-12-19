import { t } from '@lingui/core/macro';
import { Trans } from '@lingui/react/macro';
import {
  ChevronLeft,
  ChevronRight,
  ChevronsLeft,
  ChevronsRight,
  Maximize,
  Minimize,
  Pause,
  Play,
  Repeat,
  Volume2,
  VolumeX,
} from 'lucide-react';
import { useEffect, useRef, useState } from 'react';

import { Button, NativeSelect, Slider, cn } from '../../../design/primitives';
import { formatTimelinePosition, type TimelineTimeDisplayMode } from '../../../design/timeline';
import { Scene3DQualityPopover } from '../../scene3d/Scene3DQualityPopover';
import type { TimelineClip, TimelineClipMaterializationState } from '../../../shared/desktop/dto';
import { resolveTimelineMaterial } from '../timelineMaterial';
import type { ProgramSourceStatusKind } from './types';

export type ProgramCanvasZoom = 'fit' | 0.5 | 1 | 1.5 | 2;
const PLAYBACK_SPEEDS = [0.25, 0.5, 1, 1.5, 2, 4] as const;

function ProgramSourceStatusPill({ status }: { readonly status: ProgramSourceStatusKind }) {
  const toneClass = status === 'recorded'
    ? 'border-ok-border bg-ok-surface text-ok-text'
    : status === 'rendered-preview'
      ? 'border-accent-300 bg-accent-100 text-accent-700'
      : status === 'stale'
        ? 'border-fail-border bg-fail-surface text-fail-text'
        : status === 'planned-preview'
          ? 'border-accent-300 bg-accent-100 text-accent-700'
          : 'border-divider bg-bg text-neutral-700';
  const dotClass = status === 'recorded'
    ? 'bg-ok'
    : status === 'rendered-preview'
      ? 'bg-accent'
      : status === 'stale'
        ? 'bg-fail'
        : status === 'planned-preview'
          ? 'bg-accent'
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
        ? <Trans>3D 预演</Trans>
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

export function ProgramTransportBar({
  simpleMode = false,
  title,
  sourceStatus,
  playing,
  playbackRate,
  fps,
  timeDisplayMode,
  timeSeconds,
  durationSeconds,
  loopEnabled = false,
  volume = 1,
  muted = false,
  canvasZoom = 'fit',
  onTogglePlayback,
  onToggleLoop,
  onPlaybackRateChange,
  onVolumeChange,
  onToggleMute,
  onCanvasZoomChange,
  onShuttle,
  onStepFrame,
  onSeek,
}: {
  readonly title: string | undefined;
  readonly sourceStatus: ProgramSourceStatusKind | null;
  readonly playing: boolean;
  readonly fps: number;
  readonly timeDisplayMode: TimelineTimeDisplayMode;
  readonly playbackRate: number;
  readonly timeSeconds: number;
  readonly durationSeconds: number;
  readonly loopEnabled?: boolean;
  readonly volume?: number;
  readonly muted?: boolean;
  readonly canvasZoom?: ProgramCanvasZoom;
  readonly onTogglePlayback: () => void;
  readonly onToggleLoop?: (() => void) | undefined;
  readonly onPlaybackRateChange?: ((rate: number) => void) | undefined;
  readonly onVolumeChange?: ((volume: number) => void) | undefined;
  readonly onToggleMute?: (() => void) | undefined;
  readonly onCanvasZoomChange?: ((zoom: ProgramCanvasZoom) => void) | undefined;
  readonly onShuttle: (direction: -1 | 0 | 1) => void;
  readonly onStepFrame: (direction: -1 | 1) => void;
  readonly onSeek: (seconds: number) => void;
  readonly simpleMode?: boolean | undefined;
}) {
  const [fullscreen, setFullscreen] = useState(false);
  const barRef = useRef<HTMLDivElement>(null);
  useEffect(() => {
    const sync = () => {
      const monitor = barRef.current?.closest('[data-program-monitor]') ?? null;
      setFullscreen(monitor !== null && document.fullscreenElement === monitor);
    };
    document.addEventListener('fullscreenchange', sync);
    return () => document.removeEventListener('fullscreenchange', sync);
  }, []);
  const toggleFullscreen = () => {
    const monitor = barRef.current?.closest('[data-program-monitor]') ?? null;
    if (monitor === null) return;
    if (document.fullscreenElement === monitor) void document.exitFullscreen();
    else void monitor.requestFullscreen?.();
  };
  const duration = Math.max(durationSeconds, 1 / fps);
  const effectiveSpeed = Math.abs(playbackRate) > 0 ? Math.abs(playbackRate) : 1;
  const speedValue = PLAYBACK_SPEEDS.includes(effectiveSpeed as (typeof PLAYBACK_SPEEDS)[number])
    ? String(effectiveSpeed)
    : '1';
  const iconButton = 'rounded-sm';
  const compactSelectClass = 'h-6 w-auto cursor-pointer rounded-sm border-divider bg-bg px-1 py-0 font-mono text-xs leading-none tabular-nums';
  return (
    <div
      ref={barRef}
      data-program-transport
      className="flex flex-none flex-col gap-0.5 border-t border-divider bg-surface-chrome px-3 pb-1 text-xs text-text"
    >
      <input
        type="range"
        data-program-seek
        aria-label={t`节目进度`}
        min={0}
        max={duration}
        step={1 / fps}
        value={Math.min(timeSeconds, duration)}
        onChange={(event) => onSeek(Number(event.currentTarget.value))}
        className="timeline-zoom w-full cursor-pointer"
      />
      <div className="grid grid-cols-[minmax(0,1fr)_auto_minmax(0,1fr)] items-center gap-2">
        <div className="flex min-w-0 items-center gap-2">
          <span
            data-program-timecode
            className="flex-none whitespace-nowrap font-mono text-xs font-medium tracking-tight tabular-nums text-text"
          >
            {formatTimelinePosition(timeSeconds, fps, timeDisplayMode)}
            <span className="text-neutral-600"> / {formatTimelinePosition(durationSeconds, fps, timeDisplayMode)}</span>
          </span>
          {title === undefined || title === '' ? null : (
            <span className="hidden min-w-0 truncate text-neutral-600 @min-[760px]/program:block" title={title}>
              {title}
            </span>
          )}
        </div>
        <div data-program-transport-controls className="flex flex-none items-center justify-center gap-0.5">
          {simpleMode ? null : (
            <>
              <Button variant="ghost" size="xs" icon className={cn('hidden @min-[380px]/program:inline-flex', iconButton)} aria-label={t`上一帧`} onClick={() => onStepFrame(-1)}>
                <ChevronLeft className="size-4" aria-hidden="true" />
              </Button>
              <Button variant="ghost" size="xs" icon className={cn('hidden @min-[460px]/program:inline-flex', iconButton)} aria-label={t`J 反向播放`} onClick={() => onShuttle(-1)}>
                <ChevronsLeft className="size-4" aria-hidden="true" />
              </Button>
            </>
          )}
          <Button
            variant={playing ? 'primary' : 'secondary'}
            size="sm"
            icon
            className="mx-0.5 rounded-md shadow-[var(--shadow-sm)]"
            aria-label={playing ? t`K 暂停时间轴` : t`播放时间轴`}
            onClick={playing ? () => onShuttle(0) : onTogglePlayback}
          >
            {playing ? <Pause className="size-4" aria-hidden="true" /> : <Play className="size-4 translate-x-[1px]" aria-hidden="true" />}
          </Button>
          {simpleMode ? null : (
            <>
              <Button variant="ghost" size="xs" icon className={cn('hidden @min-[460px]/program:inline-flex', iconButton)} aria-label={t`L 正向播放`} onClick={() => onShuttle(1)}>
                <ChevronsRight className="size-4" aria-hidden="true" />
              </Button>
              <Button variant="ghost" size="xs" icon className={cn('hidden @min-[380px]/program:inline-flex', iconButton)} aria-label={t`下一帧`} onClick={() => onStepFrame(1)}>
                <ChevronRight className="size-4" aria-hidden="true" />
              </Button>
              {onToggleLoop !== undefined && (
                <Button
                  variant="ghost"
                  size="xs"
                  icon
                  className={cn(
                    'hidden @min-[420px]/program:inline-flex',
                    iconButton,
                    loopEnabled && 'bg-accent-100 text-accent-700 hover:not-disabled:bg-accent-100',
                  )}
                  aria-label={t`循环播放`}
                  aria-pressed={loopEnabled}
                  title={t`循环播放`}
                  onClick={onToggleLoop}
                >
                  <Repeat className="size-3.5" aria-hidden="true" />
                </Button>
              )}
            </>
          )}
        </div>
        <div className="flex min-w-0 items-center justify-end gap-1.5">
          {onToggleMute !== undefined && (
            <div className="hidden flex-none items-center gap-1 @min-[520px]/program:inline-flex" data-program-volume-control="">
              <Button
                variant="ghost"
                size="xs"
                icon
                className={cn(iconButton, muted && 'text-neutral-500')}
                aria-label={muted ? t`取消静音` : t`静音预览`}
                aria-pressed={muted}
                title={muted ? t`取消静音` : t`静音预览`}
                onClick={onToggleMute}
              >
                {muted || volume <= 0 ? <VolumeX className="size-3.5" aria-hidden="true" /> : <Volume2 className="size-3.5" aria-hidden="true" />}
              </Button>
              {onVolumeChange !== undefined && (
                <Slider
                  aria-label={t`预览音量`}
                  min={0}
                  max={1}
                  step={0.05}
                  value={muted ? 0 : volume}
                  valueText={`${Math.round((muted ? 0 : volume) * 100)}%`}
                  onChange={onVolumeChange}
                  className="hidden w-14 @min-[680px]/program:flex"
                />
              )}
            </div>
          )}
          {simpleMode ? null : onPlaybackRateChange !== undefined ? (
            <>
              {(!playing || playbackRate < 0) && (
                <span className="hidden flex-none whitespace-nowrap font-mono tabular-nums text-neutral-600 @min-[420px]/program:inline">
                  {playing ? `${playbackRate.toFixed(1)}x` : <Trans>暂停</Trans>}
                </span>
              )}
              <NativeSelect
                size="sm"
                aria-label={t`播放速度`}
                title={t`播放速度`}
                value={speedValue}
                onChange={(event) => onPlaybackRateChange(Number(event.currentTarget.value))}
                className={cn('hidden flex-none @min-[420px]/program:inline-block', compactSelectClass)}
              >
                {PLAYBACK_SPEEDS.map((speed) => (
                  <option key={speed} value={String(speed)}>
                    {speed === 0.25 ? '0.25x' : `${speed.toFixed(1)}x`}
                  </option>
                ))}
              </NativeSelect>
            </>
          ) : (
            <span className="hidden flex-none whitespace-nowrap font-mono tabular-nums text-neutral-600 @min-[420px]/program:inline">
              {playing ? `${playbackRate.toFixed(1)}x` : <Trans>暂停</Trans>}
            </span>
          )}
          {!simpleMode && onCanvasZoomChange !== undefined && (
            <NativeSelect
              size="sm"
              aria-label={t`画布缩放`}
              title={t`画布缩放`}
              value={String(canvasZoom)}
              onChange={(event) => {
                const raw = event.currentTarget.value;
                onCanvasZoomChange(raw === 'fit' ? 'fit' : Number(raw) as Exclude<ProgramCanvasZoom, 'fit'>);
              }}
              className={cn('hidden flex-none @min-[600px]/program:inline-block', compactSelectClass)}
            >
              <option value="fit">{t`适应`}</option>
              <option value="0.5">50%</option>
              <option value="1">100%</option>
              <option value="1.5">150%</option>
              <option value="2">200%</option>
            </NativeSelect>
          )}
          {sourceStatus === 'planned-preview' && <Scene3DQualityPopover side="top" className="h-6 px-1.5" />}
          {sourceStatus === null ? null : <span className="hidden @min-[520px]/program:inline-flex"><ProgramSourceStatusPill status={sourceStatus} /></span>}
          <Button
            variant="ghost"
            size="xs"
            icon
            className={iconButton}
            aria-label={fullscreen ? t`退出全屏` : t`全屏预览`}
            aria-pressed={fullscreen}
            onClick={toggleFullscreen}
          >
            {fullscreen ? <Minimize className="size-4" aria-hidden="true" /> : <Maximize className="size-4" aria-hidden="true" />}
          </Button>
        </div>
      </div>
    </div>
  );
}

export function materialLabel(clip: TimelineClip, deliveryState?: TimelineClipMaterializationState) {
  if (deliveryState === 'stale') return <Trans>需要重录</Trans>;
  if (deliveryState === 'unbound' || deliveryState === 'unrecorded') return <Trans>未录制</Trans>;
  const state = resolveTimelineMaterial(clip.material, clip.placement).state;
  if (state === 'stale') return <Trans>需要重录</Trans>;
  return state === 'planned' ? <Trans>未录制</Trans> : <Trans>已录制</Trans>;
}
