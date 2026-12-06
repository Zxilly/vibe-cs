import {
  AddEquation,
  AlwaysStencilFunc,
  CustomBlending,
  EqualStencilFunc,
  NoBlending,
  OneFactor,
  OneMinusSrcAlphaFactor,
  ReplaceStencilOp,
  type Vector2,
  type Vector4,
} from 'three';
import {
  Discard,
  Fn,
  If,
  abs,
  clamp,
  dot,
  exp,
  float,
  floor,
  fract,
  int,
  ivec2,
  max,
  min,
  mix,
  outputStruct,
  positionLocal,
  property,
  screenCoordinate,
  select,
  textureLoad,
  textureSize,
  vec2,
  vec4,
  viewportCoordinate,
} from 'three/tsl';
import { NodeMaterial, type Node, type TextureNode, type UniformNode } from 'three/webgpu';

import {
  SMOKE_MOMENT_CONFIG,
  buildSmokeMoments,
  buildWeightedSmoke,
  createSmokeRayHelpers,
  tslCompositeSmoke,
  tslFourTapTau,
  tslSmokeLogDepth,
  type SmokeRayContext,
} from './smokeRayShader';
import { tslLinearToSrgb } from './tslCommon';

const INV_SMOKE_NEAR = 1 / SMOKE_MOMENT_CONFIG.near;
const INV_SMOKE_SPAN = 1 / (1 / SMOKE_MOMENT_CONFIG.near - 1 / SMOKE_MOMENT_CONFIG.far);

const SMOKE_RESOLVE_CONFIG = {
  depthEpsilon: 1e-6,
  behindBoundMargin: 0.0005,
  toleranceBase: 0.0012,
  toleranceNearStart: 0.97,
  toleranceNearSpan: 0.03,
  toleranceNearDrop: 0.00116,
  sigmaBase: 0.0009,
  sigmaNearStart: 0.9,
  sigmaNearSpan: 0.1,
  sigmaNearDrop: 0.00084,
  minWeightTotal: 1e-5,
  maxCompatibleDepthDelta: 32.0,
  edgeDepthDelta: 32.0,
  denseCoverageThreshold: 0.9,
  opaqueDepthBias: 2.0,
  minOutputThreshold: 1e-5,
  edgeStencilRef: 1,
} as const;

const SMOKE_PASS_OUTPUT = {
  rayPacket: 'rayPacket',
  rayBounds: 'rayBounds',
  rayCoverage: 'rayCoverage',
  momentTau: 'momentTau',
  momentLower: 'momentLower',
  momentUpper: 'momentUpper',
  halfTau: 'halfTau',
  halfWeighted: 'halfWeighted',
  halfBounds: 'halfBounds',
  halfCoverage: 'halfCoverage',
  fineTauOut: 'fineTauOut',
  fineWeightedOut: 'fineWeightedOut',
} as const;

const textureSize2D = (tex: TextureNode): Node<'ivec2'> => textureSize(tex, int(0)) as unknown as Node<'ivec2'>;
const minIVec2 = (a: Node<'ivec2'>, b: Node<'ivec2'>): Node<'ivec2'> =>
  (min as unknown as (x: Node<'ivec2'>, y: Node<'ivec2'>) => Node<'ivec2'>)(a, b);
const clampIVec2 = (v: Node<'ivec2'>, lo: Node<'ivec2'>, hi: Node<'ivec2'>): Node<'ivec2'> =>
  (clamp as unknown as (a: Node<'ivec2'>, b: Node<'ivec2'>, c: Node<'ivec2'>) => Node<'ivec2'>)(v, lo, hi);

export interface SmokeReprojectInputs {
  readonly coarseDepth: TextureNode;
  readonly quarterDepth: TextureNode;
  readonly coarseTau: TextureNode;
  readonly coarseColour: TextureNode;
  readonly coarseBounds: TextureNode;
  readonly coarseCoverage: TextureNode;
  readonly coarseRect: UniformNode<'vec4', Vector4>;
}

function smokeVertexNode(clipRect: UniformNode<'vec4', Vector4>) {
  return Fn(() => {
    const xy = mix(clipRect.xy, clipRect.zw, positionLocal.xy);
    return vec4(xy.x, xy.y, 0.0, 1.0);
  })();
}

function baseSmokeMaterial(clipRect: UniformNode<'vec4', Vector4>): NodeMaterial {
  const mat = new NodeMaterial();
  mat.vertexNode = smokeVertexNode(clipRect);
  mat.depthWrite = false;
  mat.depthTest = false;
  mat.blending = NoBlending;
  return mat;
}

function viewDepthFromRaw(raw: Node<'float'>, depthRange: UniformNode<'vec2', Vector2>): Node<'float'> {
  return depthRange.x.mul(depthRange.y).div(mix(depthRange.y, depthRange.x, raw));
}

function bilateralDepth(z: Node<'float'>): Node<'float'> {
  return clamp(float(INV_SMOKE_NEAR).sub(float(1.0).div(z)).mul(INV_SMOKE_SPAN), 0.0, 1.0);
}

interface SmokeTapNodes {
  readonly z: Node<'float'>;
  readonly relative: Node<'float'>;
  readonly tau: Node<'float'>;
  readonly colour: Node<'vec4'>;
  readonly coverage: Node<'float'>;
}

function readSmokeTap(
  inputs: SmokeReprojectInputs,
  depthRange: UniformNode<'vec2', Vector2>,
  tap: Node<'ivec2'>,
  d: Node<'float'>,
  bound: Node<'vec2'>,
): SmokeTapNodes {
  const rectMin = inputs.coarseRect.xy.toIVec2();
  const rectMax = inputs.coarseRect.zw.toIVec2();
  const inRect = tap.x.greaterThanEqual(rectMin.x)
    .and(tap.y.greaterThanEqual(rectMin.y))
    .and(tap.x.lessThan(rectMax.x))
    .and(tap.y.lessThan(rectMax.y));
  const z = viewDepthFromRaw(textureLoad(inputs.coarseDepth, tap, int(0)).x, depthRange);
  const relative = abs(d.sub(bilateralDepth(z))).div(max(d, float(SMOKE_RESOLVE_CONFIG.depthEpsilon)));
  const tau = select(inRect, textureLoad(inputs.coarseTau, tap, int(0)).x, float(0.0));
  const colour = vec4(0.0).toVar();
  If(tau.greaterThan(0.0), () => {
    colour.assign(textureLoad(inputs.coarseColour, tap, int(0)));
    const interval = textureLoad(inputs.coarseBounds, tap, int(0)).xy;
    bound.assign(vec2(min(bound.x, interval.x), max(bound.y, interval.y)));
  });
  const coverage = select(inRect, textureLoad(inputs.coarseCoverage, tap, int(0)).x, float(0.0));
  return { z, relative, tau, colour, coverage };
}

interface SmokeResolveNodes {
  readonly tau: Node<'float'>;
  readonly weighted: Node<'vec4'>;
  readonly bounds: Node<'vec2'>;
  readonly coverage: Node<'float'>;
  readonly compatible: Node<'bool'>;
}

function resolveSmoke(
  inputs: SmokeReprojectInputs,
  depthRange: UniformNode<'vec2', Vector2>,
  uv: Node<'vec2'>,
  dstZ: Node<'float'>,
): SmokeResolveNodes {
  const size = textureSize2D(inputs.coarseDepth);
  const pos = uv.mul(size.toVec2()).sub(0.5);
  const loRaw = floor(pos).toIVec2();
  const a = fract(pos);
  const b = vec2(1.0).sub(a);
  const weights = vec4(b.x.mul(b.y), a.x.mul(b.y), b.x.mul(a.y), a.x.mul(a.y)).toVar();
  const bound = vec2(1.0, -1.0).toVar();
  const d = bilateralDepth(dstZ);
  const maxTap = size.sub(ivec2(1, 1));
  const hi = clampIVec2(loRaw.add(ivec2(1, 1)), ivec2(0, 0), maxTap);
  const lo = clampIVec2(loRaw, ivec2(0, 0), maxTap);

  const t00 = readSmokeTap(inputs, depthRange, lo, d, bound);
  const t10 = readSmokeTap(inputs, depthRange, ivec2(hi.x, lo.y), d, bound);
  const t01 = readSmokeTap(inputs, depthRange, ivec2(lo.x, hi.y), d, bound);
  const t11 = readSmokeTap(inputs, depthRange, hi, d, bound);

  const relative = vec4(t00.relative, t10.relative, t01.relative, t11.relative).toVar();
  const taus = vec4(t00.tau, t10.tau, t01.tau, t11.tau);
  const coverage = vec4(t00.coverage, t10.coverage, t01.coverage, t11.coverage);

  const outTau = float(0.0).toVar();
  const outWeighted = vec4(0.0).toVar();
  const outBounds = vec2(1.0, -1.0).toVar();
  const outCoverage = float(0.0).toVar();
  const compatible = float(1.0).equal(1.0).toVar();

  const anyTau = taus.x.greaterThan(0.0)
    .or(taus.y.greaterThan(0.0))
    .or(taus.z.greaterThan(0.0))
    .or(taus.w.greaterThan(0.0));
  const allTau = taus.x.greaterThan(0.0)
    .and(taus.y.greaterThan(0.0))
    .and(taus.z.greaterThan(0.0))
    .and(taus.w.greaterThan(0.0));

  If(anyTau, () => {
    const cfg = SMOKE_RESOLVE_CONFIG;
    If(allTau.and(tslSmokeLogDepth(dstZ).greaterThan(bound.y.add(cfg.behindBoundMargin))), () => {
      relative.assign(vec4(0.0));
    });
    const tolerance = float(cfg.toleranceBase).sub(
      max(d.sub(cfg.toleranceNearStart).div(cfg.toleranceNearSpan), float(0.0)).mul(cfg.toleranceNearDrop),
    );
    const exceedsTolerance = relative.x.greaterThanEqual(tolerance)
      .or(relative.y.greaterThanEqual(tolerance))
      .or(relative.z.greaterThanEqual(tolerance))
      .or(relative.w.greaterThanEqual(tolerance));

    const fallbackUsed = float(0.0).equal(1.0).toVar();
    If(exceedsTolerance, () => {
      const sigma = float(cfg.sigmaBase).sub(
        max(d.sub(cfg.sigmaNearStart).div(cfg.sigmaNearSpan), float(0.0)).mul(cfg.sigmaNearDrop),
      );
      const scaled = relative.div(sigma);
      weights.mulAssign(exp(scaled.mul(scaled).mul(-0.5)));
      const total = dot(weights, vec4(1.0));
      If(total.lessThan(cfg.minWeightTotal), () => {
        fallbackUsed.assign(true);
        const nearZ = t00.z.toVar();
        const nearTau = t00.tau.toVar();
        const nearCol = t00.colour.toVar();
        const nearCov = t00.coverage.toVar();
        If(a.y.greaterThanEqual(0.5), () => {
          If(a.x.greaterThanEqual(0.5), () => {
            nearZ.assign(t11.z);
            nearTau.assign(t11.tau);
            nearCol.assign(t11.colour);
            nearCov.assign(t11.coverage);
          }).Else(() => {
            nearZ.assign(t01.z);
            nearTau.assign(t01.tau);
            nearCol.assign(t01.colour);
            nearCov.assign(t01.coverage);
          });
        }).ElseIf(a.x.greaterThanEqual(0.5), () => {
          nearZ.assign(t10.z);
          nearTau.assign(t10.tau);
          nearCol.assign(t10.colour);
          nearCov.assign(t10.coverage);
        });
        compatible.assign(abs(dstZ.sub(nearZ)).lessThan(cfg.maxCompatibleDepthDelta).or(dstZ.greaterThanEqual(nearZ)));
        If(compatible.and(nearTau.greaterThan(0.0)), () => {
          outTau.assign(nearTau);
          outWeighted.assign(nearCol);
          outBounds.assign(bound);
          outCoverage.assign(nearCov);
        });
      }).Else(() => {
        weights.divAssign(total);
      });
    });

    If(fallbackUsed.not(), () => {
      const tau = dot(taus, weights);
      outTau.assign(tau);
      outWeighted.assign(
        t00.colour.mul(weights.x)
          .add(t10.colour.mul(weights.y))
          .add(t01.colour.mul(weights.z))
          .add(t11.colour.mul(weights.w)),
      );
      outBounds.assign(select(tau.greaterThan(0.0), bound, vec2(1.0, -1.0)));
      outCoverage.assign(dot(coverage, weights));
    });
  });

  return { tau: outTau, weighted: outWeighted, bounds: outBounds, coverage: outCoverage, compatible };
}

/** 2x2 max depth reduction pass (`halfDepth`, `quarterDepth`). */
export function createSmokeDepthReductionMaterial(
  clipRect: UniformNode<'vec4', Vector4>,
  sourceDepth: TextureNode,
): NodeMaterial {
  const mat = baseSmokeMaterial(clipRect);
  mat.fragmentNode = Fn(() => {
    const lo = screenCoordinate.xy.toIVec2().mul(int(2));
    const hi = minIVec2(lo.add(ivec2(1, 1)), textureSize2D(sourceDepth).sub(ivec2(1, 1)));
    const d00 = textureLoad(sourceDepth, lo, int(0)).x;
    const d10 = textureLoad(sourceDepth, ivec2(hi.x, lo.y), int(0)).x;
    const d01 = textureLoad(sourceDepth, ivec2(lo.x, hi.y), int(0)).x;
    const d11 = textureLoad(sourceDepth, hi, int(0)).x;
    const depth = max(max(d00, d10), max(d01, d11));
    return vec4(depth, 0.0, 0.0, 0.0);
  })();
  return mat;
}

/** Quarter-resolution smoke raymarch MRT pass (`rayPacket`, `rayBounds`, `rayCoverage`). */
export function createSmokePacketMaterial(
  ctx: SmokeRayContext,
  clipRect: UniformNode<'vec4', Vector4>,
  sceneDepth: TextureNode,
  levelSize: UniformNode<'vec2', Vector2>,
  depthRange: UniformNode<'vec2', Vector2>,
): NodeMaterial {
  const mat = baseSmokeMaterial(clipRect);
  const helpers = createSmokeRayHelpers(ctx);
  const outPacket = property('vec4', SMOKE_PASS_OUTPUT.rayPacket);
  const outBounds = property('vec4', SMOKE_PASS_OUTPUT.rayBounds);
  const outCoverage = property('vec4', SMOKE_PASS_OUTPUT.rayCoverage);

  const compute = Fn(() => {
    const pixel = screenCoordinate.xy.toIVec2();
    const uv = screenCoordinate.xy.div(levelSize);
    const ray = helpers.smokeRay(uv);
    const alongZ = helpers.rayAlongZ(ray);
    const z = viewDepthFromRaw(textureLoad(sceneDepth, pixel, int(0)).x, depthRange);
    const packet = helpers.marchSmoke(uv, pixel, ray, alongZ, z, depthRange.x);
    outPacket.assign(vec4(packet.colour.mul(packet.coverage), packet.coverage));
    outBounds.assign(vec4(packet.bounds.x, packet.bounds.y, 0.0, 0.0));
    outCoverage.assign(vec4(packet.rayCoverage, 0.0, 0.0, 0.0));
    return outPacket;
  })();

  // oxlint-disable-next-line typescript/no-unsafe-class-instance-assignment -- three/tsl outputStruct returns an OutputStructNode accepted by NodeMaterial.fragmentNode
  mat.fragmentNode = outputStruct(compute, outBounds, outCoverage);
  return mat;
}

/** Quarter-resolution Hamburger moment accumulation MRT pass (`tau`, `lower`, `upper`). */
export function createSmokeMomentMaterial(
  clipRect: UniformNode<'vec4', Vector4>,
  rayPacket: TextureNode,
  rayBounds: TextureNode,
): NodeMaterial {
  const mat = baseSmokeMaterial(clipRect);
  mat.blending = CustomBlending;
  mat.blendEquation = AddEquation;
  mat.blendSrc = OneFactor;
  mat.blendDst = OneFactor;

  const outTau = property('vec4', SMOKE_PASS_OUTPUT.momentTau);
  const outLower = property('vec4', SMOKE_PASS_OUTPUT.momentLower);
  const outUpper = property('vec4', SMOKE_PASS_OUTPUT.momentUpper);

  const compute = Fn(() => {
    const pixel = screenCoordinate.xy.toIVec2();
    const rgba = textureLoad(rayPacket, pixel, int(0));
    If(rgba.w.lessThan(SMOKE_MOMENT_CONFIG.minCoverage), () => {
      Discard();
    });
    const bounds = textureLoad(rayBounds, pixel, int(0)).xy;
    const moments = buildSmokeMoments(rgba.w, bounds);
    outTau.assign(vec4(moments.tau, 0.0, 0.0, 0.0));
    outLower.assign(vec4(moments.lower.x, moments.lower.y, 0.0, 0.0));
    outUpper.assign(moments.upper);
    return outTau;
  })();

  // oxlint-disable-next-line typescript/no-unsafe-class-instance-assignment -- three/tsl outputStruct returns an OutputStructNode accepted by NodeMaterial.fragmentNode
  mat.fragmentNode = outputStruct(compute, outLower, outUpper);
  return mat;
}

/** Quarter-resolution weighted smoke colour pass. */
export function createSmokeColourMaterial(
  clipRect: UniformNode<'vec4', Vector4>,
  rayPacket: TextureNode,
  rayBounds: TextureNode,
  opticalDepth: TextureNode,
  lowerMoments: TextureNode,
  upperMoments: TextureNode,
): NodeMaterial {
  const mat = baseSmokeMaterial(clipRect);
  mat.fragmentNode = Fn(() => {
    const pixel = screenCoordinate.xy.toIVec2();
    const tau = textureLoad(opticalDepth, pixel, int(0)).x;
    const result = vec4(0.0).toVar();
    If(tau.greaterThan(0.0), () => {
      const rgba = textureLoad(rayPacket, pixel, int(0));
      const colour = rgba.rgb.div(max(rgba.w, float(SMOKE_MOMENT_CONFIG.minCoverage)));
      const bounds = textureLoad(rayBounds, pixel, int(0)).xy;
      const lower = textureLoad(lowerMoments, pixel, int(0)).xy;
      const upper = textureLoad(upperMoments, pixel, int(0));
      result.assign(buildWeightedSmoke(colour, rgba.w, bounds, { tau, lower, upper }));
    });
    return result;
  })();
  return mat;
}

/** Half-resolution bilateral reconstruction MRT pass (`tau`, `weighted`, `bounds`, `rayCoverage`). */
export function createSmokeHalfMaterial(
  clipRect: UniformNode<'vec4', Vector4>,
  sceneDepth: TextureNode,
  levelSize: UniformNode<'vec2', Vector2>,
  depthRange: UniformNode<'vec2', Vector2>,
  reproject: SmokeReprojectInputs,
): NodeMaterial {
  const mat = baseSmokeMaterial(clipRect);
  const outTau = property('vec4', SMOKE_PASS_OUTPUT.halfTau);
  const outWeighted = property('vec4', SMOKE_PASS_OUTPUT.halfWeighted);
  const outBounds = property('vec4', SMOKE_PASS_OUTPUT.halfBounds);
  const outCoverage = property('vec4', SMOKE_PASS_OUTPUT.halfCoverage);

  const compute = Fn(() => {
    const pixel = screenCoordinate.xy.toIVec2();
    const uv = screenCoordinate.xy.div(levelSize);
    const dstZ = viewDepthFromRaw(textureLoad(sceneDepth, pixel, int(0)).x, depthRange);
    const result = resolveSmoke(reproject, depthRange, uv, dstZ);
    outTau.assign(vec4(result.tau, 0.0, 0.0, 0.0));
    outWeighted.assign(result.weighted);
    outBounds.assign(vec4(result.bounds.x, result.bounds.y, 0.0, 0.0));
    outCoverage.assign(vec4(result.coverage, 0.0, 0.0, 0.0));
    return outTau;
  })();

  // oxlint-disable-next-line typescript/no-unsafe-class-instance-assignment -- three/tsl outputStruct returns an OutputStructNode accepted by NodeMaterial.fragmentNode
  mat.fragmentNode = outputStruct(compute, outWeighted, outBounds, outCoverage);
  return mat;
}

/** Full-resolution stencil mask marking depth-discontinuity edge pixels that need fine rerays. */
export function createSmokeEdgeMaskMaterial(
  ctx: SmokeRayContext,
  clipRect: UniformNode<'vec4', Vector4>,
  sceneDepth: TextureNode,
  levelSize: UniformNode<'vec2', Vector2>,
  depthRange: UniformNode<'vec2', Vector2>,
  reproject: SmokeReprojectInputs,
  quarterCoverage: TextureNode,
  quarterRect: UniformNode<'vec4', Vector4>,
): NodeMaterial {
  const cfg = SMOKE_RESOLVE_CONFIG;
  const mat = baseSmokeMaterial(clipRect);
  mat.colorWrite = false;
  mat.stencilWrite = true;
  mat.stencilFunc = AlwaysStencilFunc;
  mat.stencilRef = cfg.edgeStencilRef;
  mat.stencilZPass = ReplaceStencilOp;

  const helpers = createSmokeRayHelpers(ctx);
  mat.fragmentNode = Fn(() => {
    const pixel = screenCoordinate.xy.toIVec2();
    const uv = screenCoordinate.xy.div(levelSize);
    const dstZ = viewDepthFromRaw(textureLoad(sceneDepth, pixel, int(0)).x, depthRange);

    const size = textureSize2D(reproject.coarseDepth);
    const nearest = minIVec2(uv.mul(size.toVec2()).toIVec2(), size.sub(ivec2(1, 1)));
    const nearestZ = viewDepthFromRaw(textureLoad(reproject.coarseDepth, nearest, int(0)).x, depthRange);
    const qSize = textureSize2D(reproject.quarterDepth);
    const q = minIVec2(uv.mul(qSize.toVec2()).toIVec2(), qSize.sub(ivec2(1, 1)));
    const quarterZ = viewDepthFromRaw(textureLoad(reproject.quarterDepth, q, int(0)).x, depthRange);
    const delta = max(abs(dstZ.sub(nearestZ)), abs(dstZ.sub(quarterZ)));
    const minimumZ = min(dstZ, min(nearestZ, quarterZ));
    const maximumZ = max(dstZ, max(nearestZ, quarterZ));
    const { viewRay, alongZ } = helpers.viewRayForMask(uv);

    const needsFine = float(0.0).equal(1.0).toVar();
    If(delta.greaterThanEqual(alongZ.mul(cfg.edgeDepthDelta)), () => {
      const cMin = reproject.coarseRect.xy.toIVec2();
      const cMax = reproject.coarseRect.zw.toIVec2();
      const inside = nearest.x.greaterThanEqual(cMin.x)
        .and(nearest.y.greaterThanEqual(cMin.y))
        .and(nearest.x.lessThan(cMax.x))
        .and(nearest.y.lessThan(cMax.y));
      const dense = inside.and(textureLoad(reproject.coarseCoverage, nearest, int(0)).x.greaterThan(cfg.denseCoverageThreshold)).toVar();
      const qMin = quarterRect.xy.toIVec2();
      const qMax = quarterRect.zw.toIVec2();
      const insideQ = q.x.greaterThanEqual(qMin.x)
        .and(q.y.greaterThanEqual(qMin.y))
        .and(q.x.lessThan(qMax.x))
        .and(q.y.lessThan(qMax.y));
      If(insideQ, () => {
        dense.assign(dense.or(textureLoad(quarterCoverage, q, int(0)).x.greaterThan(cfg.denseCoverageThreshold)));
      });
      const skip = float(0.0).equal(1.0).toVar();
      If(dense, () => {
        If(nearestZ.sub(dstZ).lessThan(cfg.edgeDepthDelta), () => {
          skip.assign(true);
        }).Else(() => {
          const resolved = resolveSmoke(reproject, depthRange, uv, dstZ);
          If(resolved.compatible, () => {
            skip.assign(true);
          });
        });
      });
      If(skip.not(), () => {
        const ray = helpers.worldRayFromView(viewRay);
        needsFine.assign(
          helpers.smokeCandidate(
            uv,
            ray,
            dstZ.div(alongZ).sub(cfg.opaqueDepthBias),
            minimumZ.div(alongZ).sub(cfg.opaqueDepthBias),
            maximumZ.div(alongZ).sub(cfg.opaqueDepthBias),
            depthRange.x.div(alongZ),
          ),
        );
      });
    });

    If(needsFine.not(), () => {
      Discard();
    });
    return vec4(0.0);
  })();
  return mat;
}

/** Full-resolution stencil-masked reray MRT pass (`fineTau`, `fineColour`). */
export function createSmokeEdgeRayMaterial(
  ctx: SmokeRayContext,
  clipRect: UniformNode<'vec4', Vector4>,
  sceneDepth: TextureNode,
  levelSize: UniformNode<'vec2', Vector2>,
  depthRange: UniformNode<'vec2', Vector2>,
): NodeMaterial {
  const mat = baseSmokeMaterial(clipRect);
  mat.stencilWrite = true;
  mat.stencilFunc = EqualStencilFunc;
  mat.stencilRef = SMOKE_RESOLVE_CONFIG.edgeStencilRef;
  mat.stencilWriteMask = 0;

  const helpers = createSmokeRayHelpers(ctx);
  const outTau = property('vec4', SMOKE_PASS_OUTPUT.fineTauOut);
  const outWeighted = property('vec4', SMOKE_PASS_OUTPUT.fineWeightedOut);

  const compute = Fn(() => {
    const pixel = screenCoordinate.xy.toIVec2();
    const uv = screenCoordinate.xy.div(levelSize);
    const ray = helpers.smokeRay(uv);
    const opaqueZ = viewDepthFromRaw(textureLoad(sceneDepth, pixel, int(0)).x, depthRange);
    const packet = helpers.marchSmoke(uv, pixel, ray, helpers.rayAlongZ(ray), opaqueZ, depthRange.x);
    const moments = buildSmokeMoments(packet.coverage, packet.bounds);
    outTau.assign(vec4(moments.tau, 0.0, 0.0, 0.0));
    outWeighted.assign(buildWeightedSmoke(packet.colour, packet.coverage, packet.bounds, moments));
    return outTau;
  })();

  // oxlint-disable-next-line typescript/no-unsafe-class-instance-assignment -- three/tsl outputStruct returns an OutputStructNode accepted by NodeMaterial.fragmentNode
  mat.fragmentNode = outputStruct(compute, outWeighted);
  return mat;
}

/** Final smoke composite onto the transparent scene queue (mixed-resolution or direct fallback). */
export function createSmokeCompositeMaterial(
  ctx: SmokeRayContext,
  clipRect: UniformNode<'vec4', Vector4>,
  sceneDepth: TextureNode,
  levelSize: UniformNode<'vec2', Vector2>,
  depthRange: UniformNode<'vec2', Vector2>,
  direct: boolean,
  reproject?: SmokeReprojectInputs,
  fineTau?: TextureNode,
  fineColour?: TextureNode,
): NodeMaterial {
  const mat = baseSmokeMaterial(clipRect);
  mat.transparent = true;
  mat.premultipliedAlpha = true;
  mat.blending = CustomBlending;
  mat.blendEquation = AddEquation;
  mat.blendSrc = OneFactor;
  mat.blendDst = OneMinusSrcAlphaFactor;

  const helpers = createSmokeRayHelpers(ctx);
  mat.outputNode = Fn(() => {
    const pixel = viewportCoordinate.xy.toIVec2();
    const uv = pixel.toVec2().add(0.5).div(levelSize);
    const rgba = vec4(0.0).toVar();

    if (direct || !reproject || !fineTau || !fineColour) {
      const dstZ = viewDepthFromRaw(textureLoad(sceneDepth, pixel, int(0)).x, depthRange);
      const ray = helpers.smokeRay(uv);
      const packet = helpers.marchSmoke(uv, pixel, ray, helpers.rayAlongZ(ray), dstZ, depthRange.x);
      const a = float(1.0).sub(exp(tslFourTapTau(packet.coverage).negate()));
      If(a.lessThan(SMOKE_RESOLVE_CONFIG.minOutputThreshold), () => {
        Discard();
      });
      rgba.assign(vec4(packet.colour.mul(a), a));
    } else {
      const weighted = textureLoad(fineColour, pixel, int(0)).toVar();
      const tau = float(0.0).toVar();
      If(weighted.w.greaterThan(0.0), () => {
        tau.assign(textureLoad(fineTau, pixel, int(0)).x);
      }).Else(() => {
        const dstZ = viewDepthFromRaw(textureLoad(sceneDepth, pixel, int(0)).x, depthRange);
        const result = resolveSmoke(reproject, depthRange, uv, dstZ);
        tau.assign(result.tau);
        weighted.assign(result.weighted);
      });
      If(tau.lessThan(SMOKE_RESOLVE_CONFIG.minOutputThreshold), () => {
        Discard();
      });
      rgba.assign(tslCompositeSmoke(tau, weighted));
    }

    const unpremultiplied = rgba.rgb.div(max(rgba.w, float(SMOKE_RESOLVE_CONFIG.minOutputThreshold)));
    const encoded = select(ctx.mapOutputLinear.greaterThan(0.5), unpremultiplied, tslLinearToSrgb(unpremultiplied));
    return vec4(encoded.mul(rgba.w), rgba.w);
  })();
  return mat;
}
