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

const C4_CONFIG = {
  timerSeconds: 40,
  detonationSeconds: 0.65,
  ledOffset: [3.5, -1.75, 6.2] as const satisfies Point3,
  redRgb: [1, 0.014, 0.003] as const,
  flashRgb: [1, 0.44, 0.16] as const,
  detonationFloorOffset: 0.6,
  glowRenderOrder: 25,
  groundSupportMaxDrop: 32,
  clipPlaneDisabled: [0, -1, 0, 1e7] as const,
  beep: {
    startDelaySeconds: 1,
    quietEndSeconds: 1,
    minIntervalSeconds: 0.15,
    rampScale: 0.9,
    pulseFadeStart: 0.055,
    pulseFadeEnd: 0.32,
  },
  led: {
    size: 14,
    energy: 5.3,
    bounceSize: 62,
    bounceEnergy: 0.21,
    lightRadius: 112,
    lightIntensity: 2.2,
  },
  detonation: {
    flashHeight: 18,
    flashDecay: 19,
    flashFadeStart: 0.6,
    flashBaseSize: 94,
    flashGrowth: 130,
    flashEnergy: 12,
    groundBaseSize: 56,
    groundGrowth: 515,
    groundEnergy: 1.15,
    groundDecay: 5,
    lightRadius: 560,
  },
} as const;

const GRENADE_TRAIL_CONFIG = {
  capacity: 192,
  emberRenderOrder: 27,
  wispRenderOrder: 26,
  maxFrameGapSeconds: 0.20,
  goldenRatio: 0.618033988749895,
  attributes: {
    trailStyle: 'trailStyle',
    flightDirection: 'flightDirection',
  },
  fire: {
    lifeSeconds: 0.25,
    sampleHz: 48,
    minSpeed: 16,
    driftSpeed: 17,
    liftBase: 1.6,
    liftRate: 20,
    emberBaseSize: 1.1,
    emberSizeJitter: 1.6,
    emberLengthScale: 2.4,
    emberPowerBase: 0.95,
    emberPowerJitter: 1.6,
    wispBaseWidth: 4,
    wispWidthGrowth: 12,
    wispLengthScale: 1.45,
    wispOpacity: 0.22,
  },
  glint: {
    lifeSeconds: 0.085,
    sampleHz: 30,
    minSpeed: 420,
    emberWidth: 1.1,
    emberLength: 6.5,
    emberPower: 0.14,
    wispBaseWidth: 3.5,
    wispWidthGrowth: 5,
    wispLengthScale: 1.6,
    wispOpacity: 0.095,
  },
  shader: {
    headingEpsilon: 0.001,
    fadeStart: 0.20,
    radialDecay: -3.3,
    coreDecay: -18.0,
    coolEmberRgb: [0.59, 0.57, 0.52] as const,
    hotEmberRgb: [1.0, 0.25, 0.019] as const,
    coreRgb: [0.28, 0.55, 0.10] as const,
    coolWispRgb: [0.105, 0.102, 0.096] as const,
    hotWispRgb: [0.068, 0.038, 0.022] as const,
    ragFreqA: [11.0, 7.0] as const,
    ragFreqB: [13.0, 3.0] as const,
    ragBase: 0.8,
    ragAmp: 0.2,
  },
} as const;

const DROP_CONFIG = {
  pickupDistance: 72,
  floorOffset: 1.25,
  supportProbeHeight: 0.125,
  minFloorNormalZ: 0.65,
  maxDropProbe: 96,
  footprintStep: 4,
  footprintRise: 18,
  footprintProbeInset: 3,
  continuousObservationMaxSeconds: 0.5,
  wearTolerance: 0.001,
} as const;

const C4_RED = new Color(...C4_CONFIG.redRgb);
const C4_FLASH = new Color(...C4_CONFIG.flashRgb);
const UP = new Vector3(0, 0, 1);
const WORLD_UP = new Vector3(0, 1, 0);

// CS2 client build 27045800 starts the glow at plant + 1 s and schedules each
// next glow after max(0.15, 0.1 + 0.9 * timeLeft / timer). The LED skips the final second.
function c4GlowPhase(elapsed: number, timerSeconds: number): number {
  const { startDelaySeconds, rampScale, minIntervalSeconds } = C4_CONFIG.beep;
  const age = elapsed - startDelaySeconds;
  const acceleration = rampScale / timerSeconds;
  const firstInterval = 1 - acceleration;
  const decay = Math.log1p(-acceleration);
  const acceleratingPulses = Math.ceil(Math.log(minIntervalSeconds / firstInterval) / decay);
  // The interval shrinks by a fixed ratio per pulse until it reaches the 150 ms floor.
  const rampEnd = -firstInterval * Math.expm1(acceleratingPulses * decay) / acceleration;
  const cycles = age < rampEnd ? Math.log1p(-age * acceleration / firstInterval) / decay
    : acceleratingPulses + (age - rampEnd) / minIntervalSeconds;
  return cycles - Math.floor(cycles);
}

const FALLBACK_SPRITE_TEXTURE = new DataTexture(new Uint8Array([0, 0, 0, 0]), 1, 1, RGBAFormat, UnsignedByteType);
FALLBACK_SPRITE_TEXTURE.needsUpdate = true;

function syncClipPlaneUniform(clippingPlanes: readonly Plane[]): Node<'vec4'> {
  const [dx, dy, dz, dw] = C4_CONFIG.clipPlaneDisabled;
  const value = new Vector4(dx, dy, dz, dw);
  const node = uniform(value);
  node.onUpdate(() => {
    const plane = clippingPlanes[0];
    if (plane !== undefined) value.set(plane.normal.x, plane.normal.y, plane.normal.z, plane.constant);
    else value.set(dx, dy, dz, dw);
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
  mesh.renderOrder = C4_CONFIG.glowRenderOrder;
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
    terminalTick: number | null = null, timerSeconds: number = C4_CONFIG.timerSeconds, yaw = 0,
    floor?: WorldSurfaceContact | null, keypad: Point3 = C4_CONFIG.ledOffset, seat?: C4Seat,
  ): void {
    this.root.visible = false;
    this.pointLight.intensity = this.pointLight.radius = 0;
    this.pointLight.color.setRGB(0, 0, 0);
    this.pointLight.position.set(0, 0, 0);
    if (bomb === null || currentTick < plantTick || tickRate <= 0) return;
    const state = bombPhase(bomb.state);
    const elapsed = (currentTick - plantTick) / tickRate;
    const [x, y, z] = bomb.position;
    const { detonationSeconds, beep, led, detonation } = C4_CONFIG;

    // Terminal ARPL snapshots can be held across a fractional tick. Use the event boundary.
    if (state === 'exploded') {
      const age = terminalTick === null ? elapsed - timerSeconds : (currentTick - terminalTick) / tickRate;
      if (age < 0 || age >= detonationSeconds) return;
      const life = age / detonationSeconds;
      const peak = Math.exp(-age * detonation.flashDecay) * (1 - cpuSmoothstep(detonation.flashFadeStart, 1, life));
      this.placeFloor(this.groundFlash, bomb.position, floor);
      this.flash.position.set(x, z + detonation.flashHeight, -y);
      drawGlow(this.flash, detonation.flashBaseSize + detonation.flashGrowth * life, C4_FLASH, detonation.flashEnergy * peak);
      drawGlow(
        this.groundFlash,
        detonation.groundBaseSize + detonation.groundGrowth * life,
        C4_FLASH,
        floor === null ? 0 : detonation.groundEnergy * Math.exp(-age * detonation.groundDecay) * (1 - life),
      );
      this.led.visible = this.bounce.visible = false;
      this.setLight(this.flash.position, C4_FLASH, detonation.lightRadius, detonation.flashEnergy * peak);
    } else if (state === 'planted' && elapsed >= beep.startDelaySeconds && timerSeconds - elapsed > beep.quietEndSeconds) {
      const pulse = 1 - cpuSmoothstep(beep.pulseFadeStart, beep.pulseFadeEnd, c4GlowPhase(elapsed, timerSeconds));
      if (seat === undefined) {
        const angle = yaw * Math.PI / 180;
        const cos = Math.cos(angle), sin = Math.sin(angle);
        this.led.position.set(x + keypad[0] * cos - keypad[1] * sin, z + keypad[2],
          -(y + keypad[0] * sin + keypad[1] * cos));
      } else this.led.position.fromArray(sourcePoint(keypad)).applyQuaternion(seat.rotation).add(seat.position);
      this.placeFloor(this.bounce, bomb.position, floor);
      drawGlow(this.led, led.size, C4_RED, led.energy * pulse);
      drawGlow(this.bounce, led.bounceSize, C4_RED, floor === null ? 0 : led.bounceEnergy * pulse);
      this.flash.visible = this.groundFlash.visible = false;
      this.setLight(this.led.position, C4_RED, led.lightRadius, led.lightIntensity * pulse);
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
    mesh.position.set(x, z, -y).addScaledVector(this.floorNormal, C4_CONFIG.detonationFloorOffset);
    mesh.quaternion.setFromUnitVectors(UP, this.floorNormal);
  }
}

class FlightBatch {
  private readonly style = new InstancedBufferAttribute(new Float32Array(GRENADE_TRAIL_CONFIG.capacity * 4), 4).setUsage(DynamicDrawUsage);
  private readonly direction = new InstancedBufferAttribute(new Float32Array(GRENADE_TRAIL_CONFIG.capacity * 3), 3).setUsage(DynamicDrawUsage);
  private readonly geometry = new PlaneGeometry(1, 1);
  private readonly matrix = new Matrix4();
  readonly mesh: InstancedMesh<PlaneGeometry, MeshBasicNodeMaterial>;

  constructor(emissive: boolean, clippingPlanes: Plane[] | null) {
    const { attributes, capacity, emberRenderOrder, wispRenderOrder, shader } = GRENADE_TRAIL_CONFIG;
    this.geometry.setAttribute(attributes.trailStyle, this.style);
    this.geometry.setAttribute(attributes.flightDirection, this.direction);
    const clipPlane = clippingPlanes === null ? null : syncClipPlaneUniform(clippingPlanes);
    const material = new MeshBasicNodeMaterial({
      ...(emissive ? { blending: AdditiveBlending } : {}),
      transparent: true,
      depthWrite: false,
      toneMapped: false,
    });
    if (clippingPlanes !== null) material.clippingPlanes = clippingPlanes;

    this.mesh = new InstancedMesh(this.geometry, material, capacity);
    this.mesh.instanceMatrix.setUsage(DynamicDrawUsage);
    this.mesh.count = 0;
    this.mesh.visible = false;
    this.mesh.frustumCulled = false;
    this.mesh.renderOrder = emissive ? emberRenderOrder : wispRenderOrder;

    const vTrailUv = varyingProperty('vec2', 'vTrailUv');
    const vLightAndOpacity = varyingProperty('vec2', 'vTrailLightOpacity');
    const vWorldPos = varyingProperty('vec3', 'vTrailWorldPos');

    const instMatrix = instancedBufferAttribute<'mat4'>(this.mesh.instanceMatrix, 'mat4');
    const trailStyle = attribute(attributes.trailStyle, 'vec4');
    const flightDirection = attribute(attributes.flightDirection, 'vec3');

    material.vertexNode = Fn(() => {
      vTrailUv.assign(uv());
      vLightAndOpacity.assign(trailStyle.xy);
      const localOrigin = instMatrix.mul(vec4(0.0, 0.0, 0.0, 1.0));
      const mvOrigin = modelViewMatrix.mul(localOrigin);
      const dir = modelViewMatrix.mul(vec4(flightDirection, 0.0)).xy;
      const heading = select(dot(dir, dir).greaterThan(shader.headingEpsilon), atan(dir.y, dir.x), float(0.0));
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
      const fade = float(1.0).sub(smoothstep(shader.fadeStart, 1.0, r2)).mul(exp(r2.mul(shader.radialDecay)));
      if (emissive) {
        const base = mix(vec3(...shader.coolEmberRgb), vec3(...shader.hotEmberRgb), vLightAndOpacity.x);
        const core = vLightAndOpacity.x.mul(exp(r2.mul(shader.coreDecay))).mul(vec3(...shader.coreRgb));
        return vec4(base.add(core).mul(vLightAndOpacity.y).mul(fade), 1.0);
      }
      const rag = sin(p.x.mul(shader.ragFreqA[0]).add(p.y.mul(shader.ragFreqA[1])))
        .mul(sin(p.y.mul(shader.ragFreqB[0]).sub(p.x.mul(shader.ragFreqB[1]))));
      const tint = mix(vec3(...shader.coolWispRgb), vec3(...shader.hotWispRgb), vLightAndOpacity.x);
      return vec4(tint, vLightAndOpacity.y.mul(fade).mul(float(shader.ragBase).add(rag.mul(shader.ragAmp))));
    })();
  }

  add(position: Vector3, direction: Vector3, width: number, length: number, heat: number, power: number, angle: number): void {
    const i = this.mesh.count;
    if (i === GRENADE_TRAIL_CONFIG.capacity) return;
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
    const { fire: fireCfg, glint: glintCfg, maxFrameGapSeconds, goldenRatio } = GRENADE_TRAIL_CONFIG;
    const life = fire ? fireCfg.lifeSeconds : glintCfg.lifeSeconds;
    const step = tickRate / (fire ? fireCfg.sampleHz : glintCfg.sampleHz);
    const oldest = Math.max(flight.start_tick, tick - tickRate * life);
    const seed = seedOf(flight.id);
    let slot = Math.floor((tick - flight.start_tick) / step);
    let sampleTick = flight.start_tick + slot * step;
    let rightTick = tick;
    let right = flight.position;
    for (let frameIndex = index; frameIndex >= 0 && sampleTick >= oldest; frameIndex -= 1) {
      const frame = frames[frameIndex]!;
      if (frame.tick < flight.start_tick || rightTick - frame.tick > tickRate * maxFrameGapSeconds) break;
      const left = flightAt(frame.projectiles, flight.id);
      if (left === undefined) break;
      const duration = rightTick - frame.tick;
      if (duration <= 0) continue;
      const dx = right[0] - left.position[0], dy = right[1] - left.position[1], dz = right[2] - left.position[2];
      const speed = Math.hypot(dx, dy, dz) * tickRate / duration;
      this.direction.set(dx, dz, -dy).normalize();
      while (sampleTick >= Math.max(oldest, frame.tick)) {
        if (speed >= (fire ? fireCfg.minSpeed : glintCfg.minSpeed)) {
          const f = clamp01((sampleTick - frame.tick) / duration);
          const age = (tick - sampleTick) / tickRate;
          this.position.set(left.position[0] + dx * f, left.position[2] + dz * f, -left.position[1] - dy * f);
          const scatter = seed + slot * goldenRatio;
          this.emit(flight.kind, fire, age, age / life, scatter - Math.floor(scatter), slot);
        }
        slot -= 1;
        sampleTick = flight.start_tick + slot * step;
      }
      rightTick = frame.tick;
      right = left.position;
    }
  }

  private emit(kind: ReplayProjectileRecord['kind'], fire: boolean, age: number, life: number, jitter: number, slot: number): void {
    const { fire: fireCfg, glint: glintCfg } = GRENADE_TRAIL_CONFIG;
    const fade = (1 - life) ** 2;
    if (fire) {
      const drift = age * fireCfg.driftSpeed;
      this.position.x += Math.sin(jitter * TAU) * drift;
      this.position.z += Math.cos(jitter * TAU) * drift;
      this.position.y += fireCfg.liftBase + age * fireCfg.liftRate * jitter;
      const size = fireCfg.emberBaseSize + fireCfg.emberSizeJitter * jitter;
      this.embers.add(
        this.position,
        this.direction,
        size,
        fireCfg.emberLengthScale * size,
        1,
        (fireCfg.emberPowerBase + jitter * fireCfg.emberPowerJitter) * fade,
        jitter - 0.5,
      );
      if (slot % 2 === 0) {
        const width = fireCfg.wispBaseWidth + fireCfg.wispWidthGrowth * life;
        this.wisps.add(this.position, this.direction, width, width * fireCfg.wispLengthScale, 1, fireCfg.wispOpacity * (1 - life), jitter * TAU);
      }
    } else {
      this.embers.add(this.position, this.direction, glintCfg.emberWidth, glintCfg.emberLength, 0, glintCfg.emberPower * fade, 0);
      if (kind === 'smoke' || (kind === 'he' && slot % 2 === 0)) {
        const width = glintCfg.wispBaseWidth + glintCfg.wispWidthGrowth * life;
        this.wisps.add(this.position, this.direction, width, width * glintCfg.wispLengthScale, 0, glintCfg.wispOpacity * (1 - life), jitter - 0.5);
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
const DROP_ITEMS: ReadonlySet<number> = new Set([1, 2, 3, 4, 7, 8, 9, 10, 11, 13, 14, 16, 17, 19, 23, 24, 25, 26, 27, 28, 29,
  30, 31, 32, 33, 34, 35, 36, 38, 39, 40, 60, 61, 63, 64]);

function samplePropSupport(surface: WorldSurfaceQuery, origin: Point3, maxDrop: number, tick: number): WorldSurfaceContact | null {
  const { supportProbeHeight, minFloorNormalZ } = DROP_CONFIG;
  const [x, y, z] = origin;
  const height = surface.sampleGround(x, y, z, tick);
  if (height === null || z - height > maxDrop) return null;
  const hit = surface.resolveCollision?.([x, y, height + supportProbeHeight], 2 * supportProbeHeight, tick);
  return { position: [x, y, height], normal: hit != null && hit.normal[2] >= minFloorNormalZ ? hit.normal : [0, 0, 1] };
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
          if (before !== undefined && before.player.alive && tick - before.tick <= tickRate * DROP_CONFIG.continuousObservationMaxSeconds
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
  const floor = hasBvh
    ? samplePropSupport(surface, player.position, DROP_CONFIG.maxDropProbe, releaseTick)
    : surface?.ground(player.position, DROP_CONFIG.maxDropProbe);
  if (floor === null || (floor === undefined && player.motion?.airborne === true)) return null;
  const [x, y, z] = floor?.position ?? player.position;
  const id = `drop:${tick}:${player.id}:${item}`;
  return { tick, releaseTick, holder: player.id, entity: player.motion?.active_weapon_entity ?? null,
    placement: { id, item, paint: player.weapon_paint, weaponKey: playerWeaponKey(player)!,
      position: [x, y, z + (hasBvh ? 0 : DROP_CONFIG.floorOffset)], yaw: seedOf(id) * 360,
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
    terminalTick: number | null = null, timerSeconds: number = C4_CONFIG.timerSeconds, yaw = 0, keypad: Point3 = C4_CONFIG.ledOffset): void {
    const floor = bomb === null ? null : this.surface === null ? undefined : samplePropSupport(this.surface, bomb.position, C4_CONFIG.groundSupportMaxDrop, tick);
    body.visible = bomb !== null && bombPhase(bomb.state) === 'planted';
    if (bomb !== null && body.visible) this.placeProp(body, bomb.position, floor ?? null, yaw, tick);
    this.c4.update(bomb, tick, tickRate, plantTick, terminalTick, timerSeconds, yaw, floor, keypad, body.visible ? this.seat : undefined);
  }

  dispose(): void {
    this.c4.dispose();
  }

  private placeProp(body: Object3D, origin: Point3, floor: WorldSurfaceContact | null, yaw: number, tick: number): void {
    const { footprintStep, footprintRise, footprintProbeInset } = DROP_CONFIG;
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
      const nx = Math.max(1, Math.ceil((bounds.max.x - bounds.min.x) / footprintStep));
      const nz = Math.max(1, Math.ceil((bounds.max.z - bounds.min.z) / footprintStep));
      let raise = 0;
      for (let ix = 0; ix <= nx; ix++) for (let iz = 0; iz <= nz; iz++) {
        this.point.set(bounds.min.x + (bounds.max.x - bounds.min.x) * ix / nx, 0,
          bounds.min.z + (bounds.max.z - bounds.min.z) * iz / nz).applyQuaternion(rotation).add(position);
        const { x, y, z } = this.point;
        const height = surface.sampleGround(x, -z, y + footprintRise - footprintProbeInset, tick);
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
    let nearest: number = DROP_CONFIG.pickupDistance;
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
  return a === b || (a !== null && b !== null && a.kit === b.kit && a.seed === b.seed && Math.abs(a.wear - b.wear) < DROP_CONFIG.wearTolerance);
}
