import assert from 'node:assert/strict';
import test from 'node:test';
import { DirectionalLight } from 'three/webgpu';
import { configureShadow, renderResolution, sceneSamples } from '../src/renderer/quality.ts';

test('desktop high and ultra supersample 1x screens even when water requires single-sample depth', () => {
  const ratios = ['low', 'medium', 'high', 'ultra'].map(q => renderResolution(q, 1920, 1080, 1, false));
  assert.deepEqual(ratios, [1, 1, 1.25, 1.75]);
  for (const quality of ['high', 'ultra']) {
    assert.equal(sceneSamples(quality, false, false), 4);
    assert.equal(sceneSamples(quality, true, false), 0);
  }
  assert.equal(sceneSamples('medium', false, false), 0);
});

test('desktop resolution respects independent density, pixel count and dimension limits', () => {
  assert.equal(renderResolution('high', 1024, 768, 3, false), 1.75);
  assert.equal(renderResolution('ultra', 1024, 768, 3, false), 2.5);
  assert.equal(renderResolution('high', 3840, 2160, 1, false), 3200 / 3840);
  assert.equal(renderResolution('ultra', 3840, 2160, 2, false), 1);
  assert.equal(renderResolution('ultra', 10000, 128, 2, false), 8192 / 10000);
});

test('mobile caps phone density and tablet area without multisampled render targets', () => {
  assert.equal(renderResolution('high', 390, 844, 3, true), 1.5);
  assert.equal(renderResolution('ultra', 390, 844, 3, true), 2);
  assert.equal(renderResolution('high', 900, 1600, 2, true), 1);
  assert.equal(renderResolution('ultra', 1080, 1920, 2, true), 1);
  assert.equal(sceneSamples('ultra', false, true), 0);
});

test('changing shadow resolution refreshes static shadows and scales bias to a world texel', () => {
  const { shadow } = new DirectionalLight();
  shadow.autoUpdate = false;
  Object.assign(shadow.camera, { left: -12, right: 12, near: 0.2, far: 36 });
  for (const [quality, mobile, size] of [
    ['medium', false, 2048], ['high', false, 3072], ['ultra', false, 4096],
    ['ultra', true, 2048], ['high', true, 1536], ['low', false, 1024],
  ]) {
    assert.equal(configureShadow(shadow, quality, mobile), true);
    assert.deepEqual(shadow.mapSize.toArray(), [size, size]);
    assert.equal(shadow.normalBias, 24 / size);
    assert.equal(shadow.bias, -0.5 * shadow.normalBias / 35.8);
    assert.equal(shadow.needsUpdate, true);
    shadow.needsUpdate = false;
    assert.equal(configureShadow(shadow, quality, mobile), false);
    assert.equal(shadow.needsUpdate, false);
  }
});
