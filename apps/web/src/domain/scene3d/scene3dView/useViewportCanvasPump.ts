import {
  useCallback,
  useLayoutEffect,
  useRef,
  useState,
  type RefObject,
} from 'react';

import type { NativeScene3DApi, NativeSceneFrameSnapshot } from '../nativeScene3d';
import { blitFramePacketToCanvas } from './glCanvasBlit';
import { measureNativeSurfaceRect, sameSurfaceSyncKey } from './nativeSurfaceSync';

/** Maximum single-axis physical pixel extent (matches Rust `MAX_VIEWPORT_EXTENT`). */
export const MAX_VIEWPORT_EXTENT = 4096;
/** Maximum total physical pixel budget (exact 4K 16:9, matches Rust `MAX_VIEWPORT_PIXELS`). */
export const MAX_VIEWPORT_PIXELS = 3840 * 2160;
/** Trailing debounce window when resizing an active viewport to avoid GPU/upscaler thrash. */
export const RESIZE_DEBOUNCE_MS = 80;

export interface DevicePixelBoxSize {
  readonly inlineSize: number;
  readonly blockSize: number;
}

/**
 * Computes physical render dimensions for a viewport from its CSS rect, device pixel ratio,
 * and optional `ResizeObserverEntry.devicePixelContentBoxSize`, uniformly clamping to 4K
 * (`MAX_VIEWPORT_EXTENT` / `MAX_VIEWPORT_PIXELS`) while preserving exact aspect ratio.
 */
export function computeAdaptiveViewportDims(
  cssWidth: number,
  cssHeight: number,
  devicePixelRatio: number,
  devicePixelBox?: DevicePixelBoxSize,
): { width: number; height: number } {
  const dpr = Number.isFinite(devicePixelRatio) && devicePixelRatio > 0 ? devicePixelRatio : 1;
  const hasDeviceBox =
    devicePixelBox !== undefined &&
    Number.isFinite(devicePixelBox.inlineSize) &&
    Number.isFinite(devicePixelBox.blockSize);
  const rawW = hasDeviceBox
    ? Math.round(Math.max(0, devicePixelBox.inlineSize))
    : Math.round(Math.max(0, cssWidth) * dpr);
  const rawH = hasDeviceBox
    ? Math.round(Math.max(0, devicePixelBox.blockSize))
    : Math.round(Math.max(0, cssHeight) * dpr);

  if (rawW < 2 || rawH < 2) {
    return { width: 0, height: 0 };
  }

  const extentScale = MAX_VIEWPORT_EXTENT / Math.max(rawW, rawH);
  const pixelScale = Math.sqrt(MAX_VIEWPORT_PIXELS / (rawW * rawH));
  const scale = Math.min(1, extentScale, pixelScale);
  if (scale >= 1) {
    return { width: rawW, height: rawH };
  }
  return {
    width: Math.min(MAX_VIEWPORT_EXTENT, Math.max(2, Math.round(rawW * scale))),
    height: Math.min(MAX_VIEWPORT_EXTENT, Math.max(2, Math.round(rawH * scale))),
  };
}

function allocateViewportId(): string {
  // Native surface teardown for the previous document can still be in flight.
  return `vp-${globalThis.crypto.randomUUID()}`;
}

export interface PendingRenderSnapshot {
  readonly tick: number;
  readonly snapshot: NativeSceneFrameSnapshot;
}

export interface NativeReplayReadback {
  readonly tick: number | null;
}

export interface UseViewportCanvasPumpParams {
  readonly api: NativeScene3DApi;
  readonly shouldRender: boolean;
  readonly loadingMap: boolean;
  readonly surfaceVisible?: boolean;
  readonly onFramePresentedRef: RefObject<((tick: number) => void) | undefined>;
  readonly takePendingSnapshotRef?: RefObject<(() => PendingRenderSnapshot | null) | undefined>;
  readonly nativeReplay?: boolean;
  readonly replayReadbackRef?: RefObject<NativeReplayReadback | null>;
}

export interface ViewportCanvasPumpHandle {
  readonly registration: RefObject<Promise<string | null> | null>;
  readonly viewportId: string;
  readonly viewportRef: RefObject<HTMLDivElement | null>;
  readonly canvasRef: RefObject<HTMLCanvasElement | null>;
  readonly requestRender: () => void;
}

export function useViewportCanvasPump({
  api,
  shouldRender,
  loadingMap,
  surfaceVisible = true,
  onFramePresentedRef,
  takePendingSnapshotRef,
  nativeReplay = false,
  replayReadbackRef,
}: UseViewportCanvasPumpParams): ViewportCanvasPumpHandle {
  const [viewportId] = useState(allocateViewportId);
  const registration = useRef<Promise<string | null> | null>(null);

  const viewportRef = useRef<HTMLDivElement>(null);
  const canvasRef = useRef<HTMLCanvasElement>(null);
  const sizeRef = useRef<{ width: number; height: number }>({ width: 0, height: 0 });
  const surfaceReadyRef = useRef<boolean>(false);
  const surfaceAttachingRef = useRef(false);
  const nativeReplayRef = useRef(nativeReplay);
  const lastSurfaceKeyRef = useRef<string>('');
  const surfaceRevisionRef = useRef(0);
  const pumpRef = useRef<{
    inFlight: boolean;
    dirty: boolean;
    disposed: boolean;
    generation: number;
    retry: PendingRenderSnapshot | null;
  }>({
    inFlight: false,
    dirty: false,
    disposed: false,
    generation: 0,
    retry: null,
  });

  const shouldRenderRef = useRef(shouldRender);
  const loadingMapRef = useRef(loadingMap);
  const surfaceVisibleRef = useRef(surfaceVisible);
  const requestRenderRef = useRef<() => void>(() => {});
  useLayoutEffect(() => {
    shouldRenderRef.current = shouldRender;
    loadingMapRef.current = loadingMap;
    surfaceVisibleRef.current = surfaceVisible;
    nativeReplayRef.current = nativeReplay;
  });

  const syncNativeSurface = useCallback((force = false) => {
    const syncFn = api.syncSurface;
    if (!api.available || syncFn === undefined || (!nativeReplayRef.current && api.presentFrame === undefined)) {
      surfaceReadyRef.current = false;
      return;
    }
    const el = viewportRef.current;
    const dims = sizeRef.current;
    const wantVisible =
      surfaceVisibleRef.current &&
      shouldRenderRef.current &&
      !loadingMapRef.current &&
      (!nativeReplayRef.current || (!document.hidden && replayReadbackRef?.current != null)) &&
      el !== null &&
      dims.width >= 2 &&
      dims.height >= 2;
    const rect = wantVisible && el !== null ? measureNativeSurfaceRect(el, dims.width, dims.height) : null;
    const key = sameSurfaceSyncKey(wantVisible, rect);
    if (!force && key === lastSurfaceKeyRef.current) {
      return;
    }
    lastSurfaceKeyRef.current = key;
    const revision = ++surfaceRevisionRef.current;
    if (!wantVisible || rect === null) {
      surfaceReadyRef.current = false;
      surfaceAttachingRef.current = false;
      void syncFn(viewportId, 0, 0, 0, 0, false, []).catch(() => undefined);
      return;
    }
    surfaceAttachingRef.current = !surfaceReadyRef.current;
    void syncFn(viewportId, rect.x, rect.y, rect.width, rect.height, true, rect.occluders)
      .then((ready) => {
        if (pumpRef.current.disposed || surfaceRevisionRef.current !== revision) return;
        const wasReady = surfaceReadyRef.current;
        surfaceReadyRef.current = ready;
        surfaceAttachingRef.current = false;
        if (nativeReplayRef.current || (ready && !wasReady)) {
          requestRenderRef.current();
        }
      })
      .catch((err) => {
        if (pumpRef.current.disposed || surfaceRevisionRef.current !== revision) return;
        surfaceReadyRef.current = false;
        surfaceAttachingRef.current = false;
        if (nativeReplayRef.current) requestRenderRef.current();
        if (typeof console !== 'undefined' && typeof console.warn === 'function') {
          console.warn('[scene3d] native swapchain surface sync failed; falling back to canvas readback:', err);
        }
      });
  }, [api, viewportId, replayReadbackRef]);

  // Register and dispose this viewport session independently without unloading the shared GPU map.
  useLayoutEffect(() => {
    const pump = pumpRef.current;
    pump.disposed = false;
    if (api.available) {
      const generation = pump.generation;
      registration.current = api.createViewport(viewportId, () => {
        if (!pump.disposed && pump.generation === generation) requestRenderRef.current();
      }).then(() => null, (error: unknown) => String(error));
    }
    return () => {
      registration.current = null;
      pump.disposed = true;
      pump.generation += 1;
      pump.inFlight = false;
      pump.dirty = false;
      pump.retry = null;
      surfaceRevisionRef.current += 1;
      surfaceReadyRef.current = false;
      surfaceAttachingRef.current = false;
      if (api.available) {
        // A synchronous React effect remount retains this viewport. Detaching its
        // surface asynchronously would otherwise destroy the newly loaded replay.
        queueMicrotask(() => {
          if (pump.disposed) void api.destroyViewport(viewportId);
        });
      }
    };
  }, [api, viewportId]);

  // Drain one IPC request at a time. A dirty bit stands for all requests during a flight.
  const drainRender = useCallback(async () => {
    const pump = pumpRef.current;
    const generation = pump.generation;
    pump.inFlight = true;
    try {
      while (pump.dirty && generation === pump.generation) {
        pump.dirty = false;
        const { width, height } = sizeRef.current;
        if (!shouldRenderRef.current || loadingMapRef.current || width < 2 || height < 2) break;
        if (nativeReplayRef.current) {
          // Attached replay surfaces are always driven by Rust. A hidden prewarm slot can
          // still read one already-evaluated frame to complete a Program Monitor handoff.
          const readback = replayReadbackRef?.current;
          if (document.hidden || surfaceReadyRef.current || surfaceAttachingRef.current || readback?.tick == null) break;
          try {
            const packet = await api.renderFrame(viewportId, width, height);
            const canvas = canvasRef.current;
            if (generation === pump.generation && replayReadbackRef?.current === readback
              && canvas !== null && blitFramePacketToCanvas(canvas, packet)) {
              onFramePresentedRef.current?.(readback.tick);
            }
          } catch {
            // A subsequent control change or resize can request a new readback.
          }
          continue;
        }
        const pending = takePendingSnapshotRef?.current?.() ?? pump.retry;
        pump.retry = pending;
        const present = api.presentFrame;
        let painted = false;
        if (surfaceReadyRef.current && present !== undefined) {
          try {
            if (pending === null) await present(viewportId, width, height);
            else await present(viewportId, width, height, pending.snapshot);
            painted = true;
          } catch (err) {
            if (generation !== pump.generation) break;
            surfaceReadyRef.current = false;
            surfaceRevisionRef.current += 1;
            lastSurfaceKeyRef.current = 'hidden';
            void api.syncSurface?.(viewportId, 0, 0, 0, 0, false, []).catch(() => undefined);
            console.warn('[scene3d] native swapchain present failed; falling back to canvas readback:', err);
            // Retry this snapshot on the canvas unless a newer tick is pending.
            pump.dirty = true;
            continue;
          }
        } else {
          try {
            const packet = pending === null
              ? await api.renderFrame(viewportId, width, height)
              : await api.renderFrame(viewportId, width, height, pending.snapshot);
            if (generation !== pump.generation) break;
            const canvas = canvasRef.current;
            painted = canvas !== null && packet instanceof ArrayBuffer && blitFramePacketToCanvas(canvas, packet);
          } catch {
            // Retain the latest snapshot for the next render request.
          }
        }
        if (generation !== pump.generation) break;
        if (painted) {
          pump.retry = null;
          if (pending !== null) onFramePresentedRef.current?.(pending.tick);
        }
      }
    } finally {
      if (generation === pump.generation) pump.inFlight = false;
    }
  }, [api, viewportId, replayReadbackRef, onFramePresentedRef, takePendingSnapshotRef]);

  const requestRender = useCallback(() => {
    const pump = pumpRef.current;
    if (nativeReplayRef.current && !pump.disposed) syncNativeSurface();
    if (!api.available || pump.disposed || !shouldRenderRef.current || loadingMapRef.current) return;
    pump.dirty = true;
    if (!pump.inFlight) void drainRender().catch(() => undefined);
  }, [api.available, drainRender, syncNativeSurface]);

  useLayoutEffect(() => {
    requestRenderRef.current = requestRender;
  }, [requestRender]);

  // Track viewport size in true physical pixels (including cross-monitor DPI changes) and
  // debounce live resize drags so GPU targets and temporal upscalers do not thrash per pixel.
  useLayoutEffect(() => {
    const el = viewportRef.current;
    if (el === null || !api.available) return;

    let resizeTimer: number | null = null;
    let pendingSize: { width: number; height: number } | null = null;
    let detachDprListener: (() => void) | null = null;

    const clearPendingResize = () => {
      if (resizeTimer !== null) {
        window.clearTimeout(resizeTimer);
        resizeTimer = null;
      }
      pendingSize = null;
    };

    const commitSize = (nextW: number, nextH: number) => {
      sizeRef.current = { width: nextW, height: nextH };
      syncNativeSurface();
      if (nextW >= 2 && nextH >= 2) {
        requestRender();
      }
    };

    const measure = (entry?: ResizeObserverEntry, immediate = false) => {
      const r = el.getBoundingClientRect();
      const deviceBox = entry?.devicePixelContentBoxSize?.[0];
      const { width: nextW, height: nextH } = computeAdaptiveViewportDims(
        r.width,
        r.height,
        window.devicePixelRatio || 1,
        deviceBox,
      );

      if (nextW < 2 || nextH < 2) {
        clearPendingResize();
        sizeRef.current = { width: 0, height: 0 };
        syncNativeSurface();
        return;
      }

      const prev = sizeRef.current;
      if (nextW === prev.width && nextH === prev.height) {
        clearPendingResize();
        return;
      }

      if (immediate || prev.width < 2 || prev.height < 2) {
        clearPendingResize();
        commitSize(nextW, nextH);
        return;
      }

      if (pendingSize !== null && pendingSize.width === nextW && pendingSize.height === nextH) {
        return;
      }
      pendingSize = { width: nextW, height: nextH };
      if (resizeTimer !== null) {
        window.clearTimeout(resizeTimer);
      }
      resizeTimer = window.setTimeout(() => {
        resizeTimer = null;
        const committed = pendingSize;
        pendingSize = null;
        if (committed !== null) {
          commitSize(committed.width, committed.height);
        }
      }, RESIZE_DEBOUNCE_MS);
    };

    const attachDprListener = () => {
      detachDprListener?.();
      detachDprListener = null;
      if (typeof window.matchMedia !== 'function') return;
      const dpr = window.devicePixelRatio || 1;
      const mql = window.matchMedia(`(resolution: ${dpr}dppx)`);
      if (!mql) return;
      const onDprChange = () => {
        attachDprListener();
        measure();
      };
      if (typeof mql.addEventListener === 'function') {
        mql.addEventListener('change', onDprChange, { once: true });
        detachDprListener = () => mql.removeEventListener('change', onDprChange);
      } else if (typeof mql.addListener === 'function') {
        mql.addListener(onDprChange);
        detachDprListener = () => mql.removeListener(onDprChange);
      }
    };

    measure(undefined, true);
    attachDprListener();

    const ro =
      typeof ResizeObserver === 'undefined'
        ? null
        : new ResizeObserver((entries) => {
            measure(entries[entries.length - 1]);
          });
    if (ro !== null) {
      try {
        ro.observe(el, { box: 'device-pixel-content-box' });
      } catch {
        ro.observe(el);
      }
    }

    let surfaceSyncRaf: number | null = null;
    const scheduleSurfaceSync = () => {
      if (surfaceSyncRaf !== null) return;
      surfaceSyncRaf = window.requestAnimationFrame(() => {
        surfaceSyncRaf = null;
        syncNativeSurface();
      });
    };

    const onWindowResize = () => {
      measure();
      scheduleSurfaceSync();
    };
    const onScrollOrLayout = () => scheduleSurfaceSync();
    window.addEventListener('resize', onWindowResize);
    window.addEventListener('scroll', onScrollOrLayout, true);
    document.addEventListener('visibilitychange', onScrollOrLayout);
    const mo =
      api.syncSurface !== undefined && typeof MutationObserver !== 'undefined' && typeof document !== 'undefined'
        ? new MutationObserver((records) => {
            for (const rec of records) {
              if (rec.type === 'childList') {
                if (rec.addedNodes.length > 0 || rec.removedNodes.length > 0) {
                  scheduleSurfaceSync();
                  return;
                }
              } else if (
                rec.target instanceof HTMLElement &&
                rec.target.matches(
                  '[data-radix-popper-content-wrapper], [role="dialog"], [role="alertdialog"], [role="menu"], [role="listbox"], [role="tooltip"]',
                )
              ) {
                scheduleSurfaceSync();
                return;
              }
            }
          })
        : null;
    if (mo !== null && document.body !== null) {
      mo.observe(document.body, {
        childList: true,
        subtree: true,
        attributes: true,
        attributeFilter: ['data-state', 'hidden', 'aria-hidden'],
      });
    }
    syncNativeSurface(true);

    return () => {
      clearPendingResize();
      if (surfaceSyncRaf !== null) {
        window.cancelAnimationFrame(surfaceSyncRaf);
        surfaceSyncRaf = null;
      }
      detachDprListener?.();
      detachDprListener = null;
      ro?.disconnect();
      mo?.disconnect();
      window.removeEventListener('resize', onWindowResize);
      window.removeEventListener('scroll', onScrollOrLayout, true);
      document.removeEventListener('visibilitychange', onScrollOrLayout);
    };
  }, [api.available, api.syncSurface, shouldRender, loadingMap, nativeReplay, surfaceVisible, requestRender, syncNativeSurface]);

  return {
    viewportId,
    registration,
    viewportRef,
    canvasRef,
    requestRender,
  };
}
