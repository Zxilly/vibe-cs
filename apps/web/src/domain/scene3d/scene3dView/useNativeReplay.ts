import { useEffect, useLayoutEffect, useMemo, useRef, useState, type RefObject } from 'react';

import type {
  NativeReplayPlaybackControl,
  NativeReplaySupplements,
  NativeScene3DApi,
  ReplaySourceRef,
} from '../nativeScene3d';
import type { NativeReplayReadback } from './useViewportCanvasPump';

interface NativeReplayOptions {
  readonly api: NativeScene3DApi;
  readonly viewportId: string;
  readonly source: ReplaySourceRef | null;
  readonly supplements: NativeReplaySupplements;
  readonly mapKey: string | null;
  readonly mapReady: boolean;
  readonly tick: number;
  readonly readTick: (() => number) | null;
  readonly playing: boolean;
  readonly surfaceVisible: boolean;
  readonly rate: number;
  readonly seekRevision: number;
  readonly view: NativeReplayPlaybackControl['view'];
  readonly replayReadbackRef: RefObject<NativeReplayReadback | null>;
  readonly requestRender: () => void;
}

export function useNativeReplay({
  api, viewportId, source, supplements, mapKey, mapReady,
  tick, readTick, playing, surfaceVisible, rate, seekRevision, view,
  replayReadbackRef, requestRender,
}: NativeReplayOptions) {
  const demoId = source?.kind === 'demo' ? source.demoId : null;
  const runId = source?.kind === 'run' ? source.runId : null;
  const request = useMemo(() => ({
    source: demoId !== null ? { kind: 'demo', demoId } as const
      : runId !== null ? { kind: 'run', runId } as const : null,
    supplements,
    mapKey,
  }), [demoId, runId, supplements, mapKey]);
  const [loaded, setLoaded] = useState<{ request: typeof request; error: string | null } | null>(null);
  const [documentVisible, setDocumentVisible] = useState(() => typeof document === 'undefined' || !document.hidden);
  const enabled = mapReady && request.source !== null && api.loadReplay !== undefined;
  const error = enabled && loaded?.request === request ? loaded.error : null;
  const ready = enabled && loaded?.request === request && error === null;
  const anchorRef = useRef({ tick, readTick });
  useLayoutEffect(() => {
    anchorRef.current = { tick, readTick };
  }, [tick, readTick]);

  useLayoutEffect(() => {
    replayReadbackRef.current = null;
    if (request.source !== null) requestRender();
  }, [request, replayReadbackRef, requestRender]);

  useEffect(() => {
    if (!enabled) return;
    const onVisibilityChange = () => setDocumentVisible(!document.hidden);
    document.addEventListener('visibilitychange', onVisibilityChange);
    onVisibilityChange();
    return () => document.removeEventListener('visibilitychange', onVisibilityChange);
  }, [enabled]);

  useEffect(() => {
    if (!enabled || request.source === null || api.loadReplay === undefined) return;
    let cancelled = false;
    void api.loadReplay(viewportId, request.source, request.supplements).then(
      () => { if (!cancelled) setLoaded({ request, error: null }); },
      (err) => { if (!cancelled) setLoaded({ request, error: String(err) }); },
    );
    return () => {
      cancelled = true;
      void api.unloadReplay?.(viewportId).catch(() => undefined);
    };
  }, [api, enabled, request, viewportId]);

  const pausedTick = playing ? null : tick;
  const driving = playing && surfaceVisible && documentVisible;
  useEffect(() => {
    if (!ready || api.setReplayControl === undefined) return;
    const clock = anchorRef.current;
    const controlTick = pausedTick ?? clock.readTick?.() ?? clock.tick;
    if (replayReadbackRef.current !== null) replayReadbackRef.current = { tick: null };
    let cancelled = false;
    void api.setReplayControl(viewportId, {
      tick: controlTick,
      playing: driving,
      rate,
      seekRevision,
      view,
    }).then(
      () => {
        if (cancelled) return;
        replayReadbackRef.current = { tick: controlTick };
        requestRender();
      },
      (err) => {
        if (cancelled) return;
        replayReadbackRef.current = null;
        requestRender();
        setLoaded({ request, error: String(err) });
      },
    );
    return () => { cancelled = true; };
  }, [api, viewportId, ready, request, pausedTick, driving, rate, seekRevision, view, replayReadbackRef, requestRender]);

  return { error, ready };
}
