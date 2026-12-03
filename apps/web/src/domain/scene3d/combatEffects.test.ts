import { InstancedBufferGeometry, InstancedMesh, Mesh, RawShaderMaterial, Texture, Vector3, type CompressedTexture, type Group } from 'three';
import { expect, it, vi } from 'vitest';

import { nativeSpriteFixture } from '../../data/utilitySprites.fixture';
import {
  CombatEffectsRenderer, combatShotHasTracer, sampleCombatCasing,
  type CombatAttachmentPose, type CombatFrame, type CombatPerspective, type CombatShot,
} from './combatEffects';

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

it('resolves separate posed 1P and 3P layers while keeping POV bounce lights in world space', () => {
  const combat = new CombatEffectsRenderer();
  const resolve = vi.fn(attachments);
  combat.setEvents([{ ...shot, secondary: true }]);
  combat.update({ ...frame, resolveAttachments: resolve });
  const world = batches(combat.world);
  const pov = batches(combat.viewmodel);
  expect(kinds(world.additive)).toEqual([0, 1, 3]);
  expect(kinds(world.alpha)).toEqual([2]);
  expect(world.casings.count).toBe(1);
  const worldFlashSize = values(world.additive, 'startSize', 4).slice(0, 8);
  const worldFlashTint = values(world.additive, 'tint', 4).slice(0, 8);
  expect(pov.additive.instanceCount).toBe(0);
  expect(resolve.mock.calls[0]![0].secondary).toBe(true);
  expect(resolve.mock.calls[0]![0].tick).toBe(64);
  combat.update({ ...frame, resolveAttachments: resolve, povActorId: 'alpha', viewmodelVisible: true });
  expect(kinds(world.additive)).toEqual([3]);
  expect(kinds(pov.additive)).toEqual([0, 1]);
  expect(kinds(pov.alpha)).toEqual([2]);
  const povFlashSize = values(pov.additive, 'startSize', 4);
  const povFlashTint = values(pov.additive, 'tint', 4);
  for (const i of [0, 4]) {
    expect(povFlashSize[i + 3]).toBeCloseTo(worldFlashSize[i + 3]! * 0.55);
    expect(povFlashTint[i]! * povFlashTint[i + 3]!).toBeLessThan(worldFlashTint[i]! * worldFlashTint[i + 3]! * 0.5);
  }
  expect(pov.casings.count).toBe(1);
  expect(values(pov.additive, 'startSize', 4)[0]).toBe(4);
  expect(combat.pointLights.uDynamicPointPosRadius.value[0]!.x).toBe(0);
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
  expect(kinds(additive)).toEqual([3]);
  expect(values(additive, 'endAngle', 4).at(-2)).toBeLessThan(initial);
  expect(values(additive, 'startSize', 4)[2]).toBeLessThan(0);
  combat.update({ ...frame, currentTick: 72 });
  expect(kinds(additive)).toEqual([]);
  combat.dispose();
});

it('uses authored frame crops and advances the shared muzzle sheet by replay shot age', () => {
  const combat = new CombatEffectsRenderer();
  const bundle = nativeSpriteFixture();
  combat.setNativeSprites(bundle);
  combat.setEvents([shot]);
  const { additive } = batches(combat.world);
  const pov = batches(combat.viewmodel);
  const bloom = combat.worldBloom.children[0] as Mesh<InstancedBufferGeometry, RawShaderMaterial>;
  const textures = bloom.material.uniforms['spriteMaps']!.value as CompressedTexture[];
  expect(textures[0]!.mipmaps[0]).toBe(bundle.native.sheets.muzzleFire.texture.mips[0]);
  combat.update(frame);
  expect(values(additive, 'spriteRect', 4).slice(0, 4)).toEqual([0, 0, 0.25, 0.5]);
  expect(values(additive, 'spriteBounds', 4).slice(0, 4)).toEqual([0, 0, 0.5, 1]);
  combat.update({ ...frame, currentTick: 66, povActorId: 'alpha', viewmodelVisible: true });
  expect(values(pov.additive, 'spriteRect', 4).slice(0, 4)).toEqual([0.5, 0, 1, 0.5]);
  combat.update(frame);
  expect(values(additive, 'spriteRect', 4).slice(0, 4)).toEqual([0, 0, 0.25, 0.5]);
  const disposed = vi.fn();
  textures[0]!.addEventListener('dispose', disposed);
  combat.setNativeSprites(bundle);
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
  expect(kinds(alpha)).toEqual([2]);
  const suppressedSize = values(additive, 'startSize', 4)[3]!;
  const suppressedLight = combat.pointLights.uDynamicPointColorIntensity.value[0]!.w;
  combat.setEvents([{ ...shot, weaponItem: 9 }]);
  combat.update(frame);
  expect(kinds(additive)).toEqual([0, 1, 3]);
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
    { kind: 'impact', id: 3, tick: 64, point, normal: direction, surface: 'unknown' },
    { kind: 'hit', id: 2, tick: 64, victimFeet: new Vector3(), direction, hitgroup: 'head', duck: 0.5, helmetDink: true },
  ]);
  combat.update({ ...frame, currentTick: 66 });
  expect(kinds(additive)).toEqual([8, 4, 4, 4, 4, 4, 4, 4]);
  expect(kinds(alpha)).toEqual([5, 6, 6, 6, 6, 6, 6, 6, 7]);
  expect(values(additive, 'startSize', 4)[1]).toBe(55);
  for (let i = 1; i < 8; i++) expect(values(alpha, 'startSize', 4)[i * 4 + 2]).toBeLessThan(0);
  combat.setEvents([{ kind: 'impact', id: 5, tick: 64, point, normal: direction, surface: 'metal' }]);
  combat.update(frame);
  expect(kinds(additive)).toEqual(Array.from({ length: 8 }, () => 4));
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
  const bloom = combat.worldBloom.children[0] as Mesh<InstancedBufferGeometry, RawShaderMaterial>;
  expect(bloom.geometry).toBe(world.additive);
  expect(bloom.material.uniforms['opaqueDepth']!.value).toBe(depth);
  expect(bloom.material.uniforms['smoke']!.value).toBe(smoke);
  const resolve = vi.fn(attachments);
  combat.setEvents(Array.from({ length: 1200 }, (_, id) => ({ ...shot, id })));
  combat.update({ ...frame, resolveAttachments: resolve });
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
