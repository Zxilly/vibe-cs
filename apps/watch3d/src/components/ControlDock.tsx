import { useState } from 'react';
import { useLingui } from '@lingui/react/macro';
import {
  Clock3, Eye, Layers, Link2, Link2Off, Pause, Play, RectangleGoggles, RotateCcw, SlidersHorizontal,
  Bomb, ChevronDown, Keyboard, ListVideo, RotateCw, Tag, Volume2, VolumeX,
} from 'lucide-react';
import { useWatchStore } from '../store/useWatchStore';
import { savePair } from '../replays/pairing';
import type { CameraPreset } from '../types/sandbox';
import { useMenu } from './useMenu';
import type { FrameTimeline } from '../cstv/FrameTimeline';
import { teamRoster } from '../cstv/lineup';
import { roundStatus } from '../cstv/replayEvents';
import { timecode } from '../sync/timecode';
import { ReplayEvents, useReplayEvents } from './ReplayEvents';
import '../transport.css';

interface ControlDockProps {
  killsOnly: boolean;
  timeline: FrameTimeline | null;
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
  const inputs = useWatchStore(s => s.showInputs);
  const weapon = useWatchStore(s => s.weaponView);
  const setWeapon = useWatchStore(s => s.setWeaponView);
  const hands = [['player', t`跟随选手`], ['right', t`右手`], ['left', t`左手`], ['hidden', t`隐藏`]] as const;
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
        <button type="button" aria-pressed={inputs} onClick={useWatchStore.getState().toggleInputs}><Keyboard size={15} />{t`按键`}</button>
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
      <div className="dock-row">{t`第一视角持枪`}
        <div role="group" aria-label={t`第一视角持枪`} className="watch-segment">
          {hands.map(([id, label]) => (
            <button type="button" key={id} aria-pressed={weapon === id} onClick={() => setWeapon(id)}>{label}</button>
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

function Cameras({ onSelectPreset, more, toggle }: Pick<ControlDockProps, 'onSelectPreset'> & {
  more: boolean; toggle: () => void;
}) {
  const { t } = useLingui();
  const camera = useWatchStore(s => s.cameraPreset);
  const pov = useWatchStore(s => !!s.povId);
  const players = useWatchStore(s => !!s.currentFrame?.players.length);
  const director = useWatchStore(s => s.directorEnabled);
  const other = director ? t`导播` : camera === 'overhead' ? t`俯视` : camera === 'stream' ? t`直播` : t`更多视角`;
  return <div className="dock-segment camera-switch" role="group" aria-label={t`视角`}>
    {players && <button type="button" aria-pressed={pov} aria-keyshortcuts="V" onClick={useWatchStore.getState().togglePov}>
      {t`第一视角`}<kbd aria-hidden="true">V</kbd>
    </button>}
    {([['sandbox', t`沙盘`, '2'], ['free', t`自由`, '3']] as const).map(([id, name, key]) => (
      <button key={id} type="button" aria-pressed={camera === id} aria-keyshortcuts={pov ? undefined : key}
        onClick={() => onSelectPreset(id)}>{name}{!pov && <kbd aria-hidden="true">{key}</kbd>}</button>
    ))}
    <button type="button" aria-label={t`更多视角`} title={other} aria-expanded={more} onClick={toggle}>
      {(director || camera === 'overhead' || camera === 'stream') && other}<ChevronDown size={15} />
    </button>
  </div>;
}

function CameraMenu({ onSelectPreset, onResetCamera, close }: Pick<ControlDockProps, 'onSelectPreset' | 'onResetCamera'> & { close: () => void }) {
  const { t } = useLingui();
  const studio = useWatchStore(s => s.layout === 'studio');
  const director = useWatchStore(s => s.directorEnabled);
  const frame = useWatchStore(s => s.currentFrame);
  const pov = useWatchStore(s => s.povId);
  const { setPov, setDirectorEnabled } = useWatchStore.getState();
  const observer = frame?.observer?.name;
  return <div className="dock-dialog watch-menu camera-menu">
    <div className="dock-row">
      {studio && <button type="button" onClick={() => { onSelectPreset('stream'); close(); }}>{t`直播`}{!pov && ' 1'}</button>}
      <button type="button" onClick={() => { onSelectPreset('overhead'); close(); }}>{t`俯视`}{!pov && ' 4'}</button>
      <button type="button" aria-pressed={director} title={observer ? t`真实导播 · ${observer}` : t`智能导播`}
        onClick={() => { setDirectorEnabled(!director); close(); }}>{t`导播`}</button>
      <button type="button" onClick={() => { onResetCamera(); close(); }}><RotateCcw size={14} />{t`重置视角`} R</button>
    </div>
    {!!frame?.players.length && <div className="pov-roster" role="group" aria-label={t`第一视角`}>
      {(['CT', 'T'] as const).map(team => <div key={team} data-side={team}>
        {teamRoster(frame.players, team).map(({ player: p, key }) => <button type="button" key={p.id} aria-pressed={p.id === pov}
          aria-keyshortcuts={pov ? key?.toString() : undefined}
          onClick={() => { setPov(p.id); close(); }}>
          {pov && key != null && <kbd aria-hidden="true">{key}</kbd>}
          <span>{p.name}</span><small>{p.alive ? p.health : t`已阵亡`}</small>
        </button>)}
      </div>)}
    </div>}
  </div>;
}

function Transport({ onSeekDemo, timeline }: Pick<ControlDockProps, 'onSeekDemo' | 'timeline'>) {
  const { t } = useLingui();
  const range = useWatchStore(s => s.demoTimeline);
  const events = useReplayEvents(timeline);
  const [hover, setHover] = useState<number | null>(null);
  if (!range || range.endSec <= range.startSec + 0.5) return null;
  const { startSec, currentSec, endSec, originSec, isLive, durationSec, pendingSec } = range;
  const min = durationSec ? originSec : startSec;
  const max = durationSec || endSec;
  const duration = max - min;
  const pos = Math.max(min, Math.min(max, currentSec));
  const percent = (sec: number) => (sec - min) * 100 / duration + '%';
  const behind = endSec - pos;
  const edge = isLive && behind <= 5.5;
  const hovered = hover !== null ? min + duration * hover : null;
  const timestamp = hovered !== null && hovered >= startSec && hovered <= endSec ? timeline?.atTime(hovered) : null;
  const tickRate = timeline?.first?.tickRate;
  const rounds = range.rounds;
  const indexed = tickRate && rounds?.length;
  const roundAtHover = hovered !== null && indexed
    ? rounds.findLast(round => round.start <= hovered * tickRate)?.number : undefined;
  const round = timestamp?.score.roundNumber ?? roundAtHover;
  return <div className="watch-progress">
    <span>{isLive ? '−' + timecode(behind) : timecode(pos - originSec)}</span>
    <div className="scrub-track" data-indexed={indexed ? true : undefined}
      onPointerLeave={() => setHover(null)} onPointerMove={e => {
      const rect = e.currentTarget.getBoundingClientRect();
      setHover(Math.max(0, Math.min(1, (e.clientX - rect.left) / rect.width)));
    }}>
      {indexed ? <div className="round-strip">
        {rounds.map((entry, i) => {
          const start = Math.max(min, entry.start / tickRate);
          const end = rounds[i + 1] ? Math.min(max, rounds[i + 1].start / tickRate) : max;
          if (end <= start) return null;
          const status = roundStatus(entry, pos * tickRate);
          const current = pos >= start && (pos < end || end === max);
          const label = 'R' + entry.number + ' · ' + timecode(start - originSec);
          return <button key={entry.start} type="button" className="scrub-round"
            aria-label={label} aria-current={current ? 'step' : undefined}
            data-side={status.winner} onClick={() => onSeekDemo(start)}
            style={{ left: percent(start), width: (end - start) * 100 / duration + '%' }}>
            <b>{entry.number}</b>
            {status.planted && <Bomb size={11} aria-label="C4" />}
          </button>;
        })}
      </div> : null}
      <div className="scrub-rail">
        <i className="scrub-buffer" style={{ left: percent(startSec), width: (endSec - startSec) * 100 / duration + '%' }} />
        <i className="scrub-played" style={{ width: percent(pos) }} />
        {events.map(event => <i key={event.id} className="scrub-event" data-side={event.team}
          data-kind={event.kind} style={{ left: percent(event.time) }} />)}
      </div>
      <i className="scrub-cursor" style={{ left: percent(pos) }} />
      <input type="range" min={min} max={max} step={0.05} value={pos} aria-label={t`Demo 播放进度条`}
        aria-valuetext={timecode(pos - originSec)} onChange={e => onSeekDemo(Number(e.target.value))} />
      {hovered !== null && <output style={{ left: percent(hovered) }}>
        {round && 'R' + round + ' · '}{timecode(hovered - originSec)}
      </output>}
    </div>
    {isLive ? <button type="button" data-edge={edge} title={t`回到实时直播点`}
      onClick={() => onSeekDemo(Math.max(startSec, endSec - 4.5))}>LIVE</button>
      : <span title={durationSec ? t`比赛时长` : t`已解码至`}>{timecode(max - originSec)}</span>}
    {pendingSec !== undefined && <div role="status" className="scrub-pending">{t`正在定位`} · {timecode(pendingSec - originSec)}</div>}
  </div>;
}

function RateControl() {
  const { t } = useLingui();
  const rate = useWatchStore(s => s.playbackRate);
  const setRate = useWatchStore(s => s.setPlaybackRate);
  return <div className="dock-segment rate-control" role="group" aria-label={t`播放速度`}>
    {[0.25, 0.5, 1, 2, 4].map(n => <button key={n} type="button" aria-pressed={n === rate}
      onClick={() => setRate(n)}>{n}×</button>)}
  </div>;
}

function AudioControl() {
  const { t } = useLingui();
  const volume = useWatchStore(s => s.volume);
  const muted = useWatchStore(s => s.isMuted);
  const { setVolume, toggleMuted } = useWatchStore.getState();
  return <div className="dock-volume">
    <button type="button" onClick={toggleMuted} aria-label={muted ? t`取消静音` : t`静音`}>
      {muted || volume === 0 ? <VolumeX size={18} /> : <Volume2 size={18} />}
    </button>
    <input type="range" min={0} max={1} step={0.01} value={muted ? 0 : volume}
      style={{ backgroundSize: (muted ? 0 : volume * 100) + '% 100%' }}
      onChange={e => setVolume(Number(e.target.value))} aria-label={t`音量`} />
  </div>;
}

export function ControlDock({ timeline, killsOnly, xr, xrPending, onToggleXR, onSelectPreset, onResetCamera, onSeekDemo, onCalibrate }: ControlDockProps) {
  const { t } = useLingui();
  const { ref, menu, toggle, close } = useMenu<'sync' | 'display' | 'cameras' | 'events'>(killsOnly);
  const { data, video } = useWatchStore(s => s.sources);
  const playing = useWatchStore(s => s.isPlaying);
  const ready = useWatchStore(s => s.clockReady);
  const locked = useWatchStore(s => s.syncLocked);
  const seekable = useWatchStore(s => !!s.demoTimeline);
  const pending = useWatchStore(s => s.demoTimeline?.pendingSec !== undefined);
  const focus = useWatchStore(s => s.layout === 'focus');
  const hosted = video?.kind === 'host';
  const linked = (!hosted && video?.kind !== 'online') || ready;
  const pairing = data instanceof File && (video?.kind === 'local' || ((video?.kind === 'online' || hosted) && !video.source.live));
  const shift = video?.kind === 'douyu' && !(data instanceof File);
  const audio = video && linked && !hosted;
  const rateControl = data instanceof File && !(locked && pairing && ready && video?.kind !== 'local');
  const vrTitle = xr.presenting ? t`退出 VR` : xr.supported ? t`进入 VR` : t`当前浏览器或设备不支持 WebXR`;
  const playLabel = playing ? t`暂停` : t`播放`;
  const step = (seconds: number) => {
    const range = useWatchStore.getState().demoTimeline;
    if (!range) return;
    const { startSec, originSec, currentSec, endSec, durationSec } = range;
    onSeekDemo(Math.max(durationSec ? originSec : startSec, Math.min(durationSec || endSec, currentSec + seconds)));
  };
  const jump = (seconds: number) => {
    const n = Math.abs(seconds);
    const Icon = seconds < 0 ? RotateCcw : RotateCw;
    const title = seconds < 0 ? t`后退 ${n} 秒` : t`前进 ${n} 秒`;
    return <button className="skip-seconds" type="button" aria-label={title} title={title} onClick={() => step(seconds)}>
      <Icon size={26} strokeWidth={2.1} /><b>{n}</b>
    </button>;
  };
  return (
    <footer className="watch-footer" ref={ref}>
      {menu === 'display' && <DisplaySettings />}
      {menu === 'cameras' && <CameraMenu onSelectPreset={onSelectPreset} onResetCamera={onResetCamera} close={close} />}
      {menu === 'sync' && (pairing || shift) && <SyncSettings linked={linked} onCalibrate={onCalibrate} />}
      {timeline && seekable && !pending && (!menu || menu === 'events') &&
        <ReplayEvents timeline={timeline} seek={onSeekDemo} killsOnly={killsOnly}
          history={menu === 'events'} close={close} preset={onSelectPreset} />}
      <div className="watch-transport">
        <Transport timeline={timeline} onSeekDemo={onSeekDemo} />
        <div className="transport-row">
          <div className="dock-left">
            {rateControl && <RateControl />}
            {audio && <AudioControl />}
            {seekable && <button type="button" aria-expanded={menu === 'events'} onClick={() => toggle('events')}
              title={t`比赛事件`} aria-label={t`比赛事件`}><ListVideo size={19} /></button>}
          </div>
          {(data || video) && <div className="play-cluster">
            {seekable && <>{jump(-15)}{jump(-5)}</>}
            <button className="watch-play" type="button" disabled={!linked && !data}
              onClick={useWatchStore.getState().togglePlaying} aria-label={playLabel}
              title={!linked && !data ? t`请使用平台播放器的控制栏` : playLabel + ' (Space)'}>
              {playing ? <Pause size={23} /> : <Play size={22} />}
            </button>
            {seekable && <>{jump(5)}{jump(15)}</>}
          </div>}
          <div className="dock-right">
            {!focus && <Cameras onSelectPreset={onSelectPreset} more={menu === 'cameras'} toggle={() => toggle('cameras')} />}
            {(shift || pairing) && <button type="button" aria-label={t`时移延迟与对齐`} title={t`时移延迟与对齐`}
              aria-expanded={menu === 'sync'} onClick={() => toggle('sync')}>
              {shift ? <Clock3 size={17} /> : locked ? <Link2 size={17} /> : <Link2Off size={17} />}
            </button>}
            {!focus && <button type="button" onClick={() => toggle('display')} aria-expanded={menu === 'display'}
              aria-label={t`沙盘显示选项`} title={t`沙盘显示选项`}><SlidersHorizontal size={17} /></button>}
            {!hosted && (xr.supported || xr.presenting) && <button type="button"
              aria-label={vrTitle} title={vrTitle} aria-pressed={xr.presenting} disabled={xrPending} onClick={onToggleXR}>
              <RectangleGoggles size={18} />
            </button>}
          </div>
        </div>
      </div>
    </footer>
  );
}
