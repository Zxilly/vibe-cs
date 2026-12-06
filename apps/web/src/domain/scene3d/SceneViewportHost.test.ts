// @vitest-environment jsdom
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import type { Vector2 } from 'three';

import { SCENE3D_THEME_TOKENS } from './scene3dConstants';
import { SceneViewportHost, readThemeColors } from './SceneViewportHost';

const hosts: SceneViewportHost[] = [];
const rafCallbacks = new Map<number, FrameRequestCallback>();
let nextRafId = 0;
let triggerResize: (entries: { contentRect: { width: number; height: number } }[]) => void;
let triggerIntersect: (entries: { isIntersecting: boolean }[]) => void;

beforeEach(() => {
  rafCallbacks.clear();
  nextRafId = 0;
  vi.stubGlobal('matchMedia', () => ({ matches: false, addEventListener() {}, removeEventListener() {} }));
  vi.stubGlobal('requestAnimationFrame', (cb: FrameRequestCallback) => {
    rafCallbacks.set(++nextRafId, cb);
    return nextRafId;
  });
  vi.stubGlobal('cancelAnimationFrame', (id: number) => rafCallbacks.delete(id));
  vi.stubGlobal('ResizeObserver', class {
    constructor(cb: typeof triggerResize) { triggerResize = cb; }
    observe() { triggerResize([{ contentRect: { width: 800, height: 600 } }]); }
    disconnect() {}
  });
  vi.stubGlobal('IntersectionObserver', class {
    constructor(cb: typeof triggerIntersect) { triggerIntersect = cb; }
    observe() { triggerIntersect([{ isIntersecting: true }]); }
    disconnect() {}
  });
});

afterEach(() => {
  hosts.splice(0).forEach((host) => host.dispose());
  document.body.replaceChildren();
  vi.unstubAllGlobals();
});

function createCanvas(): HTMLCanvasElement {
  const canvas = document.createElement('canvas');
  for (const token of Object.values(SCENE3D_THEME_TOKENS)) {
    canvas.style.setProperty(token, '#808080');
  }
  canvas.style.setProperty(SCENE3D_THEME_TOKENS.media, '#000000');
  canvas.style.setProperty(SCENE3D_THEME_TOKENS.sky, '#ffffff');
  canvas.getBoundingClientRect = () => ({ left: 0, top: 0, width: 800, height: 600 }) as DOMRect;
  document.body.append(canvas);
  return canvas;
}

function flushNextRaf(nowMs = 16): boolean {
  const entry = rafCallbacks.entries().next().value;
  if (entry === undefined) return false;
  const [id, cb] = entry;
  rafCallbacks.delete(id);
  cb(nowMs);
  return true;
}

describe('SceneViewportHost', () => {
  it('runs rAF only while dirty, active, or continuous and stops completely when idle', () => {
    const canvas = createCanvas();
    let keepActive = false;
    const onFrame = vi.fn(() => {
      host.clearDirty();
      return keepActive;
    });
    const host = new SceneViewportHost(canvas, {
      onResize: vi.fn(),
      onThemeChange: vi.fn(),
      onPick: vi.fn(),
      onFrame,
      onContextLost: vi.fn(),
      getCameraAspectRatio: () => null,
    });
    hosts.push(host);

    // Before start(), nothing is scheduled.
    expect(rafCallbacks.size).toBe(0);

    // start() schedules one frame because host starts dirty.
    host.start();
    expect(rafCallbacks.size).toBe(1);
    expect(flushNextRaf(16)).toBe(true);
    expect(onFrame).toHaveBeenCalledTimes(1);
    // Settled and not continuous -> 0 rAFs scheduled!
    expect(rafCallbacks.size).toBe(0);

    // Returning true from onFrame (e.g. camera-controls damping) schedules another frame.
    keepActive = true;
    host.markDirty();
    expect(rafCallbacks.size).toBe(1);
    flushNextRaf(32);
    expect(rafCallbacks.size).toBe(1);
    keepActive = false;
    flushNextRaf(48);
    expect(rafCallbacks.size).toBe(0);

    // Continuous mode (external readTick) keeps scheduling until turned off or stopped.
    host.setContinuous(true);
    expect(rafCallbacks.size).toBe(1);
    flushNextRaf(64);
    expect(rafCallbacks.size).toBe(1);
    host.stop();
    expect(rafCallbacks.size).toBe(0);
  });

  it('picks NDC inside the active viewport aperture and ignores drags or letterbox clicks', () => {
    const canvas = createCanvas();
    const picked: [number, number][] = [];
    let aspectRatio: number | null = 16 / 9;
    const host = new SceneViewportHost(canvas, {
      onResize: vi.fn(),
      onThemeChange: vi.fn(),
      onPick: (ndc: Vector2) => picked.push([ndc.x, ndc.y]),
      onFrame: () => false,
      onContextLost: vi.fn(),
      getCameraAspectRatio: () => aspectRatio,
    });
    hosts.push(host);

    // Center of 800x600 with 16:9 aperture (800x450 centered vertically at y=75..525) -> (0, 0).
    canvas.dispatchEvent(new MouseEvent('pointerdown', { clientX: 400, clientY: 300, button: 0 }));
    canvas.dispatchEvent(new MouseEvent('pointerup', { clientX: 400, clientY: 300, button: 0 }));
    expect(picked).toHaveLength(1);
    expect(picked[0]![0]).toBeCloseTo(0);
    expect(picked[0]![1]).toBeCloseTo(0);

    // Click inside top letterbox (y = 20 < 75) is ignored.
    canvas.dispatchEvent(new MouseEvent('pointerdown', { clientX: 400, clientY: 20, button: 0 }));
    canvas.dispatchEvent(new MouseEvent('pointerup', { clientX: 400, clientY: 20, button: 0 }));
    expect(picked).toHaveLength(1);

    // Drag exceeding threshold (> 4px) is ignored.
    aspectRatio = null;
    canvas.dispatchEvent(new MouseEvent('pointerdown', { clientX: 400, clientY: 300, button: 0 }));
    canvas.dispatchEvent(new MouseEvent('pointerup', { clientX: 420, clientY: 300, button: 0 }));
    expect(picked).toHaveLength(1);

    // Right-click is ignored.
    canvas.dispatchEvent(new MouseEvent('pointerdown', { clientX: 400, clientY: 300, button: 2 }));
    canvas.dispatchEvent(new MouseEvent('pointerup', { clientX: 400, clientY: 300, button: 2 }));
    expect(picked).toHaveLength(1);
  });

  it('reads CSS theme tokens and notifies resize and context loss callbacks', () => {
    const canvas = createCanvas();
    const onResize = vi.fn();
    const onContextLost = vi.fn();
    const host = new SceneViewportHost(canvas, {
      onResize,
      onThemeChange: vi.fn(),
      onPick: vi.fn(),
      onFrame: () => false,
      onContextLost,
      getCameraAspectRatio: () => null,
    });
    hosts.push(host);

    const colors = readThemeColors(canvas);
    expect(colors.media.getHexString()).toBe('000000');
    expect(colors.sky.getHexString()).toBe('ffffff');

    triggerResize([{ contentRect: { width: 1024, height: 576 } }]);
    expect(host.width).toBe(1024);
    expect(host.height).toBe(576);
    expect(onResize).toHaveBeenLastCalledWith(1024, 576);

    const event = new Event('webglcontextlost', { cancelable: true });
    canvas.dispatchEvent(event);
    expect(event.defaultPrevented).toBe(true);
    expect(onContextLost).toHaveBeenCalledOnce();
  });
});
