import {
  BoxGeometry, Group, type InstancedMesh, Matrix4, Mesh, PerspectiveCamera, Plane, Vector3,
  type DataTexture, type PlaneGeometry,
} from 'three';
import { type MeshBasicNodeMaterial, WGSLNodeBuilder, WebGPURenderer } from 'three/webgpu';
import { describe, expect, it, vi } from 'vitest';

import { decodeMapScene } from '../../data/mapSceneBinary';
import { nativeSpriteFixture } from '../../data/utilitySprites.fixture';
import { mockMapScene } from '../../dev/mockMapScene';
import type { ReplayBombRecord, ReplayDeathEvent, ReplayFrameRecord, ReplayMotion, ReplayPlayerRecord, ReplayProjectileRecord } from '../../shared/desktop/dto';
import { interpolateReplayFrame } from '../map/replayModel';
import { buildMapSurfaceQuery } from './mapSceneObjects';
import type { Point3 } from './sceneMath';
import {
  DroppedWeaponTracker, GrenadeFlightTrails, PlantedC4Visuals, WorldDynamicsRenderer,
  type GlowSpriteUniforms,
} from './worldDynamics';

type GlowNodeMaterial = MeshBasicNodeMaterial & { readonly glowUniforms: GlowSpriteUniforms };

function wgslRenderer(): WebGPURenderer {
  const gpu = new WebGPURenderer({ canvas: { width: 1, height: 1, style: {} } as unknown as HTMLCanvasElement });
  (gpu as unknown as { hasCompatibility(): boolean; hasFeature(): boolean }).hasCompatibility = () => true;
  (gpu as unknown as { hasCompatibility(): boolean; hasFeature(): boolean }).hasFeature = () => true;
  const backend = gpu.backend as unknown as { renderer: unknown; device: unknown };
  backend.renderer = gpu;
  backend.device = { limits: { maxStorageBufferBindingSize: 134_217_728, maxUniformBufferBindingSize: 65_536 } };
  return gpu;
}

const TICK_RATE = 64;
const PLANT = 200;
const BOMB: ReplayBombRecord = { position: [30, 40, 11], state: 'planted', carrier_id: null };

function c4Snapshot(visuals: PlantedC4Visuals) {
  const { position, color, radius, intensity } = visuals.pointLight;
  const sprites = visuals.root.visible ? visuals.root.children.filter((child) => child.visible).map((child) => {
    // oxlint-disable-next-line typescript/no-unsafe-class-instance-assignment -- PlantedC4Visuals root children are its sprite Meshes; Object3D is wider than the real child type
    const mesh = child as Mesh<PlaneGeometry, GlowNodeMaterial>;
    return {
      position: mesh.position.toArray(), rotation: mesh.quaternion.toArray(), scale: mesh.scale.toArray(),
      energy: mesh.material.glowUniforms.energy.value,
    };
  }) : [];
  return { sprites, light: { position: position.toArray(), color: color.toArray(), radius, intensity } };
}

describe('PlantedC4Visuals', () => {
  it.each([40, 55])('matches the native glow schedule for a %d-second timer while seeking or paused', (timer) => {
    const visuals = new PlantedC4Visuals();
    visuals.setNativeSprites(nativeSpriteFixture());
    const at = (age: number) => {
      visuals.update(BOMB, PLANT + TICK_RATE * age, TICK_RATE, PLANT, null, timer);
      return c4Snapshot(visuals);
    };
    expect(at(0.999).light.intensity).toBe(0);
    expect(at(1).light.intensity).toBeGreaterThan(0);
    const starts: number[] = [];
    // Reference recurrence from the client's next-glow timer.
    for (let age = 1; age < timer - 1; age += Math.max(0.15, 0.1 + 0.9 * (timer - age) / timer)) starts.push(age);
    expect(starts[1]! - starts[0]!).toBeCloseTo(0.1 + 0.9 * (timer - 1) / timer, 10);
    expect(starts.at(-1)! - starts.at(-2)!).toBeCloseTo(0.15, 10);
    const snapshots = starts.map((start) => {
      expect(at(start - 0.002).light.intensity).toBe(0);
      const pulse = at(start + 0.004);
      expect(pulse.light.intensity).toBeGreaterThan(0);
      expect(pulse.sprites[1]!.position).toEqual(pulse.light.position);
      expect(at(start + 0.004)).toEqual(pulse);
      return pulse;
    });
    expect(at(timer - 1).light.intensity).toBe(0);
    expect(at(timer).light.intensity).toBe(0);
    for (let i = starts.length - 1; i >= 0; i--) expect(at(starts[i]! + 0.004)).toEqual(snapshots[i]);
    visuals.dispose();
  });

  it('anchors LED and bounce, keeps the light synchronized, and replays detonation at the event tick', () => {
    const visuals = new PlantedC4Visuals();
    const sprites = nativeSpriteFixture();
    visuals.setNativeSprites(sprites);
    for (const [i, id] of [[0, 'c4Cookie'], [2, 'c4Led']] as const) {
      const mesh = visuals.root.children[i] as Mesh<PlaneGeometry, GlowNodeMaterial>;
      const texture = mesh.material.glowUniforms.assignedSprite as DataTexture;
      expect(texture.image.data).toBe(sprites.native.textures[id].mips[0]!.data);
    }
    const first = c4Snapshot(visuals);
    const floor = { position: [30, 40, 10] as const, normal: [0, 0, 1] as const };
    const detonation = PLANT + TICK_RATE * 39;
    const exploded = { ...BOMB, state: 'exploded' };
    visuals.update(BOMB, PLANT + TICK_RATE, TICK_RATE, PLANT, null, 40, 90, floor);
    const lit = c4Snapshot(visuals);
    expect(lit.sprites).toHaveLength(2);
    expect(lit.sprites[0]!.position).toEqual([30, 10.6, -40]);
    expect(lit.sprites[1]!.position).toEqual([31.75, 17.2, -43.5]);
    expect(lit.light.position).toEqual(lit.sprites[1]!.position);
    expect(lit.light.color[0]).toBe(1);
    expect(lit.light.intensity).toBeGreaterThan(0);

    visuals.update(BOMB, PLANT + 32, TICK_RATE, PLANT);
    expect(visuals.root.visible).toBe(false);
    expect(visuals.pointLight.intensity).toBe(0);
    visuals.update({ ...BOMB, state: 'defused' }, PLANT + 32, TICK_RATE, PLANT);
    expect(c4Snapshot(visuals)).toEqual(first);
    visuals.update(exploded, detonation - 0.25, TICK_RATE, PLANT, detonation);
    expect(c4Snapshot(visuals)).toEqual(first);
    visuals.update(exploded, detonation, TICK_RATE, PLANT, detonation);
    const peak = c4Snapshot(visuals);
    expect(peak.sprites).toHaveLength(2);
    expect(peak.sprites[1]!.energy).toBeGreaterThan(10);
    expect(peak.light.radius).toBeGreaterThan(lit.light.radius);
    visuals.update(exploded, detonation + 14, TICK_RATE, PLANT, detonation);
    const tail = c4Snapshot(visuals);
    expect(tail.sprites[0]!.scale[0]).toBeGreaterThan(peak.sprites[0]!.scale[0]);
    expect(tail.light.intensity).toBeLessThan(peak.light.intensity);
    visuals.update(exploded, detonation + 42, TICK_RATE, PLANT, detonation);
    expect(c4Snapshot(visuals)).toEqual(first);
    visuals.update(exploded, detonation + 14, TICK_RATE, PLANT, detonation);
    expect(c4Snapshot(visuals)).toEqual(tail);
    visuals.update(BOMB, PLANT + TICK_RATE, TICK_RATE, PLANT, null, 40, 90, floor);
    expect(c4Snapshot(visuals)).toEqual(lit);
    visuals.update(BOMB, PLANT - 0.1, TICK_RATE, PLANT);
    expect(c4Snapshot(visuals)).toEqual(first);
    visuals.dispose();
  });

  it('compiles all C4 glow NodeMaterials cleanly to WGSL', () => {
    const visuals = new PlantedC4Visuals([new Plane(new Vector3(0, -1, 0), 256)]);
    const gpu = wgslRenderer();
    for (const child of visuals.root.children) {
      const builder = new WGSLNodeBuilder(child, gpu) as unknown as {
        camera: PerspectiveCamera;
        build(): void;
        fragmentShader: string;
      };
      builder.camera = new PerspectiveCamera();
      builder.build();
      expect(builder.fragmentShader).toContain('discard');
    }
    visuals.dispose();
  });
});

function flight(kind: string, position: ReplayProjectileRecord['position'], options: Partial<ReplayProjectileRecord> = {}): ReplayProjectileRecord {
  return { id: `projectile:${kind}:1`, kind, position, owner_id: 'player', phase: 'flying', start_tick: 100, end_tick: 132,
    active: true, radius: null, masks_vision: false, flames: [], ...options };
}

function frame(tick: number, players: ReplayPlayerRecord[] = [], projectiles: ReplayProjectileRecord[] = []): ReplayFrameRecord {
  return { tick, players, projectiles, bomb: null };
}

function trailMeshes(trails: GrenadeFlightTrails): InstancedMesh[] {
  // oxlint-disable-next-line typescript/no-unsafe-class-instance-assignment -- GrenadeFlightTrails root holds only InstancedMesh trail batches; Object3D[] is wider than the real children
  return trails.root.children as InstancedMesh[];
}

function trailSnapshot(trails: GrenadeFlightTrails) {
  return trailMeshes(trails).map((mesh) => ({
    visible: mesh.visible,
    matrices: Array.from(mesh.instanceMatrix.array.slice(0, mesh.count * 16)),
    style: Array.from(mesh.geometry.getAttribute('trailStyle').array.slice(0, mesh.count * 4)),
    directions: Array.from(mesh.geometry.getAttribute('flightDirection').array.slice(0, mesh.count * 3)),
  }));
}

describe('GrenadeFlightTrails', () => {
  it.each(['molotov', 'incendiary'])('places %s embers along the 250 ms bounce arc and rebuilds it exactly on reverse seek', (kind) => {
    const trails = new GrenadeFlightTrails();
    const frames = [
      frame(100, [], [flight(kind, [0, 0, 45])]), frame(108, [], [flight(kind, [18, 2, 18])]),
      frame(116, [], [flight(kind, [33, 6, 6])]), frame(124, [], [flight(kind, [50, 10, 29])]),
      frame(132, [], [flight(kind, [72, 16, 38])]), frame(133, [], [flight(kind, [76, 16, 38], { phase: 'effect' })]),
    ];
    const draw = (tick: number) => trails.update(interpolateReplayFrame(frames, tick, TICK_RATE)!.projectiles, frames, tick, TICK_RATE);
    draw(130.25);
    const snapshot = trailSnapshot(trails);
    const [wisps, embers] = trailMeshes(trails);
    expect(wisps!.count).toBeGreaterThan(0);
    expect(embers!.count).toBeGreaterThanOrEqual(11);
    expect(embers!.count).toBeLessThanOrEqual(12);
    const matrix = new Matrix4();
    embers!.getMatrixAt(0, matrix);
    expect(matrix.elements[12]).toBeGreaterThan(60);
    let lowest = Infinity;
    let earliestX = Infinity;
    for (let i = 0; i < embers!.count; i += 1) {
      embers!.getMatrixAt(i, matrix);
      lowest = Math.min(lowest, matrix.elements[13]);
      earliestX = Math.min(earliestX, matrix.elements[12]);
    }
    expect(lowest).toBeLessThan(12);
    expect(earliestX).toBeGreaterThan(24);
    expect(snapshot[1]!.style[0]).toBe(1);
    draw(133);
    expect(trailMeshes(trails).every((mesh) => mesh.count === 0 && !mesh.visible)).toBe(true);
    draw(101);
    draw(130.25);
    expect(trailSnapshot(trails)).toEqual(snapshot);
    draw(130.25);
    expect(trailSnapshot(trails)).toEqual(snapshot);
    trails.dispose();
  });

  it('limits ordinary grenades to weak neutral motion glints and skips dead, slow, unsupported and discontinuous flights', () => {
    const trails = new GrenadeFlightTrails();
    const eligible = ['he', 'smoke', 'flash'];
    const frames = [
      frame(108, [], [...eligible.map((kind) => flight(kind, [0, 0, 10])), flight('decoy', [0, 30, 10])]),
      frame(116, [], [...eligible.map((kind) => flight(kind, [80, 0, 10])), flight('decoy', [80, 30, 10])]),
    ];
    trails.update(frames[1]!.projectiles, frames, 116, TICK_RATE);
    const snapshot = trailSnapshot(trails);
    expect(snapshot[0]!.style.length).toBeGreaterThan(0);
    expect(snapshot[1]!.style.length).toBe(3 * 3 * 4);
    for (let i = 0; i < snapshot[1]!.style.length; i += 4) {
      expect(snapshot[1]!.style[i]).toBe(0);
      expect(snapshot[1]!.style[i + 1]).toBeLessThan(0.15);
    }

    for (const projectile of [flight('flash', [1, 0, 10]), flight('molotov', [80, 0, 10]),
      flight('he', [80, 0, 10], { active: false }), flight('decoy', [80, 30, 10])]) {
      trails.update([projectile], [frames[0]!, frame(116, [], [projectile])], 116, TICK_RATE);
      expect(trailMeshes(trails).every((mesh) => mesh.count === 0)).toBe(true);
    }
    const delayed = flight('he', [400, 0, 10], { end_tick: 170 });
    trails.update([delayed], [frames[0]!, frame(160, [], [delayed])], 160, TICK_RATE);
    expect(trailMeshes(trails).every((mesh) => mesh.count === 0)).toBe(true);
    trails.dispose();
  });

  it('disposes each instance buffer, geometry and material and detaches the group', () => {
    const trails = new GrenadeFlightTrails([new Plane(new Vector3(0, -1, 0), 256)]);
    const gpu = wgslRenderer();
    for (const mesh of trailMeshes(trails)) {
      const builder = new WGSLNodeBuilder(mesh, gpu) as unknown as {
        camera: PerspectiveCamera;
        build(): void;
        vertexShader: string;
        fragmentShader: string;
      };
      builder.camera = new PerspectiveCamera();
      builder.build();
      expect(builder.vertexShader).toContain('instanceIndex');
      expect(builder.fragmentShader).toContain('discard');
    }
    const parent = new Group().add(trails.root);
    const dispose = vi.fn();
    for (const mesh of trailMeshes(trails)) {
      mesh.addEventListener('dispose', dispose);
      mesh.geometry.addEventListener('dispose', dispose);
      (mesh.material as MeshBasicNodeMaterial).addEventListener('dispose', dispose);
    }
    trails.dispose();
    expect(parent.children).toHaveLength(0);
    expect(dispose).toHaveBeenCalledTimes(6);
  });
});

const PAINT = { kit: 180, seed: 33, wear: 0.24 };

function player(id: string, item: number | null, change: Partial<ReplayPlayerRecord> = {}): ReplayPlayerRecord {
  return { id, name: id, team: 'T', side: 'T', position: [10, 20, 12], yaw: 0, pitch: 0, health: 100, armor: 100,
    alive: true, weapon: '', input: null, character: null, duck: 0, weapon_item: item, weapon_paint: null, ...change };
}

function death(victim_player_id: string, tick: number, weapon_item = 9): ReplayDeathEvent {
  return { tick, victim_player_id, attacker_player_id: 'shooter', weapon_item, hitgroup: 2, headshot: false,
    penetrated: 0, noscope: false, throughsmoke: false };
}

function motion(entity: number, pawn: number): ReplayMotion {
  return { active_weapon_entity: entity, pawn_entity: pawn, airborne: false, planting: false, defusing: false, flash_remaining: 0,
    scoped: false, zoom_level: 0, fov_override: null, on_ladder: false, silencer_on: null, needs_bolt_action: false,
    pin_pulled: false, throw_strength: null, active_weapon_ammo: null, aim_punch_pitch: 0, aim_punch_yaw: 0, view_punch: null,
    flash_max_alpha: 0, flash_onset_tick: null, eye_offset_z: null, left_handed: null, viewmodel_fov: null };
}

describe('WorldDynamicsRenderer', () => {
  const rise = 0.4;
  const slopeHeight = (x: number) => 4 + rise * x;
  const normal = new Vector3(-rise, 1, 0).normalize();
  const map = decodeMapScene(mockMapScene());
  function queryFor(vertices: number[], origin: Point3, step: Point3) {
    return buildMapSurfaceQuery({ origin, step, materials: [{ ...map.materials[0]!, alpha: 'opaque', water: null }],
      batches: [{ ...map.batches[0]!, material: 0, overlay: false, positions: new Uint16Array(vertices), sections: [],
        indices: Uint16Array.from({ length: vertices.length / 3 }, (_, i) => i) }],
    });
  }
  const ramp = queryFor([0, 0, 0, 100, 0, 100, 0, 100, 0, 100, 0, 100, 100, 100, 100, 0, 100, 0], [-10, 0, 0], [1, 1, rise]);
  const stairs = queryFor([
    0, 0, 8, 33, 0, 8, 0, 100, 8, 33, 0, 8, 33, 100, 8, 0, 100, 8,
    33, 0, 12, 100, 0, 12, 33, 100, 12, 100, 0, 12, 100, 100, 12, 33, 100, 12,
    33, 0, 8, 33, 100, 8, 33, 0, 12, 33, 100, 8, 33, 100, 12, 33, 0, 12,
  ], [0, 0, 0], [1, 1, 1]);

  function box(width: number, height: number, length: number, baseAnchored: boolean) {
    const geometry = new BoxGeometry(width, height, length);
    if (baseAnchored) geometry.translate(0, height / 2, 0);
    return new Mesh(geometry);
  }

  it('seats a dropped rifle flush with a ramp at the exact death-grip release tick', () => {
    const renderer = new WorldDynamicsRenderer();
    const sampleGround = vi.fn(ramp.sampleGround);
    renderer.setSurfaceQuery({ ...ramp, sampleGround });
    const victim = player('victim', 16, { motion: motion(1234, 1) });
    const tracker = renderer.trackDrops([frame(115, [victim])], [death('victim', 116)], 100, 180, TICK_RATE);
    const release = 116 + 0.04 * TICK_RATE;
    expect(tracker.atTick(release - 0.0001)).toEqual([]);
    const [drop] = tracker.atTick(release);
    expect(sampleGround).toHaveBeenCalledWith(...victim.position, release);
    const rifle = box(30, 2, 5, true);
    renderer.placeDroppedWeapon(rifle, drop!);
    expect(new Vector3(0, 1, 0).applyQuaternion(rifle.quaternion).distanceTo(normal)).toBeLessThan(1e-9);
    for (const x of [-15, 15]) for (const z of [-2.5, 2.5]) {
      const world = new Vector3(x, 0, z).applyQuaternion(rifle.quaternion).add(rifle.position);
      expect(world.y).toBeCloseTo(slopeHeight(world.x), 8);
    }
    expect(tracker.atTick(release - 0.0001)).toEqual([]);
    expect(tracker.atTick(release)[0]).toBe(drop);
    rifle.geometry.dispose();
    renderer.dispose();
  });

  it('seats a centered C4 fallback on a higher tread beneath its footprint and keeps point light attached to the keypad', () => {
    const renderer = new WorldDynamicsRenderer();
    const bomb = box(16, 6, 11, false);
    renderer.setSurfaceQuery(stairs);
    renderer.updateBomb(bomb, BOMB, PLANT + TICK_RATE, TICK_RATE, PLANT);
    expect(bomb.position.toArray()).toEqual([30, 15, -40]);
    expect(renderer.c4.pointLight.position.toArray()).toEqual([33.5, 18.2, -38.25]);
    renderer.setSurfaceQuery(ramp);
    const onRamp: ReplayBombRecord = { ...BOMB, position: [30, 40, 17] };
    renderer.updateBomb(bomb, onRamp, PLANT + TICK_RATE, TICK_RATE, PLANT);
    expect(new Vector3(0, 1, 0).applyQuaternion(bomb.quaternion).distanceTo(normal)).toBeLessThan(1e-9);
    const floor = new Vector3(0, -3, 0).applyQuaternion(bomb.quaternion).add(bomb.position);
    expect(floor.y).toBeCloseTo(slopeHeight(floor.x), 8);
    const led = new Vector3(3.5, 6.2 - 3, 1.75).applyQuaternion(bomb.quaternion).add(bomb.position);
    expect(renderer.c4.pointLight.position.distanceTo(led)).toBeLessThan(1e-9);
    bomb.geometry.dispose();
    renderer.dispose();
  });
});

describe('DroppedWeaponTracker', () => {
  it('releases the victim’s M4A4 at 40 ms, resolves a matching pickup and restores it on rewind', () => {
    const victim = player('victim', 16, { weapon_paint: PAINT, motion: motion(1234, 1) });
    const picker = player('shooter', 9, { motion: motion(9876, 2) });
    const ground = vi.fn(() => ({ position: [10, 20, 8] as const, normal: [0, 0, 1] as const }));
    const frames = [frame(110, [victim, picker]),
      frame(116, [player('victim', null, { alive: false, position: [120, 0, 48] }), picker]),
      frame(124, [player('shooter', 16, { weapon_paint: PAINT, motion: motion(1235, 2) })]),
      frame(132, [player('shooter', 16, { weapon_paint: PAINT, motion: motion(1234, 2) })])];
    const deaths = [death('victim', 116), death('victim', 116)];
    const tracker = new DroppedWeaponTracker(frames, deaths, 100, 180, TICK_RATE, { ground });
    expect(tracker.atTick(115.99)).toEqual([]);
    expect(tracker.atTick(116)).toEqual([]);
    expect(tracker.atTick(116.8)).toEqual([]);
    expect(tracker.atTick(116 + 0.039999 * TICK_RATE)).toEqual([]);
    const release = 116 + 0.04 * TICK_RATE;
    const dropped = tracker.atTick(release);
    expect(dropped).toHaveLength(1);
    expect(dropped[0]).toMatchObject({ id: 'drop:116:victim:16', item: 16, paint: PAINT, position: [10, 20, 9.25] });
    expect(dropped[0]!.yaw).toBeGreaterThanOrEqual(0);
    expect(dropped[0]!.yaw).toBeLessThan(360);
    expect(ground).toHaveBeenCalledOnce();
    expect(ground).toHaveBeenCalledWith(victim.position, 96);
    expect(tracker.atTick(124)).toBe(dropped);
    expect(tracker.atTick(132)).toEqual([]);
    expect(tracker.atTick(126.5)).toBe(dropped);
    expect(tracker.atTick(127, 120)).toEqual([]);
    expect(tracker.atTick(181)).toEqual([]);
    const rebuilt = new DroppedWeaponTracker(frames, deaths, 100, 180, TICK_RATE, { ground });
    expect(tracker.atTick(116.8)).toEqual([]);
    expect(rebuilt.atTick(release)).toEqual(dropped);
  });

  it('does not show a drop picked up before the death grip releases', () => {
    const frames = [frame(115, [player('victim', 16, { motion: motion(1234, 1) }), player('other', 7, { motion: motion(12, 2) })]),
      frame(117, [player('other', 16, { motion: motion(1234, 2) })])];
    const tracker = new DroppedWeaponTracker(frames, [death('victim', 116)], 100, 180, TICK_RATE);
    expect(tracker.atTick(117)).toEqual([]);
    expect(tracker.atTick(119)).toEqual([]);
  });

  it('uses near new inventory ownership as fallback while ignoring stowed equips, distant gains, grenades and stale or airborne deaths', () => {
    const inventory = (...items: number[]) => ({ weapons: items.map((item, i) => ({ item, active: i === 0, attributes: [], name: null })),
      glove: null, mesh_group_mask: null });
    const frames = [frame(100, [player('victim', 4), player('grenade', 44), player('old', 7),
      player('air', 7, { motion: { ...motion(2, 10), airborne: true } }),
      player('swap', 7, { inventory: inventory(7, 4) }), player('far', 7, { inventory: inventory(7) }), player('near', 7, { inventory: inventory(7) })]),
    frame(108, [player('swap', 4, { inventory: inventory(4, 7) }), player('far', 4, { position: [200, 20, 12], inventory: inventory(4, 7) }),
      player('near', 7, { inventory: inventory(7) })]),
    frame(116, [player('near', 4, { inventory: inventory(4, 7) })])];
    const deaths = [death('victim', 104), death('grenade', 104), death('air', 104), death('old', 170)];
    const tracker = new DroppedWeaponTracker(frames, deaths, 100, 199, TICK_RATE);
    expect(tracker.atTick(108).map((drop) => drop.item)).toEqual([4]);
    expect(tracker.atTick(116)).toEqual([]);
    expect(tracker.atTick(180)).toEqual([]);
    expect(new DroppedWeaponTracker(frames, deaths, 110, 199, TICK_RATE).atTick(180)).toEqual([]);
  });
});
