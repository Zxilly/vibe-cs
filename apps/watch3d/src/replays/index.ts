import catalog from './wanjiqi.json' with { type: 'json' };
import { teamKey, teamPair } from './teams.ts';
import type { MatchScore } from '../types/sandbox.ts';
import { parseOnlineSource, type OnlineSource } from '../player/online.ts';

interface Recording {
  url: string;
  creator: string;
  partial?: boolean;
}

export interface Series {
  date: string;
  event: string;
  teams: string[];
  matchId?: number;
  demoId?: number;
  slug?: string;
  maps: { name: string; mapStatsId?: number; videos: Recording[] }[];
}

export interface Replay {
  series: Series;
  map: string;
  number: number;
  videos: (Recording & { source: OnlineSource })[];
}

export const replays: Replay[] = (catalog as Series[]).flatMap(series =>
  series.maps.map(({ name, videos }, i) => ({
    series, map: name, number: i + 1,
    videos: videos.map(v => ({ ...v, source: parseOnlineSource(v.url)! })),
  })));

export function videoKey(source: OnlineSource) {
  if (source.live) return source.url;
  return [source.platform, source.id, source.page ?? source.startSec].join('/');
}

type ReplayAnchor = { replay: Replay; source: OnlineSource };

const byVideo = new Map<string, ReplayAnchor>();
const byBroadcast = new Map<string, ReplayAnchor[]>();
const hltvIds = new Set<number>();
for (const replay of replays) {
  const { series, number } = replay;
  for (const id of [series.demoId, series.matchId, series.maps[number - 1].mapStatsId]) {
    if (id !== undefined) hltvIds.add(id);
  }
  for (const { source } of replay.videos) {
    const anchor = { replay, source };
    byVideo.set(videoKey(source), anchor);
    if (source.platform === 'bilibili') continue;
    const key = source.platform + '/' + source.id;
    const broadcast = byBroadcast.get(key) ?? [];
    broadcast.push(anchor);
    byBroadcast.set(key, broadcast);
  }
}
for (const broadcast of byBroadcast.values()) {
  broadcast.sort((a, b) => a.source.startSec - b.source.startSec);
}

export function replayName({ series, number, map }: Replay) {
  return series.teams.join(' vs ') + ' · M' + number + ' ' + map;
}

export function lookupVideo(source: OnlineSource) {
  return byVideo.get(videoKey(source))?.replay;
}

// A watch page's URL can point at the beginning of a broadcast even after a
// seek. Keep the indexed map start (not the click time) as the sync anchor.
export function replayAt(source: OnlineSource, timeSec: number): ReplayAnchor | undefined {
  if (source.platform === 'bilibili') return byVideo.get(videoKey(source));
  // YouTube keeps /live/ links working after a stream becomes a recording.
  // Twitch channel names and VOD IDs are separate namespaces.
  if ((source.platform === 'twitch' && source.live) || !Number.isFinite(timeSec)) return;
  const broadcast = byBroadcast.get(source.platform + '/' + source.id);
  return broadcast?.findLast(anchor => anchor.source.startSec <= timeSec);
}

// Accept both catalog and broadcast names regardless of the UI language.
const eventKeywords: Record<string, string> = {
  '新加坡 Major': 'PGL Singapore Major',
  '极限之地': 'eXTREMESLAND',
  'ECL 亚太区决赛': 'ECL Asia-Pacific Finals',
  '鱼姚妹jor S3': 'YuYao Major S3',
  '鱼姚妹jor S3 训练赛': 'YuYao Major S3 scrims',
};

export function searchReplays(query: string) {
  const terms = query.trim().toLowerCase().split(/\s+/).filter(Boolean);
  return replays.filter(r => {
    if (!r.videos.length) return false;
    const { series } = r;
    const text = [series.date, series.date.replaceAll('-', ''), series.event, series.demoId, series.matchId,
      series.maps[r.number - 1].mapStatsId, replayName(r), 'de_' + r.map,
      eventKeywords[series.event],
      r.videos.some(v => v.source.platform === 'bilibili') ? '玩机器 Wanjiqi' : '',
      ...series.teams.map(teamKey), ...r.videos.flatMap(v => [v.source.id, v.source.platform, v.creator])].join(' ').toLowerCase();
    return terms.every(term => text.includes(term) || series.teams.some(t => teamKey(t) === teamKey(term)));
  });
}

// Recognize former competitive maps too, so an old file cannot match a current
// series by map number alone. Keep the separator for adjacent hints like m1-nuke.
const mapTag = /(?:^|[-_. ])(?:m(?:ap)?[-_. ]?(\d)|de_([a-z0-9]+)|(mirage|inferno|dust2|nuke|ancient|anubis|cache|overpass|vertigo|train|cobblestone))(?=$|[-_. ])/g;

// Include uncovered maps in the candidate set. A rematch with missing footage
// must not silently select a recording of a different match.
export function matchDemo(filename: string, score?: Pick<MatchScore, 'mapName' | 'ctName' | 'tName'>): Replay[] {
  const name = filename.toLowerCase().replace(/\.dem$/, '').replace(/dust[ _-]?(?:ii|2)(?![a-z0-9])/, 'dust2');
  const stamp = name.match(/(?<!\d)(20\d{2})[-_.]?(\d{2})[-_.]?(\d{2})(?!\d)(?:[-_ t]((?:[01]\d|2[0-3])[0-5]\d[0-5]\d)(?!\d))?/);
  const date = stamp?.slice(1, 4).join('-');
  const year = name.match(/(?<!\d)20\d{2}(?!\d)/)?.[0];
  // A six-digit HLTV ID after a date can also look like HHMMSS, e.g. 114434.
  const clock = stamp?.[4];
  const stem = name.replace(stamp?.[0] ?? year ?? '', clock && hltvIds.has(Number(clock)) ? clock : '');
  const ids = (stem.match(/(?<!\d)\d{6,7}(?!\d)/g) ?? []).map(Number);
  const tags = [...stem.matchAll(mapTag)];
  const decodedMap = score?.mapName?.toLowerCase().replace(/^de_/, '');
  const decoded = score && score.ctName !== 'CT' && score.tName !== 'T'
    ? teamPair(score.ctName, score.tName) : undefined;
  const names = stem.replace(/\d{6,7}/g, '')
    .split(/[-_. ]+vs?[-_. ]+/);
  const pair = names.length === 2 ? teamPair(names[0], names[1].split(mapTag)[0]) : undefined;
  if (decoded && pair && decoded !== pair) return [];
  const expected = decoded ?? pair;
  if (!expected && !ids.length) return [];
  return replays.filter(({ series, number: n, map: name }) => {
    if (year && !series.date.startsWith(year)) return false;
    if (date && date !== series.date) return false;
    if (!ids.every(id => id === series.demoId || id === series.matchId || id === series.maps[n - 1].mapStatsId)) return false;
    if (expected && expected !== teamPair(series.teams[0], series.teams[1])) return false;
    const map = name.toLowerCase();
    if (decodedMap && decodedMap !== map) return false;
    return tags.every(([, num, prefixed, bare]) => num ? n === Number(num) : map === (prefixed ?? bare));
  });
}

export function autoVideo(matches: Replay[]) {
  if (matches.length !== 1) return null;
  const [match] = matches;
  const video = match.videos.find(v => !v.partial) ?? match.videos[0];
  if (!video || !match.series.demoId) return null;
  return video.source;
}
