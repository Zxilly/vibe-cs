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
 * - the weapon's native additive fire clip starts on a recorded shot. Active reloads blend the native standing
 *   and crouching poses over the upper body, with the existing gait under both actions.
 *
 * The phase is the number of gait cycles travelled: per frame interval, the horizontal distance over the stride of
 * the gait that interval's speed, crouch and weapon class play (`speed x duration` of the forward clip, so a planted
 * foot keeps pace with the ground). It is summed once per player when the frames arrive, never per redraw.
 *
 * Retargeting follows the research prototype (`pose.py` `Model.retarget`): a model bone named like an animation bone
 * (ignoring case) takes that bone's world transform; any other keeps its bind transform relative to its parent.
 * Skinning matrices are `world x inverseBind`; the held weapon tracks the aim pivot, or each hand for the
 * Dual Berettas. The replay state selects the installed action clips and speeds up body yaw when turning.
 */
import type {
  PlayerClip, PlayerDelta, PlayerKit, PlayerMotion as ClipMotion, PlayerPose, PoseClass, SkinnedModel, WeaponActionClip,
} from '../../data/playerAssetBinary';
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
  readonly walkSpeed: number | null;
  readonly runSpeed: number | null;
  readonly strides: Readonly<Record<Gait, number | null>>;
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
  readonly detachedWeaponBones: readonly number[];
  /** The bone a weapon is merged on; -1 when the skeleton has none. */
  readonly wpn: number;
  readonly classes: ReadonlyMap<PoseClass, ClassClips>;
  readonly actions: ReadonlyMap<string, PlayerClip>;
  readonly weaponActions: ReadonlyMap<number, WeaponActions>;
}

interface WeaponActions {
  readonly fire: WeaponActionClip | null;
  readonly reload: { readonly stand: WeaponActionClip; readonly crouch: WeaponActionClip } | null;
}

export function createPoseRig(kit: PlayerKit): PoseRig {
  const { bones: names, parents } = kit.skeleton;
  const index = new Map(names.map((name, bone) => [name.toLowerCase(), bone]));
  const upper = new Float32Array(names.length);
  const detachedWeaponBones: number[] = [];
  const inSpine = new Uint8Array(names.length);
  names.forEach((name, bone) => {
    const lower = name.toLowerCase();
    const parent = parents[bone]!;
    inSpine[bone] = lower === 'spine_0' || inSpine[parent] === 1 ? 1 : 0;
    upper[bone] = inSpine[bone] === 1 || lower.startsWith('wpn') || upper[parent] === 1 ? 1 : 0;
    if (upper[bone] === 1 && inSpine[bone] === 0) detachedWeaponBones.push(bone);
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
    const walk = gait('walk'), run = gait('run'), crouch = gait('crouch');
    classes.set(poseClass, {
      idle,
      idleCrouch,
      gaits: { walk, run, crouch },
      walkSpeed: walk === null ? null : walk[0]!.speed ?? 0,
      runSpeed: run === null ? null : run[0]!.speed ?? 0,
      strides: { walk: stride(walk), run: stride(run), crouch: stride(crouch) },
    });
  }
  const actions = new Map(kit.clips.filter((clip) => clip.direction === null).map((clip) => [actionKey(clip.poseClass, clip.motion), clip]));
  const actionClips = new Map(kit.actionClips.map((clip) => [clip.name, clip]));
  const weaponActions = new Map<number, WeaponActions>();
  for (const [item, { fire, reload }] of kit.weapons) {
    if (fire === null && reload === null) continue;
    weaponActions.set(item, {
      fire: fire === null ? null : actionClips.get(fire)!,
      reload: reload === null ? null : { stand: actionClips.get(reload.stand)!, crouch: actionClips.get(reload.crouch)! },
    });
  }
  return { kit, bones: names.length, parents, index, upper, detachedWeaponBones, wpn: index.get('wpn') ?? -1, classes, actions, weaponActions };
}

interface Held {
  readonly clips: ClassClips;
  readonly delta: PlayerDelta | null;
  readonly poseClass: PoseClass;
}

function held(rig: PoseRig, item: number | null): Held {
  const weapon = item === null ? undefined : rig.kit.weapons.get(item);
  const poseClass = weapon?.poseClass ?? EMPTY_HANDED;
  const clips = clipsForClass(rig, poseClass);
  // The kit's reader checks that every named delta exists.
  const delta = weapon?.delta ?? null;
  return { clips, delta: delta === null ? null : rig.kit.deltas.get(delta)!, poseClass };
}

const clipsForClass = (rig: PoseRig, poseClass: PoseClass): ClassClips =>
  rig.classes.get(poseClass) ?? rig.classes.values().next().value!;

const actionKey = (poseClass: PoseClass, motion: ClipMotion) => `${poseClass}/${motion}`;
const angleDelta = (from: number, to: number) => (((to - from + 180) % 360 + 360) % 360 - 180);

const clamp01 = (value: number) => Math.min(1, Math.max(0, value));
const smoothstep = (low: number, high: number, value: number) => {
  const x = clamp01((value - low) / (high - low));
  return x * x * (3 - 2 * x);
};
/** Units travelled per cycle of a gait: its forward clip's planted foot speed over its duration. */
const stride = (clips: readonly PlayerClip[] | null) => clips === null ? null : clips[0]!.speed! * clips[0]!.duration;

function runningWeight({ walkSpeed, runSpeed }: ClassClips, speed: number): number {
  return walkSpeed === null ? 1 :
    runSpeed === null || runSpeed <= walkSpeed ? 0 : clamp01((speed - walkSpeed) / (runSpeed - walkSpeed));
}

/** How much each gait shows at a speed and crouch; the share a gait the class lacks would have goes to standing. */
function gaitWeights(clips: ClassClips, speed: number, duck: number): Record<Gait, number> {
  const running = runningWeight(clips, speed);
  return { walk: (1 - duck) * (1 - running), run: (1 - duck) * running, crouch: duck };
}

/** Units per gait cycle at a speed and crouch; zero when the class has no gait. */
function gaitStride(clips: ClassClips, speed: number, duck: number): number {
  const running = runningWeight(clips, speed);
  const walk = (1 - duck) * (1 - running);
  const run = (1 - duck) * running;
  const strides = clips.strides;
  let total = 0;
  let weight = 0;
  if (strides.walk !== null && walk !== 0) {
    total += walk * strides.walk;
    weight += walk;
  }
  if (strides.run !== null && run !== 0) {
    total += run * strides.run;
    weight += run;
  }
  if (strides.crouch !== null && duck !== 0) {
    total += duck * strides.crouch;
    weight += duck;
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
  readonly bodyYaw: Float32Array;
  readonly actions: Uint8Array;
  readonly actionStart: Float64Array;
  readonly corpseFrame: Int32Array;
  readonly weaponFires: readonly WeaponFire[];
  readonly weaponStates: readonly WeaponState[];
}

export type PlayerMotion = ReadonlyMap<string, PlayerTrack>;

export interface MotionSample {
  readonly vx: number;
  readonly vy: number;
  readonly cycles: number;
}

const STILL: MotionSample = { vx: 0, vy: 0, cycles: 0 };

const ACTIONS = ['turnLeft', 'turnRight', 'jump', 'plant', 'defuse', 'flashed', 'death'] as const;
type Action = typeof ACTIONS[number];
interface ActionSample { readonly kind: Action; readonly age: number }
export interface FigureMotion {
  readonly bodyYaw: number;
  readonly action: ActionSample | null;
  /** Player origin from the first observed dead frame, if the death was observed. */
  readonly corpsePosition: readonly number[] | null;
}

type WeaponFire = NonNullable<ReplayFrameRecord['weapon_fires']>[number];

interface WeaponState {
  readonly tick: number;
  readonly item: number | null;
  readonly fireSince: number;
  readonly reloadStart: number | null;
}

type WeaponActionSample =
  | { readonly kind: 'fire'; readonly age: number }
  | { readonly kind: 'reload'; readonly age: number; readonly remaining: number };

function actionOf(player: ReplayFrameRecord['players'][number], turn: number, rise: number): Action | null {
  if (!player.alive) return 'death';
  const motion = player.motion;
  if (motion?.defusing) return 'defuse';
  if (motion?.planting) return 'plant';
  if ((motion?.flash_remaining ?? 0) > 0.1) return 'flashed';
  // New replays carry the grounded flag. When the packet omitted it use only
  // a fast rise, so ordinary steps and slopes do not become jump poses.
  if (motion?.airborne ?? rise > 140) return 'jump';
  return turn === 0 ? null : turn > 0 ? 'turnLeft' : 'turnRight';
}

function withinStep(dx: number, dy: number, dz: number): boolean {
  // A displacement within half the radius on every axis is inside the sphere.
  const half = MAX_STEP / 2;
  return (Math.abs(dx) <= half && Math.abs(dy) <= half && Math.abs(dz) <= half) ||
    Math.hypot(dx, dy, dz) <= MAX_STEP;
}

/** Every player's gait phase and velocity over the frames; computed once when the frames or the kit change. */
export function playerMotion(rig: PoseRig, frames: readonly ReplayFrameRecord[], tickRate: number): PlayerMotion {
  const count = frames.length;
  const samples = new Map<string, Array<ReplayFrameRecord['players'][number] | undefined>>();
  const weaponFires = new Map<string, WeaponFire[]>();
  frames.forEach((frame, index) => {
    for (const player of frame.players) {
      let own = samples.get(player.id);
      if (own === undefined) { own = new Array(count); samples.set(player.id, own); }
      own[index] = player;
    }
    for (const fire of frame.weapon_fires ?? []) {
      let own = weaponFires.get(fire.player_id);
      if (own === undefined) { own = []; weaponFires.set(fire.player_id, own); }
      own.push(fire);
    }
  });
  const motion = new Map<string, PlayerTrack>();
  const secondsBetween = new Float64Array(count);
  for (let i = 1; i < count; i += 1) secondsBetween[i] = (frames[i]!.tick - frames[i - 1]!.tick) / tickRate;
  const segmentX = new Float64Array(count);
  const segmentY = new Float64Array(count);
  const emptyClips = clipsForClass(rig, EMPTY_HANDED);
  for (const [id, players] of samples) {
    const cycles = new Float64Array(count);
    const vx = new Float32Array(count);
    const vy = new Float32Array(count);
    const moving = new Uint8Array(count);
    let item: number | null = null;
    let clips = emptyClips;
    for (let index = 0; index + 1 < count; index += 1) {
      cycles[index + 1] = cycles[index]!;
      const seconds = secondsBetween[index + 1]!;
      const player = players[index], next = players[index + 1];
      if (!player?.alive || !next?.alive || !(seconds > 0 && seconds <= 1)) continue;
      const dx = next.position[0] - player.position[0];
      const dy = next.position[1] - player.position[1];
      const dz = next.position[2] - player.position[2];
      if (!withinStep(dx, dy, dz)) continue;
      moving[index] = 1;
      segmentX[index] = dx / seconds;
      segmentY[index] = dy / seconds;
      if (dx === 0 && dy === 0) continue;
      if (item !== player.weapon_item) {
        item = player.weapon_item;
        clips = item === null ? emptyClips : clipsForClass(rig, rig.kit.weapons.get(item)?.poseClass ?? EMPTY_HANDED);
      }
      const distance = Math.hypot(dx, dy);
      const duck = (Math.fround(player.duck) + Math.fround(next.duck)) / 2;
      const length = gaitStride(clips, distance / seconds, duck);
      if (length > 0) cycles[index + 1] = cycles[index]! + distance / length;
    }
    for (let index = 0; index < count; index += 1) {
      const before = index > 0 && moving[index - 1] === 1;
      const after = moving[index] === 1;
      const share = (before ? 1 : 0) + (after ? 1 : 0);
      if (share === 0) continue;
      vx[index] = ((before ? segmentX[index - 1]! : 0) + (after ? segmentX[index]! : 0)) / share;
      vy[index] = ((before ? segmentY[index - 1]! : 0) + (after ? segmentY[index]! : 0)) / share;
    }
    const bodyYaw = new Float32Array(count);
    const actions = new Uint8Array(count);
    const actionStart = new Float64Array(count);
    const corpseFrame = new Int32Array(count).fill(-1);
    const weaponStates: WeaponState[] = [];
    let weapon: WeaponState | undefined;
    let turn = 0;
    for (let index = 0; index < count; index += 1) {
      const player = players[index];
      const previous = players[index - 1];
      const tick = frames[index]!.tick;
      const dt = previous === undefined ? 0 : secondsBetween[index]!;
      const continuous = dt > 0 && dt <= 1;
      const currentItem = player?.alive ? player.weapon_item : null;
      const reloading = currentItem !== null && player?.motion?.reloading === true;
      const sameWeapon = continuous && weapon?.item === currentItem;
      if (currentItem !== (weapon?.item ?? null) || currentItem !== null && !sameWeapon
        || reloading !== (weapon?.reloadStart != null)) {
        weapon = {
          tick, item: currentItem, fireSince: sameWeapon && !reloading ? weapon!.fireSince : tick,
          reloadStart: reloading ? tick : null,
        };
        weaponStates.push(weapon);
      }
      if (player === undefined) { turn = 0; continue; }
      if (!continuous || player.alive !== previous!.alive) {
        bodyYaw[index] = player.yaw;
        turn = 0;
      } else if (!player.alive) {
        bodyYaw[index] = bodyYaw[index - 1]!;
      } else {
        const last = bodyYaw[index - 1]!;
        const delta = angleDelta(last, player.yaw);
        const standing = Math.hypot(vx[index]!, vy[index]!) < MOVE_START;
        if (standing) {
          turn = Math.abs(delta) < 2 ? 0 : Math.abs(delta) > 32 || turn !== 0 ? Math.sign(delta) : 0;
        } else {
          turn = 0;
        }
        const follow = standing ? (turn === 0 ? 0 : 220) : 480;
        const maxStep = follow * dt;
        bodyYaw[index] = player.yaw - Math.max(-55, Math.min(55, delta - Math.max(-maxStep, Math.min(maxStep, delta))));
      }
      const rise = continuous && moving[index - 1] === 1 ? (player.position[2] - previous!.position[2]) / dt : 0;
      const action = actionOf(player, turn, rise);
      const code = action === null ? 0 : ACTIONS.indexOf(action) + 1;
      actions[index] = code;
      actionStart[index] = continuous && actions[index - 1] === code ? actionStart[index - 1]! : tick;
      if (action === 'death' && continuous) {
        if (previous!.alive) {
          const distance = Math.hypot(player.position[0] - previous!.position[0], player.position[1] - previous!.position[1],
            player.position[2] - previous!.position[2]);
          corpseFrame[index] = distance <= 128 ? index : index - 1;
        } else corpseFrame[index] = corpseFrame[index - 1]!;
      }
    }
    motion.set(id, { cycles, vx, vy, moving, bodyYaw, actions, actionStart, corpseFrame, weaponFires: weaponFires.get(id) ?? [], weaponStates });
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

/** Body direction and action start stay identical when playback jumps straight to this tick. */
export function figureMotionAt(motion: PlayerMotion, frames: readonly ReplayFrameRecord[], playerId: string, tick: number, tickRate: number, yaw: number): FigureMotion {
  const track = motion.get(playerId);
  const index = frameIndexAtTick(frames, tick);
  if (track === undefined || index < 0) return { bodyYaw: yaw, action: null, corpsePosition: null };
  const code = track.actions[index]!;
  const action = code === 0 ? null : { kind: ACTIONS[code - 1]!, age: (tick - track.actionStart[index]!) / tickRate };
  let bodyYaw = track.bodyYaw[index]!;
  if (track.moving[index] === 1) {
    const start = frames[index]!.tick;
    const amount = clamp01((tick - start) / (frames[index + 1]!.tick - start));
    bodyYaw += angleDelta(bodyYaw, track.bodyYaw[index + 1]!) * amount;
  }
  const death = track.corpseFrame[index]!;
  const corpse = death < 0 ? undefined : frames[death]!.players.find((player) => player.id === playerId);
  return { bodyYaw, action, corpsePosition: corpse?.position ?? null };
}

/** Exact shots can precede the retained snapshot in which they were transported. */
export function weaponMotionAt(
  rig: PoseRig, motion: PlayerMotion, playerId: string, tick: number, tickRate: number, item: number | null,
): WeaponActionSample | null {
  const clips = item === null ? undefined : rig.weaponActions.get(item);
  const track = motion.get(playerId);
  if (track === undefined || clips === undefined) return null;
  const index = latestAtTick(track.weaponStates, tick);
  const state = track.weaponStates[index];
  if (state?.item !== item) return null;
  const fireIndex = latestAtTick(track.weaponFires, tick);
  const fire = track.weaponFires[fireIndex];
  const shot = fire?.weapon_item === item && fire.tick >= state.fireSince ? fire : null;
  if (shot !== null) {
    const age = (tick - shot.tick) / tickRate;
    return clips.fire !== null && age <= clips.fire.duration ? { kind: 'fire', age } : null;
  }
  if (state.reloadStart === null || clips.reload === null) return null;
  const age = (tick - state.reloadStart) / tickRate;
  if (age >= Math.max(clips.reload.stand.duration, clips.reload.crouch.duration)) return null;
  const nextFire = track.weaponFires[fireIndex + 1];
  const reloadEnd = Math.min(track.weaponStates[index + 1]?.tick ?? Infinity, nextFire?.weapon_item === item ? nextFire.tick : Infinity);
  return { kind: 'reload', age, remaining: (reloadEnd - tick) / tickRate };
}

function latestAtTick(entries: readonly { readonly tick: number }[], tick: number): number {
  let low = 0;
  let high = entries.length;
  while (low < high) {
    const middle = (low + high) >> 1;
    if (entries[middle]!.tick <= tick) low = middle + 1;
    else high = middle;
  }
  return low - 1;
}

/* ── one pose ───────────────────────────────────────────────────────────── */

export interface PoseInput {
  /** The active weapon's item definition index. */
  readonly item: number | null;
  /** 0 standing to 1 crouched. */
  readonly duck: number;
  /** Degrees, Source convention: counter-clockwise from +X seen from above. */
  readonly yaw: number;
  readonly aimPitch?: number;
  readonly aimYaw?: number;
  readonly action?: ActionSample | null;
  readonly weaponAction?: WeaponActionSample | null;
  readonly motion: MotionSample;
}

type PoseChannels = Pick<PoseBuffers, 'rig' | 't' | 'q' | 's'>;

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
  /** Scratch for the native upper-body weapon clip. */
  readonly weapon: PoseChannels;

  constructor(readonly rig: PoseRig) {
    this.t = new Float64Array(rig.bones * 3);
    this.q = new Float64Array(rig.bones * 4);
    this.s = new Float64Array(rig.bones);
    this.wt = new Float64Array(rig.bones * 3);
    this.wq = new Float64Array(rig.bones * 4);
    this.ws = new Float64Array(rig.bones);
    this.weapon = { rig, t: new Float64Array(rig.bones * 3), q: new Float64Array(rig.bones * 4), s: new Float64Array(rig.bones) };
  }
}

/** Adds `weight` times frame `frame` (fractional: the two neighbours mixed) of `pose` to the local arrays. */
function accumulate(buffers: PoseChannels, pose: PlayerPose, frame: number, weight: number): void {
  if (weight <= 0) return;
  const low = Math.min(Math.floor(frame), pose.frames - 1);
  const high = Math.min(low + 1, pose.frames - 1);
  const amount = frame - low;
  addFrame(buffers, pose, low, weight * (1 - amount));
  if (high !== low) addFrame(buffers, pose, high, weight * amount);
}

function addFrame(buffers: PoseChannels, pose: PlayerPose, frame: number, weight: number): void {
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

function clipFrame(clip: WeaponActionClip, age: number): number {
  return Math.min(clip.pose.frames - 1, age * clip.fps);
}

/** Crossfade full poses over one frame of the source clip. */
function clipMix(clip: WeaponActionClip, age: number, remaining: number): number {
  return clamp01(age * clip.fps) * clamp01(Math.min(clip.duration - age, remaining) * clip.fps);
}

function applyWeaponAction(buffers: PoseBuffers, item: number, action: WeaponActionSample, duck: number): void {
  const { rig, weapon } = buffers;
  const clips = rig.weaponActions.get(item);
  if (clips === undefined) return;
  let weight: number;
  const additive = action.kind === 'fire';
  if (action.kind === 'fire') {
    const clip = clips.fire;
    if (clip === null || action.age > clip.duration) return;
    weight = 1;
    weapon.t.fill(0); weapon.q.fill(0); weapon.s.fill(0);
    accumulate(weapon, clip.pose, clipFrame(clip, action.age), weight);
  } else {
    if (clips.reload === null) return;
    const { stand, crouch } = clips.reload;
    const standing = (1 - duck) * clipMix(stand, action.age, action.remaining);
    const crouching = duck * clipMix(crouch, action.age, action.remaining);
    weight = standing + crouching;
    if (weight === 0) return;
    weapon.t.fill(0); weapon.q.fill(0); weapon.s.fill(0);
    accumulate(weapon, stand.pose, clipFrame(stand, action.age), standing);
    accumulate(weapon, crouch.pose, clipFrame(crouch, action.age), crouching);
  }
  const { t, q, s } = buffers;
  const rest = additive ? 1 : 1 - weight;
  for (let bone = 0; bone < rig.bones; bone += 1) {
    if (rig.upper[bone] === 0) continue;
    const start = bone * 3;
    for (let at = start; at < start + 3; at += 1) t[at] = t[at]! * rest + weapon.t[at]!;
    s[bone] = s[bone]! * rest + weapon.s[bone]!;
    const at = bone * 4;
    let x = weapon.q[at]!, y = weapon.q[at + 1]!, z = weapon.q[at + 2]!, w = weapon.q[at + 3]!;
    const length = Math.hypot(x, y, z, w);
    if (additive) {
      multiplyQuaternion(q[at]!, q[at + 1]!, q[at + 2]!, q[at + 3]!, x / length, y / length, z / length, w / length, q, at);
    } else {
      const dot = x * q[at]! + y * q[at + 1]! + z * q[at + 2]! + w * q[at + 3]!;
      const scale = (dot < 0 ? -weight : weight) / length;
      x = q[at]! * rest + x * scale;
      y = q[at + 1]! * rest + y * scale;
      z = q[at + 2]! * rest + z * scale;
      w = q[at + 3]! * rest + w * scale;
      const mixed = Math.hypot(x, y, z, w);
      q[at] = x / mixed; q[at + 1] = y / mixed; q[at + 2] = z / mixed; q[at + 3] = w / mixed;
    }
  }
}

/**
 * The animation skeleton's local and model space transforms for one player at one moment, into `buffers`.
 * Deterministic: the result depends on the arguments only.
 */
export function posePlayer(buffers: PoseBuffers, input: PoseInput): void {
  const { rig, t, q, s } = buffers;
  const { clips, delta, poseClass } = held(rig, input.item);
  t.fill(0); q.fill(0); s.fill(0);
  const duck = clamp01(input.duck);
  const { vx, vy, cycles } = input.motion;
  const speed = Math.hypot(vx, vy);
  const moving = smoothstep(MOVE_START, MOVE_FULL, speed);
  const weights = gaitWeights(clips, speed, duck);
  const actionCover = useAction(buffers, input.action ?? null, poseClass, duck);
  const base = 1 - actionCover;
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
      accumulate(buffers, clip.pose, phase * (clip.pose.frames - 1), base * weight * share);
    }
  }
  accumulate(buffers, clips.idle.pose, 0, base * standing);
  accumulate(buffers, clips.idleCrouch.pose, 0, base * crouching);
  for (let bone = 0; bone < rig.bones; bone += 1) {
    const at = bone * 4;
    const length = Math.hypot(q[at]!, q[at + 1]!, q[at + 2]!, q[at + 3]!);
    q[at] = q[at]! / length; q[at + 1] = q[at + 1]! / length; q[at + 2] = q[at + 2]! / length; q[at + 3] = q[at + 3]! / length;
  }
  if (delta !== null && actionCover === 0) addDelta(buffers, delta, duck, moving);
  const kind = input.action?.kind;
  if (input.item !== null && input.weaponAction != null
    && (kind === undefined || kind === 'jump' || kind === 'turnLeft' || kind === 'turnRight')) {
    applyWeaponAction(buffers, input.item, input.weaponAction, duck);
  }
  compose(rig.parents, rig.bones, t, q, s, buffers.wt, buffers.wq, buffers.ws, null);
  if (input.action?.kind !== 'death') aim(buffers, input.aimPitch ?? 0, angleDelta(input.yaw, input.aimYaw ?? input.yaw));
}

const CROUCHED_ACTIONS = {
  jump: 'jumpCrouch', plant: 'plantCrouch', defuse: 'defuseCrouch', flashed: 'flashedCrouch',
} as const;

function useAction(buffers: PoseBuffers, action: ActionSample | null, poseClass: PoseClass, duck: number): number {
  if (action === null) return 0;
  const { kind, age } = action;
  const find = (motion: ClipMotion) => buffers.rig.actions.get(actionKey(poseClass, motion)) ?? buffers.rig.actions.get(actionKey('knife', motion));
  const standing = find(kind);
  const crouching = kind in CROUCHED_ACTIONS ? find(CROUCHED_ACTIONS[kind as keyof typeof CROUCHED_ACTIONS]) : undefined;
  if (standing === undefined && crouching === undefined) return 0;
  const enter = smoothstep(kind === 'death' ? -0.06 : -0.04, kind === 'death' ? 0.08 : 0.12, age);
  // Loop the defuse hold, and keep the airborne pose until the flag clears.
  const apply = (clip: PlayerClip, amount: number) => {
    const phase = clip.duration > 0 ? age / clip.duration : 0;
    const time = kind === 'defuse' ? phase % 1 : Math.min(phase, kind === 'jump' ? 0.82 : 1);
    accumulate(buffers, clip.pose, time * (clip.pose.frames - 1), amount * enter);
  };
  const share = standing === undefined ? 1 : crouching === undefined ? 0 : duck;
  if (standing !== undefined) apply(standing, 1 - share);
  if (crouching !== undefined) apply(crouching, share);
  return enter;
}

/** Rotate in model space, converting to the bone's parent coordinates before applying. */
function aim(buffers: PoseBuffers, pitch: number, yaw: number): void {
  const { rig, q, t, s, wq, wt, ws } = buffers;
  const spine = rig.index.get('spine_0');
  if (spine === undefined || (pitch === 0 && yaw === 0)) return;
  const parent = rig.parents[spine]!;
  const axis = (x: number, y: number, z: number, angle: number) => {
    const sin = Math.sin(angle / 2);
    let dx = x * sin; let dy = y * sin; let dz = z * sin;
    if (parent >= 0) {
      // Rotate the model axis by the inverse of the parent's model-space orientation.
      const px = -wq[parent * 4]!; const py = -wq[parent * 4 + 1]!; const pz = -wq[parent * 4 + 2]!;
      const pw = wq[parent * 4 + 3]!;
      const cx = 2 * (py * dz - pz * dy); const cy = 2 * (pz * dx - px * dz); const cz = 2 * (px * dy - py * dx);
      dx += pw * cx + py * cz - pz * cy;
      dy += pw * cy + pz * cx - px * cz;
      dz += pw * cz + px * cy - py * cx;
    }
    const at = spine * 4;
    multiplyQuaternion(dx, dy, dz, Math.cos(angle / 2), q[at]!, q[at + 1]!, q[at + 2]!, q[at + 3]!, q, at);
  };
  const radians = Math.PI / 180;
  // Positive game pitch points toward the ground; the body's forward axis is +X.
  const down = Math.max(-70, Math.min(70, pitch)) * radians * 0.82;
  const turn = yaw * radians;
  axis(0, 1, 0, down);
  axis(0, 0, 1, turn);
  compose(rig.parents, rig.bones, t, q, s, wt, wq, ws, null);
  // The CS2 weapon transform branches off at the pelvis. Follow the same
  // aim rotation about the torso even when the rig does not parent it there.
  const sx = wt[spine * 3]!; const sy = wt[spine * 3 + 1]!; const sz = wt[spine * 3 + 2]!;
  const cd = Math.cos(down); const sd = Math.sin(down);
  const ct = Math.cos(turn); const st = Math.sin(turn);
  const dp = Math.sin(down / 2); const dw = Math.cos(down / 2);
  const tp = Math.sin(turn / 2); const tw = Math.cos(turn / 2);
  for (const bone of rig.detachedWeaponBones) {
    const p = bone * 3; const at = bone * 4;
    const x = wt[p]! - sx; const y = wt[p + 1]! - sy; const z = wt[p + 2]! - sz;
    const leaned = x * cd + z * sd;
    wt[p] = sx + leaned * ct - y * st;
    wt[p + 1] = sy + leaned * st + y * ct;
    wt[p + 2] = sz - x * sd + z * cd;
    multiplyQuaternion(-tp * dp, tw * dp, tp * dw, tw * dw, wq[at]!, wq[at + 1]!, wq[at + 2]!, wq[at + 3]!, wq, at);
  }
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
      // Copy into the reused buffers without allocating a typed view per bone.
      const { wt: sourceT, wq: sourceQ, ws: sourceS } = source!;
      const fromT = matched * 3, toT = bone * 3;
      const fromQ = matched * 4, toQ = bone * 4;
      wt[toT] = sourceT[fromT]!;
      wt[toT + 1] = sourceT[fromT + 1]!;
      wt[toT + 2] = sourceT[fromT + 2]!;
      wq[toQ] = sourceQ[fromQ]!;
      wq[toQ + 1] = sourceQ[fromQ + 1]!;
      wq[toQ + 2] = sourceQ[fromQ + 2]!;
      wq[toQ + 3] = sourceQ[fromQ + 3]!;
      ws[bone] = sourceS[matched]!;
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
  for (let column = 0; column < 16; column += 4) {
    const x = b[from + column]!, y = b[from + column + 1]!, z = b[from + column + 2]!, w = b[from + column + 3]!;
    const dest = at + column;
    out[dest] = a[0]! * x + a[4]! * y + a[8]! * z + a[12]! * w;
    out[dest + 1] = a[1]! * x + a[5]! * y + a[9]! * z + a[13]! * w;
    out[dest + 2] = a[2]! * x + a[6]! * y + a[10]! * z + a[14]! * w;
    out[dest + 3] = a[3]! * x + a[7]! * y + a[11]! * z + a[15]! * w;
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

/** A prop's placement in the player's model space, `world(bone) x attach`. */
export function weaponMatrix(buffers: PoseBuffers, attach: ArrayLike<number>, out: Float32Array, bone = buffers.rig.wpn): boolean {
  if (bone < 0) return false;
  transformMatrix(buffers.wt, buffers.wq, buffers.ws, bone, buffers.matrix);
  multiplyMatrix(buffers.matrix, attach, 0, out, 0);
  return true;
}

/** An attachment's center in the posed figure's own Source coordinates. */
export function bonePosition(buffers: PoseBuffers, name: string, model: SkinnedModel, modelBone?: string): [number, number, number] {
  const posedModelBone = modelBone === undefined ? -1 : model.skeleton.bones.indexOf(modelBone);
  const [transforms, index] = posedModelBone >= 0
    ? [buffers.mt, posedModelBone]
    : [buffers.wt, buffers.rig.index.get(name) ?? 0];
  return [transforms[index * 3]!, transforms[index * 3 + 1]!, transforms[index * 3 + 2]!];
}
