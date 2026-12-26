import { i18n } from '@lingui/core';
import { t } from '@lingui/core/macro';
import { mediaKey, PANEL_CONNECT, PANEL_HASH, parsePageSource } from '../src/player/platform';
import { isWatchOrigin, serveClock } from './embed-clock';
import { presentPlayer } from './page-player';
import styles from './watch-panel.css?inline';

const configuredOrigin = import.meta.env.VITE_WATCH3D_ORIGIN;
const origin = configuredOrigin && isWatchOrigin(configuredOrigin)
  ? configuredOrigin : 'https://cs-watch.zxilly.com';

type Layout = 'split' | 'pip' | 'float';

const paths = {
  cube: 'M12 2 3 7v10l9 5 9-5V7z M3 7l9 5 9-5 M12 12v10',
  split: 'M2 5h20v14H2z M12 5v14',
  pip: 'M2 5h20v14H2z M13 11h6v5h-6z',
  float: 'M3 7V3h4m10 0h4v4M3 17v4h4m3-10h11v10H10z',
  fullscreen: 'M3 9V3h6m6 0h6v6m0 6v6h-6M9 21H3v-6',
  shrink: 'M9 3v6H3m18 0h-6V3m0 18v-6h6M3 15h6v6',
  close: 'M5 5l14 14M5 19 19 5',
  retry: 'M3 11a9 9 0 1 1 2 7 M3 4v7h7',
};

function icon(type: keyof typeof paths) {
  const ns = 'http://www.w3.org/2000/svg';
  const svg = document.createElementNS(ns, 'svg');
  svg.setAttribute('viewBox', '0 0 24 24');
  svg.setAttribute('fill', 'none');
  svg.setAttribute('stroke', 'currentColor');
  svg.setAttribute('stroke-width', '1.8');
  svg.setAttribute('stroke-linejoin', 'round');
  svg.setAttribute('stroke-linecap', 'round');
  svg.setAttribute('aria-hidden', 'true');
  const path = document.createElementNS(ns, 'path');
  path.setAttribute('d', paths[type]);
  svg.append(path);
  return svg;
}

function button(id: string, type: keyof typeof paths, text = false) {
  const element = document.createElement('button');
  element.type = 'button';
  element.id = id;
  element.append(icon(type));
  if (text) element.append(document.createElement('span'));
  return element;
}

function label(element: HTMLButtonElement, title: string) {
  element.title = title;
  element.setAttribute('aria-label', title);
  const caption = element.querySelector('span');
  if (caption) caption.textContent = title;
}

export function installWatchPanel() {
  if (document.readyState === 'loading') {
    document.addEventListener('DOMContentLoaded', installWatchPanel, { once: true });
    return;
  }

  // Build controls without HTML strings. YouTube enforces Trusted Types.
  const host = document.createElement('div');
  host.id = 'watch3d-panel-host';
  const root = host.attachShadow({ mode: 'open' });
  const style = document.createElement('style');
  style.textContent = styles;
  const launch = button('launch', 'cube', true);
  label(launch, 'Watch3D');
  const panel = document.createElement('section');
  panel.setAttribute('aria-label', 'Watch3D');
  panel.tabIndex = -1;
  panel.hidden = true;
  const header = document.createElement('header');
  const handle = document.createElement('strong');
  const brand = document.createElement('span');
  brand.textContent = 'Watch3D';
  handle.append(icon('cube'), brand);
  const retry = button('retry', 'retry', true);
  const layoutButtons = document.createElement('nav');
  const split = button('split', 'split', true);
  const pip = button('pip', 'pip', true);
  const float = button('float', 'float');
  layoutButtons.append(split, pip, float);
  const fullscreen = button('fullscreen', 'fullscreen');
  fullscreen.hidden = !document.fullscreenEnabled;
  const close = button('close', 'close');
  header.append(handle, retry, layoutButtons, fullscreen, close);

  const main = document.createElement('main');
  const card = document.createElement('aside');
  const caption = document.createElement('div');
  caption.className = 'caption';
  const station = document.createElement('span');
  station.className = 'station';
  const toggleSize = button('toggle-size', 'pip');
  caption.append(station, toggleSize);
  const slot = document.createElement('div');
  slot.className = 'slot';
  card.append(caption, slot);
  main.append(card);
  panel.append(header, main);
  root.append(style, launch, panel);

  let source = parsePageSource(location.href);
  let frame: HTMLIFrameElement | undefined;
  let port: MessagePort | undefined;
  let timer: number | undefined;
  let release: (() => void) | undefined;
  let layout: Layout = 'split';

  function refreshLabels() {
    const full = document.fullscreenElement === document.documentElement;
    const small = layout === 'pip';
    launch.title = t`在此页面打开 Watch3D`;
    handle.title = layout === 'float' ? t`拖动面板` : '';
    label(retry, t`重连`);
    label(split, t`双屏`);
    label(pip, t`小窗`);
    label(float, t`悬浮沙盘`);
    label(close, t`关闭`);
    label(fullscreen, full ? t`退出全屏` : t`全屏`);
    fullscreen.replaceChildren(icon(full ? 'shrink' : 'fullscreen'));
    label(toggleSize, small ? t`放大视频` : t`缩小视频`);
    toggleSize.replaceChildren(icon(small ? 'split' : 'pip'));
    slot.textContent = t`等待原站播放器`;
    if (source) {
      const platform = { twitch: 'Twitch', youtube: 'YouTube', bilibili: t`哔哩哔哩`, douyu: t`斗鱼` }[source.platform];
      station.textContent = platform + (source.live ? ' · ' + t`直播` : source.page ? ' · P' + source.page : '');
    }
  }
  i18n.on('change', refreshLabels);

  function position(x: number, y: number) {
    const left = Math.max(0, Math.min(x, host.clientWidth - panel.offsetWidth));
    const top = Math.max(0, Math.min(y, host.clientHeight - panel.offsetHeight));
    panel.style.setProperty('--x', left + 'px');
    panel.style.setProperty('--y', top + 'px');
  }

  function fit() {
    if (layout === 'float' && panel.style.getPropertyValue('--x')) position(panel.offsetLeft, panel.offsetTop);
  }

  handle.onpointerdown = event => {
    if (event.button !== 0 || !event.isPrimary || layout !== 'float') return;
    const dx = event.clientX - panel.offsetLeft;
    const dy = event.clientY - panel.offsetTop;
    handle.setPointerCapture(event.pointerId);
    handle.onpointermove = move => {
      if (move.pointerId === event.pointerId) position(move.clientX - dx, move.clientY - dy);
    };
  };
  handle.onlostpointercapture = () => { handle.onpointermove = null; };

  function exitFullscreen() {
    if (document.fullscreenElement === document.documentElement) void document.exitFullscreen();
  }

  function setLayout(next: Layout) {
    layout = next;
    panel.dataset.layout = layout;
    for (const control of [split, pip, float]) control.setAttribute('aria-pressed', String(control.id === layout));
    if (layout === 'float') {
      release?.();
      release = undefined;
      exitFullscreen();
      fit();
    } else {
      release ??= presentPlayer(slot, () => setLayout('float'));
    }
    refreshLabels();
  }

  split.onclick = () => setLayout('split');
  pip.onclick = () => setLayout('pip');
  toggleSize.onclick = () => setLayout(layout === 'pip' ? 'split' : 'pip');
  float.onclick = () => setLayout('float');
  fullscreen.onclick = async () => {
    if (document.fullscreenElement) {
      exitFullscreen();
      return;
    }
    if (layout === 'float') setLayout('split');
    // The original player and the sandbox are siblings, so fullscreen the page.
    try { await document.documentElement.requestFullscreen(); }
    catch { fullscreen.title = t`浏览器未允许全屏`; }
  };

  function disconnect() {
    window.clearTimeout(timer);
    port?.close();
    port = undefined;
  }

  function escape(event: KeyboardEvent) {
    if (event.key === 'Escape' && !event.defaultPrevented && !document.fullscreenElement && layout !== 'float') {
      setLayout('float');
    }
  }

  function connect(attempt = 0) {
    disconnect();
    if (!frame?.contentWindow || !source) return;
    retry.hidden = true;
    const { port1, port2 } = new MessageChannel();
    port = port1;
    port1.addEventListener('message', ({ data }) => {
      if (port === port1 && data?.type === 'locale' && (data.locale === 'zh-CN' || data.locale === 'en-US')) {
        i18n.activate(data.locale);
      }
    });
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
    window.removeEventListener('keydown', escape);
    document.removeEventListener('fullscreenchange', refreshLabels);
    release?.();
    release = undefined;
    if (frame) {
      exitFullscreen();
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
    setLayout('split');
    window.addEventListener('resize', fit);
    window.addEventListener('keydown', escape);
    document.addEventListener('fullscreenchange', refreshLabels);
    frame = document.createElement('iframe');
    frame.title = 'Watch3D';
    frame.referrerPolicy = 'no-referrer';
    frame.allowFullscreen = true;
    frame.onload = () => connect();
    frame.src = origin + '/' + PANEL_HASH;
    main.prepend(frame);
    // Space must never dismiss a newly opened session by activating Close.
    panel.focus({ preventScroll: true });
  };
  retry.onclick = () => connect();
  close.onclick = () => {
    dismiss();
    launch.focus({ preventScroll: true });
  };
  host.onkeydown = event => {
    if (root.activeElement !== panel || event.key === 'Escape') event.stopPropagation();
    escape(event);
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
    refreshLabels();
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
