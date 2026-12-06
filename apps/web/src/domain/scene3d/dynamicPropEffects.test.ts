import { Group, InstancedMesh, PerspectiveCamera, Plane, Vector3, type BufferGeometry } from 'three';
import { type MeshBasicNodeMaterial, WGSLNodeBuilder, WebGPURenderer } from 'three/webgpu';
import { describe, expect, it, vi } from 'vitest';

import type { MapBatch, MapDynamicProp } from '../../data/mapSceneBinary';
import type { ReplayDynamicProp } from '../../shared/desktop/generated/ReplayDynamicProp';
import { classifyBreakableMaterial, DynamicPropEffectsRenderer } from './dynamicPropEffects';
import type { RagdollSurfaceQuery as WorldSurfaceQuery } from './playerRagdoll';

const SHUTTER = 'models/props/de_mirage/shutter_window_l_breakable.vmdl';
const MIRAGE_VENT = 'models/props/de_mirage/wall_hole_b_cover_sheetmetal.vmdl';
const NUKE_VENT = 'models/props/de_nuke/hr_nuke/nuke_vent_bombsite/nuke_vent_bombsite_breakable_c.vmdl';
const NUKE_SLATS = 'models/props/de_nuke/hr_nuke/nuke_vent_slats/nuke_vent_slats.vmdl';
const INFERNO_GLASS = 'models/de_inferno/inferno_shop_front_01/inferno_shop_front_128_160_glass_02_piece01_breakable.vmdl';
const ANUBIS_GLASS = 'models/de_anubis/windows/anubis_window_42x80.vmdl';
const BREAK = 1710;
const RESET = 4361;
const RATE = 64;

function asset(overrides: Partial<MapDynamicProp> = {}): MapDynamicProp {
  return {
    entityIndex: 234, hammerUniqueId: null, kind: 'breakable', classname: 'prop_dynamic', name: null,
    model: SHUTTER, pivotOrigin: [0, 0, 24], initialAngles: [0, 0, 0], initiallyVisible: true,
    health: null, spawnflags: null, distance: null, origin: [0, 0, 0], step: [1, 1, 1], batches: [],
    ...overrides,
  };
}

function track(prop: MapDynamicProp, changes: readonly [number, boolean][] = [[BREAK, false], [RESET, true]], id = 27): ReplayDynamicProp {
  return {
    id, kind: prop.kind === 'breakable' ? 'breakable' : 'rotating_door', name: prop.name,
    spawn_origin: [...prop.pivotOrigin], spawn_angles: [...prop.initialAngles],
    states: changes.map(([tick, intact]) => ({ tick, intact, angles: [...prop.initialAngles], interpolate: false })),
  };
}

function start(prop = asset(), query: WorldSurfaceQuery | null = null) {
  const renderer = new DynamicPropEffectsRenderer();
  const replay = [track(prop)];
  renderer.setDynamicProps([prop]);
  renderer.setSurfaceQuery(query);
  return { renderer, seek: (tick: number) => renderer.update(replay, tick, RATE) };
}

type DebrisMesh = InstancedMesh<BufferGeometry, MeshBasicNodeMaterial>;

function pool(renderer: DynamicPropEffectsRenderer, material = 'wood'): DebrisMesh {
  const mesh = renderer.group.getObjectByName(`dynamic-prop-effects:${material}`);
  expect(mesh).toBeInstanceOf(InstancedMesh);
  return mesh as DebrisMesh;
}

function draws(renderer: DynamicPropEffectsRenderer): number {
  return renderer.group.visible ? renderer.group.children.filter((child) => child.visible && child instanceof InstancedMesh && child.count > 0).length : 0;
}

function pieces(mesh: DebrisMesh): number[][] {
  const styles = mesh.geometry.getAttribute('burstStyle');
  const matrices = mesh.instanceMatrix.array;
  return Array.from({ length: mesh.count }, (_, i) => i)
    .filter((i) => styles.getZ(i) === 0)
    .map((i) => Array.from(matrices.subarray(i * 16, (i + 1) * 16)));
}

function snapshot(mesh: DebrisMesh) {
  const matrices = mesh.instanceMatrix.array;
  const styles = mesh.geometry.getAttribute('burstStyle').array;
  return {
    matrices: new Uint32Array(matrices.buffer, matrices.byteOffset, 16 * mesh.count).slice(),
    styles: new Uint32Array(styles.buffer, styles.byteOffset, 3 * mesh.count).slice(),
  };
}

describe('classifyBreakableMaterial', () => {
  it.each([
    ['Mirage Market shutter', SHUTTER, 'wood'],
    ['Mirage Ladder Room cover', MIRAGE_VENT, 'metal'],
    ['Nuke vent cover', NUKE_VENT, 'metal'],
    ['Nuke vent slats', NUKE_SLATS, 'metal'],
    ['Inferno storefront', INFERNO_GLASS, 'glass'],
    ['Anubis window', ANUBIS_GLASS, 'glass'],
  ])('classifies the %s model', (_, model, expected) => {
    expect(classifyBreakableMaterial(asset({ model }))).toBe(expected);
  });

  it('uses entities or material names when the model path has no surface information', () => {
    expect(classifyBreakableMaterial(asset({ model: null, classname: 'func_shatterglass' }))).toBe('glass');
    expect(classifyBreakableMaterial(asset({ model: null, name: '[PR#]nuke_vent' }))).toBe('metal');
    expect(classifyBreakableMaterial(asset({ model: null, name: 'market_shutter' }))).toBe('wood');
    expect(classifyBreakableMaterial({ ...asset({ model: null, name: 'market_window' }), materialNames: ['materials/wood/weathered_plank.vmat'] })).toBe('wood');
    expect(classifyBreakableMaterial(asset({ model: null, name: 'event_linked_brush' }))).toBeNull();
  });
});

describe('DynamicPropEffectsRenderer', () => {
  it('draws only during the break window, sends dust in the same draw and fades the tumbling pieces', () => {
    const { renderer, seek } = start();
    const wood = pool(renderer);
    const styles = wood.geometry.getAttribute('burstStyle');

    seek(1709);
    expect(draws(renderer)).toBe(0);
    expect(wood.count).toBe(0);
    seek(1710);
    expect(draws(renderer)).toBe(1);
    expect(wood.material.forceSinglePass).toBe(true);
    const initialPieces = pieces(wood);
    expect(initialPieces.length).toBeGreaterThanOrEqual(14);
    expect(initialPieces.length).toBeLessThanOrEqual(22);
    expect(wood.count - initialPieces.length).toBe(6);
    const opacity = styles.getX(6);
    expect(initialPieces[0]![13]).toBeGreaterThanOrEqual(18);
    expect(initialPieces[0]![13]).toBeLessThanOrEqual(30);

    seek(1711);
    expect(pieces(wood)[0]!.slice(0, 12)).not.toEqual(initialPieces[0]!.slice(0, 12));
    seek(1766);
    expect(wood.count).toBe(initialPieces.length);
    const fading = styles.getX(0);
    expect(fading).toBeLessThan(opacity);
    seek(1770);
    expect(draws(renderer)).toBe(1);
    expect(styles.getX(0)).toBeGreaterThan(0);
    expect(styles.getX(0)).toBeLessThan(fading);
    seek(BREAK + RATE * 1.1 - 0.01);
    expect(styles.getX(0)).toBeLessThan(0.001);
    seek(BREAK + RATE * 1.1);
    expect(draws(renderer)).toBe(0);
    seek(1781);
    expect(wood.count).toBe(0);
    seek(RESET);
    expect(draws(renderer)).toBe(0);
    seek(BREAK);
    expect(draws(renderer)).toBe(1);
    seek(1709);
    expect(draws(renderer)).toBe(0);
    renderer.dispose();
  });

  it('preserves the decoded and rotated bounds and the Source gravity', () => {
    const batch: MapBatch = {
      material: 0, overlay: false, order: 0, uvOrigin: [0, 0], uvStep: [1, 1],
      positions: new Uint16Array([0, 0, 0, 10, 2, 25, 10, 0, 25]), indices: new Uint16Array([0, 1, 2]),
      uvs: new Uint16Array(), uvs2: null, tints: null, paint: null, colors: null, lightmapUvs: null, light: null, sections: [],
    };
    const { renderer, seek } = start(asset({
      model: ANUBIS_GLASS, origin: [10, -2, 4], step: [2, 0.5, 2], pivotOrigin: [100, 200, 300],
      initialAngles: [0, 90, 0], batches: [batch],
    }));
    const glass = pool(renderer, 'glass');
    seek(BREAK);
    const first = pieces(glass);
    for (const matrix of first) {
      expect(matrix[12]).toBeGreaterThanOrEqual(101);
      expect(matrix[12]).toBeLessThanOrEqual(102);
      expect(matrix[13]).toBeGreaterThanOrEqual(304);
      expect(matrix[13]).toBeLessThanOrEqual(354);
      expect(matrix[14]).toBeGreaterThanOrEqual(-230);
      expect(matrix[14]).toBeLessThanOrEqual(-210);
    }
    seek(BREAK + 8);
    const second = pieces(glass);
    seek(BREAK + 16);
    const third = pieces(glass);
    for (let i = 0; i < first.length; i += 1) {
      expect(third[i]![13]! - 2 * second[i]![13]! + first[i]![13]!).toBeCloseTo(-800 * (8 / RATE) ** 2, 3);
    }
    renderer.dispose();
  });

  it('reuses at most one draw per material when several props break together', () => {
    const props = [asset(), ...[MIRAGE_VENT, NUKE_VENT, ANUBIS_GLASS].map((model, i) => asset({
      model, entityIndex: i + 1, pivotOrigin: [40 * (i + 1), 0, 24],
    }))];
    const replay = props.map((prop, i) => track(prop, [[1590, false]], i));
    const renderer = new DynamicPropEffectsRenderer();
    renderer.setDynamicProps(props);
    const meshes = renderer.group.children.slice();
    renderer.update(replay, 1589, RATE);
    expect(draws(renderer)).toBe(0);
    renderer.update(replay, 1590, RATE);
    expect(draws(renderer)).toBe(3);
    const metal = pool(renderer, 'metal');
    expect(pieces(metal).length).toBeGreaterThanOrEqual(28);
    expect(pieces(metal).length).toBeLessThanOrEqual(44);
    renderer.update(replay, 1630, RATE);
    expect(renderer.group.children).toEqual(meshes);
    renderer.update(undefined, 1630, RATE);
    expect(draws(renderer)).toBe(0);
    renderer.dispose();
  });

  it('clears an active burst at a reset and can break the same prop again', () => {
    const prop = asset();
    const replay = [track(prop, [[0, true], [RESET - 12, false], [RESET - 8, false], [RESET, true], [RESET + 2, false]])];
    const renderer = new DynamicPropEffectsRenderer();
    renderer.setDynamicProps([prop]);
    renderer.update(replay, RESET - 1, RATE);
    expect(draws(renderer)).toBe(1);
    const beforeReset = snapshot(pool(renderer));
    renderer.update(replay, RESET, RATE);
    expect(draws(renderer)).toBe(0);
    renderer.update(replay, RESET + 2, RATE);
    expect(draws(renderer)).toBe(1);
    expect(snapshot(pool(renderer))).not.toEqual(beforeReset);
    renderer.update(replay, RESET - 1, RATE);
    expect(snapshot(pool(renderer))).toEqual(beforeReset);
    renderer.dispose();
  });

  it('gives the track to the same nearest asset even if it has no shatter material', () => {
    const unknown = asset({ entityIndex: 1, model: 'models/unnamed_brush.vmdl' });
    const visibleShutter = asset({ pivotOrigin: [1, 0, 24] });
    const door = asset({ entityIndex: 2, kind: 'rotatingDoor', pivotOrigin: [40, 0, 24] });
    const renderer = new DynamicPropEffectsRenderer();
    renderer.setDynamicProps([visibleShutter, unknown, door]);
    renderer.update([track(unknown), track(door)], BREAK, RATE);
    expect(draws(renderer)).toBe(0);
    renderer.dispose();
  });

  it('produces bit-identical matrices and styles on cold, forward, reverse and paused seeks', () => {
    const floor: WorldSurfaceQuery = { sampleGround: () => 0 };
    const forward = start(asset(), floor);
    const reverse = start(asset(), floor);
    const target = BREAK + 31.375;
    const wood = pool(forward.renderer);
    for (let i = -1; i < 31; i += 1) forward.seek(BREAK + i);
    forward.seek(target);
    const expected = snapshot(wood);
    const version = wood.instanceMatrix.version;
    forward.seek(target);
    expect(snapshot(wood)).toEqual(expected);
    expect(wood.instanceMatrix.version).toBe(version);
    forward.seek(BREAK + 80);
    forward.seek(target);
    expect(snapshot(wood)).toEqual(expected);
    reverse.seek(target);
    expect(snapshot(pool(reverse.renderer))).toEqual(expected);
    reverse.seek(BREAK + 52);
    reverse.seek(BREAK);
    reverse.seek(target);
    expect(snapshot(pool(reverse.renderer))).toEqual(expected);
    forward.renderer.dispose();
    reverse.renderer.dispose();
  });

  it('bounces off the floor, strikes a wall and settles using absolute replay collision ticks', () => {
    const sampleGround = vi.fn<WorldSurfaceQuery['sampleGround']>(() => 0);
    const resolveCollision = vi.fn<NonNullable<WorldSurfaceQuery['resolveCollision']>>(([x], radius) =>
      x + radius > 18 ? { normal: [-1, 0, 0], depth: x + radius - 18 } : null);
    const { renderer, seek } = start(asset(), { sampleGround, resolveCollision });
    const wood = pool(renderer);
    seek(BREAK - 1);
    expect(resolveCollision).not.toHaveBeenCalled();

    const trajectory: number[][][] = [];
    for (let offset = 0; offset <= 69; offset += 1) {
      seek(BREAK + offset);
      trajectory.push(pieces(wood));
    }
    expect(sampleGround).toHaveBeenCalled();
    expect(resolveCollision).toHaveBeenCalled();
    expect(resolveCollision.mock.results.some(({ value }) => value !== null)).toBe(true);
    expect(resolveCollision.mock.calls.every(([, , tick]) => tick! > BREAK && tick! <= BREAK + RATE * 1.1)).toBe(true);

    let floorBounces = 0;
    let wallBounces = 0;
    for (let i = 0; i < trajectory[0]!.length; i += 1) {
      const heights = trajectory.map((frame) => frame[i]![13]!);
      const xs = trajectory.map((frame) => frame[i]![12]!);
      expect(Math.min(...heights)).toBeGreaterThanOrEqual(1.49);
      expect(Math.max(...xs)).toBeLessThan(18);
      if (heights.some((y, j) => y < 5 && y < (heights[j - 1] ?? 0) && y + 0.08 < (heights[j + 1] ?? 0))) floorBounces += 1;
      if (xs.some((x, j) => x > 11 && x > (xs[j - 1] ?? Infinity) && x > (xs[j + 1] ?? Infinity))) wallBounces += 1;
      expect(heights[69]).toBeCloseTo(heights[64]!, 2);
    }
    expect(floorBounces).toBeGreaterThan(0);
    expect(wallBounces).toBeGreaterThan(0);
    renderer.dispose();
  });

  it('clears on map unload and disposes the pooled GPU resources', () => {
    const { renderer, seek } = start();
    const parent = new Group().add(renderer.group);
    const wood = pool(renderer);
    const freedMesh = vi.fn(), freedGeometry = vi.fn(), freedMaterial = vi.fn();
    wood.addEventListener('dispose', freedMesh);
    wood.geometry.addEventListener('dispose', freedGeometry);
    wood.material.addEventListener('dispose', freedMaterial);
    seek(BREAK);
    expect(draws(renderer)).toBe(1);
    renderer.setDynamicProps(undefined);
    seek(BREAK);
    expect(draws(renderer)).toBe(0);
    renderer.dispose();
    expect(parent.children).toHaveLength(0);
    expect(freedMesh).toHaveBeenCalledOnce();
    expect(freedGeometry).toHaveBeenCalledOnce();
    expect(freedMaterial).toHaveBeenCalledOnce();
  });

  it('compiles all debris TSL NodeMaterials cleanly to WGSL', () => {
    const clip = [new Plane(new Vector3(0, -1, 0), 256)];
    const renderer = new DynamicPropEffectsRenderer(clip);
    const gpu = new WebGPURenderer({ canvas: { width: 1, height: 1, style: {} } as unknown as HTMLCanvasElement });
    (gpu as unknown as { hasCompatibility(): boolean; hasFeature(): boolean }).hasCompatibility = () => true;
    (gpu as unknown as { hasCompatibility(): boolean; hasFeature(): boolean }).hasFeature = () => true;
    const backend = gpu.backend as unknown as { renderer: unknown; device: unknown };
    backend.renderer = gpu;
    backend.device = { limits: { maxStorageBufferBindingSize: 134_217_728, maxUniformBufferBindingSize: 65_536 } };

    for (const kind of ['glass', 'wood', 'metal'] as const) {
      const mesh = pool(renderer, kind);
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
    renderer.dispose();
  });
});
