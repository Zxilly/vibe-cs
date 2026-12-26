import type { CstvSession } from '../cstv/CstvSession';

type PlaybackClock = Pick<HTMLVideoElement, 'currentTime' | 'duration' | 'paused' | 'playbackRate'>;

export class SyncEngine {
  delaySec = 0;
  // Video time at the first Demo tick. Can be negative when the recording starts late.
  offsetSec = 0;
  locked = true;
  playbackRate = 1;
  private position?: number;
  private pending?: number;
  private demoStart?: number;
  private lastUpdate?: number;
  private videoEpoch?: number;
  private lastEdge?: number;

  resetVideo() {
    this.videoEpoch = this.lastEdge = undefined;
  }

  resetFrames() {
    this.pending = this.position = this.demoStart = this.lastUpdate = undefined;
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

  calibrate(video: PlaybackClock) {
    if (this.position === undefined || this.demoStart === undefined || !Number.isFinite(video.currentTime)) return;
    return Math.round((video.currentTime - (this.position - this.demoStart)) * 10) / 10;
  }

  // A platform seek may lie outside the decoded window in either direction.
  videoJump(session: CstvSession, video: PlaybackClock) {
    const { first, last } = session.timeline;
    if (!this.locked || session.live || !first || !last || !Number.isFinite(video.currentTime)) return;
    this.demoStart ??= first.matchTimeSec;
    const target = Math.min(session.durationSec ?? Infinity, this.demoStart + Math.max(0, video.currentTime - this.offsetSec));
    if (target < first.matchTimeSec - 0.25 ||
        (session.durationSec && target > last.matchTimeSec + 36 && !session.ended)) return target;
  }

  frame(session: CstvSession, now: number, playing: boolean, video?: PlaybackClock) {
    const { first, last } = session.timeline;
    if (!first || !last) return null;
    const elapsed = playing && this.lastUpdate !== undefined ? Math.min((now - this.lastUpdate) / 1000, 0.1) : 0;
    this.lastUpdate = now;
    this.demoStart ??= first.matchTimeSec;

    // Desired sync target when locked to a video stream.
    let videoTarget: number | undefined;
    if (this.locked && video && Number.isFinite(video.currentTime)) {
      if (!session.live) {
        videoTarget = this.demoStart + video.currentTime - this.offsetSec;
      } else if (this.videoEpoch !== undefined) {
        const candidate = last.matchTimeSec + (this.videoEpoch + video.currentTime - last.serverTimeMs / 1000);
        // Only lock to video when it lies safely inside the CSTV buffer; if the live video
        // is ahead of CSTV (e.g. Douyu -12s vs Major CSTV -90s), NEVER slam onto last.matchTimeSec
        // (which causes 3s freeze/teleport cycles on every fragment).
        if (candidate >= first.matchTimeSec && candidate <= last.matchTimeSec - 2.5) {
          videoTarget = candidate;
        }
      }
    }

    if (this.pending !== undefined) {
      const target = Math.min(session.durationSec ?? Infinity, videoTarget ?? this.pending);
      if (!session.ended && target > last.matchTimeSec) {
        session.advance(target);
        return null;
      }
      this.pending = undefined;
      this.position = target;
      this.lastUpdate = now;
    }
    this.position ??= videoTarget ?? (session.live ? Math.max(first.matchTimeSec, last.matchTimeSec - 4.5) : this.demoStart);
    let rate = session.live ? 1 : this.playbackRate;
    if (videoTarget !== undefined) {
      const err = videoTarget - this.position;
      const speed = video?.playbackRate ?? 1;
      if (video?.paused || speed === 0 || videoTarget < this.demoStart || Math.abs(err) > 1.5) {
        this.position = videoTarget;
        rate = 0;
      } else {
        // Smooth coarse clock samples around the actual playback speed.
        rate = speed * Math.max(0.85, Math.min(1.15, 1 + err * 0.6));
      }
    } else if (session.live) {
      // Smooth adaptive jitter buffer targeting ~4.5s behind live edge so playhead never starves.
      const bufferedAhead = last.matchTimeSec - this.position;
      if (bufferedAhead < 1.0) rate = 0.5;
      else if (bufferedAhead < 2.2) rate = 0.78;
      else if (bufferedAhead < 3.5) rate = 0.92;
      else if (bufferedAhead > 8.5) rate = 1.12;
      else if (bufferedAhead > 6.5) rate = 1.04;
    }

    const time = this.position + elapsed * rate;
    this.position = Math.max(first.matchTimeSec, Math.min(last.matchTimeSec, time));
    session.advance(this.position);
    return session.timeline.atTime(this.position);
  }

  seek(session: CstvSession, matchTimeSec: number, video?: PlaybackClock, durationSec = session.durationSec) {
    const { first, last } = session.timeline;
    this.demoStart ??= first?.matchTimeSec;
    if (this.demoStart === undefined) return null;
    const full = !session.live && durationSec;
    if (!full && (!first || !last)) return null;
    const clamped = full ? Math.max(this.demoStart, Math.min(full, matchTimeSec))
      : Math.max(first!.matchTimeSec, Math.min(last!.matchTimeSec, matchTimeSec));
    this.position = clamped;
    this.pending = !first || !last || clamped > last.matchTimeSec || clamped < first.matchTimeSec ? clamped : undefined;
    this.lastUpdate = performance.now();
    if (!session.live && this.locked && video && Number.isFinite(video.duration) && video.duration > 0) {
      const target = clamped - this.demoStart + this.offsetSec;
      const bounded = Math.max(0, Math.min(video.duration, target));
      // Allow rounding at either endpoint. Outside the recording, a locked
      // clock would pull the Demo back to the nearest video frame.
      if (Math.abs(target - bounded) > 1e-6) this.locked = false;
      else if (video.currentTime !== bounded) video.currentTime = bounded;
    }
    if (this.pending !== undefined) return null;
    session.advance(clamped);
    return session.timeline.atTime(clamped);
  }

  range(session: CstvSession) {
    const { first, last } = session.timeline;
    if (!first || !last) return null;
    return {
      startSec: first.matchTimeSec,
      originSec: this.demoStart ?? first.matchTimeSec,
      endSec: last.matchTimeSec,
      currentSec: this.position ?? last.matchTimeSec,
      isLive: session.live,
      pendingSec: this.pending,
      durationSec: session.durationSec,
      rounds: session.index?.rounds,
    };
  }
}
