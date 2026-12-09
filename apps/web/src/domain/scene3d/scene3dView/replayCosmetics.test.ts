import { describe, expect, it } from 'vitest';

import { decodeInventoryItemCosmetics } from './replayCosmetics';

function f32Bits(value: number): number {
  const buf = new ArrayBuffer(4);
  new DataView(buf).setFloat32(0, value, true);
  return new DataView(buf).getUint32(0, true);
}

describe('decodeInventoryItemCosmetics contract', () => {
  it('decodes paint kit/seed/wear, StatTrak, 5th sticker with custom offset + schema slot, and charm with seed', () => {
    const decoded = decodeInventoryItemCosmetics({
      item: 7,
      active: true,
      name: 'NiKo',
      attributes: [
        [6, f32Bits(1141)],
        [7, f32Bits(572)],
        [8, f32Bits(0.125)],
        [80, 12848],
        // Slot 0 sticker: id=5203, wear=0.05, scale=0.9, rotation=-15
        [113, 5203],
        [114, f32Bits(0.05)],
        [115, f32Bits(0.9)],
        [116, f32Bits(-15)],
        // Slot 4 (5th sticker): id=260, offset (0.1463, -0.0558), schemaSlot=3
        [129, 260],
        [130, f32Bits(0.25)],
        [131, f32Bits(0.85)],
        [132, f32Bits(30)],
        [286, f32Bits(0.1463)],
        [287, f32Bits(-0.0558)],
        [294, 3],
        // Charm id=24, offset=(1.5, -2.5, 3.25), seed=777
        [299, 24],
        [300, f32Bits(1.5)],
        [301, f32Bits(-2.5)],
        [302, f32Bits(3.25)],
        [306, 777],
      ],
    });

    expect(decoded.paint).toEqual({ kit: 1141, seed: 572, wear: 0.125 });
    expect(decoded.stattrak).toBe(12848);
    expect(decoded.stickers).toHaveLength(2);
    expect(decoded.stickers[0]).toMatchObject({
      slot: 0,
      stickerId: 5203,
      schemaSlot: 0,
      rotation: -15,
    });
    expect(decoded.stickers[0]?.wear).toBeCloseTo(0.05, 5);
    expect(decoded.stickers[0]?.scale).toBeCloseTo(0.9, 5);
    expect(decoded.stickers[1]).toMatchObject({
      slot: 4,
      stickerId: 260,
      schemaSlot: 3,
      rotation: 30,
    });
    expect(decoded.stickers[1]?.offsetX).toBeCloseTo(0.1463, 4);
    expect(decoded.stickers[1]?.offsetY).toBeCloseTo(-0.0558, 4);
    expect(decoded.charm).toEqual({
      charmId: 24,
      seed: 777,
      offset: [1.5, -2.5, 3.25],
    });
  });
});
