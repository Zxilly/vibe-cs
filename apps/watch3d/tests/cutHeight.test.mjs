import assert from 'node:assert/strict';
import test from 'node:test';
import { renderGroup } from 'three/tsl';
import { cutSourceUnits, DEFAULT_CUT_HEIGHT, expandCutArea } from '../src/renderer/cutHeight.ts';
import { createDioramaCutUniforms, FALLBACK_NAV_MASK, UNBOUNDED_Z } from '../src/renderer/shaders/dioramaCut.ts';

test('the map and shadow passes share the real-world cut height before any map loads', () => {
  const cut = createDioramaCutUniforms();
  assert.equal(cut.uCutHeight.groupNode, renderGroup);
  assert.equal(cut.uCutHeight.value, cutSourceUnits(DEFAULT_CUT_HEIGHT));
  assert.equal(cutSourceUnits(2.54), 100);
});

test('a missing navigation texture keeps scenery intact with no active floor split', () => {
  const cut = createDioramaCutUniforms();
  assert.equal(cut.navMaskTex.value, FALLBACK_NAV_MASK);
  assert.equal(cut.uNavRangeZ.value.x, UNBOUNDED_Z);
  assert.equal(cut.uFloorSplit.value, UNBOUNDED_Z);
  assert.deepEqual(Array.from(FALLBACK_NAV_MASK.image.data), [0, 0, 0, 0]);
});

test('cut heights extend outside walkable areas without moving actual walkways or tunnels', () => {
  const data = new Uint8ClampedArray(6 * 3 * 4);
  const sample = (x, y) => Array.from(data.slice((6 * y + x) * 4, (6 * y + x + 1) * 4));
  data.set([255, 21, 82, 255], 4 * 6); // stacked walkway
  data.set([255, 37, 37, 255], 4 * 11);
  expandCutArea({ width: 6, height: 3, data }, [0, 0, 60, 45, -300, 60]);
  assert.deepEqual(sample(0, 1), [255, 21, 82, 0]);
  assert.deepEqual(sample(5, 1), [255, 37, 37, 0]);
  assert.deepEqual(sample(2, 0), [0, 21, 82, 35]);
  assert.deepEqual(sample(3, 2), [0, 37, 37, 35]);
  assert.deepEqual(sample(5, 0), [0, 37, 37, 15]); // no wrap to adjacent row
});

test('the off-map scenery distance saturates rather than wrapping back to playable space', () => {
  const data = new Uint8ClampedArray(50 * 4);
  data.set([255, 31, 31, 255], 0);
  expandCutArea({ width: 50, height: 1, data }, [0, 0, 500, 10, -120, 80]);
  assert.equal(data[12 * 4 + 3], 120);
  assert.equal(data[13 * 4 + 3], 130);
  assert.equal(data.at(-1), 255);
});
