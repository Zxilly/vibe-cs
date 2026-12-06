import {
  BufferGeometry, Color, Data3DTexture, DataTexture, DepthTexture, Float32BufferAttribute, FloatType, Group,
  HalfFloatType, LinearFilter, LinearSRGBColorSpace, Mesh, NoBlending, RenderTarget, RGBAFormat,
  SRGBColorSpace, Vector2, Vector3, Vector4, type Camera, type Matrix4, type OrthographicCamera,
  type PerspectiveCamera, type Scene, type Texture,
} from 'three';
import {
  Fn, If, abs, clamp, exp2, float, floor, fract, int, ivec2, max, min, mix, mrt, output, pow, saturate,
  select, sqrt, texture, texture3D, textureLoad, uniform, uv, vec2, vec3, vec4, velocity,
} from 'three/tsl';
import {
  MeshBasicNodeMaterial, NodeMaterial, QuadMesh, type Node, type WebGPURenderer,
} from 'three/webgpu';
import {
  QualityMode, Upscaler, getRenderResolution, type UpscalePath,
} from '@pmndrs/upscaler';

import type { MapLighting } from '../../data/mapSceneBinary';
import type { WaterOpaqueSceneUniforms } from './mapSceneMaterials';
import { tonemapCurve } from './mapSceneMath';
import {
  aoStrengthForLevel, fsrUpscaleRatio, msaaSamplesForMode,
  type Scene3DFsrMode, type Scene3DQualitySettings, type Scene3DUpscalerMethod,
} from './scene3dQuality';
import {
  SourceAmbientOcclusionPass, createAmbientOcclusionCompositeUniforms, tslAmbientOcclusionVisibility,
} from './sourceAmbientOcclusion';
import { SourceBloom, sourceBloomStrengths, sourceEffectsOnlyBloom } from './sourceBloom';
import { SourceExposure, createSceneExposureUniforms, tslSceneExposure } from './sourceExposure';
import {
  isWebGpuBackend, tslClampIvec2, tslLinearToSrgb, tslMapTonemap, tslTextureSizeIvec2,
} from './tslCommon';

const POST_PROCESS_CONFIG = {
  defaultAmbientOcclusionStrength: 0.35,
  defaultMaxSamples: 2,
  maxMsaaSamples: 4,
  defaultFsrSharpness: 0.2,
  defaultFullScreenGamma: 2.2,
  referenceGamma: 2.2,
  /** CS2 VMSC scale includes the engine's 2.8 factor and the VPOST exposure bias. */
  engineExposureFactor: 2.8,
  minBloomStrengthEpsilon: 1e-5,
  bloomScreen: {
    scale: 1.035,
    offset: 0.187,
  },
  bloomQuarterRes: {
    shift: 2,
    divisor: 4,
    edgeClampTexels: 2,
  },
  defaultTemporalDeltaSeconds: 1 / 60,
  defaultFadeColor: [0, 0, 0, 0] as const,
  mrtAttachments: {
    output: 'output',
    velocity: 'velocity',
  },
  opaqueCaptureMeshName: 'Opaque scene capture',
} as const;

const SPATIAL_FSR1_CONFIG = {
  defaultSharpness: 0.2,
  easu: {
    edgeLengthEpsilon: 1.0 / 65536.0,
    dirLengthSqEpsilon: 1.0 / 32768.0,
    lanczosBScale: 2.0 / 5.0,
    lanczosWindowScale: 25.0 / 16.0,
    lanczosWindowBias: 25.0 / 16.0 - 1.0,
    lobeMinDelta: 1.0 / 4.0 - 0.04 - 0.5,
    weightSumEpsilon: 1e-6,
  },
  rcas: {
    hdrExpandMax: 0.9999,
    limit: 0.25 - 1.0 / 16.0,
    denomEpsilon: 1e-5,
    neighborTapCount: 4.0,
    maxSharpnessStops: 2.0,
  },
} as const;

const FSR_QUALITY_MODES = {
  off: QualityMode.NativeAA,
  'ultra-quality': QualityMode.Quality,
  quality: QualityMode.Quality,
  balanced: QualityMode.Balanced,
  performance: QualityMode.Performance,
} as const satisfies Record<Scene3DFsrMode, QualityMode>;

const placeholderColor = new DataTexture(new Float32Array([0, 0, 0, 1]), 1, 1, RGBAFormat, FloatType);
placeholderColor.minFilter = LinearFilter;
placeholderColor.magFilter = LinearFilter;
placeholderColor.generateMipmaps = false;
placeholderColor.needsUpdate = true;

export interface ScenePostProcessView {
  readonly colorCorrectionDefaultWeight?: number;
  readonly fadeColor?: readonly [number, number, number, number];
  readonly fadeMode?: number;
  readonly fullScreenGamma?: number;
}

export interface SceneUpscalerOptions {
  readonly fsr: Scene3DFsrMode;
  readonly method?: Scene3DUpscalerMethod;
  readonly sharpness?: number;
}

/** Maps CS2 quality store FSR modes to @pmndrs/upscaler QualityMode presets where applicable. */
export function fsrQualityMode(mode: Scene3DFsrMode): QualityMode {
  return FSR_QUALITY_MODES[mode];
}

function createFullscreenMaterial(fragmentNode: Node<'vec4'>): NodeMaterial {
  const material = new NodeMaterial();
  material.fragmentNode = fragmentNode;
  material.blending = NoBlending;
  material.depthTest = false;
  material.depthWrite = false;
  material.toneMapped = false;
  return material;
}

/**
 * Pure TSL AMD FidelityFX Super Resolution 1 (EASU + RCAS) spatial upscaler.
 * Used automatically on WebGL2 fallback backends and while the WebGPU compute
 * upscaler is warming up its pipelines on the initial frame.
 */
class SpatialFsr1Pass {
  private readonly easuTarget = new RenderTarget(1, 1, {
    type: HalfFloatType,
    colorSpace: LinearSRGBColorSpace,
    minFilter: LinearFilter,
    magFilter: LinearFilter,
    depthBuffer: false,
    generateMipmaps: false,
  });
  private readonly rcasTarget = new RenderTarget(1, 1, {
    type: HalfFloatType,
    colorSpace: LinearSRGBColorSpace,
    minFilter: LinearFilter,
    magFilter: LinearFilter,
    depthBuffer: false,
    generateMipmaps: false,
  });
  private readonly inputNode = texture(placeholderColor, uv());
  private readonly easuTextureNode = texture(this.easuTarget.texture, uv());
  private readonly sharpnessUniform = uniform(SPATIAL_FSR1_CONFIG.defaultSharpness);

  readonly easuMaterial: NodeMaterial;
  readonly rcasMaterial: NodeMaterial;
  private readonly quad: QuadMesh;

  constructor() {
    const { easu, rcas } = SPATIAL_FSR1_CONFIG;
    const accumulateEdge = (
      dir: Node<'vec2'>,
      len: Node<'float'>,
      w: Node<'float'>,
      aL: Node<'float'>,
      bL: Node<'float'>,
      cL: Node<'float'>,
      dL: Node<'float'>,
      eL: Node<'float'>,
    ) => {
      const dc = dL.sub(cL).toConst();
      const cb = cL.sub(bL).toConst();
      const dirX = dL.sub(bL).toConst();
      const lenX = max(abs(dc), abs(cb)).toConst();
      const sLenX = saturate(abs(dirX).div(max(lenX, float(easu.edgeLengthEpsilon)))).toConst();
      dir.x.addAssign(dirX.mul(w));
      len.addAssign(sLenX.mul(sLenX).mul(w));

      const ec = eL.sub(cL).toConst();
      const ca = cL.sub(aL).toConst();
      const dirY = eL.sub(aL).toConst();
      const lenY = max(abs(ec), abs(ca)).toConst();
      const sLenY = saturate(abs(dirY).div(max(lenY, float(easu.edgeLengthEpsilon)))).toConst();
      dir.y.addAssign(dirY.mul(w));
      len.addAssign(sLenY.mul(sLenY).mul(w));
    };

    const accumulateTap = (
      aC: Node<'vec4'>,
      aW: Node<'float'>,
      offset: Node<'vec2'>,
      dir: Node<'vec2'>,
      len2: Node<'vec2'>,
      lob: Node<'float'>,
      clp: Node<'float'>,
      color: Node<'vec4'>,
    ) => {
      const vx = offset.x.mul(dir.x).add(offset.y.mul(dir.y)).toConst();
      const vy = offset.x.mul(dir.y).negate().add(offset.y.mul(dir.x)).toConst();
      const sx = vx.mul(len2.x).toConst();
      const sy = vy.mul(len2.y).toConst();
      const d2 = min(sx.mul(sx).add(sy.mul(sy)), clp).toConst();
      const wB = d2.mul(easu.lanczosBScale).sub(1.0).toConst();
      const wA = d2.mul(lob).sub(1.0).toConst();
      const w = wB.mul(wB).mul(easu.lanczosWindowScale).sub(easu.lanczosWindowBias).mul(wA.mul(wA)).toConst();
      aC.addAssign(color.mul(w));
      aW.addAssign(w);
    };

    // EASU: 12-tap cross edge-adaptive Lanczos2 spatial upsample.
    const easuNode = Fn((): Node<'vec4'> => {
      const targetUv = uv();
      const sizeInt = tslTextureSizeIvec2(this.inputNode).toConst();
      const maxCoord = sizeInt.sub(1).toConst();
      const pp = targetUv.mul(vec2(sizeInt)).sub(0.5).toConst();
      const fp = floor(pp).toConst();
      const f = fract(pp).toConst();
      const ifp = ivec2(int(fp.x), int(fp.y)).toConst();
      const tap = (dx: number, dy: number) =>
        textureLoad(this.inputNode, tslClampIvec2(ifp.add(ivec2(dx, dy)), ivec2(0), maxCoord), 0).toConst();

      const sB = tap(0, -1);
      const sC = tap(1, -1);
      const sE = tap(-1, 0);
      const sF = tap(0, 0);
      const sG = tap(1, 0);
      const sH = tap(2, 0);
      const sI = tap(-1, 1);
      const sJ = tap(0, 1);
      const sK = tap(1, 1);
      const sL = tap(2, 1);
      const sN = tap(0, 2);
      const sO = tap(1, 2);

      const luma = (s: Node<'vec4'>) => s.r.mul(0.5).add(s.g).add(s.b.mul(0.5));
      const bL = luma(sB);
      const cL = luma(sC);
      const eL = luma(sE);
      const fL = luma(sF);
      const gL = luma(sG);
      const hL = luma(sH);
      const iL = luma(sI);
      const jL = luma(sJ);
      const kL = luma(sK);
      const lL = luma(sL);
      const nL = luma(sN);
      const oL = luma(sO);

      const dir = vec2(0.0).toVar();
      const len = float(0.0).toVar();
      const w0 = float(1.0).sub(f.x).mul(float(1.0).sub(f.y)).toConst();
      const w1 = f.x.mul(float(1.0).sub(f.y)).toConst();
      const w2 = float(1.0).sub(f.x).mul(f.y).toConst();
      const w3 = f.x.mul(f.y).toConst();

      accumulateEdge(dir, len, w0, bL, eL, fL, gL, jL);
      accumulateEdge(dir, len, w1, cL, fL, gL, hL, kL);
      accumulateEdge(dir, len, w2, fL, iL, jL, kL, nL);
      accumulateEdge(dir, len, w3, gL, jL, kL, lL, oL);

      const dirSq = dir.x.mul(dir.x).add(dir.y.mul(dir.y)).toConst();
      const zro = dirSq.lessThan(easu.dirLengthSqEpsilon).toConst();
      const rDirLen = float(1.0).div(sqrt(max(dirSq, float(easu.dirLengthSqEpsilon)))).toConst();
      dir.x.assign(select(zro, float(1.0), dir.x));
      dir.mulAssign(select(zro, float(1.0), rDirLen));

      len.assign(len.mul(0.5));
      len.mulAssign(len);

      const stretch = dir.x.mul(dir.x).add(dir.y.mul(dir.y)).div(max(abs(dir.x), abs(dir.y))).toConst();
      const len2 = vec2(
        float(1.0).add(stretch.sub(1.0).mul(len)),
        float(1.0).sub(len.mul(0.5)),
      ).toConst();
      const lob = float(0.5).add(float(easu.lobeMinDelta).mul(len)).toConst();
      const clp = float(1.0).div(lob).toConst();

      const aC = vec4(0.0).toVar();
      const aW = float(0.0).toVar();
      accumulateTap(aC, aW, vec2(0, -1).sub(f), dir, len2, lob, clp, sB);
      accumulateTap(aC, aW, vec2(1, -1).sub(f), dir, len2, lob, clp, sC);
      accumulateTap(aC, aW, vec2(-1, 0).sub(f), dir, len2, lob, clp, sE);
      accumulateTap(aC, aW, vec2(0, 0).sub(f), dir, len2, lob, clp, sF);
      accumulateTap(aC, aW, vec2(1, 0).sub(f), dir, len2, lob, clp, sG);
      accumulateTap(aC, aW, vec2(2, 0).sub(f), dir, len2, lob, clp, sH);
      accumulateTap(aC, aW, vec2(-1, 1).sub(f), dir, len2, lob, clp, sI);
      accumulateTap(aC, aW, vec2(0, 1).sub(f), dir, len2, lob, clp, sJ);
      accumulateTap(aC, aW, vec2(1, 1).sub(f), dir, len2, lob, clp, sK);
      accumulateTap(aC, aW, vec2(2, 1).sub(f), dir, len2, lob, clp, sL);
      accumulateTap(aC, aW, vec2(0, 2).sub(f), dir, len2, lob, clp, sN);
      accumulateTap(aC, aW, vec2(1, 2).sub(f), dir, len2, lob, clp, sO);

      aC.divAssign(max(aW, float(easu.weightSumEpsilon)));
      const min4 = min(min(sF, sG), min(sJ, sK)).toConst();
      const max4 = max(max(sF, sG), max(sJ, sK)).toConst();
      return clamp(aC, min4, max4);
    })();

    // RCAS: 5-tap contrast-adaptive sharpening in reversible compressed HDR space.
    const compressHdr = (c: Node<'vec3'>): Node<'vec3'> => {
      const clamped = max(c, vec3(0.0));
      return clamped.div(clamped.add(1.0));
    };
    const expandHdr = (c: Node<'vec3'>): Node<'vec3'> => {
      const clamped = clamp(c, 0.0, rcas.hdrExpandMax);
      return clamped.div(vec3(1.0).sub(clamped));
    };

    const rcasNode = Fn((): Node<'vec4'> => {
      const sizeInt = tslTextureSizeIvec2(this.easuTextureNode).toConst();
      const maxCoord = sizeInt.sub(1).toConst();
      const p = tslClampIvec2(ivec2(floor(uv().mul(vec2(sizeInt)))), ivec2(0), maxCoord).toConst();
      const load = (dx: number, dy: number) =>
        textureLoad(this.easuTextureNode, tslClampIvec2(p.add(ivec2(dx, dy)), ivec2(0), maxCoord), 0).toConst();

      const e = load(0, 0);
      const b = compressHdr(load(0, -1).rgb).toConst();
      const d = compressHdr(load(-1, 0).rgb).toConst();
      const eC = compressHdr(e.rgb).toConst();
      const f = compressHdr(load(1, 0).rgb).toConst();
      const h = compressHdr(load(0, 1).rgb).toConst();

      const mn4 = min(min(b, d), min(f, h)).toConst();
      const mx4 = max(max(b, d), max(f, h)).toConst();
      const rcasLimit = float(rcas.limit);
      const hitMin = min(mn4, eC).div(max(mx4.mul(rcas.neighborTapCount), vec3(rcas.denomEpsilon))).toConst();
      const hitMax = vec3(1.0).sub(max(mx4, eC))
        .div(min(mn4.mul(rcas.neighborTapCount).sub(rcas.neighborTapCount), vec3(-rcas.denomEpsilon)))
        .toConst();
      const lobeRgb = max(hitMin.negate(), hitMax).toConst();

      // sharpness in [0, 1]: 0 disables sharpening, 1 = 0 stops attenuation (max sharpness).
      const stops = float(1.0).sub(clamp(this.sharpnessUniform, 0.0, 1.0)).mul(rcas.maxSharpnessStops);
      const con = select(this.sharpnessUniform.greaterThan(0.0), exp2(stops.negate()), float(0.0));
      const lobe = max(
        rcasLimit.negate(),
        min(max(lobeRgb.r, max(lobeRgb.g, lobeRgb.b)), float(0.0)),
      ).mul(con).toConst();

      const sharpened = b.add(d).add(f).add(h).mul(lobe).add(eC)
        .div(lobe.mul(rcas.neighborTapCount).add(1.0)).toConst();
      return vec4(expandHdr(sharpened), e.a);
    })();

    this.easuMaterial = createFullscreenMaterial(easuNode);
    this.rcasMaterial = createFullscreenMaterial(rcasNode);
    this.quad = new QuadMesh(this.easuMaterial);
    this.quad.frustumCulled = false;
  }

  render(
    renderer: WebGPURenderer,
    source: Texture,
    displayWidth: number,
    displayHeight: number,
    sharpness: number,
  ): Texture {
    this.easuTarget.setSize(displayWidth, displayHeight);
    this.rcasTarget.setSize(displayWidth, displayHeight);
    this.inputNode.value = source;
    this.sharpnessUniform.value = sharpness;
    const previous = renderer.getRenderTarget();
    const autoClear = renderer.autoClear;
    renderer.autoClear = false;
    try {
      this.quad.material = this.easuMaterial;
      renderer.setRenderTarget(this.easuTarget);
      this.quad.render(renderer);

      this.quad.material = this.rcasMaterial;
      renderer.setRenderTarget(this.rcasTarget);
      this.quad.render(renderer);
    } finally {
      this.inputNode.value = placeholderColor;
      renderer.setRenderTarget(previous);
      renderer.autoClear = autoClear;
    }
    return this.rcasTarget.texture;
  }

  dispose(): void {
    this.easuTarget.dispose();
    this.rcasTarget.dispose();
    this.easuMaterial.dispose();
    this.rcasMaterial.dispose();
  }
}

function isJitterableCamera(camera: Camera): camera is PerspectiveCamera | OrthographicCamera {
  return 'isPerspectiveCamera' in camera || 'isOrthographicCamera' in camera;
}

function createSceneRenderTarget(width: number, height: number, samples: number, temporal: boolean): RenderTarget {
  const depthTexture = new DepthTexture(width, height, FloatType);
  const target = new RenderTarget(width, height, {
    count: temporal ? 2 : 1,
    type: HalfFloatType,
    colorSpace: LinearSRGBColorSpace,
    depthBuffer: true,
    depthTexture,
    minFilter: LinearFilter,
    magFilter: LinearFilter,
    generateMipmaps: false,
    samples: temporal ? 0 : samples,
  });
  target.textures[0]!.name = POST_PROCESS_CONFIG.mrtAttachments.output;
  if (temporal && target.textures[1] !== undefined) {
    target.textures[1].name = POST_PROCESS_CONFIG.mrtAttachments.velocity;
  }
  return target;
}

export class ScenePostProcess {
  private readonly renderer: WebGPURenderer;
  private readonly webGpuBackend: boolean;
  private sceneColor: RenderTarget;
  private opaqueScene: RenderTarget | null = null;
  private copiedDepth: RenderTarget | null = null;
  private readonly effectColor = new RenderTarget(1, 1, {
    colorSpace: SRGBColorSpace,
    depthBuffer: false,
    minFilter: LinearFilter,
    magFilter: LinearFilter,
    generateMipmaps: false,
  });
  private readonly captureGroup = new Group();
  private readonly depthCapture = new Mesh(
    new BufferGeometry().setAttribute('position', new Float32BufferAttribute([], 3)),
    new MeshBasicNodeMaterial({ transparent: true, colorWrite: false, depthWrite: false, depthTest: false }),
  );
  private readonly bloom = new SourceBloom();
  private readonly autoExposure: SourceExposure | null;
  private readonly black = new Color(0);
  private readonly scalar: number;
  private readonly hasSceneBloom: boolean;
  private readonly colorCorrection: Data3DTexture | null;

  // Composite TSL uniforms
  private readonly sceneColorNode;
  private readonly bloomColorNode = texture(placeholderColor, uv());
  private readonly hasBloomUniform = uniform(false);
  private readonly bloomUvScaleClampUniform = uniform(new Vector4(1, 1, 1, 1));
  private readonly normalizedBloomUniform;
  private readonly blurStrengthUniform;
  private readonly exposureUniforms;
  private readonly biasScaleUniform;
  private readonly aoUniforms = createAmbientOcclusionCompositeUniforms();
  private readonly toneCurveUniform;
  private readonly toneRangeUniform;
  private readonly correctionUvUniform;
  private readonly colorCorrectionDefaultWeightUniform = uniform(0);
  private readonly viewFadeColorUniform = uniform(new Vector4(...POST_PROCESS_CONFIG.defaultFadeColor));
  private readonly fadeModeUniform = uniform(0);
  private readonly fullScreenGammaUniform = uniform(POST_PROCESS_CONFIG.defaultFullScreenGamma);

  readonly compositeMaterial: NodeMaterial;
  private readonly quad: QuadMesh;

  // AO state
  private ambientOcclusion: SourceAmbientOcclusionPass | null = null;
  private ambientOcclusionDepth: DepthTexture | null = null;
  private ambientOcclusionCamera: PerspectiveCamera | null = null;
  private ambientOcclusionStrength: number = POST_PROCESS_CONFIG.defaultAmbientOcclusionStrength;
  private ambientOcclusionPrepared = false;

  // Quality & upscaler state
  private maxSamples: number = POST_PROCESS_CONFIG.defaultMaxSamples;
  private fsrMode: Scene3DFsrMode = 'off';
  private upscalerMethod: Scene3DUpscalerMethod = 'temporal';
  private fsrSharpness: number = POST_PROCESS_CONFIG.defaultFsrSharpness;
  private currentDisplayWidth = 1;
  private currentDisplayHeight = 1;
  private currentRenderWidth = 1;
  private currentRenderHeight = 1;
  private upscaler: Upscaler | null = null;
  private upscalerConfigKey = '';
  private spatialFsr1: SpatialFsr1Pass | null = null;
  private readonly velocityMrt = mrt({ output, velocity: vec2(velocity as unknown as Node<'vec2'>) });
  private frameJitterCamera: PerspectiveCamera | OrthographicCamera | null = null;
  private pendingHistoryReset = false;
  private resized = true;

  constructor(
    private readonly lighting: MapLighting,
    renderer: WebGPURenderer,
    initialQuality?: Scene3DQualitySettings,
  ) {
    this.renderer = renderer;
    this.webGpuBackend = isWebGpuBackend(renderer);
    if (initialQuality !== undefined) {
      this.maxSamples = msaaSamplesForMode(initialQuality.msaa);
      this.ambientOcclusionStrength = aoStrengthForLevel(initialQuality.ambientOcclusion);
      this.fsrMode = initialQuality.fsr;
      this.upscalerMethod = initialQuality.upscalerMethod;
      this.fsrSharpness = initialQuality.fsrSharpness;
    }

    this.sceneColor = createSceneRenderTarget(1, 1, this.effectiveSamples, this.isTemporalUpscaling);
    this.sceneColorNode = texture(this.sceneColor.texture, uv());

    // The depth callback runs first in Three's transparent list, after every opaque draw.
    this.captureGroup.renderOrder = -Infinity;
    this.depthCapture.name = POST_PROCESS_CONFIG.opaqueCaptureMeshName;
    this.depthCapture.frustumCulled = false;
    this.captureGroup.add(this.depthCapture);

    const curve = tonemapCurve(lighting.tonemap);
    const settings = lighting.bloom ?? sourceEffectsOnlyBloom;
    const exposure = lighting.exposure;
    this.scalar = curve.scale / (POST_PROCESS_CONFIG.engineExposureFactor * exposure.biasScale);
    this.autoExposure = exposure.enabled && exposure.max > exposure.min ? new SourceExposure(exposure) : null;
    this.exposureUniforms = createSceneExposureUniforms(this.scalar);
    this.exposureUniforms.hasAutoExposure.value = this.autoExposure !== null;
    this.biasScaleUniform = uniform(exposure.biasScale);

    const [addStrength, screenStrength, blurStrength] = sourceBloomStrengths(settings);
    const strongest = Math.max(addStrength, screenStrength, blurStrength);
    this.hasSceneBloom = lighting.bloom !== null && strongest > 0;
    const normalized = strongest >= POST_PROCESS_CONFIG.minBloomStrengthEpsilon
      ? new Vector3(addStrength, screenStrength, blurStrength).divideScalar(strongest)
      : new Vector3(1, 0, 0);
    this.normalizedBloomUniform = uniform(normalized);
    this.blurStrengthUniform = uniform(blurStrength);

    const correction = lighting.colorCorrection;
    this.colorCorrection = correction
      ? new Data3DTexture(correction.data, correction.size, correction.size, correction.size)
      : null;
    if (this.colorCorrection) {
      this.colorCorrection.format = RGBAFormat;
      this.colorCorrection.minFilter = this.colorCorrection.magFilter = LinearFilter;
      this.colorCorrection.needsUpdate = true;
    }
    this.correctionUvUniform = uniform(new Vector2(
      correction ? (correction.size - 1) / correction.size : 0,
      correction ? 0.5 / correction.size : 0.5,
    ));
    this.toneCurveUniform = uniform(new Vector4(curve.p, curve.q, curve.r, curve.s));
    this.toneRangeUniform = uniform(new Vector4(curve.u, POST_PROCESS_CONFIG.engineExposureFactor, curve.white, curve.gain));

    // CS2 1.42.0.1 csgo/vulkan post_process_vulkan_50_ps 0-24.
    const lutTexture = this.colorCorrection;
    const { bloomScreen, referenceGamma } = POST_PROCESS_CONFIG;
    const compositeNode = Fn((): Node<'vec4'> => {
      const coord = uv();
      const source = texture(this.sceneColorNode, coord).toConst();
      const scene = source.rgb.toVar();
      scene.mulAssign(tslAmbientOcclusionVisibility(coord, scene, this.aoUniforms));
      const frameExposure = tslSceneExposure(this.exposureUniforms).mul(this.biasScaleUniform).toConst();
      scene.mulAssign(frameExposure);

      const exposed = scene.mul(float(1.0).sub(this.blurStrengthUniform)).toVar();
      const screen = vec3(0.0).toVar();
      If(this.hasBloomUniform, () => {
        const bloomUv = min(coord, this.bloomUvScaleClampUniform.zw).mul(this.bloomUvScaleClampUniform.xy);
        const bloom = texture(this.bloomColorNode, bloomUv).rgb.toConst();
        exposed.addAssign(bloom.mul(this.normalizedBloomUniform.z.mul(frameExposure)));
        exposed.addAssign(bloom.mul(this.normalizedBloomUniform.x));
        const bloomScreenColor = bloom.mul(frameExposure).toConst();
        screen.assign(
          clamp(bloomScreenColor.mul(bloomScreen.scale).div(bloomScreenColor.add(bloomScreen.offset)), 0.0, 1.0)
            .mul(this.normalizedBloomUniform.y),
        );
      });

      const linear = tslMapTonemap(exposed, this.toneCurveUniform, this.toneRangeUniform);
      const tonemapped = tslLinearToSrgb(linear).toConst();
      const display = tonemapped.add(screen).sub(tonemapped.mul(screen)).toVar();
      if (lutTexture !== null) {
        const uvw = clamp(display, 0.0, 1.0)
          .mul(this.correctionUvUniform.x)
          .add(this.correctionUvUniform.y);
        display.assign(
          mix(texture3D(lutTexture, uvw).rgb, display, this.colorCorrectionDefaultWeightUniform),
        );
      }
      const faded = mix(
        this.viewFadeColorUniform.rgb,
        this.viewFadeColorUniform.rgb.mul(display),
        this.fadeModeUniform,
      );
      display.assign(mix(display, faded, this.viewFadeColorUniform.a));
      return vec4(pow(max(display, vec3(0.0)), vec3(this.fullScreenGammaUniform.div(referenceGamma))), source.a);
    })();

    this.compositeMaterial = createFullscreenMaterial(compositeNode);
    this.quad = new QuadMesh(this.compositeMaterial);
    this.quad.frustumCulled = false;
  }

  /** Expose uniform references for inspection and testing. */
  get uniforms() {
    return {
      sceneColor: this.sceneColorNode,
      bloomColor: this.bloomColorNode,
      hasBloom: this.hasBloomUniform,
      bloomUvScaleClamp: this.bloomUvScaleClampUniform,
      normalizedBloom: this.normalizedBloomUniform,
      blurStrength: this.blurStrengthUniform,
      exposureTexture: this.exposureUniforms.exposureTexture,
      hasAutoExposure: this.exposureUniforms.hasAutoExposure,
      fixedExposure: this.exposureUniforms.fixedExposure,
      biasScale: this.biasScaleUniform,
      aoDepth: this.aoUniforms.aoDepth,
      aoVisibility: this.aoUniforms.aoVisibility,
      aoProjection: this.aoUniforms.aoProjection,
      aoStrength: this.aoUniforms.aoStrength,
      toneCurve: this.toneCurveUniform,
      toneRange: this.toneRangeUniform,
      correctionUv: this.correctionUvUniform,
      colorCorrectionDefaultWeight: this.colorCorrectionDefaultWeightUniform,
      viewFadeColor: this.viewFadeColorUniform,
      fadeMode: this.fadeModeUniform,
      fullScreenGamma: this.fullScreenGammaUniform,
    };
  }

  /** Expose spatial FSR 1 materials for WGSL compilation verification. */
  getSpatialFsr1Materials(): { readonly easuMaterial: NodeMaterial; readonly rcasMaterial: NodeMaterial } {
    this.spatialFsr1 ??= new SpatialFsr1Pass();
    return {
      easuMaterial: this.spatialFsr1.easuMaterial,
      rcasMaterial: this.spatialFsr1.rcasMaterial,
    };
  }

  get renderWidth(): number {
    return this.currentRenderWidth;
  }

  get renderHeight(): number {
    return this.currentRenderHeight;
  }

  get displayWidth(): number {
    return this.currentDisplayWidth;
  }

  get displayHeight(): number {
    return this.currentDisplayHeight;
  }

  get isUpscaling(): boolean {
    return this.fsrMode !== 'off';
  }

  /** True when WebGPU FSR 3 temporal accumulation is active. */
  get isTemporalUpscaling(): boolean {
    return this.webGpuBackend && this.fsrMode !== 'off' && this.upscalerMethod === 'temporal';
  }

  /** Effective MSAA samples (0 whenever temporal accumulation is active). */
  get effectiveSamples(): number {
    return this.isTemporalUpscaling ? 0 : this.maxSamples;
  }

  /** Stable unjittered projection matrix when WebGPU temporal upscaling is active. */
  get unjitteredProjectionMatrix(): Matrix4 | null {
    return this.isTemporalUpscaling && this.upscaler !== null ? this.upscaler.unjitteredProjectionMatrix : null;
  }

  get sceneTarget(): RenderTarget {
    return this.sceneColor;
  }

  setView(view: ScenePostProcessView): void {
    this.colorCorrectionDefaultWeightUniform.value = view.colorCorrectionDefaultWeight ?? 0;
    this.viewFadeColorUniform.value.fromArray(view.fadeColor ?? POST_PROCESS_CONFIG.defaultFadeColor);
    this.fadeModeUniform.value = view.fadeMode ?? 0;
    this.fullScreenGammaUniform.value = view.fullScreenGamma ?? POST_PROCESS_CONFIG.defaultFullScreenGamma;
  }

  setMaxSamples(samples: number): void {
    const clamped = Math.max(0, Math.min(POST_PROCESS_CONFIG.maxMsaaSamples, Math.floor(samples)));
    if (clamped === this.maxSamples) return;
    this.maxSamples = clamped;
    this.rebuildSceneTargetIfNeeded();
  }

  setAmbientOcclusionStrength(strength: number): void {
    this.ambientOcclusionStrength = Math.max(0, Math.min(1, strength));
    if (this.ambientOcclusionStrength <= 0) {
      this.aoUniforms.aoStrength.value = 0;
    }
  }

  setUpscalerOptions(options: SceneUpscalerOptions): void {
    const nextMethod = options.method ?? this.upscalerMethod;
    const nextSharpness = options.sharpness === undefined
      ? this.fsrSharpness
      : Math.max(0, Math.min(1, options.sharpness));
    const modeChanged = options.fsr !== this.fsrMode || nextMethod !== this.upscalerMethod;
    this.fsrMode = options.fsr;
    this.upscalerMethod = nextMethod;
    this.fsrSharpness = nextSharpness;
    if (this.upscaler !== null) {
      this.upscaler.settings.sharpness = nextSharpness;
    }
    if (modeChanged) {
      this.upscalerConfigKey = '';
      this.pendingHistoryReset = true;
      this.rebuildSceneTargetIfNeeded();
    }
  }

  setQuality(quality: Scene3DQualitySettings): void {
    this.setMaxSamples(msaaSamplesForMode(quality.msaa));
    this.setAmbientOcclusionStrength(aoStrengthForLevel(quality.ambientOcclusion));
    this.setUpscalerOptions({
      fsr: quality.fsr,
      method: quality.upscalerMethod,
      sharpness: quality.fsrSharpness,
    });
  }

  /** Pre-warms @pmndrs/upscaler compute pipelines when running on WebGPU. */
  async prepareUpscaler(): Promise<void> {
    if (!this.webGpuBackend || !this.isUpscaling) return;
    this.ensureWebGpuUpscaler(this.currentDisplayWidth, this.currentDisplayHeight);
    if (this.upscaler !== null) {
      await this.upscaler.prepare();
    }
  }

  /** Drops temporal upscaler history on seeks, teleports, or camera cuts. */
  resetHistory(): void {
    this.pendingHistoryReset = true;
    this.upscaler?.resetHistory();
  }

  /** Invalidates auto-exposure history before the next present pass. */
  invalidateExposure(): void {
    this.autoExposure?.invalidate();
  }

  /** Applies sub-pixel Halton camera jitter when WebGPU temporal upscaling is active and ready. */
  beginFrame(camera: PerspectiveCamera | OrthographicCamera): void {
    if (!this.isTemporalUpscaling || this.upscaler === null || !this.upscaler.isReady) return;
    this.upscaler.beginFrame(camera);
    velocity.setProjectionMatrix(this.upscaler.unjitteredProjectionMatrix);
    this.frameJitterCamera = camera;
  }

  /** Restores camera view offset after scene rendering completes. */
  endFrame(camera: PerspectiveCamera | OrthographicCamera): void {
    if (this.frameJitterCamera === null) return;
    this.upscaler?.endFrame(camera);
    velocity.setProjectionMatrix(null);
    this.frameJitterCamera = null;
  }

  begin(renderer: WebGPURenderer, width: number, height: number): void {
    this.ambientOcclusionPrepared = false;
    const displayW = Math.max(1, Math.floor(width));
    const displayH = Math.max(1, Math.floor(height));
    this.currentDisplayWidth = displayW;
    this.currentDisplayHeight = displayH;

    let renderW = displayW;
    let renderH = displayH;
    if (this.isUpscaling) {
      const ratio = fsrUpscaleRatio(this.fsrMode);
      const resolved = getRenderResolution(displayW, displayH, ratio);
      renderW = resolved.width;
      renderH = resolved.height;
      if (this.webGpuBackend) {
        this.ensureWebGpuUpscaler(displayW, displayH);
        if (this.upscaler !== null) {
          renderW = this.upscaler.renderWidth;
          renderH = this.upscaler.renderHeight;
        }
      }
    }

    this.rebuildSceneTargetIfNeeded();
    this.resized = this.sceneColor.width !== renderW || this.sceneColor.height !== renderH;
    this.currentRenderWidth = renderW;
    this.currentRenderHeight = renderH;
    this.sceneColor.setSize(renderW, renderH);
    if (this.resized) {
      this.pendingHistoryReset = true;
    }

    if (this.isTemporalUpscaling) {
      renderer.setMRT?.(this.velocityMrt);
    } else {
      renderer.setMRT?.(null);
    }
    renderer.setRenderTarget(this.sceneColor);
  }

  /** Depth consumed while drawing to the scene, or after a later pass clears it. */
  sampleSceneDepth(renderer: WebGPURenderer, preserve: boolean): DepthTexture {
    if (!preserve) return this.sceneColor.depthTexture!;
    const target = this.copiedDepth ??= new RenderTarget(1, 1, {
      format: RGBAFormat,
      depthBuffer: true,
      depthTexture: new DepthTexture(1, 1, FloatType),
    });
    target.setSize(this.sceneColor.width, this.sceneColor.height);
    const previous = renderer.getRenderTarget();
    renderer.initRenderTarget?.(target);
    renderer.setRenderTarget(null);
    renderer.copyTextureToTexture(this.sceneColor.depthTexture!, target.depthTexture!);
    renderer.setRenderTarget(previous);
    return target.depthTexture!;
  }

  /** Use this depth attachment and scene camera during present, until cleared. */
  setAmbientOcclusionDepth(depthTexture: null): void;
  setAmbientOcclusionDepth(depthTexture: DepthTexture | null, camera: PerspectiveCamera, strength?: number): void;
  setAmbientOcclusionDepth(
    depthTexture: DepthTexture | null,
    camera: PerspectiveCamera | null = null,
    strength = this.ambientOcclusionStrength,
  ): void {
    this.ambientOcclusionDepth = depthTexture;
    this.ambientOcclusionCamera = depthTexture === null ? null : camera;
    this.ambientOcclusionStrength = Math.max(0, Math.min(1, strength));
    this.ambientOcclusionPrepared = false;
    if (depthTexture === null) {
      this.aoUniforms.aoStrength.value = 0;
    }
  }

  /** Prepare AO immediately for this frame, after drawing the scene depth. */
  applyAmbientOcclusion(
    renderer: WebGPURenderer,
    depthTexture: DepthTexture,
    camera: PerspectiveCamera,
    strength = this.ambientOcclusionStrength,
  ): void {
    this.ambientOcclusionPrepared = true;
    const clampedStrength = Math.max(0, Math.min(1, strength));
    if (!(clampedStrength > 0)) {
      this.aoUniforms.aoStrength.value = 0;
      return;
    }
    const pass = this.ambientOcclusion ??= new SourceAmbientOcclusionPass();
    const previousMrt = renderer.getMRT?.() ?? null;
    if (previousMrt !== null) renderer.setMRT?.(null);
    try {
      this.aoUniforms.aoVisibility.value = pass.render(renderer, depthTexture, camera);
      this.aoUniforms.aoDepth.value = depthTexture;
      this.aoUniforms.aoProjection.value.copy(pass.depthProjection);
      this.aoUniforms.aoStrength.value = clampedStrength;
    } finally {
      if (previousMrt !== null) renderer.setMRT?.(previousMrt);
    }
  }

  /** Draw opaque surfaces once, then share their resolved depth with transparent effects. */
  renderWithOpaqueScene(
    renderer: WebGPURenderer,
    scene: Scene,
    camera: PerspectiveCamera,
    water: WaterOpaqueSceneUniforms | null,
    smoke: Mesh,
    prepareTransparency: (depth: DepthTexture) => void,
  ): DepthTexture {
    const { width, height } = this.sceneColor;
    let depth = this.sceneColor.depthTexture!;
    const smokeLayers = smoke.layers.mask;
    // Three builds both draw lists before the depth is available. The smoke
    // quad joins that list now; its layer mask is checked again at draw time.
    smoke.visible = true;
    this.depthCapture.onBeforeRender = () => {
      const previousMrt = renderer.getMRT?.() ?? null;
      if (previousMrt !== null) renderer.setMRT?.(null);
      try {
        if (water === null) {
          depth = this.sampleSceneDepth(renderer, true);
        } else {
          const snapshot = this.opaqueScene ??= new RenderTarget(1, 1, {
            type: HalfFloatType,
            colorSpace: LinearSRGBColorSpace,
            depthBuffer: false,
          });
          snapshot.setSize(width, height);
          depth = this.sampleSceneDepth(renderer, true);
          renderer.initRenderTarget?.(snapshot);
          renderer.setRenderTarget(null);
          renderer.copyTextureToTexture(this.sceneColor.texture, snapshot.texture);
          water.tOpaqueColor.value = snapshot.texture;
          water.tOpaqueDepth.value = depth;
          water.uScreenSize.value.set(width, height);
          water.uCameraNearFar.value.set(camera.near, camera.far);
          water.hasOpaqueScene.value = true;
        }
        prepareTransparency(depth);
        if (!smoke.visible) smoke.layers.disableAll();
      } finally {
        if (previousMrt !== null) renderer.setMRT?.(previousMrt);
        renderer.setRenderTarget(this.sceneColor);
      }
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

  present(renderer: WebGPURenderer, effects: Scene | null, camera: Camera, seconds: number | null): void {
    if (this.frameJitterCamera !== null) {
      this.endFrame(this.frameJitterCamera);
    }
    renderer.setMRT?.(null);

    const { width, height } = this.sceneColor;
    const { shift: bloomShift, divisor: bloomDivisor, edgeClampTexels } = POST_PROCESS_CONFIG.bloomQuarterRes;
    if (effects !== null) {
      // CS2 resolves the authored particle bloom into a quarter-resolution target.
      this.effectColor.setSize(Math.max(1, width >> bloomShift), Math.max(1, height >> bloomShift));
      renderer.setRenderTarget(this.effectColor);
      renderer.setClearColor(this.black, 0);
      renderer.clear(true, false, false);
      renderer.render(effects, camera);
    }

    renderer.setRenderTarget(null);

    if (!this.ambientOcclusionPrepared) {
      this.aoUniforms.aoStrength.value = 0;
      if (this.ambientOcclusionDepth !== null && this.ambientOcclusionCamera !== null) {
        this.applyAmbientOcclusion(
          renderer,
          this.ambientOcclusionDepth,
          this.ambientOcclusionCamera,
          this.ambientOcclusionStrength,
        );
      }
    }

    const exposureTex = this.autoExposure?.render(renderer, this.sceneColor.texture, this.resized ? null : seconds) ?? null;
    if (exposureTex !== null) {
      this.exposureUniforms.exposureTexture.value = exposureTex;
    }
    this.exposureUniforms.hasAutoExposure.value = exposureTex !== null;

    const useBloomDepth = this.hasSceneBloom && (this.lighting.bloom?.skyboxStrength ?? 1) !== 1;
    this.hasBloomUniform.value = this.hasSceneBloom || effects !== null;
    if (this.hasBloomUniform.value) {
      this.bloomColorNode.value = this.bloom.render(
        renderer,
        this.sceneColor.texture,
        effects === null ? null : this.effectColor.texture,
        width,
        height,
        this.scalar,
        this.lighting.bloom,
        this.lighting.exposure.biasScale,
        exposureTex,
        useBloomDepth ? this.sceneColor.depthTexture! : null,
      );
      const bloomWidth = Math.max(1, width >> bloomShift);
      const bloomHeight = Math.max(1, height >> bloomShift);
      this.bloomUvScaleClampUniform.value.set(
        width / (bloomDivisor * bloomWidth),
        height / (bloomDivisor * bloomHeight),
        (bloomDivisor * bloomWidth - edgeClampTexels) / width,
        (bloomDivisor * bloomHeight - edgeClampTexels) / height,
      );
    }

    let presentColor: Texture = this.sceneColor.texture;
    if (this.isUpscaling) {
      presentColor = this.runUpscaler(renderer, camera, seconds);
    }
    this.sceneColorNode.value = presentColor;

    this.ambientOcclusionPrepared = false;
    renderer.setRenderTarget(null);
    this.quad.render(renderer);
  }

  private runUpscaler(renderer: WebGPURenderer, camera: Camera, seconds: number | null): Texture {
    if (this.webGpuBackend && this.upscaler !== null && this.upscaler.isReady && isJitterableCamera(camera)) {
      const temporal = this.isTemporalUpscaling;
      const reset = this.pendingHistoryReset || seconds === null || seconds < 0;
      this.pendingHistoryReset = false;
      const depthTexture = this.sceneColor.depthTexture;
      const velocityTexture = this.sceneColor.textures[1];
      this.upscaler.dispatch(
        {
          color: this.sceneColor.textures[0]!,
          ...(temporal
            ? {
                ...(depthTexture === null ? {} : { depth: depthTexture }),
                ...(velocityTexture === undefined ? {} : { velocity: velocityTexture }),
                reset,
                deltaTime: seconds !== null && seconds > 0 ? seconds : POST_PROCESS_CONFIG.defaultTemporalDeltaSeconds,
              }
            : {}),
        },
        camera,
      );
      return this.upscaler.outputTexture;
    }

    // WebGL2 fallback backend (or initial frame while WebGPU upscaler compiles):
    // run pure TSL spatial FSR 1 (EASU + RCAS).
    this.spatialFsr1 ??= new SpatialFsr1Pass();
    return this.spatialFsr1.render(
      renderer,
      this.sceneColor.texture,
      this.currentDisplayWidth,
      this.currentDisplayHeight,
      this.fsrSharpness,
    );
  }

  private ensureWebGpuUpscaler(displayWidth: number, displayHeight: number): void {
    const path: UpscalePath = this.upscalerMethod;
    const ratio = fsrUpscaleRatio(this.fsrMode);
    const key = `${displayWidth}x${displayHeight}:${path}:${ratio}`;
    if (this.upscaler === null) {
      this.upscaler = new Upscaler({ renderer: this.renderer });
      this.upscaler.settings.sharpness = this.fsrSharpness;
    }
    if (this.upscalerConfigKey === key) return;
    this.upscalerConfigKey = key;
    this.upscaler.settings.sharpness = this.fsrSharpness;
    this.upscaler.configure({
      displayWidth,
      displayHeight,
      qualityMode: fsrQualityMode(this.fsrMode),
      customUpscaleRatio: ratio,
      path,
    });
    if (!this.upscaler.isReady) {
      void this.upscaler.prepare().catch(() => {
        // Keep the TSL spatial FSR 1 fallback active if WebGPU compute compilation fails.
      });
    }
  }

  private rebuildSceneTargetIfNeeded(): void {
    const wantSamples = this.effectiveSamples;
    const wantCount = this.isTemporalUpscaling ? 2 : 1;
    if (this.sceneColor.samples === wantSamples && this.sceneColor.textures.length === wantCount) return;
    const width = this.sceneColor.width;
    const height = this.sceneColor.height;
    this.sceneColor.dispose();
    this.sceneColor = createSceneRenderTarget(width, height, wantSamples, wantCount === 2);
    this.sceneColorNode.value = this.sceneColor.texture;
    this.resized = true;
  }

  dispose(): void {
    if (this.frameJitterCamera !== null) {
      this.endFrame(this.frameJitterCamera);
    }
    this.renderer.setMRT?.(null);
    this.upscaler?.dispose();
    this.upscaler = null;
    this.spatialFsr1?.dispose();
    this.spatialFsr1 = null;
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
    this.compositeMaterial.dispose();
  }
}
