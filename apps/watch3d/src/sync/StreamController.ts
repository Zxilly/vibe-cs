import { CstvSession } from '../cstv/CstvSession';
import { DouyuPlayer } from '../player/DouyuPlayer';
import { useWatchStore } from '../store/useWatchStore';
import type { Watch3DStreamControllerHandle } from '../types/runtime';
import { ACTIVE_DUTY_MAPS } from '../types/sandbox';
import { SyncEngine } from './SyncEngine';

export function createWatch3DStreamController(video: HTMLVideoElement): Watch3DStreamControllerHandle {
  const store = useWatchStore.getState;
  const sync = new SyncEngine();
  sync.delaySec = store().videoDelaySec;
  sync.locked = store().syncLocked;
  sync.offsetMs = store().syncOffsetMs;
  let playing = store().isPlaying;
  let videoId = 0, sessionId = 0;
  let started = false, adjust = true;
  let animation = 0;

  function report(error: unknown) {
    store().setErrorMessage(error instanceof Error ? error.message : String(error));
  }
  const player = new DouyuPlayer(video, report);
  const session = new CstvSession(error => {
    if (error) report(error);
    else store().setStatusMessage(session.live ? 'CSTV broadcast ended' : 'Demo decoded');
  });

  function playVideo() {
    if (started || !playing || !player.active) return;
    started = true;
    const id = videoId;
    void video.play().catch(error => {
      if (id !== videoId || !started || error.name === 'AbortError') return;
      report(error);
      store().setIsPlaying(false);
    });
  }

  function pauseVideo() {
    if (started) video.pause();
    started = false;
  }

  function update(now: number) {
    animation = requestAnimationFrame(update);
    if (playing && player.live && !video.seeking && (adjust || sync.locked)) {
      if (sync.alignVideo(video, adjust)) {
        adjust = false;
        playVideo();
      } else pauseVideo();
    }
    const frame = sync.frame(session, now, playing, player.active ? video : undefined);
    if (frame !== store().currentFrame) {
      store().setCurrentFrame(frame);
      const mapName = frame?.score.mapName?.trim().toLowerCase();
      if (
        mapName
        && mapName !== store().selectedMapId
        && ACTIVE_DUTY_MAPS.some((entry) => entry.id === mapName)
      ) {
        store().setSelectedMapId(mapName);
      }
    }
  }
  animation = requestAnimationFrame(update);

  function resetVideo() {
    started = false;
    adjust = true;
    sync.resetVideo();
    return ++videoId;
  }

  async function loadFrames(source: string | File) {
    const id = ++sessionId;
    sync.resetFrames();
    store().setCurrentFrame(null);
    try {
      if (typeof source === 'string') await session.connect(source);
      else await session.loadLocalDemo(source);
      if (id === sessionId) store().setStatusMessage(session.live ? 'CSTV connected' : 'Demo ready');
    } catch (error) {
      if (id === sessionId) {
        session.dispose();
        report(error);
      }
    }
  }

  return {
    async connectDouyu(roomId) {
      const id = resetVideo();
      try {
        await player.connect(roomId);
        if (id === videoId) store().setStatusMessage('Douyu connected');
      } catch (error) {
        if (id === videoId) {
          player.dispose();
          report(error);
        }
      }
    },
    connectCstv: loadFrames,
    loadLocalDemo: loadFrames,
    async loadLocalVideo(file) {
      resetVideo();
      player.loadLocalVideo(file);
      playVideo();
    },
    setPlaying(value) {
      playing = value;
      if (!playing) pauseVideo();
      else if (!player.live || !sync.locked && !adjust) playVideo();
      else adjust = true;
    },
    setVolume(volume, muted) {
      video.volume = volume;
      video.muted = muted;
    },
    setVideoDelaySec(seconds) {
      sync.delaySec = seconds;
      adjust = true;
    },
    setSyncOffsetMs(ms) { sync.offsetMs = ms; },
    setSyncLocked(value) { sync.locked = value; },
    dispose() {
      cancelAnimationFrame(animation);
      videoId++;
      sessionId++;
      player.dispose();
      session.dispose();
      store().setCurrentFrame(null);
    },
  };
}
