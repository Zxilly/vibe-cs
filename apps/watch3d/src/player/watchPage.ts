import { EmbedClock } from './EmbedClock.ts';
import { mediaKey, panelSource, type PageSource } from './platform.ts';
import { parseOnlineSource } from './online.ts';
import { replayAt } from '../replays/index.ts';
import { useWatchStore } from '../store/useWatchStore.ts';

/** The parent owns the media. Never load a second player or start a default live stream here. */
export function listenToWatchPage(attach: (clock: EmbedClock | null) => void) {
  let clock: EmbedClock | null = null;

  function connect(event: MessageEvent) {
    const page = panelSource(event, window.parent);
    if (!page) return;
    clock?.dispose();
    // Link timestamps are only hints until the first sample. They need not
    // coincide with a map boundary or even the current position in an SPA.
    const url = new URL(page.url);
    url.searchParams.delete('t');
    const base = page.startSec ? parseOnlineSource(url.href)! : page;
    const youtube = base.platform === 'youtube' ? {
      live: parseOnlineSource('youtube.com/live/' + base.id)!,
      vod: parseOnlineSource('youtube.com/watch?v=' + base.id)!,
    } : null;
    function follow(time: number, live?: boolean) {
      const state = useWatchStore.getState();
      const { data, video: current } = state.sources;
      // A chosen Demo pins its map during calibration, including seeks to
      // just before the indexed start. Changing media or part still clears it.
      if (data && current?.kind === 'host' && mediaKey(current.source) === mediaKey(base)) return;
      const media: PageSource = youtube && live !== undefined ? (live ? youtube.live : youtube.vod) : base;
      const anchor = media.platform !== 'douyu' && !live ? replayAt(media, time) : undefined;
      const source = anchor?.source ?? media;
      if (current?.kind === 'host' && current.source.url === source.url) return;
      if (state.clockReady) attach(null);
      state.connect({ data: null, video: { kind: 'host', source }, auto: false });
      if (anchor) state.setSelectedMapId('de_' + anchor.replay.map.toLowerCase());
      if (state.clockReady) attach(clock);
    }
    follow(page.startSec);
    clock = new EmbedClock(event.ports[0], ready => attach(ready ? clock : null), follow);
  }

  window.addEventListener('message', connect);
  return () => {
    window.removeEventListener('message', connect);
    clock?.dispose();
  };
}
