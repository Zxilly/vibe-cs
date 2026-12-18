import { useCameraEditor } from './CameraEditor';
import { Trans } from '@lingui/react/macro';
import { t } from '@lingui/core/macro';
import { LoaderCircle } from 'lucide-react';
import { useCallback, useEffect, useLayoutEffect, useMemo, useRef } from 'react';

import { dataErrorMessage } from '../../data/errors';
import { useProjectCameraPreview } from '../../data/projects';
import { Button } from '../../design/primitives';
import type { CameraPreview, TimelineClip } from '../../shared/desktop/dto';
import { CameraPreviewViewport } from '../scene3d/CameraPreviewViewport';
import { clipPlaybackSpeedAtLocalTime, clipSourceTimeAtLocalTime } from './timelineInteraction';
import { evaluatePreviewFilter, evaluatePreviewTransform, evaluatePreviewTransition } from './programVisual';

export interface CameraPreviewEntry {
  readonly key: string;
  readonly projectId: string;
  readonly clip: TimelineClip;
  readonly revision: number;
}

/** One stable clip slot across Head revisions. Time comes only from the existing transport. */
export function PooledCameraPreview({ entry, target, recordedFallback, presented, timelineTimeSeconds, readTimelineTime, playing, playbackRate, seekRevision, onReady, onUnavailable, projectWidth, projectHeight }: {
  readonly entry: CameraPreviewEntry;
  readonly target: boolean;
  /** The clip has a recorded take mounted underneath, which stays visible while this scene loads or fails. */
  readonly recordedFallback: boolean;
  readonly presented: boolean;
  readonly timelineTimeSeconds: number;
  readonly readTimelineTime: () => number;
  readonly playing: boolean;
  readonly playbackRate: number;
  readonly seekRevision: number;
  readonly onReady: () => void;
  readonly onUnavailable: () => void;
  readonly projectWidth: number;
  readonly projectHeight: number;
}) {
  const editor = useCameraEditor(entry.clip.id);
  const query = useProjectCameraPreview(entry.projectId, entry.clip.id, entry.revision);
  useEffect(() => {
    if (target && query.isError) onUnavailable();
  }, [target, query.isError, onUnavailable]);
  const frozenTime = useRef(entry.clip.placement.source_in);
  const frozenPreview = useRef<CameraPreview | undefined>(undefined);
  const lastLocalTime = useRef(0);
  const active = target && !query.isError;
  // oxlint-disable-next-line react/refs -- a presented slot that lost the target keeps its last decoded preview until the replacement is ready; freezing it must not schedule a render
  const preview = active && query.data ? query.data.preview : presented ? frozenPreview.current : undefined;
  // oxlint-disable-next-line react/refs -- the frozen slot keeps the local time of its last presented frame, written by reportReady without a render
  const localTime = active ? timelineTimeSeconds - entry.clip.placement.start : lastLocalTime.current;
  // oxlint-disable-next-line react-hooks/exhaustive-deps -- an identity token: each listed input invalidates the in-flight frame report, so the deps are the point
  const request = useMemo(() => ({}), [entry.key, preview, active, seekRevision]);
  const owner = useRef<{ request: object; active: boolean; presented: boolean; readTimelineTime: () => number; onReady: () => void } | null>(null);
  useLayoutEffect(() => {
    owner.current = { request, active, presented, readTimelineTime, onReady };
    return () => { owner.current = null; };
  }, [request, active, presented, readTimelineTime, onReady]);
  const readSourceTime = useCallback(() => {
    if (owner.current?.active) return clipSourceTimeAtLocalTime(entry.clip,
      owner.current.readTimelineTime() - entry.clip.placement.start);
    return frozenTime.current;
  }, [entry.clip]);
  // oxlint-disable-next-line react/refs -- the frozen slot holds the source time of its last presented frame, written by reportReady without a render
  const time = active ? clipSourceTimeAtLocalTime(entry.clip, localTime) : frozenTime.current;
  const transform = evaluatePreviewTransform(entry.clip, localTime);
  const transition = evaluatePreviewTransition(entry.clip, localTime, projectWidth);
  const filter = evaluatePreviewFilter(entry.clip, projectWidth);
  const reportReady = useCallback((seconds: number) => {
    const current = owner.current;
    if (current?.request !== request || !current.active || preview === undefined) return;
    const local = current.readTimelineTime() - entry.clip.placement.start;
    const source = clipSourceTimeAtLocalTime(entry.clip, local);
    const expected = Math.max(0, Math.min((preview.endTick - preview.startTick) / preview.tickRate, source));
    if (!Number.isFinite(seconds) || (!playing && Math.abs(expected - seconds) > 0.5 / preview.tickRate)) return;
    frozenTime.current = seconds;
    frozenPreview.current = preview;
    lastLocalTime.current = local;
    if (!current.presented) current.onReady();
  }, [entry.clip, playing, preview, request]);

  return (
    <div className="absolute inset-0" style={{ pointerEvents: target && !(recordedFallback && query.isError) ? 'auto' : 'none', zIndex: target ? 1 : 0 }}
      data-camera-pool-key={entry.key} data-camera-clip-id={entry.clip.id} data-camera-target={target}
      data-camera-presented={presented} aria-hidden={!target && !presented}>
      {/* oxlint-disable-next-line react/refs -- renders the frozen last-presented preview until the replacement is ready */}
      {preview !== undefined && (target || presented) && (
        <CameraPreviewViewport onObserverPose={target && !playing ? editor?.onObserverPose : undefined}
          freeCamera={target && !playing ? editor?.control : undefined}
          freeCameraKeys={entry.clip.capture_intent?.camera_style === 'free' ? entry.clip.capture_intent.camera_keys : undefined}
          preview={preview} sourceTimeSeconds={time} readSourceTime={readSourceTime}
          playing={active && playing} playbackRate={playbackRate * clipPlaybackSpeedAtLocalTime(entry.clip, localTime)}
          seekRevision={seekRevision}
          frameStyle={{
            opacity: transform.opacity * transition.opacityFactor,
            transform: `translate3d(${transform.x / Math.max(1, projectWidth) * 100}%, ${transform.y / Math.max(1, projectHeight) * 100}%, 0) rotate(${transform.rotation + transition.rotation}deg) scale(${transform.scaleX * transition.scale}, ${transform.scaleY * transition.scale})`,
            transformOrigin: 'center',
            filter: [filter.filter === 'none' ? '' : filter.filter, transition.filter].filter(Boolean).join(' ') || 'none',
            clipPath: transition.clipPath,
          }}
          onFramePresented={reportReady} showControls={false} presented={presented} active={active} className="h-full" />
      )}
      {/* oxlint-disable-next-line react/refs -- its loading branch tests whether a live or frozen preview exists */}
      {target && !recordedFallback && (query.isError ? (
        <div role="alert" className="absolute inset-x-3 top-1/2 flex -translate-y-1/2 flex-col items-center gap-3 rounded-md border border-media-divider bg-media/90 p-4 text-center text-sm text-on-media">
          <p>{dataErrorMessage(query.error) ?? t`预演暂时不可用，请重试。`}</p>
          <Button
            size="sm"
            variant="secondary"
            className="border-media-divider bg-white/10 text-on-media hover:not-disabled:bg-white/20 active:not-disabled:bg-white/25"
            onClick={() => void query.refetch()}
          ><Trans>重试</Trans></Button>
        </div>
      // oxlint-disable-next-line react/refs -- the loading state is shown only while neither a live nor a frozen preview exists
      ) : preview === undefined && (
        <div role="status" aria-busy="true" className="absolute inset-0 grid place-items-center p-4">
          <span className="inline-flex items-center gap-2 rounded-full border border-media-divider bg-media/90 px-3 py-1.5 text-xs text-on-media">
            <LoaderCircle className="size-3.5 animate-spin" aria-hidden="true" />
            <Trans>正在加载预演…</Trans>
          </span>
        </div>
      ))}
    </div>
  );
}
