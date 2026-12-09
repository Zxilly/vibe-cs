import { t } from '@lingui/core/macro';
import { Trans } from '@lingui/react/macro';
import { LoaderCircle } from 'lucide-react';
import { useCallback, useMemo, type CSSProperties } from 'react';

import { dataErrorMessage } from '../../data/errors';
import { useCameraReplay } from '../../data/match';
import { Button, Slider, cn } from '../../design/primitives';
import type { CameraPreview } from '../../shared/desktop/dto';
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
}

/** The caller owns transport. This viewport only projects its source time. */
export function CameraPreviewViewport({ preview, sourceTimeSeconds, readSourceTime, onSourceTimeChange,
  onFramePresented, showControls = true, className, sourceRange, presented = true, active = true, frameStyle,
  playing = false, playbackRate = 1, seekRevision = 0,
}: CameraPreviewViewportProps) {
  const replay = useCameraReplay(preview.replay);
  const replayEvents = useMemo(() => replay.data === undefined ? undefined : {
    hurtEvents: replay.data.hurt_events, deathEvents: replay.data.death_events,
    grenadeThrowEvents: replay.data.grenade_throw_events,
  }, [replay.data]);
  const showError = replay.isError && !(presented && !active && replay.data !== undefined);
  const duration = (preview.endTick - preview.startTick) / preview.tickRate;
  const start = Math.min(duration, Math.max(0, sourceRange?.start ?? 0));
  const end = Math.max(start, Math.min(duration, sourceRange?.end ?? duration));
  const time = Math.max(start, Math.min(end, sourceTimeSeconds));
  const readTick = useCallback(() => preview.startTick + Math.max(start, Math.min(end,
    readSourceTime?.() ?? sourceTimeSeconds)) * preview.tickRate, [preview, readSourceTime, sourceTimeSeconds, start, end]);
  const reportPresented = useCallback((tick: number) => onFramePresented?.((tick - preview.startTick) / preview.tickRate), [onFramePresented, preview]);
  return (
    <div className={cn('relative flex min-h-0 flex-col text-on-media', presented ? 'bg-media' : 'bg-transparent', className)}>
      {presented && !showError && <span className={cn('pointer-events-none absolute right-3 z-10 rounded bg-surface-chrome px-2 py-1 text-xs text-text', showControls ? 'top-14' : 'top-3')}><Trans>预演</Trans></span>}
      {showError ? active && (
        <div role="alert" className="flex flex-1 flex-col items-center justify-center gap-3 p-4 text-sm">
          <p>{dataErrorMessage(replay.error) ?? t`预演暂时不可用，请重试。`}</p>
          <Button
            size="sm"
            variant="media"
            onClick={() => void replay.refetch()}
          ><Trans>重试</Trans></Button>
        </div>
      ) : replay.data === undefined ? active && (
        <div className="grid flex-1 place-items-center p-4">
          <p role="status" aria-busy="true" className="inline-flex items-center gap-2 rounded-full border border-media-divider bg-media/90 px-3.5 py-2 text-xs text-on-media">
            <LoaderCircle className="size-3.5 animate-spin text-accent" aria-hidden="true" />
            <Trans>正在加载预演…</Trans>
          </p>
        </div>
      ) : (
        <Scene3DView mapName={preview.mapName} frames={replay.data.frames} heDetonations={replay.data.he_detonations} bulletTraces={replay.data.bullet_traces}
          replaySource={preview.replay?.producerRunId ? { kind: 'run', runId: preview.replay.producerRunId } : null}
          playbackRate={playbackRate}
          dynamicProps={replay.data.fidelity.dynamic_props} replayEvents={replayEvents} rounds={replay.data.rounds}
          tick={preview.startTick + time * preview.tickRate}
          readTick={readTick} tickRate={preview.tickRate} selectedPlayerId={preview.playerId}
          playing={active && playing} seekRevision={active ? seekRevision : CAMERA_PREVIEW_CONFIG.inactiveSeekRevision}
          cameraSamples={preview.plan?.samples ?? null} cameraAspectRatio={preview.aspectRatio}
          cameraDiagnostics={preview.plan?.diagnostics ?? null}
          initialMode={CAMERA_PREVIEW_CONFIG.initialMode} showControls={showControls} onFramePresented={reportPresented} presented={presented} active={active} frameStyle={frameStyle} className="min-h-0 flex-1" />
      )}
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
