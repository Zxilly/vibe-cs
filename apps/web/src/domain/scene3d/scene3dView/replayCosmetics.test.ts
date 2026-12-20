import { describe, expect, it } from 'vitest';

import type { ReplayBulletTrace, ReplayFrameRecord } from '../../../shared/desktop/dto';
import { indexedHurts, indexedTraces } from './combatEventIndex';
import { buildActiveTracers, decodeInventoryItemCosmetics } from './replayCosmetics';
import { sampleFrames } from './test/scene3dTestHarness';

function f32Bits(value: number): number {
  const buf = new ArrayBuffer(4);
  new DataView(buf).setFloat32(0, value, true);
  return new DataView(buf).getUint32(0, true);
}

describe('decodeInventoryItemCosmetics contract', () => {
  it('uses the integer part of a fractional glove seed', () => {
    const decoded = decodeInventoryItemCosmetics({
      item: 5030,
      active: false,
      name: null,
      attributes: [[6, f32Bits(1410)], [7, f32Bits(742.95746)], [8, f32Bits(0.125)]],
    });
    expect(decoded.paint?.seed).toBe(742);
  });

  it('retains schema slot zero and the sticker embedded in a display case', () => {
    const decoded = decodeInventoryItemCosmetics({
      item: 7,
      active: true,
      name: null,
      attributes: [
        [121, 60],
        [292, 0],
        [299, 37],
        [321, 1771],
      ],
    });
    expect(decoded.stickers).toMatchObject([{ slot: 2, stickerId: 60, schemaSlot: 0 }]);
    expect(decoded.charm).toMatchObject({ charmId: 37, stickerId: 1771 });
  });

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

it('indexes unordered impacts and precomputes cadence for nearby discharges on their recorded ticks', () => {
  const frames: ReplayFrameRecord[] = Array.from({ length: 41 }, (_, i) => {
    const frame = sampleFrames[0]!;
    const tick = i * 8;
    return {
      ...frame, tick,
      weapon_fires: i === 0 ? [] : Array.from({ length: i === 40 ? 2 : 1 }, () => ({
        tick: tick - 1, player_id: 'p1', weapon_item: 7, silenced: i === 40, weapon_entity: null,
      })),
    };
  });
  const trace = (tick: number): ReplayBulletTrace => ({ tick, start: [100, 200, 74], end: [120, 200, 74] });
  const traces = [trace(327), trace(319), trace(311)];
  const indexed = indexedTraces(frames, traces);
  expect(indexedTraces(frames, traces)).toBe(indexed);
  expect(traces.map(({ tick }) => tick)).toEqual([327, 319, 311]);
  expect(buildActiveTracers(indexed, 320, 64)).toMatchObject([
    { ageSec: 1 / 64, playerId: 'p1', weaponItemDef: 7, silenced: true, shotIndex: 33 },
  ]);
  expect(buildActiveTracers(indexed, 319, 64)).toHaveLength(1);
  expect(buildActiveTracers(indexed, 327, 64)).toMatchObject([
    { ageSec: 0, playerId: null, weaponItemDef: null, shotIndex: null },
  ]);
});

it('anchors a hurt to the intervening server packet and isolates frame slices', () => {
  const frame = sampleFrames[0]!;
  const pawn = frame.players[0]!;
  const frames: ReplayFrameRecord[] = [
    {
      ...frame,
      players: [{ ...pawn, view: {
        eyes: [{ offset: 1, position: [110, 201, 10], eye_z: 64, pitch: 0, yaw: -97 }], kicks: [],
      } }, { ...pawn, id: 'p2', position: [20, 30, 10] }],
    },
    { ...frame, tick: 104, players: [{ ...pawn, position: [150, 200, 10] }] },
  ];
  const hurts = [{ tick: 101, victim_player_id: 'p1', attacker_player_id: 'p2',
    hitgroup: 2, damage: 25, headshot: false, armor_damage: 0 }];
  const events = indexedHurts(frames, hurts);
  expect(events[0]?.hitPose).toMatchObject({
    victimPosition: [110, 201, 10], victimYaw: -97, attackerPosition: [20, 30, 10],
  });
  expect(indexedHurts(frames, hurts)).toBe(events);
  expect(indexedHurts(frames.slice(1), hurts)[0]?.hitPose).toBeNull();
});
