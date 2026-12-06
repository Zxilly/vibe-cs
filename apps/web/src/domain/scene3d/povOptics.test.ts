import { expect, it, vi } from 'vitest';
import { PerspectiveCamera, type DataTexture, type Vector4 } from 'three';
import { QuadMesh, WGSLNodeBuilder, WebGPURenderer, type NodeMaterial } from 'three/webgpu';

import { nativeSpriteFixture } from '../../data/utilitySprites.fixture';
import {
  POV_WEAPON_ZOOM, PovScreenOverlayPass, povFlashAlpha, povFlashAlphas, povIronsightOpacity, povVerticalFov, povZoomFov,
  solvePovCameraAngles, solvePovEyeHeight, solveViewmodelBobAndSway,
} from './povOptics';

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

it('compiles sniper scope, rifle red dot, and flashbang TSL materials cleanly to WGSL', () => {
  const pass = new PovScreenOverlayPass();
  try {
    const sniperWgsl = compileMaterialToWgsl(pass.sniperMaterial);
    expect(sniperWgsl).toContain('fwidth');
    expect(sniperWgsl).toContain('0.65');
    expect(sniperWgsl).toContain('0.97');

    const rifleWgsl = compileMaterialToWgsl(pass.rifleMaterial);
    expect(rifleWgsl).toContain('fwidth');
    expect(rifleWgsl).toContain('0.0038');
    expect(rifleWgsl).toContain('0.15');

    const flashWgsl = compileMaterialToWgsl(pass.flashMaterial);
    expect(flashWgsl).toContain('0.04045');
    expect(flashWgsl).toContain('0.0031308');
  } finally {
    pass.dispose();
  }
});

it('evaluates the compiled AUG/shared lens and SG 553 glass opacity expressions', () => {
  const shared = { mode: 'ironsightPower', exponent: 0.5 } as const;
  const sg = { mode: 'ironsightScale', scale: 0.05 } as const;
  expect([0, 0.75, 1].map((sight) => povIronsightOpacity(shared, sight))).toEqual([1, 0.5, 0]);
  expect([0, 0.75, 1].map((sight) => povIronsightOpacity(sg, sight))).toEqual([0.05, 0.0125, 0]);
});

it.each([
  [9, 40, 10, true, [0.05, 0.05, 0.05]],
  [11, 40, 15, true, [0.05, 0.05, 0.05]],
  [38, 40, 15, true, [0.05, 0.05, 0.05]],
  [40, 40, 15, true, [0.05, 0.05, 0.05]],
  [8, 45, 90, false, [0.06, 0.10, 0]],
  [39, 45, 90, false, [0.06, 0.10, 0]],
] as const)('uses the Source 4:3 optics for item %i', (item, zoom1, zoom2, hide, times) => {
  expect(povZoomFov(item, 0)).toBe(90);
  expect(povZoomFov(item, 1)).toBe(zoom1);
  expect(povZoomFov(item, 2)).toBe(zoom2);
  expect(POV_WEAPON_ZOOM[item]).toMatchObject({ hideViewModelWhenZoomed: hide, zoomTime: times });
});

it('preserves vertical projection between apertures', () => {
  expect(povZoomFov(7, 2)).toBe(90);
  expect(povVerticalFov(90)).toBeCloseTo(73.7397953, 7);
  const wide = 2 * Math.atan(16 / 9 * Math.tan(povVerticalFov(90) * Math.PI / 360)) * 180 / Math.PI;
  expect(wide).toBeCloseTo(106.2602047, 7);
  expect(povVerticalFov(10)).toBeLessThan(povVerticalFov(40));
});

it('prefers a usable native eye offset and clamps the crouch fallback', () => {
  expect(solvePovEyeHeight(0, 55.25)).toBe(55.25);
  expect(solvePovEyeHeight(-1)).toBe(64);
  expect(solvePovEyeHeight(1.1, null)).toBe(46);
  for (const missing of [NaN, Infinity, 0, 100]) expect(solvePovEyeHeight(0.5, missing)).toBe(55);
});

it('wraps yaw and constrains downward pitch without reflecting across the pole', () => {
  const out = { yaw: 0, pitch: 0 };
  expect(solvePovCameraAngles(179, 88, 5, 3, out)).toBe(out);
  expect(out).toEqual({ yaw: -178, pitch: 89.9 });
  expect(solvePovCameraAngles(-179, -88, -5, -3)).toEqual({ yaw: 178, pitch: -89.9 });
  expect(solvePovCameraAngles(15, 6, -2, 4)).toEqual({ yaw: 19, pitch: 4 });
});

it('repeats viewmodel pose after a seek and dampens gait in crouch or in air', () => {
  const evaluate = (time: number, airborne = false, duck = 0) =>
    solveViewmodelBobAndSway(240, 0, airborne, duck, 55, -30, time);
  const first = evaluate(2.188);
  expect(evaluate(2.30)).not.toEqual(first);
  expect(evaluate(2.188)).toEqual(first);
  expect(Math.abs(evaluate(2.188, false, 1).z)).toBeLessThan(Math.abs(first.z));
  expect(evaluate(2.188, true).z).toBe(0);
  const out = { ...first };
  expect(solveViewmodelBobAndSway(0, 120, true, 0, 0, 0, 2, out)).toBe(out);
  expect(out.y).toBeLessThan(0);
  expect(out.pitch).toBeGreaterThan(0);
});

it('has a finite in-eye flash hold and scales its smooth fade to the event duration', () => {
  expect(povFlashAlpha(2, 128)).toBeCloseTo(128 / 255);
  expect(povFlashAlpha(1, 255)).toBe(1);
  const samples = [0.75, 0.5, 0.25, 0.01, 0].map((seconds) => povFlashAlpha(seconds, 255));
  for (let i = 1; i < samples.length; i++) expect(samples[i]).toBeLessThan(samples[i - 1]!);
  expect(samples.at(-1)).toBe(0);
  expect(povFlashAlpha(3, 0)).toBe(0);
  expect(povFlashAlpha(-1, 256)).toBe(0);
  expect(povFlashAlpha(3.5, 255, 4)).toBe(1);
  expect(povFlashAlpha(1.75, 255, 4)).toBeCloseTo(0.5);
  expect(povFlashAlpha(0.1, 128, 4)).toBeLessThan(0.01);
  expect(povFlashAlpha(0.1, 128, 0.2)).toBeGreaterThan(0.3);
});

it('interpolates camera zoom from the previous level using the destination VData time', () => {
  expect(povZoomFov(9, 1, { fromLevel: 0, elapsedSeconds: 0 })).toBe(90);
  expect(povZoomFov(9, 1, { fromLevel: 0, elapsedSeconds: 0.025 })).toBe(65);
  expect(povZoomFov(9, 2, { fromLevel: 1, elapsedSeconds: 0.05 })).toBe(10);
  expect(povZoomFov(8, 0, { fromLevel: 1, elapsedSeconds: 0.03 })).toBe(67.5);
});

it('draws only active overlays with the aperture aspect and leaves renderer state intact', () => {
  let renderedMaterial: NodeMaterial | undefined;
  const render = vi.fn((quad: QuadMesh) => { renderedMaterial = quad.material as NodeMaterial; });
  const copyFramebufferToTexture = vi.fn();
  const renderer = {
    autoClear: true,
    render,
    copyFramebufferToTexture,
    getRenderTarget: () => null,
    getPixelRatio: () => 1,
    getViewport: (out: Vector4) => out.set(42, 6, 1600, 900),
  } as unknown as WebGPURenderer;

  const pass = new PovScreenOverlayPass();
  const state = {
    hideViewModelWhenZoomed: false, scopeAlpha: 1, flashRemaining: 0, flashMaxAlpha: 255,
    scopeInaccuracy: 0.5, movement: 0,
  };
  pass.render(renderer, 1600, 900, state);
  expect(render).not.toHaveBeenCalled();
  pass.render(renderer, 900, 1600, { ...state, hideViewModelWhenZoomed: true });
  expect(render).not.toHaveBeenCalled();

  const sprites = nativeSpriteFixture();
  pass.setNativeSprites(sprites);
  pass.render(renderer, 900, 1600, { ...state, hideViewModelWhenZoomed: true });
  const material = renderedMaterial!;
  expect(material).toBe(pass.sniperMaterial);
  const lensSize = 900 * (790 / 972);
  expect(pass.uniforms.apertureScale.value.toArray()).toEqual([900 / lensSize, 1600 / lensSize]);
  expect(pass.uniforms.scope.value).toBe(1);
  expect(pass.uniforms.lineBlur.value).toBe(0.5);

  pass.render(renderer, 900, 1600, { ...state, hideViewModelWhenZoomed: true, scopeInaccuracy: 0, movement: 0 });
  expect(pass.uniforms.lineBlur.value).toBe(0);
  pass.render(renderer, 900, 1600, { ...state, hideViewModelWhenZoomed: true, scopeInaccuracy: 0, movement: 0.55 });
  expect(pass.uniforms.lineBlur.value).toBeCloseTo(0.5);
  pass.render(renderer, 900, 1600, { ...state, scopeTransition: { item: 9, fromLevel: 1, toLevel: 0, elapsedSeconds: 0.025 } });
  expect(pass.uniforms.scope.value).toBe(0.5);

  for (const key of ['scopeCircle', 'scopeLens', 'scopeLineBlur'] as const) {
    const tex = pass.uniforms[key].value as unknown as DataTexture;
    expect(tex.image.data).toBe(sprites.native.textures[key].mips[0]!.data);
  }
  expect(material.depthTest).toBe(false);
  expect(material.toneMapped).toBe(false);

  const flashed = { ...state, flashOnsetTick: 101, flashRemaining: 4, flashDuration: 5, flashViewId: 'player1' };
  pass.render(renderer, 1600, 900, { ...state, flashCaptureOnsetTick: 101, flashViewId: 'player1' });
  const [screenshot, origin] = copyFramebufferToTexture.mock.calls[0]!;
  expect(origin.toArray()).toEqual([42, 6]);
  pass.render(renderer, 1600, 900, flashed);
  const flash = renderedMaterial!;
  expect(flash).toBe(pass.flashMaterial);
  expect(flash).not.toBe(material);
  expect(pass.uniforms.flashAlpha.value).toBeCloseTo(0.072);
  expect(pass.uniforms.screenshotAlpha.value).toBeCloseTo(povFlashAlphas(flashed)[1]);
  expect(pass.uniforms.flashFrame.value).toBe(screenshot);
  expect(pass.uniforms.sceneFrame.value).not.toBe(screenshot);

  pass.render(renderer, 1600, 900, { ...flashed, flashRemaining: 0.62, flashViewId: 'player2' });
  expect(pass.uniforms.flashAlpha.value).toBeLessThan(0.003);
  expect(pass.uniforms.screenshotAlpha.value).toBe(0);
  pass.render(renderer, 1600, 900, { ...state, flashRemaining: 1, flashMode: 'in-eye' });
  expect(pass.uniforms.flashAlpha.value).toBeCloseTo(1);

  render.mockClear();
  pass.render(renderer, 1600, 900, { ...state, flashRemaining: 1, observerFlashOpacity: 0 });
  pass.render(renderer, 1600, 900, { ...state, flashRemaining: -1, flashMode: 'in-eye' });
  expect(render).not.toHaveBeenCalled();
  expect(pass.uniforms.apertureScale.value.toArray()).toEqual([1600 / lensSize, 900 / lensSize]);
  expect(renderer.autoClear).toBe(true);

  render.mockImplementationOnce(() => { throw new Error('GPU stopped'); });
  expect(() => pass.render(renderer, 1600, 900, { ...state, flashRemaining: 1 })).toThrow('GPU stopped');
  expect(renderer.autoClear).toBe(true);

  const released = vi.fn();
  pass.sniperMaterial.addEventListener('dispose', released);
  pass.rifleMaterial.addEventListener('dispose', released);
  pass.flashMaterial.addEventListener('dispose', released);
  pass.dispose();
  expect(released).toHaveBeenCalledTimes(3);
});

it.each([8, 39])('renders item %i as a rifle sight with a fading reticle and motion blur', (item) => {
  let material: NodeMaterial | undefined;
  const render = vi.fn((quad: QuadMesh) => { material = quad.material as NodeMaterial; });
  const renderer = { autoClear: true, render } as unknown as WebGPURenderer;
  const pass = new PovScreenOverlayPass();
  const state = {
    hideViewModelWhenZoomed: false, scopeAlpha: 0, flashRemaining: 0, flashMaxAlpha: 0,
    scopeInaccuracy: 0, movement: 0,
  };
  const rifleScope = { item, zoomLevel: 1 };
  const draw = (overrides: Partial<Parameters<PovScreenOverlayPass['render']>[3]> = {}) => {
    render.mockClear();
    pass.render(renderer, 1728, 972, { ...state, rifleScope, ...overrides });
    return render.mock.calls.length === 0 ? 0 : pass.uniforms.sightOpacity.value;
  };
  try {
    expect(draw()).toBe(1);
    expect(material).toBe(pass.rifleMaterial);
    expect(pass.uniforms.dotColor.value.toArray()).toEqual([0.32, 1, 0.09]);
    expect(pass.uniforms.sightBlur.value).toBe(0);
    expect(draw({ rifleScope: { ...rifleScope, dotColor: [1, 0, 0] }, movement: 0.55 })).toBe(1);
    expect(pass.uniforms.dotColor.value.toArray()).toEqual([1, 0, 0]);
    expect(pass.uniforms.sightBlur.value).toBeCloseTo(0.5);
    draw({ scopeInaccuracy: 0.8 });
    expect(pass.uniforms.sightBlur.value).toBe(0.8);
    const entering = [0, 0.025, 0.05, 0.075, 0.1].map((elapsedSeconds) =>
      draw({ scopeTransition: { item, fromLevel: 0, toLevel: 1, elapsedSeconds } }));
    expect(entering).toEqual([0, 0.15625, 0.5, expect.closeTo(0.84375), 1]);
    const exiting = [0, 0.015, 0.03, 0.045, 0.06].map((elapsedSeconds) =>
      draw({ rifleScope: { item, zoomLevel: 0 }, scopeTransition: { item, fromLevel: 1, toLevel: 0, elapsedSeconds } }));
    expect(exiting).toEqual([1, 0.84375, 0.5, expect.closeTo(0.15625), 0]);
    expect(draw({ rifleScope: { item, zoomLevel: 0 } })).toBe(0);
  } finally {
    pass.dispose();
  }
});

it.each([9, 11, 38, 40])('restores the same sniper material and uniforms for item %i after a rifle sight', (item) => {
  let material: NodeMaterial | undefined;
  const render = (quad: QuadMesh) => { material = quad.material as NodeMaterial; };
  const renderer = { autoClear: true, render } as unknown as WebGPURenderer;
  const pass = new PovScreenOverlayPass();
  pass.setNativeSprites(nativeSpriteFixture());
  const state = {
    hideViewModelWhenZoomed: true, scopeAlpha: 1, flashRemaining: 0, flashMaxAlpha: 0,
    scopeInaccuracy: 0.2, movement: 0.6, scopeTransition: { item, fromLevel: 0, toLevel: 1, elapsedSeconds: 0.025 },
  };
  const snapshot = () => [
    pass.uniforms.scope.value,
    pass.uniforms.lineBlur.value,
    pass.uniforms.lineBlurWidth.value,
    pass.uniforms.apertureScale.value.toArray(),
    pass.uniforms.scopeCircle.value,
  ];
  try {
    pass.render(renderer, 1728, 972, state);
    const sniper = material;
    const before = snapshot();
    expect(before[0]).toBe(0.5);
    pass.render(renderer, 1200, 800, {
      ...state, hideViewModelWhenZoomed: false, scopeAlpha: 0,
      scopeTransition: { item: 8, fromLevel: 1, toLevel: 0, elapsedSeconds: 0.015 },
    });
    expect(material).not.toBe(sniper);
    pass.render(renderer, 1728, 972, state);
    expect(material).toBe(sniper);
    expect(snapshot()).toEqual(before);
  } finally {
    pass.dispose();
  }
});
