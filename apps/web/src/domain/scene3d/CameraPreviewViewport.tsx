import { t } from '@lingui/core/macro';
import { Trans } from '@lingui/react/macro';
import { useCallback, useMemo, type CSSProperties } from 'react';

import { Slider, cn } from '../../design/primitives';
import type { CameraPreview } from '../../shared/desktop/dto';
import { sampleFreeCameraPath, type FreeCameraControl, type FreeCameraKey } from './freeCamera';
import { Scene3DView } from './Scene3DView';
import type { Scene3DMode } from './types';

const CAMERA_PREVIEW_CONFIG = {
  initialMode: 'camera' satisfies Scene3DMode,
  inactiveSeekRevision: -1,
  timeDisplayDecimals: 2,
} as const;

export interface CameraPreviewViewportProps {
  readonly preview: CameraPreview;
  readonly sourceTimeSeconds: number;
  readonly readSourceTime?: () => number;
  readonly playing?: boolean;
  readonly playbackRate?: number;
  readonly seekRevision?: number;
  readonly onSourceTimeChange?: (seconds: number) => void;
  readonly onFramePresented?: (seconds: number) => void;
  readonly showControls?: boolean;
  readonly className?: string;
  readonly sourceRange?: { readonly start: number; readonly end: number } | undefined;
  readonly presented?: boolean;
  readonly active?: boolean;
  readonly frameStyle?: CSSProperties;
  readonly onObserverPose?: ((pose: FreeCameraKey | null) => void) | undefined;
  readonly freeCamera?: FreeCameraControl | undefined;
  readonly freeCameraKeys?: readonly FreeCameraKey[] | undefined;
}

/** The caller owns transport. This viewport only projects its source time. */
export function CameraPreviewViewport({ preview, sourceTimeSeconds, readSourceTime, onSourceTimeChange,
  onFramePresented, showControls = true, className, sourceRange, presented = true, active = true, frameStyle,
  playing = false, playbackRate = 1, seekRevision = 0, freeCamera, freeCameraKeys, onObserverPose,
}: CameraPreviewViewportProps) {
  const shot = useMemo(() => ({ startTick: preview.startTick, fps: preview.captureFps, pov: preview.pov }),
    [preview.startTick, preview.captureFps, preview.pov]);
  const effectiveCameraSamples = useMemo(
    () => (freeCameraKeys !== undefined && freeCameraKeys.length > 0
      ? sampleFreeCameraPath(freeCameraKeys, preview.startTick, preview.endTick, preview.tickRate)
      : preview.plan?.samples ?? null),
    [freeCameraKeys, preview.endTick, preview.plan?.samples, preview.startTick, preview.tickRate],
  );
  const editing = active && !playing ? freeCamera : undefined;
  const duration = (preview.endTick - preview.startTick) / preview.tickRate;
  const start = Math.min(duration, Math.max(0, sourceRange?.start ?? 0));
  const end = Math.max(start, Math.min(duration, sourceRange?.end ?? duration));
  const time = Math.max(start, Math.min(end, sourceTimeSeconds));
  const readTick = useCallback(() => preview.startTick + Math.max(start, Math.min(end,
    readSourceTime?.() ?? sourceTimeSeconds)) * preview.tickRate, [preview, readSourceTime, sourceTimeSeconds, start, end]);
  const reportPresented = useCallback((tick: number) => onFramePresented?.((tick - preview.startTick) / preview.tickRate), [onFramePresented, preview]);
  return (
    <div className={cn('relative flex min-h-0 flex-col text-on-media', presented ? 'bg-media' : 'bg-transparent', className)}>
      {presented && <span className={cn('pointer-events-none absolute right-3 z-10 rounded bg-surface-chrome px-2 py-1 text-xs text-text', showControls ? 'top-14' : 'top-3')}><Trans>预演</Trans></span>}
      <Scene3DView mapName={preview.mapName}
        freeCamera={editing} onObserverPose={onObserverPose}
        replaySource={{ kind: 'run', runId: preview.replay.producerRunId }}
        playbackRate={playbackRate}
        tick={preview.startTick + time * preview.tickRate}
        readTick={readTick} tickRate={preview.tickRate} selectedPlayerId={preview.playerId}
        playing={active && playing} seekRevision={active ? seekRevision : CAMERA_PREVIEW_CONFIG.inactiveSeekRevision}
        cameraSamples={effectiveCameraSamples} cameraAspectRatio={preview.aspectRatio} shot={shot}
        cameraDiagnostics={preview.plan?.diagnostics ?? null}
        initialMode={CAMERA_PREVIEW_CONFIG.initialMode} showControls={showControls} onFramePresented={reportPresented}
        presented={presented} active={active} frameStyle={frameStyle} className="min-h-0 flex-1" />
      {showControls && onSourceTimeChange !== undefined && (
        <div className="flex items-center gap-3 border-t border-media-divider px-3 py-2 text-xs">
          <span className="shrink-0"><Trans>预演位置</Trans></span>
          <Slider
            className="min-w-0 flex-1"
            aria-label={t`预演位置`}
            min={start}
            max={end}
            step={1 / preview.tickRate}
            value={time}
            onChange={onSourceTimeChange}
          />
          <span className="tabular-nums">
            {time.toFixed(CAMERA_PREVIEW_CONFIG.timeDisplayDecimals)} / {end.toFixed(CAMERA_PREVIEW_CONFIG.timeDisplayDecimals)} s
          </span>
        </div>
      )}
    </div>
  );
}
