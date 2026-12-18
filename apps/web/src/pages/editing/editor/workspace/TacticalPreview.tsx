import { t } from '@lingui/core/macro';
import { Trans } from '@lingui/react/macro';
import { LoaderCircle, Star } from 'lucide-react';
import { memo, useCallback, useEffect, useLayoutEffect, useMemo, useRef, useState } from 'react';

import { Button } from '../../../../design/primitives';
import { useDemo } from '../../../../data/demos';
import { useMapRadarOverview, useMatchReplay } from '../../../../data/match';
import { useNativeShell } from '../../../../data/nativeShell';
import { clipDemoTickAtTimelineTime } from '../../../../domain/editing/timelineInteraction';
import { MapCanvas, PathLayer, type MapCanvasProjection } from '../../../../domain/map';
import { PlayerLayer, ReplayBombMarker } from '../../../../domain/map/ReplayCanvas';
import { buildPlayerTracks, clampTick, frameIndexAtTick, playerMarkers, sliceReplay, type PlayerMarker } from '../../../../domain/map/replayModel';
import type { RadarTransformResponse, ReplayFrameRecord, TimelineClip } from '../../../../shared/desktop/dto';

interface TacticalScene {
  readonly sceneKey: string;
  readonly mapName: string;
  readonly radarSrc: string;
  readonly transform: RadarTransformResponse | null | undefined;
  readonly label: string;
  readonly selectedPlayerId: string;
  readonly status: 'ready' | 'empty';
  readonly tracks: ReturnType<typeof buildPlayerTracks>['paths'];
  readonly markers: readonly PlayerMarker[];
  readonly bomb: ReplayFrameRecord['bomb'];
  readonly tick: number;
}

const radarImageReadiness = new Map<string, Promise<void>>();
const StableMapCanvas = memo(MapCanvas);
const TRANSPARENT_MAP_BASEMAP = <span className="block size-full" aria-hidden="true" />;

function preloadRadarImage(src: string): Promise<void> {
  const existing = radarImageReadiness.get(src);
  if (existing !== undefined) return existing;
  const pending = new Promise<void>((resolve, reject) => {
    const image = new Image();
    image.addEventListener('load', () => {
      if (typeof image.decode !== 'function') {
        resolve();
        return;
      }
      void image.decode().then(resolve, resolve);
    });
    image.addEventListener('error', () => reject(new Error('radar image failed to preload')));
    image.src = src;
  });
  radarImageReadiness.set(src, pending);
  return pending;
}

export const TacticalPreview = memo(function TacticalPreview({ selected, timelineTimeSeconds, showHeader = true }: {
  readonly selected: TimelineClip | null;
  readonly timelineTimeSeconds: number;
  readonly showHeader?: boolean;
}) {
  const intent = selected?.capture_intent ?? null;
  const demo = useDemo(intent?.demo_id ?? null);
  const mapName = demo.data?.map_name ?? null;
  const radar = useMapRadarOverview(mapName);
  const [requested, setRequested] = useState(false);
  const replay = useMatchReplay(intent?.demo_id ?? null, { enabled: requested && intent !== null });
  const shell = useNativeShell();
  const radarSrc = radar.data?.image_url === null || radar.data?.image_url === undefined
    ? null
    : shell.mediaSrc(radar.data.image_url);
  const bounds = useMemo(
    () => intent === null ? null : { startTick: intent.start_tick, endTick: intent.end_tick },
    [intent],
  );
  const replaySlice = useMemo(() => sliceReplay(replay.data, bounds), [bounds, replay.data]);
  const transportDemoTick = selected === null || replaySlice === null
    ? null
    : clipDemoTickAtTimelineTime(selected, timelineTimeSeconds, replaySlice.tickRate);
  const currentTick = replaySlice === null || transportDemoTick === null
    ? null
    : clampTick(transportDemoTick, replaySlice);
  const frameIndex = replaySlice === null
    ? -1
    : frameIndexAtTick(replaySlice.frames, currentTick ?? replaySlice.startTick);
  const presentedReplayTick = replaySlice === null
    ? null
    : replaySlice.frames[frameIndex]?.tick ?? replaySlice.startTick;
  const tracks = useMemo(
    () => replaySlice === null ? [] : buildPlayerTracks(replaySlice.frames, frameIndex).paths,
    [frameIndex, replaySlice],
  );
  const markers = useMemo(
    () => replaySlice === null || frameIndex < 0 ? [] : playerMarkers(replaySlice.frames[frameIndex] ?? null),
    [frameIndex, replaySlice],
  );
  const candidate = useMemo<TacticalScene | null>(() => {
    if (
      selected === null
      || intent === null
      || mapName === null
      || radarSrc === null
      || presentedReplayTick === null
      || demo.isPending
      || radar.isPending
      || replay.isPending
    ) return null;
    return {
      sceneKey: `${selected.id}:${presentedReplayTick}`,
      mapName,
      radarSrc,
      transform: radar.data?.transform,
      label: t`${selected.name} 战术示意`,
      selectedPlayerId: intent.player_id,
      // A decoded radar remains useful even when this clip has no replay path;
      // empty overlays must not tear down the basemap while scrubbing.
      status: 'ready',
      tracks,
      markers,
      bomb: replaySlice?.frames[frameIndex]?.bomb ?? null,
      tick: presentedReplayTick,
    };
  }, [demo.isPending, intent, mapName, markers, presentedReplayTick, radar.data?.transform, radar.isPending, radarSrc, replay.isPending, replaySlice, frameIndex, selected, tracks]);
  const [displayed, setDisplayed] = useState<TacticalScene | null>(null);
  const [mountedRadarSources, setMountedRadarSources] = useState<readonly string[]>([]);
  const [failedRadarSources, setFailedRadarSources] = useState<readonly string[]>([]);
  // Why no scene can be built for this clip, once every query has settled.
  // Each of these used to leave the pulsing placeholder up for ever.
  const unavailableReason = intent === null
    ? null
    : demo.isError || (!demo.isPending && mapName === null)
      ? t`这段素材没有可用的地图上下文`
      : radar.isError || (!radar.isPending && radarSrc === null)
        ? t`没有 ${mapName ?? ''} 的雷达图`
        : radarSrc !== null && failedRadarSources.includes(radarSrc)
          ? t`雷达图没能加载`
          : replay.isError || (!replay.isPending && replaySlice === null)
            ? t`这段素材在 Demo 里没有可用的回放数据`
            : null;
  const mountedRadarSourcesRef = useRef(new Set<string>());
  const readyRadarSourcesRef = useRef(new Set<string>());
  const pendingRadarScenesRef = useRef(new Map<string, TacticalScene>());
  const selectedSceneKeyRef = useRef(candidate?.sceneKey ?? null);
  // oxlint-disable-next-line react/refs -- latest-value ref for handlers and effects; render does not read it
  selectedSceneKeyRef.current = candidate?.sceneKey ?? null;

  useLayoutEffect(() => {
    if (
      candidate !== null
      && readyRadarSourcesRef.current.has(candidate.radarSrc)
      && displayed?.sceneKey !== candidate.sceneKey
    ) setDisplayed(candidate);
  }, [candidate, displayed?.sceneKey]);

  useEffect(() => {
    if (selected === null || intent === null) {
      // oxlint-disable-next-line react/set-state-in-effect -- clears the displayed scene when nothing is selected
      setDisplayed(null);
      return undefined;
    }
    if (mapName === null) return undefined;
    if (candidate === null) return undefined;
    if (mountedRadarSourcesRef.current.has(candidate.radarSrc)) {
      pendingRadarScenesRef.current.set(candidate.radarSrc, candidate);
      return undefined;
    }
    let cancelled = false;
    void preloadRadarImage(candidate.radarSrc)
      .catch(() => undefined)
      .then(() => {
        if (cancelled) return;
        pendingRadarScenesRef.current.set(candidate.radarSrc, candidate);
        if (mountedRadarSourcesRef.current.has(candidate.radarSrc)) {
          if (selectedSceneKeyRef.current === candidate.sceneKey) setDisplayed(candidate);
          return;
        }
        mountedRadarSourcesRef.current.add(candidate.radarSrc);
        setMountedRadarSources((current) => [...current, candidate.radarSrc]);
      });
    return () => {
      cancelled = true;
    };
  }, [candidate, intent, mapName, selected]);
  const renderTacticalLayers = useCallback((projection: MapCanvasProjection) => displayed === null ? null : (
    <>
      <PathLayer projection={projection} paths={displayed.tracks} selectedPlayerId={displayed.selectedPlayerId} />
      {displayed.bomb === null ? null : <ReplayBombMarker projection={projection} bomb={displayed.bomb} />}
      <PlayerLayer projection={projection} markers={displayed.markers} selectedPlayerId={displayed.selectedPlayerId} />
    </>
  ), [displayed]);

  return (
    <section className="flex min-h-0 min-w-0 flex-col overflow-hidden bg-bg" aria-label={t`战术示意`}>
      {showHeader ? <header className="flex h-[var(--h-ctl-md)] flex-none items-center border-b border-divider bg-bg px-4 text-xs font-semibold text-text">
        <Trans>战术示意</Trans>
      </header> : null}
      {selected === null || intent === null ? (
        <div className="grid min-h-0 flex-1 place-items-center px-5 text-center text-sm text-neutral-600">
          {selected === null ? <Trans>选择片段后显示路径与事件</Trans> : <Trans>这段素材没有可用的地图上下文</Trans>}
        </div>
      ) : !requested ? (
        <div className="grid flex-1 place-items-center">
          <Button variant="secondary" size="sm" onClick={() => setRequested(true)}><Trans>加载战术回放</Trans></Button>
        </div>
      ) : (
        <div className="relative min-h-0 flex-1 overflow-hidden bg-media">
          {mountedRadarSources.map((src) => (
            <img
              key={src}
              src={src}
              alt=""
              className="pointer-events-none absolute inset-0 z-0 size-full object-contain brightness-110 contrast-110 transition-opacity duration-75"
              style={{ opacity: displayed?.radarSrc === src ? 1 : 0 }}
              onLoad={() => {
                readyRadarSourcesRef.current.add(src);
                const scene = pendingRadarScenesRef.current.get(src);
                if (scene !== undefined && selectedSceneKeyRef.current === scene.sceneKey) setDisplayed(scene);
              }}
              onError={() => setFailedRadarSources((current) => current.includes(src) ? current : [...current, src])}
            />
          ))}
          {displayed === null && unavailableReason !== null ? (
            <div className="absolute inset-0 z-10 grid place-items-center bg-media px-5 text-center text-sm text-on-media-muted" role="status">
              {unavailableReason}
            </div>
          ) : displayed === null ? (
            <div className="absolute inset-0 z-10 grid place-items-center bg-media p-4" role="status" aria-busy="true">
              <span className="inline-flex items-center gap-2 rounded-full border border-media-divider bg-media/90 px-3 py-1.5 text-xs text-on-media-muted">
                <LoaderCircle className="size-3.5 animate-spin text-on-media" aria-hidden="true" />
                <Trans>正在读取战术图</Trans>
              </span>
            </div>
          ) : (
            <>
              <StableMapCanvas
                mapName={displayed.mapName}
                overviewTransform={displayed.transform}
                label={displayed.label}
                status={displayed.status}
                className="relative z-10 h-full min-h-0 bg-transparent [&>div]:p-0 [&_.blueprint]:aspect-square [&_.blueprint]:h-full [&_.blueprint]:w-auto [&_.blueprint]:max-h-full [&_.blueprint]:max-w-full [&_.blueprint]:bg-transparent [&_figcaption]:hidden"
                basemap={TRANSPARENT_MAP_BASEMAP}
              >
                {renderTacticalLayers}
              </StableMapCanvas>
              {displayed.sceneKey === candidate?.sceneKey ? null : (
                <span
                  role="status"
                  className="pointer-events-none absolute bottom-3 left-3 z-20 inline-flex items-center gap-1.5 rounded-full border border-media-divider bg-media/90 px-2.5 py-1 text-xs text-on-media"
                >
                  <LoaderCircle className="size-3 animate-spin" aria-hidden="true" />
                  <Trans>正在更新战术图</Trans>
                </span>
              )}
              <ul className="absolute inset-x-3 top-3 z-20 flex flex-wrap gap-2 rounded-sm border border-media-divider bg-media/95 p-2 text-xs text-on-media">
                <li className="flex items-center gap-2"><span className="size-3 rounded-full border-2 border-bg bg-accent-500" /><span>CT</span></li>
                <li className="flex items-center gap-2"><span className="size-3 rounded-full border-2 border-bg bg-warn" /><span>T</span></li>
                <li className="flex items-center gap-2"><span className="size-3 bg-fail" /><Trans>炸弹点</Trans></li>
                <li className="flex items-center gap-2"><Star className="size-3.5 text-warn" fill="currentColor" aria-hidden="true" /><Trans>事件</Trans></li>
              </ul>
            </>
          )}
        </div>
      )}
    </section>
  );
});
