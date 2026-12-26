import { useState, type FormEvent } from 'react';
import { ChevronDown, ExternalLink, FileVideo, FolderOpen, Search, X } from 'lucide-react';
import { parseOnlineSource } from '../player/online.ts';
import { autoVideo, lookupVideo, matchDemo, replayAt, replayName, searchReplays, videoKey, type Replay } from '../replays/index.ts';
import { savedPair, savePair } from '../replays/pairing.ts';
import { useWatchStore, type VideoSource } from '../store/useWatchStore';
import { ACTIVE_DUTY_MAPS, CSTV_SOURCE_PRESETS, type CstvSourcePreset } from '../types/sandbox';

type VideoMode = VideoSource['kind'] | 'none' | 'auto';

function initialData(data: File | string | null): CstvSourcePreset {
  if (!data) return 'none';
  if (data instanceof File) return 'demo';
  if (data === CSTV_SOURCE_PRESETS['singapore-a'].url) return 'singapore-a';
  if (data === CSTV_SOURCE_PRESETS['singapore-b'].url) return 'singapore-b';
  return 'custom';
}

function ReplayDetails({ replay }: { replay: Replay }) {
  const { series } = replay;
  return (
    <div className="flex flex-wrap items-center gap-x-2 gap-y-1">
      <span className="text-white/90">{replayName(replay)}</span>
      <span className="text-white/60">{series.date.slice(5)} · {series.event}</span>
      {series.demoId ? (
        <a className="inline-flex items-center gap-1 text-sky-300 hover:underline" target="_blank" rel="noreferrer"
          href={'https://www.hltv.org/matches/' + series.matchId + '/' + series.slug}>
          HLTV Demo #{series.demoId} <ExternalLink size={11} />
        </a>
      ) : <span className="text-amber-200">未核实 Demo</span>}
    </div>
  );
}

function ReplayPicker({ matches, select }: { matches: Replay[]; select: (url: string) => void }) {
  const [query, setQuery] = useState('');
  const items = searchReplays(query);
  const results = query ? items : [...matches.filter(m => m.videos.length), ...items.filter(m => !matches.includes(m))];
  return (
    <section className="rounded-xl bg-black/25 p-2">
      <label className="flex items-center gap-2 px-1 text-white/60">
        <Search size={14} />
        <input type="search" value={query} autoFocus onChange={e => setQuery(e.target.value)}
          onKeyDown={e => { if (e.key === 'Enter') e.preventDefault(); }}
          aria-label="搜索回放" placeholder="队名、地图、日期、BV 或 Demo ID"
          className="h-8 min-w-0 flex-1 text-white outline-none" />
        <span className="tabular-nums">{results.length} 图</span>
      </label>
      <div className="max-h-52 overflow-y-auto overscroll-contain">
        {results.map(r => (
          <div key={r.videos[0].url} className="flex flex-col gap-2 border-t border-white/10 px-1 py-2">
            <ReplayDetails replay={r} />
            <div className="flex flex-wrap gap-1">
              {r.videos.map(v => (
                <button key={v.url} className="watch-chip" type="button" onClick={() => select(v.url)}>
                  {v.creator} · {v.source.page ? 'P' + v.source.page : v.source.platform === 'twitch' ? 'Twitch' : 'YouTube'}
                  {v.partial ? ' · 部分转播' : ''}
                </button>
              ))}
            </div>
          </div>
        ))}
        {!results.length && <p className="p-2 text-white/60">没有匹配的录像，可直接粘贴视频链接。</p>}
      </div>
    </section>
  );
}

function FilePicker({ file, demo, choose }: { file: File | null; demo?: boolean; choose: (file: File) => void }) {
  const caption = demo ? '选择 .dem' : '选择视频';
  return (
    <label className="watch-input flex cursor-pointer items-center gap-2 hover:bg-white/10 focus-within:ring-1">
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
  const target = replay.videos.find(v => v.source.platform === video.source.platform && v.source.id === video.source.id)
    ?? replay.videos.find(v => v.source.platform === video.source.platform) ?? replay.videos[0];
  return (
    <span role="alert" className="text-amber-200">
      Demo 对应 {replayName(replay)}，与当前录像不符。{' '}
      {target && <a href={target.url} className="underline" target="_blank" rel="noreferrer">
        打开对应{target.source.page ? ' P' + target.source.page : '录像'}
      </a>}
    </span>
  );
}

export function PageSignal({ video }: { video: HostVideo }) {
  const data = useWatchStore(s => s.sources.data);
  const ready = useWatchStore(s => s.clockReady);
  const [pending, setPending] = useState<File | null>(null);
  const map = useWatchStore(s => s.currentFrame?.score.mapName);
  const { source } = video;
  const replay = !source.live && lookupVideo(source);
  const mismatch = pending && conflictingReplay(video, matchDemo(pending.name));
  const wrongMap = data instanceof File && replay && map && map.toLowerCase() !== 'de_' + replay.map.toLowerCase();
  return (
    <div data-page-signal className="pointer-events-auto watch3d-glass flex max-w-full flex-wrap items-center gap-x-3 gap-y-1 rounded-xl px-3 py-1.5 text-[11px]">
      <span className={ready ? 'text-emerald-300' : 'text-amber-200'}>{ready ? '已联动' : '等待原站播放'}</span>
      {replay ? <ReplayDetails replay={replay} /> : (
        <span className="text-white/70">{source.live ? '在左上角选择 CSTV' : '未匹配到比赛'}</span>
      )}
      {wrongMap && <span className="text-amber-200">Demo 地图 {map} 与录像不符</span>}
      {data ? (
        <button type="button" className="watch-chip" onClick={() => connectHost(video, null)}>
          {data instanceof File ? '解除 Demo' : '断开 CSTV'}
        </button>
      ) : pending && mismatch ? <>
        <PairWarning video={video} replay={mismatch} />
        <button type="button" className="watch-chip" onClick={() => {
          connectHost(video, pending);
          setPending(null);
        }}>仍然关联</button>
        <button type="button" className="watch-chip" onClick={() => setPending(null)}>取消</button>
      </> : !source.live && (
        <label className="watch-chip focus-within:ring-1"><FolderOpen size={13} /> 选择 .dem
          <input type="file" accept=".dem" aria-label="选择 .dem" className="sr-only"
            onChange={e => {
              const file = e.target.files?.[0];
              if (!file) return;
              if (conflictingReplay(video, matchDemo(file.name))) setPending(file);
              else connectHost(video, file);
            }} />
        </label>
      )}
    </div>
  );
}

export function SourcePanel({ close }: { close: () => void }) {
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
  const parsed = mode === 'auto' ? saved?.source ?? autoVideo(matches) : parseOnlineSource(url);
  const anchor = parsed && replayAt(parsed, parsed.startSec);
  const info = anchor?.replay;
  const recording = info?.videos.find(v => v.source === anchor?.source);

  function submit(e: FormEvent) {
    e.preventDefault();
    const frames = preset === 'demo' ? file : preset === 'none' ? null
      : preset === 'custom' ? address.trim() : CSTV_SOURCE_PRESETS[preset].url;
    if (preset === 'demo' && !file) return setError('请选择一个 .dem 文件');
    if (preset === 'custom' && !/^https?:\/\//i.test(address.trim())) return setError('请输入 CSTV 地址');
    if (host) {
      connectHost(host, frames);
      return close();
    }
    let next: VideoSource | null = null;
    if (mode === 'online' || mode === 'auto') {
      if (mode === 'online' && !parsed) return setError('请输入 Twitch、YouTube 或 B 站的完整视频或直播链接');
      if (parsed) next = { kind: 'online', source: parsed };
    } else if (mode === 'douyu') {
      if (!/^\d+$/.test(room)) return setError('请输入斗鱼房间号');
      next = { kind: 'douyu', roomId: room };
    } else if (mode === 'local') {
      if (!local) return setError('请选择一个视频文件');
      next = { kind: 'local', file: local };
    }
    const state = useWatchStore.getState();
    const samePair = file && next?.kind === 'online' && next.source.url === saved?.source.url;
    const samePlayback = frames === data && next?.kind === 'online' && video?.kind === 'online'
      && video.source.url === next.source.url;
    const offset = samePlayback ? state.offsetSec : samePair ? saved?.offset : anchor?.source.startSec;
    if (file && mode === 'online' && remember && parsed && !parsed.live) {
      if (!savePair(file, { source: parsed, offset: offset ?? parsed.startSec })) return setError('浏览器无法保存，请取消记住后重试');
    }
    state.connect({ data: frames, video: next, auto: mode === 'auto' }, offset);
    if (!frames && info) state.setSelectedMapId('de_' + info.map.toLowerCase());
    close();
  }

  return (
    <form onSubmit={submit} className="pointer-events-auto watch3d-popover flex max-h-[calc(100dvh-80px)] w-[362px] max-w-[calc(100vw-24px)] flex-col gap-3 overflow-y-auto rounded-2xl p-4 text-xs text-white/85">
      <div className="flex items-center justify-between">
        <h2 className="text-sm font-semibold text-white">观赛信号源</h2>
        <button type="button" onClick={close} aria-label="关闭面板" className="cursor-pointer p-1 text-white/60 hover:text-white"><X size={15} /></button>
      </div>
      <label className="grid gap-1.5">
        <span className="text-white/60">沙盘数据</span>
        <select aria-label="CSTV 数据源" className="watch-input" value={preset} onChange={e => {
          const value = e.target.value as CstvSourcePreset;
          setPreset(value);
          if (host) return;
          if (value === 'demo' && (mode !== 'online' || !url)) setMode('auto');
          if (value !== 'demo' && mode === 'auto') setMode(url ? 'online' : 'none');
          if (value === 'none' && mode === 'none') setMode('online');
        }}>
          <option value="none">不连接 CSTV</option>
          <option value="demo">本地 Demo (.dem)</option>
          <option value="singapore-a">{CSTV_SOURCE_PRESETS['singapore-a'].label}</option>
          <option value="singapore-b">{CSTV_SOURCE_PRESETS['singapore-b'].label}</option>
          <option value="custom">自定义 CSTV</option>
        </select>
      </label>
      {preset === 'custom' && <input type="url" className="watch-input" placeholder="https://cstv.fragnet.net/a"
        aria-label="CSTV 地址" value={address} onChange={e => setAddress(e.target.value)} />}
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
        setError('');
      }} />}
      {host ? <>
        <p className="text-white/65">正在使用原站播放器。页内连接 CSTV 需服务器允许跨域访问。</p>
        {mismatch && <PairWarning video={host} replay={mismatch} />}
      </> : <>
        <div className="flex items-center justify-between border-t border-white/10 pt-2">
          <span className="text-white/60">视频与直播</span>
          <button type="button" className="watch-chip" aria-expanded={search} onClick={() => setSearch(!search)}>
            回放索引 · 玩机器 / 官方 <ChevronDown size={12} className={search ? 'rotate-180' : ''} />
          </button>
        </div>
        {search && <ReplayPicker matches={matches} select={link => {
          setUrl(link);
          setMode('online');
          setSearch(false);
          setError('');
        }} />}
        <select aria-label="视频源" className="watch-input" value={mode} onChange={e => setMode(e.target.value as VideoMode)}>
          {preset === 'demo' && <option value="auto">自动匹配 Demo</option>}
          <option value="online">Twitch / YouTube / 哔哩哔哩</option>
          <option value="douyu">斗鱼直播</option>
          <option value="local">本地视频</option>
          <option value="none">仅看沙盘</option>
        </select>
        {mode === 'online' && <input type="text" aria-label="视频或直播链接" className="watch-input"
          placeholder="粘贴视频、直播链接或 BV 号" value={url} onChange={e => { setUrl(e.target.value); setError(''); }} />}
        {mode === 'douyu' && <input aria-label="斗鱼房间号" className="watch-input" inputMode="numeric"
          placeholder="斗鱼房间号" value={room} onChange={e => setRoom(e.target.value.trim())} />}
        {mode === 'local' && <FilePicker file={local} choose={setLocal} />}
        {(mode === 'auto' || mode === 'online') && parsed && info && (
          <div className="flex flex-col gap-1.5 rounded-xl bg-white/5 p-2.5">
            <ReplayDetails replay={info} />
            <span className="text-white/65">
              {parsed.page ? '玩机器解说 · ' + recording?.creator + ' · P' + parsed.page
                : recording?.creator + ' 官方 · ' + (parsed.platform === 'twitch' ? 'Twitch' : 'YouTube')}
              {recording?.partial ? ' · 部分转播' : ''}
            </span>
          </div>
        )}
        {mode === 'auto' && file && !parsed && (
          <p className="text-white/65">{matches.length > 1 ? '存在多场对阵，请从回放索引中选择。'
            : matches.length ? '此场没有已核实的 Demo，可从回放索引手动选择。'
              : '连接时将读取 Demo 队名与地图。没有唯一匹配时仅播放沙盘。'}</p>
        )}
        {mode === 'auto' && saved && (
          <div className="flex items-center gap-2">
            <span className="min-w-0 flex-1 truncate">已记住 · {saved.source.url}</span>
            <button type="button" className="watch-chip" onClick={() => {
              if (file && savePair(file, null)) setSaved(null);
              else setError('无法删除已保存的关联');
            }}>忘记</button>
          </div>
        )}
        {mode === 'online' && file && parsed && !parsed.live && (
          <label className="flex items-center gap-2">
            <input type="checkbox" checked={remember} onChange={e => setRemember(e.target.checked)} />
            在此浏览器记住这个 Demo 和视频
          </label>
        )}
      </>}
      <label className="grid gap-1.5">
        <span className="text-white/60">{follows ? '比赛地图 · 跟随比赛' : '比赛地图'}</span>
        <select aria-label="地图选择" className="watch-input" value={map} disabled={follows && preset !== 'none'}
          onChange={e => useWatchStore.getState().setSelectedMapId(e.target.value)}>
          {ACTIVE_DUTY_MAPS.map(m => <option key={m.id} value={m.id}>{m.name}</option>)}
        </select>
      </label>
      {error && <p role="alert" className="text-red-300">{error}</p>}
      <div className="flex items-center justify-between gap-2">
        <span className="text-[11px] text-white/55">{bridge ? '油猴桥接已连接' : mode === 'douyu' ? '斗鱼需要油猴桥接' : '本地解析 Demo，文件不上传'}</span>
        <button type="submit" className="cursor-pointer rounded-full bg-white px-5 py-2 font-medium text-black hover:bg-white/90">{mismatch ? '仍然关联' : '连接'}</button>
      </div>
    </form>
  );
}
