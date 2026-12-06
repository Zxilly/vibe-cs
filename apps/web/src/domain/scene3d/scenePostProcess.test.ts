import { afterEach, expect, it, vi } from 'vitest';
import {
  DepthTexture, Group, Mesh, PerspectiveCamera, Scene, Texture, Vector2,
  type BufferGeometry, type RenderTarget,
} from 'three';
import {
  QuadMesh, WGSLNodeBuilder, WebGPURenderer, type MeshBasicNodeMaterial, type NodeMaterial,
} from 'three/webgpu';
import { Upscaler } from '@pmndrs/upscaler';

import type { MapLighting } from '../../data/mapSceneBinary';
import { SCENE3D_QUALITY_PRESETS } from './scene3dQuality';
import { ScenePostProcess, fsrQualityMode } from './scenePostProcess';
import { SourceBloom, sourceEffectsOnlyBloom } from './sourceBloom';
import { SourceExposure } from './sourceExposure';

const lighting: MapLighting = {
  sunColor: [1, 1, 1],
  sunDirection: [0, 1, 0],
  colorCorrection: null,
  bloom: null,
  lightmap: null,
  exposure: { enabled: false, min: 1, max: 1, speedUp: 0, speedDown: 0, biasScale: 1, compensation: 1 },
  tonemap: {
    scale: 2.8, shoulder: 0.15, linearStrength: 0.5, linearAngle: 0.1,
    toeStrength: 0.2, toeNum: 0.02, toeDen: 0.3, white: 4,
  },
};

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

function gpu(options: { readonly webGpu?: boolean } = {}) {
  let target: RenderTarget | null = null;
  let mrt: unknown = null;
  const draws = vi.fn((object: QuadMesh | Scene) => {
    const material = object instanceof QuadMesh ? (object.material as NodeMaterial) : null;
    return { target, mrt, material };
  });
  const copyTextureToTexture = vi.fn();
  const initRenderTarget = vi.fn();
  const setMRT = vi.fn((next: unknown) => { mrt = next; });
  const renderer = {
    autoClear: true,
    backend: options.webGpu ? { isWebGPUBackend: true } : { isWebGLBackend: true },
    getRenderTarget: () => target,
    getActiveCubeFace: () => 0,
    getActiveMipmapLevel: () => 0,
    setRenderTarget: (next: RenderTarget | null) => { target = next; },
    getMRT: () => mrt,
    setMRT,
    initRenderTarget,
    copyTextureToTexture,
    setClearColor: vi.fn(),
    clear: vi.fn(),
    render: draws,
  } as unknown as WebGPURenderer;
  return { renderer, draws, copyTextureToTexture, initRenderTarget, setMRT, getMrt: () => mrt };
}

afterEach(() => vi.restoreAllMocks());

it('compiles composite (with and without 3D LUT) and spatial FSR 1 EASU/RCAS TSL shaders cleanly to WGSL', () => {
  const { renderer } = gpu();
  const plain = new ScenePostProcess(lighting, renderer);
  const lut = new ScenePostProcess(
    { ...lighting, colorCorrection: { size: 32, data: new Uint8Array(32 ** 3 * 4) } },
    renderer,
  );
  try {
    const plainWgsl = compileMaterialToWgsl(plain.compositeMaterial);
    expect(plainWgsl).toContain('0.0031308');
    expect(plainWgsl).toContain('1.035');
    expect(plainWgsl).toContain('2.2');

    const lutWgsl = compileMaterialToWgsl(lut.compositeMaterial);
    expect(lutWgsl).toContain('texture_3d');
    expect(lutWgsl).toContain('0.0031308');

    const { easuMaterial, rcasMaterial } = plain.getSpatialFsr1Materials();
    const easuWgsl = compileMaterialToWgsl(easuMaterial);
    expect(easuWgsl).toContain('textureLoad');
    expect(easuWgsl).toContain('1.5625');
    expect(easuWgsl).not.toContain('mat3x3');

    const rcasWgsl = compileMaterialToWgsl(rcasMaterial);
    expect(rcasWgsl).toContain('textureLoad');
    expect(rcasWgsl).toContain('exp2');
    expect(rcasWgsl).not.toContain('mat3x3');
  } finally {
    plain.dispose();
    lut.dispose();
  }
});

it('configures native RenderTarget MSAA dynamically and preserves depth via copyTextureToTexture', () => {
  const { renderer, copyTextureToTexture } = gpu();
  const post = new ScenePostProcess(lighting, renderer);
  post.setMaxSamples(4);
  post.begin(renderer, 16, 12);
  const drawTarget = renderer.getRenderTarget();
  expect(drawTarget).toBe(post.sceneTarget);
  expect(drawTarget?.samples).toBe(4);
  expect(post.effectiveSamples).toBe(4);

  const directDepth = post.sampleSceneDepth(renderer, false);
  expect(directDepth).toBe(post.sceneTarget.depthTexture);
  expect(copyTextureToTexture).not.toHaveBeenCalled();

  const preservedDepth = post.sampleSceneDepth(renderer, true);
  expect(preservedDepth.isDepthTexture).toBe(true);
  expect(preservedDepth).not.toBe(directDepth);
  expect(copyTextureToTexture).toHaveBeenCalledExactlyOnceWith(directDepth, preservedDepth);
  expect(renderer.getRenderTarget()).toBe(drawTarget);

  post.setMaxSamples(0);
  expect(post.sceneTarget.samples).toBe(0);
  post.present(renderer, null, new PerspectiveCamera(), 0);
  expect(renderer.getRenderTarget()).toBeNull();
  post.dispose();
});

it('shares one opaque color and depth snapshot between water and transparency consumers', () => {
  const { renderer, copyTextureToTexture } = gpu();
  const post = new ScenePostProcess(lighting, renderer);
  const scene = new Scene();
  const camera = new PerspectiveCamera(60, 1, 2, 500);
  const water = {
    tOpaqueColor: { value: null as Texture | null },
    tOpaqueDepth: { value: null as DepthTexture | null },
    uScreenSize: { value: new Vector2() },
    uCameraNearFar: { value: new Vector2() },
    hasOpaqueScene: { value: false },
  };
  const prepareTransparency = vi.fn();
  post.begin(renderer, 8, 6);
  const drawTarget = renderer.getRenderTarget();
  vi.mocked(renderer).render.mockImplementationOnce(() => {
    const capture = scene.getObjectByName('Opaque scene capture') as Mesh<BufferGeometry, MeshBasicNodeMaterial>;
    capture.onBeforeRender(renderer as never, scene, camera, capture.geometry, capture.material, new Group());
  });
  const depth = post.renderWithOpaqueScene(renderer, scene, camera, water, new Mesh(), prepareTransparency);
  expect(copyTextureToTexture).toHaveBeenCalledTimes(2);
  expect(water.tOpaqueColor.value?.image).toMatchObject({ width: 8, height: 6 });
  expect(water.tOpaqueDepth.value).toBe(depth);
  expect(water.hasOpaqueScene.value).toBe(true);
  expect(prepareTransparency).toHaveBeenCalledExactlyOnceWith(depth);
  expect(renderer.getRenderTarget()).toBe(drawTarget);
  post.dispose();
});

it('renders only the composite when depth is absent and clears AO cleanly when disconnected', () => {
  const { renderer, draws } = gpu();
  const post = new ScenePostProcess(lighting, renderer);
  const camera = new PerspectiveCamera();
  post.begin(renderer, 8, 6);
  post.present(renderer, null, camera, null);
  expect(draws).toHaveBeenCalledOnce();
  expect(post.uniforms.aoStrength.value).toBe(0);
  expect(draws.mock.results[0]!.value).toMatchObject({ target: null, material: post.compositeMaterial });

  const depth = new DepthTexture(8, 6);
  post.setAmbientOcclusionDepth(depth, camera, 0.6);
  post.begin(renderer, 8, 6);
  post.present(renderer, null, camera, 0);
  expect(draws).toHaveBeenCalledTimes(5);
  expect(post.uniforms.aoDepth.value).toBe(depth);
  expect(post.uniforms.aoVisibility.value).toBe(draws.mock.results[3]!.value.target?.texture);
  expect(post.uniforms.aoStrength.value).toBe(0.6);

  post.setAmbientOcclusionDepth(null);
  post.begin(renderer, 8, 6);
  post.present(renderer, null, camera, 0);
  expect(draws).toHaveBeenCalledTimes(6);
  expect(post.uniforms.aoStrength.value).toBe(0);
  post.dispose();
});

it('uses CS2 LUT texel centers and defaults to an unfaded display', () => {
  const { renderer } = gpu();
  const post = new ScenePostProcess(
    { ...lighting, colorCorrection: { size: 32, data: new Uint8Array(32 ** 3 * 4) } },
    renderer,
  );
  post.begin(renderer, 8, 6);
  post.present(renderer, null, new PerspectiveCamera(), null);
  expect(post.uniforms.correctionUv.value.toArray()).toEqual([0.96875, 0.015625]);
  expect(post.uniforms.viewFadeColor.value.toArray()).toEqual([0, 0, 0, 0]);
  expect(post.uniforms.fullScreenGamma.value).toBe(2.2);

  post.setView({ fadeColor: [1, 0.5, 0.25, 0.6], fadeMode: 1, colorCorrectionDefaultWeight: 0.2, fullScreenGamma: 2.4 });
  expect(post.uniforms.viewFadeColor.value.toArray()).toEqual([1, 0.5, 0.25, 0.6]);
  expect(post.uniforms.fadeMode.value).toBe(1);
  expect(post.uniforms.colorCorrectionDefaultWeight.value).toBe(0.2);
  expect(post.uniforms.fullScreenGamma.value).toBe(2.4);
  post.dispose();
});

it('runs AO once before metering and bloom and keeps their original HDR input', () => {
  const { renderer, draws } = gpu();
  const exposure = vi.spyOn(SourceExposure.prototype, 'render').mockReturnValue(new Texture());
  const bloom = vi.spyOn(SourceBloom.prototype, 'render').mockReturnValue(new Texture());
  const post = new ScenePostProcess({
    ...lighting,
    bloom: sourceEffectsOnlyBloom,
    exposure: { ...lighting.exposure, enabled: true, max: 2 },
  }, renderer);
  const camera = new PerspectiveCamera();
  const depth = new DepthTexture(8, 6);
  post.setAmbientOcclusionDepth(depth, camera);
  post.begin(renderer, 8, 6);
  const source = renderer.getRenderTarget()!.texture;
  post.applyAmbientOcclusion(renderer, depth, camera, 0.8);
  post.present(renderer, null, camera, 0);
  const [estimate, horizontal, vertical, composite] = draws.mock.invocationCallOrder;
  expect(draws).toHaveBeenCalledTimes(4);
  expect([
    estimate, horizontal, vertical,
    exposure.mock.invocationCallOrder[0], bloom.mock.invocationCallOrder[0], composite,
  ]).toEqual(
    [...draws.mock.invocationCallOrder, ...exposure.mock.invocationCallOrder, ...bloom.mock.invocationCallOrder]
      .toSorted((a, b) => a - b),
  );
  expect(exposure.mock.calls[0]?.[1]).toBe(source);
  expect(bloom.mock.calls[0]?.[1]).toBe(source);
  expect(post.uniforms.aoStrength.value).toBe(0.8);
  post.dispose();
});

it('skips the AO draws when strength is zero and limits directly applied AO to one frame', () => {
  const { renderer, draws } = gpu();
  const post = new ScenePostProcess(lighting, renderer);
  const camera = new PerspectiveCamera();
  post.setAmbientOcclusionDepth(new DepthTexture(8, 6), camera, 0);
  post.begin(renderer, 8, 6);
  post.present(renderer, null, camera, null);
  expect(draws).toHaveBeenCalledOnce();
  expect(post.uniforms.aoStrength.value).toBe(0);

  post.setAmbientOcclusionDepth(null);
  const depth = new DepthTexture(8, 6);
  post.begin(renderer, 8, 6);
  post.applyAmbientOcclusion(renderer, depth, camera, 0.35);
  post.present(renderer, null, camera, null);
  expect(post.uniforms.aoStrength.value).toBe(0.35);

  post.begin(renderer, 8, 6);
  post.present(renderer, null, camera, 0);
  expect(post.uniforms.aoStrength.value).toBe(0);
  post.dispose();
});

it('runs TSL spatial FSR 1 upscaling on WebGL2 fallback backends when FSR is enabled', () => {
  const { renderer, draws } = gpu({ webGpu: false });
  const post = new ScenePostProcess(lighting, renderer);
  post.setQuality({
    ...SCENE3D_QUALITY_PRESETS.balanced,
    ambientOcclusion: 'off',
  });
  expect(post.isUpscaling).toBe(true);
  expect(post.isTemporalUpscaling).toBe(false);
  expect(post.effectiveSamples).toBe(2);

  post.begin(renderer, 1500, 900);
  expect([post.renderWidth, post.renderHeight]).toEqual([1000, 600]);
  expect([post.displayWidth, post.displayHeight]).toEqual([1500, 900]);
  expect([post.sceneTarget.width, post.sceneTarget.height]).toEqual([1000, 600]);

  post.present(renderer, null, new PerspectiveCamera(), 1 / 60);
  // EASU + RCAS + composite = 3 draws
  expect(draws).toHaveBeenCalledTimes(3);
  const { easuMaterial, rcasMaterial } = post.getSpatialFsr1Materials();
  expect(draws.mock.results[0]!.value.material).toBe(easuMaterial);
  expect([draws.mock.results[0]!.value.target.width, draws.mock.results[0]!.value.target.height]).toEqual([1500, 900]);
  expect(draws.mock.results[1]!.value.material).toBe(rcasMaterial);
  expect(draws.mock.results[2]!.value.material).toBe(post.compositeMaterial);
  expect(post.uniforms.sceneColor.value).toBe(draws.mock.results[1]!.value.target.texture);
  post.dispose();
});

it('drives @pmndrs/upscaler FSR 3 temporal on WebGPU backends, disabling MSAA and wiring velocity MRT + jitter', () => {
  const { renderer, draws, setMRT } = gpu({ webGpu: true });
  const upscaledTexture = new Texture({ width: 1500, height: 900 });
  const configure = vi.spyOn(Upscaler.prototype, 'configure').mockImplementation(() => {});
  const prepare = vi.spyOn(Upscaler.prototype, 'prepare').mockResolvedValue(undefined);
  const isReady = vi.spyOn(Upscaler.prototype, 'isReady', 'get').mockReturnValue(true);
  vi.spyOn(Upscaler.prototype, 'renderWidth', 'get').mockReturnValue(1000);
  vi.spyOn(Upscaler.prototype, 'renderHeight', 'get').mockReturnValue(600);
  vi.spyOn(Upscaler.prototype, 'outputTexture', 'get').mockReturnValue(upscaledTexture);
  const beginFrame = vi.spyOn(Upscaler.prototype, 'beginFrame').mockImplementation(() => {});
  const endFrame = vi.spyOn(Upscaler.prototype, 'endFrame').mockImplementation(() => {});
  const dispatch = vi.spyOn(Upscaler.prototype, 'dispatch').mockImplementation(() => {});
  const resetHistory = vi.spyOn(Upscaler.prototype, 'resetHistory').mockImplementation(() => {});
  const disposeUpscaler = vi.spyOn(Upscaler.prototype, 'dispose').mockImplementation(() => {});

  const post = new ScenePostProcess(lighting, renderer, {
    ...SCENE3D_QUALITY_PRESETS.balanced,
    ambientOcclusion: 'off',
  });
  expect(post.isTemporalUpscaling).toBe(true);
  expect(post.effectiveSamples).toBe(0);
  expect(post.sceneTarget.samples).toBe(0);
  expect(post.sceneTarget.textures).toHaveLength(2);
  expect(post.sceneTarget.textures[1]!.name).toBe('velocity');

  const camera = new PerspectiveCamera();
  post.begin(renderer, 1500, 900);
  expect(configure).toHaveBeenCalledWith({
    displayWidth: 1500,
    displayHeight: 900,
    qualityMode: fsrQualityMode('quality'),
    customUpscaleRatio: 1.5,
    path: 'temporal',
  });
  expect(prepare).not.toHaveBeenCalled(); // already mocked ready
  expect(setMRT).toHaveBeenCalledWith(expect.anything());
  expect(post.unjitteredProjectionMatrix).not.toBeNull();

  post.beginFrame(camera);
  expect(beginFrame).toHaveBeenCalledExactlyOnceWith(camera);

  post.resetHistory();
  expect(resetHistory).toHaveBeenCalledOnce();

  post.endFrame(camera);
  expect(endFrame).toHaveBeenCalledExactlyOnceWith(camera);

  post.present(renderer, null, camera, 1 / 60);
  expect(dispatch).toHaveBeenCalledExactlyOnceWith(
    {
      color: post.sceneTarget.textures[0],
      depth: post.sceneTarget.depthTexture,
      velocity: post.sceneTarget.textures[1],
      reset: true,
      deltaTime: 1 / 60,
    },
    camera,
  );
  expect(post.uniforms.sceneColor.value).toBe(upscaledTexture);
  expect(draws).toHaveBeenCalledOnce(); // composite only (upscaler ran via compute dispatch)

  // Verify fallback to spatial FSR 1 when WebGPU upscaler is still warming up.
  isReady.mockReturnValue(false);
  post.begin(renderer, 1500, 900);
  post.present(renderer, null, camera, 1 / 60);
  expect(draws).toHaveBeenCalledTimes(4); // + EASU + RCAS + composite

  post.dispose();
  expect(disposeUpscaler).toHaveBeenCalledOnce();
});
