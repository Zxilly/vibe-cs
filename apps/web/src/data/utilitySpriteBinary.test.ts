import { readFileSync } from 'node:fs';
import { expect, it } from 'vitest';
import { readUtilitySprites } from './utilitySpriteBinary';

it('reads the v6 utility sprites and cropped animations from the Rust fixture', () => {
  const buffer = Uint8Array.from(readFileSync(new URL('../../../../crates/source-assets/tests/fixtures/utility_sprites.vspr', import.meta.url))).buffer;
  const { texture, incendiaryGas, ctIgnitionBurst, smokeNoise, smokeDither, flashSprite, heFlare, heLens, heFireballSmoke,
    heFireballHeat, heFireballFlame, sequences, molotovOutline, incendiaryOutline, molotovCenter, fireEdge, fireFiller } = readUtilitySprites(buffer);
  expect(incendiaryGas.sequences).toEqual(sequences);
  expect(incendiaryGas.texture.mips[0]!.data.buffer).toBe(buffer);
  expect(smokeNoise.edge).toBe(2);
  expect(smokeDither?.edge).toBe(2);
  expect(smokeDither?.data.buffer).toBe(buffer);
  expect(Array.from(smokeDither!.data)).toEqual([0, 85, 170, 255]);
  expect(flashSprite?.encoding).toBe('bc1');
  expect(flashSprite?.mips[0]?.data.buffer).toBe(buffer);
  expect(smokeNoise.data.buffer).toBe(buffer);
  expect(Array.from(smokeNoise.data)).toEqual(Array.from({ length: 16 }, (_, i) => i));
  expect(molotovOutline.texture.encoding).toBe('bc3');
  expect(incendiaryOutline.texture.encoding).toBe('bc6h');
  expect(molotovCenter.texture.encoding).toBe('bc3');
  expect(molotovCenter.sequences).toEqual(sequences);
  const extraSheets = [ctIgnitionBurst, heFireballSmoke, heFireballHeat, heFireballFlame];
  for (const sheet of extraSheets) {
    expect(sheet.texture.encoding).toBe('bc3');
    expect(sheet.sequences).toEqual(sequences);
  }
  const levels = [texture, heFlare, molotovOutline.texture, incendiaryOutline.texture, molotovCenter.texture,
    incendiaryGas.texture, heLens, ...extraSheets.map((sheet) => sheet.texture)].map((source) => source.mips[0]!.data);
  expect(new Set(levels.map((view) => view.byteOffset)).size).toBe(11);
  expect(levels.every((view) => view.buffer === buffer)).toBe(true);
  expect(molotovOutline.sequences).toEqual(sequences);
  expect(incendiaryOutline.sequences[0]!.frames[0]).toEqual({ duration: 1, cropped: [0.5, 0.5, 0.5, 0.5], uncropped: [0, 0, 1, 1] });
  expect(sequences).toEqual([{ id: 1, clamp: true, totalTime: 1,
    frames: [{ duration: 1, cropped: [0.25, 0.25, 0.5, 0.75], uncropped: [0, 0, 1, 1] }] }]);
  expect(Array.from(fireEdge.positions)).toEqual([2, 3, 4]);
  expect(Array.from(fireEdge.normals)).toEqual([0, 1, 0]);
  expect(Array.from(fireEdge.radii)).toEqual([2]);
  expect(fireFiller.count).toBe(1);
  expect(Array.from(fireFiller.positions)).toEqual([-1, 4, 7]);
  expect(Array.from(fireFiller.normals)).toEqual([1, 0, 0]);
  expect(Array.from(fireFiller.radii)).toEqual([8]);
  expect(Array.from(fireFiller.opacity)).toEqual([0.25]);
  expect(Array.from(fireFiller.scratch)).toEqual([3]);
  expect(fireFiller.opacity.buffer).toBe(buffer);
  const corrupt = buffer.slice(0);
  new DataView(corrupt).setFloat32(fireFiller.opacity.byteOffset, Number.NaN, true);
  expect(() => readUtilitySprites(corrupt)).toThrow('Invalid asset container');
  const old = buffer.slice(0);
  new DataView(old).setUint32(4, 5, true);
  expect(() => readUtilitySprites(old)).toThrow('Invalid asset container');
  expect(() => readUtilitySprites(buffer.slice(0, -1))).toThrow('Invalid asset container');
});
