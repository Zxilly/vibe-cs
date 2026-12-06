import {
  DataTexture, FloatType, NearestFilter, NoBlending, RedFormat, RenderTarget, RGBAFormat, RGBAIntegerFormat,
  UnsignedIntType, Vector2, Vector4, type Texture,
} from 'three';
import {
  Fn, If, Loop, abs, bool, clamp, dot, exp2, float, floatBitsToUint, int, ivec2, log2, max, min, not,
  screenCoordinate, select, sign, texture, textureLoad, textureSize, uint, uintBitsToFloat, uniform, uv, uvec3, uvec4,
  vec2, vec3, vec4,
} from 'three/tsl';
import { NodeMaterial, QuadMesh, type Node, type TextureNode, type UniformNode, type WebGPURenderer } from 'three/webgpu';

import type { MapExposure } from '../../data/mapSceneBinary';

const tileSize = 16;
const logMin = -8;
const logRange = 13;

const placeholderColor = new DataTexture(new Float32Array([0, 0, 0, 1]), 1, 1, RGBAFormat, FloatType);
placeholderColor.minFilter = NearestFilter;
placeholderColor.magFilter = NearestFilter;
placeholderColor.generateMipmaps = false;
placeholderColor.needsUpdate = true;

const placeholderExposure = new DataTexture(new Float32Array([1]), 1, 1, RedFormat, FloatType);
placeholderExposure.minFilter = NearestFilter;
placeholderExposure.magFilter = NearestFilter;
placeholderExposure.generateMipmaps = false;
placeholderExposure.needsUpdate = true;

const minIvec2 = min as unknown as (a: Node<'ivec2'>, b: Node<'ivec2'>) => Node<'ivec2'>;

export interface SceneExposureUniforms {
  readonly exposureTexture: TextureNode;
  readonly hasAutoExposure: UniformNode<'bool', boolean>;
  readonly fixedExposure: UniformNode<'float', number>;
}

export function createSceneExposureUniforms(fixedExposure = 1): SceneExposureUniforms {
  return {
    exposureTexture: texture(placeholderExposure, uv()),
    hasAutoExposure: uniform(false),
    fixedExposure: uniform(fixedExposure),
  };
}

/** Reads the 1×1 auto-exposure target when active, falling back to fixed exposure. */
export function tslSceneExposure(uniforms: SceneExposureUniforms): Node<'float'> {
  return select(
    uniforms.hasAutoExposure,
    textureLoad(uniforms.exposureTexture, ivec2(0, 0), 0).r,
    uniforms.fixedExposure,
  );
}

function createTarget(
  format: typeof RedFormat | typeof RGBAIntegerFormat,
  type: typeof FloatType | typeof UnsignedIntType,
): RenderTarget {
  return new RenderTarget(1, 1, {
    format,
    type,
    minFilter: NearestFilter,
    magFilter: NearestFilter,
    depthBuffer: false,
    generateMipmaps: false,
  });
}

function createFullscreenMaterial(fragmentNode: Node): NodeMaterial {
  const material = new NodeMaterial();
  material.fragmentNode = fragmentNode;
  material.blending = NoBlending;
  material.depthTest = false;
  material.depthWrite = false;
  material.toneMapped = false;
  return material;
}

function sumTilesNode(tilesNode: TextureNode, base: Node<'ivec2'>, count: Node<'ivec2'>): Node<'uvec3'> {
  const sum = uint(0).toVar();
  const metered = vec2(0.0).toVar();
  Loop({ start: int(0), end: count.y, type: 'int', condition: '<' }, ({ i: y }) => {
    Loop({ start: int(0), end: count.x, type: 'int', condition: '<' }, ({ i: x }) => {
      const tile = (textureLoad(tilesNode, base.add(ivec2(x, y)), 0) as unknown as Node<'uvec4'>).toConst();
      sum.addAssign(tile.r);
      metered.addAssign(vec2(
        uintBitsToFloat(tile.g) as unknown as Node<'float'>,
        uintBitsToFloat(tile.b) as unknown as Node<'float'>,
      ));
    });
  });
  return uvec3(
    sum,
    floatBitsToUint(metered.x) as unknown as Node<'uint'>,
    floatBitsToUint(metered.y) as unknown as Node<'uint'>,
  );
}

export class SourceExposure {
  private readonly tiles = createTarget(RGBAIntegerFormat, UnsignedIntType);
  private readonly groups = createTarget(RGBAIntegerFormat, UnsignedIntType);
  private readonly history = [
    createTarget(RedFormat, FloatType),
    createTarget(RedFormat, FloatType),
  ] as const;

  private readonly sceneColorNode = texture(placeholderColor, uv());
  private readonly tilesInputNode = texture(this.tiles.texture, uv());
  private readonly groupsInputNode = texture(this.groups.texture, uv());
  private readonly previousNode = texture(placeholderExposure, uv());

  private readonly boundedMeteringUniform: UniformNode<'bool', boolean>;
  private readonly meteringBoundsUniform: UniformNode<'vec4', Vector4>;
  private readonly meteringBiasUniform: UniformNode<'vec2', Vector2>;
  private readonly boundsUniform: UniformNode<'vec2', Vector2>;
  private readonly ratesUniform: UniformNode<'vec2', Vector2>;
  private readonly compensationUniform: UniformNode<'float', number>;
  private readonly secondsUniform = uniform(0);
  private readonly resetUniform = uniform(true);
  private readonly pixelCountUniform = uniform(0, 'uint');

  readonly meterMaterial: NodeMaterial;
  readonly reduceMaterial: NodeMaterial;
  readonly adaptMaterial: NodeMaterial;
  private readonly quad: QuadMesh;

  private index: 0 | 1 = 0;
  private initialized = false;
  private materialGeneration: number | undefined;

  constructor(settings: MapExposure) {
    const metering = settings.metering;
    const shadows = metering != null && metering.minShadowLum >= 0 && metering.maxShadowLum > metering.minShadowLum;
    const highlights = metering != null && metering.minHighlightLum >= 0 && metering.maxHighlightLum > metering.minHighlightLum;
    this.boundedMeteringUniform = uniform(shadows || highlights);
    this.meteringBoundsUniform = uniform(new Vector4(
      shadows ? metering.maxShadowLum : 0,
      shadows ? 1 / (metering.maxShadowLum - metering.minShadowLum) : 0,
      highlights ? metering.minHighlightLum : 0,
      highlights ? 1 / (metering.maxHighlightLum - metering.minHighlightLum) : 0,
    ));
    this.meteringBiasUniform = uniform(new Vector2(
      shadows ? metering.exposureBiasShadows : 0,
      highlights ? metering.exposureBiasHighlights : 0,
    ));
    this.boundsUniform = uniform(new Vector2(settings.min, settings.max));
    this.ratesUniform = uniform(new Vector2(settings.speedUp, settings.speedDown));
    this.compensationUniform = uniform(settings.compensation);

    // histogram_cs_pc_50_cs 0-0 and 0-2. Summing each pixel's truncated bin
    // yields the same first moment as summing 256 bin counts multiplied by their
    // indices.
    const meterNode = Fn((): Node<'uvec4'> => {
      const base = ivec2(screenCoordinate).mul(tileSize).toConst();
      const sourceSize = ivec2(textureSize(this.sceneColorNode) as unknown as Node<'uvec2'>).toConst();
      const remaining = minIvec2(sourceSize.sub(base), ivec2(tileSize)).toConst();
      const sum = uint(0).toVar();
      const metered = vec2(0.0).toVar();
      Loop({ start: int(0), end: remaining.y, type: 'int', condition: '<' }, ({ i: y }) => {
        Loop({ start: int(0), end: remaining.x, type: 'int', condition: '<' }, ({ i: x }) => {
          const rgb = textureLoad(this.sceneColorNode, base.add(ivec2(x, y)), 0).rgb.toConst();
          const luminance = dot(rgb, vec3(0.2125, 0.7154, 0.0721)).toConst();
          const normalized = clamp(
            log2(max(luminance, float(0.005))).sub(logMin).div(logRange),
            0.0,
            1.0,
          );
          const bin = uint(normalized.mul(255.0)).toConst();
          sum.addAssign(bin);
          If(this.boundedMeteringUniform, () => {
            const rawTail = clamp(
              vec2(
                this.meteringBoundsUniform.x.sub(luminance),
                luminance.sub(this.meteringBoundsUniform.z),
              ).mul(this.meteringBoundsUniform.yw),
              0.0,
              1.0,
            ).toConst();
            const tail = rawTail.mul(rawTail).mul(vec2(3.0).sub(rawTail.mul(2.0))).toConst();
            const weight = float(1.0).sub(tail.x).mul(float(1.0).sub(tail.y)).toConst();
            const biased = float(bin).sub(dot(tail, this.meteringBiasUniform).mul(255.0 / logRange));
            metered.addAssign(vec2(biased.mul(weight), weight));
          });
        });
      });
      // RGBA32UI keeps the bin sum exact and carries both float statistics losslessly.
      return uvec4(
        sum,
        floatBitsToUint(metered.x) as unknown as Node<'uint'>,
        floatBitsToUint(metered.y) as unknown as Node<'uint'>,
        uint(1),
      );
    })();

    const reduceNode = Fn((): Node<'uvec4'> => {
      const base = ivec2(screenCoordinate).mul(tileSize).toConst();
      const tileDims = ivec2(textureSize(this.tilesInputNode) as unknown as Node<'uvec2'>).toConst();
      const count = minIvec2(tileDims.sub(base), ivec2(tileSize)).toConst();
      const totals = sumTilesNode(this.tilesInputNode, base, count);
      return uvec4(totals, uint(1));
    })();

    const adaptNode = Fn((): Node<'vec4'> => {
      const groupDims = ivec2(textureSize(this.groupsInputNode) as unknown as Node<'uvec2'>).toConst();
      const sum = sumTilesNode(this.groupsInputNode, ivec2(0, 0), groupDims).toConst();
      const meanBin = float(sum.r).div(max(float(1.0), float(this.pixelCountUniform))).toConst();
      const luminance = exp2(meanBin.mul(logRange / 255.0).add(logMin)).toVar();
      const useHeld = bool(false).toVar();
      const heldValue = float(1.0).toVar();

      If(this.boundedMeteringUniform, () => {
        const metered = vec2(
          uintBitsToFloat(sum.g) as unknown as Node<'float'>,
          uintBitsToFloat(sum.b) as unknown as Node<'float'>,
        ).toConst();
        If(metered.y.lessThan(1e-4), () => {
          heldValue.assign(select(
            this.resetUniform,
            clamp(float(1.0), this.boundsUniform.x, this.boundsUniform.y).mul(this.compensationUniform),
            textureLoad(this.previousNode, ivec2(0, 0), 0).r,
          ));
          useHeld.assign(true);
        }).Else(() => {
          luminance.mulAssign(exp2(metered.x.div(metered.y).sub(meanBin).mul(logRange / 255.0)));
        });
      });

      const outExposure = heldValue.toVar();
      If(not(useHeld), () => {
        const target = clamp(
          float(0.18).div(luminance),
          this.boundsUniform.x,
          this.boundsUniform.y,
        ).mul(this.compensationUniform).toVar();

        If(not(this.resetUniform).and(this.ratesUniform.x.greaterThan(0.0)), () => {
          const current = textureLoad(this.previousNode, ivec2(0, 0), 0).r.toConst();
          const currentEv = log2(current).toConst();
          const delta = log2(target).sub(currentEv).toConst();
          const stepSize = select(delta.greaterThan(0.0), this.ratesUniform.x, this.ratesUniform.y)
            .mul(this.secondsUniform).toConst();
          If(abs(delta).greaterThan(stepSize), () => {
            target.assign(exp2(currentEv.add(sign(delta).mul(stepSize))));
          });
        });

        outExposure.assign(target);
      });

      return vec4(outExposure, 0.0, 0.0, 1.0);
    })();

    this.meterMaterial = createFullscreenMaterial(meterNode);
    this.reduceMaterial = createFullscreenMaterial(reduceNode);
    this.adaptMaterial = createFullscreenMaterial(adaptNode);
    this.quad = new QuadMesh(this.meterMaterial);
    this.quad.frustumCulled = false;
  }

  /** Expose uniform references for inspection and testing. */
  get uniforms() {
    return {
      sceneColor: this.sceneColorNode,
      previous: this.previousNode,
      boundedMetering: this.boundedMeteringUniform,
      meteringBounds: this.meteringBoundsUniform,
      meteringBias: this.meteringBiasUniform,
      bounds: this.boundsUniform,
      rates: this.ratesUniform,
      compensation: this.compensationUniform,
      seconds: this.secondsUniform,
      reset: this.resetUniform,
      pixelCount: this.pixelCountUniform,
    };
  }

  /** Invalidate history before the next draw, even if the replay tick is unchanged. */
  invalidate(): void {
    this.initialized = false;
  }

  /** Null time starts a shot. A material revision change also forces a fresh meter. */
  render(
    renderer: WebGPURenderer,
    sceneColor: Texture,
    seconds: number | null,
    materialGeneration?: number,
  ): Texture {
    const current = this.history[this.index];
    const reset = !this.initialized || seconds === null || seconds < 0 || materialGeneration !== this.materialGeneration;
    if (!reset && seconds === 0) return current.texture;
    const destination = this.history[this.index === 0 ? 1 : 0];
    const previousTarget = renderer.getRenderTarget();
    const autoClear = renderer.autoClear;
    renderer.autoClear = false;
    try {
      const { width, height } = sceneColor;
      this.tiles.setSize(Math.max(1, Math.ceil(width / tileSize)), Math.max(1, Math.ceil(height / tileSize)));
      this.groups.setSize(Math.max(1, Math.ceil(this.tiles.width / tileSize)), Math.max(1, Math.ceil(this.tiles.height / tileSize)));
      this.sceneColorNode.value = sceneColor;
      this.quad.material = this.meterMaterial;
      renderer.setRenderTarget(this.tiles);
      this.quad.render(renderer);

      this.quad.material = this.reduceMaterial;
      renderer.setRenderTarget(this.groups);
      this.quad.render(renderer);

      this.pixelCountUniform.value = width * height;
      this.previousNode.value = reset ? placeholderExposure : current.texture;
      this.resetUniform.value = reset;
      this.secondsUniform.value = reset ? 0 : seconds ?? 0;
      this.quad.material = this.adaptMaterial;
      renderer.setRenderTarget(destination);
      this.quad.render(renderer);
    } finally {
      this.sceneColorNode.value = placeholderColor;
      renderer.setRenderTarget(previousTarget);
      renderer.autoClear = autoClear;
    }
    this.index = this.index === 0 ? 1 : 0;
    this.initialized = true;
    this.materialGeneration = materialGeneration;
    return destination.texture;
  }

  dispose(): void {
    this.tiles.dispose();
    this.groups.dispose();
    for (const historyTarget of this.history) historyTarget.dispose();
    this.meterMaterial.dispose();
    this.reduceMaterial.dispose();
    this.adaptMaterial.dispose();
  }
}
