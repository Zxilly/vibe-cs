export const CLOCK_CONNECT = 'watch3d:connect-clock';

export type ClockCommand =
  | { type: 'read' }
  | { type: 'seek'; time: number }
  | { type: 'play'; playing: boolean }
  | { type: 'volume'; volume: number; muted: boolean };

type Snapshot = { time: number; duration: number; paused: boolean; playbackRate: number };

export function isPlayerUrl(url: URL) {
  const { origin, pathname, searchParams } = url;
  switch (origin) {
    case 'https://www.youtube.com':
      return /^\/embed\/[\w-]{11}$/.test(pathname);
    case 'https://player.twitch.tv':
      return pathname === '/' && (/^\w{1,25}$/.test(searchParams.get('channel') ?? '')
        || /^v[1-9]\d*$/.test(searchParams.get('video') ?? ''));
    case 'https://player.bilibili.com':
      return pathname === '/player.html' && /^BV1[a-zA-Z0-9]{9}$/.test(searchParams.get('bvid') ?? '');
    case 'https://www.bilibili.com':
      return pathname === '/blackboard/live/live-activity-player.html' && /^[1-9]\d*$/.test(searchParams.get('cid') ?? '');
    default:
      return false;
  }
}

/** Each channel belongs to just one iframe navigation. No clock is assumed without a reply. */
export class EmbedClock {
  private readonly iframe?: HTMLIFrameElement;
  private readonly onReady: (ready: boolean) => void;
  private readonly onTime?: (time: number, live: boolean) => void;
  private port?: MessagePort;
  private snapshot: Snapshot | null = null;
  private timer?: number;

  constructor(target: HTMLIFrameElement | MessagePort, onReady: (ready: boolean) => void,
    onTime?: (time: number, live: boolean) => void) {
    this.onReady = onReady;
    this.onTime = onTime;
    if ('postMessage' in target) {
      this.listen(target);
      target.postMessage({ type: 'read' });
    } else {
      this.iframe = target;
      target.addEventListener('load', this.connect);
      if (!target.contentDocument) this.connect();
    }
  }

  private connect = () => {
    this.disconnect();
    if (!this.iframe) return;
    const url = URL.parse(this.iframe.src);
    if (!url || !isPlayerUrl(url) || !this.iframe.contentWindow) return;
    const { port1, port2 } = new MessageChannel();
    this.listen(port1);
    this.iframe.contentWindow.postMessage(CLOCK_CONNECT, url.origin, [port2]);
  };

  private listen(port: MessagePort) {
    this.port = port;
    let lastReply = performance.now();
    let connected = false;
    this.timer = window.setInterval(() => {
      if (performance.now() - lastReply > 2500) {
        if (this.iframe) return this.connect();
        if (this.snapshot) {
          this.snapshot = null;
          this.onReady(false);
        }
      }
      if (connected || !this.iframe) port.postMessage({ type: 'read' });
    }, 100);
    port.onmessage = ({ data }: MessageEvent<Snapshot | null>) => {
      if (port !== this.port) return;
      if (data !== null && (!Number.isFinite(data?.time) || typeof data.duration !== 'number'
        || !(data.duration > 0) || typeof data.paused !== 'boolean'
        || !Number.isFinite(data.playbackRate) || data.playbackRate < 0)) return;
      connected = true;
      lastReply = performance.now();
      const wasReady = !!this.snapshot;
      this.snapshot = data;
      if (data) this.onTime?.(data.time, !Number.isFinite(data.duration));
      if (wasReady !== !!data) this.onReady(!!data);
    };
  }

  private send(command: ClockCommand) {
    if (this.snapshot) this.port?.postMessage(command);
  }

  get duration() { return this.snapshot?.duration ?? NaN; }
  get paused() { return this.snapshot?.paused ?? true; }
  get playbackRate() { return this.snapshot?.playbackRate ?? 1; }
  get currentTime() { return this.snapshot?.time ?? NaN; }
  set currentTime(time: number) {
    if (!this.snapshot || !Number.isFinite(time)) return;
    this.snapshot.time = Math.max(0, Math.min(this.snapshot.duration, time));
    this.send({ type: 'seek', time: this.snapshot.time });
  }

  setPlaying(playing: boolean) { this.send({ type: 'play', playing }); }
  setVolume(volume: number, muted: boolean) { this.send({ type: 'volume', volume, muted }); }

  private disconnect() {
    window.clearInterval(this.timer);
    this.port?.close();
    this.port = undefined;
    if (this.snapshot) {
      this.snapshot = null;
      this.onReady(false);
    }
  }

  dispose() {
    this.iframe?.removeEventListener('load', this.connect);
    this.disconnect();
  }
}
