import type { TimelineFilmstripTile } from './timelineFilmstripGeometry';

export type FilmstripFrameSurface = ImageBitmap | HTMLImageElement;

export interface FilmstripTileRequest {
  readonly key: string;
  readonly groupKey: string;
  readonly load: (signal: AbortSignal) => Promise<FilmstripFrameSurface>;
}

interface CacheEntry {
  readonly key: string;
  readonly groupKey: string;
  readonly surface: FilmstripFrameSurface;
}

interface InFlightEntry {
  readonly controller: AbortController;
  readonly listeners: Set<() => void>;
}

const DEFAULT_MAX_ENTRIES = 256;
const FAILURE_COOLDOWN_MS = 10_000;

function isImageBitmap(surface: FilmstripFrameSurface): surface is ImageBitmap {
  return typeof ImageBitmap !== 'undefined' && surface instanceof ImageBitmap;
}

function closeSurface(surface: FilmstripFrameSurface): void {
  if (isImageBitmap(surface) && typeof surface.close === 'function') {
    try {
      surface.close();
    } catch {
      // Already closed.
    }
  }
}

export function surfaceDimensions(surface: FilmstripFrameSurface): { readonly width: number; readonly height: number } {
  if ('naturalWidth' in surface) {
    return {
      width: surface.naturalWidth || surface.width,
      height: surface.naturalHeight || surface.height,
    };
  }
  return { width: surface.width, height: surface.height };
}

/**
 * Loads a URL permitted by Tauri `img-src` CSP (`vibe-cs-media:` / `blob:` / `data:`)
 * into an off-main-thread `ImageBitmap` when available, falling back to `HTMLImageElement`.
 */
export async function loadFilmstripUrlSurface(
  url: string,
  signal: AbortSignal,
): Promise<FilmstripFrameSurface> {
  if (signal.aborted) throw new DOMException('Aborted', 'AbortError');
  const image = await decodeImageFromUrl(url, signal);
  if (signal.aborted) throw new DOMException('Aborted', 'AbortError');
  if (typeof globalThis.createImageBitmap === 'function') {
    try {
      return await globalThis.createImageBitmap(image);
    } catch {
      return image;
    }
  }
  return image;
}

/**
 * Decodes PNG bytes fetched via Tauri `desktop_binary` into an `ImageBitmap`
 * (or `HTMLImageElement` fallback in jsdom / environments without `createImageBitmap`).
 */
export async function decodeFilmstripPngBytes(
  bytes: ArrayBuffer,
  signal: AbortSignal,
): Promise<FilmstripFrameSurface> {
  if (signal.aborted) throw new DOMException('Aborted', 'AbortError');
  const blob = new Blob([bytes], { type: 'image/png' });
  if (typeof globalThis.createImageBitmap === 'function') {
    const bitmap = await globalThis.createImageBitmap(blob);
    if (signal.aborted) {
      closeSurface(bitmap);
      throw new DOMException('Aborted', 'AbortError');
    }
    return bitmap;
  }
  if (typeof URL !== 'undefined' && typeof URL.createObjectURL === 'function') {
    const objectUrl = URL.createObjectURL(blob);
    try {
      return await decodeImageFromUrl(objectUrl, signal);
    } finally {
      URL.revokeObjectURL(objectUrl);
    }
  }
  throw new Error('No image decoder is available in this environment.');
}

function decodeImageFromUrl(url: string, signal: AbortSignal): Promise<HTMLImageElement> {
  return new Promise<HTMLImageElement>((resolve, reject) => {
    if (signal.aborted) {
      reject(new DOMException('Aborted', 'AbortError'));
      return;
    }
    const image = new Image();
    image.decoding = 'async';
    const onAbort = () => {
      cleanup();
      image.src = '';
      reject(new DOMException('Aborted', 'AbortError'));
    };
    const onLoad = () => {
      cleanup();
      resolve(image);
    };
    const onError = () => {
      cleanup();
      reject(new Error(`Failed to decode filmstrip thumbnail: ${url}`));
    };
    const cleanup = () => {
      image.removeEventListener('load', onLoad);
      image.removeEventListener('error', onError);
      signal.removeEventListener('abort', onAbort);
    };
    image.addEventListener('load', onLoad, { once: true });
    image.addEventListener('error', onError, { once: true });
    signal.addEventListener('abort', onAbort, { once: true });
    image.src = url;
  });
}

/**
 * Bounded LRU cache of decoded filmstrip bitmaps with in-flight deduplication,
 * abortable subscriptions, and failure cooldown so scrolling/zooming never
 * leaks GPU bitmaps or spams failing endpoints.
 */
export class FilmstripBitmapCache {
  readonly maxEntries: number;
  private readonly entries = new Map<string, CacheEntry>();
  private readonly inFlight = new Map<string, InFlightEntry>();
  private readonly failedUntil = new Map<string, number>();

  constructor(maxEntries: number = DEFAULT_MAX_ENTRIES) {
    this.maxEntries = Math.max(1, maxEntries);
  }

  get size(): number {
    return this.entries.size;
  }

  get(key: string): FilmstripFrameSurface | null {
    const entry = this.entries.get(key);
    if (entry === undefined) return null;
    // Refresh LRU order (Map preserves insertion order; newest sits at the tail).
    this.entries.delete(key);
    this.entries.set(key, entry);
    return entry.surface;
  }

  /** Returns the most recently used cached frame for the same clip/asset group while a tile loads. */
  getFallbackForGroup(groupKey: string): FilmstripFrameSurface | null {
    let fallback: FilmstripFrameSurface | null = null;
    for (const entry of this.entries.values()) {
      if (entry.groupKey === groupKey) fallback = entry.surface;
    }
    return fallback;
  }

  set(key: string, groupKey: string, surface: FilmstripFrameSurface): void {
    const existing = this.entries.get(key);
    if (existing !== undefined) {
      this.entries.delete(key);
      if (existing.surface !== surface) closeSurface(existing.surface);
    }
    this.entries.set(key, { key, groupKey, surface });
    this.failedUntil.delete(key);
    while (this.entries.size > this.maxEntries) {
      const oldestKey = this.entries.keys().next().value;
      if (oldestKey === undefined) break;
      const evicted = this.entries.get(oldestKey);
      this.entries.delete(oldestKey);
      if (evicted !== undefined) closeSurface(evicted.surface);
    }
  }

  /**
   * Ensures a tile is cached or loading. Returns an unsubscribe callback that
   * aborts the in-flight request if no other subscriber still needs the key.
   */
  request(tile: FilmstripTileRequest, onReady: () => void): () => void {
    if (this.get(tile.key) !== null) return () => {};
    const failedExpiry = this.failedUntil.get(tile.key);
    if (failedExpiry !== undefined && Date.now() < failedExpiry) return () => {};

    let flight = this.inFlight.get(tile.key);
    if (flight === undefined) {
      const controller = new AbortController();
      const listeners = new Set<() => void>();
      const currentFlight: InFlightEntry = { controller, listeners };
      flight = currentFlight;
      this.inFlight.set(tile.key, currentFlight);
      void tile.load(controller.signal).then(
        (surface) => {
          const isCurrent = this.inFlight.get(tile.key) === currentFlight;
          if (isCurrent) this.inFlight.delete(tile.key);
          if (controller.signal.aborted) {
            closeSurface(surface);
            return;
          }
          this.set(tile.key, tile.groupKey, surface);
          for (const listener of currentFlight.listeners) listener();
        },
        () => {
          const isCurrent = this.inFlight.get(tile.key) === currentFlight;
          if (isCurrent) this.inFlight.delete(tile.key);
          if (!controller.signal.aborted && isCurrent) {
            this.failedUntil.set(tile.key, Date.now() + FAILURE_COOLDOWN_MS);
          }
        },
      );
    }

    const subscribedFlight = flight;
    subscribedFlight.listeners.add(onReady);
    return () => {
      const active = this.inFlight.get(tile.key);
      if (active !== subscribedFlight) {
        subscribedFlight.listeners.delete(onReady);
        return;
      }
      active.listeners.delete(onReady);
      if (active.listeners.size === 0) {
        this.inFlight.delete(tile.key);
        active.controller.abort();
      }
    };
  }

  clear(): void {
    for (const flight of this.inFlight.values()) flight.controller.abort();
    this.inFlight.clear();
    for (const entry of this.entries.values()) closeSurface(entry.surface);
    this.entries.clear();
    this.failedUntil.clear();
  }
}

export const sharedFilmstripBitmapCache = new FilmstripBitmapCache();

function resolveCssColor(style: CSSStyleDeclaration | null, token: string, fallback: string): string {
  const value = style?.getPropertyValue(token).trim() ?? '';
  return value === '' ? fallback : value;
}

export interface DrawTimelineFilmstripTile {
  readonly tile: TimelineFilmstripTile;
  readonly surface: FilmstripFrameSurface | null;
  readonly fallbackSurface?: FilmstripFrameSurface | null | undefined;
}

/**
 * DPR-aware Canvas 2D filmstrip painter. Draws tiles with `object-fit: cover`
 * center-crop framing and CSS-token tile seams, never touching DOM nodes per tile.
 */
export function drawTimelineFilmstripCanvas(
  canvas: HTMLCanvasElement,
  tiles: readonly DrawTimelineFilmstripTile[],
  options: {
    readonly originLeftPx: number;
    readonly widthPx: number;
    readonly heightPx: number;
    readonly subtlePlaceholder?: boolean | undefined;
  },
): number {
  const width = Math.max(1, Math.round(canvas.clientWidth || options.widthPx));
  const height = Math.max(1, Math.round(canvas.clientHeight || options.heightPx));
  const dpr = Math.min(3, Math.max(1, globalThis.devicePixelRatio || 1));
  const pixelWidth = Math.ceil(width * dpr);
  const pixelHeight = Math.ceil(height * dpr);
  if (canvas.width !== pixelWidth) canvas.width = pixelWidth;
  if (canvas.height !== pixelHeight) canvas.height = pixelHeight;

  const context = canvas.getContext('2d');
  if (context === null) return 0;

  context.setTransform(dpr, 0, 0, dpr, 0, 0);
  context.clearRect(0, 0, width, height);

  const style = typeof globalThis.getComputedStyle === 'function'
    ? globalThis.getComputedStyle(canvas)
    : null;
  const placeholderColor = resolveCssColor(style, '--color-accent-100', 'transparent');
  const seamColor = resolveCssColor(style, '--color-media-divider', 'rgba(0, 0, 0, 0.16)');

  let drawn = 0;
  for (let index = 0; index < tiles.length; index += 1) {
    const entry = tiles[index]!;
    const dx = entry.tile.leftPx - options.originLeftPx;
    const dw = entry.tile.widthPx;
    if (dw <= 0 || dx + dw <= 0 || dx >= width) continue;

    const surface = entry.surface ?? entry.fallbackSurface ?? null;
    if (surface !== null) {
      const { width: sw, height: sh } = surfaceDimensions(surface);
      if (sw > 0 && sh > 0) {
        const srcAspect = sw / sh;
        const dstAspect = dw / height;
        let sx = 0;
        let sy = 0;
        let sWidth = sw;
        let sHeight = sh;
        if (srcAspect > dstAspect) {
          sWidth = sh * dstAspect;
          sx = (sw - sWidth) * 0.5;
        } else if (srcAspect < dstAspect) {
          sHeight = sw / dstAspect;
          sy = (sh - sHeight) * 0.5;
        }
        context.save();
        if (entry.surface === null) context.globalAlpha = 0.55;
        context.drawImage(surface, sx, sy, sWidth, sHeight, dx, 0, dw, height);
        context.restore();
        drawn += 1;
      }
    } else if (options.subtlePlaceholder) {
      context.save();
      context.globalAlpha = 0.35;
      context.fillStyle = placeholderColor;
      context.fillRect(dx, 0, dw, height);
      context.restore();
    }

    if (index > 0 && dx > 0) {
      context.fillStyle = seamColor;
      context.fillRect(Math.round(dx), 0, 1, height);
    }
  }
  return drawn;
}
