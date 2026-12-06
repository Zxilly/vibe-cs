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
  NativeActionClip, NativePlayerKit, PlayerClip, PlayerDelta, PlayerKitSkeleton, PlayerMotion as ClipMotion,
  PlayerPose, PlayerPoseTrack, PlayerSkeleton, PoseClass, SkinnedModel, WeaponActionClip,
} from '../../data/playerAssetBinary';
import type { ReplayFrameRecord, ReplayPlayerRecord } from '../../shared/desktop/dto';
import type { ReplayRagdoll } from '../../shared/desktop/generated/ReplayRagdoll';
import { frameIndexAtTick, type ReplaySlice } from '../map/replayModel';
import {
  createRagdollRig, ragdollImpact, RAGDOLL_SECONDS, sampleRagdoll, simulateRagdoll,
  type RagdollClock, type RagdollHitZone, type RagdollPoint, type RagdollRig, type RagdollSurfaceQuery, type RagdollTrajectory, type SettledCorpse,
} from './playerRagdoll';

type Gait = 'walk' | 'run' | 'crouch';
const DIRECTIONS = ['n', 'ne', 'e', 'se', 's', 'sw', 'w', 'nw'] as const;
const GAITS = ['walk', 'run', 'crouch'] as const;

const POSE_BONES = {
  wpn: 'wpn',
  wpnPrefix: 'wpn',
  pelvis: 'pelvis',
  spine0: 'spine_0',
  spine1: 'spine_1',
  spine2: 'spine_2',
  spine3: 'spine_3',
  neck0: 'neck_0',
  head0: 'head_0',
  armUpperL: 'arm_upper_l',
  armLowerL: 'arm_lower_l',
  handL: 'hand_l',
  armUpperR: 'arm_upper_r',
  armLowerR: 'arm_lower_r',
  handR: 'hand_r',
  legUpperL: 'leg_upper_l',
  legLowerL: 'leg_lower_l',
  ankleL: 'ankle_l',
  legUpperR: 'leg_upper_r',
  legLowerR: 'leg_lower_r',
  ankleR: 'ankle_r',
} as const;

const POSE_ITEM_IDS = {
  dualBerettas: 2,
  aug: 8,
  awp: 9,
  g3sg1: 11,
  m249: 14,
  mac10: 17,
  p90: 19,
  mp5sd: 23,
  ump45: 24,
  xm1014: 25,
  bizon: 26,
  negev: 28,
  sawedOff: 29,
  mp7: 33,
  mp9: 34,
  nova: 35,
  scar20: 38,
  sg553: 39,
  ssg08: 40,
  knifeGold: 41,
  knifeCt: 42,
  flashbang: 43,
  heGrenade: 44,
  smokeGrenade: 45,
  molotov: 46,
  decoy: 47,
  incendiary: 48,
  c4: 49,
  healthshot: 57,
  knifeT: 59,
  revolver: 64,
  customKnifeMin: 500,
  customKnifeMax: 600,
} as const;

const WEAPON_CLIP_BRANCH = {
  idle: 'idle',
  idleSlideBack: 'idle_slide_back',
  ironsightFidget: 'ironsight_fidget',
  ironsightShoot: 'ironsight_shoot',
  shoot: 'shoot',
  shootAlt: 'shoot_alt',
  shootEmpty: 'shoot_empty',
  prepareShoot: 'prepare_shoot',
  inject: 'inject',
  draw: 'draw',
  drawCrouch: 'draw_crouch',
  boltAction: 'bolt_action',
  reload: 'reload',
  reloadEmpty: 'reload_empty',
  reloadEmptyCrouch: 'reload_empty_crouch',
  reloadSilent: 'reload_silent',
  reloadStart: 'reload_start',
  reloadLoop: 'reload_loop',
  reloadEnd: 'reload_end',
  silencerAttach: 'silencer_attach',
  silencerDetach: 'silencer_detach',
  plant: 'plant',
  pullpin: 'pullpin',
  pullpinCrouch: 'pullpin_crouch',
  throwOverhand: 'throw_overhand',
  throwUnderhand: 'throw_underhand',
  crouchThrowFar: 'crouch_throw_far',
  crouchThrowNear: 'crouch_throw_near',
  throwChargeLow: 'throwcharge_low',
  throwChargeMid: 'throwcharge_mid',
  throwChargeHigh: 'throwcharge_high',
  backstab: 'backstab',
  frontstab: 'frontstab',
  frontswing: 'frontswing',
  backstabCrouching: 'backstab_crouching',
  frontstabCrouching: 'frontstab_crouching',
  heavyBackstab: 'heavy_backstab',
  heavyHit: 'heavy_hit',
  heavyMiss: 'heavy_miss',
  lightHit: 'light_hit',
  lightMiss: 'light_miss',
} as const;

const CLIP_EVENT_NAME = {
  dropMag: 'WPN_DROP_MAG',
  addAmmo: 'WPN_RELOAD_ADD_AMMO',
  reloadLoop: 'WPN_RELOAD_LOOP',
  reloadMaxLoop: 'WPN_RELOAD_MAX_LOOP',
  reloadOutro: 'WPN_RELOAD_OUTRO',
  reloadStageEnd: 'WPN_RELOAD_STAGE_END',
  secondaryIdKey: 'm_secondaryID',
  attachmentPoint0Key: 'm_attachmentPoint0',
  shellEjectAttachment: 'shell_eject',
} as const;

const POSE_CONFIG = {
  /** Horizontal speeds in units per second: standing below the first, only the gait from the second. */
  moveStart: 10,
  moveFull: 50,
  /** Neighbouring frames further apart are a teleport, as `interpolateReplayFrame` treats them. */
  maxStep: 512,
  /** Held when a weapon is unknown or the hands are empty. */
  emptyHanded: 'knife' as PoseClass,
  magazineLifetime: 10,
  rifleSightProfileCancel: { y: 2.5, z: 1.5 },
  flashThreshold: 0.1,
  airborneRiseThreshold: 140,
  crouchThreshold: 0.5,
  hitDirection: {
    frontDeg: 45,
    rearDeg: 135,
  },
  hitgroup: {
    head: 1,
    stomach: 3,
    leftLeg: 6,
    rightLeg: 7,
  },
  knife: {
    heavyDamageThreshold: 55,
    hurtWindowSeconds: 0.1,
  },
  death: {
    observedMaxDistance: 128,
    headImpulseStrength: 115,
    bodyImpulseStrength: 82,
    headImpulseUpZ: 12,
    fallbackBackwardImpulse: -60,
    impactDirMinLength: 0.01,
    airborneFloorDrop: 40,
    corpseOverlapBufferSeconds: 0.25,
  },
  bodyYaw: {
    standingDeadzoneDeg: 2,
    standingTurnThresholdDeg: 32,
    standingFollowDegPerSec: 220,
    movingFollowDegPerSec: 480,
    maxLeadDeg: 55,
  },
  ladder: {
    cycleDistance: 64,
    fastSpeedThreshold: 100,
    enterStartSeconds: -0.02,
    enterEndSeconds: 0.10,
    branches: ['facing_slow', 'facing_fast', 'facing_crouch', 'back_slow', 'back_fast', 'back_crouch'] as const,
  },
  stance: {
    enterStartSeconds: -0.04,
    enterEndSeconds: 0.12,
    jumpHoldPhase: 0.82,
  },
  flinchMaxAgeSeconds: 1,
  aim: {
    maxPitchDeg: 70,
    singleBonePitchWeight: 0.82,
    gripPitchScale: 0.82,
    chain: [
      [POSE_BONES.spine0, 0.30, 0.40],
      [POSE_BONES.spine1, 0.22, 0.25],
      [POSE_BONES.spine2, 0.18, 0.20],
      [POSE_BONES.spine3, 0.12, 0.15],
      [POSE_BONES.neck0, 0.10, 0.08],
      [POSE_BONES.head0, 0.08, 0.06],
    ] as const satisfies readonly (readonly [string, number, number])[],
  },
  reload: {
    fallbackPistolDropPhase: 0.16,
    fallbackRifleDropPhase: 0.24,
    defaultBoltOffsetPhase: 0.375,
  },
  throwCharge: {
    lowThreshold: 0.25,
    midThreshold: 0.75,
  },
} as const;

interface ClassClips {
  readonly idle: PlayerClip;
  readonly idleCrouch: PlayerClip;
  /** Eight per gait in `DIRECTIONS` order; null where the kit has none of that gait for the class. */
  readonly gaits: Readonly<Record<Gait, readonly PlayerClip[] | null>>;
  readonly walkSpeed: number | null;
  readonly runSpeed: number | null;
  readonly strides: Readonly<Record<Gait, number | null>>;
  readonly takeoff: NativeActionClip | undefined;
  readonly land: NativeActionClip | undefined;
  readonly ladder: readonly (NativeActionClip | undefined)[];
}

/** A kit prepared for posing; one per kit. */
export interface PoseRig {
  readonly kit: NativePlayerKit;
  readonly bones: number;
  readonly parents: readonly number[];
  /** By lower case bone name. */
  readonly index: ReadonlyMap<string, number>;
  /** 1 where a weapon's additive frame still applies while moving. */
  readonly upper: Float32Array;
  /** Flinch over the head/neck while both hands remain on the weapon. */
  readonly armedFlinch: Float32Array;
  readonly detachedWeaponBones: readonly number[];
  /** The bone a weapon is merged on; -1 when the skeleton has none. */
  readonly wpn: number;
  readonly classes: ReadonlyMap<PoseClass, ClassClips>;
  readonly actions: ReadonlyMap<PoseClass, ReadonlyMap<ClipMotion, PlayerClip>>;
  readonly nativeActions: ReadonlyMap<string, NativeActionClip>;
  readonly weaponActions: ReadonlyMap<number, WeaponActions>;
  readonly held: ReadonlyMap<number, Held>;
  readonly empty: Held;
  readonly aimChain: readonly { bone: number; pitch: number; yaw: number }[];
  readonly ragdoll: RagdollRig | null;
}

interface WeaponActions {
  readonly fire: NativeActionClip | null;
  readonly reload: StancedReload | null;
  readonly world: ReadonlyMap<string, NativeActionClip>;
  readonly view: ReadonlyMap<string, NativeActionClip>;
}

interface StancedReload {
  readonly stand: NativeActionClip;
  readonly crouch: NativeActionClip;
}

// Model-space WPN displacement from native idle to ironsight_fidget in the installed clips.
const RIFLE_SIGHT_SHIFT = {
  [POSE_ITEM_IDS.aug]: [1.3662, 3.6318, 0.0043],
  [POSE_ITEM_IDS.sg553]: [0.0699, 5.2019, 1.1901],
} as const;

type SightRifleItem = keyof typeof RIFLE_SIGHT_SHIFT;

function bindRifleSight(view: Map<string, NativeActionClip>, skeleton: PlayerKitSkeleton, item: SightRifleItem): void {
  const branches = [
    [WEAPON_CLIP_BRANCH.ironsightFidget, WEAPON_CLIP_BRANCH.idle],
    [WEAPON_CLIP_BRANCH.ironsightShoot, WEAPON_CLIP_BRANCH.shoot],
  ] as const;
  for (const [branch, source] of branches) {
    const clip = view.get(source);
    if (view.has(branch) || clip === undefined || clip.additive) continue;
    // VPKT v3 currently contains the hip clips. Move the whole grip together,
    // including both arms, while retaining authored movement of weapon joints.
    const translations = clip.pose.translations.slice();
    const [x, y, z] = RIFLE_SIGHT_SHIFT[item];
    const { y: cancelY, z: cancelZ } = POSE_CONFIG.rifleSightProfileCancel;
    const bones = skeleton.parents.length;
    for (let frame = 0; frame < clip.frames; frame++) {
      for (let bone = 0; bone < bones; bone++) {
        if (skeleton.parents[bone] !== -1) continue;
        const at = (frame * bones + bone) * 3;
        // Cancel the classic profile's +2.5 right and -1.5 up in eye space.
        translations[at] = translations[at]! + x;
        translations[at + 1] = translations[at + 1]! + y + cancelY;
        translations[at + 2] = translations[at + 2]! + z + cancelZ;
      }
    }
    view.set(branch, { ...clip, name: `${clip.name}#${branch}`, pose: { ...clip.pose, translations } });
  }
}

export function createPoseRig(kit: NativePlayerKit): PoseRig {
  const { bones: names, parents } = kit.skeleton;
  const index = new Map(names.map((name, bone) => [name.toLowerCase(), bone]));
  const upper = new Float32Array(names.length);
  const armedFlinch = new Float32Array(names.length);
  const detachedWeaponBones: number[] = [];
  const inSpine = new Uint8Array(names.length);
  names.forEach((name, bone) => {
    const lower = name.toLowerCase();
    const parent = parents[bone]!;
    armedFlinch[bone] = lower === POSE_BONES.neck0 || lower === POSE_BONES.head0 || armedFlinch[parent] === 1 ? 1 : 0;
    inSpine[bone] = lower === POSE_BONES.spine0 || inSpine[parent] === 1 ? 1 : 0;
    upper[bone] = inSpine[bone] === 1 || lower.startsWith(POSE_BONES.wpnPrefix) || upper[parent] === 1 ? 1 : 0;
    if (upper[bone] === 1 && inSpine[bone] === 0) detachedWeaponBones.push(bone);
  });
  const classes = new Map<PoseClass, ClassClips>();
  const nativeActions = new Map(kit.actionClips.map((clip) => [clip.name, clip]));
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
      takeoff: nativeActions.get(`jump_additive_start_${poseClass}`) ?? nativeActions.get('jump_additive_start'),
      land: nativeActions.get(`jump_additive_land_${poseClass}`) ?? nativeActions.get('jump_additive_land'),
      ladder: POSE_CONFIG.ladder.branches.map((branch) => nativeActions.get(`ladder_${branch}_${poseClass}`)),
    });
  }
  const actions = new Map<PoseClass, Map<ClipMotion, PlayerClip>>();
  for (const clip of kit.clips) {
    if (clip.direction !== null) continue;
    let group = actions.get(clip.poseClass);
    if (group === undefined) { group = new Map(); actions.set(clip.poseClass, group); }
    group.set(clip.motion, clip);
  }
  const weaponActions = new Map<number, WeaponActions>();
  const bind = (actions: ReadonlyMap<string, string>) => new Map([...actions].map(([key, name]) => [key, nativeActions.get(name)!]));
  const held = new Map<number, Held>();
  const stash = (poseClass: PoseClass, delta: string | null): Held => ({
    clips: classes.get(poseClass) ?? classes.values().next().value!, delta: delta === null ? null : kit.deltas.get(delta)!, poseClass,
  });
  for (const [item, { fire, reload, poseClass, delta, worldActions, viewmodelActions }] of kit.weapons) {
    const world = bind(worldActions), view = bind(viewmodelActions);
    if (item === POSE_ITEM_IDS.molotov) bindMolotovThrowTracks(world, view);
    if (item === POSE_ITEM_IDS.aug || item === POSE_ITEM_IDS.sg553) bindRifleSight(view, kit.viewmodelSkeleton, item);
    weaponActions.set(item, {
      fire: fire === null ? null : nativeActions.get(fire)!,
      reload: reload === null ? null : { stand: nativeActions.get(reload.stand)!, crouch: nativeActions.get(reload.crouch)! },
      world, view,
    });
    held.set(item, stash(poseClass, delta));
  }
  const aimChain: { bone: number; pitch: number; yaw: number }[] = POSE_CONFIG.aim.chain.flatMap(([name, pitch, yaw]) => {
    const bone = index.get(name);
    return bone === undefined ? [] : [{ bone, pitch, yaw }];
  });
  // The arms inherit the spine chain, while the neck and head track independently above it.
  if (aimChain.length === 1) aimChain[0] = { bone: aimChain[0]!.bone, pitch: POSE_CONFIG.aim.singleBonePitchWeight, yaw: 1 };
  const bindPose = new SkeletonPose(kit.skeleton);
  bindPose.t.set(kit.skeleton.bind.translations);
  bindPose.q.set(kit.skeleton.bind.rotations);
  bindPose.s.set(kit.skeleton.bind.scales);
  bindPose.compose();
  const ragdoll = createRagdollRig(index, bindPose.wt);
  return {
    kit, bones: names.length, parents, index, upper, armedFlinch, detachedWeaponBones,
    wpn: index.get(POSE_BONES.wpn) ?? -1, classes, actions, nativeActions, weaponActions, held,
    empty: stash(POSE_CONFIG.emptyHanded, null), aimChain, ragdoll,
  };
}

function bindMolotovThrowTracks(world: Map<string, NativeActionClip>, view: ReadonlyMap<string, NativeActionClip>): void {
  const branches = [
    [WEAPON_CLIP_BRANCH.throwOverhand, WEAPON_CLIP_BRANCH.throwOverhand],
    [WEAPON_CLIP_BRANCH.throwUnderhand, WEAPON_CLIP_BRANCH.throwUnderhand],
    [WEAPON_CLIP_BRANCH.crouchThrowFar, WEAPON_CLIP_BRANCH.throwOverhand],
    [WEAPON_CLIP_BRANCH.crouchThrowNear, WEAPON_CLIP_BRANCH.throwUnderhand],
  ] as const;
  for (const [branch, stance] of branches) {
    const primary = world.get(branch);
    if (primary === undefined) continue;
    // The bottle/lighter hierarchy shares no moving joints with the HE. Use
    // the Molotov's own weapon-only tracks under the shared world body pose.
    const tracks = view.get(stance)?.secondary.filter((track) => findSecondary(primary, track.skeletonId) === null);
    if (!tracks?.length) continue;
    const { name, skeletonId, frames, duration, fps, additive, events } = primary;
    world.set(branch, { name, skeletonId, frames, duration, fps, additive, events,
      get pose() { return primary.pose; }, secondary: [...primary.secondary, ...tracks] });
  }
}

interface Held {
  readonly clips: ClassClips;
  readonly delta: PlayerDelta | null;
  readonly poseClass: PoseClass;
}

const clipsForClass = (rig: PoseRig, poseClass: PoseClass): ClassClips =>
  rig.classes.get(poseClass) ?? rig.classes.values().next().value!;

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
  readonly episodeStart: Float64Array;
  readonly ladderDistance: Float64Array;
  readonly ladderSpeed: Float32Array;
  readonly weaponFires: readonly WeaponFire[];
  readonly weaponStates: readonly WeaponState[];
  readonly magazineDrops: readonly MagazineDrop[];
  readonly hurts: readonly HitCue[];
  readonly deaths: readonly DeathEpisode[];
  readonly throws: readonly ThrowCue[];
  readonly knifeCues: readonly KnifeCue[];
}

export type PlayerMotion = ReadonlyMap<string, PlayerTrack>;

export type MagazineKind = 'rifle' | 'pistol' | 'smg' | 'sniper' | 'box' | 'p90';

export interface MagazineDrop {
  readonly tick: number;
  readonly item: number;
  readonly kind: MagazineKind;
  readonly bone: string | undefined;
}

export const MAGAZINE_LIFETIME = POSE_CONFIG.magazineLifetime;
const SMG_MAGAZINES: ReadonlySet<number> = new Set([
  POSE_ITEM_IDS.mac10, POSE_ITEM_IDS.mp5sd, POSE_ITEM_IDS.ump45, POSE_ITEM_IDS.bizon, POSE_ITEM_IDS.mp7, POSE_ITEM_IDS.mp9,
]);
const SNIPER_MAGAZINES: ReadonlySet<number> = new Set([
  POSE_ITEM_IDS.awp, POSE_ITEM_IDS.g3sg1, POSE_ITEM_IDS.scar20, POSE_ITEM_IDS.ssg08,
]);

export interface MotionSample {
  vx: number;
  vy: number;
  cycles: number;
}

const ACTIONS = ['turnLeft', 'turnRight', 'jump', 'land', 'ladder', 'plant', 'defuse', 'flashed', 'death'] as const;
type Action = typeof ACTIONS[number];
interface ActionSample {
  kind: Action;
  age: number;
  phase?: number | undefined;
  speed?: number | undefined;
}
export interface FigureMotion {
  bodyYaw: number;
  action: ActionSample | null;
  death?: DeathEpisode | undefined;
  flinch?: { clip: string; age: number } | undefined;
}

export class FigureMotionScratch {
  readonly result: FigureMotion = { bodyYaw: 0, action: null };
  readonly action: ActionSample = { kind: 'death', age: 0 };
  readonly flinch = { clip: '', age: 0 };
}

type WeaponFire = NonNullable<ReplayFrameRecord['weapon_fires']>[number];
export type PlayerReplayEvents = Pick<ReplaySlice, 'hurtEvents' | 'deathEvents' | 'grenadeThrowEvents'>;
type HurtEvent = PlayerReplayEvents['hurtEvents'][number];
type DeathEvent = PlayerReplayEvents['deathEvents'][number];
type Direction = 'front' | 'rear' | 'left' | 'right';
interface HitCue { readonly tick: number; readonly clip: string }
export interface DeathEpisode {
  readonly tick: number;
  readonly launchFrame: number;
  readonly player: ReplayPlayerRecord;
  readonly origin: RagdollPoint;
  readonly groundZ: number;
  readonly hitZone: RagdollHitZone;
  readonly impulse: RagdollPoint;
  readonly velocityZ: number;
  readonly ragdoll: ReplayRagdoll | undefined;
}
interface ThrowCue { readonly tick: number; readonly item: number; readonly strength: number | null }
interface KnifeCue { readonly tick: number; readonly item: number; readonly heavy: boolean; readonly hit: boolean; readonly back: boolean }
const THROW_ITEMS = {
  flash: POSE_ITEM_IDS.flashbang,
  he: POSE_ITEM_IDS.heGrenade,
  smoke: POSE_ITEM_IDS.smokeGrenade,
  molotov: POSE_ITEM_IDS.molotov,
  decoy: POSE_ITEM_IDS.decoy,
  incendiary: POSE_ITEM_IDS.incendiary,
} as const;
const isKnife = (item: number) => item === POSE_ITEM_IDS.knifeGold || item === POSE_ITEM_IDS.knifeCt
  || item === POSE_ITEM_IDS.knifeT || (item >= POSE_ITEM_IDS.customKnifeMin && item < POSE_ITEM_IDS.customKnifeMax);
const isGrenade = (item: number) => item >= POSE_ITEM_IDS.flashbang && item <= POSE_ITEM_IDS.incendiary;

interface WeaponState {
  readonly tick: number;
  readonly item: number | null;
  readonly entity: number | null;
  readonly fireSince: number;
  readonly drawStart: number | null;
  readonly reloadStart: number | null;
  readonly reloadEmpty: boolean;
  readonly silencer: boolean | null;
  readonly silencerStart: number | null;
  readonly boltStart: number | null;
  readonly plantStart: number | null;
  readonly fireStart: number | null;
  readonly firePressed: boolean;
  readonly secondaryFire: boolean;
  readonly secondaryStart: number | null;
  readonly pinStart: number | null;
  readonly strength: number | null;
  readonly ammo: number | null;
}

export interface WeaponActionSample {
  kind: 'fire' | 'reload' | 'native' | 'weapon';
  age: number;
  remaining?: number | undefined;
  clip?: NativeActionClip | undefined;
  reload?: StancedReload | undefined;
  hold?: boolean | undefined;
}

function actionOf(player: ReplayFrameRecord['players'][number], turn: number, rise: number): Action | null {
  if (!player.alive) return 'death';
  const motion = player.motion;
  if (motion?.on_ladder) return 'ladder';
  if (motion?.defusing) return 'defuse';
  if (motion?.planting) return 'plant';
  if ((motion?.flash_remaining ?? 0) > POSE_CONFIG.flashThreshold) return 'flashed';
  // New replays carry the grounded flag. When the packet omitted it use only
  // a fast rise, so ordinary steps and slopes do not become jump poses.
  if (motion?.airborne ?? rise > POSE_CONFIG.airborneRiseThreshold) return 'jump';
  return turn === 0 ? null : turn > 0 ? 'turnLeft' : 'turnRight';
}

function withinStep(dx: number, dy: number, dz: number): boolean {
  // A displacement within half the radius on every axis is inside the sphere.
  const half = POSE_CONFIG.maxStep / 2;
  return (Math.abs(dx) <= half && Math.abs(dy) <= half && Math.abs(dz) <= half) ||
    Math.hypot(dx, dy, dz) <= POSE_CONFIG.maxStep;
}

function appendEvent<T>(index: Map<string, T[]>, id: string, event: T): void {
  let events = index.get(id);
  if (events === undefined) { events = []; index.set(id, events); }
  events.push(event);
}

function hitDirection(victim: ReplayFrameRecord['players'][number] | undefined, attacker: ReplayFrameRecord['players'][number] | undefined): Direction {
  if (victim === undefined || attacker === undefined || victim.id === attacker.id) return 'front';
  const azimuth = Math.atan2(attacker.position[1] - victim.position[1], attacker.position[0] - victim.position[0]) * 180 / Math.PI;
  const direction = angleDelta(victim.yaw, azimuth);
  if (Math.abs(direction) <= POSE_CONFIG.hitDirection.frontDeg) return 'front';
  if (Math.abs(direction) >= POSE_CONFIG.hitDirection.rearDeg) return 'rear';
  return direction > 0 ? 'left' : 'right';
}

function indexCombat(
  frames: readonly ReplayFrameRecord[], players: ReadonlyMap<string, readonly (ReplayFrameRecord['players'][number] | undefined)[]>,
  fires: ReadonlyMap<string, readonly WeaponFire[]>, tickRate: number, events?: PlayerReplayEvents,
) {
  const hurts = new Map<string, HitCue[]>();
  const deaths = new Map<string, DeathEvent[]>();
  const throws = new Map<string, ThrowCue[]>();
  const knives = new Map<string, KnifeCue[]>();
  const hitSource = (event: HurtEvent | DeathEvent, index: number) =>
    event.attacker_player_id === null ? undefined : players.get(event.attacker_player_id)?.[index];
  for (const [id, shots] of fires) {
    for (const shot of shots) {
      if (!isKnife(shot.weapon_item)) continue;
      const input = players.get(id)?.[frameIndexAtTick(frames, shot.tick)]?.input;
      appendEvent(knives, id, { tick: shot.tick, item: shot.weapon_item, heavy: input?.secondary_fire === true, hit: false, back: false });
    }
  }
  for (const event of events?.hurtEvents ?? []) {
    const frame = frameIndexAtTick(frames, event.tick);
    const victim = players.get(event.victim_player_id)?.[frame];
    const attacker = hitSource(event, frame);
    const direction = hitDirection(victim, attacker);
    const { hitgroup, knife } = POSE_CONFIG;
    const region = event.headshot || event.hitgroup === hitgroup.head ? 'head'
      : event.hitgroup === hitgroup.stomach || event.hitgroup === hitgroup.leftLeg || event.hitgroup === hitgroup.rightLeg ? 'stomach' : 'chest';
    const variant = direction === 'front' || region === 'stomach' && direction !== 'rear' ? '' : `_${direction}`;
    appendEvent(hurts, event.victim_player_id, { tick: event.tick, clip: `flinch_${region}${variant}` });
    const id = event.attacker_player_id;
    const item = attacker?.weapon_item ?? null;
    if (id === null || item === null || !isKnife(item)) continue;
    const cues = knives.get(id);
    const index = cues === undefined ? -1 : latestAtTick(cues, event.tick);
    const shot = cues?.[index];
    const back = direction === 'rear';
    // Secondary attack is available only for some recordings. Large damage
    // without that input is evidence of a heavy hit, including a backstab.
    const heavy = attacker?.input?.secondary_fire === true || event.damage >= knife.heavyDamageThreshold;
    if (shot?.item === item && event.tick - shot.tick <= tickRate * knife.hurtWindowSeconds) {
      cues![index] = { ...shot, heavy, hit: true, back };
    } else {
      // The current producer filters knife weapon_fire. A hurt with a
      // matching active knife still provides an exact observed attack tick.
      appendEvent(knives, id, { tick: event.tick, item, heavy, hit: true, back });
      if (cues !== undefined && index + 1 < cues.length - 1) cues.sort((a, b) => a.tick - b.tick);
    }
  }
  for (const event of events?.deathEvents ?? []) {
    appendEvent(deaths, event.victim_player_id, event);
  }
  for (const event of events?.grenadeThrowEvents ?? []) {
    appendEvent(throws, event.player_id, { tick: event.tick, item: THROW_ITEMS[event.kind], strength: event.strength });
  }
  return { hurts, deaths, throws, knives };
}

function deathEpisodes(
  frames: readonly ReplayFrameRecord[], players: readonly (ReplayPlayerRecord | undefined)[],
  allPlayers: ReadonlyMap<string, readonly (ReplayPlayerRecord | undefined)[]>,
  events: readonly DeathEvent[], tickRate: number, moving: Uint8Array,
): DeathEpisode[] {
  const deaths: DeathEpisode[] = [];
  let eventIndex = 0, grounded = -1;
  const add = (tick: number, launchFrame: number, frame: number, event?: DeathEvent) => {
    const player = players[launchFrame] ?? players[frame];
    if (player === undefined) return;
    const [x, y, z] = player.position;
    const observed = players[frame];
    const dt = (tick - frames[launchFrame]!.tick) / tickRate;
    const interpolation = moving[launchFrame] === 1 ? players[launchFrame + 1] : undefined;
    let origin: RagdollPoint = player.position;
    const { death: deathCfg, hitgroup } = POSE_CONFIG;
    if (observed !== undefined && !observed.alive
      && Math.hypot(observed.position[0] - x, observed.position[1] - y, observed.position[2] - z) <= deathCfg.observedMaxDistance) {
      origin = observed.position;
    } else if (interpolation !== undefined) {
      const t = clamp01(dt * tickRate / (frames[launchFrame + 1]!.tick - frames[launchFrame]!.tick));
      origin = [x + (interpolation.position[0] - x) * t, y + (interpolation.position[1] - y) * t,
        z + (interpolation.position[2] - z) * t];
    }
    const ragdoll = event?.ragdoll ?? undefined;
    origin = ragdoll?.ragdoll_origin ?? ragdoll?.victim_position ?? origin;
    const hitZone = event?.headshot || event?.hitgroup === hitgroup.head ? 'head' : event?.hitgroup === hitgroup.stomach ? 'stomach' : 'chest';
    const attacker = event?.attacker_player_id == null ? undefined : allPlayers.get(event.attacker_player_id)?.[frame];
    const from = ragdoll?.attacker_position ?? attacker?.position ?? origin;
    const to = ragdoll?.impact_position ?? origin;
    const dx = to[0] - from[0], dy = to[1] - from[1];
    const length = Math.hypot(dx, dy);
    const strength = hitZone === 'head' ? deathCfg.headImpulseStrength : deathCfg.bodyImpulseStrength;
    const yaw = player.yaw * Math.PI / 180;
    const impulse: RagdollPoint = length > deathCfg.impactDirMinLength
      ? [strength * dx / length, strength * dy / length, hitZone === 'head' ? deathCfg.headImpulseUpZ : 0]
      : [deathCfg.fallbackBackwardImpulse * Math.cos(yaw), deathCfg.fallbackBackwardImpulse * Math.sin(yaw), 0];
    const previous = moving[launchFrame - 1] === 1 ? players[launchFrame - 1] : undefined;
    const velocityZ = previous !== undefined && player.motion?.airborne === true
      ? (z - previous.position[2]) * tickRate / (frames[launchFrame]!.tick - frames[launchFrame - 1]!.tick) : 0;
    const floor = player.motion?.airborne !== true ? origin[2]
      : grounded >= 0 && tick - frames[grounded]!.tick <= tickRate ? players[grounded]!.position[2] : origin[2] - deathCfg.airborneFloorDrop;
    deaths.push({ tick, launchFrame, player, origin, groundZ: floor, hitZone, impulse, velocityZ, ragdoll });
  };
  for (let frame = 0; frame < frames.length; frame++) {
    const tick = frames[frame]!.tick;
    const player = players[frame], previous = players[frame - 1];
    if (player?.alive && (!previous?.alive || moving[frame - 1] !== 1)) grounded = -1;
    if (player?.alive && player.motion?.airborne !== true) grounded = frame;
    let exact = false;
    for (let event = events[eventIndex]; event !== undefined && event.tick <= tick; event = events[++eventIndex]) {
      if (event.tick < frames[0]!.tick) continue;
      const launch = previous?.alive && (event.tick < tick || !player?.alive) ? frame - 1 : frame;
      add(event.tick, launch, event.tick === tick ? frame : launch, event);
      exact = true;
    }
    if (player !== undefined && !player.alive && previous?.alive && !exact
      && tick - frames[frame - 1]!.tick <= tickRate && deaths.at(-1)?.tick !== frames[frame - 1]!.tick) {
      add(tick, frame - 1, frame);
    }
  }
  return deaths;
}

/** Every player's gait phase and velocity over the frames; computed once when the frames or the kit change. */
export function playerMotion(rig: PoseRig, frames: readonly ReplayFrameRecord[], tickRate: number, events?: PlayerReplayEvents): PlayerMotion {
  const count = frames.length;
  const samples = new Map<string, Array<ReplayFrameRecord['players'][number] | undefined>>();
  const weaponFires = new Map<string, WeaponFire[]>();
  const items = new Set<number>();
  frames.forEach((frame, index) => {
    for (const player of frame.players) {
      if (player.weapon_item !== null) items.add(player.weapon_item);
      let own = samples.get(player.id);
      if (own === undefined) { own = Array.from<ReplayPlayerRecord | undefined>({ length: count }); samples.set(player.id, own); }
      own[index] = player;
    }
    for (const fire of frame.weapon_fires ?? []) {
      let own = weaponFires.get(fire.player_id);
      if (own === undefined) { own = []; weaponFires.set(fire.player_id, own); }
      own.push(fire);
    }
  });
  prepareWorldActions(rig, items);
  const motion = new Map<string, PlayerTrack>();
  const secondsBetween = new Float64Array(count);
  for (let i = 1; i < count; i += 1) secondsBetween[i] = (frames[i]!.tick - frames[i - 1]!.tick) / tickRate;
  const segmentX = new Float64Array(count);
  const segmentY = new Float64Array(count);
  const emptyClips = clipsForClass(rig, POSE_CONFIG.emptyHanded);
  const combat = indexCombat(frames, samples, weaponFires, tickRate, events);
  for (const [id, players] of samples) {
    const cycles = new Float64Array(count);
    const vx = new Float32Array(count);
    const vy = new Float32Array(count);
    const moving = new Uint8Array(count);
    const ladderDistance = new Float64Array(count);
    const ladderSpeed = new Float32Array(count);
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
      ladderDistance[index + 1] = player.motion?.on_ladder && next.motion?.on_ladder ? ladderDistance[index]! + dz : 0;
      if (player.motion?.on_ladder) ladderSpeed[index] = dz / seconds;
      segmentX[index] = dx / seconds;
      segmentY[index] = dy / seconds;
      if (dx === 0 && dy === 0) continue;
      if (item !== player.weapon_item) {
        item = player.weapon_item;
        clips = item === null ? emptyClips : clipsForClass(rig, rig.kit.weapons.get(item)?.poseClass ?? POSE_CONFIG.emptyHanded);
      }
      const distance = Math.hypot(dx, dy);
      const duck = smoothstep(0, 1, (Math.fround(player.duck) + Math.fround(next.duck)) / 2);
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
    const episodeStart = new Float64Array(count);
    const weaponStates: WeaponState[] = [];
    let weapon: WeaponState | undefined;
    let turn = 0;
    for (let index = 0; index < count; index += 1) {
      const player = players[index];
      const previous = players[index - 1];
      const tick = frames[index]!.tick;
      const dt = previous === undefined ? 0 : secondsBetween[index]!;
      const pawn = player?.motion?.pawn_entity ?? null;
      const previousPawn = previous?.motion?.pawn_entity ?? null;
      const deadGap = player?.alive === false && previous?.alive === false;
      const continuous = dt > 0 && (dt <= 1 || deadGap) && (pawn === previousPawn || pawn === null || previousPawn === null)
        && (!player?.alive || !previous!.alive || moving[index - 1] === 1);
      const newLife = player?.alive && (!continuous || !previous!.alive);
      episodeStart[index] = !continuous || newLife ? tick : episodeStart[index - 1]!;
      const currentItem = player?.alive ? player.weapon_item : null;
      const observedEntity = player?.motion?.active_weapon_entity ?? null;
      const ammo = player?.motion?.active_weapon_ammo ?? null;
      const observedSilencer = player?.motion?.silencer_on ?? null;
      const bolt = player?.motion?.needs_bolt_action === true;
      const planting = currentItem === POSE_ITEM_IDS.c4 && player?.motion?.planting === true;
      const knife = currentItem !== null && isKnife(currentItem);
      const firePressed = (currentItem === POSE_ITEM_IDS.healthshot || currentItem === POSE_ITEM_IDS.revolver || knife) && player?.input?.fire === true;
      const secondaryFire = (currentItem === POSE_ITEM_IDS.revolver || knife) && player?.input?.secondary_fire === true;
      const pin = player?.motion?.pin_pulled === true;
      const strength = player?.motion?.throw_strength ?? null;
      const reloading = currentItem !== null && player?.motion?.reloading === true;
      const sameWeapon = currentItem !== null && continuous && !newLife && weapon?.item === currentItem
        && (weapon.entity === observedEntity || weapon.entity === null || observedEntity === null);
      const entity = observedEntity ?? (sameWeapon ? weapon!.entity : null);
      const silencer = observedSilencer ?? (sameWeapon ? weapon!.silencer : null);
      if (currentItem !== null && (!sameWeapon || entity !== weapon?.entity || ammo !== weapon?.ammo
        || reloading !== (weapon?.reloadStart != null) || pin !== (weapon?.pinStart != null)
        || bolt !== (weapon?.boltStart != null) || silencer !== weapon?.silencer || strength !== weapon?.strength
        || planting !== (weapon?.plantStart != null) || firePressed !== weapon?.firePressed || secondaryFire !== weapon?.secondaryFire)
        || currentItem === null && weapon?.item != null) {
        const reloadStart = reloading ? sameWeapon ? weapon!.reloadStart ?? tick : tick : null;
        const reloadEdge = reloadStart !== null && reloadStart === tick;
        weapon = {
          tick, item: currentItem, entity,
          fireSince: sameWeapon && !reloadEdge ? weapon!.fireSince : tick,
          drawStart: sameWeapon ? weapon!.drawStart : currentItem !== null && previous?.alive && continuous ? tick : null,
          reloadStart, reloadEmpty: reloadEdge ? (sameWeapon ? weapon!.ammo ?? ammo : ammo) === 0 : sameWeapon && weapon!.reloadEmpty,
          silencer, silencerStart: sameWeapon && silencer !== null
            ? weapon!.silencer !== null && weapon!.silencer !== silencer ? tick : weapon!.silencerStart : null,
          boltStart: bolt ? sameWeapon ? weapon!.boltStart ?? tick : tick : null,
          plantStart: planting ? sameWeapon ? weapon!.plantStart ?? tick : tick : null,
          fireStart: firePressed && (!sameWeapon || !weapon!.firePressed) ? tick : sameWeapon ? weapon!.fireStart : null,
          firePressed, secondaryFire,
          secondaryStart: secondaryFire && (!sameWeapon || !weapon!.secondaryFire) ? tick : sameWeapon ? weapon!.secondaryStart : null,
          pinStart: pin ? sameWeapon ? weapon!.pinStart ?? tick : tick : null,
          strength, ammo,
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
        const { standingDeadzoneDeg, standingTurnThresholdDeg, standingFollowDegPerSec, movingFollowDegPerSec, maxLeadDeg } = POSE_CONFIG.bodyYaw;
        const last = bodyYaw[index - 1]!;
        const delta = angleDelta(last, player.yaw);
        const standing = Math.hypot(vx[index]!, vy[index]!) < POSE_CONFIG.moveStart;
        if (standing) {
          turn = Math.abs(delta) < standingDeadzoneDeg ? 0 : Math.abs(delta) > standingTurnThresholdDeg || turn !== 0 ? Math.sign(delta) : 0;
        } else {
          turn = 0;
        }
        const follow = standing ? (turn === 0 ? 0 : standingFollowDegPerSec) : movingFollowDegPerSec;
        const maxStep = follow * dt;
        bodyYaw[index] = player.yaw - Math.max(-maxLeadDeg, Math.min(maxLeadDeg, delta - Math.max(-maxStep, Math.min(maxStep, delta))));
      }
      const rise = continuous && moving[index - 1] === 1 ? (player.position[2] - previous!.position[2]) / dt : 0;
      let action = actionOf(player, turn, rise);
      if (continuous && player.alive && (action === null || action === 'turnLeft' || action === 'turnRight')) {
        const last = ACTIONS[actions[index - 1]! - 1];
        const land = currentItem === null ? rig.empty.clips.land : (rig.held.get(currentItem) ?? rig.empty).clips.land;
        if (last === 'jump' || last === 'land' && (tick - actionStart[index - 1]!) / tickRate < (land?.duration ?? 0)) action = 'land';
      }
      const code = action === null ? 0 : ACTIONS.indexOf(action) + 1;
      actions[index] = code;
      actionStart[index] = continuous && actions[index - 1] === code ? actionStart[index - 1]! : tick;
    }
    const track = { cycles, vx, vy, moving, bodyYaw, actions, actionStart, episodeStart, ladderDistance, ladderSpeed,
      weaponFires: weaponFires.get(id) ?? [], weaponStates, hurts: combat.hurts.get(id) ?? [],
      deaths: deathEpisodes(frames, players, samples, combat.deaths.get(id) ?? [], tickRate, moving),
      throws: combat.throws.get(id) ?? [], knifeCues: combat.knives.get(id) ?? [] };
    motion.set(id, { ...track, magazineDrops: magazineDrops(rig, track, frames, players, tickRate) });
  }
  return motion;
}

/** A player's velocity and gait cycles at a tick, interpolated as its position is. */
export function motionAt(motion: PlayerMotion, frames: readonly ReplayFrameRecord[], playerId: string, tick: number,
  out: MotionSample = { vx: 0, vy: 0, cycles: 0 }): MotionSample {
  const track = motion.get(playerId);
  const index = frameIndexAtTick(frames, tick);
  out.vx = out.vy = 0;
  out.cycles = track?.cycles[index] ?? 0;
  if (track !== undefined && track.moving[index] === 1) {
    const start = frames[index]!.tick;
    const weight = clamp01((tick - start) / (frames[index + 1]!.tick - start));
    out.vx = track.vx[index]! + (track.vx[index + 1]! - track.vx[index]!) * weight;
    out.vy = track.vy[index]! + (track.vy[index + 1]! - track.vy[index]!) * weight;
    out.cycles += (track.cycles[index + 1]! - out.cycles) * weight;
  }
  return out;
}

/** Body direction and action start stay identical when playback jumps straight to this tick. */
export function figureMotionAt(motion: PlayerMotion, frames: readonly ReplayFrameRecord[], playerId: string, tick: number, tickRate: number, yaw: number,
  scratch = new FigureMotionScratch()): FigureMotion {
  const { result, action, flinch } = scratch;
  result.bodyYaw = yaw;
  result.action = null;
  result.death = undefined;
  result.flinch = undefined;
  const track = motion.get(playerId);
  const index = frameIndexAtTick(frames, tick);
  if (track === undefined || index < 0) return result;
  const code = track.actions[index]!;
  const kind = ACTIONS[code - 1];
  const age = (tick - track.actionStart[index]!) / tickRate;
  const deathCue = deathAt(track, index, tick);
  const dead = deathCue !== undefined;
  if (dead || kind !== undefined) {
    action.kind = dead ? 'death' : kind!;
    action.age = dead ? (tick - deathCue.tick) / tickRate : age;
    action.speed = action.phase = undefined;
    result.action = action;
  }
  result.bodyYaw = track.bodyYaw[index]!;
  if (track.moving[index] === 1) {
    const start = frames[index]!.tick;
    const amount = clamp01((tick - start) / (frames[index + 1]!.tick - start));
    result.bodyYaw += angleDelta(result.bodyYaw, track.bodyYaw[index + 1]!) * amount;
    if (kind === 'ladder' && !dead) {
      const speed = track.ladderSpeed[index]!;
      action.speed = speed;
      action.phase = (track.ladderDistance[index]! + speed * (tick - start) / tickRate) / POSE_CONFIG.ladder.cycleDistance;
    }
  }
  if (kind === 'ladder' && !dead && track.moving[index] !== 1) {
    action.speed = track.ladderSpeed[index - 1] ?? 0;
    action.phase = track.ladderDistance[index]! / POSE_CONFIG.ladder.cycleDistance;
  }
  result.death = deathCue;
  if (deathCue !== undefined) result.bodyYaw = track.bodyYaw[deathCue.launchFrame]!;
  const hurt = track.hurts[latestAtTick(track.hurts, tick)];
  const hurtAge = hurt === undefined ? Infinity : (tick - hurt.tick) / tickRate;
  if (!dead && hurt !== undefined && hurt.tick >= track.episodeStart[index]! && hurtAge <= POSE_CONFIG.flinchMaxAgeSeconds) {
    flinch.clip = hurt.clip;
    flinch.age = hurtAge;
    result.flinch = flinch;
  }
  return result;
}

function deathAt(track: PlayerTrack, index: number, tick: number): DeathEpisode | undefined {
  const cue = track.deaths[latestAtTick(track.deaths, tick)];
  return cue !== undefined && cue.tick >= track.episodeStart[index]! ? cue : undefined;
}

export function playerDeadAt(motion: PlayerMotion, frames: readonly ReplayFrameRecord[], playerId: string, tick: number): boolean {
  const track = motion.get(playerId);
  return track !== undefined && deathAt(track, frameIndexAtTick(frames, tick), tick) !== undefined;
}

/** Exact shots can precede the retained snapshot in which they were transported. */
export function weaponMotionAt(
  rig: PoseRig, motion: PlayerMotion, playerId: string, tick: number, tickRate: number, item: number | null, duck = 0,
  out: WeaponActionSample = { kind: 'fire', age: 0 },
): WeaponActionSample | null {
  const clips = item === null ? undefined : rig.weaponActions.get(item);
  const track = motion.get(playerId);
  if (track === undefined || clips === undefined) return null;
  const index = latestAtTick(track.weaponStates, tick);
  const state = track.weaponStates[index];
  if (state?.item !== item || item === null) return null;
  const thrown = throwSince(track, state, tick);
  if (thrown !== undefined) {
    const strength = thrown.strength ?? state.strength;
    const clip = clips.world.get(throwBranch(strength, duck)) ?? clips.world.get(throwBranch(strength, 0));
    return nativeSample(out, clip, thrown.tick, tick, tickRate);
  }
  const knife = knifeSince(track, state, tick);
  if (knife !== undefined) {
    const key = knife.heavy ? knife.back ? WEAPON_CLIP_BRANCH.backstab : WEAPON_CLIP_BRANCH.frontstab : WEAPON_CLIP_BRANCH.frontswing;
    const crouch = duck >= POSE_CONFIG.crouchThreshold && knife.heavy
      ? clips.world.get(knife.back ? WEAPON_CLIP_BRANCH.backstabCrouching : WEAPON_CLIP_BRANCH.frontstabCrouching)
      : undefined;
    return nativeSample(out, crouch ?? clips.world.get(key), knife.tick, tick, tickRate);
  }
  const fireIndex = latestAtTick(track.weaponFires, tick);
  const latestFire = track.weaponFires[fireIndex];
  const fire = matchesShot(latestFire, state) ? latestFire : undefined;
  if (fire !== undefined && fire.tick >= (state.silencerStart ?? -Infinity)) {
    const age = (tick - fire.tick) / tickRate;
    if (item === POSE_ITEM_IDS.dualBerettas) {
      const branch = eliteBranch(track, state, fireIndex, isLastRound(track, fire));
      const elite = worldOrWeapon(out, clips, branch, fire.tick, tick, tickRate);
      if (elite !== null) return elite;
    }
    if (clips.fire !== null && age <= clips.fire.duration) return weaponSample(out, 'fire', age);
  }
  if (state.boltStart !== null) {
    const dedicated = clips.world.get(WEAPON_CLIP_BRANCH.boltAction);
    const cycle = dedicated ?? clips.fire;
    if (cycle !== null && (fire === undefined || fire.tick + (clips.fire?.duration ?? 0) * tickRate < state.boltStart)) {
      const bolt = nativeSample(out, cycle, state.boltStart - (dedicated === undefined ? boltOffset(cycle) * tickRate : 0), tick, tickRate);
      if (bolt !== null) return bolt;
    }
  }
  if (isGrenade(item) && state.pinStart !== null) {
    return nativeSample(out, stancedClip(clips.world, WEAPON_CLIP_BRANCH.pullpin, WEAPON_CLIP_BRANCH.pullpinCrouch, duck),
      state.pinStart, tick, tickRate, Infinity, true);
  }
  if (state.reloadStart !== null && fire === undefined) {
    const reload = worldReload(clips, state);
    const age = (tick - state.reloadStart) / tickRate;
    if (reload !== null && age < Math.max(reload.stand.duration, reload.crouch.duration)) {
      const sample = weaponSample(out, 'reload', age, (reloadEnd(track, state, index, fireIndex) - tick) / tickRate);
      if (reload !== clips.reload) sample.reload = reload;
      return sample;
    }
  }
  if (state.silencerStart !== null && (fire === undefined || fire.tick < state.silencerStart)) {
    const toggle = worldOrWeapon(
      out,
      clips,
      state.silencer ? WEAPON_CLIP_BRANCH.silencerAttach : WEAPON_CLIP_BRANCH.silencerDetach,
      state.silencerStart,
      tick,
      tickRate,
    );
    if (toggle !== null) return toggle;
  }
  if (state.drawStart !== null && fire === undefined) {
    const draw = nativeSample(out, stancedClip(clips.world, WEAPON_CLIP_BRANCH.draw, WEAPON_CLIP_BRANCH.drawCrouch, duck), state.drawStart, tick, tickRate);
    if (draw !== null) return draw;
  }
  return state.ammo === 0 ? worldOrWeapon(out, clips, WEAPON_CLIP_BRANCH.idleSlideBack, state.tick, tick, tickRate, true) : null;
}

function worldOrWeapon(out: WeaponActionSample, actions: WeaponActions, branch: string, start: number, tick: number,
  tickRate: number, hold = false): WeaponActionSample | null {
  const world = actions.world.get(branch);
  if (world !== undefined) return nativeSample(out, world, start, tick, tickRate, Infinity, hold);
  const view = actions.view.get(branch);
  // Some actions share an identical weapon skeleton across both roles, but
  // the kit only packs an in-eye arms clip. Evaluate just the weapon tracks.
  return view?.secondary.length ? nativeSample(out, view, start, tick, tickRate, Infinity, hold, 'weapon') : null;
}

function matchesShot(fire: WeaponFire | undefined, state: WeaponState): fire is WeaponFire {
  return fire !== undefined && fire.weapon_item === state.item && fire.tick >= state.fireSince
    && (fire.weapon_entity == null || state.entity === null || fire.weapon_entity === state.entity);
}

function reloadEnd(track: Pick<PlayerTrack, 'weaponStates' | 'weaponFires'>, state: WeaponState, index: number, shotIndex: number): number {
  let end = Infinity;
  for (let next = index + 1; next < track.weaponStates.length; next += 1) {
    const interval = track.weaponStates[next]!;
    if (interval.reloadStart !== state.reloadStart) { end = interval.tick; break; }
  }
  const fire = track.weaponFires[shotIndex + 1];
  return matchesShot(fire, state) ? Math.min(fire.tick, end) : end;
}

function isLastRound(track: PlayerTrack, shot: WeaponFire): boolean {
  const index = latestAtTick(track.weaponStates, shot.tick);
  const post = track.weaponStates[index];
  const pre = post?.tick === shot.tick ? track.weaponStates[index - 1] : undefined;
  return pre?.ammo != null && pre.ammo !== post?.ammo && matchesShot(shot, pre)
    ? post?.ammo === 0 : post?.ammo === 1 || post?.ammo === 0;
}

function eliteBranch(track: PlayerTrack, state: WeaponState, fireIndex: number, lastRound: boolean): string {
  const first = latestAtTick(track.weaponFires, state.fireSince - Number.EPSILON * state.fireSince) + 1;
  const side = (fireIndex - first) % 2 === 0 ? 'left' : 'right';
  return `shoot_${side}${lastRound ? 'last' : ''}`;
}

const SHOTGUNS_WITH_STAGED_RELOAD: ReadonlySet<number> = new Set([
  POSE_ITEM_IDS.xm1014, POSE_ITEM_IDS.sawedOff, POSE_ITEM_IDS.nova,
]);

function viewReloadClip(clips: WeaponActions['view'], state: WeaponState): NativeActionClip | undefined {
  return (state.reloadEmpty ? clips.get(WEAPON_CLIP_BRANCH.reloadEmpty) : undefined)
    ?? (state.silencer === true ? clips.get(WEAPON_CLIP_BRANCH.reloadSilent) : undefined)
    ?? clips.get(WEAPON_CLIP_BRANCH.reload);
}

function worldReload(actions: WeaponActions, state: WeaponState): StancedReload | null {
  const stand = state.reloadEmpty ? actions.world.get(WEAPON_CLIP_BRANCH.reloadEmpty) : undefined;
  if (stand === undefined) return actions.reload;
  return { stand, crouch: actions.world.get(WEAPON_CLIP_BRANCH.reloadEmptyCrouch) ?? stand };
}

function magazineDrops(rig: PoseRig, track: Pick<PlayerTrack, 'weaponStates' | 'weaponFires' | 'deaths'>,
  frames: readonly ReplayFrameRecord[], players: readonly (ReplayFrameRecord['players'][number] | undefined)[],
  tickRate: number): MagazineDrop[] {
  const drops: MagazineDrop[] = [];
  for (const [index, state] of track.weaponStates.entries()) {
    const { item, tick } = state;
    if (state.reloadStart !== tick || item === null || item === POSE_ITEM_IDS.revolver || SHOTGUNS_WITH_STAGED_RELOAD.has(item)) continue;
    const actions = rig.weaponActions.get(item);
    if (actions === undefined) continue;
    const crouched = (players[frameIndexAtTick(frames, tick)]?.duck ?? 0) >= POSE_CONFIG.crouchThreshold;
    const reload = worldReload(actions, state);
    const world = crouched ? reload?.crouch : reload?.stand;
    const view = viewReloadClip(actions.view, state);
    const worldEvent = world?.events.find((event) => event.name === CLIP_EVENT_NAME.dropMag);
    const viewEvent = view?.events.find((event) => event.name === CLIP_EVENT_NAME.dropMag);
    const clip = worldEvent !== undefined ? world : viewEvent !== undefined ? view : world ?? view;
    if (clip === undefined) continue;
    const event = worldEvent ?? viewEvent;
    const kind = item === POSE_ITEM_IDS.m249 || item === POSE_ITEM_IDS.negev ? 'box'
      : item === POSE_ITEM_IDS.p90 ? 'p90'
        : SNIPER_MAGAZINES.has(item) ? 'sniper'
          : SMG_MAGAZINES.has(item) ? 'smg'
            : rig.kit.weapons.get(item)?.poseClass === 'pistol' ? 'pistol' : 'rifle';
    const insert = clip.events.find((marker) => marker.name === CLIP_EVENT_NAME.addAmmo);
    const phase = event?.start ?? (insert === undefined
      ? (kind === 'pistol' ? POSE_CONFIG.reload.fallbackPistolDropPhase : POSE_CONFIG.reload.fallbackRifleDropPhase)
      : insert.start * 0.5);
    const releaseTick = tick + phase * clip.duration * tickRate;
    const shotIndex = latestAtTick(track.weaponFires, tick);
    const deathIndex = latestAtTick(track.deaths, tick);
    if (matchesShot(track.weaponFires[shotIndex], state) || track.deaths[deathIndex]?.tick === tick
      || releaseTick >= Math.min(reloadEnd(track, state, index, shotIndex), track.deaths[deathIndex + 1]?.tick ?? Infinity)) continue;
    drops.push({ tick: releaseTick, item, kind, bone: event?.strings[CLIP_EVENT_NAME.secondaryIdKey] });
  }
  return drops;
}

export function latestMagazineDrop(drops: readonly MagazineDrop[], tick: number): number {
  return latestAtTick(drops, tick);
}

function viewmodelReload(clips: WeaponActions['view'], track: PlayerTrack, state: WeaponState, index: number,
  fireIndex: number, tick: number, tickRate: number): { clip: NativeActionClip | undefined; age: number } {
  const startTick = state.reloadStart!;
  const elapsed = (tick - startTick) / tickRate;
  const generic = viewReloadClip(clips, state);
  if (generic !== undefined && !SHOTGUNS_WITH_STAGED_RELOAD.has(state.item!)) return { clip: generic, age: elapsed };

  const intro = clips.get(WEAPON_CLIP_BRANCH.reloadStart);
  const loop = clips.get(WEAPON_CLIP_BRANCH.reloadLoop);
  const outro = clips.get(WEAPON_CLIP_BRANCH.reloadEnd);
  const marker = (name: string) => generic?.events.find((event) => event.name === name)?.start;
  const loopPhase = marker(CLIP_EVENT_NAME.reloadLoop) ?? marker(CLIP_EVENT_NAME.reloadMaxLoop);
  const outroPhase = marker(CLIP_EVENT_NAME.reloadOutro);
  const embedded = generic !== undefined && loopPhase !== undefined && outroPhase !== undefined && loopPhase < outroPhase;
  if (loop === undefined && !embedded) return { clip: generic, age: elapsed };
  const introDuration = intro?.duration ?? (embedded ? loopPhase * generic.duration : 0);
  const loopStart = loop !== undefined || !embedded ? 0 : loopPhase * generic.duration;
  const loopEnd = loop?.duration ?? (embedded
    ? (generic.events.find((event) => event.name === CLIP_EVENT_NAME.reloadStageEnd && event.start > loopPhase)?.start ?? outroPhase) * generic.duration
    : 0);
  const outroStart = outro !== undefined || !embedded ? 0 : outroPhase * generic.duration;
  const outroDuration = outro?.duration ?? (embedded ? generic.duration - outroStart : 0);
  if (elapsed < introDuration) return { clip: intro ?? generic, age: elapsed };

  const finish = reloadEnd(track, state, index, fireIndex);
  const nextShot = track.weaponFires[fireIndex + 1];
  const interrupted = matchesShot(nextShot, state) && nextShot.tick === finish;
  const duration = (finish - startTick) / tickRate;
  let lastInsert = -Infinity;
  let sampledInsert = -Infinity;
  for (let i = latestAtTick(track.weaponStates, finish); i > 0; i--) {
    const after = track.weaponStates[i]!, before = track.weaponStates[i - 1]!;
    if (before.reloadStart !== startTick) break;
    if (after.reloadStart === startTick && after.ammo != null && before.ammo != null && after.ammo > before.ammo) {
      lastInsert = Math.max(lastInsert, after.tick);
      if (after.tick <= tick) { sampledInsert = after.tick; break; }
    }
  }
  const outroAt = Math.max(introDuration + (loopEnd - loopStart) / 2, duration - outroDuration,
    (lastInsert - startTick + 1) / tickRate);
  if (!interrupted && outroDuration > 0 && elapsed >= outroAt && duration > outroAt) {
    return { clip: outro ?? generic, age: outroStart + outroDuration * (elapsed - outroAt) / (duration - outroAt) };
  }

  // An ammo increment is an observed shell insertion. Align its recorded edge
  // with the authored add-ammo marker and loop the insertion while reloading.
  let phase = elapsed - introDuration;
  const insertion = (loop ?? generic)?.events.find((event) => event.name === CLIP_EVENT_NAME.addAmmo);
  if (insertion !== undefined && Number.isFinite(sampledInsert)) {
    phase = (tick - sampledInsert) / tickRate + insertion.start * (loop ?? generic)!.duration - loopStart;
  }
  return { clip: loop ?? generic, age: loopStart + (loopEnd > loopStart ? Math.max(0, phase) % (loopEnd - loopStart) : 0) };
}

const boltOffset = (clip: NativeActionClip) =>
  clip.duration * (clip.events.find(isShellEvent)?.start ?? POSE_CONFIG.reload.defaultBoltOffsetPhase);

function throwSince(track: PlayerTrack, state: WeaponState, tick: number): ThrowCue | undefined {
  const thrown = track.throws[latestAtTick(track.throws, tick)];
  return thrown?.item === state.item && thrown.tick >= state.fireSince ? thrown : undefined;
}

function knifeSince(track: PlayerTrack, state: WeaponState, tick: number): KnifeCue | undefined {
  const knife = track.knifeCues[latestAtTick(track.knifeCues, tick)];
  if (state.item === null || !isKnife(state.item)) return undefined;
  const inputTick = Math.max(state.fireStart ?? -Infinity, state.secondaryStart ?? -Infinity);
  if (knife?.item === state.item && knife.tick >= Math.max(state.fireSince, inputTick)) return knife;
  return Number.isFinite(inputTick) && inputTick >= state.fireSince
    ? { tick: inputTick, item: state.item, heavy: inputTick === state.secondaryStart, hit: false, back: false } : undefined;
}

function throwBranch(strength: number | null, duck: number): string {
  const weak = strength !== null && strength < POSE_CONFIG.crouchThreshold;
  if (duck >= POSE_CONFIG.crouchThreshold) return weak ? WEAPON_CLIP_BRANCH.crouchThrowNear : WEAPON_CLIP_BRANCH.crouchThrowFar;
  return weak ? WEAPON_CLIP_BRANCH.throwUnderhand : WEAPON_CLIP_BRANCH.throwOverhand;
}

function stancedClip(clips: ReadonlyMap<string, NativeActionClip>, standing: string, crouching: string, duck: number) {
  return (duck >= POSE_CONFIG.crouchThreshold ? clips.get(crouching) : undefined) ?? clips.get(standing);
}

function nativeSample(out: WeaponActionSample, clip: NativeActionClip | undefined, start: number, tick: number, tickRate: number,
  remaining = Infinity, hold = false, kind: 'native' | 'weapon' = 'native'): WeaponActionSample | null {
  const seconds = (tick - start) / tickRate;
  return clip === undefined || seconds > clip.duration && !hold ? null
    : weaponSample(out, kind, Math.min(seconds, clip.duration), remaining, clip, hold);
}

function weaponSample(out: WeaponActionSample, kind: WeaponActionSample['kind'], age: number, remaining?: number,
  clip?: NativeActionClip, hold?: boolean): WeaponActionSample {
  out.kind = kind;
  out.age = age;
  out.remaining = remaining;
  out.clip = clip;
  if (out.reload !== undefined) delete out.reload;
  out.hold = hold;
  return out;
}

/** Reusable selection for the in-eye rig. The same age drives its primary and secondary tracks. */
export interface ViewmodelAction {
  clip: NativeActionClip | null;
  idle: NativeActionClip | null;
  idleAge: number;
  age: number;
}

export function viewmodelMotionAt(rig: PoseRig, motion: PlayerMotion, player: ReplayFrameRecord['players'][number],
  tick: number, tickRate: number, out: ViewmodelAction): void {
  const item = player.weapon_item;
  const clips = item === null ? undefined : rig.weaponActions.get(item)?.view;
  const track = motion.get(player.id);
  out.idle = clips?.get(WEAPON_CLIP_BRANCH.idle) ?? null;
  out.clip = out.idle;
  out.age = out.idleAge = 0;
  if (clips === undefined || track === undefined || item === null || !player.alive) return;
  const index = latestAtTick(track.weaponStates, tick);
  const state = track.weaponStates[index];
  if (state?.item !== item) return;
  const sight = (item === POSE_ITEM_IDS.aug || item === POSE_ITEM_IDS.sg553)
    && (player.motion?.scoped === true || (player.motion?.zoom_level ?? 0) > 0);
  if (sight) out.idle = clips.get(WEAPON_CLIP_BRANCH.ironsightFidget) ?? out.idle;
  else if (state.ammo === 0) out.idle = clips.get(WEAPON_CLIP_BRANCH.idleSlideBack) ?? out.idle;
  out.clip = out.idle;
  if (!sight && out.idle !== null && out.idle.duration > 0) {
    out.idleAge = ((tick - (state.drawStart ?? state.fireSince)) / tickRate) % out.idle.duration;
    out.age = out.idleAge;
  }
  const thrown = throwSince(track, state, tick);
  const knife = knifeSince(track, state, tick);
  const fireIndex = latestAtTick(track.weaponFires, tick);
  const fire = track.weaponFires[fireIndex];
  const shot = matchesShot(fire, state) ? fire : undefined;
  const shotAge = shot === undefined ? Infinity : (tick - shot.tick) / tickRate;
  let clip: NativeActionClip | undefined;
  let age = 0;
  if (state.plantStart !== null) {
    clip = clips.get(WEAPON_CLIP_BRANCH.plant);
    age = Math.min((tick - state.plantStart) / tickRate, clip?.duration ?? 0);
  } else if (thrown !== undefined) {
    clip = clips.get(throwBranch(thrown.strength ?? state.strength, 0));
    age = (tick - thrown.tick) / tickRate;
  } else if (state.pinStart !== null) {
    clip = clips.get(WEAPON_CLIP_BRANCH.pullpin);
    age = (tick - state.pinStart) / tickRate;
    if (age >= (clip?.duration ?? 0)) {
      const strength = state.strength ?? 1;
      const { lowThreshold, midThreshold } = POSE_CONFIG.throwCharge;
      const chargeBranch = strength < lowThreshold
        ? WEAPON_CLIP_BRANCH.throwChargeLow
        : strength < midThreshold ? WEAPON_CLIP_BRANCH.throwChargeMid : WEAPON_CLIP_BRANCH.throwChargeHigh;
      const charge = clips.get(chargeBranch);
      age = charge === undefined ? clip?.duration ?? 0 : Math.min(charge.duration, age - (clip?.duration ?? 0));
      clip = charge ?? clip;
    }
  } else if (knife !== undefined) {
    clip = knife.back && knife.heavy ? clips.get(WEAPON_CLIP_BRANCH.heavyBackstab) : undefined;
    clip ??= clips.get(
      knife.heavy
        ? (knife.hit ? WEAPON_CLIP_BRANCH.heavyHit : WEAPON_CLIP_BRANCH.heavyMiss)
        : (knife.hit ? WEAPON_CLIP_BRANCH.lightHit : WEAPON_CLIP_BRANCH.lightMiss),
    );
    clip ??= (knife.heavy ? clips.get(WEAPON_CLIP_BRANCH.shootAlt) : undefined) ?? clips.get(WEAPON_CLIP_BRANCH.shoot);
    age = (tick - knife.tick) / tickRate;
  } else if (shot !== undefined && shot.tick >= (state.silencerStart ?? -Infinity)) {
    const lastRound = isLastRound(track, shot);
    if (item === POSE_ITEM_IDS.dualBerettas) {
      const branch = eliteBranch(track, state, fireIndex, lastRound);
      clip = clips.get(branch) ?? clips.get(branch.replace(/last$/, ''));
    }
    const firingState = track.weaponStates[latestAtTick(track.weaponStates, shot.tick)];
    if (firingState?.secondaryFire) clip ??= clips.get(WEAPON_CLIP_BRANCH.shootAlt);
    if (item === POSE_ITEM_IDS.healthshot) clip ??= clips.get(WEAPON_CLIP_BRANCH.inject);
    if (sight) clip ??= clips.get(WEAPON_CLIP_BRANCH.ironsightShoot);
    clip ??= (lastRound ? clips.get(WEAPON_CLIP_BRANCH.shootEmpty) : undefined) ?? clips.get(WEAPON_CLIP_BRANCH.shoot);
    age = shotAge;
  } else if (state.reloadStart !== null) {
    ({ clip, age } = viewmodelReload(clips, track, state, index, fireIndex, tick, tickRate));
  } else if (state.silencerStart !== null) {
    clip = clips.get(state.silencer ? WEAPON_CLIP_BRANCH.silencerAttach : WEAPON_CLIP_BRANCH.silencerDetach);
    age = (tick - state.silencerStart) / tickRate;
  }
  if ((clip === undefined || age > clip.duration) && (item === POSE_ITEM_IDS.healthshot || item === POSE_ITEM_IDS.revolver && state.firePressed)
    && state.fireStart !== null && (shot === undefined || shot.tick < state.fireStart)
    && state.reloadStart === null) {
    clip = clips.get(item === POSE_ITEM_IDS.healthshot ? WEAPON_CLIP_BRANCH.inject : WEAPON_CLIP_BRANCH.prepareShoot);
    age = (tick - state.fireStart) / tickRate;
  }
  if (state.boltStart !== null && (shot === undefined || shotAge > (clip?.duration ?? 0))) {
    // The native AWP fire clip contains the bolt cycle. Seed it at the
    // authored ejection window if the recording opens with a pending bolt.
    const bolt = clips.get(WEAPON_CLIP_BRANCH.shoot);
    clip = bolt;
    age = (tick - state.boltStart) / tickRate + (bolt === undefined ? 0 : boltOffset(bolt));
  }
  if ((clip === undefined || age > clip.duration) && state.drawStart !== null
    && (shot === undefined || shot.tick < state.drawStart) && state.reloadStart === null && state.silencerStart === null) {
    clip = clips.get(WEAPON_CLIP_BRANCH.draw);
    age = (tick - state.drawStart) / tickRate;
  }
  if (clip !== undefined && age <= clip.duration) { out.clip = clip; out.age = age; }
}

function isShellEvent(event: PlayerPoseTrack['events'][number]): boolean {
  return event.strings[CLIP_EVENT_NAME.attachmentPoint0Key] === CLIP_EVENT_NAME.shellEjectAttachment
    || event.name.toLowerCase().includes('shell');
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
  readonly flinch?: FigureMotion['flinch'];
  readonly weaponAction?: WeaponActionSample | null;
  readonly corpse?: CorpsePose | undefined;
  readonly ragdoll?: ReplayRagdoll | undefined;
  /** Optional recorded launch overrides in Source world space. Impulse and velocity are units per second. */
  readonly ragdollImpulse?: RagdollPoint | undefined;
  readonly ragdollOrigin?: RagdollPoint | undefined;
  readonly ragdollVelocity?: RagdollPoint | undefined;
  readonly forceBone?: string | number | undefined;
  readonly deathYaw?: number | undefined;
  readonly motion: MotionSample;
}

type PoseChannels = Pick<SkeletonPose, 'bones' | 't' | 'q' | 's'>;

/** Reusable local and model-space channels for any rig in the kit. */
export class SkeletonPose {
  readonly bones: number;
  /** Animation skeleton, local. */
  readonly t: Float64Array;
  readonly q: Float64Array;
  readonly s: Float64Array;
  /** Animation skeleton, model space. */
  readonly wt: Float64Array;
  readonly wq: Float64Array;
  readonly ws: Float64Array;
  readonly matrix = new Float64Array(16);

  constructor(readonly skeleton: PlayerSkeleton) {
    this.bones = skeleton.bones.length;
    this.t = new Float64Array(this.bones * 3);
    this.q = new Float64Array(this.bones * 4);
    this.s = new Float64Array(this.bones);
    this.wt = new Float64Array(this.bones * 3);
    this.wq = new Float64Array(this.bones * 4);
    this.ws = new Float64Array(this.bones);
  }

  compose(): void {
    compose(this.skeleton.parents, this.bones, this.t, this.q, this.s, this.wt, this.wq, this.ws);
  }
}

/** Working arrays of the world rig, including the synchronized weapon track selection. */
export class PoseBuffers extends SkeletonPose {
  readonly weapon: PoseChannels;
  readonly weaponTracks: WeaponTracks = { first: null, second: null, phase: 0, secondPhase: 0, weight: 0, secondWeight: 0 };
  readonly ragdollPoints: Float64Array;
  readonly ragdollTurns: Quat[] = [];

  constructor(readonly rig: PoseRig) {
    super(rig.kit.skeleton);
    this.weapon = { bones: this.bones, t: new Float64Array(this.bones * 3), q: new Float64Array(this.bones * 4), s: new Float64Array(this.bones) };
    this.ragdollPoints = new Float64Array((rig.ragdoll?.nodes.length ?? 0) * 3);
  }
}

type Vec = [number, number, number];
type Quat = [number, number, number, number];
type Drives = readonly [from: number, to: number];
interface JointDrive {
  readonly bone: number;
  readonly point: number;
  readonly primary: Drives;
  readonly lateral?: Drives | undefined;
  readonly carrier?: number | undefined;
}

interface CorpseSkin {
  readonly drives: readonly JointDrive[];
  readonly driven: Int16Array;
  readonly launchPoints: Float64Array;
  readonly trajectory: RagdollTrajectory;
}

export interface CorpsePose {
  readonly origin: RagdollPoint;
  readonly yaw: number;
  readonly skin: CorpseSkin | null;
  readonly launch: PoseBuffers;
}

type AimBone = readonly [string, string];
const nodeDirections: Readonly<Record<string, { primary: AimBone; lateral?: AimBone; carrier?: string }>> = {
  [POSE_BONES.pelvis]: { primary: [POSE_BONES.pelvis, POSE_BONES.spine2], lateral: [POSE_BONES.legUpperR, POSE_BONES.legUpperL] },
  [POSE_BONES.spine2]: { primary: [POSE_BONES.spine2, POSE_BONES.neck0], lateral: [POSE_BONES.armUpperR, POSE_BONES.armUpperL] },
  [POSE_BONES.neck0]: { primary: [POSE_BONES.neck0, POSE_BONES.head0], lateral: [POSE_BONES.armUpperR, POSE_BONES.armUpperL] },
  [POSE_BONES.head0]: { primary: [POSE_BONES.neck0, POSE_BONES.head0], carrier: POSE_BONES.neck0 },
  [POSE_BONES.armUpperL]: { primary: [POSE_BONES.armUpperL, POSE_BONES.armLowerL], carrier: POSE_BONES.spine2 },
  [POSE_BONES.armLowerL]: { primary: [POSE_BONES.armLowerL, POSE_BONES.handL], carrier: POSE_BONES.armUpperL },
  [POSE_BONES.handL]: { primary: [POSE_BONES.armLowerL, POSE_BONES.handL], carrier: POSE_BONES.armLowerL },
  [POSE_BONES.armUpperR]: { primary: [POSE_BONES.armUpperR, POSE_BONES.armLowerR], carrier: POSE_BONES.spine2 },
  [POSE_BONES.armLowerR]: { primary: [POSE_BONES.armLowerR, POSE_BONES.handR], carrier: POSE_BONES.armUpperR },
  [POSE_BONES.handR]: { primary: [POSE_BONES.armLowerR, POSE_BONES.handR], carrier: POSE_BONES.armLowerR },
  [POSE_BONES.legUpperL]: { primary: [POSE_BONES.legUpperL, POSE_BONES.legLowerL], carrier: POSE_BONES.pelvis },
  [POSE_BONES.legLowerL]: { primary: [POSE_BONES.legLowerL, POSE_BONES.ankleL], carrier: POSE_BONES.legUpperL },
  [POSE_BONES.ankleL]: { primary: [POSE_BONES.legLowerL, POSE_BONES.ankleL], carrier: POSE_BONES.legLowerL },
  [POSE_BONES.legUpperR]: { primary: [POSE_BONES.legUpperR, POSE_BONES.legLowerR], carrier: POSE_BONES.pelvis },
  [POSE_BONES.legLowerR]: { primary: [POSE_BONES.legLowerR, POSE_BONES.ankleR], carrier: POSE_BONES.legUpperR },
  [POSE_BONES.ankleR]: { primary: [POSE_BONES.legLowerR, POSE_BONES.ankleR], carrier: POSE_BONES.legLowerR },
};

/** Called once per indexed death, with the last live pose and any recorded ragdoll overrides. */
export function prepareCorpsePose(rig: PoseRig, input: PoseInput, groundZ: number, hitZone: RagdollHitZone,
  surface?: RagdollSurfaceQuery, settledCorpses?: readonly SettledCorpse[], clock?: RagdollClock): CorpsePose {
  const evidence = input.ragdoll;
  const origin = evidence?.ragdoll_origin ?? evidence?.victim_position ?? input.ragdollOrigin ?? [0, 0, 0];
  const yaw = evidence?.death_yaw ?? input.deathYaw ?? input.yaw;
  const launch = new PoseBuffers(rig);
  posePlayer(launch, input);
  if (rig.ragdoll === null) return { origin, yaw, launch, skin: null };
  const launchPoints = new Float64Array(rig.ragdoll.nodes.length * 3);
  const world = launchPoints.slice();
  const angle = yaw * Math.PI / 180, c = Math.cos(angle), s = Math.sin(angle);
  const driven = new Int16Array(rig.bones).fill(-1);
  for (const bone of rig.detachedWeaponBones) driven[bone] = bone;
  const indices = new Map(rig.ragdoll.nodes.map(({ name }, index) => [name, index]));
  const pair = ([a, b]: AimBone): Drives => [indices.get(a)!, indices.get(b)!];
  const drives = rig.ragdoll.nodes.map(({ name, bone }, index): JointDrive => {
    const { primary, lateral, carrier } = nodeDirections[name]!;
    const at = bone * 3, point = index * 3;
    const x = launch.wt[at]!, y = launch.wt[at + 1]!, z = launch.wt[at + 2]!;
    launchPoints.set([x, y, z], point);
    world.set([origin[0] + x * c - y * s, origin[1] + x * s + y * c, origin[2] + z], point);
    driven[bone] = bone;
    return { bone, point, primary: pair(primary), lateral: lateral === undefined ? undefined : pair(lateral),
      carrier: carrier === undefined ? undefined : indices.get(carrier)! };
  });
  const force = evidence?.ragdoll_force;
  const directionOnly = evidence?.force_is_direction === true;
  const forceBone = resolveForceBone(rig.ragdoll, launch, world, evidence) ?? input.forceBone;
  const { death: deathCfg } = POSE_CONFIG;
  const trajectory = simulateRagdoll(rig.ragdoll, {
    positions: world, yaw, groundZ, hitZone, surface, clock, settledCorpses, forceBone,
    velocity: evidence?.ragdoll_velocity ?? input.ragdollVelocity ?? [input.motion.vx, input.motion.vy, 0],
    impulse: force == null
      ? input.ragdollImpulse ?? [deathCfg.fallbackBackwardImpulse * c, deathCfg.fallbackBackwardImpulse * s, 0]
      : ragdollImpact(force, directionOnly, hitZone === 'head' ? deathCfg.headImpulseStrength : deathCfg.bodyImpulseStrength),
    nativeImpact: force != null && !directionOnly,
  });
  return { origin, yaw, launch, skin: { launchPoints, drives, driven, trajectory } };
}

function resolveForceBone(rig: RagdollRig, launch: SkeletonPose, world: Float64Array, evidence: ReplayRagdoll | undefined): number | undefined {
  const bone = evidence?.force_bone;
  if (bone != null && rig.nodes.some((node) => node.bone === bone)) return bone;
  const impact = evidence?.impact_position;
  const from = bone != null && bone < launch.bones ? bone * 3 : undefined;
  if (from === undefined && impact == null) return undefined;
  const [x, y, z] = from === undefined ? impact! : readVec(launch.wt, from);
  const points = from === undefined ? world : launch.wt;
  let closest = Infinity;
  let struck: number | undefined;
  for (const [i, node] of rig.nodes.entries()) {
    const at = from === undefined ? i * 3 : node.bone * 3;
    const distance = Math.hypot(points[at]! - x, points[at + 1]! - y, points[at + 2]! - z);
    if (distance < closest) { closest = distance; struck = node.bone; }
  }
  return struck;
}

export function settledCorpse(pose: CorpsePose, launchDelay: number): SettledCorpse | null {
  if (pose.skin === null) return null;
  const points = new Float64Array(pose.skin.launchPoints.length);
  sampleRagdoll(pose.skin.trajectory, RAGDOLL_SECONDS, points);
  // Nearly simultaneous deaths still need time to resolve overlap before
  // reaching the last baked frame, even if one reaches the settle cap.
  return {
    points,
    activeAfter: Math.min(pose.skin.trajectory.settledAt - launchDelay, RAGDOLL_SECONDS - POSE_CONFIG.death.corpseOverlapBufferSeconds),
  };
}

const difference = (p: ArrayLike<number>, [from, to]: Drives): Vec =>
  [p[to * 3]! - p[from * 3]!, p[to * 3 + 1]! - p[from * 3 + 1]!, p[to * 3 + 2]! - p[from * 3 + 2]!];
const cross = (a: Vec, b: Vec): Vec =>
  [a[1] * b[2] - a[2] * b[1], a[2] * b[0] - a[0] * b[2], a[0] * b[1] - a[1] * b[0]];
const dot = (a: Vec, b: Vec) => a[0] * b[0] + a[1] * b[1] + a[2] * b[2];
const unit = (v: Vec): Vec => {
  const length = Math.sqrt(dot(v, v)) || 1;
  return [v[0] / length, v[1] / length, v[2] / length];
};
const swing = (a: Vec, b: Vec): Quat => {
  const w = 1 + dot(a, b);
  if (w < 1e-7) return [...unit(cross(a, Math.abs(a[0]) < 0.8 ? [1, 0, 0] : [0, 1, 0])), 0];
  const [x, y, z] = cross(a, b);
  const length = Math.hypot(x, y, z, w);
  return [x / length, y / length, z / length, w / length];
};
function rotate([x, y, z]: Vec, [qx, qy, qz, qw]: Quat): Vec {
  const tx = 2 * (qy * z - qz * y), ty = 2 * (qz * x - qx * z), tz = 2 * (qx * y - qy * x);
  return [x + qw * tx + qy * tz - qz * ty, y + qw * ty + qz * tx - qx * tz, z + qw * tz + qx * ty - qy * tx];
}
const readVec = (values: Float64Array, i: number): Vec => [values[i]!, values[i + 1]!, values[i + 2]!];
const readQuat = (values: Float64Array, i: number): Quat => [values[i]!, values[i + 1]!, values[i + 2]!, values[i + 3]!];
const invert = ([x, y, z, w]: Quat): Quat => [-x, -y, -z, w];

function aimJoint(before: Float64Array, after: Float64Array, { primary, lateral }: JointDrive, carrier?: Quat): Quat {
  const a = unit(difference(before, primary)), b = unit(difference(after, primary));
  const turn = swing(carrier === undefined ? a : rotate(a, carrier), b);
  // Transport axial twist with the torso and parent limb, then swing toward
  // the solved child. This also keeps hand and boot roll with their joint.
  if (carrier !== undefined) multiplyQuaternion(...turn, ...carrier, turn, 0);
  if (lateral === undefined) return turn;
  const from = unit(cross(b, rotate(difference(before, lateral), turn)));
  const to = unit(cross(b, difference(after, lateral)));
  const twist = Math.atan2(dot(b, cross(from, to)), dot(from, to)) / 2;
  const sin = Math.sin(twist);
  multiplyQuaternion(b[0] * sin, b[1] * sin, b[2] * sin, Math.cos(twist), ...turn, turn, 0);
  return turn;
}

/** Materialize model-space drivers, then write their transforms in the actual parent spaces. */
function poseCorpse(buffers: PoseBuffers, corpse: CorpsePose, age: number): void {
  const { launch, skin, origin, yaw } = corpse;
  const { rig, wt, wq, ws, t, q, s, ragdollPoints: points, ragdollTurns: turns } = buffers;
  Object.assign(buffers.weaponTracks, launch.weaponTracks);
  t.set(launch.t); q.set(launch.q); s.set(launch.s);
  wt.set(launch.wt); wq.set(launch.wq); ws.set(launch.ws);
  if (skin === null) return;
  sampleRagdoll(skin.trajectory, age, points);
  const angle = yaw * Math.PI / 180, c = Math.cos(angle), sin = Math.sin(angle);
  for (let i = 0; i < points.length; i += 3) {
    const x = points[i]! - origin[0], y = points[i + 1]! - origin[1];
    points[i] = x * c + y * sin;
    points[i + 1] = y * c - x * sin;
    points[i + 2] = points[i + 2]! - origin[2];
  }
  for (let i = 0; i < skin.drives.length; i++) {
    const drive = skin.drives[i]!;
    const { bone, point, carrier } = drive;
    wt.set(readVec(points, point), bone * 3);
    const turn = aimJoint(skin.launchPoints, points, drive, carrier === undefined ? undefined : turns[carrier]);
    turns[i] = turn;
    multiplyQuaternion(...turn, ...readQuat(launch.wq, bone * 4), wq, bone * 4);
  }
  const hand = rig.index.get(POSE_BONES.handR)!;
  const delta = readQuat(wq, hand * 4);
  multiplyQuaternion(...delta, ...invert(readQuat(launch.wq, hand * 4)), delta, 0);
  const [hx, hy, hz] = readVec(wt, hand * 3), [lx, ly, lz] = readVec(launch.wt, hand * 3);
  for (const bone of rig.detachedWeaponBones) {
    const at = bone * 3;
    const [x, y, z] = rotate([launch.wt[at]! - lx, launch.wt[at + 1]! - ly, launch.wt[at + 2]! - lz], delta);
    wt.set([hx + x, hy + y, hz + z], at);
    multiplyQuaternion(...delta, ...readQuat(launch.wq, bone * 4), wq, bone * 4);
  }
  const { driven } = skin;
  compose(rig.parents, rig.bones, t, q, s, wt, wq, ws, buffers, driven);
  for (const bone of driven) {
    if (bone < 0) continue;
    const parent = rig.parents[bone]!;
    const i = bone * 3, p = parent * 3;
    if (parent < 0) {
      t.set(readVec(wt, i), i);
      q.set(readQuat(wq, bone * 4), bone * 4);
      continue;
    }
    const inverse = invert(readQuat(wq, parent * 4));
    const [x, y, z] = rotate([wt[i]! - wt[p]!, wt[i + 1]! - wt[p + 1]!, wt[i + 2]! - wt[p + 2]!], inverse);
    const parentScale = ws[parent]!;
    t.set([x / parentScale, y / parentScale, z / parentScale], i);
    multiplyQuaternion(...inverse, ...readQuat(wq, bone * 4), q, bone * 4);
  }
}

export interface WeaponTracks {
  first: NativeActionClip | null;
  second: NativeActionClip | null;
  phase: number;
  secondPhase: number;
  weight: number;
  secondWeight: number;
}

function decodeTrack(track: PlayerPoseTrack): void {
  // oxlint-disable-next-line typescript/no-meaningless-void-operator -- reading the lazy pose getter decodes the track ahead of playback
  void track.pose;
  for (const child of track.secondary) decodeTrack(child);
}

export function prepareViewmodelActions(rig: PoseRig, item: number): void {
  const actions = rig.weaponActions.get(item)?.view;
  if (actions !== undefined) for (const clip of actions.values()) decodeTrack(clip);
}

function prepareWorldActions(rig: PoseRig, items: ReadonlySet<number>): void {
  for (const item of items) {
    const actions = rig.weaponActions.get(item);
    if (actions === undefined) continue;
    if (actions.fire !== null) decodeTrack(actions.fire);
    if (actions.reload !== null) { decodeTrack(actions.reload.stand); decodeTrack(actions.reload.crouch); }
    for (const clip of actions.world.values()) decodeTrack(clip);
  }
  for (const clips of rig.classes.values()) {
    if (clips.takeoff !== undefined) decodeTrack(clips.takeoff);
    if (clips.land !== undefined) decodeTrack(clips.land);
    for (const ladder of clips.ladder) if (ladder !== undefined) decodeTrack(ladder);
  }
  for (const clip of rig.nativeActions.values()) {
    if (clip.name.startsWith('flinch_') || clip.name.startsWith('death_')) decodeTrack(clip);
  }
}

export class ClipSkeletonPose extends SkeletonPose {
  private readonly layer: PoseChannels;

  constructor(readonly rig: PlayerKitSkeleton) {
    super(rig);
    this.layer = { bones: this.bones, t: new Float64Array(this.bones * 3), q: new Float64Array(this.bones * 4), s: new Float64Array(this.bones) };
  }

  /** Clamped action sample, optionally additive over the weapon's native idle. */
  sample(clip: PlayerPoseTrack | null, age: number, idle: PlayerPoseTrack | null = null, idleAge = 0): void {
    clear(this);
    const base = clip !== null && !clip.additive ? clip : idle;
    const phase = base === null ? 0 : clipPhase(base, base === clip ? age : idleAge);
    accumulate(this, base?.pose ?? this.rig.bind, phase * ((base?.frames ?? 1) - 1), 1);
    normalizeRotations(this);
    if (clip?.additive) this.add(clip, clipPhase(clip, age), 1);
    this.compose();
  }

  /** Secondary clips use their parent's normalized phase, even at a different sample rate. */
  sampleWeapon(tracks: WeaponTracks, idle: NativeActionClip | null = null, idleAge = 0): boolean {
    const first = findSecondary(tracks.first, this.rig.id);
    const second = findSecondary(tracks.second, this.rig.id);
    const rest = tracks.first === idle ? null : findSecondary(idle, this.rig.id);
    const firstWeight = first === null ? 0 : tracks.weight;
    const secondWeight = second === null ? 0 : tracks.secondWeight;
    if (firstWeight + secondWeight === 0 && rest === null) return false;
    clear(this);
    const firstAbsolute = first?.additive ? 0 : firstWeight;
    const secondAbsolute = second?.additive ? 0 : secondWeight;
    const restPhase = idle === null ? 0 : clipPhase(idle, idleAge);
    accumulate(this, rest?.additive === false ? rest.pose : this.rig.bind, restPhase * ((rest?.frames ?? 1) - 1),
      1 - firstAbsolute - secondAbsolute);
    if (first !== null && firstAbsolute > 0) accumulate(this, first.pose, tracks.phase * (first.frames - 1), firstAbsolute);
    if (second !== null && secondAbsolute > 0) accumulate(this, second.pose, tracks.secondPhase * (second.frames - 1), secondAbsolute);
    normalizeRotations(this);
    if (rest?.additive) this.add(rest, restPhase, 1 - firstAbsolute - secondAbsolute);
    if (first?.additive) this.add(first, tracks.phase, firstWeight);
    if (second?.additive) this.add(second, tracks.secondPhase, secondWeight);
    return true;
  }

  private add(track: PlayerPoseTrack, phase: number, weight: number): void {
    if (weight <= 0) return;
    clear(this.layer);
    accumulate(this.layer, track.pose, phase * (track.frames - 1), weight);
    mergePose(this, this.layer, weight, true);
  }
}

function findSecondary(track: PlayerPoseTrack | null, id: number): PlayerPoseTrack | null {
  if (track === null || track.skeletonId === id) return track;
  for (const child of track.secondary) {
    const match = findSecondary(child, id);
    if (match !== null) return match;
  }
  return null;
}

export function setViewmodelTracks(tracks: WeaponTracks, action: ViewmodelAction): void {
  tracks.first = action.clip;
  tracks.phase = tracks.first === null ? 0 : clipPhase(tracks.first, action.age);
  tracks.weight = tracks.first === null ? 0 : 1;
}

function clear(channels: PoseChannels): void {
  channels.t.fill(0); channels.q.fill(0); channels.s.fill(0);
}

function normalizeRotations(channels: PoseChannels): void {
  const { q } = channels;
  for (let bone = 0; bone < channels.bones; bone += 1) {
    const at = bone * 4;
    const length = Math.hypot(q[at]!, q[at + 1]!, q[at + 2]!, q[at + 3]!);
    q[at] = q[at]! / length; q[at + 1] = q[at + 1]! / length; q[at + 2] = q[at + 2]! / length; q[at + 3] = q[at + 3]! / length;
  }
}

/** Adds `weight` times frame `frame` (fractional: the two neighbours mixed) of `pose` to the local arrays. */
function accumulate(buffers: PoseChannels, pose: PlayerPose, frame: number, weight: number): void {
  if (weight <= 0) return;
  const low = Math.max(0, Math.min(Math.floor(frame), pose.frames - 1));
  const high = Math.min(low + 1, pose.frames - 1);
  const amount = high === low ? 0 : clamp01(frame - low);
  addFrame(buffers, pose, low, weight * (1 - amount));
  if (high !== low) addFrame(buffers, pose, high, weight * amount);
}

function addFrame(buffers: PoseChannels, pose: PlayerPose, frame: number, weight: number): void {
  if (weight <= 0) return;
  const { t, q, s, bones } = buffers;
  const first = frame * bones;
  for (let bone = 0; bone < bones; bone += 1) {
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
  out: Float64Array | Quat, at: number): void {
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

function clipPhase(clip: Pick<WeaponActionClip, 'duration'>, age: number): number {
  return clip.duration > 0 ? clamp01(age / clip.duration) : 0;
}

/** Crossfade full poses over one frame of the source clip. */
function clipMix(clip: WeaponActionClip, age: number, remaining: number, hold = false): number {
  if (clip.fps === 0) return 1;
  const enter = clamp01(age * clip.fps);
  return hold ? enter : enter * clamp01(Math.min(clip.duration - age, remaining) * clip.fps);
}

function applyWeaponAction(buffers: PoseBuffers, item: number, action: WeaponActionSample, duck: number): void {
  const { rig, weapon, weaponTracks } = buffers;
  const clips = rig.weaponActions.get(item);
  if (clips === undefined) return;
  let additive = false;
  if (action.kind === 'reload') {
    const reload = action.reload ?? clips.reload;
    if (reload === null) return;
    const { stand, crouch } = reload;
    weaponTracks.first = stand;
    weaponTracks.second = crouch;
    weaponTracks.phase = clipPhase(stand, action.age);
    weaponTracks.secondPhase = clipPhase(crouch, action.age);
    weaponTracks.weight = (1 - duck) * clipMix(stand, action.age, action.remaining!);
    weaponTracks.secondWeight = duck * clipMix(crouch, action.age, action.remaining!);
  } else {
    const clip = action.kind === 'fire' ? clips.fire : action.clip!;
    if (clip === null || action.age > clip.duration) return;
    additive = clip.additive;
    weaponTracks.first = clip;
    weaponTracks.phase = clipPhase(clip, action.age);
    weaponTracks.weight = action.kind === 'fire' ? 1 : clipMix(clip, action.age, action.remaining!, action.hold);
    if (action.kind === 'weapon') return;
  }
  const { first, second, phase, secondPhase, weight, secondWeight } = weaponTracks;
  if (weight + secondWeight === 0) return;
  clear(weapon);
  if (first !== null) accumulate(weapon, first.pose, phase * (first.frames - 1), weight);
  if (second !== null) accumulate(weapon, second.pose, secondPhase * (second.frames - 1), secondWeight);
  mergePose(buffers, weapon, weight + secondWeight, additive, rig.upper);
}

/** Layer weighted local samples, with additive rotations blended from identity. */
function mergePose(base: PoseChannels, layer: PoseChannels, weight: number, additive: boolean, mask?: Float32Array): void {
  const { t, q, s } = base;
  const rest = additive ? 1 : 1 - weight;
  for (let bone = 0; bone < base.bones; bone += 1) {
    if (mask?.[bone] === 0) continue;
    const start = bone * 3;
    for (let at = start; at < start + 3; at += 1) t[at] = t[at]! * rest + layer.t[at]!;
    s[bone] = s[bone]! * rest + layer.s[bone]!;
    const at = bone * 4;
    let x = layer.q[at]!, y = layer.q[at + 1]!, z = layer.q[at + 2]!, w = layer.q[at + 3]!;
    const length = Math.hypot(x, y, z, w);
    if (additive) {
      const scale = (w < 0 ? -weight : weight) / length;
      x *= scale; y *= scale; z *= scale; w = w * scale + 1 - weight;
      const mixed = Math.hypot(x, y, z, w);
      multiplyQuaternion(q[at]!, q[at + 1]!, q[at + 2]!, q[at + 3]!, x / mixed, y / mixed, z / mixed, w / mixed, q, at);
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
  const { rig, weaponTracks } = buffers;
  weaponTracks.first = weaponTracks.second = null;
  weaponTracks.weight = weaponTracks.secondWeight = 0;
  if (input.action?.kind === 'death' && input.corpse !== undefined) {
    poseCorpse(buffers, input.corpse, input.action.age);
    return;
  }
  const { clips, delta, poseClass } = (input.item === null ? undefined : rig.held.get(input.item)) ?? rig.empty;
  clear(buffers);
  const duck = smoothstep(0, 1, input.duck);
  const { vx, vy, cycles } = input.motion;
  const speed = Math.hypot(vx, vy);
  const moving = smoothstep(POSE_CONFIG.moveStart, POSE_CONFIG.moveFull, speed);
  const running = runningWeight(clips, speed);
  const actionCover = layerAction(buffers, clips, input.action ?? null, poseClass, duck);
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
  for (const gait of GAITS) {
    const weight = moving * (gait === 'crouch' ? duck : (1 - duck) * (gait === 'run' ? running : 1 - running));
    const gaitClips = clips.gaits[gait];
    if (gaitClips === null) {
      if (gait === 'crouch') crouching += weight; else standing += weight;
      continue;
    }
    const from = gaitClips[first]!.pose;
    const to = gaitClips[second]!.pose;
    accumulate(buffers, from, phase * (from.frames - 1), base * weight * (1 - toward));
    accumulate(buffers, to, phase * (to.frames - 1), base * weight * toward);
  }
  accumulate(buffers, clips.idle.pose, 0, base * standing);
  accumulate(buffers, clips.idleCrouch.pose, 0, base * crouching);
  normalizeRotations(buffers);
  if (delta !== null && actionCover === 0) addDelta(buffers, delta, duck, moving);
  const kind = input.action?.kind;
  if (kind === 'jump' || kind === 'land') {
    applyLocalClip(buffers, kind === 'jump' ? clips.takeoff : clips.land, input.action!.age);
  }
  if (input.item !== null && input.weaponAction != null
    && (kind === undefined || kind === 'flashed' || kind === 'jump' || kind === 'land' || kind === 'turnLeft' || kind === 'turnRight')) {
    applyWeaponAction(buffers, input.item, input.weaponAction, duck);
  }
  if (kind !== 'death' && input.flinch !== undefined) {
    applyLocalClip(buffers, rig.nativeActions.get(input.flinch.clip), input.flinch.age, input.item === null ? rig.upper : rig.armedFlinch);
  }
  buffers.compose();
  if (kind !== 'ladder') aim(buffers, input.aimPitch ?? 0, angleDelta(input.yaw, input.aimYaw ?? input.yaw));
}

function applyLocalClip(buffers: PoseBuffers, clip: NativeActionClip | undefined, age: number, mask?: Float32Array): void {
  if (clip === undefined || age > clip.duration) return;
  const weight = clipMix(clip, age, Infinity);
  if (weight === 0) return;
  clear(buffers.weapon);
  accumulate(buffers.weapon, clip.pose, clipPhase(clip, age) * (clip.frames - 1), weight);
  mergePose(buffers, buffers.weapon, weight, clip.additive, mask);
}

const CROUCHED_ACTIONS: Readonly<Partial<Record<Action, ClipMotion>>> = {
  jump: 'jumpCrouch',
  plant: 'plantCrouch',
  defuse: 'defuseCrouch',
};

function layerAction(buffers: PoseBuffers, clips: ClassClips, action: ActionSample | null, poseClass: PoseClass, duck: number): number {
  if (action === null) return 0;
  const { kind, age } = action;
  // Blindness is recorded in the replay, but the full-body flash clip
  // replaces the two-handed grip. Keep the weapon stance and its actions.
  if (kind === 'land' || kind === 'death' || kind === 'flashed') return 0;
  if (kind === 'ladder') {
    const { fastSpeedThreshold, enterStartSeconds, enterEndSeconds } = POSE_CONFIG.ladder;
    const speed = action.speed ?? 0;
    const branch = duck > POSE_CONFIG.crouchThreshold ? 2 : Math.abs(speed) > fastSpeedThreshold ? 1 : 0;
    const clip = clips.ladder[branch + (speed < 0 ? 3 : 0)] ?? clips.ladder[branch] ?? clips.ladder[0];
    if (clip === undefined) return 0;
    const cycles = action.phase ?? 0;
    const enter = smoothstep(enterStartSeconds, enterEndSeconds, age);
    accumulate(buffers, clip.pose, (cycles - Math.floor(cycles)) * (clip.frames - 1), enter);
    return enter;
  }
  const own = buffers.rig.actions.get(poseClass);
  const shared = buffers.rig.actions.get(POSE_CONFIG.emptyHanded);
  const standing = own?.get(kind) ?? shared?.get(kind);
  const crouchedKind = CROUCHED_ACTIONS[kind];
  const crouching = crouchedKind === undefined ? undefined : own?.get(crouchedKind) ?? shared?.get(crouchedKind);
  if (standing === undefined && crouching === undefined) return 0;
  const enter = smoothstep(POSE_CONFIG.stance.enterStartSeconds, POSE_CONFIG.stance.enterEndSeconds, age);
  const share = standing === undefined ? 1 : crouching === undefined ? 0 : duck;
  if (standing !== undefined) accumulateStance(buffers, standing, kind, age, (1 - share) * enter);
  if (crouching !== undefined) accumulateStance(buffers, crouching, kind, age, share * enter);
  return enter;
}

function accumulateStance(buffers: PoseBuffers, clip: PlayerClip | NativeActionClip, kind: Action, age: number, weight: number): void {
  // Defuse loops, while the airborne pose holds before the clip's endpoint.
  const phase = clip.duration > 0 ? age / clip.duration : 0;
  const time = kind === 'defuse' ? phase % 1 : Math.min(phase, kind === 'jump' ? POSE_CONFIG.stance.jumpHoldPhase : 1);
  accumulate(buffers, clip.pose, time * (clip.pose.frames - 1), weight);
}

/** Rotate in model space, converting to the bone's parent coordinates before applying. */
function aim(buffers: PoseBuffers, pitch: number, yaw: number): void {
  const { rig, wq, wt } = buffers;
  const spine = rig.aimChain[0]?.bone;
  if (spine === undefined || (pitch === 0 && yaw === 0)) return;
  const { maxPitchDeg, gripPitchScale } = POSE_CONFIG.aim;
  const radians = Math.PI / 180;
  // Positive game pitch points toward the ground; the body's forward axis is +X.
  const down = Math.max(-maxPitchDeg, Math.min(maxPitchDeg, pitch)) * radians;
  const turn = yaw * radians;
  for (const joint of rig.aimChain) {
    rotateLocalAim(buffers, joint.bone, 1, 0, down * joint.pitch);
    rotateLocalAim(buffers, joint.bone, 0, 1, turn * joint.yaw);
  }
  buffers.compose();
  // The CS2 weapon transform branches off at the pelvis. Follow the same
  // aim rotation about the torso even when the rig does not parent it there.
  const sx = wt[spine * 3]!; const sy = wt[spine * 3 + 1]!; const sz = wt[spine * 3 + 2]!;
  const gripPitch = down * gripPitchScale;
  const cd = Math.cos(gripPitch); const sd = Math.sin(gripPitch);
  const ct = Math.cos(turn); const st = Math.sin(turn);
  const dp = Math.sin(gripPitch / 2); const dw = Math.cos(gripPitch / 2);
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

function rotateLocalAim(buffers: PoseBuffers, bone: number, y: number, z: number, angle: number): void {
  const { rig, q, wq } = buffers;
  const parent = rig.parents[bone]!;
  const sin = Math.sin(angle / 2);
  let dx = 0; let dy = y * sin; let dz = z * sin;
  if (parent >= 0) {
    const px = -wq[parent * 4]!; const py = -wq[parent * 4 + 1]!; const pz = -wq[parent * 4 + 2]!;
    const pw = wq[parent * 4 + 3]!;
    const cx = 2 * (py * dz - pz * dy); const cy = -2 * px * dz; const cz = 2 * px * dy;
    dx += pw * cx + py * cz - pz * cy;
    dy += pw * cy + pz * cx - px * cz;
    dz += pw * cz + px * cy - py * cx;
  }
  const at = bone * 4;
  multiplyQuaternion(dx, dy, dz, Math.cos(angle / 2), q[at]!, q[at + 1]!, q[at + 2]!, q[at + 3]!, q, at);
}

/**
 * Model space transforms from local ones, parents first. A bone with `source[bone] >= 0` takes that animation bone's
 * model space transform instead.
 */
function compose(parents: readonly number[], bones: number, t: ArrayLike<number>, q: ArrayLike<number>, s: ArrayLike<number>,
  wt: Float64Array, wq: Float64Array, ws: Float64Array,
  source: SkeletonPose | null = null, sourceBones?: Int16Array): void {
  for (let bone = 0; bone < bones; bone += 1) {
    const matched = source === null ? -1 : sourceBones![bone]!;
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
  readonly wt: Float64Array;
  readonly wq: Float64Array;
  readonly ws: Float64Array;
  readonly matrix: Float64Array;
  readonly local: PoseChannels | null;
  readonly bindRotationCorrection: Float64Array | null;
}

export function poseTarget(rig: PoseRig | PlayerSkeleton | null, model: SkinnedModel): PoseTarget {
  const skeleton = rig === null ? null : 'index' in rig ? rig.kit.skeleton : rig;
  const index = rig === null ? null : 'index' in rig ? rig.index : new Map(rig.bones.map((name, bone) => [name.toLowerCase(), bone]));
  const count = model.skeleton.bones.length;
  const bones = Int16Array.from(model.skeleton.bones, (name) => index?.get(name.toLowerCase()) ?? -1);
  const local = model.attach != null && skeleton !== null
    ? { bones: count, t: new Float64Array(count * 3), q: new Float64Array(count * 4), s: new Float64Array(count) } : null;
  const bindRotationCorrection = local === null ? null : new Float64Array(count * 4);
  if (bindRotationCorrection !== null) {
    const src = skeleton!.bind.rotations;
    const dst = model.skeleton.bind.rotations;
    for (let bone = 0; bone < count; bone += 1) {
      const mapped = bones[bone]!;
      if (mapped < 0) continue;
      const from = mapped * 4, at = bone * 4;
      multiplyQuaternion(dst[at]!, dst[at + 1]!, dst[at + 2]!, dst[at + 3]!,
        -src[from]!, -src[from + 1]!, -src[from + 2]!, src[from + 3]!, bindRotationCorrection, at);
    }
  }
  return { model, bones, local, bindRotationCorrection,
    wt: new Float64Array(count * 3), wq: new Float64Array(count * 4), ws: new Float64Array(count), matrix: new Float64Array(16) };
}

/** The model's skinning matrices for the pose in `buffers`, sixteen per model bone, into `out`. */
export function skinMatrices(buffers: SkeletonPose | null, target: PoseTarget, out: Float32Array): void {
  const { skeleton, inverseBinds } = target.model;
  const { bind } = skeleton;
  const count = skeleton.bones.length;
  if (buffers !== null && target.local !== null) {
    // Weapon VNMSKEL references can put the root at zero while the VMDL bind
    // has a nonzero root (e.g. AK and AWP). Preserve the VMDL reference so
    // the mesh's mount correction removes that offset exactly once.
    const local = target.local;
    retargetWeaponLocals(buffers, target, bind, local);
    compose(skeleton.parents, count, local.t, local.q, local.s, target.wt, target.wq, target.ws);
  } else {
    compose(skeleton.parents, count, bind.translations, bind.rotations, bind.scales, target.wt, target.wq, target.ws, buffers, target.bones);
  }
  for (let bone = 0; bone < count; bone += 1) {
    transformMatrix(target.wt, target.wq, target.ws, bone, target.matrix);
    multiplyMatrix(target.matrix, inverseBinds, bone * 16, out, bone * 16);
  }
}

function retargetWeaponLocals(source: SkeletonPose, target: PoseTarget, bind: PlayerPose, local: PoseChannels): void {
  const sourceBind = source.skeleton.bind;
  const correction = target.bindRotationCorrection!;
  local.t.set(bind.translations);
  local.q.set(bind.rotations);
  local.s.set(bind.scales);
  for (let bone = 0; bone < local.bones; bone += 1) {
    const mapped = target.bones[bone]!;
    if (mapped < 0) continue;
    for (let axis = 0; axis < 3; axis += 1) {
      const from = mapped * 3 + axis, to = bone * 3 + axis;
      local.t[to] = local.t[to]! + source.t[from]! - sourceBind.translations[from]!;
    }
    const from = mapped * 4, at = bone * 4;
    multiplyQuaternion(correction[at]!, correction[at + 1]!, correction[at + 2]!, correction[at + 3]!,
      source.q[from]!, source.q[from + 1]!, source.q[from + 2]!, source.q[from + 3]!, local.q, at);
    local.s[bone] = bind.scales[bone]! * source.s[mapped]! / sourceBind.scales[mapped]!;
  }
}

export function posedBoneMatrix(target: PoseTarget, bone: number, out: Float64Array): void {
  transformMatrix(target.wt, target.wq, target.ws, bone, out);
}

/** A prop's placement in the player's model space, `world(bone) x attach`. */
export function weaponMatrix(buffers: SkeletonPose, attach: ArrayLike<number>, out: Float32Array, bone: number): boolean;
export function weaponMatrix(buffers: PoseBuffers, attach: ArrayLike<number>, out: Float32Array, bone?: number): boolean;
export function weaponMatrix(buffers: SkeletonPose, attach: ArrayLike<number>, out: Float32Array,
  bone = buffers instanceof PoseBuffers ? buffers.rig.wpn : -1): boolean {
  if (bone < 0) return false;
  transformMatrix(buffers.wt, buffers.wq, buffers.ws, bone, buffers.matrix);
  multiplyMatrix(buffers.matrix, attach, 0, out, 0);
  return true;
}

/** An attachment's center in the posed figure's own Source coordinates. */
export function bonePosition(buffers: PoseBuffers, name: string, target: PoseTarget, modelBone: string | undefined, out: Float64Array): void {
  const posedModelBone = modelBone === undefined ? -1 : target.model.skeleton.bones.indexOf(modelBone);
  const transforms = posedModelBone >= 0 ? target.wt : buffers.wt;
  const index = posedModelBone >= 0 ? posedModelBone : buffers.rig.index.get(name) ?? 0;
  out[0] = transforms[index * 3]!; out[1] = transforms[index * 3 + 1]!; out[2] = transforms[index * 3 + 2]!;
}
