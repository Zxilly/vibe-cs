import { useEffect, useRef, useState } from 'react';
import {
  Clock,
  Eye,
  RectangleGoggles,
  Layers,
  Lock,
  Pause,
  Play,
  RotateCcw,
  SlidersHorizontal,
  Tag,
  Unlock,
  Volume2,
  VolumeX,
} from 'lucide-react';
import { useWatchStore } from '../store/useWatchStore';
import { savePair } from '../replays/pairing';
import type { RoofMode } from '../renderer/roofMode';
import type { CameraPreset, RenderQuality } from '../types/sandbox';

function formatRoundClock(seconds: number): string {
  const clamped = Math.max(0, Math.floor(seconds));
  const mins = Math.floor(clamped / 60);
  const secs = clamped % 60;
  return `${mins}:${secs.toString().padStart(2, '0')}`;
}

const CAMERA_PRESETS: ReadonlyArray<{ id: CameraPreset; label: string; keyHint: string }> = [
  { id: 'stream', label: '直播', keyHint: '1' },
  { id: 'sandbox', label: '沙盘', keyHint: '2' },
  { id: 'free', label: '自由', keyHint: '3' },
  { id: 'overhead', label: '俯视', keyHint: '4' },
];

const QUALITY: ReadonlyArray<[RenderQuality, string]> = [
  ['low', '低'], ['medium', '中'], ['high', '高'], ['ultra', '原画'],
];

const ROOF_MODES: ReadonlyArray<[RoofMode, string, string]> = [
  ['auto', '自动', '全景保留屋顶，导播时让开目标上方的遮挡，手动选层时剖开屋顶'],
  ['closed', '保留', '保留屋顶并关闭下穿视图'],
  ['cut', '剖开', '剖开可通行区域上方的屋顶'],
];

type PopoverKind = 'delay' | 'display' | 'volume' | null;

interface ControlDockProps {
  xr: { supported: boolean; presenting: boolean };
  xrPending: boolean;
  onToggleXR: () => void;
  onSelectPreset: (preset: CameraPreset) => void;
  onResetCamera: () => void;
  onSeekDemo: (matchTimeSec: number) => void;
  onCalibrate: () => void;
}

export function ControlDock({
  xr,
  xrPending,
  onToggleXR,
  onSelectPreset,
  onResetCamera,
  onSeekDemo,
  onCalibrate,
}: ControlDockProps) {
  const [popover, setPopover] = useState<PopoverKind>(null);
  const footerRef = useRef<HTMLElement>(null);

  useEffect(() => {
    if (popover === null) return;
    const onKeyDown = (event: KeyboardEvent) => {
      if (event.key !== 'Escape') return;
      event.preventDefault();
      setPopover(null);
    };
    const onPointerDown = (event: PointerEvent) => {
      const target = event.target as Node | null;
      if (target !== null && footerRef.current && !footerRef.current.contains(target)) {
        setPopover(null);
      }
    };
    window.addEventListener('keydown', onKeyDown);
    window.addEventListener('pointerdown', onPointerDown);
    return () => {
      window.removeEventListener('keydown', onKeyDown);
      window.removeEventListener('pointerdown', onPointerDown);
    };
  }, [popover]);

  const isPlaying = useWatchStore((s) => s.isPlaying);
  const videoDelaySec = useWatchStore((s) => s.videoDelaySec);
  const syncLocked = useWatchStore((s) => s.syncLocked);
  const matchScore = useWatchStore((s) => s.matchScore);
  const cameraPreset = useWatchStore((s) => s.cameraPreset);
  const directorEnabled = useWatchStore((s) => s.directorEnabled);
  const directorStatus = useWatchStore(s => s.directorStatus);
  const setDirectorEnabled = useWatchStore(s => s.setDirectorEnabled);
  const vrTitle = xr.presenting ? '退出 VR' : xr.supported ? '进入 VR' : '当前浏览器/设备不支持 WebXR';
  const showLabels = useWatchStore((s) => s.showLabels);
  const showSightlines = useWatchStore((s) => s.showSightlines);
  const roofMode = useWatchStore(s => s.roofMode);
  const setRoofMode = useWatchStore(s => s.setRoofMode);
  const revealLower = useWatchStore(s => s.revealLower);
  const toggleRevealLower = useWatchStore(s => s.toggleRevealLower);
  const renderQuality = useWatchStore((s) => s.renderQuality);
  const setRenderQuality = useWatchStore((s) => s.setRenderQuality);
  const volume = useWatchStore((s) => s.volume);
  const isMuted = useWatchStore((s) => s.isMuted);
  const demoTimeline = useWatchStore((s) => s.demoTimeline);
  const { data, video } = useWatchStore(s => s.sources);
  const clockReady = useWatchStore(s => s.clockReady);
  const offset = useWatchStore(s => s.offsetSec);
  const hosted = video?.kind === 'host';
  const linked = (!hosted && video?.kind !== 'online') || clockReady;
  const pairing = data instanceof File && (video?.kind === 'local'
    || ((video?.kind === 'online' || hosted) && !video.source.live));
  const delay = video?.kind === 'douyu' && !(data instanceof File);

  const togglePlaying = useWatchStore((s) => s.togglePlaying);
  const setVideoDelaySec = useWatchStore((s) => s.setVideoDelaySec);
  const nudgeVideoDelay = useWatchStore((s) => s.nudgeVideoDelay);
  const toggleSyncLock = useWatchStore((s) => s.toggleSyncLock);
  const toggleLabels = useWatchStore((s) => s.toggleLabels);
  const toggleSightlines = useWatchStore((s) => s.toggleSightlines);
  const setVolume = useWatchStore((s) => s.setVolume);
  const toggleMuted = useWatchStore((s) => s.toggleMuted);

  const togglePopover = (kind: Exclude<PopoverKind, null>) =>
    setPopover((current) => (current === kind ? null : kind));

  return (
    <footer ref={footerRef} className="pointer-events-none fixed bottom-6 inset-x-2 md:inset-x-4 z-30 flex flex-col items-center gap-2.5">
      {/* Contextual YouTube-VR style floating popover above the transport pill */}
      {popover === 'delay' && pairing && (
        <div className="watch3d-popover pointer-events-auto flex max-w-full flex-col gap-2 rounded-2xl p-3 text-xs">
          <div className="flex flex-wrap items-center justify-center gap-1.5">
            <button type="button" className="watch-chip" aria-pressed={syncLocked} onClick={toggleSyncLock}>
              {syncLocked ? <Lock size={12} /> : <Unlock size={12} />}{syncLocked ? '同步中' : '独立播放'}
            </button>
            <button type="button" className="watch-chip" disabled={!demoTimeline || !linked} onClick={onCalibrate}>对齐此刻</button>
            <button type="button" className="watch-chip" onClick={() => useWatchStore.getState().setOffsetSec(offset - 1)}>−1s</button>
            <span className="font-mono tabular-nums">{offset.toFixed(1)}s</span>
            <button type="button" className="watch-chip" onClick={() => useWatchStore.getState().setOffsetSec(offset + 1)}>+1s</button>
            {video.kind !== 'local' && <button type="button" className="watch-chip" onClick={() => {
              if (video.source.live) return;
              if (savePair(data, { source: video.source, offset })) {
                useWatchStore.getState().setStatusMessage('已在此浏览器记住录像和偏移');
              } else useWatchStore.getState().setErrorMessage('浏览器无法保存关联');
            }}>记住关联</button>}
          </div>
          <p className="text-center text-[11px] text-white/60">{linked
            ? '切到独立播放，将两边停在同一事件，点「对齐此刻」。偏移为视频时间减去 Demo 时间。'
            : '等待播放器连接，可切到独立播放继续看 Demo。'}</p>
        </div>
      )}
      {popover === 'delay' && delay && (
        <div className="pointer-events-auto watch3d-popover flex max-w-full flex-wrap justify-center items-center gap-2.5 rounded-2xl px-4 py-2 text-xs text-white/85 sm:rounded-full">
          <span className="font-mono text-[11px] text-white/70 tabular-nums">
            延迟 -{videoDelaySec.toFixed(0)}s
          </span>
          <button
            type="button"
            onClick={() => nudgeVideoDelay(10)}
            className="rounded-full bg-white/8 hover:bg-white/16 px-2 py-0.5 font-mono text-[11px] cursor-pointer"
          >
            -10s
          </button>
          <button
            type="button"
            onClick={() => nudgeVideoDelay(1)}
            className="rounded-full bg-white/8 hover:bg-white/16 px-2 py-0.5 font-mono text-[11px] cursor-pointer"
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
            className="watch3d-range w-28"
          />
          <button
            type="button"
            onClick={() => nudgeVideoDelay(-1)}
            className="rounded-full bg-white/8 hover:bg-white/16 px-2 py-0.5 font-mono text-[11px] cursor-pointer"
          >
            +1s
          </button>
          <button
            type="button"
            onClick={() => nudgeVideoDelay(-10)}
            className="rounded-full bg-white/8 hover:bg-white/16 px-2 py-0.5 font-mono text-[11px] cursor-pointer"
          >
            +10s
          </button>
          <button
            type="button"
            onClick={toggleSyncLock}
            className={`inline-flex items-center gap-1 rounded-full px-2.5 py-0.5 text-[11px] transition-colors cursor-pointer ${
              syncLocked ? 'bg-white text-black font-medium' : 'bg-white/8 text-white/70 hover:text-white'
            }`}
          >
            {syncLocked ? <Lock className="h-3 w-3" /> : <Unlock className="h-3 w-3" />}
            事件对齐
          </button>
        </div>
      )}

      {popover === 'display' && (
        <div className="pointer-events-auto watch3d-popover flex max-w-full flex-wrap items-center justify-center gap-1.5 rounded-2xl px-2.5 py-1.5 text-xs whitespace-nowrap md:rounded-full max-md:grid max-md:grid-cols-[auto_auto_auto] max-md:w-[332px] max-md:justify-stretch">
          <button
            type="button"
            onClick={toggleLabels}
            aria-pressed={showLabels}
            className={`inline-flex items-center justify-center gap-1.5 rounded-full px-3 py-1 transition-colors cursor-pointer ${
              showLabels ? 'bg-white text-black font-medium' : 'text-white/65 hover:text-white'
            }`}
          >
            <Tag className="h-3.5 w-3.5" />
            标签
          </button>
          <button
            type="button"
            onClick={toggleSightlines}
            aria-pressed={showSightlines}
            className={`inline-flex items-center justify-center gap-1.5 rounded-full px-3 py-1 transition-colors cursor-pointer ${
              showSightlines ? 'bg-white text-black font-medium' : 'text-white/65 hover:text-white'
            }`}
          >
            <Eye className="h-3.5 w-3.5" />
            视线
          </button>
          <button type="button" onClick={toggleRevealLower}
            aria-pressed={revealLower}
            title="仅在上下通道重叠处切开桥面和上层地板"
            className="inline-flex items-center justify-center gap-1.5 cursor-pointer rounded-full px-3 py-1 text-white/75 hover:text-white aria-pressed:bg-white aria-pressed:text-black">
            <Layers className="h-3.5 w-3.5" />
            查看下穿通道
          </button>
          <div className="flex items-center gap-2 px-1 max-md:col-span-full">
            <span className="text-white/65">屋顶</span>
            <div role="group" aria-label="屋顶" aria-keyshortcuts="C" className="grid grid-cols-3 rounded-full bg-white/5 p-0.5 max-md:flex-1">
              {ROOF_MODES.map(([mode, label, title]) => (
                <button type="button" key={mode} title={title} aria-pressed={roofMode === mode}
                  onClick={() => setRoofMode(mode)}
                  className="h-7 md:w-11 cursor-pointer rounded-full text-white/65 transition-colors hover:text-white aria-pressed:bg-white aria-pressed:font-medium aria-pressed:text-black">
                  {label}
                </button>
              ))}
            </div>
          </div>
          <div className="flex items-center gap-2 px-1 max-md:col-span-full">
            <span className="text-white/65">画质</span>
            <div role="group" aria-label="画质" className="grid grid-cols-4 rounded-full bg-white/5 p-0.5 max-md:flex-1">
              {QUALITY.map(([quality, label]) => (
                <button type="button" key={quality} aria-pressed={renderQuality === quality}
                  onClick={() => setRenderQuality(quality)}
                  className="h-7 md:w-10 cursor-pointer rounded-full text-white/65 transition-colors hover:text-white aria-pressed:bg-white aria-pressed:font-medium aria-pressed:text-black">
                  {label}
                </button>
              ))}
            </div>
          </div>
        </div>
      )}

      {popover === 'volume' && linked && !hosted && (
        <div className="pointer-events-auto watch3d-popover flex items-center gap-2.5 rounded-full px-4 py-2">
          <button
            type="button"
            onClick={toggleMuted}
            aria-label={isMuted ? '取消静音' : '静音'}
            className="text-white/75 hover:text-white cursor-pointer"
          >
            {isMuted || volume === 0 ? <VolumeX className="h-4 w-4" /> : <Volume2 className="h-4 w-4" />}
          </button>
          <input
            type="range"
            min={0}
            max={1}
            step={0.01}
            value={isMuted ? 0 : volume}
            onChange={(e) => setVolume(Number(e.target.value))}
            aria-label="音量"
            className="watch3d-range w-24"
          />
        </div>
      )}

      {/* Scrubbable Demo / CSTV Timeline Bar */}
      {demoTimeline && demoTimeline.endSec > demoTimeline.startSec + 0.5 && (() => {
        const origin = demoTimeline.isLive ? demoTimeline.startSec : demoTimeline.originSec;
        const clamped = Math.max(demoTimeline.startSec, Math.min(demoTimeline.endSec, demoTimeline.currentSec));
        const behindLiveSec = Math.max(0, demoTimeline.endSec - clamped);
        const atLiveEdge = demoTimeline.isLive && behindLiveSec <= 5.5;
        return (
          <div className="pointer-events-auto watch3d-glass flex w-full max-w-[660px] items-center gap-3 rounded-full px-3.5 py-1.5 text-[11px] text-white/80">
            <span className="font-mono tabular-nums text-white/75 shrink-0 min-w-[40px]">
              {demoTimeline.isLive
                ? (atLiveEdge ? 'LIVE' : `-${formatRoundClock(behindLiveSec)}`)
                : formatRoundClock(clamped - origin)}
            </span>
            <input
              type="range"
              min={demoTimeline.startSec}
              max={demoTimeline.endSec}
              step={0.1}
              value={clamped}
              onChange={(e) => onSeekDemo(Number(e.target.value))}
              aria-label="Demo 播放进度条"
              className="watch3d-range flex-1"
            />
            <span className="font-mono tabular-nums text-white/50 shrink-0">
              {formatRoundClock(demoTimeline.endSec - origin)}
            </span>
            {demoTimeline.isLive && (
              <button
                type="button"
                onClick={() => onSeekDemo(Math.max(demoTimeline.startSec, demoTimeline.endSec - 4.5))}
                className={`inline-flex items-center gap-1.5 rounded-full px-2 py-0.5 text-[10px] font-medium transition-colors cursor-pointer shrink-0 ${
                  atLiveEdge
                    ? 'bg-red-500/20 text-red-300'
                    : 'bg-white/10 text-white/75 hover:bg-white/20 hover:text-white'
                }`}
                title="回到实时直播点"
              >
                <span className={`h-1.5 w-1.5 rounded-full ${atLiveEdge ? 'bg-red-500' : 'bg-white/45'}`} />
                LIVE
              </button>
            )}
          </div>
        );
      })()}

      {/* Single ultra-clean YouTube VR spatial transport pill */}
      <div className="pointer-events-auto watch3d-glass flex max-w-full flex-wrap items-center justify-center gap-1.5 rounded-2xl px-2.5 py-1.5 text-xs whitespace-nowrap text-white/85 md:rounded-full max-md:w-full max-md:max-w-[400px] max-md:gap-x-0.5 max-md:px-1.5">
        {/* Play / Pause */}
        <button
          type="button"
          onClick={togglePlaying}
          disabled={!linked && !data}
          aria-label={isPlaying ? '暂停' : '播放'}
          title={!linked && !data ? '请使用平台播放器的控制栏' : isPlaying ? '暂停 (Space)' : '播放 (Space)'}
          className="inline-flex max-md:-order-2 h-8 w-8 items-center justify-center rounded-full bg-white hover:bg-white/90 text-black transition-colors cursor-pointer shrink-0 disabled:opacity-40"
        >
          {isPlaying ? <Pause className="h-3.5 w-3.5 fill-current" /> : <Play className="h-3.5 w-3.5 fill-current ml-0.5" />}
        </button>

        {/* Minimal inline match score */}
        {(!hosted || data) && <div className="flex items-center justify-center gap-2 px-2.5 font-mono text-[12px] tabular-nums max-md:-order-2 max-md:basis-[calc(100%-112px)] max-md:min-w-0 max-md:gap-1 max-md:px-1">
          <span className="inline-flex min-w-0 items-center gap-1.5 text-white/85">
            <span className="h-1.5 w-1.5 rounded-full bg-sky-400" />
            <span className="max-w-24 truncate font-sans font-medium">{matchScore.ctName}</span>
            <span className="font-semibold text-white">{matchScore.ctScore}</span>
          </span>
          <span className="text-white/30">:</span>
          <span className="inline-flex min-w-0 items-center gap-1.5 text-white/85">
            <span className="font-semibold text-white">{matchScore.tScore}</span>
            <span className="max-w-24 truncate font-sans font-medium">{matchScore.tName}</span>
            <span className="h-1.5 w-1.5 rounded-full bg-amber-400" />
          </span>
          <span
            className={`ml-1 text-[11px] ${
              matchScore.roundPhase === 'bomb_planted' ? 'text-red-400 font-semibold' : 'text-white/45'
            }`}
          >
            R{matchScore.roundNumber} · {formatRoundClock(matchScore.roundTimeRemainingSec)}
          </span>
        </div>}

        <span className="h-4 w-px bg-white/10 max-md:hidden" />

        {/* View Presets */}
        <div className="flex items-center gap-0.5 rounded-full bg-white/5 p-0.5 min-[360px]:max-md:[&>button]:px-2 max-[360px]:[&>button]:px-1">
          {CAMERA_PRESETS.map(({ id, label, keyHint }) => {
            if (hosted && id === 'stream') return null;
            const active = !directorEnabled && cameraPreset === id;
            return (
              <button
                key={id}
                type="button"
                aria-pressed={active}
                title={`${label}视角 (${keyHint})`}
                onClick={() => onSelectPreset(id)}
                className={`rounded-full px-3 py-1 text-[12px] transition-colors cursor-pointer ${
                  active ? 'bg-white/16 text-white font-medium' : 'text-white/55 hover:text-white'
                }`}
              >
                {label}
              </button>
            );
          })}
          <button
            type="button"
            aria-pressed={directorEnabled}
            title={directorStatus?.replace(/^OB: /, '真实导播: ') ?? '导播'}
            onClick={() => setDirectorEnabled(!directorEnabled)}
            className={`rounded-full px-3 py-1 text-[12px] transition-colors cursor-pointer ${
              directorEnabled ? 'bg-white/16 text-white font-medium' : 'text-white/55 hover:text-white'
            }`}
          >
            导播
          </button>
        </div>

        {!hosted && <span title={vrTitle}>
          <button
            type="button"
            aria-label={xr.presenting ? '退出 VR' : '进入 VR'}
            title={vrTitle}
            aria-pressed={xr.presenting}
            disabled={xrPending || (!xr.supported && !xr.presenting)}
            onClick={onToggleXR}
            className={`inline-flex h-8 items-center gap-1 rounded-full px-2 max-md:px-1 text-[11px] font-medium transition-colors cursor-pointer disabled:pointer-events-none disabled:opacity-45 ${
              xr.presenting ? 'bg-white/16 text-white' : 'text-white/65 hover:text-white hover:bg-white/8'
            }`}
          >
            <RectangleGoggles className="h-4 w-4" /> VR
          </button>
        </span>}

        <span className="h-4 w-px bg-white/10 max-md:hidden" />

        {/* Delay / Sync Popover Trigger */}
        {(delay || pairing) && <button
          type="button"
          onClick={() => togglePopover('delay')}
          aria-label="时移延迟与对齐"
          aria-expanded={popover === 'delay'}
          className={`inline-flex max-md:-order-1 items-center gap-1.5 rounded-full px-2.5 py-1.5 font-mono text-[11px] tabular-nums transition-colors cursor-pointer ${
            popover === 'delay' ? 'bg-white/16 text-white' : 'text-white/65 hover:text-white hover:bg-white/8'
          }`}
        >
          <Clock className="h-3.5 w-3.5" />
          {pairing ? (syncLocked ? '同步' : '对齐') : '-' + videoDelaySec.toFixed(0) + 's'}
        </button>}

        {/* Display Options Popover Trigger */}
        <button
          type="button"
          onClick={() => togglePopover('display')}
          aria-label="沙盘显示选项"
          title="标签 (L) / 视线 / 屋顶保留或剖开 (C) / 下穿通道 / 画质"
          aria-expanded={popover === 'display'}
          className={`inline-flex h-8 w-8 items-center justify-center rounded-full transition-colors cursor-pointer ${
            popover === 'display' ? 'bg-white/16 text-white' : 'text-white/65 hover:text-white hover:bg-white/8'
          }`}
        >
          <SlidersHorizontal className="h-3.5 w-3.5" />
        </button>

        {/* Volume Popover Trigger */}
        {linked && !hosted && <button
          type="button"
          onClick={() => togglePopover('volume')}
          aria-label="音量"
          aria-expanded={popover === 'volume'}
          className={`inline-flex h-8 w-8 items-center justify-center rounded-full transition-colors cursor-pointer ${
            popover === 'volume' ? 'bg-white/16 text-white' : 'text-white/65 hover:text-white hover:bg-white/8'
          }`}
        >
          {isMuted || volume === 0 ? <VolumeX className="h-3.5 w-3.5" /> : <Volume2 className="h-3.5 w-3.5" />}
        </button>}

        {/* Reset Camera */}
        <button
          type="button"
          onClick={onResetCamera}
          aria-label="重置视角"
          title="重置视角 (R)"
          className="inline-flex h-8 w-8 items-center justify-center rounded-full text-white/65 hover:text-white hover:bg-white/8 transition-colors cursor-pointer"
        >
          <RotateCcw className="h-3.5 w-3.5" />
        </button>
      </div>
    </footer>
  );
}
