import {
  BoxGeometry,
  type BufferGeometry,
  type CompressedTexture,
  type Group,
  type InstancedBufferGeometry,
  type InstancedMesh,
  Matrix4,
  Mesh,
  PerspectiveCamera,
  Texture,
  Vector3,
} from 'three';
import { Fn, normalWorld, positionWorld, vec4 } from 'three/tsl';
import { MeshBasicNodeMaterial, type NodeMaterial, WGSLNodeBuilder, WebGPURenderer } from 'three/webgpu';
import { expect, it, vi } from 'vitest';

import { nativeSpriteFixture } from '../../data/utilitySprites.fixture';
import { decodeMapScene } from '../../data/mapSceneBinary';
import { mockMapScene } from '../../dev/mockMapScene';
import {
  CombatEffectsRenderer, combatShotHasTracer, replayCombatEvents, sampleCombatCasing, tslEvaluateDynamicPointLights,
  type CombatAttachmentPose, type CombatBulletTrace, type CombatFrame, type CombatImpact, type CombatPerspective,
  type CombatShot, type CombatSurface,
} from './combatEffects';
import type { ReplayFrameRecord } from '../../shared/desktop/dto';
import { buildMapSurfaceQuery } from './mapSceneObjects';
import type { WorldSurfaceQuery } from './worldDecals';

const trace = { start: new Vector3(0, 64, 0), end: new Vector3(0, 64, -870) };
const shot: CombatShot = { kind: 'shot', id: 42, tick: 64, actorId: 'alpha', weaponItem: 7, trace };
const attachments = (event: CombatShot, layer: CombatPerspective, pose: CombatAttachmentPose) => {
  const offset = layer === 'viewmodel' ? 4 : 0;
  pose.hasMuzzle = pose.hasShell = true;
  pose.muzzle.set(offset + event.id - 42, 60, -30);
  pose.muzzleDirection.set(0, 0, -1);
  pose.shell.copy(pose.muzzle).z += 12;
  pose.shellDirection.set(1, 0, 0);
  pose.shellFloorY = 0;
};
const frame: CombatFrame = {
  currentTick: 64, tickRate: 64, cameraPosition: new Vector3(0, 60, -30),
  povActorId: null, viewmodelVisible: false, resolveAttachments: attachments,
};

function batches(group: Group) {
  return {
    casings: group.children[0] as InstancedMesh,
    additive: (group.children[1] as Mesh<InstancedBufferGeometry>).geometry,
    alpha: (group.children[2] as Mesh<InstancedBufferGeometry>).geometry,
  };
}

function values(batch: InstancedBufferGeometry, attribute: string, width: number) {
  return Array.from(batch.getAttribute(attribute).array.slice(0, batch.instanceCount * width));
}

function kinds(batch: InstancedBufferGeometry) {
  return values(batch, 'style', 2).filter((_, index) => index % 2 === 0);
}

function spriteIndices(batch: InstancedBufferGeometry) {
  return values(batch, 'style', 2).filter((_, index) => index % 2 === 1);
}

it('resolves separate posed 1P and 3P layers while keeping POV bounce lights in world space', () => {
  const combat = new CombatEffectsRenderer();
  const resolve = vi.fn(attachments);
  combat.setEvents([{ ...shot, secondary: true }]);
  const duringFlash = { ...frame, currentTick: 64.8, resolveAttachments: resolve };
  combat.update(duringFlash);
  const world = batches(combat.world);
  const pov = batches(combat.viewmodel);
  expect(kinds(world.additive)).toEqual([0, 0, 0, 0, 0, 0, 0, 0, 1, 4, 4, 4, 4, 3]);
  expect(world.alpha.instanceCount).toBe(0);
  expect(world.casings.count).toBe(1);
  const worldFlashSize = values(world.additive, 'startSize', 4);
  expect(pov.additive.instanceCount).toBe(0);
  expect(resolve.mock.calls[0]![0].secondary).toBe(true);
  expect(resolve.mock.calls[0]![0].tick).toBe(64);
  combat.update({ ...duringFlash, povActorId: 'alpha', viewmodelVisible: true });
  expect(kinds(world.additive)).toEqual([3]);
  expect(kinds(pov.additive)).toEqual([0, 0, 0, 0, 0, 0, 0, 0, 1, 4, 4, 4, 4]);
  expect(pov.alpha.instanceCount).toBe(0);
  const povFlashSize = values(pov.additive, 'startSize', 4);
  for (let i = 3; i < 6 * 4; i += 4) {
    expect(povFlashSize[i]).toBeCloseTo(worldFlashSize[i]! * 0.35 * 0.87);
  }
  expect(values(pov.additive, 'endAngle', 4).at(-18)!).toBeLessThan(povFlashSize.at(-18)!);
  expect(pov.casings.count).toBe(1);
  expect(values(pov.additive, 'startSize', 4)[0]).toBe(4);
  expect(combat.pointLights.uDynamicPointPosRadius.value[0]!.x).toBe(0);
  const povFrame = { ...duringFlash, povActorId: 'alpha', viewmodelVisible: true };
  combat.setSurfaceQuery(casingMap(...casingTread(0, 200, 0)));
  combat.update(povFrame);
  expect(values(pov.additive, 'startSize', 4)).toEqual(povFlashSize);
  expect(pov.casings.count).toBe(0);
  expect(world.casings.count).toBe(1);
  combat.update(duringFlash);
  expect(values(world.additive, 'startSize', 4)).toEqual(worldFlashSize);
  combat.update({ ...frame, povActorId: 'alpha', viewmodelVisible: false });
  expect(pov.additive.instanceCount).toBe(0);
  expect(pov.casings.count).toBe(0);
  expect(kinds(world.additive)).toEqual([3]);
  combat.dispose();
});

it('tracks confirm-only tracer motion with cadence and suppression policy', () => {
  expect(combatShotHasTracer(shot)).toBe(true);
  expect(combatShotHasTracer({ ...shot, shotIndex: 1 })).toBe(false);
  expect(combatShotHasTracer({ ...shot, shotIndex: 3 })).toBe(true);
  expect(combatShotHasTracer({ ...shot, weaponItem: 61 })).toBe(false);
  expect(combatShotHasTracer({ ...shot, weaponItem: 61 }, true)).toBe(true);
  expect(combatShotHasTracer({ kind: 'shot', id: 0, tick: 0, actorId: 'alpha', weaponItem: 9 })).toBe(false);
  const combat = new CombatEffectsRenderer();
  combat.setEvents([shot]);
  const { additive } = batches(combat.world);
  combat.update({ ...frame, currentTick: 65 });
  const initial = values(additive, 'endAngle', 4).at(-2)!;
  combat.update({ ...frame, currentTick: 68 });
  expect(kinds(additive).at(-1)).toBe(3);
  expect(values(additive, 'endAngle', 4).at(-2)).toBeLessThan(initial);
  expect(values(additive, 'startSize', 4)[2]).toBeLessThan(0);
  combat.update({ ...frame, currentTick: 72 });
  expect(kinds(additive)).toEqual([]);
  combat.dispose();
});

it('uses authored frame crops and advances the shared muzzle sheet by replay shot age', () => {
  const combat = new CombatEffectsRenderer();
  const bundle = nativeSpriteFixture();
  const sheet = bundle.native.sheets.muzzleAlternate;
  const sequence = sheet.sequences[0]!;
  const animated = {
    ...bundle,
    native: { ...bundle.native, sheets: {
      ...bundle.native.sheets,
      muzzleAlternate: { ...sheet, sequences: [{
        ...sequence,
        frames: [...Array.from({ length: 6 }, () => sequence.frames[0]!), sequence.frames[1]!],
      }] },
    } },
  };
  combat.setNativeSprites(animated);
  combat.setEvents([shot]);
  const { additive } = batches(combat.world);
  const pov = batches(combat.viewmodel);
  const bloom = combat.worldBloom.children[0] as Mesh<InstancedBufferGeometry, NodeMaterial>;
  expect(bloom.material.isNodeMaterial).toBe(true);
  const textures = combat.spriteTextures as readonly CompressedTexture[];
  expect(textures[2]!.mipmaps[0]).toBe(sheet.texture.mips[0]);
  expect(textures.at(-1)!.mipmaps[0]).toBe(bundle.heFlare.mips[0]);
  combat.update(frame);
  expect(values(additive, 'spriteRect', 4).slice(0, 4)).toEqual([0, 0, 0.25, 0.5]);
  expect(values(additive, 'spriteBounds', 4).slice(0, 4)).toEqual([0, 0, 0.5, 1]);
  combat.update({ ...frame, currentTick: 66, povActorId: 'alpha', viewmodelVisible: true });
  expect(values(pov.additive, 'spriteRect', 4).slice(0, 4)).toEqual([0.5, 0, 1, 0.5]);
  combat.update(frame);
  expect(values(additive, 'spriteRect', 4).slice(0, 4)).toEqual([0, 0, 0.25, 0.5]);
  const disposed = vi.fn();
  textures[2]!.addEventListener('dispose', disposed);
  combat.setNativeSprites(animated);
  expect(disposed).not.toHaveBeenCalled();
  combat.dispose();
  expect(disposed).toHaveBeenCalledOnce();
});

it('uses compact silenced effects and delays bolt-action ejection', () => {
  const combat = new CombatEffectsRenderer();
  const { additive, alpha, casings } = batches(combat.world);
  combat.setEvents([{ ...shot, weaponItem: 60 }]);
  combat.update(frame);
  expect(kinds(additive)).toEqual([0]);
  expect(alpha.instanceCount).toBe(0);
  const suppressedSize = values(additive, 'startSize', 4)[3]!;
  const suppressedLight = combat.pointLights.uDynamicPointColorIntensity.value[0]!.w;
  combat.setEvents([{ ...shot, weaponItem: 9 }]);
  combat.update({ ...frame, currentTick: 64.8 });
  expect(kinds(additive)).toEqual([0, 0, 0, 0, 0, 0, 1, 3]);
  expect(values(additive, 'startSize', 4)[3]).toBeGreaterThan(suppressedSize * 4);
  expect(combat.pointLights.uDynamicPointColorIntensity.value[0]!.w).toBeGreaterThan(suppressedLight * 4);
  expect(casings.count).toBe(0);
  const resolve = vi.fn<CombatFrame['resolveAttachments']>(attachments);
  combat.update({ ...frame, currentTick: 64 * 1.71, resolveAttachments: resolve });
  expect(resolve.mock.lastCall?.[3]).toBeCloseTo(64 * 1.70);
  expect(casings.count).toBe(1);
  combat.update({ ...frame, currentTick: 64 * 3 });
  expect(casings.count).toBe(0);
  combat.dispose();
});

it('fades the HDR core and directional tongue before the alpha wisps expire', () => {
  const combat = new CombatEffectsRenderer();
  const { additive, alpha } = batches(combat.world);
  combat.setEvents([{ kind: 'shot', id: 62, tick: 64, actorId: 'alpha', weaponItem: 7 }]);
  combat.update({ ...frame, currentTick: 65 });
  expect(spriteIndices(additive).slice(-7)).toEqual([9, 1, 1, 4, 4, 4, 4]);
  expect(kinds(additive).slice(-5)).toEqual([1, 4, 4, 4, 4]);
  expect(values(additive, 'tint', 4).at(-19)).toBeGreaterThan(1);
  const sparkTip = values(additive, 'endAngle', 4).at(-2)!;
  combat.update({ ...frame, currentTick: 66 });
  expect(values(additive, 'endAngle', 4).at(-2)!).toBeLessThan(sparkTip);
  expect(alpha.instanceCount).toBe(0);
  combat.update({ ...frame, currentTick: 67.3 });
  expect(additive.instanceCount).toBe(0);
  expect(kinds(alpha)).toEqual([2, 2]);
  expect(values(alpha, 'tint', 4).at(-1)).toBeLessThan(0.15);
  combat.update({ ...frame, currentTick: 77 });
  expect(alpha.instanceCount).toBe(0);
  combat.dispose();
});

it('samples analytic casing gravity and floor bounce without seek history', () => {
  const out = new Vector3();
  const origin = new Vector3(0, 10, 0);
  const velocity = new Vector3(30, 0, 0);
  expect(sampleCombatCasing(0.1, origin, velocity, 0, out)).toBe(out);
  expect(out.toArray()).toEqual([3, 8.4, 0]);
  expect(sampleCombatCasing(0.25, origin, velocity, 0, out).y).toBeCloseTo(0);
  expect(sampleCombatCasing(0.30, origin, velocity, 0, out).y).toBeGreaterThan(0);
  expect(sampleCombatCasing(1, origin, velocity, 0, out).y).toBe(0);
  expect(sampleCombatCasing(0.25, origin, velocity, 0, out).y).toBeCloseTo(0);
});

function casingMap(...triangles: number[][]) {
  const map = decodeMapScene(mockMapScene());
  const positions = new Uint16Array(triangles.flat());
  return buildMapSurfaceQuery({ origin: [-100, -100, 0], step: [1, 1, 1],
    materials: [{ ...map.materials[0]!, alpha: 'opaque', water: null }],
    batches: [{ ...map.batches[0]!, material: 0, overlay: false, positions, sections: [],
      indices: Uint16Array.from({ length: positions.length / 3 }, (_, i) => i) }],
  });
}

// Quantized XY in these fixtures is offset by +100 from Source world XY.
const casingTread = (x0: number, x1: number, z: number) => [
  [x0, 0, z, x1, 0, z, x0, 200, z], [x1, 0, z, x1, 200, z, x0, 200, z],
];
const casingRiser = (x: number, z0: number, z1: number) => [
  [x, 0, z0, x, 200, z0, x, 0, z1], [x, 200, z0, x, 200, z1, x, 0, z1],
];

function casingPlayback(height: number, perspective: CombatPerspective = 'world') {
  const combat = new CombatEffectsRenderer();
  combat.setEvents([shot]);
  const world = batches(combat.world).casings;
  const viewmodel = batches(combat.viewmodel).casings;
  return { combat, geometry: world.geometry, at: (age: number, layer: CombatPerspective = 'world') => {
    combat.update({ ...frame, currentTick: shot.tick + age * frame.tickRate,
      povActorId: perspective === 'viewmodel' ? shot.actorId : null, viewmodelVisible: perspective === 'viewmodel',
      resolveAttachments(_shot, attachmentLayer, pose) {
        pose.hasShell = true;
        // The POV ejection is in eye space and must never be queried as a map point.
        pose.shell.set(attachmentLayer === 'viewmodel' ? 40 : 0, height, 0);
        pose.shellDirection.set(1, 0, 0);
        pose.shellFloorY = 0;
      },
    });
    const casings = layer === 'world' ? world : viewmodel;
    expect(casings.count).toBe(1);
    expect((layer === 'world' ? viewmodel : world).count).toBe(0);
    const matrix = new Matrix4();
    casings.getMatrixAt(0, matrix);
    return matrix;
  } };
}

function casingClearance(geometry: BufferGeometry, matrix: Matrix4, ground: (x: number) => number): number {
  const positions = geometry.getAttribute('position');
  const vertex = new Vector3();
  let clearance = Infinity;
  for (let i = 0; i < positions.count; i++) {
    vertex.fromBufferAttribute(positions, i).applyMatrix4(matrix);
    clearance = Math.min(clearance, vertex.y - ground(vertex.x));
  }
  return clearance;
}

it.each(['world', 'viewmodel'] as const)('uses world BVH contacts in the %s camera and indexes cached poses on seek and pause', (perspective) => {
  const { combat, at } = casingPlayback(8, perspective);
  const query = casingMap(...casingTread(0, 200, 0), ...casingRiser(108, 0, 30));
  const resolveCollision = vi.fn(query.resolveCollision);
  combat.setSurfaceQuery({ ...query, resolveCollision });
  const forward = [0.07, 0.12, 0.22, 0.40, 1.31].map((age) => at(age).toArray());
  expect(forward[1]![12]).toBeLessThanOrEqual(8 - 1.2 + 0.001);
  expect(forward[2]![12]).toBeLessThan(forward[1]![12]);
  expect(resolveCollision.mock.calls.some(([point, , tick]) => point[0] > 6 && tick! > shot.tick)).toBe(true);
  const probes = resolveCollision.mock.calls.length;
  expect(at(0.40).toArray()).toEqual(forward[3]);
  expect(at(0.12).toArray()).toEqual(forward[1]);
  expect(at(0.12).toArray()).toEqual(forward[1]);
  expect(at(1.31).toArray()).toEqual(forward[4]);
  expect(resolveCollision).toHaveBeenCalledTimes(probes);
  combat.setEvents([shot]);
  expect(at(1.31).toArray()).toEqual(forward[4]);
  expect(at(0.12).toArray()).toEqual(forward[1]);
  expect(resolveCollision).toHaveBeenCalledTimes(2 * probes);
  combat.setSurfaceQuery(null);
  expect(at(0.22, perspective).elements[12]).toBeGreaterThan(perspective === 'world' ? 8 : 40);
  combat.dispose();
});

it('tumbles down real BVH stairs and settles with the side of its cylinder on the lower tread', () => {
  const { combat, geometry, at } = casingPlayback(8);
  const query = casingMap(...casingTread(0, 112, 5), ...casingRiser(112, 2, 5),
    ...casingTread(112, 116, 2), ...casingRiser(116, 0, 2), ...casingTread(116, 200, 0));
  const sampleGround = vi.fn(query.sampleGround);
  combat.setSurfaceQuery({ ...query, sampleGround });
  const poses = Array.from({ length: 211 }, (_, i) => at(i / 120));
  expect(poses.some(({ elements }) => elements[12] > 12 && elements[12] < 16)).toBe(true);
  const stairHeight = (x: number) => x < 12 ? 5 : x < 16 ? 2 : 0;
  for (const pose of poses) expect(casingClearance(geometry, pose, stairHeight)).toBeGreaterThanOrEqual(-0.001);
  const settled = poses.at(-1)!;
  expect(settled.elements[12]).toBeGreaterThan(16);
  expect(settled.elements[5]).toBeCloseTo(0, 5);
  expect(casingClearance(geometry, settled, stairHeight)).toBeCloseTo(0, 5);
  expect(at(1.75).toArray()).toEqual(settled.toArray());
  expect(sampleGround).toHaveBeenCalled();
  combat.dispose();
});

it('seats the casing on its side along the real BVH ramp normal', () => {
  const { combat, geometry, at } = casingPlayback(25);
  const query = casingMap([0, 0, 0, 200, 0, 40, 0, 200, 0], [200, 0, 40, 200, 200, 40, 0, 200, 0]);
  combat.setSurfaceQuery(query);
  const settled = at(1.75);
  const axis = new Vector3(0, 1, 0).transformDirection(settled);
  expect(axis.dot(new Vector3(-0.2, 1, 0))).toBeCloseTo(0, 5);
  expect(casingClearance(geometry, settled, (x) => 20 + x * 0.2)).toBeCloseTo(0, 5);
  combat.dispose();
});

it('keeps rifle bounce on the posed world muzzle and expires it by replay age', () => {
  const combat = new CombatEffectsRenderer();
  combat.setEvents([shot]);
  const { uDynamicPointCount, uDynamicPointPosRadius, uDynamicPointColorIntensity } = combat.pointLights;
  combat.update(frame);
  const worldLight = uDynamicPointPosRadius.value[0]!.clone();
  const worldIntensity = uDynamicPointColorIntensity.value[0]!.w;
  expect(worldLight.y).toBeGreaterThan(60);
  expect(worldLight.z).toBeGreaterThan(-30);
  expect(worldIntensity).toBeGreaterThan(5.2);
  const pov = { ...frame, povActorId: 'alpha', viewmodelVisible: true };
  combat.update(pov);
  expect(uDynamicPointPosRadius.value[0]!.x).toBe(worldLight.x);
  expect(uDynamicPointColorIntensity.value[0]!.w).toBeGreaterThan(worldIntensity);
  combat.update({ ...pov, currentTick: 68.2 });
  expect(uDynamicPointCount.value).toBe(0);
  combat.dispose();
});

it('selects nearest light slots, clears stale slots, and reuses their backing values', () => {
  const combat = new CombatEffectsRenderer();
  const lights = combat.pointLights.uDynamicPointPosRadius.value;
  const first = lights[0];
  combat.setEvents([52, 46, 43, 50, 47, 42].map((id) => ({ ...shot, id })));
  combat.update(frame);
  expect(lights.map((position) => position.x)).toEqual([0, 1, 4, 5]);
  combat.update({ ...frame, currentTick: 70 });
  expect(lights.map(({ w }) => w)).toEqual([0, 0, 0, 0]);
  expect(lights[0]).toBe(first);
  combat.dispose();
});

it('gates surface sparks and helmet dinks on evidence, and emits directional hitgroup spray', () => {
  const combat = new CombatEffectsRenderer();
  const { additive, alpha } = batches(combat.world);
  const point = new Vector3(0, 20, -70);
  const direction = new Vector3(0, 0, -1);
  combat.setEvents([
    { kind: 'impact', id: 3, tick: 64, point, normal: direction },
    { kind: 'hit', id: 2, tick: 64, victimFeet: new Vector3(), direction, hitgroup: 'head', duck: 0.5, helmetDink: true },
  ]);
  combat.update({ ...frame, currentTick: 66 });
  expect(kinds(additive)).toEqual([8, 4, 4, 4, 4, 4, 4, 4]);
  expect(kinds(alpha)).toEqual([5, 6, 6, 6, 6, 6, 6, 6, 7, 14]);
  expect(values(additive, 'startSize', 4)[1]).toBe(55);
  for (let i = 1; i < 8; i++) expect(values(alpha, 'startSize', 4)[i * 4 + 2]).toBeLessThan(0);
  combat.setEvents([{ kind: 'impact', id: 5, tick: 64, point, normal: direction, surface: 'metal' }]);
  combat.update(frame);
  expect(kinds(additive)).toEqual(Array.from({ length: 8 }, () => 4));
  combat.dispose();
});

it('preserves contacted wood and explicit trace material without creating unconfirmed contacts', () => {
  const frames: ReplayFrameRecord[] = [{ tick: 64, players: [], projectiles: [], bomb: null }];
  const trace: CombatBulletTrace = { tick: 64, start: [0, 12, 20], end: [40, 8, 10] };
  const query: WorldSurfaceQuery = { ground: () => null,
    trace: () => ({ position: trace.end, normal: [-1, 0, 0], material: 'wood' }) };
  const impact = (hit: CombatBulletTrace, surface: WorldSurfaceQuery | null) =>
    replayCombatEvents(frames, [hit], undefined, surface).find((event) => event.kind === 'impact');
  expect(impact(trace, query)).toMatchObject({ surface: 'wood', point: new Vector3(40, 10, -8) });
  expect(impact({ ...trace, surface: 'glass' }, query)?.surface).toBe('glass');
  expect(impact({ ...trace, surface: 'water' }, null)).toBeUndefined();
  expect(impact(trace, { ...query, trace: () => null })).toBeUndefined();
});

function impactBurst(surface: CombatSurface) {
  const combat = new CombatEffectsRenderer();
  combat.setNativeSprites(nativeSpriteFixture());
  const { additive, alpha } = batches(combat.world);
  const impact: CombatImpact = { kind: 'impact', id: 5, tick: 64, point: new Vector3(0, 20, -70),
    normal: new Vector3(0, 1, 0), direction: new Vector3(1, -0.1, 0), surface };
  combat.setEvents([impact]);
  const snapshot = () => [additive, alpha].map((batch) => [
    ...values(batch, 'startSize', 4), ...values(batch, 'endAngle', 4), ...values(batch, 'tint', 4)]);
  combat.update({ ...frame, currentTick: 66 });
  const before = snapshot();
  const expectSeekRestoresBurst = () => {
    combat.update({ ...frame, currentTick: 96 });
    expect(snapshot()).toEqual([[], []]);
    combat.update({ ...frame, currentTick: 66 });
    expect(snapshot()).toEqual(before);
  };
  return { combat, additive, alpha, expectSeekRestoresBurst };
}

it.each([
  ['concrete', 0, [9, 9, 9, 9, 5]],
  ['dirt', 0, [9, 9, 9, 5]],
  ['wood', 0, [10, 10, 10, 10, 10, 10, 10, 5]],
  ['metal', 8, [5]],
  ['glass', 0, Array(9).fill(11)],
  ['water', 0, [...Array(11).fill(12), 13]],
] satisfies [CombatSurface, number, number[]][])('renders the %s burst deterministically', (surface, sparkCount, shapes) => {
  const { combat, additive, alpha, expectSeekRestoresBurst } = impactBurst(surface);
  expect(kinds(alpha)).toEqual(shapes);
  expect(kinds(additive)).toEqual(Array(sparkCount).fill(4));
  expectSeekRestoresBurst();
  combat.dispose();
});

it('angles the metal sparks and draws them in the spark style', () => {
  const { combat, additive } = impactBurst('metal');
  expect(values(additive, 'endAngle', 4)[0]).toBeGreaterThan(0);
  expect(values(additive, 'style', 2)[1]).toBe(4);
  combat.dispose();
});

it('grows the water ring after the splash and seeks back to the same burst', () => {
  const { combat, alpha, expectSeekRestoresBurst } = impactBurst('water');
  const ring = values(alpha, 'startSize', 4).at(-1)!;
  combat.update({ ...frame, currentTick: 72 });
  expect(values(alpha, 'startSize', 4).at(-1)).toBeGreaterThan(ring);
  expect(values(alpha, 'endAngle', 4).at(-3)! - values(alpha, 'startSize', 4).at(-3)!).toBeCloseTo(1);
  expectSeekRestoresBurst();
  combat.dispose();
});

it('recreates identical instance data after backward and forward seeks and clears it on a cut', () => {
  const combat = new CombatEffectsRenderer();
  const { additive, alpha, casings } = batches(combat.world);
  const snapshot = () => ({
    additive: values(additive, 'startSize', 4), alpha: values(alpha, 'tint', 4),
    casings: Array.from(casings.instanceMatrix.array.slice(0, casings.count * 16)),
    lights: combat.pointLights.uDynamicPointPosRadius.value.map((value) => value.toArray()),
  });
  combat.setEvents([shot]);
  combat.update({ ...frame, currentTick: 65.5 });
  const baseline = snapshot();
  combat.update({ ...frame, currentTick: 91 });
  combat.update({ ...frame, currentTick: 63.9 });
  expect(casings.count).toBe(0);
  combat.update({ ...frame, currentTick: 65.5 });
  expect(snapshot()).toEqual(baseline);
  combat.setEvents([]);
  expect(snapshot()).toEqual({ additive: [], alpha: [], casings: [], lights: Array.from({ length: 4 }, () => [0, 0, 0, 0]) });
  combat.dispose();
});

it('caps submission and lets the additive bloom group share depth-aware pooled buffers', () => {
  const combat = new CombatEffectsRenderer();
  const world = batches(combat.world);
  const depth = new Texture();
  const smoke = new Texture();
  combat.setOcclusion('world', { opaqueDepth: depth, smoke });
  const bloom = combat.worldBloom.children[0] as Mesh<InstancedBufferGeometry, NodeMaterial>;
  expect(bloom.geometry).toBe(world.additive);
  expect(bloom.material.isNodeMaterial).toBe(true);
  expect(combat.getOcclusion('world')).toEqual({ opaqueDepth: depth, smoke });
  const resolve = vi.fn(attachments);
  combat.setEvents(Array.from({ length: 1200 }, (_, id) => ({ ...shot, id })));
  combat.update({ ...frame, currentTick: 66.8, resolveAttachments: resolve });
  expect(world.additive.instanceCount).toBe(384);
  expect(world.alpha.instanceCount).toBe(192);
  expect(world.casings.count).toBe(96);
  expect(resolve).toHaveBeenCalledTimes(256);
  const disposed = vi.fn();
  bloom.geometry.addEventListener('dispose', disposed);
  bloom.material.addEventListener('dispose', disposed);
  combat.dispose();
  expect(disposed).toHaveBeenCalledTimes(2);
});

it('compiles combat billboards, brass casings, and tslEvaluateDynamicPointLights via WGSLNodeBuilder', () => {
  const combat = new CombatEffectsRenderer();
  const canvas = { width: 1, height: 1, style: {} } as unknown as HTMLCanvasElement;
  const renderer = new WebGPURenderer({ canvas });
  const internal = renderer as unknown as {
    backend: { renderer: WebGPURenderer; device: { limits: { maxUniformBufferBindingSize: number; maxStorageBufferBindingSize: number } } };
    hasFeature(name: string): boolean;
  };
  internal.backend.renderer = renderer;
  internal.backend.device = {
    limits: { maxUniformBufferBindingSize: 65536, maxStorageBufferBindingSize: 134217728 },
  };
  internal.hasFeature = () => false;
  const camera = new PerspectiveCamera();

  for (const child of combat.world.children) {
    const builder = new WGSLNodeBuilder(child, renderer) as unknown as {
      camera: PerspectiveCamera;
      build(): void;
      vertexShader: string;
      fragmentShader: string;
    };
    builder.camera = camera;
    builder.build();
    expect(builder.vertexShader).toContain('@vertex');
    expect(builder.fragmentShader).toContain('@fragment');
  }

  const lightMat = new MeshBasicNodeMaterial();
  lightMat.fragmentNode = Fn(() => {
    const lit = tslEvaluateDynamicPointLights(positionWorld, normalWorld, combat.pointLights);
    return vec4(lit, 1.0);
  })();
  const lightMesh = new Mesh(new BoxGeometry(1, 1, 1), lightMat);
  const lightBuilder = new WGSLNodeBuilder(lightMesh, renderer) as unknown as {
    camera: PerspectiveCamera;
    build(): void;
    fragmentShader: string;
  };
  lightBuilder.camera = camera;
  lightBuilder.build();
  expect(lightBuilder.fragmentShader).toContain('0.002');

  lightMesh.geometry.dispose();
  lightMat.dispose();
  combat.dispose();
});
