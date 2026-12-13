import type { RefObject } from 'react';
import { useWatchStore } from '../store/useWatchStore';

export interface ViewportStageProps {
  canvasContainerRef: RefObject<HTMLDivElement | null>;
  videoRef: RefObject<HTMLVideoElement | null>;
  rendererMounted: boolean;
}

function formatMB(bytes: number): string {
  return `${(bytes / (1024 * 1024)).toFixed(1)} MB`;
}

export function ViewportStage({
  canvasContainerRef,
  videoRef,
  rendererMounted,
}: ViewportStageProps) {
  const selectedMapId = useWatchStore((s) => s.selectedMapId);
  const mapLoadProgress = useWatchStore((s) => s.mapLoadProgress);

  return (
    <main className="fixed inset-0 z-0 overflow-hidden bg-[#090a0c] select-none">
      {/* Hidden video element bound to WebGL cinema screen texture by the renderer */}
      <video
        ref={videoRef}
        playsInline
        crossOrigin="anonymous"
        className="pointer-events-none fixed h-px w-px opacity-0"
      />

      {/* Fullscreen Three.js / WebGL mount point */}
      <div ref={canvasContainerRef} className="h-full w-full" />

      {/* Lightweight ambient placeholder shown only before Three.js renderer mounts */}
      {!rendererMounted && (
        <div className="pointer-events-none fixed inset-0 flex items-center justify-center">
          <div className="relative flex flex-col items-center gap-2 text-center px-6">
            <span className="font-mono text-[11px] uppercase tracking-[0.28em] text-white/45">
              {selectedMapId}
            </span>
            <p className="text-sm text-white/40">
              正在初始化 3D 沙盘...
            </p>
          </div>
        </div>
      )}

      {/* Minimal YouTube-VR style map download & decode progress pill */}
      {mapLoadProgress && (
        <div className="pointer-events-none fixed bottom-32 left-1/2 -translate-x-1/2 z-20">
          <div className="watch3d-glass flex flex-col gap-1.5 rounded-2xl px-4 py-2.5 min-w-[240px]">
            <div className="flex items-center justify-between gap-4 text-[11px] text-white/80">
              <span>
                {mapLoadProgress.phase === 'manifest'
                  ? `准备加载 ${mapLoadProgress.mapName}...`
                  : mapLoadProgress.phase === 'decoding'
                    ? `解码 ${mapLoadProgress.mapName} 贴图与几何...`
                    : `下载 ${mapLoadProgress.mapName}`}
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
