import { useEffect, useRef, useState, type RefObject } from 'react';
import { useLingui } from '@lingui/react/macro';
import { ExternalLink, Maximize2, Minimize2, X } from 'lucide-react';
import { EmbedClock } from '../player/EmbedClock';
import { embedUrl, resolveRoom, type OnlineSource } from '../player/online';
import { replayAt } from '../replays/index';
import { useWatchStore, type VideoLayout } from '../store/useWatchStore';
import { BRIDGE_USERSCRIPT_PATH, getWatch3DBridge } from '../types/bridge';
import { useEventTitle } from './ReplayPicker';

type ClockHandler = (clock: EmbedClock | null) => void;

function PlatformPlayer({ source, onClock, title }: { source: OnlineSource; onClock: ClockHandler; title: string }) {
  const { t } = useLingui();
  const iframe = useRef<HTMLIFrameElement>(null);
  const bridge = useWatchStore(s => s.bridgeConnected);
  const shortRoom = source.platform === 'bilibili' && source.live && source.id.length < 4;
  const [room, setRoom] = useState(shortRoom ? null : source);
  const [error, setError] = useState('');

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

  return room ? (
    <iframe ref={iframe} title={title} src={embedUrl(room, location.origin)}
      allowFullScreen referrerPolicy="strict-origin-when-cross-origin"
      allow="autoplay; encrypted-media; fullscreen; picture-in-picture" />
  ) : (
    <div role="status">
      {error || (bridge ? t`正在解析直播间…` : t`请使用完整房间号，或安装联动脚本解析短号。`)}
    </div>
  );
}

// Keep both media nodes in place through every layout and language change.
// The native element also supplies the texture for the cinema and VR views.
export function Broadcast({ videoRef, onClock, onLayout }: {
  videoRef: RefObject<HTMLVideoElement | null>;
  onClock: ClockHandler;
  onLayout: (layout: VideoLayout) => void;
}) {
  const { t } = useLingui();
  const { video, data } = useWatchStore(s => s.sources);
  const expanded = useWatchStore(s => s.layout === 'focus');
  const ready = useWatchStore(s => s.clockReady);
  const bridge = useWatchStore(s => s.bridgeConnected);
  const source = video?.kind === 'online' ? video.source : null;
  const replay = source && replayAt(source, source.startSec)?.replay;
  const eventTitle = useEventTitle(replay?.series.event ?? '');
  const platform = { twitch: 'Twitch', youtube: 'YouTube', bilibili: t`哔哩哔哩` };
  const title = source ? platform[source.platform] + (source.page ? ' · P' + source.page : '')
    : video?.kind === 'local' ? video.file.name : video?.kind === 'douyu' ? t`斗鱼 · ${video.roomId}` : '';
  const focus = expanded ? t`还原视频` : t`放大视频`;
  return (
    <section className="watch-broadcast" aria-label={t`视频播放器`} data-platform={source?.platform}>
      <div className="broadcast-bar">
        <span className="broadcast-dot" data-on={ready || !source} />
        {source ? <a href={source.url} target="_blank" rel="noreferrer" title={t`在原站打开`}>
          {title}<ExternalLink size={13} />
        </a> : <strong>{title}</strong>}
        <div className="watch-spacer" />
        {source && (ready ? <span className="broadcast-status">{t`已联动`}</span> :
          !bridge && <a className="broadcast-status" href={BRIDGE_USERSCRIPT_PATH} target="_blank" rel="noreferrer"
            title={t`安装脚本后可联动播放器`}>{t`联动脚本`}</a>)}
        <button type="button" className="watch-icon" aria-label={focus} title={focus}
          onClick={() => onLayout(expanded ? 'split' : 'focus')}>
          {expanded ? <Minimize2 size={15} /> : <Maximize2 size={15} />}
        </button>
        <button type="button" className="watch-icon" aria-label={t`关闭播放器`} title={t`关闭播放器`}
          onClick={() => useWatchStore.getState().connect({ data, video: null, auto: false })}>
          <X size={17} />
        </button>
      </div>
      <div className="broadcast-content">
        <video ref={videoRef} playsInline crossOrigin="anonymous" hidden={!!source} />
        {source && <PlatformPlayer key={source.url} source={source} onClock={onClock} title={title} />}
      </div>
      {replay && <div className="broadcast-match">
        <strong>{replay.series.teams[0]}</strong><span>VS</span><strong>{replay.series.teams[1]}</strong>
        <span className="broadcast-event">{eventTitle} · M{replay.number} {replay.map}</span>
      </div>}
    </section>
  );
}
