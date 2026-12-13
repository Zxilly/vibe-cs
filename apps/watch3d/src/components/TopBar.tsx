import { useRef, useState, type FormEvent } from 'react';
import {
  AlertCircle,
  Check,
  ChevronDown,
  Download,
  FileVideo,
  FolderOpen,
  Radio,
  X,
} from 'lucide-react';
import { useWatchStore } from '../store/useWatchStore';
import { BRIDGE_USERSCRIPT_PATH } from '../types/bridge';
import {
  ACTIVE_DUTY_MAPS,
  CSTV_SOURCE_PRESETS,
  type CstvSourcePreset,
} from '../types/sandbox';

export function TopBar() {
  const [open, setOpen] = useState(false);

  const roomId = useWatchStore((s) => s.roomId);
  const cstvPreset = useWatchStore((s) => s.cstvPreset);
  const cstvUrl = useWatchStore((s) => s.cstvUrl);
  const selectedMapId = useWatchStore((s) => s.selectedMapId);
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
  const requestConnect = useWatchStore((s) => s.requestConnect);

  const demoInputRef = useRef<HTMLInputElement>(null);
  const videoInputRef = useRef<HTMLInputElement>(null);

  const currentMap = ACTIVE_DUTY_MAPS.find((m) => m.id === selectedMapId);
  const showToast = Boolean(errorMessage) || (
    Boolean(statusMessage) && !statusMessage.startsWith('就绪')
  );

  const handleSubmit = (event: FormEvent) => {
    event.preventDefault();
    requestConnect();
    setOpen(false);
  };

  return (
    <header className="pointer-events-none fixed top-5 left-5 z-30 flex flex-col items-start gap-2.5">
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
          className="pointer-events-auto watch3d-popover w-[328px] rounded-2xl p-4 text-xs text-white/85 flex flex-col gap-3"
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
            <span className="text-[11px] text-white/50">比赛地图</span>
            <select
              value={selectedMapId}
              onChange={(e) => setSelectedMapId(e.target.value)}
              aria-label="地图选择"
              className="w-full rounded-xl bg-[#1a1b1e] border border-white/10 px-3 py-2 text-white focus:border-white/30 focus:outline-none cursor-pointer"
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

      {/* Hidden inputs remain accessible even when drawer is closed */}
      {!open && (
        <>
          <input
            ref={demoInputRef}
            type="file"
            accept=".dem"
            className="hidden"
            onChange={(e) => setLocalDemoFile(e.target.files?.[0] ?? null)}
          />
          <input
            ref={videoInputRef}
            type="file"
            accept="video/*"
            className="hidden"
            onChange={(e) => setLocalVideoFile(e.target.files?.[0] ?? null)}
          />
        </>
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
  );
}
