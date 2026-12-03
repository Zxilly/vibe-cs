import {
  AdditiveBlending, BufferGeometry, CylinderGeometry, DynamicDrawUsage, Float32BufferAttribute, GLSL3, Group,
  InstancedBufferAttribute, InstancedBufferGeometry, InstancedMesh, Mesh, NormalBlending, Object3D,
  Quaternion, RawShaderMaterial, Vector3, Vector4, type Texture,
} from 'three';

import type { NativeUtilitySpriteBundle, NativeUtilitySprites } from '../../data/utilitySprites';
import type { UtilitySpriteAtlas } from '../../data/utilitySpriteBinary';
import type { ReplayBulletTrace, ReplayFrameRecord } from '../../shared/desktop/dto';
import { frameIndexAtTick, replayEventsBetween } from '../map/replayModel';
import { fireCurve, fireFrameAt, fireMovement, type FireCurveKey, type FireSequence } from './fireSheetAnimation';
import { mapActorProbeUniforms } from './mapActorProbes';
import { effectLighting, EFFECT_PROBE_GLSL } from './mapAmbientEffects';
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
export const DYNAMIC_POINT_LIGHT_GLSL = `
uniform int uDynamicPointCount;
uniform vec4 uDynamicPointPosRadius[${MUZZLE_LIGHT_SLOTS}];
uniform vec4 uDynamicPointColorIntensity[${MUZZLE_LIGHT_SLOTS}];
vec3 evaluateDynamicPointLights(vec3 worldPos, vec3 worldNormal) {
  vec3 light = vec3(0.0);
  for (int i = 0; i < uDynamicPointCount; ++i) {
    vec4 pr = uDynamicPointPosRadius[i];
    vec3 toLight = pr.xyz - worldPos;
    float d2 = dot(toLight, toLight);
    if (d2 >= pr.w * pr.w) continue;
    vec4 ci = uDynamicPointColorIntensity[i];
    float radial = max(0.0, 1.0 - d2 / (pr.w * pr.w));
    float facing = max(0.0, dot(worldNormal, toLight) * inversesqrt(max(d2, 0.01)));
    light += ci.rgb * (ci.w * facing * radial * radial / (1.0 + d2 * 0.002));
  }
  return light;
}
`;

export function dynamicPointLightUniforms() {
  return {
    uDynamicPointCount: { value: 0 },
    uDynamicPointPosRadius: { value: Array.from({ length: MUZZLE_LIGHT_SLOTS }, () => new Vector4(0, 0, 0, 0)) },
    uDynamicPointColorIntensity: { value: Array.from({ length: MUZZLE_LIGHT_SLOTS }, () => new Vector4(0, 0, 0, 0)) },
  };
}

export type DynamicPointLightUniforms = ReturnType<typeof dynamicPointLightUniforms>;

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

function spriteUniforms() {
  return {
    spriteMaps: { value: COMBAT_TEXTURES.map(() => null as Texture | null) },
    hasNativeSprites: { value: false },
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

const occlusionShader = `
uniform highp sampler2D opaqueDepth;
uniform highp sampler2D smoke;
uniform bool hasOpaqueDepth;
uniform bool hasSmoke;
in vec4 clipPosition;
float combatVisibility() {
  vec2 uv = clipPosition.xy / clipPosition.w * 0.5 + 0.5;
  if (hasOpaqueDepth && gl_FragCoord.z > texture(opaqueDepth, uv).r + 0.000001) return 0.0;
  if (!hasSmoke) return 1.0;
  vec2 medium = texture(smoke, uv).rg;
  return mix(1.0, medium.r, smoothstep(medium.g, medium.g + 0.0003, gl_FragCoord.z));
}
`;

const billboardVertex = `
precision highp float;
uniform mat4 modelViewMatrix;
uniform mat4 projectionMatrix;
in vec3 position;
in vec4 startSize;
in vec4 endAngle;
in vec4 tint;
in vec2 style;
in vec4 spriteRect;
in vec4 spriteBounds;
out vec4 clipPosition;
out vec2 spriteUv;
out vec4 rgba;
flat out int textureIndex;
flat out int shapeKind;
void main() {
  vec3 a = (modelViewMatrix * vec4(startSize.xyz, 1.0)).xyz;
  vec3 b = (modelViewMatrix * vec4(endAngle.xyz, 1.0)).xyz;
  vec2 corner = position.xy * vec2(0.5, -0.5) + 0.5;
  spriteUv = mix(spriteRect.xy, spriteRect.zw, corner);
  rgba = tint;
  textureIndex = int(style.y);
  shapeKind = int(style.x);
  vec3 p;
  if (style.x == 3.0 || style.x == 4.0) {
    vec3 along = b - a;
    vec3 across = cross(along, -0.5 * (a + b));
    if (dot(across, across) < 0.000001) across = cross(along, vec3(0.0, 1.0, 0.0));
    if (dot(across, across) < 0.000001) across = vec3(1.0, 0.0, 0.0);
    float t = position.y * 0.5 + 0.5;
    p = mix(a, b, t) + normalize(across) * (position.x * startSize.w * mix(0.22, 1.0, t));
  } else if (shapeKind == ${WATER_RING}) {
    vec3 n = normalize(b - a);
    vec3 axis = abs(n.y) < 0.99 ? vec3(0.0, 1.0, 0.0) : vec3(1.0, 0.0, 0.0);
    vec3 tangent = normalize(cross(axis, n));
    p = a + (tangent * position.x + cross(n, tangent) * position.y) * startSize.w;
  } else {
    float c = cos(endAngle.w), s = sin(endAngle.w);
    vec2 cornerInFrame = mix(spriteBounds.xy, spriteBounds.zw, corner);
    vec2 shape = (cornerInFrame - 0.5) * vec2(2.0, -2.0);
    if (shapeKind == ${MUZZLE_TONGUE}) {
      vec2 axis = a.xy * b.z - b.xy * a.z;
      axis = dot(axis, axis) > 0.000001 ? normalize(axis) : vec2(0.0, 1.0);
      p = a + vec3(mat2(axis.y, -axis.x, axis.x, axis.y) * (shape * vec2(0.55, 1.0)) * startSize.w, 0.0);
    } else {
      p = a + vec3(mat2(c, s, -s, c) * shape * startSize.w, 0.0);
    }
  }
  gl_Position = clipPosition = projectionMatrix * vec4(p, 1.0);
}
`;

const billboardFragment = `
precision highp float;
${occlusionShader}
uniform bool hasNativeSprites;
uniform sampler2D spriteMaps[${COMBAT_TEXTURES.length}];
in vec2 spriteUv;
in vec4 rgba;
flat in int textureIndex;
flat in int shapeKind;
out vec4 color;
vec4 spriteColor(int index, vec2 uv) {
  // GLSL ES requires constant indices for sampler arrays.
  vec4 sampleColor = vec4(0.0);
  ${COMBAT_TEXTURES.map((_, i) => `if (index == ${i}) sampleColor = texture(spriteMaps[${i}], uv);`).join('\n  else ')}
  return sampleColor;
}
vec4 shapeColor(vec2 p) {
  if (shapeKind == ${BLOOD_MIST}) {
    float w = 1.0 - smoothstep(0.0, 1.0, length(p * vec2(1.0, 1.3)));
    return vec4(1.0, 1.0, 1.0, w * w);
  }
  float edge;
  float light = 1.0;
  if (shapeKind == ${WATER_RING}) {
    edge = 0.085 - abs(length(p) - 0.86);
  } else if (shapeKind == ${WATER_DROPLET}) {
    edge = 1.0 - length(p * vec2(2.1, 1.1));
  } else if (shapeKind == ${GLASS_SHARD}) {
    edge = min(0.9 - abs(p.y), 0.64 - abs(p.x + p.y * 0.24) - p.y * 0.58);
    light = p.x + p.y * 0.35 > 0.0 ? 1.0 : 0.4;
  } else if (shapeKind == ${WOOD_SPLINTER}) {
    edge = min(0.92 - abs(p.y), 0.25 - abs(p.x + 0.12 * p.y) - 0.18 * p.y);
    light = p.x > 0.0 ? 1.0 : 0.65;
  } else {
    edge = min(0.74 - abs(p.x + p.y * 0.22), 0.73 - abs(p.y - p.x * 0.44));
    light = p.y < 0.0 ? 1.0 : 0.62;
  }
  float aa = max(fwidth(edge), 0.001);
  return vec4(vec3(light), smoothstep(-aa, aa, edge));
}
void main() {
  vec4 texel;
  if (shapeKind >= ${STONE_CHIP}) {
    texel = shapeColor(spriteUv * 2.0 - 1.0);
  } else {
    if (!hasNativeSprites) discard;
    texel = spriteColor(textureIndex, spriteUv);
  }
  float alpha = rgba.a * texel.a * combatVisibility();
  if (alpha < 0.002) discard;
  color = vec4(texel.rgb * rgba.rgb, alpha);
}
`;

const casingVertex = `
precision highp float;
uniform mat4 modelMatrix;
uniform mat4 modelViewMatrix;
uniform mat4 projectionMatrix;
in vec3 position;
in vec3 normal;
in mat4 instanceMatrix;
out vec4 clipPosition;
out vec3 surfaceNormal;
out vec3 surfacePosition;
void main() {
  mat4 pose = modelMatrix * instanceMatrix;
  surfaceNormal = mat3(pose) * normal;
  surfacePosition = (pose * vec4(position, 1.0)).xyz;
  gl_Position = clipPosition = projectionMatrix * modelViewMatrix * instanceMatrix * vec4(position, 1.0);
}
`;

const casingFragment = `
precision highp float;
${occlusionShader}
${EFFECT_PROBE_GLSL}
uniform vec3 cameraPosition;
uniform vec3 probePosition;
uniform vec3 sunDirection;
uniform vec3 sunColor;
uniform bool inEye;
in vec3 surfaceNormal;
in vec3 surfacePosition;
out vec4 color;
void main() {
  float visibility = combatVisibility();
  if (visibility < 0.002) discard;
  vec3 n = normalize(surfaceNormal);
  vec3 v = normalize(cameraPosition - surfacePosition);
  // ak47_bullet.vmat has full metalness. Use the color VTEX's linear mean
  // for the replay casing mesh, which has no Source model UVs.
  const vec3 albedo = vec3(0.254298, 0.204679, 0.103154);
  const float metalness = 1.0;
  const float materialRoughness = 114.0 / 255.0;
  const float ao = 249.0 / 255.0;
  vec3 f0 = mix(vec3(0.04), albedo, metalness);
  vec3 dx = dFdx(n), dy = dFdy(n);
  float roughness = max(materialRoughness, pow(clamp(max(dot(dx, dx), dot(dy, dy)), 0.0, 1.0), 0.333));
  vec3 point = inEye ? probePosition : surfacePosition;
  vec4 probe = evaluateDirectionalActorProbe(point, n);

  // csgo_simple 0-40 directional specular lobe.
  float nl = max(dot(n, sunDirection), 0.0);
  vec3 direct = sunColor * (nl * probe.a);
  vec3 specular = vec3(0.0);
  if (nl > 0.0) {
    vec3 h = normalize(sunDirection + v);
    float nh = dot(n, h);
    float lh = max(dot(sunDirection, h), 0.0);
    float r2 = roughness * roughness, r4 = r2 * r2;
    float d = nh * nh * (r4 - 1.0) + 1.0;
    specular = direct * f0 * (r4 / max(1e-6, d * d * lh * lh * (roughness * 4.0 + 2.0)));
  }

  vec3 diffuse = (probe.rgb + direct) * (albedo * (1.0 - metalness));
  vec4 terms = vec4(-1.0, -0.0275, -0.572, 0.022) * roughness + vec4(1.0, 0.0425, 1.04, -0.04);
  float fit = min(terms.x * terms.x, exp2(-9.28 * max(0.0, dot(n, v)))) * terms.x + terms.y;
  vec2 brdf = vec2(-1.04, 1.04) * fit + terms.zw;
  float smoothness = 1.0 - roughness * roughness;
  vec3 reflection = normalize(mix(n, reflect(-v, n), smoothness * (sqrt(smoothness) + roughness * roughness)));
  // Replay light probes supply the directional environment at the casing.
  vec3 environment = evaluateDirectionalActorProbe(point, reflection).rgb;
  color = vec4(diffuse + ao * (specular + environment * (f0 * brdf.x + brdf.y)), visibility);
}
`;

function occlusionUniforms() {
  return {
    opaqueDepth: { value: null as Texture | null }, hasOpaqueDepth: { value: false },
    smoke: { value: null as Texture | null }, hasSmoke: { value: false },
  };
}

function particleMaterial(uniforms: RawShaderMaterial['uniforms'], vertexShader: string, fragmentShader: string, additive = false) {
  return new RawShaderMaterial({
    uniforms, glslVersion: GLSL3, vertexShader, fragmentShader, transparent: true, depthWrite: false,
    blending: additive ? AdditiveBlending : NormalBlending, toneMapped: false,
  });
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

  constructor(private readonly capacity: number, material: RawShaderMaterial, renderOrder: number) {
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
  readonly uniforms = occlusionUniforms();
  readonly additiveMaterial = particleMaterial(this.uniforms, billboardVertex, billboardFragment, true);
  readonly alphaMaterial = particleMaterial(this.uniforms, billboardVertex, billboardFragment);
  readonly casingMaterial = particleMaterial({
    ...this.uniforms, ...mapActorProbeUniforms(),
    sunDirection: { value: new Vector3(0, 1, 0) }, sunColor: { value: new Vector3() },
    probePosition: { value: new Vector3() }, inEye: { value: false },
  }, casingVertex, casingFragment);
  readonly additive = new CombatBillboards(384, this.additiveMaterial, 29);
  readonly alpha = new CombatBillboards(192, this.alphaMaterial, 30);
  readonly shellGeometry: BufferGeometry = new CylinderGeometry(SHELL_TIP_RADIUS, SHELL_BASE_RADIUS, SHELL_HALF_LENGTH * 2, SHELL_SIDES);
  readonly shells = new InstancedMesh(this.shellGeometry, this.casingMaterial, 96);
  private readonly bloom = new Mesh(this.additive.geometry, this.additiveMaterial);
  readonly shellPose = new Object3D();

  constructor(readonly perspective: CombatPerspective, sprites: ReturnType<typeof spriteUniforms>) {
    for (const material of [this.additiveMaterial, this.alphaMaterial]) Object.assign(material.uniforms, sprites);
    this.casingMaterial.uniforms.inEye!.value = perspective === 'viewmodel';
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
    const { uniforms } = this;
    uniforms.opaqueDepth.value = input.opaqueDepth;
    uniforms.hasOpaqueDepth.value = input.opaqueDepth !== null;
    uniforms.smoke.value = input.smoke;
    uniforms.hasSmoke.value = input.smoke !== null;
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
  private readonly spriteUniforms = spriteUniforms();
  private sprites: (NativeUtilitySpriteBundle & Pick<UtilitySpriteAtlas, 'particles'>) | null = null;
  private readonly worldLayer = new CombatLayer('world', this.spriteUniforms);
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

  setSurfaceQuery(query: WorldSurfaceQuery | null): void {
    if (this.surfaceQuery === query) return;
    this.surfaceQuery = query;
    this.shellPaths.clear();
  }

  setNativeSprites(sprites: (NativeUtilitySpriteBundle & Pick<UtilitySpriteAtlas, 'particles'>) | null): void {
    if (this.sprites === sprites) return;
    this.sprites = sprites;
    this.spriteUniforms.hasNativeSprites.value = sprites !== null;
    const maps = this.spriteUniforms.spriteMaps.value;
    for (const [i, id] of COMBAT_TEXTURES.entries()) {
      maps[i]?.dispose();
      maps[i] = sprites === null ? null : createTexture(
        id === 'tracer' ? sprites.native.textures.tracer : id === 'muzzleGlow' ? sprites.heFlare : sprites.native.sheets[id].texture,
        false, 'clamp',
      );
    }
  }

  private getViewLayer(): CombatLayer {
    return this.viewLayer ??= new CombatLayer('viewmodel', this.spriteUniforms);
  }

  private frame(sprite: CombatSheet, sequence: number, progress: number): SpriteFrame | undefined {
    const entries = this.sprites?.native.sheets[sprite].sequences;
    if (entries === undefined) return undefined;
    const selected = entries.find(({ id }) => id === sequence) ?? entries[0]!;
    return fireFrameAt(selected, progress);
  }

  /** Replace the replay journal at a source cut. Registration owns sorting, outside the render loop. */
  setEvents(events: readonly CombatEvent[]): void {
    this.events = events.filter(validEvent).sort((a, b) => a.tick - b.tick || a.id - b.id);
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
        const uniforms = layer.casingMaterial.uniforms;
        Object.assign(uniforms, lighting.uniforms);
        uniforms.sunDirection!.value.set(...sourcePoint(sunDirection));
        uniforms.sunColor!.value.set(...sunColor);
        uniforms.probePosition!.value.copy(frame.cameraPosition);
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
      const speed = lerp(velocities[0]![0]!, velocities[1]![0]!, noise(id, salt));
      const t = age + lerp(0.008, 0.020, noise(id, salt + 1));
      this.velocity.copy(muzzleDirection).multiplyScalar(speed)
        .addScaledVector(this.direction, lerp(velocities[0]![1]!, velocities[1]![1]!, noise(id, salt + 2)))
        .addScaledVector(this.sparkUp, lerp(velocities[0]![2]!, velocities[1]![2]!, noise(id, salt + 3)));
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
  }
}
