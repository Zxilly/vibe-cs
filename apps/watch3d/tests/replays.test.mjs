import assert from 'node:assert/strict';
import test from 'node:test';
import { autoVideo, lookupVideo, matchDemo, replayAt, replays, searchReplays, videoKey } from '../src/replays/index.ts';
import { savePair, savedPair } from '../src/replays/pairing.ts';
import { parseOnlineSource } from '../src/player/online.ts';

const final = 'BV16WCUzAEZN';

test('Singapore grand final resolves all four maps in either team order and ignores the unplayed decider', () => {
  for (const [i, map] of ['dust2', 'ancient', 'inferno', 'cache'].entries()) {
    const video = autoVideo(matchDemo('furia-vs-natus-vincere-m' + (i + 1) + '-' + map + '.dem'));
    assert.equal(video.id, final);
    assert.equal(video.page, i + 1);
    assert.equal(lookupVideo(video).series.demoId, 114664);
  }
  assert.deepEqual(matchDemo('navi-vs-furia-m5-mirage.dem'), []);
  assert.equal(lookupVideo(parseOnlineSource('BV16WCUzAEXr?p=10')), undefined);
  assert.equal(lookupVideo(parseOnlineSource('BV16WCUzAEXr?p=9&t=90')).number, 4);
  assert.equal(lookupVideo(parseOnlineSource('https://youtu.be/46rF9XLm4N0?t=31440')).number, 4);
  assert.equal(lookupVideo(parseOnlineSource('https://youtu.be/46rF9XLm4N0')), undefined);
});

test('metadata fallback respects actual map, aliases, explicit dates and ambiguous rematches', () => {
  const score = { tName: 'Team FURIA', ctName: 'NaVi', mapName: 'de_dust2' };
  assert.equal(autoVideo(matchDemo('renamed.dem', score)).id, final);
  assert.equal(autoVideo(matchDemo('de_dust2.dem')), null);
  assert.equal(autoVideo(matchDemo('navi-vs-furia-m1-ancient.dem', score)), null);
  assert.equal(autoVideo(matchDemo('furia-vs-navi-m1-dust2-2025.dem')), null);
  assert.equal(autoVideo(matchDemo('20261213-190000-furia-vs-navi-m1-dust2.dem')).id, final);
  const rematch = 'the-one-vs-furia-m2-dust2.dem';
  assert.equal(matchDemo(rematch).length, 2);
  assert.equal(autoVideo(matchDemo(rematch)), null);
  assert.equal(autoVideo(matchDemo('2026-12-12-' + rematch)).id, 'BV1nYyPzGEiC');
  assert.equal(autoVideo(matchDemo('2400778-' + rematch)).id, 'BV1HLk4zKEFk');
  assert.equal(autoVideo(matchDemo('tyloo-vs-cw-cache.dem')).page, 1);
  assert.equal(autoVideo(matchDemo('TYLOO-vs-FlyQuest-de_cache.dem')).page, 2);
  assert.equal(autoVideo(matchDemo('玩机器队-vs-老陈队-mirage.dem')), null);
  assert.equal(searchReplays('20261213 navi de_cache').length, 1);
  assert.equal(searchReplays('玩机器').length, 176);
});

test('the library accepts English or Chinese event and caster names in the same query', () => {
  for (const [english, chinese] of [
    ['Singapore Major Wanjiqi', '新加坡 玩机器'],
    ['eXTREMESLAND', '极限之地'],
    ['ECL Asia-Pacific Finals', 'ECL 亚太区决赛'],
    ['YuYao Major S3 scrims', '鱼姚妹jor S3 训练赛'],
  ]) {
    const matches = searchReplays(english);
    assert.ok(matches.length, english);
    assert.deepEqual(matches, searchReplays(chinese));
  }
  assert.equal(searchReplays('新加坡 Wanjiqi Navi Furia 1213').length, 4);
});

test('a site player follows its actual position across series, maps and backwards seeks', () => {
  const video = parseOnlineSource('https://youtu.be/46rF9XLm4N0?t=19606');
  assert.equal(lookupVideo(video), undefined);
  assert.equal(replayAt(video, 3833.99), undefined);
  assert.equal(replayAt(video, 19604.99).replay.series.matchId, 2400795);
  const first = replayAt(video, 19605);
  assert.equal(first.replay.series.matchId, 2400796);
  assert.equal(first.source.startSec, 19605);
  assert.equal(replayAt(video, 19606), first);
  assert.equal(replayAt(video, 23312).replay.number, 2);
  assert.equal(replayAt(video, 31441).replay.number, 4);
  assert.equal(replayAt(video, 19605.5), first);
  assert.equal(replayAt(video, NaN), undefined);
  assert.equal(replayAt(video, Infinity), undefined);
  assert.equal(replayAt(parseOnlineSource('youtube.com/live/46rF9XLm4N0'), 19610), first);
  assert.equal(replayAt(parseOnlineSource('twitch.tv/2939040599'), 3080), undefined);
  assert.equal(replayAt(parseOnlineSource('twitch.tv/videos/2939040599'), 3080).source.startSec, 3048);
});

test('Bilibili chooses the requested recording and part independently of its share timestamp', () => {
  const part = replayAt(parseOnlineSource('BV16WCUzAEXr?p=8&t=77'), 78);
  assert.equal(part.replay.number, 3);
  assert.equal(part.source.page, 8);
  assert.equal(part.source.startSec, 0);
  assert.equal(part.source.id, 'BV16WCUzAEXr');
  assert.equal(replayAt(parseOnlineSource('BV16WCUzAEXr?p=9'), 0).replay.number, 4);
  assert.equal(replayAt(parseOnlineSource('BV16WCUzAEXr?p=10'), 0), undefined);
});

test('HLTV numbers survive adjacent dates and conflicting evidence stops automatic pairing', () => {
  assert.equal(autoVideo(matchDemo('2026-12-13-114664-m1.dem')).id, final);
  assert.equal(autoVideo(matchDemo('20261213-246340.dem')).id, final);
  assert.equal(autoVideo(matchDemo('20261204-114434-1win-team-vs-furia-m2-dust2.dem')).id, 'BV1HLk4zKEFk');
  assert.equal(autoVideo(matchDemo('20261212-114434-1win-vs-furia-m2-dust2.dem')), null);
  assert.equal(autoVideo(matchDemo('2400796-114434-m3.dem')), null);
  for (const hint of ['de_overpass', 'overpass', 'm2', 'dust2-inferno', 'de_dust2-de_cache']) {
    assert.equal(autoVideo(matchDemo('2400796-m1-' + hint + '.dem')), null, hint);
  }
  assert.equal(autoVideo(matchDemo('g2-vs-nip-m1-dust2.dem', {
    ctName: 'NaVi', tName: 'FURIA', mapName: 'de_dust2',
  })), null);
});

test('catalog has one reverse mapping per recording, stable HLTV identifiers and no duplicate starts', () => {
  const pro = replays.filter(r => r.series.demoId);
  const keys = new Set();
  for (const r of replays) {
    assert.ok(r.videos.length);
    for (const v of r.videos) {
      assert.equal(v.source.live, false);
      if (v.source.platform !== 'bilibili') assert.ok(v.source.startSec > 0);
      const key = videoKey(v.source);
      assert.ok(!keys.has(key), key);
      keys.add(key);
      assert.equal(lookupVideo(v.source), r);
      const anchor = replayAt(v.source, v.source.startSec + 0.5);
      assert.equal(anchor.replay, r);
      assert.equal(anchor.source, v.source);
    }
  }
  const tournament = pro.filter(r => r.series.event === '新加坡 Major');
  assert.equal(new Set(tournament.map(r => r.series.matchId)).size, 107);
  assert.equal(tournament.length, 208);
  assert.equal(tournament.filter(r => r.videos.some(v => v.source.platform === 'bilibili')).length, 156);
  assert.equal(tournament.filter(r => r.videos[0].creator === 'CSGO玩机器').length, 69);
  assert.equal(pro.filter(r => r.videos.some(v => v.partial)).length, 23);
  for (const r of pro) {
    const { series, number } = r;
    const name = series.slug.split(/-pgl-|-zowie-|-esl-/)[0] + '-m' + number + '-' + r.map + '.dem';
    assert.ok(matchDemo(name).includes(r), name);
    assert.ok(matchDemo(name, {
      ctName: series.teams[1], tName: series.teams[0], mapName: 'de_' + r.map.toLowerCase(),
    }).includes(r), name);
    for (const file of [series.date + '-' + name, series.matchId + '-' + name,
      series.demoId + '-' + name, series.maps[number - 1].mapStatsId + '.dem']) {
      const matches = matchDemo(file);
      assert.equal(matches.length, 1, file);
      assert.equal(matches[0], r);
      assert.ok(!r.videos.find(v => v.source === autoVideo(matches)).partial);
    }
  }
});

test('explicit local associations validate stored links, preserve offsets and can be removed', t => {
  let entry;
  Object.defineProperty(globalThis, 'localStorage', { configurable: true, value: {
    getItem: k => entry?.[k], setItem: (k, v) => { entry = { [k]: v }; }, removeItem: () => { entry = undefined; },
  } });
  t.after(() => { delete globalThis.localStorage; });
  const file = new File(['demo'], 'one.dem');
  const pair = { source: parseOnlineSource('https://www.twitch.tv/videos/2939040599?t=50m48s'), offset: -17.2 };
  assert.ok(savePair(file, pair));
  assert.deepEqual(savedPair(file), pair);
  assert.equal(savedPair(new File(['other'], 'one.dem')), null);
  entry[Object.keys(entry)[0]] = '{"url":"https://invalid.invalid/","offset":3}';
  assert.equal(savedPair(file), null);
  assert.ok(savePair(file, null));
  assert.equal(entry, undefined);
});
