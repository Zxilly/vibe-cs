import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import test from 'node:test';
import { runInNewContext } from 'node:vm';
import { CLOCK_CONNECT, EmbedClock, isPlayerUrl } from '../src/player/EmbedClock.ts';
import { embedUrl, parseOnlineSource } from '../src/player/online.ts';

const script = readFileSync(new URL('../public/watch3d-bridge.user.js', import.meta.url), 'utf8');
const origin = 'https://cs-watch.zxilly.com';
const src = embedUrl(parseOnlineSource('BV1jTCwzbEU1?p=4'), origin);

function install(href, parent, top = parent, video, globals = {}) {
  const listeners = {};
  const window = { addEventListener: (type, fn) => { listeners[type] = fn; }, dispatchEvent() {} };
  window.parent = parent ?? window;
  window.top = top ?? window;
  const document = {
    readyState: 'loading',
    addEventListener: (type, fn) => { listeners[type] = fn; },
    querySelector: selector => selector === 'video' ? video : null,
  };
  runInNewContext(script, { URL, window, document, unsafeWindow: window, location: new URL(href), CustomEvent, ...globals });
  return { bridge: window.__CS_WATCH3D_BRIDGE__, message: listeners.message };
}

test('only explicit embed URLs enable a frame clock and only the Watch3D top level receives GM', () => {
  for (const link of ['BV1jTCwzbEU1?p=2', 'live.bilibili.com/23058', 'youtu.be/46rF9XLm4N0',
    'twitch.tv/pgl', 'twitch.tv/videos/40464143']) {
    const url = embedUrl(parseOnlineSource(link), origin);
    assert.equal(isPlayerUrl(new URL(url)), true);
    assert.equal(install(url).bridge, undefined);
    assert.equal(install(url, {}).bridge, undefined);
    assert.equal(typeof install(url, {}).message, 'function');
  }
  assert.equal(install(origin).bridge.version, script.match(/@version\s+(\S+)/)[1]);
  assert.equal(install(origin, {}).bridge, undefined);
  assert.equal(install(src, {}, {}).message, undefined);
  assert.equal(install('https://www.bilibili.com/video/BV1jTCwzbEU1/', {}).message, undefined);
  assert.equal(install('https://player.bilibili.com.invalid/player.html?bvid=BV1jTCwzbEU1', {}).message, undefined);
});

test('the short-room exception is confined to a single anonymous API request', async () => {
  const { bridge } = install(origin, null, null, null, {
    confirm: () => false,
    GM_xmlhttpRequest(options) {
      assert.equal(options.anonymous, true);
      options.onload({ status: 200, response: 'ok' });
    },
  });
  const api = 'https://api.live.bilibili.com/xlive/web-room/v2/index/getRoomPlayInfo?room_id=196';
  assert.equal(await bridge.fetchText(api), 'ok');
  for (const url of [api + '&extra=1', api + '0', 'https://api.live.bilibili.com/other']) {
    await assert.rejects(bridge.fetchText(url), /not approved/);
  }
});

test('the iframe accepts only a trusted channel opened by an approved direct parent', () => {
  const parent = {};
  const { message } = install(src, parent);
  const port = { postMessage() {} };
  const event = { data: CLOCK_CONNECT, origin, source: parent, ports: [port], isTrusted: true };
  for (const bad of [{ origin: origin + '.invalid' }, { source: {} }, { isTrusted: false }, { data: 'not-a-clock' }]) {
    message({ ...event, ...bad });
    assert.equal(port.onmessage, undefined);
  }
  message(event);
  assert.equal(typeof port.onmessage, 'function');
});

test('clock waits for a frame, transfers controls and detaches on disposal', { timeout: 3000 }, async t => {
  globalThis.window = globalThis;
  const parent = {};
  const video = {
    readyState: 1, currentTime: 23, duration: 62, paused: false,
    pause() { this.paused = true; }, async play() { this.paused = false; },
  };
  const { message } = install(src, parent, parent, video);
  const iframe = new EventTarget();
  let peer;
  iframe.src = src;
  iframe.contentWindow = {
    postMessage(data, target, ports) {
      assert.equal(target, new URL(src).origin);
      [peer] = ports;
      message({ data, source: parent, isTrusted: true, origin, ports });
    },
  };
  const changes = [];
  const first = Promise.withResolvers();
  const clock = new EmbedClock(iframe, ready => { changes.push(ready); if (ready) first.resolve(); });
  t.after(() => { clock.dispose(); peer.close(); delete globalThis.window; });
  assert.ok(Number.isNaN(clock.currentTime));
  clock.currentTime = 9;
  video.readyState = 4;
  await first.promise;
  assert.equal(clock.currentTime, 23);
  assert.equal(clock.duration, 62);
  const paused = Promise.withResolvers();
  video.pause = () => { video.paused = true; paused.resolve(); };
  clock.currentTime = 75;
  clock.setVolume(0.3, true);
  clock.setPlaying(false);
  await paused.promise;
  assert.equal(video.currentTime, 62);
  assert.equal(video.volume, 0.3);
  assert.equal(video.muted, true);
  clock.dispose();
  clock.currentTime = 1;
  assert.deepEqual(changes, [true, false]);
  assert.ok(Number.isNaN(clock.currentTime));
});
