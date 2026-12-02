import { readFileSync } from 'node:fs';
import { expect, it } from 'vitest';
import { readUtilitySprites } from './utilitySpriteBinary';

it('reads HE and the cropped fire animation from the Rust sprite fixture', () => {
  const buffer = Uint8Array.from(readFileSync(new URL('../../../../crates/source-assets/tests/fixtures/utility_sprites.vspr', import.meta.url))).buffer;
  const { texture, heFlare, sequences } = readUtilitySprites(buffer);
  expect(texture.mips[0]!.data.buffer).toBe(buffer);
  expect(heFlare.mips[0]!.data.buffer).toBe(buffer);
  expect(texture.mips[0]!.data.byteOffset).not.toBe(heFlare.mips[0]!.data.byteOffset);
  expect(sequences).toEqual([{ id: 7, clamp: true, totalTime: 1,
    frames: [{ duration: 1, cropped: [0.25, 0.25, 0.5, 0.75], uncropped: [0, 0, 1, 1] }] }]);
  expect(() => readUtilitySprites(buffer.slice(0, -1))).toThrow();
});
