import type { RefObject } from 'react';
import { useWatchStore } from '../store/useWatchStore';

export interface ViewportStageProps {
  canvasContainerRef: RefObject<HTMLDivElement | null>;
  videoRef: RefObject<HTMLVideoElement | null>;
  rendererMounted: boolean;
}

export function ViewportStage({
  canvasContainerRef,
  videoRef,
  rendererMounted,
}: ViewportStageProps) {
  const selectedMapId = useWatchStore((s) => s.selectedMapId);

  return (
    <main className="fixed inset-0 z-0 overflow-hidden bg-[#05080f] select-none">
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
          <div
            className="absolute inset-0 opacity-25"
            style={{
              backgroundImage:
                'radial-gradient(circle at 50% 42%, rgba(16, 185, 129, 0.16), transparent 52%), linear-gradient(to right, rgba(148, 163, 184, 0.08) 1px, transparent 1px), linear-gradient(to bottom, rgba(148, 163, 184, 0.08) 1px, transparent 1px)',
              backgroundSize: '100% 100%, 48px 48px, 48px 48px',
            }}
          />
          <div className="relative flex flex-col items-center gap-2 text-center px-6">
            <span className="font-mono text-[11px] uppercase tracking-[0.28em] text-emerald-400/80">
              {selectedMapId}
            </span>
            <p className="text-sm text-slate-400">
              3D 沙盒渲染视口已就绪 — 鼠标拖动自由环视，滚轮缩放
            </p>
          </div>
        </div>
      )}
    </main>
  );
}
