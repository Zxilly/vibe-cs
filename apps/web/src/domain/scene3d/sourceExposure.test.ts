import { expect, it, vi } from 'vitest';
import { FloatType, RedFormat, RGFormat, Texture, WebGLRenderTarget, type Mesh, type RawShaderMaterial,
  type Scene, type WebGLRenderer } from 'three';

import { SourceExposure } from './sourceExposure';

const settings = { enabled: true, min: 0.7, max: 1.8, speedUp: 1.25, speedDown: 2, biasScale: 1 };

function gpu() {
  const backbuffer = new WebGLRenderTarget(2, 2);
  let current: WebGLRenderTarget | null = backbuffer;
  const draws: { target: WebGLRenderTarget; material: RawShaderMaterial; seconds: number | undefined;
    reset: boolean | undefined; previous: Texture | null | undefined }[] = [];
  const renderer = {
    autoClear: true,
    getRenderTarget: () => current,
    setRenderTarget: (target: WebGLRenderTarget | null) => { current = target; },
    render: (scene: Scene) => {
      const material = (scene.children[0] as Mesh<never, RawShaderMaterial>).material;
      const { seconds, reset, previous } = material.uniforms;
      draws.push({ target: current!, material, seconds: seconds?.value, reset: reset?.value, previous: previous?.value });
    },
  } as unknown as WebGLRenderer;
  return { renderer, backbuffer, draws };
}

it('reduces 16×9 float tiles and adapts from the previous 1×1 target with authored EV rates', () => {
  const { renderer, backbuffer, draws } = gpu();
  const exposure = new SourceExposure(settings);
  const sceneColor = new Texture();
  const first = exposure.render(renderer, sceneColor, null);
  const second = exposure.render(renderer, sceneColor, 1 / 64);
  expect(draws.map(({ target }) => [target.width, target.height, target.texture.format, target.texture.type])).toEqual([
    [16, 9, RGFormat, FloatType], [1, 1, RedFormat, FloatType],
    [16, 9, RGFormat, FloatType], [1, 1, RedFormat, FloatType],
  ]);
  expect(draws[0]!.material.uniforms['sceneColor']?.value).toBe(sceneColor);
  expect(draws[1]!.material.uniforms['bounds']?.value.toArray()).toEqual([0.7, 1.8]);
  expect(draws[1]!.material.uniforms['rates']?.value.toArray()).toEqual([1.25, 2]);
  expect(draws[1]).toMatchObject({ reset: true, previous: null, seconds: 0 });
  expect(draws[3]).toMatchObject({ reset: false, previous: first, seconds: 1 / 64 });
  expect(second).toBe(draws[3]!.target.texture);
  expect(renderer.getRenderTarget()).toBe(backbuffer);
  expect(renderer.autoClear).toBe(true);
  exposure.dispose();
});

it('passes VPOST luminance ramps and EV bias to the weighted tile meter and its reduction', () => {
  const { renderer, draws } = gpu();
  const metering = {
    minShadowLum: 0.02, maxShadowLum: 0.52, minHighlightLum: 2, maxHighlightLum: 6,
    exposureBiasShadows: 0.5, exposureBiasHighlights: -1,
  };
  const exposure = new SourceExposure({ ...settings, ...metering });
  const color = new Texture();
  const first = exposure.render(renderer, color, 0);
  const meter = draws[0]!.material.uniforms;
  const adapt = draws[1]!.material.uniforms;
  expect(meter.meteringBounds?.value.toArray()).toEqual([0.52, 2, 2, 0.25]);
  expect(meter.meteringBias?.value.toArray()).toEqual([0.5, -1]);
  expect(meter.boundedMetering?.value).toBe(true);
  expect(adapt.boundedMetering).toBe(meter.boundedMetering);
  exposure.setMetering({ ...metering });
  expect(exposure.render(renderer, color, 0)).toBe(first);
  expect(draws).toHaveLength(2);
  exposure.setMetering({ ...metering, exposureBiasHighlights: 0.5 });
  expect(exposure.render(renderer, color, 0)).not.toBe(first);
  expect(draws[3]).toMatchObject({ reset: true, previous: null });
  exposure.setMetering(null);
  expect(exposure.render(renderer, color, 0)).toBe(first);
  expect(meter.boundedMetering?.value).toBe(false);
  expect(draws[5]).toMatchObject({ reset: true, previous: null });
  exposure.dispose();
});

it('keeps default and zero VPOST bounds unweighted, and accepts a single valid range', () => {
  const { renderer, draws } = gpu();
  const exposure = new SourceExposure(settings);
  const color = new Texture();
  const first = exposure.render(renderer, color, null);
  const meter = draws[0]!.material.uniforms;
  expect(meter.boundedMetering?.value).toBe(false);
  exposure.setMetering({ minShadowLum: 0, maxShadowLum: 0, minHighlightLum: 1, maxHighlightLum: Infinity });
  expect(exposure.render(renderer, color, 0)).toBe(first);
  exposure.setMetering({ minHighlightLum: 2, maxHighlightLum: 8, exposureBiasHighlights: NaN });
  expect(exposure.render(renderer, color, 0)).not.toBe(first);
  expect(meter.boundedMetering?.value).toBe(true);
  expect(meter.meteringBounds?.value.toArray()).toEqual([0, 0, 2, 1 / 6]);
  expect(meter.meteringBias?.value.toArray()).toEqual([0, 0]);
  exposure.dispose();
});

it('holds exposure through paused redraws, resets an explicit seek and disposes both targets', () => {
  const { renderer, draws } = gpu();
  const exposure = new SourceExposure(settings);
  const sceneColor = new Texture();
  const first = exposure.render(renderer, sceneColor, null);
  expect(exposure.render(renderer, sceneColor, 0)).toBe(first);
  expect(draws).toHaveLength(2);
  const second = exposure.render(renderer, sceneColor, null);
  expect(draws[3]).toMatchObject({ reset: true, seconds: 0 });
  expect(second).not.toBe(first);
  const disposals = new Set(draws.flatMap(({ target, material }) => [target, material]));
  const listeners = [...disposals].map((resource) => {
    const listener = vi.fn();
    resource.addEventListener('dispose', listener);
    return listener;
  });
  expect(listeners).toHaveLength(5);
  exposure.dispose();
  for (const listener of listeners) expect(listener).toHaveBeenCalledOnce();
});

it('meters the same tick again on a material revision, explicit cut or reverse playback', () => {
  const { renderer, draws } = gpu();
  const exposure = new SourceExposure(settings);
  const scene = new Texture();
  const first = exposure.render(renderer, scene, 0, 41);
  expect(exposure.render(renderer, scene, 0, 41)).toBe(first);
  const updated = exposure.render(renderer, scene, 0, 42);
  expect(updated).not.toBe(first);
  expect(draws[3]).toMatchObject({ reset: true, seconds: 0, previous: null });
  expect(exposure.render(renderer, scene, 0, 42)).toBe(updated);
  exposure.invalidate();
  expect(exposure.render(renderer, scene, 0, 42)).toBe(first);
  expect(draws[5]).toMatchObject({ reset: true, seconds: 0, previous: null });
  exposure.render(renderer, scene, -0.1, 42);
  expect(draws[7]).toMatchObject({ reset: true, seconds: 0, previous: null });
  exposure.dispose();
});
