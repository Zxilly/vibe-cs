// Keep the platform's media, overlays and controls in their original DOM tree.
// Manual popovers put them above transformed/clipped page ancestors without
// detaching the media element, which would interrupt playback on several sites.
function playerShell() {
  // Include YouTube's sibling playability/login screen when present.
  const yt = document.querySelector<HTMLElement>('#movie_player');
  if (yt) return yt.closest<HTMLElement>('#player, #player-full-bleed-container') ?? yt;
  const container = document.querySelector<HTMLElement>('#js-player-video-case');
  if (container && container.parentElement?.querySelector('#js-player-controlbar')) return container.parentElement;
  return document.querySelector<HTMLElement>(
    '#bilibili-player .bpx-player-video-area, #live-player-ctnr, [data-a-target="video-player"], #js-player-video-case'
  ) ?? document.querySelector<HTMLElement>('#bilibili-player, #live-player, #js-player-video')
    ?? document.querySelector('video');
}

export function presentPlayer(slot: HTMLElement, yieldToPage: () => void) {
  const style = document.createElement('style');
  document.head.append(style);
  let player: HTMLElement | null = null;
  let raised = false;

  function position() {
    const { x, y, width, height } = slot.getBoundingClientRect();
    style.textContent = `
      html { overflow: hidden !important; overscroll-behavior: none !important }
      [data-watch3d-player]:not(:fullscreen) {
        position: fixed !important; inset: ${y}px auto auto ${x}px !important;
        width: ${width}px !important; height: ${height}px !important;
        min-width: 0 !important; min-height: 0 !important; max-width: none !important; max-height: none !important;
        margin: 0 !important; padding: 0 !important; border: 0 !important; border-radius: 7px !important;
        box-sizing: border-box !important; transform: none !important; transition: none !important;
        overflow: hidden !important; background: #000 !important; z-index: 2147483647 !important;
      }
      [data-watch3d-player]::backdrop { pointer-events: none; background: transparent }
      [data-watch3d-player] :is(.playing-mode, .paused-mode) .html5-main-video {
        inset: 0 !important; width: 100% !important; height: 100% !important; object-fit: contain !important;
      }
      [data-watch3d-player] .ytp-chrome-bottom { left: 12px !important; right: 12px !important; width: auto !important }
    `;
  }

  function release() {
    if (player) {
      if (raised) {
        if (player.matches(':popover-open')) player.hidePopover();
        player.removeAttribute('popover');
      }
      player.removeAttribute('data-watch3d-player');
    }
    player = null;
    raised = false;
  }

  function refresh() {
    const next = playerShell();
    if (next !== player) {
      release();
      if (!next) return;
      player = next;
      player.setAttribute('data-watch3d-player', '');
      if (typeof player.showPopover === 'function' && !player.hasAttribute('popover')) {
        player.popover = 'manual';
        raised = true;
      }
    }
    // Moving a player between the site's normal and theater trees hides a popover.
    if (raised && player && !player.matches(':popover-open, :fullscreen')) {
      player.showPopover();
    }
  }

  const observer = new ResizeObserver(position);
  observer.observe(slot);
  window.addEventListener('resize', position);
  document.addEventListener('fullscreenchange', refresh);
  position();
  refresh();
  // SPA navigation and late player mounts can replace a shell without reloading the page.
  const poll = window.setInterval(() => {
    // Never put the video above platform dialogs that require user interaction.
    const overlay = document.elementFromPoint(window.innerWidth / 2, 20);
    if (overlay && overlay !== (slot.getRootNode() as ShadowRoot).host && !document.fullscreenElement
      && overlay.clientWidth >= window.innerWidth && overlay.clientHeight >= window.innerHeight) {
      yieldToPage();
      return;
    }
    refresh();
  }, 750);
  return () => {
    window.clearInterval(poll);
    window.removeEventListener('resize', position);
    document.removeEventListener('fullscreenchange', refresh);
    observer.disconnect();
    release();
    style.remove();
  };
}
