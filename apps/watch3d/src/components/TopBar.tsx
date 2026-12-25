import { useEffect, useRef, useState, type FormEvent } from 'react';
import {
  AlertCircle,
  Check,
  ChevronDown,
  Download,
  ExternalLink,
  FileVideo,
  FolderOpen,
  HelpCircle,
  Radio,
  X,
} from 'lucide-react';
import { useWatchStore } from '../store/useWatchStore';
import { BRIDGE_LATEST_VERSION, BRIDGE_USERSCRIPT_PATH } from '../types/bridge';
import {
  ACTIVE_DUTY_MAPS,
  CSTV_SOURCE_PRESETS,
  type CstvSourcePreset,
} from '../types/sandbox';

export function TopBar({ onConnect }: { readonly onConnect: () => void }) {
  const [open, setOpen] = useState(false);
  const [guideOpen, setGuideOpen] = useState(false);
  const [guideDismissed, setGuideDismissed] = useState(false);

  const roomId = useWatchStore((s) => s.roomId);
  const cstvPreset = useWatchStore((s) => s.cstvPreset);
  const cstvUrl = useWatchStore((s) => s.cstvUrl);
  const selectedMapId = useWatchStore((s) => s.selectedMapId);
  const followsMatch = useWatchStore(s => s.currentFrame?.score.mapName?.trim().toLowerCase() === s.selectedMapId);
  const bridgeConnected = useWatchStore((s) => s.bridgeConnected);
  const bridgeVersion = useWatchStore((s) => s.bridgeVersion);
  const localDemoFile = useWatchStore((s) => s.localDemoFile);
  const localVideoFile = useWatchStore((s) => s.localVideoFile);
  const statusMessage = useWatchStore((s) => s.statusMessage);
  const errorMessage = useWatchStore((s) => s.errorMessage);

  const setRoomId = useWatchStore((s) => s.setRoomId);
  const setCstvPreset = useWatchStore((s) => s.setCstvPreset);
  const setCstvUrl = useWatchStore((s) => s.setCstvUrl);
  const setSelectedMapId = useWatchStore((s) => s.setSelectedMapId);
  const setLocalDemoFile = useWatchStore((s) => s.setLocalDemoFile);
  const setLocalVideoFile = useWatchStore((s) => s.setLocalVideoFile);

  const headerRef = useRef<HTMLElement>(null);
  const guideRef = useRef<HTMLElement>(null);
  const demoInputRef = useRef<HTMLInputElement>(null);
  const videoInputRef = useRef<HTMLInputElement>(null);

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

  const handleSubmit = (event: FormEvent) => {
    event.preventDefault();
    onConnect();
    setOpen(false);
  };

  return (
    <>
      <header ref={headerRef} className="pointer-events-none fixed top-5 left-5 z-40 max-md:top-3 max-md:left-3 flex flex-col items-start gap-2.5">
      {/* Minimal spatial brand + source trigger pill */}
      <button
        type="button"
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

      {/* Spatial source drawer (YouTube VR calm dark card) */}
      {open && (
        <form
          onSubmit={handleSubmit}
          className="pointer-events-auto watch3d-popover w-[328px] max-w-[calc(100vw-24px)] max-h-[calc(100dvh-80px)] overflow-y-auto rounded-2xl p-4 text-xs text-white/85 flex flex-col gap-3"
        >
          <div className="flex items-center justify-between">
            <span className="text-[13px] font-medium text-white">直播源与沙盘</span>
            <button
              type="button"
              onClick={() => setOpen(false)}
              aria-label="关闭面板"
              className="rounded-full p-1 text-white/45 hover:text-white hover:bg-white/10 transition-colors cursor-pointer"
            >
              <X className="h-3.5 w-3.5" />
            </button>
          </div>

          {/* Douyu room */}
          <label className="flex flex-col gap-1">
            <span className="text-[11px] text-white/50">斗鱼房间号</span>
            <input
              type="text"
              value={roomId}
              onChange={(e) => setRoomId(e.target.value.trim())}
              placeholder="例如 6657（留空仅看沙盘）"
              aria-label="斗鱼房间号"
              className="w-full rounded-xl bg-white/6 border border-white/10 px-3 py-2 text-white placeholder:text-white/30 focus:border-white/30 focus:outline-none font-mono"
            />
          </label>

          {/* CSTV source */}
          <label className="flex flex-col gap-1">
            <span className="text-[11px] text-white/50">CSTV 数据源</span>
            <select
              value={cstvPreset}
              onChange={(e) => setCstvPreset(e.target.value as CstvSourcePreset)}
              aria-label="CSTV 数据源"
              className="w-full rounded-xl bg-[#1a1b1e] border border-white/10 px-3 py-2 text-white focus:border-white/30 focus:outline-none cursor-pointer"
            >
              <option value="singapore-a">
                {CSTV_SOURCE_PRESETS['singapore-a'].label} (cstv.fragnet.net/a)
              </option>
              <option value="singapore-b">
                {CSTV_SOURCE_PRESETS['singapore-b'].label} (cstv.fragnet.net/b)
              </option>
              <option value="custom">自定义 CSTV URL</option>
              <option value="demo">本地 .dem / 本地视频</option>
            </select>
          </label>

          {cstvPreset === 'custom' && (
            <label className="flex flex-col gap-1">
              <span className="text-[11px] text-white/50">CSTV 地址</span>
              <input
                type="url"
                value={cstvUrl}
                onChange={(e) => setCstvUrl(e.target.value)}
                placeholder="https://cstv.fragnet.net/a"
                className="w-full rounded-xl bg-white/6 border border-white/10 px-3 py-2 text-white placeholder:text-white/30 focus:border-white/30 focus:outline-none font-mono"
              />
            </label>
          )}

          {cstvPreset === 'demo' && (
            <div className="grid grid-cols-2 gap-2">
              <input
                ref={demoInputRef}
                type="file"
                accept=".dem"
                className="hidden"
                onChange={(e) => {
                  setLocalDemoFile(e.target.files?.[0] ?? null);
                  setOpen(false);
                }}
              />
              <button
                type="button"
                onClick={() => demoInputRef.current?.click()}
                className="flex items-center justify-center gap-1.5 rounded-xl bg-white/8 hover:bg-white/14 border border-white/10 px-2.5 py-2 text-white/90 transition-colors cursor-pointer truncate"
              >
                <FolderOpen className="h-3.5 w-3.5 shrink-0 text-white/70" />
                <span className="truncate">{localDemoFile ? localDemoFile.name : '选择 .dem'}</span>
              </button>

              <input
                ref={videoInputRef}
                type="file"
                accept="video/*"
                className="hidden"
                onChange={(e) => {
                  setLocalVideoFile(e.target.files?.[0] ?? null);
                  setOpen(false);
                }}
              />
              <button
                type="button"
                onClick={() => videoInputRef.current?.click()}
                className="flex items-center justify-center gap-1.5 rounded-xl bg-white/8 hover:bg-white/14 border border-white/10 px-2.5 py-2 text-white/90 transition-colors cursor-pointer truncate"
              >
                <FileVideo className="h-3.5 w-3.5 shrink-0 text-white/70" />
                <span className="truncate">{localVideoFile ? localVideoFile.name : '选择视频'}</span>
              </button>
            </div>
          )}

          {/* Map selector */}
          <label className="flex flex-col gap-1">
            <span className="text-[11px] text-white/50">{followsMatch ? '比赛地图 · 跟随比赛' : '比赛地图'}</span>
            <select
              value={selectedMapId}
              disabled={followsMatch}
              onChange={(e) => setSelectedMapId(e.target.value)}
              aria-label="地图选择"
              className="w-full rounded-xl bg-[#1a1b1e] border border-white/10 px-3 py-2 text-white focus:border-white/30 focus:outline-none cursor-pointer disabled:cursor-default"
            >
              {ACTIVE_DUTY_MAPS.map((map) => (
                <option key={map.id} value={map.id}>
                  {map.name}
                </option>
              ))}
            </select>
          </label>

          {/* Actions + Bridge status */}
          <div className="flex items-center justify-between pt-1">
            {bridgeConnected ? (
              <span className="inline-flex items-center gap-1.5 text-[11px] text-white/60">
                <Check className="h-3.5 w-3.5 text-white/80" />
                油猴桥接已连接{bridgeVersion ? ` v${bridgeVersion}` : ''}
              </span>
            ) : (
              <a
                href={BRIDGE_USERSCRIPT_PATH}
                target="_blank"
                rel="noopener noreferrer"
                className="inline-flex items-center gap-1.5 text-[11px] text-white/60 hover:text-white transition-colors"
              >
                <Download className="h-3.5 w-3.5" />
                安装油猴桥接脚本
              </a>
            )}

            <button
              type="submit"
              className="inline-flex items-center gap-1.5 rounded-full bg-white hover:bg-white/90 text-black font-medium px-4 py-1.5 transition-colors cursor-pointer"
            >
              <Radio className="h-3.5 w-3.5" />
              连接
            </button>
          </div>
        </form>
      )}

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
      {(!bridgeConnected || bridgeVersion !== BRIDGE_LATEST_VERSION) && !guideDismissed && (
        <aside ref={guideRef} className="pointer-events-none fixed top-5 right-5 z-30 max-md:top-3 max-md:right-3 flex flex-col items-end gap-2 max-w-[calc(100vw-2.5rem)]">
          <div className="pointer-events-auto watch3d-glass flex flex-wrap items-center gap-2 rounded-full pl-3.5 pr-2 py-1.5 text-xs text-white/85">
            <span className="inline-flex h-2 w-2 rounded-full bg-amber-400 shrink-0" />
            <span className="text-white/80 max-[880px]:hidden">
              {bridgeConnected
                ? `油猴脚本有更新 (${bridgeVersion ?? '旧版'} → v${BRIDGE_LATEST_VERSION}) · 修复斗鱼直播 CDN 重定向`
                : '未检测到油猴脚本 · 安装后可看斗鱼直播与 CSTV'}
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
                  回到本页刷新即可自动连接斗鱼直播流与新加坡 Major CSTV，此提示将自动消失。
                </li>
              </ol>
            </div>
          )}
        </aside>
      )}
    </>
  );
}
