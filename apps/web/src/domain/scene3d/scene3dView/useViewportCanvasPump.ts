import {
  useCallback,
  useEffect,
  useLayoutEffect,
  useRef,
  useState,
  type RefObject,
} from 'react';

import type { NativeScene3DApi } from '../nativeScene3d';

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

  // Track viewport size in physical pixels and re-render cleanly on resize.
  useLayoutEffect(() => {
    const el = viewportRef.current;
    if (el === null || !api.available) return;
    const measure = () => {
      const r = el.getBoundingClientRect();
      const dpr = Math.min(window.devicePixelRatio || 1, 1.5);
      const nextW = Math.max(0, Math.round(r.width * dpr));
      const nextH = Math.max(0, Math.round(r.height * dpr));
      if (nextW !== sizeRef.current.width || nextH !== sizeRef.current.height) {
        sizeRef.current = { width: nextW, height: nextH };
        if (nextW >= 2 && nextH >= 2) {
          requestRender();
        }
      }
    };
    measure();
    const ro = typeof ResizeObserver === 'undefined' ? null : new ResizeObserver(() => measure());
    ro?.observe(el);
    window.addEventListener('resize', measure);
    return () => {
      ro?.disconnect();
      window.removeEventListener('resize', measure);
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
