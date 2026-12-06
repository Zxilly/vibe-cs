import type { RenderTarget, Texture } from 'three';
import {
  Discard, If, clamp, dFdx, dFdy, dot, float, fract, fwidth, int, length, log2, max, min, mix,
  textureSize, uniform, uniformArray, vec2,
} from 'three/tsl';
import type { Node, TextureNode, UniformArrayNode, UniformNode, WebGPURenderer } from 'three/webgpu';

const FOLIAGE_COVERAGE_CONFIG = {
  minMultisamples: 2,
  minAnisotropy: 1.0,
  edgeFootprintScale: 4.0,
  edgeDiscardThreshold: 0.001,
  edgeFwidthEpsilon: 1e-6,
  defaultFwidthEpsilon: 1e-4,
} as const;

// External multisample render targets that do not report samples directly.
const externalMultisampleTargets = new WeakSet<RenderTarget>();

export function registerFoliageMultisampleTarget(target: RenderTarget): void {
  externalMultisampleTargets.add(target);
}

export type FoliageCoverageRenderer = Pick<WebGPURenderer, 'getRenderTarget' | 'samples'>;

export function foliageCoverageAvailable(renderer: FoliageCoverageRenderer): boolean {
  const target = renderer.getRenderTarget();
  return target === null
    ? renderer.samples >= FOLIAGE_COVERAGE_CONFIG.minMultisamples
    : target.samples >= FOLIAGE_COVERAGE_CONFIG.minMultisamples || externalMultisampleTargets.has(target);
}

export interface MipCoverageUniforms {
  readonly mapAlphaCutoffs: UniformArrayNode<'float'>;
  readonly mapAlphaAnisotropy: UniformNode<'float', number>;
  readonly cutoffCount: number;
}

export function mipCoverageUniforms(texture: Texture, cutoffs: readonly number[]): MipCoverageUniforms {
  return {
    mapAlphaCutoffs: uniformArray(Array.from(cutoffs), 'float'),
    mapAlphaAnisotropy: uniform(texture.anisotropy),
    cutoffCount: cutoffs.length,
  };
}

/**
 * Interpolates the alpha thresholds of the two mip levels sampled by `mapTexNode`
 * at `uvNode`, matching CS2's mip-preserving cutout coverage.
 */
export function tslMapAlphaCutoff(
  mapTexNode: TextureNode,
  uvNode: Node<'vec2'>,
  alphaTestNode: Node<'float'>,
  mipUniforms: MipCoverageUniforms | null,
): Node<'float'> {
  if (mipUniforms === null || mipUniforms.cutoffCount <= 1) return alphaTestNode;
  const size = vec2(textureSize(mapTexNode, int(0)) as unknown as Node<'uvec2'>);
  const x = dFdx(uvNode).mul(size);
  const y = dFdy(uvNode).mul(size);
  const axes = vec2(dot(x, x), dot(y, y));
  const aniso = max(mipUniforms.mapAlphaAnisotropy, float(FOLIAGE_COVERAGE_CONFIG.minAnisotropy));
  const footprint = max(min(axes.x, axes.y), max(axes.x, axes.y).div(aniso.mul(aniso)));
  const maxIndex = mipUniforms.cutoffCount - 1;
  const lod = clamp(log2(max(footprint, float(1.0))).mul(0.5), 0.0, float(maxIndex));
  const low = lod.toInt();
  const high = (min as unknown as (a: Node<'int'>, b: Node<'int'>) => Node<'int'>)(low.add(int(1)), int(maxIndex));
  const cLow = mipUniforms.mapAlphaCutoffs.element(low);
  const cHigh = mipUniforms.mapAlphaCutoffs.element(high);
  return mix(cLow, cHigh, fract(lod));
}

export interface MapAlphaTestOptions {
  readonly mapTexNode: TextureNode;
  readonly mapUvNode: Node<'vec2'>;
  readonly coverageUvNode: Node<'vec2'>;
  readonly diffuseAlphaNode: Node<'float'>;
  readonly alphaTestNode: Node<'float'>;
  readonly mapDepthOnlyNode: Node<'bool'>;
  readonly mipUniforms: MipCoverageUniforms | null;
  readonly foliageSurface: boolean;
  readonly alphaToCoverage: boolean;
  readonly alphaEdgeStrengthNode: Node<'float'> | null;
}

/**
 * Applies CS2 cutout alpha testing and optional alpha-to-coverage edge sharpening.
 * Returns the resulting coverage value (or `1.0` when alpha-to-coverage is inactive).
 */
export function tslMapAlphaTest(options: MapAlphaTestOptions): Node<'float'> {
  const {
    mapTexNode, mapUvNode, coverageUvNode, diffuseAlphaNode, alphaTestNode,
    mapDepthOnlyNode, mipUniforms, foliageSurface, alphaToCoverage, alphaEdgeStrengthNode,
  } = options;

  if (foliageSurface) {
    // depth_only_foliage_pc_50_ps 2-0: sample W, compare alphaTest, discard.
    If(mapDepthOnlyNode, () => {
      If(mapTexNode.sample(mapUvNode).a.lessThan(alphaTestNode), () => {
        Discard();
      });
    });
  }

  const cutoff = tslMapAlphaCutoff(mapTexNode, mapUvNode, alphaTestNode, mipUniforms);
  const sampleCoverage = float(1.0).toVar();

  if (alphaToCoverage) {
    if (alphaEdgeStrengthNode !== null) {
      const coverage = clamp(
        float(0.5).add(diffuseAlphaNode.sub(cutoff).div(max(fwidth(diffuseAlphaNode), float(FOLIAGE_COVERAGE_CONFIG.edgeFwidthEpsilon)))),
        0.0,
        1.0,
      );
      const footprint = clamp(length(fwidth(coverageUvNode)).mul(FOLIAGE_COVERAGE_CONFIG.edgeFootprintScale), 0.0, 1.0);
      sampleCoverage.assign(mix(coverage, diffuseAlphaNode, mix(float(1.0), footprint, alphaEdgeStrengthNode)));
      If(sampleCoverage.lessThan(FOLIAGE_COVERAGE_CONFIG.edgeDiscardThreshold), () => {
        Discard();
      });
    } else {
      sampleCoverage.assign(
        clamp(diffuseAlphaNode.sub(cutoff).div(max(fwidth(diffuseAlphaNode), float(FOLIAGE_COVERAGE_CONFIG.defaultFwidthEpsilon))).add(0.5), 0.0, 1.0),
      );
      If(sampleCoverage.lessThanEqual(0.0), () => {
        Discard();
      });
    }
  } else if (alphaEdgeStrengthNode !== null) {
    If(diffuseAlphaNode.sub(cutoff).lessThan(FOLIAGE_COVERAGE_CONFIG.edgeDiscardThreshold), () => {
      Discard();
    });
  } else {
    If(diffuseAlphaNode.lessThan(cutoff), () => {
      Discard();
    });
  }

  return sampleCoverage;
}
