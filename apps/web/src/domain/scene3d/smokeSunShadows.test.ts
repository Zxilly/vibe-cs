import { describe, expect, it } from 'vitest';
import { BoxGeometry, Mesh, PerspectiveCamera, Scene } from 'three';
import { Fn, positionWorld, vec4 } from 'three/tsl';
import { MeshBasicNodeMaterial, WGSLNodeBuilder, WebGPURenderer } from 'three/webgpu';

import type { SmokeFieldFrame } from './smokeField';
import { SmokeSunShadows, tslSmokeSunShadowVisibility } from './smokeSunShadows';
import { SmokeVolume } from './smokeVolume';

const CELL = 16 * (1 + 32 + 32 ** 2);
const frame = (density: number): SmokeFieldFrame => {
  const core = [[CELL, 1, density]] as const;
  return { core, expanded: core };
};

function volume(density: number, x = 0, z = 0, opacity = 1): SmokeVolume {
  const smoke = new SmokeVolume();
  const field = frame(density);
  smoke.object.position.set(x, 0, z);
  smoke.set({ previous: field, current: field, blend: 1, serverSeconds: 0 }, opacity, 4, undefined);
  return smoke;
}

describe('smoke sunlight atlas', () => {
  it('samples fractional journal density and preserves the endpoint tiles byte for byte', () => {
    const smoke = new SmokeVolume();
    const shadows = new SmokeSunShadows();
    const previous = frame(8), current = frame(38);
    const clouds = new Map([['smoke', smoke]]);
    shadows.setSun([0, 0, 1]);

    const sample = (from: SmokeFieldFrame, to: SmokeFieldFrame, blend: number) => {
      smoke.set({ previous: from, current: to, blend, serverSeconds: 0 }, 1, 4, undefined);
      shadows.update(clouds);
      const { image } = shadows.uniforms.smokeShadowAtlas.value!;
      return (image.data as Uint8Array).slice(0, 2 * image.width * image.height);
    };
    const first = sample(previous, previous, 1);
    const last = sample(current, current, 1);
    const blends = [0, 0.25, 0.5, 0.75, 1];
    const tiles = blends.map(blend => {
      const tile = sample(previous, current, blend);
      expect(smoke.shadowField!.core[0]![2]).toBe(8 + 30 * blend);
      return tile;
    });
    expect(tiles[0]).toEqual(first);
    expect(tiles[4]).toEqual(last);
    const pixel = 2 * (24 + 24 * 48);
    const coverage = tiles.map(tile => tile[pixel]!);
    expect(coverage.slice(1).every((value, i) => value > coverage[i]!)).toBe(true);
    expect(Math.abs(sample(previous, current, 0.499)[pixel]! - sample(previous, current, 0.501)[pixel]!)).toBeLessThanOrEqual(1);
    expect(blends.toReversed().map(blend => sample(previous, current, blend))).toEqual(tiles.toReversed());

    const atlas = shadows.uniforms.smokeShadowAtlas.value!;
    const version = atlas.version;
    sample(previous, { ...previous, core: [...previous.core], expanded: [...previous.expanded] }, 0.25);
    expect(atlas.version).toBe(version);
    shadows.dispose();
    smoke.dispose();
  });

  it('weights missing voxels and expanded-only density independently during bloom and clearing', () => {
    const smoke = new SmokeVolume();
    const shadows = new SmokeSunShadows();
    const empty: SmokeFieldFrame = { core: [], expanded: [] };
    const dense: SmokeFieldFrame = { core: [[CELL, 2, 200]], expanded: [[CELL - 1, 1, 48], [CELL, 2, 200]] };
    const clouds = new Map([['bloom', smoke]]);
    shadows.setSun([0, 0, 1]);
    const project = (previous: SmokeFieldFrame, current: SmokeFieldFrame, blend: number) => {
      smoke.set({ previous, current, blend, serverSeconds: 0 }, 1, 4, undefined);
      shadows.update(clouds);
      return smoke.shadowField;
    };

    expect(project(empty, dense, 0)).toBe(empty);
    expect(shadows.uniforms.smokeShadowCount.value).toBe(0);
    const blooming = project(empty, dense, 0.25);
    expect(blooming).toEqual({ core: [[CELL, 2, 50]], expanded: [[CELL - 1, 1, 12], [CELL, 2, 50]] });
    expect(shadows.uniforms.smokeShadowCount.value).toBe(1);
    expect(project(dense, empty, 0.75)).toEqual(blooming);
    expect(shadows.uniforms.smokeShadowCount.value).toBe(1);
    expect(project(dense, empty, 1)).toBe(empty);
    expect(shadows.uniforms.smokeShadowCount.value).toBe(0);
    smoke.dispose();
    shadows.dispose();
  });

  it('scores visibility, density and camera distance before applying the 16-caster limit', () => {
    const shadows = new SmokeSunShadows();
    const scene = new Scene();
    const camera = new PerspectiveCamera(60, 1, 1, 4000);
    const entries: [string, SmokeVolume][] = Array.from({ length: 15 }, (_, i) =>
      [`distant-${i}`, volume(80, -40 - i * 20, -1800)]);
    entries.push(['fading', volume(255, 10, -100, 0.05)], ['behind', volume(90, 20, 300)],
      ['foreground', volume(255, 30, -250)]);
    scene.add(...entries.map(([, smoke]) => smoke.object));
    shadows.setSun([0, 0, 1]);

    const snapshot = (reversed: boolean) => {
      shadows.update(new Map(reversed ? entries.toReversed() : entries));
      scene.updateMatrixWorld();
      camera.updateMatrixWorld();
      // oxlint-disable-next-line typescript/unbound-method, typescript/no-unsafe-class-instance-assignment -- Reflect.apply invokes the installed hook with scene as this, as three.js does; the hook forwards but never reads the renderer argument
      Reflect.apply(scene.onBeforeRender, scene, [{} as WebGPURenderer, scene, camera, null]);
      const { smokeShadowCount, smokeShadowRects, smokeShadowDepths } = shadows.uniforms;
      expect(smokeShadowCount.value).toBe(16);
      return Array.from({ length: smokeShadowCount.value }, (_, i) => [
        smokeShadowRects.value[4 * i + 1], smokeShadowDepths.value[4 * i + 2],
      ]);
    };
    // The vertical sun's V axis points along Source X.
    const [firstV, firstWeight] = snapshot(false)[0]!;
    expect(firstV).toBeCloseTo(30 - 10 - 40 / 46);
    expect(firstWeight).toBe(1);
    expect(snapshot(true)).toEqual(snapshot(false));
    shadows.dispose();
    scene.remove(...entries.map(([, smoke]) => smoke.object));
    for (const [, smoke] of entries) smoke.dispose();
  });

  it('fades the boundary caster to zero as the camera crosses a priority tie', () => {
    const shadows = new SmokeSunShadows();
    const scene = new Scene();
    const camera = new PerspectiveCamera(60, 1, 1, 4000);
    const strong: [string, SmokeVolume][] = Array.from({ length: 15 }, (_, i) =>
      [`strong-${i}`, volume(255, i - 7, -100)]);
    const left = volume(80, -125, -900), right = volume(80, 125, -900);
    const entries: [string, SmokeVolume][] = [...strong, ['left', left], ['right', right]];
    scene.add(...entries.map(([, smoke]) => smoke.object));
    // oxlint-disable-next-line typescript/unbound-method -- captured only to assert by identity that dispose restores the original hook
    const before = scene.onBeforeRender;
    shadows.setSun([0, 0, 1]);
    shadows.update(new Map(entries));
    scene.updateMatrixWorld();

    const at = (x: number) => {
      camera.position.x = x;
      camera.updateMatrixWorld();
      // oxlint-disable-next-line typescript/unbound-method, typescript/no-unsafe-class-instance-assignment -- Reflect.apply invokes the installed hook with scene as this, as three.js does; the hook forwards but never reads the renderer argument
      Reflect.apply(scene.onBeforeRender, scene, [{} as WebGPURenderer, scene, camera, null]);
      const { smokeShadowRects, smokeShadowDepths } = shadows.uniforms;
      return { side: Math.sign(smokeShadowRects.value[61]!), weight: smokeShadowDepths.value[62]! };
    };
    const samples = [-60, -0.1, 0, 0.1, 60].map(at);
    expect(samples.map(({ side }) => side)).toEqual([-1, -1, 1, 1, 1]);
    expect(samples[2]!.weight).toBe(0);
    expect(samples[1]!.weight).toBeLessThan(1e-5);
    expect(samples[3]!.weight).toBeLessThan(1e-5);
    expect(samples[0]!.weight).toBeGreaterThan(samples[1]!.weight);
    expect(samples[4]!.weight).toBeGreaterThan(samples[3]!.weight);
    expect([60, 0.1, 0, -0.1, -60].map(at)).toEqual(samples.toReversed());
    shadows.dispose();
    // oxlint-disable-next-line typescript/unbound-method -- compared by identity to assert dispose restored the original hook
    expect(scene.onBeforeRender).toBe(before);
    for (const [, smoke] of entries) smoke.dispose();
  });

  it('compiles tslSmokeSunShadowVisibility cleanly via WGSLNodeBuilder', () => {
    const shadows = new SmokeSunShadows();
    const smoke = volume(255, 0, 0);
    shadows.setSun([0, 0, 1]);
    shadows.update(new Map([['smoke', smoke]]));

    const material = new MeshBasicNodeMaterial();
    material.fragmentNode = Fn(() => {
      const visibility = tslSmokeSunShadowVisibility(positionWorld, shadows.uniforms);
      return vec4(visibility, visibility, visibility, 1.0);
    })();

    const mesh = new Mesh(new BoxGeometry(1, 1, 1), material);
    const canvas = { width: 1, height: 1, style: {} } as unknown as HTMLCanvasElement;
    const renderer = new WebGPURenderer({ canvas });
    const internal = renderer as unknown as {
      backend: { renderer: WebGPURenderer };
      hasFeature(name: string): boolean;
    };
    internal.backend.renderer = renderer;
    internal.hasFeature = () => false;
    const builder = new WGSLNodeBuilder(mesh, renderer) as unknown as {
      camera: PerspectiveCamera;
      build(): void;
      fragmentShader: string;
    };
    builder.camera = new PerspectiveCamera();
    builder.build();

    expect(builder.fragmentShader).toContain('texture_2d_array<f32>');
    expect(builder.fragmentShader).toContain('0.425');
    expect(builder.fragmentShader).toContain('0.95');

    mesh.geometry.dispose();
    material.dispose();
    shadows.dispose();
    smoke.dispose();
  });
});
