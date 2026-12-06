import { BoxGeometry, Mesh, MeshBasicMaterial, PerspectiveCamera, Vector2, Vector3, Vector4 } from 'three';
import { Fn, float, positionView, positionWorld, uniform, uv, vec2, vec3, vec4 } from 'three/tsl';
import { MeshBasicNodeMaterial, WGSLNodeBuilder, WebGPURenderer } from 'three/webgpu';
import { describe, expect, it } from 'vitest';

import {
  isNodeMaterial,
  isWebGpuBackend,
  tslClipPlaneDiscard,
  tslDepthKey,
  tslLinearToSrgb,
  tslMapTonemap,
  tslOctahedralNormal,
  tslTangentFrame,
  tslViewDepth,
} from './tslCommon';

describe('tslCommon node builders', () => {
  it('constructs Source 2 octahedral normal decode nodes cleanly', () => {
    const encoded = uniform(new Vector2(128 / 255, 128 / 255));
    const node = tslOctahedralNormal(encoded);

    expect(node).toBeDefined();
    expect(node.isNode).toBe(true);
  });

  it('constructs IEC sRGB transfer nodes cleanly', () => {
    const linear = uniform(new Vector3(0.18, 0.5, 0.9));
    const node = tslLinearToSrgb(linear);

    expect(node).toBeDefined();
    expect(node.isNode).toBe(true);
  });

  it('constructs CS2 map tonemap nodes cleanly', () => {
    const hdr = uniform(new Vector3(1.2, 0.8, 0.4));
    const toneCurve = uniform(new Vector4(0.1, 0.2, 0.3, 0.4));
    const toneRange = uniform(new Vector4(0.05, 2.8, 11.2, 1.0));
    const node = tslMapTonemap(hdr, toneCurve, toneRange);

    expect(node).toBeDefined();
    expect(node.isNode).toBe(true);
  });

  it('constructs view-depth and bilateral AO depth-key nodes cleanly', () => {
    const rawDepth = float(0.5);
    const projection = uniform(new Vector2(4, 1 - 4 / 16384));
    const viewZ = tslViewDepth(rawDepth, projection);
    const key = tslDepthKey(viewZ);

    expect(viewZ.isNode).toBe(true);
    expect(key.isNode).toBe(true);
  });

  it('constructs screen-space TBN tangent frame nodes cleanly', () => {
    const uvNode = vec2(0.5, 0.5);
    const normalNode = vec3(0, 1, 0);
    const viewPosNode = vec3(0, 0, -10);
    const basis = tslTangentFrame(uvNode, normalNode, viewPosNode);

    expect(basis).toBeDefined();
    expect(basis.isNode).toBe(true);
  });

  it('constructs cutaway clip-plane discard nodes standalone and inside Fn bodies', () => {
    const worldPos = vec3(0, 120, 0);
    const clipPlane = uniform(new Vector4(0, -1, 0, 100));

    const standalone = tslClipPlaneDiscard(worldPos, clipPlane);
    expect(standalone).toBeDefined();
    expect(standalone.isNode).toBe(true);

    const wrapped = Fn(() => {
      tslClipPlaneDiscard(worldPos, clipPlane);
      return vec4(1, 1, 1, 1);
    });
    const composed = wrapped();
    expect(composed).toBeDefined();
    expect(composed.isNode).toBe(true);
  });

  it('composes all helper nodes inside a NodeMaterial fragment graph without throwing', () => {
    const material = new MeshBasicNodeMaterial();
    const toneCurve = uniform(new Vector4(0.1, 0.2, 0.3, 0.4));
    const toneRange = uniform(new Vector4(0.05, 2.8, 11.2, 1.0));
    const clipPlane = uniform(new Vector4(0, -1, 0, 1e7));
    const projection = uniform(new Vector2(4, 1 - 4 / 16384));

    material.fragmentNode = Fn(() => {
      tslClipPlaneDiscard(positionWorld, clipPlane);
      const decoded = tslOctahedralNormal(vec2(0.5, 0.5));
      const tbn = tslTangentFrame(uv(), vec3(0, 1, 0), positionView);
      const worldNormal = tbn.mul(decoded);
      const key = tslDepthKey(tslViewDepth(float(0.5), projection));
      const lit = worldNormal.abs().add(key);
      const srgb = tslLinearToSrgb(tslMapTonemap(lit, toneCurve, toneRange));
      return vec4(srgb, 1.0);
    })();

    expect(material.fragmentNode).toBeDefined();
    expect(material.fragmentNode.isNode).toBe(true);

    const mesh = new Mesh(new BoxGeometry(1, 1, 1), material);
    const canvas = { width: 1, height: 1, style: {} } as unknown as HTMLCanvasElement;
    const renderer = new WebGPURenderer({ canvas });
    const builder = new WGSLNodeBuilder(mesh, renderer) as unknown as {
      camera: PerspectiveCamera;
      build(): void;
      fragmentShader: string;
    };
    builder.camera = new PerspectiveCamera();
    builder.build();

    expect(builder.fragmentShader).toContain('discard');
    expect(builder.fragmentShader).toContain('dpdx');
    expect(builder.fragmentShader).toContain('dpdy');
    expect(builder.fragmentShader).toContain('1.00392163');
    expect(builder.fragmentShader).toContain('0.0031308');
    expect(builder.fragmentShader).toContain('0.0002');

    mesh.geometry.dispose();
    material.dispose();
  });
});

describe('tslCommon runtime guards', () => {
  it('detects WebGPU backends safely across renderer shapes', () => {
    expect(isWebGpuBackend(null)).toBe(false);
    expect(isWebGpuBackend(undefined)).toBe(false);
    expect(isWebGpuBackend({})).toBe(false);
    expect(isWebGpuBackend({ backend: null })).toBe(false);
    expect(isWebGpuBackend({ backend: { isWebGLBackend: true } })).toBe(false);
    expect(isWebGpuBackend({ backend: { isWebGPUBackend: false } })).toBe(false);
    expect(isWebGpuBackend({ backend: { isWebGPUBackend: true } })).toBe(true);
  });

  it('distinguishes NodeMaterial instances from classic Three materials', () => {
    const nodeMaterial = new MeshBasicNodeMaterial();
    const classicMaterial = new MeshBasicMaterial();

    expect(isNodeMaterial(nodeMaterial)).toBe(true);
    expect(isNodeMaterial(classicMaterial)).toBe(false);
    expect(isNodeMaterial(null)).toBe(false);
    expect(isNodeMaterial(undefined)).toBe(false);
    expect(isNodeMaterial({})).toBe(false);

    nodeMaterial.dispose();
    classicMaterial.dispose();
  });
});
