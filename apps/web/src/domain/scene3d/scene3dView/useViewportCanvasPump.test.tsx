import { act, render } from '@testing-library/react';
import { useRef } from 'react';
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';

import { makeMockApi, setupScene3DCanvasMocks } from './test/scene3dTestHarness';
import {
  computeAdaptiveViewportDims,
  MAX_VIEWPORT_EXTENT,
  MAX_VIEWPORT_PIXELS,
  RESIZE_DEBOUNCE_MS,
  useViewportCanvasPump,
} from './useViewportCanvasPump';

setupScene3DCanvasMocks();

interface PumpHarnessProps {
  readonly api: ReturnType<typeof makeMockApi>;
}

function PumpHarness({ api }: PumpHarnessProps) {
  const onFramePresentedRef = useRef<((tick: number) => void) | undefined>(undefined);
  const { viewportRef, canvasRef } = useViewportCanvasPump({
    api,
    shouldRender: true,
    loadingMap: false,
    onFramePresentedRef,
  });

  return (
    <div ref={viewportRef}>
      <canvas ref={canvasRef} />
    </div>
  );
}

describe('computeAdaptiveViewportDims', () => {
  it('uses full devicePixelRatio up to 4K and preserves ultrawide and portrait dimensions', () => {
    expect(computeAdaptiveViewportDims(1280, 720, 2)).toEqual({ width: 2560, height: 1440 });
    expect(computeAdaptiveViewportDims(1920, 1080, 2)).toEqual({ width: 3840, height: 2160 });
    expect(computeAdaptiveViewportDims(3440, 1440, 1)).toEqual({ width: 3440, height: 1440 });
    expect(computeAdaptiveViewportDims(2160, 3840, 1)).toEqual({ width: 2160, height: 3840 });
    expect(computeAdaptiveViewportDims(0, 600, 2)).toEqual({ width: 0, height: 0 });
    expect(computeAdaptiveViewportDims(1, 1, 1)).toEqual({ width: 0, height: 0 });
  });

  it('uniformly clamps 5K and super-ultrawide viewports without distorting aspect ratio', () => {
    expect(computeAdaptiveViewportDims(2560, 1440, 2)).toEqual({ width: 3840, height: 2160 });
    expect(computeAdaptiveViewportDims(5120, 1440, 1)).toEqual({ width: 4096, height: 1152 });

    const sixK = computeAdaptiveViewportDims(3008, 1692, 2);
    expect(sixK.width).toBeLessThanOrEqual(MAX_VIEWPORT_EXTENT);
    expect(sixK.height).toBeLessThanOrEqual(MAX_VIEWPORT_EXTENT);
    expect(sixK.width * sixK.height).toBeLessThanOrEqual(
      MAX_VIEWPORT_PIXELS + sixK.width + sixK.height,
    );
    expect(Math.abs(sixK.width / sixK.height - 16 / 9)).toBeLessThan(0.01);
  });

  it('prefers exact devicePixelContentBoxSize over rounded CSS * dpr', () => {
    expect(
      computeAdaptiveViewportDims(800.4, 600.4, 1.5, { inlineSize: 1200, blockSize: 901 }),
    ).toEqual({ width: 1200, height: 901 });
  });
});

describe('useViewportCanvasPump adaptive sizing and debounce', () => {
  const originalDpr = Object.getOwnPropertyDescriptor(window, 'devicePixelRatio');
  const originalMatchMedia = window.matchMedia;
  const originalResizeObserver = globalThis.ResizeObserver;

  let currentRect = { width: 800, height: 600 };
  let roCallback: ResizeObserverCallback | null = null;
  let observeOptions: ResizeObserverOptions | undefined;
  let mqlListeners = new Map<string, Set<() => void>>();

  beforeEach(() => {
    vi.useFakeTimers();
    currentRect = { width: 800, height: 600 };
    roCallback = null;
    observeOptions = undefined;
    mqlListeners = new Map();

    Object.defineProperty(window, 'devicePixelRatio', {
      configurable: true,
      writable: true,
      value: 2,
    });

    vi.spyOn(HTMLElement.prototype, 'getBoundingClientRect').mockImplementation(() => ({
      x: 0,
      y: 0,
      left: 0,
      top: 0,
      right: currentRect.width,
      bottom: currentRect.height,
      width: currentRect.width,
      height: currentRect.height,
      toJSON: () => ({}),
    }));

    globalThis.ResizeObserver = class MockResizeObserver {
      constructor(cb: ResizeObserverCallback) {
        roCallback = cb;
      }
      observe(_target: Element, options?: ResizeObserverOptions) {
        observeOptions = options;
      }
      unobserve() {}
      disconnect() {}
    };

    window.matchMedia = vi.fn((query: string) => {
      const set = mqlListeners.get(query) ?? new Set<() => void>();
      mqlListeners.set(query, set);
      return {
        matches: true,
        media: query,
        onchange: null,
        addEventListener: (_event: string, listener: () => void) => {
          set.add(listener);
        },
        removeEventListener: (_event: string, listener: () => void) => {
          set.delete(listener);
        },
        addListener: (listener: () => void) => {
          set.add(listener);
        },
        removeListener: (listener: () => void) => {
          set.delete(listener);
        },
        dispatchEvent: () => true,
      } as unknown as MediaQueryList;
    });
  });

  afterEach(() => {
    vi.useRealTimers();
    if (originalDpr) {
      Object.defineProperty(window, 'devicePixelRatio', originalDpr);
    }
    window.matchMedia = originalMatchMedia;
    globalThis.ResizeObserver = originalResizeObserver;
  });

  it('renders immediately on initial mount at full 2x DPI and debounces rapid resize bursts', async () => {
    const api = makeMockApi();
    render(<PumpHarness api={api} />);

    expect(observeOptions).toEqual({ box: 'device-pixel-content-box' });
    expect(api.renderFrame).toHaveBeenCalledTimes(1);
    expect(api.renderFrame).toHaveBeenLastCalledWith(expect.any(String), 1600, 1200);

    // Flush the initial resolved renderFrame promise so the pump is idle.
    await act(async () => {
      await Promise.resolve();
    });

    // Simulate rapid dragging across multiple sizes.
    act(() => {
      currentRect = { width: 900, height: 650 };
      roCallback?.(
        [
          {
            devicePixelContentBoxSize: [{ inlineSize: 1800, blockSize: 1300 }],
          } as unknown as ResizeObserverEntry,
        ],
        {} as ResizeObserver,
      );
      vi.advanceTimersByTime(RESIZE_DEBOUNCE_MS / 2);

      currentRect = { width: 1100, height: 700 };
      roCallback?.(
        [
          {
            devicePixelContentBoxSize: [{ inlineSize: 2201, blockSize: 1401 }],
          } as unknown as ResizeObserverEntry,
        ],
        {} as ResizeObserver,
      );
    });

    // Still inside debounce window: no intermediate GPU reallocation yet.
    expect(api.renderFrame).toHaveBeenCalledTimes(1);

    await act(async () => {
      vi.advanceTimersByTime(RESIZE_DEBOUNCE_MS);
      await Promise.resolve();
    });

    expect(api.renderFrame).toHaveBeenCalledTimes(2);
    expect(api.renderFrame).toHaveBeenLastCalledWith(expect.any(String), 2201, 1401);
  });

  it('re-renders at the new physical resolution when moved across monitors with different DPI', async () => {
    const api = makeMockApi();
    render(<PumpHarness api={api} />);

    expect(api.renderFrame).toHaveBeenCalledTimes(1);
    expect(api.renderFrame).toHaveBeenLastCalledWith(expect.any(String), 1600, 1200);

    await act(async () => {
      await Promise.resolve();
    });

    const initialListeners = mqlListeners.get('(resolution: 2dppx)');
    expect(initialListeners?.size).toBe(1);

    // Move window to a 1.25x monitor.
    act(() => {
      Object.defineProperty(window, 'devicePixelRatio', {
        configurable: true,
        writable: true,
        value: 1.25,
      });
      const listeners = Array.from(initialListeners ?? []);
      for (const listener of listeners) {
        listener();
      }
    });

    expect(mqlListeners.get('(resolution: 1.25dppx)')?.size).toBe(1);

    await act(async () => {
      vi.advanceTimersByTime(RESIZE_DEBOUNCE_MS);
      await Promise.resolve();
    });

    expect(api.renderFrame).toHaveBeenCalledTimes(2);
    expect(api.renderFrame).toHaveBeenLastCalledWith(expect.any(String), 1000, 750);
  });

  it('hides the native child HWND and falls back to canvas readback if presentFrame rejects', async () => {
    const warnSpy = vi.spyOn(console, 'warn').mockImplementation(() => undefined);
    const syncSurface = vi.fn().mockResolvedValue(true);
    const presentFrame = vi.fn().mockRejectedValue(new Error('swapchain lost'));
    const api = {
      ...makeMockApi(),
      syncSurface,
      presentFrame,
    };

    render(<PumpHarness api={api} />);

    await act(async () => {
      await Promise.resolve();
      await Promise.resolve();
      await Promise.resolve();
      await Promise.resolve();
    });

    expect(presentFrame).toHaveBeenCalledTimes(1);
    expect(syncSurface).toHaveBeenLastCalledWith(expect.any(String), 0, 0, 0, 0, false, []);
    // Initial mount render (before syncSurface resolved) + fallback render after presentFrame rejected.
    expect(api.renderFrame).toHaveBeenCalledTimes(2);
    warnSpy.mockRestore();
  });
});
