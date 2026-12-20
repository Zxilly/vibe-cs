import { createHash } from 'node:crypto';
import { readFileSync } from 'node:fs';

import { describe, expect, it } from 'vitest';

import { decodeReplayBinary } from './replayBinary';
import {
  INVALID,
  combatTableOffset,
  detonationTableOffset,
  dynamicPropTableOffset,
  firstMotionOffset,
  firstPlayerOffset,
  appendString,
  firstPose,
  firstPoseOffset,
  firstXDelta,
  fixture,
  lookPaletteOffset,
  rewrite,
  smokeCellsOffset,
  stringIndex,
  stringTableOffset,
} from './test/replayBinaryHelpers';

describe('ARPL v18 replay', () => {
  it('decodes sparse breakables and exact door rotations from the Rust fixture', async () => {
    const { fidelity } = await decodeReplayBinary(fixture());
    const [breakable, door] = fidelity.dynamic_props!;
    expect(breakable).toMatchObject({
      id: 101, kind: 'breakable', spawn_origin: [-1919, -269.84375, -72], name: null,
      states: [
        { tick: 8, intact: true, interpolate: false },
        { tick: 11, intact: false, interpolate: false },
        { tick: 24, intact: true, interpolate: false },
      ],
    });
    expect(breakable?.spawn_angles[1]).toBe(Math.fround(-11.499939));
    expect(door).toMatchObject({
      id: 415, kind: 'rotating_door', name: 'control_door', spawn_origin: [100, 200, -100],
      spawn_angles: [2, 179, -4],
      states: [
        { tick: 8, intact: true, angles: [2, 179, -4], interpolate: false },
        { tick: 12, intact: true, angles: [4, -179, 2], interpolate: true },
        { tick: 24, intact: true, angles: [2, 179, -4], interpolate: false },
      ],
    });
  });

  it('rejects oversized, corrupt and truncated dynamic prop tables', async () => {
    for (const mutate of [
      (data: DataView) => data.setUint16(0, 4097, true),
      (data: DataView) => data.setUint8(6, 2),
      (data: DataView) => data.setFloat32(9, NaN, true),
      (data: DataView) => data.setUint32(42, 8, true),
      (data: DataView) => data.setUint32(52, 101, true),
      (data: DataView) => data.setUint16(57, 0xfffe, true),
      (data: DataView) => data.setUint8(91, 1),
    ]) {
      const binary = rewrite((bytes) => { mutate(new DataView(bytes.buffer, dynamicPropTableOffset(bytes))); });
      await expect(decodeReplayBinary(binary)).rejects.toThrow(INVALID);
    }
    await expect(decodeReplayBinary(rewrite((bytes) => bytes.slice(0, -1)))).rejects.toThrow(INVALID);
  });

  it('shares immutable input combinations without sharing mutable player poses', async () => {
    const replay = await decodeReplayBinary(fixture());
    const first = replay.frames[0]!.players[0]!;
    const next = replay.frames[1]!.players[0]!;
    expect(first.input).toBe(next.input);
    expect(first.motion?.viewmodel_offset).toBe(next.motion?.viewmodel_offset);
    expect(Object.isFrozen(first.motion?.viewmodel_offset)).toBe(true);
    expect(Object.isFrozen(first.input)).toBe(true);
    expect(() => { first.input!.forward = false; }).toThrow(TypeError);
    expect(next.input!.forward).toBe(true);
    expect(first.position).not.toBe(next.position);
    expect(next.position).toEqual([-999.9375, 65, 31.9375]);
  });

  it('decodes Rust-produced identities, pose deltas, input, utility lifetimes and bomb state', async () => {
    const replay = await decodeReplayBinary(fixture());
    expect(replay.frames.map((frame) => frame.tick)).toEqual([8, 16, 24]);
    expect(replay.frames[0]?.players[0]).toMatchObject({ id: '76561198000000001', name: 'Player', team: 'A', position: [-1000, 64, 32], yaw: 179, pitch: -32, input: { forward: true, fire: true } });
    expect(replay.frames[1]?.players[0]).toMatchObject({ position: [-999.9375, 65, 31.9375], yaw: -179, pitch: 45 });
    expect(replay.frames[0]?.projectiles[0]).toMatchObject({
      id: 'projectile:42:3', phase: 'flying', owner_id: '76561198000000001', start_tick: 8, end_tick: 15,
      position: [1, 2, 3], angles: [-75.5, -148.25, 167.875], radius: null,
    });
    expect(replay.frames[1]?.projectiles[0]).toMatchObject({ phase: 'effect', kind: 'smoke', radius: 144, start_tick: 16, end_tick: 64, masks_vision: true });
    expect(replay.frames[1]?.projectiles[0]?.angles).toBeUndefined();
    expect(replay.frames[2]?.bomb).toEqual({ position: [4, 5, 0], state: 'planted', carrier_id: null });
  });

  it('reads optional flight angles only on flying projectiles and bounds every axis', async () => {
    // Active flight with angles, followed by zigzag deltas for [1, 2, 3].
    const flagOffset = (payload: Uint8Array) => {
      const offset = Buffer.from(payload).indexOf(Buffer.from([17, 32, 64, 96]));
      expect(offset).toBeGreaterThanOrEqual(0);
      return offset;
    };
    const absent = rewrite((payload) => {
      const at = flagOffset(payload);
      payload[at] = 1;
      return Uint8Array.from([...payload.subarray(0, at + 4), ...payload.subarray(at + 10)]);
    });
    const { frames } = await decodeReplayBinary(absent);
    expect(frames[0]?.projectiles[0]?.angles).toBeUndefined();
    expect(frames[0]?.projectiles[0]).toMatchObject({ radius: null, start_tick: 8, end_tick: 15 });
    for (const flags of [21, 49]) {
      const invalidFlags = rewrite((payload) => { payload[flagOffset(payload)] = flags; });
      await expect(decodeReplayBinary(invalidFlags)).rejects.toThrow(INVALID);
    }
    for (const axis of [0, 1, 2]) {
      const invalidAxis = rewrite((payload) => {
        const offset = flagOffset(payload) + 4 + 2 * axis;
        new DataView(payload.buffer, payload.byteOffset).setInt16(offset, axis === 1 ? -23041 : 23041, true);
      });
      await expect(decodeReplayBinary(invalidAxis)).rejects.toThrow(INVALID);
    }
  });

  it('reads a canonical four-byte position delta at the supported coordinate limit', async () => {
    const binary = rewrite((payload) => firstXDelta(payload, [0xff, 0x8f, 0xa1, 0x0f]));
    const { frames } = await decodeReplayBinary(binary);
    expect(frames[0]?.players[0]?.position).toEqual([-1_000_000, 64, 32]);
  });

  it.each([
    ['a redundant zero group', [0x80, 0x00]],
    ['an overflowing final group', [0xff, 0xff, 0xff, 0xff, 0x10]],
  ] as const)('rejects a position delta with %s', async (_label, encoding) => {
    const binary = rewrite((payload) => firstXDelta(payload, encoding));
    await expect(decodeReplayBinary(binary)).rejects.toThrow(INVALID);
  });

  it('rejects a truncated delta in a valid compression envelope', async () => {
    const binary = rewrite((payload) => payload.slice(0, firstPlayerOffset(payload) + 2));
    await expect(decodeReplayBinary(binary)).rejects.toThrow(INVALID);
  });

  it('rejects a duplicate roster index within a frame', async () => {
    const binary = rewrite((payload) => {
      const first = firstPlayerOffset(payload);
      const second = firstPoseOffset(payload) + 2;
      expect([payload[first], payload[second]]).toEqual([0, 1]);
      payload[second] = payload[first]!;
    });
    await expect(decodeReplayBinary(binary)).rejects.toThrow(INVALID);
  });

  it('decodes intervening observer packets without moving the next position predictor', async () => {
    const { frames } = await decodeReplayBinary(fixture());
    expect(frames[1]?.players[1]?.view).toEqual({
      eyes: [{ offset: 1, position: [500.5, -249.75, 0.125], eye_z: 63.875, pitch: 15.625, yaw: -178.75 }],
      kicks: [
        { time: 256, angles: [0, 0, 0, 0, 0] },
        { time: 256, angles: [-0.5, 1.25, -1.125, 0.25, 0] },
      ],
    });
    expect(frames[2]?.players[1]?.view).toBeUndefined();
  });

  it('rejects unknown observer flags, invalid eye times and invalid recoil intervals', async () => {
    const damaged = [
      [32], [1, 0, 0, 0, 0, 0, 64, 0, 0, 0, 0], [1, 16, 0, 0, 0, 0, 64, 0, 0, 0, 0],
      [16, 0], [16, 129], [16, 1, 1, 16, 0, 0, 0, 0, 0],
      [16, 2, 1, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0],
    ];
    for (const bytes of damaged) {
      await expect(decodeReplayBinary(rewrite((payload) => {
        payload.set(bytes, firstPoseOffset(payload) + 1);
      }))).rejects.toThrow(INVALID);
    }
  });

  it('leaves the pose absent when a player record carries no samples', async () => {
    const { frames } = await decodeReplayBinary(fixture());
    for (const player of frames.flatMap((frame) => frame.players)) expect('pose' in player).toBe(false);
  });

  it('decodes recorded pose samples through the shared string palette', async () => {
    const { frames } = await decodeReplayBinary(rewrite((payload) => {
      const clip = stringIndex(payload, 'ak47'); const name = stringIndex(payload, 'Player');
      return firstPose(payload, 2, [[clip, 0x4000, 0xffff], [name, 0xffff, 1]]);
    }));
    expect(frames[0]?.players[0]?.pose).toEqual({
      samples: [
        { clip: 'ak47', phase: 0x4000, weight: 0xffff },
        { clip: 'Player', phase: 0xffff, weight: 1 },
      ],
      velocity: null, body_yaw: null, aim: null, upper_body: [], fire: null, jump: [], flinch: [],
    });
    expect(frames[0]?.players[0]?.weapon).toBe('ak47');
    expect('pose' in frames[0]!.players[1]!).toBe(false);
    expect(frames[1]?.players[0]?.pose).toBeUndefined();
  });

  it('keeps a planted skeleton rotation even when the pose has no AimCS task', async () => {
    const { frames } = await decodeReplayBinary(rewrite((payload) =>
      firstPose(payload, 0x81, [[stringIndex(payload, 'ak47'), 0, 1]], [{ u8: 0x40 }, -22816]),
    ));
    expect(frames[0]?.players[0]?.pose).toMatchObject({ body_yaw: -178.25, aim: null, upper_body: [], fire: null });
  });

  it('decodes raw velocity, AimCS parameters and the shooting clip after the pose samples', async () => {
    const { frames } = await decodeReplayBinary(rewrite((original) => {
      const [payload, shot] = appendString(original, 'shoot_rifle');
      return firstPose(payload, 0xe1, [[stringIndex(payload, 'ak47'), 0x4000, 0xffff]], [
        4000, -32768, 32767, 0x8100, 0x8000, { u8: 197 }, { u8: 175 }, { u8: 0xc0 }, 128, shot, 0x2000, 0xffff,
      ]);
    }));
    expect(frames[0]?.players[0]?.pose).toEqual({
      samples: [{ clip: 'ak47', phase: 0x4000, weight: 0xffff }],
      velocity: [250, -2048, 2047.9375],
      body_yaw: 1,
      aim: { yaw: 0x8100, pitch: 0x8000, weapon_drop: 197, crouch: 175 },
      upper_body: [],
      fire: { clip: 'shoot_rifle', phase: 0x2000, weight: 0xffff },
      jump: [],
      flinch: [],
    });
    expect('pose' in frames[0]!.players[1]!).toBe(false);
    const aimOnly = await decodeReplayBinary(rewrite((payload) => firstPose(
      payload, 0x41, [[stringIndex(payload, 'ak47'), 0, 1]], [2, 7, { u8: 170 }, { u8: 0 }],
    )));
    expect(aimOnly.frames[0]?.players[0]?.pose).toEqual({
      samples: [{ clip: 'ak47', phase: 0, weight: 1 }],
      velocity: null,
      body_yaw: null,
      aim: { yaw: 2, pitch: 7, weapon_drop: 170, crouch: 0 },
      upper_body: [],
      fire: null,
      jump: [],
      flinch: [],
    });
  });

  it('retains simultaneous jump and hit impulses with independent weights', async () => {
    const { frames } = await decodeReplayBinary(rewrite((original) => {
      const [first, start] = appendString(original, 'jump_additive_start_pistol');
      const [payload, hit] = appendString(first, 'flinch_arm_right_pistol');
      return firstPose(payload, 0x81, [[stringIndex(payload, 'ak47'), 0, 1]], [
        { u8: 0x60 }, { u8: 1 }, start, 6830, 65535, { u8: 1 }, hit, 40959, 65535, 128,
      ]);
    }));
    expect(frames[0]?.players[0]?.pose).toMatchObject({
      jump: [{ clip: 'jump_additive_start_pistol', phase: 6830, weight: 65535 }],
      flinch: [{ clip: 'flinch_arm_right_pistol', phase: 40959, weight: 65535 }],
      body_yaw: 1,
    });
  });

  it('decodes both weapon actions at their recorded phases across a switch', async () => {
    const { frames } = await decodeReplayBinary(rewrite((original) => {
      const [first, release] = appendString(original, 'throw_underhand_grenade');
      const [payload, draw] = appendString(first, 'draw_karambit');
      return firstPose(payload, 0x81, [[stringIndex(payload, 'ak47'), 0, 1]], [
        { u8: 2 }, release, 18_900, 135 * 257, draw, 3072, 120 * 257,
      ]);
    }));
    expect(frames[0]?.players[0]?.pose).toMatchObject({
      upper_body: [
        { clip: 'throw_underhand_grenade', phase: 18_900, weight: 135 * 257 },
        { clip: 'draw_karambit', phase: 3072, weight: 120 * 257 },
      ],
      fire: null,
    });
    expect(frames[0]?.players[1]?.pose).toBeUndefined();
  });

  it('rejects unbounded, unknown, malformed, flag-only and non-shooting poses', async () => {
    const cases: ((payload: Uint8Array) => Uint8Array)[] = [
      (payload) => firstPose(payload, 17, Array.from({ length: 17 }, () => [stringIndex(payload, 'ak47'), 0, 1] as const)),
      (payload) => firstPose(payload, 1, [[0xfffe, 0, 1]]),
      (payload) => firstPose(payload, 1, [[stringIndex(payload, 'projectile:42:3'), 0, 1]]),
      (payload) => firstPose(payload, 1, [[stringIndex(payload, 'ak47'), 0x8000, 0]]),
      (payload) => firstPose(payload, 2, [[stringIndex(payload, 'ak47'), 0, 1]]),
      (payload) => firstPose(payload, 0xe0, []),
      (payload) => firstPose(payload, 0x20, [], [0, 0, 0]),
      (payload) => firstPose(payload, 0x81, [[stringIndex(payload, 'ak47'), 0, 1]], [{ u8: 0 }]),
      (payload) => firstPose(payload, 0x81, [[stringIndex(payload, 'ak47'), 0, 1]], [{ u8: 17 }]),
      (payload) => firstPose(payload, 0x81, [[stringIndex(payload, 'ak47'), 0, 1]], [{ u8: 0x20 }, { u8: 0 }, { u8: 0 }]),
      (payload) => firstPose(payload, 0x81, [[stringIndex(payload, 'ak47'), 0, 1]], [{ u8: 0x20 }, { u8: 17 }]),
      (payload) => firstPose(payload, 0x81, [[stringIndex(payload, 'ak47'), 0, 1]], [{ u8: 0x20 }, { u8: 0 }, { u8: 1 }, stringIndex(payload, 'ak47'), 0, 1]),
      (payload) => firstPose(payload, 0x81, [[stringIndex(payload, 'ak47'), 0, 1]], [{ u8: 0x40 }, 23041]),
      (payload) => firstPose(payload, 0x81, [[stringIndex(payload, 'ak47'), 0, 1]], [{ u8: 1 }, 0xffff, 0, 1]),
      (payload) => firstPose(payload, 0x81, [[stringIndex(payload, 'ak47'), 0, 1]], [{ u8: 1 }, stringIndex(payload, 'ak47'), 0, 0]),
      (payload) => {
        const clip = stringIndex(payload, 'ak47');
        return firstPose(payload, 0x81, [[clip, 0, 1]], [{ u8: 2 }, clip, 0, 0xffff, clip, 0, 1]);
      },
      (payload) => firstPose(payload, 0x81, [[stringIndex(payload, 'ak47'), 0, 1]], [{ u8: 0x80 }, stringIndex(payload, 'ak47'), 0, 1]),
      (original) => {
        const [payload, shot] = appendString(original, 'shoot_rifle');
        return firstPose(payload, 0x81, [[stringIndex(payload, 'ak47'), 0, 1]], [{ u8: 0x80 }, shot, 0, 0]);
      },
      (original) => {
        const [payload, shot] = appendString(original, 'shoot_/rifle');
        return firstPose(payload, 0x81, [[stringIndex(payload, 'ak47'), 0, 1]], [{ u8: 0x80 }, shot, 0, 1]);
      },
    ];
    for (const mutate of cases) await expect(decodeReplayBinary(rewrite(mutate))).rejects.toThrow(INVALID);
  });

  it('decodes per-sample side, agent, crouch, active weapon and paint through the shared look palette', async () => {
    const replay = await decodeReplayBinary(fixture());
    const [first, second, third] = replay.frames.map((frame) => frame.players);
    expect(first?.[0]).toMatchObject({ side: 'T', character: 5036, duck: 0, weapon_item: 7, weapon_paint: { kit: 724, seed: 512, wear: 0.125 } });
    expect(first?.[1]).toMatchObject({ id: '76561198000000002', team: 'B', side: 'CT', character: 5037, duck: 1, weapon_item: 43, weapon_paint: null });
    expect(second?.[0]?.duck).toBeCloseTo(0.5, 2);
    expect(second?.[1]).toMatchObject({ side: 'CT', character: null });
    expect(third?.[0]?.duck).toBe(1);
    expect(third?.[1]).toMatchObject({ alive: false, side: null, weapon_item: null, weapon_paint: null });
    expect(first?.[0]?.weapon_paint).toBe(third?.[0]?.weapon_paint);
    expect(Object.isFrozen(first?.[0]?.weapon_paint)).toBe(true);
  });

  it('decodes inferno flames at their recorded positions and leaves other projectiles without flames', async () => {
    const replay = await decodeReplayBinary(fixture());
    expect(replay.frames[0]?.projectiles.every((projectile) => projectile.flames.length === 0)).toBe(true);
    const inferno = (frame: number) => replay.frames[frame]?.projectiles.find((projectile) => projectile.kind === 'inferno');
    expect(inferno(1)).toMatchObject({ id: 'effect:inferno:id:109:16', phase: 'effect', position: [-200, 300, -40], radius: 150, flames: [[-210, 290.5, -40], [-180.25, 310, -38]] });
    expect(inferno(2)?.flames).toEqual([[-210, 290.5, -40], [-180.25, 310, -38], [-195, 330, -39.5]]);
    expect(replay.frames[1]?.projectiles.find((projectile) => projectile.kind === 'smoke')?.flames).toEqual([]);
  });

  it('shares inventory and native smoke keyframes across sampled poses', async () => {
    const { frames } = await decodeReplayBinary(fixture());
    const player = frames[0]!.players[0]!;
    expect(player.motion).toEqual({
      airborne: true, planting: false, defusing: false, flash_remaining: 1.25, reloading: false,
      scoped: true, zoom_level: 2, fov_override: 15, on_ladder: true, silencer_on: false,
      needs_bolt_action: true, pin_pulled: true, throw_strength: 128 / 255, active_weapon_ammo: 0,
      active_weapon_entity: 0x14321, pawn_entity: 0x40002, aim_punch_pitch: -2.125, aim_punch_yaw: 0.25,
      view_punch: [-0.5, 0, 1], flash_max_alpha: 193, flash_onset_tick: 7, eye_offset_z: 51.75,
      weapon_switch_tick: 7, weapon_draw_alt: true, weapon_inspect: [8, 991], stride_phase: 15230, left_handed: true, viewmodel_fov: 68, viewmodel_offset: [1.25, -0.5, -1.75],
    });
    expect(player.inventory?.weapons[0]).toMatchObject({ item: 7, active: true, attributes: [[113, 5342]], name: 'Test AK' });
    expect(player.inventory).toBe(frames[1]!.players[0]!.inventory);
    const shape = frames[1]!.projectiles[0]!.smoke_field;
    expect(shape).toEqual([{ tick: 16, server_tick: 980, cells: Uint8Array.of(0, 2, 2, 0, 255, 128, 46, 134, 1, 0, 32) }]);
    expect(frames[2]!.projectiles[0]!.smoke_field).toBe(shape);
  });

  it('rejects reserved zoom and silencer values, invalid handles and future flash onsets', async () => {
    const motion = (bytes: Uint8Array) => new DataView(bytes.buffer, bytes.byteOffset + firstMotionOffset(bytes));
    for (const mutate of [
      (view: DataView) => view.setUint8(1, view.getUint8(1) | 0x30),
      (view: DataView) => view.setUint8(1, view.getUint8(1) | 0xc0),
      (view: DataView) => { view.setUint16(7, 0xffff, true); view.setUint8(9, 0xff); },
      (view: DataView) => view.setUint32(19, 9, true),
      (view: DataView) => view.setUint8(43, 9), // Weapon change before tick zero.
      (view: DataView) => view.setUint8(44, 2), // Reserved deployment bits.
      (view: DataView) => view.setUint16(47, 2, true), // Inspection before the weapon change.
      (view: DataView) => view.setUint16(49, 0, true), // No intro progress.
    ]) await expect(decodeReplayBinary(rewrite((bytes) => { mutate(motion(bytes)); }))).rejects.toThrow(INVALID);
  });

  it('reads consecutive keyframes with an empty field and a full-grid span', async () => {
    const count = 32 ** 3;
    const encoded = rewrite((payload) => {
      const start = smokeCellsOffset(payload);
      const end = start + 13;
      const extra = new Uint8Array(12 + 12 + count + 5);
      const view = new DataView(extra.buffer);
      view.setUint32(0, 22, true);
      view.setUint32(4, 986, true);
      view.setUint32(12, 29, true);
      view.setUint32(16, 993, true);
      view.setUint16(20, 1, true);
      view.setUint16(22, count, true);
      extra.fill(255, 24, 24 + count);
      view.setUint16(27 + count, count, true);
      const result = new Uint8Array(payload.length + extra.length);
      result.set(payload.subarray(0, end));
      result.set(extra, end);
      result.set(payload.subarray(end), end + extra.length);
      const header = new DataView(result.buffer);
      header.setUint16(start - 18, 3, true);
      header.setUint32(start - 16, 11 + 4 + count, true);
      return result;
    });
    const { frames } = await decodeReplayBinary(encoded);
    const track = frames[1]!.projectiles[0]!.smoke_field!;
    expect(track.map((frame) => frame.tick)).toEqual([16, 22, 29]);
    expect(track[1]!.cells).toHaveLength(0);
    expect(track[2]!.cells).toHaveLength(count + 4);
    expect(track[2]!.cells[4 + 512]).toBe(254);
    expect(track[2]!.cells[4 + 513]).toBe(127);
    expect(track[2]!.cells[4 + 1582]).toBe(31);
    expect((track[0]!.cells as Uint8Array).buffer).toBe((track[2]!.cells as Uint8Array).buffer);
    expect(frames[2]!.projectiles[0]!.smoke_field).toBe(track);
  });

  it.each([16, 15])('rejects a subsequent keyframe at tick %s after tick 16', async (tick) => {
    const binary = rewrite((payload) => {
      const start = smokeCellsOffset(payload);
      const end = start + 13;
      const result = new Uint8Array(payload.length + 12);
      result.set(payload.subarray(0, end));
      result.set(payload.subarray(end), end + 12);
      const view = new DataView(result.buffer);
      view.setUint16(start - 18, 2, true);
      view.setUint32(end, tick, true);
      view.setUint32(end + 4, 986, true);
      return result;
    });
    await expect(decodeReplayBinary(binary)).rejects.toThrow(INVALID);
  });

  it.each([
    ['zero density', 0, 0],
    ['zero length', 6, 0],
    ['overlapping cells', 9, 513],
    ['cells past the grid', 4, 32_767],
    ['truncated density span', 11, 2],
    ['excess density count', -2, 32_769],
    ['mismatched field length', -16, 12],
  ] as const)('rejects a smoke run with %s', async (_kind, offset, value) => {
    const invalid = rewrite((payload) => {
      const runs = smokeCellsOffset(payload);
      const view = new DataView(payload.buffer, payload.byteOffset, payload.byteLength);
      if (offset === 0) view.setUint8(runs + offset, value);
      else view.setUint16(runs + offset, value, true);
    });
    await expect(decodeReplayBinary(invalid)).rejects.toThrow(INVALID);
  });

  it('carries native RGB only on smoke effects and validates the presence flag', async () => {
    const { frames } = await decodeReplayBinary(fixture());
    expect(frames[0]!.projectiles[0]!.smoke_color).toBeUndefined();
    expect(frames[1]!.projectiles[0]!.smoke_color).toEqual([180, 129, 50]);
    expect(frames[2]!.projectiles[0]!.smoke_color).toEqual([75, 127, 155]);
    expect(frames[1]!.projectiles.find((projectile) => projectile.kind === 'inferno')?.smoke_color).toBeUndefined();

    for (const invalidFlag of [11, 31]) {
      const wrongFlags = rewrite((payload) => {
        const offset = payload.findIndex((flag, index) => flag === 15
          && payload[index + 1] === 180 && payload[index + 2] === 129 && payload[index + 3] === 50);
        expect(offset).toBeGreaterThanOrEqual(0);
        payload[offset] = invalidFlag;
      });
      await expect(decodeReplayBinary(wrongFlags)).rejects.toThrow(INVALID);
    }
  });

  it('rejects a look palette entry with an unknown side, a zero paint kit or an out-of-range wear', async () => {
    const side = rewrite((payload) => { payload[lookPaletteOffset(payload) + 2] = 3; });
    await expect(decodeReplayBinary(side)).rejects.toThrow(INVALID);
    const kit = rewrite((payload) => new DataView(payload.buffer).setUint32(lookPaletteOffset(payload) + 2 + 6, 0, true));
    await expect(decodeReplayBinary(kit)).rejects.toThrow(INVALID);
    const wear = rewrite((payload) => new DataView(payload.buffer).setFloat32(lookPaletteOffset(payload) + 2 + 14, 1.5, true));
    await expect(decodeReplayBinary(wear)).rejects.toThrow(INVALID);
    const count = rewrite((payload) => new DataView(payload.buffer).setUint16(lookPaletteOffset(payload), 0, true));
    await expect(decodeReplayBinary(count)).rejects.toThrow(INVALID);
  });

  it('decodes exact off-sample and simultaneous shot ticks plus nullable reload state', async () => {
    const { frames } = await decodeReplayBinary(fixture());
    expect(frames[0]?.weapon_fires).toBeUndefined();
    expect(frames[1]?.weapon_fires).toEqual([
      { tick: 10, player_id: '76561198000000001', weapon_item: 7, silenced: false, weapon_entity: 0x14321, ray: { origin: [42, -11, 64.5], pitch: -12.5, yaw: 135 } },
      { tick: 10, player_id: '76561198000000002', weapon_item: 61, silenced: true, weapon_entity: null },
      { tick: 16, player_id: '76561198000000001', weapon_item: 7, silenced: false, weapon_entity: 0x14321 },
    ]);
    expect(frames[0]?.players[0]?.motion?.reloading).toBe(false);
    expect(frames[1]?.players[0]?.motion?.reloading).toBe(true);
    expect(frames[2]?.players[0]?.motion?.reloading).toBeUndefined();
  });

  it('rejects invalid shot order, roster and item references', async () => {
    const shots = (bytes: Uint8Array) => new DataView(bytes.buffer,
      bytes.byteOffset + detonationTableOffset(bytes) - 50, 50);
    await expect(decodeReplayBinary(rewrite((payload) => shots(payload).setUint32(31, 9, true)))).rejects.toThrow(INVALID);
    await expect(decodeReplayBinary(rewrite((payload) => shots(payload).setUint8(4, 64)))).rejects.toThrow(INVALID);
    await expect(decodeReplayBinary(rewrite((payload) => shots(payload).setUint16(5, 0, true)))).rejects.toThrow(INVALID);
    await expect(decodeReplayBinary(rewrite((payload) => shots(payload).setUint8(7, 8)))).rejects.toThrow(INVALID);
    await expect(decodeReplayBinary(rewrite((payload) => shots(payload).setFloat32(11, NaN, true)))).rejects.toThrow(INVALID);
    await expect(decodeReplayBinary(rewrite((payload) => shots(payload).setFloat32(27, Infinity, true)))).rejects.toThrow(INVALID);
  });

  it('decodes the HE prefix and exact position without adding an extra frame', async () => {
    const replay = await decodeReplayBinary(fixture());
    expect(replay.he_detonations).toEqual([
      { tick: 4, entity_id: 148, position: [-664.75, -930.71875, -191.5625] },
      { tick: 16, entity_id: 201, position: [12, 24, 36] },
    ]);
    expect(replay.frames[0]?.tick).toBe(8);
  });

  it('rejects excessive, unordered, duplicate and non-finite HE records', async () => {
    const table = (bytes: Uint8Array) => new DataView(bytes.buffer, bytes.byteOffset + detonationTableOffset(bytes), 44);
    const rewriteTable = (mutate: (view: DataView) => void) => rewrite((bytes) => mutate(table(bytes)));
    for (const invalid of [
      rewriteTable((view) => view.setUint32(0, 65_537, true)),
      rewriteTable((view) => view.setUint32(24, 25, true)),
      rewriteTable((view) => view.setUint32(24, 2, true)),
      rewriteTable((view) => { view.setUint32(24, 4, true); view.setUint32(28, 148, true); }),
      rewriteTable((view) => view.setFloat32(12, Infinity, true)),
      rewrite((bytes) => bytes.subarray(0, bytes.length - 1)),
    ]) await expect(decodeReplayBinary(invalid)).rejects.toThrow(INVALID);
  });

  it('restores exact finite Demo rays, including a pre-window hit and multiple rays on one tick', async () => {
    expect((await decodeReplayBinary(fixture())).bullet_traces).toEqual([
      { tick: 4, start: [1.5, 2, 3], end: [4, 5, -6.25] },
      { tick: 11, start: [7, 8, 9], end: [10, 11, 12] },
      { tick: 11, start: [7, 8, 9], end: [-13, 14, 15] },
    ]);
    const table = (bytes: Uint8Array) => new DataView(bytes.buffer, bytes.byteOffset + combatTableOffset(bytes) - 88, 88);
    for (const mutate of [
      (data: DataView) => data.setUint32(0, 1_000_001, true),
      (data: DataView) => data.setUint32(4, 25, true),
      (data: DataView) => data.setUint32(32, 3, true),
      (data: DataView) => data.setFloat32(20, NaN, true),
      (data: DataView) => { for (const at of [8, 12, 16]) data.setFloat32(at + 12, data.getFloat32(at, true), true); },
    ]) await expect(decodeReplayBinary(rewrite((bytes) => { mutate(table(bytes)); }))).rejects.toThrow(INVALID);
  });

  it('preserves combat identities and off-stride ticks and rejects invalid references and counts', async () => {
    const replay = await decodeReplayBinary(fixture());
    const parties = { tick: 10, victim_player_id: '76561198000000002', attacker_player_id: '76561198000000001', hitgroup: 1, headshot: true };
    expect(replay.hurt_events).toEqual([{ ...parties, damage: 100, armor_damage: 8 }]);
    expect(replay.death_events).toEqual([{
      ...parties, weapon_item: 7, penetrated: 2, noscope: false, throughsmoke: true,
      ragdoll: {
        victim_position: [42.03125, -12.015625, 64.125], attacker_position: [40.25, -10.5, 64],
        ragdoll_origin: [42.125, -12, 63], ragdoll_velocity: [120, 3, -36], ragdoll_force: [24, -20, 71.5],
        force_is_direction: false, impact_position: [41.75, -12, 128.125],
        force_bone: 6, death_yaw: -97.25, death_pose: 15, death_frame: 3,
      },
      dropped_weapons: [
        { weapon_item: 13, weapon_entity: 6_635_896, end_tick: 22, samples: [
          { tick: 10, position: [42, -12.5, 110.25], angles: [-2.5, 179.75, 0.5] },
          { tick: 13, position: [39.5, -13, 111], angles: [-5, -176.5, -1] },
        ] },
        { weapon_item: 31, weapon_entity: 4_899_169, end_tick: null, samples: [
          { tick: 10, position: [41, -11, 109], angles: [5, 90, -90] },
        ] },
        { weapon_item: 43, weapon_entity: 14_172_296, end_tick: 21, samples: [
          { tick: 10, position: [39, -9, 108], angles: [-1, 140, 0] },
        ] },
      ],
    }]);
    expect(replay.grenade_throw_events).toEqual([{ tick: 9, player_id: '76561198000000002', kind: 'smoke', strength: 128 / 255 }]);
    const table = (bytes: Uint8Array) => {
      const start = combatTableOffset(bytes);
      return new DataView(bytes.buffer, bytes.byteOffset + start, dynamicPropTableOffset(bytes) - start);
    };
    for (const mutate of [
      (data: DataView) => data.setUint32(0, 100_001, true),
      (data: DataView) => data.setUint32(4, 7, true),
      (data: DataView) => data.setUint8(8, 2),
      (data: DataView) => data.setUint8(24, 0x80),
      (data: DataView) => data.setUint16(30, 0x400, true),
      (data: DataView) => data.setUint16(30, 0x3ff, true),
      (data: DataView) => data.setFloat32(32, NaN, true),
      (data: DataView) => data.setUint8(data.byteLength - 2, 0xff),
    ]) await expect(decodeReplayBinary(rewrite((bytes) => { mutate(table(bytes)); }))).rejects.toThrow(INVALID);
  });

  it('rejects invalid weapon releases, duplicate handles and poses outside the drop interval', async () => {
    for (const mutate of [
      (data: DataView) => data.setUint8(0, 0),
      (data: DataView) => data.setUint8(0, 4),
      (data: DataView) => data.setUint16(1, 49, true),
      (data: DataView) => data.setUint32(3, 0xff_ffff, true),
      (data: DataView) => data.setUint32(3, 0x4000, true),
      (data: DataView) => data.setUint32(7, 13, true),
      (data: DataView) => data.setUint32(7, 25, true),
      (data: DataView) => data.setUint16(11, 0, true),
      (data: DataView) => data.setUint16(11, 4097, true),
      (data: DataView) => data.setUint32(13, 11, true),
      (data: DataView) => data.setFloat32(17, Infinity, true),
      (data: DataView) => data.setFloat32(29, 181, true),
      (data: DataView) => data.setUint32(41, 10, true),
      (data: DataView) => data.setUint32(71, 6_635_896, true),
    ]) {
      const wire = rewrite((bytes) => {
        const offset = combatTableOffset(bytes) + 114;
        mutate(new DataView(bytes.buffer, bytes.byteOffset + offset));
      });
      await expect(decodeReplayBinary(wire)).rejects.toThrow(INVALID);
    }
  });

  it('rejects old versions and every truncated prefix instead of returning a partial replay', async () => {
    const bytes = fixture();
    for (let length = 0; length < 16; length += 1) await expect(decodeReplayBinary(bytes.slice(0, length))).rejects.toThrow(INVALID);
    for (let length = 16; length < bytes.byteLength; length += 1) await expect(decodeReplayBinary(bytes.slice(0, length))).rejects.toThrow('二进制数据解压失败，请重试。');
    const old = fixture(); new DataView(old).setUint16(4, 16, true);
    await expect(decodeReplayBinary(old)).rejects.toThrow('不支持的二进制回放格式');
    const extra = new Uint8Array(bytes.byteLength + 1); extra.set(new Uint8Array(bytes));
    await expect(decodeReplayBinary(extra.buffer)).rejects.toThrow('二进制数据解压失败，请重试。');
  });

  it('rejects allocation bombs, CRC corruption and oversized shared tables', async () => {
    for (const [offset, message] of [[8, '二进制数据超过大小限制。'], [12, '二进制数据不完整或校验失败，请重试。']] as const) {
      const bytes = fixture(); new DataView(bytes).setUint32(offset, 0xffffffff, true);
      await expect(decodeReplayBinary(bytes)).rejects.toThrow(message);
    }
    const badTable = rewrite((bytes) => new DataView(bytes.buffer).setUint16(stringTableOffset(bytes), 0xffff, true));
    await expect(decodeReplayBinary(badTable)).rejects.toThrow(INVALID);
  });

  it.runIf(process.env.VIBE_REPLAY_V18_BIN !== undefined)('decodes the real dense demo and keeps all measured records', async () => {
    const bytes = Uint8Array.from(readFileSync(process.env.VIBE_REPLAY_V18_BIN!));
    const replay = await decodeReplayBinary(bytes.buffer);
    expect(replay.frames.length).toBe(56_461);
    const turning = replay.frames.find(({ tick }) => tick === 108916)?.players.find(({ name }) => name === 'karrigan');
    expect(turning?.pose).toMatchObject({ body_yaw: -177.0234375, aim: null });
    expect(turning?.yaw).toBeCloseTo(-142.436, 2);
    const airborne = replay.frames.find(({ tick }) => tick === 9026)?.players.find(({ name }) => name === 'YEKINDAR');
    expect(airborne?.pose).toMatchObject({
      jump: [
        { clip: 'jump_additive_start_pistol', phase: 6827, weight: 155 * 257 },
        { clip: 'jump_additive_crouch_start_pistol', phase: 6827, weight: 100 * 257 },
      ],
      flinch: [{ clip: 'flinch_arm_right_pistol', phase: 40959, weight: 65535 }],
    });
    const crossing = replay.frames.find(({ tick }) => tick === 9082)?.players.find(({ name }) => name === 'FalleN');
    expect(crossing?.pose?.flinch).toEqual([
      { clip: 'flinch_stomach_pistol', phase: 24135, weight: 215 * 257 },
      { clip: 'flinch_chest_pistol', phase: 1920, weight: 40 * 257 },
    ]);
    const smoke = createHash('sha256');
    const tracks = new Set(replay.frames.flatMap((frame) =>
      frame.projectiles.map((projectile) => projectile.smoke_field).filter((field) => field != null)));
    const header = Buffer.alloc(12);
    for (const track of tracks) {
      for (const { tick, server_tick, cells } of track) {
        header.writeUInt32LE(tick);
        header.writeUInt32LE(server_tick, 4);
        header.writeUInt32LE(cells.length, 8);
        smoke.update(header).update(cells as Uint8Array);
      }
    }
    // Hash the same tick, server clock, byte count and spans as the source JSON.
    expect(smoke.digest('hex')).toBe('8277809b89f92160f5b09a24160e8410ba1f653af0c17b08a761c9157e54c8bd');
    const props = replay.fidelity.dynamic_props!;
    expect(props).toHaveLength(4);
    for (const [x, breakTick, resetTick] of [[-1919, 1710, 4361], [-1336, 1590, 4361], [-1172, 6135, 9781], [-863.03125, 39002, 41011]]) {
      expect(props.find(({ spawn_origin }) => spawn_origin[0] === x)?.states).toEqual(expect.arrayContaining([
        expect.objectContaining({ tick: breakTick, intact: false }), expect.objectContaining({ tick: resetTick, intact: true }),
      ]));
    }
    expect(replay.bullet_traces).toHaveLength(349);
    expect(replay.hurt_events).toHaveLength(491);
    expect(replay.death_events).toHaveLength(134);
    const drops = replay.death_events.flatMap(({ dropped_weapons }) => dropped_weapons ?? []);
    expect(drops).toHaveLength(200);
    expect(drops.reduce((sum, drop) => sum + drop.samples.length, 0)).toBe(17_055);
    expect(drops.filter(({ weapon_item }) => weapon_item >= 43 && weapon_item <= 48)).toHaveLength(65);
    expect(replay.death_events.find(({ tick }) => tick === 143370)?.dropped_weapons
      ?.map(({ weapon_item }) => weapon_item)).toEqual([61, 31]);
    const galil = drops.filter(({ weapon_entity }) => weapon_entity === 6_635_896);
    expect(galil.map((drop) => drop.samples[0]?.tick)).toEqual([116586, 119373]);
    expect(galil[0]?.end_tick).toBe(118988);
    expect(galil[0]?.samples[0]).toEqual({
      tick: 116586, position: [-1002.46875, 122.5, -122.21875], angles: [-2.5502014, 140.96454, 0.5781555].map(Math.fround),
    });
    const flash = replay.death_events.find(({ tick }) => tick === 116586)?.dropped_weapons
      ?.filter(({ weapon_item }) => weapon_item === 43);
    expect(flash).toHaveLength(1);
    expect(flash?.[0]).toMatchObject({ weapon_entity: 14_172_296, end_tick: 118996 });
    expect(flash?.[0]?.samples.find(({ tick }) => tick === 116614)?.position)
      .toEqual([-1045.5938, 106.21875, -164.96875].map(Math.fround));
    expect(replay.death_events.filter((event) => event.headshot)).toHaveLength(69);
    expect(replay.death_events.every(({ ragdoll }) => ragdoll?.ragdoll_origin != null
      && ragdoll.ragdoll_velocity !== null && ragdoll.ragdoll_force !== null
      && !ragdoll.force_is_direction && ragdoll.force_bone !== null && ragdoll.death_yaw !== null
      && ragdoll.death_pose === null && ragdoll.death_frame === null)).toBe(true);
    const palace = replay.death_events.filter(({ tick }) => tick >= 47281 && tick <= 47770);
    expect(palace.map(({ tick, ragdoll }) => [tick, ragdoll?.force_bone, ragdoll?.death_yaw]))
      .toEqual([[47281, 3, -161.0625], [47335, 6, -39.3125], [47770, 7, 159.96875]]);
    expect(palace[2]?.ragdoll?.ragdoll_force).toEqual([29854.664, -9045.922, 557.04205].map(Math.fround));
    expect(replay.hurt_events.some(({ tick, headshot, damage }) => tick === 47770 && headshot && damage === 142)).toBe(true);
    expect(replay.grenade_throw_events).toHaveLength(453);
    const smokeFlight = replay.frames.find((frame) => frame.tick === 8903)?.projectiles
      .find((projectile) => projectile.id === 'projectile:311:772');
    expect(smokeFlight).toMatchObject({
      phase: 'flying', kind: 'smoke', angles: [-24.984375, 132.453125, 93.921875],
    });
    expect(replay.frames.flatMap((frame) => frame.weapon_fires ?? [])).toHaveLength(1_990);
    const motionAt = (name: string, tick: number) => replay.frames.find((frame) => frame.tick === tick)
      ?.players.find((player) => player.name === name)?.motion;
    expect(motionAt('karrigan', 2869)).toMatchObject({ flash_onset_tick: 2869, flash_max_alpha: 255 });
    expect(motionAt('karrigan', 2905)?.flash_remaining).toBeCloseTo(4.417841, 5);
    expect(motionAt('m0NESY', 121477)).toMatchObject({
      weapon_switch_tick: 121427, weapon_draw_alt: false, weapon_inspect: [121476, 991],
    });
    expect(motionAt('m0NESY', 121789)).toMatchObject({
      weapon_switch_tick: 121788, weapon_draw_alt: true, weapon_inspect: null,
    });
    expect(motionAt('yuurih', 121739)).toMatchObject({
      weapon_switch_tick: 121719, weapon_draw_alt: false, weapon_inspect: [121737, 580],
    });
    expect(replay.he_detonations.length).toBeGreaterThan(0);
    // The dense sampler now includes the shot ticks themselves.
    expect(replay.frames.every((frame) => frame.weapon_fires?.every((fire) => fire.tick === frame.tick) ?? true)).toBe(true);
    expect(replay.frames.some((frame) => frame.players.some((player) => player.motion?.reloading === true))).toBe(true);
    expect(replay.frames.reduce((total, frame) => total + frame.players.length, 0)).toBeGreaterThan(100_000);
    const inputs = replay.frames.flatMap((frame) => frame.players.map((player) => player.input)).filter((input) => input !== null);
    const combinations = new Set(inputs);
    expect(combinations.size).toBeLessThanOrEqual(1024);
    expect(combinations.size).toBe(new Set(inputs.map((input) => JSON.stringify(input))).size);
    expect([...combinations].every(Object.isFrozen)).toBe(true);
    console.info(`Real replay input records: ${inputs.length}; shared combinations: ${combinations.size}`);
    expect(replay.frames.some((frame) => frame.players.some((player) => Math.abs(player.pitch) > 1))).toBe(true);
    expect(replay.frames.some((frame) => frame.projectiles.some((projectile) => projectile.phase === 'flying'))).toBe(true);
    expect(replay.frames.some((frame) => frame.projectiles.some((projectile) => projectile.phase === 'effect' && projectile.kind === 'smoke' && projectile.radius !== null))).toBe(true);
    expect(replay.frames.some((frame) => frame.projectiles.some((projectile) =>
      projectile.smoke_field?.some((frame) => frame.cells.length > 0)))).toBe(true);
    const smokeColors = new Set(replay.frames.flatMap((frame) => frame.projectiles.flatMap((projectile) =>
      projectile.smoke_color === undefined ? [] : [projectile.smoke_color.join(',')])));
    expect(smokeColors.has('180,129,50')).toBe(true);
    expect(smokeColors.has('75,127,155')).toBe(true);
    expect(replay.frames.some((frame) => frame.projectiles.some((projectile) => projectile.kind === 'incendiary'))).toBe(true);
    const groundFireKinds = new Set(replay.frames.flatMap((frame) => frame.projectiles
      .filter((projectile) => projectile.phase === 'effect' && projectile.flames.length > 0)
      .map((projectile) => projectile.kind)));
    expect(groundFireKinds.has('molotov') && groundFireKinds.has('incendiary')).toBe(true);
    const players = replay.frames.flatMap((frame) => frame.players);
    const looks = new Set(players.map((player) => `${player.side}/${player.character}`));
    expect(looks.has('T/5036') && looks.has('CT/5037')).toBe(true);
    expect(players.some((player) => player.duck > 0 && player.duck < 1)).toBe(true);
    expect(players.some((player) => player.motion?.airborne && player.motion.flash_remaining > 0)).toBe(true);
    expect(players.some((player) => player.inventory?.glove !== null && player.inventory?.weapons.some((item) => !item.active && item.attributes.length > 0))).toBe(true);
    const paints = new Set(players.flatMap((player) => player.weapon_paint === null ? [] : [`${player.weapon_item}:${player.weapon_paint.kit}`]));
    console.info(`Real replay looks: ${[...looks].join(' ')}; distinct (item, kit): ${paints.size}`);
    expect(paints.size).toBeGreaterThan(0);
  });
});
