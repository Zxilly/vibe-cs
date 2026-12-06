import {
  AdditiveBlending, type BufferGeometry, CylinderGeometry, Data3DTexture, DataTexture, DynamicDrawUsage,
  Float32BufferAttribute, FloatType, Group, InstancedBufferAttribute, InstancedBufferGeometry, InstancedMesh,
  LinearFilter, Mesh, NearestFilter, NormalBlending, Object3D, Quaternion, RedFormat, RGBAFormat, UnsignedByteType,
  Vector3, Vector4, type Texture,
} from 'three';
import {
  Break,
  Continue,
  Discard,
  Fn,
  If,
  Loop,
  abs,
  attribute,
  cameraPosition,
  cameraProjectionMatrix,
  cameraViewMatrix,
  clamp,
  cos,
  cross,
  dFdx,
  dFdy,
  dot,
  exp2,
  float,
  floor,
  fwidth,
  int,
  inverseSqrt,
  ivec2,
  length,
  mat2,
  max,
  min,
  mix,
  modelViewMatrix,
  normalWorld,
  normalize,
  positionLocal,
  positionWorld,
  pow,
  reflect,
  select,
  sin,
  smoothstep,
  sqrt,
  texture,
  texture3D,
  textureLoad,
  uniform,
  uniformArray,
  varying,
  varyingProperty,
  vec2,
  vec3,
  vec4,
} from 'three/tsl';
import { NodeMaterial, type Node, type TextureNode, type UniformNode } from 'three/webgpu';

import type { NativeUtilitySpriteBundle, NativeUtilitySprites } from '../../data/utilitySprites';
import type { UtilitySpriteAtlas } from '../../data/utilitySpriteBinary';
import type { ReplayBulletTrace, ReplayFrameRecord } from '../../shared/desktop/dto';
import { frameIndexAtTick, replayEventsBetween } from '../map/replayModel';
import { fireCurve, fireFrameAt, fireMovement, type FireCurveKey, type FireSequence } from './fireSheetAnimation';
import type { MapActorProbeUniforms } from './mapActorProbes';
import { effectLighting } from './mapAmbientEffects';
import { createTexture } from './mapSceneTextures';
import type { PlayerReplayEvents } from './playerPose';
import type { RagdollSurfaceQuery as WorldSurfaceQuery } from './playerRagdoll';
import { sourcePoint } from './sceneMath';
import { particleCurve, particleGrowth, particleRange } from './utilityParticles';
import { bulletSurfaceContact, type WorldSurfaceQuery as BulletSurfaceQuery } from './worldDecals';
import type { C4PointLight } from './worldDynamics';

type Point = Readonly<Pick<Vector3, 'x' | 'y' | 'z'>>;
export type CombatPerspective = 'world' | 'viewmodel';
export const MUZZLE_LIGHT_SLOTS = 4;

export function dynamicPointLightUniforms() {
  const posRadius = Array.from({ length: MUZZLE_LIGHT_SLOTS }, () => new Vector4(0, 0, 0, 0));
  const colorIntensity = Array.from({ length: MUZZLE_LIGHT_SLOTS }, () => new Vector4(0, 0, 0, 0));
  return {
    uDynamicPointCount: uniform(0, 'int'),
    uDynamicPointPosRadius: { value: posRadius },
    uDynamicPointColorIntensity: { value: colorIntensity },
    tslPosRadius: uniformArray<'vec4'>(posRadius, 'vec4'),
    tslColorIntensity: uniformArray<'vec4'>(colorIntensity, 'vec4'),
  };
}

export type DynamicPointLightUniforms = ReturnType<typeof dynamicPointLightUniforms>;

/** Evaluates dynamic muzzle-flash and C4 point lights at a world-space surface point. */
export function tslEvaluateDynamicPointLights(
  worldPosNode: Node<'vec3'>,
  worldNormalNode: Node<'vec3'>,
  uniforms: DynamicPointLightUniforms,
): Node<'vec3'> {
  return Fn(() => {
    const light = vec3(0.0).toVar();
    Loop({ start: int(0), end: int(MUZZLE_LIGHT_SLOTS), type: 'int', condition: '<' }, ({ i }) => {
      If(i.greaterThanEqual(uniforms.uDynamicPointCount), () => {
        Break();
      });
      const pr = uniforms.tslPosRadius.element(i);
      const toLight = pr.xyz.sub(worldPosNode);
      const d2 = dot(toLight, toLight);
      const r2 = pr.w.mul(pr.w);
      If(d2.greaterThanEqual(r2), () => {
        Continue();
      });
      const ci = uniforms.tslColorIntensity.element(i);
      const radial = max(float(0.0), float(1.0).sub(d2.div(max(r2, float(1e-6)))));
      const facing = max(float(0.0), dot(worldNormalNode, toLight).mul(inverseSqrt(max(d2, float(0.01)))));
      const atten = ci.w.mul(facing).mul(radial).mul(radial).div(float(1.0).add(d2.mul(0.002)));
      light.addAssign(ci.rgb.mul(atten));
    });
    return light;
  })();
}

export interface CombatShot {
  readonly kind: 'shot';
  readonly id: number;
  readonly tick: number;
  readonly actorId: string;
  readonly weaponItem: number;
  /** Shot ordinal within this weapon's cadence. Omit if the replay has no ordinal. */
  readonly shotIndex?: number;
  readonly suppressed?: boolean;
  /** Selects muzzle_flash2 / the second eject attachment for dual-wield poses. */
  readonly secondary?: boolean;
  readonly shellDelaySeconds?: number;
  /** A confirmed trajectory, in world coordinates, including for a scoped POV. */
  readonly trace?: { readonly start: Point; readonly end: Point };
}

export type CombatSurface = 'concrete' | 'metal' | 'wood' | 'glass' | 'water' | 'dirt';
export type CombatBulletTrace = ReplayBulletTrace & { readonly surface?: CombatSurface };

export interface CombatImpact {
  readonly kind: 'impact';
  readonly id: number;
  readonly tick: number;
  /** Confirmed surface contact. Unknown material draws dust without invented sparks. */
  readonly point: Point;
  readonly normal: Point;
  readonly surface?: CombatSurface;
  /** Incoming direction in world coordinates, for reflected metal sparks. */
  readonly direction?: Point;
}

export interface CombatHit {
  readonly kind: 'hit';
  readonly id: number;
  readonly tick: number;
  readonly victimFeet: Point;
  readonly point?: Point;
  /** Incoming world-space direction, using a matched shot or damage evidence. */
  readonly direction: Point;
  readonly hitgroup: 'head' | 'chest' | 'stomach' | 'other';
  readonly duck?: number;
  readonly helmetDink?: boolean;
}

interface CombatTrace {
  readonly kind: 'trace';
  readonly id: number;
  readonly tick: number;
  readonly start: Point;
  readonly end: Point;
}

export type CombatEvent = CombatShot | CombatImpact | CombatHit | CombatTrace;

export interface CombatAttachmentPose {
  hasMuzzle: boolean;
  readonly muzzle: Vector3;
  readonly muzzleDirection: Vector3;
  hasShell: boolean;
  readonly shell: Vector3;
  readonly shellDirection: Vector3;
  /** Optional sampled floor contact in this layer's coordinates. */
  shellFloorY: number;
}

/** Sample the muzzle at shot.tick and the eject attachment at shellTick. */
export type ResolveCombatAttachments = (
  shot: CombatShot, perspective: CombatPerspective, out: CombatAttachmentPose, shellTick: number,
) => void;

export interface CombatFrame {
  readonly currentTick: number;
  readonly tickRate: number;
  readonly cameraPosition: Point;
  /** Only set while the observed actor uses a first-person camera. */
  readonly povActorId: string | null;
  readonly viewmodelVisible: boolean;
  readonly showSuppressedTracers?: boolean;
  readonly resolveAttachments: ResolveCombatAttachments;
  readonly objectiveLight?: C4PointLight;
}

/** The trace table has no shooter ID. Match same-tick origins to recorded eyes. */
export function replayCombatEvents(
  frames: readonly ReplayFrameRecord[], traces: readonly CombatBulletTrace[],
  events: PlayerReplayEvents | undefined, surface: BulletSurfaceQuery | null,
): CombatEvent[] {
  const result: CombatEvent[] = [];
  const point = (source: readonly [number, number, number]) => new Vector3(...sourcePoint(source));
  const first = frames[0]?.tick ?? Infinity;
  const last = frames.at(-1)?.tick ?? -Infinity;
  const frameAt = (tick: number) => frames[frameIndexAtTick(frames, tick)];
  type MatchedShot = CombatShot & { trace?: CombatShot['trace'] };
  const shots = new Map<number, { shot: MatchedShot; eye: Vector3 }[]>();
  const shotCounts = new Map<string, number>();
  for (const frame of frames) for (const fire of frame.weapon_fires ?? []) {
    const player = frameAt(fire.tick)?.players.find((entry) => entry.id === fire.player_id)
      ?? frame.players.find((entry) => entry.id === fire.player_id);
    if (player === undefined) continue;
    const weapon = `${fire.player_id}/${fire.weapon_entity}/${fire.weapon_item}`;
    const shotIndex = shotCounts.get(weapon) ?? 0;
    shotCounts.set(weapon, shotIndex + 1);
    const shot: MatchedShot = { kind: 'shot', id: result.length, tick: fire.tick, actorId: fire.player_id,
      weaponItem: fire.weapon_item, suppressed: fire.silenced, shotIndex,
      secondary: fire.weapon_item === 2 && shotIndex % 2 !== 0 };
    result.push(shot);
    const eye = point(player.position);
    eye.y += player.motion?.eye_offset_z ?? 64 - 18 * player.duck;
    let bucket = shots.get(shot.tick);
    if (bucket === undefined) { bucket = []; shots.set(shot.tick, bucket); }
    bucket.push({ shot, eye });
  }
  for (const trace of replayEventsBetween(traces, first, last)) {
    const start = point(trace.start), end = point(trace.end);
    let match: MatchedShot | undefined;
    let distance = 96 ** 2;
    for (const { shot, eye } of shots.get(trace.tick) ?? []) {
      const d = eye.distanceToSquared(start);
      if (d < distance) { distance = d; match = shot; }
    }
    if (match !== undefined && match.trace === undefined) match.trace = { start, end };
    else if (match === undefined) result.push({ kind: 'trace', id: result.length, tick: trace.tick, start, end });
    if (surface === null) continue;
    const contact = bulletSurfaceContact(trace, surface);
    if (contact !== null) {
      const material = trace.surface ?? contact.material;
      result.push({ kind: 'impact', id: result.length, tick: trace.tick,
        point: point(contact.position), normal: point(contact.normal), direction: end.clone().sub(start).normalize(),
        ...(material === undefined ? {} : { surface: material }) });
    }
  }
  for (const hurt of replayEventsBetween(events?.hurtEvents ?? [], first, last)) {
    if (hurt.damage <= 0) continue;
    const frame = frameAt(hurt.tick);
    const victim = frame?.players.find((entry) => entry.id === hurt.victim_player_id);
    if (victim === undefined) continue;
    const attacker = frame?.players.find((entry) => entry.id === hurt.attacker_player_id);
    const victimFeet = point(victim.position);
    const direction = attacker === undefined ? new Vector3(0, 1, 0) : victimFeet.clone().sub(point(attacker.position)).normalize();
    const headImpact = hurt.headshot ? replayEventsBetween(events?.deathEvents ?? [], hurt.tick, hurt.tick)
      .find((death) => death.victim_player_id === hurt.victim_player_id && death.attacker_player_id === hurt.attacker_player_id)
      ?.ragdoll?.impact_position : null;
    result.push({ kind: 'hit', id: result.length, tick: hurt.tick, victimFeet, direction, duck: victim.duck,
      ...(headImpact == null ? {} : { point: point(headImpact) }),
      hitgroup: hurt.headshot ? 'head' : hurt.hitgroup === 2 ? 'chest' : hurt.hitgroup === 3 ? 'stomach' : 'other',
      helmetDink: hurt.headshot && hurt.armor_damage > 0 });
  }
  return result;
}

/**
 * Projection-aligned textures. The optional smoke texture stores transmittance in
 * R and first significant smoke depth in G (device depth, near 0 / far 1).
 * The opaque depth texture is useful when drawing effects into a depthless bloom target.
 */
export interface CombatOcclusion {
  readonly opaqueDepth: Texture | null;
  readonly smoke: Texture | null;
}

const MAX_EVENTS_PER_FRAME = 256;
const MAX_SHELL_DELAY = 0.9;
export const SHELL_SECONDS = 1.8;
const FALLBACK_SHELL_SECONDS = 1.2;
const MAX_EVENT_SECONDS = SHELL_SECONDS + MAX_SHELL_DELAY;
const SHELL_HZ = 60;
const SHELL_RADIUS = 1.2;
const SHELL_HALF_LENGTH = 0.58;
const SHELL_BASE_RADIUS = 0.25;
const SHELL_TIP_RADIUS = 0.21;
const SHELL_SIDES = 7;
const SHELL_RING = Array.from({ length: SHELL_SIDES }, (_, i) => {
  const angle = i / SHELL_SIDES * Math.PI * 2;
  return [Math.sin(angle), Math.cos(angle)] as const;
});
const SHELL_POSE_SIZE = 7;
const SHELL_UP = new Vector3(0, 1, 0);
const MAX_CACHED_SHELLS = 256;
const gravity = 320;
const clamp01 = (x: number) => Math.max(0, Math.min(1, x));
const COMBAT_SHEETS = ['muzzleFire', 'muzzleFlame', 'muzzleAlternate', 'muzzleSmoke', 'impactSpark',
  'impactDust', 'bloodSpray', 'headshot'] as const satisfies readonly (keyof NativeUtilitySprites['sheets'])[];
type CombatSheet = typeof COMBAT_SHEETS[number];
const COMBAT_TEXTURES = [...COMBAT_SHEETS, 'tracer', 'muzzleGlow'] as const;
const FULL_IMAGE = [0, 0, 1, 1] as const;
const MUZZLE_TONGUE = 1;
const MUZZLE_ATTACHMENT_SECONDS = 0.20;
const MUZZLE_CORE_SECONDS = 0.05;
const COMPENSATOR_DELAY = 0.0075;
const PRIMARY_FLASH_FADE = 0.015;
const STONE_CHIP = 9;
const WOOD_SPLINTER = 10;
const GLASS_SHARD = 11;
const WATER_DROPLET = 12;
const WATER_RING = 13;
const BLOOD_MIST = 14;
const impactDust = {
  concrete: [0.55, 0.48, 0.39, 0.53, 0.40],
  dirt: [0.44, 0.32, 0.20, 0.65, 0.46],
  wood: [0.58, 0.40, 0.22, 0.33, 0.33],
  metal: [0.47, 0.42, 0.37, 0.17, 0.25],
  unknown: [0.47, 0.36, 0.25, 0.48, 0.40],
} as const;
const impactDebris = {
  concrete: { shape: STONE_CHIP, count: 4, speed: 38, spread: 48, life: 0.23, size: 0.74, color: [0.65, 0.55, 0.43] },
  dirt: { shape: STONE_CHIP, count: 3, speed: 33, spread: 50, life: 0.24, size: 0.6, color: [0.52, 0.35, 0.21] },
  wood: { shape: WOOD_SPLINTER, count: 7, speed: 50, spread: 58, life: 0.29, size: 1.8, color: [0.79, 0.49, 0.24] },
  glass: { shape: GLASS_SHARD, count: 9, speed: 62, spread: 82, life: 0.24, size: 1.4, color: [1.3, 1.55, 1.65] },
  water: { shape: WATER_DROPLET, count: 11, speed: 36, spread: 78, life: 0.22, size: 1.15, color: [0.92, 1.04, 1.12] },
} as const;
type SpriteFrame = FireSequence['frames'][number];
const PISTOLS = new Set([1, 2, 3, 4, 30, 32, 36, 61, 63, 64]);
const RIFLES = new Set([7, 8, 10, 13, 16, 39, 60]);

// DATA from particles/unified_weapon_fx in CS2's pak01. These are the
// particle-field-18 radius splines, before the renderer's radius scale.
const akFlashRadius: readonly FireCurveKey[] = [
  [0, 4.636, 33.635643], [0.159474, 10, 6.992], [0.478421, 7.98112, -8.511557],
  [0.66152, 5.7268, -10.038443], [1, 2.74528, -8.808568],
];
const akAlternateRadius: readonly FireCurveKey[] = [
  [0, 3.43208, 38.002357], [0.104183, 7.39128, 6.669774], [0.364642, 5.86416, -5.405785],
  [0.648252, 4.45016, -5.697324], [1, 2.244319, -6.271082],
];
const pistolFlashRadius: readonly FireCurveKey[] = [
  [0, 2.212, 33.391228], [0.053547, 4, 0], [0.624095, 2.212, -1.479376], [1, 2.59984, 1.031752],
];
const sniperFlashRadius: readonly FireCurveKey[] = [
  [0, 9.30048, 4.014896], [0.611802, 11.7568, -1.767692], [1.645535, 6.39168, -1.869643],
  [4, 5.42208, -0.411813],
];

const rgb = (r: number, g: number, b: number) => [r / 255, g / 255, b / 255] as const;
const gasColorMin = rgb(198, 131, 80);
const gasColorMax = rgb(216, 216, 216);
const alternateGasTint = rgb(205, 133, 63);
const compensatorTint = rgb(219, 162, 105);
const compensatorBloomTint = rgb(230, 176, 89);
const rifleCoronaTint = rgb(255, 210, 100);
const rifleRadiance = {
  world: {
    gas: [1.22, 1.17, 1.1], core: [2.05, 1.82, 1.12], glow: [2.2, 1.80, 0.91],
    gasRadius: 1, coreRadius: 1.83, glowRadius: 7.2, coreYOffset: -2.5,
    lightRadius: 102, lightIntensity: 19.55, lightGreen: 0.48, lightBlue: 0.15,
  },
  viewmodel: {
    gas: [1.0, 0.65, 0.25], core: [1.18, 0.99, 0.38], glow: [0.69, 0.32, 0.14],
    gasRadius: 0.87, coreRadius: 0.8, glowRadius: 9.4, coreYOffset: 0,
    lightRadius: 110, lightIntensity: 38, lightGreen: 0.34, lightBlue: 0.08,
  },
} as const;
const smokeTint = rgb(169, 168, 166);
const lerp = (min: number, max: number, t: number) => min + (max - min) * t;

// WebGL transfer fitted to the two native Mirage AK captures. Keep these
// gains separate from the authored VPCF parameters above. Our HDR target
// combines the contributions of Source 2's scene and effects-bloom draws.
const muzzleRadiance = {
  world: {
    gas: [1, 1.5, 1.1], core: [1.6, 1.75, 0.65], glow: [2.1, 2.5, 0.85],
    gasRadius: 1, coreRadius: 1.7, glowRadius: 7.2,
  },
  viewmodel: {
    gas: [0.65, 0.65, 0.20], core: [0.90, 1.1, 0.30], glow: [0.37, 0.407, 0.1554],
    gasRadius: 0.87, coreRadius: 0.8, glowRadius: 8.8,
  },
} as const;

interface CombatPlaceholders {
  readonly sprite: DataTexture;
  readonly depth: DataTexture;
  readonly floatRGBA: DataTexture;
  readonly volumeRGBA: Data3DTexture;
  readonly volumeRed: Data3DTexture;
}

function createCombatPlaceholders(): CombatPlaceholders {
  const sprite = new DataTexture(new Uint8Array([0, 0, 0, 0]), 1, 1, RGBAFormat, UnsignedByteType);
  sprite.minFilter = sprite.magFilter = LinearFilter;
  sprite.needsUpdate = true;

  const depth = new DataTexture(new Float32Array([1]), 1, 1, RedFormat, FloatType);
  depth.minFilter = depth.magFilter = NearestFilter;
  depth.needsUpdate = true;

  const floatRGBA = new DataTexture(new Float32Array(24), 6, 1, RGBAFormat, FloatType);
  floatRGBA.minFilter = floatRGBA.magFilter = NearestFilter;
  floatRGBA.needsUpdate = true;

  const volumeRGBA = new Data3DTexture(new Uint8Array([128, 128, 128, 255]), 1, 1, 1);
  volumeRGBA.format = RGBAFormat;
  volumeRGBA.type = UnsignedByteType;
  volumeRGBA.minFilter = volumeRGBA.magFilter = LinearFilter;
  volumeRGBA.needsUpdate = true;

  const volumeRed = new Data3DTexture(new Uint8Array([255]), 1, 1, 1);
  volumeRed.format = RedFormat;
  volumeRed.type = UnsignedByteType;
  volumeRed.minFilter = volumeRed.magFilter = LinearFilter;
  volumeRed.needsUpdate = true;

  return { sprite, depth, floatRGBA, volumeRGBA, volumeRed };
}

function disposeCombatPlaceholders(p: CombatPlaceholders): void {
  p.sprite.dispose();
  p.depth.dispose();
  p.floatRGBA.dispose();
  p.volumeRGBA.dispose();
  p.volumeRed.dispose();
}

interface CombatSpriteUniforms {
  readonly maps: TextureNode[];
  readonly textures: (Texture | null)[];
  readonly hasNativeSprites: UniformNode<'float', number>;
}

function createSpriteUniforms(placeholder: DataTexture): CombatSpriteUniforms {
  return {
    maps: COMBAT_TEXTURES.map(() => texture(placeholder)),
    textures: COMBAT_TEXTURES.map(() => null as Texture | null),
    hasNativeSprites: uniform(0),
  };
}

function noise(id: number, salt: number): number {
  let n = Math.imul(id ^ Math.imul(salt, 0x9e3779b9), 0x85ebca6b);
  n = Math.imul(n ^ (n >>> 13), 0xc2b2ae35);
  return ((n ^ (n >>> 16)) >>> 0) / 4294967296;
}

function finitePoint(point: Point): boolean {
  return Number.isFinite(point.x) && Number.isFinite(point.y) && Number.isFinite(point.z);
}

function validEvent(event: CombatEvent): boolean {
  if (!Number.isFinite(event.tick) || !Number.isSafeInteger(event.id)) return false;
  if (event.kind === 'hit') return finitePoint(event.victimFeet) && finitePoint(event.direction) && (!event.point || finitePoint(event.point));
  if (event.kind === 'impact') return finitePoint(event.point) && finitePoint(event.normal)
    && Math.hypot(event.normal.x, event.normal.y, event.normal.z) > 0
    && (event.direction === undefined || finitePoint(event.direction));
  if (event.kind === 'trace') return finitePoint(event.start) && finitePoint(event.end);
  return event.trace === undefined || (finitePoint(event.trace.start) && finitePoint(event.trace.end));
}

export function combatShotHasTracer(shot: CombatShot, showSuppressed = false): boolean {
  const suppressed = shot.suppressed ?? (shot.weaponItem === 60 || shot.weaponItem === 61);
  // Scoped rifles and semi-auto sidearms can show the single confirmed shot.
  const cadence = shot.weaponItem === 7 || shot.weaponItem === 16 || shot.weaponItem === 60 ? 3 : 1;
  return shot.trace !== undefined && (!suppressed || showSuppressed) && (shot.shotIndex ?? 0) % cadence === 0;
}

/** Analytic first impact and damped bounces, in Source units. */
export function sampleCombatCasing(age: number, origin: Point, velocity: Point, floorY: number, out: Vector3): Vector3 {
  const height = origin.y - floorY;
  const firstHit = height >= 0 && Number.isFinite(floorY)
    ? (velocity.y + Math.sqrt(velocity.y * velocity.y + 2 * gravity * height)) / gravity : Infinity;
  if (age <= firstHit) return out.set(origin.x + velocity.x * age,
    origin.y + velocity.y * age - 0.5 * gravity * age * age, origin.z + velocity.z * age);
  const elapsed = age - firstHit;
  let vertical = (gravity * firstHit - velocity.y) * 0.38;
  let t = elapsed;
  let bounce = 2 * vertical / gravity;
  // At most three visible arcs. After that the casing is in rolling contact.
  for (let i = 0; i < 3 && bounce > 0 && t >= bounce; i++) {
    t -= bounce;
    vertical *= 0.38;
    bounce = 2 * vertical / gravity;
  }
  const travel = firstHit + 0.075 * (1 - Math.exp(-8 * elapsed));
  return out.set(origin.x + velocity.x * travel,
    floorY + (t < bounce ? Math.max(0, vertical * t - 0.5 * gravity * t * t) : 0), origin.z + velocity.z * travel);
}

function simulateCasing(
  surface: WorldSurfaceQuery, origin: Vector3, launch: Vector3, seed: number, scale: number, tick: number, tickRate: number,
): Float64Array {
  const dt = 1 / SHELL_HZ;
  const steps = SHELL_SECONDS * SHELL_HZ;
  const poses = new Float64Array((steps + 1) * SHELL_POSE_SIZE);
  const centre = origin.clone();
  const velocity = launch.clone();
  const spinAxis = new Vector3(1, 0.7, 1.2).normalize();
  const rotation = new Quaternion().setFromAxisAngle(spinAxis, seed * 6.28);
  const turn = new Quaternion();
  const target = new Quaternion();
  const contactNormal = new Vector3();
  const supportNormal = new Vector3(0, 1, 0);
  const axis = new Vector3(), tangent = new Vector3(), visible = new Vector3(), localNormal = new Vector3();
  let spin = 10 + 14 * seed;
  let settle = 0;
  const write = (step: number) => {
    const offset = step * SHELL_POSE_SIZE;
    visible.copy(centre);
    if (settle > 0) {
      const { x, y, z } = localNormal.copy(supportNormal).applyQuaternion(turn.copy(rotation).invert());
      let radial = 0;
      for (const [sx, sz] of SHELL_RING) radial = Math.max(radial, -x * sx - z * sz);
      const extent = scale * Math.max(SHELL_BASE_RADIUS * radial + SHELL_HALF_LENGTH * y,
        SHELL_TIP_RADIUS * radial - SHELL_HALF_LENGTH * y);
      visible.addScaledVector(supportNormal, settle * (extent - SHELL_RADIUS));
    }
    visible.toArray(poses, offset);
    rotation.toArray(poses, offset + 3);
  };
  const contact = (depth: number, normal: Vector3) => {
    centre.addScaledVector(normal, depth);
    const normalSpeed = velocity.dot(normal);
    if (normalSpeed >= 0) return;
    const restitution = normal.y >= 0.65 ? normalSpeed < -14 ? 0.38 : 0 : 0.48;
    const impulse = -(1 + restitution) * normalSpeed;
    tangent.copy(velocity).addScaledVector(normal, -normalSpeed);
    const friction = Math.min(tangent.length(), (normal.y >= 0.65 ? 0.42 : 0.28) * impulse);
    velocity.addScaledVector(normal, impulse).addScaledVector(tangent.normalize(), -friction);
    spin *= normal.y >= 0.65 ? 0.68 : 0.80;
  };
  write(0);
  for (let step = 1; step <= steps; step++) {
    velocity.y -= gravity * dt;
    // Limit distance between overlap probes so the centre cannot cross a thin wall
    // before the sphere sees its near face, including on faster downward steps.
    const probes = Math.max(1, Math.ceil(velocity.length() * dt / (0.75 * SHELL_RADIUS)));
    let supported = false;
    for (let probe = 1; probe <= probes; probe++) {
      const sampleTick = tick + (step - 1 + probe / probes) * dt * tickRate;
      const previousY = centre.y;
      centre.addScaledVector(velocity, dt / probes);
      let floorContact = false;
      for (let i = 0; i < 3; i++) {
        const hit = surface.resolveCollision?.([centre.x, -centre.z, centre.y], SHELL_RADIUS, sampleTick);
        if (hit == null) break;
        contactNormal.fromArray(sourcePoint(hit.normal));
        if (contactNormal.y >= 0.65) {
          floorContact = supported = true;
          supportNormal.copy(contactNormal);
        }
        contact(hit.depth + 1e-6, contactNormal);
      }
      const floor = surface.sampleGround(centre.x, -centre.z, centre.y, sampleTick);
      if (!floorContact && floor !== null && previousY >= floor && centre.y < floor + SHELL_RADIUS) {
        supported = true;
        supportNormal.copy(SHELL_UP);
        contact(floor + SHELL_RADIUS - centre.y, SHELL_UP);
      }
    }
    settle = supported && velocity.lengthSq() < 100 ? Math.min(1, settle + dt * 12) : Math.max(0, settle - dt * 12);
    if (settle < 1) rotation.premultiply(turn.setFromAxisAngle(spinAxis, spin * dt)).normalize();
    spin *= 0.992;
    if (settle > 0) {
      axis.copy(SHELL_UP).applyQuaternion(rotation);
      tangent.copy(axis).addScaledVector(supportNormal, -axis.dot(supportNormal));
      if (tangent.lengthSq() < 1e-8) tangent.crossVectors(spinAxis, supportNormal);
      target.setFromUnitVectors(axis, tangent.normalize()).multiply(rotation);
      rotation.slerp(target, settle);
    }
    write(step);
  }
  return poses;
}

function sampleCasingPath(poses: Float64Array, age: number, pose: Object3D, position: Vector3, rotation: Quaternion): void {
  const sample = age * SHELL_HZ;
  const step = Math.floor(sample);
  const first = step * SHELL_POSE_SIZE;
  const next = Math.min(first + SHELL_POSE_SIZE, poses.length - SHELL_POSE_SIZE);
  const blend = sample - step;
  pose.position.fromArray(poses, first).lerp(position.fromArray(poses, next), blend);
  pose.quaternion.fromArray(poses, first + 3).slerp(rotation.fromArray(poses, next + 3), blend);
}

interface CombatOcclusionUniforms {
  readonly opaqueDepth: TextureNode;
  readonly smoke: TextureNode;
  readonly hasOpaqueDepth: UniformNode<'float', number>;
  readonly hasSmoke: UniformNode<'float', number>;
  currentOpaqueDepth: Texture | null;
  currentSmoke: Texture | null;
}

function createOcclusionUniforms(placeholders: CombatPlaceholders): CombatOcclusionUniforms {
  return {
    opaqueDepth: texture(placeholders.depth),
    smoke: texture(placeholders.sprite),
    hasOpaqueDepth: uniform(0),
    hasSmoke: uniform(0),
    currentOpaqueDepth: null,
    currentSmoke: null,
  };
}

function tslCombatVisibility(clipPos: Node<'vec4'>, occlusion: CombatOcclusionUniforms): Node<'float'> {
  const ndc = clipPos.xy.div(clipPos.w);
  const uv = vec2(ndc.x.mul(0.5).add(0.5), float(0.5).sub(ndc.y.mul(0.5)));
  const fragZ = clipPos.z.div(clipPos.w);
  const vis = float(1.0).toVar();
  If(occlusion.hasOpaqueDepth.greaterThan(0.5), () => {
    const opaqueZ = occlusion.opaqueDepth.sample(uv).r;
    If(fragZ.greaterThan(opaqueZ.add(0.000001)), () => {
      vis.assign(0.0);
    });
  });
  If(vis.greaterThan(0.0).and(occlusion.hasSmoke.greaterThan(0.5)), () => {
    const medium = occlusion.smoke.sample(uv).rg;
    vis.assign(mix(float(1.0), medium.x, smoothstep(medium.y, medium.y.add(0.0003), fragZ)));
  });
  return vis;
}

interface CasingProbeUniforms {
  readonly actorProbes: ReturnType<typeof texture3D>;
  readonly probeOrigin: UniformNode<'vec3', Vector3>;
  readonly probeInvSize: UniformNode<'vec3', Vector3>;
  readonly probeHalfTexel: UniformNode<'vec3', Vector3>;
  readonly hasActorProbes: UniformNode<'float', number>;
  readonly actorProbeCube: ReturnType<typeof texture3D>;
  readonly actorProbeSun: ReturnType<typeof texture3D>;
  readonly actorProbeBoxes: TextureNode;
  readonly actorProbeFaceSize: UniformNode<'vec3', Vector3>;
  readonly actorProbeBoxCount: UniformNode<'int', number>;
  readonly sunDirection: UniformNode<'vec3', Vector3>;
  readonly sunColor: UniformNode<'vec3', Vector3>;
  readonly probePosition: UniformNode<'vec3', Vector3>;
  readonly inEye: UniformNode<'float', number>;
}

function createCasingUniforms(placeholders: CombatPlaceholders, inEye: boolean): CasingProbeUniforms {
  return {
    actorProbes: texture3D(placeholders.volumeRGBA),
    probeOrigin: uniform(new Vector3()),
    probeInvSize: uniform(new Vector3()),
    probeHalfTexel: uniform(new Vector3()),
    hasActorProbes: uniform(0),
    actorProbeCube: texture3D(placeholders.volumeRGBA),
    actorProbeSun: texture3D(placeholders.volumeRed),
    actorProbeBoxes: texture(placeholders.floatRGBA),
    actorProbeFaceSize: uniform(new Vector3(1, 1, 1)),
    actorProbeBoxCount: uniform(0, 'int'),
    sunDirection: uniform(new Vector3(0, 1, 0)),
    sunColor: uniform(new Vector3()),
    probePosition: uniform(new Vector3()),
    inEye: uniform(inEye ? 1 : 0),
  };
}

function syncActorProbeUniforms(target: CasingProbeUniforms, source: MapActorProbeUniforms, placeholders: CombatPlaceholders): void {
  target.actorProbes.value = source.actorProbes.value ?? placeholders.volumeRGBA;
  target.probeOrigin.value.copy(source.probeOrigin.value);
  target.probeInvSize.value.copy(source.probeInvSize.value);
  target.probeHalfTexel.value.copy(source.probeHalfTexel.value);
  target.hasActorProbes.value = source.hasActorProbes.value && source.actorProbes.value !== null ? 1 : 0;
  target.actorProbeCube.value = source.actorProbeCube.value ?? placeholders.volumeRGBA;
  target.actorProbeSun.value = source.actorProbeSun.value ?? placeholders.volumeRed;
  target.actorProbeBoxes.value = source.actorProbeBoxes.value ?? placeholders.floatRGBA;
  target.actorProbeFaceSize.value.copy(source.actorProbeFaceSize.value);
  target.actorProbeBoxCount.value = source.actorProbeCube.value !== null ? source.actorProbeBoxCount.value : 0;
}

function evaluateDirectionalProbe(
  worldPos: Node<'vec3'>,
  worldNormal: Node<'vec3'>,
  u: CasingProbeUniforms,
): Node<'vec4'> {
  const lighting = vec4(0.5, 0.5, 0.5, 1.0).toVar();
  If(u.actorProbeBoxCount.greaterThan(int(0)), () => {
    const p = vec4(worldPos.x, worldPos.z.negate(), worldPos.y, 1.0);
    const selected = int(0).toVar();
    const bestUv = vec3(0.0).toVar();
    const nearest = float(1e30).toVar();
    Loop({ start: int(0), end: u.actorProbeBoxCount, type: 'int', condition: '<' }, ({ i }) => {
      const b0 = textureLoad(u.actorProbeBoxes, ivec2(int(0), i), int(0));
      const b1 = textureLoad(u.actorProbeBoxes, ivec2(int(1), i), int(0));
      const b2 = textureLoad(u.actorProbeBoxes, ivec2(int(2), i), int(0));
      const q = vec3(dot(p, b0), dot(p, b1), dot(p, b2));
      const outside = q.sub(clamp(q, 0.0, 1.0));
      const isInside = outside.x.equal(0.0).and(outside.y.equal(0.0)).and(outside.z.equal(0.0));
      If(isInside, () => {
        selected.assign(i);
        bestUv.assign(q);
        Break();
      });
      const b3 = textureLoad(u.actorProbeBoxes, ivec2(int(3), i), int(0)).xyz;
      const scaled = outside.mul(b3);
      const distSq = dot(scaled, scaled);
      If(distSq.lessThan(nearest), () => {
        nearest.assign(distSq);
        selected.assign(i);
        bestUv.assign(q);
      });
    });
    const size = textureLoad(u.actorProbeBoxes, ivec2(int(5), selected), int(0)).xyz;
    const base = textureLoad(u.actorProbeBoxes, ivec2(int(4), selected), int(0)).xyz;
    const texel = base.add(clamp(bestUv.mul(size), vec3(0.5), size.sub(0.5)));
    const n = vec3(worldNormal.x, worldNormal.z.negate(), worldNormal.y);
    const negX = select(n.x.lessThan(0.0), u.actorProbeFaceSize.y, float(0.0));
    const negY = select(n.y.lessThan(0.0), u.actorProbeFaceSize.y, float(0.0));
    const negZ = select(n.z.lessThan(0.0), u.actorProbeFaceSize.y, float(0.0));
    const invSize = vec3(1.0).div(u.actorProbeFaceSize.mul(vec3(3.0, 2.0, 1.0)));
    const cx = u.actorProbeCube.sample(texel.add(vec3(0.0, negX, 0.0)).mul(invSize)).level(float(0)).rgb;
    const cy = u.actorProbeCube.sample(texel.add(vec3(u.actorProbeFaceSize.x, negY, 0.0)).mul(invSize)).level(float(0)).rgb;
    const cz = u.actorProbeCube.sample(texel.add(vec3(u.actorProbeFaceSize.x.mul(2.0), negZ, 0.0)).mul(invSize)).level(float(0)).rgb;
    const sun = u.actorProbeSun.sample(texel.div(u.actorProbeFaceSize)).level(float(0)).r;
    lighting.assign(vec4(cx.mul(n.x.mul(n.x)).add(cy.mul(n.y.mul(n.y))).add(cz.mul(n.z.mul(n.z))), sun));
  }).ElseIf(u.hasActorProbes.greaterThan(0.5), () => {
    const source = vec3(worldPos.x, worldPos.z.negate(), worldPos.y);
    const probe = u.actorProbes.sample(source.sub(u.probeOrigin).mul(u.probeInvSize).add(u.probeHalfTexel)).level(float(0));
    lighting.assign(vec4(probe.rgb.mul(probe.rgb).mul(4.0), probe.a));
  });
  return lighting;
}

function createBillboardMaterial(
  occlusion: CombatOcclusionUniforms,
  sprites: CombatSpriteUniforms,
  additive: boolean,
): NodeMaterial {
  const material = new NodeMaterial();
  material.transparent = true;
  material.depthWrite = false;
  material.blending = additive ? AdditiveBlending : NormalBlending;
  material.toneMapped = false;

  const vClip = varyingProperty('vec4', 'vCombatClip');
  const vSpriteUv = varyingProperty('vec2', 'vCombatSpriteUv');
  const vRgba = varyingProperty('vec4', 'vCombatRgba');
  const vStyle = varyingProperty('vec2', 'vCombatStyle');

  material.vertexNode = Fn(() => {
    const startSize = attribute('startSize', 'vec4');
    const endAngle = attribute('endAngle', 'vec4');
    const tint = attribute('tint', 'vec4');
    const style = attribute('style', 'vec2');
    const spriteRect = attribute('spriteRect', 'vec4');
    const spriteBounds = attribute('spriteBounds', 'vec4');

    const a = modelViewMatrix.mul(vec4(startSize.xyz, 1.0)).xyz;
    const b = modelViewMatrix.mul(vec4(endAngle.xyz, 1.0)).xyz;
    const corner = positionLocal.xy.mul(vec2(0.5, -0.5)).add(0.5);
    vSpriteUv.assign(mix(spriteRect.xy, spriteRect.zw, corner));
    vRgba.assign(tint);
    vStyle.assign(style);

    const p = vec3(0.0).toVar();
    const isRibbon = style.x.equal(3.0).or(style.x.equal(4.0));
    If(isRibbon, () => {
      const along = b.sub(a);
      const across = cross(along, a.add(b).mul(-0.5)).toVar();
      If(dot(across, across).lessThan(0.000001), () => {
        across.assign(cross(along, vec3(0.0, 1.0, 0.0)));
      });
      If(dot(across, across).lessThan(0.000001), () => {
        across.assign(vec3(1.0, 0.0, 0.0));
      });
      const t = positionLocal.y.mul(0.5).add(0.5);
      p.assign(mix(a, b, t).add(normalize(across).mul(positionLocal.x.mul(startSize.w).mul(mix(0.22, 1.0, t)))));
    }).ElseIf(floor(style.x.add(0.5)).equal(WATER_RING), () => {
      const n = normalize(b.sub(a));
      const axis = select(abs(n.y).lessThan(0.99), vec3(0.0, 1.0, 0.0), vec3(1.0, 0.0, 0.0));
      const tangent = normalize(cross(axis, n));
      p.assign(a.add(tangent.mul(positionLocal.x).add(cross(n, tangent).mul(positionLocal.y)).mul(startSize.w)));
    }).Else(() => {
      const cornerInFrame = mix(spriteBounds.xy, spriteBounds.zw, corner);
      const shape = cornerInFrame.sub(0.5).mul(vec2(2.0, -2.0));
      If(floor(style.x.add(0.5)).equal(MUZZLE_TONGUE), () => {
        const rawAxis = a.xy.mul(b.z).sub(b.xy.mul(a.z));
        const axis = select(dot(rawAxis, rawAxis).greaterThan(0.000001), normalize(rawAxis), vec2(0.0, 1.0));
        const rotated = mat2(axis.y, axis.x.negate(), axis.x, axis.y).mul(shape.mul(vec2(0.55, 1.0))).mul(startSize.w);
        p.assign(a.add(vec3(rotated.x, rotated.y, 0.0)));
      }).Else(() => {
        const c = cos(endAngle.w);
        const s = sin(endAngle.w);
        const rotated = mat2(c, s, s.negate(), c).mul(shape).mul(startSize.w);
        p.assign(a.add(vec3(rotated.x, rotated.y, 0.0)));
      });
    });

    const clip = cameraProjectionMatrix.mul(vec4(p, 1.0));
    vClip.assign(clip);
    return clip;
  })();

  material.outputNode = Fn(() => {
    const shapeKind = floor(vStyle.x.add(0.5));
    const texIndex = floor(vStyle.y.add(0.5));
    const texel = vec4(0.0).toVar();

    If(shapeKind.greaterThanEqual(STONE_CHIP), () => {
      const p = vSpriteUv.mul(2.0).sub(1.0);
      If(shapeKind.equal(BLOOD_MIST), () => {
        const w = float(1.0).sub(smoothstep(0.0, 1.0, length(p.mul(vec2(1.0, 1.3)))));
        texel.assign(vec4(1.0, 1.0, 1.0, w.mul(w)));
      }).Else(() => {
        const edge = float(0.0).toVar();
        const light = float(1.0).toVar();
        If(shapeKind.equal(WATER_RING), () => {
          edge.assign(float(0.085).sub(abs(length(p).sub(0.86))));
        }).ElseIf(shapeKind.equal(WATER_DROPLET), () => {
          edge.assign(float(1.0).sub(length(p.mul(vec2(2.1, 1.1)))));
        }).ElseIf(shapeKind.equal(GLASS_SHARD), () => {
          edge.assign(min(float(0.9).sub(abs(p.y)), float(0.64).sub(abs(p.x.add(p.y.mul(0.24)))).sub(p.y.mul(0.58))));
          light.assign(select(p.x.add(p.y.mul(0.35)).greaterThan(0.0), float(1.0), float(0.4)));
        }).ElseIf(shapeKind.equal(WOOD_SPLINTER), () => {
          edge.assign(min(float(0.92).sub(abs(p.y)), float(0.25).sub(abs(p.x.add(p.y.mul(0.12)))).sub(p.y.mul(0.18))));
          light.assign(select(p.x.greaterThan(0.0), float(1.0), float(0.65)));
        }).Else(() => {
          edge.assign(min(
            float(0.74).sub(abs(p.x.add(p.y.mul(0.22)))),
            float(0.73).sub(abs(p.y.sub(p.x.mul(0.44)))),
          ));
          light.assign(select(p.y.lessThan(0.0), float(1.0), float(0.62)));
        });
        const aa = max(fwidth(edge), float(0.001));
        texel.assign(vec4(vec3(light), smoothstep(aa.negate(), aa, edge)));
      });
    }).Else(() => {
      If(sprites.hasNativeSprites.lessThan(0.5), () => {
        Discard();
      });
      for (let i = 0; i < COMBAT_TEXTURES.length; i++) {
        If(texIndex.equal(i), () => {
          texel.assign(sprites.maps[i]!.sample(vSpriteUv));
        });
      }
    });

    const alpha = vRgba.a.mul(texel.a).mul(tslCombatVisibility(vClip, occlusion));
    If(alpha.lessThan(0.002), () => {
      Discard();
    });
    return vec4(texel.rgb.mul(vRgba.rgb), alpha);
  })();

  return material;
}

function createCasingMaterial(occlusion: CombatOcclusionUniforms, u: CasingProbeUniforms): NodeMaterial {
  const material = new NodeMaterial();
  material.transparent = true;
  material.depthWrite = false;
  material.blending = NormalBlending;
  material.toneMapped = false;

  const vClip = varying(cameraProjectionMatrix.mul(cameraViewMatrix.mul(vec4(positionWorld, 1.0))), 'vCasingClip');

  material.outputNode = Fn(() => {
    const visibility = tslCombatVisibility(vClip, occlusion);
    If(visibility.lessThan(0.002), () => {
      Discard();
    });
    const n = normalize(normalWorld);
    const v = normalize(cameraPosition.sub(positionWorld));
    const albedo = vec3(0.254298, 0.204679, 0.103154);
    const metalness = float(1.0);
    const materialRoughness = float(114.0 / 255.0);
    const ao = float(249.0 / 255.0);
    const f0 = mix(vec3(0.04), albedo, metalness);
    const dx = dFdx(n);
    const dy = dFdy(n);
    const roughness = max(materialRoughness, pow(clamp(max(dot(dx, dx), dot(dy, dy)), 0.0, 1.0), float(0.333)));
    const point = select(u.inEye.greaterThan(0.5), u.probePosition, positionWorld);
    const probe = evaluateDirectionalProbe(point, n, u);

    const nl = max(dot(n, u.sunDirection), float(0.0));
    const direct = u.sunColor.mul(nl.mul(probe.a));
    const specular = vec3(0.0).toVar();
    If(nl.greaterThan(0.0), () => {
      const h = normalize(u.sunDirection.add(v));
      const nh = dot(n, h);
      const lh = max(dot(u.sunDirection, h), float(0.0));
      const r2 = roughness.mul(roughness);
      const r4 = r2.mul(r2);
      const d = nh.mul(nh).mul(r4.sub(1.0)).add(1.0);
      const denom = max(float(1e-6), d.mul(d).mul(lh).mul(lh).mul(roughness.mul(4.0).add(2.0)));
      specular.assign(direct.mul(f0).mul(r4.div(denom)));
    });

    const diffuse = probe.rgb.add(direct).mul(albedo.mul(float(1.0).sub(metalness)));
    const terms = vec4(-1.0, -0.0275, -0.572, 0.022).mul(roughness).add(vec4(1.0, 0.0425, 1.04, -0.04));
    const fit = min(terms.x.mul(terms.x), exp2(max(float(0.0), dot(n, v)).mul(-9.28))).mul(terms.x).add(terms.y);
    const brdf = vec2(-1.04, 1.04).mul(fit).add(terms.zw);
    const smoothness = float(1.0).sub(roughness.mul(roughness));
    const reflection = normalize(mix(n, reflect(v.negate(), n), smoothness.mul(sqrt(smoothness).add(roughness.mul(roughness)))));
    const environment = evaluateDirectionalProbe(point, reflection, u).rgb;
    return vec4(diffuse.add(specular.add(environment.mul(f0.mul(brdf.x).add(brdf.y))).mul(ao)), visibility);
  })();

  return material;
}

const connectQuad = [0, 1, 2, 0, 2, 3];

class CombatBillboards {
  readonly mesh;
  readonly geometry = new InstancedBufferGeometry().setAttribute('position',
    new Float32BufferAttribute([-1, -1, 0, 1, -1, 0, 1, 1, 0, -1, 1, 0], 3)).setIndex(connectQuad);
  private readonly start;
  private readonly end;
  private readonly tint;
  private readonly style;
  private readonly spriteRect;
  private readonly spriteBounds;
  private count = 0;

  constructor(private readonly capacity: number, material: NodeMaterial, renderOrder: number) {
    this.start = new InstancedBufferAttribute(new Float32Array(capacity * 4), 4).setUsage(DynamicDrawUsage);
    this.end = new InstancedBufferAttribute(new Float32Array(capacity * 4), 4).setUsage(DynamicDrawUsage);
    this.tint = new InstancedBufferAttribute(new Float32Array(capacity * 4), 4).setUsage(DynamicDrawUsage);
    this.style = new InstancedBufferAttribute(new Float32Array(capacity * 2), 2).setUsage(DynamicDrawUsage);
    this.spriteRect = new InstancedBufferAttribute(new Float32Array(capacity * 4), 4).setUsage(DynamicDrawUsage);
    this.spriteBounds = new InstancedBufferAttribute(new Float32Array(capacity * 4), 4).setUsage(DynamicDrawUsage);
    this.geometry.setAttribute('startSize', this.start).setAttribute('endAngle', this.end)
      .setAttribute('tint', this.tint).setAttribute('style', this.style)
      .setAttribute('spriteRect', this.spriteRect).setAttribute('spriteBounds', this.spriteBounds);
    this.geometry.instanceCount = 0;
    this.mesh = new Mesh(this.geometry, material);
    this.mesh.frustumCulled = false;
    this.mesh.renderOrder = renderOrder;
  }

  begin(): void { this.count = 0; }

  push(kind: number, sprite: typeof COMBAT_TEXTURES[number] | null, start: Point, end: Point, size: number, rotation: number,
    red: number, green: number, blue: number, alpha: number, frame?: SpriteFrame): void {
    if (this.count >= this.capacity || alpha <= 0) return;
    const [u, v, right, bottom] = frame?.cropped ?? FULL_IMAGE;
    if (u === right || v === bottom) return;
    const [left, top, maxU, maxV] = frame?.uncropped ?? FULL_IMAGE;
    const i = this.count++;
    this.start.setXYZW(i, start.x, start.y, start.z, size);
    this.end.setXYZW(i, end.x, end.y, end.z, rotation);
    this.tint.setXYZW(i, red, green, blue, alpha);
    this.style.setXY(i, kind, sprite === null ? -1 : COMBAT_TEXTURES.indexOf(sprite));
    this.spriteRect.setXYZW(i, u, v, right, bottom);
    this.spriteBounds.setXYZW(i, (u - left) / (maxU - left), (v - top) / (maxV - top),
      (right - left) / (maxU - left), (bottom - top) / (maxV - top));
  }

  endFrame(): void {
    this.geometry.instanceCount = this.count;
    this.mesh.visible = this.count > 0;
    if (this.count === 0) return;
    this.start.needsUpdate = this.end.needsUpdate = this.tint.needsUpdate = this.style.needsUpdate = true;
    this.spriteRect.needsUpdate = this.spriteBounds.needsUpdate = true;
  }

  dispose(): void { this.geometry.dispose(); }
}

class CombatLayer {
  readonly root = new Group();
  readonly bloomRoot = new Group();
  readonly occlusion: CombatOcclusionUniforms;
  readonly casingUniforms: CasingProbeUniforms;
  readonly additiveMaterial: NodeMaterial;
  readonly alphaMaterial: NodeMaterial;
  readonly casingMaterial: NodeMaterial;
  readonly additive: CombatBillboards;
  readonly alpha: CombatBillboards;
  readonly shellGeometry: BufferGeometry = new CylinderGeometry(SHELL_TIP_RADIUS, SHELL_BASE_RADIUS, SHELL_HALF_LENGTH * 2, SHELL_SIDES);
  readonly shells: InstancedMesh;
  private readonly bloom: Mesh<InstancedBufferGeometry, NodeMaterial>;
  readonly shellPose = new Object3D();

  constructor(
    readonly perspective: CombatPerspective,
    sprites: CombatSpriteUniforms,
    private readonly placeholders: CombatPlaceholders,
  ) {
    this.occlusion = createOcclusionUniforms(placeholders);
    this.casingUniforms = createCasingUniforms(placeholders, perspective === 'viewmodel');
    this.additiveMaterial = createBillboardMaterial(this.occlusion, sprites, true);
    this.alphaMaterial = createBillboardMaterial(this.occlusion, sprites, false);
    this.casingMaterial = createCasingMaterial(this.occlusion, this.casingUniforms);
    this.additive = new CombatBillboards(384, this.additiveMaterial, 29);
    this.alpha = new CombatBillboards(192, this.alphaMaterial, 30);
    this.shells = new InstancedMesh(this.shellGeometry, this.casingMaterial, 96);
    this.bloom = new Mesh(this.additive.geometry, this.additiveMaterial);

    this.shells.instanceMatrix.setUsage(DynamicDrawUsage);
    this.shells.frustumCulled = this.bloom.frustumCulled = false;
    this.shells.renderOrder = 28;
    this.root.add(this.shells, this.additive.mesh, this.alpha.mesh);
    this.bloomRoot.add(this.bloom);
    this.begin();
    this.end();
  }

  begin(): void {
    this.shells.count = 0;
    this.additive.begin();
    this.alpha.begin();
  }

  end(): void {
    this.additive.endFrame();
    this.alpha.endFrame();
    this.bloom.visible = this.additive.mesh.visible;
    this.shells.visible = this.shells.count > 0;
    if (this.shells.visible) this.shells.instanceMatrix.needsUpdate = true;
  }

  setOcclusion(input: CombatOcclusion): void {
    this.occlusion.currentOpaqueDepth = input.opaqueDepth;
    this.occlusion.currentSmoke = input.smoke;
    this.occlusion.opaqueDepth.value = input.opaqueDepth ?? this.placeholders.depth;
    this.occlusion.hasOpaqueDepth.value = input.opaqueDepth !== null ? 1 : 0;
    this.occlusion.smoke.value = input.smoke ?? this.placeholders.sprite;
    this.occlusion.hasSmoke.value = input.smoke !== null ? 1 : 0;
    // Mixed-resolution smoke composites at 31. A depth-aware result has
    // already included transmittance, so draw it after that composite.
    const firstOrder = input.smoke === null ? 28 : 32;
    this.shells.renderOrder = firstOrder;
    this.additive.mesh.renderOrder = firstOrder + 1;
    this.alpha.mesh.renderOrder = firstOrder + 2;
  }

  dispose(): void {
    this.root.removeFromParent();
    this.bloomRoot.removeFromParent();
    this.shells.dispose();
    this.shellGeometry.dispose();
    this.additive.dispose();
    this.alpha.dispose();
    this.additiveMaterial.dispose();
    this.alphaMaterial.dispose();
    this.casingMaterial.dispose();
  }
}

/** World and viewmodel groups belong to their respective HDR scenes/cameras. */
export class CombatEffectsRenderer {
  private readonly placeholders = createCombatPlaceholders();
  private readonly spriteUniforms = createSpriteUniforms(this.placeholders.sprite);
  private sprites: (NativeUtilitySpriteBundle & Pick<UtilitySpriteAtlas, 'particles'>) | null = null;
  private readonly worldLayer = new CombatLayer('world', this.spriteUniforms, this.placeholders);
  private viewLayer: CombatLayer | null = null;
  readonly world = this.worldLayer.root;
  get viewmodel(): Group { return this.getViewLayer().root; }
  /** Optional additive-only groups for a separate effects bloom resolve. */
  readonly worldBloom = this.worldLayer.bloomRoot;
  readonly pointLights = dynamicPointLightUniforms();
  private readonly lightDistances = new Float64Array(MUZZLE_LIGHT_SLOTS);
  private readonly pose: CombatAttachmentPose = {
    hasMuzzle: false, muzzle: new Vector3(), muzzleDirection: new Vector3(),
    hasShell: false, shell: new Vector3(), shellDirection: new Vector3(), shellFloorY: -Infinity,
  };
  private readonly a = new Vector3();
  private readonly b = new Vector3();
  private readonly direction = new Vector3();
  private readonly sparkUp = new Vector3();
  private readonly velocity = new Vector3();
  private readonly origin = new Vector3();
  private readonly shellRotation = new Quaternion();
  private readonly shellPaths = new Map<number, Float64Array>();
  private events: readonly CombatEvent[] = [];
  private surfaceQuery: WorldSurfaceQuery | null = null;
  private shellTickRate = 0;

  /** Currently bound native combat sprite textures in slot order. */
  get spriteTextures(): readonly (Texture | null)[] {
    return this.spriteUniforms.textures;
  }

  /** Current occlusion texture bindings for a combat perspective. */
  getOcclusion(perspective: CombatPerspective): CombatOcclusion {
    const layer = perspective === 'world' ? this.worldLayer : this.getViewLayer();
    return {
      opaqueDepth: layer.occlusion.currentOpaqueDepth,
      smoke: layer.occlusion.currentSmoke,
    };
  }

  setSurfaceQuery(query: WorldSurfaceQuery | null): void {
    if (this.surfaceQuery === query) return;
    this.surfaceQuery = query;
    this.shellPaths.clear();
  }

  setNativeSprites(sprites: (NativeUtilitySpriteBundle & Pick<UtilitySpriteAtlas, 'particles'>) | null): void {
    if (this.sprites === sprites) return;
    this.sprites = sprites;
    this.spriteUniforms.hasNativeSprites.value = sprites !== null ? 1 : 0;
    const { textures, maps } = this.spriteUniforms;
    for (const [i, id] of COMBAT_TEXTURES.entries()) {
      textures[i]?.dispose();
      const next = sprites === null ? null : createTexture(
        id === 'tracer' ? sprites.native.textures.tracer : id === 'muzzleGlow' ? sprites.heFlare : sprites.native.sheets[id].texture,
        false, 'clamp',
      );
      textures[i] = next;
      maps[i]!.value = next ?? this.placeholders.sprite;
    }
  }

  private getViewLayer(): CombatLayer {
    return this.viewLayer ??= new CombatLayer('viewmodel', this.spriteUniforms, this.placeholders);
  }

  private frame(sprite: CombatSheet, sequence: number, progress: number): SpriteFrame | undefined {
    const entries = this.sprites?.native.sheets[sprite].sequences;
    if (entries === undefined) return undefined;
    const selected = entries.find(({ id }) => id === sequence) ?? entries[0]!;
    return fireFrameAt(selected, progress);
  }

  /** Replace the replay journal at a source cut. Registration owns sorting, outside the render loop. */
  setEvents(events: readonly CombatEvent[]): void {
    this.events = events.filter(validEvent).toSorted((a, b) => a.tick - b.tick || a.id - b.id);
    this.shellPaths.clear();
    this.begin();
    this.end();
  }

  setOcclusion(perspective: CombatPerspective, input: CombatOcclusion): void {
    (perspective === 'world' ? this.worldLayer : this.getViewLayer()).setOcclusion(input);
  }

  update(frame: CombatFrame): void {
    this.begin();
    const lighting = this.world.parent === null ? undefined : effectLighting.get(this.world.parent);
    if (lighting !== undefined) {
      const { sunDirection, sunColor } = lighting.map.lighting;
      for (const layer of [this.worldLayer, this.viewLayer]) {
        if (layer === null) continue;
        syncActorProbeUniforms(layer.casingUniforms, lighting.uniforms, this.placeholders);
        layer.casingUniforms.sunDirection.value.set(...sourcePoint(sunDirection));
        layer.casingUniforms.sunColor.value.set(...sunColor);
        layer.casingUniforms.probePosition.value.copy(frame.cameraPosition);
      }
    }
    const { currentTick, tickRate } = frame;
    if (Number.isFinite(currentTick) && Number.isFinite(tickRate) && tickRate > 0) {
      if (tickRate !== this.shellTickRate) {
        this.shellTickRate = tickRate;
        this.shellPaths.clear();
      }
      const oldestTick = currentTick - MAX_EVENT_SECONDS * tickRate;
      const last = this.lastEventAt(currentTick);
      for (let i = last; i >= Math.max(0, last - MAX_EVENTS_PER_FRAME + 1); i--) {
        const event = this.events[i]!;
        if (event.tick < oldestTick) break;
        const age = (currentTick - event.tick) / tickRate;
        if (event.kind === 'shot') this.shot(event, age, frame);
        else if (event.kind === 'impact') this.impact(event, age);
        else if (event.kind === 'trace') this.tracer(event.start, event.end, age);
        else this.hit(event, age);
      }
    }
    const objective = frame.objectiveLight;
    if (objective !== undefined && objective.intensity > 0) {
      const slot = Math.min(this.pointLights.uDynamicPointCount.value, MUZZLE_LIGHT_SLOTS - 1);
      this.pointLights.uDynamicPointPosRadius.value[slot]!.set(objective.position.x, objective.position.y, objective.position.z, objective.radius);
      this.pointLights.uDynamicPointColorIntensity.value[slot]!.set(objective.color.r, objective.color.g, objective.color.b, objective.intensity);
      this.pointLights.uDynamicPointCount.value = slot + 1;
    }
    this.end();
  }

  private begin(): void {
    this.worldLayer.begin();
    this.viewLayer?.begin();
    this.lightDistances.fill(Infinity);
    for (let i = 0; i < this.pointLights.uDynamicPointCount.value; i++) {
      this.pointLights.uDynamicPointPosRadius.value[i]!.set(0, 0, 0, 0);
      this.pointLights.uDynamicPointColorIntensity.value[i]!.set(0, 0, 0, 0);
    }
    this.pointLights.uDynamicPointCount.value = 0;
  }

  private end(): void {
    this.worldLayer.end();
    this.viewLayer?.end();
  }

  private lastEventAt(tick: number): number {
    let lo = 0;
    let hi = this.events.length;
    while (lo < hi) {
      const mid = (lo + hi) >>> 1;
      if (this.events[mid]!.tick <= tick) lo = mid + 1;
      else hi = mid;
    }
    return lo - 1;
  }

  private shot(shot: CombatShot, age: number, frame: CombatFrame): void {
    const bolt = shot.weaponItem === 9 || shot.weaponItem === 40;
    const delay = Math.max(0, Math.min(MAX_SHELL_DELAY, shot.shellDelaySeconds ?? (bolt ? 0.70 : 0)));
    const shellAge = age - delay;
    const showShell = shellAge >= 0 && shellAge < (this.surfaceQuery === null ? FALLBACK_SHELL_SECONDS : SHELL_SECONDS);
    const suppressed = shot.suppressed ?? (shot.weaponItem === 60 || shot.weaponItem === 61);
    const observed = shot.actorId === frame.povActorId;
    if (age < MUZZLE_ATTACHMENT_SECONDS || showShell) {
      const shellTick = shot.tick + delay * frame.tickRate;
      this.resolve(frame, shot, 'world', shellTick);
      if (this.pose.hasMuzzle && age < 0.065) {
        const rifle = !suppressed && RIFLES.has(shot.weaponItem);
        this.light(frame.cameraPosition, age, suppressed, bolt,
          rifle ? rifleRadiance[observed && frame.viewmodelVisible ? 'viewmodel' : 'world'] : null);
      }
      // The POV attachment is in eye space. A casing entering the map uses the
      // posed world eject attachment and the world depth pass in either camera mode.
      if (showShell && this.surfaceQuery !== null && (!observed || frame.viewmodelVisible)) {
        this.casing(this.worldLayer, shot.id, shellAge, shellTick, suppressed, bolt);
      }
      const showLocalShell = showShell && this.surfaceQuery === null;
      if (!observed) this.weaponEffects(this.worldLayer, shot, age, shellAge, shellTick, showLocalShell, suppressed, bolt);
      else if (frame.viewmodelVisible && this.viewLayer !== null) {
        this.resolve(frame, shot, 'viewmodel', shellTick);
        this.weaponEffects(this.viewLayer, shot, age, shellAge, shellTick, showLocalShell, suppressed, bolt);
      }
    }
    const trace = shot.trace;
    if (trace !== undefined && combatShotHasTracer(shot, frame.showSuppressedTracers)) this.tracer(trace.start, trace.end, age, shot.weaponItem);
  }

  private tracer(start: Point, end: Point, age: number, item = 7): void {
    if (age >= 0.11) return;
    const length = this.direction.copy(end).sub(start).length();
    const profiles = this.sprites?.particles;
    const profile = profiles?.[PISTOLS.has(item) ? 'tracerPistol' : item === 9 || item === 40 ? 'tracerSniper' : 'tracerRifle'];
    const speed = profile?.speed?.[0] ?? 18000;
    const lifetime = Math.max(0.06, Math.min(0.11, length / speed + 0.055));
    if (length <= 0.01 || age >= lifetime) return;
    this.a.copy(start).lerp(end, clamp01((age - 0.042) / (lifetime - 0.042)));
    this.b.copy(start).lerp(end, Math.max(0.025, clamp01(age / (lifetime - 0.028))));
    if (profile?.trailTime) {
      const reach = Math.min(speed * particleRange(profile.trailTime, 0.5), profile.maxTrailLength ?? Infinity);
      const span = this.a.distanceTo(this.b);
      if (span > reach) this.a.lerp(this.b, 1 - reach / span);
    }
    const tint = profile?.color?.[0];
    const alpha = profile?.alpha ? particleRange(profile.alpha, 0.5) / 0.656863 : 1;
    this.worldLayer.additive.push(3, 'tracer', this.a, this.b, (profile?.radiusScale ?? 0.5) * 1.42, 0,
      tint ? 2.4 * tint[0] / 255 : 2.4, tint ? 0.72 * tint[1] / 255 : 0.72,
      tint ? 0.17 * tint[2] / 255 : 0.17, alpha * (1 - (age / lifetime) ** 4));
  }

  private resolve(frame: CombatFrame, shot: CombatShot, perspective: CombatPerspective, shellTick: number): void {
    this.pose.hasMuzzle = this.pose.hasShell = false;
    this.pose.shellFloorY = -Infinity;
    frame.resolveAttachments(shot, perspective, this.pose, shellTick);
  }

  private weaponEffects(layer: CombatLayer, shot: CombatShot, age: number, shellAge: number, shellTick: number,
    showShell: boolean, suppressed: boolean, bolt: boolean): void {
    const { id, weaponItem } = shot;
    if (this.pose.hasMuzzle && age < MUZZLE_ATTACHMENT_SECONDS) this.muzzle(layer, id, weaponItem, age, suppressed, bolt);
    if (showShell) this.casing(layer, id, shellAge, shellTick, suppressed, bolt);
  }

  private casing(layer: CombatLayer, id: number, age: number, tick: number, suppressed: boolean, bolt: boolean): void {
    if (!this.pose.hasShell || layer.shells.count === layer.shells.instanceMatrix.count) return;
    const { shell, shellDirection, shellFloorY } = this.pose;
    const { shellPose: pose } = layer;
    const scale = bolt ? 1.25 : suppressed ? 0.86 : 1;
    let path = this.shellPaths.get(id);
    if (path === undefined) {
      const salt = noise(id, 2);
      this.velocity.copy(shellDirection).normalize().multiplyScalar(48 + 35 * salt);
      this.velocity.y += 23 + 12 * noise(id, 3);
      if (this.surfaceQuery !== null) {
        path = simulateCasing(this.surfaceQuery, shell, this.velocity, salt, scale, tick, this.shellTickRate);
        if (this.shellPaths.size >= MAX_CACHED_SHELLS) this.shellPaths.delete(this.shellPaths.keys().next().value!);
        this.shellPaths.set(id, path);
      } else {
        sampleCombatCasing(age, shell, this.velocity, shellFloorY, pose.position);
        const spin = Math.min(age, 0.85) * (10 + 14 * salt);
        pose.rotation.set(spin + salt, spin * 0.7, spin * 1.2 + salt * 6.28);
      }
    }
    if (path !== undefined) sampleCasingPath(path, age, pose, this.origin, this.shellRotation);
    pose.scale.setScalar(scale);
    pose.updateMatrix();
    layer.shells.setMatrixAt(layer.shells.count++, pose.matrix);
  }

  private muzzle(layer: CombatLayer, id: number, weaponItem: number, age: number, suppressed: boolean, bolt: boolean): void {
    const { muzzle, muzzleDirection } = this.pose;
    const firstPerson = layer.perspective === 'viewmodel';
    const pistol = PISTOLS.has(weaponItem);
    const sniper = bolt || weaponItem === 11 || weaponItem === 38;
    // AK's first-person wrapper sets CP5.x to .35. Pistol uses CP3.x (.25
    // in fps_view, .5 in thirdperson). The sniper FPS preview offsets CP0.
    const scale = pistol ? (firstPerson ? 0.25 : 0.5) : firstPerson && !sniper ? 0.35 : 1;
    const rifle = !suppressed && RIFLES.has(weaponItem);
    const transfer = (rifle ? rifleRadiance : muzzleRadiance)[layer.perspective];
    const shotRandom = noise(id, 1);
    this.origin.copy(muzzle).addScaledVector(muzzleDirection, sniper && firstPerson ? 3 : 0);
    const alternate = !pistol && !sniper && shotRandom >= 0.5;
    const count = suppressed ? 1 : sniper ? 4 : 6;
    const sprite = alternate ? 'muzzleAlternate' : 'muzzleFire';
    const curve = pistol ? pistolFlashRadius : sniper ? sniperFlashRadius : alternate ? akAlternateRadius : akFlashRadius;
    const profiles = this.sprites?.particles;
    const profile = profiles?.[pistol ? 'muzzlePistol' : sniper ? 'muzzleSniper' : alternate ? 'muzzleAlternate' : 'muzzleRifle'];
    const speedRange = profile?.velocity;
    const spatialRange = profile?.offset;
    const colors = profile?.color;
    const colorMin = colors ? rgb(...colors[0]) : gasColorMin;
    const colorMax = colors ? rgb(...colors[1]) : gasColorMax;
    const colorScale = profile?.renderTint ? rgb(...profile.renderTint) : alternate ? alternateGasTint : [1, 1, 1] as const;
    for (let i = 0; i < count; i++) {
      const salt = 24 + i * 7;
      const life = suppressed ? 0.045 : profile?.life ? particleRange(profile.life, noise(id, salt)) : sniper ? lerp(0.15, 0.20, noise(id, salt))
        : alternate ? lerp(0.05, 0.095, noise(id, salt)) : 0.05;
      if (age >= life) continue;
      const ordinal = i / Math.max(1, count - 1);
      const distribution = ordinal * lerp(alternate ? 0.1 : 0.5, 1, noise(id, salt + 1));
      const motionSeed = noise(id, salt + 2);
      const speed = speedRange ? lerp(speedRange[0][0], speedRange[1][0], motionSeed)
        : pistol ? 0 : sniper ? 10 : alternate ? 50 : lerp(100, 150, motionSeed);
      const axial = spatialRange ? lerp(spatialRange[0][0], spatialRange[1][0], distribution)
        : pistol ? 10 * distribution : sniper ? 1 + 3 * ordinal
        : alternate ? 15 * distribution : lerp(3, 20, distribution);
      const damping = 1 - (profile?.drag ?? 0.2);
      this.a.copy(this.origin).addScaledVector(muzzleDirection, (axial + fireMovement(age, speed, 0, damping)) * scale);
      if (profile?.gravity) this.a.y += fireMovement(age, 0, profile.gravity[2], damping);
      const baseRadius = particleRange(profile?.radius ?? (alternate ? [0.75, 1] : [1, 1.5]), noise(id, salt + 3));
      const u = sniper ? i : distribution;
      const nativeRadius = profile?.radiusCurve ? particleCurve(profile.radiusCurve, u) : fireCurve(curve, u);
      const size = profile?.growth ? particleGrowth(profile.growth, age / life) : 1;
      const radius = nativeRadius * baseRadius * scale * size * (profile?.radiusScale ?? (alternate || pistol || sniper ? 1 : 0.5));
      const opacityRange = profile?.alpha ?? (sniper ? [0.47, 0.71] : pistol ? [0.196078, 0.392157]
        : alternate ? [0.705882, 0.784314] : [0.235294, 0.588235]);
      const opacity = suppressed ? 0.12 : particleRange(opacityRange, noise(id, salt + 4));
      const tint = noise(id, salt + 5);
      const fadeOut = profile?.fadeOut;
      const fade = fadeOut && !profile?.fadeOutAbsolute
        ? 1 - clamp01((age / life - fadeOut[0]) / Math.max(0.001, fadeOut[1] - fadeOut[0]))
        : clamp01((life - age) / (fadeOut?.[1] ?? PRIMARY_FLASH_FADE));
      const overbright = profile?.overbright ?? 4;
      const sequence = Math.floor((sniper ? 3 : 4) * noise(id, salt + 6));
      const frame = alternate ? lerp(0.35, 0.85, distribution) + 9 * age : lerp(0.25, 0.8, tint) + 5 * age;
      const colorFade = profile?.colorFade;
      const [from, to] = profile?.colorFadeWindow ?? [0, 1];
      const colorProgress = colorFade && to > from ? clamp01((age / life - from) / (to - from)) : 0;
      layer.additive.push(0, sprite, this.a, this.a, radius * (suppressed ? 0.5 : transfer.gasRadius),
        Math.PI * 2 * tint,
        overbright * colorScale[0] * lerp(lerp(colorMin[0], colorMax[0], tint), (colorFade?.[0] ?? 255) / 255, colorProgress) * transfer.gas[0],
        overbright * colorScale[1] * lerp(lerp(colorMin[1], colorMax[1], tint), (colorFade?.[1] ?? 255) / 255, colorProgress) * transfer.gas[1],
        overbright * colorScale[2] * lerp(lerp(colorMin[2], colorMax[2], tint), (colorFade?.[2] ?? 255) / 255, colorProgress) * transfer.gas[2],
        opacity * fade, this.manualFrame(sprite, sequence, frame * 10));
    }
    if (!suppressed && age < MUZZLE_CORE_SECONDS) {
      this.muzzleCore(layer, id, age, scale, sniper || pistol ? 4 : 3, rifle);
      if (rifle) this.muzzleSparks(layer, id, age);
    }
    if (age <= 0.035) return;
    const smokeCount = suppressed ? 1 : pistol ? 3 : 2;
    const smoke = profiles?.muzzleSmoke;
    const smokeVelocity = smoke?.velocity;
    const damping = 1 - (smoke?.drag ?? 0.35);
    const smokeColor = smoke?.color ? rgb(...smoke.color[0]) : smokeTint;
    for (let i = 0; i < smokeCount; i++) {
      const salt = 70 + i * 6;
      const life = particleRange(smoke?.life ?? [0.2, 0.5], noise(id, salt));
      const t = age / life;
      const speed = lerp(smokeVelocity?.[0][0] ?? 100, smokeVelocity?.[1][0] ?? 450, noise(id, salt + 1));
      this.a.copy(this.origin).addScaledVector(muzzleDirection,
        (lerp(1, 3, noise(id, salt + 2)) + fireMovement(age, speed, 0, damping)) * scale);
      this.a.y += fireMovement(age, 0, smoke?.gravity?.[2] ?? 40, damping);
      const radius = particleRange(smoke?.radius ?? [4, 7], noise(id, salt + 3))
        * (smoke?.growth ? particleGrowth(smoke.growth, t) : 2 + 2 * t) * scale;
      const alpha = particleRange(smoke?.alpha ?? [0.15, 0.30], noise(id, salt + 4)) * clamp01((age - 0.035) / 0.05)
        * (1 - t) * clamp01((MUZZLE_ATTACHMENT_SECONDS - age) / 0.10);
      const roll = noise(id, salt + 5);
      layer.alpha.push(2, 'muzzleSmoke', this.a, this.a, radius, roll * 2 * Math.PI,
        ...smokeColor, alpha, this.manualFrame('muzzleSmoke', Math.floor(2 * roll), t));
    }
  }

  private muzzleCore(layer: CombatLayer, id: number, age: number, scale: number, overbright: number, rifle: boolean): void {
    const { muzzleDirection } = this.pose;
    const transfer = (rifle ? rifleRadiance : muzzleRadiance)[layer.perspective];
    const corona = rifle ? rifleCoronaTint : compensatorBloomTint;
    const profile = this.sprites?.particles?.muzzleCore;
    const fade = clamp01(((profile?.life?.[0] ?? MUZZLE_CORE_SECONDS) - age) / (profile?.fadeOut?.[1] ?? PRIMARY_FLASH_FADE));
    const radius = particleRange(profile?.radius ?? [2, 5], noise(id, 94)) * scale;
    const r = compensatorTint[0] * overbright * transfer.core[0];
    const g = compensatorTint[1] * overbright * transfer.core[1];
    const b = compensatorTint[2] * overbright * transfer.core[2];
    this.a.copy(this.origin).addScaledVector(muzzleDirection, 3 * scale);
    if (rifle) this.a.y += rifleRadiance[layer.perspective].coreYOffset;
    // Reuse particle_flare_001 for the low-frequency lobe of the VPCF's
    // effects-bloom renderer. Both lobes feed the scene's VPOST bloom.
    layer.additive.push(0, 'muzzleGlow', this.a, this.a, radius * transfer.glowRadius, 0,
      corona[0] * overbright * transfer.glow[0],
      corona[1] * overbright * transfer.glow[1],
      corona[2] * overbright * transfer.glow[2], fade);
    layer.additive.push(0, 'muzzleFlame', this.a, this.a, radius * transfer.coreRadius, noise(id, 1) * 2 * Math.PI,
      r, g, b, fade * (profile?.alpha?.[0] ?? 0.705882), this.manualFrame('muzzleFlame', 0, 0.65 + 5 * age));
    const tongueAge = age - COMPENSATOR_DELAY;
    if (tongueAge < 0) return;
    this.a.addScaledVector(muzzleDirection, (2 + age * 20) * scale);
    this.b.copy(this.a).addScaledVector(muzzleDirection, 1);
    layer.additive.push(MUZZLE_TONGUE, 'muzzleFlame', this.a, this.b, radius * 0.5 * transfer.coreRadius, 0,
      r, g, b, fade * (profile?.alpha?.[1] ?? 0.784314), this.manualFrame('muzzleFlame', 0, 0.65 + 5 * tongueAge));
  }

  private muzzleSparks(layer: CombatLayer, id: number, age: number): void {
    // Analytic sample of gen_spark from the AK VPCF. Reuse the packed spark
    // sprite on a short trail and advance the seeded particles by shot age.
    const { muzzleDirection } = this.pose;
    this.direction.set(muzzleDirection.z, 0, -muzzleDirection.x);
    if (this.direction.lengthSq() < 0.001) this.direction.set(1, 0, 0);
    this.direction.normalize();
    this.sparkUp.crossVectors(this.direction, muzzleDirection).normalize();
    const sprite = this.frame('impactSpark', 4, 0);
    const profile = this.sprites?.particles?.muzzleSpark;
    const velocities = profile?.velocity ?? [[200, -275, -275], [400, 275, 275]];
    const damping = 1 - (profile?.drag ?? 0);
    const gravity = profile?.gravity?.[2] ?? -500;
    for (let i = 0; i < 4; i++) {
      const salt = 100 + 5 * i;
      const speed = lerp(velocities[0][0], velocities[1][0], noise(id, salt));
      const t = age + lerp(0.008, 0.020, noise(id, salt + 1));
      this.velocity.copy(muzzleDirection).multiplyScalar(speed)
        .addScaledVector(this.direction, lerp(velocities[0][1], velocities[1][1], noise(id, salt + 2)))
        .addScaledVector(this.sparkUp, lerp(velocities[0][2], velocities[1][2], noise(id, salt + 3)));
      const tail = profile?.trailTime ? t - particleRange(profile.trailTime, 0.5) : t - 0.006;
      const place = (target: Vector3, seconds: number) => {
        const travel = damping === 1 ? seconds : fireMovement(seconds, 1, 0, damping);
        target.copy(this.origin).addScaledVector(this.velocity, travel);
        target.y += damping === 1 ? gravity * seconds * seconds * 0.5 : fireMovement(seconds, 0, gravity, damping);
      };
      place(this.b, t);
      place(this.a, Math.max(0, tail));
      const radius = profile?.radius ? particleRange(profile.radius, noise(id, salt + 4)) : lerp(0.11, 0.20, noise(id, salt + 4));
      layer.additive.push(4, 'impactSpark', this.a, this.b, radius, 0,
        2.5, 1.14, 0.34, 0.70 * (1 - age / MUZZLE_CORE_SECONDS) ** 2, sprite);
    }
  }

  private manualFrame(sprite: CombatSheet, sequence: number, index: number): SpriteFrame | undefined {
    const entries = this.sprites?.native.sheets[sprite].sequences;
    if (entries === undefined) return undefined;
    const selected = entries.find(({ id }) => id === sequence) ?? entries[0]!;
    return selected.frames[Math.min(selected.frames.length - 1, Math.floor(index))];
  }

  private light(camera: Point, age: number, suppressed: boolean, bolt: boolean,
    rifle: typeof rifleRadiance[CombatPerspective] | null): void {
    const p = this.a.copy(this.pose.muzzle);
    if (rifle !== null) {
      // fakelight sits behind and above the barrel. Resolve this in world
      // space for both cameras, even when the flame uses the viewmodel pose.
      p.addScaledVector(this.pose.muzzleDirection, -2);
      p.y += 2;
    }
    const delta = p.distanceToSquared(camera);
    const radius = rifle?.lightRadius ?? (suppressed ? 43 : bolt ? 148 : 110);
    const intensity = (rifle?.lightIntensity ?? (suppressed ? 0.55 : bolt ? 8 : 5.2)) * (1 - age / 0.065) ** 2;
    const { uDynamicPointPosRadius: { value: positions }, uDynamicPointColorIntensity: { value: colors }, uDynamicPointCount } = this.pointLights;
    let slot = 0;
    while (slot < MUZZLE_LIGHT_SLOTS && this.lightDistances[slot]! <= delta) slot++;
    if (slot === MUZZLE_LIGHT_SLOTS) return;
    for (let i = MUZZLE_LIGHT_SLOTS - 1; i > slot; i--) {
      this.lightDistances[i] = this.lightDistances[i - 1]!;
      positions[i]!.copy(positions[i - 1]!);
      colors[i]!.copy(colors[i - 1]!);
    }
    this.lightDistances[slot] = delta;
    uDynamicPointCount.value = Math.min(MUZZLE_LIGHT_SLOTS, uDynamicPointCount.value + 1);
    positions[slot]!.set(p.x, p.y, p.z, radius);
    colors[slot]!.set(1, rifle?.lightGreen ?? 0.55, rifle?.lightBlue ?? 0.22, intensity);
  }

  private impact(event: CombatImpact, age: number): void {
    if (age >= 0.46) return;
    this.direction.copy(event.normal).normalize();
    this.origin.copy(event.point).addScaledVector(this.direction, 0.6);
    const surface = event.surface ?? 'unknown';
    if (surface === 'metal' && age < 0.12) {
      if (event.direction !== undefined) {
        // Give grazing ricochets a small outward component so sparks clear the receiver.
        this.b.copy(event.direction).normalize();
        if (this.b.dot(this.direction) < 0) this.direction.lerp(this.b.reflect(this.direction), 0.78).normalize();
      }
      this.sparks(event.id, age, 8);
      this.direction.copy(event.normal).normalize();
    } else if (surface !== 'unknown' && surface !== 'metal') {
      this.debris(event.id, age, impactDebris[surface]);
    }
    if (surface === 'water' && age < 0.38) {
      this.a.copy(this.origin).add(this.direction);
      this.worldLayer.alpha.push(WATER_RING, null, this.origin, this.a, 1.8 + 44 * age, 0,
        0.87, 0.97, 1.05, 0.72 * (1 - age / 0.38) ** 2);
    }
    if (surface === 'water' || surface === 'glass') return;
    const [red, green, blue, alpha, life] = impactDust[surface];
    const profile = surface === 'concrete' ? this.sprites?.particles?.impactConcrete : undefined;
    if (profile?.life && profile.velocity && profile.alpha && profile.color) {
      const seed = noise(event.id, 19);
      const duration = particleRange(profile.life, seed);
      if (age >= duration) return;
      const phase = age / duration;
      const speed = lerp(profile.velocity[0][2], profile.velocity[1][2], seed);
      const damping = 1 - (profile.drag ?? 0.17);
      const fadeStart = particleRange(profile.fadeOut ?? [0.5, 0.8], seed);
      this.a.copy(this.origin).addScaledVector(this.direction, fireMovement(age, speed, 0, damping));
      this.a.y += fireMovement(age, 0, profile.gravity?.[2] ?? 0, damping);
      const opacity = particleRange(profile.alpha, seed) * (1 - clamp01((phase - fadeStart) / (1 - fadeStart)));
      const min = profile.color[0], max = profile.color[1];
      this.worldLayer.alpha.push(5, 'impactDust', this.a, this.a, (2.2 + 24 * age) * (profile.radiusScale ?? 1), age * 3,
        lerp(min[0], max[0], seed) / 255, lerp(min[1], max[1], seed) / 255, lerp(min[2], max[2], seed) / 255,
        opacity, this.frame('impactDust', 0, phase));
      return;
    }
    if (age >= life) return;
    this.a.copy(this.origin).addScaledVector(this.direction, 14 * age);
    this.a.y += 10 * age;
    this.worldLayer.alpha.push(5, 'impactDust', this.a, this.a, 2.2 + 24 * age, age * 3,
      red, green, blue, alpha * (1 - age / life) ** 2, this.frame('impactDust', 0, age / life));
  }

  private debris(id: number, age: number, profile: typeof impactDebris[keyof typeof impactDebris]): void {
    if (age >= profile.life) return;
    const [red, green, blue] = profile.color;
    const fade = 1 - age / profile.life;
    for (let i = 0; i < profile.count; i++) {
      this.spread(id, i, profile.speed, profile.spread);
      this.a.copy(this.origin).addScaledVector(this.velocity, age + 0.008);
      this.a.y -= 145 * age * age;
      const salt = noise(id, 67 + i);
      this.worldLayer.alpha.push(profile.shape, null, this.a, this.a, profile.size * (0.45 + salt * 0.75),
        salt * 6.28 + age * (10 + salt * 17), red, green, blue, 0.85 * fade);
    }
  }

  private sparks(id: number, age: number, count: number): void {
    for (let i = 0; i < count; i++) {
      this.spread(id, i, 63, 55);
      this.b.copy(this.origin).addScaledVector(this.velocity, age + 0.012);
      this.a.copy(this.b).addScaledVector(this.velocity, -0.026);
      this.b.y -= 85 * age * age;
      this.a.y -= 70 * age * age;
      this.worldLayer.additive.push(4, 'impactSpark', this.a, this.b, 0.46, 0, 2.5, 1.60, 0.52, 1 - age / 0.12,
        this.frame('impactSpark', 4, 0));
    }
  }

  private spread(id: number, index: number, speed: number, width: number): void {
    const salt = 16 + index * 4;
    this.velocity.copy(this.direction).multiplyScalar(speed * (0.65 + 0.7 * noise(id, salt)));
    this.velocity.x += width * (noise(id, salt + 1) - 0.5);
    this.velocity.y += width * (noise(id, salt + 2) - 0.5);
    this.velocity.z += width * (noise(id, salt + 3) - 0.5);
  }

  private hit(event: CombatHit, age: number): void {
    if (age >= 0.38) return;
    this.origin.copy(event.point ?? event.victimFeet);
    if (event.point === undefined) {
      const height = event.hitgroup === 'head' ? 64 : event.hitgroup === 'chest' ? 50 : event.hitgroup === 'stomach' ? 41 : 34;
      this.origin.y += height - 18 * clamp01(event.duck ?? 0);
    }
    this.direction.copy(event.direction).normalize();
    if (event.hitgroup === 'head' && event.helmetDink && age < 0.12) {
      this.worldLayer.additive.push(8, 'impactSpark', this.origin, this.origin, 4.0 + 60 * age, noise(event.id, 4) * 6.28,
        3, 2.4, 1.1, (1 - age / 0.12) ** 2, this.frame('impactSpark', 4, 0));
      this.direction.negate();
      this.sparks(event.id, age, 7);
      this.direction.negate();
    }
    const fade = 1 - age / 0.38;
    for (let i = 0; i < 7; i++) {
      this.spread(event.id, i, 57, 46);
      this.a.copy(this.origin).addScaledVector(this.velocity, age);
      this.a.y -= 150 * age * age;
      this.worldLayer.alpha.push(6, 'bloodSpray', this.a, this.a, 0.45 + noise(event.id, i + 9), age * 5,
        0.49, 0.018, 0.026, 0.91 * fade, this.frame('bloodSpray', Math.floor(4 * noise(event.id, i + 1)), age / 0.38));
    }
    this.a.copy(this.origin).addScaledVector(this.direction, age * 32);
    const head = event.hitgroup === 'head';
    const sprite = head ? 'headshot' : 'bloodSpray';
    const variant = noise(event.id, 3);
    this.worldLayer.alpha.push(7, sprite, this.a, this.a, 2.0 + age * 27, age,
      0.35, 0.012, 0.025, 0.60 * fade * fade,
      this.frame(sprite, head ? 5 + Math.floor(5 * variant) : Math.floor(4 * variant), age / 0.38));
    if (head && age < 0.15) {
      this.a.copy(this.origin).addScaledVector(this.direction, -11 - 25 * age);
      this.worldLayer.alpha.push(BLOOD_MIST, 'bloodSpray', this.a, this.a, 12 + 54 * age,
        2 * variant - 1, 0.09, 0.008, 0.013, 0.90 * (1 - age / 0.15) ** 2);
    }
  }

  dispose(): void {
    this.setNativeSprites(null);
    this.setEvents([]);
    this.worldLayer.dispose();
    this.viewLayer?.dispose();
    this.viewLayer = null;
    disposeCombatPlaceholders(this.placeholders);
  }
}
