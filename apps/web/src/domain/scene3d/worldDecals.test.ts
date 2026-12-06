import {
  CustomBlending, DstColorFactor, Group, type InstancedMesh, Matrix4, PerspectiveCamera, Plane, Vector3,
  type BufferGeometry, type CompressedTexture, type Mesh,
} from 'three';
import { type NodeMaterial, WGSLNodeBuilder, WebGPURenderer } from 'three/webgpu';
import { describe, expect, it, vi } from 'vitest';

import { nativeSpriteFixture } from '../../data/utilitySprites.fixture';
import type { ReplayBulletTrace, ReplayDeathEvent, ReplayFrameRecord, ReplayHurtEvent, ReplayPlayerRecord, ReplayProjectileRecord } from '../../shared/desktop/dto';
import type { Point3 } from './sceneMath';
import { MapDecalSurface, WorldDecalRenderer, type WorldSurfaceQuery } from './worldDecals';

const TICK_RATE = 64;
const START = 100;
const END = 5_000;

function frame(tick: number, players: ReplayPlayerRecord[] = [], projectiles: ReplayProjectileRecord[] = []): ReplayFrameRecord {
  return { tick, players, projectiles, bomb: null };
}

function player(id: string, position: ReplayPlayerRecord['position']): ReplayPlayerRecord {
  return { id, name: id, position, yaw: 0, pitch: 0, team: 'T', side: 'T', health: 100, armor: 0, alive: true,
    input: null, character: null, duck: 0, weapon: '', weapon_item: null, weapon_paint: null };
}

function inferno(kind: string, flames: ReplayProjectileRecord['flames'], extra: Partial<ReplayProjectileRecord> = {}): ReplayProjectileRecord {
  return { kind, flames, id: `inferno:${kind}:1`, phase: 'effect', position: [0, 0, 5], active: true,
    owner_id: 'thrower', masks_vision: false, radius: 150, start_tick: 120, end_tick: 200, ...extra };
}

function hurt(tick: number, positionId = 'victim'): ReplayHurtEvent {
  return { tick, victim_player_id: positionId, attacker_player_id: 'attacker', damage: 25, hitgroup: 2,
    headshot: false, armor_damage: 0 };
}

function death(tick: number, ragdoll?: ReplayDeathEvent['ragdoll']): ReplayDeathEvent {
  return { tick, victim_player_id: 'victim', attacker_player_id: 'attacker', weapon_item: 7, hitgroup: 1,
    headshot: true, throughsmoke: false, penetrated: 0, noscope: false, ...(ragdoll === undefined ? {} : { ragdoll }) };
}

function ragdoll(impact_position: Point3, attacker_position: Point3): NonNullable<ReplayDeathEvent['ragdoll']> {
  return { impact_position: [...impact_position], attacker_position: [...attacker_position],
    victim_position: [impact_position[0], impact_position[1], 0], ragdoll_origin: null, ragdoll_velocity: null,
    ragdoll_force: null, force_is_direction: false, force_bone: null, death_yaw: null, death_pose: null, death_frame: null };
}

type Replay = Parameters<WorldDecalRenderer['setRound']>[0];

function replay(data: Partial<Replay> = {}): Replay {
  return { tickRate: TICK_RATE, frames: [], heDetonations: [], bulletTraces: [], hurtEvents: [], deathEvents: [], ...data };
}

type DecalMesh = InstancedMesh<InstancedMesh['geometry'], NodeMaterial>;

function batches(renderer: WorldDecalRenderer): DecalMesh[] {
  // oxlint-disable-next-line typescript/no-unsafe-class-instance-assignment -- WorldDecalRenderer adds its three decal batches as InstancedMesh children first; Object3D[] is wider than the real children
  return renderer.root.children.slice(0, 3) as DecalMesh[];
}

function bloodMesh(renderer: WorldDecalRenderer): Mesh<BufferGeometry, NodeMaterial> {
  return renderer.root.children[3] as Mesh<BufferGeometry, NodeMaterial>;
}

function bloodSnapshot(renderer: WorldDecalRenderer) {
  const { geometry } = bloodMesh(renderer);
  const count = geometry.drawRange.count;
  return {
    positions: [...geometry.getAttribute('position').array.subarray(0, count * 3)],
    uv: [...geometry.getAttribute('uv').array.subarray(0, count * 2)],
    style: [...geometry.getAttribute('decalStyle').array.subarray(0, count * 2)],
  };
}

function bloodVertices(renderer: WorldDecalRenderer) {
  const { geometry } = bloodMesh(renderer);
  const positions = geometry.getAttribute('position');
  return Array.from({ length: geometry.drawRange.count }, (_, i) =>
    new Vector3(positions.getX(i), -positions.getZ(i), positions.getY(i)));
}

function instance(mesh: DecalMesh, index = 0) {
  const matrix = new Matrix4();
  mesh.getMatrixAt(index, matrix);
  const style = mesh.geometry.getAttribute('decalStyle');
  return { position: new Vector3().setFromMatrixPosition(matrix), normal: new Vector3().setFromMatrixColumn(matrix, 2),
    tangent: new Vector3().setFromMatrixColumn(matrix, 0), opacity: style.getX(index), tile: style.getY(index) };
}

function snapshot(renderer: WorldDecalRenderer) {
  return batches(renderer).map((mesh) => ({ visible: mesh.visible,
    matrix: [...mesh.instanceMatrix.array.subarray(0, mesh.count * 16)],
    style: [...mesh.geometry.getAttribute('decalStyle').array.subarray(0, mesh.count * 2)] }));
}

const floor: WorldSurfaceQuery['ground'] = ([x, y, z], maxDrop) => z <= maxDrop ? { position: [x, y, 0], normal: [0, 0, 1] } : null;
const FLOOR_SURFACE = { ground: floor, trace: () => null, visitTriangles: () => {} };

const floorQuad = (z: number): Point3[] => [[0, 0, z], [128, 0, z], [128, 128, z], [0, 128, z]];
const wallQuad = (x: number): Point3[] => [[x, 128, 0], [x, 0, 0], [x, 0, 128], [x, 128, 128]];

type ReceiverMap = ConstructorParameters<typeof MapDecalSurface>[0];

function mapWith(quads?: Point3[][]): ReceiverMap {
  const opaque = { alpha: 'opaque', water: null, twoSided: false } as const;
  const quad = (points: Point3[], options: Partial<ReceiverMap['batches'][number]> = {}) => {
    const axes = [0, 1, 2] as const;
    const min: Point3 = axes.map((axis) => Math.min(...points.map((p) => p[axis]))) as unknown as Point3;
    const max: Point3 = axes.map((axis) => Math.max(...points.map((p) => p[axis]))) as unknown as Point3;
    return { material: 0, overlay: false, positions: Uint16Array.from(points.flat()),
      indices: Uint16Array.of(0, 1, 2, 0, 2, 3), sections: [{ min, max, indexCount: 6 }], ...options };
  };
  if (quads !== undefined) return { origin: [0, 0, 0], step: [1, 1, 1], materials: [opaque],
    batches: quads.map((points) => quad(points)) };
  return { origin: [100, -100, 20], step: [2, 1, 0.5], materials: [opaque, { ...opaque, alpha: 'blend' }],
    batches: [quad(floorQuad(0), { sections: [] }), quad(floorQuad(4), { overlay: true }), quad(floorQuad(8), { material: 1 }),
      quad(floorQuad(16).toReversed()), quad(floorQuad(96)), quad(wallQuad(64))] };
}

describe('MapDecalSurface', () => {
  it('queries a quantized floor or wall and ignores overlays, blend surfaces and backfaces', () => {
    const surface = new MapDecalSurface(mapWith());
    expect(surface.ground([150, -50, 30], 12)).toEqual({ position: [150, -50, 20], normal: [0, 0, 1] });
    expect(surface.ground([150, -50, 30], 9)).toBeNull();
    expect(surface.ground([150, -50, 67], 12)).toEqual({ position: [150, -50, 68], normal: [0, 0, 1] });
    expect(surface.ground([95, -50, 24], 20)).toBeNull();
    expect(surface.trace([222, -50, 30], [228, -50, 30])).toEqual({ position: [228, -50, 30], normal: [-1, 0, 0] });
    expect(surface.trace([240, -50, 30], [220, -50, 30])).toBeNull();
    expect(surface.trace([222, -50, 30], [227, -50, 30])).toBeNull();
  });
});

describe('WorldDecalRenderer', () => {
  it('scorches grounded HE only, fixes it to the receiver, and clears it with the round', () => {
    const renderer = new WorldDecalRenderer();
    const data = replay({ heDetonations: [
      { tick: 99, entity_id: 1, position: [150, -50, 20] },
      { tick: 120, entity_id: 2, position: [150, -50, 56] },
      { tick: 120, entity_id: 2, position: [150, -50, 56] },
      { tick: 130, entity_id: 3, position: [150, -42, 57] },
      { tick: 140, entity_id: 4, position: [92, -50, 23] },
    ] });
    const surface = new MapDecalSurface(mapWith());
    renderer.setRound(data, START, END, surface);
    const [scorch] = batches(renderer);
    renderer.update(119.9, START);
    expect(scorch!.count).toBe(0);
    renderer.update(120, START);
    const original = snapshot(renderer);
    expect(scorch!.count).toBe(1);
    expect(instance(scorch!).position.toArray()).toEqual([150, expect.closeTo(20.14, 4), 50]);
    expect(instance(scorch!).normal.toArray()).toEqual([0, 1, -0]);
    expect(scorch!.material.depthWrite).toBe(false);
    expect(scorch!.material.polygonOffsetFactor).toBeLessThan(0);
    renderer.update(END, START);
    expect(snapshot(renderer)).toEqual(original);
    renderer.update(END + 1, START);
    expect(renderer.root.visible).toBe(false);
    renderer.update(130, START + 25);
    expect(renderer.root.visible).toBe(false);
    renderer.update(120, START);
    expect(snapshot(renderer)).toEqual(original);
    renderer.setRound(data, 121, END, surface);
    renderer.update(140, 121);
    expect(scorch!.count).toBe(0);
    renderer.dispose();
  });

  it.each(['molotov', 'incendiary'])('retains observed %s patches as flames spread, then fades them 34 seconds after extinction', (kind) => {
    const renderer = new WorldDecalRenderer();
    renderer.setRound(replay({ frames: [
      frame(112, [], [inferno('inferno', [], { start_tick: 110 })]),
      frame(120, [], [inferno(kind, [[4, 4, 8], [4.2, 4.1, 8], [85, 4, 90]])]),
      frame(126, [], [inferno(kind, [[4, 4, 8], [40, 19, 9]])]),
      frame(140, [], [inferno(kind, [[80, 20, 5]], { active: false })]),
      frame(200, [], [inferno(kind, [[40, 19, 9]])]),
      frame(210),
    ] }), START, END, FLOOR_SURFACE);
    const burn = batches(renderer)[1]!;
    renderer.update(119.9, START);
    expect(burn.count).toBe(0);
    renderer.update(120, START);
    expect(burn.count).toBe(1);
    const initial = instance(burn);
    renderer.update(126, START);
    expect(burn.count).toBe(2);
    const full = snapshot(renderer);
    renderer.update(201, START);
    expect(snapshot(renderer)).toEqual(full);
    renderer.update(201 + 17 * TICK_RATE, START);
    expect(burn.count).toBe(2);
    expect(instance(burn).opacity).toBeCloseTo(initial.opacity * 0.5);
    renderer.update(201 + 34 * TICK_RATE, START);
    expect(burn.count).toBe(0);
    renderer.update(126, START);
    expect(snapshot(renderer)).toEqual(full);
    renderer.update(120, START);
    expect(burn.count).toBe(1);
    expect(instance(burn)).toEqual(initial);
    renderer.dispose();
  });

  it('uses a matched bullet receiver, preserves its normal and material, and deduplicates like endpoints at a tick', () => {
    const renderer = new WorldDecalRenderer();
    const ground = new MapDecalSurface(mapWith());
    const surface: Parameters<WorldDecalRenderer['setRound']>[3] = {
      ground: ground.ground.bind(ground), visitTriangles: ground.visitTriangles.bind(ground), trace: (from, to) => {
      const hit = ground.trace(from, to);
      return hit === null ? null : { ...hit, material: hit.position[1] < -50 ? 'wood' : 'metal' };
    } };
    renderer.setRound(replay({ bulletTraces: [
      { tick: 130, start: [140, -60, 30], end: [227, -60, 30] },
      { tick: 130, start: [180, -60, 30], end: [228, -60, 30] },
      { tick: 130, start: [140, -45, 30], end: [228, -45, 30] },
      { tick: 131, start: [140, -46, 30], end: [200, -46, 30] },
      { tick: 132, start: [140, -47, 30], end: [140, -47, 30] },
      { tick: 133, start: [155, -60, 34], end: [228, -60, 30] },
    ] }), START, END, surface);
    renderer.update(132, START);
    const bullet = batches(renderer)[2]!;
    expect(bullet.count).toBe(2);
    const wood = instance(bullet);
    const metal = instance(bullet, 1);
    expect(wood.position.toArray()).toEqual([expect.closeTo(227.86, 4), 30, 60]);
    expect(wood.normal.toArray()).toEqual([-1, 0, -0]);
    expect(wood.tile).not.toBe(metal.tile);
    expect(wood.tangent.length()).toBeGreaterThan(metal.tangent.length());
    renderer.update(133, START);
    expect(bullet.count).toBe(2);
    expect(instance(bullet, 1)).toEqual(wood);
    renderer.update(132, START);
    expect(instance(bullet)).toEqual(wood);
    renderer.dispose();
  });

  it('retains the newest 256 bullet impacts and restores previously capped impacts on rewind', () => {
    const renderer = new WorldDecalRenderer();
    const numEvents = 300;
    const ticks = Array.from({ length: numEvents }, (_, i) => 150 + 2 * i);
    const traces: ReplayBulletTrace[] = ticks.map((tick, i) => ({ tick, start: [0, i, 15], end: [50, i, 15] }));
    const surface: Parameters<WorldDecalRenderer['setRound']>[3] = {
      ...FLOOR_SURFACE,
      trace: (from, to) => to[2] === 15 ? { position: [50, to[1], 15], normal: from[0] < 50 ? [-1, 0, 0] : [1, 0, 0] } : null,
    };
    renderer.setRound(replay({ bulletTraces: traces }), START, END, surface);
    const bullet = batches(renderer)[2]!;
    renderer.update(ticks[135]!, START);
    const earlier = snapshot(renderer);
    expect(bullet.count).toBe(136);
    renderer.update(ticks[299]!, START);
    const later = snapshot(renderer);
    expect(bullet.count).toBe(256);
    expect(instance(bullet).position.z).toBe(-44);
    expect(instance(bullet, 255).position.z).toBe(-299);
    const matrix = bullet.instanceMatrix.array;
    renderer.update(ticks[135]!, START);
    expect(snapshot(renderer)).toEqual(earlier);
    renderer.update(ticks[299]!, START);
    expect(snapshot(renderer)).toEqual(later);
    expect(bullet.instanceMatrix.array).toBe(matrix);
    const version = bullet.instanceMatrix.version;
    renderer.update(ticks[299]!, START);
    expect(bullet.instanceMatrix.version).toBe(version);
    renderer.dispose();
  });

  it.each([40, 100, 140])('projects the exact ragdoll vector %s units past the impact in 3D', (distance) => {
    const renderer = new WorldDecalRenderer();
    const x = 60 + distance;
    const surface = new MapDecalSurface(mapWith([wallQuad(x)]));
    const trace = vi.spyOn(surface, 'trace');
    const evidence = ragdoll([60, 48, 46], [0, 36, 28]);
    renderer.setRound(replay({ deathEvents: [death(120, evidence)] }), START, END, surface);
    renderer.update(120, START);
    const [from, to] = trace.mock.calls[0]!;
    expect(from).toEqual(evidence.impact_position);
    expect(new Vector3(...to).distanceTo(new Vector3(...from))).toBeCloseTo(168);
    const contact = trace.mock.results[0]!.value;
    expect(contact.position).toEqual([expect.closeTo(x), expect.closeTo(48 + distance * 0.2),
      expect.closeTo(46 + distance * 0.3)]);
    const vertices = bloodVertices(renderer);
    expect(vertices.length).toBeGreaterThan(6);
    expect(vertices.every((v) => Math.abs(v.x - (x - 0.14)) < 0.001)).toBe(true);
    renderer.dispose();
  });

  it('associates a nonlethal hit with the attacker trace and uses its height and 3D direction', () => {
    const renderer = new WorldDecalRenderer();
    const surface = new MapDecalSurface(mapWith([wallQuad(120)]));
    const frames = [frame(120, [player('attacker', [0, 50, 0]), player('victim', [50, 50, 0])])];
    const bulletTraces: ReplayBulletTrace[] = [
      { tick: 120, start: [0, 90, 64], end: [50, 50, 50] },
      { tick: 120, start: [0, 50, 64], end: [50, 50, 56] },
    ];
    const trace = vi.spyOn(surface, 'trace');
    renderer.setRound(replay({ frames, hurtEvents: [hurt(120)], bulletTraces }), START, END, surface);
    renderer.update(120, START);
    const [from, to] = trace.mock.calls.at(-1)!;
    expect(from).toEqual([expect.closeTo(46.05), 50, expect.closeTo(64 - from[0] * 8 / 50)]);
    expect((to[2] - from[2]) / (to[0] - from[0])).toBeCloseTo(-8 / 50);
    expect(bloodMesh(renderer).visible).toBe(true);
    renderer.dispose();
  });

  it('uses the attacker eye and crouched victim hitgroup for a hard hit without a trace', () => {
    const renderer = new WorldDecalRenderer();
    const surface = new MapDecalSurface(mapWith([wallQuad(90)]));
    const trace = vi.spyOn(surface, 'trace');
    const victim = { ...player('victim', [50, 50, 0]), duck: 1 };
    const attacker = { ...player('attacker', [0, 50, 0]), duck: 0.5 };
    const frames = [frame(120, [attacker, victim])];
    renderer.setRound(replay({ frames, hurtEvents: [{ ...hurt(120), damage: 45, hitgroup: 3 }] }), START, END, surface);
    expect(trace).toHaveBeenCalledTimes(2);
    const [from, to] = trace.mock.calls[0]!;
    expect(from).toEqual([50, 50, 28]);
    expect((to[2] - from[2]) / (to[0] - from[0])).toBeCloseTo((28 - 55) / 50);
    renderer.update(120, START);
    expect(bloodMesh(renderer).visible).toBe(true);
    renderer.dispose();
  });

  it('clips across receiver triangles while leaving the doorway and recessed wall free of floating geometry', () => {
    const renderer = new WorldDecalRenderer();
    const strip = (x: number, low: number, high: number): Point3[] => [[x, high, 0], [x, low, 0], [x, low, 128], [x, high, 128]];
    const surface = new MapDecalSurface(mapWith([strip(120, 0, 50), strip(120, 62, 128), strip(180, 50, 62)]));
    renderer.setRound(replay({ deathEvents: [death(120, ragdoll([60, 49, 64], [0, 49, 64]))] }), START, END, surface);
    renderer.update(120, START);
    const vertices = bloodVertices(renderer);
    expect(vertices.some((v) => Math.abs(v.y - 50) < 0.001)).toBe(true);
    expect(vertices.every((v) => v.x > 119 && (v.x > 179 || v.y <= 50 || v.y >= 62))).toBe(true);
    for (let i = 0; i < vertices.length; i += 3) {
      const centre = vertices[i]!.clone().add(vertices[i + 1]!).add(vertices[i + 2]!).divideScalar(3);
      expect(centre.x > 179 || centre.y <= 50 || centre.y >= 62).toBe(true);
    }
    const { uv } = bloodSnapshot(renderer);
    expect(uv.every((coordinate) => coordinate >= -0.0001 && coordinate <= 1.0001)).toBe(true);
    renderer.dispose();
  });

  it('keeps an earlier kill and builds the same lethal clusters on initial, forward, paused and reverse seeks', () => {
    const renderer = new WorldDecalRenderer();
    const surface = new MapDecalSurface(mapWith([wallQuad(120)]));
    const trace = vi.spyOn(surface, 'trace');
    const earlier = { ...death(120, ragdoll([60, 35, 64], [0, 35, 64])), headshot: false, hitgroup: 2 };
    const later = death(160, ragdoll([60, 95, 64], [0, 95, 64]));
    const data = replay({ deathEvents: [death(99), earlier, later], hurtEvents: [hurt(160)] });
    renderer.setRound(data, START, END, surface);
    expect(trace.mock.calls.filter(([origin]) => origin[1] === 35).length).toBeGreaterThanOrEqual(2);
    const headshotRays = trace.mock.calls.filter(([origin]) => origin[1] === 95);
    expect(headshotRays.length).toBeGreaterThanOrEqual(3);
    expect(headshotRays.length).toBeLessThanOrEqual(4);
    expect(new Set(headshotRays.map(([, endpoint]) => endpoint.join(','))).size).toBe(headshotRays.length);
    renderer.update(159.9, START);
    const before = bloodSnapshot(renderer);
    expect(before.positions.length).toBeGreaterThan(0);
    renderer.update(160.8, START);
    const after = bloodSnapshot(renderer);
    expect(after.positions.length).toBeGreaterThan(before.positions.length);
    expect(after.positions.slice(0, before.positions.length)).toEqual(before.positions);
    renderer.update(160.8, START);
    expect(bloodSnapshot(renderer)).toEqual(after);
    renderer.update(159.9, START);
    expect(bloodSnapshot(renderer)).toEqual(before);
    renderer.update(119.9, START);
    expect(bloodMesh(renderer).visible).toBe(false);
    renderer.setRound(data, START, END, surface);
    renderer.update(160.8, START);
    expect(bloodSnapshot(renderer)).toEqual(after);
    renderer.dispose();
  });

  it('falls back to clipped floor blood when the wall is beyond the 168-unit trace limit', () => {
    const renderer = new WorldDecalRenderer();
    const surface = new MapDecalSurface(mapWith([wallQuad(230), floorQuad(0)]));
    renderer.setRound(replay({ deathEvents: [death(120, ragdoll([60, 60, 60], [0, 60, 60]))] }), START, END, surface);
    renderer.update(120, START);
    const vertices = bloodVertices(renderer);
    expect(vertices.length).toBeGreaterThan(6);
    expect(vertices.every((v) => Math.abs(v.z - 0.14) < 0.001)).toBe(true);
    renderer.dispose();
  });

  it('layers high-coverage arterial cores over the clipped wall spray only', () => {
    const renderer = new WorldDecalRenderer();
    const evidence = ragdoll([60, 62, 64], [0, 62, 64]);
    const data = replay({ deathEvents: [death(120, evidence)] });
    const denseLayers = () => bloodSnapshot(renderer).style.filter((v, i) => i % 2 === 1 && v === 1);
    renderer.setRound(data, START, END, new MapDecalSurface(mapWith([wallQuad(120)])));
    renderer.update(120, START);
    expect(denseLayers().length).toBeGreaterThan(0);
    renderer.setRound(data, START, END, new MapDecalSurface(mapWith([floorQuad(0)])));
    renderer.update(120, START);
    expect(bloodVertices(renderer).length).toBeGreaterThan(0);
    expect(denseLayers()).toHaveLength(0);
    renderer.dispose();
  });

  it('densifies a repeated light hit only when the next wall mark becomes visible', () => {
    const renderer = new WorldDecalRenderer();
    const players = [player('attacker', [0, 62, 0]), player('victim', [60, 62, 0])];
    const data = replay({ frames: [frame(120, players), frame(125, players)], hurtEvents: [hurt(120), hurt(125)] });
    renderer.setRound(data, START, END, new MapDecalSurface(mapWith([wallQuad(120)])));
    renderer.update(124.9, START);
    const single = bloodSnapshot(renderer);
    expect(single.positions.length).toBeGreaterThan(0);
    expect(single.style.filter((_, i) => i % 2 === 1)).not.toContain(1);
    renderer.update(125, START);
    expect(bloodSnapshot(renderer).style.filter((_, i) => i % 2 === 1)).toContain(1);
    renderer.update(124.9, START);
    expect(bloodSnapshot(renderer)).toEqual(single);
    renderer.dispose();
  });

  it('binds native decals and releases each texture with the instance buffers and material', () => {
    const renderer = new WorldDecalRenderer();
    const sprites = nativeSpriteFixture();
    renderer.setNativeSprites(sprites);
    const parent = new Group().add(renderer.root);
    const dispose = vi.fn();
    for (const mesh of batches(renderer)) {
      mesh.addEventListener('dispose', dispose);
      mesh.geometry.addEventListener('dispose', dispose);
    }
    bloodMesh(renderer).geometry.addEventListener('dispose', dispose);
    bloodMesh(renderer).material.addEventListener('dispose', dispose);
    const scorchMaterial = batches(renderer)[0]!.material;
    scorchMaterial.addEventListener('dispose', dispose);
    const bullet = batches(renderer)[2]!;
    bullet.material.addEventListener('dispose', dispose);
    const modulated = bullet.children[0] as DecalMesh;
    expect(modulated.instanceMatrix).toBe(bullet.instanceMatrix);
    expect(scorchMaterial.isNodeMaterial).toBe(true);
    expect(bullet.material.isNodeMaterial).toBe(true);
    expect(modulated.material.isNodeMaterial).toBe(true);
    expect(bloodMesh(renderer).material.isNodeMaterial).toBe(true);
    expect(batches(renderer)[1]!.material.isNodeMaterial).toBe(true);
    expect(modulated.material.blending).toBe(CustomBlending);
    expect(modulated.material.blendSrc).toBe(DstColorFactor);
    for (const key of ['heScorch', 'molotovScorch', 'concreteDecal', 'woodDecal', 'metalDecal', 'bloodDecal'] as const) {
      const texture = renderer.decalTextures[key] as CompressedTexture;
      expect(texture.mipmaps[0]).toBe(sprites.native.textures[key].mips[0]);
      texture.addEventListener('dispose', dispose);
    }
    renderer.setNativeSprites(sprites);
    expect(dispose).not.toHaveBeenCalled();
    renderer.dispose();
    expect(parent.children).toHaveLength(0);
    expect(dispose).toHaveBeenCalledTimes(16);
  });

  it('clamps bullet-hole crater POM strength and compiles all decal materials via WGSLNodeBuilder', () => {
    const renderer = new WorldDecalRenderer([new Plane(new Vector3(0, -1, 0), 100)]);
    expect(renderer.parallaxOcclusionStrength).toBe(1);
    renderer.setParallaxOcclusionStrength(0.65);
    expect(renderer.parallaxOcclusionStrength).toBe(0.65);
    renderer.setParallaxOcclusionStrength(2.5);
    expect(renderer.parallaxOcclusionStrength).toBe(1);
    renderer.setParallaxOcclusionStrength(-0.5);
    expect(renderer.parallaxOcclusionStrength).toBe(0);
    renderer.setParallaxOcclusionStrength(1);

    const surface = new MapDecalSurface(mapWith([wallQuad(120)]));
    renderer.setRound(
      replay({ deathEvents: [death(120, ragdoll([60, 48, 46], [0, 36, 28]))] }),
      START,
      END,
      surface,
    );
    renderer.update(120, START);

    const canvas = { width: 1, height: 1, style: {} } as unknown as HTMLCanvasElement;
    const gpuRenderer = new WebGPURenderer({ canvas });
    const internal = gpuRenderer as unknown as {
      backend: { renderer: WebGPURenderer; device: { limits: { maxUniformBufferBindingSize: number; maxStorageBufferBindingSize: number } } };
      hasFeature(name: string): boolean;
    };
    internal.backend.renderer = gpuRenderer;
    internal.backend.device = {
      limits: { maxUniformBufferBindingSize: 65536, maxStorageBufferBindingSize: 134217728 },
    };
    internal.hasFeature = () => false;
    const camera = new PerspectiveCamera();

    const compileMesh = (mesh: DecalMesh | Mesh<BufferGeometry, NodeMaterial>) => {
      const builder = new WGSLNodeBuilder(mesh, gpuRenderer) as unknown as {
        camera: PerspectiveCamera;
        build(): void;
        vertexShader: string;
        fragmentShader: string;
      };
      builder.camera = camera;
      builder.build();
      expect(builder.vertexShader).toContain('@vertex');
      expect(builder.fragmentShader).toContain('@fragment');
      return builder.fragmentShader;
    };

    const [scorch, burn, bullet] = batches(renderer);
    const modulated = bullet!.children[0] as DecalMesh;
    const blood = bloodMesh(renderer);

    const scorchWgsl = compileMesh(scorch!);
    const burnWgsl = compileMesh(burn!);
    const bulletWgsl = compileMesh(bullet!);
    const modulatedWgsl = compileMesh(modulated);
    const bloodWgsl = compileMesh(blood);

    // Bullet impact decals (both metal alpha and concrete/wood modulated) include 6-step crater POM,
    // distance fade, interior self-shadowing (0.72), and half-texel atlas clamping.
    for (const wgsl of [bulletWgsl, modulatedWgsl]) {
      expect(wgsl).toContain('0.085');
      expect(wgsl).toContain('0.72');
      expect(wgsl).toContain('420.0');
    }
    // Scorch, projected burn, and blood decals do NOT run bullet crater POM.
    expect(scorchWgsl).not.toContain('0.085');
    expect(burnWgsl).not.toContain('0.085');
    expect(bloodWgsl).not.toContain('0.085');
    expect(bloodWgsl).toContain('1.00392163');

    renderer.dispose();
  });
});
