import assert from 'node:assert/strict';
import test from 'node:test';
import { useWatchStore } from '../src/store/useWatchStore.ts';

const store = useWatchStore.getState;
test('the observer follows selection, then releases the camera on a manual preset or floor', t => {
  t.after(() => useWatchStore.setState(useWatchStore.getInitialState(), true));
  const source = { video: null, data: new File([], 'test.dem'), auto: false };
  store().connect(source);
  store().setCurrentFrame({
    players: [{ id: 'a', alive: true }, { id: 'b', alive: true }],
    observer: { targetPlayerId: 'b' },
  });
  store().setDirectorEnabled(true);
  store().togglePov();
  assert.equal(store().povId, 'b');
  assert.equal(store().selectedPlayerId, 'b');
  assert.equal(store().directorEnabled, false);
  store().selectPlayer('a');
  assert.equal(store().povId, 'a');
  store().setCameraPreset('overhead');
  assert.equal(store().povId, null);
  store().togglePov();
  assert.equal(store().povId, 'a');
  store().setFloorMode(0);
  assert.equal(store().povId, null);
  store().togglePov();
  store().selectPlayer(null);
  assert.equal(store().cameraPreset, 'sandbox');
  assert.equal(store().povId, null);
  store().setPov('a');
  store().setPlaybackRate(4);
  store().connect({ ...source, video: { kind: 'local', file: new File([], 'test.mp4') } });
  assert.equal(store().povId, 'a');
  store().connect({ ...source, data: new File([], 'other.dem') });
  assert.equal(store().povId, null);
  assert.equal(store().selectedPlayerId, null);
  assert.equal(store().playbackRate, 1);
});
