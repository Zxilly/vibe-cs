import { useState, type FormEvent } from 'react';
import { useLingui } from '@lingui/react/macro';
import {
  ArrowRight, Boxes, ChevronDown, ChevronRight, FileVideo, FolderOpen, Library, Link2, Map,
  MonitorPlay, Radio, ShieldCheck, Unlink2, X,
} from 'lucide-react';
import { parseOnlineSource } from '../player/online.ts';
import { autoVideo, lookupVideo, matchDemo, replayAt, replayName, videoKey, type Replay } from '../replays/index.ts';
import { savedPair, savePair } from '../replays/pairing.ts';
import { useWatchStore, type VideoSource } from '../store/useWatchStore';
import { ACTIVE_DUTY_MAPS, CSTV_SOURCE_PRESETS, type CstvSourcePreset } from '../types/sandbox';
import { ReplayDetails, ReplayPicker } from './ReplayPicker';
import '../source.css';

type VideoMode = VideoSource['kind'] | 'none' | 'auto';

function initialData(data: File | string | null): CstvSourcePreset {
  if (!data) return 'none';
  if (data instanceof File) return 'demo';
  if (data === CSTV_SOURCE_PRESETS['singapore-a'].url) return 'singapore-a';
  if (data === CSTV_SOURCE_PRESETS['singapore-b'].url) return 'singapore-b';
  return 'custom';
}

function FilePicker({ file, demo, choose }: { file: File | null; demo?: boolean; choose: (file: File) => void }) {
  const { t } = useLingui();
  const caption = demo ? t`选择 .dem` : t`选择视频`;
  return (
    <label className="source-file" title={file?.name}>
      {demo ? <FolderOpen size={15} /> : <FileVideo size={15} />}
      <span className="truncate">{file?.name ?? caption}</span>
      <input type="file" className="sr-only" aria-label={caption} accept={demo ? '.dem' : 'video/*'}
        onChange={e => { if (e.target.files?.[0]) choose(e.target.files[0]); }} />
    </label>
  );
}

type HostVideo = Extract<VideoSource, { kind: 'host' }>;

function connectHost(video: HostVideo, data: File | string | null) {
  const state = useWatchStore.getState();
  if (state.sources.video !== video) return;
  const saved = data instanceof File ? savedPair(data) : null;
  const anchor = saved && (replayAt(saved.source, saved.source.startSec)?.source ?? saved.source);
  const offset = data === state.sources.data ? state.offsetSec
    : anchor && !video.source.live && videoKey(anchor) === videoKey(video.source) ? saved?.offset : undefined;
  state.connect({ data, video, auto: false }, offset);
  if (!data && !video.source.live) {
    const replay = lookupVideo(video.source);
    if (replay) state.setSelectedMapId('de_' + replay.map.toLowerCase());
  }
}

function conflictingReplay({ source }: HostVideo, matches: Replay[]) {
  if (source.live || matches.length !== 1) return;
  const replay = lookupVideo(source);
  if (replay && replay !== matches[0]) return matches[0];
}

function PairWarning({ video, replay }: { video: HostVideo; replay: Replay }) {
  const { t } = useLingui();
  const target = replay.videos.find(v => v.source.platform === video.source.platform && v.source.id === video.source.id)
    ?? replay.videos.find(v => v.source.platform === video.source.platform) ?? replay.videos[0];
  const match = replayName(replay);
  return (
    <span role="alert" className="source-warning">
      {t`Demo 对应 ${match}，与当前录像不符。`}{' '}
      {target && <a href={target.url} className="underline" target="_blank" rel="noreferrer">
        {target.source.page ? t`打开对应 P${target.source.page}` : t`打开对应录像`}
      </a>}
    </span>
  );
}

export function PageSignal({ video }: { video: HostVideo }) {
  const { t } = useLingui();
  const data = useWatchStore(s => s.sources.data);
  const ready = useWatchStore(s => s.clockReady);
  const [pending, setPending] = useState<File | null>(null);
  const map = useWatchStore(s => s.currentFrame?.score.mapName);
  const { source } = video;
  const replay = !source.live && lookupVideo(source);
  const mismatch = pending && conflictingReplay(video, matchDemo(pending.name));
  const wrongMap = data instanceof File && replay && map && map.toLowerCase() !== 'de_' + replay.map.toLowerCase();
  return (
    <div data-page-signal className="page-signal">
      <span className="page-state" data-ready={ready}><Link2 size={14} />{ready ? t`已联动` : t`等待原站播放`}</span>
      {replay ? <ReplayDetails replay={replay} /> : (
        <span className="source-note">{source.live ? t`在左上角选择 CSTV` : t`未匹配到比赛`}</span>
      )}
      {wrongMap && <span className="source-warning">{t`Demo 地图 ${map} 与录像不符`}</span>}
      {data ? (
        <button type="button" onClick={() => connectHost(video, null)}>
          <Unlink2 size={13} />{data instanceof File ? t`解除 Demo` : t`断开 CSTV`}
        </button>
      ) : pending && mismatch ? <>
        <PairWarning video={video} replay={mismatch} />
        <button type="button" onClick={() => {
          connectHost(video, pending);
          setPending(null);
        }}>{t`仍然关联`}</button>
        <button type="button" onClick={() => setPending(null)}>{t`取消`}</button>
      </> : !source.live && (
        <FilePicker demo file={null} choose={file => {
          if (conflictingReplay(video, matchDemo(file.name))) setPending(file);
          else connectHost(video, file);
        }} />
      )}
    </div>
  );
}

export function SourcePanel({ close }: { close: () => void }) {
  const { t, i18n } = useLingui();
  const { data, video, auto } = useWatchStore(s => s.sources);
  const host = video?.kind === 'host' ? video : null;
  const [preset, setPreset] = useState<CstvSourcePreset>(() =>
    host && !host.source.live && !data ? 'demo' : initialData(data));
  const [address, setAddress] = useState(typeof data === 'string' ? data : '');
  const [demo, setDemo] = useState(data instanceof File ? data : null);
  const [mode, setMode] = useState<VideoMode>(auto ? 'auto' : video?.kind ?? (data ? 'none' : 'online'));
  const [url, setUrl] = useState(video?.kind === 'online' ? video.source.url : '');
  const [room, setRoom] = useState(video?.kind === 'douyu' ? video.roomId : '6657');
  const [local, setLocal] = useState(video?.kind === 'local' ? video.file : null);
  const [search, setSearch] = useState(false);
  const [remember, setRemember] = useState(false);
  const [error, setError] = useState('');
  const map = useWatchStore(s => s.selectedMapId);
  const follows = useWatchStore(s => s.currentFrame?.score.mapName?.trim().toLowerCase() === s.selectedMapId);
  const bridge = useWatchStore(s => s.bridgeConnected);
  const file = preset === 'demo' ? demo : null;
  const [saved, setSaved] = useState(() => demo && savedPair(demo));
  const ctName = useWatchStore(s => s.matchScore.ctName);
  const tName = useWatchStore(s => s.matchScore.tName);
  const mapName = useWatchStore(s => s.matchScore.mapName);
  const matches = file ? matchDemo(file.name, file === data ? { ctName, tName, mapName } : undefined) : [];
  const mismatch = host && conflictingReplay(host, matches);
  const parsed = mode === 'auto' ? saved?.source ?? autoVideo(matches) : mode === 'online' ? parseOnlineSource(url) : null;
  const anchor = parsed && replayAt(parsed, parsed.startSec);
  const info = anchor?.replay;
  const recording = info?.videos.find(v => v.source === anchor?.source);
  const indexed = file && matches.length === 1 ? matches[0] : preset === 'none' ? info : undefined;
  const followMap = !!indexed || (follows && preset !== 'none');

  function submit(e: FormEvent) {
    e.preventDefault();
    const frames = preset === 'demo' ? file : preset === 'none' ? null
      : preset === 'custom' ? address.trim() : CSTV_SOURCE_PRESETS[preset].url;
    if (preset === 'demo' && !file) return setError(t`请选择一个 .dem 文件`);
    if (preset === 'custom' && !/^https?:\/\//i.test(address.trim())) return setError(t`请输入 CSTV 地址`);
    if (host) {
      connectHost(host, frames);
      return close();
    }
    let next: VideoSource | null = null;
    if (mode === 'online' || mode === 'auto') {
      if (mode === 'online' && !parsed) return setError(t`请输入 Twitch、YouTube 或 B 站的完整视频或直播链接`);
      if (parsed) next = { kind: 'online', source: parsed };
    } else if (mode === 'douyu') {
      if (!/^\d+$/.test(room)) return setError(t`请输入斗鱼房间号`);
      next = { kind: 'douyu', roomId: room };
    } else if (mode === 'local') {
      if (!local) return setError(t`请选择一个视频文件`);
      next = { kind: 'local', file: local };
    }
    const state = useWatchStore.getState();
    const samePair = file && next?.kind === 'online' && next.source.url === saved?.source.url;
    const samePlayback = frames === data && next?.kind === 'online' && video?.kind === 'online'
      && video.source.url === next.source.url;
    const offset = samePlayback ? state.offsetSec : samePair ? saved?.offset : anchor?.source.startSec;
    if (file && mode === 'online' && remember && parsed && !parsed.live) {
      if (!savePair(file, { source: parsed, offset: offset ?? parsed.startSec })) return setError(t`浏览器无法保存，请取消记住后重试`);
    }
    state.connect({ data: frames, video: next, auto: mode === 'auto' }, offset);
    if (!frames && info) state.setSelectedMapId('de_' + info.map.toLowerCase());
    close();
  }

  if (search) {
    return <ReplayPicker matches={matches} currentUrl={anchor?.source.url} close={close} back={() => setSearch(false)}
      select={link => {
        setUrl(link);
        setMode('online');
        setSearch(false);
        setRemember(false);
        setError('');
      }} />;
  }

  return (
    <form onSubmit={submit} className="source-sheet" aria-label={t`观赛信号源`}
      onChange={() => setError('')}>
      <div className="source-heading">
        <Radio size={18} />
        <h2>{t`观赛信号源`}</h2>
        <button type="button" onClick={close} aria-label={t`关闭面板`} className="source-icon"><X size={17} /></button>
      </div>
      <div className="source-scroll">
        <div className="source-group">
          <label htmlFor="data-input"><Boxes size={15} />{t`沙盘数据`}</label>
          <div className="source-dropdown">
            <select id="data-input" aria-label={t`CSTV 数据源`} value={preset} onChange={e => {
              const value = e.target.value as CstvSourcePreset;
              setPreset(value);
              if (host) return;
              if (value === 'demo' && (mode !== 'online' || !url)) setMode('auto');
              if (value !== 'demo' && mode === 'auto') setMode(url ? 'online' : 'none');
            }}>
              <option value="none">{t`不连接 CSTV`}</option>
              <option value="demo">{t`本地 Demo (.dem)`}</option>
              <option value="singapore-a">{t`新加坡 Major A`}</option>
              <option value="singapore-b">{t`新加坡 Major B`}</option>
              <option value="custom">{t`自定义 CSTV`}</option>
            </select>
            <ChevronDown size={15} />
          </div>
          {preset === 'custom' && <input type="url" placeholder="https://cstv.fragnet.net/a"
            aria-label={t`CSTV 地址`} value={address} onChange={e => setAddress(e.target.value)} />}
          {preset === 'demo' && <FilePicker file={demo} demo choose={f => {
            if (data instanceof File && ((mode === 'online' && video?.kind === 'online' && url === video.source.url)
              || (mode === 'local' && video?.kind === 'local' && local === video.file))) {
              setMode('auto');
              setUrl('');
              setLocal(null);
            }
            setDemo(f);
            setSaved(savedPair(f));
            setRemember(false);
          }} />}
          {host && preset !== 'none' && preset !== 'demo' && (
            <p className="source-note">{t`页内连接 CSTV 需服务器允许跨域访问。`}</p>
          )}
          {host && mismatch && <PairWarning video={host} replay={mismatch} />}
        </div>

        {!host && (
          <div className="source-group">
            <div className="source-row">
              <label htmlFor="video-input"><MonitorPlay size={15} />{t`视频与直播`}</label>
              <button type="button" className="source-library" onClick={() => setSearch(true)}>
                <Library size={14} /> {t`回放索引 · 玩机器 / 官方`} <ChevronRight size={13} />
              </button>
            </div>
            <div className="source-dropdown">
              <select id="video-input" aria-label={t`视频源`} value={mode} onChange={e => setMode(e.target.value as VideoMode)}>
                {preset === 'demo' && <option value="auto">{t`自动匹配 Demo`}</option>}
                <option value="online">{t`Twitch / YouTube / 哔哩哔哩`}</option>
                <option value="douyu">{t`斗鱼直播`}</option>
                <option value="local">{t`本地视频`}</option>
                <option value="none">{t`仅看沙盘`}</option>
              </select>
              <ChevronDown size={15} />
            </div>
            {mode === 'online' && <input type="text" aria-label={t`视频或直播链接`}
              placeholder={t`粘贴视频、直播链接或 BV 号`} value={url} onChange={e => setUrl(e.target.value)} />}
            {mode === 'douyu' && <input type="text" aria-label={t`斗鱼房间号`} inputMode="numeric"
              placeholder={t`斗鱼房间号`} value={room} onChange={e => setRoom(e.target.value.trim())} />}
            {mode === 'local' && <FilePicker file={local} choose={setLocal} />}
            {parsed && info && recording && (
              <div className="source-match">
                <ReplayDetails replay={info} />
                <div className="source-note">
                  {recording.creator} · {parsed.page ? 'P' + parsed.page : parsed.platform === 'twitch' ? 'Twitch' : 'YouTube'}
                  {recording.partial && <span className="source-warning"> · {t`部分转播`}</span>}
                </div>
              </div>
            )}
            {mode === 'auto' && file && !parsed && (
              <p className="source-note">
                {matches.length > 1 ? t`存在多场对阵，请从回放索引中选择。`
                  : matches.length ? t`此场没有已核实的 Demo，可从回放索引手动选择。`
                    : t`连接时将读取 Demo 队名与地图。没有唯一匹配时仅播放沙盘。`}
              </p>
            )}
            {mode === 'auto' && saved && (
              <div className="source-row source-note">
                <span className="truncate" title={saved.source.url}>{t`已记住`} · {saved.source.url}</span>
                <button type="button" className="source-library" onClick={() => {
                  if (file && savePair(file, null)) setSaved(null);
                  else setError(t`无法删除已保存的关联`);
                }}>{t`忘记`}</button>
              </div>
            )}
            {mode === 'online' && file && parsed && !parsed.live && (
              <label className="source-note">
                <input type="checkbox" checked={remember} onChange={e => setRemember(e.target.checked)} />
                {t`在此浏览器记住这个 Demo 和视频`}
              </label>
            )}
          </div>
        )}
        <div className="source-group">
          <div className="source-row">
            <label htmlFor="map-input"><Map size={15} />{t`比赛地图`}</label>
            {followMap && <span className="source-note">{t`跟随比赛`}</span>}
          </div>
          <div className="source-dropdown">
            <select id="map-input" aria-label={t`地图选择`} value={indexed ? 'de_' + indexed.map.toLowerCase() : map}
              disabled={followMap}
              onChange={e => useWatchStore.getState().setSelectedMapId(e.target.value)}>
              {ACTIVE_DUTY_MAPS.map(m => (
                <option key={m.id} value={m.id}>{i18n.locale === 'zh-CN' ? m.name : m.shortName}</option>
              ))}
            </select>
            <ChevronDown size={15} />
          </div>
        </div>
      </div>
      {error && <p role="alert" className="source-error">{error}</p>}
      <div className="source-actions">
        <span className="source-note">
          {bridge ? <Link2 size={14} /> : <ShieldCheck size={14} />}
          {bridge ? t`油猴桥接已连接` : mode === 'douyu' ? t`斗鱼需要油猴桥接`
            : host && preset !== 'demo' ? t`正在使用原站播放器` : t`本地解析 Demo，文件不上传`}
        </span>
        <button type="submit">{mismatch ? t`仍然关联` : t`连接`} <ArrowRight size={15} /></button>
      </div>
    </form>
  );
}
