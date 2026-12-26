import { useEffect, useRef, useState } from 'react';
import { AlertCircle, ChevronDown, Download, ExternalLink, HelpCircle, X } from 'lucide-react';
import { PageSignal, SourcePanel } from './SourcePanel';
import { useWatchStore } from '../store/useWatchStore';
import { BRIDGE_LATEST_VERSION, BRIDGE_USERSCRIPT_PATH } from '../types/bridge';
import { ACTIVE_DUTY_MAPS } from '../types/sandbox';

export function TopBar({ hosted }: { hosted: boolean }) {
  const [open, setOpen] = useState(false);
  const [guideOpen, setGuideOpen] = useState(false);
  const [guideDismissed, setGuideDismissed] = useState(false);

  const video = useWatchStore(s => s.sources.video);
  const selectedMapId = useWatchStore((s) => s.selectedMapId);
  const bridgeConnected = useWatchStore((s) => s.bridgeConnected);
  const bridgeVersion = useWatchStore((s) => s.bridgeVersion);
  const statusMessage = useWatchStore((s) => s.statusMessage);
  const errorMessage = useWatchStore((s) => s.errorMessage);

  const headerRef = useRef<HTMLElement>(null);
  const guideRef = useRef<HTMLElement>(null);

  useEffect(() => {
    if (!open && !guideOpen) return;
    const onKeyDown = (event: KeyboardEvent) => {
      if (event.key !== 'Escape') return;
      event.preventDefault();
      if (guideOpen) setGuideOpen(false);
      else setOpen(false);
    };
    const onPointerDown = (event: PointerEvent) => {
      const target = event.target as Node | null;
      if (target === null) return;
      if (open && headerRef.current && !headerRef.current.contains(target)) {
        setOpen(false);
      }
      if (guideOpen && guideRef.current && !guideRef.current.contains(target)) {
        setGuideOpen(false);
      }
    };
    window.addEventListener('keydown', onKeyDown);
    window.addEventListener('pointerdown', onPointerDown);
    return () => {
      window.removeEventListener('keydown', onKeyDown);
      window.removeEventListener('pointerdown', onPointerDown);
    };
  }, [open, guideOpen]);

  const currentMap = ACTIVE_DUTY_MAPS.find((m) => m.id === selectedMapId);
  const showToast = Boolean(errorMessage) || (
    Boolean(statusMessage) && !statusMessage.startsWith('就绪')
  );

  return (
    <>
      <header ref={headerRef} className="pointer-events-none fixed top-5 left-5 z-40 max-md:top-3 max-md:left-3 flex max-w-[calc(100vw-40px)] flex-col items-start gap-2.5">
      {/* Minimal spatial brand + source trigger pill */}
      <button
        type="button"
        disabled={hosted && !video}
        onClick={() => setOpen((v) => !v)}
        aria-expanded={open}
        aria-label="打开信号源与地图设置"
        className="pointer-events-auto watch3d-glass flex items-center gap-2.5 rounded-full px-3.5 py-2 text-xs text-white/90 hover:bg-white/10 transition-colors cursor-pointer"
      >
        <span className="inline-flex h-2 w-2 rounded-full bg-red-500" />
        <span className="font-semibold tracking-tight text-white">CS Watch</span>
        <span className="text-white/25">/</span>
        <span className="text-white/70">{currentMap?.shortName ?? selectedMapId}</span>
        <ChevronDown
          className={`h-3.5 w-3.5 text-white/45 transition-transform ${open ? 'rotate-180' : ''}`}
        />
      </button>

      {open && <SourcePanel key={video?.kind === 'host' ? video.source.url : ''} close={() => setOpen(false)} />}
      {!open && video?.kind === 'host' && <PageSignal key={video.source.url} video={video} />}

      {/* Quiet status / error pill */}
      {showToast && (
        <div className="pointer-events-none max-w-sm">
          {errorMessage ? (
            <div className="watch3d-glass flex items-center gap-2 rounded-full px-3 py-1.5 text-[11px] text-red-300 border-red-500/30">
              <AlertCircle className="h-3.5 w-3.5 shrink-0 text-red-400" />
              <span>{errorMessage}</span>
            </div>
          ) : (
            <div className="watch3d-glass rounded-full px-3 py-1 text-[11px] text-white/65">
              {statusMessage}
            </div>
          )}
        </div>
      )}
      </header>

      {/* Explicit Tampermonkey bridge installation / upgrade guide (top-right) */}
      {(!bridgeConnected || bridgeVersion !== BRIDGE_LATEST_VERSION) && !hosted && video?.kind !== 'online' && !guideDismissed && (
        <aside ref={guideRef} className="pointer-events-none fixed top-5 right-5 z-30 max-md:top-3 max-md:right-3 flex flex-col items-end gap-2 max-w-[calc(100vw-2.5rem)]">
          <div className="pointer-events-auto watch3d-glass flex flex-wrap items-center gap-2 rounded-full pl-3.5 pr-2 py-1.5 text-xs text-white/85">
            <span className="inline-flex h-2 w-2 rounded-full bg-amber-400 shrink-0" />
            <span className="text-white/80 max-[880px]:hidden">
              {bridgeConnected
                ? `油猴脚本有更新 (${bridgeVersion ?? '旧版'} → v${BRIDGE_LATEST_VERSION}) · 支持在线回放与 Demo 同步`
                : '安装油猴脚本可同步回放、连接斗鱼和 CSTV'}
            </span>
            <a
              href={BRIDGE_USERSCRIPT_PATH}
              target="_blank"
              rel="noopener noreferrer"
              className="inline-flex items-center gap-1.5 rounded-full bg-white hover:bg-white/90 px-3 py-1 text-[11px] font-medium text-black transition-colors max-md:hidden"
            >
              <Download className="h-3 w-3" />
              {bridgeConnected ? `更新脚本 v${BRIDGE_LATEST_VERSION}` : '安装油猴脚本'}
            </a>
            <button
              type="button"
              onClick={() => setGuideOpen((v) => !v)}
              aria-expanded={guideOpen}
              className="inline-flex items-center gap-1 rounded-full bg-white/8 hover:bg-white/15 px-2.5 py-1 text-[11px] text-white/75 hover:text-white transition-colors cursor-pointer"
            >
              <HelpCircle className="h-3 w-3" />
              <span className="hidden md:inline">步骤</span>
              <span className="md:hidden">{bridgeConnected ? '更新' : '安装'}脚本</span>
            </button>
            <button
              type="button"
              onClick={() => setGuideDismissed(true)}
              aria-label="暂时隐藏安装提示"
              className="rounded-full p-1 text-white/40 hover:text-white hover:bg-white/10 transition-colors cursor-pointer"
            >
              <X className="h-3.5 w-3.5" />
            </button>
          </div>

          {guideOpen && (
            <div className="pointer-events-auto watch3d-popover w-[332px] max-w-full max-h-[calc(100dvh-80px)] overflow-y-auto rounded-2xl p-4 text-xs text-white/80 flex flex-col gap-2.5">
              <div className="flex items-center justify-between">
                <span className="text-[13px] font-medium text-white">3 步安装油猴桥接脚本</span>
                <button
                  type="button"
                  onClick={() => setGuideOpen(false)}
                  aria-label="关闭安装步骤"
                  className="rounded-full p-1 text-white/45 hover:text-white hover:bg-white/10 transition-colors cursor-pointer"
                >
                  <X className="h-3.5 w-3.5" />
                </button>
              </div>
              <ol className="flex flex-col gap-2 text-[11px] leading-relaxed text-white/70 list-decimal pl-4">
                <li>
                  在浏览器安装{' '}
                  <a
                    href="https://www.tampermonkey.net/"
                    target="_blank"
                    rel="noopener noreferrer"
                    className="inline-flex items-center gap-0.5 text-white underline underline-offset-2 hover:text-white/85"
                  >
                    Tampermonkey (篡改猴)
                    <ExternalLink className="h-2.5 w-2.5" />
                  </a>{' '}
                  扩展并启用（Chrome / Edge 需在扩展管理页开启“允许用户脚本”或开发者模式）。
                </li>
                <li>
                  <a href={BRIDGE_USERSCRIPT_PATH} target="_blank" rel="noopener noreferrer" className="text-white underline">安装油猴脚本</a>，在弹出的 Tampermonkey 页面点击「安装」。
                </li>
                <li>
                  刷新后，在本页左上角选择信号源，或在 B 站、YouTube、Twitch、斗鱼的观看页点击 Watch3D。
                </li>
              </ol>
            </div>
          )}
        </aside>
      )}
    </>
  );
}
