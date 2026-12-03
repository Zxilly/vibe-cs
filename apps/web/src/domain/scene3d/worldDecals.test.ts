import { CustomBlending, DstColorFactor, Group, InstancedMesh, Matrix4, Vector3, type CompressedTexture, type ShaderMaterial } from 'three';
import { describe, expect, it, vi } from 'vitest';

import { decodeMapScene, type MapScene } from '../../data/mapSceneBinary';
import { nativeSpriteFixture } from '../../data/utilitySprites.fixture';
import { mockMapScene } from '../../dev/mockMapScene';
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

function death(tick: number): ReplayDeathEvent {
  return { tick, victim_player_id: 'victim', attacker_player_id: 'attacker', weapon_item: 7, hitgroup: 1,
    headshot: true, throughsmoke: false, penetrated: 0, noscope: false };
}

type Replay = Parameters<WorldDecalRenderer['setRound']>[0];

function replay(data: Partial<Replay> = {}): Replay {
  return { tickRate: TICK_RATE, frames: [], heDetonations: [], bulletTraces: [], hurtEvents: [], deathEvents: [], ...data };
}

type DecalMesh = InstancedMesh<InstancedMesh['geometry'], ShaderMaterial>;

function batches(renderer: WorldDecalRenderer): DecalMesh[] {
  return renderer.root.children as DecalMesh[];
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
    matrix: [...mesh.instanceMatrix.array.slice(0, mesh.count * 16)],
    style: [...mesh.geometry.getAttribute('decalStyle').array.slice(0, mesh.count * 2)] }));
}

const floor: WorldSurfaceQuery['ground'] = ([x, y, z], maxDrop) => z <= maxDrop ? { position: [x, y, 0], normal: [0, 0, 1] } : null;
const FLOOR_SURFACE: WorldSurfaceQuery = { ground: floor, trace: () => null };

const floorQuad = (z: number): Point3[] => [[0, 0, z], [128, 0, z], [128, 128, z], [0, 128, z]];
const wallQuad = (x: number): Point3[] => [[x, 128, 0], [x, 0, 0], [x, 0, 128], [x, 128, 128]];

function mapWith(): MapScene {
  const map = decodeMapScene(mockMapScene());
  const opaque = { ...map.materials[0]!, alpha: 'opaque', water: null, twoSided: false } as const;
  const quad = (points: Point3[], options: Partial<MapScene['batches'][number]> = {}) => {
    const axes = [0, 1, 2] as const;
    const min: Point3 = axes.map((axis) => Math.min(...points.map((p) => p[axis]))) as unknown as Point3;
    const max: Point3 = axes.map((axis) => Math.max(...points.map((p) => p[axis]))) as unknown as Point3;
    return { ...map.batches[0]!, material: 0, overlay: false, positions: Uint16Array.from(points.flat()),
      indices: Uint16Array.of(0, 1, 2, 0, 2, 3), sections: [{ min, max, indexCount: 6 }], ...options };
  };
  return { ...map, origin: [100, -100, 20], step: [2, 1, 0.5], materials: [opaque, { ...opaque, alpha: 'blend' }],
    batches: [quad(floorQuad(0), { sections: [] }), quad(floorQuad(4), { overlay: true }), quad(floorQuad(8), { material: 1 }),
      quad(floorQuad(16).reverse()), quad(floorQuad(96)), quad(wallQuad(64))] };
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
    const surface: WorldSurfaceQuery = { ground: ground.ground.bind(ground), trace: (from, to) => {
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

  it('retains the newest 256 impacts and 128 blood marks and restores previously capped marks on rewind', () => {
    const renderer = new WorldDecalRenderer();
    const numEvents = 300;
    const ticks = Array.from({ length: numEvents }, (_, i) => 150 + 2 * i);
    const traces: ReplayBulletTrace[] = ticks.map((tick, i) => ({ tick, start: [0, i, 15], end: [50, i, 15] }));
    const frames = ticks.map((tick, i) => frame(tick, [player('victim', [10, i, 0]), player('attacker', [0, i, 0])]));
    const surface: WorldSurfaceQuery = {
      ground: floor,
      trace: (from, to) => to[2] === 15 ? { position: [50, to[1], 15], normal: from[0] < 50 ? [-1, 0, 0] : [1, 0, 0] } : null,
    };
    renderer.setRound(replay({ bulletTraces: traces, frames, hurtEvents: ticks.map((tick) => hurt(tick)) }), START, END, surface);
    const [, , bullet, blood] = batches(renderer);
    renderer.update(ticks[135]!, START);
    const earlier = snapshot(renderer);
    expect(bullet!.count).toBe(136);
    expect(blood!.count).toBe(128);
    expect(instance(blood!).position.z).toBe(-8);
    renderer.update(ticks[299]!, START);
    const later = snapshot(renderer);
    expect(bullet!.count).toBe(256);
    expect(blood!.count).toBe(128);
    expect(instance(bullet!).position.z).toBe(-44);
    expect(instance(bullet!, 255).position.z).toBe(-299);
    expect(instance(blood!).position.z).toBe(-172);
    expect(instance(blood!, 127).position.z).toBe(-299);
    const matrix = blood!.instanceMatrix.array;
    renderer.update(ticks[135]!, START);
    expect(snapshot(renderer)).toEqual(earlier);
    renderer.update(ticks[299]!, START);
    expect(snapshot(renderer)).toEqual(later);
    expect(blood!.instanceMatrix.array).toBe(matrix);
    const version = blood!.instanceMatrix.version;
    renderer.update(ticks[299]!, START);
    expect(blood!.instanceMatrix.version).toBe(version);
    renderer.dispose();
  });

  it('uses the lethal headshot mark once, points floor blood away from the attacker, and prefers a close wall receiver', () => {
    const renderer = new WorldDecalRenderer();
    const near = frame(120, [player('attacker', [0, 10, 0]), player('victim', [20, 10, 0])]);
    const dead = frame(121, [{ ...player('victim', [600, 600, 20]), alive: false }, near.players[0]!]);
    const data = replay({ frames: [near, dead], hurtEvents: [hurt(120), hurt(121), hurt(121, 'missing')], deathEvents: [death(121)] });
    renderer.setRound(data, START, END, FLOOR_SURFACE);
    renderer.update(121, START);
    const blood = batches(renderer)[3]!;
    const wound = instance(blood, 0), kill = instance(blood, 1);
    expect(blood.count).toBe(2);
    expect(kill.tangent.length()).toBeGreaterThan(wound.tangent.length() * 2);
    expect(kill.tangent.x).toBeGreaterThan(30);
    expect(kill.position.x).toBeCloseTo(20 + 38 * 0.24);

    renderer.setRound(data, START, END, {
      ground: floor,
      trace: (from) => ({ position: [37, from[1], from[2]], normal: [-1, 0, 0] }),
    });
    renderer.update(121, START);
    expect(instance(blood, 1).normal.toArray()).toEqual([-1, 0, -0]);
    expect(instance(blood, 1).position.toArray()).toEqual([expect.closeTo(36.86, 4), 64, -10]);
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
    const material = batches(renderer)[0]!.material;
    material.addEventListener('dispose', dispose);
    const bullet = batches(renderer)[2]!;
    const modulated = bullet.children[0] as DecalMesh;
    expect(modulated.instanceMatrix).toBe(bullet.instanceMatrix);
    expect(modulated.material.uniforms).toBe(material.uniforms);
    expect(modulated.material.blending).toBe(CustomBlending);
    expect(modulated.material.blendSrc).toBe(DstColorFactor);
    for (const key of ['heScorch', 'molotovScorch', 'concreteDecal', 'woodDecal', 'metalDecal', 'bloodDecal'] as const) {
      const texture = material.uniforms[key]!.value as CompressedTexture;
      expect(texture.mipmaps[0]).toBe(sprites.native.textures[key].mips[0]);
      texture.addEventListener('dispose', dispose);
    }
    renderer.setNativeSprites(sprites);
    expect(dispose).not.toHaveBeenCalled();
    renderer.dispose();
    expect(parent.children).toHaveLength(0);
    expect(dispose).toHaveBeenCalledTimes(15);
  });
});
