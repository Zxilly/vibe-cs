import type { EmbedClock } from '../player/EmbedClock';
import { useWatchStore, type VideoSource } from '../store/useWatchStore.ts';

const store = useWatchStore.getState;

function remoteSource(video: VideoSource | null) {
  return video?.kind === 'online' || video?.kind === 'host' ? video.source : null;
}

// With independent Demo playback, only the platform's own controls operate
// the video. For live data and video-only viewing the dock always works.
function linked() {
  const { syncLocked, sources } = store();
  return syncLocked || !(sources.data instanceof File);
}

export class PlatformPlayback {
  private clock: EmbedClock | null = null;
  private linkedUrl?: string;
  private waitUntil = 0;
  private reading = false;

  changeSource(video: VideoSource | null) {
    if (remoteSource(video)?.url !== this.linkedUrl) {
      this.clock = null;
      this.linkedUrl = undefined;
    }
  }

  attach(clock: EmbedClock | null) {
    this.clock = clock;
    this.waitUntil = 0;
    if (!clock) return;
    const { sources, volume, isMuted, isPlaying } = store();
    this.linkedUrl = remoteSource(sources.video)?.url;
    // In-page mode must adopt the existing player's state without changing it.
    if (sources.video?.kind === 'online') {
      if (!isPlaying) this.setPlaying(false);
      if (isMuted) clock.setVolume(volume, true);
    }
    this.update(performance.now());
  }

  get vod() {
    const source = remoteSource(store().sources.video);
    if (this.clock && source && !source.live && Number.isFinite(this.clock.duration)) return this.clock;
  }

  get waiting() {
    const source = remoteSource(store().sources.video);
    // Hold only a previously linked VOD. Without a userscript a local Demo
    // must still play, even when an independent iframe is present.
    return !this.clock && !!source && !source.live && this.linkedUrl === source.url && store().syncLocked;
  }

  update(now: number) {
    if (!this.clock || !linked() || now < this.waitUntil) return;
    const { isPlaying, setIsPlaying } = store();
    const playing = !this.clock.paused;
    if (isPlaying === playing) return;
    this.reading = true;
    try {
      setIsPlaying(playing);
    } finally {
      this.reading = false;
    }
  }

  setPlaying(value: boolean) {
    if (!this.clock || !linked() || this.reading) return;
    // A previous snapshot may still be in flight. Always forward a user's
    // latest command, then allow several 100 ms samples for acknowledgement.
    this.waitUntil = performance.now() + 350;
    this.clock.setPlaying(value);
  }

  setVolume(volume: number, muted: boolean) {
    this.clock?.setVolume(volume, muted);
  }
}
