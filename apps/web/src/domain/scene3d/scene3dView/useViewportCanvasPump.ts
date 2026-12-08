import {
  useCallback,
  useEffect,
  useLayoutEffect,
  useRef,
  useState,
  type RefObject,
} from 'react';

import type { NativeScene3DApi } from '../nativeScene3d';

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

function paintFramePacket(canvas: HTMLCanvasElement, buffer: ArrayBuffer): boolean {
  if (buffer.byteLength < 8) return false;
  const header = new Uint32Array(buffer, 0, 2);
  const width = header[0] ?? 0;
  const height = header[1] ?? 0;
  if (width < 2 || height < 2 || buffer.byteLength < 8 + width * height * 4) return false;
  if (canvas.width !== width) canvas.width = width;
  if (canvas.height !== height) canvas.height = height;
  const ctx = canvas.getContext('2d', { alpha: false });
  if (ctx === null) return false;
  const pixels = new Uint8ClampedArray(buffer, 8, width * height * 4);
  ctx.putImageData(new ImageData(pixels, width, height), 0, 0);
  return true;
}

export interface UseViewportCanvasPumpParams {
  readonly api: NativeScene3DApi;
  readonly shouldRender: boolean;
  readonly loadingMap: boolean;
  readonly onFramePresentedRef: RefObject<((tick: number) => void) | undefined>;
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
  onFramePresentedRef,
}: UseViewportCanvasPumpParams): ViewportCanvasPumpHandle {
  const [viewportId] = useState(allocateViewportId);

  const viewportRef = useRef<HTMLDivElement>(null);
  const canvasRef = useRef<HTMLCanvasElement>(null);
  const sizeRef = useRef<{ width: number; height: number }>({ width: 0, height: 0 });
  const pendingPresentedTickRef = useRef<number | null>(null);
  const pumpRef = useRef<{ inFlight: boolean; dirty: boolean; disposed: boolean }>({
    inFlight: false,
    dirty: false,
    disposed: false,
  });

  const shouldRenderRef = useRef(shouldRender);
  const loadingMapRef = useRef(loadingMap);
  useLayoutEffect(() => {
    shouldRenderRef.current = shouldRender;
    loadingMapRef.current = loadingMap;
  });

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

  // Coalesced offscreen frame pump: never stacks overlapping IPC calls and fires onFramePresented
  // ONLY AFTER renderFrame resolves and paintFramePacket draws the canvas.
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
      const tickForFrame = pendingPresentedTickRef.current;
      void api
        .renderFrame(viewportId, dims.width, dims.height)
        .then((packet) => {
          if (pump.disposed || canvasRef.current === null || !(packet instanceof ArrayBuffer)) {
            return;
          }
          const painted = paintFramePacket(canvasRef.current, packet);
          if (painted && tickForFrame !== null) {
            if (pendingPresentedTickRef.current === tickForFrame) {
              pendingPresentedTickRef.current = null;
            }
            onFramePresentedRef.current?.(tickForFrame);
          }
        })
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
  }, [api, viewportId, onFramePresentedRef]);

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

    const onWindowResize = () => measure();
    window.addEventListener('resize', onWindowResize);

    return () => {
      clearPendingResize();
      detachDprListener?.();
      detachDprListener = null;
      ro?.disconnect();
      window.removeEventListener('resize', onWindowResize);
    };
  }, [api.available, shouldRender, requestRender]);

  return {
    viewportId,
    viewportRef,
    canvasRef,
    pendingPresentedTickRef,
    requestRender,
  };
}
