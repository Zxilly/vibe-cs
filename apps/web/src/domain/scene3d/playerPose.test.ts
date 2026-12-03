import { Box3, Group, MeshBasicMaterial, ShaderLib, SkinnedMesh, Vector3, type WebGLProgramParametersWithUniforms, type WebGLRenderer } from 'three';
import { describe, expect, it, vi } from 'vitest';

import {
  readPlayerKit, readSkinnedModel, type NativePlayerKit, type PlayerClip, type PlayerDirection, type PlayerPose, type SkinnedModel,
} from '../../data/playerAssetBinary';
import { mockAgentModel, mockPlayerKit, mockWeaponModel } from '../../dev/mockPlayerAssets';
import type { ReplayFrameRecord, ReplayPlayerRecord } from '../../shared/desktop/dto';
import { replayMotion } from '../../test/fixtures/matchAnalysis';
import { PlayerFigures } from './playerFigures';
import { inventoryWeaponKey } from './playerLooks';
import {
  ClipSkeletonPose, createPoseRig, figureMotionAt, motionAt, playerMotion, PoseBuffers, posePlayer, poseTarget, prepareCorpsePose, skinMatrices, weaponMatrix, weaponMotionAt, type PlayerMotion, type PoseInput,
  type PlayerReplayEvents, type PoseRig,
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
function syntheticKit(): NativePlayerKit {
  const bones = ['root_motion', 'pelvis', 'spine_0', 'wpn'];
  const still = (pelvis: Transform, spine: Transform = {}): Transform[] => [{}, pelvis, { t: [0, 0, 10], ...spine }, { t: [5, -3, 12] }];
  const base = about([0, 0, 1], 0.7);
  const clip = (name: string, motion: PlayerClip['motion'], direction: PlayerDirection | null, frames: Transform[][]): NativePlayerKit['clips'][number] => ({
    name, poseClass: 'rifle', motion, direction, duration: direction === null ? 0 : 1, fps: direction === null ? 0 : frames.length - 1,
    speed: direction === null ? null : 200, pose: pose(frames), secondary: [], events: [],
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
  const skeleton = { id: 0, path: 'animation/skeletons/characters/worldmodel.vnmskel',
    bones, parents: [-1, 0, 1, 2], bind: pose([still({ t: [0, 0, 40] })]), secondaryMounts: new Map<number, number>() };
  const viewmodelSkeleton = { ...skeleton, id: 1, path: 'animation/skeletons/characters/viewmodel.vnmskel' };
  const bindings = { worldActions: new Map<string, string>(), viewmodelActions: new Map<string, string>() };
  return {
    skeleton, viewmodelSkeleton, skeletons: [skeleton, viewmodelSkeleton],
    clips,
    actionClips: [],
    deltas: new Map([['test', delta]]),
    weapons: new Map([[7, { item: 7, name: 'weapon_ak47', poseClass: 'rifle', delta: 'test', fire: null, reload: null, model: 'x', ...bindings }],
      [9, { item: 9, name: 'weapon_awp', poseClass: 'rifle', delta: null, fire: null, reload: null, model: 'y', ...bindings }]]),
  };
}

function weaponActionKit(): NativePlayerKit {
  const kit = syntheticKit();
  const fire = [0, -4, 0].map((x) => [
    { s: 0 }, { t: [50, 0, 0], s: 0 }, { t: [x, 0, 0], q: about([0, 1, 0], x / 4), s: 0 }, { t: [x, 0, 0], s: 0 },
  ] satisfies Transform[]);
  const reload = (x: number) => pose([0, 1, 2].map(() => [
    {}, { t: [50, 0, 0] }, { t: [x, 0, 10] }, { t: [x, -3, 12] },
  ]));
  const metadata = { skeletonId: 0, secondary: [], events: [] };
  return {
    ...kit,
    actionClips: [
      { ...metadata, name: 'fire', frames: 3, duration: 0.5, fps: 4, additive: true, pose: pose(fire) },
      { ...metadata, name: 'reload', frames: 3, duration: 0.5, fps: 4, additive: false, pose: reload(10) },
      { ...metadata, name: 'reloadCrouch', frames: 3, duration: 0.5, fps: 4, additive: false, pose: reload(30) },
    ],
    weapons: new Map(kit.weapons).set(9, { ...kit.weapons.get(9)!, fire: 'fire', reload: { stand: 'reload', crouch: 'reloadCrouch' } }),
  };
}

const input = (changes: Partial<PoseInput> = {}): PoseInput => ({ item: 9, duck: 0, yaw: 0, motion: { vx: 0, vy: 0, cycles: 0 }, ...changes });

function articulatedKit(): NativePlayerKit {
  const kit = syntheticKit();
  const joints: readonly (readonly [string, number, Point])[] = [
    ['root_motion', -1, [0, 0, 0]], ['pelvis', 0, [0, 0, 43]], ['spine_0', 1, [0, 0, 2]],
    ['spine_2', 2, [0, 0, 8]], ['spine_3', 3, [0, 0, 6]], ['neck_0', 4, [0, 0, 6]], ['head_0', 5, [0, 0, 6]],
    ['clavicle_L', 4, [0, 2, 2]], ['arm_upper_L', 7, [0, 6, 0]], ['arm_lower_L', 8, [9, 1, -7]], ['hand_L', 9, [9, -5, 1]],
    ['clavicle_R', 4, [0, -2, 2]], ['arm_upper_R', 11, [0, -6, 0]], ['arm_lower_R', 12, [8, 0, -9]], ['hand_R', 13, [5, 4, 6]],
    ['leg_upper_L', 1, [0, 4, -4]], ['leg_lower_L', 15, [1, 0, -18]], ['ankle_L', 16, [-2, 0, -16.5]],
    ['leg_upper_R', 1, [0, -4, -4]], ['leg_lower_R', 18, [1, 0, -18]], ['ankle_R', 19, [-2, 0, -16.5]],
    ['wpn', 0, [13, -4, 58]], ['wpnhand_r', 21, [0, 0, 0]],
  ];
  const bind = pose([joints.map(([, , t]) => ({ t }))]);
  const skeleton = { ...kit.skeleton, bones: joints.map(([name]) => name), parents: joints.map(([, parent]) => parent), bind };
  const idle = kit.clips[0]!;
  const flash = pose([joints.map(([, , t], i) => ({ t: i === 21 ? [70, 0, 40] : t }))]);
  const flinch = pose([joints.map((_, i) => ({ t: i === 21 || i === 5 ? [15, 0, 0] : [0, 0, 0], s: 0 }))]);
  return { ...kit, skeleton, skeletons: [skeleton, kit.viewmodelSkeleton],
    weapons: new Map([[7, { ...kit.weapons.get(7)!, delta: null }]]),
    clips: [{ ...idle, pose: bind }, { ...idle, motion: 'idleCrouch', pose: bind },
      { ...idle, motion: 'flashed', duration: 0.3, pose: flash },
      { ...idle, motion: 'death', duration: 0.3, pose: flash }],
    actionClips: [{ name: 'flinch_head', skeletonId: 0, secondary: [], events: [], frames: 1, fps: 1,
      duration: 0.3, additive: true, pose: flinch }],
  };
}

function posed(rig: PoseRig, value: PoseInput): PoseBuffers {
  const buffers = new PoseBuffers(rig);
  posePlayer(buffers, value);
  return buffers;
}

it('keeps an armed grip while flashed and during a directional flinch', () => {
  const rig = createPoseRig(articulatedKit());
  const base = input({ item: 7, aimPitch: 15 });
  const ready = posed(rig, base);
  const flashed = posed(rig, { ...base, action: { kind: 'flashed', age: 0.25 } });
  expect(flashed.wt).toEqual(ready.wt);
  const flinching = posed(rig, { ...base, flinch: { clip: 'flinch_head', age: 0.15 } });
  for (const name of ['hand_l', 'hand_r', 'wpn']) {
    const index = rig.index.get(name)! * 3;
    expect(flinching.wt.slice(index, index + 3)).toEqual(ready.wt.slice(index, index + 3));
  }
  const head = rig.index.get('head_0')! * 3;
  expect(flinching.wt[head]).not.toEqual(ready.wt[head]);
});

it('reconstructs collided worldmodel joints through the actual parent spaces and keeps the launch grip', () => {
  const rig = createPoseRig(articulatedKit());
  const base = input({ item: 7, yaw: 15, aimYaw: 30, aimPitch: 20, ragdollOrigin: [100, -20, -11], deathYaw: 35,
    ragdollVelocity: [5, 18, 0], ragdollImpulse: [24, -100, 8], forceBone: 'head_0' });
  const ready = posed(rig, base);
  const corpse = prepareCorpsePose(rig, base, -11, 'chest');
  const at = (age: number) => posed(rig, { ...base, item: null, corpse, action: { kind: 'death', age } });
  expect(corpse.yaw).toBe(35);
  const early = at(0);
  const weapon = rig.wpn * 3, head = rig.index.get('head_0')! * 3;
  expect(early.wt[weapon]).toBeCloseTo(ready.wt[weapon]!, 4);
  expect(early.wt[head + 2]).toBeCloseTo(ready.wt[head + 2]!, 4);
  const rest = at(1.5);
  expect(rest.wt[head + 2]!).toBeLessThan(12);
  const snapshot = rest.wt.slice();
  const rotations = rest.wq.slice();
  rest.compose();
  for (let i = 0; i < snapshot.length; i++) expect(rest.wt[i]).toBeCloseTo(snapshot[i]!, 7);
  for (let i = 0; i < rotations.length; i++) expect(rest.wq[i]).toBeCloseTo(rotations[i]!, 7);
  expect(at(9).wt).toEqual(snapshot);
  expect(at(1.5).wt).toEqual(snapshot);
});

it('keeps the last live weapon through the release, reuses the death bake on reverse seeks, and rests drops on their side', () => {
  const ground = vi.fn(() => -11);
  const figures = new PlayerFigures(() => true, undefined, { sampleGround: ground });
  const weapon = readSkinnedModel(mockWeaponModel(), 'weapon');
  figures.setModels({ kit: articulatedKit(), agents: new Map([[5036, readSkinnedModel(mockAgentModel(5036), 'agent')]]),
    weapons: new Map([['7', weapon]]) });
  try {
    const figure = figures.createFigure();
    const shooter = player('a', [180, 5, -11]);
    const live = player('p', [0, 0, -11], { weapon_item: 7, character: 5036 });
    const dead = { ...live, alive: false, character: null, weapon_item: null };
    const frames: ReplayFrameRecord[] = [100, 116, 120, 128, 220].map((tick) =>
      ({ tick, bomb: null, projectiles: [], players: [shooter, tick < 120 ? live : dead] }));
    const events: PlayerReplayEvents = { grenadeThrowEvents: [], hurtEvents: [], deathEvents: [{
      tick: 120, victim_player_id: 'p', attacker_player_id: 'a', weapon_item: 7, hitgroup: 1, headshot: true,
      penetrated: 0, noscope: false, throughsmoke: false,
    }] };
    figures.update(figure, dead, frames, TICK_RATE, 120.8, events);
    expect(figure.root.visible).toBe(true);
    expect(figure.weapon?.mesh.visible).toBe(true);
    const grip = figure.weapon!.mesh.matrix.elements.slice();
    const probes = ground.mock.calls.length;
    expect(probes).toBeGreaterThan(0);
    figures.update(figure, dead, frames, TICK_RATE, 220, events);
    expect(figure.weapon).toBeNull();
    figures.update(figure, live, frames, TICK_RATE, 119.99, events);
    figures.update(figure, dead, frames, TICK_RATE, 120.8, events);
    expect(figure.weapon?.mesh.matrix.elements).toEqual(grip);
    expect(ground).toHaveBeenCalledTimes(probes);
    const prop = figures.prop(7, 'base')!;
    expect(prop.children[0]!.children[0]!.rotation.x).toBe(Math.PI / 2);
    expect(new Box3().setFromObject(prop).min.y).toBeCloseTo(0);
  } finally {
    figures.dispose();
  }
});

describe('player pose', () => {
  const rig = createPoseRig(syntheticKit());

  it('blends standing and crouched idles by duck, exactly at either end', () => {
    expect(posed(rig, input()).t[1 * 3 + 2]).toBeCloseTo(40, 6);
    expect(posed(rig, input({ duck: 1 })).t[1 * 3 + 2]).toBeCloseTo(20, 6);
    expect(posed(rig, input({ duck: 0.25 })).t[1 * 3 + 2]).toBeCloseTo(36.875, 6);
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
    expect(overlay.t[6]).toBeCloseTo(13.125);
    expect(overlay.t[9]).toBeCloseTo(13.125);
    const cancelling = posed(rig, { ...reloading, weaponAction: { kind: 'reload', age: 0.25, remaining: 0.125 } });
    expect(cancelling.t[6]).toBeCloseTo((13.125 + gait.t[6]!) / 2);
    const death = { kind: 'death', age: 0.25 } as const;
    expect(posed(rig, { ...reloading, action: death }).wt).toEqual(posed(rig, { ...base, action: death }).wt);
  });
});

it('animates a held weapon joint and its muzzle attachment from the same world shot on reverse seeks', () => {
  const kit = readPlayerKit(mockPlayerKit());
  const weapon = readSkinnedModel(mockWeaponModel(), 'weapon');
  const secondary = kit.actionClips[0]!.secondary[0]!;
  const model = { ...weapon, attachments: new Map(weapon.attachments) };
  const muzzle = model.attachments.get('muzzle_flash')!;
  model.attachments.set('muzzle_flash', { ...muzzle, boneIndex: 1 });
  const worldZero = kit.skeleton.bones.map(() => ({ s: 0 }));
  const fire = {
    name: 'mock_world_fire', skeletonId: 0, frames: 2, duration: 0.5, fps: 2, events: [], additive: true,
    pose: pose([worldZero, worldZero]),
    secondary: [{ ...secondary, frames: 2, duration: 0.25, fps: 4,
      pose: pose([[{}, { t: [2, 0, -3] }], [{}, { t: [8, 0, -3] }]]) }],
  };
  const figures = new PlayerFigures(() => true);
  figures.setModels({ kit: { ...kit, actionClips: [...kit.actionClips, fire],
    weapons: new Map(kit.weapons).set(7, { ...kit.weapons.get(7)!, fire: fire.name }) },
  agents: new Map([[5036, readSkinnedModel(mockAgentModel(5036), 'agent')]]), weapons: new Map([['7', model]]) });
  const figure = figures.createFigure();
  const actor = new Group();
  actor.position.set(100, 20, -30);
  actor.add(figure.root);
  const subject = player('p', [100, 30, 20]);
  const frames: ReplayFrameRecord[] = [100, 112, 150].map((tick) => ({
    tick, players: [subject], projectiles: [], bomb: null, weapon_fires: tick !== 112 ? [] :
      [{ tick: 104, player_id: subject.id, weapon_item: 7, silenced: false, weapon_entity: null }],
  }));
  const at = (tick: number) => {
    figures.update(figure, subject, frames, TICK_RATE, tick);
    return figures.getActorWeaponAttachments('p')!.muzzleFlash!.clone();
  };
  const rest = at(103);
  expect(rest.elements[12]).toBeGreaterThan(100);
  const half = at(120);
  const mesh = figure.weapon!.mesh as SkinnedMesh;
  expect(mesh.skeleton.bones[1]!.matrixWorld.elements[12]).toBeCloseTo(3);
  expect(new Vector3().setFromMatrixPosition(half).distanceTo(new Vector3().setFromMatrixPosition(rest))).toBeCloseTo(3);
  expect(at(150).elements).toEqual(rest.elements);
  expect(at(120).elements).toEqual(half.elements);
  actor.visible = false;
  expect(figures.getActorWeaponAttachments('p')).toBeNull();
  figures.dispose();
});

it('applies the VMDL root mount offset once even when the native weapon rig binds at the origin', () => {
  const kit = readPlayerKit(mockPlayerKit());
  const weapon = readSkinnedModel(mockWeaponModel(), 'weapon');
  const inverseBinds = weapon.inverseBinds.slice();
  inverseBinds[12] = -5;
  inverseBinds[28] = -7;
  const model = { ...weapon, inverseBinds, skeleton: { ...weapon.skeleton, bind: pose([[{ t: [5, 0, 0] }, { t: [2, 0, -3] }]]) } };
  const secondary = new ClipSkeletonPose(kit.skeletons[2]!);
  const target = poseTarget(secondary.rig, model);
  const skin = new Float32Array(32);
  secondary.sample(null, 0);
  skinMatrices(secondary, target, skin);
  expect(skin[12]).toBe(0);
  expect(skin[28]).toBe(0);
  expect(target.wt[0]).toBe(5);
  expect(target.wt[3]).toBe(7);
});

it('uses replay Z travel on ladders and starts the landing phase at the grounded edge', () => {
  const rig = createPoseRig(readPlayerKit(mockPlayerKit()));
  const frames = [
    [0, 0, false, false], [8, 18, false, true], [16, 34, false, true], [24, 18, false, true],
    [32, 24, true, false], [40, 42, true, false], [48, 0, false, false],
  ].map(([tick, z, airborne, on_ladder]): ReplayFrameRecord => ({
    tick: Number(tick), projectiles: [], bomb: null,
    players: [player('p', [0, 0, Number(z)], { motion: replayMotion({ airborne: Boolean(airborne), on_ladder: Boolean(on_ladder) }) })],
  }));
  const motion = playerMotion(rig, frames, TICK_RATE);
  const at = (tick: number) => figureMotionAt(motion, frames, 'p', tick, TICK_RATE, 0).action;
  expect(at(12)).toMatchObject({ kind: 'ladder', speed: 128, phase: 0.125 });
  expect(at(20)).toMatchObject({ kind: 'ladder', speed: -128, phase: 0.125 });
  expect(at(32)).toMatchObject({ kind: 'jump', age: 0 });
  expect(at(48)).toMatchObject({ kind: 'land', age: 0 });
  expect(at(12)).toMatchObject({ kind: 'ladder', speed: 128, phase: 0.125 });
});

it('deploys a replacement weapon of the same item and selects the crouched grenade release', () => {
  const kit = readPlayerKit(mockPlayerKit());
  const branches = ['draw', 'pullpin', 'crouch_throw_near'];
  const actions = branches.map((name) => ({ name, additive: false, skeletonId: 0, frames: 1, duration: 0.5, fps: 0,
    pose: kit.skeleton.bind, secondary: [], events: [] }));
  const bind = new Map(branches.map((key) => [key, key]));
  const weapons = new Map(kit.weapons);
  for (const item of [7, 45]) weapons.set(item, { ...weapons.get(item)!, worldActions: bind });
  const rig = createPoseRig({ ...kit, weapons, actionClips: [...kit.actionClips, ...actions] });
  const frames = [100, 108, 132, 140, 155].map((tick, index): ReplayFrameRecord => ({
    tick, projectiles: [], bomb: null, players: [
      player('p', [0, 0, 0], { weapon_item: index < 2 ? 7 : 45, duck: 1, motion: replayMotion({
        active_weapon_entity: Math.min(index, 2) + 10, pin_pulled: index === 3, throw_strength: index < 3 ? null : 0.25,
      }) }),
    ],
  }));
  const motion = playerMotion(rig, frames, TICK_RATE, {
    hurtEvents: [], deathEvents: [], grenadeThrowEvents: [{ tick: 149, player_id: 'p', kind: 'smoke', strength: 0.25 }],
  });
  const at = (tick: number, item: number) => weaponMotionAt(rig, motion, 'p', tick, TICK_RATE, item, 1);
  expect(at(107, 7)).toBeNull();
  expect(at(108, 7)).toMatchObject({ kind: 'native', clip: { name: 'draw' }, age: 0 });
  expect(at(148, 45)).toMatchObject({ kind: 'native', clip: { name: 'pullpin' } });
  expect(at(149, 45)).toMatchObject({ kind: 'native', clip: { name: 'crouch_throw_near' }, age: 0 });
});

it('selects hurt direction and the live launch at exact event ticks, and clears them at respawn', () => {
  const rig = createPoseRig(readPlayerKit(mockPlayerKit()));
  const attacker = player('a', [0, 100, 0]);
  const frames = [100, 116, 124, 132].map((tick): ReplayFrameRecord => ({
    tick, projectiles: [], bomb: null, players: [attacker,
      player('p', [0, 0, 5], { duck: 0.9, alive: tick < 124 || tick >= 132, motion: replayMotion({ pawn_entity: tick < 132 ? 10 : 11 }) })],
  }));
  const events: PlayerReplayEvents = {
    grenadeThrowEvents: [],
    hurtEvents: [{ tick: 105, victim_player_id: 'p', attacker_player_id: 'a', hitgroup: 2, damage: 45, armor_damage: 5, headshot: false }],
    deathEvents: [{ tick: 120, victim_player_id: 'p', attacker_player_id: 'a', hitgroup: 3, weapon_item: 7,
      headshot: false, penetrated: 0, noscope: false, throughsmoke: false }],
  };
  const motion = playerMotion(rig, frames, TICK_RATE, events);
  const at = (tick: number) => figureMotionAt(motion, frames, 'p', tick, TICK_RATE, 0);
  expect(at(104.99).flinch).toBeUndefined();
  expect(at(105).flinch).toEqual({ clip: 'flinch_chest_left', age: 0 });
  expect(at(120)).toMatchObject({ action: { kind: 'death', age: 0 },
    death: { origin: [0, 0, 5], hitZone: 'stomach', impulse: [0, -82, 0], player: { alive: true, duck: 0.9 } } });
  expect(at(132).action).toBeNull();
  expect(at(120).flinch).toBeUndefined();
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
    expect(sample(40)).toMatchObject({ bodyYaw: 0, action: { kind: 'death', age: 0.25 },
      death: { tick: 24, origin: [100, 20, 10] } });
    expect(sample(40).death).toBe(sample(24).death);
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
    const pistolClips = kit.clips.map((clip): NativePlayerKit['clips'][number] => ({ ...clip, poseClass: 'pistol', speed: clip.speed === null ? null : 100 }));
    const knifeClips = kit.clips.map((clip): NativePlayerKit['clips'][number] => ({ ...clip, poseClass: 'knife', speed: clip.speed === null ? null : 50 }));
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
  const actor = new Group();
  actor.position.set(100, 20, -30);
  actor.add(figure.root);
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
  const attachment = figures.getActorWeaponAttachments('p')!;
  expect(attachment.muzzleFlash!.elements[12]).toBeGreaterThan(100);
  expect(attachment.muzzleFlash!.elements[14]).not.toEqual(attachment.muzzleFlash2!.elements[14]);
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
