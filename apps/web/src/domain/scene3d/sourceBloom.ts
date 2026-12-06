// The pass order follows ValveResourceFormat's BloomRenderer.cs (MIT, see public/licenses).
// The fullscreen programs follow CS2 1.42.0.1 PC bloom shaders in pure TSL.
import {
  Color, DataTexture, DepthTexture, FloatType, HalfFloatType, LinearFilter, NoBlending, RenderTarget, RGBAFormat,
  UnsignedIntType, Vector2, Vector3, type Texture,
} from 'three';
import {
  Fn, If, clamp, dot, float, ivec2, screenCoordinate, texture, textureLoad, uniform, uv, vec2, vec3, vec4,
} from 'three/tsl';
import { NodeMaterial, QuadMesh, type Node, type TextureNode, type WebGPURenderer } from 'three/webgpu';

import type { MapBloom } from '../../data/mapSceneBinary';
import { createSceneExposureUniforms, tslSceneExposure } from './sourceExposure';
import { tslClampIvec2, tslTextureSizeIvec2 } from './tslCommon';

export type SourceBloomSettings = MapBloom;

const BLOOM_BLEND_MODE = {
  add: 'add',
  screen: 'screen',
  blur: 'blur',
} as const satisfies Record<NonNullable<SourceBloomSettings['blendMode']>, NonNullable<SourceBloomSettings['blendMode']>>;

const BLOOM_CONFIG = {
  mipCount: 4,
  baseDivisor: 4,
  minMipExtent: 16,
  minThresholdWidth: 0.0001,
  halfFloatMax: 65504.0,
  lumaWeights: [0.3, 0.59, 0.11] as const,
  effectsOnly: {
    threshold: 1.05,
    thresholdWidth: 1.661,
    levelWeight: 0.2,
    tint: [1, 1, 1] as const,
  },
  upsample: {
    tentRadius: 3.1,
    finalRadius: 1.0,
    tentCenterWeight: 0.25,
    tentSideWeight: 0.125,
    tentCornerWeight: 0.0625,
    finalCornerWeight: 0.25,
  },
  jimenezTaps: [
    [-1, -1, 0.125], [1, -1, 0.125], [-1, 1, 0.125], [1, 1, 0.125], [0, 0, 0.125],
    [0, -2, 0.0625], [-2, 0, 0.0625], [2, 0, 0.0625], [0, 2, 0.0625],
    [-2, -2, 0.03125], [2, -2, 0.03125], [-2, 2, 0.03125], [2, 2, 0.03125],
  ] as readonly (readonly [dx: number, dy: number, weight: number])[],
  blurTaps: [
    [-2.196197, 0.121597],
    [-0.430063, 0.529213],
    [1.0, 0.227595],
    [2.196197, 0.121597],
  ] as readonly (readonly [offset: number, weight: number])[],
} as const;

const { tint: white, levelWeight, threshold, thresholdWidth } = BLOOM_CONFIG.effectsOnly;
export const sourceEffectsOnlyBloom: SourceBloomSettings = {
  addStrength: 1,
  screenStrength: 0,
  blurStrength: 0,
  threshold,
  thresholdWidth,
  weights: [levelWeight, levelWeight, levelWeight, levelWeight, levelWeight],
  tints: [white, white, white, white, white],
};

export function sourceBloomStrengths(settings: SourceBloomSettings): readonly [number, number, number] {
  const { addStrength, screenStrength, blurStrength, blendMode } = settings;
  switch (blendMode) {
    case BLOOM_BLEND_MODE.add: return [addStrength, 0, 0];
    case BLOOM_BLEND_MODE.screen: return [0, screenStrength, 0];
    case BLOOM_BLEND_MODE.blur: return [0, 0, blurStrength];
    default: return [addStrength, screenStrength, blurStrength];
  }
}

const placeholderColor = new DataTexture(new Float32Array([0, 0, 0, 1]), 1, 1, RGBAFormat, FloatType);
placeholderColor.minFilter = LinearFilter;
placeholderColor.magFilter = LinearFilter;
placeholderColor.generateMipmaps = false;
placeholderColor.needsUpdate = true;

const placeholderDepth = new DepthTexture(1, 1, UnsignedIntType);

function createTarget(): RenderTarget {
  return new RenderTarget(1, 1, {
    type: HalfFloatType,
    minFilter: LinearFilter,
    magFilter: LinearFilter,
    depthBuffer: false,
    stencilBuffer: false,
    generateMipmaps: false,
  });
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

export class SourceBloom {
  private readonly mips = Array.from({ length: BLOOM_CONFIG.mipCount }, () => ({ image: createTarget(), scratch: createTarget() }));
  private readonly firstTint = new Vector3();
  private readonly black = new Color(0);
  private readonly savedClearColor = new Color(0);

  // Threshold uniforms
  private readonly inputTextureNode = texture(placeholderColor, uv());
  private readonly effectsNode = texture(placeholderColor, uv());
  private readonly sceneDepthNode = texture(placeholderDepth, uv());
  private readonly exposureUniforms = createSceneExposureUniforms(1);
  private readonly hasEffectsUniform = uniform(false);
  private readonly biasScaleUniform = uniform(1);
  private readonly sceneStrengthUniform = uniform(1);
  private readonly skyboxStrengthUniform = uniform(1);
  private readonly thresholdUniform = uniform(1);
  private readonly thresholdWidthUniform = uniform(1);

  // Filter / blur / upsample uniforms
  private readonly downsampleSourceNode = texture(placeholderColor, uv());
  private readonly blurSourceNode = texture(placeholderColor, uv());
  private readonly blurAxisUniform = uniform(new Vector2(1, 0));
  private readonly upsampleSourceNode = texture(placeholderColor, uv());
  private readonly upsampleCurrentNode = texture(placeholderColor, uv());
  private readonly upsampleOutputSizeUniform = uniform(new Vector2(1, 1));
  private readonly upsampleSourceTintUniform = uniform(new Vector3(1, 1, 1));
  private readonly upsampleCurrentTintUniform = uniform(new Vector3(1, 1, 1));

  readonly thresholdMaterial: NodeMaterial;
  readonly downsampleMaterial: NodeMaterial;
  readonly blurMaterial: NodeMaterial;
  readonly tentMaterial: NodeMaterial;
  readonly finalMaterial: NodeMaterial;
  private readonly quad: QuadMesh;

  constructor() {
    // CS2 1.42.0.1 core/pc downsample_bloomthreshold 0-9.
    const [lumaR, lumaG, lumaB] = BLOOM_CONFIG.lumaWeights;
    const thresholdNode = Fn((): Node<'vec4'> => {
      const texel = vec2(1.0).div(vec2(tslTextureSizeIvec2(this.inputTextureNode))).toConst();
      const baseUv = screenCoordinate.mul(BLOOM_CONFIG.baseDivisor).mul(texel).toConst();
      const color = vec3(0.0).toVar();

      If(this.sceneStrengthUniform.greaterThan(0.0), () => {
        const exposureScale = tslSceneExposure(this.exposureUniforms).mul(this.biasScaleUniform).toConst();
        const accumulated = vec3(0.0).toVar();
        for (const [dx, dy, tapWeight] of BLOOM_CONFIG.jimenezTaps) {
          const tap = baseUv.add(vec2(dx, dy).mul(texel)).toConst();
          const sampleColor = texture(this.inputTextureNode, tap).level(float(0)).rgb.toVar();
          If(this.skyboxStrengthUniform.notEqual(1.0), () => {
            const depthSample = texture(this.sceneDepthNode, tap).level(float(0)).r;
            If(depthSample.equal(1.0), () => {
              sampleColor.mulAssign(this.skyboxStrengthUniform);
            });
          });
          const luminance = dot(sampleColor, vec3(lumaR, lumaG, lumaB));
          const weight = clamp(
            luminance.mul(exposureScale).sub(this.thresholdUniform).div(this.thresholdWidthUniform),
            0.0,
            1.0,
          );
          accumulated.addAssign(sampleColor.mul(weight).mul(tapWeight));
        }
        color.assign(accumulated.mul(this.sceneStrengthUniform));
      });

      If(this.hasEffectsUniform, () => {
        const effectsSize = tslTextureSizeIvec2(this.effectsNode).toConst();
        const coord = tslClampIvec2(ivec2(screenCoordinate), ivec2(0), effectsSize.sub(1));
        color.addAssign(textureLoad(this.effectsNode, coord, 0).rgb);
      });

      return vec4(color, 1.0);
    })();

    // csgo/pc gaussian_bloom_blur pass 0 (downsample).
    const downsampleNode = Fn((): Node<'vec4'> => {
      const texel = vec2(1.0).div(vec2(tslTextureSizeIvec2(this.downsampleSourceNode))).toConst();
      const color = clamp(
        texture(this.downsampleSourceNode, screenCoordinate.mul(2.0).mul(texel)).rgb,
        0.0,
        BLOOM_CONFIG.halfFloatMax,
      );
      return vec4(color, 1.0);
    })();

    // csgo/pc gaussian_bloom_blur pass 1 (separable 4-tap gaussian blur).
    const blurNode = Fn((): Node<'vec4'> => {
      const pixel = screenCoordinate.toConst();
      const texel = vec2(1.0).div(vec2(tslTextureSizeIvec2(this.blurSourceNode))).toConst();
      const color = vec3(0.0).toVar();
      for (const [offset, weight] of BLOOM_CONFIG.blurTaps) {
        const tapUv = pixel.add(this.blurAxisUniform.mul(offset)).mul(texel);
        color.addAssign(texture(this.blurSourceNode, tapUv).rgb.mul(weight));
      }
      return vec4(color, 1.0);
    })();

    const createUpsampleNode = (isTent: boolean): Node<'vec4'> => Fn((): Node<'vec4'> => {
      const { tentRadius, finalRadius, tentCenterWeight, tentSideWeight, tentCornerWeight, finalCornerWeight } =
        BLOOM_CONFIG.upsample;
      const outputSize = this.upsampleOutputSizeUniform;
      const sampleUv = screenCoordinate.div(outputSize).toConst();
      const radius = vec2(isTent ? tentRadius : finalRadius).div(outputSize).toConst();
      const corners = texture(this.upsampleSourceNode, sampleUv.sub(radius)).rgb
        .add(texture(this.upsampleSourceNode, sampleUv.add(radius)).rgb)
        .add(texture(this.upsampleSourceNode, sampleUv.add(vec2(radius.x.negate(), radius.y))).rgb)
        .add(texture(this.upsampleSourceNode, sampleUv.add(vec2(radius.x, radius.y.negate()))).rgb)
        .toConst();

      let upsampled: Node<'vec3'>;
      if (isTent) {
        const sides = texture(this.upsampleSourceNode, sampleUv.add(vec2(radius.x, 0.0))).rgb
          .add(texture(this.upsampleSourceNode, sampleUv.sub(vec2(radius.x, 0.0))).rgb)
          .add(texture(this.upsampleSourceNode, sampleUv.add(vec2(0.0, radius.y))).rgb)
          .add(texture(this.upsampleSourceNode, sampleUv.sub(vec2(0.0, radius.y))).rgb)
          .toConst();
        upsampled = texture(this.upsampleSourceNode, sampleUv).rgb.mul(tentCenterWeight)
          .add(sides.mul(tentSideWeight))
          .add(corners.mul(tentCornerWeight));
      } else {
        upsampled = corners.mul(finalCornerWeight);
      }

      const color = upsampled.mul(this.upsampleSourceTintUniform)
        .add(texture(this.upsampleCurrentNode, sampleUv).rgb.mul(this.upsampleCurrentTintUniform));
      return vec4(color, float(1.0));
    })();

    this.thresholdMaterial = createFullscreenMaterial(thresholdNode);
    this.downsampleMaterial = createFullscreenMaterial(downsampleNode);
    this.blurMaterial = createFullscreenMaterial(blurNode);
    this.tentMaterial = createFullscreenMaterial(createUpsampleNode(true));
    this.finalMaterial = createFullscreenMaterial(createUpsampleNode(false));
    this.quad = new QuadMesh(this.thresholdMaterial);
    this.quad.frustumCulled = false;
  }

  /** Expose uniform references for inspection and testing. */
  get uniforms() {
    return {
      inputTexture: this.inputTextureNode,
      effects: this.effectsNode,
      sceneDepth: this.sceneDepthNode,
      hasEffects: this.hasEffectsUniform,
      fixedExposure: this.exposureUniforms.fixedExposure,
      exposureTexture: this.exposureUniforms.exposureTexture,
      hasAutoExposure: this.exposureUniforms.hasAutoExposure,
      biasScale: this.biasScaleUniform,
      sceneStrength: this.sceneStrengthUniform,
      skyboxStrength: this.skyboxStrengthUniform,
      threshold: this.thresholdUniform,
      thresholdWidth: this.thresholdWidthUniform,
      downsampleSource: this.downsampleSourceNode,
      blurSource: this.blurSourceNode,
      blurAxis: this.blurAxisUniform,
      upsampleSource: this.upsampleSourceNode,
      upsampleCurrent: this.upsampleCurrentNode,
      upsampleOutputSize: this.upsampleOutputSizeUniform,
      upsampleSourceTint: this.upsampleSourceTintUniform,
      upsampleCurrentTint: this.upsampleCurrentTintUniform,
    };
  }

  // The input is the resolved linear scene. The optional effects texture contains
  // linear particle colors. The accumulated texture is consumed by the final post-process pass.
  render(
    renderer: WebGPURenderer,
    sceneColor: Texture,
    effectsBloom: Texture | null,
    width: number,
    height: number,
    exposure: number,
    mapBloom: SourceBloomSettings | null,
    biasScale: number,
    exposureTexture: Texture | null,
    sceneDepth: Texture | null,
  ): Texture {
    const settings = mapBloom ?? sourceEffectsOnlyBloom;
    const previous = renderer.getRenderTarget();
    const autoClear = renderer.autoClear;
    const draw = (shader: NodeMaterial, destination: RenderTarget) => {
      this.quad.material = shader;
      renderer.setRenderTarget(destination);
      this.quad.render(renderer);
    };
    const tint = (value: Vector3, index: number) =>
      value.fromArray(settings.tints[index]!).multiplyScalar(settings.weights[index]!);

    renderer.autoClear = false;
    try {
      for (const [index, mip] of this.mips.entries()) {
        const divisor = BLOOM_CONFIG.baseDivisor * 2 ** index;
        const w = Math.max(1, Math.floor(width / divisor));
        const h = Math.max(1, Math.floor(height / divisor));
        mip.image.setSize(w, h);
        mip.scratch.setSize(w, h);
      }
      const first = this.mips[0]!;
      if (first.image.width < BLOOM_CONFIG.minMipExtent || first.image.height < BLOOM_CONFIG.minMipExtent) {
        const previousColor = renderer.getClearColor(this.savedClearColor);
        const previousAlpha = renderer.getClearAlpha();
        renderer.setRenderTarget(first.scratch);
        renderer.setClearColor(this.black, 0);
        renderer.clear(true, false, false);
        renderer.setClearColor(previousColor, previousAlpha);
        return first.scratch.texture;
      }

      this.inputTextureNode.value = sceneColor;
      this.effectsNode.value = effectsBloom ?? placeholderColor;
      this.hasEffectsUniform.value = effectsBloom !== null;
      this.exposureUniforms.fixedExposure.value = exposure;
      this.exposureUniforms.exposureTexture.value = exposureTexture ?? this.exposureUniforms.exposureTexture.value;
      this.exposureUniforms.hasAutoExposure.value = exposureTexture !== null;
      this.biasScaleUniform.value = biasScale;
      this.sceneStrengthUniform.value = mapBloom ? Math.max(...sourceBloomStrengths(settings)) : 0;
      this.sceneDepthNode.value = sceneDepth ?? placeholderDepth;
      this.skyboxStrengthUniform.value = sceneDepth === null ? 1 : Math.max(0, settings.skyboxStrength ?? 1);
      this.thresholdUniform.value = settings.threshold;
      this.thresholdWidthUniform.value = Math.max(BLOOM_CONFIG.minThresholdWidth, settings.thresholdWidth);
      draw(this.thresholdMaterial, first.image);

      for (const [level, mip] of this.mips.entries()) {
        if (level > 0) {
          this.downsampleSourceNode.value = this.mips[level - 1]!.image.texture;
          draw(this.downsampleMaterial, mip.image);
        }
        this.blurSourceNode.value = mip.image.texture;
        this.blurAxisUniform.value.set(1, 0);
        draw(this.blurMaterial, mip.scratch);
        this.blurSourceNode.value = mip.scratch.texture;
        this.blurAxisUniform.value.set(0, 1);
        draw(this.blurMaterial, mip.image);
      }

      const topMipIndex = BLOOM_CONFIG.mipCount - 1;
      const firstUpsampleLevel = topMipIndex - 1;
      let accumulated = this.mips[topMipIndex]!.image.texture;
      for (let level = firstUpsampleLevel; level >= 0; --level) {
        const mip = this.mips[level]!;
        const shader = level === 0 ? this.finalMaterial : this.tentMaterial;
        this.upsampleSourceNode.value = accumulated;
        this.upsampleCurrentNode.value = mip.image.texture;
        this.upsampleOutputSizeUniform.value.set(mip.image.width, mip.image.height);
        if (level === firstUpsampleLevel) tint(this.upsampleSourceTintUniform.value, BLOOM_CONFIG.mipCount);
        else this.upsampleSourceTintUniform.value.setScalar(1);
        tint(this.upsampleCurrentTintUniform.value, level + 1);
        if (level === 0) this.upsampleCurrentTintUniform.value.add(tint(this.firstTint, 0));
        draw(shader, mip.scratch);
        accumulated = mip.scratch.texture;
      }
      return accumulated;
    } finally {
      this.inputTextureNode.value = placeholderColor;
      this.effectsNode.value = placeholderColor;
      this.sceneDepthNode.value = placeholderDepth;
      this.downsampleSourceNode.value = placeholderColor;
      this.blurSourceNode.value = placeholderColor;
      this.upsampleSourceNode.value = placeholderColor;
      this.upsampleCurrentNode.value = placeholderColor;
      renderer.setRenderTarget(previous);
      renderer.autoClear = autoClear;
    }
  }

  dispose(): void {
    this.thresholdMaterial.dispose();
    this.downsampleMaterial.dispose();
    this.blurMaterial.dispose();
    this.tentMaterial.dispose();
    this.finalMaterial.dispose();
    for (const mip of this.mips) {
      mip.image.dispose();
      mip.scratch.dispose();
    }
  }
}

export type { TextureNode };
