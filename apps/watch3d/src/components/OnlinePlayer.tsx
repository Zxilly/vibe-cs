import { useEffect, useRef, useState } from 'react';
import { ExternalLink, Maximize2, Minimize2, X } from 'lucide-react';
import { EmbedClock } from '../player/EmbedClock';
import { embedUrl, resolveRoom, type OnlineSource } from '../player/online';
import { replayAt, replayName } from '../replays/index';
import { useWatchStore } from '../store/useWatchStore';
import { BRIDGE_USERSCRIPT_PATH, getWatch3DBridge } from '../types/bridge';
import type { CameraPreset } from '../types/sandbox';

const platforms = { twitch: 'Twitch', youtube: 'YouTube', bilibili: '哔哩哔哩' };

export function OnlinePlayer({ source, onClock, onSelectPreset }: {
  source: OnlineSource;
  onClock: (clock: EmbedClock | null) => void;
  onSelectPreset: (preset: CameraPreset) => void;
}) {
  const iframe = useRef<HTMLIFrameElement>(null);
  const expanded = useWatchStore(s => s.cameraPreset === 'stream');
  const ready = useWatchStore(s => s.clockReady);
  const bridge = useWatchStore(s => s.bridgeConnected);
  const shortRoom = source.platform === 'bilibili' && source.live && source.id.length < 4;
  const [room, setRoom] = useState(shortRoom ? null : source);
  const [error, setError] = useState('');
  const replay = replayAt(source, source.startSec)?.replay;
  const title = platforms[source.platform] + (source.live ? ' 直播' : source.page ? ' · P' + source.page : '');

  useEffect(() => {
    const api = getWatch3DBridge();
    if (!shortRoom || !api) return;
    let cancelled = false;
    resolveRoom(source, api.fetchText).then(
      resolved => { if (!cancelled) setRoom(resolved); },
      reason => { if (!cancelled) setError(String(reason)); },
    );
    return () => { cancelled = true; };
  }, [source, shortRoom, bridge]);

  useEffect(() => {
    if (!iframe.current || !room || !bridge) return;
    const clock = new EmbedClock(iframe.current, connected => onClock(connected ? clock : null));
    return () => clock.dispose();
  }, [room, bridge, onClock]);

  return (
    <section aria-label="在线播放器" className={'watch-online watch3d-glass' + (expanded ? ' expanded' : '')}>
      <div className="flex items-center gap-2 px-3 py-1.5 text-[11px]">
        <a className="flex shrink-0 items-center gap-1 hover:underline" href={source.url} target="_blank" rel="noreferrer"
          title="在原站打开">{title} <ExternalLink size={12} /></a>
        <span className="flex-1 truncate text-white/60">{replay ? replayName(replay) : ''}</span>
        {ready ? <span className="text-emerald-300">已联动</span> :
          <a href={BRIDGE_USERSCRIPT_PATH} className="shrink-0 text-sky-200 hover:underline" target="_blank" rel="noreferrer"
            title="安装或更新油猴脚本后，可通过下方控制栏操作播放器">联动脚本</a>}
        <button type="button" aria-label={expanded ? '小窗观看' : '放大视频'}
          onClick={() => onSelectPreset(expanded ? 'sandbox' : 'stream')} className="cursor-pointer p-1">
          {expanded ? <Minimize2 size={14} /> : <Maximize2 size={14} />}
        </button>
        <button type="button" aria-label="关闭在线播放器" className="cursor-pointer p-1" onClick={() => {
          const state = useWatchStore.getState();
          state.connect({ data: state.sources.data, video: null, auto: false });
          if (expanded) onSelectPreset('sandbox');
        }}><X size={15} /></button>
      </div>
      {room ? (
        <iframe ref={iframe} key={room.url} title={title} src={embedUrl(room, location.origin)}
          className="watch-embed" data-platform={source.platform} allowFullScreen
          referrerPolicy="strict-origin-when-cross-origin" allow="autoplay; encrypted-media; fullscreen; picture-in-picture" />
      ) : (
        <div className="grid aspect-video place-items-center px-6 text-sm">
          {error || (bridge ? '正在解析直播间…' : '请使用完整房间号，或安装联动脚本解析短号。')}
        </div>
      )}
    </section>
  );
}
