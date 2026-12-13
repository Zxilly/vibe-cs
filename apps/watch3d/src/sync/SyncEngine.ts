import type { CstvSession } from '../cstv/CstvSession';

export class SyncEngine {
  delaySec = 0;
  offsetMs = 0;
  locked = true;
  private position?: number;
  private demoStart?: number;
  private lastUpdate?: number;
  private videoEpoch?: number;
  private lastEdge?: number;

  resetVideo() {
    this.videoEpoch = this.lastEdge = undefined;
  }

  resetFrames() {
    this.position = this.demoStart = this.lastUpdate = undefined;
  }

  // Wait for delay to accumulate before starting or moving playback.
  alignVideo(video: HTMLVideoElement, force: boolean) {
    const ranges = video.buffered;
    const i = ranges.length - 1;
    if (i < 0) return false;
    const edge = ranges.end(i);
    if (edge !== this.lastEdge) {
      this.videoEpoch = Date.now() / 1000 - edge;
      this.lastEdge = edge;
    }
    const target = edge - Math.max(0.5, this.delaySec);
    if (target < ranges.start(i)) return false;
    if (Math.abs(video.currentTime - target) > (force ? 0.05 : 2)) {
      video.currentTime = target;
    }
    return true;
  }

  frame(session: CstvSession, now: number, playing: boolean, video?: HTMLVideoElement) {
    const { first, last } = session.timeline;
    if (!first || !last) return null;
    const elapsed = playing && this.lastUpdate !== undefined ? Math.min((now - this.lastUpdate) / 1000, 0.1) : 0;
    this.lastUpdate = now;
    this.demoStart ??= first.matchTimeSec;
    let rate = 1;
    if (session.live && this.position !== undefined && !(this.locked && video && this.videoEpoch !== undefined)) {
      const bufferedAhead = last.matchTimeSec - this.position;
      if (bufferedAhead < 1.8) rate = 0.92;
      else if (bufferedAhead > 7.5) rate = 1.08;
    }
    let time = (this.position ?? (session.live ? Math.max(first.matchTimeSec, last.matchTimeSec - 4.5) : this.demoStart))
      + elapsed * rate;
    if (this.locked && video) {
      if (!session.live) time = this.demoStart + video.currentTime;
      else if (this.videoEpoch !== undefined) {
        time = last.matchTimeSec + (this.videoEpoch + video.currentTime - last.serverTimeMs / 1000);
      }
    }
    this.position = Math.max(first.matchTimeSec, Math.min(last.matchTimeSec, time));
    const target = this.position + this.offsetMs / 1000;
    session.advance(target);
    return session.timeline.atTime(target);
  }

  seek(session: CstvSession, matchTimeSec: number, video?: HTMLVideoElement) {
    const { first, last } = session.timeline;
    if (!first || !last) return null;
    const clamped = Math.max(first.matchTimeSec, Math.min(last.matchTimeSec, matchTimeSec));
    this.position = clamped;
    this.lastUpdate = performance.now();
    this.demoStart ??= first.matchTimeSec;
    if (!session.live && this.locked && video && Number.isFinite(video.duration)) {
      const targetVideoSec = Math.max(0, Math.min(video.duration || Infinity, clamped - this.demoStart));
      if (Math.abs(video.currentTime - targetVideoSec) > 0.15) {
        video.currentTime = targetVideoSec;
      }
    }
    session.advance(clamped);
    return session.timeline.atTime(clamped);
  }

  range(session: CstvSession) {
    const { first, last } = session.timeline;
    if (!first || !last) return null;
    return {
      startSec: first.matchTimeSec,
      endSec: last.matchTimeSec,
      currentSec: this.position ?? last.matchTimeSec,
      isLive: session.live,
    };
  }
}
