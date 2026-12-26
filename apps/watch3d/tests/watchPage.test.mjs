import assert from 'node:assert/strict';
import { i18n } from '@lingui/core';
import { test } from 'node:test';
import { mediaKey, PANEL_CONNECT, panelSource, parsePageSource } from '../src/player/platform.ts';
import { listenToWatchPage } from '../src/player/watchPage.ts';
import { useWatchStore } from '../src/store/useWatchStore.ts';

const bili = 'https://www.bilibili.com/video/BV16WCUzAEZN/';
const youtube = 'https://www.youtube.com/watch?v=46rF9XLm4N0';

test('watch routes use public media identities, excluding embeds and non-player pages', () => {
  const key = href => mediaKey(parsePageSource(href));
  assert.equal(key(bili + '?p=3&t=99'), key('https://www.bilibili.com/list/2183230?bvid=BV16WCUzAEZN&p=3'));
  assert.notEqual(key(bili), key(bili + '?p=2'));
  assert.equal(key(youtube), key('https://m.youtube.com/live/46rF9XLm4N0?feature=share'));
  assert.notEqual(key('https://www.twitch.tv/1234'), key('https://www.twitch.tv/videos/1234'));
  assert.equal(parsePageSource('https://live.bilibili.com/blanc/196').live, true);
  assert.equal(parsePageSource('https://www.douyu.com/6657?dyshid=0-').id, '6657');
  for (const href of [
    'http://www.twitch.tv/pgl', 'https://www.twitch.tv/following', 'https://www.twitch.tv/directory',
    'https://www.youtube.com/embed/46rF9XLm4N0', 'https://www.bilibili.com/', 'https://www.douyu.com/topic',
    'https://www.bilibili.com.invalid/video/BV16WCUzAEZN/', 'https://www.bilibili.com/list/2183230',
  ]) assert.equal(parsePageSource(href), null, href);
});

function eventFor(source, href, port) {
  return { source, isTrusted: true, origin: new URL(href).origin, ports: [port],
    data: { type: PANEL_CONNECT, url: parsePageSource(href).url } };
}

test('only the actual parent may supply one clock for its own platform and a canonical URL', () => {
  const parent = {};
  const valid = eventFor(parent, bili, {});
  assert.equal(panelSource(valid, parent).page, 1);
  assert.equal(panelSource(eventFor(parent, 'https://m.youtube.com/watch?v=46rF9XLm4N0', {}), parent).id, '46rF9XLm4N0');
  for (const delta of [
    { source: {} }, { isTrusted: false }, { ports: [] }, { ports: [{}, {}] },
    { origin: 'https://www.youtube.com' }, { origin: 'https://www.bilibili.com.invalid' },
    { data: { ...valid.data, url: bili + '?p=1&token=private' } },
    { data: { ...valid.data, url: 'javascript:alert(1)' } },
  ]) assert.equal(panelSource({ ...valid, ...delta }, parent), null);
});

test('the page follows the original player until a Demo is pinned, and releases it on part change', t => {
  i18n.load({ 'en-US': {}, 'zh-CN': {} });
  i18n.activate('zh-CN');
  let receive, attached;
  globalThis.window = {
    parent: {}, setInterval, clearInterval,
    addEventListener: (type, fn) => { if (type === 'message') receive = fn; },
    removeEventListener: () => { receive = null; },
  };
  const store = useWatchStore.getState;
  const dispose = listenToWatchPage(clock => {
    attached = clock;
    store().setClockReady(!!clock);
  });
  t.after(() => { dispose(); delete globalThis.window; });
  function navigate(href) {
    const port = { sent: [], postMessage(cmd) { this.sent.push(cmd); }, close() { this.closed = true; } };
    receive(eventFor(window.parent, href, port));
    assert.deepEqual(port.sent, [{ type: 'read' }, { type: 'locale', locale: i18n.locale }]);
    return Object.assign(port, {
      sample(time, duration = 40000, playbackRate = 1) {
        this.onmessage({ data: { time, duration, playbackRate, paused: false } });
      },
    });
  }

  const vod = navigate(youtube);
  i18n.activate('en-US');
  assert.deepEqual(vod.sent.at(-1), { type: 'locale', locale: 'en-US' });
  vod.sample(19606, 40000, 1.5);
  assert.equal(attached.playbackRate, 1.5);
  assert.equal(store().selectedMapId, 'de_dust2');
  assert.equal(store().offsetSec, 19605);
  vod.sample(23322);
  assert.equal(store().selectedMapId, 'de_ancient');
  assert.equal(store().offsetSec, 23312);
  assert.ok(attached);
  const file = new File([], '2400796-m2.dem');
  store().connect({ ...store().sources, data: file }, 23311);
  vod.sample(23311);
  assert.equal(store().sources.data, file);
  assert.equal(store().offsetSec, 23311);
  store().connect({ ...store().sources, data: null });
  vod.sample(19615);
  assert.equal(store().offsetSec, 19605);

  const p2 = navigate(bili + '?p=2&t=77');
  assert.ok(vod.closed);
  i18n.activate('zh-CN');
  assert.deepEqual(vod.sent.at(-1), { type: 'locale', locale: 'en-US' });
  assert.deepEqual(p2.sent.at(-1), { type: 'locale', locale: 'zh-CN' });
  assert.equal(attached, null);
  assert.equal(store().offsetSec, 0);
  p2.sample(45);
  store().connect({ ...store().sources, data: file }, -1);
  navigate(bili + '?p=2&t=100').sample(100);
  assert.equal(store().sources.data, file);
  assert.equal(store().offsetSec, -1);
  const p3 = navigate(bili + '?p=3');
  assert.equal(store().sources.data, null);
  assert.equal(store().selectedMapId, 'de_inferno');
  p3.sample(90);
  vod.sample(23315);
  assert.equal(attached.currentTime, 90);
  assert.equal(store().selectedMapId, 'de_inferno');
  const stream = navigate(youtube);
  stream.sample(160, Infinity);
  assert.equal(store().sources.video.source.live, true);
  stream.sample(160, 3600);
  assert.equal(store().sources.video.source.live, false);
  dispose();
  i18n.activate('en-US');
  assert.deepEqual(stream.sent.at(-1), { type: 'locale', locale: 'zh-CN' });
  assert.equal(attached, null);
  assert.ok(stream.closed);
});
