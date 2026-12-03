import { MeshBasicMaterial, ShaderLib, SkinnedMesh, Vector3, type WebGLProgramParametersWithUniforms, type WebGLRenderer } from 'three';
import { describe, expect, it, vi } from 'vitest';

import {
  readPlayerKit, readSkinnedModel, type PlayerClip, type PlayerDirection, type PlayerKit, type PlayerPose, type SkinnedModel,
} from '../../data/playerAssetBinary';
import { mockAgentModel, mockPlayerKit, mockWeaponModel } from '../../dev/mockPlayerAssets';
import type { ReplayFrameRecord, ReplayPlayerRecord } from '../../shared/desktop/dto';
import { replayMotion } from '../../test/fixtures/matchAnalysis';
import { PlayerFigures } from './playerFigures';
import { inventoryWeaponKey } from './playerLooks';
import {
  createPoseRig, figureMotionAt, motionAt, playerMotion, PoseBuffers, posePlayer, poseTarget, skinMatrices, weaponMatrix, weaponMotionAt, type PlayerMotion, type PoseInput,
  type PoseRig,
} from './playerPose';

type Point = readonly [number, number, number];
type Quaternion = readonly [number, number, number, number];
interface Transform { readonly t?: Point; readonly q?: Quaternion; readonly s?: number }

const IDENTITY: Quaternion = [0, 0, 0, 1];
const about = (axis: Point, angle: number): Quaternion => {
  const sine = Math.sin(angle / 2);
  return [axis[0] * sine, axis[1] * sine, axis[2] * sine, Math.cos(angle / 2)];
};
const multiply = (a: Quaternion, b: Quaternion): Quaternion => [
  a[3] * b[0] + a[0] * b[3] + a[1] * b[2] - a[2] * b[1],
  a[3] * b[1] - a[0] * b[2] + a[1] * b[3] + a[2] * b[0],
  a[3] * b[2] + a[0] * b[1] - a[1] * b[0] + a[2] * b[3],
  a[3] * b[3] - a[0] * b[0] - a[1] * b[1] - a[2] * b[2],
];

function pose(frames: readonly (readonly Transform[])[]): PlayerPose {
  const all = frames.flat();
  return {
    frames: frames.length,
    translations: Float32Array.from(all.flatMap(({ t = [0, 0, 0] }) => t)),
    rotations: Float32Array.from(all.flatMap(({ q = IDENTITY }) => q)),
    scales: Float32Array.from(all.map(({ s = 1 }) => s)),
  };
}

const DIRECTIONS: readonly PlayerDirection[] = ['n', 'ne', 'e', 'se', 's', 'sw', 'w', 'nw'];

/**
 * Bones `root_motion`, `pelvis`, `spine_0`, `wpn`. Idle pelvis at z 40, crouched at 20; each run direction marks
 * the pelvis x with its index; the `test` delta lifts the pelvis and turns the spine, differently when crouched.
 */
function syntheticKit(): PlayerKit {
  const bones = ['root_motion', 'pelvis', 'spine_0', 'wpn'];
  const still = (pelvis: Transform, spine: Transform = {}): Transform[] => [{}, pelvis, { t: [0, 0, 10], ...spine }, { t: [5, -3, 12] }];
  const base = about([0, 0, 1], 0.7);
  const clip = (name: string, motion: PlayerClip['motion'], direction: PlayerDirection | null, frames: Transform[][]): PlayerClip => ({
    name, poseClass: 'rifle', motion, direction, duration: direction === null ? 0 : 1, fps: direction === null ? 0 : frames.length - 1,
    speed: direction === null ? null : 200, pose: pose(frames),
  });
  const clips = [
    clip('idle_rifle', 'idle', null, [still({ t: [0, 0, 40] }, { q: base })]),
    clip('idle_crouch_rifle', 'idleCrouch', null, [still({ t: [0, 0, 20] }, { q: base })]),
    ...DIRECTIONS.map((direction, index) => clip(`run_${direction}_rifle`, 'run', direction,
      [still({ t: [index, 0, 40] }), still({ t: [index, 0, 40] })])),
  ];
  const zero = (changes: Transform[]): Transform[] => changes.map(({ t = [0, 0, 0], q = IDENTITY, s = 0 }) => ({ t, q, s }));
  const delta = {
    name: 'test',
    stand: pose([zero([{}, { t: [0, 0, 1] }, { q: about([1, 0, 0], 0.4) }, {}])]),
    crouch: pose([zero([{}, { t: [0, 0, 3] }, { q: about([0, 1, 0], 0.3) }, {}])]),
  };
  return {
    skeleton: { bones, parents: [-1, 0, 1, 2], bind: pose([still({ t: [0, 0, 40] })]) },
    clips,
    actionClips: [],
    deltas: new Map([['test', delta]]),
    weapons: new Map([[7, { item: 7, name: 'weapon_ak47', poseClass: 'rifle', delta: 'test', fire: null, reload: null, model: 'x' }],
      [9, { item: 9, name: 'weapon_awp', poseClass: 'rifle', delta: null, fire: null, reload: null, model: 'y' }]]),
  };
}

function weaponActionKit(): PlayerKit {
  const kit = syntheticKit();
  const fire = [0, -4, 0].map((x) => [
    { s: 0 }, { t: [50, 0, 0], s: 0 }, { t: [x, 0, 0], q: about([0, 1, 0], x / 4), s: 0 }, { t: [x, 0, 0], s: 0 },
  ] satisfies Transform[]);
  const reload = (x: number) => pose([0, 1, 2].map(() => [
    {}, { t: [50, 0, 0] }, { t: [x, 0, 10] }, { t: [x, -3, 12] },
  ]));
  return {
    ...kit,
    actionClips: [
      { name: 'fire', frames: 3, duration: 0.5, fps: 4, additive: true, pose: pose(fire) },
      { name: 'reload', frames: 3, duration: 0.5, fps: 4, additive: false, pose: reload(10) },
      { name: 'reloadCrouch', frames: 3, duration: 0.5, fps: 4, additive: false, pose: reload(30) },
    ],
    weapons: new Map(kit.weapons).set(9, { ...kit.weapons.get(9)!, fire: 'fire', reload: { stand: 'reload', crouch: 'reloadCrouch' } }),
  };
}

const input = (changes: Partial<PoseInput> = {}): PoseInput => ({ item: 9, duck: 0, yaw: 0, motion: { vx: 0, vy: 0, cycles: 0 }, ...changes });

function posed(rig: PoseRig, value: PoseInput): PoseBuffers {
  const buffers = new PoseBuffers(rig);
  posePlayer(buffers, value);
  return buffers;
}

describe('player pose', () => {
  const rig = createPoseRig(syntheticKit());

  it('blends standing and crouched idles by duck, exactly at either end', () => {
    expect(posed(rig, input()).t[1 * 3 + 2]).toBeCloseTo(40, 6);
    expect(posed(rig, input({ duck: 1 })).t[1 * 3 + 2]).toBeCloseTo(20, 6);
    expect(posed(rig, input({ duck: 0.25 })).t[1 * 3 + 2]).toBeCloseTo(35, 6);
  });

  it('picks the gait direction relative to where the player faces: Source +Y is left', () => {
    const pelvisX = (yaw: number, vx: number, vy: number) => posed(rig, input({ yaw, motion: { vx, vy, cycles: 0 } })).t[3]!;
    expect(pelvisX(0, 250, 0)).toBeCloseTo(0, 5); // n
    expect(pelvisX(0, 0, -250)).toBeCloseTo(2, 5); // e: to the right
    expect(pelvisX(0, 0, 250)).toBeCloseTo(6, 5); // w
    expect(pelvisX(90, 250, 0)).toBeCloseTo(2, 5); // facing +Y, moving +X is to the right
    expect(pelvisX(0, -250, 0)).toBeCloseTo(4, 5); // s
    // Half way between n and ne.
    expect(pelvisX(0, 250 * Math.cos(Math.PI / 8), -250 * Math.sin(Math.PI / 8))).toBeCloseTo(0.5, 5);
  });

  it('adds a weapon delta after the class pose, on every bone while standing and only on the upper body while moving', () => {
    const base = about([0, 0, 1], 0.7);
    const expected = multiply(base, about([1, 0, 0], 0.4));
    const standing = posed(rig, input({ item: 7 }));
    expected.forEach((value, index) => expect(standing.q[8 + index]).toBeCloseTo(value, 6));
    expect(standing.t[5]).toBeCloseTo(41, 6);
    // Crouched: the crouch delta over the crouched idle.
    const crouched = posed(rig, input({ item: 7, duck: 1 }));
    multiply(base, about([0, 1, 0], 0.3)).forEach((value, index) => expect(crouched.q[8 + index]).toBeCloseTo(value, 6));
    expect(crouched.t[5]).toBeCloseTo(23, 6);
    const moving = posed(rig, input({ item: 7, motion: { vx: 250, vy: 0, cycles: 0 } }));
    // The pelvis is below spine_0 and keeps the gait; the spine still turns.
    expect(moving.t[5]).toBeCloseTo(40, 6);
    expect(Math.abs(moving.q[8]!)).toBeGreaterThan(0.1);
  });

  it('aims the spine and held gun up and down without moving the planted pelvis', () => {
    const down = posed(rig, input({ aimPitch: 60 }));
    const level = posed(rig, input());
    const up = posed(rig, input({ aimPitch: -60 }));
    expect([...down.wt.subarray(3, 6)]).toEqual([...level.wt.subarray(3, 6)]);
    expect(down.wt[11]).toBeLessThan(level.wt[11]!);
    expect(up.wt[11]).toBeGreaterThan(level.wt[11]!);
  });

  it('places matched model bones in the animation pose and keeps the others at bind relative to their parent', () => {
    const turn = about([0, 1, 0], 0.5);
    const model = {
      skeleton: {
        bones: ['PELVIS', 'twist', 'twist_child'],
        parents: [-1, 0, 1],
        bind: pose([[{ t: [0, 0, 40] }, { t: [0, 2, 3], q: turn, s: 2 }, { t: [1, 0, 0] }]]),
      },
      inverseBinds: new Float32Array(48).fill(0).map((_, index) => (index % 16) % 5 === 0 ? 1 : 0),
    } as unknown as SkinnedModel;
    const buffers = posed(rig, input({ duck: 1 }));
    const out = new Float32Array(48);
    skinMatrices(buffers, poseTarget(rig, model), out);
    // Matched case-insensitively: the crouched pelvis.
    expect([...out.subarray(12, 15)]).toEqual([0, 0, 20]);
    // The twist bone hangs off the crouched pelvis at its bind offset.
    expect([...out.subarray(16 + 12, 16 + 15)].map((value) => Number(value.toFixed(5)))).toEqual([0, 2, 23]);
    // Its child: one unit along the twist's turned and doubled x axis.
    const child = [...out.subarray(32 + 12, 32 + 15)];
    expect(child[0]).toBeCloseTo(2 * Math.cos(0.5), 5);
    expect(child[1]).toBeCloseTo(2, 5);
    expect(child[2]).toBeCloseTo(23 - 2 * Math.sin(0.5), 5);
  });

  it('places a weapon at world(wpn) x attach', () => {
    const buffers = posed(rig, input());
    // Attach moves the weapon root 2 units down its own z before the bone's transform.
    const attach = [1, 0, 0, 0, 0, 1, 0, 0, 0, 0, 1, 0, 0, 0, -2, 1];
    const out = new Float32Array(16);
    expect(weaponMatrix(buffers, attach, out)).toBe(true);
    // wpn at pelvis 40 + spine 10 + 12, x 5, y -3; the spine is turned 0.7 about z.
    const x = 5 * Math.cos(0.7) + 3 * Math.sin(0.7);
    const y = 5 * Math.sin(0.7) - 3 * Math.cos(0.7);
    expect(out[12]).toBeCloseTo(x, 4);
    expect(out[13]).toBeCloseTo(y, 4);
    expect(out[14]).toBeCloseTo(60, 4);
  });
});

/* ── over replay frames ─────────────────────────────────────────────────── */

const TICK_RATE = 64;

function player(id: string, position: Point, changes: Partial<ReplayPlayerRecord> = {}): ReplayPlayerRecord {
  return { id, name: id, team: 'A', position: [...position], yaw: 0, pitch: 0, health: 100, armor: 100, alive: true, weapon: 'ak47', input: null,
    side: 'T', character: null, duck: 0, weapon_item: 7, weapon_paint: null, ...changes };
}

/** A runner along +X at `speed` units per second and a crouching stander, a frame every 16 ticks. */
function replay(speed: number, seconds: number): ReplayFrameRecord[] {
  return Array.from({ length: Math.round((seconds * TICK_RATE) / 16) + 1 }, (_, index) => {
    const tick = index * 16;
    return { tick, projectiles: [], bomb: null, players: [
      player('runner', [(speed * tick) / TICK_RATE, 0, 0]),
      player('crouch', [300, 300, 0], { duck: Math.min(1, index / 8), yaw: 30 }),
    ] };
  });
}

describe('third-person weapon poses', () => {
  const rig = createPoseRig(weaponActionKit());

  function actionFrame(tick: number, reloading: boolean, shot?: number, item = 9): ReplayFrameRecord {
    return {
      tick, projectiles: [], bomb: null,
      players: [player('p', [tick, 0, 0], { weapon_item: item, motion: replayMotion({ reloading }) })],
      weapon_fires: shot === undefined ? [] : [{ player_id: 'p', tick: shot, weapon_item: item, silenced: false, weapon_entity: null }],
    };
  }

  it('starts and retriggers at the exact shot tick between retained snapshots and expires on a weapon switch', () => {
    const frames = [actionFrame(100, false), actionFrame(108, false, 106), actionFrame(116, false, 114),
      actionFrame(124, false, undefined, 7), actionFrame(132, false)];
    const motion = playerMotion(rig, frames, TICK_RATE);
    const at = (tick: number, item = 9) => weaponMotionAt(rig, motion, 'p', tick, TICK_RATE, item);
    expect(at(105.9)).toBeNull();
    expect(at(106)).toEqual({ kind: 'fire', age: 0 });
    expect(at(113.5)).toEqual({ kind: 'fire', age: 7.5 / TICK_RATE });
    expect(at(114)).toEqual({ kind: 'fire', age: 0 });
    expect(weaponMotionAt(rig, motion, 'other', 114, TICK_RATE, 9)).toBeNull();
    expect(at(124, 7)).toBeNull();
    expect(at(132)).toBeNull();
    const noSwitch = playerMotion(rig, [...frames.slice(0, 3), actionFrame(150, false)], TICK_RATE);
    expect(weaponMotionAt(rig, noSwitch, 'p', 147, TICK_RATE, 9)).toBeNull();
  });

  it('uses observed reload onset and duration, including cancellation by an exact shot', () => {
    const frames = [actionFrame(100, false, 100), actionFrame(108, true), actionFrame(116, true), actionFrame(124, false)];
    const remaining = playerMotion(rig, frames, TICK_RATE);
    const at = (tick: number, motion = remaining) => weaponMotionAt(rig, motion, 'p', tick, TICK_RATE, 9);
    expect(at(107.5)).toMatchObject({ kind: 'fire' });
    expect(at(108)).toEqual({ kind: 'reload', age: 0, remaining: 16 / TICK_RATE });
    expect(at(120)).toEqual({ kind: 'reload', age: 12 / TICK_RATE, remaining: 4 / TICK_RATE });
    expect(at(124)).toBeNull();
    const interrupted = playerMotion(rig, [frames[0]!, frames[1]!, actionFrame(116, true, 113), frames[3]!], TICK_RATE);
    expect(at(112.5, interrupted)).toEqual({ kind: 'reload', age: 4.5 / TICK_RATE, remaining: 0.5 / TICK_RATE });
    expect(at(113, interrupted)).toEqual({ kind: 'fire', age: 0 });
    expect(at(124, interrupted)).toEqual({ kind: 'fire', age: 11 / TICK_RATE });
  });

  it('leaves the firearm idle when both buttons are held without recorded actions', () => {
    const held = { forward: false, left: false, backward: false, right: false, jump: false, crouch: false, walk: false,
      reload: true, fire: true, secondary_fire: false };
    const frames = [100, 108].map((tick) => ({ ...actionFrame(tick, false), players: [player('p', [tick, 0, 0], { weapon_item: 9, input: held })] }));
    const motion = playerMotion(rig, frames, TICK_RATE);
    expect(weaponMotionAt(rig, motion, 'p', 108, TICK_RATE, 9)).toBeNull();
  });

  it('layers native additive fire and the held-weapon transform over moving legs, independently of seek order', () => {
    const base = input({ motion: { vx: 0, vy: 250, cycles: 0.37 } });
    const buffers = posed(rig, base);
    const idle = [...buffers.t];
    const idleRotation: Quaternion = [buffers.q[8]!, buffers.q[9]!, buffers.q[10]!, buffers.q[11]!];
    const transforms = new Float32Array(16);
    const bind = [1, 0, 0, 0, 0, 1, 0, 0, 0, 0, 1, 0, 0, 0, 0, 1];
    weaponMatrix(buffers, bind, transforms);
    const heldBase = [...transforms];
    const firing = { ...base, weaponAction: { kind: 'fire', age: 0.25 } } satisfies PoseInput;
    posePlayer(buffers, firing);
    expect([...buffers.t.slice(0, 6)]).toEqual(idle.slice(0, 6));
    expect(buffers.t[6]).toBeCloseTo(idle[6]! - 4);
    multiply(idleRotation, about([0, 1, 0], -1)).forEach((value, index) => expect(buffers.q[8 + index]).toBeCloseTo(value));
    weaponMatrix(buffers, bind, transforms);
    expect([...transforms]).not.toEqual(heldBase);
    const fired = [...buffers.wt, ...buffers.wq, ...transforms];
    posePlayer(buffers, { ...firing, weaponAction: { kind: 'fire', age: 0.6 } });
    expect([...buffers.t]).toEqual(idle);
    posePlayer(buffers, firing);
    weaponMatrix(buffers, bind, transforms);
    expect([...buffers.wt, ...buffers.wq, ...transforms]).toEqual(fired);
  });

  it('blends crouched and standing reloads, leaving the gait and higher-priority actions intact', () => {
    const base = input({ duck: 0.25, motion: { vx: 250, vy: 0, cycles: 0.4 } });
    const gait = posed(rig, base);
    const reloading = { ...base, weaponAction: { kind: 'reload', age: 0.25, remaining: 0.25 } } satisfies PoseInput;
    const overlay = posed(rig, reloading);
    expect([...overlay.t.slice(0, 6)]).toEqual([...gait.t.slice(0, 6)]);
    expect(overlay.t[6]).toBeCloseTo(15);
    expect(overlay.t[9]).toBeCloseTo(15);
    const cancelling = posed(rig, { ...reloading, weaponAction: { kind: 'reload', age: 0.25, remaining: 0.125 } });
    expect(cancelling.t[6]).toBeCloseTo((15 + gait.t[6]!) / 2);
    const death = { kind: 'death', age: 0.25 } as const;
    expect(posed(rig, { ...reloading, action: death }).wt).toEqual(posed(rig, { ...base, action: death }).wt);
  });
});

describe('player motion on the mock kit', () => {
  const kit = readPlayerKit(mockPlayerKit());
  const rig = createPoseRig(kit);
  const agent = readSkinnedModel(mockAgentModel(5036), 'agent');
  const weapon = readSkinnedModel(mockWeaponModel(), 'weapon');
  const target = poseTarget(rig, agent);
  const frames = replay(220, 4);
  const motion: PlayerMotion = playerMotion(rig, frames, TICK_RATE);

  function matrices(buffers: PoseBuffers, id: string, tick: number) {
    const self = frames[Math.floor(tick / 16)]!.players.find((entry) => entry.id === id)!;
    posePlayer(buffers, { item: self.weapon_item, duck: self.duck, yaw: self.yaw, motion: motionAt(motion, frames, id, tick) });
    const skin = new Float32Array(agent.skeleton.bones.length * 16);
    skinMatrices(buffers, target, skin);
    const held = new Float32Array(16);
    weaponMatrix(buffers, weapon.attach!, held);
    return [...skin, ...held];
  }

  it('gives the same matrices for a tick however it was reached', () => {
    const buffers = new PoseBuffers(rig);
    const first = matrices(buffers, 'runner', 101.5);
    const crouchFirst = matrices(buffers, 'crouch', 40);
    for (const tick of [3, 200, 17.25, 101, 0]) { matrices(buffers, 'runner', tick); matrices(buffers, 'crouch', tick); }
    expect(matrices(buffers, 'runner', 101.5)).toEqual(first);
    expect(matrices(new PoseBuffers(rig), 'crouch', 40)).toEqual(crouchFirst);
    expect(first.every(Number.isFinite)).toBe(true);
  });

  it('keeps a planted foot close to the ground under a runner', () => {
    const buffers = new PoseBuffers(rig);
    const foot = rig.index.get('ball_l')!;
    const samples: { world: number; body: number; z: number }[] = [];
    for (let tick = 64; tick < 192; tick += 1) {
      posePlayer(buffers, { item: 7, duck: 0, yaw: 0, motion: motionAt(motion, frames, 'runner', tick) });
      const body = buffers.wt[foot * 3]!;
      samples.push({ world: (220 * tick) / TICK_RATE + body, body, z: buffers.wt[foot * 3 + 2]! });
    }
    const lowest = Math.min(...samples.map(({ z }) => z));
    // On the ground and swept backwards under the body: the stance, not the swing passing through.
    const planted: number[] = [];
    for (let index = 1; index < samples.length; index += 1) {
      const [before, now] = [samples[index - 1]!, samples[index]!];
      if (now.z < lowest + 1 && now.body < before.body) planted.push(Math.abs(now.world - before.world) * TICK_RATE);
    }
    expect(planted.length).toBeGreaterThan(4);
    const mean = planted.reduce((sum, value) => sum + value, 0) / planted.length;
    // The ground moves at 220 units per second under the body; a foot played at the wrong rate slides at a good part of it.
    expect(mean).toBeLessThan(220 * 0.2);
  });

  it('starts a stationary turn after the view gets ahead, then catches up at a deterministic rate', () => {
    const turning: ReplayFrameRecord[] = [0, 8, 16, 24, 32].map((tick, index) => ({
      tick, projectiles: [], bomb: null, players: [player('p', [0, 0, 0], { yaw: index === 0 ? 0 : 60 })],
    }));
    const table = playerMotion(rig, turning, TICK_RATE);
    const sample = (tick: number) => figureMotionAt(table, turning, 'p', tick, TICK_RATE, 60);
    expect(sample(8)).toMatchObject({ bodyYaw: 27.5, action: { kind: 'turnLeft', age: 0 } });
    expect(sample(12).bodyYaw).toBeCloseTo(41.25);
    expect(sample(32)).toMatchObject({ bodyYaw: 60, action: null });
  });

  it('uses recorded motion, and keeps the corpse anchored when later dead frames go out of world', () => {
    const replayFrames: ReplayFrameRecord[] = Array.from({ length: 6 }, (_, index) => ({
      tick: index * 8, projectiles: [], bomb: null,
      players: [player('p', index < 4 ? [100, 20, index === 0 ? 15 : 10] : [0, 0, -2000], {
        alive: index < 3, motion: replayMotion({ airborne: index === 0, defusing: index === 1, flash_remaining: index === 2 ? 1 : 0 }),
      })],
    }));
    const table = playerMotion(rig, replayFrames, TICK_RATE);
    const sample = (tick: number) => figureMotionAt(table, replayFrames, 'p', tick, TICK_RATE, 0);
    expect([0, 8, 16, 24].map((tick) => sample(tick).action?.kind)).toEqual(['jump', 'defuse', 'flashed', 'death']);
    expect(sample(40)).toEqual({ bodyYaw: 0, action: { kind: 'death', age: 0.25 }, corpsePosition: [100, 20, 10] });
    const dead = posed(rig, input({ action: sample(40).action }));
    const alive = posed(rig, input());
    expect(dead.wt[5]).toBeLessThan(alive.wt[5]!);
  });

  it('counts gait cycles along the path and nothing across a teleport or a death', () => {
    const jumpy: ReplayFrameRecord[] = [0, 16, 32, 48].map((tick, index) => ({ tick, projectiles: [], bomb: null, players: [
      player('p', [index < 2 ? index * 50 : 2_000 + index * 50, 0, 0], { alive: index !== 3 }),
    ] }));
    const track = playerMotion(rig, jumpy, TICK_RATE).get('p')!;
    expect(track.cycles[1]).toBeGreaterThan(0);
    expect(track.cycles[2]).toBe(track.cycles[1]);
    expect(track.cycles[3]).toBe(track.cycles[2]);
    expect(motionAt(playerMotion(rig, jumpy, TICK_RATE), jumpy, 'p', 40)).toEqual({ vx: 0, vy: 0, cycles: track.cycles[2] });
  });

  it('uses the active weapon class for each moving segment, including switches while stationary', () => {
    const kit = syntheticKit();
    const pistolClips = kit.clips.map((clip): PlayerClip => ({ ...clip, poseClass: 'pistol', speed: clip.speed === null ? null : 100 }));
    const knifeClips = kit.clips.map((clip): PlayerClip => ({ ...clip, poseClass: 'knife', speed: clip.speed === null ? null : 50 }));
    const rifle = kit.weapons.get(7)!;
    const switched = createPoseRig({
      ...kit,
      clips: [...kit.clips, ...pistolClips, ...knifeClips],
      weapons: new Map([...kit.weapons, [2, { ...rifle, item: 2, poseClass: 'pistol' }]]),
    });
    const samples: [Point, number | null][] = [
      [[0, 0, 0], 7],
      [[100, 0, 0], 2],
      [[100, 0, 20], null],
      [[200, 0, 20], 9999],
      [[300, 0, 20], 2],
      [[400, 0, 20], 2],
    ];
    const replayFrames = samples.map(([position, weapon_item], index): ReplayFrameRecord => ({
      tick: index * 16, projectiles: [], bomb: null, players: [player('p', position, { weapon_item })],
    }));
    const track = playerMotion(switched, replayFrames, TICK_RATE).get('p')!;
    expect([...track.cycles]).toEqual([0, 0.5, 0.5, 2.5, 4.5, 5.5]);
    expect([...track.moving]).toEqual([1, 1, 1, 1, 1, 0]);
  });

  it('keeps interpolation at the teleport radius and rejects diagonally distant samples', () => {
    const positions: Point[] = [[0, 0, 0], [256, 256, 256], [768, 256, 256], [1068, 556, 556]];
    const replayFrames = positions.map((position, index): ReplayFrameRecord => ({
      tick: index * 16, projectiles: [], bomb: null, players: [player('p', position)],
    }));
    const track = playerMotion(rig, replayFrames, TICK_RATE).get('p')!;
    expect([...track.moving]).toEqual([1, 1, 0, 0]);
    expect(track.cycles[2]).toBeGreaterThan(track.cycles[1]!);
    expect(track.cycles[3]).toBe(track.cycles[2]);
  });
});

it('poses the two pistols independently and moves a holstered weapon in and out with the active item', () => {
  const figures = new PlayerFigures(() => true);
  figures.setModels({
    kit: readPlayerKit(mockPlayerKit()),
    agents: new Map([[5036, readSkinnedModel(mockAgentModel(5036), 'agent')]]),
    weapons: new Map([
      ['2', readSkinnedModel(mockWeaponModel(2), 'weapon')],
      ['7', readSkinnedModel(mockWeaponModel(), 'weapon')],
    ]),
  });
  const figure = figures.createFigure();
  const withInventory = (active: number) => player('p', [0, 0, 0], { weapon_item: active,
    inventory: { weapons: [2, 7].map((item) => ({ item, active: item === active, attributes: [], name: null })),
      glove: null, mesh_group_mask: null } });
  const frames: ReplayFrameRecord[] = [2, 7].map((item, index) =>
    ({ tick: index * 8, projectiles: [], bomb: null, players: [withInventory(item)] }));
  figures.update(figure, frames[0]!.players[0]!, frames, TICK_RATE, 0);
  const dual = figure.weapon!.mesh as SkinnedMesh;
  expect(dual).toBeInstanceOf(SkinnedMesh);
  const [, left, right] = dual.skeleton.bones;
  expect(left!.matrixWorld.elements[13]).toBeGreaterThan(right!.matrixWorld.elements[13]!);
  expect(dual.frustumCulled).toBe(true);
  const posedVertex = new Vector3();
  for (let vertex = 0; vertex < dual.geometry.getAttribute('position').count; vertex += 1) {
    expect(dual.boundingSphere!.containsPoint(dual.getVertexPosition(vertex, posedVertex))).toBe(true);
  }
  expect(figure.mounted.has('primary')).toBe(true);
  figures.update(figure, frames[1]!.players[0]!, frames, TICK_RATE, 8);
  expect(figure.mounted.has('primary')).toBe(false);
  expect(figure.mounted.has('pistol')).toBe(true);
  expect(figure.weapon!.mesh).not.toBeInstanceOf(SkinnedMesh);
  figures.dispose();
});

it('puts recorded count and text on the mounted display materials and updates the count independently', () => {
  const figures = new PlayerFigures(() => true);
  const makeItem = (kills: number) => ({ item: 7, active: true, attributes: [[80, kills] as [number, number]], name: 'REPLAY' });
  const item = makeItem(413);
  const weapon = readSkinnedModel(mockWeaponModel(), 'weapon');
  const surface = weapon.materials[0]!;
  const decorated = { ...weapon, materials: [
    { ...surface, metal: 'none' as const, label: 'statTrak' as const },
    { ...surface, metal: 'none' as const, label: 'nameTag' as const },
  ] };
  figures.setModels({
    kit: readPlayerKit(mockPlayerKit()),
    agents: new Map([[5036, readSkinnedModel(mockAgentModel(5036), 'agent')]]),
    weapons: new Map([[inventoryWeaponKey(item), decorated]]),
  });
  const paintText = vi.fn();
  const canvas = { getContext: () => ({ fillText: paintText }) };
  vi.stubGlobal('document', { createElement: () => canvas });
  try {
    const figure = figures.createFigure();
    const frames = [413, 492].map((kills, index): ReplayFrameRecord => ({ tick: index * 8, bomb: null, projectiles: [],
      players: [player('painted', [0, 0, 0], { inventory: { weapons: [makeItem(kills)], glove: null, mesh_group_mask: null } })],
    }));
    figures.update(figure, frames[0]!.players[0]!, frames, TICK_RATE, 0);
    const display = figure.weapon!.mesh.material as MeshBasicMaterial[];
    const uniforms = (slot: number) => {
      const shader = { ...ShaderLib.basic, uniforms: {} } as WebGLProgramParametersWithUniforms;
      display[slot]!.onBeforeCompile(shader, null as unknown as WebGLRenderer);
      return shader;
    };
    const counter = uniforms(0);
    const plaque = uniforms(1);
    expect(display[0]!.defines?.['PLAYER_STAT_TRAK']).toBe('');
    expect(display[1]!.defines?.['PLAYER_NAME_TAG']).toBe('');
    expect(counter.uniforms['statTrakCount']!.value).toBe(413);
    expect(counter.fragmentShader).toContain('diffuseColor *= texture2D(map, digitUV)');
    expect(plaque.uniforms['hasNameTagText']!.value).toBe(true);
    expect(plaque.uniforms['nameTagText']!.value.image).toBe(canvas);
    expect(paintText).toHaveBeenCalledWith('REPLAY', 256, 43, 448);
    figures.update(figure, frames[1]!.players[0]!, frames, TICK_RATE, 8);
    expect(counter.uniforms['statTrakCount']!.value).toBe(492);
    expect(paintText).toHaveBeenCalledTimes(1);
  } finally {
    figures.dispose();
    vi.unstubAllGlobals();
  }
});
