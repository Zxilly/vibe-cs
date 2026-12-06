import {
  Break,
  Continue,
  Fn,
  If,
  Loop,
  abs,
  acos,
  array,
  bitAnd,
  bitOr,
  cameraPosition,
  cameraViewMatrix,
  cameraWorldMatrix,
  clamp,
  cos,
  dot,
  exp,
  exp2,
  float,
  floor,
  fract,
  int,
  inverseSqrt,
  ivec2,
  ivec3,
  length,
  log,
  mat2,
  max,
  min,
  mix,
  normalize,
  pow,
  select,
  shiftLeft,
  shiftRight,
  sin,
  smoothstep,
  sqrt,
  step,
  type texture3D,
  textureLoad,
  textureSize,
  uint,
  vec2,
  vec3,
  vec4,
} from 'three/tsl';
import type { Matrix4, Vector2, Vector3, Vector4 } from 'three';
import type { ArrayNode, Node, TextureNode, UniformNode } from 'three/webgpu';

import { SMOKE_BULLET_LIMIT } from './smokeBulletChannels';
import { SMOKE_BRICK_MASK_WORDS, SMOKE_BRICKS_PER_AXIS, SMOKE_CELL, SMOKE_EDGE } from './smokeGrid';
import { tslMapTonemap } from './tslCommon';

const SPAN = SMOKE_EDGE * SMOKE_CELL;
const BULLET_RADIUS = 20;
const SMOKE_NEAR = 6.5;
const SMOKE_FAR = 25735.92773438;
const LOG_RANGE = 8.2838410841;
const REPLAY_EXTINCTION_SCALE = 0.98;
const LUMA = vec3(0.2125, 0.7154, 0.0721);

export const SMOKE_SLOT_EDGE = SMOKE_EDGE + 2;
export const SMOKE_TILE = 32;

export interface SmokeRayContext {
  readonly cloudRecords: TextureNode;
  readonly cloudTiles: TextureNode;
  readonly tilesWide: UniformNode<'int', number>;
  readonly fullSize: UniformNode<'vec2', Vector2>;
  readonly inverseProjection: UniformNode<'mat4', Matrix4>;
  readonly historyAtlas: ReturnType<typeof texture3D>;
  readonly lightAtlas: ReturnType<typeof texture3D>;
  readonly invAtlasSize: UniformNode<'vec3', Vector3>;
  readonly smokeNoise: ReturnType<typeof texture3D>;
  readonly smokeDither: TextureNode;
  readonly sunDirection: UniformNode<'vec3', Vector3>;
  readonly sunColor: UniformNode<'vec3', Vector3>;
  readonly toneCurve: UniformNode<'vec4', Vector4>;
  readonly toneRange: UniformNode<'vec4', Vector4>;
  readonly mapOutputLinear: UniformNode<'float', number>;
  readonly actorProbes: ReturnType<typeof texture3D>;
  readonly probeOrigin: UniformNode<'vec3', Vector3>;
  readonly probeInvSize: UniformNode<'vec3', Vector3>;
  readonly probeHalfTexel: UniformNode<'vec3', Vector3>;
  readonly hasActorProbes: UniformNode<'float', number>;
  readonly tileCapacity: number;
}

export interface SmokePacketNodes {
  readonly colour: Node<'vec3'>;
  readonly coverage: Node<'float'>;
  readonly bounds: Node<'vec2'>;
  readonly rayCoverage: Node<'float'>;
}

export interface SmokeMomentNodes {
  readonly tau: Node<'float'>;
  readonly lower: Node<'vec2'>;
  readonly upper: Node<'vec4'>;
}

interface SmokeFactorNodes {
  readonly off0: Node<'vec3'>;
  readonly off1: Node<'vec2'>;
  readonly off2: Node<'float'>;
  readonly invPivot: Node<'vec3'>;
}

function arrayVar<TNodeType extends 'float' | 'int' | 'uint' | 'vec2' | 'vec3' | 'vec4'>(
  values: Node<TNodeType>[],
): ArrayNode<TNodeType> {
  return (array(values) as unknown as Node<'float'>).toVar() as unknown as ArrayNode<TNodeType>;
}

const textureSize2D = (tex: TextureNode): Node<'ivec2'> => textureSize(tex, int(0)) as unknown as Node<'ivec2'>;
const clampIVec2 = (v: Node<'ivec2'>, lo: Node<'ivec2'>, hi: Node<'ivec2'>): Node<'ivec2'> =>
  (clamp as unknown as (a: Node<'ivec2'>, b: Node<'ivec2'>, c: Node<'ivec2'>) => Node<'ivec2'>)(v, lo, hi);
const clampIVec3 = (v: Node<'ivec3'>, lo: Node<'ivec3'>, hi: Node<'ivec3'>): Node<'ivec3'> =>
  (clamp as unknown as (a: Node<'ivec3'>, b: Node<'ivec3'>, c: Node<'ivec3'>) => Node<'ivec3'>)(v, lo, hi);

function smokeSourceAxes(p: Node<'vec3'>): Node<'vec3'> {
  return vec3(p.x, p.z.negate(), p.y);
}

function cameraRightWorld(): Node<'vec3'> {
  return cameraWorldMatrix.mul(vec4(1.0, 0.0, 0.0, 0.0)).xyz;
}

function cameraUpWorld(): Node<'vec3'> {
  return cameraWorldMatrix.mul(vec4(0.0, 1.0, 0.0, 0.0)).xyz;
}

function cameraBackWorld(): Node<'vec3'> {
  return cameraWorldMatrix.mul(vec4(0.0, 0.0, 1.0, 0.0)).xyz;
}

export const tslSmokeLogDepth = Fn(([z]: [Node<'float'>]): Node<'float'> => {
  return clamp(log(max(z, float(SMOKE_NEAR)).div(SMOKE_NEAR)).mul(2.0 / LOG_RANGE).sub(1.0), -1.0, 1.0);
});

export const tslFourTapTau = Fn(([a]: [Node<'float'>]): Node<'float'> => {
  return log(
    max(float(1.0).sub(a), float(0.0001))
      .mul(float(1.0).sub(a.mul(0.75)))
      .mul(float(1.0).sub(a.mul(0.5)))
      .mul(float(1.0).sub(a.mul(0.25))),
  ).negate();
});

export const tslPacketCoverage = Fn(([alpha]: [Node<'float'>]): Node<'float'> => {
  const result = float(1.0).toVar();
  If(alpha.lessThan(0.9999), () => {
    const lo = float(0.0).toVar();
    const hi = min(alpha, float(0.9999)).toVar();
    const target = float(1.0).sub(alpha);
    Loop({ start: int(0), end: int(13), type: 'int', condition: '<' }, () => {
      const mid = lo.add(hi).mul(0.5);
      const trans = float(1.0)
        .sub(mid)
        .mul(float(1.0).sub(mid.mul(0.75)))
        .mul(float(1.0).sub(mid.mul(0.5)))
        .mul(float(1.0).sub(mid.mul(0.25)));
      If(trans.lessThan(target), () => {
        hi.assign(mid);
      }).Else(() => {
        lo.assign(mid);
      });
    });
    result.assign(lo.add(hi).mul(0.5));
  });
  return result;
});

export function buildSmokeMoments(coverage: Node<'float'>, bounds: Node<'vec2'>): SmokeMomentNodes {
  const tau = float(0.0).toVar();
  const lower = vec2(0.0).toVar();
  const upper = vec4(0.0).toVar();
  If(coverage.greaterThanEqual(1e-5), () => {
    Loop({ start: int(1), end: int(4), type: 'int', condition: '<=' }, ({ i }) => {
      const s = i.toFloat().mul(0.25);
      const z = mix(bounds.x, bounds.y, s);
      const z2 = z.mul(z);
      const w = log(float(1.0).sub(clamp(coverage.mul(s), 1e-5, 0.9999))).negate();
      tau.addAssign(w);
      lower.addAssign(vec2(z, z2).mul(w));
      upper.addAssign(vec4(z, z2, z2.mul(z), z2.mul(z2)).mul(w.mul(z2)));
    });
  });
  return { tau, lower, upper };
}

function factorMoments(lower: Node<'vec2'>, upper: Node<'vec4'>, bias: number): SmokeFactorNodes {
  const a = mix(lower, vec2(0.0, 0.48), float(bias));
  const b = mix(upper, vec4(0.0, 0.451, 0.0, 0.45), float(bias));
  const l0 = vec3(a.x, a.y, b.x);
  const d1 = a.y.sub(a.x.mul(a.x));
  const l1 = b.xy.sub(l0.yz.mul(l0.x)).div(select(abs(d1).greaterThan(1e-20), d1, float(1.0)));
  const d2 = b.y.sub(l0.y.mul(l0.y)).sub(d1.mul(l1.x).mul(l1.x));
  const l2 = b.z.sub(l0.y.mul(l0.z)).sub(d1.mul(l1.x).mul(l1.y)).div(select(abs(d2).greaterThan(1e-20), d2, float(1.0)));
  const d3 = b.w.sub(l0.z.mul(l0.z)).sub(d1.mul(l1.y).mul(l1.y)).sub(d2.mul(l2).mul(l2));
  const positive = min(min(d1, d2), d3).greaterThan(0.0);
  const safeInv = vec3(
    float(1.0).div(max(d1, float(1e-20))),
    float(1.0).div(max(d2, float(1e-20))),
    float(1.0).div(max(d3, float(1e-20))),
  );
  const invPivot = select(positive, safeInv, vec3(0.0));
  return { off0: l0, off1: l1, off2: l2, invPivot };
}

function solveMoments(f: SmokeFactorNodes, q: Node<'float'>): Node<'vec4'> {
  const y1 = q.sub(f.off0.x);
  const y2 = q.mul(q).sub(f.off0.y).sub(f.off1.x.mul(y1));
  const y3 = q.mul(q).mul(q).sub(f.off0.z).sub(f.off1.y.mul(y1)).sub(f.off2.mul(y2));
  const x3 = y3.mul(f.invPivot.z);
  const x2 = y2.mul(f.invPivot.y).sub(f.off2.mul(x3));
  const x1 = y1.mul(f.invPivot.x).sub(f.off1.x.mul(x2)).sub(f.off1.y.mul(x3));
  return vec4(float(1.0).sub(dot(f.off0, vec3(x1, x2, x3))), x1, x2, x3);
}

function isFiniteFloat(v: Node<'float'>): Node<'bool'> {
  return v.equal(v).and(abs(v).lessThan(1e20));
}

function queryFractionInto(
  factor: SmokeFactorNodes,
  mean: Node<'vec3'>,
  q: Node<'float'>,
  outFraction: Node<'float'>,
  outValid: Node<'bool'>,
): void {
  outValid.assign(false);
  If(factor.invPivot.x.greaterThan(0.0), () => {
    const c = solveMoments(factor, q);
    If(abs(c.w).greaterThan(max(abs(c.z), float(1.0)).mul(1e-7)), () => {
      const a = c.xyz.div(c.w);
      const shift = a.z.div(3.0);
      const p = a.y.div(3.0).sub(shift.mul(shift));
      const qq = a.x.add(shift.mul(shift.mul(shift).mul(2.0).sub(a.y))).mul(0.5);
      If(p.lessThan(0.0), () => {
        const radius = sqrt(p.negate());
        const r3 = max(radius.mul(radius).mul(radius), float(1e-20));
        const theta = acos(clamp(qq.negate().div(r3), -1.0, 1.0)).div(3.0);
        const cs = cos(theta);
        const sn = sin(theta).mul(1.7320508075688772);
        const z = vec3(cs.mul(2.0), sn.sub(cs), sn.negate().sub(cs)).mul(radius).sub(shift);
        const finiteRoots = isFiniteFloat(z.x).and(isFiniteFloat(z.y)).and(isFiniteFloat(z.z));
        const dq = z.sub(q);
        const dz = vec3(z.y.sub(z.x), z.z.sub(z.y), z.z.sub(z.x));
        const distinct = abs(dq.x).greaterThanEqual(1e-6)
          .and(abs(dq.y).greaterThanEqual(1e-6))
          .and(abs(dq.z).greaterThanEqual(1e-6))
          .and(abs(dz.x).greaterThanEqual(1e-6))
          .and(abs(dz.y).greaterThanEqual(1e-6))
          .and(abs(dz.z).greaterThanEqual(1e-6));
        If(finiteRoots.and(distinct), () => {
          const values = vec3(1.0).sub(step(vec3(q), z));
          const d01 = values.x.sub(0.01).div(dq.x);
          const d12 = values.y.sub(values.x).div(dz.x);
          const d23 = values.z.sub(values.y).div(dz.y);
          const d012 = d12.sub(d01).div(dq.y);
          const d123 = d23.sub(d12).div(dz.z);
          const d0123 = d123.sub(d012).div(dq.z);
          const sum = q.add(z.x).add(z.y);
          const frac = float(0.01)
            .add(d01.mul(mean.x.sub(q)))
            .add(d012.mul(mean.y.sub(q.add(z.x).mul(mean.x)).add(q.mul(z.x))))
            .add(d0123.mul(
              mean.z
                .sub(sum.mul(mean.y))
                .add(q.mul(z.x).add(q.add(z.x).mul(z.y)).mul(mean.x))
                .sub(q.mul(z.x).mul(z.y)),
            ));
          If(isFiniteFloat(frac), () => {
            outFraction.assign(frac);
            outValid.assign(true);
          });
        });
      });
    });
  });
}

function smokeQuery(
  tau: Node<'float'>,
  mean: Node<'vec3'>,
  factor: SmokeFactorNodes,
  rescue: SmokeFactorNodes,
  depth: Node<'float'>,
): Node<'float'> {
  const frac = float(0.0).toVar();
  const valid = float(0.0).equal(1.0).toVar();
  const bias = vec3(0.0, 0.48, 0.0);
  queryFractionInto(factor, mix(mean, bias, 5e-6), depth, frac, valid);
  If(valid.not(), () => {
    queryFractionInto(rescue, mix(mean, bias, 5e-5), depth, frac, valid);
  });
  If(valid.not(), () => {
    frac.assign(step(mean.x, depth));
  });
  return exp(tau.negate().mul(clamp(frac, 0.0, 1.0)));
}

export function buildWeightedSmoke(
  colour: Node<'vec3'>,
  coverage: Node<'float'>,
  bounds: Node<'vec2'>,
  moments: SmokeMomentNodes,
): Node<'vec4'> {
  const weight = float(4.0).toVar();
  If(moments.tau.greaterThanEqual(0.001001), () => {
    const lower = moments.lower.div(moments.tau);
    const upper = moments.upper.div(moments.tau);
    const factor = factorMoments(lower, upper, 5e-6);
    const rescue = factorMoments(lower, upper, 5e-5);
    const mean = vec3(lower.x, lower.y, upper.x);
    weight.assign(0.0);
    Loop({ start: int(1), end: int(4), type: 'int', condition: '<=' }, ({ i }) => {
      const z = mix(bounds.x, bounds.y, i.toFloat().mul(0.25));
      weight.addAssign(smokeQuery(moments.tau, mean, factor, rescue, z));
    });
  });
  return vec4(colour, 1.0).mul(clamp(coverage, 1e-5, 0.9999).mul(weight));
}

export const tslCompositeSmoke = Fn(([tau, weighted]: [Node<'float'>, Node<'vec4'>]): Node<'vec4'> => {
  const a = float(1.0).sub(exp(tau.negate()));
  const outAlpha = select(a.greaterThanEqual(0.9999), float(1.0), a);
  return vec4(weighted.rgb.mul(a).div(weighted.a.add(1e-5)), outAlpha);
});

/** Shared helpers operating against a `SmokeRayContext`. */
export function createSmokeRayHelpers(ctx: SmokeRayContext) {
  const smokeRecord = (id: Node<'int'>, column: Node<'int'>): Node<'vec4'> =>
    textureLoad(ctx.cloudRecords, ivec2(column, id), int(0));

  const tileIndex = (index: Node<'int'>): Node<'int'> => {
    const width = textureSize2D(ctx.cloudTiles).x;
    const row = index.div(width);
    const col = index.sub(row.mul(width));
    return textureLoad(ctx.cloudTiles, ivec2(col, row), int(0)).x.toInt();
  };

  /** Maps top-down WebGPU UV to the bottom-up screen tile range packed by `binClouds`. */
  const cloudRange = (topDownUv: Node<'vec2'>): Node<'ivec2'> => {
    const bottomUpUv = vec2(topDownUv.x, float(1.0).sub(topDownUv.y));
    const maxPx = ctx.fullSize.toIVec2().sub(ivec2(1, 1));
    const clampedPx = clampIVec2(bottomUpUv.mul(ctx.fullSize).toIVec2(), ivec2(0, 0), maxPx);
    const tile = clampedPx.div(int(SMOKE_TILE));
    const index = tile.x.add(tile.y.mul(ctx.tilesWide)).mul(int(2));
    return ivec2(tileIndex(index), tileIndex(index.add(int(1))));
  };

  /** Reconstructs normalized world ray direction from top-down WebGPU UV. */
  const smokeRay = (topDownUv: Node<'vec2'>): Node<'vec3'> => {
    const ndc = vec2(topDownUv.x.mul(2.0).sub(1.0), float(1.0).sub(topDownUv.y.mul(2.0)));
    const cameraRay = ctx.inverseProjection.mul(vec4(ndc.x, ndc.y, 1.0, 1.0)).xyz;
    return normalize(cameraWorldMatrix.mul(vec4(cameraRay, 0.0)).xyz);
  };

  const atlasUv = (slot: Node<'vec3'>, uvw: Node<'vec3'>): Node<'vec3'> =>
    slot.add(1.0).add(clamp(uvw, 0.0, 1.0).mul(SMOKE_EDGE)).mul(ctx.invAtlasSize);

  const fieldDensity = (slot: Node<'vec3'>, phase: Node<'float'>, uvw: Node<'vec3'>, edgeWeight: Node<'float'>): Node<'float'> => {
    const history = ctx.historyAtlas.sample(atlasUv(slot, uvw)).level(float(0));
    const core = mix(history.z, history.w, phase);
    const expanded = mix(history.x, history.y, phase);
    return mix(core, max(expanded, core), edgeWeight);
  };

  const brickAt = (origin: Node<'vec3'>, ray: Node<'vec3'>, t: Node<'float'>): Node<'ivec3'> => {
    const uvw = smokeSourceAxes(origin.add(ray.mul(t))).div(SPAN).add(0.5);
    return clampIVec3(floor(uvw.mul(SMOKE_BRICKS_PER_AXIS)).toIVec3(), ivec3(0, 0, 0), ivec3(SMOKE_BRICKS_PER_AXIS - 1));
  };

  const emptyBrick = (cloudId: Node<'int'>, b: Node<'ivec3'>): Node<'bool'> => {
    const idx = b.x.add(b.y.add(b.z.mul(int(SMOKE_BRICKS_PER_AXIS))).mul(int(SMOKE_BRICKS_PER_AXIS)));
    const word = shiftRight(idx, int(5));
    const packedBits = smokeRecord(cloudId, int(7).add(shiftRight(word, int(1))));
    const isLowWord = bitAnd(word, int(1)).equal(int(0));
    const halves = select(isLowWord, packedBits.xy, packedBits.zw);
    const isLowHalf = bitAnd(idx, int(16)).equal(int(0));
    const bits = select(isLowHalf, halves.x, halves.y).toUint();
    const bitMask = shiftLeft(uint(1), bitAnd(idx, int(15)).toUint());
    return bitAnd(bits, bitMask).equal(uint(0));
  };

  const rayJitter = (pixel: Node<'ivec2'>, clock: Node<'float'>, entry: Node<'float'>): Node<'float'> => {
    const mask = textureSize2D(ctx.smokeDither).sub(ivec2(1, 1));
    const wrapped = ivec2(bitAnd(pixel.x, mask.x), bitAnd(pixel.y, mask.y));
    const blueSample = textureLoad(ctx.smokeDither, wrapped, int(0)).x;
    const blue = select(mask.x.equal(int(0)), float(0.5), fract(blueSample.add(clock.mul(0.618034))));
    return blue.mul(4.8).mul(float(0.1).add(clamp(entry.add(150.0).mul(0.05), 0.0, 1.0).mul(0.7)));
  };

  const smokeBulletRayMask = (origin: Node<'vec3'>, ray: Node<'vec3'>, id: Node<'int'>, count: Node<'int'>): Node<'uint'> => {
    const mask = uint(0).toVar();
    Loop({ start: int(0), end: int(SMOKE_BULLET_LIMIT), type: 'int', condition: '<' }, ({ i }) => {
      If(i.greaterThanEqual(count), () => { Break(); });
      const a = smokeRecord(id, int(16).add(i)).xyz.sub(origin);
      const b = smokeRecord(id, int(16 + SMOKE_BULLET_LIMIT).add(i)).xyz;
      const start = a.sub(ray.mul(dot(a, ray)));
      const delta = b.sub(ray.mul(dot(b, ray)));
      const t = clamp(dot(start, delta).negate().div(max(dot(delta, delta), float(1e-8))), 0.0, 1.0);
      const offset = start.add(delta.mul(t));
      If(dot(offset, offset).lessThanEqual(BULLET_RADIUS ** 2 + 1), () => {
        mask.assign(bitOr(mask, shiftLeft(uint(1), i.toUint())));
      });
    });
    return mask;
  };

  const smokeBulletInfluence = (p: Node<'vec3'>, mask: Node<'uint'>, id: Node<'int'>, count: Node<'int'>): Node<'vec4'> => {
    const hole = float(0.0).toVar();
    const axis = vec3(0.0).toVar();
    Loop({ start: int(0), end: int(SMOKE_BULLET_LIMIT), type: 'int', condition: '<' }, ({ i }) => {
      If(i.greaterThanEqual(count), () => { Break(); });
      If(bitAnd(mask, shiftLeft(uint(1), i.toUint())).equal(uint(0)), () => { Continue(); });
      const start = smokeRecord(id, int(16).add(i));
      const dir = smokeRecord(id, int(16 + SMOKE_BULLET_LIMIT).add(i));
      const fromStart = p.sub(start.xyz);
      const radial = fromStart.sub(dir.xyz.mul(clamp(dot(fromStart, dir.xyz).mul(dir.w), 0.0, 1.0)));
      const r2 = dot(radial, radial);
      If(r2.lessThan(BULLET_RADIUS ** 2), () => {
        const atImpact = float(1.0).sub(clamp(length(fromStart.sub(dir.xyz)).mul(0.01), 0.0, 1.0));
        const fill = start.w.add(sqrt(r2).div(BULLET_RADIUS)).add(atImpact);
        hole.assign(max(hole, float(1.0).sub(smoothstep(0.0, 1.0, fill))));
        axis.assign(mix(axis, dir.xyz.negate().mul(sqrt(dir.w)), hole));
      });
    });
    const axisLenSq = dot(axis, axis);
    const shift = select(
      axisLenSq.greaterThan(0.0),
      normalize(axis).mul(hole.mul(hole).mul(hole).mul(20.0)),
      vec3(0.0),
    );
    return vec4(shift, hole);
  };

  const smokeNoiseHeight = (uv3: Node<'vec3'>): Node<'float'> =>
    dot(ctx.smokeNoise.sample(uv3).level(float(0)).rg, vec2(1.0, 0.95)).mul(4.6 * 1.05);

  const turbulenceAt = (
    uvw: Node<'vec3'>,
    distanceAlongRay: Node<'float'>,
    viewCos: Node<'float'>,
    normal: Node<'vec3'>,
    sun: Node<'vec3'>,
    smokeClock: Node<'float'>,
    outLightUv: Node<'vec3'>,
    outLightNormal: Node<'vec3'>,
  ): Node<'vec2'> => {
    const up = smokeSourceAxes(cameraUpWorld());
    const right = smokeSourceAxes(cameraRightWorld());
    const back = smokeSourceAxes(cameraBackWorld());
    const p = clamp(uvw, 0.0, 1.0).sub(0.5);
    const t = smokeClock.mul(1.5);
    const phase = t.add(sin(t.mul(0.5)).mul(0.02));
    const angle = t.mul(0.04).add(
      sin(t.mul(0.5).add(0.5))
        .mul(sin(t.mul(0.187).add(0.5)))
        .mul(float(0.2).add(sin(p.z.mul(35.0)).add(0.5).mul(0.15)))
        .mul(0.2),
    );
    const q = p.mul(7.0);
    const cs = cos(angle);
    const sn = sin(angle);
    const rotated = mat2(cs, sn, sn.negate(), cs).mul(q.xy);
    const warpX = rotated.x.add(sin(p.z.mul(18.9).add(phase)).mul(0.05));
    const warpZ = q.z.add(
      cos(rotated.x.mul(2.7).add(phase))
        .add(sin(warpX.mul(3.0).add(t.mul(0.35))))
        .add(sin(rotated.y.mul(2.84).add(t.mul(0.235))))
        .mul(0.05),
    );
    const warp = vec3(warpX, rotated.y, warpZ);
    const drift = vec3(0.2, 0.2, 0.45).mul(t);
    const coarseCoord = warp.mul(3.0);
    const coarse = smokeNoiseHeight(abs(coarseCoord).sub(drift).mul(0.07));
    const coarseUp = smokeNoiseHeight(abs(coarseCoord.add(up.mul(0.2))).sub(drift).mul(0.07));
    const coarseRight = smokeNoiseHeight(abs(coarseCoord.add(right.mul(0.2))).sub(drift).mul(0.07));
    const slope = normalize(vec3(coarse.sub(coarseRight), coarse.sub(coarseUp), float(0.8 / 3.0)));
    const perturbed = slope.add(normal);
    const sourceNormal = right.mul(perturbed.x).add(up.mul(perturbed.y)).add(back.mul(perturbed.z));
    const fineBase = q
      .sub(sourceNormal.mul(pow(max(coarse, float(1e-6)), float(0.1)).mul(0.06)))
      .sub(vec3(0.4, 0.4, 0.9).mul(p.z.mul(coarse.sub(1.0)).mul(0.3)));
    const fineCoord = vec3(fineBase.x.add(sin(t.mul(0.25).add(warpZ)).mul(0.05)), fineBase.y, fineBase.z).mul(7.0);
    const fine = smokeNoiseHeight(fineCoord.mul(0.07));
    const fineUp = smokeNoiseHeight(fineCoord.add(up.mul(0.2)).mul(0.07));
    const fineRight = smokeNoiseHeight(fineCoord.add(right.mul(0.2)).mul(0.07));
    const fineSlope = normalize(vec3(fine.sub(fineRight), fine.sub(fineUp), float(0.8 / 3.0))).xy
      .mul(float(0.5).add(clamp(coarse.sub(0.5), 0.0, 1.0).mul(0.5)));
    const viewWeight = viewCos.mul(min(distanceAlongRay.mul(0.005), float(1.0))).mul(0.35);
    const lightSlope = slope.xy.mul(0.5).add(fineSlope.mul(viewWeight))
      .mul(max(float(1.0), length(p).mul(640.0 / 200.0)).mul(0.5));
    const surfaceNormal = right.mul(normal.x).add(up.mul(normal.y)).add(back.mul(normal.z));
    const rawRadial = uvw.sub(0.5);
    const radial = rawRadial.div(max(length(rawRadial), float(1e-8)));
    const lightSlopeWorld = right.mul(lightSlope.x).add(up.mul(lightSlope.y));
    outLightNormal.assign(surfaceNormal.add(radial).mul(0.5).add(lightSlopeWorld));
    outLightUv.assign(clamp(uvw.add(surfaceNormal.mul(0.025)).add(lightSlopeWorld.mul(0.05)), 0.03, 0.97));
    const height = float(0.95)
      .add(min(coarse, float(1.0)).sub(0.95).mul(0.5))
      .add(viewCos.mul(min(distanceAlongRay.mul(0.005), float(1.0))).mul(min(fine, float(1.0)).sub(0.95)).mul(0.35));
    const shading = dot(right.mul(slope.x.add(fineSlope.x)).add(up.mul(slope.y.add(fineSlope.y))), sun);
    return vec2(height, shading);
  };

  const sampleActorProbe = (worldPos: Node<'vec3'>): Node<'vec4'> => {
    const source = smokeSourceAxes(worldPos);
    return ctx.actorProbes.sample(source.sub(ctx.probeOrigin).mul(ctx.probeInvSize).add(ctx.probeHalfTexel)).level(float(0)).rgba;
  };

  const readInterval = (
    id: Node<'int'>,
    invRay: Node<'vec3'>,
    limit: Node<'float'>,
    nearT: Node<'float'>,
    pixel: Node<'ivec2'>,
    applyJitter: boolean,
  ) => {
    const centre = smokeRecord(id, int(0));
    const low = smokeRecord(id, int(1));
    const high = smokeRecord(id, int(2));
    const origin = cameraPosition.sub(centre.xyz);
    const a = low.xyz.sub(origin).mul(invRay);
    const b = high.xyz.sub(origin).mul(invRay);
    const front = min(a, b);
    const back = max(a, b);
    const entry = max(front.x, max(front.y, front.z));
    const state = smokeRecord(id, int(3));
    const tint = smokeRecord(id, int(4));
    const dye = smokeRecord(id, int(5));
    const jitter = applyJitter ? rayJitter(pixel, state.w, entry) : float(0.0);
    const first = max(max(entry, float(4.0)).add(jitter), nearT);
    const last = min(limit, min(back.x, min(back.y, back.z)));
    const slot = vec3(centre.w, low.w, high.w);
    const blast = smokeRecord(id, int(6));
    const optics = smokeRecord(id, int(6 + SMOKE_BRICK_MASK_WORDS / 2 + 1));
    return {
      origin,
      slot,
      first,
      last,
      state,
      tint,
      dye,
      blast,
      optics,
      shotCount: dye.w.toInt(),
    };
  };

  const smokeCandidate = (
    uv: Node<'vec2'>,
    ray: Node<'vec3'>,
    limit: Node<'float'>,
    nearestOpaque: Node<'float'>,
    farthestOpaque: Node<'float'>,
    nearT: Node<'float'>,
  ): Node<'bool'> => {
    const invRay = mix(vec3(-1.0), vec3(1.0), step(vec3(0.0), ray)).div(max(abs(ray), vec3(1e-8)));
    const range = cloudRange(uv);
    const found = float(0.0).equal(1.0).toVar();
    Loop({ start: range.x, end: range.y, type: 'int', condition: '<' }, ({ i }) => {
      const id = tileIndex(i);
      const cloud = readInterval(id, invRay, farthestOpaque, nearT, ivec2(0, 0), false);
      If(cloud.last.lessThanEqual(nearestOpaque), () => { Continue(); });
      const clippedLast = min(cloud.last, limit);
      If(clippedLast.lessThanEqual(cloud.first), () => { Continue(); });
      const sum = vec4(0.0).toVar();
      const t = cloud.first.toVar();
      Loop(() => {
        If(t.greaterThan(clippedLast), () => { Break(); });
        const uvw = smokeSourceAxes(cloud.origin.add(ray.mul(t))).div(SPAN).add(0.5);
        sum.addAssign(ctx.historyAtlas.sample(atlasUv(cloud.slot, uvw)).level(float(0)).rgba);
        If(
          sum.x.greaterThan(0.14)
            .or(sum.y.greaterThan(0.14))
            .or(sum.z.greaterThan(0.14))
            .or(sum.w.greaterThan(0.14)),
          () => {
            found.assign(true);
            Break();
          },
        );
        t.addAssign(32.0);
      });
      If(found, () => { Break(); });
    });
    return found;
  };

  const marchSmoke = (
    uv: Node<'vec2'>,
    pixel: Node<'ivec2'>,
    ray: Node<'vec3'>,
    alongZ: Node<'float'>,
    opaqueZ: Node<'float'>,
    nearZ: Node<'float'>,
  ): SmokePacketNodes => {
    const cap = Math.max(1, ctx.tileCapacity);
    const invRay = mix(vec3(-1.0), vec3(1.0), step(vec3(0.0), ray)).div(max(abs(ray), vec3(1e-8)));
    const sourceSun = smokeSourceAxes(ctx.sunDirection).mul(step(1e-6, dot(ctx.sunColor, ctx.sunColor)));
    const range = cloudRange(uv);
    const nearT = nearZ.div(alongZ);
    const limit = opaqueZ.div(alongZ).sub(2.0);

    const cloudOrigins = arrayVar(Array.from({ length: cap }, () => vec3(0.0)));
    const cloudSlots = arrayVar(Array.from({ length: cap }, () => vec3(0.0)));
    const cloudFirstLast = arrayVar(Array.from({ length: cap }, () => vec2(0.0)));
    const cloudState = arrayVar(Array.from({ length: cap }, () => vec4(0.0)));
    const cloudTint = arrayVar(Array.from({ length: cap }, () => vec4(0.0)));
    const cloudDye = arrayVar(Array.from({ length: cap }, () => vec4(0.0)));
    const cloudBlast = arrayVar(Array.from({ length: cap }, () => vec4(0.0)));
    const cloudOptics = arrayVar(Array.from({ length: cap }, () => vec4(0.0)));
    const cloudIds = arrayVar(Array.from({ length: cap }, () => int(0)));
    const cloudShots = arrayVar(Array.from({ length: cap }, () => uint(0)));

    const sampleSource = arrayVar(Array.from({ length: cap }, () => vec3(0.0)));
    const sampleDirect = arrayVar(Array.from({ length: cap }, () => vec3(0.0)));
    const sampleExtinction = arrayVar(Array.from({ length: cap }, () => float(0.0)));
    const radiance = arrayVar(Array.from({ length: cap }, () => vec3(0.0)));
    const directAccum = arrayVar(Array.from({ length: cap }, () => vec3(0.0)));
    const visible = arrayVar(Array.from({ length: cap }, () => vec2(0.0)));
    const skipThrough = arrayVar(Array.from({ length: cap }, () => float(0.0)));

    const count = int(0).toVar();
    const t = limit.toVar();
    const end = float(0.0).toVar();
    const stepSize = float(6.0).toVar();

    Loop({ start: range.x, end: range.y, type: 'int', condition: '<' }, ({ i }) => {
      If(count.greaterThanEqual(int(cap)), () => { Break(); });
      const id = tileIndex(i);
      const cloud = readInterval(id, invRay, limit, nearT, pixel, true);
      If(cloud.last.lessThanEqual(cloud.first), () => { Continue(); });
      const shots = smokeBulletRayMask(cloud.origin, ray, id, cloud.shotCount);
      cloudOrigins.element(count).assign(cloud.origin);
      cloudSlots.element(count).assign(cloud.slot);
      cloudFirstLast.element(count).assign(vec2(cloud.first, cloud.last));
      cloudState.element(count).assign(cloud.state);
      cloudTint.element(count).assign(cloud.tint);
      cloudDye.element(count).assign(cloud.dye);
      cloudBlast.element(count).assign(cloud.blast);
      cloudOptics.element(count).assign(cloud.optics);
      cloudIds.element(count).assign(id);
      cloudShots.element(count).assign(shots);
      radiance.element(count).assign(vec3(0.0));
      directAccum.element(count).assign(vec3(0.0));
      visible.element(count).assign(vec2(0.0));
      skipThrough.element(count).assign(0.0);
      count.addAssign(int(1));
      t.assign(min(t, cloud.first));
      end.assign(max(end, cloud.last));
      If(cloud.blast.w.greaterThanEqual(0.0), () => {
        const opening = smoothstep(0.85, 0.94, cloud.optics.x).mul(smoothstep(0.30, 0.37, cloud.optics.y));
        stepSize.assign(max(stepSize, float(6.0).add(opening.mul(2.0))));
      });
    });

    const alpha = float(0.0).toVar();
    const bounds = vec2(t, end).toVar();
    const lightUv = vec3(0.0).toVar();
    const lightNormal = vec3(0.0).toVar();
    const cameraUp = smokeSourceAxes(cameraUpWorld());
    const cameraRight = smokeSourceAxes(cameraRightWorld());

    Loop(() => {
      If(t.greaterThanEqual(end), () => { Break(); });
      const next = end.toVar();
      const totalExtinction = float(0.0).toVar();
      const nextSample = end.toVar();

      Loop({ start: int(0), end: count, type: 'int', condition: '<' }, ({ i }) => {
        const firstLast = cloudFirstLast.element(i);
        const cFirst = firstLast.x;
        const cLast = firstLast.y;
        sampleExtinction.element(i).assign(0.0);
        If(cFirst.greaterThan(t), () => {
          next.assign(min(next, cFirst));
        }).ElseIf(cLast.greaterThan(t), () => {
          next.assign(min(next, cLast));
          const cOrigin = cloudOrigins.element(i);
          const cId = cloudIds.element(i);
          const cShots = cloudShots.element(i);
          const skipped = float(0.0).equal(1.0).toVar();
          If(cShots.equal(uint(0)), () => {
            If(skipThrough.element(i).greaterThanEqual(t), () => {
              nextSample.assign(min(nextSample, t.add(stepSize)));
              skipped.assign(true);
            }).Else(() => {
              const brick = brickAt(cOrigin, ray, t);
              If(emptyBrick(cId, brick), () => {
                const tail = t.add(stepSize.mul(3.0));
                const tailBrick = brickAt(cOrigin, ray, tail);
                const sameBrick = tail.lessThan(cLast)
                  .and(brick.x.equal(tailBrick.x))
                  .and(brick.y.equal(tailBrick.y))
                  .and(brick.z.equal(tailBrick.z));
                If(sameBrick, () => {
                  skipThrough.element(i).assign(tail);
                  nextSample.assign(min(nextSample, tail.add(stepSize)));
                }).Else(() => {
                  nextSample.assign(min(nextSample, t.add(stepSize)));
                });
                skipped.assign(true);
              });
            });
          });

          If(skipped.not(), () => {
            nextSample.assign(min(nextSample, t.add(stepSize)));
            const cSlot = cloudSlots.element(i);
            const cState = cloudState.element(i);
            const cTint = cloudTint.element(i);
            const cDye = cloudDye.element(i);
            const cPhase = cState.x;
            const cAge = cState.y;
            const cOpacity = cState.z;
            const cClock = cState.w;
            const cShotCount = cDye.w.toInt();
            const p = cOrigin.add(ray.mul(t));
            const baseUvw = smokeSourceAxes(p).div(SPAN).add(0.5);
            const channel = vec4(0.0).toVar();
            If(cShots.notEqual(uint(0)), () => {
              channel.assign(smokeBulletInfluence(p, cShots, cId, cShotCount));
            });
            const uvw = baseUvw.add(smokeSourceAxes(channel.xyz).div(SPAN));
            const edgeWeight = smoothstep(10.0, 40.0, length(ray.mul(cLast.sub(t)).sub(channel.xyz)));
            const cell = clamp(mix(fieldDensity(cSlot, cPhase, uvw, edgeWeight), float(-0.05), channel.w), 0.0, 1.0);
            If(cell.greaterThan(0.01), () => {
              const upDensity = fieldDensity(cSlot, cPhase, uvw.sub(cameraUp.mul(0.03)), edgeWeight);
              const rightDensity = fieldDensity(cSlot, cPhase, uvw.add(cameraRight.mul(0.03)), edgeWeight);
              const normal = normalize(vec3(cell.sub(rightDensity), upDensity.sub(cell), float(0.06)));
              const sampleNoise = turbulenceAt(uvw, t, alongZ, normal, sourceSun, cClock, lightUv, lightNormal);
              const turbulence = sampleNoise.x;
              const density = clamp(cell.sub(0.01).div(0.99).mul(float(2.0).sub(clamp(t.mul(0.1), 0.0, 1.0))), 0.0, 1.0);
              const core = smoothstep(0.0, 0.2, density.mul(2.0).sub(1.0).add(turbulence));
              const fringe = smoothstep(0.0, 0.56, cell).mul(mix(0.45, 1.35, turbulence));
              const ext = float(REPLAY_EXTINCTION_SCALE).mul(cOpacity).mul(cOpacity).mul(fringe.mul(0.15).add(core.mul(0.22)));
              sampleExtinction.element(i).assign(ext);
              totalExtinction.addAssign(ext);

              If(cTint.w.lessThanEqual(0.0), () => {
                const brightness = float(0.34).add(turbulence.mul(0.94)).mul(clamp(float(1.0).add(sampleNoise.y), 0.42, 1.30));
                If(ctx.hasActorProbes.lessThan(0.5), () => {
                  sampleSource.element(i).assign(cTint.xyz.mul(brightness));
                  sampleDirect.element(i).assign(vec3(0.0));
                }).Else(() => {
                  const probe = sampleActorProbe(cameraPosition.add(ray.mul(t)));
                  const incidence = dot(normalize(p.add(vec3(1e-8))), ctx.sunDirection);
                  const broad = clamp(incidence.mul(0.8).add(0.2), 0.0, 1.0);
                  const narrow = clamp(incidence.mul(1.4).sub(0.5), 0.0, 1.0);
                  const dirLight = ctx.sunColor.mul(pow(broad, float(1.5)).add(narrow.mul(narrow).mul(narrow)).mul(0.175));
                  const probeIrr = probe.rgb.mul(probe.rgb).mul(4.0);
                  const light = probeIrr.mul(brightness.mul(0.5)).add(dirLight);
                  const dyed = light.mul(cDye.xyz);
                  const tintScale = dot(light, LUMA).div(dot(dyed.add(0.001), LUMA));
                  sampleSource.element(i).assign(mix(light, dyed.mul(tintScale), 0.4));
                  sampleDirect.element(i).assign(vec3(0.0));
                });
              }).Else(() => {
                const lpv = ctx.lightAtlas.sample(atlasUv(cSlot, lightUv)).level(float(0));
                const radial = normalize(uvw.sub(0.5).add(vec3(1e-8)));
                const incidence = dot(mix(radial, lightNormal, 0.5), sourceSun);
                const broad = pow(clamp(incidence.mul(0.8).add(0.2), 0.0, 1.0), float(1.5));
                const narrow = clamp(incidence.mul(1.4).sub(0.5), 0.0, 1.0);
                const facing = lpv.w.mul(broad.add(narrow.mul(narrow).mul(narrow)));
                const peak = max(max(lpv.x, lpv.y), lpv.z);
                const saturated = max(vec3(0.0), vec3(peak).add(lpv.xyz.sub(peak).mul(1.1)));
                const ambBase = normalize(saturated.add(0.001)).mul(min(length(saturated), float(4.0)));
                const stepDensity = max(density.mul(2.0).add(turbulence).sub(1.0), float(0.0));
                const ambAtten = float(1.0)
                  .sub(min(stepDensity, float(0.25)))
                  .mul(clamp(float(1.0).sub(density.mul(2.4).sub(stepDensity).mul(0.5)), 0.0, 1.0));
                const ambient = ambBase
                  .mul(ambAtten)
                  .mul(turbulence)
                  .mul(float(0.75).add(facing.mul(0.25)))
                  .mul(float(1.0).add(lightNormal.z.mul(0.5)));
                const dirLight = ctx.sunColor.mul(facing.mul(float(1.0).sub(channel.w)).mul(0.175));
                const light = ambient.mul(0.6).add(dirLight);
                const dyeMix = float(0.5).mul(float(1.0).sub(smoothstep(4.0, 18.0, cAge)));
                const dyed = light.mul(cDye.xyz);
                const dyeTransfer = mix(vec3(1.0), cDye.xyz.mul(dot(light, LUMA).div(dot(dyed.add(0.001), LUMA))), dyeMix);
                sampleSource.element(i).assign(light.mul(dyeTransfer));
                sampleDirect.element(i).assign(dirLight.mul(dyeTransfer));
              });
            });
          });
        });
      });

      next.assign(min(next, nextSample));
      If(totalExtinction.greaterThan(0.0), () => {
        const da = float(1.0).sub(alpha).mul(float(1.0).sub(exp2(totalExtinction.negate().mul(next.sub(t)))));
        alpha.addAssign(da);
        Loop({ start: int(0), end: count, type: 'int', condition: '<' }, ({ i }) => {
          const ext = sampleExtinction.element(i);
          If(ext.lessThanEqual(0.0), () => { Continue(); });
          const weight = da.mul(ext).div(totalExtinction);
          radiance.element(i).addAssign(sampleSource.element(i).mul(weight));
          const vis = visible.element(i);
          const nextVisX = select(
            cloudBlast.element(i).w.greaterThanEqual(0.0),
            vis.x.add(weight.mul(t)),
            vis.x,
          );
          visible.element(i).assign(vec2(nextVisX, vis.y.add(weight)));
          If(cloudBlast.element(i).w.greaterThanEqual(0.0), () => {
            directAccum.element(i).addAssign(sampleDirect.element(i).mul(weight));
          });
        });
        If(alpha.greaterThan(0.991), () => {
          alpha.assign(1.0);
          Break();
        });
      });
      t.assign(next);
    });

    const outColour = vec3(0.0).toVar();
    const outCoverage = float(0.0).toVar();
    const outBounds = vec2(1.0, -1.0).toVar();
    const outRayCoverage = float(0.0).toVar();

    If(alpha.greaterThanEqual(1e-5), () => {
      const colourSum = vec3(0.0).toVar();
      const maturity = float(0.0).toVar();
      Loop({ start: int(0), end: count, type: 'int', condition: '<' }, ({ i }) => {
        const cState = cloudState.element(i);
        const cBlast = cloudBlast.element(i);
        const cOptics = cloudOptics.element(i);
        const vis = visible.element(i);
        maturity.addAssign(vis.y.mul(smoothstep(1.0, 1.5, cState.y)).mul(smoothstep(0.88, 0.99, cState.z)));
        const rad = radiance.element(i).toVar();
        If(cBlast.w.greaterThanEqual(0.0).and(vis.y.greaterThan(0.0)), () => {
          const visibleWeight = select(count.equal(int(1)), alpha, vis.y);
          const d = cloudOrigins.element(i).add(ray.mul(vis.x.div(visibleWeight))).sub(cBlast.xyz);
          const radial = float(1.0).sub(smoothstep(185.0 * 185.0, 260.0 * 260.0, dot(d.xz, d.xz)));
          const local = radial.mul(float(1.0).sub(smoothstep(cOptics.z, cOptics.w, d.y)));
          const directCut = cOptics.x.mul(smoothstep(-82.0, -18.0, d.y));
          const ambientCut = vec3(cOptics.y).add(vec3(-0.20, 0.08, 0.35).mul(cBlast.w));
          const dir = directAccum.element(i);
          rad.subAssign(ambientCut.mul(rad.sub(dir)).add(dir.mul(directCut)).mul(local));
        });
        colourSum.addAssign(rad);
      });
      const resolved = colourSum.div(alpha).toVar();
      const firstLit = count.greaterThan(int(0)).and(cloudTint.element(int(0)).w.greaterThan(0.0));
      If(ctx.hasActorProbes.greaterThan(0.5).or(firstLit), () => {
        resolved.assign(tslMapTonemap(resolved, ctx.toneCurve, ctx.toneRange));
      });
      const calibratedAlpha = mix(alpha, alpha.mul(alpha), clamp(maturity.div(alpha), 0.0, 1.0));
      outColour.assign(resolved);
      outCoverage.assign(tslPacketCoverage(calibratedAlpha));
      outBounds.assign(vec2(tslSmokeLogDepth(bounds.x.mul(alongZ)), tslSmokeLogDepth(bounds.y.mul(alongZ))));
      outRayCoverage.assign(alpha);
    });

    return {
      colour: outColour,
      coverage: outCoverage,
      bounds: outBounds,
      rayCoverage: outRayCoverage,
    };
  };

  /** Computes camera-space alongZ (`-(viewMatrix * vec4(ray, 0)).z`). */
  const rayAlongZ = (ray: Node<'vec3'>): Node<'float'> =>
    cameraViewMatrix.mul(vec4(ray, 0.0)).z.negate();

  return {
    smokeRay,
    rayAlongZ,
    smokeCandidate,
    marchSmoke,
    viewRayForMask: (topDownUv: Node<'vec2'>) => {
      const ndc = vec2(topDownUv.x.mul(2.0).sub(1.0), float(1.0).sub(topDownUv.y.mul(2.0)));
      const viewRay = ctx.inverseProjection.mul(vec4(ndc.x, ndc.y, 1.0, 1.0)).xyz;
      const alongZ = viewRay.z.negate().mul(inverseSqrt(dot(viewRay, viewRay)));
      return { viewRay, alongZ };
    },
    worldRayFromView: (viewRay: Node<'vec3'>) => normalize(cameraWorldMatrix.mul(vec4(viewRay, 0.0)).xyz),
    SMOKE_NEAR,
    SMOKE_FAR,
  };
}
