import { useRef, type FormEvent } from 'react';
import {
  AlertCircle,
  CheckCircle2,
  Download,
  FileVideo,
  FolderOpen,
  Map as MapIcon,
  Radio,
  Tv,
} from 'lucide-react';
import { useWatchStore } from '../store/useWatchStore';
import { BRIDGE_USERSCRIPT_PATH } from '../types/bridge';
import {
  ACTIVE_DUTY_MAPS,
  CSTV_SOURCE_PRESETS,
  type CstvSourcePreset,
} from '../types/sandbox';

export function TopBar() {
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

  const handleSubmit = (event: FormEvent) => {
    event.preventDefault();
    requestConnect();
  };

  return (
    <header className="pointer-events-none fixed top-3 left-3 right-3 z-30 flex flex-wrap items-start justify-between gap-2">
      <div className="pointer-events-auto flex flex-col gap-2">
        <form
          onSubmit={handleSubmit}
          className="watch3d-glass flex flex-wrap items-center gap-2 rounded-2xl px-3 py-2 text-xs text-slate-200"
        >
          {/* Brand */}
          <div className="flex items-center gap-2 pr-2 border-r border-white/10">
            <span className="inline-flex h-2 w-2 rounded-full bg-emerald-400 shadow-[0_0_10px_#34d399]" />
            <span className="font-bold tracking-wider text-white text-sm">
              CS:WATCH <span className="text-emerald-400">3D</span>
            </span>
          </div>

          {/* Douyu Room ID */}
          <label className="flex items-center gap-1.5 rounded-lg bg-slate-900/75 px-2 py-1 border border-white/10 focus-within:border-emerald-400/60">
            <Tv className="h-3.5 w-3.5 text-amber-400 shrink-0" />
            <span className="text-slate-400 whitespace-nowrap">斗鱼</span>
            <input
              type="text"
              value={roomId}
              onChange={(e) => setRoomId(e.target.value.trim())}
              placeholder="房间号"
              aria-label="斗鱼房间号"
              className="w-20 bg-transparent text-slate-100 placeholder:text-slate-500 focus:outline-none font-mono"
            />
          </label>

          {/* CSTV Source Selector */}
          <label className="flex items-center gap-1.5 rounded-lg bg-slate-900/75 px-2 py-1 border border-white/10 focus-within:border-emerald-400/60">
            <Radio className="h-3.5 w-3.5 text-sky-400 shrink-0" />
            <select
              value={cstvPreset}
              onChange={(e) => setCstvPreset(e.target.value as CstvSourcePreset)}
              aria-label="CSTV 数据源"
              className="bg-transparent text-slate-100 focus:outline-none cursor-pointer pr-1"
            >
              <option value="singapore-a" className="bg-slate-900 text-slate-100">
                {CSTV_SOURCE_PRESETS['singapore-a'].label} (cstv.fragnet.net/a)
              </option>
              <option value="singapore-b" className="bg-slate-900 text-slate-100">
                {CSTV_SOURCE_PRESETS['singapore-b'].label} (cstv.fragnet.net/b)
              </option>
              <option value="custom" className="bg-slate-900 text-slate-100">
                自定义 CSTV URL
              </option>
              <option value="demo" className="bg-slate-900 text-slate-100">
                本地 .dem / 本地视频
              </option>
            </select>
          </label>

          {/* Map Selector (7 Active Duty Maps) */}
          <label className="flex items-center gap-1.5 rounded-lg bg-slate-900/75 px-2 py-1 border border-white/10 focus-within:border-emerald-400/60">
            <MapIcon className="h-3.5 w-3.5 text-emerald-400 shrink-0" />
            <select
              value={selectedMapId}
              onChange={(e) => setSelectedMapId(e.target.value)}
              aria-label="地图选择"
              className="bg-transparent text-slate-100 focus:outline-none cursor-pointer pr-1"
            >
              {ACTIVE_DUTY_MAPS.map((map) => (
                <option key={map.id} value={map.id} className="bg-slate-900 text-slate-100">
                  {map.name}
                </option>
              ))}
            </select>
          </label>

          <button
            type="submit"
            className="rounded-lg bg-emerald-500/90 hover:bg-emerald-400 text-slate-950 font-semibold px-3 py-1 transition-colors cursor-pointer"
          >
            连接
          </button>

          {/* Tampermonkey Bridge Status Pill */}
          {bridgeConnected ? (
            <div
              className="inline-flex items-center gap-1.5 rounded-full bg-emerald-500/15 border border-emerald-400/35 px-2.5 py-1 text-emerald-300"
              title={`Tampermonkey Bridge 已连接${bridgeVersion ? ` v${bridgeVersion}` : ''}`}
            >
              <CheckCircle2 className="h-3.5 w-3.5" />
              <span>桥接已连接{bridgeVersion ? ` v${bridgeVersion}` : ''}</span>
            </div>
          ) : (
            <a
              href={BRIDGE_USERSCRIPT_PATH}
              target="_blank"
              rel="noopener noreferrer"
              className="inline-flex items-center gap-1.5 rounded-full bg-amber-500/15 hover:bg-amber-500/25 border border-amber-400/40 px-2.5 py-1 text-amber-200 transition-colors"
              title="点击安装 Tampermonkey 桥接脚本以解除斗鱼/CSTV 跨域限制"
            >
              <Download className="h-3.5 w-3.5" />
              <span>安装桥接脚本</span>
            </a>
          )}
        </form>

        {/* Secondary row for Custom CSTV URL or Local .dem / Video file pickers */}
        {cstvPreset === 'custom' && (
          <div className="watch3d-glass flex items-center gap-2 rounded-xl px-3 py-1.5 text-xs">
            <span className="text-slate-400 whitespace-nowrap">CSTV 地址</span>
            <input
              type="url"
              value={cstvUrl}
              onChange={(e) => setCstvUrl(e.target.value)}
              placeholder="https://cstv.example.com/broadcast"
              className="w-80 bg-slate-900/80 rounded-md px-2 py-1 text-slate-100 placeholder:text-slate-500 border border-white/10 focus:border-emerald-400/60 focus:outline-none font-mono"
            />
          </div>
        )}

        {cstvPreset === 'demo' && (
          <div className="watch3d-glass flex flex-wrap items-center gap-2 rounded-xl px-3 py-1.5 text-xs">
            <input
              ref={demoInputRef}
              type="file"
              accept=".dem"
              className="hidden"
              onChange={(e) => setLocalDemoFile(e.target.files?.[0] ?? null)}
            />
            <button
              type="button"
              onClick={() => demoInputRef.current?.click()}
              className="inline-flex items-center gap-1.5 rounded-lg bg-slate-800/90 hover:bg-slate-700/90 border border-white/10 px-2.5 py-1 text-slate-100 transition-colors cursor-pointer"
            >
              <FolderOpen className="h-3.5 w-3.5 text-sky-400" />
              <span>{localDemoFile ? `Demo: ${localDemoFile.name}` : '选择本地 .dem'}</span>
            </button>

            <input
              ref={videoInputRef}
              type="file"
              accept="video/*"
              className="hidden"
              onChange={(e) => setLocalVideoFile(e.target.files?.[0] ?? null)}
            />
            <button
              type="button"
              onClick={() => videoInputRef.current?.click()}
              className="inline-flex items-center gap-1.5 rounded-lg bg-slate-800/90 hover:bg-slate-700/90 border border-white/10 px-2.5 py-1 text-slate-100 transition-colors cursor-pointer"
            >
              <FileVideo className="h-3.5 w-3.5 text-amber-400" />
              <span>{localVideoFile ? `视频: ${localVideoFile.name}` : '选择本地视频'}</span>
            </button>
          </div>
        )}
        {/* Status / error toast flows cleanly below the top bar without overlapping any secondary row or dock */}
        {(errorMessage || statusMessage) && (
          <div className="pointer-events-none max-w-md">
            {errorMessage ? (
              <div className="watch3d-glass flex items-center gap-2 rounded-xl border-rose-500/40 bg-rose-950/70 px-3 py-1.5 text-xs text-rose-200">
                <AlertCircle className="h-4 w-4 shrink-0 text-rose-400" />
                <span>{errorMessage}</span>
              </div>
            ) : (
              <div className="inline-block rounded-lg bg-slate-950/65 border border-white/10 px-2.5 py-1 text-[11px] text-slate-400 backdrop-blur-md">
                {statusMessage}
              </div>
            )}
          </div>
        )}
      </div>
    </header>
  );
}
