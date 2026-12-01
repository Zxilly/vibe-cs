/*
 * A replayed player's pose as a pure function of the replay frames and a tick. No Three imports: plain arrays in and
 * out, so that the same tick always gives the same matrices, whatever was drawn before.
 *
 * Composition, per animation skeleton bone, in the bone's parent space:
 * - stance: the class's `idle` and `idleCrouch` blended by `duck`;
 * - gait: `walk` and `run` blended by speed, `crouch` blended in by `duck`, each the two neighbouring of eight
 *   directions (relative to where the player faces) sampled at one shared phase;
 * - stance and gait blended by speed, from standing below `MOVE_START` to the gait alone from `MOVE_FULL`;
 * - the weapon's additive frame (`t + dt`, `q * dq`, `s + ds`, stand and crouch blended by `duck`) on every bone while
 *   standing, and only on `spine_0` and its descendants and the `wpn*` bones while moving.
 *
 * The phase is the number of gait cycles travelled: per frame interval, the horizontal distance over the stride of
 * the gait that interval's speed, crouch and weapon class play (`speed x duration` of the forward clip, so a planted
 * foot keeps pace with the ground). It is summed once per player when the frames arrive, never per redraw.
 *
 * Retargeting follows the research prototype (`pose.py` `Model.retarget`): a model bone named like an animation bone
 * (ignoring case) takes that bone's world transform; any other keeps its bind transform relative to its parent.
 * Skinning matrices are `world x inverseBind`; a weapon is placed at `world(wpn) x attach`.
 */
import type { PlayerClip, PlayerDelta, PlayerKit, PlayerPose, PoseClass, SkinnedModel } from '../../data/playerAssetBinary';
import type { ReplayFrameRecord } from '../../shared/desktop/dto';
import { frameIndexAtTick } from '../map/replayModel';

type Gait = 'walk' | 'run' | 'crouch';
const DIRECTIONS = ['n', 'ne', 'e', 'se', 's', 'sw', 'w', 'nw'] as const;
/** Horizontal speeds in units per second: standing below the first, only the gait from the second. */
const MOVE_START = 10;
const MOVE_FULL = 50;
/** Neighbouring frames further apart are a teleport, as `interpolateReplayFrame` treats them. */
const MAX_STEP = 512;
/** Held when a weapon is unknown or the hands are empty. */
const EMPTY_HANDED: PoseClass = 'knife';

interface ClassClips {
  readonly idle: PlayerClip;
  readonly idleCrouch: PlayerClip;
  /** Eight per gait in `DIRECTIONS` order; null where the kit has none of that gait for the class. */
  readonly gaits: Readonly<Record<Gait, readonly PlayerClip[] | null>>;
}

/** A kit prepared for posing; one per kit. */
export interface PoseRig {
  readonly kit: PlayerKit;
  readonly bones: number;
  readonly parents: readonly number[];
  /** By lower case bone name. */
  readonly index: ReadonlyMap<string, number>;
  /** 1 where a weapon's additive frame still applies while moving. */
  readonly upper: Float32Array;
  /** The bone a weapon is merged on; -1 when the skeleton has none. */
  readonly wpn: number;
  readonly classes: ReadonlyMap<PoseClass, ClassClips>;
}

export function createPoseRig(kit: PlayerKit): PoseRig {
  const { bones: names, parents } = kit.skeleton;
  const index = new Map(names.map((name, bone) => [name.toLowerCase(), bone]));
  const upper = new Float32Array(names.length);
  names.forEach((name, bone) => {
    const lower = name.toLowerCase();
    const parent = parents[bone]!;
    upper[bone] = lower === 'spine_0' || lower.startsWith('wpn') || (parent >= 0 && upper[parent] === 1) ? 1 : 0;
  });
  const classes = new Map<PoseClass, ClassClips>();
  for (const poseClass of new Set(kit.clips.map((clip) => clip.poseClass))) {
    const own = kit.clips.filter((clip) => clip.poseClass === poseClass);
    const idle = own.find((clip) => clip.motion === 'idle');
    const idleCrouch = own.find((clip) => clip.motion === 'idleCrouch');
    if (idle === undefined || idleCrouch === undefined) continue;
    const gait = (motion: Gait): readonly PlayerClip[] | null => {
      const clips = own.filter((clip) => clip.motion === motion);
      if (clips.length === 0) return null;
      const forward = clips.find((clip) => clip.direction === 'n') ?? clips[0]!;
      return DIRECTIONS.map((direction) => clips.find((clip) => clip.direction === direction) ?? forward);
    };
    classes.set(poseClass, { idle, idleCrouch, gaits: { walk: gait('walk'), run: gait('run'), crouch: gait('crouch') } });
  }
  return { kit, bones: names.length, parents, index, upper, wpn: index.get('wpn') ?? -1, classes };
}

interface Held {
  readonly clips: ClassClips;
  readonly delta: PlayerDelta | null;
}

function held(rig: PoseRig, item: number | null): Held {
  const weapon = item === null ? undefined : rig.kit.weapons.get(item);
  const clips = rig.classes.get(weapon?.poseClass ?? EMPTY_HANDED) ?? rig.classes.values().next().value!;
  // The kit's reader checks that every named delta exists.
  const delta = weapon?.delta ?? null;
  return { clips, delta: delta === null ? null : rig.kit.deltas.get(delta)! };
}

const clamp01 = (value: number) => Math.min(1, Math.max(0, value));
const smoothstep = (low: number, high: number, value: number) => {
  const x = clamp01((value - low) / (high - low));
  return x * x * (3 - 2 * x);
};
/** Units travelled per cycle of a gait: its forward clip's planted foot speed over its duration. */
const stride = (clips: readonly PlayerClip[]) => clips[0]!.speed! * clips[0]!.duration;

/** How much each gait shows at a speed and crouch; the share a gait the class lacks would have goes to standing. */
function gaitWeights(clips: ClassClips, speed: number, duck: number): Record<Gait, number> {
  const { walk, run } = clips.gaits;
  const walkSpeed = walk?.[0]!.speed ?? 0;
  const runSpeed = run?.[0]!.speed ?? 0;
  const running = walk === null ? 1 : run === null || runSpeed <= walkSpeed ? 0 : clamp01((speed - walkSpeed) / (runSpeed - walkSpeed));
  return { walk: (1 - duck) * (1 - running), run: (1 - duck) * running, crouch: duck };
}

/** Units per gait cycle at a speed and crouch; zero when the class has no gait. */
export function gaitStride(rig: PoseRig, item: number | null, speed: number, duck: number): number {
  const { clips } = held(rig, item);
  const weights = gaitWeights(clips, speed, duck);
  let total = 0;
  let weight = 0;
  for (const gait of ['walk', 'run', 'crouch'] as const) {
    const gaitClips = clips.gaits[gait];
    if (gaitClips === null || weights[gait] === 0) continue;
    total += weights[gait] * stride(gaitClips);
    weight += weights[gait];
  }
  return weight === 0 ? 0 : total / weight;
}

/* ── motion over the replay ─────────────────────────────────────────────── */

/** One player's motion at every frame of a replay. */
export interface PlayerTrack {
  /** Gait cycles travelled up to each frame. */
  readonly cycles: Float64Array;
  /** Horizontal velocity at each frame, Source units per second. */
  readonly vx: Float32Array;
  readonly vy: Float32Array;
  /** 1 where the player moves from this frame to the next, as the frames are interpolated. */
  readonly moving: Uint8Array;
}

export type PlayerMotion = ReadonlyMap<string, PlayerTrack>;

export interface MotionSample {
  readonly vx: number;
  readonly vy: number;
  readonly cycles: number;
}

const STILL: MotionSample = { vx: 0, vy: 0, cycles: 0 };

/** Every player's gait phase and velocity over the frames; computed once when the frames or the kit change. */
export function playerMotion(rig: PoseRig, frames: readonly ReplayFrameRecord[], tickRate: number): PlayerMotion {
  const count = frames.length;
  interface Samples { readonly x: Float64Array; readonly y: Float64Array; readonly z: Float64Array; readonly duck: Float32Array;
    readonly item: Int32Array; readonly alive: Uint8Array }
  const samples = new Map<string, Samples>();
  frames.forEach((frame, index) => {
    for (const player of frame.players) {
      let own = samples.get(player.id);
      if (own === undefined) {
        own = { x: new Float64Array(count).fill(Number.NaN), y: new Float64Array(count), z: new Float64Array(count),
          duck: new Float32Array(count), item: new Int32Array(count).fill(-1), alive: new Uint8Array(count) };
        samples.set(player.id, own);
      }
      [own.x[index], own.y[index], own.z[index]] = player.position;
      own.duck[index] = player.duck;
      own.item[index] = player.weapon_item ?? -1;
      own.alive[index] = player.alive ? 1 : 0;
    }
  });
  const motion = new Map<string, PlayerTrack>();
  for (const [id, { x, y, z, duck, item, alive }] of samples) {
    const cycles = new Float64Array(count);
    const vx = new Float32Array(count);
    const vy = new Float32Array(count);
    const moving = new Uint8Array(count);
    const segmentX = new Float64Array(count);
    const segmentY = new Float64Array(count);
    for (let index = 0; index + 1 < count; index += 1) {
      const seconds = (frames[index + 1]!.tick - frames[index]!.tick) / tickRate;
      const dx = x[index + 1]! - x[index]!;
      const dy = y[index + 1]! - y[index]!;
      const step = Math.hypot(dx, dy, z[index + 1]! - z[index]!);
      // NaN marks a frame without the player and fails every comparison.
      const moves = alive[index] === 1 && alive[index + 1] === 1 && seconds > 0 && seconds <= 1 && step <= MAX_STEP;
      let travelled = 0;
      if (moves) {
        moving[index] = 1;
        segmentX[index] = dx / seconds;
        segmentY[index] = dy / seconds;
        const distance = Math.hypot(dx, dy);
        const length = gaitStride(rig, item[index]! < 0 ? null : item[index]!, distance / seconds, (duck[index]! + duck[index + 1]!) / 2);
        if (length > 0) travelled = distance / length;
      }
      cycles[index + 1] = cycles[index]! + travelled;
    }
    for (let index = 0; index < count; index += 1) {
      const before = index > 0 && moving[index - 1] === 1;
      const after = moving[index] === 1;
      const share = (before ? 1 : 0) + (after ? 1 : 0);
      if (share === 0) continue;
      vx[index] = ((before ? segmentX[index - 1]! : 0) + (after ? segmentX[index]! : 0)) / share;
      vy[index] = ((before ? segmentY[index - 1]! : 0) + (after ? segmentY[index]! : 0)) / share;
    }
    motion.set(id, { cycles, vx, vy, moving });
  }
  return motion;
}

/** A player's velocity and gait cycles at a tick, interpolated as its position is. */
export function motionAt(motion: PlayerMotion, frames: readonly ReplayFrameRecord[], playerId: string, tick: number): MotionSample {
  const track = motion.get(playerId);
  const index = frameIndexAtTick(frames, tick);
  if (track === undefined || index < 0) return STILL;
  if (track.moving[index] !== 1) return { vx: 0, vy: 0, cycles: track.cycles[index]! };
  const start = frames[index]!.tick;
  const amount = clamp01((tick - start) / (frames[index + 1]!.tick - start));
  const lerp = (values: Float32Array | Float64Array) => values[index]! + (values[index + 1]! - values[index]!) * amount;
  return { vx: lerp(track.vx), vy: lerp(track.vy), cycles: lerp(track.cycles) };
}

/* ── one pose ───────────────────────────────────────────────────────────── */

export interface PoseInput {
  /** The active weapon's item definition index. */
  readonly item: number | null;
  /** 0 standing to 1 crouched. */
  readonly duck: number;
  /** Degrees, Source convention: counter-clockwise from +X seen from above. */
  readonly yaw: number;
  readonly motion: MotionSample;
}

/** Working arrays of one rig; every call overwrites what it reads, so nothing carries over between ticks. */
export class PoseBuffers {
  /** Animation skeleton, local. */
  readonly t: Float64Array;
  readonly q: Float64Array;
  readonly s: Float64Array;
  /** Animation skeleton, model space. */
  readonly wt: Float64Array;
  readonly wq: Float64Array;
  readonly ws: Float64Array;
  /** A model skeleton, model space. */
  readonly mt = new Float64Array(256 * 3);
  readonly mq = new Float64Array(256 * 4);
  readonly ms = new Float64Array(256);
  readonly matrix = new Float64Array(16);

  constructor(readonly rig: PoseRig) {
    this.t = new Float64Array(rig.bones * 3);
    this.q = new Float64Array(rig.bones * 4);
    this.s = new Float64Array(rig.bones);
    this.wt = new Float64Array(rig.bones * 3);
    this.wq = new Float64Array(rig.bones * 4);
    this.ws = new Float64Array(rig.bones);
  }
}

/** Adds `weight` times frame `frame` (fractional: the two neighbours mixed) of `pose` to the local arrays. */
function accumulate(buffers: PoseBuffers, pose: PlayerPose, frame: number, weight: number): void {
  if (weight <= 0) return;
  const low = Math.min(Math.floor(frame), pose.frames - 1);
  const high = Math.min(low + 1, pose.frames - 1);
  const amount = frame - low;
  addFrame(buffers, pose, low, weight * (1 - amount));
  if (high !== low) addFrame(buffers, pose, high, weight * amount);
}

function addFrame(buffers: PoseBuffers, pose: PlayerPose, frame: number, weight: number): void {
  if (weight <= 0) return;
  const { t, q, s, rig } = buffers;
  const first = frame * rig.bones;
  for (let bone = 0; bone < rig.bones; bone += 1) {
    const from = first + bone;
    t[bone * 3] = t[bone * 3]! + weight * pose.translations[from * 3]!;
    t[bone * 3 + 1] = t[bone * 3 + 1]! + weight * pose.translations[from * 3 + 1]!;
    t[bone * 3 + 2] = t[bone * 3 + 2]! + weight * pose.translations[from * 3 + 2]!;
    const x = pose.rotations[from * 4]!;
    const y = pose.rotations[from * 4 + 1]!;
    const z = pose.rotations[from * 4 + 2]!;
    const w = pose.rotations[from * 4 + 3]!;
    // q and -q are one rotation: add the one on the side of what is summed so far.
    const signed = q[bone * 4]! * x + q[bone * 4 + 1]! * y + q[bone * 4 + 2]! * z + q[bone * 4 + 3]! * w < 0 ? -weight : weight;
    q[bone * 4] = q[bone * 4]! + signed * x;
    q[bone * 4 + 1] = q[bone * 4 + 1]! + signed * y;
    q[bone * 4 + 2] = q[bone * 4 + 2]! + signed * z;
    q[bone * 4 + 3] = q[bone * 4 + 3]! + signed * w;
    s[bone] = s[bone]! + weight * pose.scales[from]!;
  }
}

/** Writes `a * b` at `out[at]`; `out` may be `a`'s array. */
function multiplyQuaternion(ax: number, ay: number, az: number, aw: number, bx: number, by: number, bz: number, bw: number,
  out: Float64Array, at: number): void {
  out[at] = aw * bx + ax * bw + ay * bz - az * by;
  out[at + 1] = aw * by - ax * bz + ay * bw + az * bx;
  out[at + 2] = aw * bz + ax * by - ay * bx + az * bw;
  out[at + 3] = aw * bw - ax * bx - ay * by - az * bz;
}

/** The weapon's additive frame, weighted per bone by `weight(bone)`. */
function addDelta(buffers: PoseBuffers, delta: PlayerDelta, duck: number, moving: number): void {
  const { t, q, s, rig } = buffers;
  const { stand, crouch } = delta;
  for (let bone = 0; bone < rig.bones; bone += 1) {
    const weight = rig.upper[bone] === 1 ? 1 : 1 - moving;
    if (weight <= 0) continue;
    for (let axis = 0; axis < 3; axis += 1) {
      const value = stand.translations[bone * 3 + axis]!;
      t[bone * 3 + axis] = t[bone * 3 + axis]! + weight * (value + (crouch.translations[bone * 3 + axis]! - value) * duck);
    }
    s[bone] = s[bone]! + weight * (stand.scales[bone]! + (crouch.scales[bone]! - stand.scales[bone]!) * duck);
    // Stand and crouch rotations mixed by `duck`, then mixed with no rotation by `weight`.
    const sx = stand.rotations[bone * 4]!; const sy = stand.rotations[bone * 4 + 1]!;
    const sz = stand.rotations[bone * 4 + 2]!; const sw = stand.rotations[bone * 4 + 3]!;
    let cx = crouch.rotations[bone * 4]!; let cy = crouch.rotations[bone * 4 + 1]!;
    let cz = crouch.rotations[bone * 4 + 2]!; let cw = crouch.rotations[bone * 4 + 3]!;
    if (sx * cx + sy * cy + sz * cz + sw * cw < 0) { cx = -cx; cy = -cy; cz = -cz; cw = -cw; }
    let dx = sx + (cx - sx) * duck; let dy = sy + (cy - sy) * duck;
    let dz = sz + (cz - sz) * duck; let dw = sw + (cw - sw) * duck;
    if (dw < 0) { dx = -dx; dy = -dy; dz = -dz; dw = -dw; }
    dx *= weight; dy *= weight; dz *= weight; dw = dw * weight + (1 - weight);
    const length = Math.hypot(dx, dy, dz, dw);
    const at = bone * 4;
    multiplyQuaternion(q[at]!, q[at + 1]!, q[at + 2]!, q[at + 3]!, dx / length, dy / length, dz / length, dw / length, q, at);
  }
}

/**
 * The animation skeleton's local and model space transforms for one player at one moment, into `buffers`.
 * Deterministic: the result depends on the arguments only.
 */
export function posePlayer(buffers: PoseBuffers, input: PoseInput): void {
  const { rig, t, q, s } = buffers;
  const { clips, delta } = held(rig, input.item);
  t.fill(0); q.fill(0); s.fill(0);
  const duck = clamp01(input.duck);
  const { vx, vy, cycles } = input.motion;
  const speed = Math.hypot(vx, vy);
  const moving = smoothstep(MOVE_START, MOVE_FULL, speed);
  const weights = gaitWeights(clips, speed, duck);
  let standing = (1 - duck) * (1 - moving);
  let crouching = duck * (1 - moving);
  // Clockwise from where the player faces, in eighths of a turn: 0 forward, 2 to the right.
  const relative = Math.atan2(vy, vx) - (input.yaw * Math.PI) / 180;
  const eighths = ((((-relative / (Math.PI / 4)) % 8) + 8) % 8);
  const first = Math.floor(eighths) % 8;
  const second = (first + 1) % 8;
  const toward = eighths - Math.floor(eighths);
  const phase = cycles - Math.floor(cycles);
  for (const gait of ['walk', 'run', 'crouch'] as const) {
    const weight = moving * weights[gait];
    const gaitClips = clips.gaits[gait];
    if (gaitClips === null) {
      if (gait === 'crouch') crouching += weight; else standing += weight;
      continue;
    }
    for (const [direction, share] of [[first, 1 - toward], [second, toward]] as const) {
      const clip = gaitClips[direction]!;
      accumulate(buffers, clip.pose, phase * (clip.pose.frames - 1), weight * share);
    }
  }
  accumulate(buffers, clips.idle.pose, 0, standing);
  accumulate(buffers, clips.idleCrouch.pose, 0, crouching);
  for (let bone = 0; bone < rig.bones; bone += 1) {
    const at = bone * 4;
    const length = Math.hypot(q[at]!, q[at + 1]!, q[at + 2]!, q[at + 3]!);
    q[at] = q[at]! / length; q[at + 1] = q[at + 1]! / length; q[at + 2] = q[at + 2]! / length; q[at + 3] = q[at + 3]! / length;
  }
  if (delta !== null) addDelta(buffers, delta, duck, moving);
  compose(rig.parents, rig.bones, t, q, s, buffers.wt, buffers.wq, buffers.ws, null);
}

/**
 * Model space transforms from local ones, parents first. A bone with `source[bone] >= 0` takes that animation bone's
 * model space transform instead.
 */
function compose(parents: readonly number[], bones: number, t: ArrayLike<number>, q: ArrayLike<number>, s: ArrayLike<number>,
  wt: Float64Array, wq: Float64Array, ws: Float64Array,
  source: { readonly bones: Int16Array; readonly wt: Float64Array; readonly wq: Float64Array; readonly ws: Float64Array } | null): void {
  for (let bone = 0; bone < bones; bone += 1) {
    const matched = source === null ? -1 : source.bones[bone]!;
    if (matched >= 0) {
      wt.set(source!.wt.subarray(matched * 3, matched * 3 + 3), bone * 3);
      wq.set(source!.wq.subarray(matched * 4, matched * 4 + 4), bone * 4);
      ws[bone] = source!.ws[matched]!;
      continue;
    }
    const parent = parents[bone]!;
    const lx = t[bone * 3]!; const ly = t[bone * 3 + 1]!; const lz = t[bone * 3 + 2]!;
    const qx = q[bone * 4]!; const qy = q[bone * 4 + 1]!; const qz = q[bone * 4 + 2]!; const qw = q[bone * 4 + 3]!;
    if (parent < 0) {
      wt[bone * 3] = lx; wt[bone * 3 + 1] = ly; wt[bone * 3 + 2] = lz;
      wq[bone * 4] = qx; wq[bone * 4 + 1] = qy; wq[bone * 4 + 2] = qz; wq[bone * 4 + 3] = qw;
      ws[bone] = s[bone]!;
      continue;
    }
    const px = wq[parent * 4]!; const py = wq[parent * 4 + 1]!; const pz = wq[parent * 4 + 2]!; const pw = wq[parent * 4 + 3]!;
    const scale = ws[parent]!;
    // parent.t + rotate(parent.q, parent.s * t)
    const vx = lx * scale; const vy = ly * scale; const vz = lz * scale;
    const cx = 2 * (py * vz - pz * vy); const cy = 2 * (pz * vx - px * vz); const cz = 2 * (px * vy - py * vx);
    wt[bone * 3] = wt[parent * 3]! + vx + pw * cx + (py * cz - pz * cy);
    wt[bone * 3 + 1] = wt[parent * 3 + 1]! + vy + pw * cy + (pz * cx - px * cz);
    wt[bone * 3 + 2] = wt[parent * 3 + 2]! + vz + pw * cz + (px * cy - py * cx);
    multiplyQuaternion(px, py, pz, pw, qx, qy, qz, qw, wq, bone * 4);
    ws[bone] = scale * s[bone]!;
  }
}

/** Column major 4x4 of a model space transform. */
function transformMatrix(t: Float64Array, q: Float64Array, s: Float64Array, bone: number, out: Float64Array): void {
  const x = q[bone * 4]!; const y = q[bone * 4 + 1]!; const z = q[bone * 4 + 2]!; const w = q[bone * 4 + 3]!;
  const scale = s[bone]!;
  out[0] = (1 - 2 * (y * y + z * z)) * scale; out[1] = 2 * (x * y + w * z) * scale; out[2] = 2 * (x * z - w * y) * scale; out[3] = 0;
  out[4] = 2 * (x * y - w * z) * scale; out[5] = (1 - 2 * (x * x + z * z)) * scale; out[6] = 2 * (y * z + w * x) * scale; out[7] = 0;
  out[8] = 2 * (x * z + w * y) * scale; out[9] = 2 * (y * z - w * x) * scale; out[10] = (1 - 2 * (x * x + y * y)) * scale; out[11] = 0;
  out[12] = t[bone * 3]!; out[13] = t[bone * 3 + 1]!; out[14] = t[bone * 3 + 2]!; out[15] = 1;
}

/** `out[at..at+16] = a x b[from..from+16]`, column major. */
function multiplyMatrix(a: Float64Array, b: ArrayLike<number>, from: number, out: Float32Array, at: number): void {
  for (let column = 0; column < 4; column += 1) {
    for (let row = 0; row < 4; row += 1) {
      out[at + column * 4 + row] = a[row]! * b[from + column * 4]! + a[4 + row]! * b[from + column * 4 + 1]!
        + a[8 + row]! * b[from + column * 4 + 2]! + a[12 + row]! * b[from + column * 4 + 3]!;
    }
  }
}

/** How a model's bones follow the animation skeleton: one per (rig, model). */
export interface PoseTarget {
  readonly model: SkinnedModel;
  /** Per model bone, the animation bone of the same name, or -1. */
  readonly bones: Int16Array;
}

export function poseTarget(rig: PoseRig, model: SkinnedModel): PoseTarget {
  return { model, bones: Int16Array.from(model.skeleton.bones, (name) => rig.index.get(name.toLowerCase()) ?? -1) };
}

/** The model's skinning matrices for the pose in `buffers`, sixteen per model bone, into `out`. */
export function skinMatrices(buffers: PoseBuffers, target: PoseTarget, out: Float32Array): void {
  const { skeleton, inverseBinds } = target.model;
  const { bind } = skeleton;
  const count = skeleton.bones.length;
  compose(skeleton.parents, count, bind.translations, bind.rotations, bind.scales, buffers.mt, buffers.mq, buffers.ms,
    { bones: target.bones, wt: buffers.wt, wq: buffers.wq, ws: buffers.ws });
  for (let bone = 0; bone < count; bone += 1) {
    transformMatrix(buffers.mt, buffers.mq, buffers.ms, bone, buffers.matrix);
    multiplyMatrix(buffers.matrix, inverseBinds, bone * 16, out, bone * 16);
  }
}

/** A weapon's placement in the player's model space, `world(wpn) x attach`, into `out`; false without a `wpn` bone. */
export function weaponMatrix(buffers: PoseBuffers, attach: readonly number[], out: Float32Array): boolean {
  if (buffers.rig.wpn < 0) return false;
  transformMatrix(buffers.wt, buffers.wq, buffers.ws, buffers.rig.wpn, buffers.matrix);
  multiplyMatrix(buffers.matrix, attach, 0, out, 0);
  return true;
}
