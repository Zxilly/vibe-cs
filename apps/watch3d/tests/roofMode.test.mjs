import assert from 'node:assert/strict';
import { beforeEach, test } from 'node:test';
import { roofView } from '../src/renderer/roofMode.ts';
import { useWatchStore } from '../src/store/useWatchStore.ts';

const state = useWatchStore.getState;
beforeEach(() => useWatchStore.setState(useWatchStore.getInitialState(), true));

test('the tactical view starts open and a height adjustment reopens a closed roof', () => {
  assert.equal(state().roofMode, 'cut');
  assert.equal(state().cutHeight, 5.9);
  state().toggleRoofCut();
  assert.equal(state().roofMode, 'closed');
  state().setCutHeight(3.8);
  assert.equal(state().roofMode, 'cut');
  assert.equal(state().cutHeight, 3.8);
});

test('automatic roofs stay intact in wide views and open only over an explicit floor selection', () => {
  for (const floor of ['auto', 'all']) {
    assert.deepEqual(roofView('auto', floor, false, false), { cut: false, focus: false, underpass: false });
    assert.deepEqual(roofView('auto', floor, true, false), { cut: false, focus: true, underpass: false });
  }
  for (const floor of [0, 1]) {
    assert.deepEqual(roofView('auto', floor, false, false), { cut: true, focus: false, underpass: false });
    assert.deepEqual(roofView('closed', floor, true, false), { cut: false, focus: false, underpass: false });
  }
  assert.deepEqual(roofView('cut', 'all', true, false), { cut: true, focus: true, underpass: false });
});

test('the shortcut inverts the effective cut and the automatic choice remains available', () => {
  state().setRoofMode('auto');
  state().toggleRoofCut();
  assert.equal(state().roofMode, 'cut');
  state().toggleRoofCut();
  assert.equal(state().roofMode, 'closed');
  state().setRoofMode('auto');
  state().setFloorMode(0);
  state().toggleRoofCut();
  assert.equal(state().roofMode, 'closed');
  state().toggleRoofCut();
  assert.equal(state().roofMode, 'cut');
});

test('underpass openings can be enabled independently and choosing closed clears them', () => {
  state().setRoofMode('auto');
  state().toggleRevealLower();
  assert.equal(state().roofMode, 'auto');
  assert.deepEqual(roofView(state().roofMode, 'all', false, state().revealLower),
    { cut: false, focus: false, underpass: true });
  state().setRoofMode('closed');
  assert.equal(state().revealLower, false);
  state().toggleRevealLower();
  assert.equal(state().roofMode, 'closed');
  assert.deepEqual(roofView(state().roofMode, 'auto', true, state().revealLower),
    { cut: false, focus: false, underpass: true });
  state().setRoofMode('closed');
  assert.equal(state().revealLower, false);
});

test('changing maps preserves the roof preference and clears local floor and tunnel selections', () => {
  state().setSelectedMapId('de_nuke');
  state().setFloorMode(1);
  state().setRoofMode('cut');
  state().toggleRevealLower();
  state().setSelectedMapId('de_mirage');
  assert.equal(state().roofMode, 'cut');
  assert.equal(state().floorMode, 'auto');
  assert.equal(state().revealLower, false);
});
