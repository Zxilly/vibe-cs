import assert from 'node:assert/strict';
import test from 'node:test';
import { useWatchStore } from '../src/store/useWatchStore.ts';
import { PlatformPlayback } from '../src/sync/PlatformPlayback.ts';
import { SyncEngine } from '../src/sync/SyncEngine.ts';

function demo() {
  return { live: false, advance() {}, timeline: {
    first: { matchTimeSec: 10 }, last: { matchTimeSec: 1000 }, atTime: time => time,
  } };
}

test('a long broadcast starts on the indexed map and seeks relative to the original first demo tick', () => {
  const sync = new SyncEngine();
  const session = demo();
  const video = { currentTime: 19605, duration: 39000, paused: false };
  sync.offsetSec = 19605;
  assert.equal(sync.frame(session, 0, true, video), 10);
  video.currentTime = 19605 + 700;
  video.paused = true;
  assert.equal(sync.frame(session, 2000, true, video), 710);
  assert.equal(sync.frame(session, 2300, true, video), 710);
  session.timeline.first.matchTimeSec = 110;
  assert.equal(sync.range(session).originSec, 10);
  assert.equal(sync.seek(session, 250, video), 250);
  assert.equal(video.currentTime, 19605 + 240);
  assert.equal(sync.calibrate(video), 19605);
});

test('unlock, calibrate and lock allow either video or Demo to start first', () => {
  const sync = new SyncEngine();
  const session = demo();
  const video = { currentTime: 5, duration: 120, paused: true };
  sync.locked = false;
  sync.seek(session, 35, video);
  assert.equal(video.currentTime, 5);
  sync.offsetSec = sync.calibrate(video);
  assert.equal(sync.offsetSec, -20);
  sync.locked = true;
  assert.equal(sync.frame(session, performance.now(), true, video), 35);
  sync.seek(session, 65, video);
  assert.equal(video.currentTime, 35);
  sync.seek(session, 600, video);
  assert.equal(video.currentTime, 35);
  assert.equal(sync.locked, false);
  assert.equal(sync.frame(session, performance.now(), false, video), 600);
  sync.offsetSec = 50;
  sync.locked = true;
  video.currentTime = 25;
  video.paused = false;
  assert.equal(sync.frame(session, performance.now() + 100, true, video), 10);
});

test('explicit seeks follow sub-second steps and keep both ends of a video linked', () => {
  const session = demo();
  const sync = new SyncEngine();
  const video = { currentTime: 15, duration: 120, paused: true };
  sync.offsetSec = -20;
  for (const target of [30, 30.05, 149.95, 150]) {
    sync.seek(session, target, video);
    assert.equal(sync.locked, true);
    assert.equal(video.currentTime, target - 30);
    assert.equal(sync.frame(session, performance.now(), false, video), target);
  }
  sync.seek(session, 29.95, video);
  assert.equal(sync.locked, false);
  assert.equal(video.currentTime, 120);
  assert.equal(sync.frame(session, performance.now(), false, video), 29.95);
});

test('a requested round beyond a short VOD stays selected after a new packet is decoded', () => {
  const session = demo();
  const sync = new SyncEngine();
  session.durationSec = 2000;
  const video = { currentTime: 120, duration: 120, paused: true };
  sync.offsetSec = 30;
  assert.equal(sync.seek(session, 100, video), 100);
  assert.equal(sync.locked, true);
  assert.equal(sync.seek(session, 1300, video), null);
  assert.equal(sync.locked, false);
  session.timeline.first = { matchTimeSec: 1280 };
  session.timeline.last = { matchTimeSec: 1340 };
  assert.equal(sync.frame(session, performance.now(), false, video), 1300);
  assert.equal(sync.range(session).pendingSec, undefined);
});

test('missing, unready and live clocks never poison demo positions or receive VOD seeks', () => {
  const session = demo();
  const sync = new SyncEngine();
  const video = { currentTime: NaN, duration: NaN, paused: true };
  assert.equal(sync.frame(session, 0, true, video), 10);
  assert.equal(sync.calibrate(video), undefined);
  session.live = true;
  video.currentTime = 500;
  video.duration = Infinity;
  sync.seek(session, 75, video);
  assert.equal(video.currentTime, 500);
  assert.equal(sync.frame(session, 1, false, video), 75);
});

test('a platform clock can speed up, stall and jump without advancing an extra frame', () => {
  const sync = new SyncEngine();
  const session = demo();
  const clock = { currentTime: 0, duration: 1000, paused: false, playbackRate: 2 };
  assert.equal(sync.frame(session, 0, true, clock), 10);
  assert.equal(sync.frame(session, 100, true, clock), 10.2);
  clock.currentTime = 0.2;
  clock.playbackRate = 0;
  assert.equal(sync.frame(session, 200, true, clock), 10.2);
  assert.equal(sync.frame(session, 300, true, clock), 10.2);
  clock.currentTime = 500;
  clock.playbackRate = 0.5;
  assert.equal(sync.frame(session, 400, true, clock), 510);
  assert.equal(sync.frame(session, 500, true, clock), 510.05);
});

test('an already playing host starts at the exact video position even for a small offset', () => {
  const sync = new SyncEngine();
  sync.offsetSec = 30;
  const video = { currentTime: 31.25, duration: 1200, paused: false, playbackRate: 1 };
  assert.equal(sync.frame(demo(), 0, true, video), 11.25);
});

test('only a locked seek before an evicted Demo frame requires decoding again', () => {
  const sync = new SyncEngine();
  const session = demo();
  const video = { currentTime: 0, duration: 2000, paused: true };
  sync.offsetSec = 60;
  sync.frame(session, 0, true, video);
  assert.equal(sync.videoJump(session, video), undefined);
  session.timeline.first.matchTimeSec = 400;
  video.currentTime = 450;
  assert.equal(sync.videoJump(session, video), undefined);
  video.currentTime = 400;
  assert.equal(sync.videoJump(session, video), 350);
  sync.locked = false;
  assert.equal(sync.videoJump(session, video), undefined);
  sync.locked = true;
  session.live = true;
  assert.equal(sync.videoJump(session, video), undefined);
  session.live = false;
  sync.resetFrames();
  assert.equal(sync.videoJump(session, video), undefined);
});

test('speed changes affect independent demos while VOD and live clocks retain control', () => {
  const session = demo();
  const sync = new SyncEngine();
  sync.playbackRate = 4;
  sync.frame(session, 0, true);
  assert.equal(sync.frame(session, 100, true), 10.4);
  sync.playbackRate = 0.25;
  assert.equal(sync.frame(session, 200, true), 10.425);
  assert.equal(sync.frame(session, 300, false), 10.425);
  const video = { currentTime: 10, paused: true, duration: 300, playbackRate: 1 };
  assert.equal(sync.frame(session, 400, true, video), 20);
  sync.resetFrames();
  session.live = true;
  sync.frame(session, 0, true);
  assert.equal(sync.frame(session, 100, true), 995.6);
});

test('a seek holds the displayed frame, accepts a newer target and preserves the original offset', () => {
  const session = demo();
  session.durationSec = 2000;
  const sync = new SyncEngine();
  sync.offsetSec = 60;
  const video = { currentTime: 1300, duration: 2400, paused: true, playbackRate: 1 };
  assert.equal(sync.videoJump(session, video), 1250);
  assert.equal(sync.seek(session, 1200, video), null);
  assert.equal(video.currentTime, 1250);
  assert.equal(sync.range(session).pendingSec, 1200);
  assert.equal(sync.frame(session, 100, false, video), null);
  session.timeline.first = session.timeline.last = undefined;
  assert.equal(sync.seek(session, 1800, video, 2000), null);
  assert.equal(video.currentTime, 1850);
  session.timeline.first = { matchTimeSec: 1779 };
  session.timeline.last = { matchTimeSec: 1810 };
  assert.equal(sync.frame(session, 200, false, video), 1800);
  assert.equal(sync.range(session).originSec, 10);
  assert.equal(sync.range(session).pendingSec, undefined);
  assert.equal(sync.seek(session, 10, video), null);
  assert.equal(video.currentTime, 60);
});

test('a short final tick does not leave the seek indicator waiting at EOF', () => {
  const session = demo();
  session.durationSec = 1000.03;
  session.ended = true;
  const sync = new SyncEngine();
  assert.equal(sync.seek(session, 1010), null);
  assert.equal(sync.frame(session, 0, false), 1000);
  assert.equal(sync.range(session).pendingSec, undefined);
});

function connectPlatform(t, kind = 'host') {
  const platform = new PlatformPlayback();
  const commands = [];
  const clock = {
    currentTime: 15, duration: 1200, paused: false, playbackRate: 1,
    setPlaying(value) { commands.push(['play', value]); },
    setVolume(volume, muted) { commands.push(['volume', volume, muted]); },
  };
  const store = useWatchStore.getState;
  const video = { kind, source: { platform: 'bilibili', url: 'https://www.bilibili.com/video/BV1234567890', live: false, startSec: 0 } };
  store().connect({ data: new File([], 'test.dem'), video, auto: false });
  const unsubscribe = useWatchStore.subscribe((state, previous) => {
    if (state.isPlaying !== previous.isPlaying) platform.setPlaying(state.isPlaying);
    if (state.syncLocked && !previous.syncLocked) platform.update(performance.now());
    if (state.sources.video !== previous.sources.video) platform.changeSource(state.sources.video);
  });
  t.after(() => {
    unsubscribe();
    useWatchStore.setState(useWatchStore.getInitialState(), true);
  });
  return { clock, commands, platform, store };
}

test('in-page attach adopts the existing player and never echoes platform changes', t => {
  const { clock, commands, platform, store } = connectPlatform(t);
  store().toggleMuted();
  store().setIsPlaying(false);
  platform.attach(clock);
  assert.equal(store().isPlaying, true);
  clock.paused = true;
  platform.update(performance.now());
  assert.equal(store().isPlaying, false);
  assert.deepEqual(commands, []);
});

test('rapid pause and play both reach the iframe despite stale snapshots', t => {
  const { clock, commands, platform, store } = connectPlatform(t, 'online');
  platform.attach(clock);
  store().togglePlaying();
  store().togglePlaying();
  assert.deepEqual(commands, [['play', false], ['play', true]]);
  clock.paused = true;
  platform.update(performance.now());
  assert.equal(store().isPlaying, true);
  platform.update(performance.now() + 1000);
  assert.equal(store().isPlaying, false);
  assert.equal(commands.length, 2);
});

test('re-locking after independent Demo playback immediately follows the video again', t => {
  const { clock, commands, platform, store } = connectPlatform(t);
  platform.attach(clock);
  store().toggleSyncLock();
  store().togglePlaying();
  platform.update(performance.now());
  assert.equal(store().isPlaying, false);
  store().toggleSyncLock();
  assert.equal(store().isPlaying, true);
  assert.deepEqual(commands, []);
});

test('a lost clock holds only the previously linked, locked VOD', t => {
  const { clock, platform, store } = connectPlatform(t);
  assert.equal(platform.waiting, false);
  platform.attach(clock);
  assert.equal(platform.vod, clock);
  platform.attach(null);
  assert.equal(platform.waiting, true);
  store().toggleSyncLock();
  assert.equal(platform.waiting, false);
  store().toggleSyncLock();
  platform.attach(clock);
  assert.equal(platform.waiting, false);
  const video = { kind: 'host', source: { platform: 'douyu', url: 'https://www.douyu.com/6657', live: true, startSec: 0 } };
  store().connect({ ...store().sources, video });
  assert.equal(platform.vod, undefined);
  platform.attach(clock);
  assert.equal(platform.vod, undefined);
  platform.attach(null);
  assert.equal(platform.waiting, false);
});

test('a different VOD drops the old clock and can play independently before linking', t => {
  const { clock, platform, store, commands } = connectPlatform(t);
  platform.attach(clock);
  const video = { kind: 'host', source: { platform: 'twitch', url: 'https://www.twitch.tv/videos/12345678', live: false, startSec: 0 } };
  store().connect({ ...store().sources, video });
  assert.equal(platform.vod, undefined);
  assert.equal(platform.waiting, false);
  store().togglePlaying();
  assert.deepEqual(commands, []);
});
