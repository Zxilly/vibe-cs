import { BoxGeometry, Frustum, Matrix4, Mesh, PerspectiveCamera, Vector3 } from 'three';
import { Fn, float, normalWorld, positionWorld, vec3, vec4 } from 'three/tsl';
import { MeshBasicNodeMaterial, WGSLNodeBuilder, WebGPURenderer } from 'three/webgpu';
import { describe, expect, it } from 'vitest';

import {
  createBakedLocalLightUniforms,
  MAX_BAKED_LOCAL_LIGHTS,
  selectActiveLocalLights,
  tslBakedLocalLights,
} from './mapLocalLights';
import type { BakedLocalLight } from './mapLocalLights';
import type { Point3 } from './sceneMath';

function light(position: Point3, overrides: Partial<BakedLocalLight> = {}): BakedLocalLight {
  return {
    kind: 'Omni',
    position,
    direction: [1, 0, 0],
    right: [0, 1, 0],
    up: [0, 0, 1],
    color: [0.01, 0.02, 0.04],
    lumens: null,
    range: 5,
    falloff: [0, 0, 0],
    shapeSize: {
      width: 8,
      height: 12,
      inverseNear: 0,
      shear: [0, 0],
      softX: 0.25,
      softY: 0.5,
      skirt: 0.25,
      skirtNear: 0,
      roundness: 0,
      innerAngle: 0,
      outerAngle: 180,
      angleSegmentHalfLength: 0,
    },
    bakedShadowIndex: 1,
    minRoughness: 0.04,
    renderDiffuse: true,
    renderSpecular: true,
    illumination: null,
    cookie: null,
    ...overrides,
  };
}

function cameraFrustum() {
  const camera = new PerspectiveCamera(60, 1, 1, 300);
  camera.updateMatrixWorld();
  return new Frustum().setFromProjectionMatrix(
    new Matrix4().multiplyMatrices(camera.projectionMatrix, camera.matrixWorldInverse),
  );
}

describe('baked local light selection', () => {
  it('chooses the closest 16 in Three coordinates and reuses storage', () => {
    const lights = Array.from({ length: 34 }, (_, i) => light([0, 34 - i, 0]));
    const camera = new Vector3();
    const active = selectActiveLocalLights(lights, camera, 64);
    expect(active).toHaveLength(MAX_BAKED_LOCAL_LIGHTS);
    expect(active.map((candidate) => candidate.position[1])).toEqual(
      Array.from({ length: 16 }, (_, i) => i + 1),
    );
    camera.z = -34;
    expect(selectActiveLocalLights(lights, camera)).toBe(active);
    const pair = selectActiveLocalLights(lights, camera, 2);
    expect(pair).toEqual(lights.slice(0, 2));
    expect(selectActiveLocalLights(lights, camera, 0)).toHaveLength(0);
    expect(selectActiveLocalLights(lights, camera, 2)).toBe(pair);
  });

  it('retains offscreen emitters that reach the frustum and rejects distant volumes behind it', () => {
    const outside = light([0, -20, 0]);
    const reaching = light([35, 45, 0], { range: 30 });
    const inside = light([0, 80, 0]);
    const active = selectActiveLocalLights([outside, reaching, inside], new Vector3(), 16, cameraFrustum());
    expect(active).toEqual([reaching, inside]);
  });

  it('uses the baked volume rather than the shape origin to cull a cropped barn light', () => {
    const barn = light([0, -30, 0], {
      kind: 'Barn',
      illumination: [
        [0.1, 0, 0, 0],
        [0, 0.1, 0, -5],
        [0, 0, 0.1, 0],
      ],
    });
    expect(selectActiveLocalLights([barn], new Vector3(), 16, cameraFrustum())).toEqual([barn]);
  });
});

describe('baked local light bindings and TSL node', () => {
  it('packs native shadow slots, authored intensity, Three world transform, and exposes activeLights in row order', () => {
    const barn = light([5, 30, 10], { kind: 'Barn', bakedShadowIndex: 3, renderSpecular: false });
    const point = light([0, 50, 0], { bakedShadowIndex: null });
    const binding = createBakedLocalLightUniforms([barn, point]);
    const returned = binding.update(new Vector3(), cameraFrustum());
    expect(returned).toEqual([barn, point]);
    expect(binding.activeLights).toBe(returned);
    const { mapLocalLightCount, mapLocalLightData } = binding.uniforms;
    const { width, height, data } = mapLocalLightData.value.image as { width: number; height: number; data: Float32Array };
    expect(mapLocalLightCount.value).toBe(2);
    expect([width, height]).toEqual([12, 16]);
    expect([...data.subarray(0, 4)]).toEqual([5, 10, -30, 5]);
    expect([...data.subarray(4, 8)]).toEqual([...new Float32Array([0.01, 0.02, 0.04]), 3]);
    expect(data[47]).toBe(1);
    expect([...data.subarray(52, 56)]).toEqual([100, 200, 400, -1]);
    binding.dispose();
  });

  it('uploads only for changed active rows while the texture and uniforms stay stable', () => {
    const camera = new Vector3();
    const first = light([0, 20, 0], { bakedShadowIndex: 1 });
    const second = light([0, 60, 0], { bakedShadowIndex: 2 });
    const binding = createBakedLocalLightUniforms([first, second]);
    const tex = binding.uniforms.mapLocalLightData.value;
    expect(binding.update(camera)).toEqual([first, second]);
    const uploaded = tex.version;
    binding.update(camera);
    expect(tex.version).toBe(uploaded);
    camera.z = -60;
    expect(binding.update(camera)).toEqual([second, first]);
    expect(tex.version).toBe(uploaded + 1);
    expect(binding.uniforms.mapLocalLightData.value).toBe(tex);
    expect((tex.image as { data: Float32Array }).data[7]).toBe(2);
    binding.dispose();
  });

  it('fades the last slot to zero as its two candidates exchange rank', () => {
    const near = Array.from({ length: 15 }, (_, i) => light([0, i * 8, 0]));
    const binding = createBakedLocalLightUniforms([
      ...near, light([-600, 0, 0], { bakedShadowIndex: 1 }), light([600, 0, 0], { bakedShadowIndex: 2 }),
    ]);
    const { mapLocalLightCount, mapLocalLightData, weights } = binding.uniforms;
    const last = MAX_BAKED_LOCAL_LIGHTS - 1;
    const read = (x: number) => {
      binding.update(new Vector3(x, 0, 0));
      return [(mapLocalLightData.value.image as { data: Float32Array }).data[last * 48 + 7], weights[last]!];
    };
    expect(read(-80)).toEqual([1, expect.closeTo(0.998, 2)]);
    expect(read(-1)).toEqual([1, expect.closeTo(0, 3)]);
    expect(read(0)).toEqual([1, 0]);
    expect(read(1)).toEqual([2, expect.closeTo(0, 3)]);
    expect(read(80)).toEqual([2, expect.closeTo(0.998, 2)]);
    expect(mapLocalLightCount.value).toBe(MAX_BAKED_LOCAL_LIGHTS);
    expect(weights[0]).toBe(1);
    binding.dispose();
  });

  it('shares projected cookie texels and retains analytic edges for a path-only cookie', () => {
    const cookie = 'materials/light.vtex#rgb32=' + 'ff8000'.repeat(32 * 32);
    const binding = createBakedLocalLightUniforms([
      light([1, 0, 0], { kind: 'Barn', cookie }),
      light([2, 0, 0], { kind: 'Rect', cookie }),
      light([3, 0, 0], { kind: 'Barn', cookie: 'materials/missing.vtex' }),
    ]);
    binding.update(new Vector3());
    const { data, height } = binding.uniforms.mapLocalLightData.value.image as { data: Float32Array; height: number };
    expect(height).toBe(16 + Math.ceil(32 * 32 / 12));
    expect([data[47], data[95], data[143]]).toEqual([7, 7, 3]);
    expect([...data.subarray(16 * 48, 16 * 48 + 3)]).toEqual([1, expect.closeTo(0.216, 3), 0]);
    binding.dispose();
  });

  it('compiles tslBakedLocalLights with an optional dynamic local shadow visibility callback to WGSL', () => {
    const binding = createBakedLocalLightUniforms([
      light([5, 30, 10], { kind: 'Barn' }),
      light([0, 50, 0], { kind: 'Spot' }),
    ]);
    const material = new MeshBasicNodeMaterial();
    material.fragmentNode = Fn(() => {
      const lit = tslBakedLocalLights(
        positionWorld,
        normalWorld,
        float(0.4),
        vec3(0.04),
        vec3(0.8),
        binding.uniforms,
        (idx) => float(idx).mul(0.0).add(0.75),
      );
      return vec4(lit, 1.0);
    })();

    const mesh = new Mesh(new BoxGeometry(1, 1, 1), material);
    const renderer = new WebGPURenderer({ canvas: { width: 1, height: 1, style: {} } as unknown as HTMLCanvasElement });
    (renderer as unknown as { hasFeature: () => boolean; backend: { renderer: unknown } }).hasFeature = () => true;
    (renderer as unknown as { backend: { renderer: unknown } }).backend.renderer = renderer;
    const builder = new WGSLNodeBuilder(mesh, renderer) as unknown as {
      camera: PerspectiveCamera;
      build(): void;
      fragmentShader: string;
    };
    builder.camera = new PerspectiveCamera();
    builder.build();

    expect(builder.fragmentShader).toContain('textureLoad');
    expect(builder.fragmentShader).toContain('0.75');
    mesh.geometry.dispose();
    material.dispose();
    binding.dispose();
  });
});
