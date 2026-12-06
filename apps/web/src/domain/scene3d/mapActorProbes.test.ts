import { BoxGeometry, Mesh, PerspectiveCamera, RGBFormat, UnsignedInt5999Type } from 'three';
import { Fn, normalWorld, positionWorld } from 'three/tsl';
import { MeshBasicNodeMaterial, WGSLNodeBuilder, WebGPURenderer } from 'three/webgpu';
import { expect, it, vi } from 'vitest';

import type { MapLightProbe } from '../../data/mapSceneBinary';
import {
  createDirectionalActorProbeUniforms, setActorLightProbeVolume, tslEvaluateDirectionalActorProbe,
} from './mapActorProbes';

it('uploads all six RGB9_E5 faces at the same voxel, preserves volume selection order, and compiles to WGSL', () => {
  const inner: MapLightProbe = {
    origin: [12, 24, 48], rows: [[0, 1, 0], [-1, 0, 0], [0, 0, 1]], scales: [2, 1, 1],
    mins: [-1, 0, 0], maxs: [1, 1, 1], dimensions: [2, 1, 1],
    irradiance: new Uint32Array([1, 2, 31, 4, 5, 7, 11, 22, 41, 44, 55, 17]),
    sunDimensions: [2, 1, 1], sun: new Uint8Array([0, 255]),
  };
  const outer: MapLightProbe = {
    ...inner, dimensions: [1, 1, 2], irradiance: new Uint32Array(12), sunDimensions: [1, 1, 1], sun: new Uint8Array([42]),
  };
  const uniforms = createDirectionalActorProbeUniforms();
  const source = [inner, outer];
  setActorLightProbeVolume(uniforms, source);
  expect(uniforms.actorProbeBoxCount.value).toBe(2);
  const cube = uniforms.actorProbeCube.value;
  expect(cube.format).toBe(RGBFormat);
  expect(cube.type).toBe(UnsignedInt5999Type);
  const [width, height] = uniforms.actorProbeFaceSize.value.toArray();
  const data = (cube.image as { data: Uint32Array }).data;
  const boxes = (uniforms.actorProbeBoxes.value.image as { data: Float32Array }).data;
  const [x, y, z] = boxes.slice(16, 19) as unknown as [number, number, number];
  expect([...boxes.subarray(0, 4)]).toEqual([0, 0.25, 0, -5.5]);
  expect([...boxes.subarray(20, 23)]).toEqual(inner.dimensions);
  for (let face = 0; face < 6; face++) {
    const at = x + (face % 3) * width + 3 * width * (y + height * (Math.floor(face / 3) + 2 * z));
    expect([data[at], data[at + 1]]).toEqual([inner.irradiance[face], inner.irradiance[6 + face]]);
  }
  const sun = (uniforms.actorProbeSun.value.image as { data: Uint8Array }).data;
  const offset = x + width * (y + height * z);
  expect([...sun.subarray(offset, offset + 2)]).toEqual([0, 255]);

  // Verify TSL evaluation compiles cleanly to WGSL
  const material = new MeshBasicNodeMaterial();
  material.fragmentNode = Fn(() => tslEvaluateDirectionalActorProbe(positionWorld, normalWorld, uniforms))();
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
  expect(builder.fragmentShader).toContain('textureSampleLevel');
  mesh.geometry.dispose();
  material.dispose();

  const dispose = vi.spyOn(cube, 'dispose');
  setActorLightProbeVolume(uniforms, source);
  expect(uniforms.actorProbeCube.value).toBe(cube);
  setActorLightProbeVolume(uniforms, null);
  expect(dispose).toHaveBeenCalledOnce();
  expect(uniforms.actorProbeBoxCount.value).toBe(0);
});
