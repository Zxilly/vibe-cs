import { readFileSync } from 'node:fs';
import { describe, expect, it, vi } from 'vitest';
import {
  BoxGeometry,
  type CompressedTexture,
  InstancedBufferAttribute,
  InstancedBufferGeometry,
  Mesh,
  Object3D,
  PerspectiveCamera,
  PlaneGeometry,
  Vector3,
} from 'three';
import { type NodeMaterial, WGSLNodeBuilder, WebGPURenderer } from 'three/webgpu';

import { fixedSmoke } from '../../test/fixtures/smokeField';
import { nativeSpriteFixture } from '../../data/utilitySprites.fixture';
import type { MapActorLighting, MapLighting } from '../../data/mapSceneBinary';
import { readUtilitySprites, type UtilitySpriteAtlas } from '../../data/utilitySpriteBinary';
import type { ReplayProjectileRecord } from '../../shared/desktop/dto';
import { molotovSiteBirths } from './groundFireLayout';
import { fireGlows, flamePositions, groundFireSheets } from './groundFireSprites';
import { incendiaryHeading } from './incendiaryFlames';
import { seedOf } from './utilityParticles';
import { PlayerFigures } from './playerFigures';
import { SMOKE_EDGE, SmokeRiseCache } from './smokeGrid';
import { sampleSmokeField } from './smokeField';
import type { SmokeVolume } from './smokeVolume';
import { MixedResolutionSmoke } from './mixedResolutionSmoke';
import {
  effectParts, explosionGlows, flashGlows, grenadeSpin, smokeEnvelope, smokeLayout, smokePuffs,
  UtilityEffects,
} from './utilityEffects';
import { utilityLook } from './utilityLook';

const RATE = 64;
const record = (overrides: Partial<ReplayProjectileRecord>): ReplayProjectileRecord => ({
  id: 'effect:smoke:7', kind: 'smoke', owner_id: null, phase: 'effect', start_tick: 1_000, end_tick: 1_000 + 18 * RATE,
  position: [100, 200, 30], active: true, radius: 144, masks_vision: true, flames: [], ...overrides,
});
const at = (seconds: number) => 1_000 + seconds * RATE;
// oxlint-disable-next-line typescript/no-unsafe-class-instance-assignment -- getObjectsByProperty('type', 'Mesh') returns only the instanced meshes UtilityEffects builds, typed as Object3D
const meshes = (effects: UtilityEffects) => effects.root.getObjectsByProperty('type', 'Mesh') as Mesh<InstancedBufferGeometry>[];

const clouds = (effects: UtilityEffects) => [...effects.smokeInputs.clouds];
function cloudRecord(cloud: SmokeVolume): Float32Array {
  const data = new Float32Array(192);
  cloud.writeRecord(data, 0, new Vector3());
  return data;
}

describe('utility looks', () => {
  it('names every kind the parser sends, events included', () => {
    expect(['smoke', 'smoke_event', 'inferno', 'inferno_event', 'molotov', 'he', 'he_event', 'flash_event', 'decoy', 'grenade'].map(utilityLook))
      .toEqual(['smoke', 'smoke', 'fire', 'fire', 'fire', 'he', 'he', 'flash', 'decoy', null]);
  });
});

it('maps the authored flash card into the calibrated replay footprint', () => {
  const flash = record({ kind: 'flash_event', end_tick: at(0.3) });
  const profile = {
    life: [0.25, 0.25], radius: [256, 256], alpha: [1, 1], renderTint: [226, 244, 255], fadeOut: [1, 1],
  } as const;
  const baseline = flashGlows(flash, at(0.1), RATE);
  expect(flashGlows(flash, at(0.1), RATE, profile)).toEqual(baseline);
  const changed = flashGlows(flash, at(0.1), RATE, { ...profile, radius: [128, 128], alpha: [0.5, 0.5] });
  expect(changed.map(({ width }) => width)).toEqual(baseline.map(({ width }) => width * 0.5));
  expect(changed.map(({ intensity }) => intensity)).toEqual(baseline.map(({ intensity }) => intensity * 0.5));
});

describe('installed utility sprites', () => {
  const snapshot = { count: 1, positions: Float32Array.of(0, 0, 0), normals: Float32Array.of(1, 0, 0), radii: Float32Array.of(1) };
  const spriteTexture = { encoding: 'bc3', mips: [{ width: 4, height: 4, data: new Uint8Array(16) }] } as const;
  const spriteSheet = { texture: spriteTexture,
    sequences: [{ id: 0, clamp: false, totalTime: 1, frames: [{ duration: 1, cropped: [0, 0, 1, 1], uncropped: [0, 0, 1, 1] }] }] } as const;
  const atlas: UtilitySpriteAtlas = {
    native: nativeSpriteFixture().native,
    smokeDither: null,
    flashSprite: null,
    smokeNoise: { edge: 1, data: Uint8Array.of(19, 38) },
    incendiaryGas: spriteSheet,
    ctIgnitionBurst: spriteSheet,
    fireEdge: snapshot, fireFiller: { ...snapshot, opacity: Float32Array.of(1), scratch: Float32Array.of(10) },
    texture: { encoding: 'bc3', mips: [{ width: 4, height: 4, data: new Uint8Array(16) }] },
    heFlare: { encoding: 'bc3', mips: [{ width: 4, height: 4, data: new Uint8Array(16) }] },
    heLens: spriteTexture,
    heFireballSmoke: spriteSheet,
    heFireballHeat: spriteSheet,
    heFireballFlame: spriteSheet,
    molotovCenter: { texture: { encoding: 'bc3', mips: [{ width: 4, height: 4, data: new Uint8Array(16) }] },
      sequences: [{ id: 0, clamp: false, totalTime: 1, frames: [{ duration: 1, cropped: [0, 0, 1, 1], uncropped: [0, 0, 1, 1] }] }] },
    molotovOutline: { texture: { encoding: 'bc3', mips: [{ width: 4, height: 4, data: new Uint8Array(16) }] },
      sequences: [{ id: 0, clamp: false, totalTime: 1, frames: [{ duration: 1, cropped: [0, 0, 1, 1], uncropped: [0, 0, 1, 1] }] }] },
    incendiaryOutline: { texture: { encoding: 'bc6h', mips: [{ width: 4, height: 4, data: new Uint8Array(16) }] },
      sequences: [{ id: 0, clamp: false, totalTime: 1, frames: [{ duration: 1, cropped: [0, 0, 1, 1], uncropped: [0, 0, 1, 1] }] }] },
    sequences: Array.from({ length: 4 }, (_, id) => ({
      id, clamp: true, totalTime: 3, frames: [0, 1].map((frame) => ({
        duration: frame + 1, cropped: [id / 4 + 0.01, frame / 2 + 0.1, (id + 1) / 4 - 0.01, (frame + 1) / 2 - 0.05] as const,
        uncropped: [id / 4, frame / 2, (id + 1) / 4, (frame + 1) / 2] as const,
      })),
    })),
  };

  it('emits six incendiary ignition cards from the start tick and shares their atlas with effects bloom', () => {
    const effects = new UtilityEffects(() => new Object3D());
    effects.setUtilitySprites(atlas);
    const fire = record({ kind: 'incendiary', start_tick: 82_187, end_tick: 82_635 });
    const sheets = groundFireSheets(atlas, true);
    const burst = (tick: number) => fireGlows(fire, tick, RATE, sheets).filter(({ kind }) => kind === 'ctIgnitionBurst');
    expect(burst(82_186)).toEqual([]);
    const start = burst(82_187);
    expect(start).toHaveLength(6);
    const early = burst(82_230);
    expect(early).toHaveLength(6);
    expect(early.every(({ position, width }, i) => position[2] > fire.position[2] && width > start[i]!.width)).toBe(true);
    const fading = burst(82_270);
    expect(fading).toHaveLength(6);
    expect(fading.every(({ intensity }) => intensity > 0 && intensity < early[0]!.intensity)).toBe(true);
    expect(burst(82_293)).toEqual([]);
    expect(burst(82_300)).toEqual([]);
    expect(burst(82_460)).toEqual([]);
    expect(burst(82_230)).toEqual(early);
    expect(fireGlows({ ...fire, kind: 'molotov' }, 82_230, RATE, sheets).some(({ kind }) => kind === 'ctIgnitionBurst')).toBe(false);

    effects.update([fire], 82_230, RATE);
    const mesh = meshes(effects).find((item) => item.geometry.hasAttribute('fireCropped'))!;
    const bloom = effects.bloomScene.children[0] as Mesh<InstancedBufferGeometry, NodeMaterial>;
    expect(bloom.geometry).toBe(mesh.geometry);
    expect(bloom.material).not.toBe(mesh.material);
    expect((effects.spriteTextures.ignitionBurst as CompressedTexture).mipmaps[0]!.data).toBe(atlas.ctIgnitionBurst.texture.mips[0]!.data);
    const shape = mesh.geometry.getAttribute('glowShape');
    expect(Array.from({ length: mesh.geometry.instanceCount }, (_, index) => shape.getZ(index)).filter((kind) => kind === 0.375)).toHaveLength(6);
    effects.dispose();
  });

  it('uses the same thrower’s last flight sample for the incendiary heading', () => {
    const fire = record({ kind: 'incendiary', owner_id: 'thrower', position: [252, -1490, -174] });
    const flight = { ...fire, phase: 'flying' as const, position: [206, -1455, -150] as [number, number, number] };
    const wrongOwner = { ...flight, owner_id: 'other', position: fire.position };
    const prior = { tick: fire.start_tick - 8, projectiles: [wrongOwner, flight], players: [], bomb: null };
    expect(incendiaryHeading([prior], fire, RATE)).toBeCloseTo(Math.atan2(-35, 46));
    expect(incendiaryHeading([{ ...prior, tick: fire.start_tick - RATE }], fire, RATE)).toBe(0);
  });

  const fireSheets = (kind: 'molotov' | 'incendiary') => {
    const effects = new UtilityEffects(() => new Object3D());
    const fire = record({ kind, end_tick: at(7), flames: [[60, 40, -168], [80, 20, -223]] });
    const sample = (seconds: number) => {
      effects.update([fire], at(seconds), RATE);
      const mesh = meshes(effects).find((item) => item.geometry.hasAttribute('glowShape'))!;
      const shape = mesh.geometry.getAttribute('glowShape');
      return { material: mesh.material as NodeMaterial, kinds: Array.from({ length: mesh.geometry.instanceCount }, (_, i) => shape.getZ(i)) };
    };
    effects.setUtilitySprites(atlas);
    return { effects, sample };
  };

  it('binds the incendiary gas sheet and emits the incendiary-only glow shapes', () => {
    const { effects, sample } = fireSheets('incendiary');
    const first = sample(3);
    expect((effects.spriteTextures.incendiaryGas as CompressedTexture).mipmaps[0]!.data).toBe(atlas.incendiaryGas.texture.mips[0]!.data);
    expect(first.kinds).toContain(0.25);
    expect(first.kinds).toContain(-0.5);
    effects.dispose();
  });

  it.each(['molotov', 'incendiary'] as const)('draws both %s sheets and restores the same trails on seek', (kind) => {
    const { effects, sample } = fireSheets(kind);
    const first = sample(3);
    const source = kind === 'molotov' ? atlas.molotovOutline : atlas.incendiaryOutline;
    const outlineTex = (kind === 'molotov' ? effects.spriteTextures.molotovOutline : effects.spriteTextures.incendiaryOutline) as CompressedTexture;
    expect(outlineTex.mipmaps[0]!.data).toBe(source.texture.mips[0]!.data);
    expect(first.kinds).toContain(-2);
    expect(first.kinds.includes(0)).toBe(kind === 'molotov');
    expect(Array.from({ length: 20 }, (_, i) => sample(5.8 + i / 32).kinds).flat()).toContain(-1);
    expect(sample(3).kinds).toEqual(first.kinds);

    effects.setUtilitySprites(null);
    expect(sample(3).kinds).toContain(-3);
    effects.setUtilitySprites(atlas, false);
    const limited = sample(3);
    expect(limited.kinds).toContain(kind === 'incendiary' ? -3 : -2);
    expect(limited.kinds).toContain(kind === 'incendiary' ? 0.25 : 0);
    effects.setUtilitySprites(atlas, true);
    expect(sample(3).kinds).toEqual(first.kinds);
    effects.dispose();
  });

  it('emits the incendiary warm sheets from the fire origin independently of the filler count', () => {
    const fire = record({ kind: 'incendiary', end_tick: at(5), flames: [[100, 200, 30]] });
    const sheets = groundFireSheets(atlas, true);
    const warm = (projectile: ReplayProjectileRecord, seconds: number) => fireGlows(projectile, at(seconds), RATE, sheets)
      .filter(({ kind }) => kind === 'incendiaryFlame' || kind === 'incendiaryGas');
    expect(warm(fire, 0)).toEqual([]);
    expect(warm(fire, 0.25).map(({ kind }) => kind)).toEqual(['incendiaryFlame', 'incendiaryFlame']);
    const mature = warm(fire, 2);
    expect(mature.some(({ kind }) => kind === 'incendiaryGas')).toBe(true);
    expect(warm({ ...fire, flames: [...fire.flames, [250, 100, 65]] }, 2)).toEqual(mature);
    expect(warm(fire, 7)).toEqual([]);
    expect(warm(fire, 2)).toEqual(mature);
  });

  it('keeps the incendiary contact first and reorders cards when the paused camera turns', () => {
    const effects = new UtilityEffects(() => new Object3D());
    effects.setUtilitySprites(atlas);
    const fire = record({ kind: 'incendiary', end_tick: at(7), flames: [[60, 40, -168], [80, 20, -168]] });
    effects.update([fire], at(3), RATE);
    const camera = new PerspectiveCamera();
    const mesh = meshes(effects).find(({ geometry }) => geometry.hasAttribute('glowCentre'))!;
    for (const direction of [1, -1]) {
      camera.lookAt(direction, 0, 0);
      effects.prepare(camera);
      const { geometry } = mesh;
      expect(geometry.getAttribute('glowShape').getZ(0)).toBe(2);
      const centres = geometry.getAttribute('glowCentre');
      const depths = Array.from({ length: geometry.instanceCount - 1 }, (_, i) => direction * centres.getX(i + 1));
      expect(depths.length).toBeGreaterThan(6);
      expect(depths).toEqual(depths.toSorted((a, b) => b - a));
    }
    effects.dispose();
  });

  it.each(['molotov', 'incendiary'] as const)('shares the %s atlas and resized instance buffer with the isolated bloom scene', (kind) => {
    const effects = new UtilityEffects(() => new Object3D());
    const camera = new PerspectiveCamera(70, 1, 1, 4000);
    camera.position.set(0, 60, 300);
    camera.lookAt(100, 30, -200);
    const fire = record({ kind, end_tick: at(7), flames: [[100, 200, 30]] });
    effects.setUtilitySprites(atlas);
    effects.update([fire], at(3), RATE);
    expect(effects.hasVisibleBloom(camera)).toBe(true);
    const bloom = effects.bloomScene.children[0] as Mesh<InstancedBufferGeometry, NodeMaterial>;
    const source = meshes(effects).find((mesh) => mesh.geometry === bloom.geometry) as Mesh<InstancedBufferGeometry, NodeMaterial>;
    expect(bloom.material.isNodeMaterial).toBe(true);
    expect(source.material.isNodeMaterial).toBe(true);
    expect(bloom.material).not.toBe(source.material);
    const initial = bloom.geometry;
    const flames: [number, number, number][] = Array.from({ length: 60 }, (_, i) => [100 + i * 15, 200, 30]);
    effects.update([{ ...fire, flames }], at(3), RATE);
    expect(bloom.geometry).toBe(source.geometry);
    expect(bloom.geometry).not.toBe(initial);
    const dispose = vi.spyOn(bloom.geometry, 'dispose');
    effects.setUtilitySprites(null);
    effects.update([fire], at(3), RATE);
    expect(effects.hasVisibleBloom(camera)).toBe(false);
    effects.update([], at(4), RATE);
    expect(effects.bloomScene.children).toHaveLength(0);
    expect(dispose).toHaveBeenCalledTimes(1);
    effects.dispose();
  });

  it('binds the Rust sprite fixture to the Molotov material and its instanced frame rectangles', () => {
    const bytes = readFileSync(new URL('../../../../../crates/source-assets/tests/fixtures/utility_sprites.vspr', import.meta.url));
    const installed = readUtilitySprites(Uint8Array.from(bytes).buffer);
    const effects = new UtilityEffects(() => new Object3D());
    effects.setUtilitySprites(installed);
    effects.update([record({ kind: 'molotov', flames: [[100, 200, 30], [125, 220, 30]] })], at(2), RATE);
    const mesh = meshes(effects).find((item) => item.geometry.hasAttribute('fireCropped'))!;
    const material = mesh.material as NodeMaterial;
    expect(material.isNodeMaterial).toBe(true);
    expect((effects.spriteTextures.fireAtlas as CompressedTexture).mipmaps[0]!.data).toBe(installed.texture.mips[0]!.data);
    expect((effects.spriteTextures.molotovOutline as CompressedTexture).mipmaps[0]!.data).toBe(installed.molotovOutline.texture.mips[0]!.data);
    expect((effects.spriteTextures.molotovCenter as CompressedTexture).mipmaps[0]!.data).toBe(installed.molotovCenter.texture.mips[0]!.data);
    const index = Array.from({ length: mesh.geometry.instanceCount }, (_, i) => i)
      .find((i) => mesh.geometry.getAttribute('glowShape').getZ(i) === 0)!;
    const crop = mesh.geometry.getAttribute('fireCropped');
    expect([crop.getX(index), crop.getY(index), crop.getZ(index), crop.getW(index)])
      .toEqual(installed.sequences[0]!.frames[0]!.cropped);
    effects.dispose();
  });

  it('uses a separate HE texture, one seeded root flash, and the shorter brief fade inside smoke', () => {
    const he = record({ kind: 'he' });
    const sample = (seconds: number, cover = 0) => explosionGlows(he, at(seconds), RATE, cover, atlas);
    const find = (seconds: number, cover: number) => sample(seconds, cover).find(({ kind }) => kind === 'heFlare');
    const coreCount = (seconds: number, cover = 0) => sample(seconds, cover).filter(glow => glow.heFrames?.flame !== undefined).length;
    const open = find(0, 0)!;
    expect(open.position).toEqual(he.position);
    expect(open.width).toBeGreaterThanOrEqual(120);
    expect(open.width).toBeLessThan(180);
    expect(find(0.125, 0)!.intensity).toBeCloseTo(0.23816);
    expect(find(0.125, 1)!.intensity).toBeCloseTo(1 / 3);
    expect(find(0.1875, 1)).toBeUndefined();
    expect(find(0.1875, 0)!.intensity).toBeCloseTo(0.145);
    expect(find(0.25, 0)).toBeUndefined();
    expect(find(0, 0)).toEqual(open);
    expect(sample(0).find(({ kind }) => kind === 'heLens')).toMatchObject({ position: [100, 200, 40], cover: 0 });
    const lens = (seconds: number, cover = 0) => sample(seconds, cover).find(({ kind }) => kind === 'heLens');
    expect(lens(2 / RATE)!.width).toBeGreaterThan(lens(2 / RATE, 1)!.width);
    expect(lens(5 / RATE)!.color[2]).toBeLessThan(lens(2 / RATE)!.color[2]);
    expect(lens(0.218)).toBeDefined();
    expect(lens(0.221)).toBeUndefined();
    expect(lens(0.099, 1)).toBeDefined();
    expect(lens(0.101, 1)).toBeUndefined();
    expect([coreCount(0), coreCount(0.0625), coreCount(0.125), coreCount(0.125, 1)]).toEqual([1, 2, 3, 1]);
    const burst = sample(10 / RATE);
    sample(16 / RATE);
    expect(sample(10 / RATE)).toEqual(burst);

    const effects = new UtilityEffects(() => new Object3D());
    effects.setUtilitySprites(atlas);
    effects.update([he], at(0.0625), RATE);
    const mesh = meshes(effects).find((item) => item.geometry.hasAttribute('glowShape'))!;
    const material = mesh.material as NodeMaterial;
    expect(material.isNodeMaterial).toBe(true);
    expect(material.depthTest).toBe(false);
    const bloom = effects.bloomScene.children[0] as Mesh<InstancedBufferGeometry, NodeMaterial>;
    expect(bloom.material.isNodeMaterial).toBe(true);
    expect(bloom.material).not.toBe(material);
    expect(bloom.geometry).toBe(mesh.geometry);
    expect(bloom.visible).toBe(true);
    const flare = effects.spriteTextures.heFlare as CompressedTexture;
    expect(flare.mipmaps[0]!.data).toBe(atlas.heFlare.mips[0]!.data);
    const dispose = vi.spyOn(flare, 'dispose');
    const shapes = () => Array.from({ length: mesh.geometry.instanceCount }, (_, index) => mesh.geometry.getAttribute('glowShape').getZ(index));
    const initialShapes = shapes().toSorted((a, b) => a - b);
    expect(initialShapes).toEqual([3, 4, 5, 5, 5, 5, 5]);
    expect(mesh.geometry.hasAttribute('heSmokeCrop')).toBe(true);
    for (const [tex, sheet] of [
      [effects.spriteTextures.heHeat, atlas.heFireballHeat],
      [effects.spriteTextures.heFlame, atlas.heFireballFlame],
      [effects.spriteTextures.heSmoke, atlas.heFireballSmoke],
    ] as const) {
      expect((tex as CompressedTexture).mipmaps[0]!.data).toBe(sheet.texture.mips[0]!.data);
    }
    effects.update([he], at(0.25), RATE);
    expect(shapes()).toEqual([5, 5, 5, 5, 5, 5]);
    expect(bloom.visible).toBe(false);
    effects.update([he], at(0.0625), RATE);
    expect(shapes().toSorted((a, b) => a - b)).toEqual(initialShapes);
    expect(bloom.visible).toBe(true);
    effects.dispose();
    expect(dispose).toHaveBeenCalledExactlyOnceWith();
  });

  it('selects the brief HE emitters only inside the recorded core density', () => {
    const effects = new UtilityEffects(() => new Object3D());
    effects.setUtilitySprites(atlas);
    const cell = 16 * (1 + SMOKE_EDGE + SMOKE_EDGE ** 2);
    const cloud = record({ smoke_field: fixedSmoke([[cell, 1, 255]]) });
    const he = record({ id: 'effect:he:1', kind: 'he', position: [110, 210, 40], start_tick: at(4), end_tick: at(4) + 22 });
    const tick = at(4) + 16;
    const render = (records: readonly ReplayProjectileRecord[]) => {
      effects.update([...records, he], tick, RATE);
      return meshes(effects).find((mesh) => mesh.geometry.hasAttribute('heHeatRect'))!.geometry.instanceCount;
    };
    expect(render([])).toBe(6);
    expect(render([cloud])).toBe(4);
    expect(render([{ ...cloud, position: [-900, 0, 0] }])).toBe(6);
    expect(render([{ ...cloud, smoke_field: fixedSmoke([[0x8000 | cell, 1, 255]]) }])).toBe(6);
    effects.dispose();
  });

  it('keeps atlas frames anchored at each burning elevation and rewinds the same instance layer', () => {
    const effects = new UtilityEffects(() => new Object3D());
    effects.setUtilitySprites(atlas);
    const fire = record({ kind: 'inferno', flames: [[101, 200, 30], [170, 200, 88]] });
    const snapshot = (seconds: number) => {
      effects.update([fire], at(seconds), RATE);
      const mesh = meshes(effects).find((item) => item.geometry.hasAttribute('fireCropped'))!;
      const point = mesh.geometry.getAttribute('glowCentre');
      const shape = mesh.geometry.getAttribute('glowShape');
      const cropped = mesh.geometry.getAttribute('fireCropped');
      const uncropped = mesh.geometry.getAttribute('fireUncropped');
      const frames = Array.from({ length: mesh.geometry.instanceCount }, (_, index) => ({
        kind: shape.getZ(index), y: point.getY(index), u: cropped.getX(index), v: cropped.getY(index),
        untrimmedU: uncropped.getX(index), untrimmedV: uncropped.getY(index),
      })).filter(({ kind }) => kind === 0);
      return { frames, mesh, material: mesh.material as NodeMaterial };
    };
    const first = snapshot(2);
    expect(first.frames).toHaveLength(2);
    expect(first.frames[0]!.y).toBeCloseTo(6.30228, 4);
    expect(first.frames[1]!.y).toBeCloseTo(72.17266, 4);
    expect(first.frames.every(({ u, v, untrimmedU, untrimmedV }) => u > untrimmedU && v > untrimmedV && u < 0.75)).toBe(true);
    expect(first.material.isNodeMaterial).toBe(true);
    expect(first.material.depthTest).toBe(true);
    expect(first.material.depthWrite).toBe(false);
    const sampler = effects.spriteTextures.fireAtlas!;
    const dispose = vi.spyOn(sampler, 'dispose');
    effects.setUtilitySprites(atlas);
    expect(snapshot(2.41).frames).not.toEqual(first.frames);
    const rewind = snapshot(2);
    expect(rewind.mesh).toBe(first.mesh);
    expect(rewind.frames).toEqual(first.frames);
    expect(dispose).not.toHaveBeenCalled();
    effects.setUtilitySprites(null);
    expect(dispose).toHaveBeenCalledExactlyOnceWith();
    expect(snapshot(2).material).not.toBe(first.material);
    effects.dispose();
  });

  it('seeks Molotov births from each site and keeps both live primary cards in the overlap', () => {
    const lower: ReplayProjectileRecord['position'] = [101, 200, 30];
    const upper: ReplayProjectileRecord['position'] = [170, 200, 88];
    const initial = record({ kind: 'molotov', flames: [lower] });
    const spread = { ...initial, flames: [lower, upper] };
    const sheets = groundFireSheets(atlas, true);
    const starts = molotovSiteBirths([
      { tick: at(0), projectiles: [initial], players: [], bomb: null },
      { tick: at(2), projectiles: [spread], players: [], bomb: null },
    ], spread);
    const primaryAt = (seconds: number) => fireGlows(spread, at(seconds), RATE, sheets, starts)
      .filter(({ kind }) => kind === 'tongue');
    // Sample the lower site's overlap after its early playback ramp and
    // before the replay first reports the upper site.
    const overlap = 1.18;
    const living = primaryAt(overlap);
    expect(living).toHaveLength(2);
    expect(living.every(({ position, time }) => position[2] < 58 && time >= 0 && time < 1)).toBe(true);
    expect(primaryAt(0)).toEqual([]);
    expect(primaryAt(3.2).some(({ position }) => position[2] > 58)).toBe(true);
    expect(primaryAt(overlap)).toEqual(living);
  });
});

describe('smoke', () => {
  it('lays out the same puffs for the same id and different ones for another', () => {
    expect(smokeLayout(seedOf('a'))).toEqual(smokeLayout(seedOf('a')));
    expect(smokeLayout(seedOf('a'))).not.toEqual(smokeLayout(seedOf('b')));
    expect(smokePuffs(record({}), at(4.25), RATE)).toEqual(smokePuffs(record({}), at(4.25), RATE));
  });

  it('grows over the first second and thins over the last three', () => {
    expect(smokeEnvelope(0, 18).growth).toBe(0);
    expect(smokeEnvelope(0.5, 18).growth).toBeCloseTo(0.875);
    expect(smokeEnvelope(1, 18)).toEqual({ growth: 1, density: 1 });
    expect(smokeEnvelope(15, 18).density).toBe(1);
    expect(smokeEnvelope(16.5, 18).density).toBeCloseTo(0.5);
    expect(smokeEnvelope(18, 18).density).toBe(0);
    const extent = (seconds: number) => Math.max(...smokePuffs(record({}), at(seconds), RATE).map((puff) => Math.hypot(puff.position[0] - 100, puff.position[1] - 200) + puff.size));
    expect(extent(0.1)).toBeLessThan(extent(0.5));
    expect(extent(0.5)).toBeLessThan(extent(1));
    // Roughly the recorded radius across once grown.
    expect(extent(5)).toBeGreaterThan(144);
    expect(extent(5)).toBeLessThan(144 * 1.5);
    const alpha = (seconds: number) => Math.max(...smokePuffs(record({}), at(seconds), RATE).map((puff) => puff.alpha));
    expect(alpha(16.9)).toBeLessThan(alpha(15));
    expect(smokePuffs(record({}), at(18), RATE)).toEqual([]);
  });

  it('sits on the floor under the detonation point', () => {
    const puffs = smokePuffs(record({}), at(5), RATE);
    expect(puffs.every((puff) => puff.ground === 30 && puff.position[2] >= 30)).toBe(true);
    expect(Math.min(...puffs.map((puff) => puff.position[2] - puff.size))).toBeLessThan(30);
  });
});

describe('fire', () => {
  it('burns at each recorded flame', () => {
    const flames: [number, number, number][] = [[0, 0, 10], [60, 0, 10], [0, 60, 12]];
    const fire = record({ id: 'effect:inferno:1', kind: 'inferno', flames, radius: 150 });
    expect(flamePositions(fire)).toBe(flames);
    const tongues = fireGlows(fire, at(2), RATE).filter((glow) => glow.kind === 'tongue');
    expect(tongues).toHaveLength(12);
    for (const flame of flames) expect(tongues.filter((tongue) => Math.hypot(tongue.position[0] - flame[0], tongue.position[1] - flame[1]) <= 26)).toHaveLength(4);
  });

  it('lights each recorded elevation and merges nearby positions on the same floor', () => {
    const fire = record({ kind: 'inferno', flames: [[60, 40, -168], [80, 20, -223.001], [0, 40, -264], [40, 20, -224]] });
    const glows = fireGlows(fire, at(2), RATE).filter((glow) => glow.kind === 'ground');
    expect(glows.map(({ position, width }) => ({ position, width }))).toEqual([
      { position: [0, 40, -262.5], width: 80 },
      { position: [60, 20, -222.5], width: 100 },
      { position: [60, 40, -166.5], width: 80 },
    ]);
  });

  it('keeps one ground glow over a flat fire patch', () => {
    const fire = record({ id: 'effect:inferno:id:10:50', kind: 'inferno', flames: [[0, 0, 12], [60, 0, 12]] });
    const glows = fireGlows(fire, at(2), RATE).filter((glow) => glow.kind === 'ground');
    expect(glows).toEqual([expect.objectContaining({ position: [30, 0, 13.5], width: 110, seed: seedOf(fire.id) })]);
  });

  it('keeps a flame the same while another one dies', () => {
    const all: [number, number, number][] = [[0, 0, 0], [60, 0, 0], [0, 60, 0]];
    const tonguesAt = (flames: [number, number, number][]) => fireGlows(record({ kind: 'inferno', flames }), at(3), RATE).filter((glow) => glow.kind === 'tongue');
    expect(tonguesAt(all).slice(4)).toEqual(tonguesAt(all.slice(1)));
  });

  it('spreads eleven flames within 0.8 of the radius when only the event is known', () => {
    const fire = record({ id: 'effect:inferno_event:3', kind: 'inferno_event', radius: 150, position: [500, -500, 64] });
    const flames = flamePositions(fire);
    expect(flames).toHaveLength(11);
    expect(flames).toEqual(flamePositions(fire));
    expect(flames.every(([x, y, z]) => Math.hypot(x - 500, y + 500) <= 120 + 1e-9 && z === 64)).toBe(true);
    expect(new Set(flames.map(([x, y]) => `${Math.round(x)},${Math.round(y)}`)).size).toBe(11);
    expect(effectParts(fire, at(1), RATE).puffs).toEqual([]);
  });
});

describe('bursts', () => {
  it('uses the native flash lifetime even when the replay keeps the detonation active longer', () => {
    const flash = record({ id: 'effect:flash:1', kind: 'flash_event', end_tick: 1_000 + 29 });
    const glows = (seconds: number) => effectParts(flash, at(seconds), RATE).glows;
    expect(glows(0)).toMatchObject([{ width: 256, intensity: 1 }]);
    expect(glows(0.125)).toMatchObject([{ width: 256, intensity: 0.5 }]);
    expect(glows(0.25)).toEqual([]);
    expect(glows(0.4)).toEqual([]);
  });

  it('pops a decoy at seeded moments only', () => {
    const decoy = record({ id: 'effect:decoy:1', kind: 'decoy', end_tick: 1_000 + 13 * RATE });
    const popping = Array.from({ length: 13 * RATE }, (_, offset) => effectParts(decoy, 1_000 + offset, RATE).glows.length > 0);
    expect(popping.some(Boolean)).toBe(true);
    expect(popping.filter(Boolean).length).toBeLessThan(popping.length / 2);
    expect(effectParts(decoy, 1_300, RATE)).toEqual(effectParts(decoy, 1_300, RATE));
  });

  it('spins a flying grenade by its age alone', () => {
    const flying = record({ phase: 'flying', start_tick: 500 });
    expect(grenadeSpin(flying, 532, RATE)).toEqual(grenadeSpin(flying, 532, RATE));
    expect(grenadeSpin(flying, 500, RATE).angle).toBe(0);
  });
});

describe('effect objects', () => {
  it('requests scene depth for smoke in the frustum and skips it after the camera turns away', () => {
    const effects = new UtilityEffects(() => new Object3D());
    const camera = new PerspectiveCamera(65, 1, 2, 2_000);
    const smoke = record({ position: [0, 250, 0], smoke_field: fixedSmoke([[16 + 16 * 32 + 16 * 1_024, 2, 255]]) });
    effects.update([smoke], at(4), RATE);
    expect(effects.needsSceneDepth(camera)).toBe(true);
    camera.rotation.y = Math.PI;
    expect(effects.needsSceneDepth(camera)).toBe(false);
    camera.rotation.y = 0;
    effects.update([{ ...smoke, smoke_field: fixedSmoke([]) }], at(5), RATE);
    expect(effects.needsSceneDepth(camera)).toBe(false);
    effects.dispose();
  });

  it('culls smoke against its occupied box', () => {
    const effects = new UtilityEffects(() => new Object3D());
    const verticalRun = Array.from({ length: 12 }, (_, layer): [number, number, number] =>
      [16 + 16 * 32 + (10 + layer) * 1_024, 1, 255]);
    const smoke = record({ position: [150, 200, 30], smoke_field: fixedSmoke(verticalRun) });
    effects.update([smoke], at(4), RATE);
    const camera = new PerspectiveCamera(45, 1, 2, 50_000);
    camera.position.set(0, 30, 0);
    const volume = effects.root.children[0]!;

    expect(effects.needsSceneDepth(camera)).toBe(false);
    expect(volume.visible).toBe(true);

    camera.position.x = 150;
    expect(effects.needsSceneDepth(camera)).toBe(true);
    effects.dispose();
  });

  it('reuses the voxel upload through tint changes and dissipation', () => {
    const effects = new UtilityEffects(() => new Object3D());
    const smoke = record({ smoke_field: fixedSmoke([[16 + 16 * 32 + 16 * 1_024, 2, 255]]) });
    const warm: [number, number, number] = [180, 129, 50];
    const cool: [number, number, number] = [75, 127, 155];
    effects.update([{ ...smoke, smoke_color: warm }], at(4), RATE);
    const [cloud] = clouds(effects);
    const textureVersion = cloud!.densityTexture.version;
    const tint = () => Array.from(cloudRecord(cloud!).slice(16, 19)) as [number, number, number];
    const luma = ([red, green, blue]: [number, number, number]) => red * 0.2125 + green * 0.7154 + blue * 0.0721;
    const warmTint = tint();
    expect(warmTint[0]).toBeGreaterThan(warmTint[2]);

    const coolSmoke = { ...smoke, smoke_color: cool };
    effects.update([coolSmoke], at(4), RATE);
    const coolTint = tint();
    expect(coolTint[2]).toBeGreaterThan(coolTint[0]);
    expect(luma(coolTint)).toBeCloseTo(luma(warmTint), 6);
    expect(cloud!.densityTexture.version).toBe(textureVersion);
    expect(cloud!.opacity).toBe(1);
    effects.update([coolSmoke], at(16.5), RATE);
    expect(cloud!.opacity).toBeCloseTo(0.5);
    expect(cloud!.densityTexture.version).toBe(textureVersion);

    effects.update([smoke], at(4), RATE);
    const fallback = tint();
    expect(fallback).toEqual(Array.from(new Float32Array([0.79, 0.75, 0.68])));
    expect(luma(fallback)).toBeCloseTo(luma(warmTint), 6);
    expect(warmTint[0] - warmTint[2]).toBeCloseTo(luma(fallback) * (warm[0] - warm[2]) * 0.4 / luma(warm), 6);
    effects.dispose();
  });

  it('updates paused smoke when a light sidecar arrives and releases the previous map binding', () => {
    const effects = new UtilityEffects(() => new Object3D());
    const smoke = record({ position: [0, 0, 0],
      smoke_field: fixedSmoke([[16 + 16 * 32 + 16 * 1024, 1, 255]]) });
    effects.update([smoke], at(4), RATE);
    const [cloud] = clouds(effects);
    expect(cloud!.lightTexture).toBeNull();
    const probes = [{ origin: [0, 0, 0], rows: [[1, 0, 0], [0, 1, 0], [0, 0, 1]], scales: [1, 1, 1],
      mins: [-10, -10, -10], maxs: [10, 10, 10], dimensions: [1, 1, 1], sunDimensions: [1, 1, 1],
      irradiance: new Uint32Array(6), sun: Uint8Array.of(255) }] as const;
    effects.setLightProbes(probes);
    expect(cloud!.lightTexture).not.toBeNull();
    const version = cloud!.lightTexture!.version;
    effects.setLightProbes(probes);
    expect(cloud!.lightTexture!.version).toBe(version);
    effects.setMap(null);
    expect(cloud!.lightTexture).toBeNull();
    effects.dispose();
  });

  it('shares the map probe texture between actors and the smoke pass', () => {
    const figures = new PlayerFigures(() => true);
    const effects = new UtilityEffects(() => new Object3D());
    const renderer = { hasFeature: () => true } as unknown as WebGPURenderer;
    const smoke = new MixedResolutionSmoke(renderer, effects.smokeLight, figures.uniforms);
    const probes: MapActorLighting = {
      origin: [96, -32, 16], step: 96, dimensions: [2, 1, 1],
      data: new Uint8Array([64, 96, 128, 0, 128, 192, 254, 255]),
    };
    const { actorProbes, hasActorProbes, probeOrigin, probeInvSize, probeHalfTexel } = smoke.probeBindings;
    const defaultTexture = actorProbes.value;
    expect(hasActorProbes.value).toBe(false);
    figures.setLighting(null, probes);
    expect(actorProbes).toBe(figures.uniforms.actorProbes);
    expect((actorProbes.value.image as { data: Uint8Array }).data).toBe(probes.data);
    expect(probeOrigin.value.toArray()).toEqual(probes.origin);
    expect(probeInvSize.value.toArray()).toEqual([1 / 192, 1 / 96, 1 / 96]);
    expect(probeHalfTexel.value.toArray()).toEqual([0.25, 0.5, 0.5]);
    figures.setLighting(null);
    expect(actorProbes.value).toBe(defaultTexture);
    expect(hasActorProbes.value).toBe(false);
    smoke.dispose();
    effects.dispose();
    figures.dispose();
  });

  const lighting: MapLighting = {
    sunDirection: [0, 0, 1], sunColor: [1, 1, 1], lightmap: null, bloom: null, colorCorrection: null,
    exposure: { enabled: false, min: 1, max: 1, speedUp: 1, speedDown: 2, biasScale: 1, compensation: 1 },
    tonemap: { scale: 1, shoulder: 0.15, linearStrength: 0.5, linearAngle: 0.1,
      toeStrength: 0.2, toeNum: 0.02, toeDen: 0.3, white: 4 },
  };

  it('expands voxel smoke and its sunlight projection from lower layers first', () => {
    const effects = new UtilityEffects(() => new Object3D());
    effects.setLighting(lighting);
    const centre = 16 + 16 * 32 + 16 * 1_024;
    const upper = centre + 5 * 1_024;
    const smoke = record({ smoke_field: fixedSmoke([[centre, 2, 255], [upper, 1, 255]]) });
    const { smokeShadowAtlas, smokeShadowCount, smokeShadowDepths } = effects.smokeShadows;

    effects.update([smoke], at(0.375), RATE);
    const [cloud] = clouds(effects);
    expect(cloud!.object.visible).toBe(false);
    expect(smokeShadowCount.value).toBe(0);

    effects.update([smoke], at(0.625), RATE);
    const cells = cloud!.densityTexture.image.data as Uint8Array;
    expect(cells[4 * (centre) + 3]).toBe(255);
    expect(cells[4 * (upper) + 3]).toBe(0);
    expect(cloud!.object.visible).toBe(true);
    expect(smokeShadowCount.value).toBe(1);
    const earlySpan = smokeShadowDepths.value[1]!;
    const textureVersion = cloud!.densityTexture.version;
    const shadowVersion = smokeShadowAtlas.value!.version;

    // A fractional tick changes opacity within the same density profile.
    effects.update([smoke], at(0.625) + 0.2, RATE);
    expect(cloud!.densityTexture.version).toBe(textureVersion);
    expect(smokeShadowAtlas.value!.version).toBe(shadowVersion);

    effects.update([smoke], at(1), RATE);
    expect(cells[4 * (upper) + 3]).toBe(255);
    expect(smokeShadowDepths.value[1]).toBeLessThan(earlySpan);
    expect(smokeShadowDepths.value[2]).toBe(1);
    effects.dispose();
  });

  it('reuses the same weighted shape after rewinding past detonation', () => {
    const effects = new UtilityEffects(() => new Object3D());
    const centre = 16 + 16 * 32 + 16 * 1_024;
    const smoke = record({ smoke_field: fixedSmoke([[centre, 2, 255], [centre + 5 * 1_024, 1, 255]]) });
    effects.update([smoke], at(0.625), RATE);
    const [original] = clouds(effects);
    const firstRuns = original!.shadowField!.core;
    expect(firstRuns).toEqual([[centre, 2, 255]]);

    effects.update([smoke], at(1), RATE);
    expect(original!.shadowField!.core).toBe(sampleSmokeField(smoke.smoke_field!, at(4), RATE).current.core);
    effects.update([], at(-1), RATE);
    expect(effects.root.children).toHaveLength(0);

    effects.update([smoke], at(0.625), RATE);
    const [rewound] = clouds(effects);
    expect(rewound).not.toBe(original);
    expect(rewound!.shadowField!.core).toBe(firstRuns);
    effects.dispose();
  });

  it('bounds the number and total size of retained smoke rise shapes', () => {
    const weights = Array<number>(SMOKE_EDGE).fill(0.5);
    const cache = new SmokeRiseCache();
    const source = [[0, 1, 255]] as const;
    const small = cache.runs(source, weights);
    for (let i = 1; i <= 64; i += 1) cache.runs([[i, 1, 255]], weights);
    expect(cache.runs(source, weights)).not.toBe(small);

    const large = Array.from({ length: SMOKE_EDGE ** 3 / 2 + 1 },
      (_, index) => [index, 1, index % 2 === 0 ? 255 : 32] as const);
    const first = cache.runs(large, weights);
    expect(first).toHaveLength(large.length);
    cache.runs(large, Array<number>(SMOKE_EDGE).fill(0.25));
    const regenerated = cache.runs(large, weights);
    expect(regenerated).not.toBe(first);
    expect(regenerated).toEqual(first);
  });

  it('reuses a sun projection until a smoke shape changes and keeps surviving atlas layers stable', () => {
    const effects = new UtilityEffects(() => new Object3D());
    const centre = 16 + 16 * 32 + 16 * 1_024;
    const smoke = record({ smoke_field: fixedSmoke([[centre, 1, 255], [centre + 1_024, 1, 255]]) });
    const other: ReplayProjectileRecord = { ...smoke, id: 'effect:smoke:8', position: [120, 200, 30] };
    const { smokeShadowAtlas, smokeShadowCount, smokeShadowRects, smokeShadowDepths } = effects.smokeShadows;

    effects.update([smoke], at(4), RATE);
    expect(smokeShadowAtlas.value).toBeNull();
    effects.setLighting(lighting);
    effects.update([smoke, other], at(4), RATE);
    const atlas = smokeShadowAtlas.value!;
    const pixels = atlas.image.data as Uint8Array;
    const edge = atlas.image.width;
    const middle = Math.floor(edge / 2);
    const centrePixel = 2 * (middle + middle * edge);
    const version = atlas.version;
    expect(smokeShadowCount.value).toBe(2);
    expect(pixels[0]).toBe(0);
    const [coverage, blocker] = pixels.slice(centrePixel, centrePixel + 2);
    expect(coverage).toBeGreaterThan(0);
    expect(blocker).toBeGreaterThan(coverage! / 2);

    const oldRect = smokeShadowRects.value[5]!;
    const later: ReplayProjectileRecord = { ...other, position: [140, 200, 30] };
    effects.update([later], at(16.5), RATE);
    expect(smokeShadowCount.value).toBe(1);
    expect(smokeShadowRects.value[1]).toBeCloseTo(oldRect + 20, 4);
    expect(smokeShadowDepths.value[2]).toBe(0.25);
    expect(smokeShadowDepths.value[3]).toBe(1);
    expect(atlas.version).toBe(version);

    effects.update([{ ...later, smoke_field: fixedSmoke([[centre, 1, 255]]) }], at(6), RATE);
    expect(atlas.version).toBe(version + 1);
    effects.setLighting(null);
    effects.update([later], at(6), RATE);
    expect(smokeShadowCount.value).toBe(0);
    effects.dispose();
    expect(smokeShadowAtlas.value).toBeNull();
  });

  it('restores a rewound smoke projection in a new atlas layer and rebuilds it when the sun changes', () => {
    const effects = new UtilityEffects(() => new Object3D());
    effects.setLighting(lighting);
    const centre = 16 + 16 * 32 + 16 * 1_024;
    const initial = record({ smoke_field: fixedSmoke([[centre, 2, 255], [centre + 32, 1, 32]]) });
    const other = record({ id: 'effect:smoke:8', smoke_field: fixedSmoke([[centre, 1, 32]]) });
    const changed = record({ smoke_field: fixedSmoke([[centre + 1_024, 3, 255]]) });
    const { smokeShadowAtlas, smokeShadowRects, smokeShadowDepths } = effects.smokeShadows;
    effects.update([other, initial], at(4), RATE);
    const atlas = smokeShadowAtlas.value!;
    const stride = atlas.image.width * atlas.image.height * 2;
    const layer = (index: number) => (atlas.image.data as Uint8Array).slice(index * stride, (index + 1) * stride);
    const firstPixels = layer(1);
    const firstRect = smokeShadowRects.value.slice(4, 8);
    const firstDepth = smokeShadowDepths.value.slice(4, 7);
    expect(firstPixels.some((byte) => byte > 0)).toBe(true);

    effects.update([other, changed], at(6), RATE);
    expect(layer(1)).not.toEqual(firstPixels);
    effects.update([other], at(7), RATE);
    atlas.clearLayerUpdates();
    effects.update([initial], at(4), RATE);
    expect(layer(0)).toEqual(firstPixels);
    expect([...atlas.layerUpdates]).toEqual([0]);
    expect(smokeShadowRects.value.slice(0, 4)).toEqual(firstRect);
    expect(smokeShadowDepths.value.slice(0, 3)).toEqual(firstDepth);
    expect(smokeShadowDepths.value[3]).toBe(0);

    effects.setLighting({ ...lighting, sunDirection: [1, -1, 2] });
    effects.update([initial], at(4), RATE);
    expect(layer(0)).not.toEqual(firstPixels);
    effects.dispose();
  });

  it('packs a filtered blocker at an oblique sun angle', () => {
    const effects = new UtilityEffects(() => new Object3D());
    effects.setLighting({ ...lighting, sunDirection: [1, 0, 1] });
    const centre = 16 + 16 * 32 + 16 * 1_024;
    effects.update([record({ smoke_field: fixedSmoke([[centre, 1, 255]]) })], at(4), RATE);
    const { data, width } = effects.smokeShadows.smokeShadowAtlas.value!.image;
    const pixel = 2 * (width / 2 + width * (width / 4));
    const [coverage, blocker] = (data as Uint8Array).slice(pixel, pixel + 2);
    expect(coverage).toBeGreaterThan(0);
    expect(blocker).toBeGreaterThan(0);
    expect(blocker).toBeLessThanOrEqual(coverage!);
    effects.dispose();
  });

  it('clamps shadow interpolation at both corners of the smoke grid', () => {
    const effects = new UtilityEffects(() => new Object3D());
    effects.setLighting(lighting);
    const smoke = record({ smoke_field: fixedSmoke([[0, 1, 255]]) });
    effects.update([smoke], at(4), RATE);
    const { data, width } = effects.smokeShadows.smokeShadowAtlas.value!.image;
    const middle = width / 2;
    const pixel = 2 * (middle + middle * width);
    const column = () => (data as Uint8Array).slice(pixel, pixel + 2);

    expect(column()[0]).toBeGreaterThan(0);
    expect(column()[1]).toBeGreaterThan(0);
    effects.update([{ ...smoke, smoke_field: fixedSmoke([[32 ** 3 - 1, 1, 255]]) }], at(4), RATE);
    expect(column()[0]).toBeGreaterThan(0);
    expect(column()[1]).toBeGreaterThan(0);
    effects.dispose();
  });

  it('ignores a sunward cell below the core hit threshold', () => {
    const effects = new UtilityEffects(() => new Object3D());
    effects.setLighting(lighting);
    const centre = 16 + 16 * 32 + 16 * 1_024;
    effects.update([record({ smoke_field: fixedSmoke([[centre, 1, 255], [centre + 1_024, 1, 5]]) })], at(4), RATE);
    const [cloud] = clouds(effects);
    const cells = cloud!.densityTexture.image.data as Uint8Array;
    expect([cells[4 * centre + 3], cells[4 * (centre + 1_024) + 3]]).toEqual([255, 5]);

    const { data, width } = effects.smokeShadows.smokeShadowAtlas.value!.image;
    const middle = Math.floor(width / 2);
    const pixel = 2 * (middle + middle * width);
    const [coverage, blocker] = (data as Uint8Array).slice(pixel, pixel + 2);
    const { smokeShadowDepths } = effects.smokeShadows;
    const [start, inverseSpan] = smokeShadowDepths.value;
    const depth = start! + blocker! / (coverage! * inverseSpan!);
    expect(coverage).toBeGreaterThan(0);
    expect(depth).toBeCloseTo(cloud!.object.position.y + 25, 0);
    effects.dispose();
  });

  it('compares receiver depth to the first blocker from the sun', () => {
    const effects = new UtilityEffects(() => new Object3D());
    effects.setLighting(lighting);
    const lower = 16 + 16 * 32 + 16 * 1_024;
    const upper = lower + 4 * 1_024;
    const smoke = record({ smoke_field: fixedSmoke([[lower, 1, 255], [upper, 1, 255]]) });
    effects.update([smoke], at(4), RATE);

    const { smokeShadowAtlas, smokeShadowDepths } = effects.smokeShadows;
    const { data, width } = smokeShadowAtlas.value!.image;
    const pixel = 2 * (width / 2 + width * (width / 2));
    const [coverage, weightedBlocker] = (data as Uint8Array).slice(pixel, pixel + 2);
    const [start, inverseSpan] = smokeShadowDepths.value;
    const receiverDepth = (z: number) => (z - start!) * inverseSpan!;
    const height = smoke.position[2];

    expect(coverage).toBeGreaterThan(0);
    expect(weightedBlocker! / coverage!).toBeCloseTo(receiverDepth(height + 105), 2);
    // The empty gap is behind the upper blocker. A sunward receiver is lit.
    expect(weightedBlocker).toBeGreaterThan(coverage! * receiverDepth(height + 65));
    expect(weightedBlocker).toBeLessThan(coverage! * receiverDepth(height + 110));
    effects.dispose();
  });

  it('keeps expanded-only cells visible without casting a shadow from inside collision', () => {
    const effects = new UtilityEffects(() => new Object3D());
    effects.setLighting(lighting);
    const cell = 16 * (1 + SMOKE_EDGE + SMOKE_EDGE ** 2);
    const smoke = record({ smoke_field: fixedSmoke([[cell | 0x8000, 1, 60]]) });
    effects.update([smoke], at(4), RATE);
    const [cloud] = clouds(effects);
    const rgba = cloud!.densityTexture.image.data as Uint8Array;
    expect(cloud!.object.visible).toBe(true);
    expect(rgba[4 * cell + 1]).toBe(60);
    expect(rgba[4 * cell + 3]).toBe(0);
    expect(effects.smokeShadows.smokeShadowCount.value).toBe(0);
    effects.dispose();
  });

  it('opens voxel smoke and its shadow from a preceding HE event, then restores both on seek', () => {
    const effects = new UtilityEffects(() => new Object3D());
    effects.setLighting(lighting);
    const lower = 16 + 16 * 32 + 16 * 1_024;
    const upper = lower + 3 * 1_024;
    const smoke = record({ smoke_field: fixedSmoke([[lower, 1, 255], [upper, 1, 255]]) });
    const blasts = [{ tick: at(4), position: [110, 210, 40] as const }];
    effects.update([smoke], at(4) - 1, RATE, blasts);
    const [cloud] = clouds(effects);
    const cells = cloud!.densityTexture.image.data as Uint8Array;
    const atlas = effects.smokeShadows.smokeShadowAtlas.value!;
    const occlusion = atlas.image.data as Uint8Array;
    const denseShadow = occlusion.slice();
    expect(denseShadow.some((byte) => byte > 0)).toBe(true);

    effects.update([smoke], at(4) + 12, RATE, blasts);
    expect([cells[4 * (lower) + 3], cells[4 * (upper) + 3]]).toEqual([168, 0]);
    expect(occlusion).not.toEqual(denseShadow);

    effects.update([smoke], at(8), RATE, blasts);
    expect([cells[4 * (lower) + 3], cells[4 * (upper) + 3]]).toEqual([255, 255]);
    expect(occlusion).toEqual(denseShadow);
    effects.update([smoke], at(4) + 12, RATE, blasts);
    expect([cells[4 * (lower) + 3], cells[4 * (upper) + 3]]).toEqual([168, 0]);
    effects.dispose();
  });

  it('marks every brick touched by linear filtering a low-density boundary cell', () => {
    const effects = new UtilityEffects(() => new Object3D());
    const cell = 12 + 12 * 32 + 12 * 1_024;
    const smoke = record({ smoke_field: fixedSmoke([[cell, 1, 32]]) });
    effects.update([smoke], at(4), RATE);
    const [cloud] = clouds(effects);
    const marked = () => {
      const packed = cloudRecord(cloud!).slice(28, 60);
      return Array.from({ length: 512 }, (_, i) => i)
        .filter((i) => (packed[i >>> 4]! & (1 << (i & 15))) !== 0);
    };
    expect(marked()).toEqual([146, 147, 154, 155, 210, 211, 218, 219]);

    effects.update([{ ...smoke, smoke_field: fixedSmoke([[32 ** 3 - 1, 1, 32]]) }], at(4), RATE);
    expect(marked()).toEqual([511]);
    effects.dispose();
  });

  it('projects a run that crosses a voxel plane the same as its separate rows', () => {
    const effects = new UtilityEffects(() => new Object3D());
    effects.setLighting({ ...lighting, sunDirection: [-1, 1, 2] });
    const lastInPlane = 16 * 1_024 - 1;
    const smoke = record({ smoke_field: fixedSmoke([[lastInPlane, 3, 255]]) });
    effects.update([smoke], at(4), RATE);
    const { smokeShadowAtlas, smokeShadowRects, smokeShadowDepths } = effects.smokeShadows;
    const pixels = smokeShadowAtlas.value!.image.data as Uint8Array;
    const originalPixels = pixels.slice();
    const originalRects = smokeShadowRects.value.slice();
    const originalDepths = smokeShadowDepths.value.slice();
    expect(originalPixels.some((value) => value > 0)).toBe(true);

    effects.update([{ ...smoke, smoke_field: fixedSmoke([[lastInPlane, 1, 255], [lastInPlane + 1, 2, 255]]) }], at(4), RATE);
    expect(pixels).toEqual(originalPixels);
    expect(smokeShadowRects.value).toEqual(originalRects);
    expect(smokeShadowDepths.value).toEqual(originalDepths);
    effects.dispose();
  });

  it('keeps existing casters when a seventeenth cloud becomes visible', () => {
    const effects = new UtilityEffects(() => new Object3D());
    effects.setLighting(lighting);
    const centre = 16 + 16 * 32 + 16 * 1_024;
    const first = record({ start_tick: at(4), smoke_field: fixedSmoke([[centre, 1, 255]]) });
    const active = Array.from({ length: 16 }, (_, index) =>
      record({ id: 'effect:smoke:cas' + index, smoke_field: fixedSmoke([[centre, 1, 255]]) }));
    const { smokeShadowAtlas, smokeShadowCount, smokeShadowDepths } = effects.smokeShadows;
    effects.update([first, ...active], at(4), RATE);
    const version = smokeShadowAtlas.value!.version;

    effects.update([first, ...active], at(5), RATE);
    expect(smokeShadowCount.value).toBe(16);
    expect(smokeShadowAtlas.value!.version).toBe(version);
    expect([...smokeShadowDepths.value].filter((_, index) => index % 4 === 3))
      .toEqual(Array.from({ length: 16 }, (_, index) => index));
    effects.dispose();
  });

  it('places 20-unit smoke cells around the detonation and shares the advected noise', () => {
    const effects = new UtilityEffects(() => new Object3D());
    const smoke = record({ position: [100.125, 200.25, 30.0625], smoke_field: fixedSmoke([[16 + 16 * 32 + 16 * 1_024, 2, 255]]) });
    const other = { ...smoke, id: 'effect:smoke:8' };
    effects.update([smoke, other], at(4), RATE);
    const [first, second] = clouds(effects);
    expect(first!.object.position.toArray()).toEqual([100.125, 30.0625, -200.25]);
    expect(second!.object.position.toArray()).toEqual(first!.object.position.toArray());
    // Cells (16,16,16) and (17,16,16) are centered at Source offsets
    // (10,10,10) and (30,10,10). Include half a voxel for filtering.
    expect(Array.from(cloudRecord(first!).slice(4, 7))).toEqual([-10, -10, -30]);
    expect(Array.from(cloudRecord(first!).slice(8, 11))).toEqual([50, 30, 10]);
    expect(cloudRecord(first!)[13]).toBe(4);
    const initial = effects.smokeInputs.noise!;
    expect(initial.volume.image.width).toBe(1);
    const atlas = readUtilitySprites(Uint8Array.from(readFileSync(new URL('../../../../../crates/source-assets/tests/fixtures/utility_sprites.vspr', import.meta.url))).buffer);
    effects.setUtilitySprites(atlas);
    const noise = effects.smokeInputs.noise!;
    expect(noise.volume.image.data).toBe(atlas.smokeNoise.data);
    expect(noise.dither.image.data).toBe(atlas.smokeDither!.data);
    expect(noise).not.toBe(initial);

    const voxelVersion = first!.densityTexture.version;
    const noiseVersion = noise.volume.version;
    effects.update([smoke, other], at(5), RATE);
    expect(cloudRecord(first!)[13]).toBe(5);
    expect(first!.densityTexture.version).toBe(voxelVersion);
    expect(noise.volume.version).toBe(noiseVersion);
    effects.dispose();
  });

  it('colors puff fallback from recorded smoke and leaves absent colors neutral', () => {
    const effects = new UtilityEffects(() => new Object3D());
    effects.update([record({ smoke_color: [75, 127, 155] })], at(4), RATE);
    const tint = meshes(effects)[0]!.geometry.getAttribute('puffTint');
    expect(tint.getZ(0)).toBeGreaterThan(tint.getX(0));
    effects.update([record({})], at(4), RATE);
    expect([tint.getX(0), tint.getY(0), tint.getZ(0)]).toEqual([1, 1, 1]);
    effects.dispose();
  });

  it('draws each effect as instanced quads and removes what has ended', () => {
    const effects = new UtilityEffects(() => new Object3D());
    const smoke = record({});
    effects.update([smoke], at(3), RATE);
    const [puffs, glows] = meshes(effects);
    expect(puffs!.geometry.instanceCount).toBe(smokePuffs(smoke, at(3), RATE).length);
    expect(glows!.visible).toBe(false);
    expect(puffs!.parent!.position.toArray()).toEqual([100, 30, -200]);
    effects.update([], at(20), RATE);
    expect(meshes(effects)).toEqual([]);
    effects.dispose();
  });

  it('orders the puffs of a cloud far to near from the camera about to draw', () => {
    const effects = new UtilityEffects(() => new Object3D());
    effects.update([record({})], at(5), RATE);
    const distances = (camera: PerspectiveCamera) => {
      effects.prepare(camera);
      const [puffs] = meshes(effects);
      const centres = puffs!.geometry.getAttribute('puffCentre');
      return Array.from({ length: puffs!.geometry.instanceCount }, (_, index) =>
        Math.hypot(centres.getX(index) + 100 - camera.position.x, centres.getY(index) + 30 - camera.position.y, centres.getZ(index) - 200 - camera.position.z));
    };
    for (const position of [[100, 200, 800], [-900, 100, -200]]) {
      const camera = new PerspectiveCamera();
      camera.position.fromArray(position);
      const away = distances(camera);
      expect(away).toEqual(away.toSorted((a, b) => b - a));
    }
    effects.dispose();
  });

  it('places flying grenades from the factory, which the module never rebuilds', () => {
    const made: Object3D[] = [];
    const effects = new UtilityEffects(() => { const object = new Object3D(); made.push(object); return object; });
    const flying = record({ phase: 'flying', position: [10, 20, 30] });
    effects.update([flying], 1_010, RATE);
    effects.update([{ ...flying, position: [11, 20, 30] }], 1_011, RATE);
    expect(made).toHaveLength(1);
    expect(made[0]!.position.toArray()).toEqual([11, 30, -20]);
    effects.update([], 1_012, RATE);
    expect(made[0]!.parent).toBeNull();
    effects.dispose();
  });

  it('makes grenades in flight again when told the factory draws them otherwise', () => {
    const made: Object3D[] = [];
    const effects = new UtilityEffects(() => { const object = new Object3D(); made.push(object); return object; });
    const flying = record({ phase: 'flying', position: [10, 20, 30] });
    effects.update([flying], 1_010, RATE);
    effects.remakeGrenades();
    expect(made[0]!.parent).toBeNull();
    effects.update([flying], 1_010, RATE);
    expect(made).toHaveLength(2);
    expect([made[1]!.parent, made[1]!.position.toArray(), made[1]!.quaternion.toArray()])
      .toEqual([effects.root, [10, 30, -20], made[0]!.quaternion.toArray()]);
    effects.dispose();
  });

  it('compiles all utility puff, glow, bloom, and ground-fire TSL materials via WGSLNodeBuilder', () => {
    const effects = new UtilityEffects(() => new Object3D());
    effects.update([record({ kind: 'molotov', flames: [[100, 200, 30]] })], at(2), RATE);
    const canvas = { width: 1, height: 1, style: {} } as unknown as HTMLCanvasElement;
    const renderer = new WebGPURenderer({ canvas });
    const internal = renderer as unknown as {
      backend: { renderer: WebGPURenderer };
      hasFeature(name: string): boolean;
    };
    internal.backend.renderer = renderer;
    internal.hasFeature = () => false;
    const camera = new PerspectiveCamera();

    const quad = new PlaneGeometry(1, 1);
    const instGeom = new InstancedBufferGeometry();
    instGeom.setIndex(quad.index!.clone());
    instGeom.setAttribute('position', quad.getAttribute('position').clone());
    for (const [name, width] of [
      ['puffCentre', 3], ['puffShape', 4], ['puffMotion', 4], ['puffTint', 3],
      ['glowCentre', 3], ['glowShape', 4], ['glowMotion', 3], ['glowColor', 3],
      ['fireCropped', 4], ['fireUncropped', 4],
      ['heHeatRect', 4], ['heFlameRect', 4], ['heSmokeRect', 4], ['heSmokeCrop', 4],
    ] as const) {
      instGeom.setAttribute(name, new InstancedBufferAttribute(new Float32Array(width), width));
    }

    for (const material of effects.materials) {
      const mesh = new Mesh(instGeom, material);
      const builder = new WGSLNodeBuilder(mesh, renderer) as unknown as {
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

    // Verify GroundFireField material compiles too.
    const fieldMesh = effects.root.children.find(
      (child): child is Mesh => child instanceof Mesh && child.geometry instanceof BoxGeometry,
    );
    expect(fieldMesh).toBeDefined();
    const fieldBuilder = new WGSLNodeBuilder(fieldMesh!, renderer) as unknown as {
      camera: PerspectiveCamera;
      build(): void;
      fragmentShader: string;
    };
    fieldBuilder.camera = camera;
    fieldBuilder.build();
    expect(fieldBuilder.fragmentShader).toContain('@fragment');

    quad.dispose();
    instGeom.dispose();
    effects.dispose();
  });
});
