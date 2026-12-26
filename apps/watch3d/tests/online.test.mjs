import assert from 'node:assert/strict';
import { i18n } from '@lingui/core';
import test from 'node:test';
import { embedUrl, parseOnlineSource, resolveRoom } from '../src/player/online.ts';

const origin = 'http://localhost:5173';
i18n.loadAndActivate({ locale: 'zh-CN', messages: {} });

function embed(input) {
  const source = parseOnlineSource(input);
  assert.ok(source, input);
  assert.deepEqual(parseOnlineSource(source.url), source);
  return new URL(embedUrl(source, origin));
}

test('YouTube watch, short links, shorts and live IDs retain the timestamp and scope JS control', () => {
  for (const link of [
    'https://www.youtube.com/watch?v=46rF9XLm4N0&t=1m12s&list=ignored',
    'youtu.be/46rF9XLm4N0?si=ignored&t=72',
    'https://m.youtube.com/shorts/46rF9XLm4N0#t=72s',
    'youtube.com/live/46rF9XLm4N0?start=72',
    'http://youtube.com/embed/46rF9XLm4N0?start=72&origin=ignore',
  ]) {
    const url = embed(link);
    assert.equal(url.origin + url.pathname, 'https://www.youtube.com/embed/46rF9XLm4N0');
    assert.equal(url.searchParams.get('enablejsapi'), '1');
    assert.equal(url.searchParams.get('origin'), origin);
    assert.equal(url.searchParams.get('start'), '72');
    assert.equal(url.searchParams.has('list'), false);
  }
  assert.equal(parseOnlineSource('https://youtube.com/live/46rF9XLm4N0').live, true);
});

test('Twitch embeds distinguish live channels from VODs and derive parent from browser host', () => {
  const live = embed('https://www.twitch.tv/PGL/?video=v1234&parent=unrelated');
  assert.equal(live.origin, 'https://player.twitch.tv');
  assert.equal(live.searchParams.get('channel'), 'pgl');
  assert.equal(live.searchParams.has('video'), false);
  assert.deepEqual(live.searchParams.getAll('parent'), ['localhost']);
  const vod = embed('m.twitch.tv/videos/40464143?t=3723s');
  assert.equal(vod.searchParams.get('video'), 'v40464143');
  assert.equal(vod.searchParams.get('time'), '1h2m3s');
  assert.equal(vod.searchParams.has('channel'), false);
});

test('Bilibili preserves case-sensitive BV and part, and ignores conflicting cid', () => {
  const url = embed('https://www.bilibili.com/video/BV1jTCwzbEU1/?p=4&t=182&cid=1');
  assert.equal(url.origin + url.pathname, 'https://player.bilibili.com/player.html');
  assert.equal(url.searchParams.get('bvid'), 'BV1jTCwzbEU1');
  assert.equal(url.searchParams.get('p'), '4');
  assert.equal(url.searchParams.get('t'), '182');
  assert.equal(url.searchParams.has('cid'), false);
  assert.equal(embed('BV1jTCwzbEU1').searchParams.get('p'), '1');
  assert.equal(embed('live.bilibili.com/blanc/23058?foo=bar').href,
    'https://www.bilibili.com/blackboard/live/live-activity-player.html?cid=23058');
});

test('only Bilibili room IDs rejected by the activity player need a lookup', async () => {
  const short = parseOnlineSource('live.bilibili.com/196');
  const result = await resolveRoom(short, async url => {
    assert.equal(url, 'https://api.live.bilibili.com/xlive/web-room/v2/index/getRoomPlayInfo?room_id=196');
    return JSON.stringify({ code: 0, data: { room_id: 263605 } });
  });
  assert.deepEqual(result, parseOnlineSource('live.bilibili.com/263605'));
  for (const link of ['live.bilibili.com/23058', 'BV1jTCwzbEU1', 'twitch.tv/pgl']) {
    const source = parseOnlineSource(link);
    assert.equal(await resolveRoom(source, assert.fail), source);
  }
  for (const value of ['{}', 'invalid', '{"data":{"room_id":"http://invalid"}}']) {
    await assert.rejects(resolveRoom(short, async () => value), /完整房间号/);
  }
});

test('unsupported sites, deceptive links, non-media paths and malformed IDs are rejected', () => {
  for (const link of [
    '', '6657', 'twitch.tv', 'twitch.tv/videos', 'twitch.tv/videos/abc', 'twitch.tv/directory',
    'twitch.tv/pgl/extra', 'https://twitch.tv.example.org/pgl', 'https://pgl@twitch.tv/pgl',
    'https://evil.example\\@twitch.tv/pgl', 'javascript:alert(1)', 'ftp://twitch.tv/pgl',
    'youtube.com/watch?v=short', 'youtu.be/46rF9XLm4N0/path', 'youtube.com:8080/live/46rF9XLm4N0',
    'bilibili.com/video/BV1xxx', 'BV1jTCwzbEU1?p=0', 'BV1jTCwzbEU1?p=2.5',
    'live.bilibili.com/0', 'live.bilibili.com/123ab',
  ]) assert.equal(parseOnlineSource(link), null, link);
});
