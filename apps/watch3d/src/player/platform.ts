import { parseOnlineSource, type OnlineSource } from './online.ts';

export type PageSource = OnlineSource | {
  platform: 'douyu'; id: string; live: true; url: string; startSec: 0;
};

export const PANEL_CONNECT = 'watch3d:watch-page';
export const PANEL_HASH = '#watch3d-panel';

// YouTube may replace a /live/ URL with /watch for the same broadcast.
export function mediaKey(source: PageSource | null) {
  if (!source) return null;
  const part = source.platform === 'bilibili' ? source.page : source.platform === 'twitch' ? source.live : '';
  return [source.platform, source.id, part].join(':');
}

// Register on the site's navigation shell too. A SPA can open a video without
// loading a new document. The route check below still limits where the button appears.
export const platformHosts = [
  'www.youtube.com', 'm.youtube.com', 'www.twitch.tv', 'm.twitch.tv',
  'www.bilibili.com', 'm.bilibili.com', 'live.bilibili.com', 'www.douyu.com', 'm.douyu.com',
];

export function isPlatformOrigin(origin: string) {
  return platformHosts.some(host => origin === 'https://' + host);
}

export function parsePageSource(href: string): PageSource | null {
  const url = URL.parse(href);
  if (!url || !isPlatformOrigin(url.origin) || url.username || url.password) return null;
  if (url.hostname.endsWith('.douyu.com')) {
    const id = /^\/([1-9]\d*)\/?$/.exec(url.pathname)?.[1];
    return id ? { platform: 'douyu', id, live: true, url: 'https://www.douyu.com/' + id, startSec: 0 } : null;
  }
  if (url.pathname.startsWith('/embed/')) return null;
  if (url.hostname === 'www.bilibili.com' && url.pathname.startsWith('/list/')) {
    const bv = url.searchParams.get('bvid');
    if (!bv || !/^BV1[a-z0-9]{9}$/i.test(bv)) return null;
    url.pathname = '/video/' + bv;
  }
  return parseOnlineSource(url.href);
}

// The launcher only sends the canonical public media URL. The receiving
// frame verifies both the origin and the platform of the supplied media.
export function panelSource(event: MessageEvent, parent: Window) {
  const data = event.data;
  if (!event.isTrusted || event.source !== parent || !isPlatformOrigin(event.origin)
    || data?.type !== PANEL_CONNECT || typeof data.url !== 'string' || event.ports.length !== 1) return null;
  const source = parsePageSource(data.url);
  if (!source || source.url !== data.url) return null;
  const host = new URL(event.origin).hostname.replace(/^(m|www)\./, '');
  return new URL(source.url).hostname.replace(/^www\./, '') === host ? source : null;
}
