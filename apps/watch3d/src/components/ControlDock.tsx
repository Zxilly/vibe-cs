import { useLingui } from '@lingui/react/macro';
import {
  Clock3, Eye, Layers, Link2, Link2Off, Pause, Play, RectangleGoggles, RotateCcw, SlidersHorizontal,
  StepBack, StepForward, Tag, Volume2, VolumeX,
} from 'lucide-react';
import { useWatchStore } from '../store/useWatchStore';
import { savePair } from '../replays/pairing';
import type { CameraPreset } from '../types/sandbox';
import { useMenu } from './useMenu';

function timecode(seconds: number) {
  const value = Math.max(0, Math.floor(seconds));
  return Math.floor(value / 60) + ':' + String(value % 60).padStart(2, '0');
}

interface ControlDockProps {
  xr: { supported: boolean; presenting: boolean };
  xrPending: boolean;
  onToggleXR: () => void;
  onSelectPreset: (preset: CameraPreset) => void;
  onResetCamera: () => void;
  onSeekDemo: (matchTimeSec: number) => void;
  onCalibrate: () => void;
}

function DisplaySettings() {
  const { t } = useLingui();
  const labels = useWatchStore(s => s.showLabels);
  const sightlines = useWatchStore(s => s.showSightlines);
  const lower = useWatchStore(s => s.revealLower);
  const roof = useWatchStore(s => s.roofMode);
  const quality = useWatchStore(s => s.renderQuality);
  const { toggleLabels, toggleSightlines, toggleRevealLower, setRoofMode, setRenderQuality } = useWatchStore.getState();
  const modes = [
    ['auto', t`自动`, t`全景保留屋顶，导播时让开目标上方的遮挡，手动选层时剖开屋顶`],
    ['closed', t`全景`, t`保留屋顶和地板`], ['cut', t`剖开`, t`剖开屋顶`],
  ] as const;
  const qualities = [['low', t`低`], ['medium', t`中`], ['high', t`高`], ['ultra', t`原画`]] as const;
  return (
    <div className="dock-dialog watch-menu">
      <div className="dock-row">
        <button type="button" aria-pressed={labels} onClick={toggleLabels}><Tag size={15} />{t`标签`}</button>
        <button type="button" aria-pressed={sightlines} onClick={toggleSightlines}><Eye size={15} />{t`视线`}</button>
        <button type="button" aria-pressed={lower} onClick={toggleRevealLower}
          title={t`仅在上下通道重叠处切开桥面和上层地板`}><Layers size={15} />{t`下穿通道`}</button>
      </div>
      <div className="dock-row">{t`屋顶`}
        <div role="group" aria-label={t`屋顶`} aria-keyshortcuts="C" className="watch-segment">
          {modes.map(([id, label, title]) => (
            <button type="button" key={id} title={title} aria-pressed={roof === id} onClick={() => setRoofMode(id)}>{label}</button>
          ))}
        </div>
      </div>
      <div className="dock-row">{t`画质`}
        <div role="group" aria-label={t`画质`} className="watch-segment">
          {qualities.map(([id, label]) => (
            <button type="button" key={id} aria-pressed={quality === id} onClick={() => setRenderQuality(id)}>{label}</button>
          ))}
        </div>
      </div>
    </div>
  );
}

function SyncSettings({ linked, onCalibrate }: { linked: boolean; onCalibrate: () => void }) {
  const { t } = useLingui();
  const { data, video } = useWatchStore(s => s.sources);
  const locked = useWatchStore(s => s.syncLocked);
  const offset = useWatchStore(s => s.offsetSec);
  const delay = useWatchStore(s => s.videoDelaySec);
  const canCalibrate = useWatchStore(s => !!s.demoTimeline);
  const { setVideoDelaySec, nudgeVideoDelay, setOffsetSec, toggleSyncLock } = useWatchStore.getState();
  if (video?.kind === 'douyu') return (
    <div className="dock-dialog watch-menu">
      <div className="dock-row">
        <strong>{t`直播时移`} · −{delay.toFixed(0)}s</strong>
        <button type="button" aria-pressed={locked} onClick={toggleSyncLock}>{t`事件对齐`}</button>
      </div>
      <input type="range" aria-label={t`直播时移延迟`} min={0} max={180} step={1}
        value={delay} onChange={e => setVideoDelaySec(Number(e.target.value))} />
      <div className="dock-row">{[-10, -1, 1, 10].map(n => (
        <button type="button" key={n} onClick={() => nudgeVideoDelay(n)}>{n > 0 ? '+' : ''}{n}s</button>
      ))}</div>
    </div>
  );
  const source = video?.kind === 'online' || video?.kind === 'host' ? video.source : null;
  return (
    <div className="dock-dialog watch-menu">
      <div className="dock-row">
        <button type="button" aria-pressed={locked} onClick={toggleSyncLock}>
          {locked ? <Link2 size={15} /> : <Link2Off size={15} />}{locked ? t`同步中` : t`独立播放`}
        </button>
        <button type="button" disabled={!canCalibrate || !linked} onClick={onCalibrate}>{t`对齐此刻`}</button>
      </div>
      <p>{linked ? t`切换到独立播放，将两边暂停在同一事件，再点「对齐此刻」。` : t`等待播放器连接，可切到独立播放继续看 Demo。`}</p>
      <div className="dock-row">
        <button type="button" onClick={() => setOffsetSec(offset - 1)}>−1s</button>
        <strong>{offset.toFixed(1)}s</strong>
        <button type="button" onClick={() => setOffsetSec(offset + 1)}>+1s</button>
        {data instanceof File && source && !source.live && <button type="button" onClick={() => {
          if (savePair(data, { source, offset })) {
            useWatchStore.getState().setStatusMessage(t`已在此浏览器记住录像和偏移`);
          } else useWatchStore.getState().setErrorMessage(t`浏览器无法保存关联`);
        }}>{t`记住关联`}</button>}
      </div>
    </div>
  );
}

function CameraControls({ onSelectPreset }: Pick<ControlDockProps, 'onSelectPreset'>) {
  const { t } = useLingui();
  const camera = useWatchStore(s => s.cameraPreset);
  const studio = useWatchStore(s => s.layout === 'studio');
  const director = useWatchStore(s => s.directorEnabled);
  const observer = useWatchStore(s => s.currentFrame?.observer?.name);
  const presets = [['stream', t`直播`], ['sandbox', t`沙盘`], ['free', t`自由`], ['overhead', t`俯视`]] as const;
  return (
    <div className="watch-segment camera-switch" role="group" aria-label={t`视角`}>
      {presets.map(([id, name], i) => id === 'stream' && !studio ? null : (
        <button key={id} type="button" title={name + ' (' + (i + 1) + ')'} aria-pressed={!director && camera === id}
          onClick={() => onSelectPreset(id)}>{name}</button>
      ))}
      <button type="button" aria-pressed={director} title={observer ? t`真实导播 · ${observer}` : t`智能导播`}
        onClick={() => useWatchStore.getState().setDirectorEnabled(!director)}>{t`导播`}</button>
    </div>
  );
}

function Score() {
  const score = useWatchStore(s => s.currentFrame?.score);
  if (!score) return null;
  return (
    <div className="watch-score">
      <span>{score.ctName}</span><b>{score.ctScore}</b><i>–</i><b>{score.tScore}</b><span>{score.tName}</span>
      <small data-planted={score.roundPhase === 'bomb_planted'}>R{score.roundNumber} · {timecode(score.roundTimeRemainingSec)}</small>
    </div>
  );
}

function Transport({ onSeekDemo }: Pick<ControlDockProps, 'onSeekDemo'>) {
  const { t } = useLingui();
  const range = useWatchStore(s => s.demoTimeline);
  if (!range || range.endSec <= range.startSec + 0.5) return null;
  const { startSec, currentSec, endSec, originSec, isLive } = range;
  const pos = Math.max(startSec, Math.min(endSec, currentSec));
  const behind = endSec - pos;
  const edge = isLive && behind <= 5.5;
  return (
    <div className="watch-progress">
      <input type="range" min={startSec} max={endSec} step={0.1} value={pos} aria-label={t`Demo 播放进度条`}
        style={{ backgroundSize: (pos - startSec) * 100 / (endSec - startSec) + '% 100%' }}
        onChange={e => onSeekDemo(Number(e.target.value))} />
      <span>{isLive ? '−' + timecode(behind) : timecode(pos - originSec) + ' / ' + timecode(endSec - originSec)}</span>
      {isLive && <button type="button" data-edge={edge} title={t`回到实时直播点`}
        onClick={() => onSeekDemo(Math.max(startSec, endSec - 4.5))}>LIVE</button>}
    </div>
  );
}

export function ControlDock({ xr, xrPending, onToggleXR, onSelectPreset, onResetCamera, onSeekDemo, onCalibrate }: ControlDockProps) {
  const { t } = useLingui();
  const { ref, menu, toggle } = useMenu<'sync' | 'display' | 'volume'>();
  const { data, video } = useWatchStore(s => s.sources);
  const playing = useWatchStore(s => s.isPlaying);
  const ready = useWatchStore(s => s.clockReady);
  const locked = useWatchStore(s => s.syncLocked);
  const volume = useWatchStore(s => s.volume);
  const muted = useWatchStore(s => s.isMuted);
  const delay = useWatchStore(s => s.videoDelaySec);
  const seekable = useWatchStore(s => !!s.demoTimeline);
  const focus = useWatchStore(s => s.layout === 'focus');
  const hosted = video?.kind === 'host';
  const linked = (!hosted && video?.kind !== 'online') || ready;
  const pairing = data instanceof File && (video?.kind === 'local' || ((video?.kind === 'online' || hosted) && !video.source.live));
  const shift = video?.kind === 'douyu' && !(data instanceof File);
  const audio = video && linked && !hosted;
  const { togglePlaying, setVolume, toggleMuted } = useWatchStore.getState();
  const vrTitle = xr.presenting ? t`退出 VR` : xr.supported ? t`进入 VR` : t`当前浏览器或设备不支持 WebXR`;
  const playLabel = playing ? t`暂停` : t`播放`;
  const step = (seconds: number) => {
    const range = useWatchStore.getState().demoTimeline;
    if (range) onSeekDemo(Math.max(range.startSec, Math.min(range.endSec, range.currentSec + seconds)));
  };
  return (
    <footer className="watch-footer" ref={ref}>
      {menu === 'display' && <DisplaySettings />}
      {menu === 'sync' && (pairing || shift) && <SyncSettings linked={linked} onCalibrate={onCalibrate} />}
      {menu === 'volume' && audio && (
        <div className="dock-dialog watch-menu volume-control">
          <button type="button" onClick={toggleMuted} aria-label={muted ? t`取消静音` : t`静音`}>
            {muted || volume === 0 ? <VolumeX size={17} /> : <Volume2 size={17} />}
          </button>
          <input type="range" min={0} max={1} step={0.01} value={muted ? 0 : volume}
            onChange={e => setVolume(Number(e.target.value))} aria-label={t`音量`} />
        </div>
      )}
      <Transport onSeekDemo={onSeekDemo} />
      <div className="watch-transport">
        {(data || video) && <button className="watch-play" type="button" disabled={!linked && !data}
          onClick={togglePlaying} aria-label={playLabel} title={!linked && !data ? t`请使用平台播放器的控制栏` : playLabel + ' (Space)'}>
          {playing ? <Pause size={17} /> : <Play size={17} />}
        </button>}
        {seekable && <div className="step-buttons">
          <button type="button" className="watch-icon" aria-label={t`后退 10 秒`} title="−10s" onClick={() => step(-10)}><StepBack size={17} /></button>
          <button type="button" className="watch-icon" aria-label={t`前进 10 秒`} title="+10s" onClick={() => step(10)}><StepForward size={17} /></button>
        </div>}
        <Score />
        {!focus && <CameraControls onSelectPreset={onSelectPreset} />}
        <div className="dock-tools">
          {(shift || pairing) && <button type="button" className="watch-action" aria-label={t`时移延迟与对齐`}
            aria-expanded={menu === 'sync'} onClick={() => toggle('sync')}>
            {shift ? <Clock3 size={16} /> : locked ? <Link2 size={16} /> : <Link2Off size={16} />}
            <span>{shift ? '−' + delay.toFixed(0) + 's' : locked ? t`同步` : t`对齐`}</span>
          </button>}
          {audio && <button type="button" className="watch-icon" onClick={() => toggle('volume')}
            aria-label={t`音量`} title={t`音量`} aria-expanded={menu === 'volume'}>
            {muted || volume === 0 ? <VolumeX size={17} /> : <Volume2 size={17} />}
          </button>}
          {!focus && <>
            <button type="button" className="watch-icon" onClick={() => toggle('display')} aria-expanded={menu === 'display'}
              aria-label={t`沙盘显示选项`} title={t`沙盘显示选项`}><SlidersHorizontal size={17} /></button>
            <button type="button" className="watch-icon" onClick={onResetCamera}
              aria-label={t`重置视角`} title={t`重置视角` + ' (R)'}><RotateCcw size={17} /></button>
          </>}
          {!hosted && (xr.supported || xr.presenting) && <button type="button" className="watch-icon"
            aria-label={vrTitle} title={vrTitle} aria-pressed={xr.presenting} disabled={xrPending} onClick={onToggleXR}>
            <RectangleGoggles size={18} />
          </button>}
        </div>
      </div>
    </footer>
  );
}
