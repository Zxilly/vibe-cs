import {
  AdditiveBlending, Color, DoubleSide, DynamicDrawUsage, Group, InstancedBufferAttribute, InstancedMesh,
  Matrix4, Mesh, PlaneGeometry, ShaderMaterial, Vector3, type Plane, type Texture,
} from 'three';

import type { NativeUtilitySpriteBundle } from '../../data/utilitySprites';
import type { ReplayBombRecord, ReplayDeathEvent, ReplayFrameRecord, ReplayPlayerRecord, ReplayProjectileRecord } from '../../shared/desktop/dto';
import { deathGripReleaseTick } from './playerRagdoll';
import { bombPhase, frameIndexAtTick } from '../map/replayModel';
import { createTexture } from './mapSceneTextures';
import { inventoryItemPaint, playerWeaponKey } from './playerLooks';
import type { Point3 } from './sceneMath';
import { clamp01, seedOf, smoothstep, TAU } from './utilityParticles';
import type { WorldSurfaceQuery } from './worldDecals';

const C4_TIMER = 40;
const C4_DETONATION_SECONDS = 0.65;
const C4_LED: Point3 = [3.5, -1.75, 6.2];
const C4_RED = new Color(1, 0.014, 0.003);
const C4_FLASH = new Color(1, 0.44, 0.16);
const UP = new Vector3(0, 0, 1);
const DETONATION_OFFSET = 0.6;

/** Analytically integrate the accelerating beep rate so phase stays continuous through the ramp. */
export function c4BlinkCycles(elapsed: number, timerSeconds = C4_TIMER): number {
  const ramp = Math.max(0.1, timerSeconds - 5);
  const acceleration = Math.log(10) / ramp;
  const age = Math.max(0, elapsed);
  return Math.expm1(Math.min(age, ramp) * acceleration) / acceleration + 10 * Math.max(0, age - ramp);
}

const GLOW_VERTEX = /* glsl */ `
  uniform bool billboard;
  varying vec2 glowUv;
  #include <clipping_planes_pars_vertex>
  void main() {
    glowUv = uv;
    vec4 mvPosition = modelViewMatrix * vec4(position, 1.0);
    if (billboard) {
      mvPosition = modelViewMatrix * vec4(0.0, 0.0, 0.0, 1.0);
      mvPosition.xy += position.xy * length(modelViewMatrix[0].xyz);
    }
    gl_Position = projectionMatrix * mvPosition;
    #include <clipping_planes_vertex>
  }
`;

const GLOW_FRAGMENT = /* glsl */ `
  uniform vec3 tint;
  uniform float energy;
  uniform sampler2D sprite;
  varying vec2 glowUv;
  #include <clipping_planes_pars_fragment>
  void main() {
    #include <clipping_planes_fragment>
    vec4 texel = texture2D(sprite, vec2(glowUv.x, 1.0 - glowUv.y));
    gl_FragColor = vec4(texel.rgb * tint * energy * texel.a, 1.0);
    #include <colorspace_fragment>
  }
`;

function glow(geometry: PlaneGeometry, billboard: boolean, clippingPlanes: Plane[] | null) {
  const material = new ShaderMaterial({
    uniforms: { billboard: { value: billboard }, tint: { value: new Color() },
      energy: { value: 0 }, sprite: { value: null as Texture | null } },
    vertexShader: GLOW_VERTEX, fragmentShader: GLOW_FRAGMENT,
    blending: AdditiveBlending, transparent: true, depthWrite: false, toneMapped: false,
    side: DoubleSide, forceSinglePass: true, clipping: clippingPlanes !== null, clippingPlanes,
  });
  const mesh = new Mesh(geometry, material);
  // The shader billboards an XY quad, so the CPU's planar bounds aren't authoritative.
  mesh.frustumCulled = false;
  mesh.renderOrder = 25;
  mesh.visible = false;
  return mesh;
}

function drawGlow(mesh: Mesh<PlaneGeometry, ShaderMaterial>, size: number, color: Color, intensity: number): void {
  mesh.visible = intensity > 0 && mesh.material.uniforms.sprite!.value !== null;
  mesh.scale.setScalar(size);
  mesh.material.uniforms.tint!.value.copy(color);
  mesh.material.uniforms.energy!.value = intensity;
}

export interface C4PointLight {
  /** Three world coordinates. Color is linear RGB. Zero intensity disables the slot. */
  readonly position: Vector3;
  readonly color: Color;
  radius: number;
  intensity: number;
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
    const led = this.led.material.uniforms.sprite!;
    const bounce = this.bounce.material.uniforms.sprite!;
    const flash = this.flash.material.uniforms.sprite!;
    led.value?.dispose();
    bounce.value?.dispose();
    flash.value?.dispose();
    led.value = sprites === null ? null : createTexture(sprites.native.textures.c4Led, false, 'clamp');
    bounce.value = sprites === null ? null : createTexture(sprites.native.textures.c4Cookie, false, 'clamp');
    flash.value = sprites === null ? null : createTexture(sprites.heFlare, false, 'clamp');
    this.groundFlash.material.uniforms.sprite!.value = flash.value;
    if (sprites === null) this.led.visible = this.bounce.visible = this.flash.visible = this.groundFlash.visible = false;
  }

  /** plantTick and terminalTick come from the objective events, in absolute Demo ticks.
   * The optional floor contact and keypad offset are Source coordinates. Yaw is in degrees. */
  update(
    bomb: ReplayBombRecord | null, currentTick: number, tickRate: number, plantTick: number,
    terminalTick: number | null = null, timerSeconds = C4_TIMER, yaw = 0,
    floor?: ReturnType<WorldSurfaceQuery['ground']>, keypad: Point3 = C4_LED,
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
      const peak = Math.exp(-age * 19) * (1 - smoothstep(0.6, 1, life));
      this.placeFloor(this.groundFlash, bomb.position, floor);
      this.flash.position.set(x, z + 18, -y);
      drawGlow(this.flash, 94 + 130 * life, C4_FLASH, 12 * peak);
      drawGlow(this.groundFlash, 56 + 515 * life, C4_FLASH, floor === null ? 0 : 1.15 * Math.exp(-age * 5) * (1 - life));
      this.led.visible = this.bounce.visible = false;
      this.setLight(this.flash.position, C4_FLASH, 560, 12 * peak);
    } else if (state === 'planted' && elapsed < timerSeconds) {
      const cycles = c4BlinkCycles(elapsed, timerSeconds);
      const phase = cycles - Math.floor(cycles);
      const pulse = 1 - smoothstep(0.055, 0.32, phase);
      const angle = yaw * Math.PI / 180;
      const cos = Math.cos(angle), sin = Math.sin(angle);
      this.led.position.set(x + keypad[0] * cos - keypad[1] * sin, z + keypad[2],
        -(y + keypad[0] * sin + keypad[1] * cos));
      this.placeFloor(this.bounce, bomb.position, floor);
      drawGlow(this.led, 14, C4_RED, 5.3 * pulse);
      drawGlow(this.bounce, 62, C4_RED, floor === null ? 0 : 0.21 * pulse);
      this.flash.visible = this.groundFlash.visible = false;
      this.setLight(this.led.position, C4_RED, 112, 2.2 * pulse);
    } else {
      // Defused devices use the off state, matching the existing locator-only body policy.
      return;
    }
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

  private placeFloor(mesh: Mesh, origin: Point3, floor: ReturnType<WorldSurfaceQuery['ground']> | undefined): void {
    const [x, y, z] = floor?.position ?? origin;
    const normal = floor?.normal;
    if (normal === undefined) this.floorNormal.set(0, 1, 0);
    else this.floorNormal.set(normal[0], normal[2], -normal[1]).normalize();
    mesh.position.set(x, z, -y).addScaledVector(this.floorNormal, DETONATION_OFFSET);
    mesh.quaternion.setFromUnitVectors(UP, this.floorNormal);
  }
}

const TRAIL_VERTEX = /* glsl */ `
  attribute vec4 trailStyle;
  attribute vec3 flightDirection;
  varying vec2 trailUv;
  varying vec2 lightAndOpacity;
  #include <clipping_planes_pars_vertex>
  void main() {
    trailUv = uv;
    lightAndOpacity = trailStyle.xy;
    vec4 mvPosition = modelViewMatrix * instanceMatrix * vec4(0.0, 0.0, 0.0, 1.0);
    vec2 direction = (modelViewMatrix * vec4(flightDirection, 0.0)).xy;
    float heading = dot(direction, direction) > 0.001 ? atan(direction.y, direction.x) : 0.0;
    float angle = heading + trailStyle.z;
    vec2 axis = vec2(cos(angle), sin(angle));
    vec2 offset = position.xy * vec2(trailStyle.w, instanceMatrix[0][0]);
    mvPosition.xy += axis * offset.x + vec2(-axis.y, axis.x) * offset.y;
    gl_Position = projectionMatrix * mvPosition;
    #include <clipping_planes_vertex>
  }
`;

const TRAIL_FRAGMENT = /* glsl */ `
  varying vec2 trailUv;
  varying vec2 lightAndOpacity;
  #include <clipping_planes_pars_fragment>
  void main() {
    #include <clipping_planes_fragment>
    vec2 p = trailUv * 2.0 - 1.0;
    float r2 = dot(p, p);
    float fade = (1.0 - smoothstep(0.20, 1.0, r2)) * exp(-3.3 * r2);
    #ifdef EMBER
      vec3 tint = mix(vec3(0.59, 0.57, 0.52), vec3(1.0, 0.25, 0.019), lightAndOpacity.x);
      tint += lightAndOpacity.x * exp(-18.0 * r2) * vec3(0.28, 0.55, 0.10);
      gl_FragColor = vec4(tint * lightAndOpacity.y * fade, 1.0);
    #else
      float rag = sin(p.x * 11.0 + p.y * 7.0) * sin(p.y * 13.0 - p.x * 3.0);
      vec3 tint = mix(vec3(0.105, 0.102, 0.096), vec3(0.068, 0.038, 0.022), lightAndOpacity.x);
      gl_FragColor = vec4(tint, lightAndOpacity.y * fade * (0.8 + 0.2 * rag));
    #endif
    #include <colorspace_fragment>
  }
`;

const FLIGHT_CAPACITY = 192;
const FIRE_TRAIL_SECONDS = 0.25;
const GLINT_TRAIL_SECONDS = 0.085;

class FlightBatch {
  private readonly style = new InstancedBufferAttribute(new Float32Array(FLIGHT_CAPACITY * 4), 4).setUsage(DynamicDrawUsage);
  private readonly direction = new InstancedBufferAttribute(new Float32Array(FLIGHT_CAPACITY * 3), 3).setUsage(DynamicDrawUsage);
  private readonly geometry = new PlaneGeometry(1, 1);
  private readonly matrix = new Matrix4();
  readonly mesh: InstancedMesh<PlaneGeometry, ShaderMaterial>;

  constructor(emissive: boolean, clippingPlanes: Plane[] | null) {
    this.geometry.setAttribute('trailStyle', this.style);
    this.geometry.setAttribute('flightDirection', this.direction);
    this.mesh = new InstancedMesh(this.geometry, new ShaderMaterial({
      defines: emissive ? { EMBER: 1 } : {}, vertexShader: TRAIL_VERTEX, fragmentShader: TRAIL_FRAGMENT,
      ...(emissive ? { blending: AdditiveBlending } : {}),
      clipping: clippingPlanes !== null, clippingPlanes, transparent: true, depthWrite: false, toneMapped: false,
    }), FLIGHT_CAPACITY);
    this.mesh.instanceMatrix.setUsage(DynamicDrawUsage);
    this.mesh.count = 0;
    this.mesh.visible = false;
    this.mesh.frustumCulled = false;
    this.mesh.renderOrder = emissive ? 27 : 26;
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

export interface DroppedWeaponPlacement {
  readonly id: string;
  readonly item: number;
  readonly paint: ReplayPlayerRecord['weapon_paint'];
  readonly weaponKey: string;
  /** Source world coordinates and yaw in degrees, as used by player props. */
  readonly position: Point3;
  readonly yaw: number;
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

/** Build round-local changes once. Tick queries reuse immutable placement lists. */
export class DroppedWeaponTracker {
  private readonly changes: { tick: number; placements: readonly DroppedWeaponPlacement[] }[] = [];

  constructor(
    frames: readonly ReplayFrameRecord[], deaths: readonly ReplayDeathEvent[],
    private readonly roundStartTick: number, private readonly roundEndTick: number, tickRate: number,
    surface?: Pick<WorldSurfaceQuery, 'ground'>,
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

function placeDrop(player: ReplayPlayerRecord, tick: number, tickRate: number, surface: Pick<WorldSurfaceQuery, 'ground'> | undefined): PendingDrop | null {
  const item = player.weapon_item;
  if (item === null || !DROP_ITEMS.has(item)) return null;
  const floor = surface?.ground(player.position, 96);
  if (floor === null || (floor === undefined && player.motion?.airborne === true)) return null;
  const [x, y, z] = floor?.position ?? player.position;
  const id = `drop:${tick}:${player.id}:${item}`;
  return { tick, releaseTick: deathGripReleaseTick(tick, tickRate), holder: player.id, entity: player.motion?.active_weapon_entity ?? null,
    placement: { id, item, paint: player.weapon_paint, weaponKey: playerWeaponKey(player)!,
      position: [x, y, z + DROP_FLOOR_OFFSET], yaw: seedOf(id) * 360 } };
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
