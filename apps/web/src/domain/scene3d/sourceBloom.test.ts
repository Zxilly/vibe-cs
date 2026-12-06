import { expect, it, vi } from 'vitest';
import { Color, DepthTexture, HalfFloatType, PerspectiveCamera, RenderTarget, Texture } from 'three';
import { QuadMesh, WGSLNodeBuilder, WebGPURenderer, type NodeMaterial } from 'three/webgpu';

import { SourceBloom, sourceBloomStrengths, sourceEffectsOnlyBloom } from './sourceBloom';

function compileMaterialToWgsl(material: NodeMaterial): string {
  const quad = new QuadMesh(material);
  const canvas = { width: 1, height: 1, style: {} } as unknown as HTMLCanvasElement;
  const renderer = new WebGPURenderer({ canvas });
  (renderer.backend as unknown as { renderer: WebGPURenderer }).renderer = renderer;
  renderer.hasFeature = () => false;
  const builder = new WGSLNodeBuilder(quad, renderer) as unknown as {
    camera: PerspectiveCamera;
    build(): void;
    fragmentShader: string;
  };
  builder.camera = new PerspectiveCamera();
  builder.build();
  return builder.fragmentShader;
}

function gpu() {
  const backbuffer = new RenderTarget(8, 8);
  let current: RenderTarget | null = backbuffer;
  const clearColor = new Color(0x112233);
  let clearAlpha = 0.75;
  const draws: { target: RenderTarget; material: NodeMaterial }[] = [];
  const clear = vi.fn();
  const renderer = {
    autoClear: true,
    getRenderTarget: () => current,
    setRenderTarget: (target: RenderTarget | null) => { current = target; },
    getClearColor: (out: Color) => out.copy(clearColor),
    getClearAlpha: () => clearAlpha,
    setClearColor: (color: Color, alpha = 1) => { clearColor.copy(color); clearAlpha = alpha; },
    clear,
    render: (quad: QuadMesh) => {
      draws.push({ target: current!, material: quad.material as NodeMaterial });
    },
  } as unknown as WebGPURenderer;
  return { renderer, backbuffer, draws, clear, clearColor, getClearAlpha: () => clearAlpha };
}

it('compiles all five CS2 bloom TSL materials cleanly to WGSL', () => {
  const bloom = new SourceBloom();
  try {
    const thresholdWgsl = compileMaterialToWgsl(bloom.thresholdMaterial);
    expect(thresholdWgsl).toContain('0.125');
    expect(thresholdWgsl).toContain('0.59');

    const downsampleWgsl = compileMaterialToWgsl(bloom.downsampleMaterial);
    expect(downsampleWgsl).toContain('65504');

    const blurWgsl = compileMaterialToWgsl(bloom.blurMaterial);
    expect(blurWgsl).toContain('2.196197');
    expect(blurWgsl).toContain('0.529213');

    const tentWgsl = compileMaterialToWgsl(bloom.tentMaterial);
    expect(tentWgsl).toContain('3.1');
    expect(tentWgsl).toContain('0.0625');

    const finalWgsl = compileMaterialToWgsl(bloom.finalMaterial);
    expect(finalWgsl).toContain('0.25');
  } finally {
    bloom.dispose();
  }
});

it('executes threshold, 4-mip downsample/blur, and 3-stage upsample pyramid cleanly', () => {
  const { renderer, backbuffer, draws } = gpu();
  const bloom = new SourceBloom();
  const sceneColor = new Texture({ width: 512, height: 256 });
  const depth = new DepthTexture(512, 256);

  const output = bloom.render(
    renderer,
    sceneColor,
    null,
    512,
    256,
    1.2,
    { ...sourceEffectsOnlyBloom, skyboxStrength: 0.4 },
    1.1,
    null,
    depth,
  );

  // 1 threshold + (mip0: 2 blurs) + (mip1..3: 1 downsample + 2 blurs each = 9) + 3 upsamples = 15 draws
  expect(draws).toHaveLength(15);
  expect(draws[0]!.material).toBe(bloom.thresholdMaterial);
  expect([draws[0]!.target.width, draws[0]!.target.height, draws[0]!.target.texture.type]).toEqual([
    128, 64, HalfFloatType,
  ]);
  expect(draws[12]!.material).toBe(bloom.tentMaterial);
  expect(draws[13]!.material).toBe(bloom.tentMaterial);
  expect(draws[14]!.material).toBe(bloom.finalMaterial);
  expect(output).toBe(draws[14]!.target.texture);
  expect(renderer.getRenderTarget()).toBe(backbuffer);
  expect(renderer.autoClear).toBe(true);
  bloom.dispose();
});

it('clears the first scratch target without WebGL calls when the viewport is too small', () => {
  const { renderer, backbuffer, draws, clear, clearColor, getClearAlpha } = gpu();
  const bloom = new SourceBloom();
  const output = bloom.render(
    renderer,
    new Texture({ width: 32, height: 32 }),
    null,
    32,
    32,
    1,
    sourceEffectsOnlyBloom,
    1,
    null,
    null,
  );
  expect(draws).toHaveLength(0);
  expect(clear).toHaveBeenCalledExactlyOnceWith(true, false, false);
  expect(output.isTexture).toBe(true);
  expect(renderer.getRenderTarget()).toBe(backbuffer);
  expect(clearColor.getHex()).toBe(0x112233);
  expect(getClearAlpha()).toBe(0.75);
  bloom.dispose();
});

it('resolves bloom strengths by blend mode', () => {
  expect(sourceBloomStrengths({ ...sourceEffectsOnlyBloom, addStrength: 1, screenStrength: 2, blurStrength: 3, blendMode: 'add' })).toEqual([1, 0, 0]);
  expect(sourceBloomStrengths({ ...sourceEffectsOnlyBloom, addStrength: 1, screenStrength: 2, blurStrength: 3, blendMode: 'screen' })).toEqual([0, 2, 0]);
  expect(sourceBloomStrengths({ ...sourceEffectsOnlyBloom, addStrength: 1, screenStrength: 2, blurStrength: 3, blendMode: 'blur' })).toEqual([0, 0, 3]);
  expect(sourceBloomStrengths({ ...sourceEffectsOnlyBloom, addStrength: 1, screenStrength: 2, blurStrength: 3 })).toEqual([1, 2, 3]);
});
