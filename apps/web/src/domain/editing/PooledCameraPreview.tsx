import { Trans } from '@lingui/react/macro';
import { t } from '@lingui/core/macro';
import { replaceEqualDeep } from '@tanstack/react-query';
import { LoaderCircle } from 'lucide-react';
import { useCallback, useEffect, useLayoutEffect, useRef, useState } from 'react';

import { dataErrorMessage } from '../../data/errors';
import { useMapScene } from '../../data/mapScene';
import { useCameraReplay } from '../../data/match';
import { useProjectCameraPreview } from '../../data/projects';
import { Button } from '../../design/primitives';
import type { CameraPreview, TimelineClip } from '../../shared/desktop/dto';
import { CameraPreviewViewport } from '../scene3d/CameraPreviewViewport';
import { clipSourceTimeAtLocalTime } from './timelineInteraction';
import { evaluatePreviewFilter, evaluatePreviewTransform, evaluatePreviewTransition } from './programVisual';

export interface CameraPreviewEntry {
  readonly clip: TimelineClip;
  readonly revision: number;
}

/** What Scene3DView draws from a preview, besides the replay tick. */
function sceneInputs(preview: CameraPreview | undefined) {
  return preview === undefined ? [] : [preview.replay, preview.mapName, preview.playerId, preview.aspectRatio,
    preview.plan?.samples, preview.plan?.diagnostics];
}

/**
 * One clip's pool slot. Only a `rendered` slot holds a renderer (a WebGL context
 * with the whole map uploaded); the others fetch what it would draw. The
 * renderer outlives Head revisions: the last resolved preview stays mounted,
 * its frame held, until the requested revision resolves (or while that request
 * fails). Time comes only from the existing transport.
 */
export function PooledCameraPreview({ projectId, entry, rendered, target, presented, timelineTimeSeconds, readTimelineTime, onReady, projectWidth, projectHeight }: {
  readonly projectId: string;
  readonly entry: CameraPreviewEntry;
  readonly rendered: boolean;
  readonly target: boolean;
  readonly presented: boolean;
  readonly timelineTimeSeconds: number;
  readonly readTimelineTime: () => number;
  readonly onReady: () => void;
  readonly projectWidth: number;
  readonly projectHeight: number;
}) {
  const query = useProjectCameraPreview(projectId, entry.clip.id, entry.revision);
  const [held, setHeld] = useState({ data: query.data, response: query.data });
  // An unchanged preview keeps its identity, and with it the frame drawn from it.
  if (query.data !== undefined && query.data !== held.data) {
    setHeld({ data: query.data, response: replaceEqualDeep(held.response, query.data) });
  }
  const { response } = held;
  const preview = response?.preview;
  useCameraReplay(preview?.replay ?? null);
  useMapScene(preview?.mapName ?? null);
  const current = response?.revision === entry.revision;
  const sourceIn = entry.clip.placement.source_in;
  const frozenTime = useRef(sourceIn);
  // Replay tick of the last drawn frame: with unchanged scene inputs it is the same picture.
  const readyTick = useRef<number | null>(null);
  const lastLocalTime = useRef(0);
  // oxlint-disable-next-line react/refs -- a slot that loses the transport keeps its last local time's transform.
  const localTime = target ? timelineTimeSeconds - entry.clip.placement.start : lastLocalTime.current;
  useLayoutEffect(() => { if (target) lastLocalTime.current = localTime; }, [target, localTime]);
  const inputs = sceneInputs(preview);
  const owner = useRef({ target, revision: entry.revision, response, inputs, readTimelineTime, onReady });
  useLayoutEffect(() => {
    // A released renderer took its frame along, and frames drawn from other
    // scene inputs say nothing about these. Any input change makes the
    // renderer draw again; endTick or startTick alone may not.
    if (!rendered || inputs.some((value, index) => value !== owner.current.inputs[index])) {
      frozenTime.current = sourceIn;
      readyTick.current = null;
    }
    owner.current = { target, revision: entry.revision, response, inputs, readTimelineTime, onReady };
  });
  const readSourceTime = useCallback(() => {
    if (owner.current.target) return clipSourceTimeAtLocalTime(entry.clip,
      owner.current.readTimelineTime() - entry.clip.placement.start);
    return frozenTime.current;
  }, [entry.clip]);
  // oxlint-disable-next-line react/refs -- an untargeted slot keeps its last drawn frame, written per GPU frame.
  const time = target ? clipSourceTimeAtLocalTime(entry.clip, timelineTimeSeconds - entry.clip.placement.start) : frozenTime.current;
  const transform = evaluatePreviewTransform(entry.clip, localTime);
  const transition = evaluatePreviewTransition(entry.clip, localTime, projectWidth);
  const filter = evaluatePreviewFilter(entry.clip, projectWidth);
  // Only the requested revision's preview may stand in for the transport target.
  const confirmReady = useCallback(() => {
    const { target: owned, revision, response: shown, onReady: ready } = owner.current;
    if (!owned || shown?.revision !== revision || readyTick.current === null) return;
    const { startTick, endTick, tickRate } = shown.preview;
    const expected = startTick + Math.max(0, Math.min((endTick - startTick) / tickRate, readSourceTime())) * tickRate;
    if (Math.abs(expected - readyTick.current) <= 0.5) ready();
  }, [readSourceTime]);
  const reportReady = useCallback((seconds: number) => {
    // A late frame of a replaced response belongs to inputs this slot no longer shows.
    if (response === undefined || response !== owner.current.response) return;
    frozenTime.current = seconds;
    readyTick.current = response.preview.startTick + seconds * response.preview.tickRate;
    confirmReady();
  }, [response, confirmReady]);
  // A held frame may already be exactly the requested one; the slot need not
  // issue another GPU draw just because it became the transport target again.
  useEffect(() => {
    if (target) confirmReady();
  }, [target, time, response, confirmReady]);

  return (
    <div className="absolute inset-0" style={{ pointerEvents: target ? 'auto' : 'none', zIndex: target ? 1 : 0 }}
      data-camera-clip-id={entry.clip.id} data-camera-target={target}
      data-camera-presented={presented} aria-hidden={!target && !presented}>
      {rendered && response !== undefined && (
        <CameraPreviewViewport preview={response.preview} sourceTimeSeconds={time} readSourceTime={readSourceTime}
          frameStyle={{
            opacity: transform.opacity * transition.opacityFactor,
            transform: `translate3d(${transform.x / Math.max(1, projectWidth) * 100}%, ${transform.y / Math.max(1, projectHeight) * 100}%, 0) rotate(${transform.rotation + transition.rotation}deg) scale(${transform.scaleX * transition.scale}, ${transform.scaleY * transition.scale})`,
            transformOrigin: 'center',
            filter: [filter.filter === 'none' ? '' : filter.filter, transition.filter].filter(Boolean).join(' ') || 'none',
            clipPath: transition.clipPath,
          }}
          onFramePresented={reportReady} showControls={false} presented={presented} active={target && current} className="h-full" />
      )}
      {target && !current && (query.isError ? (
        <div role="alert" className="absolute inset-x-3 top-1/2 flex -translate-y-1/2 flex-col items-center gap-3 rounded-md border border-media-divider bg-media/90 p-4 text-center text-sm text-on-media">
          <p>{dataErrorMessage(query.error) ?? t`预演暂时不可用，请重试。`}</p>
          <Button size="sm" variant="secondary" onClick={() => void query.refetch()}><Trans>重试</Trans></Button>
        </div>
      ) : (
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
