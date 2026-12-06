import { BoxGeometry, Mesh, PerspectiveCamera, Vector3 } from 'three';
import { Fn, float, uniform, vec3, vec4 } from 'three/tsl';
import { MeshBasicNodeMaterial, WGSLNodeBuilder, WebGPURenderer } from 'three/webgpu';
import { describe, expect, it } from 'vitest';

import {
  tslGlassAdditiveTint, tslGlassFresnel, tslGlassSunReflection, tslGlassTransmission,
} from './mapGlassShader';

function compileWgsl(material: MeshBasicNodeMaterial): string {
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
  mesh.geometry.dispose();
  return builder.fragmentShader;
}

describe('csgo_glass 0-4 TSL', () => {
  it('compiles Fresnel, Snell transmission, additive tint, and sun specular cleanly to WGSL', () => {
    const material = new MeshBasicNodeMaterial();
    const tint = uniform(new Vector3(0.7, 0.85, 0.9));
    const n = uniform(new Vector3(0, 1, 0));
    const view = uniform(new Vector3(0, 0.6, 0.8));
    const sunDir = uniform(new Vector3(0.3, 0.9, 0.2));
    const sunCol = uniform(new Vector3(2.0, 1.9, 1.8));

    material.fragmentNode = Fn(() => {
      const f = tslGlassFresnel(float(0.5));
      const transmitted = tslGlassTransmission(tint, float(0.5), float(0.7), float(0.2));
      const additive = tslGlassAdditiveTint(tint, transmitted.rgb, float(0.2), vec3(0.8));
      const spec = tslGlassSunReflection(n, view, float(0.5), float(0.15), sunDir, sunCol, float(1.0));
      return vec4(additive.add(spec).add(f), transmitted.w);
    })();

    const wgsl = compileWgsl(material);
    expect(wgsl).toContain('0.04');
    expect(wgsl).toContain('0.4444444');
    expect(wgsl).toContain('0.2125');
    expect(wgsl).toContain('1.6');
    material.dispose();
  });
});
