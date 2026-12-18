import { memo, useCallback, useEffect, useMemo, useRef } from 'react';

import type { DemoPreviewThumbnailFetcher } from '../../data/demos';
import { mediaAssetThumbnailPath } from '../../data/mediaAssets';
import type { NativeShell } from '../../data/nativeShell';
import type { CaptureIntent, TimelineClip } from '../../shared/desktop/dto';
import type * as FilmstripCacheNamespace from './timelineFilmstripCache';
import type { FilmstripBitmapCache, FilmstripTileRequest } from './timelineFilmstripCache';
import {
  demoFilmstripCameraFingerprint,
  demoFilmstripTickForSourceTime,
  timelineFilmstripTiles,
  timelineFilmstripViewportSpan,
  type TimelineThumbnailMode,
} from './timelineFilmstripGeometry';

const TILE_REQUEST_WIDTH = 192;
const TILE_REQUEST_HEIGHT = 108;

type FilmstripCacheModule = typeof FilmstripCacheNamespace;
let cachedFilmstripModule: FilmstripCacheModule | null = null;
let loadingFilmstripModule: Promise<FilmstripCacheModule> | null = null;

function loadFilmstripCacheModule(): Promise<FilmstripCacheModule> {
  if (cachedFilmstripModule !== null) return Promise.resolve(cachedFilmstripModule);
  loadingFilmstripModule ??= import('./timelineFilmstripCache').then((module) => {
    cachedFilmstripModule = module;
    return module;
  });
  return loadingFilmstripModule;
}

export interface DemoFilmstripSource {
  readonly captureIntent: CaptureIntent;
  readonly tickRate?: number | undefined;
  readonly fetchThumbnail: DemoPreviewThumbnailFetcher;
}

export interface TimelineFilmstripProps {
  readonly clip: TimelineClip;
  readonly assetId?: string | null | undefined;
  readonly demoPreview?: DemoFilmstripSource | null | undefined;
  readonly clipLeftPx: number;
  readonly clipWidthPx: number;
  readonly trackHeightPx: number;
  readonly bodyTop: number;
  readonly viewportStartPx: number;
  readonly viewportEndPx: number;
  readonly fps: number;
  readonly mediaSrc: NativeShell['mediaSrc'];
  readonly mode: TimelineThumbnailMode;
  readonly cache?: FilmstripBitmapCache | undefined;
}

interface ResolvedFilmstripTile {
  readonly tile: ReturnType<typeof timelineFilmstripTiles>[number];
  readonly sourceLabel: string | null;
  readonly buildRequest: ((module: FilmstripCacheModule) => FilmstripTileRequest) | null;
}

/**
 * DPR-aware Canvas 2D filmstrip renderer backed by a lazy-loaded, bounded LRU
 * `ImageBitmap` cache. Eliminates per-tile DOM `<img>` churn during zoom/scroll
 * while serving both recorded media assets and cancellable Demo previews.
 */
export const TimelineFilmstrip = memo(function TimelineFilmstrip({
  clip,
  assetId = null,
  demoPreview = null,
  clipLeftPx,
  clipWidthPx,
  trackHeightPx,
  bodyTop,
  viewportStartPx,
  viewportEndPx,
  fps,
  mediaSrc,
  mode,
  cache,
}: TimelineFilmstripProps) {
  const canvasRef = useRef<HTMLCanvasElement>(null);
  const rafRef = useRef<number | null>(null);

  const tiles = useMemo(() => timelineFilmstripTiles({
    clip,
    clipLeftPx,
    clipWidthPx,
    trackHeightPx,
    bodyTop,
    viewportStartPx,
    viewportEndPx,
    fps,
    mode,
  }), [bodyTop, clip, clipLeftPx, clipWidthPx, fps, mode, trackHeightPx, viewportEndPx, viewportStartPx]);

  const span = useMemo(
    () => timelineFilmstripViewportSpan(tiles, clipWidthPx),
    [clipWidthPx, tiles],
  );

  const cameraFingerprint = useMemo(
    () => (demoPreview === null ? null : demoFilmstripCameraFingerprint(demoPreview.captureIntent)),
    [demoPreview],
  );

  const resolvedTiles = useMemo<ResolvedFilmstripTile[]>(() => tiles.map((tile) => {
    if (assetId !== null) {
      const url = mediaSrc(mediaAssetThumbnailPath(assetId, tile.sourceTime, TILE_REQUEST_WIDTH, TILE_REQUEST_HEIGHT));
      if (url === null) return { tile, sourceLabel: null, buildRequest: null };
      const groupKey = `asset:${assetId}`;
      const key = `asset:${assetId}:${tile.sourceTime.toFixed(3)}:${TILE_REQUEST_WIDTH}x${TILE_REQUEST_HEIGHT}`;
      return {
        tile,
        sourceLabel: url,
        buildRequest: (module) => ({
          key,
          groupKey,
          load: (signal) => module.loadFilmstripUrlSurface(url, signal),
        }),
      };
    }
    if (demoPreview !== null && cameraFingerprint !== null) {
      const { captureIntent, tickRate, fetchThumbnail } = demoPreview;
      const tick = demoFilmstripTickForSourceTime(captureIntent, tile.sourceTime, tickRate);
      const groupKey = `demo:${captureIntent.demo_id}:${captureIntent.player_id}:${cameraFingerprint}`;
      const key = `${groupKey}:${tick}:${TILE_REQUEST_WIDTH}x${TILE_REQUEST_HEIGHT}`;
      return {
        tile,
        sourceLabel: `/api/demos/${encodeURIComponent(captureIntent.demo_id)}/preview-thumbnail?tick=${tick}`,
        buildRequest: (module) => ({
          key,
          groupKey,
          load: async (signal) => {
            const bytes = await fetchThumbnail(
              {
                demoId: captureIntent.demo_id,
                tick,
                playerId: captureIntent.player_id,
                cameraStyle: captureIntent.camera_style,
                cameraFingerprint,
                width: TILE_REQUEST_WIDTH,
                height: TILE_REQUEST_HEIGHT,
              },
              signal,
            );
            return module.decodeFilmstripPngBytes(bytes, signal);
          },
        }),
      };
    }
    return { tile, sourceLabel: null, buildRequest: null };
  }), [assetId, cameraFingerprint, demoPreview, mediaSrc, tiles]);

  const bodyHeightPx = Math.max(1, trackHeightPx - bodyTop);

  const paintWithModule = useCallback((module: FilmstripCacheModule) => {
    const canvas = canvasRef.current;
    if (canvas === null || span === null) return;
    const activeCache = cache ?? module.sharedFilmstripBitmapCache;
    const drawTiles = resolvedTiles.map(({ tile, buildRequest }) => {
      if (buildRequest === null) return { tile, surface: null, fallbackSurface: null };
      const request = buildRequest(module);
      const surface = activeCache.get(request.key);
      const fallbackSurface = surface === null
        ? activeCache.getFallbackForGroup(request.groupKey)
        : null;
      return { tile, surface, fallbackSurface };
    });
    module.drawTimelineFilmstripCanvas(canvas, drawTiles, {
      originLeftPx: span.leftPx,
      widthPx: span.widthPx,
      heightPx: bodyHeightPx,
      subtlePlaceholder: demoPreview !== null,
    });
  }, [bodyHeightPx, cache, demoPreview, resolvedTiles, span]);

  const schedulePaint = useCallback(() => {
    const module = cachedFilmstripModule;
    if (module === null) return;
    if (typeof globalThis.requestAnimationFrame !== 'function') {
      paintWithModule(module);
      return;
    }
    if (rafRef.current !== null) return;
    rafRef.current = globalThis.requestAnimationFrame(() => {
      rafRef.current = null;
      if (cachedFilmstripModule !== null) paintWithModule(cachedFilmstripModule);
    });
  }, [paintWithModule]);

  useEffect(() => {
    let active = true;
    const unsubscribes: (() => void)[] = [];

    const bind = (module: FilmstripCacheModule) => {
      if (!active) return;
      const activeCache = cache ?? module.sharedFilmstripBitmapCache;
      paintWithModule(module);
      for (const { buildRequest } of resolvedTiles) {
        if (buildRequest === null) continue;
        unsubscribes.push(activeCache.request(buildRequest(module), schedulePaint));
      }
    };

    if (cachedFilmstripModule !== null) {
      bind(cachedFilmstripModule);
    } else {
      void loadFilmstripCacheModule().then(bind);
    }

    return () => {
      active = false;
      for (const unsubscribe of unsubscribes) unsubscribe();
      if (rafRef.current !== null && typeof globalThis.cancelAnimationFrame === 'function') {
        globalThis.cancelAnimationFrame(rafRef.current);
        rafRef.current = null;
      }
    };
  }, [cache, paintWithModule, resolvedTiles, schedulePaint]);

  useEffect(() => {
    const canvas = canvasRef.current;
    if (canvas === null || typeof ResizeObserver === 'undefined') return undefined;
    const observer = new ResizeObserver(() => schedulePaint());
    observer.observe(canvas);
    return () => observer.disconnect();
  }, [schedulePaint]);

  useEffect(() => {
    if (typeof MutationObserver === 'undefined' || typeof document === 'undefined') return undefined;
    const observer = new MutationObserver(() => schedulePaint());
    observer.observe(document.documentElement, {
      attributes: true,
      attributeFilter: ['data-theme', 'class', 'style'],
    });
    return () => observer.disconnect();
  }, [schedulePaint]);

  const firstSourceLabel = resolvedTiles.find((entry) => entry.sourceLabel !== null)?.sourceLabel ?? undefined;
  if (span === null || firstSourceLabel === undefined) return null;

  return (
    <span
      className="pointer-events-none absolute inset-x-0 bottom-0 overflow-hidden bg-accent-100"
      style={{ top: bodyTop }}
      data-timeline-filmstrip
      data-filmstrip-source={assetId !== null ? 'asset' : 'demo'}
      data-filmstrip-tile-count={tiles.length}
    >
      <canvas
        ref={canvasRef}
        data-filmstrip-canvas=""
        data-filmstrip-first-src={firstSourceLabel}
        aria-hidden="true"
        className="pointer-events-none absolute inset-y-0 h-full"
        style={{ left: span.leftPx, width: span.widthPx }}
      />
    </span>
  );
});
