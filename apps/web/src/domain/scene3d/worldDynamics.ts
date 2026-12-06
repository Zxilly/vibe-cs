import {
  AdditiveBlending, Box3, Color, DataTexture, DoubleSide, DynamicDrawUsage, Group, InstancedBufferAttribute, InstancedMesh,
  Matrix4, Mesh, PlaneGeometry, Quaternion, RGBAFormat, UnsignedByteType, Vector3, Vector4,
  type Object3D, type Plane, type Texture,
} from 'three';
import {
  Fn, atan, attribute, cameraProjectionMatrix, cos, dot, exp, float, instancedBufferAttribute, length,
  mix, modelViewMatrix, modelWorldMatrix, positionGeometry, select, sin, smoothstep, texture, uniform, uv,
  varyingProperty, vec2, vec3, vec4,
} from 'three/tsl';
import { MeshBasicNodeMaterial, NodeUpdateType, type Node, type TextureNode, type UniformNode } from 'three/webgpu';

import type { NativeUtilitySpriteBundle } from '../../data/utilitySprites';
import type { ReplayBombRecord, ReplayDeathEvent, ReplayFrameRecord, ReplayPlayerRecord, ReplayProjectileRecord } from '../../shared/desktop/dto';
import { deathGripReleaseTick, type RagdollSurfaceQuery as WorldSurfaceQuery } from './playerRagdoll';
import { bombPhase, frameIndexAtTick } from '../map/replayModel';
import { createTexture } from './mapSceneTextures';
import { inventoryItemPaint, playerWeaponKey } from './playerLooks';
import { sourcePoint, type Point3 } from './sceneMath';
import { tslClipPlaneDiscard } from './tslCommon';
import { clamp01, seedOf, smoothstep as cpuSmoothstep, TAU } from './utilityParticles';
import type { WorldSurfaceContact, WorldSurfaceQuery as DecalSurfaceQuery } from './worldDecals';

const C4_TIMER = 40;
const C4_DETONATION_SECONDS = 0.65;
const C4_LED: Point3 = [3.5, -1.75, 6.2];
const C4_RED = new Color(1, 0.014, 0.003);
const C4_FLASH = new Color(1, 0.44, 0.16);
const UP = new Vector3(0, 0, 1);
const WORLD_UP = new Vector3(0, 1, 0);
const DETONATION_OFFSET = 0.6;

// CS2 client build 27045800 starts the glow at plant + 1 s and schedules each
// next glow after max(0.15, 0.1 + 0.9 * timeLeft / timer). The LED skips the final second.
function c4GlowPhase(elapsed: number, timerSeconds: number): number {
  const age = elapsed - 1;
  const acceleration = 0.9 / timerSeconds;
  const firstInterval = 1 - acceleration;
  const decay = Math.log1p(-acceleration);
  const acceleratingPulses = Math.ceil(Math.log(0.15 / firstInterval) / decay);
  // The interval shrinks by a fixed ratio per pulse until it reaches the 150 ms floor.
  const rampEnd = -firstInterval * Math.expm1(acceleratingPulses * decay) / acceleration;
  const cycles = age < rampEnd ? Math.log1p(-age * acceleration / firstInterval) / decay
    : acceleratingPulses + (age - rampEnd) / 0.15;
  return cycles - Math.floor(cycles);
}

const FALLBACK_SPRITE_TEXTURE = new DataTexture(new Uint8Array([0, 0, 0, 0]), 1, 1, RGBAFormat, UnsignedByteType);
FALLBACK_SPRITE_TEXTURE.needsUpdate = true;

function syncClipPlaneUniform(clippingPlanes: readonly Plane[]): Node<'vec4'> {
  const value = new Vector4(0, -1, 0, 1e7);
  const node = uniform(value);
  node.onUpdate(() => {
    const plane = clippingPlanes[0];
    if (plane !== undefined) value.set(plane.normal.x, plane.normal.y, plane.normal.z, plane.constant);
    else value.set(0, -1, 0, 1e7);
  }, NodeUpdateType.RENDER);
  return node;
}

export interface GlowSpriteUniforms {
  readonly tint: UniformNode<'color', Color>;
  readonly energy: UniformNode<'float', number>;
  readonly sprite: TextureNode;
  assignedSprite: Texture | null;
}

type GlowMaterial = MeshBasicNodeMaterial & { readonly glowUniforms: GlowSpriteUniforms };

function glow(geometry: PlaneGeometry, billboard: boolean, clippingPlanes: Plane[] | null): Mesh<PlaneGeometry, GlowMaterial> {
  const tint = uniform(new Color());
  const energy = uniform(0);
  const sprite = texture(FALLBACK_SPRITE_TEXTURE);
  const clipPlane = clippingPlanes === null ? null : syncClipPlaneUniform(clippingPlanes);

  const glowUniforms: GlowSpriteUniforms = { tint, energy, sprite, assignedSprite: null };
  const material = Object.assign(
    new MeshBasicNodeMaterial({
      blending: AdditiveBlending,
      transparent: true,
      depthWrite: false,
      toneMapped: false,
      side: DoubleSide,
      forceSinglePass: true,
    }),
    { glowUniforms },
  );
  if (clippingPlanes !== null) material.clippingPlanes = clippingPlanes;

  const vGlowUv = varyingProperty('vec2', 'vC4GlowUv');
  const vWorldPos = varyingProperty('vec3', 'vC4GlowWorldPos');

  material.vertexNode = Fn(() => {
    vGlowUv.assign(uv());
    if (billboard) {
      const origin = vec4(0.0, 0.0, 0.0, 1.0);
      const mvOrigin = modelViewMatrix.mul(origin);
      const scale = length(modelViewMatrix.mul(vec4(1.0, 0.0, 0.0, 0.0)).xyz);
      const mvPos = vec4(mvOrigin.xy.add(positionGeometry.xy.mul(scale)), mvOrigin.z, mvOrigin.w);
      vWorldPos.assign(modelWorldMatrix.mul(origin).xyz);
      return cameraProjectionMatrix.mul(mvPos);
    }
    const localPos = vec4(positionGeometry, 1.0);
    vWorldPos.assign(modelWorldMatrix.mul(localPos).xyz);
    return cameraProjectionMatrix.mul(modelViewMatrix.mul(localPos));
  })();

  material.colorNode = Fn(() => {
    if (clipPlane !== null) tslClipPlaneDiscard(vWorldPos, clipPlane);
    const texel = sprite.sample(vec2(vGlowUv.x, float(1.0).sub(vGlowUv.y)));
    return vec4(texel.rgb.mul(tint).mul(energy).mul(texel.a), 1.0);
  })();

  const mesh = new Mesh(geometry, material);
  // The shader billboards an XY quad, so the CPU's planar bounds aren't authoritative.
  mesh.frustumCulled = false;
  mesh.renderOrder = 25;
  mesh.visible = false;
  return mesh;
}

function setGlowSprite(mesh: Mesh<PlaneGeometry, GlowMaterial>, next: Texture | null): void {
  mesh.material.glowUniforms.assignedSprite = next;
  mesh.material.glowUniforms.sprite.value = next ?? FALLBACK_SPRITE_TEXTURE;
}

function drawGlow(mesh: Mesh<PlaneGeometry, GlowMaterial>, size: number, color: Color, intensity: number): void {
  mesh.visible = intensity > 0 && mesh.material.glowUniforms.assignedSprite !== null;
  mesh.scale.setScalar(size);
  mesh.material.glowUniforms.tint.value.copy(color);
  mesh.material.glowUniforms.energy.value = intensity;
}

export interface C4PointLight {
  /** Three world coordinates. Color is linear RGB. Zero intensity disables the slot. */
  readonly position: Vector3;
  readonly color: Color;
  radius: number;
  intensity: number;
}

interface C4Seat {
  readonly position: Vector3;
  readonly rotation: Quaternion;
}

export class PlantedC4Visuals {
  readonly root = new Group();
  readonly pointLight: C4PointLight = { position: new Vector3(), color: new Color(0), radius: 0, intensity: 0 };
  private readonly geometry = new PlaneGeometry(1, 1);
  private readonly led: ReturnType<typeof glow>;
  private readonly bounce: ReturnType<typeof glow>;
  private readonly flash: ReturnType<typeof glow>;
  private readonly groundFlash: ReturnType<typeof glow>;
  private readonly floorNormal = new Vector3();
  private sprites: NativeUtilitySpriteBundle | null = null;

  constructor(clippingPlanes: Plane[] | null = null) {
    this.led = glow(this.geometry, true, clippingPlanes);
    this.bounce = glow(this.geometry, false, clippingPlanes);
    this.flash = glow(this.geometry, true, clippingPlanes);
    this.groundFlash = glow(this.geometry, false, clippingPlanes);
    this.root.add(this.bounce, this.groundFlash, this.led, this.flash);
    this.root.visible = false;
  }

  setNativeSprites(sprites: NativeUtilitySpriteBundle | null): void {
    if (this.sprites === sprites) return;
    this.sprites = sprites;
    this.led.material.glowUniforms.assignedSprite?.dispose();
    this.bounce.material.glowUniforms.assignedSprite?.dispose();
    this.flash.material.glowUniforms.assignedSprite?.dispose();
    const ledTexture = sprites === null ? null : createTexture(sprites.native.textures.c4Led, false, 'clamp');
    const bounceTexture = sprites === null ? null : createTexture(sprites.native.textures.c4Cookie, false, 'clamp');
    const flashTexture = sprites === null ? null : createTexture(sprites.heFlare, false, 'clamp');
    setGlowSprite(this.led, ledTexture);
    setGlowSprite(this.bounce, bounceTexture);
    setGlowSprite(this.flash, flashTexture);
    setGlowSprite(this.groundFlash, flashTexture);
    if (sprites === null) this.led.visible = this.bounce.visible = this.flash.visible = this.groundFlash.visible = false;
  }

  /** plantTick and terminalTick come from the objective events, in absolute Demo ticks.
   * The optional floor contact and keypad offset are Source coordinates. Yaw is in degrees. */
  update(
    bomb: ReplayBombRecord | null, currentTick: number, tickRate: number, plantTick: number,
    terminalTick: number | null = null, timerSeconds = C4_TIMER, yaw = 0,
    floor?: WorldSurfaceContact | null, keypad: Point3 = C4_LED, seat?: C4Seat,
  ): void {
    this.root.visible = false;
    this.pointLight.intensity = this.pointLight.radius = 0;
    this.pointLight.color.setRGB(0, 0, 0);
    this.pointLight.position.set(0, 0, 0);
    if (bomb === null || currentTick < plantTick || tickRate <= 0) return;
    const state = bombPhase(bomb.state);
    const elapsed = (currentTick - plantTick) / tickRate;
    const [x, y, z] = bomb.position;

    // Terminal ARPL snapshots can be held across a fractional tick. Use the event boundary.
    if (state === 'exploded') {
      const age = terminalTick === null ? elapsed - timerSeconds : (currentTick - terminalTick) / tickRate;
      if (age < 0 || age >= C4_DETONATION_SECONDS) return;
      const life = age / C4_DETONATION_SECONDS;
      const peak = Math.exp(-age * 19) * (1 - cpuSmoothstep(0.6, 1, life));
      this.placeFloor(this.groundFlash, bomb.position, floor);
      this.flash.position.set(x, z + 18, -y);
      drawGlow(this.flash, 94 + 130 * life, C4_FLASH, 12 * peak);
      drawGlow(this.groundFlash, 56 + 515 * life, C4_FLASH, floor === null ? 0 : 1.15 * Math.exp(-age * 5) * (1 - life));
      this.led.visible = this.bounce.visible = false;
      this.setLight(this.flash.position, C4_FLASH, 560, 12 * peak);
    } else if (state === 'planted' && elapsed >= 1 && timerSeconds - elapsed > 1) {
      const pulse = 1 - cpuSmoothstep(0.055, 0.32, c4GlowPhase(elapsed, timerSeconds));
      if (seat === undefined) {
        const angle = yaw * Math.PI / 180;
        const cos = Math.cos(angle), sin = Math.sin(angle);
        this.led.position.set(x + keypad[0] * cos - keypad[1] * sin, z + keypad[2],
          -(y + keypad[0] * sin + keypad[1] * cos));
      } else this.led.position.fromArray(sourcePoint(keypad)).applyQuaternion(seat.rotation).add(seat.position);
      this.placeFloor(this.bounce, bomb.position, floor);
      drawGlow(this.led, 14, C4_RED, 5.3 * pulse);
      drawGlow(this.bounce, 62, C4_RED, floor === null ? 0 : 0.21 * pulse);
      this.flash.visible = this.groundFlash.visible = false;
      this.setLight(this.led.position, C4_RED, 112, 2.2 * pulse);
    } else return;
    this.root.visible = this.pointLight.intensity > 0 || this.groundFlash.visible;
  }

  dispose(): void {
    this.root.removeFromParent();
    this.setNativeSprites(null);
    this.geometry.dispose();
    this.led.material.dispose(); this.bounce.material.dispose();
    this.flash.material.dispose(); this.groundFlash.material.dispose();
  }

  private setLight(position: Vector3, color: Color, radius: number, intensity: number): void {
    this.pointLight.position.copy(position);
    this.pointLight.color.copy(color);
    this.pointLight.radius = radius;
    this.pointLight.intensity = intensity;
  }

  private placeFloor(mesh: Mesh, origin: Point3, floor: WorldSurfaceContact | null | undefined): void {
    const [x, y, z] = floor?.position ?? origin;
    const normal = floor?.normal;
    if (normal === undefined) this.floorNormal.set(0, 1, 0);
    else this.floorNormal.set(normal[0], normal[2], -normal[1]).normalize();
    mesh.position.set(x, z, -y).addScaledVector(this.floorNormal, DETONATION_OFFSET);
    mesh.quaternion.setFromUnitVectors(UP, this.floorNormal);
  }
}

const FLIGHT_CAPACITY = 192;
const FIRE_TRAIL_SECONDS = 0.25;
const GLINT_TRAIL_SECONDS = 0.085;

class FlightBatch {
  private readonly style = new InstancedBufferAttribute(new Float32Array(FLIGHT_CAPACITY * 4), 4).setUsage(DynamicDrawUsage);
  private readonly direction = new InstancedBufferAttribute(new Float32Array(FLIGHT_CAPACITY * 3), 3).setUsage(DynamicDrawUsage);
  private readonly geometry = new PlaneGeometry(1, 1);
  private readonly matrix = new Matrix4();
  readonly mesh: InstancedMesh<PlaneGeometry, MeshBasicNodeMaterial>;

  constructor(emissive: boolean, clippingPlanes: Plane[] | null) {
    this.geometry.setAttribute('trailStyle', this.style);
    this.geometry.setAttribute('flightDirection', this.direction);
    const clipPlane = clippingPlanes === null ? null : syncClipPlaneUniform(clippingPlanes);
    const material = new MeshBasicNodeMaterial({
      ...(emissive ? { blending: AdditiveBlending } : {}),
      transparent: true,
      depthWrite: false,
      toneMapped: false,
    });
    if (clippingPlanes !== null) material.clippingPlanes = clippingPlanes;

    this.mesh = new InstancedMesh(this.geometry, material, FLIGHT_CAPACITY);
    this.mesh.instanceMatrix.setUsage(DynamicDrawUsage);
    this.mesh.count = 0;
    this.mesh.visible = false;
    this.mesh.frustumCulled = false;
    this.mesh.renderOrder = emissive ? 27 : 26;

    const vTrailUv = varyingProperty('vec2', 'vTrailUv');
    const vLightAndOpacity = varyingProperty('vec2', 'vTrailLightOpacity');
    const vWorldPos = varyingProperty('vec3', 'vTrailWorldPos');

    const instMatrix = instancedBufferAttribute<'mat4'>(this.mesh.instanceMatrix, 'mat4');
    const trailStyle = attribute('trailStyle', 'vec4');
    const flightDirection = attribute('flightDirection', 'vec3');

    material.vertexNode = Fn(() => {
      vTrailUv.assign(uv());
      vLightAndOpacity.assign(trailStyle.xy);
      const localOrigin = instMatrix.mul(vec4(0.0, 0.0, 0.0, 1.0));
      const mvOrigin = modelViewMatrix.mul(localOrigin);
      const dir = modelViewMatrix.mul(vec4(flightDirection, 0.0)).xy;
      const heading = select(dot(dir, dir).greaterThan(0.001), atan(dir.y, dir.x), float(0.0));
      const angle = heading.add(trailStyle.z);
      const axis = vec2(cos(angle), sin(angle));
      const offset = positionGeometry.xy.mul(vec2(trailStyle.w, instMatrix.mul(vec4(1.0, 0.0, 0.0, 0.0)).x));
      const shifted = mvOrigin.xy.add(axis.mul(offset.x)).add(vec2(axis.y.negate(), axis.x).mul(offset.y));
      vWorldPos.assign(modelWorldMatrix.mul(localOrigin).xyz);
      return cameraProjectionMatrix.mul(vec4(shifted, mvOrigin.z, mvOrigin.w));
    })();

    material.colorNode = Fn(() => {
      if (clipPlane !== null) tslClipPlaneDiscard(vWorldPos, clipPlane);
      const p = vTrailUv.mul(2.0).sub(1.0);
      const r2 = dot(p, p);
      const fade = float(1.0).sub(smoothstep(0.20, 1.0, r2)).mul(exp(r2.mul(-3.3)));
      if (emissive) {
        const base = mix(vec3(0.59, 0.57, 0.52), vec3(1.0, 0.25, 0.019), vLightAndOpacity.x);
        const core = vLightAndOpacity.x.mul(exp(r2.mul(-18.0))).mul(vec3(0.28, 0.55, 0.10));
        return vec4(base.add(core).mul(vLightAndOpacity.y).mul(fade), 1.0);
      }
      const rag = sin(p.x.mul(11.0).add(p.y.mul(7.0))).mul(sin(p.y.mul(13.0).sub(p.x.mul(3.0))));
      const tint = mix(vec3(0.105, 0.102, 0.096), vec3(0.068, 0.038, 0.022), vLightAndOpacity.x);
      return vec4(tint, vLightAndOpacity.y.mul(fade).mul(float(0.8).add(rag.mul(0.2))));
    })();
  }

  add(position: Vector3, direction: Vector3, width: number, length: number, heat: number, power: number, angle: number): void {
    const i = this.mesh.count;
    if (i === FLIGHT_CAPACITY) return;
    this.mesh.count += 1;
    this.mesh.setMatrixAt(i, this.matrix.makeScale(width, width, width).setPosition(position));
    this.style.setXYZW(i, heat, power, angle, length);
    this.direction.setXYZ(i, direction.x, direction.y, direction.z);
  }

  publish(): void {
    this.mesh.visible = this.mesh.count > 0;
    if (!this.mesh.visible) return;
    this.mesh.instanceMatrix.needsUpdate = this.style.needsUpdate = this.direction.needsUpdate = true;
  }

  dispose(): void {
    this.mesh.dispose(); this.geometry.dispose(); this.mesh.material.dispose();
  }
}

/** Billboard pools evaluated on a fixed tick grid from the sampled flight, including bounce vertices. */
export class GrenadeFlightTrails {
  readonly root = new Group();
  private readonly embers: FlightBatch;
  private readonly wisps: FlightBatch;
  private readonly position = new Vector3();
  private readonly direction = new Vector3();

  constructor(clippingPlanes: Plane[] | null = null) {
    this.embers = new FlightBatch(true, clippingPlanes);
    this.wisps = new FlightBatch(false, clippingPlanes);
    this.root.add(this.wisps.mesh, this.embers.mesh);
  }

  /** Pass the playhead frame's interpolated projectiles and the raw replay frames. */
  update(projectiles: readonly ReplayProjectileRecord[], frames: readonly ReplayFrameRecord[], tick: number, tickRate: number): void {
    this.embers.mesh.count = this.wisps.mesh.count = 0;
    const lastFrame = frameIndexAtTick(frames, tick);
    for (let i = 0; i < projectiles.length; i += 1) {
      const flight = projectiles[i]!;
      if (!flight.active || flight.phase !== 'flying' || tick < flight.start_tick || tick >= flight.end_tick + 1) continue;
      const fire = flight.kind === 'molotov' || flight.kind === 'incendiary';
      if (!fire && flight.kind !== 'he' && flight.kind !== 'smoke' && flight.kind !== 'flash') continue;
      this.trace(flight, frames, lastFrame, tick, tickRate, fire);
    }
    this.embers.publish(); this.wisps.publish();
  }

  dispose(): void {
    this.root.removeFromParent();
    this.embers.dispose(); this.wisps.dispose();
  }

  private trace(flight: ReplayProjectileRecord, frames: readonly ReplayFrameRecord[], index: number, tick: number, tickRate: number, fire: boolean): void {
    const life = fire ? FIRE_TRAIL_SECONDS : GLINT_TRAIL_SECONDS;
    const step = tickRate / (fire ? 48 : 30);
    const oldest = Math.max(flight.start_tick, tick - tickRate * life);
    const seed = seedOf(flight.id);
    let slot = Math.floor((tick - flight.start_tick) / step);
    let sampleTick = flight.start_tick + slot * step;
    let rightTick = tick;
    let right = flight.position;
    for (let frameIndex = index; frameIndex >= 0 && sampleTick >= oldest; frameIndex -= 1) {
      const frame = frames[frameIndex]!;
      if (frame.tick < flight.start_tick || rightTick - frame.tick > tickRate * 0.20) break;
      const left = flightAt(frame.projectiles, flight.id);
      if (left === undefined) break;
      const duration = rightTick - frame.tick;
      if (duration <= 0) continue;
      const dx = right[0] - left.position[0], dy = right[1] - left.position[1], dz = right[2] - left.position[2];
      const speed = Math.hypot(dx, dy, dz) * tickRate / duration;
      this.direction.set(dx, dz, -dy).normalize();
      while (sampleTick >= Math.max(oldest, frame.tick)) {
        if (speed >= (fire ? 16 : 420)) {
          const f = clamp01((sampleTick - frame.tick) / duration);
          const age = (tick - sampleTick) / tickRate;
          this.position.set(left.position[0] + dx * f, left.position[2] + dz * f, -left.position[1] - dy * f);
          const scatter = seed + slot * 0.618033988749895;
          this.emit(flight.kind, fire, age, age / life, scatter - Math.floor(scatter), slot);
        }
        slot -= 1;
        sampleTick = flight.start_tick + slot * step;
      }
      rightTick = frame.tick;
      right = left.position;
    }
  }

  private emit(kind: string, fire: boolean, age: number, life: number, jitter: number, slot: number): void {
    const fade = (1 - life) ** 2;
    if (fire) {
      const drift = age * 17;
      this.position.x += Math.sin(jitter * TAU) * drift;
      this.position.z += Math.cos(jitter * TAU) * drift;
      this.position.y += 1.6 + age * 20 * jitter;
      const size = 1.1 + 1.6 * jitter;
      this.embers.add(this.position, this.direction, size, 2.4 * size, 1, (0.95 + jitter * 1.6) * fade, jitter - 0.5);
      if (slot % 2 === 0) {
        const width = 4 + 12 * life;
        this.wisps.add(this.position, this.direction, width, width * 1.45, 1, 0.22 * (1 - life), jitter * TAU);
      }
    } else {
      this.embers.add(this.position, this.direction, 1.1, 6.5, 0, 0.14 * fade, 0);
      if (kind === 'smoke' || (kind === 'he' && slot % 2 === 0)) {
        const width = 3.5 + 5 * life;
        this.wisps.add(this.position, this.direction, width, width * 1.6, 0, 0.095 * (1 - life), jitter - 0.5);
      }
    }
  }
}

function flightAt(projectiles: readonly ReplayProjectileRecord[], id: string): ReplayProjectileRecord | undefined {
  for (let i = projectiles.length - 1; i >= 0; i -= 1) {
    const projectile = projectiles[i]!;
    if (projectile.id === id && projectile.phase === 'flying' && projectile.active) return projectile;
  }
  return undefined;
}

// Current CS2 item definition indices for the primary and pistol slots, including the Zeus.
const DROP_ITEMS = new Set([1, 2, 3, 4, 7, 8, 9, 10, 11, 13, 14, 16, 17, 19, 23, 24, 25, 26, 27, 28, 29,
  30, 31, 32, 33, 34, 35, 36, 38, 39, 40, 60, 61, 63, 64]);
const PICKUP_DISTANCE = 72;
const DROP_FLOOR_OFFSET = 1.25;
const SUPPORT_PROBE_HEIGHT = 0.125;
const FOOTPRINT_STEP = 4;
const FOOTPRINT_RISE = 18;

function samplePropSupport(surface: WorldSurfaceQuery, origin: Point3, maxDrop: number, tick: number): WorldSurfaceContact | null {
  const [x, y, z] = origin;
  const height = surface.sampleGround(x, y, z, tick);
  if (height === null || z - height > maxDrop) return null;
  const hit = surface.resolveCollision?.([x, y, height + SUPPORT_PROBE_HEIGHT], 2 * SUPPORT_PROBE_HEIGHT, tick);
  return { position: [x, y, height], normal: hit != null && hit.normal[2] >= 0.65 ? hit.normal : [0, 0, 1] };
}

export interface DroppedWeaponPlacement {
  readonly id: string;
  readonly item: number;
  readonly paint: ReplayPlayerRecord['weapon_paint'];
  readonly weaponKey: string;
  /** Source world coordinates and yaw in degrees, as used by player props. */
  readonly position: Point3;
  readonly yaw: number;
  readonly support?: { readonly contact: WorldSurfaceContact; readonly tick: number };
}

interface PendingDrop {
  readonly tick: number;
  readonly releaseTick: number;
  readonly holder: string;
  readonly entity: number | null;
  readonly placement: DroppedWeaponPlacement;
}

interface PlayerObservation {
  readonly tick: number;
  readonly player: ReplayPlayerRecord;
}

const NO_DROPS: readonly DroppedWeaponPlacement[] = [];
type DropSurface = Pick<DecalSurfaceQuery, 'ground'> | WorldSurfaceQuery;

/** Build round-local changes once. Tick queries reuse immutable placement lists. */
export class DroppedWeaponTracker {
  private readonly changes: { tick: number; placements: readonly DroppedWeaponPlacement[] }[] = [];

  constructor(
    frames: readonly ReplayFrameRecord[], deaths: readonly ReplayDeathEvent[],
    private readonly roundStartTick: number, private readonly roundEndTick: number, tickRate: number,
    surface?: DropSurface,
  ) {
    const previous = new Map<string, PlayerObservation>();
    const lastAlive = new Map<string, PlayerObservation>();
    const active: PendingDrop[] = [];
    let frameIndex = frameIndexAtTick(frames, roundStartTick - 1) + 1;
    let deathIndex = frameIndexAtTick(deaths, roundStartTick - 1) + 1;
    let releaseIndex = deathIndex;
    let visible = NO_DROPS;
    while (frameIndex < frames.length || deathIndex < deaths.length || releaseIndex < deaths.length) {
      const frame = frames[frameIndex];
      const releaseTick = deathGripReleaseTick(deaths[releaseIndex]?.tick ?? Infinity, tickRate);
      const tick = Math.min(frame?.tick ?? Infinity, deaths[deathIndex]?.tick ?? Infinity, releaseTick);
      if (tick > roundEndTick) break;
      let changed = false;
      if (frame?.tick === tick) {
        frameIndex += 1;
        for (const player of frame.players) {
          const before = previous.get(player.id);
          const observation = { tick, player };
          previous.set(player.id, observation);
          if (!player.alive) continue;
          lastAlive.set(player.id, observation);
          if (before !== undefined && before.player.alive && tick - before.tick <= tickRate * 0.5
            && before.player.motion?.pawn_entity === player.motion?.pawn_entity) {
            changed = collectPickups(active, player, before, tick) || changed;
          }
        }
      }
      for (let death = deaths[deathIndex]; death?.tick === tick; death = deaths[++deathIndex]) {
        const victim = lastAlive.get(death.victim_player_id);
        if (victim === undefined) continue;
        lastAlive.delete(death.victim_player_id);
        const drop = tick - victim.tick <= tickRate ? placeDrop(victim.player, tick, tickRate, surface) : null;
        if (drop !== null) active.push(drop);
      }
      if (tick === releaseTick) {
        do { releaseIndex += 1; } while (deathGripReleaseTick(deaths[releaseIndex]?.tick ?? Infinity, tickRate) === tick);
      }
      if (changed || tick === releaseTick) {
        const placements = active.filter((drop) => drop.releaseTick <= tick).map((drop) => drop.placement);
        if (placements.length === visible.length && placements.every((drop, i) => drop === visible[i])) continue;
        visible = placements;
        this.changes.push({ tick, placements });
      }
    }
  }

  atTick(currentTick: number, roundStartTick = this.roundStartTick): readonly DroppedWeaponPlacement[] {
    if (roundStartTick !== this.roundStartTick || currentTick > this.roundEndTick) return NO_DROPS;
    return this.changes[frameIndexAtTick(this.changes, currentTick)]?.placements ?? NO_DROPS;
  }
}

function placeDrop(player: ReplayPlayerRecord, tick: number, tickRate: number, surface: DropSurface | undefined): PendingDrop | null {
  const item = player.weapon_item;
  if (item === null || !DROP_ITEMS.has(item)) return null;
  const releaseTick = deathGripReleaseTick(tick, tickRate);
  const hasBvh = surface !== undefined && 'sampleGround' in surface;
  const floor = hasBvh ? samplePropSupport(surface, player.position, 96, releaseTick) : surface?.ground(player.position, 96);
  if (floor === null || (floor === undefined && player.motion?.airborne === true)) return null;
  const [x, y, z] = floor?.position ?? player.position;
  const id = `drop:${tick}:${player.id}:${item}`;
  return { tick, releaseTick, holder: player.id, entity: player.motion?.active_weapon_entity ?? null,
    placement: { id, item, paint: player.weapon_paint, weaponKey: playerWeaponKey(player)!,
      position: [x, y, z + (hasBvh ? 0 : DROP_FLOOR_OFFSET)], yaw: seedOf(id) * 360,
      ...(hasBvh && floor !== undefined ? { support: { contact: floor, tick: releaseTick } } : {}),
    } };
}

/** Places prop meshes and the objective visuals using the same replay-timed map support. */
export class WorldDynamicsRenderer {
  readonly c4: PlantedC4Visuals;
  private surface: WorldSurfaceQuery | null = null;
  private readonly propBounds = new WeakMap<Object3D, Box3>();
  private readonly localBounds = new Box3();
  private readonly inverse = new Matrix4();
  private readonly transform = new Matrix4();
  private readonly point = new Vector3();
  private readonly normal = new Vector3();
  private readonly yaw = new Quaternion();
  private readonly seat: C4Seat = { position: new Vector3(), rotation: new Quaternion() };

  constructor(clippingPlanes: Plane[] | null = null) {
    this.c4 = new PlantedC4Visuals(clippingPlanes);
  }

  setSurfaceQuery(query: WorldSurfaceQuery | null): void {
    this.surface = query;
  }

  trackDrops(frames: readonly ReplayFrameRecord[], deaths: readonly ReplayDeathEvent[], start: number, end: number, tickRate: number): DroppedWeaponTracker {
    return new DroppedWeaponTracker(frames, deaths, start, end, tickRate, this.surface ?? undefined);
  }

  placeDroppedWeapon(body: Object3D, drop: DroppedWeaponPlacement): void {
    const { support } = drop;
    if (support === undefined) {
      body.position.fromArray(sourcePoint(drop.position));
      body.rotation.set(0, drop.yaw * Math.PI / 180, 0);
    } else this.placeProp(body, support.contact.position, support.contact, drop.yaw, support.tick);
  }

  updateBomb(body: Object3D, bomb: ReplayBombRecord | null, tick: number, tickRate: number, plantTick: number,
    terminalTick: number | null = null, timerSeconds = C4_TIMER, yaw = 0, keypad: Point3 = C4_LED): void {
    const floor = bomb === null ? null : this.surface === null ? undefined : samplePropSupport(this.surface, bomb.position, 32, tick);
    body.visible = bomb !== null && bombPhase(bomb.state) === 'planted';
    if (bomb !== null && body.visible) this.placeProp(body, bomb.position, floor ?? null, yaw, tick);
    this.c4.update(bomb, tick, tickRate, plantTick, terminalTick, timerSeconds, yaw, floor, keypad, body.visible ? this.seat : undefined);
  }

  dispose(): void {
    this.c4.dispose();
  }

  private placeProp(body: Object3D, origin: Point3, floor: WorldSurfaceContact | null, yaw: number, tick: number): void {
    const { position, rotation } = this.seat;
    const bounds = this.boundsFor(body);
    const base = bounds.isEmpty() ? 0 : bounds.min.y;
    position.fromArray(sourcePoint(floor?.position ?? origin));
    if (floor === null) this.normal.copy(WORLD_UP);
    else this.normal.fromArray(sourcePoint(floor.normal));
    this.yaw.setFromAxisAngle(WORLD_UP, yaw * Math.PI / 180);
    rotation.setFromUnitVectors(WORLD_UP, this.normal).multiply(this.yaw);
    const surface = this.surface;
    if (floor !== null && surface !== null && !bounds.isEmpty()) {
      // A rigid prop touching two treads is supported by the higher tread under its underside.
      const nx = Math.max(1, Math.ceil((bounds.max.x - bounds.min.x) / FOOTPRINT_STEP));
      const nz = Math.max(1, Math.ceil((bounds.max.z - bounds.min.z) / FOOTPRINT_STEP));
      let raise = 0;
      for (let ix = 0; ix <= nx; ix++) for (let iz = 0; iz <= nz; iz++) {
        this.point.set(bounds.min.x + (bounds.max.x - bounds.min.x) * ix / nx, 0,
          bounds.min.z + (bounds.max.z - bounds.min.z) * iz / nz).applyQuaternion(rotation).add(position);
        const { x, y, z } = this.point;
        const height = surface.sampleGround(x, -z, y + FOOTPRINT_RISE - 3, tick);
        if (height !== null) raise = Math.max(raise, height - y);
      }
      position.y += raise;
    }
    body.quaternion.copy(rotation);
    body.position.copy(position).addScaledVector(this.normal, -base);
  }

  private boundsFor(body: Object3D): Box3 {
    const cached = this.propBounds.get(body);
    if (cached !== undefined) return cached;
    const bounds = new Box3();
    body.updateWorldMatrix(true, true);
    this.inverse.copy(body.matrixWorld).invert();
    body.traverse((object) => {
      if (!(object instanceof Mesh)) return;
      const geometry = object.geometry;
      if (geometry.boundingBox === null) geometry.computeBoundingBox();
      this.transform.multiplyMatrices(this.inverse, object.matrixWorld);
      bounds.union(this.localBounds.copy(geometry.boundingBox).applyMatrix4(this.transform));
    });
    this.propBounds.set(body, bounds);
    return bounds;
  }
}

function collectPickups(active: PendingDrop[], player: ReplayPlayerRecord, before: PlayerObservation, tick: number): boolean {
  const entity = player.motion?.active_weapon_entity;
  const exact = entity == null ? -1 : active.findIndex((drop) => drop.entity === entity && drop.placement.item === player.weapon_item
    && drop.holder !== player.id && tick > drop.tick);
  if (exact >= 0) active.splice(exact, 1);
  let picked = exact >= 0;
  // A definition changing hands requires a new inventory entry. An equip change alone is ambiguous.
  const previousItems = before.player.inventory?.weapons;
  const currentItems = player.inventory?.weapons;
  if (previousItems === undefined || currentItems === undefined) return picked;
  for (const acquired of currentItems) {
    if ((exact >= 0 && acquired.active) || previousItems.some((entry) => entry.item === acquired.item)) continue;
    const paint = acquired.active ? player.weapon_paint : inventoryItemPaint(acquired);
    let nearest = PICKUP_DISTANCE;
    let inferred = -1;
    for (let i = 0; i < active.length; i += 1) {
      const drop = active[i]!;
      if (drop.holder === player.id || tick <= drop.tick || acquired.item !== drop.placement.item
        || (acquired.active && entity != null && drop.entity !== null) || !samePaint(paint, drop.placement.paint)) continue;
      const [x, y, z] = drop.placement.position;
      const distance = Math.hypot(player.position[0] - x, player.position[1] - y, player.position[2] - z);
      if (distance <= nearest) { nearest = distance; inferred = i; }
    }
    if (inferred !== -1) { active.splice(inferred, 1); picked = true; }
  }
  return picked;
}

function samePaint(a: ReplayPlayerRecord['weapon_paint'], b: ReplayPlayerRecord['weapon_paint']): boolean {
  return a === b || (a !== null && b !== null && a.kit === b.kit && a.seed === b.seed && Math.abs(a.wear - b.wear) < 0.001);
}
