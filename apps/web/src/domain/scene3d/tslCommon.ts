import {
  Discard,
  Fn,
  If,
  abs,
  clamp,
  cross,
  dFdx,
  dFdy,
  dot,
  float,
  inverseSqrt,
  ivec2,
  mat3,
  max,
  min,
  mix,
  normalize,
  pow,
  select,
  textureSize,
  vec2,
  vec3,
  vec4,
} from 'three/tsl';
import type { Node, NodeMaterial, TextureNode } from 'three/webgpu';

const TSL_MATH_CONFIG = {
  /** Source 2 octahedral normal unpack offset (256 / 255). */
  octahedralNormalOffset: 1.00392163,
  /** IEC 61966-2-1 linear-to-sRGB OETF parameters. */
  srgb: {
    gamma: 2.4,
    scale: 1.055,
    offset: 0.055,
    linearSlope: 12.92,
    linearThreshold: 0.0031308,
  },
  /** Minimum denominator guard in the filmic tonemap curve. */
  tonemapDenominatorEpsilon: 1e-6,
  /** CS2 bilateral AO linear depth key scale (`clamp(abs(viewZ) * scale, 0, 1)`). */
  aoDepthKeyScale: 0.0002,
  /** Minimum squared tangent length before falling back to zero. */
  tangentLengthSqEpsilon: 1e-12,
} as const;

/**
 * Decodes a Source 2 octahedral normal packed into two [0, 1] channels into a
 * unit tangent-space normal vector. Matches `sourceOctahedralNormal` in CS2.
 */
export const tslOctahedralNormal = Fn(
  ([encoded]: [Node<'vec2'>]): Node<'vec3'> => {
    const xy = vec2(
      encoded.x.add(encoded.y).sub(TSL_MATH_CONFIG.octahedralNormalOffset),
      encoded.x.sub(encoded.y),
    );
    const z = float(1.0).sub(abs(xy.x)).sub(abs(xy.y));
    return normalize(vec3(xy, z));
  },
);

/**
 * Applies the exact IEC 61966-2-1 linear-to-sRGB transfer curve to a linear RGB
 * node. Clamps negative inputs to zero so `pow` remains well-defined in WGSL.
 */
export const tslLinearToSrgb = Fn(
  ([linearColor]: [Node<'vec3'>]): Node<'vec3'> => {
    const { gamma, scale, offset, linearSlope, linearThreshold } = TSL_MATH_CONFIG.srgb;
    const clamped = max(linearColor, vec3(0.0));
    const high = pow(clamped, vec3(1.0 / gamma)).mul(scale).sub(offset);
    const low = clamped.mul(linearSlope);
    return mix(high, low, clamped.lessThanEqual(linearThreshold).toVec3());
  },
);

/**
 * Evaluates the CS2 filmic tonemap curve produced by `tonemapCurve` in
 * `mapSceneMath.ts`:
 * - `toneCurve`: `vec4(p, q, r, s)`
 * - `toneRange`: `vec4(u, exposureScale, white, gain)`
 */
export const tslMapTonemap = Fn(
  ([hdr, toneCurve, toneRange]: [Node<'vec3'>, Node<'vec4'>, Node<'vec4'>]): Node<'vec3'> => {
    const x = min(max(hdr, vec3(0.0)).mul(toneRange.y), vec3(toneRange.z));
    const numerator = x.mul(toneCurve.x.mul(x).add(toneCurve.y));
    const denominator = max(
      x.mul(toneCurve.z.mul(x).add(toneCurve.w)).add(toneRange.x),
      vec3(TSL_MATH_CONFIG.tonemapDenominatorEpsilon),
    );
    return max(numerator.div(denominator).mul(toneRange.w), vec3(0.0));
  },
);

/**
 * Reconstructs linear view-space depth from a hardware depth sample using
 * `projection = vec2(near, 1 - near / far)`.
 */
export const tslViewDepth = Fn(
  ([rawDepth, projection]: [Node<'float'>, Node<'vec2'>]): Node<'float'> => {
    return projection.x.div(float(1.0).sub(projection.y.mul(rawDepth)));
  },
);

/**
 * Encodes linear view-space depth into CS2's bilateral AO depth key in `[0, 1]`.
 */
export const tslDepthKey = Fn(
  ([viewZ]: [Node<'float'>]): Node<'float'> => {
    return clamp(abs(viewZ).mul(TSL_MATH_CONFIG.aoDepthKeyScale), 0.0, 1.0);
  },
);

/**
 * Builds an orthonormal tangent-space basis (`mat3(T, B, N)`) from screen-space
 * derivatives of UVs and view-space position, matching `mapTangentFrame`.
 */
export const tslTangentFrame = Fn(
  ([uvNode, normalNode, viewPosNode]: [Node<'vec2'>, Node<'vec3'>, Node<'vec3'>]): Node<'mat3'> => {
    const dp1 = dFdx(viewPosNode);
    const dp2 = dFdy(viewPosNode);
    const duv1 = dFdx(uvNode);
    const duv2 = dFdy(uvNode);
    const det = duv1.x.mul(duv2.y).sub(duv1.y.mul(duv2.x));
    const handedness = select(det.lessThan(0.0), float(-1.0), float(1.0));
    const rawTangent = dp1.mul(duv2.y).sub(dp2.mul(duv1.y)).mul(handedness);
    const orthoTangent = rawTangent.sub(normalNode.mul(dot(rawTangent, normalNode)));
    const lenSq = dot(orthoTangent, orthoTangent);
    const valid = lenSq.greaterThan(TSL_MATH_CONFIG.tangentLengthSqEpsilon);
    const safeTangent = select(
      valid,
      orthoTangent.mul(inverseSqrt(max(lenSq, float(TSL_MATH_CONFIG.tangentLengthSqEpsilon)))),
      vec3(0.0),
    );
    const safeBitangent = select(
      valid,
      cross(normalNode, safeTangent).mul(handedness),
      vec3(0.0),
    );
    return mat3(safeTangent, safeBitangent, normalNode);
  },
);

/**
 * Discards fragments on the clipped side of a world-space cutaway roof plane
 * (`dot(vec4(worldPos, 1.0), clipPlane) < 0`), matching Three's `Plane` form.
 */
export const tslClipPlaneDiscard = Fn(
  ([worldPosNode, clipPlaneNode]: [Node<'vec3'>, Node<'vec4'>]): void => {
    If(dot(vec4(worldPosNode, 1.0), clipPlaneNode).lessThan(0.0), () => {
      Discard();
    });
  },
  'void',
);

/**
 * Typed TSL integer-vector math shims for `@types/three` overloads that widen
 * integer vectors back to `Node<'float'>`.
 */
export const tslMinIvec2 = min as unknown as (a: Node<'ivec2'>, b: Node<'ivec2'>) => Node<'ivec2'>;
export const tslMaxIvec2 = max as unknown as (a: Node<'ivec2'>, b: Node<'ivec2'>) => Node<'ivec2'>;
export const tslClampIvec2 = clamp as unknown as (
  v: Node<'ivec2'>,
  lo: Node<'ivec2'>,
  hi: Node<'ivec2'>,
) => Node<'ivec2'>;

/** Returns a 2D texture's dimensions as an `ivec2` node. */
export function tslTextureSizeIvec2(node: TextureNode): Node<'ivec2'> {
  return ivec2(textureSize(node) as unknown as Node<'uvec2'>);
}

/**
 * Returns true when `renderer` is a Three.js `WebGPURenderer` running on an
 * active WebGPU backend (as opposed to its WebGL2 fallback or a legacy renderer).
 */
export function isWebGpuBackend(renderer: unknown): boolean {
  if (typeof renderer !== 'object' || renderer === null || !('backend' in renderer)) return false;
  const { backend } = renderer;
  return (
    typeof backend === 'object' &&
    backend !== null &&
    'isWebGPUBackend' in backend &&
    backend.isWebGPUBackend === true
  );
}

/**
 * Runtime type guard for Three.js `NodeMaterial` subclasses.
 */
export function isNodeMaterial(material: unknown): material is NodeMaterial {
  return (
    typeof material === 'object' &&
    material !== null &&
    'isNodeMaterial' in material &&
    material.isNodeMaterial === true
  );
}
