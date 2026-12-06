import { Color, Vector2 } from 'three';

import { cameraViewport } from './sceneMath';
import {
  SCENE3D_THEME_TOKENS,
  VIEWPORT_CONFIG,
  type Scene3DThemeTokenKey,
} from './scene3dConstants';

export type Scene3DThemeColors = Record<Scene3DThemeTokenKey, Color>;

export function readThemeColors(canvas: HTMLCanvasElement): Scene3DThemeColors {
  const styles = getComputedStyle(canvas);
  const read = (token: `--color-${string}`) => new Color(styles.getPropertyValue(token).trim());
  return {
    media: read(SCENE3D_THEME_TOKENS.media),
    sky: read(SCENE3D_THEME_TOKENS.sky),
    teamA: read(SCENE3D_THEME_TOKENS.teamA),
    teamB: read(SCENE3D_THEME_TOKENS.teamB),
    onMedia: read(SCENE3D_THEME_TOKENS.onMedia),
    planted: read(SCENE3D_THEME_TOKENS.planted),
    defused: read(SCENE3D_THEME_TOKENS.defused),
    exploded: read(SCENE3D_THEME_TOKENS.exploded),
    path: read(SCENE3D_THEME_TOKENS.path),
    issue: read(SCENE3D_THEME_TOKENS.issue),
  };
}

export interface SceneViewportHostCallbacks {
  readonly onResize: (width: number, height: number) => void;
  readonly onThemeChange: (theme: Scene3DThemeColors) => void;
  readonly onPick: (ndc: Vector2) => void;
  readonly onFrame: (nowMs: number, deltaSeconds: number) => boolean;
  readonly onContextLost: () => void;
  readonly getCameraAspectRatio: () => number | null;
}

/** Owns DOM observers, theme token reads, pointer click picking, and dirty-scheduled rAF timing. */
export class SceneViewportHost {
  width = 0;
  height = 0;
  visible = true;
  readonly darkMode: MediaQueryList;

  private readonly resizeObserver: ResizeObserver;
  private readonly visibilityObserver: IntersectionObserver;
  private readonly themeObserver: MutationObserver;
  private readonly mouse = new Vector2();
  private pointerStart: readonly [number, number] | null = null;
  private raf = 0;
  private lastFrameMs = 0;
  private running = false;
  private dirty = true;
  private continuous = false;
  private disposed = false;

  constructor(
    private readonly canvas: HTMLCanvasElement,
    private readonly callbacks: SceneViewportHostCallbacks,
  ) {
    this.darkMode = matchMedia(VIEWPORT_CONFIG.darkModeQuery);
    this.resizeObserver = new ResizeObserver(([entry]) => {
      if (entry === undefined) return;
      this.width = Math.max(0, Math.floor(entry.contentRect.width));
      this.height = Math.max(0, Math.floor(entry.contentRect.height));
      if (this.width === 0 || this.height === 0) return;
      this.markDirty();
      this.callbacks.onResize(this.width, this.height);
    });
    this.resizeObserver.observe(canvas);

    this.visibilityObserver = new IntersectionObserver(([entry]) => {
      this.visible = entry?.isIntersecting === true;
      if (this.visible) this.markDirty();
    });
    this.visibilityObserver.observe(canvas);

    this.themeObserver = new MutationObserver(this.handleThemeChange);
    this.themeObserver.observe(document.documentElement, {
      attributes: true,
      attributeFilter: [...VIEWPORT_CONFIG.themeObservedAttributes],
    });
    this.darkMode.addEventListener('change', this.handleThemeChange);

    canvas.addEventListener('pointerdown', this.handlePointerDown);
    canvas.addEventListener('pointerup', this.handlePointerUp);
    canvas.addEventListener('webglcontextlost', this.handleContextLost);
    document.addEventListener('visibilitychange', this.handleDocumentVisibility);
  }

  get isDirty(): boolean {
    return this.dirty;
  }

  get isRunning(): boolean {
    return this.running;
  }

  refreshTheme(): void {
    this.handleThemeChange();
  }

  markDirty(): void {
    this.dirty = true;
    this.scheduleFrame();
  }

  clearDirty(): void {
    this.dirty = false;
  }

  setContinuous(continuous: boolean): void {
    this.continuous = continuous;
    if (continuous) this.scheduleFrame();
  }

  start(): void {
    if (this.disposed || this.running) return;
    this.running = true;
    this.lastFrameMs = 0;
    this.scheduleFrame();
  }

  stop(): void {
    this.running = false;
    this.lastFrameMs = 0;
    if (this.raf !== 0) {
      cancelAnimationFrame(this.raf);
      this.raf = 0;
    }
  }

  dispose(): void {
    if (this.disposed) return;
    this.disposed = true;
    this.stop();
    this.resizeObserver.disconnect();
    this.visibilityObserver.disconnect();
    this.themeObserver.disconnect();
    this.darkMode.removeEventListener('change', this.handleThemeChange);
    this.canvas.removeEventListener('pointerdown', this.handlePointerDown);
    this.canvas.removeEventListener('pointerup', this.handlePointerUp);
    this.canvas.removeEventListener('webglcontextlost', this.handleContextLost);
    document.removeEventListener('visibilitychange', this.handleDocumentVisibility);
  }

  private scheduleFrame(): void {
    if (!this.running || this.disposed || this.raf !== 0) return;
    if (!this.dirty && !this.continuous) return;
    this.raf = requestAnimationFrame(this.handleAnimationFrame);
  }

  private readonly handleAnimationFrame = (nowMs: number): void => {
    this.raf = 0;
    if (!this.running || this.disposed) return;
    const deltaSeconds = this.lastFrameMs > 0
      ? Math.min(VIEWPORT_CONFIG.maxFrameDeltaSeconds, Math.max(0, (nowMs - this.lastFrameMs) / 1000))
      : VIEWPORT_CONFIG.defaultFrameDeltaSeconds;
    this.lastFrameMs = nowMs;
    const keepActive = this.callbacks.onFrame(nowMs, deltaSeconds);
    if (!this.running || this.disposed) return;
    if (keepActive || this.continuous) {
      this.raf = requestAnimationFrame(this.handleAnimationFrame);
    } else {
      this.lastFrameMs = 0;
    }
  };

  private readonly handleThemeChange = (): void => {
    this.markDirty();
    this.callbacks.onThemeChange(readThemeColors(this.canvas));
  };

  private readonly handleDocumentVisibility = (): void => {
    if (!document.hidden && (this.dirty || this.continuous)) this.scheduleFrame();
  };

  private readonly handlePointerDown = (event: PointerEvent): void => {
    this.pointerStart = [event.clientX, event.clientY];
  };

  private readonly handlePointerUp = (event: PointerEvent): void => {
    const start = this.pointerStart;
    this.pointerStart = null;
    if (
      event.button !== VIEWPORT_CONFIG.primaryMouseButton
      || start === null
      || Math.hypot(event.clientX - start[0], event.clientY - start[1]) > VIEWPORT_CONFIG.clickDragThresholdPx
    ) {
      return;
    }
    const box = this.canvas.getBoundingClientRect();
    const viewport = cameraViewport(box.width, box.height, this.callbacks.getCameraAspectRatio());
    const x = event.clientX - box.left - viewport.x;
    const y = event.clientY - box.top - viewport.y;
    if (x < 0 || y < 0 || x > viewport.width || y > viewport.height) return;
    this.mouse.set((x / viewport.width) * 2 - 1, -(y / viewport.height) * 2 + 1);
    this.callbacks.onPick(this.mouse);
  };

  private readonly handleContextLost = (event: Event): void => {
    event.preventDefault();
    this.callbacks.onContextLost();
  };
}
