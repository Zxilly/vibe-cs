import type Hls from 'hls.js';
import mpegts from 'mpegts.js';
import { getWatch3DBridge } from '../types/bridge';
import { flvLoader, hlsLoader } from './bridgeLoaders';

export class DouyuPlayer {
  private request?: AbortController;
  private player?: mpegts.Player | Hls;
  private localUrl?: string;
  private readonly video: HTMLVideoElement;
  private readonly report: (error: unknown) => void;

  constructor(video: HTMLVideoElement, report: (error: unknown) => void) {
    this.video = video;
    this.report = report;
  }

  get live() { return !!this.player; }
  get active() { return this.live || !!this.localUrl; }

  async connect(roomId: string) {
    this.dispose();
    const bridge = getWatch3DBridge();
    if (!bridge) throw new Error('Watch3D Bridge is not installed');
    this.request = new AbortController();
    const { signal } = this.request;
    const stream = await bridge.resolveDouyuStream(roomId, { signal });
    signal.throwIfAborted();
    if (!stream.isLive) throw new Error('Douyu room is offline');
    const { flvUrl, hlsUrl, headers } = stream;
    if (flvUrl && mpegts.isSupported()) {
      const player = mpegts.createPlayer({ type: 'flv', isLive: true, url: flvUrl }, {
        customLoader: flvLoader(bridge, headers),
        lazyLoad: false, liveBufferLatencyChasing: false, liveSync: false,
        autoCleanupSourceBuffer: true,
        autoCleanupMinBackwardDuration: 300, autoCleanupMaxBackwardDuration: 360,
      });
      this.player = player;
      player.on(mpegts.Events.ERROR, (type, detail, info) => {
        if (!signal.aborted) {
          const reason = typeof info === 'object' && info && 'msg' in info && info.msg ? ` (${String(info.msg)})` : '';
          this.report(new Error(`${type}: ${detail}${reason}`));
        }
      });
      player.attachMediaElement(this.video);
      player.load();
    } else if (hlsUrl) {
      const { default: HlsCtor } = await import('hls.js');
      signal.throwIfAborted();
      if (!HlsCtor.isSupported()) throw new Error('No supported Douyu playback format');
      const hls = new HlsCtor({ loader: hlsLoader(bridge, headers), backBufferLength: 360,
        maxBufferLength: 200, maxBufferSize: 0, maxLiveSyncPlaybackRate: 1 });
      this.player = hls;
      hls.on(HlsCtor.Events.ERROR, (_, data) => {
        if (data.fatal && !signal.aborted) this.report(data.error);
      });
      hls.attachMedia(this.video);
      hls.loadSource(hlsUrl);
    } else throw new Error('No supported Douyu playback format');
  }

  loadLocalVideo(file: File) {
    this.dispose();
    this.request = new AbortController();
    this.video.addEventListener('error', () => this.report(new Error(
      this.video.error?.message || 'Video playback failed')), { signal: this.request.signal });
    this.localUrl = URL.createObjectURL(file);
    this.video.src = this.localUrl;
  }

  dispose() {
    this.request?.abort();
    if (!this.active) return;
    this.video.pause();
    this.player?.destroy();
    this.player = undefined;
    this.video.removeAttribute('src');
    this.video.load();
    if (this.localUrl) URL.revokeObjectURL(this.localUrl);
    this.localUrl = undefined;
  }
}
