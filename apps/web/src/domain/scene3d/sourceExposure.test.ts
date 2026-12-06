import { expect, it, vi } from 'vitest';
import {
  FloatType, PerspectiveCamera, RedFormat, RenderTarget, RGBAIntegerFormat, Texture, UnsignedIntType,
} from 'three';
import { Fn, vec4 } from 'three/tsl';
import { NodeMaterial, QuadMesh, WGSLNodeBuilder, WebGPURenderer } from 'three/webgpu';

import {
  SourceExposure, createSceneExposureUniforms, tslSceneExposure,
} from './sourceExposure';

const settings = { enabled: true, min: 0.7, max: 1.8, speedUp: 1.25, speedDown: 2, biasScale: 1, compensation: 0.5 };

function compileMaterialToWgsl(material: NodeMaterial, renderTarget: RenderTarget | null = null): string {
  const quad = new QuadMesh(material);
  const canvas = { width: 1, height: 1, style: {} } as unknown as HTMLCanvasElement;
  const renderer = new WebGPURenderer({ canvas });
  (renderer.backend as unknown as { renderer: WebGPURenderer }).renderer = renderer;
  renderer.hasFeature = () => false;
  renderer.setRenderTarget(renderTarget);
  const builder = new WGSLNodeBuilder(quad, renderer) as unknown as {
    camera: PerspectiveCamera;
    build(): void;
    fragmentShader: string;
  };
  builder.camera = new PerspectiveCamera();
  builder.build();
  return builder.fragmentShader;
}

function gpu(exposure: SourceExposure) {
  const backbuffer = new RenderTarget(2, 2);
  let current: RenderTarget | null = backbuffer;
  const draws: {
    target: RenderTarget;
    material: NodeMaterial;
    sceneColor: Texture;
    seconds: number;
    reset: boolean;
    previous: Texture;
  }[] = [];
  const renderer = {
    autoClear: true,
    getRenderTarget: () => current,
    setRenderTarget: (target: RenderTarget | null) => { current = target; },
    render: (quad: QuadMesh) => {
      draws.push({
        target: current!,
        material: quad.material as NodeMaterial,
        sceneColor: exposure.uniforms.sceneColor.value,
        seconds: exposure.uniforms.seconds.value,
        reset: exposure.uniforms.reset.value,
        previous: exposure.uniforms.previous.value,
      });
    },
  } as unknown as WebGPURenderer;
  return { renderer, backbuffer, draws };
}

it('compiles meter, reduce, adapt, and exposure reader TSL shaders cleanly to WGSL', () => {
  const exposure = new SourceExposure(settings);
  const uintTarget = new RenderTarget(1, 1, { format: RGBAIntegerFormat, type: UnsignedIntType, depthBuffer: false });
  const redFloatTarget = new RenderTarget(1, 1, { format: RedFormat, type: FloatType, depthBuffer: false });
  const reader = new NodeMaterial();
  const uniforms = createSceneExposureUniforms(1.25);
  reader.fragmentNode = Fn(() => {
    const exp = tslSceneExposure(uniforms);
    return vec4(exp, exp, exp, 1.0);
  })();
  try {
    const meterWgsl = compileMaterialToWgsl(exposure.meterMaterial, uintTarget);
    expect(meterWgsl).toContain('textureLoad');
    expect(meterWgsl).toContain('bitcast<u32>');
    expect(meterWgsl).toContain('0.2125');

    const reduceWgsl = compileMaterialToWgsl(exposure.reduceMaterial, uintTarget);
    expect(reduceWgsl).toContain('textureLoad');
    expect(reduceWgsl).toContain('bitcast<f32>');

    const adaptWgsl = compileMaterialToWgsl(exposure.adaptMaterial, redFloatTarget);
    expect(adaptWgsl).toContain('textureLoad');
    expect(adaptWgsl).toContain('0.18');
    expect(adaptWgsl).toContain('exp2');

    const readerWgsl = compileMaterialToWgsl(reader);
    expect(readerWgsl).toContain('textureLoad');
  } finally {
    exposure.dispose();
    uintTarget.dispose();
    redFloatTarget.dispose();
    reader.dispose();
  }
});

it('reduces every HDR texel through 16×16 integer tile and group sums and adapts from the previous 1×1 target with authored EV rates', () => {
  const exposure = new SourceExposure(settings);
  const { renderer, backbuffer, draws } = gpu(exposure);
  const sceneColor = new Texture({ width: 257, height: 73 });
  const first = exposure.render(renderer, sceneColor, null);
  const second = exposure.render(renderer, sceneColor, 1 / 64);
  expect(draws.map(({ target }) => [target.width, target.height, target.texture.format, target.texture.type])).toEqual([
    [17, 5, RGBAIntegerFormat, UnsignedIntType], [2, 1, RGBAIntegerFormat, UnsignedIntType], [1, 1, RedFormat, FloatType],
    [17, 5, RGBAIntegerFormat, UnsignedIntType], [2, 1, RGBAIntegerFormat, UnsignedIntType], [1, 1, RedFormat, FloatType],
  ]);
  expect(draws[0]!.sceneColor).toBe(sceneColor);
  expect(exposure.uniforms.pixelCount.value).toBe(257 * 73);
  expect(exposure.uniforms.bounds.value.toArray()).toEqual([0.7, 1.8]);
  expect(exposure.uniforms.rates.value.toArray()).toEqual([1.25, 2]);
  expect(exposure.uniforms.compensation.value).toBe(0.5);
  expect(draws[2]).toMatchObject({ reset: true, seconds: 0 });
  expect(draws[2]!.previous).not.toBe(first);
  expect(draws[5]).toMatchObject({ reset: false, previous: first, seconds: 1 / 64 });
  expect(second).toBe(draws[5]!.target.texture);
  expect(renderer.getRenderTarget()).toBe(backbuffer);
  expect(renderer.autoClear).toBe(true);
  exposure.dispose();
});

it('binds authored VPOST metering to both the statistics pass and exposure consumer', () => {
  const exposure = new SourceExposure({
    ...settings,
    metering: {
      minShadowLum: 0, maxShadowLum: 0.5, minHighlightLum: 2, maxHighlightLum: 6,
      exposureBiasShadows: 0.5, exposureBiasHighlights: -1,
    },
  });
  const { renderer } = gpu(exposure);
  exposure.render(renderer, new Texture({ width: 16, height: 16 }), null);
  expect(exposure.uniforms.meteringBounds.value.toArray()).toEqual([0.5, 2, 2, 0.25]);
  expect(exposure.uniforms.meteringBias.value.toArray()).toEqual([0.5, -1]);
  expect(exposure.uniforms.boundedMetering.value).toBe(true);
  exposure.dispose();
});

it('holds exposure through paused redraws, resets an explicit seek and disposes all targets and materials', () => {
  const exposure = new SourceExposure(settings);
  const { renderer, draws } = gpu(exposure);
  const sceneColor = new Texture({ width: 257, height: 73 });
  const first = exposure.render(renderer, sceneColor, null);
  expect(exposure.render(renderer, sceneColor, 0)).toBe(first);
  expect(draws).toHaveLength(3);
  const second = exposure.render(renderer, sceneColor, null);
  expect(draws[5]).toMatchObject({ reset: true, seconds: 0 });
  expect(second).not.toBe(first);
  const disposals = new Set(draws.flatMap(({ target, material }) => [target, material]));
  const listeners = [...disposals].map((resource) => {
    const listener = vi.fn();
    resource.addEventListener('dispose', listener);
    return listener;
  });
  expect(listeners).toHaveLength(7);
  exposure.dispose();
  for (const listener of listeners) expect(listener).toHaveBeenCalledOnce();
});

it('meters the same tick again on a material revision, explicit cut or reverse playback', () => {
  const exposure = new SourceExposure(settings);
  const { renderer, draws } = gpu(exposure);
  const scene = new Texture({ width: 257, height: 73 });
  const first = exposure.render(renderer, scene, 0, 41);
  expect(exposure.render(renderer, scene, 0, 41)).toBe(first);
  const updated = exposure.render(renderer, scene, 0, 42);
  expect(updated).not.toBe(first);
  expect(draws[5]).toMatchObject({ reset: true, seconds: 0 });
  expect(draws[5]!.previous).not.toBe(first);
  expect(exposure.render(renderer, scene, 0, 42)).toBe(updated);
  exposure.invalidate();
  expect(exposure.render(renderer, scene, 0, 42)).toBe(first);
  expect(draws[8]).toMatchObject({ reset: true, seconds: 0 });
  exposure.render(renderer, scene, -0.1, 42);
  expect(draws[11]).toMatchObject({ reset: true, seconds: 0 });
  exposure.dispose();
});
