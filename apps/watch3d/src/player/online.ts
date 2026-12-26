import { i18n } from '@lingui/core';

export type OnlineSource = {
  platform: 'youtube' | 'twitch' | 'bilibili';
  id: string;
  /** Explicit live URL. YouTube watch links can also point to a live broadcast. */
  live: boolean;
  page?: number;
  startSec: number;
  url: string;
};

function startTime(url: URL) {
  const raw = url.searchParams.get('t') ?? url.searchParams.get('start')
    ?? new URLSearchParams(url.hash.slice(1)).get('t') ?? '';
  const parts = /^(?:(\d+)h)?(?:(\d+)m)?(?:(\d+)s)?$/i.exec(raw);
  const seconds = parts
    ? Number(parts[1] ?? 0) * 3600 + Number(parts[2] ?? 0) * 60 + Number(parts[3] ?? 0)
    : /^\d+(\.\d+)?$/.test(raw) ? Math.floor(Number(raw)) : 0;
  return Number.isSafeInteger(seconds) ? seconds : 0;
}

function twitchTime(seconds: number) {
  return Math.floor(seconds / 3600) + 'h' + Math.floor(seconds / 60) % 60 + 'm' + seconds % 60 + 's';
}

/** Rebuild public links without tracking, playlist or arbitrary embed options. */
export function parseOnlineSource(input: string): OnlineSource | null {
  const raw = input.trim();
  if (!raw || /[\s\\]/.test(raw)) return null;
  const value = /^BV1/i.test(raw) ? 'https://www.bilibili.com/video/' + raw
    : /^https?:\/\//i.test(raw) ? raw : 'https://' + raw;
  const link = URL.parse(value);
  if (!link || link.port || link.username || link.password) return null;
  const { hostname, searchParams } = link;
  const path = link.pathname.replace(/\/$/, '');
  const startSec = startTime(link);

  if (hostname === 'youtu.be' || /^(?:www\.|m\.)?youtube\.com$/.test(hostname)) {
    const live = path.startsWith('/live/');
    const id = hostname === 'youtu.be' ? path.slice(1)
      : path === '/watch' ? searchParams.get('v') : /^\/(?:live|shorts|embed)\/([^/]+)$/.exec(path)?.[1];
    if (!id || !/^[\w-]{11}$/.test(id)) return null;
    const url = new URL('https://www.youtube.com/' + (live ? 'live/' : 'watch?v=') + id);
    if (startSec) url.searchParams.set('t', startSec + 's');
    return { platform: 'youtube', id, live, startSec, url: url.href };
  }

  if (/^(?:www\.|m\.)?twitch\.tv$/.test(hostname)) {
    const video = /^\/videos\/([1-9]\d*)$/.exec(path);
    if (video) {
      const url = 'https://www.twitch.tv/videos/' + video[1] + (startSec ? '?t=' + twitchTime(startSec) : '');
      return { platform: 'twitch', id: video[1], live: false, startSec, url };
    }
    const id = path.slice(1).toLowerCase();
    if (!/^\w{1,25}$/.test(id)
      || /^(?:directory|videos|downloads|settings|search|login|signup|subscriptions|inventory|wallet|drops|turbo|bits|following|store|messages|prime|friends)$/.test(id)) return null;
    return { platform: 'twitch', id, live: true, startSec: 0, url: 'https://www.twitch.tv/' + id };
  }

  if (hostname === 'live.bilibili.com') {
    const id = /^\/(?:blanc\/)?([1-9]\d*)$/.exec(path)?.[1];
    if (id) return { platform: 'bilibili', id, live: true, startSec: 0, url: 'https://live.bilibili.com/' + id };
  }
  if (/^(?:www\.|m\.)?bilibili\.com$/.test(hostname)) {
    const bv = /^\/video\/bv(1[a-z0-9]{9})$/i.exec(path);
    const part = searchParams.get('p') ?? '1';
    if (!bv || !/^[1-9]\d*$/.test(part) || !Number.isSafeInteger(Number(part))) return null;
    const id = 'BV' + bv[1];
    const url = 'https://www.bilibili.com/video/' + id + '/?p=' + part + (startSec ? '&t=' + startSec : '');
    return { platform: 'bilibili', id, page: Number(part), live: false, startSec, url };
  }
  return null;
}

export const BILIBILI_ROOM_API = 'https://api.live.bilibili.com/xlive/web-room/v2/index/getRoomPlayInfo?room_id=';

/** The activity player rejects 1–3 digit vanity IDs before looking up the room. */
export async function resolveRoom(source: OnlineSource, fetchText: (url: string) => Promise<string>): Promise<OnlineSource> {
  if (source.platform !== 'bilibili' || !source.live || source.id.length >= 4) return source;
  try {
    const response = JSON.parse(await fetchText(BILIBILI_ROOM_API + source.id));
    const room = response?.data?.room_id;
    if (Number.isSafeInteger(room) && room >= 1000) {
      return { ...source, id: String(room), url: 'https://live.bilibili.com/' + room };
    }
  } catch { /* report the same actionable error for network and invalid responses */ }
  throw new Error(i18n._('无法解析 B 站直播短号，请输入完整房间号'));
}

export function embedUrl(source: OnlineSource, origin: string): string {
  const { platform, id, live, startSec } = source;
  if (platform === 'youtube') {
    const url = new URL('https://www.youtube.com/embed/' + id);
    url.search = new URLSearchParams({ enablejsapi: '1', origin, autoplay: '1', playsinline: '1' }).toString();
    if (startSec) url.searchParams.set('start', String(startSec));
    return url.href;
  }
  if (platform === 'twitch') {
    const url = new URL('https://player.twitch.tv/');
    url.searchParams.set('parent', new URL(origin).hostname);
    url.searchParams.set('autoplay', 'true');
    url.searchParams.set(live ? 'channel' : 'video', live ? id : 'v' + id);
    if (!live && startSec) url.searchParams.set('time', twitchTime(startSec));
    return url.href;
  }
  if (live) return 'https://www.bilibili.com/blackboard/live/live-activity-player.html?cid=' + id;
  const url = new URL('https://player.bilibili.com/player.html');
  url.search = new URLSearchParams({ bvid: id, p: String(source.page ?? 1), autoplay: '1' }).toString();
  if (startSec) url.searchParams.set('t', String(startSec));
  return url.href;
}
