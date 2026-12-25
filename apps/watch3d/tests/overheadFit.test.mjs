import assert from 'node:assert/strict';
import test from 'node:test';
import { overheadFit } from '../src/renderer/overheadFit.ts';

for (const [name, viewport, spanX, spanZ] of [
  ['desktop with a timeline', { width: 1280, height: 720, top: 62, bottom: 118, right: 0 }, 22, 19],
  ['landscape floor grid', { width: 844, height: 390, top: 62, bottom: 118, right: 138 }, 22, 12.5],
  ['portrait lower floor', { width: 390, height: 844, top: 118, bottom: 116, right: 0 }, 6, 9],
]) {
  test(`overhead centers map in the area clear of controls: ${name}`, () => {
    const { width, height, top, bottom, right } = viewport;
    const { half, offsetX, offsetZ } = overheadFit(viewport, spanX, spanZ);
    const scale = height / (2 * half);
    const cx = width / 2 - offsetX * scale;
    const cy = height / 2 - offsetZ * scale;
    assert.ok(Math.abs(cx - (width - right) / 2) < 1e-6);
    assert.ok(Math.abs(cy - (height + top - bottom) / 2) < 1e-6);
    assert.ok(cx - spanX * scale / 2 > 0 && cx + spanX * scale / 2 < width - right);
    assert.ok(cy - spanZ * scale / 2 > top && cy + spanZ * scale / 2 < height - bottom);
    assert.ok(Math.max(spanX * scale / (width - right), spanZ * scale / (height - top - bottom)) > 0.9);
  });
}
