import {
  BufferGeometry, Color, Data3DTexture, DepthTexture, Float32BufferAttribute, HalfFloatType, LinearFilter, LinearSRGBColorSpace,
  Mesh, NoBlending, OrthographicCamera, RGBAFormat, Scene, ShaderMaterial, SRGBColorSpace, Texture,
  UnsignedIntType, Vector3, Vector4, WebGLRenderTarget, type Camera, type Material, type Mesh as SceneMesh,
  type PerspectiveCamera, type WebGLRenderer,
} from 'three';

import type { MapLighting } from '../../data/mapSceneBinary';
import type { WaterOpaqueSceneUniforms } from './mapSceneMaterials';
import { tonemapCurve } from './mapSceneMath';
import { TONEMAP } from './mapSceneShaders';
import { sourceAmbientOcclusionComposite, SourceAmbientOcclusionPass } from './sourceAmbientOcclusion';
import { SourceBloom, sourceEffectsOnlyBloom } from './sourceBloom';
import { exposureVertex, SourceExposure, type SourceExposureMetering } from './sourceExposure';

const defaultAmbientOcclusionStrength = 0.35;

// Port of ValveResourceFormat's post_processing.frag.slang (MIT, see public/licenses).
// Screen bloom is composed in display space, while add and blur precede the filmic curve.
const composite = `
uniform sampler2D sceneColor;
uniform sampler2D bloomColor;
uniform bool hasBloom;
#ifdef COLOR_CORRECTION
  uniform highp sampler3D colorCorrection;
  uniform float correctionSize;
#endif
uniform vec3 normalizedBloom;
uniform float blurStrength;
varying vec2 vUv;
varying float vExposure;
#ifdef AMBIENT_OCCLUSION
${sourceAmbientOcclusionComposite}
#endif
${TONEMAP}
void main() {
  vec3 scene = texture2D(sceneColor, vUv).rgb;
  #ifdef AMBIENT_OCCLUSION
    scene *= ambientVisibility(vUv, scene);
  #endif
  scene *= vExposure;
  vec3 bloom = hasBloom ? texture2D(bloomColor, vUv).rgb : vec3(0.0);
  vec3 exposed = scene * (1.0 - blurStrength) + bloom * (normalizedBloom.z + normalizedBloom.x);
  vec3 display = linearToOutputTexel(vec4(mapTonemap(exposed), 1.0)).rgb;
  vec3 screen = bloom * vExposure;
  screen = clamp(1.035 * screen / (screen + 0.187), 0.0, 1.0) * normalizedBloom.y;
  display += screen * (1.0 - display);
  #ifdef COLOR_CORRECTION
    vec3 uvw = (clamp(display, 0.0, 1.0) * (correctionSize - 1.0) + 0.5) / correctionSize;
    display = texture(colorCorrection, uvw).rgb;
  #endif
  gl_FragColor = vec4(display, 1.0);
}
`;

export class ScenePostProcess {
  private readonly sceneColor = new WebGLRenderTarget(1, 1, {
    type: HalfFloatType, colorSpace: LinearSRGBColorSpace, depthBuffer: true,
    minFilter: LinearFilter, magFilter: LinearFilter, generateMipmaps: false,
  });
  private readonly opaqueScene: WebGLRenderTarget | null;
  private copiedDepth: WebGLRenderTarget | null = null;
  private readonly effectColor = new WebGLRenderTarget(1, 1, {
    colorSpace: SRGBColorSpace, depthBuffer: false, minFilter: LinearFilter,
    magFilter: LinearFilter, generateMipmaps: false,
  });
  private readonly bloom = new SourceBloom();
  private readonly autoExposure: SourceExposure | null;
  private readonly black = new Color(0);
  private readonly geometry = new BufferGeometry().setAttribute('position',
    new Float32BufferAttribute([-1, -1, 0, 3, -1, 0, -1, 3, 0], 3));
  private readonly material: ShaderMaterial;
  private readonly scene = new Scene();
  private readonly camera = new OrthographicCamera();
  private readonly scalar: number;
  private readonly hasSceneBloom: boolean;
  private readonly samples: number;
  private readonly povSamples: number;
  private readonly colorCorrection: Data3DTexture | null;
  private readonly hasBloom = { value: false };
  private readonly bloomColor = { value: null as Texture | null };
  private readonly exposureTexture = { value: null as Texture | null };
  private readonly aoDepth = { value: null as DepthTexture | null };
  private readonly aoVisibility = { value: null as Texture | null };
  private readonly aoProjection = { value: null as SourceAmbientOcclusionPass['depthProjection'] | null };
  private readonly aoStrength = { value: defaultAmbientOcclusionStrength };
  private ambientOcclusion: SourceAmbientOcclusionPass | null = null;
  private ambientOcclusionDepth: DepthTexture | null = null;
  private ambientOcclusionCamera: PerspectiveCamera | null = null;
  private ambientOcclusionStrength = defaultAmbientOcclusionStrength;
  private ambientOcclusionPrepared = false;
  private resized = true;

  get sceneDepth(): DepthTexture | null { return this.sceneColor.depthTexture; }

  constructor(private readonly lighting: MapLighting, renderer: WebGLRenderer, captureOpaque = false, resolveDepth = captureOpaque) {
    // MAX_SAMPLES includes cheaper formats. Some GPUs can render RGBA16F
    // but only support it without multisampling.
    const gl = renderer.getContext() as WebGL2RenderingContext;
    const counts: Int32Array = gl.getInternalformatParameter(gl.RENDERBUFFER, gl.RGBA16F, gl.SAMPLES);
    this.samples = counts.find((count) => count <= 4) ?? 0;
    this.povSamples = counts.find((count) => count <= 2) ?? this.samples;
    this.sceneColor.resolveDepthBuffer = resolveDepth;
    if (resolveDepth) this.sceneColor.depthTexture = new DepthTexture(1, 1, UnsignedIntType);
    this.opaqueScene = captureOpaque ? new WebGLRenderTarget(1, 1, {
      type: HalfFloatType, colorSpace: LinearSRGBColorSpace, depthBuffer: false,
    }) : null;
    const curve = tonemapCurve(lighting.tonemap);
    const settings = lighting.bloom ?? sourceEffectsOnlyBloom;
    // VMSC's scale includes the engine's 2.8 factor and the VPOST exposure bias.
    const exposure = lighting.exposure;
    this.scalar = curve.scale / (2.8 * exposure.biasScale);
    this.autoExposure = exposure.enabled && exposure.max > exposure.min ? new SourceExposure({ ...exposure, ...exposure.metering }) : null;
    const { addStrength, screenStrength, blurStrength } = settings;
    const strongest = Math.max(addStrength, screenStrength, blurStrength);
    this.hasSceneBloom = lighting.bloom !== null && strongest > 0;
    const normalized = strongest >= 1e-5
      ? new Vector3(addStrength, screenStrength, blurStrength).divideScalar(strongest)
      : new Vector3(1, 0, 0);
    const correction = lighting.colorCorrection;
    this.colorCorrection = correction ? new Data3DTexture(correction.data, correction.size, correction.size, correction.size) : null;
    if (this.colorCorrection) {
      this.colorCorrection.format = RGBAFormat;
      this.colorCorrection.minFilter = this.colorCorrection.magFilter = LinearFilter;
      this.colorCorrection.needsUpdate = true;
    }
    this.material = new ShaderMaterial({
      defines: correction ? { COLOR_CORRECTION: '' } : {},
      uniforms: {
        sceneColor: { value: this.sceneColor.texture }, bloomColor: this.bloomColor,
        colorCorrection: { value: this.colorCorrection }, correctionSize: { value: correction?.size ?? 1 },
        hasBloom: this.hasBloom, normalizedBloom: { value: normalized }, blurStrength: { value: blurStrength },
        exposureTexture: this.exposureTexture, hasAutoExposure: { value: this.autoExposure !== null },
        aoDepth: this.aoDepth, aoVisibility: this.aoVisibility, aoProjection: this.aoProjection, aoStrength: this.aoStrength,
        fixedExposure: { value: this.scalar }, biasScale: { value: exposure.biasScale }, mapOutputLinear: { value: false },
        toneCurve: { value: new Vector4(curve.p, curve.q, curve.r, curve.s) },
        toneRange: { value: new Vector4(curve.u, 2.8, curve.white, curve.gain) },
      },
      vertexShader: `${exposureVertex}
        uniform float biasScale;
        varying vec2 vUv;
        varying float vExposure;
        void main() {
          vUv = position.xy * 0.5 + 0.5;
          vExposure = sceneExposure() * biasScale;
          gl_Position = vec4(position, 1.0);
        }`,
      fragmentShader: composite, blending: NoBlending, depthWrite: false, depthTest: false,
    });
    const triangle = new Mesh(this.geometry, this.material);
    triangle.frustumCulled = false;
    this.scene.add(triangle);
  }

  begin(renderer: WebGLRenderer, width: number, height: number, pov = false): void {
    this.ambientOcclusionPrepared = false;
    // The additional in-eye draw resolves this same HDR target once more.
    const samples = pov ? this.povSamples : this.samples;
    const changedSamples = this.sceneColor.samples !== samples;
    this.resized = changedSamples || this.sceneColor.width !== width || this.sceneColor.height !== height;
    if (changedSamples) {
      this.sceneColor.dispose();
      this.sceneColor.samples = samples;
    }
    this.sceneColor.setSize(width, height);
    if (this.opaqueScene !== null) {
      this.opaqueScene.setSize(width, height);
      renderer.initRenderTarget(this.opaqueScene);
    }
    renderer.setRenderTarget(this.sceneColor);
  }

  /** Preserve resolved world depth across an in-eye draw that clears it. */
  copySceneDepth(renderer: WebGLRenderer): DepthTexture {
    const target = this.copiedDepth ??= new WebGLRenderTarget(1, 1, {
      format: RGBAFormat, depthTexture: new DepthTexture(1, 1, UnsignedIntType),
    });
    target.setSize(this.sceneColor.width, this.sceneColor.height);
    renderer.initRenderTarget(target);
    renderer.setRenderTarget(null);
    renderer.copyTextureToTexture(this.sceneColor.depthTexture!, target.depthTexture!);
    renderer.setRenderTarget(this.sceneColor);
    return target.depthTexture!;
  }

  setExposureMetering(settings: Partial<SourceExposureMetering> | null): void {
    this.autoExposure?.setMetering(settings);
  }

  /** Use this depth attachment and scene camera during present, until cleared. */
  setAmbientOcclusionDepth(depthTexture: null): void;
  setAmbientOcclusionDepth(depthTexture: DepthTexture | null, camera: PerspectiveCamera, strength?: number): void;
  setAmbientOcclusionDepth(
    depthTexture: DepthTexture | null, camera: PerspectiveCamera | null = null, strength = defaultAmbientOcclusionStrength,
  ): void {
    this.ambientOcclusionDepth = depthTexture;
    this.ambientOcclusionCamera = depthTexture === null ? null : camera;
    this.ambientOcclusionStrength = strength;
    this.ambientOcclusionPrepared = false;
    if (depthTexture === null) this.aoDepth.value = null;
  }

  /** Prepare AO immediately for this frame, after drawing the scene depth. */
  applyAmbientOcclusion(
    renderer: WebGLRenderer, depthTexture: DepthTexture, camera: PerspectiveCamera, strength = defaultAmbientOcclusionStrength,
  ): void {
    this.ambientOcclusionPrepared = true;
    this.aoDepth.value = null;
    if (!(strength > 0)) return;
    const pass = this.ambientOcclusion ??= new SourceAmbientOcclusionPass();
    this.aoVisibility.value = pass.render(renderer, depthTexture, camera);
    this.aoDepth.value = depthTexture;
    this.aoProjection.value = pass.depthProjection;
    this.aoStrength.value = Math.min(1, strength);
  }

  /** Draw opaque surfaces once, then share their resolved depth with transparent effects. */
  renderWithOpaqueScene(
    renderer: WebGLRenderer, scene: Scene, camera: PerspectiveCamera, water: WaterOpaqueSceneUniforms | null,
    prepareTransparency: (depth: DepthTexture) => void,
  ): DepthTexture {
    const { width, height } = this.sceneColor;
    const opaque = new Set<Material>();
    const translucent = new Set<Material>();
    scene.traverseVisible((object) => {
      const materials = (object as SceneMesh).material;
      if (materials === undefined) return;
      for (const material of Array.isArray(materials) ? materials : [materials]) {
        if (material.visible) (material.transparent ? translucent : opaque).add(material);
      }
    });
    for (const material of translucent) material.visible = false;
    try {
      renderer.render(scene, camera);
    } finally {
      for (const material of translucent) material.visible = true;
    }
    const depth = this.copySceneDepth(renderer);
    if (water !== null) {
      const snapshot = this.opaqueScene!;
      renderer.setRenderTarget(null);
      renderer.copyTextureToTexture(this.sceneColor.texture, snapshot.texture);
      water.tOpaqueColor.value = snapshot.texture;
      water.tOpaqueDepth.value = depth;
      water.uScreenSize.value.set(width, height);
      water.uCameraNearFar.value.set(camera.near, camera.far);
      water.hasOpaqueScene.value = true;
    }
    prepareTransparency(depth);
    renderer.setRenderTarget(this.sceneColor);
    for (const material of opaque) material.visible = false;
    try {
      renderer.render(scene, camera);
    } finally {
      for (const material of opaque) material.visible = true;
    }
    return depth;
  }

  present(renderer: WebGLRenderer, effects: Scene | null, camera: Camera, seconds: number | null): void {
    const { width, height } = this.sceneColor;
    if (effects !== null) {
      // CS2 resolves the authored particle bloom into a quarter-resolution target.
      this.effectColor.setSize(Math.max(1, width >> 2), Math.max(1, height >> 2));
      renderer.setRenderTarget(this.effectColor);
      renderer.setClearColor(this.black, 0);
      renderer.clear(true, false, false);
      renderer.render(effects, camera);
    }
    // Switching off the multisample target resolves the linear scene for sampling.
    renderer.setRenderTarget(null);
    if (!this.ambientOcclusionPrepared) {
      this.aoDepth.value = null;
      if (this.ambientOcclusionDepth !== null && this.ambientOcclusionCamera !== null) {
        this.applyAmbientOcclusion(renderer, this.ambientOcclusionDepth, this.ambientOcclusionCamera, this.ambientOcclusionStrength);
      }
    }
    const defines = this.material.defines;
    const useAmbientOcclusion = this.aoDepth.value !== null;
    if (useAmbientOcclusion !== ('AMBIENT_OCCLUSION' in defines)) {
      if (useAmbientOcclusion) defines.AMBIENT_OCCLUSION = '';
      else delete defines.AMBIENT_OCCLUSION;
      this.material.needsUpdate = true;
    }
    this.exposureTexture.value = this.autoExposure?.render(renderer, this.sceneColor.texture, this.resized ? null : seconds) ?? null;
    this.hasBloom.value = this.hasSceneBloom || effects !== null;
    if (this.hasBloom.value) {
      this.bloomColor.value = this.bloom.render(renderer, this.sceneColor.texture,
        effects === null ? null : this.effectColor.texture, width, height, this.scalar, this.lighting.bloom,
        this.lighting.exposure.biasScale, this.exposureTexture.value);
    }
    this.ambientOcclusionPrepared = false;
    renderer.render(this.scene, this.camera);
  }

  dispose(): void {
    this.sceneColor.dispose();
    this.opaqueScene?.dispose();
    this.copiedDepth?.dispose();
    this.effectColor.dispose();
    this.autoExposure?.dispose();
    this.ambientOcclusion?.dispose();
    this.bloom.dispose();
    this.colorCorrection?.dispose();
    this.geometry.dispose();
    this.material.dispose();
  }
}
