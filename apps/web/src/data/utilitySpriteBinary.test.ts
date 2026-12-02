import { readFileSync } from 'node:fs';
import { expect, it } from 'vitest';
import { readUtilitySprites } from './utilitySpriteBinary';

it('reads HE and the four cropped fire animations from the Rust sprite fixture', () => {
  const buffer = Uint8Array.from(readFileSync(new URL('../../../../crates/source-assets/tests/fixtures/utility_sprites.vspr', import.meta.url))).buffer;
  const { texture, heFlare, sequences, molotovOutline, incendiaryOutline, molotovCenter } = readUtilitySprites(buffer);
  expect(molotovOutline.texture.encoding).toBe('bc3');
  expect(incendiaryOutline.texture.encoding).toBe('bc6h');
  expect(molotovCenter.texture.encoding).toBe('bc3');
  expect(molotovCenter.sequences).toEqual(sequences);
  const levels = [texture, heFlare, molotovOutline.texture, incendiaryOutline.texture, molotovCenter.texture].map((source) => source.mips[0]!.data);
  expect(new Set(levels.map((view) => view.byteOffset)).size).toBe(5);
  expect(levels.every((view) => view.buffer === buffer)).toBe(true);
  expect(molotovOutline.sequences).toEqual(sequences);
  expect(incendiaryOutline.sequences[0]!.frames[0]).toEqual({ duration: 1, cropped: [0.5, 0.5, 0.5, 0.5], uncropped: [0, 0, 1, 1] });
  expect(sequences).toEqual([{ id: 7, clamp: true, totalTime: 1,
    frames: [{ duration: 1, cropped: [0.25, 0.25, 0.5, 0.75], uncropped: [0, 0, 1, 1] }] }]);
  expect(() => readUtilitySprites(buffer.slice(0, -1))).toThrow();
});
