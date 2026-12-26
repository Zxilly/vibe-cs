import { CLOCK_CONNECT, isPlayerUrl, type ClockCommand } from '../src/player/EmbedClock.ts';

export function isWatchOrigin(origin: string) {
  return origin === 'https://cs-watch.zxilly.com' || /^http:\/\/(?:localhost|127\.0\.0\.1)(?::\d+)?$/.test(origin);
}

function control(video: HTMLVideoElement, command: ClockCommand) {
  switch (command?.type) {
    case 'play':
      if (command.playing === true) void video.play().catch(() => { /* browser may require user interaction */ });
      else if (command.playing === false) video.pause();
      break;
    case 'seek':
      if (Number.isFinite(video.duration) && Number.isFinite(command.time)) {
        video.currentTime = Math.min(video.duration, Math.max(0, command.time));
      }
      break;
    case 'volume':
      if (Number.isFinite(command.volume) && typeof command.muted === 'boolean') {
        video.volume = Math.min(1, Math.max(0, command.volume));
        video.muted = command.muted;
      }
      break;
  }
}

/** Both embedding directions expose only the media clock on this private port. */
export function serveClock(port: MessagePort, onFirstRead?: () => void) {
  let presented: HTMLVideoElement | undefined;
  function sample(command?: ClockCommand) {
    const video = document.querySelector<HTMLVideoElement>(
      '#movie_player video.html5-main-video, [data-a-target="video-player"] video, #bilibili-player video, #live-player video, #js-player-video video'
    ) ?? document.querySelector('video');
    // A seek can return a playing element to HAVE_METADATA while buffering.
    if (!video || !video.readyState || !(video.duration > 0) || (video !== presented && video.readyState < 2)
      || video.closest?.('.ad-showing')) {
      presented = undefined;
      port.postMessage(null);
      return;
    }
    presented = video;
    if (command) control(video, command);
    const duration = video.closest?.('.ytp-live') ? Infinity : video.duration;
    port.postMessage({
      time: video.currentTime, duration, paused: video.paused,
      playbackRate: video.seeking || video.readyState < 3 ? 0 : video.playbackRate ?? 1,
    });
  }
  port.onmessage = event => {
    onFirstRead?.();
    onFirstRead = undefined;
    sample(event.data);
  };
  sample();
}

export function installEmbedClock() {
  if (window.parent === window || window.parent !== window.top || !isPlayerUrl(new URL(location.href))) return;
  window.addEventListener('message', event => {
    if (!event.isTrusted || event.source !== window.parent || !isWatchOrigin(event.origin)
      || event.data !== CLOCK_CONNECT || event.ports.length !== 1) return;

    serveClock(event.ports[0]);
  });
}
