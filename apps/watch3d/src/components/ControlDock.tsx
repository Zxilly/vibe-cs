import {
  Box,
  Compass,
  Eye,
  Layers,
  Lock,
  Monitor,
  Pause,
  Play,
  RotateCcw,
  Tag,
  Unlock,
  Volume2,
  VolumeX,
} from 'lucide-react';
import { useWatchStore } from '../store/useWatchStore';
import type { CameraPreset } from '../types/sandbox';

function formatRoundClock(seconds: number): string {
  const clamped = Math.max(0, Math.floor(seconds));
  const mins = Math.floor(clamped / 60);
  const secs = clamped % 60;
  return `${mins}:${secs.toString().padStart(2, '0')}`;
}

const CAMERA_PRESETS: ReadonlyArray<{
  id: CameraPreset;
  label: string;
  Icon: typeof Monitor;
}> = [
  { id: 'stream', label: '抬头看直播', Icon: Monitor },
  { id: 'sandbox', label: '低头看沙盒', Icon: Box },
  { id: 'free', label: '自由视角', Icon: Compass },
];

export function ControlDock() {
  const isPlaying = useWatchStore((s) => s.isPlaying);
  const videoDelaySec = useWatchStore((s) => s.videoDelaySec);
  const syncOffsetMs = useWatchStore((s) => s.syncOffsetMs);
  const syncLocked = useWatchStore((s) => s.syncLocked);
  const matchScore = useWatchStore((s) => s.matchScore);
  const cameraPreset = useWatchStore((s) => s.cameraPreset);
  const showLabels = useWatchStore((s) => s.showLabels);
  const showSightlines = useWatchStore((s) => s.showSightlines);
  const roofCutEnabled = useWatchStore((s) => s.roofCutEnabled);
  const volume = useWatchStore((s) => s.volume);
  const isMuted = useWatchStore((s) => s.isMuted);

  const togglePlaying = useWatchStore((s) => s.togglePlaying);
  const setVideoDelaySec = useWatchStore((s) => s.setVideoDelaySec);
  const nudgeVideoDelay = useWatchStore((s) => s.nudgeVideoDelay);
  const toggleSyncLock = useWatchStore((s) => s.toggleSyncLock);
  const setCameraPreset = useWatchStore((s) => s.setCameraPreset);
  const toggleLabels = useWatchStore((s) => s.toggleLabels);
  const toggleSightlines = useWatchStore((s) => s.toggleSightlines);
  const toggleRoofCut = useWatchStore((s) => s.toggleRoofCut);
  const setVolume = useWatchStore((s) => s.setVolume);
  const toggleMuted = useWatchStore((s) => s.toggleMuted);
  const requestCameraReset = useWatchStore((s) => s.requestCameraReset);

  return (
    <footer className="pointer-events-none fixed bottom-4 left-3 right-3 z-30 flex justify-center">
      <div className="pointer-events-auto watch3d-glass flex flex-wrap items-center justify-center gap-x-3 gap-y-2 rounded-2xl px-3.5 py-2 text-xs text-slate-200 max-w-full">
        {/* Play / Pause */}
        <button
          type="button"
          onClick={togglePlaying}
          aria-label={isPlaying ? '暂停' : '播放'}
          className="inline-flex h-8 w-8 items-center justify-center rounded-xl bg-emerald-500/90 hover:bg-emerald-400 text-slate-950 transition-colors cursor-pointer shrink-0"
        >
          {isPlaying ? <Pause className="h-4 w-4" /> : <Play className="h-4 w-4 ml-0.5" />}
        </button>

        {/* Live Delay & Time-Shift Scrubber */}
        <div className="flex items-center gap-1.5 border-r border-white/10 pr-3">
          <span
            className="font-mono text-[11px] text-emerald-300 w-20 text-right tabular-nums"
            title={`同步偏移: ${syncOffsetMs >= 0 ? '+' : ''}${syncOffsetMs}ms`}
          >
            延迟 -{videoDelaySec.toFixed(0)}s
          </span>

          <button
            type="button"
            onClick={() => nudgeVideoDelay(10)}
            className="rounded-md bg-slate-800/80 hover:bg-slate-700/80 border border-white/10 px-1.5 py-1 text-[11px] font-mono text-slate-300 cursor-pointer"
            title="延后 10 秒"
          >
            -10s
          </button>
          <button
            type="button"
            onClick={() => nudgeVideoDelay(1)}
            className="rounded-md bg-slate-800/80 hover:bg-slate-700/80 border border-white/10 px-1.5 py-1 text-[11px] font-mono text-slate-300 cursor-pointer"
            title="延后 1 秒"
          >
            -1s
          </button>

          <input
            type="range"
            min={0}
            max={180}
            step={1}
            value={videoDelaySec}
            onChange={(e) => setVideoDelaySec(Number(e.target.value))}
            aria-label="直播时移延迟"
            className="watch3d-range w-24"
          />

          <button
            type="button"
            onClick={() => nudgeVideoDelay(-1)}
            className="rounded-md bg-slate-800/80 hover:bg-slate-700/80 border border-white/10 px-1.5 py-1 text-[11px] font-mono text-slate-300 cursor-pointer"
            title="提前 1 秒"
          >
            +1s
          </button>
          <button
            type="button"
            onClick={() => nudgeVideoDelay(-10)}
            className="rounded-md bg-slate-800/80 hover:bg-slate-700/80 border border-white/10 px-1.5 py-1 text-[11px] font-mono text-slate-300 cursor-pointer"
            title="提前 10 秒"
          >
            +10s
          </button>

          <button
            type="button"
            onClick={toggleSyncLock}
            className={`inline-flex items-center gap-1 rounded-lg px-2 py-1 border transition-colors cursor-pointer ${
              syncLocked
                ? 'bg-emerald-500/20 border-emerald-400/40 text-emerald-200'
                : 'bg-slate-800/70 border-white/10 text-slate-400 hover:text-slate-200'
            }`}
            title="锁定/解锁基于击杀与雷包事件的音画-沙盒自动对齐"
          >
            {syncLocked ? <Lock className="h-3.5 w-3.5" /> : <Unlock className="h-3.5 w-3.5" />}
            <span>事件对齐</span>
          </button>
        </div>

        {/* Live Match Score */}
        <div className="flex items-center gap-2 border-r border-white/10 pr-3 font-mono tabular-nums">
          <div className="flex items-center gap-1.5 rounded-lg bg-slate-900/80 border border-white/10 px-2.5 py-1">
            <span className="text-sky-400 font-semibold">{matchScore.ctName}</span>
            <span className="text-sm font-bold text-sky-300">{matchScore.ctScore}</span>
            <span className="text-slate-500">:</span>
            <span className="text-sm font-bold text-amber-300">{matchScore.tScore}</span>
            <span className="text-amber-400 font-semibold">{matchScore.tName}</span>
          </div>
          <div className="flex flex-col leading-tight text-[11px] text-slate-300">
            <span className="text-slate-400">R{matchScore.roundNumber}</span>
            <span
              className={
                matchScore.roundPhase === 'bomb_planted'
                  ? 'text-rose-400 font-semibold'
                  : 'text-slate-100'
              }
            >
              {formatRoundClock(matchScore.roundTimeRemainingSec)}
            </span>
          </div>
        </div>

        {/* View Presets */}
        <div className="flex items-center gap-1 rounded-xl bg-slate-900/75 p-0.5 border border-white/10">
          {CAMERA_PRESETS.map(({ id, label, Icon }) => {
            const active = cameraPreset === id;
            return (
              <button
                key={id}
                type="button"
                onClick={() => setCameraPreset(id)}
                className={`inline-flex items-center gap-1.5 rounded-lg px-2.5 py-1 transition-colors cursor-pointer ${
                  active
                    ? 'bg-emerald-500/25 text-emerald-200 border border-emerald-400/40'
                    : 'text-slate-400 hover:text-slate-100 border border-transparent'
                }`}
              >
                <Icon className="h-3.5 w-3.5" />
                <span>{label}</span>
              </button>
            );
          })}
        </div>

        {/* Tactical Toggles */}
        <div className="flex items-center gap-1 border-r border-white/10 pr-3">
          <button
            type="button"
            onClick={toggleLabels}
            className={`inline-flex items-center gap-1 rounded-lg px-2 py-1 border transition-colors cursor-pointer ${
              showLabels
                ? 'bg-sky-500/20 border-sky-400/40 text-sky-200'
                : 'bg-slate-800/70 border-white/10 text-slate-400 hover:text-slate-200'
            }`}
            title="切换选手名称/血量标签 (L)"
          >
            <Tag className="h-3.5 w-3.5" />
            <span>标签</span>
          </button>

          <button
            type="button"
            onClick={toggleSightlines}
            className={`inline-flex items-center gap-1 rounded-lg px-2 py-1 border transition-colors cursor-pointer ${
              showSightlines
                ? 'bg-sky-500/20 border-sky-400/40 text-sky-200'
                : 'bg-slate-800/70 border-white/10 text-slate-400 hover:text-slate-200'
            }`}
            title="切换选手视线锥"
          >
            <Eye className="h-3.5 w-3.5" />
            <span>视线</span>
          </button>

          <button
            type="button"
            onClick={toggleRoofCut}
            className={`inline-flex items-center gap-1 rounded-lg px-2 py-1 border transition-colors cursor-pointer ${
              roofCutEnabled
                ? 'bg-amber-500/20 border-amber-400/40 text-amber-200'
                : 'bg-slate-800/70 border-white/10 text-slate-400 hover:text-slate-200'
            }`}
            title="切换屋顶剖切 (C)"
          >
            <Layers className="h-3.5 w-3.5" />
            <span>屋顶剖切</span>
          </button>
        </div>

        {/* Volume */}
        <div className="flex items-center gap-1.5 border-r border-white/10 pr-3">
          <button
            type="button"
            onClick={toggleMuted}
            aria-label={isMuted ? '取消静音' : '静音'}
            className="text-slate-300 hover:text-white transition-colors cursor-pointer"
          >
            {isMuted || volume === 0 ? (
              <VolumeX className="h-4 w-4 text-slate-500" />
            ) : (
              <Volume2 className="h-4 w-4" />
            )}
          </button>
          <input
            type="range"
            min={0}
            max={1}
            step={0.05}
            value={isMuted ? 0 : volume}
            onChange={(e) => setVolume(Number(e.target.value))}
            aria-label="音量"
            className="watch3d-range w-16"
          />
        </div>

        {/* Reset View */}
        <button
          type="button"
          onClick={requestCameraReset}
          className="inline-flex items-center gap-1.5 rounded-lg bg-slate-800/80 hover:bg-slate-700/80 border border-white/10 px-2.5 py-1 text-slate-200 transition-colors cursor-pointer"
          title="重置 3D 相机视角 (R)"
        >
          <RotateCcw className="h-3.5 w-3.5" />
          <span>重置视角</span>
        </button>
      </div>
    </footer>
  );
}
