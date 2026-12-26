import { mediaKey, PANEL_CONNECT, PANEL_HASH, parsePageSource } from '../src/player/platform';
import { isWatchOrigin, serveClock } from './embed-clock';

const configuredOrigin = import.meta.env.VITE_WATCH3D_ORIGIN;
const origin = configuredOrigin && isWatchOrigin(configuredOrigin)
  ? configuredOrigin : 'https://cs-watch.zxilly.com';

const styles = `
:host {
  all: initial; position: fixed; inset: 0; z-index: 2147483646; pointer-events: none;
  color-scheme: dark; color: #f1f1f1; font: 600 13px/1 system-ui, sans-serif;
}
[hidden] { display: none !important }
button {
  border: 0; border-radius: 7px; font: inherit; color: inherit;
  background: transparent; cursor: pointer; padding: 0 11px; height: 32px;
}
button:hover { background: #ffffff1c }
button:focus-visible { outline: 2px solid #90caff; outline-offset: -2px }
#launch, section {
  pointer-events: auto; position: absolute; box-sizing: border-box; right: 12px;
  background: #141518; border: 1px solid #ffffff3d; box-shadow: 0 6px 24px #0005;
}
#launch { top: 40%; height: 38px; border-radius: 20px; padding: 0 15px }
#launch:hover { background: #2e3239 }
#launch::before, strong::before {
  content: ''; display: inline-block; margin-right: 8px; width: 8px; height: 8px;
  border: 2px solid #80caff; border-radius: 3px; transform: rotate(45deg);
}
section {
  display: flex; flex-direction: column; overflow: hidden; border-radius: 12px;
  width: min(100% - 24px, clamp(520px, 46vw, 860px));
  height: min(100% - 24px, clamp(410px, 61vh, 720px));
  left: var(--x, auto); top: var(--y, min(12vh, max(12px, 100% - 422px)));
}
section.large { inset: 4px; width: auto; height: auto }
header { display: flex; align-items: center; padding: 4px; user-select: none }
strong {
  flex: 1; padding-left: 12px; line-height: 32px; touch-action: none;
  cursor: grab; white-space: nowrap; overflow: hidden;
}
strong:active { cursor: grabbing }
.large strong { cursor: default }
iframe { border: 0; width: 100%; min-height: 0; flex: 1; background: #090a0c }
`;

function button(label: string) {
  const element = document.createElement('button');
  element.type = 'button';
  element.textContent = label;
  return element;
}

export function installWatchPanel() {
  if (document.readyState === 'loading') {
    document.addEventListener('DOMContentLoaded', installWatchPanel, { once: true });
    return;
  }

  // Keep site styles and player shortcuts out of the panel. In particular,
  // YouTube requires Trusted Types, so build the toolbar without HTML strings.
  const host = document.createElement('div');
  host.id = 'watch3d-panel-host';
  const root = host.attachShadow({ mode: 'open' });
  const style = document.createElement('style');
  style.textContent = styles;
  const launch = button('Watch3D');
  launch.id = 'launch';
  launch.title = '在此页面打开 Watch3D';
  const panel = document.createElement('section');
  panel.setAttribute('aria-label', 'Watch3D');
  panel.hidden = true;
  const header = document.createElement('header');
  const handle = document.createElement('strong');
  handle.textContent = 'Watch3D';
  handle.title = '拖动面板';
  const retry = button('重连');
  const size = button('放大');
  const close = button('关闭');
  header.append(handle, retry, size, close);
  panel.append(header);
  root.append(style, launch, panel);

  function position(x: number, y: number) {
    const left = Math.max(0, Math.min(x, host.clientWidth - panel.offsetWidth));
    const top = Math.max(0, Math.min(y, host.clientHeight - panel.offsetHeight));
    panel.style.setProperty('--x', left + 'px');
    panel.style.setProperty('--y', top + 'px');
  }

  function fit() {
    if (!panel.classList.contains('large') && panel.style.getPropertyValue('--x')) {
      position(panel.offsetLeft, panel.offsetTop);
    }
  }

  handle.onpointerdown = event => {
    if (event.button !== 0 || !event.isPrimary || panel.classList.contains('large')) return;
    const dx = event.clientX - panel.offsetLeft;
    const dy = event.clientY - panel.offsetTop;
    handle.setPointerCapture(event.pointerId);
    handle.onpointermove = move => {
      if (move.pointerId === event.pointerId) position(move.clientX - dx, move.clientY - dy);
    };
  };
  handle.onlostpointercapture = () => { handle.onpointermove = null; };
  size.onclick = () => {
    size.textContent = panel.classList.toggle('large') ? '还原' : '放大';
    fit();
  };

  let source = parsePageSource(location.href);
  let frame: HTMLIFrameElement | undefined;
  let port: MessagePort | undefined;
  let timer: number | undefined;

  function disconnect() {
    window.clearTimeout(timer);
    port?.close();
    port = undefined;
  }

  function connect(attempt = 0) {
    disconnect();
    if (!frame?.contentWindow || !source) return;
    retry.hidden = true;
    const { port1, port2 } = new MessageChannel();
    port = port1;
    serveClock(port1, () => {
      if (port !== port1) return;
      window.clearTimeout(timer);
      retry.hidden = true;
    });
    frame.contentWindow.postMessage({ type: PANEL_CONNECT, url: source.url }, origin, [port2]);
    timer = window.setTimeout(() => {
      if (attempt < 3) connect(attempt + 1);
      else retry.hidden = false;
    }, 1500);
  }

  function dismiss() {
    disconnect();
    window.removeEventListener('resize', fit);
    if (frame) {
      frame.onload = null;
      frame.remove();
      frame = undefined;
    }
    panel.hidden = true;
    launch.hidden = false;
  }

  launch.onclick = () => {
    launch.hidden = true;
    panel.hidden = false;
    retry.hidden = true;
    fit();
    window.addEventListener('resize', fit);
    frame = document.createElement('iframe');
    frame.title = 'Watch3D';
    frame.referrerPolicy = 'no-referrer';
    frame.allowFullscreen = true;
    frame.onload = () => connect();
    frame.src = origin + '/' + PANEL_HASH;
    panel.append(frame);
    close.focus({ preventScroll: true });
  };
  retry.onclick = () => connect();
  close.onclick = () => {
    dismiss();
    launch.focus({ preventScroll: true });
  };
  host.onkeydown = event => {
    event.stopPropagation();
    if (event.key === 'Escape' && frame) close.click();
  };

  function navigate() {
    const previous = source;
    source = parsePageSource(location.href);
    if (!source) {
      dismiss();
      host.remove();
      return;
    }
    if (!host.isConnected) document.body.append(host);
    // While the frame is loading, its load handler will use the latest URL.
    if (port && mediaKey(previous) !== mediaKey(source)) connect();
  }

  navigate();
  if (window.navigation) window.navigation.addEventListener('currententrychange', navigate);
  else {
    let href = location.href;
    window.setInterval(() => {
      if (href === location.href) return;
      href = location.href;
      navigate();
    }, 750);
  }
}
