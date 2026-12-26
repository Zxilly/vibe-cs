import { useLingui } from '@lingui/react/macro';
import type { ReactNode, RefObject } from 'react';
import { useWatchStore } from '../store/useWatchStore';

interface ViewportStageProps {
  children: ReactNode;
  canvasContainerRef: RefObject<HTMLDivElement | null>;
  rendererMounted: boolean;
  onRetryMap: () => void;
}

function formatMB(bytes: number): string {
  return `${(bytes / (1024 * 1024)).toFixed(1)} MB`;
}

export function ViewportStage({
  children,
  canvasContainerRef,
  rendererMounted,
  onRetryMap,
}: ViewportStageProps) {
  const { t } = useLingui();
  const selectedMapId = useWatchStore((s) => s.selectedMapId);
  const mapLoadProgress = useWatchStore((s) => s.mapLoadProgress);
  const pov = useWatchStore(s => !!s.povId);

  return (
    <main className="watch-stage" data-pov={pov || undefined}>
      {/* Fullscreen Three.js / WebGL mount point */}
      <div ref={canvasContainerRef} className="h-full w-full" />
      {children}

      {/* Lightweight ambient placeholder shown only before Three.js renderer mounts */}
      {!rendererMounted && (
        <div className="pointer-events-none absolute inset-0 flex items-center justify-center">
          <div className="relative flex flex-col items-center gap-2 text-center px-6">
            <span className="font-mono text-[11px] uppercase tracking-[0.28em] text-white/45">
              {selectedMapId}
            </span>
            <p className="text-sm text-white/40">
              {t`正在初始化 3D 沙盘…`}
            </p>
          </div>
        </div>
      )}

      {mapLoadProgress?.phase === 'error' ? (
        <div role="alert" className="watch3d-glass absolute left-1/2 top-1/2 z-20 w-[min(90vw,360px)] -translate-x-1/2 -translate-y-1/2 rounded-2xl p-4 text-sm text-white">
          <p className="font-semibold">{t`${mapLoadProgress.mapName} 加载失败`}</p>
          <p className="my-2 text-xs leading-5 text-white/75">
            {mapLoadProgress.emptyHost
              ? t`地图文件返回空响应。如果 IDM 接管了下载，请将 ${mapLoadProgress.emptyHost} 加入自动下载例外列表。`
              : t`请检查网络连接后重试。`}
          </p>
          <button type="button" className="rounded-lg bg-white px-3 py-1.5 text-xs font-medium text-black hover:bg-white/85" onClick={onRetryMap}>
            {t`重试加载`}
          </button>
        </div>
      ) : mapLoadProgress && (
        <div className="pointer-events-none absolute bottom-[18%] left-1/2 -translate-x-1/2 z-20">
          <div className="watch3d-glass flex flex-col gap-1.5 rounded-2xl px-4 py-2.5 min-w-[240px]">
            <div className="flex items-center justify-between gap-4 text-[11px] text-white/80">
              <span>
                {mapLoadProgress.phase === 'manifest'
                  ? t`准备加载 ${mapLoadProgress.mapName}...`
                  : mapLoadProgress.phase === 'decoding'
                    ? t`解码 ${mapLoadProgress.mapName} 贴图与几何...`
                    : t`下载 ${mapLoadProgress.mapName}`}
              </span>
              <span className="font-mono tabular-nums text-white/60">
                {mapLoadProgress.phase === 'downloading' && mapLoadProgress.totalBytes > 0
                  ? `${mapLoadProgress.percent}% · ${formatMB(mapLoadProgress.loadedBytes)} / ${formatMB(mapLoadProgress.totalBytes)}`
                  : `${mapLoadProgress.percent}%`}
              </span>
            </div>
            <div className="h-1 w-full overflow-hidden rounded-full bg-white/12">
              <div
                className="h-full rounded-full bg-white/85 transition-[width] duration-150 ease-out"
                style={{
                  width: `${mapLoadProgress.phase === 'manifest' ? 6 : Math.max(4, mapLoadProgress.percent)}%`,
                }}
              />
            </div>
          </div>
        </div>
      )}
    </main>
  );
}
