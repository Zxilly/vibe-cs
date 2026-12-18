import { useEffect, useLayoutEffect, useMemo, useRef, useState, type RefObject } from 'react';

import type {
  NativeReplayPlaybackControl,
  NativeReplaySupplements,
  NativeScene3DApi,
  ReplaySourceRef,
} from '../nativeScene3d';
import type { FreeCameraKey } from '../freeCamera';
import type { NativeReplayReadback } from './useViewportCanvasPump';

interface NativeReplayOptions {
  readonly api: NativeScene3DApi;
  readonly viewportId: string;
  readonly source: ReplaySourceRef | null;
  readonly supplements: NativeReplaySupplements;
  readonly mapKey: string | null;
  readonly mapReady: boolean;
  readonly registration: RefObject<Promise<string | null> | null>;
  readonly tick: number;
  readonly readTick: (() => number) | null;
  readonly playing: boolean;
  readonly surfaceVisible: boolean;
  readonly rate: number;
  readonly seekRevision: number;
  readonly view: NativeReplayPlaybackControl['view'];
  readonly replayReadbackRef: RefObject<NativeReplayReadback | null>;
  readonly requestRender: () => void;
  readonly onObserverPose: ((pose: FreeCameraKey | null) => void) | undefined;
}

export function useNativeReplay({
  api, viewportId, source, supplements, mapKey, mapReady, registration,
  tick, readTick, playing, surfaceVisible, rate, seekRevision, view,
  replayReadbackRef, requestRender, onObserverPose,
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
  const enabled = request.source !== null && api.loadReplay !== undefined;
  const error = enabled && loaded?.request === request ? loaded.error : null;
  const ready = mapReady && enabled && loaded?.request === request && error === null;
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
    const source = request.source;
    const load = api.loadReplay;
    if (!enabled || source === null || load === undefined) return;
    // The renderer can decode a replay while the map is being prepared.
    // It must already own the viewport, and controls must wait for both.
    let cancelled = false;
    let started = false;
    void (async () => {
      try {
        const failure = await registration.current;
        if (cancelled) return;
        if (failure !== null) throw new Error(failure);
        started = true;
        await load(viewportId, source, request.supplements);
        if (!cancelled) setLoaded({ request, error: null });
      } catch (err) {
        if (!cancelled) setLoaded({ request, error: String(err) });
      }
    })();
    return () => {
      cancelled = true;
      if (started) void api.unloadReplay?.(viewportId).catch(() => undefined);
    };
  }, [api, enabled, request, viewportId, registration]);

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
      (observer) => {
        if (cancelled) return;
        onObserverPose?.(observer);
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
  }, [api, viewportId, ready, request, pausedTick, driving, rate, seekRevision, view, replayReadbackRef, requestRender, onObserverPose]);

  return { error, ready };
}
