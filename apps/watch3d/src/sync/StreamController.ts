import { i18n } from '@lingui/core';
import { CstvSession } from '../cstv/CstvSession';
import { DouyuPlayer } from '../player/DouyuPlayer';
import type { EmbedClock } from '../player/EmbedClock';
import { autoVideo, matchDemo } from '../replays/index';
import { savedPair } from '../replays/pairing';
import { useWatchStore, type VideoSource } from '../store/useWatchStore';
import { ACTIVE_DUTY_MAPS, type SandboxFrame } from '../types/sandbox';
import { PlatformPlayback } from './PlatformPlayback';
import { SyncEngine } from './SyncEngine';

export function createWatch3DStreamController(
  video: HTMLVideoElement,
  onSandboxFrame?: (frame: SandboxFrame | null) => void,
) {
  const store = useWatchStore.getState;
  const sync = new SyncEngine();
  sync.delaySec = store().videoDelaySec;
  sync.locked = store().syncLocked;
  sync.playbackRate = store().playbackRate;
  let playing = store().isPlaying;
  let videoId = 0, sessionId = 0;
  let started = false, adjust = true;
  let lastFrame: SandboxFrame | null = null;
  let lastUiSyncMs = 0;
  let requestedSec: number | undefined;
  let jumpAfter = 0;
  const platform = new PlatformPlayback();
  let identified = false;

  function vodClock() {
    if (player.active && (!player.live || session.live)) return video;
    return platform.vod;
  }

  function identifyDemo(frame: SandboxFrame) {
    const { sources, connect } = store();
    if (!sources.auto || sources.video?.kind === 'host' || !(sources.data instanceof File)) return;
    const { ctName, tName, mapName } = frame.score;
    if (!mapName || ctName === 'CT' || tName === 'T') return;
    identified = true;
    if (savedPair(sources.data)) return;
    const matches = matchDemo(sources.data.name, frame.score);
    const found = autoVideo(matches);
    const current = sources.video?.kind === 'online' ? sources.video.source : null;
    if (found?.url !== current?.url) {
      connect({ ...sources, video: found && { kind: 'online', source: found } });
    }
    if (!found) store().setStatusMessage(matches.length > 1
      ? i18n._('有多场相同对阵，请在回放索引中选择') : i18n._('未匹配到录像，可在信号源中手动关联'));
  }

  function report(error: unknown) {
    store().setErrorMessage(error instanceof Error ? error.message : String(error));
  }
  const player = new DouyuPlayer(video, report);
  const session = new CstvSession(error => {
    if (error) report(error);
    else store().setStatusMessage(session.live ? i18n._('CSTV 直播已结束') : i18n._('Demo 解码完成'));
  });

  function playVideo() {
    if (started || !playing || !player.active) return;
    started = true;
    const id = videoId;
    void video.play().catch(error => {
      if (id !== videoId || !started || error.name === 'AbortError') return;
      if (error.name === 'NotAllowedError' && !video.muted) {
        video.muted = true;
        if (!store().isMuted) store().toggleMuted();
        store().setStatusMessage(i18n._('已静音自动播放，点击音量图标取消静音'));
        void video.play().catch(err => {
          if (id !== videoId || !started || err.name === 'AbortError') return;
          report(err);
          store().setIsPlaying(false);
        });
        return;
      }
      report(error);
      store().setIsPlaying(false);
    });
  }

  function pauseVideo() {
    if (started) video.pause();
    started = false;
  }

  function update(now: number) {
    platform.update(now);
    if (playing && player.live && !video.seeking && (adjust || sync.locked)) {
      if (sync.alignVideo(video, adjust)) {
        adjust = false;
        playVideo();
      } else pauseVideo();
    }
    const clock = vodClock();
    const data = store().sources.data;
    if (clock && data instanceof File && requestedSec === undefined) {
      const jump = sync.videoJump(session, clock);
      const pending = store().demoTimeline?.pendingSec;
      if (jump !== undefined && (pending === undefined || Math.abs(pending - jump) > 36)) {
        if (!session.durationSec) {
          store().setStatusMessage(i18n._('正在重新解析早于缓存的 Demo 片段…'));
          void loadFrames(data);
          return;
        }
        sync.seek(session, jump);
        store().setDemoTimeline(sync.range(session));
        requestedSec = jump;
        jumpAfter = now;
      }
    }
    if (requestedSec !== undefined && data instanceof File) {
      if (now < jumpAfter) return;
      const target = requestedSec;
      requestedSec = undefined;
      if (!session.timeline.first || target < session.timeline.first.matchTimeSec || target > session.timeline.last!.matchTimeSec + 36) {
        const id = ++sessionId;
        void session.loadLocalDemo(data, target).catch(error => {
          if (id === sessionId) {
            store().setDemoTimeline(null);
            report(error);
          }
        });
        return;
      }
      session.advance(target);
    }
    if (data instanceof File && store().demoTimeline?.pendingSec !== undefined && !session.timeline.first) return;
    const frame = sync.frame(session, now, playing && (session.live || !platform.waiting), clock);
    if (!frame && store().demoTimeline?.pendingSec !== undefined) return;
    if (frame !== lastFrame) {
      if (!identified && !session.live && frame) identifyDemo(frame);
      const prev = lastFrame;
      lastFrame = frame;
      onSandboxFrame?.(frame);
      const mapName = frame?.score.mapName?.trim().toLowerCase();
      if (
        mapName
        && mapName !== store().selectedMapId
        && ACTIVE_DUTY_MAPS.some((entry) => entry.id === mapName)
      ) {
        store().setSelectedMapId(mapName);
      }
      const importantChange = !frame || !prev || store().demoTimeline?.pendingSec !== undefined
        || frame.score.ctScore !== prev.score.ctScore
        || frame.score.tScore !== prev.score.tScore
        || frame.score.roundNumber !== prev.score.roundNumber
        || frame.score.roundPhase !== prev.score.roundPhase
        || frame.observer?.name !== prev.observer?.name
        || frame.observer?.targetPlayerId !== prev.observer?.targetPlayerId
        || (frame.killFeed?.length ?? 0) !== (prev.killFeed?.length ?? 0);
      const { selectedPlayerId, showInputs, povId } = store();
      const tracking = selectedPlayerId && (showInputs || povId);
      if (importantChange || now - lastUiSyncMs >= (tracking ? 32 : 100)) {
        lastUiSyncMs = now;
        store().setCurrentFrame(frame);
        store().setDemoTimeline(sync.range(session));
      }
    } else if (frame && now - lastUiSyncMs >= 250 && (store().demoTimeline?.endSec !== session.timeline.last?.matchTimeSec
        || store().demoTimeline?.roundTicks !== session.index?.rounds)) {
      // A paused video pins the first frame while the decoder fills the range.
      lastUiSyncMs = now;
      store().setDemoTimeline(sync.range(session));
    }
  }

  function resetVideo() {
    started = false;
    adjust = true;
    sync.resetVideo();
    return ++videoId;
  }

  async function loadFrames(source: string | File | null) {
    const id = ++sessionId;
    requestedSec = undefined;
    identified = false;
    sync.resetFrames();
    lastFrame = null;
    onSandboxFrame?.(null);
    store().setCurrentFrame(null);
    store().setDemoTimeline(null);
    if (!source) {
      session.dispose();
      return;
    }
    try {
      if (typeof source === 'string') await session.connect(source);
      else await session.loadLocalDemo(source);
      if (id === sessionId) store().setStatusMessage(session.live ? i18n._('CSTV 已连接') : '');
    } catch (error) {
      if (id === sessionId) {
        session.dispose();
        report(error);
      }
    }
  }

  return {
    update,
    timeline: session.timeline,
    loadFrames,
    async loadVideo(source: VideoSource | null) {
      const id = resetVideo();
      platform.changeSource(source);
      if (source?.kind === 'local') {
        player.loadLocalVideo(source.file);
        video.playbackRate = sync.locked ? sync.playbackRate : 1;
        playVideo();
        return;
      }
      if (source?.kind !== 'douyu') {
        player.dispose();
        return;
      }
      try {
        await player.connect(source.roomId);
        if (id === videoId) store().setStatusMessage(i18n._('斗鱼已连接'));
      } catch (error) {
        if (id === videoId) {
          player.dispose();
          report(error);
        }
      }
    },
    attachEmbed(clock: EmbedClock | null) {
      platform.attach(clock);
    },
    setPlaying(value: boolean) {
      playing = value;
      platform.setPlaying(value);
      if (!playing) pauseVideo();
      else if (!player.live || !sync.locked && !adjust) playVideo();
      else adjust = true;
    },
    setPlaybackRate(rate: number) {
      sync.playbackRate = rate;
      if (store().sources.video?.kind === 'local' && sync.locked) video.playbackRate = rate;
    },
    setVolume(volume: number, muted: boolean) {
      platform.setVolume(volume, muted);
      video.volume = volume;
      video.muted = muted;
    },
    setVideoDelaySec(seconds: number) {
      sync.delaySec = seconds;
      adjust = true;
    },
    setSyncLocked(value: boolean) {
      sync.locked = value;
      if (store().sources.video?.kind === 'local') video.playbackRate = value ? sync.playbackRate : 1;
      if (value) platform.update(performance.now());
    },
    setOffsetSec(value: number) { sync.offsetSec = value; },
    calibrate() {
      const clock = vodClock();
      if (!clock || session.live) return;
      const offset = sync.calibrate(clock);
      if (offset === undefined) return;
      store().setOffsetSec(offset);
      if (!store().syncLocked) store().toggleSyncLock();
    },
    seekDemo(matchTimeSec: number) {
      if (session.live && sync.locked && player.active) {
        sync.locked = false;
        if (store().syncLocked) store().toggleSyncLock();
      }
      const range = store().demoTimeline;
      requestedSec = undefined;
      const frame = sync.seek(session, matchTimeSec, vodClock(), range?.durationSec);
      if (!frame && range) {
        requestedSec = matchTimeSec;
        jumpAfter = performance.now() + 120;
        store().setDemoTimeline({ ...range, currentSec: matchTimeSec, pendingSec: matchTimeSec });
      }
      if (frame) {
        lastFrame = frame;
        onSandboxFrame?.(frame);
        store().setCurrentFrame(frame);
        store().setDemoTimeline(sync.range(session));
      }
    },
    dispose() {
      videoId++;
      sessionId++;
      lastFrame = null;
      onSandboxFrame?.(null);
      player.dispose();
      session.dispose();
      store().setCurrentFrame(null);
      store().setDemoTimeline(null);
    },
  };
}
