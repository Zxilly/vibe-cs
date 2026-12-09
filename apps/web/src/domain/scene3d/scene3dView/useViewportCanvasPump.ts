import {
  useCallback,
  useEffect,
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

let nextViewportSeq = 0;

function allocateViewportId(): string {
  nextViewportSeq += 1;
  return `vp-${nextViewportSeq}`;
}

export interface PendingRenderSnapshot {
  readonly tick: number;
  readonly snapshot: NativeSceneFrameSnapshot;
}

export interface UseViewportCanvasPumpParams {
  readonly api: NativeScene3DApi;
  readonly shouldRender: boolean;
  readonly loadingMap: boolean;
  readonly surfaceVisible?: boolean;
  readonly onFramePresentedRef: RefObject<((tick: number) => void) | undefined>;
  readonly takePendingSnapshotRef?: RefObject<(() => PendingRenderSnapshot | null) | undefined>;
}

export interface ViewportCanvasPumpHandle {
  readonly viewportId: string;
  readonly viewportRef: RefObject<HTMLDivElement | null>;
  readonly canvasRef: RefObject<HTMLCanvasElement | null>;
  readonly pendingPresentedTickRef: RefObject<number | null>;
  readonly requestRender: () => void;
}

export function useViewportCanvasPump({
  api,
  shouldRender,
  loadingMap,
  surfaceVisible = true,
  onFramePresentedRef,
  takePendingSnapshotRef,
}: UseViewportCanvasPumpParams): ViewportCanvasPumpHandle {
  const [viewportId] = useState(allocateViewportId);

  const viewportRef = useRef<HTMLDivElement>(null);
  const canvasRef = useRef<HTMLCanvasElement>(null);
  const sizeRef = useRef<{ width: number; height: number }>({ width: 0, height: 0 });
  const surfaceReadyRef = useRef<boolean>(false);
  const lastSurfaceKeyRef = useRef<string>('');
  const pendingPresentedTickRef = useRef<number | null>(null);
  const pumpRef = useRef<{ inFlight: boolean; dirty: boolean; disposed: boolean }>({
    inFlight: false,
    dirty: false,
    disposed: false,
  });

  const shouldRenderRef = useRef(shouldRender);
  const loadingMapRef = useRef(loadingMap);
  const surfaceVisibleRef = useRef(surfaceVisible);
  const requestRenderRef = useRef<() => void>(() => {});
  useLayoutEffect(() => {
    shouldRenderRef.current = shouldRender;
    loadingMapRef.current = loadingMap;
    surfaceVisibleRef.current = surfaceVisible;
  });

  const syncNativeSurface = useCallback((force = false) => {
    const syncFn = api.syncSurface;
    if (!api.available || syncFn === undefined || api.presentFrame === undefined) {
      surfaceReadyRef.current = false;
      return;
    }
    const el = viewportRef.current;
    const dims = sizeRef.current;
    const wantVisible =
      surfaceVisibleRef.current &&
      shouldRenderRef.current &&
      !loadingMapRef.current &&
      el !== null &&
      dims.width >= 2 &&
      dims.height >= 2;
    const rect = wantVisible && el !== null ? measureNativeSurfaceRect(el, dims.width, dims.height) : null;
    const key = sameSurfaceSyncKey(wantVisible, rect);
    if (!force && key === lastSurfaceKeyRef.current) {
      return;
    }
    lastSurfaceKeyRef.current = key;
    if (!wantVisible || rect === null) {
      surfaceReadyRef.current = false;
      void syncFn(viewportId, 0, 0, 0, 0, false, []).catch(() => undefined);
      return;
    }
    void syncFn(viewportId, rect.x, rect.y, rect.width, rect.height, true, rect.occluders)
      .then((ready) => {
        if (pumpRef.current.disposed) return;
        const wasReady = surfaceReadyRef.current;
        surfaceReadyRef.current = ready;
        if (ready && !wasReady) {
          requestRenderRef.current();
        }
      })
      .catch((err) => {
        surfaceReadyRef.current = false;
        if (typeof console !== 'undefined' && typeof console.warn === 'function') {
          console.warn('[scene3d] native swapchain surface sync failed; falling back to canvas readback:', err);
        }
      });
  }, [api, viewportId]);

  // Register and dispose this viewport session independently without unloading the shared GPU map.
  useEffect(() => {
    const pump = pumpRef.current;
    pump.disposed = false;
    if (api.available) {
      void api.createViewport(viewportId);
    }
    return () => {
      pump.disposed = true;
      pump.dirty = false;
      if (api.available) {
        void api.destroyViewport(viewportId);
      }
    };
  }, [api, viewportId]);

  // Coalesced frame pump: never stacks overlapping IPC calls. Native presents resolve as soon as
  // the render thread's latest-request present mailbox accepts them (no GPU/present wait); the
  // canvas fallback fires onFramePresented only after renderFrame resolves and the packet paints.
  const requestRender = useCallback(() => {
    if (!api.available || !shouldRenderRef.current || loadingMapRef.current) return;
    const pump = pumpRef.current;
    if (pump.disposed) return;
    if (pump.inFlight) {
      pump.dirty = true;
      return;
    }
    const { width, height } = sizeRef.current;
    if (width < 2 || height < 2) return;
    pump.inFlight = true;
    pump.dirty = false;

    const drain = () => {
      const dims = sizeRef.current;
      if (pump.disposed || !shouldRenderRef.current || loadingMapRef.current || dims.width < 2 || dims.height < 2) {
        pump.inFlight = false;
        pump.dirty = false;
        return;
      }
      const pending = takePendingSnapshotRef?.current?.() ?? null;
      const tickForFrame = pending !== null ? pending.tick : pendingPresentedTickRef.current;
      const finishPresent = () => {
        if (tickForFrame !== null) {
          if (pendingPresentedTickRef.current === tickForFrame) {
            pendingPresentedTickRef.current = null;
          }
          onFramePresentedRef.current?.(tickForFrame);
        }
      };

      const presentFn = api.presentFrame;
      const useNativeSwapchain = surfaceReadyRef.current && presentFn !== undefined;
      const framePromise: Promise<void> = useNativeSwapchain
        ? (pending !== null
            ? presentFn(viewportId, dims.width, dims.height, pending.snapshot)
            : presentFn(viewportId, dims.width, dims.height)
          ).then(
            () => {
              if (!pump.disposed) finishPresent();
            },
            (err) => {
              surfaceReadyRef.current = false;
              lastSurfaceKeyRef.current = 'hidden';
              void api.syncSurface?.(viewportId, 0, 0, 0, 0, false, []).catch(() => undefined);
              if (typeof console !== 'undefined' && typeof console.warn === 'function') {
                console.warn('[scene3d] native swapchain present failed; falling back to canvas readback:', err);
              }
              if (!pump.disposed) {
                pump.dirty = true;
              }
            },
          )
        : (pending !== null
            ? api.renderFrame(viewportId, dims.width, dims.height, pending.snapshot)
            : api.renderFrame(viewportId, dims.width, dims.height)
          ).then((packet) => {
            if (pump.disposed || canvasRef.current === null || !(packet instanceof ArrayBuffer)) {
              return;
            }
            const painted = blitFramePacketToCanvas(canvasRef.current, packet);
            if (painted) {
              finishPresent();
            }
          });

      void framePromise
        .catch(() => {
          // Renderer temporarily unavailable (e.g. shutting down).
        })
        .finally(() => {
          if (pump.dirty && !pump.disposed && shouldRenderRef.current) {
            pump.dirty = false;
            drain();
          } else {
            pump.inFlight = false;
          }
        });
    };

    drain();
  }, [api, viewportId, onFramePresentedRef, takePendingSnapshotRef]);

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
    };
  }, [api.available, api.syncSurface, shouldRender, loadingMap, surfaceVisible, requestRender, syncNativeSurface]);

  return {
    viewportId,
    viewportRef,
    canvasRef,
    pendingPresentedTickRef,
    requestRender,
  };
}
