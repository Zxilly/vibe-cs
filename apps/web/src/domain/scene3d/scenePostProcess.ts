import {
  BufferGeometry, Color, Data3DTexture, DepthTexture, Float32BufferAttribute, Group, HalfFloatType, LinearFilter, LinearSRGBColorSpace,
  Mesh, MeshBasicMaterial, NoBlending, OrthographicCamera, RGBAFormat, Scene, ShaderMaterial, SRGBColorSpace, type Texture,
  UnsignedIntType, Vector2, Vector3, Vector4, WebGLRenderTarget, type Camera,
  type PerspectiveCamera, type WebGLRenderer,
} from 'three';

import type { MapLighting } from '../../data/mapSceneBinary';
import { registerFoliageMultisampleTarget } from './mapFoliageCoverage';
import type { WaterOpaqueSceneUniforms } from './mapSceneMaterials';
import { tonemapCurve } from './mapSceneMath';
import { TONEMAP } from './mapSceneShaders';
import { sourceAmbientOcclusionComposite, SourceAmbientOcclusionPass } from './sourceAmbientOcclusion';
import { SourceBloom, sourceBloomStrengths, sourceEffectsOnlyBloom } from './sourceBloom';
import { exposureVertex, SourceExposure } from './sourceExposure';

const defaultAmbientOcclusionStrength = 0.35;

/** A Three draw target backed by renderbuffers. Resolve only at the points where another pass samples it. */
class MultisampledScene {
  readonly target = new WebGLRenderTarget(1, 1, { type: HalfFloatType, colorSpace: LinearSRGBColorSpace });
  private readonly gl: WebGL2RenderingContext;
  private readonly framebuffer: WebGLFramebuffer;
  private readonly color: WebGLRenderbuffer;
  private readonly depth: WebGLRenderbuffer;
  private samples = 0;

  constructor(private readonly renderer: WebGLRenderer) {
    const gl = this.gl = renderer.getContext() as WebGL2RenderingContext;
    this.framebuffer = gl.createFramebuffer()!;
    this.color = gl.createRenderbuffer()!;
    this.depth = gl.createRenderbuffer()!;
    // Three also uses this external-framebuffer hook for XR. The renderer
    // draws normally, but owns neither these attachments nor their resolves.
    (renderer as WebGLRenderer & {
      setRenderTargetFramebuffer(target: WebGLRenderTarget, framebuffer: WebGLFramebuffer): void;
    }).setRenderTargetFramebuffer(this.target, this.framebuffer);
    registerFoliageMultisampleTarget(this.target);
  }

  begin(width: number, height: number, samples: number): void {
    const { gl, target } = this;
    if (target.width === width && target.height === height && this.samples === samples) {
      this.renderer.setRenderTarget(target);
      return;
    }
    this.samples = samples;
    target.setSize(width, height);
    this.renderer.setRenderTarget(target);
    gl.bindRenderbuffer(gl.RENDERBUFFER, this.color);
    gl.renderbufferStorageMultisample(gl.RENDERBUFFER, samples, gl.RGBA16F, width, height);
    gl.framebufferRenderbuffer(gl.FRAMEBUFFER, gl.COLOR_ATTACHMENT0, gl.RENDERBUFFER, this.color);
    gl.bindRenderbuffer(gl.RENDERBUFFER, this.depth);
    gl.renderbufferStorageMultisample(gl.RENDERBUFFER, samples, gl.DEPTH_COMPONENT24, width, height);
    gl.framebufferRenderbuffer(gl.FRAMEBUFFER, gl.DEPTH_ATTACHMENT, gl.RENDERBUFFER, this.depth);
    gl.bindRenderbuffer(gl.RENDERBUFFER, null);
  }

  resolve(target: WebGLRenderTarget, mask: number, resumeDrawing: boolean): void {
    const { gl, renderer } = this;
    renderer.setRenderTarget(target);
    renderer.state.bindFramebuffer(gl.READ_FRAMEBUFFER, this.framebuffer);
    try {
      gl.blitFramebuffer(0, 0, target.width, target.height, 0, 0, target.width, target.height, mask, gl.NEAREST);
    } finally {
      renderer.state.bindFramebuffer(gl.READ_FRAMEBUFFER, null);
      renderer.setRenderTarget(resumeDrawing ? this.target : null);
    }
  }

  dispose(): void {
    this.gl.deleteFramebuffer(this.framebuffer);
    this.gl.deleteRenderbuffer(this.color);
    this.gl.deleteRenderbuffer(this.depth);
    this.renderer.properties.remove(this.target);
    this.target.dispose();
  }
}

export interface ScenePostProcessView {
  readonly colorCorrectionDefaultWeight?: number;
  readonly fadeColor?: readonly [number, number, number, number];
  readonly fadeMode?: number;
  readonly fullScreenGamma?: number;
}

// CS2 1.42.0.1 csgo/vulkan post_process_vulkan_50_ps 0-24.
const composite = `
uniform sampler2D sceneColor;
uniform sampler2D bloomColor;
uniform bool hasBloom;
#ifdef COLOR_CORRECTION
  uniform highp sampler3D colorCorrection;
  uniform vec2 correctionUv;
  uniform float colorCorrectionDefaultWeight;
#endif
uniform vec3 normalizedBloom;
uniform vec4 bloomUvScaleClamp;
uniform float blurStrength;
uniform vec4 viewFadeColor;
uniform float fadeMode;
uniform float fullScreenGamma;
varying vec2 vUv;
varying float vExposure;
#ifdef AMBIENT_OCCLUSION
${sourceAmbientOcclusionComposite}
#endif
${TONEMAP}
void main() {
  vec4 source = texture2D(sceneColor, vUv);
  vec3 scene = source.rgb;
  #ifdef AMBIENT_OCCLUSION
    scene *= ambientVisibility(vUv, scene);
  #endif
  scene *= vExposure;
  vec3 exposed = scene * (1.0 - blurStrength);
  vec3 screen = vec3(0.0);
  if (hasBloom) {
    vec2 bloomUv = min(vUv, bloomUvScaleClamp.zw) * bloomUvScaleClamp.xy;
    vec3 bloom = texture2D(bloomColor, bloomUv).rgb;
    exposed += bloom * (normalizedBloom.z * vExposure);
    exposed += bloom * normalizedBloom.x;
    screen = bloom * vExposure;
    screen = clamp(1.035 * screen / (screen + 0.187), 0.0, 1.0) * normalizedBloom.y;
  }
  vec3 linear = mapTonemap(exposed);
  vec3 tonemapped = mix(1.055 * pow(linear, vec3(1.0 / 2.4)) - 0.055, 12.92 * linear,
    lessThanEqual(linear, vec3(0.0031308)));
  vec3 display = tonemapped + screen - tonemapped * screen;
  #ifdef COLOR_CORRECTION
    vec3 uvw = clamp(display, 0.0, 1.0) * correctionUv.x + correctionUv.y;
    display = mix(texture(colorCorrection, uvw).rgb, display, colorCorrectionDefaultWeight);
  #endif
  display = mix(display, mix(viewFadeColor.rgb, viewFadeColor.rgb * display, fadeMode), viewFadeColor.a);
  gl_FragColor = vec4(pow(max(display, 0.0), vec3(fullScreenGamma / 2.2)), source.a);
}
`;

export class ScenePostProcess {
  private readonly sceneColor = new WebGLRenderTarget(1, 1, {
    type: HalfFloatType, colorSpace: LinearSRGBColorSpace, depthBuffer: true,
    depthTexture: new DepthTexture(1, 1, UnsignedIntType),
    minFilter: LinearFilter, magFilter: LinearFilter, generateMipmaps: false,
  });
  private opaqueScene: WebGLRenderTarget | null = null;
  private multisampled: MultisampledScene | null = null;
  private copiedDepth: WebGLRenderTarget | null = null;
  private readonly effectColor = new WebGLRenderTarget(1, 1, {
    colorSpace: SRGBColorSpace, depthBuffer: false, minFilter: LinearFilter,
    magFilter: LinearFilter, generateMipmaps: false,
  });
  private readonly captureGroup = new Group();
  private readonly depthCapture = new Mesh(new BufferGeometry().setAttribute('position', new Float32BufferAttribute([], 3)),
    new MeshBasicMaterial({ transparent: true, colorWrite: false, depthWrite: false, depthTest: false }));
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
  private readonly colorCorrection: Data3DTexture | null;
  private readonly hasBloom = { value: false };
  private readonly bloomColor = { value: null as Texture | null };
  private readonly bloomUvScaleClamp = { value: new Vector4(1, 1, 1, 1) };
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

  constructor(private readonly lighting: MapLighting, renderer: WebGLRenderer) {
    // The depth callback runs first in Three's transparent list, after every opaque draw.
    this.captureGroup.renderOrder = -Infinity;
    this.depthCapture.name = 'Opaque scene capture';
    this.depthCapture.frustumCulled = false;
    this.captureGroup.add(this.depthCapture);
    // MAX_SAMPLES includes cheaper formats. Some GPUs can render RGBA16F
    // but only support it without multisampling.
    const gl = renderer.getContext() as WebGL2RenderingContext;
    const colorSamples: Int32Array = gl.getInternalformatParameter(gl.RENDERBUFFER, gl.RGBA16F, gl.SAMPLES);
    const depthSamples: Int32Array = gl.getInternalformatParameter(gl.RENDERBUFFER, gl.DEPTH_COMPONENT24, gl.SAMPLES);
    const counts = colorSamples.filter((count) => count > 0 && depthSamples.includes(count));
    this.samples = counts.find((count) => count <= 2) ?? counts.find((count) => count <= 4) ?? 0;
    const curve = tonemapCurve(lighting.tonemap);
    const settings = lighting.bloom ?? sourceEffectsOnlyBloom;
    // VMSC's scale includes the engine's 2.8 factor and the VPOST exposure bias.
    const exposure = lighting.exposure;
    this.scalar = curve.scale / (2.8 * exposure.biasScale);
    this.autoExposure = exposure.enabled && exposure.max > exposure.min ? new SourceExposure(exposure) : null;
    const [addStrength, screenStrength, blurStrength] = sourceBloomStrengths(settings);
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
        colorCorrection: { value: this.colorCorrection },
        correctionUv: { value: new Vector2(correction ? (correction.size - 1) / correction.size : 0,
          correction ? 0.5 / correction.size : 0.5) },
        colorCorrectionDefaultWeight: { value: 0 }, viewFadeColor: { value: new Vector4(0, 0, 0, 0) },
        fadeMode: { value: 0 }, fullScreenGamma: { value: 2.2 },
        hasBloom: this.hasBloom, bloomUvScaleClamp: this.bloomUvScaleClamp,
        normalizedBloom: { value: normalized }, blurStrength: { value: blurStrength },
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

  setView(view: ScenePostProcessView): void {
    const uniforms = this.material.uniforms;
    uniforms.colorCorrectionDefaultWeight!.value = view.colorCorrectionDefaultWeight ?? 0;
    uniforms.viewFadeColor!.value.fromArray(view.fadeColor ?? [0, 0, 0, 0]);
    uniforms.fadeMode!.value = view.fadeMode ?? 0;
    uniforms.fullScreenGamma!.value = view.fullScreenGamma ?? 2.2;
  }

  begin(renderer: WebGLRenderer, width: number, height: number): void {
    this.ambientOcclusionPrepared = false;
    this.resized = this.sceneColor.width !== width || this.sceneColor.height !== height;
    this.sceneColor.setSize(width, height);
    if (this.samples > 0) {
      this.multisampled ??= new MultisampledScene(renderer);
      this.multisampled.begin(width, height, this.samples);
    } else {
      renderer.setRenderTarget(this.sceneColor);
    }
  }

  /** Depth consumed while drawing to the scene, or after a later pass clears it. */
  sampleSceneDepth(renderer: WebGLRenderer, preserve: boolean): DepthTexture {
    if (this.multisampled !== null) {
      this.multisampled.resolve(this.sceneColor, renderer.getContext().DEPTH_BUFFER_BIT, true);
      return this.sceneColor.depthTexture!;
    }
    if (!preserve) return this.sceneColor.depthTexture!;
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
    renderer: WebGLRenderer, scene: Scene, camera: PerspectiveCamera, water: WaterOpaqueSceneUniforms | null, smoke: Mesh,
    prepareTransparency: (depth: DepthTexture) => void,
  ): DepthTexture {
    const { width, height } = this.sceneColor;
    let depth = this.sceneColor.depthTexture!;
    const smokeLayers = smoke.layers.mask;
    // Three builds both draw lists before the depth is available. The smoke
    // quad joins that list now; its layer mask is checked again at draw time.
    smoke.visible = true;
    this.depthCapture.onBeforeRender = () => {
      if (water === null) {
        depth = this.sampleSceneDepth(renderer, true);
      } else {
        const snapshot = this.opaqueScene ??= new WebGLRenderTarget(1, 1, {
          type: HalfFloatType, colorSpace: LinearSRGBColorSpace,
          depthBuffer: this.multisampled !== null,
          depthTexture: this.multisampled === null ? null : new DepthTexture(1, 1, UnsignedIntType),
        });
        snapshot.setSize(width, height);
        if (this.multisampled !== null) {
          // Water and transparency read the same opaque frame. Resolve both
          // attachments while the multisample framebuffer is bound for reading.
          const gl = renderer.getContext();
          this.multisampled.resolve(snapshot, gl.COLOR_BUFFER_BIT | gl.DEPTH_BUFFER_BIT, true);
          depth = snapshot.depthTexture!;
        } else {
          depth = this.sampleSceneDepth(renderer, true);
          renderer.initRenderTarget(snapshot);
          renderer.setRenderTarget(null);
          renderer.copyTextureToTexture(this.sceneColor.texture, snapshot.texture);
        }
        water.tOpaqueColor.value = snapshot.texture;
        water.tOpaqueDepth.value = depth;
        water.uScreenSize.value.set(width, height);
        water.uCameraNearFar.value.set(camera.near, camera.far);
        water.hasOpaqueScene.value = true;
      }
      prepareTransparency(depth);
      if (!smoke.visible) smoke.layers.disableAll();
      renderer.setRenderTarget(this.multisampled?.target ?? this.sceneColor);
    };
    scene.add(this.captureGroup);
    try {
      renderer.render(scene, camera);
    } finally {
      this.captureGroup.removeFromParent();
      // oxlint-disable-next-line typescript/unbound-method -- restores the inherited no-op hook as the property, never called unbound here
      this.depthCapture.onBeforeRender = Mesh.prototype.onBeforeRender;
      smoke.layers.mask = smokeLayers;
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
    const useBloomDepth = this.hasSceneBloom && (this.lighting.bloom?.skyboxStrength ?? 1) !== 1;
    if (this.multisampled !== null) {
      const gl = renderer.getContext();
      this.multisampled.resolve(this.sceneColor, gl.COLOR_BUFFER_BIT | (useBloomDepth ? gl.DEPTH_BUFFER_BIT : 0), false);
    }
    else renderer.setRenderTarget(null);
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
        this.lighting.exposure.biasScale, this.exposureTexture.value, useBloomDepth ? this.sceneColor.depthTexture! : null);
      const bloomWidth = Math.max(1, width >> 2);
      const bloomHeight = Math.max(1, height >> 2);
      this.bloomUvScaleClamp.value.set(width / (4 * bloomWidth), height / (4 * bloomHeight),
        (4 * bloomWidth - 2) / width, (4 * bloomHeight - 2) / height);
    }
    this.ambientOcclusionPrepared = false;
    renderer.render(this.scene, this.camera);
  }

  dispose(): void {
    this.multisampled?.dispose();
    this.sceneColor.dispose();
    this.opaqueScene?.dispose();
    this.copiedDepth?.dispose();
    this.depthCapture.geometry.dispose();
    this.depthCapture.material.dispose();
    this.effectColor.dispose();
    this.autoExposure?.dispose();
    this.ambientOcclusion?.dispose();
    this.bloom.dispose();
    this.colorCorrection?.dispose();
    this.geometry.dispose();
    this.material.dispose();
  }
}
